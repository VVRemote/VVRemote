/**
 * @file desktop/stage-worker/src/host_win_session.h
 * @brief Windows host state, token-scoped permissions, active interactive WTS session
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
  #include "host_win_storage.h"

  #include <sddl.h>
  #include <windows.h>
  #include <wtsapi32.h>
#endif

namespace vibe::host_daemon::win_session {

  inline std::filesystem::path resolve_shared_host_config_dir(
    const std::filesystem::path &per_user_fallback,
    bool self_test
  ) {
#if defined(_WIN32)
    return host_storage::select_directory(per_user_fallback, self_test);
#else
    (void) self_test;
    const char *custom = std::getenv("VIBE_HOST_CONFIG_DIR");
    const auto dir = custom && *custom ? std::filesystem::path(custom) : per_user_fallback;
    std::error_code ec;
    std::filesystem::create_directories(dir, ec);
    return dir;
#endif
  }

  inline bool save_state(const std::filesystem::path &target, const std::string &json) {
#if defined(_WIN32)
    return host_storage::write_atomic(target, json);
#else
    const auto tmp = target.string() + ".tmp";
    std::ofstream ofs(tmp, std::ios::binary | std::ios::trunc);
    ofs << json;
    ofs.close();
    if (!ofs) {
      return false;
    }
    std::error_code ec;
    std::filesystem::rename(tmp, target, ec);
    if (ec) {
      std::filesystem::copy_file(tmp, target, std::filesystem::copy_options::overwrite_existing, ec);
      if (ec) {
        return false;
      }
      std::filesystem::remove(tmp, ec);
    }
    return true;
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
      WTS_CURRENT_SERVER_HANDLE,
      session_id,
      WTSUserName,
      &user_buf,
      &bytes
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
          WTS_CURRENT_SERVER_HANDLE,
          my_sid,
          WTSConnectState,
          &state_buf,
          &bytes
        ) &&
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
      if (self_active) {
        return true;
      }
      if (other_logged_in_active) {
        return false;
      }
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
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x00100000;;;AU)",
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      sa.lpSecurityDescriptor = sd;
    }
    HANDLE ev = CreateEventW(
      sd != nullptr ? &sa : nullptr,
      TRUE,
      FALSE,
      session_active_stream_event_name(session_id, true).c_str()
    );
    if (ev == nullptr) {
      ev = CreateEventW(
        sd != nullptr ? &sa : nullptr,
        TRUE,
        FALSE,
        session_active_stream_event_name(session_id, false).c_str()
      );
    }
    if (sd != nullptr) {
      LocalFree(sd);
    }
    return ev;
  }

  inline bool is_session_stream_active(DWORD session_id) noexcept {
    if (session_id == 0U || session_id == 0xFFFFFFFFU) {
      return false;
    }
    for (bool global_ns : {true, false}) {
      HANDLE ev = OpenEventW(SYNCHRONIZE, FALSE, session_active_stream_event_name(session_id, global_ns).c_str());
      if (ev != nullptr) {
        const bool signaled = (WaitForSingleObject(ev, 0) == WAIT_OBJECT_0);
        CloseHandle(ev);
        if (signaled) {
          return true;
        }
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
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)",
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      return nullptr;
    }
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
          L"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;AU)",
          SDDL_REVISION_1,
          &sd,
          nullptr
        )) {
      sa.lpSecurityDescriptor = sd;
    }
    HANDLE ev = CreateEventW(
      sd != nullptr ? &sa : nullptr,
      TRUE,
      FALSE,
      session_stop_event_name(session_id, true).c_str()
    );
    if (ev == nullptr) {
      ev = CreateEventW(
        sd != nullptr ? &sa : nullptr,
        TRUE,
        FALSE,
        session_stop_event_name(session_id, false).c_str()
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
        EVENT_MODIFY_STATE,
        FALSE,
        session_stop_event_name(session_id, global_ns).c_str()
      );
      if (ev != nullptr) {
        const BOOL ok = SetEvent(ev);
        CloseHandle(ev);
        if (ok) {
          return true;
        }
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
    if (!dict) {
      return true;
    }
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
