//! Server-side MITM-Immune Pairing & Enrollment URI Management (`vibe-pair/1`, `< 300` lines).
//! `[P1-4]` Differentiated Secret Lifecycle:
//! - Short PIN (`pin.len() < 32`): burned atomically on the **first** `PairConfirm` attempt (success OR failure).
//! - High-entropy enrollment token (`pin.len() >= 32`, e.g. 128-bit `vsp://pair` URI): 5-minute TTL,
//!   `>= 200 ms` failed-attempt cooldown, burned ONLY on **successful** `PairConfirm` (or TTL expiry).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use prost::Message;
use quinn::{Connection, VarInt};

use crate::crypto_pair::{
    DeviceGrant, constant_time_eq_32, derive_exporter_pair_punch_secret, export_pairing_ekm,
    generate_nonce_16,
};
use crate::pake_pair::{
    CpacePakeState, EnrollmentUri, check_pairing_source_policy, is_strict_physical_lan_source,
};
use crate::protocol::{
    FRAME_PAIR_CHALLENGE, FRAME_PAIR_COMPLETE, FRAME_PAIR_CONFIRM, FRAME_PAIR_REQUEST,
    PERM_ALL_DEFAULT, PairChallenge, PairComplete, PairConfirm, PairRequest,
    read_control_frame_raw, write_control_frame,
};
use crate::server::{PairingSecretMeta, VibeQuicServer, VibeServerState};

pub const HIGH_ENTROPY_TOKEN_MIN_CHARS: usize = 32;
pub const HIGH_ENTROPY_TOKEN_TTL: Duration = Duration::from_secs(300);
pub const SHORT_PIN_TTL: Duration = Duration::from_secs(300);
pub const CONTROLLER_PIN_WAIT_TIMEOUT: Duration = Duration::from_secs(90);
pub const HIGH_ENTROPY_FAILED_COOLDOWN: Duration = Duration::from_millis(200);

// finish() only queues the final bytes. Dropping the last connection handle
// straight away could turn a specific rejection into an unrelated link error.
async fn finish_rejection(send: &mut quinn::SendStream, response: &PairComplete) -> Result<(), String> {
    write_control_frame(send, FRAME_PAIR_COMPLETE, response).await?;
    if send.finish().is_ok() {
        let _ = tokio::time::timeout(Duration::from_millis(500), send.stopped()).await;
    }
    Ok(())
}

impl VibeQuicServer {
    pub fn authorize_ed25519_pubkey(&self, pubkey: [u8; 32], permissions_mask: u32) {
        let effective_mask = if permissions_mask == 0 {
            PERM_ALL_DEFAULT
        } else {
            permissions_mask
        };
        self.state.authorized_ed25519.insert(
            pubkey,
            DeviceGrant {
                permissions_mask: effective_mask,
            },
        );
        if (effective_mask & crate::protocol::PERM_INPUT) == 0 {
            self.release_revoked_client_inputs(&pubkey);
        }
        if (effective_mask & crate::protocol::PERM_LAUNCH) == 0 {
            self.end_revoked_stream(&pubkey);
        }
        if let Some(secret) = self.state.identity.derive_static_pair_punch_secret(&pubkey) {
            self.state
                .hybrid_socket
                .register_prflx_paired_secret(pubkey, secret);
        }
    }

    pub fn revoke_ed25519_pubkey(&self, pubkey: &[u8; 32]) {
        self.state.authorized_ed25519.remove(pubkey);
        self.release_revoked_client_inputs(pubkey);
        self.end_revoked_stream(pubkey);
        self.state.hybrid_socket.remove_prflx_paired_secrets(pubkey);
    }

    fn release_revoked_client_inputs(&self, pubkey: &[u8; 32]) {
        let is_active = self
            .state
            .active_connection
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|client| &client.pubkey == pubkey);
        if !is_active {
            return;
        }
        let mut released_tracks = Vec::new();
        for entry in self.state.track_inputs.iter() {
            let track_id = *entry.key();
            entry.value().lock().unwrap().reset();
            released_tracks.push(track_id);
        }
        if released_tracks.is_empty() {
            released_tracks.push(0);
        }
        {
            let mut ev_q = self.state.recent_input_events.lock().unwrap();
            for track_id in &released_tracks {
                ev_q.push(crate::server_input::VibeCServerInputEvent {
                    track_id: *track_id,
                    button_flags: 0,
                    ..Default::default()
                });
            }
        }
        {
            let mut ks = self.state.recent_key_syncs.lock().unwrap();
            if ks.len() >= 32 {
                ks.pop_front();
            }
            ks.push_back(crate::protocol::KeyStateSyncMessage {
                track_id: 0,
                sync_seq: u32::MAX,
                all_keys_up: true,
                modifiers_mask: 0,
                pressed_vk_codes: Vec::new(),
            });
        }
        {
            let mut tq = self.state.recent_touch.lock().unwrap();
            if tq.len() >= 64 {
                tq.pop_front();
            }
            tq.push_back(crate::channels::TouchPenContactFrame {
                track_id: 0,
                frame_seq: u32::MAX,
                client_ts_us: 0,
                contacts: vec![crate::channels::TouchPenContact {
                    pointer_id: 0,
                    phase: crate::channels::VSP_TOUCH_PHASE_CANCEL_ALL,
                    tool_type: crate::channels::VSP_TOUCH_TOOL_FINGER,
                    ..Default::default()
                }],
            });
        }
        let active_controllers: Vec<u8> = {
            let mut gp_seq = self.state.last_gamepad_seq.lock().unwrap();
            let mut ids = Vec::new();
            for (idx, slot) in gp_seq.iter_mut().enumerate() {
                if slot.take().is_some() {
                    ids.push(idx as u8);
                }
            }
            ids
        };
        if !active_controllers.is_empty() {
            let mut gq = self.state.recent_gamepads.lock().unwrap();
            for cid in active_controllers {
                if gq.len() >= 64 {
                    gq.pop_front();
                }
                gq.push_back(crate::ffi_types::VibeCServerGamepadEvent {
                    controller_id: cid,
                    ..Default::default()
                });
            }
        }
    }

    fn end_revoked_stream(&self, pubkey: &[u8; 32]) {
        let active = self.state.active_connection.read().unwrap();
        if let Some(client) = active.as_ref()
            && &client.pubkey == pubkey
            && client.media_session_id.swap(0, Ordering::AcqRel) != 0
        {
            client.conn.close(VarInt::from_u32(403), b"launch-permission-revoked");
        }
    }

    pub fn clear_authorized_ed25519_pubkeys(&self) {
        self.state.authorized_ed25519.clear();
        if let Some(client) = self.state.active_connection.read().unwrap().as_ref() {
            client.media_session_id.store(0, Ordering::Release);
        }
        self.state.hybrid_socket.clear_prflx_paired_secrets();
    }

    pub fn authorized_ed25519_count(&self) -> usize {
        self.state.authorized_ed25519.len()
    }

    fn refresh_prflx_pairing_window(&self) {
        let has_pin = self.state.active_pin.read().is_ok_and(|g| g.is_some());
        let has_tok = self
            .state
            .active_enrollment_token
            .read()
            .is_ok_and(|g| g.is_some());
        self.state
            .hybrid_socket
            .set_prflx_pairing_window_open(has_pin || has_tok);
    }

    pub fn set_pairing_pin(&self, pin: Option<String>) {
        let normalized = pin.and_then(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.len() < HIGH_ENTROPY_TOKEN_MIN_CHARS {
                let compact: String = trimmed
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != '-')
                    .collect();
                (!compact.is_empty()).then_some(compact)
            } else {
                Some(trimmed.to_string())
            }
        });

        match normalized {
            None => {
                if let Ok(mut g) = self.state.active_pin.write() {
                    *g = None;
                }
                if let Ok(mut g) = self.state.active_enrollment_token.write() {
                    *g = None;
                }
            }
            Some(sec) if sec.len() >= HIGH_ENTROPY_TOKEN_MIN_CHARS => {
                if let Ok(mut meta) = self.state.active_token_meta.lock() {
                    *meta = PairingSecretMeta {
                        armed_at: Instant::now(),
                        last_failed_at: None,
                    };
                }
                if let Ok(mut g) = self.state.active_enrollment_token.write() {
                    *g = Some(sec);
                }
            }
            Some(short_pin) => {
                if let Ok(mut meta) = self.state.active_pin_meta.lock() {
                    *meta = PairingSecretMeta {
                        armed_at: Instant::now(),
                        last_failed_at: None,
                    };
                }
                if let Ok(mut g) = self.state.active_pin.write() {
                    *g = Some(short_pin);
                }
                self.state.pin_armed_notify.notify_waiters();
            }
        }
        self.refresh_prflx_pairing_window();
    }

    /// Deterministic test/admin helper backdating `active_pin_meta` & `active_token_meta` by `age`.
    pub fn backdate_active_pin_armed_at(&self, age: Duration) {
        if let Ok(mut meta) = self.state.active_pin_meta.lock() {
            meta.armed_at = Instant::now().checked_sub(age).unwrap_or(meta.armed_at);
        }
        if let Ok(mut meta) = self.state.active_token_meta.lock() {
            meta.armed_at = Instant::now().checked_sub(age).unwrap_or(meta.armed_at);
        }
    }

    /// Generates a zero-MITM 128-bit one-time `vsp://pair?host=...&fp=<64-hex>&token=<128b>` URI
    /// and automatically arms the one-time token without clobbering any armed short PIN.
    pub fn arm_one_time_enrollment_uri(
        &self,
        host_override: Option<&str>,
    ) -> Result<(EnrollmentUri, String), String> {
        let host_str = match host_override {
            Some(h) if !h.trim().is_empty() => h.trim().to_string(),
            _ => self.local_addr().to_string(),
        };
        let (parsed, uri_str) =
            EnrollmentUri::generate_one_time(&host_str, &self.state.identity.ed25519_pubkey)?;
        self.set_pairing_pin(Some(parsed.secret_token.clone()));
        Ok((parsed, uri_str))
    }

    pub(crate) async fn handle_pairing_session(
        conn: Connection,
        state: Arc<VibeServerState>,
        client_cert_der: Vec<u8>,
        client_ed25519: [u8; 32],
    ) -> Result<(), String> {
        struct PairingFlightGuard<'a>(&'a AtomicBool);
        impl Drop for PairingFlightGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }

        fn acquire<'a>(slot: &'a AtomicBool, conn: &Connection) -> Result<PairingFlightGuard<'a>, String> {
            if slot.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_err() {
                conn.close(VarInt::from_u32(429), b"pairing-busy");
                return Err("another pairing handshake is already in flight".to_string());
            }
            Ok(PairingFlightGuard(slot))
        }
        let mut exchange = acquire(&state.pairing_in_flight, &conn)?;

        let (mut send, mut recv) = conn.accept_bi().await.map_err(|e| e.to_string())?;
        let (ft, raw) = read_control_frame_raw(&mut recv).await?;
        if ft != FRAME_PAIR_REQUEST {
            return Err("expected PairRequest".to_string());
        }
        let req = PairRequest::decode(raw).map_err(|e| e.to_string())?;
        if req.client_nonce.len() != 16 {
            return Err("invalid client_nonce".to_string());
        }

        // Reject controller-initiated short PIN wait requests from non-physical-LAN sources (mesh/WAN anti-spam).
        if req.wait_for_host_pin
            && !state.allow_wan_short_pin.load(Ordering::Relaxed)
            && !is_strict_physical_lan_source(conn.remote_address())
        {
            let fail_resp = PairComplete {
                paired: false,
                server_mac: Vec::new(),
                granted_permissions: 0,
                error_message: "PIN pairing is restricted to physical LAN; use QR or pairing key".to_string(),
            };
            finish_rejection(&mut send, &fail_resp).await?;
            return Err("PIN pairing rejected from non-LAN source".to_string());
        }

        let read_fresh_short_pin = |st: &VibeServerState| -> Option<String> {
            let expired = st
                .active_pin_meta
                .lock()
                .map_or(true, |m| m.armed_at.elapsed() >= SHORT_PIN_TTL);
            if expired {
                if let Ok(mut g) = st.active_pin.write() {
                    *g = None;
                }
                return None;
            }
            st.active_pin.read().ok().and_then(|g| g.clone())
        };

        let mut attempt = None;
        let mut submitted = None;
        if req.wait_for_host_pin && !req.use_enrollment_token && read_fresh_short_pin(&state).is_none() {
            // Waiting for human input must not block a fresh QR invitation.
            // One bounded PIN wait and one active authentication exchange.
            let _waiting = acquire(&state.controller_pin_waiting, &conn)?;
            let (incoming, mut from_ui) = state.host_pin.begin()?;
            drop(exchange);
            let wait_deadline = tokio::time::sleep(CONTROLLER_PIN_WAIT_TIMEOUT);
            tokio::pin!(wait_deadline);
            loop {
                let notified = state.pin_armed_notify.notified();
                if read_fresh_short_pin(&state).is_some() {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = conn.closed() => {
                        return Err("controller cancelled waiting PIN pairing".to_string());
                    }
                    _ = &mut wait_deadline => {
                        incoming.expire();
                        break;
                    }
                    result = &mut from_ui => {
                        submitted = Some(result.map_err(|_| "controller PIN wait ended")?);
                        break;
                    }
                    _ = notified => {
                        if read_fresh_short_pin(&state).is_some() {
                            break;
                        }
                    }
                }
            }
            if submitted.is_some() || read_fresh_short_pin(&state).is_some() {
                incoming.verifying();
                attempt = Some(incoming);
            }
            exchange = acquire(&state.pairing_in_flight, &conn)?;
        }
        let _flight_guard = exchange;

        let from_workbench = submitted.is_some();
        let selected_secret: Option<(String, bool)> = if let Some(pin) = submitted {
            Some((pin, false))
        } else if req.use_enrollment_token {
            state
                .active_enrollment_token
                .read()
                .unwrap()
                .clone()
                .map(|t| (t, true))
                .or_else(|| {
                    read_fresh_short_pin(&state).map(|p| {
                        let is_high = p.len() >= HIGH_ENTROPY_TOKEN_MIN_CHARS;
                        (p, is_high)
                    })
                })
        } else {
            read_fresh_short_pin(&state)
                .map(|p| (p, false))
                .or_else(|| {
                    if req.wait_for_host_pin {
                        None
                    } else {
                        state
                            .active_enrollment_token
                            .read()
                            .unwrap()
                            .clone()
                            .map(|t| (t, true))
                    }
                })
        };

        let Some((pin, used_token_slot)) = selected_secret else {
            let fail_resp = PairComplete {
                paired: false,
                server_mac: Vec::new(),
                granted_permissions: 0,
                error_message: if req.use_enrollment_token {
                    "enrollment-not-active".to_string()
                } else {
                    "被控端尚未输入 PIN 码或配对密钥已过期".to_string()
                },
            };
            finish_rejection(&mut send, &fail_resp).await?;
            return Err("token not armed".to_string());
        };

        let is_high_entropy_token = used_token_slot || pin.len() >= HIGH_ENTROPY_TOKEN_MIN_CHARS;
        if is_high_entropy_token {
            let (expired, in_cooldown) = {
                let meta = state.active_token_meta.lock().unwrap();
                (
                    meta.armed_at.elapsed() >= HIGH_ENTROPY_TOKEN_TTL,
                    meta.last_failed_at
                        .is_some_and(|t| t.elapsed() < HIGH_ENTROPY_FAILED_COOLDOWN),
                )
            };
            if expired {
                if let Ok(mut guard) = state.active_enrollment_token.write() {
                    *guard = None;
                }
                let still_open = state.active_pin.read().is_ok_and(|g| g.is_some());
                state.hybrid_socket.set_prflx_pairing_window_open(still_open);
                let fail_resp = PairComplete {
                    paired: false,
                    server_mac: Vec::new(),
                    granted_permissions: 0,
                    error_message: "Enrollment token expired (5-minute TTL)".to_string(),
                };
                finish_rejection(&mut send, &fail_resp).await?;
                return Err("enrollment token expired".to_string());
            }
            if in_cooldown {
                let fail_resp = PairComplete {
                    paired: false,
                    server_mac: Vec::new(),
                    granted_permissions: 0,
                    error_message: "Enrollment token retry cooldown active (200 ms)".to_string(),
                };
                finish_rejection(&mut send, &fail_resp).await?;
                return Err("enrollment token retry cooldown".to_string());
            }
        }

        if let Err(policy_err) = check_pairing_source_policy(
            conn.remote_address(),
            &pin,
            state.allow_wan_short_pin.load(Ordering::Relaxed),
        ) {
            let fail_resp = PairComplete {
                paired: false,
                server_mac: Vec::new(),
                granted_permissions: 0,
                error_message: policy_err.to_string(),
            };
            finish_rejection(&mut send, &fail_resp).await?;
            return Err(policy_err.to_string());
        }

        let server_nonce = generate_nonce_16()?;
        let ekm = export_pairing_ekm(&conn, &client_cert_der, &state.identity.cert_der)?;
        let server_pake = CpacePakeState::start(&pin, &ekm, &req.client_nonce, &server_nonce)?;

        let (server_uuid, host_name) = {
            let b = state.bootstrap.read().unwrap();
            (b.server_uuid.clone(), b.host_name.clone())
        };
        let challenge = PairChallenge {
            server_uuid,
            host_name,
            server_nonce: server_nonce.to_vec(),
            server_ed25519_pubkey: state.identity.ed25519_pubkey.to_vec(),
            cpace_public_element: server_pake.public_element.to_vec(),
        };
        write_control_frame(&mut send, FRAME_PAIR_CHALLENGE, &challenge).await?;

        let (ft2, raw2) = read_control_frame_raw(&mut recv).await?;
        if ft2 != FRAME_PAIR_CONFIRM {
            return Err("expected PairConfirm".to_string());
        }
        let confirm = PairConfirm::decode(raw2).map_err(|e| e.to_string())?;

        // `[P1-4]`: Short PINs (`len < 32`) burn atomically on the FIRST `PairConfirm` attempt
        // (success or failure); high-entropy tokens (`len >= 32`) burn ONLY on successful verify!
        if !is_high_entropy_token && !from_workbench
            && let Ok(mut guard) = state.active_pin.write()
        {
            *guard = None;
            let still_open = state
                .active_enrollment_token
                .read()
                .is_ok_and(|g| g.is_some());
            state.hybrid_socket.set_prflx_pairing_window_open(still_open);
        }

        let Ok((expected_client_mac, server_mac)) =
            server_pake.finish(&confirm.cpace_public_element, false)
        else {
            if is_high_entropy_token
                && let Ok(mut meta) = state.active_token_meta.lock()
            {
                meta.last_failed_at = Some(Instant::now());
            }
            let fail_resp = PairComplete {
                paired: false,
                server_mac: Vec::new(),
                granted_permissions: 0,
                error_message: "Invalid CPace Ristretto255 public element".to_string(),
            };
            finish_rejection(&mut send, &fail_resp).await?;
            return Err("invalid CPace element".to_string());
        };

        if !constant_time_eq_32(&confirm.client_mac, &expected_client_mac) {
            if is_high_entropy_token
                && let Ok(mut meta) = state.active_token_meta.lock()
            {
                meta.last_failed_at = Some(Instant::now());
            }
            let err_msg = if is_high_entropy_token {
                "CPace PAKE verification failed (200 ms cooldown applied)".to_string()
            } else {
                "PIN 码不匹配，请重新发起配对".to_string()
            };
            let fail_resp = PairComplete {
                paired: false,
                server_mac: Vec::new(),
                granted_permissions: 0,
                error_message: err_msg,
            };
            finish_rejection(&mut send, &fail_resp).await?;
            return Err("CPace PAKE verification failed".to_string());
        }

        if is_high_entropy_token
            && let Ok(mut guard) = state.active_enrollment_token.write()
        {
            *guard = None;
        }
        let still_open = state.active_pin.read().is_ok_and(|g| g.is_some())
            || state
                .active_enrollment_token
                .read()
                .is_ok_and(|g| g.is_some());
        state.hybrid_socket.set_prflx_pairing_window_open(still_open);

        let perms = if req.requested_permissions == 0 {
            PERM_ALL_DEFAULT
        } else {
            req.requested_permissions & PERM_ALL_DEFAULT
        };
        state.authorized_ed25519.insert(
            client_ed25519,
            DeviceGrant {
                permissions_mask: perms,
            },
        );
        state.hybrid_socket.register_prflx_paired_secret(
            client_ed25519,
            derive_exporter_pair_punch_secret(&ekm),
        );
        if let Some(static_sec) = state.identity.derive_static_pair_punch_secret(&client_ed25519) {
            state
                .hybrid_socket
                .register_prflx_paired_secret(client_ed25519, static_sec);
        }
        let ok_resp = PairComplete {
            paired: true,
            server_mac: server_mac.to_vec(),
            granted_permissions: perms,
            error_message: String::new(),
        };
        write_control_frame(&mut send, FRAME_PAIR_COMPLETE, &ok_resp).await?;
        let _ = send.finish();
        if let Some(request) = &attempt {
            request.paired();
        }
        let _ = send.stopped().await;
        Ok(())
    }
}
