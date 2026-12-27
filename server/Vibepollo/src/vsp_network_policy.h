/**
 * @file src/vsp_network_policy.h
 * @brief Single Source of Truth (SSOT) compile-time constants, bounds, and zero-allocation
 *        helpers for VSP/1 v1.2 single-port QUIC, EasyTier v2.7.2 Route A+ in-process raw-frame
 *        capability pipes, clean-room RFC 6887/6886/UPnP gateway port mapping, Target-Max ABR /
 *        single-frame VBV / RS-FEC, observability probes, Windows Session-0 secure-desktop policy,
 *        physical privacy curtain, and `SudoVDA` per-client virtual-display lifecycle (< 260 lines).
 *
 * Architectural Summary:
 *  - **Single-Port QUIC + STUN Demux (`47999/udp`)**: VSP/1 v1.2 multiplexes control/auth/reconfigure
 *    bidirectional streams (`ALPN = "vibe-pair/1"` / `"vibe-stream/1"`), Track-A `VVF1` (`24 B`) video
 *    anchor uni-streams, isolated low-priority file-transfer uni-streams (`prio = -50`), Track-B `0x01`
 *    (`24 B`, `k <= 64`) RS-FEC datagrams, audio/input/touch/mic datagrams, `0x08`/`0x09` timing &
 *    migration probes, and `20 B` RFC 5389 STUN Direct-First probes over one UDP port.
 *  - **Single-Implementation Rust Gateway Port-Mapper (`RFC 6887 PCP v2 -> RFC 6886 NAT-PMP -> UPnP-IGD`)**:
 *    `vibe-quic-core` owns `47999/udp` WAN mapping (`3600 s` lease, `100.64.0.0/10` CGNAT filter)
 *    ONLY when VSP FFI is linked AND `vsp_quic_enabled == true`; legacy `miniupnpc` (`src/upnp.cpp`)
 *    conditionally excludes the active VSP UDP port via `should_exclude_udp_port_from_legacy_upnp()`
 *    while preserving `47999/udp` (`stream::CONTROL_PORT`) UPnP whenever VSP/1 is disabled or unlinked.
 *  - **Route A+ Zero-NIC Raw-Frame Pipe (`11010/tcp+udp`)**: EasyTier runs in-process without any
 *    OS TUN/TAP virtual NIC or double-AEAD encryption. `vibe-quic-core` maps synthetic IPv6 ULA
 *    endpoints (`fd56:5350:0100::/48`) statelessly to 32-bit `PeerId` routes while blocking synthetic
 *    prefixes (`fd56:5350:0100::/48`, `198.19.254.0/24`) from leaking onto physical OS sockets.
 *  - **Fail-Closed Defaults**:
 *    - `kDefaultVspPrivacyCurtainEnabled = false` (`WDA_EXCLUDEFROMCAPTURE` curtain off by default,
 *      with 4 independent `< 1 RTT` / local hotkey / Web UI / auto-teardown off-switches);
 *    - `kDefaultVddDisconnectGraceSec = 300` (`5 min` unexpected-drop layout hold vs `0 ms` graceful);
 *    - `kDefaultVspWireE2eTimestamps = false` (strictly 0 wire overhead unless explicitly enabled).
 */
#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

namespace vibe::policy {

  // ============================================================================
  // 1. Transport Ports, Gateway Port-Mapper Leases & Bootstrap Defaults
  // ============================================================================

  inline constexpr int kMinUnprivilegedPort = 1024;

  inline constexpr uint16_t kDefaultVspQuicUdpPort = 47999U;
  inline constexpr uint16_t kDefaultVspExternalWanPort = 0U;
  inline constexpr int kMaxVspQuicUdpPort = 65535;
  inline constexpr std::string_view kDefaultVspQuicBindAddress = "0.0.0.0:47999";

  /// Rust `vibe_server_start_gateway_port_mapper` lease bounds (`120..=86400 s`, default `3600 s`).
  inline constexpr uint32_t kDefaultGatewayPortMapLeaseSec = 3600U;
  inline constexpr uint32_t kMinGatewayPortMapLeaseSec = 120U;
  inline constexpr uint32_t kMaxGatewayPortMapLeaseSec = 86'400U;
  inline constexpr std::size_t kGatewayMappedEndpointBufCap = 64U;

  /// Cross-repo `[25..5000] ms` single-port RFC 5389 STUN direct-probe timeout bounds.
  inline constexpr uint32_t kMinStunProbeTimeoutMs = 25U;
  inline constexpr uint32_t kMaxStunProbeTimeoutMs = 5000U;

  /// Capped at `65534` so symmetric-NAT adjacent-port probing (`port + 1`) never overflows `uint16_t`.
  inline constexpr uint16_t kDefaultEasyTierListenerPort = 11010U;
  inline constexpr int kMaxEasyTierListenerPort = 65534;

  inline constexpr uint16_t kDefaultBaseStreamPort = 47989U;
  inline constexpr uint16_t kDefaultWsBootstrapPort = 80U;
  inline constexpr uint16_t kDefaultWssBootstrapPort = 443U;

  /// Stateless synthetic overlay prefixes (`fd56:5350:0100::/48` & `198.19.254.0/24`) forbidden on OS sockets.
  inline constexpr uint16_t kVspSyntheticUlaSeg0 = 0xfd56U;
  inline constexpr uint16_t kVspSyntheticUlaSeg1 = 0x5350U;
  inline constexpr uint16_t kVspSyntheticUlaSeg2 = 0x0100U;
  inline constexpr std::array<uint8_t, 3> kVspSyntheticOverlayIpv4Prefix {198U, 19U, 254U};
  inline constexpr uint32_t kVspSyntheticOverlayIpv4NetHost = 0xC613'FE00U;  // 198.19.254.0/24
  inline constexpr uint32_t kClashFakeIpBenchmarkNetHost = 0xC612'0000U;     // 198.18.0.0/15

  [[nodiscard]] constexpr bool is_vsp_synthetic_overlay_bus_ipv4_host(uint32_t ip_host_order) noexcept {
    return (ip_host_order & 0xFFFF'FF00U) == kVspSyntheticOverlayIpv4NetHost;
  }

  [[nodiscard]] constexpr bool is_clash_fake_ip_tun_compat_ipv4_host(uint32_t ip_host_order) noexcept {
    return ((ip_host_order & 0xFFFE'0000U) == kClashFakeIpBenchmarkNetHost) &&
           !is_vsp_synthetic_overlay_bus_ipv4_host(ip_host_order);
  }

  /// RFC 9000 §8.1 weak-network `0x09` migration probe (`376 B`, 8-byte aligned) + `27 B` exact minimum
  /// 1-RTT overhead (`1B flags + 8B DCID + 1B PN + 1B 0x30 DATAGRAM + 16B AEAD = 27B` -> `403 B` min UDP).
  inline constexpr uint32_t kWeakNetMigrationProbeBytes = 376U;
  inline constexpr uint32_t kMinQuic1RttProbeOverheadBytes = 27U;
  static_assert((kWeakNetMigrationProbeBytes % 8U) == 0U);
  static_assert(3U * (kWeakNetMigrationProbeBytes + kMinQuic1RttProbeOverheadBytes) >= 1200U);

  /// Authoritative 8-scheme Route A+ bootstrap whitelist matching `easytier-ffi/src/pipe_config.rs` & Android.
  inline constexpr std::string_view kDefaultEasyTierPeerScheme = "udp";
  inline constexpr std::array<std::string_view, 8> kSupportedEasyTierPipeSchemes {
    "udp", "tcp", "ws", "wss", "http", "https", "txt", "srv"
  };

  inline constexpr std::string_view kDefaultEasyTierBootstrapPeer =
#include "../../../core/easytier-v2.7.2/easytier-contrib/vv_mesh_seed.inc"
  ;
  inline constexpr std::string_view kDefaultEasyTierInstanceName = "vibepollo-host";
  inline constexpr std::string_view kDefaultEasyTierHostname = "Vibepollo-PC";
  inline constexpr std::string_view kDefaultEasyTierDataPlaneMode = "inproc-raw-pipe";
  inline constexpr std::string_view kDefaultVspHostDisplayName = "Vibepollo-VSP1-Host";
  inline constexpr std::string_view kDefaultVspIdentityFilename = "vsp_ed25519_identity.hex";

  // ============================================================================
  // 2. EasyTier Route A+ P2P Capability-Pipe Policy Defaults
  // ============================================================================

  inline constexpr bool kDefaultEasyTierEnabled = false;
  inline constexpr bool kDefaultEasyTierNeedP2p = true;
  inline constexpr bool kDefaultEasyTierStrictP2pOnly = false;
  inline constexpr bool kDefaultEasyTierSymHolePunching = true;
  inline constexpr bool kDefaultEasyTierEnableUpnp = false;
  inline constexpr bool kDefaultEasyTierEnableIpv6 = true;
  inline constexpr bool kDefaultEasyTierLatencyFirst = true;

  inline constexpr uint64_t kEasyTierSnapshotSyncIntervalUs = 250'000ULL;

  // ============================================================================
  // 3. VSP/1 Feature Flags, Privacy Curtain, SudoVDA Grace & Secure-Desktop Gates
  // ============================================================================

  inline constexpr bool kDefaultVspQuicEnabled = true;
  inline constexpr bool kDefaultVspZeroTaxDynamicFec = true;
  inline constexpr bool kDefaultVspDynamicHdrSideband = true;
  inline constexpr bool kDefaultVspNpuMvAssist = false;
  inline constexpr bool kDefaultVspDuplexMicAec = true;
  inline constexpr bool kDefaultVspSpatialAudioObjects = true;

  /// Host Physical Privacy Curtain (`WDA_EXCLUDEFROMCAPTURE`): default OFF, instant-dismissable via
  /// Android Quick-Sidebar (`VSP_NOTICE_SET_PRIVACY_CURTAIN = 7`), `Ctrl+Alt+Shift+P`, Web UI, or disconnect.
  inline constexpr bool kDefaultVspPrivacyCurtainEnabled = false;

  /// Per-client deterministic `SudoVDA` identity domain & unexpected-disconnect grace window (`300 s` = `5 min`).
  inline constexpr std::string_view kSudoVdaEd25519DomainPrefix = "vsp1-sudovda-ed25519-v1:";
  inline constexpr int kDefaultVddDisconnectGraceSec = 300;
  inline constexpr int kMinVddDisconnectGraceSec = 0;
  inline constexpr int kMaxVddDisconnectGraceSec = 3600;
  inline constexpr bool kDefaultVspAutoMuteHostSpeakers = true;

  inline constexpr bool kDefaultVspWireE2eTimestamps = false;
  inline constexpr int kDefaultObservabilityInterval = 1;
  inline constexpr int kMinObservabilityInterval = 1;
  inline constexpr int kMaxObservabilityInterval = 120;

  inline constexpr uint32_t kCoordinatorPumpSleepUs = 1500U;

  // ============================================================================
  // 4. Target-Max ABR, Tight Single-Frame VBV & Zero-Tax RS-FEC Bounds
  // ============================================================================

  inline constexpr uint32_t kDefaultTargetMaxBitrateKbps = 80'000U;
  inline constexpr uint32_t kDefaultRuntimeFloorBitrateKbps = 4'000U;
  inline constexpr uint32_t kAbsoluteMinBitrateFloorKbps = 1'500U;

  inline constexpr uint32_t kDefaultFpsX100 = 12'000U;              // 120.00 Hz
  inline constexpr uint32_t kFallbackReconfigureFpsX100 = 6'000U;   // 60.00 Hz
  inline constexpr uint32_t kMinCoordinatorFpsX100 = 3'000U;        // 30.00 Hz
  inline constexpr uint32_t kMinVbvFpsX100 = 2'400U;                // 24.00 Hz

  inline constexpr uint64_t kSingleFrameVbvHeadroomPct = 115ULL;
  inline constexpr uint64_t kMinSingleFrameVbvBits = 64'000ULL;
  inline constexpr uint64_t kMaxSingleFrameVbvBits = 120'000'000ULL;

  inline constexpr uint8_t kInitialStartupFecPct = 10U;
  inline constexpr int kMaxDynamicFecPct = 35;

  [[nodiscard]] constexpr uint8_t target_fec_pct(bool enabled, uint8_t recommendation, int limit) noexcept {
    return enabled ? static_cast<uint8_t>(std::min<int>(recommendation, std::clamp(limit, 1, kMaxDynamicFecPct))) : 0;
  }
  inline constexpr std::size_t kDefaultMaxFecBlocks = 4U;
  inline constexpr std::size_t kMaxRsShardsPerBlock = 255U;

  inline constexpr uint64_t kAbrRampHoldoffUs = 40'000ULL;
  inline constexpr double kAbrRampMinRelDelta = 0.035;
  inline constexpr double kAbrImmediateCutRelDelta = 0.04;

  // ============================================================================
  // 5. Shared Pure `constexpr` Clamping & Port-Ownership Helpers
  // ============================================================================

  [[nodiscard]] constexpr bool is_ascii_whitespace(char ch) noexcept {
    const auto u = static_cast<unsigned char>(ch);
    return u == ' ' || u == '\t' || u == '\n' || u == '\r' || u == '\f' || u == '\v';
  }

  [[nodiscard]] constexpr std::string_view trim_ascii_sv(std::string_view sv) noexcept {
    while (!sv.empty() && is_ascii_whitespace(sv.front())) {
      sv.remove_prefix(1);
    }
    while (!sv.empty() && is_ascii_whitespace(sv.back())) {
      sv.remove_suffix(1);
    }
    return sv;
  }

  [[nodiscard]] inline std::string trim_ascii_copy(std::string_view sv) {
    return std::string(trim_ascii_sv(sv));
  }

  [[nodiscard]] constexpr bool is_dns_discovery_pipe_scheme(std::string_view lowered_scheme) noexcept {
    return lowered_scheme == "txt" || lowered_scheme == "srv";
  }

  [[nodiscard]] constexpr bool is_supported_easytier_pipe_scheme(std::string_view lowered_scheme) noexcept {
    for (std::string_view allowed : kSupportedEasyTierPipeSchemes) {
      if (lowered_scheme == allowed) return true;
    }
    return false;
  }

  [[nodiscard]] constexpr uint16_t clamp_vsp_quic_port(int raw_port) noexcept {
    return static_cast<uint16_t>(std::clamp(raw_port, kMinUnprivilegedPort, kMaxVspQuicUdpPort));
  }

  [[nodiscard]] constexpr uint16_t clamp_vsp_external_wan_port(int raw_port) noexcept {
    if (raw_port <= 0) {
      return kDefaultVspExternalWanPort;
    }
    return static_cast<uint16_t>(std::clamp(raw_port, kMinUnprivilegedPort, kMaxVspQuicUdpPort));
  }

  static_assert(clamp_vsp_external_wan_port(0) == 0U);
  static_assert(clamp_vsp_external_wan_port(-5) == 0U);
  static_assert(clamp_vsp_external_wan_port(80) == 1024U);
  static_assert(clamp_vsp_external_wan_port(48001) == 48001U);
  static_assert(clamp_vsp_external_wan_port(70000) == 65535U);

  [[nodiscard]] constexpr uint16_t clamp_easytier_listener_port(int raw_port) noexcept {
    return static_cast<uint16_t>(std::clamp(raw_port, kMinUnprivilegedPort, kMaxEasyTierListenerPort));
  }

  [[nodiscard]] constexpr uint32_t clamp_gateway_port_map_lease_sec(uint32_t raw_lease_sec) noexcept {
    if (raw_lease_sec == 0U) {
      return kDefaultGatewayPortMapLeaseSec;
    }
    return std::clamp(raw_lease_sec, kMinGatewayPortMapLeaseSec, kMaxGatewayPortMapLeaseSec);
  }

  /**
   * @brief Returns `true` ONLY when VSP/1 FFI is linked (`vsp_ffi_available == true`), `vsp_quic_enabled == true`,
   *        and `candidate_udp_port` matches the clamped `vsp_quic_port` (`47999/udp` by default).
   *
   * Conditional Exclusion Contract:
   *  - When `true`, Rust's `vibe_server_start_gateway_port_mapper` owns `47999/udp` (`PCPv2/NAT-PMP/UPnP`
   *    with `100.64.0.0/10` CGNAT filter), so legacy `miniupnpc` (`src/upnp.cpp`) MUST skip it.
   *  - When `false` (`vsp_quic_enabled == false` OR non-FFI build `vsp_ffi_available == false`), legacy
   *    `miniupnpc` retains `47999/udp` (`stream::CONTROL_PORT`) so legacy Moonlight WAN sessions still map!
   */
  [[nodiscard]] constexpr bool should_exclude_udp_port_from_legacy_upnp(
    bool vsp_ffi_available,
    bool vsp_quic_enabled,
    int configured_vsp_quic_port,
    uint16_t candidate_udp_port
  ) noexcept {
    return vsp_ffi_available && vsp_quic_enabled &&
           (candidate_udp_port == clamp_vsp_quic_port(configured_vsp_quic_port));
  }

  static_assert(should_exclude_udp_port_from_legacy_upnp(true, true, 47999, 47999U));
  static_assert(!should_exclude_udp_port_from_legacy_upnp(false, true, 47999, 47999U));
  static_assert(!should_exclude_udp_port_from_legacy_upnp(true, false, 47999, 47999U));
  static_assert(!should_exclude_udp_port_from_legacy_upnp(true, true, 47999, 47998U));

  [[nodiscard]] constexpr uint32_t clamp_observability_interval(int raw_interval) noexcept {
    return static_cast<uint32_t>(
      std::clamp(raw_interval, kMinObservabilityInterval, kMaxObservabilityInterval)
    );
  }

  [[nodiscard]] constexpr uint32_t clamp_vdd_disconnect_grace_sec(int raw_sec) noexcept {
    return static_cast<uint32_t>(
      std::clamp(raw_sec, kMinVddDisconnectGraceSec, kMaxVddDisconnectGraceSec)
    );
  }

  [[nodiscard]] inline std::string format_ipv4_any_bind_address(uint16_t udp_port) {
    return "0.0.0.0:" + std::to_string(udp_port);
  }

}  // namespace vibe::policy
