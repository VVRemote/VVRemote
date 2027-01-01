/**
 * @file tests/unit/test_vibe_vsp1_e2e.cpp
 * @brief Comprehensive C++23 end-to-end verification of Vibepollo VSP/1 v1.2 (Route A+ Zero-Smell Capability Pipe,
 *        Phase-2 `[P0-1]` Process Hardening & `[P1-2]` Explicit `VSP_MIC_FLAG_CODEC_G711_VM = 0x10` Discrimination):
 *        - Route A+ Zero-NIC / Zero-Whitelist `PeerPipeConfig` JSON AST Compiler + Anti-Loopback Sanitization
 *        - Thin RAII `DesktopIdleGate` + `RoiQpMapBuilder` + `SpsVuiLowLatencyParams` (`num_reorder_frames = 0`)
 *        - MITM-Immune `vsp://pair?host=...&fp=<64-hex>&token=<128b>` Enrollment URI + 0-RTT disabled 1-RTT Ed25519
 *        - Client Real Android `camelCase` `VibeMediaCapCatalog` JSON Injection (`vibe_client_connect_and_launch_with_catalog`)
 *        - Dynamic 2-Slot Ping-Pong Hardware LTR (`pinned`-slot protected!) + 80M->15M VibeGCC Cliff
 *        - 3-Tier `ReconfigureSessionEx`, `RelayCircuitBreaker`, Cumulative Mouse & Canonical `host_pacer_hold_us` Timing Probe
 *        - `[P1-2]` Explicit `VSP_MIC_FLAG_CODEC_G711_VM (0x10)` G.711 mu-law vs `164 B` `[0x56, 0x4D, ...]` Opus TOC Collision Test!
 */
#ifdef NDEBUG
  #undef NDEBUG
#endif
#include <atomic>
#include <cassert>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include "../../src/config_easytier.h"
#include "../../src/easytier/easytier_ffi.h"
#include "../../src/easytier/easytier_runtime.h"
#include "../../src/easytier/peer_pipe_config_ast.h"
#include "../../src/vsp_network_policy.h"
#include "../../src/vibe_abr/vibe_roi_qp_map.h"
#include "../../src/vibe_abr/vibe_target_abr.h"
#include "../../src/vibe_quic/vibe_quic_runtime.h"
#include "../../src/platform/windows/win32_desktop_uipi.h"
#include "../../src/platform/windows/win32_input_builder.h"
#include "../../src/platform/windows/winlogon_broker_protocol.h"
#include "../../src/vibe_telemetry/vibe_e2e_observability.h"
#include "../../src/cbs_sps_policy.h"
#include "../../src/platform/windows/service_startup_watchdog.h"
#include "../../src/vsp_host_coordinator.h"
#include "test_vsp_display_input.h"

// The coordinator's display counters span every start/stop in this process.
// Check the disconnect edge itself, before stop() can force a teardown.
static void assert_graceful_display_release(const vibe::vdd::VddLifecycleSnapshot &before,
                                            const vibe::vdd::VddLifecycleSnapshot &after) {
  assert(before.phase == vibe::vdd::VddSessionPhase::ActiveStreaming && before.virtual_display_allocated);
  assert(after.phase == vibe::vdd::VddSessionPhase::Idle && !after.virtual_display_allocated);
  assert(after.graceful_instant_releases == before.graceful_instant_releases + 1U);
  assert(after.grace_hold_entries == before.grace_hold_entries && after.grace_deadline_us == 0U);
  assert(after.grace_timeout_releases == before.grace_timeout_releases);
}

int main() {
  using namespace std::chrono_literals;
  test_vsp_display_input();

  // === Part 1: Route A+ Zero-Concatenation `PeerPipeConfig` JSON Compiler & Legacy Key Migration ===
  {
    config::reset_easytier_vsp_defaults();
    static_assert(vibe::policy::kDefaultVspQuicUdpPort == 47999U);
    static_assert(vibe::policy::kDefaultEasyTierListenerPort == 11010U);
    static_assert(!vibe::policy::kDefaultVspWireE2eTimestamps);
    assert(config::easytier_vsp.vsp_quic_port == static_cast<int>(vibe::policy::kDefaultVspQuicUdpPort));
    assert(config::easytier_vsp.easytier_listener_port == static_cast<int>(vibe::policy::kDefaultEasyTierListenerPort));
    std::unordered_map<std::string, std::string> vars = {
      {"easytier_enabled", "false"},
      {"easytier_network_name", "artemis-vibe-mesh-\"quoted\""},
      {"easytier_network_secret", "s3cr3t\\key\nline2"},
      {"easytier_peers", "tcp://public.easytier.top:11010, tcp://127.0.0.1:11010, udp://[::ffff:127.0.0.1]:11010, udp://[64:ff9b::7f00:1]:11010"},
      {"vsp_quic_port", "47999"},
      {"easytier_mode", "driverless"},
      {"easytier_ipv4", "10.144.144.1/24"},
      {"easytier_restrict_ports", "true"},
      {"easytier_enable_kcp_proxy", "true"},
    };
    config::apply_easytier_vsp_vars(vars, "Studio-RX7900XT", 47989);
    assert(vars.empty());
    assert(!vibe::coordinator::VspHostCoordinator::instance().can_capture_system_desktop());
    assert(!vibe::coordinator::VspHostCoordinator::instance().can_inject_winlogon_secure_desktop());

    auto host_cfg = config::build_easytier_host_config("Studio-RX7900XT", 47989);
    host_cfg.enabled = true;

    std::string err;
    std::size_t stripped_loops = 0;
    auto json_opt = vibe::easytier::EasyTierPipeSpecCompiler::compile_pipe_json(host_cfg, &err, &stripped_loops);
    assert(json_opt.has_value() && err.empty());
    assert(stripped_loops == 3);
    const std::string &pipe_json = *json_opt;

    assert(pipe_json.find("\"need_p2p\":true") != std::string::npos);
    static_assert(!vibe::policy::kDefaultEasyTierEnableUpnp);
    assert(pipe_json.find("\"enable_upnp\":false") != std::string::npos);
    assert(pipe_json.find("\"sym_hole_punching\":true") != std::string::npos);
    assert(pipe_json.find("127.0.0.1") == std::string::npos);
    assert(pipe_json.find("use_smoltcp") == std::string::npos);
    assert(pipe_json.find("tcp_whitelist") == std::string::npos);
    assert(pipe_json.find("port_forward") == std::string::npos);

    assert(
      vibe::easytier::EasyTierHostRuntime::parse_min_route_cost_from_json(
        R"({"routes":[{"ipv4":"10.144.144.2","cost":2},{"ipv4":"10.144.144.3","cost":3}]})"
      ) == 2
    );
    assert(
      vibe::easytier::EasyTierHostRuntime::parse_min_route_cost_from_json(
        R"({"instance":{"routes":[{"ipv4":"10.144.144.2","cost":1}]}})"
      ) == 1
    );

#ifdef VIBE_WITH_EASYTIER_FFI
    assert(init_native_diagnostics(1) == 0);
    assert(easytier_pipe_validate_json(pipe_json.c_str()) == 0);
    assert(patch_port_forwards("vibepollo-host", "[]") == -2);
#endif
  }

  // === Part 2: Unified Rust `DesktopIdleGate` (Tail-ACK 0-FPS), `RoiQpMapBuilder` & SPS VUI (`num_reorder_frames = 0`) ===
  {
    vibe::abr::DesktopIdleGate idle_gate(2, 65000ULL);
    const vibe::abr::DirtyRect code_editor_rect {120, 80, 960, 640};
    auto p1 = idle_gate.evaluate_present(std::span(&code_editor_rect, 1));
    assert(p1.should_encode_frame && !p1.woke_from_idle);

    std::vector<vibe::abr::DirtyRect> empty_rects;
    assert(!idle_gate.evaluate_present(empty_rects, false, false, 0).entered_idle_sleep);
    assert(!idle_gate.evaluate_present(empty_rects, false, false, 0).entered_idle_sleep);
    assert(!idle_gate.is_sleeping());

    auto sleep_out = idle_gate.evaluate_present(empty_rects, false, true, 1);
    assert(!sleep_out.should_encode_frame && sleep_out.entered_idle_sleep && idle_gate.is_sleeping());

    auto wake_out = idle_gate.evaluate_present(std::span(&code_editor_rect, 1));
    assert(wake_out.should_encode_frame && wake_out.woke_from_idle);
    assert(wake_out.extra_video_flags == VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE);

    auto qp_grid = vibe::abr::RoiQpMapBuilder::build_delta_qp_grid(
      1920, 1080, 2, 320, 320, true, std::span(&code_editor_rect, 1)
    );
    const uint32_t cols = 1920 / 32;
    assert(qp_grid[10 * cols + 10] == -6);
    assert(qp_grid[18 * cols + 25] == -4);
    assert(qp_grid[32 * cols + 58] == +2);

    auto vui = vibe::abr::RoiQpMapBuilder::compute_sps_vui_low_latency(2);
    assert(vui.num_reorder_frames == 0 && vui.max_dec_frame_buffering == 3);
  }

  // === Part 3: VSP/1 v1.2 Single-UDP-Port QUIC Full-Stack E2E Test ===
  char *client_pub_raw = nullptr;
  char *client_pkcs8_raw = nullptr;
  uint64_t client_id = vibe_identity_generate_or_load(
    "artemis-pixel9pro",
    nullptr,
    &client_pub_raw,
    &client_pkcs8_raw
  );
  assert(client_id != 0 && client_pub_raw != nullptr && client_pkcs8_raw != nullptr);
  vibe_free_string(client_pub_raw);
  vibe_free_string(client_pkcs8_raw);

  std::error_code tmp_ec;
  auto tmp_dir = std::filesystem::temp_directory_path(tmp_ec);
  if (tmp_ec || tmp_dir.empty()) {
    tmp_dir = std::filesystem::current_path();
  }
  const std::string tmp_id_file = (tmp_dir / "test_vibepollo_vsp_ed25519_identity.hex").string();
  std::remove(tmp_id_file.c_str());

  vibe::quic::VspServerConfig cfg;
  cfg.bind_address = "127.0.0.1:0";
  cfg.host_name = "Vibepollo-C23-v12";
  cfg.identity_pkcs8_path = tmp_id_file;
  cfg.default_target_max_bitrate_kbps = 80000;
  cfg.default_min_floor_bitrate_kbps = 4000;
  cfg.default_fps_x100 = 12000;

  std::string first_boot_pubkey;
  {
    vibe::quic::VspServerRuntime boot1(cfg);
    assert(boot1.start());
    first_boot_pubkey = boot1.host_ed25519_pubkey_hex();
    assert(first_boot_pubkey.size() == 64);
    boot1.stop();
  }

  vibe::quic::VspServerRuntime server(cfg);
  // This synthetic sender explicitly models an encoder with LTR slots.
  assert(server.start(/*encoder_manages_ltr_slots=*/true));
  assert(server.host_ed25519_pubkey_hex() == first_boot_pubkey &&
         "Persisted PKCS#8 Ed25519 host identity MUST survive VspServerRuntime restart!");
  std::remove(tmp_id_file.c_str());
  const std::string server_addr = "127.0.0.1:" + std::to_string(server.bound_port());

  auto enroll_uri = server.arm_one_time_enrollment_uri(server_addr);
  assert(enroll_uri.has_value() && enroll_uri->find("vsp://pair?") == 0);
  char *pinned_srv_hex_raw = nullptr;
  assert(
    vibe_client_pair_enrollment_uri(
      enroll_uri->c_str(),
      client_id,
      "artemis-pixel9pro-uuid",
      &pinned_srv_hex_raw
    ) == 0
  );
  assert(pinned_srv_hex_raw != nullptr);
  assert(std::string(pinned_srv_hex_raw) == server.host_ed25519_pubkey_hex());
  vibe_free_string(pinned_srv_hex_raw);

  const char *android_catalog_json = R"({
    "maxLtrSlots": 2,
    "supportsHdr10Static": true,
    "supportsZeroCopyGpuUpscale": true,
    "supportsDuplexMicOpus": true,
    "requestMicUplink": true,
    "hasHardwareAec": true,
    "supportsMultichannelSpatializerBed": true,
    "videoProfiles": [
      {"codec": 2, "bitDepth": 10, "chromaSubsampling": 3, "colorTransfer": 2, "maxWidth": 3840, "maxHeight": 2160, "maxFpsX100": 12000, "hardwareAccelerated": true, "lowLatencyFeature": true},
      {"codec": 2, "bitDepth": 10, "chromaSubsampling": 1, "colorTransfer": 2, "maxWidth": 3840, "maxHeight": 2160, "maxFpsX100": 12000, "hardwareAccelerated": true, "lowLatencyFeature": true}
    ]
  })";
  uint32_t initial_kbps = 0;
  uint64_t client_session = vibe_client_connect_and_launch_with_catalog(
    server_addr.c_str(),
    client_id,
    server.host_ed25519_pubkey_hex().c_str(),
    2,
    2560,
    1440,
    12000,
    80000,
    android_catalog_json,
    &initial_kbps
  );
  assert(client_session != 0 && initial_kbps >= 50000);

  const uint8_t sample_nal[] = {0x00, 0x00, 0x00, 0x01, 0x26, 0x88};
  server.update_peer_route_cost(2);
  assert(server.send_video_datagram_shard(1, 0, 1, 0x03, true, sample_nal, sizeof(sample_nal), nullptr) < 0);
  assert(server.relay_dropped_video_shards() == 1);

  uint32_t eff_relay_cap = 0;
  assert(vibe_client_set_relay_policy(client_session, 1, 12000, &eff_relay_cap) == 0);
  assert(eff_relay_cap == 12000);
  assert(server.send_video_datagram_shard(2, 0, 1, 0x03, true, sample_nal, sizeof(sample_nal), nullptr) >= 0);
  server.update_peer_route_cost(0);

  // Verify `0-FPS` Desktop Idle + Standalone `DGRAM_TIMING_PROBE (0x08)` with canonical `host_pacer_hold_us`:
  server.set_desktop_idle(true);
  server.set_desktop_idle(false);
  assert(!server.is_wire_observability_enabled());
  VibeCE2eDiagnostic diag {};
  assert(vibe_client_analyze_e2e_frame(client_session, 0, 3, 300, 1500, 8333, &diag) == 0);

  assert(vibe_client_set_observability(client_session, 1, 1) == 0);
  server.tick(50000);
  assert(server.is_wire_observability_enabled());
  vibe::telemetry::HostFrameStageTimings hot_timings {1100, 350, 15200, 200, true};
  assert(server.send_video_datagram_shard(3, 0, 1, 0x02, false, sample_nal, sizeof(sample_nal), &hot_timings) >= 0);
  std::this_thread::sleep_for(50ms);
  assert(vibe_client_analyze_e2e_frame(client_session, 0, 3, 300, 1500, 8333, &diag) == 1);
  assert(diag.frame_id == 3 && diag.host_encode_dur_us == 15200 &&
         diag.host_pacer_hold_us == 200 && diag.bottleneck_origin == 2);

  // Verify Strict `downlink_audio_seq` Isolation + Duplex Mic AEC:
  const uint8_t opus_pkt[] = {0xF8, 0xFF, 0xFE, 0x11};
  const int64_t ref_audio_seq = server.send_spatial_audio_frame(0x00FF, 9200, 5000, 0, 0, false, opus_pkt, sizeof(opus_pkt));
  assert(ref_audio_seq == 1);
  assert(
    vibe_client_send_uplink_mic(
      client_session,
      1,
      0,
      static_cast<uint32_t>(ref_audio_seq),
      2800,
      opus_pkt,
      sizeof(opus_pkt)
    ) == 0
  );

  uint32_t tier = 0;
  assert(vibe_client_reconfigure_session_ex(client_session, 0, 2560, 1440, 6000, 0, 1, 3, 175, 50000, 2, &tier) == 1 && tier == 1);
  assert(vibe_client_reconfigure_session_ex(client_session, 0, 1440, 2560, 12000, 0, 1, 3, 225, 70000, 1, &tier) == 2 && tier == 2);
  assert(vibe_client_reconfigure_session_ex(client_session, 0, 3840, 2160, 12000, 2, 0, 1, 150, 90000, 5, &tier) == 3 && tier == 3);

  assert(vibe_client_send_pointer_and_key(client_session, 0, 1, 500, 400, 0, 1, 1, 0x57) == 0);
  assert(vibe_client_send_pointer_and_key(client_session, 0, 3, 590, 355, 0, 0, 2, 0x57) == 0);
  assert(vibe_client_send_key_all_up_sync(client_session, 0, 1) == 0);
  assert(vibe_client_send_ime_commit(client_session, "Vibepollo VSP/1 v1.2 路线 A+ 全链路验证通过") == 0);
  std::this_thread::sleep_for(60ms);

  auto ptr_delta = server.latest_pointer_delta();
  assert(ptr_delta.first == 90 && ptr_delta.second == -45);

  std::string received_ime;
  std::vector<VibeCUplinkMicInfo> received_mics;
  server.tick(
    120000,
    [&](const std::string &utf8) { received_ime = utf8; },
    [&](const VibeCUplinkMicInfo &mic) { received_mics.push_back(mic); }
  );
  assert(received_ime == "Vibepollo VSP/1 v1.2 路线 A+ 全链路验证通过");
  assert(received_mics.size() == 1 && received_mics[0].matched_downlink_ref_seq == 1);

  {
    std::vector<uint8_t> big_frame(4096, 0xA5);
    big_frame[0] = 0x00; big_frame[1] = 0x00; big_frame[2] = 0x00; big_frame[3] = 0x01; big_frame[4] = 0x26;
    vibe::telemetry::HostFrameStageTimings pkt_timings {500, 100, 2200, 50, true};
    int shards = server.send_video_frame_packetized_ex(
      0, 101, VSP_VIDEO_FLAG_KEYFRAME | VSP_VIDEO_FLAG_END_OF_FRAME | VSP_VIDEO_FLAG_LTR_MARK,
      std::optional<uint8_t>(1), 20, 2, big_frame.data(), big_frame.size(), &pkt_timings
    );
    assert(shards >= 4);

    uint8_t rx_track = 99, rx_flags = 0;
    uint32_t rx_fid = 0;
    int8_t rx_ltr = -1;
    std::vector<uint8_t> rx_buf(8192);
    std::ptrdiff_t got = 0;
    // Use the same event as the player. At 120 Hz a decoder-ready frame
    // expires after 25 ms, so coarse scheduler sleeps can miss it entirely.
    const auto deadline = std::chrono::steady_clock::now() + 200ms;
    do {
      got = vibe_client_pop_video_frame(client_session, &rx_track, &rx_fid, &rx_flags, &rx_ltr, rx_buf.data(), rx_buf.size());
      if (got < 0 || (got > 0 && rx_fid == 101)) break;
      if (!got && vibe_client_wait_video(client_session, 5) < 0) break;
    } while (std::chrono::steady_clock::now() < deadline);
    if (got != static_cast<std::ptrdiff_t>(big_frame.size()) || rx_fid != 101) {
      VibeDeliveryMetrics delivery {};
      VibeCE2eDiagnostic timing {};
      (void) vibe_client_live_delivery(client_session, &timing, &delivery);
      std::cerr << "Video delivery failed, bytes=" << got << " last=" << rx_fid
                << " drops=" << delivery.receive_drops << " repairs=" << delivery.stale_repairs
                << " max_queue_us=" << delivery.max_queue_us << '\n';
    }
    assert(got == static_cast<std::ptrdiff_t>(big_frame.size()));
    assert(rx_track == 0 && rx_fid == 101 && rx_ltr >= 0 && std::memcmp(rx_buf.data(), big_frame.data(), big_frame.size()) == 0);
    assert(vibe_client_confirm_ltr_decoded(client_session, 0, static_cast<uint8_t>((rx_ltr + 1) & 1), 101) != 0);
    assert(vibe_client_confirm_ltr_decoded(client_session, 0, static_cast<uint8_t>(rx_ltr), 101) == 0);

    VibeCTouchFrameInfo tf_in {0, 77, 123456ULL, 2, 0};
    VibeCTouchContact bad_contacts[1] {{5, 1, 0, 0.25f, 0.75f, 0.8f, 0, 0, 0, 0}};
    VibeCTouchFrameInfo tf_bad {0, 76, 123455ULL, 1, 0};
    assert(vibe_client_send_touch_frame(client_session, &tf_bad, bad_contacts, 1) < 0);
    VibeCTouchContact contacts[2] {
      {5, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_PHASE_DOWN, 0.25f, 0.75f, 0.8f, -12, 15, 90, 2},
      {37, VSP_TOUCH_TOOL_PEN_STYLUS, VSP_TOUCH_PHASE_HOVER_LEAVE, 0.50f, 0.50f, 0.9f, 5, -8, 180, 1}
    };
    assert(vibe_client_send_touch_frame(client_session, &tf_in, contacts, 2) == 0);

    std::optional<vibe::quic::TouchFramePacket> tf_out;
    for (int i = 0; i < 40 && !tf_out.has_value(); ++i) {
      std::this_thread::sleep_for(5ms);
      tf_out = server.pop_touch_frame();
    }
    assert(tf_out.has_value() && tf_out->info.frame_seq == 77 && tf_out->contacts.size() == 2);
    assert(tf_out->contacts[0].pointer_id == 5 && tf_out->contacts[0].tilt_x_deg == -12 && tf_out->contacts[0].barrel_buttons == 2);
    assert(tf_out->contacts[1].pointer_id == 37 && tf_out->contacts[1].tool_type == 2 && tf_out->contacts[1].twist_deg == 180);

    std::optional<vibe::quic::KeyStateSyncPacket> ks_out = server.pop_key_sync();
    assert(ks_out.has_value() && ks_out->meta.sync_seq == 1 && ks_out->meta.all_keys_up == 1);

    while (server.pop_input_event().has_value()) {}
    assert(vibe_client_send_pointer_key_and_wheel(client_session, 0, 10, 590, 355, 0, 0, 0, 0, 0, 0, 0, 0) == 0);
    assert(vibe_client_send_pointer_key_and_wheel(client_session, 0, 11, 610, 365, 0, 120, 0, 0, 0, 0, 0, 0) == 0);
    assert(vibe_client_send_pointer_key_and_wheel(client_session, 0, 12, 610, 365, 0, 0, 0, 1, 0, 0, 0, 0) == 0);
    assert(vibe_client_send_pointer_key_and_wheel(client_session, 0, 13, 640, 385, 0, 0, 0, 1, 0, 0, 0, 0) == 0);
    std::this_thread::sleep_for(40ms);
    int total_wheel = 0, dx_before_click = 0, dx_after_click = 0;
    bool saw_click = false;
    while (auto ev = server.pop_input_event()) {
      total_wheel += ev->wheel_v_120;
      if (ev->button_flags & 1U) {
        if (!saw_click) saw_click = true;
        else dx_after_click += ev->dx_or_abs_x;
      } else if (!saw_click) {
        dx_before_click += ev->dx_or_abs_x;
      }
    }
    assert(total_wheel == 0 && saw_click && dx_before_click == 20 && dx_after_click == 30);
  }

  // Verify 2-Slot Ping-Pong LTR (`pinned`-slot protected!) + VibeGCC 80M -> 15M Cliff:
  uint64_t gcc = vibe_gcc_create(80000, 4000, 12000, 0);
  assert(vibe_gcc_mark_server_ltr(gcc, 10) == 0);
  assert(vibe_gcc_mark_server_ltr(gcc, 20) == 1);

  vibe::abr::TargetAbrCoordinator coord(80000, 4000, 12000);
  uint64_t send_us = 100000;
  uint64_t recv_us = 2100000;
  VibeCAbrDecision dec {};
  for (uint32_t seq = 1; seq <= 25; ++seq) {
    assert(vibe_gcc_step_burst(gcc, seq, send_us, recv_us, 2500, 2500, 8, 24000, 0, 0, 1, 20, &dec) == 0);
    send_us += 20000;
    recv_us += 20000;
    coord.evaluate(dec, recv_us);
  }
  assert(coord.applied_bitrate_kbps() >= 76000);
  assert(vibe_gcc_mark_server_ltr(gcc, 30) == 0);
  assert(vibe_gcc_mark_server_ltr(gcc, 40) == 0);

  vibe::abr::EncoderReconfigureDirective cliff_dir {};
  for (uint32_t seq = 26; seq <= 32; ++seq) {
    const uint16_t lost = (seq == 32) ? 2 : 0;
    assert(vibe_gcc_step_burst(gcc, seq, send_us, recv_us, 2500, 9500, 8, 17800, lost, 0, 1, 20, &dec) == 0);
    send_us += 20000;
    recv_us += 76000;
    auto d = coord.evaluate(dec, recv_us);
    if (d.update_bitrate || d.recovery_kind != vibe::abr::RecoveryDirectiveKind::None) {
      cliff_dir = d;
    }
  }
  assert(coord.applied_bitrate_kbps() <= 18500);
  assert(cliff_dir.recovery_kind == vibe::abr::RecoveryDirectiveKind::LtrDirectedPFrame);
  assert(cliff_dir.repair_ltr_slot == 1 && cliff_dir.repair_ltr_frame_id == 20);

  vibe_gcc_destroy(gcc);

  // === Part 4: Privilege-Separated Windows Secure Desktop (UAC/Winlogon) & Phase-2 `[P0-1]` SDDL Invariants ===
  {
    uint64_t raw_ig = vibe_idle_gate_create(50000ULL);
    assert(vibe_idle_gate_notify_emitted(raw_ig, 7, 1) == 0);
    VibeCIdleGateDecision ig_dec {};
    uint8_t priv_kind = 0;
    assert(
      vibe_idle_gate_step_with_capture_health(
        raw_ig, 300000ULL, 0, 15000ULL, 1, 7, 0, 1, 0,
        1U /*AccessLostSecureDesktop*/, &priv_kind, &ig_dec
      ) == 0
    );
    assert(ig_dec.phase == 0 && priv_kind == 1);
    vibe_idle_gate_destroy(raw_ig);

    static_assert(platf::winlogon_broker::kBrokerWireVersion == 3);
    static_assert(platf::winlogon_broker::kMaxInputBatchRecords == 64);
    static_assert(platf::win32_uipi::pid_cache_slot_index(228) != platf::win32_uipi::pid_cache_slot_index(100));

    using namespace platf::winlogon_broker;
    assert(verify_service_sddl_invariants(kInteractiveStartOnlyServiceSddlUtf8));
    assert(verify_anti_same_uid_process_sddl_invariants(kAntiSameUidInjectionProcessSddlUtf8));
    assert(!vibe::coordinator::can_view_system_desktop(false, 0xFFU));
    assert(vibe::coordinator::can_view_system_desktop(true, VSP_PERM_LAUNCH));
    assert(!vibe::coordinator::can_control_system_desktop(true, VSP_PERM_LAUNCH));
    assert(vibe::coordinator::can_control_system_desktop(true, VSP_PERM_ALL_DEFAULT));

    constexpr uint32_t kMed = 0x2000U;
    constexpr uint32_t kHigh = 0x3000U;
    assert(!would_uipi_block_sender(kMed, false, false, {kMed, false}, {kMed, false}));
    assert(would_uipi_block_sender(kMed, false, false, {kMed, false}, {kHigh, false}));
    assert(would_uipi_block_sender(kMed, false, false, {kMed, true}, {kMed, false}));
    assert(would_uipi_block_sender(kMed, false, false, {kHigh, false}, {kMed, false}));
    assert(would_uipi_block_sender(kMed, false, true, {kMed, false}, {kMed, false}));

    BrokerRequestPacket mouse_req {};
    mouse_req.op = static_cast<uint16_t>(BrokerOp::InjectInputBatch);
    mouse_req.client_pid = 4321;
    mouse_req.input_count = 1;
    mouse_req.request_seq = 77;
    mouse_req.payload.inputs[0].kind = static_cast<uint8_t>(BrokerInputKind::Mouse);
    mouse_req.payload.inputs[0].dx = 32768;
    mouse_req.payload.inputs[0].dy = 16384;
    const uint64_t tag_s1 = compute_request_auth_tag(mouse_req, 1);
    const uint64_t tag_s2 = compute_request_auth_tag(mouse_req, 2);
    const uint64_t tag_keyed = compute_request_auth_tag(mouse_req, 1, 0x9988776655443322ULL);
    assert(tag_s1 != 0 && tag_s1 != tag_s2 && tag_s1 != tag_keyed);

    BrokerRequestPacket touch_req {};
    touch_req.op = static_cast<uint16_t>(BrokerOp::InjectPointerBatch);
    touch_req.client_pid = 4321;
    touch_req.input_count = 1;
    touch_req.request_seq = 78;
    touch_req.payload.pointers[0].pointer_kind = static_cast<uint8_t>(BrokerInputKind::TouchPointer);
    touch_req.payload.pointers[0].pt_pixel_x = 960;
    touch_req.payload.pointers[0].pt_pixel_y = 540;
    assert(compute_request_auth_tag(touch_req, 1) != tag_s1);
  }

  // === Part 5: `[P1-2]` Explicit `VSP_MIC_FLAG_CODEC_G711_VM = 0x10` Discrimination & Live QUIC VspHostCoordinator E2E ===
  {
    using namespace vibe::audio;
    static_assert(mulaw_to_linear16(0xFFU) == 0);
    static_assert(mulaw_to_linear16(0x7FU) == 0);
    for (int sample : {-32000, -12345, -1024, -64, 0, 64, 1024, 12345, 32000}) {
      const uint8_t enc = linear16_to_mulaw(static_cast<int16_t>(sample));
      const int16_t dec_s = mulaw_to_linear16(enc);
      const int tol = std::max(32, std::abs(sample) / 14);
      assert(std::abs(static_cast<int>(dec_s) - sample) <= tol);
    }

    // 5A. Partial tail frame (`valid_48k = 247` -> `83` 16 kHz samples -> exact `247` 48 kHz samples) WITH `0x10` flag:
    HostUplinkMicSink unit_sink(1200U);
    std::size_t custom_opus_calls = 0;
    std::size_t last_opus_payload_len = 0;
    unit_sink.set_custom_opus_decoder([&](std::span<const uint8_t> opus, std::span<int16_t> out) -> int {
      ++custom_opus_calls;
      last_opus_payload_len = opus.size();
      if ((opus[0] == 0xF8U || (opus.size() == 164U && opus[0] == 0x56U && opus[1] == 0x4DU)) && out.size() >= 960U) {
        std::fill_n(out.data(), 480U, int16_t {4000});
        return 480;
      }
      return -1;
    });

    vibe::quic::UplinkMicPacket tail_pkt {};
    tail_pkt.info.mic_seq = 10;
    tail_pkt.info.flags = VSP_MIC_FLAG_VAD_SPEECH | VSP_MIC_FLAG_CODEC_G711_VM;  // Explicit 0x10 G.711 flag!
    tail_pkt.opus_payload.assign(kVmEnvelopeBytes, 0xFFU);
    tail_pkt.opus_payload[0] = kVmMagic0;
    tail_pkt.opus_payload[1] = kVmMagic1;
    tail_pkt.opus_payload[2] = static_cast<uint8_t>(247U & 0xFFU);
    tail_pkt.opus_payload[3] = static_cast<uint8_t>((247U >> 8U) & 0xFFU);
    for (std::size_t i = 0; i < 83U; ++i) {
      tail_pkt.opus_payload[4U + i] = linear16_to_mulaw(int16_t {6000});
    }
    assert(unit_sink.ingest_packet(tail_pkt, true));
    assert(unit_sink.buffered_samples_48khz() == 247U);
    assert(unit_sink.stats().vm_mulaw_frames_decoded == 1 && custom_opus_calls == 0);

    // 5B. [P1-2 CRITICAL REGRESSION] Feed a `164 B` Opus packet starting with `[0x56 ('V'), 0x4D ('M'), 0xE0, 0x01, ...]`
    //     WITHOUT `VSP_MIC_FLAG_CODEC_G711_VM (0x10)` in `flags` -> MUST route exclusively to Opus, NEVER G.711!
    vibe::quic::UplinkMicPacket colliding_opus_164 {};
    colliding_opus_164.info.mic_seq = 11;
    colliding_opus_164.info.flags = VSP_MIC_FLAG_VAD_SPEECH | VSP_MIC_FLAG_OPUS_INBAND_FEC;  // NO `0x10` bit!
    colliding_opus_164.opus_payload.assign(164U, 0xA5U);
    colliding_opus_164.opus_payload[0] = 0x56U;  // Valid Opus Hybrid SWB 20ms mono TOC byte == 'V'!
    colliding_opus_164.opus_payload[1] = 0x4DU;  // Collides with 'M'!
    colliding_opus_164.opus_payload[2] = 0xE0U;  // u16_le = 480 (<= 480)!
    colliding_opus_164.opus_payload[3] = 0x01U;
    assert(unit_sink.ingest_packet(colliding_opus_164, true));
    assert(custom_opus_calls == 1 && last_opus_payload_len == 164U);
    assert(unit_sink.stats().vm_mulaw_frames_decoded == 1 &&
           "164B Opus packet starting with [0x56, 0x4D, 0xE0, 0x01] without 0x10 flag MUST NOT route to G.711!");
    assert(unit_sink.stats().opus_frames_decoded == 1);

    // 5C. Non-HW-AEC Opus packet with dominant downlink RMS triggers -12 dB residual echo NLP attenuation & ring cap bound (1200):
    vibe::quic::UplinkMicPacket opus_echo_pkt {};
    opus_echo_pkt.info.mic_seq = 12;
    opus_echo_pkt.info.bypass_host_software_aec = 0U;
    opus_echo_pkt.info.has_matched_downlink_ref = 1U;
    opus_echo_pkt.info.matched_downlink_ref_seq = 9U;
    opus_echo_pkt.info.matched_downlink_rms_q15 = 16384U;
    opus_echo_pkt.opus_payload = {0xF8U, 0x01U, 0x02U, 0x03U, 0x04U};
    assert(unit_sink.ingest_packet(opus_echo_pkt, true));
    const auto ustats = unit_sink.stats();
    assert(ustats.vm_mulaw_frames_decoded == 1 && ustats.opus_frames_decoded == 2);
    assert(ustats.host_aec_attenuated_frames == 1);
    assert(unit_sink.buffered_samples_48khz() == 1200U && ustats.ring_overflow_samples_dropped == 7U);

    // 5D. Live QUIC E2E through VspHostCoordinator:
    auto &host_coord = vibe::coordinator::VspHostCoordinator::instance();
    host_coord.configure_feature_flags(true, true, true);
    assert(!host_coord.can_inject_winlogon_secure_desktop());
    vibe::quic::VspServerConfig c_cfg {};
    c_cfg.bind_address = "127.0.0.1:0";
    c_cfg.host_name = "Vibepollo-Coord-E2E";
    assert(host_coord.start_or_reload(true, c_cfg, {}, false));
    assert(host_coord.bound_port() > 0);
    const auto manual_srv = host_coord.current_runtime()->raw_server_handle();
    assert(vibe_server_wait_host_pump(manual_srv, 1) == 0);
    vibe_server_wake_host_pump(manual_srv);
    vibe_server_wake_host_pump(manual_srv);
    assert(vibe_server_wait_host_pump(manual_srv, 0) == 1);
    assert(vibe_server_wait_host_pump(manual_srv, 0) == 0);
    assert(!host_coord.is_client_connected() && !host_coord.active_client_permissions());

    char *cli_pub2 = nullptr;
    char *cli_p8_2 = nullptr;
    uint64_t cli_id2 = vibe_identity_generate_or_load("artemis-coord-mic", nullptr, &cli_pub2, &cli_p8_2);
    assert(cli_id2 != 0 && cli_pub2 != nullptr);
    c_cfg.authorized_ed25519_keys = {std::string(cli_pub2)};
    vibe_free_string(cli_pub2);
    vibe_free_string(cli_p8_2);

    // Model an available dedicated virtual microphone, with the same 16 kHz
    // mono G.711 format used by production desktop, Android and Apple clients.
    assert(vibe_server_set_desktop_media_capabilities(manual_srv, 0x10000, 0, 10000, 1) == 0);
    auto vm = tail_pkt.opus_payload;
    vm[2] = 0xe0;
    vm[3] = 0x01;
    std::fill(vm.begin() + 4, vm.end(), linear16_to_mulaw(6000));
    DecodedUplinkMicFrame observed_mic {};
    bool got_consumer_cb = false;
    host_coord.uplink_mic_sink().set_frame_consumer([&](const DecodedUplinkMicFrame &f) {
      observed_mic = f;
      got_consumer_cb = true;
    });
    assert(host_coord.start_or_reload(true, c_cfg, {}, false));
    const std::string live_coord_addr = "127.0.0.1:" + std::to_string(host_coord.bound_port());
    const std::string host_fp = host_coord.host_ed25519_pubkey_hex();
    assert(host_fp.size() == 64U);
    uint32_t init_br2 = 0;
    uint64_t sess2 = vibe_client_connect_and_launch_with_catalog(
      live_coord_addr.c_str(), cli_id2, host_fp.c_str(), 1, 1920, 1080, 6000, 30000,
      R"({"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]})", &init_br2
    );
    assert(sess2 != 0);
    assert(vibe_server_wait_host_pump(manual_srv, 0) == 1);

    std::vector<float> host_pcm(480 * 2, 0.5f);
    const uint16_t dl_rms_q15 = compute_float_pcm_rms_q15(host_pcm);
    assert(dl_rms_q15 >= 16380U && dl_rms_q15 <= 16386U);
    const int64_t dl_seq = host_coord.on_encoded_audio_packet(0x0003U, dl_rms_q15, 10000U, opus_pkt, sizeof(opus_pkt));
    assert(dl_seq == 1);

    host_coord.notify_desktop_idle_state(true);
    // Packet 77: VM uplink referencing dl_seq == 1 with client_hw_aec_active = 0:
    assert(
      vibe_client_send_uplink_mic(
        sess2, 77, 0 /*client_hw_aec_active*/, static_cast<uint32_t>(dl_seq), 2400U, vm.data(), vm.size()
      ) == 0
    );
    for (int iter = 0; iter < 40 && !got_consumer_cb; ++iter) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(300000ULL + static_cast<uint64_t>(iter) * 5000ULL);
    }
    assert(got_consumer_cb);
    assert(observed_mic.mic_seq == 77 && observed_mic.codec == UplinkCodecKind::VmMuLaw16k);
    assert(!observed_mic.bypass_host_software_aec && observed_mic.pcm_48k_count == 480U);
    assert(observed_mic.has_matched_downlink_ref && observed_mic.matched_downlink_ref_seq == 1U);
    assert(observed_mic.matched_downlink_rms_q15 == dl_rms_q15);
    const uint64_t mic_session = vibe_server_mic_uplink_session(manual_srv);
    assert(mic_session && mic_session == observed_mic.session_id);
    std::array<int16_t, 480> consumed {};
    assert(host_coord.uplink_mic_sink().pop_pcm_48khz(consumed, mic_session) == consumed.size());
    assert(consumed.front() == mulaw_to_linear16(linear16_to_mulaw(6000)) / 4);
    assert(!host_coord.is_desktop_idle_sleeping());

    // Packet 78: client_hw_aec_active = 1 -> bypass_host_software_aec == true!
    got_consumer_cb = false;
    assert(
      vibe_client_send_uplink_mic(
        sess2, 78, 1 /*client_hw_aec_active*/, static_cast<uint32_t>(dl_seq), 2400U, vm.data(), vm.size()
      ) == 0
    );
    for (int iter = 0; iter < 40 && !got_consumer_cb; ++iter) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(500000ULL + static_cast<uint64_t>(iter) * 5000ULL);
    }
    assert(got_consumer_cb && observed_mic.mic_seq == 78 && observed_mic.bypass_host_software_aec);

    vibe::telemetry::HostFrameStageTimings st {420, 80, 1400, 35, true};
    assert(host_coord.on_encoded_video_access_unit(0, 29, true, false, sample_nal, sizeof(sample_nal), &st) > 0);
    uint8_t wake_tid = 0, wake_flags = 0;
    uint32_t wake_fid = 0;
    int8_t wake_ltr = -1;
    uint8_t wake_buf[64] {};
    const auto receive_desktop = [&](uint32_t expected) {
      std::ptrdiff_t wake_len = 0;
      for (int iter = 0; iter < 40 && wake_len <= 0; ++iter) {
        wake_len = vibe_client_pop_video_frame(sess2, &wake_tid, &wake_fid, &wake_flags, &wake_ltr, wake_buf, sizeof(wake_buf));
        if (wake_len < 0 || (wake_len == 0 && vibe_client_wait_video(sess2, 5) < 0)) break;
      }
      assert(wake_len == static_cast<std::ptrdiff_t>(sizeof(sample_nal)));
      assert(wake_fid == expected && wake_ltr == -1);
      assert((wake_flags & (VSP_VIDEO_FLAG_LTR_MARK | VSP_VIDEO_FLAG_LTR_REPAIR)) == 0U);
    };
    receive_desktop(29);
    assert((wake_flags & VSP_VIDEO_FLAG_KEYFRAME) != 0U);
    assert((wake_flags & VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE) != 0U);
    // Neither the old periodic mark interval nor reference invalidation is LTR.
    assert(host_coord.on_encoded_video_access_unit(0, 30, false, true, sample_nal, sizeof(sample_nal), &st) > 0);
    receive_desktop(30);
    assert((wake_flags & VSP_VIDEO_FLAG_KEYFRAME) == 0U);
    const auto runtime = host_coord.current_runtime();
    assert(runtime);
    assert(runtime->send_video_frame_packetized_ex(
      0, 31, VSP_VIDEO_FLAG_END_OF_FRAME | VSP_VIDEO_FLAG_LTR_REPAIR, 0, 0, 0,
      sample_nal, sizeof(sample_nal), &st) < 0);
    assert(runtime->send_video_frame_packetized_ex(
      0, 31, VSP_VIDEO_FLAG_END_OF_FRAME | VSP_VIDEO_FLAG_LTR_MARK, std::nullopt, 0, 0,
      sample_nal, sizeof(sample_nal), &st) > 0);
    receive_desktop(31);

    vibe_client_close(sess2);
    host_coord.uplink_mic_sink().set_frame_consumer({});
    host_coord.stop();
    assert(vibe_server_wait_host_pump(manual_srv, 0) == -1);

    // 5E. No manual steps: a real launch interrupts the parked worker. A still
    // desktop must still drain input and a disconnect must release held keys.
    std::atomic<int> edges {0};
    vibe::bridge::VspHostInputSinks sinks {};
    sinks.on_keyboard_key = [&](uint8_t, uint16_t vk, bool released, uint8_t) {
      if (vk == 0x57) edges.fetch_or(released ? 2 : 1);
    };
    const auto await = [](auto ready) {
      const auto limit = std::chrono::steady_clock::now() + 2s;
      while (!ready() && std::chrono::steady_clock::now() < limit) std::this_thread::sleep_for(1ms);
      assert(ready());
    };
    assert(host_coord.start_or_reload(true, c_cfg, std::move(sinks), true));
    std::this_thread::sleep_for(20ms);
    const auto addr = "127.0.0.1:" + std::to_string(host_coord.bound_port());
    const auto fp = host_coord.host_ed25519_pubkey_hex();
    const auto session = vibe_client_connect_and_launch(
      addr.c_str(), cli_id2, fp.c_str(), 1, 1920, 1080, 6000, 30000, &init_br2
    );
    assert(session != 0);
    await([&] { return host_coord.is_client_connected() && host_coord.active_client_permissions(); });
    host_coord.notify_desktop_idle_state(true);
    assert(vibe_client_send_pointer_and_key(session, 0, 1, 0, 0, 0U, 1U, 1U, 0x57U) == 0);
    await([&] { return edges.load() == 1 && !host_coord.is_desktop_idle_sleeping(); });
    // No monitor was created by this headless transport fixture. Explicitly
    // model the media worker's successful attachment and first submission.
    const auto lease = host_coord.vdd_lifecycle().display_lease();
    assert(lease && host_coord.vdd_lifecycle().report_display(*lease, true, true));
    const auto before_close = host_coord.vdd_lifecycle().snapshot();
    vibe_client_close(session);
    await([&] { return edges.load() == 3 && !host_coord.is_client_connected() && !host_coord.active_client_permissions(); });
    assert_graceful_display_release(before_close, host_coord.vdd_lifecycle().snapshot());
    host_coord.stop();
    vibe_identity_destroy(cli_id2);
  }

  // === Part 6: Round-4 Zero-Reorder SPS, Privacy Curtain 4 Off-Switches, SudoVDA 300s Grace & 8s Watchdog ===
  {
    // 6A. `compute_sps_vui_low_latency_constexpr` & `cbs::policy` zero-reorder invariant even with 2-slot LTR:
    static_assert(vibe::abr::compute_sps_vui_low_latency_constexpr(2).num_reorder_frames == 0);
    static_assert(vibe::abr::compute_sps_vui_low_latency_constexpr(2).max_dec_frame_buffering == 3);
    static_assert(vibe::abr::compute_sps_vui_low_latency_constexpr(0).num_reorder_frames == 0);

    // 6B. HostPrivacyCurtainController 4 independent off-switches + self-loopback anti-avalanche lock:
    platf::privacy_curtain::HostPrivacyCurtainController curtain;
    const std::string host_k = "1111111111111111111111111111111111111111111111111111111111111111";
    const std::string peer_k = "2222222222222222222222222222222222222222222222222222222222222222";
    curtain.set_configured_preference(true);
    assert(!curtain.on_session_started(host_k, host_k) && curtain.is_self_loopback_blocked() && !curtain.is_curtain_visible());
    assert(!curtain.on_session_started(host_k, peer_k, "host-uuid-9", "host-uuid-9") && !curtain.is_curtain_visible());
    assert(curtain.on_session_started(host_k, peer_k, "host-uuid-9", "client-uuid-1") && curtain.is_curtain_visible());
    curtain.apply_client_quick_toggle(false);   // Off-switch 1 (Client sidebar)
    assert(!curtain.is_curtain_visible());
    curtain.apply_client_quick_toggle(true);
    assert(curtain.is_curtain_visible());
    curtain.trigger_local_emergency_hotkey_dismiss();  // Off-switch 2 (Ctrl+Alt+Shift+P)
    assert(!curtain.is_curtain_visible() && curtain.is_local_hotkey_latched_off());
    curtain.apply_host_ui_toggle(true);         // Off-switch 3 (Web UI re-arm & quick-off)
    assert(curtain.is_curtain_visible());
    curtain.apply_host_ui_toggle(false);
    assert(!curtain.is_curtain_visible());
    curtain.apply_host_ui_toggle(true);
    curtain.fail_safe_dismiss_all();            // Off-switch 4 (Session teardown fail-safe)
    assert(!curtain.is_curtain_visible());

    // 6C. Per-client deterministic Ed25519 SudoVDA identity & `0 ms` graceful vs `300 s` unexpected-drop grace hold:
    const auto id1 = vibe::vdd::derive_sudovda_identity_from_ed25519_hex(peer_k);
    const auto id2 = vibe::vdd::derive_sudovda_identity_from_ed25519_hex(host_k);
    assert(id1.has_value() && id2.has_value() && id1->client_guid != id2->client_guid && id1->client_uid != id2->client_uid);
    vibe::vdd::VspVirtualDisplayLifecycleManager vdd;
    vdd.set_driver_hooks({[](const auto &, bool) {}, {}, [](bool) {}});
    assert(vdd.on_client_connected(host_k, host_k, 1000ULL) == vibe::vdd::VddConnectOutcome::RejectedSelfLoopback);
    assert(vdd.on_client_connected(peer_k, host_k, 2000ULL) == vibe::vdd::VddConnectOutcome::AcquiredFreshVirtualDisplay);
    assert(vdd.snapshot().host_speakers_muted && vdd.snapshot().virtual_display_allocated);
    vdd.on_client_disconnected(false /*unexpected*/, 10'000'000ULL);
    assert(!vdd.snapshot().host_speakers_muted && vdd.snapshot().virtual_display_allocated);
    assert(vdd.on_client_connected(peer_k, host_k, 50'000'000ULL) == vibe::vdd::VddConnectOutcome::ReboundGraceHeldVirtualDisplay);
    vdd.on_client_disconnected(true /*graceful*/, 60'000'000ULL);
    assert(!vdd.snapshot().virtual_display_allocated && vdd.snapshot().phase == vibe::vdd::VddSessionPhase::Idle);

    // 6D. 8s Startup Anti-Brick Watchdog strike state machine:
    platf::startup_watchdog::StartupRollbackWatchdog wd(
      platf::startup_watchdog::kDefaultOnlineReleasePubkey,
      platf::startup_watchdog::kDefaultOfflineColdRootPubkey
    );
    wd.on_process_spawned(1000ULL);
    assert(wd.on_process_exited(4000ULL, true, false, {}) ==
           platf::startup_watchdog::RollbackDecision::StrikeRecordedBelowThreshold);
    wd.on_process_spawned(5000ULL);
    assert(wd.on_process_exited(13001ULL, true, false, {}) ==
           platf::startup_watchdog::RollbackDecision::NoneHealthyOrStopped &&
           wd.consecutive_failed_starts() == 0U);
  }

  // === Part 7: Round-5 Live QUIC Gateway Port-Mapper FFI, Curtain Toggle, Disconnect Transition & Held-Input Release ===
  {
    assert(vibe_server_start_gateway_port_mapper(0U, 3600U) == -1 && "udp_port == 0 MUST fail closed!");
    char tiny_wan[4] {};
    assert(vibe_server_query_mapped_wan_endpoint(tiny_wan, sizeof(tiny_wan)) == -1 && "buf_cap < 8 MUST return -1!");
    assert(vibe::quic::VspServerRuntime::start_gateway_port_mapper(47999U, 3600U));
    char wan_buf[64] {};
    const int wan_rc = vibe_server_query_mapped_wan_endpoint(wan_buf, sizeof(wan_buf));
    assert(wan_rc == 0 || wan_rc == 1);

    auto &host_coord = vibe::coordinator::VspHostCoordinator::instance();
    host_coord.configure_gateway_port_mapper(true, 3600U);
    host_coord.configure_feature_flags(true, true, true);
    host_coord.configure_privacy_and_vdd_policy(true /*curtain*/, 300U /*grace_sec*/, true /*auto_mute*/);

    uint32_t live_vdd_acquires = 0, live_vdd_rebinds = 0, live_vdd_releases = 0;
    host_coord.vdd_lifecycle().set_driver_hooks({
      [&](const vibe::vdd::SudoVdaClientIdentity &, bool is_rebind) {
        if (is_rebind) ++live_vdd_rebinds;
        else ++live_vdd_acquires;
      },
      [&](const vibe::vdd::SudoVdaClientIdentity &, bool) { ++live_vdd_releases; },
      nullptr,
      [&]() { host_coord.privacy_curtain().fail_safe_dismiss_all(); }
    });

    char *r5_cli_pub = nullptr;
    char *r5_cli_p8 = nullptr;
    const uint64_t r5_cli_id = vibe_identity_generate_or_load("r5-paired-controller", nullptr, &r5_cli_pub, &r5_cli_p8);
    assert(r5_cli_id != 0 && r5_cli_pub != nullptr);
    const std::string r5_cli_hex(r5_cli_pub);
    vibe_free_string(r5_cli_pub);
    vibe_free_string(r5_cli_p8);

    std::vector<std::pair<uint16_t, bool>> r5_keys;
    std::vector<std::pair<uint8_t, bool>> r5_btns;
    vibe::bridge::VspHostInputSinks r5_sinks {};
    r5_sinks.on_keyboard_key = [&](uint8_t, uint16_t vk, bool rel, uint8_t) { r5_keys.emplace_back(vk, rel); };
    r5_sinks.on_mouse_button = [&](uint8_t, int b, bool rel) { r5_btns.emplace_back(static_cast<uint8_t>(b), rel); };

    vibe::quic::VspServerConfig r5_cfg {};
    r5_cfg.bind_address = "127.0.0.1:0";
    r5_cfg.host_name = "Vibepollo-R5-Coord";
    r5_cfg.authorized_ed25519_keys = {"vibe-ed25519 " + r5_cli_hex + " r5-phone"};
    assert(host_coord.start_or_reload(true, r5_cfg, r5_sinks, false));
    assert(host_coord.status().gateway_port_mapper_active);
    // This fixture installs a simulated display driver and curtain above.
    // A physical X11 backend correctly advertises neither by default.
    assert(vibe_server_set_virtual_display_capable(host_coord.current_runtime()->raw_server_handle(), 1) == 0);

    const std::string r5_addr = "127.0.0.1:" + std::to_string(host_coord.bound_port());
    const std::string r5_host_fp = host_coord.host_ed25519_pubkey_hex();
    uint32_t r5_br = 0;
    uint64_t r5_sess = vibe_client_connect_and_launch(
      r5_addr.c_str(), r5_cli_id, r5_host_fp.c_str(), 1, 1920, 1080, 12000, 50000, &r5_br
    );
    assert(r5_sess != 0);

    for (int i = 0; i < 40 && !host_coord.is_client_connected(); ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(1'000'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(host_coord.is_client_connected());
    assert(host_coord.can_capture_system_desktop());
    assert(host_coord.can_inject_winlogon_secure_desktop());
    assert(host_coord.privacy_curtain().is_curtain_visible());
    assert(live_vdd_acquires == 1U && host_coord.vdd_lifecycle().snapshot().virtual_display_allocated);

    // Live QUIC `< 1 RTT` Quick-Sidebar Privacy Curtain Toggle (`NOTICE_SET_PRIVACY_CURTAIN = 7`):
    assert(vibe_client_set_privacy_curtain(r5_sess, false) == 0);
    for (int i = 0; i < 40 && host_coord.privacy_curtain().is_curtain_visible(); ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(1'500'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(!host_coord.privacy_curtain().is_curtain_visible());
    assert(vibe_client_set_privacy_curtain(r5_sess, true) == 0);
    for (int i = 0; i < 40 && !host_coord.privacy_curtain().is_curtain_visible(); ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(1'800'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(host_coord.privacy_curtain().is_curtain_visible());

    // Round-6 Live QUIC `0x0213` (`KEY_EDGE_PAUSE_E1 | VK_PAUSE`) & `0x012E` (`KEY_EDGE_EXTENDED_E0 | VK_DELETE`) E2E:
    static_assert(vibe::policy::should_exclude_udp_port_from_legacy_upnp(true, true, 47999, 47999U));
    static_assert(!vibe::policy::should_exclude_udp_port_from_legacy_upnp(false, true, 47999, 47999U));
    static_assert(!vibe::policy::should_exclude_udp_port_from_legacy_upnp(true, false, 47999, 47999U));
    assert(vibe_probe_direct_stun_endpoint(nullptr, 0, 50, nullptr, 0U) < 0);
    assert(vibe_probe_direct_stun_endpoint(nullptr, 0, -25, nullptr, 0U) < 0);

    assert(vibe_client_send_pointer_and_key(r5_sess, 0, 1, 0, 0, 0U, 1U, 1U, 0x0213U) == 0);
    assert(vibe_client_send_pointer_and_key(r5_sess, 0, 2, 0, 0, 0U, 0U, 2U, 0x0213U) == 0);
    assert(vibe_client_send_pointer_and_key(r5_sess, 0, 3, 0, 0, 0U, 1U, 3U, 0x012EU) == 0);
    assert(vibe_client_send_pointer_and_key(r5_sess, 0, 4, 0, 0, 0U, 0U, 4U, 0x012EU) == 0);
    for (int i = 0; i < 40 && r5_keys.size() < 4U; ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(2'000'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(r5_keys.size() == 4U);
    assert(r5_keys[0] == std::make_pair(uint16_t {0x0013U}, false) &&
           r5_keys[1] == std::make_pair(uint16_t {0x0013U}, true));
    assert(r5_keys[2] == std::make_pair(uint16_t {0x012EU}, false) &&
           r5_keys[3] == std::make_pair(uint16_t {0x012EU}, true));
    const auto [pause_mod, pause_fl] = vibe::coordinator::normalize_vsp_key_for_platf(r5_keys[0].first, 0U);
    const auto pause_spec = platf::win32_input::build_keyboard_spec_custom(
      pause_mod, false, pause_fl, false, [](uint8_t) -> uint16_t { return 0; }
    );
    assert(pause_mod == 0x0013U && pause_fl == 0U && pause_spec.wVk == 0x13U && pause_spec.wScan == 0x45U && pause_spec.dwFlags == 0U);
    r5_keys.clear();

    // Hold key 0x57 ('W') + Left Mouse Button DOWN over live QUIC, then close gracefully.
    assert(vibe_client_send_pointer_and_key(r5_sess, 0, 5, 0, 0, 0x01U, 1U, 5U, 0x57U) == 0);
    for (int i = 0; i < 40 && r5_keys.empty(); ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(2'250'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(r5_keys.size() == 1U && !r5_keys[0].second && r5_btns.size() == 1U && !r5_btns[0].second);

    const auto before_close = host_coord.vdd_lifecycle().snapshot();
    vibe_client_close(r5_sess);
    for (int i = 0; i < 60 && host_coord.is_client_connected(); ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(3'000'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(!host_coord.is_client_connected());
    assert(host_coord.active_client_permissions() == 0U && !host_coord.can_inject_winlogon_secure_desktop());
    assert(!host_coord.privacy_curtain().is_curtain_visible());
    assert(r5_keys.size() == 2U && r5_keys[1].second && "Live QUIC disconnect MUST auto-release held keys!");
    assert(r5_btns.size() == 2U && r5_btns[1].second && "Live QUIC disconnect MUST auto-release held mouse buttons!");
    // `vibe_client_close` sends `NOTICE_CLIENT_TEARDOWN` -> graceful `0 ms` instant SudoVDA release!
    assert_graceful_display_release(before_close, host_coord.vdd_lifecycle().snapshot());
    assert(live_vdd_releases == 1U);

    // Same Ed25519 client reconnects after graceful close AND immediately requests Privacy Curtain ON
    // BEFORE `host_coord.step_once` runs (reproducing Android `bindActiveTransportHandle` connect-tick race `R7-2`):
    uint64_t r5_sess_rebind = vibe_client_connect_and_launch(
      r5_addr.c_str(), r5_cli_id, r5_host_fp.c_str(), 1, 1920, 1080, 12000, 50000, &r5_br
    );
    assert(r5_sess_rebind != 0);
    assert(vibe_client_set_privacy_curtain(r5_sess_rebind, true) == 0);
    std::this_thread::sleep_for(15ms);
    for (int i = 0; i < 40 && (!host_coord.is_client_connected() || !host_coord.privacy_curtain().is_curtain_visible()); ++i) {
      host_coord.step_once(15'000'000ULL + static_cast<uint64_t>(i) * 5000ULL);
      if (!host_coord.is_client_connected() || !host_coord.privacy_curtain().is_curtain_visible()) {
        std::this_thread::sleep_for(5ms);
      }
    }
    assert(host_coord.is_client_connected() && live_vdd_acquires == 2U && live_vdd_rebinds == 0U && live_vdd_releases == 1U);
    assert(host_coord.privacy_curtain().is_curtain_visible() &&
           "R7-2: Live QUIC connect-tick NOTICE_SET_PRIVACY_CURTAIN(1) MUST survive on_session_started!");

    // The host recovery button must also clear the live server lock. Otherwise
    // the next coordinator tick recreates the curtain before a frame arrives.
    assert(vibe_client_set_privacy_screen(r5_sess_rebind, true, false) == 0);
    host_coord.step_once(16'000'000ULL);
    assert(host_coord.is_privacy_screen_locked());
    host_coord.restore_default_display_from_host();
    host_coord.step_once(16'100'000ULL);
    assert(!host_coord.is_privacy_screen_locked());
    assert(!host_coord.privacy_curtain().is_curtain_visible());
    assert(host_coord.privacy_curtain().is_local_hotkey_latched_off());
    assert(host_coord.is_client_connected());
    assert(!host_coord.current_runtime()->is_privacy_screen_locked());

    // The local emergency shortcut must still work if a locked controller
    // disconnected and there is no remaining remote UI to unlock it.
    assert(vibe_client_set_privacy_screen(r5_sess_rebind, true, false) == 0);
    host_coord.step_once(16'200'000ULL);
    assert(host_coord.is_privacy_screen_locked());

    vibe_client_close(r5_sess_rebind);
    for (int i = 0; i < 60 && host_coord.is_client_connected(); ++i) {
      std::this_thread::sleep_for(5ms);
      host_coord.step_once(17'000'000ULL + static_cast<uint64_t>(i) * 5000ULL);
    }
    assert(!host_coord.is_client_connected() && host_coord.should_retain_session_display());
    host_coord.privacy_curtain().trigger_local_emergency_hotkey_dismiss();
    host_coord.step_once(18'000'000ULL);
    assert(!host_coord.is_privacy_screen_locked() && !host_coord.should_retain_session_display());
    assert(!host_coord.privacy_curtain().is_curtain_visible());
    vibe_identity_destroy(r5_cli_id);
    host_coord.vdd_lifecycle().set_driver_hooks({});
    host_coord.configure_gateway_port_mapper(false);
    host_coord.configure_privacy_and_vdd_policy(false, 300U, true);
    host_coord.configure_feature_flags(true, true, true);
    host_coord.stop();
  }

  // === Part 8: Round-18 External Audit Closure (376B Probe, 198.19.254.0/24 Bus, OWNER_RIGHTS S-1-3-4, Win10 19041+ Gate) ===
  {
    static_assert(vibe::policy::kWeakNetMigrationProbeBytes == 376U);
    static_assert(vibe::policy::kMinQuic1RttProbeOverheadBytes == 27U);
    static_assert((vibe::policy::kWeakNetMigrationProbeBytes + vibe::policy::kMinQuic1RttProbeOverheadBytes) * 3U >= 1200U);
    static_assert(vibe::policy::is_vsp_synthetic_overlay_bus_ipv4_host(0xC613'FE01U));  // 198.19.254.1 -> internal bus
    static_assert(!vibe::policy::is_vsp_synthetic_overlay_bus_ipv4_host(0xC612'FE01U)); // 198.18.254.1 -> Clash Fake-IP intact
    static_assert(vibe::policy::is_clash_fake_ip_tun_compat_ipv4_host(0xC612'FE01U));
    static_assert(platf::winlogon_broker::verify_anti_same_uid_process_sddl_invariants(
      platf::winlogon_broker::kAntiSameUidInjectionProcessSddlUtf8
    ));
    static_assert(platf::winlogon_broker::verify_anti_same_uid_process_sddl_invariants(
      platf::winlogon_broker::kServiceOwnedHostProcessSddlUtf8
    ));
    static_assert(!platf::privacy_curtain::is_windows_build_wda_exclude_capable(10U, 0U, 18363U));
    static_assert(platf::privacy_curtain::is_windows_build_wda_exclude_capable(10U, 0U, 19041U));

    std::unordered_map<std::string, std::string> r18_vars = {
      {"easytier_enabled", "true"},
      {"easytier_peers", "tcp://198.18.254.1:11010, tcp://198.19.254.1:11010"},
    };
    config::apply_easytier_vsp_vars(r18_vars, "Studio-R18", 47989);
    auto r18_cfg = config::build_easytier_host_config("Studio-R18", 47989);
    std::string r18_err;
    std::size_t r18_stripped = 0;
    auto r18_json = vibe::easytier::EasyTierPipeSpecCompiler::compile_pipe_json(r18_cfg, &r18_err, &r18_stripped);
    assert(r18_json.has_value() && r18_err.empty() && r18_stripped == 1U);
    assert(r18_json->find("198.18.254.1:11010") != std::string::npos);
    assert(r18_json->find("198.19.254.1") == std::string::npos);
  }

  // === Part 9: VspHostCoordinator::set_vdd_platform_hooks Preservation & Full Lifecycle Transitions ===
  {
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    coord.configure_privacy_and_vdd_policy(true /*curtain*/, 120U /*grace_sec*/, true /*auto_mute*/);

    struct HookEvents {
      uint32_t acquires = 0;
      uint32_t rebinds = 0;
      uint32_t releases = 0;
      uint32_t grace_expiry_releases = 0;
      vibe::vdd::SudoVdaGuid last_acquired_guid {};
      vibe::vdd::SudoVdaGuid last_released_guid {};
      std::vector<bool> speaker_mute_transitions;
    } ev {};

    vibe::vdd::VddDriverHooks platform_hooks {};
    platform_hooks.on_acquire_or_rebind = [&](const vibe::vdd::SudoVdaClientIdentity &id, bool is_rebind) {
      ev.last_acquired_guid = id.client_guid;
      if (is_rebind) ++ev.rebinds;
      else ++ev.acquires;
    };
    platform_hooks.on_release_display = [&](const vibe::vdd::SudoVdaClientIdentity &id, bool was_grace_expiry) {
      ev.last_released_guid = id.client_guid;
      ++ev.releases;
      if (was_grace_expiry) ++ev.grace_expiry_releases;
    };
    platform_hooks.on_set_host_speakers_muted = [&](bool muted) {
      ev.speaker_mute_transitions.push_back(muted);
    };
    coord.set_vdd_platform_hooks(std::move(platform_hooks));

    const std::string host_key = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const std::string client_a = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const std::string client_b = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const auto id_a = vibe::vdd::derive_sudovda_identity_from_ed25519_hex(client_a);
    const auto id_b = vibe::vdd::derive_sudovda_identity_from_ed25519_hex(client_b);
    assert(id_a.has_value() && id_b.has_value() && id_a->client_guid != id_b->client_guid);

    // 1. Initial connect -> fresh acquire + speakers muted + privacy curtain visible.
    assert(coord.vdd_lifecycle().on_client_connected(client_a, host_key, 1'000'000ULL) ==
           vibe::vdd::VddConnectOutcome::AcquiredFreshVirtualDisplay);
    assert(coord.privacy_curtain().on_session_started(host_key, client_a));
    assert(coord.privacy_curtain().is_curtain_visible());
    assert(ev.acquires == 1U && ev.rebinds == 0U && ev.releases == 0U);
    assert(ev.last_acquired_guid == id_a->client_guid);
    assert(ev.speaker_mute_transitions.size() == 1U && ev.speaker_mute_transitions.back() == true);

    // 2. Graceful teardown -> 0ms instant release + speakers unmuted + preserved privacy curtain dismissed.
    coord.vdd_lifecycle().on_client_disconnected(/*graceful_teardown=*/true, 2'000'000ULL);
    assert(ev.releases == 1U && ev.grace_expiry_releases == 0U);
    assert(ev.last_released_guid == id_a->client_guid);
    assert(ev.speaker_mute_transitions.size() == 2U && ev.speaker_mute_transitions.back() == false);
    assert(!coord.privacy_curtain().is_curtain_visible());

    // 3. Reconnect -> unexpected drop -> grace hold (no release, speakers unmuted, curtain enters grace hold).
    assert(coord.vdd_lifecycle().on_client_connected(client_a, host_key, 3'000'000ULL) ==
           vibe::vdd::VddConnectOutcome::AcquiredFreshVirtualDisplay);
    assert(coord.privacy_curtain().on_session_started(host_key, client_a));
    assert(ev.acquires == 2U && ev.speaker_mute_transitions.back() == true);
    coord.vdd_lifecycle().on_client_disconnected(/*graceful_teardown=*/false, 4'000'000ULL);
    assert(ev.releases == 1U && ev.speaker_mute_transitions.back() == false);
    assert(coord.vdd_lifecycle().snapshot().phase == vibe::vdd::VddSessionPhase::UnexpectedDisconnectGraceHold);
    assert(coord.privacy_curtain().is_curtain_visible());

    // 4. Same-client reconnect within grace window -> seamless rebind, no release.
    assert(coord.vdd_lifecycle().on_client_connected(client_a, host_key, 50'000'000ULL) ==
           vibe::vdd::VddConnectOutcome::ReboundGraceHeldVirtualDisplay);
    assert(ev.acquires == 2U && ev.rebinds == 1U && ev.releases == 1U);
    assert(ev.last_acquired_guid == id_a->client_guid && ev.speaker_mute_transitions.back() == true);

    // 5. Unexpected drop + different client B connects during grace hold -> releases A, acquires B.
    coord.vdd_lifecycle().on_client_disconnected(/*graceful_teardown=*/false, 60'000'000ULL);
    assert(ev.releases == 1U && ev.speaker_mute_transitions.back() == false);
    assert(coord.vdd_lifecycle().on_client_connected(client_b, host_key, 70'000'000ULL) ==
           vibe::vdd::VddConnectOutcome::AcquiredFreshVirtualDisplay);
    assert(ev.releases == 2U && ev.last_released_guid == id_a->client_guid);
    assert(ev.acquires == 3U && ev.last_acquired_guid == id_b->client_guid);
    assert(ev.speaker_mute_transitions.back() == true);

    // 6. Unexpected drop + grace timeout expiry -> releases B with was_grace_expiry=true and dismisses curtain.
    coord.vdd_lifecycle().on_client_disconnected(/*graceful_teardown=*/false, 80'000'000ULL);
    assert(ev.releases == 2U);
    assert(!coord.vdd_lifecycle().tick(199'000'000ULL));
    assert(ev.releases == 2U);
    assert(coord.vdd_lifecycle().tick(200'000'000ULL));
    assert(ev.releases == 3U && ev.grace_expiry_releases == 1U && ev.last_released_guid == id_b->client_guid);
    assert(!coord.privacy_curtain().is_curtain_visible());

    // 7. Unregister platform hooks with set_vdd_platform_hooks({}) -> platform callbacks stop, curtain callbacks remain intact.
    coord.set_vdd_platform_hooks({});
    const uint32_t prev_acquires = ev.acquires;
    const uint32_t prev_releases = ev.releases;
    const std::size_t prev_mute_events = ev.speaker_mute_transitions.size();
    assert(coord.vdd_lifecycle().on_client_connected(client_a, host_key, 210'000'000ULL) ==
           vibe::vdd::VddConnectOutcome::AcquiredFreshVirtualDisplay);
    assert(coord.privacy_curtain().on_session_started(host_key, client_a));
    assert(coord.privacy_curtain().is_curtain_visible());
    coord.vdd_lifecycle().on_client_disconnected(/*graceful_teardown=*/true, 211'000'000ULL);
    assert(ev.acquires == prev_acquires && ev.releases == prev_releases &&
           ev.speaker_mute_transitions.size() == prev_mute_events);
    assert(!coord.privacy_curtain().is_curtain_visible());
    coord.configure_privacy_and_vdd_policy(false, 300U, true);
  }

  vibe_client_close(client_session);
  vibe_identity_destroy(client_id);
  server.stop();
  // Part 8 starts the real host pipe. Match the daemon shutdown order
  // while Rust's thread-local runtime is still available to its FFI.
  auto &mesh = vibe::easytier::EasyTierHostRuntime::instance();
  mesh.stop();
  assert(mesh.active_pipe_handle() == 0 && !mesh.snapshot().running);

  std::cout << "[PASS] Vibepollo C++23 VSP/1 v1.2 Phase-2 Full-Stack Test: [P0-1] Anti-Same-UID SDDL + "
               "Session input permissions, [P1-2] Explicit VSP_MIC_FLAG_CODEC_G711_VM (0x10) vs 164B Opus Collision, "
               "Canonical host_pacer_hold_us & Full Single-Port QUIC E2E!"
            << std::endl;
  return 0;
}
