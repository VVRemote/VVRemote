#ifndef VVREMOTE_IPAD_TEST_HOST_H
#define VVREMOTE_IPAD_TEST_HOST_H
#include "../../Bridge/VVBridge.h"

#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
    uint64_t identity;
    uint64_t server;
    uint16_t port;
} VVTestHost;
VVTestHost vv_test_start(void);
int vv_test_frame(VVTestHost host, const uint8_t *data, size_t length);
int vv_test_touch_received(VVTestHost host);
int vv_test_disconnect(VVTestHost host);
int vv_test_privacy_support(VVTestHost host, uint8_t capable);
int vv_test_privacy_lock(VVTestHost host);
int vv_test_report_curtain(VVTestHost host, uint8_t requested, uint8_t visible);
void vv_test_stop(VVTestHost host);
#ifdef __cplusplus
}
#endif
#endif
