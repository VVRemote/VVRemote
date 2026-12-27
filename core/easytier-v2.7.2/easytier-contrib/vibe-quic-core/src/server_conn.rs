//! Server QUIC connection loops, `-409` self-loopback anti-avalanche rejection, `SessionTeardownGuard`
//! `stable_id`-isolated active-owner privacy curtain auto-dismiss (`0`), `[P0-2]` dual-gate
//! post-migration unclamp, `[P0-3]` `release_peer_lock` on session disconnect, and `SCReAMv2` pacing.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use quinn::{Connection, VarInt};

use crate::audio_duplex::{AudioUplinkMicHeader, DGRAM_AUDIO_UPLINK_MIC};
use crate::channels::{CHANNEL_CURSOR, write_channel_open_header};
use crate::crypto_pair::{constant_time_eq_32, extract_ed25519_pubkey_from_cert_der};
use crate::ffi_types::VibeCServerGamepadEvent;
use crate::gcc::{BandwidthUsageState, LossRecoveryAction};
use crate::protocol::{
    ALPN_VIBE_PAIR, ALPN_VIBE_STREAM, DGRAM_INPUT_SNAPSHOT, DGRAM_PATH_MIGRATION_PROBE,
    DGRAM_TRANSPORT_FEEDBACK, InputSnapshotPacket, PERM_INPUT, PERM_MIC_UPLINK, QUIC_CLOSE_SELF_LOOPBACK,
    TransportFeedbackPacket,
};
use crate::seq_arith::seq_gt_u32;
use crate::server::{ServerClient, TrackDecoderSyncState, VibeQuicServer, VibeServerState};
use crate::server_input::TrackInputAccumulator;
use crate::transport::decode_stateless_tunnel_ula;

/// Shared per-session teardown tracker guaranteeing that **every** active-session disconnect
/// (graceful `NOTICE_CLIENT_TEARDOWN`, abrupt socket drop, idle timeout, or task abort) emits
/// a fail-safe `0` (`dismiss`) into `privacy_curtain_events`, releases ULA epoch pins, and
/// records `last_disconnect_was_graceful` — while strictly isolating superseded sessions so a
/// delayed `Drop` from an old connection never clobbers a newly reconnected live session!
pub(crate) struct SessionTeardownTracker {
    pub stable_id: usize,
    pub init_remote: SocketAddr,
    pub graceful_teardown_seen: AtomicBool,
}

impl SessionTeardownTracker {
    pub fn new(stable_id: usize, init_remote: SocketAddr) -> Arc<Self> {
        Arc::new(Self {
            stable_id,
            init_remote,
            graceful_teardown_seen: AtomicBool::new(false),
        })
    }

    /// Atomically transitions `state.active_connection` from `Some(c)` (`c.conn.stable_id() == self.stable_id`)
    /// to `None` and tears down active-session state **if and only if** this session is still the
    /// live owner (preventing a superseded old session from wiping a reconnected session's state).
    pub fn teardown_if_active_owner(&self, state: &VibeServerState) -> bool {
        let Ok(mut active) = state.active_connection.write() else {
            return false;
        };
        if active.as_ref().is_none_or(|c| c.conn.stable_id() != self.stable_id) {
            return false;
        }
        if let Some(c) = active.as_ref()
            && c.media_session_id.load(Ordering::Acquire) != 0
        {
            state.note_device_access(c.pubkey);
        }
        *active = None;
        let was_graceful = self.graceful_teardown_seen.load(Ordering::Acquire);
        state
            .last_disconnect_was_graceful
            .store(was_graceful, Ordering::Release);
        state.relay_breaker.reset_session_authorization();
        state.network_debug.detach();
        state.wire_observability_enabled.store(false, Ordering::Release);
        state.hybrid_socket.sample_hops(None);
        state.hybrid_socket.debug_burst.stop();
        if let Some((pid, _)) = decode_stateless_tunnel_ula(self.init_remote) {
            state.hybrid_socket.release_peer_lock(pid);
        }
        if let Ok(rg) = state.last_observed_remote_addr.read()
            && let Some(last_rem) = *rg
            && let Some((pid, _)) = decode_stateless_tunnel_ula(last_rem)
        {
            state.hybrid_socket.release_peer_lock(pid);
        }
        state.push_privacy_curtain_event(0);
        true
    }

    #[inline]
    pub fn mark_graceful_teardown(&self, state: &VibeServerState) {
        self.graceful_teardown_seen.store(true, Ordering::Release);
        let _ = self.teardown_if_active_owner(state);
    }
}

// A crashed controller cannot send TEARDOWN. Only shorten the idle window when
// this session can leave a local screen dark or change its display topology.
// Empty QUIC DATAGRAMs elicit transport ACKs even for a completely still desktop.
// Do not count suspended host time, enqueue pictures, or change migration timers.
async fn watch_display_owner(
    client: Arc<ServerClient>,
    state: Arc<VibeServerState>,
    tracker: Arc<SessionTeardownTracker>,
) {
    let conn = &client.conn;
    let mut acks = conn.stats().frame_rx.acks;
    let mut unanswered = 0u32;
    loop {
        tokio::select! {
            _ = conn.closed() => return,
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
        }
        let display = client.media_session_id.load(Ordering::Acquire) != 0
            && client.display_mode.load(Ordering::Acquire) & 0xff != 0;
        let received = conn.stats().frame_rx.acks;
        if received != acks
            || !(display
                || client.curtain_enabled.load(Ordering::Acquire)
                || state.privacy_screen_locked.load(Ordering::Acquire))
        {
            acks = received;
            unanswered = 0;
            continue;
        }
        let limit = (conn.rtt().as_millis() / 40).clamp(8, 24) as u32;
        if unanswered >= limit {
            if tracker.teardown_if_active_owner(&state) {
                conn.close(VarInt::from_u32(408), b"display-owner-timeout");
            }
            return;
        }
        if conn.send_datagram(bytes::Bytes::new()).is_ok() {
            unanswered += 1;
        } else {
            // Peers without datagram support retain the normal QUIC idle timeout.
            unanswered = 0;
        }
    }
}

struct SessionTeardownGuard {
    conn: Connection,
    state: Arc<VibeServerState>,
    tracker: Arc<SessionTeardownTracker>,
}

impl Drop for SessionTeardownGuard {
    fn drop(&mut self) {
        if matches!(
            self.conn.close_reason(),
            Some(quinn::ConnectionError::ApplicationClosed(ref ac))
                if ac.error_code == VarInt::from_u32(0)
        ) {
            self.tracker
                .graceful_teardown_seen
                .store(true, Ordering::Release);
        }
        let _ = self.tracker.teardown_if_active_owner(&self.state);
    }
}

impl VibeQuicServer {
    pub(crate) async fn handle_connection(conn: Connection, state: Arc<VibeServerState>) {
        let alpn = conn
            .handshake_data()
            .and_then(|hd| hd.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
            .and_then(|hd| hd.protocol)
            .unwrap_or_default();

        let Some(client_cert_der) = extract_peer_cert_der(&conn) else {
            conn.close(VarInt::from_u32(401), b"client-cert-missing");
            return;
        };
        let Some(client_ed25519) = extract_ed25519_pubkey_from_cert_der(&client_cert_der) else {
            conn.close(VarInt::from_u32(401), b"ed25519-key-required");
            return;
        };

        // Fail-closed -409 Self-Loopback Anti-Avalanche Guard (prevents host mirror-capture storm).
        if constant_time_eq_32(&client_ed25519, &state.identity.ed25519_pubkey) {
            conn.close(
                VarInt::from_u32(QUIC_CLOSE_SELF_LOOPBACK),
                b"self-loopback-forbidden",
            );
            return;
        }

        if alpn.as_slice() == ALPN_VIBE_PAIR {
            let _ =
                Self::handle_pairing_session(conn, state, client_cert_der, client_ed25519).await;
            return;
        }
        let status_only = alpn.as_slice() == crate::protocol::ALPN_VIBE_STATUS;
        let clipboard_only = alpn.as_slice() == crate::protocol::ALPN_VIBE_CLIPBOARD;
        let file_only = alpn.as_slice() == crate::protocol::ALPN_VIBE_FILE;
        let terminal_only = alpn.as_slice() == crate::protocol::ALPN_VIBE_TERMINAL;
        if !status_only
            && !clipboard_only
            && !file_only
            && !terminal_only
            && alpn.as_slice() != ALPN_VIBE_STREAM
        {
            conn.close(VarInt::from_u32(403), b"stream-protocol-required");
            return;
        }

        let Some(grant) = state
            .authorized_ed25519
            .get(&client_ed25519)
            .map(|g| *g.value())
        else {
            conn.close(VarInt::from_u32(403), b"unauthorized-ed25519-key");
            return;
        };

        if terminal_only {
            if (grant.permissions_mask & crate::protocol::PERM_TERMINAL) == 0 {
                conn.close(VarInt::from_u32(403), b"terminal-permission-denied");
                return;
            }
            let _ = crate::terminal::serve_terminal_connection(&conn, state, client_ed25519, grant)
                .await;
            conn.close(VarInt::from_u32(0), b"terminal-session-finished");
            return;
        }
        if file_only {
            let _ = crate::file_transfer::serve_file_connection(&conn, state, client_ed25519, grant).await;
            conn.close(VarInt::from_u32(0), b"file-session-finished");
            return;
        }
        if clipboard_only {
            let transfer = crate::clipboard_sync::serve_once(&conn, state, client_ed25519, grant);
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), transfer).await;
            conn.close(VarInt::from_u32(0), b"clipboard-finished");
            return;
        }
        if status_only {
            let read_status = Self::serve_status_once(&conn, &state, client_ed25519, grant);
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), read_status).await;
            conn.close(VarInt::from_u32(0), b"status-finished");
            return;
        }

        let my_stable_id = conn.stable_id();
        let init_remote = conn.remote_address();
        let teardown_tracker = SessionTeardownTracker::new(my_stable_id, init_remote);

        // Atomically supersede any lingering prior session before resetting per-session state.
        let client = Arc::new(ServerClient::new(conn.clone(), client_ed25519, grant));
        let pointer_timing = client.input_timing.clone();
        let touch_timing = client.input_timing.clone();
        let superseded_conn = {
            let mut active = state.active_connection.write().unwrap();
            if state.updating_until_us.load(Ordering::Acquire) > state.boot_mono.elapsed().as_micros() as u64 {
                conn.close(VarInt::from_u32(crate::protocol::QUIC_CLOSE_HOST_UPDATING), b"host-updating");
                return;
            }
            active.replace(client.clone())
        };
        if let Some(prev) = superseded_conn
            && prev.conn.stable_id() != my_stable_id
        {
            prev.conn.close(VarInt::from_u32(0), b"superseded-by-new-session");
        }

        state.event_queue_mode.store(false, Ordering::Release);
        state.track_inputs.clear();
        *state.last_gamepad_seq.lock().unwrap() = [None; 16];
        state.track_states.clear();
        state.client_has_decoded_frame.store(false, Ordering::Release);
        state.client_last_decoded_frame_id.store(0, Ordering::Release);
        state.recent_input_events.lock().unwrap().clear();
        state.recent_gamepads.lock().unwrap().clear();
        state.recent_reconfigures.lock().unwrap().clear();
        state.relay_breaker.reset_session_authorization();
        state.network_debug.detach();
        state.wire_observability_enabled.store(false, Ordering::Release);
        state.hybrid_socket.sample_hops(None);
        state.hybrid_socket.debug_burst.stop();

        let _teardown_guard = SessionTeardownGuard {
            conn: conn.clone(),
            state: state.clone(),
            tracker: teardown_tracker.clone(),
        };

        tokio::spawn(watch_display_owner(
            client.clone(),
            state.clone(),
            teardown_tracker.clone(),
        ));
        {
            tokio::spawn(async move {
                if let Ok(mut uni) = client.conn.open_uni().await
                    && write_channel_open_header(&mut uni, CHANNEL_CURSOR, 0)
                        .await
                        .is_ok()
                {
                    client.cursor.set_stream(Some(uni)).await;
                }
            });
        }
        state.commit_remote_ula_epoch(init_remote, true);
        if let Some(init_link_class) = state.infer_migrated_link_class(init_remote) {
            let _ = state.relay_breaker.update_link_class(init_link_class);
        }
        *state.last_observed_remote_addr.write().unwrap() = Some(init_remote);

        let dgram_conn = conn.clone();
        let dgram_state = state.clone();
        tokio::spawn(async move {
            let mut last_primary_feedback = None;
            while let Ok(dgram) = dgram_conn.read_datagram().await {
                if dgram_conn.close_reason().is_some() {
                    break;
                }
                dgram_state.check_and_handle_remote_addr_migration(&dgram_conn);
                if dgram.is_empty() {
                    continue;
                }
                match dgram[0] {
                    crate::protocol::DGRAM_DESKTOP_PRESENTED => {
                        if let Some(c) = dgram_state.streaming_client() {
                            if c.conn.stable_id() == dgram_conn.stable_id() {
                                c.patches.acknowledge(&dgram);
                            }
                        }
                    }
                    DGRAM_INPUT_SNAPSHOT
                        if (dgram_state.live_permissions(&client_ed25519, grant) & PERM_INPUT)
                            != 0 =>
                    {
                        if let Some(pkt) = InputSnapshotPacket::decode(dgram) {
                            let accum_legacy =
                                !dgram_state.event_queue_mode.load(Ordering::Acquire);
                            let (pointer_accepted, events) = {
                                let entry = dgram_state
                                    .track_inputs
                                    .entry(pkt.track_id)
                                    .or_insert_with(|| Mutex::new(TrackInputAccumulator::new()));
                                let mut acc = entry.lock().unwrap();
                                acc.ingest_snapshot_with_mode(&pkt, accum_legacy)
                            };
                            if !events.is_empty() {
                                let mut ev_q = dgram_state.recent_input_events.lock().unwrap();
                                for ev in events {
                                    ev_q.push(ev);
                                }
                            }
                            let mut gamepad_accepted = false;
                            if pkt.controller_id <= 15 {
                                let cid = pkt.controller_id as usize;
                                let mut gp_seq = dgram_state.last_gamepad_seq.lock().unwrap();
                                if gp_seq[cid].is_none_or(|prev| seq_gt_u32(pkt.input_seq, prev)) {
                                    gp_seq[cid] = Some(pkt.input_seq);
                                    gamepad_accepted = true;
                                }
                            }
                            if gamepad_accepted {
                                let mut gq = dgram_state.recent_gamepads.lock().unwrap();
                                if gq.len() >= 64 {
                                    gq.pop_front();
                                }
                                gq.push_back(VibeCServerGamepadEvent {
                                    button_flags: pkt.button_flags,
                                    lx: pkt.lx,
                                    ly: pkt.ly,
                                    rx: if pkt.has_wheel_rx_ry() { 0 } else { pkt.rx },
                                    ry: if pkt.has_wheel_rx_ry() { 0 } else { pkt.ry },
                                    controller_id: pkt.controller_id,
                                    lt: pkt.lt,
                                    rt: pkt.rt,
                                    track_id: pkt.track_id,
                                    reserved: 0,
                                });
                            }
                            if pointer_accepted || gamepad_accepted {
                                if dgram_state.wire_observability_enabled.load(Ordering::Relaxed) {
                                    pointer_timing.insert(crate::input_timing::key(false, pkt.track_id, pkt.input_seq),
                                        dgram_state.boot_mono.elapsed().as_micros() as u64);
                                }
                                let mut q = dgram_state.recent_inputs.lock().unwrap();
                                if q.len() >= 64 {
                                    q.pop_front();
                                }
                                q.push_back(pkt);
                            }
                        }
                    }
                    DGRAM_TRANSPORT_FEEDBACK => {
                        let migration = dgram_state.pacing_handle.migration_generation();
                        if let Some(fb) = TransportFeedbackPacket::decode(dgram) {
                            // A closed connection may still have buffered datagrams.
                            // Do not repopulate a successor's decoder progress.
                            let owner = dgram_state.active_connection.read().unwrap();
                            if owner.as_ref().is_none_or(|c| c.conn.stable_id() != dgram_conn.stable_id()) {
                                break;
                            }
                            dgram_state.sync_migration_path_validation(&dgram_conn);
                            let (active_slots, cur_vbv, is_congested, is_fresh_post_mig_fb) = {
                                let abr = *dgram_state.latest_abr.read().unwrap();
                                let g = dgram_state.gcc.lock().unwrap();
                                (
                                    g.ltr_tracker.active_slots(),
                                    abr.single_frame_vbv_bytes.max(8_000),
                                    abr.state == BandwidthUsageState::Overusing,
                                    g.is_fresh_post_migration_feedback(fb.feedback_seq),
                                )
                            };
                            if is_fresh_post_mig_fb {
                                dgram_state
                                    .pacing_handle
                                    .note_feedback_for_generation(migration);
                            }
                            let mut primary_block_opt = None;
                            fb.for_each_track_block(|blk| {
                                if blk.track_id == 0 {
                                    if last_primary_feedback.is_some_and(|prev| !seq_gt_u32(fb.feedback_seq, prev)) {
                                        return;
                                    }
                                    last_primary_feedback = Some(fb.feedback_seq);
                                    primary_block_opt = Some(blk);
                                    if blk.has_decoded_frame() {
                                        let was_dec = dgram_state
                                            .client_has_decoded_frame
                                            .load(Ordering::Acquire);
                                        let prev_dec = dgram_state
                                            .client_last_decoded_frame_id
                                            .load(Ordering::Acquire);
                                        if !was_dec
                                            || seq_gt_u32(blk.last_decoded_frame_id, prev_dec)
                                        {
                                            dgram_state
                                                .client_last_decoded_frame_id
                                                .store(blk.last_decoded_frame_id, Ordering::Release);
                                            dgram_state
                                                .client_has_decoded_frame
                                                .store(true, Ordering::Release);
                                        }
                                    }
                                    return;
                                }

                                let entry = dgram_state
                                    .track_states
                                    .entry(blk.track_id)
                                    .or_insert_with(|| {
                                        Mutex::new(TrackDecoderSyncState::new(active_slots))
                                    });
                                let mut ts = entry.lock().unwrap();
                                ts.ltr_tracker.set_active_slots(active_slots);
                                let is_newer_fb = ts
                                    .last_ltr_feedback_seq
                                    .is_none_or(|prev| seq_gt_u32(fb.feedback_seq, prev));
                                if !is_newer_fb {
                                    return;
                                }
                                ts.last_ltr_feedback_seq = Some(fb.feedback_seq);
                                if blk.is_authoritative_ltr_state() {
                                    ts.ltr_tracker.apply_authoritative_client_ltr_state_with_mask(
                                        blk.has_explicit_acked_ltr_flag(),
                                        blk.acked_ltr_slot(),
                                        blk.last_acked_ltr_frame_id,
                                        blk.valid_ltr_slots_low2(),
                                    );
                                } else if blk.has_acked_ltr() {
                                    ts.ltr_tracker.record_client_ltr_ack(
                                        blk.acked_ltr_slot(),
                                        blk.last_acked_ltr_frame_id,
                                    );
                                }
                                if blk.has_decoded_frame()
                                    && (!ts.has_decoded_frame
                                        || seq_gt_u32(
                                            blk.last_decoded_frame_id,
                                            ts.last_decoded_frame_id,
                                        ))
                                {
                                    ts.has_decoded_frame = true;
                                    ts.last_decoded_frame_id = blk.last_decoded_frame_id;
                                }
                                if blk.requests_ltr_repair() {
                                    ts.pending_repair_requested = true;
                                    ts.latest_recovery_action =
                                        ts.ltr_tracker.plan_loss_recovery(cur_vbv, is_congested);
                                } else {
                                    ts.pending_repair_requested = false;
                                    ts.latest_recovery_action = LossRecoveryAction::None;
                                }
                            });
                            let has_conn_gcc_metrics = !fb.samples.is_empty()
                                || fb.received_packets_window != 0
                                || fb.lost_packets_window != 0
                                || fb.decoder_pending_frames >= 3;
                            if primary_block_opt.is_some() || has_conn_gcc_metrics {
                                let mut gcc_fb = fb;
                                if let Some(b0) = primary_block_opt {
                                    gcc_fb.track_id = 0;
                                    gcc_fb.ltr_control_byte = b0.ltr_control_byte;
                                    gcc_fb.avg_decode_time_us = b0.avg_decode_time_us;
                                    gcc_fb.last_acked_ltr_frame_id = b0.last_acked_ltr_frame_id;
                                    gcc_fb.last_decoded_frame_id = b0.last_decoded_frame_id;
                                } else {
                                    gcc_fb.ltr_control_byte = 0;
                                    gcc_fb.last_acked_ltr_frame_id = 0;
                                }
                                let rtt_us = dgram_conn.rtt().as_micros() as u64;
                                let decision = {
                                    let mut gcc = dgram_state.gcc.lock().unwrap();
                                    gcc.set_migration_path_validated(
                                        dgram_state.pacing_handle.is_migration_path_validated(),
                                    );
                                    gcc.on_peer_feedback(&gcc_fb, rtt_us, dgram_state.boot_mono.elapsed().as_micros() as u64)
                                };
                                dgram_state.pacing_handle.update_recommended_kbps(
                                    decision.recommended_encoder_bitrate_kbps,
                                );
                                dgram_state.pacing_handle.set_pacing_burst_slack_x100(
                                    decision.pacing_burst_slack_x100,
                                );
                                drop(owner);
                                dgram_state.publish_peer_feedback(
                                    dgram_conn.stable_id(), decision,
                                    gcc_fb.has_decoded_frame().then_some(gcc_fb.last_decoded_frame_id),
                                );
                            }
                        }
                    }
                    DGRAM_AUDIO_UPLINK_MIC
                        if (dgram_state.live_permissions(&client_ed25519, grant)
                            & PERM_MIC_UPLINK)
                            != 0 =>
                    {
                        if let Some((mic_hdr, opus_bytes)) = AudioUplinkMicHeader::decode(dgram) {
                            let aligned_opt = {
                                let mut aligner = dgram_state.aec_aligner.lock().unwrap();
                                if aligner.accept_mic_sequence(mic_hdr.mic_seq) {
                                    Some(aligner.align_uplink_mic(mic_hdr, &opus_bytes))
                                } else {
                                    None
                                }
                            };
                            if let Some(aligned) = aligned_opt {
                                let mut q = dgram_state.recent_uplink_mic.lock().unwrap();
                                if q.len() >= 64 {
                                    q.pop_front();
                                }
                                q.push_back(aligned);
                            }
                        }
                    }
                    DGRAM_PATH_MIGRATION_PROBE => {
                        dgram_state
                            .pacing_handle
                            .note_migration_probe_credit(dgram.len());
                        let valid = dgram_state.sync_migration_path_validation(&dgram_conn);
                        dgram_state
                            .gcc
                            .lock()
                            .unwrap()
                            .set_migration_path_validated(valid);
                        let c_chk = dgram_conn.clone();
                        let st_chk = dgram_state.clone();
                        tokio::spawn(async move {
                            for wait_ms in [3u64, 12, 35] {
                                tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
                                st_chk.check_and_handle_remote_addr_migration(&c_chk);
                                let v = st_chk.sync_migration_path_validation(&c_chk);
                                st_chk.gcc.lock().unwrap().set_migration_path_validated(v);
                            }
                        });
                    }
                    _ => {}
                }
            }
        });

        let uni_conn = conn.clone();
        let uni_state = state.clone();
        tokio::spawn(async move {
            while let Ok(mut recv) = uni_conn.accept_uni().await {
                let st = uni_state.clone();
                let history = touch_timing.clone();
                let owner = uni_conn.stable_id();
                tokio::spawn(async move {
                    let _ = Self::handle_extension_uni_stream(
                        &mut recv,
                        st,
                        client_ed25519,
                        grant,
                        history,
                        owner,
                    )
                    .await;
                });
            }
        });

        while let Ok((mut send, mut recv)) = conn.accept_bi().await {
            state.check_and_handle_remote_addr_migration(&conn);
            let st = state.clone();
            let c_ref = conn.clone();
            let tracker_ref = teardown_tracker.clone();
            tokio::spawn(async move {
                let _ = Self::handle_bi_stream(
                    &mut send,
                    &mut recv,
                    &c_ref,
                    st,
                    client_ed25519,
                    grant,
                    tracker_ref,
                )
                .await;
            });
        }
    }
}

fn extract_peer_cert_der(conn: &Connection) -> Option<Vec<u8>> {
    let any = conn.peer_identity()?;
    let certs = any
        .downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
        .ok()?;
    certs.first().map(|c| c.as_ref().to_vec())
}
