//! Round 4 Deterministic `5,000`-Step `Sans-I/O` Virtual-Clock Multi-Fault Network Simulator
//! & Live Single-Port `47999/udp` STUN Mux / `-409` Self-Loopback / Privacy Curtain / Direct-First
//! Zero-Relay Verification Suite (`< 650` lines).

use std::collections::HashSet;
use std::ffi::CString;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use crate::congestion::SharedGccPacingHandle;
use crate::crypto_pair::{VibeIdentity, hex_decode_32, hex_encode};
use crate::gcc::{BandwidthUsageState, VibeGccController};
use crate::nat_candidates::{CandidateKind, DirectCandidate, sanitize_peer_lan_candidates};
use crate::nat_classify::{
    NatMappingBehavior, NatStunSample, classify_nat_samples, predict_stride_target_ports,
    try_short_circuit_two_samples,
};
use crate::nat_punch::{
    DirectRaceCoordinator, DirectRaceError, PunchWaveConfig, generate_ephemeral_biased_ports,
};
use crate::net_policy::{
    ProbePlan, VspEpochRingPolicy, VspMigrationPolicy, VspScreamPacingPolicy,
    VspSyntheticFirewallPolicy, VspTraversalPolicy,
};
use crate::phys_net::{encode_rfc1035_dns_query, is_fake_ip_range, parse_rfc1035_dns_response};
use crate::portmap_gateway::{
    PortMapProtocol, encode_nat_pmp_udp_request, encode_pcp_v2_map_request,
    is_globally_routable_wan_ipv4, parse_nat_pmp_ext_addr_response, parse_nat_pmp_udp_map_response,
    parse_pcp_v2_map_response,
};
use crate::protocol::{CONNECT_ERR_SELF_LOOPBACK, PacketArrivalSample, TransportFeedbackPacket};
use crate::stun_mux::{
    PrflxProbeFilter, PrflxProbePayload, StunRateLimiter, encode_stun_binding_request_stack,
    parse_stun_binding_response, probe_stun_binding_sync, try_handle_inbound_stun_packet,
};
use crate::{
    vibe_client_close, vibe_client_connect_and_launch, vibe_client_set_privacy_curtain,
    vibe_free_string, vibe_identity_destroy, vibe_identity_generate,
    vibe_probe_direct_stun_endpoint, vibe_server_active_client_ed25519_hex,
    vibe_server_authorize_ed25519, vibe_server_pop_privacy_curtain_event, vibe_server_start,
    vibe_server_stop,
};

#[inline]
fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Deterministic `5,000`-step `Sans-I/O` virtual-clock simulation exercising all 10 Round 4
/// network traversal, STUN demux, NAT stride/hole-punch, CGNAT port-map, Fake-IP DNS bypass,
/// zero-relay `DirectRaceCoordinator`, `SCReAMv2` pacing/ECN-CE fast-drain, and cross-half-ring
/// epoch migration invariants with zero real wall-clock sleeps!
#[test]
fn test_round4_deterministic_5000_step_sans_io_multi_fault_simulation() {
    let mut rng = 0x5653_5031_2026_1218u64;
    let mut virtual_clock_ms = 1_000u64;

    let stun_limiter = StunRateLimiter::new(VspTraversalPolicy::STUN_SERVER_RATE_LIMIT_PPS);
    let prflx_filter = PrflxProbeFilter::new();
    prflx_filter.arm_token(0xCAFE_BABE_1234_5678, 1);

    let race_coord = DirectRaceCoordinator::new();
    let peer_ed = [0x42u8; 32];
    let mut gcc = VibeGccController::new(60_000, 3_000, 12_000, 0);
    let pacing = SharedGccPacingHandle::new(45_000);

    let mut stun_req_buf = [0u8; 48];
    let mut stun_resp_buf = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let mut fb_seq = 1u32;
    let mut tw_seq = 1u32;
    let mut quic_sent_pkts = 100u64;
    let mut quic_lost_pkts = 0u64;
    let mut quic_ce_events = 0u64;
    let mut cur_epoch = 1u8;

    for step in 0..5_000u64 {
        virtual_clock_ms += 5; // 5,000 steps * 5 ms = 25.0s virtual timeline
        let virtual_us = virtual_clock_ms * 1_000;
        let r = xorshift64(&mut rng);

        // 1. Single-port 47999/udp RFC 5389 STUN demux + 200 pps flood limiter + QUIC non-interference
        if step % 5 == 0 {
            let mut tx_id = [0u8; 12];
            tx_id[0..8].copy_from_slice(&step.to_be_bytes());
            tx_id[8..12].copy_from_slice(&(r as u32).to_be_bytes());
            let is_v6 = (step & 1) == 1;
            let peer_sa = if is_v6 {
                SocketAddr::new(
                    IpAddr::V6(Ipv6Addr::new(0x240e, 0x3b7, 0x3240, 1, 0, 0, 0, (step as u16) | 1)),
                    49152 + ((step as u16) % 10000),
                )
            } else {
                SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(221, 226, ((step >> 8) as u8) | 1, (step as u8) | 1)),
                    49152 + ((step as u16) % 10000),
                )
            };
            let prflx_opt = (step % 15 == 0).then_some(PrflxProbePayload {
                punch_token: 0xCAFE_BABE_1234_5678,
                role: 0,
                flags: 1,
                wave_seq: (step % 8) as u16,
            });
            let req_len = encode_stun_binding_request_stack(&tx_id, prflx_opt, &mut stun_req_buf);
            assert_eq!(req_len, if prflx_opt.is_some() { 40 } else { 20 });

            let fake_quic = [0x43u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20];
            assert!(
                try_handle_inbound_stun_packet(
                    &fake_quic,
                    peer_sa,
                    &stun_limiter,
                    &prflx_filter,
                    &mut stun_resp_buf
                )
                .is_none()
            );

            assert!(stun_limiter.allow_at_ms(virtual_clock_ms));
            let resp_len = crate::stun_mux::encode_stun_binding_response_stack(
                &tx_id,
                peer_sa,
                prflx_filter.evaluate_echo(prflx_opt),
                &mut stun_resp_buf,
            );
            if prflx_opt.is_none() {
                assert_eq!(resp_len, if is_v6 { 56 } else { 44 });
            }
            let (decoded_sa, decoded_echo) =
                parse_stun_binding_response(&stun_resp_buf[..resp_len], &tx_id)
                    .expect("RFC 5389 XOR-MAPPED + IEEE CRC-32 FINGERPRINT must validate");
            assert_eq!(decoded_sa, peer_sa);
            assert_eq!(decoded_echo.is_some(), prflx_opt.is_some());

            let bad_req_len = encode_stun_binding_request_stack(
                &tx_id,
                Some(PrflxProbePayload {
                    punch_token: 0xDEAD_BEEF,
                    role: 0,
                    flags: 0,
                    wave_seq: 0,
                }),
                &mut stun_req_buf,
            );
            assert_eq!(
                try_handle_inbound_stun_packet(
                    &stun_req_buf[..bad_req_len],
                    peer_sa,
                    &stun_limiter,
                    &prflx_filter,
                    &mut stun_resp_buf
                ),
                Some(None)
            );
        }

        // 2. Burst flood test at step 500: verify token bucket strictly caps STUN replies at <= 200 pps
        if step == 500 {
            let flood_limiter = StunRateLimiter::new(200);
            let mut accepted = 0usize;
            for _ in 0..500 {
                if flood_limiter.allow_at_ms(virtual_clock_ms) {
                    accepted += 1;
                }
            }
            assert_eq!(accepted, 200, "STUN flood limiter must hard-cap burst at 200 pps");
        }

        // 3. 6-Tier NAT classifier: 2-sample Cone short-circuit + loss-tolerant stride + ±1 jitter
        if step % 50 == 1 {
            let local_sa: SocketAddr = "192.168.1.20:51200".parse().unwrap();
            let s0 = NatStunSample {
                probe_idx: 0,
                local_addr: local_sa,
                server_addr: "203.0.113.10:3478".parse().unwrap(),
                mapped_addr: "58.213.44.9:60010".parse().unwrap(),
            };
            let s1_cone = NatStunSample {
                probe_idx: 1,
                local_addr: local_sa,
                server_addr: "198.51.100.20:3478".parse().unwrap(),
                mapped_addr: "58.213.44.9:60010".parse().unwrap(),
            };
            assert_eq!(
                try_short_circuit_two_samples(&s0, &s1_cone),
                Some(NatMappingBehavior::EndpointIndependentCone)
            );

            let s2_lost_mid = NatStunSample {
                probe_idx: 2,
                local_addr: local_sa,
                server_addr: "198.51.100.21:3478".parse().unwrap(),
                mapped_addr: "58.213.44.9:60014".parse().unwrap(),
            };
            let beh = classify_nat_samples(&[s0, s2_lost_mid]);
            assert_eq!(beh, NatMappingBehavior::SymmetricLinearInc { stride: 2 });
            let predicted = predict_stride_target_ports(60014, beh, 4);
            for expected_p in [60015u16, 60016, 60017, 60019] {
                assert!(predicted.contains(&expected_p));
            }
        }

        // 4. Candidate sanitizer: strip different-WAN RFC 1918 collisions vs keep <= 2 same-WAN cross-VLAN
        if step % 80 == 2 {
            let local_subnets = [(Ipv4Addr::new(192, 168, 10, 0), 24)];
            let raw_cands: [SocketAddr; 5] = [
                "192.168.10.55:47999".parse().unwrap(),
                "10.20.30.40:47999".parse().unwrap(),
                "10.20.31.41:47999".parse().unwrap(),
                "172.16.9.9:47999".parse().unwrap(),
                "100.64.12.34:47999".parse().unwrap(),
            ];
            let diff_wan = sanitize_peer_lan_candidates(
                &local_subnets,
                &[],
                Some(IpAddr::V4(Ipv4Addr::new(58, 213, 1, 1))),
                Some(IpAddr::V4(Ipv4Addr::new(114, 222, 9, 9))),
                &raw_cands,
            );
            assert_eq!(diff_wan.len(), 1);
            assert_eq!(diff_wan[0].kind, CandidateKind::LanDirect);

            let with_overlay = sanitize_peer_lan_candidates(
                &local_subnets,
                &[(Ipv4Addr::new(100, 64, 0, 1), 10)],
                Some(IpAddr::V4(Ipv4Addr::new(58, 213, 1, 1))),
                Some(IpAddr::V4(Ipv4Addr::new(114, 222, 9, 9))),
                &raw_cands,
            );
            assert_eq!(with_overlay.len(), 2);
            assert_eq!(with_overlay[0].kind, CandidateKind::LanDirect);
            assert_eq!(with_overlay[1].kind, CandidateKind::OverlayDirect);
            assert_eq!(with_overlay[1].route_cost, 0);

            let same_wan = sanitize_peer_lan_candidates(
                &local_subnets,
                &[],
                Some(IpAddr::V4(Ipv4Addr::new(58, 213, 1, 1))),
                Some(IpAddr::V4(Ipv4Addr::new(58, 213, 1, 1))),
                &raw_cands,
            );
            assert_eq!(same_wan.len(), 3);
            assert_eq!(
                same_wan
                    .iter()
                    .filter(|c| c.kind == CandidateKind::SameWanCrossVlan
                        && c.probe_budget_ms == 45)
                    .count(),
                2
            );
        }

        // 5. Gateway Port-Mapper wire codec + strict RFC 6598 CGNAT (100.64.0.0/10) rejection
        if step % 100 == 3 {
            assert!(!is_globally_routable_wan_ipv4(Ipv4Addr::new(100, 64, 0, 1)));
            assert!(!is_globally_routable_wan_ipv4(Ipv4Addr::new(100, 127, 255, 254)));
            assert!(!is_globally_routable_wan_ipv4(Ipv4Addr::new(198, 18, 0, 10)));
            assert!(is_globally_routable_wan_ipv4(Ipv4Addr::new(58, 213, 44, 9)));

            let pmp_req = encode_nat_pmp_udp_request(47999, 47999, 3600);
            assert_eq!(pmp_req.len(), 12);
            let cgnat_pmp_resp = [0, 128, 0, 0, 0, 0, 1, 0, 100, 77, 12, 5];
            assert!(parse_nat_pmp_ext_addr_response(&cgnat_pmp_resp).is_none());
            let pub_pmp_resp = [0, 128, 0, 0, 0, 0, 1, 0, 58, 213, 44, 9];
            assert_eq!(
                parse_nat_pmp_ext_addr_response(&pub_pmp_resp),
                Some(Ipv4Addr::new(58, 213, 44, 9))
            );
            let map_resp = [0, 129, 0, 0, 0, 0, 1, 0, 0xBB, 0x7F, 0xBB, 0x7F, 0, 0, 0x0E, 0x10];
            assert_eq!(parse_nat_pmp_udp_map_response(&map_resp, 47999), Some((47999, 3600)));

            let nonce = [0xA5u8; 12];
            let pcp_req = encode_pcp_v2_map_request(
                Ipv4Addr::new(192, 168, 1, 20),
                47999,
                47999,
                3600,
                &nonce,
            );
            assert_eq!(pcp_req.len(), 60);
            let mut pcp_resp = pcp_req;
            pcp_resp[1] = 0x81;
            pcp_resp[3] = 0;
            pcp_resp[56..60].copy_from_slice(&[100, 88, 1, 2]);
            assert!(parse_pcp_v2_map_response(&pcp_resp, &nonce, 47999).is_none());
            pcp_resp[56..60].copy_from_slice(&[58, 213, 44, 9]);
            let mapped = parse_pcp_v2_map_response(&pcp_resp, &nonce, 47999).unwrap();
            assert_eq!(mapped.protocol, PortMapProtocol::PcpV2Rfc6887);
            assert_eq!(
                mapped.external_addr,
                SocketAddrV4::new(Ipv4Addr::new(58, 213, 44, 9), 47999)
            );
        }

        // 6. Clean-room RFC 1035 DNS compression-pointer decoder + 198.18.0.0/15 Fake-IP filter
        if step % 125 == 4 {
            let q = encode_rfc1035_dns_query(0x4799, "host.vibe.example", 1).unwrap();
            let mut resp = q.clone();
            resp[2] = 0x81;
            resp[3] = 0x80;
            resp[6..8].copy_from_slice(&2u16.to_be_bytes());
            resp.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 198, 18, 0, 42]);
            resp.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 58, 213, 44, 9]);
            let ips = parse_rfc1035_dns_response(&resp, 0x4799).unwrap();
            assert_eq!(ips, vec![IpAddr::V4(Ipv4Addr::new(58, 213, 44, 9))]);
            assert!(is_fake_ip_range(IpAddr::V4(Ipv4Addr::new(198, 19, 1, 2))));
            assert!(VspSyntheticFirewallPolicy::is_fake_ip_tun_allowed(IpAddr::V4(
                Ipv4Addr::new(198, 18, 12, 34)
            )));
            assert!(VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(IpAddr::V4(
                Ipv4Addr::new(198, 19, 254, 1)
            )));
        }

        // 7. Strict Zero-Relay DirectRaceCoordinator + CachedDirectRouteHint + 70% ephemeral port bias
        if step % 100 == 5 {
            let relay_cand = DirectCandidate {
                addr: "47.100.1.2:47999".parse().unwrap(),
                kind: CandidateKind::MeteredRelayFallback,
                route_cost: 2,
                probe_budget_ms: 220,
            };
            let wan_cand = DirectCandidate {
                addr: "58.213.44.9:47999".parse().unwrap(),
                kind: CandidateKind::MappedGatewayWan,
                route_cost: 0,
                probe_budget_ms: 220,
            };
            let p2p_cand = DirectCandidate {
                addr: "58.213.44.9:53120".parse().unwrap(),
                kind: CandidateKind::P2pHolePunch,
                route_cost: 1,
                probe_budget_ms: 220,
            };
            assert!(!race_coord.route_cache.record_direct_winner(
                peer_ed,
                relay_cand,
                15_000,
                virtual_clock_ms
            ));
            assert!(race_coord.route_cache.record_direct_winner(
                peer_ed,
                p2p_cand,
                12_000,
                virtual_clock_ms
            ));
            let plan = race_coord.build_zero_relay_race_plan(
                &peer_ed,
                &[relay_cand, wan_cand, p2p_cand],
            );
            assert_eq!(plan.len(), 2, "Relay candidate must NEVER enter DirectRaceCoordinator");
            assert!(plan.iter().all(DirectCandidate::is_zero_relay));
            assert_eq!(plan[0].kind, CandidateKind::CachedDirectHint);
            assert_eq!(plan[0].addr, p2p_cand.addr);
            assert_eq!(
                DirectRaceCoordinator::evaluate_post_race_relay_gate(Some(&plan[0]), true),
                Ok(false)
            );
            assert_eq!(
                DirectRaceCoordinator::evaluate_post_race_relay_gate(None, false),
                Err(DirectRaceError::RelayBlockedByDirectFirstPolicy)
            );
            assert_eq!(
                DirectRaceCoordinator::evaluate_post_race_relay_gate(None, true),
                Ok(true)
            );
        }

        if step == 1_000 {
            let ports = generate_ephemeral_biased_ports(Some(54_000), 1_000, rng);
            assert_eq!(ports.len(), 1_000);
            let unique: HashSet<u16> = ports.iter().copied().collect();
            assert_eq!(unique.len(), 1_000, "Generated punch ports must be 100% deduplicated");
            let in_high_band = ports
                .iter()
                .filter(|p| VspTraversalPolicy::IANA_HIGH_EPHEMERAL_RANGE.contains(p))
                .count();
            assert_eq!(in_high_band, 700, "Exactly 70% must concentrate in 49152..=65535");
            assert_eq!(PunchWaveConfig::for_platform(true, 1).max_socket_pool(), 32);
            assert_eq!(PunchWaveConfig::for_platform(false, 1).max_socket_pool(), 64);
        }

        // 8. SCReAMv2 Pacing Slack (1.35x -> 1.10x), ECN-CE 0.85x / Loss+Overuse 0.70x, & RAT Handover
        if step % 10 == 0 {
            fb_seq = fb_seq.wrapping_add(1);
            let is_handover_step = step == 1_500 || step == 3_200;
            let is_ecn_step = step == 2_000;
            let is_loss_overuse_step = step == 2_500;

            if is_handover_step {
                let plan = ProbePlan::select(5_000, true, false, Duration::from_millis(4));
                assert_eq!(plan.probe_payload_bytes, 376);
                assert!(3 * (plan.probe_payload_bytes + 29) >= 1_200);
                pacing.enter_migration_unvalidated_clamp(4_000);
                gcc.on_path_changed(None);
                gcc.enter_transient_handover_clamp(
                    VspMigrationPolicy::MIGRATION_UNVERIFIED_CLAMP_KBPS as u32,
                );
                gcc.set_migration_path_validated(false);
                assert_eq!(
                    pacing.pacing_burst_slack_x100(),
                    VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100
                );
                cur_epoch = VspEpochRingPolicy::next_tunnel_epoch(cur_epoch);
                assert!(!VspEpochRingPolicy::is_control_sentinel(cur_epoch));
            } else if is_ecn_step {
                let before = gcc
                    .current_decision(crate::gcc::LossRecoveryAction::None)
                    .recommended_encoder_bitrate_kbps;
                quic_sent_pkts += 20;
                quic_ce_events += 1;
                let dec = gcc.observe_quic_path_stats(
                    22_000,
                    quic_sent_pkts,
                    quic_lost_pkts,
                    quic_ce_events,
                    virtual_us,
                );
                assert_eq!(dec.state, BandwidthUsageState::Overusing);
                assert!(dec.should_drop_pending_non_ref);
                assert_eq!(dec.pacing_burst_slack_x100, 110);
                assert!(dec.recommended_encoder_bitrate_kbps <= (before * 86) / 100);
            } else if is_loss_overuse_step {
                let before = gcc
                    .current_decision(crate::gcc::LossRecoveryAction::None)
                    .recommended_encoder_bitrate_kbps;
                quic_sent_pkts += 20;
                quic_lost_pkts += 2;
                quic_ce_events += 1;
                let dec = gcc.observe_quic_path_stats(
                    85_000,
                    quic_sent_pkts,
                    quic_lost_pkts,
                    quic_ce_events,
                    virtual_us,
                );
                assert_eq!(dec.state, BandwidthUsageState::Overusing);
                assert!(dec.should_drop_pending_non_ref);
                assert!(dec.recommended_encoder_bitrate_kbps <= (before * 71) / 100);
            } else {
                if pacing.is_migration_clamp_active() && (step == 1_520 || step == 3_220) {
                    pacing.note_migration_probe_credit(2_400);
                    gcc.set_migration_path_validated(pacing.is_migration_path_validated());
                }
                quic_sent_pkts += 8;
                let _ = gcc.observe_quic_path_stats(
                    20_000,
                    quic_sent_pkts,
                    quic_lost_pkts,
                    quic_ce_events,
                    virtual_us,
                );
                let samples = vec![
                    PacketArrivalSample {
                        tw_seq,
                        send_ts_us: virtual_us.saturating_sub(24_000),
                        recv_ts_us: virtual_us.saturating_sub(4_000),
                        wire_bytes: 1_200,
                    },
                    PacketArrivalSample {
                        tw_seq: tw_seq + 1,
                        send_ts_us: virtual_us.saturating_sub(20_000),
                        recv_ts_us: virtual_us,
                        wire_bytes: 1_200,
                    },
                ];
                tw_seq += 2;
                let fb = TransportFeedbackPacket {
                    feedback_seq: fb_seq,
                    received_packets_window: 24,
                    lost_packets_window: 0,
                    decoder_pending_frames: 0,
                    track_id: 0,
                    ltr_control_byte: 0,
                    avg_decode_time_us: 2_500,
                    last_acked_ltr_frame_id: 0,
                    last_decoded_frame_id: step as u32,
                    samples,
                    extra_track_blocks: Vec::new(),
                };
                if pacing.is_migration_clamp_active()
                    && gcc.is_fresh_post_migration_feedback(fb.feedback_seq)
                {
                    pacing.note_post_migration_feedback_confirmed();
                }
                let dec = gcc.on_transport_feedback(&fb, Some(20_000));
                pacing.update_recommended_kbps(dec.recommended_encoder_bitrate_kbps);
                pacing.set_pacing_burst_slack_x100(dec.pacing_burst_slack_x100);
                if !pacing.is_migration_clamp_active() && dec.state == BandwidthUsageState::Normal {
                    assert_eq!(
                        dec.pacing_burst_slack_x100,
                        VspScreamPacingPolicy::STEADY_DIRECT_PACING_SLACK_X100
                    );
                }
            }
        }
    }
    assert_eq!(virtual_clock_ms, 26_000);
}

/// Live end-to-end integration test verifying:
/// 1. Multiple consecutive single-port RFC 5389 STUN Binding probes on the live `VibeQuicServer` UDP port
///    WITHOUT disarming `EPOLLET` wakers for subsequent STUN or QUIC mTLS traffic;
/// 2. `-409` (`CONNECT_ERR_SELF_LOOPBACK`) self-loopback rejection when `client_ed25519 == server_ed25519`;
/// 3. `vibe_server_active_client_ed25519_hex`, `NOTICE_SET_PRIVACY_CURTAIN = 7`, and fail-safe `0`
///    curtain auto-dismiss on abrupt disconnect!
#[test]
fn test_round4_live_single_port_stun_self_loopback_and_privacy_curtain_ffi() {
    let srv_cn = CString::new("vsp-r4-host").unwrap();
    let mut srv_pub_ptr = std::ptr::null_mut();
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub_ptr) };
    assert!(srv_id > 0 && !srv_pub_ptr.is_null());
    let srv_pub_cstr = unsafe { std::ffi::CStr::from_ptr(srv_pub_ptr).to_owned() };
    vibe_free_string(srv_pub_ptr);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let mut bound_port: u16 = 0;
    let srv_h = unsafe {
        vibe_server_start(
            bind_c.as_ptr(),
            srv_id,
            srv_cn.as_ptr(),
            &mut bound_port,
        )
    };
    assert!(srv_h > 0 && bound_port > 0);
    crate::tests_v12::simulate_virtual_display(srv_h);
    let srv_addr_str = format!("127.0.0.1:{}", bound_port);
    let srv_addr_c = CString::new(srv_addr_str.clone()).unwrap();

    // Send 3 consecutive STUN Binding probes to prove EPOLLET wakers stay armed across STUN-only batches!
    let stun_res = probe_stun_binding_sync(&srv_addr_str, None, Duration::from_millis(600))
        .expect("Live VibeQuicServer UDP socket must answer RFC 5389 STUN 0x0001 Binding Request #1");
    assert!(stun_res.mapped_addr.ip().is_loopback());
    for probe_round in 0..2 {
        let mut mapped_buf = [0 as std::ffi::c_char; 64];
        let ffi_rtt = unsafe {
            vibe_probe_direct_stun_endpoint(
                srv_addr_c.as_ptr(),
                0,
                600,
                mapped_buf.as_mut_ptr(),
                mapped_buf.len(),
            )
        };
        assert!(
            ffi_rtt >= 1,
            "C-ABI STUN probe #{} must return microsecond RTT >= 1",
            probe_round + 2
        );
    }

    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, srv_pub_cstr.as_ptr(), 0xFF) },
        0
    );
    let mut init_kbps = 0u32;
    let self_rc = unsafe {
        vibe_client_connect_and_launch(
            srv_addr_c.as_ptr(),
            srv_id,
            srv_pub_cstr.as_ptr(),
            1,
            1920,
            1080,
            6000,
            20_000,
            &mut init_kbps,
        )
    };
    assert_eq!(
        self_rc,
        CONNECT_ERR_SELF_LOOPBACK as u64,
        "Self-loopback connect MUST fail closed with -409"
    );
    assert!(crate::take_last_connect_self_loopback_rejected());

    let shared_ident = VibeIdentity::generate("shared-loop-test").unwrap();
    let shared_ed = hex_decode_32(&hex_encode(&shared_ident.ed25519_pubkey)).unwrap();
    let err = crate::ffi_block_on(crate::client::VibeQuicClient::connect_pinned(
        srv_addr_str.parse().unwrap(),
        &shared_ident,
        shared_ed,
    ))
    .err()
    .expect("connect_pinned with identical Ed25519 key must fail");
    assert!(err.contains("409") && err.contains("self-loopback"));

    let cli_cn = CString::new("vsp-r4-client").unwrap();
    let mut cli_pub_ptr = std::ptr::null_mut();
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub_ptr) };
    let cli_pub_str = unsafe {
        std::ffi::CStr::from_ptr(cli_pub_ptr)
            .to_string_lossy()
            .into_owned()
    };
    let cli_pub_c = CString::new(cli_pub_str.clone()).unwrap();
    vibe_free_string(cli_pub_ptr);
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_pub_c.as_ptr(), 0xFF) },
        0
    );

    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            srv_addr_c.as_ptr(),
            cli_id,
            srv_pub_cstr.as_ptr(),
            1,
            1920,
            1080,
            6000,
            25_000,
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0 && cli_h != (CONNECT_ERR_SELF_LOOPBACK as u64));

    let mut hex65 = [0 as std::ffi::c_char; 65];
    let mut graceful = 1u8;
    let active_rc =
        unsafe { vibe_server_active_client_ed25519_hex(srv_h, hex65.as_mut_ptr(), &mut graceful) };
    assert_eq!(active_rc, 1);
    let reported_hex = unsafe { std::ffi::CStr::from_ptr(hex65.as_ptr()).to_string_lossy() };
    assert_eq!(reported_hex, cli_pub_str);

    assert_eq!(vibe_client_set_privacy_curtain(cli_h, true), 0);
    let mut popped_curtain = 99u8;
    for _ in 0..40 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut popped_curtain) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(popped_curtain, 1);

    vibe_client_close(cli_h);
    let mut dismiss_ev = 99u8;
    for _ in 0..60 {
        if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut dismiss_ev) } == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        dismiss_ev, 0,
        "Abrupt client disconnect MUST auto-enqueue fail-safe privacy curtain dismiss (0)"
    );

    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}
