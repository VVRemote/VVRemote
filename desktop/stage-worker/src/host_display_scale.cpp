#include "host_display_scale.h"

#if defined(_WIN32)
  #include <windows.h>
  #include <atomic>
  #include <utility>
  #include <vector>
#else
  #include <algorithm>
  #include <atomic>
  #include <cmath>
  #include <cstdlib>
  #include <cstring>
  #include <string_view>
  #if defined(__APPLE__)
    #include <CoreGraphics/CoreGraphics.h>
  #elif defined(VIBE_HAS_X11)
    #include <X11/Xlib.h>
  #endif
#endif

namespace vibe::host_daemon {
#if defined(_WIN32)
  namespace {
    struct ScaleQuery {
      DISPLAYCONFIG_DEVICE_INFO_HEADER header {};
      int32_t minimum {}, current {}, maximum {};
    };
    struct ScaleChange {
      DISPLAYCONFIG_DEVICE_INFO_HEADER header {};
      int32_t relative {};
    };
    struct Output {
      LUID adapter {};
      UINT32 source {};
      LUID target_adapter {};
      UINT32 target {};
      std::wstring monitor_path;
    };
    bool same_adapter(LUID a, LUID b) noexcept {
      return a.HighPart == b.HighPart && a.LowPart == b.LowPart;
    }
    bool same_output(const Output &a, const Output &b) noexcept {
      return a.source == b.source && a.target == b.target &&
             same_adapter(a.adapter, b.adapter) && same_adapter(a.target_adapter, b.target_adapter) &&
             a.monitor_path == b.monitor_path;
    }

    // Match the GDI output used by the capturer. Never silently choose the
    // primary monitor when a virtual output was removed or has not arrived.
    bool resolve(const std::wstring &device, bool is_virtual, Output &out) {
      if (device.empty()) return false;
      for (int attempt = 0; attempt < 3; ++attempt) {
        UINT32 n = 0, m = 0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &n, &m) != ERROR_SUCCESS ||
            !n || !m || n > 1024 || m > 4096) return false;
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(n);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(m);
        const LONG rc = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &n, paths.data(), &m, modes.data(), nullptr);
        if (rc == ERROR_INSUFFICIENT_BUFFER) continue;
        if (rc != ERROR_SUCCESS) return false;
        for (UINT32 i = 0; i < n; ++i) {
          const auto &source = paths[i].sourceInfo;
          const auto &target = paths[i].targetInfo;
          DISPLAYCONFIG_SOURCE_DEVICE_NAME name {};
          name.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, sizeof(name), source.adapterId, source.id};
          if (DisplayConfigGetDeviceInfo(&name.header) == ERROR_SUCCESS &&
              _wcsicmp(name.viewGdiDeviceName, device.c_str()) == 0) {
            out = {source.adapterId, source.id, target.adapterId, target.id, {}};
            if (is_virtual) return true;
            // A cloned source would affect more than one display. Do not use
            // its first target as authority for a persistent recovery record.
            for (UINT32 j = 0; j < n; ++j) {
              const auto &other = paths[j].sourceInfo;
              if (j != i && same_adapter(source.adapterId, other.adapterId) && source.id == other.id)
                return true;
            }
            DISPLAYCONFIG_TARGET_DEVICE_NAME monitor {};
            monitor.header = {DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, sizeof(monitor), target.adapterId, target.id};
            if (DisplayConfigGetDeviceInfo(&monitor.header) == ERROR_SUCCESS &&
                monitor.outputTechnology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL &&
                monitor.outputTechnology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED &&
                _wcsicmp(monitor.monitorFriendlyDeviceName, L"VV Remote") != 0) {
              out.monitor_path = monitor.monitorDevicePath;
            }
            return true;
          }
        }
        break;
      }
      return false;
    }

    // The same per-source DisplayConfig operations used by Vibepollo's
    // Windows virtual_display.cpp. Unsupported or custom DPI is read-only.
    bool read_scale(const Output &out, DisplayScaleRange &range) noexcept {
      ScaleQuery query {};
      query.header = {static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-3), sizeof(query), out.adapter, out.source};
      if (DisplayConfigGetDeviceInfo(&query.header) != ERROR_SUCCESS) return false;
      range = {query.minimum, query.current, query.maximum};
      return range.valid();
    }
    std::atomic_uint32_t next_output {1};
    // Legacy DISPLAYn-only records cannot prove which monitor was changed.
    constexpr wchar_t kScaleRecoveryKeyW[] = L"Software\\VVRemote\\DisplayScaleRecovery\\Monitors";

    void save_scale_recovery(const std::wstring &monitor_path, int original, int applied) noexcept {
      if (monitor_path.empty()) return;
      HKEY key = nullptr;
      if (RegCreateKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, nullptr, 0, KEY_WRITE, nullptr, &key, nullptr) == ERROR_SUCCESS) {
        const ScaleRecovery val {uint32_t(original), uint32_t(applied)};
        (void) RegSetValueExW(key, monitor_path.c_str(), 0, REG_BINARY, reinterpret_cast<const BYTE *>(&val), sizeof(val));
        RegCloseKey(key);
      }
    }

    void clear_scale_recovery(const std::wstring &monitor_path) noexcept {
      if (monitor_path.empty()) return;
      HKEY key = nullptr;
      if (RegOpenKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, KEY_SET_VALUE, &key) == ERROR_SUCCESS) {
        (void) RegDeleteValueW(key, monitor_path.c_str());
        RegCloseKey(key);
      }
    }

  }

  struct HostDisplayScale::Impl {
    std::wstring device;
    bool is_virtual = false, initialized = false, changed = false;
    uint32_t generation = next_output.fetch_add(1, std::memory_order_relaxed);
    Output output {};
    int original = 0, last_applied = 0;

    bool read(DisplayScaleRange &range) {
      Output live {};
      if (!resolve(device, is_virtual, live) || (initialized && !same_output(live, output)) || !read_scale(live, range))
        return false;
      if (!initialized) {
        output = live;
        original = range.percent();
        initialized = true;
      }
      return true;
    }

    bool set(int desired, DisplayScaleRange &range) {
      int relative = 0;
      if (!range.relative(desired, relative)) return false;
      if (desired == range.percent()) return true;
      if (desired != original) save_scale_recovery(output.monitor_path, original, desired);
      ScaleChange change {};
      change.header = {static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-4), sizeof(change), output.adapter, output.source};
      change.relative = relative;
      if (DisplayConfigSetDeviceInfo(&change.header) != ERROR_SUCCESS) {
        if (changed) save_scale_recovery(output.monitor_path, original, last_applied);
        else clear_scale_recovery(output.monitor_path);
        return false;
      }
      changed = true;
      last_applied = desired;
      for (int i = 0; i < 5; ++i) {
        if (i) Sleep(25);
        DisplayScaleRange now {};
        if (!read_scale(output, now)) continue;
        range = now;
        if (range.percent() == desired) {
          changed = desired != original;
          if (!changed) clear_scale_recovery(output.monitor_path);
          return true;
        }
      }
      return false;
    }

    void recover() {
      if (is_virtual || output.monitor_path.empty()) return;
      ScaleRecovery saved {};
      DWORD bytes = sizeof(saved);
      if (RegGetValueW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, output.monitor_path.c_str(),
                       RRF_RT_REG_BINARY, nullptr, &saved, &bytes) != ERROR_SUCCESS || bytes != sizeof(saved)) return;
      DisplayScaleRange live {};
      const bool same_monitor = read(live);
      const auto action = saved.action(live, same_monitor);
      if (action == ScaleRecovery::Action::Discard) clear_scale_recovery(output.monitor_path);
      if (action != ScaleRecovery::Action::Restore) return;
      original = int(saved.original);
      last_applied = int(saved.applied);
      changed = true;
      (void) set(original, live);
    }
  };

  HostDisplayScale::HostDisplayScale(const std::wstring &device, bool is_virtual, bool recover)
      : impl_(std::make_unique<Impl>()) {
    impl_->device = device;
    impl_->is_virtual = is_virtual;
    if (device.empty() && !is_virtual) {
      MONITORINFOEXW primary {};
      primary.cbSize = sizeof(primary);
      if (GetMonitorInfoW(MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY), &primary))
        impl_->device = primary.szDevice;
    }
    DisplayScaleRange initial {};
    if (impl_->read(initial) && recover) impl_->recover();
  }

  HostDisplayScale::~HostDisplayScale() {
    if (!impl_->changed) return;
    try {
      for (int attempt = 0; attempt < 2; ++attempt) {
        if (attempt) Sleep(30);
        DisplayScaleRange live {};
        if (!impl_->read(live)) continue;
        if (live.percent() != impl_->last_applied) {
          clear_scale_recovery(impl_->output.monitor_path);
          return;
        }
        if (impl_->set(impl_->original, live)) return;
      }
    } catch (...) {
      // Leave the physical display record available for a later recovery.
    }
  }

  bool HostDisplayScale::request(int percent, uint32_t output, DisplayScaleSnapshot &state) noexcept {
    state = {};
    try {
      DisplayScaleRange live {};
      if (!impl_->read(live)) return false;
      bool accepted = percent == 0;
      if (percent != 0 && output == impl_->generation) {
        accepted = impl_->set(percent == -1 ? impl_->original : percent, live);
      }
      state = {uint32_t(live.percent()), uint32_t(impl_->original), uint32_t(live.limit()),
               uint32_t(impl_->is_virtual), impl_->generation};
      return accepted;
    } catch (...) {
      return false;
    }
  }
#else
  namespace {
    std::atomic_uint32_t next_posix_output {1};

    uint32_t clamp_scale_percent(double raw_percent) noexcept {
      if (!std::isfinite(raw_percent) || raw_percent < 100.0) return 100U;
      const long rounded = std::lround(raw_percent);
      return static_cast<uint32_t>(std::clamp<long>(rounded, 100L, 500L));
    }

#if !defined(__APPLE__) && defined(VIBE_HAS_X11)
    bool parse_xft_dpi(const char *xrm, double &out_dpi) noexcept {
      if (xrm == nullptr) return false;
      std::string_view sv(xrm);
      std::size_t pos = 0;
      while (pos < sv.size()) {
        std::size_t eol = sv.find('\n', pos);
        if (eol == std::string_view::npos) eol = sv.size();
        std::string_view line = sv.substr(pos, eol - pos);
        pos = eol + 1U;
        const std::size_t key_pos = line.find("Xft.dpi:");
        if (key_pos == std::string_view::npos) continue;
        std::string_view val = line.substr(key_pos + 8U);
        while (!val.empty() && (val.front() == ' ' || val.front() == '\t')) val.remove_prefix(1);
        if (val.empty()) continue;
        char buf[64] {};
        const std::size_t copy_len = std::min(val.size(), sizeof(buf) - 1U);
        std::memcpy(buf, val.data(), copy_len);
        char *end = nullptr;
        const double parsed = std::strtod(buf, &end);
        if (end != buf && std::isfinite(parsed) && parsed >= 48.0 && parsed <= 960.0) {
          out_dpi = parsed;
          return true;
        }
      }
      return false;
    }
#endif

    uint32_t query_posix_scale_percent() noexcept {
#if defined(__APPLE__)
      const CGDirectDisplayID id = CGMainDisplayID();
      if (id && CGDisplayIsActive(id)) {
        if (auto *mode = CGDisplayCopyDisplayMode(id)) {
          const std::size_t px_w = CGDisplayModeGetPixelWidth(mode);
          const std::size_t pt_w = CGDisplayModeGetWidth(mode);
          CGDisplayModeRelease(mode);
          if (px_w > 0 && pt_w > 0) {
            return clamp_scale_percent((double(px_w) / double(pt_w)) * 100.0);
          }
        }
      }
      return 100U;
#else
#if defined(VIBE_HAS_X11)
      if (Display *d = XOpenDisplay(nullptr)) {
        double dpi = 0.0;
        const bool have_xft = parse_xft_dpi(XResourceManagerString(d), dpi);
        if (!have_xft) {
          const int screen = DefaultScreen(d);
          const int px_w = DisplayWidth(d, screen);
          const int mm_w = DisplayWidthMM(d, screen);
          if (px_w > 0 && mm_w > 0) {
            const double phys_dpi = (double(px_w) * 25.4) / double(mm_w);
            if (phys_dpi >= 96.0 && phys_dpi <= 480.0) {
              dpi = phys_dpi;
            }
          }
        }
        XCloseDisplay(d);
        if (dpi >= 96.0) {
          return clamp_scale_percent((dpi / 96.0) * 100.0);
        }
      }
#endif
      for (const char *env_name : {"GDK_SCALE", "QT_SCALE_FACTOR"}) {
        if (const char *v = std::getenv(env_name); v != nullptr && v[0] != '\0') {
          char *end = nullptr;
          const double factor = std::strtod(v, &end);
          if (end != v && std::isfinite(factor) && factor >= 1.0 && factor <= 5.0) {
            return clamp_scale_percent(factor * 100.0);
          }
        }
      }
      return 100U;
#endif
    }
  }  // namespace

  struct HostDisplayScale::Impl {
    bool available = false;
    uint32_t generation = 0;
    uint32_t original = 100;
  };

  HostDisplayScale::HostDisplayScale(const std::wstring & /*device*/, bool is_virtual, bool /*recover*/)
      : impl_(std::make_unique<Impl>()) {
    // Virtual displays are Windows-only; reject unavailable virtual targets so
    // callers and tests receive an empty snapshot with output == 0.
    if (is_virtual) {
      impl_->available = false;
      return;
    }
    impl_->available = true;
    impl_->generation = next_posix_output.fetch_add(1, std::memory_order_relaxed);
    if (impl_->generation == 0U) {
      impl_->generation = next_posix_output.fetch_add(1, std::memory_order_relaxed);
    }
    impl_->original = query_posix_scale_percent();
  }

  HostDisplayScale::~HostDisplayScale() = default;

  bool HostDisplayScale::request(int percent, uint32_t output, DisplayScaleSnapshot &state) noexcept {
    state = {};
    if (!impl_ || !impl_->available || impl_->generation == 0U) {
      return false;
    }
    const uint32_t current = query_posix_scale_percent();
    const uint32_t original = std::clamp(impl_->original, 100U, 500U);
    const uint32_t maximum = std::clamp(std::max(current, original), 100U, 500U);
    state = {current, original, maximum, 0U, impl_->generation};
    if (percent == 0) {
      return true;
    }
    if (output != impl_->generation) {
      return false;
    }
    if (percent == -1) {
      return current == original;
    }
    return percent > 0 && static_cast<uint32_t>(percent) == current;
  }
#endif
}
