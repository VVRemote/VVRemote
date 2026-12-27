use super::*;
use crate::controller_route::ControllerRoute;
use crate::nat_candidates::{CandidateKind, DirectCandidate, sanitize_peer_lan_candidates};
use crate::nat_punch::PunchedSocketWinner;
use crate::nat_rendezvous::probes;

use crate::protocol::{ALPN_VIBE_CLIPBOARD, ALPN_VIBE_FILE, ALPN_VIBE_STATUS, ALPN_VIBE_STREAM};
use crate::stun_mux::{current_vp01_time_slot, derive_prflx_punch_token};

pub(super) fn valid_public(addr: SocketAddr) -> bool {
    if addr.port() < 1024
        || crate::net_policy::VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(addr.ip())
    {
        return false;
    }
    match addr.ip() {
        std::net::IpAddr::V4(ip) => crate::portmap_gateway::is_globally_routable_wan_ipv4(ip),
        std::net::IpAddr::V6(ip) => (ip.segments()[0] & 0xe000) == 0x2000,
    }
}

struct Attempt<'a> {
    pipe: &'a Arc<Pipe>,
    peer: u32,
    identity: &'a VibeIdentity,
    host: [u8; 32],
    permission: u32,
    interface: Option<u32>,
    token: u64,
    address: SocketAddr,
    scope: mapping::Scope,
    trace: &'a telemetry::Times,
}

impl Attempt<'_> {
    async fn candidates(
        &self,
        mapped: bool,
        endpoint: Option<SocketAddr>,
    ) -> Option<Vec<DirectCandidate>> {
        let offer = Offer {
            permission: self.permission,
            mapped,
            endpoint: endpoint.map(|a| a.to_string()).unwrap_or_default(),
        };
        let (packet, pending) = auth::request(
            self.identity,
            self.host,
            self.pipe.local_peer_id(),
            self.peer,
            &offer.encode_to_vec(),
        )
        .ok()?;
        let wire = self.pipe.peer_rendezvous(self.peer, packet).await.ok()?;
        let answer = Answer::decode(&*pending.open(&wire).ok()?).ok()?;
        if answer.endpoints.len() > 6 {
            return None;
        }
        let mut raw = Vec::new();
        for s in answer.endpoints {
            let addr = unmap_v4_socket_addr(s.parse().ok()?);
            if addr.port() >= 1024
                && !crate::transport_ula::is_easytier_virtual_ipv4(addr.ip())
                && self.pipe.resolve_virtual_ip(addr.ip()).is_none()
                && !raw.contains(&addr)
            {
                raw.push(addr)
            }
        }
        if self.pipe.loopback_mesh() {
            return Some(
                raw.into_iter()
                    .filter(|a| a.ip().is_loopback())
                    .map(|addr| DirectCandidate {
                        addr,
                        kind: CandidateKind::LanDirect,
                        route_cost: 0,
                        probe_budget_ms: 180,
                    })
                    .collect(),
            );
        }
        let (nets, overlays) = if mapped {
            raw.retain(|a| valid_public(*a));
            (Vec::new(), Vec::new())
        } else {
            tokio::task::spawn_blocking(|| {
                let lan = crate::lan_discovery::enumerate_local_lan_ipv4_subnets();
                let overlay = if crate::phys_net::allow_overlay_adapters() {
                    crate::lan_discovery::enumerate_local_overlay_ipv4_subnets()
                } else {
                    Vec::new()
                };
                (lan, overlay)
            })
            .await
            .ok()?
        };
        Some(sanitize_peer_lan_candidates(&nets, &overlays, None, None, &raw))
    }

    async fn prepare(&self) -> Option<PunchedSocketWinner> {
        let t = Instant::now();
        let candidates = self.candidates(false, None).await?;
        self.trace.prepare(t);
        let local = if self.pipe.loopback_mesh() {
            Some(std::net::UdpSocket::bind("127.0.0.1:0").ok()?)
        } else {
            None
        };
        probes::direct(&candidates, local, self.interface, self.token)
            .await
            .0
            .map(|p| p.0)
    }

    async fn send_mapping(&self) -> Option<PunchedSocketWinner> {
        if self.pipe.loopback_mesh() {
            return None;
        }
        let iface = self.interface;
        let start = Instant::now();
        let key = warm::Key {
            address: self.address,
            host: self.host,
            iface,
            scope: self.scope,
        };
        let local = if let Some(bound) = warm::take(self.pipe, key).await {
            self.trace.warmed();
            bound
        } else {
            mapping::client(self.pipe, self.scope, iface).await?
        };
        self.trace.mapping(start, &local);
        if self.pipe.traversal_scope() != self.scope {
            return None;
        }
        let socket = Some(local.socket);
        let rpc = Instant::now();
        let candidates = self.candidates(true, local.mapped).await?;
        self.trace.reply(rpc, candidates.len());
        if candidates.is_empty() {
            return None;
        }
        // Retain the STUN source port. Repeat only against the announced
        // endpoints to tolerate one lost first probe or an opening NAT filter.
        let mut primary = socket;
        for _ in 0..2 {
            let (hit, reuse) = probes::direct(&candidates, primary.take(), iface, self.token).await;
            if let Some((winner, _)) = hit {
                return Some(winner);
            }
            primary = reuse;
        }
        None
    }

    async fn native(&self) -> Option<PunchedSocketWinner> {
        // Both requests are idempotent and use independent one-shot RPCs.
        // Dropping this future cancels pending candidate collection and all
        // direct probes. The peer does not keep a remote punching task.
        let initial = self.prepare();
        let updated = self.send_mapping();
        tokio::pin!(initial, updated);
        tokio::select! {
            biased;
            a=&mut initial=>if a.is_some(){a}else{updated.await},
            b=&mut updated=>if b.is_some(){b}else{initial.await},
        }
    }
}

pub(crate) async fn before_connect(
    socket: &Arc<VibeHybridUdpSocket>,
    address: SocketAddr,
    identity: &VibeIdentity,
    host: [u8; 32],
    route: ControllerRoute,
    alpn: &[u8],
) -> Result<SocketAddr, String> {
    let Some(pipe) = socket.tunnel_endpoint() else {
        return Ok(address);
    };
    let Some(peer) = peer_for(&*pipe, address) else {
        return Ok(address);
    };
    let same_lan_underlay = pipe
        .peer_underlay_lan_ipv4(peer)
        .is_some_and(crate::lan_discovery::local_lan_contains_ipv4);
    if direct(&*pipe, peer) && (!same_lan_underlay || !pipe.supports_peer_rendezvous() || !pipe.allows_physical_breakout()) {
        socket
            .startup
            .finish(&*pipe, telemetry::Times::default(), telemetry::EXISTING);
        return Ok(address);
    }
    if !pipe.supports_peer_rendezvous() {
        return Ok(address);
    }
    if !pipe.allows_physical_breakout() {
        return if pipe.direct_only() {
            Err(DENIED.into())
        } else {
            Ok(address)
        };
    }
    let interface = match route {
        ControllerRoute::System => None,
        ControllerRoute::Direct { interface_index } => Some(interface_index),
        ControllerRoute::Socks5 { .. } => {
            return if pipe.direct_only() {
                Err(DENIED.into())
            } else {
                Ok(address)
            };
        }
    };
    let permission = match alpn {
        ALPN_VIBE_STREAM => PERM_LAUNCH,
        ALPN_VIBE_STATUS => PERM_PRESENCE,
        ALPN_VIBE_FILE => PERM_FILE,
        ALPN_VIBE_CLIPBOARD => PERM_CLIPBOARD,
        _ => return Ok(address),
    };
    let secret = identity
        .derive_static_pair_punch_secret(&host)
        .ok_or(DENIED)?;
    let token = derive_prflx_punch_token(&secret, current_vp01_time_slot());
    let deadline = tokio::time::Instant::now()
        + Duration::from_millis(if pipe.direct_only() { 1450 } else { 900 });
    let mut trace = telemetry::Times::default();
    let mut retried = false;
    let winner = loop {
        let scope = pipe.traversal_scope();
        let attempt = Attempt {
            address,
            scope,
            trace: &trace,
            pipe: &pipe,
            peer,
            identity,
            host,
            permission,
            interface,
            token,
        };
        // Peer RPC marks the destination active for EasyTier's existing connector.
        // Only race paths, never two live VSP sessions (the second would evict the first).
        let lan_only_upgrade = same_lan_underlay && direct(&*pipe, peer);
        let step_deadline = if lan_only_upgrade {
            (tokio::time::Instant::now() + Duration::from_millis(220)).min(deadline)
        } else {
            deadline
        };
        let winner = tokio::time::timeout_at(step_deadline, async {
            let fut: std::pin::Pin<Box<dyn std::future::Future<Output = Option<PunchedSocketWinner>> + Send>> =
                if lan_only_upgrade {
                    Box::pin(attempt.prepare())
                } else {
                    Box::pin(attempt.native())
                };
            let mut native = fut;
            let mut done = false;
            loop {
                if !current(socket, &pipe)
                    || pipe.traversal_scope() != scope
                    || peer_for(&*pipe, address) != Some(peer)
                    || (!same_lan_underlay && direct(&*pipe, peer))
                {
                    return None;
                }
                tokio::select! {
                    biased;
                    result=&mut native,if !done=>{
                        if result.is_some() || !pipe.direct_only() || lan_only_upgrade {return result}
                        done=true;
                    },
                    _=tokio::time::sleep(Duration::from_millis(25))=>{}
                }
            }
        })
        .await
        .ok()
        .flatten();
        if !current(socket, &pipe) || peer_for(&*pipe, address) != Some(peer) {
            socket.startup.finish(&*pipe, trace, telemetry::CHANGED);
            return Err(DENIED.into());
        }
        if pipe.traversal_scope() == scope {
            break winner;
        }
        // Re-probe a changed underlay once within the original deadline.
        // Never transfer the old socket, pin, or probes to a different device.
        if retried || tokio::time::Instant::now() >= deadline {
            socket.startup.finish(&*pipe, trace, telemetry::CHANGED);
            return Err(DENIED.into());
        }
        retried = true;
        trace.restarted();
    };
    if winner.is_none() && direct(&*pipe, peer) {
        socket.startup.finish(&*pipe, trace, telemetry::EASYTIER);
        return Ok(address);
    }
    if let Some(winner) = winner {
        if let Some(index) = interface {
            crate::phys_net::bind_socket_to_physical_if(
                &winner.socket,
                index,
                winner.remote_addr.is_ipv6(),
            )
            .map_err(|e| e.to_string())?;
        }
        socket
            .adopt_physical_socket(winner.socket)
            .map_err(|e| e.to_string())?;
        socket.set_client_canonical_remote(Some(winner.remote_addr));
        socket.startup.finish(&*pipe, trace, telemetry::NATIVE);
        return Ok(winner.remote_addr);
    }
    socket.startup.finish(
        &*pipe,
        trace,
        if pipe.direct_only() {
            telemetry::FAILED
        } else {
            telemetry::OVERLAY
        },
    );
    if pipe.direct_only() {
        return Err("P2P direct connection unavailable".into());
    }
    Ok(address)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapped_candidate_excludes_unsafe_or_virtual_destinations() {
        for dst in [
            "127.0.0.1:47999",
            "0.0.0.0:47999",
            "10.144.1.9:47999",
            "10.126.1.9:47999",
            "192.168.1.12:47999",
            "198.18.0.1:47999",
            "224.0.0.1:47999",
            "100.64.1.2:47999",
            "169.254.169.254:47999",
            "[::1]:47999",
            "[fe80::1234]:47999",
            "[::ffff:127.0.0.1]:47999",
            "1.1.1.1:53",
        ] {
            assert!(!valid_public(dst.parse().unwrap()), "{dst}");
        }
        assert!(valid_public("1.1.1.1:47999".parse().unwrap()));
        assert!(valid_public(
            "[2606:4700:4700::1111]:47999".parse().unwrap()
        ));
    }
}
