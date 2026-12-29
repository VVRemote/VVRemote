// Link with Bridge/VVBridge.cpp and the live easytier-ffi / vibe-quic-core static library.
#include "../../Bridge/VVBridge.h"
#include "../../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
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
    const char *text = automatic ? "event" : "manual";
    const auto bytes = std::strlen(text);
    if (capacity < bytes) return 0;
    std::memcpy(out, text, bytes);
    return static_cast<ptrdiff_t>(bytes);
}

static int32_t write_clipboard(const uint8_t *value, size_t bytes) {
    return bytes == 5 && std::memcmp(value, "local", 5) == 0;
}

static std::string take_string(char *ptr) {
    CHECK(ptr);
    const std::string result(ptr);
    vv_free_string(ptr);
    return result;
}

static void check_paired_files(uint64_t handle, int32_t streaming) {
    namespace fs = std::filesystem;
    const auto folder = fs::temp_directory_path() /
        ("vv-files-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    CHECK(fs::create_directory(folder));
    const auto utf8 = folder.generic_u8string();
    std::string base(utf8.begin(), utf8.end());
    CHECK(handle != 0);
    CHECK(vv_file_mkdir(handle, streaming, base.c_str(), "selected") == 0);
    base += "/selected";
    const auto spec = R"({"base_dir":")" + base +
        R"(","rel_path":"sample.txt","fp_hex":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"})";
    uint8_t bytes[]{1, 2, 3, 4, 5};
    auto open = [&](const char *expected) {
        char *meta = nullptr;
        const auto stream = vv_file_open(handle, streaming, 1, spec.c_str(), sizeof(bytes), nullptr, &meta);
        CHECK(stream > 0 && take_string(meta).find(expected) != std::string::npos);
        return static_cast<uint64_t>(stream);
    };
    const auto first = open(R"("accepted_offset":0)");
    CHECK(vv_file_io(first, bytes, 2) == 2);
    CHECK(!vv_file_end(first, 0, 0)); // Pause keeps the first two bytes.
    CHECK(vv_file_io(first, bytes, 1) < 0);
    const auto resumed = open(R"("accepted_offset":2)");
    CHECK(vv_file_io(resumed, bytes + 2, 3) == 3);
    CHECK(!take_string(vv_file_end(resumed, 1, 0)).empty());
    const auto cancelled = open(R"("accepted_offset":0)");
    CHECK(vv_file_io(cancelled, bytes, 1) == 1);
    CHECK(!vv_file_end(cancelled, 0, 1)); // Abort must leave the committed copy untouched.
    CHECK(take_string(vv_file_list_json(handle, streaming, base.c_str())).find("sample.txt") != std::string::npos);
    CHECK(take_string(vv_file_walk_json(handle, streaming, base.c_str())).find("selected/sample.txt") != std::string::npos);
    const auto download = R"({"path":")" + base + R"(/sample.txt","resume_offset":0})";
    char *meta = nullptr;
    const auto incoming = vv_file_open(handle, streaming, 0, download.c_str(), 0, nullptr, &meta);
    CHECK(incoming > 0);
    const auto info = take_string(meta);
    CHECK(info.find(R"("total_bytes":5)") != std::string::npos);
    constexpr char prefix[] = R"("fp_hex":")";
    const auto offset = info.find(prefix);
    CHECK(offset != std::string::npos);
    const auto fingerprint = info.substr(offset + sizeof(prefix) - 1, 64);
    uint8_t out[sizeof(bytes)]{};
    CHECK(vv_file_io(incoming, out, 2) == 2);
    CHECK(!vv_file_end(incoming, 0, 0));
    const auto request = R"({"path":")" + base + R"(/sample.txt","resume_offset":2})";
    meta = nullptr;
    const auto rest = vv_file_open(handle, streaming, 0, request.c_str(), 5, fingerprint.c_str(), &meta);
    CHECK(rest > 0 && take_string(meta).find(R"("effective_offset":2)") != std::string::npos);
    CHECK(vv_file_io(rest, out + 2, 3) == 3);
    CHECK(std::memcmp(bytes, out, sizeof(bytes)) == 0);
    CHECK(vv_file_io(rest, out, sizeof(out)) == 0);
    CHECK(take_string(vv_file_end(rest, 1, 0)) == "ok");
    if (!streaming) {
        vv_file_close(handle);
        CHECK(!vv_file_list_json(handle, streaming, base.c_str()));
    }
    CHECK(fs::remove(folder / "selected" / "sample.txt"));
    CHECK(fs::remove(folder / "selected"));
    CHECK(fs::remove(folder));
}

static void check_desktop_patch(uint64_t server, uint64_t session, uint64_t client, uint32_t base) {
    CHECK((vv_performance_plan(client) & 0x68) == 0x68);
    CHECK(eventually([&] { return vibe_server_desktop_patch_limit(server, session) >= 128; }));
    // One revealed pixel followed by a move. Explicit little-endian descriptor bytes.
    const uint8_t data[] = {
        1,0, 1,0, 0,0, 0,0, 64,0, 64,0,
        0,0, 0,0, 0,64, 0,64, 0,64, 0,0, 0,128, 0,64,
        11,22,33,255
    };
    const uint16_t geometry[] = {0, 1, 1, 0, sizeof(data), 0};
    CHECK(vibe_server_try_desktop_patch(server, session, base, geometry, data, sizeof(data), 50000) > 0);
    uint8_t out[256 * 1024]{};
    uint32_t serial = 0;
    CHECK(eventually([&] { return vv_wait_video(client) == 1; }));
    CHECK(vv_pop_desktop_patch(client, base - 1, out, sizeof(out), &serial) == 0);
    CHECK(vv_pop_desktop_patch(client, base, out, 64, &serial) == 0);
    CHECK(vv_pop_desktop_patch(client, base, out, sizeof(out), &serial) == sizeof(data) + sizeof(geometry));
    CHECK(serial && std::memcmp(out, geometry, sizeof(geometry)) == 0);
    CHECK(std::memcmp(out + sizeof(geometry), data, sizeof(data)) == 0);
    CHECK(vibe_server_patch_presented(server, session, base) == 0);
    CHECK(vv_patch_presented(client, base, 0) == 0);
    CHECK(vv_patch_presented(client, base, serial) == 1);
    CHECK(eventually([&] { return vibe_server_patch_presented(server, session, base) == 1; }));
    CHECK(vv_pop_desktop_patch(client, base, out, sizeof(out), &serial) == 0);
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
    CHECK(vibe_server_set_performance_options(server, 0x30078) == 0);
    CHECK(vibe_server_enable_desktop_patches(server, 1) == 0);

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
    constexpr auto catalog = R"({"videoProfiles":[{"codec":1},{"codec":2},{"codec":3}],"supportsDesktopPatches":true,
        "desktopOptions":248,"experimentRequests":104,"preferredCodec":"hevc","maxWidth":1920,"maxHeight":1080,
        "maxFps":60,"preferLocalCursorChannel":true,"requestMicUplink":true,"supportsDuplexMicVm":true,"requestHdr10":false,
        "lanProfile":{"width":1920,"height":1080,"fpsX100":6000,"bitrateKbps":30000},
        "p2pProfile":{"width":1280,"height":720,"fpsX100":3000,"bitrateKbps":15000}})";
    // The authenticated route overrides the fallback size, rate and ceiling.
    const auto client = vv_connect(third, address.c_str(), pin, 1280, 720, 30, 15000, catalog);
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
    CHECK(!vv_network_debug_json(client, 0));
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
    CHECK(eventually([&] {
        auto *pair = vv_network_debug_json(client, 0);
        if (!pair) return false;
        const bool paired_sample = std::strstr(pair, "\"host\":{") && std::strstr(pair, "\"controller\":{");
        CHECK(!std::strstr(pair, "127.0.0.1"));
        vv_free_string(pair);
        return paired_sample;
    }));
    CHECK(vv_set_observability(client, 0, 0) == 0);
    CHECK(vv_live_stats(client, &stats) == 0 && !stats.has_delivery);
    CHECK(eventually([&] {
        auto *pair = vv_network_debug_json(client, 0);
        if (!pair) return true;
        vv_free_string(pair);
        return false;
    }));
    auto *history = vv_network_debug_json(client, 1);
    CHECK(history && std::strstr(history, "\"sample\":"));
    vv_free_string(history);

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
    check_desktop_patch(server, session, client, unit.id);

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
    constexpr uint8_t features = VSP_GAMEPAD_RUMBLE | VSP_GAMEPAD_ACCEL | VSP_GAMEPAD_GYRO;
    CHECK(vv_gamepad_capabilities(client, 1, features) == 0);
    CHECK(vv_gamepad(client, 1, 1, 0x1000, 64, 192, -1200, 3400, 0, 0) == 0);
    VibeCServerGamepadEvent pad{};
    CHECK(eventually([&] { return vibe_server_pop_gamepad_event(server, &pad) == 1; }));
    CHECK(pad.controller_id == 1 && pad.button_flags == 0x1000 && pad.lt == 64 && pad.rt == 192);
    CHECK(pad.reserved == features && vv_gamepad_allowed(client, 1) == 0);
    CHECK(vv_gamepad_motion(client, 1, VSP_GAMEPAD_MOTION_ACCEL, 10000, 0.f, 9.8f, 0.f) != 0);
    CHECK(vibe_server_set_gamepad_capabilities(server, session, 1, features) == 0);
    CHECK(eventually([&] { return vv_gamepad_allowed(client, 1) == features; }));
    CHECK(vv_gamepad_allowed(client, 0) == 0);
    VibeCGamepadMotion motion{};
    for (const auto kind : {VSP_GAMEPAD_MOTION_ACCEL, VSP_GAMEPAD_MOTION_GYRO}) {
        CHECK(vv_gamepad_motion(client, 1, kind, 20000, -1.5f, 2.25f, 0.5f) == 0);
        CHECK(eventually([&] { return vibe_server_pop_gamepad_motion(server, session, &motion) == 1; }));
        CHECK(motion.controller_id == 1 && motion.kind == kind && motion.timestamp_us == 20000);
        CHECK(motion.x == -1.5f && motion.y == 2.25f && motion.z == 0.5f);
    }
    VVGamepadRumble rumble{};
    CHECK(vibe_server_send_gamepad_rumble(server, session, 1, 0xFE12, 0xBCDE, 400) == 0);
    CHECK(eventually([&] { return vv_gamepad_rumble(client, &rumble) == 1; }));
    CHECK(rumble.controller_id == 1 && rumble.low == 0xFE12 && rumble.high == 0xBCDE);
    CHECK(rumble.duration_ms > 0 && rumble.duration_ms <= 400);
    CHECK(vibe_server_send_gamepad_rumble(server, session, 1, 0, 0, 0) == 0);
    CHECK(eventually([&] { return vv_gamepad_rumble(client, &rumble) == 1; }));
    CHECK(rumble.low == 0 && rumble.high == 0 && rumble.duration_ms == 0);
    CHECK(vv_gamepad_capabilities(client, 1, 0) == 0);
    CHECK(vv_gamepad_allowed(client, 1) == 0);
    CHECK(vv_gamepad_motion(client, 1, VSP_GAMEPAD_MOTION_GYRO, 30000, 0.f, 0.f, 0.f) != 0);
    CHECK(vv_gamepad_capabilities(client, 1, VSP_GAMEPAD_REMOVED) == 0);
    CHECK(vv_gamepad(client, 1, 2, 0, 0, 0, 0, 0, 0, 0) == 0);
    CHECK(eventually([&] { return vibe_server_pop_gamepad_event(server, &pad) == 1; }));
    CHECK(pad.controller_id == 1 && pad.reserved == VSP_GAMEPAD_REMOVED && pad.button_flags == 0);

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
    auto cursor_wait = std::async(std::launch::async, [=] { return vv_wait_cursor(client, 1000); });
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
    auto *manual = vv_read_clipboard(client);
    CHECK(manual && std::strcmp(manual, "manual") == 0);
    vv_free_string(manual);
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
    CHECK(vv_reconfigure_x100(client, 1280, 720, 5994, vv_codec(client), 0, 0, 15000) >= 0);
    CHECK(eventually([&] { return vibe_server_pop_reconfigure_event(server, &format) == 1
        && format.width == 1280 && format.height == 720 && format.fps_x100 == 5994; }));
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
    check_paired_files(vv_file_connect(another, address.c_str(), paired), 0);
    const auto avc = vv_connect(another, address.c_str(), paired, 1280, 720, 30, 10000,
        R"({"videoProfiles":[{"codec":1}],"desktopOptions":16,"preferredCodec":"h264","audioOutputMode":1})");
    CHECK(avc > 0 && vv_codec(avc) == 1);
    // One-shot paired actions use their own ALPN without acquiring the media session.
    const auto owner = vibe_server_active_media_session_id(server);
    CHECK(owner != 0);
    check_paired_files(avc, 1);
    const auto paths = "[\"" + address + "\"]";
    CHECK(vv_prefer_stream_candidate(another, paths.c_str(), paired) == 0);
    const auto browser = vv_file_connect_any(another, paths.c_str(), paired);
    CHECK(browser > 0 && vv_file_state(browser) == 1);
    for (int i = 0; i < 5; ++i) {
        CHECK(take_string(vv_file_list_json(browser, 0, "")).find("\"roots\"") != std::string::npos);
    }
    vv_file_close(browser);
    CHECK(vv_file_state(browser) == 0);
    CHECK(vibe_server_active_media_session_id(server) == owner);
    // Invalid clients cannot fetch a file through either version of the API.
    CHECK(!vibe_client_download_item_json(0, "x", 0, ""));
    char *one_shot = nullptr;
    CHECK(vv_clipboard_once(another, address.c_str(), paired, "local", &one_shot) == 0 && !one_shot);
    CHECK(vv_clipboard_once(another, address.c_str(), paired, nullptr, &one_shot) == 0);
    CHECK(one_shot && std::strcmp(one_shot, "manual") == 0);
    vv_free_string(one_shot);
    CHECK(vibe_server_active_media_session_id(server) == owner);
    CHECK(vv_notify_handover(avc, 1, 1, nullptr) == 0);
    CHECK(vibe_server_audio_output_mode(server, vibe_server_active_media_session_id(server)) == 1);
    vv_drop_abrupt(avc);
    CHECK(vv_wait_video(avc) < 0);
    CHECK(vv_wait_cursor(avc, 250) == -1);
    const auto recovered = vv_connect(another, address.c_str(), paired, 1280, 720, 30, 10000,
        R"({"videoProfiles":[{"codec":1}],"desktopOptions":16,"preferredCodec":"h264","audioOutputMode":1})");
    CHECK(recovered > 0 && vv_codec(recovered) == 1);
    CHECK(!vv_network_debug_json(recovered, 0));
    vv_close(recovered);
    vv_destroy_identity(another);
    vv_free_string(paired);
    vv_free_string(host_key);
    vibe_server_stop(server);
    vibe_identity_destroy(host);
    std::puts("iPad VSP loopback passed");
}
