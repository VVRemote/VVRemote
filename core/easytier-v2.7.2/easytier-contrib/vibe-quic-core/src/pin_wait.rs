//! A controller PIN wait owns a dedicated FFI identity handle. Dropping that
//! handle cancels only its pending request, including during initial connect.
use dashmap::DashMap;
use std::sync::LazyLock;
use tokio::sync::oneshot;

static WAITS: LazyLock<DashMap<u64, oneshot::Sender<()>>> = LazyLock::new(DashMap::new);

pub(crate) struct Request {
    id: u64,
    stop: oneshot::Receiver<()>,
}

impl Request {
    pub fn start(id: u64) -> Option<Self> {
        let (tx, stop) = oneshot::channel();
        match WAITS.entry(id) {
            dashmap::mapref::entry::Entry::Occupied(_) => return None,
            dashmap::mapref::entry::Entry::Vacant(slot) => {
                slot.insert(tx);
            }
        }
        Some(Self { id, stop })
    }

    pub async fn cancelled(&mut self) {
        let _ = (&mut self.stop).await;
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        WAITS.remove(&self.id);
    }
}

pub(crate) fn cancel(id: u64) {
    if let Some((_, tx)) = WAITS.remove(&id) {
        let _ = tx.send(());
    }
}

#[cfg(test)]
mod tests {
    use crate::ffi::{vibe_client_pair_enrollment_uri, vibe_server_arm_enrollment_uri};
    use crate::{
        SERVERS, vibe_client_pair, vibe_free_string, vibe_identity_destroy, vibe_identity_generate,
        vibe_identity_generate_or_load, vibe_server_start, vibe_server_stop,
    };
    use std::ffi::{CStr, CString};
    use std::ptr::null_mut;
    use std::sync::atomic::Ordering::Acquire;
    use std::time::{Duration, Instant};

    #[test]
    fn cancelling_pin_does_not_block_a_fresh_qr_for_the_same_device() {
        for cancel_first in [true, false] {
            unsafe {
                let mut host_key = null_mut();
                let host = vibe_identity_generate(c"host".as_ptr(), &mut host_key);
                let mut pkcs8 = null_mut();
                let first = vibe_identity_generate_or_load(
                    c"tablet".as_ptr(),
                    std::ptr::null(),
                    null_mut(),
                    &mut pkcs8,
                );
                assert!(!pkcs8.is_null());
                let second = vibe_identity_generate_or_load(
                    c"tablet".as_ptr(),
                    pkcs8,
                    null_mut(),
                    null_mut(),
                );
                vibe_free_string(pkcs8);
                assert!(first != 0 && second != 0 && first != second);
                let mut port = 0;
                let server =
                    vibe_server_start(c"127.0.0.1:0".as_ptr(), host, c"host".as_ptr(), &mut port);
                assert!(server > 0 && port > 0);
                let endpoint = CString::new(format!("127.0.0.1:{port}")).unwrap();
                let wait_address = endpoint.clone();
                let waiting = std::thread::spawn(move || {
                    vibe_client_pair(
                        wait_address.as_ptr(),
                        first,
                        c"device".as_ptr(),
                        c"wait:123456".as_ptr(),
                        null_mut(),
                    )
                });
                let state = SERVERS.get(&server).unwrap().state.clone();
                let deadline = Instant::now() + Duration::from_secs(3);
                while !state.controller_pin_waiting.load(Acquire)
                    || state.pairing_in_flight.load(Acquire)
                {
                    assert!(Instant::now() < deadline, "PIN wait was not admitted");
                    std::thread::sleep(Duration::from_millis(1));
                }
                if cancel_first {
                    vibe_identity_destroy(first);
                }
                let mut uri = null_mut();
                assert_eq!(
                    vibe_server_arm_enrollment_uri(server, endpoint.as_ptr(), &mut uri),
                    0
                );
                let mut paired = null_mut();
                assert_eq!(
                    vibe_client_pair_enrollment_uri(uri, second, c"device".as_ptr(), &mut paired),
                    0
                );
                assert!(!paired.is_null());
                assert_eq!(CStr::from_ptr(paired), CStr::from_ptr(host_key));
                if !cancel_first {
                    vibe_identity_destroy(first);
                }
                let deadline = Instant::now() + Duration::from_secs(3);
                while !waiting.is_finished() || state.controller_pin_waiting.load(Acquire) {
                    assert!(
                        Instant::now() < deadline,
                        "cancel did not release the PIN waiter"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert_eq!(waiting.join().unwrap(), -1);
                assert!(!super::WAITS.contains_key(&first));
                assert_ne!(
                    vibe_client_pair_enrollment_uri(uri, second, c"device".as_ptr(), null_mut()),
                    0
                );
                vibe_free_string(paired);
                vibe_free_string(uri);
                vibe_free_string(host_key);
                vibe_identity_destroy(second);
                vibe_server_stop(server);
                vibe_identity_destroy(host);
            }
        }
    }
}
