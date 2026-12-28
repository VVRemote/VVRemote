#pragma once

#include <chrono>

#if defined(VIBE_HAS_FFMPEG)
extern "C" {
  #include <libavutil/error.h>
}
#endif

namespace vibe::stage {

  // A repair can outlive the first successfully decoded frame. If the GPU
  // was busy or admission failed, an idle desktop still needs a new picture.
  class StageVideoRepair {
    using Time = std::chrono::steady_clock::time_point;
    Time retry_at_ {};
    bool active_ = false, requested_ = false;

  public:
    bool active() const noexcept { return active_; }

    void start(Time now, bool immediate = true) noexcept {
      if (!active_ || (immediate && !requested_)) {
        retry_at_ = now + std::chrono::milliseconds(immediate ? 0 : 900);
        active_ = true;
      }
    }

    bool due(Time now) noexcept {
      if (!active_ || now < retry_at_) return false;
      // Rust already retries lost feedback. Only re-arm a silent stream.
      retry_at_ = now + std::chrono::milliseconds(requested_ ? 2200 : 900);
      requested_ = true;
      return true;
    }

    void reset() noexcept { *this = {}; }
  };

#if defined(VIBE_HAS_FFMPEG)
  // Backpressure leaves the packet unconsumed. Drain before resubmitting it
  // once, registering its PTS only after FFmpeg accepts it.
  template<class Send, class Receive, class Accepted>
  int submit_video_packet(Send send, Receive receive, Accepted accepted) {
    const auto drain = [&]() {
      int rc;
      do { rc = receive(); } while (rc == 0);
      return rc == AVERROR(EAGAIN) ? 0 : rc;
    };
    int rc = send();
    if (rc == AVERROR(EAGAIN)) {
      if (const int error = drain()) return error;
      rc = send();
    }
    if (rc < 0) return rc;
    accepted();
    return drain();
  }

  class DecoderReferences {
    bool needs_key_ = false;
    unsigned device_faults_ = 0;

  public:
    bool accepts(bool key) const noexcept { return key || !needs_key_; }
    bool use_software() const noexcept { return needs_key_ && device_faults_ >= 2; }

    void reject(bool hardware, int rc) noexcept {
      needs_key_ = true;
      // A malformed packet is not evidence that the device failed.
      if (hardware && (rc == AVERROR_EXTERNAL || rc == AVERROR(EIO) ||
                       rc == AVERROR(ENODEV) || rc == AVERROR(ENOSYS))) {
        ++device_faults_;
      }
    }

    // A delayed decoder may need a delta after accepting the recovery IDR.
    void accepted() noexcept { needs_key_ = false; }
    void decoded() noexcept { device_faults_ = 0; }
  };
#endif
}  // namespace vibe::stage
