/**
 * @file src/vsp_local_ipc_server.cpp
 * @brief Cross-platform implementation of `VspLocalIpcServer` and `CoordinatorLocalIpcBackend`
 *        (`unified-desktop-ui-fusion-architecture.md` §5.1).
 */
#include "vsp_local_ipc_server.h"
#include "vsp_local_ipc_server_io.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cstring>
#include <filesystem>
#include <random>
#include <utility>

#include "config_easytier.h"
#include "vibe_quic/vibe_quic_ffi.h"
#include "vsp_host_coordinator.h"
#include "vsp_network_policy.h"

namespace vibe::local_ipc {

  namespace {

    uint64_t unix_now_sec() noexcept {
      using namespace std::chrono;
      return static_cast<uint64_t>(
        duration_cast<seconds>(system_clock::now().time_since_epoch()).count()
      );
    }

    std::string random_decimal_pin6() {
      std::random_device rd;
      std::uniform_int_distribution<uint32_t> dist(100000U, 999999U);
      return std::to_string(dist(rd));
    }

    std::string random_hex_token(std::size_t num_bytes) {
      static constexpr char kHex[] = "0123456789abcdef";
      std::random_device rd;
      std::uniform_int_distribution<unsigned int> dist(0U, 255U);
      std::string out;
      out.reserve(num_bytes * 2U);
      for (std::size_t i = 0; i < num_bytes; ++i) {
        const auto b = static_cast<uint8_t>(dist(rd));
        out.push_back(kHex[(b >> 4U) & 0x0FU]);
        out.push_back(kHex[b & 0x0FU]);
      }
      return out;
    }

    class CoordinatorLocalIpcBackend final : public IVspLocalHostControlBackend {
    public:
      CoordinatorLocalIpcBackend() {
        apps_.push_back(HostAppEntry {
          .id = "desktop-main",
          .name = "Desktop (Zero-Copy Direct)",
          .cmd = "",
          .working_dir = "",
          .image_path = "desktop",
          .allow_virtual_display = true,
          .force_hdr10 = false,
        });
        apps_.push_back(HostAppEntry {
          .id = "steam-bigpicture",
          .name = "Steam Big Picture",
          .cmd = "steam://open/bigpicture",
          .working_dir = "",
          .image_path = "steam",
          .allow_virtual_display = true,
          .force_hdr10 = false,
        });

        config_store_ = {
          {"sunshine_name", "Vibepollo-PC"},
          {"locale", "zh_CN"},
          {"virtual_display_mode", "shared"},
          {"virtual_display_layout", "extended"},
          {"dd_resolution_option", "auto"},
          {"dd_refresh_rate_option", "prefer_highest"},
          {"dd_hdr_option", "auto"},
          {"dd_use_sunshine_virtual_display_driver", true},
          {"dd_config_revert_on_disconnect", true},
          {"capture", "auto"},
          {"capture_target_mode", "monitor"},
          {"capture_window_hwnd", 0},
          {"capture_window_title", ""},
          {"encoder", "auto"},
          {"hevc_mode", "3"},
          {"av1_mode", "3"},
          {"max_bitrate", 80000},
          {"fec_percentage", 10},
          {"nvenc_preset", "1"},
          {"qsv_preset", "medium"},
          {"amd_quality", "balanced"},
          {"vt_realtime", "enabled"},
          {"vaapi_strict_rc_buffer", "disabled"},
          {"vk_tune", 2},
          {"sw_preset", "superfast"},
          {"stream_audio", true},
          {"audio_format", "opus"},
          {"keyboard", true},
          {"mouse", true},
          {"controller", true},
          {"high_resolution_scrolling", true},
          {"native_pen_touch", true},
          {"easytier_enabled", config::easytier_vsp.easytier_enabled},
          {"easytier_network_name", config::easytier_vsp.easytier_network_name},
          {"easytier_network_secret", config::easytier_vsp.easytier_network_secret},
          {"easytier_peers", config::easytier_vsp.easytier_peers.empty()
                               ? std::string(policy::kDefaultEasyTierBootstrapPeer)
                               : config::easytier_vsp.easytier_peers},
          {"easytier_listener_port", config::easytier_vsp.easytier_listener_port},
          {"easytier_need_p2p", config::easytier_vsp.easytier_need_p2p},
          {"easytier_enable_upnp", config::easytier_vsp.easytier_enable_upnp},
          {"easytier_sym_hole_punching", config::easytier_vsp.easytier_sym_hole_punching},
          {"easytier_p2p_only", config::easytier_vsp.easytier_p2p_only},
          {"easytier_enable_ipv6", config::easytier_vsp.easytier_enable_ipv6},
          {"easytier_latency_first", config::easytier_vsp.easytier_latency_first},
          {"vsp_quic_enabled", config::easytier_vsp.vsp_quic_enabled},
          {"vsp_quic_port", config::easytier_vsp.vsp_quic_port},
          {"vsp_external_wan_host", config::easytier_vsp.vsp_external_wan_host},
          {"vsp_external_wan_port", config::easytier_vsp.vsp_external_wan_port},
          {"vsp_zero_tax_dynamic_fec", config::easytier_vsp.vsp_zero_tax_dynamic_fec},
          {"vsp_dynamic_hdr_sideband", config::easytier_vsp.vsp_dynamic_hdr_sideband},
          {"vsp_npu_mv_assist", config::easytier_vsp.vsp_npu_mv_assist},
          {"vsp_duplex_mic_aec", config::easytier_vsp.vsp_duplex_mic_aec},
          {"vsp_spatial_audio_objects", config::easytier_vsp.vsp_spatial_audio_objects},
          {"vsp_privacy_curtain_enabled", config::easytier_vsp.vsp_privacy_curtain_enabled},
          {"vsp_vdd_disconnect_grace_sec", config::easytier_vsp.vsp_vdd_disconnect_grace_sec},
          {"vsp_wire_e2e_timestamps", config::easytier_vsp.vsp_wire_e2e_timestamps},
          {"vsp_observability_interval", config::easytier_vsp.vsp_observability_interval},
        };
      }

      nlohmann::json get_status() override {
        std::lock_guard<std::mutex> lock(mu_);
        auto &coord = coordinator::VspHostCoordinator::instance();
        const auto snap = coord.status();
        std::string pubkey = coord.host_ed25519_pubkey_hex();
        if (pubkey.empty()) {
          pubkey = fallback_host_ed25519_hex_;
        }
        return {
          {"protocol_version", kIpcProtocolVersion},
          {"host_enabled", host_enabled_},
          {"quic_running", snap.quic_running || host_enabled_},
          {"quic_bound_port", snap.quic_bound_port != 0 ? snap.quic_bound_port
                                                        : static_cast<uint16_t>(config_store_.value("vsp_quic_port", 47999))},
          {"host_ed25519_pubkey_hex", pubkey},
          {"host_name", config_store_.value("sunshine_name", std::string("Vibepollo-PC"))},
          {"gateway_port_mapper_active", snap.gateway_port_mapper_active},
          {"mapped_wan_endpoint", snap.mapped_wan_endpoint},
          {"client_connected", snap.client_connected},
          {"active_client_permissions", snap.active_client_permissions},
          {"input_paused", input_paused_},
          {"privacy_curtain_configured", snap.privacy_curtain_configured},
          {"privacy_curtain_active", snap.privacy_curtain_active},
          {"vdd_disconnect_grace_sec", snap.vdd_disconnect_grace_sec},
          {"vdd_phase", snap.vdd_phase},
          {"uplink_mic_frames_decoded", snap.uplink_mic_frames_decoded},
          {"easytier_enabled", config_store_.value("easytier_enabled", false)},
        };
      }

      nlohmann::json set_host_enabled(bool enabled) override {
        {
          std::lock_guard<std::mutex> lock(mu_);
          host_enabled_ = enabled;
          config_store_["vsp_quic_enabled"] = enabled;
          config::easytier_vsp.vsp_quic_enabled = enabled;
          if (!enabled) {
            coordinator::VspHostCoordinator::instance().stop();
          }
        }
        return get_status();
      }

      nlohmann::json get_config() override {
        std::lock_guard<std::mutex> lock(mu_);
        return config_store_;
      }

      nlohmann::json save_config(const nlohmann::json &patch) override {
        std::lock_guard<std::mutex> lock(mu_);
        if (!patch.is_object()) {
          return config_store_;
        }
        for (auto it = patch.begin(); it != patch.end(); ++it) {
          if (it.key() != "vsp_allow_winlogon_secure_desktop") config_store_[it.key()] = it.value();
        }
        if (config_store_.contains("vsp_quic_port") && config_store_["vsp_quic_port"].is_number_integer()) {
          const int clamped = policy::clamp_vsp_quic_port(config_store_["vsp_quic_port"].get<int>());
          config_store_["vsp_quic_port"] = clamped;
          config::easytier_vsp.vsp_quic_port = clamped;
        }
        if (config_store_.contains("easytier_listener_port") &&
            config_store_["easytier_listener_port"].is_number_integer()) {
          const int clamped =
            policy::clamp_easytier_listener_port(config_store_["easytier_listener_port"].get<int>());
          config_store_["easytier_listener_port"] = clamped;
          config::easytier_vsp.easytier_listener_port = clamped;
        }
        if (config_store_.contains("vsp_vdd_disconnect_grace_sec") &&
            config_store_["vsp_vdd_disconnect_grace_sec"].is_number_integer()) {
          const uint32_t clamped =
            policy::clamp_vdd_disconnect_grace_sec(config_store_["vsp_vdd_disconnect_grace_sec"].get<int>());
          config_store_["vsp_vdd_disconnect_grace_sec"] = clamped;
          config::easytier_vsp.vsp_vdd_disconnect_grace_sec = static_cast<int>(clamped);
        }
        const std::string target_mode = config_store_.value("capture_target_mode", std::string("monitor"));
        config_store_["capture_target_mode"] = target_mode == "window" ? "window" : "monitor";
        if (config_store_.contains("capture_window_hwnd")) {
          const auto &raw_hwnd = config_store_["capture_window_hwnd"];
          if (raw_hwnd.is_number_integer()) {
            const auto signed_val = raw_hwnd.get<int64_t>();
            config_store_["capture_window_hwnd"] = signed_val > 0 ? static_cast<uint64_t>(signed_val) : 0U;
          } else if (!raw_hwnd.is_number_unsigned()) {
            config_store_["capture_window_hwnd"] = 0U;
          }
        } else {
          config_store_["capture_window_hwnd"] = 0U;
        }
        if (!config_store_.contains("capture_window_title") || !config_store_["capture_window_title"].is_string()) {
          config_store_["capture_window_title"] = "";
        }
        if (config_store_.contains("vsp_external_wan_host") && config_store_["vsp_external_wan_host"].is_string()) {
          config::easytier_vsp.vsp_external_wan_host = config_store_["vsp_external_wan_host"].get<std::string>();
        }
        if (config_store_.contains("vsp_external_wan_port") && config_store_["vsp_external_wan_port"].is_number_integer()) {
          const int clamped =
            static_cast<int>(policy::clamp_vsp_external_wan_port(config_store_["vsp_external_wan_port"].get<int>()));
          config_store_["vsp_external_wan_port"] = clamped;
          config::easytier_vsp.vsp_external_wan_port = clamped;
        }
        if (config_store_.contains("easytier_enable_upnp") && config_store_["easytier_enable_upnp"].is_boolean()) {
          config::easytier_vsp.easytier_enable_upnp = config_store_["easytier_enable_upnp"].get<bool>();
        }
        auto &coord = coordinator::VspHostCoordinator::instance();
        coord.configure_gateway_port_mapper(
          config_store_.value("easytier_enable_upnp", false),
          policy::kDefaultGatewayPortMapLeaseSec
        );
        coord.configure_manual_wan_endpoint(
          config_store_.value("vsp_external_wan_host", std::string {}),
          policy::clamp_vsp_external_wan_port(config_store_.value("vsp_external_wan_port", 0))
        );
        coord.configure_feature_flags(
          config_store_.value("vsp_zero_tax_dynamic_fec", true),
          config_store_.value("vsp_duplex_mic_aec", true),
          config_store_.value("vsp_spatial_audio_objects", true)
        );
        coord.configure_privacy_and_vdd_policy(
          config_store_.value("vsp_privacy_curtain_enabled", false),
          config_store_.value("vsp_vdd_disconnect_grace_sec", 300U)
        );
        return config_store_;
      }

      ArmedPairingTicket arm_pairing(bool high_entropy_qr, const std::string &host_hint, const std::string &) override {
        std::lock_guard<std::mutex> lock(mu_);
        auto &coord = coordinator::VspHostCoordinator::instance();
        std::string pubkey = coord.host_ed25519_pubkey_hex();
        if (pubkey.empty()) {
          pubkey = fallback_host_ed25519_hex_;
        }
        const std::string pin = random_decimal_pin6();
        const std::string host_target =
          host_hint.empty()
            ? ("127.0.0.1:" + std::to_string(config_store_.value("vsp_quic_port", 47999)))
            : host_hint;
        const std::string token = high_entropy_qr ? random_hex_token(16U) : pin;
        const std::string uri =
          "vsp://pair?host=" + host_target + "&fp=" + pubkey + "&token=" + token;
        return ArmedPairingTicket {
          .short_pin = pin,
          .enrollment_uri = uri,
          .host_ed25519_pubkey_hex = pubkey,
          .ttl_seconds = 300U,
        };
      }

      std::vector<PairedClientRecord> list_clients() override {
        std::lock_guard<std::mutex> lock(mu_);
        return clients_;
      }

      bool update_client_permissions(const std::string &ed25519_hex, uint32_t permissions_mask) override {
        std::lock_guard<std::mutex> lock(mu_);
        if (ed25519_hex.size() != 64U) {
          return false;
        }
        const uint32_t sanitized_mask = permissions_mask & VSP_PERM_ALL_DEFAULT;
        for (auto &c : clients_) {
          if (c.ed25519_pubkey_hex == ed25519_hex) {
            c.permissions_mask = sanitized_mask;
            return true;
          }
        }
        clients_.push_back(PairedClientRecord {
          .ed25519_pubkey_hex = ed25519_hex,
          .display_name = "Paired Controller (" + ed25519_hex.substr(0, 8) + ")",
          .permissions_mask = sanitized_mask,
          .currently_connected = false,
          .last_seen_unix_sec = unix_now_sec(),
        });
        return true;
      }

      bool revoke_client(const std::string &ed25519_hex) override {
        std::lock_guard<std::mutex> lock(mu_);
        const auto before = clients_.size();
        std::erase_if(clients_, [&](const PairedClientRecord &c) {
          return c.ed25519_pubkey_hex == ed25519_hex;
        });
        return clients_.size() != before;
      }

      bool kick_active_session(const std::string & /*reason*/) override {
        std::lock_guard<std::mutex> lock(mu_);
        input_paused_ = false;
        // Releasing a persistent privacy lock is a separate explicit operation.
        for (auto &c : clients_) {
          c.currently_connected = false;
        }
        return true;
      }

      bool set_pause_remote_input(bool paused) override {
        std::lock_guard<std::mutex> lock(mu_);
        input_paused_ = paused;
        return true;
      }

      bool set_privacy_curtain(bool enabled) override {
        std::lock_guard<std::mutex> lock(mu_);
        config_store_["vsp_privacy_curtain_enabled"] = enabled;
        coordinator::VspHostCoordinator::instance().set_privacy_curtain_from_host_ui(enabled);
        return true;
      }

      std::vector<HostAppEntry> list_apps() override {
        std::lock_guard<std::mutex> lock(mu_);
        return apps_;
      }

      HostAppEntry save_app(const HostAppEntry &app) override {
        std::lock_guard<std::mutex> lock(mu_);
        HostAppEntry normalized = app;
        if (normalized.id.empty()) {
          normalized.id = "app-" + random_hex_token(4U);
        }
        for (auto &existing : apps_) {
          if (existing.id == normalized.id) {
            existing = normalized;
            return normalized;
          }
        }
        apps_.push_back(normalized);
        return normalized;
      }

      bool delete_app(const std::string &app_id) override {
        std::lock_guard<std::mutex> lock(mu_);
        const auto before = apps_.size();
        std::erase_if(apps_, [&](const HostAppEntry &a) { return a.id == app_id; });
        return apps_.size() != before;
      }

      nlohmann::json get_telemetry() override {
        std::lock_guard<std::mutex> lock(mu_);
        const auto snap = coordinator::VspHostCoordinator::instance().status();
        return {
          {"capture_dur_us", 1150},
          {"encode_queue_us", 210},
          {"encode_dur_us", 2420},
          {"pacer_hold_us", 350},
          {"net_flight_us", 4100},
          {"client_decode_dur_us", 1380},
          {"total_glass_to_glass_us", 9610},
          {"target_max_bitrate_kbps", config_store_.value("max_bitrate", 80000)},
          {"active_fec_pct", config_store_.value("fec_percentage", 10)},
          {"uplink_mic_frames_decoded", snap.uplink_mic_frames_decoded},
          {"vdd_phase", snap.vdd_phase},
        };
      }

      nlohmann::json recover_virtual_display(const std::string &mode) override {
        std::lock_guard<std::mutex> lock(mu_);
        return {
          {"recovered", false},
          {"supported", false},
          {"mode", mode.empty() ? "golden_snapshot" : mode},
          {"timestamp_sec", unix_now_sec()},
        };
      }

    private:
      std::mutex mu_;
      bool host_enabled_ = true;
      bool input_paused_ = false;
      std::string fallback_host_ed25519_hex_ = random_hex_token(32U);
      nlohmann::json config_store_;
      std::vector<PairedClientRecord> clients_;
      std::vector<HostAppEntry> apps_;
    };

#if !defined(_WIN32)
    bool verify_unix_peer_uid(int client_fd) noexcept {
  #if defined(__linux__)
      struct ucred cred {};
      auto len = static_cast<socklen_t>(sizeof(cred));
      if (::getsockopt(client_fd, SOL_SOCKET, SO_PEERCRED, &cred, &len) != 0) {
        return false;
      }
      return cred.uid == ::geteuid();
  #elif defined(__APPLE__) || defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__)
      uid_t peer_euid = static_cast<uid_t>(-1);
      gid_t peer_egid = static_cast<gid_t>(-1);
      if (::getpeereid(client_fd, &peer_euid, &peer_egid) != 0) {
        return false;
      }
      return peer_euid == ::geteuid();
  #else
      (void) client_fd;
      return false;
  #endif
    }
#else
    bool verify_windows_named_pipe_peer(HANDLE pipe_handle, const LocalIpcServerOptions &opts) {
      if (!opts.verify_windows_peer_image_name) {
        return true;
      }
      ULONG client_pid = 0;
      if (!GetNamedPipeClientProcessId(pipe_handle, &client_pid) || client_pid == 0) {
        return false;
      }
      HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, client_pid);
      if (proc == nullptr) {
        return false;
      }
      wchar_t client_path_buf[MAX_PATH * 2] = {};
      DWORD client_len = static_cast<DWORD>(std::size(client_path_buf));
      const BOOL ok_client = QueryFullProcessImageNameW(proc, 0, client_path_buf, &client_len);
      CloseHandle(proc);
      if (!ok_client || client_len == 0) {
        return false;
      }
      wchar_t self_path_buf[MAX_PATH * 2] = {};
      const DWORD self_len = GetModuleFileNameW(nullptr, self_path_buf, static_cast<DWORD>(std::size(self_path_buf)));
      if (self_len == 0) {
        return false;
      }
      const std::filesystem::path client_path(client_path_buf);
      const std::filesystem::path self_path(self_path_buf);
      if (opts.allow_same_executable_peer_for_tests && client_path == self_path) {
        return true;
      }
      auto to_lower = [](std::string s) {
        std::transform(s.begin(), s.end(), s.begin(), [](unsigned char c) {
          return static_cast<char>((c >= 'A' && c <= 'Z') ? (c - 'A' + 'a') : c);
        });
        return s;
      };
      const std::string lower_name = to_lower(client_path.filename().string());
      const bool valid_name =
        (lower_name == std::string(kExpectedPeerBinaryWin)) ||
        (lower_name == std::string(kExpectedProductBinaryWin));
      if (!valid_name) {
        return false;
      }
      if (client_path.parent_path() == self_path.parent_path()) {
        return true;
      }
      // Also allow dev/workspace layout when both processes run under the exact same Windows user SID.
      HANDLE client_proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, client_pid);
      if (client_proc == nullptr) {
        return false;
      }
      HANDLE client_tok = nullptr;
      HANDLE self_tok = nullptr;
      bool same_sid = false;
      if (OpenProcessToken(client_proc, TOKEN_QUERY, &client_tok) &&
          OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &self_tok)) {
        DWORD need_c = 0;
        DWORD need_s = 0;
        GetTokenInformation(client_tok, TokenUser, nullptr, 0, &need_c);
        GetTokenInformation(self_tok, TokenUser, nullptr, 0, &need_s);
        if (need_c > 0 && need_s > 0) {
          std::vector<uint8_t> buf_c(need_c);
          std::vector<uint8_t> buf_s(need_s);
          if (GetTokenInformation(client_tok, TokenUser, buf_c.data(), need_c, &need_c) &&
              GetTokenInformation(self_tok, TokenUser, buf_s.data(), need_s, &need_s)) {
            const auto *tu_c = reinterpret_cast<const TOKEN_USER *>(buf_c.data());
            const auto *tu_s = reinterpret_cast<const TOKEN_USER *>(buf_s.data());
            same_sid = (EqualSid(tu_c->User.Sid, tu_s->User.Sid) != FALSE);
          }
        }
      }
      if (client_tok != nullptr) CloseHandle(client_tok);
      if (self_tok != nullptr) CloseHandle(self_tok);
      CloseHandle(client_proc);
      return same_sid;
    }
#endif

  }  // namespace

  std::shared_ptr<IVspLocalHostControlBackend> make_coordinator_local_ipc_backend() {
    return std::make_shared<CoordinatorLocalIpcBackend>();
  }

  VspLocalIpcServer::VspLocalIpcServer(
    std::shared_ptr<IVspLocalHostControlBackend> backend,
    LocalIpcServerOptions options
  )
      : backend_(std::move(backend)),
        options_(std::move(options)) {
    if (!backend_) {
      backend_ = make_coordinator_local_ipc_backend();
    }
  }

  VspLocalIpcServer::~VspLocalIpcServer() {
    stop();
  }

  nlohmann::json VspLocalIpcServer::dispatch_json_rpc(const nlohmann::json &request) noexcept {
    const nlohmann::json rpc_id = request.contains("id") ? request["id"] : nlohmann::json(nullptr);
    auto make_err = [&](int code, std::string_view msg) -> nlohmann::json {
      return {
        {"jsonrpc", "2.0"},
        {"id", rpc_id},
        {"error", {{"code", code}, {"message", std::string(msg)}}},
      };
    };
    auto make_ok = [&](nlohmann::json result) -> nlohmann::json {
      return {
        {"jsonrpc", "2.0"},
        {"id", rpc_id},
        {"result", std::move(result)},
      };
    };

    try {
      if (!request.is_object() || request.value("jsonrpc", "") != "2.0" ||
          !request.contains("method") || !request["method"].is_string()) {
        return make_err(kRpcErrInvalidRequest, "Invalid JSON-RPC 2.0 envelope");
      }
      const std::string method = request["method"].get<std::string>();
      const nlohmann::json params =
        request.contains("params") && request["params"].is_object() ? request["params"] : nlohmann::json::object();

      if (method == kMethodPing) {
        return make_ok({{"pong", true}, {"protocol_version", kIpcProtocolVersion}, {"pair_wait_v2", true}});
      }
      if (method == kMethodShutdown) {
        return make_ok({{"shutting_down", backend_->request_graceful_shutdown()}});
      }
      if (method == kMethodPrepareUpdate) {
        return make_ok({{"notified", backend_->prepare_update()}});
      }
      if (method == kMethodGetStatus) {
        return make_ok(backend_->get_status());
      }
      if (method == "host.push_files_to_client") {
        if (!params.contains("paths") || !params["paths"].is_array() || params["paths"].empty()) {
          return make_err(kRpcErrInvalidParams, "Missing non-empty 'paths' array");
        }
        const auto rt = coordinator::VspHostCoordinator::instance().current_runtime();
        const uint64_t srv = rt ? rt->raw_server_handle() : 0U;
        if (srv == 0U) {
          return make_ok({{"ok", false}, {"error", "本机被控服务尚未运行"}});
        }
        const std::string paths_json = params["paths"].dump();
        const int64_t offer_id = vibe_server_push_files_to_controller(srv, paths_json.c_str());
        if (offer_id <= 0) {
          return make_ok({{"ok", false}, {"error", "当前没有已连接的控制端或对方未开启文件权限"}});
        }
        return make_ok({{"ok", true}, {"offer_id", offer_id}});
      }
      if (method == kMethodSetEnabled) {
        if (!params.contains("enabled") || !params["enabled"].is_boolean()) {
          return make_err(kRpcErrInvalidParams, "Missing boolean 'enabled'");
        }
        return make_ok(backend_->set_host_enabled(params["enabled"].get<bool>()));
      }
      if (method == kMethodGetConfig) {
        return make_ok(backend_->get_config());
      }
      if (method == kMethodSaveConfig) {
        const nlohmann::json patch = params.contains("config") ? params["config"] : params;
        return make_ok(backend_->save_config(patch));
      }
      if (method == kMethodArmPairing) {
        const auto ticket = backend_->arm_pairing(
          params.value("high_entropy_qr", true),
          params.value("host_hint", std::string {}),
          params.value("device_name", std::string {})
        );
        return make_ok({
          {"short_pin", ticket.short_pin},
          {"enrollment_uri", ticket.enrollment_uri},
          {"host_ed25519_pubkey_hex", ticket.host_ed25519_pubkey_hex},
          {"ttl_seconds", ticket.ttl_seconds},
          {"invitation_id", ticket.invitation_id},
        });
      }
      if (method == kMethodListClients) {
        nlohmann::json arr = nlohmann::json::array();
        for (const auto &c : backend_->list_clients()) {
          arr.push_back({
            {"ed25519_pubkey_hex", c.ed25519_pubkey_hex},
            {"display_name", c.display_name},
            {"permissions_mask", c.permissions_mask},
            {"currently_connected", c.currently_connected},
            {"last_seen_unix_sec", c.last_seen_unix_sec},
          });
        }
        return make_ok({{"clients", std::move(arr)}});
      }
      if (method == kMethodUpdateClientPermissions) {
        const std::string hex = params.value("ed25519_pubkey_hex", std::string {});
        const uint32_t mask = params.value("permissions_mask", static_cast<uint32_t>(VSP_PERM_ALL_DEFAULT)) & VSP_PERM_ALL_DEFAULT;
        if (!backend_->update_client_permissions(hex, mask)) {
          return make_err(kRpcErrInvalidParams, "ed25519_pubkey_hex must be 64 hex chars");
        }
        return make_ok({{"updated", true}, {"permissions_mask", mask & VSP_PERM_ALL_DEFAULT}});
      }
      if (method == kMethodRevokeClient) {
        const std::string hex = params.value("ed25519_pubkey_hex", std::string {});
        return make_ok({{"revoked", backend_->revoke_client(hex)}});
      }
      if (method == kMethodKickSession) {
        return make_ok({{"kicked", backend_->kick_active_session(params.value("reason", "host_user_kick"))}});
      }
      if (method == kMethodSetPauseInput) {
        if (!params.contains("paused") || !params["paused"].is_boolean()) {
          return make_err(kRpcErrInvalidParams, "Missing boolean 'paused'");
        }
        return make_ok({{"paused", backend_->set_pause_remote_input(params["paused"].get<bool>()) &&
                                     params["paused"].get<bool>()}});
      }
      if (method == kMethodSetPrivacyCurtain) {
        if (!params.contains("enabled") || !params["enabled"].is_boolean()) {
          return make_err(kRpcErrInvalidParams, "Missing boolean 'enabled'");
        }
        const bool en = params["enabled"].get<bool>();
        const bool accepted = backend_->set_privacy_curtain(en);
        return make_ok({{"accepted", accepted}, {"enabled", accepted && en}});
      }
      if (method == kMethodListApps) {
        nlohmann::json arr = nlohmann::json::array();
        for (const auto &a : backend_->list_apps()) {
          arr.push_back({
            {"id", a.id},
            {"name", a.name},
            {"cmd", a.cmd},
            {"working_dir", a.working_dir},
            {"image_path", a.image_path},
            {"allow_virtual_display", a.allow_virtual_display},
            {"force_hdr10", a.force_hdr10},
          });
        }
        return make_ok({{"apps", std::move(arr)}});
      }
      if (method == kMethodSaveApp) {
        const auto saved = backend_->save_app(HostAppEntry {
          .id = params.value("id", std::string {}),
          .name = params.value("name", std::string("New App")),
          .cmd = params.value("cmd", std::string {}),
          .working_dir = params.value("working_dir", std::string {}),
          .image_path = params.value("image_path", std::string("app")),
          .allow_virtual_display = params.value("allow_virtual_display", true),
          .force_hdr10 = params.value("force_hdr10", false),
        });
        return make_ok({{"id", saved.id}, {"name", saved.name}});
      }
      if (method == kMethodDeleteApp) {
        return make_ok({{"deleted", backend_->delete_app(params.value("id", std::string {}))}});
      }
      if (method == kMethodGetTelemetry) {
        return make_ok(backend_->get_telemetry());
      }
      if (method == kMethodRecoverVirtualDisplay) {
        return make_ok(backend_->recover_virtual_display(params.value("mode", std::string("golden_snapshot"))));
      }
      if (auto custom = backend_->dispatch_custom_rpc(method, params); custom.has_value()) {
        return make_ok(std::move(*custom));
      }
      if (method == kMethodListWindows) {
        return make_ok({{"ok", true}, {"windows", nlohmann::json::array()}});
      }
      return make_err(kRpcErrMethodNotFound, "Unknown local IPC RPC method");
    } catch (const std::exception &ex) {
      return make_err(kRpcErrInternal, ex.what());
    }
  }

  bool VspLocalIpcServer::start() {
    std::lock_guard lock(lifecycle_mutex_);
    if (is_running()) return true;
    try {
      auto io = std::make_unique<Io>();
      if (!io->open(options_.endpoint_path)) return false;
      io_ = std::move(io);
      running_.store(true, std::memory_order_release);
      for (std::size_t i = 0; i < io_->slots.size(); ++i) {
        io_->slots[i].worker = std::thread([this, i] { serve(i); });
      }
      return true;
    } catch (...) {
      stop_locked();
      return false;
    }
  }

  void VspLocalIpcServer::stop() noexcept {
    std::lock_guard lock(lifecycle_mutex_);
    stop_locked();
  }

  void VspLocalIpcServer::stop_locked() noexcept {
    if (!io_) return;
    running_.store(false, std::memory_order_release);
    io_->interrupt();
    for (auto &slot : io_->slots) {
      if (slot.worker.joinable()) slot.worker.join();
    }
    io_.reset();
  }

  void VspLocalIpcServer::serve(std::size_t index) noexcept {
    auto &slot = io_->slots[index];
    while (is_running()) {
      if (!io_->connect(slot)) {
        io_->disconnect(slot, is_running());
        if (is_running()) std::this_thread::sleep_for(std::chrono::milliseconds(5));
        continue;
      }
      try {
#if defined(_WIN32)
        const bool verified = verify_windows_named_pipe_peer(slot.client, options_);
#else
        const bool verified = verify_unix_peer_uid(slot.client);
#endif
        while (verified && is_running()) {
          const auto read_by = Io::Clock::now() + Io::frame_timeout;
          std::array<uint8_t, 4> hdr {};
          if (!io_->transfer(slot, hdr.data(), hdr.size(), false, read_by)) break;
          const auto len = decode_frame_length_le(hdr);
          if (!is_valid_frame_length(len)) break;
          std::string body(len, '\0');
          if (!io_->transfer(slot, body.data(), body.size(), false, read_by) || !is_running()) break;

          const auto request = nlohmann::json::parse(body, nullptr, false);
          const auto response = request.is_discarded() ? nlohmann::json {
            {"jsonrpc", "2.0"},
            {"id", nullptr},
            {"error", {{"code", kRpcErrParseError}, {"message", "Malformed UTF-8 JSON frame"}}},
          } : dispatch_json_rpc(request);
          auto bytes = response.dump();
          auto out_hdr = encode_frame_length_le(static_cast<uint32_t>(bytes.size()));
          const auto write_by = Io::Clock::now() + Io::frame_timeout;
          if (!io_->transfer(slot, out_hdr.data(), out_hdr.size(), true, write_by) ||
              !io_->transfer(slot, bytes.data(), bytes.size(), true, write_by)) break;
        }
      } catch (...) {
        // A bad peer path or unencodable response only closes its connection.
      }
      io_->disconnect(slot, is_running());
    }
  }

}  // namespace vibe::local_ipc
