#include "host_session_display.h"
#include "virtual_display_guard.h"
#include "virtual_mode_change.h"
#include "virtual_display_start.h"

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
#include "host_advanced_color.h"
#include "host_win_session.h"
#include "virtual_display_path.h"
#include "win_render_adapter.h"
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
    using Target = VirtualTarget;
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

    bool apply_virtual_display_mode(const wchar_t *name, uint32_t w, uint32_t h, uint32_t target_hz,
                                    const std::function<bool()> &same_output) {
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
      if (!same_output()) return false;
      if (ChangeDisplaySettingsExW(name, &desired, nullptr, 0, nullptr) == DISP_CHANGE_SUCCESSFUL) {
        return true;
      }
      desired.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
      return same_output() && ChangeDisplaySettingsExW(name, &desired, nullptr, 0, nullptr) == DISP_CHANGE_SUCCESSFUL;
    }

    struct Topology {
      std::vector<DISPLAYCONFIG_PATH_INFO> paths;
      std::vector<DISPLAYCONFIG_MODE_INFO> modes;

      bool snapshot(UINT32 flags = QDC_ONLY_ACTIVE_PATHS) {
        for (int attempt = 0; attempt < 3; ++attempt) {
          UINT32 n = 0, m = 0;
          if (GetDisplayConfigBufferSizes(flags, &n, &m) || !n) return false;
          paths.resize(n);
          modes.resize(m);
          LONG rc = QueryDisplayConfig(flags, &n, paths.data(), &m, modes.data(), nullptr);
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

      using Isolation = VirtualDisplayStart::Isolation;
      Isolation isolate(const Target &target, uint32_t w = 0, uint32_t h = 0, uint32_t hz = 0,
                        const std::function<bool()> &active = {}) {
        Topology current;
        // Only startup supplies a mode that can activate a disabled path.
        if (!(w && h && hz && current.snapshot(QDC_ALL_PATHS)) && !current.snapshot())
          return Isolation::Unavailable;
        unsigned active_count = 0;
        bool target_active = false;
        for (const auto &path : current.paths) {
          if (!(path.flags & DISPLAYCONFIG_PATH_ACTIVE)) continue;
          ++active_count;
          if (target.matches(path) && path.targetInfo.targetAvailable) target_active = true;
        }
        if (target_active && active_count == 1) return Isolation::AlreadySole;
        auto result = Isolation::Unavailable;
        for (auto route : current.paths) {
          if (!target.matches(route) || !route.targetInfo.targetAvailable) continue;
          if (target_active && !(route.flags & DISPLAYCONFIG_PATH_ACTIVE)) continue;
          if (w && h && hz) {
            auto chosen = route;
            DISPLAYCONFIG_MODE_INFO mode {};
            if (!prepare_exclusive_path(chosen, mode, target, w, h, hz)) continue;
            // Submit only the verified virtual target. A separate SDC_VALIDATE
            // here can block behind hotplug while the physical paths stay on.
            // On rejection, retain the checked current-timing fallback below.
            Topology only {{chosen}, {mode}};
            result = Isolation::Rejected;
            if (active && !active()) return Isolation::Rejected;
            if (only.apply(SDC_APPLY)) return Isolation::Applied;
          }
          // A driver can require its currently active timing during the
          // transition. Correct its size only after isolation is confirmed.
          if (!(route.flags & DISPLAYCONFIG_PATH_ACTIVE)) continue;
          const auto source = route.sourceInfo.modeInfoIdx;
          const auto signal = route.targetInfo.modeInfoIdx;
          if (source >= current.modes.size() || signal >= current.modes.size()) return result;
          auto screen = current.modes[source];
          if (screen.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE ||
              current.modes[signal].infoType != DISPLAYCONFIG_MODE_INFO_TYPE_TARGET) return result;
          screen.sourceMode.position = {0, 0};
          route.sourceInfo.modeInfoIdx = 0;
          route.targetInfo.modeInfoIdx = 1;
          Topology only {{route}, {screen, current.modes[signal]}};
          return only.apply(SDC_VALIDATE) && (!active || active()) && only.apply(SDC_APPLY)
                   ? Isolation::Applied : Isolation::Rejected;
        }
        return result;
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
        if (!target.matches(route) || !route.targetInfo.targetAvailable) continue;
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
    uint64_t selected_adapter = 0, failures = 0;
    enum class RenderStatus : unsigned { Default, Accepted, Rejected, InUseOrUnknown, SystemPreference, Unsupported };
    RenderStatus render_status = RenderStatus::Default;
    bool added = false;
    bool isolated = false;
    bool inherited_layout = false;
    VirtualDisplayGuard guard;
    VirtualModeStability stability;
    Topology original;
    std::chrono::steady_clock::time_point next_check {};

    bool control(DWORD op, void *in = nullptr, DWORD in_size = 0, void *out = nullptr, DWORD out_size = 0) {
      DWORD received = 0;
      const bool ok = DeviceIoControl(handle, CTL_CODE(FILE_DEVICE_UNKNOWN, op, METHOD_BUFFERED, FILE_ANY_ACCESS),
                                      in, in_size, out, out_size, &received, nullptr) && received >= out_size;
      if (!ok && op == 0x888) ++failures;
      return ok;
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
    void watch_mode(std::chrono::steady_clock::time_point now, const std::wstring &device) {
      DEVMODEW saved {};
      saved.dmSize = sizeof(saved);
      if (!device.empty() && EnumDisplaySettingsW(device.c_str(), ENUM_REGISTRY_SETTINGS, &saved))
        stability.begin(now, int(saved.dmPelsWidth), int(saved.dmPelsHeight));
      else
        stability.begin(now);
    }

    VirtualOutput observe_output() const {
      VirtualOutput out;
      StreamViewport source {};
      out.name = display_name(target, nullptr, &out.sole, &out.cloned, &source);
      if (!out.name.empty() && (!display_mode(out.name.c_str(), out.area, &out.hz) || source != out.area))
        out.area = {}; // GDI and CCD have not converged on this source yet.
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

    bool open() {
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
        if (control(0x8ff, nullptr, 0, version, sizeof(version)) &&
            version[0] == 0 && version[1] >= 2 && control(0x888)) return true;
        CloseHandle(handle);
        handle = INVALID_HANDLE_VALUE;
      }
      return false;
    }

    bool create(uint32_t w, uint32_t h, uint32_t fps, bool exclusive, bool require_private,
                std::wstring &name, StreamViewport &area, const std::function<bool()> &still_active,
                const std::array<uint8_t, 16> *preferred_guid, uint64_t render_id) {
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
      if (handle == INVALID_HANDLE_VALUE && !open()) return false;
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
      const auto active = [&] {
        return (!still_active || still_active()) && win_session::is_current_session_wts_active();
      };
      if (!active()) return false;
      if (render_id) {
        Topology live;
        if (windows_build_number() < 18362) render_status = RenderStatus::Unsupported;
        else if (render_adapter::configured_by_user()) render_status = RenderStatus::SystemPreference;
        else if (!live.snapshot() || !render_adapter::can_set(render_id, false, live.paths, render_adapter::physical))
          render_status = RenderStatus::InUseOrUnknown;
        else {
          if (!active()) return false;
          // SudoVDA 0.2 IOCTL_SET_RENDER_ADAPTER is an optional preference.
          // The capture path independently verifies the OS-selected output.
          auto luid = std::bit_cast<LUID>(render_id);
          if (control(0x802, &luid, sizeof(luid))) {
            selected_adapter = render_id;
            render_status = RenderStatus::Accepted;
          } else render_status = RenderStatus::Rejected;
        }
        if (!active()) return false;
      }
      added = control(0x800, &params, sizeof(params), &target, sizeof(target));
      if (!added && preferred_guid != nullptr && active()) {
        (void) control(0x801, &guid, sizeof(guid));
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        if (!active()) return false;
        added = control(0x800, &params, sizeof(params), &target, sizeof(target));
      }
      if (!added) return false;
      using namespace std::chrono_literals;
      using Clock = std::chrono::steady_clock;
      const auto added_at = Clock::now();
      const auto deadline = added_at + 4s;
      VirtualDisplayStart startup;
      // An unsuccessful attachment can still change the physical layout.
      // Transfer responsibility for its restoration as soon as we add it.
      if (exclusive) inherited_layout = true;
      while (Clock::now() < deadline && active()) {
        if (Clock::now() >= next_check) {
          if (!control(0x888)) return false;
          next_check = Clock::now() + 400ms;
        }
        if (startup.isolation_due(Clock::now(), exclusive)) {
          const auto result = original.isolate(target, w, h, target_hz, active);
          startup.isolation_result(Clock::now(), result);
          if (result == VirtualDisplayStart::Isolation::Unavailable) {
            // Only poll quickly during initial hotplug. A slow driver still
            // gets the entire discovery window, without repeated mode writes.
            std::this_thread::sleep_for(Clock::now() < added_at + 200ms ? 8ms : 25ms);
            continue;
          }
        }
        auto live = observe_output();
        const auto now = Clock::now();
        using Step = VirtualDisplayStart::Step;
        switch (startup.inspect(now, exclusive, live, w, h, target_hz)) {
          case Step::SetMode:
            (void)apply_virtual_display_mode(live.name.c_str(), w, h, target_hz, [&] {
              if (!active()) return false;
              const auto verified = observe_output();
              return verified.name == live.name && verified.ready(exclusive);
            });
            break;
          case Step::Ready:
            if (!active() || !control(0x888)) return false;
            name = std::move(live.name);
            area = live.area;
            isolated = exclusive;
            if (isolated && require_private) {
              platf::display_recovery::write_cross_session_display_state(
                platf::display_recovery::CrossSessionDisplayMode::IsolateVirtual,
                target.adapter, target.id, guid
              );
            }
            guard.created(now);
            watch_mode(now, name);
            next_check = now + 200ms;
            return true;
          case Step::Wait: break;
        }
        std::this_thread::sleep_for(25ms);
      }
      return false;
    }
  };
  struct HostSessionDisplay::AdvancedColorOverride : WinAdvancedColorOverride {};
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
#if defined(_WIN32)
  uint64_t HostSessionDisplay::selected_adapter() const noexcept { return driver_ ? driver_->selected_adapter : 0; }
  unsigned HostSessionDisplay::render_request_status() const noexcept {
    return driver_ ? static_cast<unsigned>(driver_->render_status) : 0;
  }
  uint64_t HostSessionDisplay::driver_failures() const noexcept {
    return previous_failures_ + (driver_ ? driver_->failures : 0);
  }
#endif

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

#if defined(_WIN32)
  bool HostSessionDisplay::waiting_for_desktop() noexcept {
    return !ordinary_desktop() || !win_session::is_current_session_wts_active();
  }
#endif

  bool HostSessionDisplay::capture_ready() const {
#if defined(_WIN32)
    if (mode_pending_) return false;
    if (needs_virtual_output(requested_mode_)) {
      return driver_ && driver_->isolated == (requested_mode_ == DisplayMode::Exclusive) &&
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
    retry_virtual_after_ = {};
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
      if (!driver_->control(0x888)) {
        // Unavailable hardware must not be treated as a local privacy unlock.
        driver_->guard.observe(VirtualDisplayGuard::Observation::DriverOffline, now);
        return true;
      }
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
    resize_pending_ = false;
    retry_virtual_after_ = {};
    recovery_ = {};
    previous_failures_ = 0;
    recreates_ = 0;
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
#if defined(_WIN32)
    if (same_output && !needs_virtual_output(requested))
      same_output = reuse_physical_output(area_.width, area_.height, resize_pending_, waiting_for_desktop);
#endif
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
    const bool needs_change = !driver_ || !same_output || fps != requested_fps_;
    if (defer_virtual_setup(virtual_request, valid_mode, needs_change, waiting_for_desktop)) {
      // Keep this lease and restore point. A changed request must not expose
      // the previously bound output while topology changes are unavailable.
      mode_pending_ = true;
      virtual_failed_ = false;
      retry_virtual_after_ = {};
      return false;
    }
    if (same_output && virtual_request && !driver_) {
      if (fps == requested_fps_ && std::chrono::steady_clock::now() < retry_virtual_after_) return false;
      same_output = false;
    }
    std::unique_ptr<Driver> replacement;
    bool waiting_for_target = false;
    if (driver_ && requested_mode_ == requested && virtual_request && valid_mode &&
        (!same_output || fps != requested_fps_)) {
      // Reuse the same lease, monitor, scale restore point and physical
      // topology. A switch between extended and exclusive needs a new layout.
      VirtualOutput current;
      const auto result = driver_->guard.suspended() || !driver_->control(0x888) ? ModeChange::Wait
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
        const auto changed_at = std::chrono::steady_clock::now();
        driver_->guard.created(changed_at);
        driver_->watch_mode(changed_at, device_);
        driver_->next_check = changed_at + std::chrono::milliseconds(200);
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
        const bool responsive = driver_->control(0x888);
        if (!win_session::is_current_session_wts_active()) {
          driver_->guard.revalidate(now);
          return false;
        }
        bool absent = false, sole = false, cloned = false;
        StreamViewport observed {};
        auto name = responsive ? display_name(driver_->target, &absent, &sole, &cloned, &observed)
                               : std::wstring {};
        using Observation = VirtualDisplayGuard::Observation;
        using Action = VirtualDisplayGuard::Action;
        auto state = !responsive ? Observation::DriverOffline :
                     absent ? Observation::Absent : Observation::Reconfiguring;
        auto area = area_;
        if (!name.empty()) {
          const int monitors = driver_->isolated ? GetSystemMetrics(SM_CMONITORS) : 1;
          if (cloned || (driver_->isolated && (monitors != 1 || !sole)) ||
              (!driver_->isolated && (sole || (!observed.x && !observed.y)))) {
            if (driver_->isolated && (!still_active || still_active()))
              (void)driver_->original.isolate(driver_->target);
            state = Observation::IsolationFailed;
          } else if (observed.width <= 0 || observed.height <= 0 ||
                     (driver_->isolated && (observed.x || observed.y))) {
            state = Observation::Reconfiguring;
          } else if (name == device_ && !driver_->guard.suspended()) {
            if (area_.needs_source_rebind(observed, driver_->isolated)) {
              area = observed;
              state = Observation::Renamed;
            } else {
              state = Observation::Present;
            }
          } else {
            // A renamed or suspended output needs a consistent readback
            // before either the capture path or the input mapper can use it.
            area = {};
            if (display_mode(name.c_str(),area) && area == observed)
              state = Observation::Renamed;
          }
        }
        if (!waiting_for_target && (state == Observation::Renamed || state == Observation::Present)) {
          // A driver reset can restore the registry timing well after startup.
          const bool matching = area.width == int(w) && area.height == int(h);
          using Check = VirtualModeStability::Step;
          const bool restored = !matching && driver_->stability.saved_mode(area) && ordinary_desktop();
          const auto check = driver_->stability.inspect(now, matching, restored);
          if (check != Check::Accept) {
            state = Observation::Reconfiguring;
            driver_->next_check = now + std::chrono::milliseconds(150);
            if (check == Check::Repair && ordinary_desktop()) {
              VirtualOutput confirmed;
              const auto rc = driver_->change_mode(w, h, fps, confirmed, still_active);
              if (rc == ModeChange::Applied) {
                area = confirmed.area;
                name = std::move(confirmed.name);
                state = Observation::Renamed;
              }
            } else if (check == Check::Failed && ordinary_desktop()) {
              virtual_failed_ = mode_pending_ = true;
              return false;
            }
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
            virtual_failed_ = false;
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
          case Action::Recreate:
            if (!ordinary_desktop() || (still_active && !still_active())) return false;
            // Keep the original topology and privacy lease until the driver
            // is accepting commands again. Probe without adding any monitor.
            switch (recovery_.attempt(now)) {
              case VirtualDisplayRecovery::Decision::Wait: return false;
              case VirtualDisplayRecovery::Decision::Failed:
                virtual_failed_ = true;
                return false;
              case VirtualDisplayRecovery::Decision::Probe: break;
            }
            replacement = std::make_unique<Driver>();
            if (!replacement->open()) return false;
            break;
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
    if (driver_ && driver_->isolated && requested == DisplayMode::Exclusive && valid_mode) {
      // The new driver instance inherits the disconnect restore point. Do
      // not explicitly turn the physical screens on between virtual modes.
      if (!replacement) replacement = std::make_unique<Driver>();
      replacement->original = std::move(driver_->original);
      replacement->inherited_layout = true;
      driver_->isolated = driver_->inherited_layout = false;
    }
    if (driver_) {
      previous_failures_ += driver_->failures;
      if (virtual_request) ++recreates_;
    }
    driver_.reset();
    device_.clear();
    area_ = {};
    resize_pending_ = false;
#if defined(_WIN32)
    if (!display_mode(nullptr, area_)) {
      area_.width = GetSystemMetrics(SM_CXSCREEN);
      area_.height = GetSystemMetrics(SM_CYSCREEN);
    }
    if (!virtual_request && (area_.width <= 0 || area_.height <= 0)) {
      area_ = {};
      mode_pending_ = waiting_for_desktop();
      return false;
    }
    const auto mode = choose_display_mode(requested, area_.width, area_.height, int(w), int(h), force_virtual);
    if (mode == DisplayMode::ResizePhysical) {
      if (waiting_for_desktop()) {
        resize_pending_ = true;
      } else {
        auto physical = std::make_unique<PhysicalOverride>();
        StreamViewport resized {};
        if (physical->resize(w, h, resized)) {
          area_ = resized;
          physical_ = std::move(physical);
        } else {
          resize_pending_ = waiting_for_desktop();
        }
      }
    } else if (virtual_request && valid_mode) {
      auto driver = replacement ? std::move(replacement) : std::make_unique<Driver>();
      StreamViewport virtual_area {};
      std::wstring name;
      if (driver->create(w, h, fps, mode == DisplayMode::Exclusive, force_virtual,
                         name, virtual_area, still_active, preferred_guid, render_adapter_)) {
        device_ = name;
        area_ = virtual_area;
        driver_ = std::move(driver);
      }
    }
    if (virtual_request && !driver_) {
      // A failed virtual request must never bind the physical viewport.
      area_ = {};
      // The desktop can change while the driver is creating the output.
      mode_pending_ = valid_mode && waiting_for_desktop();
      virtual_failed_ = !mode_pending_ && (!still_active || still_active());
      retry_virtual_after_ = mode_pending_ ? std::chrono::steady_clock::time_point{} :
        std::chrono::steady_clock::now() + std::chrono::seconds(2);
      return false;
    }
    area_.fit(int(w), int(h), stretch);
    scale_ = std::make_unique<HostDisplayScale>(device_, is_virtual(), bool(still_active));
#endif
    return true;
#endif
  }
}
