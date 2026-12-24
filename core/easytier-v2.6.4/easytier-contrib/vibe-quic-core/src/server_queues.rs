//! Decoupled `VibeQuicServer` ABR polling, route-cost / path-profile notifications, active
//! client permissions & Ed25519 identity status, privacy curtain events, and inbound event queues.

use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::channels::{
    ClipboardMessage, FileTransferMessage, ImeTextMessage, TouchPenContactFrame,
};
use crate::ffi_types::{VibeCReconfigureEvent, VibeCServerGamepadEvent};
use crate::gcc::{LossRecoveryAction, VibeAbrDecision};
use crate::protocol::{HostPresencePushEvent, InputSnapshotPacket, KeyStateSyncMessage};
use crate::relay_gate::{legacy_hops_indicator, link_class_from_legacy_hops};
use crate::server::VibeQuicServer;
use crate::server_input::VibeCServerInputEvent;
use crate::transport::{PathProfileChanged, TransportLinkClass, VibeHybridUdpSocket};

impl VibeQuicServer {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn hybrid_socket(&self) -> &Arc<VibeHybridUdpSocket> {
        &self.hybrid_socket
    }

    pub fn overlay_addr(&self) -> SocketAddr {
        self.hybrid_socket.overlay_addr()
    }

    pub fn active_max_datagram_size(&self) -> Option<usize> {
        self.state
            .active_connection
            .read()
            .unwrap()
            .as_ref()
            .and_then(|c| c.conn.max_datagram_size())
    }

    /// The host capture loop must stay idle during pairing and bootstrap.
    pub fn active_client_permissions(&self) -> Option<u32> {
        self.state.streaming_client().map(|c| c.permissions(&self.state))
    }

    /// Pops the next queued host privacy curtain event (`Some(1)` = enable curtain, `Some(0)` = dismiss).
    pub fn pop_privacy_curtain_event(&self) -> Option<u8> {
        self.state.privacy_curtain_events.lock().unwrap().pop_front()
    }

    /// Returns `(is_currently_connected, last_seen_client_ed25519_hex, last_disconnect_was_graceful)`.
    pub fn active_client_ed25519_status(&self) -> (bool, Option<String>, bool) {
        if let Some(client) = self.state.streaming_client() {
            return (true, Some(crate::crypto_pair::hex_encode(&client.pubkey)), false);
        }
        let hex_opt = self.state.last_client_ed25519_hex.read().unwrap().clone();
        let graceful = self
            .state
            .last_disconnect_was_graceful
            .load(Ordering::Acquire);
        (false, hex_opt, graceful)
    }

    pub fn notify_path_profile(&self, profile: PathProfileChanged) -> bool {
        let gen_u64 = profile.generation.get();
        loop {
            let prev = self.state.path_generation.load(Ordering::Acquire);
            if gen_u64 <= prev {
                return false;
            }
            if self
                .state
                .path_generation
                .compare_exchange(prev, gen_u64, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }
        let _ = self
            .state
            .relay_breaker
            .update_link_class(profile.link_class);
        let cap = self.state.relay_breaker.effective_bitrate_cap_kbps();
        let decision = {
            let mut gcc = self.state.gcc.lock().unwrap();
            gcc.on_path_changed(cap);
            gcc.current_decision(LossRecoveryAction::None)
        };
        self.state
            .pacing_handle
            .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
        self.state
            .pacing_handle
            .set_pacing_burst_slack_x100(decision.pacing_burst_slack_x100);
        if let Ok(mut abr) = self.state.latest_abr.write() {
            *abr = decision;
        }
        let rtt_hint_us = profile
            .rtt_hint
            .map(|d| d.as_micros() as u32)
            .unwrap_or_else(|| {
                self.state
                    .active_connection
                    .read()
                    .unwrap()
                    .as_ref()
                    .map_or(0, |c| c.conn.rtt().as_micros() as u32)
            });
        self.state.push_path_migrated_notice(
            gen_u64,
            matches!(profile.link_class, TransportLinkClass::MeteredRelay { .. }),
            cap.unwrap_or(0),
            rtt_hint_us,
        );
        true
    }

    pub fn update_peer_route_cost(&self, route_cost: u8) {
        let link_class = link_class_from_legacy_hops(route_cost);
        // The coarse hop indicator has no bandwidth field. Repeating cost 2 must
        // preserve the actual server ceiling supplied by the live overlay.
        if legacy_hops_indicator(self.state.relay_breaker.link_class()) != legacy_hops_indicator(link_class) {
            let next_gen = self.state.path_generation.load(Ordering::Acquire) + 1;
            if let Some(nz) = NonZeroU64::new(next_gen) {
                let _ = self.notify_path_profile(PathProfileChanged {
                    generation: nz,
                    link_class,
                    rtt_hint: None,
                });
            }
        }
    }

    pub fn set_desktop_idle(&self, idle: bool) {
        self.state.pacing_handle.set_desktop_idle(idle);
        self.state.gcc.lock().unwrap().notify_desktop_idle(idle);
    }

    pub fn publish_presence_event(&self, event_kind: u32) {
        let ev = {
            let b = self.state.bootstrap.read().unwrap();
            HostPresencePushEvent {
                sequence: self.state.presence_seq.fetch_add(1, Ordering::Relaxed),
                event_kind,
                running_app_id: b.running_app_id,
                running_app_title: b.running_app_title.clone(),
                active_width: b.active_width,
                active_height: b.active_height,
                active_fps_x100: b.active_fps_x100,
                applist_etag: b.applist_etag.clone(),
            }
        };
        let _ = self.state.presence_tx.send(ev);
    }

    pub fn poll_abr_decision(&self) -> VibeAbrDecision {
        if let Some(conn) = self.state.active_connection.read().unwrap().as_ref() {
            let _ = self.state.sync_migration_path_validation(&conn.conn);
        }
        let mut dec = *self.state.latest_abr.read().unwrap();
        let scavenger_cap = self.state.pacing_handle.effective_encoder_bitrate_kbps();
        dec.recommended_encoder_bitrate_kbps =
            dec.recommended_encoder_bitrate_kbps.min(scavenger_cap);
        dec.pacing_burst_slack_x100 = self.state.pacing_handle.pacing_burst_slack_x100();
        dec.next_ltr_mark_slot = self
            .state
            .gcc
            .lock()
            .unwrap()
            .ltr_tracker
            .choose_next_writable_slot();
        dec
    }

    pub fn poll_abr_decision_for_track(&self, track_id: u8) -> VibeAbrDecision {
        let mut dec = self.poll_abr_decision();
        if track_id == 0 {
            return dec;
        }
        if let Some(entry) = self.state.track_states.get(&track_id) {
            let ts = entry.lock().unwrap();
            dec.recovery_action = ts.latest_recovery_action;
            dec.next_ltr_mark_slot = ts.ltr_tracker.choose_next_writable_slot();
        } else {
            dec.recovery_action = LossRecoveryAction::None;
            dec.next_ltr_mark_slot = 0;
        }
        dec
    }

    pub fn poll_track_recovery_action(&self, track_id: u8) -> LossRecoveryAction {
        self.poll_abr_decision_for_track(track_id).recovery_action
    }

    pub fn client_last_decoded_for_track(&self, track_id: u8) -> Option<u32> {
        if track_id == 0 {
            return self
                .state
                .client_has_decoded_frame
                .load(Ordering::Acquire)
                .then(|| self.state.client_last_decoded_frame_id.load(Ordering::Acquire));
        }
        self.state.track_states.get(&track_id).and_then(|entry| {
            let g = entry.lock().unwrap();
            g.has_decoded_frame.then_some(g.last_decoded_frame_id)
        })
    }

    pub fn acked_ltr_slot_for_track(&self, track_id: u8) -> Option<(u8, u32)> {
        if track_id == 0 {
            return self.state.gcc.lock().unwrap().ltr_tracker.acked_slot();
        }
        self.state
            .track_states
            .get(&track_id)
            .and_then(|e| e.lock().unwrap().ltr_tracker.acked_slot())
    }

    pub fn current_media_epoch(&self) -> u32 {
        self.state.media_epoch.load(Ordering::Acquire)
    }

    pub fn pop_latest_input(&self) -> Option<InputSnapshotPacket> {
        self.state.recent_inputs.lock().unwrap().pop_front()
    }

    pub fn pop_input_event(&self) -> Option<VibeCServerInputEvent> {
        if !self.state.event_queue_mode.swap(true, Ordering::AcqRel) {
            for entry in self.state.track_inputs.iter() {
                let _ = entry.value().lock().unwrap().take_pointer_delta();
            }
        }
        self.state.recent_input_events.lock().unwrap().pop_front()
    }

    pub fn pop_gamepad_event(&self) -> Option<VibeCServerGamepadEvent> {
        self.state.recent_gamepads.lock().unwrap().pop_front()
    }

    pub fn pop_reconfigure_event(&self) -> Option<VibeCReconfigureEvent> {
        self.state.recent_reconfigures.lock().unwrap().pop_front()
    }

    pub fn take_pointer_delta_track(&self, track_id: u8) -> (i32, i32) {
        if self.state.event_queue_mode.load(Ordering::Acquire) {
            return (0, 0);
        }
        self.state
            .track_inputs
            .get(&track_id)
            .map_or((0, 0), |entry| entry.lock().unwrap().take_pointer_delta())
    }

    pub fn latest_pointer_delta(&self) -> (i32, i32) {
        self.take_pointer_delta_track(0)
    }

    pub fn pop_latest_key_sync(&self) -> Option<KeyStateSyncMessage> {
        self.state.recent_key_syncs.lock().unwrap().pop_front()
    }

    pub fn pop_latest_ime(&self) -> Option<ImeTextMessage> {
        self.state.recent_ime.lock().unwrap().pop_front()
    }

    pub fn pop_latest_touch_frame(&self) -> Option<TouchPenContactFrame> {
        self.state.recent_touch.lock().unwrap().pop_front()
    }

    pub fn pop_latest_clipboard(&self) -> Option<ClipboardMessage> {
        self.state.recent_clipboard.lock().unwrap().pop_front()
    }

    pub fn pop_latest_file_msg(&self) -> Option<FileTransferMessage> {
        self.state.recent_files.lock().unwrap().pop_front()
    }
}
