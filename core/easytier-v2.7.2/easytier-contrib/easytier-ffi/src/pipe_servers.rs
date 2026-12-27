//! Update only the discovery connectors of a running pipe. The peer identity,
//! physical listener, media subscribers and unrelated direct links survive.
use crate::pipe_config::PeerPipeConfig;
use easytier::{common::config::PeerConfig, instance::factory::NativeCoreInstance};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

pub(crate) type Seeds = Arc<arc_swap::ArcSwap<Vec<PeerConfig>>>;

type Rules = Vec<(String, bool)>;
pub(crate) struct Change {
    next: Vec<PeerConfig>,
    rules: Rules,
    result: std::sync::mpsc::SyncSender<bool>,
}

pub(crate) struct Updates {
    previous: Mutex<Rules>,
    scope: AtomicU64,
    tx: mpsc::Sender<Change>,
}

impl Updates {
    pub(crate) fn new(cfg: &PeerPipeConfig) -> (Self, mpsc::Receiver<Change>) {
        let (tx, rx) = mpsc::channel(1);
        (
            Self {
                previous: Mutex::new(cfg.relay_rules()),
                scope: AtomicU64::new(u64::from(
                    cfg.bootstrap_peers
                        .iter()
                        .any(|s| crate::pipe_config::official_seed(s)),
                )),
                tx,
            },
            rx,
        )
    }

    pub(crate) fn scope(&self) -> (u64, bool) {
        let n = self.scope.load(Ordering::Acquire);
        (n >> 1, n & 1 != 0)
    }
    pub(crate) fn network_changed(&self) {
        self.scope.fetch_add(2, Ordering::AcqRel);
        vibe_quic_core::nat_rendezvous::invalidate_observations();
    }
    fn installed(&self, rules: &Rules) {
        let official = u64::from(
            rules
                .iter()
                .any(|(s, _)| crate::pipe_config::official_seed(s)),
        );
        let _ = self
            .scope
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                Some((n & !1).wrapping_add(2) | official)
            });
        vibe_quic_core::nat_rendezvous::invalidate_observations();
    }
    pub(crate) fn try_apply(
        &self,
        base: &PeerPipeConfig,
        next: &PeerPipeConfig,
        peers: Vec<PeerConfig>,
    ) -> bool {
        if base.bootstrap_peers.is_empty() || next.bootstrap_peers.is_empty() {
            return false;
        }
        let mut compare = base.clone();
        compare.bootstrap_peers = next.bootstrap_peers.clone();
        compare.relay_peers = next.relay_peers.clone();
        // Room, credentials and global transport policies require a full replacement.
        if &compare != next {
            return false;
        }
        let mut last = self.previous.lock().unwrap_or_else(|e| e.into_inner());
        let rules = next.relay_rules();
        // An explicit restart with identical settings must still restart.
        if *last == rules {
            return false;
        }
        let (result, ack) = std::sync::mpsc::sync_channel(1);
        if self
            .tx
            .try_send(Change {
                next: peers,
                rules: rules.clone(),
                result,
            })
            .is_err()
            || !matches!(ack.recv_timeout(Duration::from_millis(900)), Ok(true))
        {
            return false;
        }
        self.installed(&rules);
        *last = rules;
        true
    }
}

impl Change {
    pub(crate) async fn apply(self, instance: &NativeCoreInstance, seeds: &Seeds) {
        let previous = seeds.load_full();
        let pm = instance.peer_manager();
        pm.set_vv_relay_permissions(&self.rules);
        for old in previous
            .iter()
            .filter(|p| !self.next.iter().any(|n| n.uri == p.uri))
        {
            instance.remove_connector(&old.uri);
            // Removing a manual connector cancels retries, but existing
            // sockets must also be retired; do not close other peer links.
            for map in [
                pm.get_peer_map(),
                pm.get_foreign_network_client().get_peer_map(),
            ] {
                for peer in map.list_peers() {
                    let Some(conns) = map.list_peer_conns(peer).await else {
                        continue;
                    };
                    for c in conns {
                        if c.is_client
                            && !c.is_closed
                            && c.tunnel
                                .as_ref()
                                .and_then(|t| t.remote_addr.as_ref())
                                .is_some_and(|remote| remote.url == old.uri.as_str())
                            && let Ok(id) = uuid::Uuid::parse_str(&c.conn_id)
                        {
                            let _ = map.close_peer_conn(peer, &id).await;
                        }
                    }
                }
            }
        }
        for new in self
            .next
            .iter()
            .filter(|p| !previous.iter().any(|o| o.uri == p.uri))
        {
            if instance.add_connector(new.uri.clone()).is_err() {
                let _ = self.result.send(false);
                return;
            }
        }
        seeds.store(Arc::new(self.next));
        let _ = self.result.send(true);
    }
}

#[test]
fn hot_switch_and_network_handover_rescope_stun() {
    let mut cfg = PeerPipeConfig::default();
    let (updates, _) = Updates::new(&cfg);
    assert_eq!(updates.scope(), (0, false));
    cfg.bootstrap_peers
        .push(include!("../../vv_mesh_seed.inc").into());
    updates.installed(&cfg.relay_rules());
    assert_eq!(updates.scope(), (1, true));
    updates.network_changed();
    assert_eq!(updates.scope(), (2, true));
    updates.installed(&vec![("udp://custom.invalid:11010".into(), false)]);
    assert_eq!(updates.scope(), (3, false));
}
