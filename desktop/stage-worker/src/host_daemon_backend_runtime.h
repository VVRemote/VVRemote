private:
void init_default_config_and_apps() {
  std::string default_host_name = "VVRemote-PC";
#if defined(_WIN32)
  char cname[MAX_COMPUTERNAME_LENGTH + 1] = {};
  DWORD clen = MAX_COMPUTERNAME_LENGTH + 1;
  if (GetComputerNameA(cname, &clen) && clen > 0) {
    default_host_name.assign(cname, clen);
  }
#else
  if (const char *hn = std::getenv("HOSTNAME"); hn != nullptr && hn[0] != '\0') {
    default_host_name = hn;
  }
#endif
  apps_ = host_default_apps();
  config_store_ = host_default_config(default_host_name);
}

bool load_persisted_state() {
  try {
#if defined(_WIN32)
    const auto data = host_storage::read_file(state_file_);
    if (!data) {
      return true;
    }
    auto root = nlohmann::json::parse(*data);
    if (!root.is_object()) {
      return false;
    }
#else
    std::ifstream ifs(state_file_);
    if (!ifs.is_open()) {
      return true;
    }
    nlohmann::json root;
    ifs >> root;
#endif
    if (root.contains("host_enabled") && root["host_enabled"].is_boolean()) {
      host_enabled_ = root["host_enabled"].get<bool>();
    }
    if (root.contains("host_ed25519_pubkey_hex") && root["host_ed25519_pubkey_hex"].is_string()) {
      const std::string saved_fp = to_lower_ascii(root["host_ed25519_pubkey_hex"].get<std::string>());
#if defined(_WIN32)
      if (is_hex64(saved_fp) && !host_storage::present(pkcs8_file_)) {
        return false;
      }
#endif
      if (is_hex64(saved_fp)) {
        persisted_host_ed25519_hex_ = saved_fp;
      }
    }
    if (root.contains("config") && root["config"].is_object()) {
      migrate_mesh_defaults(root["config"]);
      // Older releases wrote UPnP=true by default, before an opt-in was available.
      if (!root["config"].contains("easytier_transport_policy")) {
        root["config"]["easytier_enable_upnp"] = false;
      }
      for (auto it = root["config"].begin(); it != root["config"].end(); ++it) {
        if (it.key() != "vsp_allow_winlogon_secure_desktop" && it.key() != "download_dir" &&
            !HostExperiments::retired(it.key())) {
          config_store_[it.key()] = it.value();
        }
      }
    }
    if (config_store_.contains("vsp_file_transfer_dir") && config_store_["vsp_file_transfer_dir"].is_string()) {
      const std::string custom_dl = config_store_["vsp_file_transfer_dir"].get<std::string>();
      if (!custom_dl.empty() && to_lower_ascii(custom_dl).find("systemprofile") == std::string::npos) {
        os_bridge_.set_download_directory(custom_dl);
      }
    }
    if (root.contains("clients") && root["clients"].is_array()) {
      clients_.clear();
      for (const auto &item : root["clients"]) {
        const std::string fp = to_lower_ascii(item.value("ed25519_pubkey_hex", std::string {}));
        if (is_hex64(fp)) {
          clients_.push_back(vibe::local_ipc::PairedClientRecord {
            .ed25519_pubkey_hex = fp,
            .display_name = item.value("display_name", ::vv::ui::authorized_device() + fp.substr(0, 8) + ")"),
            .permissions_mask = item.value("permissions_mask", VSP_PERM_ALL_DEFAULT) & VSP_PERM_ALL_DEFAULT,
            .currently_connected = false,
            .last_seen_unix_sec = item.value("last_access_unix_sec", uint64_t {0}),
          });
        }
      }
    }
    if (root.contains("apps") && root["apps"].is_array() && !root["apps"].empty()) {
      apps_.clear();
      for (const auto &a : root["apps"]) {
        apps_.push_back(vibe::local_ipc::HostAppEntry {
          .id = a.value("id", std::string("app")),
          .name = a.value("name", std::string("App")),
          .cmd = a.value("cmd", std::string {}),
          .working_dir = a.value("working_dir", std::string {}),
          .image_path = a.value("image_path", std::string("app")),
          .allow_virtual_display = a.value("allow_virtual_display", true),
          .force_hdr10 = a.value("force_hdr10", false),
        });
      }
    }
  } catch (...) {
#if defined(_WIN32)
    return false;
#endif
  }
  return true;
}

bool save_persisted_state_locked() {
  try {
    nlohmann::json cli_arr = nlohmann::json::array();
    for (const auto &c : clients_) {
      cli_arr.push_back({
        {"ed25519_pubkey_hex", c.ed25519_pubkey_hex},
        {"display_name", c.display_name},
        {"permissions_mask", c.permissions_mask},
        {"last_access_unix_sec", c.last_seen_unix_sec},
      });
    }
    nlohmann::json app_arr = nlohmann::json::array();
    for (const auto &a : apps_) {
      app_arr.push_back({
        {"id", a.id},
        {"name", a.name},
        {"cmd", a.cmd},
        {"working_dir", a.working_dir},
        {"image_path", a.image_path},
        {"allow_virtual_display", a.allow_virtual_display},
        {"force_hdr10", a.force_hdr10},
      });
    }
    const std::string cur_fp = vibe::coordinator::VspHostCoordinator::instance().host_ed25519_pubkey_hex();
    if (is_hex64(cur_fp)) {
      persisted_host_ed25519_hex_ = to_lower_ascii(cur_fp);
    }
    const nlohmann::json root = {
      {"host_enabled", host_enabled_},
      {"host_ed25519_pubkey_hex", !cur_fp.empty() ? cur_fp : persisted_host_ed25519_hex_},
      {"config", config_store_},
      {"clients", std::move(cli_arr)},
      {"apps", std::move(app_arr)},
    };
    return win_session::save_state(state_file_, root.dump(2));
  } catch (...) {
    return false;
  }
}

void sync_bootstrap_apps_locked() {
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

bool sync_clients_from_runtime_locked() {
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

bool publish_media(uint64_t srv, bool refresh, bool microphone = false) {
  const auto [width, height, rate] = HostSessionDisplay::physical_mode(output_name());
  if (!vibe::coordinator::VspHostCoordinator::instance().is_client_connected()) {
    (void) vibe_server_set_desktop_mode(srv, width, height, rate);
  }
  // A Windows client can request a virtual monitor at launch. On X11
  // and macOS, refresh the offer if the selected output returns or leaves.
#if defined(_WIN32)
  const bool capture = true;
#elif defined(__APPLE__)
  const bool capture = is_self_test() || (width && height && AppleScreenCapture::has_recording_permission());
#else
  const bool capture = is_self_test() || (width && height);
#endif
  if (!refresh && capture == capture_available_) {
    return true;
  }
  if (!refresh) {
    microphone = !is_self_test() && config_store_.value("vsp_duplex_mic_aec", true) && host_uplink_mic_supported();
    vibe::coordinator::VspHostCoordinator::instance().configure_feature_flags(
      config_store_.value("vsp_zero_tax_dynamic_fec", true),
      microphone,
      false
    );
  }
  bool damage = false;
#if defined(VIBE_HAS_X11)
  damage = capture && X11Capture::supports_damage();
#endif
  const auto offer = experiments_.offer(config_store_, *encoder_settings(), direct_input_.load(), capture, HostVideoEncoder::probe_support, damage);
  const auto frame_us = stream_audio_enabled() ? HostOpusAudioEncoder::probe_frame_duration_us() : 0U;
  if (!is_self_test() && vibe_server_set_mic_probe(srv, []() -> uint8_t {
                           return host_uplink_mic_supported() ? 1U : 0U;
                         }) != 0) {
    return false;
  }
  if (vibe_server_set_desktop_media_capabilities(srv, offer.options, offer.software_codecs, frame_us, microphone) != 0) {
    return false;
  }
  (void) vibe_server_enable_desktop_patches(srv, (offer.options & video::experiment::multi_rect) != 0);
  capture_available_ = capture;
  encoder_codecs_ = offer.available_codecs;
  video_codecs_ = offer.video_codecs();
  hardware_codecs_ = offer.hardware_codecs();
  return true;
}

bool apply_runtime_configuration_locked(bool rebind_quic) {
  ::vv::ui::set_language(config_store_.value("locale", std::string("system")));
  auto &coord = vibe::coordinator::VspHostCoordinator::instance();
  const uint32_t max_kbps = std::clamp(config_store_.value("max_bitrate", 80000), 1500, 250000);
  host_max_kbps_.store(max_kbps);
  const auto encoder = host_encoder_settings(config_store_, HostVideoEncoder::available_vendors());
  const auto current = encoder_settings();
  if (!current || *current != encoder) {
    const auto label = HostVideoEncoder::probe_working_encoder_label(false, encoder);
    std::lock_guard lock(telemetry_mtx_);
    probed_encoder_ = label;
  }
  {
    std::lock_guard lock(settings_mutex_);
    if (!current || *current != encoder) {
      encoder_settings_ = std::make_shared<HostEncoderSettings>(encoder);
    }
#if defined(VIBE_HAS_X11)
    output_name_ = host_setting_text(config_store_, "output_name");
#endif
  }
  os_bridge_.configure_input(config_store_.value("controller", true), config_store_.value("native_pen_touch", true), std::string_view(host_platform) == "linux" || config_store_.value("high_resolution_scrolling", true));
  const uint32_t target_fps = std::clamp(config_store_.value("minimum_fps_target", 60U), 15U, 240U);
#if defined(_WIN32)
  capture_.store(parse_capture_preference(host_setting_text(config_store_, "capture")));
  direct_input_.store(config_store_.value("wgc_direct_encoder_input", true));
#endif
  // Saving a switch cannot overwrite the active client's negotiated rate.
  if (!coord.is_client_connected()) {
    stream_bitrate_kbps_.store(max_kbps, std::memory_order_release);
    stream_fps_.store(target_fps, std::memory_order_release);
  }
  prefer_hevc_.store(host_codec_allowed(config_store_, "hevc_mode"), std::memory_order_release);
  const auto frame_us = config_store_.value("stream_audio", true) ?
                          HostOpusAudioEncoder::probe_frame_duration_us() :
                          0U;
  stream_audio_.store(frame_us != 0, std::memory_order_release);

  if (!session_network_owner_) {
    if (lan_beacon_handle_ != 0U) {
      vibe_lan_beacon_stop(lan_beacon_handle_);
      lan_beacon_handle_ = 0U;
    }
    coord.stop();
    vibe::easytier::EasyTierHostRuntime::instance().stop();
    return true;
  }
  const std::string host_name = config_store_.value("sunshine_name", std::string("VVRemote-PC"));
  const uint16_t quic_port = static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999));
  if (!host_enabled_) {
    if (lan_beacon_handle_ != 0U) {
      vibe_lan_beacon_stop(lan_beacon_handle_);
      lan_beacon_handle_ = 0U;
    }
    coord.stop();
    return sync_host_mesh(config_store_, host_name, quic_port);
  }

  coord.set_fec_limit(config_store_.value("fec_percentage", vibe::policy::kMaxDynamicFecPct));
  const bool microphone = !is_self_test() && config_store_.value("vsp_duplex_mic_aec", true) && host_uplink_mic_supported();
  coord.configure_feature_flags(
    config_store_.value("vsp_zero_tax_dynamic_fec", true),
    microphone,
    false
  );
  coord.configure_privacy_and_vdd_policy(
    supports_privacy_curtain && config_store_.value("vsp_privacy_curtain_enabled", false),
    config_store_.value("vsp_vdd_disconnect_grace_sec", 300U),
    false
  );
  coord.configure_gateway_port_mapper(!is_self_test() && config_store_.value("easytier_enable_upnp", false), 3600U);
  coord.configure_manual_wan_endpoint(is_self_test() ? std::string {} : host_setting_text(config_store_, "vsp_external_wan_host"), vibe::policy::clamp_vsp_external_wan_port(config_store_.value("vsp_external_wan_port", 0)));

  const bool start = rebind_quic || !coord.is_active();
  if (start) {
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
    if (!coord.start_or_reload(true, scfg, std::move(sinks), true)) {
      return false;
    }
  }
  if (auto rt = coord.current_runtime()) {
    const auto handle = rt->raw_server_handle();
#if !defined(_WIN32)
    if (!is_self_test() && vibe_server_enable_host_actions(handle) != 0) {
      return false;
    }
#endif
    if (!publish_media(handle, true, microphone)) {
      return false;
    }
    if (start) {
      for (const auto &c : clients_) {
        if (c.permissions_mask != 0U) {
          (void) rt->authorize_ed25519_key(c.ed25519_pubkey_hex, c.permissions_mask);
        }
      }
    }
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

  return sync_host_mesh(config_store_, host_name, actual_port);
}

std::mutex mtx_;
std::filesystem::path config_dir_;
std::filesystem::path state_file_;
std::filesystem::path pkcs8_file_;
std::string probed_encoder_;
mutable std::mutex settings_mutex_;
std::shared_ptr<const HostEncoderSettings> encoder_settings_;
std::string output_name_;
std::atomic<uint32_t> host_max_kbps_ {80000U};
std::string native_res_label_;
HostOsBridge os_bridge_;
bool force_active_session_ = false;
bool session_network_owner_ = true;
std::atomic<bool> session_owner_atomic_ {true};
bool host_enabled_ = true;
uint64_t lan_beacon_handle_ = 0U;
std::string persisted_host_ed25519_hex_;
std::function<void()> shutdown_cb_;
nlohmann::json config_store_;
std::vector<vibe::local_ipc::PairedClientRecord> clients_;
HostClientRecords records_;
std::vector<vibe::local_ipc::HostAppEntry> apps_;

std::atomic<uint32_t> stream_width_ {1920U};
std::atomic<uint32_t> stream_height_ {1080U};
std::atomic<uint32_t> stream_fps_ {60U};
std::atomic<uint32_t> stream_bitrate_kbps_ {40000U};
HostExperiments experiments_;
bool capture_available_ = false;
std::atomic<uint32_t> encoder_codecs_ {0}, video_codecs_ {0}, hardware_codecs_ {0};
std::atomic<bool> prefer_hevc_ {false};
std::atomic<bool> stream_audio_ {true};
std::atomic<CapturePreference> capture_ {CapturePreference::Auto};
std::atomic<bool> direct_input_ {true};

std::atomic<uint32_t> last_capture_us_ {0U};
std::atomic<uint32_t> last_encode_us_ {0U};
std::atomic<uint64_t> frames_encoded_ {0U};
std::mutex telemetry_mtx_;
video::BudgetMetrics frame_budget_ {};
std::string active_capture_backend_ = "standby";
std::string active_encoder_name_;
