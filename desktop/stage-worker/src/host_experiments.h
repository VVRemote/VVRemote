#pragma once

#include "host_video_encoder.h"
#include "performance_features.h"

#include <nlohmann/json.hpp>
#include <optional>
#include <string_view>

namespace vibe::host_daemon {
  // Host policy contains only capabilities. Ignore retired per-host switches
  // when loading configuration or processing a generic settings patch.
  class HostExperiments {
    std::optional<HostEncoderSettings> settings_;
    HostVideoEncoder::HardwareSupport support_ {};

  public:
    struct Offer {
      uint32_t options = 0;
      uint32_t software_codecs = 0;
      uint32_t available_codecs = 0;

      uint32_t hardware_codecs() const noexcept {
        return (options >> 16) & 7;
      }

      uint32_t video_codecs() const noexcept {
        return hardware_codecs() | software_codecs;
      }
    };

    static constexpr bool retired(std::string_view key) noexcept {
      for (const auto name : video::experiment::keys) {
        if (key == name) {
          return true;
        }
      }
      return false;
    }

    template<class Probe>
    Offer offer(const nlohmann::json &config, const HostEncoderSettings &settings, bool direct, bool capture, Probe probe, [[maybe_unused]] bool x11_damage = false) {
      namespace xp = video::experiment;
      if (!capture) {
        // Returning from a lost output or revoked capture permission may
        // select a different adapter. Never reuse the disconnected probe.
        settings_.reset();
        support_ = {};
        return {};
      }
      if (!settings_ || *settings_ != settings) {
        support_ = probe(settings);
        settings_ = settings;
      }
      uint32_t mask = 7;
      uint32_t hardware = support_.codecs;
      uint32_t options = 0;
#if defined(__APPLE__)
      // ScreenCaptureKit provides native 420v surfaces. None of the D3D11
      // damage, projection or incremental patch paths apply to this source.
      mask &= 3u;
      if (!direct) {
        hardware = 0;
      }
      options = xp::codec_auto;
#elif defined(_WIN32)
      hardware = (direct ? hardware : 0) | support_.cpu_input_codecs;
      options = xp::multi_rect | xp::move_rect | xp::detail_refine;
      if (direct && support_.codecs) {
        constexpr uint32_t transforms = xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center;
        options |= support_.transforms & transforms;
      }
      if (direct) {
        options |= xp::codec_auto;
      }
#else
      // X11 supplies CPU pixels even to a hardware encoder.
      (void) direct;
      options = xp::codec_auto;
      if (x11_damage) {
        options |= xp::multi_rect | xp::detail_refine;
      }
#endif
      const auto available = (hardware | support_.software_codecs) & mask;
      if (!host_codec_allowed(config, "hevc_mode")) {
        mask &= ~2u;
      }
      if (!host_codec_allowed(config, "av1_mode")) {
        mask &= ~4u;
      }
      hardware &= mask;
      const uint32_t software = support_.software_codecs & mask;
      if (!(hardware | software)) {
        return {0, 0, available};
      }
      if (!hardware) {
        options &= ~xp::codec_auto;
      }
#if defined(_WIN32)
      if (!(support_.codecs & mask)) {
        options &= ~(xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center);
      }
#endif
      if (settings.vendor != "auto") {
        options &= ~(xp::codec_auto | xp::multi_rect | xp::move_rect | xp::detail_refine);
      }
      return {options | (hardware << 16), software, available};
    }
  };
}  // namespace vibe::host_daemon
