// Tests execute on a separate, non-input desktop. Never show a curtain over the test runner.
#include "src/platform/windows/win32_privacy_curtain.h"
#include "../src/host_desktop_events.h"
#include "../src/host_update_handoff.h"
#include <cstdio>
#include <string>

namespace {
  template<class F>
  bool wait_for(F ready, unsigned ms = 1400) {
    const auto start = GetTickCount64();
    do {
      if (ready()) return true;
      Sleep(10);
    } while (GetTickCount64() - start < ms);
    return ready();
  }

  bool above(HWND a, HWND b) {
    for (HWND w = GetTopWindow(nullptr); w; w = GetWindow(w, GW_HWNDNEXT)) {
      if (w == a) return true;
      if (w == b) return false;
    }
    return false;
  }

  int exercise() {
    using namespace platf::privacy_curtain;
    if (!query_nt_wda_exclude_from_capture_supported()) return 77;
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    std::atomic<bool> stop {false}, refresh {false};
    vibe::host_daemon::win_session::DesktopEvents events(stop, refresh);
    auto agent = FindWindowW(L"VVRemoteHostDesktopEvents", nullptr);
    if (!agent) return 21;
    SendMessageW(agent, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, 0);
    SendMessageW(agent, WM_POWERBROADCAST, PBT_APMSUSPEND, 0);
    SendMessageW(agent, WM_ENDSESSION, FALSE, ENDSESSION_LOGOFF);
    if (stop || refresh) return 22;
    SendMessageW(agent, WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, 0);
    if (stop || !refresh.exchange(false)) return 23;
    SendMessageW(agent, WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK, 0);
    if (stop || !refresh.exchange(false)) return 24;
    const auto marker = L"Local\\VVRemoteTest." + std::to_wstring(GetCurrentProcessId());
    HANDLE ticket = vv::update::create_event(marker.c_str(), true);
    if (!ticket || vv::update::create_event(marker.c_str()) || !vv::update::take(marker.c_str())
        || vv::update::take(marker.c_str())) return 30;
    CloseHandle(ticket);
    {
      HostPrivacyCurtainController old, next;
      old.set_privacy_screen_locked(true);
      if (!wait_for([&] { return old.is_curtain_visible(); })) return 31;
      next.hold_for_update();
      if (!wait_for([&] { return next.is_curtain_visible(); })) return 32;
      old.fail_safe_dismiss_all();
      if (!wait_for([&] { return !old.is_curtain_visible(); }) || !next.is_curtain_visible()
          || next.is_privacy_screen_locked() || next.is_configured_enabled()) return 33;
      next.trigger_local_emergency_hotkey_dismiss();
      next.hold_for_update();
      if (!wait_for([&] { return !next.is_curtain_visible(); }) || next.is_curtain_requested()) return 34;
    }
    HostPrivacyCurtainController curtain;
    curtain.set_configured_preference(true);
    if (!curtain.on_session_started(std::string(64, 'a'), std::string(64, 'b')) ||
        !curtain.is_curtain_requested()) return 10;
    HWND hwnd = nullptr;
    if (!wait_for([&] {
        hwnd = FindWindowW(L"VibepolloPrivacyCurtainV1", nullptr);
        return hwnd && IsWindowVisible(hwnd);
    })) return 11;
    DWORD affinity = 0;
    if (!GetWindowDisplayAffinity(hwnd, &affinity) || affinity != kWdaExcludeFromCapture) return 12;
    const auto toast = CreateWindowExW(WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        L"STATIC", L"notification", WS_POPUP, 0, 0, 80, 80, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    if (!toast || !SetWindowPos(toast, HWND_TOPMOST, 0, 0, 80, 80, SWP_SHOWWINDOW | SWP_NOACTIVATE)) return 13;
    if (!wait_for([&] { return above(hwnd, toast); }, 500)) return 14;
    if (!SetWindowPos(toast, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)) return 15;
    NotifyWinEvent(EVENT_OBJECT_IME_SHOW, toast, OBJID_CLIENT, CHILDID_SELF);
    if (!wait_for([&] { return above(hwnd, toast); }, 500)) return 16;
    DestroyWindow(toast);
    if (!SetWindowPos(hwnd, nullptr, 0, 0, 40, 40, SWP_NOZORDER | SWP_NOACTIVATE)) return 17;
    if (!SetWindowDisplayAffinity(hwnd, WDA_NONE)) return 25;
    PostMessageW(hwnd, WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, 0);
    if (!wait_for([&] {
        RECT rc {};
        return GetWindowDisplayAffinity(hwnd, &affinity) && affinity == kWdaExcludeFromCapture
          && GetWindowRect(hwnd, &rc) && rc.right - rc.left == GetSystemMetrics(SM_CXVIRTUALSCREEN)
          && rc.bottom - rc.top == GetSystemMetrics(SM_CYVIRTUALSCREEN);
    }, 500)) return 18;
    PostMessageW(hwnd, WM_ENDSESSION, FALSE, ENDSESSION_LOGOFF);
    if (!SendMessageW(hwnd, WM_QUERYENDSESSION, 0, ENDSESSION_LOGOFF) || !IsWindowVisible(hwnd)) return 26;
    curtain.trigger_local_emergency_hotkey_dismiss();
    if (!wait_for([&] { return !IsWindowVisible(hwnd) && !curtain.is_curtain_visible(); }) ||
        curtain.is_curtain_requested()) return 19;
    curtain.apply_client_quick_toggle(true);
    if (!curtain.is_local_hotkey_latched_off() || curtain.is_curtain_visible()) return 20;
    for (int i = 0; i < 64; ++i) {
      curtain.apply_host_ui_toggle(true);
      curtain.apply_host_ui_toggle(false);
    }
    curtain.apply_host_ui_toggle(true);
    if (!wait_for([&] {
      hwnd = FindWindowW(L"VibepolloPrivacyCurtainV1", nullptr);
      return hwnd && IsWindowVisible(hwnd) && curtain.is_curtain_visible();
    })) return 27;
    SendMessageW(agent, WM_ENDSESSION, TRUE, ENDSESSION_LOGOFF);
    if (!stop) return 28;
    PostMessageW(hwnd, WM_ENDSESSION, TRUE, ENDSESSION_LOGOFF);
    if (!wait_for([&] { return !IsWindow(hwnd) && !curtain.is_curtain_visible(); })) return 29;
    return 0;
  }
}

int main(int argc, char **argv) {
  if (argc == 2) {
    char current[128] {};
    DWORD length = 0;
    if (!GetUserObjectInformationA(GetThreadDesktop(GetCurrentThreadId()), UOI_NAME, current,
        sizeof(current), &length) || std::string(current) != argv[1] ||
        !std::string_view(current).starts_with("VVCurtainTest-")) return 9;
    return exercise();
  }
  const auto name = L"VVCurtainTest-" + std::to_wstring(GetCurrentProcessId());
  auto desktop = CreateDesktopW(name.c_str(), nullptr, nullptr, 0, GENERIC_ALL, nullptr);
  if (!desktop) return 77;
  wchar_t path[MAX_PATH] {};
  if (!GetModuleFileNameW(nullptr, path, MAX_PATH)) return 1;
  std::wstring cmd = L"\"" + std::wstring(path) + L"\" " + name;
  STARTUPINFOW start {};
  start.cb = sizeof(start);
  start.lpDesktop = const_cast<wchar_t *>(name.c_str());
  start.dwFlags = STARTF_USESHOWWINDOW;
  start.wShowWindow = SW_HIDE;
  PROCESS_INFORMATION child {};
  DWORD code = 2;
  if (CreateProcessW(path, cmd.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &start, &child)) {
    if (WaitForSingleObject(child.hProcess, 12000) == WAIT_OBJECT_0) GetExitCodeProcess(child.hProcess, &code);
    else TerminateProcess(child.hProcess, 3);
    CloseHandle(child.hThread);
    CloseHandle(child.hProcess);
  }
  CloseDesktop(desktop);
  std::printf("Isolated privacy curtain test: %lu\n", code);
  return static_cast<int>(code);
}
