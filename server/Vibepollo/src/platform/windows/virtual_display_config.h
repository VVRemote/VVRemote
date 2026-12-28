#pragma once

#include "src/logging.h"
#include "src/platform/windows/display_helper_coordinator.h"
#include "src/platform/windows/misc.h"
#include "virtual_display_match.h"

#include <optional>
#include <string>
#include <vector>

namespace vdisplay_win32 {
  inline bool luid_equals(const LUID &lhs, const LUID &rhs) {
    return lhs.LowPart == rhs.LowPart && lhs.HighPart == rhs.HighPart;
  }

  struct DisplayConfigIdentity {
    std::optional<std::wstring> source_gdi_device_name;
    std::optional<std::wstring> monitor_device_path;
    std::optional<std::wstring> monitor_friendly_device_name;
  };

  struct DisplayConfigTarget {
    LUID AdapterLuid;
    UINT TargetId;
  };

  inline std::optional<DisplayConfigIdentity> query_display_config_identity_inner(const DisplayConfigTarget &output) {
    const UINT flags = QDC_VIRTUAL_MODE_AWARE | QDC_DATABASE_CURRENT;
    UINT path_count = 0;
    UINT mode_count = 0;
    if (GetDisplayConfigBufferSizes(flags, &path_count, &mode_count) != ERROR_SUCCESS) {
      return std::nullopt;
    }

    std::vector<DISPLAYCONFIG_PATH_INFO> paths(path_count);
    std::vector<DISPLAYCONFIG_MODE_INFO> modes(mode_count);
    if (QueryDisplayConfig(flags, &path_count, path_count ? paths.data() : nullptr, &mode_count, mode_count ? modes.data() : nullptr, nullptr) != ERROR_SUCCESS) {
      return std::nullopt;
    }

    for (UINT i = 0; i < path_count; ++i) {
      const auto &path = paths[i];
      if (!luid_equals(path.targetInfo.adapterId, output.AdapterLuid) || path.targetInfo.id != output.TargetId) {
        continue;
      }

      DisplayConfigIdentity identity;

      DISPLAYCONFIG_SOURCE_DEVICE_NAME source_name {};
      source_name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
      source_name.header.size = sizeof(source_name);
      source_name.header.adapterId = path.sourceInfo.adapterId;
      source_name.header.id = path.sourceInfo.id;
      if (DisplayConfigGetDeviceInfo(&source_name.header) == ERROR_SUCCESS && source_name.viewGdiDeviceName[0] != L'\0') {
        identity.source_gdi_device_name = std::wstring(source_name.viewGdiDeviceName);
      }

      DISPLAYCONFIG_TARGET_DEVICE_NAME target_name {};
      target_name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
      target_name.header.size = sizeof(target_name);
      target_name.header.adapterId = path.targetInfo.adapterId;
      target_name.header.id = path.targetInfo.id;
      if (DisplayConfigGetDeviceInfo(&target_name.header) == ERROR_SUCCESS) {
        if (target_name.monitorFriendlyDeviceName[0] != L'\0') {
          identity.monitor_friendly_device_name = std::wstring(target_name.monitorFriendlyDeviceName);
        }
        if (target_name.monitorDevicePath[0] != L'\0') {
          identity.monitor_device_path = std::wstring(target_name.monitorDevicePath);
        }
      }

      return identity;
    }

    return std::nullopt;
  }

  inline std::optional<DisplayConfigIdentity> query_display_config_identity(const DisplayConfigTarget &output) {
    // Try without impersonation first (works if already in user context)
    if (auto result = query_display_config_identity_inner(output)) {
      return result;
    }

    // QueryDisplayConfig requires user session context when running as SYSTEM
    HANDLE user_token = platf::retrieve_users_token(false);
    if (!user_token) {
      BOOST_LOG(debug) << "query_display_config_identity: unable to retrieve user token";
      return std::nullopt;
    }

    std::optional<DisplayConfigIdentity> result;
    const auto impersonation_ec = platf::impersonate_current_user(user_token, [&]() {
      result = query_display_config_identity_inner(output);
    });

    CloseHandle(user_token);

    if (impersonation_ec) {
      BOOST_LOG(debug) << "query_display_config_identity: impersonation failed";
    }

    return result;
  }

  inline std::optional<std::wstring> primary_gdi_display_name() {
    POINT pt {0, 0};
    HMONITOR mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
    if (!mon) {
      return std::nullopt;
    }
    MONITORINFOEXW info {};
    info.cbSize = sizeof(info);
    if (!GetMonitorInfoW(mon, &info)) {
      return std::nullopt;
    }
    if (info.szDevice[0] == L'\0') {
      return std::nullopt;
    }
    return std::wstring(info.szDevice);
  }

  // Only the legacy backend may pass a device ID as an alias for a friendly or GDI name.
  inline std::optional<std::wstring> resolve_monitor_path_by_names(
    const std::optional<std::wstring> &display_name,
    const std::optional<std::string> &device_alias,
    const std::optional<std::string> &client_name = std::nullopt
  ) {
    std::optional<std::string> normalized_target;
    if (display_name && !display_name->empty()) {
      normalized_target = normalize_display_name(platf::to_utf8(*display_name));
    }
    std::optional<std::string> normalized_device_alias;
    if (device_alias && !device_alias->empty()) {
      normalized_device_alias = normalize_display_name(*device_alias);
    }
    std::optional<std::string> normalized_client_name;
    if (client_name && !client_name->empty()) {
      normalized_client_name = normalize_display_name(*client_name);
    }
    const bool has_any_criteria = normalized_target || normalized_device_alias || normalized_client_name;

    // Use QDC_ALL_PATHS to include virtual displays that may not be "active" yet
    UINT path_count = 0;
    UINT mode_count = 0;
    UINT flags = QDC_ALL_PATHS;

    LONG buffer_result = GetDisplayConfigBufferSizes(flags, &path_count, &mode_count);
    if (buffer_result != ERROR_SUCCESS) {
      // Fallback to QDC_ONLY_ACTIVE_PATHS
      flags = QDC_ONLY_ACTIVE_PATHS;
      buffer_result = GetDisplayConfigBufferSizes(flags, &path_count, &mode_count);
    }
    if (buffer_result != ERROR_SUCCESS) {
      return std::nullopt;
    }

    std::vector<DISPLAYCONFIG_PATH_INFO> paths(path_count);
    std::vector<DISPLAYCONFIG_MODE_INFO> modes(mode_count);
    LONG qdc_result = QueryDisplayConfig(flags, &path_count, path_count ? paths.data() : nullptr, &mode_count, mode_count ? modes.data() : nullptr, nullptr);
    if (qdc_result != ERROR_SUCCESS) {
      return std::nullopt;
    }

    // If no identifiers are provided (e.g., physical output_name unset), default to the primary display.
    if (!has_any_criteria) {
      const auto read_monitor_path = [&](const DISPLAYCONFIG_PATH_INFO &path) -> std::optional<std::wstring> {
        DISPLAYCONFIG_TARGET_DEVICE_NAME target_name {};
        target_name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        target_name.header.size = sizeof(target_name);
        target_name.header.adapterId = path.targetInfo.adapterId;
        target_name.header.id = path.targetInfo.id;
        if (DisplayConfigGetDeviceInfo(&target_name.header) != ERROR_SUCCESS) {
          return std::nullopt;
        }
        if (target_name.monitorDevicePath[0] == L'\0') {
          return std::nullopt;
        }
        return std::wstring(target_name.monitorDevicePath);
      };

      const auto is_primary_path = [&](const DISPLAYCONFIG_PATH_INFO &path) -> bool {
        if ((path.flags & DISPLAYCONFIG_PATH_ACTIVE) == 0) {
          return false;
        }
        const auto source_idx = path.sourceInfo.modeInfoIdx;
        if (source_idx == DISPLAYCONFIG_PATH_MODE_IDX_INVALID || source_idx >= mode_count) {
          return false;
        }
        const auto &mode = modes[source_idx];
        if (mode.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE) {
          return false;
        }
        return mode.sourceMode.position.x == 0 && mode.sourceMode.position.y == 0;
      };

      for (UINT i = 0; i < path_count; ++i) {
        const auto &path = paths[i];
        if (!is_primary_path(path)) {
          continue;
        }
        if (auto found = read_monitor_path(path)) {
          return found;
        }
      }

      for (UINT i = 0; i < path_count; ++i) {
        const auto &path = paths[i];
        if ((path.flags & DISPLAYCONFIG_PATH_ACTIVE) == 0) {
          continue;
        }
        if (auto found = read_monitor_path(path)) {
          return found;
        }
      }

      for (UINT i = 0; i < path_count; ++i) {
        if (auto found = read_monitor_path(paths[i])) {
          return found;
        }
      }

      return std::nullopt;
    }

    for (UINT i = 0; i < path_count; ++i) {
      const auto &path = paths[i];

      DISPLAYCONFIG_TARGET_DEVICE_NAME target_name {};
      target_name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
      target_name.header.size = sizeof(target_name);
      target_name.header.adapterId = path.targetInfo.adapterId;
      target_name.header.id = path.targetInfo.id;
      if (DisplayConfigGetDeviceInfo(&target_name.header) != ERROR_SUCCESS) {
        continue;
      }

      if (target_name.monitorDevicePath[0] == L'\0') {
        continue;
      }

      std::optional<std::string> target_friendly;
      if (target_name.monitorFriendlyDeviceName[0] != L'\0') {
        target_friendly = normalize_display_name(platf::to_utf8(std::wstring(target_name.monitorFriendlyDeviceName)));
      }

      // Match by client name against monitor friendly name (virtual display uses client name as friendly name)
      if (target_friendly && normalized_client_name && *target_friendly == *normalized_client_name) {
        return std::wstring(target_name.monitorDevicePath);
      }

      const bool target_match =
        (target_friendly && normalized_target && *target_friendly == *normalized_target) ||
        (target_friendly && normalized_device_alias && *target_friendly == *normalized_device_alias);
      if (target_match) {
        return std::wstring(target_name.monitorDevicePath);
      }

      DISPLAYCONFIG_SOURCE_DEVICE_NAME source_name {};
      source_name.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
      source_name.header.size = sizeof(source_name);
      source_name.header.adapterId = path.sourceInfo.adapterId;
      source_name.header.id = path.sourceInfo.id;
      if (DisplayConfigGetDeviceInfo(&source_name.header) != ERROR_SUCCESS) {
        continue;
      }

      std::optional<std::string> source_view;
      if (source_name.viewGdiDeviceName[0] != L'\0') {
        source_view = normalize_display_name(platf::to_utf8(std::wstring(source_name.viewGdiDeviceName)));
      }
      const bool source_match =
        (source_view && normalized_target && *source_view == *normalized_target) ||
        (source_view && normalized_device_alias && *source_view == *normalized_device_alias);
      if (source_match) {
        return std::wstring(target_name.monitorDevicePath);
      }
    }

    return std::nullopt;
  }

  // Match within the selected driver only. Stable IDs are resolved by that driver first.
  using DevicePredicate = bool (*)(const display_device::EnumeratedDevice &);
  using SelectionPredicate = bool (*)(const std::string &);

  inline std::optional<std::wstring> resolve_display_name(DevicePredicate is_virtual_display_device) {
    auto devices = platf::display_helper::Coordinator::instance().enumerate_devices(display_device::DeviceEnumerationDetail::Minimal);
    if (!devices) {
      return std::nullopt;
    }
    for (const auto &device : *devices) {
      if (!is_virtual_display_device(device)) {
        continue;
      }
      if (!device.m_display_name.empty()) {
        return platf::from_utf8(device.m_display_name);
      }
      if (!device.m_device_id.empty()) {
        return platf::from_utf8(device.m_device_id);
      }
    }
    return std::nullopt;
  }

  inline std::optional<std::string> resolve_any_device_id(DevicePredicate is_virtual_display_device) {
    auto devices = platf::display_helper::Coordinator::instance().enumerate_devices(display_device::DeviceEnumerationDetail::Minimal);
    std::optional<std::string> active_match;
    std::optional<std::string> any_match;

    if (devices) {
      for (const auto &device : *devices) {
        if (!is_virtual_display_device(device) || device.m_device_id.empty()) {
          continue;
        }

        if (!any_match) {
          any_match = device.m_device_id;
        }
        if (device.m_info && !device.m_display_name.empty()) {
          active_match = device.m_device_id;
          break;
        }
      }
    }

    if (active_match) {
      return active_match;
    }
    if (any_match) {
      return any_match;
    }
    return std::nullopt;
  }

  inline std::optional<std::string> resolve_device_id(const std::wstring &display_name, DevicePredicate is_virtual_display_device) {
    if (display_name.empty()) {
      return resolve_any_device_id(is_virtual_display_device);
    }

    auto devices = platf::display_helper::Coordinator::instance().enumerate_devices(display_device::DeviceEnumerationDetail::Minimal);
    if (!devices) {
      return std::nullopt;
    }

    const auto utf8_name = platf::to_utf8(display_name);
    const auto target = normalize_display_name(utf8_name);
    if (target.empty()) {
      return std::nullopt;
    }

    for (const auto &device : *devices) {
      if (!is_virtual_display_device(device) || device.m_device_id.empty()) {
        continue;
      }

      const auto device_id = normalize_display_name(device.m_device_id);
      const auto display_name = normalize_display_name(device.m_display_name);
      const auto friendly_name = normalize_display_name(device.m_friendly_name);
      if (device_id == target ||
          (!display_name.empty() && display_name == target) ||
          (!friendly_name.empty() && friendly_name == target)) {
        return device.m_device_id;
      }
    }

    return std::nullopt;
  }

  inline std::optional<std::string> resolve_client_device_id(const std::string &client_name, DevicePredicate is_virtual_display_device) {
    if (client_name.empty()) {
      return std::nullopt;
    }

    auto devices = platf::display_helper::Coordinator::instance().enumerate_devices(display_device::DeviceEnumerationDetail::Minimal);
    if (!devices) {
      return std::nullopt;
    }

    std::optional<std::string> active_match;
    std::optional<std::string> any_match;
    for (const auto &device : *devices) {
      if (!is_virtual_display_device(device) || device.m_device_id.empty()) {
        continue;
      }
      if (device.m_friendly_name.empty() || !equals_ci(device.m_friendly_name, client_name)) {
        continue;
      }

      if (!any_match) {
        any_match = device.m_device_id;
      }
      if (device.m_info && !device.m_display_name.empty()) {
        active_match = device.m_device_id;
        break;
      }
    }

    if (active_match) {
      return active_match;
    }
    if (any_match) {
      return any_match;
    }
    return std::nullopt;
  }

  inline std::optional<std::string> resolve_active_device_id(
    const std::string &preferred_output_identifier,
    const std::string &client_name,
    bool allow_any_fallback,
    DevicePredicate is_virtual_display_device,
    SelectionPredicate is_virtual_display_selection
  ) {
    BOOST_LOG(debug) << "Resolving active virtual display device_id from preferred_output='"
                     << preferred_output_identifier << "' client_name='" << client_name << "'.";
    auto devices = platf::display_helper::Coordinator::instance().enumerate_devices(display_device::DeviceEnumerationDetail::Minimal);
    if (!devices) {
      BOOST_LOG(debug) << "Resolving active virtual display device_id failed: device enumeration unavailable.";
      return std::nullopt;
    }

    std::optional<std::string> normalized_output;
    if (!preferred_output_identifier.empty() &&
        !is_virtual_display_selection(preferred_output_identifier)) {
      const auto normalized = normalize_display_name(preferred_output_identifier);
      if (!normalized.empty()) {
        normalized_output = normalized;
      }
    }

    std::optional<std::string> normalized_client_name;
    if (!client_name.empty()) {
      const auto normalized = normalize_display_name(client_name);
      if (!normalized.empty()) {
        normalized_client_name = normalized;
      }
    }

    std::optional<std::string> output_match;
    std::optional<std::string> client_match;
    std::optional<std::string> active_any_match;
    std::optional<std::string> any_match;

    for (const auto &device : *devices) {
      if (!is_virtual_display_device(device) || device.m_device_id.empty()) {
        continue;
      }

      if (!any_match) {
        any_match = device.m_device_id;
      }
      if (!active_any_match && device.m_info && !device.m_display_name.empty()) {
        active_any_match = device.m_device_id;
      }

      const auto candidate_display_name =
        !device.m_display_name.empty() ? std::make_optional(normalize_display_name(device.m_display_name)) : std::nullopt;
      const auto candidate_friendly_name =
        !device.m_friendly_name.empty() ? std::make_optional(normalize_display_name(device.m_friendly_name)) : std::nullopt;

      bool matches_output = false;
      if (normalized_output) {
        matches_output =
          equals_ci(device.m_device_id, preferred_output_identifier) ||
          (candidate_display_name && *candidate_display_name == *normalized_output) ||
          (candidate_friendly_name && *candidate_friendly_name == *normalized_output);
      }

      if (matches_output) {
        if (device.m_info && !device.m_display_name.empty()) {
          BOOST_LOG(debug) << "Resolved active virtual display by preferred output: device_id='" << device.m_device_id << "'.";
          return device.m_device_id;
        }
        if (!output_match) {
          output_match = device.m_device_id;
        }
      }

      bool matches_client_name = false;
      if (normalized_client_name) {
        matches_client_name = candidate_friendly_name && *candidate_friendly_name == *normalized_client_name;
      }

      if (matches_client_name) {
        if (device.m_info && !device.m_display_name.empty()) {
          BOOST_LOG(debug) << "Resolved active virtual display by client name: device_id='" << device.m_device_id << "'.";
          return device.m_device_id;
        }
        if (!client_match) {
          client_match = device.m_device_id;
        }
      }
    }

    if (output_match) {
      BOOST_LOG(debug) << "Resolved inactive virtual display fallback by preferred output: device_id='" << *output_match << "'.";
      return output_match;
    }
    if (client_match) {
      BOOST_LOG(debug) << "Resolved inactive virtual display fallback by client name: device_id='" << *client_match << "'.";
      return client_match;
    }
    if (!allow_any_fallback) {
      BOOST_LOG(debug) << "No exact virtual display match found and generic fallback is disabled.";
      return std::nullopt;
    }
    if (active_any_match) {
      BOOST_LOG(debug) << "Resolved active virtual display fallback: device_id='" << *active_any_match << "'.";
      return active_any_match;
    }
    if (any_match) {
      BOOST_LOG(debug) << "Resolved inactive virtual display fallback: device_id='" << *any_match << "'.";
      return any_match;
    }
    BOOST_LOG(debug) << "No virtual display device_id could be resolved for preferred_output='"
                     << preferred_output_identifier << "' client_name='" << client_name << "'.";
    return std::nullopt;
  }
}  // namespace vdisplay_win32
