//! VSP Binding probes for direct UDP and the in-process tunnel.

use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ring::rand::{SecureRandom, SystemRandom};

use super::{
    PrflxProbePayload, StunProbeOutcome, encode_vsp_zero_amp_stun_request_stack,
    ensure_physical_stun_target_allowed, parse_stun_binding_response_full,
    resolve_client_vp01_token_for_target, split_stun_endpoint_and_hint,
};
use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_net::{bind_physical_udp_socket, resolve_host_bypassing_fake_ip};
use crate::transport_ula::{
    InProcessTunnelEndpoint, decode_stateless_tunnel_ula, default_client_tunnel,
};

fn tunnel_route(target: SocketAddr) -> Option<(Arc<dyn InProcessTunnelEndpoint>, u32)> {
    let tunnel = default_client_tunnel()?;
    let peer = decode_stateless_tunnel_ula(target)
        .map(|(peer, _)| peer)
        .or_else(|| tunnel.resolve_virtual_ip(canonical_endpoint(target).0))?;
    Some((tunnel, peer))
}

fn canonical_endpoint(addr: SocketAddr) -> (IpAddr, u16) {
    (
        VspSyntheticFirewallPolicy::canonicalize_embedded_ip(addr.ip()),
        addr.port(),
    )
}

fn client_payload(punch_token: u64) -> PrflxProbePayload {
    PrflxProbePayload {
        punch_token,
        role: 0,
        flags: 1,
        wave_seq: 0,
    }
}

struct Probe {
    id: [u8; 12],
    bytes: [u8; VspTraversalPolicy::STUN_VSP_ZERO_AMP_REQUEST_BYTES],
}

impl Probe {
    fn new(payload: PrflxProbePayload) -> Result<Self, String> {
        let mut id = [0; 12];
        SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| "SystemRandom tx_id failed".to_string())?;
        let mut bytes = [0; VspTraversalPolicy::STUN_VSP_ZERO_AMP_REQUEST_BYTES];
        encode_vsp_zero_amp_stun_request_stack(&id, payload, &mut bytes);
        Ok(Self { id, bytes })
    }

    fn physical_reply(
        &self,
        expected: (IpAddr, u16),
        from: SocketAddr,
        packet: &[u8],
        started: Instant,
    ) -> Option<StunProbeOutcome> {
        if canonical_endpoint(from) != expected {
            return None;
        }
        let (mapped_addr, prflx_echo, host_ed25519) =
            parse_stun_binding_response_full(packet, &self.id)?;
        Some(StunProbeOutcome {
            mapped_addr,
            rtt_us: (started.elapsed().as_micros() as u64).max(1),
            prflx_echo,
            host_ed25519,
        })
    }
}

/// Resolve once so the token lookup and the actual probe use the same address.
pub fn probe_stun_binding_sync(
    target_endpoint: &str,
    physical_if_index: Option<u32>,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    let (endpoint, explicit, hinted_key) = split_stun_endpoint_and_hint(target_endpoint);
    let target = resolve_target(endpoint, physical_if_index)?;
    let token = resolve_client_vp01_token_for_target(target, explicit, hinted_key);
    probe_resolved(target, physical_if_index, token, timeout)
}

/// Probe with a caller-supplied VP01 token.
pub fn probe_stun_binding_sync_with_token(
    target_endpoint: &str,
    physical_if_index: Option<u32>,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    let target = resolve_target(target_endpoint, physical_if_index)?;
    probe_resolved(target, physical_if_index, punch_token, timeout)
}

fn resolve_target(endpoint: &str, physical_if_index: Option<u32>) -> Result<SocketAddr, String> {
    resolve_host_bypassing_fake_ip(endpoint, physical_if_index)?
        .into_iter()
        .next()
        .ok_or_else(|| "no target SocketAddr resolved for STUN probe".to_string())
}

fn probe_resolved(
    target: SocketAddr,
    physical_if_index: Option<u32>,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    if let Some((tunnel, peer)) = tunnel_route(target) {
        return probe_stun_over_tunnel(tunnel.as_ref(), peer, punch_token, timeout);
    }
    ensure_physical_stun_target_allowed(target)?;
    let sock = bind_physical_udp_socket(target.is_ipv6(), physical_if_index)
        .map_err(|e| format!("STUN socket bind failed: {e}"))?;
    probe_stun_on_bound_socket(&sock, target, punch_token, timeout)
}

fn probe_stun_over_tunnel(
    tunnel: &dyn InProcessTunnelEndpoint,
    peer: u32,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    let probe = Probe::new(client_payload(punch_token))?;
    let (resp, rtt_us) = tunnel
        .probe_stun_roundtrip(
            peer,
            probe.id,
            bytes::Bytes::copy_from_slice(&probe.bytes),
            VspTraversalPolicy::clamp_stun_probe_timeout(timeout),
        )
        .ok_or_else(|| "tunnel STUN probe timed out".to_string())?;
    let (mapped_addr, prflx_echo, host_ed25519) =
        parse_stun_binding_response_full(&resp, &probe.id)
            .ok_or_else(|| "invalid tunnel STUN response".to_string())?;
    Ok(StunProbeOutcome {
        mapped_addr,
        rtt_us: rtt_us.max(1),
        prflx_echo,
        host_ed25519,
    })
}

pub(crate) fn probe_stun_on_bound_socket(
    sock: &UdpSocket,
    target: SocketAddr,
    punch_token: u64,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    ensure_physical_stun_target_allowed(target)?;
    let bounded_timeout = VspTraversalPolicy::clamp_stun_probe_timeout(timeout);
    sock.set_read_timeout(Some(bounded_timeout))
        .map_err(|e| e.to_string())?;
    sock.set_write_timeout(Some(bounded_timeout))
        .map_err(|e| e.to_string())?;

    let probe = Probe::new(client_payload(punch_token))?;
    let started = Instant::now();
    sock.send_to(&probe.bytes, target)
        .map_err(|e| format!("STUN send_to failed: {e}"))?;

    let expected = canonical_endpoint(target);
    let mut buf = [0; 256];
    loop {
        let elapsed = started.elapsed();
        if elapsed >= bounded_timeout {
            return Err("STUN probe timed out".to_string());
        }
        let remaining = (bounded_timeout - elapsed).max(Duration::from_millis(1));
        let _ = sock.set_read_timeout(Some(remaining));
        let (n, from) = sock
            .recv_from(&mut buf)
            .map_err(|e| format!("STUN recv_from failed: {e}"))?;
        if let Some(reply) = probe.physical_reply(expected, from, &buf[..n], started) {
            return Ok(reply);
        }
    }
}

/// Async UDP probe. An in-process tunnel has a blocking roundtrip API.
pub async fn probe_stun_binding_async(
    target: SocketAddr,
    physical_if_index: Option<u32>,
    prflx: Option<PrflxProbePayload>,
    timeout: Duration,
) -> Result<StunProbeOutcome, String> {
    if let Some((tunnel, peer)) = tunnel_route(target) {
        let token = prflx.map_or(0, |p| p.punch_token);
        return tokio::task::spawn_blocking(move || {
            probe_stun_over_tunnel(tunnel.as_ref(), peer, token, timeout)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    ensure_physical_stun_target_allowed(target)?;
    let std_sock = bind_physical_udp_socket(target.is_ipv6(), physical_if_index)
        .map_err(|e| format!("async STUN bind failed: {e}"))?;
    std_sock.set_nonblocking(true).map_err(|e| e.to_string())?;
    let sock = tokio::net::UdpSocket::from_std(std_sock).map_err(|e| e.to_string())?;

    let probe = Probe::new(prflx.unwrap_or_else(|| client_payload(0)))?;
    let started = Instant::now();
    sock.send_to(&probe.bytes, target)
        .await
        .map_err(|e| format!("async STUN send_to failed: {e}"))?;

    let expected = canonical_endpoint(target);
    let deadline = tokio::time::Instant::from_std(
        started + VspTraversalPolicy::clamp_stun_probe_timeout(timeout),
    );
    let mut buf = [0; 256];
    loop {
        let (n, from) = tokio::time::timeout_at(deadline, sock.recv_from(&mut buf))
            .await
            .map_err(|_| "async STUN probe timed out".to_string())?
            .map_err(|e| format!("async STUN recv_from failed: {e}"))?;
        if let Some(reply) = probe.physical_reply(expected, from, &buf[..n], started) {
            return Ok(reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stun_mux::{encode_stun_binding_response_stack, parse_stun_binding_request};

    #[tokio::test]
    async fn sync_and_async_probes_send_the_same_binding_format() {
        let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = server.local_addr().unwrap();
        let timeout = Duration::from_secs(3);
        let answer = || async {
            let mut buf = [0; 256];
            let (n, from) = tokio::time::timeout(timeout, server.recv_from(&mut buf))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(n, 76);
            let (id, payload) = parse_stun_binding_request(&buf[..n]).unwrap();
            let mut reply = [0; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
            let len = encode_stun_binding_response_stack(&id, from, payload, &mut reply);
            server.send_to(&reply[..len], from).await.unwrap();
            (from, payload)
        };

        let payload = client_payload(42);
        let sync = tokio::task::spawn_blocking(move || {
            probe_stun_binding_sync(&format!("{target}#token=2a"), None, timeout)
        });
        let (from, echo) = answer().await;
        let reply = sync.await.unwrap().unwrap();
        assert_eq!(echo, Some(payload));
        assert_eq!(reply.mapped_addr, from);
        assert_eq!(reply.prflx_echo, echo);

        let (reply, (from, echo)) = tokio::join!(
            probe_stun_binding_async(target, None, Some(payload), timeout),
            answer()
        );
        let reply = reply.unwrap();
        assert_eq!(echo, Some(payload));
        assert_eq!(reply.mapped_addr, from);
        assert_eq!(reply.prflx_echo, echo);
    }
}
