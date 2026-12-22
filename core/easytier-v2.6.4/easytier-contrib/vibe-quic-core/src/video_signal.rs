//! Readiness notification for synchronous desktop/JNI consumers. Never block a
//! Tokio worker. A pending signal survives the race between pop and wait.
use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct VideoSignal {
    ready: Mutex<bool>,
    event: Condvar,
}

impl VideoSignal {
    pub(crate) fn notify(&self) {
        let mut pending = self.ready.lock().unwrap();
        if !*pending {
            *pending = true;
            self.event.notify_one();
        }
    }

    pub(crate) fn wait(&self, timeout: Duration) -> bool {
        let pending = self.ready.lock().unwrap();
        let (mut signalled, _) = self.event.wait_timeout_while(pending, timeout, |flag| !*flag).unwrap();
        std::mem::take(&mut *signalled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
