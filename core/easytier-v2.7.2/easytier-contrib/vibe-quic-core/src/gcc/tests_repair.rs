use super::*;

#[test]
fn repair_feedback_updates_loss_pressure_and_fec_before_recovery_plan() {
    use crate::protocol::PacketArrivalSample;
    use std::time::Instant;

    let mut gcc = VibeGccController::new(50_000, 3_000, 6_000, 0);
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(10), 0);
    assert_eq!(gcc.smoothed_loss_ratio, 0.0);
    assert_eq!(gcc.current_fec_pct, 0);
    assert_eq!(gcc.receiver.fec(Instant::now()), 0);

    // Build a repair feedback packet carrying drained TwSeqArrivalTracker telemetry
    // (59 received, 1 lost -> total 60 >= 32 and <= 2% loss so sparse_loss triggers).
    let samples: Vec<PacketArrivalSample> = (1..=12u32)
        .map(|i| PacketArrivalSample {
            tw_seq: 48 + i,
            send_ts_us: 10_000 + u64::from(i) * 1_000,
            recv_ts_us: 20_000 + u64::from(i) * 1_000,
            wire_bytes: 1_144,
        })
        .collect();
    let repair_fb = TransportFeedbackPacket {
        feedback_seq: 1,
        received_packets_window: 59,
        lost_packets_window: 1,
        decoder_pending_frames: 0,
        track_id: 0,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
            true, true, true, 0, 0b01,
        ),
        avg_decode_time_us: 1_200,
        last_acked_ltr_frame_id: 10,
        last_decoded_frame_id: 10,
        samples,
        extra_track_blocks: Vec::new(),
    };

    let dec = gcc.apply_feedback_at(&repair_fb, Some(1_000), 100_000);
    assert!(
        gcc.smoothed_loss_ratio > 0.0,
        "smoothed_loss_ratio must update on repair feedback"
    );
    assert!(
        dec.loss_ratio > 0.0,
        "decision loss_ratio must reflect updated smoothed_loss_ratio"
    );
    assert_eq!(
        gcc.receiver.fec(Instant::now()),
        1,
        "ReceiverPressure must record sparse_loss from repair feedback packet counts"
    );
    assert!(
        gcc.current_fec_pct >= 4 && dec.recommended_fec_pct >= 4,
        "FEC must increase before planning recovery, got pct={} decision={}",
        gcc.current_fec_pct,
        dec.recommended_fec_pct
    );
    assert!(
        matches!(
            dec.recovery_action,
            LossRecoveryAction::EncodeLtrRepairPFrame {
                ltr_slot: 0,
                ltr_frame_id: 10,
                ..
            }
        ),
        "plan_loss_recovery must still return LTR repair action, got {:?}",
        dec.recovery_action
    );

    // A subsequent repair retry with fresh loss continues updating smoothed_loss_ratio and FEC.
    let retry_fb = TransportFeedbackPacket {
        feedback_seq: 2,
        received_packets_window: 24,
        lost_packets_window: 6,
        samples: vec![
            PacketArrivalSample {
                tw_seq: 70,
                send_ts_us: 60_000,
                recv_ts_us: 70_000,
                wire_bytes: 1_144,
            },
            PacketArrivalSample {
                tw_seq: 71,
                send_ts_us: 62_000,
                recv_ts_us: 72_000,
                wire_bytes: 1_144,
            },
        ],
        ..repair_fb
    };
    let dec_retry = gcc.apply_feedback_at(&retry_fb, Some(1_000), 150_000);
    assert!(dec_retry.loss_ratio > dec.loss_ratio);
    assert!(dec_retry.recommended_fec_pct > dec.recommended_fec_pct);
    assert!(matches!(
        dec_retry.recovery_action,
        LossRecoveryAction::EncodeLtrRepairPFrame {
            ltr_slot: 0,
            ltr_frame_id: 10,
            ..
        }
    ));
}
