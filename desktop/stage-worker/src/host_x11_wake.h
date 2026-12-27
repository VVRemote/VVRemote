#pragma once

#include <chrono>
#include <poll.h>

namespace vibe::video {
  // Owned by the capture connection and borrowed on the same media thread.
  // XCB can read damage notifications while returning an earlier image reply,
  // so also honor notifications already drained from the socket.
  struct X11FrameWake {
    int fd = -1;
    bool pending = false;

    bool wait_until(std::chrono::steady_clock::time_point deadline) const noexcept {
      if (pending) return true;
      const auto remaining = deadline - std::chrono::steady_clock::now();
      const auto ms = std::chrono::ceil<std::chrono::milliseconds>(remaining).count();
      if (ms <= 0) return false;
      pollfd input {fd, POLLIN, 0};
      return poll(&input, 1, int(ms)) > 0;
    }
  };
}
