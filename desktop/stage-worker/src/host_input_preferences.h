#pragma once

#include <algorithm>
#include <cstdint>

namespace vibe::host_daemon {
  struct HostInputPreferences {
    bool gamepad = true;
    bool native_touch = true;
    bool smooth_scroll = true;

    // Keep sub-detent motion for the next event on the same axis. Sum in
    // 64 bits so even a full-width signed delta cannot wrap the accumulator.
    int32_t scroll(int32_t delta, bool horizontal) noexcept {
      if (smooth_scroll) {
        return delta;
      }
      int &fraction = horizontal ? x : y;
      const int64_t total = static_cast<int64_t>(delta) + fraction;
      fraction = static_cast<int>(total % 120);
      constexpr int32_t max_step = INT32_MAX / 120 * 120;
      return static_cast<int32_t>(std::clamp<int64_t>(total - fraction, -max_step, max_step));
    }

    void reset_scroll() noexcept {
      x = y = 0;
    }

  private:
    int x = 0, y = 0;
  };
}  // namespace vibe::host_daemon
