#pragma once

#include "src/vsp_display_input.h"

#include <chrono>
#include <cstdint>
#include <optional>

namespace vibe::host_daemon {
  // One owner per media session. A Windows desktop transition is not proof
  // of a particular prompt. Never synthesize a response to restore video.
  class DisplayInputRecovery {
    using Time = std::chrono::steady_clock::time_point;
    bridge::DisplayInputGate &gate_;
    bool system_ = false;
    bool awaiting_ = false;
    std::optional<uint32_t> anchor_;
    Time retry_at_ {};
    unsigned retries_ = 0;

  public:
    explicit DisplayInputRecovery(bridge::DisplayInputGate &gate) : gate_(gate) { gate_.hold(); }
    ~DisplayInputRecovery() { gate_.hold(); }
    DisplayInputRecovery(const DisplayInputRecovery &) = delete;
    DisplayInputRecovery &operator=(const DisplayInputRecovery &) = delete;

    void unavailable() noexcept {
      gate_.hold();
      awaiting_ = true;
      anchor_.reset();
      retries_ = 0;
    }

    bool awaiting() const noexcept { return awaiting_; }
    bool missing_receipt() const noexcept { return awaiting_ && retries_ != 0; }
    bool last_capture_was_system() const noexcept { return system_; }

    // Called only after a successful capture of the requested output. An
    // earlier desktop's receipt cannot release input on its replacement.
    template<class Received>
    bool needs_anchor(bool system, bool changed, Time now, Received received) {
      if (system != system_ || (changed && (system || awaiting_))) unavailable();
      system_ = system;
      if (!awaiting_) return false;
      if (!anchor_) return true;
      if (received(*anchor_)) {
        awaiting_ = false;
        anchor_.reset();
        gate_.request_drain();
      } else if (now >= retry_at_ && retries_ < 3) {
        // On a static desktop the only feedback datagram can be lost.
        // Keep the original receipt valid while requesting a bounded refresh.
        retry_at_ = now + std::chrono::seconds(2U << retries_++);
        return true;
      }
      return false;
    }

    void submitted(uint32_t id, Time now) noexcept {
      if (!awaiting_) {
        gate_.request_drain();
      } else if (!anchor_) {
        anchor_ = id;
        retry_at_ = now + std::chrono::seconds(1);
      }
    }
  };
}
