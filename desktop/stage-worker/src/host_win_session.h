/**
 * @file desktop/stage-worker/src/host_win_session.h
 * @brief Windows multi-user host state directory (`%PROGRAMDATA%\VVRemote`) with shared
 *        multi-session DACL + automatic `%APPDATA%` migration, active interactive WTS session
 *        arbitration (physical console + RDP `WTSActive`), and cross-session graceful stop events.
 */
#pragma once

#include <cstdint>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <string>

#if defined(_WIN32)
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <aclapi.h>
  #include <sddl.h>
  #include <wtsapi32.h>
#endif

namespace vibe::host_daemon::win_session {

  inline void apply_shared_host_acl(const std::filesystem::path &target) noexcept {
#if defined(_WIN32)
    std::error_code ec;
    if (!std::filesystem::exists(target, ec)) {
      return;
    }
    // Grant SYSTEM (SY) and Administrators (BA) Full Control, and all logged-in
    // Authenticated Users (AU) Read/Write/Execute/Delete/Modify inheritance so switching
    // between Windows user accounts (including Medium-IL LUA & Standard Users) preserves
    // the exact same machine Ed25519 host identity and authorized client list.
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          L"D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)(A;OICI;GRGWGXSD;;;AU)",
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      return;
    }
    BOOL dacl_present = FALSE;
    BOOL dacl_defaulted = FALSE;
    PACL dacl = nullptr;
    if (GetSecurityDescriptorDacl(sd, &dacl_present, &dacl, &dacl_defaulted) && dacl_present && dacl != nullptr) {
      std::wstring wide = target.wstring();
      (void) SetNamedSecurityInfoW(
        wide.data(),
        SE_FILE_OBJECT,
        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
        nullptr,
        nullptr,
        dacl,
        nullptr
      );
    }
    LocalFree(sd);
#else
    (void) target;
#endif
  }

  inline void migrate_legacy_per_user_host_files(
    const std::filesystem::path &shared_dir,
    const std::filesystem::path &per_user_dir
  ) noexcept {
#if defined(_WIN32)
    std::error_code ec;
    const auto shared_key = shared_dir / "host_identity.pkcs8";
    const auto shared_state = shared_dir / "host_daemon_state.json";
    const bool need_key = !std::filesystem::exists(shared_key, ec);
    const bool need_state = !std::filesystem::exists(shared_state, ec);
    if (!need_key && !need_state) {
      return;
    }

    auto try_copy_from = [&](const std::filesystem::path &candidate_dir) -> bool {
      if (candidate_dir.empty() || !std::filesystem::is_directory(candidate_dir, ec)) {
        return false;
      }
      bool copied_any = false;
      if (!std::filesystem::exists(shared_key, ec) &&
          std::filesystem::is_regular_file(candidate_dir / "host_identity.pkcs8", ec)) {
        if (std::filesystem::copy_file(
              candidate_dir / "host_identity.pkcs8", shared_key,
              std::filesystem::copy_options::skip_existing, ec
            )) {
          apply_shared_host_acl(shared_key);
          copied_any = true;
        }
      }
      if (!std::filesystem::exists(shared_state, ec) &&
          std::filesystem::is_regular_file(candidate_dir / "host_daemon_state.json", ec)) {
        if (std::filesystem::copy_file(
              candidate_dir / "host_daemon_state.json", shared_state,
              std::filesystem::copy_options::skip_existing, ec
            )) {
          apply_shared_host_acl(shared_state);
          copied_any = true;
        }
      }
      return copied_any;
    };

    (void) try_copy_from(per_user_dir);
    if (std::filesystem::exists(shared_key, ec) && std::filesystem::exists(shared_state, ec)) {
      return;
    }

    wchar_t sys_drive[MAX_PATH] = {};
    const DWORD n = GetEnvironmentVariableW(L"SystemDrive", sys_drive, MAX_PATH);
    const std::filesystem::path users_root = (n > 0 && n < MAX_PATH)
      ? (std::filesystem::path(sys_drive) / "Users")
      : std::filesystem::path(L"C:\\Users");
    if (!std::filesystem::is_directory(users_root, ec)) {
      return;
    }
    std::filesystem::path best_dir;
    std::filesystem::file_time_type best_mtime {};
    bool has_best = false;
    for (const auto &entry : std::filesystem::directory_iterator(users_root, ec)) {
      if (!entry.is_directory(ec)) continue;
      const auto cand = entry.path() / "AppData" / "Roaming" / "VVRemote";
      const auto cand_state = cand / "host_daemon_state.json";
      const auto cand_key = cand / "host_identity.pkcs8";
      const auto probe = std::filesystem::is_regular_file(cand_state, ec) ? cand_state
                       : (std::filesystem::is_regular_file(cand_key, ec) ? cand_key : std::filesystem::path {});
      if (probe.empty()) continue;
      const auto mtime = std::filesystem::last_write_time(probe, ec);
      if (!ec && (!has_best || mtime > best_mtime)) {
        best_mtime = mtime;
        best_dir = cand;
        has_best = true;
      }
    }
    if (has_best) {
      (void) try_copy_from(best_dir);
    }
#else
    (void) shared_dir;
    (void) per_user_dir;
#endif
  }

  inline std::filesystem::path resolve_shared_host_config_dir(
    const std::filesystem::path &per_user_fallback
  ) {
    if (const char *override_dir = std::getenv("VIBE_HOST_CONFIG_DIR");
        override_dir != nullptr && override_dir[0] != '\0') {
      std::error_code ec;
      std::filesystem::path custom(override_dir);
      std::filesystem::create_directories(custom, ec);
      return custom;
    }
#if defined(_WIN32)
    wchar_t prog_data[MAX_PATH] = {};
    const DWORD n = GetEnvironmentVariableW(L"PROGRAMDATA", prog_data, MAX_PATH);
    const std::filesystem::path shared_dir = (n > 0 && n < MAX_PATH)
      ? (std::filesystem::path(prog_data) / "VVRemote")
      : std::filesystem::path(L"C:\\ProgramData\\VVRemote");
    std::error_code ec;
    std::filesystem::create_directories(shared_dir, ec);
    apply_shared_host_acl(shared_dir);

    const auto probe_path = shared_dir / (".acl_probe_" + std::to_string(GetCurrentProcessId()));
    {
      std::ofstream probe(probe_path, std::ios::binary | std::ios::trunc);
      if (!probe.is_open()) {
        return per_user_fallback;
      }
      probe << "ok";
    }
    std::filesystem::remove(probe_path, ec);

    migrate_legacy_per_user_host_files(shared_dir, per_user_fallback);
    apply_shared_host_acl(shared_dir / "host_identity.pkcs8");
    apply_shared_host_acl(shared_dir / "host_daemon_state.json");
    return shared_dir;
#else
    return per_user_fallback;
#endif
  }

#if defined(_WIN32)
  inline DWORD current_session_id() noexcept {
    DWORD sid = 0;
    return ProcessIdToSessionId(GetCurrentProcessId(), &sid) ? sid : 0;
  }

  inline bool session_has_logged_in_user(DWORD session_id) noexcept {
    if (session_id == 0U || session_id == 0xFFFFFFFFU) {
      return false;
    }
    LPWSTR user_buf = nullptr;
    DWORD bytes = 0;
    const BOOL ok = WTSQuerySessionInformationW(
      WTS_CURRENT_SERVER_HANDLE, session_id, WTSUserName, &user_buf, &bytes
    );
    const bool has_user = ok && user_buf != nullptr && user_buf[0] != L'\0';
    if (user_buf != nullptr) {
      WTSFreeMemory(user_buf);
    }
    return has_user;
  }

  inline DWORD resolve_active_interactive_session_id() noexcept {
    PWTS_SESSION_INFOW sessions = nullptr;
    DWORD count = 0;
    if (WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &sessions, &count) && sessions != nullptr) {
      DWORD active_found = 0xFFFFFFFFU;
      for (DWORD i = 0; i < count; ++i) {
        if (sessions[i].SessionId != 0U && sessions[i].SessionId != 0xFFFFFFFFU &&
            sessions[i].State == WTSActive) {
          active_found = sessions[i].SessionId;
          break;
        }
      }
      WTSFreeMemory(sessions);
      if (active_found != 0xFFFFFFFFU) {
        return active_found;
      }
    }
    return WTSGetActiveConsoleSessionId();
  }

  inline bool is_current_session_wts_active() noexcept {
    const DWORD my_sid = current_session_id();
    if (my_sid == 0U) {
      return true;
    }
    LPWSTR state_buf = nullptr;
    DWORD bytes = 0;
    if (WTSQuerySessionInformationW(
          WTS_CURRENT_SERVER_HANDLE, my_sid, WTSConnectState, &state_buf, &bytes) &&
        state_buf != nullptr) {
      const auto st = *reinterpret_cast<const WTS_CONNECTSTATE_CLASS *>(state_buf);
      WTSFreeMemory(state_buf);
      return st == WTSActive;
    }
    return WTSGetActiveConsoleSessionId() == my_sid;
  }

  inline bool is_this_daemon_active_session_owner(bool preserve_active_stream = false) noexcept {
    if (preserve_active_stream) {
      return true;
    }
    const DWORD my_sid = current_session_id();
    if (my_sid == 0U) {
      return true;
    }
    PWTS_SESSION_INFOW sessions = nullptr;
    DWORD count = 0;
    if (WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &sessions, &count) && sessions != nullptr) {
      bool self_active = false;
      bool other_logged_in_active = false;
      for (DWORD i = 0; i < count; ++i) {
        const DWORD sid = sessions[i].SessionId;
        if (sid == 0U || sid == 0xFFFFFFFFU || sessions[i].State != WTSActive) {
          continue;
        }
        if (sid == my_sid) {
          self_active = true;
        } else if (session_has_logged_in_user(sid)) {
          other_logged_in_active = true;
        }
      }
      WTSFreeMemory(sessions);
      if (self_active) return true;
      if (other_logged_in_active) return false;
    }
    const DWORD console_sid = WTSGetActiveConsoleSessionId();
    if (console_sid == my_sid) {
      return true;
    }
    if (console_sid != 0U && console_sid != 0xFFFFFFFFU && session_has_logged_in_user(console_sid)) {
      return false;
    }
    return true;
  }

  inline std::wstring session_active_stream_event_name(DWORD session_id, bool global_ns) {
    return (global_ns ? L"Global\\VVRemoteActiveStream_s" : L"Local\\VVRemoteActiveStream_s") +
           std::to_wstring(session_id);
  }

  inline HANDLE create_session_active_stream_event(DWORD session_id) noexcept {
    SECURITY_ATTRIBUTES sa {};
    sa.nLength = sizeof(sa);
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (ConvertStringSecurityDescriptorToSecurityDescriptorW(
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x00100000;;;AU)", SDDL_REVISION_1, &sd, nullptr)) {
      sa.lpSecurityDescriptor = sd;
    }
    HANDLE ev = CreateEventW(
      sd != nullptr ? &sa : nullptr, TRUE, FALSE, session_active_stream_event_name(session_id, true).c_str()
    );
    if (ev == nullptr) {
      ev = CreateEventW(
        sd != nullptr ? &sa : nullptr, TRUE, FALSE, session_active_stream_event_name(session_id, false).c_str()
      );
    }
    if (sd != nullptr) LocalFree(sd);
    return ev;
  }

  inline bool is_session_stream_active(DWORD session_id) noexcept {
    if (session_id == 0U || session_id == 0xFFFFFFFFU) return false;
    for (bool global_ns : {true, false}) {
      HANDLE ev = OpenEventW(SYNCHRONIZE, FALSE, session_active_stream_event_name(session_id, global_ns).c_str());
      if (ev != nullptr) {
        const bool signaled = (WaitForSingleObject(ev, 0) == WAIT_OBJECT_0);
        CloseHandle(ev);
        if (signaled) return true;
      }
    }
    return false;
  }

  inline std::wstring session_stop_event_name(DWORD session_id, bool global_ns) {
    return (global_ns ? L"Global\\VVRemoteHostStop_s" : L"Local\\VVRemoteHostStop_s") +
           std::to_wstring(session_id);
  }

  inline HANDLE create_session_update_event(DWORD session_id) noexcept {
    const std::wstring name = L"Global\\VVRemoteHostUpdate_s" + std::to_wstring(session_id);
    PSECURITY_DESCRIPTOR sd = nullptr;
    // Only the owner, local system and an elevated installer may signal maintenance.
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)", SDDL_REVISION_1, &sd, nullptr)) return nullptr;
    SECURITY_ATTRIBUTES sa {sizeof(SECURITY_ATTRIBUTES), sd, FALSE};
    HANDLE ev = CreateEventW(&sa, FALSE, FALSE, name.c_str());
    LocalFree(sd);
    return ev;
  }

  inline HANDLE create_session_stop_event(DWORD session_id) noexcept {
    SECURITY_ATTRIBUTES sa {};
    sa.nLength = sizeof(sa);
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (ConvertStringSecurityDescriptorToSecurityDescriptorW(
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;AU)", SDDL_REVISION_1, &sd, nullptr)) {
      sa.lpSecurityDescriptor = sd;
    }
    HANDLE ev = CreateEventW(
      sd != nullptr ? &sa : nullptr, TRUE, FALSE, session_stop_event_name(session_id, true).c_str()
    );
    if (ev == nullptr) {
      ev = CreateEventW(
        sd != nullptr ? &sa : nullptr, TRUE, FALSE, session_stop_event_name(session_id, false).c_str()
      );
    }
    if (sd != nullptr) {
      LocalFree(sd);
    }
    return ev;
  }

  inline bool signal_session_stop_event(DWORD session_id) noexcept {
    for (bool global_ns : {true, false}) {
      HANDLE ev = OpenEventW(
        EVENT_MODIFY_STATE, FALSE, session_stop_event_name(session_id, global_ns).c_str()
      );
      if (ev != nullptr) {
        const BOOL ok = SetEvent(ev);
        CloseHandle(ev);
        if (ok) return true;
      }
    }
    return false;
  }
#elif defined(__APPLE__)
  }  // namespace vibe::host_daemon::win_session
  #include <CoreGraphics/CoreGraphics.h>
  namespace vibe::host_daemon::win_session {
  inline bool is_current_session_wts_active() noexcept {
    CFDictionaryRef dict = CGSessionCopyCurrentDictionary();
    if (!dict) return true;
    bool on_console = true;
    if (const void *val = CFDictionaryGetValue(dict, kCGSessionOnConsoleKey);
        val && CFGetTypeID(val) == CFBooleanGetTypeID()) {
      on_console = CFBooleanGetValue(static_cast<CFBooleanRef>(val));
    }
    CFRelease(dict);
    return on_console;
  }
  inline bool is_this_daemon_active_session_owner(bool = false) noexcept {
    return is_current_session_wts_active();
  }
#else
  inline bool is_current_session_wts_active() noexcept {
    return true;
  }
  inline bool is_this_daemon_active_session_owner(bool = false) noexcept {
    return true;
  }
#endif

}  // namespace vibe::host_daemon::win_session
