#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <cstdint>

namespace vibe::video {

  // Work starts with acquisition (host) or dequeue (viewer). A deadline is
  // fixed before doing the work. Rate changes only affect subsequent frames.
  struct FrameDeadline {
    using Clock = std::chrono::steady_clock;
    using Time = Clock::time_point;
    using Us = std::chrono::microseconds;
    Time start;
    uint32_t fps;
    bool recovery = false;

    [[nodiscard]] constexpr Us allowance() const noexcept {
      return Us {800'000 / fps};
    }

    [[nodiscard]] constexpr Time expires() const noexcept {
      return start + allowance();
    }

    [[nodiscard]] constexpr bool admits(Time now) const noexcept {
      return now >= start && now <= expires();
    }

    [[nodiscard]] constexpr uint32_t elapsed_us(Time now) const noexcept {
      return static_cast<uint32_t>(std::clamp<int64_t>(
        std::chrono::ceil<Us>(now - start).count(), 0, UINT32_MAX));
    }
  };

  struct BudgetMetrics {
    uint32_t requested_fps = 0;
    uint32_t active_fps = 0;
    uint32_t last_budget_us = 0;
    uint32_t last_work_us = 0;
    uint32_t peak_accepted_permille = 0;
    uint64_t admitted = 0;
    uint64_t missed = 0;
    uint64_t video_saved_in_slot = 0;
    uint32_t peak_video_overrun_us = 0;
    uint64_t idle_skipped = 0;
    uint64_t deferred_encodes = 0;
    uint64_t coalesced = 0;
    uint64_t idrs = 0;
    uint64_t patch_count = 0;
    uint64_t patch_bytes = 0;
    uint64_t same_frame_skipped = 0, reduced_full_damage = 0;
    uint64_t copy_bytes_saved = 0;
    uint64_t multi_updates = 0;
    uint64_t move_updates = 0;
    uint64_t refinements = 0;
    uint64_t confirmed_patches = 0;
    uint32_t video_codec = 0;
    uint64_t video_frames = 0;
    uint32_t coded_width = 0;
    uint32_t coded_height = 0;
    uint32_t engine_cost_us = 0;
    uint32_t video_fps_x100 = 0;
    uint32_t patch_fps_x100 = 0;
    int engine_busy_permille = -1;
    bool idle = false;
    bool motion = false;
  };

  class FrameBudget {
    // Recovery-only rates below the normal 15 Hz minimum let slow GDI
    // captures produce a fresh IDR without extending a missed deadline.
    static constexpr std::array<uint32_t, 21> tiers {
      5, 8, 10, 12, 15, 20, 24, 30, 36, 40, 48, 50, 60, 72, 80, 90, 100, 120, 144, 165, 200
    };
    BudgetMetrics metrics_ {};
    uint32_t consecutive_misses_ = 0;
    uint32_t window_misses_ = 0;
    uint32_t window_frames_ = 0;
    uint32_t tight_frames_ = 0;
    uint32_t stable_frames_ = 0;
    uint32_t peak_work_ = 0;
    uint32_t near_next_limit_ = 0;
    uint32_t motion_headroom_ = 0;
    FrameDeadline::Time last_motion_sample_ {}, last_motion_raise_ {}, retry_motion_after_ {};
    uint32_t next_fps_ = 0;
    uint32_t recovery_fps_ = 0;
    uint32_t repair_wake_fps_ = 0;
    // Codec, spatial projection and color conversion change IDR cost. Index
    // zero is unprofiled (software, protected desktop or a viewer).
    std::array<uint32_t, 13> anchor_costs_ {};
    uint32_t anchor_key_ = 0, anchor_w_ = 0, anchor_h_ = 0;
    uint64_t adapter_ = 0;
    bool have_anchor_ = false;
    bool probing_ = false;

    // Keep the cost of opening a profile separate from repairing the
    // reference chain of an encoder that is already producing video.
    struct EncodeHistory {
      FrameDeadline::Time last_delta {};
      uint32_t samples = 0, encode_us = 0, peak_work_us = 0, repair_us = 0;
      uint32_t late_delta_us = 0;
      bool deferred = false, repairing = false;

      bool recent(FrameDeadline::Time now) const noexcept {
        return samples && now >= last_delta && now - last_delta <= std::chrono::seconds(2);
      }
    } video_;

    [[nodiscard]] uint32_t safe_rate(uint32_t work) const noexcept {
      const auto ceiling = 720'000U / std::max(1U, work);
      if (metrics_.requested_fps <= ceiling) return metrics_.requested_fps;
      uint32_t next = tiers.front();
      for (auto tier : tiers) if (tier <= ceiling) next = tier;
      return next;
    }

    [[nodiscard]] uint32_t lower_tier() const noexcept {
      auto below = tiers.front();
      for (auto tier : tiers) if (tier < metrics_.active_fps) below = tier;
      return below;
    }

    void set_rate(uint32_t fps) noexcept {
      metrics_.active_fps = fps;
      motion_headroom_ = 0;
      next_fps_ = metrics_.requested_fps;
      for (auto tier : tiers) if (tier > fps) next_fps_ = std::min(next_fps_, tier);
      near_next_limit_ = 0;
      consecutive_misses_ = window_misses_ = window_frames_ = tight_frames_ = stable_frames_ = peak_work_ = 0;
    }

    void account(FrameDeadline frame, uint32_t work, bool admitted) noexcept {
      metrics_.last_work_us = work;
      metrics_.last_budget_us = static_cast<uint32_t>(frame.allowance().count());
      if (admitted) {
        ++metrics_.admitted;
        metrics_.peak_accepted_permille = std::max(
          metrics_.peak_accepted_permille, (work * frame.fps + 999U) / 1000U);
      } else {
        ++metrics_.missed;
      }
    }

  public:
    explicit FrameBudget(uint32_t fps = 60) noexcept { reset(fps); }

    void reset(uint32_t fps) noexcept {
      metrics_.requested_fps = std::clamp(fps, 15U, 240U);
      recovery_fps_ = metrics_.requested_fps;
      repair_wake_fps_ = 0;
      anchor_costs_ = {};
      anchor_key_ = anchor_w_ = anchor_h_ = 0;
      adapter_ = 0;
      video_ = {};
      have_anchor_ = probing_ = false;
      last_motion_sample_ = last_motion_raise_ = retry_motion_after_ = {};
      set_rate(metrics_.requested_fps);
    }

    // Call before pacing. A retry in the same profile must keep the
    // fallback selected by the last miss, not reload an older estimate.
    void select_encoder(uint32_t codec, uint32_t w, uint32_t h, bool center, bool fused,
                        uint64_t adapter = 0) noexcept {
      const uint32_t key = codec >= 1 && codec <= 3
          ? 1 + (codec - 1) * 4 + uint32_t(center) * 2 + uint32_t(fused) : 0;
      if (w != anchor_w_ || h != anchor_h_ || adapter != adapter_) {
        adapter_ = adapter;
        anchor_costs_ = {};
        anchor_w_ = w;
        anchor_h_ = h;
      } else if (key == anchor_key_) {
        return;
      }
      video_ = {};
      motion_headroom_ = 0;
      repair_wake_fps_ = 0;
      anchor_key_ = key;
      if (const auto cost = anchor_costs_[key]) recovery_fps_ = safe_rate(cost + cost / 12);
    }

    [[nodiscard]] const BudgetMetrics &metrics() const noexcept { return metrics_; }

    [[nodiscard]] uint32_t next_rate(bool recovery) const noexcept {
      return recovery ? std::min(metrics_.active_fps, recovery_fps_) : metrics_.active_fps;
    }

    // After losing a local reference, wake at the next ordinary opportunity.
    // The IDR cost still determines its own work budget. Never accelerate
    // repeated retries, a network rejection, or a cold start.
    [[nodiscard]] uint32_t take_wake_rate(bool recovery) noexcept {
      const auto once = repair_wake_fps_;
      repair_wake_fps_ = 0;
      return recovery && once ? once : next_rate(recovery);
    }

    // Encode to the original 80% budget. Only an already complete picture
    // on a running video chain may use idle time left in this same slot.
    // Keep half a millisecond for dispatch, even after a late timer wake.
    [[nodiscard]] bool can_send_video(FrameDeadline frame, FrameDeadline::Time now,
                                      FrameDeadline::Time next_slot) const noexcept {
      using namespace std::chrono_literals;
      if (frame.admits(now)) return true;
      return have_anchor_ && !frame.recovery && now >= frame.start &&
             now <= frame.expires() + 1ms && now + 500us <= next_slot &&
             now + 500us <= frame.start + FrameDeadline::Us{1'000'000 / frame.fps};
    }

    [[nodiscard]] FrameDeadline begin(FrameDeadline::Time start, bool recovery = false) const noexcept {
      return {start, next_rate(recovery), recovery};
    }

    // A display can disappear *during* AcquireNextFrame. Charge that slot
    // at its original rate, but don't teach the normal video path the cost
    // of rebuilding the capture device. Retry limits remain in force.
    void source_changed(FrameDeadline &frame) noexcept {
      frame.recovery = true;
      have_anchor_ = probing_ = false;
      repair_wake_fps_ = 0;
      video_ = {};
    }

    void skip_idle() noexcept { ++metrics_.idle_skipped; }

    // A patch bypasses the encoder. Charge its cost, but do not let cheap
    // rectangles consume the first P-frame probe or erase video misses.
    void observe_patch(FrameDeadline frame, FrameDeadline::Time finish) noexcept {
      if (!frame.admits(finish)) return observe(frame, finish);
      motion_headroom_ = 0;
      account(frame, frame.elapsed_us(finish), true);
    }

    // Only defer a predictive frame before it changes the codec's references.
    // The latest snapshot stays pending. Even a static final edit gets a retry.
    [[nodiscard]] bool defer_delta(FrameDeadline frame, FrameDeadline::Time now) noexcept {
      if (!anchor_key_ || frame.recovery || video_.deferred || video_.samples < 4 ||
          !video_.recent(now) || !frame.admits(now) ||
          now + FrameDeadline::Us{video_.encode_us - video_.encode_us / 20} <= frame.expires()) return false;
      video_.deferred = true;
      ++metrics_.deferred_encodes;
      return true;
    }

    void observe_video(FrameDeadline frame, FrameDeadline::Time before_encode,
                       FrameDeadline::Time finish, bool key, bool sent, bool moving,
                       bool transport_rejected = false) noexcept {
      const bool delta = !frame.recovery && !key;
      observe(frame, finish, delta && sent && moving, delta);
      video_.deferred = false;
      const auto work = frame.elapsed_us(finish);
      if (sent && finish > frame.expires()) {
        // Still counted as a miss for pacing. Do not count as on-budget.
        ++metrics_.video_saved_in_slot;
        metrics_.peak_video_overrun_us = std::max(metrics_.peak_video_overrun_us,
          work - static_cast<uint32_t>(frame.allowance().count()));
      }
      if (frame.recovery) {
        // A late P followed by a slow, delivered IDR can indicate a switch
        // to a slower path, including CPU input. Probe the next P at the
        // faster of the two measured rates only for a twofold slowdown.
        if (sent && video_.late_delta_us) {
          const auto rate = safe_rate(std::min(video_.late_delta_us, work));
          video_.late_delta_us = 0;
          if (rate * 2 <= metrics_.active_fps) {
            set_rate(rate);
            probing_ = true;
          }
        }
        // An actual miss still sets the next retry rate in observe(). Learn
        // the cost of real repairs, excluding startup and display switches.
        if (video_.repairing) {
          video_.repair_us = std::max(std::min(work, 160'000U), video_.repair_us * 7 / 8);
          video_.repairing = !sent;
        }
        return;
      }
      if (!delta) return;
      if (!video_.recent(frame.start)) video_ = {};
      video_.late_delta_us = !sent && !transport_rejected && !frame.admits(finish) ? work : 0;
      repair_wake_fps_ = video_.late_delta_us && have_anchor_ ? frame.fps : 0;
      if (!anchor_key_) return;
      if (!sent) {
        // An unsent reference requires repair. Give the next IDR 50% more
        // work than recent deltas, and respect slower measured warm IDRs.
        // Never change the deadline of the frame we just rejected.
        if (video_.samples >= 4) {
          const auto estimate = std::max(video_.peak_work_us * 3 / 2, video_.repair_us);
          recovery_fps_ = safe_rate(estimate);
          video_.repairing = true;
        }
        return;
      }
      if (!moving || !frame.admits(finish) || before_encode < frame.start || before_encode >= finish) return;
      const auto encode = work - frame.elapsed_us(before_encode);
      video_.encode_us = video_.samples ? (video_.encode_us * 7 + encode + 4) / 8 : encode;
      video_.peak_work_us = std::max(work, video_.peak_work_us * 15 / 16);
      video_.samples = std::min(video_.samples + 1, 4U);
      video_.last_delta = frame.start;
    }

    // Call after the submission decision, with the same monotonic timestamp.
    // Misses are never hidden by clipping the measured duration.
    void observe(FrameDeadline frame, FrameDeadline::Time finish, bool motion = false,
                 bool predictive = false) noexcept {
      using namespace std::chrono_literals;
      const auto work = frame.elapsed_us(finish);
      if (!motion || frame.recovery || frame.start - last_motion_sample_ > 80ms)
        motion_headroom_ = 0;
      if (motion) last_motion_sample_ = frame.start;
      const bool admitted = frame.admits(finish);
      account(frame, work, admitted);
      // Cold driver setup and explicit recovery both use the same strict
      // gate. Their costs predict the next IDR, not the cost of every delta.
      if (frame.recovery) {
        recovery_fps_ = safe_rate(work);
        if (admitted && anchor_key_) {
          // Age the recent high-water mark on successful IDRs only. A
          // driver setup stall must never train the steady-state estimate.
          auto &cost = anchor_costs_[anchor_key_];
          cost = std::max(work, cost * 7 / 8);
          if (have_anchor_) recovery_fps_ = safe_rate(cost + cost / 12);
        }
        if (admitted && !have_anchor_) {
          have_anchor_ = true;
          // The newly bound source can sustain at least this measured rate.
          // In particular, never inherit a 5 Hz emergency tier from an
          // output which no longer exists.
          set_rate(recovery_fps_);
          probing_ = metrics_.active_fps < metrics_.requested_fps;
        }
        return;
      }
      ++window_frames_;
      if (!admitted) {
        probing_ = false;
        motion_headroom_ = 0;
        ++consecutive_misses_;
        ++window_misses_;
        stable_frames_ = peak_work_ = near_next_limit_ = 0;
        // One OS scheduling hiccup must not permanently cut the frame rate.
        // Repeated misses reduce the *next* rate with 10% recovery hysteresis.
        if (consecutive_misses_ >= 2 || window_misses_ >= 2) {
          if (last_motion_raise_ != FrameDeadline::Time{} && frame.start - last_motion_raise_ < 500ms)
            retry_motion_after_ = frame.start + 1s;
          // Two isolated spikes in a productive video window do not
          // predict the cost of every frame. Consecutive misses retain
          // the immediate fallback for a genuinely slower capture path.
          const auto target = safe_rate(work);
          const bool sporadic = predictive && consecutive_misses_ == 1 && window_frames_ >= 6;
          set_rate(sporadic ? std::max(lower_tier(), target) : target);
        }
      } else {
        have_anchor_ = true;
        consecutive_misses_ = 0;
        peak_work_ = std::max(peak_work_, work);
        // Back off before sustained near-limit work causes repeated IDRs.
        const bool tight = work * frame.fps > 740'000;
        // Occasional expensive scroll checks are interleaved with cheap
        // captures. Sustained pressure and actual misses still back off.
        if (motion && !tight && tight_frames_) --tight_frames_;
        if (tight && ++tight_frames_ >= 6) {
          probing_ = false;
          if (last_motion_raise_ != FrameDeadline::Time{} && frame.start - last_motion_raise_ < 500ms)
            retry_motion_after_ = frame.start + 1s;
          set_rate(lower_tier());
          return;
        }
        // The first accepted delta replaces the cold IDR cost, even if the
        // desktop then stays idle. Never apply a new rate to an old job.
        if (probing_) {
          probing_ = false;
          set_rate(safe_rate(peak_work_));
          return;
        }
        const auto active = metrics_.active_fps;
        if (active < metrics_.requested_fps) {
          ++stable_frames_;
          if (work * next_fps_ > 720'000U) ++near_next_limit_;
          // A clean run promotes in ~125 ms. A marginal video sample
          // consumes three good samples. A spike resets the entire run.
          // Do not use cheap patch, idle or IDR samples to promote video.
          if (motion && active >= 36 && frame.start >= retry_motion_after_) {
            const auto load = work * next_fps_;
            if (load <= 720'000U) ++motion_headroom_;
            else if (predictive && load <= 760'000U && motion_headroom_ > 3) motion_headroom_ -= 3;
            else motion_headroom_ = 0;
            if (motion_headroom_ >= std::clamp((active+7)/8, 9U, 24U)) {
              last_motion_raise_ = frame.start;
              set_rate(active < 72 && peak_work_ * active <= 360'000U ?
                       std::max(next_fps_, safe_rate(peak_work_)) : next_fps_);
              return;
            }
          }
          // After a long scheduler stall do not spend seconds at every
          // emergency tier. Every sample in this short window must fit
          // twice the current rate with margin, including the worst one.
          if (active < 72 && stable_frames_ >= std::clamp(active / 3, 5U, 24U) &&
              peak_work_ * active <= 360'000U) {
            const auto candidate = safe_rate(peak_work_);
            if (candidate >= 2 * active) {
              set_rate(candidate);
              return;
            }
          }
          if (stable_frames_ >= 2 * active) {
            // No sample may have missed the next deadline. At most one
            // in 32 may consume the extra 8% promotion margin.
            if (peak_work_ * next_fps_ <= 800'000U && near_next_limit_ * 32 <= stable_frames_)
              set_rate(next_fps_);
            stable_frames_ = peak_work_ = near_next_limit_ = 0;
          }
        }
      }
      if (window_frames_ >= 32) window_frames_ = window_misses_ = tight_frames_ = 0;
    }
  };

  // Anchor each wake-up to a timeline. Skip missed slots instead of issuing
  // a burst of catch-up frames or accumulating sleep_for() drift.
  inline constexpr FrameDeadline::Clock::duration frame_interval(uint32_t fps) noexcept {
    return std::chrono::ceil<FrameDeadline::Clock::duration>(
      std::chrono::nanoseconds {(1'000'000'000LL + fps - 1) / fps});
  }

  inline FrameDeadline::Time next_frame_time(FrameDeadline::Time previous,
                                              FrameDeadline::Time now, uint32_t fps) noexcept {
    const auto tick = frame_interval(fps);
    const auto slots = now <= previous ? 1 : 1 + (now - previous) / tick;
    return previous + slots * tick;
  }

}  // namespace vibe::video
