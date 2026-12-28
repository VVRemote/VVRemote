//! Round 2/3 Cross-Repo Audit Integration Tests (ULA Peer Auto-Extract & SSOT C-ABIs, `< 350` lines).

use std::ffi::{CStr, CString};
use std::net::SocketAddr;
use std::time::Duration;

use crate::congestion::KeepAliveTier;
use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{HostBootstrapSnapshot, VibeQuicClient, VibeQuicServer};
use crate::protocol::{
    HostCapabilities, KeyStateSyncMessage, PERM_ALL_DEFAULT, POINTER_HAS_WHEEL_RX_RY,
    VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK, VIDEO_FLAG_LTR_REPAIR,
};
use crate::server_input::VibeCServerInputEvent;
use crate::transport::{
    InMemoryTunnelPair, TransportLinkClass, VibeHybridUdpSocket, encode_stateless_tunnel_ula,
};
use crate::{
    CLIENTS, SERVERS, VIBE_ERR_EINVAL, VIBE_ERR_ENOSPC, VibeCKeyStateSync, VibeCTouchContact,
    VibeCTouchFrameInfo, vibe_client_close, vibe_client_confirm_ltr_decoded,
    vibe_client_connect_and_launch, vibe_client_notify_path_handover_ex,
    vibe_client_pop_video_frame, vibe_client_send_pointer_key_and_wheel,
    vibe_client_send_quick_input, vibe_client_send_touch_frame, vibe_free_string,
    vibe_identity_destroy, vibe_identity_generate, vibe_server_authorize_ed25519,
    vibe_server_pop_input_event, vibe_server_pop_key_sync, vibe_server_pop_touch_frame,
    vibe_server_send_video_frame_packetized_ex, vibe_server_send_video_shard,
    vibe_server_send_video_shard_timed, vibe_server_start, vibe_server_stop,
};

#[test]
fn test_ula_tunnel_peer_id_auto_extract_and_all_ssot_c_abi_exports() {
    crate::vibe_runtime().block_on(async {
        let srv_id = VibeIdentity::generate("r2-ula-srv").unwrap();
        let cli_id = VibeIdentity::generate("r2-ula-cli").unwrap();
        let (srv_tun, cli_tun) =
            InMemoryTunnelPair::new_pair(0xCAFE_1234, 0xBEEF_5678, TransportLinkClass::PunchedP2p);
        let mut bootstrap = HostBootstrapSnapshot {
            server_uuid: "r2-ula-uuid".into(),
            host_name: "R2-ULA-Host".into(),
            running_app_id: 0,
            running_app_title: String::new(),
            active_width: 1920,
            active_height: 1080,
            active_fps_x100: 6_000,
            applist_etag: "etag".into(),
            capabilities: HostCapabilities::default(),
            apps: Vec::new(),
        };
        bootstrap.capabilities.ltr_frame_repair_capable = true;
        let srv = VibeQuicServer::bind_with_tunnel(
            "127.0.0.1:0".parse().unwrap(),
            srv_id.clone(),
            bootstrap,
            Some(srv_tun),
        )
        .unwrap();
        srv.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT);

        let cli_sock =
            VibeHybridUdpSocket::bind_with_tunnel("127.0.0.1:0".parse().unwrap(), 2, Some(cli_tun))
                .unwrap();
        let ula_addr = encode_stateless_tunnel_ula(0xCAFE_1234, 5);
        let cli = VibeQuicClient::connect_with_hybrid_socket(
            cli_sock,
            ula_addr,
            &cli_id,
            srv_id.ed25519_pubkey,
            KeepAliveTier::ActiveStream,
        )
        .await
        .unwrap();
        assert_eq!(cli.tunnel_server_peer_id(), 0xCAFE_1234);
        assert_eq!(cli.hybrid_socket().current_tunnel_epoch(), 5);
        assert_eq!(cli.notify_path_handover(77).unwrap(), 6);
        let previous = cli.handover_gen.load(std::sync::atomic::Ordering::Acquire);
        // A second OS notification may reuse the socket, but old discovery
        // results must no longer be able to commit their chosen path.
        cli.notify_path_handover(78).unwrap();
        assert!(cli.handover_gen.load(std::sync::atomic::Ordering::Acquire) > previous);
        // A caller that never took a desktop ticket can still submit an
        // explicitly numbered OS handover without changing hint or address.
        let cli = std::sync::Arc::new(cli);
        let handle = crate::NEXT_HANDLE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        CLIENTS.insert(handle, cli.clone());
        assert_eq!(
            unsafe { vibe_client_notify_path_handover_ex(handle, 0, 7, std::ptr::null()) },
            0
        );
        assert_eq!(
            cli.last_handover_epoch
                .load(std::sync::atomic::Ordering::Acquire),
            7
        );
        assert_eq!(
            cli.last_network_hint
                .load(std::sync::atomic::Ordering::Acquire),
            78
        );
        CLIENTS.remove(&handle);
        cli.close();
        srv.shutdown();
    });

    let srv_cn = CString::new("r2-ffi-srv").unwrap();
    let cli_cn = CString::new("r2-ffi-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (std::ptr::null_mut(), std::ptr::null_mut());
    let srv_id_h = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id_h = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("R2-FFI-Host").unwrap();
    let mut port: u16 = 0;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id_h, host_c.as_ptr(), &mut port) };
    let cli_pub_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_pub_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );

    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_pub_c = CString::new(srv_hex).unwrap();
    let mut init_kbps: u32 = 0;
    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli_id_h,
            srv_pub_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            30_000,
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0);
    CLIENTS.get(&cli_h).unwrap().set_auto_confirm_ltr(false);

    let dummy_nal = [0, 0, 0, 1, 0x65, 0x11];
    assert_eq!(
        unsafe {
            vibe_server_send_video_shard(
                srv_h,
                1,
                0,
                2,
                VIDEO_FLAG_KEYFRAME,
                0,
                dummy_nal.as_ptr(),
                dummy_nal.len(),
            )
        },
        VIBE_ERR_EINVAL
    );
    assert_eq!(
        unsafe {
            vibe_server_send_video_shard_timed(
                srv_h,
                1,
                0,
                2,
                VIDEO_FLAG_KEYFRAME,
                0,
                100,
                50,
                200,
                10,
                dummy_nal.as_ptr(),
                dummy_nal.len(),
            )
        },
        VIBE_ERR_EINVAL
    );

    let frame1 = vec![0x42u8; 2048];
    let offer_key = |id| {
        assert!(
            unsafe {
                vibe_server_send_video_frame_packetized_ex(
                    srv_h,
                    0,
                    id,
                    if id == 0 {
                        VIDEO_FLAG_KEYFRAME
                    } else {
                        VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK
                    },
                    0,
                    0,
                    10,
                    2,
                    400,
                    120,
                    950,
                    80,
                    frame1.as_ptr(),
                    frame1.len(),
                )
            } >= 4
        );
    };
    let wait_ready = || {
        let end = std::time::Instant::now() + Duration::from_millis(500);
        while CLIENTS
            .get(&cli_h)
            .unwrap()
            .received_reassembled_frames
            .lock()
            .unwrap()
            .is_empty()
        {
            assert!(
                std::time::Instant::now() < end,
                "video did not reach the ready queue"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    offer_key(0);
    wait_ready();

    let touch_info_in = VibeCTouchFrameInfo {
        track_id: 2,
        frame_seq: 901,
        client_ts_us: 123_456_789,
        contact_count: 2,
        reserved_pad: 0,
    };
    let contacts_in = [
        VibeCTouchContact {
            pointer_id: 7,
            tool_type: 2,
            phase: 1,
            norm_x: 0.375,
            norm_y: 0.625,
            pressure: 0.92,
            tilt_x_deg: -15,
            tilt_y_deg: 22,
            twist_deg: 135,
            barrel_buttons: 0x0003,
        },
        VibeCTouchContact {
            pointer_id: 8,
            tool_type: 1,
            phase: 2,
            norm_x: 0.8,
            norm_y: 0.2,
            pressure: 0.5,
            tilt_x_deg: 0,
            tilt_y_deg: 0,
            twist_deg: 0,
            barrel_buttons: 0,
        },
    ];
    assert_eq!(
        unsafe {
            vibe_client_send_touch_frame(
                cli_h,
                &touch_info_in,
                contacts_in.as_ptr(),
                contacts_in.len(),
            )
        },
        0
    );
    let cli_arc = CLIENTS.get(&cli_h).unwrap().value().clone();
    crate::vibe_runtime().block_on(async {
        cli_arc
            .send_key_state_sync(&KeyStateSyncMessage {
                track_id: 1,
                sync_seq: 55,
                all_keys_up: false,
                modifiers_mask: 0x05,
                pressed_vk_codes: vec![0x11, 0x57, 0x10],
            })
            .await
            .unwrap();
    });
    assert_eq!(
        vibe_client_send_quick_input(cli_h, 10, 0x0001_0000, 1200, -800),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            11,
            20,
            10,
            POINTER_HAS_WHEEL_RX_RY,
            120,
            0,
            0x04,
            0,
            0,
            0,
            0,
        ),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            12,
            25,
            10,
            POINTER_HAS_WHEEL_RX_RY,
            120,
            0,
            0x04,
            0,
            0,
            0,
            0,
        ),
        0
    );

    std::thread::sleep(Duration::from_millis(60));

    let override_sa: SocketAddr = format!("127.0.0.1:{}", port).parse().unwrap();
    let alt_c = CString::new("127.0.0.1:65530").unwrap();
    let orig_c = CString::new(override_sa.to_string()).unwrap();
    assert_eq!(
        unsafe { vibe_client_notify_path_handover_ex(cli_h, 888, 3, alt_c.as_ptr()) },
        0
    );
    assert_eq!(
        CLIENTS.get(&cli_h).unwrap().effective_server_addr(),
        "127.0.0.1:65530".parse::<SocketAddr>().unwrap()
    );
    assert_eq!(
        unsafe { vibe_client_notify_path_handover_ex(cli_h, 889, 4, orig_c.as_ptr()) },
        0
    );

    // A delayed probe from a previous Android network must not point this
    // connection back at the old address, even during rebind coalescing.
    let generation = cli_arc
        .handover_gen
        .load(std::sync::atomic::Ordering::Acquire);
    for epoch in [3, 4] {
        let _ = unsafe { vibe_client_notify_path_handover_ex(cli_h, 888, epoch, alt_c.as_ptr()) };
        assert_eq!(
            cli_arc.effective_server_addr(),
            override_sa,
            "stale endpoint epoch {epoch}"
        );
        assert_eq!(
            cli_arc
                .last_network_hint
                .load(std::sync::atomic::Ordering::Acquire),
            889
        );
        assert_eq!(
            cli_arc
                .handover_gen
                .load(std::sync::atomic::Ordering::Acquire),
            generation
        );
    }
    std::thread::sleep(Duration::from_millis(40));

    let (mut v_tid, mut v_fid, mut v_flags, mut v_ltr) = (9u8, 0u32, 0u8, -2i8);
    // The old picture crossed two handovers and a 100 ms consumer pause.
    // Its replacement must still satisfy the original non-consuming ENOSPC check.
    assert!(cli_arc.pop_reassembled_video_frame().is_none());
    assert!(cli_arc.reassembler.lock().unwrap().needs_ltr_repair(0));
    offer_key(1);
    wait_ready();
    let mut small_vbuf = [0u8; 64];
    assert_eq!(
        unsafe {
            vibe_client_pop_video_frame(
                cli_h,
                &mut v_tid,
                &mut v_fid,
                &mut v_flags,
                &mut v_ltr,
                small_vbuf.as_mut_ptr(),
                small_vbuf.len(),
            )
        },
        VIBE_ERR_ENOSPC as isize
    );
    let mut full_vbuf = vec![0u8; 4096];
    let popped_len = unsafe {
        vibe_client_pop_video_frame(
            cli_h,
            &mut v_tid,
            &mut v_fid,
            &mut v_flags,
            &mut v_ltr,
            full_vbuf.as_mut_ptr(),
            full_vbuf.len(),
        )
    };
    assert_eq!(
        (popped_len, v_tid, v_fid, v_ltr),
        (frame1.len() as isize, 0, 1, 0)
    );
    assert_eq!(&full_vbuf[..frame1.len()], frame1.as_slice());

    assert_eq!(vibe_client_confirm_ltr_decoded(cli_h, 0, 0, 1), 0);
    std::thread::sleep(Duration::from_millis(40));

    let frame2_repair = vec![0x77u8; 512];
    assert!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                srv_h,
                0,
                2,
                VIDEO_FLAG_LTR_REPAIR,
                1,
                0,
                0,
                0,
                200,
                50,
                400,
                30,
                frame2_repair.as_ptr(),
                frame2_repair.len(),
            )
        } >= 1
    );
    wait_ready();
    let popped_len2 = unsafe {
        vibe_client_pop_video_frame(
            cli_h,
            &mut v_tid,
            &mut v_fid,
            &mut v_flags,
            &mut v_ltr,
            full_vbuf.as_mut_ptr(),
            full_vbuf.len(),
        )
    };
    assert_eq!((popped_len2, v_fid, v_ltr), (512, 2, -1));

    let mut ks_meta = VibeCKeyStateSync::default();
    let mut tiny_vks = [0u32; 2];
    assert_eq!(
        unsafe { vibe_server_pop_key_sync(srv_h, &mut ks_meta, tiny_vks.as_mut_ptr(), 2) },
        VIBE_ERR_ENOSPC
    );
    assert_eq!(ks_meta.pressed_vk_count, 3);
    let mut full_vks = [0u32; 8];
    assert_eq!(
        unsafe { vibe_server_pop_key_sync(srv_h, &mut ks_meta, full_vks.as_mut_ptr(), 8) },
        1
    );
    assert_eq!(
        (
            ks_meta.track_id,
            ks_meta.sync_seq,
            ks_meta.all_keys_up,
            ks_meta.modifiers_mask,
            ks_meta.pressed_vk_count
        ),
        (1, 55, 0, 0x05, 3)
    );
    assert_eq!(&full_vks[..3], &[0x11, 0x57, 0x10]);
    assert_eq!(
        unsafe { vibe_server_pop_key_sync(srv_h, &mut ks_meta, full_vks.as_mut_ptr(), 8) },
        0
    );

    let mut tf_info = VibeCTouchFrameInfo::default();
    let mut one_contact = [VibeCTouchContact::default(); 1];
    assert_eq!(
        unsafe { vibe_server_pop_touch_frame(srv_h, &mut tf_info, one_contact.as_mut_ptr(), 1) },
        VIBE_ERR_ENOSPC
    );
    assert_eq!(tf_info.contact_count, 2);
    let mut out_contacts = [VibeCTouchContact::default(); 4];
    assert_eq!(
        unsafe { vibe_server_pop_touch_frame(srv_h, &mut tf_info, out_contacts.as_mut_ptr(), 4) },
        1
    );
    assert_eq!(
        (
            tf_info.track_id,
            tf_info.frame_seq,
            tf_info.client_ts_us,
            tf_info.contact_count
        ),
        (2, 901, 123_456_789, 2)
    );
    assert_eq!(out_contacts[0], contacts_in[0]);
    assert_eq!(out_contacts[1], contacts_in[1]);

    let mut iev = VibeCServerInputEvent::default();
    let mut wheel_events = Vec::new();
    while unsafe { vibe_server_pop_input_event(srv_h, &mut iev) } == 1 {
        assert_ne!(iev.button_flags, 0x0001_0000);
        wheel_events.push((iev.wheel_v_120, iev.button_flags));
    }
    assert!(!wheel_events.is_empty());
    assert_eq!(wheel_events[0].1, 0x04);
    assert_eq!(
        wheel_events.iter().map(|(w, _)| *w as i32).sum::<i32>(),
        120
    );
    assert!(SERVERS.get(&srv_h).is_some());

    // Reproduce both control-stream and touch-uni-stream locks held during a
    // route stall while Android UI thread dispatches touch + focus-loss release.
    let stalled = cli_arc.persistent_ctrl_bi.blocking_lock();
    let stalled_touch = cli_arc.persistent_touch_uni.stream.blocking_lock();
    let cli_for_touch = cli_arc.clone();
    let (done, result) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        assert!(
            cli_for_touch.enqueue_touch(crate::channels::TouchPenContactFrame {
                track_id: 2,
                frame_seq: 901,
                client_ts_us: 1,
                contacts: vec![crate::channels::TouchPenContact {
                    pointer_id: 0,
                    phase: 2,
                    tool_type: 1,
                    ..Default::default()
                }],
            })
        );
        let cancel = VibeCTouchContact {
            tool_type: 1,
            phase: 8,
            ..Default::default()
        };
        let touch = VibeCTouchFrameInfo {
            track_id: 2,
            frame_seq: 902,
            contact_count: 1,
            ..Default::default()
        };
        assert_eq!(
            unsafe { vibe_client_send_touch_frame(cli_h, &touch, &cancel, 1) },
            0
        );
        let status = crate::ffi_vsp_ext::vibe_client_send_key_all_up_sync(cli_h, 1, 56);
        let _ = done.send(status);
    });
    let ui_returned = result.recv_timeout(Duration::from_millis(200));
    drop(stalled_touch);
    drop(stalled);
    worker.join().unwrap();
    assert_eq!(
        ui_returned,
        Ok(0),
        "focus loss or touch waited for stalled QUIC streams"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let host = crate::get_server(srv_h).unwrap();
    let (mut up, mut cancel) = (false, false);
    while !(up && cancel) && std::time::Instant::now() < deadline {
        up |= host
            .pop_latest_key_sync()
            .is_some_and(|m| m.all_keys_up && m.sync_seq == 56);
        cancel |= host
            .pop_latest_touch_frame()
            .is_some_and(|f| f.frame_seq == 902 && f.contacts[0].phase == 8);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(up && cancel);

    // Live input-permission revocation must immediately block further snapshots and emit releases.
    unsafe {
        let cli_pk = crate::IDENTITIES.get(&cli_id_h).unwrap().ed25519_pubkey;
        let cli_hex = std::ffi::CString::new(crate::crypto_pair::hex_encode(&cli_pk)).unwrap();
        assert_eq!(
            vibe_server_authorize_ed25519(srv_h, cli_hex.as_ptr(), crate::protocol::PERM_LAUNCH),
            0
        );
    }
    assert!(host.pop_latest_key_sync().is_some_and(|m| m.all_keys_up));
    assert!(
        host.pop_latest_touch_frame()
            .is_some_and(|f| f.contacts[0].phase == 8)
    );

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id_h);
    vibe_identity_destroy(srv_id_h);
}
