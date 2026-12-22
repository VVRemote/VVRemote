//! Authoritative Zero-Dependency SSOT Policies for Clean-Room NAT Traversal, Single-Port RFC 5389
//! STUN Multiplexing, RFC 6886/6887 Gateway Port-Mapping, Direct-First Zero-Relay Hole-Punching,
//! Physical-NIC Anti-Fake-IP DNS (Staggered Domestic UDP + RFC 7858 TLS 1.3 DoT), and RFC 8298 /
//! RFC 9330 / draft-ietf-ccwg-rfc8298bis-screamv2 `SCReAMv2` Pacing Slack & L4S ECN-CE Fast Queue-Drain (`< 180` lines).
//!
//! Re-exported directly through `crate::net_policy` and crate root so every traversal, socket,
//! congestion, FFI, and JNI module consumes one declarative constant contract.

use std::ops::RangeInclusive;
use std::time::Duration;

/// Clean-room NAT traversal, STUN mux, physical-NIC DNS bypass, port-mapping, and direct-only
/// Happy-Eyeballs / hole-punching policy constants.
#[derive(Debug, Clone, Copy)]
pub struct VspTraversalPolicy;

impl VspTraversalPolicy {
    /// Canonical single-UDP-port endpoint (`47,999/udp`) multiplexing QUIC (`[0x40..=0xFF]`)
    /// and RFC 5389 STUN (`(b0 & 0xC0) == 0x00`) on physical OS sockets (while Route A+ raw-pipe
    /// `[0x56, 0x53, 0x01, ep]` frames traverse `PeerManager` in-process queues exclusively).
    pub const DEFAULT_VSP_UDP_PORT: u16 = 47_999;

    // ---- RFC 5389 STUN Single-Port Wire, Zero-Amplification & `VP01` Token Constants ----
    pub const STUN_HEADER_BYTES: usize = 20;
    pub const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
    pub const STUN_MAGIC_COOKIE_HI16: u16 = 0x2112;
    pub const STUN_BINDING_REQUEST: u16 = 0x0001;
    pub const STUN_BINDING_SUCCESS_RESPONSE: u16 = 0x0101;
    pub const STUN_ATTR_MAPPED_ADDRESS: u16 = 0x0001;
    pub const STUN_ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
    pub const STUN_ATTR_SOFTWARE: u16 = 0x8022;
    pub const STUN_ATTR_FINGERPRINT: u16 = 0x8028;
    /// Comprehension-optional (`>= 0x8000`) VSP peer-reflexive (`VP01`) hole-punch token attribute.
    pub const STUN_ATTR_VSP_PRFLX: u16 = 0x8056;
    /// Comprehension-optional (`>= 0x8000`) 32-byte host Ed25519 public key on authenticated tunnel probes.
    pub const STUN_ATTR_VSP_HOST_ED25519: u16 = 0x8057;
    pub const STUN_PRFLX_MAGIC: [u8; 4] = *b"VP01";
    pub const STUN_PRFLX_VALUE_BYTES: usize = 16;
    pub const STUN_FINGERPRINT_XOR: u32 = 0x5354_554E;
    /// Exact zero-alloc stack response lengths (`20B hdr + 12B/24B XOR-MAPPED + 4B SOFTWARE + 8B FINGERPRINT`).
    pub const STUN_IPV4_RESPONSE_BYTES: usize = 44;
    pub const STUN_IPV6_RESPONSE_BYTES: usize = 56;
    pub const STUN_MAX_PRFLX_RESPONSE_BYTES: usize = 76;
    pub const STUN_MAX_TUNNEL_RESPONSE_BYTES: usize = 112;
    /// Zero-amplification VSP STUN request size (`20B hdr + 20B VP01 + 16B SOFTWARE + 8B FINGERPRINT = 64 B`,
    /// guaranteeing `resp_len <= req_len` on IPv4 and `<= 1.18x` even with IPv6 `VP01` echo).
    pub const STUN_VSP_ZERO_AMP_REQUEST_BYTES: usize = 64;
    /// Rolling `300 s` (`5 min`) `HMAC-SHA256` time-window slot (`slot ± 1`) for `0-RTT` offline `VP01` tokens.
    pub const VP01_TOKEN_WINDOW_SECS: u64 = 300;
    /// Per-socket lock-free token-bucket ceiling (`<= 200 pps`) protecting `47999/udp` against STUN floods.
    pub const STUN_SERVER_RATE_LIMIT_PPS: u32 = 200;
    /// Cross-repo `[25..=5000] ms` STUN direct-probe timeout bounds (`VibeProtocolConstants.{MIN,MAX}_STUN_PROBE_TIMEOUT_MS`).
    pub const MIN_STUN_PROBE_TIMEOUT_MS: u32 = 25;
    pub const MAX_STUN_PROBE_TIMEOUT_MS: u32 = 5_000;

    // ---- Clean-Room Physical-NIC Anti-Fake-IP DNS (Domestic UDP/53 Race + Encrypted TLS 1.3 DoT) ----
    /// Mainland-safe bare UDP/53 public recursive resolvers queried on the physical NIC (`18 ms` staggered
    /// single-socket multiplex). Overseas bare-UDP resolvers (`1.1.1.1:53`, `8.8.8.8:53`) are strictly
    /// excluded from unencrypted UDP/53 to prevent sub-5ms middlebox DNS race injection!
    pub const CLEAN_PUBLIC_DNS_SERVERS: [&'static str; 2] = [
        "223.5.5.5:53",
        "119.29.29.29:53",
    ];
    /// Encrypted RFC 7858 DNS-over-TLS (`TCP/853`, TLS 1.3 SNI-verified) physical-NIC fallback endpoints
    /// engaged automatically whenever bare UDP/53 times out, sets `TC=1`, or is filtered.
    pub const ENCRYPTED_DOT_DNS_SERVERS: [(&'static str, &'static str); 2] = [
        ("223.5.5.5:853", "dns.alidns.com"),
        ("1.12.12.12:853", "dot.pub"),
    ];
    pub const PHYS_DNS_STAGGER_MS: u64 = 18;
    pub const PHYS_DNS_QUERY_TIMEOUT_MS: u64 = 420;
    pub const PHYS_DOT_QUERY_TIMEOUT_MS: u64 = 650;
    pub const DNS_MAX_COMPRESSION_JUMPS: usize = 16;

    // ---- 6-Tier NAT Mapping Classifier (`nat_classify.rs`) ----
    /// Maximum wait (`65 ms`) for a 3rd STUN sample when the first two samples show divergent ports.
    pub const NAT_CLASSIFY_SAMPLE3_MAX_WAIT_MS: u64 = 65;
    pub const NAT_MAX_LINEAR_STRIDE: u16 = 64;
    /// Emit `±1` neighbor ports (`pred - 1, pred, pred + 1`) on predicted steps `1..=2`.
    pub const NAT_STRIDE_JITTER_MAX_STEP: u16 = 2;

    // ---- Candidate Sanitization & Gateway Port-Mapping (`nat_candidates.rs`, `portmap_gateway.rs`) ----
    /// Maximum cross-VLAN RFC 1918 private candidates permitted when `local_wan_ip == remote_wan_ip`.
    pub const MAX_SAME_WAN_CROSS_VLAN_CANDIDATES: usize = 2;
    /// Tight probe budget (`45 ms`) for same-WAN cross-VLAN private hairpin probes.
    pub const CROSS_VLAN_HAIRPIN_BUDGET_MS: u64 = 45;
    pub const GATEWAY_PORTMAP_UDP_PORT: u16 = 5_351;
    pub const NAT_PMP_EXT_ADDR_RESP_BYTES: usize = 12;
    pub const NAT_PMP_MAP_REQ_BYTES: usize = 12;
    pub const NAT_PMP_MAP_RESP_BYTES: usize = 16;
    pub const PCP_V2_PACKET_BYTES: usize = 60;
    pub const DEFAULT_GATEWAY_LEASE_SECS: u32 = 3_600;
    pub const MIN_GATEWAY_LEASE_SECS: u32 = 120;
    pub const MAX_GATEWAY_LEASE_SECS: u32 = 86_400;
    pub const GATEWAY_RPC_TIMEOUT_MS: u64 = 500;

    // ---- 70%-Ephemeral-Biased P2P Hole-Punching & Direct-First Zero-Relay Race (`nat_punch.rs`) ----
    pub const EPHEMERAL_BIAS_PERCENT: usize = 70;
    pub const IANA_HIGH_EPHEMERAL_RANGE: RangeInclusive<u16> = 49_152..=65_535;
    pub const LINUX_EPHEMERAL_RANGE: RangeInclusive<u16> = 32_768..=60_999;
    pub const FULL_UNPRIVILEGED_PORT_RANGE: RangeInclusive<u16> = 1_024..=65_535;
    pub const PUNCH_PROBES_PER_WAVE: usize = 64;
    pub const PUNCH_WAVE_SPACING_MS: u64 = 20;
    pub const PUNCH_MAX_SOCKETS_MOBILE: usize = 32;
    pub const PUNCH_MAX_SOCKETS_DESKTOP: usize = 64;
    pub const HAPPY_EYEBALLS_STAGGER_MS: u64 = 25;
    pub const DIRECT_RACE_DEFAULT_TIMEOUT_MS: u64 = 220;

    /// Route cost threshold (`>= 2`) identifying a metered relay hop (`0 = Direct/LAN`, `1 = Punched P2P`).
    /// Candidates with `route_cost >= RELAY_MIN_ROUTE_COST` are **strictly excluded** from `DirectRaceCoordinator`!
    pub const RELAY_MIN_ROUTE_COST: u8 = 2;

    /// Clamps a direct STUN probe timeout into `[25..=5000] ms` in 1:1 parity with Android
    /// `VibePhysicalNicStunProber.clampProbeTimeoutMs`.
    #[inline]
    pub const fn clamp_stun_probe_timeout_ms(timeout_ms: u32) -> u32 {
        if timeout_ms < Self::MIN_STUN_PROBE_TIMEOUT_MS {
            Self::MIN_STUN_PROBE_TIMEOUT_MS
        } else if timeout_ms > Self::MAX_STUN_PROBE_TIMEOUT_MS {
            Self::MAX_STUN_PROBE_TIMEOUT_MS
        } else {
            timeout_ms
        }
    }

    #[inline]
    pub fn clamp_stun_probe_timeout(timeout: Duration) -> Duration {
        timeout.clamp(
            Duration::from_millis(u64::from(Self::MIN_STUN_PROBE_TIMEOUT_MS)),
            Duration::from_millis(u64::from(Self::MAX_STUN_PROBE_TIMEOUT_MS)),
        )
    }

    /// Clamps a gateway port-mapping lease (`0 -> 3600 s`, else `[120..=86400] s`) in 1:1 parity
    /// with Vibepollo `vsp_network_policy.h::clamp_gateway_port_map_lease_sec`.
    #[inline]
    pub const fn clamp_gateway_lease_secs(raw_lease_secs: u32) -> u32 {
        if raw_lease_secs == 0 {
            Self::DEFAULT_GATEWAY_LEASE_SECS
        } else if raw_lease_secs < Self::MIN_GATEWAY_LEASE_SECS {
            Self::MIN_GATEWAY_LEASE_SECS
        } else if raw_lease_secs > Self::MAX_GATEWAY_LEASE_SECS {
            Self::MAX_GATEWAY_LEASE_SECS
        } else {
            raw_lease_secs
        }
    }
}

/// Clean-room RFC 8298 (`SCReAM` / `SCReAMv2`) & RFC 9330 / draft-ietf-ccwg-rfc8298bis-screamv2 (QUIC L4S / ECN-CE) pacing burst slack
/// and fast standing-queue drain constants.
#[derive(Debug, Clone, Copy)]
pub struct VspScreamPacingPolicy;

impl VspScreamPacingPolicy {
    /// `1.35x` (`135%`) pacing burst slack on steady, validated direct/P2P links (`Normal`/`Underusing`),
    /// preventing 5G TDD air-interface slot scheduling and multi-stripe IDR bursts from inducing
    /// synthetic transmitter-side self-queuing delay.
    pub const STEADY_DIRECT_PACING_SLACK_X100: u16 = 135;

    /// `1.10x` (`110%`) tight pacing ceiling enforced immediately upon `Overusing`, ECN-CE / QUIC
    /// congestion events, metered relay, or unvalidated cellular handover clamp.
    pub const TIGHT_OVERUSE_OR_CLAMP_SLACK_X100: u16 = 110;

    /// `0.85x` multiplicative fast queue-drain brake applied on an isolated QUIC congestion / L4S ECN-CE event.
    pub const ISOLATED_CONGESTION_OR_ECN_BRAKE: f64 = 0.85;

    /// `0.70x` aggressive standing-queue drain brake applied when packet loss or ECN-CE coincides with
    /// positive delay-gradient overuse (`Overusing`) or a post-RAT-handover queue spike.
    pub const COMBINED_LOSS_OVERUSE_DRAIN_BRAKE: f64 = 0.70;

    /// Smoothed queue-delay threshold (`18.0 ms`) above which a post-handover gradient spike triggers
    /// immediate standing-queue drain (`should_drop_pending_non_ref = true`).
    pub const STANDING_QUEUE_SPIKE_MS: f64 = 18.0;
}
