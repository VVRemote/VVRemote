//! Round 3 Audit Unit & Integration Tests (Part A — SSOT `#[repr(C)]` Byte Layouts,
//! `INP-R3-01` Causal Barrier Queue, `INP-R3-02` 273+ Notch Wheel Wrap / `+120 -> 0` Return /
//! `> 480` Reconnect Anchor, `INP-R3-03` Single-Consumer Guard, and 14-Arg Timed Video Probe, `< 330` lines).

use std::ffi::{CStr, CString};
use std::mem::{align_of, offset_of, size_of};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::time::Duration;

use crate::protocol::{
    CONTROLLER_ID_KEYBOARD_MOUSE, InputEdgeEvent, InputSnapshotPacket, PERM_ALL_DEFAULT,
    POINTER_HAS_WHEEL_RX_RY, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK,
};
use crate::server_input::{ServerInputEventQueue, TrackInputAccumulator, VibeCServerInputEvent};
use crate::{
    CachePadded, VibeCAbrDecision, VibeCE2eDiagnostic, VibeCImeEvent, VibeCKeyStateSync,
    VibeCTouchContact, VibeCTouchFrameInfo, VibeCUplinkMicInfo, vibe_client_close,
    vibe_client_connect_and_launch, vibe_client_analyze_e2e_frame,
    vibe_client_send_pointer_and_key, vibe_client_send_pointer_key_and_wheel,
    vibe_client_set_observability, vibe_free_string, vibe_identity_destroy, vibe_identity_generate,
    vibe_server_authorize_ed25519, vibe_server_latest_pointer_delta, vibe_server_pop_input_event,
    vibe_server_send_video_frame_packetized_ex, vibe_server_start, vibe_server_stop,
    vibe_server_take_pointer_delta_track,
};

#[test]
fn test_round3_ssot_c_abi_layouts_and_cache_padded_alignment() {
    assert_eq!(align_of::<CachePadded<AtomicU32>>(), 64);
    assert_eq!(size_of::<CachePadded<AtomicBool>>(), 64);

    assert_eq!(size_of::<VibeCAbrDecision>(), 44);
    assert_eq!(size_of::<VibeCE2eDiagnostic>(), 48);
    assert_eq!(offset_of!(VibeCE2eDiagnostic, bottleneck_origin), 44);
    assert_eq!(offset_of!(VibeCE2eDiagnostic, reserved_pad), 45);

    assert_eq!(size_of::<VibeCUplinkMicInfo>(), 20);
    assert_eq!(size_of::<VibeCImeEvent>(), 16);
    assert_eq!(size_of::<VibeCServerInputEvent>(), 24);

    assert_eq!(size_of::<VibeCKeyStateSync>(), 20);
    assert_eq!(offset_of!(VibeCKeyStateSync, track_id), 0);
    assert_eq!(offset_of!(VibeCKeyStateSync, sync_seq), 4);
    assert_eq!(offset_of!(VibeCKeyStateSync, all_keys_up), 8);
    assert_eq!(offset_of!(VibeCKeyStateSync, modifiers_mask), 12);
    assert_eq!(offset_of!(VibeCKeyStateSync, pressed_vk_count), 16);

    assert_eq!(size_of::<VibeCTouchContact>(), 40);
    assert_eq!(offset_of!(VibeCTouchContact, norm_x), 12);
    assert_eq!(offset_of!(VibeCTouchContact, tilt_x_deg), 24);
    assert_eq!(offset_of!(VibeCTouchContact, barrel_buttons), 36);

    assert_eq!(size_of::<VibeCTouchFrameInfo>(), 24);
    assert_eq!(offset_of!(VibeCTouchFrameInfo, client_ts_us), 8);
    assert_eq!(offset_of!(VibeCTouchFrameInfo, contact_count), 16);
}

#[test]
fn test_inp_r3_01_02_causal_barrier_ordering_273_notch_wrap_and_reconnect_anchor() {
    let mut q = ServerInputEventQueue::with_capacity(512);
    let mk_ev = |dx: i32, dy: i32, btn: u32, wv: i16, key_vk: u16, down: u8| VibeCServerInputEvent {
        track_id: 0,
        dx_or_abs_x: dx,
        dy_or_abs_y: dy,
        button_flags: btn,
        wheel_v_120: wv,
        edge_vk_code: key_vk,
        has_key_edge: u8::from(key_vk != 0),
        edge_is_down: down,
        ..Default::default()
    };
    q.push(mk_ev(10, 0, 0, 0, 0, 0));
    q.push(mk_ev(0, 0, 1, 0, 0, 0)); // ClickDown barrier
    q.push(mk_ev(5, -2, 1, 0, 0, 0));
    q.push(mk_ev(7, -3, 1, 0, 0, 0)); // Coalesces with Drag1 -> (+12, -5)
    q.push(mk_ev(0, 0, 0, 0, 0, 0)); // ClickUp barrier
    q.push(mk_ev(20, 4, 0, 0, 0, 0));
    q.push(mk_ev(30, 6, 0, 0, 0, 0)); // Coalesces with Move2 -> (+50, +10)
    q.push(mk_ev(0, 0, 0, 120, 0, 0)); // Wheel barrier
    q.push(mk_ev(9, 1, 0, 0, 0, 0)); // Must NOT merge backward across Wheel barrier!

    assert_eq!(q.len(), 7);
    let e0 = q.pop_front().unwrap();
    assert_eq!((e0.dx_or_abs_x, e0.button_flags), (10, 0));
    let e1 = q.pop_front().unwrap();
    assert_eq!((e1.dx_or_abs_x, e1.button_flags), (0, 1));
    let e2 = q.pop_front().unwrap();
    assert_eq!(
        (e2.dx_or_abs_x, e2.dy_or_abs_y, e2.button_flags),
        (12, -5, 1)
    );
    let e3 = q.pop_front().unwrap();
    assert_eq!((e3.dx_or_abs_x, e3.button_flags), (0, 0));
    let e4 = q.pop_front().unwrap();
    assert_eq!(
        (e4.dx_or_abs_x, e4.dy_or_abs_y, e4.button_flags),
        (50, 10, 0)
    );
    let e5 = q.pop_front().unwrap();
    assert_eq!(e5.wheel_v_120, 120);
    let e6 = q.pop_front().unwrap();
    assert_eq!((e6.dx_or_abs_x, e6.dy_or_abs_y), (9, 1));
    assert!(q.pop_front().is_none());

    let mut acc_reconn = TrackInputAccumulator::new();
    let mk_snap = |seq: u32, cum_wv: i16| InputSnapshotPacket {
        track_id: 0,
        controller_id: CONTROLLER_ID_KEYBOARD_MOUSE,
        edge_count: 0,
        input_seq: seq,
        client_ts_us: 1_000,
        button_flags: 0,
        lt: 0,
        rt: 0,
        lx: 0,
        ly: 0,
        rx: cum_wv,
        ry: 0,
        accum_mouse_x: 0,
        accum_mouse_y: 0,
        edges: [InputEdgeEvent::empty(); 3],
        pointer_mode_and_mods: POINTER_HAS_WHEEL_RX_RY,
    };
    let (_, r1) = acc_reconn.ingest_snapshot(&mk_snap(1, 14_400));
    assert_eq!(
        r1[0].wheel_v_120, 0,
        "reconnect >480 offset must anchor without scroll burst"
    );
    let (_, r2) = acc_reconn.ingest_snapshot(&mk_snap(2, 14_520));
    assert_eq!(r2[0].wheel_v_120, 120);

    let mut acc_wrap = TrackInputAccumulator::new();
    let mut cum_i32: i32 = 0;
    for step in 1..=320u32 {
        cum_i32 += 120;
        let (_, evs) = acc_wrap.ingest_snapshot(&mk_snap(step, cum_i32 as i16));
        assert_eq!(
            evs[0].wheel_v_120, 120,
            "notch {} across 273-notch boundary",
            step
        );
    }
}

#[test]
fn test_inp_r3_02_zero_wheel_return_inp_r3_03_single_consumer_and_14arg_e2e_probe_ffi() {
    let srv_cn = CString::new("r3-srv").unwrap();
    let cli_cn = CString::new("r3-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (std::ptr::null_mut(), std::ptr::null_mut());
    let srv_id_h = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id_h = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("R3-Host").unwrap();
    let mut port: u16 = 0;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id_h, host_c.as_ptr(), &mut port) };
    let cli_pub_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_pub_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );

    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_pub_c = CString::new(srv_hex).unwrap();
    let mut init_kbps = 0u32;
    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli_id_h,
            srv_pub_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            25_000,
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0);
    assert_eq!(vibe_client_set_observability(cli_h, 1, 1), 0);

    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(cli_h, 0, 1, 15, 5, 0, 120, 0, 0, 0, 0, 0, 0),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(cli_h, 0, 2, 30, 10, 0, 0, 0, 0, 0, 0, 0, 0),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_and_key(cli_h, 0, 3, 40, 10, 0, 0, 0, 0),
        0
    );

    let idr = vec![0x55u8; 900];
    assert!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                srv_h,
                0,
                4,
                VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
                0,
                0,
                15,
                2,
                1_100,
                350,
                2_400,
                180,
                idr.as_ptr(),
                idr.len(),
            )
        } >= 3
    );

    std::thread::sleep(Duration::from_millis(60));

    let mut ev1 = VibeCServerInputEvent::default();
    let mut ev2 = VibeCServerInputEvent::default();
    assert_eq!(unsafe { vibe_server_pop_input_event(srv_h, &mut ev1) }, 1);
    assert_eq!(unsafe { vibe_server_pop_input_event(srv_h, &mut ev2) }, 1);
    assert_eq!(ev1.wheel_v_120, 120);
    assert_eq!(
        ev2.wheel_v_120, -120,
        "cumulative +120 -> 0 return notch must NOT be swallowed"
    );

    let (mut dx, mut dy) = (99, 99);
    assert_eq!(
        unsafe { vibe_server_latest_pointer_delta(srv_h, &mut dx, &mut dy) },
        0
    );
    assert_eq!((dx, dy), (0, 0));
    assert_eq!(
        unsafe { vibe_server_take_pointer_delta_track(srv_h, 0, &mut dx, &mut dy) },
        0
    );
    assert_eq!((dx, dy), (0, 0));

    let mut diag = VibeCE2eDiagnostic::default();
    assert_eq!(
        unsafe { vibe_client_analyze_e2e_frame(cli_h, 0, 4, 300, 1_200, 16_666, &mut diag) },
        1
    );
    assert_eq!(
        (
            diag.frame_id,
            diag.host_capture_dur_us,
            diag.host_encode_queue_us,
            diag.host_encode_dur_us,
            diag.host_pacer_hold_us,
            diag.reserved_pad
        ),
        (4, 1_100, 350, 2_400, 180, [0, 0, 0])
    );

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id_h);
    vibe_identity_destroy(srv_id_h);
}
