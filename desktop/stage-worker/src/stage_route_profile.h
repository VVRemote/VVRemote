#pragma once

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <string>
#include <string_view>
#include <nlohmann/json.hpp>

namespace vibe::stage {

  constexpr int kRouteTierLan = 0;
  constexpr int kRouteTierP2p = 1;
  constexpr int kRouteTierRelay = 2;

  inline int route_cost_to_tier(int route_cost) noexcept {
    if (route_cost >= 2) {
      return kRouteTierRelay;
    }
    // ffi_abr uses the P2P offer while a tunnel peer is still resolving (-2).
    // A missing connection (-1) keeps the ordinary LAN fallback.
    if (route_cost == 1 || route_cost == -2) {
      return kRouteTierP2p;
    }
    return kRouteTierLan;
  }

  inline bool parse_w_x_h(std::string_view spec, uint32_t &out_w, uint32_t &out_h) noexcept {
    const auto x_pos = spec.find('x');
    if (x_pos == std::string_view::npos || x_pos == 0 || x_pos + 1 >= spec.size()) {
      return false;
    }
    char *end_w = nullptr;
    char *end_h = nullptr;
    const std::string w_str(spec.substr(0, x_pos));
    const std::string h_str(spec.substr(x_pos + 1));
    const unsigned long w = std::strtoul(w_str.c_str(), &end_w, 10);
    const unsigned long h = std::strtoul(h_str.c_str(), &end_h, 10);
    if (end_w == w_str.c_str() || end_h == h_str.c_str()) {
      return false;
    }
    if (w < 320UL || w > 7680UL || h < 240UL || h > 4320UL) {
      return false;
    }
    out_w = static_cast<uint32_t>(w) & ~1U;
    out_h = static_cast<uint32_t>(h) & ~1U;
    return true;
  }

  inline nlohmann::json build_route_tier_catalog_json(
    const std::string &tier_res,
    int tier_fps,
    int tier_bitrate_kbps,
    uint32_t monitor_w,
    uint32_t monitor_h
  ) {
    nlohmann::json obj = nlohmann::json::object();
    if (!tier_res.empty() && tier_res != "lan") {
      const bool follow_host = (tier_res == "host");
      obj["followHostResolution"] = follow_host;
      if (!follow_host) {
        uint32_t w = 0, h = 0;
        if (tier_res == "native" && monitor_w >= 320U && monitor_h >= 240U) {
          w = monitor_w & ~1U;
          h = monitor_h & ~1U;
        } else {
          (void) parse_w_x_h(tier_res, w, h);
        }
        if (w >= 320U && h >= 240U) {
          obj["width"] = w;
          obj["height"] = h;
        }
      }
    }
    if (tier_fps >= 0) {
      const bool follow_rate = (tier_fps == 0);
      obj["followHostFrameRate"] = follow_rate;
      if (!follow_rate) {
        obj["fpsX100"] = std::clamp(tier_fps * 100, 1500, 24000);
      }
    }
    if (tier_bitrate_kbps >= 1500) {
      obj["bitrateKbps"] = std::clamp(tier_bitrate_kbps, 1500, 250000);
    }
    return obj;
  }

}  // namespace vibe::stage
