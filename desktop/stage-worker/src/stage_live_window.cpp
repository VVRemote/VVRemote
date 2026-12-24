/**
 * @file desktop/stage-worker/src/stage_live_window.cpp
 * @brief Implementation of `run_live_stage_session_window` (SDL2 + FFmpeg YUV/NV12 GPU texture + Dear ImGui).
 */
#include "ui_messages.h"
#include "stage_live_window.h"
#include "stage_video_output.h"
#include "stage_controls.h"
#include "stage_relay_consent.h"
#include "stage_drawer_layout.h"
#include "stage_display_transition.h"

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
  #include "stage_window_icon.h"
#endif

#if defined(VIBE_HAS_SDL2) && defined(VIBE_HAS_DEAR_IMGUI)
  #include <imgui.h>
  #include <backends/imgui_impl_sdl2.h>
  #include "stage_hud_style.h"
  #include "stage_theme_menu.h"
  #include "stage_quick_keys.h"
#endif

namespace vibe::stage {

  namespace {

#if defined(VIBE_HAS_SDL2)
    uint16_t sdl_scancode_to_vsp_vk(SDL_Scancode sc) noexcept {
      if (sc >= SDL_SCANCODE_A && sc <= SDL_SCANCODE_Z) {
        return static_cast<uint16_t>('A' + (sc - SDL_SCANCODE_A));
      }
      if (sc >= SDL_SCANCODE_1 && sc <= SDL_SCANCODE_9) {
        return static_cast<uint16_t>('1' + (sc - SDL_SCANCODE_1));
      }
      if (sc == SDL_SCANCODE_0) return '0';
      if (sc >= SDL_SCANCODE_F1 && sc <= SDL_SCANCODE_F12) {
        return static_cast<uint16_t>(0x70U + (sc - SDL_SCANCODE_F1));
      }
      switch (sc) {
        case SDL_SCANCODE_RETURN: return 0x0DU;
        case SDL_SCANCODE_ESCAPE: return 0x1BU;
        case SDL_SCANCODE_BACKSPACE: return 0x08U;
        case SDL_SCANCODE_TAB: return 0x09U;
        case SDL_SCANCODE_SPACE: return 0x20U;
        case SDL_SCANCODE_MINUS: return 0xBDU;
        case SDL_SCANCODE_EQUALS: return 0xBBU;
        case SDL_SCANCODE_LEFTBRACKET: return 0xDBU;
        case SDL_SCANCODE_RIGHTBRACKET: return 0xDDU;
        case SDL_SCANCODE_BACKSLASH: return 0xDCU;
        case SDL_SCANCODE_SEMICOLON: return 0xBAU;
        case SDL_SCANCODE_APOSTROPHE: return 0xDEU;
        case SDL_SCANCODE_GRAVE: return 0xC0U;
        case SDL_SCANCODE_COMMA: return 0xBCU;
        case SDL_SCANCODE_PERIOD: return 0xBEU;
        case SDL_SCANCODE_SLASH: return 0xBFU;
        case SDL_SCANCODE_CAPSLOCK: return 0x14U;
        case SDL_SCANCODE_LSHIFT: return 0xA0U;
        case SDL_SCANCODE_RSHIFT: return 0xA1U;  // PS/2 0x36 (never 0xE0)
        case SDL_SCANCODE_LCTRL: return 0xA2U;
        case SDL_SCANCODE_RCTRL: return 0x0100U | 0xA3U;
        case SDL_SCANCODE_LALT: return 0xA4U;
        case SDL_SCANCODE_RALT: return 0x0100U | 0xA5U;
        case SDL_SCANCODE_LGUI: return 0x0100U | 0x5BU;
        case SDL_SCANCODE_RGUI: return 0x0100U | 0x5CU;
        case SDL_SCANCODE_INSERT: return 0x0100U | 0x2DU;
        case SDL_SCANCODE_HOME: return 0x0100U | 0x24U;
        case SDL_SCANCODE_PAGEUP: return 0x0100U | 0x21U;
        case SDL_SCANCODE_DELETE: return 0x0100U | 0x2EU;
        case SDL_SCANCODE_END: return 0x0100U | 0x23U;
        case SDL_SCANCODE_PAGEDOWN: return 0x0100U | 0x22U;
        case SDL_SCANCODE_RIGHT: return 0x0100U | 0x27U;
        case SDL_SCANCODE_LEFT: return 0x0100U | 0x25U;
        case SDL_SCANCODE_DOWN: return 0x0100U | 0x28U;
        case SDL_SCANCODE_UP: return 0x0100U | 0x26U;
        case SDL_SCANCODE_PAUSE: return 0x0200U | 0x13U;
        case SDL_SCANCODE_KP_DIVIDE: return 0x0100U | 0x6FU;
        case SDL_SCANCODE_KP_MULTIPLY: return 0x6AU;
        case SDL_SCANCODE_KP_MINUS: return 0x6DU;
        case SDL_SCANCODE_KP_PLUS: return 0x6BU;
        case SDL_SCANCODE_KP_ENTER: return 0x0100U | 0x0DU;
        default: return 0U;
      }
    }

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

    SDL_Rect compute_letterbox_rect(int win_w, int win_h, uint32_t vid_w, uint32_t vid_h) noexcept {
      if (vid_w == 0U || vid_h == 0U || win_w <= 0 || win_h <= 0) {
        return SDL_Rect {0, 0, std::max(1, win_w), std::max(1, win_h)};
      }
      const double win_aspect = static_cast<double>(win_w) / static_cast<double>(win_h);
      const double vid_aspect = static_cast<double>(vid_w) / static_cast<double>(vid_h);
      if (win_aspect > vid_aspect) {
        const int draw_h = win_h;
        const int draw_w = std::max(1, static_cast<int>(draw_h * vid_aspect));
        return SDL_Rect {(win_w - draw_w) / 2, 0, draw_w, draw_h};
      }
      const int draw_w = win_w;
      const int draw_h = std::max(1, static_cast<int>(draw_w / vid_aspect));
      return SDL_Rect {0, (win_h - draw_h) / 2, draw_w, draw_h};
    }
#endif


  }  // namespace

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

    SDL_DisplayMode dm {};
    int init_win_w = static_cast<int>(std::clamp(launch_cfg.width, 960U, 1600U));
    int init_win_h = static_cast<int>(std::clamp(launch_cfg.height, 540U, 960U));
    uint32_t monitor_w = launch_cfg.width;
    uint32_t monitor_h = launch_cfg.height;
    if (SDL_GetDesktopDisplayMode(static_cast<int>(launch_cfg.display_index), &dm) == 0 &&
        dm.w > 0 && dm.h > 0) {
      monitor_w = static_cast<uint32_t>(dm.w);
      monitor_h = static_cast<uint32_t>(dm.h);
      init_win_w = std::min(init_win_w, static_cast<int>(dm.w * 88 / 100));
      init_win_h = std::min(init_win_h, static_cast<int>(dm.h * 86 / 100));
    }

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

#if defined(VIBE_HAS_DEAR_IMGUI)
    IMGUI_CHECKVERSION();
    ImGui::CreateContext();
    ImGuiIO &io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.ConfigFlags &= ~static_cast<int>(kForbiddenImGuiViewportsEnableFlag);
    int out_rw = init_win_w;
    int out_rh = init_win_h;
#if SDL_VERSION_ATLEAST(2, 26, 0)
    SDL_GetWindowSizeInPixels(window, &out_rw, &out_rh);
#endif
    const float os_scale = (init_win_w > 0) ? (static_cast<float>(out_rw) / static_cast<float>(init_win_w)) : 1.0f;
    hud.set_dpi_scale(ImGuiStageHud::compute_recommended_dpi_scale(
      static_cast<uint32_t>(out_rw), static_cast<uint32_t>(out_rh), os_scale
    ));
    load_system_cjk_font_if_present(io, std::round(15.0f * hud.dpi_scale()));
#endif

    StageVideoOutput output;
    if (!output.open(window, video_decoder, launch_cfg.enable_hdr10 ? 0U : launch_cfg.width,
                     launch_cfg.height)) {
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
    video::FrameBudget frame_budget(launch_cfg.fps_x100 / 100U);
    bool ready = false;
    auto last_display_phase = StageDisplayTransition::Off;
    bool link_stalled = false, host_updating = false;
    bool reconnecting = false;
    int retry_seconds = 0;
    Clock::time_point reconnect_deadline {};
    Clock::time_point next_reconnect_attempt_at {};
    std::future<VspStreamTransport::ReconnectAttemptOutcome> reconnect_dial;
    StageRelayConsent relay_choice(launch_cfg.easytier_pipe_json);
    unsigned first_frame_retries = 0;
    auto retry_at = Clock::now() + std::chrono::milliseconds(900);
    bool redraw = true;
    Clock::time_point next_theme_check {};
    const auto publish_appearance = [&]() {
      next_theme_check = {};
      redraw = true;
      std::cout << "{\"event\":\"APPEARANCE\",\"theme\":\"" << theme_id(hud.theme_mode())
                << "\"}\n" << std::flush;
    };
    bool drew_hud = false;
    int result = 0;
    const DecodedVideoSurface *surface = nullptr;
    uint32_t tex_w = 0U;
    uint32_t tex_h = 0U;

    StageFfmpegAudioDecoder audio_decoder;
    std::vector<uint8_t> opus_buf(4096U);
    std::vector<float> pcm_stereo;
    bool was_playing_local_audio = true;

    HudTelemetryModel hud_model = hud.telemetry();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
    StageControls controls(transport, launch_cfg);
    io.ConfigFlags |= ImGuiConfigFlags_NoMouseCursorChange;
#endif
    hud_model.privacy_curtain_active = transport.remote_privacy_curtain_enabled();
    hud_model.host_display_name = launch_cfg.target_endpoint;
    hud.update_telemetry(hud_model);

    bool is_fullscreen = false;
#if defined(VIBE_HAS_DEAR_IMGUI)
    QuickKeys quick_keys;
#endif
    bool relative_mouse_locked = false;
    bool top_hover = false;
    uint32_t input_seq = 1U;
    uint32_t key_sync_seq = 1U;
    uint8_t key_edge_gen = 1U;
    uint32_t mouse_buttons = 0U;
    int32_t last_abs_x = 32768;
    int32_t last_abs_y = 32768;
    int32_t cum_rel_x = 0;
    int32_t cum_rel_y = 0;
    int16_t cum_wheel_v = 0;
    int16_t cum_wheel_h = 0;
    float wheel_x = 0.f, wheel_y = 0.f;

    const auto video_rect = [&](int w, int h) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (controls.stretch()) return SDL_Rect{0,0,w,h};
#else
      if (launch_cfg.preferences.stretch) return SDL_Rect{0,0,w,h};
#endif
      return compute_letterbox_rect(w,h,tex_w ? tex_w : hud_model.width, tex_h ? tex_h : hud_model.height);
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

    while (!terminate_flag && !hud.teardown_requested()) {
      const auto now_tp = Clock::now();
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
      const SDL_Rect dst_rect = video_rect(win_w,win_h);

      SDL_Event ev {};
      bool quit_loop = false;
      while (SDL_PollEvent(&ev)) {
#if defined(VIBE_HAS_DEAR_IMGUI)
        ImGui_ImplSDL2_ProcessEvent(&ev);
        const bool imgui_captures_mouse =
          (hud.is_expanded() || top_hover) && ImGui::GetIO().WantCaptureMouse;
        const bool imgui_captures_kbd =
          hud.is_expanded() && ImGui::GetIO().WantCaptureKeyboard;
#else
        const bool imgui_captures_mouse = false;
        const bool imgui_captures_kbd = false;
#endif
        if (ev.type == SDL_WINDOWEVENT) redraw = true;
        if (relay_choice.consume(ev, quit_loop)) { redraw = true; continue; }
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (ready && !awaiting_picture && (ev.type == SDL_MOUSEBUTTONDOWN || ev.type == SDL_KEYDOWN ||
            ev.type == SDL_FINGERDOWN || ev.type == SDL_CONTROLLERBUTTONDOWN)) controls.display_transition.cancel();
        if (controls.input.on_event(transport, controls.preferences(), ev, win_w, win_h, dst_rect,
                                    ready && !reconnecting && !hud.is_expanded() && !imgui_captures_mouse)) continue;
#endif
#if SDL_VERSION_ATLEAST(2, 0, 18)
        if (ev.type == SDL_WINDOWEVENT && ev.window.event == SDL_WINDOWEVENT_DISPLAY_CHANGED)
          apply_stage_icon(window);
#endif
        if (ev.type == SDL_QUIT) {
          quit_loop = true;
          break;
        }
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
          top_hover = !relative_mouse_locked && (ev.motion.y <= 18);
          if (!imgui_captures_mouse) {
            if (relative_mouse_locked) {
              cum_rel_x += ev.motion.xrel;
              cum_rel_y += ev.motion.yrel;
              (void) transport.send_pointer_key_wheel(
                0U, input_seq++, cum_rel_x, cum_rel_y, 0x00U,
                cum_wheel_v, cum_wheel_h, mouse_buttons, false, false, 0U, 0U
              );
            } else if (dst_rect.w > 0 && dst_rect.h > 0) {
              const int rel_x = std::clamp(ev.motion.x - dst_rect.x, 0, dst_rect.w);
              const int rel_y = std::clamp(ev.motion.y - dst_rect.y, 0, dst_rect.h);
              last_abs_x = (rel_x * 65535) / std::max(1, dst_rect.w);
              last_abs_y = (rel_y * 65535) / std::max(1, dst_rect.h);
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
          const float step = ev.wheel.direction == SDL_MOUSEWHEEL_FLIPPED ? -120.f : 120.f;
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
      if (quit_loop) {
        break;
      }

#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (const uint64_t cli_h = transport.raw_client_handle(); cli_h != 0U) {
        if (audio_dev != 0U) {
          const bool play_local = controls.should_play_local_audio();
          if (!play_local) {
            if (SDL_GetQueuedAudioSize(audio_dev) > 0U) SDL_ClearQueuedAudio(audio_dev);
            if (was_playing_local_audio) audio_decoder.reset();
          }
          was_playing_local_audio = play_local;
          for (int a = 0; a < 24; ++a) {
            uint16_t ch_mask = 0;
            uint32_t aseq = 0;
            const std::ptrdiff_t alen = vibe_client_pop_audio_frame(
              cli_h, &ch_mask, &aseq, opus_buf.data(), opus_buf.size()
            );
            if (alen <= 0) break;
            if (play_local &&
                audio_decoder.decode_opus_packet(
                  opus_buf.data(), static_cast<std::size_t>(alen), pcm_stereo)) {
              // Allow normal jitter bursts without underruns while capping stale stall backlog (~180 ms).
              if (SDL_GetQueuedAudioSize(audio_dev) > (48000U * 2U * sizeof(float) * 180U) / 1000U) {
                SDL_ClearQueuedAudio(audio_dev);
              }
              (void) SDL_QueueAudio(
                audio_dev,
                pcm_stereo.data(),
                static_cast<uint32_t>(pcm_stereo.size() * sizeof(float))
              );
            }
          }
        }
      }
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
          if (audio_dev != 0U) SDL_ClearQueuedAudio(audio_dev);
          audio_decoder.reset();
          host_updating = reason == VSP_ERR_HOST_UPDATING;
          reconnect_deadline = Clock::now() + std::chrono::seconds(host_updating ? 90 : 12);
          next_reconnect_attempt_at = Clock::now() + std::chrono::seconds(host_updating ? 3 : 0);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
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
            video_decoder.restart_stream();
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
                     outcome.err_code == VSP_ERR_PRIVACY_UNAVAILABLE) {
            result = outcome.err_code;
            break;
          } else if (Clock::now() >= reconnect_deadline) {
            result = VSP_ERR_CONNECTION_TIMED_OUT;
            break;
          } else {
            next_reconnect_attempt_at = Clock::now() + std::chrono::milliseconds(1200);
          }
        } else if (!reconnect_dial.valid()) {
          if (now_tp >= reconnect_deadline) {
            result = VSP_ERR_CONNECTION_TIMED_OUT;
            break;
          }
          if (now_tp >= next_reconnect_attempt_at) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            reconnect_dial = transport.start_async_reconnect(launch_cfg, controls.preferences());
#else
            reconnect_dial = transport.start_async_reconnect(launch_cfg, launch_cfg.preferences);
#endif
          }
        }
      }

      bool local_overlay = reconnecting || link_stalled, switching_video = reconnecting;
#if defined(VIBE_WITH_VSP_QUIC_FFI)
      if (ready && !reconnecting) {
        if (controls.update_experiments()) {
          surface = nullptr;
          output.clear_patch();
          video_decoder.restart_stream();
          frame_budget.reset(hud_model.fps_x100/100U);
          redraw = true;
        }
        switching_video = controls.pause_video();
        redraw |= controls.cursor.update(transport.raw_client_handle(), output, relay_choice.visible() || top_hover || hud.is_expanded(),
                                         relative_mouse_locked, window, dst_rect);
        redraw |= controls.tick(video_decoder.frames_decoded(), video_decoder.last_decode_dur_us(), hud_model.latest_e2e);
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
        if (controls.rollback()) continue;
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
        (void)vibe_client_request_video_repair(transport.raw_client_handle());
        if (first_frame_retries == 1) redraw = true;
      }
#endif
      if (fresh) {
        output.clear_patch();
        surface = &video_decoder.consume_latest_surface();
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (surface->decode_us) {
          const auto age = vibe_client_video_stage(transport.raw_client_handle(),surface->track_id,
            surface->frame_id,1,surface->decode_us);
          if (age >= 0) deadline.start = std::min(deadline.start,
              Clock::now() - std::chrono::duration_cast<Clock::duration>(
                std::chrono::microseconds(age + surface->decode_us)));
        }
#endif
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
      // The operating system is only queried while a themed surface is visible.
      // No registry or desktop settings calls run on the normal video path.
      if ((hud.is_expanded() || top_hover || show_connection)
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
        SDL_Delay(1);
        continue;
      }
      redraw = false;
      drew_hud = show_hud;
#if defined(VIBE_HAS_DEAR_IMGUI)
      if (show_hud || local_overlay || output.has_patch()) {
        apply_stitch_hud_style(hud, static_cast<uint32_t>(win_w));
        output.new_hud_frame();
        ImGui::NewFrame();
        output.draw_patch(dst);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
        if (ready) {
          controls.cursor.draw(output, dst, hud.dpi_scale(), tex_w, tex_h);
          controls.draw_summary(win_w, win_h, !show_connection && !hud.is_expanded());
        }
#endif

        if (relay_choice.visible()) {
          if (relay_choice.draw(win_w, win_h, hud.dpi_scale(),
              launch_cfg.preferences.effective_bitrate_for_tier(kRouteTierRelay))) (void)hud.handle_hotkey(true, true, true, 'Q');
        } else if (show_connection) {
          draw_connection_status(hud, win_w, win_h, retry_seconds, link_stalled,
                                 ready && awaiting_picture, first_frame_retries > 0, host_updating, display_phase);
        }

        if (!relay_choice.visible() && !hud.is_expanded() && (top_hover || pass.alert_badge_visible)) {
            ImGui::SetNextWindowPos(ImVec2(static_cast<float>(win_w) * 0.5f, 8.0f), ImGuiCond_Always, ImVec2(0.5f, 0.0f));
            if (ImGui::Begin("##vibe_top_pill", nullptr,
                             ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_AlwaysAutoResize)) {
              const std::string pill_label = pass.alert_badge_visible
                ? (pass.alert_badge_text + ::vv::ui::expand_menu())
                : std::string(::vv::ui::controls());
              if (ImGui::Button(pill_label.c_str())) {
                hud.set_expanded(true, false);
              }
            }
          ImGui::End();
        } else if (!relay_choice.visible() && hud.is_expanded()) {
          ImGui::SetNextWindowPos(
            ImVec2(static_cast<float>(win_w) * 0.5f, pass.metrics.top_pill_offset_y),
            ImGuiCond_Always, ImVec2(0.5f, 0.0f)
          );
          const auto drawer_w = std::max(1.f, std::min(win_w-24.f, pass.metrics.effective_pill_width));
          const auto drawer_h = std::max(1.f, win_h - 2.f*pass.metrics.top_pill_offset_y);
          ImGui::SetNextWindowSizeConstraints({drawer_w, 0.f}, {drawer_w, drawer_h});
          if (ImGui::Begin("##vibe_stage_drawer", nullptr,
                           ImGuiWindowFlags_NoTitleBar | ImGuiWindowFlags_NoResize |
                           ImGuiWindowFlags_NoMove | ImGuiWindowFlags_AlwaysAutoResize)) {
            ImGui::TextWrapped("%s   ·   %ux%u   ·   %.2f Hz   ·   %.3f Mbps",
                        video_decoder.active_decoder_label().c_str(),
                        tex_w ? tex_w : hud_model.width, tex_h ? tex_h : hud_model.height,
                        hud_model.fps_x100 / 100.0, hud_model.bitrate_kbps / 1000.0);
#if defined(VIBE_WITH_VSP_QUIC_FFI)
            const bool can_protect = controls.display_controls_available();
            if (!reconnecting) controls.draw_route_header();
            ImGui::Separator();
            if (ready && !reconnecting) {
              controls.video_controls(hud_model, monitor_w, monitor_h, [&] {
                frame_budget.reset(hud_model.fps_x100/100U);
                hud.update_telemetry(hud_model);
              });
              relay_choice.draw_setting(transport, controls.preferences().effective_bitrate_for_tier(kRouteTierRelay));
              controls.show_controls(true);
            }
#else
            const bool can_protect = true;
#endif
            ImGui::Separator();
            ImGui::BeginDisabled(reconnecting || !can_protect);
            bool privacy_screen_on = transport.remote_privacy_screen_enabled();
            if (ImGui::Checkbox(::vv::ui::privacy(), &privacy_screen_on)) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
              controls.save_privacy_screen(privacy_screen_on);
#else
              (void) transport.set_remote_privacy_screen(privacy_screen_on, launch_cfg.preferences.curtain);
#endif
              hud_model.privacy_curtain_active = transport.remote_privacy_curtain_enabled();
              hud.update_telemetry(hud_model);
            }
            if (ImGui::IsItemHovered()) {
              ImGui::SetTooltip(::vv::ui::privacy_hint());
            }
            next_checkbox(::vv::ui::curtain());
            const bool curtain_locked = transport.remote_privacy_screen_enabled();
            bool curtain_on = curtain_locked ? true : transport.remote_privacy_curtain_enabled();
            ImGui::BeginDisabled(curtain_locked);
            if (ImGui::Checkbox(::vv::ui::curtain(), &curtain_on)) {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
              controls.save_curtain(curtain_on);
#else
              (void) transport.set_remote_privacy_curtain(curtain_on);
#endif
              hud_model.privacy_curtain_active = transport.remote_privacy_curtain_enabled();
              hud.update_telemetry(hud_model);
            }
            ImGui::EndDisabled();
            if (can_protect && ImGui::IsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled)) {
              ImGui::SetTooltip(curtain_locked
                ? ::vv::ui::curtain_hint()
                : ::vv::ui::curtain_short());
            }
            ImGui::EndDisabled();
            if (!can_protect) ImGui::TextDisabled(::vv::ui::privacy_unsupported());
            ImGui::Separator();
            if (ImGui::Button(is_fullscreen ? ::vv::ui::exit_fullscreen() : ::vv::ui::fullscreen())) {
              is_fullscreen = !is_fullscreen;
              (void) SDL_SetWindowFullscreen(
                window,
                is_fullscreen ? static_cast<Uint32>(SDL_WINDOW_FULLSCREEN_DESKTOP) : 0U
              );
            }
            next_control(::vv::ui::release_mouse());
            if (ImGui::Button(relative_mouse_locked ? ::vv::ui::release_mouse() : ::vv::ui::lock_mouse())) {
              relative_mouse_locked = !relative_mouse_locked;
              (void) SDL_SetRelativeMouseMode(relative_mouse_locked ? SDL_TRUE : SDL_FALSE);
            }
            next_control(::vv::ui::keyboard());
            ImGui::BeginDisabled(!ready || reconnecting);
            quick_keys.draw(emit_key_edge);
            next_control("Ctrl+Alt+Del");
            if (ImGui::Button("Ctrl+Alt+Del")) {
              (void) hud.trigger_send_ctrl_alt_del();
              send_ctrl_alt_del_combo();
            }
            ImGui::EndDisabled();
            if (draw_theme_menu(hud)) publish_appearance();
            next_control(::vv::ui::collapse());
            if (ImGui::Button(::vv::ui::collapse())) {
              hud.set_expanded(false, false);
            }
            ImGui::SameLine();
            if (ImGui::Button(::vv::ui::disconnect())) {
              (void) hud.handle_hotkey(true, true, true, 'Q');
            }
          }
          ImGui::End();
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
          if (patch) output.clear_patch();
        } else {
#if defined(VIBE_WITH_VSP_QUIC_FFI)
          if (fresh) { finish_picture(true); controls.new_picture(); }
          if (fresh || patch) controls.display_transition.presented(Clock::now());
#endif
          if (fresh) awaiting_picture = false;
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
      if (!fresh && !patch && !wait_media()) break;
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
#endif
  }

}  // namespace vibe::stage
