#pragma once

#include "host_audio_streamer.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace vibe::host_daemon::mac_audio {
  // Four 10 ms blocks. Never keep a ScreenCaptureKit sample buffer alive
  // while encoding or sending. All accesses use the capture bridge mutex.
  class StereoPcmQueue {
  public:
    static constexpr std::size_t frames = 480;
    static constexpr std::size_t capacity = 4 * frames;
    using Block = std::array<float, 2 * frames>;

    [[nodiscard]] bool enabled() const noexcept {
      return mode_ == HostAudioRoutingTarget::ActiveControllerOnly ||
             mode_ == HostAudioRoutingTarget::ActiveBoth;
    }

    [[nodiscard]] bool mute() const noexcept {
      return mode_ == HostAudioRoutingTarget::ActiveControllerOnly ||
             mode_ == HostAudioRoutingTarget::HoldHostMuteOnly;
    }

    [[nodiscard]] bool ready() const noexcept {
      return count_ >= frames;
    }

    [[nodiscard]] uint64_t revision() const noexcept {
      return revision_;
    }

    bool route(HostAudioRoutingTarget mode, uint64_t session) noexcept {
      if (mode_ == mode && session_ == session) {
        return false;
      }
      mode_ = mode;
      session_ = session;
      clear();
      return true;
    }

    void attach(const void *source) noexcept {
      source_ = source;
      clear();
    }

    void detach(const void *source) noexcept {
      if (source_ == source) {
        attach(nullptr);
      }
    }

    // A single buffer is stereo interleaved. Two buffers are planar L/R.
    bool push(const void *source, const float *first, const float *second, std::size_t n) noexcept {
      if (!source || source_ != source || !enabled() || !first || !n) {
        return false;
      }
      if (n > capacity) {
        const auto excess = n - capacity;
        first += second ? excess : 2 * excess;
        if (second) {
          second += excess;
        }
        n = capacity;
      }
      if (count_ + n > capacity) {
        head_ = (head_ + count_ + n - capacity) % capacity;
        count_ = capacity - n;
      }
      const auto start = (head_ + count_) % capacity;
      if (second) {
        for (std::size_t i = 0; i < n; ++i) {
          const auto pos = 2 * ((start + i) % capacity);
          samples_[pos] = first[i];
          samples_[pos + 1] = second[i];
        }
      } else {
        const auto part = std::min(n, capacity - start);
        std::memcpy(samples_.data() + 2 * start, first, 2 * part * sizeof(float));
        if (n > part) {
          std::memcpy(samples_.data(), first + 2 * part, 2 * (n - part) * sizeof(float));
        }
      }
      count_ += n;
      return ready();
    }

    bool pop(Block &out) noexcept {
      if (!ready()) {
        return false;
      }
      const auto part = std::min(frames, capacity - head_);
      std::memcpy(out.data(), samples_.data() + 2 * head_, part * 2 * sizeof(float));
      if (part < frames) {
        std::memcpy(out.data() + 2 * part, samples_.data(), (frames - part) * 2 * sizeof(float));
      }
      head_ = (head_ + frames) % capacity;
      count_ -= frames;
      return true;
    }

  private:
    void clear() noexcept {
      count_ = head_ = 0;
      ++revision_;
    }

    HostAudioRoutingTarget mode_ = HostAudioRoutingTarget::StandbyRestore;
    const void *source_ = nullptr;
    uint64_t revision_ = 0;
    uint64_t session_ = 0;
    std::array<float, capacity * 2> samples_ {};
    std::size_t head_ = 0;
    std::size_t count_ = 0;
  };
}  // namespace vibe::host_daemon::mac_audio
