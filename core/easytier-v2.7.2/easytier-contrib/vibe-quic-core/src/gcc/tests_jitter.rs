use super::*;

fn full_rate() -> VibeGccController {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 0);
    gcc.current_bitrate_kbps = 100_000.0;
    gcc.observe_quic_path_stats(5_630, 100, 0, 0, 1_000_000);
    gcc
}

fn sample(gcc: &mut VibeGccController, time: u64, rtt: u64, sent: u64, video: u64) -> u32 {
    gcc.observe_video_path(rtt, sent, 0, 0, time, video)
        .recommended_encoder_bitrate_kbps
}

#[test]
fn a_light_desktop_does_not_collapse_on_a_delay_excursion() {
    // 100 Mbps desktop. Measured RTT and outgoing kbps at one-second
    // intervals. Intervening sample counts are synthetic, not a packet trace.
    let mut gcc = full_rate();
    let mut rates = Vec::new();
    let mut sent = 100;
    let mut time = 1_000_000;
    for (rtt, video, count) in [
        (21_238, 2861, 3),
        (35_687, 4132, 7),
        (21_669, 875, 5),
        (9_876, 269, 6),
        (9_917, 8, 1),
        (9_820, 202, 1),
    ] {
        for n in 1..=count {
            sent += 20;
            let now = time + n * 1_000_000 / count;
            sample(&mut gcc, now, rtt, sent, video);
            if count == 5 {
                // Independent audio / small datagram feedback, no new delay sample.
                gcc.on_peer_feedback(
                    &TransportFeedbackPacket {
                        feedback_seq: n as u32,
                        received_packets_window: 4,
                        ..Default::default()
                    },
                    rtt,
                    now + 500,
                );
            }
        }
        time += 1_000_000;
        rates.push(
            gcc.current_decision(LossRecoveryAction::None)
                .recommended_encoder_bitrate_kbps,
        );
    }
    println!("sparse desktop (kbps): {rates:?}");
    assert!(rates.iter().all(|&r| r >= 85_000 && r <= 100_000));
    assert_eq!(rates[3], 100_000);
}

#[test]
fn same_rtt_observed_by_multiple_writers_does_not_multiply_brakes() {
    for fps in [15_u64, 30, 60, 100, 144, 240] {
        let mut gcc = full_rate();
        let mut sent = 100;
        let mut low = 100_000;
        for i in 1..=fps {
            let t = 1_000_000 + i * 1_000_000 / fps;
            let rtt = if t <= 1_200_000 { 35_000 } else { 8_000 };
            sent += 50;
            for dt in [0, 1, 5] {
                low = low.min(sample(&mut gcc, t + dt, rtt, sent, 85_000));
            }
        }
        let end = gcc
            .current_decision(LossRecoveryAction::None)
            .recommended_encoder_bitrate_kbps;
        println!("200 ms jitter at {fps} fps: low={low}, final={end}");
        assert!(low >= 85_000 && end == 100_000);
    }
}

#[test]
fn persistent_delay_at_high_load_must_back_off_even_without_loss() {
    let mut gcc = full_rate();
    for i in 1..=40 {
        sample(
            &mut gcc,
            1_000_000 + i * 50_000,
            75_000,
            100 + 200 * i,
            90_000,
        );
    }
    let low = gcc
        .current_decision(LossRecoveryAction::None)
        .recommended_encoder_bitrate_kbps;
    println!("2s standing queue: {low}");
    assert!(low <= 35_000);
    let next = sample(&mut gcc, 3_050_000, 8000, 8200, 20_000);
    assert!(next <= low);
}

#[test]
fn clean_quic_samples_do_not_starve_the_recovery_timer() {
    let mut gcc = full_rate();
    let dip = gcc.observe_quic_path_stats(60_000, 200, 5, 1, 1_100_000);
    let mut end = 0;
    for i in 1..=30 {
        end = gcc
            .observe_quic_path_stats(8_000, 200 + i * 100, 5, 1, 1_100_000 + i * 50_000)
            .recommended_encoder_bitrate_kbps;
    }
    println!(
        "loss+queue: {} after 1.5s clean {end}",
        dip.recommended_encoder_bitrate_kbps
    );
    assert!(dip.recommended_encoder_bitrate_kbps <= 70_000);
    assert!(end > dip.recommended_encoder_bitrate_kbps);
}

#[test]
fn real_loss_overrides_delay_grace_but_one_report_cannot_repeat_the_cut() {
    let mut gcc = full_rate();
    sample(&mut gcc, 1_050_000, 32_000, 120, 3_000);
    let loss = gcc.observe_quic_path_stats(35_000, 220, 30, 1, 1_060_000);
    assert!(loss.should_drop_pending_non_ref);
    assert_eq!(loss.recommended_encoder_bitrate_kbps, 70_000);
    let feedback = TransportFeedbackPacket {
        feedback_seq: 1,
        received_packets_window: 70,
        lost_packets_window: 30,
        ..Default::default()
    };
    let simultaneous = gcc.on_peer_feedback(&feedback, 35_000, 1_061_000);
    assert_eq!(simultaneous.recommended_encoder_bitrate_kbps, 70_000);
    assert!(simultaneous.should_drop_pending_non_ref);
    let next = gcc.observe_quic_path_stats(35_000, 320, 60, 2, 1_160_000);
    assert!(next.recommended_encoder_bitrate_kbps <= 49_000);
}

#[test]
fn until_validated_a_different_path_cannot_reuse_a_clean_rate() {
    let mut gcc = full_rate();
    sample(&mut gcc, 1_050_000, 32_000, 120, 3_000);
    assert_eq!(sample(&mut gcc, 1_160_000, 32_000, 140, 3_000), 92_000);
    gcc.on_path_changed(None);
    gcc.enter_transient_handover_clamp(18_000);
    gcc.set_migration_path_validated(false);
    for i in 1..=12 {
        assert!(sample(&mut gcc, 1_160_000 + i * 100_000, 8000, 140 + i * 100, 4000) <= 18_000);
    }
    gcc.on_path_changed(Some(7_000));
    assert_eq!(sample(&mut gcc, 2_600_000, 8000, 1500, 4000), 7_000);
}

#[test]
fn low_frame_rate_and_a_new_baseline_do_not_leave_pressure_stuck() {
    let mut gcc = full_rate();
    for i in 1..=10 {
        let r = sample(
            &mut gcc,
            1_000_000 + i * 250_000,
            35_000,
            100 + i * 90,
            4000,
        );
        assert!(r >= 92_000);
    }
    for i in 11..=20 {
        sample(
            &mut gcc,
            1_000_000 + i * 250_000,
            16_000,
            100 + i * 90,
            4000,
        );
    }
    assert!(!gcc.delay.active());
    assert_eq!(gcc.state, BandwidthUsageState::Normal);
}

#[test]
fn repeated_weak_link_probes_are_proportional_and_expire() {
    let mut window = crate::media_recovery::RecoveryWindow::default();
    window.observe(1_000_000, 0.12, true);
    assert!(!window.can_probe(1_400_000, 400_000));
    assert_eq!(
        window.probe_target(2_000_000, 200_000, 2_000.0, 2_360.0),
        2_200.0
    );
    assert_eq!(
        window.probe_target(4_000_000, 50_000, 2_000.0, 2_360.0),
        2_050.0
    );
    assert_eq!(
        window.probe_target(8_000_000, 50_000, 2_000.0, 2_360.0),
        2_360.0
    );
}

#[test]
fn a_loaded_train_confirms_a_capacity_cliff_but_sparse_audio_does_not() {
    let mut gcc = full_rate();
    gcc.set_target_max_bitrate_kbps(80_000);
    for seq in 1..=7 {
        let fb = TransportFeedbackPacket {
            feedback_seq: seq,
            received_packets_window: 8,
            lost_packets_window: if seq == 7 { 2 } else { 0 },
            samples: (0..8)
                .map(|i| crate::protocol::PacketArrivalSample {
                    tw_seq: seq * 8 + i,
                    send_ts_us: 100_000 + seq as u64 * 20_000 + i as u64 * 2_500,
                    recv_ts_us: 2_100_000 + seq as u64 * 76_000 + i as u64 * 9_500,
                    wire_bytes: 17_800,
                })
                .collect(),
            ..Default::default()
        };
        gcc.on_transport_feedback(&fb, None);
    }
    let cliff = gcc.current_decision(LossRecoveryAction::None);
    assert!(cliff.recommended_encoder_bitrate_kbps <= 18_500);

    let mut sparse = full_rate();
    sample(&mut sparse, 1_100_000, 35_000, 130, 4_000);
    sample(&mut sparse, 1_250_000, 35_000, 160, 4_000);
    for seq in 1..=6 {
        let fb = TransportFeedbackPacket {
            feedback_seq: seq,
            received_packets_window: 8,
            samples: (0..8)
                .map(|i| crate::protocol::PacketArrivalSample {
                    tw_seq: seq * 8 + i,
                    send_ts_us: seq as u64 * 40_000 + i as u64 * 5_000,
                    recv_ts_us: seq as u64 * 76_000 + i as u64 * 9_500,
                    wire_bytes: 120,
                })
                .collect(),
            ..Default::default()
        };
        let d = sparse.on_peer_feedback(&fb, 35_000, 1_250_000 + seq as u64 * 76_000);
        assert_eq!(d.recommended_encoder_bitrate_kbps, 92_000);
    }
}

#[test]
fn repeated_observations_without_send_progress_do_not_spend_a_cut() {
    let mut gcc = full_rate();
    sample(&mut gcc, 1_010_000, 35_000, 200, 95_000);
    for i in 1..=300 {
        assert_eq!(
            sample(&mut gcc, 1_010_000 + i * 1000, 35_000, 200, 95_000),
            100_000
        );
    }
    assert_eq!(sample(&mut gcc, 1_320_000, 8000, 320, 95_000), 100_000);
    assert_eq!(sample(&mut gcc, 1_440_000, 8000, 360, 95_000), 100_000);
}

#[test]
fn loss_recovery_uses_freed_headroom_without_adding_parity_on_delay_alone() {
    let mut lossy = VibeGccController::new(20_000, 1_666, 6000, 0);
    lossy.observe_quic_path_stats(80_000, 100, 0, 0, 1_000_000);
    let cut = lossy.observe_quic_path_stats(80_000, 200, 4, 1, 1_100_000);
    assert_eq!(cut.recommended_encoder_bitrate_kbps, 10_920);
    assert!((5..=14).contains(&cut.recommended_fec_pct));
    assert!(
        cut.recommended_encoder_bitrate_kbps * (100 + cut.recommended_fec_pct as u32)
            < 15_600 * 100
    );
    let mut delay = full_rate();
    for i in 1..=30 {
        let d = delay.observe_quic_path_stats(80_000, 100 + i * 50, 0, 0, 1_000_000 + i * 50_000);
        assert_eq!(d.recommended_fec_pct, 0);
    }
}

#[test]
fn deep_cut_needs_fresh_heavy_loss_and_queue_evidence_together() {
    for (rtt, lost, expected) in [
        (80_000, 75, 51_625),
        (8_000, 75, 70_000),
        (80_000, 3, 70_000),
    ] {
        let mut gcc = full_rate();
        let d = gcc.observe_quic_path_stats(rtt, 200, lost, 1, 1_100_000);
        assert_eq!(d.recommended_encoder_bitrate_kbps, expected);
        let same = gcc.observe_quic_path_stats(rtt, 200, lost, 1, 1_101_000);
        assert_eq!(same.recommended_encoder_bitrate_kbps, expected);
    }
}

#[test]
fn overuse_cooldown_is_shared_across_feedback_and_quic_for_a_round_trip() {
    let mut gcc = full_rate();
    let loss = |feedback_seq| TransportFeedbackPacket {
        feedback_seq,
        received_packets_window: 50,
        lost_packets_window: 50,
        ..Default::default()
    };
    let cut = gcc.on_peer_feedback(&loss(1), 80_000, 1_100_000);
    assert!(cut.recommended_encoder_bitrate_kbps < 100_000);
    for i in 2..=7 {
        let now = 1_100_000 + u64::from(i) * 10_000;
        let d = gcc.on_peer_feedback(&loss(i), 80_000, now);
        assert_eq!(
            d.recommended_encoder_bitrate_kbps,
            cut.recommended_encoder_bitrate_kbps
        );
    }
    let same = gcc.observe_quic_path_stats(80_000, 200, 40, 1, 1_179_999);
    assert_eq!(
        same.recommended_encoder_bitrate_kbps,
        cut.recommended_encoder_bitrate_kbps
    );
    let next = gcc.observe_quic_path_stats(80_000, 300, 80, 2, 1_180_000);
    assert!(next.recommended_encoder_bitrate_kbps < cut.recommended_encoder_bitrate_kbps);
}

#[test]
fn a_failed_probe_does_not_repeat_immediately_or_permanently_cap_the_path() {
    let mut w = crate::media_recovery::RecoveryWindow::default();
    w.note_overflow(100_000, 20_000.0);
    w.note_overflow(200_000, 10_000.0);
    assert_eq!(
        w.probe_target(1_000_000, 100_000, 8_000.0, 8_500.0),
        8_500.0
    );
    w.note_overflow(3_000_000, 5_000.0);
    w.note_overflow(3_100_000, 2_500.0);
    assert_eq!(
        w.probe_target(6_000_000, 100_000, 3_300.0, 4_000.0),
        3_500.0
    );
    assert_eq!(
        w.probe_target(7_000_000, 100_000, 3_300.0, 4_000.0),
        4_000.0
    );
}

fn overusing_feedback(
    seq: u32,
    base_send_us: u64,
    base_recv_us: u64,
    lost_packets_window: u16,
    ltr_control_byte: u8,
) -> TransportFeedbackPacket {
    // 10 samples (8 completed bursts after first) spaced 3_000 us on send and 9_000 us on recv
    // (+6 ms/burst delay gradient) to reliably trigger TrendlineDelayDetector -> Overusing.
    // Small wire_bytes keeps delivery_bound = None so multiplicative brake factors are exact.
    let samples = (0..10u64)
        .map(|i| crate::protocol::PacketArrivalSample {
            tw_seq: seq * 16 + i as u32,
            send_ts_us: base_send_us + i * 3_000,
            recv_ts_us: base_recv_us + i * 9_000,
            wire_bytes: 200,
        })
        .collect();
    TransportFeedbackPacket {
        feedback_seq: seq,
        received_packets_window: 100u16.saturating_sub(lost_packets_window),
        lost_packets_window,
        ltr_control_byte,
        samples,
        ..Default::default()
    }
}

#[test]
fn three_overusing_feedback_packets_20ms_apart_at_80ms_rtt_cut_bitrate_only_once() {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 10);
    gcc.current_bitrate_kbps = 100_000.0;
    gcc.observe_quic_path_stats(50_000, 100, 0, 0, 900_000);

    let fb1 = overusing_feedback(1, 1_000_000, 2_000_000, 0, 0);
    let d1 = gcc.on_peer_feedback(&fb1, 80_000, 1_000_000);
    assert_eq!(d1.state, BandwidthUsageState::Overusing);
    assert_eq!(d1.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(d1.recommended_fec_pct, 0);
    assert_eq!(d1.pacing_burst_slack_x100, 110);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    let fb2 = overusing_feedback(2, 1_040_000, 2_120_000, 0, 0);
    let d2 = gcc.on_peer_feedback(&fb2, 80_000, 1_020_000);
    assert_eq!(d2.state, BandwidthUsageState::Overusing);
    assert_eq!(d2.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(d2.recommended_fec_pct, 0);
    assert_eq!(d2.pacing_burst_slack_x100, 110);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    let fb3 = overusing_feedback(3, 1_080_000, 2_240_000, 0, 0);
    let d3 = gcc.on_peer_feedback(&fb3, 80_000, 1_040_000);
    assert_eq!(d3.state, BandwidthUsageState::Overusing);
    assert_eq!(d3.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(d3.recommended_fec_pct, 0);
    assert_eq!(d3.pacing_burst_slack_x100, 110);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    // After the 80 ms RTT-scaled cooldown expires, a fresh Overusing packet may cut again.
    let fb4 = overusing_feedback(4, 1_120_000, 2_360_000, 0, 0);
    let d4 = gcc.on_peer_feedback(&fb4, 80_000, 1_080_000);
    assert!(d4.recommended_encoder_bitrate_kbps < 85_000);
}

#[test]
fn normal_probe_to_overusing_10ms_later_applies_initial_brake_immediately() {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 0);
    gcc.current_bitrate_kbps = 60_000.0;
    gcc.observe_quic_path_stats(50_000, 100, 0, 0, 900_000);

    let normal_fb = TransportFeedbackPacket {
        feedback_seq: 1,
        received_packets_window: 100,
        lost_packets_window: 0,
        ..Default::default()
    };
    let probed = gcc.on_peer_feedback(&normal_fb, 50_000, 1_000_000);
    assert_eq!(probed.state, BandwidthUsageState::Normal);
    assert!(probed.recommended_encoder_bitrate_kbps > 60_000);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    // Entering Overusing 10 ms after a Normal probe must brake immediately.
    let overuse_fb = overusing_feedback(2, 1_010_000, 2_010_000, 0, 0);
    let braked = gcc.on_peer_feedback(&overuse_fb, 80_000, 1_010_000);
    assert_eq!(braked.state, BandwidthUsageState::Overusing);
    assert!(braked.recommended_encoder_bitrate_kbps < probed.recommended_encoder_bitrate_kbps);
    assert_eq!(gcc.last_rate_update_us, Some(1_010_000));
}

#[test]
fn throttled_overusing_feedback_does_not_starve_normal_recovery_at_40ms() {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 0);
    gcc.current_bitrate_kbps = 100_000.0;
    gcc.observe_quic_path_stats(50_000, 100, 0, 0, 900_000);

    let fb1 = overusing_feedback(1, 1_000_000, 2_000_000, 0, 0);
    let d1 = gcc.on_peer_feedback(&fb1, 80_000, 1_000_000);
    assert_eq!(d1.state, BandwidthUsageState::Overusing);
    assert_eq!(d1.recommended_encoder_bitrate_kbps, 85_000);

    // Interleave throttled Overusing feedback inside the cooldown window.
    let fb2 = overusing_feedback(2, 1_040_000, 2_120_000, 0, 0);
    let d2 = gcc.on_peer_feedback(&fb2, 80_000, 1_020_000);
    assert_eq!(d2.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    // Clean QUIC path sample at +30 ms (< 40 ms): still Overusing.
    let clean_30 = gcc.observe_quic_path_stats(50_000, 150, 0, 0, 1_030_000);
    assert_eq!(clean_30.state, BandwidthUsageState::Overusing);

    // Another throttled Overusing feedback at +35 ms must not reset last_rate_update_us.
    let fb3 = overusing_feedback(3, 1_080_000, 2_240_000, 0, 0);
    let d3 = gcc.on_peer_feedback(&fb3, 80_000, 1_035_000);
    assert_eq!(d3.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    // Clean QUIC path sample at +40 ms after the single cut returns state to Normal.
    let clean_40 = gcc.observe_quic_path_stats(50_000, 200, 0, 0, 1_040_000);
    assert_eq!(clean_40.state, BandwidthUsageState::Normal);
    assert_eq!(clean_40.recommended_encoder_bitrate_kbps, 85_000);
}

#[test]
fn overusing_repair_feedback_inside_cooldown_returns_recovery_action_without_bitrate_cut() {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 10);
    gcc.current_bitrate_kbps = 100_000.0;
    gcc.observe_quic_path_stats(50_000, 100, 0, 0, 900_000);
    gcc.ltr_tracker.record_client_ltr_ack(0, 42);

    let fb1 = overusing_feedback(1, 1_000_000, 2_000_000, 0, 0);
    let d1 = gcc.on_peer_feedback(&fb1, 80_000, 1_000_000);
    assert_eq!(d1.state, BandwidthUsageState::Overusing);
    assert_eq!(d1.recommended_encoder_bitrate_kbps, 85_000);

    // Repair feedback inside the active cooldown window must still plan recovery
    // while keeping bitrate unchanged, FEC at 0, and pacing slack tight at 110%.
    let repair_fb = overusing_feedback(
        2,
        1_040_000,
        2_120_000,
        0,
        TransportFeedbackPacket::LTR_CTRL_REQUEST_REPAIR,
    );
    let d2 = gcc.on_peer_feedback(&repair_fb, 80_000, 1_020_000);
    assert_eq!(d2.state, BandwidthUsageState::Overusing);
    assert_eq!(d2.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(d2.recommended_fec_pct, 0);
    assert_eq!(d2.pacing_burst_slack_x100, 110);
    assert_ne!(d2.recovery_action, LossRecoveryAction::None);
}

#[test]
fn isolated_overuse_cut_escalates_once_to_70_percent_on_loss_without_compounding() {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 0);
    gcc.current_bitrate_kbps = 100_000.0;
    gcc.observe_quic_path_stats(50_000, 100, 0, 0, 900_000);

    // First Overusing packet has no loss -> isolated 0.85x cut.
    let fb1 = overusing_feedback(1, 1_000_000, 2_000_000, 0, 0);
    let d1 = gcc.on_peer_feedback(&fb1, 80_000, 1_000_000);
    assert_eq!(d1.recommended_encoder_bitrate_kbps, 85_000);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    // Loss reported inside the same cooldown window escalates once to 0.70x of pre-overuse rate.
    let fb2 = overusing_feedback(2, 1_040_000, 2_120_000, 5, 0);
    let d2 = gcc.on_peer_feedback(&fb2, 80_000, 1_020_000);
    assert_eq!(d2.recommended_encoder_bitrate_kbps, 70_000);
    assert!(d2.should_drop_pending_non_ref);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));

    // Subsequent loss packet in the same cooldown window must not compound below 0.70x.
    let fb3 = overusing_feedback(3, 1_080_000, 2_240_000, 5, 0);
    let d3 = gcc.on_peer_feedback(&fb3, 80_000, 1_040_000);
    assert_eq!(d3.recommended_encoder_bitrate_kbps, 70_000);
    assert_eq!(gcc.last_rate_update_us, Some(1_000_000));
}

#[test]
fn missing_quic_rtt_falls_back_to_40ms_cooldown_and_path_change_resets_fields() {
    let mut gcc = VibeGccController::new(100_000, 8_333, 14_400, 0);
    gcc.current_bitrate_kbps = 100_000.0;
    assert_eq!(gcc.last_quic_rtt_us, None);
    assert_eq!(gcc.min_quic_rtt_us, None);

    let fb1 = overusing_feedback(1, 1_000_000, 2_000_000, 0, 0);
    let d1 = gcc.apply_feedback_at(&fb1, None, 1_000_000);
    assert_eq!(d1.recommended_encoder_bitrate_kbps, 85_000);

    // Inside 40 ms minimum fallback cooldown: throttled.
    let fb2 = overusing_feedback(2, 1_040_000, 2_120_000, 0, 0);
    let d2 = gcc.apply_feedback_at(&fb2, None, 1_039_999);
    assert_eq!(d2.recommended_encoder_bitrate_kbps, 85_000);

    // At 40 ms: cooldown expired, cut applies again.
    let fb3 = overusing_feedback(3, 1_080_000, 2_240_000, 0, 0);
    let d3 = gcc.apply_feedback_at(&fb3, None, 1_040_000);
    assert!(d3.recommended_encoder_bitrate_kbps < 85_000);

    // Path change resets RTT, cooldown timestamp, and escalation state.
    gcc.observe_quic_path_stats(80_000, 100, 0, 0, 1_050_000);
    assert_eq!(gcc.last_quic_rtt_us, Some(80_000));
    gcc.on_path_changed(None);
    assert_eq!(gcc.last_quic_rtt_us, None);
    assert_eq!(gcc.min_quic_rtt_us, None);
    assert_eq!(gcc.brake_until_us, 0);
    assert_eq!(gcc.last_rate_update_us, None);
    assert_eq!(gcc.isolated_overuse_base_kbps, None);
}

#[test]
fn a_pre_cut_train_cannot_charge_the_same_queue_twice() {
    // Twelve 1400-byte shards per report, on unrelated host and receiver clocks.
    // Stretch the early trains to build a delay gradient, then report the
    // last high-rate train just after QUIC has already responded to that queue.
    let train = |feedback_seq: u32, send: u64, recv: u64, dense: bool| TransportFeedbackPacket {
        feedback_seq,
        received_packets_window: 12,
        samples: (0..12)
            .map(|i| {
                let burst = if dense { i / 6 } else { i / 3 };
                let dt = u64::from(burst) * if dense { 2_500 } else { 5_000 };
                crate::protocol::PacketArrivalSample {
                    tw_seq: feedback_seq * 12 + i,
                    send_ts_us: send + dt,
                    recv_ts_us: recv + 2 * dt,
                    wire_bytes: 1_400,
                }
            })
            .collect(),
        ..Default::default()
    };
    let mut gcc = full_rate();
    sample(&mut gcc, 1_010_000, 29_785, 160, 60_000);
    for i in 0..3 {
        let offset = u64::from(i) * 20_000;
        let fb = train(i + 1, 1_000_000 + offset, 2_000_000 + 2 * offset, false);
        gcc.on_peer_feedback(&fb, 29_785, 1_030_000 + 2 * offset);
    }
    assert_eq!(sample(&mut gcc, 1_149_000, 29_785, 900, 60_000), 92_000);
    let old = train(4, 1_060_000, 2_120_000, true);
    let repeated = gcc.on_peer_feedback(&old, 29_785, 1_150_000);
    assert!(repeated.trendline_slope > repeated.adaptive_threshold_gamma);
    assert_eq!(repeated.recommended_encoder_bitrate_kbps, 92_000);
    assert!(repeated.should_drop_pending_non_ref);
    // The idle gap between reports can reset the trendline's overuse hold.
    // Resume dense traffic and check the first confirmed post-cut overload.
    for i in 0..4 {
        let dt = u64::from(i) * 10_000;
        let fresh = train(5 + i, 1_155_000 + dt, 2_220_000 + 2 * dt, true);
        let cliff = gcc.on_peer_feedback(&fresh, 29_785, 1_230_000 + 2 * dt);
        if gcc.detector.overuse_accum_us >= 5_000 {
            assert!(cliff.recommended_encoder_bitrate_kbps < 30_000, "{cliff:?}");
            return;
        }
    }
    panic!("the sustained delay gradient did not trigger overuse");
}

#[test]
fn packet_loss_and_congestion_still_override_a_recent_queue_cut() {
    let mut gcc = full_rate();
    sample(&mut gcc, 1_010_000, 29_785, 160, 60_000);
    assert_eq!(sample(&mut gcc, 1_149_000, 29_785, 900, 60_000), 92_000);
    let loss = gcc.observe_quic_path_stats(30_000, 1000, 20, 1, 1_150_000);
    assert_eq!(loss.recommended_encoder_bitrate_kbps, 64_400);
}
