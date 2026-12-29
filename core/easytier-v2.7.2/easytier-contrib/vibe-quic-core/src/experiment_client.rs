//! Apply changes without recreating the QUIC connection, input or display.
use prost::Message;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::client::VibeQuicClient;
use crate::experiment_control::{Answer, Change};
use crate::performance_options as opt;
use crate::protocol::{
    FRAME_EXPERIMENT_REQUEST, FRAME_EXPERIMENT_RESPONSE, StartSessionRequest, StartSessionResponse,
    VIDEO_FLAG_KEYFRAME, read_control_frame_raw, write_control_frame,
};
use crate::{ffi_block_on, ffi_catch, get_client};

#[derive(Default)]
pub(crate) struct ClientExperiments {
    session: u64,
    serial: u64,
    allowed: u32,
    patches: bool,
}

impl ClientExperiments {
    pub(crate) fn begin(&mut self, req: &StartSessionRequest, resp: &StartSessionResponse) {
        let catalog = req.client_media_catalog.as_ref();
        *self = Self {
            session: if resp.accepted && req.app_id != 0 {
                resp.session_id
            } else {
                0
            },
            serial: 0,
            allowed: opt::LOCAL | opt::offered(catalog),
            patches: catalog.is_some_and(|c| {
                c.extensions.iter().any(|e| {
                    e.namespace_uri == crate::desktop_patch::URI
                        && e.version == 1
                        && e.payload.is_empty()
                })
            }),
        };
    }

    fn accepts(&self, current: u64, requests: u32, answer: &Answer) -> bool {
        let flags = answer.plan as u32 & 255;
        let restart = requests & opt::RESTART != 0;
        let mask = if restart { 255 } else { opt::LIVE };
        let difference = (answer.plan ^ current) & opt::MEDIA_BITS;
        answer.session == self.session
            && answer.serial == self.serial
            && answer.plan != 0
            && opt::valid_capabilities(answer.plan)
            && (answer.plan ^ current) & opt::YUV444 == 0
            && (answer.plan & opt::YUV444 == 0 || !answer.patches)
            && difference >> 16 == 0
            && (1..=3).contains(&((answer.plan >> 8) & 255))
            && (restart || (difference & !u64::from(opt::LIVE)) == 0)
            && (!answer.patches || self.patches)
            && (flags & opt::CENTER == 0 || !answer.patches)
            && (flags & opt::PATCH_MODES == 0 || answer.patches)
            && flags & !self.allowed == 0
            && flags & mask & !requests == 0
            && answer.refresh == (restart || difference != 0)
    }
}

impl VibeQuicClient {
    /// The same lock serializes launch, profile changes and experiment changes.
    /// A dedicated stream keeps a timeout from consuming the next control reply.
    pub async fn apply_experiments(&self, requests: u32) -> Result<u64, String> {
        if !opt::valid_change(requests) {
            return Err("invalid experiment mask".into());
        }
        let mut live = self.experiments.lock().await;
        if live.session == 0 {
            return Err("no active desktop".into());
        }
        let requests = opt::controller_requests(requests, live.allowed);
        let current = self.performance_plan.load(Ordering::Acquire);
        live.serial = live
            .serial
            .checked_add(1)
            .ok_or("experiment sequence exhausted")?;
        let change = Change {
            session: live.session,
            serial: live.serial,
            requests,
        };
        let answer = tokio::time::timeout(Duration::from_millis(2500), async {
            let (mut tx, mut rx) = self.connection.open_bi().await.map_err(|e| e.to_string())?;
            write_control_frame(&mut tx, FRAME_EXPERIMENT_REQUEST, &change).await?;
            let _ = tx.finish();
            let (kind, raw) = read_control_frame_raw(&mut rx).await?;
            if kind != FRAME_EXPERIMENT_RESPONSE {
                return Err("unexpected experiment reply".to_string());
            }
            Answer::decode(raw).map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "experiment change timed out")??;
        if !live.accepts(current, requests, &answer) {
            return Err("experiment change declined".into());
        }
        if answer.refresh {
            // The first IDR can arrive before the RPC response. Keep it and
            // its following deltas, but discard every old-generation frame.
            self.switch_video_epoch(answer.epoch);
            let flags = answer.plan as u32 & 255;
            self.desktop_patches
                .start_with_flags(if answer.patches { live.session } else { 0 }, flags);
            if let Some(window) = &self.hybrid_socket.media_window {
                window.select(!self.via_socks5, answer.patches && flags & opt::MOVES != 0);
            }
        }
        self.performance_plan.store(answer.plan, Ordering::Release);
        Ok(answer.plan)
    }

    fn switch_video_epoch(&self, epoch: u32) {
        let ep = (epoch & 15) as u8;
        // Same order as enqueue_ready_and_broadcast_anchor.
        let mut reasm = self.reassembler.lock().unwrap();
        let mut queue = self.received_reassembled_frames.lock().unwrap();
        let gate = reasm.track_gates.entry(0).or_default();
        if gate.last_media_epoch_low4 != Some(ep) {
            gate.reset_for_new_epoch(ep);
        }
        reasm.buckets.purge_track_except_epoch(0, ep);
        reasm
            .ready_outbox
            .retain(|f| f.track_id != 0 || f.media_epoch_low4 == ep);
        let mut key = false;
        queue.retain(|f| {
            if f.track_id != 0 {
                return true;
            }
            if f.media_epoch_low4 != ep {
                return false;
            }
            key |= f.flags & VIDEO_FLAG_KEYFRAME != 0;
            key
        });
        self.video_limits.depth.store(queue.len(), std::sync::atomic::Ordering::Release);
        *self.video_limits.playback.lock().unwrap() = Default::default();
        drop(queue);
        drop(reasm);
        self.rx_wakeup_notify.notify_one();
    }
}

/// Low 8 bits request experiments. Bit 8 confirms an in-window stream restart.
/// A negative result means that the caller should retain the previous setup.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_apply_experiments(handle: u64, requests: u32) -> i64 {
    ffi_catch!(-1, || {
        let Some(client) = get_client(handle) else {
            return -1;
        };
        ffi_block_on(client.apply_experiments(requests)).map_or(-1, |plan| plan as i64)
    })
}
