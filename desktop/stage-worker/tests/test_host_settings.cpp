#include "host_input_preferences.h"
#include "host_settings.h"
#include <iostream>

using namespace vibe::host_daemon;
using nlohmann::json;

#define CHECK(expr) do { if (!(expr)) { std::cerr << "Host setting failure at " << __LINE__ << '\n'; return 1; } } while (false)

int main() {
  // Synthetic vendor registrations and display inventories. No probing of
  // physical devices, real accounts, drivers, the network or the filesystem.
  const HostSettingSupport windows{"windows", {"nvenc", "amd", "qsv", "sw"}, {}, true, true, true};
  const HostSettingSupport linux_host{"linux", {"vaapi", "sw"}, {"DP-1", "DP-2"}, true, false, true, 3};
  const HostSettingSupport mac{"macos", {"vt"}, {}, true, false, true, 3};
  const HostSettingSupport basic{"linux", {}, {}, false, false, false};
  const auto available = [](const HostSettingSupport &support, std::string_view key) {
    const auto keys = support.keys();
    return std::find(keys.begin(), keys.end(), key) != keys.end();
  };
  const auto defaults = host_default_config("Example");
  CHECK(windows.keys().size() == 23);
  CHECK(available(windows, "controller") && available(windows, "native_pen_touch"));
  CHECK(available(windows, "vsp_duplex_mic_aec") && available(windows, "vsp_vdd_disconnect_grace_sec"));
  CHECK(available(linux_host, "output_name") && available(linux_host, "controller"));
  CHECK(!available(linux_host, "qsv_preset") && !available(linux_host, "capture"));
  CHECK(!available(linux_host, "av1_mode") && !available(linux_host, "vsp_duplex_mic_aec"));
  CHECK(available(mac, "high_resolution_scrolling") && available(mac, "hevc_mode"));
  CHECK(!available(mac, "encoder") && !available(mac, "av1_mode") && !available(mac, "controller"));
  CHECK(!available(basic, "stream_audio") && !available(basic, "encoder") && !available(basic, "output_name"));

  const auto rejected = [&](const HostSettingSupport &support, const json &patch) {
    try { (void)merge_host_settings(defaults, patch, support); }
    catch (const std::invalid_argument &) { return true; }
    return false;
  };
  for (const auto *key : {"virtual_display_mode", "virtual_display_layout", "dd_use_sunshine_virtual_display_driver",
                          "dd_resolution_option", "dd_refresh_rate_option", "dd_hdr_option", "dd_config_revert_on_disconnect",
                          "nvenc_realtime_hags", "vt_realtime", "frame_limiter_enable", "audio_format",
                          "vsp_spatial_audio_objects", "keyboard_mouse_backend", "vsp_wire_e2e_timestamps", "min_log_level"}) {
    CHECK(rejected(windows, {{key, true}}) && rejected(linux_host, {{key, true}}) && rejected(mac, {{key, true}}));
  }
  CHECK(rejected(windows, {{"encoder", "vk"}}) && rejected(mac, {{"encoder", "nvenc"}}));
  CHECK(rejected(windows, {{"hevc_mode", "3"}}) && rejected(windows, {{"av1_mode", "2"}}));
  CHECK(rejected(windows, {{"sunshine_name", "   "}}));
  CHECK(rejected(windows, {{"max_bitrate", 250001}}) && rejected(windows, {{"max_bitrate", 1599.5}}));
  CHECK(!rejected(windows, {{"vsp_quic_port", 65535}}) && rejected(windows, {{"easytier_listener_port", 65535}}));
  CHECK(rejected(windows, {{"vsp_quic_port", 65536}}) && rejected(windows, {{"vsp_quic_port", -1}}));
  CHECK(changes_host_mesh({{"easytier_enabled", true}}) && !changes_host_mesh({{"controller", false}}));
  CHECK(changes_video_settings({{"encoder", "sw"}}) && !changes_video_settings({{"stream_audio", false}}));
  CHECK(host_bitrate_target(85000U, 40000U) == 40000U && host_bitrate_target(20000U, 40000U) == 20000U);
  CHECK(rejected(windows, {{"stream_audio", "true"}}) && rejected(windows, {{"capture", "kms"}}));
  CHECK(rejected(windows, {{"vv_host_settings", {}}}) && rejected(windows, {{"controller", true}, {"fec_percentage", 0}}));
  CHECK(rejected(linux_host, {{"output_name", "unavailable"}}));
  CHECK(merge_host_settings(defaults, {{"output_name", "DP-2"}}, linux_host)["output_name"] == "DP-2");
  CHECK(merge_host_settings(defaults, {{"output_name", ""}}, linux_host)["output_name"] == "");

  auto saved = defaults;
  saved["encoder"] = "vk";
  saved["hevc_mode"] = 1;
  saved["av1_mode"] = "3";
  saved["vsp_spatial_audio_objects"] = true;
  saved["max_bitrate"] = 300000;
  saved["unknown_older_key"] = "saved";
  const auto view = host_settings_view(saved, windows);
  CHECK(view.at("encoder") == "auto" && view.at("hevc_mode") == "1" && view.at("av1_mode") == "0");
  CHECK(view.at("max_bitrate") == 250000 && !view.contains("vsp_spatial_audio_objects"));
  CHECK(view.at("vv_host_settings").at("keys") == windows.keys());
  const auto next = merge_host_settings(saved, {{"controller", false}, {"nvenc_preset", "5"},
    {"qsv_preset", "faster"}, {"amd_quality", "balanced"}, {"encoder", "nvenc"}}, windows);
  CHECK(next.at("vsp_spatial_audio_objects") == true && next.at("unknown_older_key") == "saved");
  CHECK(next.at("av1_mode") == "3" && !next.contains("vv_host_settings"));
  CHECK(!host_codec_allowed(next, "hevc_mode") && host_codec_allowed(defaults, "hevc_mode"));
  CHECK(!host_codec_allowed(json{{"hevc_mode", "1"}}, "hevc_mode"));
  auto encoder = host_encoder_settings(next, windows.vendors);
  CHECK(encoder.nvenc_preset == "p5" && encoder.qsv_preset == "faster" && encoder.amd_quality == "balanced");
  CHECK(encoder.accepts("h264_nvenc") && encoder.accepts("av1_nvenc") && encoder.accepts("libx265"));
  CHECK(!encoder.accepts("hevc_qsv") && !encoder.accepts("h264_mf"));
  encoder.vendor = "amd";
  CHECK(encoder.accepts("hevc_amf") && !encoder.accepts("h264_nvenc"));
  encoder.vendor = "sw";
  CHECK(encoder.accepts("libx264") && encoder.accepts("libsvtav1") && !encoder.accepts("h264_vaapi"));

  CHECK(vibe::policy::target_fec_pct(true, 21, 6) == 6);
  CHECK(vibe::policy::target_fec_pct(true, 0, 10) == 0);
  CHECK(vibe::policy::target_fec_pct(false, 21, 6) == 0);
  CHECK(vibe::policy::target_fec_pct(true, 99, 100) == 35);
  HostInputPreferences input;
  CHECK(input.scroll(-15, false) == -15);
  input.smooth_scroll = false;
  CHECK(input.scroll(90, false) == 0 && input.scroll(60, true) == 0);
  CHECK(input.scroll(30, false) == 120 && input.scroll(-180, true) == -120);
  CHECK(input.scroll(115, false) == 0);
  input.reset_scroll();
  CHECK(input.scroll(5, false) == 0);
  CHECK(input.scroll(INT32_MAX, false) > 0);
  std::cout << "Host settings policy checks passed\n";
}
