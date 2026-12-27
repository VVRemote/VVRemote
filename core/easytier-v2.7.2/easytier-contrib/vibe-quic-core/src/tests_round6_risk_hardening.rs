//! Targeted Stress & Verification Suite for User-Flagged Architectural Risk Boundaries:
//! 1. `128-bit IPv6 ULA` Physical OS Route Firewall + 64-Slot 4-Way Multi-Peer Out-of-Order Epoch Filter;
//! 2. Weak-Network Handover Probe Restraint (`64 B` trigger vs `4 x 1140 B`) & Smooth Concave Post-Clamp Ramp-Up;
//! 3. Multi-Threaded Cross-FFI Session Close vs Concurrent Media/Input/Handover Lock-Free Drain Stress.

use std::ffi::CString;
use std::io::{self, IoSliceMut};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::AsyncUdpSocket;
use quinn::udp::{RecvMeta, Transmit};

use crate::congestion::KeepAliveTier;
use crate::crypto_pair::VibeIdentity;
use crate::dgram_feedback::PacketArrivalSample;
use crate::endpoint::{VibeQuicClient, VibeQuicServer};
use crate::gcc::{BandwidthUsageState, VibeGccController};
use crate::protocol::{
    DGRAM_PATH_MIGRATION_PROBE, PERM_ALL_DEFAULT, StartSessionRequest, TransportFeedbackPacket,
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME,
};
use crate::transport::{
    InMemoryTunnelPair, InProcessTunnelEndpoint, TransportLinkClass, TunnelTrafficClass,
    VibeHybridUdpSocket, encode_stateless_tunnel_ula,
};
use crate::transport_os_bundle::DualOsUdpBundle;
use crate::transport_overlay::AtomicPeerEpochFilter;
use crate::{
    vibe_client_close, vibe_client_confirm_ltr_decoded, vibe_client_connect_and_launch_with_catalog,
    vibe_client_notify_path_handover_ex, vibe_client_pop_video_frame, vibe_free_string,
    vibe_identity_destroy, vibe_identity_generate, vibe_server_authorize_ed25519,
    vibe_server_send_video_frame_packetized_ex, vibe_server_start, vibe_server_stop,
};

struct NoopWaker;
impl Wake for NoopWaker {
    fn wake(self: Arc<Self>) {}
}

struct SpoofedUlaOsSocket {
    packets: Mutex<Vec<(SocketAddr, Vec<u8>)>>,
}

impl std::fmt::Debug for SpoofedUlaOsSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpoofedUlaOsSocket")
    }
}

impl AsyncUdpSocket for SpoofedUlaOsSocket {
    fn create_io_poller(self: Arc<Self>) -> std::pin::Pin<Box<dyn quinn::UdpPoller>> {
        unreachable!()
    }
    fn try_send(&self, _transmit: &Transmit) -> io::Result<()> {
        Ok(())
    }
    fn poll_recv(
        &self,
        _cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut g = self.packets.lock().unwrap();
        if g.is_empty() {
            return Poll::Pending;
        }
        let n = g.len().min(bufs.len()).min(meta.len());
        for i in 0..n {
            let (addr, data) = g.remove(0);
            bufs[i][..data.len()].copy_from_slice(&data);
            meta[i] = RecvMeta {
                addr,
                len: data.len(),
                stride: data.len(),
                ecn: None,
                dst_ip: None,
            };
        }
        Poll::Ready(Ok(n))
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok("[::]:47999".parse().unwrap())
    }
}

#[test]
fn test_ula_physical_os_firewall_and_64slot_4way_multi_peer_epoch_filter() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _enter = rt.enter();

    // 1. Outbound firewall: unattached socket MUST reject `fd56:5350:0100:...` with `AddrNotAvailable`
    //    instead of leaking synthetic ULA packets to the OS routing table or legacy overlay bus!
    let sock = VibeHybridUdpSocket::bind_hybrid("127.0.0.1:0".parse().unwrap(), 1).unwrap();
    let synth_dst = encode_stateless_tunnel_ula(0xCAFE_BABE, 3);
    let payload = [0x45u8; 64];
    let err = sock
        .try_send(&Transmit {
            destination: synth_dst,
            ecn: None,
            contents: &payload,
            segment_size: None,
            src_ip: None,
        })
        .expect_err("synthetic ULA must NEVER fall through to OS routing table");
    assert_eq!(err.kind(), io::ErrorKind::AddrNotAvailable);

    // 2. Inbound firewall: physical OS socket packet spoofing `fd56:5350:0100:...` MUST be dropped,
    //    while legitimate physical LAN IPv6/IPv4 packets in the same recv batch survive intact!
    let legit_addr: SocketAddr = "[::ffff:192.168.1.50]:54321".parse().unwrap();
    let spoof_os = Arc::new(SpoofedUlaOsSocket {
        packets: Mutex::new(vec![
            (synth_dst, vec![0xAA; 48]),
            (legit_addr, vec![0xBB; 52]),
        ]),
    });
    let custom_bundle = DualOsUdpBundle::from_custom_sockets_for_test(
        None,
        Some((spoof_os, "[::]:47999".parse().unwrap())),
        "[::]:47999".parse().unwrap(),
        Instant::now(),
    );
    sock.install_bundle_for_test(custom_bundle, Instant::now());

    let waker = Waker::from(Arc::new(NoopWaker));
    let mut cx = Context::from_waker(&waker);
    let mut b0 = [0u8; 128];
    let mut b1 = [0u8; 128];
    let mut bufs = [IoSliceMut::new(&mut b0), IoSliceMut::new(&mut b1)];
    let mut meta = [RecvMeta::default(); 2];
    match sock.poll_recv(&mut cx, &mut bufs, &mut meta) {
        Poll::Ready(Ok(n)) => {
            assert_eq!(n, 1, "spoofed ULA packet from OS NIC must be filtered out");
            assert_eq!(meta[0].addr, legit_addr);
            assert_eq!(meta[0].len, 52);
            assert_eq!(bufs[0][0], 0xBB);
        }
        other => panic!("expected Ready(Ok(1)), got {:?}", other),
    }

    // 3. 64-slot 4-way `AtomicPeerEpochFilter` multi-peer collision & disorder storm:
    let filter = AtomicPeerEpochFilter::new();
    let short_hdr_pkt = [0x40u8; 64];
    let peers: Vec<u32> = (1..=24u32).map(|i| i.wrapping_mul(0x1000_0001)).collect();
    for &pid in &peers {
        assert!(filter.accept_inbound(pid, 5, &short_hdr_pkt));
        filter.commit_authenticated_epoch(pid, 5, true);
    }
    for &pid in &peers {
        assert!(
            !filter.accept_inbound(pid, 4, &short_hdr_pkt),
            "late epoch=4 slipped through for peer {:#x}!",
            pid
        );
        assert!(filter.accept_inbound(pid, 5, &short_hdr_pkt));
        assert!(filter.accept_inbound(pid, 6, &short_hdr_pkt));
        filter.commit_authenticated_epoch(pid, 6, false);
        assert!(!filter.accept_inbound(pid, 5, &short_hdr_pkt));
    }
}

struct CountingTunnelWrapper {
    inner: Arc<InMemoryTunnelPair>,
    probe_packets: Mutex<Vec<usize>>,
}

impl InProcessTunnelEndpoint for CountingTunnelWrapper {
    fn local_peer_id(&self) -> u32 {
        self.inner.local_peer_id()
    }
    fn try_send_datagram(
        &self,
        dst_peer_id: u32,
        wire_path_epoch: u8,
        traffic_class: TunnelTrafficClass,
        payload: Bytes,
    ) -> io::Result<()> {
        self.probe_packets.lock().unwrap().push(payload.len());
        self.inner
            .try_send_datagram(dst_peer_id, wire_path_epoch, traffic_class, payload)
    }
    fn poll_recv_datagram(&self, cx: &mut Context<'_>) -> Poll<Option<(u32, u8, Bytes)>> {
        self.inner.poll_recv_datagram(cx)
    }
    fn classify_peer_link(
        &self,
        dst_peer_id: u32,
    ) -> Option<(TransportLinkClass, Option<Duration>)> {
        self.inner.classify_peer_link(dst_peer_id)
    }
    fn reachable_peers(&self) -> Vec<u32> {
        self.inner.reachable_peers()
    }
}

#[tokio::test]
async fn test_weak_net_probe_restraint_and_post_clamp_smooth_convex_recovery() {
    let srv_id = VibeIdentity::generate("srv-weak-net").unwrap();
    let cli_id = VibeIdentity::generate("cli-weak-net").unwrap();
    let (tun_srv, tun_cli_raw) =
        InMemoryTunnelPair::new_pair(9001, 9002, TransportLinkClass::PunchedP2p);
    let tun_cli = Arc::new(CountingTunnelWrapper {
        inner: tun_cli_raw,
        probe_packets: Mutex::new(Vec::new()),
    });

    let server = VibeQuicServer::bind_with_tunnel(
        "127.0.0.1:0".parse().unwrap(),
        srv_id.clone(),
        crate::tests_v12::v12_bootstrap(),
        Some(tun_srv),
    )
    .unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);

    let client = VibeQuicClient::connect_pinned_over_tunnel(
        tun_cli.clone(),
        9001,
        &cli_id,
        srv_id.ed25519_pubkey,
        KeepAliveTier::ActiveStream,
    )
    .await
    .unwrap();

    let mut req = StartSessionRequest::default();
    req.app_id = 1;
    req.width = 1280;
    req.height = 720;
    req.fps_x100 = 6000;
    req.codec = 2;
    req.target_max_bitrate_kbps = 3_500;
    req.min_floor_bitrate_kbps = 1_500;
    let resp = client.start_session(&req).await.unwrap();
    assert!(resp.accepted && resp.negotiated_initial_bitrate_kbps <= 3_500);

    tokio::time::sleep(Duration::from_millis(20)).await;
    tun_cli.probe_packets.lock().unwrap().clear();

    let _ = client.bump_tunnel_epoch(9001).unwrap();
    tokio::time::sleep(Duration::from_millis(35)).await;

    let emitted = tun_cli.probe_packets.lock().unwrap().clone();
    let total_bytes: usize = emitted.iter().sum();
    let weak_probes = emitted
        .iter()
        .filter(|&&len| (395..=445).contains(&len))
        .count();
    let strong_probes = emitted
        .iter()
        .filter(|&&len| (446..1_200).contains(&len) || len > 1_200)
        .count();
    let quinn_path_responses = emitted.iter().filter(|&&len| len == 1_200).count();
    let non_path_response_bytes: usize = emitted.iter().filter(|&&len| len != 1_200).sum();
    assert!(
        !emitted.is_empty()
            && (395..=445).contains(&emitted[0])
            && (1..=2).contains(&weak_probes)
            && strong_probes == 0
            && (1..=4).contains(&quinn_path_responses)
            && non_path_response_bytes < 1_200,
        "weak 3.5 Mbps link must emit 376B weak probe first (~404B wire, 3x >= 1200B), zero strong probes, and bounded quinn 1200B PATH_RESPONSEs (emitted {:?}, total {} B, non_1200 {} B)",
        emitted,
        total_bytes,
        non_path_response_bytes
    );
    let _ = DGRAM_PATH_MIGRATION_PROBE;

    client.close();
    server.shutdown();

    let mut gcc = VibeGccController::new(80_000, 4_000, 12_000, 0);
    for step in 1..=12u32 {
        let t = (step as u64) * 45_000;
        let fb = TransportFeedbackPacket {
            feedback_seq: step,
            received_packets_window: 40,
            lost_packets_window: 0,
            decoder_pending_frames: 0,
            track_id: 0,
            ltr_control_byte: 0,
            avg_decode_time_us: 1_500,
            last_acked_ltr_frame_id: 0,
            last_decoded_frame_id: step,
            samples: vec![
                PacketArrivalSample {
                    tw_seq: step * 2,
                    send_ts_us: t,
                    recv_ts_us: t + 10_000,
                    wire_bytes: 1200,
                },
                PacketArrivalSample {
                    tw_seq: step * 2 + 1,
                    send_ts_us: t + 3_000,
                    recv_ts_us: t + 13_000,
                    wire_bytes: 1200,
                },
            ],
            extra_track_blocks: Vec::new(),
        };
        gcc.on_transport_feedback(&fb, Some(10_000));
    }
    assert!(
        gcc.current_decision(crate::gcc::LossRecoveryAction::None)
            .recommended_encoder_bitrate_kbps
            >= 78_000
    );

    gcc.on_path_changed(None);
    gcc.enter_transient_handover_clamp(18_000);
    assert_eq!(
        gcc.current_decision(crate::gcc::LossRecoveryAction::None)
            .recommended_encoder_bitrate_kbps,
        18_000
    );

    let mut rates = Vec::new();
    for i in 1..=6u32 {
        let seq = 20 + i;
        let t = 600_000 + (i as u64) * 45_000;
        let fb = TransportFeedbackPacket {
            feedback_seq: seq,
            received_packets_window: 25,
            lost_packets_window: 0,
            decoder_pending_frames: 0,
            track_id: 0,
            ltr_control_byte: 0,
            avg_decode_time_us: 1_500,
            last_acked_ltr_frame_id: 0,
            last_decoded_frame_id: seq,
            samples: vec![
                PacketArrivalSample {
                    tw_seq: seq * 2,
                    send_ts_us: t,
                    recv_ts_us: t + 12_000,
                    wire_bytes: 900,
                },
                PacketArrivalSample {
                    tw_seq: seq * 2 + 1,
                    send_ts_us: t + 3_000,
                    recv_ts_us: t + 15_000,
                    wire_bytes: 900,
                },
            ],
            extra_track_blocks: Vec::new(),
        };
        let dec = gcc.on_transport_feedback(&fb, Some(12_000));
        assert_eq!(dec.state, BandwidthUsageState::Normal);
        rates.push(dec.recommended_encoder_bitrate_kbps);
    }
    for w in rates.windows(2) {
        assert!(
            w[1] >= w[0],
            "recovery curve must be monotonically non-decreasing: {:?}",
            rates
        );
    }
    assert!(
        rates[0] < 60_000 && *rates.last().unwrap() >= 76_000,
        "must ramp smoothly without 1-step jump and reach >=76 Mbps within 6 steps: {:?}",
        rates
    );
}

#[test]
fn test_cross_ffi_concurrent_session_close_and_media_io_stress() {
    let srv_cn = CString::new("ffi-stress-srv").unwrap();
    let cli_cn = CString::new("ffi-stress-cli").unwrap();
    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let cat_c = CString::new(r#"{"maxLtrSlots":2,"videoProfiles":[{"codec":2,"bitDepth":8,"chromaSubsampling":1,"colorTransfer":1,"maxWidth":1920,"maxHeight":1080,"maxFpsX100":6000,"hardwareAccelerated":true,"lowLatencyFeature":true}]}"#).unwrap();

    for round in 0..8u32 {
        let mut srv_pub_ptr: *mut std::ffi::c_char = std::ptr::null_mut();
        let mut cli_pub_ptr: *mut std::ffi::c_char = std::ptr::null_mut();
        let (srv_id, cli_id) = unsafe {
            (
                vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub_ptr),
                vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub_ptr),
            )
        };
        assert!(srv_id != 0 && cli_id != 0);
        let srv_pub = unsafe { std::ffi::CStr::from_ptr(srv_pub_ptr) }.to_owned();
        let cli_pub = unsafe { std::ffi::CStr::from_ptr(cli_pub_ptr) }.to_owned();
        vibe_free_string(srv_pub_ptr);
        vibe_free_string(cli_pub_ptr);

        let mut port: u16 = 0;
        let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, srv_cn.as_ptr(), &mut port) };
        assert!(srv_h != 0 && port != 0);
        assert_eq!(
            unsafe { vibe_server_authorize_ed25519(srv_h, cli_pub.as_ptr(), 0) },
            0
        );

        let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
        let mut init_kbps: u32 = 0;
        let cli_h = unsafe {
            vibe_client_connect_and_launch_with_catalog(
                addr_c.as_ptr(),
                cli_id,
                srv_pub.as_ptr(),
                1,
                1920,
                1080,
                6000,
                30_000,
                cat_c.as_ptr(),
                &mut init_kbps,
            )
        };
        assert!(cli_h != 0);

        let stop = Arc::new(AtomicBool::new(false));
        let mut workers = Vec::new();

        {
            let stop_c = stop.clone();
            workers.push(thread::spawn(move || {
                let frame = [0x5Au8; 2048];
                let mut fid = 1u32;
                while !stop_c.load(Ordering::Relaxed) {
                    let flags = VIDEO_FLAG_END_OF_FRAME
                        | if fid % 15 == 1 { VIDEO_FLAG_KEYFRAME } else { 0 };
                    let _ = unsafe {
                        vibe_server_send_video_frame_packetized_ex(
                            srv_h,
                            0,
                            fid,
                            flags,
                            0,
                            0,
                            10,
                            1,
                            0,
                            0,
                            0,
                            0,
                            frame.as_ptr(),
                            frame.len(),
                        )
                    };
                    fid = fid.wrapping_add(1);
                }
            }));
        }

        {
            let stop_c = stop.clone();
            workers.push(thread::spawn(move || {
                let mut buf = vec![0u8; 8192];
                let mut track_id: u8 = 0;
                let mut frame_id: u32 = 0;
                let mut flags: u8 = 0;
                let mut ltr_slot: i8 = 0;
                while !stop_c.load(Ordering::Relaxed) {
                    let n = unsafe {
                        vibe_client_pop_video_frame(
                            cli_h,
                            &mut track_id,
                            &mut frame_id,
                            &mut flags,
                            &mut ltr_slot,
                            buf.as_mut_ptr(),
                            buf.len(),
                        )
                    };
                    if n > 0 && ltr_slot >= 0 {
                        let _ = vibe_client_confirm_ltr_decoded(
                            cli_h,
                            track_id,
                            (ltr_slot as u8) & 1,
                            frame_id,
                        );
                    }
                }
            }));
        }

        {
            let stop_c = stop.clone();
            workers.push(thread::spawn(move || {
                let mut ep = 1u64;
                while !stop_c.load(Ordering::Relaxed) {
                    let _ = unsafe {
                        vibe_client_notify_path_handover_ex(
                            cli_h,
                            100 + (round as u64) * 16 + ep,
                            ep as u32,
                            std::ptr::null(),
                        )
                    };
                    ep += 1;
                    thread::sleep(Duration::from_millis(2));
                }
            }));
        }

        thread::sleep(Duration::from_millis(12));
        if round % 2 == 0 {
            vibe_client_close(cli_h);
            vibe_server_stop(srv_h);
        } else {
            vibe_server_stop(srv_h);
            vibe_client_close(cli_h);
        }
        stop.store(true, Ordering::Release);
        for w in workers {
            w.join().expect("FFI worker thread panicked or deadlocked!");
        }
        vibe_identity_destroy(cli_id);
        vibe_identity_destroy(srv_id);
    }
}
