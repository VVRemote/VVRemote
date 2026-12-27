/**
 * @file src/config_easytier.cpp
 * @brief Vibepollo configuration parser and live hot-reload synchronization for Route A+
 *        EasyTier raw-frame pipe, VSP/1 v1.2, Privacy Curtain, and SudoVDA Grace Policy (< 230 lines).
 */
#include "config_easytier.h"

#include <algorithm>
#include <array>
#include <cctype>
#include <charconv>

#include "easytier/easytier_runtime.h"
#include "vibe_telemetry/vibe_e2e_observability.h"
#include "vsp_host_coordinator.h"

namespace config {

  easytier_vsp_t easytier_vsp {};

  namespace {

    constexpr std::array<const char *, 9> kLegacyDeprecatedEasyTierKeys = {
      "easytier_mode",
      "easytier_dhcp",
      "easytier_ipv4",
      "easytier_enable_kcp_proxy",
      "easytier_enable_encryption",
      "easytier_mtu",
      "easytier_restrict_ports",
      "easytier_expose_web_ui",
      "easytier_port_forwards",
    };

    void consume_bool(std::unordered_map<std::string, std::string> &vars, const char *key, bool &target) {
      const auto it = vars.find(key);
      if (it == vars.end()) {
        return;
      }
      std::string v = vibe::policy::trim_ascii_copy(it->second);
      std::ranges::transform(v, v.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
      });
      if (v == "true" || v == "1" || v == "yes" || v == "on" || v == "enabled") {
        target = true;
      } else if (v == "false" || v == "0" || v == "no" || v == "off" || v == "disabled") {
        target = false;
      }
      vars.erase(it);
    }

    void consume_int(
      std::unordered_map<std::string, std::string> &vars,
      const char *key,
      int &target,
      int min_val,
      int max_val
    ) {
      const auto it = vars.find(key);
      if (it == vars.end()) {
        return;
      }
      const std::string_view v = vibe::policy::trim_ascii_sv(it->second);
      int parsed = target;
      auto [ptr, ec] = std::from_chars(v.data(), v.data() + v.size(), parsed);
      if (ec == std::errc {} && ptr == v.data() + v.size()) {
        target = std::clamp(parsed, min_val, max_val);
      }
      vars.erase(it);
    }

    void consume_string(
      std::unordered_map<std::string, std::string> &vars,
      const char *key,
      std::string &target
    ) {
      const auto it = vars.find(key);
      if (it == vars.end()) {
        return;
      }
      target = vibe::policy::trim_ascii_copy(it->second);
      vars.erase(it);
    }

  }  // namespace

  std::vector<std::string> split_config_list(std::string_view raw) {
    std::vector<std::string> items;
    std::size_t start = 0;
    for (std::size_t i = 0; i <= raw.size(); ++i) {
      if (i == raw.size() || raw[i] == '\n' || raw[i] == ',' || raw[i] == ';') {
        std::string_view piece = vibe::policy::trim_ascii_sv(raw.substr(start, i - start));
        if (!piece.empty() && piece.front() != '#') {
          if (piece.size() >= 2 && piece.front() == '"' && piece.back() == '"') {
            piece = vibe::policy::trim_ascii_sv(piece.substr(1, piece.size() - 2));
          }
          if (!piece.empty()) {
            items.emplace_back(piece);
          }
        }
        start = i + 1;
      }
    }
    return items;
  }

  void reset_easytier_vsp_defaults() noexcept {
    easytier_vsp = easytier_vsp_t {};
  }

  vibe::easytier::EasyTierHostConfig build_easytier_host_config(
    std::string_view host_display_name,
    uint16_t base_stream_port
  ) {
    vibe::easytier::EasyTierHostConfig cfg;
    cfg.enabled = easytier_vsp.easytier_enabled;
    const std::string_view inst = vibe::policy::trim_ascii_sv(easytier_vsp.easytier_instance_name);
    cfg.instance_name =
      std::string(inst.empty() ? vibe::policy::kDefaultEasyTierInstanceName : inst);
    const std::string_view disp = vibe::policy::trim_ascii_sv(host_display_name);
    cfg.hostname =
      std::string(disp.empty() ? vibe::policy::kDefaultEasyTierHostname : disp);
    cfg.network_name = easytier_vsp.easytier_network_name;
    cfg.network_secret = easytier_vsp.easytier_network_secret;
    cfg.listener_port = vibe::policy::clamp_easytier_listener_port(easytier_vsp.easytier_listener_port);
    cfg.peers = split_config_list(easytier_vsp.easytier_peers);
    cfg.need_p2p = easytier_vsp.easytier_need_p2p;
    cfg.p2p_only = easytier_vsp.easytier_p2p_only;
    if (!cfg.p2p_only) {
      constexpr std::string_view seed = vibe::policy::kDefaultEasyTierBootstrapPeer;
      const auto seed_pos = seed.find("://");
      const std::string_view seed_hp = seed_pos == std::string_view::npos ? seed : seed.substr(seed_pos + 3);
      const auto colon = seed_hp.rfind(':');
      const std::string_view seed_domain = colon == std::string_view::npos ? seed_hp : seed_hp.substr(0, colon);
      for (const auto &raw_peer : cfg.peers) {
        std::string low = raw_peer;
        for (char &c : low) if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
        std::string_view sv = vibe::policy::trim_ascii_sv(low);
        while (!sv.empty() && sv.back() == '/') sv.remove_suffix(1);
        if (const auto p = sv.find("://"); p != std::string_view::npos) sv.remove_prefix(p + 3);
        if (const auto q = sv.find_first_of("/?#"); q != std::string_view::npos) sv = sv.substr(0, q);
        if (const auto at = sv.rfind('@'); at != std::string_view::npos) sv.remove_prefix(at + 1);
        if (const auto c = sv.rfind(':'); c != std::string_view::npos && sv.find(':') == c) sv = sv.substr(0, c);
        while (!sv.empty() && sv.back() == '.') sv.remove_suffix(1);
        if (sv != seed_domain) cfg.relay_peers.push_back(raw_peer);
      }
    }
    cfg.sym_hole_punching = easytier_vsp.easytier_sym_hole_punching;
    cfg.enable_upnp = easytier_vsp.easytier_enable_upnp;
    cfg.enable_ipv6 = easytier_vsp.easytier_enable_ipv6;
    cfg.latency_first = easytier_vsp.easytier_latency_first;
    cfg.vsp_quic_udp_port = vibe::policy::clamp_vsp_quic_port(easytier_vsp.vsp_quic_port);
    cfg.base_stream_port =
      base_stream_port > 0 ? base_stream_port : vibe::policy::kDefaultBaseStreamPort;
    return cfg;
  }

  void apply_easytier_vsp_vars(
    std::unordered_map<std::string, std::string> &vars,
    std::string_view host_display_name,
    uint16_t base_stream_port
  ) {
    for (const char *legacy_key : kLegacyDeprecatedEasyTierKeys) {
      vars.erase(legacy_key);
    }

    consume_bool(vars, "easytier_enabled", easytier_vsp.easytier_enabled);
    consume_string(vars, "easytier_instance_name", easytier_vsp.easytier_instance_name);
    consume_string(vars, "easytier_network_name", easytier_vsp.easytier_network_name);
    consume_string(vars, "easytier_network_secret", easytier_vsp.easytier_network_secret);
    consume_string(vars, "easytier_peers", easytier_vsp.easytier_peers);
    consume_int(
      vars,
      "easytier_listener_port",
      easytier_vsp.easytier_listener_port,
      vibe::policy::kMinUnprivilegedPort,
      vibe::policy::kMaxEasyTierListenerPort
    );
    consume_bool(vars, "easytier_need_p2p", easytier_vsp.easytier_need_p2p);
    consume_bool(vars, "easytier_p2p_only", easytier_vsp.easytier_p2p_only);
    consume_bool(vars, "easytier_sym_hole_punching", easytier_vsp.easytier_sym_hole_punching);
    consume_bool(vars, "easytier_enable_upnp", easytier_vsp.easytier_enable_upnp);
    consume_bool(vars, "easytier_enable_ipv6", easytier_vsp.easytier_enable_ipv6);
    consume_bool(vars, "easytier_latency_first", easytier_vsp.easytier_latency_first);

    consume_bool(vars, "vsp_quic_enabled", easytier_vsp.vsp_quic_enabled);
    consume_int(
      vars,
      "vsp_quic_port",
      easytier_vsp.vsp_quic_port,
      vibe::policy::kMinUnprivilegedPort,
      vibe::policy::kMaxVspQuicUdpPort
    );
    consume_string(vars, "vsp_external_wan_host", easytier_vsp.vsp_external_wan_host);
    if (const auto it = vars.find("vsp_external_wan_port"); it != vars.end()) {
      const std::string_view v = vibe::policy::trim_ascii_sv(it->second);
      int parsed = easytier_vsp.vsp_external_wan_port;
      auto [ptr, ec] = std::from_chars(v.data(), v.data() + v.size(), parsed);
      if (ec == std::errc {} && ptr == v.data() + v.size()) {
        easytier_vsp.vsp_external_wan_port = static_cast<int>(vibe::policy::clamp_vsp_external_wan_port(parsed));
      }
      vars.erase(it);
    }
    consume_string(vars, "vsp_authorized_keys", easytier_vsp.vsp_authorized_keys);
    consume_bool(vars, "vsp_zero_tax_dynamic_fec", easytier_vsp.vsp_zero_tax_dynamic_fec);
    consume_bool(vars, "vsp_dynamic_hdr_sideband", easytier_vsp.vsp_dynamic_hdr_sideband);
    consume_bool(vars, "vsp_npu_mv_assist", easytier_vsp.vsp_npu_mv_assist);
    consume_bool(vars, "vsp_duplex_mic_aec", easytier_vsp.vsp_duplex_mic_aec);
    consume_bool(vars, "vsp_spatial_audio_objects", easytier_vsp.vsp_spatial_audio_objects);
    consume_bool(vars, "vsp_privacy_curtain_enabled", easytier_vsp.vsp_privacy_curtain_enabled);
    consume_int(
      vars,
      "vsp_vdd_disconnect_grace_sec",
      easytier_vsp.vsp_vdd_disconnect_grace_sec,
      vibe::policy::kMinVddDisconnectGraceSec,
      vibe::policy::kMaxVddDisconnectGraceSec
    );
    consume_bool(vars, "vsp_wire_e2e_timestamps", easytier_vsp.vsp_wire_e2e_timestamps);
    consume_int(
      vars,
      "vsp_observability_interval",
      easytier_vsp.vsp_observability_interval,
      vibe::policy::kMinObservabilityInterval,
      vibe::policy::kMaxObservabilityInterval
    );

    vibe::telemetry::HostObservabilityGate::instance().configure(
      easytier_vsp.vsp_wire_e2e_timestamps,
      vibe::policy::clamp_observability_interval(easytier_vsp.vsp_observability_interval)
    );
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    coord.configure_feature_flags(
      easytier_vsp.vsp_zero_tax_dynamic_fec,
      easytier_vsp.vsp_duplex_mic_aec,
      easytier_vsp.vsp_spatial_audio_objects
    );
    coord.configure_privacy_and_vdd_policy(
      easytier_vsp.vsp_privacy_curtain_enabled,
      vibe::policy::clamp_vdd_disconnect_grace_sec(easytier_vsp.vsp_vdd_disconnect_grace_sec)
    );
    coord.configure_manual_wan_endpoint(
      easytier_vsp.vsp_external_wan_host,
      vibe::policy::clamp_vsp_external_wan_port(easytier_vsp.vsp_external_wan_port)
    );

    const auto host_cfg = build_easytier_host_config(host_display_name, base_stream_port);
    vibe::easytier::EasyTierHostRuntime::instance().apply_or_reload(host_cfg);
  }

}  // namespace config
