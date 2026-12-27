//! Standalone `VibeGCC` & `E2eBottleneckAnalyzer` C-ABI Surface (`ARCH-R2-01`: `DashMap<u64, Arc<Mutex<T>>>`
//! immediately releasing `DashMap` shard read guards before locking `Mutex<T>`).

use std::ffi::c_int;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::gcc::VibeGccController;
use crate::protocol::{PacketArrivalSample, TransportFeedbackPacket};
use crate::{GCC_ENGINES, NEXT_HANDLE_ID, VibeCAbrDecision, ffi_catch};

#[inline]
fn get_gcc_engine(handle: u64) -> Option<Arc<Mutex<VibeGccController>>> {
    GCC_ENGINES.get(&handle).map(|r| Arc::clone(r.value()))
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_gcc_create(
    target_max_bitrate_kbps: u32,
    min_floor_bitrate_kbps: u32,
    fps_x100: u32,
    baseline_fec_pct: u8,
) -> u64 {
    ffi_catch!(0, || {
        let ctrl = VibeGccController::new(
            target_max_bitrate_kbps,
            min_floor_bitrate_kbps,
            fps_x100,
            baseline_fec_pct,
        );
        let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        GCC_ENGINES.insert(h, Arc::new(Mutex::new(ctrl)));
        h
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_gcc_mark_server_ltr(gcc_handle: u64, frame_id: u32) -> i32 {
    ffi_catch!(-1, || {
        let Some(engine) = get_gcc_engine(gcc_handle) else {
            return -1;
        };
        let slot = engine
            .lock()
            .unwrap()
            .ltr_tracker
            .record_server_ltr_emitted(frame_id);
        slot as i32
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_gcc_step_burst(
    gcc_handle: u64,
    feedback_seq: u32,
    send_start_us: u64,
    recv_start_us: u64,
    burst_send_step_us: u64,
    burst_recv_step_us: u64,
    burst_count: u16,
    bytes_per_burst: u16,
    lost_packets: u16,
    decoder_pending_frames: u8,
    acked_ltr_slot: u8,
    acked_ltr_frame_id: u32,
    out_decision: *mut VibeCAbrDecision,
) -> c_int {
    ffi_catch!(-1, || {
        if out_decision.is_null() {
            return -1;
        }
        let Some(engine) = get_gcc_engine(gcc_handle) else {
            return -1;
        };
        let mut samples = Vec::with_capacity(burst_count as usize);
        for i in 0..(burst_count as u64) {
            samples.push(PacketArrivalSample {
                tw_seq: feedback_seq.wrapping_mul(64).wrapping_add(i as u32),
                send_ts_us: send_start_us.saturating_add(i.saturating_mul(burst_send_step_us)),
                recv_ts_us: recv_start_us.saturating_add(i.saturating_mul(burst_recv_step_us)),
                wire_bytes: bytes_per_burst,
            });
        }
        let dec = {
            let mut gcc = engine.lock().unwrap();
            let has_ltr = gcc.ltr_tracker.acked_slot().is_some() || acked_ltr_frame_id > 0;
            let fb = TransportFeedbackPacket {
                feedback_seq,
                received_packets_window: burst_count,
                lost_packets_window: lost_packets,
                decoder_pending_frames,
                track_id: 0,
                ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12(
                    lost_packets > 0,
                    has_ltr,
                    has_ltr,
                    acked_ltr_slot,
                ),
                avg_decode_time_us: 2_500,
                last_acked_ltr_frame_id: acked_ltr_frame_id,
                last_decoded_frame_id: acked_ltr_frame_id,
                samples,
                extra_track_blocks: Vec::new(),
            };
            gcc.on_transport_feedback(&fb, None)
        };
        unsafe {
            *out_decision = dec.into();
        }
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_gcc_destroy(gcc_handle: u64) {
    ffi_catch!((), || {
        GCC_ENGINES.remove(&gcc_handle);
    });
}
