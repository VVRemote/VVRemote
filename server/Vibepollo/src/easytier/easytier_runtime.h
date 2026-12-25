/**
 * @file src/easytier/easytier_runtime.h
 * @brief Thread-safe in-process EasyTier v2.7.2 Route A+ Raw-Frame Capability Pipe runtime manager (< 105 lines).
 *
 * Lifecycle, Hot-Reload & Relay Circuit-Breaker Integration:
 *  - Manages a single in-process `PeerPacketPipe` handle (`pipe_handle_`) created via
 *    `easytier_pipe_start_json()`.
 *  - `apply_or_reload()` computes a 64-bit FNV-1a digest over the deterministic `PeerPipeConfig`
 *    JSON; byte-identical reloads return `true` immediately without tearing down active P2P NAT
 *    pinholes or interrupting an ongoing VSP/1 QUIC stream.
 *  - `snapshot()` exposes `pipe_handle` and `min_peer_route_cost` (`1` = direct P2P / FullCone,
 *    `>= 2` = multi-hop / relay) polled every `250 ms` by `VspServerRuntime::tick()` to arm
 *    `vibe-quic-core`'s relay circuit breaker (`vibe_server_update_route_cost`) and rebind the
 *    QUIC endpoint mux (`easytier_pipe_bind_vsp_server`) whenever `pipe_handle` changes.
 */
#pragma once

#include <cstdint>
#include <mutex>
#include <string>
#include <vector>

#include "peer_pipe_config_ast.h"

namespace vibe::easytier {

  struct EasyTierRuntimeSnapshot {
    bool ffi_compiled_in = false;
    bool enabled = policy::kDefaultEasyTierEnabled;
    bool running = false;
    uint64_t pipe_handle = 0;
    std::string instance_name;
    std::string mode {policy::kDefaultEasyTierDataPlaneMode};
    bool need_p2p = policy::kDefaultEasyTierNeedP2p;
    bool enable_upnp = policy::kDefaultEasyTierEnableUpnp;
    bool sym_hole_punching = policy::kDefaultEasyTierSymHolePunching;
    uint16_t listener_port = policy::kDefaultEasyTierListenerPort;
    uint16_t vsp_quic_udp_port = policy::kDefaultVspQuicUdpPort;
    uint8_t min_peer_route_cost = 0;
    std::string active_pipe_digest;
    std::string raw_network_info_json;
    std::string last_error;
  };

  class EasyTierHostRuntime {
  public:
    static EasyTierHostRuntime &instance();

    EasyTierHostRuntime(const EasyTierHostRuntime &) = delete;
    EasyTierHostRuntime &operator=(const EasyTierHostRuntime &) = delete;

    /**
     * @brief Idempotently starts or hot-reloads the Route A+ capability pipe.
     *        Preserves existing NAT pinholes when the compiled `PeerPipeConfig` JSON is unchanged.
     */
    bool apply_or_reload(const EasyTierHostConfig &cfg);

    /**
     * @brief Stops the active raw-frame capability pipe and releases retained mesh instances.
     */
    void stop() noexcept;

    /**
     * @brief Triggers coalesced P2P route/interface re-probing after host NIC or Wi-Fi transitions.
     */
    bool refresh_routes() noexcept;

    [[nodiscard]] uint64_t active_pipe_handle() const noexcept;

    [[nodiscard]] EasyTierRuntimeSnapshot snapshot() const;
    [[nodiscard]] static uint8_t parse_min_route_cost_from_json(const std::string &raw_json) noexcept;

  private:
    EasyTierHostRuntime() = default;
    ~EasyTierHostRuntime() {
      stop();
    }

    static std::string fnv1a_64_hex(std::string_view data) noexcept;
    static std::string pull_ffi_last_error() noexcept;

    mutable std::mutex mutex_;
    bool diagnostics_initialized_ = false;
    bool enabled_ = policy::kDefaultEasyTierEnabled;
    bool running_ = false;
    uint64_t pipe_handle_ = 0;
    EasyTierHostConfig active_cfg_ {};
    std::string active_pipe_json_;
    std::string active_digest_;
    std::string last_error_;
  };

}  // namespace vibe::easytier
