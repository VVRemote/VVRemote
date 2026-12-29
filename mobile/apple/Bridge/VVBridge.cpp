#include "VVBridge.h"

#ifndef VIBE_WITH_EASYTIER_FFI
#define VIBE_WITH_EASYTIER_FFI 1
#endif

#include "../../../server/Vibepollo/src/easytier/easytier_ffi.h"
#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

#include <cstring>

namespace {
constexpr const char *kDefaultMeshSeed =
#include "../../../core/easytier-v2.7.2/easytier-contrib/vv_mesh_seed.inc"
    ;
}  // namespace

uint64_t vv_identity(const char *saved, char **private_key) {
    return vibe_identity_generate_or_load("vv-remote-ipad", saved, nullptr, private_key);
}

void vv_destroy_identity(uint64_t identity) { vibe_identity_destroy(identity); }
void vv_free_string(char *value) { vibe_free_string(value); }

int32_t vv_pair_pin(uint64_t identity, const char *device_uuid, const char *address,
                    const char *wait_pin, char **host_key) {
    return vibe_client_pair(address, identity, device_uuid, wait_pin, host_key);
}

int32_t vv_pair_uri(uint64_t identity, const char *device_uuid, const char *uri, char **host_key) {
    return vibe_client_pair_enrollment_uri(uri, identity, device_uuid, host_key);
}

int64_t vv_connect(uint64_t identity, const char *address, const char *host_key,
                   uint32_t width, uint32_t height, uint32_t fps, uint32_t kbps, const char *catalog) {
    constexpr uint32_t desktop = 1;
    const auto handle = vibe_client_connect_and_launch_with_catalog(
        address, identity, host_key, desktop, width, height, fps * 100, kbps, catalog, nullptr);
    // This flag is thread-local. Consume it before returning to the Swift executor.
    if (!handle && vibe_take_last_connect_security_rejected() > 0)
        return VSP_CONNECT_ERR_SECURITY_PIN_REJECTED;
    return static_cast<int64_t>(handle);
}

uint8_t vv_codec(uint64_t client) {
    return static_cast<uint8_t>(vibe_client_performance_plan(client) >> 8);
}

void vv_close(uint64_t client) { vibe_client_close(client); }
void vv_drop_abrupt(uint64_t client) { vibe_client_drop_abrupt(client); }

int32_t vv_wait_video(uint64_t client) { return vibe_client_wait_video(client, 50); }
int32_t vv_wait_audio(uint64_t client) { return vibe_client_wait_audio(client, 50); }

ptrdiff_t vv_pop_video(uint64_t client, uint8_t *bytes, size_t capacity, VVVideoUnit *unit) {
    if (!unit) return VIBE_ERR_EINVAL;
    uint8_t flags = 0;
    const auto size = vibe_client_pop_video_frame(
        client, &unit->track, &unit->id, &flags, nullptr, bytes, capacity);
    unit->keyframe = flags & VSP_VIDEO_FLAG_KEYFRAME;
    return size;
}

size_t vv_pop_desktop_patch(uint64_t client, uint32_t base, uint8_t *bytes, size_t capacity,
                            uint32_t *serial) {
    if (!serial) return 0;
    *serial = 0;
    // An undersized pop would consume and lose a valid move strip.
    if (!bytes || capacity < 256 * 1024) return 0;
    return vibe_client_pop_desktop_patch(client, base, bytes, capacity, serial);
}

int32_t vv_patch_presented(uint64_t client, uint32_t base, uint32_t serial) {
    return serial ? vibe_client_patch_presented(client, base, serial) : 0;
}

ptrdiff_t vv_pop_audio(uint64_t client, uint8_t *bytes, size_t capacity, uint16_t *channels) {
    if (!channels) return VIBE_ERR_EINVAL;
    uint16_t mask = 0;
    const auto size = vibe_client_pop_audio_frame(client, &mask, nullptr, bytes, capacity);
    // The host emits a stereo FL | FR mask. Never interpret a mask as a channel count.
    *channels = mask == 0x0003 ? 2 : 0;
    return size;
}

void vv_video_stage(uint64_t client, uint32_t frame, uint8_t phase, uint32_t duration_us) {
    (void)vibe_client_video_stage(client, 0, frame, phase, duration_us);
}

void vv_repair(uint64_t client) { (void)vibe_client_request_video_repair(client); }

void vv_pointer(uint64_t client, uint32_t seq, VVPointer pointer, uint16_t vk, uint8_t down) {
    const auto mode = pointer.absolute ? VSP_POINTER_MODE_ABSOLUTE : VSP_POINTER_MODE_CUMULATIVE_REL;
    (void)vibe_client_send_pointer_key_and_wheel(
        client, 0, seq, pointer.x, pointer.y, mode, pointer.vertical, pointer.horizontal,
        pointer.buttons, vk != 0, down, static_cast<uint8_t>(seq % 63 + 1), vk);
}

void vv_release_keys(uint64_t client, uint32_t seq) {
    (void)vibe_client_send_key_all_up_sync(client, 0, seq);
}

void vv_text(uint64_t client, const char *text) {
    (void)vibe_client_send_ime_commit(client, text);
}

void vv_touch(uint64_t client, uint32_t seq, uint32_t id, uint32_t phase, float x, float y) {
    VibeCTouchFrameInfo frame{};
    frame.frame_seq = seq;
    frame.contact_count = 1;
    VibeCTouchContact point{};
    point.pointer_id = id;
    point.tool_type = VSP_TOUCH_TOOL_FINGER;
    point.phase = phase;
    point.norm_x = x;
    point.norm_y = y;
    point.pressure = phase == VSP_TOUCH_PHASE_DOWN || phase == VSP_TOUCH_PHASE_MOVE ? 1.f : 0.f;
    (void)vibe_client_send_touch_frame(client, &frame, &point, 1);
}

int32_t vv_touch_contacts(uint64_t client, uint32_t seq, uint64_t client_ts_us,
                          const VVTouchPoint *points, size_t count) {
    // Never silently drop a trailing up/cancel edge from an oversized frame.
    if (!points || count == 0 || count > VSP_MAX_TOUCH_CONTACTS_PER_FRAME) return VIBE_ERR_EINVAL;
    VibeCTouchContact contacts[VSP_MAX_TOUCH_CONTACTS_PER_FRAME]{};
    for (size_t i = 0; i < count; ++i) {
        contacts[i].pointer_id = points[i].id;
        contacts[i].tool_type = points[i].tool ? points[i].tool : VSP_TOUCH_TOOL_FINGER;
        contacts[i].phase = points[i].phase;
        contacts[i].norm_x = points[i].x;
        contacts[i].norm_y = points[i].y;
        contacts[i].pressure = points[i].pressure;
        contacts[i].tilt_x_deg = points[i].tilt_x_deg;
        contacts[i].tilt_y_deg = points[i].tilt_y_deg;
        contacts[i].twist_deg = points[i].twist_deg;
        contacts[i].barrel_buttons = points[i].buttons;
    }
    VibeCTouchFrameInfo frame{};
    frame.track_id = 0;
    frame.frame_seq = seq;
    frame.client_ts_us = client_ts_us;
    frame.contact_count = static_cast<uint32_t>(count);
    return vibe_client_send_touch_frame(client, &frame, contacts, count);
}

int32_t vv_gamepad(uint64_t client, uint8_t controller_id, uint32_t seq, uint32_t buttons,
                   uint8_t lt, uint8_t rt, int16_t lx, int16_t ly, int16_t rx, int16_t ry) {
    return vibe_client_send_gamepad_state(client, controller_id, seq, buttons, lt, rt, lx, ly, rx, ry);
}

int32_t vv_gamepad_capabilities(uint64_t client, uint8_t slot, uint8_t flags) {
    return vibe_client_set_gamepad_capabilities(client, slot, flags);
}

int32_t vv_gamepad_allowed(uint64_t client, uint8_t slot) {
    return vibe_client_gamepad_allowed_capabilities(client, slot);
}

int32_t vv_gamepad_motion(uint64_t client, uint8_t slot, uint8_t kind, uint64_t timestamp_us,
                         float x, float y, float z) {
    return vibe_client_send_gamepad_motion(client, slot, kind, timestamp_us, x, y, z);
}

int32_t vv_gamepad_rumble(uint64_t client, VVGamepadRumble *out) {
    static_assert(sizeof(VVGamepadRumble) == 8 && sizeof(VibeCGamepadRumble) == 8);
    if (!out) return VIBE_ERR_EINVAL;
    VibeCGamepadRumble pad{};
    const auto rc = vibe_client_pop_gamepad_rumble(client, &pad);
    if (rc == 1) *out = {pad.low, pad.high, pad.duration_ms, pad.controller_id, 0};
    return rc;
}

int32_t vv_mic_active(uint64_t client) {
    return vibe_client_mic_uplink_active(client);
}

int32_t vv_send_mic_vm(uint64_t client, uint16_t seq, uint8_t vad_speech, uint8_t hw_aec,
                       const uint8_t *vm164, size_t length) {
    if (!vm164 || length != 164 || vm164[0] != 'V' || vm164[1] != 'M') return VIBE_ERR_EINVAL;
    const uint16_t valid_48k =
        static_cast<uint16_t>(vm164[2]) | (static_cast<uint16_t>(vm164[3]) << 8);
    if (valid_48k > 480) return VIBE_ERR_EINVAL;
    uint8_t flags = VSP_MIC_FLAG_CODEC_G711_VM;
    if (vad_speech) flags |= VSP_MIC_FLAG_VAD_SPEECH;
    if (hw_aec) flags |= VSP_MIC_FLAG_CLIENT_HW_AEC_ACTIVE;
    return vibe_client_send_uplink_mic_with_flags(client, seq, flags, 0, 0, vm164, length);
}

int32_t vv_set_cursor_mode(uint64_t client, int32_t local) {
    return vibe_client_set_cursor_mode(client, local);
}

int32_t vv_wait_cursor(uint64_t client, uint32_t timeout_ms) {
    return vibe_client_wait_cursor(client, timeout_ms);
}

ptrdiff_t vv_take_cursor(uint64_t client, VVCursorPacket *meta, uint8_t *rgba, size_t capacity) {
    if (!meta) return VIBE_ERR_EINVAL;
    int32_t raw[11]{};
    const auto bytes = vibe_client_take_cursor(client, raw, rgba, capacity);
    if (bytes < 0) return bytes;
    meta->kind = raw[1];
    meta->visible = raw[2];
    meta->hot_x = raw[3];
    meta->hot_y = raw[4];
    meta->width = raw[5];
    meta->height = raw[6];
    const uint64_t lo = static_cast<uint32_t>(raw[7]);
    const uint64_t hi = static_cast<uint32_t>(raw[8]);
    meta->shape_hash = (hi << 32) | lo;
    meta->x16 = raw[9];
    meta->y16 = raw[10];
    return bytes;
}

int32_t vv_set_observability(uint64_t client, uint8_t enable, uint32_t interval_frames) {
    return vibe_client_set_observability(client, enable, interval_frames);
}

char *vv_network_debug_json(uint64_t client, uint8_t full) {
    return vibe_client_network_debug_json(client, full);
}

int32_t vv_live_stats(uint64_t client, VVLiveStats *stats) {
    if (!stats) return VIBE_ERR_EINVAL;
    std::memset(stats, 0, sizeof(*stats));
    VibeCE2eDiagnostic diag{};
    VibeDeliveryMetrics metrics{};
    const int rc = vibe_client_live_delivery(client, &diag, &metrics);
    // Rust returns 1 for a matched sample, 0 while waiting and -1 on error.
    if (rc < 0) return rc;
    if (rc == 1) {
        stats->has_delivery = 1;
        stats->frame_id = diag.frame_id;
        stats->host_capture_us = diag.host_capture_dur_us;
        stats->host_encode_us = diag.host_encode_queue_us + diag.host_encode_dur_us;
        stats->net_flight_us = diag.calibrated_net_flight_us;
        stats->net_jitter_us = diag.net_jitter_above_min_us;
        stats->client_reassembly_us = diag.client_reassembly_us;
        stats->client_decode_us = diag.client_decode_queue_us + diag.client_decode_dur_us;
        stats->total_g2g_us = diag.total_glass_to_glass_us;
        stats->present_us = metrics.present_us;
        stats->p95_us = metrics.p95_us;
        stats->receive_drops = metrics.receive_drops;
        stats->presentation_drops = metrics.presentation_drops;
        stats->observed_frames = metrics.observed_frames;
    }
    const int64_t timing = vibe_client_network_timing(client);
    if (timing >= 0) {
        stats->rtt_us = static_cast<int32_t>(timing >> 32);
        const uint32_t raw_jitter = static_cast<uint32_t>(timing & 0xFFFFFFFFULL);
        stats->jitter_us = raw_jitter == 0xFFFFFFFFU ? -1 : static_cast<int32_t>(raw_jitter);
    } else {
        stats->rtt_us = -1;
        stats->jitter_us = -1;
    }
    stats->route_cost = vibe_client_active_route_cost(client);
    stats->quality = vibe_client_stream_quality(client);
    stats->performance_plan = vibe_client_performance_plan(client);
    return stats->route_cost >= 0 ? 0 : -1;
}

uint64_t vv_performance_plan(uint64_t client) { return vibe_client_performance_plan(client); }

int64_t vv_apply_experiments(uint64_t client, uint32_t requests) {
    return vibe_client_apply_experiments(client, requests);
}

int32_t vv_reconfigure_x100(uint64_t client, uint32_t width, uint32_t height, uint32_t fps_x100,
                           uint32_t codec, uint8_t hdr10, uint32_t scale_pct, uint32_t max_kbps) {
    uint32_t tier = 0;
    return vibe_client_reconfigure_session_ex(
        client, 0, width, height, fps_x100, codec, hdr10, 1, scale_pct, max_kbps, 1, &tier);
}

uint64_t vv_host_display_mode(uint64_t client) { return vibe_client_host_display_mode(client); }

uint64_t vv_display_scale(uint64_t client, int32_t percent, uint32_t output) {
    return vibe_client_display_scale(client, percent, output, nullptr);
}

int32_t vv_set_audio_output_mode(uint64_t client, uint32_t mode) {
    return vibe_client_set_audio_output_mode(client, mode);
}

int32_t vv_set_privacy_curtain(uint64_t client, uint8_t enabled) {
    return vibe_client_set_privacy_curtain(client, enabled != 0);
}

int32_t vv_set_privacy_screen(uint64_t client, uint8_t enabled, uint8_t restore_curtain) {
    return vibe_client_set_privacy_screen(client, enabled != 0, restore_curtain != 0);
}

int32_t vv_prewarm_mesh(const char *endpoint, const char *pinned_key) {
    return vibe_client_prewarm_mesh(endpoint, pinned_key);
}

int32_t vv_notify_handover(uint64_t client, uint64_t generation, uint32_t epoch, const char *new_address) {
    return vibe_client_notify_path_handover_ex(client, generation, epoch, new_address);
}

int32_t vv_route_cost(uint64_t client) { return vibe_client_active_route_cost(client); }

int32_t vv_set_relay_policy(uint64_t client, uint8_t allow_relay, uint32_t max_kbps, uint32_t *effective_kbps) {
    uint32_t cap = 0;
    const int rc = vibe_client_set_relay_policy(client, allow_relay, max_kbps, &cap);
    if (effective_kbps) *effective_kbps = cap;
    return rc;
}

int32_t vv_clipboard_subscribe(uint64_t client, int32_t enable) {
    return vibe_client_clipboard_subscribe(client, enable);
}

int32_t vv_send_clipboard(uint64_t client, const char *utf8_text) {
    return vibe_client_send_clipboard_utf8(client, utf8_text);
}

char *vv_poll_clipboard(uint64_t client) {
    // Only consume subscribed change events. A zero flag requests an explicit
    // read of the current host clipboard, even without a change notification.
    return vibe_client_receive_clipboard(client, 1);
}

char *vv_read_clipboard(uint64_t client) { return vibe_client_receive_clipboard(client, 0); }

int32_t vv_clipboard_once(uint64_t identity, const char *address, const char *host_key,
                          const char *text_or_null, char **out_text) {
    return vibe_clipboard_transfer_once(address, identity, host_key, text_or_null, out_text);
}

uint64_t vv_file_connect(uint64_t identity, const char *address, const char *host_key) {
    return vibe_file_session_connect(address, identity, host_key);
}

int32_t vv_prefer_stream_candidate(uint64_t identity, const char *addresses_json, const char *host_key) {
    return vibe_prefer_stream_candidate(addresses_json, identity, host_key);
}

int64_t vv_file_connect_any(uint64_t identity, const char *addresses_json, const char *host_key) {
    return vibe_file_session_connect_any(addresses_json, identity, host_key);
}

int32_t vv_file_state(uint64_t file_session) { return vibe_file_session_state(file_session); }
void vv_file_close(uint64_t file_session) { vibe_file_session_close(file_session); }

char *vv_file_list_json(uint64_t handle, int32_t is_stream_client, const char *utf8_path) {
    return vibe_file_list_dir_json(handle, is_stream_client, utf8_path);
}

int32_t vv_file_mkdir(uint64_t handle, int32_t is_stream_client, const char *base_dir, const char *rel_dir) {
    return vibe_file_mkdir(handle, is_stream_client, base_dir, rel_dir);
}

char *vv_file_walk_json(uint64_t handle, int32_t is_stream_client, const char *path) {
    return vibe_file_walk_dir_json(handle, is_stream_client, path);
}

int64_t vv_file_open(uint64_t handle, int32_t is_stream_client, int32_t upload, const char *spec,
                     int64_t expected_bytes, const char *expected_fp, char **out_meta) {
    return vibe_file_transfer_open(handle, is_stream_client, upload, spec, expected_bytes, expected_fp, out_meta);
}

int64_t vv_file_io(uint64_t stream, uint8_t *bytes, size_t size) {
    return vibe_file_transfer_io(stream, bytes, size);
}

char *vv_file_end(uint64_t stream, int32_t commit, int32_t discard) {
    return vibe_file_transfer_end(stream, commit, discard);
}

char *vv_client_pop_file_notice_json(uint64_t client) {
    return vibe_client_pop_file_notice_json(client);
}

int32_t vv_client_poll_host_offers(uint64_t client, const char *save_dir) {
    return vibe_client_poll_host_offers_into_dir(client, save_dir);
}

const char *vv_mesh_default_seed(void) { return kDefaultMeshSeed; }

int32_t vv_mesh_init_diagnostics(int32_t min_level) {
    return init_native_diagnostics(min_level);
}

int32_t vv_mesh_validate_json(const char *cfg_json) {
    return easytier_pipe_validate_json(cfg_json);
}

int64_t vv_mesh_start_json(const char *cfg_json) {
    return easytier_pipe_start_json(cfg_json);
}

int32_t vv_mesh_stop(uint64_t pipe_handle) {
    return easytier_pipe_stop(pipe_handle);
}

int32_t vv_mesh_status_json(uint64_t pipe_handle, const char **out_json) {
    return easytier_pipe_status_json(pipe_handle, out_json);
}

void vv_mesh_last_error(const char **out_err) { get_error_msg(out_err); }

void vv_mesh_free_string(const char *value) {
    if (value) free_string(value);
}

int32_t vv_mesh_refresh_routes(void) { return refresh_network_routes(); }
