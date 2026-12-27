//! Bind microphone packets to the media grant, not simply the paired device.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::audio_duplex::{AlignedUplinkMicPacket, AudioUplinkMicHeader};
use crate::protocol::{
    FRAME_SESSION_CONTROL, NOTICE_HOST_MIC_STOPPED, PERM_LAUNCH, PERM_MIC_UPLINK,
    SessionControlNotice, StartSessionResponse, write_control_frame,
};
use crate::server::{ServerClient, VibeServerState};

// Notices on another QUIC stream can precede the StartSession reply.
// Session IDs increase monotonically on this connection.
#[derive(Default)]
pub(crate) struct ClientMic {
    granted: AtomicU64,
    stopped: AtomicU64,
}

impl ClientMic {
    pub(crate) fn begin(&self, session: u64) {
        self.granted.store(session, Ordering::Release);
    }

    pub(crate) fn active(&self) -> bool {
        let active = self.granted.load(Ordering::Acquire);
        active != 0 && active != self.stopped.load(Ordering::Acquire)
    }

    pub(crate) fn receive_stop(&self, payload: &[u8]) {
        if let Ok(bytes) = <[u8; 8]>::try_from(payload) {
            self.stopped
                .fetch_max(u64::from_le_bytes(bytes), Ordering::AcqRel);
        }
    }
}

#[derive(Default)]
pub(crate) struct MicProbe {
    pub(crate) callback: Mutex<Option<extern "C" fn() -> u8>>,
    serial: Arc<tokio::sync::Mutex<()>>,
}

impl MicProbe {
    // A cable may have disappeared since startup. Probe once per authorized
    // request, off the network thread. Never queue overlapping device opens.
    pub(crate) async fn available(&self, state: &VibeServerState) -> bool {
        let callback = *self.callback.lock().unwrap();
        let Some(probe) = callback else { return true };
        if !state
            .bootstrap
            .read()
            .unwrap()
            .capabilities
            .media_catalog
            .as_ref()
            .and_then(|cat| cat.audio.as_ref())
            .is_some_and(|audio| audio.uplink_mic.is_some())
        {
            return false;
        }
        let Ok(permit) = self.serial.clone().try_lock_owned() else {
            return false;
        };
        let check = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            probe() == 1
        });
        match tokio::time::timeout(Duration::from_millis(800), check).await {
            Ok(Ok(true)) => true,
            Ok(Ok(false)) => {
                let mut boot = state.bootstrap.write().unwrap();
                if let Some(audio) = boot
                    .capabilities
                    .media_catalog
                    .as_mut()
                    .and_then(|c| c.audio.as_mut())
                {
                    audio.uplink_mic = None;
                }
                false
            }
            _ => false,
        }
    }
}

impl ServerClient {
    pub(crate) fn stop_mic(&self) {
        let session = self.mic_session_id.swap(0, Ordering::AcqRel);
        if session == 0 || self.conn.close_reason().is_some() {
            return;
        }
        let conn = self.conn.clone();
        crate::vibe_runtime().spawn(async move {
            let notice = SessionControlNotice {
                kind: NOTICE_HOST_MIC_STOPPED,
                extra_payload: session.to_le_bytes().to_vec(),
                ..Default::default()
            };
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let Ok((mut send, _)) = conn.open_bi().await else {
                    return;
                };
                if write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice)
                    .await
                    .is_ok()
                {
                    let _ = send.finish();
                }
            })
            .await;
        });
    }

    // The caller holds the connection owner lock and has not published this
    // media session yet. Keep lock order owner -> queue -> AEC throughout.
    pub(crate) fn publish_media_session(
        &self,
        state: &VibeServerState,
        response: &mut StartSessionResponse,
    ) {
        let mut queue = state.recent_uplink_mic.lock().unwrap();
        queue.clear();
        *state.aec_aligner.lock().unwrap() = Default::default();
        self.mic_session_id.store(0, Ordering::Release);
        // Keep the probe snapshot valid through media publication. A settings
        // change will either be seen here or revoke the just-published grant.
        let bootstrap = state.bootstrap.read().unwrap();
        self.media_session_id
            .store(response.session_id, Ordering::Release);
        let Some(audio) = response
            .negotiated_audio
            .as_mut()
            .filter(|a| a.uplink_mic_active)
        else {
            return;
        };
        let capable = bootstrap
            .capabilities
            .media_catalog
            .as_ref()
            .and_then(|cat| cat.audio.as_ref())
            .and_then(|a| a.uplink_mic.as_ref())
            .is_some_and(|mic| {
                mic.supported_sample_rates_hz
                    .contains(&audio.uplink_sample_rate_hz)
            });
        if capable && self.permissions(state) & PERM_MIC_UPLINK != 0 {
            self.mic_session_id
                .store(response.session_id, Ordering::Release);
        } else {
            audio.uplink_mic_active = false;
            audio.uplink_sample_rate_hz = 0;
            audio.client_hw_aec_active = false;
            audio.host_software_aec_active = false;
        }
    }

    fn live_mic_session(&self, state: &VibeServerState) -> u64 {
        let id = self.mic_session_id.load(Ordering::Acquire);
        let required = PERM_LAUNCH | PERM_MIC_UPLINK;
        if id != 0
            && id == self.media_session_id.load(Ordering::Acquire)
            && self.conn.close_reason().is_none()
            && self.permissions(state) & required == required
        {
            id
        } else {
            0
        }
    }
}

impl VibeServerState {
    pub(crate) fn mic_device_lost(&self, session: u64) -> bool {
        let active = self.active_connection.read().unwrap();
        let Some(owner) = active.as_ref() else {
            return false;
        };
        let mut queue = self.recent_uplink_mic.lock().unwrap();
        if session == 0 || owner.live_mic_session(self) != session {
            return false;
        }
        owner.stop_mic();
        queue.clear();
        let mut bootstrap = self.bootstrap.write().unwrap();
        if let Some(audio) = bootstrap
            .capabilities
            .media_catalog
            .as_mut()
            .and_then(|c| c.audio.as_mut())
        {
            audio.uplink_mic = None;
        }
        true
    }

    pub(crate) fn revoke_mic(&self, key: &[u8; 32]) {
        let active = self.active_connection.read().unwrap();
        if let Some(owner) = active.as_ref().filter(|c| &c.pubkey == key) {
            let mut queue = self.recent_uplink_mic.lock().unwrap();
            owner.stop_mic();
            queue.clear();
        }
    }

    pub(crate) fn live_mic_session(&self) -> u64 {
        self.active_connection
            .read()
            .unwrap()
            .as_ref()
            .map_or(0, |client| client.live_mic_session(self))
    }

    pub(crate) fn mic_queue(
        &self,
        sender: Option<usize>,
    ) -> Option<MutexGuard<'_, VecDeque<AlignedUplinkMicPacket>>> {
        let active = self.active_connection.read().unwrap();
        let owner = active.as_ref()?;
        if sender.is_some_and(|id| id != owner.conn.stable_id()) {
            return None;
        }
        let queue = self.recent_uplink_mic.lock().unwrap();
        (owner.live_mic_session(self) != 0).then_some(queue)
    }

    pub(crate) fn ingest_mic(&self, sender: usize, datagram: bytes::Bytes) {
        let Some((header, data)) = AudioUplinkMicHeader::decode(datagram) else {
            return;
        };
        let Some(mut queue) = self.mic_queue(Some(sender)) else {
            return;
        };
        let mut aligner = self.aec_aligner.lock().unwrap();
        if aligner.accept_mic_sequence(header.mic_seq) {
            if queue.len() >= 64 {
                queue.pop_front();
            }
            queue.push_back(aligner.align_uplink_mic(header, &data));
        }
    }
}
