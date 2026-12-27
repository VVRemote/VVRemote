//! Confirm decoder progress and repair feedback independently of display timing.
use super::*;
use crate::protocol::{VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK};
use crate::reassembler::ReassembledVideoFrame;
use crate::tests_experiment_control::connect;

fn picture(id: u32, epoch: u8, flags: u8) -> ReassembledVideoFrame {
    ReassembledVideoFrame {
        track_id: 0,
        frame_id: id,
        media_epoch_low4: epoch,
        flags,
        queued_at: Some(Instant::now()),
        mark_slot: 1,
        ref_slot: 0,
        slice_count: 1,
        sideband_tlvs: Vec::new(),
        payload: bytes::Bytes::from_static(&[1]),
    }
}

#[test]
fn only_actual_outputs_advance_repair_progress_across_wrap_and_reset() {
    let mut reasm = VideoFrameReassembler::new_for_client_queue();
    for frame in [
        picture(u32::MAX, 15, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK),
        picture(0, 15, 0),
        picture(1, 15, 0),
    ] {
        let gate = reasm.track_gates.entry(0).or_default();
        gate.last_media_epoch_low4 = Some(15);
        gate.record_delivered(&frame, false);
        reasm.notify_frame_enqueued(&frame);
    }
    let gate = reasm.track_gates.get_mut(&0).unwrap();
    assert_eq!(gate.last_decoded_frame_id, None);
    assert_eq!(gate.last_acked_ltr, None);
    assert_eq!(gate.decoded_output(15, u32::MAX), Some(true));
    assert_eq!(gate.decoded_output(15, u32::MAX), Some(false));
    assert_eq!(gate.decoded_output(15, 0), Some(false));
    assert_eq!(gate.decoded_output(15, 10), None);
    gate.trigger_repair();
    let fb = reasm.take_repair_feedback_packet(1).unwrap();
    assert!(fb.has_decoded_frame() && fb.requests_ltr_repair());
    assert_eq!(fb.last_decoded_frame_id, 0);
    assert_eq!(fb.last_acked_ltr_frame_id, u32::MAX);
    let gate = reasm.track_gates.get_mut(&0).unwrap();
    gate.reset_for_new_epoch(0);
    gate.record_delivered(
        &picture(1, 0, VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK),
        false,
    );
    assert_eq!(gate.decoded_output(15, 1), None);
    assert_eq!(gate.last_decoded_frame_id, None);
    assert_eq!(gate.last_acked_ltr, None);
    assert_eq!(gate.decoded_output(0, 1), Some(true));
}

#[tokio::test]
async fn decoded_anchor_between_periodic_reports_is_in_the_next_repair() {
    let (server, client, _, _) = connect().await;
    let pulled = Instant::now();
    {
        let mut play = client.video_limits.playback.lock().unwrap();
        // Simulate a just-sent periodic report. This decoder output has to
        // advance progress even though sending another report is throttled.
        play.sent = Some(pulled);
        play.pull(0, 1, 12, pulled, pulled);
        play.pull(0, 1, 13, pulled, pulled);
    }
    {
        let mut reasm = client.reassembler.lock().unwrap();
        let gate = reasm.track_gates.entry(0).or_default();
        gate.reset_for_new_epoch(1);
        gate.record_delivered(&picture(12, 1, VIDEO_FLAG_KEYFRAME), false);
        gate.record_delivered(&picture(13, 1, 0), false);
    }
    assert!(client.video_stage(0, 13, DISCARDED, 0).is_some());
    assert!(client.video_stage(0, 13, DECODED, 1500).is_none());
    assert!(client.video_stage(0, 12, DECODED, 1500).is_some());
    let mut reasm = client.reassembler.lock().unwrap();
    let gate = reasm.track_gates.get_mut(&0).unwrap();
    gate.trigger_repair();
    let fb = reasm.take_repair_feedback_packet(1).unwrap();
    assert!(fb.has_decoded_frame());
    assert_eq!(fb.last_decoded_frame_id, 12);
    assert!(!fb.has_acked_ltr());
    let peer = server.state.streaming_client().unwrap();
    server.state.primary_anchor_admitted(&peer, 12);
    let mut request = server.poll_abr_decision();
    request.recovery_action = crate::gcc::LossRecoveryAction::ColdStartIdrFallback;
    server.state.publish_peer_feedback(
        peer.conn.stable_id(),
        request,
        Some(fb.last_decoded_frame_id),
    );
    assert_eq!(
        server.poll_abr_decision().recovery_action,
        request.recovery_action
    );
}

#[tokio::test]
async fn delayed_decoder_feedback_cannot_advance_the_primary_watermark() {
    let (server, client, _, session) = connect().await;
    let report = |seq, id| TransportFeedbackPacket {
        feedback_seq: seq,
        ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth(false, true, false, 0),
        last_decoded_frame_id: id,
        ..Default::default()
    };
    client.send_transport_feedback(&report(12, 40)).unwrap();
    tokio::time::timeout(Duration::from_millis(500), async {
        while !server.state.peer_received_anchor(session, 40) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    // A late report can carry a larger frame ID from before a decoder reset.
    client.send_transport_feedback(&report(11, 900)).unwrap();
    client.send_transport_feedback(&report(13, 41)).unwrap();
    tokio::time::timeout(Duration::from_millis(500), async {
        while !server.state.peer_received_anchor(session, 41) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(server.client_last_decoded_for_track(0), Some(41));
}
