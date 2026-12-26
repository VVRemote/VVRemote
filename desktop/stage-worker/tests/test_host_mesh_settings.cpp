#include "host_mesh_settings.h"
#include "src/easytier/peer_pipe_config_ast.h"

int main() {
  using namespace vibe::host_daemon;
  using nlohmann::json;
  const std::string old = "tcp://public.easytier.top:11010";
  const std::string custom = "udp://node.example.com:12345";
  const std::string official(vibe::policy::kDefaultEasyTierBootstrapPeer);
  json saved{{"easytier_peers", old}, {"easytier_network_name", "fixture"},
             {"easytier_enabled", false}, {"easytier_server_relay_rules", {{old, true}}}};
  migrate_mesh_defaults(saved);
  if (saved.at("easytier_peers") != official || saved.at("easytier_network_name") != "fixture" ||
      saved.at("easytier_enabled") != false || saved.at("easytier_server_relay_rules").contains(old)) return 1;
  saved["easytier_peers"] = old;
  migrate_mesh_defaults(saved);
  if (saved.at("easytier_peers") != old) return 2;
  for (const auto &peers : {custom, old + ", " + custom}) {
    json user{{"easytier_peers", peers}, {"easytier_p2p_only", true}, {"easytier_enabled", false}};
    migrate_mesh_defaults(user);
    migrate_mesh_defaults(user);
    if (user.at("easytier_peers") != official + ", " + peers ||
        user.at("easytier_p2p_only") != true || user.at("easytier_enabled") != false) return 3;
  }
  json optedOut{{"vv_mesh_defaults_version", 1}, {"easytier_peers", custom}, {"easytier_saved_servers", json::array()}};
  migrate_mesh_defaults(optedOut);
  if (optedOut.at("easytier_peers") != custom) return 10;
  json empty{{"easytier_peers", ""}};
  migrate_mesh_defaults(empty);
  if (empty.at("easytier_peers") != "") return 11;
  json previous{{"vv_mesh_defaults_version",1}, {"easytier_peers",custom}, {"easytier_server_relay_rules",{{custom,true}}}};
  migrate_mesh_defaults(previous);
  if (previous.at("easytier_peers") != official + ", " + custom ||
      active_relay_peers(previous, {official, custom}) != std::vector<std::string>{custom}) return 12;
  json alias{{"easytier_peers", "tcp" + official.substr(3) + "/" + ", " + custom}};
  migrate_mesh_defaults(alias);
  if (alias.at("easytier_peers") != official + ", " + custom) return 13;
  if (split_peer_uris(official + ", " + custom) != std::vector<std::string>{official, custom}) return 4;
  const std::string other = "tcp://secondary.invalid:11010";
  json mixed{{"easytier_server_relay_rules", {{official, true}, {other, true}, {custom, false}}}};
  if (!active_relay_peers(mixed, {official, custom}).empty()) return 5;
  if (active_relay_peers(mixed, {official, custom, other}) != std::vector<std::string>{other}) return 6;
  mixed["easytier_p2p_only"] = true;
  if (!active_relay_peers(mixed, {other}).empty()) return 7;
  mixed["easytier_p2p_only"] = false;
  vibe::easytier::EasyTierHostConfig config;
  config.network_name = "fixture";
  config.peers = {official,custom,other};
  config.relay_peers = active_relay_peers(mixed,config.peers);
  const auto wire = vibe::easytier::EasyTierPipeSpecCompiler::compile_pipe_json(config);
  if (!wire || json::parse(*wire).at("relay_peers") != json::array({other})) return 8;
  config.peers.pop_back();
  const auto disabled = vibe::easytier::EasyTierPipeSpecCompiler::compile_pipe_json(config);
  if (!disabled || !json::parse(*disabled).at("relay_peers").empty()) return 9;
  return 0;
}
