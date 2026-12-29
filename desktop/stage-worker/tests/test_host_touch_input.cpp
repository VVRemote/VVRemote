#include "host_touch_input.h"
#include "host_session_display.h"
#include "host_interaction.h"

static int test_interaction() {
  using namespace std::chrono;
  using vibe::host_daemon::HostInteraction;
  HostInteraction interaction;
  const auto start = steady_clock::now();
  interaction.signal(start);
  if (!interaction.recent(start + milliseconds(139)) || interaction.recent(start + milliseconds(140))) return 21;
  interaction.clear();
  vibe::bridge::VspHostInputSinks sinks {};
  interaction.observe(sinks);
  if (sinks.on_touch_frame || sinks.on_mouse_button || interaction.recent()) return 22;
  int wheel = 0, moves = 0, buttons = 0, touches = 0, resets = 0;
  sinks.on_horizontal_scroll = sinks.on_vertical_scroll = [&](uint8_t id, int delta) {
    if (id == 4) wheel += delta;
  };
  sinks.on_absolute_mouse = sinks.on_relative_mouse = [&](uint8_t, int, int) { ++moves; };
  sinks.on_mouse_button = [&](uint8_t, int, bool) { ++buttons; };
  sinks.on_touch_frame = [&](const auto &) { ++touches; };
  sinks.on_cancel_all_pointers = [&] { ++resets; };
  interaction.observe(sinks);
  sinks.on_absolute_mouse(4, 5, 10);
  sinks.on_vertical_scroll(4, 0);
  if (interaction.recent()) return 23;
  sinks.on_vertical_scroll(4, 120);
  if (!interaction.recent() || wheel != 120) return 24;
  interaction.clear();
  sinks.on_horizontal_scroll(4, -240);
  if (!interaction.recent() || wheel != -120) return 25;
  interaction.clear();
  sinks.on_mouse_button(4, 1, false);
  if (interaction.recent()) return 26;
  sinks.on_relative_mouse(4, 3, 10);
  if (!interaction.recent()) return 27;
  sinks.on_cancel_all_pointers();
  sinks.on_relative_mouse(4, 6, 10);
  if (interaction.recent() || resets != 1) return 28;
  sinks.on_mouse_button(4, 1, false);
  sinks.on_mouse_button(4, 1, true);
  sinks.on_absolute_mouse(4, 6, 10);
  if (interaction.recent() || moves != 4 || buttons != 3) return 29;
  vibe::quic::TouchFramePacket packet {};
  packet.contacts.emplace_back();
  for (auto phase : {VSP_TOUCH_PHASE_DOWN, VSP_TOUCH_PHASE_MOVE, VSP_TOUCH_PHASE_UP, VSP_TOUCH_PHASE_CANCEL}) {
    interaction.clear();
    packet.contacts.front().phase = phase;
    sinks.on_touch_frame(packet);
    if (interaction.recent() != (phase == VSP_TOUCH_PHASE_DOWN || phase == VSP_TOUCH_PHASE_MOVE)) return 30;
  }
  if (touches != 4) return 31;
  using vibe::bridge::can_coalesce_finger_move;
  packet.info.client_ts_us = 1'000'000;
  packet.contacts.front() = {9, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_PHASE_DOWN, 0.5f, 0.4f};
  sinks.on_touch_frame(packet);
  auto next = packet;
  next.info.client_ts_us += 8000;
  next.contacts.front().phase = VSP_TOUCH_PHASE_MOVE;
  if (can_coalesce_finger_move(packet, next)) return 32;
  sinks.on_touch_frame(next);
  if (interaction.rapid_pan()) return 33;
  packet = next;
  next.contacts.front().norm_y = .55f;
  next.info.client_ts_us += 8000;
  if (!can_coalesce_finger_move(packet, next)) return 34;
  sinks.on_touch_frame(next);
  if (!interaction.rapid_pan() || interaction.rapid_pan(steady_clock::now()+200ms)) return 35;
  if (can_coalesce_finger_move(next, packet)) return 36;
  next.contacts.front().phase = VSP_TOUCH_PHASE_UP;
  if (can_coalesce_finger_move(packet, next)) return 37;
  next = packet;
  next.contacts.front().pointer_id++;
  if (can_coalesce_finger_move(packet, next)) return 38;
  next = packet;
  next.info.client_ts_us += 30000;
  if (can_coalesce_finger_move(packet, next)) return 39;
  next = packet;
  next.contacts.push_back(packet.contacts.front());
  if (can_coalesce_finger_move(packet, next)) return 40;
  next = packet;
  next.contacts.front().tool_type = 2;
  if (can_coalesce_finger_move(packet, next)) return 41;
  interaction.clear();
  if (interaction.rapid_pan()) return 42;
  // Gentle contact jitter does not disable patches. A medium-speed swipe
  // stays on one path even as it slows past the entry threshold.
  packet.info.client_ts_us = 2'000'000;
  packet.contacts.front() = {5, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_PHASE_DOWN, 0.5f, 0.4f};
  sinks.on_touch_frame(packet);
  packet.contacts.front().phase = VSP_TOUCH_PHASE_MOVE;
  packet.info.client_ts_us += 8'000;
  packet.contacts.front().norm_y += .0004f;
  sinks.on_touch_frame(packet);
  if (interaction.rapid_pan()) return 43;
  packet.info.client_ts_us += 8'000;
  packet.contacts.front().norm_y += .003f;
  sinks.on_touch_frame(packet);
  if (!interaction.rapid_pan()) return 44;
  packet.info.client_ts_us += 8'000;
  packet.contacts.front().norm_y += .0015f;
  sinks.on_touch_frame(packet);
  if (!interaction.rapid_pan() || interaction.rapid_pan(steady_clock::now()+210ms)) return 45;
  interaction.clear();
  return 0;
}

int main() {
  using vibe::host_daemon::HostTouchInput;
  using vibe::host_daemon::DisplayMode;
  using vibe::host_daemon::choose_display_mode;
  static_assert(choose_display_mode(DisplayMode::Exclusive, 1920, 1080, 1920, 1080) == DisplayMode::Exclusive);
  static_assert(choose_display_mode(DisplayMode::Exclusive, 2560, 1600, 2560, 1600) == DisplayMode::Exclusive);
  static_assert(choose_display_mode(DisplayMode::ResizePhysical, 2560, 1600, 2560, 1600) == DisplayMode::Mirror);
  static_assert(choose_display_mode(DisplayMode::Mirror, 3840, 2160, 1280, 720) == DisplayMode::Mirror);
  static_assert(choose_display_mode(DisplayMode::Extend, 3840, 2160, 3200, 2136) == DisplayMode::Extend);
  static_assert(choose_display_mode(DisplayMode::Exclusive, 3840, 2160, 3200, 2136) == DisplayMode::Exclusive);
  static_assert(choose_display_mode(DisplayMode::ResizePhysical, 3840, 2160, 1920, 1080) == DisplayMode::ResizePhysical);
  static_assert(choose_display_mode(DisplayMode::Extend, 1920, 1080, 1920, 1080) == DisplayMode::Extend);
  static_assert(choose_display_mode(DisplayMode::Extend, 1920, 1080, 1920, 1080, true) == DisplayMode::Exclusive);
  static_assert(choose_display_mode(DisplayMode::Mirror, 3840, 2160, 3200, 2136, true) == DisplayMode::Exclusive);
  static_assert(vibe::host_daemon::limit_virtual_display_millihertz(144, 2136, 26100) == 144000U);
  static_assert(vibe::host_daemon::limit_virtual_display_millihertz(240, 4320, 22631) == 231481U);
  {
    const std::array<uint8_t, 16> sample_guid {0x3a, 0x9f, 0x0c, 0xe1, 0x7b, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11};
    const auto s_def = vibe::host_daemon::format_virtual_display_serial(nullptr);
    const auto s_cli = vibe::host_daemon::format_virtual_display_serial(&sample_guid);
    if (std::string_view(s_def.data()) != "VibeStream") return 40;
    if (std::string_view(s_cli.data()) != "VD3A9F0CE17B") return 41;
    const uint32_t freqs[] = {59U, 60U, 120U, 144U, 288U};
    if (vibe::host_daemon::select_best_virtual_mode_frequency(144U, freqs, 5U) != 144U) return 42;
    if (vibe::host_daemon::select_best_virtual_mode_frequency(60U, freqs, 1U) != 59U) return 43;
    if (vibe::host_daemon::select_best_virtual_mode_frequency(120U, nullptr, 0U) != 120U) return 44;
  }
  if (int rc = test_interaction()) return rc;
  HostTouchInput touch;
  HostTouchInput::Contacts last {};
  unsigned count = 0;
  const auto emit = [&](const auto &slots) {
    last = slots;
    ++count;
    return true;
  };
  VibeCTouchContact first {0, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_PHASE_DOWN, 0.1f, 0.4f};
  VibeCTouchContact second {72, VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_PHASE_DOWN, 1.1f, -0.1f};
  touch.update({first}, emit);
  if (count != 1 || last[0].phase != VSP_TOUCH_PHASE_DOWN) return 1;
  touch.update({second}, emit);
  if (last[0].phase != VSP_TOUCH_PHASE_MOVE || last[1].phase != VSP_TOUCH_PHASE_DOWN ||
      last[1].x != 1.f || last[1].y != 0.f) return 2;
  first.norm_x = 0.7f;
  first.phase = VSP_TOUCH_PHASE_MOVE;
  touch.update({first}, emit);
  if (last[0].x != 0.7f || last[1].phase != VSP_TOUCH_PHASE_MOVE) return 3;
  first.norm_x = 0.8f;
  first.phase = VSP_TOUCH_PHASE_UP;
  touch.update({first}, emit);
  if (last[0].x != 0.7f || last[0].phase != VSP_TOUCH_PHASE_UP) return 4;
  touch.cancel_all(emit);
  if (last[0].phase || last[1].phase != VSP_TOUCH_PHASE_CANCEL) return 5;
  touch.update({first}, emit);
  if (count != 5) return 6;
  touch.update({second}, emit);
  first.phase = VSP_TOUCH_PHASE_CANCEL_ALL;
  touch.update({first}, emit);
  if (last[0].phase != VSP_TOUCH_PHASE_CANCEL || count != 7) return 7;
  vibe::host_daemon::StreamViewport mirror {0, 0, 3840, 2160};
  mirror.fit(3200, 2136);
  if (mirror.top != 168 || mirror.content_h != 1800 || mirror.content_w != 3200) return 8;
  if (mirror.pixel_y(0.f) != 0 || mirror.pixel_y(1.f) != 2159 || mirror.pixel_y(.5f) != 1080) return 9;
  mirror.fit(3200, 2136, true);
  if (mirror.needs_bars() || mirror.pixel_y(0.25f) != 540) return 11;
  vibe::host_daemon::StreamViewport extended {3840, 0, 3200, 2136};
  extended.fit(3200, 2136);
  if (extended.needs_bars() || extended.pixel_x(.5f) != 5440 || extended.pixel_y(.5f) != 1068) return 10;
  return 0;
}
