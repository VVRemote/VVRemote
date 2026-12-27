/**
 * @file desktop/stage-worker/src/vsp_stream_transport.cpp
 * @brief Implementation of `VspStreamTransport` (`unified-desktop-ui-fusion-architecture.md` §3.2 & §5.3,
 *        strictly < 600 lines).
 */
#include "vsp_stream_transport.h"
#include "stage_media_catalog.h"
#if defined(VIBE_WITH_EASYTIER_FFI)
  #include "../../../server/Vibepollo/src/easytier/easytier_ffi.h"
#endif

#include <algorithm>
#include <array>
#include <cctype>
#include <chrono>
#include <cstring>
#include <thread>

#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavcodec/avcodec.h>
  #include <libavutil/buffer.h>
}
#endif

namespace vibe::stage {

  namespace {

    // Trailing sideband envelope layout (when `VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT = 0x40` is set):
    //   [Annex-B payload (exact_raw_len bytes)]
    //   [dynamic_payload (meta_len bytes)]
    //   [Footer 12 bytes: uint8_t kind, uint8_t reserved, uint16_t max_cll_le, uint16_t max_fall_le,
    //                     uint16_t meta_len_le, char magic[4] = {'V','S','B','1'}]
    inline constexpr std::size_t kSidebandFooterBytes = 12U;
    inline constexpr std::size_t kReusableFrameArenaBytes = 4U * 1024U * 1024U;
    inline constexpr std::array<uint8_t, 4> kSidebandMagic {'V', 'S', 'B', '1'};

    bool is_valid_hex64(std::string_view sv) noexcept {
      return sv.size() == 64U && std::all_of(sv.begin(), sv.end(), [](unsigned char ch) {
        return (ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f') || (ch >= 'A' && ch <= 'F');
      });
    }

    bool equals_hex_case_insensitive(std::string_view a, std::string_view b) noexcept {
      if (a.size() != b.size()) return false;
      for (std::size_t i = 0; i < a.size(); ++i) {
        if (std::tolower(static_cast<unsigned char>(a[i])) != std::tolower(static_cast<unsigned char>(b[i])))
          return false;
      }
      return true;
    }

    uint16_t read_u16_le(const uint8_t *p) noexcept {
      return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8U);
    }

    void write_u16_le(uint8_t *p, uint16_t v) noexcept {
      p[0] = static_cast<uint8_t>(v & 0xFFU);
      p[1] = static_cast<uint8_t>((v >> 8U) & 0xFFU);
    }


    [[maybe_unused]] P2pStartupDiagnostic snapshot_pipe_p2p_diagnostic(uint64_t pipe_handle, bool strict_p2p, int err_kind) {
#if defined(VIBE_WITH_EASYTIER_FFI)
      return snapshot_pipe_p2p_diagnostic_with(pipe_handle, strict_p2p, err_kind, easytier_pipe_status_json, free_string);
#else
      (void) pipe_handle;
      return parse_p2p_startup_diagnostic_from_pipe_status({}, strict_p2p, err_kind);
#endif
    }

  }  // namespace

  std::vector<uint8_t> build_frame_with_hdr_sideband_tlv(
    std::span<const uint8_t> annex_b_bitstream, SidebandHdrKind kind,
    uint16_t max_cll_nits, uint16_t max_fall_nits, std::span<const uint8_t> dynamic_payload
  ) {
    const auto clamped_meta_len = static_cast<uint16_t>(std::min<std::size_t>(dynamic_payload.size(), 4096U));
    std::vector<uint8_t> out;
    out.reserve(annex_b_bitstream.size() + clamped_meta_len + kSidebandFooterBytes);
    out.insert(out.end(), annex_b_bitstream.begin(), annex_b_bitstream.end());
    out.insert(out.end(), dynamic_payload.begin(), dynamic_payload.begin() + clamped_meta_len);
    std::array<uint8_t, kSidebandFooterBytes> footer {};
    footer[0] = static_cast<uint8_t>(kind);
    write_u16_le(&footer[2], max_cll_nits);
    write_u16_le(&footer[4], max_fall_nits);
    write_u16_le(&footer[6], clamped_meta_len);
    std::memcpy(&footer[8], kSidebandMagic.data(), 4U);
    out.insert(out.end(), footer.begin(), footer.end());
    return out;
  }

  VibeCSpsVuiLowLatencyParams VspStreamTransport::compute_zero_reorder_sps_vui(
    uint32_t active_ltr_slots
  ) noexcept {
    VibeCSpsVuiLowLatencyParams params {};
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (vibe_compute_sps_vui_low_latency(active_ltr_slots, &params) == 0) {
      return params;
    }
#endif
    params.bitstream_restriction_flag = 1U;
    params.motion_vectors_over_pic_boundaries_flag = 1U;
    params.max_bytes_per_pic_denom = 0U;
    params.max_bits_per_mb_denom = 0U;
    params.log2_max_mv_length_horizontal = 15U;
    params.log2_max_mv_length_vertical = 15U;
    params.num_reorder_frames = 0U;
    params.max_dec_frame_buffering =
      static_cast<uint8_t>(std::clamp<uint32_t>(active_ltr_slots + 1U, 1U, 16U));
    return params;
  }

  int VspStreamTransport::connect_preflight_and_start(
    const StageLaunchConfig &cfg,
    bool live_network_connect
  ) {
    teardown();
    last_p2p_diagnostic_ = {};
    const auto connect_start = std::chrono::steady_clock::now();
    [[maybe_unused]] const auto emit_progress = [&](std::string_view phase) {
      if (!progress_cb_) return;
      const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - connect_start).count();
      progress_cb_(phase, ms > 0 ? static_cast<uint64_t>(ms) : 0ULL);
    };
    if (cfg.target_endpoint.empty() || cfg.width == 0U || cfg.height == 0U || cfg.fps_x100 == 0U) {
      return VIBE_ERR_EINVAL;
    }

    if (!cfg.pinned_server_ed25519_hex.empty() && !is_valid_hex64(cfg.pinned_server_ed25519_hex)) {
      return VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
    }
    if (!cfg.client_ed25519_pubkey_hex.empty() && !is_valid_hex64(cfg.client_ed25519_pubkey_hex)) {
      return VIBE_ERR_EINVAL;
    }

    // §5.4 Dual-Lock Anti-Self-Loopback Circuit Breaker (`CONNECT_ERR_SELF_LOOPBACK = -409`):
    if (!cfg.client_ed25519_pubkey_hex.empty() && !cfg.pinned_server_ed25519_hex.empty() &&
        equals_hex_case_insensitive(cfg.client_ed25519_pubkey_hex, cfg.pinned_server_ed25519_hex)) {
      return VSP_CONNECT_ERR_SELF_LOOPBACK;
    }

    if (!cfg.target_supports_vsp1 || cfg.pinned_server_ed25519_hex.empty()) {
      return VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
    }

#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (live_network_connect) {
      char *out_pub = nullptr;
      char *out_pkcs8 = nullptr;
      identity_handle_ = vibe_identity_generate_or_load(
        "vv-stage-worker",
        cfg.client_pkcs8_hex.empty() ? nullptr : cfg.client_pkcs8_hex.c_str(),
        &out_pub,
        &out_pkcs8
      );
      if (out_pub != nullptr) {
        const std::string_view derived_pub(out_pub);
        const bool is_self = equals_hex_case_insensitive(derived_pub, cfg.pinned_server_ed25519_hex);
        vibe_free_string(out_pub);
        if (out_pkcs8 != nullptr) {
          vibe_free_string(out_pkcs8);
        }
        if (is_self) {
          teardown();
          return VSP_CONNECT_ERR_SELF_LOOPBACK;
        }
      } else if (out_pkcs8 != nullptr) {
        vibe_free_string(out_pkcs8);
      }
      if (identity_handle_ == 0U) {
        return VIBE_ERR_EINVAL;
      }
#if defined(VIBE_WITH_EASYTIER_FFI)
      if (!cfg.easytier_pipe_json.empty() && stage_easytier_pipe_handle_ == 0U) {
        const int64_t ph = easytier_pipe_start_json(cfg.easytier_pipe_json.c_str());
        if (ph > 0) {
          stage_easytier_pipe_handle_ = static_cast<uint64_t>(ph);
          if (cfg.target_endpoint.starts_with("10.144.") || cfg.target_endpoint.starts_with("10.126.") ||
              cfg.target_endpoint.starts_with("[fd56:5350:0100:")) {
            emit_progress("mesh_route_discovery");
            // Run STUN concurrently with mesh discovery. This call never waits for a reply.
            (void)vibe_client_prewarm_mesh(cfg.target_endpoint.c_str(), cfg.pinned_server_ed25519_hex.c_str());
            const auto target_ip = std::string_view(cfg.target_endpoint).substr(0, cfg.target_endpoint.find(':'));
            for (int w = 0; w < 60; ++w) {
              const char *st_json = nullptr;
              const bool ready = easytier_pipe_status_json(stage_easytier_pipe_handle_, &st_json) == 0 &&
                                 st_json != nullptr && vibe_parse_easytier_min_route_cost(st_json) > 0 &&
                                 (!(cfg.target_endpoint.starts_with("10.144.") || cfg.target_endpoint.starts_with("10.126.")) ||
                                  std::string_view(st_json).find(target_ip) != std::string_view::npos);
              if (st_json != nullptr) free_string(st_json);
              if (ready) break;
              std::this_thread::sleep_for(std::chrono::milliseconds(50));
            }
          }
        }
      }
#endif

      // Offer the optional LAN rectangle format only to an SDR session.
      auto catalog = nlohmann::json::parse(desktop_media_catalog(cfg.width, cfg.height, cfg.enable_hdr10));
      const auto local = cfg.monitor.valid() ? cfg.monitor : DisplayPixels{cfg.width, cfg.height};
      cfg.preferences.apply(catalog, cfg.enable_hdr10, cfg.enable_duplex_mic, local.width, local.height);
      // Relay eligibility is not a session grant. Ask on the live path only.
      relay_granted_ = false;
      const auto caps = catalog.dump();
      emit_progress("quic_handshake");
      client_handle_ = vibe_client_connect_and_launch_with_catalog(
        cfg.target_endpoint.c_str(), identity_handle_, cfg.pinned_server_ed25519_hex.c_str(),
        cfg.app_id, cfg.width, cfg.height, cfg.fps_x100, cfg.target_max_bitrate_kbps,
        caps.c_str(), nullptr
      );
      const auto signed_handle = static_cast<int64_t>(client_handle_);
      if (signed_handle <= 0) {
        const int err_kind = (client_handle_ == 0U) ? vibe_take_last_connect_error_kind() : VIBE_CONNECT_ERR_KIND_NONE;
        const bool sec_rej = (signed_handle == VSP_CONNECT_ERR_SECURITY_PIN_REJECTED) ||
                             (client_handle_ == 0U && vibe_take_last_connect_security_rejected() > 0);
        last_p2p_diagnostic_ = snapshot_pipe_p2p_diagnostic(
          stage_easytier_pipe_handle_, pipe_json_is_strict_p2p_only(cfg.easytier_pipe_json), err_kind
        );
        client_handle_ = 0U;
        teardown();
        return sec_rej ? VSP_CONNECT_ERR_SECURITY_PIN_REJECTED
                       : (signed_handle < 0 ? static_cast<int>(signed_handle) : VIBE_ERR_EINVAL);
      }
      plan_ = vibe_client_performance_plan(client_handle_);
    } else
#endif
    {
      (void) live_network_connect;
    }

    mode_ = TransportProtocolMode::Vsp1QuicNative;
    active_width_ = cfg.width;
    active_height_ = cfg.height;
    active_fps_x100_ = cfg.fps_x100;
    active_bitrate_kbps_ = cfg.target_max_bitrate_kbps;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    const uint64_t host_mode = client_handle_ ? vibe_client_host_display_mode(client_handle_) : 0ULL;
    if (client_handle_) {
      const auto local = cfg.monitor.valid() ? cfg.monitor : DisplayPixels{cfg.width, cfg.height};
      cfg.preferences.resolve_launch_profile(vibe_client_active_route_cost(client_handle_), host_mode,
        local.width, local.height, plan_, active_width_, active_height_, active_fps_x100_, active_bitrate_kbps_);
    }
    const bool host_pscreen = (host_mode & (1ULL << 48U)) != 0ULL;
#else
    const bool host_pscreen = false;
#endif
    active_hdr10_ = cfg.enable_hdr10;
    remote_privacy_screen_enabled_ = host_pscreen || cfg.preferences.privacy_screen;
    remote_privacy_curtain_enabled_ = remote_privacy_screen_enabled_ || cfg.preferences.curtain;
    return 0;
  }

  int VspStreamTransport::ingest_reassembled_frame_zero_copy(
    uint8_t track_id,
    uint32_t frame_id,
    uint8_t frame_flags,
    int8_t ltr_slot,
    std::span<const uint8_t> raw_wire_frame
  ) {
    if (raw_wire_frame.empty()) {
      return VIBE_ERR_EINVAL;
    }

    std::size_t annex_b_len = raw_wire_frame.size();
    if (!client_handle_ && (frame_flags & VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT) != 0U &&
        raw_wire_frame.size() >= kSidebandFooterBytes) {
      const uint8_t *footer = raw_wire_frame.data() + (raw_wire_frame.size() - kSidebandFooterBytes);
      if (std::memcmp(footer + 8U, kSidebandMagic.data(), 4U) == 0) {
        const uint16_t meta_len = read_u16_le(footer + 6U);
        if (raw_wire_frame.size() > static_cast<std::size_t>(meta_len) + kSidebandFooterBytes) {
          annex_b_len = raw_wire_frame.size() - static_cast<std::size_t>(meta_len) - kSidebandFooterBytes;
          if (hdr_sink_) {
            VideoSidebandMetadata meta {};
            meta.kind = static_cast<SidebandHdrKind>(footer[0]);
            meta.max_content_light_level_nits = read_u16_le(footer + 2U);
            meta.max_frame_average_light_level_nits = read_u16_le(footer + 4U);
            meta.dynamic_payload = std::span<const uint8_t>(raw_wire_frame.data() + annex_b_len, meta_len);
            hdr_sink_(meta);
          }
        }
      }
    }

    const VibeCSliceView view {
      .data = raw_wire_frame.data(),
      .len = annex_b_len,
      .frame_id = frame_id,
      .track_id = track_id,
      .frame_flags = frame_flags,
      .ltr_slot = ltr_slot,
      .buffer = receive_buffer_,
      .performance_plan = plan_,
      .client_handle = client_handle_,
    };

    // The sink may only enqueue input. Reference feedback follows the
    // decoder's matching output PTS, never the return code of this call.
    if (!packet_sink_) return VIBE_ERR_EINVAL;
    const int sink_rc = packet_sink_(view);
    if (sink_rc == 0) {
      ++zero_copy_frames_submitted_;
    }
    return sink_rc;
  }

  int VspStreamTransport::pump_live_video_and_telemetry_once() {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ == 0U) {
      return 0;
    }
#if defined(VIBE_HAS_FFMPEG)
    if (!video_pool_) {
      video_pool_ = av_buffer_pool_init(kReusableFrameArenaBytes + AV_INPUT_BUFFER_PADDING_SIZE, nullptr);
      if (!video_pool_) return VIBE_ERR_ENOSPC;
    }
    if (receive_buffer_ && !av_buffer_is_writable(receive_buffer_)) av_buffer_unref(&receive_buffer_);
    if (!receive_buffer_) receive_buffer_ = av_buffer_pool_get(video_pool_);
    if (!receive_buffer_) return VIBE_ERR_ENOSPC;
    auto *arena = receive_buffer_->data;
#else
    if (rx_frame_arena_.empty()) rx_frame_arena_.resize(kReusableFrameArenaBytes);
    auto *arena = rx_frame_arena_.data();
#endif
    uint8_t track_id = 0U;
    uint32_t frame_id = 0U;
    uint8_t frame_flags = 0U;
    int8_t ltr_slot = -1;
    const std::ptrdiff_t popped = vibe_client_pop_video_frame(
      client_handle_, &track_id, &frame_id, &frame_flags, &ltr_slot, arena, kReusableFrameArenaBytes
    );
    if (popped <= 0) return static_cast<int>(popped);
#if defined(VIBE_HAS_FFMPEG)
    std::memset(arena + popped, 0, AV_INPUT_BUFFER_PADDING_SIZE);
#endif
    const int rc = ingest_reassembled_frame_zero_copy(
      track_id, frame_id, frame_flags, ltr_slot,
      std::span<const uint8_t>(arena, static_cast<std::size_t>(popped))
    );
    return rc < 0 ? rc : 1;
#else
    return 0;
#endif
  }

  int VspStreamTransport::send_pointer_key_wheel(
    uint8_t track_id, uint32_t seq, int32_t x_or_dx, int32_t y_or_dy,
    uint8_t pointer_mode_flags, int16_t wheel_v_120, int16_t wheel_h_120,
    uint32_t button_flags, bool has_key_edge, bool edge_is_down,
    uint8_t edge_gen, uint16_t edge_vk_code
  ) noexcept {
    if (mode_ == TransportProtocolMode::Disconnected) return VIBE_ERR_EINVAL;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_pointer_key_and_wheel(
        client_handle_, track_id, seq, x_or_dx, y_or_dy, pointer_mode_flags,
        wheel_v_120, wheel_h_120, button_flags,
        has_key_edge ? 1U : 0U, edge_is_down ? 1U : 0U, edge_gen, edge_vk_code
      );
    }
#else
    (void) track_id; (void) seq; (void) x_or_dx; (void) y_or_dy;
    (void) pointer_mode_flags; (void) wheel_v_120; (void) wheel_h_120; (void) button_flags;
    (void) has_key_edge; (void) edge_is_down; (void) edge_gen; (void) edge_vk_code;
#endif
    return 0;
  }

  int VspStreamTransport::reconfigure_live_video(
    uint32_t width, uint32_t height, uint32_t fps_x100, uint32_t bitrate_kbps, bool enable_hdr10
  ) noexcept {
    if (width < 320 || width > 4096 || height < 240 || height > 4096 || fps_x100 < 1500 || fps_x100 > 24000 ||
        bitrate_kbps < 1500 || bitrate_kbps > 250000) {
      return VIBE_ERR_EINVAL;
    }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      uint32_t tier = 0;
      const uint32_t reason = width != active_width_ || height != active_height_ ? 1U
                            : (fps_x100 != active_fps_x100_ ? 2U : 3U);
      const auto rc = vibe_client_reconfigure_session_ex(
        client_handle_, 0U, width, height, fps_x100, 0U,
        enable_hdr10 ? 1U : 0U, 0U, 0U, bitrate_kbps, reason, &tier
      );
      if (rc < 0) return rc;
      plan_ = vibe_client_performance_plan(client_handle_);
    }
#endif
    active_width_ = width;
    active_height_ = height;
    active_fps_x100_ = fps_x100;
    active_bitrate_kbps_ = bitrate_kbps;
    active_hdr10_ = enable_hdr10;
    return 0;
  }

  int VspStreamTransport::set_remote_privacy_curtain(bool enabled) noexcept {
    if (remote_privacy_screen_enabled_ && !enabled) {
      return VIBE_ERR_EINVAL;
    }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ == 0U || vibe_client_set_privacy_curtain(client_handle_, enabled) != 0)
      return VIBE_ERR_EINVAL;
#endif
    remote_privacy_curtain_enabled_ = enabled;
    return 0;
  }

  int VspStreamTransport::set_remote_privacy_screen(bool enabled, bool restore_curtain) noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ == 0U ||
        vibe_client_set_privacy_screen(client_handle_, enabled, restore_curtain) != 0) {
      return VIBE_ERR_EINVAL;
    }
#endif
    remote_privacy_screen_enabled_ = enabled;
    remote_privacy_curtain_enabled_ = enabled || restore_curtain;
    return 0;
  }

  int VspStreamTransport::set_remote_audio_output_mode(uint32_t mode) noexcept {
    if (mode > VSP_AUDIO_OUTPUT_BOTH) return VIBE_ERR_EINVAL;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ == 0U || vibe_client_set_audio_output_mode(client_handle_, mode) != 0) {
      return VIBE_ERR_EINVAL;
    }
#endif
    return 0;
  }

  void VspStreamTransport::drop_client_for_reconnect() noexcept {
    plan_ = 0;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      vibe_client_drop_abrupt(client_handle_);
      client_handle_ = 0U;
    }
#endif
  }

  std::future<VspStreamTransport::ReconnectAttemptOutcome> VspStreamTransport::start_async_reconnect(
    const StageLaunchConfig &base_cfg,
    const StagePreferences &live_prefs,
    DisplayPixels monitor
  ) const {
    const uint64_t id_handle = identity_handle_;
    if (!monitor.valid()) monitor = base_cfg.monitor;
    if (!monitor.valid()) monitor = {base_cfg.width, base_cfg.height};
    const bool native = live_prefs.resolution == "native";
    const uint32_t req_w = native ? monitor.width : (active_width_ ? active_width_ : base_cfg.width);
    const uint32_t req_h = native ? monitor.height : (active_height_ ? active_height_ : base_cfg.height);
    const uint32_t req_fps = active_fps_x100_ ? active_fps_x100_ : base_cfg.fps_x100;
    const uint32_t req_kbps = active_bitrate_kbps_ ? active_bitrate_kbps_ : base_cfg.target_max_bitrate_kbps;
    const bool req_hdr = active_hdr10_;
    const bool req_mic = base_cfg.enable_duplex_mic;
    const uint32_t app_id = base_cfg.app_id;
    const std::string target_ep = base_cfg.target_endpoint;
    const std::string pinned_hex = base_cfg.pinned_server_ed25519_hex;
    [[maybe_unused]] const uint64_t pipe_handle = stage_easytier_pipe_handle_;
    [[maybe_unused]] const bool strict_p2p = pipe_json_is_strict_p2p_only(base_cfg.easytier_pipe_json);
    [[maybe_unused]] const bool allow_relay = relay_granted_ && !base_cfg.easytier_pipe_json.empty() && !strict_p2p;

    return std::async(std::launch::async, [=]() -> ReconnectAttemptOutcome {
      ReconnectAttemptOutcome out {0U, 0U, req_kbps, req_w, req_h, req_fps, VIBE_ERR_EINVAL, {}};
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (id_handle == 0U || target_ep.empty() || pinned_hex.empty()) return out;
      auto catalog = nlohmann::json::parse(desktop_media_catalog(req_w, req_h, req_hdr));
      live_prefs.apply(catalog, req_hdr, req_mic, monitor.width, monitor.height);
      if (allow_relay) catalog["allowSingleSessionRelay"] = true;
      const auto caps = catalog.dump();
      const uint64_t h = vibe_client_connect_and_launch_with_catalog(
        target_ep.c_str(), id_handle, pinned_hex.c_str(),
        app_id, req_w, req_h, req_fps, req_kbps, caps.c_str(), nullptr
      );
      const auto sh = static_cast<int64_t>(h);
      if (sh < 0) {
        out.p2p_diagnostic = snapshot_pipe_p2p_diagnostic(pipe_handle, strict_p2p, VIBE_CONNECT_ERR_KIND_NONE);
        out.err_code = static_cast<int>(sh);
        return out;
      }
      if (h == 0U) {
        const int err_kind = vibe_take_last_connect_error_kind();
        out.p2p_diagnostic = snapshot_pipe_p2p_diagnostic(pipe_handle, strict_p2p, err_kind);
        out.err_code = vibe_take_last_connect_security_rejected() > 0
          ? VSP_CONNECT_ERR_SECURITY_PIN_REJECTED
          : VSP_ERR_CONNECTION_TIMED_OUT;
        return out;
      }
      out.client_handle = h;
      out.plan = vibe_client_performance_plan(h);
      out.err_code = 0;
      live_prefs.resolve_launch_profile(vibe_client_active_route_cost(h), vibe_client_host_display_mode(h),
        monitor.width, monitor.height, out.plan, out.width, out.height, out.fps_x100, out.target_bitrate_kbps);
#else
      (void) id_handle; (void) live_prefs; (void) req_hdr; (void) req_mic; (void) app_id;
#endif
      return out;
    });
  }

  void VspStreamTransport::adopt_reconnected_client(const ReconnectAttemptOutcome &outcome) noexcept {
    if (outcome.client_handle == 0U) return;
    client_handle_ = outcome.client_handle;
    plan_ = outcome.plan;
    active_width_ = outcome.width;
    active_height_ = outcome.height;
    active_fps_x100_ = outcome.fps_x100;
    active_bitrate_kbps_ = outcome.target_bitrate_kbps;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    remote_privacy_screen_enabled_ = (vibe_client_host_display_mode(client_handle_) & (1ULL << 48U)) != 0ULL;
    if (remote_privacy_screen_enabled_) remote_privacy_curtain_enabled_ = true;
#endif
    mode_ = TransportProtocolMode::Vsp1QuicNative;
  }

  int VspStreamTransport::send_duplex_mic_frame(
    uint16_t mic_seq, bool hw_aec_active, bool vad_speech, bool is_g711_vm_fallback,
    uint32_t render_ref_seq, uint32_t echo_delay_us, std::span<const uint8_t> encoded_payload
  ) noexcept {
    if (encoded_payload.empty()) return VIBE_ERR_EINVAL;
    uint8_t flags = (hw_aec_active ? VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE : 0U)
                  | (vad_speech ? VSP_MIC_FLAG_VAD_SPEECH : 0U)
                  | (is_g711_vm_fallback ? VSP_MIC_FLAG_CODEC_G711_VM : VSP_MIC_FLAG_OPUS_INBAND_FEC);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_uplink_mic_with_flags(
        client_handle_, mic_seq, flags, render_ref_seq, echo_delay_us,
        encoded_payload.data(), encoded_payload.size()
      );
    }
#else
    (void) mic_seq; (void) render_ref_seq; (void) echo_delay_us;
#endif
    return static_cast<int>(flags);
  }

  int VspStreamTransport::send_ime_utf8_commit(const char *utf8_text) noexcept {
    if (utf8_text == nullptr || utf8_text[0] == '\0') return VIBE_ERR_EINVAL;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_ime_commit(client_handle_, utf8_text);
    }
#endif
    return 0;
  }

  int VspStreamTransport::send_key_all_up(uint32_t sync_seq) noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_key_all_up_sync(client_handle_, 0U, sync_seq);
    }
#else
    (void) sync_seq;
#endif
    return 0;
  }

  int VspStreamTransport::send_gamepad_state(
    uint8_t cid, uint32_t seq, uint32_t btns, uint8_t lt, uint8_t rt,
    int16_t lx, int16_t ly, int16_t rx, int16_t ry
  ) noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_gamepad_state(client_handle_, cid, seq, btns, lt, rt, lx, ly, rx, ry);
    }
#else
    (void) cid; (void) seq; (void) btns; (void) lt; (void) rt;
    (void) lx; (void) ly; (void) rx; (void) ry;
#endif
    return 0;
  }

  void VspStreamTransport::teardown_impl(bool abrupt) noexcept {
    plan_ = 0;
#if defined(VIBE_HAS_FFMPEG)
    av_buffer_unref(&receive_buffer_);
    av_buffer_pool_uninit(&video_pool_);
#endif
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      if (abrupt) vibe_client_drop_abrupt(client_handle_); else vibe_client_close(client_handle_);
      client_handle_ = 0U;
    }
    if (identity_handle_ != 0U) { vibe_identity_destroy(identity_handle_); identity_handle_ = 0U; }
#else
    (void) abrupt;
#endif
#if defined(VIBE_WITH_EASYTIER_FFI)
    if (stage_easytier_pipe_handle_ != 0U) { easytier_pipe_stop(stage_easytier_pipe_handle_); stage_easytier_pipe_handle_ = 0U; }
#endif
    mode_ = TransportProtocolMode::Disconnected;
  }

  void VspStreamTransport::teardown() noexcept { teardown_impl(false); }
  void VspStreamTransport::teardown_abrupt() noexcept { teardown_impl(true); }

}  // namespace vibe::stage
