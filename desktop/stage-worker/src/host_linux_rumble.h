#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <climits>
#include <cstdint>
#include <optional>
#include <utility>

namespace vibe::host_daemon {
  // uinput delegates effect timing to userspace. Keep one mixer per virtual
  // controller, including when no input packets arrive during playback.
  class LinuxRumble {
  public:
    using Clock = std::chrono::steady_clock;
    using Motors = std::pair<uint16_t, uint16_t>;  // strong (low), weak (high)
    static constexpr unsigned capacity = 16;

    void upload(unsigned id, Motors motors, uint16_t delay_ms, uint16_t length_ms,
                Clock::time_point now) noexcept {
      if (id >= capacity) return;
      auto &e = effects_[id];
      // Updating a running effect replaces its remaining playback. A completed
      // effect must wait for an explicit new EV_FF play event.
      const int count = e.remaining(now);
      e = {motors, delay_ms, length_ms, now, count, true};
    }

    void erase(unsigned id) noexcept {
      if (id < capacity) effects_[id] = {};
    }

    void play(unsigned id, int count, Clock::time_point now) noexcept {
      if (id >= capacity || !effects_[id].loaded) return;
      auto &e = effects_[id];
      e.start = now;
      e.count = count > 0 ? count : 0;
    }

    void gain(int level) noexcept { gain_ = std::clamp(level, 0, 65535); }

    // poll(2) timeout following the last sample. Keep an absolute deadline
    // so input traffic between polls cannot postpone a transition.
    int timeout_ms(Clock::time_point now) const noexcept {
      if (!deadline_) return -1;
      if (*deadline_ <= now) return 0;
      const auto ms = std::chrono::ceil<std::chrono::milliseconds>(*deadline_ - now).count();
      return ms > INT_MAX ? INT_MAX : static_cast<int>(ms);
    }

    std::optional<Motors> sample(Clock::time_point now) noexcept {
      using std::chrono::milliseconds;
      deadline_.reset();
      auto schedule = [this](Clock::time_point when) {
        if (!deadline_ || when < *deadline_) deadline_ = when;
      };
      uint32_t strong = 0, weak = 0;
      for (auto &e : effects_) {
        if (!e.count) continue;
        const int remaining = e.remaining(now);
        if (!remaining) {
          e.count = 0;
          continue;
        }
        const auto completed = int64_t(e.count - remaining);
        const auto begins = e.start + milliseconds(completed * (e.delay + e.length) + e.delay);
        if (now < begins) {
          schedule(begins);
          continue;
        }
        if (e.length) {
          // Contiguous repeats need only one wakeup at the final stop.
          const auto span = int64_t(e.length) * (e.delay ? 1 : remaining);
          schedule(begins + milliseconds(std::min<int64_t>(span, INT_MAX)));
        }
        strong += e.motors.first;
        weak += e.motors.second;
      }
      auto scaled = [this](uint32_t value) -> uint16_t {
        const auto v = uint64_t(value) * gain_ / 65535;
        return static_cast<uint16_t>(v > 65535 ? 65535 : v);
      };
      const Motors out {scaled(strong), scaled(weak)};
      if (out == last_) return std::nullopt;
      last_ = out;
      return out;
    }

  private:
    struct Effect {
      Motors motors {};
      uint16_t delay = 0, length = 0;
      Clock::time_point start {};
      int count = 0;
      bool loaded = false;

      int64_t elapsed(Clock::time_point now) const noexcept {
        return std::chrono::duration_cast<std::chrono::milliseconds>(now - start).count();
      }

      int remaining(Clock::time_point now) const noexcept {
        // Zero length plays until explicitly stopped, even with a delay.
        if (!count || !length || now < start) return count;
        const auto completed = elapsed(now) / (delay + length);
        return completed >= count ? 0 : count - static_cast<int>(completed);
      }
    };
    std::array<Effect, capacity> effects_ {};
    std::optional<Clock::time_point> deadline_;
    uint32_t gain_ = 65535;
    Motors last_ {};
  };
}
