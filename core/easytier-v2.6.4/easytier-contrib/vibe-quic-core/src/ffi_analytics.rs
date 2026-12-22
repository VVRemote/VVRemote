//! Standalone `VibeGCC` & `E2eBottleneckAnalyzer` C-ABI Surface (`ARCH-R2-01`: `DashMap<u64, Arc<Mutex<T>>>`
//! immediately releasing `DashMap` shard read guards before locking `Mutex<T>`).

use std::ffi::c_int;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::gcc::VibeGccController;
use crate::observability::{E2eBottleneckAnalyzer, VideoE2eTimingExt};
use crate::protocol::{PacketArrivalSample, TransportFeedbackPacket};
use crate::{
    E2E_ANALYZERS, GCC_ENGINES, NEXT_HANDLE_ID, VibeCAbrDecision, VibeCE2eDiagnostic, ffi_catch,
};

#[inline]
fn get_gcc_engine(handle: u64) -> Option<Arc<Mutex<VibeGccController>>> {
    GCC_ENGINES.get(&handle).map(|r| Arc::clone(r.value()))
}

#[inline]
fn get_e2e_analyzer(handle: u64) -> Option<Arc<Mutex<E2eBottleneckAnalyzer>>> {
    E2E_ANALYZERS.get(&handle).map(|r| Arc::clone(r.value()))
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
pub extern "C" fn vibe_gcc_set_target_max_bitrate(gcc_handle: u64, new_max_kbps: u32) -> c_int {
    ffi_catch!(-1, || {
        let Some(engine) = get_gcc_engine(gcc_handle) else {
            return -1;
        };
        engine
            .lock()
            .unwrap()
            .set_target_max_bitrate_kbps(new_max_kbps);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_gcc_destroy(gcc_handle: u64) {
    ffi_catch!((), || {
        GCC_ENGINES.remove(&gcc_handle);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_e2e_analyzer_create() -> u64 {
    ffi_catch!(0, || {
        let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        E2E_ANALYZERS.insert(h, Arc::new(Mutex::new(E2eBottleneckAnalyzer::new())));
        h
    })
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn vibe_e2e_analyzer_feed(
    analyzer_handle: u64,
    frame_id: u32,
    server_send_ts_us: u64,
    client_first_recv_us: u64,
    client_last_recv_us: u64,
    capture_dur_us: u32,
    encode_queue_us: u32,
    encode_dur_us: u32,
    pacer_hold_us: u32,
    client_decode_queue_us: u32,
    client_decode_dur_us: u32,
    target_budget_us: u32,
    out_diag: *mut VibeCE2eDiagnostic,
) -> c_int {
    ffi_catch!(-1, || {
        if out_diag.is_null() {
            return -1;
        }
        let Some(analyzer) = get_e2e_analyzer(analyzer_handle) else {
            return -1;
        };
        let d = analyzer.lock().unwrap().analyze_frame(
            frame_id,
            server_send_ts_us,
            client_first_recv_us,
            client_last_recv_us,
            VideoE2eTimingExt {
                host_capture_dur_us: capture_dur_us,
                host_encode_queue_us: encode_queue_us,
                host_encode_dur_us: encode_dur_us,
                host_pacer_hold_us: pacer_hold_us,
            },
            client_decode_queue_us,
            client_decode_dur_us,
            target_budget_us,
        );
        unsafe {
            *out_diag = VibeCE2eDiagnostic {
                frame_id: d.frame_id,
                host_capture_dur_us: d.host_capture_dur_us,
                host_encode_queue_us: d.host_encode_queue_us,
                host_encode_dur_us: d.host_encode_dur_us,
                host_pacer_hold_us: d.host_pacer_hold_us,
                calibrated_net_flight_us: d.calibrated_net_flight_us,
                net_jitter_above_min_us: d.net_jitter_above_min_us,
                client_reassembly_us: d.client_reassembly_us,
                client_decode_queue_us: d.client_decode_queue_us,
                client_decode_dur_us: d.client_decode_dur_us,
                total_glass_to_glass_us: d.total_glass_to_glass_us,
                bottleneck_origin: d.bottleneck as u8,
                reserved_pad: [0; 3],
            };
        }
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_e2e_analyzer_destroy(analyzer_handle: u64) {
    ffi_catch!((), || {
        E2E_ANALYZERS.remove(&analyzer_handle);
    });
}
