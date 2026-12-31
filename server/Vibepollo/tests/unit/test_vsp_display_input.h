#pragma once

#include "../../src/vsp_session_bridge.h"
#include <cassert>
#include <deque>

// No OS input or desktop handles. Exercise the production dispatch and
// release paths with a backlog larger than one bounded pump pass.
inline void test_vsp_display_input() {
  using namespace vibe;
  bridge::DisplayInputGate gate;
  bridge::VspTransportSourceOps ops {};
  bridge::VspHostInputSinks sinks {};
  sinks.display_input = &gate;
  std::deque<VibeCServerInputEvent> keys;
  std::deque<VibeCServerGamepadEvent> pads;
  std::deque<quic::TouchFramePacket> touches;
  std::deque<quic::KeyStateSyncPacket> syncs;
  std::deque<quic::ImeEventPacket> edits;
  std::deque<VibeCReconfigureEvent> modes;
  std::deque<bool> privacy;
  const auto pop = []<class T>(std::deque<T> &queue) {
    return [&queue]() -> std::optional<T> {
      if (queue.empty()) return {};
      T event = std::move(queue.front());
      queue.pop_front();
      return event;
    };
  };
  ops.pop_input_event = pop(keys);
  ops.pop_gamepad_event = pop(pads);
  ops.pop_touch_frame = pop(touches);
  ops.pop_key_sync = pop(syncs);
  ops.pop_ime_event = pop(edits);
  ops.pop_reconfigure_event = pop(modes);
  ops.pop_privacy_curtain_event = pop(privacy);
  ops.take_pointer_delta_track = [](uint8_t) { return std::pair {1, 1}; };
  int pressed = 0, released = 0, cancelled = 0, moves = 0, chars = 0, control = 0;
  sinks.on_keyboard_key = [&](uint8_t, uint16_t, bool up, uint8_t) { ++(up ? released : pressed); };
  sinks.on_mouse_button = [&](uint8_t, int, bool up) { ++(up ? released : pressed); };
  sinks.on_gamepad = [&](const auto &pad) { ++(pad.button_flags ? pressed : released); };
  sinks.on_cancel_all_pointers = [&] { ++cancelled; };
  sinks.on_touch_frame = [&](const auto &) { ++moves; };
  sinks.on_relative_mouse = [&](uint8_t, int32_t, int32_t) { ++moves; };
  sinks.on_unicode_utf8 = [&](uint8_t, std::string_view) { ++chars; };
  sinks.on_reconfigure = [&](const auto &) { ++control; };
  sinks.on_privacy_curtain = [&](bool) { ++control; };
  bridge::VspSessionBridge dispatch(std::move(ops), std::move(sinks));
  VibeCServerInputEvent down {};
  down.button_flags = down.edge_is_down = down.has_key_edge = 1;
  down.edge_vk_code = 0x57;
  down.dx_or_abs_x = 1;
  VibeCServerGamepadEvent pad {};
  pad.button_flags = 1;
  keys.push_back(down);
  gate.request_drain();
  dispatch.pump_once();
  assert(!gate.blocked() && pressed == 0 && moves == 0);
  keys.push_back(down);
  pads.push_back(pad);
  dispatch.pump_once();
  assert(pressed == 3 && moves == 1 && dispatch.is_key_held(0x57));
  const auto before = cancelled;
  gate.hold();
  keys.assign(6, down);
  pads.push_back(pad);
  touches.emplace_back();
  syncs.emplace_back().meta.all_keys_up = 1;
  auto &edit = edits.emplace_back();
  edit.meta.action = VSP_IME_ACTION_COMMIT_UTF8;
  edit.text_utf8 = "discard";
  modes.emplace_back();
  privacy.push_back(false);
  const auto dropped = dispatch.pump_once(2);
  assert(dropped.touch_frames_drained == 1 && dropped.ime_events_drained == 1);
  assert(dropped.key_syncs_drained == 1 && dropped.gamepad_events_drained == 1);
  assert(control == 2 && released == 3 && cancelled == before + 1);
  assert(!dispatch.is_key_held(0x57) && !dispatch.held_mouse_buttons_mask(0));
  dispatch.flush_track_pointer_delta(0);
  gate.request_drain();
  dispatch.pump_once(2);
  dispatch.pump_once(2);
  assert(gate.blocked() && keys.empty());
  dispatch.pump_once(2);
  assert(!gate.blocked() && pressed == 3 && released == 3 && cancelled == before + 1);
  assert(!chars && moves == 1);
  keys.push_back(down);
  dispatch.pump_once();
  assert(pressed == 5 && moves == 2);
}
