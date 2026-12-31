// Local Windows display recovery. Observation is read-only. Cancellation is
// limited to the exact, unambiguous prompt observed throughout the wait.
#pragma once

#ifdef _WIN32

  #ifndef WIN32_LEAN_AND_MEAN
    #define WIN32_LEAN_AND_MEAN
  #endif
  #ifndef NOMINMAX
    #define NOMINMAX
  #endif
  #include <windows.h>
  #include <tlhelp32.h>

  #include <array>
  #include <cstddef>
  #include <cstdint>
  #include <cwchar>
  #include <iterator>
  #include <string_view>

  #include "src/platform/windows/winlogon_broker_protocol.h"

namespace platf::winlogon_agent {

  enum class UacCancelOutcome : uint8_t {
    Cancelled = 0,
    Observed = 1,
    RefusedOrNoTarget = 2,
  };

  inline bool is_verified_system32_image(
    HANDLE proc,
    std::wstring_view sys_dir_sv,
    std::wstring_view expected_exe
  ) noexcept {
    wchar_t img[MAX_PATH * 2] {};
    DWORD cap = static_cast<DWORD>(std::size(img));
    if (!QueryFullProcessImageNameW(proc, 0, img, &cap) || cap == 0) {
      return false;
    }
    const std::wstring_view full(img, cap);
    return platf::winlogon_broker::wpath_iequals(platf::winlogon_broker::wpath_parent_dir(full), sys_dir_sv) &&
           platf::winlogon_broker::wpath_iequals(platf::winlogon_broker::wpath_filename(full), expected_exe);
  }

  inline bool is_hwnd_logonui(HWND hwnd, std::wstring_view sys_dir_sv, DWORD &out_pid) noexcept {
    out_pid = 0U;
    if (hwnd == nullptr) return false;
    GetWindowThreadProcessId(hwnd, &out_pid);
    if (out_pid == 0U) return false;
    HANDLE fg_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, out_pid);
    if (fg_proc == nullptr) return false;
    const bool is_logonui = is_verified_system32_image(fg_proc, sys_dir_sv, L"LogonUI.exe");
    CloseHandle(fg_proc);
    return is_logonui;
  }

  struct VerifiedConsentList {
    static constexpr std::size_t kMaxTargets = 4U;
    std::array<DWORD, kMaxTargets> pids {};
    std::array<HANDLE, kMaxTargets> handles {};
    DWORD count = 0U;

    ~VerifiedConsentList() {
      for (DWORD i = 0U; i < count; ++i) {
        if (handles[i] != nullptr) {
          CloseHandle(handles[i]);
        }
      }
    }

    [[nodiscard]] bool contains_pid(DWORD pid) const noexcept {
      if (pid == 0U) return false;
      for (DWORD i = 0U; i < count; ++i) {
        if (pids[i] == pid) return true;
      }
      return false;
    }
  };

  inline BOOL CALLBACK close_consent_desktop_window_cb(HWND hwnd, LPARAM lparam) noexcept {
    const auto *targets = reinterpret_cast<const VerifiedConsentList *>(lparam);
    DWORD wpid = 0;
    GetWindowThreadProcessId(hwnd, &wpid);
    if (targets != nullptr && targets->contains_pid(wpid)) {
      (void) PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
    return TRUE;
  }

  inline UacCancelOutcome cancel_active_uac_consent_on_winlogon(
    DWORD target_session_id,
    HDESK winlogon_desk,
    platf::winlogon_broker::PromptIdentity &identity,
    bool inspect_only
  ) noexcept {
    wchar_t sys_dir[MAX_PATH] {};
    const UINT sys_len = GetSystemDirectoryW(sys_dir, MAX_PATH);
    if (sys_len == 0U || sys_len >= MAX_PATH) {
      return UacCancelOutcome::RefusedOrNoTarget;
    }
    const std::wstring_view sys_dir_sv(sys_dir, sys_len);

    const HWND fg = GetForegroundWindow();
    DWORD fg_pid = 0;
    if (is_hwnd_logonui(fg, sys_dir_sv, fg_pid)) {
      return UacCancelOutcome::RefusedOrNoTarget;
    }

    HANDLE snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (snap == INVALID_HANDLE_VALUE) {
      return UacCancelOutcome::RefusedOrNoTarget;
    }

    VerifiedConsentList targets {};
    bool live_logonui_in_session = false;
    bool uncertain = false;
    PROCESSENTRY32W pe {};
    pe.dwSize = sizeof(pe);
    if (Process32FirstW(snap, &pe)) {
      do {
        const bool is_consent = platf::winlogon_broker::wpath_iequals(pe.szExeFile, L"consent.exe");
        const bool is_logonui = !is_consent && platf::winlogon_broker::wpath_iequals(pe.szExeFile, L"LogonUI.exe");
        if (!is_consent && !is_logonui) {
          continue;
        }
        DWORD proc_sid = 0;
        if (!ProcessIdToSessionId(pe.th32ProcessID, &proc_sid)) {
          uncertain = true;
          break;
        }
        if (proc_sid != target_session_id) continue;
        if (is_logonui) {
          HANDLE lproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, FALSE, pe.th32ProcessID);
          if (lproc != nullptr) {
            if (WaitForSingleObject(lproc, 0) == WAIT_TIMEOUT &&
                is_verified_system32_image(lproc, sys_dir_sv, L"LogonUI.exe")) {
              live_logonui_in_session = true;
            }
            CloseHandle(lproc);
          } else {
            uncertain = true;
          }
          continue;
        }
        if (targets.count != 0U) {
          uncertain = true;
          break;
        }
        HANDLE proc = OpenProcess(
          PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE | (inspect_only ? 0U : PROCESS_TERMINATE),
          FALSE,
          pe.th32ProcessID
        );
        if (proc == nullptr) {
          continue;
        }
        if (WaitForSingleObject(proc, 0) != WAIT_TIMEOUT ||
            !is_verified_system32_image(proc, sys_dir_sv, L"consent.exe")) {
          CloseHandle(proc);
          continue;
        }
        targets.pids[targets.count] = pe.th32ProcessID;
        targets.handles[targets.count] = proc;
        ++targets.count;
      } while (Process32NextW(snap, &pe));
    }
    CloseHandle(snap);

    // Reject a locked session (whenever `LogonUI.exe` is alive and `consent.exe` does not
    // explicitly hold foreground focus), concurrent prompts, or a reused PID. An unfocused
    // `consent.exe` on `Winlogon` with no `LogonUI.exe` in the session remains recoverable.
    if (uncertain || targets.count != 1 ||
        (live_logonui_in_session && (!fg || !targets.contains_pid(fg_pid)))) {
      return UacCancelOutcome::RefusedOrNoTarget;
    }

    FILETIME started {}, exited {}, kernel {}, user {};
    if (!GetProcessTimes(targets.handles[0], &started, &exited, &kernel, &user))
      return UacCancelOutcome::RefusedOrNoTarget;
    const platf::winlogon_broker::PromptIdentity current {
      targets.pids[0], (uint64_t(started.dwHighDateTime) << 32) | started.dwLowDateTime
    };
    if (!current) return UacCancelOutcome::RefusedOrNoTarget;
    if (inspect_only) {
      identity = current;
      return UacCancelOutcome::Observed;
    }
    const HWND fg_now = GetForegroundWindow();
    DWORD fg_now_pid = 0;
    if (is_hwnd_logonui(fg_now, sys_dir_sv, fg_now_pid) ||
        (live_logonui_in_session && (!fg_now || !targets.contains_pid(fg_now_pid))) ||
        current != identity || !winlogon_desk ||
        WaitForSingleObject(targets.handles[0], 0) != WAIT_TIMEOUT)
      return UacCancelOutcome::RefusedOrNoTarget;

    if (fg_now != nullptr && targets.contains_pid(fg_now_pid)) {
      std::array<INPUT, 2> esc {};
      esc[0].type = INPUT_KEYBOARD;
      esc[0].ki.wVk = VK_ESCAPE;
      esc[1] = esc[0];
      esc[1].ki.dwFlags = KEYEVENTF_KEYUP;
      (void) SendInput(2U, esc.data(), sizeof(INPUT));
      (void) PostMessageW(fg_now, WM_CLOSE, 0, 0);
    }

    (void) EnumDesktopWindows(
      winlogon_desk, &close_consent_desktop_window_cb, reinterpret_cast<LPARAM>(&targets)
    );

    const ULONGLONG deadline = GetTickCount64() + 150ULL;
    bool all_exited = true;
    for (DWORD i = 0U; i < targets.count; ++i) {
      const ULONGLONG now = GetTickCount64();
      const DWORD rem = (now < deadline) ? static_cast<DWORD>(deadline - now) : 0U;
      if (WaitForSingleObject(targets.handles[i], rem) != WAIT_OBJECT_0) {
        all_exited = false;
      }
    }
    if (!all_exited) {
      all_exited = true;
      for (DWORD i = 0U; i < targets.count; ++i) {
        if (WaitForSingleObject(targets.handles[i], 0) == WAIT_TIMEOUT) {
          (void) TerminateProcess(targets.handles[i], ERROR_CANCELLED);
        }
        if (WaitForSingleObject(targets.handles[i], 100U) != WAIT_OBJECT_0) {
          all_exited = false;
        }
      }
    }

    if (all_exited) {
      for (int i = 0; i < 20; ++i) {
        if (platf::winlogon_broker::is_active_input_desktop_default()) return UacCancelOutcome::Cancelled;
        Sleep(15);
      }
    }
    return UacCancelOutcome::RefusedOrNoTarget;
  }

}  // namespace platf::winlogon_agent

#endif  // _WIN32
