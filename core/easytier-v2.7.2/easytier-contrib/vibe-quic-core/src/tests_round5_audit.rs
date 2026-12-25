//! Round 5 (5/5) Final Deep Audit Unit Tests (Part A — `TOUCH-R5-01` & `LTR-R5-01`, `< 340` lines).

use std::ffi::{CStr, CString};
use std::ptr;
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::packetizer::ReassembledVideoFrame;
use crate::protocol::{PERM_ALL_DEFAULT, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK};
use crate::{
    VIBE_ERR_EINVAL, VSP_TOUCH_PHASE_BUTTON_ONLY, VSP_TOUCH_PHASE_CANCEL,
    VSP_TOUCH_PHASE_CANCEL_ALL, VSP_TOUCH_PHASE_DOWN, VSP_TOUCH_PHASE_HOVER,
    VSP_TOUCH_PHASE_HOVER_LEAVE, VSP_TOUCH_PHASE_MOVE, VSP_TOUCH_PHASE_UP, VSP_TOUCH_TOOL_FINGER,
    VSP_TOUCH_TOOL_PEN_ERASER, VSP_TOUCH_TOOL_PEN_STYLUS, VibeCTouchContact, VibeCTouchFrameInfo,
    get_client, get_server, vibe_client_close, vibe_client_confirm_ltr_decoded,
    vibe_client_connect_and_launch, vibe_client_pop_video_frame, vibe_client_send_touch_frame,
    vibe_free_string, vibe_identity_destroy, vibe_identity_generate, vibe_server_authorize_ed25519,
    vibe_server_clear_authorized_ed25519, vibe_server_pop_touch_frame,
    vibe_server_send_video_frame_packetized_ex, vibe_server_start, vibe_server_stop,
};

#[test]
fn test_touch_r5_01_ssot_enums_empty_video_filter_clear_ed25519_and_ltr_r5_01_causal_seq() {
    assert_eq!(
        (
            VSP_TOUCH_TOOL_FINGER,
            VSP_TOUCH_TOOL_PEN_STYLUS,
            VSP_TOUCH_TOOL_PEN_ERASER
        ),
        (1, 2, 3)
    );
    assert_eq!(
        [
            VSP_TOUCH_PHASE_DOWN,
            VSP_TOUCH_PHASE_MOVE,
            VSP_TOUCH_PHASE_UP,
            VSP_TOUCH_PHASE_HOVER,
            VSP_TOUCH_PHASE_CANCEL,
            VSP_TOUCH_PHASE_BUTTON_ONLY,
            VSP_TOUCH_PHASE_HOVER_LEAVE,
            VSP_TOUCH_PHASE_CANCEL_ALL,
        ],
        [1, 2, 3, 4, 5, 6, 7, 8]
    );
    assert_eq!(vibe_server_clear_authorized_ed25519(999_999), -1);

    let srv_cn = CString::new("r5-srv").unwrap();
    let cli_cn = CString::new("r5-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (ptr::null_mut(), ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("R5-Host").unwrap();
    let mut port: u16 = 0;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, host_c.as_ptr(), &mut port) };
    let cli_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );
    assert_eq!(get_server(srv_h).unwrap().authorized_ed25519_count(), 1);
    assert_eq!(vibe_server_clear_authorized_ed25519(srv_h), 0);
    assert_eq!(get_server(srv_h).unwrap().authorized_ed25519_count(), 0);

    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_c = CString::new(srv_hex).unwrap();
    let mut init_kbps: u32 = 0;
    assert_eq!(
        unsafe {
            vibe_client_connect_and_launch(
                addr_c.as_ptr(),
                cli_id,
                srv_c.as_ptr(),
                1,
                1280,
                720,
                6_000,
                20_000,
                &mut init_kbps,
            )
        },
        0
    );
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );
    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli_id,
            srv_c.as_ptr(),
            1,
            1280,
            720,
            6_000,
            20_000,
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0);

    let tf_info = VibeCTouchFrameInfo {
        track_id: 0,
        frame_seq: 1,
        client_ts_us: 1_000,
        contact_count: 1,
        reserved_pad: 0,
    };
    for (bad_tool, bad_phase) in [(0u32, 1u32), (4, 1), (1, 0), (1, 9)] {
        let bad = VibeCTouchContact {
            pointer_id: 1,
            tool_type: bad_tool,
            phase: bad_phase,
            norm_x: 0.5,
            norm_y: 0.5,
            pressure: 0.5,
            ..Default::default()
        };
        assert_eq!(
            unsafe { vibe_client_send_touch_frame(cli_h, &tf_info, &bad, 1) },
            VIBE_ERR_EINVAL
        );
    }
    let valid_eraser_cancel = VibeCTouchContact {
        pointer_id: 9,
        tool_type: VSP_TOUCH_TOOL_PEN_ERASER,
        phase: VSP_TOUCH_PHASE_CANCEL_ALL,
        norm_x: 0.25,
        norm_y: 0.75,
        pressure: 0.0,
        ..Default::default()
    };
    assert_eq!(
        unsafe { vibe_client_send_touch_frame(cli_h, &tf_info, &valid_eraser_cancel, 1) },
        0
    );
    let mut out_tf = VibeCTouchFrameInfo::default();
    let mut out_c = VibeCTouchContact::default();
    let deadline = Instant::now() + Duration::from_millis(400);
    let mut got_touch = false;
    while Instant::now() < deadline {
        if unsafe { vibe_server_pop_touch_frame(srv_h, &mut out_tf, &mut out_c, 1) } == 1 {
            got_touch = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(got_touch);
    assert_eq!(out_c, valid_eraser_cancel);

    let cli_arc = get_client(cli_h).unwrap();
    {
        let mut q = cli_arc.received_reassembled_frames.lock().unwrap();
        q.push_back(ReassembledVideoFrame {
            queued_at: None,
            track_id: 0,
            frame_id: 1,
            media_epoch_low4: 1,
            flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            slice_count: 1,
            sideband_tlvs: Vec::new(),
            payload: Bytes::new(),
        });
        q.push_back(ReassembledVideoFrame {
            queued_at: None,
            track_id: 1,
            frame_id: 77,
            media_epoch_low4: 1,
            flags: VIDEO_FLAG_KEYFRAME,
            mark_slot: 0,
            ref_slot: 0,
            slice_count: 1,
            sideband_tlvs: Vec::new(),
            payload: Bytes::from_static(&[0xAB; 32]),
        });
        q.push_back(ReassembledVideoFrame {
            queued_at: None,
            track_id: 0,
            frame_id: 78,
            media_epoch_low4: 1,
            flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            slice_count: 1,
            sideband_tlvs: Vec::new(),
            payload: Bytes::new(),
        });
    }
    let mut buf = [0u8; 64];
    let mut out_fid = 0u32;
    assert_eq!(
        unsafe {
            vibe_client_pop_video_frame(
                cli_h,
                ptr::null_mut(),
                &mut out_fid,
                ptr::null_mut(),
                ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len(),
            )
        },
        32
    );
    assert_eq!(out_fid, 77);
    assert_eq!(
        unsafe {
            vibe_client_pop_video_frame(
                cli_h,
                ptr::null_mut(),
                &mut out_fid,
                ptr::null_mut(),
                ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len(),
            )
        },
        0
    );

    // LTR-R5-01: Causal confirm vs queue-overflow revocation ordering:
    cli_arc.set_auto_confirm_ltr(false);
    cli_arc.set_max_reassembled_queue_len(1);
    let srv_arc = get_server(srv_h).unwrap();
    let frame_bytes = [0x5Cu8; 128];
    assert!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                srv_h,
                0,
                10,
                VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                frame_bytes.as_ptr(),
                frame_bytes.len(),
            )
        } >= 1
    );
    let wait_dl = Instant::now() + Duration::from_millis(400);
    while Instant::now() < wait_dl && cli_arc.received_reassembled_frames.lock().unwrap().is_empty()
    {
        std::thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(vibe_client_confirm_ltr_decoded(cli_h, 0, 0, 10), 0);
    let wait_ack = Instant::now() + Duration::from_millis(400);
    while Instant::now() < wait_ack && srv_arc.acked_ltr_slot_for_track(0) != Some((0, 10)) {
        std::thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(srv_arc.acked_ltr_slot_for_track(0), Some((0, 10)));
    assert!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                srv_h,
                0,
                11,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                frame_bytes.as_ptr(),
                frame_bytes.len(),
            )
        } >= 1
    );
    let wait_rev = Instant::now() + Duration::from_millis(400);
    while Instant::now() < wait_rev && srv_arc.acked_ltr_slot_for_track(0).is_some() {
        std::thread::sleep(Duration::from_millis(4));
    }
    assert_eq!(srv_arc.acked_ltr_slot_for_track(0), None);

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}
