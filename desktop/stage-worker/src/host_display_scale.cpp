#include "host_display_scale.h"

#if defined(_WIN32)
  #include <atomic>
  #include <utility>
  #include <vector>
  #include <windows.h>
#else
  #include "host_unix_display.h"

  #include <atomic>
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
      if (device.empty()) {
        return false;
      }
      for (int attempt = 0; attempt < 3; ++attempt) {
        UINT32 n = 0, m = 0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &n, &m) != ERROR_SUCCESS ||
            !n || !m || n > 1024 || m > 4096) {
          return false;
        }
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(n);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(m);
        const LONG rc = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &n, paths.data(), &m, modes.data(), nullptr);
        if (rc == ERROR_INSUFFICIENT_BUFFER) {
          continue;
        }
        if (rc != ERROR_SUCCESS) {
          return false;
        }
        for (UINT32 i = 0; i < n; ++i) {
          const auto &source = paths[i].sourceInfo;
          const auto &target = paths[i].targetInfo;
          DISPLAYCONFIG_SOURCE_DEVICE_NAME name {};
          name.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, sizeof(name), source.adapterId, source.id};
          if (DisplayConfigGetDeviceInfo(&name.header) == ERROR_SUCCESS &&
              _wcsicmp(name.viewGdiDeviceName, device.c_str()) == 0) {
            out = {source.adapterId, source.id, target.adapterId, target.id, {}};
            if (is_virtual) {
              return true;
            }
            // A cloned source would affect more than one display. Do not use
            // its first target as authority for a persistent recovery record.
            for (UINT32 j = 0; j < n; ++j) {
              const auto &other = paths[j].sourceInfo;
              if (j != i && same_adapter(source.adapterId, other.adapterId) && source.id == other.id) {
                return true;
              }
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
      if (DisplayConfigGetDeviceInfo(&query.header) != ERROR_SUCCESS) {
        return false;
      }
      range = {query.minimum, query.current, query.maximum};
      return range.valid();
    }

    std::atomic_uint32_t next_output {1};
    // Legacy DISPLAYn-only records cannot prove which monitor was changed.
    constexpr wchar_t kScaleRecoveryKeyW[] = L"Software\\VVRemote\\DisplayScaleRecovery\\Monitors";

    void save_scale_recovery(const std::wstring &monitor_path, int original, int applied) noexcept {
      if (monitor_path.empty()) {
        return;
      }
      HKEY key = nullptr;
      if (RegCreateKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, nullptr, 0, KEY_WRITE, nullptr, &key, nullptr) == ERROR_SUCCESS) {
        const ScaleRecovery val {uint32_t(original), uint32_t(applied)};
        (void) RegSetValueExW(key, monitor_path.c_str(), 0, REG_BINARY, reinterpret_cast<const BYTE *>(&val), sizeof(val));
        RegCloseKey(key);
      }
    }

    void clear_scale_recovery(const std::wstring &monitor_path) noexcept {
      if (monitor_path.empty()) {
        return;
      }
      HKEY key = nullptr;
      if (RegOpenKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, KEY_SET_VALUE, &key) == ERROR_SUCCESS) {
        (void) RegDeleteValueW(key, monitor_path.c_str());
        RegCloseKey(key);
      }
    }

  }  // namespace

  struct HostDisplayScale::Impl {
    std::wstring device;
    bool is_virtual = false, initialized = false, changed = false;
    uint32_t generation = next_output.fetch_add(1, std::memory_order_relaxed);
    Output output {};
    int original = 0, last_applied = 0;

    bool read(DisplayScaleRange &range) {
      Output live {};
      if (!resolve(device, is_virtual, live) || (initialized && !same_output(live, output)) || !read_scale(live, range)) {
        return false;
      }
      if (!initialized) {
        output = live;
        original = range.percent();
        initialized = true;
      }
      return true;
    }

    bool set(int desired, DisplayScaleRange &range) {
      int relative = 0;
      if (!range.relative(desired, relative)) {
        return false;
      }
      if (desired == range.percent()) {
        return true;
      }
      if (desired != original) {
        save_scale_recovery(output.monitor_path, original, desired);
      }
      ScaleChange change {};
      change.header = {static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-4), sizeof(change), output.adapter, output.source};
      change.relative = relative;
      if (DisplayConfigSetDeviceInfo(&change.header) != ERROR_SUCCESS) {
        if (changed) {
          save_scale_recovery(output.monitor_path, original, last_applied);
        } else {
          clear_scale_recovery(output.monitor_path);
        }
        return false;
      }
      changed = true;
      last_applied = desired;
      for (int i = 0; i < 5; ++i) {
        if (i) {
          Sleep(25);
        }
        DisplayScaleRange now {};
        if (!read_scale(output, now)) {
          continue;
        }
        range = now;
        if (range.percent() == desired) {
          changed = desired != original;
          if (!changed) {
            clear_scale_recovery(output.monitor_path);
          }
          return true;
        }
      }
      return false;
    }

    void recover() {
      if (is_virtual || output.monitor_path.empty()) {
        return;
      }
      ScaleRecovery saved {};
      DWORD bytes = sizeof(saved);
      if (RegGetValueW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, output.monitor_path.c_str(), RRF_RT_REG_BINARY, nullptr, &saved, &bytes) != ERROR_SUCCESS || bytes != sizeof(saved)) {
        return;
      }
      DisplayScaleRange live {};
      const bool same_monitor = read(live);
      const auto action = saved.action(live, same_monitor);
      if (action == ScaleRecovery::Action::Discard) {
        clear_scale_recovery(output.monitor_path);
      }
      if (action != ScaleRecovery::Action::Restore) {
        return;
      }
      original = int(saved.original);
      last_applied = int(saved.applied);
      changed = true;
      (void) set(original, live);
    }
  };

  HostDisplayScale::HostDisplayScale(const std::wstring &device, bool is_virtual, bool recover):
      impl_(std::make_unique<Impl>()) {
    impl_->device = device;
    impl_->is_virtual = is_virtual;
    if (device.empty() && !is_virtual) {
      MONITORINFOEXW primary {};
      primary.cbSize = sizeof(primary);
      if (GetMonitorInfoW(MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY), &primary)) {
        impl_->device = primary.szDevice;
      }
    }
    DisplayScaleRange initial {};
    if (impl_->read(initial) && recover) {
      impl_->recover();
    }
  }

  HostDisplayScale::~HostDisplayScale() {
    if (!impl_->changed) {
      return;
    }
    try {
      for (int attempt = 0; attempt < 2; ++attempt) {
        if (attempt) {
          Sleep(30);
        }
        DisplayScaleRange live {};
        if (!impl_->read(live)) {
          continue;
        }
        if (live.percent() != impl_->last_applied) {
          clear_scale_recovery(impl_->output.monitor_path);
          return;
        }
        if (impl_->set(impl_->original, live)) {
          return;
        }
      }
    } catch (...) {
      // Leave the physical display record available for a later recovery.
    }
  }

  bool HostDisplayScale::request(int percent, uint32_t output, DisplayScaleSnapshot &state) noexcept {
    state = {};
    try {
      DisplayScaleRange live {};
      if (!impl_->read(live)) {
        return false;
      }
      bool accepted = percent == 0;
      if (percent != 0 && output == impl_->generation) {
        accepted = impl_->set(percent == -1 ? impl_->original : percent, live);
      }
      state = {uint32_t(live.percent()), uint32_t(impl_->original), uint32_t(live.limit()), uint32_t(impl_->is_virtual), impl_->generation};
      return accepted;
    } catch (...) {
      return false;
    }
  }
#else
  struct HostDisplayScale::Impl {
    explicit Impl(const unix_display::Output &output):
        control(output) {}

    inline static std::atomic<uint32_t> next {1};
    const uint32_t generation = next.fetch_add(1, std::memory_order_relaxed);
    unix_display::Override control;
  };

  HostDisplayScale::HostDisplayScale(const std::wstring &device, bool is_virtual, bool) {
    if (is_virtual) {
      return;
    }
    auto live = unix_display::read(std::string(device.begin(), device.end()));
    if (live.limit()) {
      impl_ = std::make_unique<Impl>(live);
    }
  }

  HostDisplayScale::~HostDisplayScale() = default;

  bool HostDisplayScale::request(int percent, uint32_t output, DisplayScaleSnapshot &state) noexcept {
    state = {};
    if (!impl_) {
      return false;
    }
    try {
      auto &control = impl_->control;
      const auto &original = control.original();
      auto live = unix_display::read(original.name);
      if (!control.owns(live) || !live.limit()) {
        return false;
      }
      bool accepted = percent == 0;
      if (percent && output == impl_->generation) {
        auto goal = percent == -1 ? std::optional(original.mode) : live.scaled(percent);
        accepted = goal && control.set(live, *goal);
      }
      if (!control.owns(live) || !live.limit()) {
        return false;
      }
      state = {live.mode.scale, original.mode.scale, live.limit(), 0, impl_->generation};
      return accepted;
    } catch (...) {
      return false;
    }
  }
#endif
}  // namespace vibe::host_daemon
