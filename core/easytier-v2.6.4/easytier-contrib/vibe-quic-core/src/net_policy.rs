//! Single Source of Truth (SSOT) for VSP/1 v1.2 Network-Layer Encapsulation Budgets,
//! RFC 8899 DPLPMTUD & Track-B Stripe Policy, RFC 9000 §8.1 Path-Migration Anti-Amplification
//! & Dual-Gate Unclamp Policy, Branchless Modulo-253 Tunnel Epoch Ring Arithmetic, Synthetic IP
//! Firewall (`fd56:5350:0100::/48` & `198.19.254.0/24`), Clean-Room NAT Traversal, and `SCReAMv2`.
//!
//! This module is intentionally **zero-external-dependency** (`std` only) so `vibe-quic-core`,
//! `easytier-ffi`, and `easytier-android-jni` share one declarative network policy contract with
//! zero duplicated magic constants or divergent inline patch branches.
//!
//! ## Wire Encapsulation & Byte Budget Stack
//! 1. **Direct OS / Punched P2P / Fake-IP TUN Path**:
//!    `Physical MTU (1500 B)` -> `IPv4 (20 B) / IPv6 (40 B)` -> `UDP (8 B)` ->
//!    `QUIC 1-RTT Packet (1200..=1452 B)`.
//! 2. **EasyTier Headless Raw-Pipe Overlay Path (`send_msg_vsp_raw_bypass`)**:
//!    `Outer IP/UDP` -> `EasyTier UDPTunnelHeader (12 B)` -> `PeerManagerHeader (20 B)` ->
//!    `VSP/1 4-Byte Wire Header [0x56, 0x53, 0x01, wire_path_epoch]` ->
//!    `Inner QUIC 1-RTT Packet (1200 B baseline floor; up to 1452 B when DPLPMTUD validates)`.
//!    Note: `[0x56, 0x53, 0x01, ep]` is demultiplexed exclusively on the in-process `PeerManager`
//!    raw-pipe channel and NEVER on physical OS `47999/udp` sockets (avoiding any RFC 9443
//!    `0x40..=0x7F` QUIC Short Header first-byte overlap).
//! 3. **Exact Minimum Inner QUIC 1-RTT `DATAGRAM` Overhead (`27..32 B`)**:
//!    `1 B` short flags + `8 B` `VSP_QUIC_CID_LEN` + `1..4 B` packet number +
//!    `1..3 B` RFC 9221 `0x30` (tail, no length) / `0x31` (length-prefixed) `DATAGRAM` frame header +
//!    `16 B` AEAD tag = **`27..32 B`** (`MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES = 27`).
//!    With `WEAK_NET_MIGRATION_PROBE_BYTES = 376` (`8`-byte aligned), the pure QUIC UDP payload is
//!    **`403..408 B`**, strictly satisfying RFC 9000 §8.1 (`3 * 403 = 1,209 B >= 1,200 B`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::time::Duration;

pub use crate::net_traversal_policy::{VspScreamPacingPolicy, VspTraversalPolicy};

/// Authoritative MTU, header overhead, Track-B video stripe, and `0x04` feedback budget policy.
#[derive(Debug, Clone, Copy)]
pub struct VspMtuPolicy;

impl VspMtuPolicy {
    /// RFC 9000 §14.1 mandatory minimum QUIC UDP payload size (`1,200 B`), guaranteed to traverse
    /// standard IPv4/IPv6 WAN, PPPoE (`1,492 B`), LTE/5G GTP-U (`1,400..1,420 B`), and EasyTier
    /// raw-pipe overlay headers without IP fragmentation (`DF=1` / `IP_PMTUDISC_PROBE`).
    pub const QUIC_MIN_SAFE_MTU: u16 = 1_200;

    /// RFC 8899 DPLPMTUD upper bound (`1,500 B` Ethernet - `40 B` IPv6 - `8 B` UDP = `1,452 B`).
    /// If an intermediate overlay tunnel drops `> 1,200 B` `DF=1` probes with `EMSGSIZE`, `quinn`
    /// binary-searches losslessly back to the highest validated path MTU (`>= 1,200 B`).
    pub const QUIC_MAX_DPLPMTUD_UPPER_BOUND: u16 = 1_452;

    /// Safe inner QUIC DPLPMTUD ceiling over EasyTier raw-pipe overlay (`36 B` framing + `28..48 B`
    /// outer UDP/IP = `1,444..1,464 B` physical wire), avoiding PPPoE/5G `DF=1` blackholes.
    pub const QUIC_OVERLAY_DPLPMTUD_UPPER_BOUND: u16 = 1_380;

    /// Fixed 8-byte QUIC Connection ID length used by both `VibeQuicClient` and `VibeQuicServer`
    /// (`RandomConnectionIdGenerator::new(8)`), bounding short-header CID overhead to 8 bytes.
    pub const VSP_QUIC_CID_LEN: usize = 8;

    /// 3-byte magic prefix (`"VS\x01"`) of the 4-byte in-process raw-pipe framing header
    /// `[0x56, 0x53, 0x01, wire_path_epoch]`.
    pub const VSP_TUNNEL_WIRE_PREFIX_3B: [u8; 3] = [0x56, 0x53, 0x01];

    /// Canonical 4-byte raw-pipe framing header at initial epoch `1` (`[0x56, 0x53, 0x01, 0x01]`).
    pub const VSP_RAW_PIPE_DEFAULT_MAGIC: [u8; 4] = [0x56, 0x53, 0x01, 0x01];

    /// Legacy v1.0 static 4-byte prefix (`*b"VSP\x01"`), mapped to epoch `1` on inbound demux.
    pub const LEGACY_VSP1_STATIC_MAGIC: [u8; 4] = *b"VSP\x01";

    /// Exact byte length of `[0x56, 0x53, 0x01, wire_path_epoch]`.
    pub const VSP_TUNNEL_WIRE_HEADER_BYTES: usize = 4;

    /// Minimum valid inner QUIC 1-RTT AEAD packet length (`1 B` hdr + `1 B` PN + `3 B` frame + `16 B` tag).
    pub const MIN_QUIC_SHORT_HEADER_AEAD_BYTES: usize = 21;

    /// Pre-decompression fail-closed minimum byte length enforced by `PeerManager::is_auth_vsp_frame`
    /// (`4 B` VSP wire header + `21 B` minimum QUIC 1-RTT AEAD packet = `25 B`).
    pub const MIN_AUTH_VSP_TUNNEL_FRAME_BYTES: usize =
        Self::VSP_TUNNEL_WIRE_HEADER_BYTES + Self::MIN_QUIC_SHORT_HEADER_AEAD_BYTES;

    /// Conservative QUIC `DATAGRAM` application payload ceiling at `1,200 B` base MTU
    /// (`1,200 B` - `~32 B` max 1-RTT + coalesced ACK/frame overhead -> `1,144 B` safe budget).
    pub const CONSERVATIVE_BASE_MAX_DGRAM_BYTES: usize = 1_144;

    /// Fallback `max_datagram_bytes` reported in `StartSessionResponse` when `quinn` has not yet
    /// exposed a runtime datagram size sample (`1,200 B` - `32 B` = `1,168 B`).
    pub const SERVER_INITIAL_MAX_DGRAM_FALLBACK_BYTES: u32 = 1_168;

    /// Fixed wire size of `VideoShardHeader` (`DGRAM_VIDEO_SHARD = 0x01`) and `VideoStreamFrameHeader` (`VVF1`).
    pub const VIDEO_WIRE_HEADER_BYTES: usize = 24;

    /// Lower bound on normal Track-B video shard stripe payloads (`512 B`, 4-byte aligned).
    pub const MIN_DGRAM_STRIPE_CAP: usize = 512;

    /// Migration-safe Track-B stripe payload at `1,200 B` QUIC MTU floor (`1,144 - 24 = 1,120 B`).
    pub const SAFE_DGRAM_STRIPE_CAP: usize = 1_120;

    /// Maximum Track-B stripe payload when RFC 8899 DPLPMTUD validates `1,452 B` MTU (`1,384 B`).
    pub const MAX_DPLPMTUD_DGRAM_STRIPE_CAP: usize = 1_384;

    /// `TransportFeedbackPacket (0x04)` connection header bytes (`12 B`).
    pub const FEEDBACK_CONN_HEADER_BYTES: usize = 12;

    /// `TrackDecodeFeedbackBlock` per-track wire bytes (`12 B`).
    pub const FEEDBACK_TRACK_BLOCK_BYTES: usize = 12;

    /// `PacketArrivalSample` per-sample wire bytes (`4B tw_seq + 8B send_ts + 8B recv_ts + 2B len = 22 B`).
    pub const FEEDBACK_SAMPLE_BYTES: usize = 22;

    /// Maximum display track blocks carried in a single `0x04` feedback datagram (`1..=16`).
    pub const MAX_FEEDBACK_TRACK_BLOCKS: usize = 16;

    /// Maximum `PacketArrivalSample` entries carried in a single `0x04` feedback datagram (`0..=48`).
    pub const MAX_FEEDBACK_SAMPLES: usize = 48;

    /// Computes the 4-byte-aligned Track-B video stripe capacity (`512..=1384 B`).
    #[inline]
    pub const fn compute_track_b_stripe_cap(max_dgram: usize, is_clamped: bool) -> usize {
        let raw = max_dgram.saturating_sub(Self::VIDEO_WIRE_HEADER_BYTES) & !3;
        let ceiling = if is_clamped || max_dgram <= Self::QUIC_MIN_SAFE_MTU as usize {
            Self::SAFE_DGRAM_STRIPE_CAP
        } else {
            Self::MAX_DPLPMTUD_DGRAM_STRIPE_CAP
        };
        let clamped_hi = if raw > ceiling { ceiling } else { raw };
        if clamped_hi < Self::MIN_DGRAM_STRIPE_CAP {
            Self::MIN_DGRAM_STRIPE_CAP
        } else {
            clamped_hi
        }
    }

    /// Computes the maximum number of `22 B` arrival samples `N` that fit alongside `T` (`1..=16`)
    /// `12 B` track decode blocks inside `min(max_dgram, 1,144 B)`.
    #[inline]
    pub const fn compute_feedback_sample_cap(track_count: usize, max_dgram: usize) -> usize {
        let t = if track_count < 1 {
            1
        } else if track_count > Self::MAX_FEEDBACK_TRACK_BLOCKS {
            Self::MAX_FEEDBACK_TRACK_BLOCKS
        } else {
            track_count
        };
        let fixed_bytes = Self::FEEDBACK_CONN_HEADER_BYTES + t * Self::FEEDBACK_TRACK_BLOCK_BYTES;
        let capped_dgram = if max_dgram > Self::CONSERVATIVE_BASE_MAX_DGRAM_BYTES {
            Self::CONSERVATIVE_BASE_MAX_DGRAM_BYTES
        } else {
            max_dgram
        };
        let eff_budget = if capped_dgram < fixed_bytes {
            fixed_bytes
        } else {
            capped_dgram
        };
        let by_mtu = eff_budget.saturating_sub(fixed_bytes) / Self::FEEDBACK_SAMPLE_BYTES;
        if by_mtu > Self::MAX_FEEDBACK_SAMPLES {
            Self::MAX_FEEDBACK_SAMPLES
        } else {
            by_mtu
        }
    }
}

const _: () = assert!(VspMtuPolicy::VSP_QUIC_CID_LEN == 8);
const _: () = assert!(VspMtuPolicy::MIN_AUTH_VSP_TUNNEL_FRAME_BYTES == 25);

/// Tiered `DGRAM_PATH_MIGRATION_PROBE (0x09)` emission schedule selected by `VspMigrationPolicy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbePlan {
    pub is_weak_or_metered: bool,
    pub probe_payload_bytes: usize,
    pub follow_up_delays_ms: Vec<u64>,
}

impl ProbePlan {
    /// Selects the tiered migration probe plan from live GCC bandwidth estimate, Android
    /// `ConnectivityManager` cellular/metered bit-63 hint, link class, and current SRTT.
    #[inline]
    pub fn select(
        est_kbps: u64,
        is_cellular_hint: bool,
        is_metered_link: bool,
        srtt: Duration,
    ) -> Self {
        Self::select_with_max_dgram(est_kbps, is_cellular_hint, is_metered_link, srtt, None)
    }

    /// Selects the tiered probe plan bounded by `quinn::Connection::max_datagram_size()`.
    #[inline]
    pub fn select_with_max_dgram(
        est_kbps: u64,
        is_cellular_hint: bool,
        is_metered_link: bool,
        srtt: Duration,
        max_dgram_opt: Option<usize>,
    ) -> Self {
        let max_dgram = max_dgram_opt
            .unwrap_or(VspMigrationPolicy::STRONG_NET_MAX_PROBE_BYTES)
            .clamp(
                VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES,
                VspMigrationPolicy::STRONG_NET_MAX_PROBE_BYTES,
            );
        let is_weak = est_kbps <= VspMigrationPolicy::WEAK_NET_KBPS_THRESHOLD
            || is_cellular_hint
            || is_metered_link;
        let probe_payload_bytes = if is_weak {
            VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES.min(max_dgram)
        } else {
            max_dgram
        };
        let follow_up_delays_ms = if is_weak {
            let srtt_ms = (srtt.as_millis() as u64).max(15);
            let retry_ms = ((srtt_ms * 3) / 2).clamp(
                VspMigrationPolicy::WEAK_RETRY_MIN_DELAY_MS,
                VspMigrationPolicy::WEAK_RETRY_MAX_DELAY_MS,
            );
            vec![retry_ms, retry_ms]
        } else if est_kbps <= VspMigrationPolicy::MID_TIER_KBPS_THRESHOLD {
            vec![8]
        } else {
            vec![4, 6, 8]
        };
        Self {
            is_weak_or_metered: is_weak,
            probe_payload_bytes,
            follow_up_delays_ms,
        }
    }
}

/// Authoritative path-migration, RFC 9000 §8.1 anti-amplification, dual-gate unclamp,
/// epoch-drift cap, and CGNAT keepalive policy.
#[derive(Debug, Clone, Copy)]
pub struct VspMigrationPolicy;

impl VspMigrationPolicy {
    pub const NETWORK_HINT_CELLULAR_OR_METERED: u64 = 1u64 << 63;
    /// Weak-network `0x09` probe payload (`376 B`, 8-byte aligned): even with minimum `1 B` PN and
    /// `1 B` RFC 9221 `0x30` tail `DATAGRAM` frame header (`27 B` minimum 1-RTT overhead), pure QUIC
    /// UDP payload is `376 + 27 = 403 B` (`403..408 B`), satisfying `3 * 403 = 1,209 >= 1,200 B`!
    pub const WEAK_NET_MIGRATION_PROBE_BYTES: usize = 376;
    /// Exact worst-case minimum QUIC 1-RTT `DATAGRAM` framing overhead:
    /// `1 B` flags + `8 B` DCID + `1 B` PN + `1 B` `0x30` `DATAGRAM` header + `16 B` AEAD tag = `27 B`.
    pub const MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES: usize = 27;
    pub const STRONG_NET_MAX_PROBE_BYTES: usize = 1_140;
    pub const WEAK_NET_KBPS_THRESHOLD: u64 = 6_000;
    pub const MID_TIER_KBPS_THRESHOLD: u64 = 20_000;
    pub const WEAK_RETRY_MIN_DELAY_MS: u64 = 42;
    pub const WEAK_RETRY_MAX_DELAY_MS: u64 = 65;
    pub const MAX_UNCONFIRMED_EPOCH_DRIFT: u8 = 32;
    pub const CROSS_RING_PROBE_COOLDOWN_MS: u64 = 50;
    pub const CROSS_RING_PROBE_COOLDOWN_NS: u64 = Self::CROSS_RING_PROBE_COOLDOWN_MS * 1_000_000;
    pub const RECENT_STALE_BACKWARD_WINDOW: u8 = 16;
    pub const MIGRATION_UNVERIFIED_CLAMP_KBPS: u64 = 18_000;
    pub const MIGRATION_VERIFIED_CREDIT_BYTES: u64 = 2_200;
    pub const POST_HANDOVER_MIN_FLOOR_SRTT_US: u64 = 20_000;
    pub const DEFAULT_RELAY_CEILING_KBPS: u32 = 12_000;
    pub const ACTIVE_STREAM_KEEPALIVE_SECS: u64 = 5;
    pub const ACTIVE_STREAM_MAX_IDLE_SECS: u64 = 20;
    pub const FOREGROUND_PRESENCE_KEEPALIVE_SECS: u64 = 15;
    pub const FOREGROUND_PRESENCE_MAX_IDLE_SECS: u64 = 45;
}

const _: () = assert!(VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES % 8 == 0);
const _: () = assert!(VspMigrationPolicy::MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES == 1 + 8 + 1 + 1 + 16);
const _: () = assert!(
    3 * (VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES
        + VspMigrationPolicy::MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES)
        >= VspMtuPolicy::QUIC_MIN_SAFE_MTU as usize
);

/// Authoritative 253-state (`1..=253`) cyclic `wire_path_epoch` ring & `0 / 254 / 255` sentinel policy.
#[derive(Debug, Clone, Copy)]
pub struct VspEpochRingPolicy;

impl VspEpochRingPolicy {
    pub const MIN_VALID_EPOCH: u8 = 1;
    pub const MAX_VALID_EPOCH: u8 = 253;
    pub const EPOCH_RING_MODULUS: u16 = 253;
    pub const EPOCH_FORWARD_HALF_WINDOW: u8 = 126;
    pub const SENTINEL_UNSET: u8 = 0;
    pub const SENTINEL_KEEPALIVE: u8 = 254;
    pub const SENTINEL_LINK_CTRL: u8 = 255;

    /// Single-instruction branchless validity check (`1..=253`): compiles to `sub al, 1; cmp al, 253; jb`.
    #[inline]
    pub const fn is_valid_wire_data_epoch(ep: u8) -> bool {
        ep.wrapping_sub(1) < 253
    }

    /// Returns `true` for reserved wire sentinels `{0, 254, 255}` that MUST be intercepted at wire
    /// ingress and NEVER folded into data epochs `1..=253`.
    #[inline]
    pub const fn is_control_sentinel(ep: u8) -> bool {
        !Self::is_valid_wire_data_epoch(ep)
    }

    /// Clamps outbound / local uninitialized state into `1..=253` (NEVER used to accept wire sentinels).
    #[inline]
    pub const fn normalize_tunnel_epoch(ep: u8) -> u8 {
        if Self::is_valid_wire_data_epoch(ep) {
            ep
        } else {
            Self::MIN_VALID_EPOCH
        }
    }

    /// Strict cyclic ring increment `next = (cur % 253) + 1` (`253 -> 1`, never skipping epoch `1`).
    #[inline]
    pub const fn next_tunnel_epoch(cur: u8) -> u8 {
        let norm = Self::normalize_tunnel_epoch(cur);
        if norm >= Self::MAX_VALID_EPOCH {
            Self::MIN_VALID_EPOCH
        } else {
            norm + 1
        }
    }

    #[inline]
    pub const fn epoch253_distance(from_ep: u8, to_ep: u8) -> u8 {
        let f = Self::normalize_tunnel_epoch(from_ep) as u16;
        let t = Self::normalize_tunnel_epoch(to_ep) as u16;
        (((t + Self::EPOCH_RING_MODULUS) - f) % Self::EPOCH_RING_MODULUS) as u8
    }

    #[inline]
    pub const fn epoch253_backward_distance(cur_ep: u8, cand_ep: u8) -> u8 {
        Self::epoch253_distance(cand_ep, cur_ep)
    }

    #[inline]
    pub const fn is_newer_or_eq(candidate: u8, current: u8) -> bool {
        if !Self::is_valid_wire_data_epoch(candidate) || !Self::is_valid_wire_data_epoch(current) {
            return false;
        }
        Self::epoch253_distance(current, candidate) <= Self::EPOCH_FORWARD_HALF_WINDOW
    }

    #[inline]
    pub const fn is_strictly_newer(candidate: u8, current: u8) -> bool {
        candidate != current && Self::is_newer_or_eq(candidate, current)
    }

    #[inline]
    pub const fn encode_tunnel_wire_header(wire_path_epoch: u8) -> [u8; 4] {
        [
            VspMtuPolicy::VSP_TUNNEL_WIRE_PREFIX_3B[0],
            VspMtuPolicy::VSP_TUNNEL_WIRE_PREFIX_3B[1],
            VspMtuPolicy::VSP_TUNNEL_WIRE_PREFIX_3B[2],
            Self::normalize_tunnel_epoch(wire_path_epoch),
        ]
    }

    #[inline]
    pub fn is_tunnel_wire_control_sentinel(raw_payload: &[u8]) -> bool {
        raw_payload.len() >= VspMtuPolicy::VSP_TUNNEL_WIRE_HEADER_BYTES
            && raw_payload[0..3] == VspMtuPolicy::VSP_TUNNEL_WIRE_PREFIX_3B
            && !Self::is_valid_wire_data_epoch(raw_payload[3])
    }

    /// Decodes a 4-byte raw-pipe header, strictly rejecting `{0, 254, 255}` sentinels with `None`
    /// so malformed/control frames are NEVER folded into data epoch `1`.
    #[inline]
    pub fn decode_tunnel_wire_prefix(raw_payload: &[u8]) -> Option<u8> {
        if raw_payload.len() < VspMtuPolicy::VSP_TUNNEL_WIRE_HEADER_BYTES {
            return None;
        }
        if raw_payload[0..3] == VspMtuPolicy::VSP_TUNNEL_WIRE_PREFIX_3B {
            let raw_ep = raw_payload[3];
            Self::is_valid_wire_data_epoch(raw_ep).then_some(raw_ep)
        } else if raw_payload[0..4] == VspMtuPolicy::LEGACY_VSP1_STATIC_MAGIC {
            Some(Self::MIN_VALID_EPOCH)
        } else {
            None
        }
    }
}

/// Authoritative Synthetic IP Firewall & Stateless 128-bit IPv6 ULA Address Policy.
#[derive(Debug, Clone, Copy)]
pub struct VspSyntheticFirewallPolicy;

impl VspSyntheticFirewallPolicy {
    pub const ULA_SEG0: u16 = 0xfd56;
    pub const ULA_SEG1: u16 = 0x5350;
    pub const ULA_SEG2: u16 = 0x0100;
    pub const STATELESS_ULA_PORT: u16 = 47_999;
    /// Placed in the upper `/16` of RFC 2544 (`198.19.254.0/24`) so it never collides with
    /// Clash / Mihomo's default `fake-ip-range: 198.18.0.1/16`!
    pub const INPROC_OVERLAY_V4_PREFIX: [u8; 3] = [198, 19, 254];

    #[inline]
    pub fn canonicalize_embedded_ip(ip: IpAddr) -> IpAddr {
        let IpAddr::V6(v6) = ip else {
            return ip;
        };
        if let Some(mapped) = v6.to_ipv4_mapped() {
            return IpAddr::V4(mapped);
        }
        let segs = v6.segments();
        if segs[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
            let hi = segs[6].to_be_bytes();
            let lo = segs[7].to_be_bytes();
            return IpAddr::V4(Ipv4Addr::new(hi[0], hi[1], lo[0], lo[1]));
        }
        if segs[0..6] == [0, 0, 0, 0, 0, 0] && !(segs[6] == 0 && segs[7] <= 1) {
            let hi = segs[6].to_be_bytes();
            let lo = segs[7].to_be_bytes();
            return IpAddr::V4(Ipv4Addr::new(hi[0], hi[1], lo[0], lo[1]));
        }
        IpAddr::V6(v6)
    }

    #[inline]
    pub const fn encode_stateless_tunnel_ula(peer_id: u32, epoch: u8) -> SocketAddr {
        let norm_ep = VspEpochRingPolicy::normalize_tunnel_epoch(epoch) as u16;
        let hi = ((peer_id >> 16) & 0xFFFF) as u16;
        let lo = (peer_id & 0xFFFF) as u16;
        let ip = Ipv6Addr::new(Self::ULA_SEG0, Self::ULA_SEG1, Self::ULA_SEG2, norm_ep, 0, 0, hi, lo);
        SocketAddr::V6(SocketAddrV6::new(ip, Self::STATELESS_ULA_PORT, 0, 0))
    }

    #[inline]
    pub const fn decode_stateless_tunnel_ula(addr: SocketAddr) -> Option<(u32, u8)> {
        let SocketAddr::V6(v6) = addr else {
            return None;
        };
        if v6.port() != Self::STATELESS_ULA_PORT {
            return None;
        }
        let segs = v6.ip().segments();
        if segs[0] != Self::ULA_SEG0
            || segs[1] != Self::ULA_SEG1
            || segs[2] != Self::ULA_SEG2
            || (segs[4] | segs[5]) != 0
        {
            return None;
        }
        if segs[3] > 255 || !VspEpochRingPolicy::is_valid_wire_data_epoch(segs[3] as u8) {
            return None;
        }
        let peer_id = ((segs[6] as u32) << 16) | (segs[7] as u32);
        Some((peer_id, segs[3] as u8))
    }

    #[inline]
    pub fn is_stateless_ula_ip(ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(_) => false,
            IpAddr::V6(v6) => {
                let segs = v6.segments();
                segs[0] == Self::ULA_SEG0 && segs[1] == Self::ULA_SEG1 && segs[2] == Self::ULA_SEG2
            }
        }
    }

    #[inline]
    pub fn is_reserved_inproc_overlay_v4(ip: IpAddr) -> bool {
        match Self::canonicalize_embedded_ip(ip) {
            IpAddr::V4(v4) => v4.octets()[0..3] == Self::INPROC_OVERLAY_V4_PREFIX,
            IpAddr::V6(_) => false,
        }
    }

    #[inline]
    pub fn is_os_forbidden_synthetic_ip(ip: IpAddr) -> bool {
        Self::is_stateless_ula_ip(ip) || Self::is_reserved_inproc_overlay_v4(ip)
    }

    /// Returns `true` iff `ip` (after IPv4-mapped / RFC 6052 NAT64 canonicalization) lies in the
    /// RFC 2544 `198.18.0.0/15` benchmark / Clash Fake-IP TUN block (`198.18.0.0..=198.19.255.255`).
    #[inline]
    pub fn is_rfc2544_fake_ip(ip: IpAddr) -> bool {
        match Self::canonicalize_embedded_ip(ip) {
            IpAddr::V4(v4) => {
                let o = v4.octets();
                o[0] == 198 && (o[1] == 18 || o[1] == 19)
            }
            IpAddr::V6(_) => false,
        }
    }

    #[inline]
    pub fn is_fake_ip_tun_allowed(ip: IpAddr) -> bool {
        Self::is_rfc2544_fake_ip(ip) && !Self::is_reserved_inproc_overlay_v4(ip)
    }

    #[inline]
    pub fn is_synthetic_tunnel_ip(ip: IpAddr) -> bool {
        Self::is_stateless_ula_ip(ip) || Self::is_rfc2544_fake_ip(ip)
    }

    /// Returns `true` iff `ip` is forbidden as a physical STUN or physical DNS target: VSP/1
    /// synthetic ULA (`fd56:5350:0100::/48`), RFC 2544 `198.18.0.0/15` Fake-IP / `198.19.254.0/24`
    /// overlay bus, unspecified (`0.0.0.0/8`, `::`), or multicast/Class-E/broadcast (`>= 224.0.0.0`,
    /// `ff00::/8`), including IPv4-mapped (`::ffff:0:0/96`), NAT64 (`64:ff9b::/96`), and IPv4-compat.
    #[inline]
    pub fn is_forbidden_physical_stun_ip(ip: IpAddr) -> bool {
        if Self::is_synthetic_tunnel_ip(ip) {
            return true;
        }
        match Self::canonicalize_embedded_ip(ip) {
            IpAddr::V4(v4) => v4.octets()[0] == 0 || v4.octets()[0] >= 224,
            IpAddr::V6(v6) => v6.is_unspecified() || v6.is_multicast(),
        }
    }

    #[inline]
    pub fn is_lan_or_overlay_ip(ip: IpAddr) -> bool {
        let canon = Self::canonicalize_embedded_ip(ip);
        match canon {
            IpAddr::V4(v4) => {
                let o = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || (o[0] == 100 && (o[1] & 0xC0) == 64)
                    || Self::is_rfc2544_fake_ip(canon)
            }
            IpAddr::V6(v6) => {
                let seg0 = v6.segments()[0];
                v6.is_loopback() || (seg0 & 0xFE00) == 0xFC00 || (seg0 & 0xFFC0) == 0xFE80
            }
        }
    }

    /// Detects non-canonical WHATWG URL §3.5 / POSIX `inet_aton` numeric IPv4 aliases.
    pub fn is_non_canonical_whatwg_ipv4_alias(raw_host: &str) -> bool {
        let trimmed = raw_host.trim();
        let unbracketed =
            if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() > 2 {
                trimmed[1..trimmed.len() - 1].trim()
            } else {
                trimmed
            };
        let without_zone = match unbracketed.find('%') {
            Some(0) => return false,
            Some(idx) => &unbracketed[..idx],
            None => unbracketed,
        };
        if without_zone.contains(':') {
            return false;
        }
        let clean = without_zone.trim_end_matches('.');
        if clean.is_empty() || clean.parse::<Ipv4Addr>().is_ok() {
            return false;
        }
        let mut parts = 0usize;
        for token in clean.split('.') {
            parts += 1;
            if token.is_empty() || parts > 4 || !Self::is_decimal_or_hex_whatwg_token(token) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn is_decimal_or_hex_whatwg_token(token: &str) -> bool {
        let b = token.as_bytes();
        if b.len() >= 2 && b[0] == b'0' && (b[1] == b'x' || b[1] == b'X') {
            return b[2..].iter().all(u8::is_ascii_hexdigit);
        }
        !b.is_empty() && b.iter().all(u8::is_ascii_digit)
    }
}
