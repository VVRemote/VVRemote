//! Keep at most two unacknowledged keyframes per track cancellable.
//! Quinn may still hold the bytes after a successful finish().
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use quinn::{SendStream, VarInt};
use tokio::sync::Notify;

use crate::congestion::ActiveUniVideoTailAckGuard;
use crate::dgram_video::ERR_VIDEO_STREAM_SUPERSEDED;

pub(crate) const MAX_KEYFRAMES: usize = 2;

#[derive(Default)]
pub(crate) struct KeyframeWindow(Mutex<VecDeque<Weak<Notify>>>);

impl KeyframeWindow {
    pub(crate) fn pending(&self) -> bool {
        self.0.lock().unwrap().iter().any(|weak| weak.strong_count() != 0)
    }

    pub(crate) fn track(&self, token: &Arc<Notify>) {
        let mut pending = self.0.lock().unwrap();
        pending.retain(|t| t.strong_count() != 0);
        while pending.len() >= MAX_KEYFRAMES {
            if let Some(old) = pending.pop_front().and_then(|t| t.upgrade()) {
                old.notify_one();
            }
        }
        pending.push_back(Arc::downgrade(token));
    }
}

pub(crate) async fn await_ack(
    mut send: SendStream,
    guard: ActiveUniVideoTailAckGuard,
    deadline: tokio::time::Instant,
    cancel: Option<Arc<Notify>>,
    resets: Arc<AtomicU32>,
) {
    let Some(cancel) = cancel else {
        let _ = tokio::time::timeout_at(deadline, send.stopped()).await;
        return;
    };
    let wait = async {
        tokio::select! {
            biased;
            _ = cancel.notified() => {
                if send.reset(VarInt::from_u32(ERR_VIDEO_STREAM_SUPERSEDED)).is_ok() {
                    resets.fetch_add(1,Ordering::Relaxed);
                }
            }
            _ = send.stopped() => {}
        }
    };
    tokio::pin!(wait);
    let expired = tokio::time::timeout_at(deadline, &mut wait).await.is_err();
    // Never prolong the temporary congestion-window grant. Until the peer
    // ACKs or closes, keep only the bounded cancellation token and stream.
    drop(guard);
    if expired {
        wait.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn newest_two_survive_and_acknowledged_streams_do_not_occupy_slots() {
        let window = KeyframeWindow::default();
        let handles: Vec<_> = (0..64).map(|_| Arc::new(Notify::new())).collect();
        for handle in &handles {
            window.track(handle);
        }
        for old in &handles[..62] {
            tokio::time::timeout(Duration::from_millis(50), old.notified())
                .await
                .unwrap();
        }
        for newest in &handles[62..] {
            assert!(
                tokio::time::timeout(Duration::from_millis(1), newest.notified())
                    .await
                    .is_err()
            );
        }
        let last = handles.last().unwrap().clone();
        drop(handles);
        let extra = Arc::new(Notify::new());
        window.track(&extra);
        assert!(
            tokio::time::timeout(Duration::from_millis(1), last.notified())
                .await
                .is_err()
        );
    }
}
