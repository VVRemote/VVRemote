//! Deterministic cross-lane tests. No network impairment tool or GPU needed.
use crate::dgram_video::VideoStreamFrameHeader;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::protocol::{VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME};
use crate::tests_experiment_control::connect;
use std::sync::atomic::Ordering::Acquire;
use std::time::Duration;

fn submit(server: &VibeQuicServer, fid: u32, key: bool, bytes: usize) -> usize {
    server
        .send_video_frame_packetized(
            0,
            fid,
            if key { VIDEO_FLAG_KEYFRAME } else { 0 },
            false,
            None,
            0,
            None,
            &[],
            &[&vec![fid as u8; bytes]],
        )
        .unwrap()
        .1
        .total_wire_bytes
}

async fn wait_for(client: &VibeQuicClient, fid: u32) {
    let result = tokio::time::timeout(Duration::from_millis(350), async {
        loop {
            if client
                .received_reassembled_frames
                .lock()
                .unwrap()
                .iter()
                .any(|f| f.frame_id == fid)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    assert!(result.is_ok(), "frame {fid} stuck behind an older stream");
}

fn check_frames(client: &VibeQuicClient, ids: &[u32]) {
    let mut q = client.received_reassembled_frames.lock().unwrap();
    assert_eq!(q.iter().map(|f| f.frame_id).collect::<Vec<_>>(), ids);
    for frame in q.drain(..) {
        assert!(frame.payload.iter().all(|&b| b == frame.frame_id as u8));
    }
}

// No yield between sends: a ready encoder can produce these while the QUIC
// writer is descheduled. A delta is never a replacement for its reference.
#[tokio::test]
async fn preserve_oversized_predictions_behind_a_queued_keyframe() {
    let (server, client, _, _) = connect().await;
    let accepted: Vec<_> = (40..=43)
        .map(|id| submit(&server, id, id == 40, 96 * 1024) > 0)
        .collect();
    assert_eq!(accepted, [true; 4], "120 fps burst at 100 Mbps");
    wait_for(&client, 43).await;
    check_frames(&client, &[40, 41, 42, 43]);
}

#[tokio::test]
async fn preserve_large_frames_in_a_burst_as_well_as_small_frames() {
    let (server, client, _, _) = connect().await;
    assert!(submit(&server, 60, true, 4096) > 0);
    wait_for(&client, 60).await;
    check_frames(&client, &[60]);
    for (start, size) in [(61, 2048), (64, 96 * 1024)] {
        let began = std::time::Instant::now();
        for fid in start..start + 3 {
            assert!(submit(&server, fid, false, size) > 0);
        }
        wait_for(&client, start + 2).await;
        println!(
            "burst bytes={size} three_ready_us={}",
            began.elapsed().as_micros()
        );
        check_frames(&client, &[start, start + 1, start + 2]);
    }
}

async fn stalled_stream(prefix: usize) {
    let (server, client, _, _) = connect().await;
    assert!(submit(&server, 90, true, 2048) > 0);
    wait_for(&client, 90).await;
    check_frames(&client, &[90]);
    let wire = VideoStreamFrameHeader {
        track_id: 0,
        flags: VIDEO_FLAG_END_OF_FRAME,
        epoch_and_ltr: ((server.state.media_epoch.load(Acquire) & 15) << 4) as u8,
        reserved: 0,
        frame_id: 91,
        payload_len: 0,
        send_ts_us: 0,
    }
    .encode_frame_slices(&[], &[&[91u8; 4096]])
    .unwrap();
    let peer = server.state.streaming_client().unwrap();
    let mut stale = peer.conn.open_uni().await.unwrap();
    stale.write_all(&wire[..prefix]).await.unwrap();
    if prefix >= VideoStreamFrameHeader::WIRE_LEN {
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if client.reassembler.lock().unwrap().track_gates[&0]
                    .flights.iter().any(|f| f.0 == 91)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
    } else {
        tokio::time::sleep(Duration::from_millis(12)).await;
    }
    let began = std::time::Instant::now();
    assert!(submit(&server, 112, true, 4096) > 0);
    wait_for(&client, 112).await;
    println!(
        "stalled prefix={prefix} anchor_ready_us={}",
        began.elapsed().as_micros()
    );
    let _ = stale.write_all(&wire[prefix..]).await;
    let _ = stale.finish();
    assert!(submit(&server, 113, false, 2048) > 0);
    wait_for(&client, 113).await;
    check_frames(&client, &[112, 113]);
}

#[tokio::test]
async fn a_partial_body_does_not_block_a_recovery_keyframe() {
    stalled_stream(128).await;
}

#[tokio::test]
async fn a_partial_prefix_does_not_block_a_recovery_keyframe() {
    stalled_stream(2).await;
}

// Simulate a tethered link delivering headers as a burst and delaying the
// bodies of independent QUIC streams. No bytes or datagrams are lost.
#[tokio::test]
async fn lossless_hotspot_bursts_keep_the_earliest_prediction() {
    let (server, client, _, _) = connect().await;
    assert!(submit(&server, 1, true, 4096) > 0);
    wait_for(&client, 1).await;
    check_frames(&client, &[1]);
    let peer = server.state.streaming_client().unwrap();
    for i in 0..6 {
        let start = 2 + i * 8;
        let mut streams = vec![];
        for id in start..start + 8 {
            let wire = VideoStreamFrameHeader {
                track_id: 0, flags: VIDEO_FLAG_END_OF_FRAME,
                epoch_and_ltr: ((server.state.media_epoch.load(Acquire) & 15) << 4) as u8,
                reserved: 0, frame_id: id, payload_len: 0, send_ts_us: 0,
            }.encode_frame_slices(&[], &[&vec![id as u8; 96 * 1024]]).unwrap();
            let mut stream = peer.conn.open_uni().await.unwrap();
            stream.write_all(&wire[..128]).await.unwrap();
            streams.push((stream, wire));
        }
        tokio::time::sleep(Duration::from_millis(28)).await;
        for (mut stream, wire) in streams.into_iter().rev() {
            stream.write_all(&wire[128..]).await.expect("intact reference was locally cancelled");
            stream.finish().unwrap();
        }
        wait_for(&client, start + 7).await;
        check_frames(&client, &(start..start + 8).collect::<Vec<_>>());
    }
}

#[tokio::test]
async fn overload_refuses_tail_without_destroying_accepted_references() {
    let (server, client, _, _) = connect().await;
    assert!(submit(&server, 1, true, 4096) > 0);
    wait_for(&client, 1).await;
    check_frames(&client, &[1]);
    for fid in 2..=4 {
        assert!(submit(&server, fid, false, 96 * 1024) > 0);
    }
    assert_eq!(submit(&server, 5, false, 96 * 1024), 0);
    // Consume in submission order, before the queue-age guard is due.
    for expected in 2..=4 {
        wait_for(&client, expected).await;
        let frame = client.pop_reassembled_video_frame().unwrap();
        assert_eq!(frame.frame_id, expected);
        assert!(frame.payload.iter().all(|&b| b == expected as u8));
    }
    assert!(client.pop_reassembled_video_frame().is_none());
    assert!(submit(&server, 6, true, 8192) > 0);
    assert!(submit(&server, 7, false, 768 * 1024) > 0);
    assert_eq!(submit(&server, 8, false, 384 * 1024), 0);
    assert!(submit(&server, 9, true, 2048) > 0);
    wait_for(&client, 9).await;
    assert_eq!(
        client
            .received_reassembled_frames
            .lock()
            .unwrap()
            .back()
            .unwrap()
            .frame_id,
        9
    );
}

#[tokio::test]
async fn missing_reference_or_local_codec_rejection_requests_repair_without_a_new_session() {
    use crate::gcc::LossRecoveryAction;
    let (server, client, _, session) = connect().await;
    // check_frames consumes the queue without a decoder. Opt into the
    // synthetic decoder explicitly for this transport-only fixture.
    client.set_auto_confirm_ltr(true);
    let normal = server.poll_abr_decision();
    assert_eq!(normal.recovery_action, LossRecoveryAction::None);
    for id in [10, 20] {
        assert!(submit(&server, id, true, 4096) > 0);
        wait_for(&client, id).await;
        check_frames(&client, &[id]);
        assert!(!server.state.peer_received_anchor(session, id));
        if id == 10 {
            // Frame 11 never arrives. Later datagrams still arrived normally.
            assert!(submit(&server, 12, false, 1200) > 0);
        } else {
            // Codec reset while the network is quiet.
            assert!(client.request_video_repair());
            assert!(client.request_video_repair());
        }
        tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                if server.poll_abr_decision().recovery_action != LossRecoveryAction::None {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        assert!(server.state.peer_received_anchor(session, id));
        assert!(!server.state.peer_received_anchor(session + 1, id));
        assert!(!server.state.peer_received_anchor(session, id + 1));
        server.state.publish_media_sample(normal);
        assert_ne!(
            server.poll_abr_decision().recovery_action,
            LossRecoveryAction::None
        );
    }
    assert!(submit(&server, 30, true, 4096) > 0);
    wait_for(&client, 30).await;
    assert!(client.request_video_repair()); // Already queued, keep the replacement.
    check_frames(&client, &[30]);
    assert_eq!(
        server.poll_abr_decision().recovery_action,
        LossRecoveryAction::None
    );
}

#[tokio::test]
async fn late_repair_for_a_superseded_reference_does_not_retrigger_the_new_anchor() {
    use crate::gcc::LossRecoveryAction;
    let (server, _client, _, _) = connect().await;
    let peer = server.state.streaming_client().unwrap();
    let sender = peer.conn.stable_id();
    let mut repair = server.poll_abr_decision();
    repair.recovery_action = LossRecoveryAction::ColdStartIdrFallback;
    server.state.primary_anchor_admitted(&peer, 30);
    server.state.publish_peer_feedback(sender, repair, None);
    assert_eq!(server.poll_abr_decision().recovery_action, LossRecoveryAction::None);
    server.state.publish_peer_feedback(sender, repair, Some(20));
    assert_eq!(server.poll_abr_decision().recovery_action, LossRecoveryAction::None);
    server.state.publish_peer_feedback(sender, repair, Some(30));
    assert_eq!(server.poll_abr_decision().recovery_action, repair.recovery_action);
    server.state.primary_anchor_admitted(&peer, 31);
    peer.primary_anchor.lock().unwrap().as_mut().unwrap().2 -= Duration::from_millis(181);
    server.state.publish_peer_feedback(sender, repair, Some(30));
    assert_eq!(server.poll_abr_decision().recovery_action, repair.recovery_action);
}

#[test]
fn recovery_window_preserves_clean_start_and_reopens_after_congestion() {
    use crate::media_recovery::{RecoveryWindow, recovery_parity};
    let mut window = RecoveryWindow::default();
    assert!(window.can_probe(100_000, 40_000));
    assert_eq!(window.protection(100_000), 0);
    window.observe(110_000, 0.03, false);
    assert!(!window.can_probe(150_000, 50_000));
    assert!(window.protection(150_000) >= 4);
    assert!(window.can_probe(500_000, 50_000));
    assert_eq!(window.protection(500_000), 0);
    window.observe(600_000, 0.11, true);
    assert!(!window.can_probe(1_100_000, 500_000));
    assert!(!window.can_probe(1_300_000, 50_000));
    assert!(window.can_probe(1_300_000, 200_000));
    assert!(window.can_probe(2_700_000, 40_000));
    assert_eq!(recovery_parity(0, 50_000, 4_166, 10_000), 0);
    assert_eq!(recovery_parity(10, 50_000, 39_000, 10_000), 0);
    assert_eq!(recovery_parity(10, 50_000, 4_166, 512), 0);
    assert_eq!(recovery_parity(10, 50_000, 4_166, 10_000), 3);
    assert_eq!(recovery_parity(30, 50_000, 4_166, 10_000), 4);
}

#[tokio::test]
async fn datagram_only_video_observes_the_live_transport_without_waiting_for_an_idr() {
    let (server, client, _, _) = connect().await;
    let peer = server.state.streaming_client().unwrap();
    assert!(submit(&server, 1, true, 4096) > 0);
    wait_for(&client, 1).await;
    // Consume the IDR before the sampling interval. An unconsumed IDR
    // would intentionally age the decoder queue and break the chain.
    check_frames(&client, &[1]);
    let initial = peer.last_video_path_us.load(Acquire);
    let tiny = &[&[0u8; 128][..]][..];
    assert_eq!(server.state.video_fec(true, Some(0), 0, tiny), (0, 0));
    assert_eq!(server.state.video_fec(true, Some(1), 0, tiny), (0, 0));
    assert_eq!(server.state.video_fec(true, Some(1), 2, tiny), (1, 2));
    tokio::time::sleep(Duration::from_millis(65)).await;
    assert!(submit(&server, 2, false, 4096) > 0);
    assert!(peer.last_video_path_us.load(Acquire) > initial);
    wait_for(&client, 2).await;
    check_frames(&client, &[2]);
}

#[tokio::test]
async fn late_keyframe_cannot_roll_back_a_newer_video_base() {
    let (server, client, _, _) = connect().await;
    for id in [99, 121] {
        assert!(submit(&server, id, true, 1024) > 0);
        wait_for(&client, id).await;
        check_frames(&client, &[id]);
    }
    // Older than the normal eight-frame soft-reset threshold.
    assert!(submit(&server, 100, true, 1024) > 0);
    assert!(submit(&server, 122, false, 256) > 0);
    wait_for(&client, 122).await;
    tokio::time::sleep(Duration::from_millis(15)).await;
    check_frames(&client, &[122]);
}
