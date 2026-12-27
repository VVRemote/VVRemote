#include "TestHost.h"
#include "../../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

// This file is only in the test bundle. Each test has its own ephemeral
// identity and loopback port. It never starts screen capture or LAN discovery.
VVTestHost vv_test_start() {
    VVTestHost host{};
    host.identity = vibe_identity_generate("Simulator host", nullptr);
    if (!host.identity) return {};
    host.server = vibe_server_start("127.0.0.1:0", host.identity, "Simulator host", &host.port);
    if (!host.server || !host.port || vibe_server_set_performance_options(host.server, 0x10010) != 0 ||
        vibe_server_set_pin(host.server, "003141") != 0) {
        vv_test_stop(host);
        return {};
    }
    return host;
}

int vv_test_frame(VVTestHost host, const uint8_t *data, size_t length) {
    return vibe_server_send_video_frame_packetized(host.server, 0, 1, VSP_VIDEO_FLAG_KEYFRAME, 0, data, length);
}

int vv_test_touch_received(VVTestHost host) {
    VibeCTouchFrameInfo frame{};
    VibeCTouchContact contact{};
    if (vibe_server_pop_touch_frame(host.server, &frame, &contact, 1) != 1) return 0;
    return contact.phase == VSP_TOUCH_PHASE_DOWN && contact.norm_x == .25f && contact.norm_y == .75f ? 1 : -1;
}

int vv_test_disconnect(VVTestHost host) { return vibe_server_kick_active_client(host.server); }
int vv_test_privacy_support(VVTestHost host, uint8_t capable) {
    if (vibe_server_set_desktop_mode(host.server, 1920, 1080, 6000) != 0) return -1;
    return vibe_server_set_virtual_display_capable(host.server, capable);
}
int vv_test_privacy_lock(VVTestHost host) { return vibe_server_is_privacy_screen_locked(host.server); }
int vv_test_report_curtain(VVTestHost host, uint8_t requested, uint8_t visible) {
    const auto session = vibe_server_active_media_session_id(host.server);
    return vibe_server_report_privacy_curtain(host.server, session, requested != 0, visible != 0);
}
void vv_test_stop(VVTestHost host) {
    if (host.server) vibe_server_stop(host.server);
    if (host.identity) vibe_identity_destroy(host.identity);
}
