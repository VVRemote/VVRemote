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
  CHECK(windows.keys().size() == 29);
  CHECK(available(windows, "capture_target_mode") && available(windows, "capture_window_hwnd") &&
        available(windows, "capture_window_title"));
  CHECK(!available(linux_host, "capture_target_mode") && !available(mac, "capture_target_mode"));
  CHECK(valid_host_setting("capture_target_mode", "window", windows) &&
        !valid_host_setting("capture_target_mode", "invalid", windows));
  CHECK(valid_host_setting("capture_window_hwnd", 4660, windows) &&
        !valid_host_setting("capture_window_hwnd", -1, windows));
  CHECK(valid_host_setting("capture_window_title", "Visual Studio Code", windows));
  CHECK(available(windows, "render_gpu") && !available(linux_host, "render_gpu"));
  auto multi = windows;
  multi.gpus = {{"gpu-a", "Adapter A", 41,0,0,0,{"qsv"},3,"PCI 00:02.0"},
                {"gpu-b", "Adapter B", 52,0,0,0,{"nvenc"},7,"PCI 01:00.0"}};
  CHECK(defaults.at("render_gpu") == "auto");
  const auto pinned = merge_host_settings(defaults, {{"render_gpu","gpu-b"}}, multi);
  const auto picker = host_settings_view(pinned,multi).at("vv_host_settings").at("gpus");
  CHECK(picker.size() == 2 && picker[1]["name"] == "Adapter B" && !picker[1].contains("luid"));
  CHECK(picker[1]["slot"] == "PCI 01:00.0" && picker[1]["codec_mask"] == 7 && picker[0]["encoders"][0] == "qsv");
  const auto bound = merge_host_settings(pinned, {{"encoder","nvenc"}}, multi);
  const auto switched = merge_host_settings(bound, {{"render_gpu","gpu-a"}}, multi);
  CHECK(switched["encoder"] == "auto" && switched["render_gpu"] == "gpu-a");
  for (const char *bad : {"qsv","amd","sw"}) {
    try { (void)merge_host_settings(defaults, {{"render_gpu","gpu-b"},{"encoder",bad}}, multi); return 1; }
    catch (const std::invalid_argument &) {}
  }
  HostEncoderSettings selected;
  bind_encoder_gpu(selected,multi.gpus,"gpu-a");
  CHECK(selected.adapter_luid == 41 && selected.accepts("h264_qsv"));
  CHECK(!selected.accepts("hevc_nvenc") && !selected.accepts("libx265"));
  CHECK(sanitize_encoder_settings(selected).adapter_luid == 41);
  CHECK(merge_host_settings(bound,{{"render_gpu","auto"},{"encoder","sw"}},multi)["encoder"] == "sw");
  CHECK(preferred_render_gpu(multi.gpus,"gpu-b",41) == 52);
  std::reverse(multi.gpus.begin(),multi.gpus.end());
  multi.gpus[0].luid = 73;
  multi.gpus[1].encoders = {"nvenc"};
  multi.gpus[1].name = multi.gpus[0].name;
  HostEncoderSettings second;
  bind_encoder_gpu(second,multi.gpus,"gpu-b");
  CHECK(second.adapter_luid == 73 && second.adapter_vendor == "nvenc");
  CHECK(!refresh_encoder_binding(second,multi.gpus,bound));
  CHECK(refresh_encoder_binding(second,{},bound) && !second.adapter_luid && second.vendor == "auto");
  CHECK(refresh_encoder_binding(second,multi.gpus,bound) && second.adapter_luid == 73 && second.vendor == "nvenc");
  CHECK(preferred_render_gpu(multi.gpus,"gpu-b",41) == 73);
  CHECK(preferred_render_gpu(multi.gpus,"auto",41) == 41);
  multi.gpus.erase(multi.gpus.begin());
  CHECK(host_settings_view(pinned,multi).at("render_gpu") == "gpu-b");
  CHECK(preferred_render_gpu(multi.gpus,"gpu-b",41) == 41);
  CHECK(!valid_host_setting("render_gpu","gpu-b",multi));
  CHECK(!valid_host_setting("render_gpu",42,multi));
  CHECK(merge_host_settings(pinned, {{"render_gpu","auto"}},multi).at("render_gpu") == "auto");
  multi.gpus.push_back({"gpu-a","Same model",65});
  CHECK(!valid_host_setting("render_gpu","gpu-a",multi));
  CHECK(host_settings_view(pinned,multi).at("vv_host_settings").at("gpus").empty());
  CHECK(available(windows, "vsp_external_wan_host") && available(linux_host, "vsp_external_wan_port"));
  CHECK(!defaults.at("easytier_enable_upnp").get<bool>());
  CHECK(valid_host_setting("vsp_external_wan_port", 0, windows));
  CHECK(valid_host_setting("vsp_external_wan_port", 49000, windows));
  CHECK(!valid_host_setting("vsp_external_wan_port", 80, windows));
  CHECK(!valid_host_setting("vsp_external_wan_host", "host.invalid/path", windows));
  CHECK(valid_auxiliary_setting("easytier_transport_policy", "force_relay"));
  CHECK(!valid_auxiliary_setting("easytier_transport_policy", "invalid"));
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
  CHECK(rejected(windows, {{"nvenc_preset", "0"}}) && rejected(windows, {{"qsv_preset", "rapid"}}));
  CHECK(!rejected(windows, {{"nvenc_preset", "4"}, {"qsv_preset", "veryslow"}}));
  const auto legacy = host_encoder_settings({{"encoder", "amf"}, {"nvenc_preset", "p6"},
                                            {"qsv_preset", "slow"}}, windows.vendors);
  CHECK(legacy.vendor == "amd" && legacy.nvenc_preset == "p6" && legacy.qsv_preset == "slow");
  CHECK(host_encoder_settings({{"encoder", "software"}}, windows.vendors).vendor == "sw");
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

  // Exercise explicit tuning and malformed legacy settings even when the
  // test host lacks a usable GPU or FFmpeg encoder.
  CHECK(!host_encoder_settings(defaults, windows.vendors).qp);
  CHECK(!host_encoder_settings({{"qp", "24"}}, windows.vendors).qp);
  CHECK(!host_encoder_settings({{"qp", 22.5}}, windows.vendors).qp);
  CHECK(host_encoder_settings({{"qp", INT64_MIN}}, windows.vendors).qp == 10);
  CHECK(host_encoder_settings({{"qp", UINT64_MAX}}, windows.vendors).qp == 51);
  CHECK(host_encoder_settings({{"qp", 24}}, windows.vendors).qp == 24);
  CHECK(clamp_encoder_qp(-5) == 10 && clamp_encoder_qp(0) == 10 && clamp_encoder_qp(10) == 10);
  CHECK(clamp_encoder_qp(20) == 20 && clamp_encoder_qp(51) == 51 && clamp_encoder_qp(99) == 51);
  for (char level = '1'; level <= '7'; ++level) {
    const std::string digit(1, level);
    CHECK(normalize_nvenc_preset(digit) == "p" + digit);
    CHECK(normalize_nvenc_preset("p" + digit) == "p" + digit);
    CHECK(normalize_nvenc_preset("P" + digit) == "p" + digit);
  }
  for (const auto *invalid : {"0", "p8", "pp1", "", "unknown"})
    CHECK(std::string_view(normalize_nvenc_preset(invalid)) == "p1");
  for (std::string_view preset : {"veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow"})
    CHECK(normalize_qsv_preset(preset) == preset);
  for (std::string_view quality : {"speed", "balanced", "quality"})
    CHECK(normalize_amd_quality(quality) == quality);
  const auto normalized = sanitize_encoder_settings({"qsv", "P5", "invalid", "invalid", 99});
  CHECK(normalized.vendor == "qsv" && normalized.qp == 51 && normalized.nvenc_preset == "p5");
  CHECK(normalized.qsv_preset == "veryfast" && normalized.amd_quality == "speed");
  CHECK(!normalized.accepts("h264_amf") && !normalized.accepts("hevc_nvenc"));
  CHECK(normalized.accepts("hevc_qsv") && normalized.accepts("libx265"));
  CHECK(normalized == sanitize_encoder_settings(normalized));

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
