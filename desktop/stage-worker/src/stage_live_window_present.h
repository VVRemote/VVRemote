bool local_overlay = reconnecting || link_stalled, switching_video = reconnecting;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
if (ready && !reconnecting) {
  if (controls.update_experiments()) {
    surface = nullptr;
    output.clear_patch();
    video_decoder.restart_stream();
    frame_budget.reset(hud_model.fps_x100 / 100U);
    redraw = true;
  }
  switching_video = controls.pause_video();
  redraw |= controls.cursor.update(transport.raw_client_handle(), output, relay_choice.visible() || top_hover || hud.is_expanded() || minimap.hovered(), relative_mouse_locked, window, dst_rect);
  redraw |= controls.tick(presented_frames, video_decoder.last_decode_dur_us(), hud_model.latest_e2e, hud.is_expanded());
  if (controls.sync_route_tier_profile(hud_model, monitor_w, monitor_h)) {
    frame_budget.reset(hud_model.fps_x100 / 100U);
    hud.update_telemetry(hud_model);
    redraw = true;
  }
  local_overlay |= controls.stats() || controls.has_quality_hint() || controls.cursor.visible() || controls.microphone.active();
  if (!controls.debug()) {
    hud_model.latest_e2e = {};
  } else if (redraw) {
    hud.update_telemetry(hud_model);
  }
}
#endif
// One decode per iteration keeps input responsive. Never destroy
// reference order just to catch up with the display.
auto deadline = frame_budget.begin(Clock::now(), awaiting_picture);
const int pump_rc = switching_video ? 0 : transport.pump_live_video_and_telemetry_once();
if (pump_rc > 0 && link_stalled) {
  link_stalled = false;
  redraw = true;
}
if (pump_rc < 0) {
  if (pump_rc == VSP_ERR_HOST_DISCONNECTED) {
    result = VSP_ERR_HOST_DISCONNECTED;
    break;
  }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (controls.rollback()) {
    continue;
  }
#endif
  if (pump_rc != VIBE_ERR_ENOSPC && pump_rc != VIBE_ERR_EINVAL && begin_reconnect(pump_rc)) {
    continue;
  }
  result = pump_rc;
  break;
}
const bool fresh = video_decoder.has_new_frame();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
if (awaiting_picture && !switching_video && !fresh && now_tp >= retry_at && first_frame_retries < 3) {
  // An idle host may have sent just one IDR before the renderer was ready.
  ++first_frame_retries;
  retry_at = now_tp + std::chrono::milliseconds(first_frame_retries == 1 ? 1400 : 2200);
  (void) vibe_client_request_video_repair(transport.raw_client_handle());
  if (first_frame_retries == 1) {
    redraw = true;
  }
}
#endif
if (fresh) {
  output.clear_patch();
  surface = &video_decoder.consume_latest_surface();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (surface->decode_us) {
    const auto age = surface->queue_us;
    if (age >= 0) {
      deadline.start = std::min(deadline.start, Clock::now() - std::chrono::duration_cast<Clock::duration>(std::chrono::microseconds(age + surface->decode_us)));
    }
  }
#endif
  picture.width = surface->width;
  picture.height = surface->height;
  picture.compressed = surface->logical_width != 0;
  picture.decode_us = surface->decode_us;
  tex_w = surface->logical_width ? surface->logical_width : surface->width;
  tex_h = surface->logical_height ? surface->logical_height : surface->height;
}
const auto finish_picture = [&](bool submitted) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (fresh && surface && surface->decode_us)
    (void) vibe_client_video_stage(transport.raw_client_handle(), surface->track_id, surface->frame_id, submitted ? 2 : 3, 0);
#else
  (void) submitted;
#endif
  if (!submitted && fresh)
    surface = nullptr;
};
const bool patch = !switching_video && !fresh && ready && surface && !launch_cfg.enable_hdr10 &&
                   output.poll_patch(transport.raw_client_handle(), surface->frame_id);
const auto wait_media = [&]() {
  if (reconnecting) {
    SDL_Delay(16);
    return true;
  }
  if (switching_video) {
    SDL_Delay(4);
    return true;
  }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (transport.raw_client_handle()) {
    const int wrc = vibe_client_wait_video(transport.raw_client_handle(), 5);
    if (wrc == VSP_ERR_HOST_DISCONNECTED) {
      result = VSP_ERR_HOST_DISCONNECTED;
      return false;
    }
    if (wrc < 0) {
      return begin_reconnect(wrc);
    }
    const bool now_stalled = (wrc == VSP_WAIT_LINK_STALLED);
    if (now_stalled != link_stalled) {
      link_stalled = now_stalled;
      redraw = true;
    }
    return true;
  }
#endif
  SDL_Delay(2);
  return true;
};
auto display_phase = StageDisplayTransition::Off;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
if (!reconnecting && !link_stalled && !hud.is_expanded()) {
  display_phase = controls.display_transition.phase(now_tp);
}
#endif
redraw |= display_phase != last_display_phase;
last_display_phase = display_phase;
const bool show_connection = relay_choice.visible() || display_phase != StageDisplayTransition::Off ||
                             (!fresh && (awaiting_picture || reconnecting || link_stalled));
if (reconnecting) {
  const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(reconnect_deadline - now_tp);
  const int remaining = std::max(1, static_cast<int>((ms.count() + 999) / 1000));
  redraw |= retry_seconds != remaining;
  retry_seconds = remaining;
} else {
  retry_seconds = 0;
}
const bool window_paused =
  (SDL_GetWindowFlags(window) & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN)) != 0U;
if (window_paused) {
  was_window_paused = true;
  finish_picture(false);
  if (patch) {
    output.clear_patch();
  }
  redraw = false;
  if (!wait_media()) {
    break;
  }
  continue;
}
if (was_window_paused) {
  was_window_paused = false;
  redraw = true;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (ready && !reconnecting && !surface && transport.raw_client_handle()) {
    (void) vibe_client_request_video_repair(transport.raw_client_handle());
  }
#endif
}
if (!fresh && !surface && ready && !show_connection) {
  if (!wait_media()) {
    break;
  }
  continue;
}
// The connecting message is static. Don't redraw it at the input
// polling rate when neither video nor an interactive HUD is present.
if (show_connection && !fresh && !patch && drew_hud && !redraw && !top_hover && !hud.is_expanded()) {
  if (!wait_media()) {
    break;
  }
  continue;
}
// SDL does not always send a resize when Windows changes only the DPI.
#if defined(_WIN32) && defined(VIBE_HAS_DEAR_IMGUI)
if ((hud.is_expanded() || top_hover || show_connection || local_overlay || needs_minimap(win_w, win_h, from_sdl_rect(dst_rect))) && now_tp >= next_dpi_check) {
  refresh_window_dpi_scale(false);
  next_dpi_check = now_tp + std::chrono::milliseconds(500);
}
#endif
// The operating system is only queried while a themed surface is visible.
// No registry or desktop settings calls run on the normal video path.
if ((hud.is_expanded() || top_hover || show_connection || needs_minimap(win_w, win_h, from_sdl_rect(dst_rect))) && hud.theme_mode() == HudThemeMode::System && now_tp >= next_theme_check) {
  hud.set_system_palette(system_palette());
  next_theme_check = now_tp + std::chrono::seconds(1);
}
const HudPassOutput pass = hud.begin_and_record_same_swapchain_pass(static_cast<uint32_t>(win_w));
const bool show_hud = pass.gpu_pass_recorded || top_hover || show_connection;
if (!fresh && !patch && !redraw && !show_hud && !drew_hud) {
  if (!pump_rc && !wait_media()) {
    break;
  }
  continue;
}
const auto before_draw = Clock::now();
if ((fresh || patch) && !deadline.admits(before_draw)) {
  frame_budget.observe(deadline, before_draw);
  finish_picture(false);
  if (patch) {
    output.clear_patch();
  }
  continue;
}
const SDL_Rect dst = video_rect(win_w, win_h);
const auto draw = output.draw(video_decoder, surface, fresh, dst);
if (draw == StageVideoOutput::Result::Failed) {
  result = VIBE_ERR_EINVAL;
  break;
}
if (draw == StageVideoOutput::Result::Busy) {
  finish_picture(false);
  redraw = false;
  if (!wait_media()) {
    break;
  }
  continue;
}
redraw = false;
drew_hud = show_hud;
#if defined(VIBE_HAS_DEAR_IMGUI)
minimap.clear_layout();
if (show_hud || local_overlay || output.has_patch() || needs_minimap(win_w, win_h, from_sdl_rect(dst))) {
  apply_stitch_hud_style(hud, static_cast<uint32_t>(win_w));
  output.new_hud_frame();
  ImGui::NewFrame();
  output.draw_patch(dst);
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (ready) {
    controls.cursor.draw(output, dst, hud.dpi_scale(), tex_w, tex_h);
    controls.draw_summary(win_w, win_h, !show_connection && !hud.is_expanded() && !top_hover);
  }
  #endif

  if (relay_choice.visible()) {
    if (relay_choice.draw(win_w, win_h, hud.dpi_scale(), launch_cfg.preferences.effective_bitrate_for_tier(kRouteTierRelay))) {
      (void) hud.handle_hotkey(true, true, true, 'Q');
    }
  }
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
  else if (privacy.visible() && awaiting_picture && !fresh && !reconnecting && !link_stalled) {
    if (privacy.draw(transport.raw_client_handle(), win_w, win_h, hud.dpi_scale())) {
      (void) hud.handle_hotkey(true, true, true, 'Q');
    }
  }
  #endif
  else if (show_connection) {
    draw_connection_status(hud, win_w, win_h, retry_seconds, link_stalled, ready && awaiting_picture, first_frame_retries > 0, host_updating, display_phase);
  }

  if (!relay_choice.visible() && !awaiting_picture && (hud.is_expanded() || top_hover || pass.alert_badge_visible)) {
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
    const panel::RouteBadge route {reconnecting ? ::vv::ui::resuming() : controls.route_label(), ready && !reconnecting && !link_stalled && controls.route_known()};
    const bool muted = controls.muted();
  #else
    const panel::RouteBadge route {::vv::ui::direct(), ready && !reconnecting && !link_stalled};
    const bool muted = false;
  #endif
    panel::Changes changes;
    bool toggle_lock = false;
    if (!hud.is_expanded()) {
      menu.toolbar(hud, pass, route, picture.width ? picture.width : hud_model.width, picture.height ? picture.height : hud_model.height, is_fullscreen, changes, muted);
    } else {
      const auto fb = ImGui::GetIO().DisplayFramebufferScale;
      picture.output_width = uint32_t(std::round(dst.w * fb.x));
      picture.output_height = uint32_t(std::round(dst.h * fb.y));
      changes = menu.draw(hud, route, is_fullscreen, relative_mouse_locked || resume_capture, ready && !reconnecting, emit_key_edge, [&](panel::Page page) {
        if (page == panel::Page::Controls) {
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
          toggle_lock = panel::control_page(hud, controls, transport, hud_model, picture, monitor, relative_mouse_locked || resume_capture, [&] {
            frame_budget.reset(hud_model.fps_x100 / 100U);
            hud.update_telemetry(hud_model);
          });
        } else if (page == panel::Page::Network) {
          panel::network_page(controls, transport, relay_choice, picture, hud_model, video_decoder.active_decoder_label().c_str());
  #else
          panel::image_details(picture, video_decoder.active_decoder_label().c_str());
  #endif
        } else if (page == panel::Page::Shortcuts) {
          if (ImGui::Button("Ctrl + Alt + Del", {-1, 0})) {
            (void) hud.trigger_send_ctrl_alt_del();
            send_ctrl_alt_del_combo();
          }
        }
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
        controls.draw_notice();
  #endif
      },
                          muted,
                          &viewport);
    }
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (changes.mute) {
      controls.toggle_mute();
    }
    if (changes.viewport) {
      controls.save_viewport(viewport);
    }
  #endif
    if (changes.theme) {
      publish_appearance();
    }
    if (changes.fullscreen) {
      (void) SDL_SetWindowFullscreen(window, is_fullscreen ? 0U : Uint32(SDL_WINDOW_FULLSCREEN_DESKTOP));
    }
    if (changes.capture || toggle_lock) {
      resume_capture = !(relative_mouse_locked || resume_capture);
      menu.close(hud);
    }
  }
  minimap.draw(win_w, win_h, from_sdl_rect(dst), viewport, pass.calibrated_theme, hud.dpi_scale(), !show_connection && !hud.is_expanded() && !relative_mouse_locked && !relay_choice.visible());
  ImGui::Render();
  output.draw_hud();
}
#endif

auto admission = Clock::now();
const auto presented = output.present((fresh || patch) ? &deadline : nullptr, admission);
if (fresh || patch) {
  if (presented == StageVideoOutput::Result::Ready || !deadline.admits(admission)) {
    frame_budget.observe(deadline, admission);
  }
  if (presented != StageVideoOutput::Result::Ready) {
    finish_picture(false);
    if (patch) {
      output.clear_patch();
    }
  } else {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (fresh) {
      finish_picture(true);
      controls.new_picture();
    }
    if (fresh || patch) {
      controls.display_transition.presented(Clock::now());
    }
#endif
    if (fresh) {
      awaiting_picture = false;
      ++presented_frames;
    }
    if (!ready) {
      ready = true;
      on_first_present();
    }
  }
}
if (presented == StageVideoOutput::Result::Failed) {
  result = VIBE_ERR_EINVAL;
  break;
}
if (!fresh && !patch && !wait_media()) {
  break;
}
