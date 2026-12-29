//! The active transport owns its controllers. All FFI and receive paths use
//! owner -> gamepads lock ordering, without awaiting a QUIC operation.
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bytes::{Buf, Bytes};
use quinn::Connection;
use tokio::sync::watch;

use crate::ffi_gamepad::{VibeCGamepadMotion, VibeCGamepadRumble};
use crate::ffi_types::VibeCServerGamepadEvent;
use crate::gamepad::{Binding, REMOVED, RUMBLE, Rate, Sensor, VERSION, next};
use crate::protocol::{
    FRAME_SESSION_CONTROL, InputSnapshotPacket, NOTICE_HOST_GAMEPAD_CAPABILITIES, PERM_INPUT,
    PERM_LAUNCH, SessionControlNotice, write_control_frame,
};
use crate::seq_arith::seq_gt_u32;
use crate::server::VibeServerState;

// Track what the native consumer has seen separately from inbound snapshots.
// A replacement may arrive before the old pad's removal, or instead of it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Delivery {
    #[default]
    Idle,
    Attached,
    ResetPending,
}

fn removal(controller_id: u8) -> VibeCServerGamepadEvent {
    VibeCServerGamepadEvent {
        controller_id,
        reserved: REMOVED.into(),
        ..Default::default()
    }
}

#[derive(Default)]
struct Slot {
    seq: Option<u32>,
    active: bool,
    delivery: Delivery,
    requested: u8,
    allowed: u8,
    binding: Binding,
    sensors: [Sensor; 2],
    rumble_rate: Rate,
    rumble_seq: u32,
    notifying: Option<watch::Sender<Bytes>>,
}

impl Slot {
    fn grant(&mut self, conn: &Connection, id: u8, flags: u8) {
        if self.allowed == flags {
            return;
        }
        self.allowed = flags;
        self.binding.revision = next(self.binding.revision);
        self.rumble_rate = Rate::default();
        self.sensors = Default::default();
        let payload = self.binding.header(VERSION, id, flags, 20).freeze();
        // One lazy, latest-only reliable writer per active slot. No timer,
        // no control-stream lock, no new worker for each state snapshot.
        let tx = self.notifying.get_or_insert_with(|| {
            let (tx, mut rx) = watch::channel(Bytes::new());
            let conn = conn.clone();
            crate::vibe_runtime().spawn(async move {
                while rx.changed().await.is_ok() {
                    let Ok((mut send, _)) = conn.open_bi().await else {
                        break;
                    };
                    let msg = SessionControlNotice {
                        kind: NOTICE_HOST_GAMEPAD_CAPABILITIES,
                        extra_payload: rx.borrow_and_update().to_vec(),
                        ..Default::default()
                    };
                    if write_control_frame(&mut send, FRAME_SESSION_CONTROL, &msg)
                        .await
                        .is_ok()
                    {
                        let _ = send.finish();
                    }
                }
            });
            tx
        });
        tx.send_replace(payload);
    }
}

#[derive(Default)]
pub(crate) struct HostPads {
    session: u64,
    slots: [Slot; 16],
    snapshots: VecDeque<VibeCServerGamepadEvent>,
    pending: VecDeque<(Instant, VibeCGamepadMotion)>,
}

impl HostPads {
    pub(crate) fn begin(&mut self, session: u64) {
        *self = Self {
            session,
            ..Default::default()
        };
    }

    pub(crate) fn revoke(&mut self, conn: &Connection) {
        self.snapshots.clear();
        self.pending.clear();
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !slot.active && slot.delivery == Delivery::Idle {
                continue;
            }
            let controller_id = index as u8;
            slot.active = false;
            slot.delivery = Delivery::ResetPending;
            slot.grant(conn, controller_id, 0);
            self.snapshots.push_back(removal(controller_id));
        }
    }

    fn snapshot(&mut self, pkt: &InputSnapshotPacket, mut tail: &[u8]) -> bool {
        let id = pkt.controller_id;
        let Some(slot) = self.slots.get_mut(id as usize) else {
            return false;
        };
        let (flags, generation) = match tail.len() {
            0 if slot.binding.generation == 0 => (0, 0), // original 48-byte input
            16 if tail[0] == VERSION && tail[1] <= REMOVED && tail[2..4] == [0, 0] => {
                let flags = tail[1];
                tail.advance(4);
                let session = tail.get_u64_le();
                let generation = tail.get_u32_le();
                if session != self.session
                    || generation == 0
                    || pkt.edge_count != 0
                    || pkt.pointer_mode_and_mods != 0
                    || pkt.accum_mouse_x != 0
                    || pkt.accum_mouse_y != 0
                    || (flags == REMOVED
                        && (
                            pkt.button_flags,
                            pkt.lt,
                            pkt.rt,
                            pkt.lx,
                            pkt.ly,
                            pkt.rx,
                            pkt.ry,
                        ) != (0, 0, 0, 0, 0, 0, 0))
                {
                    return false;
                }
                (flags, generation)
            }
            _ => return false,
        };
        if generation != slot.binding.generation {
            if slot.binding.generation != 0 && !seq_gt_u32(generation, slot.binding.generation) {
                return false;
            }
            self.pending.retain(|(_, e)| e.controller_id != id);
            self.snapshots.retain(|e| e.controller_id != id);
            *slot = Slot {
                delivery: match slot.delivery {
                    Delivery::Idle => Delivery::Idle,
                    _ => Delivery::ResetPending,
                },
                binding: Binding {
                    session: self.session,
                    generation,
                    revision: 0,
                },
                requested: flags,
                notifying: slot.notifying.take(),
                ..Default::default()
            };
        }
        if slot.requested != flags
            || slot
                .seq
                .is_some_and(|prev| !seq_gt_u32(pkt.input_seq, prev))
        {
            return false;
        }
        slot.seq = Some(pkt.input_seq);
        slot.active = flags != REMOVED;
        if self.snapshots.len() >= 64 {
            // Keep the last state of every other slot, including unplug events.
            let mut seen = 1u16 << id;
            let mut discard = 0;
            for (index, event) in self.snapshots.iter().enumerate().rev() {
                let bit = 1u16 << event.controller_id;
                if seen & bit != 0 {
                    discard = index;
                }
                seen |= bit;
            }
            self.snapshots.remove(discard);
        }
        self.snapshots.push_back(VibeCServerGamepadEvent {
            button_flags: pkt.button_flags,
            lx: pkt.lx,
            ly: pkt.ly,
            rx: if pkt.has_wheel_rx_ry() { 0 } else { pkt.rx },
            ry: if pkt.has_wheel_rx_ry() { 0 } else { pkt.ry },
            controller_id: id,
            lt: pkt.lt,
            rt: pkt.rt,
            track_id: pkt.track_id,
            reserved: flags.into(),
        });
        true
    }

    fn pop_snapshot(&mut self, input: bool) -> Option<VibeCServerGamepadEvent> {
        let event = self.snapshots.front()?;
        let id = event.controller_id;
        let slot = &mut self.slots[id as usize];
        if event.reserved == u32::from(REMOVED) {
            slot.delivery = Delivery::Idle;
        } else if slot.delivery == Delivery::ResetPending {
            // Emit exactly one neutral unplug before exposing the replacement.
            // Keeping this outside the bounded queue prevents eviction under load.
            slot.delivery = Delivery::Idle;
            return Some(removal(id));
        } else if input {
            slot.delivery = Delivery::Attached;
        }
        self.snapshots
            .pop_front()
            .filter(|e| input || e.reserved == u32::from(REMOVED))
    }

    pub(crate) fn set(&mut self, conn: &Connection, id: u8, flags: u8) -> i32 {
        let Some(slot) = self.slots.get_mut(id as usize) else {
            return -1;
        };
        if !slot.active
            || slot.delivery != Delivery::Attached
            || flags >= REMOVED
            || flags & !slot.requested != 0
        {
            return 1;
        }
        if flags != slot.allowed {
            self.pending.retain(|(_, e)| e.controller_id != id);
            slot.grant(conn, id, flags);
        }
        0
    }

    pub(crate) fn rumble(&mut self, conn: &Connection, event: VibeCGamepadRumble) -> i32 {
        let Some(slot) = self.slots.get_mut(event.controller_id as usize) else {
            return -1;
        };
        if !slot.active
            || slot.allowed & RUMBLE == 0
            || !slot.rumble_rate.rumble(event, Instant::now())
        {
            return 1;
        }
        slot.rumble_seq = next(slot.rumble_seq);
        match conn.send_datagram(event.encode(slot.binding, slot.rumble_seq)) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }

    fn receive(&mut self, binding: Binding, sample: VibeCGamepadMotion) {
        let slot = &mut self.slots[sample.controller_id as usize];
        let now = Instant::now();
        if !slot.active
            || slot.binding != binding
            || slot.allowed & (1 << sample.kind) == 0
            || !slot.sensors[(sample.kind - 1) as usize].admit(sample.timestamp_us, now)
        {
            return;
        }
        self.pending
            .retain(|(_, e)| e.controller_id != sample.controller_id || e.kind != sample.kind);
        self.pending.push_back((now, sample));
    }

    pub(crate) fn pop_motion(&mut self) -> Option<VibeCGamepadMotion> {
        while let Some((received, sample)) = self.pending.pop_front() {
            if received.elapsed() < Duration::from_millis(100) {
                return Some(sample);
            }
        }
        None
    }
}

impl VibeServerState {
    pub(crate) fn with_gamepads<T>(
        &self,
        source: Option<usize>,
        session: Option<u64>,
        f: impl FnOnce(&mut HostPads, &Connection) -> T,
    ) -> Option<T> {
        let active = self.active_connection.read().ok()?;
        let owner = active.as_ref()?;
        if source.is_some_and(|id| id != owner.conn.stable_id()) {
            return None;
        }
        let mut pads = owner.gamepads.lock().ok()?;
        let required = PERM_LAUNCH | PERM_INPUT;
        if pads.session == 0
            || owner.media_session_id.load(Ordering::Acquire) != pads.session
            || session.is_some_and(|id| id != pads.session)
            || owner.conn.close_reason().is_some()
            || owner.permissions(self) & required != required
        {
            return None;
        }
        Some(f(&mut pads, &owner.conn))
    }

    pub(crate) fn ingest_gamepad(
        &self,
        sender: usize,
        pkt: &InputSnapshotPacket,
        tail: &[u8],
    ) -> bool {
        self.with_gamepads(Some(sender), None, |pads, _| pads.snapshot(pkt, tail))
            .unwrap_or(false)
    }

    pub(crate) fn ingest_gamepad_motion(&self, sender: usize, raw: &[u8]) {
        if let Some((binding, sample)) = VibeCGamepadMotion::read(raw) {
            let _ = self.with_gamepads(Some(sender), Some(binding.session), |pads, _| {
                pads.receive(binding, sample)
            });
        }
    }

    pub(crate) fn pop_gamepad(&self) -> Option<VibeCServerGamepadEvent> {
        let active = self.active_connection.read().ok()?;
        let owner = active.as_ref()?;
        let mut pads = owner.gamepads.lock().ok()?;
        if pads.snapshots.is_empty()
            || pads.session == 0
            || owner.media_session_id.load(Ordering::Acquire) != pads.session
            || owner.conn.close_reason().is_some()
        {
            return None;
        }
        let required = PERM_LAUNCH | PERM_INPUT;
        let input = owner.permissions(self) & required == required;
        pads.pop_snapshot(input)
    }
}

#[test]
fn gamepad_replacement_survives_queue_pressure_and_late_unplug() {
    let mut pads = HostPads::default();
    pads.begin(42);
    let offer = |generation: u32, flags| {
        let mut tail = [0u8; 16];
        tail[0] = VERSION;
        tail[1] = flags;
        tail[4..12].copy_from_slice(&42u64.to_le_bytes());
        tail[12..].copy_from_slice(&generation.to_le_bytes());
        tail
    };
    let mut pkt = InputSnapshotPacket {
        controller_id: 2,
        input_seq: 1,
        ..Default::default()
    };
    let old = offer(u32::MAX - 1, RUMBLE);
    let unplug = offer(u32::MAX, REMOVED);
    let new = offer(1, RUMBLE);
    assert!(pads.snapshot(&pkt, &old));
    assert_eq!(pads.pop_snapshot(true).unwrap().reserved, u32::from(RUMBLE));

    // Lose the removal across wrap and overfill the queue with the new pad.
    for seq in 1..=512 {
        pkt.input_seq = seq;
        pkt.button_flags = seq;
        assert!(pads.snapshot(&pkt, &new));
    }
    assert_eq!(pads.snapshots.len(), 64);
    assert_eq!(pads.pop_snapshot(true), Some(removal(2)));
    let mut last = 0;
    while let Some(event) = pads.pop_snapshot(true) {
        assert_eq!(event.reserved, u32::from(RUMBLE));
        assert!(event.button_flags > last);
        last = event.button_flags;
    }
    assert_eq!(last, 512);
    pkt.button_flags = 0;
    pkt.input_seq += 1;
    assert!(!pads.snapshot(&pkt, &unplug));
    assert!(!pads.snapshot(&pkt, &old));
    assert!(pads.pop_snapshot(true).is_none());

    // An explicit removal queued just before a replacement is sufficient.
    // More generations before the next poll must not retire the newest pad.
    assert!(pads.snapshot(&pkt, &offer(2, REMOVED)));
    assert!(pads.snapshot(&pkt, &offer(3, RUMBLE)));
    assert!(pads.snapshot(&pkt, &offer(4, 0)));
    assert_eq!(pads.pop_snapshot(true), Some(removal(2)));
    assert!(pads.snapshot(&pkt, &offer(5, RUMBLE)));
    assert_eq!(pads.pop_snapshot(true).unwrap().reserved, u32::from(RUMBLE));
    assert!(pads.pop_snapshot(true).is_none());
}
