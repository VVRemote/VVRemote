use super::*;

const MS: Duration = Duration::from_millis(1);

#[test]
fn cancelled_writes_neither_extend_nor_revoke_overlapping_serialization_leases() {
    let handle = Arc::new(SharedGccPacingHandle::new(80_000));
    let cancelled = handle.enter_video_write(64 * 1024);
    assert!(handle.is_video_uni_cwnd_elevated());
    drop(cancelled);
    assert!(!handle.is_video_uni_cwnd_elevated());
    assert!(!handle.is_video_uni_tail_ack_pending());

    let pending = handle.enter_video_write(256 * 1024);
    let accepted = handle.enter_video_write(32 * 1024);
    let deadline = accepted.lease_until_ns;
    let ack = accepted.finished();
    drop(pending);
    assert_eq!(handle.active_video_uni_stream_count(), 0);
    assert_eq!(handle.video_uni_cwnd_lease_until_ns.load(Ordering::Acquire), deadline);
    assert!(handle.is_video_uni_tail_ack_pending());
    drop(ack);
    assert!(!handle.is_video_uni_tail_ack_pending());
}

#[test]
fn ack_batches_and_large_frames_respect_the_loss_window() {
    for (persistent, factor) in [(false, 85), (true, 70)] {
        let handle = Arc::new(SharedGccPacingHandle::new(80_000));
        let mut ctrl = VibePacedCeilingController::new(handle.clone(), 1_400);
        let start = Instant::now();
        let event = start + MS * 100;
        ctrl.acknowledge(event, start, 1200, MS * 100);
        let before = ctrl.window();
        ctrl.on_congestion_event(event, start, persistent, 1200);
        let reduced = before * factor / 100;
        assert_eq!(ctrl.window(), reduced);
        for _ in 0..16 {
            ctrl.acknowledge(event + MS, start, 1200, MS * 100);
            assert_eq!(ctrl.window(), reduced);
        }
        let video = handle.enter_video_uni_stream();
        assert!(handle.connection_window(100_000) > reduced);
        assert_eq!(ctrl.window(), reduced);
        ctrl.acknowledge(event + MS * 99, event + MS, 1200, MS * 120);
        assert_eq!(ctrl.window(), reduced);
        ctrl.on_congestion_event(event + MS * 99, start, persistent, 1200);
        assert_eq!(ctrl.window(), reduced);
        drop(video);
        // A straggler sent before the event cannot release the backoff.
        ctrl.acknowledge(event + MS * 101, start, 1200, MS * 100);
        assert_eq!(ctrl.window(), reduced);
        ctrl.acknowledge(event + MS * 102, event + MS, 1200, MS * 100);
        assert_eq!(ctrl.window(), before);
    }
}

#[test]
fn congestion_during_video_lease_keeps_the_backoff_and_the_minimum() {
    let handle = Arc::new(SharedGccPacingHandle::new(80_000));
    let mut ctrl = VibePacedCeilingController::new(handle.clone(), 1_200);
    let t = Instant::now();
    let video = handle.enter_video_uni_stream();
    ctrl.on_congestion_event(t + MS, t, false, 0);
    assert_eq!(ctrl.window(), handle.connection_window(20_000) * 85 / 100);
    ctrl.on_congestion_event(t + MS * 2, t, true, 1200);
    assert_eq!(ctrl.window(), handle.connection_window(20_000) * 70 / 100);
    drop(video);
    handle.update_recommended_kbps(2_000);
    ctrl.acknowledge(t + MS * 3, t, 1200, MS);
    ctrl.on_congestion_event(t + MS * 4, t + MS * 3, true, 1200);
    assert_eq!(ctrl.window(), MIN_CWND_BYTES);
}

#[test]
fn old_packets_and_unrelated_connections_cannot_validate_a_new_path() {
    let handle = Arc::new(SharedGccPacingHandle::new(100_000));
    let mut ctrl = VibePacedCeilingController::new(handle.clone(), 1200);
    let mut auxiliary = VibePacedCeilingController::new(handle.clone(), 1200);
    let original_window = ctrl.window();
    handle.begin_migration(Some(ctrl.path_token.clone()));
    let cutover = handle.migration.lock().unwrap().started.unwrap();
    let old = cutover - MS;
    let new = cutover + MS;
    let now = cutover + MS * 20;
    assert!(ctrl.window() < original_window);
    ctrl.acknowledge(now, old, 50_000, MS * 200);
    ctrl.acknowledge(now, cutover, 50_000, MS * 200);
    ctrl.on_congestion_event(now, old, true, 1200);
    assert_eq!(handle.transport_congestion_events(), 0);
    assert_eq!(ctrl.current_srtt_us(), POST_HANDOVER_MIN_FLOOR_SRTT_US);
    auxiliary.acknowledge(now, new, 50_000, MS);
    ctrl.acknowledge(now, new, MIGRATION_VERIFIED_CREDIT_MIN_BYTES - 1, MS);
    ctrl.acknowledge(now, old, 1200, MS);
    assert!(handle.is_migration_clamp_active());
    assert!(!handle.is_migration_path_validated());
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 18_000);
    // Quinn clones the controller on a port-only NAT rebind.
    let mut cloned = ctrl.clone();
    cloned.acknowledge(now, new, 1, MS);
    assert!(handle.is_migration_path_validated());
    assert!(handle.is_migration_clamp_active());
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 18_000);
    assert!(handle.note_post_migration_feedback_confirmed());
    assert!(!handle.is_migration_clamp_active());
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 100_000);
}

#[test]
fn on_ack_rejects_pre_migration_packets_and_requires_gate_b_feedback() {
    let handle = Arc::new(SharedGccPacingHandle::new(80_000));
    let mut ctrl = VibePacedCeilingController::new(handle.clone(), 1_200);

    let pre_sent = Instant::now();
    ctrl.acknowledge(pre_sent + MS * 4, pre_sent, 1_200, MS * 4);
    assert_eq!(ctrl.current_srtt_us(), 4_000);

    // Enter post-migration clamp (18,000 kbps cap, 1.10x slack).
    let pre_mig_sent = Instant::now();
    std::thread::sleep(MS * 2);
    handle.enter_migration_unvalidated_clamp(4_000);
    let post_mig_sent = Instant::now() + MS * 2;
    let ack_now = post_mig_sent + MS * 10;

    // 1. Pre-migration ACKs (>= 2,400 B) must add zero credit, keep clamp active,
    //    keep path unvalidated, and keep srtt_us floored at POST_HANDOVER_MIN_FLOOR_SRTT_US.
    ctrl.acknowledge(ack_now, pre_mig_sent, 2_400, MS * 4);
    assert!(handle.is_migration_clamp_active());
    assert!(!handle.is_migration_path_validated());
    assert_eq!(
        handle.effective_encoder_bitrate_kbps(),
        MIGRATION_UNVALIDATED_CAP_KBPS as u32
    );
    assert_eq!(
        handle.pacing_burst_slack_x100(),
        VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100
    );
    assert_eq!(ctrl.current_srtt_us(), POST_HANDOVER_MIN_FLOOR_SRTT_US);

    // 2. Post-migration ACKs (>= 2,400 B) satisfy Gate A (path validated) ONLY,
    //    keeping the clamp active until Gate B (0x04 feedback) confirms.
    ctrl.acknowledge(ack_now, post_mig_sent, 2_400, MS * 4);
    assert!(handle.is_migration_path_validated());
    assert!(handle.is_migration_clamp_active());
    assert_eq!(
        handle.effective_encoder_bitrate_kbps(),
        MIGRATION_UNVALIDATED_CAP_KBPS as u32
    );
    assert_eq!(
        handle.pacing_burst_slack_x100(),
        VspScreamPacingPolicy::TIGHT_OVERUSE_OR_CLAMP_SLACK_X100
    );
    assert_eq!(ctrl.current_srtt_us(), POST_HANDOVER_MIN_FLOOR_SRTT_US);

    // 3. Gate B confirmation releases the clamp and restores steady 1.35x slack.
    assert!(handle.note_post_migration_feedback_confirmed());
    assert!(!handle.is_migration_clamp_active());
    assert!(handle.is_migration_path_validated());
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 80_000);
    assert_eq!(
        handle.pacing_burst_slack_x100(),
        VspScreamPacingPolicy::STEADY_DIRECT_PACING_SLACK_X100
    );
}

#[test]
fn on_ack_releases_clamp_after_gate_b_feedback_already_confirmed() {
    let handle = Arc::new(SharedGccPacingHandle::new(80_000));
    let mut ctrl = VibePacedCeilingController::new(handle.clone(), 1_200);

    let pre_mig_sent = Instant::now();
    std::thread::sleep(MS * 2);
    handle.enter_migration_unvalidated_clamp(4_000);
    let post_mig_sent = Instant::now() + MS * 2;
    let ack_now = post_mig_sent + MS * 15;

    // Gate B arrives first (0x04 feedback), but Gate A is not yet satisfied.
    assert!(!handle.note_post_migration_feedback_confirmed());
    assert!(handle.is_migration_clamp_active());
    assert!(!handle.is_migration_path_validated());

    // Pre-migration ACK must still not satisfy Gate A.
    ctrl.acknowledge(ack_now, pre_mig_sent, 2_400, MS * 15);
    assert!(handle.is_migration_clamp_active());
    assert!(!handle.is_migration_path_validated());

    // Post-migration ACK satisfies Gate A and completes dual-gate unclamp.
    ctrl.acknowledge(ack_now, post_mig_sent, 2_400, MS * 15);
    assert!(handle.is_migration_path_validated());
    assert!(!handle.is_migration_clamp_active());
    assert_eq!(handle.effective_encoder_bitrate_kbps(), 80_000);
    assert_eq!(
        handle.pacing_burst_slack_x100(),
        VspScreamPacingPolicy::STEADY_DIRECT_PACING_SLACK_X100
    );
}

#[test]
fn stale_path_response_and_feedback_cannot_clear_a_later_generation() {
    let handle = Arc::new(SharedGccPacingHandle::new(100_000));
    let mut ctrl = VibePacedCeilingController::new(handle.clone(), 1200);
    handle.begin_migration(Some(ctrl.path_token.clone()));
    let old = handle.migration_generation();
    let first = handle.migration.lock().unwrap().started.unwrap();
    ctrl.acknowledge(first + MS * 2, first + MS, 2100, MS);
    handle.begin_migration(Some(ctrl.path_token.clone()));
    let current = handle.migration_generation();
    assert_ne!(old, current);
    assert!(!handle.mark_validated_for_generation(old));
    assert!(!handle.note_feedback_for_generation(old));
    assert!(!handle.is_migration_path_validated());
    handle.note_migration_probe_credit(100);
    assert!(!handle.is_migration_path_validated());
    assert!(!handle.mark_validated_for_generation(current));
    assert!(handle.is_migration_clamp_active());
    assert!(handle.note_feedback_for_generation(current));
    assert!(!handle.is_migration_clamp_active());
}
