#pragma once

#if defined(_WIN32)
#include "virtual_mode_change.h"
#include "virtual_mode_stability.h"
#include <windows.h>
#include <shellapi.h>

namespace vibe::host_daemon {
  inline bool write_virtual_mode(const std::wstring &device, uint32_t width, uint32_t height,
                                 uint32_t frequency, bool test) {
    DEVMODEW mode {};
    mode.dmSize = sizeof(mode);
    mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
    mode.dmPelsWidth = width;
    mode.dmPelsHeight = height;
    if (frequency) {
      mode.dmFields |= DM_DISPLAYFREQUENCY;
      mode.dmDisplayFrequency = frequency;
    }
    return ChangeDisplaySettingsExW(device.c_str(), &mode, nullptr, test ? CDS_TEST : 0, nullptr)
           == DISP_CHANGE_SUCCESSFUL;
  }

  // No shell hooks or foreground polling while the requested size is active.
  // A game can use the exact same 4K timing as the Windows saved desktop.
  class VirtualModeMonitor {
    using Clock = std::chrono::steady_clock;
    using Time = Clock::time_point;
    using Ms = std::chrono::milliseconds;
    VirtualModeStability stability_;
    std::wstring device_;
    DisplaySize saved_ {};
    HWND owner_ = nullptr;
    Time protect_until_ {};

    bool saved_mode(const std::wstring &device, DisplaySize current) {
      if (device.empty()) return false;
      if (device != device_) {
        device_ = device;
        owner_ = nullptr;
        stability_.interrupt();
      }
      // Only the original saved desktop is eligible. Do not learn arbitrary
      // modes selected later by a game or the Windows settings panel.
      if (saved_.valid() && current != saved_) return false;
      DEVMODEW mode {};
      mode.dmSize = sizeof(mode);
      if (!EnumDisplaySettingsW(device.c_str(), ENUM_REGISTRY_SETTINGS, &mode) ||
          !mode.dmPelsWidth || !mode.dmPelsHeight) return false;
      const DisplaySize registered {int(mode.dmPelsWidth), int(mode.dmPelsHeight)};
      if (!saved_.valid()) saved_ = registered;
      return current == saved_ && current == registered;
    }

    static bool covers(HWND window, const std::wstring &device) {
      if (!window || window == GetShellWindow() || window == GetDesktopWindow() ||
          !IsWindowVisible(window) || IsIconic(window)) return false;
      wchar_t cls[64] {};
      if (!GetClassNameW(window, cls, 64) || !wcscmp(cls, L"WorkerW") || !wcscmp(cls, L"Progman") ||
          !wcscmp(cls, L"Shell_TrayWnd") || !wcscmp(cls, L"Shell_SecondaryTrayWnd")) return false;
      MONITORINFOEXW info {};
      info.cbSize = sizeof(info);
      if (!GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONULL), &info) ||
          device != info.szDevice) return false;
      RECT client {};
      POINT pos {};
      if (!GetClientRect(window, &client) || !ClientToScreen(window, &pos)) return false;
      const auto &r = info.rcMonitor;
      return pos.x <= r.left + 2 && pos.y <= r.top + 2 &&
             pos.x + client.right >= r.right - 2 && pos.y + client.bottom >= r.bottom - 2;
    }

    bool application_active(Time now, const std::wstring &device) {
      if (owner_ && (covers(owner_, device) || (IsWindow(owner_) && IsIconic(owner_)))) {
        protect_until_ = now + Ms(1200);
        return true;
      }
      owner_ = nullptr;
      const auto foreground = GetForegroundWindow();
      if (covers(foreground, device)) {
        owner_ = foreground;
        // A maximized client may fill the monitor for one sample until the
        // taskbar has reflowed. Yield immediately, but extend the grace period
        // only for a real popup or a second full-screen observation.
        if (!IsZoomed(foreground)) protect_until_ = now + Ms(1200);
        return true;
      }
      QUERY_USER_NOTIFICATION_STATE state {};
      if (!foreground || (SUCCEEDED(SHQueryUserNotificationState(&state)) &&
          (state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE)))
        protect_until_ = now + Ms(1200);
      return now < protect_until_;
    }

  public:
    using Step = VirtualModeStability::Step;

    void begin(Time now, const std::wstring &device, uint32_t w, uint32_t h) {
      owner_ = nullptr;
      protect_until_ = {};
      saved_ = {};
      stability_.begin(now, {int(w), int(h)});
      (void)saved_mode(device, {});
    }

    const ModeRecoveryStats &stats() const { return stability_.stats(); }
    void interrupt() { stability_.interrupt(); }

    // Called from the existing 500 ms topology check. Only a confirmed
    // mismatch takes the slower path. Recovery never recreates the monitor.
    template<class Read, class Active>
    Step check(Time now, bool exclusive, uint32_t hz, const std::wstring &name, StreamViewport &area,
               Time &next_check, Read read, Active active) {
      const auto target = stats().requested;
      const DisplaySize live {area.width, area.height};
      if (live == target) {
        stability_.confirmed(now);
        owner_ = nullptr;
        protect_until_ = {};
        return Step::Accept;
      }
      if (!active()) {
        interrupt();
        return Step::Accept;
      }
      const bool saved = saved_mode(name, live);
      const auto action = stability_.inspect(now, live, saved, saved && application_active(now, name));
      if (action == Step::Verify) next_check = stability_.next_check(now);
      if (action != Step::Repair) return action;

      VirtualOutput verified;
      bool attempted = false, vetoed = false;
      auto change = [&](const std::wstring &device, bool test, uint32_t frequency) {
        if (device != name) {
          vetoed = true;
          return false;
        }
        if (!test) {
          // Revalidate the source after CDS_TEST. A game or another profile
          // may have changed the output during the driver call.
          const auto current = read();
          if (!current.ready(exclusive) || current.name != name || current.area.width != live.width ||
              current.area.height != live.height || !saved_mode(name, live) ||
              application_active(Clock::now(), name) || !active()) {
            vetoed = true;
            return false;
          }
          attempted = true;
        }
        return write_virtual_mode(device, target.width, target.height, frequency, test);
      };
      const auto rc = switch_virtual_mode(exclusive, target.width, target.height, hz, verified,
        read, change, active, [] {}, true);
      const auto finished = Clock::now();
      if (vetoed || rc == ModeChange::Cancelled) {
        interrupt();
        next_check = finished + Ms(500);
        return Step::Verify;
      }
      if (attempted || rc == ModeChange::Recreate) stability_.attempted(finished);
      if (rc == ModeChange::Applied && verified.name == name && verified.ready(exclusive) &&
          verified.matches(target.width, target.height, 0)) {
        stability_.confirmed(finished);
        area = verified.area;
        next_check = finished + Ms(500);
        return Step::Repair;
      }
      if (!attempted && rc != ModeChange::Recreate) interrupt();
      next_check = std::max(finished + Ms(150), stability_.next_check(finished));
      return Step::Verify;
    }
  };
}
#endif
