use super::*;
use crate::gcc::VibeGccController;
use crate::protocol::TransportFeedbackPacket;

#[test]
fn feedback_during_packetization_does_not_relabel_the_wire_slot() {
    let mut tracker = LtrSlotTracker::new();
    assert_eq!(tracker.record_server_ltr_emitted(10), 0);
    assert_eq!(tracker.record_server_ltr_emitted(11), 1);
    let planned = tracker.planned_slot(12);
    assert_eq!(planned, 0);
    tracker.record_client_ltr_ack(0, 10);
    assert_eq!(tracker.acked_slot(), Some((0, 10)));
    assert_eq!(tracker.choose_next_writable_slot(), 1);
    tracker.record_admitted_slot(12, planned);
    assert_eq!(tracker.emitted_frame_for_slot(0), Some(12));
    assert_eq!(tracker.emitted_frame_for_slot(1), Some(11));
    assert_eq!(tracker.acked_slot(), None);
    assert_eq!(tracker.planned_slot(12), planned);
}

#[test]
fn secondary_mask_cannot_ack_a_lost_overwrite() {
    let mut gcc = VibeGccController::new(50_000, 3_000, 6_000, 0);
    let report = |feedback_seq, slot, frame_id, mask| {
        let fb = TransportFeedbackPacket {
            feedback_seq,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
                true, true, true, slot, mask,
            ),
            last_acked_ltr_frame_id: frame_id,
            last_decoded_frame_id: frame_id,
            ..Default::default()
        };
        TransportFeedbackPacket::decode(fb.encode()).unwrap()
    };
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(10), 0);
    gcc.on_transport_feedback(&report(1, 0, 10, 0b01), None);
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(20), 1);
    gcc.on_transport_feedback(&report(2, 1, 20, 0b11), None);
    assert_eq!(gcc.ltr_tracker.valid_confirmed_slots_mask(), 0b11);

    // Frame 30 is lost. A fresh feedback sequence still describes frames
    // 10 and 20 on the peer, while the sender has already replaced 10.
    assert_eq!(gcc.ltr_tracker.record_server_ltr_emitted(30), 0);
    let decision = gcc.on_transport_feedback(&report(3, 1, 20, 0b11), None);
    assert_eq!(gcc.ltr_tracker.confirmed_frame_for_slot(0), None);
    assert_eq!(gcc.ltr_tracker.valid_confirmed_slots_mask(), 0b10);
    assert_eq!(gcc.ltr_tracker.choose_next_writable_slot(), 0);
    assert!(matches!(
        decision.recovery_action,
        LossRecoveryAction::EncodeLtrRepairPFrame {
            ltr_slot: 1,
            ltr_frame_id: 20,
            ..
        }
    ));
}

#[test]
fn secondary_mask_cannot_reconfirm_a_revoked_slot_across_wrap() {
    let mut tracker = LtrSlotTracker::new();
    assert_eq!(tracker.record_server_ltr_emitted(u32::MAX), 0);
    assert_eq!(tracker.record_server_ltr_emitted(0), 1);
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 0, u32::MAX, 0b11);
    assert_eq!(tracker.valid_confirmed_slots_mask(), 0b01);
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 1, 0, 0b11);
    assert_eq!(tracker.acked_slot(), Some((1, 0)));
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 0, u32::MAX, 0b01);
    assert_eq!(tracker.valid_confirmed_slots_mask(), 0b01);
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 0, u32::MAX, 0b11);
    assert_eq!(tracker.acked_slot(), Some((0, u32::MAX)));
    assert_eq!(tracker.confirmed_frame_for_slot(1), None);
}

#[test]
fn explicit_encoder_slot_marking_stays_synchronized_with_acks() {
    let mut tracker = LtrSlotTracker::with_max_slots(2);
    // Encoder explicitly pins slot 1 first (e.g. out-of-order relative to default slot 0).
    assert_eq!(tracker.record_server_ltr_emitted_in_slot(1, 100), 1);
    assert_eq!(tracker.emitted_frame_for_slot(1), Some(100));
    assert_eq!(tracker.emitted_frame_for_slot(0), None);
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 1, 100, 0b10);
    assert_eq!(tracker.acked_slot(), Some((1, 100)));

    // Encoder pins slot 0 next; slot 1 remains confirmed.
    assert_eq!(tracker.record_server_ltr_emitted_in_slot(0, 130), 0);
    assert_eq!(tracker.emitted_frame_for_slot(0), Some(130));
    assert_eq!(tracker.acked_slot(), Some((1, 100)));

    // Overwriting slot 1 with a new frame invalidates its previous confirmation until ACKed.
    assert_eq!(tracker.record_server_ltr_emitted_in_slot(1, 160), 1);
    assert_eq!(tracker.confirmed_frame_for_slot(1), None);
    assert_eq!(tracker.emitted_frame_for_slot(1), Some(160));
    tracker.apply_authoritative_client_ltr_state_with_mask(true, 1, 160, 0b10);
    assert_eq!(tracker.acked_slot(), Some((1, 160)));
}
