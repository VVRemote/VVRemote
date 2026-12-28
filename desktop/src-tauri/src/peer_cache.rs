//! Local discovery, short-lived P2P prewarming and handoff to the stage.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;
use vibe_quic_core::controller_route::ControllerRoute;
use vibe_quic_core::crypto_pair::{VibeIdentity, hex_decode_32};
use vibe_quic_core::endpoint::VibeQuicClient;
use vibe_quic_core::lan_discovery::{DiscoveredLanHost, discover_lan_hosts};
use vibe_quic_core::p2p_prewarm::{PreparedRoute, ROUTE_LIFETIME};

use crate::controller_net::{
    assemble_fleet_with_resolved_local_fp, resolve_effective_local_host_fp,
};
use crate::fleet_discovery::{
    FleetDeviceCard, FleetRouteBadge, NatDiagnosticsReport, RemoteAppTile,
};

#[derive(Clone, Serialize)]
pub struct Catalog {
    name: String,
    apps: Vec<RemoteAppTile>,
    running_app_id: u32,
}

impl From<vibe_quic_core::protocol::GetHostBootstrapResponse> for Catalog {
    fn from(boot: vibe_quic_core::protocol::GetHostBootstrapResponse) -> Self {
        Self {
            name: boot.host_name,
            running_app_id: boot.running_app_id,
            apps: boot
                .apps
                .into_iter()
                .map(|app| RemoteAppTile {
                    app_id: app.app_id,
                    title: app.title,
                    supports_hdr10: app.hdr_supported,
                    category: if app.app_id == 1 { "desktop" } else { "app" }.into(),
                    cmd: None,
                })
                .collect(),
        }
    }
}

#[derive(Default)]
struct Cached {
    local: (String, u16),
    lan: Vec<DiscoveredLanHost>,
    scanned_at: Option<Instant>,
    et_probe: Option<(Instant, serde_json::Value)>,
    et_endpoint_keys: HashMap<String, String>,
    generation: u64,
    ready: HashMap<String, PreparedRoute>,
    catalogs: HashMap<String, (Instant, Catalog)>,
}

#[derive(Default)]
pub struct PeerCache {
    cache: Mutex<Cached>,
    scanning: AsyncMutex<()>,
    checking: AsyncMutex<()>,
}

impl PeerCache {
    pub fn note_host(&self, key: &str, port: u16) {
        self.cache.lock().unwrap().local = (key.to_owned(), port);
    }

    pub fn local_public_key(&self) -> String {
        self.cache.lock().unwrap().local.0.clone()
    }

    pub fn cached_lan(&self) -> Vec<DiscoveredLanHost> {
        let cache = self.cache.lock().unwrap();
        if cache
            .scanned_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(30))
        {
            cache.lan.clone()
        } else {
            vec![]
        }
    }

    // Discovery is a UI hint only. Never adopt the endpoint, authorization,
    // or public key of an unverified beacon during enrollment.
    pub fn apply_discovered_platform(&self, card: &mut FleetDeviceCard) {
        if !card.paired || card.ed25519_pubkey_hex.len() != 64 {
            return;
        }
        if let Some(host) = self
            .cached_lan()
            .into_iter()
            .map(|peer| peer.announcement)
            .find(|h| {
                h.ed25519_pubkey_hex
                    .eq_ignore_ascii_case(&card.ed25519_pubkey_hex)
            })
            && matches!(host.os_family.as_str(), "macos" | "windows" | "linux")
        {
            card.os_family = host.os_family;
        }
    }

    pub fn invalidate(&self) {
        let mut cache = self.cache.lock().unwrap();
        cache.generation = cache.generation.wrapping_add(1);
        cache.ready.clear();
        cache.catalogs.clear();
        cache.scanned_at = None;
        cache.lan.clear();
        cache.et_probe = None;
        cache.et_endpoint_keys.clear();
    }

    pub(crate) fn generation(&self) -> u64 {
        self.cache.lock().unwrap().generation
    }

    pub(crate) fn remember_nat(
        &self,
        generation: u64,
        nat: &crate::SharedNatCache,
        report: &NatDiagnosticsReport,
    ) {
        let cache = self.cache.lock().unwrap();
        if generation == cache.generation {
            *nat.lock().unwrap() = Some((Instant::now(), report.clone()));
        }
    }

    fn note_easytier_probe(&self, generation: u64, probe: serde_json::Value) {
        let mut cache = self.cache.lock().unwrap();
        if generation != cache.generation {
            return;
        }
        cache.et_endpoint_keys.clear();
        cache.et_probe = Some((Instant::now(), probe));
    }

    pub fn resolve_known_pubkey_by_endpoint(&self, endpoint: &str) -> Option<String> {
        self.cache
            .lock()
            .ok()
            .filter(|c| {
                c.et_probe
                    .as_ref()
                    .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(30))
            })
            .and_then(|c| c.et_endpoint_keys.get(endpoint.trim()).cloned())
    }

    pub async fn refresh_lan(&self) -> Vec<DiscoveredLanHost> {
        let _gate = self.scanning.lock().await;
        let generation = {
            let cache = self.cache.lock().unwrap();
            if cache
                .scanned_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                return cache.lan.clone();
            }
            cache.generation
        };
        let found = tokio::task::spawn_blocking(|| discover_lan_hosts(Duration::from_millis(120)))
            .await
            .unwrap_or_default();
        let mut cache = self.cache.lock().unwrap();
        if generation == cache.generation {
            cache.lan.clone_from(&found);
            cache.scanned_at = Some(Instant::now());
        }
        cache.lan.clone()
    }

    // A cold cache may need the persisted local host key and local interface
    // checks. Run those on a blocking worker, including on the first paint.
    #[cfg(feature = "desktop-shell")]
    pub(crate) async fn fleet_for_store(
        self: &Arc<Self>,
        store: &Arc<crate::local_store::LocalDesktopStore>,
    ) -> Result<Vec<FleetDeviceCard>, String> {
        let peers = self.clone();
        let store = store.clone();
        tokio::task::spawn_blocking(move || {
            peers.fleet(&store.saved_hosts(), store.controller_identity())
        })
        .await
        .map_err(|e| e.to_string())
    }

    pub fn fleet(
        &self,
        saved: &[FleetDeviceCard],
        identity: &VibeIdentity,
    ) -> Vec<FleetDeviceCard> {
        let (key, port, et_cached) = {
            let cache = self.cache.lock().unwrap();
            let et = cache
                .et_probe
                .as_ref()
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(30))
                .cloned();
            (cache.local.0.clone(), cache.local.1, et)
        };
        let local_fp = resolve_effective_local_host_fp(&key);
        let live_lan = self.cached_lan();
        if let Some((stamp, et_probe)) = et_cached {
            let mut cards = assemble_fleet_with_resolved_local_fp(
                &local_fp,
                port,
                saved,
                identity,
                live_lan.clone(),
            );
            let ctrl_fp = identity.ed25519_pubkey_hex();
            let ep_map =
                merge_easytier_probed_peers(&mut cards, &et_probe, &live_lan, &local_fp, &ctrl_fp);
            if let Ok(mut cache) = self.cache.lock()
                && cache.et_probe.as_ref().is_some_and(|(at, _)| *at == stamp)
            {
                cache.et_endpoint_keys = ep_map;
            }
            cards
        } else {
            assemble_fleet_with_resolved_local_fp(&local_fp, port, saved, identity, live_lan)
        }
    }

    pub fn take(&self, key: &str, endpoint: &str) -> Option<PreparedRoute> {
        let route = ControllerRoute::current().ok()?;
        let mut cache = self.cache.lock().ok()?;
        cache
            .ready
            .remove(&key.to_ascii_lowercase())
            .filter(|hint| hint.matches(endpoint, route))
    }

    async fn prepare(
        self: &Arc<Self>,
        fleet: Vec<FleetDeviceCard>,
        id: &VibeIdentity,
        generation: u64,
        route: ControllerRoute,
    ) -> HashMap<String, u32> {
        let mut tasks = tokio::task::JoinSet::new();
        let mut times = HashMap::new();
        if matches!(route, ControllerRoute::Socks5 { .. }) {
            return times;
        }
        // Limit both open sockets and concurrent DNS calls. A large fleet is
        // never a reason to queue unbounded work in front of a real connection.
        let mut candidates = fleet
            .into_iter()
            .filter(|d| d.paired && !d.is_self_host && d.connectable)
            .take(16);
        loop {
            while tasks.len() < 4 {
                let Some(card) = candidates.next() else {
                    break;
                };
                let key = card.ed25519_pubkey_hex.to_ascii_lowercase();
                let Ok(peer) = hex_decode_32(&key) else {
                    continue;
                };
                let cache = self.cache.lock().unwrap();
                if cache.generation != generation {
                    return HashMap::new();
                }
                if let Some(entry) = cache
                    .ready
                    .get(&key)
                    .filter(|e| e.matches(&card.endpoint, route) && !e.refresh_due())
                {
                    times.insert(card.device_id, entry.rtt_ms());
                    continue;
                }
                let id = id.clone();
                tasks.spawn_blocking(move || {
                    let hint = PreparedRoute::probe(&card.endpoint, peer, &id, route).ok()?;
                    Some((key, card.device_id, hint))
                });
            }
            let Some(outcome) = tasks.join_next().await else {
                break;
            };
            if let Ok(Some((key, device_id, hint))) = outcome {
                let mut cache = self.cache.lock().unwrap();
                if cache.generation != generation {
                    return HashMap::new();
                }
                times.insert(device_id, hint.rtt_ms());
                cache.ready.insert(key.clone(), hint);
                let weak = Arc::downgrade(self);
                tokio::spawn(async move {
                    tokio::time::sleep(ROUTE_LIFETIME).await;
                    if let Some(peers) = weak.upgrade() {
                        let mut cache = peers.cache.lock().unwrap();
                        if generation == cache.generation
                            && cache.ready.get(&key).is_some_and(|entry| !entry.is_fresh())
                        {
                            cache.ready.remove(&key);
                        }
                    }
                });
            }
        }
        times
    }

    async fn catalogs(
        &self,
        cards: &[FleetDeviceCard],
        id: &VibeIdentity,
        generation: u64,
        route: ControllerRoute,
    ) -> HashMap<String, Catalog> {
        let mut result = HashMap::new();
        let mut queries = tokio::task::JoinSet::new();
        let slots = Arc::new(tokio::sync::Semaphore::new(4));
        for card in cards.iter().filter(|c| c.paired && !c.is_self_host) {
            let key = card.ed25519_pubkey_hex.to_ascii_lowercase();
            let Ok(peer) = hex_decode_32(&key) else {
                continue;
            };
            let cache = self.cache.lock().unwrap();
            if cache.generation != generation {
                return HashMap::new();
            }
            if let Some((_, data)) = cache
                .catalogs
                .get(&key)
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(45))
            {
                result.insert(card.device_id.clone(), data.clone());
                continue;
            }
            let Some(path) = cache
                .ready
                .get(&key)
                .filter(|p| p.matches(&card.endpoint, route))
            else {
                continue;
            };
            let address = path.address();
            let identity = id.clone();
            let gate = slots.clone();
            let device = card.device_id.clone();
            queries.spawn(async move {
                let _permit = gate.acquire().await.ok()?;
                let boot = tokio::time::timeout(
                    Duration::from_millis(800),
                    VibeQuicClient::query_status(address, &identity, peer, route),
                )
                .await
                .ok()?
                .ok()?;
                let data = Catalog::from(boot);
                Some((device, key, data))
            });
        }
        while let Some(reply) = queries.join_next().await {
            if let Ok(Some((device, key, data))) = reply {
                let mut cache = self.cache.lock().unwrap();
                if generation != cache.generation {
                    return HashMap::new();
                }
                cache.catalogs.insert(key, (Instant::now(), data.clone()));
                result.insert(device, data);
            }
        }
        result
    }
}

#[derive(Serialize)]
pub struct WarmReport {
    rtt_ms: HashMap<String, u32>,
    catalogs: HashMap<String, Catalog>,
    nat: Option<NatDiagnosticsReport>,
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn cached_controller_fleet(
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<serde_json::Value, String> {
    // The host service can still be starting. This path never opens its IPC
    // pipe and does not perform device discovery or hostname resolution.
    let cards = state.stage_sup.peers.fleet_for_store(&state.store).await?;
    Ok(serde_json::json!({ "fleet": cards, "p2p_prewarm": state.network.background_checks() }))
}

pub(crate) fn merge_easytier_probed_peers(
    cards: &mut Vec<FleetDeviceCard>,
    et_probe: &serde_json::Value,
    live_lan: &[DiscoveredLanHost],
    local_host_fp: &str,
    controller_fp: &str,
) -> HashMap<String, String> {
    let mut endpoint_to_fp = HashMap::new();
    let Some(et_peers) = et_probe.get("peers").and_then(serde_json::Value::as_array) else {
        return endpoint_to_fp;
    };
    let local_vip = et_probe
        .get("local_virtual_ipv4")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();

    let live_lan_fps: HashSet<String> = live_lan
        .iter()
        .map(|h| h.announcement.ed25519_pubkey_hex.to_ascii_lowercase())
        .collect();
    let live_lan_eps: HashSet<&str> = live_lan.iter().map(|h| h.endpoint.as_str()).collect();

    let mut removed = vec![false; cards.len()];
    let mut fp_index: HashMap<String, usize> = HashMap::with_capacity(cards.len() + et_peers.len());
    let mut unkeyed_ep_index: HashMap<String, Vec<usize>> = HashMap::new();
    let mut any_ep_index: HashMap<String, Vec<usize>> =
        HashMap::with_capacity(cards.len() + et_peers.len());

    for (idx, card) in cards.iter().enumerate() {
        any_ep_index
            .entry(card.endpoint.clone())
            .or_default()
            .push(idx);
        if card.ed25519_pubkey_hex.is_empty() {
            unkeyed_ep_index
                .entry(card.endpoint.clone())
                .or_default()
                .push(idx);
        } else {
            fp_index
                .entry(card.ed25519_pubkey_hex.to_ascii_lowercase())
                .or_insert(idx);
        }
    }

    for p in et_peers {
        if p.get("vsp_reachable").and_then(serde_json::Value::as_bool) != Some(true) {
            continue;
        }
        let Some(ep) = p
            .get("endpoint")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let vip = p
            .get("virtual_ipv4")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim();
        if !local_vip.is_empty()
            && (vip == local_vip || ep.strip_suffix(":47999") == Some(local_vip))
        {
            continue;
        }
        let fp = p
            .get("ed25519_pubkey_hex")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let valid_fp = fp.len() == 64 && fp.chars().all(|c| c.is_ascii_hexdigit());
        if valid_fp
            && ((!local_host_fp.is_empty() && fp.eq_ignore_ascii_case(local_host_fp))
                || (!controller_fp.is_empty() && fp.eq_ignore_ascii_case(controller_fp)))
        {
            continue;
        }
        if valid_fp {
            endpoint_to_fp.insert(ep.to_string(), fp.clone());
        }

        let hostname = p
            .get("hostname")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(ep);
        let rtt_ms = p
            .get("rtt_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        let et_badge = match p.get("route_kind").and_then(serde_json::Value::as_str) {
            Some("Direct") => FleetRouteBadge::P2pHolePunched,
            Some("Relay") => FleetRouteBadge::RelayPendingAuth,
            Some(_) => FleetRouteBadge::MeshPending,
            None if p["link_kind"] == "PunchedP2p" => FleetRouteBadge::P2pHolePunched,
            None if p["link_kind"] == "MeteredRelay" => FleetRouteBadge::RelayPendingAuth,
            None => FleetRouteBadge::MeshPending,
        };

        let existing_idx = if valid_fp {
            fp_index
                .get(&fp)
                .copied()
                .filter(|&i| !removed[i])
                .or_else(|| {
                    let indices = unkeyed_ep_index.get_mut(ep)?;
                    indices.retain(|&i| {
                        !removed[i]
                            && cards[i].ed25519_pubkey_hex.is_empty()
                            && cards[i].endpoint == ep
                    });
                    indices.first().copied()
                })
        } else {
            any_ep_index.get_mut(ep).and_then(|indices| {
                indices.retain(|&i| !removed[i] && cards[i].endpoint == ep);
                indices.iter().copied().min()
            })
        };

        if let Some(idx) = existing_idx {
            let is_live_on_lan = if valid_fp {
                live_lan_fps.contains(&fp)
            } else {
                live_lan_eps.contains(cards[idx].endpoint.as_str())
            };
            if valid_fp && cards[idx].ed25519_pubkey_hex.is_empty() {
                cards[idx].ed25519_pubkey_hex = fp.clone();
                cards[idx].paired = false;
                cards[idx].connectable = false;
                fp_index.entry(fp.clone()).or_insert(idx);
            }
            if is_live_on_lan {
                cards[idx].route_badge = FleetRouteBadge::LanDirect;
            } else {
                // An unnamed entry stores its endpoint. Localized text never identifies a device.
                let unnamed = cards[idx].display_name == cards[idx].endpoint;
                let endpoint_changed = cards[idx].endpoint != ep;
                cards[idx].endpoint = ep.to_string();
                if endpoint_changed {
                    let bucket = any_ep_index.entry(ep.to_string()).or_default();
                    if !bucket.contains(&idx) {
                        bucket.push(idx);
                    }
                }
                if rtt_ms > 0 {
                    cards[idx].rtt_ms = rtt_ms;
                }
                if unnamed {
                    cards[idx].display_name = hostname.to_string();
                }
                cards[idx].route_badge = et_badge;
                cards[idx].connectable = cards[idx].paired;
            }
            if valid_fp {
                let keep_id = cards[idx].device_id.clone();
                if let Some(indices) = unkeyed_ep_index.get_mut(ep) {
                    indices.retain(|&j| {
                        if removed[j]
                            || !cards[j].ed25519_pubkey_hex.is_empty()
                            || cards[j].endpoint != ep
                        {
                            return false;
                        }
                        if cards[j].device_id != keep_id {
                            removed[j] = true;
                            return false;
                        }
                        true
                    });
                }
            }
        } else {
            let dev_id = if valid_fp {
                format!("et-{}", &fp[..12])
            } else {
                format!("et-{}", ep.replace([':', '.'], "-"))
            };
            let new_idx = cards.len();
            if valid_fp {
                fp_index.entry(fp.clone()).or_insert(new_idx);
            } else {
                unkeyed_ep_index
                    .entry(ep.to_string())
                    .or_default()
                    .push(new_idx);
            }
            any_ep_index
                .entry(ep.to_string())
                .or_default()
                .push(new_idx);
            removed.push(false);
            cards.push(FleetDeviceCard {
                device_id: dev_id,
                display_name: hostname.to_string(),
                os_family: "unknown".into(),
                endpoint: ep.to_string(),
                ed25519_pubkey_hex: if valid_fp { fp } else { String::new() },
                route_badge: et_badge,
                rtt_ms,
                gpu_encoder: crate::ui_language::mesh().into(),
                max_resolution: "3840x2160".into(),
                max_fps: 120,
                hdr10_capable: false,
                paired: false,
                is_self_host: false,
                connectable: false,
                apps: vec![RemoteAppTile {
                    app_id: 1,
                    title: crate::ui_language::full_desktop().into(),
                    category: "desktop".into(),
                    supports_hdr10: false,
                    cmd: None,
                }],
            });
        }
    }

    let mut idx = 0usize;
    cards.retain(|_| {
        let keep = !removed[idx];
        idx += 1;
        keep
    });
    endpoint_to_fp
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn refresh_device_apps(
    device_id: String,
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<Catalog, String> {
    let peers = &state.stage_sup.peers;
    let id = state.store.controller_identity();
    let card = peers
        .fleet_for_store(&state.store)
        .await?
        .into_iter()
        .find(|c| c.device_id == device_id && c.paired && !c.is_self_host)
        .ok_or(crate::ui_language::missing_device())?;
    let pin = hex_decode_32(&card.ed25519_pubkey_hex)
        .map_err(|_| crate::ui_language::invalid_identity())?;
    let route = ControllerRoute::current()?;
    let address = crate::controller_net::resolve_endpoint(&card.endpoint).await?;
    let reply = tokio::time::timeout(
        Duration::from_millis(2200),
        VibeQuicClient::query_status(address, id, pin, route),
    )
    .await
    .map_err(|_| crate::ui_language::apps_timeout())??;
    let catalog = Catalog::from(reply);
    peers.cache.lock().unwrap().catalogs.insert(
        card.ed25519_pubkey_hex.to_ascii_lowercase(),
        (Instant::now(), catalog.clone()),
    );
    Ok(catalog)
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn refresh_controller_fleet(
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<Vec<FleetDeviceCard>, String> {
    let peers = &state.stage_sup.peers;
    let generation = peers.generation();
    let (_, status, et_probe) = tokio::join!(
        peers.refresh_lan(),
        async {
            if peers.local_public_key().is_empty() {
                Some(
                    state
                        .host_ipc
                        .call_or_shadow("host.get_status", serde_json::json!({}))
                        .await,
                )
            } else {
                None
            }
        },
        state
            .host_ipc
            .call_raw_ipc("host.easytier_probe_peers", serde_json::json!({})),
    );
    if let Some(host_st) = status
        && let Some(key) = host_st["host_ed25519_pubkey_hex"]
            .as_str()
            .filter(|s| !s.is_empty())
        && peers.local_public_key().is_empty()
    {
        peers.note_host(key, host_st["quic_bound_port"].as_u64().unwrap_or(0) as u16);
    }
    if let Ok(probe) = et_probe {
        peers.note_easytier_probe(generation, probe);
    }
    peers.fleet_for_store(&state.store).await
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn prewarm_controller_peers(
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<WarmReport, String> {
    let peers = &state.stage_sup.peers;
    let _gate = peers.checking.lock().await;
    if !state.network.background_checks() {
        return Ok(WarmReport {
            rtt_ms: HashMap::new(),
            catalogs: HashMap::new(),
            nat: None,
        });
    }
    let generation = peers.generation();
    let route = ControllerRoute::current()?;
    let identity = state.store.controller_identity();
    let fleet = peers.fleet_for_store(&state.store).await?;
    let cached = state
        .cached_nat
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(45))
        .map(|(_, report)| report.clone());
    // Populate routes as peers reply. The stage does not wait on the WAN
    // classification or on any unresponsive saved device.
    let ((rtt_ms, catalogs), nat) = tokio::join!(
        async {
            let times = peers
                .prepare(fleet.clone(), identity, generation, route)
                .await;
            let catalogs = peers.catalogs(&fleet, identity, generation, route).await;
            (times, catalogs)
        },
        async {
            if cached.is_some() || route != ControllerRoute::System {
                return cached;
            }
            let report = crate::controller_net::probe_live_nat_diagnostics("").await;
            peers.remember_nat(generation, &state.cached_nat, &report);
            Some(report)
        }
    );
    Ok(WarmReport {
        rtt_ms,
        catalogs,
        nat,
    })
}

#[cfg(test)]
#[path = "peer_cache_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "peer_cache_fleet_tests.rs"]
mod fleet_tests;
