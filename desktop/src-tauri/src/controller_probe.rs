//! Explicit workbench network checks. Each paired device keeps its own
//! sequential samples, regardless of how quickly other devices answer.
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use vibe_quic_core::controller_route::ControllerRoute;
use vibe_quic_core::crypto_pair::{VibeIdentity, hex_decode_32};
use vibe_quic_core::phys_dns::resolve_host_bypassing_fake_ip;
use vibe_quic_core::stun_mux::{
    current_vp01_time_slot, derive_prflx_punch_token, probe_stun_binding_sync_with_token,
};

use crate::fleet_discovery::FleetDeviceCard;

const CONCURRENT_DEVICES: usize = 4;
const SAMPLES: usize = 3;
const SAMPLE_TIMEOUT: Duration = Duration::from_millis(240);
static SLOTS: Semaphore = Semaphore::const_new(CONCURRENT_DEVICES);

fn metrics(card: &FleetDeviceCard, times: &[f64]) -> Value {
    let received = times.len();
    let loss = ((SAMPLES - received) as f64 * 100.0 / SAMPLES as f64).round();
    let rtt = if received == 0 {
        0
    } else {
        ((times.iter().sum::<f64>() / received as f64).round() as u32).max(1)
    };
    let jitter = if received < 2 {
        0.0
    } else {
        let delta: f64 = times.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        (delta / (received - 1) as f64 * 10.0).round() / 10.0
    };
    json!({
        "device_id": card.device_id,
        "display_name": card.display_name,
        "endpoint": card.endpoint,
        "reachable": received > 0,
        "rtt_ms": rtt,
        "jitter_ms": jitter,
        "loss_pct": loss,
    })
}

fn eligible(card: &FleetDeviceCard) -> bool {
    card.paired
        && card.connectable
        && !card.is_self_host
        && card.ed25519_pubkey_hex.len() == 64
        && card
            .ed25519_pubkey_hex
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
}

async fn ordered_checks(
    targets: Vec<FleetDeviceCard>,
    sample: impl Fn(&FleetDeviceCard) -> Vec<f64> + Send + Sync + 'static,
) -> Vec<Value> {
    let sample = Arc::new(sample);
    let mut pending = targets.into_iter().filter(eligible).enumerate();
    let mut tasks = JoinSet::new();
    let mut results = Vec::new();
    loop {
        while tasks.len() < CONCURRENT_DEVICES {
            let Some((index, card)) = pending.next() else {
                break;
            };
            // Bound both the number of queued jobs and active sockets across
            // overlapping UI commands. A cancelled caller cannot drop the
            // permit of a blocking check that is still completing.
            let permit = SLOTS.acquire().await.expect("device check gate");
            let sample = sample.clone();
            tasks.spawn_blocking(move || {
                let _guard = permit;
                (index, metrics(&card, &sample(&card)))
            });
        }
        let Some(result) = tasks.join_next().await else {
            break;
        };
        if let Ok(row) = result {
            results.push(row);
        }
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, row)| row).collect()
}

pub async fn probe_fleet_nodes_live(
    targets: Vec<FleetDeviceCard>,
    controller_identity: VibeIdentity,
    interface_index: Option<u32>,
) -> Vec<Value> {
    let route = interface_index.map_or(ControllerRoute::System, |interface_index| {
        ControllerRoute::Direct { interface_index }
    });
    ordered_checks(targets, move |card| {
        if ControllerRoute::current().ok() != Some(route) {
            return vec![];
        }
        let Some(secret) = hex_decode_32(&card.ed25519_pubkey_hex)
            .ok()
            .and_then(|key| controller_identity.derive_static_pair_punch_secret(&key))
        else {
            return vec![];
        };
        let Some(address) = resolve_host_bypassing_fake_ip(&card.endpoint, interface_index)
            .ok()
            .and_then(|v| v.into_iter().next())
        else {
            return vec![];
        };
        let target = address.to_string();
        let token = derive_prflx_punch_token(&secret, current_vp01_time_slot());
        let mut times = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            if ControllerRoute::current().ok() != Some(route) {
                break;
            }
            if let Ok(reply) =
                probe_stun_binding_sync_with_token(&target, interface_index, token, SAMPLE_TIMEOUT)
            {
                times.push(reply.rtt_us as f64 / 1000.0);
            }
        }
        times
    })
    .await
}

#[cfg(feature = "desktop-shell")]
pub(crate) async fn probe_mesh(
    state: &crate::AppDaemonState,
    device_id: Option<String>,
) -> Result<Value, String> {
    use crate::controller_net::{assemble_fleet, probe_live_nat_diagnostics};
    use std::collections::HashMap;

    let peers = &state.stage_sup.peers;
    let generation = peers.generation();
    let route = ControllerRoute::current()?;
    let iface = match route {
        ControllerRoute::Socks5 { .. } => {
            let note = match route.check().await {
                Ok(()) => crate::ui_language::proxy_accepted().to_owned(),
                Err(err) => err,
            };
            return Ok(json!({"ok": false, "note": note, "probed_count": 0, "nodes": []}));
        }
        ControllerRoute::Direct { interface_index } => {
            route.check().await?;
            Some(interface_index)
        }
        ControllerRoute::System => None,
    };

    let host = state
        .host_ipc
        .call_or_shadow("host.get_status", json!({}))
        .await;
    if generation != peers.generation() || route != ControllerRoute::current()? {
        return Err(crate::ui_language::network_unavailable().into());
    }
    let mapped = host["mapped_wan_endpoint"].as_str().unwrap_or("");
    let local_key = host["host_ed25519_pubkey_hex"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let port = host["quic_bound_port"].as_u64().unwrap_or(0) as u16;
    let store = state.store.clone();
    let (nat, nodes) = tokio::join!(
        async {
            if iface.is_some() {
                return None;
            }
            let report = probe_live_nat_diagnostics(mapped).await;
            peers.remember_nat(generation, &state.cached_nat, &report);
            Some(report)
        },
        async {
            let lan = peers.refresh_lan().await;
            let targets = tokio::task::spawn_blocking(move || {
                assemble_fleet(
                    &local_key,
                    port,
                    &store.saved_hosts(),
                    store.controller_identity(),
                    lan,
                )
                .into_iter()
                .filter(eligible)
                .filter(|c| device_id.as_ref().is_none_or(|id| &c.device_id == id))
                .collect::<Vec<_>>()
            })
            .await
            .map_err(|e| e.to_string())?;
            if generation != peers.generation() {
                return Err(crate::ui_language::network_unavailable().into());
            }
            let keys: HashMap<_, _> = targets
                .iter()
                .map(|c| (c.device_id.clone(), c.ed25519_pubkey_hex.clone()))
                .collect();
            let mut nodes =
                probe_fleet_nodes_live(targets, state.store.controller_identity().clone(), iface)
                    .await;
            if generation == peers.generation()
                && nodes.iter().any(|n| n["reachable"] == false)
                && let Ok(probe) = state
                    .host_ipc
                    .call_raw_ipc("host.easytier_probe_peers", json!({}))
                    .await
                && let Some(answers) = probe["peers"].as_array()
            {
                for node in nodes.iter_mut().filter(|n| n["reachable"] == false) {
                    let Some(key) = node["device_id"].as_str().and_then(|id| keys.get(id)) else {
                        continue;
                    };
                    // A reused virtual address is not evidence of a match.
                    if let Some(hit) = answers.iter().find(|p| {
                        p["vsp_reachable"] == true
                            && p["ed25519_pubkey_hex"]
                                .as_str()
                                .is_some_and(|fp| fp.eq_ignore_ascii_case(key))
                    }) {
                        if let Some(ep) = hit["endpoint"].as_str() {
                            node["endpoint"] = json!(ep);
                        }
                        node["reachable"] = json!(true);
                        node["rtt_ms"] = json!(hit["rtt_ms"].as_u64().unwrap_or(1).max(1));
                        node["loss_pct"] = json!(0.0);
                    }
                }
            }
            Ok::<_, String>(nodes)
        },
    );
    let nodes = nodes?;
    if generation != peers.generation() || route != ControllerRoute::current()? {
        return Err(crate::ui_language::network_unavailable().into());
    }
    Ok(json!({"ok": true, "probed_count": nodes.len(), "nat": nat, "nodes": nodes}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet_discovery::FleetRouteBadge;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    fn card(index: usize) -> FleetDeviceCard {
        FleetDeviceCard {
            device_id: index.to_string(),
            display_name: "offline fixture".into(),
            os_family: "unknown".into(),
            endpoint: "192.0.2.1:47999".into(),
            ed25519_pubkey_hex: "ab".repeat(32),
            route_badge: FleetRouteBadge::LanDirect,
            rtt_ms: 0,
            gpu_encoder: String::new(),
            max_resolution: String::new(),
            max_fps: 60,
            hdr10_capable: false,
            paired: true,
            is_self_host: false,
            connectable: true,
            apps: vec![],
        }
    }

    #[test]
    fn metrics_preserve_sample_order_loss_and_rounding() {
        let row = metrics(&card(0), &[3.5, 1.0, 4.0]);
        assert_eq!(row["rtt_ms"], 3);
        assert_eq!(row["jitter_ms"], 2.8);
        assert_eq!(row["loss_pct"], 0.0);
        let one = metrics(&card(1), &[0.1]);
        assert_eq!(one["rtt_ms"], 1);
        assert_eq!(one["loss_pct"], 67.0);
        assert_eq!(one["jitter_ms"], 0.0);
        let missed = metrics(&card(2), &[]);
        assert_eq!(missed["reachable"], false);
        assert_eq!(missed["loss_pct"], 100.0);
    }

    #[tokio::test]
    async fn independent_devices_overlap_with_a_bound_and_keep_fleet_order() {
        // Never open a socket. Hold the first wave until all four workers
        // have started, so a serial implementation cannot satisfy this test.
        let mut cards = (0..12).map(card).collect::<Vec<_>>();
        cards[8].paired = false;
        cards[9].is_self_host = true;
        cards[10].connectable = false;
        cards[11].ed25519_pubkey_hex.clear();

        let (arrive, mut started) = tokio::sync::mpsc::unbounded_channel();
        let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let wait = gate.clone();
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let max = peak.clone();
        let run = tokio::spawn(ordered_checks(cards, move |card| {
            max.fetch_max(live.fetch_add(1, SeqCst) + 1, SeqCst);
            arrive.send(card.device_id.clone()).unwrap();
            let (lock, signal) = &*wait;
            let (_open, timeout) = signal
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(5), |open| !*open)
                .unwrap();
            assert!(!timeout.timed_out());
            live.fetch_sub(1, SeqCst);
            vec![1.0]
        }));
        for _ in 0..CONCURRENT_DEVICES {
            tokio::time::timeout(Duration::from_secs(3), started.recv())
                .await
                .unwrap()
                .unwrap();
        }
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        let rows = run.await.unwrap();
        assert_eq!(peak.load(SeqCst), CONCURRENT_DEVICES);
        assert_eq!(rows.len(), 8);
        for (index, row) in rows.iter().enumerate() {
            assert_eq!(row["device_id"].as_str(), Some(index.to_string().as_str()));
        }
    }
}
