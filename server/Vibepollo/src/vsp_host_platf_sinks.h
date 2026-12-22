/**
 * @file src/vsp_host_platf_sinks.h
 * @brief Decoupled OS `platf::*` input-sink adapter for `VspHostCoordinator` (< 260 lines):
 *        - Wires keyboard (`0x0100` extended normalization), relative/absolute mouse (active-capture viewport),
 *          mouse buttons, 120-detent vertical/horizontal scroll, UTF-8 IME commits, 8-phase touch & lossless
 *          signed Cartesian stylus `(tilt_x_deg, tilt_y_deg)` / barrel `twist_deg`, `on_gamepad` (lazy
 *          16-slot `platf::alloc_gamepad` + `platf::gamepad_update`), and `"VM"` / Opus `on_uplink_mic`.
 */
#pragma once

#ifndef VIBE_VSP_COORDINATOR_STANDALONE_TEST

  #include <algorithm>
  #include <array>
  #include <charconv>
  #include <cmath>
  #include <cstdint>
  #include <memory>
  #include <mutex>
  #include <string_view>
  #include <utility>

  #ifdef _WIN32
    #ifndef WIN32_LEAN_AND_MEAN
      #define WIN32_LEAN_AND_MEAN
    #endif
    #include <windows.h>
  #endif

  #include <Limelight.h>
  #include "config.h"
  #include "platform/common.h"
  #include "thread_safe.h"
  #include "vsp_host_coordinator.h"

namespace vibe::coordinator::detail {

  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_HOVER) == LI_TOUCH_EVENT_HOVER);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_DOWN) == LI_TOUCH_EVENT_DOWN);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_UP) == LI_TOUCH_EVENT_UP);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_MOVE) == LI_TOUCH_EVENT_MOVE);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_CANCEL) == LI_TOUCH_EVENT_CANCEL);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_BUTTON_ONLY) == LI_TOUCH_EVENT_BUTTON_ONLY);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_HOVER_LEAVE) == LI_TOUCH_EVENT_HOVER_LEAVE);
  static_assert(map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_CANCEL_ALL) == LI_TOUCH_EVENT_CANCEL_ALL);

  [[nodiscard]] inline std::pair<int, int> parse_configured_manual_resolution(std::string_view spec) noexcept {
    const auto sep = spec.find_first_of("xX");
    if (sep == std::string_view::npos || sep == 0 || sep + 1 >= spec.size()) {
      return {0, 0};
    }
    int w = 0, h = 0;
    const auto w_sv = spec.substr(0, sep);
    const auto h_sv = spec.substr(sep + 1);
    auto [p1, e1] = std::from_chars(w_sv.data(), w_sv.data() + w_sv.size(), w);
    auto [p2, e2] = std::from_chars(h_sv.data(), h_sv.data() + h_sv.size(), h);
    if (e1 == std::errc {} && p1 == w_sv.data() + w_sv.size() &&
        e2 == std::errc {} && p2 == h_sv.data() + h_sv.size() && w > 0 && h > 0) {
      return {w, h};
    }
    return {0, 0};
  }

  [[nodiscard]] inline platf::touch_port_t query_live_touch_viewport() noexcept {
    const auto snap = VspHostCoordinator::instance().active_capture_touch_port();
    if (snap.active && snap.monitor_width > 0 && snap.monitor_height > 0) {
      return platf::touch_port_t {
        snap.offset_x, snap.offset_y, snap.monitor_width, snap.monitor_height, 0, 0, snap.output_name
      };
    }
    int os_vw = 0;
    int os_vh = 0;
  #ifdef _WIN32
    os_vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    os_vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
  #endif
    const auto [cfg_w, cfg_h] = parse_configured_manual_resolution(config::video.dd.manual_resolution);
    const auto [w, h] = resolve_touch_viewport_dimensions(os_vw, os_vh, cfg_w, cfg_h);
    return platf::touch_port_t {0, 0, w, h, w, h, {}};
  }

  struct HostPlatfInputContextHolder {
    platf::input_t input;
    std::unique_ptr<platf::client_input_t> client_ctx;
    safe::mail_t local_mail;
    platf::feedback_queue_t feedback_queue;
    std::mutex gamepad_mutex;
    std::array<bool, platf::MAX_GAMEPADS> gamepad_allocated {};
    std::array<bool, platf::MAX_GAMEPADS> gamepad_alloc_failed {};

    HostPlatfInputContextHolder() :
        input(platf::input()),
        client_ctx(input ? platf::allocate_client_input_context(input) : nullptr),
        local_mail(std::make_shared<safe::mail_raw_t>()),
        feedback_queue(local_mail->queue<platf::gamepad_feedback_msg_t>("vsp_gamepad_feedback", 32, true)) {}

    ~HostPlatfInputContextHolder() {
      if (input) {
        std::lock_guard<std::mutex> glk(gamepad_mutex);
        for (std::size_t i = 0; i < gamepad_allocated.size(); ++i) {
          if (gamepad_allocated[i]) {
            platf::free_gamepad(input, static_cast<int>(i));
            gamepad_allocated[i] = false;
          }
        }
      }
    }

    bool ensure_gamepad_slot(uint8_t controller_id) noexcept {
      if (!input || controller_id >= platf::MAX_GAMEPADS) {
        return false;
      }
      std::lock_guard<std::mutex> glk(gamepad_mutex);
      if (gamepad_allocated[controller_id]) {
        return true;
      }
      if (gamepad_alloc_failed[controller_id]) {
        return false;
      }
      const platf::gamepad_id_t id {static_cast<int>(controller_id), controller_id};
      const platf::gamepad_arrival_t arrival {LI_CTYPE_XBOX, 0, 0xFFFFU, false, 0};
      if (platf::alloc_gamepad(input, id, arrival, feedback_queue) == 0) {
        gamepad_allocated[controller_id] = true;
        return true;
      }
      gamepad_alloc_failed[controller_id] = true;
      return false;
    }
  };

  inline std::shared_ptr<HostPlatfInputContextHolder> acquire_shared_platf_input_holder() {
    static std::mutex s_holder_mutex;
    static std::shared_ptr<HostPlatfInputContextHolder> s_holder;
    std::lock_guard<std::mutex> lk(s_holder_mutex);
    if (!s_holder || !s_holder->input) {
      s_holder = std::make_shared<HostPlatfInputContextHolder>();
    }
    return s_holder;
  }

  inline vibe::bridge::VspHostInputSinks build_production_platf_sinks() {
    auto holder = acquire_shared_platf_input_holder();
    vibe::bridge::VspHostInputSinks sinks {};
    sinks.on_uplink_mic = [](const vibe::quic::UplinkMicPacket &pkt) {
      (void) VspHostCoordinator::instance().on_uplink_mic_packet(pkt);
    };
    if (!holder || !holder->input) {
      return sinks;
    }

    auto cancel_all_ptrs = [holder]() {
      if (!holder->client_ctx) {
        return;
      }
      const platf::touch_port_t vp = query_live_touch_viewport();
      platf::touch_input_t t_cancel {};
      t_cancel.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
      platf::touch_update(holder->client_ctx.get(), vp, t_cancel);
      platf::pen_input_t p_cancel {};
      p_cancel.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
      platf::pen_update(holder->client_ctx.get(), vp, p_cancel);
    };

    sinks.on_relative_mouse = [holder](uint8_t, int32_t dx, int32_t dy) {
      platf::move_mouse(holder->input, static_cast<int>(dx), static_cast<int>(dy));
    };
    sinks.on_absolute_mouse = [holder](uint8_t, int32_t abs_x, int32_t abs_y) {
      const auto snap = VspHostCoordinator::instance().active_capture_touch_port();
      const auto target = map_vsp_abs_mouse_to_viewport(snap, abs_x, abs_y);
      const platf::touch_port_t vp {
        target.offset_x, target.offset_y, target.span_width, target.span_height, 0, 0, snap.output_name
      };
      platf::abs_mouse(holder->input, vp, target.rel_x, target.rel_y);
    };
    sinks.on_mouse_button = [holder](uint8_t, int button_number, bool release) {
      platf::button_mouse(holder->input, button_number, release);
    };
    sinks.on_vertical_scroll = [holder](uint8_t, int32_t wheel_delta_120) {
      platf::scroll(holder->input, static_cast<int>(wheel_delta_120));
    };
    sinks.on_horizontal_scroll = [holder](uint8_t, int32_t hwheel_delta_120) {
      platf::hscroll(holder->input, static_cast<int>(hwheel_delta_120));
    };
    sinks.on_keyboard_key = [holder](uint8_t, uint16_t modcode, bool release, uint8_t flags) {
      const auto [norm_modcode, norm_flags] = normalize_vsp_key_for_platf(modcode, flags);
      platf::keyboard_update(holder->input, norm_modcode, release, norm_flags);
    };
    sinks.on_gamepad = [holder](const VibeCServerGamepadEvent &gp) {
      const uint8_t slot = static_cast<uint8_t>(gp.controller_id & 0x0FU);
      if (!holder->ensure_gamepad_slot(slot)) {
        return;
      }
      const platf::gamepad_state_t state {
        gp.button_flags, gp.lt, gp.rt, gp.lx, gp.ly, gp.rx, gp.ry
      };
      platf::gamepad_update(holder->input, static_cast<int>(slot), state);
    };
    sinks.on_unicode_utf8 = [holder](uint8_t, std::string_view utf8_text) {
      if (!utf8_text.empty()) {
        platf::unicode(holder->input, utf8_text.data(), static_cast<int>(utf8_text.size()));
      }
    };
    sinks.on_cancel_all_pointers = cancel_all_ptrs;
    sinks.on_touch_frame = [holder, cancel_all_ptrs](const vibe::quic::TouchFramePacket &tf) {
      if (!holder->client_ctx) {
        return;
      }
      const platf::touch_port_t live_viewport = query_live_touch_viewport();
      for (const auto &c : tf.contacts) {
        if (c.phase == VSP_TOUCH_PHASE_CANCEL_ALL) {
          cancel_all_ptrs();
          continue;
        }
        const float nx = std::isfinite(c.norm_x) ? std::clamp(c.norm_x, 0.0f, 1.0f) : 0.0f;
        const float ny = std::isfinite(c.norm_y) ? std::clamp(c.norm_y, 0.0f, 1.0f) : 0.0f;
        const float pr = std::isfinite(c.pressure) ? std::clamp(c.pressure, 0.0f, 1.0f) : 0.5f;
        const std::uint8_t ev_type = map_vsp_touch_phase_to_li_code(c.phase);
        const std::uint16_t rot = static_cast<std::uint16_t>(c.twist_deg % 360U);

        if (c.tool_type == VSP_TOUCH_TOOL_PEN_STYLUS || c.tool_type == VSP_TOUCH_TOOL_PEN_ERASER) {
          const float tilt_mag = std::hypot(static_cast<float>(c.tilt_x_deg), static_cast<float>(c.tilt_y_deg));
          platf::pen_input_t pen {};
          pen.eventType = ev_type;
          pen.toolType = (c.tool_type == VSP_TOUCH_TOOL_PEN_ERASER) ? LI_TOOL_TYPE_ERASER : LI_TOOL_TYPE_PEN;
          pen.penButtons = static_cast<std::uint8_t>(c.barrel_buttons & 0x07U);
          pen.tilt = static_cast<std::uint8_t>(std::clamp(static_cast<int>(std::lround(tilt_mag)), 0, 90));
          pen.rotation = rot;
          pen.x = nx;
          pen.y = ny;
          pen.pressureOrDistance = pr;
          pen.has_cartesian_tilt = true;
          pen.tilt_x_deg = static_cast<std::int8_t>(std::clamp<int>(c.tilt_x_deg, -90, 90));
          pen.tilt_y_deg = static_cast<std::int8_t>(std::clamp<int>(c.tilt_y_deg, -90, 90));
          pen.has_barrel_twist = (c.twist_deg > 0U);
          platf::pen_update(holder->client_ctx.get(), live_viewport, pen);
        } else {
          platf::touch_input_t touch {};
          touch.eventType = ev_type;
          touch.rotation = rot;
          touch.pointerId = c.pointer_id;
          touch.x = nx;
          touch.y = ny;
          touch.pressureOrDistance = pr;
          platf::touch_update(holder->client_ctx.get(), live_viewport, touch);
        }
      }
    };
    return sinks;
  }

}  // namespace vibe::coordinator::detail

#endif  // !VIBE_VSP_COORDINATOR_STANDALONE_TEST
