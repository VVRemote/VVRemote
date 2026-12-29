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
#if defined(VIBE_HAS_X11)
  #include "host_x11_capture.h"
#elif defined(__APPLE__)
  #include "host_apple_capture.h"
#endif
#include "host_video_encoder.h"
#include "host_experiments.h"
#include "host_hdr_policy.h"
#include "host_gpu_capabilities.h"
#include "host_easytier_rpc.h"
#include "host_settings.h"
#include "host_config_runtime.h"
#include "host_uplink_mic.h"
#include "host_network_debug.h"
#include "host_media_debug.h"
#include "host_pairing_status.h"
#include "host_client_records.h"
#include "host_state_snapshot.h"
#include <thread>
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
      if (session_network_owner_) (void)capable_host_gpus(true);
      // Never write an unowned or unchanged startup snapshot over another host.
      if (session_network_owner_ && state_dirty_ && !host_enabled_) save_persisted_state_locked();
    }

    ~LiveHostDaemonBackend() override {
      stop_all();
    }

    void stop_all() noexcept {
      std::lock_guard<std::mutex> lock(mtx_);
      if (session_network_owner_) flush_state_locked();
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
        if (!want_owner) flush_state_locked();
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
    [[nodiscard]] uint32_t target_bitrate_kbps() const noexcept {
      return host_bitrate_target(stream_bitrate_kbps_.load(), host_max_kbps_.load());
    }
    [[nodiscard]] std::shared_ptr<const HostEncoderSettings> encoder_settings() const {
      std::lock_guard lock(settings_mutex_);
      return encoder_settings_;
    }
    [[nodiscard]] HostEncoderSettings stream_encoder_settings(bool avc444) const {
      std::lock_guard lock(settings_mutex_);
      auto settings = *encoder_settings_;
      if (avc444) settings.avc444 = avc444_;
      return settings;
    }
    uint64_t render_adapter(uint32_t codec, const HostEncoderSettings &stream) const {
      if (stream.adapter_luid) return stream.adapter_luid;
      std::lock_guard lock(settings_mutex_);
      return codec && codec <= render_adapters_.size() ? render_adapters_[codec - 1] : 0;
    }
    [[nodiscard]] std::string output_name() const {
      std::lock_guard lock(settings_mutex_);
      return output_name_;
    }
    [[nodiscard]] bool prefer_hevc() const noexcept { return prefer_hevc_.load(std::memory_order_acquire); }
    [[nodiscard]] bool stream_audio_enabled() const noexcept { return stream_audio_.load(std::memory_order_acquire); }
    [[nodiscard]] const std::filesystem::path &config_dir() const noexcept { return config_dir_; }

    HostInteraction interaction;
    StreamCaptureOptions capture_options(bool gpu, bool system, uint32_t flags) const noexcept {
      return {capture_.load(), target_fps(), gpu && direct_input_.load(), system, flags};
    }

    HostMediaDebug media;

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
      stream_hdr10_.store(ev.enable_hdr10 != 0U, std::memory_order_release);
    }
    void clear_stream_hdr10() noexcept { stream_hdr10_.store(false, std::memory_order_release); }
    [[nodiscard]] HostHdrDecision hdr_policy(uint32_t codec) const noexcept {
      return resolve_host_hdr_policy(stream_hdr10_.load(std::memory_order_acquire),
        hdr10_capable_.load(std::memory_order_acquire), codec,
        dd_hdr_option_.load(std::memory_order_acquire), false);
    }

    void sync_authorized_clients_periodic() {
      std::lock_guard<std::mutex> lock(mtx_);
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      if (auto rt = coord.current_runtime(); rt && !coord.is_client_connected()) {
        (void) publish_media(rt->raw_server_handle(), false);
      }
      flush_state_locked();
    }

    nlohmann::json get_status() override {
      std::lock_guard<std::mutex> lock(mtx_);
      flush_state_locked();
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
        {"active_client_bitrate_kbps", target_bitrate_kbps()},
        {"active_client_permissions", snap.active_client_permissions},
        {"input_paused", os_bridge_.is_input_paused()},
        {"privacy_curtain_active", snap.privacy_curtain_active},
        {"privacy_curtain_configured", snap.privacy_curtain_configured},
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
      const bool previous = host_enabled_;
      host_enabled_ = enabled;
      config_store_["vsp_quic_enabled"] = enabled;
      if (!save_persisted_state_locked()) {
        host_enabled_ = previous;
        config_store_["vsp_quic_enabled"] = previous;
        throw std::runtime_error("Could not persist host settings");
      }
      apply_runtime_configuration_locked(false);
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

    HostSettingSupport setting_support() const {
      return {host_platform, HostVideoEncoder::working_vendors(), HostSessionDisplay::output_names(),
              HostOpusAudioEncoder::probe_frame_duration_us() != 0, !is_self_test() && host_uplink_mic_supported(),
#if defined(VIBE_HAS_FFMPEG)
              true, encoder_codecs_.load(), capable_host_gpus()};
#else
              false, 0};
#endif
    }

    nlohmann::json get_config() override {
      auto support = setting_support();
      std::lock_guard<std::mutex> lock(mtx_);
      support.encoder_codecs = encoder_codecs_.load();
      return host_settings_view(config_store_, support);
    }

    nlohmann::json save_config(const nlohmann::json &patch) override {
      auto support = setting_support();
      std::lock_guard<std::mutex> lock(mtx_);
      support.encoder_codecs = encoder_codecs_.load();
      auto next = merge_host_settings(config_store_, patch, support);
      const bool rebind = next.at("vsp_quic_port") != config_store_.at("vsp_quic_port");
      const bool was_enabled = host_enabled_;
      config_store_.swap(next);
      if (patch.contains("vsp_quic_enabled")) host_enabled_ = patch.at("vsp_quic_enabled").get<bool>();
      if (!save_persisted_state_locked()) {
        config_store_.swap(next);
        host_enabled_ = was_enabled;
        throw std::runtime_error("Could not persist host settings");
      }
      const bool had_video = video_codecs_.load() != 0;
      const bool applied = apply_runtime_configuration_locked(rebind);
      const bool lost_video = had_video && !video_codecs_.load() && changes_video_settings(patch);
      if (lost_video || (!applied && (rebind || changes_host_mesh(patch)))) {
        config_store_.swap(next);
        host_enabled_ = was_enabled;
        save_persisted_state_locked();
        apply_runtime_configuration_locked(rebind);
        throw std::runtime_error("Host could not apply settings");
      }
      const auto dir = host_setting_text(patch, patch.contains("vsp_file_transfer_dir") ?
                                          "vsp_file_transfer_dir" : "download_dir");
      if (!dir.empty()) os_bridge_.set_download_directory(dir);
      support.encoder_codecs = encoder_codecs_.load();
      return host_settings_view(config_store_, support);
    }

    vibe::local_ipc::ArmedPairingTicket arm_pairing(
      bool high_entropy_qr,
      const std::string &host_hint,
      const std::string &device_name
    ) override {
      std::lock_guard<std::mutex> lock(mtx_);
      flush_state_locked();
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
      flush_state_locked();
      return clients_;
    }

    bool update_client_permissions(const std::string &ed25519_hex, uint32_t permissions_mask) override {
      if (!is_hex64(ed25519_hex)) return false;
      std::lock_guard<std::mutex> lock(mtx_);
      const std::string norm = to_lower_ascii(ed25519_hex);
      const uint32_t clean_mask = permissions_mask & VSP_PERM_ALL_DEFAULT;
      // Updating a checkbox is not an enrollment path. A stale UI must
      // never create a new grant for an already removed device.
      auto found = std::find_if(clients_.begin(), clients_.end(), [&](const auto &c) {
        return c.ed25519_pubkey_hex == norm;
      });
      if (found == clients_.end()) return false;
      const auto previous = found->permissions_mask;
      found->permissions_mask = clean_mask;
      if (!save_persisted_state_locked()) {
        found->permissions_mask = previous;
        return false;
      }
      if (auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime(); rt != nullptr) {
        // The legacy authorization FFI interprets 0 as the default grant.
        if (clean_mask == 0U) {
          (void) vibe_server_revoke_ed25519(rt->raw_server_handle(), norm.c_str());
        } else {
          (void) rt->authorize_ed25519_key(norm, clean_mask);
        }
      }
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
      if (clients_.size() == before) return false;
      // Never re-enable a revoked device when the file is temporarily busy.
      if (!save_persisted_state_locked()) throw std::runtime_error("Could not persist device removal");
      return true;
    }

    bool prepare_update() override {
      std::lock_guard<std::mutex> lock(mtx_);
      const auto rt = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
      const bool notified = rt && vibe_server_notify_host_updating(rt->raw_server_handle()) == 1;
      return flush_state_locked() && notified;
    }

    void pump_enrollment(uint64_t handle) {
      std::unique_lock lock(mtx_, std::try_to_lock);
      if (!lock || !session_network_owner_) return;
      const auto runtime = vibe::coordinator::VspHostCoordinator::instance().current_runtime();
      if (!runtime || runtime->raw_server_handle() != handle) return;
      (void)vibe_server_pump_enrollment(handle, this, [](
          void *ctx, const char *key, uint32_t mask, uint64_t attempt) noexcept -> uint32_t {
        auto &host = *static_cast<LiveHostDaemonBackend *>(ctx);
        try {
          return host.records_.enroll(host.clients_, key, mask, attempt,
            [&](const AuthorizedDevices &next) { return host.write_snapshot_locked(next); });
        } catch (...) {
          return 0;
        }
      });
    }
    bool kick_active_session(const std::string & /*reason*/) override {
      std::lock_guard<std::mutex> lock(mtx_);
      os_bridge_.set_input_paused(false);
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      // Disconnecting a controller does not authorize a persistent lock release.
      if (auto rt = coord.current_runtime(); rt != nullptr && rt->raw_server_handle() != 0U) {
        (void) vibe_server_kick_active_client(rt->raw_server_handle());
      }
      for (auto &c : clients_) c.currently_connected = false;
      return true;
    }

    bool set_pause_remote_input(bool paused) override { os_bridge_.set_input_paused(paused); return true; }

    bool set_privacy_curtain(bool enabled) override {
      if (!supports_privacy_curtain) return false;
      std::lock_guard<std::mutex> lock(mtx_);
      if (!enabled && vibe::coordinator::VspHostCoordinator::instance().is_privacy_screen_locked()) return false;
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
      if (!save_persisted_state_locked()) throw std::runtime_error("Could not persist application");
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
        if (!save_persisted_state_locked()) throw std::runtime_error("Could not persist application removal");
      }
      return apps_.size() != before;
    }

    nlohmann::json get_telemetry() override {
      const auto snap = vibe::coordinator::VspHostCoordinator::instance().status();
      const bool active = snap.client_connected;
      std::lock_guard<std::mutex> state_lock(mtx_);
      auto data = media.telemetry(active);
      data["target_max_bitrate_kbps"] = target_bitrate_kbps();
      data["active_fec_pct"] = active ? vibe::coordinator::VspHostCoordinator::instance().active_fec_pct() : 0;
      data["uplink_mic_frames_decoded"] = snap.uplink_mic_frames_decoded;
      data["vdd_phase"] = snap.vdd_phase;
      return data;
    }

    nlohmann::json recover_virtual_display(const std::string &mode) override {
      bool recovered = false;
#if defined(_WIN32)
      if (!is_self_test() && is_session_network_owner()) {
        using namespace platf::display_recovery;
        vibe::coordinator::VspHostCoordinator::instance().restore_default_display_from_host();
        recovered = win_session::is_current_session_wts_active() && restore_physical_displays();
        write_cross_session_display_state(recovered ? CrossSessionDisplayMode::Clean :
                                                     CrossSessionDisplayMode::RestorePhysicalNeeded);
      }
#endif
      return {{"recovered", recovered}, {"mode", mode}, {"timestamp_sec", unix_now_sec()}};
    }

    std::optional<nlohmann::json> dispatch_custom_rpc(const std::string &method, const nlohmann::json &params) override {
      if (method == "host.network_debug") return network_debug_rpc(params);
      if (method == "host.get_diagnostics") {
        const auto [cap_backend, enc_name] = media.backends();
        const auto sample_gpu = [&](bool full) {
          std::string key;
          {
            std::lock_guard lock(settings_mutex_);
            key = render_gpu_;
          }
          return media.diagnostics(host_gpus(), key, full);
        };
        const bool include_gpu = params.is_object() && params.value("include_gpu_debug", false);
        if (include_gpu && params.value("debug_only", false))
          return nlohmann::json{{"gpu_debug",sample_gpu(params.value("include_system", false))}};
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
          {"video_codecs_mask", video_codecs_.load()}, {"hardware_video_codecs_mask", hardware_codecs_.load()},
          {"uplink_mic_supported", !is_self_test() && host_uplink_mic_supported()},
          {"easytier_running", et_snap.running}, {"easytier_min_route_cost", et_snap.min_peer_route_cost},
          {"easytier_network_info_json", et_snap.raw_network_info_json}, {"easytier_last_error", et_snap.last_error},
          {"download_dir", os_bridge_.download_directory()}, {"received_files", std::move(files_arr)},
          {"audio_supported_os", audio_env.supported_os}, {"audio_physical_render_count", audio_env.physical_render_count},
          {"audio_virtual_sink_installed", audio_env.virtual_sink_installed}, {"audio_virtual_sink_name", audio_env.virtual_sink_name},
        };
        if (include_gpu) diag["gpu_debug"] = sample_gpu(true);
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
#if defined(VIBE_HAS_X11)
        preview_cap.set_output_name(output_name());
#endif
        CapturedDesktopFrame frm {};
#if defined(__APPLE__) || defined(VIBE_HAS_X11)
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
        flush_state_locked();
        const auto result = rt && host_enabled_ && session_network_owner_
            ? vibe_server_submit_controller_pin(rt->raw_server_handle(),pin.c_str()) : -1;
        if (result > 0) records_.pin = {uint64_t(result), client_label(params.value("device_name", std::string{}))};
        return controller_pin_result(result);
      }
      return std::nullopt;
    }

  private:
    void init_default_config_and_apps() {
      std::string default_host_name = "VVRemote-PC";
#if defined(_WIN32)
      wchar_t cname[MAX_COMPUTERNAME_LENGTH + 1] {};
      DWORD clen = MAX_COMPUTERNAME_LENGTH + 1;
      if (GetComputerNameW(cname, &clen) && clen > 0) {
        char utf8[sizeof(cname) * 2] {};
        const int n = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, cname, static_cast<int>(clen),
                                          utf8, static_cast<int>(sizeof(utf8)), nullptr, nullptr);
        if (n > 0) default_host_name.assign(utf8, static_cast<size_t>(n));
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
        const auto data = host_storage::read_file(state_file_);
        if (!data) {
          if (!persisted_host_ed25519_hex_.empty() || !clients_.empty()) return false;
          state_dirty_ = true;
          return true;
        }
        auto next = HostStateSnapshot::decode(*data, config_store_, host_default_apps());
        if ((!next.fingerprint.empty() || !next.clients.empty()) && !host_storage::present(pkcs8_file_))
          return false;
        if (!next.clients.empty() && next.fingerprint.empty()) return false;
        if (next.config.contains("vsp_file_transfer_dir") && next.config["vsp_file_transfer_dir"].is_string()) {
          const auto dir = next.config["vsp_file_transfer_dir"].get<std::string>();
          if (!dir.empty() && to_lower_ascii(dir).find("systemprofile") == std::string::npos)
            os_bridge_.set_download_directory(dir);
        }
        host_enabled_ = next.enabled;
        persisted_host_ed25519_hex_ = std::move(next.fingerprint);
        config_store_.swap(next.config);
        clients_.swap(next.clients);
        apps_.swap(next.apps);
        state_dirty_ = false;
        return true;
      } catch (...) {
        return false;
      }
    }

    bool write_snapshot_locked(const AuthorizedDevices &clients) noexcept {
      // A first enable can save settings before the host identity is created.
      // A saved grant, however, must always belong to a known host identity.
      if (!session_network_owner_ || (!clients.empty() && persisted_host_ed25519_hex_.empty())) return false;
      try {
        const auto json = HostStateSnapshot::encode(host_enabled_, persisted_host_ed25519_hex_,
                                                    config_store_, clients, apps_);
        // A reader or a file scanner may briefly hold the target against rename.
        for (unsigned i = 0; i < 3; ++i) {
          if (win_session::save_state(state_file_, json)) return true;
          if (i < 2) std::this_thread::sleep_for(std::chrono::milliseconds(15U << i));
        }
      } catch (...) {}
      return false;
    }

    bool save_persisted_state_locked() noexcept {
      state_dirty_ = !write_snapshot_locked(clients_);
      return !state_dirty_;
    }

    bool flush_state_locked() noexcept {
      if (!session_network_owner_) return false;
      try {
        if (sync_clients_from_runtime_locked()) state_dirty_ = true;
      } catch (...) {
        return false;
      }
      return !state_dirty_ || save_persisted_state_locked();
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

    bool publish_media(uint64_t srv, bool refresh, bool microphone = false) {
      const auto [width, height, rate] = HostSessionDisplay::physical_mode(output_name());
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      // A virtual monitor retained during reconnect can still be primary.
      // Preserve the pre-session physical baseline for "follow host".
      if (!coord.is_client_connected() && !coord.should_retain_session_display())
        (void) vibe_server_set_desktop_mode(srv, width, height, rate);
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
        if (render_gpu_ == "auto") return true;
        auto settings = *encoder_settings();
        if (!refresh_encoder_binding(settings, capable_host_gpus(), config_store_)) return true;
        std::lock_guard lock(settings_mutex_);
        encoder_settings_ = std::make_shared<HostEncoderSettings>(settings);
      }
      if (!refresh) {
        microphone = !is_self_test() && config_store_.value("vsp_duplex_mic_aec", true)
          && host_uplink_mic_supported();
        vibe::coordinator::VspHostCoordinator::instance().configure_feature_flags(
          config_store_.value("vsp_zero_tax_dynamic_fec", true), microphone, false);
      }
      bool damage = false;
#if defined(VIBE_HAS_X11)
      damage = capture && X11Capture::supports_damage();
#endif
      const auto offer = experiments_.offer(config_store_, *encoder_settings(), direct_input_.load(), capture,
                                            HostVideoEncoder::probe_support, damage);
      const auto frame_us = stream_audio_enabled() ? HostOpusAudioEncoder::probe_frame_duration_us() : 0U;
      if (!is_self_test() && vibe_server_set_mic_probe(srv, []() -> uint8_t {
            return host_uplink_mic_supported() ? 1U : 0U;
          }) != 0) return false;
      {
        std::lock_guard lock(settings_mutex_);
        avc444_ = offer.avc444;
        render_adapters_ = experiments_.render_adapters();
      }
      if (vibe_server_set_desktop_media_capabilities(srv, offer.wire_options(), offer.wire_software(),
                                                     frame_us, microphone) != 0) return false;
      (void) vibe_server_enable_desktop_patches(srv, (offer.options & video::experiment::multi_rect) != 0);
      capture_available_ = capture;
      encoder_codecs_ = offer.available_codecs;
      video_codecs_ = offer.video_codecs();
      hardware_codecs_ = offer.hardware_codecs();
      hdr10_capable_.store(experiments_.hdr10_capable(), std::memory_order_release);
      return true;
    }

    bool apply_runtime_configuration_locked(bool rebind_quic) {
      ::vv::ui::set_language(config_store_.value("locale", std::string("system")));
      auto &coord = vibe::coordinator::VspHostCoordinator::instance();
      const uint32_t max_kbps = std::clamp(config_store_.value("max_bitrate", 80000), 1500, 250000);
      host_max_kbps_.store(max_kbps);
      auto encoder = host_encoder_settings(config_store_, HostVideoEncoder::available_vendors());
#if defined(_WIN32)
      const auto key = host_setting_text(config_store_, "render_gpu");
      if (!key.empty() && key != "auto") bind_encoder_gpu(encoder, capable_host_gpus(true), key);
#endif
      const auto current = encoder_settings();
      if (!current || *current != encoder) {
        const auto label = encoder.adapter_luid ? encoder.adapter_vendor :
          HostVideoEncoder::probe_working_encoder_label(false, encoder);
        media.probed(label);
        probed_encoder_ = label;
      }
      {
        std::lock_guard lock(settings_mutex_);
        render_gpu_ = host_setting_text(config_store_, "render_gpu");
        if (render_gpu_.empty()) render_gpu_ = "auto";
        if (!current || *current != encoder) encoder_settings_ = std::make_shared<HostEncoderSettings>(encoder);
#if defined(VIBE_HAS_X11)
        output_name_ = host_setting_text(config_store_, "output_name");
#endif
      }
      os_bridge_.configure_input(config_store_.value("controller", true), config_store_.value("native_pen_touch", true),
                                 std::string_view(host_platform) == "linux" ||
                                 config_store_.value("high_resolution_scrolling", true));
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
        HostOpusAudioEncoder::probe_frame_duration_us() : 0U;
      stream_audio_.store(frame_us != 0, std::memory_order_release);

      if (!session_network_owner_) {
        if (lan_beacon_handle_ != 0U) { vibe_lan_beacon_stop(lan_beacon_handle_); lan_beacon_handle_ = 0U; }
        coord.stop();
        vibe::easytier::EasyTierHostRuntime::instance().stop();
        return true;
      }
      const std::string host_name = config_store_.value("sunshine_name", std::string("VVRemote-PC"));
      const uint16_t quic_port = static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999));
      if (!host_enabled_) {
        if (lan_beacon_handle_ != 0U) { vibe_lan_beacon_stop(lan_beacon_handle_); lan_beacon_handle_ = 0U; }
        coord.stop();
        return sync_host_mesh(config_store_, host_name, quic_port);
      }

      coord.set_fec_limit(config_store_.value("fec_percentage", vibe::policy::kMaxDynamicFecPct));
      const bool microphone = !is_self_test() && config_store_.value("vsp_duplex_mic_aec", true)
        && host_uplink_mic_supported();
      coord.configure_feature_flags(
        config_store_.value("vsp_zero_tax_dynamic_fec", true),
        microphone, false
      );
      coord.configure_privacy_and_vdd_policy(
        supports_privacy_curtain && config_store_.value("vsp_privacy_curtain_enabled", false),
        config_store_.value("vsp_vdd_disconnect_grace_sec", 300U),
        false
      );
      coord.configure_gateway_port_mapper(!is_self_test() && config_store_.value("easytier_enable_upnp", false), 3600U);
      coord.configure_manual_wan_endpoint(is_self_test() ? std::string{} : host_setting_text(config_store_, "vsp_external_wan_host"),
        vibe::policy::clamp_vsp_external_wan_port(config_store_.value("vsp_external_wan_port", 0)));

      const bool start = !coord.is_active() || (rebind_quic && coord.bound_port() != quic_port);
      if (start) {
        vibe::quic::VspServerConfig scfg {};
        scfg.bind_address = "0.0.0.0:" + std::to_string(quic_port);
        scfg.host_name = host_name;
        scfg.identity_pkcs8_path = pkcs8_file_;
        scfg.managed_enrollment = true;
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
        if (!coord.start_or_reload(true, scfg, std::move(sinks), true)) return false;
      }
      if (auto rt = coord.current_runtime()) {
        const auto handle = rt->raw_server_handle();
        const auto failed = [&] {
          if (start) coord.stop();
          return false;
        };
        if (start) {
          const auto live = to_lower_ascii(rt->host_ed25519_pubkey_hex());
          if (!is_hex64(live) || (!persisted_host_ed25519_hex_.empty() && live != persisted_host_ed25519_hex_))
            return failed();
          if (persisted_host_ed25519_hex_.empty()) {
            persisted_host_ed25519_hex_ = live;
            state_dirty_ = true;
          }
          if (state_dirty_ && !save_persisted_state_locked()) return failed();
          for (const auto &c : clients_) {
            if (c.permissions_mask && !rt->authorize_ed25519_key(c.ed25519_pubkey_hex, c.permissions_mask))
              return failed();
          }
        }
#if !defined(_WIN32)
        if (!is_self_test() && vibe_server_enable_host_actions(handle) != 0) return failed();
#endif
        sync_bootstrap_apps_locked();
        // A managed server starts listening only when this publication succeeds.
        if (!publish_media(handle, true, microphone)) return failed();
      } else return false;
      dd_hdr_option_.store(parse_dd_hdr_option(config_store_.value("dd_hdr_option", std::string("auto"))),
                           std::memory_order_release);
      const bool discovery_on = config_store_.value("enable_discovery", true);
      const uint16_t actual_port = coord.bound_port() != 0 ? coord.bound_port() : quic_port;
      const std::string fp = coord.host_ed25519_pubkey_hex();
      const uint8_t hdr_flag = experiments_.hdr10_capable() ? 1U : 0U;
      if (discovery_on && is_hex64(fp)) {
        if (lan_beacon_handle_ == 0U) {
          lan_beacon_handle_ = vibe_lan_beacon_start(host_name.c_str(), fp.c_str(), actual_port,
            host_platform, probed_encoder_.c_str(), native_res_label_.c_str(), target_fps, hdr_flag);
        } else {
          (void) vibe_lan_beacon_update(lan_beacon_handle_, host_name.c_str(), actual_port,
            probed_encoder_.c_str(), native_res_label_.c_str(), target_fps, hdr_flag);
        }
      } else if (lan_beacon_handle_ != 0U) {
        vibe_lan_beacon_stop(lan_beacon_handle_);
        lan_beacon_handle_ = 0U;
      }

      return sync_host_mesh(config_store_, host_name, actual_port);
    }

    std::mutex mtx_;
    std::filesystem::path config_dir_, state_file_, pkcs8_file_;
    std::string probed_encoder_;
    mutable std::mutex settings_mutex_;
    std::shared_ptr<const HostEncoderSettings> encoder_settings_;
    Avc444Support avc444_ {};
    std::array<uint64_t, 3> render_adapters_ {};
    std::string render_gpu_ = "auto", output_name_, native_res_label_, persisted_host_ed25519_hex_;
    std::atomic<uint32_t> host_max_kbps_ {80000U};
    HostOsBridge os_bridge_;
    bool force_active_session_ = false, session_network_owner_ = true, host_enabled_ = true, state_dirty_ = false;
    std::atomic<bool> session_owner_atomic_ {true};
    uint64_t lan_beacon_handle_ = 0U;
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
    std::atomic<bool> prefer_hevc_ {false}, stream_audio_ {true}, direct_input_ {true};
    std::atomic<bool> stream_hdr10_ {false}, hdr10_capable_ {false};
    std::atomic<DdHdrOption> dd_hdr_option_ {DdHdrOption::Auto};
    std::atomic<CapturePreference> capture_ {CapturePreference::Auto};
  };

}  // namespace vibe::host_daemon
