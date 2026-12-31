/**
 * @file desktop/stage-worker/src/host_video_encoder.h
 * @brief Low-latency zero-B-frame video encoder with per-codec software fallback,
 *        producing H.264 / HEVC Annex-B access units or AV1 low-overhead OBUs.
 */
#pragma once

#include <array>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

#include "host_encoder_settings.h"
#include "host_screen_capture.h"

namespace vibe::host_daemon {

  struct EncodedAccessUnit {
    std::vector<uint8_t> annex_b_bytes;
    bool is_keyframe = false;
    uint32_t encode_dur_us = 0;
    uint32_t convert_dur_us = 0;
    uint32_t experiments_used = 0;
  };

  class HostVideoEncoder {
  public:
    HostVideoEncoder();
    ~HostVideoEncoder();

    HostVideoEncoder(const HostVideoEncoder &) = delete;
    HostVideoEncoder &operator=(const HostVideoEncoder &) = delete;

    bool configure(
      uint32_t width,
      uint32_t height,
      uint32_t fps,
      uint32_t bitrate_kbps,
      bool prefer_hevc = false,
      const CapturedDesktopFrame *source = nullptr,
      uint32_t negotiated_codec = 0,
      const HostEncoderSettings &settings = {},
      bool hdr10 = false
    );

    // VSP codec ids 1, 2 and 3 map to mask bits 0, 1 and 2 respectively.
    struct HardwareSupport {
      // Primary capture input (D3D11, VideoToolbox or X11 BGRA).
      uint32_t codecs = 0;
      uint32_t transforms = 0;
      uint32_t software_codecs = 0;
      // Hardware encoders that have also passed the CPU upload path.
      uint32_t cpu_input_codecs = 0;
      Avc444Support avc444 {};
      uint32_t hdr10_codecs = 0;
      // Per-codec verified D3D11 adapter hints. Never persist or transmit LUIDs.
      std::array<uint64_t, 3> render_adapters {};
    };
    [[nodiscard]] static HardwareSupport probe_support(const HostEncoderSettings &settings = {});
    // Compiled choices for local preferences only. An installed codec does
    // not establish a working device or entitle a peer to use that codec.
    [[nodiscard]] static std::vector<std::string> available_vendors();
    // Check each registered backend once, outside the capture/encode loop.
    [[nodiscard]] static const std::vector<std::string> &working_vendors();
    [[nodiscard]] static uint32_t probe_hardware_codecs() { return probe_support().codecs; }
    void update_bitrate_kbps(uint32_t bitrate_kbps) noexcept;
    [[nodiscard]] uint32_t bitrate_recommendation() const noexcept;
    void request_idr() noexcept;
    [[nodiscard]] bool refresh_due() const noexcept;
    void swap(HostVideoEncoder &other) noexcept { impl_.swap(other.impl_); }

#if defined(_WIN32)
    uint64_t prepare_snapshot(ID3D11Texture2D *source, ID3D11Texture2D *cache);
#endif
    bool encode_bgra_frame(const CapturedDesktopFrame &src, EncodedAccessUnit &out_au);

    // A Linux VAAPI upload still consumes BGRA from the CPU capturer.
    [[nodiscard]] bool uses_gpu_input() const noexcept;
    [[nodiscard]] uint64_t adapter_luid() const noexcept;
    [[nodiscard]] bool is_hardware_encoder() const noexcept;
    [[nodiscard]] bool is_open() const noexcept;
    [[nodiscard]] std::string active_encoder_name() const;
    // Normalized preferences used at open, independent of driver support.
    [[nodiscard]] HostEncoderSettings active_settings() const;
    [[nodiscard]] uint32_t configured_width() const noexcept;
    [[nodiscard]] uint32_t configured_height() const noexcept;

    [[nodiscard]] static std::string probe_working_encoder_label(bool prefer_hevc = false,
      const HostEncoderSettings &settings = {});

  private:
    static std::string probe_cpu_input(uint32_t codec, const HostEncoderSettings &settings, bool hardware_only);
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };

}  // namespace vibe::host_daemon
