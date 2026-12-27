use super::*;

struct DelayStats {
    total_delay_us: AtomicU64,
    packets: AtomicU64,
}

struct UdpDelayProxy {
    local_addr: SocketAddr,
    stats: Arc<DelayStats>,
    _stop: tokio::sync::oneshot::Sender<()>,
}

impl UdpDelayProxy {
    async fn start(server_addr: SocketAddr, rtt: Duration) -> Self {
        let one_way = rtt / 2;
        let client_facing = Arc::new(
            tokio::net::UdpSocket::bind("127.0.0.1:0")
                .await
                .expect("bind proxy client socket"),
        );
        let local_addr = client_facing.local_addr().unwrap();
        let server_facing = Arc::new(
            tokio::net::UdpSocket::bind("127.0.0.1:0")
                .await
                .expect("bind proxy server socket"),
        );
        server_facing.connect(server_addr).await.unwrap();

        let (c2s_tx, mut c2s_rx) = tokio::sync::mpsc::unbounded_channel::<(
            tokio::time::Instant,
            tokio::time::Instant,
            Vec<u8>,
        )>();
        let (s2c_tx, mut s2c_rx) = tokio::sync::mpsc::unbounded_channel::<(
            tokio::time::Instant,
            tokio::time::Instant,
            Vec<u8>,
        )>();
        let client_peer: Arc<std::sync::Mutex<Option<SocketAddr>>> =
            Arc::new(std::sync::Mutex::new(None));
        let stats = Arc::new(DelayStats {
            total_delay_us: AtomicU64::new(0),
            packets: AtomicU64::new(0),
        });
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

        let sf_send = server_facing.clone();
        let c2s_stats = stats.clone();
        let c2s_fwd = tokio::spawn(async move {
            while let Some((enqueued, due, buf)) = c2s_rx.recv().await {
                let now = tokio::time::Instant::now();
                if due > now {
                    tokio::time::sleep_until(due).await;
                }
                let actual_delay = tokio::time::Instant::now().saturating_duration_since(enqueued);
                c2s_stats
                    .total_delay_us
                    .fetch_add(actual_delay.as_micros() as u64, Ordering::Relaxed);
                c2s_stats.packets.fetch_add(1, Ordering::Relaxed);
                let _ = sf_send.send(&buf).await;
            }
        });

        let cf_send = client_facing.clone();
        let peer_for_s2c = client_peer.clone();
        let s2c_stats = stats.clone();
        let s2c_fwd = tokio::spawn(async move {
            while let Some((enqueued, due, buf)) = s2c_rx.recv().await {
                let now = tokio::time::Instant::now();
                if due > now {
                    tokio::time::sleep_until(due).await;
                }
                let actual_delay = tokio::time::Instant::now().saturating_duration_since(enqueued);
                s2c_stats
                    .total_delay_us
                    .fetch_add(actual_delay.as_micros() as u64, Ordering::Relaxed);
                s2c_stats.packets.fetch_add(1, Ordering::Relaxed);
                let target = *peer_for_s2c.lock().unwrap();
                if let Some(addr) = target {
                    let _ = cf_send.send_to(&buf, addr).await;
                }
            }
        });

        tokio::spawn(async move {
            let mut c_buf = vec![0u8; 65536];
            let mut s_buf = vec![0u8; 65536];
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    res = client_facing.recv_from(&mut c_buf) => {
                        if let Ok((n, src)) = res {
                            *client_peer.lock().unwrap() = Some(src);
                            let enqueued = tokio::time::Instant::now();
                            let _ = c2s_tx.send((
                                enqueued,
                                enqueued + one_way,
                                c_buf[..n].to_vec(),
                            ));
                        }
                    }
                    res = server_facing.recv(&mut s_buf) => {
                        if let Ok(n) = res {
                            let enqueued = tokio::time::Instant::now();
                            let _ = s2c_tx.send((
                                enqueued,
                                enqueued + one_way,
                                s_buf[..n].to_vec(),
                            ));
                        }
                    }
                }
            }
            c2s_fwd.abort();
            s2c_fwd.abort();
        });

        Self {
            local_addr,
            stats,
            _stop: stop_tx,
        }
    }

    fn addr(&self) -> SocketAddr {
        self.local_addr
    }

    fn measured_rtt(&self) -> Duration {
        let packets = self.stats.packets.load(Ordering::Relaxed);
        if packets == 0 {
            return Duration::ZERO;
        }
        let avg_one_way_us = self.stats.total_delay_us.load(Ordering::Relaxed) / packets;
        Duration::from_micros(avg_one_way_us.saturating_mul(2))
    }
}

async fn run_500_file_bench(rtt_ms: u64) {
    let file_count = 500usize;
    let file_size = 4 * 1024usize;
    let total_bytes = (file_count * file_size) as u64;
    let runs = std::env::var("BENCH_RUNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3)
        .clamp(1, 100);
    let mut up_times = Vec::with_capacity(runs);
    let mut dn_times = Vec::with_capacity(runs);

    for run in 0..runs {
        let tmp =
            std::env::temp_dir().join(format!("vsp_bench_{}ms_r{}_{}", rtt_ms, run, now_unix_ms()));
        let src_dir = tmp.join("src_folder");
        let host_recv = tmp.join("host_recv");
        let ctrl_recv = tmp.join("ctrl_recv");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&host_recv).unwrap();
        fs::create_dir_all(&ctrl_recv).unwrap();

        let payload: Vec<u8> = (0..file_size).map(|i| (i % 251) as u8).collect();
        for i in 0..file_count {
            fs::write(src_dir.join(format!("f_{i:04}.bin")), &payload).unwrap();
        }

        let server_id = VibeIdentity::generate("bench-host").unwrap();
        let client_id = VibeIdentity::generate("bench-ctrl").unwrap();
        let server_pub = server_id.ed25519_pubkey;
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_id,
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        server.set_file_transfer_dir(Some(host_recv.clone()));
        let proxy = UdpDelayProxy::start(server.local_addr(), Duration::from_millis(rtt_ms)).await;

        let session = StandaloneFileSession::connect(
            proxy.addr(),
            &client_id,
            server_pub,
            ControllerRoute::System,
        )
        .await
        .unwrap();

        let t0 = std::time::Instant::now();
        let (up_b, up_cnt, _) =
            upload_local_path_resumable(&session.connection, session.pacing.clone(), &src_dir, "")
                .await
                .unwrap();
        let up_elapsed = t0.elapsed();
        assert_eq!(up_b, total_bytes);
        assert_eq!(up_cnt, file_count as u32);

        let t1 = std::time::Instant::now();
        let saved = crate::file_transfer::download_remote_item(
            &session.connection,
            server_pub,
            &host_recv.join("src_folder").to_string_lossy(),
            true,
            &ctrl_recv,
            Default::default(),
        )
        .await
        .unwrap();
        let dn_elapsed = t1.elapsed();
        assert!(saved.join("f_0499.bin").exists());

        up_times.push(up_elapsed.as_secs_f64());
        dn_times.push(dn_elapsed.as_secs_f64());
        println!(
            "[bench rtt={}ms run={}] upload={:.3}s ({:.1} KiB/s) download={:.3}s ({:.1} KiB/s)",
            rtt_ms,
            run + 1,
            up_elapsed.as_secs_f64(),
            (total_bytes as f64 / 1024.0) / up_elapsed.as_secs_f64(),
            dn_elapsed.as_secs_f64(),
            (total_bytes as f64 / 1024.0) / dn_elapsed.as_secs_f64(),
        );

        session.close();
        drop(proxy);
        let _ = fs::remove_dir_all(&tmp);
    }

    up_times.sort_by(|a, b| a.total_cmp(b));
    dn_times.sort_by(|a, b| a.total_cmp(b));
    let up_med = up_times[runs / 2];
    let dn_med = dn_times[runs / 2];
    println!(
        "[bench rtt={}ms MEDIAN] upload={:.3}s ({:.1} KiB/s) download={:.3}s ({:.1} KiB/s) | up_runs={:?} dn_runs={:?}",
        rtt_ms,
        up_med,
        (total_bytes as f64 / 1024.0) / up_med,
        dn_med,
        (total_bytes as f64 / 1024.0) / dn_med,
        up_times,
        dn_times,
    );
}

#[tokio::test]
#[ignore]
async fn bench_batch_500_files_20ms_rtt() {
    run_500_file_bench(20).await;
}

#[tokio::test]
#[ignore]
async fn bench_batch_500_files_50ms_rtt() {
    run_500_file_bench(50).await;
}

#[tokio::test]
#[ignore]
async fn bench_batch_500_files_100ms_rtt() {
    run_500_file_bench(100).await;
}

#[tokio::test]
async fn batch_transfer_round_trips_empty_dirs_and_bytes() {
    run_batch(Duration::from_millis(4), 100, 20).await;
}

#[tokio::test]
async fn batch_transfer_concurrency_outperforms_serial_by_at_least_4x() {
    // Use a 200 ms RTT (100 ms one-way, well above Windows's 15.625 ms timer tick)
    // with 24 files and 24 empty dirs (96 serial RTTs vs 15 concurrent RTT waves)
    // so network RTT cleanly dominates even under ~25-30 ms/file Windows NTFS and
    // Windows Defender overhead while keeping total test wall time ~3-4.7 s.
    let nominal = Duration::from_millis(200);
    let (elapsed, effective) = run_batch(nominal, 24, 24).await;
    // A serial transfer needs one round trip per directory and at least
    // two per upload and one per download. Preserve the fourfold threshold.
    let serial_floor = effective.max(nominal) * (24 + 2 * 24 + 24);
    println!(
        "Nominal RTT {nominal:?}, measured RTT {effective:?}, elapsed {elapsed:?}, serial lower bound {serial_floor:?}"
    );
    assert!(
        elapsed * 4 < serial_floor,
        "elapsed {elapsed:?}, serial lower bound {serial_floor:?}"
    );
}

async fn run_batch(
    rtt: Duration,
    file_count: usize,
    empty_dir_count: usize,
) -> (Duration, Duration) {
    let tmp = std::env::temp_dir().join(format!(
        "vsp_ft_conc_{}_{}",
        std::process::id(),
        next_client_transfer_id()
    ));
    let src_dir = tmp.join("batch_root");
    let host_recv = tmp.join("host_recv");
    let ctrl_recv = tmp.join("ctrl_recv");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&host_recv).unwrap();
    fs::create_dir_all(&ctrl_recv).unwrap();

    for d in 0..empty_dir_count {
        fs::create_dir_all(src_dir.join(format!("empty_dir_{d:02}"))).unwrap();
    }
    let payload: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
    for f in 0..file_count {
        fs::write(src_dir.join(format!("file_{f:03}.bin")), &payload).unwrap();
    }

    let server_id = VibeIdentity::generate("conc-host").unwrap();
    let client_id = VibeIdentity::generate("conc-ctrl").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id,
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.set_file_transfer_dir(Some(host_recv.clone()));
    let proxy = UdpDelayProxy::start(server.local_addr(), rtt).await;

    let session = StandaloneFileSession::connect(
        proxy.addr(),
        &client_id,
        server_pub,
        ControllerRoute::System,
    )
    .await
    .unwrap();

    let started = std::time::Instant::now();
    let (up_bytes, up_files, _) =
        upload_local_path_resumable(&session.connection, session.pacing.clone(), &src_dir, "")
            .await
            .unwrap();
    assert_eq!(up_bytes, (file_count * payload.len()) as u64);
    assert_eq!(up_files, file_count as u32);

    let saved_dir = crate::file_transfer::download_remote_item(
        &session.connection,
        server_pub,
        &host_recv.join("batch_root").to_string_lossy(),
        true,
        &ctrl_recv,
        Default::default(),
    )
    .await
    .unwrap();

    let timing = (started.elapsed(), proxy.measured_rtt());
    for d in 0..empty_dir_count {
        assert!(
            host_recv
                .join(format!("batch_root/empty_dir_{d:02}"))
                .is_dir()
        );
        assert!(saved_dir.join(format!("empty_dir_{d:02}")).is_dir());
    }
    for f in 0..file_count {
        assert_eq!(
            fs::read(host_recv.join(format!("batch_root/file_{f:03}.bin"))).unwrap(),
            payload
        );
        assert_eq!(
            fs::read(saved_dir.join(format!("file_{f:03}.bin"))).unwrap(),
            payload
        );
    }

    session.close();
    drop(proxy);
    let _ = fs::remove_dir_all(&tmp);
    timing
}

#[tokio::test]
async fn host_completion_notice_waits_for_large_file_commit() {
    let tmp = std::env::temp_dir().join(format!(
        "vsp_ft_order_{}_{}",
        std::process::id(),
        next_client_transfer_id()
    ));
    let src_dir = tmp.join("order_batch");
    let host_recv = tmp.join("host_recv");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&host_recv).unwrap();

    let large_data: Vec<u8> = (0..(2 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
    let tiny_data: Vec<u8> = vec![0xAB; 1024];
    fs::write(src_dir.join("00_large.bin"), &large_data).unwrap();
    for i in 0..20 {
        fs::write(src_dir.join(format!("tiny_{i:02}.bin")), &tiny_data).unwrap();
    }

    let server_id = VibeIdentity::generate("order-host").unwrap();
    let client_id = VibeIdentity::generate("order-ctrl").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server = Arc::new(
        VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            server_id,
            build_test_bootstrap(),
        )
        .unwrap(),
    );
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.set_file_transfer_dir(Some(host_recv.clone()));
    let proxy = UdpDelayProxy::start(server.local_addr(), Duration::from_millis(10)).await;

    let session = StandaloneFileSession::connect(
        proxy.addr(),
        &client_id,
        server_pub,
        ControllerRoute::System,
    )
    .await
    .unwrap();

    let large_dst = host_recv.join("order_batch/00_large.bin");
    let stop_poll = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_poll_c = stop_poll.clone();
    let server_c = server.clone();
    let large_dst_c = large_dst.clone();
    let host_recv_c = host_recv.clone();

    let monitor = tokio::spawn(async move {
        let mut completed_count = 0usize;
        loop {
            while let Some(notice) = server_c.pop_file_notice() {
                if notice.kind == NOTICE_KIND_COMPLETED {
                    completed_count += 1;
                    assert!(
                        large_dst_c.exists(),
                        "NOTICE_KIND_COMPLETED emitted before 2 MiB file existed at final path"
                    );
                    assert_eq!(
                        fs::metadata(&large_dst_c).unwrap().len(),
                        (2 * 1024 * 1024) as u64,
                        "2 MiB file incomplete when NOTICE_KIND_COMPLETED was emitted"
                    );
                    for i in 0..20 {
                        assert!(
                            host_recv_c
                                .join(format!("order_batch/tiny_{i:02}.bin"))
                                .exists(),
                            "tiny_{i:02}.bin missing when NOTICE_KIND_COMPLETED was emitted"
                        );
                    }
                }
            }
            if stop_poll_c.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        completed_count
    });

    let (sent_bytes, sent_files, _) =
        upload_local_path_resumable(&session.connection, session.pacing.clone(), &src_dir, "")
            .await
            .unwrap();
    stop_poll.store(true, Ordering::Release);
    let mut completed_count = monitor.await.unwrap();
    while let Some(notice) = server.pop_file_notice() {
        if notice.kind == NOTICE_KIND_COMPLETED {
            completed_count += 1;
            assert!(large_dst.exists());
        }
    }

    assert_eq!(sent_files, 21);
    assert_eq!(sent_bytes, (large_data.len() + 20 * tiny_data.len()) as u64);
    assert_eq!(
        completed_count, 1,
        "expected exactly one host completion notice"
    );
    assert_eq!(fs::read(&large_dst).unwrap(), large_data);

    session.close();
    drop(proxy);
    let _ = fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn download_source_deleted_mid_batch_aborts_cleanly_with_single_failed_notice() {
    let tmp = std::env::temp_dir().join(format!(
        "vsp_ft_cancel_{}_{}",
        std::process::id(),
        next_client_transfer_id()
    ));
    let host_src = tmp.join("host_src/cancel_folder");
    let ctrl_recv = tmp.join("ctrl_recv");
    fs::create_dir_all(&host_src).unwrap();
    fs::create_dir_all(&ctrl_recv).unwrap();

    let payload: Vec<u8> = (0..(128 * 1024)).map(|i| (i % 251) as u8).collect();
    for i in 0..24 {
        fs::write(host_src.join(format!("f_{i:02}.bin")), &payload).unwrap();
    }

    let server_id = VibeIdentity::generate("cancel-host").unwrap();
    let client_id = VibeIdentity::generate("cancel-ctrl").unwrap();
    let server_pub = server_id.ed25519_pubkey;
    let server = VibeQuicServer::bind(
        "127.0.0.1:0".parse().unwrap(),
        server_id,
        build_test_bootstrap(),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
    let proxy = UdpDelayProxy::start(server.local_addr(), Duration::from_millis(20)).await;

    let session = StandaloneFileSession::connect(
        proxy.addr(),
        &client_id,
        server_pub,
        ControllerRoute::System,
    )
    .await
    .unwrap();

    let notices = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let notices_watch = notices.clone();
    let victim = host_src.join("f_20.bin");
    let deleter = tokio::spawn(async move {
        // Wait until walk_dir has completed and save_manifest has pushed the initial
        // NOTICE_KIND_PROGRESS, then delete a file that workers have not committed yet.
        for _ in 0..200 {
            if !notices_watch.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let _ = fs::remove_file(&victim);
    });

    let res = crate::file_transfer::download_remote_item(
        &session.connection,
        server_pub,
        &host_src.to_string_lossy(),
        true,
        &ctrl_recv,
        notices.clone(),
    )
    .await;
    deleter.await.unwrap();

    assert!(
        matches!(res, Err(ref e) if e.starts_with("ERR:3:")),
        "expected ERR_CODE_SOURCE_DELETED (ERR:3:), got {:?}",
        res
    );

    let drained: Vec<_> = notices.lock().unwrap().drain(..).collect();
    let failed_count = drained
        .iter()
        .filter(|n| n.kind == NOTICE_KIND_FAILED)
        .count();
    let completed_count = drained
        .iter()
        .filter(|n| n.kind == NOTICE_KIND_COMPLETED)
        .count();
    assert_eq!(
        failed_count, 1,
        "expected exactly one NOTICE_KIND_FAILED, got {failed_count}"
    );
    assert_eq!(
        completed_count, 0,
        "must not emit NOTICE_KIND_COMPLETED on failure"
    );

    let leftover_staging: Vec<_> = fs::read_dir(&ctrl_recv)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".vsp_part_"))
        .collect();
    assert!(
        leftover_staging.is_empty(),
        "expected cleaned staging files on ERR_CODE_SOURCE_DELETED, found {:?}",
        leftover_staging
    );

    session.close();
    drop(proxy);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn client_transfer_ids_are_strictly_monotonic_and_unique() {
    let mut prev = next_client_transfer_id();
    assert!(prev > 0);
    for _ in 0..1024 {
        let cur = next_client_transfer_id();
        assert!(cur > prev, "transfer_id must be strictly increasing");
        prev = cur;
    }
}
