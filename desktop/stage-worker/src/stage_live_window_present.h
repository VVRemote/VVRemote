#if defined(VIBE_HAS_DEAR_IMGUI)
if (show_hud || local_overlay || output.has_patch()) {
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
  } else if (show_connection) {
    draw_connection_status(hud, win_w, win_h, retry_seconds, link_stalled, ready && awaiting_picture, first_frame_retries > 0, host_updating, display_phase);
  }

  if (!relay_choice.visible() && (hud.is_expanded() || top_hover || pass.alert_badge_visible)) {
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
    const panel::RouteBadge route {reconnecting ? ::vv::ui::resuming() : controls.route_label(), ready && !reconnecting && !link_stalled && controls.route_known()};
    const bool muted = controls.muted();
    const bool stretch = controls.stretch();
  #else
    const panel::RouteBadge route {::vv::ui::direct(), ready && !reconnecting && !link_stalled};
    const bool muted = false;
    const bool stretch = false;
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
                          stretch);
    }
  #if defined(VIBE_WITH_VSP_QUIC_FFI)
    if (changes.mute) {
      controls.toggle_mute();
    }
    if (changes.fit) {
      controls.toggle_fit();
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
}

if (reconnect_dial.valid()) {
  const auto leftover = reconnect_dial.get();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
  if (leftover.client_handle != 0U) {
    vibe_client_drop_abrupt(leftover.client_handle);
  }
#else
  (void) leftover;
#endif
}
#if defined(VIBE_WITH_VSP_QUIC_FFI)
controls.input.close(transport);
controls.microphone.close();
controls.cursor.release();
if (result == VSP_ERR_CONNECTION_TIMED_OUT || result == VSP_ERR_HOST_DISCONNECTED || link_stalled) {
  transport.teardown_abrupt();
} else {
  transport.teardown();
}
#endif
SDL_StopTextInput();
if (relative_mouse_locked) {
  (void) SDL_SetRelativeMouseMode(SDL_FALSE);
}
metrics = frame_budget.metrics();
output.close();
ImGui::DestroyContext();
SDL_DestroyWindow(window);
if (audio_dev != 0U) {
  SDL_CloseAudioDevice(audio_dev);
}
SDL_Quit();
return result;
