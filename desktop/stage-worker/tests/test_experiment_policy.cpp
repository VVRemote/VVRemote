#include "host_experiments.h"
#include "host_hdr_policy.h"
#include "win_render_adapter.h"
#include "stream_telemetry.h"
#include <chrono>
#include <iostream>

using namespace vibe;
using namespace std::chrono_literals;
using host_daemon::HostExperiments;
using host_daemon::HostEncoderSettings;
using Support = host_daemon::HostVideoEncoder::HardwareSupport;
namespace xp = video::experiment;
#define CHECK(e)                                                                                           \
  do {                                                                                                     \
    if (!(e)) {                                                                                            \
      std::cerr << "Policy failure at line " << __LINE__ << '\n';                                          \
      return 1;                                                                                            \
    }                                                                                                      \
  } while (false)
int main() {
#if defined(_WIN32)
  {
    namespace gpu = host_daemon::render_adapter;
    // A high performance adapter may drive no desktop yet, or support
    // only some codecs. Never substitute a different encoder for a track.
    constexpr uint64_t first = 0x100000051ULL, second = 0x200000051ULL;
    const std::vector<gpu::Candidate> devices {{{},first}, {{},second}, {{},3}};
    Support mixed;
    uint32_t calls = 0;
    gpu::choose(mixed, devices, [&](const gpu::Candidate &d, uint32_t wanted) {
      ++calls;
      if (d.id == first && wanted == 7) return Support {3, xp::parallel_damage | xp::frame_reuse};
      if (d.id == second && wanted == 4) return Support {7, xp::parallel_damage};
      return Support {};
    });
    CHECK(calls == 2 && mixed.codecs == 7 && mixed.transforms == xp::parallel_damage);
    CHECK(mixed.render_adapters[0] == first && mixed.render_adapters[1] == first &&
          mixed.render_adapters[2] == second);
    Support single, fallback;
    gpu::choose(single, {devices.front()}, [](auto &, auto) { return Support {7}; });
    CHECK(single.codecs == 7 && !single.render_adapters[0] && !single.render_adapters[2]);
    gpu::choose(fallback, devices, [&](const gpu::Candidate &d, uint32_t) {
      return d.id == second ? Support {2} : Support {};
    });
    CHECK(fallback.codecs == 2 && !fallback.render_adapters[0] && fallback.render_adapters[1] == second);
    std::vector<DISPLAYCONFIG_PATH_INFO> paths(1);
    auto &p = paths.front();
    p.flags = DISPLAYCONFIG_PATH_ACTIVE;
    p.targetInfo.targetAvailable = TRUE;
    p.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    p.targetInfo.adapterId = std::bit_cast<LUID>(second);
    const auto physical = [](LUID id) { return id.HighPart == 1 || id.HighPart == 2; };
    CHECK(gpu::can_set(first,false,paths,physical));
    CHECK(!gpu::can_set(first,true,paths,physical));
    CHECK(!gpu::can_set(0,false,paths,physical) && !gpu::can_set(3,false,paths,physical));
    CHECK(!gpu::can_set(first,false,{},physical));
    auto other = p;
    other.targetInfo.adapterId.HighPart = 3; // An indirect driver can also report HDMI.
    paths.push_back(other);
    CHECK(!gpu::can_set(first,false,paths,physical));
    paths.back().targetInfo.adapterId.HighPart = 2;
    paths.back().targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL;
    CHECK(!gpu::can_set(first,false,paths,physical));
  }
#endif
  nlohmann::json config = {{"host_mode", "preserved"}};
  HostExperiments policy;
  HostEncoderSettings automatic;
  HostEncoderSettings manual;
  manual.vendor = "explicit";
  unsigned probes = 0;
  const auto hardware = [&](const HostEncoderSettings &) {
    ++probes;
    return Support {7u, xp::all, 1u};
  };
  CHECK(policy.offer(config, automatic, true, false, hardware).video_codecs() == 0);
  CHECK(probes == 0);
  CHECK(!HostExperiments::retired("host_mode"));
  for (auto key : xp::keys) CHECK(HostExperiments::retired(key));
  for (uint32_t mask = 0; mask <= xp::all; ++mask) {
    for (unsigned i = 0; i < xp::keys.size(); ++i) config[xp::keys[i]] = bool(mask & (1u << i));
    const auto saved = nlohmann::json::parse(config.dump());
    const auto value = policy.offer(saved, automatic, true, true, hardware).options;
    const auto cpu = policy.offer(saved, automatic, false, true, hardware);
#if defined(_WIN32)
    // No saved host option may enable, disable or masquerade as hardware.
    CHECK((value & 255) == xp::all && value >> 16 == 7u);
    CHECK(cpu.options == (xp::move_rect | xp::detail_refine | xp::multi_rect));
    CHECK(cpu.video_codecs() == 1u);
#elif defined(__APPLE__)
    CHECK((value & 255) == xp::codec_auto && value >> 16 == 3u);
    CHECK(cpu.options == 0u && cpu.video_codecs() == 1u);
#else
    CHECK((value & 255) == xp::codec_auto && value >> 16 == 7u);
    CHECK(cpu.options == value);
    const auto damage = policy.offer(saved, automatic, false, true, hardware, true);
    CHECK((damage.options & 255) == (xp::codec_auto | xp::multi_rect | xp::detail_refine));
#endif
    CHECK(!(value & 0xff00ff00U));
  }
  CHECK(probes == 1);
  config["hevc_mode"] = "1";
  config["av1_mode"] = 1;
  const auto restricted = policy.offer(config, automatic, true, true, hardware);
  CHECK(restricted.hardware_codecs() == 1 && restricted.video_codecs() == 1);
  CHECK((restricted.available_codecs & 2u) && probes == 1);
  const auto explicit_vendor = policy.offer(config, manual, true, true, hardware);
  CHECK(probes == 2 && explicit_vendor.hardware_codecs() == 1);
  CHECK(!(explicit_vendor.options & (xp::codec_auto | xp::multi_rect | xp::move_rect | xp::detail_refine)));
  manual.qsv_preset = "medium";
  auto software = policy.offer(config, manual, true, true, [&](const auto &) {
    ++probes;
    return Support {0u, xp::all, 3u};
  });
  CHECK(probes == 3 && software.software_codecs == 1 && software.options == 0);
  config["hevc_mode"] = 0;
  software = policy.offer(config, manual, true, true, hardware);
  CHECK(probes == 3 && software.video_codecs() == 3 && software.hardware_codecs() == 0);
  const auto unavailable = policy.offer(config, automatic, true, true, [](const auto &) { return Support {}; });
  CHECK(unavailable.video_codecs() == 0 && unavailable.options == 0);
  const auto lost = policy.offer(config, automatic, true, false, hardware);
  CHECK(!lost.video_codecs() && !lost.options && !lost.available_codecs && probes == 3);
  const auto returned = policy.offer(config, automatic, true, true, hardware);
  CHECK(returned.video_codecs() == 3 && returned.hardware_codecs() == 3 && probes == 4);
  CHECK(policy.offer(config, automatic, true, true, hardware).options == returned.options && probes == 4);
  HostExperiments full_chroma;
  const auto chroma_offer = full_chroma.offer(config, automatic, false, true, [](const auto &) {
    return Support {1u, 0u, 1u, 1u, {true, true}};
  });
  CHECK(chroma_offer.video_codecs() == 1u && chroma_offer.available_codecs == 1u);
#if defined(_WIN32) || defined(__linux__)
  CHECK(chroma_offer.wire_software() == 257u);
  CHECK(chroma_offer.wire_options() == (chroma_offer.options | (1u << 24)));
#else
  CHECK(chroma_offer.wire_software() == 1u && chroma_offer.wire_options() == chroma_offer.options);
#endif
  const auto no_capture = full_chroma.offer(config, automatic, true, false, hardware);
  CHECK(!no_capture.wire_options() && !no_capture.wire_software());
  const auto no_avc = full_chroma.offer(config, automatic, true, true, [](const auto &) {
    return Support {2u, 0u, 2u, 2u, {true, true}};
  });
  CHECK(no_avc.wire_options() == no_avc.options && no_avc.wire_software() == 2u);
#if defined(_WIN32)
  CHECK((explicit_vendor.options & 255) == (7u | xp::fixed_center));
  HostExperiments partial;
  auto partial_mask = partial.offer(config, automatic, true, true, [](const auto &) {
    return Support {1u, xp::parallel_damage | xp::frame_reuse};
  }).options;
  CHECK((partial_mask & (xp::parallel_damage | xp::frame_reuse)) == 3);
  CHECK(!(partial_mask & (xp::fused_color | xp::fixed_center)));
  HostExperiments upload;
  auto uploaded = upload.offer(config, automatic, false, true, [](const auto &) {
    return Support {7u, xp::all, 1u, 2u};
  });
  CHECK(uploaded.video_codecs() == 3 && uploaded.hardware_codecs() == 2);
  CHECK(!(uploaded.options & (xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center)));
  HostExperiments hdr_policy;
  nlohmann::json hdr_cfg = {};
  const auto hdr_probe = [](const auto &) { return Support {7u, xp::all, 0u, 0u, {}, 6u}; };
  const auto hdr_offer = hdr_policy.offer(hdr_cfg, automatic, true, true, hdr_probe).options;
  CHECK(!(hdr_offer & 0xff00ff00U));
  CHECK(((hdr_offer >> 16) & 7u) == 7u && ((hdr_offer >> 20) & 6u) == 6u && hdr_policy.hdr10_capable());
  hdr_cfg["hevc_mode"] = "1";
  const auto av1_only = hdr_policy.offer(hdr_cfg, automatic, true, true, hdr_probe).options;
  CHECK(((av1_only >> 20) & 6u) == 4u && hdr_policy.hdr10_capable());
  hdr_cfg["av1_mode"] = "1";
  const auto no_hdr = hdr_policy.offer(hdr_cfg, automatic, true, true, hdr_probe).options;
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
