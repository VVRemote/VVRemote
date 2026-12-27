//! Reports are produced by the host's overlay thread, never inferred from a
//! successful write of NOTICE_SET_PRIVACY_CURTAIN. Separate QUIC streams can
//! deliver a report before StartSessionResponse or after a newer toggle.
use crate::protocol::{
    FRAME_SESSION_CONTROL, NOTICE_HOST_PRIVACY_STATE, SessionControlNotice, write_control_frame,
};
use crate::{ffi_catch, get_server};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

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
        u64::from(self.0.lock().unwrap().current.flags) << 48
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
            || !state
                .bootstrap
                .read()
                .unwrap()
                .capabilities
                .virtual_display_capable
        {
            return -1;
        }
        let revision = state.privacy_revision.fetch_add(1, Ordering::AcqRel) + 1;
        let locked = state.privacy_screen_locked.load(Ordering::Acquire);
        let mut payload = Vec::with_capacity(17);
        payload.extend_from_slice(&session.to_le_bytes());
        payload.extend_from_slice(&revision.to_le_bytes());
        payload.push(u8::from(locked) | (u8::from(visible) << 1) | (u8::from(requested) << 2));
        let notice = SessionControlNotice {
            kind: NOTICE_HOST_PRIVACY_STATE,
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
