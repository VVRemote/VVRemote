#pragma once

#include <cstddef>
#include <cstdint>
#include <span>
#include <string_view>

namespace vibe::host_daemon {
  inline bool hardware_candidate(std::string_view name) noexcept {
    // Media Foundation may silently select a software transform.
    return name.ends_with("_nvenc") || name.ends_with("_amf") || name.ends_with("_qsv") ||
           name.ends_with("_vaapi") || name.ends_with("_videotoolbox") || name.ends_with("_v4l2m2m");
  }

  // These are candidates, not capabilities. Each negotiated track has its
  // own fallbacks so an HEVC or AV1 track can never silently turn into AVC.
  inline std::span<const char *const> encoder_candidates(uint32_t codec) {
    static constexpr const char *avc[] = {
#if defined(__linux__)
      "h264_nvenc",
      "h264_qsv",
      "h264_vaapi",
      "h264_amf",
      "h264_v4l2m2m",
#elif defined(_WIN32)
      "h264_nvenc",
      "h264_amf",
      "h264_qsv",
      "h264_mf",
#endif
      "libx264",
      "libopenh264",
    };
    static constexpr const char *hevc[] = {
#if defined(__linux__)
      "hevc_nvenc",
      "hevc_qsv",
      "hevc_vaapi",
      "hevc_amf",
#elif defined(_WIN32)
      "hevc_nvenc",
      "hevc_amf",
      "hevc_qsv",
      "hevc_mf",
#endif
      "libx265",
    };
    static constexpr const char *av1[] = {
#if defined(__linux__)
      "av1_nvenc",
      "av1_qsv",
      "av1_vaapi",
      "av1_amf",
#elif defined(_WIN32)
      "av1_nvenc",
      "av1_amf",
      "av1_qsv",
#endif
      // Queued software encoders such as SVT-AV1 cannot provide one
      // immediate access unit per submitted desktop image.
      "libaom-av1",
    };
    switch (codec) {
      case 1:
        return avc;
      case 2:
        return hevc;
      case 3:
        return av1;
      default:
        return {};
    }
  }

  inline bool independent_refresh(std::span<const uint8_t> data, uint32_t codec) {
    if (codec == 3) {
      // Low-overhead AV1 OBUs. A fresh decoder must see a sequence header
      // before the keyframe. Do not scan the payload for Annex B markers.
      bool sequence = false;
      while (!data.empty()) {
        const uint8_t header = data.front();
        const auto bytes = (header & 4U) ? 2U : 1U;
        if ((header & 0x81U) || data.size() < bytes) {
          return false;
        }
        data = data.subspan(bytes);
        uint64_t size = data.size();
        if (header & 2U) {
          size = 0;
          for (unsigned shift = 0;; shift += 7) {
            if (shift >= 56 || data.empty()) {
              return false;
            }
            const auto value = data.front();
            data = data.subspan(1);
            size |= uint64_t(value & 127U) << shift;
            if (!(value & 128U)) {
              break;
            }
          }
        }
        if (size > data.size()) {
          return false;
        }
        const auto type = (header >> 3) & 15U;
        if (type == 1 && size) {
          sequence = true;
        }
        if (type == 3 || type == 6) {
          return sequence && size;
        }
        data = data.subspan(static_cast<std::size_t>(size));
      }
      return false;
    }
    const bool hevc = codec == 2;
    bool vps = !hevc, sps = false, pps = false;
    for (std::size_t i = 0; i + 3 < data.size(); ++i) {
      if (data[i] || data[i + 1] || data[i + 2] != 1) {
        continue;
      }
      const int type = hevc ? (data[i + 3] >> 1) & 63 : data[i + 3] & 31;
      if (hevc && type == 32) {
        vps = true;
      }
      if (type == (hevc ? 33 : 7)) {
        sps = true;
      }
      if (type == (hevc ? 34 : 8)) {
        pps = true;
      }
      if (hevc ? type < 32 : (type >= 1 && type <= 5)) {
        return vps && sps && pps && (hevc ? type == 19 || type == 20 : type == 5);
      }
    }
    return false;
  }
}  // namespace vibe::host_daemon
