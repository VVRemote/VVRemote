/**
 * @file src/easytier/peer_pipe_config_ast.h
 * @brief Route A+ zero-NIC `PeerPipeConfig` AST, RFC 8259 JSON serializer, and
 *        `EasyTierPipeSpecCompiler` endpoint validator (< 130 lines).
 *
 * Architectural Context (Route A+ Zero-NIC Raw-Frame Capability Pipe):
 *  - Replaces legacy virtual-NIC (`tun_fd` / TOML daemon) overlays with an in-process raw-frame
 *    capability pipe bound directly to `vibe-quic-core` via `easytier_pipe_bind_vsp_server()`.
 *  - Eliminates OS TUN/TAP privilege requirements, kernel packet copies, and double encryption
 *    (EasyTier transports already-AEAD-protected VSP/1 QUIC packets as opaque raw frames and
 *    discovers path MTU dynamically via RFC 8899 DPLPMTUD).
 *  - All defaults reference `vibe::policy::*` (`src/vsp_network_policy.h`) as the single source of truth.
 */
#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "../vsp_network_policy.h"

namespace vibe::easytier {

  /**
   * @brief Host-side EasyTier Route A+ input configuration assembled from `config::easytier_vsp`.
   */
  struct EasyTierHostConfig {
    bool enabled = policy::kDefaultEasyTierEnabled;
    std::string instance_name {policy::kDefaultEasyTierInstanceName};
    std::string hostname {policy::kDefaultEasyTierHostname};
    std::string network_name;
    std::string network_secret;
    uint16_t listener_port = policy::kDefaultEasyTierListenerPort;
    std::vector<std::string> peers;
    std::vector<std::string> relay_peers;
    std::vector<std::string> known_local_ips;

    bool need_p2p = policy::kDefaultEasyTierNeedP2p;
    bool p2p_only = policy::kDefaultEasyTierStrictP2pOnly;
    bool sym_hole_punching = policy::kDefaultEasyTierSymHolePunching;
    bool enable_upnp = policy::kDefaultEasyTierEnableUpnp;
    bool enable_ipv6 = policy::kDefaultEasyTierEnableIpv6;
    bool latency_first = policy::kDefaultEasyTierLatencyFirst;

    uint16_t vsp_quic_udp_port = policy::kDefaultVspQuicUdpPort;
    uint16_t base_stream_port = policy::kDefaultBaseStreamPort;
    std::string mode {policy::kDefaultEasyTierDataPlaneMode};
  };

  /**
   * @brief Sanitized wire-schema struct matching Rust `easytier_ffi::PeerPipeConfig` (`#[derive(Deserialize)]`).
   */
  struct PeerPipeConfig {
    std::string instance_name {policy::kDefaultEasyTierInstanceName};
    std::string hostname {policy::kDefaultEasyTierHostname};
    std::string network_name;
    std::string network_secret;
    std::vector<std::string> bootstrap_peers;
    std::vector<std::string> relay_peers;
    uint16_t listen_port = policy::kDefaultEasyTierListenerPort;
    bool enable_ipv6 = policy::kDefaultEasyTierEnableIpv6;
    bool enable_upnp = policy::kDefaultEasyTierEnableUpnp;
    bool need_p2p = policy::kDefaultEasyTierNeedP2p;
    bool sym_hole_punching = policy::kDefaultEasyTierSymHolePunching;
    bool latency_first = policy::kDefaultEasyTierLatencyFirst;
    bool strict_p2p_only = policy::kDefaultEasyTierStrictP2pOnly;
  };

  /**
   * @brief Output of `EasyTierPipeSpecCompiler::compile()`, carrying both the typed AST and
   *        deterministic RFC 8259 JSON payload (hashed via FNV-1a 64-bit for zero-drop hot-reload).
   */
  struct EasyTierCompileResult {
    PeerPipeConfig spec;
    std::string pipe_json;
    std::size_t stripped_loopback_peers = 0;
  };

  /**
   * @brief Serializes `PeerPipeConfig` into deterministic RFC 8259 JSON without raw string concatenation.
   *        Uses `nlohmann::json` in full builds and a typed zero-dependency `JsonAstObject` in standalone tests.
   */
  std::string serialize_peer_pipe_config_json(const PeerPipeConfig &spec);

  /**
   * @brief Validates `EasyTierHostConfig` and strips loopback, link-local, multicast, NAT64-loopback,
   *        and same-port self-interface bootstrap URIs that would otherwise trigger self-dial storms.
   */
  class EasyTierPipeSpecCompiler {
  public:
    static std::optional<EasyTierCompileResult> compile(
      const EasyTierHostConfig &cfg,
      std::string *out_error = nullptr
    );

    static std::optional<std::string> compile_pipe_json(
      const EasyTierHostConfig &cfg,
      std::string *out_error = nullptr,
      std::size_t *out_stripped_loopback_peers = nullptr
    );

    static bool is_forbidden_loopback_or_self_host(
      std::string_view host_or_authority,
      std::string_view self_ip_or_host = {}
    ) noexcept;

    static bool is_forbidden_loopback_or_self_endpoint(
      std::string_view endpoint_uri,
      uint16_t local_listen_port = 0,
      std::string_view self_hostname = {},
      const std::vector<std::string> &known_local_ips = {}
    ) noexcept;
  };

}  // namespace vibe::easytier
