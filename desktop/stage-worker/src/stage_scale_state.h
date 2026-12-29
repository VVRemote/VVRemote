#pragma once
#include "host_display_scale.h"
#include <cstdint>

namespace vibe::stage {
  // Same packed response as Android HostScaleState. The upper 32 bits
  // identify one output generation, not a stable monitor identifier.
  struct StageScale {
    static constexpr auto steps = host_daemon::DisplayScaleRange::steps;
    int current = 0, original = 0, maximum = 0;
    uint32_t output = 0;
    bool virtual_screen = false, applied = false;

    uint32_t width = 0, height = 0;

    static StageScale unpack(uint64_t raw, uint32_t width = 0, uint32_t height = 0) {
      StageScale s{int(raw&1023), int((raw>>10)&1023), int((raw>>20)&1023),
                   uint32_t(raw>>32), bool(raw&(1ULL<<30)), bool(raw&(1ULL<<31))};
      if (!s.output || s.maximum > steps.back() || !s.supports(s.original) || !s.supports(s.current))
        return {};
      if (width && height && width <= 65535 && height <= 65535) {
        s.width = width;
        s.height = height;
      }
      return s;
    }
    bool awaiting_virtual(uint32_t w, uint32_t h) const {
      return !virtual_screen || (width && w && h && (width != w || height != h));
    }
    bool supports(int value) const {
      for (int step : steps) if (step == value && step <= maximum) return true;
      return false;
    }
    int adjacent(int direction) const {
      int prev = current;
      for (int step : steps) {
        if (step > maximum) break;
        if (step == current && direction < 0) return prev;
        if (step > current && direction > 0) return step;
        prev = step;
      }
      return current;
    }
    bool confirms(int target, const StageScale &previous) const {
      return applied && output && output == previous.output && virtual_screen == previous.virtual_screen &&
             current == (target < 0 ? previous.original : target);
    }
  };

  struct StageScaleSession {
    StageScale value;
    uint32_t restored_output = 0;
    unsigned revision = 0;

    void invalidate(bool new_connection = false) {
      ++revision;
      value = {};
      if (new_connection) restored_output = 0;
    }
    // Reading or reopening the menu must never undo a change made at
    // the remote PC. Only restore an explicit preference once per output.
    int restore_once(int saved) {
      if (!value.output || value.output == restored_output) return 0;
      restored_output = value.output;
      return saved && saved != value.current && value.supports(saved) ? saved : 0;
    }
  };
}
