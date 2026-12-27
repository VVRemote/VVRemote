#pragma once

#include <array>
#include <cstdint>
#include <memory>
#include <string>

namespace vibe::host_daemon {
  // Windows reports DPI as offsets from the monitor's recommended step.
  struct DisplayScaleRange {
    static constexpr std::array<int, 12> steps {
      100,
      125,
      150,
      175,
      200,
      225,
      250,
      300,
      350,
      400,
      450,
      500
    };
    int minimum = 0, current = 0, maximum = 0;

    constexpr bool valid() const noexcept {
      return minimum <= 0 && maximum >= 0 && minimum <= current && current <= maximum &&
             int64_t(maximum) - minimum < static_cast<int64_t>(steps.size());
    }

    constexpr int percent() const noexcept {
      return valid() ? steps[current - minimum] : 0;
    }

    constexpr int limit() const noexcept {
      return valid() ? steps[maximum - minimum] : 0;
    }

    constexpr bool relative(int percent, int &out) const noexcept {
      if (!valid()) {
        return false;
      }
      for (int index = 0; index <= maximum - minimum; ++index) {
        if (steps[index] == percent) {
          out = index + minimum;
          return true;
        }
      }
      return false;
    }
  };

  struct DisplayScaleSnapshot {
    uint32_t current = 0, original = 0, maximum = 0, virtual_display = 0, output = 0;
  };

  struct ScaleRecovery {
    uint32_t original = 0, applied = 0;
    enum class Action {
      Keep,
      Discard,
      Restore
    };

    constexpr Action action(DisplayScaleRange live, bool same_physical_monitor) const noexcept {
      if (!same_physical_monitor || !live.valid()) {
        return Action::Keep;
      }
      // Do not undo a subsequent choice made in Windows Display Settings.
      if (original == applied || applied != uint32_t(live.percent())) {
        return Action::Discard;
      }
      int relative = 0;
      return original <= 500 && live.relative(int(original), relative) ? Action::Restore : Action::Keep;
    }
  };

  class HostDisplayScale {
  public:
    HostDisplayScale(const std::wstring &device, bool is_virtual, bool recover = false);
    ~HostDisplayScale();
    HostDisplayScale(const HostDisplayScale &) = delete;
    HostDisplayScale &operator=(const HostDisplayScale &) = delete;

    bool request(int percent, uint32_t output, DisplayScaleSnapshot &state) noexcept;

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };
}  // namespace vibe::host_daemon
