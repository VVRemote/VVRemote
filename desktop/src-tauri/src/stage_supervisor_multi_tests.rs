use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn make_req(endpoint: &str, host_key: &str) -> StageLaunchRequest {
    StageLaunchRequest {
        target_endpoint: endpoint.into(),
        client_ed25519_pubkey_hex: "aa".repeat(32),
        client_pkcs8_hex: "secret-pkcs8".into(),
        pinned_server_ed25519_hex: host_key.into(),
        app_id: 1,
        width: 1920,
        height: 1080,
        fps_x100: 6000,
        target_max_bitrate_kbps: 40000,
        display_index: 0,
        enable_hdr10: false,
        enable_duplex_mic: false,
        target_supports_vsp1: true,
        easytier_pipe_json: String::new(),
    }
}

#[tokio::test]
async fn concurrent_distinct_hosts_and_duplicate_guard() {
    let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from(
        "/nonexistent/worker",
    ))));
    let (host_a, host_b, local_fp) = ("11".repeat(32), "22".repeat(32), "99".repeat(32));
    let (closed, last_exit) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let c1 = Arc::clone(&closed);
    let st1 = sup
        .start_stage_session(
            make_req("192.0.2.10:47999", &host_a),
            &local_fp,
            true,
            true,
            move |keep| {
                if !keep {
                    c1.fetch_add(1, Ordering::SeqCst);
                }
            },
            |_, _| {},
        )
        .await;
    assert!(st1.active_sessions.len() == 1 && st1.active_sessions[0].host_pubkey_hex == host_a);
    assert!(
        st1.keep_workbench_open
            && !st1.webview_destroyed_for_zero_ram
            && closed.load(Ordering::SeqCst) == 0
    );
    let ex = Arc::clone(&last_exit);
    let st2 = sup
        .start_stage_session(
            make_req("192.0.2.11:47999", &host_b),
            &local_fp,
            true,
            true,
            |_| {},
            move |is_last, _| {
                if is_last {
                    ex.store(true, Ordering::SeqCst);
                }
            },
        )
        .await;
    assert!(st2.active_sessions.len() == 2 && sup.active_session_count() == 2);
    let st_dup = sup
        .start_stage_session(
            make_req("192.0.2.10:47999", &host_a),
            &local_fp,
            true,
            true,
            |_| {},
            |_, _| {},
        )
        .await;
    assert!(st_dup.active_sessions.len() == 2 && sup.focus_session(&host_a).is_some());
    let st_after_a = sup.disconnect_session(&host_a);
    assert!(
        st_after_a.active_sessions.len() == 1
            && st_after_a.active_sessions[0].host_pubkey_hex == host_b
            && st_after_a.phase == StageLifecyclePhase::StreamingZeroWebview
            && !last_exit.load(Ordering::SeqCst)
    );
    let st_after_b = sup.disconnect_session(&host_b);
    assert!(
        st_after_b.active_sessions.is_empty()
            && st_after_b.phase == StageLifecyclePhase::ExitedCleanly
            && last_exit.load(Ordering::SeqCst)
    );
}

#[tokio::test]
async fn webview_teardown_runs_only_when_keep_workbench_open_is_false() {
    let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from(
        "/nonexistent/worker",
    ))));
    let (host_a, local_fp, torn_down) = (
        "33".repeat(32),
        "99".repeat(32),
        Arc::new(AtomicBool::new(false)),
    );
    let flag = Arc::clone(&torn_down);
    let st = sup
        .start_stage_session(
            make_req("192.0.2.12:47999", &host_a),
            &local_fp,
            true,
            false,
            move |keep| {
                if !keep {
                    flag.store(true, Ordering::SeqCst);
                }
            },
            |_, _| {},
        )
        .await;
    assert!(
        torn_down.load(Ordering::SeqCst)
            && st.webview_destroyed_for_zero_ram
            && !st.keep_workbench_open
    );
    sup.disconnect_session(&host_a);
}
