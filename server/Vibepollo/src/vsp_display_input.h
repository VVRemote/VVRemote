#pragma once

#include <atomic>
#include <cstdint>

namespace vibe::bridge {
  // The media owner closes the gate and requests a drain. Only the input
  // consumer can open it, after dropping the backlog from the blind interval.
  class DisplayInputGate {
    std::atomic<uint64_t> state_ {1};
    uint64_t generation_ = 1; // single writer on the media thread

  public:
    uint64_t ticket() const noexcept { return state_.load(std::memory_order_acquire); }
    bool blocked() const noexcept { return ticket() != 0; }

    void hold() noexcept {
      if (ticket() & 1U) return;
      generation_ += 2;
      state_.store(generation_, std::memory_order_release);
    }

    void request_drain() noexcept {
      if (ticket() & 1U) state_.store(generation_ + 1, std::memory_order_release);
    }

    void drained(uint64_t observed) noexcept {
      if (observed && !(observed & 1U)) {
        // A new display failure or session can supersede an in-progress drain.
        state_.compare_exchange_strong(observed, 0, std::memory_order_acq_rel);
      }
    }
  };
}
