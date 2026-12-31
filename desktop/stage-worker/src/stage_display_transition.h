#pragma once
#include "stage_preferences.h"
#include "../../../server/Vibepollo/src/vibe_quic/vibe_quic_ffi.h"
#include <algorithm>
#include <chrono>
#include <cstdint>

namespace vibe::stage {
  // Windows can submit blank frames while the display topology settles.
  // Use the negotiated output and normal presentation progress, no readback.
  class StageDisplayTransition {
    using Time = std::chrono::steady_clock::time_point;
    Time first_ {};
    Time wait_limit_ {};
    unsigned frames_ = 0;
    bool pending_ = false, waiting_ = false;
  public:
    enum Phase { Off, Creating, Switching, Waiting };
    void start(uint64_t host, const StagePreferences &prefs) {
      wait_limit_ = {};
      waiting_ = false;
      frames_ = 0;
      pending_ = !(host & VSP_HOST_PRIVACY_UNSUPPORTED) && (prefs.privacy_screen || prefs.secondary ||
          (host & VSP_HOST_PRIVACY_LOCKED) || prefs.display == "virtual");
    }
    void cancel() { pending_ = false; waiting_ = false; }
    void observe_live_mode(uint64_t mode) { waiting_ = (mode & VSP_HOST_DISPLAY_WAIT) != 0; }
    void update_wait(uint64_t mode, Time now, Time &deadline, Time &retry, unsigned &attempts) {
      using namespace std::chrono_literals;
      observe_live_mode(mode);
      if (!waiting_) return;
      if (wait_limit_ == Time{}) wait_limit_ = now + 120s;
      deadline = std::min(wait_limit_, now + 12s);
      retry = now + 900ms;
      attempts = 0;
    }
    void presented(Time now) {
      waiting_ = false;
      if (!pending_) return;
      if (frames_++ == 0) first_ = now;
    }
    Phase phase(Time now) {
      if (waiting_) return Waiting;
      if (pending_ && !frames_) return Creating;
      if (pending_ && (now-first_ >= std::chrono::milliseconds(2800) ||
          (frames_ >= 4 && now-first_ >= std::chrono::milliseconds(400)))) cancel();
      return pending_ ? Switching : Off;
    }
  };
}
