#pragma once

#include "host_gamepad.h"
#include "host_gamepad_report.h"
#include <deque>
#include <utility>

namespace vibe::host_daemon::pad {
  using Motors = std::pair<uint16_t, uint16_t>;
  struct Output {
    uint8_t requested = 0, supported = 0;
    Motors motors {};
    uint64_t snapshot = 0;
    void observe(const Output &driver, bool pending) {
      if (!pending) *this = driver;
      // Never re-arm a previous device while its removal is queued. Stops
      // and output errors must still bypass an arbitrary input backlog.
      else if (driver.motors == Motors {} || !(driver.supported & VSP_GAMEPAD_RUMBLE))
        motors = {};
    }
  };

  // Server and session are supplied only by the current owner. Never capture
  // either handle in a driver callback, or replay an old effect into a new peer.
  class Feedback {
    Output last_ {};
    Clock::time_point refresh_ {};
  public:
    uint8_t allowed() const { return last_.supported; }
    void publish(const GamepadChannel &c, uint8_t id, Output state, Clock::time_point now, bool pending = false) {
      state.supported &= state.requested & extensions;
      const bool changed = last_.requested != state.requested || last_.supported != state.supported;
      if ((changed || state.motors == Motors {}) && last_.motors != Motors {}) {
        const int stopped = c.rumble(c.server, c.session, id, 0, 0, 0);
        if (stopped != 0 && !changed) return;
        last_.motors = {};
      }
      // Rust owns the slot generation. A reconnected controller may request
      // the identical flags after the removal datagram was lost. Reaffirm the
      // grant on fresh input (idempotent within the same generation).
      if (changed || (state.requested && state.snapshot != last_.snapshot)) {
        if (c.capabilities(c.server, c.session, id, state.supported) != 0 && state.requested) return;
        last_.requested = state.requested;
        last_.supported = state.supported;
        last_.snapshot = state.snapshot;
      }
      if (pending || !(state.supported & VSP_GAMEPAD_RUMBLE) || state.motors == Motors {}) return;
      // The controller stops independently if the stream or the host dies.
      // Renew ongoing effects only. A rate-limited change retries next pump.
      if (state.motors == last_.motors && now < refresh_) return;
      const auto [low, high] = state.motors;
      if (c.rumble(c.server, c.session, id, low, high, 250) == 0) {
        last_.motors = state.motors;
        refresh_ = now + std::chrono::milliseconds(100);
      }
    }
  };

  // Bound work during slow PnP enumeration. Never evict the final snapshot
  // of an unrelated controller (in particular its release or removal).
  class InputQueue {
    std::deque<Event> inputs_;
  public:
    bool empty() const { return inputs_.empty(); }
    bool pending(unsigned id) const {
      return std::any_of(inputs_.begin(), inputs_.end(), [id](const auto &e) { return e.controller_id == id; });
    }
    void clear() { inputs_.clear(); }
    Event take() {
      const Event front = inputs_.front();
      inputs_.pop_front();
      return front;
    }
    void push(const Event &e) {
      if (inputs_.size() >= 128) {
        // Preserve the last removal AND latest snapshot per controller.
        // A generation reset must precede its replacement even under flood.
        const auto kind = [](const Event &item) {
          return item.controller_id + (item.reserved == VSP_GAMEPAD_REMOVED ? slots : 0u);
        };
        std::array<unsigned, slots * 2> counts {};
        ++counts[kind(e)];
        for (auto &item : inputs_) ++counts[kind(item)];
        for (auto it = inputs_.begin(); it != inputs_.end(); ++it) {
          if (counts[kind(*it)] > 1) {
            inputs_.erase(it);
            break;
          }
        }
      }
      inputs_.push_back(e);
    }
  };
}
