// Link with Bridge/VVBridge.cpp and the live vibe-quic-core static library.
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

int main() {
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
    constexpr auto catalog = R"({"videoProfiles":[{"codec":1},{"codec":2}],"desktopOptions":16,"preferredCodec":"hevc","maxWidth":1920,"maxHeight":1080,"maxFps":60,"preferLocalCursorChannel":false,"requestMicUplink":false,"requestHdr10":false})";
    const auto client = vv_connect(third, address.c_str(), pin, 1920, 1080, 60, 30000, catalog);
    CHECK(client > 0 && vv_codec(client) == 2);
    vv_free_string(pin);
    vv_destroy_identity(third);
    VibeCReconfigureEvent format{};
    CHECK(vibe_server_pop_reconfigure_event(server, &format) == 1);
    CHECK(format.width == 1920 && format.height == 1080 && format.fps_x100 == 6000);

    const uint8_t sample[] = {0, 0, 0, 1, 0x26, 1, 2, 3};
    CHECK(vibe_server_send_video_frame_packetized(server, 0, 1, VSP_VIDEO_FLAG_KEYFRAME,
                                                  0, sample, sizeof(sample)) > 0);
    uint8_t buffer[64]{};
    VVVideoUnit unit{};
    CHECK(eventually([&] { return vv_wait_video(client) == 1; }));
    CHECK(vv_pop_video(client, buffer, 1, &unit) == VIBE_ERR_ENOSPC);
    CHECK(vv_pop_video(client, buffer, sizeof(buffer), &unit) == sizeof(sample));
    CHECK(unit.track == 0 && unit.id == 1 && unit.keyframe);
    CHECK(std::memcmp(buffer, sample, sizeof(sample)) == 0);
    vv_video_stage(client, unit.id, 1, 50);
    vv_video_stage(client, unit.id, 2, 0);

    const uint8_t opus[] = {0xf8, 0xff, 0xfe};
    CHECK(vibe_server_send_audio_spatial(server, 3, 1200, 20000, 0, 0, 0, opus, sizeof(opus)) > 0);
    uint16_t channels = 0;
    CHECK(eventually([&] { return vv_wait_audio(client) == 1; }));
    CHECK(vv_pop_audio(client, buffer, sizeof(buffer), &channels) == sizeof(opus));
    CHECK(channels == 2 && std::memcmp(buffer, opus, sizeof(opus)) == 0);

    vv_touch(client, 1, 0, VSP_TOUCH_PHASE_DOWN, .25f, .75f);
    VibeCTouchFrameInfo touch{};
    VibeCTouchContact contact{};
    CHECK(eventually([&] { return vibe_server_pop_touch_frame(server, &touch, &contact, 1) == 1; }));
    CHECK(touch.frame_seq == 1 && contact.phase == VSP_TOUCH_PHASE_DOWN);
    CHECK(contact.norm_x == .25f && contact.norm_y == .75f);
    vv_touch(client, 2, 0, VSP_TOUCH_PHASE_UP, .25f, .75f);
    VVPointer pointer{34000, 47000, 1, 120, 0, 1};
    vv_pointer(client, 1, pointer, 0, 0);
    VibeCServerInputEvent input{};
    CHECK(eventually([&] { return vibe_server_pop_input_event(server, &input) == 1; }));
    CHECK(input.dx_or_abs_x == pointer.x && input.dy_or_abs_y == pointer.y && input.button_flags == 1);
    vv_release_keys(client, 1);
    vv_repair(client);
    CHECK(vibe_server_kick_active_client(server) == 1);
    CHECK(eventually([&] { return vv_wait_video(client) == VSP_ERR_HOST_DISCONNECTED; }));
    vv_close(client);
    CHECK(vv_wait_video(client) < 0);

    const auto another = vv_identity(nullptr, nullptr);
    CHECK(another && vibe_server_set_pin(server, "003141") == 0);
    char *paired = nullptr;
    CHECK(vv_pair_pin(another, "second-pad", address.c_str(), "wait:003141", &paired) == 0);
    CHECK(paired && std::strcmp(host_key, paired) == 0);
    const auto avc = vv_connect(another, address.c_str(), paired, 1280, 720, 30, 10000,
        R"({"videoProfiles":[{"codec":1}],"desktopOptions":16,"preferredCodec":"h264","audioOutputMode":1})");
    CHECK(avc > 0 && vv_codec(avc) == 1);
    CHECK(vibe_server_audio_output_mode(server, vibe_server_active_media_session_id(server)) == 1);
    vv_close(avc);
    vv_destroy_identity(another);
    vv_free_string(paired);
    vv_free_string(host_key);
    vibe_server_stop(server);
    vibe_identity_destroy(host);
    std::puts("iPad VSP loopback passed");
}
