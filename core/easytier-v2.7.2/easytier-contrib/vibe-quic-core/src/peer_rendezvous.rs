//! A pre-session, paired-only race. EasyTier continues to establish its
//! direct tunnel while its control route carries a bounded candidate exchange.
//! A single winning socket goes to QUIC; RPC never carries QUIC/application data.
mod auth;
mod mapping;
pub(crate) mod presence;
mod race;
mod warm;

/// Schedule only for a previously paired target. The cached socket carries
/// no session authority. Each connection still performs authenticated RPC and TLS.
pub fn prewarm_paired_mesh(target: &str, pinned_key: &str) -> bool {
    warm::start(target, pinned_key).is_some()
}

pub fn network_changed() {
    crate::phys_net::set_android_active_network_handle(0);
    warm::discard();
    mapping::clear();
    crate::nat_rendezvous::invalidate_observations();
}

pub fn network_changed_preserving_fresh_handle(observed_before: u64) {
    crate::phys_net::clear_android_active_network_handle_if_eq(observed_before);
    warm::discard();
    mapping::clear();
    crate::nat_rendezvous::invalidate_observations();
}
pub(crate) mod telemetry;
pub use telemetry::Startup;

use prost::Message;
use std::net::SocketAddr;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crate::crypto_pair::VibeIdentity;
use crate::protocol::{PERM_CLIPBOARD, PERM_FILE, PERM_LAUNCH, PERM_PRESENCE};
use crate::server::VibeServerState;
use crate::transport::{InProcessTunnelEndpoint, TransportLinkClass, VibeHybridUdpSocket};
use crate::transport_ula::{decode_stateless_tunnel_ula, unmap_v4_socket_addr};

pub type RpcFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + Send + 'static>>;
pub trait PeerRendezvousHandler: Send + Sync + 'static {
    fn handle(&self, peer: u32, request: Vec<u8>) -> RpcFuture;
}

const DENIED: &str = "peer rendezvous unavailable";
type Pipe = dyn InProcessTunnelEndpoint;

#[derive(Default)]
pub(crate) struct Host {
    guard: auth::Guard,
    discovery: presence::Discovery,
}

// The two messages are independent. Losing or reordering Prepare cannot block
// the later mapped candidate. No pending request survives a race cancellation.
#[derive(Clone, PartialEq, Message)]
struct Offer {
    #[prost(uint32, tag = "1")]
    permission: u32,
    #[prost(bool, tag = "2")]
    mapped: bool,
    #[prost(string, tag = "3")]
    endpoint: String,
}

#[derive(Clone, PartialEq, Message)]
struct Answer {
    #[prost(string, repeated, tag = "1")]
    endpoints: Vec<String>,
}

#[derive(Clone)]
struct Service {
    state: Weak<VibeServerState>,
    pipe: Weak<Pipe>,
    mapping: Arc<std::sync::Mutex<Option<Mapping>>>,
}

// One short-lived sample per attached pipe. Prepare and the mapped offer
// can arrive in either order. A rebind never inherits another pipe's result.
struct Mapping {
    generation: (u64, u64),
    started: Instant,
    sample: Arc<tokio::sync::OnceCell<Option<SocketAddr>>>,
}
impl Service {
    fn sample(
        &self,
        generation: (u64, u64),
    ) -> (Arc<tokio::sync::OnceCell<Option<SocketAddr>>>, bool) {
        let mut slot = self.mapping.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = slot.as_ref()
            && m.generation == generation
            && m.started.elapsed()
                < if matches!(m.sample.get(), Some(None)) {
                    Duration::from_millis(100)
                } else {
                    Duration::from_millis(1500)
                }
        {
            return (m.sample.clone(), false);
        }
        let sample = Arc::new(tokio::sync::OnceCell::new());
        *slot = Some(Mapping {
            generation,
            started: Instant::now(),
            sample: sample.clone(),
        });
        (sample, true)
    }
}

pub(crate) fn install(state: &Arc<VibeServerState>) {
    if let Some(pipe) = state.hybrid_socket.tunnel_endpoint()
        && pipe.supports_peer_rendezvous()
        && pipe.allows_physical_breakout()
    {
        pipe.install_peer_rendezvous(Arc::new(Service {
            state: Arc::downgrade(state),
            pipe: Arc::downgrade(&pipe),
            mapping: Default::default(),
        }));
    }
}

fn current(socket: &VibeHybridUdpSocket, pipe: &Arc<Pipe>) -> bool {
    pipe.allows_physical_breakout()
        && socket
            .tunnel_endpoint()
            .is_some_and(|p| Arc::ptr_eq(&p, pipe))
}

impl PeerRendezvousHandler for Service {
    fn handle(&self, peer: u32, request: Vec<u8>) -> RpcFuture {
        let registration = self.clone();
        Box::pin(async move {
            let state = registration.state.upgrade().ok_or(DENIED)?;
            let pipe = registration.pipe.upgrade().ok_or(DENIED)?;
            let socket = &state.hybrid_socket;
            if !current(socket, &pipe) {
                return Err(DENIED.into());
            }
            let local = pipe.local_peer_id();
            let service = &state.peer_rendezvous;
            if presence::is_discovery(&request) {
                return service
                    .discovery
                    .answer(&state.identity, local, peer, &request);
            }
            let (bytes, reply) =
                service
                    .guard
                    .accept(&state.identity, local, peer, &request, |key| {
                        state.authorized_ed25519.contains_key(key)
                    })?;
            let offer = Offer::decode(&*bytes).map_err(|_| DENIED)?;
            let key = reply.client();
            let allowed = || {
                state
                    .authorized_ed25519
                    .get(&key)
                    .is_some_and(|g| g.permissions_mask & offer.permission != 0)
            };
            if !matches!(
                offer.permission,
                PERM_LAUNCH | PERM_PRESENCE | PERM_FILE | PERM_CLIPBOARD
            ) || !allowed()
                || (!offer.mapped && !offer.endpoint.is_empty())
                || offer.endpoint.len() > 64
                || (pipe.loopback_mesh() && offer.mapped)
            {
                return Err(DENIED.into());
            }
            let scope = pipe.traversal_scope();
            let generation = (scope.0, socket.physical_rebind_count());
            let local_addr = unmap_v4_socket_addr(socket.os_local_addr());
            let mut addresses = Vec::new();
            if pipe.loopback_mesh() {
                if !local_addr.ip().is_loopback() {
                    return Err(DENIED.into());
                }
                addresses.push(local_addr);
            } else if offer.mapped {
                let candidate = if offer.endpoint.is_empty() {
                    None
                } else {
                    let addr = offer.endpoint.parse::<SocketAddr>().map_err(|_| DENIED)?;
                    if !race::valid_public(addr) {
                        return Err(DENIED.into());
                    }
                    Some(addr)
                };
                let (sample, _) = registration.sample(generation);
                let mapped = *sample
                    .get_or_init(|| async { mapping::host(socket, &pipe, scope).await })
                    .await;
                if !current(socket, &pipe)
                    || !allowed()
                    || pipe.traversal_scope() != scope
                    || socket.physical_rebind_count() != generation.1
                {
                    return Err(DENIED.into());
                }
                if let Some(a) = mapped.filter(|a| race::valid_public(*a)) {
                    addresses.push(a);
                }
                // One outbound opening packet on the listening socket. Never
                // overwrite an active stream's token or start a background wave.
                if let Some(addr) = candidate {
                    let id = crate::crypto_pair::generate_nonce_16()?;
                    let mut packet =
                        [0u8; crate::net_policy::VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
                    let n = crate::stun_mux::encode_vsp_zero_amp_stun_request_stack(
                        &id[..12].try_into().unwrap(),
                        crate::stun_mux::PrflxProbePayload {
                            punch_token: 0,
                            role: 1,
                            flags: 1,
                            wave_seq: 0,
                        },
                        &mut packet,
                    );
                    let _ = socket.send_raw_physical_datagram(addr, &packet[..n]);
                }
            } else {
                let (sample, start) = registration.sample(generation);
                if start {
                    let sock = socket.clone();
                    let owner = Arc::downgrade(&pipe);
                    tokio::spawn(async move {
                        if let Some(p) = owner.upgrade().filter(|p| current(&sock, p)) {
                            // No peer packets are emitted by this warmup.
                            sample
                                .get_or_init(|| async { mapping::host(&sock, &p, scope).await })
                                .await;
                        }
                    });
                }
                let (mut local_addrs, mapped_wan) = tokio::task::spawn_blocking(move || {
                    let direct =
                        crate::nat_rendezvous::gather_local_direct_endpoints(local_addr.port(), None);
                    let wan = crate::portmap_gateway::resolve_effective_wan_endpoint_blocking(
                        local_addr.port(),
                    );
                    (direct, wan)
                })
                .await
                .map_err(|_| DENIED)?;
                append_wan_candidate(&mut local_addrs, mapped_wan);
                addresses = local_addrs;
            }
            if !current(socket, &pipe) || !allowed() {
                return Err(DENIED.into());
            }
            reply.seal(
                &Answer {
                    endpoints: addresses
                        .into_iter()
                        .take(6)
                        .map(|a| a.to_string())
                        .collect(),
                }
                .encode_to_vec(),
            )
        })
    }
}

fn append_wan_candidate(addresses: &mut Vec<SocketAddr>, wan: Option<SocketAddr>) {
    if let Some(mapped) = wan
        && race::valid_public(mapped)
        && !addresses.contains(&mapped)
    {
        if addresses.len() >= 6 {
            addresses.truncate(5);
        }
        addresses.push(mapped);
    }
}

fn peer_for(pipe: &Pipe, addr: SocketAddr) -> Option<u32> {
    decode_stateless_tunnel_ula(addr)
        .map(|v| v.0)
        .or_else(|| pipe.resolve_virtual_ip(unmap_v4_socket_addr(addr).ip()))
        .filter(|p| *p != 0 && *p != pipe.local_peer_id())
}

fn direct(pipe: &Pipe, peer: u32) -> bool {
    matches!(
        pipe.classify_peer_link(peer),
        Some((
            TransportLinkClass::PunchedP2p | TransportLinkClass::DirectPhysical,
            _
        ))
    )
}

/// Identity discovery is not a media probe. Never feed this timing into STUN
/// reachability or use the returned public key as an automatic pairing grant.
pub(crate) fn probe_identity(
    target: &str,
    timeout: Duration,
) -> Option<Result<([u8; 32], u64), String>> {
    let pipe = crate::transport_ula::default_client_tunnel()?;
    let addr = target.split('#').next()?.parse().ok()?;
    let peer = peer_for(&*pipe, addr)?;
    if !pipe.supports_peer_rendezvous() || !pipe.allows_physical_breakout() || direct(&*pipe, peer)
    {
        return None;
    }
    let start = Instant::now();
    let result = crate::ffi_block_on(async {
        tokio::time::timeout(timeout, presence::discover(&*pipe, peer))
            .await
            .map_err(|_| DENIED.to_owned())?
    });
    if !crate::transport_ula::default_client_tunnel().is_some_and(|p| Arc::ptr_eq(&pipe, &p))
        || peer_for(&*pipe, addr) != Some(peer)
    {
        return Some(Err(DENIED.into()));
    }
    Some(result.map(|key| (key, start.elapsed().as_micros().max(1) as u64)))
}

pub(crate) use race::before_connect;

#[cfg(test)]
mod timing_tests {
    use super::*;
    #[test]
    fn cached_failure_cannot_suppress_the_next_attempt() {
        let service = Service {
            state: Weak::new(),
            pipe: {
                let x: Weak<crate::transport_ula::InMemoryTunnelPair> = Weak::new();
                x
            },
            mapping: Default::default(),
        };
        let (empty, _) = service.sample((1, 0));
        empty.set(None).unwrap();
        service.mapping.lock().unwrap().as_mut().unwrap().started -= Duration::from_millis(250);
        let (next, fresh) = service.sample((1, 0));
        assert!(fresh && !Arc::ptr_eq(&empty, &next));
        next.set(Some("1.1.1.1:5000".parse().unwrap())).unwrap();
        assert!(Arc::ptr_eq(&next, &service.sample((1, 0)).0));
        assert!(service.sample((2, 0)).1);
        assert!(service.sample((2, 1)).1);
    }

    #[test]
    fn wan_candidate_preserves_six_entry_cap_and_rejects_non_public_addresses() {
        let mut addrs: Vec<SocketAddr> = (1..=6)
            .map(|i| format!("192.168.1.{i}:47999").parse().unwrap())
            .collect();
        // CGNAT and RFC 1918 candidates must be rejected.
        append_wan_candidate(&mut addrs, Some("100.64.1.2:48001".parse().unwrap()));
        append_wan_candidate(&mut addrs, Some("10.0.0.5:48001".parse().unwrap()));
        append_wan_candidate(&mut addrs, Some("1.1.1.1:80".parse().unwrap()));
        assert_eq!(addrs.len(), 6);
        assert!(!addrs.iter().any(|a| a.port() == 48001 || a.port() == 80));

        // Valid public WAN with asymmetric port must be included without exceeding 6 entries.
        let manual_wan: SocketAddr = "8.8.8.8:48001".parse().unwrap();
        append_wan_candidate(&mut addrs, Some(manual_wan));
        assert_eq!(addrs.len(), 6);
        assert!(addrs.contains(&manual_wan));

        // Duplicate insertion is a no-op.
        append_wan_candidate(&mut addrs, Some(manual_wan));
        assert_eq!(addrs.len(), 6);
    }
}
