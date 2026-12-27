//! Never block an Android focus callback on QUIC flow control or the RPC
//! mutex. One lazy task per input lane, scoped to the client that owns it.
use crate::{
    channels::{
        TouchPenContactFrame, VSP_TOUCH_PHASE_CANCEL_ALL, VSP_TOUCH_PHASE_HOVER,
        VSP_TOUCH_PHASE_MOVE,
    },
    client::VibeQuicClient,
    protocol::{FRAME_INPUT_KEY_SYNC, KeyStateSyncMessage, write_control_frame},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::mpsc;

const MAX_PENDING: usize = 16;
const BUDGET: Duration = Duration::from_millis(225);

#[derive(Default)]
pub(crate) struct InputDispatch {
    releases: Mutex<VecDeque<KeyStateSyncMessage>>,
    touches: Mutex<VecDeque<TouchPenContactFrame>>,
    release_wake: OnceLock<mpsc::Sender<()>>,
    touch_wake: OnceLock<mpsc::Sender<()>>,
}

fn motion(f: &TouchPenContactFrame) -> bool {
    f.contacts
        .iter()
        .all(|c| matches!(c.phase, VSP_TOUCH_PHASE_MOVE | VSP_TOUCH_PHASE_HOVER))
}

fn push_touch(q: &mut VecDeque<TouchPenContactFrame>, mut frame: TouchPenContactFrame) -> bool {
    let cancel = frame
        .contacts
        .iter()
        .any(|c| c.phase == VSP_TOUCH_PHASE_CANCEL_ALL);
    if cancel {
        q.retain(|item| item.track_id != frame.track_id);
    } else if q.len() >= MAX_PENDING {
        if let Some(index) = q.iter().position(motion) {
            q.remove(index);
        } else if motion(&frame) {
            return false;
        } else {
            q.retain(|item| item.track_id != frame.track_id);
            frame.contacts.truncate(1);
            frame.contacts[0].phase = VSP_TOUCH_PHASE_CANCEL_ALL;
        }
    }
    if q.len() >= MAX_PENDING {
        return false;
    }
    q.push_back(frame);
    true
}

impl VibeQuicClient {
    pub(crate) fn enqueue_release(self: &Arc<Self>, msg: KeyStateSyncMessage) -> bool {
        if self.connection.close_reason().is_some() {
            return false;
        }
        self.flush_pointer();
        self.keyboard.release_all();
        if let Some(ring) = self
            .key_edge_rings
            .lock()
            .unwrap()
            .get_mut(&(msg.track_id as u8))
        {
            ring.clear();
        }
        let wake = self
            .input_dispatch
            .release_wake
            .get_or_init(|| self.input_worker(false));
        let mut pending = self.input_dispatch.releases.lock().unwrap();
        if let Some(item) = pending.iter_mut().find(|p| p.track_id == msg.track_id) {
            *item = msg;
            return true;
        }
        if pending.len() >= MAX_PENDING {
            return false;
        }
        pending.push_back(msg);
        drop(pending);
        let _ = wake.try_send(());
        true
    }

    pub fn enqueue_touch(self: &Arc<Self>, frame: TouchPenContactFrame) -> bool {
        if frame.validate().is_err() || self.connection.close_reason().is_some() {
            return false;
        }
        let wake = self
            .input_dispatch
            .touch_wake
            .get_or_init(|| self.input_worker(true));
        if !push_touch(&mut self.input_dispatch.touches.lock().unwrap(), frame) {
            return false;
        }
        let _ = wake.try_send(());
        true
    }

    fn input_worker(self: &Arc<Self>, touch: bool) -> mpsc::Sender<()> {
        let (tx, mut rx) = mpsc::channel(1);
        let weak = Arc::downgrade(self);
        crate::vibe_runtime().spawn(async move {
            while rx.recv().await.is_some() {
                while let Some(owner) = weak.upgrade() {
                    if owner.connection.close_reason().is_some() {
                        return;
                    }
                    if touch {
                        let Some(frame) = owner.input_dispatch.touches.lock().unwrap().pop_front()
                        else {
                            break;
                        };
                        let res =
                            tokio::time::timeout(BUDGET, owner.send_touch_pen_frame(&frame)).await;
                        if !matches!(res, Ok(Ok(()))) {
                            // A partially written frame must not be reused on this stream.
                            owner.persistent_touch_uni.set_stream(None).await;
                            let mut cancel = frame;
                            cancel.contacts.truncate(1);
                            cancel.contacts[0].phase = VSP_TOUCH_PHASE_CANCEL_ALL;
                            let _ =
                                tokio::time::timeout(BUDGET, owner.send_touch_pen_frame(&cancel))
                                    .await;
                            owner.persistent_touch_uni.set_stream(None).await;
                        }
                    } else {
                        let Some(msg) = owner.input_dispatch.releases.lock().unwrap().pop_front()
                        else {
                            break;
                        };
                        // Independent control stream: a deadline never truncates
                        // the session's persistent request/response stream.
                        let write = async {
                            let (mut tx, _rx) = owner.connection.open_bi().await.map_err(|_| ())?;
                            let _ = tx.set_priority(10);
                            write_control_frame(&mut tx, FRAME_INPUT_KEY_SYNC, &msg)
                                .await
                                .map_err(|_| ())?;
                            tx.finish().map_err(|_| ())
                        };
                        let _ = tokio::time::timeout(BUDGET, write).await;
                    }
                }
            }
        });
        tx
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::{TouchPenContact, VSP_TOUCH_PHASE_DOWN};
    fn frame(track_id: u32, phase: u32) -> TouchPenContactFrame {
        TouchPenContactFrame {
            track_id,
            contacts: vec![TouchPenContact {
                phase,
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn cancellation_clears_old_motion_but_keeps_other_tracks() {
        let mut q = VecDeque::new();
        push_touch(&mut q, frame(1, VSP_TOUCH_PHASE_DOWN));
        for _ in 0..100 {
            push_touch(&mut q, frame(0, VSP_TOUCH_PHASE_MOVE));
        }
        assert_eq!(q.len(), MAX_PENDING);
        assert!(push_touch(&mut q, frame(0, VSP_TOUCH_PHASE_CANCEL_ALL)));
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].track_id, 1);
        assert_eq!(q[1].contacts[0].phase, VSP_TOUCH_PHASE_CANCEL_ALL);
    }
}
