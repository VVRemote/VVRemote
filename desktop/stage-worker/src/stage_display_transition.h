#pragma once
#include "stage_preferences.h"

#include <chrono>
#include <cstdint>

namespace vibe::stage {
  // Windows can submit blank frames while the display topology settles.
  // Use the negotiated output and normal presentation progress, no readback.
  class StageDisplayTransition {
    using Time = std::chrono::steady_clock::time_point;
    Time first_ {};
    unsigned frames_ = 0;
    bool pending_ = false;

  public:
    enum Phase {
      Off,
      Creating,
      Switching
    };

    void start(uint64_t host, const StagePreferences &prefs, unsigned w, unsigned h) {
      frames_ = 0;
      const bool mismatch = w != ((host >> 32) & 65535) || h != ((host >> 16) & 65535);
      pending_ = !(host & (1ULL << 49)) && (prefs.privacy_screen || prefs.secondary ||
                                            (host & (1ULL << 48)) || (prefs.display == "virtual" && mismatch));
    }

    void cancel() {
      pending_ = false;
    }

    void presented(Time now) {
      if (!pending_) {
        return;
      }
      if (frames_++ == 0) {
        first_ = now;
      }
    }

    Phase phase(Time now) {
      if (pending_ && !frames_) {
        return Creating;
      }
      if (pending_ && (now - first_ >= std::chrono::milliseconds(2800) ||
                       (frames_ >= 4 && now - first_ >= std::chrono::milliseconds(400)))) {
        cancel();
      }
      return pending_ ? Switching : Off;
    }
  };
}  // namespace vibe::stage
