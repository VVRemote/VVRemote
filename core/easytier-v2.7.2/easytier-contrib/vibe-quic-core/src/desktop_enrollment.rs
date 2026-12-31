//! A verified desktop enrollment becomes usable only after the host has
//! atomically saved it. Disk I/O stays on the host's side-channel thread.
use std::ffi::{CString, c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::crypto_pair::{DeviceGrant, hex_encode};
use crate::server::VibeServerState;
use crate::{ffi_catch, get_server};

pub(crate) struct Enrollment {
    pub key: [u8; 32],
    pub permissions: u32,
    pub attempt: u64,
    pub revision: u64,
    pub invitation: u64,
    pub route: [u8; 32],
}

impl Enrollment {
    fn commit(self, state: &VibeServerState, permissions_mask: u32) {
        state
            .device_activity
            .entry(self.key)
            .or_default()
            .pairing_id = self.attempt;
        state
            .hybrid_socket
            .register_prflx_paired_secret(self.key, self.route);
        if let Some(secret) = state.identity.derive_static_pair_punch_secret(&self.key) {
            state
                .hybrid_socket
                .register_prflx_paired_secret(self.key, secret);
        }
        state
            .authorized_ed25519
            .insert(self.key, DeviceGrant { permissions_mask });
    }
}

struct Pending {
    enrollment: Enrollment,
    reply: oneshot::Sender<u32>,
}

#[derive(Default)]
pub(crate) struct EnrollmentQueue {
    pending: Mutex<Option<Pending>>,
    revision: AtomicU64,
}

impl EnrollmentQueue {
    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub(crate) fn invalidate(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        drop(self.pending.lock().unwrap().take());
    }
}

pub(crate) async fn submit(
    state: &VibeServerState,
    conn: &quinn::Connection,
    enrollment: Enrollment,
) -> u32 {
    if enrollment.permissions == 0 {
        return 0;
    }
    let Some(queue) = &state.enrollment else {
        let granted = enrollment.permissions;
        enrollment.commit(state, granted);
        return granted;
    };
    let (reply, mut rx) = oneshot::channel();
    {
        let Ok(mut guard) = queue.pending.lock() else {
            return 0;
        };
        if enrollment.revision != queue.revision()
            || guard.as_ref().is_some_and(|p| !p.reply.is_closed())
        {
            return 0;
        }
        *guard = Some(Pending { enrollment, reply });
    }
    // PairingFlightGuard serializes these exchanges. Cancel an unclaimed
    // request on disconnect/timeout. Once the disk write starts, its result
    // must win over the timeout so there cannot be a late, unreported grant.
    tokio::select! {
        biased;
        result = &mut rx => return result.unwrap_or(0),
        _ = conn.closed() => {},
        _ = tokio::time::sleep(Duration::from_secs(3)) => {},
    }
    if queue.pending.lock().unwrap().take().is_some() {
        return 0;
    }
    rx.await.unwrap_or(0)
}

type Save = unsafe extern "C" fn(*mut c_void, *const c_char, u32, u64) -> u32;

/// # Safety
/// The callback and context are borrowed only for this invocation. The host
/// serializes the entire call with revoke, permission changes and shutdown.
/// Return the saved subset of the request, or zero on failure. Never unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pump_enrollment(
    handle: u64,
    context: *mut c_void,
    save: Option<Save>,
) -> i32 {
    ffi_catch!(-1, || {
        let (Some(server), Some(save)) = (get_server(handle), save) else {
            return -1;
        };
        let state = &server.state;
        if !state.pairing_in_flight.load(Ordering::Acquire) {
            return 0;
        }
        let Some(queue) = &state.enrollment else {
            return 0;
        };
        let Some(Pending { enrollment, reply }) = queue.pending.lock().unwrap().take() else {
            return 0;
        };
        if context.is_null()
            || enrollment.revision != queue.revision()
            || reply.is_closed()
            || state.updating_until_us.load(Ordering::Acquire)
                > state.boot_mono.elapsed().as_micros() as u64
            || (enrollment.invitation != 0
                && !state
                    .invitation
                    .read()
                    .is_ok_and(|slot| slot.matches(enrollment.invitation) && slot.active()))
        {
            return -1;
        }
        let key = CString::new(hex_encode(&enrollment.key)).unwrap();
        let mask = unsafe {
            save(
                context,
                key.as_ptr(),
                enrollment.permissions,
                enrollment.attempt,
            )
        };
        if mask == 0 || mask & !enrollment.permissions != 0 {
            return -1;
        }
        enrollment.commit(state, mask);
        let _ = reply.send(mask);
        1
    })
}
