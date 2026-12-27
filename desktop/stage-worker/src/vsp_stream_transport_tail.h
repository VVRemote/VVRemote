#pragma once

namespace vibe::stage {

  void VspStreamTransport::adopt_reconnected_client(const ReconnectAttemptOutcome &outcome) noexcept {
    if (outcome.client_handle == 0U) {
      return;
    }
    client_handle_ = outcome.client_handle;
    plan_ = outcome.plan;
    active_width_ = outcome.width;
    active_height_ = outcome.height;
    active_fps_x100_ = outcome.fps_x100;
    active_bitrate_kbps_ = outcome.target_bitrate_kbps;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    remote_privacy_screen_enabled_ = (vibe_client_host_display_mode(client_handle_) & (1ULL << 48U)) != 0ULL;
    if (remote_privacy_screen_enabled_) {
      remote_privacy_curtain_enabled_ = true;
    }
#endif
    mode_ = TransportProtocolMode::Vsp1QuicNative;
  }

  int VspStreamTransport::send_duplex_mic_frame(
    uint16_t mic_seq,
    bool hw_aec_active,
    bool vad_speech,
    bool is_g711_vm_fallback,
    uint32_t render_ref_seq,
    uint32_t echo_delay_us,
    std::span<const uint8_t> encoded_payload
  ) noexcept {
    if (encoded_payload.empty()) {
      return VIBE_ERR_EINVAL;
    }
    uint8_t flags = (hw_aec_active ? VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE : 0U) | (vad_speech ? VSP_MIC_FLAG_VAD_SPEECH : 0U) | (is_g711_vm_fallback ? VSP_MIC_FLAG_CODEC_G711_VM : VSP_MIC_FLAG_OPUS_INBAND_FEC);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_uplink_mic_with_flags(
        client_handle_,
        mic_seq,
        flags,
        render_ref_seq,
        echo_delay_us,
        encoded_payload.data(),
        encoded_payload.size()
      );
    }
#else
    (void) mic_seq;
    (void) render_ref_seq;
    (void) echo_delay_us;
#endif
    return static_cast<int>(flags);
  }

  int VspStreamTransport::send_ime_utf8_commit(const char *utf8_text) noexcept {
    if (utf8_text == nullptr || utf8_text[0] == '\0') {
      return VIBE_ERR_EINVAL;
    }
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
    uint8_t cid,
    uint32_t seq,
    uint32_t btns,
    uint8_t lt,
    uint8_t rt,
    int16_t lx,
    int16_t ly,
    int16_t rx,
    int16_t ry
  ) noexcept {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      return vibe_client_send_gamepad_state(client_handle_, cid, seq, btns, lt, rt, lx, ly, rx, ry);
    }
#else
    (void) cid;
    (void) seq;
    (void) btns;
    (void) lt;
    (void) rt;
    (void) lx;
    (void) ly;
    (void) rx;
    (void) ry;
#endif
    return 0;
  }

  void VspStreamTransport::teardown() noexcept {
    plan_ = 0;
#if defined(VIBE_HAS_FFMPEG)
    av_buffer_unref(&receive_buffer_);
    av_buffer_pool_uninit(&video_pool_);
#endif
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      vibe_client_close(client_handle_);
      client_handle_ = 0U;
    }
    if (identity_handle_ != 0U) {
      vibe_identity_destroy(identity_handle_);
      identity_handle_ = 0U;
    }
#endif
#if defined(VIBE_WITH_EASYTIER_FFI)
    if (stage_easytier_pipe_handle_ != 0U) {
      easytier_pipe_stop(stage_easytier_pipe_handle_);
      stage_easytier_pipe_handle_ = 0U;
    }
#endif
    mode_ = TransportProtocolMode::Disconnected;
  }

  void VspStreamTransport::teardown_abrupt() noexcept {
    plan_ = 0;
#if defined(VIBE_HAS_FFMPEG)
    av_buffer_unref(&receive_buffer_);
    av_buffer_pool_uninit(&video_pool_);
#endif
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (client_handle_ != 0U) {
      vibe_client_drop_abrupt(client_handle_);
      client_handle_ = 0U;
    }
    if (identity_handle_ != 0U) {
      vibe_identity_destroy(identity_handle_);
      identity_handle_ = 0U;
    }
#endif
#if defined(VIBE_WITH_EASYTIER_FFI)
    if (stage_easytier_pipe_handle_ != 0U) {
      easytier_pipe_stop(stage_easytier_pipe_handle_);
      stage_easytier_pipe_handle_ = 0U;
    }
#endif
    mode_ = TransportProtocolMode::Disconnected;
  }

}  // namespace vibe::stage
