/**
 * @file src/vsp_host_coordinator.cpp
 * @brief Host lifecycle and input pump for VSP sessions.
 *
 * Step-Loop, Gateway Port-Mapper, Privacy Curtain, Self-Loopback Guard & `SudoVDA` Lifecycle:
 *  1. **Zero-Drop Key Rotation & Single-Implementation Rust Gateway Port-Mapper**:
 *     Unchanged `bind_address` reloads update `vsp_authorized_keys` in place without dropping the
 *     active QUIC session, and start/refresh Rust's `NAT-PMP -> PCP v2 -> UPnP` gateway port mapper
 *     (`100.64.0.0/10` CGNAT filter) on `bound_port()` whenever router port mapping is enabled.
 *  2. **Race-Free Disconnect Transition (`vibe_server_active_client_ed25519_hex`)**:
 *     - On `rc == 0` (`!ed.connected`), unconditionally zeros `inout_live_perms = 0U` on the exact
 *       tick `active_connection` clears (preventing stale input grants or dynamic FEC before
 *       async `SessionTeardownGuard::drop` runs on tokio).
 *     - Calls `bridge_->release_all_held_inputs()` on disconnect so keys, mouse buttons, gamepads,
 *       and multi-touch contacts never remain stuck DOWN after abrupt drop or graceful teardown.
 *     - Releases the display on teardown or after the configured reconnect period.
 *       A persistent privacy lock requires an explicit release.
 */
#include "vsp_host_coordinator.h"

#include <algorithm>
#include <filesystem>
#include <utility>

#include "vibe_quic/vibe_quic_ffi_loader.h"

#ifdef _WIN32
  #include "platform/windows/winlogon_broker_client.h"
#endif

#ifndef VIBE_VSP_COORDINATOR_STANDALONE_TEST
  #include "config.h"
  #include "config_easytier.h"
  #include "logging.h"
  #include "vsp_host_platf_sinks.h"
#endif

namespace vibe::coordinator {

  VspHostCoordinator::VspHostCoordinator() {
    vibe::vdd::VddDriverHooks hooks {};
    hooks.on_force_dismiss_privacy_curtain = [this]() noexcept {
      privacy_curtain_.fail_safe_dismiss_all();
    };
    hooks.on_enter_grace_hold_privacy_curtain = [this]() noexcept {
      privacy_curtain_.enter_disconnect_grace_hold();
    };
    vdd_lifecycle_.set_driver_hooks(std::move(hooks));
    privacy_curtain_.set_on_emergency_hotkey_callback([this]() noexcept {
      restore_default_display_from_host();
    });
  }

  VspHostCoordinator &VspHostCoordinator::instance() noexcept {
    static VspHostCoordinator inst;
    return inst;
  }

  VspHostCoordinator::~VspHostCoordinator() {
    stop();
  }

  void VspHostCoordinator::sync_win32_secure_desktop_broker_gate() noexcept {
#ifdef _WIN32
    platf::winlogon_broker::WinlogonBrokerClient::instance().set_winlogon_desktop_input_authorized(
      can_inject_winlogon_secure_desktop()
    );
#endif
  }

  void VspHostCoordinator::sync_gateway_port_mapper_for_port(uint16_t udp_port) noexcept {
    if (!gateway_port_mapper_enabled_.load(std::memory_order_acquire) || udp_port == 0U) {
      gateway_port_mapper_active_.store(false, std::memory_order_release);
      return;
    }
    const uint32_t lease = gateway_port_map_lease_sec_.load(std::memory_order_acquire);
    const bool started = vibe::quic::VspServerRuntime::start_gateway_port_mapper(udp_port, lease);
    gateway_port_mapper_active_.store(started, std::memory_order_release);
  }

  void VspHostCoordinator::sync_manual_wan_endpoint_for_port(uint16_t udp_port) noexcept {
    std::string host;
    uint16_t external_port = policy::kDefaultVspExternalWanPort;
    {
      std::lock_guard<std::mutex> lk(manual_wan_mutex_);
      host = manual_wan_host_;
      external_port = manual_wan_port_;
    }
    manual_wan_override_configured_.store(!host.empty(), std::memory_order_release);
    (void) vibe::quic::VspServerRuntime::set_manual_wan_endpoint(host, external_port, udp_port);
  }

  void VspHostCoordinator::configure_gateway_port_mapper(
    bool enable_gateway_mapper,
    uint32_t lease_secs
  ) noexcept {
    gateway_port_map_lease_sec_.store(
      policy::clamp_gateway_port_map_lease_sec(lease_secs),
      std::memory_order_release
    );
    gateway_port_mapper_enabled_.store(enable_gateway_mapper, std::memory_order_release);
    if (!enable_gateway_mapper) {
      gateway_port_mapper_active_.store(false, std::memory_order_release);
      (void) vibe::quic::VspServerRuntime::stop_gateway_port_mapper();
      return;
    }
    if (is_active()) {
      sync_gateway_port_mapper_for_port(bound_port());
    }
  }

  void VspHostCoordinator::configure_manual_wan_endpoint(
    std::string host,
    uint16_t external_port
  ) noexcept {
    try {
      const auto first = host.find_first_not_of(" \t\r\n");
      if (first == std::string::npos) {
        host.clear();
      } else {
        const auto last = host.find_last_not_of(" \t\r\n");
        host = host.substr(first, last - first + 1U);
      }
      const uint16_t clamped_port = policy::clamp_vsp_external_wan_port(external_port);
      {
        std::lock_guard<std::mutex> lk(manual_wan_mutex_);
        manual_wan_host_ = std::move(host);
        manual_wan_port_ = clamped_port;
      }
      if (is_active()) sync_manual_wan_endpoint_for_port(bound_port());
    } catch (...) {
    }
  }

  std::string VspHostCoordinator::mapped_wan_endpoint() const noexcept {
    if (!is_active() ||
        (!gateway_port_mapper_active_.load(std::memory_order_acquire) &&
         !manual_wan_override_configured_.load(std::memory_order_acquire))) {
      return {};
    }
    return vibe::quic::VspServerRuntime::query_mapped_wan_endpoint();
  }

  VspCoordinatorStatusSnapshot VspHostCoordinator::status() const noexcept {
    const auto mic_stats = uplink_mic_sink_.stats();
    const auto vdd_snap = vdd_lifecycle_.snapshot();
    VspCoordinatorStatusSnapshot snap {};
    snap.quic_running = is_active();
    snap.quic_bound_port = bound_port();
    snap.gateway_port_mapper_active =
      snap.quic_running && gateway_port_mapper_active_.load(std::memory_order_acquire);
    if (snap.quic_running &&
        (snap.gateway_port_mapper_active ||
         manual_wan_override_configured_.load(std::memory_order_acquire))) {
      snap.mapped_wan_endpoint = vibe::quic::VspServerRuntime::query_mapped_wan_endpoint();
    }
    snap.client_connected = client_connected_.load(std::memory_order_acquire);
    snap.active_client_permissions = active_client_perms_.load(std::memory_order_acquire);
    snap.privacy_curtain_configured = privacy_curtain_.is_configured_enabled();
    snap.privacy_curtain_active = privacy_curtain_.is_curtain_visible();
    snap.privacy_screen_locked = privacy_curtain_.is_privacy_screen_locked();
    snap.privacy_curtain_hotkey_latched_off = privacy_curtain_.is_local_hotkey_latched_off();
    snap.vdd_disconnect_grace_sec = vdd_snap.configured_grace_sec;
    snap.vdd_phase = vdd_snap.virtual_display_allocated ? static_cast<uint32_t>(vdd_snap.phase) : 0U;
    snap.uplink_mic_frames_decoded = mic_stats.vm_mulaw_frames_decoded + mic_stats.opus_frames_decoded;
    return snap;
  }

  void VspHostCoordinator::configure_feature_flags(
    bool zero_tax_dynamic_fec,
    bool duplex_mic_aec,
    bool spatial_audio_objects
  ) noexcept {
    dynamic_fec_enabled_.store(zero_tax_dynamic_fec, std::memory_order_release);
    duplex_mic_aec_enabled_.store(duplex_mic_aec, std::memory_order_release);
    spatial_audio_enabled_.store(spatial_audio_objects, std::memory_order_release);
    if (!zero_tax_dynamic_fec) vibe::abr::set_session_dynamic_fec_active(false, 0);
  }

  void VspHostCoordinator::configure_privacy_and_vdd_policy(
    bool privacy_curtain_enabled,
    uint32_t vdd_disconnect_grace_sec,
    bool auto_mute_host_speakers
  ) noexcept {
    privacy_curtain_.set_configured_preference(privacy_curtain_enabled);
    vdd_lifecycle_.configure_policy(vdd_disconnect_grace_sec, auto_mute_host_speakers);
#if defined(VIBE_WITH_VSP_QUIC_FFI) || defined(VIBE_WITH_EASYTIER_FFI)
    if (const auto rt = current_runtime()) vibe_server_wake_host_pump(rt->raw_server_handle());
#endif
  }

  void VspHostCoordinator::notify_desktop_idle_state(bool is_sleeping) noexcept {
    const bool prev = desktop_idle_sleeping_.exchange(is_sleeping, std::memory_order_acq_rel);
    if (prev == is_sleeping) return;
    if (!is_sleeping) pending_idle_wake_flag_.store(true, std::memory_order_release);
    if (const auto rt = runtime_snapshot_.load(std::memory_order_acquire); rt != nullptr && rt->is_running()) {
      rt->set_desktop_idle(is_sleeping);
    }
  }

  void VspHostCoordinator::update_active_capture_touch_port(
    int offset_x, int offset_y, int monitor_width, int monitor_height,
    int env_width, int env_height, std::string output_name
  ) noexcept {
    if (monitor_width <= 0 || monitor_height <= 0) return;
    std::lock_guard<std::mutex> vlk(viewport_mutex_);
    active_capture_viewport_.active = true;
    active_capture_viewport_.offset_x = offset_x;
    active_capture_viewport_.offset_y = offset_y;
    active_capture_viewport_.monitor_width = monitor_width;
    active_capture_viewport_.monitor_height = monitor_height;
    active_capture_viewport_.env_width = (env_width > 0) ? env_width : monitor_width;
    active_capture_viewport_.env_height = (env_height > 0) ? env_height : monitor_height;
    active_capture_viewport_.output_name = std::move(output_name);
  }

  void VspHostCoordinator::clear_active_capture_touch_port() noexcept {
    std::lock_guard<std::mutex> vlk(viewport_mutex_);
    active_capture_viewport_ = {};
  }

  ActiveCaptureViewport VspHostCoordinator::active_capture_touch_port() const noexcept {
    std::lock_guard<std::mutex> vlk(viewport_mutex_);
    return active_capture_viewport_;
  }

  void VspHostCoordinator::stop_under_lifecycle_lock() noexcept {
    active_.store(false, std::memory_order_release);
    worker_stop_.store(true, std::memory_order_release);
#if defined(VIBE_WITH_VSP_QUIC_FFI) || defined(VIBE_WITH_EASYTIER_FFI)
    if (const auto rt = current_runtime()) {
      vibe_server_wake_host_pump(rt->raw_server_handle());
    }
#endif
    gateway_port_mapper_active_.store(false, std::memory_order_release);
    (void) vibe::quic::VspServerRuntime::stop_gateway_port_mapper();
    (void) vibe::quic::VspServerRuntime::set_manual_wan_endpoint({}, 0, 0);
    runtime_snapshot_.store(nullptr, std::memory_order_release);
    std::thread worker_to_join;
    std::unique_ptr<vibe::bridge::VspSessionBridge> bridge_to_destroy;
    std::shared_ptr<vibe::quic::VspServerRuntime> runtime_to_stop;
    {
      std::lock_guard<std::mutex> slock(step_mutex_);
      worker_to_join = std::move(pump_thread_);
      bridge_to_destroy = std::move(bridge_);
      runtime_to_stop = std::move(runtime_);
      active_bind_address_.clear();
      tracked_client_ed25519_hex_.clear();
      had_connected_client_ = false;
    }
    // A step already inside step_mutex_ can still publish the old client's
    // lock and permissions. Only tear down after detaching that runtime.
    client_connected_.store(false, std::memory_order_release);
    active_client_perms_.store(0U, std::memory_order_release);
    sync_win32_secure_desktop_broker_gate();
    vibe::abr::set_session_dynamic_fec_active(false, 0);
    privacy_curtain_.fail_safe_dismiss_all();
    vdd_lifecycle_.force_teardown_all();
    if (worker_to_join.joinable()) worker_to_join.join();
    bridge_to_destroy.reset();
    if (runtime_to_stop) {
      runtime_to_stop->stop();
      runtime_to_stop.reset();
    }
    {
      std::lock_guard<std::mutex> dlock(directive_mutex_);
      pending_directive_.reset();
      pending_session_reconfigure_.reset();
    }
    desktop_idle_sleeping_.store(false, std::memory_order_release);
    pending_idle_wake_flag_.store(false, std::memory_order_release);
    uplink_mic_sink_.reset();
  }

  bool VspHostCoordinator::start_or_reload(
    bool enabled,
    const vibe::quic::VspServerConfig &cfg,
    vibe::bridge::VspHostInputSinks host_sinks,
    bool spawn_background_pump
  ) {
    std::lock_guard<std::mutex> llock(lifecycle_mutex_);
    if (!enabled || !vibe::quic::VspServerRuntime::is_ffi_linked()) {
      stop_under_lifecycle_lock();
      return false;
    }

    if (!host_sinks.on_uplink_mic) {
      host_sinks.on_uplink_mic = [this](const vibe::quic::UplinkMicPacket &pkt) {
        (void) on_uplink_mic_packet(pkt);
      };
    }
    if (!host_sinks.on_privacy_curtain) {
      host_sinks.on_privacy_curtain = [this](bool cur_enabled) {
        privacy_curtain_.apply_client_quick_toggle(cur_enabled);
      };
    } else {
      auto user_curtain = std::move(host_sinks.on_privacy_curtain);
      host_sinks.on_privacy_curtain = [this, cb = std::move(user_curtain)](bool cur_enabled) {
        privacy_curtain_.apply_client_quick_toggle(cur_enabled);
        cb(cur_enabled);
      };
    }
    if (!host_sinks.on_reconfigure) {
      host_sinks.on_reconfigure = [this](const VibeCReconfigureEvent &ev) {
        on_session_reconfigure_event(ev);
      };
    } else {
      auto user_reconf = std::move(host_sinks.on_reconfigure);
      host_sinks.on_reconfigure = [this, cb = std::move(user_reconf)](const VibeCReconfigureEvent &ev) {
        on_session_reconfigure_event(ev);
        cb(ev);
      };
    }

    {
      std::lock_guard<std::mutex> slock(step_mutex_);
      if (runtime_ && runtime_->is_running() && active_bind_address_ == cfg.bind_address) {
        // The desktop backend owns its exact grants and applies changes
        // individually. A redundant same-port start must not revoke them.
        if (cfg.managed_enrollment) return true;
        (void) runtime_->clear_authorized_ed25519_keys();
        for (const auto &key : cfg.authorized_ed25519_keys) {
          if (!key.empty() && key[0] != '#') {
            runtime_->authorize_ed25519_key(key, VSP_PERM_ALL_DEFAULT);
          }
        }
        sync_gateway_port_mapper_for_port(runtime_->bound_port());
        sync_manual_wan_endpoint_for_port(runtime_->bound_port());
        return true;
      }
    }

    stop_under_lifecycle_lock();

    auto rt = std::make_shared<vibe::quic::VspServerRuntime>(cfg);
    const uint8_t registered_ltr_slots =
      encoder_supports_explicit_ltr_.load(std::memory_order_acquire)
        ? encoder_max_ltr_slots_.load(std::memory_order_acquire)
        : 0U;
    if (!rt->start(registered_ltr_slots > 0U)) return false;
    if (registered_ltr_slots > 0U) {
      (void) rt->set_encoder_ltr_slots(registered_ltr_slots);
    }
    auto br = std::make_unique<vibe::bridge::VspSessionBridge>(*rt, std::move(host_sinks));

    {
      std::lock_guard<std::mutex> slock(step_mutex_);
      active_bind_address_ = cfg.bind_address;
      runtime_ = rt;
      bridge_ = std::move(br);
      runtime_snapshot_.store(rt, std::memory_order_release);
      worker_stop_.store(false, std::memory_order_release);
      active_.store(true, std::memory_order_release);
      sync_gateway_port_mapper_for_port(rt->bound_port());
      sync_manual_wan_endpoint_for_port(rt->bound_port());

      if (spawn_background_pump) {
        pump_thread_ = std::thread([this]() {
          ScopedPumpWaitTimer wait_timer;
          while (!worker_stop_.load(std::memory_order_acquire)) {
            try {
              step_once(steady_now_us());
#if defined(VIBE_WITH_VSP_QUIC_FFI) || defined(VIBE_WITH_EASYTIER_FFI)
              // A still desktop is a live session. Only park after the disconnect
              // step has released held inputs and reconciled the display.
              if (!is_client_connected()) {
                const auto rt = current_runtime();
                if (!rt || worker_stop_.load(std::memory_order_acquire)) break;
                uint64_t wait_us = policy::kEasyTierSnapshotSyncIntervalUs;
                const auto deadline = vdd_lifecycle_.snapshot().grace_deadline_us;
                if (deadline && !vdd_lifecycle_.is_privacy_screen_locked()) {
                  const auto now = steady_now_us();
                  wait_us = std::min(wait_us, deadline > now ? deadline - now : uint64_t {0});
                }
                // No lifecycle, step or runtime locks held. Rust remembers a
                // launch or stop that occurred after step_once and before wait.
                const auto timeout_ms = static_cast<uint32_t>((wait_us + 999) / 1000);
                if (vibe_server_wait_host_pump(rt->raw_server_handle(), timeout_ms) >= 0) continue;
              }
#endif
            } catch (...) {
            }
            wait_timer.sleep_pump_interval();
          }
        });
      }
    }
    return true;
  }

  bool VspHostCoordinator::start_or_reload_from_host_config() {
#ifndef VIBE_VSP_COORDINATOR_STANDALONE_TEST
    if (!vibe::quic::VspServerRuntime::is_ffi_linked() || !config::easytier_vsp.vsp_quic_enabled) {
      stop();
      return false;
    }

    configure_feature_flags(
      config::easytier_vsp.vsp_zero_tax_dynamic_fec,
      config::easytier_vsp.vsp_duplex_mic_aec,
      config::easytier_vsp.vsp_spatial_audio_objects
    );
    configure_privacy_and_vdd_policy(
      config::easytier_vsp.vsp_privacy_curtain_enabled,
      policy::clamp_vdd_disconnect_grace_sec(config::easytier_vsp.vsp_vdd_disconnect_grace_sec)
    );
    const bool enable_gateway_mapper = config::easytier_vsp.easytier_enable_upnp;
    configure_gateway_port_mapper(enable_gateway_mapper, policy::kDefaultGatewayPortMapLeaseSec);
    configure_manual_wan_endpoint(
      config::easytier_vsp.vsp_external_wan_host,
      policy::clamp_vsp_external_wan_port(config::easytier_vsp.vsp_external_wan_port)
    );

    const uint16_t clamped_port = policy::clamp_vsp_quic_port(config::easytier_vsp.vsp_quic_port);
    vibe::quic::VspServerConfig cfg {};
    cfg.bind_address = policy::format_ipv4_any_bind_address(clamped_port);
    cfg.host_name = config::nvhttp.sunshine_name.empty()
                      ? std::string(policy::kDefaultVspHostDisplayName)
                      : config::nvhttp.sunshine_name;
    const std::string &anchor_state = !config::nvhttp.pkey.empty() ? config::nvhttp.pkey : config::nvhttp.file_state;
    if (!anchor_state.empty()) {
      const auto parent = std::filesystem::path(anchor_state).parent_path();
      cfg.identity_pkcs8_path =
        (parent.empty() ? std::filesystem::path(policy::kDefaultVspIdentityFilename)
                        : (parent / policy::kDefaultVspIdentityFilename))
          .string();
    }
    cfg.authorized_ed25519_keys = config::split_config_list(config::easytier_vsp.vsp_authorized_keys);
    if (config::video.max_bitrate > 0) {
      cfg.default_target_max_bitrate_kbps = static_cast<uint32_t>(config::video.max_bitrate);
    }

    const bool ok = start_or_reload(true, cfg, detail::build_production_platf_sinks(), true);
    if (ok) {
      uint16_t active_port = 0;
      if (const auto rt = runtime_snapshot_.load(std::memory_order_acquire); rt != nullptr) {
        rt->set_observability(
          config::easytier_vsp.vsp_wire_e2e_timestamps,
          policy::clamp_observability_interval(config::easytier_vsp.vsp_observability_interval)
        );
        active_port = rt->bound_port();
      }
      BOOST_LOG(info) << "VSP/1 QUIC coordinator active on UDP port " << active_port
                      << " (gateway_port_mapper=" << (is_gateway_port_mapper_active() ? "on" : "off") << ')';
    }
    return ok;
#else
    return false;
#endif
  }

  void VspHostCoordinator::stop() noexcept {
    std::lock_guard<std::mutex> llock(lifecycle_mutex_);
    stop_under_lifecycle_lock();
  }

  uint16_t VspHostCoordinator::bound_port() const noexcept {
    const auto rt = runtime_snapshot_.load(std::memory_order_acquire);
    return rt ? rt->bound_port() : 0U;
  }

  std::string VspHostCoordinator::host_ed25519_pubkey_hex() const {
    const auto rt = runtime_snapshot_.load(std::memory_order_acquire);
    return rt ? rt->host_ed25519_pubkey_hex() : std::string {};
  }

  void VspHostCoordinator::on_session_reconfigure_event(const VibeCReconfigureEvent &ev) noexcept {
    std::lock_guard<std::mutex> dlock(directive_mutex_);
    pending_session_reconfigure_ = ev;
    vibe::abr::EncoderReconfigureDirective dir = pending_directive_.value_or(vibe::abr::EncoderReconfigureDirective {});
    if (ev.target_max_bitrate_kbps > 0U) {
      dir.update_bitrate = true;
      dir.new_bitrate_kbps = ev.target_max_bitrate_kbps;
      const uint32_t fps_x100 = (ev.fps_x100 >= 100U) ? ev.fps_x100 : policy::kFallbackReconfigureFpsX100;
      dir.single_frame_vbv_bits =
        vibe::abr::TargetAbrCoordinator::compute_tight_single_frame_vbv_bits(ev.target_max_bitrate_kbps, fps_x100);
    }
    if (ev.refresh_tier >= 2U) dir.recovery_kind = vibe::abr::RecoveryDirectiveKind::ColdStartIdr;
    if (dir.update_bitrate || dir.recovery_kind != vibe::abr::RecoveryDirectiveKind::None) {
      pending_directive_ = dir;
    }
  }

  std::optional<VibeCReconfigureEvent> VspHostCoordinator::consume_pending_session_reconfigure() noexcept {
    std::lock_guard<std::mutex> dlock(directive_mutex_);
    auto out = pending_session_reconfigure_;
    pending_session_reconfigure_.reset();
    return out;
  }

  void VspHostCoordinator::unlock_privacy_screen_from_host() noexcept {
    std::lock_guard<std::mutex> lock(step_mutex_);
    clear_privacy_lock_locked();
  }

  void VspHostCoordinator::restore_default_display_from_host() noexcept {
    std::lock_guard<std::mutex> lock(step_mutex_);
    clear_privacy_lock_locked();
    if (!client_connected_.load(std::memory_order_acquire)) {
      vdd_lifecycle_.force_teardown_all();
    }
    // During a live session the user's base mode may itself be exclusive.
    // Mirror locally until the next launch, without changing saved preferences.
    privacy_curtain_.restore_from_host();
  }

  void VspHostCoordinator::clear_privacy_lock_locked() noexcept {
    if (const auto rt = runtime_snapshot_.load(std::memory_order_acquire); rt != nullptr) {
      rt->clear_privacy_screen_lock();
      while (rt->pop_privacy_curtain_event().has_value()) {}
    }
    privacy_curtain_.set_privacy_screen_locked(false);
    vdd_lifecycle_.set_privacy_screen_locked(false);
  }

  bool VspHostCoordinator::should_retain_session_display() const noexcept {
    if (!active_.load(std::memory_order_acquire)) {
      return false;
    }
    if (client_connected_.load(std::memory_order_acquire) || privacy_curtain_.is_privacy_screen_locked()) {
      return true;
    }
    const auto vdd_snap = vdd_lifecycle_.snapshot();
    return vdd_snap.phase == vibe::vdd::VddSessionPhase::UnexpectedDisconnectGraceHold &&
           vdd_snap.virtual_display_allocated;
  }

  std::optional<vibe::vdd::SudoVdaGuid> VspHostCoordinator::active_or_held_display_guid() const noexcept {
    const auto vdd_snap = vdd_lifecycle_.snapshot();
    if (vdd_snap.active_or_held_identity.has_value()) {
      return vdd_snap.active_or_held_identity->client_guid;
    }
    return std::nullopt;
  }

  void VspHostCoordinator::reconcile_client_identity_and_curtain_locked(
    uint32_t &inout_live_perms,
    uint64_t now_us
  ) noexcept {
    const bool server_locked = runtime_->is_privacy_screen_locked();
    privacy_curtain_.set_privacy_screen_locked(server_locked);
    vdd_lifecycle_.set_privacy_screen_locked(server_locked);
    const auto ed = runtime_->query_active_client_ed25519();
    if (ed.ffi_supported) {
      if (ed.connected && !ed.ed25519_pubkey_hex.empty()) {
        if (!had_connected_client_ || tracked_client_ed25519_hex_ != ed.ed25519_pubkey_hex) {
          if (had_connected_client_ && bridge_) {
            (void) bridge_->release_all_held_inputs();
          }
          const auto vdd_rc = vdd_lifecycle_.on_client_connected(
            ed.ed25519_pubkey_hex, runtime_->host_ed25519_pubkey_hex(), now_us
          );
          const bool curtain_ok =
            privacy_curtain_.on_session_started(runtime_->host_ed25519_pubkey_hex(), ed.ed25519_pubkey_hex);
          if (vdd_rc == vibe::vdd::VddConnectOutcome::RejectedSelfLoopback || !curtain_ok) {
            inout_live_perms = 0U;
            tracked_client_ed25519_hex_.clear();
            had_connected_client_ = false;
            client_connected_.store(false, std::memory_order_release);
            return;
          }
          tracked_client_ed25519_hex_ = ed.ed25519_pubkey_hex;
          had_connected_client_ = true;
          client_connected_.store(true, std::memory_order_release);
        } else if (privacy_curtain_.is_self_loopback_blocked()) {
          inout_live_perms = 0U;
          client_connected_.store(false, std::memory_order_release);
        }
      } else {
        // Disconnect edge (`rc == 0`): zero permissions immediately before async tokio teardown completes!
        inout_live_perms = 0U;
        client_connected_.store(false, std::memory_order_release);
        if (had_connected_client_) {
          had_connected_client_ = false;
          tracked_client_ed25519_hex_.clear();
          if (bridge_) (void) bridge_->release_all_held_inputs();
          vdd_lifecycle_.on_client_disconnected(ed.last_disconnect_was_graceful, now_us);
        }
        while (runtime_->pop_privacy_curtain_event().has_value()) {
        }
      }
    } else {
      const bool now_conn = (inout_live_perms != 0U);
      client_connected_.store(now_conn, std::memory_order_release);
      if (now_conn && !had_connected_client_) {
        had_connected_client_ = true;
        (void) privacy_curtain_.on_session_started(runtime_->host_ed25519_pubkey_hex(), {});
      } else if (!now_conn && had_connected_client_) {
        had_connected_client_ = false;
        if (bridge_) (void) bridge_->release_all_held_inputs();
        privacy_curtain_.fail_safe_dismiss_all();
      }
    }
    (void) vdd_lifecycle_.tick(now_us);
  }

  void VspHostCoordinator::step_once(uint64_t now_us) {
    if (!active_.load(std::memory_order_acquire)) return;
    vibe::abr::EncoderReconfigureDirective dir {};
    bool has_dir = false;
    {
      std::lock_guard<std::mutex> slock(step_mutex_);
      if (!active_.load(std::memory_order_relaxed) || !runtime_ || !bridge_ || !runtime_->is_running()) return;
      uint32_t live_perms = runtime_->active_client_permissions();
      reconcile_client_identity_and_curtain_locked(live_perms, now_us);
      if (active_client_perms_.exchange(live_perms, std::memory_order_acq_rel) != live_perms) {
        sync_win32_secure_desktop_broker_gate();
      }
      const auto drained = bridge_->pump_once();
      const bool has_live_client = client_connected_.load(std::memory_order_relaxed);
      if (!has_live_client &&
          (drained.input_events_drained + drained.gamepad_events_drained + drained.touch_frames_drained) > 0U) {
        (void) bridge_->release_all_held_inputs();
      }

      const uint32_t pumped = drained.input_events_drained + drained.gamepad_events_drained +
                              drained.key_syncs_drained + drained.touch_frames_drained +
                              drained.ime_events_drained + drained.uplink_mic_packets_drained +
                              drained.reconfigure_events_drained +
                              (has_live_client ? drained.privacy_curtain_events_drained : 0U);
      if (pumped > 0U && desktop_idle_sleeping_.exchange(false, std::memory_order_acq_rel)) {
        pending_idle_wake_flag_.store(true, std::memory_order_release);
        runtime_->set_desktop_idle(false);
      }
      dir = runtime_->tick(now_us);
      const uint8_t rec_fec = fec_target(runtime_->latest_recommended_fec_pct());
      vibe::abr::set_session_dynamic_fec_active(
        dynamic_fec_enabled_.load(std::memory_order_relaxed) && (live_perms != 0U),
        rec_fec
      );
      has_dir = dir.update_bitrate || (dir.recovery_kind != vibe::abr::RecoveryDirectiveKind::None);
    }
    if (has_dir) {
      std::lock_guard<std::mutex> dlock(directive_mutex_);
      if (pending_directive_.has_value()) {
        if (dir.update_bitrate) {
          pending_directive_->update_bitrate = true;
          pending_directive_->new_bitrate_kbps = dir.new_bitrate_kbps;
          pending_directive_->single_frame_vbv_bits = dir.single_frame_vbv_bits;
        }
        if (dir.recovery_kind != vibe::abr::RecoveryDirectiveKind::None &&
            pending_directive_->recovery_kind != vibe::abr::RecoveryDirectiveKind::ColdStartIdr) {
          pending_directive_->recovery_kind = dir.recovery_kind;
          pending_directive_->repair_ltr_slot = dir.repair_ltr_slot;
          pending_directive_->repair_ltr_frame_id = dir.repair_ltr_frame_id;
        }
      } else {
        pending_directive_ = dir;
      }
    }
  }

  void VspHostCoordinator::register_encoder_ltr_capability(EncoderLtrCapability cap) noexcept {
    const uint8_t clamped_slots = cap.supports_explicit_ltr
      ? std::min<uint8_t>(cap.max_ltr_slots, 4U)
      : 0U;
    const bool explicit_ltr = cap.supports_explicit_ltr && clamped_slots > 0U;
    encoder_max_ltr_slots_.store(clamped_slots, std::memory_order_release);
    encoder_supports_rfi_fallback_.store(cap.supports_rfi_fallback, std::memory_order_release);
    encoder_dpb_depth_.store(cap.dpb_depth, std::memory_order_release);
    encoder_supports_explicit_ltr_.store(explicit_ltr, std::memory_order_release);
    if (const auto rt = runtime_snapshot_.load(std::memory_order_acquire); rt != nullptr && rt->is_running()) {
      (void) rt->set_encoder_ltr_slots(clamped_slots);
    }
  }

  EncoderLtrCapability VspHostCoordinator::encoder_ltr_capability() const noexcept {
    EncoderLtrCapability cap {};
    cap.supports_explicit_ltr = encoder_supports_explicit_ltr_.load(std::memory_order_acquire);
    cap.max_ltr_slots = cap.supports_explicit_ltr
      ? encoder_max_ltr_slots_.load(std::memory_order_acquire)
      : 0U;
    cap.supports_rfi_fallback = encoder_supports_rfi_fallback_.load(std::memory_order_acquire);
    cap.dpb_depth = encoder_dpb_depth_.load(std::memory_order_acquire);
    return cap;
  }

  std::optional<vibe::abr::EncoderReconfigureDirective>
  VspHostCoordinator::consume_pending_encoder_directive() noexcept {
    if (!active_.load(std::memory_order_relaxed)) return std::nullopt;
    std::lock_guard<std::mutex> dlock(directive_mutex_);
    auto out = pending_directive_;
    pending_directive_.reset();
    if (out && out->recovery_kind != vibe::abr::RecoveryDirectiveKind::None) {
      const bool explicit_ltr = encoder_supports_explicit_ltr_.load(std::memory_order_acquire);
      const uint8_t max_slots = encoder_max_ltr_slots_.load(std::memory_order_acquire);
      const bool can_use_ltr_repair =
        out->recovery_kind == vibe::abr::RecoveryDirectiveKind::LtrDirectedPFrame &&
        explicit_ltr && max_slots > 0U && out->repair_ltr_slot < max_slots;
      if (!can_use_ltr_repair) {
        out->recovery_kind = vibe::abr::RecoveryDirectiveKind::ColdStartIdr;
        out->repair_ltr_slot = 0;
        out->repair_ltr_frame_id = 0;
      }
    }
    return out;
  }

  bool VspHostCoordinator::on_cursor_shape(
    uint64_t shape_hash, uint32_t standard_kind, bool visible,
    uint32_t width, uint32_t height, int32_t hotspot_x, int32_t hotspot_y,
    const uint8_t *rgba_ptr, std::size_t rgba_len
  ) noexcept {
    if (!active_.load(std::memory_order_relaxed)) return false;
    const auto rt = runtime_snapshot_.load(std::memory_order_acquire);
    if (!rt || !rt->is_running()) return false;
    if (desktop_idle_sleeping_.exchange(false, std::memory_order_acq_rel)) {
      pending_idle_wake_flag_.store(true, std::memory_order_release);
      rt->set_desktop_idle(false);
    }
    return rt->push_cursor_shape(
      shape_hash, standard_kind, visible, width, height, hotspot_x, hotspot_y, rgba_ptr, rgba_len
    );
  }

  int VspHostCoordinator::on_encoded_video_access_unit(
    uint8_t track_id, uint32_t frame_id, bool is_idr, bool /*after_ref_frame_invalidation*/,
    const uint8_t *payload, std::size_t len,
    const vibe::telemetry::HostFrameStageTimings *stage_timings,
    const EncodedVideoLtrMetadata *ltr_meta
  ) noexcept {
    if (!active_.load(std::memory_order_relaxed) || !payload || len == 0) return 0;
    const auto rt = runtime_snapshot_.load(std::memory_order_acquire);
    if (!rt || !rt->is_running()) return 0;
    const bool explicit_ltr = encoder_supports_explicit_ltr_.load(std::memory_order_acquire);
    const uint8_t max_slots = explicit_ltr ? encoder_max_ltr_slots_.load(std::memory_order_acquire) : 0U;

    // Stamp LTR wire flags solely from authoritative per-frame encoder metadata.
    uint8_t flags = VSP_VIDEO_FLAG_END_OF_FRAME;
    if (is_idr) flags |= VSP_VIDEO_FLAG_KEYFRAME;
    std::optional<uint8_t> explicit_mark_slot;
    std::optional<uint8_t> explicit_ref_slot;
    if (max_slots > 0U && ltr_meta != nullptr) {
      if (ltr_meta->ltr_marked && ltr_meta->ltr_slot < max_slots) {
        flags |= VSP_VIDEO_FLAG_LTR_MARK;
        explicit_mark_slot = ltr_meta->ltr_slot;
      }
      if (!is_idr && ltr_meta->is_ltr_repair && ltr_meta->repair_ltr_slot < max_slots) {
        flags |= VSP_VIDEO_FLAG_LTR_REPAIR;
        explicit_ref_slot = ltr_meta->repair_ltr_slot;
      }
    }
    if (pending_idle_wake_flag_.exchange(false, std::memory_order_acq_rel)) {
      flags |= VSP_VIDEO_FLAG_DESKTOP_IDLE_WAKE;
    }
    const uint8_t fec_pct = fec_target(rt->latest_recommended_fec_pct());
    const uint8_t min_parity = (fec_pct > 0U && (is_idr || explicit_ref_slot.has_value())) ? 1U : 0U;
    return rt->send_video_frame_packetized_ltr(
      track_id, frame_id, flags, explicit_mark_slot, explicit_ref_slot,
      fec_pct, min_parity, payload, len, stage_timings
    );
  }

  int64_t VspHostCoordinator::on_encoded_audio_packet(
    uint16_t channels_mask, uint16_t rms_energy_q15, uint32_t frame_duration_us,
    const uint8_t *opus_payload, std::size_t opus_len,
    std::optional<std::pair<int16_t, int16_t>> spatial_azimuth_elevation_cdeg
  ) noexcept {
    if (!active_.load(std::memory_order_relaxed) || !opus_payload || opus_len == 0) return 0;
    const auto rt = runtime_snapshot_.load(std::memory_order_acquire);
    if (!rt || !rt->is_running()) return 0;
    const auto effective_spatial =
      spatial_audio_enabled_.load(std::memory_order_relaxed) ? spatial_azimuth_elevation_cdeg : std::nullopt;
    const int16_t az_cdeg = effective_spatial.has_value() ? effective_spatial->first : int16_t {0};
    const int16_t el_cdeg = effective_spatial.has_value() ? effective_spatial->second : int16_t {0};
    return rt->send_spatial_audio_frame(
      channels_mask, rms_energy_q15, frame_duration_us,
      az_cdeg, el_cdeg, effective_spatial.has_value(), opus_payload, opus_len
    );
  }

  bool VspHostCoordinator::on_uplink_mic_packet(const vibe::quic::UplinkMicPacket &pkt) noexcept {
    if (!duplex_mic_aec_enabled_.load(std::memory_order_relaxed)) return false;
    try {
      return uplink_mic_sink_.ingest_packet(pkt, true);
    } catch (...) {
      return false;
    }
  }

}  // namespace vibe::coordinator
