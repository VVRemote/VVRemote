#!/usr/bin/env python3
"""Full C++23 unit test suite (`g++ -std=c++23 -O2 -Wall -Wextra -Werror`) verifying Rounds 1..5:
1. Full 16-bit `0xE0` PS/2 scancode table, non-normalized `0xE1xx` Left-Ctrl guard & `VK_LWIN/RWIN` `0xE05B/5C`.
2. `KEYEVENTF_UNICODE` surrogate pairs, 64-record batch non-splitting, `\0` null-byte stripping, 3-byte cross-packet
   `utf8_carry_decoder_t`, 96B `inline_packet_bytes_t`, and `GlobalSize`-bounded `extract_bounded_clipboard_utf16`.
3. Multi-monitor negative `SM_XVIRTUALSCREEN` touch/pen, lossless signed Cartesian `(tilt_x_deg, tilt_y_deg)` &
   barrel-twist stylus pass-through, valid pure-hover cancel (`POINTER_FLAG_UPDATE` without `POINTER_FLAG_CANCELED`),
   8-state `VSP_TOUCH_PHASE_*` mapping, and `on_cancel_all_pointers` 50ms keepalive teardown.
4. `VspServerRuntime::tick()` lock-free external callback dispatch (`stop()` inside `on_ime_utf8` without deadlock),
   `clear_authorized_ed25519_keys()` hot-reload revocation, and active capture monitor viewport sync (< 480 lines).
"""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def extract_function(source: str, signature: str) -> str:
    start = source.index(signature)
    brace = source.index("{", start)
    depth, end = 1, brace + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


HARNESS_CPP = r'''
#if defined(__MINGW32__)
// Prime the MinGW standard library before selecting the portable Win32 test doubles.
#define _USE_MATH_DEFINES
#include <bits/stdc++.h>
#undef _WIN32
#undef WIN32
#endif
#include <cassert>
#include <iostream>
#include <thread>
#include <tuple>
#include <type_traits>

#include "input_context_types.h"
#include "src/input_packet_buffer.h"
#include "src/input_scroll_policy.h"
#include "src/platform/windows/win32_clipboard_safe.h"
#include "src/platform/windows/win32_input_builder.h"
#include "src/vibe_abr/vibe_target_abr.cpp"
#include "src/easytier/peer_pipe_config_ast.cpp"
#include "src/easytier/pipe_spec_compiler.cpp"
#include "src/easytier/easytier_runtime.cpp"
#include "src/vibe_quic/vibe_quic_runtime.cpp"
#include "src/vibe_quic/vsp_virtual_mic_backend.cpp"
#include "src/vsp_session_bridge.cpp"
#include "src/vsp_host_coordinator.cpp"
#include "src/cbs_sps_policy.h"
#include "src/platform/windows/vsp_dxgi_cursor_bridge.h"

static_assert(VSP_VIDEO_FLAG_KEYFRAME == 0x01U);
static_assert(VSP_VIDEO_FLAG_END_OF_FRAME == 0x02U);
static_assert(VSP_VIDEO_FLAG_PARITY_SHARD == 0x04U);
static_assert(VSP_VIDEO_FLAG_LTR_MARK == 0x08U);
static_assert(VSP_VIDEO_FLAG_LTR_REPAIR == 0x10U);
static_assert(VSP_VIDEO_FLAG_INTRA_REFRESH == 0x20U);
static_assert(VSP_TOUCH_PHASE_DOWN == 1U && VSP_TOUCH_PHASE_MOVE == 2U && VSP_TOUCH_PHASE_UP == 3U &&
              VSP_TOUCH_PHASE_HOVER == 4U && VSP_TOUCH_PHASE_CANCEL == 5U && VSP_TOUCH_PHASE_BUTTON_ONLY == 6U &&
              VSP_TOUCH_PHASE_HOVER_LEAVE == 7U && VSP_TOUCH_PHASE_CANCEL_ALL == 8U);
static_assert(sizeof(VibeCE2eDiagnostic) == 48);
using FnClientSendTouch = decltype(&vibe_client_send_touch_frame);
using FnClientPopVideo = decltype(&vibe_client_pop_video_frame);
using FnClientConfirmLtr = decltype(&vibe_client_confirm_ltr_decoded);
using FnClientHandoverEx = decltype(&vibe_client_notify_path_handover_ex);
static_assert(std::is_same_v<decltype(&vibe_client_pending_network_handover), uint32_t (*)(uint64_t)>);
static_assert(std::is_same_v<FnClientHandoverEx, int (*)(uint64_t, uint64_t, uint32_t, const char *)>);
using FnServerClearKeys = decltype(&vibe_server_clear_authorized_ed25519);
static_assert(sizeof(FnClientSendTouch) > 0 && sizeof(FnClientPopVideo) > 0 &&
              sizeof(FnClientConfirmLtr) > 0 && sizeof(FnClientHandoverEx) > 0 && sizeof(FnServerClearKeys) > 0);

namespace {
  std::vector<std::vector<POINTER_TYPE_INFO>> g_injected_pointer_batches;
  HSYNTHETICPOINTERDEVICE fake_create_ptr(POINTER_INPUT_TYPE, ULONG, POINTER_FEEDBACK_MODE) { return 42; }
  void fake_destroy_ptr(HSYNTHETICPOINTERDEVICE) {}
  BOOL fake_inject_ptr(HSYNTHETICPOINTERDEVICE, const POINTER_TYPE_INFO *info, UINT32 count) {
    for (UINT32 i = 0; i < count; ++i) {
      const auto &pi = (info[i].type == PT_PEN) ? info[i].penInfo.pointerInfo : info[i].touchInfo.pointerInfo;
      // Simulate win32k kernel validation: `POINTER_FLAG_UPDATE | POINTER_FLAG_CANCELED` or `0` is INVALID!
      assert(pi.pointerFlags != POINTER_FLAG_NONE);
      assert((pi.pointerFlags & (POINTER_FLAG_UPDATE | POINTER_FLAG_CANCELED)) !=
             (POINTER_FLAG_UPDATE | POINTER_FLAG_CANCELED));
    }
    g_injected_pointer_batches.emplace_back(info, info + count);
    return 1;
  }
}

namespace platf {
  bool inject_synthetic_pointer_input(input_raw_t *input, HSYNTHETICPOINTERDEVICE dev, const POINTER_TYPE_INFO *info, UINT32 count) {
    return input->fnInjectSyntheticPointerInput(dev, info, count) != 0;
  }
}

__INPUT_POINTER_CPP__

inline constexpr DWORD INPUT_MOUSE = 0;
inline constexpr DWORD MOUSEEVENTF_WHEEL = 0x0800U;
inline constexpr DWORD MOUSEEVENTF_HWHEEL = 0x1000U;
struct INPUT {
  DWORD type = 0;
  struct { LONG dx = 0, dy = 0; DWORD mouseData = 0, dwFlags = 0; } mi;
  struct { uint16_t wVk = 0, wScan = 0; uint32_t dwFlags = 0; } ki;
};
namespace { std::vector<INPUT> g_wheel_inputs; }
namespace platf {
  inline bool use_vhf_keyboard_mouse(input_raw_t *) { return false; }
  inline void send_input(INPUT &i) { g_wheel_inputs.push_back(i); }
  __SCROLL_FUNCS__
}

int main() {
  using namespace platf::win32_input;

  // === 1. Full 16-bit `0xE0` PS/2 Scancode Table, Non-Normalized `0xE1xx` Guard & `VK_LWIN/RWIN` ===
  auto build_norm = [](uint16_t modcode, bool rel = false, uint8_t fl = 0) {
    return build_keyboard_spec_custom(modcode, rel, fl, false, [](uint8_t) -> uint16_t { return 0; });
  };
  assert(build_norm(0x90).wScan == 0x45 && build_norm(0x90).dwFlags == (kFlagScancode | kFlagExtendedKey));
  for (uint16_t pause_code : {uint16_t{0x0013U}, uint16_t{0x0213U}, uint16_t{0x0200U}, uint16_t{0x0313U}, uint16_t{0x0113U}}) {
    const auto p_dn = build_norm(pause_code, false, kKbeFlagExtended);
    const auto p_up = build_norm(pause_code, true, kKbeFlagExtended);
    assert(p_dn.wVk == 0x13U && p_dn.wScan == 0x45U && p_dn.dwFlags == 0U);
    assert(p_up.wVk == 0x13U && p_up.wScan == 0x45U && p_up.dwFlags == kFlagKeyUp);
  }
  assert(build_norm(0x012EU).wScan == 0x53U && build_norm(0x012EU).dwFlags == (kFlagScancode | kFlagExtendedKey));
  assert(build_norm(0x01A1U, false, kKbeFlagExtended).wScan == 0x36U && build_norm(0x01A1U, false, kKbeFlagExtended).dwFlags == kFlagScancode);
  assert(build_norm(0x03).wScan == 0x46 && build_norm(0x03).dwFlags == (kFlagScancode | kFlagExtendedKey));
  assert(build_norm(0x91).wScan == 0x46 && build_norm(0x91).dwFlags == kFlagScancode);
  assert(build_norm(0x2C).wScan == 0x37 && build_norm(0x2C).dwFlags == (kFlagScancode | kFlagExtendedKey));
  assert(build_norm(0x6A).wScan == 0x37 && build_norm(0x6A).dwFlags == kFlagScancode);
  assert(build_norm(0x0D).wScan == 0x1C && build_norm(0x0D).dwFlags == kFlagScancode);
  assert(build_norm(0x010D).wScan == 0x1C && build_norm(0x010D).dwFlags == (kFlagScancode | kFlagExtendedKey));
  assert(build_norm(0x0D, false, kKbeFlagExtended).dwFlags == (kFlagScancode | kFlagExtendedKey));
  assert(build_norm(0xFFA1).wScan == 0x36 && build_norm(0xFFA1).dwFlags == kFlagScancode);

  for (uint16_t vk = 0xA6; vk <= 0xB7; ++vk) {
    assert((kUsVkToPs2Scancode[vk] & 0xFF00U) == 0xE000U);
    assert(build_norm(vk).dwFlags == (kFlagScancode | kFlagExtendedKey));
  }
  for (uint16_t vk : {0x21U, 0x22U, 0x23U, 0x24U, 0x25U, 0x26U, 0x27U, 0x28U, 0x2DU, 0x2EU, 0x5BU, 0x5CU, 0x5DU, 0x5FU, 0x6FU, 0xA3U, 0xA5U}) {
    assert(build_norm(vk).dwFlags == (kFlagScancode | kFlagExtendedKey));
  }

  const auto nonnorm_e11d = build_keyboard_spec_custom(0xFE, false, kKbeFlagNonNormalized, true, [](uint8_t) -> uint16_t { return 0xE11DU; });
  assert(nonnorm_e11d.wVk == 0xFE && nonnorm_e11d.wScan == 0 && (nonnorm_e11d.dwFlags & kFlagScancode) == 0);
  const auto nonnorm_lwin = build_keyboard_spec_custom(0x5B, false, kKbeFlagNonNormalized, true, [](uint8_t) -> uint16_t { return 0; });
  const auto nonnorm_rwin = build_keyboard_spec_custom(0x5C, false, kKbeFlagNonNormalized, true, [](uint8_t) -> uint16_t { return 0; });
  assert(nonnorm_lwin.wScan == 0x5B && nonnorm_lwin.dwFlags == (kFlagScancode | kFlagExtendedKey));
  assert(nonnorm_rwin.wScan == 0x5C && nonnorm_rwin.dwFlags == (kFlagScancode | kFlagExtendedKey));

  // === 2. Surrogate-Pair Batching, `\0` Null-Byte Stripping, Cross-Packet UTF-8 Carry & Safe Clipboard ===
  std::vector<std::vector<INPUT>> uni_batches;
  auto collect_batch = [&](INPUT *ptr, uint32_t cnt) -> bool {
    uni_batches.emplace_back(ptr, ptr + cnt);
    return true;
  };
  assert((!emit_utf8_unicode_batches_generic<INPUT, 64>(nullptr, 5, collect_batch)));
  assert((!emit_utf8_unicode_batches_generic<INPUT, 64>("A", 0, collect_batch)));
  assert((!emit_utf8_unicode_batches_generic<INPUT, 64>("\0\0", 2, collect_batch)) && uni_batches.empty());
  assert((emit_utf8_unicode_batches_generic<INPUT, 64>("A\0B\0", 4, collect_batch)));
  assert(uni_batches.size() == 1 && uni_batches[0].size() == 4);
  assert(uni_batches[0][0].ki.wScan == 'A' && uni_batches[0][2].ki.wScan == 'B');
  uni_batches.clear();

  std::string boundary_utf8(31, 'A');
  boundary_utf8 += "\xF0\x9F\x98\x80";
  for (int i = 0; i < 90; ++i) boundary_utf8 += "\xE4\xB8\xAD\xF0\xA0\x80\x8B";
  assert((emit_utf8_unicode_batches_generic<INPUT, 64>(boundary_utf8.data(), static_cast<int>(boundary_utf8.size()), collect_batch)));
  assert(uni_batches[0].size() == 62 && uni_batches[1][0].ki.wScan == 0xD83D && uni_batches[1][2].ki.wScan == 0xDE00);
  for (const auto &b : uni_batches) {
    assert(!b.empty() && (b.size() % 2) == 0 && b.size() <= 64);
    assert(!is_low_surrogate(b.front().ki.wScan) && !is_high_surrogate(b.back().ki.wScan));
  }

  input::utf8_carry_decoder_t carry_dec;
  std::string reassembled;
  auto append_emit = [&](const char *s, int n) { reassembled.append(s, static_cast<std::size_t>(n)); };
  carry_dec.consume("X\0\xE4\xBD", 4, append_emit);
  assert(reassembled == "X" && carry_dec.pending_carry_bytes() == 2);
  carry_dec.consume("\xA0\xF0", 2, append_emit);
  assert(reassembled == "X\xE4\xBD\xA0" && carry_dec.pending_carry_bytes() == 1);
  carry_dec.consume("\x9F\x9A", 2, append_emit);
  assert(carry_dec.pending_carry_bytes() == 3);
  carry_dec.consume("\x80\0!", 3, append_emit);
  assert(reassembled == std::string("X\xE4\xBD\xA0\xF0\x9F\x9A\x80!") && carry_dec.pending_carry_bytes() == 0);

  reassembled.clear();
  carry_dec.consume("X\xE4\xBD\0", 4, append_emit);
  assert(reassembled == "X" && carry_dec.pending_carry_bytes() == 0);
  carry_dec.consume("\xA0Y", 2, append_emit);
  assert(reassembled == "XY" && carry_dec.pending_carry_bytes() == 0);
  reassembled.clear();
  carry_dec.consume("\xE4\xBD", 2, append_emit);
  assert(carry_dec.pending_carry_bytes() == 2);
  carry_dec.consume("\0\xA0Z", 3, append_emit);
  assert(reassembled == "Z" && carry_dec.pending_carry_bytes() == 0);

  input::inline_packet_bytes_t sbo_pkt {1, 2, 3, 4, 5};
  assert(sbo_pkt.size() == 5 && sbo_pkt.data()[4] == 5);

  const wchar_t raw_clip[5] = {L'H', L'i', static_cast<wchar_t>(0xD83DU), L'X', L'Y'};
  const std::wstring safe_clip = platf::win32_clipboard::extract_bounded_clipboard_utf16(raw_clip, 3 * sizeof(wchar_t));
  assert(safe_clip == L"Hi");

  // === 3. Multi-Monitor Negative Virtual-Screen Touch/Pen + Wheel Slicing + Scroll Reversal ===
  auto global_in = std::make_shared<platf::input_raw_t>();
  global_in->fnCreateSyntheticPointerDevice = fake_create_ptr;
  global_in->fnInjectSyntheticPointerInput = fake_inject_ptr;
  global_in->fnDestroySyntheticPointerDevice = fake_destroy_ptr;
  auto client_ctx = platf::allocate_client_input_context(global_in);
  platf::touch_port_t left_mon_port {0, 200, 3840, 1280};
  platf::touch_update(client_ctx.get(), left_mon_port, {LI_TOUCH_EVENT_DOWN, 0, 1, 100.0f / 3840.0f, 50.0f / 1280.0f, 0.8f, 10.0f, 10.0f});
  assert(g_injected_pointer_batches.back()[0].touchInfo.pointerInfo.ptPixelLocation.x == -1820);
  platf::touch_update(client_ctx.get(), left_mon_port, {LI_TOUCH_EVENT_DOWN, 0, 2, 200.0f / 3840.0f, 80.0f / 1280.0f, 0.8f, 10.0f, 10.0f});
  platf::touch_update(client_ctx.get(), left_mon_port, {LI_TOUCH_EVENT_UP, 0, 1, 100.0f / 3840.0f, 50.0f / 1280.0f, 0.0f, 0.0f, 0.0f});
  auto *raw_client = static_cast<platf::client_input_raw_t *>(client_ctx.get());
  assert(raw_client->activeTouchSlots == 1 && raw_client->touchInfo[0].touchInfo.pointerInfo.pointerId == 2);
  platf::repeat_touch(raw_client->touchRepeatState, raw_client->touchRepeatState->generation);
  assert((g_injected_pointer_batches.back()[0].touchInfo.pointerInfo.pointerFlags & POINTER_FLAG_UPDATE) != 0);

  g_wheel_inputs.clear();
  platf::scroll(global_in, 70000);
  assert(g_wheel_inputs.size() == 3 && static_cast<int32_t>(g_wheel_inputs[0].mi.mouseData) == 32767 && static_cast<int32_t>(g_wheel_inputs[2].mi.mouseData) == 4466);
  std::int32_t rem = 0;
  assert(input::scroll_policy::accumulate(rem, 80) == 0 && input::scroll_policy::accumulate(rem, -120) == -120 && rem == 0);

  // === 4. `VspSessionBridge` HID Mouse Bit Order, Track Ownership, `on_cancel_all_pointers` & `VspHostCoordinator` ===
  vibe::quic::VspServerRuntime rt({});
  assert(rt.start());

  // Do not consume audio before negotiation or hand a stale packet to a new session.
  g_mock_mic_q.push_back({VibeCUplinkMicInfo {}, {1U}});
  assert(!rt.pop_uplink_mic() && g_mock_mic_q.size() == 1U);
  g_mock_mic_session = 17;
  g_mock_mic_switch_on_pop = true;
  assert(!rt.pop_uplink_mic() && g_mock_mic_q.empty() && g_mock_mic_session == 18);
  g_mock_mic_q.push_back({VibeCUplinkMicInfo {10, 1, 1, 500, 12000, 0, 0, 32000, 120}, std::vector<uint8_t>(120, 0x5AU)});
  g_mock_mic_q.push_back({VibeCUplinkMicInfo {11, 0, 0, 0, 0, 0, 0, 48000, 3200}, std::vector<uint8_t>(3200, 0xA5U)});

  VibeCServerInputEvent ev_tr1 {};
  ev_tr1.track_id = 1; ev_tr1.button_flags = 0x02U; ev_tr1.has_key_edge = 1; ev_tr1.edge_is_down = 1; ev_tr1.edge_vk_code = 0x0041U;
  VibeCServerInputEvent ev_tr3 {};
  ev_tr3.track_id = 3; ev_tr3.button_flags = 0x04U; ev_tr3.has_key_edge = 1; ev_tr3.edge_is_down = 1; ev_tr3.edge_vk_code = 0x010DU;
  g_mock_input_q.push_back(ev_tr1);
  g_mock_input_q.push_back(ev_tr3);

  VibeCTouchContact tc {}; tc.pointer_id = 7; tc.phase = VSP_TOUCH_PHASE_DOWN; tc.norm_x = 0.25f; tc.norm_y = 0.75f; tc.pressure = 0.9f;
  g_mock_touch_q.push_back({VibeCTouchFrameInfo {0, 1, 1000, 1, 0}, {tc}});
  g_mock_ime_q.push_back({VibeCImeEvent {VSP_IME_ACTION_COMMIT_UTF8, 0, 0, 1}, "你好😀"});

  std::vector<std::pair<int, bool>> btn_events;
  std::vector<std::tuple<uint8_t, uint16_t, bool>> key_events;
  uint32_t touch_frames_got = 0, cancel_all_pointer_calls = 0;
  std::vector<std::size_t> got_mic_sizes;

  vibe::bridge::VspHostInputSinks sinks {};
  sinks.on_mouse_button = [&](uint8_t, int btn, bool rel) { btn_events.emplace_back(btn, rel); };
  sinks.on_keyboard_key = [&](uint8_t tid, uint16_t modcode, bool rel, uint8_t) {
    if (modcode != 0x08U) key_events.emplace_back(tid, modcode, rel);
  };
  sinks.on_touch_frame = [&](const vibe::quic::TouchFramePacket &tf) {
    assert(tf.contacts.size() == 1 && tf.contacts[0].pointer_id == 7);
    ++touch_frames_got;
  };
  sinks.on_cancel_all_pointers = [&]() { ++cancel_all_pointer_calls; };
  sinks.on_uplink_mic = [&](const vibe::quic::UplinkMicPacket &pkt) {
    assert(pkt.session_id == g_mock_mic_session);
    got_mic_sizes.push_back(pkt.opus_payload.size());
  };

  {
    vibe::bridge::VspSessionBridge bridge(rt, sinks);
    const auto stats = bridge.pump_once();
    assert(stats.input_events_drained == 2 && stats.touch_frames_drained == 1 && stats.ime_events_drained == 1 && stats.uplink_mic_packets_drained == 2);
    assert(btn_events.size() == 2 && btn_events[0] == std::make_pair(3, false) && btn_events[1] == std::make_pair(2, false));
    assert(touch_frames_got == 1 && got_mic_sizes.size() == 2 && got_mic_sizes[1] == 3200 && g_enospc_triggers == 1);
    g_mock_mic_session = 0;

    const std::array<uint8_t, 256> fake_nalu {};
    assert(bridge.send_packetized_video_frame(0, 99, true, true, 12, fake_nalu.data(), fake_nalu.size()) == 8);
    assert(g_last_sent_frame_flags == (VSP_VIDEO_FLAG_END_OF_FRAME | VSP_VIDEO_FLAG_KEYFRAME | VSP_VIDEO_FLAG_LTR_MARK));

    key_events.clear(); btn_events.clear();
    g_mock_key_sync_q.push_back({VibeCKeyStateSync {0, 1, 1, {0, 0, 0}, 0, 0}, {}});
    const auto sync_stats = bridge.pump_once();
    assert(sync_stats.key_syncs_drained == 1 && !bridge.is_key_held(0x0041U) && !bridge.is_key_held(0x010DU));
    assert(key_events.size() == 2 &&
           key_events[0] == std::make_tuple(uint8_t{1}, uint16_t{0x0041U}, true) &&
           key_events[1] == std::make_tuple(uint8_t{3}, uint16_t{0x010DU}, true));
    assert(btn_events.size() == 2 && btn_events[0] == std::make_pair(3, true) && btn_events[1] == std::make_pair(2, true));
    assert(cancel_all_pointer_calls == 1);
  }
  assert(cancel_all_pointer_calls == 2 && "Bridge destructor MUST cancel all active touch/pen repeat timers!");

  auto &coord = vibe::coordinator::VspHostCoordinator::instance();
  vibe::quic::VspServerConfig coord_cfg {};
  coord_cfg.bind_address = "0.0.0.0:47999";
  coord_cfg.authorized_ed25519_keys = {"key_alpha", "key_beta"};
  g_mock_abr_request_idr = true;
  assert(coord.start_or_reload(true, coord_cfg, {}, true) && coord.is_active() && coord.bound_port() == 47999);
  assert(g_authorized_keys_mock.size() == 2);
  // Same-bind-address hot-reload revokes `key_alpha` via `clear_authorized_ed25519_keys()`!
  coord_cfg.authorized_ed25519_keys = {"key_beta"};
  const uint32_t clears_before = g_clear_authorized_calls;
  assert(coord.start_or_reload(true, coord_cfg, {}, true));
  assert(g_clear_authorized_calls == clears_before + 1 && g_authorized_keys_mock.size() == 1 && g_authorized_keys_mock[0] == "key_beta");

  const std::array<uint8_t, 128> coord_au {0, 0, 0, 1, 0x65};
  std::thread vid_sender([&]() {
    for (uint32_t f = 1; f <= 60; ++f) {
      (void) coord.on_encoded_video_access_unit(0, f, (f % 30U) == 0U, false, coord_au.data(), coord_au.size());
    }
  });
  std::this_thread::sleep_for(std::chrono::milliseconds(10));
  vid_sender.join();
  const auto dir = coord.consume_pending_encoder_directive();
  assert(dir.has_value() && dir->recovery_kind == vibe::abr::RecoveryDirectiveKind::ColdStartIdr);
  coord_cfg.bind_address = "0.0.0.0:48000";
  assert(coord.start_or_reload(true, coord_cfg, {}, true) && coord.is_active());
  coord.stop();
  assert(!coord.is_active() && coord.bound_port() == 0);

  // === 5. Round-4 & Round-5 Regressions: Viewport, Cartesian Pen Tilt, Hover Cancel, Unlock-Before-Callback & Active Capture Sync ===
  {
    assert(vibe::coordinator::resolve_touch_viewport_dimensions(3840, 2160, 2560, 1440) == std::make_pair(3840, 2160));
    assert(vibe::coordinator::resolve_touch_viewport_dimensions(0, 0, 2560, 1440) == std::make_pair(2560, 1440));
    assert(vibe::coordinator::resolve_touch_viewport_dimensions(-1, 0, 0, 0) == std::make_pair(1920, 1080));
    assert(vibe::coordinator::normalize_vsp_key_for_platf(0x012EU, 0U) == std::make_pair(uint16_t{0x002EU}, uint8_t{0x02U}));
    assert(vibe::coordinator::normalize_vsp_key_for_platf(0x010DU, 0U) == std::make_pair(uint16_t{0x010DU}, uint8_t{0x02U}));

    // All 8 `VSP_TOUCH_PHASE_*` wire phases map 1:1 to `LI_TOUCH_EVENT_*`:
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_DOWN) == LI_TOUCH_EVENT_DOWN);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_MOVE) == LI_TOUCH_EVENT_MOVE);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_UP) == LI_TOUCH_EVENT_UP);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_HOVER) == LI_TOUCH_EVENT_HOVER);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_CANCEL) == LI_TOUCH_EVENT_CANCEL);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_BUTTON_ONLY) == LI_TOUCH_EVENT_BUTTON_ONLY);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_HOVER_LEAVE) == LI_TOUCH_EVENT_HOVER_LEAVE);
    assert(vibe::coordinator::map_vsp_touch_phase_to_li_code(VSP_TOUCH_PHASE_CANCEL_ALL) == LI_TOUCH_EVENT_CANCEL_ALL);

    // [P0-1] Lossless signed Cartesian `(tilt_x_deg, tilt_y_deg)` + barrel-twist gate + valid pure-hover cancel:
    const platf::touch_port_t pen_vp {0, 0, 1920, 1080};
    platf::pen_input_t cart_pen {};
    cart_pen.eventType = LI_TOUCH_EVENT_HOVER;
    cart_pen.toolType = LI_TOOL_TYPE_PEN;
    cart_pen.x = 0.5f; cart_pen.y = 0.5f; cart_pen.pressureOrDistance = 0.0f;
    cart_pen.rotation = 0;
    cart_pen.has_cartesian_tilt = true;
    cart_pen.tilt_x_deg = -35;
    cart_pen.tilt_y_deg = 42;
    cart_pen.has_barrel_twist = false;
    platf::pen_update(client_ctx.get(), pen_vp, cart_pen);
    const auto &hov_pen = g_injected_pointer_batches.back()[0].penInfo;
    assert(hov_pen.tiltX == -35 && hov_pen.tiltY == 42);
    assert((hov_pen.penMask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y)) == (PEN_MASK_TILT_X | PEN_MASK_TILT_Y));
    assert((hov_pen.penMask & PEN_MASK_ROTATION) == 0 && hov_pen.rotation == 0);
    assert(raw_client->penRepeatState->enabled);

    // Pure-hover `LI_TOUCH_EVENT_CANCEL` MUST emit bare `POINTER_FLAG_UPDATE` (no `POINTER_FLAG_CANCELED`!) and stop repeat timer:
    cart_pen.eventType = LI_TOUCH_EVENT_CANCEL;
    platf::pen_update(client_ctx.get(), pen_vp, cart_pen);
    const auto &hov_cancel = g_injected_pointer_batches.back()[0].penInfo;
    assert(hov_cancel.pointerInfo.pointerFlags == POINTER_FLAG_UPDATE);
    assert(!raw_client->penRepeatState->enabled && raw_client->penInfo.penInfo.pointerInfo.pointerFlags == POINTER_FLAG_NONE);
    // Repeated `LI_TOUCH_EVENT_CANCEL_ALL` on an already-idle pen MUST NOT inject an invalid 0-flag packet:
    const std::size_t batches_before_idle_cancel = g_injected_pointer_batches.size();
    cart_pen.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
    platf::pen_update(client_ctx.get(), pen_vp, cart_pen);
    assert(g_injected_pointer_batches.size() == batches_before_idle_cancel);

    // Explicit barrel twist (`twist_deg = 135`) + contact cancel (`POINTER_FLAG_UP | POINTER_FLAG_CANCELED`):
    cart_pen.eventType = LI_TOUCH_EVENT_DOWN;
    cart_pen.pressureOrDistance = 0.75f;
    cart_pen.rotation = 135;
    cart_pen.has_barrel_twist = true;
    platf::pen_update(client_ctx.get(), pen_vp, cart_pen);
    const auto &down_pen = g_injected_pointer_batches.back()[0].penInfo;
    assert((down_pen.penMask & PEN_MASK_ROTATION) != 0 && down_pen.rotation == 135 && down_pen.tiltX == -35 && down_pen.tiltY == 42);
    cart_pen.eventType = LI_TOUCH_EVENT_CANCEL_ALL;
    platf::pen_update(client_ctx.get(), pen_vp, cart_pen);
    const auto &contact_cancel = g_injected_pointer_batches.back()[0].penInfo;
    assert((contact_cancel.pointerInfo.pointerFlags & (POINTER_FLAG_UP | POINTER_FLAG_CANCELED)) ==
           (POINTER_FLAG_UP | POINTER_FLAG_CANCELED));
    assert(!raw_client->penRepeatState->enabled);

    // Also cancel remaining active touch slot #2 via `LI_TOUCH_EVENT_CANCEL_ALL` and confirm touch repeat stops:
    platf::touch_update(client_ctx.get(), pen_vp, {LI_TOUCH_EVENT_CANCEL_ALL});
    assert(raw_client->activeTouchSlots == 0 && !raw_client->touchRepeatState->enabled);

    // [P0-2] `VspServerRuntime::tick()` MUST unlock `ffi_rw_mutex_` BEFORE invoking `on_ime_utf8` / `on_uplink_mic`
    // (calling `reent_rt->stop()` acquires `std::unique_lock<std::shared_mutex>`, which would deadlock if `slock` were held!):
    auto reent_rt = std::make_shared<vibe::quic::VspServerRuntime>(vibe::quic::VspServerConfig{});
    assert(reent_rt->start());
    g_mock_ime_q.push_back({VibeCImeEvent {VSP_IME_ACTION_COMMIT_UTF8, 0, 0, 0}, "Re-Entrant-Stop"});
    std::string cb_got;
    (void) reent_rt->tick(600000ULL, [&](const std::string &s) {
      cb_got = s;
      assert(reent_rt->clear_authorized_ed25519_keys());
      reent_rt->stop();  // Exclusive `unique_lock` inside callback — zero deadlock!
    });
    assert(cb_got == "Re-Entrant-Stop" && !reent_rt->is_running());

    // [P2-1] Active capture monitor viewport sync (`1920,0 2560x1440` inside `4480x1440` dual-monitor desktop):
    coord.update_active_capture_touch_port(1920, 0, 2560, 1440, 4480, 1440, "\\\\.\\DISPLAY2");
    const auto snap = coord.active_capture_touch_port();
    assert(snap.active && snap.offset_x == 1920 && snap.monitor_width == 2560 && snap.env_width == 4480);
    const auto m0 = vibe::coordinator::map_vsp_abs_mouse_to_viewport(snap, 0, 0);
    const auto m1 = vibe::coordinator::map_vsp_abs_mouse_to_viewport(snap, 65535, 65535);
    assert(m0.offset_x == 1920 && m0.span_width == 4480 && std::lround(m0.rel_x) == 0);
    assert(std::lround(m1.rel_x) == 2559 && std::lround(m1.rel_y) == 1439);
    coord.clear_active_capture_touch_port();
    const auto m_def = vibe::coordinator::map_vsp_abs_mouse_to_viewport(coord.active_capture_touch_port(), 32768, 16384);
    assert(m_def.span_width == 65536 && std::lround(m_def.rel_x) == 32768);

    // [P0-3] Isolated FEC & delayed shared_ptr destructor observability gate preservation + split EasyTier AST:
    vibe::abr::set_session_dynamic_fec_active(false, 0);
    vibe::abr::TargetAbrCoordinator isolated_abr(50000, 4000, 12000);
    assert(vibe::abr::resolve_effective_stream_fec_percentage(20, 10) == 20);
    auto old_rt = std::make_shared<vibe::quic::VspServerRuntime>(vibe::quic::VspServerConfig{});
    assert(old_rt->start());
    old_rt->stop();
    auto new_rt = std::make_shared<vibe::quic::VspServerRuntime>(vibe::quic::VspServerConfig{});
    assert(new_rt->start() && new_rt->set_observability(true, 4U));
    old_rt.reset();
    assert(vibe::telemetry::HostObservabilityGate::instance().is_enabled() &&
           vibe::telemetry::HostObservabilityGate::instance().sample_interval() == 4U);
    new_rt->stop();
    vibe::easytier::EasyTierHostConfig et_cfg {};
    et_cfg.network_name = "vp-mesh";
    et_cfg.hostname = "Vibepollo-PC";
    et_cfg.known_local_ips = {"2001:db8::99", "192.168.50.88"};
    et_cfg.peers = {
      "tcp://127.0.0.1:11010", "udp://[::7f00:1]:11010", "udp://[::c613:fe01]:11010", "udp://[0:0::1]:11010",
      "udp://198.19.254.7:11010", "udp://[fd56:5350:100:1::2]:11010", "http://127.0.0.1/peers",
      "https://vibepollo-pc:11010/peers", "udp://[2001:0db8:0:0:0:0:0:99]:11010",
      "tcp://0177.0.0.1:11010", "tcp://012.0.0.1:11010", "tcp://0x7f.0.0.1:11010", "tcp://0x7f000001:11010",
      "tcp://2130706433:11010", "tcp://127.1:11010", "udp://[::ffff:0177.0.0.1]:11010", "udp://localhost.:11010",
      "wg://wg.example.com:11011", "quic://quic.example.com:11012", "faketcp://ft.example.com:11010",
      "udp://203.0.113.10..:11010", "udp://[::ffff:203.0.113.10.]:11010", "http://192.168.50.88.:11010", "udp://vibepollo-pc.",
      "txt://mesh.example.com:53", "srv://[2001:db8::55]:53", "txt://[mesh.example.com%eth0:1]", "udp://[mesh.example.com%eth0:1]:11010",
      "udp://198.18.0.42:11010", "https://boot.example.com/peers", "txt://mesh.example.com.///",
      "tcp://198.51.100.8:11010", "udp://203.0.113.55.", "tcp://2001:db8::55", "udp://7950x-pc:11010", "srv://[2001:db8::77]/"
    };
    const auto compiled = vibe::easytier::EasyTierPipeSpecCompiler::compile(et_cfg);
    assert(compiled.has_value() && compiled->stripped_loopback_peers == 28 && compiled->spec.bootstrap_peers.size() == 8);
    assert(compiled->spec.bootstrap_peers[2] == "txt://mesh.example.com." &&
           compiled->spec.bootstrap_peers[4] == "udp://203.0.113.55:11010" &&
           compiled->spec.bootstrap_peers[5] == "tcp://[2001:db8::55]:11010" &&
           compiled->spec.bootstrap_peers[6] == "udp://7950x-pc:11010" &&
           compiled->spec.bootstrap_peers[7] == "srv://[2001:db8::77]");
    assert(!vibe::easytier::EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_endpoint("203.0.113.10:11010", 11010, "Vibepollo-PC"));
    assert(vibe::easytier::EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_endpoint("127.0.0.1:11010", 11010, "Vibepollo-PC"));
    assert(vibe::easytier::EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_endpoint("udp://203.0.113.10..:11010", 11010, "Vibepollo-PC"));
    assert(vibe::easytier::EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_endpoint("udp://[::ffff:203.0.113.10.]:11010", 11010, "Vibepollo-PC"));
    assert(vibe::easytier::EasyTierPipeSpecCompiler::is_forbidden_loopback_or_self_endpoint("Vibepollo-PC.", 11010, "Vibepollo-PC"));
    for (uint16_t raw_p : {uint16_t{0x8200U}, uint16_t{0x8213U}, uint16_t{0xE100U}, uint16_t{0xE113U}}) {
      assert(vibe::coordinator::normalize_vsp_key_for_platf(raw_p, 0x02U) == std::make_pair(uint16_t{0x0013U}, uint8_t{0U}));
      assert(canonicalize_win32_key_and_flags(raw_p, 0x02U) == std::make_pair(uint16_t{0x0013U}, uint8_t{0U}));
    }
    assert(canonicalize_win32_key_and_flags(0x810DU, 0U) == std::make_pair(uint16_t{0x010DU}, uint8_t{0x02U}));
    assert(canonicalize_win32_key_and_flags(0xE00DU, 0U) == std::make_pair(uint16_t{0x010DU}, uint8_t{0x02U}));
    assert(canonicalize_win32_key_and_flags(0x800DU, 0U) == std::make_pair(uint16_t{0x000DU}, uint8_t{0U}));
    assert(canonicalize_win32_key_and_flags(0xFF0DU, 0U) == std::make_pair(uint16_t{0x000DU}, uint8_t{0U}));
    assert(canonicalize_win32_key_and_flags(0x812EU, 0U) == std::make_pair(uint16_t{0x002EU}, uint8_t{0x02U}));
  }
  // Verify VspHostCoordinator auto-wired uplink mic sink ("VM" 164B mu-law) & DesktopIdleGate input-wake flag:
  {
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    coord.configure_feature_flags(false, true, true);
    vibe::quic::VspServerConfig scfg {};
    scfg.bind_address = "127.0.0.1:47999";
    struct StandaloneMockVirtualMic final : vibe::audio::IVirtualMicBackend {
      mutable std::mutex mu;
      bool opened = false;
      std::vector<int16_t> written;
      bool open(const vibe::audio::VirtualMicConfig &) noexcept override {
        std::lock_guard<std::mutex> lk(mu);
        opened = true;
        return true;
      }
      void close() noexcept override {
        std::lock_guard<std::mutex> lk(mu);
        opened = false;
      }
      [[nodiscard]] bool is_ready() const noexcept override {
        std::lock_guard<std::mutex> lk(mu);
        return opened;
      }
      [[nodiscard]] vibe::audio::VirtualMicStatus status() const noexcept override {
        std::lock_guard<std::mutex> lk(mu);
        return {opened, "standalone-mock-mic", "Standalone Mock Mic", "standalone-mock-mic", ""};
      }
      bool write_pcm_48khz_mono(std::span<const int16_t> pcm) noexcept override {
        std::lock_guard<std::mutex> lk(mu);
        if (!opened) return false;
        written.insert(written.end(), pcm.begin(), pcm.end());
        return true;
      }
      std::size_t sample_count() const {
        std::lock_guard<std::mutex> lk(mu);
        return written.size();
      }
    };
    auto standalone_mic = std::make_shared<StandaloneMockVirtualMic>();
    coord.set_virtual_mic_backend_override(standalone_mic);
    assert(coord.start_or_reload(true, scfg, {}, false));

    std::vector<uint8_t> vm_pkt(164, 0xFFU);
    vm_pkt[0] = 0x56U; vm_pkt[1] = 0x4DU;
    vm_pkt[2] = 0xE0U; vm_pkt[3] = 0x01U;  // 480 samples (10 ms @ 48 kHz)
    for (std::size_t i = 0; i < 160U; ++i) {
      vm_pkt[4U + i] = vibe::audio::linear16_to_mulaw(static_cast<int16_t>((static_cast<int>(i % 32U) - 16) * 900));
    }
    VibeCUplinkMicInfo m_info {42, 1, 1, 7, 4096, VSP_MIC_FLAG_CODEC_G711_VM, 0, 12000, 164};
    g_mock_mic_session = 19;
    g_mock_mic_q.push_back({m_info, vm_pkt});

    coord.notify_desktop_idle_state(true);
    assert(coord.is_desktop_idle_sleeping());
    coord.step_once(250000ULL);
    assert(!coord.is_desktop_idle_sleeping() && "Pumped uplink event MUST wake desktop idle state!");
    assert(coord.uplink_mic_sink().stats().vm_mulaw_frames_decoded == 1);
    for (int i = 0; i < 50 && standalone_mic->sample_count() < 480U; ++i) {
      std::this_thread::sleep_for(std::chrono::milliseconds(2));
    }
    assert(standalone_mic->sample_count() == 480U);
    assert(coord.uplink_mic_sink().stats().ring_overflow_samples_dropped == 0U);
    std::array<int16_t, 480> out_pcm {};
    assert(coord.uplink_mic_sink().pop_pcm_48khz(out_pcm, 18) == 0U);
    g_mock_mic_session = 0;

    const uint8_t dummy_nal[8] = {0, 0, 0, 1, 0x26, 1, 2, 3};
    assert(coord.on_encoded_video_access_unit(0, 30, true, false, dummy_nal, sizeof(dummy_nal)) > 0);
    // An idle wake does not create a long-term hardware reference.
    assert((g_last_sent_frame_flags & VSP_VIDEO_FLAG_LTR_MARK) == 0U);
    assert((g_last_sent_frame_flags & VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE) != 0U);
    coord.configure_feature_flags(true, true, true);
    coord.stop();
    coord.set_virtual_mic_backend_override(nullptr);
  }
  // === 6. Phase-2 Synchronized C-ABI: Gamepad, 3-Tier Reconfigure, `input rights` Gate & Cursor Shape ===
  {
    static_assert(sizeof(VibeCServerGamepadEvent) == 20);
    static_assert(sizeof(VibeCReconfigureEvent) == 40);
    static_assert(sizeof(VibeCUplinkMicInfo) == 20);
    static_assert(VSP_MIC_FLAG_CODEC_G711_VM == 0x10U);
    static_assert((VSP_PERM_ALL_DEFAULT & 0x40U) == 0U);
    static_assert(VSP_CURSOR_KIND_ARROW == 1U && VSP_CURSOR_KIND_CUSTOM_RGBA == 11U);

    // 6A. `vibe_server_pop_gamepad_event` -> `VspSessionBridge` -> `sinks.on_gamepad` + neutral release on teardown:
    vibe::quic::VspServerRuntime gp_rt({});
    assert(gp_rt.start());
    std::vector<VibeCServerGamepadEvent> got_gamepads;
    vibe::bridge::VspHostInputSinks gp_sinks {};
    gp_sinks.on_gamepad = [&](const VibeCServerGamepadEvent &ev) { got_gamepads.push_back(ev); };
    {
      vibe::bridge::VspSessionBridge gp_bridge(gp_rt, gp_sinks);
      VibeCServerGamepadEvent g0 {};
      g0.controller_id = 2;
      g0.button_flags = 0x1000U;
      g0.lx = -12345;
      g0.ry = 23456;
      g0.lt = 200;
      g0.rt = 80;
      g_mock_gamepad_q.push_back(g0);
      const auto st = gp_bridge.pump_once();
      assert(st.gamepad_events_drained == 1 && got_gamepads.size() == 1);
      assert(got_gamepads[0].controller_id == 2 && got_gamepads[0].lx == -12345 && got_gamepads[0].lt == 200);
    }
    // Destructor of `VspSessionBridge` MUST emit neutral zeroed gamepad state for active slot 2!
    assert(got_gamepads.size() == 2 && got_gamepads[1].controller_id == 2 &&
           got_gamepads[1].button_flags == 0U && got_gamepads[1].lx == 0 && got_gamepads[1].lt == 0);
    gp_rt.stop();

    // 6B. A live paired stream can cross desktop changes with its ordinary grants.
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    vibe::quic::VspServerConfig p2_cfg {};
    p2_cfg.bind_address = "127.0.0.1:48002";
    p2_cfg.authorized_ed25519_keys = {
      "vibe-ed25519 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef guest-tablet",
      "vibe-ed25519 fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210 admin-phone +admin"
    };
    g_mock_abr_request_idr = false;
    g_mock_force_client_disconnected = false;
    g_mock_active_client_ed25519_hex = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    coord.configure_feature_flags(true, true, true);
    assert(coord.start_or_reload(true, p2_cfg, {}, false));
    assert(g_authorized_key_perms_mock.size() == 2);
    assert(g_authorized_key_perms_mock[0] == VSP_PERM_ALL_DEFAULT);
    assert(g_authorized_key_perms_mock[1] == VSP_PERM_ALL_DEFAULT);

    coord.step_once(100000ULL);
    assert(coord.can_capture_system_desktop() && coord.can_inject_winlogon_secure_desktop());
    g_mock_active_client_perms = VSP_PERM_LAUNCH;
    coord.step_once(110000ULL);
    assert(coord.can_capture_system_desktop() && !coord.can_inject_winlogon_secure_desktop());
    g_mock_active_client_perms = VSP_PERM_INPUT | 0x40U;
    coord.step_once(120000ULL);
    assert(!coord.can_capture_system_desktop() && !coord.can_inject_winlogon_secure_desktop());
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    coord.step_once(130000ULL);
    assert(coord.can_capture_system_desktop() && coord.can_inject_winlogon_secure_desktop());

    // 6C. `vibe_server_pop_reconfigure_event` -> `VspHostCoordinator::consume_pending_session_reconfigure()` + Tier-2 IDR:
    (void) coord.consume_pending_encoder_directive();
    VibeCReconfigureEvent r_ev {};
    r_ev.width = 3840;
    r_ev.height = 2160;
    r_ev.fps_x100 = 12000;
    r_ev.target_max_bitrate_kbps = 96000;
    r_ev.min_floor_bitrate_kbps = 10000;
    r_ev.codec = 2;
    r_ev.bit_depth = 10;
    r_ev.chroma_subsampling = 3;
    r_ev.host_dpi_scale_percent = 175;
    r_ev.enable_hdr10 = 1;
    r_ev.refresh_tier = 2;
    g_mock_reconf_q.push_back(r_ev);
    coord.step_once(140000ULL);
    const auto got_reconf = coord.consume_pending_session_reconfigure();
    assert(got_reconf.has_value() && got_reconf->width == 3840 && got_reconf->target_max_bitrate_kbps == 96000);
    const auto reconf_dir = coord.consume_pending_encoder_directive();
    assert(reconf_dir.has_value() && reconf_dir->recovery_kind == vibe::abr::RecoveryDirectiveKind::ColdStartIdr);

    // 6D. `vibe_server_push_cursor_shape` + `platf::dxgi::forward_dxgi_pointer_shape_to_vsp` (BGRA -> RGBA & hidden):
    g_pushed_cursors_mock.clear();
    assert(coord.on_cursor_shape(0x1234ULL, VSP_CURSOR_KIND_IBEAM, true, 0, 0, 0, 0, nullptr, 0));
    assert(g_pushed_cursors_mock.size() == 1 && g_pushed_cursors_mock[0].standard_kind == VSP_CURSOR_KIND_IBEAM);

    // 2x1 DXGI BGRA pixel `[B=0x11, G=0x22, R=0x33, A=0xFF, B=0x44, G=0x55, R=0x66, A=0x80]` -> RGBA `[0x33,0x22,0x11,0xFF, ...]`:
    const std::array<uint8_t, 8> dxgi_bgra {0x11, 0x22, 0x33, 0xFF, 0x44, 0x55, 0x66, 0x80};
    assert(platf::dxgi::forward_dxgi_pointer_shape_to_vsp(
      platf::dxgi::kDxgiPtrTypeColor, 2, 1, 8, 1, 0, dxgi_bgra.data(), dxgi_bgra.size(), true
    ));
    assert(g_pushed_cursors_mock.size() == 2);
    assert(g_pushed_cursors_mock[1].standard_kind == VSP_CURSOR_KIND_CUSTOM_RGBA && g_pushed_cursors_mock[1].visible);
    assert(g_pushed_cursors_mock[1].rgba.size() == 8 &&
           g_pushed_cursors_mock[1].rgba[0] == 0x33 && g_pushed_cursors_mock[1].rgba[1] == 0x22 &&
           g_pushed_cursors_mock[1].rgba[2] == 0x11 && g_pushed_cursors_mock[1].rgba[3] == 0xFF);
    assert(platf::dxgi::forward_dxgi_pointer_shape_to_vsp(
      platf::dxgi::kDxgiPtrTypeColor, 2, 1, 8, 1, 0, dxgi_bgra.data(), dxgi_bgra.size(), false
    ));
    assert(g_pushed_cursors_mock.size() == 3 &&
           g_pushed_cursors_mock[2].standard_kind == VSP_CURSOR_KIND_HIDDEN && !g_pushed_cursors_mock[2].visible);

    // 6D-2. DXGI pointer gate: mouse moves with PointerShapeBufferSize == 0 and unchanged visibility must NOT forward:
    {
      g_pushed_cursors_mock.clear();
      std::optional<bool> last_vsp_visible;
      auto maybe_forward = [&](uint32_t shape_buf_size, bool mouse_updated, bool visible) {
        if (platf::dxgi::should_forward_dxgi_pointer_update(shape_buf_size, mouse_updated, visible, last_vsp_visible)) {
          if (platf::dxgi::forward_dxgi_pointer_shape_to_vsp(
                platf::dxgi::kDxgiPtrTypeColor, 2, 1, 8, 1, 0, dxgi_bgra.data(), dxgi_bgra.size(), visible
              )) {
            last_vsp_visible = visible;
          }
        }
      };
      // Initial shape arrival forwards and records visible=true.
      maybe_forward(8U, true, true);
      assert(g_pushed_cursors_mock.size() == 1);
      // Repeated plain mouse moves with PointerShapeBufferSize == 0 and visible=true must not forward.
      for (int i = 0; i < 64; ++i) {
        maybe_forward(0U, true, true);
      }
      assert(g_pushed_cursors_mock.size() == 1);
      // Visibility transition true -> false must forward hidden cursor.
      maybe_forward(0U, true, false);
      assert(g_pushed_cursors_mock.size() == 2 && !g_pushed_cursors_mock[1].visible);
      // Repeated moves while hidden must not forward.
      for (int i = 0; i < 16; ++i) {
        maybe_forward(0U, true, false);
      }
      assert(g_pushed_cursors_mock.size() == 2);
      // Visibility transition false -> true must forward shape again.
      maybe_forward(0U, true, true);
      assert(g_pushed_cursors_mock.size() == 3 && g_pushed_cursors_mock[2].visible);
      // New shape buffer while already visible must forward.
      maybe_forward(8U, false, true);
      assert(g_pushed_cursors_mock.size() == 4);
    }

    // 6E. Zero-Tax Dynamic FEC propagation & legacy RTP isolation across `VspHostCoordinator::step_once`:
    coord.configure_feature_flags(true, true, true);
    g_mock_active_client_ed25519_hex.clear();
    g_mock_active_client_perms = 0U;
    coord.step_once(150000ULL);
    assert(vibe::abr::resolve_effective_stream_fec_percentage(20, 10) == 20 &&
           "Legacy RTP/ENet FEC must remain untouched when no VSP client is connected!");
    g_mock_active_client_ed25519_hex = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    g_mock_abr_fec_pct = 12U;
    coord.step_once(160000ULL);
    assert(vibe::abr::resolve_effective_stream_fec_percentage(20, 10) == 12 &&
           "Active VSP client on lossy link MUST propagate recommended_fec_pct (12%) instead of 0%!");
    g_mock_abr_fec_pct = 0U;
    coord.step_once(170000ULL);
    assert(vibe::abr::resolve_effective_stream_fec_percentage(20, 10) == 0 &&
           "Active VSP client on clean link MUST resolve 0% Zero-Tax FEC instead of legacy 20%!");
    g_mock_abr_fec_pct = 12U;

    coord.stop();
    assert(vibe::abr::resolve_effective_stream_fec_percentage(20, 10) == 20 &&
           "stop() MUST restore legacy RTP/ENet FEC fallback!");
    assert(!coord.can_inject_winlogon_secure_desktop() && "stop() MUST reset active client permissions to 0!");
  }
  // === 7. Round-4: Zero-Reorder H.264/HEVC SPS Policy, 4-Switch Privacy Curtain + Anti-Avalanche & 300s SudoVDA Lifecycle ===
  {
    // 7A. Deliverable 1: H.264 & HEVC `cbs::policy` zero-reorder SPS VUI validation & rewrite
    struct FakeH264Vui {
      uint8_t video_format = 0, video_signal_type_present_flag = 0, video_full_range_flag = 0;
      uint8_t colour_description_present_flag = 0, colour_primaries = 0, transfer_characteristics = 0, matrix_coefficients = 0;
      uint8_t fixed_frame_rate_flag = 0, low_delay_hrd_flag = 0, bitstream_restriction_flag = 0;
      uint8_t motion_vectors_over_pic_boundaries_flag = 0, max_bytes_per_pic_denom = 0, max_bits_per_mb_denom = 0;
      int log2_max_mv_length_horizontal = 0, log2_max_mv_length_vertical = 0, max_num_reorder_frames = 4, max_dec_frame_buffering = 8;
    };
    struct FakeH264Sps {
      int max_num_ref_frames = 2;
      uint8_t vui_parameters_present_flag = 1;
      FakeH264Vui vui {};
    };
    FakeH264Sps hw_h264 {};
    hw_h264.vui.colour_description_present_flag = 1;
    hw_h264.vui.colour_primaries = 9;  // BT.2020
    hw_h264.vui.transfer_characteristics = 16;  // PQ HDR10
    hw_h264.vui.matrix_coefficients = 9;
    // Bug 1 regression: `vui_parameters_present_flag == 1` WITHOUT `bitstream_restriction_flag` MUST return false!
    assert(!cbs::policy::validate_h264_zero_reorder_sps(&hw_h264));
    cbs::policy::enforce_h264_zero_reorder_vui(hw_h264, 3 /*1 short + 2 LTR*/, false, false, 1, 1, 1);
    assert(cbs::policy::validate_h264_zero_reorder_sps(&hw_h264));
    assert(hw_h264.vui.max_num_reorder_frames == 0 && hw_h264.vui.max_dec_frame_buffering == 3);
    assert(hw_h264.vui.colour_primaries == 9 && hw_h264.vui.transfer_characteristics == 16 &&
           "HDR10 color VUI MUST be preserved when avctx color is unspecified!");

    struct FakeHevcPtl { uint8_t general_profile_compatibility_flag[32] {}; };
    struct FakeHevcVui {
      uint8_t aspect_ratio_info_present_flag = 0, aspect_ratio_idc = 0;
      uint16_t sar_width = 0, sar_height = 0;
      uint8_t video_format = 5, video_signal_type_present_flag = 0, video_full_range_flag = 0;
      uint8_t colour_description_present_flag = 0, colour_primaries = 0, transfer_characteristics = 0, matrix_coefficients = 0;
      uint8_t vui_timing_info_present_flag = 0, vui_poc_proportional_to_timing_flag = 0, vui_hrd_parameters_present_flag = 0;
      uint32_t vui_num_units_in_tick = 0, vui_time_scale = 0, vui_num_ticks_poc_diff_one_minus1 = 0;
      uint8_t bitstream_restriction_flag = 0, motion_vectors_over_pic_boundaries_flag = 0, restricted_ref_pic_lists_flag = 0;
      int max_bytes_per_pic_denom = 0, max_bits_per_min_cu_denom = 0, log2_max_mv_length_horizontal = 0, log2_max_mv_length_vertical = 0;
    };
    struct FakeHevcSps {
      FakeHevcPtl profile_tier_level {};
      uint8_t sps_max_sub_layers_minus1 = 2;
      uint8_t sps_max_num_reorder_pics[7] {2, 2, 4, 0, 0, 0, 0};
      uint8_t sps_max_dec_pic_buffering_minus1[7] {6, 6, 8, 0, 0, 0, 0};
      uint8_t vui_parameters_present_flag = 1;
      FakeHevcVui vui {};
    };
    struct FakeHevcVps {
      FakeHevcPtl profile_tier_level {};
      uint8_t vps_timing_info_present_flag = 1, vps_poc_proportional_to_timing_flag = 1;
      uint32_t vps_num_units_in_tick = 1, vps_time_scale = 120, vps_num_ticks_poc_diff_one_minus1 = 0;
    };
    FakeHevcSps hw_hevc {};
    FakeHevcVps hw_vps {};
    hw_hevc.vui.bitstream_restriction_flag = 1;
    hw_hevc.vui.colour_description_present_flag = 1;
    hw_hevc.vui.colour_primaries = 9;
    hw_hevc.vui.transfer_characteristics = 16;
    assert(!cbs::policy::validate_hevc_zero_reorder_sps(&hw_hevc) && "Non-zero sps_max_num_reorder_pics MUST fail!");
    cbs::policy::enforce_hevc_zero_reorder_sps_and_vui(hw_hevc, hw_vps, 3, false, false, 1, 1, 1);
    assert(cbs::policy::validate_hevc_zero_reorder_sps(&hw_hevc));
    for (int sub = 0; sub <= 2; ++sub) {
      assert(hw_hevc.sps_max_num_reorder_pics[sub] == 0);
      assert(hw_hevc.sps_max_dec_pic_buffering_minus1[sub] <= 3);
    }
    assert(hw_hevc.vui.colour_primaries == 9 && hw_hevc.vui.transfer_characteristics == 16);

    // 7B. Deliverable 2 & 4: Full VspHostCoordinator integration for Privacy Curtain (4 off-switches + Self-Loopback)
    //     and Deterministic SudoVDA Ed25519 VDD Lifecycle (`0 ms` graceful vs `300 s` unexpected-drop grace hold):
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    uint32_t vdd_fresh_acquires = 0, vdd_seamless_rebinds = 0, vdd_releases = 0;
    bool speaker_muted_hook = false;
    vibe::vdd::SudoVdaClientIdentity last_acquired_id {};
    coord.vdd_lifecycle().set_driver_hooks({
      [&](const vibe::vdd::SudoVdaClientIdentity &id, bool rebind) {
        last_acquired_id = id;
        if (rebind) ++vdd_seamless_rebinds;
        else ++vdd_fresh_acquires;
      },
      [&](const vibe::vdd::SudoVdaClientIdentity &, bool) { ++vdd_releases; },
      [&](bool muted) { speaker_muted_hook = muted; },
      [&]() { coord.privacy_curtain().fail_safe_dismiss_all(); },
      {}
    });

    coord.configure_privacy_and_vdd_policy(true /*privacy_curtain_enabled*/, 300U /*grace_sec*/, true /*auto_mute*/);
    vibe::quic::VspServerConfig r4_cfg {};
    r4_cfg.bind_address = "127.0.0.1:48004";
    assert(coord.start_or_reload(true, r4_cfg, {}, false));
    const std::string host_hex = coord.host_ed25519_pubkey_hex();
    assert(host_hex.size() == 64U);

    // Anti-Avalanche Self-Loopback Check: client Ed25519 == server Ed25519 MUST reject session, curtain & VDD!
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    g_mock_active_client_ed25519_hex = host_hex;
    coord.step_once(1'000'000ULL);
    assert(coord.privacy_curtain().is_self_loopback_blocked());
    assert(!coord.privacy_curtain().is_curtain_visible());
    assert(coord.active_client_permissions() == 0U && "Self-loopback client MUST have active permissions zeroed!");
    assert(vdd_fresh_acquires == 0 && !speaker_muted_hook);

    // Valid remote client connects -> Curtain turns ON, SudoVDA deterministic display acquired, Host speakers auto-muted!
    const std::string client_a_hex = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";
    g_mock_active_client_ed25519_hex = client_a_hex;
    coord.step_once(2'000'000ULL);
    assert(!coord.privacy_curtain().is_self_loopback_blocked());
    assert(coord.privacy_curtain().is_curtain_visible());
    assert(vdd_fresh_acquires == 1 && speaker_muted_hook);
    const auto expected_id = vibe::vdd::derive_sudovda_identity_from_ed25519_hex(client_a_hex);
    assert(expected_id.has_value() && last_acquired_id == *expected_id && expected_id->client_uid != 0ULL);

    // Off-Switch 1: Live Client Quick-Sidebar Toggle (`VSP_NOTICE_SET_PRIVACY_CURTAIN` -> `0`, then `1`):
    g_mock_privacy_curtain_q.push_back(0U);
    coord.step_once(2'100'000ULL);
    assert(!coord.privacy_curtain().is_curtain_visible());
    g_mock_privacy_curtain_q.push_back(1U);
    coord.step_once(2'200'000ULL);
    assert(coord.privacy_curtain().is_curtain_visible());

    // Off-Switch 2: Local PC Emergency Hotkey (`Ctrl+Alt+Shift+P`) dismisses immediately and latches off against client re-enable!
    coord.privacy_curtain().trigger_local_emergency_hotkey_dismiss();
    assert(!coord.privacy_curtain().is_curtain_visible() && coord.privacy_curtain().is_local_hotkey_latched_off());
    g_mock_privacy_curtain_q.push_back(1U);
    coord.step_once(2'300'000ULL);
    assert(!coord.privacy_curtain().is_curtain_visible() && "Local PC emergency hotkey latch MUST override client re-enable!");

    // Off-Switch 3: Host Web UI Toggle (`set_privacy_curtain_from_host_ui(true)` re-arms, `false` instant quick-off):
    coord.set_privacy_curtain_from_host_ui(true);
    assert(coord.privacy_curtain().is_curtain_visible() && !coord.privacy_curtain().is_local_hotkey_latched_off());
    coord.set_privacy_curtain_from_host_ui(false);
    assert(!coord.privacy_curtain().is_curtain_visible());
    coord.set_privacy_curtain_from_host_ui(true);
    assert(coord.privacy_curtain().is_curtain_visible());

    // Off-Switch 4 + Unexpected Drop (`graceful = false`):
    // Speaker mute clears in `0 ms`, while BOTH SudoVDA virtual display AND privacy curtain stay held during `300 s` reconnect grace!
    g_mock_active_client_ed25519_hex.clear();
    g_mock_last_disconnect_graceful = false;
    g_mock_active_client_perms = 0U;
    coord.step_once(10'000'000ULL);
    assert(coord.privacy_curtain().is_curtain_visible() && !speaker_muted_hook);
    assert(vdd_releases == 0 &&
           coord.vdd_lifecycle().snapshot().phase == vibe::vdd::VddSessionPhase::UnexpectedDisconnectGraceHold);

    // Same Ed25519 client reconnects at `t = +120 s` (< `300 s` grace) -> seamless rebind without unplug/replug!
    g_mock_active_client_ed25519_hex = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";  // lowercase matches!
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    coord.step_once(130'000'000ULL);
    assert(vdd_fresh_acquires == 1 && vdd_seamless_rebinds == 1 && vdd_releases == 0);
    assert(coord.privacy_curtain().is_curtain_visible() && speaker_muted_hook);

    // Unexpected drop #2 that expires past `+300 s` -> BOTH virtual display AND curtain released at deadline:
    g_mock_active_client_ed25519_hex.clear();
    g_mock_last_disconnect_graceful = false;
    g_mock_active_client_perms = 0U;
    coord.step_once(200'000'000ULL);
    assert(vdd_releases == 0 && coord.privacy_curtain().is_curtain_visible());
    coord.step_once(499'999'999ULL);
    assert(vdd_releases == 0 && coord.privacy_curtain().is_curtain_visible() && "Must retain virtual display & curtain up to 299.999s!");
    coord.step_once(500'000'000ULL);
    assert(vdd_releases == 1 && !coord.privacy_curtain().is_curtain_visible() &&
           coord.vdd_lifecycle().snapshot().phase == vibe::vdd::VddSessionPhase::Idle);

    // Reconnect + Graceful `CLIENT_TEARDOWN` (`graceful = true`) -> `0 ms` instant virtual-display & curtain release!
    g_mock_active_client_ed25519_hex = client_a_hex;
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    coord.step_once(600'000'000ULL);
    assert(vdd_fresh_acquires == 2 && coord.privacy_curtain().is_curtain_visible() && speaker_muted_hook);

    g_mock_active_client_ed25519_hex.clear();
    g_mock_last_disconnect_graceful = true;
    g_mock_active_client_perms = 0U;
    coord.step_once(605'000'000ULL);
    assert(!coord.privacy_curtain().is_curtain_visible() && !speaker_muted_hook);
    assert(vdd_releases == 2 && coord.vdd_lifecycle().snapshot().graceful_instant_releases == 1U);
    assert(coord.vdd_lifecycle().snapshot().phase == vibe::vdd::VddSessionPhase::Idle);

    // Persistent Privacy Screen Lock (`g_mock_privacy_screen_locked = true`): retains virtual display & curtain even across graceful teardown + past 300s until manually unlocked!
    g_mock_active_client_ed25519_hex = client_a_hex;
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    g_mock_privacy_screen_locked = true;
    coord.step_once(700'000'000ULL);
    assert(coord.is_privacy_screen_locked() && coord.privacy_curtain().is_curtain_visible());
    g_mock_active_client_ed25519_hex.clear();
    g_mock_last_disconnect_graceful = true;
    g_mock_active_client_perms = 0U;
    coord.step_once(1'200'000'000ULL);
    assert(vdd_releases == 2 && coord.should_retain_session_display() && coord.privacy_curtain().is_curtain_visible());
    coord.set_privacy_curtain_from_host_ui(false);
    coord.step_once(1'201'000'000ULL);
    assert(!coord.is_privacy_screen_locked() && !coord.privacy_curtain().is_curtain_visible() && vdd_releases == 3);

    coord.vdd_lifecycle().set_driver_hooks({});
    coord.configure_privacy_and_vdd_policy(false, 300U, true);
    coord.stop();
  }
  // === 8. Round-5: Gateway Port-Mapper FFI, rc==0 Ed25519 Retention, Async Disconnect Race & Held-Input Auto-Release ===
  {
    static_assert(vibe::policy::should_exclude_udp_port_from_legacy_upnp(true, true, 47999, 47999U));
    static_assert(!vibe::policy::should_exclude_udp_port_from_legacy_upnp(false, true, 47999, 47999U));
    static_assert(!vibe::policy::should_exclude_udp_port_from_legacy_upnp(true, false, 47999, 47999U));
    static_assert(!vibe::policy::should_exclude_udp_port_from_legacy_upnp(true, true, 47999, 47998U));

    // Round-6 E2E `0x0213` (`VSP_KEY_EDGE_PAUSE_E1 | VK_PAUSE`) + `0x0200` + `0x012E` (`VSP_KEY_EDGE_EXTENDED_E0 | VK_DELETE`)
    // through `VspSessionBridge` -> `normalize_vsp_key_for_platf` -> `build_keyboard_spec_custom`:
    {
      vibe::quic::VspServerRuntime r6_rt({});
      assert(r6_rt.start());
      std::vector<std::tuple<uint16_t, bool, uint8_t, BuiltKeybdSpec>> r6_specs;
      vibe::bridge::VspHostInputSinks r6_sinks {};
      r6_sinks.on_keyboard_key = [&](uint8_t, uint16_t modcode, bool rel, uint8_t fl) {
        const auto [platf_mod, platf_fl] = vibe::coordinator::normalize_vsp_key_for_platf(modcode, fl);
        const auto spec = build_keyboard_spec_custom(platf_mod, rel, platf_fl, false, [](uint8_t) -> uint16_t { return 0; });
        r6_specs.emplace_back(platf_mod, rel, platf_fl, spec);
      };
      vibe::bridge::VspSessionBridge r6_bridge(r6_rt, r6_sinks);
      auto push_key = [](uint16_t edge_vk, uint8_t down) {
        VibeCServerInputEvent ev {};
        ev.has_key_edge = 1U;
        ev.edge_is_down = down;
        ev.edge_vk_code = edge_vk;
        g_mock_input_q.push_back(ev);
      };
      push_key(0x0213U, 1U);  // Android packEdgeVkCode(VK_PAUSE, false) -> 0x0213 down
      push_key(0x0200U, 0U);  // bare KEY_EDGE_PAUSE_E1 -> 0x0013 up (releases same held slot 0x0013!)
      push_key(0x012EU, 1U);  // Extended E0 VK_DELETE down
      push_key(0x012EU, 0U);  // Extended E0 VK_DELETE up
      push_key(0x010DU, 1U);  // Extended E0 Numpad Enter down
      push_key(0x010DU, 0U);  // Extended E0 Numpad Enter up
      const auto r6_drained = r6_bridge.pump_once();
      assert(r6_drained.key_edges_dispatched == 6U && r6_specs.size() == 6U);
      assert(!r6_bridge.is_key_held(0x0013U) && !r6_bridge.is_key_held(0x012EU) && !r6_bridge.is_key_held(0x010DU));
      // 0x0213 down & 0x0200 up -> {0x0013, flags=0, wVk=0x13, wScan=0x45, NO kFlagExtendedKey!}
      assert(std::get<0>(r6_specs[0]) == 0x0013U && std::get<2>(r6_specs[0]) == 0U &&
             std::get<3>(r6_specs[0]).wVk == 0x13U && std::get<3>(r6_specs[0]).wScan == 0x45U &&
             std::get<3>(r6_specs[0]).dwFlags == 0U);
      assert(std::get<0>(r6_specs[1]) == 0x0013U && std::get<1>(r6_specs[1]) &&
             std::get<3>(r6_specs[1]).wVk == 0x13U && std::get<3>(r6_specs[1]).wScan == 0x45U &&
             std::get<3>(r6_specs[1]).dwFlags == kFlagKeyUp);
      // 0x012E down/up -> {0x002E, flags=0x02, wScan=0x53, kFlagScancode | kFlagExtendedKey}
      assert(std::get<0>(r6_specs[2]) == 0x002EU && std::get<2>(r6_specs[2]) == 0x02U &&
             std::get<3>(r6_specs[2]).wScan == 0x53U &&
             std::get<3>(r6_specs[2]).dwFlags == (kFlagScancode | kFlagExtendedKey));
      // 0x010D down/up -> {0x010D, flags=0x02, wScan=0x1C, kFlagScancode | kFlagExtendedKey}
      assert(std::get<0>(r6_specs[4]) == 0x010DU && std::get<2>(r6_specs[4]) == 0x02U &&
             std::get<3>(r6_specs[4]).wScan == 0x1CU &&
             std::get<3>(r6_specs[4]).dwFlags == (kFlagScancode | kFlagExtendedKey));
      r6_rt.stop();
    }

    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    g_mock_gateway_start_calls = 0;
    g_mock_mapped_wan_endpoint = "203.0.113.88:47999";
    coord.configure_gateway_port_mapper(true, 3600U);
    coord.configure_feature_flags(true, true, true);

    std::vector<std::pair<uint16_t, bool>> key_edges;
    std::vector<std::pair<uint8_t, bool>> mouse_btn_edges;
    vibe::bridge::VspHostInputSinks r5_sinks {};
    r5_sinks.on_keyboard_key = [&](uint8_t, uint16_t vk, bool release, uint8_t) { key_edges.emplace_back(vk, release); };
    r5_sinks.on_mouse_button = [&](uint8_t, int btn, bool release) { mouse_btn_edges.emplace_back(static_cast<uint8_t>(btn), release); };

    vibe::quic::VspServerConfig r5_cfg {};
    r5_cfg.bind_address = "127.0.0.1:47999";
    assert(coord.start_or_reload(true, r5_cfg, r5_sinks, false));
    assert(g_mock_gateway_start_calls == 1U && g_mock_gateway_mapped_port == 47999U && g_mock_gateway_lease_secs == 3600U);
    assert(coord.status().gateway_port_mapper_active && coord.status().mapped_wan_endpoint == "203.0.113.88:47999");
    g_mock_mapped_wan_endpoint.clear();  // CGNAT 100.64.0.0/10 rejected -> empty string
    assert(coord.status().mapped_wan_endpoint.empty());

    // Connect a controller and hold down VK_W (0x57) + Left Mouse Button (0x01):
    const std::string admin_hex = "99887766554433221100ffeeddccbbaa99887766554433221100ffeeddccbbaa";
    g_mock_force_client_disconnected = false;
    g_mock_active_client_ed25519_hex = admin_hex;
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    VibeCServerInputEvent hold_ev {};
    hold_ev.button_flags = 0x01U;  // LMB down
    hold_ev.has_key_edge = 1U;
    hold_ev.edge_is_down = 1U;
    hold_ev.edge_vk_code = 0x57U;  // 'W' down
    g_mock_input_q.push_back(hold_ev);
    coord.step_once(700'000'000ULL);
    assert(coord.is_client_connected() && coord.can_inject_winlogon_secure_desktop());
    assert(key_edges.size() == 1 && key_edges[0].first == 0x57U && !key_edges[0].second);
    assert(mouse_btn_edges.size() == 1 && !mouse_btn_edges[0].second);

    // Simulate Rust `mark_graceful_teardown` race: `rc == 0` (`connected == false`, `graceful == true`,
    // `last_client_ed25519_hex == admin_hex` retained!) BEFORE `active_client_permissions` clears on tokio:
    g_mock_force_client_disconnected = true;
    g_mock_last_disconnect_graceful = true;
    // Intentionally leave `g_mock_active_client_perms` stale with `input rights`!
    coord.step_once(705'000'000ULL);
    assert(!coord.is_client_connected());
    assert(coord.active_client_permissions() == 0U && !coord.can_inject_winlogon_secure_desktop() &&
           "Disconnect edge MUST zero stale active_client_perms (including input rights) immediately!");
    assert(vibe::abr::resolve_effective_stream_fec_percentage(20, 10) == 20 &&
           "Disconnect edge MUST immediately restore legacy RTP/ENet FEC!");
    assert(key_edges.size() == 2 && key_edges[1].first == 0x57U && key_edges[1].second &&
           "Disconnect edge MUST auto-release held keyboard keys!");
    assert(mouse_btn_edges.size() == 2 && mouse_btn_edges[1].second &&
           "Disconnect edge MUST auto-release held mouse buttons!");

    // Also verify `VspServerRuntime::query_active_client_ed25519()` retains `last_client_ed25519_hex` on `rc == 0`:
    vibe::quic::VspServerRuntime probe_rt(r5_cfg);
    assert(probe_rt.start());
    const auto ed_st = probe_rt.query_active_client_ed25519();
    assert(ed_st.ffi_supported && !ed_st.connected && ed_st.last_disconnect_was_graceful);
    assert(ed_st.ed25519_pubkey_hex == admin_hex && "rc == 0 MUST retain last_client_ed25519_hex!");
    probe_rt.stop();

    // R7-2: Connect-tick `NOTICE_SET_PRIVACY_CURTAIN(1)` override preservation + `< 1.5 ms` client-key switch release:
    coord.configure_privacy_and_vdd_policy(false, 300U, false);
    g_mock_privacy_curtain_q.push_back(0U); // stale disconnect-queued `0` while disconnected must be drained
    coord.step_once(710'000'000ULL);
    assert(!coord.is_client_connected() && !coord.privacy_curtain().is_curtain_visible());

    g_mock_force_client_disconnected = false;
    g_mock_active_client_ed25519_hex = admin_hex;
    g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
    g_mock_privacy_curtain_q.push_back(1U); // Android sends `setHostPrivacyCurtainCompat(true)` on connect tick!
    key_edges.clear();
    VibeCServerInputEvent hold_ev2 {};
    hold_ev2.has_key_edge = 1U;
    hold_ev2.edge_is_down = 1U;
    hold_ev2.edge_vk_code = 0x57U;
    g_mock_input_q.push_back(hold_ev2);
    coord.step_once(715'000'000ULL);
    assert(coord.is_client_connected());
    assert(coord.privacy_curtain().is_curtain_visible() &&
           "R7-2: Connect-tick client privacy-curtain override MUST NOT be wiped by on_session_started!");
    assert(key_edges.size() == 1U && key_edges[0].first == 0x57U && !key_edges[0].second);

    // Direct `< 1.5 ms` client Ed25519 identity switch without intermediate `rc == 0` tick MUST release held keys:
    const std::string second_client_hex(64U, 'b');
    g_mock_active_client_ed25519_hex = second_client_hex;
    coord.step_once(720'000'000ULL);
    assert(key_edges.size() == 2U && key_edges[1].first == 0x57U && key_edges[1].second &&
           "R7-2: Direct client Ed25519 handoff MUST auto-release previous client's held keys!");

    g_mock_force_client_disconnected = false;
    g_mock_active_client_ed25519_hex.clear();
    g_mock_last_client_ed25519_hex.clear();
    g_mock_active_client_perms = 0U;
    coord.configure_gateway_port_mapper(false);
    coord.configure_feature_flags(true, true, true);
    coord.stop();
  }
  std::cout << "[PASS] Round-4 & Round-5 Full Suite: Gateway Port-Mapper FFI, rc==0 Ed25519 Retention, Disconnect Race & Held-Input Auto-Release Verified!\n";
  return 0;
}
'''


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--compiler", default=os.environ.get("CXX", "g++"))
    args, _ = parser.parse_known_args()

    win_input_src = (ROOT / "src/platform/windows/input.cpp").read_text(encoding="utf-8")
    scroll_funcs = extract_function(win_input_src, "void scroll(") + "\n" + extract_function(win_input_src, "void hscroll(")
    ptr_src = (ROOT / "src/platform/windows/input_pointer.cpp").read_text(encoding="utf-8").replace('#include "input_context_types.h"', "")
    cpp_src = HARNESS_CPP.replace("__SCROLL_FUNCS__", scroll_funcs).replace("__INPUT_POINTER_CPP__", ptr_src)
    stub_hdr = (ROOT / "tools/tests/mock_vsp_win32_input_env.h").read_text(encoding="utf-8")

    with tempfile.TemporaryDirectory(prefix="vp_test_scancode_vsp_") as tmp:
        tmp_dir = Path(tmp)
        (tmp_dir / "input_context_types.h").write_text(stub_hdr, encoding="utf-8")
        harness_path = tmp_dir / "test_all.cpp"
        harness_path.write_text(cpp_src, encoding="utf-8")
        exe_path = tmp_dir / "test_all"

        subprocess.run(
            [
                args.compiler, "-std=c++23", "-O2", "-Wall", "-Wextra", "-Werror",
                "-DVIBE_WITH_VSP_QUIC_FFI=1", "-DVIBE_VSP_COORDINATOR_STANDALONE_TEST=1",
                f"-I{tmp_dir}", f"-I{ROOT}", f"-iquote{ROOT / 'src'}", "-pthread",
                str(harness_path), "-o", str(exe_path),
            ],
            check=True,
        )
        subprocess.run([str(exe_path)], check=True)


if __name__ == "__main__":
    main()
