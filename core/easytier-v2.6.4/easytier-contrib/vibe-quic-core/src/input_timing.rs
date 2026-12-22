//! Correlate an accepted input with the first subsequent sampled capture.
//! Only an opaque sequence key and elapsed microseconds are reflected. A
//! correlation is not evidence that the application processed that input.
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct InputEcho {
    pub token: u64,
    pub wait_us: u32,
}

pub fn key(touch: bool, track: u8, seq: u32) -> u64 {
    (if touch { 2u64 } else { 1u64 }) << 40 | (u64::from(track) << 32) | u64::from(seq)
}

#[derive(Default)]
pub(crate) struct InputHistory(Mutex<VecDeque<(u64, u64)>>);

impl InputHistory {
    pub fn insert(&self, token: u64, now: u64) {
        let mut inputs = self.0.lock().unwrap();
        if inputs.len() == 64 {
            inputs.pop_front();
        }
        inputs.push_back((token, now));
    }

    pub fn before_capture(&self, track: u8, capture: u64) -> InputEcho {
        let mut inputs = self.0.lock().unwrap();
        let mut out = InputEcho::default();
        inputs.retain(|&(token, accepted)| {
            let Some(wait) = capture.checked_sub(accepted) else {
                return true;
            };
            if wait > 500_000 {
                return false;
            }
            if (token >> 32) as u8 != track {
                return true;
            }
            out = InputEcho {
                token,
                wait_us: wait as u32,
            };
            false
        });
        out
    }

    pub fn elapsed(&self, token: u64, submitted: u64) -> Option<u32> {
        if token == 0 {
            return None;
        }
        let mut inputs = self.0.lock().unwrap();
        let index = inputs.iter().rposition(|&(k, _)| k == token)?;
        let (_, started) = inputs.remove(index)?;
        let delta = submitted.checked_sub(started)?;
        (delta <= 2_000_000).then_some(delta as u32)
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}
