#pragma once

#include "src/vsp_network_policy.h"
#include <nlohmann/json.hpp>
#include <string>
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

  inline std::vector<std::string> active_relay_peers(
    const nlohmann::json &config, const std::vector<std::string> &active
  ) {
    std::vector<std::string> eligible;
    const auto rules = config.find("easytier_server_relay_rules");
    if (config.value("easytier_p2p_only", false) || !config.value("easytier_enable_relay", true) ||
        rules == config.end() || !rules->is_object()) return eligible;
    for (const auto &uri : active) {
      if (uri == vibe::policy::kDefaultEasyTierBootstrapPeer) continue;
      if (auto rule = rules->find(uri); rule != rules->end() && *rule == true) eligible.push_back(uri);
    }
    return eligible;
  }

  // Migrate only the original single built-in entry, once. User-defined
  // servers, empty lists, and mixed lists must not acquire extra peers.
  inline void migrate_mesh_defaults(nlohmann::json &config) {
    if (config.contains("vv_mesh_defaults_version")) return;
    config["vv_mesh_defaults_version"] = 1;
    if (config.value("easytier_peers", std::string{}) != "tcp://public.easytier.top:11010") return;
    config["easytier_peers"] = std::string(vibe::policy::kDefaultEasyTierBootstrapPeer);
    if (config.contains("easytier_server_relay_rules") && config["easytier_server_relay_rules"].is_object()) {
      config["easytier_server_relay_rules"].erase("tcp://public.easytier.top:11010");
    }
  }

}  // namespace vibe::host_daemon
