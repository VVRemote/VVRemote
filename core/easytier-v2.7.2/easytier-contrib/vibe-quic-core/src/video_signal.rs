//! Readiness notification for synchronous desktop/JNI consumers. Never block a
//! Tokio worker. A pending signal survives the race between pop and wait.
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Wake {
    #[default]
    Idle,
    Feedback,
    Media,
}

#[derive(Default)]
pub(crate) struct VideoSignal {
    ready: Mutex<Wake>,
    event: Condvar,
}

impl VideoSignal {
    pub(crate) fn notify(&self) {
        self.signal(Wake::Media);
    }

    // Shared by the media and controller feedback consumers. A motor pulse
    // may be shorter than one idle wait. Never turn it into a video frame
    // or mask a stalled link, and never downgrade a pending media signal.
    pub(crate) fn notify_feedback(&self) {
        self.signal(Wake::Feedback);
    }

    fn signal(&self, reason: Wake) {
        let mut pending = self.ready.lock().unwrap();
        if *pending == Wake::Idle {
            *pending = reason;
            self.event.notify_one();
        } else if reason == Wake::Media {
            *pending = Wake::Media;
        }
    }

    pub(crate) fn wait(&self, timeout: Duration) -> bool {
        self.wait_event(timeout) == Wake::Media
    }

    pub(crate) fn wait_event(&self, timeout: Duration) -> Wake {
        let pending = self.ready.lock().unwrap();
        let (mut signalled, _) = self.event
            .wait_timeout_while(pending, timeout, |flag| *flag == Wake::Idle).unwrap();
        std::mem::take(&mut *signalled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_feedback_wakes_without_fabricating_media_or_overwriting_frames() {
        let signal = VideoSignal::default();
        signal.notify_feedback();
        assert!(!signal.wait(Duration::ZERO));
        signal.notify_feedback();
        signal.notify();
        signal.notify_feedback();
        assert!(signal.wait(Duration::ZERO));
        assert_eq!(signal.wait_event(Duration::ZERO), Wake::Idle);
        std::thread::scope(|s| {
            s.spawn(|| signal.notify_feedback());
            assert_eq!(signal.wait_event(Duration::from_secs(1)), Wake::Feedback);
        });
    }

    #[test]
    fn notification_is_sticky_coalesced_and_wakes_a_waiter() {
        let ready = VideoSignal::default();
        ready.notify();
        ready.notify();
        assert!(ready.wait(Duration::ZERO));
        assert!(!ready.wait(Duration::ZERO));
        std::thread::scope(|s| {
            s.spawn(|| ready.notify());
            assert!(ready.wait(Duration::from_secs(1)));
        });
    }
}
