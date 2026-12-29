#pragma once

#include "virtual_mode_change.h"
#include <chrono>

namespace vibe::host_daemon {
  // A newly added output can be disabled, cloned or at a cached desktop
  // size. Never change a shared source or require the final mode before
  // isolating the requested target. Polling is bounded by the caller.
  class VirtualDisplayStart {
    using Time = std::chrono::steady_clock::time_point;
    Time isolate_after_ {}, set_after_ {}, matched_at_ {};
    unsigned isolation_attempts_ = 0, mode_attempts_ = 0;
    bool need_isolation_ = true;
    std::wstring matched_name_;
    StreamViewport matched_area_;
    uint32_t matched_hz_ = 0;

  public:
    enum class Isolation { Unavailable, AlreadySole, Applied, Rejected };
    enum class Step { Wait, SetMode, Ready };

    // Check CCD before asking GDI for a desktop name. Hotplug discovery is
    // asynchronous and must not use up any of the six configuration attempts.
    bool isolation_due(Time now, bool exclusive) const {
      return exclusive && need_isolation_ && now >= isolate_after_ && isolation_attempts_ < 6;
    }
    void isolation_result(Time now, Isolation result) {
      if (result == Isolation::Unavailable) return;
      need_isolation_ = result == Isolation::Rejected;
      if (result != Isolation::AlreadySole) {
        isolate_after_ = now + std::chrono::milliseconds(100 * ++isolation_attempts_);
      }
    }
    Step inspect(Time now, bool exclusive, const VirtualOutput &live,
                 uint32_t w, uint32_t h, uint32_t hz) {
      need_isolation_ = exclusive && (live.cloned || !live.sole);
      if (!live.ready(exclusive)) {
        matched_name_.clear();
        return Step::Wait;
      }
      const bool size_ok = live.matches(w,h,0);
      if (!size_ok || (!mode_attempts_ && !live.matches(w,h,hz))) {
        matched_name_.clear();
        if (now >= set_after_ && mode_attempts_ < 4) {
          ++mode_attempts_;
          set_after_ = now + std::chrono::milliseconds(120 * mode_attempts_);
          return Step::SetMode;
        }
        return Step::Wait;
      }
      // A single matching sample can precede a delayed Windows mode restore.
      if (matched_name_ != live.name || matched_area_ != live.area || matched_hz_ != live.hz) {
        matched_at_ = now;
        matched_name_ = live.name;
        matched_area_ = live.area;
        matched_hz_ = live.hz;
        return Step::Wait;
      }
      return now - matched_at_ >= std::chrono::milliseconds(40) ? Step::Ready : Step::Wait;
    }
  };

  // A late restore of the saved Windows mode is distinguishable from a
  // different in-game size. Remember the registry mode of this virtual target
  // once per request. Never chase arbitrary modes or loop on a failed repair.
  class VirtualModeStability {
    using Time = std::chrono::steady_clock::time_point;
    Time until_ {};
    unsigned mismatches_ = 0;
    int saved_w_ = 0, saved_h_ = 0;
    bool attempted_ = false, pending_restore_ = false, repaired_restore_ = false;
  public:
    enum class Step { Accept, Verify, Repair, Failed };
    void begin(Time now, int saved_w = 0, int saved_h = 0) {
      until_ = now + std::chrono::seconds(3);
      mismatches_ = 0;
      saved_w_ = saved_w;
      saved_h_ = saved_h;
      attempted_ = pending_restore_ = repaired_restore_ = false;
    }
    bool saved_mode(const StreamViewport &live) const {
      return saved_w_ > 0 && saved_h_ > 0 && saved_w_ == live.width && saved_h_ == live.height;
    }
    Step inspect(Time now, bool matches, bool saved_restore = false) {
      if (matches) {
        mismatches_ = 0;
        pending_restore_ = false;
        return Step::Accept;
      }
      if (now >= until_ && !mismatches_) {
        if (!saved_restore || repaired_restore_) {
          pending_restore_ = false;
          return Step::Accept;
        }
        if (!pending_restore_) {
          pending_restore_ = true;
          return Step::Verify;
        }
        repaired_restore_ = true;
        pending_restore_ = false;
        return Step::Repair;
      }
      if (++mismatches_ == 1) return Step::Verify;
      mismatches_ = 0;
      if (attempted_) return Step::Failed;
      attempted_ = true;
      return Step::Repair;
    }
  };

}
