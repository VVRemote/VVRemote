//! A short-lived reservation for a paired device, never a media connection.
//! Only an official STUN binding is sent while the user browses their fleet.
//! Ownership of the original UDP socket passes to a single connecting client.
use super::{
    Pipe, direct,
    mapping::{self, Local, Scope},
    peer_for,
};
use crate::{controller_route::ControllerRoute, transport_ula};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const CAPACITY: usize = 4;
const LIFETIME: Duration = Duration::from_secs(6);
const RETRY: Duration = Duration::from_millis(600);

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Key {
    pub address: SocketAddr,
    pub host: [u8; 32],
    pub iface: Option<u32>,
    pub scope: Scope,
}
struct Slot {
    owner: Weak<Pipe>,
    key: Key,
    started: Instant,
    rx: oneshot::Receiver<Local>,
    failed: Arc<AtomicBool>,
}
impl Slot {
    fn matches(&self, pipe: &Arc<Pipe>, key: Key) -> bool {
        self.key == key
            && self.owner.ptr_eq(&Arc::downgrade(pipe))
            && self.started.elapsed() < LIFETIME
    }
}
static PENDING: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

fn reserve(
    slots: &mut Vec<Slot>,
    pipe: &Arc<Pipe>,
    key: Key,
) -> Option<(oneshot::Sender<Local>, Arc<AtomicBool>)> {
    slots.retain(|entry| {
        entry.started.elapsed() < LIFETIME
            && entry.owner.upgrade().is_some_and(|p| {
                p.traversal_scope() == entry.key.scope && p.allows_physical_breakout()
            })
            && (entry.started.elapsed() < RETRY || !entry.failed.load(Ordering::Acquire))
    });
    if slots.len() >= CAPACITY || slots.iter().any(|entry| entry.matches(pipe, key)) {
        return None;
    }
    let (tx, rx) = oneshot::channel();
    let failed = Arc::new(AtomicBool::new(false));
    slots.push(Slot {
        failed: failed.clone(),
        owner: Arc::downgrade(pipe),
        key,
        started: Instant::now(),
        rx,
    });
    Some((tx, failed))
}

pub(super) fn start(target: &str, peer_key: &str) -> Option<()> {
    let address = target.trim().parse::<SocketAddr>().ok()?;
    if address.port() == 0
        || (!transport_ula::is_easytier_virtual_ipv4(address.ip())
            && transport_ula::decode_stateless_tunnel_ula(address).is_none())
    {
        return None;
    }
    let host = crate::crypto_pair::hex_decode_32(peer_key).ok()?;
    if host == [0; 32] {
        return None;
    }
    let pipe = transport_ula::default_client_tunnel()?;
    let scope = pipe.traversal_scope();
    if !scope.1
        || !pipe.allows_physical_breakout()
        || !pipe.supports_peer_rendezvous()
        || pipe.loopback_mesh()
        || peer_for(&*pipe, address).is_some_and(|p| direct(&*pipe, p))
    {
        return None;
    }
    let iface = match ControllerRoute::current().ok()? {
        ControllerRoute::System => None,
        ControllerRoute::Direct { interface_index } => Some(interface_index),
        ControllerRoute::Socks5 { .. } => return None,
    };
    let key = Key {
        address,
        host,
        iface,
        scope,
    };
    let (tx, failed) = reserve(&mut *PENDING.lock().ok()?, &pipe, key)?;
    let owner = Arc::downgrade(&pipe);
    crate::vibe_runtime().spawn(async move {
        let ready = mapping::bind_official(&pipe, scope, iface).await;
        if let Some(local) =
            ready.filter(|_| pipe.traversal_scope() == scope && pipe.allows_physical_breakout())
        {
            let _ = tx.send(local);
        } else {
            failed.store(true, Ordering::Release);
            drop(tx);
        }
        drop(pipe);
        tokio::time::sleep(LIFETIME).await;
        if let Ok(mut slots) = PENDING.lock() {
            slots.retain(|e| !e.owner.ptr_eq(&owner) || e.started.elapsed() < LIFETIME);
        }
    });
    Some(())
}

fn claim(slots: &mut Vec<Slot>, pipe: &Arc<Pipe>, key: Key) -> Option<oneshot::Receiver<Local>> {
    let i = slots.iter().position(|entry| entry.matches(pipe, key))?;
    Some(slots.swap_remove(i).rx)
}

pub(super) async fn take(pipe: &Arc<Pipe>, key: Key) -> Option<Local> {
    let rx = claim(&mut *PENDING.lock().ok()?, pipe, key)?;
    let local = tokio::time::timeout(mapping::PRIMARY, rx)
        .await
        .ok()?
        .ok()?;
    (pipe.traversal_scope() == key.scope && pipe.allows_physical_breakout()).then_some(local)
}
pub(super) fn discard() {
    if let Ok(mut pending) = PENDING.lock() {
        pending.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport_ula::{InMemoryTunnelPair, TransportLinkClass};
    #[tokio::test]
    async fn a_socket_is_single_use_and_bound_to_its_peer_route_and_pipe() {
        let (a, b) = InMemoryTunnelPair::new_pair(
            17,
            19,
            TransportLinkClass::MeteredRelay { ceiling_kbps: None },
        );
        let a: Arc<Pipe> = a;
        let b: Arc<Pipe> = b;
        let mut slots = vec![];
        let key = Key {
            host: [1; 32],
            address: "10.144.0.2:47999".parse().unwrap(),
            scope: a.traversal_scope(),
            iface: None,
        };
        let (tx, _) = reserve(&mut slots, &a, key).unwrap();
        assert!(reserve(&mut slots, &a, key).is_none());
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap();
        assert!(
            tx.send(Local {
                socket,
                mapped: Some(port),
                dedicated: true
            })
            .is_ok()
        );
        assert!(claim(&mut slots, &b, key).is_none());
        for other in [
            Key {
                host: [2; 32],
                ..key
            },
            Key {
                scope: (3, true),
                ..key
            },
            Key {
                iface: Some(4),
                ..key
            },
            Key {
                address: "10.144.0.3:47999".parse().unwrap(),
                ..key
            },
        ] {
            assert!(claim(&mut slots, &a, other).is_none());
        }
        assert_eq!(
            claim(&mut slots, &a, key)
                .unwrap()
                .await
                .unwrap()
                .socket
                .local_addr()
                .unwrap(),
            port
        );
        assert!(claim(&mut slots, &a, key).is_none());
        let (_, failed) = reserve(&mut slots, &a, key).unwrap();
        failed.store(true, Ordering::Release);
        assert!(reserve(&mut slots, &a, key).is_none());
        slots[0].started -= RETRY;
        assert!(reserve(&mut slots, &a, key).is_some());
        slots[0].started -= LIFETIME;
        assert!(claim(&mut slots, &a, key).is_none());
    }
}
