#include "frame_budget.h"
#include "frame_pacer.h"
#include <iostream>

using namespace std::chrono_literals;
using namespace vibe::video;
using Time = FrameDeadline::Time;

#define CHECK(expr) do { if (!(expr)) { std::cerr << "failed at line " << __LINE__ << ": " #expr << '\n'; return 1; } } while (false)

int main() {
  const auto t = Time{} + 1s;
  for (unsigned hz=15; hz<=240; ++hz) {
    CHECK(FramePacer::guard_us(hz, true, true)==0);
    CHECK(FramePacer::guard_us(hz, false, false)==0);
    const auto margin=FramePacer::guard_us(hz, true, false);
    CHECK(margin*hz<=30000 && margin<=200 && (hz>=100 || !margin));
  }
  {
    // The calibrated cost is local to this device, even if a replacement
    // encoder serves the same codec, display geometry and refresh rate.
    FrameBudget b(144);
    b.select_encoder(3, 3200, 2136, false, true, 1);
    auto now = t;
    for (int i = 0; i < 8; ++i) {
      auto frame = b.begin(now);
      b.observe_video(frame, now + 300us, now + 4800us, false, true, true);
      now += frame_interval(frame.fps);
    }
    auto switched = b;
    switched.select_encoder(3, 3200, 2136, false, true, 2);
    CHECK(!switched.defer_delta(switched.begin(now), now + 2ms));
    b.select_encoder(3, 3200, 2136, false, true, 1);
    CHECK(b.defer_delta(b.begin(now), now + 2ms));
  }
  for (unsigned fps = 15; fps <= 240; ++fps) {
    FrameBudget budget(fps);
    auto first = budget.begin(t, true);
    const auto step = frame_interval(fps);
    CHECK(!budget.can_send_video(first, first.expires() + 1us, t + step));
    budget.observe_video(first, t + 500us, t + 2ms, true, true, false);
    auto delta = budget.begin(t + step);
    const auto wake = delta.start + step;
    CHECK(budget.can_send_video(delta, delta.expires(), wake));
    CHECK(!delta.admits(delta.expires() + 1us));
    CHECK(budget.can_send_video(delta, delta.expires() + 1us, wake));
    CHECK(!budget.can_send_video(delta, delta.start - 1us, wake));
    CHECK(!budget.can_send_video(delta, delta.expires() + 1001us, wake));
    CHECK(!budget.can_send_video(delta, wake - 499us, wake));
    CHECK(!budget.can_send_video(delta, wake, wake + step));
    // A delayed thread must not start a new interval from its actual wake.
    CHECK(!budget.can_send_video(delta, delta.expires() + 1us, delta.expires() + 500us));
    auto retry = budget.begin(delta.start, true);
    CHECK(!budget.can_send_video(retry, retry.expires() + 1us, wake));
    budget.source_changed(delta);
    CHECK(!budget.can_send_video(delta, delta.expires() + 1us, wake));
  }

  for (unsigned codec : {0u, 1u, 2u, 3u}) {
    FrameBudget budget(144);
    budget.select_encoder(codec, 3200, 2136, false, true);
    budget.observe_video(budget.begin(t, true), t + 600us, t + 4ms, true, true, false);
    auto now = t + frame_interval(144);
    // Repeated minor overruns interleaved with healthy motion. No queue,
    // reference break, unreported budget miss or promotion above request.
    for (unsigned i = 1; i <= 7200; ++i) {
      const auto f = budget.begin(now);
      CHECK(f.fps == 144);
      const auto finish = now + (i % 72 == 0 ? 6080us : 4700us);
      const auto next = now + frame_interval(f.fps);
      CHECK(budget.can_send_video(f, finish, next));
      CHECK(finish + 500us <= next);
      budget.observe_video(f, now + 700us, finish, false, true, true);
      now = next;
    }
    CHECK(budget.metrics().video_saved_in_slot == 100);
    CHECK(budget.metrics().peak_video_overrun_us == 525);
    CHECK(budget.metrics().missed == 100);
    CHECK(budget.metrics().admitted == 7101);
    CHECK(budget.metrics().peak_accepted_permille <= 800);
    // The first repair wakes at the failed video rate. If this repair
    // also fails, the next attempt must respect normal recovery backoff.
    auto late = budget.begin(now);
    CHECK(!budget.can_send_video(late, now + 7400us, now + frame_interval(144)));
    budget.observe_video(late, now + 700us, now + 7400us, false, false, true);
    CHECK(budget.take_wake_rate(true) == 144);
    auto retry = budget.begin(now + 8ms, true);
    if (codec) CHECK(retry.fps < 144);
    budget.observe_video(retry, retry.start + 1ms, retry.start + 18ms, true, false, true);
    CHECK(budget.take_wake_rate(true) == 40);
    CHECK(budget.metrics().video_saved_in_slot == 100);
    budget.reset(144);
    CHECK(budget.take_wake_rate(true) == 144);
  }

  {
    FrameBudget budget(144);
    budget.select_encoder(3, 3200, 2136, false, true);
    auto now = t;
    for (int i = 0; i < 8; ++i) {
      budget.observe_video(budget.begin(now), now + 600us, now + 4600us, false, true, true);
      now += frame_interval(144);
    }
    // Network refusal must not be counted as a saved frame, or trigger an
    // accelerated retry while the sender is already backed up.
    budget.observe_video(budget.begin(now), now + 600us, now + 5700us, false, false, true, true);
    CHECK(budget.metrics().video_saved_in_slot == 0);
    CHECK(budget.next_rate(true) < 144);
    CHECK(budget.take_wake_rate(true) == budget.next_rate(true));
  }

  {
    FrameBudget budget(144);
    auto now = t;
    const auto step = [&](FrameDeadline::Us cost) {
      const auto f = budget.begin(now);
      const auto next = now + frame_interval(f.fps);
      const bool sent = budget.can_send_video(f, now + cost, next);
      budget.observe_video(f, now + 600us, now + cost, false, sent, true);
      now = next;
    };
    for (int i = 0; i < 8; ++i) step(4500us);
    step(5900us);
    step(5900us);
    CHECK(budget.metrics().video_saved_in_slot == 2 && budget.next_rate(false) == 120);
    step(6900us);
    step(6900us);
    CHECK(budget.next_rate(false) == 100);
    // An occasional 73% sample at the next tier should not pin 100 Hz.
    for (int i = 0; i < 40; ++i) step(i % 8 == 7 ? 6100us : 5500us);
    CHECK(budget.next_rate(false) == 120);
    for (int i = 0; i < 400; ++i) step(5500us);
    CHECK(budget.next_rate(false) == 120);
    for (int i = 0; i < 20; ++i) step(4500us);
    CHECK(budget.next_rate(false) == 144);
  }
  {
    FrameBudget budget(144);
    auto now = t;
    const auto step = [&](FrameDeadline::Us work) {
      const auto f = budget.begin(now);
      const auto finish = now + work;
      now += frame_interval(f.fps);
      const bool sent = budget.can_send_video(f, finish, now);
      budget.observe_video(f, f.start + 1ms, finish, false, sent, true);
      now = std::max(now, finish);
      if (!sent) {
        auto repair = budget.begin(now, true);
        budget.observe_video(repair, now + 1ms, now + 5ms, true, true, false);
        now += frame_interval(repair.fps);
      }
    };
    for (unsigned i = 0; i < 2; ++i) {
      for (int j = 0; j < 8; ++j) step(4600us);
      step(10500us);
    }
    CHECK(budget.next_rate(false) == 120);
    // Actual sustained overload still goes directly to the measured tier.
    step(10500us);
    step(10500us);
    CHECK(budget.next_rate(false) == 60);
    CHECK(budget.metrics().video_saved_in_slot == 0);
  }
  std::cout << "Completed video, pacing, deadline and reference recovery checks passed\n";
}
