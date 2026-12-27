/**
 * @file desktop/stage-worker/src/host_video_encoder.h
 * @brief Low-latency zero-B-frame FFmpeg video encoder (`NVENC -> AMF -> QSV -> VAAPI -> MF -> libx264`)
 *        producing H.264 / HEVC Annex-B access units or AV1 low-overhead OBUs.
 */
#pragma once

#include <cstdint>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "host_screen_capture.h"

namespace vibe::host_daemon {

  struct EncoderPreference {
    std::string vendor = "auto";         // "auto", "nvenc", "qsv", "amd", "vt", "vaapi", "sw"
    std::string nvenc_preset = "1";      // "1".."7" or "p1".."p7"
    std::string qsv_preset = "veryfast"; // "veryfast", "faster", "medium"
    std::string amd_quality = "speed";   // "speed", "balanced", "quality"

    bool operator==(const EncoderPreference &) const = default;
  };

  struct ProbedEncoderCapabilities {
    std::string h264_encoder = "unavailable";
    std::string hevc_encoder = "unavailable";
    std::string av1_encoder = "unavailable";
    bool has_hevc = false;
    bool has_hw_hevc = false;
    bool has_av1 = false;
    bool has_hw_av1 = false;
    std::vector<std::string> available_vendors {"auto", "sw"};
  };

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
      const EncoderPreference &preference = {}
    );

    [[nodiscard]] static std::string normalize_encoder_vendor(std::string_view value);
    [[nodiscard]] static std::string normalize_nvenc_preset(std::string_view value);
    [[nodiscard]] static std::string normalize_qsv_preset(std::string_view value);
    [[nodiscard]] static std::string normalize_amd_quality(std::string_view value);
    [[nodiscard]] static std::vector<const char *> select_encoder_candidates(
      uint32_t negotiated_codec,
      bool prefer_hevc,
      std::string_view vendor
    );
    [[nodiscard]] static bool encoder_matches_vendor(std::string_view encoder_name, std::string_view vendor) noexcept;

    // VSP codec ids 1, 2 and 3 map to mask bits 0, 1 and 2 respectively.
    struct HardwareSupport {
      uint32_t codecs = 0;
      uint32_t transforms = 0;
    };
    [[nodiscard]] static HardwareSupport probe_support();
    [[nodiscard]] static uint32_t probe_hardware_codecs() { return probe_support().codecs; }
    void update_bitrate_kbps(uint32_t bitrate_kbps) noexcept;
    [[nodiscard]] uint32_t bitrate_recommendation() const noexcept;
    void request_idr() noexcept;
    [[nodiscard]] bool refresh_due() const noexcept;
    void swap(HostVideoEncoder &other) noexcept { impl_.swap(other.impl_); }

    bool encode_bgra_frame(const CapturedDesktopFrame &src, EncodedAccessUnit &out_au);

    [[nodiscard]] bool uses_gpu_input() const noexcept;
    [[nodiscard]] bool is_open() const noexcept;
    [[nodiscard]] std::string active_encoder_name() const;
    [[nodiscard]] std::string applied_preset_option() const;
    [[nodiscard]] uint32_t configured_width() const noexcept;
    [[nodiscard]] uint32_t configured_height() const noexcept;

    /// Probes `avcodec_open2` at 640x360 to return the real hardware/software encoder name usable on this machine.
    [[nodiscard]] static std::string probe_working_encoder_label(bool prefer_hevc = false);
    [[nodiscard]] static ProbedEncoderCapabilities probe_encoder_capabilities();

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
  };

}  // namespace vibe::host_daemon
