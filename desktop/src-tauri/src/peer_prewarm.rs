//! Pipeline status lookups per paired peer. A slow probe or NAT check must
//! not keep the webview from seeing a catalog that has already arrived.
use super::*;
use tokio::sync::Semaphore;

#[derive(Clone, Serialize)]
pub(super) struct Target {
    pub(super) ed25519_pubkey_hex: String,
    pub(super) endpoint: String,
}

#[derive(Serialize)]
pub struct PeerReady {
    pub(super) device_id: String,
    #[serde(flatten)]
    pub(super) target: Target,
    pub(super) rtt_ms: u32,
    pub(super) catalog: Catalog,
}

struct Pending {
    device: String,
    target: Target,
    rtt: Option<u32>,
    catalog: Option<Catalog>,
    fresh: bool,
}

struct Budget {
    probes: Arc<Semaphore>,
    queries: Semaphore,
}

impl PeerCache {
    #[cfg(any(feature = "desktop-shell", test))]
    pub(super) fn store_manual_catalog(
        &self,
        generation: u64,
        key: String,
        catalog: Catalog,
    ) -> Option<Catalog> {
        let mut cache = self.cache.lock().unwrap();
        if cache.generation != generation {
            return None;
        }
        cache
            .catalogs
            .insert(key, (Instant::now(), catalog.clone()));
        Some(catalog)
    }

    // The NAT check or an offline host may still be pending when a manual
    // refresh completes. Resolve cached snapshots again at delivery time.
    #[cfg(any(feature = "desktop-shell", test))]
    pub(super) fn reconcile_report(
        &self,
        generation: u64,
        report: &mut WarmReport,
        paired: impl Fn(&str) -> bool,
    ) -> bool {
        report.targets.retain(|_, t| paired(&t.ed25519_pubkey_hex));
        let cache = self.cache.lock().unwrap();
        if cache.generation != generation {
            return false;
        }
        report
            .rtt_ms
            .retain(|id, _| report.targets.contains_key(id));
        report.catalogs.retain(|id, catalog| {
            let Some(target) = report.targets.get(id) else {
                return false;
            };
            let Some((at, latest)) = cache.catalogs.get(&target.ed25519_pubkey_hex) else {
                return false;
            };
            if at.elapsed() >= Duration::from_secs(45) {
                return false;
            }
            *catalog = latest.clone();
            true
        });
        true
    }

    fn cache_hint(self: &Arc<Self>, generation: u64, key: String, hint: PreparedRoute) -> bool {
        let mut cache = self.cache.lock().unwrap();
        if generation != cache.generation {
            return false;
        }
        cache.ready.insert(key.clone(), hint);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(ROUTE_LIFETIME).await;
            if let Some(peers) = weak.upgrade() {
                let mut cache = peers.cache.lock().unwrap();
                if generation == cache.generation
                    && cache.ready.get(&key).is_some_and(|hint| !hint.is_fresh())
                {
                    cache.ready.remove(&key);
                }
            }
        });
        true
    }

    async fn probe_one(
        self: Arc<Self>,
        mut item: Pending,
        identity: VibeIdentity,
        generation: u64,
        route: ControllerRoute,
        budget: Arc<Budget>,
    ) -> Option<Pending> {
        let key = &item.target.ed25519_pubkey_hex;
        let endpoint = &item.target.endpoint;
        let peer = hex_decode_32(key).ok()?;
        let ready = {
            let cache = self.cache.lock().unwrap();
            if generation != cache.generation {
                return None;
            }
            cache
                .ready
                .get(key)
                .filter(|hint| hint.matches(endpoint, route) && !hint.refresh_due())
                .map(|hint| (hint.address(), hint.rtt_ms()))
        };
        let (address, rtt) = if let Some(pair) = ready {
            pair
        } else {
            let permit = budget.probes.clone().acquire_owned().await.ok()?;
            if self.generation() != generation {
                return None;
            }
            let probe_id = identity.clone();
            let endpoint = endpoint.clone();
            let probed = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                PreparedRoute::probe(&endpoint, peer, &probe_id, route)
            })
            .await
            .ok()?;
            let Ok(hint) = probed else {
                return Some(item);
            };
            let pair = (hint.address(), hint.rtt_ms());
            if !self.cache_hint(generation, key.clone(), hint) {
                return None;
            }
            pair
        };
        item.rtt = Some(rtt);
        if item.catalog.is_none() {
            let _slot = budget.queries.acquire().await.ok()?;
            if generation != self.generation() {
                return None;
            }
            if let Ok(Ok(boot)) = tokio::time::timeout(
                Duration::from_millis(800),
                VibeQuicClient::query_status(address, &identity, peer, route),
            )
            .await
            {
                let mut cache = self.cache.lock().unwrap();
                if generation != cache.generation {
                    return None;
                }
                // A user-initiated refresh that finished during the probe wins.
                let catalog = cache
                    .catalogs
                    .get(key)
                    .filter(|(at, _)| at.elapsed() < Duration::from_secs(45))
                    .map(|(_, value)| value.clone())
                    .unwrap_or_else(|| {
                        let data = Catalog::from(boot);
                        cache
                            .catalogs
                            .insert(key.clone(), (Instant::now(), data.clone()));
                        data
                    });
                item.catalog = Some(catalog);
                item.fresh = true;
            }
        }
        Some(item)
    }

    pub(super) async fn warm_peers(
        self: &Arc<Self>,
        mut fleet: Vec<FleetDeviceCard>,
        identity: &VibeIdentity,
        generation: u64,
        route: ControllerRoute,
        ready: impl Fn(PeerReady),
    ) -> WarmReport {
        let mut report = WarmReport::default();
        let mut tasks = tokio::task::JoinSet::new();
        let budget = Arc::new(Budget {
            probes: Arc::new(Semaphore::new(4)),
            queries: Semaphore::new(4),
        });
        fleet.retain(|c| c.paired && !c.is_self_host);
        // Prefer live discovery and recent round trips to saved offline addresses.
        fleet.sort_by_key(|c| (c.rtt_ms == 0, c.route_badge != FleetRouteBadge::LanDirect));
        let proxy = matches!(route, ControllerRoute::Socks5 { .. });
        let mut scheduled = 0;
        for card in fleet {
            let key = card.ed25519_pubkey_hex.to_ascii_lowercase();
            if hex_decode_32(&key).is_err() {
                continue;
            }
            let catalog = {
                let cache = self.cache.lock().unwrap();
                if cache.generation != generation {
                    return WarmReport::default();
                }
                cache
                    .catalogs
                    .get(&key)
                    .filter(|(at, _)| at.elapsed() < Duration::from_secs(45))
                    .map(|(_, data)| data.clone())
            };
            let item = Pending {
                device: card.device_id,
                target: Target {
                    ed25519_pubkey_hex: key,
                    endpoint: card.endpoint,
                },
                rtt: None,
                catalog,
                fresh: false,
            };
            if !proxy && card.connectable && scheduled < 16 {
                scheduled += 1;
                tasks.spawn(self.clone().probe_one(
                    item,
                    identity.clone(),
                    generation,
                    route,
                    budget.clone(),
                ));
            } else {
                report.include(item, &ready);
            }
        }
        while let Some(outcome) = tasks.join_next().await {
            if self.generation() != generation {
                return WarmReport::default();
            }
            if let Ok(Some(item)) = outcome {
                report.include(item, &ready);
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_catalog_wins_over_the_warm_snapshot_until_disconnect() {
        let peers = PeerCache::default();
        let generation = peers.generation();
        let app = |running_app_id| Catalog {
            name: String::new(),
            apps: vec![],
            running_app_id,
        };
        let mut report = WarmReport::default();
        report.include(
            Pending {
                device: "pc".into(),
                target: Target {
                    ed25519_pubkey_hex: "key".into(),
                    endpoint: "localhost".into(),
                },
                rtt: Some(5),
                catalog: Some(app(1)),
                fresh: false,
            },
            &|_| unreachable!(),
        );
        peers
            .store_manual_catalog(generation, "key".into(), app(2))
            .unwrap();
        assert!(peers.reconcile_report(generation, &mut report, |key| key == "key"));
        assert_eq!(report.catalogs["pc"].running_app_id, 2);
        assert_eq!(report.rtt_ms["pc"], 5);
        assert!(peers.reconcile_report(generation, &mut report, |_| false));
        assert!(
            report.catalogs.is_empty() && report.rtt_ms.is_empty() && report.targets.is_empty()
        );
        peers.invalidate();
        assert!(
            peers
                .store_manual_catalog(generation, "key".into(), app(3))
                .is_none()
        );
        assert!(!peers.reconcile_report(generation, &mut report, |_| true));
        assert!(peers.cache.lock().unwrap().catalogs.is_empty());
    }
}

impl WarmReport {
    fn include(&mut self, item: Pending, ready: &impl Fn(PeerReady)) {
        if item.rtt.is_none() && item.catalog.is_none() {
            return;
        }
        if let Some(rtt) = item.rtt {
            self.rtt_ms.insert(item.device.clone(), rtt);
        }
        if let Some(catalog) = item.catalog {
            if item.fresh {
                ready(PeerReady {
                    device_id: item.device.clone(),
                    target: item.target.clone(),
                    rtt_ms: item.rtt.unwrap_or_default(),
                    catalog: catalog.clone(),
                });
            }
            self.catalogs.insert(item.device.clone(), catalog);
        }
        self.targets.insert(item.device, item.target);
    }
}
