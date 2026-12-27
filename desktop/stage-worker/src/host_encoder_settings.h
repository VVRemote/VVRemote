#pragma once

#include <string>
#include <string_view>

namespace vibe::host_daemon {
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
}
