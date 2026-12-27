#pragma once

#include <chrono>
#include <condition_variable>
#include <mutex>

namespace vibe::video {
  // The capture mailbox and its wake flag share the lock. Consuming a
  // snapshot clears every previous notification, never a later arrival.
  class AppleFrameWake {
    std::condition_variable changed_;
    bool pending_ = false;

  public:
    std::mutex lock;

    void publish_locked() noexcept {
      if (!pending_) {
        pending_ = true;
        changed_.notify_one();
      }
    }

    void drain_locked() noexcept {
      pending_ = false;
    }

    bool wait_until(std::chrono::steady_clock::time_point deadline) {
      std::unique_lock guard(lock);
      return changed_.wait_until(guard, deadline, [this] {
        return pending_;
      });
    }
  };
}  // namespace vibe::video
