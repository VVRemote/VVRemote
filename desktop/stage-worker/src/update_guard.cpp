// Runs from the installer's private extraction folder. The old service and all
// installed programs may disappear while this process owns the backup and cover.
#include "host_update_handoff.h"
#include "src/platform/windows/win32_privacy_curtain.h"
#include "update_runtime_backup.h"

#include <dwmapi.h>
#include <shellapi.h>
#include <string>
#include <windows.h>
#include <winsvc.h>

namespace {
  using namespace vv::update;
  using Curtain = platf::privacy_curtain::HostPrivacyCurtainController;
  constexpr int failed = 1, no_cover = 2;

  struct Handle {
    HANDLE h;

    ~Handle() {
      if (h) {
        CloseHandle(h);
      }
    }

    operator HANDLE() const {
      return h;
    }
  };

  std::wstring event_name(DWORD pid, const wchar_t *phase) {
    return L"Local\\VVRemote.Update." + std::to_wstring(pid) + L"." + phase;
  }

  // The only service we restart is the same registered, previously running host.
  struct Service {
    SC_HANDLE scm = OpenSCManagerW(nullptr, nullptr, SC_MANAGER_CONNECT);
    SC_HANDLE svc = scm ? OpenServiceW(scm, L"VVRemoteHostService", SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG | SERVICE_START) : nullptr;

    explicit Service(const std::filesystem::path &host) {
      if (!svc) {
        return;
      }
      alignas(QUERY_SERVICE_CONFIGW) BYTE buffer[8192] {};
      auto cfg = reinterpret_cast<QUERY_SERVICE_CONFIGW *>(buffer);
      DWORD needed = 0;
      if (QueryServiceConfigW(svc, cfg, sizeof(buffer), &needed)) {
        int n = 0;
        auto args = CommandLineToArgvW(cfg->lpBinaryPathName, &n);
        bool same = args && n > 0 && !lstrcmpiW(args[0], host.c_str());
        if (args) {
          LocalFree(args);
        }
        if (same) {
          return;
        }
      }
      CloseServiceHandle(svc);
      svc = nullptr;
    }

    ~Service() {
      if (svc) {
        CloseServiceHandle(svc);
      }
      if (scm) {
        CloseServiceHandle(scm);
      }
    }

    DWORD state() const {
      SERVICE_STATUS s {};
      return svc && QueryServiceStatus(svc, &s) ? s.dwCurrentState : 0;
    }

    bool resume() const {
      for (int i = 0; i < 100; ++i) {
        DWORD s = state();
        if (s == SERVICE_RUNNING) {
          return true;
        }
        if (s == SERVICE_STOPPED && !StartServiceW(svc, 0, nullptr) && GetLastError() != ERROR_SERVICE_ALREADY_RUNNING) {
          return false;
        }
        Sleep(100);
      }
      return false;
    }
  };

  Mode visible_host(const std::filesystem::path &host, bool require_marker) {
    HWND h = nullptr;
    while ((h = FindWindowExW(nullptr, h, L"VibepolloPrivacyCurtainV1", nullptr))) {
      DWORD pid = 0;
      GetWindowThreadProcessId(h, &pid);
      if (!pid || pid == GetCurrentProcessId() || !IsWindowVisible(h)) {
        continue;
      }
      wchar_t path[32768] {};
      DWORD n = static_cast<DWORD>(std::size(path));
      Handle p {OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid)};
      if (!p.h || !QueryFullProcessImageNameW(p, 0, path, &n)) {
        if (!require_marker) {
          return Mode::lock;
        }
        continue;
      }
      if (lstrcmpiW(host.c_str(), path)) {
        continue;
      }
      auto type = reinterpret_cast<UINT_PTR>(GetPropW(h, L"VVRemote.CurtainMode"));
      // The outgoing v1.0.2 window has no property. Retain the stronger lock.
      if (!type && require_marker) {
        continue;
      }
      return type == 1 ? Mode::cover : Mode::lock;
    }
    return Mode::none;
  }

  bool wait_for_cover(Curtain &shield) {
    shield.hold_for_update();
    for (int i = 0; i < 100; ++i) {
      if (shield.is_curtain_visible() && SUCCEEDED(DwmFlush()) && shield.is_curtain_visible()) {
        return true;
      }
      Sleep(20);
    }
    return false;
  }

  int watch(DWORD id, bool reveal) {
    Handle setup {OpenProcess(SYNCHRONIZE, FALSE, id)};
    Handle ready {OpenEventW(EVENT_MODIFY_STATE, FALSE, event_name(id, L"ready").c_str())};
    Handle commit {create_event(event_name(id, L"commit").c_str())};
    Handle done {create_event(event_name(id, L"done").c_str())};
    if (!setup.h || !ready.h || !commit.h || !done.h) {
      return failed;
    }
    auto root = std::filesystem::current_path();
    auto host = root / L"vv-host-daemon.exe";
    if (!std::filesystem::is_regular_file(host) || !std::filesystem::is_regular_file(root / L"vv-remote.exe")) {
      return failed;
    }
    RuntimeBackup backup;
    if (!backup.save(root)) {
      return failed;
    }
    Service svc(host);
    bool restart = svc.state() == SERVICE_RUNNING;
    auto mode = visible_host(host, false);
    Curtain shield;
    if (mode != Mode::none && !reveal && (!restart || !wait_for_cover(shield))) {
      return no_cover;
    }
    Handle handoff {mode == Mode::none ? nullptr : create_event(mode == Mode::lock ? screen : curtain, true)};
    if (mode != Mode::none && !handoff.h) {
      return failed;
    }
    if (WaitForSingleObject(setup, 0) != WAIT_TIMEOUT || !SetEvent(ready)) {
      return failed;
    }

    HANDLE events[] {commit, setup};
    bool installed = WaitForMultipleObjects(2, events, FALSE, 180000) == WAIT_OBJECT_0;
    if (!installed && restart && svc.state() == SERVICE_RUNNING && mode != Mode::none && visible_host(host, false) == mode) {
      return 0;
    }
    if (!installed && (!restart || svc.state() != SERVICE_RUNNING)) {
      for (int i = 0; i < 80 && svc.state() == SERVICE_STOP_PENDING; ++i) {
        Sleep(100);
      }
      // Covers installer cancellation/termination between service stop and post-install.
      // Do not modify a running copy which already took over from setup.
      if (!backup.restore()) {
        OutputDebugStringW(L"VV Remote: runtime rollback incomplete");
      }
    }
    bool ok = !restart || svc.resume();
    if (mode != Mode::none && !reveal) {
      bool covered = false;
      for (int i = 0; i < 250 && ok; ++i) {
        if (shield.is_local_hotkey_latched_off()) {
          break;
        }
        if (WaitForSingleObject(handoff, 0) == WAIT_TIMEOUT && visible_host(host, true) == mode && SUCCEEDED(DwmFlush()) && visible_host(host, true) == mode) {
          covered = true;
          break;
        }
        Sleep(60);
      }
      if (!covered && !shield.is_local_hotkey_latched_off()) {
        // A rolled-back host may not implement the handoff. Never silently
        // uncover the desktop. A local user can always use Ctrl+Alt+Shift+P.
        if (handoff.h) {
          ResetEvent(handoff);
        }
        (void) LockWorkStation();
        // Do not drop the last cover until Windows confirms an actual lock, up
        // to a bounded safety ceiling when workstation locking is policy-blocked.
        // The emergency hotkey and logout remain available even on a managed PC.
        for (int attempt = 0;
             attempt < 40 && shield.is_curtain_requested() && !shield.is_local_hotkey_latched_off();
             ++attempt) {
          if (attempt == 8) {
            (void) LockWorkStation();
          }
          LPWSTR bytes = nullptr;
          DWORD size = 0;
          bool locked = false;
          if (WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &bytes, &size)) {
            auto info = reinterpret_cast<WTSINFOEXW *>(bytes);
            locked = size >= sizeof(WTSINFOEXW) && info->Level == 1 && info->Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK;
            WTSFreeMemory(bytes);
          }
          if (locked) {
            break;
          }
          Sleep(250);
        }
        ok = false;
      }
    }
    if (installed && ok) {
      SetEvent(done);
    }
    return ok ? 0 : failed;
  }

  int start(DWORD id, bool reveal) {
    Handle ready {create_event(event_name(id, L"ready").c_str())};
    if (!ready.h) {
      return failed;
    }
    wchar_t exe[32768] {};
    if (!GetModuleFileNameW(nullptr, exe, static_cast<DWORD>(std::size(exe)))) {
      return failed;
    }
    std::wstring cmd = L"\"" + std::wstring(exe) + (reveal ? L"\" watch-open " : L"\" watch ") + std::to_wstring(id);
    STARTUPINFOW si {sizeof(si)};
    PROCESS_INFORMATION pi {};
    if (!CreateProcessW(exe, cmd.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi)) {
      return failed;
    }
    CloseHandle(pi.hThread);
    Handle child {pi.hProcess};
    HANDLE events[] {child, ready};
    DWORD rc = WaitForMultipleObjects(2, events, FALSE, 30000);
    if (rc == WAIT_OBJECT_0 + 1) {
      return 0;
    }
    DWORD code = 0;
    if (rc == WAIT_OBJECT_0 && GetExitCodeProcess(child, &code) && code == no_cover) {
      return no_cover;
    }
    return failed;
  }
}  // namespace

int WINAPI wWinMain(HINSTANCE, HINSTANCE, LPWSTR, int) {
  SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
  int n = 0;
  LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &n);
  if (!argv || n != 3) {
    return failed;
  }
  std::wstring action(argv[1]);
  DWORD id = wcstoul(argv[2], nullptr, 10);
  LocalFree(argv);
  if (!id) {
    return failed;
  }
  try {
    if (action == L"begin" || action == L"begin-open") {
      return start(id, action == L"begin-open");
    }
    if (action == L"watch" || action == L"watch-open") {
      return watch(id, action == L"watch-open");
    }
    if (action == L"finish") {
      Handle done {OpenEventW(SYNCHRONIZE, FALSE, event_name(id, L"done").c_str())};
      Handle commit {OpenEventW(EVENT_MODIFY_STATE, FALSE, event_name(id, L"commit").c_str())};
      return done.h && commit.h && SetEvent(commit) && WaitForSingleObject(done, 30000) == WAIT_OBJECT_0 ? 0 : failed;
    }
  } catch (...) {
    return failed;
  }
  return failed;
}
