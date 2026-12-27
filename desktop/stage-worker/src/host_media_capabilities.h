/**
 * @file desktop/stage-worker/src/host_media_capabilities.h
 * @brief Runtime host media capability collection, caching, and FFI publication for `vv-host-daemon`.
 */
#pragma once

#include "host_video_encoder.h"
#include "src/vibe_quic/vibe_quic_ffi.h"

#include <cstdint>
#include <nlohmann/json.hpp>
#include <optional>
#include <string>

namespace vibe::host_daemon {

  constexpr uint32_t kVspCodecBitH264 = 1U << 0;
  constexpr uint32_t kVspCodecBitHevc = 1U << 1;
  constexpr uint32_t kVspCodecBitAv1 = 1U << 2;
  constexpr uint32_t kVspKnownCodecsMask = kVspCodecBitH264 | kVspCodecBitHevc | kVspCodecBitAv1;

  struct HostMediaCapabilitySnapshot {
    uint32_t supported_codecs_mask = kVspCodecBitH264;
    uint32_t hw_codecs_mask = 0U;
    bool hdr10_capable = false;
    bool dynamic_hdr_capable = false;
    uint8_t max_bit_depth = 8U;
  };

  struct HostMediaProbeInputs {
    uint32_t hw_codecs_mask = 0U;
    uint32_t sw_codecs_mask = kVspCodecBitH264;
    bool capture_hdr10_capable = false;
    uint8_t capture_max_bit_depth = 8U;
    bool capture_dynamic_hdr = false;
    std::string hevc_mode = "0";
    std::string av1_mode = "0";
  };

  [[nodiscard]] inline HostMediaCapabilitySnapshot resolve_host_media_capabilities(
    const HostMediaProbeInputs &in
  ) noexcept {
    uint32_t hw = in.hw_codecs_mask & kVspKnownCodecsMask;
    uint32_t sw = in.sw_codecs_mask & kVspKnownCodecsMask;
    uint32_t supported = hw | sw;

    if (in.hevc_mode == "1") {
      supported &= ~kVspCodecBitHevc;
      hw &= ~kVspCodecBitHevc;
    }
    if (in.av1_mode == "1") {
      supported &= ~kVspCodecBitAv1;
      hw &= ~kVspCodecBitAv1;
    }
    if (supported == 0U) {
      supported = kVspCodecBitH264;
      hw = 0U;
    }
    hw &= supported;

    const bool hevc_10bit = ((supported & kVspCodecBitHevc) != 0U) &&
                            in.hevc_mode != "1" && in.hevc_mode != "2";
    const bool av1_10bit = ((supported & kVspCodecBitAv1) != 0U) &&
                           in.av1_mode != "1" && in.av1_mode != "2";
    const bool hdr10 = in.capture_hdr10_capable && in.capture_max_bit_depth >= 10U &&
                       (hevc_10bit || av1_10bit);
    const bool dyn_hdr = hdr10 && in.capture_dynamic_hdr;

    return HostMediaCapabilitySnapshot {
      .supported_codecs_mask = supported,
      .hw_codecs_mask = hw,
      .hdr10_capable = hdr10,
      .dynamic_hdr_capable = dyn_hdr,
      .max_bit_depth = static_cast<uint8_t>(hdr10 ? 10U : 8U),
    };
  }

  class HostMediaCapabilityCache {
  public:
    template <class Probe = decltype(&HostVideoEncoder::probe_support)>
    HostVideoEncoder::HardwareSupport probe_hardware(Probe probe = HostVideoEncoder::probe_support) {
      if (!cached_hw_) {
        cached_hw_ = probe();
      }
      return *cached_hw_;
    }

    void invalidate() noexcept {
      cached_hw_.reset();
    }

    template <class Probe = decltype(&HostVideoEncoder::probe_support)>
    HostMediaCapabilitySnapshot resolve(
      const nlohmann::json &config,
      bool direct_input,
      const std::string &probed_encoder_label,
      Probe probe = HostVideoEncoder::probe_support
    ) {
      const auto hw = probe_hardware(probe);
      HostMediaProbeInputs in {};
      in.hevc_mode = config.value("hevc_mode", std::string("0"));
      in.av1_mode = config.value("av1_mode", std::string("0"));
      const bool sw_h264_ok = !probed_encoder_label.empty() && probed_encoder_label != "unavailable";
      in.sw_codecs_mask = sw_h264_ok ? kVspCodecBitH264 : 0U;

#if defined(_WIN32)
      const std::string cap = config.value("capture", std::string("auto"));
      in.hw_codecs_mask = hw.codecs & kVspKnownCodecsMask;
      in.capture_hdr10_capable = direct_input && cap != "gdi";
      in.capture_max_bit_depth = in.capture_hdr10_capable ? 10U : 8U;
#elif defined(__APPLE__)
      (void) direct_input;
      // ScreenCaptureKit captures 8-bit 420v sRGB/BT.709; VideoToolbox probes H.264 & HEVC only.
      in.hw_codecs_mask = hw.codecs & (kVspCodecBitH264 | kVspCodecBitHevc);
      in.capture_hdr10_capable = false;
      in.capture_max_bit_depth = 8U;
#else
      (void) direct_input;
      // Linux X11 captures 8-bit BGRA SDR; no VAAPI hardware encoder path yet.
      in.hw_codecs_mask = hw.codecs & kVspKnownCodecsMask;
      in.capture_hdr10_capable = false;
      in.capture_max_bit_depth = 8U;
#endif
      in.capture_dynamic_hdr = false;
      last_ = resolve_host_media_capabilities(in);
      return last_;
    }

    int publish(
      uint64_t server_handle,
      const nlohmann::json &config,
      bool direct_input,
      const std::string &probed_encoder_label
    ) {
      const auto snap = resolve(config, direct_input, probed_encoder_label);
      if (server_handle == 0U) return -1;
      return vibe_server_set_host_media_capabilities(
        server_handle,
        snap.supported_codecs_mask,
        snap.hw_codecs_mask,
        snap.hdr10_capable ? 1U : 0U,
        snap.dynamic_hdr_capable ? 1U : 0U,
        snap.max_bit_depth
      );
    }

    [[nodiscard]] const HostMediaCapabilitySnapshot &last() const noexcept { return last_; }

  private:
    std::optional<HostVideoEncoder::HardwareSupport> cached_hw_;
    HostMediaCapabilitySnapshot last_ {};
  };

}  // namespace vibe::host_daemon
