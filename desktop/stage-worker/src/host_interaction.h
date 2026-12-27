#pragma once

#include "src/vsp_session_bridge.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <utility>
#if defined(_WIN32)
  #include <windows.h>
#endif

namespace vibe::host_daemon {
  // Signal activity, not input content. A pointer move with no buttons
  // pressed is left to the cursor layer and cannot wake the video codec.
  class HostInteraction {
    using Clock = std::chrono::steady_clock;
    using Time = Clock::time_point;
    std::atomic<int64_t> until_ {0};
    std::atomic<int64_t> rapid_until_ {0};
    std::atomic<unsigned> held_ {0};
#if defined(_WIN32)
    HANDLE wake_ = CreateEventW(nullptr, FALSE, FALSE, nullptr);
#endif
    static int64_t stamp(Time t) noexcept {
      return std::chrono::duration_cast<std::chrono::microseconds>(t.time_since_epoch()).count();
    }

  public:
    ~HostInteraction() {
#if defined(_WIN32)
      if (wake_) {
        CloseHandle(wake_);
      }
#endif
    }

    [[nodiscard]] void *wake_event() const noexcept {
#if defined(_WIN32)
      return wake_;
#else
      return nullptr;
#endif
    }

    void signal(Time now = Clock::now()) noexcept {
      const auto us = stamp(now);
      const auto previous = until_.exchange(us + 140'000, std::memory_order_relaxed);
#if defined(_WIN32)
      if (wake_ && previous <= us) {
        SetEvent(wake_);
      }
#else
      (void) previous;
#endif
    }

    [[nodiscard]] bool recent(Time now = Clock::now()) const noexcept {
      const auto end = until_.load(std::memory_order_relaxed);
      return end != 0 && stamp(now) < end;
    }

    [[nodiscard]] bool rapid_pan(Time now = Clock::now()) const noexcept {
      return stamp(now) < rapid_until_.load(std::memory_order_relaxed);
    }

    void clear() noexcept {
      held_.store(0, std::memory_order_relaxed);
      until_.store(0, std::memory_order_relaxed);
      rapid_until_.store(0, std::memory_order_relaxed);
#if defined(_WIN32)
      if (wake_) {
        ResetEvent(wake_);
      }
#endif
    }

    // Wrap the real sinks once at session setup. Authority checks and OS
    // injection remain in their original paths.
    void observe(bridge::VspHostInputSinks &sinks) {
      const auto wheel = [this](auto &sink) {
        if (sink) {
          sink = [this, cb = std::move(sink)](uint8_t track, int32_t delta) {
            if (delta) {
              signal();
            }
            cb(track, delta);
          };
        }
      };
      wheel(sinks.on_horizontal_scroll);
      wheel(sinks.on_vertical_scroll);
      const auto drag = [this](auto &sink) {
        if (sink) {
          sink = [this, cb = std::move(sink)](uint8_t track, int32_t x, int32_t y) {
            if (held_.load(std::memory_order_relaxed)) {
              signal();
            }
            cb(track, x, y);
          };
        }
      };
      drag(sinks.on_relative_mouse);
      drag(sinks.on_absolute_mouse);
      if (sinks.on_mouse_button) {
        sinks.on_mouse_button = [this, cb = std::move(sinks.on_mouse_button)](uint8_t track, int button, bool up) {
          if (button >= 1 && button <= 5) {
            unsigned bit = 1U << button;
            if (up) {
              held_.fetch_and(~bit, std::memory_order_relaxed);
            } else {
              held_.fetch_or(bit, std::memory_order_relaxed);
            }
          }
          cb(track, button, up);
        };
      }
      if (sinks.on_touch_frame) {
        sinks.on_touch_frame = [this, cb = std::move(sinks.on_touch_frame), previous = uint64_t {}, finger = uint32_t {}, x = 0.f, y = 0.f](const quic::TouchFramePacket &packet) mutable {
          // Use the interval between input samples, never the arrival interval
          // of a network batch. Only the pump thread owns the previous point.
          const auto ts = packet.info.client_ts_us;
          if (packet.contacts.size() == 1 && packet.contacts.front().tool_type == VSP_TOUCH_TOOL_FINGER) {
            const auto &point = packet.contacts.front();
            if (point.phase == VSP_TOUCH_PHASE_MOVE && finger == point.pointer_id &&
                previous && ts > previous && ts - previous <= 60'000) {
              const float travel = std::max(std::abs(point.norm_x - x), std::abs(point.norm_y - y));
              // At 3200x2136 and 100 fps a quarter viewport/s already
              // exposes ~68 KiB per frame. Avoid alternating a patch and a
              // full video frame in the same pan. Keep small adjustments
              // eligible, and use a lower exit threshold for the slow tail.
              const auto now = Clock::now();
              const float minimum = rapid_pan(now) ? .125f : .25f;
              if (travel >= .0005f && travel * 1'000'000.f >= minimum * static_cast<float>(ts - previous)) {
                rapid_until_.store(stamp(now) + 180'000, std::memory_order_relaxed);
              }
            }
            previous = point.phase == VSP_TOUCH_PHASE_MOVE || point.phase == VSP_TOUCH_PHASE_DOWN ? ts : 0;
            finger = point.pointer_id;
            x = point.norm_x;
            y = point.norm_y;
          } else {
            previous = 0;
          }
          for (const auto &point : packet.contacts) {
            if (point.phase == VSP_TOUCH_PHASE_MOVE || point.phase == VSP_TOUCH_PHASE_DOWN) {
              signal();
              break;
            }
          }
          cb(packet);
        };
      }
      if (sinks.on_cancel_all_pointers) {
        sinks.on_cancel_all_pointers = [this, cb = std::move(sinks.on_cancel_all_pointers)] {
          clear();
          cb();
        };
      }
    }
  };
}  // namespace vibe::host_daemon
