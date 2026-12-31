/**
 * @file src/vsp_session_bridge.h
 * @brief High-cohesion C++23 session bridge decoupling VSP/1 v1.2 QUIC input/gamepad/reconfigure/curtain/touch/IME/mic
 *        queues from Vibepollo host OS sinks (`0xE0/0xE1` scancode normalization, HID mouse bit order,
 *        16-slot virtual gamepads, Quick-Sidebar privacy-curtain toggle, UTF-8 IME, 8-phase touch/pen,
 *        and fail-safe teardown release) (< 185 lines).
 *
 * Drain & Lock-Ordering Contract:
 *  - `VspTransportSourceOps::from_runtime()` binds each queue-pop functor to `VspServerRuntime::pop_*()`,
 *    which acquires and immediately releases `ffi_rw_mutex_` (`std::shared_lock`) per popped item.
 *  - All `VspHostInputSinks` callbacks (`on_keyboard_key`, `on_mouse_button`, `on_gamepad`, `on_touch_frame`,
 *    `on_unicode_utf8`, `on_uplink_mic`, `on_reconfigure`, `on_privacy_curtain`) execute **100% outside `ffi_rw_mutex_`**.
 *  - On session reset (`KeyStateSync::all_keys_up != 0`) or `~VspSessionBridge()`, `release_all_held_inputs()`
 *    synthesizes clean key-up, mouse-button-up, neutral-gamepad, and `LI_TOUCH_EVENT_CANCEL_ALL` edges.
 */
#pragma once

#include <array>
#include <bitset>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

#include "vibe_quic/vibe_quic_runtime.h"
#include "vsp_display_input.h"

namespace vibe::bridge {

  inline constexpr uint8_t kHostKbeFlagNonNormalized = 0x01U;
  inline constexpr uint8_t kHostKbeFlagExtended = 0x02U;
  inline constexpr uint32_t kMaxSurroundingDeleteChars = 256U;
  inline constexpr std::size_t kMaxSupportedTracks = 8U;
  inline constexpr std::size_t kMaxSupportedGamepads = 16U;

  inline constexpr std::array<int, 5> kHidBitToHostMouseButton = {1, 3, 2, 4, 5};

  // Within a single pump pass the OS cannot display a backlog of absolute
  // finger positions. Never merge strokes, contact transitions or tracks.
  inline bool can_coalesce_finger_move(const quic::TouchFramePacket &a,
                                       const quic::TouchFramePacket &b) noexcept {
    if (a.contacts.size() != 1 || b.contacts.size() != 1 || a.info.track_id != b.info.track_id ||
        b.info.client_ts_us < a.info.client_ts_us || b.info.client_ts_us - a.info.client_ts_us > 16'000)
      return false;
    const auto &first = a.contacts.front();
    const auto &last = b.contacts.front();
    return first.phase == VSP_TOUCH_PHASE_MOVE && last.phase == VSP_TOUCH_PHASE_MOVE &&
           first.tool_type == VSP_TOUCH_TOOL_FINGER && last.tool_type == VSP_TOUCH_TOOL_FINGER &&
           first.pointer_id == last.pointer_id;
  }

  struct VspTransportSourceOps {
    std::function<std::optional<VibeCServerInputEvent>()> pop_input_event;
    std::function<std::optional<VibeCServerGamepadEvent>()> pop_gamepad_event;
    std::function<std::optional<VibeCReconfigureEvent>()> pop_reconfigure_event;
    std::function<std::optional<bool>()> pop_privacy_curtain_event;
    std::function<std::optional<vibe::quic::KeyStateSyncPacket>()> pop_key_sync;
    std::function<std::optional<vibe::quic::TouchFramePacket>()> pop_touch_frame;
    std::function<std::pair<int32_t, int32_t>(uint8_t track_id)> take_pointer_delta_track;
    std::function<std::optional<vibe::quic::ImeEventPacket>()> pop_ime_event;
    std::function<std::optional<vibe::quic::UplinkMicPacket>()> pop_uplink_mic;
    std::function<int(
      uint8_t track_id,
      uint32_t frame_id,
      uint8_t frame_flags,
      uint8_t fec_pct,
      const uint8_t *frame_ptr,
      std::size_t frame_len
    )>
      send_video_frame_packetized;
    std::function<int(
      uint8_t track_id,
      uint32_t frame_id,
      uint8_t frame_flags,
      std::optional<uint8_t> explicit_ref_slot,
      uint8_t fec_pct,
      uint8_t min_parity_shards,
      const uint8_t *frame_ptr,
      std::size_t frame_len
    )>
      send_video_frame_packetized_ex;

    static VspTransportSourceOps from_runtime(vibe::quic::VspServerRuntime &rt);
  };

  struct VspHostInputSinks {
    std::function<void(uint8_t track_id, int32_t dx, int32_t dy)> on_relative_mouse;
    std::function<void(uint8_t track_id, int32_t abs_x, int32_t abs_y)> on_absolute_mouse;
    std::function<void(uint8_t track_id, int button_number, bool release)> on_mouse_button;
    std::function<void(uint8_t track_id, int32_t wheel_delta_120)> on_vertical_scroll;
    std::function<void(uint8_t track_id, int32_t hwheel_delta_120)> on_horizontal_scroll;
    std::function<void(uint8_t track_id, uint16_t modcode, bool release, uint8_t flags)> on_keyboard_key;
    std::function<void(const VibeCServerGamepadEvent &gamepad_ev)> on_gamepad;
    std::function<void(uint8_t track_id, std::string_view utf8_text)> on_unicode_utf8;
    std::function<void(uint8_t track_id, std::string_view preedit_utf8, int32_t cursor_offset, bool is_clear)>
      on_ime_preedit;
    std::function<void(const vibe::quic::TouchFramePacket &touch_frame)> on_touch_frame;
    std::function<void()> on_cancel_all_pointers;
    std::function<void(const vibe::quic::UplinkMicPacket &mic_pkt)> on_uplink_mic;
    std::function<void(const VibeCReconfigureEvent &reconf_ev)> on_reconfigure;
    std::function<void(bool enabled)> on_privacy_curtain;
    DisplayInputGate *display_input = nullptr;
  };

  struct VspBridgeDrainStats {
    uint32_t input_events_drained = 0;
    uint32_t gamepad_events_drained = 0;
    uint32_t reconfigure_events_drained = 0;
    uint32_t privacy_curtain_events_drained = 0;
    uint32_t key_edges_dispatched = 0;
    uint32_t mouse_button_edges_dispatched = 0;
    uint32_t key_syncs_drained = 0;
    uint32_t touch_frames_drained = 0;
    uint32_t ime_events_drained = 0;
    uint32_t uplink_mic_packets_drained = 0;
  };

  class VspSessionBridge {
  public:
    VspSessionBridge(VspTransportSourceOps transport_ops, VspHostInputSinks host_sinks);
    explicit VspSessionBridge(vibe::quic::VspServerRuntime &runtime, VspHostInputSinks host_sinks);
    ~VspSessionBridge();

    VspSessionBridge(const VspSessionBridge &) = delete;
    VspSessionBridge &operator=(const VspSessionBridge &) = delete;

    VspBridgeDrainStats pump_once(
      uint32_t max_input_events = 128U,
      uint32_t max_ime_events = 16U,
      uint32_t max_mic_packets = 16U,
      uint32_t max_touch_frames = 32U
    );

    std::pair<int32_t, int32_t> flush_track_pointer_delta(uint8_t track_id);

    int send_packetized_video_frame(
      uint8_t track_id,
      uint32_t frame_id,
      bool is_keyframe,
      bool mark_as_ltr,
      uint8_t fec_pct,
      const uint8_t *frame_bytes,
      std::size_t frame_len,
      bool is_ltr_repair = false,
      std::optional<uint8_t> explicit_ref_slot = std::nullopt
    );

    uint32_t release_all_held_inputs() noexcept;

    [[nodiscard]] bool is_key_held(uint16_t normalized_modcode) const noexcept {
      return normalized_modcode < held_keys_.size() && held_keys_.test(normalized_modcode);
    }

    [[nodiscard]] uint8_t held_key_owning_track(uint16_t normalized_modcode) const noexcept {
      return normalized_modcode < held_key_tracks_.size() ? held_key_tracks_[normalized_modcode] : 0U;
    }

    [[nodiscard]] uint32_t held_mouse_buttons_mask(uint8_t track_id) const noexcept {
      return track_mouse_buttons_[track_id % kMaxSupportedTracks];
    }

  private:
    void dispatch_single_input_event(const VibeCServerInputEvent &ev, VspBridgeDrainStats &stats);
    void dispatch_single_key_sync(const vibe::quic::KeyStateSyncPacket &sync, VspBridgeDrainStats &stats);
    void dispatch_single_ime_event(const vibe::quic::ImeEventPacket &ime);
    void synthesize_backspaces(uint8_t track_id, uint32_t count);

    VspTransportSourceOps transport_;
    VspHostInputSinks sinks_;
    bool discarding_input_ = false;
    std::bitset<512> held_keys_ {};
    std::array<uint8_t, 512> held_key_tracks_ {};
    std::array<uint32_t, kMaxSupportedTracks> track_mouse_buttons_ {};
    std::bitset<kMaxSupportedGamepads> active_gamepads_ {};
  };

}  // namespace vibe::bridge
