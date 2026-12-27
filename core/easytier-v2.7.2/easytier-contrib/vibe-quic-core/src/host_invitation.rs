//! Status for the local workbench. The attempt ID is unrelated to the secret.
use crate::host_pin::{Phase, next_attempt_id};
use crate::server::PairingSecretMeta;
use crate::server_pair::HIGH_ENTROPY_TOKEN_TTL;

#[derive(Default)]
pub(crate) struct HostInvitation {
    id: u64,
    phase: Phase,
    token: Option<String>,
    pub meta: PairingSecretMeta,
}

impl HostInvitation {
    pub fn arm(&mut self, token: String) {
        *self = Self {
            id: next_attempt_id(),
            phase: Phase::Waiting,
            token: Some(token),
            meta: PairingSecretMeta::default(),
        };
    }

    pub fn active(&self) -> bool {
        self.active_at(std::time::Instant::now())
    }

    fn active_at(&self, now: std::time::Instant) -> bool {
        self.token.is_some() && now.duration_since(self.meta.armed_at) < HIGH_ENTROPY_TOKEN_TTL
    }

    pub fn selected(&self) -> Option<(String, u64)> {
        self.token.as_ref().map(|value| (value.clone(), self.id))
    }

    pub fn matches(&self, id: u64) -> bool {
        self.id == id && id != 0
    }

    pub fn finish(&mut self, id: u64, phase: Phase) {
        // An older response may finish after the user has refreshed the QR.
        if self.matches(id) {
            self.token = None;
            self.phase = phase;
        }
    }

    pub fn status(&self) -> u64 {
        self.status_at(std::time::Instant::now())
    }

    fn status_at(&self, now: std::time::Instant) -> u64 {
        let phase = if self.phase == Phase::Waiting && !self.active_at(now) {
            Phase::Expired
        } else {
            self.phase
        };
        (self.id << 8) | phase as u64
    }
}

/// Same packed format as the independent PIN status. Contains no invitation data.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_invitation_status(handle: u64) -> u64 {
    crate::ffi_catch!(0, || crate::get_server(handle).map_or(0, |host| {
        host.state.invitation.read().map_or(0, |slot| slot.status())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    #[test]
    fn repeated_invitation_for_one_device_reports_each_success_without_a_stream() {
        unsafe {
            let host = crate::vibe_identity_generate(c"test-host".as_ptr(), null_mut());
            let client = crate::vibe_identity_generate(c"test-viewer".as_ptr(), null_mut());
            let mut port = 0;
            let server = crate::vibe_server_start(
                c"127.0.0.1:0".as_ptr(),
                host,
                c"test".as_ptr(),
                &mut port,
            );
            assert_ne!(server, 0);
            let mut previous = 0;
            for _ in 0..2 {
                let mut uri = null_mut();
                assert_eq!(
                    crate::ffi::vibe_server_arm_enrollment_uri(server, std::ptr::null(), &mut uri),
                    0
                );
                let id = vibe_server_invitation_status(server) >> 8;
                assert!(id > previous);
                assert_eq!(
                    vibe_server_invitation_status(server) & 255,
                    Phase::Waiting as u64
                );
                assert_eq!(
                    crate::ffi::vibe_client_pair_enrollment_uri(
                        uri,
                        client,
                        c"client".as_ptr(),
                        null_mut()
                    ),
                    0
                );
                crate::vibe_free_string(uri);
                assert_eq!(
                    vibe_server_invitation_status(server),
                    (id << 8) | Phase::Paired as u64
                );
                let live = crate::get_server(server).unwrap();
                assert_eq!(live.authorized_ed25519_count(), 1);
                let key = *live.state.authorized_ed25519.iter().next().unwrap().key();
                let activity = *live.state.device_activity.get(&key).unwrap();
                assert_eq!(activity.pairing_id, id);
                if previous == 0 {
                    assert_eq!(activity.last_access_unix_sec, 0);
                    live.state.note_device_access(key);
                } else {
                    assert!(activity.last_access_unix_sec > 0);
                    live.revoke_ed25519_pubkey(&key);
                    assert!(!live.state.device_activity.contains_key(&key));
                }
                previous = id;
            }
            crate::vibe_server_stop(server);
            crate::vibe_identity_destroy(client);
            crate::vibe_identity_destroy(host);
        }
    }

    #[test]
    fn stale_completion_cannot_clear_a_new_invitation() {
        let mut invitation = HostInvitation::default();
        invitation.arm("first".into());
        let old = invitation.id;
        invitation.arm("new".into());
        invitation.finish(old, Phase::Paired);
        assert!(invitation.active());
        assert_eq!(invitation.status() & 255, Phase::Waiting as u64);
        // A Windows runner can have less uptime than the invitation's TTL.
        let deadline = invitation.meta.armed_at + HIGH_ENTROPY_TOKEN_TTL;
        assert!(invitation.active_at(deadline - std::time::Duration::from_nanos(1_000)));
        assert!(!invitation.active_at(deadline));
        assert_eq!(invitation.status_at(deadline) & 255, Phase::Expired as u64);
    }
}
