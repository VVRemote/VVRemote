//! Round 3, Round 4 & Round 5 Audit Unit Tests for `easytier-ffi`, `easytier::peers`, and `easytier::tunnel::udp`:
//! 1. `SEC-R3-01`, `PEER-R4-01` & `R5-PEER`: Single `OwnedInflightConnAddGuard`, pre-enabled
//!    `notified` wakeup in `Peer::select_conn`, deferred `peer_identity_type / peer_public_key`
//!    write on `conns.insert`, and synchronous `PeerConnRemoved` on `Peer::drop`.
//! 2. `PERF-R3-03`: Zero-copy `BytesMut` `build_vsp_zc_packet` + `extract_inbound_vsp_packet`
//!    round-trip and 64-byte-aligned `AtomicPeerLinkCache` 30-bit `rtt_us` lock-free lookup.
//! 3. `UDP-R4-01` & `TOUCH-R5-01`: Bounded `20ms` transient NIC flap classification and
//!    `vibe_server_clear_authorized_ed25519` C-ABI re-export verification.

use std::ffi::{CStr, CString};
use std::mem::align_of;
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use easytier::{
    common::{
        config::{ConfigLoader, NetworkIdentity, TomlConfigLoader},
        global_ctx::{GlobalCtx, GlobalCtxEvent},
    },
    peers::{
        create_packet_recv_chan, peer::Peer, peer_conn::PeerConn, peer_map::PeerMap,
        peer_session::PeerSessionStore,
    },
    tunnel::{
        packet_def::ZCPacket,
        ring::create_ring_tunnel_pair,
        udp::{UDP_TRANSIENT_NIC_BACKOFF, is_transient_nic_udp_recv_error},
    },
};

use crate::pipe_scheduler::{build_vsp_zc_packet, extract_inbound_vsp_packet};
use crate::pipe_topology::{AtomicPeerLinkCache, RawPeerLinkKind};
use crate::{
    VSP_TOUCH_PHASE_CANCEL_ALL, VSP_TOUCH_TOOL_PEN_ERASER, vibe_free_string, vibe_identity_destroy,
    vibe_identity_generate, vibe_server_authorize_ed25519, vibe_server_clear_authorized_ed25519,
    vibe_server_start, vibe_server_stop,
};

fn make_test_global_ctx() -> Arc<GlobalCtx> {
    let cfg = TomlConfigLoader::default();
    cfg.set_network_identity(NetworkIdentity::new(
        "r3-sec-net".to_string(),
        "r3-sec-secret".to_string(),
    ));
    Arc::new(GlobalCtx::new(cfg))
}

#[test]
fn test_perf_r3_03_udp_r4_01_and_touch_r5_01_ffi_clear_authorized_ed25519() {
    assert_eq!(align_of::<AtomicPeerLinkCache>(), 64);
    assert_eq!(UDP_TRANSIENT_NIC_BACKOFF, Duration::from_millis(20));
    assert_eq!(VSP_TOUCH_TOOL_PEN_ERASER, 3);
    assert_eq!(VSP_TOUCH_PHASE_CANCEL_ALL, 8);
    assert_eq!(vibe_server_clear_authorized_ed25519(0), -1);

    let cn = CString::new("ffi-r5-srv").unwrap();
    let mut pub_ptr = ptr::null_mut();
    let id_h = unsafe { vibe_identity_generate(cn.as_ptr(), &mut pub_ptr) };
    let hex = unsafe { CStr::from_ptr(pub_ptr).to_str().unwrap().to_owned() };
    vibe_free_string(pub_ptr);
    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("FFI-R5-Host").unwrap();
    let mut port = 0u16;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), id_h, host_c.as_ptr(), &mut port) };
    let hex_c = CString::new(hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, hex_c.as_ptr(), 0) },
        0
    );
    assert_eq!(vibe_server_clear_authorized_ed25519(srv_h), 0);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(id_h);

    assert!(is_transient_nic_udp_recv_error(&std::io::Error::new(
        std::io::ErrorKind::AddrNotAvailable,
        "eaddrnotavail"
    )));
    assert!(is_transient_nic_udp_recv_error(
        &std::io::Error::from_raw_os_error(10049)
    ));
    assert!(is_transient_nic_udp_recv_error(
        &std::io::Error::from_raw_os_error(10050)
    ));
    #[cfg(unix)]
    {
        assert!(is_transient_nic_udp_recv_error(
            &std::io::Error::from_raw_os_error(easytier::nix::libc::ENETDOWN)
        ));
        assert!(is_transient_nic_udp_recv_error(
            &std::io::Error::from_raw_os_error(easytier::nix::libc::EADDRNOTAVAIL)
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    assert!(is_transient_nic_udp_recv_error(
        &std::io::Error::from_raw_os_error(easytier::nix::libc::ENONET)
    ));
    assert!(!is_transient_nic_udp_recv_error(&std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "eacces"
    )));

    let cache = AtomicPeerLinkCache::new();
    cache.store_test_entries_with_rtt(&[
        (101, RawPeerLinkKind::PunchedP2p, Some(1_850)),
        (202, RawPeerLinkKind::MeteredRelay, Some(48_200)),
        (303, RawPeerLinkKind::PunchedP2p, None),
    ]);

    assert_eq!(
        cache.lookup_fast_with_rtt(101),
        (Some((RawPeerLinkKind::PunchedP2p, Some(1_850))), false)
    );
    assert_eq!(
        cache.lookup_fast_with_rtt(202),
        (Some((RawPeerLinkKind::MeteredRelay, Some(48_200))), false)
    );
    assert_eq!(
        cache.lookup_fast_with_rtt(303),
        (Some((RawPeerLinkKind::PunchedP2p, None)), false)
    );
    assert_eq!(cache.lookup_fast_with_rtt(999), (None, false));

    for sz in [0usize, 64, 1_200, 3_200] {
        let raw: Vec<u8> = (0..sz).map(|i| ((i * 19 + 7) & 0xFF) as u8).collect();
        let pkt = build_vsp_zc_packet(11, 22, 47, &raw);
        let (src_pid, ep, extracted) =
            extract_inbound_vsp_packet(pkt).expect("must decode VSP raw packet");
        assert_eq!((src_pid, ep), (11, 47));
        assert_eq!(extracted.as_ref(), raw.as_slice());
    }
}

#[test]
fn test_sec_r3_01_peer_r4_01_single_owned_guard_select_conn_and_sync_drop_event() {
    let rt = easytier::tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let ctx1 = make_test_global_ctx();
        let ctx2 = make_test_global_ctx();
        let mut ev_sub = ctx1.subscribe();
        let (tx1, mut rx1) = create_packet_recv_chan();
        let (tx2, mut rx2) = create_packet_recv_chan();

        let local_pid = 10_001u32;
        let remote_pid = 20_002u32;

        let peer = Arc::new(Peer::new(remote_pid, tx1.clone(), ctx1.clone()));
        assert!(peer.is_idle_for_gc());
        assert!(peer.get_peer_identity_type().is_none());
        assert!(peer.get_peer_public_key().is_none());
        let owned_guard = peer.begin_owned_inflight_conn_add();
        assert_eq!(peer.inflight_adding_conn_count(), 1);
        assert!(!peer.is_idle_for_gc());

        let (c_tun, s_tun) = create_ring_tunnel_pair();
        let ps = Arc::new(PeerSessionStore::new());
        let mut c_conn = PeerConn::new(local_pid, ctx1.clone(), Box::new(c_tun), ps.clone());
        let mut s_conn = PeerConn::new(remote_pid, ctx2.clone(), Box::new(s_tun), ps.clone());
        let (r1, r2) = easytier::tokio::join!(
            c_conn.do_handshake_as_client(),
            s_conn.do_handshake_as_server()
        );
        r1.unwrap();
        r2.unwrap();
        s_conn.start_recv_loop(tx2.clone()).await;

        let peer_sender = peer.clone();
        let send_handle = easytier::tokio::spawn(async move {
            let mut pkt = ZCPacket::new_with_payload(b"early-reply");
            pkt.fill_peer_manager_hdr(
                local_pid,
                remote_pid,
                easytier::tunnel::packet_def::PacketType::Data as u8,
            );
            peer_sender.send_msg(pkt).await
        });

        easytier::tokio::time::sleep(Duration::from_millis(5)).await;
        peer.add_peer_conn_with_owned_guard(c_conn, owned_guard)
            .await
            .unwrap();
        assert_eq!(peer.inflight_adding_conn_count(), 0);
        assert!(peer.get_peer_identity_type().is_some());
        assert!(peer.get_peer_public_key().is_some());

        send_handle
            .await
            .unwrap()
            .expect("early send_msg during inflight add_peer_conn_with_owned_guard must succeed");
        let received = easytier::tokio::time::timeout(Duration::from_secs(1), rx2.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.payload(), b"early-reply");

        drop(peer);
        let mut saw_conn_removed = false;
        while let Ok(ev) = ev_sub.try_recv() {
            if matches!(ev, GlobalCtxEvent::PeerConnRemoved(_)) {
                saw_conn_removed = true;
            }
        }
        assert!(
            saw_conn_removed,
            "Peer::drop must synchronously emit GlobalCtxEvent::PeerConnRemoved"
        );

        let peer_map = Arc::new(PeerMap::new(tx1, ctx1.clone(), local_pid));
        let (c_tun2, s_tun2) = create_ring_tunnel_pair();
        let ps2 = Arc::new(PeerSessionStore::new());
        let mut c_conn2 = PeerConn::new(local_pid, ctx1.clone(), Box::new(c_tun2), ps2.clone());
        let mut s_conn2 = PeerConn::new(30_003, ctx2.clone(), Box::new(s_tun2), ps2);
        let (h1, h2) = easytier::tokio::join!(
            c_conn2.do_handshake_as_client(),
            s_conn2.do_handshake_as_server()
        );
        h1.unwrap();
        h2.unwrap();
        peer_map.add_new_peer_conn(c_conn2).await.unwrap();
        let tracked = peer_map.get_peer_by_id(30_003).unwrap();
        assert_eq!(tracked.inflight_adding_conn_count(), 0);
        let conns = peer_map.list_peer_conns(30_003).await.unwrap();
        peer_map
            .close_peer_conn(30_003, &conns[0].conn_id.parse().unwrap())
            .await
            .unwrap();
        easytier::tokio::time::sleep(Duration::from_millis(20)).await;

        // Closing a socket precedes the three-second map cleanup. In that
        // interval the disconnected entry must not claim a direct route.
        use easytier::peers::route_trait::NextHopPolicy;
        assert!(peer_map.has_peer(30_003));
        assert!(!peer_map.has_live_peer(30_003));
        assert_eq!(peer_map.get_gateway_peer_id(30_003, NextHopPolicy::LeastHop).await, None);
        let hold_inflight = tracked.begin_inflight_conn_add();
        assert!(peer_map.has_live_peer(30_003));
        assert_eq!(peer_map.get_gateway_peer_id(30_003, NextHopPolicy::LeastHop).await, Some(30_003));
        peer_map.clean_peer_without_conn().await;
        assert!(peer_map.has_peer(30_003));
        drop(hold_inflight);
        peer_map.clean_peer_without_conn().await;
        assert!(!peer_map.has_peer(30_003));
        let _ = &mut rx1;
        drop(s_conn);
        drop(s_conn2);
    });
}

#[test]
fn test_r5_d8_atomic_peer_link_cache_concurrent_refresh_never_false_misses() {
    use crate::pipe_topology::{RawPeerPathSnapshot, TopologyCache};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    let cache = Arc::new(AtomicPeerLinkCache::new());
    let make_topo = |ids: &[u32]| -> TopologyCache {
        let mut by_peer = HashMap::new();
        let mut ordered = Vec::new();
        for &pid in ids {
            let snap = RawPeerPathSnapshot {
                peer_id: pid,
                hostname: format!("p-{}", pid),
                virtual_ipv4: String::new(),
                ula_endpoint: String::new(),
                link_kind: RawPeerLinkKind::PunchedP2p,
                route_kind: crate::pipe_topology::PeerRoute::Direct,
                cost: 1,
                overlay_cost: Some(1),
                rtt_us: Some(2_500),
                tunnel_proto: "udp".into(),
            };
            by_peer.insert(pid, snap.clone());
            ordered.push(snap);
        }
        TopologyCache {
            by_peer,
            ordered,
            ..Default::default()
        }
    };
    let topo_b_only = make_topo(&[200]);
    let topo_a_and_b = make_topo(&[100, 200]);
    cache.refresh_from(&topo_b_only);

    let stop = Arc::new(AtomicBool::new(false));
    let cache_reader = cache.clone();
    let stop_reader = stop.clone();
    let reader = std::thread::spawn(move || {
        while !stop_reader.load(Ordering::Relaxed) {
            let (hit, has_overflow) = cache_reader.lookup_fast_with_rtt(200);
            assert!(
                hit.is_some() || has_overflow,
                "active peer 200 must NEVER suffer a transient false (None, false) miss during slot shift!"
            );
        }
    });

    for _ in 0..4_000 {
        cache.refresh_from(&topo_a_and_b);
        cache.refresh_from(&topo_b_only);
    }
    stop.store(true, Ordering::Release);
    reader.join().unwrap();
}

#[test]
fn test_r6_d2_reentrant_ffi_helper_block_on_never_panics_inside_tokio_runtimes() {
    use crate::android_events::ffi_helper_block_on;

    let cur_rt = easytier::tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let v_cur = cur_rt.block_on(async {
        ffi_helper_block_on(async {
            easytier::tokio::time::sleep(Duration::from_millis(4)).await;
            77u32
        })
    });
    assert_eq!(v_cur, 77);

    let mt_rt = easytier::tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let v_mt = mt_rt.block_on(async {
        ffi_helper_block_on(async {
            easytier::tokio::time::sleep(Duration::from_millis(4)).await;
            88u32
        })
    });
    assert_eq!(v_mt, 88);
}

#[test]
fn test_r6_d5_easytier_dns_fake_ip_v4_mapped_and_rfc6052_nat64_filter() {
    use easytier::common::dns::is_fake_ip_addr;

    for fake in [
        "198.18.0.1",
        "198.19.255.254",
        "::ffff:198.18.0.2",
        "::ffff:198.19.12.34",
        "64:ff9b::198.18.1.9",
        "64:ff9b::c613:0102",
    ] {
        assert!(is_fake_ip_addr(fake.parse().unwrap()), "{} must be detected as Fake-IP", fake);
    }
    for real in ["198.17.255.255", "198.20.0.1", "1.1.1.1", "240e:3b7::1", "64:ff9b::0808:0808"] {
        assert!(!is_fake_ip_addr(real.parse().unwrap()), "{} must NOT be flagged as Fake-IP", real);
    }
}
