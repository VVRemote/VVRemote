#pragma once

#include <cstdint>

namespace input::scroll_policy {

  /// Clears any opposite-sign fractional remainder on direction reversal in full-detent
  /// `accumulate` mode so reversing wheel direction never fights stale opposite-sign inertia!
  constexpr void reset_on_direction_reversal(std::int32_t &remainder, int delta) noexcept {
    if ((remainder > 0 && delta < 0) || (remainder < 0 && delta > 0)) {
      remainder = 0;
    }
  }

  // Each client owns its own remainder. A disconnect discards only that
  // client's partial detent rather than affecting another client's scroll.
  constexpr int accumulate(std::int32_t &remainder, int delta) noexcept {
    reset_on_direction_reversal(remainder, delta);
    const std::int64_t sum = static_cast<std::int64_t>(remainder) + delta;
    const std::int64_t whole = sum / 120;
    remainder = static_cast<std::int32_t>(sum % 120);
    return static_cast<int>(whole * 120);
  }

  // A fractional detent retained for VHF was never submitted to the driver.
  // If the active backend changes to high-resolution input, deliver it with
  // this client's next packet rather than silently discarding it.
  constexpr int pass_through(std::int32_t &remainder, int delta) noexcept {
    const std::int64_t total = static_cast<std::int64_t>(remainder) + delta;
    remainder = 0;
    if (total > INT32_MAX) {
      return INT32_MAX;
    }
    if (total < INT32_MIN) {
      return INT32_MIN;
    }
    return static_cast<int>(total);
  }

}  // namespace input::scroll_policy
