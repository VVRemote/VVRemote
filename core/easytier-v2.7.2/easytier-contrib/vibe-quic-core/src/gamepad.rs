//! Per-slot sensor and feedback state. Only a session-bound host reply can arm
//! sensors. A new controller generation invalidates in-flight replies and rumble.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::ffi_gamepad::{VibeCGamepadMotion, VibeCGamepadRumble};
use crate::protocol::{DGRAM_GAMEPAD_MOTION, DGRAM_GAMEPAD_RUMBLE, InputSnapshotPacket};
use crate::seq_arith::seq_gt_u32;

pub(crate) const REMOVED: u8 = 8;
pub(crate) const RUMBLE: u8 = 1;
pub(crate) const VERSION: u8 = 1;
const MOTION_INTERVAL: Duration = Duration::from_micros(8_000);
const RUMBLE_INTERVAL: Duration = Duration::from_millis(10);

// Session, client generation and host revision must all match. A grant for
// the same physical slot after a pause cannot resurrect buffered samples.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Binding {
    pub session: u64,
    pub generation: u32,
    pub revision: u32,
}

impl Binding {
    pub(crate) fn header(self, tag: u8, id: u8, kind: u8, size: usize) -> BytesMut {
        let mut buf = BytesMut::with_capacity(size);
        buf.put_slice(&[tag, id, kind, 0]);
        buf.put_u64_le(self.session);
        buf.put_u32_le(self.generation);
        buf.put_u32_le(self.revision);
        buf
    }

    fn read(raw: &mut &[u8], tag: u8, size: usize) -> Option<(Self, u8, u8)> {
        if raw.len() != size || raw[0] != tag || raw[1] >= 16 || raw[3] != 0 {
            return None;
        }
        let (id, kind) = (raw[1], raw[2]);
        raw.advance(4);
        let binding = Self {
            session: raw.get_u64_le(),
            generation: raw.get_u32_le(),
            revision: raw.get_u32_le(),
        };
        (binding.session != 0 && binding.generation != 0 && binding.revision != 0)
            .then_some((binding, id, kind))
    }
}

pub(crate) fn next(n: u32) -> u32 {
    n.wrapping_add(1).max(1)
}

#[derive(Default)]
pub(crate) struct Rate {
    due: Option<Instant>,
}

impl Rate {
    // Bound clock jitter without banking time for a burst after idle.
    fn admit(&mut self, now: Instant, interval: Duration) -> bool {
        let due = self.due.unwrap_or(now);
        if due > now + Duration::from_millis(1) {
            return false;
        }
        self.due = Some((due + interval).max(now + interval));
        true
    }

    pub(crate) fn rumble(&mut self, event: VibeCGamepadRumble, now: Instant) -> bool {
        event.duration_ms == 0 || self.admit(now, RUMBLE_INTERVAL)
    }
}

#[derive(Default)]
pub(crate) struct Sensor {
    timestamp: u64,
    rate: Rate,
}

impl Sensor {
    pub(crate) fn admit(&mut self, timestamp: u64, now: Instant) -> bool {
        if timestamp <= self.timestamp
            || (self.timestamp != 0 && timestamp - self.timestamp < 8_000)
            || !self.rate.admit(now, MOTION_INTERVAL)
        {
            return false;
        }
        self.timestamp = timestamp;
        true
    }
}

impl VibeCGamepadMotion {
    pub(crate) fn valid(self) -> bool {
        let limit = match self.kind {
            1 => 200.0, // over ±16 g
            2 => 70.0,  // over ±2,000 degrees/s
            _ => return false,
        };
        self.controller_id < 16
            && self.timestamp_us != 0
            && [self.x, self.y, self.z].iter().all(|v| v.abs() <= limit)
    }

    pub(crate) fn read(mut raw: &[u8]) -> Option<(Binding, Self)> {
        let (key, controller_id, kind) = Binding::read(&mut raw, DGRAM_GAMEPAD_MOTION, 40)?;
        let sample = Self {
            controller_id,
            kind,
            timestamp_us: raw.get_u64_le(),
            x: raw.get_f32_le(),
            y: raw.get_f32_le(),
            z: raw.get_f32_le(),
            reserved: 0,
        };
        sample.valid().then_some((key, sample))
    }

    fn encode(self, binding: Binding) -> Bytes {
        let mut b = binding.header(DGRAM_GAMEPAD_MOTION, self.controller_id, self.kind, 40);
        b.put_u64_le(self.timestamp_us);
        b.put_f32_le(self.x);
        b.put_f32_le(self.y);
        b.put_f32_le(self.z);
        b.freeze()
    }
}

impl VibeCGamepadRumble {
    pub(crate) fn valid(self) -> bool {
        self.controller_id < 16
            && self.duration_ms <= 500
            && ((self.low | self.high == 0) == (self.duration_ms == 0))
    }

    pub(crate) fn encode(self, binding: Binding, seq: u32) -> Bytes {
        let mut b = binding.header(DGRAM_GAMEPAD_RUMBLE, self.controller_id, 0, 30);
        b.put_u32_le(seq);
        b.put_u16_le(self.low);
        b.put_u16_le(self.high);
        b.put_u16_le(self.duration_ms);
        b.freeze()
    }
}

#[derive(Default)]
struct Slot {
    requested: u8,
    allowed: u8,
    binding: Binding,
    sensors: [Sensor; 2],
    last_rumble: u32,
    rumble_rate: Rate,
}

#[derive(Default)]
pub(crate) struct ClientPads {
    session: u64,
    slots: [Slot; 16],
    pending: VecDeque<(Instant, VibeCGamepadRumble)>,
}

impl ClientPads {
    pub(crate) fn begin(&mut self, session: u64) {
        *self = Self {
            session,
            ..Default::default()
        };
    }

    pub(crate) fn configure(&mut self, id: u8, flags: u8) -> i32 {
        if self.session == 0 || id >= 16 || flags > REMOVED {
            return -1;
        }
        let slot = &mut self.slots[id as usize];
        if slot.requested != flags || slot.binding.generation == 0 {
            self.pending.retain(|(_, r)| r.controller_id != id);
            *slot = Slot {
                requested: flags,
                binding: Binding {
                    session: self.session,
                    generation: next(slot.binding.generation),
                    revision: 0,
                },
                ..Default::default()
            };
        }
        0
    }

    pub(crate) fn snapshot(&self, pkt: &InputSnapshotPacket) -> Bytes {
        let slot = &self.slots[pkt.controller_id as usize];
        if slot.binding.generation == 0 {
            return pkt.encode();
        }
        // Preserve the original 48 bytes, including keyboard/pointer isolation.
        let mut b = pkt.encode_buffer(16);
        b.put_slice(&[VERSION, slot.requested, 0, 0]);
        b.put_u64_le(slot.binding.session);
        b.put_u32_le(slot.binding.generation);
        b.freeze()
    }

    pub(crate) fn allowed(&self, id: u8) -> i32 {
        self.slots
            .get(id as usize)
            .map_or(-1, |s| i32::from(s.allowed))
    }

    pub(crate) fn receive_grant(&mut self, mut raw: &[u8]) -> bool {
        let Some((key, id, flags)) = Binding::read(&mut raw, VERSION, 20) else {
            return false;
        };
        let slot = &mut self.slots[id as usize];
        if key.session != self.session
            || key.generation != slot.binding.generation
            || (slot.binding.revision != 0 && !seq_gt_u32(key.revision, slot.binding.revision))
            || flags >= REMOVED
            || flags & !slot.requested != 0
        {
            return false;
        }
        self.pending.retain(|(_, r)| r.controller_id != id);
        if slot.allowed & RUMBLE != 0 && flags & RUMBLE == 0 {
            self.pending.push_back((
                Instant::now(),
                VibeCGamepadRumble {
                    controller_id: id,
                    ..Default::default()
                },
            ));
        }
        slot.allowed = flags;
        slot.binding = key;
        slot.last_rumble = 0;
        slot.rumble_rate = Rate::default();
        slot.sensors = Default::default();
        true
    }

    pub(crate) fn motion(&mut self, sample: VibeCGamepadMotion) -> Option<Bytes> {
        if !sample.valid() {
            return None;
        }
        let slot = &mut self.slots[sample.controller_id as usize];
        if slot.allowed & (1 << sample.kind) == 0
            || !slot.sensors[(sample.kind - 1) as usize].admit(sample.timestamp_us, Instant::now())
        {
            return None;
        }
        Some(sample.encode(slot.binding))
    }

    pub(crate) fn receive_rumble(&mut self, mut raw: &[u8]) -> bool {
        let Some((key, id, 0)) = Binding::read(&mut raw, DGRAM_GAMEPAD_RUMBLE, 30) else {
            return false;
        };
        let slot = &mut self.slots[id as usize];
        let seq = raw.get_u32_le();
        let event = VibeCGamepadRumble {
            low: raw.get_u16_le(),
            high: raw.get_u16_le(),
            duration_ms: raw.get_u16_le(),
            controller_id: id,
            reserved: 0,
        };
        let now = Instant::now();
        if slot.allowed & RUMBLE == 0
            || key != slot.binding
            || !event.valid()
            || seq == 0
            || (slot.last_rumble != 0 && !seq_gt_u32(seq, slot.last_rumble))
            || !slot.rumble_rate.rumble(event, now)
        {
            return false;
        }
        slot.last_rumble = seq;
        self.pending.retain(|(_, r)| r.controller_id != id);
        self.pending.push_back((now, event));
        true
    }

    pub(crate) fn pop(&mut self) -> Option<VibeCGamepadRumble> {
        let (received, mut event) = self.pending.pop_front()?;
        let elapsed_ms = received.elapsed().as_millis().min(500) as u16;
        event.duration_ms = event.duration_ms.saturating_sub(elapsed_ms);
        if event.duration_ms == 0 {
            event = VibeCGamepadRumble {
                controller_id: event.controller_id,
                ..Default::default()
            };
        }
        Some(event)
    }
}
