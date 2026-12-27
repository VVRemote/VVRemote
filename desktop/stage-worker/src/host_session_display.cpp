#include "host_session_display.h"
#include "virtual_display_guard.h"

#include <chrono>
#include <cstring>
#include <cwchar>
#include <thread>
#include <vector>

#if defined(_WIN32)
#include <windows.h>
#include <cfgmgr32.h>
#include <winioctl.h>
#include <objbase.h>
#include "host_win_session.h"
#include "src/platform/windows/win32_display_recovery.h"
#elif defined(__APPLE__)
#include <CoreGraphics/CoreGraphics.h>
#elif defined(VIBE_HAS_X11)
#include <X11/Xlib.h>
#include <X11/extensions/Xrandr.h>
#endif

namespace vibe::host_daemon {
#if defined(_WIN32)
  namespace {
    // SudoVDA public device interface v0.2, also used by Vibepollo's
    // virtual_display_sudovda.cpp. The driver is optional and never installed here.
    constexpr GUID interface_id {0xe5bcc234, 0x1e0c, 0x418a, {0xa0,0xd4,0xef,0x8b,0x75,0x01,0x41,0x4d}};
    struct AddMonitor {
      UINT width, height, millihertz;
      GUID guid;
      char name[14], serial[14];
    };
    struct Target { LUID adapter; UINT id; };
    static_assert(sizeof(AddMonitor) == 56 && sizeof(Target) == 12);

    uint32_t windows_build_number() noexcept {
      static const uint32_t build = []() noexcept -> uint32_t {
        struct RtlOsVersionInfoW {
          ULONG size, major, minor, build, platform;
          WCHAR csd[128];
        };
        using RtlGetVersionFn = LONG(WINAPI *)(RtlOsVersionInfoW *);
        const HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
        if (!ntdll) return 0U;
        const auto fn = reinterpret_cast<RtlGetVersionFn>(GetProcAddress(ntdll, "RtlGetVersion"));
        RtlOsVersionInfoW info {};
        info.size = sizeof(info);
        return (fn && fn(&info) == 0) ? info.build : 0U;
      }();
      return build;
    }

    bool display_mode(const wchar_t *name, StreamViewport &area, uint32_t *out_freq_hz = nullptr) {
      DEVMODEW mode {};
      mode.dmSize = sizeof(mode);
      if (!EnumDisplaySettingsW(name, ENUM_CURRENT_SETTINGS, &mode) ||
          !mode.dmPelsWidth || !mode.dmPelsHeight) return false;
      area.x = mode.dmPosition.x;
      area.y = mode.dmPosition.y;
      area.width = int(mode.dmPelsWidth);
      area.height = int(mode.dmPelsHeight);
      if (out_freq_hz != nullptr) *out_freq_hz = mode.dmDisplayFrequency;
      return true;
    }

    bool apply_virtual_display_mode(const wchar_t *name, uint32_t w, uint32_t h, uint32_t target_hz) {
      if (name == nullptr || name[0] == L'\0') return false;
      std::vector<uint32_t> freqs;
      for (DWORD idx = 0; idx < 256U; ++idx) {
        DEVMODEW cand {};
        cand.dmSize = sizeof(cand);
        if (!EnumDisplaySettingsW(name, idx, &cand)) break;
        if (cand.dmPelsWidth == w && cand.dmPelsHeight == h && cand.dmDisplayFrequency > 0U) {
          freqs.push_back(cand.dmDisplayFrequency);
        }
      }
      const uint32_t chosen_hz = select_best_virtual_mode_frequency(target_hz, freqs.data(), freqs.size());
      // A session mode must not persist in Windows' saved display configuration.
      DEVMODEW desired {};
      desired.dmSize = sizeof(desired);
      desired.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
      desired.dmPelsWidth = w;
      desired.dmPelsHeight = h;
      desired.dmDisplayFrequency = chosen_hz;
      if (ChangeDisplaySettingsExW(name, &desired, nullptr, 0, nullptr) == DISP_CHANGE_SUCCESSFUL) {
        return true;
      }
      desired.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
      return ChangeDisplaySettingsExW(name, &desired, nullptr, 0, nullptr) == DISP_CHANGE_SUCCESSFUL;
    }

    bool matches(const DISPLAYCONFIG_PATH_INFO &route, const Target &target) {
      const LUID &adapter = route.targetInfo.adapterId;
      return adapter.HighPart == target.adapter.HighPart && adapter.LowPart == target.adapter.LowPart &&
             route.targetInfo.id == target.id;
    }

    struct Topology {
      std::vector<DISPLAYCONFIG_PATH_INFO> paths;
      std::vector<DISPLAYCONFIG_MODE_INFO> modes;

      bool snapshot() {
        for (int attempt = 0; attempt < 3; ++attempt) {
          UINT32 n = 0, m = 0;
          if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &n, &m) || !n) return false;
          paths.resize(n);
          modes.resize(m);
          LONG rc = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &n, paths.data(), &m, modes.data(), nullptr);
          if (rc == ERROR_INSUFFICIENT_BUFFER) continue;
          if (rc != ERROR_SUCCESS || !n) return false;
          paths.resize(n);
          modes.resize(m);
          return true;
        }
        return false;
      }

      // This is a session override. Never write the virtual-only topology
      // to the Windows display database.
      bool apply(UINT32 operation) {
        return !paths.empty() && SetDisplayConfig(static_cast<UINT32>(paths.size()), paths.data(),
          static_cast<UINT32>(modes.size()), modes.data(),
          operation | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES) == ERROR_SUCCESS;
      }

      bool isolate(const Target &target) {
        Topology current;
        if (!current.snapshot()) return false;
        for (auto route : current.paths) {
          if (!matches(route, target)) continue;
          const auto source = route.sourceInfo.modeInfoIdx;
          const auto signal = route.targetInfo.modeInfoIdx;
          if (source >= current.modes.size() || signal >= current.modes.size()) return false;
          auto screen = current.modes[source];
          if (screen.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE ||
              current.modes[signal].infoType != DISPLAYCONFIG_MODE_INFO_TYPE_TARGET) return false;
          screen.sourceMode.position = {0, 0};
          route.sourceInfo.modeInfoIdx = 0;
          route.targetInfo.modeInfoIdx = 1;
          Topology only {{route}, {screen, current.modes[signal]}};
          return only.apply(SDC_VALIDATE) && only.apply(SDC_APPLY);
        }
        return false;
      }
    };

    std::wstring display_name(const Target &target, bool *absent = nullptr, bool *sole = nullptr,
                              bool *cloned = nullptr, StreamViewport *observed = nullptr) {
      if (absent) *absent = false;
      if (sole) *sole = false;
      if (cloned) *cloned = false;
      Topology current;
      if (!current.snapshot()) return {};
      for (const auto &route : current.paths) {
        if (!matches(route, target)) continue;
        // The existing CCD snapshot already includes the active source mode.
        // A GDI name can survive a mode change without an unplug/replug.
        if (observed && route.sourceInfo.modeInfoIdx < current.modes.size()) {
          const auto &mode = current.modes[route.sourceInfo.modeInfoIdx];
          const auto &source = mode.sourceMode;
          if (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE && source.width && source.height &&
              source.width <= INT_MAX && source.height <= INT_MAX) {
            *observed = {source.position.x,source.position.y,int(source.width),int(source.height)};
          }
        }
        // Clones can share a GDI source while driving multiple physical targets.
        if (sole) *sole = current.paths.size() == 1;
        if (cloned) {
          const auto &src = route.sourceInfo;
          for (const auto &other : current.paths) {
            const auto &peer = other.sourceInfo;
            if (&other != &route && src.id == peer.id && src.adapterId.HighPart == peer.adapterId.HighPart &&
                src.adapterId.LowPart == peer.adapterId.LowPart) {
              *cloned = true;
              break;
            }
          }
        }
        DISPLAYCONFIG_SOURCE_DEVICE_NAME name {};
        name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        name.header.size = sizeof(name);
        name.header.adapterId = route.sourceInfo.adapterId;
        name.header.id = route.sourceInfo.id;
        if (DisplayConfigGetDeviceInfo(&name.header) == ERROR_SUCCESS) return name.viewGdiDeviceName;
        return {};
      }
      if (absent) *absent = true;
      return {};
    }
  }

  struct HostSessionDisplay::PhysicalOverride {
    DEVMODEW original {};
    bool applied = false;
    bool resize(uint32_t width, uint32_t height, StreamViewport &area) {
      original.dmSize = sizeof(original);
      if (!EnumDisplaySettingsW(nullptr, ENUM_CURRENT_SETTINGS, &original)) return false;
      DEVMODEW desired = original;
      desired.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
      desired.dmPelsWidth = width;
      desired.dmPelsHeight = height;
      if (ChangeDisplaySettingsExW(nullptr, &desired, nullptr, CDS_TEST, nullptr) != DISP_CHANGE_SUCCESSFUL)
        return false;
      applied = ChangeDisplaySettingsExW(nullptr, &desired, nullptr, CDS_FULLSCREEN, nullptr) == DISP_CHANGE_SUCCESSFUL;
      return applied && display_mode(nullptr, area) && area.width == int(width) && area.height == int(height);
    }
    ~PhysicalOverride() {
      if (!applied) return;
      original.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
      if (ChangeDisplaySettingsExW(nullptr, &original, nullptr, CDS_FULLSCREEN, nullptr) != DISP_CHANGE_SUCCESSFUL)
        ChangeDisplaySettingsExW(nullptr, nullptr, nullptr, 0, nullptr);
    }
  };

  struct HostSessionDisplay::Driver {
    HANDLE handle = INVALID_HANDLE_VALUE;
    GUID guid {};
    Target target {};
    bool added = false;
    bool isolated = false;
    bool exclusive_without_privacy = false;
    VirtualDisplayGuard guard;
    Topology original;
    std::chrono::steady_clock::time_point next_check {};

    bool control(DWORD op, void *in = nullptr, DWORD in_size = 0, void *out = nullptr, DWORD out_size = 0) {
      DWORD received = 0;
      return DeviceIoControl(handle, CTL_CODE(FILE_DEVICE_UNKNOWN, op, METHOD_BUFFERED, FILE_ANY_ACCESS),
                             in, in_size, out, out_size, &received, nullptr) && received >= out_size;
    }
    ~Driver() {
      if (added) control(0x801, &guid, sizeof(guid));
      if (handle != INVALID_HANDLE_VALUE) {
        CloseHandle(handle);
        handle = INVALID_HANDLE_VALUE;
      }
      if (isolated) {
        if (win_session::is_current_session_wts_active() &&
            platf::display_recovery::restore_physical_displays(&original.paths, &original.modes)) {
          platf::display_recovery::write_cross_session_display_state(
            platf::display_recovery::CrossSessionDisplayMode::Clean
          );
        } else {
          platf::display_recovery::write_cross_session_display_state(
            platf::display_recovery::CrossSessionDisplayMode::RestorePhysicalNeeded,
            target.adapter, target.id, guid
          );
        }
      }
    }
    bool create(uint32_t w, uint32_t h, uint32_t fps, bool exclusive, bool require_private,
                std::wstring &name, StreamViewport &area, const std::function<bool()> &still_active,
                const std::array<uint8_t, 16> *preferred_guid) {
      if (exclusive) {
        if (original.snapshot() &&
            platf::display_recovery::has_non_virtual_target(original.paths.data(), original.paths.size())) {
          platf::display_recovery::save_physical_topology(original.paths, original.modes);
        } else {
          original.paths.clear();
          original.modes.clear();
          (void) platf::display_recovery::load_physical_topology(original.paths, original.modes);
        }
      }
      ULONG n = 0;
      GUID iface = interface_id;
      if (CM_Get_Device_Interface_List_SizeW(&n, &iface, nullptr, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS ||
          n < 2 || n > 65536) return false;
      std::vector<wchar_t> path(n);
      if (CM_Get_Device_Interface_ListW(&iface, nullptr, path.data(), n, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) != CR_SUCCESS) return false;
      for (const wchar_t *entry = path.data(); *entry != L'\0'; entry += std::wcslen(entry) + 1U) {
        HANDLE candidate = CreateFileW(entry, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                                       nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (candidate == INVALID_HANDLE_VALUE) continue;
        handle = candidate;
        BYTE version[4] {};
        if (control(0x8ff, nullptr, 0, version, sizeof(version)) && version[0] == 0 && version[1] >= 2) {
          break;
        }
        CloseHandle(handle);
        handle = INVALID_HANDLE_VALUE;
      }
      if (handle == INVALID_HANDLE_VALUE) return false;
      if (preferred_guid != nullptr) {
        std::memcpy(&guid, preferred_guid->data(), sizeof(GUID));
      } else if (FAILED(CoCreateGuid(&guid))) {
        return false;
      }
      const uint32_t target_mhz = limit_virtual_display_millihertz(fps, h, windows_build_number());
      const uint32_t target_hz = std::max(15U, (target_mhz + 500U) / 1000U);
      const auto serial = format_virtual_display_serial(preferred_guid);
      AddMonitor params {w, h, target_mhz, guid, "VV Remote", ""};
      std::memcpy(params.serial, serial.data(), serial.size());
      added = control(0x800, &params, sizeof(params), &target, sizeof(target));
      if (!added && preferred_guid != nullptr) {
        (void) control(0x801, &guid, sizeof(guid));
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        added = control(0x800, &params, sizeof(params), &target, sizeof(target));
      }
      if (!added) return false;
      int pre_isolate_mode_attempts = 0;
      int post_isolate_mode_attempts = 0;
      for (int i = 0; i < 40; ++i) {
        if (still_active && !still_active()) return false;
        if (i % 8 == 0) control(0x888);
        bool sole = false, cloned = false;
        name = display_name(target, nullptr, &sole, &cloned);
        // A cloned physical display shares this GDI source. Split the paths
        // before touching its mode, then resolve the new source name again.
        if (cloned) {
          if (exclusive && !isolated) {
            if (!original.isolate(target)) return false;
            isolated = true;
          }
          std::this_thread::sleep_for(std::chrono::milliseconds(50));
          continue;
        }
        uint32_t cur_hz = 0U;
        bool have_mode = !name.empty() && display_mode(name.c_str(), area, &cur_hz);
        if (have_mode) {
          const bool size_ok = area.width == int(w) && area.height == int(h);
          const bool rate_ok = cur_hz > 0U &&
            (cur_hz >= target_hz ? (cur_hz - target_hz) : (target_hz - cur_hz)) <= 1U;
          int &attempts = isolated ? post_isolate_mode_attempts : pre_isolate_mode_attempts;
          // Windows CCD restores the previously cached mode when a known client GUID
          // reconnects or switches resolution/refresh rate; explicitly apply the new mode.
          if ((!size_ok || (!rate_ok && attempts == 0)) && attempts < 3) {
            ++attempts;
            (void) apply_virtual_display_mode(name.c_str(), w, h, target_hz);
            have_mode = display_mode(name.c_str(), area, &cur_hz);
          }
        }
        if (have_mode && area.width == int(w) && area.height == int(h)) {
          if (exclusive && !isolated) {
            if (!original.isolate(target)) return false;
            isolated = true;
            continue; // Re-read the GDI name and origin after the switch.
          }
          if (isolated && (area.x || area.y || GetSystemMetrics(SM_CMONITORS) != 1 ||
                           (require_private && !sole))) {
            std::this_thread::sleep_for(std::chrono::milliseconds(50));
            continue;
          }
          if (!isolated && !area.x && !area.y) return false; // A clone is not a secondary display.
          if (isolated && require_private) {
            platf::display_recovery::write_cross_session_display_state(
              platf::display_recovery::CrossSessionDisplayMode::IsolateVirtual,
              target.adapter, target.id, guid
            );
          }
          guard.created(std::chrono::steady_clock::now());
          next_check = std::chrono::steady_clock::now() + std::chrono::milliseconds(500);
          return true;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
      }
      return false;
    }
  };
  struct HostSessionDisplay::AdvancedColorOverride {
    LUID adapter {};
    UINT32 target_id = 0;
    bool original_enabled = false;
    bool current_enabled = false;
    bool applied = false;

    static bool resolve_target(const std::wstring &device_name, LUID &out_adapter, UINT32 &out_id) {
      Topology current;
      if (!current.snapshot()) return false;
      for (const auto &route : current.paths) {
        if (!device_name.empty()) {
          DISPLAYCONFIG_SOURCE_DEVICE_NAME name {};
          name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
          name.header.size = sizeof(name);
          name.header.adapterId = route.sourceInfo.adapterId;
          name.header.id = route.sourceInfo.id;
          if (DisplayConfigGetDeviceInfo(&name.header) != ERROR_SUCCESS ||
              device_name != name.viewGdiDeviceName) continue;
        }
        out_adapter = route.targetInfo.adapterId;
        out_id = route.targetInfo.id;
        return true;
      }
      return false;
    }

    void apply(const std::wstring &device_name, bool request_hdr, bool force_sdr) noexcept {
#if defined(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE)
      if (!request_hdr && !force_sdr) {
        restore();
        return;
      }
      const bool desired = request_hdr && !force_sdr;
      if (applied && current_enabled == desired) return;
      if (!applied) {
        if (!resolve_target(device_name, adapter, target_id)) return;
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO info {};
        info.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
        info.header.size = sizeof(info);
        info.header.adapterId = adapter;
        info.header.id = target_id;
        if (DisplayConfigGetDeviceInfo(&info.header) != ERROR_SUCCESS ||
            !info.advancedColorSupported) return;
        original_enabled = info.advancedColorEnabled != 0;
        current_enabled = original_enabled;
        if (current_enabled == desired) return;
      }
      DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE set {};
      set.header.type = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
      set.header.size = sizeof(set);
      set.header.adapterId = adapter;
      set.header.id = target_id;
      set.enableAdvancedColor = desired ? 1U : 0U;
      if (DisplayConfigSetDeviceInfo(&set.header) == ERROR_SUCCESS) {
        current_enabled = desired;
        applied = true;
      }
#else
      (void)device_name; (void)request_hdr; (void)force_sdr;
#endif
    }

    void restore() noexcept {
#if defined(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE)
      if (!applied) return;
      DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE set {};
      set.header.type = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
      set.header.size = sizeof(set);
      set.header.adapterId = adapter;
      set.header.id = target_id;
      set.enableAdvancedColor = original_enabled ? 1U : 0U;
      (void) DisplayConfigSetDeviceInfo(&set.header);
      current_enabled = original_enabled;
      applied = false;
#endif
    }

    ~AdvancedColorOverride() { restore(); }
  };
#else
  struct HostSessionDisplay::PhysicalOverride {};
  struct HostSessionDisplay::Driver {};
  struct HostSessionDisplay::AdvancedColorOverride {};
#endif

  HostSessionDisplay::HostSessionDisplay() = default;
  HostSessionDisplay::~HostSessionDisplay() = default;
#if defined(__APPLE__)
  // The stream viewport uses backing pixels. CGDisplayBounds, used by Quartz
  // events, is in global points, which may differ on a Retina desktop.
  static std::array<uint32_t, 3> mac_mode(CGDirectDisplayID id) {
    if (!id || !CGDisplayIsActive(id)) return {};
    auto *mode = CGDisplayCopyDisplayMode(id);
    if (!mode) return {};
    const auto width = CGDisplayModeGetPixelWidth(mode);
    const auto height = CGDisplayModeGetPixelHeight(mode);
    const double hz = CGDisplayModeGetRefreshRate(mode);
    CGDisplayModeRelease(mode);
    if (width < 2 || height < 2 || width > INT32_MAX || height > INT32_MAX) return {};
    // Zero is a valid signal for variable refresh. Keep the controller's
    // chosen rate in that case instead of forcing a nominal 60 Hz.
    return {uint32_t(width), uint32_t(height),
            hz >= 1 && hz <= 1000 ? uint32_t(std::lround(100 * hz)) : 0U};
  }
#endif
  std::array<uint32_t, 3> HostSessionDisplay::physical_mode() {
#if defined(_WIN32)
    DEVMODEW mode {};
    mode.dmSize = sizeof(mode);
    if (EnumDisplaySettingsW(nullptr, ENUM_CURRENT_SETTINGS, &mode)) {
      return {mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency * 100U};
    }
#elif defined(__APPLE__)
    return mac_mode(CGMainDisplayID());
#elif defined(VIBE_HAS_X11)
    // This runs on a one-second maintenance tick. Reuse the connection and
    // query the actual root geometry so a rotation or resize is visible.
    thread_local std::unique_ptr<Display, decltype(&XCloseDisplay)> display(nullptr, XCloseDisplay);
    if (!display) display.reset(XOpenDisplay(nullptr));
    if (!display) return {};
    auto *d = display.get();
    const auto root = DefaultRootWindow(d);
    XWindowAttributes attrs {};
    if (!XGetWindowAttributes(d,root,&attrs) || attrs.width < 2 || attrs.height < 2) return {};
    uint32_t rate = 0;
    int major, minor;
    if (XRRQueryVersion(d,&major,&minor) && (major > 1 || (major == 1 && minor >= 3))) {
      const auto primary = XRRGetOutputPrimary(d,root);
      if (auto *resources = XRRGetScreenResourcesCurrent(d,root)) {
        for (int i=0; i<resources->ncrtc; ++i) {
          auto *crtc = XRRGetCrtcInfo(d,resources,resources->crtcs[i]);
          if (!crtc) continue;
          const bool preferred = primary && crtc->noutput && std::find(crtc->outputs,
            crtc->outputs+crtc->noutput,primary) != crtc->outputs+crtc->noutput;
          if (!rate || preferred) for (int m=0; m<resources->nmode; ++m) {
            const auto &mode = resources->modes[m];
            if (!crtc->mode || crtc->mode != mode.id || !mode.hTotal || !mode.vTotal) continue;
            double hz = double(mode.dotClock) / mode.hTotal / mode.vTotal;
            if (mode.modeFlags & RR_Interlace) hz *= 2;
            if (mode.modeFlags & RR_DoubleScan) hz /= 2;
            if (hz >= 1 && hz <= 1000) rate = uint32_t(std::lround(hz*100));
          }
          XRRFreeCrtcInfo(crtc);
          if (preferred && rate) break;
        }
        XRRFreeScreenResources(resources);
      }
    }
    return {uint32_t(attrs.width),uint32_t(attrs.height),rate};
#endif
    return {};
  }

  bool HostSessionDisplay::is_virtual() const { return driver_ != nullptr; }

  bool HostSessionDisplay::capture_ready() const {
#if defined(_WIN32)
    return driver_ ? !driver_->guard.suspended() && (!force_virtual_ || driver_->isolated)
                   : !force_virtual_;
#elif defined(__APPLE__)
    return !force_virtual_ && mac_display_id_ && area_.content_w > 0 && area_.content_h > 0;
#else
    return true;
#endif
  }

  bool HostSessionDisplay::is_exclusive() const {
#if defined(_WIN32)
    return driver_ && driver_->isolated && (!force_virtual_ || !driver_->guard.suspended());
#else
    return false;
#endif
  }

  void HostSessionDisplay::revalidate_after_resume() noexcept {
#if defined(_WIN32)
    if (!driver_) return;
    driver_->next_check = {};
    // Windows can reuse the same GDI name for a different target after wake.
    if (force_virtual_) driver_->guard.revalidate(std::chrono::steady_clock::now());
#elif defined(__APPLE__)
    display_refresh_at_ = {};
#endif
  }

  bool HostSessionDisplay::keep_alive() noexcept {
#if defined(_WIN32)
    const auto sync_st = platf::display_recovery::read_cross_session_display_state();
    if (static_cast<platf::display_recovery::CrossSessionDisplayMode>(sync_st.mode) ==
        platf::display_recovery::CrossSessionDisplayMode::EmergencyUnlockRequested) {
      platf::display_recovery::write_cross_session_display_state(
        platf::display_recovery::CrossSessionDisplayMode::Clean
      );
      return false;
    }
    const auto now = std::chrono::steady_clock::now();
    if (driver_ && now >= driver_->next_check) {
      driver_->next_check = now + std::chrono::milliseconds(500);
      (void) driver_->control(0x888);
      if (!win_session::is_current_session_wts_active()) {
        return true;
      }
      if (force_virtual_ && driver_->isolated) {
        // A lone physical monitor can replace a sleeping virtual target. Make
        // the held-display loop run configure() again until it proves recovery.
        bool absent = false, sole = false;
        const auto name = display_name(driver_->target, &absent, &sole);
        if (name != device_ || !sole || GetSystemMetrics(SM_CMONITORS) != 1) {
          using O = VirtualDisplayGuard::Observation;
          if (!name.empty() && !sole) (void)driver_->original.isolate(driver_->target);
          driver_->guard.observe(absent ? O::Absent : O::Reconfiguring, now);
        }
      }
    }
#endif
    return true;
  }

  void HostSessionDisplay::set_hdr_policy(bool request_hdr, bool force_sdr) noexcept {
#if defined(_WIN32)
    if (!request_hdr && !force_sdr) {
      hdr_override_.reset();
      return;
    }
    if (!hdr_override_) hdr_override_ = std::make_unique<AdvancedColorOverride>();
    hdr_override_->apply(device_, request_hdr, force_sdr);
#else
    (void)request_hdr; (void)force_sdr;
#endif
  }

  void HostSessionDisplay::release() noexcept {
    hdr_override_.reset();
    if (!requested_w_ && !requested_h_ && !driver_ && !physical_) {
      return;
    }
    scale_.reset();
    physical_.reset();
    driver_.reset();
    device_.clear();
    area_ = {};
    requested_w_ = 0;
    requested_h_ = 0;
    requested_fps_ = 0;
    requested_mode_ = DisplayMode::Mirror;
#if defined(__APPLE__)
    mac_display_id_ = 0;
    display_refresh_at_ = {};
#endif
    stretch_ = false;
    force_virtual_ = false;
  }

  bool HostSessionDisplay::configure(DisplayMode requested, uint32_t w, uint32_t h, uint32_t fps, bool stretch,
                                     const std::function<bool()> &still_active, bool force_virtual,
                                     const std::array<uint8_t, 16> *preferred_guid) {
    if (force_virtual) requested = DisplayMode::Exclusive;
#if defined(_WIN32)
    // A lock change alone must not briefly reactivate the physical desktop.
    // Equal-size non-private virtual sessions still return to the physical display.
    if (is_exclusive() && requested == DisplayMode::Exclusive &&
        (force_virtual || driver_->exclusive_without_privacy)) {
      if (force_virtual_ != force_virtual) {
        platf::display_recovery::write_cross_session_display_state(
          force_virtual
            ? platf::display_recovery::CrossSessionDisplayMode::IsolateVirtual
            : platf::display_recovery::CrossSessionDisplayMode::Clean,
          driver_->target.adapter, driver_->target.id, driver_->guid
        );
      }
      force_virtual_ = force_virtual;
    }
#endif
    bool same_output = w == requested_w_ && h == requested_h_ && requested_mode_ == requested &&
                       force_virtual_ == force_virtual;
#if defined(__APPLE__)
    // Rebind ScreenCaptureKit on a main-display change even when both
    // displays have the same size. Don't query the WindowServer per frame.
    const auto now = std::chrono::steady_clock::now();
    if (same_output && now >= display_refresh_at_) {
      display_refresh_at_ = now + std::chrono::milliseconds(300);
      const auto id = CGMainDisplayID();
      const auto mode = mac_mode(id);
      same_output = id == mac_display_id_ && int(mode[0]) == area_.width && int(mode[1]) == area_.height;
    }
#endif
    bool defer_rate_change = false;
#if defined(_WIN32)
    if (same_output && force_virtual && !driver_) {
      if (fps == requested_fps_ && std::chrono::steady_clock::now() < retry_private_after_) return false;
      same_output = false;
    }
    if (same_output && driver_ && fps != requested_fps_ && fps >= 15 && fps <= 240 &&
        (!still_active || still_active())) {
      // A rate change arriving during resume must not bypass the missing-target
      // grace period, or apply a mode to a newly restored physical monitor.
      defer_rate_change = force_virtual && driver_->guard.suspended();
      bool sole = false, cloned = false;
      const bool attached = !defer_rate_change && display_name(driver_->target, nullptr, &sole, &cloned) == device_
                            && !cloned;
      if (force_virtual && !defer_rate_change && (!attached || !sole || GetSystemMetrics(SM_CMONITORS) != 1)) {
        revalidate_after_resume();
        defer_rate_change = true;
      }
      const auto mhz = limit_virtual_display_millihertz(fps, h, windows_build_number());
      const auto hz = std::max(15U, (mhz+500U)/1000U);
      StreamViewport current {};
      uint32_t active_hz = 0;
      if (attached && !defer_rate_change && display_mode(device_.c_str(),current,&active_hz) &&
          current.width == int(w) && current.height == int(h)) {
        // Rounding 143.98 to 144 or a driver cap must not unplug the monitor.
        if (active_hz+1U >= hz && active_hz <= hz+1U) {
          requested_fps_ = fps;
        } else {
          DEVMODEW desired {};
          desired.dmSize = sizeof(desired);
          desired.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
          desired.dmPelsWidth = w;
          desired.dmPelsHeight = h;
          desired.dmDisplayFrequency = hz;
          // Only re-create if the virtual driver cannot change rate in place.
          if (ChangeDisplaySettingsExW(device_.c_str(),&desired,nullptr,CDS_TEST,nullptr) == DISP_CHANGE_SUCCESSFUL &&
              ChangeDisplaySettingsExW(device_.c_str(),&desired,nullptr,0,nullptr) == DISP_CHANGE_SUCCESSFUL) {
            requested_fps_ = fps;
            stretch_ = stretch;
            area_.fit(int(w),int(h),stretch);
            driver_->guard.created(std::chrono::steady_clock::now());
            return true;
          }
        }
      }
    }
#endif
    if (same_output && (!driver_ || fps == requested_fps_ || defer_rate_change)) {
      // Aspect fitting is a capture/input operation, not a monitor change.
      const bool refit = stretch_ != stretch;
      stretch_ = stretch;
      if (refit && area_.width > 0 && area_.height > 0) area_.fit(int(w),int(h),stretch);
#if defined(_WIN32)
      const auto now = std::chrono::steady_clock::now();
      if (driver_ && now >= driver_->next_check) {
        driver_->next_check = now + std::chrono::milliseconds(500);
        driver_->control(0x888);
        if (!win_session::is_current_session_wts_active()) {
          return refit;
        }
        bool absent = false, sole = false;
        StreamViewport observed {};
        auto name = display_name(driver_->target, &absent, &sole, nullptr, &observed);
        using Observation = VirtualDisplayGuard::Observation;
        using Action = VirtualDisplayGuard::Action;
        auto state = absent ? Observation::Absent :
                     force_virtual ? Observation::Reconfiguring : Observation::Unavailable;
        auto area = area_;
        if (!name.empty()) {
          const int monitors = driver_->isolated ? GetSystemMetrics(SM_CMONITORS) : 1;
          if (driver_->isolated && (monitors != 1 || (force_virtual && !sole))) {
            (void)driver_->original.isolate(driver_->target);
            state = force_virtual && (!sole || monitors > 1)
                      ? Observation::IsolationFailed : Observation::Reconfiguring;
          } else if (name == device_ && !driver_->guard.suspended()) {
            if (area_.needs_source_rebind(observed, driver_->isolated)) {
              area = observed;
              state = Observation::Renamed;
            } else {
              state = Observation::Present;
            }
          } else if (display_mode(name.c_str(),area) &&
                     (driver_->isolated ? (!area.x && !area.y) : (area.x || area.y))) {
            // A game may have changed the mapped monitor's source size while
            // its GDI name was unavailable. Fit the actual source to the stream.
            state = Observation::Renamed;
          } else {
            state = Observation::Reconfiguring;
          }
        }
        switch (driver_->guard.observe(state,now)) {
          case Action::Keep: return refit;
          case Action::Wait: return false;
          case Action::Rebind:
            if (name != device_) {
              device_ = std::move(name);
              scale_ = std::make_unique<HostDisplayScale>(device_,true);
            }
            area_ = area;
            area_.fit(int(w),int(h),stretch);
            return true;
          case Action::Recreate: break;
        }
      } else
#endif
      return refit;
    }
    if (still_active && !still_active()) return false;
    requested_w_ = w;
    requested_h_ = h;
    requested_fps_ = fps;
    requested_mode_ = requested;
    stretch_ = stretch;
    force_virtual_ = force_virtual;
    hdr_override_.reset();
    scale_.reset();
    physical_.reset();
    driver_.reset();
    device_.clear();
    area_ = {};
#if defined(_WIN32)
    if (!display_mode(nullptr, area_)) {
      area_.width = std::max(1, GetSystemMetrics(SM_CXSCREEN));
      area_.height = std::max(1, GetSystemMetrics(SM_CYSCREEN));
    }
    const auto mode = choose_display_mode(requested, area_.width, area_.height, int(w), int(h), force_virtual);
    if (mode == DisplayMode::ResizePhysical) {
      auto physical = std::make_unique<PhysicalOverride>();
      StreamViewport resized {};
      if (physical->resize(w, h, resized)) {
        area_ = resized;
        physical_ = std::move(physical);
      }
    } else if (mode != DisplayMode::Mirror &&
        w >= 320 && h >= 240 && w <= 8192 && h <= 8192 && fps >= 15 && fps <= 240) {
      auto driver = std::make_unique<Driver>();
      driver->exclusive_without_privacy = choose_display_mode(
        requested, area_.width, area_.height, int(w), int(h)) == DisplayMode::Exclusive;
      StreamViewport virtual_area {};
      std::wstring name;
      if (driver->create(w, h, fps, mode == DisplayMode::Exclusive, force_virtual,
                         name, virtual_area, still_active, preferred_guid)) {
        device_ = name;
        area_ = virtual_area;
        driver_ = std::move(driver);
      }
    }
    if (force_virtual && !driver_) {
      // A failed private target must never become a cached physical mirror.
      // Retry without sleeping so unlock and cancellation remain immediate.
      area_ = {};
      retry_private_after_ = std::chrono::steady_clock::now() + std::chrono::seconds(2);
      return false;
    }
    area_.fit(int(w), int(h), stretch);
    scale_ = std::make_unique<HostDisplayScale>(device_, is_virtual(), bool(still_active));
#elif defined(__APPLE__)
    (void) preferred_guid;
    display_refresh_at_ = now + std::chrono::milliseconds(300);
    mac_display_id_ = CGMainDisplayID();
    const auto mode = mac_mode(mac_display_id_);
    // Only an active physical display can be captured. Never silently show
    // a public desktop when a private virtual target is required.
    if (force_virtual || !mode[0] || !mode[1] || w < 2 || h < 2) return false;
    area_.width = int(mode[0]);
    area_.height = int(mode[1]);
    area_.fit(int(w), int(h), stretch);
#else
    (void) still_active;
    (void) preferred_guid;
#if defined(VIBE_HAS_X11)
    if (auto *display = XOpenDisplay(nullptr)) {
      const int screen = DefaultScreen(display);
      area_.width = DisplayWidth(display, screen);
      area_.height = DisplayHeight(display, screen);
      XCloseDisplay(display);
      if (area_.width > 0 && area_.height > 0) area_.fit(int(w), int(h), stretch);
    }
#endif
#endif
    return true;
  }
}
