// Compare GPU time per changed picture. Do not equate the throughput of a
// saturated encoder with its duty at a user's actual desktop update rate.
#include "synthetic_desktop.h"
#include "desktop_patch.h"
#include "bench_loopback.h"

namespace {
  int run(Scene &scene, Loopback &net, std::string_view mode, unsigned samples, unsigned hz) {
    auto &encoder = scene.encoder;
    auto *ctx = scene.context.Get();
    video::FramePacer pacer;
    host_daemon::DesktopPatch patch;
    host_daemon::StreamViewport viewport {0, 0, width, height};
    viewport.fit(width, height);
    host_daemon::EncodedAccessUnit au;
    ctx->CopyResource(scene.snapshot.Get(), scene.images[0].Get());
    encoder.request_idr();
    if (!encoder.encode_bgra_frame(scene.frame, au) || !au.is_keyframe) return 2;
    const bool patch_mode = mode.starts_with("patch");
    if (patch_mode) {
      if (!net.publish_base(au)) return 3;
      patch.commit_base(net.serial);
      for (int i = 0; i < 150 && !vibe_server_desktop_patch_limit(net.srv, net.session); ++i) {
        std::this_thread::sleep_for(10ms);
      }
    }
    const size_t cached_bytes = au.annex_b_bytes.size();
    const unsigned span = mode == "patch_noise" ? 48U : 112U;
    std::array<std::vector<uint32_t>, 2> updates;
    if (patch_mode) {
      uint32_t rng = 27;
      for (unsigned i = 0; i < 2; ++i) {
        updates[i].resize(span * 32);
        for (unsigned y = 0; y < 32; ++y) for (unsigned x = 0; x < span; ++x) {
          rng = 1664525 * rng + 1013904223;
          const bool stroke = ((x + i) % 8 < 2 || (y + x / 8) % 13 == 0) && y > 2 && y < 26;
          const uint32_t patterned = stroke ? 0xff202020 : 0xfffafafa;
          updates[i][y*span+x] = mode == "patch_noise" ? (rng | 0xff000000U) :
            (mode == "patch_text" ? patterned : (i == 0 ? 0xff00b597 : 0xffc04022));
        }
      }
    }
    uint64_t total_bytes = 0;
    std::vector<uint32_t> durations;
    unsigned keys = 0, completed = 0, late = 0;
    ULONG64 cycles = 0, cycles_end = 0;
    QueryProcessCycleTime(GetCurrentProcess(), &cycles);
    const auto cpu = cpu_us();
    const auto start = Clock::now();
    const auto first = scene.meter.read_us();
    for (unsigned i = 1; i <= samples; ++i) {
      pacer.wait_next(hz);
      const video::FrameDeadline d {Clock::now(), hz};
      if (mode == "cached") {
        if (!net.publish_base(au)) return 4;
        total_bytes += cached_bytes;
        ++completed;
      } else {
        ctx->CopyResource(scene.snapshot.Get(), scene.images[i & 1].Get());
        if (patch_mode) {
          const D3D11_BOX box {801,601,0,801+span,633,1};
          ctx->UpdateSubresource(scene.snapshot.Get(),0,&box,updates[i&1].data(),span*4,0);
          scene.frame.changed_bounds = {801,601,801+span,633};
          patch.observe(scene.frame);
          if (!patch.prepare(scene.frame, viewport)) return 5;
          auto remaining = std::chrono::duration_cast<std::chrono::microseconds>(d.expires() - Clock::now()).count();
          const auto n = vibe_server_try_desktop_patch(net.srv, net.session, patch.base(),
              patch.geometry().data(), patch.bgra().data(), patch.bgra().size(), uint32_t(std::max<int64_t>(0, remaining)));
          if (!n) { ++late; continue; }
          total_bytes += n;
          size_t size = 0;
          while (d.admits(Clock::now()) && (size = vibe_client_pop_desktop_patch(
                  net.cli, patch.base(), net.buffer.data(), net.buffer.size())) == 0) {
            vibe_client_wait_video(net.cli, 2);
          }
          if (size && (size != 12 + patch.bgra().size() ||
              std::memcmp(net.buffer.data() + 12, patch.bgra().data(), size-12))) return 6;
          if (size) ++completed;
        } else {
          if (mode == "idr" || (mode == "repair" && i % 20 == 0)) encoder.request_idr();
          if (!encoder.encode_bgra_frame(scene.frame, au)) return 7;
          keys += au.is_keyframe;
          total_bytes += au.annex_b_bytes.size();
          ++completed;
        }
      }
      auto now = Clock::now();
      durations.push_back(d.elapsed_us(now));
      late += !d.admits(now);
    }
    const auto end = scene.meter.read_us();
    const auto cpu_end = cpu_us();
    QueryProcessCycleTime(GetCurrentProcess(), &cycles_end);
    const double seconds = std::chrono::duration<double>(Clock::now()-start).count();
    const double engine = first && end ? double(*end - *first) : -1;
    if (durations.empty()) return 8;
    std::sort(durations.begin(), durations.end());
    std::printf("%s,%u,%u,%u,%u,%u,%.3f,%.1f,%.2f,%.1f,%.3f,%.1f,%u,%u\n", mode.data(), hz, samples,
      completed, keys, late, seconds, engine/samples, engine/(seconds*10000),
      double(cpu_end-cpu)/samples, double(cycles_end-cycles)/samples/1e6, double(total_bytes)/samples, durations[durations.size()/2],
      durations[(durations.size()*95+99)/100-1]);
    std::fflush(stdout);
    return 0;
  }
}

int main(int argc, char **argv) {
  const auto n = argc > 1 ? std::clamp(std::atoi(argv[1]), 4, 1440) : 60;
  const auto fps = argc > 2 ? std::clamp(std::atoi(argv[2]), 5, 144) : 20;
  Scene scene;
  if (!scene.create()) return 77;
  Loopback link;
  if (!link.open()) return 1;
  std::puts("mode,hz,samples,outputs,idrs,late,seconds,engine_us_per_frame,codec_engine_pct,cpu_us_per_frame,cpu_mcycles_per_frame,bytes_per_frame,wall_p50_us,wall_p95_us");
  for (auto mode : {"predict", "repair", "idr", "cached", "patch", "patch_text", "patch_noise"}) {
    if (argc > 3 && std::string_view(argv[3]) != mode) continue;
    if (int rc = run(scene, link, mode, n, fps)) {
      std::fprintf(stderr, "%s failed with %d\n", mode, rc);
      return rc;
    }
  }
  return 0;
}
