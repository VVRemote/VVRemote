#pragma once

#include "host_video_encoder.h"
#include "performance_features.h"
#include <string_view>
#include <nlohmann/json.hpp>
#include <optional>

namespace vibe::host_daemon {
  // Host policy contains only capabilities. Ignore retired per-host switches
  // when loading configuration or processing a generic settings patch.
  class HostExperiments {
    std::optional<HostVideoEncoder::HardwareSupport> hardware_;
    bool hdr10_capable_ = false;

  public:
    static constexpr bool retired(std::string_view key) noexcept {
      for (const auto name : video::experiment::keys) if (key == name) return true;
      return false;
    }

    [[nodiscard]] bool hdr10_capable() const noexcept { return hdr10_capable_; }

    template <class Probe>
    uint32_t offer(const nlohmann::json &config, bool automatic, bool direct, Probe probe) {
      namespace xp = video::experiment;
      uint32_t options = xp::all, mask = 1, hdr10_mask = 0;
#if defined(__APPLE__) && defined(VIBE_HAS_FFMPEG)
      // ScreenCaptureKit provides native 420v surfaces. None of the D3D11
      // damage, projection or incremental patch paths apply to this source.
      options = direct ? xp::codec_auto : 0;
#elif !defined(_WIN32) || !defined(VIBE_HAS_FFMPEG)
      // CPU-only capturers cannot promise the GPU projection or damage map.
      options = 0;
      (void)direct;
#else
      if (!direct)
        options &=
            ~(xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center | xp::codec_auto);
#endif
      if (!automatic) options &= ~(xp::codec_auto | xp::multi_rect | xp::move_rect | xp::detail_refine);
      if (options & (xp::parallel_damage | xp::fused_color | xp::codec_auto)) {
        if (!hardware_) hardware_ = probe();
        constexpr uint32_t transforms = xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center;
        options &= ~transforms | (hardware_->transforms & transforms);
        if (!(hardware_->codecs & 7U)) options &= ~(transforms | xp::codec_auto);
      }
      if (options & xp::codec_auto) {
        mask = hardware_->codecs & 7;
        hdr10_mask = hardware_->hdr10_codecs & 6;
        if (config.value("hevc_mode", std::string("0")) == "1") {
          mask &= ~2u;
          hdr10_mask &= ~2u;
        }
        if (config.value("av1_mode", std::string("0")) == "1") {
          mask &= ~4u;
          hdr10_mask &= ~4u;
        }
        hdr10_mask &= mask;
        if (!mask) {
          options &= ~xp::codec_auto;
          mask = 1;
          hdr10_mask = 0;
        }
      }
      hdr10_capable_ = hdr10_mask != 0;
      return options | (mask << 16) | (hdr10_mask << 20);
    }
  };
} // namespace vibe::host_daemon
