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

// The current-thread executor cannot run the worker until the first await.
#[tokio::test]
async fn expired_idr_discards_dependents_and_rearms_recovery_without_a_new_capture() {
    let (server, client, _, _) = connect().await;
    enqueue(&server, 10, true);
    enqueue(&server, 11, false);
    enqueue(&server, 12, false);
    let w = writer(&server);
    w.disp.queue.lock().unwrap()[0].queued_at -= Duration::from_secs(1);
    drain(&w).await;
    assert!(
        client
            .received_reassembled_frames
            .lock()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        server.state.network_debug.expired.load(Ordering::Relaxed),
        1
    );
    assert_eq!(server.uni_video_preempt_reset_count(), 2);
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::ColdStartIdrFallback
    );
    enqueue(&server, 13, true);
    drain(&w).await;
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::None
    );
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
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::None
    );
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
    assert_eq!(
        server.poll_track_recovery_action(0),
        LossRecoveryAction::None
    );
}
