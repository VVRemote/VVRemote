#pragma once

#include "host_mesh_settings.h"
#include "src/easytier/easytier_runtime.h"
#include "src/vsp_local_ipc_server.h"
#include "ui_messages.h"

namespace vibe::host_daemon {
  inline std::vector<vibe::local_ipc::HostAppEntry> host_default_apps() {
    return {
      vibe::local_ipc::HostAppEntry {
        .id = "desktop-main",
        .name = ::vv::ui::full_desktop(),
        .cmd = "",
        .working_dir = "",
        .image_path = "desktop",
        .allow_virtual_display = true,
        .force_hdr10 = false,
      },
      vibe::local_ipc::HostAppEntry {
        .id = "steam-bigpicture",
        .name = "Steam Big Picture",
        .cmd = "steam://open/bigpicture",
        .working_dir = "",
        .image_path = "steam",
        .allow_virtual_display = true,
        .force_hdr10 = false,
      },
    };
  }

  inline bool sync_host_mesh(const nlohmann::json &config, const std::string &host_name, uint16_t vsp_port) {
    const bool et_enabled = config.value("easytier_enabled", false);
    const std::string et_net = config.value("easytier_network_name", std::string {});
    if (et_enabled && !et_net.empty()) {
      vibe::easytier::EasyTierHostConfig et_cfg {};
      et_cfg.enabled = true;
      et_cfg.hostname = host_name;
      et_cfg.network_name = et_net;
      et_cfg.network_secret = config.value("easytier_network_secret", std::string {});
      et_cfg.listener_port = static_cast<uint16_t>(config.value("easytier_listener_port", 11010));
      et_cfg.peers = split_peer_uris(config.value("easytier_peers", std::string {}));
      et_cfg.relay_peers = active_relay_peers(config, et_cfg.peers);
      et_cfg.p2p_only = et_cfg.relay_peers.empty();
      et_cfg.need_p2p = et_cfg.p2p_only || config.value("easytier_need_p2p", true);
      et_cfg.sym_hole_punching = config.value("easytier_sym_hole_punching", true);
      et_cfg.enable_upnp = config.value("easytier_enable_upnp", false);
      et_cfg.enable_ipv6 = config.value("easytier_enable_ipv6", true);
      et_cfg.latency_first = config.value("easytier_latency_first", true);
      et_cfg.vsp_quic_udp_port = vsp_port;
      return vibe::easytier::EasyTierHostRuntime::instance().apply_or_reload(et_cfg);
    }
    vibe::easytier::EasyTierHostRuntime::instance().stop();
    return true;
  }
}  // namespace vibe::host_daemon
