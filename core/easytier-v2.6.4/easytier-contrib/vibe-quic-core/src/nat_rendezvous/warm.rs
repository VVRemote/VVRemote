//! Overlap the first two local STUN observations with the other peer's
//! collection. The optional hint contains no endpoint or credential.
//! Candidates are exchanged only through the authenticated rendezvous RPC.
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::sync::OnceCell;

use super::{NatMappingBehavior, observe_host_47999_stun};
use crate::media_caps::CapabilityExtension;
use crate::server::VibeServerState;
use crate::transport::decode_stateless_tunnel_ula;

pub(crate) const URI: &str = "vsp.p2p.prepare.v1";

pub(crate) fn hint() -> CapabilityExtension {
    CapabilityExtension {
        namespace_uri: URI.into(),
        version: 1,
        critical: false,
        payload: vec![],
    }
}

type Observation = (Option<SocketAddr>, NatMappingBehavior, i32);

struct Pending {
    session: u64,
    started: Instant,
    sample: Arc<OnceCell<Observation>>,
}

#[derive(Default)]
pub(crate) struct Preparation {
    last_request: Option<Instant>,
    pending: Option<Pending>,
}

impl Preparation {
    fn recently_requested(&self) -> bool {
        self.last_request
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
    }

    fn begin(&mut self, session: u64) -> Option<Arc<OnceCell<Observation>>> {
        if session == 0
            || self.recently_requested()
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.session == session || p.started.elapsed() < Duration::from_secs(1))
        {
            return None;
        }
        let sample = Arc::new(OnceCell::new());
        self.pending = Some(Pending {
            session,
            started: Instant::now(),
            sample: sample.clone(),
        });
        Some(sample)
    }

    // The ordinary request may arrive before the asynchronous preparation.
    // Use one lock for both directions so at most one observation is started.
    pub(super) fn claim(&mut self, session: u64) -> Option<Arc<OnceCell<Observation>>> {
        if session == 0 || self.recently_requested() {
            return None;
        }
        self.last_request = Some(Instant::now());
        Some(
            self.pending
                .take_if(|p| p.session == session)
                .filter(|p| p.started.elapsed() < super::RENDEZVOUS_RPC_TIMEOUT)
                .map(|p| p.sample)
                .unwrap_or_default(),
        )
    }
}

pub(crate) fn prepare(state: &Arc<VibeServerState>, conn: &quinn::Connection, session: u64) {
    let Some(active) = state.streaming_client() else {
        return;
    };
    if active.conn.stable_id() != conn.stable_id()
        || active.media_session_id.load(Ordering::Acquire) != session
    {
        return;
    }
    let socket = state.hybrid_socket.clone();
    let addr = conn.remote_address();
    let Some(peer) = decode_stateless_tunnel_ula(addr).map(|v| v.0).or_else(|| {
        socket
            .tunnel_endpoint()?
            .resolve_virtual_ip(addr.ip().to_canonical())
    }) else {
        return;
    };
    if !socket.needs_physical_upgrade(peer) {
        return;
    }
    let Some(cell) = active.preparation.lock().unwrap().begin(session) else {
        return;
    };
    let owner = Arc::downgrade(&active);
    tokio::spawn(async move {
        if owner.upgrade().is_some_and(|v| {
            v.conn.close_reason().is_none() && v.media_session_id.load(Ordering::Acquire) == session
        }) && socket.needs_physical_upgrade(peer)
        {
            cell.get_or_init(|| observe_host_47999_stun(&socket)).await;
        }
    });
}

#[test]
fn a_launch_and_the_first_rpc_share_one_observation() {
    let mut state = Preparation::default();
    assert!(state.begin(0).is_none());
    assert!(state.claim(0).is_none());
    let original = state.begin(17).unwrap();
    assert!(state.begin(17).is_none());
    assert!(Arc::ptr_eq(&original, &state.claim(17).unwrap()));
    assert!(state.claim(17).is_none());
    assert!(state.begin(18).is_none());

    let mut late = Preparation::default();
    let _ = late.claim(19).unwrap();
    assert!(late.begin(19).is_none());

    let mut other = Preparation::default();
    let old = other.begin(20).unwrap();
    assert!(!Arc::ptr_eq(&old, &other.claim(21).unwrap()));
    let mut expired = Preparation::default();
    let old = expired.begin(22).unwrap();
    expired.pending.as_mut().unwrap().started -= super::RENDEZVOUS_RPC_TIMEOUT;
    assert!(!Arc::ptr_eq(&old, &expired.claim(22).unwrap()));
}
