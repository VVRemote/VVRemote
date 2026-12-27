// Link with Bridge/VVBridge.cpp and the live easytier-ffi / vibe-quic-core static library.
#include "../../Bridge/VVBridge.h"
#include "../../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <future>
#include <string>
#include <thread>

#define CHECK(expr) do { if (!(expr)) { std::fprintf(stderr, "%d: %s\n", __LINE__, #expr); std::abort(); } } while (0)
using namespace std::chrono_literals;

template<class Predicate>
static bool eventually(Predicate ready) {
    const auto deadline = std::chrono::steady_clock::now() + 3s;
    do {
        if (ready()) return true;
        std::this_thread::sleep_for(1ms);
    } while (std::chrono::steady_clock::now() < deadline);
    return false;
}

// Never access the OS clipboard. A manual read and a subscription must be distinguishable.
static ptrdiff_t read_clipboard(uint8_t *out, size_t capacity, int32_t automatic) {
    constexpr char text[] = "event";
    if (automatic != 1 || capacity < sizeof(text) - 1) return 0;
    std::memcpy(out, text, sizeof(text) - 1);
    return sizeof(text) - 1;
}

static int32_t write_clipboard(const uint8_t *value, size_t bytes) {
    return bytes == 5 && std::memcmp(value, "local", 5) == 0;
}

int main() {
    // Verify EasyTier v2.7.2 seed & config validator via VVBridge.
    const char *seed = vv_mesh_default_seed();
    CHECK(seed && std::strncmp(seed, "udp://", 6) == 0);
    const std::string valid_pipe = std::string(
        R"({"instance_name":"ipad-test","hostname":"iPad","network_name":"room1","network_secret":"sec1","bootstrap_peers":[")")
        + seed + R"("],"relay_peers":[],"strict_p2p_only":true})";
    CHECK(vv_mesh_validate_json(valid_pipe.c_str()) == 0);
    CHECK(vv_mesh_validate_json(R"({"instance_name":""})") < 0);

    char *host_key = nullptr;
    const auto host = vibe_identity_generate("test-host", &host_key);
    CHECK(host && host_key);
    uint16_t port = 0;
    const auto server = vibe_server_start("127.0.0.1:0", host, "test-host", &port);
    CHECK(server && port);
    const auto address = "127.0.0.1:" + std::to_string(port);
    CHECK(vibe_server_set_performance_options(server, 0x30010) == 0);

    char *saved = nullptr;
    const auto first = vv_identity(nullptr, &saved);
    CHECK(first && saved);
    auto waiting = std::async(std::launch::async, [=] {
        return vv_pair_pin(first, "test-pad", address.c_str(), "wait:123456", nullptr);
    });
    std::this_thread::sleep_for(100ms);
    vv_destroy_identity(first);
    CHECK(waiting.wait_for(3s) == std::future_status::ready && waiting.get() < 0);

    char *uri = nullptr, *pin = nullptr;
    CHECK(vibe_server_arm_enrollment_uri(server, address.c_str(), &uri) == 0 && uri);
    const auto second = vv_identity(saved, nullptr);
    CHECK(second && vv_pair_uri(second, "test-pad", uri, &pin) == 0);
    CHECK(pin && std::strcmp(host_key, pin) == 0);
    vv_free_string(uri);
    vv_destroy_identity(second);

    const auto third = vv_identity(saved, nullptr);
    CHECK(third);
    vv_free_string(saved);
    constexpr auto catalog = R"({"videoProfiles":[{"codec":1},{"codec":2},{"codec":3}],"desktopOptions":16,"preferredCodec":"hevc","maxWidth":1920,"maxHeight":1080,"maxFps":60,"preferLocalCursorChannel":true,"requestMicUplink":true,"supportsDuplexMicVm":true,"requestHdr10":false})";
    const auto client = vv_connect(third, address.c_str(), pin, 1920, 1080, 60, 30000, catalog);
    CHECK(client > 0 && vv_codec(client) == 2);
    vv_free_string(pin);
    vv_destroy_identity(third);
    VibeCReconfigureEvent format{};
    CHECK(vibe_server_pop_reconfigure_event(server, &format) == 1);
    CHECK(format.width == 1920 && format.height == 1080 && format.fps_x100 == 6000);

    VVLiveStats stats{};
    CHECK(vv_live_stats(client, &stats) == 0);
    CHECK(stats.route_cost == 0 && stats.performance_plan != 0);
    CHECK(!stats.has_delivery);
    CHECK(vv_set_observability(client, 1, 1) == 0);
    const uint8_t sample[] = {0, 0, 0, 1, 0x26, 1, 2, 3};
    CHECK(vibe_server_send_video_frame_packetized_ex(server, 0, 1, VSP_VIDEO_FLAG_KEYFRAME,
        0, 0, 0, 0, 1100, 350, 2400, 180, sample, sizeof(sample)) > 0);
    uint8_t buffer[64]{};
    VVVideoUnit unit{};
    CHECK(eventually([&] { return vv_wait_video(client) == 1; }));
    CHECK(vv_pop_video(client, buffer, 1, &unit) == VIBE_ERR_ENOSPC);
    CHECK(vv_pop_video(client, buffer, sizeof(buffer), &unit) == sizeof(sample));
    CHECK(unit.track == 0 && unit.id == 1 && unit.keyframe);
    CHECK(std::memcmp(buffer, sample, sizeof(sample)) == 0);
    std::this_thread::sleep_for(1ms);  // Simulate nonzero decoder work.
    vv_video_stage(client, unit.id, 1, 50);
    vv_video_stage(client, unit.id, 2, 0);

    CHECK(eventually([&] { return vv_live_stats(client, &stats) == 0 && stats.has_delivery; }));
    CHECK(stats.frame_id == unit.id && stats.host_capture_us == 1100);
    CHECK(stats.host_encode_us == 2750 && stats.observed_frames == 1);
    CHECK(vv_set_observability(client, 0, 0) == 0);
    CHECK(vv_live_stats(client, &stats) == 0 && !stats.has_delivery);

    // With telemetry off, only a matched decoder output can acknowledge
    // the new anchor. A late output from the previous picture cannot.
    const auto session = vibe_server_active_media_session_id(server);
    CHECK(session != 0);
    std::this_thread::sleep_for(50ms);  // Next feedback interval.
    CHECK(vibe_server_send_video_frame_packetized_ex(server, 0, 2, VSP_VIDEO_FLAG_KEYFRAME,
        0, 0, 0, 0, 0, 0, 0, 0, sample, sizeof(sample)) > 0);
    CHECK(eventually([&] { return vv_wait_video(client) == 1; }));
    CHECK(vv_pop_video(client, buffer, sizeof(buffer), &unit) == sizeof(sample));
    CHECK(unit.track == 0 && unit.id == 2 && unit.keyframe);
    vv_video_stage(client, 1, 1, 50);
    CHECK(vibe_server_peer_received_anchor(server, session, unit.id) == 0);
    vv_video_stage(client, unit.id, 1, 50);
    CHECK(eventually([&] { return vibe_server_peer_received_anchor(server, session, unit.id) == 1; }));
    vv_video_stage(client, unit.id, 2, 0);

    const uint8_t opus[] = {0xf8, 0xff, 0xfe};
    CHECK(vibe_server_send_audio_spatial(server, 3, 1200, 20000, 0, 0, 0, opus, sizeof(opus)) > 0);
    uint16_t channels = 0;
    CHECK(eventually([&] { return vv_wait_audio(client) == 1; }));
    CHECK(vv_pop_audio(client, buffer, sizeof(buffer), &channels) == sizeof(opus));
    CHECK(channels == 2 && std::memcmp(buffer, opus, sizeof(opus)) == 0);

    // Multi-contact Apple Pencil stylus frame with pressure & tilt.
    VVTouchPoint pen{};
    pen.id = 0;
    pen.tool = VSP_TOUCH_TOOL_PEN_STYLUS;
    pen.phase = VSP_TOUCH_PHASE_DOWN;
    pen.x = .25f;
    pen.y = .75f;
    pen.pressure = .82f;
    pen.tilt_x_deg = -18;
    pen.tilt_y_deg = 24;
    VVTouchPoint oversized[VSP_MAX_TOUCH_CONTACTS_PER_FRAME + 1]{};
    for (uint32_t i = 0; i <= VSP_MAX_TOUCH_CONTACTS_PER_FRAME; ++i) {
        oversized[i] = pen;
        oversized[i].id = i;
    }
    CHECK(vv_touch_contacts(client, 1, 1000, oversized, VSP_MAX_TOUCH_CONTACTS_PER_FRAME + 1) == VIBE_ERR_EINVAL);
    CHECK(vv_touch_contacts(client, 1, 1000, &pen, 1) == 0);
    VibeCTouchFrameInfo touch{};
    VibeCTouchContact contact{};
    CHECK(eventually([&] { return vibe_server_pop_touch_frame(server, &touch, &contact, 1) == 1; }));
    CHECK(touch.frame_seq == 1 && contact.phase == VSP_TOUCH_PHASE_DOWN);
    CHECK(contact.norm_x == .25f && contact.norm_y == .75f);
    CHECK(contact.tool_type == VSP_TOUCH_TOOL_PEN_STYLUS);
    CHECK(contact.tilt_x_deg == -18 && contact.tilt_y_deg == 24);
    pen.phase = VSP_TOUCH_PHASE_UP;
    pen.pressure = 0.f;
    CHECK(vv_touch_contacts(client, 2, 1100, &pen, 1) == 0);
    CHECK(eventually([&] { return vibe_server_pop_touch_frame(server, &touch, &contact, 1) == 1; }));
    CHECK(contact.tool_type == VSP_TOUCH_TOOL_PEN_STYLUS && contact.phase == VSP_TOUCH_PHASE_UP);
    vv_touch(client, 3, 0, VSP_TOUCH_PHASE_DOWN, .25f, .75f);
    CHECK(eventually([&] { return vibe_server_pop_touch_frame(server, &touch, &contact, 1) == 1; }));
    CHECK(contact.tool_type == VSP_TOUCH_TOOL_FINGER && contact.pressure == 1.f);
    vv_touch(client, 4, 0, VSP_TOUCH_PHASE_UP, .25f, .75f);

    // Gamepad state and "VM" 164-byte G.711 mu-law mic uplink (480 samples = 0x01E0 LE).
    CHECK(vv_gamepad(client, 1, 1, 0x1000, 64, 192, -1200, 3400, 0, 0) == 0);
    VibeCServerGamepadEvent pad{};
    CHECK(eventually([&] { return vibe_server_pop_gamepad_event(server, &pad) == 1; }));
    CHECK(pad.controller_id == 1 && pad.button_flags == 0x1000 && pad.lt == 64 && pad.rt == 192);

    CHECK(vv_mic_active(client) == 1);
    uint8_t vm[164]{};
    vm[0] = 'V';
    vm[1] = 'M';
    vm[2] = 0xE0;
    vm[3] = 0x01;
    std::memset(vm + 4, 0xFF, 160);
    CHECK(vv_send_mic_vm(client, 7, 1, 0, vm, sizeof(vm)) == 0);
    VibeCUplinkMicInfo mic_info{};
    uint8_t mic_out[256]{};
    CHECK(eventually([&] { return vibe_server_pop_uplink_mic(server, &mic_info, mic_out, sizeof(mic_out)) == 1; }));
    CHECK(mic_info.mic_seq == 7 && mic_info.opus_len == 164 && (mic_info.flags & VSP_MIC_FLAG_CODEC_G711_VM) != 0);

    // Local cursor shape + position transport with blocking wait.
    CHECK(vv_set_cursor_mode(client, 1) == 0);
    CHECK(eventually([&] { return vibe_server_cursor_mode(server, session) == 1; }));
    CHECK(vv_wait_cursor(client, 30) == 0);
    const int32_t cursor_meta[11] = {0, static_cast<int32_t>(VSP_CURSOR_KIND_CUSTOM_RGBA), 1, 1, 1, 2, 2, 0x1234, 0, 16384, 32768};
    const uint8_t cursor_rgba[16] = {255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255};
    auto cursor_wait = std::async(std::launch::async, [=] { return vv_wait_cursor(client, 250); });
    std::this_thread::sleep_for(10ms);
    CHECK(vibe_server_cursor_event(server, session, cursor_meta, cursor_rgba, sizeof(cursor_rgba)) == 0);
    CHECK(cursor_wait.wait_for(3s) == std::future_status::ready && cursor_wait.get() == 1);
    VVCursorPacket rx_cursor{};
    uint8_t rx_rgba[64]{};
    CHECK(vv_take_cursor(client, &rx_cursor, rx_rgba, sizeof(rx_rgba)) == 16);
    CHECK(rx_cursor.width == 2 && rx_cursor.height == 2 && rx_cursor.x16 == 16384 && rx_cursor.y16 == 32768);
    CHECK(std::memcmp(rx_rgba, cursor_rgba, 16) == 0);
    CHECK(vv_wait_cursor(client, 20) == 0);

    CHECK(vibe_server_bind_clipboard_io(server, read_clipboard, write_clipboard) == 0);
    CHECK(vv_clipboard_subscribe(client, 1) == 0);
    CHECK(vibe_server_clipboard_changed(server) == 1);
    auto received = std::async(std::launch::async, [=] { return vv_poll_clipboard(client); });
    CHECK(received.wait_for(3s) == std::future_status::ready);
    char *event = received.get();
    CHECK(event && std::strcmp(event, "event") == 0);
    vv_free_string(event);
    CHECK(vv_send_clipboard(client, "local") == 0);
    auto blocked = std::async(std::launch::async, [=] { return vv_poll_clipboard(client); });
    CHECK(vv_clipboard_subscribe(client, 0) == 0);
    CHECK(blocked.wait_for(3s) == std::future_status::ready && !blocked.get());

    VVPointer pointer{34000, 47000, 1, 120, 0, 1};
    vv_pointer(client, 1, pointer, 0, 0);
    VibeCServerInputEvent input{};
    CHECK(eventually([&] { return vibe_server_pop_input_event(server, &input) == 1; }));
    CHECK(input.dx_or_abs_x == pointer.x && input.dy_or_abs_y == pointer.y && input.button_flags == 1);
    vv_release_keys(client, 1);
    VibeCKeyStateSync released{};
    CHECK(eventually([&] { return vibe_server_pop_key_sync(server, &released, nullptr, 0) == 1; }));
    CHECK(released.sync_seq == 1 && released.all_keys_up == 1);
    vv_repair(client);
    VibeCAbrDecision recovery{};
    CHECK(eventually([&] { return vibe_server_poll_abr_decision(server, &recovery) == 0 && recovery.recovery_kind != 0; }));
    CHECK(vibe_server_kick_active_client(server) == 1);
    CHECK(eventually([&] { return vv_wait_video(client) == VSP_ERR_HOST_DISCONNECTED; }));
    vv_close(client);
    CHECK(vv_wait_video(client) < 0);
    CHECK(vv_wait_cursor(client, 250) == -1);

    const auto another = vv_identity(nullptr, nullptr);
    CHECK(another && vibe_server_set_pin(server, "003141") == 0);
    char *paired = nullptr;
    CHECK(vv_pair_pin(another, "second-pad", address.c_str(), "wait:003141", &paired) == 0);
    CHECK(paired && std::strcmp(host_key, paired) == 0);
    const auto avc = vv_connect(another, address.c_str(), paired, 1280, 720, 30, 10000,
        R"({"videoProfiles":[{"codec":1}],"desktopOptions":16,"preferredCodec":"h264","audioOutputMode":1})");
    CHECK(avc > 0 && vv_codec(avc) == 1);
    CHECK(vv_notify_handover(avc, 1, 1, nullptr) == 0);
    CHECK(vibe_server_audio_output_mode(server, vibe_server_active_media_session_id(server)) == 1);
    vv_drop_abrupt(avc);
    CHECK(vv_wait_video(avc) < 0);
    CHECK(vv_wait_cursor(avc, 250) == -1);
    const auto recovered = vv_connect(another, address.c_str(), paired, 1280, 720, 30, 10000,
        R"({"videoProfiles":[{"codec":1}],"desktopOptions":16,"preferredCodec":"h264","audioOutputMode":1})");
    CHECK(recovered > 0 && vv_codec(recovered) == 1);
    vv_close(recovered);
    vv_destroy_identity(another);
    vv_free_string(paired);
    vv_free_string(host_key);
    vibe_server_stop(server);
    vibe_identity_destroy(host);
    std::puts("iPad VSP loopback passed");
}
