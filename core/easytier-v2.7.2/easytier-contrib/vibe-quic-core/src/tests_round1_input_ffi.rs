//! Round 1 Modernization Unit & Integration Tests (Part 1):
//! Input `EXTENDEDKEY`, `pointer_mode_and_mods` (byte 47), `RollingKeyEdgeRing`,
//! per-`track_id` `TrackInputAccumulator` (including out-of-order `input_seq` key preservation),
//! `vsp.ime.v1` strict UTF-8 & 4096B codepoint chunking, `vsp.touch.v1` codec,
//! and exact C-ABI contract verification (`FFI-01/02/03`, Annex-B single-shard fix, path handover).

use std::ffi::{CStr, CString, c_char};
use std::time::{Duration, Instant};

use crate::channels::{
    CHANNEL_TOUCH, ImeTextMessage, MAX_IME_FRAME_UTF8_BYTES, TouchPenContact, TouchPenContactFrame,
    default_supported_channels, split_utf8_codepoint_chunks,
};
use crate::protocol::{
    InputEdgeEvent, InputSnapshotPacket, KEY_EDGE_EXTENDED_E0, KEY_EDGE_PAUSE_E1, KEY_EDGE_VK_MASK,
    PERM_ALL_DEFAULT, POINTER_HAS_WHEEL_RX_RY, POINTER_MODE_ABSOLUTE, RollingKeyEdgeRing,
    VIDEO_FLAG_END_OF_FRAME, VIDEO_FLAG_KEYFRAME,
};
use crate::server_input::{TrackInputAccumulator, VibeCServerInputEvent};
use crate::{
    CLIENTS, SERVERS, VIBE_ERR_ENOSPC, VibeCImeEvent, VibeCUplinkMicInfo, vibe_client_close,
    vibe_client_connect_and_launch_with_catalog, vibe_client_notify_path_handover,
    vibe_client_send_ime_commit, vibe_client_send_pointer_key_and_wheel,
    vibe_client_send_uplink_mic, vibe_free_string, vibe_identity_destroy, vibe_identity_generate,
    vibe_server_authorize_ed25519, vibe_server_latest_pointer_delta, vibe_server_pop_ime_event,
    vibe_server_pop_input_event, vibe_server_pop_uplink_mic,
    vibe_server_send_video_frame_packetized, vibe_server_send_video_shard,
    vibe_server_send_video_shard_timed, vibe_server_start, vibe_server_stop,
    vibe_server_take_pointer_delta_track,
};

#[test]
fn test_extended_key_constants_byte47_pointer_mode_wheel_and_3slot_rolling_ring() {
    let rctrl = InputEdgeEvent::with_extended(true, 5, 0xA3, true, false);
    assert_eq!(rctrl.vk_code, 0x00A3 | KEY_EDGE_EXTENDED_E0);
    assert_eq!(rctrl.base_vk(), 0xA3);
    assert!(rctrl.is_extended_e0() && !rctrl.is_pause_e1());
    assert_eq!(rctrl.vk_code & KEY_EDGE_VK_MASK, 0xA3);

    let pause = InputEdgeEvent::with_extended(true, 6, 0x13, false, true);
    assert_eq!(pause.vk_code, 0x0013 | KEY_EDGE_PAUSE_E1);
    assert!(pause.is_pause_e1() && !pause.is_extended_e0());

    let mode = InputSnapshotPacket::pack_pointer_mode_and_mods(true, true, 0b10_1101);
    assert_eq!(mode & POINTER_MODE_ABSOLUTE, POINTER_MODE_ABSOLUTE);
    assert_eq!(mode & POINTER_HAS_WHEEL_RX_RY, POINTER_HAS_WHEEL_RX_RY);
    let pkt = InputSnapshotPacket {
        track_id: 2,
        controller_id: 0,
        edge_count: 2,
        input_seq: 0x8000_0005,
        client_ts_us: 99_000,
        button_flags: 0x01,
        lt: 0,
        rt: 0,
        lx: 0,
        ly: 0,
        rx: -240,
        ry: 120,
        accum_mouse_x: 1920,
        accum_mouse_y: 1080,
        edges: [pause, rctrl, InputEdgeEvent::empty()],
        pointer_mode_and_mods: mode,
    };
    let wire = pkt.encode();
    assert_eq!(wire.len(), InputSnapshotPacket::WIRE_LEN);
    assert_eq!(wire[47], mode, "Byte 47 MUST carry pointer_mode_and_mods!");
    let dec = InputSnapshotPacket::decode(wire).expect("decode 48B snapshot");
    assert!(dec.is_absolute_pointer() && dec.has_wheel_rx_ry());
    assert_eq!(dec.modifiers_low6(), 0b10_1101);
    assert_eq!(dec.wheel_v_120(), -240);
    assert_eq!(dec.wheel_h_120(), 120);
    assert_eq!(dec.edges[0].vk_code, pause.vk_code);
    assert_eq!(dec.edges[1].vk_code, rctrl.vk_code);

    let mut ring = RollingKeyEdgeRing::new();
    let mut acc = TrackInputAccumulator::new();

    let mut p1 = InputSnapshotPacket {
        track_id: 1,
        controller_id: 0,
        edge_count: 1,
        input_seq: 10,
        client_ts_us: 1_000,
        button_flags: 0,
        lt: 0,
        rt: 0,
        lx: 0,
        ly: 0,
        rx: 0,
        ry: 0,
        accum_mouse_x: 10,
        accum_mouse_y: 20,
        edges: [
            InputEdgeEvent::new(true, 1, 0x41),
            InputEdgeEvent::empty(),
            InputEdgeEvent::empty(),
        ],
        pointer_mode_and_mods: 0,
    };
    ring.record_and_stamp(&mut p1);
    let (_, evs1) = acc.ingest_snapshot(&p1);
    assert_eq!(evs1.len(), 1);
    assert_eq!(evs1[0].edge_vk_code, 0x41);
    assert_eq!(acc.take_pointer_delta(), (0, 0));

    let mut p2_dropped = p1;
    p2_dropped.input_seq = 11;
    p2_dropped.accum_mouse_x = 25;
    p2_dropped.accum_mouse_y = 15;
    p2_dropped.edge_count = 1;
    p2_dropped.edges = [
        InputEdgeEvent::new(false, 2, 0x41),
        InputEdgeEvent::empty(),
        InputEdgeEvent::empty(),
    ];
    ring.record_and_stamp(&mut p2_dropped);

    let mut p3_dropped = p1;
    p3_dropped.input_seq = 12;
    p3_dropped.accum_mouse_x = 40;
    p3_dropped.accum_mouse_y = 10;
    p3_dropped.edge_count = 1;
    p3_dropped.edges = [
        InputEdgeEvent::new(true, 3, 0x27 | KEY_EDGE_EXTENDED_E0),
        InputEdgeEvent::empty(),
        InputEdgeEvent::empty(),
    ];
    ring.record_and_stamp(&mut p3_dropped);

    let mut p4 = p1;
    p4.input_seq = 13;
    p4.accum_mouse_x = 55;
    p4.accum_mouse_y = 0;
    p4.edge_count = 1;
    p4.edges = [
        InputEdgeEvent::new(false, 4, 0x27 | KEY_EDGE_EXTENDED_E0),
        InputEdgeEvent::empty(),
        InputEdgeEvent::empty(),
    ];
    ring.record_and_stamp(&mut p4);
    assert_eq!(
        p4.edge_count, 3,
        "RollingKeyEdgeRing MUST carry 3 most recent edges!"
    );

    let (_, evs4) = acc.ingest_snapshot(&p4);
    assert_eq!(evs4.len(), 3);
    assert_eq!((evs4[0].edge_vk_code, evs4[0].edge_is_down), (0x41, 0));
    assert_eq!(
        (evs4[1].edge_vk_code, evs4[1].edge_is_down),
        (0x27 | KEY_EDGE_EXTENDED_E0, 1)
    );
    assert_eq!(
        (evs4[2].edge_vk_code, evs4[2].edge_is_down),
        (0x27 | KEY_EDGE_EXTENDED_E0, 0)
    );
    assert_eq!(
        (
            evs4[0].dx_or_abs_x,
            evs4[1].dx_or_abs_x,
            evs4[2].dx_or_abs_x
        ),
        (45, 0, 0)
    );

    let mut p5 = p4;
    p5.input_seq = 15;
    p5.accum_mouse_x = 75;
    p5.accum_mouse_y = -10;
    p5.edge_count = 0;
    ring.record_and_stamp(&mut p5);
    let _ = acc.ingest_snapshot(&p5);
    assert_eq!(acc.take_pointer_delta(), (65, -30));
    assert_eq!(acc.take_pointer_delta(), (0, 0));
    let mut moving = TrackInputAccumulator::new();
    for n in 0..10_000 {
        let mut snapshot = p5;
        snapshot.input_seq = 15 + n;
        let (_, events) = moving.ingest_snapshot(&snapshot);
        if n > 0 {
            assert!(
                events.iter().all(|e| e.has_key_edge == 0),
                "key replay at sample {n}"
            );
        }
    }

    let p_ooo = InputSnapshotPacket {
        track_id: 1,
        controller_id: 0,
        edge_count: 1,
        input_seq: 14,
        client_ts_us: 20_000,
        button_flags: 0,
        lt: 0,
        rt: 0,
        lx: 0,
        ly: 0,
        rx: 0,
        ry: 0,
        accum_mouse_x: 999,
        accum_mouse_y: 999,
        edges: [
            InputEdgeEvent::new(true, 5, 0x1B),
            InputEdgeEvent::empty(),
            InputEdgeEvent::empty(),
        ],
        pointer_mode_and_mods: 0,
    };
    let (seq_accepted, ooo_evs) = acc.ingest_snapshot(&p_ooo);
    assert!(!seq_accepted);
    assert_eq!(acc.take_pointer_delta(), (0, 0));
    assert_eq!(
        ooo_evs.len(),
        1,
        "Unseen edge_gen=5 on out-of-order packet MUST NOT be dropped!"
    );
    assert_eq!(
        (ooo_evs[0].edge_vk_code, ooo_evs[0].edge_is_down),
        (0x1B, 1)
    );

    for g in 6..=70u8 {
        let p_wrap = InputSnapshotPacket {
            track_id: 1,
            controller_id: 0,
            edge_count: 1,
            input_seq: 100 + u32::from(g),
            client_ts_us: 30_000,
            button_flags: 0,
            lt: 0,
            rt: 0,
            lx: 0,
            ly: 0,
            rx: 0,
            ry: 0,
            accum_mouse_x: 75,
            accum_mouse_y: -10,
            edges: [
                InputEdgeEvent::new(g % 2 == 0, g & 0x3F, 0x20),
                InputEdgeEvent::empty(),
                InputEdgeEvent::empty(),
            ],
            pointer_mode_and_mods: 0,
        };
        let (_, w_evs) = acc.ingest_snapshot(&p_wrap);
        assert_eq!(w_evs.len(), 1);
        assert_eq!(w_evs[0].has_key_edge, 1);
    }
}

#[test]
fn test_ime_codepoint_chunking_and_supported_channels_no_fake_sensor() {
    let chans = default_supported_channels();
    assert!(!chans.iter().any(|c| c == "vsp.sensor.v1"));
    assert!(chans.iter().any(|c| c == CHANNEL_TOUCH));

    let big_ime = "🚀你好世界🎯".repeat(400);
    assert!(big_ime.len() > MAX_IME_FRAME_UTF8_BYTES);
    let chunks = split_utf8_codepoint_chunks(&big_ime, MAX_IME_FRAME_UTF8_BYTES);
    assert_eq!(chunks.len(), 2);
    for ch in &chunks {
        assert!(ch.len() <= MAX_IME_FRAME_UTF8_BYTES);
        assert!(std::str::from_utf8(ch.as_bytes()).is_ok());
    }
    assert_eq!(chunks.concat(), big_ime);
}

#[test]
fn test_c_abi_round1_contracts_annexb_shard_ime_strict_utf8_handover_touch_and_enospc() {
    let srv_cn = CString::new("ffi-host").unwrap();
    let cli_cn = CString::new("ffi-client").unwrap();
    let (mut srv_pub_ptr, mut cli_pub_ptr) = (std::ptr::null_mut(), std::ptr::null_mut());
    let srv_id_h = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub_ptr) };
    let cli_id_h = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub_ptr) };
    assert!(srv_id_h > 0 && cli_id_h > 0);
    let srv_pub_hex = unsafe { CStr::from_ptr(srv_pub_ptr).to_str().unwrap().to_owned() };
    let cli_pub_hex = unsafe { CStr::from_ptr(cli_pub_ptr).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub_ptr);
    vibe_free_string(cli_pub_ptr);

    let bind_str = CString::new("127.0.0.1:0").unwrap();
    let host_str = CString::new("Vibepollo-FFI").unwrap();
    let mut port: u16 = 0;
    let srv_h =
        unsafe { vibe_server_start(bind_str.as_ptr(), srv_id_h, host_str.as_ptr(), &mut port) };
    assert!(srv_h > 0 && port > 0);

    let cli_pub_c = CString::new(cli_pub_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_pub_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );

    let srv_addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_pub_c = CString::new(srv_pub_hex).unwrap();
    let mut init_kbps: u32 = 0;
    let cli_h = unsafe {
        vibe_client_connect_and_launch_with_catalog(
            srv_addr_c.as_ptr(),
            cli_id_h,
            srv_pub_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            30_000,
            cr#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#.as_ptr(),
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0 && init_kbps > 0);

    // VVF1 carries the two independent anchors. A newer anchor may overtake
    // and supersede a delta sent as a datagram. Check each C-ABI payload as
    // a real consumer before permitting the next anchor to replace it.
    let client = CLIENTS.get(&cli_h).map(|r| r.value().clone()).unwrap();
    let receive = |id: u32, expected: &[u8]| {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(frame) = client.next_video(usize::MAX).unwrap() {
                assert_eq!((frame.track_id, frame.frame_id), (0, id));
                assert_eq!(frame.payload.as_ref(), expected, "Annex-B frame {id}");
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "No Annex-B frame {id} before the test deadline"
            );
            client.video_ready.wait(remaining);
        }
    };
    let annex_b_idr = [0x00u8, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x33, 0xAC, 0xD9];
    assert!(
        unsafe {
            vibe_server_send_video_shard(
                srv_h,
                1,
                0,
                1,
                VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
                1,
                annex_b_idr.as_ptr(),
                annex_b_idr.len(),
            )
        } >= 0
    );
    receive(1, &annex_b_idr);
    let annex_b_p = [0x00u8, 0x00, 0x00, 0x01, 0x41, 0x9A, 0x22, 0x33];
    assert!(
        unsafe {
            vibe_server_send_video_shard_timed(
                srv_h,
                2,
                0,
                1,
                VIDEO_FLAG_END_OF_FRAME,
                0,
                800,
                100,
                1500,
                50,
                annex_b_p.as_ptr(),
                annex_b_p.len(),
            )
        } >= 0
    );
    receive(2, &annex_b_p);
    let big_packetized: Vec<u8> = (0..6_000usize)
        .map(|i| {
            if i < 4 {
                [0, 0, 0, 1][i]
            } else {
                (i & 0xFF) as u8
            }
        })
        .collect();
    let total_shards = unsafe {
        vibe_server_send_video_frame_packetized(
            srv_h,
            0,
            3,
            VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_END_OF_FRAME,
            20,
            big_packetized.as_ptr(),
            big_packetized.len(),
        )
    };
    assert!(total_shards >= 6);
    receive(3, &big_packetized);

    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            1,
            120,
            -80,
            POINTER_HAS_WHEEL_RX_RY,
            240,
            -120,
            0x02,
            1,
            1,
            1,
            0x26 | KEY_EDGE_EXTENDED_E0,
        ),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(cli_h, 0, 2, 155, -50, 0, 0, 0, 0x02, 0, 0, 0, 0),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(cli_h, 3, 1, 10, 10, 0, 0, 0, 0, 0, 0, 0, 0),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(cli_h, 3, 2, 30, -15, 0, 0, 0, 0, 0, 0, 0, 0),
        0
    );

    let invalid_utf8: [c_char; 4] = [0xE4u8 as c_char, 0xB8u8 as c_char, 0xFFu8 as c_char, 0];
    assert_eq!(
        unsafe { vibe_client_send_ime_commit(cli_h, invalid_utf8.as_ptr()) },
        -1
    );
    let over_4k_text = "测试IME超长分段🌟".repeat(260);
    let over_4k_c = CString::new(over_4k_text.clone()).unwrap();
    assert_eq!(
        unsafe { vibe_client_send_ime_commit(cli_h, over_4k_c.as_ptr()) },
        0
    );

    {
        let cli_arc = CLIENTS.get(&cli_h).map(|r| r.value().clone()).unwrap();
        crate::vibe_runtime()
            .block_on(cli_arc.send_touch_pen_frame(&TouchPenContactFrame {
                track_id: 0,
                frame_seq: 77,
                client_ts_us: 12_345,
                contacts: vec![TouchPenContact {
                    pointer_id: 1,
                    tool_type: 2,
                    phase: 1,
                    norm_x: 0.5,
                    norm_y: 0.25,
                    pressure: 0.85,
                    tilt_x_deg: 12,
                    tilt_y_deg: -5,
                    twist_deg: 45,
                    barrel_buttons: 1,
                    ..Default::default()
                }],
            }))
            .expect("send vsp.touch.v1 frame");
        crate::vibe_runtime()
            .block_on(cli_arc.send_ime_utf8(&ImeTextMessage {
                action: 3,
                text_utf8: "光标偏移".to_string(),
                cursor_char_offset: -2,
                delete_before_chars: 1,
                track_id: 2,
            }))
            .unwrap();
    }

    let opus_sample = [0xAAu8; 40];
    assert_eq!(
        unsafe {
            vibe_client_send_uplink_mic(
                cli_h,
                65_535,
                1,
                0,
                0,
                opus_sample.as_ptr(),
                opus_sample.len(),
            )
        },
        0
    );
    assert_eq!(
        unsafe {
            vibe_client_send_uplink_mic(cli_h, 0, 1, 0, 0, opus_sample.as_ptr(), opus_sample.len())
        },
        0
    );
    assert_eq!(vibe_client_notify_path_handover(cli_h, 1001), 0);
    assert_eq!(vibe_client_notify_path_handover(cli_h, 1002), 0);

    // The input paths have independent receive tasks. Wait for the actual
    // evidence of arrival instead of assuming a particular CI scheduler speed.
    let srv = SERVERS.get(&srv_h).map(|r| r.value().clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let state = &srv.state;
        let inputs = state.recent_inputs.lock().unwrap().len();
        let touch = state.recent_touch.lock().unwrap().len();
        let ime = state.recent_ime.lock().unwrap().len();
        let mic = state.recent_uplink_mic.lock().unwrap().len();
        if inputs >= 4 && touch >= 1 && ime >= 3 && mic >= 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Missing input after handover: inputs={inputs} touch={touch} ime={ime} mic={mic}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(srv);
    assert!(!client.is_raw_shard_tap_enabled());
    assert!(client.received_video_shards.lock().unwrap().is_empty());
    assert!(
        client
            .received_reassembled_frames
            .lock()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        client
            .video_limits
            .received
            .load(std::sync::atomic::Ordering::Acquire),
        3
    );
    assert_eq!(
        client
            .video_limits
            .skipped
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
    drop(client);

    let (mut dx0, mut dy0) = (-1, -1);
    assert_eq!(
        unsafe { vibe_server_latest_pointer_delta(srv_h, &mut dx0, &mut dy0) },
        0
    );
    assert_eq!((dx0, dy0), (35, 30));
    assert_eq!(
        unsafe { vibe_server_latest_pointer_delta(srv_h, &mut dx0, &mut dy0) },
        0
    );
    assert_eq!((dx0, dy0), (0, 0));

    let (mut dx3, mut dy3) = (-1, -1);
    assert_eq!(
        unsafe { vibe_server_take_pointer_delta_track(srv_h, 3, &mut dx3, &mut dy3) },
        0
    );
    assert_eq!((dx3, dy3), (20, -25));
    assert_eq!(
        unsafe { vibe_server_take_pointer_delta_track(srv_h, 3, &mut dx3, &mut dy3) },
        0
    );
    assert_eq!((dx3, dy3), (0, 0));

    // Reading the event queue switches off legacy pointer accumulation.
    // Drain it only after checking both per-track pointer totals.
    let mut ev = VibeCServerInputEvent::default();
    // Keyboard transitions and cumulative wheel motion travel independently.
    // The second cumulative wheel sample returns to zero. Both wheel
    // transitions must be preserved and the keyboard edge must appear once.
    let mut wheels = vec![];
    let mut keys = vec![];
    loop {
        while unsafe { vibe_server_pop_input_event(srv_h, &mut ev) } == 1 {
            if ev.wheel_v_120 != 0 || ev.wheel_h_120 != 0 {
                wheels.push((ev.wheel_v_120, ev.wheel_h_120));
            }
            if ev.has_key_edge != 0 {
                keys.push((ev.edge_vk_code, ev.edge_is_down));
            }
        }
        if wheels.len() >= 2 && !keys.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Missing input edges: keys={keys:?} wheels={wheels:?}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(wheels, vec![(240, -120), (-240, 120)]);
    assert_eq!(keys, vec![(0x26 | KEY_EDGE_EXTENDED_E0, 1)]);
    assert_eq!(unsafe { vibe_server_pop_input_event(srv_h, &mut ev) }, 0);

    let mut collected_ime = String::new();
    let mut last_meta = VibeCImeEvent::default();
    loop {
        let mut meta = VibeCImeEvent::default();
        let mut s_ptr: *mut c_char = std::ptr::null_mut();
        let rc = unsafe { vibe_server_pop_ime_event(srv_h, &mut meta, &mut s_ptr) };
        if rc == 0 {
            break;
        }
        assert_eq!(rc, 1);
        let chunk = unsafe { CStr::from_ptr(s_ptr).to_str().unwrap().to_owned() };
        vibe_free_string(s_ptr);
        if meta.track_id == 0 {
            collected_ime.push_str(&chunk);
        } else {
            last_meta = meta;
        }
    }
    assert_eq!(collected_ime, over_4k_text);
    assert_eq!(
        last_meta,
        VibeCImeEvent {
            action: 3,
            track_id: 2,
            cursor_char_offset: -2,
            delete_before_chars: 1,
        }
    );

    {
        let srv_arc = SERVERS.get(&srv_h).map(|r| r.value().clone()).unwrap();
        let tf = srv_arc.pop_latest_touch_frame().expect("touch pen frame");
        assert_eq!(tf.frame_seq, 77);
        assert_eq!(tf.contacts.len(), 1);
        assert_eq!(tf.contacts[0].tool_type, 2);
    }

    let mut mic_info = VibeCUplinkMicInfo {
        opus_len: 0xDEAD,
        ..Default::default()
    };
    let mut tiny_buf = [0u8; 16];
    assert_eq!(
        unsafe {
            vibe_server_pop_uplink_mic(srv_h, &mut mic_info, tiny_buf.as_mut_ptr(), tiny_buf.len())
        },
        VIBE_ERR_ENOSPC
    );
    assert_eq!(mic_info.opus_len, 0xDEAD);

    let mut full_buf = [0u8; 64];
    assert_eq!(
        unsafe {
            vibe_server_pop_uplink_mic(srv_h, &mut mic_info, full_buf.as_mut_ptr(), full_buf.len())
        },
        1
    );
    assert_eq!((mic_info.mic_seq, mic_info.opus_len), (65_535, 40));
    assert_eq!(&full_buf[..40], &opus_sample);
    assert_eq!(
        unsafe {
            vibe_server_pop_uplink_mic(srv_h, &mut mic_info, full_buf.as_mut_ptr(), full_buf.len())
        },
        1
    );
    assert_eq!(mic_info.mic_seq, 0);

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id_h);
    vibe_identity_destroy(srv_id_h);
}
