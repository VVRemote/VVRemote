//! Round 4 Audit Specialized Unit Tests (Part B — `FEC-R4-01`, `INP-R4-01`, and FFI `isize::MAX`
//! / non-null raw-slice guards, `< 260` lines).

use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use bytes::Bytes;

use crate::packetizer::{PacketizeFrameInput, VideoFrameReassembler, VideoPacketizer};
use crate::protocol::{
    CONTROLLER_ID_KEYBOARD_MOUSE, InputEdgeEvent, InputSnapshotPacket, POINTER_HAS_WHEEL_RX_RY,
    VIDEO_FLAG_KEYFRAME, VSP_UNI_VIDEO_MAGIC,
};
use crate::server_input::TrackInputAccumulator;
use crate::tests_round4_audit::CollapsingMtuChannel;
use crate::{
    VIBE_ERR_EINVAL, VibeCKeyStateSync, VibeCTouchContact, VibeCTouchFrameInfo, VibeCUplinkMicInfo,
    vibe_client_pop_video_frame, vibe_client_send_touch_frame, vibe_server_pop_key_sync,
    vibe_server_pop_touch_frame, vibe_server_pop_uplink_mic,
    vibe_server_send_video_frame_packetized_ex,
};

#[test]
fn test_fec_r4_01_153600b_slice_cap_and_binary_split_on_extreme_mtu_collapse() {
    let tw = crate::packetizer::MediaSequence::new(1);
    let large_idr: Vec<u8> = (0..368_640).map(|i| ((i * 29 + 3) & 0xFF) as u8).collect();
    let ch_std = CollapsingMtuChannel {
        advertised_mtu: AtomicUsize::new(1200),
        hard_wire_limit: 1200,
        wire: Mutex::new(Vec::new()),
    };
    let stats_std = VideoPacketizer::send_frame(
        &ch_std,
        &tw,
        || 5_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 1,
            base_flags: VIDEO_FLAG_KEYFRAME,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 10,
            min_parity_shards: 1,
            sideband_tlvs: &[],
            raw_slices: &[&large_idr],
            host_timing_probe: None,
        },
    )
    .unwrap();
    assert!(stats_std.used_uni_stream, "368KB IDR must route via VVF1 uni-stream");

    let slice_140k: Vec<u8> = (0..140_000).map(|i| ((i * 17 + 11) & 0xFF) as u8).collect();
    let ch_collapse = CollapsingMtuChannel {
        advertised_mtu: AtomicUsize::new(1200),
        hard_wire_limit: 520,
        wire: Mutex::new(Vec::new()),
    };
    let stats_split = VideoPacketizer::send_frame(
        &ch_collapse,
        &tw,
        || 6_000,
        &PacketizeFrameInput {
            track_id: 0,
            media_epoch: 1,
            frame_id: 2,
            base_flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            fec_pct: 10,
            min_parity_shards: 2,
            sideband_tlvs: &[],
            raw_slices: &[&slice_140k],
            host_timing_probe: None,
        },
    )
    .unwrap();
    assert!(stats_split.used_uni_stream, "140KB k>64 P-frame must auto-promote to VVF1 uni-stream");

    let wire_pkts: Vec<Bytes> = ch_collapse.wire.lock().unwrap().drain(..).collect();
    assert_eq!(wire_pkts.len(), 1);
    assert_eq!(&wire_pkts[0][0..4], &VSP_UNI_VIDEO_MAGIC);
    let mut rx = VideoFrameReassembler::new();
    let frames = rx.push_wire_datagram_ordered(wire_pkts.into_iter().next().unwrap());
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].payload.as_ref(), slice_140k.as_slice());
}

#[test]
fn test_inp_r4_01_fresh_wheel_flick_large_gap_clamp_and_ffi_isize_max_guards() {
    let mk_wheel = |seq: u32, rx: i16| InputSnapshotPacket {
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
        rx,
        ry: 0,
        accum_mouse_x: 0,
        accum_mouse_y: 0,
        edges: [InputEdgeEvent::empty(); 3],
        pointer_mode_and_mods: POINTER_HAS_WHEEL_RX_RY,
    };

    let mut acc_fresh = TrackInputAccumulator::new();
    let (_, ev_fresh) = acc_fresh.ingest_snapshot(&mk_wheel(1, 1_800));
    assert_eq!(ev_fresh[0].wheel_v_120, 1_800);
    let (_, ev_clamp) = acc_fresh.ingest_snapshot(&mk_wheel(26, 5_400));
    assert_eq!(ev_clamp[0].wheel_v_120, 2_400);
    let (_, ev_pre_wrap) = acc_fresh.ingest_snapshot(&mk_wheel(27, 20_000));
    assert_eq!(ev_pre_wrap[0].wheel_v_120, 14_600);
    let (_, ev_wrap_loss) = acc_fresh.ingest_snapshot(&mk_wheel(50, -20_000));
    assert_eq!(ev_wrap_loss[0].wheel_v_120, 0);

    let mut acc_mid = TrackInputAccumulator::new();
    let (_, ev_mid0) = acc_mid.ingest_snapshot(&mk_wheel(25, 1_800));
    assert_eq!(ev_mid0[0].wheel_v_120, 0);
    let (_, ev_mid1) = acc_mid.ingest_snapshot(&mk_wheel(26, 1_920));
    assert_eq!(ev_mid1[0].wheel_v_120, 120);

    let over_isize = (isize::MAX as usize) + 1;
    let info = VibeCTouchFrameInfo {
        contact_count: 1,
        ..Default::default()
    };
    let contact = VibeCTouchContact::default();
    assert_eq!(
        unsafe { vibe_client_send_touch_frame(1, &info, std::ptr::null(), 1) },
        VIBE_ERR_EINVAL
    );
    assert_eq!(
        unsafe { vibe_client_send_touch_frame(1, &info, &contact, over_isize) },
        VIBE_ERR_EINVAL
    );
    let mut out_tf = VibeCTouchFrameInfo::default();
    let mut out_c = VibeCTouchContact::default();
    assert_eq!(
        unsafe { vibe_server_pop_touch_frame(1, &mut out_tf, &mut out_c, over_isize) },
        VIBE_ERR_EINVAL
    );
    let mut b = 0u8;
    assert_eq!(
        unsafe {
            vibe_client_pop_video_frame(
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut b,
                over_isize,
            )
        },
        VIBE_ERR_EINVAL as isize
    );
    assert_eq!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, &b, over_isize,
            )
        },
        VIBE_ERR_EINVAL
    );
    let mut ks = VibeCKeyStateSync::default();
    let mut vk = 0u32;
    assert_eq!(
        unsafe { vibe_server_pop_key_sync(1, &mut ks, &mut vk, over_isize) },
        VIBE_ERR_EINVAL
    );
    let mut mic = VibeCUplinkMicInfo::default();
    assert_eq!(
        unsafe { vibe_server_pop_uplink_mic(1, &mut mic, &mut b, over_isize) },
        VIBE_ERR_EINVAL
    );
}
