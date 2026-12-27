#include "host_display_scale.h"

#if defined(_WIN32)
  #include <windows.h>
  #include <atomic>
  #include <utility>
  #include <vector>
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
    };
    bool same_adapter(LUID a, LUID b) noexcept {
      return a.HighPart == b.HighPart && a.LowPart == b.LowPart;
    }
    bool same_output(const Output &a, const Output &b) noexcept {
      return a.source == b.source && a.target == b.target &&
             same_adapter(a.adapter, b.adapter) && same_adapter(a.target_adapter, b.target_adapter);
    }

    // Match the GDI output used by the capturer. Never silently choose the
    // primary monitor when a virtual output was removed or has not arrived.
    bool resolve(const std::wstring &device, Output &out) {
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
            out = {source.adapterId, source.id, target.adapterId, target.id};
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
    constexpr wchar_t kScaleRecoveryKeyW[] = L"Software\\VVRemote\\DisplayScaleRecovery";

    void save_scale_recovery(const std::wstring &device, int original_percent) noexcept {
      if (device.empty() || original_percent <= 0) return;
      HKEY key = nullptr;
      if (RegCreateKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, nullptr, 0, KEY_WRITE, nullptr, &key, nullptr) == ERROR_SUCCESS) {
        const DWORD val = static_cast<DWORD>(original_percent);
        (void) RegSetValueExW(key, device.c_str(), 0, REG_DWORD, reinterpret_cast<const BYTE *>(&val), sizeof(val));
        RegCloseKey(key);
      }
    }

    void clear_scale_recovery(const std::wstring &device) noexcept {
      if (device.empty()) return;
      HKEY key = nullptr;
      if (RegOpenKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, KEY_SET_VALUE, &key) == ERROR_SUCCESS) {
        (void) RegDeleteValueW(key, device.c_str());
        RegCloseKey(key);
      }
    }

    void restore_pending_scale_recovery() noexcept {
      HKEY key = nullptr;
      if (RegOpenKeyExW(HKEY_CURRENT_USER, kScaleRecoveryKeyW, 0, KEY_READ | KEY_SET_VALUE, &key) != ERROR_SUCCESS)
        return;
      std::vector<std::pair<std::wstring, int>> pending;
      for (DWORD idx = 0;; ++idx) {
        wchar_t name[128] {};
        DWORD name_cch = static_cast<DWORD>(std::size(name));
        DWORD type = 0, val = 0, val_cb = sizeof(val);
        const LONG rc = RegEnumValueW(key, idx, name, &name_cch, nullptr, &type, reinterpret_cast<BYTE *>(&val), &val_cb);
        if (rc != ERROR_SUCCESS) break;
        if (type == REG_DWORD && val >= 100 && val <= 500) pending.emplace_back(name, static_cast<int>(val));
      }
      for (const auto &[dev, orig_pct] : pending) {
        Output out {};
        DisplayScaleRange cur {};
        int rel = 0;
        if (resolve(dev, out) && read_scale(out, cur)) {
          if (cur.percent() == orig_pct) {
            (void) RegDeleteValueW(key, dev.c_str());
          } else if (cur.relative(orig_pct, rel)) {
            ScaleChange chg {};
            chg.header = {static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-4), sizeof(chg), out.adapter, out.source};
            chg.relative = rel;
            if (DisplayConfigSetDeviceInfo(&chg.header) == ERROR_SUCCESS)
              (void) RegDeleteValueW(key, dev.c_str());
          }
        }
      }
      RegCloseKey(key);
    }
  }

  struct HostDisplayScale::Impl {
    std::wstring device;
    bool is_virtual = false, initialized = false, changed = false;
    uint32_t generation = next_output.fetch_add(1, std::memory_order_relaxed);
    Output output {};
    int original = 0;

    bool read(DisplayScaleRange &range) {
      Output live {};
      if (!resolve(device, live) || (initialized && !same_output(live, output)) || !read_scale(live, range))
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
      if (!is_virtual && desired != original) save_scale_recovery(device, original);
      ScaleChange change {};
      change.header = {static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-4), sizeof(change), output.adapter, output.source};
      change.relative = relative;
      if (DisplayConfigSetDeviceInfo(&change.header) != ERROR_SUCCESS) {
        if (!changed && !is_virtual) clear_scale_recovery(device);
        return false;
      }
      changed = true;
      for (int i = 0; i < 5; ++i) {
        if (i) Sleep(25);
        DisplayScaleRange now {};
        if (!read_scale(output, now)) continue;
        range = now;
        if (range.percent() == desired) {
          changed = desired != original;
          if (!changed && !is_virtual) clear_scale_recovery(device);
          return true;
        }
      }
      return false;
    }
  };

  HostDisplayScale::HostDisplayScale(const std::wstring &device, bool is_virtual)
      : impl_(std::make_unique<Impl>()) {
    restore_pending_scale_recovery();
    impl_->device = device;
    impl_->is_virtual = is_virtual;
    if (device.empty() && !is_virtual) {
      MONITORINFOEXW primary {};
      primary.cbSize = sizeof(primary);
      if (GetMonitorInfoW(MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY), &primary))
        impl_->device = primary.szDevice;
    }
    DisplayScaleRange initial {};
    impl_->read(initial);
  }

  HostDisplayScale::~HostDisplayScale() {
    if (!impl_->changed) return;
    DisplayScaleSnapshot ignored {};
    if (!request(-1, impl_->generation, ignored)) {
      Sleep(30);
      request(-1, impl_->generation, ignored);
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
  struct HostDisplayScale::Impl {};
  HostDisplayScale::HostDisplayScale(const std::wstring &, bool) {}
  HostDisplayScale::~HostDisplayScale() = default;
  bool HostDisplayScale::request(int, uint32_t, DisplayScaleSnapshot &state) noexcept {
    state = {};
    return false;
  }
#endif
}
