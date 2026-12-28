// Swift imports this strict C11 subset. VVBridge.cpp calls Vibepollo's C++23 ABI headers.
#ifndef VVREMOTE_IPAD_BRIDGE_H
#define VVREMOTE_IPAD_BRIDGE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

uint64_t vv_identity(const char *saved, char **private_key);
void vv_destroy_identity(uint64_t identity);
void vv_free_string(char *value);
int32_t vv_pair_pin(uint64_t identity, const char *device_uuid, const char *address,
                    const char *wait_pin, char **host_key);
int32_t vv_pair_uri(uint64_t identity, const char *device_uuid, const char *uri, char **host_key);
int64_t vv_connect(uint64_t identity, const char *address, const char *host_key,
                   uint32_t width, uint32_t height, uint32_t fps, uint32_t kbps, const char *catalog);
uint8_t vv_codec(uint64_t client);
void vv_close(uint64_t client);
// Retire a failed transport during reconnect without asking the host to end its session.
void vv_drop_abrupt(uint64_t client);

typedef struct {
    uint32_t id;
    uint8_t track;
    uint8_t keyframe;
} VVVideoUnit;

// One complete access unit per successful read. Zero means empty, negative means closed/error.
int32_t vv_wait_video(uint64_t client);
int32_t vv_wait_audio(uint64_t client);
ptrdiff_t vv_pop_video(uint64_t client, uint8_t *bytes, size_t capacity, VVVideoUnit *unit);
// Exact decoded base only. The core has already checked session, serial, flags and DEFLATE.
size_t vv_pop_desktop_patch(uint64_t client, uint32_t base, uint8_t *bytes, size_t capacity,
                            uint32_t *serial);
int32_t vv_patch_presented(uint64_t client, uint32_t base, uint32_t serial);
ptrdiff_t vv_pop_audio(uint64_t client, uint8_t *bytes, size_t capacity, uint16_t *channels);
void vv_video_stage(uint64_t client, uint32_t frame, uint8_t phase, uint32_t duration_us);
void vv_repair(uint64_t client);

// A key edge always carries the latest pointer state, including cumulative wheel deltas.
typedef struct {
    int32_t x, y;
    uint32_t buttons;
    int16_t vertical, horizontal;
    uint8_t absolute;
} VVPointer;

void vv_pointer(uint64_t client, uint32_t seq, VVPointer pointer, uint16_t vk, uint8_t down);
void vv_release_keys(uint64_t client, uint32_t seq);
void vv_text(uint64_t client, const char *text);
void vv_touch(uint64_t client, uint32_t seq, uint32_t id, uint32_t phase, float x, float y);

// Multi-contact touch & Apple Pencil stylus frame (pressure, tilt_x/y degrees, twist, barrel buttons).
typedef struct {
    uint32_t id;
    uint32_t tool;
    uint32_t phase;
    float x;
    float y;
    float pressure;
    int32_t tilt_x_deg;
    int32_t tilt_y_deg;
    uint32_t twist_deg;
    uint32_t buttons;
} VVTouchPoint;

int32_t vv_touch_contacts(uint64_t client, uint32_t seq, uint64_t client_ts_us,
                          const VVTouchPoint *points, size_t count);
int32_t vv_gamepad(uint64_t client, uint8_t controller_id, uint32_t seq, uint32_t buttons,
                   uint8_t lt, uint8_t rt, int16_t lx, int16_t ly, int16_t rx, int16_t ry);
typedef struct {
    uint16_t low, high, duration_ms;
    uint8_t controller_id, reserved;
} VVGamepadRumble;
int32_t vv_gamepad_capabilities(uint64_t client, uint8_t slot, uint8_t flags);
int32_t vv_gamepad_allowed(uint64_t client, uint8_t slot);
int32_t vv_gamepad_motion(uint64_t client, uint8_t slot, uint8_t kind, uint64_t timestamp_us,
                         float x, float y, float z);
int32_t vv_gamepad_rumble(uint64_t client, VVGamepadRumble *out);

// Uplink microphone ("VM" 164-byte 16 kHz G.711 mu-law speech frame, flag 0x10).
int32_t vv_mic_active(uint64_t client);
int32_t vv_send_mic_vm(uint64_t client, uint16_t seq, uint8_t vad_speech, uint8_t hw_aec,
                       const uint8_t *vm164, size_t length);

// Local cursor channel (metadata + straight-alpha RGBA up to 256x256x4 bytes).
typedef struct {
    int32_t kind;
    int32_t visible;
    int32_t hot_x;
    int32_t hot_y;
    int32_t width;
    int32_t height;
    int32_t x16;
    int32_t y16;
    uint64_t shape_hash;
} VVCursorPacket;

int32_t vv_set_cursor_mode(uint64_t client, int32_t local);
int32_t vv_wait_cursor(uint64_t client, uint32_t timeout_ms);
ptrdiff_t vv_take_cursor(uint64_t client, VVCursorPacket *meta, uint8_t *rgba, size_t capacity);

// Live E2E telemetry, route tier, stream quality, display scale, privacy, and experiments.
typedef struct {
    uint32_t frame_id;
    uint32_t host_capture_us;
    uint32_t host_encode_us;
    uint32_t net_flight_us;
    uint32_t net_jitter_us;
    uint32_t client_reassembly_us;
    uint32_t client_decode_us;
    uint32_t total_g2g_us;
    uint32_t present_us;
    uint32_t p95_us;
    uint32_t receive_drops;
    uint32_t presentation_drops;
    uint32_t observed_frames;
    int32_t rtt_us;
    int32_t jitter_us;
    int32_t route_cost;
    int32_t quality;
    uint8_t has_delivery; // Same-frame timing and drop counters are valid only when set.
    uint64_t performance_plan;
} VVLiveStats;

int32_t vv_set_observability(uint64_t client, uint8_t enable, uint32_t interval_frames);
// Numeric diagnostics for the authenticated stream only. Release with vv_free_string.
char *vv_network_debug_json(uint64_t client, uint8_t full);
int32_t vv_live_stats(uint64_t client, VVLiveStats *stats);
uint64_t vv_performance_plan(uint64_t client);
int64_t vv_apply_experiments(uint64_t client, uint32_t requests);
int32_t vv_reconfigure_x100(uint64_t client, uint32_t width, uint32_t height, uint32_t fps_x100,
                           uint32_t codec, uint8_t hdr10, uint32_t scale_pct, uint32_t max_kbps);
uint64_t vv_host_display_mode(uint64_t client);
uint64_t vv_display_scale(uint64_t client, int32_t percent, uint32_t output);
int32_t vv_set_audio_output_mode(uint64_t client, uint32_t mode);
int32_t vv_set_privacy_curtain(uint64_t client, uint8_t enabled);
int32_t vv_set_privacy_screen(uint64_t client, uint8_t enabled, uint8_t restore_curtain);

// Path handover, socket prewarm, route cost, and relay consent policy.
int32_t vv_prewarm_mesh(const char *endpoint, const char *pinned_key);
int32_t vv_notify_handover(uint64_t client, uint64_t generation, uint32_t epoch, const char *new_address);
int32_t vv_route_cost(uint64_t client);
int32_t vv_set_relay_policy(uint64_t client, uint8_t allow_relay, uint32_t max_kbps, uint32_t *effective_kbps);

// Bidirectional UTF-8 clipboard and remote file browser / transfer channels.
int32_t vv_clipboard_subscribe(uint64_t client, int32_t enable);
int32_t vv_send_clipboard(uint64_t client, const char *utf8_text);
// Blocks on the subscribed feed. Disabling the feed or closing the client wakes the worker.
char *vv_poll_clipboard(uint64_t client);
char *vv_read_clipboard(uint64_t client);
int32_t vv_clipboard_once(uint64_t identity, const char *address, const char *host_key,
                          const char *text_or_null, char **out_text);

uint64_t vv_file_connect(uint64_t identity, const char *address, const char *host_key);
int32_t vv_prefer_stream_candidate(uint64_t identity, const char *addresses_json, const char *host_key);
int64_t vv_file_connect_any(uint64_t identity, const char *addresses_json, const char *host_key);
int32_t vv_file_state(uint64_t file_session);
void vv_file_close(uint64_t file_session);
char *vv_file_list_json(uint64_t handle, int32_t is_stream_client, const char *utf8_path);
int32_t vv_file_mkdir(uint64_t handle, int32_t is_stream_client, const char *base_dir, const char *rel_dir);
char *vv_file_walk_json(uint64_t handle, int32_t is_stream_client, const char *path);
int64_t vv_file_open(uint64_t handle, int32_t is_stream_client, int32_t upload, const char *spec,
                     int64_t expected_bytes, const char *expected_fp, char **out_meta);
int64_t vv_file_io(uint64_t stream, uint8_t *bytes, size_t size);
char *vv_file_end(uint64_t stream, int32_t commit, int32_t discard);
char *vv_client_pop_file_notice_json(uint64_t client);
int32_t vv_client_poll_host_offers(uint64_t client, const char *save_dir);

// EasyTier v2.7.2 Route A+ Zero-NIC Raw-Frame Capability Pipe.
const char *vv_mesh_default_seed(void);
int32_t vv_mesh_init_diagnostics(int32_t min_level);
int32_t vv_mesh_validate_json(const char *cfg_json);
int64_t vv_mesh_start_json(const char *cfg_json);
int32_t vv_mesh_stop(uint64_t pipe_handle);
int32_t vv_mesh_status_json(uint64_t pipe_handle, const char **out_json);
void vv_mesh_last_error(const char **out_err);
void vv_mesh_free_string(const char *value);
int32_t vv_mesh_refresh_routes(void);

#ifdef __cplusplus
}
#endif
#endif
