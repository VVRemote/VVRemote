#pragma once

#include "stage_appearance.h"
#include <cstdint>
#include <string>
#include <nlohmann/json.hpp>

namespace vibe::stage {
  struct StagePreferences {
    HudThemeMode theme = HudThemeMode::System;
    std::string resolution;
    std::string codec = "auto";
    std::string display = "mirror";
    std::string audio_output = "controller";
    bool follow_rate = false;
    bool secondary = false;
    bool stretch = false;
    bool auto_clipboard = true;
    bool render_cursor = true;
    bool direct_touch = true;
    bool gamepad_input = true;
    bool stream_warnings = true;
    bool stats = false;
    bool curtain = false;
    bool privacy_screen = false;
    bool file_drop = true;
    std::string download_dir;
    int experiments = -1;
    int default_experiments = 0;
    int physical_scale = 0;
    int virtual_scale = 0;

    [[nodiscard]] uint32_t audio_output_code() const noexcept {
      if (audio_output == "host") return 1U;
      if (audio_output == "both") return 2U;
      return 0U;
    }

    static const char *audio_output_name(uint32_t code) noexcept {
      if (code == 1U) return "host";
      if (code == 2U) return "both";
      return "controller";
    }

    static StagePreferences parse(const nlohmann::json &j) {
      StagePreferences p;
      if (!j.is_object()) return p;
      p.resolution = j.value("resolution", "");
      p.codec = j.value("codec", "auto");
      p.display = j.value("displayMode", "mirror");
      p.audio_output = j.value("audioOutputMode", "controller");
      if (p.audio_output != "controller" && p.audio_output != "host" && p.audio_output != "both") {
        p.audio_output = "controller";
      }
      p.follow_rate = j.value("fps", 60) == 0;
      p.secondary = j.value("asSecondary", false);
      p.stretch = j.value("stretchToFit", false);
      p.auto_clipboard = j.value("autoSyncClipboard", p.auto_clipboard);
      p.render_cursor = j.value("renderCursor", true);
      p.direct_touch = j.value("directTouch", true);
      p.gamepad_input = j.value("gamepadInput", true);
      p.stream_warnings = j.value("streamWarnings", true);
      p.stats = j.value("showStats", false);
      p.curtain = j.value("privacyCurtain", false);
      p.privacy_screen = j.value("privacyScreen", false);
      p.file_drop = j.value("dragDropTransfer", true);
      p.download_dir = j.value("downloadDir", std::string {});
      p.experiments = j.value("experimentRequests", -1);
      p.physical_scale = j.value("physicalScale", 0);
      p.virtual_scale = j.value("virtualScale", 0);
      return p;
    }

    void apply(nlohmann::json &j, bool hdr, bool mic) const {
      j["preferLocalCursorChannel"] = render_cursor;
      j["preferredCodec"] = codec;
      j["requestHdr10"] = hdr;
      j["requestMicUplink"] = mic;
      j["hasHardwareAec"] = false;
      j["supportsDuplexMicVm"] = mic;
      j["privacyScreen"] = privacy_screen;
      j["privacyCurtain"] = curtain;
      j["audioOutputMode"] = audio_output;
      // The host applies exclusive privacy separately and needs this base mode on unlock.
      j["requestVirtualDisplay"] = secondary || display == "virtual";
      j["virtualDisplayAsSecondary"] = secondary;
      j["adjustPhysicalDisplay"] = !secondary && display == "physical";
      j["stretchToFit"] = stretch;
      j["followHostResolution"] = resolution == "host";
      j["followHostFrameRate"] = follow_rate;
      const int request = experiments < 0 ? default_experiments : experiments;
      j["experimentRequests"] = request >= 0 && request <= 255 ? request : 0;
      if (hdr) {
        j["supportsDesktopPatches"] = false;
        j["desktopOptions"] = 0;
        // Keep the same adapter's supported codecs. A Main-only decoder must
        // never be advertised as a Main10 decoder.
      }
    }
  };
}
