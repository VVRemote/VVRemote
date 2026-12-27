//! A successful finish() only queues bytes in Quinn. A new IDR also
//! supersedes unfinished predictive tails already handed to the transport.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

use quinn::{SendStream, VarInt};
use tokio::sync::Notify;
use tokio::sync::futures::OwnedNotified;

use crate::congestion::ActiveUniVideoTailAckGuard;
use crate::dgram_video::ERR_VIDEO_STREAM_SUPERSEDED;

pub(crate) const MAX_KEYFRAMES: usize = 2;

#[derive(Default)]
pub(crate) struct KeyframeWindow {
    anchors: Mutex<VecDeque<Weak<Notify>>>,
    predictions: Arc<Notify>,
}

impl KeyframeWindow {
    pub(crate) fn pending(&self) -> bool {
        self.anchors
            .lock()
            .unwrap()
            .iter()
            .any(|weak| weak.strong_count() != 0)
    }

    pub(crate) fn track(&self, token: &Arc<Notify>) {
        let mut pending = self.anchors.lock().unwrap();
        pending.retain(|t| t.strong_count() != 0);
        while pending.len() >= MAX_KEYFRAMES {
            if let Some(old) = pending.pop_front().and_then(|t| t.upgrade()) {
                old.notify_one();
            }
        }
        pending.push_back(Arc::downgrade(token));
    }

    pub(crate) fn supersede_predictions(&self) {
        self.predictions.notify_waiters();
    }

    // Called before spawning the ACK task, under the same lock as admission.
    // notify_waiters also covers a future which has not been polled yet.
    pub(crate) fn prediction(&self) -> OwnedNotified {
        self.predictions.clone().notified_owned()
    }
}

pub(crate) async fn await_ack(
    mut send: SendStream,
    guard: ActiveUniVideoTailAckGuard,
    deadline: tokio::time::Instant,
    cancel: OwnedNotified,
    resets: Arc<AtomicU32>,
) {
    let wait = async {
        tokio::select! {
            biased;
            _ = cancel => {
                if send.reset(VarInt::from_u32(ERR_VIDEO_STREAM_SUPERSEDED)).is_ok() {
                    resets.fetch_add(1,Ordering::Relaxed);
                }
            }
            _ = send.stopped() => {}
        }
    };
    tokio::pin!(wait);
    let expired = tokio::time::timeout_at(deadline, &mut wait).await.is_err();
    // Release the temporary congestion window on time. Keep the ability to
    // reset even a long-delayed prediction until ACK, supersession or close.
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
    async fn prediction_cancellation_covers_unpolled_tails_but_not_new_references() {
        let window = KeyframeWindow::default();
        let first = window.prediction();
        let second = window.prediction();
        window.supersede_predictions();
        let next = window.prediction();
        tokio::time::timeout(Duration::from_millis(50), first)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_millis(50), second)
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(1), next)
                .await
                .is_err()
        );
    }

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
