//! Round 11 Comprehensive Unit Tests for `net_policy.rs` SSOT (`VspMtuPolicy`, `VspMigrationPolicy`
//! & `ProbePlan`, `VspEpochRingPolicy`, `VspSyntheticFirewallPolicy`), Unified Single-Writer Audio
//! Headers (`AudioFrameHeader::put_header_into` / `AudioUplinkMicHeader::put_header_into`), and
//! RFC 9000 §8.1 `3x` Anti-Amplification / Epoch-Ring Invariants.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use bytes::BytesMut;

use crate::audio_duplex::{
    AudioUplinkMicHeader, MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_VAD_SPEECH,
};
use crate::dgram_audio::AudioFrameHeader;
use crate::net_policy::{
    ProbePlan, VspEpochRingPolicy, VspMigrationPolicy, VspMtuPolicy, VspSyntheticFirewallPolicy,
};

#[test]
fn test_vsp_mtu_policy_stripe_and_feedback_joint_budgets() {
    // During unvalidated path migration, Track-B stripes are clamped to 1120 B even if max_dgram=1452.
    assert_eq!(
        VspMtuPolicy::compute_track_b_stripe_cap(1452, true),
        VspMtuPolicy::SAFE_DGRAM_STRIPE_CAP
    );
    assert_eq!(VspMtuPolicy::SAFE_DGRAM_STRIPE_CAP, 1120);

    // Pre-DPLPMTUD baseline (max_dgram <= 1200) also clamps at 1120 B.
    assert_eq!(VspMtuPolicy::compute_track_b_stripe_cap(1200, false), 1120);

    // Once path is validated, DPLPMTUD scales Track-B stripes up to 1384 B (1452 - 24 = 1428 -> capped at 1384).
    assert_eq!(
        VspMtuPolicy::compute_track_b_stripe_cap(1452, false),
        VspMtuPolicy::MAX_DPLPMTUD_DGRAM_STRIPE_CAP
    );
    assert_eq!(VspMtuPolicy::MAX_DPLPMTUD_DGRAM_STRIPE_CAP, 1384);
    assert_eq!(VspMtuPolicy::compute_track_b_stripe_cap(1300, false), 1276);

    // Floor at 512 B on tiny max_dgram values.
    assert_eq!(
        VspMtuPolicy::compute_track_b_stripe_cap(400, false),
        VspMtuPolicy::MIN_DGRAM_STRIPE_CAP
    );

    // Joint (N, T, min(max_dgram, 1144)) TransportFeedbackPacket (0x04) budget:
    // 12 + 12*T + 22*N <= min(max_dgram, 1144), N <= 48, T in 1..=16.
    // For T = 1, max_dgram = 1144: (1144 - 24) / 22 = 50 -> clamped to 48.
    assert_eq!(VspMtuPolicy::compute_feedback_sample_cap(1, 1144), 48);
    // For T = 16, max_dgram = 1144: (1144 - 12 - 192) / 22 = 940 / 22 = 42, 12 + 192 + 42*22 = 1128 <= 1144.
    let n_t16 = VspMtuPolicy::compute_feedback_sample_cap(16, 1144);
    assert_eq!(n_t16, 42);
    assert!(12 + 16 * 12 + n_t16 * 22 <= 1144);
    // Even if max_dgram = 1452, feedback stays bounded by 1144 B conservative base MTU.
    assert_eq!(VspMtuPolicy::compute_feedback_sample_cap(16, 1452), 42);
    // Tight MTU (e.g. 300 B, T=2): (300 - 12 - 24) / 22 = 264 / 22 = 12.
    assert_eq!(VspMtuPolicy::compute_feedback_sample_cap(2, 300), 12);
}

#[test]
fn test_vsp_migration_policy_rfc9000_3x_amplification_and_probe_plan_tiers() {
    // RFC 9000 §8.1 3x anti-amplification budget: 376 B payload + 27 B min 1-RTT overhead = 401 B -> 1203 B >= 1200 B.
    assert_eq!(VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES, 376);
    assert!(
        3 * (VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES
            + VspMigrationPolicy::MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES)
            >= VspMtuPolicy::QUIC_MIN_SAFE_MTU as usize
    );

    // Tier 1: Cellular/metered hint OR MeteredRelay OR <= 6 Mbps -> 376 B, 2 SRTT-paced retries in 42..=65ms.
    let weak_cell = ProbePlan::select(45_000, true, false, Duration::from_millis(20));
    assert!(weak_cell.is_weak_or_metered);
    assert_eq!(weak_cell.probe_payload_bytes, 376);
    assert_eq!(weak_cell.follow_up_delays_ms.as_slice(), &[42, 42]);

    let weak_relay = ProbePlan::select(25_000, false, true, Duration::from_millis(80));
    assert!(weak_relay.is_weak_or_metered);
    assert_eq!(weak_relay.probe_payload_bytes, 376);
    assert_eq!(weak_relay.follow_up_delays_ms.as_slice(), &[65, 65]);

    let low_bw = ProbePlan::select(4_500, false, false, Duration::from_millis(36));
    assert!(low_bw.is_weak_or_metered);
    assert_eq!(low_bw.probe_payload_bytes, 376);
    assert_eq!(low_bw.follow_up_delays_ms.as_slice(), &[54, 54]);

    // Tier 2: Mid-tier (6..=20 Mbps, non-cellular, non-relay) -> 1140 B, [8ms] follow-up.
    let mid = ProbePlan::select(12_000, false, false, Duration::from_millis(15));
    assert!(!mid.is_weak_or_metered);
    assert_eq!(mid.probe_payload_bytes, 1140);
    assert_eq!(mid.follow_up_delays_ms.as_slice(), &[8]);

    // Tier 3: Strong-net (> 20 Mbps, non-cellular, non-relay) -> 1140 B, [4, 6, 8ms] follow-ups.
    let strong = ProbePlan::select(50_000, false, false, Duration::from_millis(8));
    assert!(!strong.is_weak_or_metered);
    assert_eq!(strong.probe_payload_bytes, 1140);
    assert_eq!(strong.follow_up_delays_ms.as_slice(), &[4, 6, 8]);

    // Respect tighter negotiated max_dgram without ever dropping below 376 B RFC 9000 floor.
    let clamped_strong = ProbePlan::select_with_max_dgram(
        50_000,
        false,
        false,
        Duration::from_millis(8),
        Some(900),
    );
    assert_eq!(clamped_strong.probe_payload_bytes, 900);
    let tiny_dgram = ProbePlan::select_with_max_dgram(
        50_000,
        false,
        false,
        Duration::from_millis(8),
        Some(200),
    );
    assert_eq!(tiny_dgram.probe_payload_bytes, 376);
}

#[test]
fn test_vsp_epoch_ring_policy_piecewise_and_wire_sentinels() {
    // Valid ring 1..=253 preserved; 0, 254, 255 normalized piecewise to 1 (never folded to 2/3).
    assert_eq!(VspEpochRingPolicy::normalize_tunnel_epoch(0), 1);
    assert_eq!(VspEpochRingPolicy::normalize_tunnel_epoch(254), 1);
    assert_eq!(VspEpochRingPolicy::normalize_tunnel_epoch(255), 1);
    for ep in 1..=253u8 {
        assert_eq!(VspEpochRingPolicy::normalize_tunnel_epoch(ep), ep);
        assert!(!VspEpochRingPolicy::is_control_sentinel(ep));
    }
    assert!(VspEpochRingPolicy::is_control_sentinel(254));
    assert!(VspEpochRingPolicy::is_control_sentinel(255));

    // Wrap-around on 253 -> 1 (`epoch253_distance(from_ep=252, to_ep=2) == 3`).
    assert_eq!(VspEpochRingPolicy::next_tunnel_epoch(252), 253);
    assert_eq!(VspEpochRingPolicy::next_tunnel_epoch(253), 1);
    assert_eq!(VspEpochRingPolicy::epoch253_distance(252, 2), 3);
    assert_eq!(VspEpochRingPolicy::epoch253_backward_distance(2, 252), 3);
    assert!(VspEpochRingPolicy::is_strictly_newer(2, 252));
    assert!(!VspEpochRingPolicy::is_strictly_newer(252, 2));

    // Wire header encode/decode + sentinel detection before filter.
    let hdr = VspEpochRingPolicy::encode_tunnel_wire_header(42);
    assert_eq!(hdr, [0x56, 0x53, 0x01, 42]);
    assert_eq!(VspEpochRingPolicy::decode_tunnel_wire_prefix(&hdr), Some(42));
    assert!(!VspEpochRingPolicy::is_tunnel_wire_control_sentinel(&hdr));
    assert!(VspEpochRingPolicy::is_tunnel_wire_control_sentinel(&[
        0x56, 0x53, 0x01, 254
    ]));
    assert!(VspEpochRingPolicy::is_tunnel_wire_control_sentinel(&[
        0x56, 0x53, 0x01, 255
    ]));
    assert_eq!(
        VspEpochRingPolicy::decode_tunnel_wire_prefix(&[0x56, 0x53, 0x01, 254]),
        None
    );
    // Legacy static *b"VSP\x01" maps cleanly to epoch 1.
    assert_eq!(
        VspEpochRingPolicy::decode_tunnel_wire_prefix(b"VSP\x01"),
        Some(1)
    );
}

#[test]
fn test_vsp_synthetic_firewall_policy_ula_nat64_and_fake_ip_allowlist() {
    let ula_addr = VspSyntheticFirewallPolicy::encode_stateless_tunnel_ula(0xDEAD_BEEF, 253);
    assert_eq!(
        VspSyntheticFirewallPolicy::decode_stateless_tunnel_ula(ula_addr),
        Some((0xDEAD_BEEF, 253))
    );
    assert!(VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(
        ula_addr.ip()
    ));

    // Overlay synthetic 198.19.254.0/24 blocked in native IPv4, IPv4-mapped IPv6, and RFC 6052 NAT64!
    let syn_v4 = IpAddr::V4(Ipv4Addr::new(198, 19, 254, 9));
    let syn_mapped = IpAddr::V6(Ipv4Addr::new(198, 19, 254, 9).to_ipv6_mapped());
    let syn_nat64: IpAddr = "64:ff9b::198.19.254.9".parse().unwrap();
    assert!(VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(syn_v4));
    assert!(VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(syn_mapped));
    assert!(VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(syn_nat64));

    // Fake-IP TUN 198.18.0.0/15 outside 198.19.254.0/24 MUST remain allowed on OS sockets!
    for allowed in [
        "198.18.0.10".parse::<IpAddr>().unwrap(),
        "198.18.253.255".parse::<IpAddr>().unwrap(),
        "198.19.1.42".parse::<IpAddr>().unwrap(),
        "64:ff9b::198.18.0.10".parse::<IpAddr>().unwrap(),
    ] {
        assert!(!VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(allowed));
        assert!(VspSyntheticFirewallPolicy::is_fake_ip_tun_allowed(allowed));
    }
    let _ = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 47_999);
}

#[test]
fn test_single_writer_audio_headers_roundtrip() {
    let dl = AudioFrameHeader {
        flags: 0x04,
        channels_mask: 0x0003,
        tw_seq: 98_765,
        send_ts_us: 1_234_567_890,
    };
    let mut buf = BytesMut::with_capacity(AudioFrameHeader::WIRE_LEN + 4);
    dl.put_header_into(&mut buf);
    buf.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    let (dec_dl, payload_dl) = AudioFrameHeader::decode(buf.freeze()).expect("decode 0x02");
    assert_eq!(dec_dl, dl);
    assert_eq!(&payload_dl[..], &[0xAA, 0xBB, 0xCC, 0xDD]);

    let ul = AudioUplinkMicHeader {
        flags: MIC_FLAG_CLIENT_HW_AEC_ACTIVE | MIC_FLAG_VAD_SPEECH,
        mic_seq: 4321,
        tw_seq: 55_555,
        client_capture_ts_us: 9_876_543_210,
        render_ref_audio_seq: 777,
        acoustic_echo_delay_us: 14_500,
    };
    let mut ubuf = BytesMut::with_capacity(AudioUplinkMicHeader::WIRE_LEN + 3);
    ul.put_header_into(&mut ubuf);
    ubuf.extend_from_slice(&[1, 2, 3]);
    let (dec_ul, payload_ul) = AudioUplinkMicHeader::decode(ubuf.freeze()).expect("decode 0x05");
    assert_eq!(dec_ul, ul);
    assert_eq!(&payload_ul[..], &[1, 2, 3]);
}
