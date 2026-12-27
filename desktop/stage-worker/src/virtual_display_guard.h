#pragma once
#include <chrono>

namespace vibe::host_daemon {
  // CCD may briefly return no active path, or assign a different GDI name
  // to the same adapter + target while Windows finishes a mode transition.
  class VirtualDisplayGuard {
    using Time = std::chrono::steady_clock::time_point;
    Time since_ {};
    Time settled_ {};
    unsigned misses_ = 0;
    bool suspended_ = false;

  public:
    enum class Observation {
      Present,
      Renamed,
      Absent,
      Unavailable,
      Reconfiguring,
      IsolationFailed
    };
    enum class Action {
      Keep,
      Rebind,
      Wait,
      Recreate
    };

    bool suspended() const noexcept {
      return suspended_;
    }

    void created(Time now) noexcept {
      settled_ = now + std::chrono::seconds(3);
    }

    void revalidate(Time now) noexcept {
      suspended_ = true;
      misses_ = 0;
      created(now);
    }

    Action observe(Observation state, Time now) noexcept {
      if (state == Observation::Present || state == Observation::Renamed) {
        const bool rebind = suspended_ || state == Observation::Renamed;
        suspended_ = false;
        misses_ = 0;
        return rebind ? Action::Rebind : Action::Keep;
      }
      // Only a successful path query can confirm absence or lost isolation.
      // Access denied on a locked desktop does not prove the monitor is gone.
      if (state != Observation::Absent && state != Observation::IsolationFailed) {
        misses_ = 0;
        if (state == Observation::Reconfiguring) {
          suspended_ = true;
        }
        return suspended_ ? Action::Wait : Action::Keep;
      }
      suspended_ = true;
      if (!misses_++) {
        since_ = now;
      }
      return misses_ >= 4 && now >= settled_ && now - since_ >= std::chrono::milliseconds(1500) ? Action::Recreate : Action::Wait;
    }
  };
}  // namespace vibe::host_daemon
