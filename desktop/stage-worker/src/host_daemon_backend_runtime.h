#pragma once

namespace vibe::host_daemon {
  inline void LiveHostDaemonBackend::sync_bootstrap_apps_locked() {
    auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
    if (rt == nullptr || rt->raw_server_handle() == 0U) {
      return;
    }
    nlohmann::json arr = nlohmann::json::array();
    for (std::size_t i = 0; i < apps_.size(); ++i) {
      arr.push_back({
        {"app_id", static_cast<uint32_t>(i + 1U)},
        {"id", apps_[i].id},
        {"name", apps_[i].name},
        {"force_hdr10", apps_[i].force_hdr10},
      });
    }
    const std::string host_name = config_store_.value("sunshine_name", std::string("VVRemote-PC"));
    const std::string dumped = arr.dump();
    (void) vibe_server_set_bootstrap_apps_json(
      rt->raw_server_handle(),
      host_name.c_str(),
      dumped.c_str(),
      0U
    );
  }

  inline bool LiveHostDaemonBackend::sync_clients_from_runtime_locked() {
    auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
    if (rt == nullptr || rt->raw_server_handle() == 0U) {
      return false;
    }
    bool changed = false;
    char *raw_json = nullptr;
    if (vibe_server_export_authorized_clients_json(rt->raw_server_handle(), &raw_json) >= 0 &&
        raw_json != nullptr) {
      const std::string s(raw_json);
      vibe_free_string(raw_json);
      try {
        const auto arr = nlohmann::json::parse(s);
        if (arr.is_array()) {
          for (const auto &entry : arr) {
            changed |= records_.merge(clients_, entry);
          }
        }
      } catch (...) {
      }
    }
    const auto active = rt->query_active_client_ed25519();
    const std::string active_fp = active.connected ? to_lower_ascii(active.ed25519_pubkey_hex) : std::string {};
    for (auto &c : clients_) {
      c.currently_connected = !active_fp.empty() && c.ed25519_pubkey_hex == active_fp;
    }
    return changed;
  }

  static void publish_physical_mode(uint64_t srv) {
    const auto [width, height, rate] = HostSessionDisplay::physical_mode();
    if (srv && width && height) {
      (void) vibe_server_set_desktop_mode(srv, width, height, rate);
    }
  }

  inline void LiveHostDaemonBackend::apply_runtime_configuration_locked(bool rebind_quic) {
    ::vv::ui::set_language(config_store_.value("locale", std::string("system")));
    auto &coord = vibe::coordinator::VspHostCoordinator::instance();
    const uint32_t max_kbps = std::clamp(config_store_.value("max_bitrate", 80000U), 1500U, 250000U);
    const uint32_t target_fps = std::clamp(config_store_.value("minimum_fps_target", 60U), 15U, 240U);
    capture_.store(parse_capture_preference(config_store_.value("capture", std::string("auto"))));
    direct_input_.store(config_store_.value("wgc_direct_encoder_input", true));
    // Saving a switch cannot overwrite the active client's negotiated rate.
    if (!coord.is_client_connected()) {
      stream_bitrate_kbps_.store(max_kbps, std::memory_order_release);
      stream_fps_.store(target_fps, std::memory_order_release);
    }
    prefer_hevc_.store(config_store_.value("hevc_mode", std::string("0")) != "0" && probed_encoder_.find("hevc") != std::string::npos, std::memory_order_release);
    stream_audio_.store(config_store_.value("stream_audio", true), std::memory_order_release);

    if (!session_network_owner_) {
      if (lan_beacon_handle_ != 0U) {
        vibe_lan_beacon_stop(lan_beacon_handle_);
        lan_beacon_handle_ = 0U;
      }
      coord.stop();
      vibe::easytier::EasyTierHostRuntime::instance().stop();
      return;
    }
    const std::string host_name = config_store_.value("sunshine_name", std::string("VVRemote-PC"));
    const uint16_t quic_port = static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999));
    const auto sync_easytier = [&](uint16_t vsp_port) {
      const bool et_enabled = config_store_.value("easytier_enabled", false);
      const std::string et_net = config_store_.value("easytier_network_name", std::string {});
      if (et_enabled && !et_net.empty()) {
        vibe::easytier::EasyTierHostConfig et_cfg {};
        et_cfg.enabled = true;
        et_cfg.hostname = host_name;
        et_cfg.network_name = et_net;
        et_cfg.network_secret = config_store_.value("easytier_network_secret", std::string {});
        et_cfg.listener_port = static_cast<uint16_t>(config_store_.value("easytier_listener_port", 11010));
        et_cfg.peers = split_peer_uris(config_store_.value("easytier_peers", std::string {}));
        et_cfg.relay_peers = active_relay_peers(config_store_, et_cfg.peers);
        et_cfg.p2p_only = et_cfg.relay_peers.empty();
        et_cfg.need_p2p = et_cfg.p2p_only || config_store_.value("easytier_need_p2p", true);
        et_cfg.sym_hole_punching = config_store_.value("easytier_sym_hole_punching", true);
        et_cfg.enable_upnp = config_store_.value("easytier_enable_upnp", true);
        et_cfg.enable_ipv6 = config_store_.value("easytier_enable_ipv6", true);
        et_cfg.latency_first = config_store_.value("easytier_latency_first", true);
        et_cfg.vsp_quic_udp_port = vsp_port;
        (void) vibe::easytier::EasyTierHostRuntime::instance().apply_or_reload(et_cfg);
      } else {
        vibe::easytier::EasyTierHostRuntime::instance().stop();
      }
    };
    if (!host_enabled_) {
      if (lan_beacon_handle_ != 0U) {
        vibe_lan_beacon_stop(lan_beacon_handle_);
        lan_beacon_handle_ = 0U;
      }
      coord.stop();
      sync_easytier(quic_port);
      return;
    }

    coord.configure_feature_flags(
      config_store_.value("vsp_zero_tax_dynamic_fec", true),
      config_store_.value("vsp_duplex_mic_aec", true),
      config_store_.value("vsp_spatial_audio_objects", true)
    );
    coord.configure_privacy_and_vdd_policy(
      supports_privacy_curtain && config_store_.value("vsp_privacy_curtain_enabled", false),
      config_store_.value("vsp_vdd_disconnect_grace_sec", 300U),
      false
    );
    coord.configure_gateway_port_mapper(config_store_.value("upnp", true), 3600U);

    if (rebind_quic || !coord.is_active()) {
      vibe::quic::VspServerConfig scfg {};
      scfg.bind_address = "0.0.0.0:" + std::to_string(quic_port);
      scfg.host_name = host_name;
      scfg.identity_pkcs8_path = pkcs8_file_;
      scfg.default_target_max_bitrate_kbps = max_kbps;
      scfg.default_fps_x100 = target_fps * 100U;
      // Install only the persisted masks below. Authorizing bare keys first
      // would briefly give every observer the default launch permission.
      // The coordinator queues this request. Only the media loop applies
      // its dimensions and refresh rate, together, once per change.
      auto sinks = os_bridge_.make_live_input_sinks({});
      interaction.observe(sinks);
      sinks.on_touch_frame = [touch = std::move(sinks.on_touch_frame)](const vibe::quic::TouchFramePacket &frame) {
        auto &owner = vibe::coordinator::VspHostCoordinator::instance();
        if (owner.is_client_connected() && (owner.active_client_permissions() & VSP_PERM_INPUT)) {
          touch(frame);
        }
      };
      (void) coord.start_or_reload(true, scfg, std::move(sinks), true);
      if (auto rt = coord.current_runtime(); rt != nullptr) {
        if (!coord.is_client_connected()) {
          publish_physical_mode(rt->raw_server_handle());
        }
        if (!prefer_hevc()) {
          (void) vibe_server_set_avc_sdr_only(rt->raw_server_handle());
        }
        for (const auto &c : clients_) {
          if (c.permissions_mask != 0U) {
            (void) rt->authorize_ed25519_key(c.ed25519_pubkey_hex, c.permissions_mask);
          }
        }
      }
    }
    if (auto rt = coord.current_runtime()) {
      const bool automatic = config_store_.value("encoder", std::string("auto")) == "auto";
      (void) vibe_server_enable_desktop_patches(rt->raw_server_handle(), automatic ? 1U : 0U);
      const auto options = experiments_.offer(config_store_, automatic, direct_input_.load(), HostVideoEncoder::probe_support);
      (void) vibe_server_set_performance_options(rt->raw_server_handle(), options);
    }
    sync_bootstrap_apps_locked();

    const bool discovery_on = config_store_.value("enable_discovery", true);
    const uint16_t actual_port = coord.bound_port() != 0 ? coord.bound_port() : quic_port;
    const std::string fp = coord.host_ed25519_pubkey_hex();
    if (discovery_on && is_hex64(fp)) {
      if (lan_beacon_handle_ == 0U) {
        lan_beacon_handle_ = vibe_lan_beacon_start(
          host_name.c_str(),
          fp.c_str(),
          actual_port,
          host_platform,
          probed_encoder_.c_str(),
          native_res_label_.c_str(),
          target_fps,
          0U
        );
      } else {
        (void) vibe_lan_beacon_update(
          lan_beacon_handle_,
          host_name.c_str(),
          actual_port,
          probed_encoder_.c_str(),
          native_res_label_.c_str(),
          target_fps,
          0U
        );
      }
    } else if (lan_beacon_handle_ != 0U) {
      vibe_lan_beacon_stop(lan_beacon_handle_);
      lan_beacon_handle_ = 0U;
    }

    sync_easytier(actual_port);
  }

}  // namespace vibe::host_daemon
