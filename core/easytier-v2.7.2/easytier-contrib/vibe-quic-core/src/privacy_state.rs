//! Reports are produced by the host's overlay thread, never inferred from a
//! successful write of NOTICE_SET_PRIVACY_CURTAIN. Separate QUIC streams can
//! deliver a report before StartSessionResponse or after a newer toggle.
use crate::protocol::{
    FRAME_SESSION_CONTROL, NOTICE_HOST_PRIVACY_STATE, SessionControlNotice, write_control_frame,
};
use crate::{ffi_catch, get_server};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy)]
struct Report {
    session: u64,
    revision: u64,
    flags: u8,
}

#[derive(Default)]
struct State {
    current: Report,
    early: Option<Report>,
    wait: DisplayHint,
    mismatch: DisplayHint,
}

#[derive(Default)]
struct DisplayHint {
    revision: u64,
    until: Option<Instant>,
}

impl DisplayHint {
    fn active(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    fn receive(&mut self, session: u64, payload: &[u8], now: Instant) -> bool {
        let Ok(raw) = <&[u8; 17]>::try_from(payload) else { return false };
        let revision = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        if session == 0 || session.to_le_bytes() != raw[..8] || raw[16] > 1 || revision <= self.revision {
            return false;
        }
        let renew = self.active(now);
        self.revision = revision;
        self.until = (raw[16] == 1).then(|| now + Duration::from_secs(3));
        renew && self.until.is_some()
    }
}

#[derive(Default)]
pub(crate) struct ClientPrivacy(Mutex<State>);

impl ClientPrivacy {
    pub(crate) fn bootstrap(&self, locked: bool) {
        let mut state = self.0.lock().unwrap();
        if state.current.session == 0 {
            state.current.flags = u8::from(locked);
        }
    }

    pub(crate) fn begin(&self, session: u64, locked: bool) {
        let mut state = self.0.lock().unwrap();
        if state.current.session != session || session == 0 {
            state.wait = DisplayHint::default();
            state.mismatch = DisplayHint::default();
        }
        state.current = state
            .early
            .take()
            .filter(|r| r.session == session)
            .unwrap_or(Report {
                session,
                revision: 0,
                flags: u8::from(locked),
            });
    }

    pub(crate) fn session(&self) -> u64 {
        self.0.lock().unwrap().current.session
    }

    pub(crate) fn acknowledge(&self, session: u64, revision: u64, locked: bool) -> bool {
        let mut state = self.0.lock().unwrap();
        let cur = &mut state.current;
        if cur.session != session || session == 0 {
            return false;
        }
        if cur.revision > revision {
            return cur.flags & 1 == u8::from(locked);
        }
        // An ACK describes the lock. It cannot confirm that a window is visible.
        cur.revision = revision;
        cur.flags = (cur.flags & !1) | u8::from(locked);
        true
    }

    pub(crate) fn bits(&self) -> u64 {
        self.bits_at(Instant::now())
    }

    fn bits_at(&self, now: Instant) -> u64 {
        let state = self.0.lock().unwrap();
        (u64::from(state.current.flags) << 48)
            | (u64::from(state.wait.active(now)) << 53)
            | (u64::from(state.mismatch.active(now)) << 54)
    }

    // No pre-session hint is trusted. The host renews once a second. If
    // the connection dies, clients return to their normal timeouts.
    // A renewal can request another decoder receipt for a static picture.
    pub(crate) fn receive_display_wait(&self, payload: &[u8], now: Instant) -> bool {
        let mut state = self.0.lock().unwrap();
        let session = state.current.session;
        state.wait.receive(session, payload, now)
    }

    pub(crate) fn receive_display_mismatch(&self, payload: &[u8], now: Instant) {
        let mut state = self.0.lock().unwrap();
        let session = state.current.session;
        state.mismatch.receive(session, payload, now);
    }

    pub(crate) fn receive(&self, payload: &[u8]) {
        let Ok(raw) = <&[u8; 17]>::try_from(payload) else {
            return;
        };
        let session = u64::from_le_bytes(raw[..8].try_into().unwrap());
        let revision = u64::from_le_bytes(raw[8..16].try_into().unwrap());
        if session == 0 || revision == 0 || raw[16] & !7 != 0 {
            return;
        }
        // Packed host display mode: lock @48, unsupported @49 (separate),
        // reported @50, actual overlay visible @51, requested @52.
        let flags = (raw[16] & 1) | 4 | ((raw[16] & 6) << 2);
        let report = Report {
            session,
            revision,
            flags,
        };
        let mut state = self.0.lock().unwrap();
        if revision <= state.current.revision {
            return;
        }
        if session == state.current.session {
            state.current = report;
        } else if state.early.is_none_or(|r| revision > r.revision) {
            state.early = Some(report);
        }
    }
}

/// Nonblocking publication to the active authorized media session only.
/// `visible` comes from the Win32 overlay, not the controller's preference.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_report_privacy_curtain(
    server: u64,
    session: u64,
    requested: bool,
    visible: bool,
) -> i32 {
    report(
        server,
        session,
        NOTICE_HOST_PRIVACY_STATE,
        (u8::from(visible) << 1) | (u8::from(requested) << 2),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_report_display_wait(server: u64, session: u64, waiting: bool) -> i32 {
    report(
        server,
        session,
        crate::protocol::NOTICE_HOST_DISPLAY_WAIT,
        u8::from(waiting),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_report_display_mismatch(server: u64, session: u64, mismatch: bool) -> i32 {
    report(server, session, crate::protocol::NOTICE_HOST_DISPLAY_MISMATCH, u8::from(mismatch))
}

fn report(server: u64, session: u64, kind: u32, flags: u8) -> i32 {
    static WAIT_REVISION: AtomicU64 = AtomicU64::new(1);
    ffi_catch!(-1, || {
        let Some(srv) = get_server(server) else {
            return -1;
        };
        let state = &srv.state;
        let Some(client) = state.streaming_client() else {
            return -1;
        };
        if session == 0
            || client.media_session_id.load(Ordering::Acquire) != session
            || (kind == NOTICE_HOST_PRIVACY_STATE
                && !state.bootstrap.read().unwrap().capabilities.virtual_display_capable)
        {
            return -1;
        }
        let (revision, flags) = if kind == NOTICE_HOST_PRIVACY_STATE {
            let rev = state.privacy_revision.fetch_add(1, Ordering::AcqRel) + 1;
            (rev, flags | u8::from(state.privacy_screen_locked.load(Ordering::Acquire)))
        } else {
            (WAIT_REVISION.fetch_add(1, Ordering::Relaxed), flags)
        };
        let mut payload = Vec::with_capacity(17);
        payload.extend_from_slice(&session.to_le_bytes());
        payload.extend_from_slice(&revision.to_le_bytes());
        payload.push(flags);
        let notice = SessionControlNotice {
            kind,
            extra_payload: payload,
            ..Default::default()
        };
        let state = state.clone();
        crate::vibe_runtime().spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let Ok((mut send, _)) = client.conn.open_bi().await else {
                    return;
                };
                if !state.streaming_client().is_some_and(|c| {
                    std::sync::Arc::ptr_eq(&c, &client)
                        && c.media_session_id.load(Ordering::Acquire) == session
                }) {
                    return;
                }
                if write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice)
                    .await
                    .is_ok()
                {
                    let _ = send.finish();
                }
            })
            .await;
        });
        0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_wait_requires_a_live_session_and_expires_without_renewal() {
        let p = ClientPrivacy::default();
        let start = Instant::now();
        let push = |session: u64, rev: u64, value: u8, seconds| {
            let mut msg = Vec::from(session.to_le_bytes());
            msg.extend_from_slice(&rev.to_le_bytes());
            msg.push(value);
            p.receive_display_wait(&msg, start + Duration::from_secs(seconds))
        };
        assert!(!push(5, 1, 1, 0));
        p.begin(5, true);
        let lock = 1u64 << 48;
        let wait = 1u64 << 53;
        assert_eq!(p.bits_at(start), lock);
        assert!(!push(5, 2, 1, 0));
        assert!(push(5, 3, 1, 2));
        assert!(!push(5, 3, 1, 2));
        assert!(!push(5, 4, 2, 3));
        assert!(!push(4, 5, 1, 3));
        assert_eq!(p.bits_at(start + Duration::from_secs(4)), lock | wait);
        assert_eq!(p.bits_at(start + Duration::from_secs(5)), lock);
        assert!(!push(5, 7, 0, 6));
        assert!(!push(5, 6, 1, 6));
        assert_eq!(p.bits_at(start + Duration::from_secs(6)), lock);
        push(5, 8, 1, 7);
        p.begin(8, false);
        push(5, 9, 1, 8);
        assert_eq!(p.bits_at(start + Duration::from_secs(8)), 0);
    }

    #[test]
    fn size_hint_does_not_change_readiness_or_survive_a_session() {
        let p = ClientPrivacy::default();
        let start = Instant::now();
        let mut msg = Vec::from(17u64.to_le_bytes());
        msg.extend_from_slice(&2u64.to_le_bytes());
        msg.push(1);
        p.begin(17, true);
        p.receive_display_mismatch(&msg, start);
        assert_eq!(p.bits_at(start), (1 << 48) | (1 << 54));
        assert!(!p.receive_display_wait(&msg, start));
        assert_eq!(p.bits_at(start), (1 << 48) | (1 << 53) | (1 << 54));
        msg[8] = 1;
        msg[16] = 0;
        p.receive_display_mismatch(&msg, start);
        assert_ne!(p.bits_at(start) & (1 << 54), 0);
        assert_eq!(p.bits_at(start + Duration::from_secs(3)), 1 << 48);
        p.begin(18, false);
        p.receive_display_mismatch(&msg, start);
        assert_eq!(p.bits_at(start), 0);
    }

    #[test]
    fn curtain_reports_require_a_matching_session_and_increasing_revision() {
        let p = ClientPrivacy::default();
        let push = |session: u64, rev: u64, flags| {
            let mut msg = Vec::from(session.to_le_bytes());
            msg.extend_from_slice(&rev.to_le_bytes());
            msg.push(flags);
            p.receive(&msg);
        };
        push(5, 1, 5); // requested, not yet visible
        assert_eq!(p.bits(), 0);
        p.begin(5, true);
        assert_eq!(p.bits() >> 48, 0b10101);
        push(5, 3, 7);
        push(5, 2, 0);
        push(5, 4, 8);
        assert_eq!(p.bits() >> 48, 0b11101);
        assert!(!p.acknowledge(5, 2, false));
        assert!(p.acknowledge(5, 4, false));
        push(5, 3, 7);
        assert_eq!(p.bits() >> 48, 0b11100);
        p.begin(9, false);
        push(5, 5, 7);
        assert_eq!(p.bits(), 0);
        assert!(!p.acknowledge(5, 6, true));
        push(9, 6, 0);
        assert_eq!(p.bits(), 1 << 50);
    }
}
