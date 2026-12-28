#pragma once

#include <cerrno>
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
      if (pending) {
        return true;
      }
      if (fd < 0) {
        return false;
      }
      pollfd input {fd, POLLIN, 0};
      for (;;) {
        const auto remaining = deadline - std::chrono::steady_clock::now();
        const auto ms = std::chrono::ceil<std::chrono::milliseconds>(remaining).count();
        if (ms <= 0) {
          return false;
        }
        const auto result = poll(&input, 1, int(ms));
        if (result >= 0) {
          return result && (input.revents & POLLIN);
        }
        if (errno != EINTR) {
          return false;
        }
      }
    }
  };
}  // namespace vibe::video
