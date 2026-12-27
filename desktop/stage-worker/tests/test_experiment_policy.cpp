#include "host_experiments.h"
#include "host_hdr_policy.h"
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
  HostExperiments hdr_policy;
  nlohmann::json hdr_cfg = {};
  const auto hdr_offer = hdr_policy.offer(hdr_cfg, true, true, [] {
    return host_daemon::HostVideoEncoder::HardwareSupport {7u, xp::all, 6u};
  });
  CHECK(!(hdr_offer & 0xff00ff00U));
  CHECK(((hdr_offer >> 16) & 7u) == 7u && ((hdr_offer >> 20) & 6u) == 6u && hdr_policy.hdr10_capable());
  hdr_cfg["hevc_mode"] = "1";
  const auto av1_only = hdr_policy.offer(hdr_cfg, true, true, [] {
    return host_daemon::HostVideoEncoder::HardwareSupport {7u, xp::all, 6u};
  });
  CHECK(((av1_only >> 20) & 6u) == 4u && hdr_policy.hdr10_capable());
  hdr_cfg["av1_mode"] = "1";
  const auto no_hdr = hdr_policy.offer(hdr_cfg, true, true, [] {
    return host_daemon::HostVideoEncoder::HardwareSupport {7u, xp::all, 6u};
  });
  CHECK(((no_hdr >> 20) & 6u) == 0u && !hdr_policy.hdr10_capable());
#endif
  using host_daemon::DdHdrOption;
  CHECK(host_daemon::parse_dd_hdr_option("auto") == DdHdrOption::Auto);
  CHECK(host_daemon::parse_dd_hdr_option("on") == DdHdrOption::AlwaysOn);
  CHECK(host_daemon::parse_dd_hdr_option("off") == DdHdrOption::AlwaysOff);
  const auto auto_hevc = host_daemon::resolve_host_hdr_policy(true, true, 2u, DdHdrOption::Auto, false);
  CHECK(auto_hevc.stream_hdr10 && auto_hevc.request_display_hdr && !auto_hevc.force_display_sdr);
  const auto auto_avc = host_daemon::resolve_host_hdr_policy(true, true, 1u, DdHdrOption::Auto, false);
  CHECK(!auto_avc.stream_hdr10 && !auto_avc.request_display_hdr && !auto_avc.force_display_sdr);
  const auto forced_off = host_daemon::resolve_host_hdr_policy(true, true, 2u, DdHdrOption::AlwaysOff, true);
  CHECK(!forced_off.stream_hdr10 && !forced_off.request_display_hdr && forced_off.force_display_sdr);
  const auto forced_on = host_daemon::resolve_host_hdr_policy(false, true, 1u, DdHdrOption::AlwaysOn, false);
  CHECK(!forced_on.stream_hdr10 && forced_on.request_display_hdr && !forced_on.force_display_sdr);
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
