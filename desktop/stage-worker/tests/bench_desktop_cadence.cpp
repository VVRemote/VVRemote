// Opt-in RX / TX timing benchmark. Only synthetic textures enter the encoder.
// Build with -DVIBE_BUILD_MEDIA_BENCHMARKS=ON and run bench_desktop_cadence [seconds].
#include "synthetic_desktop.h"

namespace {
  int run(Scene &scene, std::string_view name, int seconds) {
    auto *last = scene.snapshot.Get();
    auto *ctx = scene.context.Get();
    auto &encoder = scene.encoder;
    video::FramePacer pacer;
    video::DesktopCadence cadence;
    video::FrameBudget budget(requested);
    host_daemon::D3D11Damage damage;
    host_daemon::EncodedAccessUnit au;
    ctx->CopyResource(last, scene.images[0].Get());
    (void) damage.classify(scene.device.Get(), ctx, scene.images[0].Get(), last, 1000);
    // Warm up conversion and both GPU and codec queues before collecting samples.
    for (int i = 0; i < 12; ++i) {
      if (i == 11) encoder.request_idr();
      encoder.encode_bgra_frame(scene.frame, au);
    }
    if (!au.is_keyframe) return 2;
    using Action = video::DesktopCadence::Action;
    cadence.submitted_video(Clock::now(), Action::Refresh, au.annex_b_bytes.size());
    cadence.confirm_detail();
    std::vector<uint32_t> work;
    work.reserve(seconds * requested);
    unsigned inputs = 0, outputs = 0, idrs = 0;
    uint64_t bytes = 0;
    bool force = false;
    const auto start_us = scene.meter.read_us();
    (void)scene.meter.delta_us();
    const auto cpu = cpu_us();
    const auto begin = Clock::now();
    const bool unchanged = name == "idle" || name == "repaint" || name == "repaint_local";
    const bool local = name == "local" || name == "repaint_local";
    while (Clock::now() - begin < std::chrono::seconds(seconds)) {
      pacer.wait_next(budget.take_wake_rate(force), cadence.idle() && !force);
      const auto deadline = budget.begin(Clock::now(), force);
      ++inputs;
      const unsigned which = name == "motion" ? (inputs % 2 + 2) :
        (unchanged ? 0 : inputs % 2);
      auto *current = scene.images[which].Get();
      host_daemon::DesktopRect bounds = local ? host_daemon::DesktopRect {801, 601, 913, 633}
                                              : host_daemon::DesktopRect {0, 0, width, height};
      const unsigned change = name == "idle" ? 0 : damage.classify(
        scene.device.Get(), ctx, current, last, local ? 1 : 1000, &bounds);
      if (change && !bounds.empty() && uint64_t(bounds.width()) * bounds.height() < uint64_t(width) * height / 2) {
        D3D11_BOX box {bounds.left, bounds.top, 0, bounds.right, bounds.bottom, 1};
        ctx->CopySubresourceRegion(last, 0, bounds.left, bounds.top, 0, current, 0, &box);
      } else if (change) {
        ctx->CopyResource(last, current);
      }
      const auto action = cadence.select(deadline.start, change, force);
      if (action == Action::Unchanged || action == Action::Coalesce) continue;
      if (action == Action::Refresh) encoder.request_idr();
      const auto before = Clock::now();
      if (!deadline.admits(before)) {
        budget.observe(deadline, before);
        continue;
      }
      const bool ok = encoder.encode_bgra_frame(scene.frame, au);
      const auto end = Clock::now();
      if (!ok) return 3;
      ++outputs;
      work.push_back(deadline.elapsed_us(end));
      force = !budget.can_send_video(deadline, end, pacer.next_slot(deadline.fps));
      cadence.encoded(deadline.start, scene.meter.delta_us(), au.encode_dur_us);
      budget.observe_video(deadline, before, end, au.is_keyframe, !force, cadence.motion());
      if (!force) {
        bytes += au.annex_b_bytes.size();
        idrs += au.is_keyframe;
        cadence.submitted_video(deadline.start, action, au.annex_b_bytes.size(), au.is_keyframe);
      }
    }
    const double duration = std::chrono::duration<double>(Clock::now() - begin).count();
    const auto end_us = scene.meter.read_us();
    const double busy = start_us && end_us ? (*end_us - *start_us) / (duration * 10000.) : -1;
    const double cpu_pct = (cpu_us() - cpu) / (duration * 10000.);
    auto stats = budget.metrics();
    std::sort(work.begin(), work.end());
    const auto pct = [&](size_t p) { return work.empty() ? 0U : work[(work.size() * p + 99) / 100 - 1]; };
    const auto delivered = stats.admitted + stats.video_saved_in_slot;
    std::printf("%s,%.3f,%u,%u,%llu,%.2f,%u,%u,%u,%u,%.3f,%.3f,%.3f,%u,%llu,%llu\n", name.data(), duration,
      inputs, outputs, static_cast<unsigned long long>(stats.admitted), delivered / duration,
      stats.active_fps, idrs, pct(50), pct(95), busy, cpu_pct, bytes * 8 / duration / 1e6,
      stats.peak_accepted_permille, static_cast<unsigned long long>(stats.missed),
      static_cast<unsigned long long>(stats.video_saved_in_slot));
    std::fflush(stdout);
    if (stats.peak_accepted_permille > 800) return 4;
    if (unchanged && outputs != 0) return 5;
    if (!unchanged && stats.admitted == 0) return 6;
    if (name == "motion" && (outputs < inputs * 3 / 4 || cadence.coalesced() != 0)) return 7;
    return 0;
  }
}

int main(int argc, char **argv) {
  const int seconds = argc > 1 ? std::clamp(std::atoi(argv[1]), 1, 120) : 5;
  Scene scene;
  if (!scene.create()) return 77;
  std::fprintf(stderr, "Synthetic %ux%u %u Hz, %u kbps, %s\n", width, height, requested, rate,
               scene.encoder.active_encoder_name().c_str());
  std::puts("scene,seconds,ticks,encodes,admitted,delivered_fps,exit_fps_cap,idrs,p50_us,p95_us,video_engine_pct,cpu_one_core_pct,mbps,max_admitted_permille,missed,saved_in_slot");
  for (auto name : {"idle", "repaint", "repaint_local", "local", "local_full_dirty", "motion"}) {
    if (argc > 2 && std::string_view(argv[2]) != name) continue;
    if (int rc = run(scene, name, seconds)) return rc;
  }
  return 0;
}
