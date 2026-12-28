#pragma once

#include <algorithm>
#include <optional>
#include <string>
#include <string_view>

namespace vibe::host_daemon {
  [[nodiscard]] constexpr int clamp_encoder_qp(int qp) noexcept {
    return std::clamp(qp, 10, 51);
  }

  [[nodiscard]] constexpr const char *normalize_nvenc_preset(std::string_view preset) noexcept {
    constexpr const char *values[] = {"p1", "p2", "p3", "p4", "p5", "p6", "p7"};
    if (preset.starts_with('p') || preset.starts_with('P')) {
      preset.remove_prefix(1);
    }
    if (preset.size() != 1 || preset.front() < '1' || preset.front() > '7') {
      return "p1";
    }
    return values[preset.front() - '1'];
  }

  [[nodiscard]] constexpr const char *normalize_qsv_preset(std::string_view preset) noexcept {
    for (auto value : {"veryfast", "faster", "fast", "medium", "slow", "slower", "veryslow"}) {
      if (preset == value) {
        return value;
      }
    }
    return "veryfast";
  }

  [[nodiscard]] constexpr const char *normalize_amd_quality(std::string_view quality) noexcept {
    for (auto value : {"speed", "balanced", "quality"}) {
      if (quality == value) {
        return value;
      }
    }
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
    // Only impose a quantizer floor for an explicit setting. Unconfigured
    // sessions keep the codec's existing low-latency rate control.
    std::optional<int> qp {};

    bool operator==(const HostEncoderSettings &) const = default;

    [[nodiscard]] bool accepts(std::string_view name) const noexcept {
      // A software fallback must still encode the negotiated codec. Never
      // try a different hardware vendor after an explicit selection.
      if (vendor == "auto") {
        return true;
      }
      if (name == "libx264" || name == "libopenh264" || name == "libx265" ||
          name == "libsvtav1" || name == "libaom-av1" || name == "librav1e") {
        return true;
      }
      if (vendor == "nvenc") {
        return name.ends_with("_nvenc");
      }
      if (vendor == "qsv") {
        return name.ends_with("_qsv");
      }
      if (vendor == "amd") {
        return name.ends_with("_amf");
      }
      if (vendor == "vaapi") {
        return name.ends_with("_vaapi");
      }
      if (vendor == "vt") {
        return name.ends_with("_videotoolbox");
      }
      return false;
    }
  };

  [[nodiscard]] inline HostEncoderSettings sanitize_encoder_settings(const HostEncoderSettings &raw) {
    return HostEncoderSettings {
      .vendor = raw.vendor.empty() ? std::string("auto") : raw.vendor,
      .nvenc_preset = normalize_nvenc_preset(raw.nvenc_preset),
      .qsv_preset = normalize_qsv_preset(raw.qsv_preset),
      .amd_quality = normalize_amd_quality(raw.amd_quality),
      .qp = raw.qp ? std::optional<int> {clamp_encoder_qp(*raw.qp)} : std::nullopt,
    };
  }
}  // namespace vibe::host_daemon
