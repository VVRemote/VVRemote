use super::*;
use crate::gcc::LossRecoveryAction;
use crate::server::VibeQuicServer;
use crate::tests_experiment_control::connect;

fn enqueue(server: &VibeQuicServer, id: u32, key: bool) {
    let flags = if key { VIDEO_FLAG_KEYFRAME } else { 0 };
    let (_, outcome) = server
        .send_video_frame_packetized(
            0,
            id,
            flags,
            false,
            None,
            0,
            None,
            &[],
            &[&vec![id as u8; 96 * 1024]],
        )
        .unwrap();
    assert!(outcome.used_uni_stream && outcome.total_wire_bytes > 0);
}

fn writer(server: &VibeQuicServer) -> Writer {
    let peer = server.state.streaming_client().unwrap();
    let disp = peer.uni_video.get(&0).unwrap().value().clone();
    Writer {
        conn: peer.conn.clone(),
        state: server.state.clone(),
        track: 0,
        disp,
    }
}

async fn drain(w: &Writer) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while w.disp.worker_running.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn only_admitted_frames_replace_ltr_and_clear_the_track_repair() {
    let (server, _client, _, _) = connect().await;
    let state = &server.state;
    // A single writable slot makes a premature overwrite observable.
    state.gcc.lock().unwrap().ltr_tracker.set_active_slots(1);
    let too_large = vec![0; crate::dgram_video::MAX_STREAM_VIDEO_FRAME_BYTES as usize + 1];
    for track in [0, 1] {
        let send = |id, flags, data: &[u8]| {
            server.send_video_frame_packetized(
                track, id, flags, true, None, 0, None, &[], &[data],
            )
        };
        let emitted = || {
            let tracker = if track == 0 {
                state.gcc.lock().unwrap().ltr_tracker.clone()
            } else {
                state.track_states.get(&track).unwrap().lock().unwrap().ltr_tracker.clone()
            };
            tracker.emitted_frame_for_slot(0)
        };
        // No await until all assertions. The queued IDR still protects its
        // reference set when the reliable repair tries to enter the queue.
        assert!(send(10, VIDEO_FLAG_KEYFRAME, &[1]).unwrap().1.total_wire_bytes > 0);
        assert_eq!(emitted(), Some(10));
        state.mark_local_uni_non_idr_drop_recovery(track);
        let pending = server.poll_track_recovery_action(track);
        assert_ne!(pending, LossRecoveryAction::None);
        let (_, rejected) = send(11, VIDEO_FLAG_LTR_REPAIR, &too_large[..96 * 1024]).unwrap();
        assert!(rejected.used_uni_stream && rejected.total_wire_bytes == 0);
        assert_eq!(emitted(), Some(10));
        assert_eq!(server.poll_track_recovery_action(track), pending);
        assert!(send(12, VIDEO_FLAG_KEYFRAME, &too_large).is_err());
        assert_eq!(emitted(), Some(10));
        assert_eq!(server.poll_track_recovery_action(track), pending);
        if track != 0 {
            assert!(state.track_states.get(&track).unwrap().lock().unwrap().pending_repair_requested);
        }
        assert!(send(13, VIDEO_FLAG_KEYFRAME, &[2]).unwrap().1.total_wire_bytes > 0);
        assert_eq!(server.poll_track_recovery_action(track), LossRecoveryAction::None);
        assert_eq!(emitted(), Some(13));
        let (_, datagram) = send(14, 0, &[3]).unwrap();
        assert!(!datagram.used_uni_stream && datagram.total_wire_bytes > 0);
        assert_eq!(emitted(), Some(14));
    }
}

// The current-thread executor cannot run the worker until the first await.
#[tokio::test]
async fn expired_idr_discards_dependents_and_rearms_recovery_without_a_new_capture() {
    let (server, client, _, _) = connect().await;
    let peer = server.state.streaming_client().unwrap();
    enqueue(&server, 10, true);
    assert!(peer.primary_anchor.lock().unwrap().is_some());
    enqueue(&server, 11, false);
    enqueue(&server, 12, false);
    let w = writer(&server);
    w.disp.queue.lock().unwrap()[0].queued_at -= Duration::from_secs(1);
    drain(&w).await;
    assert!(client.received_reassembled_frames.lock().unwrap().is_empty());
    assert!(peer.primary_anchor.lock().unwrap().is_none());
    assert_eq!(server.state.network_debug.expired.load(Ordering::Relaxed), 1);
    assert_eq!(server.uni_video_preempt_reset_count(), 2);
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::ColdStartIdrFallback
    );
    // Clearing primary_anchor also unblocks incoming peer repair feedback.
    let mut peer_repair = server.poll_abr_decision();
    peer_repair.recovery_action = LossRecoveryAction::ColdStartIdrFallback;
    server.state.latest_abr.write().unwrap().recovery_action = LossRecoveryAction::None;
    server
        .state
        .publish_peer_feedback(peer.conn.stable_id(), peer_repair, None);
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::ColdStartIdrFallback
    );
    enqueue(&server, 13, true);
    drain(&w).await;
    assert_eq!(server.poll_track_recovery_action(0), LossRecoveryAction::None);
}

#[tokio::test]
async fn open_uni_error_releases_serialization_lease_and_transport_failure_schedules_recovery() {
    let (server, client, _, _) = connect().await;
    let peer = server.state.streaming_client().unwrap();
    enqueue(&server, 40, true);
    enqueue(&server, 41, false);
    let w = writer(&server);
    let job = w.disp.queue.lock().unwrap().pop_front().unwrap();
    // Simulate a transport failure on a live connection (e.g. write error):
    // clears primary_anchor, flushes dependent P-frames, and schedules recovery.
    w.failed(&job, Failure::Transport);
    assert!(peer.primary_anchor.lock().unwrap().is_none());
    assert!(w.disp.queue.lock().unwrap().is_empty());
    assert_eq!(server.uni_video_preempt_reset_count(), 1);
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::ColdStartIdrFallback
    );

    // Exhaust peer uni-stream credit so conn.open_uni().await blocks, then close
    // from the client side so conn.open_uni().await returns Err(ConnectionError).
    let mut held = Vec::new();
    while let Ok(Ok(s)) = tokio::time::timeout(Duration::from_millis(5), peer.conn.open_uni()).await
    {
        held.push(s);
        if held.len() >= 512 {
            break;
        }
    }
    let cancel = Arc::new(tokio::sync::Notify::new());
    let mut fresh_job = job;
    fresh_job.queued_at = Instant::now();
    let dispatch_fut = w.dispatch(&fresh_job, Instant::now(), cancel);
    let closer = async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        client
            .connection
            .close(VarInt::from_u32(0), b"test-open-uni-error");
    };
    let (err, ()) = tokio::join!(dispatch_fut, closer);
    drop(held);
    assert!(matches!(err, Err(Failure::Transport)));
    assert!(!server.state.pacing_handle.is_video_uni_cwnd_elevated());
    drain(&w).await;
}

#[tokio::test]
async fn pushing_two_keyframes_into_unsent_queue_retains_only_newest_keyframe() {
    let (server, _client, _, _) = connect().await;
    enqueue(&server, 50, true);
    enqueue(&server, 51, true);
    let w = writer(&server);
    let queued: Vec<u32> = w
        .disp
        .queue
        .lock()
        .unwrap()
        .iter()
        .map(|j| j.frame_id)
        .collect();
    assert_eq!(queued, vec![51]);
    assert_eq!(server.uni_video_preempt_reset_count(), 1);
    drain(&w).await;
}

#[tokio::test]
async fn finished_non_idr_stream_resets_with_superseded_on_new_keyframe_and_new_epoch() {
    let (server, _client, _, _) = connect().await;
    let peer = server.state.streaming_client().unwrap();
    enqueue(&server, 60, true);
    let w = writer(&server);
    drain(&w).await;
    let base_resets = server.uni_video_preempt_reset_count();
    let epoch1 = server.state.media_epoch.load(Ordering::Acquire);
    let tail_pacing = Arc::new(crate::congestion::SharedGccPacingHandle::new(50_000));

    // Scenario 1: Finished non-IDR stream in await_ack resets on a new keyframe.
    let mut s1 = peer.conn.open_uni().await.unwrap();
    s1.write_all(&vec![0xAA; 64 * 1024]).await.unwrap();
    s1.finish().unwrap();
    let tail1 = w.disp.keyframe_tails.prediction(epoch1);
    let guard1 = tail_pacing.enter_video_uni_tail_ack();
    assert!(tail_pacing.is_video_uni_tail_ack_pending());
    enqueue(&server, 61, true);
    await_ack(
        s1,
        guard1,
        (Instant::now() + Duration::from_secs(1)).into(),
        tail1,
        server.state.uni_video_preempt_resets.clone(),
    )
    .await;
    assert_eq!(server.uni_video_preempt_reset_count(), base_resets + 1);
    assert!(!tail_pacing.is_video_uni_tail_ack_pending());
    drain(&w).await;

    // Scenario 2: Finished non-IDR stream in await_ack resets when a newer media_epoch arrives.
    let mut s2 = peer.conn.open_uni().await.unwrap();
    s2.write_all(&vec![0xBB; 64 * 1024]).await.unwrap();
    s2.finish().unwrap();
    let tail2 = w.disp.keyframe_tails.prediction(epoch1);
    let guard2 = tail_pacing.enter_video_uni_tail_ack();
    assert!(tail_pacing.is_video_uni_tail_ack_pending());
    server.state.media_epoch.fetch_add(1, Ordering::AcqRel);
    enqueue(&server, 62, false);
    await_ack(
        s2,
        guard2,
        (Instant::now() + Duration::from_secs(1)).into(),
        tail2,
        server.state.uni_video_preempt_resets.clone(),
    )
    .await;
    assert_eq!(server.uni_video_preempt_reset_count(), base_resets + 2);
    assert!(!tail_pacing.is_video_uni_tail_ack_pending());
    drain(&w).await;
}

#[tokio::test]
async fn old_epoch_and_reused_connection_never_emit_queued_frames_or_repair_the_new_session() {
    let (server, _client, _, _) = connect().await;
    let peer = server.state.streaming_client().unwrap();
    enqueue(&server, 20, true);
    let w = writer(&server);
    server.state.media_epoch.fetch_add(16, Ordering::AcqRel);
    drain(&w).await;
    enqueue(&server, 21, true);
    let sid = peer.media_session_id.fetch_add(1, Ordering::AcqRel);
    drain(&w).await;
    peer.media_session_id.store(sid, Ordering::Release);
    assert_eq!(server.uni_video_preempt_reset_count(), 2);
    assert_eq!(server.poll_track_recovery_action(0), LossRecoveryAction::None);
}

#[tokio::test]
async fn one_replacement_wakes_at_grace_and_preserves_its_own_predictions() {
    let (server, _client, _, _) = connect().await;
    enqueue(&server, 30, true);
    let w = writer(&server);
    // Simulate a blocked active writer. Keep its queue out of the real worker.
    let blocked = w.disp.queue.lock().unwrap().pop_front().unwrap();
    enqueue(&server, 31, true);
    enqueue(&server, 32, false);
    enqueue(&server, 33, true);
    enqueue(&server, 34, false);
    let fake = Writer {
        conn: w.conn.clone(),
        state: w.state.clone(),
        track: 0,
        disp: TrackUniVideoDispatcher::new(),
    };
    *fake.disp.queue.lock().unwrap() = std::mem::take(&mut *w.disp.queue.lock().unwrap());
    fake.disp.wake_notify.notify_one();
    let end = Instant::now() + Duration::from_millis(25);
    tokio::time::timeout(Duration::from_millis(250), fake.replacement(&blocked, end))
        .await
        .unwrap();
    assert!(Instant::now() >= end);
    fake.failed(&blocked, Failure::Expired);
    assert_eq!(
        fake.disp
            .queue
            .lock()
            .unwrap()
            .iter()
            .map(|x| x.frame_id)
            .collect::<Vec<_>>(),
        vec![33, 34]
    );
    assert_eq!(server.poll_track_recovery_action(0), LossRecoveryAction::None);
}

#[test]
fn pre_encode_pressure_protects_fresh_bursts_and_scales_with_rate() {
    let check = |us, bytes, fps: u32, kbps| {
        prediction_wait_exceeded(Duration::from_micros(us), bytes, fps * 100, kbps)
    };
    // One 96 KiB prediction drains in ~7.9ms at 100 Mbps, ~39ms at 20 Mbps.
    assert!(!check(6_000, 96 * 1024, 144_u32, 20_000));
    assert!(!check(10_000, 96 * 1024, 120, 150_000));
    assert!(check(10_000, 96 * 1024, 120, 20_000));
    assert!(!check(10_000, 96 * 1024, 60, 20_000));
    assert!(check(20_000, 96 * 1024, 60, 20_000));
    assert!(!check(10_000, 96 * 1024, 120, 0));
    assert!(check(18_000, 1, 120, 0));
    assert!(!check(33_000, 120 * 1024, 30, 5_000));
    assert!(check(85_000, 1, 15, 0));
}

#[test]
fn datagram_pressure_is_bounded_and_releases_on_drain() {
    assert!(!datagram_pressure(0, 14400, 0));
    assert!(!datagram_pressure(115_200, 14400, 10_000));
    // 115.2 Mbps at 144 fps corresponds to 100000 bytes per frame.
    assert!(!datagram_pressure(199_999, 14400, 115_200));
    assert!(datagram_pressure(200_000, 14400, 115_200));
    assert!(!datagram_pressure(200_000, 6000, 115_200));
    assert!(datagram_pressure(200_000, 14400, 50_000));
    assert!(!datagram_pressure(100_000, 14400, 50_000));
    assert!(datagram_pressure(DELTA_BURST_BYTES, 1500, 250_000));
}
