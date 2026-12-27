//! Bounded UDP probes for authenticated rendezvous. Each address family has
//! one reader, even when replies arrive out of order on the same NAT mapping.

use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use ring::rand::{SecureRandom, SystemRandom};
use tokio::net::UdpSocket as AsyncUdp;

use crate::nat_candidates::DirectCandidate;
use crate::nat_classify::NatStunSample;
use crate::nat_punch::PunchedSocketWinner;
use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_net::bind_physical_udp_socket;
use crate::stun_mux::{
    PrflxProbePayload, encode_vsp_zero_amp_stun_request_stack, ensure_physical_stun_target_allowed,
    parse_stun_binding_response_full,
};

const STEP: u64 = VspTraversalPolicy::HAPPY_EYEBALLS_STAGGER_MS;
const MAX_DIRECT: usize = 8;

struct Target {
    index: usize,
    addr: SocketAddr,
    delay_ms: u64,
    timeout: Duration,
}

struct Pending {
    id: [u8; 12],
    target: Target,
    started: Instant,
}

struct Hit {
    index: usize,
    mapped: SocketAddr,
    rtt_us: u64,
}

// A discovery pass collects both samples. For a paired peer the first valid
// echo wins. No task remains to send delayed candidates after a win.
async fn exchange(
    sock: &AsyncUdp,
    plan: Vec<Target>,
    token: Option<u64>,
    first_only: bool,
) -> Vec<Hit> {
    let start = Instant::now();
    let mut pending = Vec::<Pending>::with_capacity(plan.len());
    let mut hits = Vec::with_capacity(plan.len());
    let mut targets = plan.into_iter().peekable();
    let mut request = [0; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
    let mut packet = [0; 256];
    let rng = SystemRandom::new();
    loop {
        let now = Instant::now();
        pending.retain(|p| now.saturating_duration_since(p.started) < p.target.timeout);
        if targets
            .peek()
            .is_some_and(|t| start.elapsed() >= Duration::from_millis(t.delay_ms))
        {
            let target = targets.next().unwrap();
            let mut id = [0; 12];
            if ensure_physical_stun_target_allowed(target.addr).is_err()
                || rng.fill(&mut id).is_err()
            {
                continue;
            }
            let n = if let Some(punch_token) = token {
                encode_vsp_zero_amp_stun_request_stack(
                    &id,
                    PrflxProbePayload {
                        punch_token,
                        role: 0,
                        flags: 1,
                        wave_seq: 0,
                    },
                    &mut request,
                )
            } else {
                let mut standard = [0; 48];
                let n =
                    crate::stun_mux::encode_stun_binding_request_stack(&id, None, &mut standard);
                request[..n].copy_from_slice(&standard[..n]);
                n
            };
            let started = Instant::now();
            if matches!(tokio::time::timeout(target.timeout, sock.send_to(&request[..n], target.addr)).await,
                Ok(Ok(written)) if written == n)
            {
                pending.push(Pending {
                    id,
                    target,
                    started,
                });
            }
            continue;
        }
        let next_send = targets
            .peek()
            .map(|t| start + Duration::from_millis(t.delay_ms));
        let Some(wake) = pending
            .iter()
            .map(|p| p.started + p.target.timeout)
            .chain(next_send)
            .min()
        else {
            break;
        };
        if pending.is_empty() {
            tokio::time::sleep_until(wake.into()).await;
            continue;
        }
        let (n, sender) =
            match tokio::time::timeout_at(wake.into(), sock.recv_from(&mut packet)).await {
                Err(_) => continue,
                Ok(Err(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    continue;
                }
                Ok(Err(_)) => break,
                Ok(Ok(datagram)) => datagram,
            };
        let canon = VspSyntheticFirewallPolicy::canonicalize_embedded_ip;
        let Some(i) = pending.iter().position(|p| {
            sender.port() == p.target.addr.port()
                && canon(sender.ip()) == canon(p.target.addr.ip())
                && packet[..n].get(8..20) == Some(&p.id[..])
        }) else {
            continue;
        };
        let p = &pending[i];
        let Some((mapped, echo, _)) = parse_stun_binding_response_full(&packet[..n], &p.id) else {
            continue;
        };
        if token.is_some_and(|expected| {
            !echo.is_some_and(|e| e.punch_token == expected && e.flags & 0x80 != 0)
        }) || p.started.elapsed() > p.target.timeout
        {
            continue;
        }
        hits.push(Hit {
            index: p.target.index,
            mapped,
            rtt_us: p.started.elapsed().as_micros().max(1) as u64,
        });
        if first_only {
            break;
        }
        pending.swap_remove(i);
    }
    hits.sort_unstable_by_key(|h| h.index);
    hits
}

fn async_socket(sock: UdpSocket) -> Option<AsyncUdp> {
    sock.set_nonblocking(true).ok()?;
    AsyncUdp::from_std(sock).ok()
}

pub(crate) async fn observe(
    socket: Option<UdpSocket>,
    targets: &[SocketAddr],
    timeout: Duration,
) -> (Option<UdpSocket>, Vec<NatStunSample>) {
    if targets.is_empty() {
        return (socket, vec![]);
    }
    let Some(sock) = socket.and_then(async_socket) else {
        return (None, vec![]);
    };
    let Ok(local_addr) = sock.local_addr() else {
        return (None, vec![]);
    };
    let plan = targets
        .iter()
        .take(2)
        .enumerate()
        .map(|(index, &addr)| Target {
            index,
            addr,
            delay_ms: 0,
            timeout,
        })
        .collect();
    let samples = exchange(&sock, plan, None, false)
        .await
        .into_iter()
        .map(|hit| NatStunSample {
            probe_idx: hit.index as u16,
            local_addr,
            server_addr: targets[hit.index],
            mapped_addr: hit.mapped,
        })
        .collect();
    (sock.into_std().ok(), samples)
}

/// Client signalling needs one live port, unlike NAT classification which needs two observations.
pub(crate) async fn first_mapping(
    socket: &AsyncUdp,
    targets: &[SocketAddr],
    timeout: Duration,
) -> Option<SocketAddr> {
    let plan = targets
        .iter()
        .copied()
        .take(2)
        .enumerate()
        .map(|(index, addr)| Target {
            index,
            addr,
            delay_ms: 0,
            timeout,
        })
        .collect();
    exchange(socket, plan, None, true)
        .await
        .first()
        .map(|v| v.mapped)
}

type DirectResult = (
    Option<(PunchedSocketWinner, DirectCandidate)>,
    Option<UdpSocket>,
);

async fn race_family(
    candidates: &[DirectCandidate],
    primary: Option<UdpSocket>,
    interface: Option<u32>,
    token: u64,
    v6: bool,
) -> DirectResult {
    let plan: Vec<_> = candidates
        .iter()
        .take(MAX_DIRECT)
        .enumerate()
        .filter(|(_, c)| c.is_zero_relay() && c.addr.is_ipv6() == v6)
        .enumerate()
        .map(|(position, (index, c))| Target {
            index,
            addr: c.addr,
            // No faster sibling can win when this is the only candidate.
            delay_ms: if candidates.len() == 1 {
                0
            } else {
                c.kind.stagger_delay_ms().max(STEP * position as u64)
            },
            timeout: Duration::from_millis(c.probe_budget_ms.clamp(35, 240)),
        })
        .collect();
    if plan.is_empty() {
        return (None, primary);
    }
    let Some(sock) = primary
        .or_else(|| bind_physical_udp_socket(v6, interface).ok())
        .and_then(async_socket)
    else {
        return (None, None);
    };
    let hit = exchange(&sock, plan, Some(token), true)
        .await
        .into_iter()
        .next();
    let Some(socket) = sock.into_std().ok() else {
        return (None, None);
    };
    let Some(hit) = hit else {
        return (None, Some(socket));
    };
    let chosen = candidates[hit.index];
    (
        Some((
            PunchedSocketWinner {
                socket,
                remote_addr: chosen.addr,
                rtt_us: hit.rtt_us,
                wave_idx: 0,
            },
            chosen,
        )),
        None,
    )
}

pub(crate) async fn direct(
    candidates: &[DirectCandidate],
    primary: Option<UdpSocket>,
    interface: Option<u32>,
    token: u64,
) -> DirectResult {
    if token == 0 {
        return (None, primary);
    }
    let v4 = race_family(candidates, primary, interface, token, false);
    let v6 = race_family(candidates, None, interface, token, true);
    tokio::pin!(v4, v6);
    tokio::select! {
        (v4_result, reusable) = &mut v4 => {
            if v4_result.is_some() { (v4_result, reusable) } else { (v6.await.0, reusable) }
        }
        (v6_result, _) = &mut v6 => {
            if v6_result.is_some() { (v6_result, None) } else { v4.await }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nat_candidates::CandidateKind;
    use crate::stun_mux::{encode_stun_binding_response_stack, parse_stun_binding_request};

    async fn receive(sock: &AsyncUdp) -> (SocketAddr, [u8; 12], Option<PrflxProbePayload>) {
        let mut buf = [0; 256];
        let (n, from) = tokio::time::timeout(Duration::from_secs(2), sock.recv_from(&mut buf))
            .await
            .expect("no probe")
            .unwrap();
        let (id, payload) = parse_stun_binding_request(&buf[..n]).unwrap();
        (from, id, payload)
    }

    async fn answer(
        server: &AsyncUdp,
        target: SocketAddr,
        id: &[u8; 12],
        mapped: SocketAddr,
        echo: Option<PrflxProbePayload>,
    ) {
        let mut buf = [0; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
        let n = encode_stun_binding_response_stack(id, mapped, echo, &mut buf);
        server.send_to(&buf[..n], target).await.unwrap();
    }

    #[tokio::test]
    async fn mapping_follows_request_order_even_when_replies_are_reversed() {
        let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initial = primary.local_addr().unwrap();
        let a = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let b = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let targets = [a.local_addr().unwrap(), b.local_addr().unwrap()];
        let ((socket, samples), _) = tokio::join!(
            observe(Some(primary), &targets, Duration::from_secs(1)),
            async {
                let (p, first, _) = receive(&a).await;
                let (q, second, _) = receive(&b).await;
                assert_eq!((p, q), (initial, initial));
                assert_ne!(first, second);
                answer(&b, q, &second, targets[1], None).await;
                answer(&a, p, &first, targets[0], None).await;
            }
        );
        assert_eq!(socket.unwrap().local_addr().unwrap(), initial);
        assert_eq!(samples.len(), 2);
        for (i, sample) in samples.into_iter().enumerate() {
            assert_eq!(sample.probe_idx, i as u16);
            assert_eq!(sample.mapped_addr, targets[i]);
            assert_eq!(sample.server_addr, targets[i]);
        }
    }

    #[tokio::test]
    async fn silent_first_candidate_cannot_block_a_valid_paired_response() {
        let a = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let b = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let target = b.local_addr().unwrap();
        let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initial = primary.local_addr().unwrap();
        let candidates = [a.local_addr().unwrap(), target].map(|addr| DirectCandidate {
            addr,
            kind: CandidateKind::LanDirect,
            route_cost: 0,
            probe_budget_ms: 220,
        });
        let token = 571;
        let ((winner, _), _) =
            tokio::join!(direct(&candidates, Some(primary), None, token), async {
                let (p, first, payload) = receive(&a).await;
                let mut echo = payload.unwrap();
                echo.flags |= 0x80;
                echo.role = 1;
                // Correct transaction, wrong sender. Then a stale token
                // from the expected sender. Neither can win the race.
                answer(&b, p, &first, p, Some(echo)).await;
                answer(
                    &a,
                    p,
                    &first,
                    p,
                    Some(PrflxProbePayload {
                        punch_token: token + 1,
                        ..echo
                    }),
                )
                .await;
                let (q, second, _) = receive(&b).await;
                assert_eq!((p, q), (initial, initial));
                answer(&b, q, &second, q, Some(echo)).await;
            });
        let (hit, candidate) = winner.unwrap();
        assert_eq!(candidate.addr, target);
        assert_eq!(hit.remote_addr, target);
        assert_eq!(hit.socket.local_addr().unwrap(), initial);
    }

    #[tokio::test]
    async fn failure_keeps_the_primary_and_never_uses_a_relay_as_a_direct_candidate() {
        let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
        let initial = primary.local_addr().unwrap();
        let a = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let mut candidate = DirectCandidate {
            addr: a.local_addr().unwrap(),
            kind: CandidateKind::MeteredRelayFallback,
            route_cost: 2,
            probe_budget_ms: 35,
        };
        let (hit, restored) = direct(&[candidate], Some(primary), None, 147).await;
        assert!(hit.is_none());
        assert!(a.try_recv_from(&mut [0; 128]).is_err());
        candidate.kind = CandidateKind::LanDirect;
        candidate.route_cost = 0;
        let (hit, restored) = direct(&[candidate], restored, None, 147).await;
        assert!(hit.is_none());
        assert_eq!(restored.unwrap().local_addr().unwrap(), initial);
        assert_eq!(receive(&a).await.0, initial);
    }

    #[tokio::test]
    async fn one_mapping_does_not_wait_for_silent_secondary() {
        let primary = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let a = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let b = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let targets = [a.local_addr().unwrap(), b.local_addr().unwrap()];
        let (mapped, _) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(
                first_mapping(&primary, &targets, Duration::from_secs(5)),
                async {
                    let (p, id, _) = receive(&b).await;
                    answer(&b, p, &id, p, None).await;
                }
            )
        })
        .await
        .expect("single mapping waited for a silent secondary");
        assert_eq!(mapped, primary.local_addr().ok());
    }

    #[tokio::test]
    async fn external_stun_gets_standard_binding_not_a_peer_token() {
        let primary = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = AsyncUdp::bind("127.0.0.1:0").await.unwrap();
        let addr = [target.local_addr().unwrap()];
        let ((_, replies), _) = tokio::join!(
            observe(Some(primary), &addr, Duration::from_secs(1)),
            async {
                let mut data = [0; 128];
                let (n, from) =
                    tokio::time::timeout(Duration::from_secs(1), target.recv_from(&mut data))
                        .await
                        .unwrap()
                        .unwrap();
                assert_eq!(n, 20);
                let (id, extra) = parse_stun_binding_request(&data[..n]).unwrap();
                assert!(extra.is_none());
                answer(&target, from, &id, from, None).await;
            }
        );
        assert_eq!(replies.len(), 1);
    }
}
