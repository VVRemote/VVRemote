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

  // A private high-resolution timer avoids changing the system clock.
  // Only sustained high-rate Windows capture may trim its final wake jitter.
  class FramePacer {
    using Clock = FrameDeadline::Clock;
    Clock::time_point previous_ {};
    uint32_t wake_late_us_ = 0;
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

    [[nodiscard]] uint32_t wake_late_us() const noexcept { return wake_late_us_; }
    static constexpr uint32_t guard_us(uint32_t fps, bool moving, bool idle) noexcept {
      return moving && !idle && fps >= 100 ? std::min(200u, 30'000u / fps) : 0;
    }

    // Derive this wake from the previous slot and the *current* rate.
    // In particular, a change after idle must not leave another 33ms gap.
    void wait_next(uint32_t fps, bool idle = false, void *frame_ready = nullptr, void *interaction = nullptr,
                   bool moving = false) noexcept {
      auto now = Clock::now();
      if (previous_ == Clock::time_point {}) {
        previous_ = now;
        return;
      }
      const auto rate = idle ? std::min(30U, fps) : fps;
      auto target = next_slot(rate);
      if (now < target) {
        if (wait_until(target, rate < fps ? frame_ready : nullptr, rate < fps ? interaction : nullptr,
                       guard_us(fps, moving, idle))) {
          // A signalled frame shortens idle polling, never the configured
          // minimum interval. The event remains set until acquire drains it.
          target = std::max(Clock::now(), previous_ + frame_interval(fps));
          wait_until(target, nullptr);
        }
        now = Clock::now();
      }
      wake_late_us_ = static_cast<uint32_t>(std::clamp<int64_t>(
          std::chrono::duration_cast<std::chrono::microseconds>(now - target).count(), 0, UINT32_MAX));
      previous_ = next_frame_time(target, now, rate) - frame_interval(rate);
    }

  private:
    bool wait_until(Clock::time_point target, void *signal, void *interaction = nullptr,
                    [[maybe_unused]] uint32_t guard = 0) noexcept {
      const auto now = Clock::now();
      if (now >= target) return false;
#if defined(_WIN32)
      LARGE_INTEGER delay {};
      delay.QuadPart = -std::chrono::ceil<std::chrono::duration<int64_t, std::ratio<1, 10'000'000>>>(
        target - now).count();
      if (guard) delay.QuadPart = std::min<int64_t>(-1, delay.QuadPart + int64_t(guard)*10);
      if (timer_ && SetWaitableTimer(timer_, &delay, 0, nullptr, nullptr, FALSE)) {
        HANDLE handles[] {timer_, nullptr, nullptr};
        DWORD count = 1;
        if (signal) handles[count++] = signal;
        if (interaction) handles[count++] = interaction;
        const auto rc = WaitForMultipleObjects(count, handles, FALSE, 250);
        if (rc > WAIT_OBJECT_0 && rc < WAIT_OBJECT_0 + count) return true;
        if (rc == WAIT_OBJECT_0) {
          // Keep the original absolute sampling instant. The guard is at
          // most 3% of one cycle and never used for idle or event waits.
          if (guard) {
            const auto limit = std::min(target, Clock::now() + std::chrono::microseconds(guard));
            while (Clock::now() < limit) YieldProcessor();
          }
          return false;
        }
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
