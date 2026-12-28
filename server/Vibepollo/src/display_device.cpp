/**
 * @file src/display_device.cpp
 * @brief Definitions for display device handling.
 */
// header include
#include "display_device.h"
#include "display_device_policy.h"
#include "framegen_policy.h"

// lib includes
#include <boost/algorithm/string.hpp>
#include <display_device/json.h>

// local includes
#include "platform/common.h"
#include "rtsp.h"

// No direct helper calls here; this unit now focuses on parsing and small conveniences.
#ifdef _WIN32
  #include "platform/windows/misc.h"

  #include <display_device/windows/win_api_layer.h>
  #include <display_device/windows/win_api_recovery.h>
  #include <display_device/windows/win_display_device.h>
  #include "platform/windows/virtual_display.h"
#endif

namespace display_device {
  namespace {
    /**
     * @brief Parse device preparation option from the user configuration and the session information.
     * @param video_config User's video related configuration.
     * @returns Parsed device preparation value we need to use.
     *          Empty optional if no preparation nor configuration shall take place.
     *
     * @examples
     * const config::video_t &video_config { config::video };
     * const auto device_prep_option = parse_device_prep_option(video_config);
     * @examples_end
     */
    [[maybe_unused]] std::optional<SingleDisplayConfiguration::DevicePreparation> parse_device_prep_option(const config::video_t &video_config) {
      using enum config::video_t::dd_t::config_option_e;
      using enum SingleDisplayConfiguration::DevicePreparation;

      switch (video_config.dd.configuration_option) {
        case verify_only:
          return VerifyOnly;
        case ensure_active:
          return EnsureActive;
        case ensure_primary:
          return EnsurePrimary;
        case ensure_only_display:
          return EnsureOnlyDisplay;
        case disabled:
          break;
      }

      return std::nullopt;
    }
  }  // namespace

  std::optional<std::string> active_display_name_for_device_id(const std::string &device_id) {
#ifdef _WIN32
    if (!device_id.empty()) {
      try {
        auto api = std::make_shared<display_device::WinApiLayer>();
        display_device::WinDisplayDevice dd(api);
        const auto display_name = dd.getDisplayName(device_id);
        if (!display_name.empty()) {
          return display_name;
        }
      } catch (...) {
        // A missing or unqueryable exact device cannot establish capture readiness.
      }
    }
#else
    (void) device_id;
#endif
    return std::nullopt;
  }

  std::string map_output_name(const std::string &output_name) {
#ifdef _WIN32
    try {
      if (output_name.empty()) {
        return output_name;
      }

      // If caller already provided a Windows logical display name, return it.
      // These are of the form "\\.\\DISPLAY#".
      const auto is_win_display_name = [&]() -> bool {
        // Minimal check: begins with \\.\DISPLAY (case-insensitive)
        static const std::string prefix = "\\\\.\\DISPLAY";
        if (output_name.size() < prefix.size()) {
          return false;
        }
        for (size_t i = 0; i < prefix.size(); ++i) {
          if (std::tolower((unsigned char) output_name[i]) != std::tolower((unsigned char) prefix[i])) {
            return false;
          }
        }
        return true;
      }();
      if (is_win_display_name) {
        return output_name;
      }

      // Otherwise try to map any provided identifier (device_id, friendly name, or display name)
      // to the Windows logical display name using libdisplaydevice enumeration.
      auto api = std::make_shared<display_device::WinApiLayer>();
      display_device::WinDisplayDevice dd(api);
      const auto devices = dd.enumAvailableDevices(DeviceEnumerationDetail::Minimal);

      auto equals_ci = [](const std::string &a, const std::string &b) {
        if (a.size() != b.size()) {
          return false;
        }
        for (size_t i = 0; i < a.size(); ++i) {
          if (std::tolower((unsigned char) a[i]) != std::tolower((unsigned char) b[i])) {
            return false;
          }
        }
        return true;
      };

      for (const auto &d : devices) {
        // Match against device_id (preferred), display_name, or friendly_name
        if ((!d.m_device_id.empty() && equals_ci(d.m_device_id, output_name)) ||
            (!d.m_display_name.empty() && equals_ci(d.m_display_name, output_name)) ||
            (!d.m_friendly_name.empty() && equals_ci(d.m_friendly_name, output_name))) {
          if (!d.m_display_name.empty()) {
            return d.m_display_name;  // Return logical name consumable by DXGI
          }
          break;
        }
      }

      // Fallback to original if not found
      return output_name;
    } catch (...) {
      // If enumeration fails for any reason, fall back to the provided value.
      return output_name;
    }
#else
    // Non-Windows: no mapping needed
    return output_name;
#endif
  }

  output_state_e get_output_state(const std::string &output_name) {
#ifdef _WIN32
    try {
      // libdisplaydevice returns an empty list when QueryDisplayConfig fails.
      // Observe that query in the same enumeration so a transient failure is
      // not mistaken for a missing selection and replaced with a new VDD.
      struct EnumerationApi: WinApiLayer {
        mutable bool query_available = false;

        std::optional<PathAndModeData> queryDisplayConfig(QueryType type) const override {
          auto result = WinApiLayer::queryDisplayConfig(type);
          query_available = result.has_value();
          return result;
        }
      };
      DisplayRecoveryBehaviorGuard guard(DisplayRecoveryBehavior::Skip);
      auto api = std::make_shared<EnumerationApi>();
      WinDisplayDevice dd(api);
      const auto devices = dd.enumAvailableDevices(DeviceEnumerationDetail::Minimal);
      if (!api->query_available) {
        return output_state_e::unknown;
      }

      const auto active_state = [](const EnumeratedDevice &device) {
        return platf::configured_capture_adapter_has_output({device.m_display_name}) ?
                 output_state_e::active : output_state_e::adapter_mismatch;
      };
      for (const auto &device : devices) {
        if (output_name.empty()) {
          if (!device.m_display_name.empty() && device.m_info && device.m_info->m_primary) {
            return active_state(device);
          }
        } else if ((!device.m_device_id.empty() && boost::iequals(device.m_device_id, output_name)) ||
                   (!device.m_display_name.empty() && boost::iequals(device.m_display_name, output_name)) ||
                   (!device.m_friendly_name.empty() && boost::iequals(device.m_friendly_name, output_name))) {
          return device.m_display_name.empty() ? output_state_e::inactive : active_state(device);
        }
      }
      return output_state_e::missing;
    } catch (...) {
      return output_state_e::unknown;
    }
#else
    (void) output_name;
    return output_state_e::unknown;
#endif
  }

  bool output_exists(const std::string &output_name) {
#ifdef _WIN32
    if (output_name.empty()) {
      return true;
    }

    try {
      auto api = std::make_shared<display_device::WinApiLayer>();
      display_device::WinDisplayDevice dd(api);
      const auto devices = dd.enumAvailableDevices(DeviceEnumerationDetail::Minimal);

      auto equals_ci = [](const std::string &a, const std::string &b) {
        if (a.size() != b.size()) {
          return false;
        }
        for (size_t i = 0; i < a.size(); ++i) {
          if (std::tolower((unsigned char) a[i]) != std::tolower((unsigned char) b[i])) {
            return false;
          }
        }
        return true;
      };

      for (const auto &d : devices) {
        if ((!d.m_device_id.empty() && equals_ci(d.m_device_id, output_name)) ||
            (!d.m_display_name.empty() && equals_ci(d.m_display_name, output_name)) ||
            (!d.m_friendly_name.empty() && equals_ci(d.m_friendly_name, output_name))) {
          return true;
        }
      }

      return false;
    } catch (...) {
      // Avoid false negatives if enumeration fails; assume the display may exist.
      return true;
    }
#else
    (void) output_name;
    return true;
#endif
  }

  bool output_is_active(const std::string &output_name) {
#ifdef _WIN32
    if (output_name.empty()) {
      return true;
    }

    try {
      auto api = std::make_shared<display_device::WinApiLayer>();
      display_device::WinDisplayDevice dd(api);
      const auto devices = dd.enumAvailableDevices(DeviceEnumerationDetail::Minimal);

      auto equals_ci = [](const std::string &a, const std::string &b) {
        if (a.size() != b.size()) {
          return false;
        }
        for (size_t i = 0; i < a.size(); ++i) {
          if (std::tolower((unsigned char) a[i]) != std::tolower((unsigned char) b[i])) {
            return false;
          }
        }
        return true;
      };

      for (const auto &d : devices) {
        if ((!d.m_device_id.empty() && equals_ci(d.m_device_id, output_name)) ||
            (!d.m_display_name.empty() && equals_ci(d.m_display_name, output_name)) ||
            (!d.m_friendly_name.empty() && equals_ci(d.m_friendly_name, output_name))) {
          return !d.m_display_name.empty();
        }
      }

      return false;
    } catch (...) {
      // Avoid false negatives if enumeration fails; assume the display may be active.
      return true;
    }
#else
    (void) output_name;
    return true;
#endif
  }

  namespace {
    policy::video_config_t to_policy_config(const config::video_t &video_config) {
      policy::video_config_t result {};
      result.output_name = config::get_active_output_name();
      result.rtx_hdr_enabled = rtsp_stream::rtx_hdr_enabled(video_config);
      result.dd.wa.dummy_plug_hdr10 = video_config.dd.wa.dummy_plug_hdr10;
      result.dd.configuration_option = static_cast<policy::video_config_t::dd_t::config_option_e>(video_config.dd.configuration_option);
      result.dd.resolution_option = static_cast<policy::video_config_t::dd_t::resolution_option_e>(video_config.dd.resolution_option);
      result.dd.manual_resolution = video_config.dd.manual_resolution;
      result.dd.refresh_rate_option = static_cast<policy::video_config_t::dd_t::refresh_rate_option_e>(video_config.dd.refresh_rate_option);
      result.dd.manual_refresh_rate = video_config.dd.manual_refresh_rate;
      result.dd.hdr_option = static_cast<policy::video_config_t::dd_t::hdr_option_e>(video_config.dd.hdr_option);
      const auto copy_entries = [](const auto &source, auto &destination) {
        for (const auto &entry : source) destination.push_back({entry.requested_resolution, entry.requested_fps, entry.final_resolution, entry.final_refresh_rate});
      };
      copy_entries(video_config.dd.mode_remapping.mixed, result.dd.mode_remapping.mixed);
      copy_entries(video_config.dd.mode_remapping.resolution_only, result.dd.mode_remapping.resolution_only);
      copy_entries(video_config.dd.mode_remapping.refresh_rate_only, result.dd.mode_remapping.refresh_rate_only);
      return result;
    }

    policy::session_t to_policy_session(const rtsp_stream::launch_session_t &session) {
      policy::session_t result {
        .width = session.width, .height = session.height, .fps = session.fps,
        .stream_fps_millihz = framegen::normalize_refresh_millihz(session.fps),
        .enable_hdr = session.enable_hdr, .prefer_sdr_10bit = session.prefer_sdr_10bit, .force_sdr = session.force_sdr,
        .client_display_mode_override = session.client_display_mode_override,
        // Keep the explicit client mode separate from automatic refresh
        // promotion so it can retain priority over frame-generation policy.
        .client_display_refresh_millihz = session.client_display_refresh_millihz,
        .framegen_refresh_rate = session.framegen_refresh_rate,
        .framegen_refresh_millihz = session.framegen_refresh_millihz,
      };
      if (session.resolution_override) result.resolution_override = {{session.resolution_override->width, session.resolution_override->height}};
      return result;
    }
  }  // namespace

  bool refresh_rate_override_active(const config::video_t &video_config, const rtsp_stream::launch_session_t &session) {
    return policy::refresh_rate_override_active(to_policy_config(video_config), to_policy_session(session));
  }

  std::variant<failed_to_parse_tag_t, configuration_disabled_tag_t, SingleDisplayConfiguration> parse_configuration(const config::video_t &video_config, const rtsp_stream::launch_session_t &session) {
    const auto parsed = policy::parse_configuration(to_policy_config(video_config), to_policy_session(session));
    if (std::holds_alternative<policy::failed_to_parse_tag_t>(parsed)) return failed_to_parse_tag_t {};
    if (std::holds_alternative<policy::configuration_disabled_tag_t>(parsed)) return configuration_disabled_tag_t {};
    const auto &policy_result = std::get<policy::configuration_t>(parsed);
    SingleDisplayConfiguration result {};
    result.m_device_id = policy_result.m_device_id;
    result.m_device_prep = static_cast<SingleDisplayConfiguration::DevicePreparation>(policy_result.m_device_prep);
    if (policy_result.m_resolution) result.m_resolution = Resolution {policy_result.m_resolution->m_width, policy_result.m_resolution->m_height};
    if (policy_result.m_refresh_rate) result.m_refresh_rate = Rational {policy_result.m_refresh_rate->m_numerator, policy_result.m_refresh_rate->m_denominator};
    if (policy_result.m_hdr_state) result.m_hdr_state = static_cast<HdrState>(*policy_result.m_hdr_state);
    return result;
  }
}  // namespace display_device
