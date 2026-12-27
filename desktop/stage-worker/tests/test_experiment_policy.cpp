#include "host_experiments.h"
#include "stream_telemetry.h"
#include <chrono>
#include <iostream>

using namespace vibe;
using namespace std::chrono_literals;
using host_daemon::HostExperiments;
namespace xp = video::experiment;
#define CHECK(e)                                                                                           \
  do {                                                                                                     \
    if (!(e)) {                                                                                            \
      std::cerr << "Policy failure at line " << __LINE__ << '\n';                                          \
      return 1;                                                                                            \
    }                                                                                                      \
  } while (false)
int main() {
  nlohmann::json config = {{"host_mode", "preserved"}};
  HostExperiments policy;
  unsigned probes = 0;
  const auto hardware = [&] {
    ++probes;
    return host_daemon::HostVideoEncoder::HardwareSupport {7u, xp::all};
  };
  CHECK(!HostExperiments::retired("host_mode"));
  for (auto key : xp::keys) CHECK(HostExperiments::retired(key));
  for (uint32_t mask = 0; mask <= xp::all; ++mask) {
    for (unsigned i = 0; i < xp::keys.size(); ++i) config[xp::keys[i]] = bool(mask & (1u << i));
    const auto saved = nlohmann::json::parse(config.dump());
    const auto value = policy.offer(saved, true, true, hardware);
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
    // No saved host option may enable, disable or masquerade as hardware.
    CHECK((value & 255) == xp::all && value >> 16 == 7u);
    CHECK((policy.offer(saved, false, true, hardware) & 255) == (7u | xp::fixed_center));
    CHECK((policy.offer(saved, true, false, hardware) & 255) ==
          (xp::move_rect | xp::detail_refine | xp::multi_rect));
#elif defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
    CHECK((value & 255) == xp::codec_auto && value >> 16 == 7u);
    CHECK((policy.offer(saved, false, true, hardware) & 255) == 0u);
    CHECK((policy.offer(saved, true, false, hardware) & 255) == 0u);
    CHECK(probes == 1);
#elif defined(__linux__) && defined(VIBE_HAS_FFMPEG)
    CHECK((value & 255) == (xp::multi_rect | xp::detail_refine | xp::codec_auto) && value >> 16 == 7u);
    CHECK((policy.offer(saved, false, true, hardware) & 255) == 0u);
    CHECK((policy.offer(saved, true, false, hardware) & 255) == (xp::multi_rect | xp::detail_refine));
    CHECK(probes == 1);
#else
    CHECK(!(value & 255));
#endif
    CHECK(!(value & 0xff00ff00U));
  }
#if defined(_WIN32) && defined(VIBE_HAS_FFMPEG)
  CHECK(probes == 1);
  config["hevc_mode"] = "1";
  config["av1_mode"] = "1";
  CHECK((policy.offer(config, true, true, hardware) >> 16) == 1);
  HostExperiments partial;
  auto partial_mask = partial.offer(config, true, true, [] {
    return host_daemon::HostVideoEncoder::HardwareSupport {1u, xp::parallel_damage | xp::frame_reuse};
  });
  CHECK((partial_mask & (xp::parallel_damage | xp::frame_reuse)) == 3);
  CHECK(!(partial_mask & (xp::fused_color | xp::fixed_center)));
  HostExperiments disabled;
  CHECK(!(disabled.offer(config, true, true, [] { return host_daemon::HostVideoEncoder::HardwareSupport {}; }) &
          (xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::codec_auto | xp::fixed_center)));
#elif defined(__linux__) && defined(VIBE_HAS_FFMPEG)
  CHECK(probes == 1);
  config["hevc_mode"] = "1";
  config["av1_mode"] = "1";
  CHECK((policy.offer(config, true, true, hardware) >> 16) == 1);
  HostExperiments cpu_only;
  const auto cpu_offer = cpu_only.offer(config, true, true, [] {
    return host_daemon::HostVideoEncoder::HardwareSupport {};
  });
  CHECK((cpu_offer & 255) == (xp::multi_rect | xp::detail_refine));
  CHECK(!(cpu_offer & (xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center | xp::codec_auto)));
  CHECK((cpu_offer >> 16) == 1u);
#endif
  video::BudgetMetrics metrics {};
  metrics.active_fps = 120;
  metrics.peak_accepted_permille = 797;
  metrics.engine_busy_permille = 32;
  const auto data = host_daemon::frame_metrics(metrics, 50, 2000);
  for (const auto *name : {"requested_experiments", "enabled_experiments", "used_experiments",
                           "experiment_duration_ms"}) CHECK(!data.contains(name));
  CHECK(data.at("video_engine_permille") == 32 && data.at("active_fps") == 120);
  CHECK(data.at("host_processing_us") == 2050);
  std::cout << "All 256 stale host masks ignored, available features and private telemetry verified\n";
}
