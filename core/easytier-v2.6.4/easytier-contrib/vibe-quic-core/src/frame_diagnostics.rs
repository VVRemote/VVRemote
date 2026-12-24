//! Join the actual decoded/output ID to a timing probe. Inspection never
//! holds the receiver queue or delays video waiting for a probe.
use crate::VibeCE2eDiagnostic;
use crate::client::VibeQuicClient;
use crate::input_timing::InputHistory;
use crate::observability::E2eFrameDiagnostic;
use crate::playback::PlayFrame;
use crate::seq_arith::seq_gt_u32;
use crate::video_queue::age_us;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::time::Instant;

#[derive(Default)]
pub(crate) struct FrameDiagnostics {
    pub active: AtomicBool,
    pub inputs: InputHistory,
    history: Mutex<History>,
}

#[derive(Default)]
struct History {
    pending: VecDeque<(PlayFrame, u64)>,
    samples: VecDeque<u32>,
    previous: Option<PlayFrame>,
    latest: Option<(E2eFrameDiagnostic, PlayFrame)>,
    input_us: Option<u32>,
    wait_us: Option<u32>,
    worst_gap_us: u32,
    expected: u64,
    missed: u64,
    last_input: Option<(u8,u32)>,
    received_input:u64,
    missing_input:u64,
    unmatched: u32,
}

/// The display endpoint is the output submission call. No scanout timing
/// or response by a particular application is inferred from this estimate.
#[derive(Debug, Copy, Clone, Default, serde::Serialize)]
#[repr(C)]
pub struct DeliveryMetrics {
    pub present_us: u32,
    pub p50_us: u32,
    pub p95_us: u32,
    pub p99_us: u32,
    pub max_submit_gap_us: u32,
    pub video_gap_ppm: u32,
    pub samples: u32,
    pub input_to_submit_us: u32,
    pub input_to_capture_host_us: u32,
    pub receive_drops: u32,
    pub presentation_drops: u32,
    pub peak_pending: u32,
    pub stale_repairs: u32,
    pub max_queue_us: u32,
    pub unmatched: u32,
    pub observed_frames: u32,
}

const _: () = assert!(std::mem::size_of::<DeliveryMetrics>() == 64);

impl From<E2eFrameDiagnostic> for VibeCE2eDiagnostic {
    fn from(d: E2eFrameDiagnostic) -> Self {
        Self {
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
        }
    }
}

impl FrameDiagnostics {
    pub(crate) fn on_pull(&self, epoch:u8, id:u32) {
        if !self.active.load(Acquire) {return}
        let mut h=self.history.lock().unwrap();
        if let Some((last_epoch,prev))=h.last_input && last_epoch==epoch {
            if !seq_gt_u32(id,prev){return}
            h.missing_input+=u64::from(id.wrapping_sub(prev)-1);
        }
        h.last_input=Some((epoch,id));
        h.received_input+=1;
    }
    pub(crate) fn pulled_sequence(&self)->(u64,u64) {
        let h=self.history.lock().unwrap();
        (h.received_input,h.missing_input)
    }
    pub(crate) fn observed_sequence(&self) -> (u64,u64) {
        let history = self.history.lock().unwrap();
        (history.expected.saturating_sub(history.missed), history.missed)
    }

    pub fn enable(&self, on: bool) {
        self.active.store(false, Release);
        self.inputs.clear();
        *self.history.lock().unwrap() = History::default();
        self.active.store(on, Release);
    }
    pub fn on_input(&self, touch: bool, track: u8, seq: u32, at: u64) {
        if self.active.load(Acquire) {
            self.inputs
                .insert(crate::input_timing::key(touch, track, seq), at);
        }
    }
}

impl History {
    fn presented(&mut self, frame: PlayFrame, first_recv: Option<u64>) {
        let Some(at) = frame.submitted else { return };
        if let Some(old) = self.previous
            && frame.epoch == old.epoch
            && frame.track == old.track
        {
            if !seq_gt_u32(frame.id, old.id) {
                return;
            }
            let distance = frame.id.wrapping_sub(old.id);
            self.expected += u64::from(distance);
            self.missed += u64::from(distance - 1);
            if let Some(before) = old.submitted {
                self.worst_gap_us = self.worst_gap_us.max(age_us(at, before));
            }
        } else {
            self.expected += 1;
        }
        self.previous = Some(frame);
        if let Some(first) = first_recv {
            if self.pending.len() == 256 {
                self.pending.pop_front();
                self.unmatched = self.unmatched.saturating_add(1);
            }
            self.pending.push_back((frame, first));
        }
    }

    fn percentile(&self, p: usize, sorted: &[u32]) -> u32 {
        sorted[(p * sorted.len()).div_ceil(100) - 1]
    }
}

impl VibeQuicClient {
    pub(crate) fn on_video_submitted(&self, frame: PlayFrame) {
        if frame.track != 0 || !self.timing.active.load(Acquire) {
            return;
        }
        let first = self
            .recent_frame_spans
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|s| s.frame_id == frame.id && s.track_id == frame.track && s.epoch == frame.epoch)
            .map(|s| s.first_recv_us);
        self.timing.history.lock().unwrap().presented(frame, first);
    }

    pub fn live_delivery_diagnostic(&self) -> Option<(VibeCE2eDiagnostic, DeliveryMetrics)> {
        if !self.timing.active.load(Acquire) || self.connection.close_reason().is_some() {
            return None;
        }
        let now = Instant::now();
        let mut history = self.timing.history.lock().ok()?;
        let fps = self.video_limits.fps_x100.load(Acquire).max(1);
        let budget = 80_000_000 / fps;
        {
            let mut probes = self.received_timing_probes.lock().ok()?;
            let mut analyzer = self.e2e_analyzer.lock().ok()?;
            analyzer.update_rtt_hint_us(self.connection.rtt().as_micros() as u32);
            while let Some(&(frame, first)) = history.pending.front() {
                let end = frame.submitted?;
                let index = probes.iter().position(|(p, _)| {
                    p.track_id == frame.track && p.frame_id == frame.id && p.epoch() == frame.epoch
                });
                let Some(index) = index else {
                    // Only telemetry waits for a late probe. Video never waits.
                    if age_us(now, end) < 50_000 {
                        break;
                    }
                    history.pending.pop_front();
                    history.unmatched = history.unmatched.saturating_add(1);
                    continue;
                };
                history.pending.pop_front();
                let (probe, _) = probes.remove(index)?;
                let ready = frame
                    .queued
                    .saturating_duration_since(self.boot_mono)
                    .as_micros() as u64;
                if first > ready || frame.decode_us == 0 {
                    continue;
                }
                let mut diag = analyzer.analyze_frame(
                    frame.id,
                    probe.server_eof_send_ts_us,
                    first,
                    ready,
                    probe.timing,
                    frame.queue_us,
                    frame.decode_us,
                    budget,
                );
                let display = age_us(end, frame.decoded?);
                diag.total_glass_to_glass_us = diag.total_glass_to_glass_us.saturating_add(display);
                if history.samples.len() == 512 {
                    history.samples.pop_front();
                }
                history.samples.push_back(diag.total_glass_to_glass_us);
                if let Some(elapsed) = self.timing.inputs.elapsed(
                    probe.input.token,
                    end.saturating_duration_since(self.boot_mono).as_micros() as u64,
                ) {
                    history.input_us = Some(elapsed);
                    history.wait_us = Some(probe.input.wait_us);
                } else {
                    history.input_us = None;
                    history.wait_us = None;
                }
                history.latest = Some((diag, frame));
            }
        }
        let (diag, frame) = history.latest?;
        if age_us(now, frame.submitted?) > 2_000_000 {
            return None;
        }
        let mut sorted: Vec<_> = history.samples.iter().copied().collect();
        sorted.sort_unstable();
        let limits = &self.video_limits;
        let (dropped, peak) = {
            let playback = limits.playback.lock().ok()?;
            (playback.dropped, playback.peak_pending)
        };
        let metrics = DeliveryMetrics {
            present_us: age_us(frame.submitted?, frame.decoded?),
            p50_us: history.percentile(50, &sorted),
            p95_us: history.percentile(95, &sorted),
            p99_us: history.percentile(99, &sorted),
            max_submit_gap_us: history.worst_gap_us,
            video_gap_ppm: (history.missed.saturating_mul(1_000_000) / history.expected.max(1))
                as u32,
            samples: sorted.len() as u32,
            input_to_submit_us: history.input_us.unwrap_or(u32::MAX),
            input_to_capture_host_us: history.wait_us.unwrap_or(u32::MAX),
            receive_drops: limits.skipped.load(Relaxed).min(u32::MAX as u64) as u32,
            presentation_drops: dropped.min(u32::MAX as u64) as u32,
            peak_pending: u32::from(peak),
            stale_repairs: limits.repairs.load(Relaxed).min(u32::MAX as u64) as u32,
            max_queue_us: limits.max_age_us.load(Relaxed),
            unmatched: history.unmatched,
            observed_frames: history.expected.min(u32::MAX as u64) as u32,
        };
        Some((diag.into(), metrics))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_live_delivery(
    handle: u64,
    diag: *mut VibeCE2eDiagnostic,
    metrics: *mut DeliveryMetrics,
) -> i32 {
    crate::ffi_catch!(-1, || {
        if diag.is_null() || metrics.is_null() {
            return -1;
        }
        let Some(client) = crate::get_client(handle) else {
            return -1;
        };
        let Some((frame, summary)) = client.live_delivery_diagnostic() else {
            return 0;
        };
        unsafe {
            *diag = frame;
            *metrics = summary;
        }
        1
    })
}

#[test]
fn decoder_input_gaps_ignore_reorders_and_epoch_changes() {
    let d=FrameDiagnostics::default();
    d.on_pull(1,1234);
    assert_eq!(d.pulled_sequence(),(0,0));
    d.enable(true);
    for (epoch,id) in [(1,4),(1,7),(1,6),(2,55),(2,56)] {d.on_pull(epoch,id)}
    assert_eq!(d.pulled_sequence(),(4,2));
    d.enable(false);
    assert_eq!(d.pulled_sequence(),(0,0));
}
