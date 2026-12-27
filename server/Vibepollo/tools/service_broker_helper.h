/**
 * @file tools/service_broker_helper.h
 * @brief Privilege-separated helper utilities for `sunshinesvc.exe` (< 550 lines):
 *        1. Applies least-privilege SDDL (`kInteractiveStartOnlyServiceSddlW`) on service install/boot self-healing.
 *        2. Applies anti-same-UID-injection process DACL (`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x1000;;;IU)`)
 *           to spawned lowered-token host processes so same-UID `Medium-IL` processes cannot inject VM/threads!
 *        3. Delivers per-session 64-bit CSPRNG `auth_secret` exclusively via one-time inherited anonymous pipes
 *           (`CreatePipe` + `SecureZeroMemory` scrubbing — never touching disk, registry, or command-line args!).
 *        4. Supervises `vibepollo_winlogon_agent.exe` with SYSTEM-only `O:SYG:SYD:P(A;;GA;;;SY)` stop event.
 */
#pragma once

#ifndef WIN32_LEAN_AND_MEAN
  #define WIN32_LEAN_AND_MEAN
#endif
#include <Windows.h>
#include <WtsApi32.h>
#include <sddl.h>

#include <array>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <string>
#include <string_view>
#include <vector>

#include "src/platform/windows/winlogon_broker_protocol.h"

namespace service_broker {

  inline void ascii_to_wide_fixed(const char *src_ascii, wchar_t (&dst_w)[128]) noexcept {
    dst_w[0] = L'\0';
    if (!src_ascii) return;
    for (std::size_t i = 0; src_ascii[i] != '\0' && i + 1 < 128; ++i) {
      dst_w[i] = static_cast<wchar_t>(static_cast<unsigned char>(src_ascii[i]));
      dst_w[i + 1] = L'\0';
    }
  }

  [[nodiscard]] constexpr bool wide_ascii_iequals(const wchar_t *a, const wchar_t *b) noexcept {
    if (!a || !b) return a == b;
    for (std::size_t i = 0;; ++i) {
      wchar_t ca = a[i];
      wchar_t cb = b[i];
      if (ca >= L'A' && ca <= L'Z') ca = static_cast<wchar_t>(ca + (L'a' - L'A'));
      if (cb >= L'A' && cb <= L'Z') cb = static_cast<wchar_t>(cb + (L'a' - L'A'));
      if (ca != cb) return false;
      if (ca == L'\0') return true;
    }
  }

  inline bool ApplyLeastPrivilegeServiceDacl(SC_HANDLE service_handle) noexcept {
    if (!service_handle) return false;
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          platf::winlogon_broker::kInteractiveStartOnlyServiceSddlW.data(),
          SDDL_REVISION_1,
          &sd,
          nullptr)) {
      return false;
    }
    const BOOL ok = SetServiceObjectSecurity(service_handle, DACL_SECURITY_INFORMATION, sd);
    LocalFree(sd);
    return ok != FALSE;
  }

  inline bool ApplyAntiSameUidInjectionProcessDacl(HANDLE process_handle) noexcept {
    return platf::winlogon_broker::apply_service_owned_anti_injection_security(process_handle);
  }

  /// Generates a non-zero 64-bit ephemeral session secret in RAM via `SystemFunction036` (`RtlGenRandom`) + QPC mix.
  inline uint64_t GenerateEphemeralSessionAuthSecret() noexcept {
    uint64_t secret = 0ULL;
    using FnRtlGenRandom = BOOLEAN(WINAPI *)(PVOID, ULONG);
    if (HMODULE adv = GetModuleHandleW(L"advapi32.dll")) {
      if (auto *gen_rand = reinterpret_cast<FnRtlGenRandom>(GetProcAddress(adv, "SystemFunction036"))) {
        (void) gen_rand(&secret, sizeof(secret));
      }
    }
    if (secret == 0ULL) {
      LARGE_INTEGER qpc {};
      QueryPerformanceCounter(&qpc);
      secret = (static_cast<uint64_t>(qpc.QuadPart) * 0x9E3779B97F4A7C15ULL) ^
               ((static_cast<uint64_t>(GetCurrentProcessId()) << 32) | static_cast<uint64_t>(GetTickCount64()));
      if (secret == 0ULL) secret = 0xA59C7E3B1D842F61ULL;
    }
    return secret;
  }

  /// Stages `secret` into a one-time inheritable anonymous kernel pipe and binds its numeric handle ID
  /// transiently in the parent's in-memory environment block during `CreateProcessAsUserW`, scrubbing
  /// the environment variable and temporary buffer immediately after `fn_spawn()` returns!
  template<typename SpawnFn>
  inline bool SpawnWithOneTimeAnonymousAuthPipe(uint64_t secret, SpawnFn &&fn_spawn) noexcept {
    HANDLE child_read_pipe = nullptr;
    if (!platf::winlogon_broker::create_one_time_auth_secret_pipe(secret, child_read_pipe)) {
      return fn_spawn(nullptr);
    }

    wchar_t handle_digits[32] {};
    std::swprintf(
      handle_digits,
      std::size(handle_digits),
      L"%llu",
      static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(child_read_pipe))
    );
    (void) SetEnvironmentVariableW(platf::winlogon_broker::kAuthSecretOneTimePipeEnvW, handle_digits);
    platf::winlogon_broker::scrub_sensitive_memory(handle_digits, sizeof(handle_digits));

    const bool ok = fn_spawn(child_read_pipe);

    (void) SetEnvironmentVariableW(platf::winlogon_broker::kAuthSecretOneTimePipeEnvW, nullptr);
    CloseHandle(child_read_pipe);
    return ok;
  }

  inline bool ApplyLeastPrivilegeServiceDaclToInstalledService(const char *service_name_ascii) noexcept {
    SC_HANDLE scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
    if (!scm) return false;

    wchar_t primary_w[128] {};
    ascii_to_wide_fixed(service_name_ascii, primary_w);
    const wchar_t *candidates[] = {
      primary_w,
      L"ApolloService",
      L"VibepolloService",
      L"SunshineService",
      L"VibeshineService"
    };

    bool any_applied = false;
    for (std::size_t idx = 0; idx < std::size(candidates); ++idx) {
      const wchar_t *name_w = candidates[idx];
      if (!name_w || name_w[0] == L'\0') continue;
      bool duplicate = false;
      for (std::size_t prev = 0; prev < idx; ++prev) {
        if (candidates[prev] && wide_ascii_iequals(candidates[prev], name_w)) {
          duplicate = true;
          break;
        }
      }
      if (duplicate) continue;

      SC_HANDLE svc = OpenServiceW(scm, name_w, READ_CONTROL | WRITE_DAC);
      if (!svc) continue;
      if (ApplyLeastPrivilegeServiceDacl(svc)) {
        any_applied = true;
      }
      CloseServiceHandle(svc);
    }
    CloseServiceHandle(scm);
    return any_applied;
  }

  inline bool EnsureBrokerServiceInstalledAndConfigured(const char *service_name_ascii, DWORD desired_start_type) noexcept {
    SC_HANDLE scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE);
    if (!scm) return false;

    wchar_t svc_name_w[128] {};
    ascii_to_wide_fixed(service_name_ascii, svc_name_w);

    SC_HANDLE svc = OpenServiceW(scm, svc_name_w, SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG | READ_CONTROL | WRITE_DAC | SERVICE_START);
    if (!svc) {
      std::array<wchar_t, 4096> exe_path {};
      const DWORD path_len = GetModuleFileNameW(nullptr, exe_path.data(), static_cast<DWORD>(exe_path.size()));
      if (path_len == 0 || path_len >= exe_path.size()) {
        CloseServiceHandle(scm);
        return false;
      }
      std::wstring quoted_bin = L"\"";
      quoted_bin.append(exe_path.data(), path_len);
      quoted_bin += L"\"";

      svc = CreateServiceW(
        scm,
        svc_name_w,
        L"Vibepollo Secure Desktop & Display Broker",
        SERVICE_ALL_ACCESS,
        SERVICE_WIN32_OWN_PROCESS,
        desired_start_type,
        SERVICE_ERROR_NORMAL,
        quoted_bin.c_str(),
        nullptr,
        nullptr,
        nullptr,
        nullptr,
        nullptr
      );
      if (!svc) {
        CloseServiceHandle(scm);
        return false;
      }
    } else if (desired_start_type != SERVICE_NO_CHANGE) {
      if (!ChangeServiceConfigW(
            svc, SERVICE_NO_CHANGE, desired_start_type, SERVICE_NO_CHANGE,
            nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr)) {
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        return false;
      }
    }

    const bool dacl_ok = ApplyLeastPrivilegeServiceDacl(svc);
    SERVICE_STATUS st {};
    if (QueryServiceStatus(svc, &st) && st.dwCurrentState == SERVICE_STOPPED) {
      (void) StartServiceW(svc, 0, nullptr);
    }

    CloseServiceHandle(svc);
    CloseServiceHandle(scm);
    return dacl_ok;
  }

  inline int TryHandleAdminCliArgs(int argc, char *argv[], const char *service_name_ascii) noexcept {
    if (argc < 2) return -1;
    const std::string_view arg1(argv[1]);
    if (arg1 == "--set-autostart=auto") {
      return EnsureBrokerServiceInstalledAndConfigured(service_name_ascii, SERVICE_AUTO_START) ? 0 : 2;
    }
    if (arg1 == "--set-autostart=manual" ||
        arg1 == "--install-broker-demand" ||
        arg1 == "--install-broker") {
      return EnsureBrokerServiceInstalledAndConfigured(service_name_ascii, SERVICE_DEMAND_START) ? 0 : 2;
    }
    if (arg1 == "--grant-user-start-dacl") {
      return ApplyLeastPrivilegeServiceDaclToInstalledService(service_name_ascii) ? 0 : 2;
    }
    if (arg1 == "--uninstall-broker") {
      SC_HANDLE scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
      if (!scm) return 2;
      wchar_t svc_name_w[128] {};
      ascii_to_wide_fixed(service_name_ascii, svc_name_w);
      SC_HANDLE svc = OpenServiceW(scm, svc_name_w, SERVICE_STOP | DELETE | SERVICE_QUERY_STATUS);
      if (!svc) {
        CloseServiceHandle(scm);
        return (GetLastError() == ERROR_SERVICE_DOES_NOT_EXIST) ? 0 : 2;
      }
      SERVICE_STATUS st {};
      (void) ControlService(svc, SERVICE_CONTROL_STOP, &st);
      const BOOL deleted = DeleteService(svc);
      CloseServiceHandle(svc);
      CloseServiceHandle(scm);
      return deleted ? 0 : 2;
    }
    return -1;
  }

  inline bool probe_named_event_signaled(const wchar_t *event_name) noexcept {
    HANDLE ev = OpenEventW(SYNCHRONIZE, FALSE, event_name);
    if (!ev) return false;
    const bool signaled = (WaitForSingleObject(ev, 0) == WAIT_OBJECT_0);
    CloseHandle(ev);
    return signaled;
  }

  inline bool IsUserLaunchedHostAlreadyActive(DWORD session_id) noexcept {
    wchar_t global_ev[96] {};
    platf::winlogon_broker::format_global_active_host_event_name(session_id, global_ev);
    if (probe_named_event_signaled(global_ev)) return true;

    HANDLE user_tok = nullptr;
    if (WTSQueryUserToken(session_id, &user_tok) && user_tok != nullptr) {
      bool local_signaled = false;
      if (ImpersonateLoggedOnUser(user_tok)) {
        wchar_t local_ev[96] {};
        platf::winlogon_broker::format_local_active_host_event_name(session_id, local_ev);
        local_signaled = probe_named_event_signaled(local_ev);
        if (!RevertToSelf()) {
          TerminateProcess(GetCurrentProcess(), GetLastError());
        }
      }
      CloseHandle(user_tok);
      if (local_signaled) return true;
    }
    return false;
  }

  inline HANDLE BuildLeastPrivilegeHostToken(
    DWORD console_session_id,
    HANDLE system_session_token,
    bool &out_is_prelogin
  ) noexcept {
    out_is_prelogin = false;

    HANDLE user_tok = nullptr;
    if (WTSQueryUserToken(console_session_id, &user_tok) && user_tok != nullptr) {
      TOKEN_ELEVATION_TYPE elev_type = TokenElevationTypeDefault;
      DWORD ret_len = 0;
      if (GetTokenInformation(user_tok, TokenElevationType, &elev_type, sizeof(elev_type), &ret_len) &&
          elev_type == TokenElevationTypeFull) {
        TOKEN_LINKED_TOKEN linked {};
        if (GetTokenInformation(user_tok, TokenLinkedToken, &linked, sizeof(linked), &ret_len) &&
            linked.LinkedToken != nullptr) {
          HANDLE primary_lua = nullptr;
          if (DuplicateTokenEx(linked.LinkedToken, TOKEN_ALL_ACCESS, nullptr, SecurityImpersonation, TokenPrimary, &primary_lua)) {
            CloseHandle(linked.LinkedToken);
            CloseHandle(user_tok);
            return primary_lua;
          }
          CloseHandle(linked.LinkedToken);
        }
      }

      HANDLE primary_user = nullptr;
      if (DuplicateTokenEx(user_tok, TOKEN_ALL_ACCESS, nullptr, SecurityImpersonation, TokenPrimary, &primary_user)) {
        CloseHandle(user_tok);
        return primary_user;
      }
      CloseHandle(user_tok);
    }

    out_is_prelogin = true;
    std::vector<LUID_AND_ATTRIBUTES> del_privs;
    del_privs.reserve(platf::winlogon_broker::kStrippedHostPrivilegesW.size());
    for (const wchar_t *priv_name : platf::winlogon_broker::kStrippedHostPrivilegesW) {
      LUID luid {};
      if (LookupPrivilegeValueW(nullptr, priv_name, &luid)) {
        del_privs.push_back(LUID_AND_ATTRIBUTES {luid, 0});
      }
    }

    BYTE admin_sid_buf[SECURITY_MAX_SID_SIZE] {};
    DWORD admin_sid_cb = sizeof(admin_sid_buf);
    SID_AND_ATTRIBUTES disable_sids[1] {};
    DWORD disable_sid_count = 0;
    if (CreateWellKnownSid(WinBuiltinAdministratorsSid, nullptr, admin_sid_buf, &admin_sid_cb)) {
      disable_sids[0].Sid = admin_sid_buf;
      disable_sids[0].Attributes = 0;
      disable_sid_count = 1;
    }

    HANDLE sandbox_tok = nullptr;
    if (!CreateRestrictedToken(
          system_session_token,
          DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
          disable_sid_count,
          disable_sid_count ? disable_sids : nullptr,
          static_cast<DWORD>(del_privs.size()),
          del_privs.empty() ? nullptr : del_privs.data(),
          0,
          nullptr,
          &sandbox_tok)) {
      return nullptr;
    }

    PSID medium_sid = nullptr;
    if (ConvertStringSidToSidW(L"S-1-16-8192", &medium_sid)) {
      TOKEN_MANDATORY_LABEL tml {};
      tml.Label.Attributes = SE_GROUP_INTEGRITY;
      tml.Label.Sid = medium_sid;
      (void) SetTokenInformation(
        sandbox_tok,
        TokenIntegrityLevel,
        &tml,
        sizeof(TOKEN_MANDATORY_LABEL) + GetLengthSid(medium_sid)
      );
      LocalFree(medium_sid);
    }
    return sandbox_tok;
  }

  class ScopedWinlogonAgentProcess {
  public:
    ScopedWinlogonAgentProcess() = default;

    void set_custom_agent_binary(std::wstring exe_path, std::wstring extra_args = L"--winlogon-agent") {
      custom_exe_path_ = std::move(exe_path);
      custom_extra_args_ = std::move(extra_args);
    }

    [[nodiscard]] bool is_alive_in_session(DWORD session_id, DWORD client_session_id = 0xFFFFFFFFU) const noexcept {
      const DWORD eff_client = (client_session_id == 0xFFFFFFFFU) ? session_id : client_session_id;
      return proc_ != nullptr &&
             session_id_ == session_id &&
             client_session_id_ == eff_client &&
             WaitForSingleObject(proc_, 0) != WAIT_OBJECT_0;
    }

    bool ensure_running(
      DWORD session_id,
      HANDLE system_session_token,
      bool service_owns_child_host = false,
      DWORD client_session_id = 0xFFFFFFFFU
    ) noexcept {
      const DWORD eff_client = (client_session_id == 0xFFFFFFFFU) ? session_id : client_session_id;
      if (is_alive_in_session(session_id, eff_client)) {
        return true;
      }
      const bool preserve_secret = service_owns_child_host &&
                                   session_auth_secret_ != 0ULL &&
                                   client_session_id_ == eff_client;
      stop_process_only();
      if (!preserve_secret) {
        platf::winlogon_broker::scrub_sensitive_memory(&session_auth_secret_, sizeof(session_auth_secret_));
        client_session_id_ = 0xFFFFFFFFU;
      }
      return spawn_fresh(session_id, eff_client, system_session_token, service_owns_child_host);
    }

    bool start(HANDLE system_session_token) noexcept {
      return ensure_running(WTSGetActiveConsoleSessionId(), system_session_token, false);
    }

    void stop() noexcept {
      stop_process_only();
      platf::winlogon_broker::scrub_sensitive_memory(&session_auth_secret_, sizeof(session_auth_secret_));
      client_session_id_ = 0xFFFFFFFFU;
    }

    [[nodiscard]] HANDLE process_handle() const noexcept { return proc_; }
    [[nodiscard]] DWORD active_session_id() const noexcept { return session_id_; }
    [[nodiscard]] DWORD active_client_session_id() const noexcept { return client_session_id_; }
    [[nodiscard]] uint64_t active_session_auth_secret() const noexcept { return session_auth_secret_; }

    ~ScopedWinlogonAgentProcess() {
      stop();
    }

  private:
    void stop_process_only() noexcept {
      if (proc_) {
        if (WaitForSingleObject(proc_, 0) != WAIT_OBJECT_0) {
          if (stop_event_) {
            SetEvent(stop_event_);
          }
          const DWORD pipe_sid = (client_session_id_ != 0xFFFFFFFFU) ? client_session_id_ : session_id_;
          if (pipe_sid != 0xFFFFFFFFU) {
            wchar_t in_pipe[96] {}, vr_pipe[96] {};
            platf::winlogon_broker::format_broker_input_pipe_path(pipe_sid, in_pipe);
            platf::winlogon_broker::format_broker_vram_pipe_path(pipe_sid, vr_pipe);
            poke_pipe_nonblocking(in_pipe);
            poke_pipe_nonblocking(vr_pipe);
          }

          if (WaitForSingleObject(proc_, 150) != WAIT_OBJECT_0) {
            TerminateProcess(proc_, 0);
            WaitForSingleObject(proc_, 3000);
          }
        }
        CloseHandle(proc_);
        proc_ = nullptr;
      }
      if (stop_event_) {
        CloseHandle(stop_event_);
        stop_event_ = nullptr;
      }
      if (job_) {
        CloseHandle(job_);
        job_ = nullptr;
      }
      session_id_ = 0xFFFFFFFFU;
    }

    static void poke_pipe_nonblocking(const wchar_t *pipe_path) noexcept {
      HANDLE h = CreateFileW(
        pipe_path,
        GENERIC_READ | GENERIC_WRITE,
        0,
        nullptr,
        OPEN_EXISTING,
        SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
        nullptr
      );
      if (h != INVALID_HANDLE_VALUE) {
        CloseHandle(h);
      }
    }

    bool spawn_fresh(
      DWORD session_id,
      DWORD client_session_id,
      HANDLE system_session_token,
      bool service_owns_child_host
    ) noexcept {
      stop_event_ = platf::winlogon_broker::create_system_only_graceful_stop_event(session_id);
      if (stop_event_) {
        ResetEvent(stop_event_);
      }

      job_ = CreateJobObjectW(nullptr, nullptr);
      if (!job_) {
        if (stop_event_) { CloseHandle(stop_event_); stop_event_ = nullptr; }
        return false;
      }
      JOBOBJECT_EXTENDED_LIMIT_INFORMATION jinfo {};
      jinfo.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
      if (!SetInformationJobObject(job_, JobObjectExtendedLimitInformation, &jinfo, sizeof(jinfo))) {
        CloseHandle(job_);
        job_ = nullptr;
        if (stop_event_) { CloseHandle(stop_event_); stop_event_ = nullptr; }
        return false;
      }

      if (service_owns_child_host) {
        if (session_auth_secret_ == 0ULL || client_session_id_ != client_session_id) {
          session_auth_secret_ = GenerateEphemeralSessionAuthSecret();
        }
      } else {
        platf::winlogon_broker::scrub_sensitive_memory(&session_auth_secret_, sizeof(session_auth_secret_));
      }

      PROCESS_INFORMATION pi {};
      const auto do_spawn = [&](HANDLE inherited_secret_pipe) noexcept -> bool {
        STARTUPINFOW si {};
        si.cb = sizeof(si);
        si.lpDesktop = const_cast<LPWSTR>(L"winsta0\\winlogon");
        const wchar_t *app_path = custom_exe_path_.empty()
                                    ? L"tools\\vibepollo_winlogon_agent.exe"
                                    : custom_exe_path_.c_str();
        std::wstring cmd = L"\"";
        cmd += app_path;
        cmd += L"\"";
        if (!custom_exe_path_.empty() && !custom_extra_args_.empty()) {
          cmd += L" ";
          cmd += custom_extra_args_;
        }
        if (client_session_id != session_id) {
          cmd += L" --client-session ";
          cmd += std::to_wstring(client_session_id);
        }
        const BOOL inherit_flag = (inherited_secret_pipe != nullptr) ? TRUE : FALSE;

        if (!CreateProcessAsUserW(
              system_session_token,
              app_path,
              cmd.data(),
              nullptr,
              nullptr,
              inherit_flag,
              CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW | CREATE_SUSPENDED,
              nullptr,
              nullptr,
              &si,
              &pi)) {
          si.lpDesktop = const_cast<LPWSTR>(L"winsta0\\default");
          if (!CreateProcessAsUserW(
                system_session_token,
                app_path,
                cmd.data(),
                nullptr,
                nullptr,
                inherit_flag,
                CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW | CREATE_SUSPENDED,
                nullptr,
                nullptr,
                &si,
                &pi)) {
            return false;
          }
        }
        return true;
      };

      const bool spawned = (session_auth_secret_ != 0ULL)
                             ? SpawnWithOneTimeAnonymousAuthPipe(session_auth_secret_, do_spawn)
                             : do_spawn(nullptr);
      if (!spawned) {
        CloseHandle(job_);
        job_ = nullptr;
        if (stop_event_) { CloseHandle(stop_event_); stop_event_ = nullptr; }
        return false;
      }

      (void) ApplyAntiSameUidInjectionProcessDacl(pi.hProcess);
      (void) AssignProcessToJobObject(job_, pi.hProcess);
      ResumeThread(pi.hThread);
      CloseHandle(pi.hThread);
      proc_ = pi.hProcess;
      session_id_ = session_id;
      client_session_id_ = client_session_id;
      return true;
    }

    HANDLE job_ = nullptr;
    HANDLE proc_ = nullptr;
    HANDLE stop_event_ = nullptr;
    DWORD session_id_ = 0xFFFFFFFFU;
    DWORD client_session_id_ = 0xFFFFFFFFU;
    uint64_t session_auth_secret_ = 0ULL;
    std::wstring custom_exe_path_;
    std::wstring custom_extra_args_;
  };

}  // namespace service_broker
