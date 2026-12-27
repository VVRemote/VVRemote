#pragma once
#include <algorithm>
#include <cstdint>

namespace vibe::host_daemon {
  // At high pixel rates AMF's AVC/HEVC ultra-low-latency preset can
  // quantize the first desktop image heavily. Permit a larger keyframe
  // only with a suitable rate, retaining the same VBV and frame deadlines.
  inline constexpr bool amf_desktop_detail(bool av1, uint32_t width, uint32_t height,
                                           uint32_t fps, int64_t bps) noexcept {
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
    void recommend(uint32_t kbps) noexcept { recommendation_ = clamp(kbps); }
    void opened(uint32_t limit) noexcept { configured_ = clamp(limit); }
    [[nodiscard]] bool matches(uint32_t limit) const noexcept { return configured_ == clamp(limit); }
    [[nodiscard]] uint32_t recommendation() const noexcept { return recommendation_; }
    [[nodiscard]] uint32_t for_limit(uint32_t limit) const noexcept {
      const auto ceiling = clamp(limit);
      return recommendation_ ? std::min(ceiling, recommendation_) : ceiling;
    }
    [[nodiscard]] uint32_t current() const noexcept {
      return configured_ ? for_limit(configured_) : recommendation_ ? recommendation_ : 20000U;
    }
  };
}
