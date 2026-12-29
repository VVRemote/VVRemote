#include "host_session_display.h"
#include "virtual_display_guard.h"
#include "virtual_mode_change.h"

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
#else
#include "host_unix_display.h"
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

    bool ordinary_desktop() noexcept {
      HDESK desktop = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
      if (!desktop) return false;
      wchar_t name[128] {};
      DWORD size = 0;
      const bool ok = GetUserObjectInformationW(desktop, UOI_NAME, name, sizeof(name), &size) != FALSE;
      CloseDesktop(desktop);
      return ok && !_wcsicmp(name,L"Default");
    }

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
    bool inherited_layout = false;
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
      if (isolated || inherited_layout) {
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
    VirtualOutput observe_output() const {
      VirtualOutput out;
      out.name = display_name(target, nullptr, &out.sole, &out.cloned);
      if (!out.name.empty() && !display_mode(out.name.c_str(), out.area, &out.hz))
        out.name.clear();
      out.monitors = GetSystemMetrics(SM_CMONITORS);
      return out;
    }

    ModeChange change_mode(uint32_t w, uint32_t h, uint32_t fps, VirtualOutput &out,
                           const std::function<bool()> &still_active) {
      const auto mhz = limit_virtual_display_millihertz(fps, h, windows_build_number());
      const auto hz = std::max(15U, (mhz + 500U) / 1000U);
      return switch_virtual_mode(isolated, w, h, hz, out,
        [this] { return observe_output(); },
        [=](const std::wstring &name, bool test, uint32_t frequency) {
          DEVMODEW mode {};
          mode.dmSize = sizeof(mode);
          mode.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
          mode.dmPelsWidth = w;
          mode.dmPelsHeight = h;
          if (frequency) {
            mode.dmFields |= DM_DISPLAYFREQUENCY;
            mode.dmDisplayFrequency = frequency;
          }
          return ChangeDisplaySettingsExW(name.c_str(), &mode, nullptr, test ? CDS_TEST : 0, nullptr)
                 == DISP_CHANGE_SUCCESSFUL;
        },
        [&] { return (!still_active || still_active()) && win_session::is_current_session_wts_active(); },
        [] { std::this_thread::sleep_for(std::chrono::milliseconds(20)); });
    }

    bool create(uint32_t w, uint32_t h, uint32_t fps, bool exclusive, bool require_private,
                std::wstring &name, StreamViewport &area, const std::function<bool()> &still_active,
                const std::array<uint8_t, 16> *preferred_guid) {
      if (exclusive && !inherited_layout) {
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
                           !sole)) {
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
  struct HostSessionDisplay::PhysicalOverride : unix_display::Override {
    using unix_display::Override::Override;
  };
  struct HostSessionDisplay::Driver {};
  struct HostSessionDisplay::AdvancedColorOverride {};
#endif

  HostSessionDisplay::HostSessionDisplay() = default;
  HostSessionDisplay::~HostSessionDisplay() = default;
  std::array<uint32_t, 3> HostSessionDisplay::physical_mode(const std::string &name) {
#if defined(_WIN32)
    (void)name;
    DEVMODEW mode {};
    mode.dmSize = sizeof(mode);
    if (EnumDisplaySettingsW(nullptr, ENUM_CURRENT_SETTINGS, &mode)) {
      return {mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency * 100U};
    }
    return {};
#else
    auto out = unix_display::read(name, false);
    return {out.mode.width, out.mode.height, out.mode.hz_x100};
#endif
  }

  StreamViewport HostSessionDisplay::output_viewport(const std::string &name) {
#if defined(_WIN32)
    StreamViewport area;
    (void)display_mode(name.empty() ? nullptr : std::wstring(name.begin(), name.end()).c_str(), area);
    return area;
#else
    return unix_display::read(name, false).viewport();
#endif
  }

  std::vector<std::string> HostSessionDisplay::output_names() {
    std::vector<std::string> names;
#if !defined(_WIN32)
    for (const auto &out : unix_display::enumerate(false)) if (!out.name.empty()) names.push_back(out.name);
#endif
    return names;
  }

  bool HostSessionDisplay::is_virtual() const { return driver_ != nullptr; }

#if !defined(_WIN32)
  void HostSessionDisplay::set_output_name(const std::string &name) {
    if (selected_output_ == name) return;
    release();
    selected_output_ = name;
  }

  bool HostSessionDisplay::resize_physical(uint32_t w, uint32_t h, uint32_t fps) {
    auto output = unix_display::read(selected_output_);
    if (!output.valid() || !output.id) return false;
    if (physical_ && !physical_->original().same_target(output)) return false;
    const auto requested = output.resolution(w, h, fps);
    if (!requested) return false;
    if (*requested == output.mode) return true;
    // Restore any session scale first and resolve the requested native mode
    // against the untransformed monitor. Never use a cached mode index.
    if (scale_) {
      scale_.reset();
      auto current = unix_display::read(selected_output_);
      if (!output.same_target(current)) return false;
      output = std::move(current);
    }
    auto mode = output.resolution(w, h, fps);
    if (!mode) return false;
    if (!physical_) physical_ = std::make_unique<PhysicalOverride>(output);
    display_refresh_at_ = {};
    return physical_->set(output, *mode);
  }
#endif

  bool HostSessionDisplay::capture_ready() const {
#if defined(_WIN32)
    if (needs_virtual_output(requested_mode_)) {
      return driver_ && !mode_pending_ && driver_->isolated == (requested_mode_ == DisplayMode::Exclusive) &&
             !driver_->guard.suspended() && !device_.empty() && area_.width > 0 && area_.height > 0;
    }
    return !force_virtual_ && area_.width > 0 && area_.height > 0;
#else
    return !force_virtual_ && area_.content_w > 0 && area_.content_h > 0;
#endif
  }

  bool HostSessionDisplay::is_exclusive() const {
#if defined(_WIN32)
    return driver_ && driver_->isolated && !driver_->guard.suspended();
#else
    return false;
#endif
  }

  void HostSessionDisplay::revalidate_after_resume() noexcept {
#if defined(_WIN32)
    if (!driver_) return;
    driver_->next_check = {};
    // Windows can reuse the same GDI name for a different target after wake.
    driver_->guard.revalidate(std::chrono::steady_clock::now());
#else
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
#if defined(_WIN32)
    mode_pending_ = false;
    retry_virtual_after_ = {};
#else
    output_id_ = 0;
    resolved_output_.clear();
    display_refresh_at_ = {};
#if defined(__APPLE__)
    mac_display_id_ = 0;
#endif
#endif
    stretch_ = false;
    force_virtual_ = false;
    virtual_failed_ = false;
  }

  bool HostSessionDisplay::configure(DisplayMode requested, uint32_t w, uint32_t h, uint32_t fps, bool stretch,
                                     const std::function<bool()> &still_active, bool force_virtual,
                                     const std::array<uint8_t, 16> *preferred_guid) {
    if (force_virtual) requested = DisplayMode::Exclusive;
#if defined(_WIN32)
    // Same mode and geometry do not authorize reuse across controllers.
    if (driver_ && preferred_guid &&
        std::memcmp(&driver_->guid, preferred_guid->data(), sizeof(GUID)) != 0) release();
    // A lock change alone must not briefly reactivate the physical desktop.
    if (driver_ && driver_->isolated && requested == DisplayMode::Exclusive) {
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
#if !defined(_WIN32)
    (void) preferred_guid;
    if (force_virtual || w < 2 || h < 2 || w > 8192 || h > 8192) {
      release();
      return false;
    }
    const auto now = std::chrono::steady_clock::now();
    if (same_output && now < display_refresh_at_) {
      if (stretch_ == stretch || !capture_ready()) return false;
      stretch_ = stretch;
      area_.fit(int(w), int(h), stretch);
      return true;
    }
    // Physical mode writes occur only on an explicitly authorized request,
    // never on a refresh timer, a monitor hotplug or a reconnect to a new output.
    if (still_active && !still_active()) return false;
    if (requested != DisplayMode::ResizePhysical && physical_) {
      scale_.reset();
      physical_.reset();
    }
    display_refresh_at_ = now + std::chrono::milliseconds(300);
    const auto out = unix_display::read(selected_output_, false);
    const bool rebind = out.id != output_id_ || out.name != resolved_output_;
    if (rebind) {
      scale_.reset();
      if (physical_ && physical_->original().id != out.id) physical_.reset();
      output_id_ = out.id;
      resolved_output_ = out.name;
      device_.assign(out.name.begin(), out.name.end());
    }
    requested_mode_ = requested;
    requested_w_ = w;
    requested_h_ = h;
    requested_fps_ = fps;
    stretch_ = stretch;
#if defined(__APPLE__)
    mac_display_id_ = out.id;
#endif
    auto next = out.viewport();
    if (out.valid()) {
      next.fit(int(w), int(h), stretch);
      if (out.id && !scale_) scale_ = std::make_unique<HostDisplayScale>(device_, false);
    }
    const bool changed = rebind || area_ != next;
    area_ = next;
    return changed && capture_ready();
#else
    const bool virtual_request = needs_virtual_output(requested);
    mode_pending_ = false;
    const bool valid_mode = w >= 320 && h >= 240 && w <= 8192 && h <= 8192 && fps >= 15 && fps <= 240;
    if (same_output && virtual_request && !driver_) {
      if (fps == requested_fps_ && std::chrono::steady_clock::now() < retry_virtual_after_) return false;
      same_output = false;
    }
    bool waiting_for_target = false;
    if (driver_ && requested_mode_ == requested && virtual_request && valid_mode &&
        (!same_output || fps != requested_fps_)) {
      // Reuse the same lease, monitor, scale restore point and physical
      // topology. A switch between extended and exclusive needs a new layout.
      VirtualOutput current;
      const auto result = driver_->guard.suspended() ? ModeChange::Wait
        : driver_->change_mode(w, h, fps, current, still_active);
      if (result == ModeChange::Cancelled) {
        mode_pending_ = true;
        return false;
      }
      if (result == ModeChange::Applied) {
        if (current.name != device_) {
          device_ = std::move(current.name);
          scale_ = std::make_unique<HostDisplayScale>(device_,true);
        }
        requested_w_ = w;
        requested_h_ = h;
        requested_fps_ = fps;
        stretch_ = stretch;
        area_ = current.area;
        area_.fit(int(w), int(h), stretch);
        driver_->guard.created(std::chrono::steady_clock::now());
        return true;
      }
      if (result == ModeChange::Wait) {
        if (!driver_->guard.suspended()) revalidate_after_resume();
        waiting_for_target = mode_pending_ = true;
      } else {
        // The current EDID may not advertise this custom mode. Recreate
        // only after checking that the attached target cannot switch.
        same_output = false;
      }
    }
    if (waiting_for_target || (same_output && (!driver_ || fps == requested_fps_))) {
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
        bool absent = false, sole = false, cloned = false;
        StreamViewport observed {};
        auto name = display_name(driver_->target, &absent, &sole, &cloned, &observed);
        using Observation = VirtualDisplayGuard::Observation;
        using Action = VirtualDisplayGuard::Action;
        auto state = absent ? Observation::Absent : Observation::Reconfiguring;
        auto area = area_;
        if (!name.empty()) {
          const int monitors = driver_->isolated ? GetSystemMetrics(SM_CMONITORS) : 1;
          if (cloned || (driver_->isolated && (monitors != 1 || !sole)) ||
              (!driver_->isolated && (sole || (!observed.x && !observed.y)))) {
            if (driver_->isolated && (!still_active || still_active()))
              (void)driver_->original.isolate(driver_->target);
            state = Observation::IsolationFailed;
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
        if (driver_->guard.expired(state, now, state == Observation::Reconfiguring && ordinary_desktop())) {
          virtual_failed_ = true;
          mode_pending_ = true;
          return false;
        }
        switch (driver_->guard.observe(state,now)) {
          case Action::Keep: return refit;
          case Action::Wait: return false;
          case Action::Rebind:
            if (waiting_for_target) {
              // Retry with the new identity before binding the capturer.
              return false;
            }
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
    mode_pending_ = false;
    virtual_failed_ = false;
    scale_.reset();
    physical_.reset();
    std::unique_ptr<Driver> replacement;
    if (driver_ && driver_->isolated && requested == DisplayMode::Exclusive && valid_mode) {
      // The new driver instance inherits the disconnect restore point. Do
      // not explicitly turn the physical screens on between virtual modes.
      replacement = std::make_unique<Driver>();
      replacement->original = std::move(driver_->original);
      replacement->inherited_layout = true;
      driver_->isolated = driver_->inherited_layout = false;
    }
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
    } else if (virtual_request && valid_mode) {
      auto driver = replacement ? std::move(replacement) : std::make_unique<Driver>();
      StreamViewport virtual_area {};
      std::wstring name;
      if (driver->create(w, h, fps, mode == DisplayMode::Exclusive, force_virtual,
                         name, virtual_area, still_active, preferred_guid)) {
        device_ = name;
        area_ = virtual_area;
        driver_ = std::move(driver);
      }
    }
    if (virtual_request && !driver_) {
      // A failed virtual request must never bind the physical viewport.
      area_ = {};
      virtual_failed_ = !still_active || still_active();
      retry_virtual_after_ = std::chrono::steady_clock::now() + std::chrono::seconds(2);
      return false;
    }
    area_.fit(int(w), int(h), stretch);
    scale_ = std::make_unique<HostDisplayScale>(device_, is_virtual(), bool(still_active));
#endif
    return true;
#endif
  }
}
