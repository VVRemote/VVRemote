#include "VVBridge.h"
#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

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

int32_t vv_wait_video(uint64_t client) { return vibe_client_wait_video(client, 50); }
int32_t vv_wait_audio(uint64_t client) { return vibe_client_wait_audio(client, 50); }

ptrdiff_t vv_pop_video(uint64_t client, uint8_t *bytes, size_t capacity, VVVideoUnit *unit) {
    uint8_t flags = 0;
    const auto size = vibe_client_pop_video_frame(
        client, &unit->track, &unit->id, &flags, &unit->slot, bytes, capacity);
    unit->keyframe = flags & VSP_VIDEO_FLAG_KEYFRAME;
    return size;
}

ptrdiff_t vv_pop_audio(uint64_t client, uint8_t *bytes, size_t capacity, uint16_t *channels) {
    uint16_t mask = 0;
    const auto size = vibe_client_pop_audio_frame(client, &mask, nullptr, bytes, capacity);
    // The host emits a stereo FL | FR mask. Never interpret a mask as a channel count.
    *channels = mask == 0x0003 ? 2 : 0;
    return size;
}

void vv_video_stage(uint64_t client, uint32_t frame, uint8_t phase, uint32_t duration_us) {
    (void)vibe_client_video_stage(client, 0, frame, phase, duration_us);
}

void vv_ltr_decoded(uint64_t client, uint32_t frame, uint8_t slot) {
    (void)vibe_client_confirm_ltr_decoded(client, 0, slot, frame);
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
