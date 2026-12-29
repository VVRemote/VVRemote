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
    std::optional<HostEncoderSettings> settings_;
    HostVideoEncoder::HardwareSupport support_ {};
    bool hdr10_capable_ = false;

  public:
    const auto &render_adapters() const noexcept { return support_.render_adapters; }

    struct Offer {
      uint32_t options = 0;
      uint32_t software_codecs = 0;
      uint32_t available_codecs = 0;
      Avc444Support avc444 {};
      uint32_t hardware_codecs() const noexcept { return (options >> 16) & 7; }
      uint32_t video_codecs() const noexcept { return hardware_codecs() | software_codecs; }
      // Keep the extra wire bits out of the local three-bit codec masks.
      uint32_t wire_options() const noexcept { return options | (avc444.nvenc ? 1u << 24 : 0u); }
      uint32_t wire_software() const noexcept { return software_codecs | (avc444.software ? 1u << 8 : 0u); }
    };

    static constexpr bool retired(std::string_view key) noexcept {
      for (const auto name : video::experiment::keys) if (key == name) return true;
      return false;
    }

    [[nodiscard]] bool hdr10_capable() const noexcept { return hdr10_capable_; }

    template <class Probe>
    Offer offer(const nlohmann::json &config, const HostEncoderSettings &settings,
                bool direct, bool capture, Probe probe, [[maybe_unused]] bool x11_damage = false) {
      namespace xp = video::experiment;
      if (!capture) {
        // Returning from a lost output or revoked capture permission may
        // select a different adapter. Never reuse the disconnected probe.
        settings_.reset();
        support_ = {};
        hdr10_capable_ = false;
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
      if (!direct) hardware = 0;
      options = xp::codec_auto;
#elif defined(_WIN32)
      if (!settings.adapter_luid) hardware = (direct ? hardware : 0) | support_.cpu_input_codecs;
      options = xp::multi_rect | xp::move_rect | xp::detail_refine;
      if (direct && support_.codecs) {
        constexpr uint32_t transforms = xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center;
        options |= support_.transforms & transforms;
      }
      if (direct) options |= xp::codec_auto;
#else
      // X11 supplies CPU pixels even to a hardware encoder.
      (void)direct;
      options = xp::codec_auto;
      if (x11_damage) options |= xp::multi_rect | xp::detail_refine;
#endif
      const auto soft = settings.adapter_luid ? 0u : support_.software_codecs;
      const auto available = (hardware | soft) & mask;
      if (!host_codec_allowed(config, "hevc_mode")) mask &= ~2u;
      if (!host_codec_allowed(config, "av1_mode")) mask &= ~4u;
      hardware &= mask;
      const uint32_t software = soft & mask;
      if (!(hardware | software)) {
        hdr10_capable_ = false;
        return {0, 0, available};
      }
      if (!hardware) options &= ~xp::codec_auto;
      uint32_t hdr10_mask = 0;
#if defined(_WIN32)
      if (!(support_.codecs & mask))
        options &= ~(xp::parallel_damage | xp::frame_reuse | xp::fused_color | xp::fixed_center);
      else if (direct && settings.vendor != "sw")
        hdr10_mask = support_.hdr10_codecs & 6u & mask & hardware;
#endif
      if (settings.vendor != "auto")
        options &= ~(xp::codec_auto | xp::multi_rect | xp::move_rect | xp::detail_refine);
      hdr10_capable_ = hdr10_mask != 0;
      Avc444Support avc444 {};
#if defined(_WIN32) || defined(__linux__)
      avc444.software = (software & 1u) && support_.avc444.software;
      avc444.nvenc = !settings.adapter_luid && (hardware & 1u) && support_.avc444.nvenc;
#endif
      return {options | (hardware << 16) | (hdr10_mask << 20), software, available, avc444};
    }
  };
} // namespace vibe::host_daemon
