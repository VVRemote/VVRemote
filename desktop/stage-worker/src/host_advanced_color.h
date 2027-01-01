#pragma once

#if defined(_WIN32)
#include <windows.h>
#include <string>
#include <vector>

namespace vibe::host_daemon {
  struct WinAdvancedColorOverride {
    LUID adapter {};
    UINT32 target_id = 0;
    bool original_enabled = false;
    bool current_enabled = false;
    bool applied = false;

    static bool resolve_target(const std::wstring &device_name, LUID &out_adapter, UINT32 &out_id) {
      UINT32 path_count = 0, mode_count = 0;
      if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &path_count, &mode_count) != ERROR_SUCCESS ||
          path_count == 0) return false;
      std::vector<DISPLAYCONFIG_PATH_INFO> paths(path_count);
      std::vector<DISPLAYCONFIG_MODE_INFO> modes(mode_count);
      if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &path_count, paths.data(),
                             &mode_count, modes.data(), nullptr) != ERROR_SUCCESS) return false;
      paths.resize(path_count);
      for (const auto &route : paths) {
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

    ~WinAdvancedColorOverride() { restore(); }
  };
}  // namespace vibe::host_daemon
#endif
