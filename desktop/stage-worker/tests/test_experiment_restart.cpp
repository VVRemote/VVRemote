// Synthetic input, real C ABI, loopback QUIC and hardware codecs. Keep the same
// transport while changing sampling, codec and patch rendering modes.
#include "bench_loopback.h"
#include "fixed_center.h"
#include "host_experiment_switch.h"
#include "stage_ffmpeg_decoder.h"
#include <future>
#include <iostream>

namespace {
  namespace xp = video::experiment;
  constexpr unsigned kbps = 100'000;

  struct Session {
    Loopback link;
    Scene picture;
    video::FramePacer pacer;
    video::FrameBudget budget {requested};
    uint32_t features = 0, codec = 1;
    bool remember = true;
    uint64_t encode_work_us = 0;
    std::vector<uint32_t> delivery_us;

    bool change(uint32_t mask, bool allowed = true) {
      const auto old = vibe_client_performance_plan(link.cli);
      auto pending = std::async(std::launch::async, [this, mask] {
        return vibe_client_apply_experiments(link.cli, mask);
      });
      while (pending.wait_for(1ms) != std::future_status::ready) {
        host_daemon::VideoSwitch next {picture.frame, features, codec, width, height, requested, kbps,
                                       false, allowed, false, nullptr};
        const auto plan = vibe_server_pump_experiments(
            link.srv, link.session, &next, host_daemon::VideoSwitch::prepare);
        if (!plan) continue;
        if (next.candidate) picture.encoder.swap(*next.candidate);
        features = uint32_t(plan & 255);
        codec = uint32_t((plan >> 8) & 255);
        picture.frame.experiments = features;
      }
      const auto answer = pending.get();
      const auto selected = vibe_client_performance_plan(link.cli);
      if (vibe_server_active_media_session_id(link.srv) != link.session ||
          selected != vibe_server_performance_plan(link.srv, link.session)) return false;
      if (!allowed) return answer < 0 && old == selected;
      return answer > 0 && selected == uint64_t(answer) && (selected & 255) == features &&
             (selected >> 48) == 0x1ff && ((selected >> 8) & 255) == codec;
    }

    bool decode_fresh_idr() {
      auto &enc = picture.encoder;
      host_daemon::EncodedAccessUnit au;
      const auto started = Clock::now();
      if (remember) budget.select_encoder(codec, width, height,
          (features & xp::fixed_center) != 0, (features & xp::fused_color) != 0);
      for (int i = 0; i < 10; ++i) {
        pacer.wait_next(budget.next_rate(true));
        const auto slot = budget.begin(Clock::now(), true);
        picture.context->CopyResource(picture.snapshot.Get(), picture.images[link.serial % 2].Get());
        enc.request_idr();
        if (!enc.encode_bgra_frame(picture.frame, au) || !au.is_keyframe) return false;
        const auto done = Clock::now();
        encode_work_us += slot.elapsed_us(done);
        budget.observe(slot, done);
        if (!slot.admits(done)) continue;
        if (!link.publish_base(au)) return false;
        delivery_us.push_back(uint32_t(std::chrono::duration_cast<std::chrono::microseconds>(
            Clock::now() - started).count()));
        stage::StageFfmpegVideoDecoder decoder;
        decoder.set_render_device(picture.device.Get());
        stage::VibeCSliceView packet {};
        packet.len = au.annex_b_bytes.size();
        link.buffer.resize(packet.len + 64);
        std::memset(link.buffer.data() + packet.len, 0, 64);
        packet.data = link.buffer.data();
        packet.frame_id = link.serial;
        packet.frame_flags = VSP_VIDEO_FLAG_KEYFRAME;
        packet.performance_plan = vibe_client_performance_plan(link.cli);
        if (decoder.decode_annex_b_slice(packet) < 0 || !decoder.has_new_frame()) return false;
        const auto &out = decoder.consume_latest_surface();
        const bool center = features & xp::fixed_center;
        link.buffer.resize(4 * 1024 * 1024);
        return out.frame_id == link.serial &&
               out.width == (center ? video::FixedAxis {width}.coded() : width) &&
               out.height == (center ? video::FixedAxis {height}.coded() : height);
      }
      return false;
    }
  };
}

int main(int argc, char **argv) {
  const unsigned rounds = argc > 1 ? std::clamp(std::atoi(argv[1]), 1, 100) : 2;
  const auto mask = host_daemon::HostVideoEncoder::probe_hardware_codecs();
  Session s;
  s.remember = argc <= 2 || std::string_view(argv[2]) != "--baseline";
  if (!(mask & 1) || !s.picture.create(false)) return 77;
  const unsigned preferred = mask & 4 ? 3 : mask & 2 ? 2 : 1;
  if (!s.link.open(255, preferred, true, kbps)) return 1;
  s.features = xp::codec_auto;
  s.codec = preferred;
  s.picture.frame.experiments = s.features;
  if (!s.picture.encoder.configure(width, height, requested, kbps, false, &s.picture.frame, s.codec)) return 2;
  if (!s.decode_fresh_idr()) return 3;
  for (unsigned i = 0; i < rounds; ++i) {
    if (!s.change(0x1ff, false) || !s.decode_fresh_idr()) return 4;
    if (!s.change(0xff) || s.features != (0x4f | xp::codec_auto) || s.codec != preferred || !s.decode_fresh_idr()) return 5;
    if ((vibe_client_performance_plan(s.link.cli) & 255) != (0x4f | xp::codec_auto)) return 6;
    if (!s.change(0x1ff) || s.features != 0x97 || s.codec != preferred || !s.decode_fresh_idr()) return 7;
    if (!s.change(0x17f) || s.features != 0x7f || s.codec != preferred || !s.decode_fresh_idr()) return 8;
    if (!s.change(0x100) || s.features != xp::codec_auto || s.codec != preferred || !s.decode_fresh_idr())
      return 9;
    // Cover a real format change even though disabling experiments no
    // longer changes the codec. Withdraw and restore the preferred format.
    if (preferred != 1) {
      if (vibe_server_set_performance_options(s.link.srv, 0x100ff) < 0 ||
          !s.change(0x100) || s.codec != 1 || s.features != 0 || !s.decode_fresh_idr()) return 11;
      const unsigned formats = 1u | (1u << (preferred - 1));
      if (vibe_server_set_performance_options(s.link.srv, (formats << 16) | 255u) < 0 ||
          !s.change(0x100) || s.codec != preferred || s.features != xp::codec_auto || !s.decode_fresh_idr()) return 12;
    }
  }
  const auto &result = s.budget.metrics();
  auto &times = s.delivery_us;
  std::sort(times.begin(), times.end());
  std::cout << "profile=" << s.remember << " work_us=" << s.encode_work_us
            << " p50_us=" << times[times.size()/2] << " p95_us=" << times[times.size()*95/100] << '\n';
  std::cout << "Restart rounds=" << rounds << " preferred=" << preferred
            << " decoded=" << s.link.serial << " admitted=" << result.admitted
            << " retries=" << result.missed << " peak_permille=" << result.peak_accepted_permille << '\n';
  return result.peak_accepted_permille <= 800 && s.link.serial == 1 + (preferred == 1 ? 5 : 7) * rounds ? 0 : 10;
}
