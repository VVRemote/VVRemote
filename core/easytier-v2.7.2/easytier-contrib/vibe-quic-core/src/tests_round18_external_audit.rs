//! Round-18 External Audit Closure & Modern High-Efficiency Verification Suite:
//! - `[§0.1 / P0-4]` `376 B` `DGRAM_PATH_MIGRATION_PROBE (0x09)` worst-case 1-byte PN + 1-byte `0x30`
//!   RFC 9221 `DATAGRAM` header (`27 B` min overhead -> `403 B` pure QUIC UDP packet, `3 * 403 = 1,209 >= 1,200 B`);
//! - `[§0.2 / P0-6]` Branchless `1..=253` wire epoch ring rejecting ALL `{0, 254, 255}` sentinels at
//!   wire ingress (`decode_tunnel_wire_prefix` & `AtomicPeerEpochFilter::accept_inbound`) + `253 -> 1` wrap;
//! - `[P1-1]` Physical-NIC anti-Fake-IP DNS: zero bare-UDP `1.1.1.1` / `8.8.8.8`, strict case-insensitive
//!   `QNAME + QTYPE + QCLASS == IN` Question echo rejection of spoofed domain responses;
//! - `[P1-2]` Sub-RTT passive watch-only stream post-migration dual-gate unclamp (`PATH_RESPONSE` + auto `0x04`);
//! - `[P1-5]` `47999/udp` bare `20 B` STUN scanner drop (`0.0x` amp), `76 B` `<= 1.00x` zero-amplification
//!   `VP01` probe, and `0-RTT` rolling `HMAC-SHA256` `derive_prflx_punch_token` verification;
//! - `[P1-7]` `TwSeqArrivalTracker` `O(1)` `u128` reorder-tolerant (`8`-pkt horizon) unified `(0x01 ∪ 0x02)`
//!   `tw_seq` tracking with microsecond `send_ts_us`, zero false audio-gap loss counts;
//! - `[P2-5]` `198.19.254.0/24` synthetic test bus isolated from Clash default `198.18.0.1/16` Fake-IP pool.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use crate::crypto_pair::VibeIdentity;
use crate::net_policy::{
    VspEpochRingPolicy, VspMigrationPolicy, VspMtuPolicy, VspSyntheticFirewallPolicy,
    VspTraversalPolicy,
};
use crate::phys_dns::{encode_rfc1035_dns_query, parse_rfc1035_dns_response_for_query};
use crate::protocol::{PERM_ALL_DEFAULT, StartSessionRequest};
use crate::server::VibeQuicServer;
use crate::stun_mux::{
    PrflxProbeFilter, PrflxProbePayload, StunRateLimiter, current_vp01_time_slot,
    derive_prflx_punch_token, encode_stun_binding_request_stack,
    encode_vsp_zero_amp_stun_request_stack, try_handle_inbound_stun_packet,
};
use crate::tw_arrival_tracker::TwSeqArrivalTracker;
use crate::{VibeQuicClient};

#[test]
fn test_r18_p0_probe_376b_epoch_zero_sentinel_and_198_19_254_isolation() {
    // 1. 376B migration probe + 27B exact minimum 1-RTT overhead (1B flags + 8B DCID + 1B PN + 1B 0x30 + 16B tag)
    assert_eq!(VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES, 376);
    assert_eq!(VspMigrationPolicy::MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES, 27);
    let min_pure_quic_bytes = VspMigrationPolicy::WEAK_NET_MIGRATION_PROBE_BYTES
        + VspMigrationPolicy::MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES;
    assert_eq!(min_pure_quic_bytes, 403);
    assert!(
        3 * min_pure_quic_bytes >= VspMtuPolicy::QUIC_MIN_SAFE_MTU as usize,
        "3 * 403 = 1209 >= 1200 RFC 9000 §8.1 anti-amplification floor"
    );

    // 2. Wire epoch sentinels {0, 254, 255} MUST all be rejected at ingress (never folded to 1/2/3),
    //    and outbound increment MUST wrap 253 -> 1 without skipping 1.
    for sentinel in [0u8, 254u8, 255u8] {
        assert!(VspEpochRingPolicy::is_control_sentinel(sentinel));
        assert!(!VspEpochRingPolicy::is_valid_wire_data_epoch(sentinel));
        let wire = [0x56, 0x53, 0x01, sentinel, 0x43, 0x00];
        assert!(VspEpochRingPolicy::is_tunnel_wire_control_sentinel(&wire));
        assert_eq!(
            VspEpochRingPolicy::decode_tunnel_wire_prefix(&wire),
            None,
            "wire sentinel {} must NEVER fold into valid epoch 1..=253",
            sentinel
        );
    }
    for valid_ep in 1u8..=253u8 {
        let wire = [0x56, 0x53, 0x01, valid_ep, 0x43];
        assert_eq!(VspEpochRingPolicy::decode_tunnel_wire_prefix(&wire), Some(valid_ep));
    }
    assert_eq!(VspEpochRingPolicy::next_tunnel_epoch(252), 253);
    assert_eq!(VspEpochRingPolicy::next_tunnel_epoch(253), 1);

    // 3. 198.19.254.0/24 synthetic test bus leaves ALL of Clash's default 198.18.0.0/16 Fake-IP pool routable!
    assert_eq!(VspSyntheticFirewallPolicy::INPROC_OVERLAY_V4_PREFIX, [198, 19, 254]);
    let clash_default_hi = IpAddr::V4(Ipv4Addr::new(198, 18, 254, 1));
    assert!(
        VspSyntheticFirewallPolicy::is_fake_ip_tun_allowed(clash_default_hi)
            && !VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(clash_default_hi),
        "198.18.254.1 inside Clash default 198.18.0.1/16 must remain routable as Fake-IP TUN"
    );
    let upper_bus = IpAddr::V4(Ipv4Addr::new(198, 19, 254, 1));
    assert!(VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(upper_bus));
}

#[test]
fn test_r18_p1_dns_domestic_only_and_strict_qname_qtype_echo() {
    // Physical bare UDP/53 list MUST NOT include overseas 1.1.1.1 or 8.8.8.8 (prevents sub-5ms poisoned race)
    for srv in VspTraversalPolicy::CLEAN_PUBLIC_DNS_SERVERS {
        assert!(
            !srv.starts_with("1.1.1.1:") && !srv.starts_with("8.8.8.8:"),
            "overseas bare UDP/53 resolver {} forbidden on mainland physical NICs",
            srv
        );
    }

    // Build a syntactically valid DNS response for "evil.example.com" with tx_id=0x4242 and verify
    // that strict Question echo verification rejects it when we queried "stun.VibePollo.org"!
    let mut forged = encode_rfc1035_dns_query(0x4242, "evil.example.com", 1).unwrap();
    forged[2] = 0x81; // QR=1, RD=1
    forged[3] = 0x80; // RA=1, RCODE=0
    forged[6..8].copy_from_slice(&1u16.to_be_bytes()); // ANCOUNT = 1
    // Append compressed RR pointing to 0xC00C, TYPE=A(1), CLASS=IN(1), TTL=60, RDLEN=4, IP=93.184.216.34
    forged.extend_from_slice(&[0xC0, 0x0C, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34]);

    assert!(
        parse_rfc1035_dns_response_for_query(&forged, 0x4242, Some("stun.vibepollo.org"), Some(1)).is_err(),
        "mismatched QNAME echo MUST be rejected"
    );
    assert!(
        parse_rfc1035_dns_response_for_query(&forged, 0x4242, Some("EVIL.Example.COM."), Some(28)).is_err(),
        "mismatched QTYPE (AAAA vs A) echo MUST be rejected"
    );
    let ok_ips =
        parse_rfc1035_dns_response_for_query(&forged, 0x4242, Some("EVIL.Example.COM."), Some(1))
            .expect("case-insensitive 0x20 QNAME + matching QTYPE=A + QCLASS=IN must succeed");
    assert_eq!(ok_ips, vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]);
}

#[test]
fn test_r18_p1_stun_bare_20b_scanner_drop_zero_amp_and_hmac_vp01() {
    let limiter = StunRateLimiter::new(200);
    let filter = PrflxProbeFilter::new();
    let host_id = VibeIdentity::generate("r18-host").unwrap();
    filter.arm_host_identity(host_id.ed25519_pubkey, 1, true);

    let tx_id = [0x11u8; 12];
    let peer_v6: SocketAddr = "[240e:3a1:1234::9]:54321".parse().unwrap();
    let mut bare_20b = [0u8; 48];
    let bare_len = encode_stun_binding_request_stack(&tx_id, None, &mut bare_20b);
    assert_eq!(bare_len, 20);

    let mut out_resp = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    // 1. Bare 20B STUN scan on 47999/udp -> dropped (Some(None), 0 bytes sent, 0.0x amplification)
    assert_eq!(
        try_handle_inbound_stun_packet(&bare_20b[..20], peer_v6, &limiter, &filter, &mut out_resp),
        Some(None)
    );

    // 2. Forged VP01 token -> dropped
    let mut req_76b = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let forged_len = encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token: 0xDEAD_BEEF_CAFE_0001,
            role: 0,
            flags: 1,
            wave_seq: 3,
        },
        &mut req_76b,
    );
    assert_eq!(forged_len, 76);
    assert_eq!(
        try_handle_inbound_stun_packet(&req_76b, peer_v6, &limiter, &filter, &mut out_resp),
        Some(None)
    );

    // 3. Offline 0-RTT HMAC-SHA256 token in slot-1 (clock skew tolerance) -> accepted with <= 1.00x amplification!
    let valid_token =
        derive_prflx_punch_token(&host_id.ed25519_pubkey, current_vp01_time_slot().saturating_sub(1));
    let valid_len = encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token: valid_token,
            role: 0,
            flags: 1,
            wave_seq: 7,
        },
        &mut req_76b,
    );
    let resp_len = try_handle_inbound_stun_packet(&req_76b[..valid_len], peer_v6, &limiter, &filter, &mut out_resp)
        .flatten()
        .expect("HMAC-authenticated 76B VP01 probe must succeed");
    assert!(
        resp_len <= valid_len,
        "strict <= 1.00x zero-amplification violated: resp {} > req {}",
        resp_len,
        valid_len
    );
}

#[test]
fn test_r18_p1_unified_tw_seq_audio_video_reorder_tolerant_tracker() {
    let mut tracker = TwSeqArrivalTracker::new();
    // Interleave 0x01 video shards and 0x02 audio frames with minor 4-packet UDP reordering (no real loss):
    // True emitted sequence: 100(V), 101(A), 102(V), 103(V), 104(A), 105(V), 106(V), 107(A), 108(V)
    // Arrival order on wire: 100, 103, 101, 102, 105, 104, 106, 108, 107
    for (idx, seq) in [100u32, 103, 101, 102, 105, 104, 106, 108, 107].into_iter().enumerate() {
        let send_us = (seq as u64) * 1_000;
        let recv_us = 10_000 + (idx as u64) * 1_000;
        tracker.record_arrival(seq, send_us, recv_us, if seq % 3 == 1 { 120 } else { 1144 });
    }
    let (recv_cnt, lost_cnt, samples) = tracker.drain_window_snapshot(48);
    assert_eq!(recv_cnt, 9);
    assert_eq!(lost_cnt, 0, "interleaved audio/video + 4-pkt reordering must report 0 lost packets");
    assert_eq!(samples.len(), 9);

    // Now drop packet 110 and advance past the 8-packet reorder horizon (111..=120):
    tracker.record_arrival(109, 109_000, 20_000, 1144);
    for seq in 111u32..=120u32 {
        tracker.record_arrival(seq, (seq as u64) * 1_000, 20_000 + (seq as u64) * 500, 1144);
    }
    let (recv2, lost2, _) = tracker.drain_window_snapshot(48);
    assert_eq!(recv2, 11);
    assert_eq!(lost2, 1, "genuine drop at tw_seq=110 beyond 8-pkt horizon must report exact 1 loss");
}

#[tokio::test]
async fn test_r18_p1_passive_viewer_sub_rtt_post_migration_unclamp() {
    let srv_id = VibeIdentity::generate("r18-srv").unwrap();
    let cli_id = VibeIdentity::generate("r18-cli").unwrap();
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        srv_id.clone(),
        crate::tests_v12::v12_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = Arc::new(
        VibeQuicClient::connect_pinned(
            server.local_addr(),
            &cli_id,
            srv_id.ed25519_pubkey,
        )
        .await
        .unwrap(),
    );
    let mut sreq = StartSessionRequest::default();
    sreq.app_id = 1;
    sreq.width = 1920;
    sreq.height = 1080;
    sreq.fps_x100 = 6000;
    sreq.codec = 2;
    sreq.target_max_bitrate_kbps = 60_000;
    sreq.min_floor_bitrate_kbps = 4_000;
    let sresp = client.start_session(&sreq).await.unwrap();
    assert!(sresp.accepted);

    // Emit passive downlink Track-B video + 0x02 audio WITHOUT any client mouse/keyboard/mic uplink
    let dummy_slice = vec![0x42u8; 2_400];
    server
        .send_video_frame_packetized(0, 1, 0x01, true, None, 1, None, &[], &[&dummy_slice])
        .unwrap();
    server.send_audio_frame(0x03, &[0xAAu8; 80]).unwrap();
    tokio::time::sleep(Duration::from_millis(15)).await;

    // Trigger client physical socket migration while remaining 100% passive (zero manual send_transport_feedback!)
    let _ = client.notify_path_handover(1).unwrap();
    for fid in 2..=5u32 {
        tokio::time::sleep(Duration::from_millis(12)).await;
        let _ = server.send_video_frame_packetized(0, fid, 0, false, Some(0), 0, None, &[], &[&dummy_slice]);
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    let _ = server.send_video_frame_packetized(0, 6, 0, false, Some(0), 0, None, &[], &[&dummy_slice]);

    assert!(
        !server.state.pacing_handle.is_migration_clamp_active(),
        "passive watch-only viewer MUST unclamp 18 Mbps automatically via PATH_RESPONSE + auto 0x04 heartbeat!"
    );

    client.close();
    server.shutdown();
}

#[test]
fn test_r19_vp01_paired_secret_blocks_public_host_pubkey_harvester() {
    use crate::crypto_pair::{VibeIdentity, derive_exporter_pair_punch_secret};

    let host_id = VibeIdentity::generate("vsp-r19-host").unwrap();
    let cli_id = VibeIdentity::generate("vsp-r19-client").unwrap();
    let attacker_id = VibeIdentity::generate("vsp-r19-attacker").unwrap();

    // 1. Commutative Curve25519 cofactor-cleared static ECDH equality:
    let cli_sec = cli_id
        .derive_static_pair_punch_secret(&host_id.ed25519_pubkey)
        .expect("client static DH secret");
    let srv_sec = host_id
        .derive_static_pair_punch_secret(&cli_id.ed25519_pubkey)
        .expect("server static DH secret");
    assert_eq!(cli_sec, srv_sec, "client and server static DH pair_punch_secret must match 1:1");
    let atk_sec = attacker_id
        .derive_static_pair_punch_secret(&host_id.ed25519_pubkey)
        .unwrap();
    assert_ne!(atk_sec, srv_sec);

    let exporter_sec = derive_exporter_pair_punch_secret(&[0x42u8; 32]);
    assert_ne!(exporter_sec, [0u8; 32]);

    // 2. Provisioned host with pairing window CLOSED must DROP public PK_host-derived VP01 probes:
    let filter = PrflxProbeFilter::new();
    filter.arm_host_identity(host_id.ed25519_pubkey, 1, false);
    filter.register_paired_secret(cli_id.ed25519_pubkey, srv_sec);
    filter.set_pairing_window_open(false);

    let limiter = StunRateLimiter::new(200);
    let peer: SocketAddr = "203.0.113.88:54321".parse().unwrap();
    let tx_id = [0x77u8; 12];
    let slot = current_vp01_time_slot();
    let mut out_resp = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];

    // Public PK_host token harvested from TLS Certificate -> MUST BE DROPPED (`Some(None)`)!
    let public_pk_tok = derive_prflx_punch_token(&host_id.ed25519_pubkey, slot);
    let mut req_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let req_len = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token: public_pk_tok,
            role: 0,
            flags: 1,
            wave_seq: 1,
        },
        &mut req_buf,
    );
    assert_eq!(
        try_handle_inbound_stun_packet(&req_buf[..req_len], peer, &limiter, &filter, &mut out_resp),
        Some(None),
        "Provisioned host with closed pairing window MUST reject public PK_host-derived VP01 token!"
    );

    // Paired client's secret `pair_punch_secret` token -> ACCEPTED (`64 B` IPv4 <= `76 B`)!
    let paired_tok = derive_prflx_punch_token(&cli_sec, slot);
    let paired_len = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token: paired_tok,
            role: 0,
            flags: 1,
            wave_seq: 2,
        },
        &mut req_buf,
    );
    let resp_len = try_handle_inbound_stun_packet(
        &req_buf[..paired_len],
        peer,
        &limiter,
        &filter,
        &mut out_resp,
    )
    .flatten()
    .expect("Paired secret VP01 token must succeed in steady state");
    assert_eq!(resp_len, 64, "IPv4 VP01 response with 4B SOFTWARE(0) + 20B VP01 + 8B CRC must be 64B");

    // Temporarily opening pairing window enables public PK_host token, and closing disables it again:
    filter.set_pairing_window_open(true);
    let _ = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
        &tx_id,
        PrflxProbePayload {
            punch_token: public_pk_tok,
            role: 0,
            flags: 1,
            wave_seq: 3,
        },
        &mut req_buf,
    );
    assert!(
        try_handle_inbound_stun_packet(&req_buf[..req_len], peer, &limiter, &filter, &mut out_resp)
            .flatten()
            .is_some(),
        "Active pairing window must temporarily accept PK_host-derived VP01 token"
    );
    filter.set_pairing_window_open(false);
    assert_eq!(
        try_handle_inbound_stun_packet(&req_buf[..req_len], peer, &limiter, &filter, &mut out_resp),
        Some(None),
    );
}

#[test]
fn test_r18_tw_arrival_tracker_exact_8pkt_reorder_and_large_jump_accounting() {
    // 1. Exact 8-packet reorder (back == REORDER_HORIZON_PACKETS == 8) heals without false loss.
    let mut t = TwSeqArrivalTracker::new();
    t.record_arrival(100, 100_000, 100_000, 1144);
    for seq in 102u32..=109u32 {
        t.record_arrival(seq, seq as u64 * 1_000, seq as u64 * 1_000, 1144);
    }
    t.record_arrival(101, 101_000, 110_000, 1144); // back = 109 - 101 == 8
    let (recv, lost, _) = t.drain_window_snapshot(48);
    assert_eq!((recv, lost), (10, 0), "exact 8-packet reorder must heal to 0 loss");

    // 2. Large jump (delta >= 128) immediately after startup must not charge pre-startup slots.
    let mut t_start = TwSeqArrivalTracker::new();
    t_start.record_arrival(50, 50_000, 50_000, 1144);
    t_start.record_arrival(50 + 128, 178_000, 178_000, 1144);
    // 127 missing slots (51..=177): 120 matured + 7 still inside reorder horizon.
    let (r_start, l_start, _) = t_start.drain_window_snapshot(48);
    assert_eq!((r_start, l_start), (2, 120));

    // 3. Large jump (delta >= 128) in steady state after matured losses were already drained
    //    must not double-count previously drained holes.
    let mut t_steady = TwSeqArrivalTracker::new();
    for seq in (100u32..=130u32).filter(|&s| s != 105 && s != 110) {
        t_steady.record_arrival(seq, seq as u64 * 1_000, seq as u64 * 1_000, 1144);
    }
    let (_, first_lost, _) = t_steady.drain_window_snapshot(48);
    assert_eq!(first_lost, 2);
    // Jump by 128 from 130 -> 258: only the 120 newly matured gaps (131..=250) should be counted.
    t_steady.record_arrival(258, 258_000, 258_000, 1144);
    let (r_jump, l_jump, _) = t_steady.drain_window_snapshot(48);
    assert_eq!((r_jump, l_jump), (1, 120));
}

#[test]
fn test_r18_post_migration_confirmation_resets_tracker_and_preserves_gcc_ramp() {
    use crate::client_rx::take_post_migration_confirmation_feedback;
    use crate::gcc::{LossRecoveryAction, VibeGccController};
    use crate::protocol::TransportFeedbackPacket;
    use crate::reassembler::VideoFrameReassembler;
    use std::sync::atomic::{AtomicU32, Ordering};

    let fb_seq = AtomicU32::new(10);
    let mut reasm = VideoFrameReassembler::new();
    let mut tw = TwSeqArrivalTracker::new();

    // No media observed yet -> no confirmation packet emitted.
    assert!(
        take_post_migration_confirmation_feedback(&reasm, &mut tw, || {
            fb_seq.fetch_add(1, Ordering::AcqRel)
        })
        .is_none()
    );

    // Record authoritative LTR state on track 0 and pre-migration media with heavy packet loss.
    reasm.mark_ltr_slot_decoded(0, 1);
    for seq in [100u32, 101, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124] {
        tw.record_arrival(seq, seq as u64 * 1_000, seq as u64 * 1_000, 1144);
    }
    // Simulate client_handover::notify_path_handover having already called reset_media_stats().
    tw.reset_media_stats();

    let confirm_fb = take_post_migration_confirmation_feedback(&reasm, &mut tw, || {
        fb_seq.fetch_add(1, Ordering::AcqRel)
    })
    .expect("must emit immediate 0x04 confirmation when media arrived before migration");

    assert_eq!(confirm_fb.received_packets_window, 0);
    assert_eq!(confirm_fb.lost_packets_window, 0);
    assert!(confirm_fb.samples.is_empty());
    assert!(confirm_fb.is_authoritative_ltr_state());
    assert_eq!(confirm_fb.valid_ltr_slots_low2(), 0b10);

    // Tracker must be completely clean after reset (no lingering pre-migration gaps or samples).
    assert!(!tw.has_observed_media());
    assert_eq!(tw.drain_window_snapshot(48), (0, 0, vec![]));

    // Feed confirmation into GCC after migration clamp: must clear awaiting_post_migration_fb
    // without inflating loss or killing handover bitrate recovery!
    let mut gcc = VibeGccController::new(100_000, 1_500, 60_000, 0);
    gcc.on_path_changed(None);
    gcc.enter_transient_handover_clamp(18_000);
    gcc.set_migration_path_validated(true);
    let after_confirm = gcc.apply_feedback_at(&confirm_fb, None, 100_000);
    assert_eq!(after_confirm.recommended_encoder_bitrate_kbps, 18_000);

    // Subsequent clean post-migration feedback must immediately ramp above the 18 Mbps clamp.
    let clean_fb = TransportFeedbackPacket {
        feedback_seq: fb_seq.fetch_add(1, Ordering::AcqRel),
        received_packets_window: 200,
        lost_packets_window: 0,
        ..Default::default()
    };
    let after_ramp = gcc.apply_feedback_at(&clean_fb, None, 150_000);
    assert!(
        after_ramp.recommended_encoder_bitrate_kbps > 30_000,
        "zero-loss confirmation must not block post-migration ramp, got {} kbps",
        after_ramp.recommended_encoder_bitrate_kbps
    );
    assert_eq!(after_ramp.recovery_action, LossRecoveryAction::None);
}
