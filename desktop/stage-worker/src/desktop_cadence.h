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
    static constexpr auto motion_pause = std::chrono::milliseconds(120);
    static constexpr unsigned max_refinements = 24;
    static constexpr size_t refinement_bytes = 700 * 1024;
    std::optional<Time> last_large_video_;
    Time refine_due_ {};
    unsigned refinements_left_ = 0, small_residuals_ = 0;
    size_t residual_bytes_ = 0;
    Time last_change_ {};
    Time last_region_ {}, motion_until_ {}, gesture_until_ {}, glide_limit_ {};
    Us change_interval_ {};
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
    uint32_t pending_area_ = 0;
    bool motion_ = false;
    bool idle_ = false;
    bool sampled_ = false;
    bool have_frame_ = false;
    bool settled_ = false;

  public:
    enum class Action { Unchanged, Coalesce, Send, Refresh, Settle, Refine };

    [[nodiscard]] bool idle() const noexcept { return idle_; }
    [[nodiscard]] bool may_coalesce(Time now) const noexcept { return have_frame_ && now < local_due_; }
    void discard_duplicate() noexcept { pending_area_ = 0; motion_ = false; }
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
        const auto gap = std::chrono::duration_cast<Us>(now - last_change_);
        last_change_ = now;
        pending_area_ = std::max(pending_area_, changed_permille);
        // A scroll inside a small window is often below 15% per frame.
        // Require repeated fresh changes, never a large bounding rectangle
        // containing two distant carets. Isolated edits keep the 8% target.
        if (!have_frame_ || recovery) {
          region_streak_ = 0;
          motion_until_ = {};
          gesture_until_ = glide_limit_ = {};
          change_interval_ = {};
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
        // A narrow scrolling area can stay below the regional threshold.
        // Follow its actual update cadence, but only after an input gesture.
        // A missed beat or an unrelated periodic repaint must not keep it hot.
        if (interactive) {
          gesture_until_ = now + std::chrono::milliseconds(220);
          glide_limit_ = now + std::chrono::milliseconds(800);
        }
        const bool continuing = !recovery && motion_ && now < glide_limit_ &&
          change_interval_ > Us{} && gap > Us{} &&
          gap <= std::clamp(change_interval_ * 7 / 4, Us{12'000}, Us{28'000});
        if (now < glide_limit_ && gap > Us{} && gap <= Us{28'000})
          change_interval_ = change_interval_ == Us{} ? gap : (3 * change_interval_ + gap) / 4;
        else change_interval_ = {};
        motion_ = continuing || now < gesture_until_ || changed_permille >= motion_threshold_permille ||
                  (region_streak_ && now < motion_until_);
        idle_ = false;
      }
      if (recovery || !have_frame_) return Action::Refresh;
      // A caret or an acknowledged lossless rectangle cannot repair the
      // surrounding video. Keep its deadline independent of last_change_.
      if (refinements_left_ && pending_area_ < 4 && now >= refine_due_ && now >= local_due_) {
        motion_ = false;
        return Action::Refine;
      }
      if (!pending_area_) {
        if (refinements_left_) return Action::Unchanged;
        if (now - last_change_ >= settle_after) {
          // A predictive refinement preserves high-frequency text detail.
          // Never replace a clear still image with a bitrate-starved IDR.
          if (!settled_) return Action::Settle;
          idle_ = true;
          motion_ = false;
          local_due_ = {}; // The first edit after idle gets an immediate slot.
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

    // Only the covered rectangles are final. The video base has its own schedule.
    void confirm_detail() noexcept { settled_ = true; }

    void submitted_patch() noexcept {
      ++sent_patches_;
      pending_area_ = 0;
      settled_ = false;
    }

    // Count only pictures accepted by the transport. A rapid series of
    // substantial video changes can leave several frames' worth of residual
    // detail. Reuse the existing 8% pacing target, with a hard stop even for
    // encoders that pad every packet. Never request an IDR for refinement.
    void submitted_video(Time now, Action action, size_t bytes, bool keyframe = false) noexcept {
      ++sent_video_;
      if (pending_area_ >= 16) {
        // Even one short scroll can displace text across the entire window.
        if (have_frame_ && (pending_area_ >= motion_threshold_permille ||
            (last_large_video_ && now - *last_large_video_ < motion_pause))) {
          refinements_left_ = max_refinements;
          small_residuals_ = 0;
          residual_bytes_ = 0;
        }
        last_large_video_ = now;
        refine_due_ = now + motion_pause;
      } else if (refinements_left_) {
        // Only predictive pictures after motion settles can indicate how
        // much detail remains. A repair replaces the reference instead.
        const bool anchor = action == Action::Refresh || keyframe;
        const bool residual = !anchor && now - *last_large_video_ >= motion_pause;
        // Charge every requested refinement even on an intra-only driver.
        if (residual || action == Action::Refine) {
          --refinements_left_;
          residual_bytes_ += bytes;
        }
        small_residuals_ = residual && bytes <= 2048 ? small_residuals_ + 1 : 0;
        if (small_residuals_ >= 2 || residual_bytes_ >= refinement_bytes ||
            now - *last_large_video_ >= std::chrono::milliseconds(1400))
          refinements_left_ = 0;
        refine_due_ = std::max(refine_due_, now + Us{std::max(32'000U, cost_us_ * 100 / local_target_percent)});
      }
      have_frame_ = true;
      pending_area_ = 0;
      settled_ = action == Action::Settle || action == Action::Refine;
    }
  };

}  // namespace vibe::video
