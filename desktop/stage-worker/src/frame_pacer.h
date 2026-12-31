#pragma once

#include "frame_budget.h"

#include <thread>
#if defined(_WIN32)
  #include <windows.h>
#elif defined(__APPLE__)
  #include "host_apple_wake.h"
#elif defined(VIBE_HAS_X11)
  #include "host_x11_wake.h"
#endif

namespace vibe::video {

  // A private high-resolution waitable timer avoids changing the system-wide
  // clock period. There is no spin loop, including on older Windows / Linux.
  class FramePacer {
    using Clock = FrameDeadline::Clock;
    Clock::time_point previous_ {};
#if defined(_WIN32)
    HANDLE timer_ = CreateWaitableTimerExW(
      nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_MODIFY_STATE | SYNCHRONIZE);
#endif
  public:
    FramePacer() = default;
    FramePacer(const FramePacer &) = delete;
    FramePacer &operator=(const FramePacer &) = delete;
    ~FramePacer() {
#if defined(_WIN32)
      if (timer_) CloseHandle(timer_);
#endif
    }

    // The original wake timeline, including any time already spent waking up.
    [[nodiscard]] Clock::time_point next_slot(uint32_t fps) const noexcept {
      return previous_ + frame_interval(fps);
    }

    // Derive this wake from the previous slot and the *current* rate.
    // In particular, a change after idle must not leave another 33ms gap.
    void wait_next(uint32_t fps, bool idle = false, void *frame_ready = nullptr, void *interaction = nullptr) noexcept {
      auto now = Clock::now();
      if (previous_ == Clock::time_point {}) {
        previous_ = now;
        return;
      }
      const auto rate = idle ? std::min(30U, fps) : fps;
      auto target = next_slot(rate);
      if (now < target) {
        if (wait_until(target, rate < fps ? frame_ready : nullptr, rate < fps ? interaction : nullptr)) {
          // A signalled frame shortens idle polling, never the configured
          // minimum interval. The event remains set until acquire drains it.
          target = std::max(Clock::now(), previous_ + frame_interval(fps));
          wait_until(target, nullptr);
        }
        now = Clock::now();
      }
      previous_ = next_frame_time(target, now, rate) - frame_interval(rate);
    }

  private:
    bool wait_until(Clock::time_point target, void *signal, void *interaction = nullptr) noexcept {
      const auto now = Clock::now();
      if (now >= target) return false;
#if defined(_WIN32)
      LARGE_INTEGER delay {};
      delay.QuadPart = -std::chrono::ceil<std::chrono::duration<int64_t, std::ratio<1, 10'000'000>>>(
        target - now).count();
      if (timer_ && SetWaitableTimer(timer_, &delay, 0, nullptr, nullptr, FALSE)) {
          HANDLE handles[] {timer_, nullptr, nullptr};
          DWORD count = 1;
          if (signal) handles[count++] = signal;
          if (interaction) handles[count++] = interaction;
          const auto rc = WaitForMultipleObjects(count, handles, FALSE, 250);
          if (rc > WAIT_OBJECT_0 && rc < WAIT_OBJECT_0 + count) return true;
        if (rc == WAIT_OBJECT_0) return false;
      }
#elif defined(__APPLE__)
      (void)interaction;
      if (signal) return static_cast<AppleFrameWake *>(signal)->wait_until(target);
#elif defined(VIBE_HAS_X11)
      (void)interaction;
      if (signal && static_cast<X11FrameWake *>(signal)->wait_until(target)) return true;
#else
      (void)signal;
      (void)interaction;
#endif
      std::this_thread::sleep_until(target);
      return false;
    }
  };

}  // namespace vibe::video
