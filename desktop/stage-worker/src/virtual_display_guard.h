#pragma once
#include <chrono>

namespace vibe::host_daemon {
  // Owned by the display lease, not the driver instance. A replacement
  // that immediately disappears must not reset the recreation budget.
  class VirtualDisplayRecovery {
    using Time = std::chrono::steady_clock::time_point;
    Time next_ {}, reset_ {};
    unsigned attempts_ = 0;

  public:
    enum class Decision { Wait, Probe, Failed };
    Decision attempt(Time now) noexcept {
      if (now < next_) return Decision::Wait;
      if (now >= reset_) attempts_ = 0;
      if (attempts_ >= 3) return Decision::Failed;
      next_ = now + std::chrono::milliseconds(500U << attempts_++);
      reset_ = now + std::chrono::seconds(30);
      return Decision::Probe;
    }
  };

  // CCD may briefly return no active path, or assign a different GDI name
  // to the same adapter + target while Windows finishes a mode transition.
  class VirtualDisplayGuard {
    using Time = std::chrono::steady_clock::time_point;
    Time since_ {};
    Time settled_ {};
    Time unavailable_ {};
    unsigned misses_ = 0;
    bool suspended_ = false;

  public:
    enum class Observation { Present, Renamed, Absent, Unavailable, Reconfiguring, IsolationFailed, DriverOffline };
    enum class Action { Keep, Rebind, Wait, Recreate };

    bool suspended() const noexcept { return suspended_; }
    bool expired(Observation state, Time now, bool ordinary) noexcept {
      if (!ordinary || state != Observation::Reconfiguring) {
        unavailable_ = {};
        return false;
      }
      if (unavailable_ == Time{}) unavailable_ = now;
      return now - unavailable_ >= std::chrono::seconds(5);
    }
    void created(Time now) noexcept { settled_ = now + std::chrono::seconds(3); }
    void revalidate(Time now) noexcept {
      suspended_ = true;
      misses_ = 0;
      unavailable_ = {};
      created(now);
    }
    Action observe(Observation state, Time now) noexcept {
      if (state == Observation::Present || state == Observation::Renamed) {
        const bool rebind = suspended_ || state == Observation::Renamed;
        suspended_ = false;
        misses_ = 0;
        return rebind ? Action::Rebind : Action::Keep;
      }
      // A dead device handle invalidates even a matching cached CCD path.
      // An inaccessible desktop alone is never evidence of a lost monitor.
      if (state != Observation::Absent && state != Observation::IsolationFailed &&
          state != Observation::DriverOffline) {
        misses_ = 0;
        if (state == Observation::Reconfiguring) suspended_ = true;
        return suspended_ ? Action::Wait : Action::Keep;
      }
      suspended_ = true;
      if (!misses_++) since_ = now;
      return misses_ >= 4 && now >= settled_ && now - since_ >= std::chrono::milliseconds(1500)
              ? Action::Recreate : Action::Wait;
    }
  };
}
