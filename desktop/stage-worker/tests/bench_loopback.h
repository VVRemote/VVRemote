#pragma once
#include "synthetic_desktop.h"
#include "performance_features.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include <cstring>

namespace {
  struct Loopback {
    char *host_key = nullptr, *viewer_key = nullptr;
    uint64_t host = 0, viewer = 0, srv = 0, cli = 0, session = 0;
    uint32_t serial = 0;
    std::vector<uint8_t> buffer = std::vector<uint8_t>(4 * 1024 * 1024);

    ~Loopback() {
      if (cli) vibe_client_close(cli);
      if (srv) vibe_server_stop(srv);
      if (host) vibe_identity_destroy(host);
      if (viewer) vibe_identity_destroy(viewer);
      if (host_key) vibe_free_string(host_key);
      if (viewer_key) vibe_free_string(viewer_key);
    }

    bool open(uint32_t options = 0, uint32_t codec = 1, bool custom = false, uint32_t kbps = rate) {
      const auto offered = options | ((1u | (1u << (codec - 1))) << 16);
      host = vibe_identity_generate("test-host", &host_key);
      viewer = vibe_identity_generate("test-client", &viewer_key);
      uint16_t port = 0;
      srv = vibe_server_start("127.0.0.1:0", host, "GPU test", &port);
      if (!srv || !viewer || !port) return false;
      if (vibe_server_authorize_ed25519(srv, viewer_key, VSP_PERM_ALL_DEFAULT) < 0 ||
          vibe_server_set_avc_sdr_only(srv) < 0 || vibe_server_set_performance_options(srv, offered) < 0 ||
          vibe_server_enable_desktop_patches(srv, 1) < 0)
        return false;
      const auto endpoint = "127.0.0.1:" + std::to_string(port);
      const std::string caps =
          R"({"maxWidth":4096,"maxHeight":4096,"maxFps":240,"videoProfiles":[{"codec":1,"bitDepth":8})" +
          (codec == 1 ? std::string() : R"(,{"codec":)" + std::to_string(codec) + R"(,"bitDepth":8})") +
          R"(],"supportsDesktopPatches":true,"desktopOptions":)" + std::to_string(options) +
          R"(,"preferredDesktopCodec":)" + std::to_string(codec) +
          R"(,"experimentRequests":)" + std::to_string(custom ? 0u : options & 255u) + "}";
      uint32_t initial = 0;
      cli =
          vibe_client_connect_and_launch_with_catalog(endpoint.c_str(), viewer, host_key, 1, width, height,
                                                      requested * 100, kbps, caps.c_str(), &initial);
      const auto plan = vibe_client_performance_plan(cli);
      // A zero saved experiment mask still negotiates the selected codec.
      const auto requested = custom ? (options & video::experiment::codec_auto) : options;
      if (!cli || (plan & options) != requested || ((plan >> 8) & 255) != codec) return false;
      session = vibe_server_active_media_session_id(srv);
      for (int i = 0; i < 100 && !vibe_server_desktop_patch_limit(srv, session); ++i) {
        std::this_thread::sleep_for(20ms);
      }
      return vibe_server_desktop_patch_limit(srv, session) != 0;
    }

    bool publish_base(const host_daemon::EncodedAccessUnit &au) {
      const auto start = Clock::now();
      const auto sent = vibe_server_send_video_frame_packetized(
          srv, 0, ++serial, VSP_VIDEO_FLAG_KEYFRAME, 0, au.annex_b_bytes.data(), au.annex_b_bytes.size());
      if (sent < 1) {
        std::fprintf(stderr, "base not queued bytes=%zu rc=%d\n", au.annex_b_bytes.size(), sent);
        return false;
      }
      for (int i = 0; i < 300; ++i) {
        uint32_t frame_id = 0;
        auto len = vibe_client_pop_video_frame(cli, nullptr, &frame_id, nullptr, nullptr, buffer.data(),
                                               buffer.size());
        if (len > 0) {
          bool ok = serial == frame_id && size_t(len) == au.annex_b_bytes.size() &&
                    std::memcmp(buffer.data(), au.annex_b_bytes.data(), size_t(len)) == 0;
          if (!ok || std::getenv("VIBE_BENCH_TRACE"))
            std::fprintf(stderr, "base delivered id=%u bytes=%zu got=%lld time=%.1fms\n", frame_id,
                         au.annex_b_bytes.size(), (long long)len,
                         std::chrono::duration<double, std::milli>(Clock::now() - start).count());
          return ok;
        }
        vibe_client_wait_video(cli, 2);
      }
      std::fprintf(stderr, "base missing id=%u bytes=%zu time=%.1fms\n", serial, au.annex_b_bytes.size(),
                   std::chrono::duration<double, std::milli>(Clock::now() - start).count());
      return false;
    }
  };
} // namespace
