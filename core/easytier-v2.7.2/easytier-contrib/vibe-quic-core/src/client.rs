use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use quinn::{ClientConfig, Connection, Endpoint, default_runtime};

use crate::audio_duplex::SpatialAudioObject;
use crate::channels::{
    CHANNEL_CLIPBOARD, CHANNEL_FILE, CHANNEL_IME, CHANNEL_TOUCH, ClipboardMessage,
    CursorShapeMessage, EXT_FRAME_CLIPBOARD, EXT_FRAME_FILE, EXT_FRAME_IME, EXT_FRAME_TOUCH,
    PersistentUniChannel, SCAVENGER_FILE_STREAM_PRIORITY, write_channel_open_header,
};
pub use crate::client_handover::{
    MAX_UNCONFIRMED_EPOCH_ADVANCE, WEAK_NET_MIGRATION_PROBE_BYTES, epoch253_forward_distance,
};
use crate::client_rx::{ClientRxContext, FrameRecvSpan, spawn_client_rx_tasks};
use crate::congestion::{
    KeepAliveTier, SharedGccPacingHandle, build_vsp_endpoint_config, build_vsp_transport_config,
};
use crate::crypto_pair::{
    PinnedServerCertVerifier, VibeIdentity, constant_time_eq_32, ring_crypto_provider,
};
use crate::dual_path_race::DualPathRaceController;
use crate::ffi_types::CachePadded;
use crate::media_caps::VideoAuxShardHeader;
use crate::observability::{E2eBottleneckAnalyzer, ObservabilityProbePacket};
use crate::packetizer::{ReassembledVideoFrame, VideoFrameReassembler};
use crate::protocol::{
    ALPN_VIBE_STREAM, AudioFrameHeader, DecodedVideoShard, HostPresencePushEvent,
    QUIC_CLOSE_HOST_DISCONNECTED, RollingKeyEdgeRing, SessionControlNotice,
    TransportFeedbackPacket, VSP_ERR_HOST_DISCONNECTED, VibeError, VideoShardHeader,
};
use crate::transport::{
    InProcessTunnelEndpoint, VibeHybridUdpSocket, classify_path_mtu, decode_stateless_tunnel_ula,
    default_client_tunnel, encode_stateless_tunnel_ula, normalize_tunnel_epoch,
};
use crate::tw_arrival_tracker::TwSeqArrivalTracker;

pub type SpatialAudioPacket = (AudioFrameHeader, u8, Vec<SpatialAudioObject>, Bytes);
pub type ReassembledAuxPacket = (u8, u8, u32, Bytes);
pub const DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP: usize = 9;
pub const VSP_WAIT_LINK_STALLED: i32 = 2;
pub(crate) const MAX_CONCURRENT_RACE_SOCKETS: usize = 4;
pub(crate) const CANDIDATE_STAGGER: Duration = Duration::from_millis(250);
pub(crate) const TUNNEL_PEER_STAGGER: Duration = Duration::from_millis(150);
pub(crate) const MAX_CONCURRENT_TUNNEL_PEERS: usize = 3;
pub(crate) const DIRECT_BEFORE_TUNNEL_HEAD_START: Duration = Duration::from_millis(350);

pub(crate) fn is_fatal_connect_error(err: &str) -> bool {
    crate::ffi_abr::is_connect_error_self_loopback(err)
        || crate::ffi_abr::is_connect_error_security_rejection(err)
}

/// Races ordered candidates with a Happy Eyeballs stagger and bounded concurrency.
/// Immediately cancels all losing tasks on the first success or on any fatal
/// `-403` (authorization/mTLS rejection) or `-409` (self-loopback) error.
pub(crate) async fn race_staggered<C, T, F, Fut>(
    candidates: Vec<C>,
    stagger: Duration,
    max_concurrent: usize,
    mut launch: F,
) -> Result<T, String>
where
    C: Send + 'static,
    T: Send + 'static,
    F: FnMut(C) -> Fut,
    Fut: Future<Output = Result<T, String>> + Send + 'static,
{
    let cap = max_concurrent.max(1);
    let mut iter = candidates.into_iter();
    let Some(first) = iter.next() else {
        return Err("no candidate addresses".to_string());
    };
    let mut in_flight: tokio::task::JoinSet<Result<T, String>> = tokio::task::JoinSet::new();
    in_flight.spawn(launch(first));
    let mut next_candidate = iter.next();
    let mut next_launch_at = tokio::time::Instant::now() + stagger;
    let mut last_err: Option<String> = None;

    while !in_flight.is_empty() || next_candidate.is_some() {
        if let Some(cand) = next_candidate.take() {
            if in_flight.is_empty() {
                in_flight.spawn(launch(cand));
                next_candidate = iter.next();
                next_launch_at = tokio::time::Instant::now() + stagger;
                continue;
            }
            if in_flight.len() < cap {
                tokio::select! {
                    biased;
                    joined = in_flight.join_next() => {
                        next_candidate = Some(cand);
                        match joined {
                            Some(Ok(Ok(win))) => {
                                in_flight.abort_all();
                                return Ok(win);
                            }
                            Some(Ok(Err(err))) => {
                                if is_fatal_connect_error(&err) {
                                    in_flight.abort_all();
                                    return Err(err);
                                }
                                last_err = Some(err);
                            }
                            Some(Err(join_err)) => {
                                last_err = Some(join_err.to_string());
                            }
                            None => {}
                        }
                    }
                    _ = tokio::time::sleep_until(next_launch_at) => {
                        in_flight.spawn(launch(cand));
                        next_candidate = iter.next();
                        next_launch_at = tokio::time::Instant::now() + stagger;
                    }
                }
                continue;
            }
            // At max concurrency: put candidate back until an active task finishes.
            next_candidate = Some(cand);
        }

        match in_flight.join_next().await {
            Some(Ok(Ok(win))) => {
                in_flight.abort_all();
                return Ok(win);
            }
            Some(Ok(Err(err))) => {
                if is_fatal_connect_error(&err) {
                    in_flight.abort_all();
                    return Err(err);
                }
                last_err = Some(err);
            }
            Some(Err(join_err)) => {
                last_err = Some(join_err.to_string());
            }
            None => break,
        }
    }

    Err(last_err.unwrap_or_else(|| "no reachable candidates".to_string()))
}

#[derive(Default)]
pub(crate) struct PeerLivenessTracker {
    last_rx_datagrams: AtomicU64,
    last_rx_mono_ms: AtomicU64,
    last_probe_mono_ms: AtomicU64,
}

/// Single-UDP-Port Multiplexed VSP/1 v1.2 QUIC Client for VV Remote Android & Integration Tests.
pub struct VibeQuicClient {
    pub(crate) endpoint: Endpoint,
    pub(crate) hybrid_socket: Arc<VibeHybridUdpSocket>,
    pub(crate) logical_server_addr: SocketAddr,
    pub(crate) connection: Connection,
    pub(crate) pacing_handle: Arc<SharedGccPacingHandle>,
    pub pinned_server_ed25519: [u8; 32],
    pub host_display_mode: [u32; 3],
    pub host_privacy_screen_active: AtomicBool,
    pub host_virtual_display_capable: AtomicBool,
    pub mic_uplink_active: AtomicBool,
    pub(crate) relay_consent_pending: AtomicBool,
    pub performance_plan: AtomicU64,
    pub(crate) experiments: tokio::sync::Mutex<crate::experiment_client::ClientExperiments>,
    pub desktop_patches: Arc<crate::desktop_patch::PatchInbox>,
    pub(crate) via_socks5: bool,
    pub(crate) video_ready: Arc<crate::video_signal::VideoSignal>,
    pub(crate) audio_ready: Arc<crate::video_signal::VideoSignal>,
    pub(crate) enable_raw_shard_tap: Arc<AtomicBool>,
    pub(crate) reassembler: Arc<Mutex<VideoFrameReassembler>>,
    pub(crate) tw_arrival_tracker: Arc<Mutex<TwSeqArrivalTracker>>,
    pub(crate) video_limits: Arc<crate::video_queue::QueueLimits>,
    pub(crate) rx_wakeup_notify: Arc<tokio::sync::Notify>,
    pub(crate) recent_frame_spans: Arc<Mutex<VecDeque<FrameRecvSpan>>>,
    pub received_video_shards: Arc<Mutex<VecDeque<(VideoShardHeader, Bytes)>>>,
    pub received_decoded_video_shards: Arc<Mutex<VecDeque<(DecodedVideoShard, u64)>>>,
    pub received_reassembled_frames: Arc<Mutex<VecDeque<ReassembledVideoFrame>>>,
    pub received_timing_probes: Arc<Mutex<VecDeque<(ObservabilityProbePacket, u64)>>>,
    pub received_video_aux_shards: Arc<Mutex<VecDeque<(VideoAuxShardHeader, Bytes)>>>,
    pub received_reassembled_video_aux: Arc<Mutex<VecDeque<ReassembledAuxPacket>>>,
    pub received_audio_frames: Arc<Mutex<VecDeque<(AudioFrameHeader, Bytes)>>>,
    pub received_spatial_audio_frames: Arc<Mutex<VecDeque<SpatialAudioPacket>>>,
    pub received_cursors: Arc<Mutex<VecDeque<CursorShapeMessage>>>,
    pub(crate) cursor_ready: Arc<tokio::sync::Notify>,
    pub received_clipboards: Arc<Mutex<VecDeque<ClipboardMessage>>>,
    pub(crate) clipboard_feed: crate::clipboard_sync::ClipboardFeed,
    pub received_presence_events: Arc<Mutex<VecDeque<HostPresencePushEvent>>>,
    pub received_control_notices: Arc<Mutex<VecDeque<SessionControlNotice>>>,
    pub host_file_offers_q: Arc<Mutex<VecDeque<String>>>,
    pub client_file_notices_q: Arc<Mutex<VecDeque<crate::file_transfer::HostFileNotice>>>,
    pub e2e_analyzer: Arc<Mutex<E2eBottleneckAnalyzer>>,
    pub last_path_generation: Arc<AtomicU64>,
    pub path_reset_count: Arc<AtomicU64>,
    pub handover_gen: Arc<AtomicU64>,
    pub last_network_hint: Arc<AtomicU64>,
    pub last_handover_epoch: AtomicU32,
    pub(crate) confirmed_tunnel_epoch: Arc<AtomicU8>,
    pub(crate) tunnel_server_peer_id: Arc<AtomicU32>,
    pub(crate) uplink_tw_seq: CachePadded<AtomicU32>,
    pub(crate) feedback_seq_counter: Arc<AtomicU32>,
    pub(crate) key_edge_rings: CachePadded<Mutex<HashMap<u8, RollingKeyEdgeRing>>>,
    pub(crate) input_dispatch: crate::input_dispatch::InputDispatch,
    pub(crate) pointer: crate::pointer_dispatch::PointerDispatch,
    pub(crate) ime_writes: crate::interactive_writes::ImeWrites,
    pub(crate) keyboard: crate::keyboard_stream::KeyboardSender,
    pub(crate) persistent_ctrl_bi:
        Arc<tokio::sync::Mutex<Option<(quinn::SendStream, quinn::RecvStream)>>>,
    pub(crate) persistent_ime_uni: PersistentUniChannel,
    pub(crate) persistent_clipboard_uni: PersistentUniChannel,
    pub(crate) persistent_touch_uni: PersistentUniChannel,
    pub(crate) file_transfer_pool: [PersistentUniChannel; Self::FILE_TRANSFER_POOL_LANES],
    pub(crate) timing: Arc<crate::frame_diagnostics::FrameDiagnostics>,
    pub(crate) network_debug: Arc<crate::network_debug::ClientDebug>,
    pub(crate) liveness: PeerLivenessTracker,
    pub(crate) last_source_rotation: Mutex<Option<(Instant, u64)>>,
    pub(crate) breakout_in_flight: Arc<AtomicBool>,
    pub(crate) dual_path_race: Arc<DualPathRaceController>,
    pub(crate) boot_mono: Instant,
}

impl VibeQuicClient {
    pub const FILE_TRANSFER_POOL_LANES: usize = 4;

    pub(crate) async fn pinned_transport(
        hybrid_socket: Arc<VibeHybridUdpSocket>, server_addr: SocketAddr,
        client_identity: &VibeIdentity, pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier, route: crate::controller_route::ControllerRoute,
        alpn: &'static [u8],
    ) -> Result<(Endpoint, Connection, Arc<SharedGccPacingHandle>, bool), String> {
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &pinned_server_ed25519) {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        route.validate()?;
        let target = crate::peer_rendezvous::before_connect(
            &hybrid_socket, server_addr, client_identity, pinned_server_ed25519, route, alpn,
        ).await?;
        // A Direct route would bind a fresh socket here and lose the verified NAT mapping.
        let socket_route = if target != server_addr {
            crate::controller_route::ControllerRoute::System
        } else { route };
        let server_addr = target;
        let started=std::time::Instant::now();
        let (outbound, via_socks5) = socket_route.socket(hybrid_socket.clone(), server_addr, false).await?;

        let verifier = Arc::new(
            PinnedServerCertVerifier::new_pinned_ed25519(pinned_server_ed25519)
                .with_forbidden_self_ed25519(client_identity.ed25519_pubkey),
        );
        let mut tls_client = rustls::ClientConfig::builder_with_provider(ring_crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(client_identity.cert_chain(), client_identity.private_key())
            .map_err(|e| e.to_string())?;
        tls_client.alpn_protocols = vec![alpn.to_vec()];
        tls_client.enable_early_data = false;

        let pacing = Arc::new(SharedGccPacingHandle::new(50_000));
        let mtu_class = if via_socks5 {
            crate::congestion::PathMtuClass::OverlayTunnel
        } else { classify_path_mtu(server_addr) };
        let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_client)
            .map_err(|e| e.to_string())?;
        let mut client_cfg = ClientConfig::new(Arc::new(quic_crypto));
        client_cfg.transport_config(build_vsp_transport_config(
            mtu_class,
            keep_alive_tier,
            pacing.clone(),
        ));

        let runtime =
            default_runtime().ok_or_else(|| "no active tokio runtime for client".to_string())?;
        let mut endpoint = Endpoint::new_with_abstract_socket(
            build_vsp_endpoint_config(mtu_class),
            None,
            outbound,
            runtime,
        )
        .map_err(|e| e.to_string())?;
        endpoint.set_default_client_config(client_cfg);

        let connection = endpoint
            .connect(server_addr, "vibe.local")
            .map_err(|e| e.to_string())?
            .await
            .map_err(|e| {
                let msg = e.to_string();
                if msg.contains("self-loopback") || msg.contains("-409") {
                    format!("QUIC self-loopback rejected (-409): {msg}")
                } else if matches!(
                    &e,
                    quinn::ConnectionError::TransportError(te)
                        if (0x0100..=0x01ff).contains(&u64::from(te.code))
                ) || msg.contains("mismatch")
                    || msg.contains("certificate")
                    || msg.contains("authorized_keys")
                {
                    format!("QUIC mTLS certificate verification rejected (-403): {msg}")
                } else {
                    format!("QUIC transport connect failed: {msg}")
                }
            })?;

        hybrid_socket.startup.connected(started);
        Ok((endpoint, connection, pacing, via_socks5))
    }

    pub async fn connect_pinned(
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
    ) -> Result<Self, String> {
        Self::connect_pinned_with_tier(
            server_addr,
            client_identity,
            pinned_server_ed25519,
            KeepAliveTier::ActiveStream,
        )
        .await
    }

    pub async fn connect_pinned_over_tunnel(
        tunnel: Arc<dyn InProcessTunnelEndpoint>,
        server_peer_id: u32,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
    ) -> Result<Self, String> {
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &pinned_server_ed25519) {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        let bind_any: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let hybrid_socket = VibeHybridUdpSocket::bind_with_tunnel(bind_any, 2, Some(tunnel))
            .map_err(|e| e.to_string())?;
        let synth_server_addr = hybrid_socket
            .register_tunnel_peer(server_peer_id)
            .map_err(|e| e.to_string())?;
        Self::connect_with_hybrid_socket(
            hybrid_socket,
            synth_server_addr,
            client_identity,
            pinned_server_ed25519,
            keep_alive_tier,
        )
        .await
    }

    pub async fn connect_pinned_with_tier(
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
    ) -> Result<Self, String> {
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &pinned_server_ed25519) {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        let bind_any: SocketAddr = if server_addr.is_ipv6() {
            "[::]:0".parse().unwrap()
        } else {
            "0.0.0.0:0".parse().unwrap()
        };
        let hybrid_socket =
            VibeHybridUdpSocket::bind_hybrid(bind_any, 2).map_err(|e| e.to_string())?;
        Self::connect_with_hybrid_socket(
            hybrid_socket,
            server_addr,
            client_identity,
            pinned_server_ed25519,
            keep_alive_tier,
        )
        .await
    }

    /// Connects using an already-punched physical `std::net::UdpSocket` (preserving its NAT pinhole port).
    pub async fn connect_with_adopted_socket(
        punched_socket: std::net::UdpSocket,
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
    ) -> Result<Self, String> {
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &pinned_server_ed25519) {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        let local_sa = punched_socket.local_addr().map_err(|e| e.to_string())?;
        let bind_stub: SocketAddr = if local_sa.is_ipv6() {
            "[::]:0".parse().unwrap()
        } else {
            "0.0.0.0:0".parse().unwrap()
        };
        let hybrid_socket =
            VibeHybridUdpSocket::bind_hybrid(bind_stub, 2).map_err(|e| e.to_string())?;
        hybrid_socket
            .adopt_physical_socket(punched_socket)
            .map_err(|e| e.to_string())?;
        Self::connect_with_hybrid_socket(
            hybrid_socket,
            server_addr,
            client_identity,
            pinned_server_ed25519,
            keep_alive_tier,
        )
        .await
    }

    pub async fn connect_with_hybrid_socket(
        hybrid_socket: Arc<VibeHybridUdpSocket>,
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
    ) -> Result<Self, String> {
        Self::connect_routed(hybrid_socket, server_addr, client_identity, pinned_server_ed25519,
            keep_alive_tier, crate::controller_route::ControllerRoute::current()?).await
    }

    pub(crate) async fn connect_routed(
        hybrid_socket: Arc<VibeHybridUdpSocket>,
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
        route: crate::controller_route::ControllerRoute,
    ) -> Result<Self, String> {
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &pinned_server_ed25519) {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        let socket_budget = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_RACE_SOCKETS));
        let (hybrid_socket, server_addr, endpoint, connection, pacing, via_socks5) =
            Self::connect_routed_transport(
                Some(hybrid_socket),
                server_addr,
                client_identity,
                pinned_server_ed25519,
                keep_alive_tier,
                route,
                socket_budget,
            )
            .await?;
        Self::finish_connect(
            hybrid_socket,
            server_addr,
            client_identity,
            pinned_server_ed25519,
            endpoint,
            connection,
            pacing,
            via_socks5,
        )
        .await
    }

    /// Races an ordered list of candidate addresses at the pinned mTLS QUIC transport layer
    /// (250 ms Happy Eyeballs stagger, capped at 4 concurrent UDP sockets) before spawning
    /// client RX tasks or launching a session. Drops all losing transport futures immediately
    /// on first success or on any `-403` / `-409` rejection.
    pub(crate) async fn connect_routed_any(
        candidates: &[SocketAddr],
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
        route: crate::controller_route::ControllerRoute,
    ) -> Result<Self, String> {
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &pinned_server_ed25519) {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        let mut unique: Vec<SocketAddr> = Vec::with_capacity(candidates.len());
        for &addr in candidates {
            if !unique.contains(&addr) {
                unique.push(addr);
            }
        }
        if unique.is_empty() {
            return Err("no candidate addresses".to_string());
        }
        let socket_budget = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_RACE_SOCKETS));
        let (hybrid_socket, server_addr, endpoint, connection, pacing, via_socks5) =
            if unique.len() == 1 {
                Self::connect_routed_transport(
                    None,
                    unique[0],
                    client_identity,
                    pinned_server_ed25519,
                    keep_alive_tier,
                    route,
                    socket_budget,
                )
                .await?
            } else {
                let id_owned = client_identity.clone();
                race_staggered(
                    unique,
                    CANDIDATE_STAGGER,
                    MAX_CONCURRENT_RACE_SOCKETS,
                    move |addr| {
                        let id = id_owned.clone();
                        let budget = socket_budget.clone();
                        async move {
                            Self::connect_routed_transport(
                                None,
                                addr,
                                &id,
                                pinned_server_ed25519,
                                keep_alive_tier,
                                route,
                                budget,
                            )
                            .await
                        }
                    },
                )
                .await?
            };
        Self::finish_connect(
            hybrid_socket,
            server_addr,
            client_identity,
            pinned_server_ed25519,
            endpoint,
            connection,
            pacing,
            via_socks5,
        )
        .await
    }

    async fn connect_routed_transport(
        existing_socket: Option<Arc<VibeHybridUdpSocket>>,
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        keep_alive_tier: KeepAliveTier,
        route: crate::controller_route::ControllerRoute,
        socket_budget: Arc<tokio::sync::Semaphore>,
    ) -> Result<
        (
            Arc<VibeHybridUdpSocket>,
            SocketAddr,
            Endpoint,
            Connection,
            Arc<SharedGccPacingHandle>,
            bool,
        ),
        String,
    > {
        let tun_candidates: Vec<u32> = default_client_tunnel()
            .filter(|tun| {
                decode_stateless_tunnel_ula(server_addr).is_none()
                    && tun.resolve_virtual_ip(server_addr.ip()).is_none()
            })
            .map(|tun| tun.reachable_peers())
            .unwrap_or_default();

        let direct_permit = socket_budget
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "socket race closed".to_string())?;
        let hybrid_socket = match existing_socket {
            Some(sock) => sock,
            None => {
                let bind_any: SocketAddr = if server_addr.is_ipv6() {
                    "[::]:0".parse().unwrap()
                } else {
                    "0.0.0.0:0".parse().unwrap()
                };
                VibeHybridUdpSocket::bind_hybrid(bind_any, 2).map_err(|e| e.to_string())?
            }
        };
        hybrid_socket.set_client_canonical_remote(Some(server_addr));
        let primary_res = if !tun_candidates.is_empty() {
            match tokio::time::timeout(
                DIRECT_BEFORE_TUNNEL_HEAD_START,
                Self::pinned_transport(
                    hybrid_socket.clone(),
                    server_addr,
                    client_identity,
                    pinned_server_ed25519,
                    keep_alive_tier,
                    route,
                    ALPN_VIBE_STREAM,
                ),
            )
            .await
            {
                Ok(res) => res,
                Err(_) => Err("QUIC direct connect timed out before tunnel fallback".to_string()),
            }
        } else {
            Self::pinned_transport(
                hybrid_socket.clone(),
                server_addr,
                client_identity,
                pinned_server_ed25519,
                keep_alive_tier,
                route,
                ALPN_VIBE_STREAM,
            )
            .await
        };

        match primary_res {
            Ok((endpoint, connection, pacing, via_socks5)) => Ok((
                hybrid_socket,
                server_addr,
                endpoint,
                connection,
                pacing,
                via_socks5,
            )),
            Err(primary_err) if !tun_candidates.is_empty() && !is_fatal_connect_error(&primary_err) => {
                // Release the direct socket permit before launching bounded parallel tunnel probes.
                drop(direct_permit);
                drop(hybrid_socket);
                let id_owned = client_identity.clone();
                let tun_res = race_staggered(
                    tun_candidates,
                    TUNNEL_PEER_STAGGER,
                    MAX_CONCURRENT_TUNNEL_PEERS,
                    move |peer_id| {
                        let id = id_owned.clone();
                        let budget = socket_budget.clone();
                        async move {
                            let _permit = budget
                                .acquire_owned()
                                .await
                                .map_err(|_| "socket race closed".to_string())?;
                            let ula_addr = encode_stateless_tunnel_ula(peer_id, 1);
                            // Fallback sessions can subsequently move to a physical LAN.
                            let tun_sock = VibeHybridUdpSocket::bind_hybrid(
                                "0.0.0.0:0".parse().unwrap(),
                                2,
                            )
                            .map_err(|e| e.to_string())?;
                            tun_sock.set_tunnel_epoch(1);
                            tun_sock.set_client_canonical_remote(Some(ula_addr));
                            let (endpoint, connection, pacing, via_socks5) = tokio::time::timeout(
                                Duration::from_millis(2400),
                                Self::pinned_transport(
                                    tun_sock.clone(),
                                    ula_addr,
                                    &id,
                                    pinned_server_ed25519,
                                    keep_alive_tier,
                                    crate::controller_route::ControllerRoute::System,
                                    ALPN_VIBE_STREAM,
                                ),
                            )
                            .await
                            .map_err(|_| "QUIC tunnel peer connect timed out".to_string())??;
                            Ok((tun_sock, ula_addr, endpoint, connection, pacing, via_socks5))
                        }
                    },
                )
                .await;
                match tun_res {
                    Ok(winner) => Ok(winner),
                    Err(err) if is_fatal_connect_error(&err) => Err(err),
                    Err(_) => Err(primary_err),
                }
            }
            Err(e) => Err(e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_connect(
        hybrid_socket: Arc<VibeHybridUdpSocket>,
        mut server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        pinned_server_ed25519: [u8; 32],
        endpoint: Endpoint,
        connection: Connection,
        pacing: Arc<SharedGccPacingHandle>,
        via_socks5: bool,
    ) -> Result<Self, String> {

        // Peer RPC can establish a native route before the first QUIC packet.
        // Keep the overlay peer as a future handover target but report the actual path.
        let (init_tunnel_peer_id, init_ep) =
            if let Some((ula_peer, ula_ep)) = decode_stateless_tunnel_ula(server_addr) {
                hybrid_socket.set_tunnel_epoch(ula_ep);
                (ula_peer, normalize_tunnel_epoch(ula_ep))
            } else if let Some(pid) = hybrid_socket
                .tunnel_endpoint()
                .and_then(|t| t.resolve_virtual_ip(server_addr.ip()))
            {
                (pid, 1)
            } else {
                (0, 1)
            };

        if init_tunnel_peer_id != 0 && let Some(actual) = hybrid_socket.active_client_physical_peer() {
            server_addr = actual;
        }
        let boot_mono = Instant::now();
        let enable_raw_shard_tap = Arc::new(AtomicBool::new(false));
        let reassembler = Arc::new(Mutex::new(VideoFrameReassembler::new_for_client_queue()));
        let tw_arrival_tracker = Arc::new(Mutex::new(TwSeqArrivalTracker::new()));
        let video_limits = Arc::new(crate::video_queue::QueueLimits::default());
        reassembler.lock().unwrap().limits = Some(video_limits.clone());
        let rx_wakeup_notify = Arc::new(tokio::sync::Notify::new());
        let recent_frame_spans = Arc::new(Mutex::new(VecDeque::with_capacity(16)));
        let video_q = Arc::new(Mutex::new(VecDeque::new()));
        let decoded_video_q = Arc::new(Mutex::new(VecDeque::new()));
        let reassembled_q = Arc::new(Mutex::new(VecDeque::with_capacity(DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP)));
        let timing_probe_q = Arc::new(Mutex::new(VecDeque::with_capacity(128)));
        let video_aux_q = Arc::new(Mutex::new(VecDeque::with_capacity(128)));
        let reassembled_aux_q = Arc::new(Mutex::new(VecDeque::with_capacity(32)));
        let audio_q = Arc::new(Mutex::new(VecDeque::with_capacity(128)));
        let spatial_audio_q = Arc::new(Mutex::new(VecDeque::with_capacity(128)));
        let cursor_q = Arc::new(Mutex::new(VecDeque::with_capacity(32)));
        let cursor_ready = Arc::new(tokio::sync::Notify::new());
        let clipboard_q = Arc::new(Mutex::new(VecDeque::with_capacity(32)));
        let presence_q = Arc::new(Mutex::new(VecDeque::with_capacity(32)));
        let notice_q = Arc::new(Mutex::new(VecDeque::with_capacity(16)));
        let host_file_offers_q = Arc::new(Mutex::new(VecDeque::with_capacity(16)));
        let client_file_notices_q = Arc::new(Mutex::new(VecDeque::with_capacity(32)));
        let e2e_analyzer = Arc::new(Mutex::new(E2eBottleneckAnalyzer::new()));
        let last_path_generation = Arc::new(AtomicU64::new(0));
        let path_reset_count = Arc::new(AtomicU64::new(0));
        let handover_gen = Arc::new(AtomicU64::new(0));
        let last_network_hint = Arc::new(AtomicU64::new(0));
        let confirmed_tunnel_epoch = Arc::new(AtomicU8::new(init_ep));
        let tunnel_server_peer_id = Arc::new(AtomicU32::new(init_tunnel_peer_id));
        let breakout_in_flight = Arc::new(AtomicBool::new(false));
        let feedback_seq_counter = Arc::new(AtomicU32::new(1));
        let pair_punch_secret =
            client_identity.derive_static_pair_punch_secret(&pinned_server_ed25519);

        let desktop_patches = Arc::new(crate::desktop_patch::PatchInbox::default());
        let video_ready = Arc::new(crate::video_signal::VideoSignal::default());
        let audio_ready = Arc::new(crate::video_signal::VideoSignal::default());
        let network_debug = Arc::new(crate::network_debug::ClientDebug::default());
        spawn_client_rx_tasks(ClientRxContext {
            network_debug: network_debug.clone(),
            desktop_patches: desktop_patches.clone(),
            video_ready: video_ready.clone(),
            audio_ready: audio_ready.clone(),
            connection: connection.clone(),
            hybrid_socket: hybrid_socket.clone(),
            boot_mono,
            enable_raw_shard_tap: enable_raw_shard_tap.clone(),
            reassembler: reassembler.clone(),
            tw_arrival_tracker: tw_arrival_tracker.clone(),
            video_limits: video_limits.clone(),
            rx_wakeup_notify: rx_wakeup_notify.clone(),
            recent_frame_spans: recent_frame_spans.clone(),
            video_q: video_q.clone(),
            decoded_video_q: decoded_video_q.clone(),
            reassembled_q: reassembled_q.clone(),
            timing_probe_q: timing_probe_q.clone(),
            video_aux_q: video_aux_q.clone(),
            reassembled_aux_q: reassembled_aux_q.clone(),
            audio_q: audio_q.clone(),
            spatial_audio_q: spatial_audio_q.clone(),
            cursor_q: cursor_q.clone(),
            cursor_ready: cursor_ready.clone(),
            clipboard_q: clipboard_q.clone(),
            notice_q: notice_q.clone(),
            host_file_offers_q: host_file_offers_q.clone(),
            e2e_analyzer: e2e_analyzer.clone(),
            last_path_generation: last_path_generation.clone(),
            path_reset_count: path_reset_count.clone(),
            confirmed_tunnel_epoch: confirmed_tunnel_epoch.clone(),
            feedback_seq_counter: feedback_seq_counter.clone(),
        });

        let ctrl_pair = match connection.open_bi().await {
            Ok(pair) => Some(pair),
            Err(quinn::ConnectionError::ApplicationClosed(ref ac))
                if ac.error_code.into_inner() == 409 =>
            {
                return Err(VibeError::SelfLoopbackForbidden.to_string());
            }
            Err(_) => None,
        };
        let ime_stream = if let Ok(mut uni) = connection.open_uni().await {
            write_channel_open_header(&mut uni, CHANNEL_IME, 0)
                .await
                .ok()
                .map(|_| uni)
        } else {
            None
        };
        let clip_stream = if let Ok(mut uni) = connection.open_uni().await {
            write_channel_open_header(&mut uni, CHANNEL_CLIPBOARD, 0)
                .await
                .ok()
                .map(|_| uni)
        } else {
            None
        };

        let dual_path_race = DualPathRaceController::new(
            endpoint.clone(),
            hybrid_socket.clone(),
            server_addr,
            connection.clone(),
            via_socks5,
            pinned_server_ed25519,
            pair_punch_secret,
            pacing.clone(),
            reassembler.clone(),
            rx_wakeup_notify.clone(),
            tw_arrival_tracker.clone(),
            e2e_analyzer.clone(),
            last_path_generation.clone(),
            handover_gen.clone(),
            confirmed_tunnel_epoch.clone(),
            tunnel_server_peer_id.clone(),
            last_network_hint.clone(),
            breakout_in_flight.clone(),
        );

        Ok(Self {
            endpoint,
            hybrid_socket,
            logical_server_addr: server_addr,
            input_dispatch: Default::default(),
            pointer: Default::default(),
            ime_writes: Default::default(),
            keyboard: crate::keyboard_stream::KeyboardSender::new(connection.clone()),
            connection,
            pacing_handle: pacing,
            pinned_server_ed25519,
            host_display_mode: [0; 3],
            host_privacy_screen_active: AtomicBool::new(false),
            // The desktop and mobile launch paths replace this with the signed
            // bootstrap capability before exposing any live controls.
            host_virtual_display_capable: AtomicBool::new(true),
            mic_uplink_active: AtomicBool::new(false),
            relay_consent_pending: AtomicBool::new(false),
            performance_plan: AtomicU64::new(0),
            experiments: Default::default(),
            via_socks5,
            desktop_patches,
            video_ready,
            audio_ready,
            enable_raw_shard_tap,
            reassembler,
            tw_arrival_tracker,
            video_limits,
            rx_wakeup_notify,
            recent_frame_spans,
            received_video_shards: video_q,
            received_decoded_video_shards: decoded_video_q,
            received_reassembled_frames: reassembled_q,
            received_timing_probes: timing_probe_q,
            received_video_aux_shards: video_aux_q,
            received_reassembled_video_aux: reassembled_aux_q,
            received_audio_frames: audio_q,
            received_spatial_audio_frames: spatial_audio_q,
            received_cursors: cursor_q,
            cursor_ready,
            received_clipboards: clipboard_q,
            clipboard_feed: Default::default(),
            received_presence_events: presence_q,
            received_control_notices: notice_q,
            host_file_offers_q,
            client_file_notices_q,
            e2e_analyzer,
            last_path_generation,
            path_reset_count,
            handover_gen,
            last_network_hint,
            last_handover_epoch: AtomicU32::new(0),
            confirmed_tunnel_epoch,
            tunnel_server_peer_id,
            uplink_tw_seq: CachePadded::new(AtomicU32::new(1)),
            feedback_seq_counter,
            key_edge_rings: CachePadded::new(Mutex::new(HashMap::new())),
            persistent_ctrl_bi: Arc::new(tokio::sync::Mutex::new(ctrl_pair)),
            persistent_ime_uni: PersistentUniChannel::with_preopened(
                CHANNEL_IME,
                EXT_FRAME_IME,
                ime_stream,
            ),
            persistent_clipboard_uni: PersistentUniChannel::with_preopened(
                CHANNEL_CLIPBOARD,
                EXT_FRAME_CLIPBOARD,
                clip_stream,
            ),
            persistent_touch_uni: PersistentUniChannel::new(CHANNEL_TOUCH, EXT_FRAME_TOUCH),
            file_transfer_pool: std::array::from_fn(|_| {
                PersistentUniChannel::new_with_priority(
                    CHANNEL_FILE,
                    EXT_FRAME_FILE,
                    SCAVENGER_FILE_STREAM_PRIORITY,
                )
            }),
            timing: Default::default(),
            network_debug,
            liveness: PeerLivenessTracker::default(),
            last_source_rotation: Mutex::new(None),
            breakout_in_flight,
            dual_path_race,
            boot_mono,
        })
    }

    pub fn set_raw_shard_tap(&self, enabled: bool) {
        self.enable_raw_shard_tap.store(enabled, Ordering::Release);
    }

    pub fn is_raw_shard_tap_enabled(&self) -> bool {
        self.enable_raw_shard_tap.load(Ordering::Acquire)
    }

    pub fn set_auto_confirm_ltr(&self, enabled: bool) {
        self.reassembler
            .lock()
            .unwrap()
            .set_auto_confirm_ltr(enabled);
        self.rx_wakeup_notify.notify_one();
    }

    pub fn set_max_reassembled_queue_len(&self, max_len: usize) {
        self.video_limits.cap.store(max_len.clamp(1, DEFAULT_CLIENT_REASSEMBLED_QUEUE_CAP), Ordering::Release);
    }

    pub fn drain_unified_tw_arrival_window(
        &self,
        max_samples: usize,
    ) -> (u16, u16, Vec<crate::protocol::PacketArrivalSample>) {
        self.tw_arrival_tracker
            .lock()
            .unwrap()
            .drain_window_snapshot(max_samples)
    }

    pub fn pop_reassembled_video_frame(&self) -> Option<ReassembledVideoFrame> {
        self.next_video(usize::MAX).ok().flatten()
    }

    /// `LTR-R5-01`: Snapshots authoritative LTR state (including `bits[3:2]` `valid_slots_low2`),
    /// monotonically allocates `feedback_seq`, and enqueues the bounded QUIC feedback datagram
    /// inside `self.reassembler`'s single critical section.
    pub fn confirm_ltr_decoded(
        &self,
        track_id: u8,
        ltr_slot: u8,
        frame_id: u32,
    ) -> Result<bool, String> {
        let mut reasm = self.reassembler.lock().unwrap();
        if !reasm.confirm_ltr_decoded(track_id, ltr_slot & 0x03, frame_id) {
            return Ok(false);
        }
        self.send_ltr_feedback_locked(&reasm, track_id)?;
        Ok(true)
    }

    pub(crate) fn send_ltr_feedback_locked(
        &self,
        reasm: &VideoFrameReassembler,
        track_id: u8,
    ) -> Result<(), String> {
        let needs_repair = reasm.needs_ltr_repair(track_id);
        let auth_ltr = reasm.confirmed_ltr_for_track(track_id);
        let decoded = reasm.track_gates.get(&track_id).and_then(|g| g.last_decoded_frame_id);
        let valid_low2 = reasm.valid_ltr_slots_mask_for_track(track_id) & 0x03;
        let (pending, avg_dec_u16) = reasm.pressure(Instant::now());
        let (has_ltr, rep_slot, rep_fid) = match auth_ltr {
            Some((s, fid)) => (true, s, fid),
            None => (false, 0, 0),
        };
        let fb = TransportFeedbackPacket {
            feedback_seq: self.feedback_seq_counter.fetch_add(1, Ordering::AcqRel),
            received_packets_window: 0,
            lost_packets_window: 0,
            decoder_pending_frames: pending,
            track_id,
            ltr_control_byte: TransportFeedbackPacket::pack_ltr_control_v12_auth_with_mask(
                needs_repair,
                decoded.is_some(),
                has_ltr,
                rep_slot,
                valid_low2,
            ),
            avg_decode_time_us: avg_dec_u16,
            last_acked_ltr_frame_id: rep_fid,
            last_decoded_frame_id: decoded.unwrap_or(0),
            samples: Vec::new(),
            extra_track_blocks: Vec::new(),
        };
        let max_dgram = self
            .connection
            .max_datagram_size()
            .unwrap_or(TransportFeedbackPacket::MAX_SAFE_FEEDBACK_BYTES);
        self.connection
            .send_datagram(fb.encode_bounded(max_dgram))
            .map_err(|e| format!("send_transport_feedback failed: {}", e))
    }

    pub fn hybrid_socket(&self) -> &Arc<VibeHybridUdpSocket> {
        &self.hybrid_socket
    }

    pub fn tunnel_server_peer_id(&self) -> u32 {
        self.tunnel_server_peer_id.load(Ordering::Acquire)
    }

    pub fn dual_race_cutovers(&self) -> u64 {
        self.dual_path_race.cutovers_executed()
    }

    pub fn effective_server_addr(&self) -> SocketAddr {
        self.hybrid_socket
            .current_peer_override_target()
            .unwrap_or(self.logical_server_addr)
    }

    pub fn max_datagram_size(&self) -> Option<usize> {
        self.connection.max_datagram_size()
    }

    /// Distinguishes remote host-initiated terminal disconnect (`VSP_ERR_HOST_DISCONNECTED = -410`)
    /// from transient transport drops (`-1`).
    pub fn terminal_close_code(&self) -> Option<i32> {
        let reason = self.connection.close_reason()?;
        match reason {
            quinn::ConnectionError::ApplicationClosed(ac) => {
                let code = ac.error_code.into_inner();
                if code == u64::from(crate::protocol::QUIC_CLOSE_HOST_UPDATING) {
                    return Some(crate::protocol::VSP_ERR_HOST_UPDATING);
                }
                if code == u64::from(QUIC_CLOSE_HOST_DISCONNECTED)
                    || code == 401
                    || code == 403
                    || code == 409
                    || code == 0
                {
                    Some(VSP_ERR_HOST_DISCONNECTED)
                } else {
                    Some(-1)
                }
            }
            _ => Some(-1),
        }
    }

    /// Evaluates QUIC transport-level liveness without mistaking a 0-FPS still desktop for a stall:
    /// - `0`: link healthy;
    /// - `2` (`VSP_WAIT_LINK_STALLED`): >= `3,000 ms` with zero inbound UDP packets despite active `500 ms` ACK probes;
    /// - `-410` (`VSP_ERR_HOST_DISCONNECTED`): remote host intentionally disconnected session;
    /// - `-1`: connection closed or >= `10,000 ms` completely unresponsive (closes socket with `408`).
    pub fn check_peer_liveness(&self) -> i32 {
        const PROBE_START_MS: u64 = 1_200;
        const PROBE_INTERVAL_MS: u64 = 500;
        const STALL_WARN_MS: u64 = 3_000;
        const DEAD_TIMEOUT_MS: u64 = 10_000;

        if let Some(code) = self.terminal_close_code() {
            return code;
        }
        self.dual_path_race.step_tick();
        let now_ms = (self.boot_mono.elapsed().as_millis() as u64).max(1);
        let rx_dgrams = self.connection.stats().udp_rx.datagrams;
        let prev_dgrams = self.liveness.last_rx_datagrams.swap(rx_dgrams, Ordering::AcqRel);
        let last_rx = self.liveness.last_rx_mono_ms.load(Ordering::Acquire);
        if last_rx == 0 || rx_dgrams != prev_dgrams {
            self.liveness.last_rx_mono_ms.store(now_ms, Ordering::Release);
            return 0;
        }
        let silent_ms = now_ms.saturating_sub(last_rx);
        if silent_ms >= DEAD_TIMEOUT_MS {
            self.connection.close(
                quinn::VarInt::from_u32(408),
                b"peer-unresponsive-timeout",
            );
            return -1;
        }
        if silent_ms >= PROBE_START_MS {
            let last_probe = self.liveness.last_probe_mono_ms.load(Ordering::Acquire);
            if now_ms.saturating_sub(last_probe) >= PROBE_INTERVAL_MS {
                self.liveness.last_probe_mono_ms.store(now_ms, Ordering::Release);
                let _ = self.connection.send_datagram(Bytes::new());
            }
        }
        if silent_ms >= STALL_WARN_MS {
            VSP_WAIT_LINK_STALLED
        } else {
            0
        }
    }

    /// Drops the local QUIC transport for reconnect without sending `NOTICE_CLIENT_TEARDOWN`,
    /// so the host retains its virtual display and privacy curtain during seamless reconnect.
    pub fn close_abrupt(&self) {
        self.pointer.clear();
        self.stop_clipboard_feed();
        if self.connection.close_reason().is_none() {
            self.connection
                .close(quinn::VarInt::from_u32(408), b"transport-reconnect");
        }
        self.video_ready.notify();
        self.audio_ready.notify();
        self.endpoint
            .close(quinn::VarInt::from_u32(408), b"transport-reconnect");
    }
}

#[cfg(test)]
mod race_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn race_staggered_caps_concurrency_and_cancels_losers() {
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let launched = Arc::new(AtomicUsize::new(0));

        let a = active.clone();
        let p = peak.clone();
        let l = launched.clone();
        let res = race_staggered(
            vec![0usize, 1, 2, 3, 4, 5],
            Duration::from_millis(20),
            MAX_CONCURRENT_RACE_SOCKETS,
            move |idx| {
                let a = a.clone();
                let p = p.clone();
                let l = l.clone();
                async move {
                    l.fetch_add(1, Ordering::SeqCst);
                    let cur = a.fetch_add(1, Ordering::SeqCst) + 1;
                    p.fetch_max(cur, Ordering::SeqCst);
                    struct Guard(Arc<AtomicUsize>);
                    impl Drop for Guard {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    let _g = Guard(a);
                    if idx == 4 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        Ok(idx)
                    } else if idx == 0 {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Err("timeout".to_string())
                    } else {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        Err("slow".to_string())
                    }
                }
            },
        )
        .await;

        assert_eq!(res, Ok(4));
        assert!(
            peak.load(Ordering::SeqCst) <= MAX_CONCURRENT_RACE_SOCKETS,
            "peak concurrency exceeded cap: {}",
            peak.load(Ordering::SeqCst)
        );
        // Allow aborted tasks a brief tick to run Drop.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn race_staggered_aborts_immediately_on_403() {
        let launched = Arc::new(AtomicUsize::new(0));
        let l = launched.clone();
        let res: Result<usize, String> = race_staggered(
            vec![0usize, 1],
            Duration::from_millis(250),
            MAX_CONCURRENT_RACE_SOCKETS,
            move |idx| {
                let l = l.clone();
                async move {
                    l.fetch_add(1, Ordering::SeqCst);
                    if idx == 0 {
                        Err("QUIC mTLS certificate verification rejected (-403)".to_string())
                    } else {
                        Ok(1)
                    }
                }
            },
        )
        .await;

        assert!(matches!(res, Err(ref e) if is_fatal_connect_error(e)));
        assert_eq!(launched.load(Ordering::SeqCst), 1);
    }
}
