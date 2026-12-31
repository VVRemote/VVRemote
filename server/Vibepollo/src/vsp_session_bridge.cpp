/**
 * @file src/vsp_session_bridge.cpp
 * @brief Implementation of `VspSessionBridge`: `0xE0/0xE1` extended scancode key routing (delegated to
 *        `vsp_host_input_mapping.h` SSOT), per-slot 512-entry `track_id` ownership, fixed HID mouse button order
 *        (`bit1=Right(3), bit2=Middle(2)`), 16-slot gamepad state drain & neutral-reset on teardown, 3-tier
 *        dynamic reconfigure routing, Quick-Sidebar `< 1 RTT` privacy-curtain toggle (`VSP_NOTICE_SET_PRIVACY_CURTAIN = 7`),
 *        `KeyStateSync(all_keys_up)` reconciliation, `vsp.touch.v1` touch/pen frames, and IME/mic (< 445 lines).
 */
#include "vsp_session_bridge.h"

#include <algorithm>
#include <utility>

#include "vsp_host_input_mapping.h"

namespace vibe::bridge {

  namespace {
    constexpr uint8_t kVkBack = 0x08U;
    constexpr uint32_t kMouseButtons5BitMask = 0x1FU;
  }  // namespace

  VspTransportSourceOps VspTransportSourceOps::from_runtime(vibe::quic::VspServerRuntime &rt) {
    VspTransportSourceOps ops {};
    ops.pop_input_event = [&rt]() {
      return rt.pop_input_event();
    };
    ops.pop_gamepad_event = [&rt]() {
      return rt.pop_gamepad_event();
    };
    ops.pop_reconfigure_event = [&rt]() {
      return rt.pop_reconfigure_event();
    };
    ops.pop_privacy_curtain_event = [&rt]() {
      return rt.pop_privacy_curtain_event();
    };
    ops.pop_key_sync = [&rt]() {
      return rt.pop_key_sync();
    };
    ops.pop_touch_frame = [&rt]() {
      return rt.pop_touch_frame();
    };
    ops.take_pointer_delta_track = [&rt](uint8_t track_id) {
      return rt.take_pointer_delta_track(track_id);
    };
    ops.pop_ime_event = [&rt]() {
      return rt.pop_ime_event();
    };
    ops.pop_uplink_mic = [&rt]() {
      return rt.pop_uplink_mic();
    };
    ops.send_video_frame_packetized = [&rt](
                                        uint8_t track_id,
                                        uint32_t frame_id,
                                        uint8_t frame_flags,
                                        uint8_t fec_pct,
                                        const uint8_t *frame_ptr,
                                        std::size_t frame_len
                                      ) {
      return rt.send_video_frame_packetized(track_id, frame_id, frame_flags, fec_pct, frame_ptr, frame_len);
    };
    ops.send_video_frame_packetized_ex = [&rt](
                                           uint8_t track_id,
                                           uint32_t frame_id,
                                           uint8_t frame_flags,
                                           std::optional<uint8_t> explicit_ref_slot,
                                           uint8_t fec_pct,
                                           uint8_t min_parity_shards,
                                           const uint8_t *frame_ptr,
                                           std::size_t frame_len
                                         ) {
      return rt.send_video_frame_packetized_ex(
        track_id, frame_id, frame_flags, explicit_ref_slot, fec_pct, min_parity_shards, frame_ptr, frame_len
      );
    };
    return ops;
  }

  VspSessionBridge::VspSessionBridge(VspTransportSourceOps transport_ops, VspHostInputSinks host_sinks) :
      transport_(std::move(transport_ops)),
      sinks_(std::move(host_sinks)) {}

  VspSessionBridge::VspSessionBridge(vibe::quic::VspServerRuntime &runtime, VspHostInputSinks host_sinks) :
      VspSessionBridge(VspTransportSourceOps::from_runtime(runtime), std::move(host_sinks)) {}

  VspSessionBridge::~VspSessionBridge() {
    release_all_held_inputs();
  }

  VspBridgeDrainStats VspSessionBridge::pump_once(
    uint32_t max_input_events,
    uint32_t max_ime_events,
    uint32_t max_mic_packets,
    uint32_t max_touch_frames
  ) {
    VspBridgeDrainStats stats {};
    auto *gate = sinks_.display_input;
    const auto ticket = gate ? gate->ticket() : 0;
    if (ticket && !discarding_input_) release_all_held_inputs();
    discarding_input_ = ticket != 0;

    if (transport_.pop_input_event) {
      for (uint32_t i = 0; i < max_input_events; ++i) {
        auto ev_opt = transport_.pop_input_event();
        if (!ev_opt.has_value()) {
          break;
        }
        ++stats.input_events_drained;
        if (!ticket) dispatch_single_input_event(*ev_opt, stats);
      }
    }

    if (transport_.pop_gamepad_event) {
      for (uint32_t i = 0; i < max_input_events; ++i) {
        auto gp_opt = transport_.pop_gamepad_event();
        if (!gp_opt.has_value()) {
          break;
        }
        ++stats.gamepad_events_drained;
        if (ticket) continue;
        if (gp_opt->controller_id < kMaxSupportedGamepads) {
          active_gamepads_.set(gp_opt->controller_id);
        }
        if (sinks_.on_gamepad) {
          sinks_.on_gamepad(*gp_opt);
        }
      }
    }

    if (transport_.pop_reconfigure_event) {
      for (uint32_t i = 0; i < 8U; ++i) {
        auto rc_opt = transport_.pop_reconfigure_event();
        if (!rc_opt.has_value()) {
          break;
        }
        ++stats.reconfigure_events_drained;
        if (sinks_.on_reconfigure) {
          sinks_.on_reconfigure(*rc_opt);
        }
      }
    }

    if (transport_.pop_privacy_curtain_event) {
      for (uint32_t i = 0; i < 8U; ++i) {
        auto pc_opt = transport_.pop_privacy_curtain_event();
        if (!pc_opt.has_value()) {
          break;
        }
        ++stats.privacy_curtain_events_drained;
        if (sinks_.on_privacy_curtain) {
          sinks_.on_privacy_curtain(*pc_opt);
        }
      }
    }

    if (transport_.pop_key_sync) {
      for (uint32_t i = 0; i < 16U; ++i) {
        auto sync_opt = transport_.pop_key_sync();
        if (!sync_opt.has_value()) {
          break;
        }
        ++stats.key_syncs_drained;
        if (!ticket) dispatch_single_key_sync(*sync_opt, stats);
      }
    }

    if (transport_.pop_touch_frame) {
      std::optional<quic::TouchFramePacket> pending;
      for (uint32_t i = 0; i < max_touch_frames; ++i) {
        auto tf_opt = transport_.pop_touch_frame();
        if (!tf_opt.has_value()) {
          break;
        }
        ++stats.touch_frames_drained;
        if (ticket) continue;
        if (pending && sinks_.on_touch_frame && !can_coalesce_finger_move(*pending, *tf_opt))
          sinks_.on_touch_frame(*pending);
        pending = std::move(tf_opt);
      }
      if (pending && sinks_.on_touch_frame) sinks_.on_touch_frame(*pending);
    }

    if (transport_.pop_ime_event) {
      for (uint32_t i = 0; i < max_ime_events; ++i) {
        auto ime_opt = transport_.pop_ime_event();
        if (!ime_opt.has_value()) {
          break;
        }
        ++stats.ime_events_drained;
        if (!ticket) dispatch_single_ime_event(*ime_opt);
      }
    }

    if (transport_.pop_uplink_mic) {
      for (uint32_t i = 0; i < max_mic_packets; ++i) {
        auto mic_opt = transport_.pop_uplink_mic();
        if (!mic_opt.has_value()) {
          break;
        }
        ++stats.uplink_mic_packets_drained;
        if (sinks_.on_uplink_mic) {
          sinks_.on_uplink_mic(*mic_opt);
        }
      }
    }

    // A full batch may have left older input behind. Keep draining without
    // replaying it. Privacy, display reconfiguration and audio remain live.
    if (ticket && stats.input_events_drained < max_input_events &&
        stats.gamepad_events_drained < max_input_events && stats.key_syncs_drained < 16U &&
        stats.touch_frames_drained < max_touch_frames && stats.ime_events_drained < max_ime_events) {
      gate->drained(ticket);
    }
    return stats;
  }

  std::pair<int32_t, int32_t> VspSessionBridge::flush_track_pointer_delta(uint8_t track_id) {
    if (!transport_.take_pointer_delta_track) {
      return {0, 0};
    }
    const auto [dx, dy] = transport_.take_pointer_delta_track(track_id);
    if (sinks_.display_input && sinks_.display_input->blocked()) return {0, 0};
    if ((dx != 0 || dy != 0) && sinks_.on_relative_mouse) {
      sinks_.on_relative_mouse(track_id, dx, dy);
    }
    return {dx, dy};
  }

  int VspSessionBridge::send_packetized_video_frame(
    uint8_t track_id,
    uint32_t frame_id,
    bool is_keyframe,
    bool mark_as_ltr,
    uint8_t fec_pct,
    const uint8_t *frame_bytes,
    std::size_t frame_len,
    bool is_ltr_repair,
    std::optional<uint8_t> explicit_ref_slot
  ) {
    if ((!transport_.send_video_frame_packetized && !transport_.send_video_frame_packetized_ex) ||
        (!frame_bytes && frame_len > 0)) {
      return -1;
    }
    uint8_t flags = VSP_VIDEO_FLAG_END_OF_FRAME;
    if (is_keyframe) {
      flags |= VSP_VIDEO_FLAG_KEYFRAME;
    }
    if (mark_as_ltr) {
      flags |= VSP_VIDEO_FLAG_LTR_MARK;
    }
    if (is_ltr_repair) {
      flags |= VSP_VIDEO_FLAG_LTR_REPAIR;
    }
    if (transport_.send_video_frame_packetized_ex) {
      const uint8_t min_parity = (fec_pct > 0 && (is_keyframe || is_ltr_repair)) ? 1U : 0U;
      return transport_.send_video_frame_packetized_ex(
        track_id, frame_id, flags, explicit_ref_slot, fec_pct, min_parity, frame_bytes, frame_len
      );
    }
    return transport_.send_video_frame_packetized(track_id, frame_id, flags, fec_pct, frame_bytes, frame_len);
  }

  void VspSessionBridge::dispatch_single_input_event(
    const VibeCServerInputEvent &ev,
    VspBridgeDrainStats &stats
  ) {
    const std::size_t track_slot = ev.track_id % kMaxSupportedTracks;
    const bool is_abs = (ev.pointer_flags & VSP_POINTER_MODE_ABSOLUTE) != 0;

    if (is_abs) {
      if (sinks_.on_absolute_mouse) {
        sinks_.on_absolute_mouse(ev.track_id, ev.dx_or_abs_x, ev.dy_or_abs_y);
      }
    } else if (ev.dx_or_abs_x != 0 || ev.dy_or_abs_y != 0) {
      if (sinks_.on_relative_mouse) {
        sinks_.on_relative_mouse(ev.track_id, ev.dx_or_abs_x, ev.dy_or_abs_y);
      }
    }

    const uint32_t cur_buttons = ev.button_flags & kMouseButtons5BitMask;
    const uint32_t prev_buttons = track_mouse_buttons_[track_slot];
    const uint32_t changed = cur_buttons ^ prev_buttons;
    if (changed != 0) {
      track_mouse_buttons_[track_slot] = cur_buttons;
      for (std::size_t btn_idx = 0; btn_idx < kHidBitToHostMouseButton.size(); ++btn_idx) {
        const uint32_t mask = (1U << btn_idx);
        if ((changed & mask) != 0) {
          const bool release = (cur_buttons & mask) == 0;
          ++stats.mouse_button_edges_dispatched;
          if (sinks_.on_mouse_button) {
            sinks_.on_mouse_button(ev.track_id, kHidBitToHostMouseButton[btn_idx], release);
          }
        }
      }
    }

    if (ev.wheel_v_120 != 0 && sinks_.on_vertical_scroll) {
      sinks_.on_vertical_scroll(ev.track_id, static_cast<int32_t>(ev.wheel_v_120));
    }
    if (ev.wheel_h_120 != 0 && sinks_.on_horizontal_scroll) {
      sinks_.on_horizontal_scroll(ev.track_id, static_cast<int32_t>(ev.wheel_h_120));
    }

    if (ev.has_key_edge != 0) {
      const uint16_t modcode = vibe::coordinator::normalize_vsp_edge_vk_code(ev.edge_vk_code);
      if (modcode != 0) {
        const bool ext_e0 = (modcode & VSP_KEY_EDGE_EXTENDED_E0) != 0;
        const uint8_t kbe_flags = ext_e0 ? kHostKbeFlagExtended : 0U;
        const bool release = (ev.edge_is_down == 0);

        // The OS bridge owns typematic repeat. A repeated DOWN is a state
        // confirmation, not a second physical press.
        if (held_keys_.test(modcode) == !release) {
          return;
        }
        held_keys_.set(modcode, !release);
        if (!release) {
          held_key_tracks_[modcode] = ev.track_id;
        }
        ++stats.key_edges_dispatched;
        if (sinks_.on_keyboard_key) {
          sinks_.on_keyboard_key(ev.track_id, modcode, release, kbe_flags);
        }
      }
    }
  }

  void VspSessionBridge::dispatch_single_key_sync(
    const vibe::quic::KeyStateSyncPacket &sync,
    VspBridgeDrainStats &stats
  ) {
    if (sync.meta.all_keys_up != 0) {
      stats.key_edges_dispatched += release_all_held_inputs();
      return;
    }
    const uint8_t track_u8 = static_cast<uint8_t>(sync.meta.track_id & 0xFFU);
    std::bitset<512> still_pressed {};
    for (const uint32_t raw_vk : sync.pressed_vk_codes) {
      const uint16_t modcode = vibe::coordinator::normalize_vsp_edge_vk_code(raw_vk);
      if (modcode != 0 && modcode < still_pressed.size()) {
        still_pressed.set(modcode);
      }
    }
    for (std::size_t code = 0; code < held_keys_.size(); ++code) {
      if (held_keys_.test(code) && held_key_tracks_[code] == track_u8 && !still_pressed.test(code)) {
        held_keys_.reset(code);
        ++stats.key_edges_dispatched;
        if (sinks_.on_keyboard_key) {
          const bool is_ext = (code & VSP_KEY_EDGE_EXTENDED_E0) != 0;
          sinks_.on_keyboard_key(
            track_u8,
            static_cast<uint16_t>(code),
            true,
            is_ext ? kHostKbeFlagExtended : 0U
          );
        }
      }
    }
  }

  void VspSessionBridge::synthesize_backspaces(uint8_t track_id, uint32_t count) {
    if (!sinks_.on_keyboard_key || count == 0) {
      return;
    }
    const uint32_t capped = (std::min)(count, kMaxSurroundingDeleteChars);
    for (uint32_t i = 0; i < capped; ++i) {
      sinks_.on_keyboard_key(track_id, kVkBack, false, 0U);
      sinks_.on_keyboard_key(track_id, kVkBack, true, 0U);
    }
  }

  void VspSessionBridge::dispatch_single_ime_event(const vibe::quic::ImeEventPacket &ime) {
    const uint8_t track_id = static_cast<uint8_t>(ime.meta.track_id & 0xFFU);
    switch (ime.meta.action) {
      case VSP_IME_ACTION_COMMIT_UTF8:
        if (ime.meta.delete_before_chars > 0) {
          synthesize_backspaces(track_id, ime.meta.delete_before_chars);
        }
        if (!ime.text_utf8.empty() && sinks_.on_unicode_utf8) {
          sinks_.on_unicode_utf8(track_id, ime.text_utf8);
        }
        break;
      case VSP_IME_ACTION_DELETE_SURROUNDING:
        synthesize_backspaces(track_id, ime.meta.delete_before_chars);
        break;
      case VSP_IME_ACTION_PREEDIT_COMPOSITION:
        if (sinks_.on_ime_preedit) {
          sinks_.on_ime_preedit(track_id, ime.text_utf8, ime.meta.cursor_char_offset, false);
        }
        break;
      case VSP_IME_ACTION_CLEAR_COMPOSITION:
        if (sinks_.on_ime_preedit) {
          sinks_.on_ime_preedit(track_id, {}, 0, true);
        }
        break;
      default:
        break;
    }
  }

  uint32_t VspSessionBridge::release_all_held_inputs() noexcept {
    uint32_t released = 0;
    for (std::size_t code = 0; code < held_keys_.size(); ++code) {
      if (held_keys_.test(code)) {
        held_keys_.reset(code);
        const uint8_t owner_track = held_key_tracks_[code];
        held_key_tracks_[code] = 0;
        ++released;
        if (sinks_.on_keyboard_key) {
          const bool is_ext = (code & VSP_KEY_EDGE_EXTENDED_E0) != 0;
          sinks_.on_keyboard_key(
            owner_track,
            static_cast<uint16_t>(code),
            true,
            is_ext ? kHostKbeFlagExtended : 0U
          );
        }
      }
    }
    for (std::size_t slot = 0; slot < kMaxSupportedTracks; ++slot) {
      const uint32_t held = track_mouse_buttons_[slot];
      if (held != 0) {
        track_mouse_buttons_[slot] = 0;
        for (std::size_t btn_idx = 0; btn_idx < kHidBitToHostMouseButton.size(); ++btn_idx) {
          if ((held & (1U << btn_idx)) != 0) {
            ++released;
            if (sinks_.on_mouse_button) {
              sinks_.on_mouse_button(static_cast<uint8_t>(slot), kHidBitToHostMouseButton[btn_idx], true);
            }
          }
        }
      }
    }
    for (std::size_t cid = 0; cid < kMaxSupportedGamepads; ++cid) {
      if (active_gamepads_.test(cid)) {
        active_gamepads_.reset(cid);
        ++released;
        if (sinks_.on_gamepad) {
          VibeCServerGamepadEvent neutral {};
          neutral.controller_id = static_cast<uint8_t>(cid);
          sinks_.on_gamepad(neutral);
        }
      }
    }
    if (sinks_.on_cancel_all_pointers) {
      sinks_.on_cancel_all_pointers();
    }
    return released;
  }

}  // namespace vibe::bridge
