#pragma once

#include <nlohmann/json.hpp>
#include <string>
#include <string_view>

namespace vibe::stage {

  struct MeshTransportFlags {
    bool force_relay = false;
    bool tcp_ws_only = false;
    bool strict_p2p_only = false;
    bool has_relay_peers = false;

    [[nodiscard]] bool skip_udp_prewarm() const noexcept {
      return tcp_ws_only || (force_relay && !strict_p2p_only && has_relay_peers);
    }

    [[nodiscard]] bool allow_initial_relay() const noexcept {
      return !strict_p2p_only && has_relay_peers && (tcp_ws_only || force_relay);
    }
  };

  inline MeshTransportFlags parse_mesh_transport_flags(std::string_view pipe_json) noexcept {
    MeshTransportFlags out;
    if (pipe_json.empty()) return out;
    const auto parsed = nlohmann::json::parse(pipe_json, nullptr, false);
    if (!parsed.is_object()) return out;
    out.strict_p2p_only = parsed.value("strict_p2p_only", false);
    if (const auto it = parsed.find("relay_peers"); it != parsed.end() && it->is_array()) {
      out.has_relay_peers = !it->empty();
    }
    const auto mode = parsed.value("relay_transport_mode", std::string("auto"));
    out.tcp_ws_only = (mode == "tcp_ws_only");
    const bool need_p2p = parsed.value("need_p2p", true);
    out.force_relay = !out.strict_p2p_only && (!need_p2p || out.tcp_ws_only);
    return out;
  }

  inline void apply_initial_relay_catalog_flag(nlohmann::json &catalog, const MeshTransportFlags &flags) {
    if (flags.allow_initial_relay()) {
      catalog["allowSingleSessionRelay"] = true;
    }
  }

}  // namespace vibe::stage
