//! Multiplexed VSP/1 v1.2 QUIC Server Core & `VibeServerState` (`< 520` lines; ABR/input/event
//! polling and path-profile methods decoupled into `server_queues.rs`).
//!
//! ## Post-AEAD Path Migration & Cross-Half-Ring Resynchronization
//! `check_and_handle_remote_addr_migration` inspects `conn.remote_address()` **after** `quinn` has
//! authenticated an inbound 1-RTT packet via TLS 1.3 AEAD and verified that its packet number is
//! the highest received so far (RFC 9000 §9.3 anti-replay):
//! - Delayed packets arriving `1..=16` epochs behind (`VspMigrationPolicy::RECENT_STALE_BACKWARD_WINDOW`)
//!   are rejected so reordered tail packets on an old path cannot flip `last_observed_remote_addr`;
//! - Genuine forward advances (`0..=126` steps) OR `1 pkt / 50 ms` cross-half-ring resync probes
//!   (`back_dist > 16`) unconditionally commit `aead_locked_epoch = cur_ep` (`force_reset = true`),
//!   arm the dual-gate `18,000 kbps` post-migration clamp, and emit `NOTICE_PATH_MIGRATED`.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use dashmap::DashMap;
use quinn::{Connection, Endpoint, ServerConfig, VarInt, default_runtime};
use tokio::sync::broadcast;

use crate::audio_duplex::{AecReferenceAligner, AlignedUplinkMicPacket};
use crate::channels::{
    CHANNEL_CLIPBOARD, CHANNEL_CURSOR, ClipboardMessage, CursorShapeLruTracker,
    EXT_FRAME_CLIPBOARD, EXT_FRAME_CURSOR, FileTransferMessage, ImeTextMessage,
    PersistentUniChannel, TouchPenContactFrame,
};
use crate::congestion::{
    KeepAliveTier, MIGRATION_UNVALIDATED_CAP_KBPS, PathMtuClass, QUIC_MAX_DPLPMTUD_UPPER_BOUND,
    SharedGccPacingHandle, build_vsp_endpoint_config, build_vsp_transport_config,
};
use crate::crypto_pair::{
    DeviceGrant, PinnedClientCertVerifier, VibeIdentity, ring_crypto_provider,
};
use crate::ffi_types::{CachePadded, VibeCReconfigureEvent};
use crate::gcc::{LossRecoveryAction, LtrSlotTracker, VibeAbrDecision, VibeGccController};
use crate::media_caps::{CHROMA_420, CODEC_HEVC, MediaCapabilityCatalog};
use crate::net_policy::{VspEpochRingPolicy, VspMigrationPolicy};
use crate::protocol::{
    ALPN_VIBE_PAIR, ALPN_VIBE_STREAM, FRAME_SESSION_CONTROL, HostCapabilities, PERM_LAUNCH,
    HostPresencePushEvent, InputSnapshotPacket, KeyStateSyncMessage, NOTICE_PATH_MIGRATED,
    PathMigratedNoticePayload, SessionControlNotice, write_control_frame,
};
use crate::relay_gate::RelayCircuitBreaker;
use crate::server_input::{ServerInputEventQueue, TrackInputAccumulator};
use crate::transport::{
    InProcessTunnelEndpoint, VibeHybridUdpSocket, decode_stateless_tunnel_ula,
};

#[derive(Clone)]
pub struct HostBootstrapSnapshot {
    pub server_uuid: String,
    pub host_name: String,
    pub running_app_id: u32,
    pub running_app_title: String,
    pub active_width: u32,
    pub active_height: u32,
    pub active_fps_x100: u32,
    pub applist_etag: String,
    pub capabilities: HostCapabilities,
    pub apps: Vec<crate::protocol::AppSummary>,
}

#[derive(Debug, Clone, Copy)]
pub struct PairingSecretMeta {
    pub armed_at: Instant,
    pub last_failed_at: Option<Instant>,
}

impl Default for PairingSecretMeta {
    fn default() -> Self {
        Self {
            armed_at: Instant::now(),
            last_failed_at: None,
        }
    }
}

pub struct TrackDecoderSyncState {
    pub ltr_tracker: LtrSlotTracker,
    pub last_ltr_feedback_seq: Option<u32>,
    pub has_decoded_frame: bool,
    pub last_decoded_frame_id: u32,
    pub pending_repair_requested: bool,
    pub latest_recovery_action: LossRecoveryAction,
}

impl TrackDecoderSyncState {
    pub fn new(active_slots: u8) -> Self {
        let mut ltr_tracker = LtrSlotTracker::new();
        ltr_tracker.set_active_slots(active_slots);
        Self {
            ltr_tracker,
            last_ltr_feedback_seq: None,
            has_decoded_frame: false,
            last_decoded_frame_id: 0,
            pending_repair_requested: false,
            latest_recovery_action: LossRecoveryAction::None,
        }
    }
}

pub struct QueuedUniVideoJob {
    pub queued_at: Instant,
    pub vvf1_frame: bytes::Bytes,
    pub frame_id: u32,
    pub session_id: u64,
    pub media_epoch: u32,
    pub is_keyframe: bool,
    pub is_repair: bool,
    pub probe: Option<crate::observability::ObservabilityProbePacket>,
}

pub struct TrackUniVideoDispatcher {
    pub queue: Mutex<VecDeque<QueuedUniVideoJob>>,
    // A finished stream can still occupy QUIC's send window until ACK.
    pub(crate) keyframe_tails: crate::server_video_tail::KeyframeWindow,
    pub active_meta: Mutex<Option<(u32, u8, bool, Instant, Arc<tokio::sync::Notify>)>>,
    pub wake_notify: tokio::sync::Notify,
    pub worker_running: AtomicBool,
}

impl TrackUniVideoDispatcher {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(VecDeque::with_capacity(4)),
            keyframe_tails: Default::default(),
            active_meta: Mutex::new(None),
            wake_notify: tokio::sync::Notify::new(),
            worker_running: AtomicBool::new(false),
        })
    }
}

/// The stream grant and all queued outbound data belong to one transport. A new
/// connection (even for the same device) must complete its own StartSession.
pub(crate) struct ServerClient {
    pub conn: Connection,
    pub pubkey: [u8; 32],
    pub grant: DeviceGrant,
    pub media_session_id: AtomicU64,
    pub(crate) mic_session_id: AtomicU64,
    pub(crate) gamepads: Mutex<crate::gamepad_host::HostPads>,
    pub preparation: Mutex<crate::nat_rendezvous::warm::Preparation>,
    pub primary_anchor: Mutex<Option<(u64, u32, Instant)>>,
    pub last_video_path_us: AtomicU64,
    pub base_display_mode: AtomicU32,
    pub display_mode: AtomicU32,
    pub base_audio_mode: AtomicU32,
    pub audio_mode: AtomicU32,
    pub local_cursor: AtomicBool,
    pub performance_plan: AtomicU64,
    pub experiments: crate::experiment_control::HostExperiments,
    pub scale_requests: crate::display_scale::ScaleRequests,
    pub(crate) clipboard_events: tokio::sync::broadcast::Sender<ClipboardMessage>,
    pub curtain_enabled: AtomicBool,
    pub media_sequence: crate::packetizer::MediaSequence,
    // Serialize only competing LTR marks, never ordinary frames or feedback.
    pub ltr_submission: Mutex<()>,
    pub input_timing: Arc<crate::input_timing::InputHistory>,
    pub patches: crate::server_patch::PatchSender,
    pub uni_video: DashMap<u8, Arc<TrackUniVideoDispatcher>>,
    pub cursor_lru: Mutex<CursorShapeLruTracker>,
    pub(crate) cursor_writes: crate::interactive_writes::CursorWrites,
    pub cursor: PersistentUniChannel,
    pub clipboard: PersistentUniChannel,
}

impl ServerClient {
    pub fn new(conn: Connection, pubkey: [u8; 32], grant: DeviceGrant) -> Self {
        Self {
            conn,
            pubkey,
            grant,
            media_session_id: AtomicU64::new(0),
            mic_session_id: AtomicU64::new(0),
            gamepads: Default::default(),
            preparation: Default::default(),
            primary_anchor: Mutex::new(None),
            last_video_path_us: AtomicU64::new(0),
            base_display_mode: AtomicU32::new(0),
            display_mode: AtomicU32::new(0),
            base_audio_mode: AtomicU32::new(0),
            audio_mode: AtomicU32::new(0),
            local_cursor: AtomicBool::new(true),
            performance_plan: AtomicU64::new(0),
            experiments: Default::default(),
            scale_requests: Default::default(),
            clipboard_events: tokio::sync::broadcast::channel(2).0,
            curtain_enabled: AtomicBool::new(false),
            media_sequence: crate::packetizer::MediaSequence::new(1),
            ltr_submission: Mutex::new(()),
            input_timing: Default::default(),
            patches: Default::default(),
            uni_video: DashMap::new(),
            cursor_lru: Mutex::new(CursorShapeLruTracker::new()),
            cursor_writes: Default::default(),
            cursor: PersistentUniChannel::new(CHANNEL_CURSOR, EXT_FRAME_CURSOR),
            clipboard: PersistentUniChannel::new(CHANNEL_CLIPBOARD, EXT_FRAME_CLIPBOARD),
        }
    }

    pub fn permissions(&self, state: &VibeServerState) -> u32 {
        state.authorized_ed25519.get(&self.pubkey)
            .map_or(0, |current| current.permissions_mask & self.grant.permissions_mask)
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct DeviceActivity {
    pub pairing_id: u64,
    pub last_access_unix_sec: u64,
}

pub struct VibeServerState {
    pub(crate) peer_rendezvous: crate::peer_rendezvous::Host,
    pub identity: VibeIdentity,
    pub authorized_ed25519: Arc<DashMap<[u8; 32], DeviceGrant>>,
    pub(crate) device_activity: DashMap<[u8; 32], DeviceActivity>,
    pub(crate) enrollment: Option<crate::desktop_enrollment::EnrollmentQueue>,
    pub active_pin: RwLock<Option<String>>,
    pub active_pin_meta: Mutex<PairingSecretMeta>,
    pub(crate) invitation: RwLock<crate::host_invitation::HostInvitation>,
    pub pin_armed_notify: tokio::sync::Notify,
    pub allow_wan_short_pin: AtomicBool,
    pub pairing_in_flight: AtomicBool,
    pub(crate) controller_pin_waiting: AtomicBool,
    pub(crate) host_pin: crate::host_pin::HostPin,
    pub bootstrap: RwLock<HostBootstrapSnapshot>,
    pub desktop_mode: RwLock<[u32; 3]>,
    pub(crate) host_actions: crate::host_actions::HostActions,
    pub hybrid_socket: Arc<VibeHybridUdpSocket>,
    pub(crate) active_connection: RwLock<Option<Arc<ServerClient>>>,
    pub(crate) host_pump: crate::video_signal::VideoSignal,
    pub(crate) updating_until_us: AtomicU64,
    pub last_client_ed25519_hex: RwLock<Option<String>>,
    pub last_disconnect_was_graceful: AtomicBool,
    pub privacy_screen_locked: AtomicBool,
    pub(crate) privacy_revision: AtomicU64,
    pub last_effective_audio_mode: AtomicU32,
    pub privacy_curtain_events: Mutex<VecDeque<u8>>,
    pub last_observed_remote_addr: RwLock<Option<SocketAddr>>,
    pub path_generation: AtomicU64,
    pub migration_baseline_path_responses: AtomicU64,
    pub pacing_handle: Arc<SharedGccPacingHandle>,
    pub relay_breaker: RelayCircuitBreaker,
    pub track_inputs: DashMap<u8, Mutex<TrackInputAccumulator>>,
    pub event_queue_mode: AtomicBool,
    pub media_epoch: AtomicU32,
    pub active_codec: AtomicU32,
    pub active_bit_depth: AtomicU32,
    pub active_chroma: AtomicU32,
    pub(crate) active_downlink_frame_us: AtomicU32,
    pub active_dpi_scale: AtomicU32,
    pub presence_seq: AtomicU64,
    pub presence_tx: broadcast::Sender<HostPresencePushEvent>,
    pub gcc: Mutex<VibeGccController>,
    pub latest_abr: RwLock<VibeAbrDecision>,
    pub aec_aligner: Mutex<AecReferenceAligner>,
    pub patch_enabled: AtomicBool,
    pub performance_options: AtomicU32,
    pub wire_observability_enabled: AtomicBool,
    pub(crate) network_debug: crate::network_debug::HostDebug,
    pub observability_sample_interval: AtomicU32,
    pub client_has_decoded_frame: AtomicBool,
    pub client_last_decoded_frame_id: AtomicU32,
    pub track_states: DashMap<u8, Mutex<TrackDecoderSyncState>>,
    pub uni_video_preempt_resets: Arc<AtomicU32>,
    pub recent_inputs: CachePadded<Mutex<VecDeque<InputSnapshotPacket>>>,
    pub recent_input_events: CachePadded<Mutex<ServerInputEventQueue>>,
    pub recent_reconfigures: Mutex<VecDeque<VibeCReconfigureEvent>>,
    pub recent_key_syncs: Mutex<VecDeque<KeyStateSyncMessage>>,
    pub recent_ime: Mutex<VecDeque<ImeTextMessage>>,
    pub recent_touch: Mutex<VecDeque<TouchPenContactFrame>>,
    pub recent_clipboard: Mutex<VecDeque<ClipboardMessage>>,
    pub(crate) clipboard_io: crate::clipboard_sync::HostClipboard,
    pub file_hub: Arc<crate::file_transfer::HostFileHub>,
    pub recent_files: Mutex<VecDeque<FileTransferMessage>>,
    pub(crate) mic_probe: crate::server_mic::MicProbe,
    pub recent_uplink_mic: CachePadded<Mutex<VecDeque<AlignedUplinkMicPacket>>>,
    pub boot_mono: Instant,
    pub downlink_audio_seq: CachePadded<AtomicU32>,
}

impl VibeServerState {
    // Presence, discovery and enrollment do not constitute a desktop or file visit.
    pub(crate) fn note_device_access(&self, key: [u8; 32]) {
        if let Some(_grant) = self.authorized_ed25519.get(&key) {
            self.device_activity.entry(key).or_default().last_access_unix_sec =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default().as_secs();
        }
    }

    #[inline]
    pub fn live_permissions(&self, pubkey: &[u8; 32], handshake_grant: DeviceGrant) -> u32 {
        self.authorized_ed25519
            .get(pubkey)
            .map_or(0, |current| current.permissions_mask & handshake_grant.permissions_mask)
    }

    pub(crate) fn streaming_client(&self) -> Option<Arc<ServerClient>> {
        let active = self.active_connection.read().ok()?;
        let client = active.as_ref()?;
        (client.media_session_id.load(Ordering::Acquire) != 0
            && client.conn.close_reason().is_none()
            && client.permissions(self) & PERM_LAUNCH != 0)
            .then(|| client.clone())
    }

    #[inline]
    pub fn push_privacy_curtain_event(&self, enabled: u8) {
        let mut q = self.privacy_curtain_events.lock().unwrap();
        if q.len() >= 32 {
            q.pop_front();
        }
        q.push_back(u8::from(enabled != 0));
    }

    pub fn push_path_migrated_notice(
        &self,
        generation: u64,
        is_metered_relay: bool,
        ceiling_kbps: u32,
        rtt_hint_us: u32,
    ) {
        let Some(client) = self.active_connection.read().unwrap().clone() else {
            return;
        };
        let conn = client.conn.clone();
        let payload_json = serde_json::to_vec(&PathMigratedNoticePayload {
            generation,
            is_metered_relay,
            ceiling_kbps,
            rtt_hint_us,
        })
        .unwrap_or_default();
        let notice = SessionControlNotice {
            kind: NOTICE_PATH_MIGRATED,
            target_max_bitrate_kbps: ceiling_kbps,
            ltr_slot_id: if is_metered_relay { 1 } else { 0 },
            corrupted_frame_id: 0,
            extra_payload: payload_json,
        };
        let fut = async move {
            if let Ok((mut send, _recv)) = conn.open_bi().await {
                let _ = write_control_frame(&mut send, FRAME_SESSION_CONTROL, &notice).await;
                let _ = send.finish();
            }
        };
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(fut);
        } else {
            crate::vibe_runtime().spawn(fut);
        }
    }

    #[inline]
    pub fn commit_remote_ula_epoch(&self, remote_addr: SocketAddr, force_reset: bool) {
        if let Some((peer_id, epoch)) = decode_stateless_tunnel_ula(remote_addr) {
            self.hybrid_socket
                .commit_authenticated_peer_epoch(peer_id, epoch, force_reset);
        }
    }

    #[inline]
    pub fn sync_migration_path_validation(&self, conn: &Connection) -> bool {
        let migration = self.pacing_handle.migration_generation();
        if !self.pacing_handle.is_migration_path_validated() {
            let base_pr = self.migration_baseline_path_responses.load(Ordering::Acquire);
            if conn.stats().frame_rx.path_response > base_pr {
                self.pacing_handle.mark_validated_for_generation(migration);
                if let Ok(mut g) = self.gcc.try_lock() {
                    g.set_migration_path_validated(self.pacing_handle.is_migration_path_validated());
                }
            }
        }
        self.pacing_handle.is_migration_path_validated()
    }

    /// Immediately schedules an LTR repair (or IDR/Intra-Refresh fallback when no confirmed LTR
    /// exists) whenever a Track-A non-IDR (`k > 64`) frame is dropped from `TrackUniVideoDispatcher`
    /// or `RESET_STREAM`ed prior to completion, healing the host encoder's local reference chain.
    pub fn mark_local_uni_non_idr_drop_recovery(&self, track_id: u8) {
        if track_id == 0 {
            let decision = {
                let g = self.gcc.lock().unwrap();
                let vbv = g
                    .current_decision(LossRecoveryAction::None)
                    .single_frame_vbv_bytes
                    .max(8_000);
                let congested = g.current_decision(LossRecoveryAction::None).state
                    == crate::gcc::BandwidthUsageState::Overusing;
                let action = g.ltr_tracker.plan_loss_recovery(vbv, congested);
                g.current_decision(action)
            };
            if let Ok(mut abr) = self.latest_abr.write() {
                *abr = decision;
            }
        } else {
            let (active_slots, cur_vbv, is_congested) = {
                let abr = *self.latest_abr.read().unwrap();
                let slots = self.gcc.lock().unwrap().ltr_tracker.active_slots();
                (
                    slots,
                    abr.single_frame_vbv_bytes.max(8_000),
                    abr.state == crate::gcc::BandwidthUsageState::Overusing,
                )
            };
            let entry = self
                .track_states
                .entry(track_id)
                .or_insert_with(|| Mutex::new(TrackDecoderSyncState::new(active_slots)));
            let mut ts = entry.lock().unwrap();
            ts.pending_repair_requested = true;
            ts.latest_recovery_action = ts.ltr_tracker.plan_loss_recovery(cur_vbv, is_congested);
        }
    }

    pub fn check_and_handle_remote_addr_migration(&self, conn: &Connection) {
        let cur_remote = conn.remote_address();
        let mut retired_ula_on_physical_breakout: Option<(u32, u8)> = None;
        let migrated = {
            let mut last_g = self.last_observed_remote_addr.write().unwrap();
            match *last_g {
                Some(prev) if prev != cur_remote => {
                    if let (Some((prev_peer, prev_ep)), Some((cur_peer, cur_ep))) = (
                        decode_stateless_tunnel_ula(prev),
                        decode_stateless_tunnel_ula(cur_remote),
                    ) && prev_peer == cur_peer
                        && !VspEpochRingPolicy::is_newer_or_eq(cur_ep, prev_ep)
                    {
                        let back_dist =
                            VspEpochRingPolicy::epoch253_backward_distance(prev_ep, cur_ep);
                        if back_dist <= VspMigrationPolicy::RECENT_STALE_BACKWARD_WINDOW {
                            false
                        } else {
                            *last_g = Some(cur_remote);
                            true
                        }
                    } else {
                        if let Some((prev_peer, prev_ep)) = decode_stateless_tunnel_ula(prev)
                            && decode_stateless_tunnel_ula(cur_remote).is_none()
                        {
                            retired_ula_on_physical_breakout = Some((prev_peer, prev_ep));
                        }
                        *last_g = Some(cur_remote);
                        true
                    }
                }
                None => {
                    *last_g = Some(cur_remote);
                    false
                }
                _ => false,
            }
        };
        if migrated {
            self.commit_remote_ula_epoch(cur_remote, true);
            if let Some((prev_peer, prev_ep)) = retired_ula_on_physical_breakout {
                let fenced_ep = VspEpochRingPolicy::next_tunnel_epoch(prev_ep);
                self.hybrid_socket
                    .commit_authenticated_peer_epoch(prev_peer, fenced_ep, true);
            }
            if let Some(next_link_class) = self.infer_migrated_link_class(cur_remote) {
                let _ = self.relay_breaker.update_link_class(next_link_class);
            }
            let new_gen = self.path_generation.fetch_add(1, Ordering::AcqRel) + 1;
            self.migration_baseline_path_responses
                .store(conn.stats().frame_rx.path_response, Ordering::Release);
            let rtt_us = conn.rtt().as_micros() as u32;
            self.pacing_handle.enter_connection_migration(conn);
            let cap = self.relay_breaker.effective_bitrate_cap_kbps();
            let decision = {
                let mut gcc = self.gcc.lock().unwrap();
                gcc.on_path_changed(cap);
                gcc.enter_transient_handover_clamp(MIGRATION_UNVALIDATED_CAP_KBPS as u32);
                gcc.set_migration_path_validated(false);
                gcc.current_decision(LossRecoveryAction::None)
            };
            self.pacing_handle
                .update_recommended_kbps(decision.recommended_encoder_bitrate_kbps);
            self.pacing_handle
                .set_pacing_burst_slack_x100(decision.pacing_burst_slack_x100);
            if let Ok(mut abr) = self.latest_abr.write() {
                *abr = decision;
            }
            self.push_path_migrated_notice(
                new_gen,
                self.relay_breaker.is_metered_relay(),
                cap.unwrap_or(0),
                rtt_us,
            );
        } else {
            let _ = self.sync_migration_path_validation(conn);
        }
    }

    pub(crate) fn infer_migrated_link_class(
        &self,
        cur_remote: SocketAddr,
    ) -> Option<crate::transport::TransportLinkClass> {
        use crate::transport::TransportLinkClass;
        let canon_ip = cur_remote.ip().to_canonical();
        let tun_opt = self.hybrid_socket.tunnel_endpoint();
        if let Some(peer_id) = decode_stateless_tunnel_ula(cur_remote)
            .map(|(p, _)| p)
            .or_else(|| tun_opt.as_ref().and_then(|t| t.resolve_virtual_ip(canon_ip)))
        {
            return tun_opt
                .and_then(|t| t.classify_peer_link(peer_id))
                .map(|(lc, _)| lc);
        }
        if crate::transport_ula::is_inproc_overlay_addr(
            crate::transport_ula::unmap_v4_socket_addr(cur_remote),
        ) {
            return None;
        }
        Some(if crate::ffi_vsp_ext::is_physical_lan_peer(cur_remote) {
            TransportLinkClass::DirectPhysical
        } else {
            TransportLinkClass::PunchedP2p
        })
    }
}

/// Single-UDP-Port Multiplexed VSP/1 v1.2 QUIC Server for Vibepollo.
pub struct VibeQuicServer {
    pub(crate) endpoint: Endpoint,
    pending_listener: Mutex<Option<ServerConfig>>,
    pub(crate) hybrid_socket: Arc<VibeHybridUdpSocket>,
    pub(crate) local_addr: SocketAddr,
    pub state: Arc<VibeServerState>,
}

impl VibeQuicServer {
    pub fn bind(
        bind_addr: SocketAddr,
        identity: VibeIdentity,
        initial_bootstrap: HostBootstrapSnapshot,
    ) -> Result<Self, String> {
        Self::bind_with_tunnel(bind_addr, identity, initial_bootstrap, None)
    }

    pub fn bind_with_tunnel(
        bind_addr: SocketAddr,
        identity: VibeIdentity,
        initial_bootstrap: HostBootstrapSnapshot,
        tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>,
    ) -> Result<Self, String> {
        Self::bind_for_host(bind_addr, identity, initial_bootstrap, tunnel, false)
    }

    pub(crate) fn bind_for_host(
        bind_addr: SocketAddr,
        identity: VibeIdentity,
        mut initial_bootstrap: HostBootstrapSnapshot,
        tunnel: Option<Arc<dyn InProcessTunnelEndpoint>>,
        managed: bool,
    ) -> Result<Self, String> {
        if initial_bootstrap.capabilities.media_catalog.is_none() {
            initial_bootstrap.capabilities.media_catalog =
                Some(MediaCapabilityCatalog::default_desktop_host_catalog());
        }
        initial_bootstrap.capabilities.toggleable_e2e_observability = true;
        initial_bootstrap.capabilities.max_quic_datagram_payload =
            QUIC_MAX_DPLPMTUD_UPPER_BOUND as u32;

        let authorized_ed25519: Arc<DashMap<[u8; 32], DeviceGrant>> = Arc::new(DashMap::new());
        let verifier = Arc::new(PinnedClientCertVerifier::new(
            authorized_ed25519.clone(),
            true,
        ));

        let mut tls_server = rustls::ServerConfig::builder_with_provider(ring_crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| format!("TLS 1.3 config failed: {}", e))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(identity.cert_chain(), identity.private_key())
            .map_err(|e| format!("server single_cert failed: {}", e))?;
        tls_server.alpn_protocols = vec![
            ALPN_VIBE_STREAM.to_vec(), ALPN_VIBE_PAIR.to_vec(), crate::protocol::ALPN_VIBE_STATUS.to_vec(),
            crate::protocol::ALPN_VIBE_CLIPBOARD.to_vec(),
            crate::protocol::ALPN_VIBE_FILE.to_vec(),
        ];
        tls_server.max_early_data_size = 0;

        let pacing_handle = Arc::new(SharedGccPacingHandle::new(50_000));
        let quic_crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls_server)
            .map_err(|e| format!("QuicServerConfig failed: {}", e))?;
        let mut server_cfg = ServerConfig::with_crypto(Arc::new(quic_crypto));
        server_cfg.transport_config(build_vsp_transport_config(
            PathMtuClass::DirectLan,
            KeepAliveTier::ForegroundPresence,
            pacing_handle.clone(),
        ));

        let hybrid_socket = VibeHybridUdpSocket::bind_with_tunnel(bind_addr, 1, tunnel)
            .map_err(|e| format!("VibeHybridUdpSocket bind failed on {}: {}", bind_addr, e))?;
        hybrid_socket.attach_pacing_handle(pacing_handle.clone());
        hybrid_socket.arm_prflx_host_identity(identity.ed25519_pubkey, 1, false);
        let local_addr = hybrid_socket.os_local_addr();
        let runtime =
            default_runtime().ok_or_else(|| "no active tokio runtime for server".to_string())?;
        // Reserve the socket immediately, but don't serve requests with an
        // empty permission map while the host restores its state and probes GPUs.
        let mut pending = Some(server_cfg);
        let endpoint = Endpoint::new_with_abstract_socket(
            build_vsp_endpoint_config(PathMtuClass::DirectLan),
            if managed { None } else { pending.take() },
            hybrid_socket.clone(),
            runtime,
        )
        .map_err(|e| format!("QUIC hybrid server bind failed: {}", e))?;

        let mut gcc = VibeGccController::new(50_000, 3_000, 12_000, 0);
        let initial_ltr_slots = if initial_bootstrap.capabilities.ltr_frame_repair_capable {
            initial_bootstrap
                .capabilities
                .media_catalog
                .as_ref()
                .map(|c| c.max_ltr_slots.min(crate::ltr_tracker::MAX_LTR_SLOTS as u32) as u8)
                .unwrap_or(crate::ltr_tracker::DEFAULT_LTR_SLOTS)
        } else {
            0
        };
        gcc.ltr_tracker.set_active_slots(initial_ltr_slots);
        let init_abr = gcc.current_decision(LossRecoveryAction::None);
        let (presence_tx, _) = broadcast::channel(64);

        let state = Arc::new(VibeServerState {
            peer_rendezvous: Default::default(),
            identity,
            authorized_ed25519,
            device_activity: DashMap::new(),
            enrollment: managed.then(Default::default),
            active_pin: RwLock::new(None),
            active_pin_meta: Mutex::new(PairingSecretMeta::default()),
            invitation: RwLock::default(),
            pin_armed_notify: tokio::sync::Notify::new(),
            allow_wan_short_pin: AtomicBool::new(false),
            pairing_in_flight: AtomicBool::new(false),
            controller_pin_waiting: AtomicBool::new(false),
            host_pin: Default::default(),
            bootstrap: RwLock::new(initial_bootstrap),
            desktop_mode: RwLock::new([0; 3]),
            host_actions: Default::default(),
            hybrid_socket: hybrid_socket.clone(),
            active_connection: RwLock::new(None),
            host_pump: Default::default(),
            updating_until_us: AtomicU64::new(0),
            last_client_ed25519_hex: RwLock::new(None),
            last_disconnect_was_graceful: AtomicBool::new(false),
            privacy_screen_locked: AtomicBool::new(false),
            privacy_revision: AtomicU64::new(0),
            last_effective_audio_mode: AtomicU32::new(0),
            privacy_curtain_events: Mutex::new(VecDeque::with_capacity(32)),
            last_observed_remote_addr: RwLock::new(None),
            path_generation: AtomicU64::new(0),
            migration_baseline_path_responses: AtomicU64::new(0),
            pacing_handle,
            relay_breaker: RelayCircuitBreaker::new(),
            track_inputs: DashMap::new(),
            event_queue_mode: AtomicBool::new(false),
            media_epoch: AtomicU32::new(1),
            active_codec: AtomicU32::new(CODEC_HEVC),
            active_bit_depth: AtomicU32::new(10),
            active_chroma: AtomicU32::new(CHROMA_420),
            active_downlink_frame_us: AtomicU32::new(0),
            active_dpi_scale: AtomicU32::new(100),
            presence_seq: AtomicU64::new(1),
            presence_tx,
            gcc: Mutex::new(gcc),
            latest_abr: RwLock::new(init_abr),
            aec_aligner: Mutex::new(AecReferenceAligner::new()),
            patch_enabled: AtomicBool::new(false),
            performance_options: AtomicU32::new(0),
            wire_observability_enabled: AtomicBool::new(false),
            network_debug: Default::default(),
            observability_sample_interval: AtomicU32::new(1),
            client_has_decoded_frame: AtomicBool::new(false),
            client_last_decoded_frame_id: AtomicU32::new(0),
            track_states: DashMap::new(),
            uni_video_preempt_resets: Arc::new(AtomicU32::new(0)),
            recent_inputs: CachePadded::new(Mutex::new(VecDeque::with_capacity(64))),
            recent_input_events: CachePadded::new(Mutex::new(
                ServerInputEventQueue::with_capacity(512),
            )),
            recent_reconfigures: Mutex::new(VecDeque::with_capacity(16)),
            recent_key_syncs: Mutex::new(VecDeque::with_capacity(32)),
            recent_ime: Mutex::new(VecDeque::with_capacity(32)),
            recent_touch: Mutex::new(VecDeque::with_capacity(64)),
            recent_clipboard: Mutex::new(VecDeque::with_capacity(64)),
            clipboard_io: Default::default(),
            file_hub: Arc::new(Default::default()),
            recent_files: Mutex::new(VecDeque::with_capacity(512)),
            mic_probe: Default::default(),
            recent_uplink_mic: CachePadded::new(Mutex::new(VecDeque::with_capacity(64))),
            boot_mono: Instant::now(),
            downlink_audio_seq: CachePadded::new(AtomicU32::new(1)),
        });

        crate::peer_rendezvous::install(&state);
        let accept_ep = endpoint.clone();
        let accept_state = state.clone();
        tokio::spawn(async move {
            while let Some(incoming) = accept_ep.accept().await {
                let st = accept_state.clone();
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await {
                        Self::handle_connection(conn, st).await;
                    }
                });
            }
        });

        Ok(Self {
            endpoint,
            pending_listener: Mutex::new(pending),
            hybrid_socket,
            local_addr,
            state,
        })
    }

    pub(crate) fn publish_desktop_listener(&self) {
        if let Some(config) = self.pending_listener.lock().unwrap().take() {
            self.endpoint.set_server_config(Some(config));
        }
    }

    pub fn shutdown(&self) {
        if let Some(queue) = &self.state.enrollment {
            queue.invalidate();
        }
        self.state.host_pump.notify();
        self.hybrid_socket.attach_tunnel(None);
        self.endpoint.close(VarInt::from_u32(0), b"server-shutdown");
    }
}
