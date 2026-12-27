//! Per-frame receive -> decode -> output timestamps. Codec work is measured
//! against the output PTS, not the input that happened to wake the decoder.
use crate::client::VibeQuicClient;
use crate::protocol::TransportFeedbackPacket;
use crate::reassembler::VideoFrameReassembler;
use crate::video_queue::{QueueLimits, age_us};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "tests_decoded_output.rs"]
mod tests_decoded_output;

pub const DECODED: u8 = 1;
pub const SUBMITTED: u8 = 2;
pub const DISCARDED: u8 = 3;
pub const DISPLAYED: u8 = 4;

#[derive(Clone, Copy, Debug)]
pub(crate) struct PlayFrame {
    pub track: u8,
    pub epoch: u8,
    pub id: u32,
    pub queued: Instant,
    pub pulled: Instant,
    pub decoded: Option<Instant>,
    pub submitted: Option<Instant>,
    pub displayed: Option<Instant>,
    pub discarded: bool,
    pub decode_us: u32,
    pub queue_us: u32,
}

#[derive(Default)]
pub(crate) struct Playback {
    pub(crate) quality: crate::stream_quality::StreamQuality,
    pub frames: VecDeque<PlayFrame>,
    latest: Option<Instant>,
    sent: Option<Instant>,
    avg_us: u32,
    pub submitted: u64,
    pub dropped: u64,
    pub peak_pending: u8,
}

impl Playback {
    pub fn pull(&mut self, track: u8, epoch: u8, id: u32, queued: Instant, pulled: Instant) {
        if track == 0 {
            self.quality.received(epoch, id, queued, pulled);
        }
        if self.frames.len() == 64 {
            if let Some(old) = self.frames.pop_front()
                && !old.discarded
                && old.submitted.is_none()
            {
                self.dropped += 1;
            }
        }
        self.frames.push_back(PlayFrame {
            track,
            epoch,
            id,
            queued,
            pulled,
            decoded: None,
            submitted: None,
            displayed: None,
            discarded: false,
            decode_us: 0,
            queue_us: age_us(pulled, queued),
        });
    }

    fn pressure(&self, now: Instant, ready: usize) -> (u8, u16) {
        let fresh = self
            .latest
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(500));
        let mut decoding = 0usize;
        let mut presenting = 0usize;
        for f in self.frames.iter().rev() {
            if now.saturating_duration_since(f.pulled) > Duration::from_millis(250) {
                break;
            }
            if f.discarded || f.submitted.is_some() {
                continue;
            }
            if f.decoded.is_some() {
                presenting += 1;
            } else {
                decoding += 1;
            }
        }
        // A single current surface is not a backlog.
        let depth = ready + decoding + presenting.saturating_sub(1);
        (
            depth.min(255) as u8,
            if fresh {
                self.avg_us.min(65535) as u16
            } else {
                0
            },
        )
    }

    pub fn stage(
        &mut self,
        track: u8,
        id: u32,
        phase: u8,
        us: u32,
        now: Instant,
    ) -> Option<(PlayFrame, bool)> {
        let index = self
            .frames
            .iter()
            .rposition(|f| f.id == id && f.track == track)?;
        let f = &mut self.frames[index];
        if f.discarded || now < f.pulled {
            return None;
        }
        let mut emit = false;
        match phase {
            DECODED if f.decoded.is_none() => {
                let total = age_us(now, f.pulled);
                f.decode_us = us.min(total);
                if track == 0 {
                    self.quality.decoded(f.epoch, f.decode_us);
                }
                f.queue_us = age_us(now, f.queued).saturating_sub(f.decode_us);
                f.decoded = Some(now);
                if f.decode_us > 0 {
                    self.avg_us = if self.avg_us == 0
                        || self.latest.is_none_or(|prev| {
                            now.saturating_duration_since(prev) > Duration::from_millis(500)
                        }) {
                        f.decode_us
                    } else {
                        ((7 * u64::from(self.avg_us) + u64::from(f.decode_us) + 4) / 8) as u32
                    };
                    self.latest = Some(now);
                }
                if track == 0
                    && self.sent.is_none_or(|t| {
                        now.saturating_duration_since(t) >= Duration::from_millis(40)
                    })
                {
                    self.sent = Some(now);
                    emit = true;
                }
            }
            SUBMITTED if f.decoded.is_some() && f.submitted.is_none() => {
                f.submitted = Some(now);
                self.submitted += 1;
            }
            DISPLAYED if f.submitted.is_some() && f.displayed.is_none() => {
                f.displayed = Some(now);
            }
            DISCARDED if f.submitted.is_none() => {
                f.discarded = true;
                self.dropped += 1;
            }
            _ => return None,
        }
        let result = *f;
        if phase == SUBMITTED {
            // A texture consumer can coalesce already-decoded outputs. Retire
            // only older pictures from this same track and generation.
            for prev in self.frames.iter_mut().take(index).rev() {
                if prev.track != track || prev.epoch != result.epoch {
                    continue;
                }
                if prev.submitted.is_some() {
                    break;
                }
                if !prev.discarded && prev.decoded.is_some() {
                    prev.discarded = true;
                    self.dropped += 1;
                }
            }
        }
        Some((result, emit))
    }
}

impl QueueLimits {
    pub fn pressure(&self, now: Instant) -> (u8, u16) {
        let mut play = self.playback.lock().unwrap();
        let value = play.pressure(now, self.depth.load(Ordering::Acquire));
        play.peak_pending = play.peak_pending.max(value.0);
        value
    }
}

impl VideoFrameReassembler {
    pub(crate) fn pressure(&self, now: Instant) -> (u8, u16) {
        match &self.limits {
            Some(limits) => limits.pressure(now),
            None => (0, self.latest_decode_time_us()),
        }
    }
}

impl VibeQuicClient {
    /// Returns the queue residence before decoding this exact picture. Only
    /// output events drive the 25 Hz maximum feedback. No timer or idle probes.
    pub fn video_stage(&self, track: u8, id: u32, phase: u8, us: u32) -> Option<u32> {
        let now = Instant::now();
        let (frame, emit) = self
            .video_limits
            .playback
            .lock()
            .ok()?
            .stage(track, id, phase, us, now)?;
        if phase == DECODED {
            self.feedback_for_output(frame, now, emit);
        }
        if phase == SUBMITTED {
            self.on_video_submitted(frame);
        }
        Some(frame.queue_us)
    }

    fn feedback_for_output(&self, frame: PlayFrame, now: Instant, periodic: bool) {
        // Serialize with repair / migration / LTR feedback, never hold the
        // playback mutex while acquiring the decoder dependency gate.
        let mut reasm = self.reassembler.lock().unwrap();
        let Some(confirmed) = reasm.track_gates.get_mut(&frame.track)
            .and_then(|g| g.decoded_output(frame.epoch, frame.id)) else {
            return;
        };
        if !periodic || reasm.needs_ltr_repair(frame.track) {
            if confirmed {
                let _ = self.send_ltr_feedback_locked(&reasm, frame.track);
            }
            return;
        }
        let (pending, avg) = reasm.pressure(now);
        let mtu = self
            .connection
            .max_datagram_size()
            .unwrap_or(TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES);
        let cap = crate::net_policy::VspMtuPolicy::compute_feedback_sample_cap(1, mtu).min(12);
        let (received, missing, samples) = self
            .tw_arrival_tracker
            .lock()
            .unwrap()
            .drain_window_snapshot(cap);
        let mut fb = reasm.build_periodic_feedback_with_seq(
            || self.feedback_seq_counter.fetch_add(1, Ordering::AcqRel),
            received, missing, pending, samples,
        );
        fb.avg_decode_time_us = avg;
        let _ = self.connection.send_datagram(fb.encode_bounded(mtu));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_video_stage(
    handle: u64,
    track: u8,
    id: u32,
    phase: u8,
    us: u32,
) -> i64 {
    crate::ffi_catch!(-1, || {
        crate::get_client(handle)
            .and_then(|c| c.video_stage(track, id, phase, us))
            .map_or(-1, i64::from)
    })
}
