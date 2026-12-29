//! Coalesce only adjacent samples of the same cumulative/absolute pointer.
//! First positions, transitions and paced movement go straight to Quinn.
//! A single lazy worker delivers the last sample if motion stops mid-burst.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::client::VibeQuicClient;
use crate::dgram_input::InputSnapshotPacket;
use crate::frame_diagnostics::FrameDiagnostics;
use tokio::sync::mpsc;

#[cfg(test)]
mod tests;

const WINDOW_US: u64 = 1_000;

#[derive(Clone, Copy)]
struct Sample {
    packet: InputSnapshotPacket,
    at: u64,
}

impl Sample {
    fn send(self, conn: &quinn::Connection, timing: &FrameDiagnostics) -> Result<(), String> {
        let pkt = self.packet;
        timing.on_input(false, pkt.track_id, pkt.input_seq, self.at);
        conn.send_datagram(pkt.encode())
            .map_err(|e| format!("send_input_snapshot failed: {e}"))
    }
}

fn same_motion(a: &InputSnapshotPacket, b: &InputSnapshotPacket) -> bool {
    a.is_keyboard_mouse_snapshot()
        && b.is_keyboard_mouse_snapshot()
        && a.track_id == b.track_id
        && a.input_seq.wrapping_add(1) == b.input_seq
        && a.edge_count == 0
        && b.edge_count == 0
        && a.pointer_mode_and_mods == b.pointer_mode_and_mods
        && a.button_flags == b.button_flags
        && (a.rx, a.ry) == (b.rx, b.ry)
}

#[derive(Default)]
struct Window {
    latest: Option<Sample>,
    deadline: u64,
    pending: bool,
}

enum Action {
    Send { preceding: Option<Sample> },
    Wake,
    Merged,
}

impl Window {
    fn offer(&mut self, sample: Sample, key: bool) -> Action {
        let old = self.latest.replace(sample);
        let motion = !key && old.is_some_and(|prev| same_motion(&prev.packet, &sample.packet));
        if motion && sample.at < self.deadline {
            // The new position already includes every prior relative delta.
            // Never extend the deadline when replacing a pending sample.
            if self.pending {
                return Action::Merged;
            }
            self.pending = true;
            return Action::Wake;
        }
        // Preserve the final position *before* a button, wheel, keyboard or
        // mode transition. For continuous movement send only the newest one.
        let preceding = old.filter(|_| self.pending && !motion);
        self.pending = false;
        self.deadline = sample.at + WINDOW_US;
        Action::Send { preceding }
    }

    fn finish(&mut self) -> Option<Sample> {
        let old = std::mem::take(self);
        old.latest.filter(|_| old.pending)
    }
}

#[derive(Default)]
pub(crate) struct PointerDispatch {
    window: Arc<Mutex<Window>>,
    wake: OnceLock<mpsc::Sender<()>>,
}

impl PointerDispatch {
    pub(crate) fn clear(&self) {
        *self.window.lock().unwrap() = Window::default();
    }
}

impl VibeQuicClient {
    pub(crate) fn send_pointer_snapshot(&self, pkt: &InputSnapshotPacket) -> Result<(), String> {
        self.send_pointer_with_key(pkt, None)
    }

    pub(crate) fn send_pointer_with_key(
        &self,
        pkt: &InputSnapshotPacket,
        key: Option<(bool, u16)>,
    ) -> Result<(), String> {
        // Serialize only local non-blocking sends, never a stream write or RPC.
        let mut window = self.pointer.window.lock().unwrap();
        let sample = Sample {
            packet: *pkt,
            at: self.now_mono_us(),
        };
        match window.offer(sample, key.is_some()) {
            Action::Send { preceding } => {
                if let Some(prev) = preceding {
                    let _ = prev.send(&self.connection, &self.timing);
                }
                if let Some((down, vk)) = key
                    && !self.keyboard.send(pkt.track_id, down, vk)
                {
                    window.finish();
                    return Err("keyboard queue unavailable".into());
                }
                let result = if pkt.controller_id < 16 {
                    let raw = self.gamepads.lock().unwrap().snapshot(pkt);
                    self.timing.on_input(false, pkt.track_id, pkt.input_seq, sample.at);
                    self.connection.send_datagram(raw)
                        .map_err(|e| format!("send_input_snapshot failed: {e}"))
                } else {
                    sample.send(&self.connection, &self.timing)
                };
                if result.is_err() {
                    window.finish();
                }
                result
            }
            Action::Wake => {
                let wake = self.pointer.wake.get_or_init(|| self.pointer_worker());
                if self.connection.close_reason().is_some() || wake.is_closed() {
                    window.finish();
                    return Err("pointer transport closed".into());
                }
                let _ = wake.try_send(());
                Ok(())
            }
            Action::Merged => Ok(()),
        }
    }

    pub(crate) fn flush_pointer(&self) {
        let mut window = self.pointer.window.lock().unwrap();
        if let Some(sample) = window.finish() {
            let _ = sample.send(&self.connection, &self.timing);
        }
    }

    fn pointer_worker(&self) -> mpsc::Sender<()> {
        let (tx, mut rx) = mpsc::channel(1);
        let weak = Arc::downgrade(&self.pointer.window);
        let conn = self.connection.clone();
        let timing = self.timing.clone();
        let boot = self.boot_mono;
        crate::vibe_runtime().spawn(async move {
            while rx.recv().await.is_some() {
                loop {
                    let deadline = {
                        let Some(window) = weak.upgrade() else { return };
                        let mut state = window.lock().unwrap();
                        if !state.pending {
                            break;
                        }
                        // An old wake may now refer to a new burst. Check its
                        // own deadline under the same lock as an edge flush.
                        let due = boot + Duration::from_micros(state.deadline);
                        if due <= std::time::Instant::now() {
                            if let Some(sample) = state.finish() {
                                let _ = sample.send(&conn, &timing);
                            }
                            break;
                        }
                        due
                    };
                    tokio::time::sleep_until(deadline.into()).await;
                }
            }
        });
        tx
    }
}
