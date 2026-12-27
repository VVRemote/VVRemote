//! Local workbench status for a controller-initiated LAN pairing. A submission
//! belongs to one live wait. It never arms a PIN for the next connection.
use std::ffi::c_char;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use tokio::sync::oneshot;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Waiting,
    Verifying,
    Paired,
    Failed,
    Cancelled,
    Expired,
}

#[derive(Default)]
struct Status {
    id: u64,
    phase: Phase,
    submit: Option<oneshot::Sender<String>>,
}

#[derive(Default)]
pub(crate) struct HostPin(Mutex<Status>);

pub(crate) struct Attempt<'a> {
    host: &'a HostPin,
    id: u64,
}

pub(crate) fn next_attempt_id() -> u64 {
    static SEQ: LazyLock<AtomicU64> = LazyLock::new(|| {
        let micros = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        AtomicU64::new(micros.max(1))
    });
    SEQ.fetch_add(1, Ordering::Relaxed)
}

impl HostPin {
    pub(crate) fn begin(&self) -> Result<(Attempt<'_>, oneshot::Receiver<String>), String> {
        let mut slot = self.0.lock().map_err(|_| "PIN status unavailable")?;
        if matches!(slot.phase, Phase::Waiting | Phase::Verifying) {
            return Err("another pairing in progress".into());
        }
        let id = next_attempt_id();
        let (send, recv) = oneshot::channel();
        *slot = Status {
            id,
            phase: Phase::Waiting,
            submit: Some(send),
        };
        Ok((Attempt { host: self, id }, recv))
    }

    fn deliver(&self, pin: String) -> i64 {
        let Ok(mut slot) = self.0.lock() else {
            return -1;
        };
        if slot.phase == Phase::Verifying {
            return -2;
        }
        let Some(sender) = slot.submit.take() else {
            return 0;
        };
        if sender.send(pin).is_err() {
            slot.phase = Phase::Cancelled;
            return 0;
        }
        slot.phase = Phase::Verifying;
        slot.id as i64
    }

    fn snapshot(&self) -> u64 {
        self.0.lock().map_or(0, |s| (s.id << 8) | s.phase as u64)
    }
}

impl Attempt<'_> {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    fn set(&self, phase: Phase) {
        if let Ok(mut slot) = self.host.0.lock()
            && slot.id == self.id
        {
            slot.submit = None;
            slot.phase = phase;
        }
    }
    pub(crate) fn verifying(&self) {
        self.set(Phase::Verifying);
    }
    pub(crate) fn paired(&self) {
        self.set(Phase::Paired);
    }
    pub(crate) fn expire(&self) {
        self.set(Phase::Expired);
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.host.0.lock()
            && slot.id == self.id
        {
            slot.submit = None;
            slot.phase = match slot.phase {
                Phase::Waiting => Phase::Cancelled,
                Phase::Verifying => Phase::Failed,
                terminal => terminal,
            };
        }
    }
}

/// High 56 bits: local attempt ID. Low 8 bits: phase. No pairing data.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_controller_pin_status(server: u64) -> u64 {
    crate::ffi_catch!(0, || crate::get_server(server)
        .map_or(0, |s| s.state.host_pin.snapshot()))
}

/// Positive: accepted by this attempt. Zero: no waiting client.
/// -1: unavailable or invalid input. -2: already verifying.
/// # Safety
/// `pin` is a NUL-terminated six-digit string valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_submit_controller_pin(server: u64, pin: *const c_char) -> i64 {
    crate::ffi_catch!(-1, || {
        let Some(server) = crate::get_server(server) else {
            return -1;
        };
        let Some(pin) = crate::cstr_to_string(pin) else {
            return -1;
        };
        if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return -1;
        }
        server.state.host_pin.deliver(pin)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};

    #[test]
    fn late_input_cannot_follow_a_cancelled_or_expired_request() {
        let state = HostPin::default();
        assert_eq!(state.deliver("123456".into()), 0);
        let (cancelled, rx) = state.begin().unwrap();
        drop(rx);
        assert_eq!(state.deliver("123456".into()), 0);
        drop(cancelled);
        assert_eq!(state.snapshot() & 255, Phase::Cancelled as u64);
        let (timed_out, _) = state.begin().unwrap();
        timed_out.expire();
        drop(timed_out);
        assert_eq!(state.snapshot() & 255, Phase::Expired as u64);
        assert_eq!(state.deliver("123456".into()), 0);
        let (request, mut rx) = state.begin().unwrap();
        assert!(rx.try_recv().is_err());
        assert_eq!(state.deliver("123456".into()), request.id as i64);
        assert_eq!(state.deliver("123456".into()), -2);
        drop(request);
        assert_eq!(state.snapshot() & 255, Phase::Failed as u64);
    }

    #[test]
    fn unavailable_pin_is_reported_as_expired_not_denied() {
        unsafe {
            let host = crate::vibe_identity_generate(c"host".as_ptr(), null_mut());
            let pad = crate::vibe_identity_generate(c"pad".as_ptr(), null_mut());
            let mut port = 0;
            let server =
                crate::vibe_server_start(c"127.0.0.1:0".as_ptr(), host, c"pc".as_ptr(), &mut port);
            assert!(server > 0 && port > 0 && pad > 0);
            let addr = CString::new(format!("127.0.0.1:{port}")).unwrap();
            // A direct request with no active PIN exercises the same rejection
            // as an expired controller wait, without sleeping for 90 seconds.
            let result = crate::vibe_client_pair(
                addr.as_ptr(),
                pad,
                c"pad".as_ptr(),
                c"123456".as_ptr(),
                null_mut(),
            );
            crate::vibe_server_stop(server);
            crate::vibe_identity_destroy(pad);
            crate::vibe_identity_destroy(host);
            assert_eq!(result, crate::ffi::PAIR_EXPIRED);
        }
    }

    #[test]
    fn workbench_tracks_two_verified_attempts_for_the_same_controller() {
        unsafe {
            let host = crate::vibe_identity_generate(c"host".as_ptr(), null_mut());
            let pad = crate::vibe_identity_generate(c"pad".as_ptr(), null_mut());
            let mut port = 0;
            let server =
                crate::vibe_server_start(c"127.0.0.1:0".as_ptr(), host, c"pc".as_ptr(), &mut port);
            assert!(server > 0 && port > 0 && pad > 0);
            let mut last = 0;
            for _ in 0..2 {
                assert_eq!(
                    vibe_server_submit_controller_pin(server, c"123456".as_ptr()),
                    0
                );
                let addr = CString::new(format!("127.0.0.1:{port}")).unwrap();
                let client = std::thread::spawn(move || {
                    crate::vibe_client_pair_on_network(
                        addr.as_ptr(),
                        pad,
                        c"pad".as_ptr(),
                        c"wait:123456".as_ptr(),
                        null_mut(),
                        Some(0),
                    )
                });
                let deadline = Instant::now() + Duration::from_secs(4);
                loop {
                    let status = vibe_server_controller_pin_status(server);
                    if status & 255 == Phase::Waiting as u64 {
                        assert!(status >> 8 > last);
                        last = status >> 8;
                        break;
                    }
                    assert!(Instant::now() < deadline, "waiting request not observed");
                    std::thread::sleep(Duration::from_millis(3));
                }
                assert_eq!(
                    vibe_server_submit_controller_pin(server, c"123456".as_ptr()),
                    last as i64
                );
                assert_eq!(client.join().unwrap(), 0);
                assert_eq!(
                    vibe_server_controller_pin_status(server),
                    (last << 8) | Phase::Paired as u64
                );
            }
            crate::vibe_server_stop(server);
            crate::vibe_identity_destroy(pad);
            crate::vibe_identity_destroy(host);
        }
    }
}
