#pragma once

#include "frame_budget.h"
#include <optional>

namespace vibe::video {

  // Treat coherent scrolling as motion even if only one edge in six tiles changes.
  inline constexpr unsigned motion_threshold_permille = 150;

  // Motion is paced by FrameBudget. In an otherwise stationary desktop the
  // cost is per *whole* encode, even if just a caret changes. Coalesce these
  // updates to the newest snapshot and wake immediately on the first edit.
  class DesktopCadence {
    using Time = FrameDeadline::Time;
    using Us = FrameDeadline::Us;
    static constexpr unsigned local_target_percent = 8;
    static constexpr auto settle_after = std::chrono::milliseconds(350);
    static constexpr auto sample_window = std::chrono::milliseconds(500);
    Time last_change_ {};
    Time last_region_ {}, motion_until_ {}, gesture_until_ {};
    unsigned region_streak_ = 0;
    Time local_due_ {};
    Time window_start_ {};
    uint64_t engine_us_ = 0;
    uint32_t measured_frames_ = 0;
    uint32_t sent_video_ = 0, sent_patches_ = 0;
    uint32_t video_fps_x100_ = 0, patch_fps_x100_ = 0;
    uint32_t cost_us_ = 0;
    uint32_t busy_permille_ = 0;
    uint64_t coalesced_ = 0;
    bool pending_ = false;
    bool motion_ = false;
    bool idle_ = false;
    bool sampled_ = false;
    bool have_frame_ = false;
    bool settled_ = false;

  public:
    enum class Action { Unchanged, Coalesce, Send, Refresh, Settle };

    [[nodiscard]] bool idle() const noexcept { return idle_; }
    [[nodiscard]] bool may_coalesce(Time now) const noexcept { return have_frame_ && now < local_due_; }
    void discard_duplicate() noexcept { pending_ = false; motion_ = false; }
    [[nodiscard]] bool motion() const noexcept { return motion_; }
    [[nodiscard]] uint32_t video_fps_x100() const noexcept { return video_fps_x100_; }
    [[nodiscard]] uint32_t patch_fps_x100() const noexcept { return patch_fps_x100_; }
    [[nodiscard]] uint32_t cost_us() const noexcept { return cost_us_; }
    [[nodiscard]] uint64_t coalesced() const noexcept { return coalesced_; }
    [[nodiscard]] std::optional<uint32_t> busy_permille() const noexcept {
      if (!sampled_) return {};
      return busy_permille_;
    }

    Action select(Time now, uint32_t changed_permille, bool recovery, bool interactive=false) {
      if (window_start_ == Time {}) window_start_ = now;
      if (now - window_start_ >= sample_window) {
        const auto elapsed = std::chrono::duration_cast<Us>(now - window_start_).count();
        if (measured_frames_ || sampled_) {
          busy_permille_ = static_cast<uint32_t>(engine_us_ * 1000 / elapsed);
          sampled_ = true;
        }
        video_fps_x100_ = static_cast<uint32_t>(sent_video_ * 100'000'000ULL / elapsed);
        patch_fps_x100_ = static_cast<uint32_t>(sent_patches_ * 100'000'000ULL / elapsed);
        sent_video_ = sent_patches_ = 0;
        engine_us_ = measured_frames_ = 0;
        window_start_ = now;
      }
      if (changed_permille) {
        last_change_ = now;
        pending_ = true;
        // A scroll inside a small window is often below 15% per frame.
        // Require repeated fresh changes, never a large bounding rectangle
        // containing two distant carets. Isolated edits keep the 8% target.
        if (!have_frame_ || recovery) {
          region_streak_ = 0;
          motion_until_ = {};
          gesture_until_ = {};
        } else if (changed_permille >= 4) {
          const bool adjacent = region_streak_ && now >= last_region_ &&
              now-last_region_ <= std::chrono::milliseconds(46);
          region_streak_ = adjacent ? std::min(3U,region_streak_+1) : 1;
          last_region_ = now;
          if (region_streak_ >= (changed_permille >= 16 ? 2U : 3U))
            motion_until_ = now + std::chrono::milliseconds(90);
        }
        // The last finger/wheel event can precede the inertial tail. Preserve
        // tiny text changes through that tail without encoding a still screen.
        if (interactive) gesture_until_ = now + std::chrono::milliseconds(220);
        motion_ = now < gesture_until_ || changed_permille >= motion_threshold_permille ||
                  (region_streak_ && now < motion_until_);
        idle_ = false;
      }
      if (recovery || !have_frame_) return Action::Refresh;
      if (!pending_) {
        if (now - last_change_ >= settle_after) {
          // A predictive refinement preserves high-frequency text detail.
          // Never replace a clear still image with a bitrate-starved IDR.
          if (!settled_) return Action::Settle;
          idle_ = true;
          motion_ = false;
        }
        return Action::Unchanged;
      }
      if (!motion_ && now < local_due_) {
        if (changed_permille) ++coalesced_;
        return Action::Coalesce;
      }
      return Action::Send;
    }

    void encoded(Time start, std::optional<uint64_t> measured_us, uint32_t elapsed_us) {
      // Cost is charged even when a late frame must be dropped. An adapter
      // without trustworthy counters uses wall time as a conservative estimate.
      // Some WDDM drivers return a reset or a negative duration. Never let
      // that wrap the rolling busy-time sum or displace a valid cost sample.
      if (measured_us && (*measured_us == 0 || *measured_us > 1'000'000ULL)) measured_us.reset();
      if (measured_us) {
        engine_us_ += *measured_us;
        ++measured_frames_;
      }
      const auto us = static_cast<uint32_t>(std::clamp<uint64_t>(
        measured_us.value_or(0) ? *measured_us : elapsed_us, 100, 160'000));
      cost_us_ = cost_us_ == 0 ? us : (7 * cost_us_ + us + 4) / 8;
      // Preserve the phase with quantized acquisition intervals. Never bank
      // unused credit during idle time or delay the first update after idle.
      const auto period = Us {std::min(200'000U, cost_us_ * 100 / local_target_percent)};
      local_due_ = local_due_ == Time {} || start >= local_due_ + period ||
                   start < local_due_ ? start + period : local_due_ + period;
    }

    // A displayed lossless update already contains the final pixels.
    // This confirmation itself does not count as a newly delivered frame.
    void confirm_detail() noexcept { settled_ = true; }

    void submitted(bool settled, bool patch = false) noexcept {
      if (patch) ++sent_patches_;
      else ++sent_video_;
      have_frame_ = true;
      pending_ = false;
      settled_ = settled;
    }
  };

}  // namespace vibe::video
