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

  inline std::string canonical_mesh_rule_uri(std::string uri) {
    while (!uri.empty() && (uri.back() == '/' || uri.back() == ' ' || uri.back() == '\t')) uri.pop_back();
    std::size_t start = 0;
    while (start < uri.size() && (uri[start] == ' ' || uri[start] == '\t')) ++start;
    if (start > 0) uri.erase(0, start);
    for (char &ch : uri) if (ch >= 'A' && ch <= 'Z') ch += 'a' - 'A';
    const auto port = uri.rfind(':');
    if (port != std::string::npos && port > 0 && uri[port - 1] == '.') uri.erase(port - 1, 1);
    return uri;
  }

  inline bool official_mesh_server(std::string uri) {
    uri = canonical_mesh_rule_uri(std::move(uri));
    if (uri.empty()) return false;
    std::string_view sv(uri);
    std::string_view scheme = "udp";
    if (const auto pos = sv.find("://"); pos != std::string_view::npos) {
      scheme = sv.substr(0, pos);
      sv.remove_prefix(pos + 3);
    }
    if (!vibe::policy::is_supported_easytier_pipe_scheme(scheme)) return false;
    if (const auto q = sv.find_first_of("/?#"); q != std::string_view::npos) sv = sv.substr(0, q);
    if (const auto at = sv.rfind('@'); at != std::string_view::npos) sv.remove_prefix(at + 1);
    if (sv.empty() || sv.front() == '[') return false;
    std::string_view host = sv;
    if (const auto colon = sv.rfind(':'); colon != std::string_view::npos) {
      host = sv.substr(0, colon);
    }
    while (!host.empty() && host.back() == '.') host.remove_suffix(1);
    constexpr std::string_view seed = vibe::policy::kDefaultEasyTierBootstrapPeer;
    const auto seed_scheme = seed.find("://");
    const std::string_view seed_hp = seed_scheme == std::string_view::npos ? seed : seed.substr(seed_scheme + 3);
    const auto seed_colon = seed_hp.rfind(':');
    const std::string_view seed_domain = seed_colon == std::string_view::npos ? seed_hp : seed_hp.substr(0, seed_colon);
    return host == seed_domain;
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
      if (auto rule = rules->find(uri); rule != rules->end() && *rule == true) {
        eligible.push_back(uri);
        continue;
      }
      const std::string canon = canonical_mesh_rule_uri(uri);
      for (auto it = rules->begin(); it != rules->end(); ++it) {
        if (it.value().is_boolean() && it.value().get<bool>() && canonical_mesh_rule_uri(it.key()) == canon) {
          eligible.push_back(uri);
          break;
        }
      }
    }
    return eligible;
  }

  inline bool is_valid_server_pubkey_hex(std::string_view hex) {
    if (hex.size() != 64) return false;
    for (char ch : hex) {
      if (!((ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f'))) return false;
    }
    return true;
  }

  inline nlohmann::json active_server_pubkeys(
    const nlohmann::json &config, const std::vector<std::string> &active
  ) {
    nlohmann::json pins = nlohmann::json::object();
    const auto saved = config.find("easytier_saved_servers");
    if (saved == config.end() || !saved->is_array()) return pins;
    for (const auto &entry : *saved) {
      if (!entry.is_object()) continue;
      const std::string raw_uri = entry.value("uri", std::string{});
      if (raw_uri.empty() || official_mesh_server(raw_uri)) continue;
      const std::string canon = canonical_mesh_rule_uri(raw_uri);
      std::string matched;
      for (const auto &u : active) {
        if (!official_mesh_server(u) && canonical_mesh_rule_uri(u) == canon) {
          matched = u;
          break;
        }
      }
      if (matched.empty()) continue;
      std::string hex = entry.value("serverPubkeyHex", std::string{});
      if (hex.empty()) hex = entry.value("server_pubkey_hex", std::string{});
      if (is_valid_server_pubkey_hex(hex)) pins[matched] = hex;
    }
    return pins;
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
