/**
 * @file desktop/stage-worker/src/host_win_service.cpp
 * @brief Windows Session-0 `VVRemoteHostService` supervisor + embedded `--winlogon-agent`:
 *        - Self-heals `VVRemoteHostService` DACL (`kInteractiveStartOnlyServiceSddlW`) so unprivileged
 *          interactive sessions can start the service without UAC prompts.
 *        - Supervises `vv-host-daemon.exe --winlogon-agent` as `NT AUTHORITY\SYSTEM` inside the active
 *          interactive session (`TokenSessionId`) for zero-copy `winsta0\Winlogon` DXGI capture and
 *          `SendInput` / synthetic touch/pen injection on UAC & Lock Screen.
 *        - Spawns `vv-host-daemon.exe` under a least-privilege user LUA primary token (or a restricted
 *          Medium-IL pre-login token before logon) paired via a one-time anonymous pipe `64-bit auth_secret`,
 *          while also supporting already-running user-launched `vv-host-daemon.exe` instances.
 */
#include "host_win_service.h"

#if defined(_WIN32)
  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <winsvc.h>
  #include <userenv.h>
  #include <wtsapi32.h>

  #include <array>
  #include <string>

  #include "host_win_session.h"
  #include "src/platform/windows/winlogon_broker_client.h"
  #include "tools/service_broker_helper.h"

  #define VIBE_HOST_EMBEDDED_WINLOGON_AGENT 1
  #include "tools/vibepollo_winlogon_agent.cpp"

namespace vibe::host_daemon::win_service {

  namespace {

    constexpr const char *kVvHostServiceNameAscii = "VVRemoteHostService";
    constexpr const wchar_t *kVvHostServiceNameW = L"VVRemoteHostService";

    std::atomic<bool> *g_stop_flag_ptr = nullptr;
    SERVICE_STATUS_HANDLE g_svc_status_handle = nullptr;
    HANDLE g_svc_stop_event = nullptr;
    HANDLE g_svc_session_change_event = nullptr;

    void report_win_service_status(DWORD current_state, DWORD win32_exit_code, DWORD wait_hint_ms) noexcept {
      if (g_svc_status_handle == nullptr) {
        return;
      }
      static DWORD check_point = 1;
      SERVICE_STATUS st {};
      st.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
      st.dwCurrentState = current_state;
      st.dwControlsAccepted = current_state == SERVICE_RUNNING ? (SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE) : 0;
      st.dwWin32ExitCode = win32_exit_code;
      st.dwWaitHint = wait_hint_ms;
      st.dwCheckPoint = (current_state == SERVICE_RUNNING || current_state == SERVICE_STOPPED) ? 0 : check_point++;
      SetServiceStatus(g_svc_status_handle, &st);
    }

    DWORD WINAPI win_service_ctrl_handler(DWORD ctrl, DWORD ev_type, LPVOID ev_data, LPVOID /*ctx*/) {
      if (ctrl == SERVICE_CONTROL_SESSIONCHANGE) {
        if (ev_type == WTS_SESSION_LOGOFF && ev_data != nullptr) {
          const auto sid = static_cast<WTSSESSION_NOTIFICATION *>(ev_data)->dwSessionId;
          if (sid != 0U && sid != 0xFFFFFFFFU) {
            (void) win_session::signal_session_stop_event(sid);
          }
        }
        if (g_svc_session_change_event != nullptr) {
          SetEvent(g_svc_session_change_event);
        }
        return NO_ERROR;
      }
      if (ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN) {
        report_win_service_status(SERVICE_STOP_PENDING, NO_ERROR, 3000);
        if (g_stop_flag_ptr != nullptr) {
          g_stop_flag_ptr->store(true, std::memory_order_release);
        }
        if (g_svc_stop_event != nullptr) {
          SetEvent(g_svc_stop_event);
        }
        return NO_ERROR;
      }
      return NO_ERROR;
    }

    HANDLE duplicate_session_system_token(DWORD session_id) noexcept {
      HANDLE current_token = nullptr;
      if (!OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &current_token)) {
        return nullptr;
      }
      HANDLE new_token = nullptr;
      if (!DuplicateTokenEx(
            current_token,
            TOKEN_ALL_ACCESS,
            nullptr,
            SecurityImpersonation,
            TokenPrimary,
            &new_token
          )) {
        CloseHandle(current_token);
        return nullptr;
      }
      CloseHandle(current_token);
      if (!SetTokenInformation(new_token, TokenSessionId, &session_id, sizeof(session_id))) {
        CloseHandle(new_token);
        return nullptr;
      }
      return new_token;
    }

    HANDLE spawn_session_host_daemon(
      const std::wstring &exe_path,
      DWORD session_id,
      HANDLE sys_session_token,
      uint64_t auth_secret,
      bool &out_is_prelogin
    ) noexcept {
      out_is_prelogin = false;
      if (exe_path.empty() || sys_session_token == nullptr) {
        return nullptr;
      }
      HANDLE host_tok = service_broker::BuildLeastPrivilegeHostToken(session_id, sys_session_token, out_is_prelogin);
      if (host_tok == nullptr) {
        return nullptr;
      }
      // Use the same token for the storage grant and the child process.
      if (!host_storage::prepare_service_directory(host_tok)) {
        CloseHandle(host_tok);
        return nullptr;
      }

      PROCESS_INFORMATION pi {};
      const auto do_spawn = [&](HANDLE inherited_secret_pipe) noexcept -> bool {
        std::wstring cmd_line = L"\"";
        cmd_line += exe_path;
        cmd_line += L"\"";

        // Pass bInherit=FALSE so the Session-1 daemon receives the target user's true
        // USERPROFILE / APPDATA / LOCALAPPDATA rather than Session-0 LocalSystem's systemprofile,
        // then append the one-time anonymous auth pipe variable directly into the UTF-16 block.
        std::vector<wchar_t> custom_env;
        if (!out_is_prelogin) {
          LPVOID raw_env = nullptr;
          if (CreateEnvironmentBlock(&raw_env, host_tok, FALSE) && raw_env != nullptr) {
            const auto *p = static_cast<const wchar_t *>(raw_env);
            while (*p != L'\0') {
              const std::size_t entry_len = std::wcslen(p) + 1U;
              constexpr wchar_t config_override[] = L"VIBE_HOST_CONFIG_DIR=";
              if (_wcsnicmp(p, config_override, std::size(config_override) - 1) != 0) {
                custom_env.insert(custom_env.end(), p, p + entry_len);
              }
              p += entry_len;
            }
            DestroyEnvironmentBlock(raw_env);
          }
          if (!custom_env.empty()) {
            if (inherited_secret_pipe != nullptr) {
              wchar_t pipe_kv[96] {};
              const int kv_len = std::swprintf(
                pipe_kv,
                std::size(pipe_kv),
                L"%ls=%llu",
                platf::winlogon_broker::kAuthSecretOneTimePipeEnvW,
                static_cast<unsigned long long>(reinterpret_cast<uintptr_t>(inherited_secret_pipe))
              );
              if (kv_len > 0) {
                custom_env.insert(custom_env.end(), pipe_kv, pipe_kv + kv_len + 1);
              }
              platf::winlogon_broker::scrub_sensitive_memory(pipe_kv, sizeof(pipe_kv));
            }
            custom_env.push_back(L'\0');
          }
        }

        LPVOID env_ptr = custom_env.empty() ? nullptr : custom_env.data();
        STARTUPINFOW si {};
        si.cb = sizeof(si);
        si.lpDesktop = const_cast<LPWSTR>(L"winsta0\\default");
        const BOOL inherit_handles = (inherited_secret_pipe != nullptr) ? TRUE : FALSE;
        const DWORD flags = CREATE_NO_WINDOW | CREATE_SUSPENDED |
                            (env_ptr != nullptr ? CREATE_UNICODE_ENVIRONMENT : 0U);
        BOOL ok = CreateProcessAsUserW(
          host_tok,
          exe_path.c_str(),
          cmd_line.data(),
          nullptr,
          nullptr,
          inherit_handles,
          flags,
          env_ptr,
          nullptr,
          &si,
          &pi
        );
        if (!ok && out_is_prelogin) {
          si.lpDesktop = const_cast<LPWSTR>(L"winsta0\\winlogon");
          ok = CreateProcessAsUserW(
            host_tok,
            exe_path.c_str(),
            cmd_line.data(),
            nullptr,
            nullptr,
            inherit_handles,
            flags,
            env_ptr,
            nullptr,
            &si,
            &pi
          );
        }
        if (!custom_env.empty()) {
          platf::winlogon_broker::scrub_sensitive_memory(
            custom_env.data(),
            custom_env.size() * sizeof(wchar_t)
          );
        }
        return ok != FALSE;
      };

      const bool spawned = (auth_secret != 0ULL) ? service_broker::SpawnWithOneTimeAnonymousAuthPipe(auth_secret, do_spawn) : do_spawn(nullptr);
      CloseHandle(host_tok);
      if (!spawned) {
        return nullptr;
      }

      (void) service_broker::ApplyAntiSameUidInjectionProcessDacl(pi.hProcess);
      ResumeThread(pi.hThread);
      CloseHandle(pi.hThread);
      return pi.hProcess;
    }

    VOID WINAPI win_service_main(DWORD /*argc*/, LPWSTR * /*argv*/) {
      g_svc_status_handle = RegisterServiceCtrlHandlerExW(kVvHostServiceNameW, &win_service_ctrl_handler, nullptr);
      if (g_svc_status_handle == nullptr) {
        return;
      }
      report_win_service_status(SERVICE_START_PENDING, NO_ERROR, 3000);
      // Secure legacy data before starting either agent, even if the interactive
      // desktop is not available yet. The child launch verifies it again.
      SetEnvironmentVariableW(L"VIBE_HOST_CONFIG_DIR", nullptr);
      {
        host_storage::Handle initial_user;
        const DWORD sid = win_session::resolve_active_interactive_session_id();
        if (sid != 0U && sid != 0xFFFFFFFFU) {
          WTSQueryUserToken(sid, &initial_user.value);
        }
        if (!host_storage::prepare_service_directory(initial_user.value)) {
          report_win_service_status(SERVICE_STOPPED, ERROR_ACCESS_DENIED, 0);
          return;
        }
      }
      g_svc_stop_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
      g_svc_session_change_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
      (void) service_broker::ApplyLeastPrivilegeServiceDaclToInstalledService(kVvHostServiceNameAscii);
      report_win_service_status(SERVICE_RUNNING, NO_ERROR, 0);

      std::array<wchar_t, MAX_PATH * 2> raw_exe {};
      const DWORD exe_len = GetModuleFileNameW(nullptr, raw_exe.data(), static_cast<DWORD>(raw_exe.size()));
      const std::wstring exe_path = (exe_len > 0 && exe_len < raw_exe.size()) ? std::wstring(raw_exe.data(), exe_len) : std::wstring {};

      service_broker::ScopedWinlogonAgentProcess winlogon_agent;
      if (!exe_path.empty()) {
        winlogon_agent.set_custom_agent_binary(exe_path, L"--winlogon-agent");
      }

      auto is_external_host_alive_in_session = [](DWORD sid) noexcept -> bool {
        if (sid == 0U || sid == 0xFFFFFFFFU) {
          return false;
        }
        const std::string ctrl_pipe = "\\\\.\\pipe\\vibepollo_local_ctrl_s" + std::to_string(sid);
        return WaitNamedPipeA(ctrl_pipe.c_str(), 15) != FALSE ||
               service_broker::IsUserLaunchedHostAlreadyActive(sid);
      };

      HANDLE child_proc = nullptr;
      DWORD child_session = 0xFFFFFFFFU;
      bool child_is_prelogin = false;
      DWORD external_host_sid = 0xFFFFFFFFU;
      DWORD last_active_sid = 0xFFFFFFFFU;
      bool system_only = false;
      const auto adopt_external_host = [&](DWORD sid) {
        // Never take a SID from an IPC peer or its environment.
        host_storage::Handle token;
        if (WTSQueryUserToken(sid, &token.value) && host_storage::prepare_service_directory(token.value)) {
          external_host_sid = sid;
        }
      };

      auto stop_session_child = [&](HANDLE &proc, DWORD sid) noexcept {
        if (sid != 0xFFFFFFFFU && sid != 0U) {
          (void) win_session::signal_session_stop_event(sid);
        }
        if (proc != nullptr) {
          if (WaitForSingleObject(proc, 2500) == WAIT_TIMEOUT) {
            TerminateProcess(proc, 0);
          }
          CloseHandle(proc);
          proc = nullptr;
        }
        child_session = 0xFFFFFFFFU;
        child_is_prelogin = false;
      };

      while (g_stop_flag_ptr == nullptr || !g_stop_flag_ptr->load(std::memory_order_acquire)) {
        if (child_proc != nullptr && WaitForSingleObject(child_proc, 0) != WAIT_TIMEOUT) {
          CloseHandle(child_proc);
          child_proc = nullptr;
          child_session = 0xFFFFFFFFU;
          child_is_prelogin = false;
        }
        if (external_host_sid != 0xFFFFFFFFU && !is_external_host_alive_in_session(external_host_sid)) {
          external_host_sid = 0xFFFFFFFFU;
        }

        const DWORD active_sid = win_session::resolve_active_interactive_session_id();
        const bool valid_sid = (active_sid != 0U && active_sid != 0xFFFFFFFFU);
        const bool has_user = valid_sid && win_session::session_has_logged_in_user(active_sid);

        if (!valid_sid) {
          if (child_proc != nullptr) {
            stop_session_child(child_proc, child_session);
          } else if (external_host_sid != 0xFFFFFFFFU && !win_session::is_session_stream_active(external_host_sid)) {
            external_host_sid = 0xFFFFFFFFU;
          }
          if (external_host_sid == 0xFFFFFFFFU) {
            winlogon_agent.stop();
            if (!system_only) {
              system_only = host_storage::prepare_service_directory();
            }
          }
          last_active_sid = 0xFFFFFFFFU;
        } else {
          system_only = false;
          if (child_proc == nullptr && external_host_sid == 0xFFFFFFFFU &&
              is_external_host_alive_in_session(active_sid)) {
            adopt_external_host(active_sid);
          }
          DWORD host_sid = (child_proc != nullptr) ? child_session : external_host_sid;
          const bool same_sid_prelogin_upgrade =
            (child_proc != nullptr && host_sid == active_sid && child_is_prelogin && has_user);
          const bool different_logged_in_user =
            (host_sid != 0xFFFFFFFFU && host_sid != active_sid && has_user);
          const bool preserve_live_stream =
            (host_sid != 0xFFFFFFFFU && win_session::is_session_stream_active(host_sid));

          // Never tear down an active stream or pre-login Switch-User password screen (`!has_user`).
          // Instead, bridge the active console session via `--winlogon-agent --client-session <host_sid>`
          // with zero QUIC interruption, and migrate daemon ownership once idle.
          if ((same_sid_prelogin_upgrade || different_logged_in_user) && !preserve_live_stream) {
            stop_session_child(child_proc, host_sid);
            (void) host_storage::prepare_service_directory();
            external_host_sid = 0xFFFFFFFFU;
            host_sid = 0xFFFFFFFFU;
            winlogon_agent.stop();
          }
          last_active_sid = active_sid;

          HANDLE sys_tok = duplicate_session_system_token(active_sid);
          if (sys_tok != nullptr) {
            if (child_proc != nullptr) {
              (void) winlogon_agent.ensure_running(
                active_sid,
                sys_tok,
                true /*service_owns_child_host*/,
                child_session
              );
            } else if (external_host_sid != 0xFFFFFFFFU) {
              if (winlogon_agent.is_alive_in_session(active_sid, external_host_sid) &&
                  winlogon_agent.active_session_auth_secret() != 0ULL) {
                winlogon_agent.stop();
              }
              (void) winlogon_agent.ensure_running(
                active_sid,
                sys_tok,
                false /*service_owns_child_host*/,
                external_host_sid
              );
            } else if (is_external_host_alive_in_session(active_sid)) {
              adopt_external_host(active_sid);
              if (winlogon_agent.is_alive_in_session(active_sid, active_sid) &&
                  winlogon_agent.active_session_auth_secret() != 0ULL) {
                winlogon_agent.stop();
              }
              if (external_host_sid == active_sid) {
                (void) winlogon_agent.ensure_running(
                  active_sid,
                  sys_tok,
                  false /*service_owns_child_host*/,
                  active_sid
                );
              }
            } else {
              if (winlogon_agent.is_alive_in_session(active_sid, active_sid) &&
                  winlogon_agent.active_session_auth_secret() == 0ULL) {
                winlogon_agent.stop();
              }
              if (winlogon_agent.ensure_running(
                    active_sid,
                    sys_tok,
                    true /*service_owns_child_host*/,
                    active_sid
                  )) {
                bool prelogin = false;
                child_proc = spawn_session_host_daemon(
                  exe_path,
                  active_sid,
                  sys_tok,
                  winlogon_agent.active_session_auth_secret(),
                  prelogin
                );
                if (child_proc != nullptr) {
                  child_session = active_sid;
                  child_is_prelogin = prelogin;
                }
              }
            }
            CloseHandle(sys_tok);
          }
        }

        std::array<HANDLE, 4> waits {};
        DWORD wait_count = 0;
        if (g_svc_stop_event != nullptr) {
          waits[wait_count++] = g_svc_stop_event;
        }
        if (g_svc_session_change_event != nullptr) {
          waits[wait_count++] = g_svc_session_change_event;
        }
        if (child_proc != nullptr) {
          waits[wait_count++] = child_proc;
        }
        if (HANDLE agent_h = winlogon_agent.process_handle(); agent_h != nullptr) {
          waits[wait_count++] = agent_h;
        }
        if (wait_count > 0) {
          const DWORD rc = WaitForMultipleObjects(wait_count, waits.data(), FALSE, 1000);
          if (g_svc_stop_event != nullptr && rc == WAIT_OBJECT_0) {
            break;
          }
        } else {
          Sleep(500);
        }
      }

      winlogon_agent.stop();
      stop_session_child(child_proc, child_session != 0xFFFFFFFFU ? child_session : last_active_sid);
      if (g_svc_session_change_event != nullptr) {
        CloseHandle(g_svc_session_change_event);
        g_svc_session_change_event = nullptr;
      }
      if (g_svc_stop_event != nullptr) {
        CloseHandle(g_svc_stop_event);
        g_svc_stop_event = nullptr;
      }
      report_win_service_status(SERVICE_STOPPED, NO_ERROR, 0);
    }

  }  // namespace

  int run_winlogon_agent_cli() noexcept {
    return run_embedded_winlogon_agent();
  }

  int grant_service_user_start_dacl_cli() noexcept {
    return service_broker::ApplyLeastPrivilegeServiceDaclToInstalledService(kVvHostServiceNameAscii) ? 0 : 2;
  }

  bool try_run_windows_host_service(std::atomic<bool> &daemon_stop_flag) noexcept {
    g_stop_flag_ptr = &daemon_stop_flag;
    wchar_t svc_name[] = L"VVRemoteHostService";
    SERVICE_TABLE_ENTRYW table[] = {
      {svc_name, &win_service_main},
      {nullptr, nullptr},
    };
    return StartServiceCtrlDispatcherW(table) != FALSE;
  }

  void register_host_daemon_with_winlogon_broker(bool self_test) noexcept {
    if (self_test) {
      return;
    }
    platf::winlogon_broker::WinlogonBrokerClient::instance().register_active_unprivileged_host();
  }

}  // namespace vibe::host_daemon::win_service

#else

namespace vibe::host_daemon::win_service {

  int run_winlogon_agent_cli() noexcept {
    return 1;
  }

  int grant_service_user_start_dacl_cli() noexcept {
    return 1;
  }

  bool try_run_windows_host_service(std::atomic<bool> &) noexcept {
    return false;
  }

  void register_host_daemon_with_winlogon_broker(bool) noexcept {}

}  // namespace vibe::host_daemon::win_service

#endif
