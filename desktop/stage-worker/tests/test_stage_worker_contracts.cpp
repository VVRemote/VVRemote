/**
 * @file desktop/stage-worker/tests/test_stage_worker_contracts.cpp
 * @brief NDEBUG-safe contract & subprocess integration tests for `L3` `vv-stage-worker`.
 */
#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

#include <nlohmann/json.hpp>

#include "imgui_stage_hud.h"
#include "secure_memory.h"
#include "vsp_stream_transport.h"
#include "stage_preferences.h"
#include "stage_viewport.h"
#include "stage_peripheral_input.h"
#include "stage_microphone.h"
#include "stage_local_capture.h"
#include "stage_session_control.h"
#include "stage_decode_recovery.h"
#include "frame_budget.h"

#define VIBE_STAGE_CHECK(cond)                                                                       \
  do {                                                                                               \
    if (!(cond)) {                                                                                   \
      std::cerr << "[FAIL] " << __FILE__ << ":" << __LINE__ << " check failed: " << #cond << "\n";   \
      std::abort();                                                                                  \
    }                                                                                                \
  } while (false)

namespace {

#include "test_stage_gamepad_feedback.h"

  void check_session_control() {
    using Pipe = vibe::stage::StageSessionControl;
    using Action = Pipe::Action;
#if defined(_WIN32)
    HANDLE rx, tx;
    VIBE_STAGE_CHECK(CreatePipe(&rx, &tx, nullptr, 0));
    auto send_bytes = [&](const char *bytes, DWORD count) {
      DWORD sent = 0;
      VIBE_STAGE_CHECK(WriteFile(tx, bytes, count, &sent, nullptr) && sent == count);
    };
#else
    int descriptors[2];
    VIBE_STAGE_CHECK(::pipe(descriptors) == 0);
    const int rx = descriptors[0], tx = descriptors[1];
    auto send_bytes = [&](const char *bytes, size_t count) {
      VIBE_STAGE_CHECK(::write(tx, bytes, count) == static_cast<ssize_t>(count));
    };
#endif
    Pipe pipe(true, rx), disabled(false, rx);
    auto now = Pipe::Clock::now();
    auto next = [&] { return pipe.poll(now += std::chrono::milliseconds(80)); };
    VIBE_STAGE_CHECK(next() == Action::None);
    send_bytes("FF", 2);
    VIBE_STAGE_CHECK(disabled.poll(now) == Action::None);
    VIBE_STAGE_CHECK(next() == Action::Focus);
    VIBE_STAGE_CHECK(next() == Action::None);
    send_bytes("X", 1);
    VIBE_STAGE_CHECK(next() == Action::None);
    send_bytes("FQ", 2);
    VIBE_STAGE_CHECK(next() == Action::Quit);
#if defined(_WIN32)
    CloseHandle(tx);
#else
    ::close(tx);
#endif
    VIBE_STAGE_CHECK(next() == Action::Quit);
#if defined(_WIN32)
    CloseHandle(rx);
#else
    ::close(rx);
#endif
  }

  std::string run_worker_with_stdin_json(const nlohmann::json &launch_block, bool controlled = false) {
    const std::string tmp_in = "stage_pipe_in.tmp";
    const std::string tmp_out = "stage_pipe_out.tmp";
    {
      std::ofstream ofs(tmp_in, std::ios::binary);
      ofs << launch_block.dump();
      if (controlled) ofs << "\n";
    }
    // Note: Keep redirection targets unquoted (no spaces) so Windows `cmd.exe /c` never strips the
    // leading executable quote when the command string ends with a quote character!
    const std::string cmd =
      std::string("\"") + VIBE_STAGE_WORKER_BIN_PATH + "\"" +
      (controlled ? " --session-control" : "") + " --dry-run-handshake --frames 4 < " +
      tmp_in + " > " + tmp_out;
    const int sys_rc = std::system(cmd.c_str());
    (void) sys_rc;

    std::string out;
    {
      std::ifstream ifs(tmp_out, std::ios::binary);
      out.assign((std::istreambuf_iterator<char>(ifs)), std::istreambuf_iterator<char>());
    }
    std::remove(tmp_in.c_str());
    std::remove(tmp_out.c_str());
    return out;
  }

}  // namespace

int main() {
  using namespace vibe::stage;
  check_session_control();

  {
    using namespace std::chrono_literals;
    const auto now = std::chrono::steady_clock::time_point{};
    StageVideoRepair repair;
    repair.start(now);
    VIBE_STAGE_CHECK(repair.active() && repair.due(now));
    repair.start(now + 20ms);
    VIBE_STAGE_CHECK(!repair.due(now + 899ms));
    // Dropping the only IDR for missing its budget must leave a retry armed.
    vibe::video::FrameBudget budget(144);
    const auto first = budget.begin(now, repair.active());
    VIBE_STAGE_CHECK(!first.admits(now + 18ms) && first.allowance() == 5555us);
    budget.observe(first, now + 18ms);
    VIBE_STAGE_CHECK(repair.due(now + 900ms) && !repair.due(now + 901ms));
    const auto retry = budget.begin(now + 900ms, repair.active());
    VIBE_STAGE_CHECK(retry.admits(now + 918ms) && retry.allowance().count() * retry.fps <= 800000);
    repair.reset();
    VIBE_STAGE_CHECK(!repair.active() && !repair.due(now + 12s));
  }

  {
    const auto off = StagePreferences::parse(nlohmann::json{{"directTouch",false},
        {"gamepadInput",false},{"streamWarnings",false}});
    VIBE_STAGE_CHECK(!off.direct_touch && !off.gamepad_input && !off.stream_warnings);
    VIBE_STAGE_CHECK(StagePreferences{}.direct_touch && StagePreferences{}.gamepad_input);
#if defined(VIBE_WITH_VSP_QUIC_FFI) && defined(VIBE_HAS_SDL2)
    check_gamepad_feedback();
    VIBE_STAGE_CHECK(StagePeripheralInput::trigger(32767)==255 && StagePeripheralInput::trigger(-1)==0);
    VIBE_STAGE_CHECK(StagePeripheralInput::invert(INT16_MIN)==INT16_MAX);
    StageMicrophone::Samples pcm {};
    pcm[0] = 10000; pcm[1] = -10000;
    const auto voice = StageMicrophone::encode(pcm);
    uint16_t count = 0;
    VIBE_STAGE_CHECK(vibe::audio::is_vm_mulaw_envelope(voice, &count) && count == 480);
    VIBE_STAGE_CHECK(voice[6] == 255 && vibe::audio::mulaw_to_linear16(voice[4]) > 9000);
    VIBE_STAGE_CHECK(vibe::audio::mulaw_to_linear16(voice[5]) < -9000);
    StageMicrophone microphone;
    VIBE_STAGE_CHECK(!microphone.open(0) && !microphone.active());
    SDL_TouchFingerEvent f {};
    VibeCTouchContact point {};
    f.x = .5f; f.y = .5f;
    VIBE_STAGE_CHECK(StagePeripheralInput::project(f,1000,800,{0,100,1000,600},true,point));
    VIBE_STAGE_CHECK(point.norm_x==.5f && point.norm_y==.5f);
    f.y = .01f;
    VIBE_STAGE_CHECK(!StagePeripheralInput::project(f,1000,800,{0,100,1000,600},true,point));
    VIBE_STAGE_CHECK(StagePeripheralInput::project(f,1000,800,{0,100,1000,600},false,point));
    VIBE_STAGE_CHECK(point.norm_y==0.f);
#endif
  }

  // Fresh sessions opt in. A saved per-device choice always takes precedence.
  {
    VIBE_STAGE_CHECK(StagePreferences{}.auto_clipboard);
    VIBE_STAGE_CHECK(StagePreferences::parse(nlohmann::json::object()).auto_clipboard);
    const nlohmann::json opt_out = {{"autoSyncClipboard", false}};
    VIBE_STAGE_CHECK(!StagePreferences::parse(opt_out).auto_clipboard);
    StagePreferences privacy;
    nlohmann::json offer;
    privacy.privacy_screen = true;
    privacy.display = "physical";
    privacy.apply(offer, false, false);
    VIBE_STAGE_CHECK(offer.at("privacyScreen") == true && offer.at("virtualDisplayAsSecondary") == false);
    VIBE_STAGE_CHECK(offer.at("adjustPhysicalDisplay") == true && offer.at("requestVirtualDisplay") == false);
    privacy.secondary = true;
    privacy.apply(offer, false, false);
    VIBE_STAGE_CHECK(offer.at("virtualDisplayAsSecondary") == true && offer.at("adjustPhysicalDisplay") == false);
  }

  // 1. Secure memory zeroing contract
  {
    std::string secret = "deadbeefcafebabe0123456789abcdef";
    secure_zero_memory(secret.data(), secret.size());
    for (char c : secret) {
      VIBE_STAGE_CHECK(c == '\0');
    }
  }

  // 2. Zero-copy `VibeCSliceView` pointer identity & HDR10+ `VideoSidebandTlv` extraction (§5.3)
  {
    const std::array<uint8_t, 8> annex_b {0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21};
    const std::array<uint8_t, 5> hdr10plus_itu {0xB5, 0x00, 0x3C, 0x00, 0x01};
    const auto wire_frame = build_frame_with_hdr_sideband_tlv(
      annex_b,
      SidebandHdrKind::Hdr10PlusItuT35,
      1000U,
      400U,
      hdr10plus_itu
    );

    const uint8_t *captured_ptr = nullptr;
    std::size_t captured_len = 0;
    SidebandHdrKind captured_hdr_kind = SidebandHdrKind::None;
    uint16_t captured_cll = 0;
    std::size_t captured_dyn_len = 0;

    VspStreamTransport transport;
    transport.set_video_sinks(
      [&](const VibeCSliceView &view) -> int {
        captured_ptr = view.data;
        captured_len = view.len;
        return 0;
      },
      [&](const VideoSidebandMetadata &hdr) {
        captured_hdr_kind = hdr.kind;
        captured_cll = hdr.max_content_light_level_nits;
        captured_dyn_len = hdr.dynamic_payload.size();
      }
    );

    const int rc = transport.ingest_reassembled_frame_zero_copy(
      0U,
      42U,
      VSP_VIDEO_FLAG_KEYFRAME | VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT,
      0,
      wire_frame
    );
    VIBE_STAGE_CHECK(rc == 0);
    VIBE_STAGE_CHECK(captured_ptr == wire_frame.data());
    VIBE_STAGE_CHECK(captured_len == annex_b.size());
    VIBE_STAGE_CHECK(captured_hdr_kind == SidebandHdrKind::Hdr10PlusItuT35);
    VIBE_STAGE_CHECK(captured_cll == 1000U && captured_dyn_len == hdr10plus_itu.size());
    const auto submitted = transport.zero_copy_frames_submitted();
    transport.set_video_sinks({}, {});
    VIBE_STAGE_CHECK(transport.ingest_reassembled_frame_zero_copy(
      0U, 43U, VSP_VIDEO_FLAG_LTR_MARK, 0, wire_frame) == VIBE_ERR_EINVAL);
    VIBE_STAGE_CHECK(transport.zero_copy_frames_submitted() == submitted);

    const auto vui = VspStreamTransport::compute_zero_reorder_sps_vui(2U);
    VIBE_STAGE_CHECK(vui.num_reorder_frames == 0U && vui.max_dec_frame_buffering >= 2U);

    // Disconnected input guard & idle pump check
    VIBE_STAGE_CHECK(
      transport.send_pointer_key_wheel(0U, 1U, 10, -4, VSP_POINTER_MODE_CUMULATIVE_REL, 0, 0, 0U, false, false, 0U, 0U) ==
      VIBE_ERR_EINVAL
    );
    VIBE_STAGE_CHECK(transport.pump_live_video_and_telemetry_once() == 0);
  }

  // 3. Anti-Downgrade (`-403`) & Self-Loopback (`-409`) Circuit Breakers (§3.2, §5.4)
  {
    const std::string host_fp(64U, 'b');
    const std::string client_fp(64U, 'c');

    VspStreamTransport t;
    StageLaunchConfig self_cfg;
    self_cfg.target_endpoint = "127.0.0.1:47999";
    self_cfg.client_ed25519_pubkey_hex = host_fp;
    self_cfg.pinned_server_ed25519_hex = host_fp;
    const int self_rc = t.connect_preflight_and_start(self_cfg, false);
    VIBE_STAGE_CHECK(self_rc == VSP_CONNECT_ERR_SELF_LOOPBACK);

    StageLaunchConfig downgrade_cfg;
    downgrade_cfg.target_endpoint = "192.168.1.20:47989";
    downgrade_cfg.client_ed25519_pubkey_hex = client_fp;
    downgrade_cfg.pinned_server_ed25519_hex = host_fp;
    downgrade_cfg.target_supports_vsp1 = false;
    const int down_rc = t.connect_preflight_and_start(downgrade_cfg, false);
    VIBE_STAGE_CHECK(down_rc == VSP_CONNECT_ERR_SECURITY_PIN_REJECTED);

    StageLaunchConfig ok_cfg;
    ok_cfg.target_endpoint = "192.168.1.88:47999";
    ok_cfg.client_ed25519_pubkey_hex = client_fp;
    ok_cfg.pinned_server_ed25519_hex = host_fp;
    VIBE_STAGE_CHECK(t.connect_preflight_and_start(ok_cfg, false) == 0);
    VIBE_STAGE_CHECK(
      t.send_pointer_key_wheel(0U, 1U, 12, -3, VSP_POINTER_MODE_CUMULATIVE_REL, 120, 0, 1U, true, true, 1U, 0x41U) == 0
    );
  }

  // 4. `ImGuiStageHud` Dual-Theme (`imgui.md`), Multi-DPI Scaling & HDR 203-nit Calibration (§5.2)
  {
    ImGuiStageHud hud;
    hud.configure_flags(0x03U | kForbiddenImGuiViewportsEnableFlag);
    VIBE_STAGE_CHECK((hud.effective_config_flags() & kForbiddenImGuiViewportsEnableFlag) == 0U);

    const auto &dark_p = ImGuiStageHud::palette_for_mode(HudThemeMode::Dark);
    const auto &light_p = ImGuiStageHud::palette_for_mode(HudThemeMode::Light);
    VIBE_STAGE_CHECK(std::fabs(dark_p.window_bg.r - 0.043f) < 1e-3f && std::fabs(dark_p.window_bg.a - 0.95f) < 1e-3f);
    VIBE_STAGE_CHECK(std::fabs(dark_p.primary.r - 0.345f) < 1e-3f && std::fabs(dark_p.secondary.g - 0.816f) < 1e-3f);
    VIBE_STAGE_CHECK(std::fabs(light_p.window_bg.r - 1.000f) < 1e-3f && std::fabs(light_p.primary.b - 0.773f) < 1e-3f);

    VIBE_STAGE_CHECK(std::fabs(ImGuiStageHud::compute_recommended_dpi_scale(1920, 1080, 1.0f) - 1.0f) < 1e-2f);
    VIBE_STAGE_CHECK(std::fabs(ImGuiStageHud::compute_recommended_dpi_scale(3840, 2160, 1.25f) - 2.0f) < 1e-2f);
    hud.set_dpi_scale(ImGuiStageHud::compute_recommended_dpi_scale(3840, 2160, 1.5f));
    const auto m4k = hud.scaled_style_metrics(3840);
    VIBE_STAGE_CHECK(std::fabs(m4k.window_rounding - 24.0f) < 1e-2f);
    VIBE_STAGE_CHECK(std::fabs(m4k.effective_pill_width - 1792.0f) < 1e-1f);
    const auto mnarrow = hud.scaled_style_metrics(1024);
    VIBE_STAGE_CHECK(mnarrow.effective_pill_width <= 1024.0f - 60.0f);

    const auto idle_pass = hud.begin_and_record_same_swapchain_pass();
    VIBE_STAGE_CHECK(!idle_pass.gpu_pass_recorded && idle_pass.draw_call_count == 0U && idle_pass.vertex_count == 0U);
    VIBE_STAGE_CHECK(hud.zero_draw_fastpath_frames() == 1U);

    hud.set_swapchain_color_space(SwapChainColorSpace::HdrScRgbFp16, 203.0f);
    const auto scrgb = hud.transform_hud_color({1.0f, 1.0f, 1.0f, 1.0f});
    VIBE_STAGE_CHECK(std::fabs(scrgb.r - 2.5375f) < 1e-3f);
    // Pin the system palette for the absolute 203-nit reference values.
    VIBE_STAGE_CHECK(hud.theme_mode() == HudThemeMode::System);
    hud.set_system_palette(HudThemeMode::Dark);
    const auto dark_hdr_scrgb = hud.calibrated_active_theme();
    VIBE_STAGE_CHECK(dark_hdr_scrgb.window_bg.r > 0.007f && dark_hdr_scrgb.window_bg.r < 0.011f);
    VIBE_STAGE_CHECK(std::fabs(dark_hdr_scrgb.window_bg.a - 0.95f) < 1e-3f);

    hud.set_swapchain_color_space(SwapChainColorSpace::Hdr10Pq1010102, 203.0f);
    const auto pq = hud.transform_hud_color({1.0f, 1.0f, 1.0f, 1.0f});
    VIBE_STAGE_CHECK(pq.r > 0.575f && pq.r < 0.585f);
    const auto dark_hdr_pq = hud.calibrated_active_theme();
    VIBE_STAGE_CHECK(dark_hdr_pq.window_bg.r > 0.125f && dark_hdr_pq.window_bg.r < 0.155f);

    hud.set_dpi_scale(1.5f);
    const auto msplit = hud.scaled_style_metrics(800U);
    VIBE_STAGE_CHECK(msplit.effective_pill_width <= 800.0f && msplit.action_grid_columns == 2U);
    const auto mtiny = hud.scaled_style_metrics(240U);
    VIBE_STAGE_CHECK(mtiny.effective_pill_width <= 240.0f);

    hud.set_expanded(true, false);
    hud.advance_animation(0.100f);
    VIBE_STAGE_CHECK(hud.drawer_open_progress() > 0.80f && hud.drawer_open_progress() < 0.95f);
    hud.set_expanded(false, false);
    hud.advance_animation(0.200f);
    VIBE_STAGE_CHECK(hud.drawer_open_progress() == 0.0f);

    HudTelemetryModel alert_model {};
    alert_model.alert = HudAlertLevel::HighJitterOrFecActive;
    alert_model.active_fec_pct = 12U;
    hud.update_telemetry(alert_model);
    const auto alert_pass = hud.begin_and_record_same_swapchain_pass();
    VIBE_STAGE_CHECK(alert_pass.gpu_pass_recorded && alert_pass.alert_badge_visible);
    VIBE_STAGE_CHECK(alert_pass.alert_badge_text.find("FEC 12%") != std::string::npos);
    VIBE_STAGE_CHECK(hud.dismiss_alert_badge() == HudUserActionKind::DismissNetworkAlert);
    const auto dismissed_pass = hud.begin_and_record_same_swapchain_pass();
    VIBE_STAGE_CHECK(!dismissed_pass.gpu_pass_recorded && dismissed_pass.draw_call_count == 0U);

    alert_model.alert = HudAlertLevel::PrivilegeDesktopBlocked;
    hud.update_telemetry(alert_model);
    const auto uac_pass = hud.begin_and_record_same_swapchain_pass();
    VIBE_STAGE_CHECK(uac_pass.alert_badge_text.find("UAC") != std::string::npos);

    const auto act = hud.handle_hotkey(true, true, true, 'S');
    VIBE_STAGE_CHECK(act == HudUserActionKind::ToggleDrawer && hud.is_expanded());
    VIBE_STAGE_CHECK(hud.theme_mode() == HudThemeMode::System);
    VIBE_STAGE_CHECK(parse_theme("future") == HudThemeMode::System);
    for (auto mode : {HudThemeMode::System, HudThemeMode::Light, HudThemeMode::Dark}) {
      VIBE_STAGE_CHECK(parse_theme(theme_id(mode)) == mode);
    }
    hud.set_system_palette(HudThemeMode::Dark);
    VIBE_STAGE_CHECK(hud.resolved_theme() == HudThemeMode::Dark);
    hud.set_system_palette(HudThemeMode::Light);
    VIBE_STAGE_CHECK(hud.resolved_theme() == HudThemeMode::Light);
    VIBE_STAGE_CHECK(hud.toggle_theme_mode() == HudUserActionKind::ToggleThemeMode);
    hud.set_system_palette(HudThemeMode::Dark);
    VIBE_STAGE_CHECK(hud.resolved_theme() == HudThemeMode::Light);
    VIBE_STAGE_CHECK(hud.handle_hotkey(true, true, true, 'T') == HudUserActionKind::ToggleThemeMode);
    VIBE_STAGE_CHECK(hud.theme_mode() == HudThemeMode::Dark);
    VIBE_STAGE_CHECK(hud.toggle_theme_mode() == HudUserActionKind::ToggleThemeMode);
    VIBE_STAGE_CHECK(hud.theme_mode() == HudThemeMode::System);
    VIBE_STAGE_CHECK(hud.resolved_theme() == HudThemeMode::Dark);
    hud.set_theme_mode(HudThemeMode::Light);
    VIBE_STAGE_CHECK(hud.theme_mode() == HudThemeMode::Light);
    VIBE_STAGE_CHECK(hud.select_resolution_preset(HudResolutionPreset::Uhd4k) == HudUserActionKind::ReconfigureBitrateOrFps);
    VIBE_STAGE_CHECK(hud.select_fps_preset(HudFpsPreset::Hz240) == HudUserActionKind::ReconfigureBitrateOrFps);
    VIBE_STAGE_CHECK(hud.select_bitrate_preset(HudBitratePreset::Adaptive) == HudUserActionKind::ReconfigureBitrateOrFps);
    VIBE_STAGE_CHECK(hud.trigger_send_ctrl_alt_del() == HudUserActionKind::SendCtrlAltDel && hud.ctrl_alt_del_sent_count() == 1U);
    VIBE_STAGE_CHECK(hud.trigger_open_file_clipboard() == HudUserActionKind::OpenFileClipboardPanel && hud.consume_file_clipboard_request());
    VIBE_STAGE_CHECK(!hud.file_clipboard_panel_requested());

    const auto active_pass = hud.begin_and_record_same_swapchain_pass();
    VIBE_STAGE_CHECK(active_pass.gpu_pass_recorded && active_pass.draw_call_count == 1U);
    VIBE_STAGE_CHECK(active_pass.status_summary.find("3840x2160 @ 240Hz") != std::string::npos);
    VIBE_STAGE_CHECK(active_pass.status_summary.find(theme_label(HudThemeMode::Light)) != std::string::npos);
  }

  // 5. Subprocess One-Shot Pipe Handshake (`STAGE_READY` + `-409` Self-Loopback + `-403` Pin Reject)
  {
    const nlohmann::json valid_launch = {
      {"target_endpoint", "192.168.1.88:47999"},
      {"client_ed25519_pubkey_hex", std::string(64U, '1')},
      {"pinned_server_ed25519_hex", std::string(64U, '2')},
      {"width", 3840},
      {"height", 2160},
      {"fps_x100", 24000},
      {"enable_hdr10", true},
    };
    const auto out_ok = run_worker_with_stdin_json(valid_launch);
    VIBE_STAGE_CHECK(run_worker_with_stdin_json(valid_launch, true).find("\"STAGE_READY\"") != std::string::npos);
    VIBE_STAGE_CHECK(out_ok.find("\"STAGE_READY\"") != std::string::npos);
    VIBE_STAGE_CHECK(out_ok.find("\"zero_draw_fastpath_frames\":4") != std::string::npos);

    const std::string out_loop = run_worker_with_stdin_json({
      {"target_endpoint", "127.0.0.1:47999"},
      {"client_ed25519_pubkey_hex", std::string(64U, '9')},
      {"pinned_server_ed25519_hex", std::string(64U, '9')},
    });
    VIBE_STAGE_CHECK(out_loop.find("\"code\":-409") != std::string::npos);

    const std::string out_pin = run_worker_with_stdin_json({
      {"target_endpoint", "192.168.1.88:47999"},
      {"pinned_server_ed25519_hex", "bad_short_hex"},
    });
    VIBE_STAGE_CHECK(out_pin.find("\"code\":-403") != std::string::npos);
  }

  // 6. P2P Startup Diagnostics (`outcome == 5`, `strict_p2p_only`, UDP-blocked STUN, `STAGE_ABORT` JSON)
  {
    const std::string direct_only_status = R"({
      "strict_p2p_only": true,
      "last_rendezvous": {
        "outcome": 5,
        "race_us": 1450000,
        "stun_us": 31000,
        "mapped_rpc_us": 42000,
        "mapping_source": 2,
        "remote_candidates": 2,
        "handshake_us": null
      }
    })";
    const auto d_direct = parse_p2p_startup_diagnostic_from_pipe_status(direct_only_status, false);
    VIBE_STAGE_CHECK(d_direct.has_rendezvous && d_direct.outcome == 5U && d_direct.strict_p2p_only);
    VIBE_STAGE_CHECK(d_direct.stun_us == 31000U && d_direct.mapping_source == 2U && !d_direct.handshake_us.has_value());
    const auto abort_direct = build_stage_abort_json(VIBE_ERR_EINVAL, d_direct, "connect_failed");
    VIBE_STAGE_CHECK(abort_direct.at("reason") == "p2p_direct_only_failed");
    VIBE_STAGE_CHECK(abort_direct.at("p2p_startup").at("outcome") == 5U);
    VIBE_STAGE_CHECK(abort_direct.at("p2p_startup").at("strict_p2p_only") == true);

    const std::string udp_blocked_status = R"({
      "strict_p2p_only": true,
      "last_rendezvous": {
        "outcome": 5,
        "race_us": 1451000,
        "stun_us": 400000,
        "mapping_source": 0,
        "remote_candidates": 0
      }
    })";
    const auto d_udp = parse_p2p_startup_diagnostic_from_pipe_status(udp_blocked_status, false);
    const auto abort_udp = build_stage_abort_json(VSP_ERR_CONNECTION_TIMED_OUT, d_udp, "connection_timed_out");
    VIBE_STAGE_CHECK(abort_udp.at("reason") == "p2p_udp_blocked");
    VIBE_STAGE_CHECK(abort_udp.at("code") == VSP_ERR_CONNECTION_TIMED_OUT);
    VIBE_STAGE_CHECK(abort_udp.at("p2p_startup").at("mapping_source") == 0U);

    const std::string nat_failed_status = R"({
      "strict_p2p_only": false,
      "last_rendezvous": {
        "outcome": 5,
        "race_us": 1200000,
        "stun_us": 25000,
        "mapping_source": 2
      }
    })";
    const auto d_nat = parse_p2p_startup_diagnostic_from_pipe_status(nat_failed_status, false);
    VIBE_STAGE_CHECK(std::string_view(classify_p2p_abort_reason(VIBE_ERR_EINVAL, d_nat, "connect_failed")) == "p2p_nat_traversal_failed");

    // Existing security/privacy/host exit codes must never be overridden by P2P telemetry.
    VIBE_STAGE_CHECK(std::string_view(classify_p2p_abort_reason(VSP_CONNECT_ERR_SECURITY_PIN_REJECTED, d_direct, "connect_failed")) == "security_pin_rejected");
    VIBE_STAGE_CHECK(std::string_view(classify_p2p_abort_reason(VSP_CONNECT_ERR_SELF_LOOPBACK, d_direct, "connect_failed")) == "self_loopback_blocked");
    VIBE_STAGE_CHECK(std::string_view(classify_p2p_abort_reason(VSP_ERR_PRIVACY_UNAVAILABLE, d_direct, "connect_failed")) == "privacy_unavailable");
    VIBE_STAGE_CHECK(std::string_view(classify_p2p_abort_reason(VSP_ERR_HOST_DISCONNECTED, d_direct, "connect_failed")) == "host_disconnected");

    VIBE_STAGE_CHECK(std::string_view(classify_p2p_abort_reason(VSP_ERR_DISPLAY_UNAVAILABLE, d_direct, "presentation_failed")) == "display_unavailable");
    // Absent rendezvous falls back cleanly without p2p_startup payload.
    const auto d_empty = parse_p2p_startup_diagnostic_from_pipe_status("", false, VIBE_CONNECT_ERR_KIND_NONE);
    const auto abort_empty = build_stage_abort_json(VIBE_ERR_EINVAL, d_empty, "connect_failed");
    VIBE_STAGE_CHECK(abort_empty.at("reason") == "connect_failed" && !abort_empty.contains("p2p_startup"));
  }

  // 7. Viewport Zoom (`Fit`, `1:1`, `Stretch`, `50%–200%`), Minimap Pan & Local PNG/Recording Capture
  {
    const auto r_fit = compute_viewport_rect(1280, 720, 1920, 1080, {ViewportMode::Fit, 100, 0.5f, 0.5f});
    VIBE_STAGE_CHECK(r_fit.x == 0 && r_fit.y == 0 && r_fit.w == 1280 && r_fit.h == 720);
    VIBE_STAGE_CHECK(!needs_minimap(1280, 720, r_fit));

    const auto r_1to1 = compute_viewport_rect(1280, 720, 1920, 1080, {ViewportMode::Actual1to1, 100, 0.5f, 0.5f});
    VIBE_STAGE_CHECK(r_1to1.w == 1920 && r_1to1.h == 1080 && r_1to1.x == -320 && r_1to1.y == -180);
    VIBE_STAGE_CHECK(needs_minimap(1280, 720, r_1to1));

    const auto r_stretch = compute_viewport_rect(1280, 800, 1920, 1080, {ViewportMode::Stretch, 100, 0.5f, 0.5f});
    VIBE_STAGE_CHECK(r_stretch.x == 0 && r_stretch.y == 0 && r_stretch.w == 1280 && r_stretch.h == 800);

    const auto r_zoom150 = compute_viewport_rect(1280, 720, 1920, 1080, {ViewportMode::Custom, 150, 0.0f, 1.0f});
    VIBE_STAGE_CHECK(r_zoom150.w == 2880 && r_zoom150.h == 1620 && r_zoom150.x == 0 && r_zoom150.y == -900);

    // Pointer inverse-mapping at window center under centered 1:1 should map to ~32768, 32768
    int32_t abs_x = 0, abs_y = 0;
    map_window_to_remote_abs(640, 360, r_1to1, abs_x, abs_y);
    VIBE_STAGE_CHECK(abs_x >= 32760 && abs_x <= 32775 && abs_y >= 32760 && abs_y <= 32775);

    // Clipped video rects when zoomed larger than window
    ViewportRect c_src {}, c_dst {};
    VIBE_STAGE_CHECK(clip_video_rects(1280, 720, 1920, 1080, r_1to1, c_src, c_dst));
    VIBE_STAGE_CHECK(c_dst.x == 0 && c_dst.y == 0 && c_dst.w == 1280 && c_dst.h == 720);
    VIBE_STAGE_CHECK(c_src.x == 320 && c_src.y == 180 && c_src.w == 1280 && c_src.h == 720);

    const auto retina = compute_viewport_rect(1280, 720, 1920, 1080, {ViewportMode::Actual1to1}, 2.f);
    VIBE_STAGE_CHECK(retina.w == 960 && retina.h == 540 && retina.x == 160 && retina.y == 90);
    const auto legacy = StagePreferences::parse({{"stretchToFit", true}});
    VIBE_STAGE_CHECK(legacy.viewport.mode == ViewportMode::Stretch);
    const auto prefs = StagePreferences::parse({{"stretchToFit", true}, {"viewportMode", "custom"}, {"viewportZoomPercent", 220}});
    VIBE_STAGE_CHECK(prefs.stretch && prefs.viewport.mode == ViewportMode::Custom && prefs.viewport.zoom_percent == 200);

    // Minimap layout & click-to-pan
    const auto mm = compute_minimap_layout(1280, 720, r_1to1, 1.0f);
    VIBE_STAGE_CHECK(mm.box_w > 40.0f && mm.view_w > 10.0f && mm.view_w < mm.box_w);
    float pan_x = 0.5f, pan_y = 0.5f;
    minimap_click_to_pan(mm.box_x, mm.box_y, mm, pan_x, pan_y);
    VIBE_STAGE_CHECK(pan_x <= 0.01f && pan_y <= 0.01f);
    minimap_click_to_pan(mm.box_x + mm.box_w, mm.box_y + mm.box_h, mm, pan_x, pan_y);
    VIBE_STAGE_CHECK(pan_x >= 0.99f && pan_y >= 0.99f);
    // An isolated capture directory that this test created exclusively.
    const auto tmp_dir = std::filesystem::temp_directory_path() / ("vv_stage_png_" +
        std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    VIBE_STAGE_CHECK(std::filesystem::create_directory(tmp_dir));
    const auto png_path = tmp_dir / "shot_test.png";
    const auto utf8 = [](const auto &path) {
      const auto bytes = path.u8string();
      return std::string(reinterpret_cast<const char *>(bytes.data()), bytes.size());
    };

    DecodedVideoSurface surf {};
    surf.format = DecodedSurfaceFormat::Yuv420p;
    surf.width = 64;
    surf.height = 36;
    surf.y_stride = 64;
    surf.u_stride = 32;
    surf.v_stride = 32;
    surf.y_plane.assign(64 * 36, 180u);
    surf.u_plane.assign(32 * 18, 96u);
    surf.v_plane.assign(32 * 18, 160u);

    {
      StageLocalCapture cap;
      VIBE_STAGE_CHECK(cap.enqueue_screenshot(surf, utf8(tmp_dir), utf8(png_path)));
      cap.flush();
      // Repeated UI requests must not truncate an earlier screenshot, even
      // when its completion notice is still pending.
      surf.y_plane[0] = 0;
      VIBE_STAGE_CHECK(cap.enqueue_screenshot(surf, utf8(tmp_dir), utf8(png_path)));
      cap.flush();
      const auto result = cap.take_notice();
      VIBE_STAGE_CHECK(result.kind == CaptureNotice::Kind::ScreenshotSaved && result.path == utf8(png_path));
      VIBE_STAGE_CHECK(cap.take_notice().kind == CaptureNotice::Kind::ScreenshotFailed);
      VIBE_STAGE_CHECK(cap.take_notice().kind == CaptureNotice::Kind::None);
      surf.y_plane.clear();
      VIBE_STAGE_CHECK(!cap.enqueue_screenshot(surf, utf8(tmp_dir)));
    }
    {
      std::ifstream png_in(png_path, std::ios::binary);
      VIBE_STAGE_CHECK(png_in.good());
      std::vector<uint8_t> png_bytes((std::istreambuf_iterator<char>(png_in)), std::istreambuf_iterator<char>());
      VIBE_STAGE_CHECK(png_bytes.size() > 64u);
      VIBE_STAGE_CHECK(png_bytes[0] == 0x89u && png_bytes[1] == 'P' && png_bytes[2] == 'N' && png_bytes[3] == 'G');
    }
    VIBE_STAGE_CHECK(std::filesystem::remove(png_path));
    {
      // The exported PNG must restore the logical size of a fixed-center
      // projection. Also cover the interleaved NV12 chroma path.
      surf.format = DecodedSurfaceFormat::Nv12;
      surf.width = surf.y_stride = surf.u_stride = 224;
      surf.height = 168;
      surf.logical_width = 320;
      surf.logical_height = 240;
      surf.y_plane.assign(224 * 168, 180);
      surf.u_plane.assign(224 * 84, 128);
      surf.v_plane.clear();
      StageLocalCapture cap;
      VIBE_STAGE_CHECK(cap.enqueue_screenshot(surf, utf8(tmp_dir), utf8(png_path)));
      cap.flush();
      VIBE_STAGE_CHECK(cap.take_notice().kind == CaptureNotice::Kind::ScreenshotSaved);
      std::ifstream png(png_path, std::ios::binary);
      unsigned char header[24] {};
      VIBE_STAGE_CHECK(png.read(reinterpret_cast<char *>(header), sizeof(header)));
      VIBE_STAGE_CHECK(header[18] == 1 && header[19] == 64 && header[22] == 0 && header[23] == 240);
    }
    VIBE_STAGE_CHECK(std::filesystem::remove(png_path));
    VIBE_STAGE_CHECK(std::filesystem::remove(tmp_dir));
  }

  std::cout << "[PASS] test_stage_worker_contracts: all L3 Qt-free stage invariants verified.\n";
  return 0;
}
