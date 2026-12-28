#pragma once
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <string_view>

namespace vibe::host_daemon {
  // At high pixel rates AMF's AVC/HEVC ultra-low-latency preset can
  // quantize the first desktop image heavily. Permit a larger keyframe
  // only with a suitable rate, retaining the same VBV and frame deadlines.
  inline constexpr bool amf_desktop_detail(bool av1, uint32_t width, uint32_t height, uint32_t fps, int64_t bps) noexcept {
    return !av1 && uint64_t(width) * height >= 2560ULL * 1440 && fps >= 90 && bps >= 40'000'000;
  }

  // The live congestion target belongs to the session, not the codec instance.
  // A caller changing the user limit also supplies a new ABR directive.
  class EncoderBitrate {
    uint32_t configured_ = 0;
    uint32_t recommendation_ = 0;

    static constexpr uint32_t clamp(uint32_t kbps) noexcept {
      return std::clamp(kbps, 1500U, 250000U);
    }

  public:
    void recommend(uint32_t kbps) noexcept {
      recommendation_ = clamp(kbps);
    }

    void opened(uint32_t limit) noexcept {
      configured_ = clamp(limit);
    }

    [[nodiscard]] bool matches(uint32_t limit) const noexcept {
      return configured_ == clamp(limit);
    }

    [[nodiscard]] uint32_t recommendation() const noexcept {
      return recommendation_;
    }

    [[nodiscard]] uint32_t for_limit(uint32_t limit) const noexcept {
      const auto ceiling = clamp(limit);
      return recommendation_ ? std::min(ceiling, recommendation_) : ceiling;
    }

    [[nodiscard]] uint32_t current() const noexcept {
      return configured_ ? for_limit(configured_) : recommendation_ ? recommendation_ :
                                                                      20000U;
    }
  };

  // A rate recommendation is not evidence that the driver changed the output.
  // Keep the configured ceiling independent of the last hardware command.
  class EncoderRateControl {
  public:
    enum class Change {
      None,
      Update,
      Reopen
    };

    void opened(uint32_t rate, uint64_t now, bool replacing = false) noexcept {
      fixed_driver_ = replacing && (fixed_driver_ || over_ || rejected_);
      applied_ = rate;
      changed_ = now;
      pending_ = retry_ = check_at_ = bytes_ = 0;
      samples_ = direction_ = 0;
      over_ = rejected_ = confirming_ = false;
    }

    static int reservoir(int64_t bps, int fps, bool constrained = false) noexcept {
      if (constrained) {
        return static_cast<int>(std::min<int64_t>(bps * 8 / 100, 16'000'000));
      }
      return static_cast<int>(std::min<int64_t>(
        std::clamp((16 * bps) / fps, bps / 12, bps / 8),
        16'000'000
      ));
    }

    Change decide(std::string_view encoder, uint32_t target, uint32_t limit, uint64_t now) noexcept {
      if (!applied_ || now < retry_) {
        return Change::None;
      }
      if (over_ || rejected_) {
        return Change::Reopen;
      }
      const bool down = target < applied_;
      const bool top = target == limit && target > applied_;
      // Coalesce the healthy 78% startup ramp. Each NVENC reset may force
      // an IDR, and QSV resets the hardware session's rate control.
      const unsigned dir = down ? 1 : 2;
      if (target == applied_ || (!top && (down ? target * 100 > applied_ * 90 : target * 100 < applied_ * 125))) {
        direction_ = 0;
        return Change::None;
      }
      if (direction_ != dir) {
        direction_ = dir;
        pending_ = now;
      }
      const bool drastic = target * 2 <= applied_;
      const uint64_t settle = down ? (drastic ? 60'000 : target * 4 <= applied_ * 3 ? 130'000 :
                                                                                      500'000) :
                                     (top ? 200'000 : 360'000);
      const uint64_t hold = down ? (drastic ? 140'000 : 300'000) : 650'000;
      if (now - pending_ < settle || now - changed_ < hold) {
        return Change::None;
      }
      // FFmpeg submits the VAAPI rate-control parameters when opening the
      // hardware context. Updating AVCodecContext alone leaves the old cap.
      return encoder.ends_with("_amf") || encoder.ends_with("_mf") || encoder.ends_with("_vaapi") || fixed_driver_ ? Change::Reopen : Change::Update;
    }

    void updated(uint32_t rate, uint64_t now) noexcept {
      const bool check = rate < applied_;
      opened(rate, now);
      if (check) {
        check_at_ = now;
      }
      confirming_ = true;
    }

    void rejected_change() noexcept {
      if (confirming_) {
        rejected_ = true;
      }
    }

    void failed(uint64_t now) noexcept {
      retry_ = now + 1'000'000;
    }

    // Some drivers accept the context fields without updating hardware.
    // Verify a sustained excess, excluding startup, IDRs and short VBR bursts.
    void observe(uint64_t now, std::size_t size, bool key) noexcept {
      confirming_ = false;
      if (!check_at_ || over_) {
        return;
      }
      if (!key) {
        bytes_ += size;
        ++samples_;
      }
      const auto elapsed = now - check_at_;
      if (elapsed < 600'000) {
        return;
      }
      over_ = samples_ >= 6 && bytes_ * 8000 > uint64_t(applied_) * elapsed * 3 / 2;
      check_at_ = now;
      samples_ = 0;
      bytes_ = 0;
    }

  private:
    uint32_t applied_ = 0, samples_ = 0;
    unsigned direction_ = 0;
    uint64_t changed_ = 0, pending_ = 0, retry_ = 0, check_at_ = 0, bytes_ = 0;
    bool over_ = false, confirming_ = false, rejected_ = false, fixed_driver_ = false;
  };
}  // namespace vibe::host_daemon
