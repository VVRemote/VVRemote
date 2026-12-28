//! Integration tests and before/after benchmarks for `FileSessionPool`,
//! `upload_file_to_remote_host`, and `controller_files`.

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::net::UdpSocket;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use vibe_desktop_lib::AppDaemonState;
use vibe_desktop_lib::file_session_pool::FileSessionPool;
use vibe_desktop_lib::fleet_discovery::{FleetDeviceCard, FleetRouteBadge};
use vibe_desktop_lib::host_daemon_supervisor::HostDaemonSupervisor;
use vibe_desktop_lib::host_ipc_client::HostIpcClient;
use vibe_desktop_lib::local_store::LocalDesktopStore;
use vibe_desktop_lib::network_settings::NetworkSettings;
use vibe_desktop_lib::stage_supervisor::StageSupervisor;
use vibe_desktop_lib::win_gate::WinGateTracker;
use vibe_quic_core::controller_route::ControllerRoute;
use vibe_quic_core::crypto_pair::VibeIdentity;
use vibe_quic_core::endpoint::{HostBootstrapSnapshot, VibeQuicServer};
use vibe_quic_core::file_transfer::{
    StandaloneFileSession, client_list_dir_json, upload_local_path_resumable,
};
use vibe_quic_core::protocol::PERM_ALL_DEFAULT;

async fn upload_file_to_remote_host(
    endpoint: &str,
    pin: &str,
    path: &str,
    identity: &VibeIdentity,
    pool: &FileSessionPool,
) -> Result<serde_json::Value, vibe_desktop_lib::ui_error::UiErrorPayload> {
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    vibe_desktop_lib::controller_net::upload_file_to_remote_host(
        endpoint,
        pin,
        path,
        identity,
        pool,
        cancel,
        &|_, _| {},
    )
    .await
}

fn make_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "vvremote-fsp-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_bootstrap() -> HostBootstrapSnapshot {
    HostBootstrapSnapshot {
        server_uuid: "fsp-test-host".into(),
        host_name: "FSP Test Host".into(),
        running_app_id: 1,
        running_app_title: "Desktop".into(),
        active_width: 1920,
        active_height: 1080,
        active_fps_x100: 6000,
        applist_etag: String::new(),
        capabilities: Default::default(),
        apps: vec![],
    }
}

fn build_test_state(
    config_dir: &Path,
    download_dir: &Path,
    pool: FileSessionPool,
) -> AppDaemonState {
    let store = Arc::new(LocalDesktopStore::open(config_dir.to_path_buf()));
    store
        .update_profile(None, serde_json::json!({"downloadDir": download_dir}))
        .unwrap();
    AppDaemonState {
        win_gate: WinGateTracker::new(),
        exit_requests: Default::default(),
        host_ipc: HostIpcClient::new("/nonexistent/test/ctrl.sock"),
        host_daemon_sup: HostDaemonSupervisor::new(),
        stage_sup: Arc::new(StageSupervisor::with_store(store.clone())),
        store,
        network: Arc::new(NetworkSettings::open(config_dir.to_path_buf())),
        cached_nat: Arc::new(Mutex::new(None)),
        update_cache: Default::default(),
        update_download: Default::default(),
        terminals: vibe_desktop_lib::controller_terminal::TerminalSessionManager::new(),
        file_sessions: pool,
    }
}

fn paired_card(device_id: &str, endpoint: &str, pubkey_hex: &str) -> FleetDeviceCard {
    FleetDeviceCard {
        device_id: device_id.into(),
        display_name: "Test Host".into(),
        os_family: "linux".into(),
        endpoint: endpoint.into(),
        ed25519_pubkey_hex: pubkey_hex.into(),
        route_badge: FleetRouteBadge::LanDirect,
        rtt_ms: 1,
        gpu_encoder: "Test".into(),
        max_resolution: "1920x1080".into(),
        max_fps: 60,
        hdr10_capable: false,
        paired: true,
        is_self_host: false,
        connectable: true,
        apps: vec![],
    }
}

#[cfg(feature = "desktop-shell")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workbench_upload_progress_cancel_and_authority_share_one_file_session() {
    use vibe_desktop_lib::controller_files::{cancel_remote_file_transfer, upload_for_state};
    let tmp = make_temp_dir("workbench-upload");
    let host_recv = tmp.join("received");
    let src = tmp.join("tree");
    fs::create_dir_all(&host_recv).unwrap();
    fs::create_dir_all(src.join("sub/empty")).unwrap();
    let payload = vec![0x42; 1024 * 1024 + 53];
    let file = src.join("sub/data.bin");
    fs::write(&file, &payload).unwrap();
    fs::write(src.join("a.txt"), b"one").unwrap();

    let state = build_test_state(&tmp.join("config"), &tmp, FileSessionPool::default());
    let identity = VibeIdentity::generate("file-host").unwrap();
    let pin = identity.ed25519_pubkey_hex();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), identity, test_bootstrap()).unwrap();
    server.authorize_ed25519_pubkey(
        state.store.controller_identity().ed25519_pubkey,
        PERM_ALL_DEFAULT,
    );
    server.set_file_transfer_dir(Some(host_recv.clone()));
    let device = "upload-peer";
    state
        .store
        .save_verified_host(paired_card(device, &server.local_addr().to_string(), &pin));

    // No matching pin means no connection, even if the ID now resolves.
    let path = file.to_string_lossy();
    let mismatch = upload_for_state(
        &state,
        device,
        "upload-1",
        &"00".repeat(32),
        &path,
        "data.bin",
        &|_, _| unreachable!(),
    )
    .await
    .unwrap();
    assert_eq!(mismatch["error"]["code"], "transfer.pairFirst");
    assert_eq!(state.file_sessions.connect_count(), 0);

    // Cancel in a progress callback after the first real write. The returned
    // result must reflect the host's acknowledgement, not just a local flag.
    let stopped = upload_for_state(
        &state,
        device,
        "upload-1",
        &pin,
        &path,
        "data.bin",
        &|done, total| {
            assert_eq!(total, payload.len() as u64);
            if done > 0 {
                assert!(done < total);
                assert!(!cancel_remote_file_transfer(
                    "other".into(),
                    "upload-1".into()
                ));
                assert!(cancel_remote_file_transfer(
                    device.into(),
                    "upload-1".into()
                ));
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(stopped["transfer_id"], "upload-1");
    assert_eq!(stopped["cancelled"], true);
    assert!(!cancel_remote_file_transfer(
        device.into(),
        "upload-1".into()
    ));
    assert_eq!(fs::read_dir(&host_recv).unwrap().count(), 0);

    // A cancelled transfer must not close the pooled session. The next
    // folder reports the aggregate size and retains its empty subdirectory.
    let samples = Mutex::new(Vec::new());
    let reply = upload_for_state(
        &state,
        device,
        "upload-tree",
        &pin,
        &src.to_string_lossy(),
        "tree",
        &|done, total| samples.lock().unwrap().push((done, total)),
    )
    .await
    .unwrap();
    let total = payload.len() as u64 + 3;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["transfer_id"], "upload-tree");
    assert_eq!(reply["bytes_sent"], total);
    let samples = samples.into_inner().unwrap();
    assert!(samples.iter().all(|&(_, size)| size == total));
    assert!(samples.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    assert!(samples.iter().any(|&(done, _)| done > 0 && done < total));
    assert_eq!(samples.last(), Some(&(total, total)));
    assert_eq!(
        fs::read(host_recv.join("tree/sub/data.bin")).unwrap(),
        payload
    );
    assert_eq!(fs::read(host_recv.join("tree/a.txt")).unwrap(), b"one");
    assert!(host_recv.join("tree/sub/empty").is_dir());

    // A denial racing a queued upload is an error, not a cancellation.
    server.authorize_ed25519_pubkey(
        state.store.controller_identity().ed25519_pubkey,
        PERM_ALL_DEFAULT & !vibe_quic_core::protocol::PERM_FILE,
    );
    let rejected = upload_for_state(
        &state,
        device,
        "upload-denied",
        &pin,
        &path,
        "data.bin",
        &|_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(rejected["ok"], false);
    assert_eq!(rejected["error"]["code"], "transfer.failed");
    assert!(rejected.get("cancelled").is_none());
    assert!(!host_recv.join("data.bin").exists());
    assert_eq!(state.file_sessions.connect_count(), 1);
    state.file_sessions.close_all();
    server.shutdown();
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(feature = "desktop-shell")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_uploads_and_five_list_calls_reuse_single_session_byte_for_byte() {
    let tmp = make_temp_dir("reuse20");
    let config_dir = tmp.join("config");
    let download_dir = tmp.join("downloads");
    let host_recv = tmp.join("host_recv");
    let src_dir = tmp.join("src");
    fs::create_dir_all(&download_dir).unwrap();
    fs::create_dir_all(&host_recv).unwrap();
    fs::create_dir_all(&src_dir).unwrap();

    let state = build_test_state(&config_dir, &download_dir, FileSessionPool::default());
    let server_id = VibeIdentity::generate("host-reuse").unwrap();
    let server_pub_hex = server_id.ed25519_pubkey_hex();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), server_id, test_bootstrap()).unwrap();
    server.authorize_ed25519_pubkey(
        state.store.controller_identity().ed25519_pubkey,
        PERM_ALL_DEFAULT,
    );
    server.set_file_transfer_dir(Some(host_recv.clone()));
    let endpoint = server.local_addr().to_string();

    let device_id = "paired-host-1";
    state
        .store
        .save_verified_host(paired_card(device_id, &endpoint, &server_pub_hex));

    // Create 20 distinct files.
    let mut expected: Vec<(String, PathBuf, Vec<u8>)> = Vec::new();
    for i in 0..20usize {
        let name = format!("batch_{i:02}.bin");
        let data: Vec<u8> = (0..(4096 + i * 137))
            .map(|b| ((b + i * 17) % 251) as u8)
            .collect();
        let path = src_dir.join(&name);
        fs::write(&path, &data).unwrap();
        expected.push((name, path, data));
    }

    // Upload all 20 files with bounded concurrency (4), mirroring frontend pool.
    let sem = Arc::new(Semaphore::new(4));
    let mut set = JoinSet::new();
    for (_, path, _) in &expected {
        let permit = sem.clone().acquire_owned().await.unwrap();
        let ep = endpoint.clone();
        let pin = server_pub_hex.clone();
        let id = state.store.controller_identity().clone();
        let pool = state.file_sessions.clone();
        let path_str = path.to_string_lossy().into_owned();
        set.spawn(async move {
            let _permit = permit;
            upload_file_to_remote_host(&ep, &pin, &path_str, &id, &pool).await
        });
    }
    while let Some(res) = set.join_next().await {
        let val = res.unwrap().expect("upload should succeed");
        assert_eq!(val["ok"], true);
    }

    // Run 5 list_remote_files calls on the same peer.
    let host_recv_str = host_recv.to_string_lossy().into_owned();
    for _ in 0..5 {
        let listed = vibe_desktop_lib::controller_files::list_remote_files_for_state(
            &state,
            device_id,
            &host_recv_str,
        )
        .await
        .expect("list_remote_files should succeed");
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["entries"].as_array().unwrap().len(), 20);
    }

    // Verify only 1 StandaloneFileSession handshake occurred across all 25 operations!
    // (Regression guard: fails immediately if per-call session teardown is reintroduced.)
    assert_eq!(
        state.file_sessions.connect_count(),
        1,
        "expected 1 pooled handshake across 20 uploads + 5 list_remote_files calls"
    );

    // A cached file session must still honor a revoked host permission.
    server.authorize_ed25519_pubkey(
        state.store.controller_identity().ed25519_pubkey,
        PERM_ALL_DEFAULT & !vibe_quic_core::protocol::PERM_FILE,
    );
    let denied = vibe_desktop_lib::controller_files::list_remote_files_for_state(
        &state,
        device_id,
        &host_recv_str,
    )
    .await
    .unwrap_err();
    assert!(denied.starts_with("ERR:2:"));
    assert_eq!(state.file_sessions.connect_count(), 1);

    // Verify all 20 uploaded files match byte-for-byte.
    for (name, _, data) in &expected {
        let received = fs::read(host_recv.join(name)).expect("uploaded file exists");
        assert_eq!(&received, data, "byte mismatch for {name}");
    }

    state.file_sessions.close_all();
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(feature = "desktop-shell")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_server_closed_connection_transparently_reconnects_once_and_succeeds() {
    let tmp = make_temp_dir("stale");
    let config_dir = tmp.join("config");
    let download_dir = tmp.join("downloads");
    let host_recv = tmp.join("host_recv");
    let src_dir = tmp.join("src");
    fs::create_dir_all(&download_dir).unwrap();
    fs::create_dir_all(&host_recv).unwrap();
    fs::create_dir_all(&src_dir).unwrap();

    let state = build_test_state(&config_dir, &download_dir, FileSessionPool::default());
    let server_id = VibeIdentity::generate("host-stale").unwrap();
    let server_pub_hex = server_id.ed25519_pubkey_hex();

    let server1 = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id.clone(),
        test_bootstrap(),
    )
    .unwrap();
    server1.authorize_ed25519_pubkey(
        state.store.controller_identity().ed25519_pubkey,
        PERM_ALL_DEFAULT,
    );
    server1.set_file_transfer_dir(Some(host_recv.clone()));

    let server2 =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), server_id, test_bootstrap()).unwrap();
    server2.authorize_ed25519_pubkey(
        state.store.controller_identity().ed25519_pubkey,
        PERM_ALL_DEFAULT,
    );
    server2.set_file_transfer_dir(Some(host_recv.clone()));

    let active_target = Arc::new(Mutex::new(server1.local_addr()));
    let (proxy_addr, proxy_task) = spawn_switchable_udp_proxy(active_target.clone()).await;
    let endpoint = proxy_addr.to_string();

    let device_id = "paired-stale";
    state
        .store
        .save_verified_host(paired_card(device_id, &endpoint, &server_pub_hex));

    let f1 = src_dir.join("before_restart.bin");
    let f2 = src_dir.join("after_restart.bin");
    fs::write(&f1, b"payload-before-restart").unwrap();
    fs::write(&f2, b"payload-after-restart").unwrap();

    // 1. Warm the pool against server1.
    upload_file_to_remote_host(
        &endpoint,
        &server_pub_hex,
        &f1.to_string_lossy(),
        state.store.controller_identity(),
        &state.file_sessions,
    )
    .await
    .expect("initial upload succeeds");
    assert_eq!(state.file_sessions.connect_count(), 1);

    // 2. Close server1 (sends QUIC CONNECTION_CLOSE to client) and switch target to server2.
    server1.shutdown();
    tokio::time::sleep(Duration::from_millis(60)).await;
    *active_target.lock().unwrap() = server2.local_addr();

    // 3. Upload over the stale pooled entry -> must transparently evict, reconnect once, and succeed.
    upload_file_to_remote_host(
        &endpoint,
        &server_pub_hex,
        &f2.to_string_lossy(),
        state.store.controller_identity(),
        &state.file_sessions,
    )
    .await
    .expect("upload after server restart should recover transparently");
    assert_eq!(state.file_sessions.connect_count(), 2);
    assert_eq!(
        fs::read(host_recv.join("after_restart.bin")).unwrap(),
        b"payload-after-restart"
    );

    // 4. Subsequent list_remote_files reuses the recovered session without another handshake.
    let listed = vibe_desktop_lib::controller_files::list_remote_files_for_state(
        &state,
        device_id,
        &host_recv.to_string_lossy(),
    )
    .await
    .expect("list_remote_files succeeds on recovered session");
    assert_eq!(listed["ok"], true);
    assert_eq!(state.file_sessions.connect_count(), 2);

    state.file_sessions.close_all();
    server2.shutdown();
    proxy_task.abort();
    let _ = fs::remove_dir_all(&tmp);
}

async fn spawn_switchable_udp_proxy(
    target: Arc<Mutex<SocketAddr>>,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let listen_addr = front.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut clients: std::collections::HashMap<SocketAddr, Arc<UdpSocket>> =
            std::collections::HashMap::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let Ok((n, src)) = front.recv_from(&mut buf).await else {
                break;
            };
            let dst = *target.lock().unwrap();
            let back = if let Some(sock) = clients.get(&src) {
                sock.clone()
            } else {
                let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                let sock_rx = sock.clone();
                let front_tx = front.clone();
                tokio::spawn(async move {
                    let mut rbuf = vec![0u8; 65535];
                    loop {
                        let Ok((m, _)) = sock_rx.recv_from(&mut rbuf).await else {
                            break;
                        };
                        let _ = front_tx.send_to(&rbuf[..m], src).await;
                    }
                });
                clients.insert(src, sock.clone());
                sock
            };
            let _ = back.send_to(&buf[..n], dst).await;
        }
    });
    (listen_addr, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_simultaneous_acquires_share_single_quic_handshake() {
    let server_id = VibeIdentity::generate("host-concurrent").unwrap();
    let client_id = VibeIdentity::generate("ctrl-concurrent").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server_pub_hex = server_id.ed25519_pubkey_hex();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), server_id, test_bootstrap()).unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let endpoint = server.local_addr().to_string();

    let pool = FileSessionPool::default();
    let barrier = Arc::new(tokio::sync::Barrier::new(10));
    let mut set = JoinSet::new();
    for _ in 0..10 {
        let b = barrier.clone();
        let p = pool.clone();
        let ep = endpoint.clone();
        let hex = server_pub_hex.clone();
        let id = client_id.clone();
        set.spawn(async move {
            b.wait().await;
            p.acquire(
                &ep,
                &hex,
                server_pub,
                &id,
                Duration::from_secs(5),
                || "timeout".into(),
                |e| e,
            )
            .await
            .expect("acquire succeeds")
        });
    }

    let mut sessions = Vec::new();
    while let Some(res) = set.join_next().await {
        sessions.push(res.unwrap());
    }
    assert_eq!(sessions.len(), 10);
    assert_eq!(
        pool.connect_count(),
        1,
        "10 simultaneous acquires for the same peer key must perform exactly 1 handshake"
    );
    let first_arc = &sessions[0].session;
    for s in &sessions[1..] {
        assert!(
            Arc::ptr_eq(first_arc, &s.session),
            "all 10 callers must share the exact same StandaloneFileSession Arc"
        );
    }
    drop(sessions);
    pool.close_all();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_ttl_evicts_unused_sessions_without_closing_active_borrows() {
    let server_id = VibeIdentity::generate("host-ttl").unwrap();
    let client_id = VibeIdentity::generate("ctrl-ttl").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server_pub_hex = server_id.ed25519_pubkey_hex();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), server_id, test_bootstrap()).unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let endpoint = server.local_addr().to_string();

    let pool = FileSessionPool::with_idle_ttl(Duration::from_millis(80));
    let borrowed = pool
        .acquire(
            &endpoint,
            &server_pub_hex,
            server_pub,
            &client_id,
            Duration::from_secs(5),
            || "timeout".into(),
            |e| e,
        )
        .await
        .unwrap();

    // Sleep past idle TTL while session is still borrowed -> must NOT be evicted.
    tokio::time::sleep(Duration::from_millis(110)).await;
    assert_eq!(pool.sweep_expired(), 0);
    assert!(borrowed.session.connection.close_reason().is_none());

    // Drop the borrow (which touches last_used), wait past TTL, then sweep -> evicted & closed.
    let conn = borrowed.session.connection.clone();
    drop(borrowed);
    tokio::time::sleep(Duration::from_millis(110)).await;
    assert_eq!(pool.sweep_expired(), 1);
    assert_eq!(pool.active_session_count(), 0);
    assert!(conn.close_reason().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evict_peer_and_close_all_close_pooled_connections() {
    let server_id = VibeIdentity::generate("host-evict").unwrap();
    let client_id = VibeIdentity::generate("ctrl-evict").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server_pub_hex = server_id.ed25519_pubkey_hex();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), server_id, test_bootstrap()).unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let endpoint = server.local_addr().to_string();

    let pool = FileSessionPool::default();
    let s1 = pool
        .acquire(
            &endpoint,
            &server_pub_hex.to_ascii_uppercase(),
            server_pub,
            &client_id,
            Duration::from_secs(5),
            || "timeout".into(),
            |e| e,
        )
        .await
        .unwrap();
    let conn1 = s1.session.connection.clone();
    drop(s1);

    pool.evict_peer(&server_pub_hex);
    assert_eq!(pool.active_session_count(), 0);
    assert!(conn1.close_reason().is_some());

    // Reconnect and verify close_all also closes cleanly.
    let s2 = pool
        .acquire(
            &endpoint,
            &server_pub_hex,
            server_pub,
            &client_id,
            Duration::from_secs(5),
            || "timeout".into(),
            |e| e,
        )
        .await
        .unwrap();
    let conn2 = s2.session.connection.clone();
    drop(s2);

    pool.close_all();
    assert_eq!(pool.active_session_count(), 0);
    assert!(conn2.close_reason().is_some());
}

/// Local async UDP delay proxy that injects `one_way_delay` in each direction
/// (total RTT = `2 * one_way_delay`) for realistic WAN/mesh benchmarking.
async fn spawn_udp_delay_proxy(
    target: SocketAddr,
    one_way_delay: Duration,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let listen_addr = front.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut clients: std::collections::HashMap<SocketAddr, Arc<UdpSocket>> =
            std::collections::HashMap::new();
        let mut buf = vec![0u8; 65535];
        loop {
            let Ok((n, src)) = front.recv_from(&mut buf).await else {
                break;
            };
            let pkt = buf[..n].to_vec();
            let back = if let Some(sock) = clients.get(&src) {
                sock.clone()
            } else {
                let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
                let sock_rx = sock.clone();
                let front_tx = front.clone();
                tokio::spawn(async move {
                    let mut rbuf = vec![0u8; 65535];
                    loop {
                        let Ok((m, _)) = sock_rx.recv_from(&mut rbuf).await else {
                            break;
                        };
                        let rpkt = rbuf[..m].to_vec();
                        let f = front_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(one_way_delay).await;
                            let _ = f.send_to(&rpkt, src).await;
                        });
                    }
                });
                clients.insert(src, sock.clone());
                sock
            };
            tokio::spawn(async move {
                tokio::time::sleep(one_way_delay).await;
                let _ = back.send_to(&pkt, target).await;
            });
        }
    });
    (listen_addr, handle)
}

async fn run_benchmark_scenario(
    label: &str,
    endpoint: &str,
    server_pub: [u8; 32],
    server_pub_hex: &str,
    client_id: &VibeIdentity,
    files: &[PathBuf],
    browse_dir: &str,
) {
    let addr: SocketAddr = endpoint.parse().unwrap();

    // 1. BEFORE (unpooled): 20 files sequential, 1 handshake + close per file
    let t0 = Instant::now();
    let mut unpooled_upload_handshakes = 0u64;
    for path in files {
        let session =
            StandaloneFileSession::connect(addr, client_id, server_pub, ControllerRoute::System)
                .await
                .unwrap();
        unpooled_upload_handshakes += 1;
        upload_local_path_resumable(&session.connection, session.pacing.clone(), path, "")
            .await
            .unwrap();
        session.close();
    }
    let unpooled_upload_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // 2. AFTER (pooled, concurrency 4): 20 files over FileSessionPool
    let pool = FileSessionPool::default();
    let t1 = Instant::now();
    let sem = Arc::new(Semaphore::new(4));
    let mut set = JoinSet::new();
    for path in files {
        let permit = sem.clone().acquire_owned().await.unwrap();
        let ep = endpoint.to_string();
        let hex = server_pub_hex.to_string();
        let id = client_id.clone();
        let p = pool.clone();
        let path_str = path.to_string_lossy().into_owned();
        set.spawn(async move {
            let _permit = permit;
            upload_file_to_remote_host(&ep, &hex, &path_str, &id, &p)
                .await
                .unwrap();
        });
    }
    while let Some(res) = set.join_next().await {
        res.unwrap();
    }
    let pooled_upload_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let pooled_upload_handshakes = pool.connect_count();
    pool.close_all();

    // 3. BEFORE (unpooled): 10-click directory browse sequence
    let t2 = Instant::now();
    let mut unpooled_browse_handshakes = 0u64;
    for _ in 0..10 {
        let session =
            StandaloneFileSession::connect(addr, client_id, server_pub, ControllerRoute::System)
                .await
                .unwrap();
        unpooled_browse_handshakes += 1;
        let _ = client_list_dir_json(&session.connection, browse_dir)
            .await
            .unwrap();
        session.close();
    }
    let unpooled_browse_ms = t2.elapsed().as_secs_f64() * 1000.0;

    // 4. AFTER (pooled): 10-click directory browse sequence
    let browse_pool = FileSessionPool::default();
    let t3 = Instant::now();
    for _ in 0..10 {
        let pooled = browse_pool
            .acquire(
                endpoint,
                server_pub_hex,
                server_pub,
                client_id,
                Duration::from_secs(5),
                || "timeout".into(),
                |e| e,
            )
            .await
            .unwrap();
        let _ = client_list_dir_json(&pooled.session.connection, browse_dir)
            .await
            .unwrap();
    }
    let pooled_browse_ms = t3.elapsed().as_secs_f64() * 1000.0;
    let pooled_browse_handshakes = browse_pool.connect_count();
    browse_pool.close_all();

    println!(
        "[{label}] 20x64KB upload: BEFORE={unpooled_upload_ms:.1}ms ({unpooled_upload_handshakes} handshakes) vs AFTER={pooled_upload_ms:.1}ms ({pooled_upload_handshakes} handshake) | speedup={:.2}x",
        unpooled_upload_ms / pooled_upload_ms.max(0.1)
    );
    println!(
        "[{label}] 10-click browse: BEFORE={unpooled_browse_ms:.1}ms ({unpooled_browse_handshakes} handshakes) vs AFTER={pooled_browse_ms:.1}ms ({pooled_browse_handshakes} handshake) | speedup={:.2}x",
        unpooled_browse_ms / pooled_browse_ms.max(0.1)
    );
    assert_eq!(pooled_upload_handshakes, 1);
    assert_eq!(pooled_browse_handshakes, 1);
}

#[ignore = "run explicitly with --ignored --nocapture to record loopback and 50ms RTT benchmarks"]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn benchmark_loopback_and_50ms_rtt_before_vs_after() {
    let tmp = make_temp_dir("bench");
    let host_recv = tmp.join("host_recv");
    let src_dir = tmp.join("src");
    fs::create_dir_all(&host_recv).unwrap();
    fs::create_dir_all(&src_dir).unwrap();

    let mut files = Vec::new();
    for i in 0..20usize {
        let p = src_dir.join(format!("bench_{i:02}.bin"));
        let data: Vec<u8> = (0..65536).map(|b| ((b + i) % 251) as u8).collect();
        fs::write(&p, data).unwrap();
        files.push(p);
    }

    let server_id = VibeIdentity::generate("host-bench").unwrap();
    let client_id = VibeIdentity::generate("ctrl-bench").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server_pub_hex = server_id.ed25519_pubkey_hex();
    let server =
        VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), server_id, test_bootstrap()).unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.set_file_transfer_dir(Some(host_recv.clone()));
    let direct_addr = server.local_addr();
    let browse_dir = host_recv.to_string_lossy().into_owned();

    run_benchmark_scenario(
        "loopback",
        &direct_addr.to_string(),
        server_pub,
        &server_pub_hex,
        &client_id,
        &files,
        &browse_dir,
    )
    .await;

    let (proxy_addr, proxy_task) =
        spawn_udp_delay_proxy(direct_addr, Duration::from_millis(25)).await;
    run_benchmark_scenario(
        "50ms_rtt",
        &proxy_addr.to_string(),
        server_pub,
        &server_pub_hex,
        &client_id,
        &files,
        &browse_dir,
    )
    .await;

    proxy_task.abort();
    let _ = fs::remove_dir_all(&tmp);
}
