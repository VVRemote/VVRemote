#pragma once

#include "src/vsp_network_policy.h"
#include <nlohmann/json.hpp>
#include <string>
#include <string_view>
#include <vector>

namespace vibe::host_daemon {

  inline std::vector<std::string> split_peer_uris(const std::string &raw) {
    std::vector<std::string> out;
    std::string cur;
    for (char ch : raw) {
      if (ch == ',' || ch == ';' || ch == '\n' || ch == '\r') {
        if (!cur.empty()) {
          out.push_back(cur);
          cur.clear();
        }
      } else if (ch != ' ' && ch != '\t') {
        cur.push_back(ch);
      }
    }
    if (!cur.empty()) {
      out.push_back(cur);
    }
    return out;
  }

  inline bool official_mesh_server(std::string uri) {
    if (!uri.empty() && uri.back() == '/') uri.pop_back();
    for (char &ch : uri) if (ch >= 'A' && ch <= 'Z') ch += 'a' - 'A';
    if (uri.starts_with("tcp://")) uri.replace(0, 3, "udp");
    const auto port = uri.rfind(':');
    if (port != std::string::npos && port > 0 && uri[port - 1] == '.') uri.erase(port - 1, 1);
    return uri == vibe::policy::kDefaultEasyTierBootstrapPeer;
  }

  inline std::vector<std::string> active_relay_peers(
    const nlohmann::json &config, const std::vector<std::string> &active
  ) {
    std::vector<std::string> eligible;
    const auto rules = config.find("easytier_server_relay_rules");
    if (config.value("easytier_p2p_only", false) || !config.value("easytier_enable_relay", true) ||
        rules == config.end() || !rules->is_object()) return eligible;
    for (const auto &uri : active) {
      if (official_mesh_server(uri)) continue;
      if (auto rule = rules->find(uri); rule != rules->end() && *rule == true) eligible.push_back(uri);
    }
    return eligible;
  }

  // 1.0.2 kept all servers in one list. A saved catalog signals that the
  // user has already made a choice in the newer per-server editor.
  inline constexpr int mesh_defaults_version = 2;
  inline void migrate_mesh_defaults(nlohmann::json &config) {
    if (config.value("vv_mesh_defaults_version", 0) >= mesh_defaults_version) return;
    config["vv_mesh_defaults_version"] = mesh_defaults_version;
    if (config.contains("easytier_saved_servers")) return;
    const auto peers = split_peer_uris(config.value("easytier_peers", std::string{}));
    if (peers.empty()) return; // An explicitly empty list remains disabled.
    constexpr auto retired = "tcp://public.easytier.top:11010";
    const bool replace_old = peers.size() == 1 && peers.front() == retired;
    std::string joined(vibe::policy::kDefaultEasyTierBootstrapPeer);
    for (const auto &uri : peers) {
      if (!replace_old && !official_mesh_server(uri)) joined += ", " + uri;
    }
    config["easytier_peers"] = joined;
    if (replace_old && config.contains("easytier_server_relay_rules") && config["easytier_server_relay_rules"].is_object()) {
      config["easytier_server_relay_rules"].erase(retired);
    }
  }

}  // namespace vibe::host_daemon
