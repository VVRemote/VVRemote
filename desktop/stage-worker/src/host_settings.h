#pragma once

#include "host_encoder_settings.h"
#include "host_gpu_catalog.h"
#include "host_mesh_settings.h"
#include <algorithm>
#include <cstdint>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

namespace vibe::host_daemon {
  inline nlohmann::json host_default_config(const std::string &default_host_name) {
    return {
        {"sunshine_name", default_host_name},
        {"locale", "system"},
        {"capture", "auto"},
        {"capture_target_mode", "monitor"},
        {"capture_window_hwnd", 0},
        {"capture_window_title", ""},
        {"render_gpu", "auto"},
        {"wgc_direct_encoder_input", true},
        {"encoder", "auto"},
        {"nvenc_preset", "1"},
        {"qsv_preset", "veryfast"},
        {"amd_quality", "speed"},
        {"output_name", ""},
        {"hevc_mode", "0"},
        {"av1_mode", "0"},
        {"max_bitrate", 80000},
        {"minimum_fps_target", 60},
        {"fec_percentage", vibe::policy::kMaxDynamicFecPct},
        {"stream_audio", true},
        {"controller", true},
        {"high_resolution_scrolling", true},
        {"native_pen_touch", true},
        {"easytier_enabled", false},
        {"vv_mesh_defaults_version", mesh_defaults_version},
        {"easytier_network_name", ""},
        {"easytier_network_secret", ""},
        {"easytier_peers", std::string(vibe::policy::kDefaultEasyTierBootstrapPeer)},
        {"easytier_listener_port", 11010},
        {"easytier_need_p2p", true},
        {"easytier_enable_upnp", false},
        {"easytier_sym_hole_punching", true},
        {"easytier_p2p_only", false},
        {"easytier_enable_ipv6", true},
        {"easytier_latency_first", true},
        {"vsp_quic_enabled", true},
        {"vsp_quic_port", 47999},
        {"vsp_zero_tax_dynamic_fec", true},
        {"vsp_duplex_mic_aec", true},
        {"vsp_privacy_curtain_enabled", false},
        {"vsp_vdd_disconnect_grace_sec", 300},
        {"upnp", false},
        {"vsp_external_wan_host", ""},
        {"vsp_external_wan_port", 0},
        {"easytier_transport_policy", "auto"},
        {"easytier_relay_transport_mode", "auto"},
        {"enable_discovery", true},
      };
  }

  // Only the local settings response contains these capabilities. They are
  // never persisted and cannot be supplied by a settings patch.
  struct HostSettingSupport {
    std::string_view platform;
    std::vector<std::string> vendors, outputs;
    bool opus, microphone, video;
    uint32_t encoder_codecs = 7;
    HostGpus gpus {};

    bool vendor(std::string_view name) const {
      return std::find(vendors.begin(), vendors.end(), name) != vendors.end() ||
        std::any_of(gpus.begin(),gpus.end(),[&](const HostGpu &gpu) { return gpu.supports(name); });
    }

    std::vector<std::string> keys() const {
      std::vector<std::string> result {
        "sunshine_name", "vsp_quic_port", "vsp_zero_tax_dynamic_fec", "fec_percentage",
        "vsp_external_wan_host", "vsp_external_wan_port",
        "easytier_enabled", "easytier_network_name", "easytier_listener_port", "easytier_peers",
      };
      if (platform == "windows") {
        result.insert(result.end(), {
          "vsp_vdd_disconnect_grace_sec", "capture",
          "capture_target_mode", "capture_window_hwnd", "capture_window_title",
          "native_pen_touch",
        });
        if (video) {
          result.push_back("wgc_direct_encoder_input");
          result.push_back("render_gpu");
        }
      }
      if (platform == "windows" || platform == "linux") result.push_back("controller");
      if (platform == "windows" || platform == "macos") result.push_back("high_resolution_scrolling");
      if (platform == "linux" && !outputs.empty()) result.push_back("output_name");
      if (video) {
        auto codecs = encoder_codecs;
        for (const auto &gpu : gpus) codecs |= gpu.codec_mask;
        result.push_back("max_bitrate");
        if (codecs & 2U) result.push_back("hevc_mode");
        if (platform != "macos") {
          if (codecs & 4U) result.push_back("av1_mode");
          if (!vendors.empty() || !gpus.empty()) result.push_back("encoder");
          if (vendor("nvenc")) result.push_back("nvenc_preset");
          if (vendor("qsv")) result.push_back("qsv_preset");
          if (vendor("amd")) result.push_back("amd_quality");
        }
      }
      if (opus) result.push_back("stream_audio");
      if (microphone) result.push_back("vsp_duplex_mic_aec");
      return result;
    }
  };

  inline std::string host_setting_text(const nlohmann::json &config, const char *key) {
    const auto it = config.find(key);
    return it != config.end() && it->is_string() ? it->get<std::string>() : std::string{};
  }

  inline void bind_encoder_gpu(HostEncoderSettings &encoder, const HostGpus &gpus, const std::string &key) {
    encoder.adapter_luid = 0;
    encoder.adapter_vendor.clear();
    const auto *gpu = find_gpu(gpus, key);
    if (!gpu || !gpu->supports("auto")) {
      if (!key.empty() && key != "auto") encoder.vendor = "auto";
      return;
    }
    if (!gpu->supports(encoder.vendor)) encoder.vendor = "auto";
    encoder.adapter_luid = gpu->luid;
    encoder.adapter_vendor = encoder.vendor == "auto" ? gpu->encoders.front() : encoder.vendor;
  }

  // Called only between sessions. Re-resolve the stable slot after a driver
  // reset or a docking change without replacing a live stream's device.
  inline bool refresh_encoder_binding(HostEncoderSettings &settings, const HostGpus &gpus,
                                      const nlohmann::json &stored) {
    const auto key = host_setting_text(stored, "render_gpu");
    if (key.empty() || key == "auto") return false;
    const auto old = settings.adapter_luid;
    settings.vendor = host_setting_text(stored, "encoder");
    bind_encoder_gpu(settings, gpus, key);
    return old != settings.adapter_luid;
  }

  inline HostEncoderSettings host_encoder_settings(const nlohmann::json &config,
                                                    const std::vector<std::string> &vendors) {
    HostEncoderSettings out;
    auto vendor = host_setting_text(config, "encoder");
    if (vendor == "amf") vendor = "amd";
    if (vendor == "videotoolbox") vendor = "vt";
    if (vendor == "software") vendor = "sw";
    if (std::find(vendors.begin(), vendors.end(), vendor) != vendors.end()) out.vendor = vendor;
    out.nvenc_preset = normalize_nvenc_preset(host_setting_text(config, "nvenc_preset"));
    out.qsv_preset = normalize_qsv_preset(host_setting_text(config, "qsv_preset"));
    out.amd_quality = normalize_amd_quality(host_setting_text(config, "amd_quality"));
    const auto qp_it = config.find("qp");
    if (qp_it != config.end() && qp_it->is_number_integer()) {
      // Clamp before narrowing, including unsigned values above INT64_MAX.
      out.qp = qp_it->is_number_unsigned()
          ? static_cast<int>(std::clamp<uint64_t>(qp_it->get<uint64_t>(), 10, 51))
          : static_cast<int>(std::clamp<int64_t>(qp_it->get<int64_t>(), 10, 51));
    }
    return out;
  }

  // Keep unsupported and older values intact on disk. For example, both
  // legacy SDR-only and HDR-allowed become automatic on today's SDR host.
  inline nlohmann::json host_settings_view(const nlohmann::json &stored, const HostSettingSupport &support) {
    auto view = stored;
    // Keep these values in the original state for downgrade or migration.
    // An older client must not mistake them for live controls.
    for (const auto *key : {"virtual_display_mode", "virtual_display_layout", "dd_use_sunshine_virtual_display_driver",
                            "dd_resolution_option", "dd_refresh_rate_option", "dd_hdr_option", "dd_config_revert_on_disconnect",
                            "nvenc_realtime_hags", "vt_realtime", "frame_limiter_enable", "audio_format",
                            "vsp_spatial_audio_objects", "keyboard_mouse_backend", "vsp_wire_e2e_timestamps", "min_log_level"})
      view.erase(key);
    view["vv_host_settings"] = {{"keys", support.keys()}, {"encoders", support.vendors}, {"outputs", support.outputs}};
    if (support.platform == "windows" && support.video) {
      auto &gpus = view["vv_host_settings"]["gpus"] = nlohmann::json::array();
      auto vendors = support.vendors;
      for (const auto &gpu : support.gpus) {
        if (!find_gpu(support.gpus, gpu.key)) continue;
        gpus.push_back({{"id",gpu.key},{"name",gpu.name},{"encoders",gpu.encoders},
                        {"codec_mask",gpu.codec_mask},{"slot",gpu.slot}});
        for (const auto &name : gpu.encoders)
          if (std::find(vendors.begin(), vendors.end(), name) == vendors.end()) vendors.push_back(name);
      }
      view["vv_host_settings"]["encoders"] = vendors;
      if (host_setting_text(stored, "render_gpu").empty()) view["render_gpu"] = "auto";
    } else view.erase("render_gpu");
    auto encoder = host_encoder_settings(stored, support.vendors);
    const auto vendor = host_setting_text(stored,"encoder");
    if (support.vendor(vendor)) encoder.vendor = vendor;
    if (support.platform == "windows") bind_encoder_gpu(encoder, support.gpus,host_setting_text(stored,"render_gpu"));
    view["encoder"] = encoder.vendor;
    view["nvenc_preset"] = encoder.nvenc_preset.substr(1);
    view["qsv_preset"] = encoder.qsv_preset;
    view["amd_quality"] = encoder.amd_quality;
    for (auto key : {"hevc_mode", "av1_mode"}) view[key] = host_codec_allowed(stored, key) ? "0" : "1";
    view["max_bitrate"] = std::clamp(stored.value("max_bitrate", 80000), 1500, 250000);
    view["fec_percentage"] = std::clamp(stored.value("fec_percentage", vibe::policy::kMaxDynamicFecPct),
                                         1, vibe::policy::kMaxDynamicFecPct);
    const auto capture = host_setting_text(stored, "capture");
    if (capture == "dxgi" || capture == "dda") view["capture"] = "ddx";
    else if (capture != "wgc" && capture != "ddx") view["capture"] = "auto";
    const auto target_mode = host_setting_text(stored, "capture_target_mode");
    view["capture_target_mode"] = target_mode == "window" ? "window" : "monitor";
    if (const auto it = stored.find("capture_window_hwnd"); it != stored.end()) {
      if (it->is_number_unsigned()) view["capture_window_hwnd"] = it->get<uint64_t>();
      else if (it->is_number_integer() && it->get<int64_t>() > 0)
        view["capture_window_hwnd"] = static_cast<uint64_t>(it->get<int64_t>());
      else view["capture_window_hwnd"] = 0U;
    } else {
      view["capture_window_hwnd"] = 0U;
    }
    view["capture_window_title"] = host_setting_text(stored, "capture_window_title");
    return view;
  }

  inline bool valid_host_setting(std::string_view key, const nlohmann::json &value,
                                 const HostSettingSupport &support) {
    const auto integer = [&](int low, int high) {
      return value.is_number_integer() && value >= low && value <= high;
    };
    if (key == "vsp_external_wan_port") return integer(0, 0) || integer(policy::kMinUnprivilegedPort, policy::kMaxVspQuicUdpPort);
    if (key == "vsp_external_wan_host") {
      if (!value.is_string()) return false;
      const auto &name = value.get_ref<const std::string &>();
      return name.size() <= 253 && name.find_first_not_of(
        "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.:-[]") == std::string::npos;
    }
    if (key == "vsp_quic_port") return integer(policy::kMinUnprivilegedPort, policy::kMaxVspQuicUdpPort);
    if (key == "easytier_listener_port") return integer(policy::kMinUnprivilegedPort, policy::kMaxEasyTierListenerPort);
    if (key == "vsp_vdd_disconnect_grace_sec") return integer(0, vibe::policy::kMaxVddDisconnectGraceSec);
    if (key == "max_bitrate") return integer(1500, 250000);
    if (key == "fec_percentage") return integer(1, vibe::policy::kMaxDynamicFecPct);
    if (key == "hevc_mode" || key == "av1_mode") return value == "0" || value == "1";
    if (key == "encoder") return value == "auto" || (value.is_string() && support.vendor(value.get<std::string>()));
    if (key == "render_gpu") {
      if (support.platform != "windows" || !support.video || !value.is_string()) return false;
      const auto *gpu = find_gpu(support.gpus, value.get_ref<const std::string &>());
      return value == "auto" || (gpu && gpu->supports("auto"));
    }
    if (key == "nvenc_preset" || key == "qsv_preset") {
      if (!value.is_string()) return false;
      const auto &preset = value.get_ref<const std::string &>();
      if (key == "nvenc_preset") return preset.size() == 1 && preset[0] >= '1' && preset[0] <= '7';
      return preset == normalize_qsv_preset(preset);
    }
    if (key == "amd_quality") return value == "speed" || value == "balanced" || value == "quality";
    if (key == "capture") return value == "auto" || value == "ddx" || value == "wgc";
    if (key == "capture_target_mode") return value == "monitor" || value == "window";
    if (key == "capture_window_hwnd") {
      return value.is_number_unsigned() || (value.is_number_integer() && value.get<int64_t>() >= 0);
    }
    if (key == "capture_window_title") return value.is_string();
    if (key == "output_name") return value == "" || (value.is_string() &&
        std::find(support.outputs.begin(), support.outputs.end(), value.get<std::string>()) != support.outputs.end());
    if (key == "sunshine_name") return value.is_string() &&
        value.get_ref<const std::string &>().find_first_not_of(" \t\r\n") != std::string::npos;
    if (key == "easytier_network_name" || key == "easytier_peers") return value.is_string();
    return value.is_boolean();
  }

  // The mesh editor and the desktop language/folder commands share the
  // endpoint. No legacy web-only key is writable through this allowlist.
  inline bool valid_auxiliary_setting(std::string_view key, const nlohmann::json &value) {
    if (key == "locale" || key == "download_dir" || key == "vsp_file_transfer_dir" ||
        key == "easytier_network_secret") return value.is_string();
    if (key == "easytier_transport_policy") return value == "auto" || value == "strict_p2p" || value == "force_relay";
    if (key == "easytier_relay_transport_mode") return value == "auto" || value == "tcp_ws_only";
    if (key == "easytier_saved_servers") return value.is_array();
    if (key == "easytier_server_relay_rules") return value.is_object();
    if (key == "easytier_need_p2p" || key == "easytier_sym_hole_punching" || key == "easytier_enable_upnp" ||
        key == "easytier_p2p_only" || key == "easytier_enable_ipv6" || key == "easytier_latency_first" ||
        key == "easytier_enable_relay" || key == "vsp_quic_enabled" || key == "enable_discovery" || key == "upnp")
      return value.is_boolean();
    return false;
  }

  inline bool changes_video_settings(const nlohmann::json &patch) {
    for (const auto *key : {"encoder", "hevc_mode", "av1_mode", "render_gpu", "wgc_direct_encoder_input", "nvenc_preset",
                            "qsv_preset", "amd_quality"})
      if (patch.contains(key)) return true;
    return false;
  }

  inline bool changes_host_mesh(const nlohmann::json &patch) {
    for (auto it = patch.begin(); it != patch.end(); ++it)
      if (it.key().starts_with("easytier_")) return true;
    return false;
  }

  inline uint32_t host_bitrate_target(uint32_t requested, uint32_t host_limit) noexcept {
    return std::min(requested, host_limit);
  }

  inline nlohmann::json merge_host_settings(const nlohmann::json &stored, const nlohmann::json &patch,
                                             const HostSettingSupport &support) {
    if (!patch.is_object()) throw std::invalid_argument("Invalid settings patch");
    auto next = stored;
    const auto keys = support.keys();
    for (const auto &[key, value] : patch.items()) {
      const bool exposed = std::find(keys.begin(), keys.end(), key) != keys.end();
      if (!(exposed ? valid_host_setting(key, value, support) : valid_auxiliary_setting(key, value)))
        throw std::invalid_argument("Unsupported host setting or invalid value");
      next[key] = value;
    }
    if (support.platform == "windows" && (patch.contains("render_gpu") || patch.contains("encoder"))) {
      const auto key = host_setting_text(next, "render_gpu");
      const auto *gpu = find_gpu(support.gpus, key);
      const auto encoder = host_setting_text(next, "encoder");
      if (!key.empty() && key != "auto" && encoder != "auto" && (!gpu || !gpu->supports(encoder))) {
        if (patch.contains("encoder")) throw std::invalid_argument("Encoder unavailable on selected GPU");
        next["encoder"] = "auto";
      }
    }
    if ((patch.contains("easytier_enabled") || patch.contains("easytier_network_name")) &&
        next.value("easytier_enabled", false) &&
        host_setting_text(next, "easytier_network_name").find_first_not_of(" \t\r\n") == std::string::npos)
      throw std::invalid_argument("Missing mesh network name");
    return next;
  }
}
