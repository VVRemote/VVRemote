/**
 * @file tools/tests/mock_vsp_win32_input_env.h
 * @brief Deterministic Win32 synthetic-pointer & VSP/1 C-ABI FFI test doubles for `test_win32_scancode_unicode_vsp.py` (< 360 lines).
 */
#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "src/vibe_quic/vibe_quic_ffi.h"

using BOOL = int;
using UINT = uint32_t;
using UINT32 = uint32_t;
using INT32 = int32_t;
inline uint32_t GetLastError() { return 0; }
using ULONG = uint32_t;
using DWORD = uint32_t;
using LONG = int32_t;
using HSYNTHETICPOINTERDEVICE = uintptr_t;
#define ARRAYSIZE(a) (sizeof(a) / sizeof((a)[0]))
struct LogSink {
  template <class T>
  LogSink &operator<<(const T &) { return *this; }
};
#define BOOST_LOG(lvl) LogSink {}

inline constexpr UINT32 POINTER_FLAG_NONE = 0x00000000U, POINTER_FLAG_NEW = 0x00000001U;
inline constexpr UINT32 POINTER_FLAG_INRANGE = 0x00000002U, POINTER_FLAG_INCONTACT = 0x00000004U;
inline constexpr UINT32 POINTER_FLAG_FIRSTBUTTON = 0x00000010U, POINTER_FLAG_SECONDBUTTON = 0x00000020U;
inline constexpr UINT32 POINTER_FLAG_PRIMARY = 0x00002000U, POINTER_FLAG_CONFIDENCE = 0x00004000U;
inline constexpr UINT32 POINTER_FLAG_CANCELED = 0x00008000U, POINTER_FLAG_DOWN = 0x00010000U;
inline constexpr UINT32 POINTER_FLAG_UPDATE = 0x00020000U, POINTER_FLAG_UP = 0x00040000U;

inline constexpr UINT32 TOUCH_MASK_NONE = 0x0000U, TOUCH_MASK_CONTACTAREA = 0x0001U;
inline constexpr UINT32 TOUCH_MASK_ORIENTATION = 0x0002U, TOUCH_MASK_PRESSURE = 0x0004U;
inline constexpr UINT32 PEN_FLAG_BARREL = 0x0001U, PEN_FLAG_INVERTED = 0x0002U, PEN_FLAG_ERASER = 0x0004U;
inline constexpr UINT32 PEN_MASK_NONE = 0x0000U, PEN_MASK_PRESSURE = 0x0001U;
inline constexpr UINT32 PEN_MASK_ROTATION = 0x0002U, PEN_MASK_TILT_X = 0x0004U, PEN_MASK_TILT_Y = 0x0008U;

enum POINTER_INPUT_TYPE : DWORD { PT_TOUCH = 2, PT_PEN = 3 };
enum POINTER_FEEDBACK_MODE : DWORD { POINTER_FEEDBACK_DEFAULT = 1 };
using POINTER_FLAGS = UINT32;
struct POINT { LONG x; LONG y; };
struct RECT { LONG left; LONG top; LONG right; LONG bottom; };
struct POINTER_INFO { POINTER_INPUT_TYPE pointerType; UINT32 pointerId; POINTER_FLAGS pointerFlags; POINT ptPixelLocation; };
struct POINTER_TOUCH_INFO { POINTER_INFO pointerInfo; UINT32 touchFlags, touchMask; RECT rcContact; UINT32 orientation, pressure; };
struct POINTER_PEN_INFO { POINTER_INFO pointerInfo; UINT32 penFlags, penMask, pressure, rotation; int32_t tiltX, tiltY; };
struct POINTER_TYPE_INFO { POINTER_INPUT_TYPE type; union { POINTER_TOUCH_INFO touchInfo; POINTER_PEN_INFO penInfo; }; };

inline constexpr uint8_t LI_TOUCH_EVENT_HOVER = 0x00, LI_TOUCH_EVENT_DOWN = 0x01, LI_TOUCH_EVENT_UP = 0x02;
inline constexpr uint8_t LI_TOUCH_EVENT_MOVE = 0x03, LI_TOUCH_EVENT_CANCEL = 0x04, LI_TOUCH_EVENT_BUTTON_ONLY = 0x05;
inline constexpr uint8_t LI_TOUCH_EVENT_HOVER_LEAVE = 0x06, LI_TOUCH_EVENT_CANCEL_ALL = 0x07;
inline constexpr uint8_t LI_TOOL_TYPE_UNKNOWN = 0x00, LI_TOOL_TYPE_PEN = 0x01, LI_TOOL_TYPE_ERASER = 0x02;
inline constexpr uint8_t LI_PEN_BUTTON_PRIMARY = 0x01, LI_PEN_BUTTON_SECONDARY = 0x02, LI_PEN_BUTTON_TERTIARY = 0x04;
inline constexpr uint16_t LI_ROT_UNKNOWN = 0xFFFF;
inline constexpr uint8_t LI_TILT_UNKNOWN = 127;
inline constexpr int SM_XVIRTUALSCREEN = 76, SM_YVIRTUALSCREEN = 77;
inline int g_vscreen_x = -1920;
inline int g_vscreen_y = -200;
inline int GetSystemMetrics(int idx) { return idx == SM_XVIRTUALSCREEN ? g_vscreen_x : (idx == SM_YVIRTUALSCREEN ? g_vscreen_y : 0); }

namespace thread_pool_util {
  struct ThreadPool {
    using task_id_t = void *;
    uint32_t scheduled_count = 0;
    uint32_t canceled_count = 0;
    struct PushRes { task_id_t task_id = reinterpret_cast<void *>(1); };
    template <class Fn, class Rep, class Period, class... Args>
    PushRes pushDelayed(Fn &&, std::chrono::duration<Rep, Period>, Args &&...) { ++scheduled_count; return {}; }
    void cancel(task_id_t) { ++canceled_count; }
  };
}
inline thread_pool_util::ThreadPool task_pool;

namespace platf {
  struct client_input_t { virtual ~client_input_t() = default; };
  struct touch_port_t { int offset_x, offset_y, width, height; };
  struct touch_input_t {
    uint8_t eventType = 0;
    uint16_t rotation = 0;
    uint32_t pointerId = 0;
    float x = 0.0f, y = 0.0f, pressureOrDistance = 0.0f, contactAreaMajor = 0.0f, contactAreaMinor = 0.0f;
  };
  struct pen_input_t {
    uint8_t eventType = 0, toolType = 0, penButtons = 0, tilt = 0;
    uint16_t rotation = 0;
    float x = 0.0f, y = 0.0f, pressureOrDistance = 0.0f, contactAreaMajor = 0.0f, contactAreaMinor = 0.0f;
    bool has_cartesian_tilt = false;
    int8_t tilt_x_deg = 0, tilt_y_deg = 0;
    bool has_barrel_twist = false;
  };
  struct vhf_stub_t { void keyboard_mouse_relative(int, int, int, int) {} };
  struct input_raw_t {
    std::unique_ptr<vhf_stub_t> vhf;
    HSYNTHETICPOINTERDEVICE (*fnCreateSyntheticPointerDevice)(POINTER_INPUT_TYPE, ULONG, POINTER_FEEDBACK_MODE) = nullptr;
    BOOL (*fnInjectSyntheticPointerInput)(HSYNTHETICPOINTERDEVICE, const POINTER_TYPE_INFO *, UINT32) = nullptr;
    void (*fnDestroySyntheticPointerDevice)(HSYNTHETICPOINTERDEVICE) = nullptr;
  };
  using input_t = std::shared_ptr<input_raw_t>;
  bool inject_synthetic_pointer_input(input_raw_t *input, HSYNTHETICPOINTERDEVICE device, const POINTER_TYPE_INFO *pointerInfo, UINT32 count);
}

struct MockMicQueueItem { VibeCUplinkMicInfo info {}; std::vector<uint8_t> opus; };
struct MockKeySyncItem { VibeCKeyStateSync meta {}; std::vector<uint32_t> pressed_vks; };
struct MockTouchFrameItem { VibeCTouchFrameInfo info {}; std::vector<VibeCTouchContact> contacts; };
struct MockPushedCursorShape {
  uint64_t shape_hash = 0;
  uint32_t standard_kind = 0;
  bool visible = false;
  uint32_t width = 0;
  uint32_t height = 0;
  int32_t hotspot_x = 0;
  int32_t hotspot_y = 0;
  std::vector<uint8_t> rgba;
};

inline std::deque<MockMicQueueItem> g_mock_mic_q;
inline uint64_t g_mock_mic_session = 0;
inline bool g_mock_mic_switch_on_pop = false;
inline std::deque<VibeCServerInputEvent> g_mock_input_q;
inline std::deque<VibeCServerGamepadEvent> g_mock_gamepad_q;
inline std::deque<VibeCReconfigureEvent> g_mock_reconf_q;
inline std::deque<uint8_t> g_mock_privacy_curtain_q;
inline std::deque<MockKeySyncItem> g_mock_key_sync_q;
inline std::deque<MockTouchFrameItem> g_mock_touch_q;
inline std::deque<std::pair<VibeCImeEvent, std::string>> g_mock_ime_q;
inline std::vector<std::string> g_authorized_keys_mock;
inline std::vector<uint32_t> g_authorized_key_perms_mock;
inline std::vector<MockPushedCursorShape> g_pushed_cursors_mock;
inline uint32_t g_mock_active_client_perms = VSP_PERM_ALL_DEFAULT;
inline std::string g_mock_active_client_ed25519_hex;
inline std::string g_mock_last_client_ed25519_hex;
inline bool g_mock_force_client_disconnected = false;
inline bool g_mock_last_disconnect_graceful = false;
inline bool g_mock_privacy_screen_locked = false;
inline uint16_t g_mock_gateway_mapped_port = 0;
inline uint32_t g_mock_gateway_lease_secs = 0;
inline uint32_t g_mock_gateway_start_calls = 0;
inline uint32_t g_mock_gateway_stop_calls = 0;
inline std::string g_mock_manual_wan_host;
inline uint16_t g_mock_manual_wan_port = 0;
inline uint16_t g_mock_manual_wan_fallback_port = 0;
inline std::string g_mock_mapped_wan_endpoint;
inline uint32_t g_clear_authorized_calls = 0;
inline int32_t g_track_dx[8] {}, g_track_dy[8] {};
inline uint32_t g_last_sent_frame_id = 0, g_enospc_triggers = 0, g_mock_abr_bitrate_kbps = 45000, g_route_cost_updates = 0;
inline uint8_t g_last_sent_frame_flags = 0, g_mock_abr_fec_pct = 12;
inline std::size_t g_last_sent_frame_len = 0;
inline bool g_mock_abr_request_idr = false;

extern "C" {
  inline void vibe_free_string(char *ptr) { std::free(ptr); }
  inline uint64_t vibe_identity_generate(const char *, char **out_hex) {
    if (out_hex) *out_hex = strdup("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef");
    return 11;
  }
  inline uint64_t vibe_identity_generate_or_load(
    const char *,
    const char *saved_pkcs8_hex,
    char **out_pub_hex,
    char **out_pkcs8_hex
  ) {
    if (out_pub_hex) {
      *out_pub_hex = strdup(
        (saved_pkcs8_hex && *saved_pkcs8_hex)
          ? "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210"
          : "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
      );
    }
    if (out_pkcs8_hex) {
      *out_pkcs8_hex = strdup(
        (saved_pkcs8_hex && *saved_pkcs8_hex) ? saved_pkcs8_hex : "deadbeefcafebabe0011223344556677"
      );
    }
    return 11;
  }
  inline void vibe_identity_destroy(uint64_t) {}
  inline uint64_t vibe_server_start(const char *, uint64_t, const char *, uint16_t *port) {
    g_authorized_keys_mock.clear();
    g_authorized_key_perms_mock.clear();
    *port = 47999;
    return 22;
  }
  inline uint64_t vibe_server_start_desktop(const char *addr, uint64_t identity, const char *host, uint16_t *port) {
    return vibe_server_start(addr, identity, host, port);
  }
  inline uint64_t vibe_server_start_desktop_managed(const char *addr, uint64_t identity, const char *host, uint16_t *port) {
    return vibe_server_start_desktop(addr, identity, host, port);
  }
  inline void vibe_server_stop(uint64_t) {}
  inline int vibe_server_wait_host_pump(uint64_t, uint32_t) { return -1; }
  inline void vibe_server_wake_host_pump(uint64_t) {}
  inline int vibe_server_authorize_ed25519(uint64_t, const char *k, uint32_t perms) {
    if (k) {
      g_authorized_keys_mock.emplace_back(k);
      g_authorized_key_perms_mock.push_back(perms);
    }
    return 0;
  }
  inline int vibe_server_clear_authorized_ed25519(uint64_t) {
    ++g_clear_authorized_calls;
    g_authorized_keys_mock.clear();
    g_authorized_key_perms_mock.clear();
    return 0;
  }
  inline int vibe_server_set_pin(uint64_t, const char *) { return 0; }
  inline int vibe_server_arm_enrollment_uri(uint64_t, const char *, char **) { return -1; }
  inline int vibe_server_active_route_cost(uint64_t) { return 0; }  // Direct loopback fixture.
  inline int vibe_server_update_route_cost(uint64_t, uint8_t) { ++g_route_cost_updates; return 0; }
  inline int vibe_server_set_desktop_idle(uint64_t, uint8_t) { return 0; }
  inline int vibe_server_set_mic_uplink_capable(uint64_t, uint8_t) { return 0; }
  inline uint32_t vibe_server_get_relay_dropped_shards(uint64_t) { return 0; }
  inline int vibe_server_active_client_permissions(uint64_t, uint32_t *out_perms_mask) {
    if (!out_perms_mask) return -1;
    *out_perms_mask = g_mock_active_client_perms;
    return 0;
  }
  inline int vibe_server_pop_privacy_curtain_event(uint64_t, uint8_t *out_enabled) {
    if (!out_enabled || g_mock_privacy_curtain_q.empty()) return 0;
    *out_enabled = g_mock_privacy_curtain_q.front();
    g_mock_privacy_curtain_q.pop_front();
    return 1;
  }
  inline int vibe_server_is_privacy_screen_locked(uint64_t) {
    return g_mock_privacy_screen_locked ? 1 : 0;
  }
  inline int vibe_server_clear_privacy_screen_lock(uint64_t) {
    g_mock_privacy_screen_locked = false;
    return 0;
  }
  inline int vibe_client_set_privacy_screen(uint64_t, bool enabled, bool restore_curtain) {
    g_mock_privacy_screen_locked = enabled;
    g_mock_privacy_curtain_q.push_back((enabled || restore_curtain) ? 1U : 0U);
    return 0;
  }
  inline void vibe_client_drop_abrupt(uint64_t) {}
  /// 1:1 parity with Rust `ffi.rs:74-104`: retains `last_client_ed25519_hex` in `out_hex65` even when `rc == 0`!
  inline int vibe_server_active_client_ed25519_hex(
    uint64_t,
    char *out_hex65,
    uint8_t *out_last_disconnect_was_graceful
  ) {
    if (!out_hex65) return -1;
    if (out_last_disconnect_was_graceful) {
      *out_last_disconnect_was_graceful = g_mock_last_disconnect_graceful ? 1U : 0U;
    }
    if (g_mock_active_client_ed25519_hex.size() == 64U) {
      g_mock_last_client_ed25519_hex = g_mock_active_client_ed25519_hex;
    }
    const bool connected = !g_mock_force_client_disconnected && (g_mock_active_client_ed25519_hex.size() == 64U);
    const std::string &src_hex = connected ? g_mock_active_client_ed25519_hex : g_mock_last_client_ed25519_hex;
    if (src_hex.size() == 64U) {
      std::memcpy(out_hex65, src_hex.data(), 64U);
      out_hex65[64] = '\0';
    } else {
      out_hex65[0] = '\0';
    }
    return connected ? 1 : 0;
  }
  inline int vibe_server_start_gateway_port_mapper(uint16_t udp_port, uint32_t lease_secs) {
    if (udp_port == 0U) return -1;
    g_mock_gateway_mapped_port = udp_port;
    g_mock_gateway_lease_secs = lease_secs;
    ++g_mock_gateway_start_calls;
    return 0;
  }
  inline int vibe_server_stop_gateway_port_mapper() {
    ++g_mock_gateway_stop_calls;
    return 0;
  }
  inline int vibe_server_set_manual_wan_endpoint(
    const char *host_str,
    uint16_t external_port,
    uint16_t fallback_internal_port
  ) {
    g_mock_manual_wan_host = host_str ? std::string(host_str) : std::string {};
    g_mock_manual_wan_port = external_port;
    g_mock_manual_wan_fallback_port = fallback_internal_port;
    return 0;
  }
  inline int vibe_probe_direct_stun_endpoint(const char *ep, int, uint32_t, char *out_buf, std::size_t cap) {
    if (!ep || !out_buf || cap < 8U) return -1;
    std::snprintf(out_buf, cap, "%s", "198.51.100.77:54321");
    return 1;
  }
  inline int vibe_server_query_mapped_wan_endpoint(char *out_buf, std::size_t buf_cap) {
    if (!out_buf || buf_cap < 8U) return -1;
    if (g_mock_mapped_wan_endpoint.empty()) {
      out_buf[0] = '\0';
      return 0;
    }
    if (g_mock_mapped_wan_endpoint.size() + 1U > buf_cap) return -1;
    std::memcpy(out_buf, g_mock_mapped_wan_endpoint.data(), g_mock_mapped_wan_endpoint.size() + 1U);
    return 1;
  }
  inline int vibe_server_latest_pointer_delta(uint64_t, int32_t *dx, int32_t *dy) {
    *dx = g_track_dx[0]; *dy = g_track_dy[0]; g_track_dx[0] = g_track_dy[0] = 0; return 0;
  }
  inline int vibe_server_take_pointer_delta_track(uint64_t, uint8_t tid, int32_t *dx, int32_t *dy) {
    *dx = g_track_dx[tid & 7]; *dy = g_track_dy[tid & 7]; g_track_dx[tid & 7] = g_track_dy[tid & 7] = 0; return 0;
  }
  inline int vibe_server_pop_input_event(uint64_t, VibeCServerInputEvent *out) {
    if (g_mock_input_q.empty()) return 0;
    *out = g_mock_input_q.front(); g_mock_input_q.pop_front(); return 1;
  }
  inline int vibe_server_pop_gamepad_event(uint64_t, VibeCServerGamepadEvent *out) {
    if (g_mock_gamepad_q.empty()) return 0;
    *out = g_mock_gamepad_q.front(); g_mock_gamepad_q.pop_front(); return 1;
  }
  inline int vibe_server_pop_reconfigure_event(uint64_t, VibeCReconfigureEvent *out) {
    if (g_mock_reconf_q.empty()) return 0;
    *out = g_mock_reconf_q.front(); g_mock_reconf_q.pop_front(); return 1;
  }
  inline int vibe_server_push_cursor_shape(
    uint64_t, uint64_t shape_hash, uint32_t standard_kind, bool visible,
    uint32_t width, uint32_t height, int32_t hotspot_x, int32_t hotspot_y,
    const uint8_t *rgba_ptr, std::size_t rgba_len
  ) {
    MockPushedCursorShape item {shape_hash, standard_kind, visible, width, height, hotspot_x, hotspot_y, {}};
    if (rgba_ptr && rgba_len > 0) item.rgba.assign(rgba_ptr, rgba_ptr + rgba_len);
    g_pushed_cursors_mock.push_back(std::move(item));
    return 0;
  }
  inline int vibe_server_pop_key_sync(uint64_t, VibeCKeyStateSync *out_meta, uint32_t *out_vks, std::size_t cap) {
    if (g_mock_key_sync_q.empty()) return 0;
    const auto &front = g_mock_key_sync_q.front();
    if (front.pressed_vks.size() > cap) return VIBE_ERR_ENOSPC;
    *out_meta = front.meta;
    out_meta->pressed_vk_count = static_cast<uint32_t>(front.pressed_vks.size());
    if (!front.pressed_vks.empty()) std::memcpy(out_vks, front.pressed_vks.data(), front.pressed_vks.size() * sizeof(uint32_t));
    g_mock_key_sync_q.pop_front();
    return 1;
  }
  inline int vibe_server_pop_touch_frame(uint64_t, VibeCTouchFrameInfo *out_info, VibeCTouchContact *out_c, std::size_t cap) {
    if (g_mock_touch_q.empty()) return 0;
    const auto &front = g_mock_touch_q.front();
    if (front.contacts.size() > cap) return VIBE_ERR_ENOSPC;
    *out_info = front.info;
    out_info->contact_count = static_cast<uint32_t>(front.contacts.size());
    if (!front.contacts.empty()) std::memcpy(out_c, front.contacts.data(), front.contacts.size() * sizeof(VibeCTouchContact));
    g_mock_touch_q.pop_front();
    return 1;
  }
  inline int vibe_server_publish_presence(uint64_t, uint32_t) { return 0; }
  inline int vibe_server_is_wire_observability_enabled(uint64_t) { return 0; }
  inline int vibe_server_set_observability(uint64_t, uint8_t, uint32_t) { return 0; }
  inline int vibe_server_send_video_frame_packetized(uint64_t, uint8_t, uint32_t fid, uint8_t flags, uint8_t, const uint8_t *, std::size_t len) {
    g_last_sent_frame_id = fid; g_last_sent_frame_flags = flags; g_last_sent_frame_len = len; return 7;
  }
  inline int vibe_server_send_video_frame_packetized_ex(uint64_t, uint8_t, uint32_t fid, uint8_t flags, uint8_t, uint8_t, uint8_t, uint8_t, uint32_t, uint32_t, uint32_t, uint32_t, const uint8_t *, std::size_t len) {
    g_last_sent_frame_id = fid; g_last_sent_frame_flags = flags; g_last_sent_frame_len = len; return 8;
  }
  inline int vibe_server_send_video_shard(uint64_t, uint32_t, uint16_t, uint16_t, uint8_t, uint8_t, const uint8_t *, std::size_t) { return 0; }
  inline int vibe_server_send_video_shard_timed(uint64_t, uint32_t, uint16_t, uint16_t, uint8_t, uint8_t, uint32_t, uint32_t, uint32_t, uint32_t, const uint8_t *, std::size_t) { return 0; }
  inline int64_t vibe_server_send_audio_spatial(uint64_t, uint16_t, uint16_t, uint32_t, int16_t, int16_t, uint8_t, const uint8_t *, std::size_t) { return 1; }
  inline uint64_t vibe_server_mic_uplink_session(uint64_t server) {
    if (!server || g_mock_force_client_disconnected || !(g_mock_active_client_perms & VSP_PERM_MIC_UPLINK)) return 0;
    return g_mock_mic_session;
  }
  inline int vibe_server_pop_uplink_mic(uint64_t, VibeCUplinkMicInfo *out_info, uint8_t *out_buf, std::size_t cap) {
    if (g_mock_mic_q.empty()) return 0;
    const auto &front = g_mock_mic_q.front();
    if (front.opus.size() > cap) { ++g_enospc_triggers; return VIBE_ERR_ENOSPC; }
    *out_info = front.info; out_info->opus_len = static_cast<uint32_t>(front.opus.size());
    if (!front.opus.empty()) std::memcpy(out_buf, front.opus.data(), front.opus.size());
    g_mock_mic_q.pop_front();
    if (g_mock_mic_switch_on_pop) {
      ++g_mock_mic_session;
      g_mock_mic_switch_on_pop = false;
    }
    return 1;
  }
  inline int vibe_server_pop_ime_event(uint64_t, VibeCImeEvent *out_meta, char **out_utf8) {
    if (g_mock_ime_q.empty()) { *out_utf8 = nullptr; return 0; }
    *out_meta = g_mock_ime_q.front().first;
    *out_utf8 = strdup(g_mock_ime_q.front().second.c_str());
    g_mock_ime_q.pop_front();
    return 1;
  }
  inline int vibe_server_poll_abr_decision(uint64_t, VibeCAbrDecision *d) {
    *d = {}; d->target_max_bitrate_kbps = 50000; d->recommended_encoder_bitrate_kbps = g_mock_abr_bitrate_kbps;
    d->recommended_fec_pct = g_mock_abr_fec_pct; d->recovery_kind = g_mock_abr_request_idr ? 2U : 0U;
    return 0;
  }
  inline int vibe_parse_easytier_min_route_cost(const char *) { return 1; }
}
