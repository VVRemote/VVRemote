#pragma once

#include <algorithm>
#include <string>
#include <string_view>

namespace vibe::host_daemon {
  [[nodiscard]] inline int clamp_encoder_qp(int qp) noexcept {
    return std::clamp(qp, 10, 51);
  }

  [[nodiscard]] inline const char *normalize_nvenc_preset(std::string_view preset) noexcept {
    if (preset == "1" || preset == "p1" || preset == "P1") return "p1";
    if (preset == "3" || preset == "p3" || preset == "P3") return "p3";
    if (preset == "5" || preset == "p5" || preset == "P5") return "p5";
    if (preset == "7" || preset == "p7" || preset == "P7") return "p7";
    return "p1";
  }

  [[nodiscard]] inline const char *normalize_qsv_preset(std::string_view preset) noexcept {
    if (preset == "veryfast") return "veryfast";
    if (preset == "faster") return "faster";
    if (preset == "medium") return "medium";
    return "veryfast";
  }

  [[nodiscard]] inline const char *normalize_amd_quality(std::string_view quality) noexcept {
    if (quality == "speed") return "speed";
    if (quality == "balanced") return "balanced";
    if (quality == "quality") return "quality";
    return "speed";
  }

  template<class Json>
  inline bool host_codec_allowed(const Json &config, const char *key) {
    const auto it = config.find(key);
    return it == config.end() || (*it != "1" && *it != 1);
  }

  // Immutable for the life of a negotiated stream, including a prepared
  // encoder for an in-session codec switch.
  struct HostEncoderSettings {
    std::string vendor = "auto";
    std::string nvenc_preset = "p1";
    std::string qsv_preset = "veryfast";
    std::string amd_quality = "speed";
    int qp = 20;

    bool operator==(const HostEncoderSettings &) const = default;

    [[nodiscard]] bool accepts(std::string_view name) const noexcept {
      // A software fallback must still encode the negotiated codec. Never
      // try a different hardware vendor after an explicit selection.
      if (vendor == "auto") return true;
      if (name == "libx264" || name == "libopenh264" || name == "libx265" ||
          name == "libsvtav1" || name == "libaom-av1" || name == "librav1e") return true;
      if (vendor == "nvenc") return name.ends_with("_nvenc");
      if (vendor == "qsv") return name.ends_with("_qsv");
      if (vendor == "amd") return name.ends_with("_amf");
      if (vendor == "vaapi") return name.ends_with("_vaapi");
      if (vendor == "vt") return name.ends_with("_videotoolbox");
      return false;
    }
  };

  [[nodiscard]] inline HostEncoderSettings sanitize_encoder_settings(const HostEncoderSettings &raw) {
    return HostEncoderSettings {
      .vendor = raw.vendor.empty() ? std::string("auto") : raw.vendor,
      .nvenc_preset = normalize_nvenc_preset(raw.nvenc_preset),
      .qsv_preset = normalize_qsv_preset(raw.qsv_preset),
      .amd_quality = normalize_amd_quality(raw.amd_quality),
      .qp = clamp_encoder_qp(raw.qp),
    };
  }
}
