/**
 * @file src/vsp_local_ipc_server.h
 * @brief Non-TCP authenticated local IPC server (`\\.\pipe\vibepollo_local_ctrl_s<sid>` on Windows,
 *        `$XDG_RUNTIME_DIR/vibepollo/ctrl.sock` on Linux/macOS) exposing Vibepollo host settings,
 *        CPace PIN / QR pairing, fine-grained `0xBF` / `0x40` client permissions, active session
 *        kick/input-pause, `SudoVDA` virtual display recovery, and Privacy Curtain control to `L2`
 *        `vv-remote` without opening any localhost HTTP/TCP port.
 */
#pragma once

#include <atomic>
#include <cstdint>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include <nlohmann/json.hpp>

#include "vsp_local_ipc_protocol.h"

namespace vibe::local_ipc {

  struct PairedClientRecord {
    std::string ed25519_pubkey_hex;
    std::string display_name;
    uint32_t permissions_mask = 0x1BFU;  // VSP_PERM_ALL_DEFAULT (0x40 is reserved)
    bool currently_connected = false;
    uint64_t last_seen_unix_sec = 0;
  };

  struct HostAppEntry {
    std::string id;
    std::string name;
    std::string cmd;
    std::string working_dir;
    std::string image_path;
    bool allow_virtual_display = true;
    bool force_hdr10 = false;
  };

  struct ArmedPairingTicket {
    std::string short_pin;
    std::string enrollment_uri;
    std::string host_ed25519_pubkey_hex;
    uint32_t ttl_seconds = 300U;
    std::string invitation_id;
  };

  struct LocalIpcServerOptions {
    std::string endpoint_path = default_local_ipc_endpoint_path();
    bool verify_windows_peer_image_name = true;
    bool allow_same_executable_peer_for_tests = false;
  };

  /**
   * @brief Pluggable host control backend interface so both production `VspHostCoordinator` and
   *        deterministic unit/CI tests drive the exact same IPC framing, ACL, and JSON-RPC router.
   *        Distinct client connections can enter the backend concurrently. Each backend
   *        protects its mutable state, and each connection dispatches frames in order.
   */
  class IVspLocalHostControlBackend {
  public:
    virtual ~IVspLocalHostControlBackend() = default;

    virtual nlohmann::json get_status() = 0;
    virtual nlohmann::json set_host_enabled(bool enabled) = 0;
    virtual nlohmann::json get_config() = 0;
    virtual nlohmann::json save_config(const nlohmann::json &patch) = 0;
    virtual ArmedPairingTicket arm_pairing(bool high_entropy_qr, const std::string &host_hint,
                                           const std::string &device_name = {}) = 0;
    virtual std::vector<PairedClientRecord> list_clients() = 0;
    virtual bool update_client_permissions(const std::string &ed25519_hex, uint32_t permissions_mask) = 0;
    virtual bool revoke_client(const std::string &ed25519_hex) = 0;
    virtual bool kick_active_session(const std::string &reason) = 0;
    virtual bool set_pause_remote_input(bool paused) = 0;
    virtual bool set_privacy_curtain(bool enabled) = 0;
    virtual std::vector<HostAppEntry> list_apps() = 0;
    virtual HostAppEntry save_app(const HostAppEntry &app) = 0;
    virtual bool delete_app(const std::string &app_id) = 0;
    virtual nlohmann::json get_telemetry() = 0;
    virtual nlohmann::json recover_virtual_display(const std::string &mode) = 0;
    virtual bool request_graceful_shutdown() { return false; }
    virtual bool prepare_update() { return false; }

    virtual std::optional<nlohmann::json> dispatch_custom_rpc(
      const std::string & /*method*/,
      const nlohmann::json & /*params*/
    ) {
      return std::nullopt;
    }
  };

  /**
   * @brief Default production backend wired directly to `VspHostCoordinator::instance()`,
   *        `config::easytier_vsp`, and `vibe::policy::*` SSOT clamping rules.
   */
  std::shared_ptr<IVspLocalHostControlBackend> make_coordinator_local_ipc_backend();

  class VspLocalIpcServer {
  public:
    VspLocalIpcServer(
      std::shared_ptr<IVspLocalHostControlBackend> backend,
      LocalIpcServerOptions options = {}
    );
    ~VspLocalIpcServer();

    VspLocalIpcServer(const VspLocalIpcServer &) = delete;
    VspLocalIpcServer &operator=(const VspLocalIpcServer &) = delete;

    bool start();
    void stop() noexcept;

    [[nodiscard]] bool is_running() const noexcept {
      return running_.load(std::memory_order_acquire);
    }

    [[nodiscard]] const std::string &endpoint_path() const noexcept {
      return options_.endpoint_path;
    }

    /// Synchronous JSON-RPC 2.0 request evaluator (also directly callable in fuzz/contract tests).
    [[nodiscard]] nlohmann::json dispatch_json_rpc(const nlohmann::json &request) noexcept;

  private:
    struct Io;
    void serve(std::size_t slot) noexcept;
    void stop_locked() noexcept;

    std::shared_ptr<IVspLocalHostControlBackend> backend_;
    LocalIpcServerOptions options_;
    std::atomic<bool> running_ {false};
    std::unique_ptr<Io> io_;
    mutable std::mutex lifecycle_mutex_;
  };

}  // namespace vibe::local_ipc
