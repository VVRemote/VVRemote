/**
 * @file desktop/stage-worker/src/stage_ipc_main.cpp
 * @brief Entry point of `vv-stage-worker` (`unified-desktop-ui-fusion-architecture.md` §3.2 & §4.2,
 *        strictly < 600 lines):
 *        1. Reads the one-shot JSON launch block delivered over `stdin` anonymous pipe by `L2` `StageSup`;
 *        2. Immediately wipes the raw launch buffer + secret fields in memory via `secure_zero_memory`
 *           (`SecureZeroMemory` / `explicit_bzero`);
 *        3. Runs `VspStreamTransport::connect_preflight_and_start` (enforcing `-403` Ed25519 pin check &
 *           `-409` self-loopback rejection before creating any window);
 *        4. Emits `{"event":"STAGE_READY","pid":...}` over `stdout` so `L2` closes the Tauri WebView
 *           down to `0 MB` resident browser RAM;
 *        5. Runs the Thread-0 live QUIC media/telemetry pump & render pacing loop and exits cleanly (`0`)
 *           on `Ctrl+Alt+Shift+Q` or `NOTICE_CLIENT_TEARDOWN (5)`.
 */
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <sstream>
#include <string>
#include <string_view>
#include <thread>

#include <nlohmann/json.hpp>
#if defined(VIBE_HAS_SDL2) && !defined(_WIN32)
  #include <SDL.h>
#endif

#include "imgui_stage_hud.h"
#include "qt_free_compat.h"
#include "stage_ffmpeg_decoder.h"
#include "stage_live_window.h"
#if defined(__APPLE__)
#include "stage_media_catalog.h"
#endif
#include "vsp_stream_transport.h"

#if defined(_WIN32)
  #include <windows.h>
#else
  #include <csignal>
  #include <unistd.h>
#endif

namespace {

  volatile bool g_terminate_requested = false;

#if !defined(_WIN32)
  void on_posix_term_signal(int /*sig*/) noexcept {
    g_terminate_requested = true;
  }
#endif

  uint64_t current_pid() noexcept {
#if defined(_WIN32)
    return static_cast<uint64_t>(GetCurrentProcessId());
#else
    return static_cast<uint64_t>(::getpid());
#endif
  }

  int map_connect_error_to_process_exit(int err_code) noexcept {
    return err_code;
  }

  bool parse_launch_json_and_wipe_buffer(std::string &raw_json, vibe::stage::StageLaunchConfig &out_cfg) {
    if (raw_json.empty()) {
      return false;
    }
    bool ok = false;
    try {
      nlohmann::json j = nlohmann::json::parse(raw_json);
      out_cfg.target_endpoint = j.value("target_endpoint", std::string {});
      out_cfg.client_ed25519_pubkey_hex = j.value("client_ed25519_pubkey_hex", std::string {});
      out_cfg.client_pkcs8_hex = j.value("client_pkcs8_hex", std::string {});
      out_cfg.pinned_server_ed25519_hex = j.value("pinned_server_ed25519_hex", std::string {});
      out_cfg.app_id = j.value("app_id", 1U);
      out_cfg.width = j.value("width", 2560U);
      out_cfg.height = j.value("height", 1440U);
      out_cfg.fps_x100 = j.value("fps_x100", 12000U);
      out_cfg.target_max_bitrate_kbps = j.value("target_max_bitrate_kbps", 80000U);
      out_cfg.display_index = j.value("display_index", 0U);
      out_cfg.enable_hdr10 = j.value("enable_hdr10", false);
#if defined(__APPLE__)
      // Check the selected display before connecting. The media catalog
      // may subsequently be generated on a reconnect worker.
      const bool request_hdr = out_cfg.enable_hdr10;
      out_cfg.enable_hdr10 = false;
#endif
      out_cfg.enable_duplex_mic = j.value("enable_duplex_mic", false);
      out_cfg.target_supports_vsp1 = j.value("target_supports_vsp1", true);
      out_cfg.easytier_pipe_json = j.value("easytier_pipe_json", std::string {});
      if (j.contains("controller")) out_cfg.preferences = vibe::stage::StagePreferences::parse(j.at("controller"));
      out_cfg.preferences.theme = vibe::stage::parse_theme(j.value("theme", std::string("system")));
      out_cfg.preferences.download_dir = j.value("download_dir", out_cfg.preferences.download_dir);
      out_cfg.preferences.default_experiments = j.value("default_experiments", 0);
#if defined(_WIN32)
      if (out_cfg.preferences.resolution == "native") {
        DEVMODEW screen {};
        screen.dmSize = sizeof(screen);
        if (EnumDisplaySettingsW(nullptr, ENUM_CURRENT_SETTINGS, &screen)
            && screen.dmPelsWidth >= 320 && screen.dmPelsHeight >= 240
            && screen.dmPelsWidth <= 4096 && screen.dmPelsHeight <= 4096) {
          out_cfg.width = screen.dmPelsWidth & ~1U;
          out_cfg.height = screen.dmPelsHeight & ~1U;
        }
      }
#elif defined(VIBE_HAS_SDL2)
      SDL_SetMainReady();
      const bool native = out_cfg.preferences.resolution == "native";
      bool probe_display = native;
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
      probe_display |= request_hdr;
#endif
      if (probe_display && SDL_InitSubSystem(SDL_INIT_VIDEO) == 0) {
        SDL_DisplayMode mode {};
        if (native && SDL_GetCurrentDisplayMode(static_cast<int>(out_cfg.display_index), &mode) == 0 &&
            mode.w >= 320 && mode.h >= 240 && mode.w <= 4096 && mode.h <= 4096) {
          out_cfg.width = static_cast<uint32_t>(mode.w) & ~1U;
          out_cfg.height = static_cast<uint32_t>(mode.h) & ~1U;
        }
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
        if (native) vibe::stage::mac_display_pixels(out_cfg.display_index, out_cfg.width, out_cfg.height);
        out_cfg.enable_hdr10 = request_hdr &&
          vibe::stage::mac_hdr10_supported(out_cfg.display_index, out_cfg.preferences.codec);
#endif
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
      }
#endif

      if (j.contains("client_pkcs8_hex") && j["client_pkcs8_hex"].is_string()) {
        auto &secret_ref = j["client_pkcs8_hex"].get_ref<std::string &>();
        vibe::stage::secure_zero_memory(secret_ref.data(), secret_ref.size());
      }
      if (j.contains("easytier_pipe_json") && j["easytier_pipe_json"].is_string()) {
        auto &pipe_ref = j["easytier_pipe_json"].get_ref<std::string &>();
        vibe::stage::secure_zero_memory(pipe_ref.data(), pipe_ref.size());
      }
      ok = true;
    } catch (...) {
      ok = false;
    }
    // §4.2 Immediate memory wipe of raw anonymous pipe buffer regardless of parse outcome.
    vibe::stage::secure_zero_memory(raw_json.data(), raw_json.size());
    raw_json.clear();
    return ok;
  }

}  // namespace

int main(int argc, char **argv) {
#if !defined(_WIN32)
  std::signal(SIGTERM, &on_posix_term_signal);
  std::signal(SIGINT, &on_posix_term_signal);
#endif

  bool live_network = true;
  uint32_t simulated_frames = 3U;
  uint64_t max_live_ticks = 0U;

  for (int i = 1; i < argc; ++i) {
    const std::string_view arg(argv[i]);
    if (arg == "--dry-run-handshake") {
      live_network = false;
    } else if (arg == "--version") {
      std::cout << "vv-stage-worker " VV_PRODUCT_VERSION " (VSP/1 Qt-Free Native Media Stage)\n";
      return 0;
    } else if (arg == "--frames" && i + 1 < argc) {
      simulated_frames = static_cast<uint32_t>(std::strtoul(argv[++i], nullptr, 10));
    } else if (arg == "--max-live-ticks" && i + 1 < argc) {
      max_live_ticks = static_cast<uint64_t>(std::strtoull(argv[++i], nullptr, 10));
    }
  }

  std::ostringstream stdin_acc;
  stdin_acc << std::cin.rdbuf();
  std::string raw_pipe_payload = stdin_acc.str();

  vibe::stage::StageLaunchConfig launch_cfg {};
  if (!parse_launch_json_and_wipe_buffer(raw_pipe_payload, launch_cfg)) {
    const nlohmann::json err_msg = {
      {"event", "STAGE_ABORT"},
      {"code", VIBE_ERR_EINVAL},
      {"reason", "invalid_launch_pipe_payload"},
    };
    std::cout << err_msg.dump() << "\n" << std::flush;
    return VIBE_ERR_EINVAL;
  }

  vibe::stage::StageFfmpegVideoDecoder video_decoder;
  vibe::stage::VspStreamTransport transport;
  transport.set_video_sinks(
    [&video_decoder](const vibe::stage::VibeCSliceView &slice) {
      return video_decoder.decode_annex_b_slice(slice);
    },
    [](const vibe::stage::VideoSidebandMetadata & /*hdr_meta*/) {}
  );
  const int connect_rc = transport.connect_preflight_and_start(launch_cfg, live_network);
  vibe::stage::secure_zero_memory(launch_cfg.client_pkcs8_hex.data(), launch_cfg.client_pkcs8_hex.size());
  launch_cfg.client_pkcs8_hex.clear();
  const auto clear_mesh_secret = [&]() noexcept {
    vibe::stage::secure_zero_memory(launch_cfg.easytier_pipe_json.data(), launch_cfg.easytier_pipe_json.size());
    launch_cfg.easytier_pipe_json.clear();
  };

  if (connect_rc != 0) {
    clear_mesh_secret();
    const nlohmann::json abort_msg = {
      {"event", "STAGE_ABORT"},
      {"code", connect_rc},
      {"reason", connect_rc == VSP_CONNECT_ERR_SECURITY_PIN_REJECTED
                   ? "security_pin_rejected"
                   : connect_rc == VSP_ERR_PRIVACY_UNAVAILABLE ? "privacy_unavailable"
                   : (connect_rc == VSP_CONNECT_ERR_SELF_LOOPBACK ? "self_loopback_blocked" : "connect_failed")},
    };
    std::cout << abort_msg.dump() << "\n" << std::flush;
    return map_connect_error_to_process_exit(connect_rc);
  }

  launch_cfg.width = transport.active_width();
  launch_cfg.height = transport.active_height();
  launch_cfg.fps_x100 = transport.active_fps_x100();
  launch_cfg.target_max_bitrate_kbps = transport.active_target_bitrate_kbps();
  vibe::stage::ImGuiStageHud hud;
  hud.set_theme_mode(launch_cfg.preferences.theme);
  hud.set_swapchain_color_space(
    launch_cfg.enable_hdr10 ? vibe::stage::SwapChainColorSpace::Hdr10Pq1010102
                            : vibe::stage::SwapChainColorSpace::SdrSrgb8,
    vibe::stage::kDefaultHdrSdrWhiteNits
  );
  vibe::stage::HudTelemetryModel hud_model {
    .width = launch_cfg.width,
    .height = launch_cfg.height,
    .fps_x100 = launch_cfg.fps_x100,
    .bitrate_kbps = launch_cfg.target_max_bitrate_kbps,
    .hdr10_active = launch_cfg.enable_hdr10,
    .privacy_curtain_active = transport.remote_privacy_curtain_enabled(),
  };
  hud.update_telemetry(hud_model);

  // §4.2 Emit `STAGE_READY` so `L2` `StageSup` closes the Tauri WebView (`0 MB` browser overhead).
  nlohmann::json ready_msg = {
    {"event", "STAGE_READY"},
    {"pid", current_pid()},
    {"protocol", "vsp1"},
    {"display_index", launch_cfg.display_index},
  };
  if (transport.plan() & (1ULL<<56))
    ready_msg["experimentCapabilities"] = static_cast<unsigned>((transport.plan()>>48)&255);
  const auto ready = [&] { std::cout << ready_msg.dump() << "\n" << std::flush; };
  vibe::video::BudgetMetrics metrics {};
  if (!live_network) {
    clear_mesh_secret();
    ready();
    for (uint32_t f = 0; f < simulated_frames; ++f) {
      const auto pass = hud.begin_and_record_same_swapchain_pass();
      (void) pass;
    }
    (void) hud.handle_hotkey(true, true, true, 'Q');
  } else {
    const int rc = vibe::stage::run_live_stage_session_window(
      launch_cfg, transport, hud, video_decoder, g_terminate_requested, ready, metrics, max_live_ticks
    );
    clear_mesh_secret();
    if (rc != 0) {
      if (rc == VSP_ERR_CONNECTION_TIMED_OUT || rc == VSP_ERR_HOST_DISCONNECTED) {
        transport.teardown_abrupt();
      } else {
        transport.teardown();
      }
      const char *reason = rc == VSP_ERR_HOST_DISCONNECTED
        ? "host_disconnected"
        : rc == VSP_ERR_PRIVACY_UNAVAILABLE ? "privacy_unavailable"
        : (rc == VSP_ERR_CONNECTION_TIMED_OUT
             ? "connection_timed_out"
             : (rc == VSP_CONNECT_ERR_SECURITY_PIN_REJECTED ? "security_pin_rejected" : "presentation_failed"));
      const nlohmann::json error {{"event", "STAGE_ABORT"}, {"code", rc}, {"reason", reason}};
      std::cout << error.dump() << "\n" << std::flush;
      return rc;
    }
  }

  transport.teardown();

  const nlohmann::json exit_msg = {
    {"event", "STAGE_TEARDOWN"},
    {"code", 0},
    {"frames_presented", metrics.admitted},
    {"budget_misses", metrics.missed},
    {"peak_admitted_permille", metrics.peak_accepted_permille},
    {"zero_draw_fastpath_frames", hud.zero_draw_fastpath_frames()},
    {"zero_copy_frames_submitted", transport.zero_copy_frames_submitted()},
  };
  std::cout << exit_msg.dump() << "\n" << std::flush;
  return 0;
}
