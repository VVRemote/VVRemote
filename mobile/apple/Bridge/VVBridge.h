// Swift imports this C subset. VVBridge.cpp calls the same C++ ABI header as Stage.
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

typedef struct {
    uint32_t id;
    uint8_t track;
    uint8_t keyframe;
    int8_t slot;
} VVVideoUnit;

// One complete access unit per successful read. Zero means empty, negative means closed/error.
int32_t vv_wait_video(uint64_t client);
int32_t vv_wait_audio(uint64_t client);
ptrdiff_t vv_pop_video(uint64_t client, uint8_t *bytes, size_t capacity, VVVideoUnit *unit);
ptrdiff_t vv_pop_audio(uint64_t client, uint8_t *bytes, size_t capacity, uint16_t *channels);
void vv_video_stage(uint64_t client, uint32_t frame, uint8_t phase, uint32_t duration_us);
void vv_ltr_decoded(uint64_t client, uint32_t frame, uint8_t slot);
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

#ifdef __cplusplus
}
#endif
#endif
