//! STUN for the paired, pre-session path. One validated mapping is enough here.
//! NAT classification after connection retains its independent two-sample policy.
use super::{Pipe, race::valid_public};
use crate::nat_rendezvous::{probes, resolve_public_stun_targets};
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::phys_net::bind_physical_udp_socket;
use crate::transport::VibeHybridUdpSocket;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::time::timeout;

pub(super) type Scope = (u64, bool);
pub(super) const PRIMARY: Duration = Duration::from_millis(180);
const FALLBACK: Duration = Duration::from_millis(260);
const PUBLIC_WAIT: Duration = Duration::from_millis(200);

struct Resolution {
    pipe: Weak<Pipe>,
    scope: Scope,
    iface: Option<u32>,
    at: Instant,
    addr: SocketAddr,
}
static RESOLVED: Mutex<Option<Resolution>> = Mutex::new(None);

pub(super) fn clear() {
    if let Ok(mut dns) = RESOLVED.lock() {
        *dns = None;
    }
}

fn service() -> String {
    let seed: &str = include!("../../../vv_mesh_seed.inc");
    let (host, _) = seed.trim_start_matches("udp://").rsplit_once(':').unwrap();
    format!("{host}:3478")
}
async fn official(pipe: &Arc<Pipe>, scope: Scope, iface: Option<u32>) -> Option<SocketAddr> {
    if !scope.1 || pipe.traversal_scope() != scope || !pipe.allows_physical_breakout() {
        return None;
    }
    if let Some(entry) = RESOLVED.lock().ok()?.as_ref()
        && entry.scope == scope
        && entry.iface == iface
        && entry.at.elapsed() < Duration::from_secs(120)
        && entry.pipe.ptr_eq(&Arc::downgrade(pipe))
    {
        return Some(entry.addr);
    }
    let addr =
        tokio::task::spawn_blocking(move || resolve_host_bypassing_fake_ip(&service(), iface))
            .await
            .ok()?
            .ok()?
            .into_iter()
            .find(|a| a.is_ipv4() && valid_public(*a))?;
    if pipe.traversal_scope() != scope || !pipe.allows_physical_breakout() {
        return None;
    }
    *RESOLVED.lock().ok()? = Some(Resolution {
        pipe: Arc::downgrade(pipe),
        scope,
        iface,
        at: Instant::now(),
        addr,
    });
    Some(addr)
}

pub(super) async fn host(
    socket: &Arc<VibeHybridUdpSocket>,
    pipe: &Arc<Pipe>,
    scope: Scope,
) -> Option<SocketAddr> {
    let primary = async {
        let addr = official(pipe, scope, None).await?;
        socket
            .probe_public_stun_on_active_socket(addr, PRIMARY)
            .await
            .filter(|a| valid_public(*a))
    };
    if let Ok(Some(mapped)) = timeout(PRIMARY, primary).await {
        return Some(mapped);
    }
    timeout(FALLBACK, async {
        let servers = tokio::task::spawn_blocking(|| resolve_public_stun_targets(None))
            .await
            .ok()?;
        if pipe.traversal_scope() != scope || !pipe.allows_physical_breakout() {
            return None;
        }
        let probe = |addr: Option<SocketAddr>| async move {
            socket
                .probe_public_stun_on_active_socket(addr?, PUBLIC_WAIT)
                .await
                .filter(|a| valid_public(*a))
        };
        let first = probe(servers.first().copied());
        let second = probe(servers.get(1).copied());
        tokio::pin!(first, second);
        tokio::select! {
            a=&mut first=>if a.is_some(){a}else{second.await},
            b=&mut second=>if b.is_some(){b}else{first.await},
        }
    })
    .await
    .ok()
    .flatten()
}

pub(super) struct Local {
    pub socket: UdpSocket,
    pub mapped: Option<SocketAddr>,
    pub dedicated: bool,
}
async fn primary_binding(
    pipe: &Arc<Pipe>,
    scope: Scope,
    iface: Option<u32>,
    sock: &tokio::net::UdpSocket,
) -> Option<SocketAddr> {
    timeout(PRIMARY, async {
        let addr = official(pipe, scope, iface).await?;
        probes::first_mapping(sock, &[addr], PRIMARY)
            .await
            .filter(|a| valid_public(*a))
    })
    .await
    .ok()
    .flatten()
}
fn bind(iface: Option<u32>) -> Option<tokio::net::UdpSocket> {
    let raw = bind_physical_udp_socket(false, iface).ok()?;
    raw.set_nonblocking(true).ok()?;
    tokio::net::UdpSocket::from_std(raw).ok()
}
pub(super) async fn bind_official(
    pipe: &Arc<Pipe>,
    scope: Scope,
    iface: Option<u32>,
) -> Option<Local> {
    let sock = bind(iface)?;
    let addr = primary_binding(pipe, scope, iface, &sock).await?;
    Some(Local {
        socket: sock.into_std().ok()?,
        mapped: Some(addr),
        dedicated: true,
    })
}
pub(super) async fn client(pipe: &Arc<Pipe>, scope: Scope, iface: Option<u32>) -> Option<Local> {
    let sock = bind(iface)?;
    let mut mapped = primary_binding(pipe, scope, iface, &sock).await;
    let dedicated = mapped.is_some();
    if mapped.is_none() {
        mapped = timeout(FALLBACK, async {
            let servers = tokio::task::spawn_blocking(move || resolve_public_stun_targets(iface))
                .await
                .ok()?;
            if pipe.traversal_scope() != scope || !pipe.allows_physical_breakout() {
                return None;
            }
            probes::first_mapping(&sock, &servers, PUBLIC_WAIT)
                .await
                .filter(|a| valid_public(*a))
        })
        .await
        .ok()
        .flatten();
    }
    Some(Local {
        socket: sock.into_std().ok()?,
        mapped,
        dedicated,
    })
}
