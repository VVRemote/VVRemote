/**
 * @file src/vibe_quic/vibe_quic_ffi.h
 * @brief Single-Source-of-Truth C-ABI FFI contract between Vibepollo C++23 Server and `vibe-quic-core`
 *        (`easytier-v2.7.2/easytier-contrib/vibe-quic-core/src/{ffi.rs, ffi_types.rs, ffi_phase2_ext.rs}`) (< 515 lines).
 *
 * Wire & FFI Parity Invariants:
 *  - **Single-Port `47999/udp` (`ALPN = "vibe-pair/1"` / `"vibe-stream/1"`)**: Multiplexes mTLS Ed25519
 *    control streams, dual-track `VVF1` (`24 B`) uni-stream + `0x01` (`24 B`, `k <= 64`,
 *    `SAFE_DGRAM_STRIPE_CAP = 1120 B`, `VSP_QUIC_CID_LEN = 8`) RS-FEC datagrams, spatial Opus audio,
 *    `"VM"` G.711 mu-law / Opus uplink mic, `0x08`/`0x09` probes, and `20 B` RFC 5389 STUN probes.
 *  - **Clean-Room Rust Gateway Port-Mapper (`vibe_server_start_gateway_port_mapper` / `query_mapped_wan_endpoint`)**:
 *    Executes `RFC 6887 PCP v2 -> RFC 6886 NAT-PMP -> UPnP-IGD` with `100.64.0.0/10` CGNAT rejection inside Rust,
 *    eliminating duplicate C++ port-mapping state machines.
 *  - **`#[repr(C)]` Byte-Exact Struct Layouts**: Every `VibeC*` struct is verified at compile time via
 *    `static_assert(sizeof(...) == N)` (`44 B`, `48 B`, `20 B`, `24 B`, `20 B`, `40 B`, `16 B`, `20 B`,
 *    `40 B`, `24 B`, `16 B`, `16 B`, `8 B`) against Rust's `#[repr(C)]` types.
 *  - Permission bit 0x40 is reserved. Existing grant values retain their positions.
 */
#pragma once

#include <cstddef>
#include <cstdint>

inline constexpr int VIBE_ERR_EINVAL = -22;
inline constexpr int VIBE_ERR_ENOSPC = -28;
inline constexpr int VSP_CONNECT_ERR_SECURITY_PIN_REJECTED = -403;
inline constexpr int VSP_ERR_CONNECTION_TIMED_OUT = -408;
inline constexpr int VSP_CONNECT_ERR_SELF_LOOPBACK = -409;
inline constexpr int VSP_ERR_HOST_DISCONNECTED = -410;
inline constexpr int VSP_ERR_HOST_UPDATING = -411;
inline constexpr int VSP_ERR_PRIVACY_UNAVAILABLE = -412;
inline constexpr int VSP_ERR_APP_UNAVAILABLE = -413;
inline constexpr int VSP_ERR_DISPLAY_UNAVAILABLE = -414;
inline constexpr int VIBE_CONNECT_ERR_KIND_NONE = 0;
inline constexpr int VIBE_CONNECT_ERR_KIND_SECURITY_REJECTED = 1;
inline constexpr int VIBE_CONNECT_ERR_KIND_SELF_LOOPBACK = 2;
inline constexpr int VIBE_CONNECT_ERR_KIND_DIRECT_ONLY_FAILED = 3;
inline constexpr int VIBE_CONNECT_ERR_KIND_TIMEOUT = 4;
inline constexpr int VIBE_CONNECT_ERR_KIND_REFUSED_OR_UNREACHABLE = 5;
inline constexpr int VIBE_CONNECT_ERR_KIND_PRIVACY_UNAVAILABLE = 6;
inline constexpr int VIBE_CONNECT_ERR_KIND_OTHER = 7;
inline constexpr int32_t VSP_WAIT_LINK_STALLED = 2;
inline constexpr uint8_t VSP_GAMEPAD_RUMBLE = 1;
inline constexpr uint8_t VSP_GAMEPAD_ACCEL = 2;
inline constexpr uint8_t VSP_GAMEPAD_GYRO = 4;
inline constexpr uint8_t VSP_GAMEPAD_REMOVED = 8; // standalone, neutral snapshot only
inline constexpr uint8_t VSP_GAMEPAD_MOTION_ACCEL = 1; // m/s² including gravity
inline constexpr uint8_t VSP_GAMEPAD_MOTION_GYRO = 2;  // rad/s
inline constexpr int VSP_DISPLAY_MODE_STRETCH_BIT = 0x100;
inline constexpr int VSP_DISPLAY_MODE_PRIVACY_SCREEN_BIT = 0x200;

inline constexpr uint32_t VSP_AUDIO_OUTPUT_CONTROLLER = 0U;
inline constexpr uint32_t VSP_AUDIO_OUTPUT_HOST = 1U;
inline constexpr uint32_t VSP_AUDIO_OUTPUT_BOTH = 2U;

// Capability permission bitmask (`vibe-quic-core/src/protocol.rs` `PERM_*` parity).
inline constexpr uint32_t VSP_PERM_PRESENCE = 0x01U;
inline constexpr uint32_t VSP_PERM_LAUNCH = 0x02U;
inline constexpr uint32_t VSP_PERM_INPUT = 0x04U;
inline constexpr uint32_t VSP_PERM_IME = 0x08U;
inline constexpr uint32_t VSP_PERM_CLIPBOARD = 0x10U;
inline constexpr uint32_t VSP_PERM_FILE = 0x20U;
inline constexpr uint32_t VSP_PERM_RESERVED = 0x40U;
inline constexpr uint32_t VSP_PERM_MIC_UPLINK = 0x80U;
inline constexpr uint32_t VSP_PERM_ALL_DEFAULT =
  VSP_PERM_PRESENCE | VSP_PERM_LAUNCH | VSP_PERM_INPUT | VSP_PERM_IME |
  VSP_PERM_CLIPBOARD | VSP_PERM_FILE | VSP_PERM_MIC_UPLINK;

// Aligned dual-track (`VVF1` stream + `0x01` datagram) video flags (`protocol.rs` `VIDEO_FLAG_*` parity).
inline constexpr uint8_t VSP_VIDEO_FLAG_KEYFRAME = 0x01U;
inline constexpr uint8_t VSP_VIDEO_FLAG_END_OF_FRAME = 0x02U;
inline constexpr uint8_t VSP_VIDEO_FLAG_PARITY_SHARD = 0x04U;
inline constexpr uint8_t VSP_VIDEO_FLAG_LTR_MARK = 0x08U;
inline constexpr uint8_t VSP_VIDEO_FLAG_LTR_REPAIR = 0x10U;
inline constexpr uint8_t VSP_VIDEO_FLAG_INTRA_REFRESH = 0x20U;
inline constexpr uint8_t VSP_VIDEO_FLAG_HAS_SIDEBAND_EXT = 0x40U;
inline constexpr uint8_t VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE = 0x80U;

// Uplink microphone flags (`audio_duplex.rs` `MIC_FLAG_*` parity; `0x10` disambiguates `"VM"` 164B G.711 mu-law).
inline constexpr uint8_t VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE = 0x01U;
inline constexpr uint8_t VSP_MIC_FLAG_VAD_SPEECH = 0x02U;
inline constexpr uint8_t VSP_MIC_FLAG_OPUS_INBAND_FEC = 0x04U;
inline constexpr uint8_t VSP_MIC_FLAG_STEREO = 0x08U;
inline constexpr uint8_t VSP_MIC_FLAG_CODEC_G711_VM = 0x10U;

inline constexpr uint8_t VSP_POINTER_MODE_CUMULATIVE_REL = 0x00U;
inline constexpr uint8_t VSP_POINTER_MODE_ABSOLUTE = 0x01U;
inline constexpr uint8_t VSP_POINTER_HAS_WHEEL_RX_RY = 0x02U;

inline constexpr uint16_t VSP_KEY_EDGE_VK_MASK = 0x00FFU;
inline constexpr uint16_t VSP_KEY_EDGE_EXTENDED_E0 = 0x0100U;
inline constexpr uint16_t VSP_KEY_EDGE_PAUSE_E1 = 0x0200U;
inline constexpr uint16_t VSP_LEGACY_MOONLIGHT_KEY_PREFIX = 0x8000U;
inline constexpr uint16_t VSP_KEY_EDGE_CLEAN_HIGH_MASK =
  VSP_LEGACY_MOONLIGHT_KEY_PREFIX | VSP_KEY_EDGE_PAUSE_E1 | VSP_KEY_EDGE_EXTENDED_E0;
inline constexpr uint16_t VSP_KEY_EDGE_PS2_EXTENDED_E0 = 0xE000U;
inline constexpr uint16_t VSP_KEY_EDGE_PS2_PAUSE_E1 = 0xE100U;

inline constexpr uint32_t VSP_IME_ACTION_PREEDIT_COMPOSITION = 1U;
inline constexpr uint32_t VSP_IME_ACTION_COMMIT_UTF8 = 2U;
inline constexpr uint32_t VSP_IME_ACTION_DELETE_SURROUNDING = 3U;
inline constexpr uint32_t VSP_IME_ACTION_CLEAR_COMPOSITION = 4U;

inline constexpr std::size_t VSP_MAX_TOUCH_CONTACTS_PER_FRAME = 32U;
inline constexpr uint32_t VSP_TOUCH_TOOL_FINGER = 1U;
inline constexpr uint32_t VSP_TOUCH_TOOL_PEN_STYLUS = 2U;
inline constexpr uint32_t VSP_TOUCH_TOOL_PEN_ERASER = 3U;

inline constexpr uint32_t VSP_TOUCH_PHASE_DOWN = 1U;
inline constexpr uint32_t VSP_TOUCH_PHASE_MOVE = 2U;
inline constexpr uint32_t VSP_TOUCH_PHASE_UP = 3U;
inline constexpr uint32_t VSP_TOUCH_PHASE_HOVER = 4U;
inline constexpr uint32_t VSP_TOUCH_PHASE_CANCEL = 5U;
inline constexpr uint32_t VSP_TOUCH_PHASE_BUTTON_ONLY = 6U;
inline constexpr uint32_t VSP_TOUCH_PHASE_HOVER_LEAVE = 7U;
inline constexpr uint32_t VSP_TOUCH_PHASE_CANCEL_ALL = 8U;

// Session control notices (`protocol.rs` `NOTICE_*` parity; `7U` = Quick-Sidebar Privacy Curtain toggle).
inline constexpr uint32_t VSP_NOTICE_UPDATE_MAX_BITRATE = 1U;
inline constexpr uint32_t VSP_NOTICE_DESKTOP_IDLE_STATE = 2U;
inline constexpr uint32_t VSP_NOTICE_RELAY_CIRCUIT_TRIPPED = 3U;
inline constexpr uint32_t VSP_NOTICE_PATH_MIGRATED = 4U;
inline constexpr uint32_t VSP_NOTICE_CLIENT_TEARDOWN = 5U;
inline constexpr uint32_t VSP_NOTICE_PRIVILEGE_DESKTOP_BLOCKED = 6U;
inline constexpr uint32_t VSP_NOTICE_SET_PRIVACY_CURTAIN = 7U;
inline constexpr uint32_t VSP_NOTICE_HOST_PRIVACY_STATE = 9U;
inline constexpr uint32_t VSP_NOTICE_HOST_MIC_STOPPED = 10U;
inline constexpr uint32_t VSP_NOTICE_HOST_GAMEPAD_CAPABILITIES = 11U;
inline constexpr uint8_t VSP_DGRAM_GAMEPAD_MOTION = 0x0B;
inline constexpr uint8_t VSP_DGRAM_GAMEPAD_RUMBLE = 0x0C;
inline constexpr uint64_t VSP_HOST_PRIVACY_LOCKED = 1ULL << 48;
inline constexpr uint64_t VSP_HOST_PRIVACY_UNSUPPORTED = 1ULL << 49;
inline constexpr uint64_t VSP_HOST_CURTAIN_REPORTED = 1ULL << 50;
inline constexpr uint64_t VSP_HOST_CURTAIN_VISIBLE = 1ULL << 51;
inline constexpr uint64_t VSP_HOST_CURTAIN_REQUESTED = 1ULL << 52;
inline constexpr uint64_t VSP_HOST_DISPLAY_WAIT = 1ULL << 53;
inline constexpr uint64_t VSP_HOST_DISPLAY_MISMATCH = 1ULL << 54;

// Cursor shape wire taxonomy (`channels.rs` `CURSOR_KIND_*` parity).
inline constexpr uint32_t VSP_CURSOR_KIND_ARROW = 1U;
inline constexpr uint32_t VSP_CURSOR_KIND_IBEAM = 2U;
inline constexpr uint32_t VSP_CURSOR_KIND_HAND = 3U;
inline constexpr uint32_t VSP_CURSOR_KIND_CROSSHAIR = 4U;
inline constexpr uint32_t VSP_CURSOR_KIND_RESIZE_EW = 5U;
inline constexpr uint32_t VSP_CURSOR_KIND_RESIZE_NS = 6U;
inline constexpr uint32_t VSP_CURSOR_KIND_RESIZE_NWSE = 7U;
inline constexpr uint32_t VSP_CURSOR_KIND_RESIZE_NESW = 8U;
inline constexpr uint32_t VSP_CURSOR_KIND_WAIT = 9U;
inline constexpr uint32_t VSP_CURSOR_KIND_HIDDEN = 10U;
inline constexpr uint32_t VSP_CURSOR_KIND_CUSTOM_RGBA = 11U;

extern "C" {

  struct VibeCAbrDecision {
    int32_t state;  // 0 = Normal, 1 = Underusing, 2 = Overusing
    uint32_t target_max_bitrate_kbps;
    uint32_t min_floor_bitrate_kbps;
    uint32_t recommended_encoder_bitrate_kbps;
    uint32_t single_frame_vbv_bytes;
    uint8_t recommended_fec_pct;
    uint8_t recovery_kind;  // 0 = None, 1 = EncodeLtrRepairPFrame, 2 = ColdStartIdrFallback, 3 = IntraRefreshWave
    uint8_t repair_ltr_slot;
    uint8_t next_ltr_mark_slot;
    uint32_t repair_ltr_frame_id;
    uint32_t observed_recv_rate_kbps;
    int32_t trendline_slope_x1000;
    int32_t gamma_x1000;
    uint32_t loss_permille;
  };
  static_assert(sizeof(VibeCAbrDecision) == 44, "VibeCAbrDecision must match Rust #[repr(C)] 44B layout");

  struct VibeCE2eDiagnostic {
    uint32_t frame_id;
    uint32_t host_capture_dur_us;
    uint32_t host_encode_queue_us;
    uint32_t host_encode_dur_us;
    uint32_t host_pacer_hold_us;
    uint32_t calibrated_net_flight_us;
    uint32_t net_jitter_above_min_us;
    uint32_t client_reassembly_us;
    uint32_t client_decode_queue_us;
    uint32_t client_decode_dur_us;
    uint32_t total_glass_to_glass_us;
    uint8_t bottleneck_origin;
    uint8_t reserved_pad[3];
  };
  static_assert(sizeof(VibeCE2eDiagnostic) == 48, "VibeCE2eDiagnostic must match Rust #[repr(C)] 48B layout");

  struct VibeCUplinkMicInfo {
    uint16_t mic_seq;
    uint8_t bypass_host_software_aec;
    uint8_t has_matched_downlink_ref;
    uint32_t matched_downlink_ref_seq;
    uint16_t matched_downlink_rms_q15;
    uint8_t flags;
    uint8_t reserved_pad;
    uint32_t effective_filter_tail_us;
    uint32_t opus_len;
  };
  static_assert(sizeof(VibeCUplinkMicInfo) == 20, "VibeCUplinkMicInfo must match Rust #[repr(C)] 20B layout");

  struct VibeCServerInputEvent {
    uint8_t track_id;
    uint8_t pointer_flags;
    int16_t wheel_v_120;
    int16_t wheel_h_120;
    uint16_t edge_vk_code;
    int32_t dx_or_abs_x;
    int32_t dy_or_abs_y;
    uint32_t button_flags;
    uint8_t has_key_edge;
    uint8_t edge_is_down;
    uint16_t reserved_pad;
  };
  static_assert(sizeof(VibeCServerInputEvent) == 24, "VibeCServerInputEvent must match Rust #[repr(C)] 24B layout");

  struct VibeCServerGamepadEvent {
    uint32_t button_flags;
    int16_t lx;
    int16_t ly;
    int16_t rx;
    int16_t ry;
    uint8_t controller_id;
    uint8_t lt;
    uint8_t rt;
    uint8_t track_id;
    uint32_t reserved; // VSP_GAMEPAD_* capabilities or VSP_GAMEPAD_REMOVED
  };
  static_assert(sizeof(VibeCServerGamepadEvent) == 20, "VibeCServerGamepadEvent must match Rust #[repr(C)] 20B layout");

  struct VibeCGamepadMotion {
    uint64_t timestamp_us; // monotonic sensor clock, independent per slot and kind
    float x, y, z; // right-handed, +X right, +Y up, +Z toward the player
    uint8_t controller_id, kind;
    uint16_t reserved;
  };
  struct VibeCGamepadRumble {
    uint16_t low, high, duration_ms; // 0..65535 per motor, max 500 ms, both zero to stop
    uint8_t controller_id, reserved;
  };
  static_assert(sizeof(VibeCGamepadMotion) == 24);
  static_assert(sizeof(VibeCGamepadRumble) == 8);

  struct VibeCReconfigureEvent {
    uint32_t width;
    uint32_t height;
    uint32_t fps_x100;
    uint32_t target_max_bitrate_kbps;
    uint32_t min_floor_bitrate_kbps;
    uint32_t codec;
    uint32_t bit_depth;
    uint32_t chroma_subsampling;
    uint32_t host_dpi_scale_percent;
    uint8_t track_id;
    uint8_t enable_hdr10;
    uint8_t refresh_tier;
    uint8_t reserved;
  };
  static_assert(sizeof(VibeCReconfigureEvent) == 40, "VibeCReconfigureEvent must match Rust #[repr(C)] 40B layout");

  struct VibeCImeEvent {
    uint32_t action;
    uint32_t track_id;
    int32_t cursor_char_offset;
    uint32_t delete_before_chars;
  };
  static_assert(sizeof(VibeCImeEvent) == 16, "VibeCImeEvent must match Rust #[repr(C)] 16B layout");

  struct VibeCKeyStateSync {
    uint32_t track_id;
    uint32_t sync_seq;
    uint8_t all_keys_up;
    uint8_t reserved_pad[3];
    uint32_t modifiers_mask;
    uint32_t pressed_vk_count;
  };
  static_assert(sizeof(VibeCKeyStateSync) == 20, "VibeCKeyStateSync must match Rust #[repr(C)] 20B layout");

  struct VibeCTouchContact {
    uint32_t pointer_id;
    uint32_t tool_type;
    uint32_t phase;
    float norm_x;
    float norm_y;
    float pressure;
    int32_t tilt_x_deg;
    int32_t tilt_y_deg;
    uint32_t twist_deg;
    uint32_t barrel_buttons;
  };
  static_assert(sizeof(VibeCTouchContact) == 40, "VibeCTouchContact must match Rust #[repr(C)] 40B layout");

  struct VibeCTouchFrameInfo {
    uint32_t track_id;
    uint32_t frame_seq;
    uint64_t client_ts_us;
    uint32_t contact_count;
    uint32_t reserved_pad;
  };
  static_assert(sizeof(VibeCTouchFrameInfo) == 24, "VibeCTouchFrameInfo must match Rust #[repr(C)] 24B layout");

  struct VibeCIdleGateDecision {
    uint8_t phase;  // 0 = ActiveStream, 1 = GraceCountdown, 2 = TailConfirmWait, 3 = DeepSleepZeroFps
    uint8_t should_encode_frame;
    uint8_t wakeup_from_deep_sleep;
    uint8_t force_ltr_repair_pto;
    uint8_t has_pto_ref_ltr_slot;
    uint8_t pto_ref_ltr_slot;
    uint8_t force_intra_fallback;
    uint8_t min_parity_shards;
    uint32_t anchor_still_frame_id;
    uint32_t latest_emitted_frame_id;
  };
  static_assert(sizeof(VibeCIdleGateDecision) == 16, "VibeCIdleGateDecision must match Rust #[repr(C)] 16B layout");

  struct VibeCRoiDirtyRect {
    uint32_t x;
    uint32_t y;
    uint32_t width;
    uint32_t height;
  };
  static_assert(sizeof(VibeCRoiDirtyRect) == 16, "VibeCRoiDirtyRect must match Rust #[repr(C)] 16B layout");

  struct VibeCSpsVuiLowLatencyParams {
    uint8_t bitstream_restriction_flag;
    uint8_t motion_vectors_over_pic_boundaries_flag;
    uint8_t max_bytes_per_pic_denom;
    uint8_t max_bits_per_mb_denom;
    uint8_t log2_max_mv_length_horizontal;
    uint8_t log2_max_mv_length_vertical;
    uint8_t num_reorder_frames;
    uint8_t max_dec_frame_buffering;
  };
  static_assert(sizeof(VibeCSpsVuiLowLatencyParams) == 8, "VibeCSpsVuiLowLatencyParams must match Rust #[repr(C)] 8B layout");

  void vibe_free_string(char *ptr);
  uint64_t vibe_identity_generate(const char *common_name, char **out_ed25519_pubkey_hex);
  uint64_t vibe_identity_generate_or_load(
    const char *common_name, const char *saved_pkcs8_hex, char **out_ed25519_pubkey_hex, char **out_pkcs8_hex
  );
  void vibe_identity_destroy(uint64_t handle);

  uint64_t vibe_server_start(
    const char *bind_addr_str, uint64_t identity_handle, const char *host_name_str, uint16_t *out_bound_port
  );
  // Desktop encoder path without encoder-managed LTR slots.
  uint64_t vibe_server_start_desktop(
    const char *bind_addr_str, uint64_t identity_handle, const char *host_name_str, uint16_t *out_bound_port
  );
  // Managed hosts restore exact grants before the first successful media
  // catalog publication enables listening. A zero callback result rejects
  // enrollment; nonzero is the subset of requested permissions saved to disk.
  uint64_t vibe_server_start_desktop_managed(
    const char *bind_addr_str, uint64_t identity_handle, const char *host_name_str, uint16_t *out_bound_port
  );
  int vibe_server_pump_enrollment(uint64_t server_handle, void *context,
    uint32_t (*save)(void *context, const char *client_key, uint32_t requested, uint64_t attempt));
  int vibe_server_authorize_ed25519(uint64_t server_handle, const char *ed25519_line_or_hex, uint32_t permissions_mask);
  int vibe_server_clear_authorized_ed25519(uint64_t server_handle);
  int vibe_server_set_pin(uint64_t server_handle, const char *pin_str);
  // Local host UI only. Bits 8..63 identify the incoming attempt, 0..7 its phase.
  uint64_t vibe_server_controller_pin_status(uint64_t server_handle);
  uint64_t vibe_server_invitation_status(uint64_t server_handle);
  // Positive: accepted by this attempt. 0: no receiver. -1: unavailable. -2: busy.
  int64_t vibe_server_submit_controller_pin(uint64_t server_handle, const char *pin_str);
  int vibe_server_arm_enrollment_uri(uint64_t server_handle, const char *host_override_str, char **out_uri_str);
  int vibe_server_update_route_cost(uint64_t server_handle, uint8_t route_cost);
  int vibe_server_active_route_cost(uint64_t server_handle);
  /* 1 while control remains active but relayed video and audio are not authorized. */
  int vibe_server_waiting_for_relay_consent(uint64_t server_handle);
  // Same path classes as the Android in-stream menu, -1 for a closed handle.
  int vibe_client_active_route_cost(uint64_t client_handle);
  int vibe_client_mic_uplink_active(uint64_t client_handle);
  int vibe_server_set_desktop_idle(uint64_t server_handle, uint8_t is_idle);
  uint32_t vibe_server_get_relay_dropped_shards(uint64_t server_handle);
  int vibe_server_latest_pointer_delta(uint64_t server_handle, int32_t *out_dx, int32_t *out_dy);
  int vibe_server_take_pointer_delta_track(uint64_t server_handle, uint8_t track_id, int32_t *out_dx, int32_t *out_dy);
  int vibe_server_pop_input_event(uint64_t server_handle, VibeCServerInputEvent *out_ev);
  int vibe_server_pop_gamepad_event(uint64_t server_handle, VibeCServerGamepadEvent *out_ev);
  // All calls are non-blocking. Slots 0..15. Pop returns 1 for an event, 0 if empty.
  // Set/send returns 0 for success, 1 for inactive/rate limited. Negative means error.
  int vibe_server_set_gamepad_capabilities(uint64_t server, uint64_t session, uint8_t id, uint8_t flags);
  int vibe_server_pop_gamepad_motion(uint64_t server, uint64_t session, VibeCGamepadMotion *out);
  int vibe_server_send_gamepad_rumble(uint64_t server, uint64_t session, uint8_t id,
                                     uint16_t low, uint16_t high, uint16_t duration_ms);
  // Apply before the next ordinary state snapshot. Never start sensors before host approval.
  int vibe_client_set_gamepad_capabilities(uint64_t client, uint8_t id, uint8_t flags);
  int vibe_client_gamepad_allowed_capabilities(uint64_t client, uint8_t id);
  int vibe_client_send_gamepad_motion(uint64_t client, uint8_t id, uint8_t kind,
                                     uint64_t timestamp_us, float x, float y, float z);
  int vibe_client_pop_gamepad_rumble(uint64_t client, VibeCGamepadRumble *out);
  int vibe_server_pop_reconfigure_event(uint64_t server_handle, VibeCReconfigureEvent *out_ev);
  int vibe_server_active_client_permissions(uint64_t server_handle, uint32_t *out_perms_mask);
  int vibe_server_pop_privacy_curtain_event(uint64_t server_handle, uint8_t *out_enabled);
  int32_t vibe_server_report_privacy_curtain(uint64_t server_handle, uint64_t session_id,
                                             bool requested, bool visible);
  int32_t vibe_server_report_display_wait(uint64_t server_handle, uint64_t session_id, bool waiting);
  int32_t vibe_server_report_display_mismatch(uint64_t server_handle, uint64_t session_id, bool mismatch);
  int vibe_server_active_client_ed25519_hex(
    uint64_t server_handle, char *out_hex65, uint8_t *out_last_disconnect_was_graceful
  );
  int vibe_server_start_gateway_port_mapper(uint16_t udp_port, uint32_t lease_secs);
  int vibe_server_stop_gateway_port_mapper();
  int vibe_server_set_manual_wan_endpoint(
    const char *host_str, uint16_t external_port, uint16_t fallback_internal_port
  );
  int vibe_server_query_mapped_wan_endpoint(char *out_buf, std::size_t buf_cap);
  int vibe_probe_direct_stun_endpoint(
    const char *target_endpoint,
    int physical_if_index,
    uint32_t timeout_ms,
    char *out_mapped_buf,
    std::size_t mapped_buf_cap
  );
  // Paired devices only. Schedules a socket warm-up without opening a session.
  int vibe_client_prewarm_mesh(const char *endpoint, const char *pinned_key);

  int vibe_probe_stun_endpoint_identity(
    const char *target_endpoint,
    int physical_if_index,
    uint32_t timeout_ms,
    char *out_ed25519_hex65
  );
  // Cursor metadata: track, kind, visible, hotX, hotY, width, height, hashLo, hashHi, x16, y16.
  int32_t vibe_client_set_cursor_mode(uint64_t client, int32_t local);
  int32_t vibe_server_cursor_mode(uint64_t server, uint64_t session);
  int vibe_server_cursor_event(uint64_t server, uint64_t session, const int32_t *metadata,
                               const uint8_t *rgba, size_t length);
  ptrdiff_t vibe_client_take_cursor(uint64_t client, int32_t *metadata, uint8_t *rgba, size_t capacity);
  int32_t vibe_client_wait_cursor(uint64_t client_handle, uint32_t timeout_ms);
  int64_t vibe_client_network_timing(uint64_t client);
  // Release returned strings with vibe_free_string. Full exports are bounded JSONL.
  char *vibe_client_network_debug_json(uint64_t client, uint8_t full);
  char *vibe_server_network_debug_json(uint64_t server, uint8_t full);
  int32_t vibe_server_control_network_debug(uint64_t server, uint64_t session, uint8_t enabled);
  // 0 healthy/suppressed, 1 network, 2 frame gaps, 3 decoder backlog.
  int vibe_client_stream_quality(uint64_t client);
  // Bits 48..54: lock, unsupported, overlay report known, visible, requested, display waiting, size warning.
  uint64_t vibe_client_host_display_mode(uint64_t client);
  // Optional pair of desktop pixel dimensions from this reply. Both are zero if unavailable.
  uint64_t vibe_client_display_scale(uint64_t client, int32_t percent, uint32_t output, uint32_t *desktop_size);
  int vibe_server_push_cursor_shape(
    uint64_t server_handle, uint64_t shape_hash, uint32_t standard_kind, bool visible,
    uint32_t width, uint32_t height, int32_t hotspot_x, int32_t hotspot_y,
    const uint8_t *rgba_ptr, std::size_t rgba_len
  );
  int vibe_server_pop_key_sync(
    uint64_t server_handle, VibeCKeyStateSync *out_meta, uint32_t *out_pressed_vks, std::size_t pressed_vks_cap
  );
  int vibe_server_pop_touch_frame(
    uint64_t server_handle, VibeCTouchFrameInfo *out_info, VibeCTouchContact *out_contacts, std::size_t contacts_cap
  );
  int vibe_parse_easytier_min_route_cost(const char *network_info_json);

  int vibe_server_publish_presence(uint64_t server_handle, uint32_t event_kind);
  int vibe_server_is_wire_observability_enabled(uint64_t server_handle);
  int vibe_server_set_observability(
    uint64_t server_handle, uint8_t enable_wire_timestamps, uint32_t sample_interval_frames
  );
  int vibe_server_send_video_frame_packetized(
    uint64_t server_handle, uint8_t track_id, uint32_t frame_id, uint8_t frame_flags,
    uint8_t fec_pct, const uint8_t *frame_ptr, std::size_t frame_len
  );
  int vibe_server_send_video_frame_packetized_ex(
    uint64_t server_handle, uint8_t track_id, uint32_t frame_id, uint8_t frame_flags,
    uint8_t has_explicit_ref_slot, uint8_t explicit_ref_slot, uint8_t fec_pct, uint8_t min_parity_shards,
    uint32_t capture_dur_us, uint32_t encode_queue_us, uint32_t encode_dur_us, uint32_t pacer_hold_us,
    const uint8_t *frame_ptr, std::size_t frame_len
  );
  int vibe_server_send_video_shard(
    uint64_t server_handle, uint32_t frame_id, uint16_t shard_idx, uint16_t data_shards,
    uint8_t flags, uint8_t mark_as_ltr, const uint8_t *payload_ptr, std::size_t payload_len
  );
  int vibe_server_send_video_shard_timed(
    uint64_t server_handle, uint32_t frame_id, uint16_t shard_idx, uint16_t data_shards,
    uint8_t flags, uint8_t mark_as_ltr, uint32_t capture_dur_us, uint32_t encode_queue_us,
    uint32_t encode_dur_us, uint32_t pacer_hold_us, const uint8_t *payload_ptr, std::size_t payload_len
  );
  int64_t vibe_server_send_audio_spatial(
    uint64_t server_handle, uint16_t channels_mask, uint16_t rms_energy_q15, uint32_t frame_duration_us,
    int16_t azimuth_cdeg, int16_t elevation_cdeg, uint8_t has_spatial_obj,
    const uint8_t *opus_ptr, std::size_t opus_len
  );
  // Only nonzero while the current media owner has a negotiated, live microphone grant.
  int vibe_server_set_mic_probe(uint64_t server_handle, uint8_t (*probe)());
  uint64_t vibe_server_mic_uplink_session(uint64_t server_handle);
  int vibe_server_mic_device_lost(uint64_t server_handle, uint64_t session_id);
  int vibe_server_pop_uplink_mic(
    uint64_t server_handle, VibeCUplinkMicInfo *out_info, uint8_t *out_opus_buf, std::size_t opus_buf_cap
  );
  int vibe_server_pop_ime_event(uint64_t server_handle, VibeCImeEvent *out_meta, char **out_utf8);
  int vibe_server_poll_abr_decision(uint64_t server_handle, VibeCAbrDecision *out_decision);
  void vibe_server_stop(uint64_t server_handle);

  int vibe_client_pair(
    const char *server_addr_str, uint64_t client_identity_handle, const char *device_uuid_str,
    const char *pin_str, char **out_server_ed25519_hex
  );
  int vibe_client_pair_enrollment_uri(
    const char *enrollment_uri_str, uint64_t client_identity_handle, const char *device_uuid_str,
    char **out_server_ed25519_hex
  );
  uint64_t vibe_client_connect_and_launch(
    const char *server_addr_str, uint64_t client_identity_handle, const char *pinned_server_ed25519_hex,
    uint32_t app_id, uint32_t width, uint32_t height, uint32_t fps_x100,
    uint32_t target_max_bitrate_kbps, uint32_t *out_initial_bitrate_kbps
  );
  uint64_t vibe_client_connect_and_launch_with_catalog(
    const char *server_addr_str, uint64_t client_identity_handle, const char *pinned_server_ed25519_hex,
    uint32_t app_id, uint32_t width, uint32_t height, uint32_t fps_x100,
    uint32_t target_max_bitrate_kbps, const char *catalog_json, uint32_t *out_initial_bitrate_kbps
  );
  int32_t vibe_client_reconfigure_session_ex(
    uint64_t client_handle, uint32_t track_id, uint32_t width, uint32_t height, uint32_t fps_x100,
    uint32_t codec, uint8_t enable_hdr10, uint32_t chroma_subsampling, uint32_t host_dpi_scale_percent,
    uint32_t target_max_bitrate_kbps, uint32_t reason, uint32_t *out_refresh_tier
  );
  int vibe_client_set_relay_policy(
    uint64_t client_handle, uint8_t allow_single_session_relay,
    uint32_t relay_max_bitrate_kbps, uint32_t *out_effective_cap_kbps
  );
  int vibe_client_set_privacy_curtain(uint64_t client_handle, bool enabled);
  int vibe_client_set_privacy_screen(uint64_t client_handle, bool enabled, bool restore_curtain);
  void vibe_client_drop_abrupt(uint64_t client_handle);
  int vibe_take_last_connect_security_rejected();
  int vibe_take_last_connect_error_kind();
  int vibe_server_is_privacy_screen_locked(uint64_t server_handle);
  int vibe_server_clear_privacy_screen_lock(uint64_t server_handle);
  int vibe_server_restore_update_privacy(uint64_t server_handle);
  int vibe_client_notify_path_handover(uint64_t client_handle, uint64_t network_generation_hint);
  // Desktop: a nonzero ticket means a confirmed OS route change left a tunnel
  // without ACK progress. Pass (client, 0, ticket, nullptr) to _ex once.
  uint32_t vibe_client_pending_network_handover(uint64_t client_handle);
  int vibe_client_notify_path_handover_ex(
    uint64_t client_handle, uint64_t network_generation_hint, uint32_t handover_epoch, const char *new_server_addr_str
  );
  // Returns 0 on local queue admission. Never waits for the network on an input thread.
  int vibe_client_send_touch_frame(
    uint64_t client_handle, const VibeCTouchFrameInfo *info_ptr,
    const VibeCTouchContact *contacts_ptr, std::size_t contacts_len
  );
  int32_t vibe_client_wait_video(uint64_t client_handle, uint32_t timeout_ms);
  int32_t vibe_client_request_video_repair(uint64_t client_handle);
  std::ptrdiff_t vibe_client_pop_video_frame(
    uint64_t client_handle, uint8_t *out_track_id, uint32_t *out_frame_id,
    uint8_t *out_flags, int8_t *out_ltr_slot, uint8_t *out_buf, std::size_t buf_cap
  );
  int vibe_client_confirm_ltr_decoded(
    uint64_t client_handle, uint8_t track_id, uint8_t ltr_slot, uint32_t frame_id
  );
  int vibe_client_set_observability(
    uint64_t client_handle, uint8_t enable_wire_timestamps, uint32_t sample_interval_frames
  );
  int vibe_client_send_uplink_mic(
    uint64_t client_handle, uint16_t mic_seq, uint8_t client_hw_aec_active,
    uint32_t render_ref_audio_seq, uint32_t acoustic_echo_delay_us,
    const uint8_t *opus_ptr, std::size_t opus_len
  );
  int vibe_client_send_uplink_mic_with_flags(
    uint64_t client_handle, uint16_t mic_seq, uint8_t mic_flags,
    uint32_t render_ref_audio_seq, uint32_t acoustic_echo_delay_us,
    const uint8_t *payload_ptr, std::size_t payload_len
  );
  struct VibeDeliveryMetrics {
    uint32_t present_us, p50_us, p95_us, p99_us, max_submit_gap_us, video_gap_ppm, samples;
    uint32_t input_to_submit_us, input_to_capture_host_us, receive_drops, presentation_drops;
    uint32_t peak_pending, stale_repairs, max_queue_us, unmatched, observed_frames;
  };
  static_assert(sizeof(VibeDeliveryMetrics) == 64);
  int64_t vibe_client_video_stage(uint64_t client, uint8_t track, uint32_t frame, uint8_t phase, uint32_t duration_us);
  int vibe_client_live_delivery(uint64_t client, VibeCE2eDiagnostic *diag, VibeDeliveryMetrics *metrics);
  int vibe_client_analyze_e2e_frame(
    uint64_t client_handle, uint8_t track_id, uint32_t frame_id, uint32_t client_decode_queue_us, uint32_t client_decode_dur_us,
    uint32_t target_frame_budget_us, VibeCE2eDiagnostic *out_diag
  );
  int vibe_client_send_ime_commit(uint64_t client_handle, const char *utf8_text);
  int vibe_client_send_quick_input(
    uint64_t client_handle, uint32_t seq, uint32_t buttons, int16_t lx, int16_t ly
  );
  int vibe_client_send_pointer_and_key(
    uint64_t client_handle, uint8_t track_id, uint32_t seq, int32_t accum_mouse_x, int32_t accum_mouse_y,
    uint32_t button_flags, uint8_t edge_is_down, uint8_t edge_gen, uint16_t edge_vk_code
  );
  int vibe_client_send_pointer_key_and_wheel(
    uint64_t client_handle, uint8_t track_id, uint32_t seq, int32_t x_or_dx, int32_t y_or_dy,
    uint8_t pointer_mode_flags, int16_t wheel_v_120, int16_t wheel_h_120, uint32_t button_flags,
    uint8_t has_edge, uint8_t edge_is_down, uint8_t edge_gen, uint16_t edge_vk_code
  );
  // Returns 0 when the all-up request is queued, independent of outstanding control RPCs.
  int vibe_client_send_key_all_up_sync(uint64_t client_handle, uint32_t track_id, uint32_t sync_seq);
  void vibe_client_close(uint64_t client_handle);

  uint64_t vibe_gcc_create(
    uint32_t target_max_bitrate_kbps, uint32_t min_floor_bitrate_kbps, uint32_t fps_x100, uint8_t baseline_fec_pct
  );
  int32_t vibe_gcc_mark_server_ltr(uint64_t gcc_handle, uint32_t frame_id);
  int vibe_gcc_step_burst(
    uint64_t gcc_handle, uint32_t feedback_seq, uint64_t send_start_us, uint64_t recv_start_us,
    uint64_t burst_send_step_us, uint64_t burst_recv_step_us, uint16_t burst_count, uint16_t bytes_per_burst,
    uint16_t lost_packets, uint8_t decoder_pending_frames, uint8_t acked_ltr_slot, uint32_t acked_ltr_frame_id,
    VibeCAbrDecision *out_decision
  );
  void vibe_gcc_destroy(uint64_t gcc_handle);

  uint64_t vibe_idle_gate_create(uint64_t grace_duration_us);
  void vibe_idle_gate_destroy(uint64_t handle);
  int vibe_idle_gate_notify_emitted(uint64_t handle, uint32_t frame_id, uint8_t is_dirty);
  int vibe_idle_gate_step(
    uint64_t handle, uint64_t now_us, uint32_t dirty_rect_count, uint64_t srtt_us,
    uint8_t client_has_decoded, uint32_t client_last_decoded_frame_id, uint8_t loss_repair_requested,
    uint8_t has_acked_ltr_slot, uint8_t acked_ltr_slot, VibeCIdleGateDecision *out_decision
  );
  int vibe_idle_gate_step_with_capture_health(
    uint64_t handle, uint64_t now_us, uint32_t dirty_rect_count, uint64_t srtt_us,
    uint8_t client_has_decoded, uint32_t client_last_decoded_frame_id, uint8_t loss_repair_requested,
    uint8_t has_acked_ltr_slot, uint8_t acked_ltr_slot, uint8_t capture_health,
    uint8_t *out_privilege_blocked_kind, VibeCIdleGateDecision *out_decision
  );
  std::ptrdiff_t vibe_build_roi_qp_map(
    uint32_t frame_width, uint32_t frame_height, uint32_t block_size, uint8_t has_cursor,
    int32_t cursor_x, int32_t cursor_y, uint32_t cursor_radius_px,
    const VibeCRoiDirtyRect *dirty_rects_ptr, std::size_t dirty_rects_len,
    int8_t *out_qp_map_ptr, std::size_t out_qp_map_cap
  );
  int vibe_compute_sps_vui_low_latency(uint32_t active_ltr_slots, VibeCSpsVuiLowLatencyParams *out_params);

  // Desktop & Native Stage Live Integration Extensions (`ffi_desktop_ext.rs`):
  uint64_t vibe_lan_beacon_start(
    const char *host_name, const char *ed25519_hex, uint16_t quic_port,
    const char *os_family, const char *gpu_encoder, const char *max_res,
    uint32_t max_fps, uint8_t hdr10
  );
  int vibe_lan_beacon_update(
    uint64_t beacon_handle, const char *host_name, uint16_t quic_port,
    const char *gpu_encoder, const char *max_res, uint32_t max_fps, uint8_t hdr10
  );
  void vibe_lan_beacon_stop(uint64_t beacon_handle);

  int vibe_server_revoke_ed25519(uint64_t server_handle, const char *ed25519_line_or_hex);
  int vibe_server_set_avc_sdr_only(uint64_t server_handle);
  int vibe_server_set_virtual_display_capable(uint64_t server_handle, uint8_t capable);
  int vibe_server_set_desktop_mode(uint64_t server_handle, uint32_t width, uint32_t height, uint32_t fps_x100);
  uint64_t vibe_server_active_media_session_id(uint64_t server_handle);
  // Single idle host worker. -1 invalid, 0 timeout (max 250 ms), 1 wake.
  // A wake does not confer permissions or indicate a connected client.
  int vibe_server_wait_host_pump(uint64_t server_handle, uint32_t timeout_ms);
  void vibe_server_wake_host_pump(uint64_t server_handle);
  // LAN-only VDP1 rectangles. Geometry = w,h and normalized left,top,right,bottom.
  // Plan bits 0..7 negotiated features, 8..15 codec, 16..31 / 32..47 logical width / height,
  // 48..55 supported experiments, bit 56 set when the host probe is known.
  // Bit 57 marks negotiated 8-bit SDR H.264 4:4:4 for this desktop session.
  int vibe_server_set_performance_options(uint64_t handle, uint32_t options);
  // Publish one complete native desktop media probe before authorizing peers.
  // options bits 0..7 = performance features, 16..18 = hardware AVC/HEVC/AV1.
  // software_codecs bits 0..2 use the same order. Additional H.264 4:4:4
  // support uses options bit 24 (hardware) / software_codecs bit 8 (software).
  // A 4:2:0 AVC fallback is required. Frame duration is measured at the opened
  // 48 kHz stereo encoder. Zero disables the respective audio direction.
  int vibe_server_set_desktop_media_capabilities(uint64_t handle, uint32_t options,
      uint32_t software_codecs, uint32_t downlink_frame_us, uint8_t uplink_mic);
  uint64_t vibe_server_performance_plan(uint64_t handle, uint64_t session);
  uint64_t vibe_client_performance_plan(uint64_t handle);
  // Low eight bits are the controller selection. 0x100 restarts video in place.
  int64_t vibe_client_apply_experiments(uint64_t handle, uint32_t requests);
  // Call from the host media owner between frames. A nonzero return commits the prepared plan.
  uint64_t vibe_server_pump_experiments(uint64_t server, uint64_t session, void *ctx,
                                        int32_t (*prepare)(void *ctx, uint64_t plan));
  int vibe_server_enable_desktop_patches(uint64_t server_handle, uint8_t enable);
  std::size_t vibe_server_desktop_patch_limit(uint64_t server_handle, uint64_t session_id);
  std::size_t vibe_server_try_desktop_patch(
    uint64_t server_handle, uint64_t session_id, uint32_t base_frame_id, const uint16_t *geometry,
    const uint8_t *bgra, std::size_t len, uint32_t remaining_us
  );
  std::size_t vibe_client_pop_desktop_patch(uint64_t client, uint32_t base_frame_id, uint8_t *out,
                                          std::size_t cap, uint32_t *serial = nullptr);
  int vibe_client_patch_presented(uint64_t client, uint32_t base_frame_id, uint32_t serial);
  int vibe_server_prediction_backed_up(uint64_t server, uint64_t session);
  int vibe_server_peer_received_anchor(uint64_t server, uint64_t session_id, uint32_t frame_id);
  int vibe_server_patch_presented(uint64_t server, uint64_t session_id, uint32_t base_frame_id);
  // Low byte: 0 = mirror, 1 = extended virtual, 2 = exclusive virtual, 3 = physical resize.
  // Bit 8 is the opt-in stretch flag.
  int vibe_server_display_mode(uint64_t server_handle, uint64_t session_id);
  int vibe_server_audio_output_mode(uint64_t server_handle, uint64_t session_id);
  int vibe_server_retained_audio_output_mode(uint64_t server_handle);
  int vibe_client_set_audio_output_mode(uint64_t client_handle, uint32_t mode);
  int32_t vibe_client_wait_audio(uint64_t client_handle, uint32_t timeout_ms);
  struct VibeDisplayScaleInfo {
    uint32_t current, original, maximum, virtual_display, output, width, height;
  };
  static_assert(sizeof(VibeDisplayScaleInfo) == 28);
  // The callback runs synchronously on the display owner. No pointers are retained.
  using VibeDisplayScaleFn = int32_t (*)(void *, int32_t, uint32_t, VibeDisplayScaleInfo *);
  int32_t vibe_server_pump_display_scale(uint64_t server_handle, uint64_t session_id,
                                         void *context, VibeDisplayScaleFn apply);
  // Terminal display failure for this launch only. A superseded session returns 0.
  int vibe_server_fail_display(uint64_t server_handle, uint64_t session_id);
  int vibe_server_kick_active_client(uint64_t server_handle);
  // Command and working directory stay on the host. A zero app ID means
  // resize only, zero dimensions mean no physical mode change. Return 1 on
  // success, -1 if the requested display mode failed or 0 on launch failure.
  using VibeHostActionFn = int32_t (*)(void *, uint32_t app_id, const char *app_uuid,
                                       uint32_t width, uint32_t height, uint32_t fps_x100);
  int32_t vibe_server_enable_host_actions(uint64_t server_handle);
  int32_t vibe_server_pump_host_action(uint64_t server_handle, void *context, VibeHostActionFn apply);
  int vibe_server_notify_host_updating(uint64_t server_handle);
  int vibe_server_export_authorized_clients_json(uint64_t server_handle, char **out_json);
  int vibe_server_set_bootstrap_apps_json(
    uint64_t server_handle, const char *host_name, const char *apps_json, uint32_t running_app_id
  );
  using VibeClipboardRead = std::ptrdiff_t (*)(uint8_t *, std::size_t, int32_t);
  using VibeClipboardWrite = int32_t (*)(const uint8_t *, std::size_t);
  struct VibeClipboardPayload {
    char *mime_type;
    uint8_t *data;
    std::size_t len;
  };
  using VibeClipboardPayloadRead = std::ptrdiff_t (*)(
    char *mime_buf, std::size_t mime_cap, uint8_t *data_buf, std::size_t data_cap, int32_t automatic
  );
  using VibeClipboardPayloadWrite = int32_t (*)(
    const char *mime_type, const uint8_t *data, std::size_t len
  );
  int32_t vibe_server_bind_clipboard_io(uint64_t server_handle, VibeClipboardRead read, VibeClipboardWrite write);
  int32_t vibe_server_bind_clipboard_payload_io(
    uint64_t server_handle, VibeClipboardPayloadRead read, VibeClipboardPayloadWrite write
  );
  int32_t vibe_server_clipboard_changed(uint64_t server_handle);
  std::ptrdiff_t vibe_server_pop_file_chunk(
    uint64_t server_handle, uint64_t *out_transfer_id, uint32_t *out_action,
    char **out_file_name, uint64_t *out_total_bytes, uint64_t *out_chunk_offset,
    uint8_t *out_buf, std::size_t buf_cap
  );
  int vibe_server_set_file_transfer_dir(uint64_t server_handle, const char *utf8_dir);
  char *vibe_server_pop_file_notice_json(uint64_t server_handle);
  int64_t vibe_server_push_files_to_controller(uint64_t server_handle, const char *utf8_paths_json);
  char *vibe_client_pop_host_file_offer_json(uint64_t client_handle);
  int vibe_client_poll_host_offers_into_dir(uint64_t client_handle, const char *utf8_save_dir);
  int vibe_client_enqueue_upload_path(uint64_t client_handle, const char *utf8_local_path);
  char *vibe_client_pop_file_notice_json(uint64_t client_handle);
  uint64_t vibe_file_session_connect(
    const char *server_addr_str, uint64_t client_identity_handle, const char *pinned_server_ed25519_hex
  );
  // Ordered JSON endpoints for one pinned peer. Route selection never starts a stream.
  int32_t vibe_prefer_stream_candidate(const char *addresses_json, uint64_t identity, const char *host_key);
  int64_t vibe_file_session_connect_any(const char *addresses_json, uint64_t identity, const char *host_key);
  int32_t vibe_file_session_state(uint64_t file_session_handle);
  void vibe_file_session_close(uint64_t file_session_handle);
  char *vibe_file_list_dir_json(uint64_t handle, int is_stream_client, const char *utf8_path);
  char *vibe_client_download_item_json(uint64_t client, const char *path, int folder, const char *save_dir);
  // Borrowed callback until return. 0 continue, 1 cancel, 2 pause.
  char *vibe_client_transfer_item_json(
    uint64_t client, const char *local, const char *remote, int upload, int folder,
    int32_t (*progress)(uintptr_t, uint64_t, uint64_t), uintptr_t context);
  char *vibe_file_walk_dir_json(uint64_t handle, int is_stream_client, const char *utf8_spec);
  int vibe_file_mkdir(
    uint64_t handle, int is_stream_client, const char *utf8_base_dir, const char *utf8_rel_dir
  );
  int64_t vibe_file_transfer_open(
    uint64_t handle, int is_stream_client, int is_upload, const char *utf8_spec_json,
    int64_t expected_bytes, const char *utf8_expected_fp_hex, char **out_meta_json
  );
  int64_t vibe_file_transfer_io(uint64_t stream_handle, uint8_t *buf, std::size_t len);
  char *vibe_file_transfer_end(uint64_t stream_handle, int commit, int delete_remote_part);

  std::ptrdiff_t vibe_client_pop_audio_frame(
    uint64_t client_handle, uint16_t *out_channels_mask, uint32_t *out_tw_seq,
    uint8_t *out_buf, std::size_t buf_cap
  );
  int vibe_client_send_clipboard_utf8(uint64_t client_handle, const char *utf8_text);
  int vibe_client_send_clipboard_payload(
    uint64_t client_handle, const char *mime_type, const uint8_t *data, std::size_t len
  );
  int32_t vibe_client_clipboard_subscribe(uint64_t client_handle, int32_t enable);
  // wait=0 is a one-time read. wait=1 blocks for an event until unsubscribed.
  char *vibe_client_receive_clipboard(uint64_t client_handle, int32_t wait);
  int32_t vibe_client_receive_clipboard_payload(
    uint64_t client_handle, int32_t wait, VibeClipboardPayload *out_payload
  );
  void vibe_free_clipboard_payload(VibeClipboardPayload *payload);
  // Standalone one-shot, no media takeover. nullptr text reads. Free *out_text
  // using vibe_free_string. Only -1 (pre-request transport failure) may retry.
  int32_t vibe_clipboard_transfer_once(
    const char *address, uint64_t client_identity_handle, const char *pinned_server_ed25519_hex,
    const char *text_or_null, char **out_text
  );
  int vibe_client_send_gamepad_state(
    uint64_t client_handle, uint8_t controller_id, uint32_t seq, uint32_t button_flags,
    uint8_t lt, uint8_t rt, int16_t lx, int16_t ly, int16_t rx, int16_t ry
  );

}  // extern "C"
