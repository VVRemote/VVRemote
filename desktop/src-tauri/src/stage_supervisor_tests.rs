use super::*;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(unix)]
use std::time::Duration;

fn sample_request(pin: &str) -> StageLaunchRequest {
    StageLaunchRequest {
        target_endpoint: "192.0.2.7:47999".into(),
        client_ed25519_pubkey_hex: "1".repeat(64),
        client_pkcs8_hex: "test-only".into(),
        pinned_server_ed25519_hex: pin.into(),
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        target_max_bitrate_kbps: 20000,
        display_index: 0,
        enable_hdr10: false,
        enable_duplex_mic: false,
        target_supports_vsp1: true,
        easytier_pipe_json: "{}".into(),
    }
}

#[cfg(unix)]
fn write_mock_worker_script(name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::fs::PermissionsExt;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "vvremote-stage-sup-{}-{name}-{unique}",
        std::process::id()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .expect("new private mock-worker directory");
    let script = dir.join("vv-stage-worker");
    // Pad > 1024 bytes so StageSupervisor::find_worker accepts it as a real binary.
    let padding = "# ".to_string() + &"x".repeat(1100);
    let content = format!("#!/bin/sh\n{padding}\n{body}\n");
    std::fs::write(&script, content).expect("write mock worker script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod mock worker");
    script
}

#[cfg(unix)]
#[tokio::test]
async fn single_flight_rejects_concurrent_launch_without_spawning_second_worker() {
    let script = write_mock_worker_script(
        "single-flight",
        r#"echo spawn >> "$0.count"
cat >/dev/null
echo '{"event":"STAGE_READY"}'
sleep 0.35
exit 0"#,
    );
    let count_file = script.with_extension("count");
    let sup = Arc::new(StageSupervisor::new(Some(script.clone())));
    let host_fp = "a".repeat(64);
    let remote_fp = "b".repeat(64);
    let ready_calls = Arc::new(AtomicUsize::new(0));

    let sup1 = sup.clone();
    let ready1 = ready_calls.clone();
    let fp1 = host_fp.clone();
    let req1 = sample_request(&remote_fp);
    let first = tokio::spawn(async move {
        sup1.launch_stage_session(req1, &fp1, false, move || {
            ready1.fetch_add(1, Ordering::SeqCst);
        })
        .await
    });

    // Wait until first worker is active and streaming.
    let mut active_pid = None;
    for _ in 0..50 {
        let st = sup.status();
        if st.phase == StageLifecyclePhase::StreamingZeroWebview && st.active_worker_pid.is_some() {
            active_pid = st.active_worker_pid;
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let pid1 = active_pid.expect("first worker should reach StreamingZeroWebview with PID");

    // Second concurrent launch must be rejected without spawning or reopening lobby.
    let second_ready = Arc::new(AtomicUsize::new(0));
    let second_ready_c = second_ready.clone();
    let second = sup
        .launch_stage_session(sample_request(&remote_fp), &host_fp, false, move || {
            second_ready_c.fetch_add(1, Ordering::SeqCst);
        })
        .await;
    assert_eq!(second.phase, StageLifecyclePhase::StreamingZeroWebview);
    assert_eq!(second.active_worker_pid, Some(pid1));
    assert!(!second.should_reopen_lobby_webview());
    assert_eq!(second_ready.load(Ordering::SeqCst), 0);

    let first_outcome = first.await.expect("first launch task");
    assert_eq!(first_outcome.phase, StageLifecyclePhase::ExitedCleanly);
    assert_eq!(first_outcome.active_worker_pid, None);
    assert!(first_outcome.should_reopen_lobby_webview());
    assert_eq!(ready_calls.load(Ordering::SeqCst), 1);

    let spawns = std::fs::read_to_string(&count_file).unwrap_or_default();
    assert_eq!(
        spawns.lines().count(),
        1,
        "only one worker process must spawn"
    );
    let _ = std::fs::remove_file(&count_file);
    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

#[test]
fn stale_worker_exit_never_clears_active_pid_or_status() {
    let sup = StageSupervisor::default();
    let key = "bc".repeat(32);
    let mut first = sup.reserve_launch(&mut sample_request(&key)).unwrap();
    assert!(first.attach(Some(1111)));
    sup.cancel_stage_launch();
    let mut second = sup.reserve_launch(&mut sample_request(&key)).unwrap();
    assert!(second.attach(Some(2222)));
    assert_eq!(second.ready(), Some(false));

    // Stale generation exit must be ignored.
    let after_stale_gen = first.finish(
        Some(1111),
        WorkerExit {
            code: -1,
            ..Default::default()
        },
    );
    assert_eq!(
        after_stale_gen.phase,
        StageLifecyclePhase::StreamingZeroWebview
    );
    assert_eq!(after_stale_gen.active_worker_pid, Some(2222));
    assert!(after_stale_gen.security_alert_banner.is_none());
    assert!(!after_stale_gen.should_reopen_lobby_webview());

    // Matching generation but mismatched PID must also be ignored.
    let after_wrong_pid = second.finish(
        Some(9999),
        WorkerExit {
            code: -1,
            ..Default::default()
        },
    );
    assert_eq!(
        after_wrong_pid.phase,
        StageLifecyclePhase::StreamingZeroWebview
    );
    assert_eq!(after_wrong_pid.active_worker_pid, Some(2222));

    // Matching generation + PID updates cleanly and uses plain-language alert without raw code.
    let after_match = second.finish(
        Some(2222),
        WorkerExit {
            code: 42,
            ..Default::default()
        },
    );
    assert_eq!(after_match.phase, StageLifecyclePhase::Failed);
    assert_eq!(after_match.active_worker_pid, None);
    assert_eq!(after_match.last_exit_code, 42);
    assert!(after_match.should_reopen_lobby_webview());
    let banner = after_match
        .security_alert_banner
        .expect("plain-language banner");
    assert!(
        !banner.contains("42"),
        "banner must not expose raw exit code: {banner}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_stage_launch_during_handshake_kills_worker_and_resets_idle() {
    let script = write_mock_worker_script("cancel-handshake", "cat >/dev/null\nexec sleep 10");
    let sup = Arc::new(StageSupervisor::new(Some(script.clone())));
    let host_fp = "a".repeat(64);
    let remote_fp = "c".repeat(64);
    let ready_calls = Arc::new(AtomicUsize::new(0));

    let sup_task = sup.clone();
    let ready_c = ready_calls.clone();
    let fp_c = host_fp.clone();
    let launch_handle = tokio::spawn(async move {
        sup_task
            .launch_stage_session(sample_request(&remote_fp), &fp_c, false, move || {
                ready_c.fetch_add(1, Ordering::SeqCst);
            })
            .await
    });

    let mut spawned_pid = None;
    for _ in 0..50 {
        let st = sup.status();
        if st.phase == StageLifecyclePhase::Handshaking && st.active_worker_pid.is_some() {
            spawned_pid = st.active_worker_pid;
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        spawned_pid.is_some(),
        "worker should spawn during handshake"
    );

    let cancelled = sup.cancel_stage_launch();
    assert_eq!(cancelled.phase, StageLifecyclePhase::Idle);
    assert_eq!(cancelled.active_worker_pid, None);
    assert!(cancelled.security_alert_banner.is_none());

    let outcome = tokio::time::timeout(Duration::from_secs(3), launch_handle)
        .await
        .expect("cancelled launch should terminate quickly")
        .expect("join launch task");
    assert_eq!(outcome.phase, StageLifecyclePhase::Idle);
    assert_eq!(outcome.active_worker_pid, None);
    assert!(outcome.security_alert_banner.is_none());
    assert_eq!(ready_calls.load(Ordering::SeqCst), 0);

    let _ = std::fs::remove_dir_all(script.parent().unwrap());
}

#[test]
fn cancel_while_resolving_local_configuration_invalidates_the_launch() {
    let sup = StageSupervisor::default();
    let key = "de".repeat(32);
    let mut first = sup.reserve_launch(&mut sample_request(&key)).unwrap();
    assert!(sup.reserve_launch(&mut sample_request(&key)).is_err());
    let status = sup.cancel_stage_launch();
    assert_eq!(status.phase, StageLifecyclePhase::Idle);
    assert!(first.cancel_rx.try_recv().is_ok());
    let mut second = sup.reserve_launch(&mut sample_request(&key)).unwrap();
    assert_ne!(first.generation, second.generation);
    let status = first.finish(
        None,
        WorkerExit {
            code: 42,
            ..Default::default()
        },
    );
    assert_eq!(status.phase, StageLifecyclePhase::Handshaking);
    assert_eq!(
        second.cancel_rx.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
}
