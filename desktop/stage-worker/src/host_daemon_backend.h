/**
 * @file desktop/stage-worker/src/host_daemon_backend.h
 * @brief `LiveHostDaemonBackend` implementing `IVspLocalHostControlBackend` for `vv-host-daemon`.
 */
#pragma once

#include "ui_messages.h"
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <functional>
#include <mutex>
#include <optional>
#include <random>
#include <stdexcept>
#include <string>
#include <vector>

#include <nlohmann/json.hpp>

#include "stream_telemetry.h"
#include "host_audio_streamer.h"
#include "host_os_bridge.h"
#include "host_win_session.h"
#include "host_screen_capture.h"
#include "host_video_encoder.h"
#include "host_experiments.h"
#include "host_easytier_rpc.h"
#include "host_mesh_settings.h"
#include "host_network_debug.h"
#include "host_pairing_status.h"
#include "host_client_records.h"
#include "host_interaction.h"
#include "src/easytier/easytier_runtime.h"
#include "src/vibe_quic/vibe_quic_ffi.h"
#include "src/vibe_quic/vibe_quic_runtime.h"
#include "src/vsp_host_coordinator.h"
#include "src/vsp_local_ipc_server.h"
#include "src/vsp_network_policy.h"

#if defined(_WIN32)
  #include <windows.h>
  #include "src/platform/windows/win32_display_recovery.h"
#endif

#include "host_platform.h"

namespace vibe::host_daemon {

  inline uint64_t unix_now_sec() noexcept {
    using namespace std::chrono;
    return static_cast<uint64_t>(
      duration_cast<seconds>(system_clock::now().time_since_epoch()).count()
    );
  }

  inline std::string random_pin6() {
    std::random_device rd;
    std::uniform_int_distribution<uint32_t> dist(100000U, 999999U);
    return std::to_string(dist(rd));
  }

  inline bool is_hex64(const std::string &s) noexcept {
    if (s.size() != 64U) return false;
    return std::all_of(s.begin(), s.end(), [](unsigned char c) {
      return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
    });
  }

  inline std::string to_lower_ascii(std::string s) {
    for (char &c : s) {
      if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
    }
    return s;
  }

  class LiveHostDaemonBackend final : public vibe::local_ipc::IVspLocalHostControlBackend {
  public:
    explicit LiveHostDaemonBackend(bool force_active_session = false)
        : config_dir_(win_session::resolve_shared_host_config_dir(HostOsBridge::default_app_config_dir(), force_active_session)),
          state_file_(config_dir_ / "host_daemon_state.json"),
          pkcs8_file_(config_dir_ / "host_identity.pkcs8"),
          probed_encoder_(HostVideoEncoder::probe_working_encoder_label(false)),
          force_active_session_(force_active_session),
          session_network_owner_(force_active_session || win_session::is_this_daemon_active_session_owner()),
          session_owner_atomic_(session_network_owner_) {
      const auto [scr_w, scr_h] = HostScreenCapturer::query_primary_screen_extent();
      native_res_label_ = std::to_string(scr_w) + "x" + std::to_string(scr_h);
      stream_width_.store(scr_w, std::memory_order_relaxed);
      stream_height_.store(scr_h, std::memory_order_relaxed);

      init_default_config_and_apps();
      if (!load_persisted_state()) throw std::runtime_error("Cannot read host state");

      std::lock_guard<std::mutex> lock(mtx_);
      apply_runtime_configuration_locked(true);
      save_persisted_state_locked();
    }

    ~LiveHostDaemonBackend() override {
      stop_all();
    }

    void stop_all() noexcept {
      std::lock_guard<std::mutex> lock(mtx_);
      if (lan_beacon_handle_ != 0U) {
        vibe_lan_beacon_stop(lan_beacon_handle_);
        lan_beacon_handle_ = 0U;
      }
      vibe::coordinator::VspHostCoordinator::instance().stop();
      vibe::easytier::EasyTierHostRuntime::instance().stop();
    }

    HostOsBridge &os_bridge() noexcept { return os_bridge_; }
    [[nodiscard]] bool is_self_test() const noexcept { return force_active_session_; }
    [[nodiscard]] bool is_session_network_owner() const noexcept { return session_owner_atomic_.load(std::memory_order_acquire); }
    void set_shutdown_callback(std::function<void()> cb) { std::lock_guard<std::mutex> lock(mtx_); shutdown_cb_ = std::move(cb); }
    bool request_graceful_shutdown() override {
      std::function<void()> cb;
      { std::lock_guard<std::mutex> lock(mtx_); cb = shutdown_cb_; }
      if (cb) { cb(); return true; }
      return false;
    }
    void reconcile_active_session_ownership() {
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      const bool preserve = session_network_owner_ && (coord.is_client_connected() || coord.should_retain_session_display());
      const bool want_owner = force_active_session_ || win_session::is_this_daemon_active_session_owner(preserve);
      std::lock_guard<std::mutex> lock(mtx_);
      if (want_owner != session_network_owner_) {
        if (want_owner && !load_persisted_state()) return;
        session_network_owner_ = want_owner;
        session_owner_atomic_.store(want_owner, std::memory_order_release);
        apply_runtime_configuration_locked(want_owner);
      } else if (want_owner && host_enabled_ && !coord.is_active()) {
        apply_runtime_configuration_locked(true);
      }
    }
    [[nodiscard]] uint32_t target_width() const noexcept { return stream_width_.load(std::memory_order_acquire); }
    [[nodiscard]] uint32_t target_height() const noexcept { return stream_height_.load(std::memory_order_acquire); }
    [[nodiscard]] uint32_t target_fps() const noexcept { return stream_fps_.load(std::memory_order_acquire); }
    [[nodiscard]] uint32_t target_bitrate_kbps() const noexcept { return stream_bitrate_kbps_.load(std::memory_order_acquire); }
    [[nodiscard]] bool prefer_hevc() const noexcept { return prefer_hevc_.load(std::memory_order_acquire); }
    [[nodiscard]] EncoderTuning encoder_tuning() const { return {qp_.load(), nvenc_preset_.load(), qsv_preset_.load(), amd_quality_.load()}; }
    [[nodiscard]] bool stream_audio_enabled() const noexcept { return stream_audio_.load(std::memory_order_acquire); }
    [[nodiscard]] const std::filesystem::path &config_dir() const noexcept { return config_dir_; }

    HostInteraction interaction;
    StreamCaptureOptions capture_options(bool gpu, bool system, uint32_t flags) const noexcept {
      return {capture_.load(), target_fps(), gpu && direct_input_.load(), system, flags};
    }

    void record_live_frame_metrics(
      uint32_t cap_us,
      uint32_t enc_us,
      const std::string &cap_backend,
      const std::string &enc_name,
      const video::BudgetMetrics &budget,
      bool sent
    ) {
      last_capture_us_.store(cap_us, std::memory_order_relaxed);
      last_encode_us_.store(enc_us, std::memory_order_relaxed);
      if (sent) frames_encoded_.fetch_add(1U, std::memory_order_relaxed);
      std::lock_guard<std::mutex> lock(telemetry_mtx_);
      frame_budget_ = budget;
      active_capture_backend_ = cap_backend;
      if (!enc_name.empty()) {
        active_encoder_name_ = enc_name;
      }
    }

    void apply_session_reconfigure(const VibeCReconfigureEvent &ev) {
      if (ev.width >= 320U && ev.height >= 240U) {
        stream_width_.store(ev.width, std::memory_order_release);
        stream_height_.store(ev.height, std::memory_order_release);
      }
      if (ev.fps_x100 >= 1500U) {
        stream_fps_.store((std::min(ev.fps_x100, 24000U) + 50U) / 100U, std::memory_order_release);
      }
      if (ev.target_max_bitrate_kbps >= 1500U) {
        stream_bitrate_kbps_.store(std::min(ev.target_max_bitrate_kbps, 250000U), std::memory_order_release);
      }
    }

    void sync_authorized_clients_periodic() {
      std::lock_guard<std::mutex> lock(mtx_);
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      if (auto rt = coord.current_runtime(); rt && !coord.is_client_connected()) {
        publish_physical_mode(rt->raw_server_handle());
      }
      if (sync_clients_from_runtime_locked()) {
        save_persisted_state_locked();
      }
    }

    nlohmann::json get_status() override {
      std::lock_guard<std::mutex> lock(mtx_);
      if (sync_clients_from_runtime_locked()) save_persisted_state_locked();
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      const auto snap = coord.status();
      const auto et_snap = vibe::easytier::EasyTierHostRuntime::instance().snapshot();

      std::string active_name;
      std::string active_transport;
      uint64_t pin_status = 0, invitation_status = 0;
      if (auto rt = coord.current_runtime(); rt != nullptr) {
        pin_status = vibe_server_controller_pin_status(rt->raw_server_handle());
        invitation_status = vibe_server_invitation_status(rt->raw_server_handle());
        const auto cli = rt->query_active_client_ed25519();
        if (cli.connected && !cli.ed25519_pubkey_hex.empty()) {
          active_name = ::vv::ui::remote_device() + cli.ed25519_pubkey_hex.substr(0, 8);
          for (const auto &c : clients_) {
            if (to_lower_ascii(c.ed25519_pubkey_hex) == to_lower_ascii(cli.ed25519_pubkey_hex)) {
              active_name = c.display_name;
              break;
            }
          }
          active_transport = active_transport_name(vibe_server_active_route_cost(rt->raw_server_handle()));
        }
      }

      const std::string live_fp = coord.host_ed25519_pubkey_hex();
      nlohmann::json out = {
        {"ipc_connected", true},
        {"os_family", host_platform},
        {"host_enabled", host_enabled_},
        {"session_active_owner", session_network_owner_},
        {"pin_pairing", controller_pin_status(pin_status)},
        {"invitation_pairing", controller_pin_status(invitation_status)},
        {"quic_running", snap.quic_running},
        {"quic_bound_port", snap.quic_bound_port},
        {"host_ed25519_pubkey_hex", !live_fp.empty() ? live_fp : persisted_host_ed25519_hex_},
        {"host_name", config_store_.value("sunshine_name", std::string("VVRemote-PC"))},
        {"gateway_port_mapper_active", snap.gateway_port_mapper_active},
        {"mapped_wan_endpoint", snap.mapped_wan_endpoint},
        {"client_connected", snap.client_connected},
        {"active_client_bitrate_kbps", stream_bitrate_kbps_.load(std::memory_order_relaxed)},
        {"active_client_permissions", snap.active_client_permissions},
        {"input_paused", os_bridge_.is_input_paused()},
        {"privacy_curtain_active", snap.privacy_curtain_active},
        {"privacy_screen_locked", snap.privacy_screen_locked},
        {"vdd_disconnect_grace_sec", snap.vdd_disconnect_grace_sec},
        {"vdd_phase", snap.vdd_phase},
        {"easytier_enabled", et_snap.running},
      };
      if (!active_name.empty()) {
        out["active_client_name"] = active_name;
        out["active_client_transport"] = active_transport;
      }
      return out;
    }

    nlohmann::json set_host_enabled(bool enabled) override {
      std::lock_guard<std::mutex> lock(mtx_);
      host_enabled_ = enabled;
      config_store_["vsp_quic_enabled"] = enabled;
      apply_runtime_configuration_locked(true);
      save_persisted_state_locked();
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      const auto snap = coord.status();
      return {
        {"ipc_connected", true},
        {"host_enabled", host_enabled_},
        {"quic_running", snap.quic_running},
        {"quic_bound_port", snap.quic_bound_port},
        {"host_ed25519_pubkey_hex", coord.host_ed25519_pubkey_hex()},
      };
    }

    nlohmann::json get_config() override {
      std::lock_guard<std::mutex> lock(mtx_);
      return config_store_;
    }

    nlohmann::json save_config(const nlohmann::json &patch) override {
      std::lock_guard<std::mutex> lock(mtx_);
      const uint16_t prev_port = static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999));
      const std::string prev_name = config_store_.value("sunshine_name", std::string("VVRemote-PC"));

      if (patch.is_object()) {
        for (auto it = patch.begin(); it != patch.end(); ++it) {
          if (it.key() != "vsp_allow_winlogon_secure_desktop" && !HostExperiments::retired(it.key())) config_store_[it.key()] = it.value();
        }
      }
      config_store_["vsp_quic_port"] = std::clamp(config_store_.value("vsp_quic_port", 47999), 1024, 65534);
      config_store_["easytier_listener_port"] = std::clamp(config_store_.value("easytier_listener_port", 11010), 1024, 65534);
      config_store_["vsp_vdd_disconnect_grace_sec"] = std::clamp(config_store_.value("vsp_vdd_disconnect_grace_sec", 300), 0, 3600);

      if (config_store_.contains("vsp_quic_enabled") && config_store_["vsp_quic_enabled"].is_boolean()) {
        host_enabled_ = config_store_["vsp_quic_enabled"].get<bool>();
      }
      const char *dl_key = (config_store_.contains("vsp_file_transfer_dir") && config_store_["vsp_file_transfer_dir"].is_string()) ? "vsp_file_transfer_dir" : "download_dir";
      if (config_store_.contains(dl_key) && config_store_[dl_key].is_string() && !config_store_[dl_key].get<std::string>().empty()) {
        os_bridge_.set_download_directory(config_store_[dl_key].get<std::string>());
      }

      const uint16_t new_port = static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999));
      const std::string new_name = config_store_.value("sunshine_name", std::string("VVRemote-PC"));
      apply_runtime_configuration_locked((new_port != prev_port) || (new_name != prev_name));
      save_persisted_state_locked();
      return config_store_;
    }

    vibe::local_ipc::ArmedPairingTicket arm_pairing(
      bool high_entropy_qr,
      const std::string &host_hint,
      const std::string &device_name
    ) override {
      std::lock_guard<std::mutex> lock(mtx_);
      if (sync_clients_from_runtime_locked()) save_persisted_state_locked();
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      if (!coord.is_active() && host_enabled_) {
        apply_runtime_configuration_locked(true);
      }
      const uint16_t port = coord.bound_port() != 0
        ? coord.bound_port()
        : static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999));
      const std::string fp = coord.host_ed25519_pubkey_hex();
      const std::string lan_ip = HostOsBridge::detect_local_lan_ipv4();
      const auto effective_host = pairing_host(lan_ip, port, host_hint);

      const std::string pin = high_entropy_qr ? std::string{} : random_pin6();
      std::string uri;
      uint64_t invitation_id = 0;
      if (auto rt = coord.current_runtime(); rt != nullptr) {
        if (high_entropy_qr) {
          if (auto armed_uri = rt->arm_one_time_enrollment_uri(effective_host); armed_uri.has_value()) {
            uri = *armed_uri;
            invitation_id = vibe_server_invitation_status(rt->raw_server_handle()) >> 8;
            records_.invitation = {invitation_id, client_label(device_name)};
          }
        } else {
          (void) rt->arm_enrollment_token(pin);
          uri = "vsp://pair?host=" + effective_host + "&fp=" + fp + "&token=" + pin;
        }
      }
      return vibe::local_ipc::ArmedPairingTicket {
        .short_pin = pin,
        .enrollment_uri = uri,
        .host_ed25519_pubkey_hex = fp,
        .ttl_seconds = uri.empty() ? 0U : 300U,
        .invitation_id = invitation_id ? std::to_string(invitation_id) : std::string{},
      };
    }

    std::vector<vibe::local_ipc::PairedClientRecord> list_clients() override {
      std::lock_guard<std::mutex> lock(mtx_);
      if (sync_clients_from_runtime_locked()) {
        save_persisted_state_locked();
      }
      return clients_;
    }

    bool update_client_permissions(const std::string &ed25519_hex, uint32_t permissions_mask) override {
      if (!is_hex64(ed25519_hex)) return false;
      std::lock_guard<std::mutex> lock(mtx_);
      const std::string norm = to_lower_ascii(ed25519_hex);
      const uint32_t clean_mask = permissions_mask & VSP_PERM_ALL_DEFAULT;
      bool found = false;
      for (auto &c : clients_) {
        if (to_lower_ascii(c.ed25519_pubkey_hex) == norm) {
          c.permissions_mask = clean_mask;
          found = true;
        }
      }
      if (!found) {
        clients_.push_back(vibe::local_ipc::PairedClientRecord {
          .ed25519_pubkey_hex = norm,
          .display_name = ::vv::ui::authorized_device() + norm.substr(0, 8) + ")",
          .permissions_mask = clean_mask,
          .currently_connected = false,
          .last_seen_unix_sec = 0,
        });
      }
      if (auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime(); rt != nullptr) {
        // The legacy authorization FFI interprets 0 as the default grant.
        if (clean_mask == 0U) {
          (void) vibe_server_revoke_ed25519(rt->raw_server_handle(), norm.c_str());
        } else {
          (void) rt->authorize_ed25519_key(norm, clean_mask);
        }
      }
      save_persisted_state_locked();
      return true;
    }

    bool revoke_client(const std::string &ed25519_hex) override {
      std::lock_guard<std::mutex> lock(mtx_);
      const std::string norm = to_lower_ascii(ed25519_hex);
      const auto before = clients_.size();
      clients_.erase(std::remove_if(clients_.begin(), clients_.end(),
        [&](const auto &c) { return to_lower_ascii(c.ed25519_pubkey_hex) == norm; }), clients_.end());
      if (auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
          rt != nullptr && rt->raw_server_handle() != 0U) {
        (void) vibe_server_revoke_ed25519(rt->raw_server_handle(), norm.c_str());
      }
      if (clients_.size() != before) save_persisted_state_locked();
      return clients_.size() != before;
    }

    bool prepare_update() override {
      const auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
      return rt && vibe_server_notify_host_updating(rt->raw_server_handle()) == 1;
    }
    bool kick_active_session(const std::string & /*reason*/) override {
      std::lock_guard<std::mutex> lock(mtx_);
      os_bridge_.set_input_paused(false);
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      coord.set_privacy_curtain_from_host_ui(false);
      if (auto rt = coord.current_runtime(); rt != nullptr && rt->raw_server_handle() != 0U) {
        (void) vibe_server_kick_active_client(rt->raw_server_handle());
      }
      for (auto &c : clients_) c.currently_connected = false;
      return true;
    }

    bool set_pause_remote_input(bool paused) override { os_bridge_.set_input_paused(paused); return true; }

    bool set_privacy_curtain(bool enabled) override {
      if (enabled && !supports_privacy_curtain) return false;
      std::lock_guard<std::mutex> lock(mtx_);
      config_store_["vsp_privacy_curtain_enabled"] = enabled;
      vibe::coordinator::VspHostCoordinator::instance().set_privacy_curtain_from_host_ui(enabled);
      save_persisted_state_locked();
      return true;
    }

    std::vector<vibe::local_ipc::HostAppEntry> list_apps() override {
      std::lock_guard<std::mutex> lock(mtx_);
      return apps_;
    }

    vibe::local_ipc::HostAppEntry save_app(const vibe::local_ipc::HostAppEntry &app) override {
      std::lock_guard<std::mutex> lock(mtx_);
      vibe::local_ipc::HostAppEntry clean = app;
      if (clean.id.empty()) clean.id = "app-" + std::to_string(apps_.size() + 1U);
      bool updated = false;
      for (auto &existing : apps_) {
        if (existing.id == clean.id) { existing = clean; updated = true; break; }
      }
      if (!updated) apps_.push_back(clean);
      sync_bootstrap_apps_locked();
      save_persisted_state_locked();
      return clean;
    }

    bool delete_app(const std::string &app_id) override {
      std::lock_guard<std::mutex> lock(mtx_);
      const auto before = apps_.size();
      apps_.erase(
        std::remove_if(apps_.begin(), apps_.end(), [&](const auto &a) { return a.id == app_id; }),
        apps_.end()
      );
      if (apps_.size() != before) {
        sync_bootstrap_apps_locked();
        save_persisted_state_locked();
      }
      return apps_.size() != before;
    }

    nlohmann::json get_telemetry() override {
      const auto snap = vibe::coordinator::VspHostCoordinator::instance().status();
      const bool active = snap.client_connected;
      std::lock_guard<std::mutex> state_lock(mtx_);
      std::lock_guard<std::mutex> metric_lock(telemetry_mtx_);
      const auto budget = active ? frame_budget_ : video::BudgetMetrics {};
      const uint32_t cap_us = active ? last_capture_us_.load(std::memory_order_relaxed) : 0U;
      const uint32_t enc_us = active ? last_encode_us_.load(std::memory_order_relaxed) : 0U;
      auto data = frame_metrics(budget, cap_us, enc_us);
      data["target_max_bitrate_kbps"] = stream_bitrate_kbps_.load(std::memory_order_relaxed);
      data["active_fec_pct"] = config_store_.value("fec_percentage", 10);
      data["uplink_mic_frames_decoded"] = snap.uplink_mic_frames_decoded;
      data["frames_encoded"] = frames_encoded_.load(std::memory_order_relaxed);
      data["vdd_phase"] = snap.vdd_phase;
      return data;
    }

    nlohmann::json recover_virtual_display(const std::string &mode) override {
      vibe::coordinator::VspHostCoordinator::instance().restore_default_display_from_host();
#if defined(_WIN32)
      if (win_session::is_current_session_wts_active()) {
        (void) platf::display_recovery::restore_physical_displays();
        platf::display_recovery::write_cross_session_display_state(platf::display_recovery::CrossSessionDisplayMode::Clean);
      }
#endif
      return {{"recovered", true}, {"mode", mode}, {"timestamp_sec", unix_now_sec()}};
    }

    std::optional<nlohmann::json> dispatch_custom_rpc(const std::string &method, const nlohmann::json &params) override {
      if (method == "host.network_debug") return network_debug_rpc(params);
      if (method == "host.get_diagnostics") {
        std::string cap_backend, enc_name;
        {
          std::lock_guard<std::mutex> tlock(telemetry_mtx_);
          cap_backend = active_capture_backend_;
          enc_name = active_encoder_name_.empty() ? probed_encoder_ : active_encoder_name_;
        }
        const auto snap = vibe::coordinator::VspHostCoordinator::instance().status();
        const auto et_snap = vibe::easytier::EasyTierHostRuntime::instance().snapshot();
        nlohmann::json files_arr = nlohmann::json::array();
        for (const auto &f : os_bridge_.recent_received_files()) {
          files_arr.push_back({{"transfer_id", f.transfer_id}, {"file_name", f.file_name},
                               {"saved_path", f.saved_path}, {"total_bytes", f.total_bytes}});
        }
        const auto audio_env = probe_host_audio_environment();
        nlohmann::json diag = {
          {"udp_quic_listening", snap.quic_running}, {"quic_bound_port", snap.quic_bound_port},
          {"lan_ip", HostOsBridge::detect_local_lan_ipv4()}, {"mapped_wan_endpoint", snap.mapped_wan_endpoint},
          {"hw_encoder", enc_name}, {"capture_backend", cap_backend}, {"native_resolution", native_res_label_},
          {"easytier_running", et_snap.running}, {"easytier_min_route_cost", et_snap.min_peer_route_cost},
          {"easytier_network_info_json", et_snap.raw_network_info_json}, {"easytier_last_error", et_snap.last_error},
          {"download_dir", os_bridge_.download_directory()}, {"received_files", std::move(files_arr)},
          {"audio_supported_os", audio_env.supported_os}, {"audio_physical_render_count", audio_env.physical_render_count},
          {"audio_virtual_sink_installed", audio_env.virtual_sink_installed}, {"audio_virtual_sink_name", audio_env.virtual_sink_name},
        };
        append_easytier_diagnostics(diag, et_snap);
        return diag;
      }
      if (auto et_rpc = handle_easytier_controller_rpc(method, params); et_rpc.has_value()) {
        return et_rpc;
      }
      if (method == "host.capture_preview") {
        const uint32_t max_w = std::clamp(params.value("max_width", 320U), 64U, 960U);
        const uint32_t max_h = std::clamp(params.value("max_height", 180U), 48U, 540U);
        HostScreenCapturer preview_cap;
        CapturedDesktopFrame frm {};
#if defined(__APPLE__)
        if (is_self_test()) return nlohmann::json {{"ok", HostScreenCapturer::self_test_frame(frm) &&
            !HostScreenCapturer::encode_preview_bmp_data_uri(frm, max_w, max_h).empty()}};
#endif
        if (!preview_cap.capture_next_frame(0U, frm)) return nlohmann::json {{"ok", false}};
        return nlohmann::json {
          {"ok", true}, {"width", frm.width}, {"height", frm.height}, {"backend", frm.backend_name},
          {"data_uri", HostScreenCapturer::encode_preview_bmp_data_uri(frm, max_w, max_h)},
        };
      }
      if (method == "host.rename_client") {
        const auto key = to_lower_ascii(params.value("ed25519_pubkey_hex", std::string{}));
        const auto name = client_label(params.value("device_name", std::string{}));
        std::lock_guard<std::mutex> lock(mtx_);
        return nlohmann::json{{"ok", is_hex64(key) && HostClientRecords::rename(
            clients_, key, name, [&] { return save_persisted_state_locked(); })}};
      }
      if (method == "host.submit_controller_pin") {
        std::string pin;
        for (const char ch : params.value("pin", std::string {})) if (ch >= '0' && ch <= '9') pin.push_back(ch);
        if (pin.size() != 6U) return nlohmann::json {{"ok", false}, {"error", ::vv::ui::pin_digits()}};
        std::lock_guard<std::mutex> lock(mtx_);
        auto &coord = vibe::coordinator::VspHostCoordinator::instance();
        if (!coord.is_active() && host_enabled_) apply_runtime_configuration_locked(true);
        const auto rt = coord.current_runtime();
        if (sync_clients_from_runtime_locked()) save_persisted_state_locked();
        const auto result = rt && host_enabled_ && session_network_owner_
            ? vibe_server_submit_controller_pin(rt->raw_server_handle(),pin.c_str()) : -1;
        if (result > 0) records_.pin = {uint64_t(result), client_label(params.value("device_name", std::string{}))};
        return controller_pin_result(result);
      }
      if (method == "host.get_clipboard") {
        return nlohmann::json {{"ok", true}, {"text", os_bridge_.read_clipboard_utf8()}};
      }
      if (method == "host.set_clipboard") {
        const std::string text = params.value("text", std::string {});
        const bool ok = os_bridge_.write_clipboard_utf8(text);
        return nlohmann::json {{"ok", ok}};
      }
      return std::nullopt;
    }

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
      apps_ = {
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

      config_store_ = {
        {"sunshine_name", default_host_name},
        {"locale", "system"},
        {"virtual_display_mode", "shared"},
        {"virtual_display_layout", "extended"},
        {"dd_configuration_option", "ensure_active"},
        {"dd_resolution_option", "auto"},
        {"dd_refresh_rate_option", "prefer_highest"},
        {"dd_hdr_option", "auto"},
        {"dd_use_sunshine_virtual_display_driver", true},
        {"dd_config_revert_on_disconnect", true},
        {"capture", "auto"},
        {"wgc_direct_encoder_input", true},
        {"encoder", "auto"},
        {"hevc_mode", "3"},
        {"av1_mode", "3"},
        {"max_bitrate", 80000},
        {"minimum_fps_target", 60},
        {"qp", 20}, {"nvenc_preset", "1"}, {"qsv_preset", "veryfast"}, {"amd_quality", "speed"},
        {"fec_percentage", 10},
        {"stream_audio", true},
        {"audio_format", "opus"},
        {"keyboard", true},
        {"mouse", true},
        {"controller", true},
        {"high_resolution_scrolling", true},
        {"native_pen_touch", true},
        {"easytier_enabled", false},
        {"vv_mesh_defaults_version", mesh_defaults_version},
        {"easytier_network_name", ""},
        {"easytier_network_secret", ""},
        {"easytier_peers", std::string(vibe::policy::kDefaultEasyTierBootstrapPeer)},
        {"easytier_listener_port", 11010},
        {"easytier_need_p2p", true},
        {"easytier_enable_upnp", true},
        {"easytier_sym_hole_punching", true},
        {"easytier_p2p_only", false},
        {"easytier_enable_ipv6", true},
        {"easytier_latency_first", true},
        {"vsp_quic_enabled", true},
        {"vsp_quic_port", 47999},
        {"vsp_zero_tax_dynamic_fec", true},
        {"vsp_dynamic_hdr_sideband", true},
        {"vsp_duplex_mic_aec", true},
        {"vsp_spatial_audio_objects", true},
        {"vsp_privacy_curtain_enabled", false},
        {"vsp_vdd_disconnect_grace_sec", 300},
        {"vsp_wire_e2e_timestamps", true},
        {"vsp_observability_interval", 1},
        {"upnp", true},
        {"enable_discovery", true},
      };
    }

    bool load_persisted_state() {
      try {
#if defined(_WIN32)
        const auto data = host_storage::read_file(state_file_);
        if (!data) return true;
        auto root = nlohmann::json::parse(*data);
        if (!root.is_object()) return false;
#else
        std::ifstream ifs(state_file_);
        if (!ifs.is_open()) return true;
        nlohmann::json root;
        ifs >> root;
#endif
        if (root.contains("host_enabled") && root["host_enabled"].is_boolean()) {
          host_enabled_ = root["host_enabled"].get<bool>();
        }
        if (root.contains("host_ed25519_pubkey_hex") && root["host_ed25519_pubkey_hex"].is_string()) {
          const std::string saved_fp = to_lower_ascii(root["host_ed25519_pubkey_hex"].get<std::string>());
#if defined(_WIN32)
          if (is_hex64(saved_fp) && !host_storage::present(pkcs8_file_)) return false;
#endif
          if (is_hex64(saved_fp)) persisted_host_ed25519_hex_ = saved_fp;
        }
        if (root.contains("config") && root["config"].is_object()) {
          migrate_mesh_defaults(root["config"]);
          for (auto it = root["config"].begin(); it != root["config"].end(); ++it) {
            if (it.key() != "vsp_allow_winlogon_secure_desktop" && it.key() != "download_dir" &&
                !HostExperiments::retired(it.key())) config_store_[it.key()] = it.value();
          }
        }
        if (config_store_.contains("vsp_file_transfer_dir") && config_store_["vsp_file_transfer_dir"].is_string()) {
          const std::string custom_dl = config_store_["vsp_file_transfer_dir"].get<std::string>();
          if (!custom_dl.empty() && to_lower_ascii(custom_dl).find("systemprofile") == std::string::npos)
            os_bridge_.set_download_directory(custom_dl);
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
                .last_seen_unix_sec = item.value("last_access_unix_sec", uint64_t{0}),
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
        if (is_hex64(cur_fp)) persisted_host_ed25519_hex_ = to_lower_ascii(cur_fp);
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
      if (rt == nullptr || rt->raw_server_handle() == 0U) return;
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
        rt->raw_server_handle(), host_name.c_str(), dumped.c_str(), 0U
      );
    }

    bool sync_clients_from_runtime_locked() {
      auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
      if (rt == nullptr || rt->raw_server_handle() == 0U) return false;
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
      if (srv && width && height) (void) vibe_server_set_desktop_mode(srv, width, height, rate);
    }

    void apply_runtime_configuration_locked(bool rebind_quic) {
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
      prefer_hevc_.store(config_store_.value("hevc_mode", std::string("0")) != "0" &&
                         probed_encoder_.find("hevc") != std::string::npos, std::memory_order_release);
      stream_audio_.store(config_store_.value("stream_audio", true), std::memory_order_release);
      const auto opt_str = [&](const char *k) { return config_store_.contains(k) && config_store_[k].is_string() ? config_store_[k].get<std::string>() : (config_store_.contains(k) && config_store_[k].is_number_integer() ? std::to_string(config_store_[k].get<int>()) : std::string{}); };
      qp_.store(clamp_encoder_qp(config_store_.contains("qp") && config_store_["qp"].is_number_integer() ? config_store_["qp"].get<int>() : 20), std::memory_order_release);
      nvenc_preset_.store(normalize_nvenc_preset(opt_str("nvenc_preset")), std::memory_order_release); qsv_preset_.store(normalize_qsv_preset(opt_str("qsv_preset")), std::memory_order_release); amd_quality_.store(normalize_amd_quality(opt_str("amd_quality")), std::memory_order_release);

      if (!session_network_owner_) {
        if (lan_beacon_handle_ != 0U) { vibe_lan_beacon_stop(lan_beacon_handle_); lan_beacon_handle_ = 0U; }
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
        if (lan_beacon_handle_ != 0U) { vibe_lan_beacon_stop(lan_beacon_handle_); lan_beacon_handle_ = 0U; }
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
          if (!coord.is_client_connected()) publish_physical_mode(rt->raw_server_handle());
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
        const auto options = experiments_.offer(config_store_,automatic,direct_input_.load(),
                                                HostVideoEncoder::probe_support);
        (void) vibe_server_set_performance_options(rt->raw_server_handle(),options);
      }
      sync_bootstrap_apps_locked();

      const bool discovery_on = config_store_.value("enable_discovery", true);
      const uint16_t actual_port = coord.bound_port() != 0 ? coord.bound_port() : quic_port;
      const std::string fp = coord.host_ed25519_pubkey_hex();
      if (discovery_on && is_hex64(fp)) {
        if (lan_beacon_handle_ == 0U) {
          lan_beacon_handle_ = vibe_lan_beacon_start(
            host_name.c_str(), fp.c_str(), actual_port, host_platform,
            probed_encoder_.c_str(), native_res_label_.c_str(), target_fps, 0U
          );
        } else {
          (void) vibe_lan_beacon_update(
            lan_beacon_handle_, host_name.c_str(), actual_port,
            probed_encoder_.c_str(), native_res_label_.c_str(), target_fps, 0U
          );
        }
      } else if (lan_beacon_handle_ != 0U) {
        vibe_lan_beacon_stop(lan_beacon_handle_);
        lan_beacon_handle_ = 0U;
      }

      sync_easytier(actual_port);
    }

    std::mutex mtx_;
    std::filesystem::path config_dir_;
    std::filesystem::path state_file_;
    std::filesystem::path pkcs8_file_;
    std::string probed_encoder_;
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
    std::atomic<bool> prefer_hevc_ {false};
    std::atomic<bool> stream_audio_ {true};
    std::atomic<CapturePreference> capture_ {CapturePreference::Auto};
    std::atomic<bool> direct_input_ {true};
    std::atomic<int> qp_ {20};
    std::atomic<const char *> nvenc_preset_ {"p1"}, qsv_preset_ {"veryfast"}, amd_quality_ {"speed"};

    std::atomic<uint32_t> last_capture_us_ {0U};
    std::atomic<uint32_t> last_encode_us_ {0U};
    std::atomic<uint64_t> frames_encoded_ {0U};
    std::mutex telemetry_mtx_;
    video::BudgetMetrics frame_budget_ {};
    std::string active_capture_backend_ = "standby";
    std::string active_encoder_name_;
  };

}  // namespace vibe::host_daemon
