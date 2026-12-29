#include "host_mesh_settings.h"
#include "host_mesh_status.h"
#include <chrono>
#include <condition_variable>
#include <thread>
#include "host_lan_selection.h"
#include "host_pairing_status.h"
#include "host_client_records.h"
#include "host_state_snapshot.h"
#include "src/easytier/peer_pipe_config_ast.h"

namespace {
  using namespace vibe::host_daemon::lan;

  // Synthetic connected adapters only. Neither local networking nor routes
  // on the machine running the test participate.
  constexpr bool chooses_lan_address() {
    Candidate wired{0x0a141e09, true, 25, 24};
    Candidate alias{0x0a141d09, true, 25, 24};
    Candidate wifi{0xc0a80109, true, 20, 24};
    Candidate host_only{0xc0a88901, false, 1, 24};
    Candidate bridge{0xc0a80208, false, 5, 24};
    wired.consider_gateway(0x0a141e01, 5);
    alias.consider_gateway(0x0a141e01, 5);
    wifi.consider_gateway(0xc0a80101, 20);
    bridge.consider_gateway(0xc0a80201, 0);
    Selection first, reversed;
    for (auto c : {host_only, wifi, alias, wired, bridge}) first.consider(c);
    for (auto c : {bridge, wired, alias, wifi, host_only}) reversed.consider(c);
    if (first.address() != wired.address || reversed.address() != wired.address) return false;
    Selection fallback;
    for (uint32_t ip : {0x7f000001u,0xa9fe0102u,0x0a900109u,0x0a7e0109u,0xc6120001u,0x64400001u})
      fallback.consider({ip, true, 1, 24});
    if (fallback.address()) return false;
    fallback.consider(host_only);
    fallback.consider(bridge);
    if (fallback.address()!=bridge.address) return false;
    fallback.consider(alias);
    return fallback.address()==alias.address;
  }
  static_assert(chooses_lan_address());

  // Synthetic snapshots and injected responses only. No FFI or sockets.
  int check_mesh_status() {
    using namespace std::chrono_literals;
    using namespace vibe::host_daemon::mesh_status;
    using nlohmann::json;
    json report{{"strict_p2p_only", true}, {"reachable_peers", json::array()}};
    auto &peers = report["reachable_peers"];
    const auto caller = std::this_thread::get_id();
    int calls = 0;
    const auto one = [&](const char *, int, uint32_t, char *) {
      calls += std::this_thread::get_id() == caller ? 1 : 10;
      return -1;
    };
    if (!checked_peers(report, one).empty() || calls) return 111;
    peers.push_back(nullptr);
    peers.push_back({{"virtual_ipv4", ""}});
    peers.push_back({{"peer_id", 1U}, {"virtual_ipv4", "192.0.2.1"}, {"rtt_us", 8500U},
                     {"link_kind", "MeteredRelay"}, {"route_kind", "Relay"}});
    const auto single = checked_peers(report, one);
    if (calls != 1 || single.size() != 1 || single[0]["rtt_ms"] != 9 ||
        single[0]["route_kind"] != "Unknown" || single[0]["vsp_reachable"] != false ||
        single != checked_peers(report, nullptr)) return 112;
    for (unsigned i = 2; i <= 8; ++i) {
      peers.push_back({{"peer_id", i}, {"virtual_ipv4", "192.0.2." + std::to_string(i)},
                       {"link_kind", "PunchedP2p"}, {"route_kind", "Direct"}, {"rtt_us", 4000U}});
    }

    std::mutex mutex;
    std::condition_variable ready;
    unsigned active = 0, peak = 0, queries = 0;
    bool valid = true, release = false, later_done = false;
    const auto query = [&](const char *target, int iface, uint32_t timeout, char *key) {
      std::unique_lock lock(mutex);
      ++queries;
      peak = std::max(peak, ++active);
      ready.notify_all();
      const std::string ep(target);
      const auto id = ep.at(8) - '0';
      if (iface != 0 || timeout != 900U || id < 1 || id > 8 ||
          ep != "192.0.2." + std::to_string(id) + ":47999") valid = false;
      // Complete the first row after another one to exercise ordered assembly.
      if (!ready.wait_for(lock, 5s, [&] { return release && (id != 1 || later_done); })) valid = false;
      if (id != 1) later_done = true;
      --active;
      ready.notify_all();
      std::fill_n(key, 64, static_cast<char>('a' + id));
      return id == 2 ? -1 : id * 1000;
    };
    auto first = std::async(std::launch::async, [&] { return checked_peers(report, query); });
    {
      std::unique_lock lock(mutex);
      if (!ready.wait_for(lock, 3s, [&] { return active >= 4; })) valid = false;
    }
    // A second RPC (different callback type) must use the same four slots.
    std::promise<void> started;
    auto waiting = started.get_future();
    auto second = std::async(std::launch::async, [&] {
      started.set_value();
      return checked_peers(report, [&](const char *ep, int nic, uint32_t ms, char *key) {
        return query(ep, nic, ms, key);
      });
    });
    waiting.wait();
    {
      std::unique_lock lock(mutex);
      if (ready.wait_for(lock, 30ms, [&] { return active > 4; })) valid = false;
      release = true;
      ready.notify_all();
    }
    const auto rows = first.get();
    if (second.get() != rows || !valid || peak != 4 || active || queries != 16 || rows.size() != 8) return 113;
    for (int id = 1; id <= 8; ++id) {
      const auto &row = rows.at(id - 1);
      const auto key = id == 2 ? std::string{} : std::string(64, static_cast<char>('a' + id));
      if (row.at("peer_id") != id || row.at("vsp_reachable") != (id != 2) ||
          row.at("rtt_ms") != (id == 2 ? 4 : id) || row.at("ed25519_pubkey_hex") != key) return 114;
    }
    return 0;
  }
}

int main() {
  if (const int code = check_mesh_status()) return code;
  using namespace vibe::host_daemon;
  using nlohmann::json;
  const uint64_t attempt = 100000000000001ULL;
  {
    HostClientRecords pending;
    pending.pin = {attempt, "desk tablet"};
    AuthorizedDevices devices;
    const std::string host(64, 'b'), key(64, 'a');
    const json config{{"max_bitrate", 123456}, {"easytier_enabled", false}};
    std::string saved;
    auto save = [&](const AuthorizedDevices &candidate) {
      saved = HostStateSnapshot::encode(true, host, config, candidate, {});
      return true;
    };
    const auto reject = [](const AuthorizedDevices &) { return false; };
    if (pending.enroll(devices, key, 3, attempt, reject) != 0 || !devices.empty() ||
        pending.pin.id != attempt) return 121;
    if (pending.enroll(devices, key, 3, attempt, save) != 3 || pending.pin.id || devices.size() != 1)
      return 122;
    const auto loaded = HostStateSnapshot::decode(saved, json::object(), {});
    if (!loaded.enabled || loaded.fingerprint != host || loaded.clients.size() != 1 ||
        loaded.clients.front().display_name != "desk tablet" || loaded.clients.front().permissions_mask != 3 ||
        loaded.config.at("max_bitrate") != 123456) return 123;
    devices = loaded.clients;
    if (pending.enroll(devices, key, VSP_PERM_ALL_DEFAULT, attempt+1, save) != 3 ||
        devices.front().permissions_mask != 3 || devices.size() != 1) return 124;
    devices.front().permissions_mask = 0;
    if (pending.enroll(devices, key, 3, attempt+2, save) || devices.front().permissions_mask) return 125;
    auto malformed = json::parse(saved);
    malformed["clients"].push_back(json{{"ed25519_pubkey_hex", "short"}});
    try {
      (void)HostStateSnapshot::decode(malformed.dump(), json::object(), {});
      return 126;
    } catch (const std::exception &) {}
  }
  {
    HostClientRecords records;
    AuthorizedDevices clients;
    const std::string key(64, 'a');
    records.invitation = {attempt, client_label("  tablet  ")};
    records.pin = {attempt + 1, "phone"};
    json row{{"ed25519_pubkey_hex",key},{"permissions_mask",3},{"pairing_id",attempt}};
    if (records.merge(clients,row) || !clients.empty()) return 127;
    if (records.enroll(clients, key, 3, attempt, [](const AuthorizedDevices &) { return true; }) != 3 ||
        clients[0].display_name != "tablet" ||
        clients[0].last_seen_unix_sec || clients[0].permissions_mask != 3) return 101;
    if (records.merge(clients,row) || !records.pin.id) return 102;
    if (records.rename(clients,key,"lost",[]{return false;}) || clients[0].display_name!="tablet") return 103;
    if (!records.rename(clients,key,"Desk",[]{return true;}) || records.merge(clients,row)) return 104;
    row["last_access_unix_sec"]=1234;
    if (!records.merge(clients,row) || clients[0].last_seen_unix_sec!=1234 ||
        clients[0].display_name!="Desk" || records.merge(clients,row)) return 105;
    row["pairing_id"]=attempt+1;
    if (!records.merge(clients,row) || clients.size()!=1 || clients[0].display_name!="phone") return 106;
    clients.clear();
    if (records.merge(clients,row) || !clients.empty()) return 128;
    if (records.rename(clients,std::string(64,'b'),"other",[]{return true;}) ||
        !client_label(" \t ").empty() || !client_label("invalid\nname").empty()) return 107;
  }
  if (controller_pin_status(0)["state"] != "idle" ||
      controller_pin_status((attempt<<8)|1)["state"] != "waiting" ||
      controller_pin_status((attempt<<8)|2)["state"] != "verifying" ||
      controller_pin_status((attempt<<8)|3)["state"] != "paired" ||
      controller_pin_status((attempt<<8)|4)["state"] != "failed" ||
      controller_pin_status((attempt<<8)|5)["state"] != "cancelled" ||
      controller_pin_status((attempt<<8)|6)["state"] != "expired" ||
      controller_pin_status((attempt<<8)|3)["attempt_id"] != controller_pin_result(attempt)["attempt_id"] ||
      controller_pin_result(0)["reason"] != "not_waiting" ||
      controller_pin_result(-2)["reason"] != "busy" ||
      controller_pin_result(-1)["reason"] != "unavailable") return 81;
#if defined(_WIN32)
  if (pairing_host("192.168.7.9",47999,"192.0.2.15:47999")!="192.168.7.9:47999" ||
      pairing_host("127.0.0.1",47999,"192.0.2.15:47999")!="192.0.2.15:47999") return 82;
#endif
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
