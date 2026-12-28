#pragma once

#include "stage_appearance.h"
#include "stage_route_profile.h"
#include "stage_viewport.h"
#include <cstdint>
#include <string>
#include <nlohmann/json.hpp>

namespace vibe::stage {
  struct StagePreferences {
    HudThemeMode theme = HudThemeMode::System;
    std::string resolution;
    int lan_fps = 60;
    int lan_bitrate_kbps = 80000;
    std::string p2p_resolution = "lan";
    int p2p_fps = -1;
    int p2p_bitrate_kbps = 0;
    std::string relay_resolution = "lan";
    int relay_fps = -1;
    int relay_bitrate_kbps = 0;
    std::string codec = "auto";
    bool request_yuv444 = false;
    std::string display = "mirror";
    std::string audio_output = "controller";
    std::string audio_channels = "stereo";
    bool follow_rate = false;
    bool secondary = false;
    bool stretch = false;
    ViewportState viewport {};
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

    [[nodiscard]] bool wants_yuv444(bool hdr) const noexcept {
      return request_yuv444 && !hdr && (codec == "auto" || codec == "h264");
    }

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
      p.lan_fps = j.value("fps", 60);
      p.lan_bitrate_kbps = std::clamp(j.value("bitrateKbps", 80000), 1500, 250000);
      p.p2p_resolution = j.value("p2pResolution", std::string("lan"));
      p.p2p_fps = j.value("p2pFps", -1);
      p.p2p_bitrate_kbps = j.value("p2pBitrateKbps", 0);
      p.relay_resolution = j.value("relayResolution", std::string("lan"));
      p.relay_fps = j.value("relayFps", -1);
      p.relay_bitrate_kbps = j.value("relayBitrateKbps", 0);
      p.codec = j.value("codec", "auto");
      // An unavailable HDR display must not turn a saved HDR preference into
      // a new 4:4:4 request. Explicit H.264 always uses SDR.
      p.request_yuv444 = j.value("requestYuv444", false) && (p.codec == "h264" || !j.value("enableHdr10", false));
      p.display = j.value("displayMode", "mirror");
      p.audio_output = j.value("audioOutputMode", "controller");
      if (p.audio_output != "controller" && p.audio_output != "host" && p.audio_output != "both") {
        p.audio_output = "controller";
      }
      p.audio_channels = j.contains("audioChannelLayout")
        ? j.value("audioChannelLayout", std::string("stereo"))
        : j.value("audioChannels", std::string("stereo"));
      if (p.audio_channels != "stereo" && p.audio_channels != "5.1" && p.audio_channels != "7.1") {
        p.audio_channels = "stereo";
      }
      p.follow_rate = p.lan_fps == 0;
      p.secondary = j.value("asSecondary", false);
      p.stretch = j.value("stretchToFit", false);
      p.viewport.mode = parse_viewport_mode(j.value("viewportMode", "auto"), p.stretch);
      p.viewport.zoom_percent = std::clamp(j.value("viewportZoomPercent", 100), 50, 200);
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

    [[nodiscard]] const std::string &raw_resolution_for_tier(int tier) const noexcept {
      return tier == kRouteTierRelay ? relay_resolution : (tier == kRouteTierP2p ? p2p_resolution : resolution);
    }

    [[nodiscard]] int raw_fps_for_tier(int tier) const noexcept {
      return tier == kRouteTierRelay ? relay_fps : (tier == kRouteTierP2p ? p2p_fps : lan_fps);
    }

    [[nodiscard]] int raw_bitrate_for_tier(int tier) const noexcept {
      return tier == kRouteTierRelay ? relay_bitrate_kbps
        : (tier == kRouteTierP2p ? p2p_bitrate_kbps : lan_bitrate_kbps);
    }

    [[nodiscard]] const std::string &effective_resolution_for_tier(int tier) const noexcept {
      const auto &raw = raw_resolution_for_tier(tier);
      return (tier != kRouteTierLan && (raw.empty() || raw == "lan")) ? resolution : raw;
    }

    [[nodiscard]] int effective_fps_for_tier(int tier) const noexcept {
      const int raw = raw_fps_for_tier(tier);
      return (tier != kRouteTierLan && raw < 0) ? lan_fps : raw;
    }

    [[nodiscard]] int effective_bitrate_for_tier(int tier) const noexcept {
      const int raw = raw_bitrate_for_tier(tier);
      return (tier != kRouteTierLan && raw >= 1500) ? std::clamp(raw, 1500, 250000) : lan_bitrate_kbps;
    }

    void resolve_post_connect_mode(
      int route_cost, uint64_t host_mode, uint32_t mon_w, uint32_t mon_h,
      uint32_t &active_w, uint32_t &active_h, uint32_t &active_fps_x100
    ) const noexcept {
      const int tier = route_cost_to_tier(route_cost);
      const std::string &eff_res = effective_resolution_for_tier(tier);
      const int eff_fps = effective_fps_for_tier(tier);
      const uint32_t hw = (host_mode >> 32) & 65535U, hh = (host_mode >> 16) & 65535U, rate = host_mode & 65535U;
      if (eff_res == "host" && hw >= 320U && hw <= 4096U && hh >= 240U && hh <= 4096U) {
        active_w = hw & ~1U; active_h = hh & ~1U;
      } else if (eff_res == "native" && mon_w >= 320U && mon_h >= 240U) {
        active_w = mon_w & ~1U; active_h = mon_h & ~1U;
      } else {
        uint32_t pw = 0, ph = 0;
        if (parse_w_x_h(eff_res, pw, ph)) { active_w = pw; active_h = ph; }
      }
      if (eff_fps == 0 && rate >= 1500U && rate <= 24000U) active_fps_x100 = rate;
      else if (eff_fps > 0) active_fps_x100 = static_cast<uint32_t>(std::clamp(eff_fps * 100, 1500, 24000));
    }

    [[nodiscard]] bool has_route_profiles() const noexcept {
      return (!p2p_resolution.empty() && p2p_resolution != "lan") || p2p_fps >= 0 || p2p_bitrate_kbps >= 1500
          || (!relay_resolution.empty() && relay_resolution != "lan") || relay_fps >= 0 || relay_bitrate_kbps >= 1500;
    }

    void resolve_launch_profile(int route, uint64_t host_mode, uint32_t mon_w, uint32_t mon_h,
                                uint64_t plan, uint32_t &w, uint32_t &h, uint32_t &fps_x100,
                                uint32_t &target_kbps) const noexcept {
      resolve_post_connect_mode(route,host_mode,mon_w,mon_h,w,h,fps_x100);
      // The path can change between StartSession and the first route sample.
      // The plan contains the logical desktop size actually sent at startup.
      const uint32_t sent_w = (plan >> 16) & 65535U, sent_h = (plan >> 32) & 65535U;
      if (sent_w >= 320 && sent_h >= 240) { w = sent_w; h = sent_h; }
      // Without a catalog override the requested ceiling stays authoritative.
      // The transport consumes the initial ABR rate independently of this UI.
      if (has_route_profiles())
        target_kbps = uint32_t(effective_bitrate_for_tier(route_cost_to_tier(route)));
    }

    void apply(nlohmann::json &j, bool hdr, bool mic, uint32_t monitor_w = 0, uint32_t monitor_h = 0) const {
      j["preferLocalCursorChannel"] = render_cursor;
      j["preferredCodec"] = codec;
      j["requestHdr10"] = hdr;
      j["requestYuv444"] = wants_yuv444(hdr);
      j["requestMicUplink"] = mic;
      j["hasHardwareAec"] = false;
      j["supportsDuplexMicVm"] = mic;
      j["privacyScreen"] = privacy_screen;
      j["privacyCurtain"] = curtain;
      j["audioOutputMode"] = audio_output;
      j["audioChannelLayout"] = audio_channels;
      // The host applies exclusive privacy separately and needs this base mode on unlock.
      j["requestVirtualDisplay"] = secondary || display == "virtual";
      j["virtualDisplayAsSecondary"] = secondary;
      j["adjustPhysicalDisplay"] = !secondary && display == "physical";
      j["stretchToFit"] = stretch;
      j["followHostResolution"] = resolution == "host";
      j["followHostFrameRate"] = follow_rate;
      if (has_route_profiles()) {
        j["lanProfile"] = build_route_tier_catalog_json(
          effective_resolution_for_tier(kRouteTierLan), effective_fps_for_tier(kRouteTierLan),
          effective_bitrate_for_tier(kRouteTierLan), monitor_w, monitor_h);
        j["p2pProfile"] = build_route_tier_catalog_json(
          effective_resolution_for_tier(kRouteTierP2p), effective_fps_for_tier(kRouteTierP2p),
          effective_bitrate_for_tier(kRouteTierP2p), monitor_w, monitor_h);
        j["relayProfile"] = build_route_tier_catalog_json(
          effective_resolution_for_tier(kRouteTierRelay), effective_fps_for_tier(kRouteTierRelay),
          effective_bitrate_for_tier(kRouteTierRelay), monitor_w, monitor_h);
      }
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
