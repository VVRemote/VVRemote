use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crossbeam::atomic::AtomicCell;
use dashmap::{DashMap, DashSet};
use parking_lot::RwLock;
use tokio::{select, sync::mpsc};
use tokio_util::task::AbortOnDropHandle;
use tracing::Instrument;

use super::{
    PacketRecvChan,
    peer_conn::{PeerConn, PeerConnId},
};
use crate::{
    common::{
        PeerId,
        error::Error,
        global_ctx::{ArcGlobalCtx, GlobalCtxEvent},
        shrink_dashmap,
    },
    proto::{api::instance::PeerConnInfo, peer_rpc::PeerIdentityType},
    tunnel::packet_def::ZCPacket,
};

type ArcPeerConn = Arc<PeerConn>;
type ConnMap = Arc<DashMap<PeerConnId, ArcPeerConn>>;

/// Borrowed RAII guard tracking concurrent `add_peer_conn` operations (`SEC-R3-01` & `PEER-R4-01`).
pub struct InflightConnAddGuard<'a> {
    peer: &'a Peer,
}

impl Drop for InflightConnAddGuard<'_> {
    fn drop(&mut self) {
        self.peer
            .inflight_adding_conns
            .fetch_sub(1, Ordering::AcqRel);
        self.peer.inflight_ready_notify.notify_waiters();
    }
}

/// Owned RAII guard acquired atomically inside `PeerMap::add_new_peer_conn`'s `DashMap` shard lock
/// and passed directly into `Peer::add_peer_conn_with_owned_guard` so `inflight_adding_conns` is
/// incremented ONCE (eliminating double-guard layering, `PEER-R4-01`).
pub struct OwnedInflightConnAddGuard {
    peer: Arc<Peer>,
}

impl Drop for OwnedInflightConnAddGuard {
    fn drop(&mut self) {
        self.peer
            .inflight_adding_conns
            .fetch_sub(1, Ordering::AcqRel);
        self.peer.inflight_ready_notify.notify_waiters();
    }
}

pub struct Peer {
    pub peer_node_id: PeerId,
    conns: ConnMap,
    global_ctx: ArcGlobalCtx,

    packet_recv_chan: PacketRecvChan,

    close_event_sender: mpsc::Sender<PeerConnId>,
    close_event_listener: AbortOnDropHandle<()>,

    shutdown_notifier: Arc<tokio::sync::Notify>,
    inflight_adding_conns: AtomicUsize,
    inflight_ready_notify: tokio::sync::Notify,

    default_conn_id: Arc<AtomicCell<PeerConnId>>,
    peer_identity_type: Arc<AtomicCell<Option<PeerIdentityType>>>,
    peer_public_key: Arc<RwLock<Option<Vec<u8>>>>,
    default_conn_id_clear_task: AbortOnDropHandle<()>,
}

impl Peer {
    pub fn new(
        peer_node_id: PeerId,
        packet_recv_chan: PacketRecvChan,
        global_ctx: ArcGlobalCtx,
    ) -> Self {
        let conns: ConnMap = Arc::new(DashMap::new());
        let (close_event_sender, mut close_event_receiver) = mpsc::channel(10);
        let shutdown_notifier = Arc::new(tokio::sync::Notify::new());
        let peer_identity_type = Arc::new(AtomicCell::new(None));
        let peer_identity_type_copy = peer_identity_type.clone();
        let peer_public_key = Arc::new(RwLock::new(None));
        let peer_public_key_copy = peer_public_key.clone();

        let conns_copy = conns.clone();
        let shutdown_notifier_copy = shutdown_notifier.clone();
        let global_ctx_copy = global_ctx.clone();
        let close_event_listener = AbortOnDropHandle::new(tokio::spawn(
            async move {
                loop {
                    select! {
                        ret = close_event_receiver.recv() => {
                            let Some(ret) = ret else {
                                break;
                            };
                            tracing::warn!(?peer_node_id, ?ret, "notified that peer conn is closed");
                            if let Some((_, conn)) = conns_copy.remove(&ret) {
                                global_ctx_copy.issue_event(GlobalCtxEvent::PeerConnRemoved(
                                    conn.get_conn_info(),
                                ));
                                shrink_dashmap(&conns_copy, Some(4));
                                if conns_copy.is_empty() {
                                    peer_identity_type_copy.store(None);
                                    *peer_public_key_copy.write() = None;
                                }
                            }
                        }
                        _ = shutdown_notifier_copy.notified() => {
                            close_event_receiver.close();
                            tracing::warn!(?peer_node_id, "peer close event listener notified");
                        }
                    }
                }
                tracing::info!("peer {} close event listener exit", peer_node_id);
            }
            .instrument(tracing::info_span!("peer_close_event_listener", ?peer_node_id)),
        ));

        let default_conn_id = Arc::new(AtomicCell::new(PeerConnId::default()));
        let conns_copy = conns.clone();
        let default_conn_id_copy = default_conn_id.clone();
        let default_conn_id_clear_task = AbortOnDropHandle::new(tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                if conns_copy.len() > 1 {
                    let cur_id = default_conn_id_copy.load();
                    if let Some((next_id, _)) = Self::pick_best_conn_hysteretic(&conns_copy, cur_id)
                        && next_id != cur_id
                    {
                        default_conn_id_copy.store(next_id);
                    }
                }
            }
        }));

        Peer {
            peer_node_id,
            conns,
            packet_recv_chan,
            global_ctx,
            close_event_sender,
            close_event_listener,
            shutdown_notifier,
            inflight_adding_conns: AtomicUsize::new(0),
            inflight_ready_notify: tokio::sync::Notify::new(),
            default_conn_id,
            peer_identity_type,
            peer_public_key,
            default_conn_id_clear_task,
        }
    }

    #[inline]
    pub fn begin_inflight_conn_add(&self) -> InflightConnAddGuard<'_> {
        self.inflight_adding_conns.fetch_add(1, Ordering::AcqRel);
        InflightConnAddGuard { peer: self }
    }

    #[inline]
    pub fn begin_owned_inflight_conn_add(self: &Arc<Self>) -> OwnedInflightConnAddGuard {
        self.inflight_adding_conns.fetch_add(1, Ordering::AcqRel);
        OwnedInflightConnAddGuard { peer: self.clone() }
    }

    #[inline]
    pub fn inflight_adding_conn_count(&self) -> usize {
        self.inflight_adding_conns.load(Ordering::Acquire)
    }

    #[inline]
    pub fn has_inflight_adding_conns(&self) -> bool {
        self.inflight_adding_conn_count() > 0
    }

    #[inline]
    pub fn is_idle_for_gc(&self) -> bool {
        !self.has_live_conns() && !self.has_inflight_adding_conns()
    }

    pub async fn add_peer_conn(&self, conn: PeerConn) -> Result<(), Error> {
        let _inflight = self.begin_inflight_conn_add();
        self.add_peer_conn_unguarded(conn).await
    }

    pub async fn add_peer_conn_with_owned_guard(
        &self,
        conn: PeerConn,
        _inflight: OwnedInflightConnAddGuard,
    ) -> Result<(), Error> {
        self.add_peer_conn_unguarded(conn).await
    }

    async fn add_peer_conn_unguarded(&self, mut conn: PeerConn) -> Result<(), Error> {
        let conn_identity_type = conn.get_peer_identity_type();
        if let Some(existing_type) = self.peer_identity_type.load()
            && existing_type != conn_identity_type
        {
            return Err(Error::SecretKeyError(format!(
                "peer identity type mismatch. peer: {:?}, conn: {:?}",
                existing_type, conn_identity_type
            )));
        }

        let close_notifier = conn.get_close_notifier();
        let conn_info = conn.get_conn_info();
        let conn_pubkey = conn_info.noise_remote_static_pubkey.clone();
        if let Some(existing_pubkey) = self.peer_public_key.read().as_ref()
            && existing_pubkey != &conn_pubkey
        {
            return Err(Error::SecretKeyError(format!(
                "peer public key mismatch. peer_id: {}, existing_len: {}, new_len: {}",
                self.peer_node_id,
                existing_pubkey.len(),
                conn_pubkey.len()
            )));
        }

        let conn_id = conn.get_conn_id();
        conn.start_recv_loop(self.packet_recv_chan.clone()).await;
        conn.start_pingpong();

        // R5-PEER: Defer writing `peer_identity_type` & `peer_public_key` until the atomic
        // `conns.insert` commit so rejected/raced connections never leave un-cleanable poison state!
        {
            let mut peer_pubkey = self.peer_public_key.write();
            if let Some(existing_type) = self.peer_identity_type.load()
                && existing_type != conn_identity_type
            {
                return Err(Error::SecretKeyError(format!(
                    "peer identity type mismatch. peer: {:?}, conn: {:?}",
                    existing_type, conn_identity_type
                )));
            }
            if let Some(existing_pubkey) = peer_pubkey.as_ref()
                && existing_pubkey != &conn_pubkey
            {
                return Err(Error::SecretKeyError(format!(
                    "peer public key mismatch. peer_id: {}, existing_len: {}, new_len: {}",
                    self.peer_node_id,
                    existing_pubkey.len(),
                    conn_pubkey.len()
                )));
            }
            self.peer_identity_type.store(Some(conn_identity_type));
            if peer_pubkey.is_none() {
                *peer_pubkey = Some(conn_pubkey);
            }
            let is_new_udp = conn.is_udp_tunnel();
            self.conns.insert(conn_id, Arc::new(conn));
            if self.conns.len() == 1 {
                self.default_conn_id.store(conn_id);
            } else if is_new_udp {
                let cur_id = self.default_conn_id.load();
                let cur_non_udp = self
                    .conns
                    .get(&cur_id)
                    .is_none_or(|c| c.is_closed() || !c.is_udp_tunnel());
                if cur_non_udp {
                    self.default_conn_id.store(conn_id);
                }
            }
        }
        self.inflight_ready_notify.notify_waiters();

        let close_event_sender = self.close_event_sender.clone();
        tokio::spawn(async move {
            let conn_id = close_notifier.get_conn_id();
            if let Some(mut waiter) = close_notifier.get_waiter().await {
                let _ = waiter.recv().await;
            }
            if let Err(e) = close_event_sender.send(conn_id).await {
                tracing::warn!(?conn_id, "failed to send close event: {}", e);
            }
        });

        self.global_ctx
            .issue_event(GlobalCtxEvent::PeerConnAdded(conn_info));
        Ok(())
    }

    fn conn_rank_and_latency(conn: &PeerConn) -> ((bool, bool), u64) {
        let severe_loss = conn.loss_rate_percent() >= 25;
        let non_udp_rank = !conn.is_udp_tunnel();
        let raw_lat = conn.get_stats().latency_us;
        let latency = if raw_lat == 0 { u64::MAX - 1 } else { raw_lat };
        ((severe_loss, non_udp_rank), latency)
    }

    fn pick_best_conn_hysteretic(
        conns: &DashMap<PeerConnId, ArcPeerConn>,
        current_id: PeerConnId,
    ) -> Option<(PeerConnId, ArcPeerConn)> {
        let current = conns
            .get(&current_id)
            .filter(|c| !c.is_closed())
            .map(|c| {
                let (tier, lat) = Self::conn_rank_and_latency(c.value());
                (tier, lat, c.value().clone())
            });

        let mut best: Option<(((bool, bool), u64), PeerConnId, ArcPeerConn)> = None;
        for entry in conns.iter() {
            if entry.value().is_closed() {
                continue;
            }
            let (tier, lat) = Self::conn_rank_and_latency(entry.value());
            let key = (tier, lat);
            if best.as_ref().is_none_or(|(min_k, _, _)| key < *min_k) {
                best = Some((key, entry.get_conn_id(), entry.value().clone()));
            }
        }
        let ((best_tier, best_lat), best_id, best_conn) = best?;
        if let Some((cur_tier, cur_lat, cur_conn)) = current {
            if best_id == current_id || cur_tier < best_tier {
                return Some((current_id, cur_conn));
            }
            if best_tier == cur_tier {
                // Require >= 2 ms AND >= 15% lower RTT to switch within the same tier,
                // preventing 5-second dual-stack IPv4/IPv6 UDP oscillation.
                let beats_hysteresis = best_lat.saturating_add(2_000) < cur_lat
                    && best_lat.saturating_mul(100) < cur_lat.saturating_mul(85);
                if !beats_hysteresis {
                    return Some((current_id, cur_conn));
                }
            }
        }
        Some((best_id, best_conn))
    }

    fn try_pick_best_conn(&self) -> Option<ArcPeerConn> {
        let default_conn_id = self.default_conn_id.load();
        if let Some(conn) = self.conns.get(&default_conn_id)
            && !conn.is_closed()
            && conn.loss_rate_percent() < 25
        {
            return Some(conn.clone());
        }
        if let Some((best_id, best_conn)) =
            Self::pick_best_conn_hysteretic(&self.conns, default_conn_id)
        {
            self.default_conn_id.store(best_id);
            return Some(best_conn);
        }
        None
    }

    /// `PEER-R4-01`: Pins and calls `notified.as_mut().enable()` **BEFORE** `try_pick_best_conn()`
    /// so `notify_waiters()` can NEVER slip into a missed-wakeup gap, and immediately exits waiting
    /// if `inflight_adding_conns` drops to `0` (e.g. failed handshake/key validation).
    async fn select_conn(&self) -> Option<ArcPeerConn> {
        if let Some(c) = self.try_pick_best_conn() {
            return Some(c);
        }
        if !self.has_inflight_adding_conns() {
            return None;
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(50);
        loop {
            let notified = self.inflight_ready_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if let Some(c) = self.try_pick_best_conn() {
                return Some(c);
            }
            if !self.has_inflight_adding_conns() {
                return self.try_pick_best_conn();
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.try_pick_best_conn();
            }
            if let Some(c) = self.try_pick_best_conn() {
                return Some(c);
            }
            if !self.has_inflight_adding_conns() {
                return None;
            }
        }
    }

    pub async fn send_msg(&self, msg: ZCPacket) -> Result<(), Error> {
        let Some(conn) = self.select_conn().await else {
            return Err(Error::PeerNoConnectionError(self.peer_node_id));
        };
        conn.send_msg(msg).await?;
        Ok(())
    }

    pub async fn close_peer_conn(&self, conn_id: &PeerConnId) -> Result<(), Error> {
        if !self.conns.contains_key(conn_id) {
            return Err(Error::NotFound);
        }
        self.close_event_sender.send(*conn_id).await.unwrap();
        Ok(())
    }

    pub async fn list_peer_conns(&self) -> Vec<PeerConnInfo> {
        let conns: Vec<ArcPeerConn> = self.conns.iter().map(|c| c.clone()).collect();
        let mut ret = Vec::new();
        for conn in conns {
            let info = conn.get_conn_info();
            if !info.is_closed {
                ret.push(info);
            } else {
                let conn_id = info.conn_id.parse().unwrap();
                let _ = self.close_peer_conn(&conn_id).await;
            }
        }
        ret
    }

    pub fn has_live_conns(&self) -> bool {
        self.conns.iter().any(|entry| !entry.value().is_closed())
    }

    pub fn has_directly_connected_conn(&self) -> bool {
        self.conns
            .iter()
            .any(|entry| !entry.value().is_closed() && !entry.value().is_hole_punched())
    }

    pub fn get_directly_connections(&self) -> DashSet<uuid::Uuid> {
        self.conns
            .iter()
            .filter(|entry| !(entry.value()).is_hole_punched())
            .map(|entry| (entry.value()).get_conn_id())
            .collect()
    }

    pub fn get_default_conn_id(&self) -> PeerConnId {
        self.default_conn_id.load()
    }

    pub fn get_peer_identity_type(&self) -> Option<PeerIdentityType> {
        self.peer_identity_type.load()
    }

    pub fn get_peer_public_key(&self) -> Option<Vec<u8>> {
        self.peer_public_key.read().clone()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.close_event_listener.abort();
        self.default_conn_id_clear_task.abort();
        for entry in self.conns.iter() {
            self.global_ctx.issue_event(GlobalCtxEvent::PeerConnRemoved(
                entry.value().get_conn_info(),
            ));
        }
        self.conns.clear();
        tracing::debug!("peer {} is dropped", self.peer_node_id);
    }
}

#[cfg(test)]
mod tests;
