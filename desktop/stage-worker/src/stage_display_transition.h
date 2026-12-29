#pragma once
#include "stage_preferences.h"
#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"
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
    enum Phase { Off, Creating, Switching };
    void start(uint64_t host, const StagePreferences &prefs) {
      frames_ = 0;
      pending_ = !(host & VSP_HOST_PRIVACY_UNSUPPORTED) && (prefs.privacy_screen || prefs.secondary ||
          (host & VSP_HOST_PRIVACY_LOCKED) || prefs.display == "virtual");
    }
    void cancel() { pending_ = false; }
    void presented(Time now) {
      if (!pending_) return;
      if (frames_++ == 0) first_ = now;
    }
    Phase phase(Time now) {
      if (pending_ && !frames_) return Creating;
      if (pending_ && (now-first_ >= std::chrono::milliseconds(2800) ||
          (frames_ >= 4 && now-first_ >= std::chrono::milliseconds(400)))) cancel();
      return pending_ ? Switching : Off;
    }
  };
}
