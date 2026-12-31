#include "frame_budget.h"
#include "encoder_bitrate.h"
#include "desktop_cadence.h"
#include "capture_policy.h"
#include <cstdlib>
#include <iostream>

using namespace std::chrono_literals;
using namespace vibe::video;

#define CHECK(x) do { if (!(x)) { std::cerr << "budget check failed, line " << __LINE__ << '\n'; std::abort(); } } while (false)

int main() {
  using vibe::host_daemon::amf_desktop_detail;
  CHECK(amf_desktop_detail(false, 3840, 2160, 240, 80'000'000));
  CHECK(amf_desktop_detail(false, 1440, 2560, 90, 40'000'000));
  CHECK(!amf_desktop_detail(true, 3840, 2160, 240, 80'000'000));
  CHECK(!amf_desktop_detail(false, 3840, 2160, 240, 20'000'000));
  CHECK(!amf_desktop_detail(false, 3840, 2160, 60, 80'000'000));
  CHECK(!amf_desktop_detail(false, 1920, 1080, 120, 80'000'000));
  const auto t = FrameDeadline::Time {};
  {
    using vibe::host_daemon::SystemCaptureRetry;
    SystemCaptureRetry retry;
    CHECK(retry.ready(t));
    CHECK(retry.failed(t, true));
    CHECK(!retry.ready(t + 49ms));
    CHECK(retry.ready(t + 50ms));
    CHECK(retry.failed(t + 50ms, true));
    CHECK(!retry.ready(t + 149ms));
    CHECK(retry.ready(t + 150ms));
    for (const auto tick : {150ms, 350ms, 750ms, 1250ms}) {
      CHECK(retry.ready(t + tick));
      CHECK(retry.failed(t + tick, true));
    }
    CHECK(retry.ready(t + 1750ms));
    retry = {};
    CHECK(!retry.failed(t, false));
    CHECK(!retry.failed(t + 749ms, false));
    CHECK(retry.failed(t + 750ms, false));
    CHECK(retry.ready(t + 800ms));
  }
  {
    using vibe::host_daemon::DdaStartup;
    using Step = DdaStartup::Action;
    DdaStartup startup;
    CHECK(startup.pending(t, false) == Step::Wait);
    CHECK(startup.pending(t + 39ms, false) == Step::Wait);
    CHECK(startup.pending(t + 40ms, false) == Step::Sample);
    CHECK(startup.pending(t + 41ms, true) == Step::Reuse);
    CHECK(startup.pending(t + 42ms, false) == Step::Wait); // failed read, no cached picture
    CHECK(startup.pending(t + 140ms, true) == Step::Sample);
    // No DDA desktop presents while Windows brings up the virtual monitor.
    // A provisional black image must not survive a later desktop redraw.
    for (const auto fps : {30, 60, 100, 120, 144, 240}) {
      DdaStartup delayed;
      int samples = 0;
      auto first_fresh = 0us;
      for (int i = 0; i <= 5 * fps; ++i) {
        auto elapsed = std::chrono::microseconds(1'000'000LL * i / fps);
        const auto step = delayed.pending(t + elapsed, samples != 0);
        if (step == Step::Sample) {
          ++samples;
          if (!first_fresh.count() && elapsed >= 2205ms) first_fresh = elapsed;
        } else CHECK(step == (samples ? Step::Reuse : Step::Wait));
      }
      CHECK(first_fresh >= 2205ms && first_fresh <= 2740ms);
      CHECK(samples <= 13);
    }
  }
  {
    using namespace vibe::host_daemon;
    CapturePolicy policy;
    StreamCaptureOptions options {};
    CHECK(policy.select(DesktopState::Ordinary, options, t) == CaptureSource::Wgc);
    CHECK(policy.select(DesktopState::Inaccessible, options, t) == CaptureSource::Blocked);
    CHECK(policy.select(DesktopState::System, options, t) == CaptureSource::Blocked);
    options.allow_system = true;
    CHECK(policy.select(DesktopState::System, options, t) == CaptureSource::Dda);
    CHECK(policy.select(DesktopState::Inaccessible, options, t) == CaptureSource::Blocked);
    CHECK(policy.select(DesktopState::Ordinary, options, t) == CaptureSource::Dda);
    CHECK(policy.select(DesktopState::Ordinary, options, t + 749ms) == CaptureSource::Dda);
    CHECK(policy.select(DesktopState::Ordinary, options, t + 751ms) == CaptureSource::Wgc);
    options.experiments = experiment::move_rect;
    CHECK(policy.select(DesktopState::Ordinary, options, t + 1s) == CaptureSource::Dda);
    options.preference = CapturePreference::Wgc;
    CHECK(policy.select(DesktopState::Ordinary, options, t + 1s) == CaptureSource::Wgc);
    options.preference = CapturePreference::Auto;
    options.experiments = 0;
    options.fps = 144;
    CHECK(policy.select(DesktopState::Ordinary, options, t + 1s) == CaptureSource::Dda);
    policy.dda_failed();
    CHECK(policy.select(DesktopState::Ordinary, options, t + 1s) == CaptureSource::Wgc);
    options.preference = CapturePreference::Wgc;
    CHECK(policy.select(DesktopState::Ordinary, options, t + 1s) == CaptureSource::Wgc);
    policy.wgc_failed();
    CHECK(policy.select(DesktopState::Ordinary, options, t + 3s) == CaptureSource::Dda);
    options.preference = parse_capture_preference("ddx");
    CHECK(CapturePolicy().select(DesktopState::Ordinary, options, t) == CaptureSource::Dda);
  }
  {
    using namespace vibe::host_daemon;
    CapturePolicy policy;
    StreamCaptureOptions options {};
    // A still desktop and even a real black picture incur no periodic restarts.
    CHECK(!policy.recheck_idle(options, true, false, t + 60s));
    options.recheck_idle_source = true;
    CHECK(!policy.recheck_idle(options, false, false, t + 60s)); // a new frame won the race
    CHECK(!policy.recheck_idle(options, true, true, t + 60s));  // protected content
    CHECK(policy.recheck_idle(options, true, false, t + 60s));
    CHECK(!policy.recheck_idle(options, true, false, t + 64s));
    options.allow_system = true;
    CHECK(policy.select(DesktopState::System, options, t + 65s) == CaptureSource::Dda);
    CHECK(!policy.recheck_idle(options, true, false, t + 65s));
    CHECK(policy.select(DesktopState::Ordinary, options, t + 66s) == CaptureSource::Dda);
    CHECK(policy.recheck_idle(options, true, false, t + 66s));
  }
  {
    using Control = vibe::host_daemon::EncoderRateControl;
    using Change = Control::Change;
    CHECK(Control::reservoir(50'000'000, 60) == 6'250'000);
    CHECK(Control::reservoir(4'000'000, 60) == 500'000);
    CHECK(Control::reservoir(4'000'000, 60, true) == 320'000);
    CHECK(Control::reservoir(250'000'000, 120) == 16'000'000);
    for (auto backend : {"h264_amf", "hevc_amf", "av1_amf", "h264_nvenc", "hevc_nvenc",
                         "av1_nvenc", "h264_qsv", "hevc_qsv", "av1_qsv", "h264_vaapi", "hevc_vaapi", "av1_vaapi"}) {
      Control ctrl;
      ctrl.opened(50'000, 0);
      // Startup ramp, a tiny variation and a brief deep dip must not reset the codec.
      for (unsigned i = 0; i < 400; i += 10)
        CHECK(ctrl.decide(backend, 39'000 + i * 27, 50'000, 1000 * i) == Change::None);
      CHECK(ctrl.decide(backend, 50'000, 50'000, 400'000) == Change::None);
      CHECK(ctrl.decide(backend, 4'000, 50'000, 500'000) == Change::None);
      CHECK(ctrl.decide(backend, 49'000, 50'000, 540'000) == Change::None);
      CHECK(ctrl.decide(backend, 8'000, 50'000, 700'000) == Change::None);
      const bool reopen = std::string_view(backend).ends_with("_amf") || std::string_view(backend).ends_with("_vaapi");
      CHECK(ctrl.decide(backend, 4'000, 50'000, 800'000) == (reopen ? Change::Reopen : Change::Update));
      if (reopen) ctrl.opened(4'000, 800'000);
      else ctrl.updated(4'000, 800'000);
      ctrl.observe(801'000, 800'000, true);
      for (int n = 1; n <= 36; ++n) ctrl.observe(800'000 + n * 16'667, 8'300, false);
      CHECK(ctrl.decide(backend, 4'000, 50'000, 1'410'000) == Change::None);
      CHECK(ctrl.decide(backend, 50'000, 50'000, 1'420'000) == Change::None);
      CHECK(ctrl.decide(backend, 50'000, 50'000, 1'650'000) == (reopen ? Change::Reopen : Change::Update));
      if (reopen) continue;
      // An ignored dynamic bitrate update must recover on the same backend.
      ctrl.opened(50'000, 0);
      ctrl.updated(4'000, 200'000);
      for (int n = 1; n <= 36; ++n) ctrl.observe(200'000 + n * 16'667, 70'000, false);
      CHECK(ctrl.decide(backend, 4'000, 50'000, 820'000) == Change::Reopen);
      ctrl.failed(820'000);
      CHECK(ctrl.decide(backend, 4'000, 50'000, 850'000) == Change::None);
      CHECK(ctrl.decide(backend, 4'000, 50'000, 1'830'000) == Change::Reopen);
      ctrl.opened(4'000, 1'840'000, true);
      CHECK(ctrl.decide(backend, 50'000, 50'000, 2'000'000) == Change::None);
      CHECK(ctrl.decide(backend, 50'000, 50'000, 2'600'000) == Change::Reopen);
      ctrl.opened(50'000, 2'700'000);
      ctrl.updated(10'000, 3'000'000);
      ctrl.rejected_change();
      CHECK(ctrl.decide(backend, 10'000, 50'000, 3'010'000) == Change::Reopen);
    }
  }
  {
    using vibe::host_daemon::EncoderBitrate;
    EncoderBitrate rate;
    CHECK(!rate.matches(100000) && rate.for_limit(100000) == 100000);
    rate.recommend(42000);
    CHECK(rate.for_limit(100000) == 42000);
    rate.opened(100000);
    for (unsigned i = 0; i < 1000; ++i) {
      CHECK(rate.matches(100000));
      CHECK(rate.current() == 42000);
    }
    rate.recommend(24000);
    rate.opened(100000);
    CHECK(rate.current() == 24000);
    EncoderBitrate candidate;
    candidate.recommend(rate.recommendation());
    CHECK(candidate.for_limit(100000) == 24000);
    candidate.opened(18000);
    CHECK(candidate.current() == 18000 && !candidate.matches(100000));
    candidate.recommend(80000);
    CHECK(candidate.current() == 18000);
    candidate.opened(100000);
    CHECK(candidate.current() == 80000);
    candidate.recommend(300000);
    CHECK(candidate.current() == 100000);
  }
  for (unsigned fps = 15; fps <= 240; ++fps) {
    FrameBudget gate(fps);
    auto f = gate.begin(t);
    const auto last = t + std::chrono::microseconds(800000 / fps);
    CHECK(f.admits(last));
    CHECK(!f.admits(last + 1us));
    CHECK(!f.admits(t - 1us));
    gate.observe(f, last);
    CHECK(gate.metrics().peak_accepted_permille <= 800);
    gate.observe(f, last + 1us);
    CHECK(gate.metrics().missed == 1);
    CHECK(gate.metrics().active_fps == fps);
    CHECK(gate.metrics().admitted == 1);
    gate.observe(f, last + 1us);
    CHECK(gate.metrics().active_fps < fps || fps == 15);
    CHECK(!f.admits(last + 1us)); // a new rate never extends a previous deadline
  }
  {
    // A slow cold open cannot authorize the old job or pin ordinary updates
    // to the driver's startup cost. Each retry has a fresh start and limit.
    FrameBudget startup(144);
    const auto open = startup.begin(t, true);
    CHECK(open.allowance() == 5555us);
    startup.observe(open, t + 24ms);
    CHECK(!open.admits(t + 24ms) && startup.metrics().missed == 1);
    CHECK(startup.next_rate(true) == 30 && startup.next_rate(false) == 144);
    const auto idr = startup.begin(t + 34ms, true);
    CHECK(idr.allowance() == 26666us);
    startup.observe(idr, idr.start + 15ms);
    CHECK(startup.next_rate(false) == 48);
    const auto first_delta = startup.begin(t + 55ms);
    CHECK(first_delta.allowance() == 16666us);
    startup.observe(first_delta, first_delta.start + 4900us);
    CHECK(startup.next_rate(false) == 144 && startup.next_rate(true) == 48);
    const auto repair = startup.begin(t + 80ms, true);
    startup.observe(repair, repair.start + 9ms);
    CHECK(startup.next_rate(true) == 80 && startup.next_rate(false) == 144);
    // Interleaved successful IDRs cannot hide overload on P frames.
    for (int i = 0; i < 2; ++i) {
      const auto p = startup.begin(t + 100ms + 30ms * i);
      CHECK(p.fps == 144);
      startup.observe(p, p.start + 6ms);
      const auto key = startup.begin(p.start + 13ms, true);
      CHECK(key.fps == 80);
      startup.observe(key, key.start + 9ms);
    }
    CHECK(startup.next_rate(false) == 120);
    CHECK(startup.metrics().missed == 3 && startup.metrics().admitted == 5);
    CHECK(startup.metrics().peak_accepted_permille <= 800);
    startup.reset(240);
    CHECK(startup.next_rate(true) == 240 && startup.next_rate(false) == 240);
    for (auto us : {75ms, 190ms, 220ms}) {
      const auto attempt = startup.begin(t, true);
      CHECK(!attempt.admits(t + us));
      startup.observe(attempt, t + us);
    }
    CHECK(startup.next_rate(true) == 5);
    auto slow = startup.begin(t, true);
    CHECK(!slow.admits(t + 160001us));
    startup.observe(slow, t + 70ms);
    CHECK(startup.next_rate(false) == 10);
    startup.observe(startup.begin(t), t + 68ms);
    CHECK(startup.next_rate(false) == 10);
  }
  for (const auto codec : {0U, 1U, 2U, 3U}) {
    // Small lossless updates must not promote a slow video path. Otherwise
    // the next P misses, triggering an IDR on every larger desktop change.
    FrameBudget mixed(120);
    mixed.select_encoder(codec, 2560, 1600, false, false);
    auto now = t + 1s;
    auto video = [&](bool key, auto work) {
      const auto slot = mixed.begin(now, key);
      const bool sent = slot.admits(now + work);
      mixed.observe_video(slot, now + 500us, now + work, key, sent, false);
      now += std::max(frame_interval(slot.fps), std::chrono::duration_cast<FrameDeadline::Clock::duration>(work));
      return sent;
    };
    auto patches = [&] {
      for (int i = 0; i < 6; ++i) {
        const auto slot = mixed.begin(now);
        mixed.observe_patch(slot, now + 700us);
        now += frame_interval(slot.fps);
      }
    };
    CHECK(!video(true, 34ms));
    CHECK(video(true, 34ms));
    for (int i = 0; i < 48; ++i) {
      patches();
      CHECK(mixed.next_rate(false) == 20 && video(false, 33ms));
    }
    CHECK(mixed.metrics().missed == 1 && mixed.metrics().admitted == 1 + 48 * 7);
    // Sustained full video work, not the patches, allows climbing again.
    for (int i = 0; i < 48; ++i) CHECK(video(false, 4ms));
    CHECK(mixed.next_rate(false) == 120);

    // A temporary switch to slow capture + encoding. A dropped delta must
    // still be repaired. A failed IDR cannot commit a new predictive rate.
    CHECK(!video(false, 33ms));
    CHECK(!video(true, 55ms));
    CHECK(mixed.next_rate(false) == 120);
    CHECK(video(true, 34ms));
    patches();
    CHECK(mixed.next_rate(false) == 20 && video(false, 33ms));
    CHECK(mixed.metrics().peak_accepted_permille <= 800);
    // A single scheduling spike followed by an ordinary IDR is not overload.
    mixed.reset(120);
    mixed.select_encoder(codec, 2560, 1600, false, false);
    CHECK(video(true, 4ms) && !video(false, 60ms) && video(true, 5ms));
    CHECK(mixed.next_rate(false) == 120);
    // Even a full window of patches cannot hide the second ordinary miss.
    for (int i = 0; i < 6; ++i) patches();
    CHECK(!video(false, 12ms));
    CHECK(mixed.next_rate(false) == 60);
    CHECK(mixed.metrics().peak_accepted_permille <= 800);
  }
  {
    FrameBudget changing(144);
    const auto profile = [&](bool small) {
      changing.select_encoder(small ? 3 : 1, 3200, 2136, small, true);
    };
    profile(false);
    auto late = changing.begin(t, true);
    changing.observe(late, t + 7100us);
    profile(false);
    CHECK(changing.next_rate(true) == 100 && !late.admits(t + 7100us));
    changing.observe(changing.begin(t, true), t + 7050us);
    changing.observe(changing.begin(t), t + 4120us);
    CHECK(changing.next_rate(false) == 144);
    for (int i = 0; i < 4096; ++i) {
      const bool small = i % 2 == 0;
      profile(small);
      const auto job = changing.begin(t, true);
      const auto end = t + (small ? 3200us : 7150us) + std::chrono::microseconds(i % 250);
      CHECK(job.admits(end));
      changing.observe(job, end);
      CHECK(changing.next_rate(false) == 144);
    }
    CHECK(changing.metrics().missed == 1 && changing.metrics().peak_accepted_permille <= 800);
    changing.reset(144);
    profile(false);
    CHECK(changing.next_rate(true) == 144);
  }
  {
    // Trace from 3200x2136 AV1: a 5558 us prediction was followed by a
    // 50 ms recovery slot even though the actual IDR took only 4539 us.
    FrameBudget live(144);
    live.select_encoder(3, 3200, 2136, false, true);
    live.observe_video(live.begin(t, true), t + 1ms, t + 40ms, true, false, false);
    CHECK(live.next_rate(true) == 15);
    auto cold = live.begin(t + 70ms, true);
    live.observe_video(cold, cold.start + 20ms, cold.start + 35ms, true, true, false);
    CHECK(live.next_rate(true) == 20);
    auto now = t + 150ms;
    for (int i = 0; i < 12; ++i) {
      auto d = live.begin(now);
      CHECK(!live.defer_delta(d, now + 600us));
      live.observe_video(d, now + 600us, now + 4500us, false, true, true);
      now += frame_interval(d.fps);
    }
    CHECK(live.next_rate(false) == 144);
    auto late = live.begin(now);
    CHECK(!live.defer_delta(late, now + 1577us));
    live.observe_video(late, now + 1577us, now + 5558us, false, false, true);
    live.select_encoder(3, 3200, 2136, false, true);
    CHECK(!late.admits(now + 5558us) && live.next_rate(true) == 100);
    auto repair = live.begin(now + 10ms, true);
    CHECK(!live.defer_delta(repair, repair.start + 6ms));
    live.observe_video(repair, repair.start + 544us, repair.start + 4539us, true, true, true);
    CHECK(live.metrics().missed == 2 && live.next_rate(false) == 144);
    now += 20ms;
    // Too little room to encode safely. Do not consume a reference, wait
    // indefinitely, or use a deferred frame to relax the admission gate.
    auto d = live.begin(now);
    CHECK(!live.defer_delta(d, now + 1850us));
    CHECK(live.defer_delta(d, now + 1851us));
    auto retry = live.begin(now + 7ms);
    CHECK(!live.defer_delta(retry, retry.start + 2500us));
    CHECK(live.metrics().deferred_encodes == 1 && live.metrics().missed == 2);
    live.observe_video(retry, retry.start + 2500us, retry.start + 6600us, false, false, true);
    auto slow = live.begin(now + 19ms, true);
    live.observe_video(slow, slow.start + 2ms, slow.start + 18ms, true, false, true);
    CHECK(!slow.admits(slow.start + 18ms) && live.next_rate(true) == 40);
    auto recovered = live.begin(now + 45ms, true);
    live.observe_video(recovered, recovered.start + 1ms, recovered.start + 16ms, true, true, true);
    auto again = live.begin(now + 70ms);
    live.observe_video(again, again.start + 1ms, again.start + 20ms, false, false, true);
    CHECK(live.next_rate(true) <= 40);
    CHECK(live.metrics().peak_accepted_permille <= 800);
    CHECK(!live.defer_delta(live.begin(now + 3s), now + 3s + 5ms));
    live.select_encoder(1, 3200, 2136, false, true);
    auto swapped = live.begin(now + 90ms);
    CHECK(!live.defer_delta(swapped, swapped.expires() - 1us));
    live.reset(144);
    CHECK(!live.defer_delta(live.begin(now), now + 3ms));
  }
  {
    // Lose the display mid-capture, then temporarily fail to bind it.
    // A valid new image may not inherit 200 ms intervals from the outage.
    FrameBudget rebound(144);
    rebound.select_encoder(3, 3200, 2136, false, true);
    rebound.observe(rebound.begin(t, true), t + 5ms);
    auto lost = rebound.begin(t + 7ms);
    const auto fixed_limit = lost.expires();
    rebound.source_changed(lost);
    CHECK(lost.recovery && lost.expires() == fixed_limit);
    rebound.observe(lost, lost.start + 415ms);
    CHECK(rebound.next_rate(false) == 144 && rebound.next_rate(true) == 5);
    for (int i = 0; i < 3; ++i) {
      auto retry = rebound.begin(t + 1s + i * 500ms, true);
      rebound.source_changed(retry);
      CHECK(!retry.admits(retry.start + 424ms));
      rebound.observe(retry, retry.start + 424ms);
      CHECK(rebound.next_rate(true) == 5);
    }
    auto key = rebound.begin(t + 3s, true);
    rebound.observe_video(key, key.start + 16ms, key.start + 24ms, true, true, false);
    CHECK(rebound.next_rate(false) == 30);
    auto fresh = rebound.begin(key.start + 34ms);
    rebound.observe_video(fresh, fresh.start + 1ms, fresh.start + 4800us, false, true, true);
    CHECK(rebound.next_rate(false) == 144 && rebound.metrics().missed == 4);
    for (int i = 0; i < 2; ++i) {
      auto pre = rebound.begin(t + 4s + i * 500ms);
      rebound.observe(pre, pre.start + 415ms);
    }
    CHECK(rebound.next_rate(false) == 5);
    auto new_output = rebound.begin(t + 5s, true);
    rebound.source_changed(new_output);
    rebound.observe(new_output, new_output.start + 24ms);
    CHECK(rebound.next_rate(false) == 30 && rebound.metrics().peak_accepted_permille <= 800);
  }
  for (auto stall : {18ms, 32ms, 80ms, 180ms}) {
    FrameBudget recovered(144);
    for (int i = 0; i < 2; ++i) recovered.observe(recovered.begin(t), t + stall);
    CHECK(recovered.next_rate(false) <= 40);
    for (int i = 0; i < 18; ++i) recovered.observe(recovered.begin(t), t + 4800us);
    CHECK(recovered.next_rate(false) == 144);
    CHECK(recovered.metrics().missed == 2 && recovered.metrics().peak_accepted_permille <= 800);
  }
  for (const auto spike : {5400us, 5556us, 6300us}) {
    FrameBudget recovered(144);
    for (int i = 0; i < 2; ++i) recovered.observe(recovered.begin(t), t + 5900us);
    CHECK(recovered.next_rate(false) == 120);
    for (int i = 0; i < 240; ++i)
      recovered.observe(recovered.begin(t), t + (i % 50 == 0 ? spike : 4900us));
    CHECK(recovered.next_rate(false) == (spike > 5555us ? 120 : 144));
    CHECK(recovered.metrics().peak_accepted_permille <= 800);
  }
  {
    FrameBudget pan(144);
    auto now = t + 1s;
    auto sample = [&](auto cost, bool scrolling=true) {
      const auto d = pan.begin(now);
      pan.observe(d, now+cost, scrolling);
      now += frame_interval(d.fps);
    };
    sample(6850us);
    sample(6850us);
    CHECK(pan.next_rate(false) == 100);
    const auto began = now;
    for (int i = 0; i < 28; ++i) sample(4700us);
    CHECK(pan.next_rate(false) == 144 && now-began < 300ms);
    // Six isolated but admissible spikes in a window must not knock a
    // fast pan into the slow recovery path.
    for (int i = 0; i < 320; ++i) sample(i % 5 == 0 ? 5300us : 4700us);
    CHECK(pan.next_rate(false) == 144);
    CHECK(pan.metrics().missed == 2 && pan.metrics().peak_accepted_permille <= 800);
    for (int i = 0; i < 6; ++i) sample(5300us);
    CHECK(pan.next_rate(false) == 120);
    for (int i = 0; i < 40; ++i) sample(5556us);
    CHECK(pan.next_rate(false) == 120);
    for (int i = 0; i < 14; ++i) sample(4700us);
    sample(400us, false); // A patch cannot count towards a video promotion.
    sample(4700us);
    CHECK(pan.next_rate(false) == 120);
    for (int i = 0; i < 15; ++i) sample(4700us);
    CHECK(pan.next_rate(false) == 144);
    // A failed promotion must back off promptly without oscillating.
    sample(6100us);
    sample(6100us);
    const auto fallback = pan.next_rate(false);
    CHECK(fallback < 144);
    for (int i = 0; i < 50; ++i) sample(4700us);
    CHECK(pan.next_rate(false) == fallback);
  }
  FrameBudget gate(240);
  for (int i = 0; i < 2; ++i) gate.observe(gate.begin(t), t + 6ms);
  CHECK(gate.metrics().active_fps == 120);
  CHECK(gate.metrics().last_budget_us == 3333);
  CHECK(gate.metrics().last_work_us == 6000);
  CHECK(gate.metrics().admitted == 0);
  for (int i = 0; i < 240; ++i) gate.observe(gate.begin(t), t + 3ms);
  CHECK(gate.metrics().active_fps == 144);
  CHECK(gate.metrics().admitted == 240);
  for (int i = 0; i < 500; ++i) gate.skip_idle();
  CHECK(gate.metrics().active_fps == 144);
  CHECK(gate.metrics().idle_skipped == 500);
  gate.reset(1000);
  CHECK(gate.metrics().active_fps == 240);
  for (int i = 0; i < 100; ++i) gate.observe(gate.begin(t), t + 70ms);
  CHECK(gate.metrics().active_fps == 10);
  CHECK(gate.metrics().admitted > 240);
  CHECK(gate.metrics().missed + gate.metrics().admitted == 342);
  CHECK(gate.metrics().peak_accepted_permille <= 800);
  for (int i = 0; i < 2; ++i) gate.observe(gate.begin(t), t + 170ms);
  CHECK(gate.metrics().active_fps == 5);
  CHECK(!gate.begin(t).admits(t + 161ms));
  CHECK(gate.begin(t).admits(t + 160ms));
  CHECK(next_frame_time(t, t + 22ms, 100) == t + 30ms);
  CHECK(next_frame_time(t, t, 100) == t + 10ms);
  CHECK(next_frame_time(t, t + 10ms, 100) == t + 20ms);
  // A static desktop remains connected with zero recurring video work.
  using Action = DesktopCadence::Action;
  DesktopCadence cadence;
  auto start = t + 1s;
  CHECK(cadence.select(start, 1000, false) == Action::Refresh);
  cadence.encoded(start, 4100, 5200);
  cadence.submitted_video(start, Action::Refresh, 400000);
  cadence.confirm_detail();
  for (int tick = 1; tick <= 1000; ++tick) {
    CHECK(cadence.select(start + 10ms * tick, 0, false) == Action::Unchanged);
  }
  CHECK(cadence.idle() && cadence.busy_permille().value() == 0);
  start += 11s;
  CHECK(cadence.select(start, 1, false) == Action::Send);
  cadence.encoded(start, 4100, 5300);
  cadence.submitted_video(start, Action::Send, 5000);
  CHECK(cadence.select(start + 6ms, 1, false) == Action::Coalesce);
  CHECK(cadence.select(start + 40ms, 0, false) == Action::Coalesce);
  CHECK(cadence.select(start + 52ms, 0, false) == Action::Send); // flush last edit
  cadence.encoded(start + 52ms, 4100, 5300);
  cadence.submitted_video(start + 52ms, Action::Send, 4000);
  CHECK(cadence.select(start + 54ms, 800, false) == Action::Send); // immediate motion
  cadence.submitted_video(start + 54ms, Action::Send, 70000);
  CHECK(cadence.select(start + 500ms, 0, false) == Action::Refine);
  cadence.submitted_video(start + 500ms, Action::Refine, 1000);
  CHECK(cadence.select(start + 510ms, 0, false) == Action::Unchanged);
  CHECK(cadence.select(start + 520ms, 0, true) == Action::Refresh); // reconfigure

  for (uint32_t cost : {1200U, 4100U, 8700U, 14500U}) {
    DesktopCadence desk;
    int emitted = 0;
    for (int i = 0; i < 1440; ++i) {
      const auto now = start + std::chrono::microseconds(i * 1'000'000LL / 144);
      const auto a = desk.select(now, 3, false);
      if (a == Action::Send || a == Action::Refresh) {
        desk.encoded(now, cost, cost + 500);
        desk.submitted_video(now, a, 4000);
        ++emitted;
      }
    }
    CHECK(emitted > 50);
    CHECK(uint64_t(emitted) * cost < 1'000'000); // <10% of ten seconds
    CHECK(desk.coalesced() > 0);
  }
  {
    DesktopCadence reused;
    CHECK(reused.select(start, 1000, true) == Action::Refresh);
    reused.encoded(start, UINT64_MAX, 4200);
    CHECK(reused.cost_us() == 4200);
    reused.submitted_video(start, Action::Refresh, 80000);
    reused.confirm_detail();
    CHECK(reused.may_coalesce(start + 8ms));
    CHECK(reused.select(start + 8ms, 1, false) == Action::Coalesce);
    CHECK(reused.select(start + 60ms, 1, false) == Action::Send);
    reused.discard_duplicate();
    CHECK(reused.select(start + 70ms, 0, false) == Action::Unchanged);
    CHECK(reused.select(start + 80ms, 0, true) == Action::Refresh);
  }
  for (auto hz : {60U,90U,120U,144U,240U}) {
    for (auto area : {1U,3U,4U,16U,149U}) {
      DesktopCadence timeline;
      CHECK(timeline.select(start,1000,true)==Action::Refresh);
      timeline.submitted_video(start, Action::Refresh, 80000);
      unsigned sent=0;
      const auto step=std::chrono::microseconds(1'000'000/hz);
      for (unsigned i=1; i<=hz*6; ++i) {
        auto now=start+step*i;
        auto a=timeline.select(now,area,false,area<4);
        if(a==Action::Send) {
          timeline.encoded(now,4200,5000);
          timeline.submitted_video(now, a, 20000);
          ++sent;
        }
      }
      CHECK(sent>=hz*6-2);
      CHECK(timeline.select(start+6100ms,0,false,true)==Action::Unchanged);
      auto tail = timeline.select(start+6400ms,0,false,false);
      CHECK(tail == (area >= 16 ? Action::Refine : Action::Settle));
      timeline.encoded(start+6400ms, 4200, 5000);
      timeline.submitted_video(start+6400ms, tail, 400);
      CHECK(timeline.select(start+6450ms,0,false)==Action::Unchanged);
      if (tail == Action::Refine) {
        CHECK(!timeline.idle());
        CHECK(timeline.select(start+6455ms,0,false)==Action::Refine);
        timeline.encoded(start+6455ms, 4200, 5000);
        timeline.submitted_video(start+6455ms, Action::Refine, 300);
        CHECK(timeline.select(start+6460ms,0,false)==Action::Unchanged);
      }
      CHECK(timeline.idle());
      CHECK(timeline.select(start+6500ms,1,false)==Action::Send);
      CHECK(!timeline.motion());
    }
  }
  {
    // A 0.2% scrolling pane after touch-up must remain interactive when
    // presented regularly, with no work manufactured on a still screen.
    for (auto interval : {7ms, 10ms, 16ms}) {
      DesktopCadence glide;
      CHECK(glide.select(start, 1000, true) == Action::Refresh);
      glide.submitted_video(start, Action::Refresh, 80000);
      for (int i = 1; i * interval <= 690ms; ++i) {
        auto now = start + interval * i;
        CHECK(glide.select(now, 2, false, i <= 3) == Action::Send);
        glide.encoded(now, 4000, 4700);
        glide.submitted_video(now, Action::Send, 4000);
      }
      CHECK(glide.select(start + 700ms, 0, false) == Action::Unchanged);
      CHECK(glide.select(start + 725ms, 2, false) != Action::Refresh);
      CHECK(!glide.motion());
    }
    DesktopCadence inertia;
    CHECK(inertia.select(start,1000,true)==Action::Refresh);
    inertia.submitted_video(start, Action::Refresh, 80000);
    for (int i=1;i<=40;++i) {
      auto now = start + i*7ms;
      CHECK(inertia.select(now,2,false,i<=10)==Action::Send);
      inertia.encoded(now,4000,4700);
      inertia.submitted_video(now, Action::Send, 4000);
    }
    CHECK(inertia.select(start+290ms,0,false)==Action::Unchanged);
    CHECK(inertia.select(start+300ms,2,false)==Action::Coalesce);
    CHECK(inertia.select(start+340ms,0,false)==Action::Send);
  }
  {
    DesktopCadence pan;
    for (int i = 0; i <= 40; ++i) {
      const auto now = start + 10ms*i;
      const auto a = pan.select(now, 850, false);
      CHECK(a == (i ? Action::Send : Action::Refresh));
      pan.encoded(now, 4400, 4600);
      pan.submitted_video(now, a, 80000);
    }
    // A successfully displayed cursor update must not settle the whole screen.
    const auto end = start + 400ms;
    CHECK(pan.select(end+100ms, 1, false) == Action::Send);
    pan.submitted_patch();
    pan.confirm_detail();
    CHECK(pan.select(end+119ms, 0, false) == Action::Unchanged);
    CHECK(pan.select(end+120ms, 0, false) == Action::Refine);
    CHECK(pan.select(end+121ms, 0, true) == Action::Refresh);
    // No accepted submission yet. Writer pressure must not spend the attempt.
    CHECK(pan.select(end+130ms, 0, false) == Action::Refine);
    const auto initial = pan;
    {
      // A missed refinement changes the reference chain, so the host sends
      // an IDR. Even a large repair must leave room for predictive detail.
      auto retry = initial;
      retry.encoded(end+130ms, 9200, 9500); // late, not submitted
      for (int ms : {150, 210, 270}) {
        const auto now = end + ms*1ms;
        CHECK(retry.select(now, 0, true) == Action::Refresh);
        retry.encoded(now, 4400, 4600);
        retry.submitted_video(now, Action::Refresh, 800000);
      }
      CHECK(retry.select(end+275ms, 0, false) == Action::Unchanged);
      CHECK(retry.select(end+345ms, 0, false) == Action::Refine);
      // Repairs neither reset the byte meter nor extend the time limit.
      auto aged = retry;
      CHECK(aged.select(end+1400ms, 0, true) == Action::Refresh);
      aged.submitted_video(end+1400ms, Action::Refresh, 800000);
      CHECK(aged.select(end+1500ms, 0, false) == Action::Settle);
      retry.submitted_video(end+345ms, Action::Refine, 600000);
      CHECK(retry.select(end+440ms, 0, true) == Action::Refresh);
      retry.submitted_video(end+440ms, Action::Refresh, 800000);
      CHECK(retry.select(end+540ms, 0, false) == Action::Refine);
      retry.submitted_video(end+540ms, Action::Refine, 120000);
      CHECK(retry.select(end+620ms, 0, false) == Action::Unchanged && retry.idle());
    }
    {
      // A spontaneous keyframe breaks any streak of small residuals. A
      // driver producing large intra-only pictures must still stop promptly.
      auto forced = initial;
      for (int i = 0; i < 4; ++i) {
        const auto now = end + 130ms + i*55ms;
        CHECK(forced.select(now, 0, false) == Action::Refine);
        forced.encoded(now, 4400, 4600);
        forced.submitted_video(now, Action::Refine, i == 3 ? 750000 : 500, i % 2 != 0);
      }
      CHECK(forced.select(end+450ms, 0, false) == Action::Unchanged && forced.idle());
    }
    // Neither a pair of tiny edits nor a final burst of ordinary motion
    // packets can establish that the resting picture has converged.
    for (auto bytes : {200U, 60000U}) {
      auto tail = initial;
      CHECK(tail.select(end+140ms, 700, false) == Action::Send);
      tail.encoded(end+140ms, 4400, 4600);
      tail.submitted_video(end+140ms, Action::Send, 60000);
      const int last = bytes == 200 ? 156 : 236;
      for (int ms = 148; ms <= last; ms += 8) {
        const auto now = end + ms*1ms;
        CHECK(tail.select(now, 1, false, true) == Action::Send);
        tail.encoded(now, 4400, 4600);
        tail.submitted_video(now, Action::Send, bytes);
      }
      const auto due = end + std::max(260, last+55)*1ms;
      CHECK(tail.select(due-1ms, 0, false) == Action::Unchanged);
      CHECK(tail.select(due, 0, false) == Action::Refine);
    }
    for (bool blinking : {false, true}) {
      auto run = initial;
      unsigned count = 0;
      auto previous = end;
      for (int ms = 130; ms <= 5000; ms += 5) {
        const auto now = end + ms*1ms;
        const bool edit = blinking && ms < 1500 && ms % 20 == 10;
        const auto a = run.select(now, edit, false);
        if (a == Action::Refine) {
          CHECK(now - previous >= 55ms);
          CHECK(!run.motion());
          run.encoded(now, 4400, 4600);
          run.submitted_video(now, a, 60000);
          previous = now;
          ++count;
        } else if (edit) {
          CHECK(a == Action::Send || a == Action::Coalesce);
          run.submitted_patch();
          run.confirm_detail();
        } else CHECK(a == Action::Unchanged);
      }
      CHECK(count == 12 && run.idle() && run.busy_permille().value() == 0);
    }
    pan.encoded(end+130ms, 4400, 4600);
    pan.submitted_video(end+130ms, Action::Refine, 800);
    CHECK(pan.select(end+131ms, 950, false) == Action::Send);
    // A single, later nudge can still change most of a text document.
    // At low rates small pictures run into the count cap before the byte cap.
    DesktopCadence nudge;
    CHECK(nudge.select(start, 1000, false) == Action::Refresh);
    nudge.submitted_video(start, Action::Refresh, 100000);
    CHECK(nudge.select(start+500ms, 0, false) == Action::Settle);
    nudge.submitted_video(start+500ms, Action::Settle, 4000);
    CHECK(nudge.select(start+1s, 0, false) == Action::Unchanged && nudge.idle());
    CHECK(nudge.select(end+3s, 520, false) == Action::Send);
    nudge.encoded(end+3s, 4000, 4600);
    nudge.submitted_video(end+3s, Action::Send, 35000);
    for (int i = 0; i < 24; ++i) {
      const auto now = end+3120ms+i*50ms;
      CHECK(nudge.select(now, 0, false) == Action::Refine);
      nudge.encoded(now, 4000, 4600);
      nudge.submitted_video(now, Action::Refine, 14500);
    }
    CHECK(nudge.select(end+4360ms,0,false) == Action::Unchanged && nudge.idle());
  }
  std::cout << "Frame deadlines, 20% reserve, sustained load, recovery and pacing passed\n";
}
