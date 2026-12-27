#pragma once

#if defined(__linux__)
#include <algorithm>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <poll.h>

namespace vibe::video {

  // File-descriptor wake object backed by an X11 connection socket (or eventfd).
  // FramePacer waits on POLLIN so idle sessions sleep instead of polling on a timer.
  class LinuxFrameWake {
    std::atomic<int> fd_ {-1};
    std::atomic<bool> ready_ {false};

  public:
    void set_fd(int fd) noexcept { fd_.store(fd, std::memory_order_release); }
    [[nodiscard]] int fd() const noexcept { return fd_.load(std::memory_order_acquire); }
    void set_ready(bool value) noexcept { ready_.store(value, std::memory_order_release); }
    [[nodiscard]] bool is_ready() const noexcept { return ready_.load(std::memory_order_acquire); }

    bool wait_until(std::chrono::steady_clock::time_point target,
                    const LinuxFrameWake *other = nullptr) const noexcept {
      if (is_ready() || (other && other->is_ready())) return true;
      struct pollfd pfds[2] {};
      nfds_t count = 0;
      const int f0 = fd();
      if (f0 >= 0) pfds[count++] = {f0, POLLIN, 0};
      if (other) {
        const int f1 = other->fd();
        if (f1 >= 0 && f1 != f0) pfds[count++] = {f1, POLLIN, 0};
      }
      if (count == 0) return false;
      for (;;) {
        const auto now = std::chrono::steady_clock::now();
        if (now >= target) return false;
        const auto rem_ms = std::chrono::duration_cast<std::chrono::milliseconds>(target - now).count();
        const int timeout_ms = static_cast<int>(std::clamp<int64_t>(rem_ms, 1, 250));
        const int rc = ::poll(pfds, count, timeout_ms);
        if (rc > 0) return true;
        if (rc == 0) continue;
        if (errno == EINTR) continue;
        return false;
      }
    }
  };

}  // namespace vibe::video
#endif
