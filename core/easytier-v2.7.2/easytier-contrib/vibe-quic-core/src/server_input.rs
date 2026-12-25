//! Server-side per-`track_id` `TrackInputAccumulator` (`INP-R4-01` `input_seq <= 8` fresh-session
//! fast-wheel preservation `<= 2400`, `input_seq > 8` mid-stream reconnect anchor `> 480`, and
//! `seq_gap > 16` anti-`i16`-wraparound burst clamping) & `INP-R3-01` single causal
//! `ServerInputEventQueue` + `VibeCServerInputEvent` (24B).

use std::collections::{HashMap, VecDeque};

use crate::protocol::{
    CONTROLLER_ID_KEYBOARD_MOUSE, InputEdgeEvent, InputSnapshotPacket, POINTER_HAS_WHEEL_RX_RY,
    POINTER_MODE_ABSOLUTE,
};
use crate::seq_arith::{CumulativePointerTracker, seq_gt_u32};

const DEFAULT_EVENT_QUEUE_CAP: usize = 512;
const FRESH_SESSION_MAX_INPUT_SEQ: u32 = 8;
const FRESH_SESSION_MAX_FAST_WHEEL_UNITS: u16 = 2_400;
const MID_STREAM_RECONNECT_ANCHOR_MAX_UNITS: u16 = 480;
const LARGE_WHEEL_SEQ_GAP_THRESHOLD: u32 = 16;
const LARGE_GAP_WRAP_SUSPECT_UNITS: u16 = 9_600;
const LARGE_GAP_CLAMP_MAX_UNITS: i16 = 2_400;

/// Cross-language 24-byte C-ABI server input event (`vibe_quic_ffi.h:109-123`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCServerInputEvent {
    pub track_id: u8,
    pub pointer_flags: u8,
    pub wheel_v_120: i16,
    pub wheel_h_120: i16,
    pub edge_vk_code: u16,
    pub dx_or_abs_x: i32,
    pub dy_or_abs_y: i32,
    pub button_flags: u32,
    pub has_key_edge: u8,
    pub edge_is_down: u8,
    pub reserved_pad: u16,
}
const _: () = assert!(std::mem::size_of::<VibeCServerInputEvent>() == 24);

#[derive(Debug, Default)]
pub struct TrackInputAccumulator {
    pointer_tracker: CumulativePointerTracker,
    last_any_input_seq: Option<u32>,
    pending_dx: i32,
    pending_dy: i32,
    last_button_flags: u32,
    wheel_anchored: bool,
    last_wheel_seq: Option<u32>,
    last_cum_wheel_v: Option<i16>,
    last_cum_wheel_h: Option<i16>,
    last_edge_gen: Option<u8>,
    last_edge_input_seq: Option<u32>,
    seen_edge_gens_mask: u64,
}

impl TrackInputAccumulator {
    pub const fn new() -> Self {
        Self {
            pointer_tracker: CumulativePointerTracker::new(),
            last_any_input_seq: None,
            pending_dx: 0,
            pending_dy: 0,
            last_button_flags: 0,
            wheel_anchored: false,
            last_wheel_seq: None,
            last_cum_wheel_v: None,
            last_cum_wheel_h: None,
            last_edge_gen: None,
            last_edge_input_seq: None,
            seen_edge_gens_mask: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Atomically returns accumulated relative `(dx, dy)` for this track and zeroes the accumulator!
    #[inline]
    pub fn take_pointer_delta(&mut self) -> (i32, i32) {
        (
            std::mem::take(&mut self.pending_dx),
            std::mem::take(&mut self.pending_dy),
        )
    }

    fn try_consume_edge_gen(&mut self, gen_low6: u8, pkt_input_seq: u32) -> bool {
        let g = gen_low6 & 0x3F;
        let bit = 1u64 << g;
        let Some(last) = self.last_edge_gen else {
            self.last_edge_gen = Some(g);
            self.last_edge_input_seq = Some(pkt_input_seq);
            self.seen_edge_gens_mask = bit;
            return true;
        };
        let fwd = g.wrapping_sub(last) & 0x3F;
        let seq_fwd_span = self.last_edge_input_seq.map_or(0, |prev_seq| {
            if seq_gt_u32(pkt_input_seq, prev_seq) {
                pkt_input_seq.wrapping_sub(prev_seq)
            } else {
                0
            }
        });

        if fwd == 0 {
            return false;
        }
        if fwd <= 31 {
            for step in 1..=fwd {
                let slot = last.wrapping_add(step) & 0x3F;
                self.seen_edge_gens_mask &= !(1u64 << slot);
            }
            self.last_edge_gen = Some(g);
            if self
                .last_edge_input_seq
                .is_none_or(|prev| seq_gt_u32(pkt_input_seq, prev))
            {
                self.last_edge_input_seq = Some(pkt_input_seq);
            }
            self.seen_edge_gens_mask |= bit;
            return true;
        }
        // A rolling snapshot repeats the last three key edges even on mouse
        // traffic. Input packet distance is NOT keyboard generation distance.
        if self.seen_edge_gens_mask & bit != 0 {
            return false;
        }
        if seq_fwd_span >= 32 {
            self.seen_edge_gens_mask = bit;
            self.last_edge_gen = Some(g);
            self.last_edge_input_seq = Some(pkt_input_seq);
            return true;
        }
        let back = 64 - fwd;
        if back >= 32 {
            return false;
        }
        self.seen_edge_gens_mask |= bit;
        true
    }

    fn extract_unseen_edges(&mut self, pkt: &InputSnapshotPacket) -> Vec<InputEdgeEvent> {
        let count = pkt.edge_count.min(3) as usize;
        if count == 0 {
            return Vec::new();
        }
        let mut fresh = Vec::with_capacity(count);
        for ev in pkt.edges[..count].iter().rev() {
            if ev.is_valid() && self.try_consume_edge_gen(ev.edge_gen_low6(), pkt.input_seq) {
                fresh.push(*ev);
            }
        }
        fresh
    }

    #[inline]
    fn clamp_large_gap_wheel_delta(raw_delta: i16) -> i16 {
        if raw_delta.unsigned_abs() > LARGE_GAP_WRAP_SUSPECT_UNITS {
            0
        } else {
            raw_delta.clamp(-LARGE_GAP_CLAMP_MAX_UNITS, LARGE_GAP_CLAMP_MAX_UNITS)
        }
    }

    /// `INP-R4-01` sequence-aware cumulative wheel differencing:
    /// - On the first wheel-bearing packet: if `pkt.input_seq <= 8 && |wheel| <= 2400` (`<= 20` notches),
    ///   treats `0` as a fresh session baseline and outputs `(pkt.rx, pkt.ry)` in full (never swallowing
    ///   an immediate fast flywheel flick); silently anchors `(0, 0)` only on mid-stream reconnects
    ///   (`pkt.input_seq > 8` with `|wheel| > 480`) or extreme stale offsets (`> 2400`).
    /// - On subsequent packets with `seq_gap > 16`: clamps moderate jumps to `±2400` and zeroes
    ///   suspect `> 9600` `i16` half-ring sign inversions so heavy packet loss never reverse-scrolls!
    #[inline]
    fn compute_wheel_deltas(&mut self, pkt: &InputSnapshotPacket) -> (i16, i16) {
        if !pkt.has_wheel_rx_ry() {
            return (0, 0);
        }
        if !self.wheel_anchored {
            self.wheel_anchored = true;
            self.last_wheel_seq = Some(pkt.input_seq);
            self.last_cum_wheel_v = Some(pkt.rx);
            self.last_cum_wheel_h = Some(pkt.ry);
            let max_unanchored = if pkt.input_seq <= FRESH_SESSION_MAX_INPUT_SEQ {
                FRESH_SESSION_MAX_FAST_WHEEL_UNITS
            } else {
                MID_STREAM_RECONNECT_ANCHOR_MAX_UNITS
            };
            if pkt.rx.unsigned_abs() > max_unanchored || pkt.ry.unsigned_abs() > max_unanchored {
                return (0, 0);
            }
            return (pkt.rx, pkt.ry);
        }
        let seq_gap = self.last_wheel_seq.map_or(1, |prev_s| {
            if seq_gt_u32(pkt.input_seq, prev_s) {
                pkt.input_seq.wrapping_sub(prev_s)
            } else {
                1
            }
        });
        self.last_wheel_seq = Some(pkt.input_seq);
        let prev_v = self.last_cum_wheel_v.replace(pkt.rx).unwrap_or(0);
        let prev_h = self.last_cum_wheel_h.replace(pkt.ry).unwrap_or(0);
        let mut dv = pkt.rx.wrapping_sub(prev_v);
        let mut dh = pkt.ry.wrapping_sub(prev_h);
        if seq_gap > LARGE_WHEEL_SEQ_GAP_THRESHOLD {
            dv = Self::clamp_large_gap_wheel_delta(dv);
            dh = Self::clamp_large_gap_wheel_delta(dh);
        }
        (dv, dh)
    }

    pub fn ingest_snapshot(
        &mut self,
        pkt: &InputSnapshotPacket,
    ) -> (bool, Vec<VibeCServerInputEvent>) {
        self.ingest_snapshot_with_mode(pkt, true)
    }

    pub fn ingest_snapshot_with_mode(
        &mut self,
        pkt: &InputSnapshotPacket,
        accumulate_legacy_delta: bool,
    ) -> (bool, Vec<VibeCServerInputEvent>) {
        let new_edges = self.extract_unseen_edges(pkt);
        if pkt.controller_id != CONTROLLER_ID_KEYBOARD_MOUSE
            && new_edges.is_empty()
            && pkt.accum_mouse_x == 0
            && pkt.accum_mouse_y == 0
            && pkt.pointer_mode_and_mods == 0
        {
            return (false, Vec::new());
        }

        let is_newer_seq = match self.last_any_input_seq {
            None => true,
            Some(prev) => seq_gt_u32(pkt.input_seq, prev),
        };

        if !is_newer_seq {
            let mut out = Vec::with_capacity(new_edges.len());
            for ev in new_edges {
                out.push(VibeCServerInputEvent {
                    track_id: pkt.track_id,
                    pointer_flags: 0,
                    wheel_v_120: 0,
                    wheel_h_120: 0,
                    edge_vk_code: ev.vk_code,
                    dx_or_abs_x: 0,
                    dy_or_abs_y: 0,
                    button_flags: self.last_button_flags,
                    has_key_edge: 1,
                    edge_is_down: u8::from(ev.is_down()),
                    reserved_pad: 0,
                });
            }
            return (false, out);
        }

        self.last_any_input_seq = Some(pkt.input_seq);
        let mouse_buttons = if pkt.controller_id == CONTROLLER_ID_KEYBOARD_MOUSE {
            self.last_button_flags = pkt.button_flags;
            pkt.button_flags
        } else {
            self.last_button_flags
        };

        let is_abs = pkt.is_absolute_pointer();
        let (x_val, y_val) = if is_abs {
            (pkt.accum_mouse_x, pkt.accum_mouse_y)
        } else {
            let (dx, dy) = self
                .pointer_tracker
                .accept(pkt.input_seq, pkt.accum_mouse_x, pkt.accum_mouse_y)
                .unwrap_or((0, 0));
            if accumulate_legacy_delta {
                self.pending_dx = self.pending_dx.saturating_add(dx);
                self.pending_dy = self.pending_dy.saturating_add(dy);
            }
            (dx, dy)
        };
        let (wheel_v, wheel_h) = self.compute_wheel_deltas(pkt);
        let base_pflags = if wheel_v != 0 || wheel_h != 0 {
            pkt.pointer_mode_and_mods | POINTER_HAS_WHEEL_RX_RY
        } else {
            pkt.pointer_mode_and_mods & !POINTER_HAS_WHEEL_RX_RY
        };

        if new_edges.is_empty() {
            return (
                true,
                vec![VibeCServerInputEvent {
                    track_id: pkt.track_id,
                    pointer_flags: base_pflags,
                    wheel_v_120: wheel_v,
                    wheel_h_120: wheel_h,
                    edge_vk_code: 0,
                    dx_or_abs_x: x_val,
                    dy_or_abs_y: y_val,
                    button_flags: mouse_buttons,
                    has_key_edge: 0,
                    edge_is_down: 0,
                    reserved_pad: 0,
                }],
            );
        }

        let mut events = Vec::with_capacity(new_edges.len());
        for (idx, ev) in new_edges.into_iter().enumerate() {
            if idx == 0 {
                events.push(VibeCServerInputEvent {
                    track_id: pkt.track_id,
                    pointer_flags: base_pflags,
                    wheel_v_120: wheel_v,
                    wheel_h_120: wheel_h,
                    edge_vk_code: ev.vk_code,
                    dx_or_abs_x: x_val,
                    dy_or_abs_y: y_val,
                    button_flags: mouse_buttons,
                    has_key_edge: 1,
                    edge_is_down: u8::from(ev.is_down()),
                    reserved_pad: 0,
                });
            } else {
                events.push(VibeCServerInputEvent {
                    track_id: pkt.track_id,
                    pointer_flags: pkt.pointer_mode_and_mods & !POINTER_HAS_WHEEL_RX_RY,
                    wheel_v_120: 0,
                    wheel_h_120: 0,
                    edge_vk_code: ev.vk_code,
                    dx_or_abs_x: if is_abs { x_val } else { 0 },
                    dy_or_abs_y: if is_abs { y_val } else { 0 },
                    button_flags: mouse_buttons,
                    has_key_edge: 1,
                    edge_is_down: u8::from(ev.is_down()),
                    reserved_pad: 0,
                });
            }
        }
        (true, events)
    }
}

#[derive(Debug, Clone, Copy)]
struct QueuedCausalEvent {
    ev: VibeCServerInputEvent,
    coalesceable_move: bool,
}

/// `INP-R3-01`: Single causally ordered `VecDeque` input event queue!
#[derive(Debug)]
pub struct ServerInputEventQueue {
    capacity: usize,
    queue: VecDeque<QueuedCausalEvent>,
    last_queued_buttons: HashMap<u8, u32>,
}

impl Default for ServerInputEventQueue {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_EVENT_QUEUE_CAP)
    }
}

impl ServerInputEventQueue {
    pub fn with_capacity(cap: usize) -> Self {
        let capacity = cap.max(DEFAULT_EVENT_QUEUE_CAP);
        Self {
            capacity,
            queue: VecDeque::with_capacity(capacity),
            last_queued_buttons: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.last_queued_buttons.clear();
    }

    #[inline]
    fn is_pure_relative_move(ev: &VibeCServerInputEvent) -> bool {
        ev.has_key_edge == 0
            && ev.wheel_v_120 == 0
            && ev.wheel_h_120 == 0
            && (ev.pointer_flags & POINTER_MODE_ABSOLUTE) == 0
    }

    pub(crate) fn push_keyboard(&mut self, track_id: u8, code: u16, down: bool) {
        self.push(VibeCServerInputEvent {
            track_id,
            button_flags: self.last_queued_buttons.get(&track_id).copied().unwrap_or(0),
            edge_vk_code: code,
            has_key_edge: 1,
            edge_is_down: u8::from(down),
            ..Default::default()
        });
    }

    pub fn push(&mut self, ev: VibeCServerInputEvent) {
        let prev_btn = self
            .last_queued_buttons
            .insert(ev.track_id, ev.button_flags)
            .unwrap_or(0);
        let coalesceable = Self::is_pure_relative_move(&ev) && ev.button_flags == prev_btn;

        if coalesceable
            && let Some(back) = self.queue.back_mut()
            && back.coalesceable_move
            && back.ev.track_id == ev.track_id
            && back.ev.button_flags == ev.button_flags
            && Self::is_pure_relative_move(&back.ev)
        {
            back.ev.dx_or_abs_x = back.ev.dx_or_abs_x.saturating_add(ev.dx_or_abs_x);
            back.ev.dy_or_abs_y = back.ev.dy_or_abs_y.saturating_add(ev.dy_or_abs_y);
            back.ev.pointer_flags = ev.pointer_flags;
            return;
        }

        if self.queue.len() >= self.capacity {
            if coalesceable {
                return;
            }
            // Evict a motion sample before discarding a release or button edge.
            if let Some(i) = self.queue.iter().position(|e| e.coalesceable_move) {
                self.queue.remove(i);
            } else {
                self.queue.pop_front();
            }
        }
        self.queue.push_back(QueuedCausalEvent {
            ev,
            coalesceable_move: coalesceable,
        });
    }

    #[inline]
    pub fn pop_front(&mut self) -> Option<VibeCServerInputEvent> {
        self.queue.pop_front().map(|q| q.ev)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}
