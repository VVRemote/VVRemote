#pragma once

#include "host_experiments.h"
#include "host_video_encoder.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <nlohmann/json.hpp>
#include <string>
#include <string_view>
#include <vector>

namespace vibe::host_daemon {

  inline constexpr uint32_t kMaxHostBitrateKbps = 250000U;

  // Matches vibepolloSettingsCatalog.ts and host_experiments.h:
  // "0" = Automatic, "1" = Disabled, "2" = SDR, "3" = HDR.
  inline bool hevc_mode_allows_hevc(std::string_view mode) noexcept {
    return mode != "1";
  }

  inline bool av1_mode_allows_av1(std::string_view mode) noexcept {
    return mode != "1";
  }

  inline EncoderPreference extract_encoder_preference(const nlohmann::json &config) {
    EncoderPreference pref {};
    pref.vendor = HostVideoEncoder::normalize_encoder_vendor(config.value("encoder", std::string("auto")));
    pref.nvenc_preset = HostVideoEncoder::normalize_nvenc_preset(config.value("nvenc_preset", std::string("1")));
    pref.qsv_preset = HostVideoEncoder::normalize_qsv_preset(config.value("qsv_preset", std::string("veryfast")));
    pref.amd_quality = HostVideoEncoder::normalize_amd_quality(config.value("amd_quality", std::string("speed")));
    return pref;
  }

  inline bool compute_prefer_hevc(
    const nlohmann::json &config,
    const ProbedEncoderCapabilities &probed
  ) {
    const std::string mode = config.value("hevc_mode", std::string("0"));
    if (!hevc_mode_allows_hevc(mode) || !probed.has_hevc) return false;
    const std::string vendor = HostVideoEncoder::normalize_encoder_vendor(config.value("encoder", std::string("auto")));
    if (vendor == "sw") {
      return probed.hevc_encoder.find("265") != std::string::npos;
    }
    return true;
  }

  inline uint32_t compute_advertised_codecs_mask(
    const nlohmann::json &config,
    const ProbedEncoderCapabilities &probed
  ) {
    uint32_t mask = 1U; // Bit 0: H.264 is always supported.
    if (compute_prefer_hevc(config, probed)) {
      mask |= 2U; // Bit 1: HEVC.
    }
    const std::string av1_mode = config.value("av1_mode", std::string("0"));
    const std::string vendor = HostVideoEncoder::normalize_encoder_vendor(config.value("encoder", std::string("auto")));
    if (av1_mode_allows_av1(av1_mode) && probed.has_av1 && vendor != "sw" && vendor != "vt") {
      mask |= 4U; // Bit 2: AV1.
    }
    return mask;
  }

  inline constexpr bool is_retired_host_setting(std::string_view key) noexcept {
    if (HostExperiments::retired(key)) return true;
    static constexpr std::array<std::string_view, 21> kRetiredKeys {
      "vsp_allow_winlogon_secure_desktop",
      "virtual_display_mode",
      "virtual_display_layout",
      "dd_configuration_option",
      "dd_resolution_option",
      "dd_refresh_rate_option",
      "dd_hdr_option",
      "dd_use_sunshine_virtual_display_driver",
      "dd_config_revert_on_disconnect",
      "fec_percentage",
      "nvenc_realtime_hags",
      "vt_realtime",
      "frame_limiter_enable",
      "audio_format",
      "vsp_spatial_audio_objects",
      "keyboard_mouse_backend",
      "controller",
      "high_resolution_scrolling",
      "native_pen_touch",
      "vsp_wire_e2e_timestamps",
      "min_log_level",
    };
    for (const auto retired : kRetiredKeys) {
      if (key == retired) return true;
    }
    return false;
  }

  inline nlohmann::json build_host_capabilities_json(
    std::string_view platform,
    const ProbedEncoderCapabilities &probed
  ) {
    const auto has_vendor = [&](std::string_view v) {
      return std::find(probed.available_vendors.begin(), probed.available_vendors.end(), v) !=
             probed.available_vendors.end();
    };

    std::vector<std::string> supported {
      "encoder",
      "max_bitrate",
      "stream_audio",
      "vsp_duplex_mic_aec",
      "vsp_quic_port",
      "vsp_zero_tax_dynamic_fec",
      "easytier_enabled",
      "easytier_network_name",
      "easytier_listener_port",
      "easytier_peers",
      "sunshine_name",
    };
    std::vector<std::string> captures;

    if (probed.has_hevc) {
      supported.emplace_back("hevc_mode");
    }
    if (probed.has_av1 && platform != "macos") {
      supported.emplace_back("av1_mode");
    }
    if (platform == "windows") {
      supported.emplace_back("vsp_vdd_disconnect_grace_sec");
      supported.emplace_back("capture");
      supported.emplace_back("wgc_direct_encoder_input");
      captures = {"auto", "ddx", "wgc"};
      if (has_vendor("amd")) supported.emplace_back("amd_quality");
    }
    if (platform != "macos") {
      if (has_vendor("nvenc")) supported.emplace_back("nvenc_preset");
      if (has_vendor("qsv")) supported.emplace_back("qsv_preset");
    }

    std::vector<std::string> encoders = probed.available_vendors;
    if (encoders.empty()) {
      encoders = {"auto", "sw"};
    }

    return nlohmann::json {
      {"supported_settings", std::move(supported)},
      {"encoders", std::move(encoders)},
      {"captures", std::move(captures)},
      {"max_bitrate_kbps", kMaxHostBitrateKbps},
    };
  }

}  // namespace vibe::host_daemon
