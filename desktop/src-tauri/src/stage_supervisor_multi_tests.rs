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

#[tokio::test]
async fn simultaneous_direct_and_workbench_launch_reserve_one_pin_before_lookup() {
    let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from(
        "/nonexistent/worker",
    ))));
    let pin = "cb".repeat(32);
    let other = "34".repeat(32);
    let ready = AtomicUsize::new(0);
    let mut req = make_req("192.0.2.1:47999", &pin);
    let slot = sup.reserve_launch(&mut req).unwrap();
    let (duplicate, distinct, first) = tokio::join!(
        biased;
        sup.start_stage_session(
            make_req("192.0.2.2:47999", &pin.to_uppercase()), "", true, false,
            |_| panic!("duplicate callback"), |_,_| panic!("duplicate exit")
        ),
        sup.start_stage_session(
            make_req("192.0.2.1:47999", &other), "", true, true, |_| {}, |_,_| {}
        ),
        sup.launch_reserved(slot, req, "", true, || {
            ready.fetch_add(1, Ordering::SeqCst);
        }),
    );
    assert_eq!(duplicate.active_sessions.len(), 1);
    assert_eq!(duplicate.active_sessions[0].host_pubkey_hex, pin);
    assert_eq!(
        duplicate.active_sessions[0].phase,
        StageLifecyclePhase::Handshaking
    );
    assert!(duplicate.active_sessions[0].pid.is_none());
    assert_eq!(ready.load(Ordering::SeqCst), 1);
    assert!(
        distinct
            .active_sessions
            .iter()
            .any(|s| s.host_pubkey_hex == other)
    );
    assert!(!first.should_reopen_lobby_webview());
    assert_eq!(sup.active_session_count(), 1);
    let blocked = sup
        .launch_stage_session(make_req("192.0.2.3:47999", &other), "", true, || {
            panic!("duplicate direct")
        })
        .await;
    assert_eq!(blocked.revision, sup.status().revision);
    assert_eq!(blocked.phase, StageLifecyclePhase::StreamingZeroWebview);
    sup.disconnect_session(&other);
}

#[test]
fn racing_same_identity_reservations_have_exactly_one_owner() {
    let sup = StageSupervisor::default();
    let gate = std::sync::Barrier::new(4);
    let pin = "ad".repeat(32);
    let tickets = std::thread::scope(|scope| {
        let workers: Vec<_> = (1..=4)
            .map(|n| {
                let mut req = make_req(&format!("192.0.2.{n}:47999"), &pin);
                let gate = &gate;
                let sup = &sup;
                scope.spawn(move || {
                    gate.wait();
                    sup.reserve_launch(&mut req)
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(tickets.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(sup.active_session_count(), 1);
    drop(tickets);
    assert_eq!(sup.status().phase, StageLifecyclePhase::Idle);
    assert!(sup.reserve_launch(&mut make_req("route", &pin)).is_ok());
}

#[test]
fn targeted_cancellation_and_old_events_never_touch_replacement_or_other_hosts() {
    let sup = StageSupervisor::default();
    let (pin, second, third) = ("ba".repeat(32), "d2".repeat(32), "fa".repeat(32));
    let mut old = sup.reserve_launch(&mut make_req("route", &pin)).unwrap();
    let id = sup.status().active_sessions[0].session_id.clone();
    let other = sup.reserve_launch(&mut make_req("route", &second)).unwrap();
    let latest = sup.reserve_launch(&mut make_req("route", &third)).unwrap();
    let cancelled = sup.cancel_pending(Some(&id));
    assert_eq!(cancelled.active_sessions.len(), 2);
    assert!(!old.is_current());
    assert!(other.is_current() && latest.is_current());
    assert_eq!(sup.cancel_stage_launch().active_sessions.len(), 1);
    assert!(other.is_current() && !latest.is_current());
    let replacement = sup
        .reserve_launch(&mut make_req("new-route", &pin))
        .unwrap();
    sup.set_keep_workbench_open(true);
    assert_eq!(replacement.ready(), Some(true));
    other.progress(StageProgressInfo {
        phase: "quic_handshake".into(),
        elapsed_ms: 42,
    });
    let revision = sup.status().revision;
    assert!(revision > cancelled.revision);
    assert_eq!(sup.cancel_pending(Some(&pin)).revision, revision);
    assert_eq!(sup.disconnect_session(&id).revision, revision);
    assert!(!old.attach(Some(1)));
    assert_eq!(old.ready(), None);
    old.progress(StageProgressInfo {
        phase: "mesh_route_discovery".into(),
        elapsed_ms: 7,
    });
    old.finish(
        None,
        WorkerExit {
            code: -403,
            ..Default::default()
        },
    );
    drop(old);
    let active = sup.status();
    assert_eq!(active.revision, revision);
    assert_eq!(active.active_sessions.len(), 2);
    assert_eq!(active.progress.unwrap().elapsed_ms, 42);
    assert!(active.security_alert_banner.is_none());
    assert!(sup.cancel_pending(Some(&second)).progress.is_none());
    assert!(replacement.is_current());
    assert_eq!(
        sup.status().phase,
        StageLifecyclePhase::StreamingZeroWebview
    );
}

#[tokio::test]
async fn dropping_a_pending_launch_and_lookup_failure_both_release_the_pin() {
    let sup = Arc::new(StageSupervisor::new(Some(PathBuf::from(
        "/nonexistent/worker",
    ))));
    let pin = "c1".repeat(32);
    {
        let launch = async {
            let _slot = sup.reserve_launch(&mut make_req("route", &pin)).unwrap();
            std::future::pending::<()>().await;
        };
        tokio::pin!(launch);
        tokio::select! {
            biased;
            _ = &mut launch => panic!("lookup did not yield"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(sup.active_session_count(), 1);
    }
    assert_eq!(sup.status().phase, StageLifecyclePhase::Idle);
    let other = sup
        .reserve_launch(&mut make_req("route", &"cd".repeat(32)))
        .unwrap();
    other.ready();
    let failed = sup
        .start_stage_session(
            make_req("route", &pin),
            "",
            false,
            true,
            |_| panic!("ready"),
            |last, code| {
                assert!(!last);
                assert_eq!(code, VIBE_ERR_EINVAL);
            },
        )
        .await;
    assert_eq!(failed.phase, StageLifecyclePhase::StreamingZeroWebview);
    assert_eq!(failed.active_sessions.len(), 1);
    assert_eq!(failed.retry_target, Some((pin.clone(), 1)));
    assert!(failed.security_alert_banner.is_some());
    assert!(sup.reserve_launch(&mut make_req("retry", &pin)).is_ok());
}

fn verified_card(key: &str, endpoint: &str) -> crate::fleet_discovery::FleetDeviceCard {
    crate::fleet_discovery::FleetDeviceCard {
        device_id: key.into(),
        display_name: "Studio".into(),
        os_family: "linux".into(),
        endpoint: endpoint.into(),
        ed25519_pubkey_hex: key.into(),
        route_badge: crate::fleet_discovery::FleetRouteBadge::LanDirect,
        rtt_ms: 0,
        gpu_encoder: String::new(),
        max_resolution: String::new(),
        max_fps: 60,
        hdr10_capable: false,
        paired: true,
        is_self_host: false,
        connectable: true,
        apps: vec![],
    }
}

fn store_dir() -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("vvremote-stage-{}-{unique}", std::process::id()))
}

#[test]
fn independent_supervisors_share_only_the_same_paired_host_lock() {
    let dir = store_dir();
    let store = Arc::new(crate::local_store::LocalDesktopStore::open(dir.clone()));
    let (pin, other) = ("1d".repeat(32), "2c".repeat(32));
    store.save_verified_host(verified_card(&pin, "route"));
    store.save_verified_host(verified_card(&other, "route2"));
    let direct = StageSupervisor::with_store(store.clone());
    let gui = StageSupervisor::with_store(Arc::new(crate::local_store::LocalDesktopStore::open(
        dir.clone(),
    )));
    let mut request = make_req("route", &pin);
    let mut alias = make_req("new-route", &pin.to_uppercase());
    let mut old = direct.reserve_launch(&mut request).unwrap();
    for _ in 0..2 {
        let denied = gui.reserve_launch(&mut alias).err().unwrap();
        assert_eq!(denied.last_exit_code, VIBE_ERR_EINVAL);
        assert!(denied.pairing_target.is_none());
    }
    assert!(gui.reserve_launch(&mut make_req("route2", &other)).is_ok());
    direct.cancel_stage_launch();
    let mut next = gui.reserve_launch(&mut alias).unwrap();
    old.finish(None, WorkerExit::default());
    drop(old);
    assert!(direct.reserve_launch(&mut request).is_err());
    assert!(next.attach(Some(1)));
    gui.disconnect_session(&pin);
    assert!(
        direct.reserve_launch(&mut request).is_err(),
        "child has not been reaped"
    );
    drop(next);
    assert!(direct.reserve_launch(&mut request).is_ok());
    assert!(store.is_paired_pubkey(&pin));
    for bad in ["ab".repeat(32), "z".repeat(64)] {
        assert_eq!(
            direct
                .reserve_launch(&mut make_req("route", &bad))
                .err()
                .unwrap()
                .last_exit_code,
            VSP_CONNECT_ERR_SECURITY_PIN_REJECTED
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_current_rejection_suspends_pairing_and_closes_an_existing_file_session() {
    use vibe_quic_core::crypto_pair::VibeIdentity;
    use vibe_quic_core::endpoint::{HostBootstrapSnapshot, VibeQuicServer};
    use vibe_quic_core::protocol::PERM_ALL_DEFAULT;

    let dir = store_dir();
    let store = Arc::new(crate::local_store::LocalDesktopStore::open(dir.clone()));
    let host = VibeIdentity::generate("stage-fixture").unwrap();
    let key = host.ed25519_pubkey_hex();
    let listener = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        HostBootstrapSnapshot {
            server_uuid: "loopback".into(),
            host_name: "stage-fixture".into(),
            running_app_id: 1,
            running_app_title: "test".into(),
            active_width: 1280,
            active_height: 720,
            active_fps_x100: 6000,
            applist_etag: String::new(),
            capabilities: Default::default(),
            apps: vec![],
        },
    )
    .unwrap();
    listener.authorize_ed25519_pubkey(store.controller_identity().ed25519_pubkey, PERM_ALL_DEFAULT);
    listener.set_file_transfer_dir(Some(dir.clone()));
    let endpoint = listener.local_addr().to_string();
    store.save_verified_host(verified_card(&key, &endpoint));
    let pool = crate::file_session_pool::FileSessionPool::for_store(&store);
    let sup = StageSupervisor::with_store_and_files(store.clone(), pool.clone());
    let mut req = make_req(&endpoint, &key);
    let stale = sup.reserve_launch(&mut req).unwrap();
    store.save_verified_host(verified_card(&key, &endpoint));
    assert!(sup.suspend_rejected(&stale).await.is_none());
    assert!(store.is_paired_pubkey(&key));
    sup.cancel_stage_launch();
    let mut active = sup.reserve_launch(&mut req).unwrap();
    let borrowed = pool
        .acquire_session(
            &endpoint,
            &key,
            host.ed25519_pubkey,
            store.controller_identity(),
            std::time::Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(pool.active_session_count(), 1);
    assert!(sup.suspend_rejected(&stale).await.is_none());
    assert_eq!(pool.active_session_count(), 1);

    let other = "89".repeat(32);
    store.save_verified_host(verified_card(&other, "192.0.2.8:47999"));
    let other_slot = sup
        .reserve_launch(&mut make_req("192.0.2.8:47999", &other))
        .unwrap();
    other_slot.ready();
    let target = sup.suspend_rejected(&active).await.unwrap();
    assert_eq!(target.ed25519_pubkey_hex, key);
    assert!(!target.paired && !target.connectable);
    let outcome = active.finish(
        None,
        WorkerExit {
            code: VSP_CONNECT_ERR_SECURITY_PIN_REJECTED,
            pairing_target: Some(target),
            ..Default::default()
        },
    );
    assert_eq!(outcome.phase, StageLifecyclePhase::StreamingZeroWebview);
    assert!(outcome.pairing_target.is_some() && outcome.security_alert_banner.is_some());
    assert!(outcome.retry_target.is_none());
    assert_eq!(pool.active_session_count(), 0);
    assert!(borrowed.session.connection.close_reason().is_some());
    assert!(!store.is_paired_pubkey(&key));
    assert!(store.is_paired_pubkey(&other));
    assert!(sup.reserve_launch(&mut req).is_err());
    let final_status = sup.disconnect_session(&other);
    assert!(final_status.pairing_target.is_some());
    drop(borrowed);
    drop(listener);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn invalid_worker_executable_releases_the_host_and_does_not_signal_ready() {
    let dir = store_dir();
    std::fs::create_dir(&dir).unwrap();
    let worker = dir.join("vv-stage-worker.exe");
    std::fs::write(&worker, vec![0; 2048]).unwrap();
    let sup = Arc::new(StageSupervisor::new(Some(worker)));
    let pin = "d3".repeat(32);
    let status = sup
        .start_stage_session(
            make_req("route", &pin),
            "",
            false,
            true,
            |_| panic!("invalid binary reached READY"),
            |last, code| {
                assert!(last);
                assert_eq!(code, VIBE_ERR_EINVAL);
            },
        )
        .await;
    assert!(status.active_sessions.is_empty());
    assert_eq!(
        status.security_alert_banner.as_deref(),
        Some(crate::ui_language::start_player())
    );
    assert!(sup.reserve_launch(&mut make_req("route", &pin)).is_ok());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn controls_only_reach_the_current_ready_session_and_quit_is_terminal() {
    let sup = StageSupervisor::default();
    let (a, b) = ("ac".repeat(32), "ed".repeat(32));
    let mut ticket_a = sup.reserve_launch(&mut make_req("route", &a)).unwrap();
    let ticket_b = sup.reserve_launch(&mut make_req("route", &b)).unwrap();
    let id_a = sup.status().active_sessions[0].session_id.clone();
    let (tx_a, mut rx_a) = tokio::sync::watch::channel(PlayerCommand::Idle);
    let (tx_b, rx_b) = tokio::sync::watch::channel(PlayerCommand::Idle);

    sup.focus_session(&id_a);
    assert!(ticket_a.ready_with_control(Some(tx_a)).is_some());
    assert!(ticket_b.ready_with_control(Some(tx_b)).is_some());
    assert!(
        !rx_a.has_changed().unwrap(),
        "a handshake cannot queue focus"
    );
    for _ in 0..10 {
        sup.focus_session(&id_a);
    }
    assert!(*rx_a.borrow_and_update() == PlayerCommand::Focus);
    assert!(!rx_a.has_changed().unwrap());
    assert!(sup.reserve_launch(&mut make_req("alias", &a)).is_err());
    assert!(rx_a.has_changed().unwrap());
    let stopping = sup.disconnect_session(&id_a);
    assert_eq!(stopping.active_sessions.len(), 2);
    assert!(*rx_a.borrow_and_update() == PlayerCommand::Quit);
    sup.disconnect_session(&id_a);
    sup.focus_session(&id_a);
    assert!(!rx_a.has_changed().unwrap());
    assert!(!rx_b.has_changed().unwrap());
    ticket_a.finish(None, WorkerExit::default());
    let replacement = sup.reserve_launch(&mut make_req("new-route", &a)).unwrap();
    let (tx_new, rx_new) = tokio::sync::watch::channel(PlayerCommand::Idle);
    replacement.ready_with_control(Some(tx_new));
    assert!(sup.focus_session(&id_a).is_none());
    sup.disconnect_session(&id_a);
    assert!(!rx_new.has_changed().unwrap());
}

#[test]
fn only_interactive_launches_enable_the_control_protocol() {
    let path = PathBuf::from("vv-stage-worker");
    let mut req = make_req("route", &"d5".repeat(32));
    for (override_path, dry_run, expected) in [
        (None, false, true),
        (None, true, false),
        (Some(path.clone()), false, false),
    ] {
        let sup = StageSupervisor::new(override_path);
        let (cmd, _, _) = sup
            .prepare_worker_command(&path, &mut req, dry_run)
            .unwrap();
        assert_eq!(
            cmd.as_std().get_args().any(|s| s == "--session-control"),
            expected
        );
    }
}

// Exercise an actual anonymous pipe on every platform, without a shell or
// an installed player. The child verifies framing, emits an acknowledgement
// after each command, and writes more than a pipe's capacity during teardown.
#[tokio::test]
async fn interactive_worker_flushes_and_acknowledges_quit_before_exit() {
    use std::time::Duration;
    const FIXTURE: &str = "VVREMOTE_TEST_CONTROL_WORKER";
    if std::env::var_os(FIXTURE).is_some() {
        use std::io::{BufRead, Read, Write};
        let mut input = std::io::stdin().lock();
        let mut output = std::io::stdout().lock();
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"test\":true}\n");
        writeln!(output, "\n{{\"event\":\"STAGE_READY\"}}").unwrap();
        output.flush().unwrap();
        for (command, bits) in [(b'F', 23), (b'Q', 45)] {
            let mut byte = [0u8; 1];
            input.read_exact(&mut byte).unwrap();
            assert_eq!(byte[0], command);
            if command == b'Q' {
                output.write_all(&vec![b' '; 256 * 1024]).unwrap();
                writeln!(output).unwrap();
            }
            writeln!(
                output,
                "{{\"event\":\"CAPABILITIES\",\"experimentCapabilities\":{bits}}}"
            )
            .unwrap();
            output.flush().unwrap();
        }
        return;
    }

    let dir = store_dir();
    let store = Arc::new(crate::local_store::LocalDesktopStore::open(dir.clone()));
    let key = "ce".repeat(32);
    store.save_verified_host(verified_card(&key, "route"));
    let sup = StageSupervisor::with_store(store.clone());
    let mut slot = sup.reserve_launch(&mut make_req("route", &key)).unwrap();
    let mut worker = Command::new(std::env::current_exe().unwrap());
    worker
        .arg("interactive_worker_flushes_and_acknowledges_quit_before_exit")
        .arg("--nocapture")
        .env(FIXTURE, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    worker.creation_flags(0x0800_0000);
    let mut child = worker.spawn().unwrap();
    assert!(slot.attach(child.id()));
    super::launch::write_launch(&mut child, br#"{"test":true}"#, true)
        .await
        .unwrap();
    let (tx, rx) = oneshot::channel();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        let (status, _) = tokio::join!(
            sup.monitor_worker_child(slot, child, false, |_| {
                tx.send(()).unwrap();
            }),
            async {
                rx.await.unwrap();
                sup.focus_session(&key);
                while store.profiles().capabilities.get(&key) != Some(&23) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert_eq!(sup.disconnect_session(&key).active_sessions.len(), 1);
            },
        );
        status
    })
    .await
    .expect("the player did not finish its control exchange");
    assert_eq!(outcome.phase, StageLifecyclePhase::ExitedCleanly);
    assert_eq!(outcome.last_exit_code, 0);
    assert!(outcome.active_sessions.is_empty());
    assert_eq!(
        store.profiles().capabilities.get(&key),
        Some(&45),
        "missing post-quit acknowledgement"
    );
    std::fs::remove_dir_all(dir).unwrap();
}
