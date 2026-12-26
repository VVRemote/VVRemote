//! Per-attempt durations, with no peer identifiers, endpoint data or tokens.
use super::mapping::Local;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub const NATIVE: u32 = 1;
pub const EASYTIER: u32 = 2;
pub const EXISTING: u32 = 3;
pub const OVERLAY: u32 = 4;
pub const FAILED: u32 = 5;
pub const CHANGED: u32 = 6;

#[derive(Clone, Copy, PartialEq, prost::Message, serde::Serialize, serde::Deserialize)]
pub struct Startup {
    #[prost(uint32, tag = "1")]
    pub outcome: u32,
    #[prost(uint32, tag = "2")]
    pub race_us: u32,
    #[prost(uint32, optional, tag = "3")]
    pub prepare_us: Option<u32>,
    #[prost(uint32, optional, tag = "4")]
    pub stun_us: Option<u32>,
    #[prost(uint32, optional, tag = "5")]
    pub mapped_rpc_us: Option<u32>,
    #[prost(uint32, optional, tag = "6")]
    pub remote_candidates: Option<u32>,
    #[prost(uint32, optional, tag = "7")]
    pub mapping_source: Option<u32>,
    #[prost(uint32, optional, tag = "8")]
    pub handshake_us: Option<u32>,
    #[prost(bool, tag = "9")]
    pub warmed: bool,
    #[prost(bool, tag = "10")]
    pub network_retry: bool,
}
fn elapsed(t: Instant) -> u32 {
    t.elapsed().as_micros().min(u32::MAX as u128) as u32
}
pub(super) struct Times {
    start: Instant,
    record: Mutex<Startup>,
}
impl Default for Times {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            record: Default::default(),
        }
    }
}
impl Times {
    pub fn mapping(&self, t: Instant, local: &Local) {
        let mut r = self.record.lock().unwrap();
        r.stun_us = Some(elapsed(t));
        r.mapping_source = Some(if local.dedicated {
            1
        } else if local.mapped.is_some() {
            2
        } else {
            0
        });
    }
    pub fn restarted(&mut self) {
        self.record = Mutex::new(Startup {
            network_retry: true,
            ..Default::default()
        });
    }
    pub fn warmed(&self) {
        self.record.lock().unwrap().warmed = true;
    }
    pub fn prepare(&self, t: Instant) {
        self.record.lock().unwrap().prepare_us = Some(elapsed(t))
    }
    pub fn reply(&self, t: Instant, count: usize) {
        let mut r = self.record.lock().unwrap();
        r.mapped_rpc_us = Some(elapsed(t));
        r.remote_candidates = Some(count as u32);
    }
}

#[derive(Default)]
pub(crate) struct Trace {
    race: OnceLock<Startup>,
    handshake: OnceLock<u32>,
}
impl Trace {
    pub(super) fn finish(&self, pipe: &super::Pipe, t: Times, outcome: u32) {
        let mut r = t.record.into_inner().unwrap();
        r.race_us = elapsed(t.start);
        r.outcome = outcome;
        self.race.set(r).ok();
        pipe.record_rendezvous(r);
    }
    pub(crate) fn connected(&self, t: Instant) {
        let _ = self.handshake.set(elapsed(t));
    }
    pub(crate) fn snapshot(&self) -> Option<Startup> {
        let mut r = *self.race.get()?;
        r.handshake_us = self.handshake.get().copied();
        Some(r)
    }
}
