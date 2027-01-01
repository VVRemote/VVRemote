#pragma once

#include <algorithm>
#include <chrono>
#include <cstdint>

namespace vibe::host_daemon {
  struct DisplaySize {
    int width = 0, height = 0;
    constexpr bool valid() const { return width > 0 && height > 0; }
    constexpr bool operator==(const DisplaySize &) const = default;
  };

  // Numeric, session-local diagnostics. Do not export display names or foreground processes.
  struct ModeRecoveryStats {
    DisplaySize requested, observed, last_mismatch;
    uint32_t attempts = 0, restored = 0, exhausted = 0, yielded = 0;
    uint32_t last_change_ms = 0, last_repair_ms = 0;
    bool warning = false;
  };

  // One episode per observed departure from the requested size. A successful
  // mode write is not evidence of recovery. Only a matching readback ends it.
  class VirtualModeStability {
    using Clock = std::chrono::steady_clock;
    using Time = Clock::time_point;
    using Ms = std::chrono::milliseconds;
    static constexpr unsigned max_attempts = 3;
    Time origin_ {}, changed_ {}, next_ {}, recent_ {};
    ModeRecoveryStats stats_ {};
    unsigned tries_ = 0, rebounds_ = 0;
    bool pending_ = false, external_ = false;

    static uint32_t ms(Time start, Time end) {
      return uint32_t(std::clamp<int64_t>(std::chrono::duration_cast<Ms>(end-start).count(), 0, UINT32_MAX));
    }

    void reset_episode() {
      pending_ = external_ = stats_.warning = false;
      tries_ = 0;
      next_ = {};
    }

  public:
    enum class Step { Accept, Verify, Repair, Failed };

    void begin(Time now, DisplaySize requested) {
      *this = {};
      origin_ = now;
      stats_.requested = stats_.observed = requested;
    }

    const ModeRecoveryStats &stats() const { return stats_; }

    void confirmed(Time now) {
      if (stats_.observed == stats_.requested) {
        // The first read after a successful write may be transient. Only a
        // later stable sample re-arms an unrestricted sequence of repairs.
        if (rebounds_ && now >= recent_) rebounds_ = 0;
        return;
      }
      if (tries_) {
        ++stats_.restored;
        ++rebounds_;
        recent_ = now + Ms(500);
        stats_.last_repair_ms = ms(changed_, now);
      }
      stats_.observed = stats_.requested;
      reset_episode();
    }

    // A change of output, a game taking ownership, or an interrupted
    // observation invalidates the evidence for the pending write.
    void interrupt() {
      pending_ = false;
    }

    Step inspect(Time now, DisplaySize live, bool windows_mode, bool application) {
      if (live == stats_.requested) {
        confirmed(now);
        return Step::Accept;
      }
      if (live != stats_.observed) {
        reset_episode();
        stats_.observed = stats_.last_mismatch = live;
        stats_.last_change_ms = ms(origin_, now);
        changed_ = now;
      }
      if (application || !windows_mode || !live.valid()) {
        if (!external_) ++stats_.yielded;
        external_ = true;
        pending_ = false;
        stats_.warning = false;
        return Step::Accept;
      }
      if (stats_.warning) return Step::Failed;
      if (!pending_) {
        external_ = false;
        pending_ = true;
        next_ = std::max(next_, now + Ms(150));
        return Step::Verify;
      }
      if (now < next_ || now < recent_) return Step::Verify;
      if (tries_ >= max_attempts || rebounds_ >= max_attempts) {
        stats_.warning = true;
        ++stats_.exhausted;
        return Step::Failed;
      }
      return Step::Repair;
    }

    // Count attempts only after the last identity and foreground checks.
    void attempted(Time now) {
      ++stats_.attempts;
      next_ = now + Ms(250U << tries_++);
    }

    Time next_check(Time now) const {
      return std::max(now + Ms(1), std::max(next_, recent_));
    }

  };
}
