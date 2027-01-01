/**
 * @file desktop/stage-worker/src/stage_live_window.cpp
 * @brief Implementation of `run_live_stage_session_window` (SDL2 + FFmpeg YUV/NV12 GPU texture + Dear ImGui).
 */
#include "ui_messages.h"
#include "stage_live_window.h"
#include "stage_decode_recovery.h"
#include "stage_video_output.h"
#include "stage_controls.h"
#include "stage_relay_consent.h"
#include "stage_privacy_recovery.h"
#include "stage_drawer_layout.h"
#include "stage_minimap.h"
#include "stage_display_transition.h"
#include "stage_session_control.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <filesystem>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

#if defined(VIBE_HAS_SDL2)
  #ifndef SDL_MAIN_HANDLED
    #define SDL_MAIN_HANDLED
  #endif
  #include <SDL.h>
  #if defined(_WIN32)
    #include <SDL_syswm.h>
  #endif
  #include "stage_window_icon.h"
  #include "stage_keymap.h"
#endif

#if defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_DEAR_IMGUI)
  #include <imgui.h>
  #include <backends/imgui_impl_sdl2.h>
  #include "stage_hud_style.h"
  #include "stage_theme_menu.h"
  #include "stage_session_panel.h"
  #include "stage_capture_controls.h"
  #include "stage_audio_playback.h"
#endif

namespace vibe::stage {

#if defined(VIBE_HAS_SDL2)
  namespace {
    uint32_t sdl_mouse_button_bit(uint8_t sdl_btn) noexcept {
      switch (sdl_btn) {
        case SDL_BUTTON_LEFT: return (1U << 0U);
        case SDL_BUTTON_RIGHT: return (1U << 1U);
        case SDL_BUTTON_MIDDLE: return (1U << 2U);
        case SDL_BUTTON_X1: return (1U << 3U);
        case SDL_BUTTON_X2: return (1U << 4U);
        default: return 0U;
      }
    }
  }
#endif

  int run_live_stage_session_window(
    const StageLaunchConfig &launch_cfg,
    VspStreamTransport &transport,
    ImGuiStageHud &hud,
    StageFfmpegVideoDecoder &video_decoder,
    volatile bool &terminate_flag,
    const std::function<void()> &on_first_present,
    video::BudgetMetrics &metrics,
    uint64_t max_live_ticks
  ) {
#if !defined(VIBE_HAS_SDL2) || !defined(VIBE_HAS_FFMPEG)
    (void) launch_cfg; (void)transport; (void)hud; (void)video_decoder; (void)terminate_flag;
    (void)on_first_present; (void)metrics; (void)max_live_ticks;
    return VIBE_ERR_EINVAL;
#else
    SDL_SetMainReady();
    configure_stage_display();
#if defined(__APPLE__)
    // Forward Control-click to the remote desktop without generating a
    // second, locally synthesized right-button click.
    SDL_SetHint(SDL_HINT_MAC_CTRL_CLICK_EMULATE_RIGHT_CLICK, "0");
#endif
    if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_GAMECONTROLLER) != 0) {
      return VIBE_ERR_EINVAL;
    }

    SDL_AudioDeviceID audio_dev = 0U;
    if (SDL_InitSubSystem(SDL_INIT_AUDIO) == 0) {
      SDL_AudioSpec want {};
      SDL_AudioSpec have {};
      want.freq = 48000;
      want.format = AUDIO_F32SYS;
      want.channels = 2;
      want.samples = 480;  // 10 ms @ 48 kHz
      audio_dev = SDL_OpenAudioDevice(nullptr, 0, &want, &have, 0);
      if (audio_dev != 0U) {
        SDL_PauseAudioDevice(audio_dev, 0);
      }
    }

    auto monitor = monitor_pixels(int(launch_cfg.display_index)).stream_size();
    if (!monitor.valid()) monitor = {launch_cfg.width, launch_cfg.height};
    auto &[monitor_w, monitor_h] = monitor;
    SDL_Rect usable {};
    SDL_GetDisplayUsableBounds(int(launch_cfg.display_index), &usable);
    const auto initial = initial_video_window({launch_cfg.width,launch_cfg.height},
        {uint32_t(std::max(0,usable.w)), uint32_t(std::max(0,usable.h))});
    const int init_win_w = int(initial.width), init_win_h = int(initial.height);

    const std::string title = ::vv::ui::stage_title() + launch_cfg.target_endpoint + ::vv::ui::stage_shortcut();
    SDL_Window *window = SDL_CreateWindow(
      title.c_str(),
      SDL_WINDOWPOS_CENTERED_DISPLAY(launch_cfg.display_index),
      SDL_WINDOWPOS_CENTERED_DISPLAY(launch_cfg.display_index),
      init_win_w,
      init_win_h,
      SDL_WINDOW_RESIZABLE | SDL_WINDOW_ALLOW_HIGHDPI
    );
    if (window == nullptr) {
      if (audio_dev != 0U) SDL_CloseAudioDevice(audio_dev);
      SDL_Quit();
      return VIBE_ERR_EINVAL;
    }
    apply_stage_icon(window);
    SDL_EventState(SDL_DROPFILE, SDL_ENABLE);
    StageVideoOutput output;

#if defined(VIBE_HAS_DEAR_IMGUI)
    IMGUI_CHECKVERSION();
    ImGui::CreateContext();
    ImGuiIO &io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.ConfigFlags &= ~static_cast<int>(kForbiddenImGuiViewportsEnableFlag);
    float atlas_dpi = 1.f;
    auto refresh_window_dpi_scale = [&](bool load_font) {
      int logical_w = init_win_w, logical_h = init_win_h;
      SDL_GetWindowSize(window, &logical_w, &logical_h);
      int out_rw = logical_w, out_rh = logical_h;
#if SDL_VERSION_ATLEAST(2, 26, 0)
      SDL_GetWindowSizeInPixels(window, &out_rw, &out_rh);
#endif
      float os_scale = (logical_w > 0) ? (static_cast<float>(out_rw) / static_cast<float>(logical_w)) : 1.0f;
#if defined(_WIN32)
      SDL_SysWMinfo wm {};
      SDL_VERSION(&wm.version);
      if (SDL_GetWindowWMInfo(window, &wm) && wm.subsystem == SDL_SYSWM_WINDOWS)
        os_scale = std::max(1.f, GetDpiForWindow(wm.info.win.window) / 96.f);
      hud.set_dpi_scale(os_scale);
      // Re-rasterize between frames only when changing DPI. Resizing and
      // fullscreen transitions on the same monitor keep the current atlas.
      if (load_font || hud.dpi_scale() != atlas_dpi) {
        if (!load_font) {
          output.invalidate_hud_fonts();
          io.Fonts->Clear();
        }
        atlas_dpi = hud.dpi_scale();
        load_system_cjk_font_if_present(io, std::round(16.f * atlas_dpi));
      }
      io.FontGlobalScale = 1.f;
#else
      hud.set_dpi_scale(ImGuiStageHud::compute_recommended_dpi_scale(
        static_cast<uint32_t>(std::max(1, out_rw)), static_cast<uint32_t>(std::max(1, out_rh)), os_scale));
      if (load_font) {
        atlas_dpi = hud.dpi_scale();
        load_system_cjk_font_if_present(io, std::round(16.f * atlas_dpi));
      }
#if defined(__APPLE__)
      hud.set_dpi_scale(hud.dpi_scale() / std::max(1.f, os_scale));
#endif
      io.FontGlobalScale = hud.dpi_scale() / atlas_dpi;
#endif
    };
    refresh_window_dpi_scale(true);
#endif

    if (!output.open(window, video_decoder, launch_cfg.enable_hdr10 ? 0U : launch_cfg.width,
                     launch_cfg.height, transport.plan())) {
      output.close();
      ImGui::DestroyContext();
      SDL_DestroyWindow(window);
      if (audio_dev != 0U) SDL_CloseAudioDevice(audio_dev);
      SDL_Quit();
      return VIBE_ERR_EINVAL;
    }
    using Clock = std::chrono::steady_clock;
    auto connect_deadline = Clock::now() + std::chrono::seconds(12);
    bool awaiting_picture = true;
    StageVideoRepair repair;
    video::FrameBudget frame_budget(launch_cfg.fps_x100 / 100U);
    bool ready = false;
    auto last_display_phase = StageDisplayTransition::Off;
    bool link_stalled = false, host_updating = false, reconnecting = false;
    int retry_seconds = 0;
    Clock::time_point reconnect_deadline {}, next_reconnect_attempt_at {};
    std::future<VspStreamTransport::ReconnectAttemptOutcome> reconnect_dial;
    StageRelayConsent relay_choice(launch_cfg.easytier_pipe_json);
    unsigned first_frame_retries = 0;
    auto retry_at = Clock::now() + std::chrono::milliseconds(900);
    bool redraw = true;
    Clock::time_point next_theme_check {}, next_dpi_check {};
    const auto publish_appearance = [&]() {
      next_theme_check = {};
      redraw = true;
      std::cout << "{\"event\":\"APPEARANCE\",\"theme\":\"" << theme_id(hud.theme_mode())
                << "\"}\n" << std::flush;
    };
    bool drew_hud = false;
    int result = 0;
    const DecodedVideoSurface *surface = nullptr;
    uint32_t tex_w = 0U, tex_h = 0U;

    HudTelemetryModel hud_model = hud.telemetry();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    StageControls controls(transport, launch_cfg);
    StageAudioPlayback audio(audio_dev);
    StageCaptureControls capture(video_decoder, transport, controls.preferences());
    StagePrivacyRecovery privacy;
    io.ConfigFlags |= ImGuiConfigFlags_NoMouseCursorChange;
#else
    StageCaptureControls capture(video_decoder, transport, launch_cfg.preferences);
#endif
    hud_model.privacy_curtain_active = transport.remote_privacy_curtain_enabled();
    hud_model.host_display_name = launch_cfg.target_endpoint;
    hud.update_telemetry(hud_model);

    bool is_fullscreen = false;
    auto viewport = launch_cfg.preferences.viewport;
#if defined(VIBE_HAS_DEAR_IMGUI)
    StageSessionPanel menu;
    StageMinimap minimap;
    panel::Picture picture;
    bool resume_capture = false, menu_was_open = false;
    uint64_t presented_frames = 0;
#endif
    bool relative_mouse_locked = false, was_window_paused = false, top_hover = false;
    uint32_t input_seq = 1U, key_sync_seq = 1U;
    uint8_t key_edge_gen = 1U;
    uint32_t mouse_buttons = 0U;
    int32_t last_abs_x = 32768, last_abs_y = 32768;
    int32_t cum_rel_x = 0, cum_rel_y = 0;
    int16_t cum_wheel_v = 0, cum_wheel_h = 0;
    float wheel_x = 0.f, wheel_y = 0.f;

    const auto video_rect = [&](int w, int h) {
      return to_sdl_rect(compute_viewport_rect(w,h,tex_w ? tex_w : hud_model.width,
          tex_h ? tex_h : hud_model.height,viewport,io.DisplayFramebufferScale.x));
    };

    auto emit_key_edge = [&](uint16_t vk, bool is_down) {
      key_edge_gen = static_cast<uint8_t>((key_edge_gen % 63U) + 1U);
      const uint8_t pflags = relative_mouse_locked ? 0x00U : 0x01U;
      const int32_t mx = relative_mouse_locked ? cum_rel_x : last_abs_x;
      const int32_t my = relative_mouse_locked ? cum_rel_y : last_abs_y;
      (void) transport.send_pointer_key_wheel(
        0U, input_seq++, mx, my, pflags, cum_wheel_v, cum_wheel_h,
        mouse_buttons, true, is_down, key_edge_gen, vk
      );
    };

    auto send_ctrl_alt_del_combo = [&]() {
      emit_key_edge(0xA2U, true);
      emit_key_edge(0xA4U, true);
      emit_key_edge(0x0100U | 0x2EU, true);
      emit_key_edge(0x0100U | 0x2EU, false);
      emit_key_edge(0xA4U, false);
      emit_key_edge(0xA2U, false);
    };

    SDL_StartTextInput();
    auto prev_frame_tp = std::chrono::steady_clock::now();
    uint64_t ticks = 0U;
    StageSessionControl workbench(launch_cfg.session_control);

    while (!terminate_flag && !hud.teardown_requested()) {
      const auto now_tp = Clock::now();
      const auto request = workbench.poll(now_tp);
      if (request == StageSessionControl::Action::Quit) break;
      if (request == StageSessionControl::Action::Focus) {
        if (SDL_GetWindowFlags(window) & SDL_WINDOW_MINIMIZED) SDL_RestoreWindow(window);
        SDL_RaiseWindow(window);
        redraw = true;
      }
      if (max_live_ticks && ticks >= max_live_ticks) break;
      ++ticks;
      const bool had_choice = relay_choice.visible();
      redraw |= relay_choice.tick(transport, now_tp, reconnecting);
      if (relay_choice.visible() || had_choice) {
        relay_choice.defer_timeout(now_tp, connect_deadline, retry_at, first_frame_retries);
        if (!had_choice) {
          mouse_buttons = 0;
          (void)transport.send_key_all_up(key_sync_seq++);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          controls.input.cancel(transport);
#endif
          relay_choice.release_cursor(relative_mouse_locked);
        } else if (!relay_choice.visible()) relay_choice.restore_cursor(relative_mouse_locked);
      }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      redraw |= privacy.tick(controls, transport.raw_client_handle(), awaiting_picture,
          reconnecting || link_stalled || relay_choice.visible(), now_tp, connect_deadline, retry_at, first_frame_retries);
#endif
      if (awaiting_picture && !reconnecting && now_tp > connect_deadline) {
        result = VSP_ERR_CONNECTION_TIMED_OUT;
        break;
      }
      const float dt_sec = std::chrono::duration<float>(now_tp - prev_frame_tp).count();
      prev_frame_tp = now_tp;
      hud.advance_animation(dt_sec);

      int win_w = init_win_w;
      int win_h = init_win_h;
      SDL_GetWindowSize(window, &win_w, &win_h);
      const Uint32 win_flags = SDL_GetWindowFlags(window);
      is_fullscreen = (win_flags & (SDL_WINDOW_FULLSCREEN | SDL_WINDOW_FULLSCREEN_DESKTOP)) != 0U;
      if (!relay_choice.visible()) {
        relative_mouse_locked = (SDL_GetRelativeMouseMode() == SDL_TRUE);
        if (hud.is_expanded() && !menu_was_open) {
          mouse_buttons = 0;
          (void)transport.send_key_all_up(key_sync_seq++);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          controls.input.cancel(transport);
#endif
          if (relative_mouse_locked) {
            resume_capture = true;
            SDL_SetRelativeMouseMode(SDL_FALSE);
            relative_mouse_locked = false;
          }
        } else if (!hud.is_expanded() && resume_capture) {
          relative_mouse_locked = SDL_SetRelativeMouseMode(SDL_TRUE) == 0;
          resume_capture = false;
        }
        menu_was_open = hud.is_expanded();
      }
      SDL_Rect dst_rect = video_rect(win_w,win_h);
      SDL_Event ev {};
      bool quit_loop = false;
      while (SDL_PollEvent(&ev)) {
#if defined(VIBE_HAS_DEAR_IMGUI)
        ImGui_ImplSDL2_ProcessEvent(&ev);
        const bool imgui_captures_mouse = menu.capture_pointer(ev,hud,win_w,
            !relative_mouse_locked && !relay_choice.visible(),mouse_buttons != 0);
        top_hover = menu.toolbar_visible();
        const bool imgui_captures_kbd = hud.is_expanded();
        if (hud.is_expanded() && !relay_choice.visible()) {
          const bool escape = ev.type == SDL_KEYDOWN && ev.key.keysym.scancode == SDL_SCANCODE_ESCAPE;
          const bool dismiss = ev.type == SDL_MOUSEBUTTONDOWN && !menu.contains(ev.button.x,ev.button.y);
          if ((escape || dismiss) && !ImGui::IsPopupOpen(nullptr, ImGuiPopupFlags_AnyPopup)) {
            menu.close(hud);
            redraw = true;
            continue;
          }
        }
#else
        const bool imgui_captures_mouse = false;
        const bool imgui_captures_kbd = false;
#endif
        if (ev.type == SDL_WINDOWEVENT) redraw = true;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (controls.input.gamepad_device(transport, ev)) { redraw = true; continue; }
#endif
        if (relay_choice.consume(ev, quit_loop)) { redraw = true; continue; }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (privacy.consume(ev, quit_loop)) { redraw = true; continue; }
#endif
        if (minimap.handle(ev,win_w,win_h,viewport,ready && !awaiting_picture && !reconnecting &&
            !relative_mouse_locked && !hud.is_expanded() && !mouse_buttons && !imgui_captures_mouse)) {
          redraw = true;
          dst_rect = video_rect(win_w,win_h);
          continue;
        }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (ready && !awaiting_picture && (ev.type == SDL_MOUSEBUTTONDOWN || ev.type == SDL_KEYDOWN ||
            ev.type == SDL_FINGERDOWN || ev.type == SDL_CONTROLLERBUTTONDOWN)) controls.display_transition.cancel();
        if (controls.input.on_event(transport, controls.preferences(), ev, win_w, win_h, dst_rect,
                  ready && !awaiting_picture && !reconnecting && !link_stalled && !hud.is_expanded() && !imgui_captures_mouse)) continue;
#endif
#if SDL_VERSION_ATLEAST(2, 0, 18)
        if (ev.type == SDL_WINDOWEVENT && ev.window.event == SDL_WINDOWEVENT_DISPLAY_CHANGED) {
          apply_stage_icon(window);
          const auto next = monitor_pixels(ev.window.data1).stream_size();
          if (next.valid() && (next.width != monitor_w || next.height != monitor_h)) {
            monitor = next;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            controls.monitor_changed();
#endif
          }
#if defined(VIBE_HAS_DEAR_IMGUI)
          refresh_window_dpi_scale(false);
#endif
        }
#endif
#if defined(VIBE_HAS_DEAR_IMGUI)
        if (ev.type == SDL_WINDOWEVENT && ev.window.event == SDL_WINDOWEVENT_SIZE_CHANGED) refresh_window_dpi_scale(false);
#endif
        if (ev.type == SDL_QUIT) { quit_loop = true; break; }
        if (ev.type == SDL_WINDOWEVENT && ev.window.event == SDL_WINDOWEVENT_FOCUS_LOST) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          controls.microphone.close();
#endif
          mouse_buttons = 0U;
          wheel_x = wheel_y = 0;
          (void) transport.send_key_all_up(key_sync_seq++);
          continue;
        }
        if (ev.type == SDL_KEYDOWN || ev.type == SDL_KEYUP) {
          const bool down = (ev.type == SDL_KEYDOWN);
          if (down && !ev.key.repeat) {
            const SDL_Keymod mods = SDL_GetModState();
            const bool ctrl = (mods & KMOD_CTRL) != 0;
            const bool alt = (mods & KMOD_ALT) != 0;
            const bool shift = (mods & KMOD_SHIFT) != 0;
            if (ev.key.keysym.scancode == SDL_SCANCODE_F11 ||
                (ctrl && alt && shift && ev.key.keysym.scancode == SDL_SCANCODE_F)) {
              is_fullscreen = !is_fullscreen;
              (void) SDL_SetWindowFullscreen(
                window,
                is_fullscreen ? static_cast<Uint32>(SDL_WINDOW_FULLSCREEN_DESKTOP) : 0U
              );
              continue;
            }
            if (ctrl && alt && shift && ev.key.keysym.scancode == SDL_SCANCODE_M) {
              if (hud.is_expanded()) {
                resume_capture = !resume_capture;
                menu.close(hud);
                continue;
              }
              relative_mouse_locked = !relative_mouse_locked;
              (void) SDL_SetRelativeMouseMode(relative_mouse_locked ? SDL_TRUE : SDL_FALSE);
              continue;
            }
            if (ev.key.keysym.scancode >= SDL_SCANCODE_A && ev.key.keysym.scancode <= SDL_SCANCODE_Z) {
              const char ch = static_cast<char>('A' + (ev.key.keysym.scancode - SDL_SCANCODE_A));
              const auto act = hud.handle_hotkey(ctrl, alt, shift, ch);
              if (act == HudUserActionKind::TogglePrivacyCurtain) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
                controls.save_curtain(hud.telemetry().privacy_curtain_active);
#else
                (void) transport.set_remote_privacy_curtain(hud.telemetry().privacy_curtain_active);
#endif
                hud_model.privacy_curtain_active = transport.remote_privacy_curtain_enabled();
                hud.update_telemetry(hud_model);
                continue;
              }
              if (act == HudUserActionKind::ToggleThemeMode) publish_appearance();
              if (act != HudUserActionKind::None) {
                continue;
              }
            }
          }
          if (!imgui_captures_kbd && !ev.key.repeat) {
            const uint16_t vk = sdl_scancode_to_vsp_vk(ev.key.keysym.scancode);
            if (vk != 0U) {
              emit_key_edge(vk, down);
            }
          }
          continue;
        }
        if (ev.type == SDL_TEXTINPUT && !imgui_captures_kbd) {
          // Only send non-ASCII UTF-8 IME text via `vsp.ime.v1` so ASCII keys aren't doubled with VK edges
          const unsigned char first = static_cast<unsigned char>(ev.text.text[0]);
          if (first >= 0x80U) {
            (void) transport.send_ime_utf8_commit(ev.text.text);
          }
          continue;
        }
        if (ev.type == SDL_DROPFILE) {
          if (ev.drop.file != nullptr) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            if (!reconnecting) controls.send_dropped_path(ev.drop.file);
#endif
            SDL_free(ev.drop.file);
          }
          continue;
        }
        if (ev.type == SDL_MOUSEMOTION) {
          if (!imgui_captures_mouse) {
            if (relative_mouse_locked) {
              cum_rel_x += ev.motion.xrel;
              cum_rel_y += ev.motion.yrel;
              (void) transport.send_pointer_key_wheel(
                0U, input_seq++, cum_rel_x, cum_rel_y, 0x00U,
                cum_wheel_v, cum_wheel_h, mouse_buttons, false, false, 0U, 0U
              );
            } else if (dst_rect.w > 0 && dst_rect.h > 0) {
              map_window_to_remote_abs(ev.motion.x,ev.motion.y,from_sdl_rect(dst_rect),last_abs_x,last_abs_y);
              (void) transport.send_pointer_key_wheel(
                0U, input_seq++, last_abs_x, last_abs_y, 0x01U,
                cum_wheel_v, cum_wheel_h, mouse_buttons, false, false, 0U, 0U
              );
            }
          }
          continue;
        }
        if ((ev.type == SDL_MOUSEBUTTONDOWN || ev.type == SDL_MOUSEBUTTONUP) && !imgui_captures_mouse) {
          const uint32_t bit = sdl_mouse_button_bit(ev.button.button);
          if (bit != 0U) {
            if (!relative_mouse_locked)
              map_window_to_remote_abs(ev.button.x,ev.button.y,from_sdl_rect(dst_rect),last_abs_x,last_abs_y);
            if (ev.type == SDL_MOUSEBUTTONDOWN) mouse_buttons |= bit;
            else mouse_buttons &= ~bit;
            const uint8_t pflags = relative_mouse_locked ? 0x00U : 0x01U;
            const int32_t mx = relative_mouse_locked ? cum_rel_x : last_abs_x;
            const int32_t my = relative_mouse_locked ? cum_rel_y : last_abs_y;
            (void) transport.send_pointer_key_wheel(
              0U, input_seq++, mx, my, pflags, cum_wheel_v, cum_wheel_h,
              mouse_buttons, false, false, 0U, 0U
            );
          }
          continue;
        }
        if (ev.type == SDL_MOUSEWHEEL && !imgui_captures_mouse) {
          const float step = wheel_unit(ev.wheel.direction);
#if SDL_VERSION_ATLEAST(2,0,18)
          wheel_x += (ev.wheel.preciseX ? ev.wheel.preciseX : float(ev.wheel.x)) * step;
          wheel_y += (ev.wheel.preciseY ? ev.wheel.preciseY : float(ev.wheel.y)) * step;
#else
          wheel_x += ev.wheel.x * step;
          wheel_y += ev.wheel.y * step;
#endif
          const auto horizontal = std::lround(wheel_x), vertical = std::lround(wheel_y);
          if (!horizontal && !vertical) continue;
          wheel_x -= float(horizontal); wheel_y -= float(vertical);
          cum_wheel_v = static_cast<int16_t>(cum_wheel_v + vertical);
          cum_wheel_h = static_cast<int16_t>(cum_wheel_h + horizontal);
          const uint8_t pflags = static_cast<uint8_t>((relative_mouse_locked ? 0x00U : 0x01U) | 0x02U);
          const int32_t mx = relative_mouse_locked ? cum_rel_x : last_abs_x;
          const int32_t my = relative_mouse_locked ? cum_rel_y : last_abs_y;
          (void) transport.send_pointer_key_wheel(
            0U, input_seq++, mx, my, pflags, cum_wheel_v, cum_wheel_h,
            mouse_buttons, false, false, 0U, 0U
          );
          continue;
        }
      }
      if (quit_loop) break;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      controls.input.pump_gamepads(transport, window, controls.preferences().gamepad_input && ready && !awaiting_picture &&
          !reconnecting && !link_stalled && !relay_choice.visible() && !privacy.visible() && !hud.is_expanded());
      audio.pump(transport.raw_client_handle(), controls.should_play_local_audio(), capture);
#endif

      const auto begin_reconnect = [&](int reason) {
        if (!ready) {
          result = VSP_ERR_CONNECTION_TIMED_OUT;
          return false;
        }
        if (!reconnecting) {
          reconnecting = true;
          link_stalled = false;
          mouse_buttons = 0U;
          capture.stream_ended();
          host_updating = reason == VSP_ERR_HOST_UPDATING;
          reconnect_deadline = Clock::now() + std::chrono::seconds(host_updating ? 90 : 12);
          next_reconnect_attempt_at = Clock::now() + std::chrono::seconds(host_updating ? 3 : 0);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          audio.reset();
          controls.input.cancel(transport);
          controls.suspend_for_reconnect();
#endif
          transport.drop_client_for_reconnect();
          redraw = true;
        }
        return true;
      };

      if (reconnecting) {
        if (reconnect_dial.valid() &&
            reconnect_dial.wait_for(std::chrono::seconds(0)) == std::future_status::ready) {
          const auto outcome = reconnect_dial.get();
          if (outcome.client_handle != 0U) {
            transport.adopt_reconnected_client(outcome);
            surface = nullptr;
            output.clear_patch();
            if (!output.restart_stream(video_decoder, transport.plan())) {
              result = VIBE_ERR_EINVAL;
              break;
            }
            repair.reset();
            hud_model.width = transport.active_width();
            hud_model.height = transport.active_height();
            hud_model.fps_x100 = transport.active_fps_x100();
            hud_model.bitrate_kbps = transport.active_target_bitrate_kbps();
            hud_model.privacy_curtain_active = transport.remote_privacy_curtain_enabled();
            frame_budget.reset(hud_model.fps_x100 / 100U);
            hud.update_telemetry(hud_model);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            controls.rebind_client(transport.raw_client_handle());
#endif
            reconnecting = false;
            host_updating = false;
            link_stalled = false;
            awaiting_picture = true;
            first_frame_retries = 0;
            retry_at = Clock::now() + std::chrono::milliseconds(900);
            connect_deadline = Clock::now() + std::chrono::seconds(12);
            redraw = true;
          } else if (outcome.err_code == VSP_CONNECT_ERR_SECURITY_PIN_REJECTED ||
                     outcome.err_code == VSP_CONNECT_ERR_SELF_LOOPBACK ||
                     outcome.err_code == VSP_ERR_PRIVACY_UNAVAILABLE ||
                     outcome.err_code == VSP_ERR_APP_UNAVAILABLE ||
                     outcome.err_code == VSP_ERR_DISPLAY_UNAVAILABLE) {
            transport.set_last_p2p_diagnostic(outcome.p2p_diagnostic);
            result = outcome.err_code;
            break;
          } else if (Clock::now() >= reconnect_deadline) {
            transport.set_last_p2p_diagnostic(outcome.p2p_diagnostic);
            result = VSP_ERR_CONNECTION_TIMED_OUT;
            break;
          } else {
            transport.set_last_p2p_diagnostic(outcome.p2p_diagnostic);
            next_reconnect_attempt_at = Clock::now() + std::chrono::milliseconds(1200);
          }
        } else if (!reconnect_dial.valid()) {
          if (now_tp >= reconnect_deadline) {
            result = VSP_ERR_CONNECTION_TIMED_OUT;
            break;
          }
          if (now_tp >= next_reconnect_attempt_at) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            reconnect_dial = transport.start_async_reconnect(launch_cfg, controls.preferences(), monitor);
#else
            reconnect_dial = transport.start_async_reconnect(launch_cfg, launch_cfg.preferences, monitor);
#endif
          }
        }
      }

      bool local_overlay = reconnecting || link_stalled, switching_video = reconnecting;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (ready && !reconnecting) {
        if (controls.update_experiments()) {
          capture.stream_ended();
          surface = nullptr;
          output.clear_patch();
          video_decoder.restart_stream();
          repair.reset();
          repair.start(now_tp, false);
          frame_budget.reset(hud_model.fps_x100/100U);
          redraw = true;
        }
        switching_video = controls.pause_video();
        redraw |= controls.cursor.update(transport.raw_client_handle(), output, relay_choice.visible() || top_hover || hud.is_expanded() || minimap.hovered(),
                                         relative_mouse_locked, window, dst_rect);
        redraw |= controls.tick(presented_frames, video_decoder.last_decode_dur_us(), hud_model.latest_e2e, hud.is_expanded());
        if (controls.sync_route_tier_profile(hud_model, monitor_w, monitor_h)) {
          frame_budget.reset(hud_model.fps_x100 / 100U);
          hud.update_telemetry(hud_model);
          redraw = true;
        }
        local_overlay |= controls.stats() || controls.has_quality_hint() || controls.cursor.visible() || controls.microphone.active();
        if (!controls.debug()) hud_model.latest_e2e = {};
        else if (redraw) hud.update_telemetry(hud_model);
      }
#endif
      redraw |= capture.tick(now_tp);
      local_overlay |= capture.visible();
      // One decode per iteration keeps input responsive. Never destroy
      // reference order just to catch up with the display.
      auto deadline = frame_budget.begin(Clock::now(), awaiting_picture || repair.active());
      const int pump_rc = switching_video ? 0 : transport.pump_live_video_and_telemetry_once();
      if (pump_rc > 0 && link_stalled) {
        link_stalled = false;
        redraw = true;
      }
      if (pump_rc < 0) {
        if (pump_rc == VSP_ERR_HOST_DISCONNECTED || pump_rc == VSP_ERR_DISPLAY_UNAVAILABLE) {
          result = pump_rc;
          break;
        }
        if (pump_rc == VIBE_ERR_ENOSPC || pump_rc == VIBE_ERR_EINVAL) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          if (controls.rollback()) continue;
#endif
        } else if (begin_reconnect(pump_rc)) {
          continue;
        }
        result = pump_rc;
        break;
      }
      if (pump_rc == VspStreamTransport::VideoRepairNeeded) {
        // The decoder flushed its old references. Keep audio, input, recording
        // and the authenticated transport alive while asking for a fresh IDR.
        surface = nullptr;
        output.clear_patch();
        repair.start(now_tp);
      }
      const bool fresh = video_decoder.has_new_frame();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (repair.active()) {
        if (!switching_video && !fresh && repair.due(now_tp))
          (void)vibe_client_request_video_repair(transport.raw_client_handle());
      } else if (awaiting_picture && !switching_video && !fresh && now_tp >= retry_at && first_frame_retries < 3) {
        // An idle host may have sent just one IDR before the renderer was ready.
        ++first_frame_retries;
        retry_at = now_tp + std::chrono::milliseconds(first_frame_retries == 1 ? 1400 : 2200);
        (void)vibe_client_request_video_repair(transport.raw_client_handle());
        if (first_frame_retries == 1) redraw = true;
      }
#endif
      if (fresh) {
        output.clear_patch();
        surface = &video_decoder.consume_latest_surface();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (surface->decode_us) {
          const auto age = surface->queue_us;
          if (age >= 0) deadline.start = std::min(deadline.start,
              Clock::now() - std::chrono::duration_cast<Clock::duration>(
                std::chrono::microseconds(age + surface->decode_us)));
        }
#endif
        picture.width=surface->width;
        picture.height=surface->height;
        picture.compressed=surface->logical_width!=0;
        picture.decode_us=surface->decode_us;
        tex_w = surface->logical_width ? surface->logical_width : surface->width;
        tex_h = surface->logical_height ? surface->logical_height : surface->height;
      }
      const auto finish_picture = [&](bool submitted) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (fresh && surface && surface->decode_us)
          (void)vibe_client_video_stage(transport.raw_client_handle(),surface->track_id,
            surface->frame_id,submitted ? 2 : 3,0);
#else
        (void)submitted;
#endif
        if (!submitted && fresh) surface = nullptr;
      };
      const bool patch = !switching_video && !fresh && ready && surface && !launch_cfg.enable_hdr10 &&
        output.poll_patch(transport.raw_client_handle(), surface->frame_id);
      const auto wait_media = [&]() {
        if (reconnecting) { SDL_Delay(16); return true; }
        if (switching_video) { SDL_Delay(4); return true; }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (transport.raw_client_handle()) {
          const int wrc = vibe_client_wait_video(transport.raw_client_handle(), 5);
          if (wrc == VSP_ERR_HOST_DISCONNECTED || wrc == VSP_ERR_DISPLAY_UNAVAILABLE) {
            result = wrc;
            return false;
          }
          if (wrc < 0) {
            return begin_reconnect(wrc);
          }
          const bool now_stalled = (wrc == VSP_WAIT_LINK_STALLED);
          if (now_stalled != link_stalled) {
            link_stalled = now_stalled;
            if (now_stalled) (void)transport.notify_path_handover_if_due();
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
      if (!reconnecting && !link_stalled && !hud.is_expanded())
        display_phase = controls.display_transition.phase(now_tp);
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
        if (patch) output.clear_patch();
        redraw = false;
        if (!wait_media()) break;
        continue;
      }
      if (was_window_paused) {
        was_window_paused = false;
        redraw = true;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (ready && !reconnecting && !surface && transport.raw_client_handle()) {
          (void)vibe_client_request_video_repair(transport.raw_client_handle());
        }
#endif
      }
      if (!fresh && !surface && ready && !show_connection) {
        if (!wait_media()) break;
        continue;
      }
      // The connecting message is static. Don't redraw it at the input
      // polling rate when neither video nor an interactive HUD is present.
      if (show_connection && !fresh && !patch && drew_hud && !redraw && !top_hover && !hud.is_expanded()) {
        if (!wait_media()) break;
        continue;
      }
      // SDL does not always send a resize when Windows changes only the DPI.
#if defined(_WIN32) && defined(VIBE_HAS_DEAR_IMGUI)
      if ((hud.is_expanded() || top_hover || show_connection || local_overlay || needs_minimap(win_w,win_h,from_sdl_rect(dst_rect))) && now_tp >= next_dpi_check) {
        refresh_window_dpi_scale(false);
        next_dpi_check=now_tp+std::chrono::milliseconds(500);
      }
#endif
      // The operating system is only queried while a themed surface is visible.
      // No registry or desktop settings calls run on the normal video path.
      if ((hud.is_expanded() || top_hover || show_connection || needs_minimap(win_w,win_h,from_sdl_rect(dst_rect)))
          && hud.theme_mode() == HudThemeMode::System && now_tp >= next_theme_check) {
        hud.set_system_palette(system_palette());
        next_theme_check = now_tp + std::chrono::seconds(1);
      }
      const HudPassOutput pass = hud.begin_and_record_same_swapchain_pass(static_cast<uint32_t>(win_w));
      const bool show_hud = pass.gpu_pass_recorded || top_hover || show_connection;
      if (!fresh && !patch && !redraw && !show_hud && !drew_hud) {
        if (!pump_rc && !wait_media()) break;
        continue;
      }
      const auto before_draw = Clock::now();
      if ((fresh || patch) && !deadline.admits(before_draw)) {
        frame_budget.observe(deadline, before_draw);
        finish_picture(false);
        if (patch) output.clear_patch();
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
        if (!wait_media()) break;
        continue;
      }
      redraw = false;
      drew_hud = show_hud;
      panel::Changes changes;
#if defined(VIBE_HAS_DEAR_IMGUI)
      minimap.clear_layout();
      if (show_hud || local_overlay || output.has_patch() || needs_minimap(win_w,win_h,from_sdl_rect(dst))) {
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
          if (relay_choice.draw(win_w, win_h, hud.dpi_scale(),
              launch_cfg.preferences.effective_bitrate_for_tier(kRouteTierRelay))) (void)hud.handle_hotkey(true, true, true, 'Q');
        }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        else if (privacy.visible() && awaiting_picture && !fresh && !reconnecting && !link_stalled) {
          if (privacy.draw(transport.raw_client_handle(), win_w, win_h, hud.dpi_scale()))
            (void)hud.handle_hotkey(true, true, true, 'Q');
        }
#endif
        else if (show_connection) {
          draw_connection_status(hud, win_w, win_h, retry_seconds, link_stalled,
                                 ready && awaiting_picture, first_frame_retries > 0, host_updating, display_phase);
        }

        if (!relay_choice.visible() && !awaiting_picture && (hud.is_expanded() || top_hover || pass.alert_badge_visible)) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          const panel::RouteBadge route{reconnecting ? ::vv::ui::resuming() : controls.route_label(),
                                        ready && !reconnecting && !link_stalled && controls.route_known()};
          const bool muted = controls.muted();
#else
          const panel::RouteBadge route{::vv::ui::direct(),ready && !reconnecting && !link_stalled};
          const bool muted = false;
#endif
          const auto actions = capture.actions(surface, ready && !switching_video && !link_stalled);
          bool toggle_lock=false;
          if (!hud.is_expanded()) {
            menu.toolbar(hud,pass,route,picture.width ? picture.width : hud_model.width,
                         picture.height ? picture.height : hud_model.height,is_fullscreen,changes,muted,actions);
          } else {
            const auto fb = ImGui::GetIO().DisplayFramebufferScale;
            picture.chroma = !surface || switching_video || surface->format == DecodedSurfaceFormat::None
              ? panel::Chroma::Unknown : video_decoder.active_yuv444() ? panel::Chroma::Yuv444 : panel::Chroma::Yuv420;
            picture.output_width = uint32_t(std::round(dst.w*fb.x));
            picture.output_height = uint32_t(std::round(dst.h*fb.y));
            changes = menu.draw(hud,route,is_fullscreen,relative_mouse_locked || resume_capture,
                ready && !reconnecting,emit_key_edge,[&](panel::Page page) {
              if (page == panel::Page::Controls) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
                toggle_lock=panel::control_page(hud,controls,transport,hud_model,picture,monitor,
                    relative_mouse_locked || resume_capture,[&] {
                      frame_budget.reset(hud_model.fps_x100 / 100U);
                      hud.update_telemetry(hud_model);
                    });
              } else if (page == panel::Page::Network) {
                panel::network_page(controls,transport,relay_choice,picture,hud_model,
                                    video_decoder.active_decoder_label().c_str());
#else
                panel::image_details(picture,video_decoder.active_decoder_label().c_str());
#endif
              } else if (page == panel::Page::Shortcuts) {
                if (ImGui::Button("Ctrl + Alt + Del",{-1,0})) { (void)hud.trigger_send_ctrl_alt_del(); send_ctrl_alt_del_combo(); }
              }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
              controls.draw_notice();
#endif
            },muted,&viewport,actions);
          }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          if (changes.mute) controls.toggle_mute();
          if (changes.viewport) { controls.save_viewport(viewport); redraw = true; }
#else
          if (changes.viewport) redraw = true;
#endif
          if (changes.theme) publish_appearance();
          if (changes.fullscreen) (void) SDL_SetWindowFullscreen(window,is_fullscreen ? 0U : Uint32(SDL_WINDOW_FULLSCREEN_DESKTOP));
          if (changes.capture || toggle_lock) { resume_capture = !(relative_mouse_locked || resume_capture); menu.close(hud); }
        }
        minimap.draw(win_w,win_h,from_sdl_rect(dst),viewport,pass.calibrated_theme,hud.dpi_scale(),
                     !show_connection && !hud.is_expanded() && !relative_mouse_locked && !relay_choice.visible());
        capture.draw(win_w, win_h);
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
          if (patch) output.clear_patch();
        } else {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          if (fresh) { finish_picture(true); controls.new_picture(); }
          if (fresh || patch) controls.display_transition.presented(Clock::now());
#endif
          if (fresh) {
            repair.reset();
            awaiting_picture = false;
            ++presented_frames;
          }
          if (!ready) {
            ready = true;
            on_first_present();
          }
        }
      }
      if (presented == StageVideoOutput::Result::Failed) { result = VIBE_ERR_EINVAL; break; }
      redraw |= capture.after_present(changes, surface, fresh, output.has_patch());
      if (!fresh && !patch && !wait_media()) break;
    }
    capture.stream_ended();
    if (reconnect_dial.valid()) {
      const auto leftover = reconnect_dial.get();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (leftover.client_handle != 0U) vibe_client_close(leftover.client_handle);
#else
      (void) leftover;
#endif
    }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    controls.input.close(transport);
    controls.microphone.close();
    controls.cursor.release();
    // A live peer with no first frame can still process a normal teardown.
    if (result == VSP_ERR_HOST_DISCONNECTED || result == VSP_ERR_DISPLAY_UNAVAILABLE || link_stalled) transport.teardown_abrupt();
    else transport.teardown();
#endif
    SDL_StopTextInput();
    if (relative_mouse_locked) (void) SDL_SetRelativeMouseMode(SDL_FALSE);
    metrics = frame_budget.metrics();
    output.close();
    ImGui::DestroyContext();
    SDL_DestroyWindow(window);
    if (audio_dev != 0U) SDL_CloseAudioDevice(audio_dev);
    SDL_Quit();
    return result;
#endif
  }
}  // namespace vibe::stage
