#include "host_capabilities.h"

#include <algorithm>
#include <iostream>
#include <string>
#include <vector>

using namespace vibe::host_daemon;

#define CHECK(e)                                                                                           \
  do {                                                                                                     \
    if (!(e)) {                                                                                            \
      std::cerr << "Host capabilities check failed at line " << __LINE__ << ": " #e << '\n';               \
      return 1;                                                                                            \
    }                                                                                                      \
  } while (false)

namespace {
  bool contains_str(const nlohmann::json &arr, const std::string &needle) {
    if (!arr.is_array()) return false;
    for (const auto &v : arr) {
      if (v.is_string() && v.get<std::string>() == needle) return true;
    }
    return false;
  }
}

int main() {
  // 1. Verify hevc_mode semantics: "0" (Auto), "2" (SDR), "3" (HDR) allow HEVC; "1" (Disabled) disables it.
  ProbedEncoderCapabilities hw_hevc_caps {};
  hw_hevc_caps.h264_encoder = "h264_nvenc";
  hw_hevc_caps.hevc_encoder = "hevc_nvenc";
  hw_hevc_caps.av1_encoder = "av1_nvenc";
  hw_hevc_caps.has_hevc = true;
  hw_hevc_caps.has_hw_hevc = true;
  hw_hevc_caps.has_av1 = true;
  hw_hevc_caps.has_hw_av1 = true;
  hw_hevc_caps.available_vendors = {"auto", "nvenc", "sw"};

  for (const char *allowed_mode : {"0", "2", "3"}) {
    nlohmann::json cfg = {{"hevc_mode", allowed_mode}, {"av1_mode", "1"}, {"encoder", "auto"}};
    CHECK(hevc_mode_allows_hevc(allowed_mode));
    CHECK(compute_prefer_hevc(cfg, hw_hevc_caps));
    CHECK(compute_advertised_codecs_mask(cfg, hw_hevc_caps) == 0x03U);
  }
  {
    nlohmann::json cfg = {{"hevc_mode", "1"}, {"av1_mode", "1"}, {"encoder", "auto"}};
    CHECK(!hevc_mode_allows_hevc("1"));
    CHECK(!compute_prefer_hevc(cfg, hw_hevc_caps));
    CHECK(compute_advertised_codecs_mask(cfg, hw_hevc_caps) == 0x01U);
  }

  // Switching hevc_mode or encoder updates advertised codecs mask without touching port/name.
  {
    nlohmann::json cfg = {
      {"vsp_quic_port", 47999},
      {"sunshine_name", "Test-Host"},
      {"hevc_mode", "1"},
      {"av1_mode", "0"},
      {"encoder", "auto"},
    };
    CHECK(compute_advertised_codecs_mask(cfg, hw_hevc_caps) == 0x05U); // H.264 + AV1
    cfg["hevc_mode"] = "0";
    CHECK(compute_advertised_codecs_mask(cfg, hw_hevc_caps) == 0x07U); // H.264 + HEVC + AV1
    cfg["encoder"] = "sw";
    // Hardware-only HEVC/AV1 must not be advertised when pinned to software encoder without libx265.
    CHECK(compute_advertised_codecs_mask(cfg, hw_hevc_caps) == 0x01U);
    CHECK(cfg["vsp_quic_port"] == 47999);
    CHECK(cfg["sunshine_name"] == "Test-Host");
  }

  // When hardware HEVC is absent, hevc_mode "0" does not enable HEVC.
  {
    ProbedEncoderCapabilities h264_only {};
    h264_only.h264_encoder = "libx264";
    h264_only.has_hevc = false;
    h264_only.has_av1 = false;
    h264_only.available_vendors = {"auto", "sw"};
    nlohmann::json cfg = {{"hevc_mode", "0"}, {"av1_mode", "0"}, {"encoder", "auto"}};
    CHECK(!compute_prefer_hevc(cfg, h264_only));
    CHECK(compute_advertised_codecs_mask(cfg, h264_only) == 0x01U);
  }

  // 2. Verify encoder preference extraction and preset normalization.
  {
    nlohmann::json cfg = {
      {"encoder", "nvenc"},
      {"nvenc_preset", "5"},
      {"qsv_preset", "faster"},
      {"amd_quality", "quality"},
    };
    const auto pref = extract_encoder_preference(cfg);
    CHECK(pref.vendor == "nvenc");
    CHECK(pref.nvenc_preset == "p5");
    CHECK(pref.qsv_preset == "faster");
    CHECK(pref.amd_quality == "quality");
  }
  CHECK(HostVideoEncoder::normalize_nvenc_preset("1") == "p1");
  CHECK(HostVideoEncoder::normalize_nvenc_preset("3") == "p3");
  CHECK(HostVideoEncoder::normalize_nvenc_preset("7") == "p7");
  CHECK(HostVideoEncoder::normalize_nvenc_preset("invalid") == "p1");
  CHECK(HostVideoEncoder::normalize_qsv_preset("medium") == "medium");
  CHECK(HostVideoEncoder::normalize_qsv_preset("bogus") == "veryfast");
  CHECK(HostVideoEncoder::normalize_amd_quality("balanced") == "balanced");
  CHECK(HostVideoEncoder::normalize_amd_quality("bogus") == "speed");

  // 3. Verify vendor candidate filtering.
  {
    const auto nv = HostVideoEncoder::select_encoder_candidates(0, true, "nvenc");
    CHECK(nv.size() == 2 && std::string(nv[0]) == "hevc_nvenc" && std::string(nv[1]) == "h264_nvenc");
    const auto qsv = HostVideoEncoder::select_encoder_candidates(2, true, "qsv");
    CHECK(qsv.size() == 1 && std::string(qsv[0]) == "hevc_qsv");
    const auto amd = HostVideoEncoder::select_encoder_candidates(3, false, "amd");
    CHECK(amd.size() == 1 && std::string(amd[0]) == "av1_amf");
    const auto vaapi = HostVideoEncoder::select_encoder_candidates(1, false, "vaapi");
    CHECK(vaapi.size() == 1 && std::string(vaapi[0]) == "h264_vaapi");
    const auto vt = HostVideoEncoder::select_encoder_candidates(2, true, "vt");
    CHECK(vt.size() == 1 && std::string(vt[0]) == "hevc_videotoolbox");
    const auto sw = HostVideoEncoder::select_encoder_candidates(0, false, "sw");
    CHECK(sw.size() == 2 && std::string(sw[0]) == "libx264" && std::string(sw[1]) == "libopenh264");
  }

  // 4. Verify platform capability manifests for windows, linux, and macos.
  {
    ProbedEncoderCapabilities win_probed = hw_hevc_caps;
    win_probed.available_vendors = {"auto", "nvenc", "amd", "sw"};
    const auto win_caps = build_host_capabilities_json("windows", win_probed);
    CHECK(win_caps["max_bitrate_kbps"] == 250000U);
    CHECK(contains_str(win_caps["supported_settings"], "vsp_vdd_disconnect_grace_sec"));
    CHECK(contains_str(win_caps["supported_settings"], "capture"));
    CHECK(contains_str(win_caps["supported_settings"], "wgc_direct_encoder_input"));
    CHECK(contains_str(win_caps["supported_settings"], "nvenc_preset"));
    CHECK(contains_str(win_caps["supported_settings"], "amd_quality"));
    CHECK(!contains_str(win_caps["supported_settings"], "qsv_preset"));
    CHECK(contains_str(win_caps["captures"], "ddx"));
    CHECK(contains_str(win_caps["captures"], "wgc"));

    ProbedEncoderCapabilities linux_probed {};
    linux_probed.h264_encoder = "libx264";
    linux_probed.has_hevc = false;
    linux_probed.has_av1 = false;
    linux_probed.available_vendors = {"auto", "vaapi", "sw"};
    const auto linux_caps = build_host_capabilities_json("linux", linux_probed);
    CHECK(linux_caps["max_bitrate_kbps"] == 250000U);
    CHECK(!contains_str(linux_caps["supported_settings"], "vsp_vdd_disconnect_grace_sec"));
    CHECK(!contains_str(linux_caps["supported_settings"], "capture"));
    CHECK(!contains_str(linux_caps["supported_settings"], "wgc_direct_encoder_input"));
    CHECK(!contains_str(linux_caps["supported_settings"], "nvenc_preset"));
    CHECK(!contains_str(linux_caps["supported_settings"], "amd_quality"));
    CHECK(!contains_str(linux_caps["supported_settings"], "hevc_mode"));
    CHECK(linux_caps["captures"].empty());
    CHECK(contains_str(linux_caps["encoders"], "vaapi"));

    ProbedEncoderCapabilities mac_probed {};
    mac_probed.h264_encoder = "h264_videotoolbox";
    mac_probed.hevc_encoder = "hevc_videotoolbox";
    mac_probed.has_hevc = true;
    mac_probed.has_hw_hevc = true;
    mac_probed.available_vendors = {"auto", "vt", "sw"};
    const auto mac_caps = build_host_capabilities_json("macos", mac_probed);
    CHECK(contains_str(mac_caps["supported_settings"], "hevc_mode"));
    CHECK(!contains_str(mac_caps["supported_settings"], "av1_mode"));
    CHECK(!contains_str(mac_caps["supported_settings"], "capture"));
    CHECK(!contains_str(mac_caps["supported_settings"], "vsp_vdd_disconnect_grace_sec"));
    CHECK(contains_str(mac_caps["encoders"], "vt"));
  }

  // 5. Verify retired/unwired keys are rejected while active settings are preserved.
  for (const char *retired : {
         "virtual_display_mode", "virtual_display_layout", "dd_use_sunshine_virtual_display_driver",
         "dd_resolution_option", "dd_refresh_rate_option", "dd_hdr_option", "dd_config_revert_on_disconnect",
         "fec_percentage", "nvenc_realtime_hags", "vt_realtime", "frame_limiter_enable",
         "audio_format", "vsp_spatial_audio_objects", "keyboard_mouse_backend", "controller",
         "high_resolution_scrolling", "native_pen_touch", "vsp_wire_e2e_timestamps", "min_log_level",
       }) {
    CHECK(is_retired_host_setting(retired));
  }
  for (const char *active : {
         "vsp_vdd_disconnect_grace_sec", "encoder", "av1_mode", "hevc_mode", "max_bitrate",
         "nvenc_preset", "qsv_preset", "amd_quality", "capture", "wgc_direct_encoder_input",
         "stream_audio", "vsp_duplex_mic_aec", "vsp_quic_port", "vsp_zero_tax_dynamic_fec",
         "easytier_enabled", "easytier_network_name", "easytier_listener_port", "easytier_peers",
         "sunshine_name",
       }) {
    CHECK(!is_retired_host_setting(active));
  }

  std::cout << "Host capabilities, HEVC mode, encoder preferences, and retired key filtering verified\n";
  return 0;
}
