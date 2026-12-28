int VspStreamTransport::set_remote_privacy_curtain(bool enabled) noexcept {
  if (remote_privacy_screen_enabled() && !enabled) {
    return VIBE_ERR_EINVAL;
  }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (client_handle_ == 0U || vibe_client_set_privacy_curtain(client_handle_, enabled) != 0) {
    return VIBE_ERR_EINVAL;
  }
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
  if (mode > VSP_AUDIO_OUTPUT_BOTH) {
    return VIBE_ERR_EINVAL;
  }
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
  if (!monitor.valid()) {
    monitor = base_cfg.monitor;
  }
  if (!monitor.valid()) {
    monitor = {base_cfg.width, base_cfg.height};
  }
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
    if (id_handle == 0U || target_ep.empty() || pinned_hex.empty())
      return out;
    auto catalog = nlohmann::json::parse(desktop_media_catalog(req_w, req_h, req_hdr));
    live_prefs.apply(catalog, req_hdr, req_mic, monitor.width, monitor.height);
    if (allow_relay)
      catalog["allowSingleSessionRelay"] = true;
    const auto caps = catalog.dump();
    const uint64_t h = vibe_client_connect_and_launch_with_catalog(
      target_ep.c_str(),
      id_handle,
      pinned_hex.c_str(),
      app_id,
      req_w,
      req_h,
      req_fps,
      req_kbps,
      caps.c_str(),
      nullptr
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
      out.err_code = vibe_take_last_connect_security_rejected() > 0 ? VSP_CONNECT_ERR_SECURITY_PIN_REJECTED : VSP_ERR_CONNECTION_TIMED_OUT;
      return out;
    }
    out.client_handle = h;
    out.plan = vibe_client_performance_plan(h);
    out.err_code = 0;
    live_prefs.resolve_launch_profile(vibe_client_active_route_cost(h), vibe_client_host_display_mode(h), monitor.width, monitor.height, out.plan, out.width, out.height, out.fps_x100, out.target_bitrate_kbps);
#else
    (void) id_handle;
    (void) live_prefs;
    (void) req_hdr;
    (void) req_mic;
    (void) app_id;
#endif
    return out;
  });
}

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

void VspStreamTransport::teardown_impl(bool abrupt) noexcept {
  plan_ = 0;
#if defined(VIBE_HAS_FFMPEG)
  av_buffer_unref(&receive_buffer_);
  av_buffer_pool_uninit(&video_pool_);
#endif
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (client_handle_ != 0U) {
    if (abrupt) {
      vibe_client_drop_abrupt(client_handle_);
    } else {
      vibe_client_close(client_handle_);
    }
    client_handle_ = 0U;
  }
  if (identity_handle_ != 0U) {
    vibe_identity_destroy(identity_handle_);
    identity_handle_ = 0U;
  }
#else
  (void) abrupt;
#endif
#if defined(VIBE_WITH_EASYTIER_FFI)
  if (stage_easytier_pipe_handle_ != 0U) {
    easytier_pipe_stop(stage_easytier_pipe_handle_);
    stage_easytier_pipe_handle_ = 0U;
  }
#endif
  mode_ = TransportProtocolMode::Disconnected;
}

void VspStreamTransport::teardown() noexcept {
  teardown_impl(false);
}

void VspStreamTransport::teardown_abrupt() noexcept {
  teardown_impl(true);
}
