//! VSP/1 controller network operations.
//! - Live UDP LAN Beacon Discovery (`vibe_quic_core::lan_discovery::discover_lan_hosts`) + Bootstrap Sync;
//! - Clean-room Multi-STUN NAT Tier & Stride Prober (`nat_classify::classify_nat_samples`);
//! - Real Multi-Sample Node RTT / Jitter / Loss Prober (`probe_stun_binding_sync_with_token`);
//! - Live CPace PAKE & `vsp://pair` Enrollment Pairing (`VibeQuicClient::pair_with_*`);
//! - Authenticated `VibeQuicClient` UTF-8 IME, Bidirectional Clipboard, and Chunked File Upload (`vsp.file.v1`);
//! - Native OS Folder & Multi-File Picker Dialogs.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::Path;
#[cfg(not(test))]
use std::path::PathBuf;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use network_interface::{NetworkInterface, NetworkInterfaceConfig};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vibe_quic_core::channels::{
    ImeTextMessage, VSP_IME_ACTION_COMMIT_UTF8,
};
use vibe_quic_core::crypto_pair::{VibeIdentity, hex_decode_32, hex_encode};
use vibe_quic_core::endpoint::VibeQuicClient;
use vibe_quic_core::file_transfer::upload_local_path_resumable;
use vibe_quic_core::lan_discovery::DiscoveredLanHost;
use vibe_quic_core::nat_classify::{NatMappingBehavior, NatStunSample, classify_nat_samples};
use vibe_quic_core::net_policy::VspTraversalPolicy;
use vibe_quic_core::phys_dns::resolve_first_endpoint_addr;
use vibe_quic_core::stun_mux::{
    PrflxProbePayload, encode_vsp_zero_amp_stun_request_stack, parse_stun_binding_response,
};

use crate::fleet_discovery::{
    FleetDeviceCard, FleetRouteBadge, NatDiagnosticsReport, RemoteAppTile, fold_self_host_in_fleet,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickedFileEntry {
    pub path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub size_label: String,
}

pub fn format_byte_size_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", (bytes as f64) / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", (bytes as f64) / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", (bytes as f64) / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn local_machine_ips() -> Option<HashSet<IpAddr>> {
    NetworkInterface::show().ok().map(|ifaces| {
        ifaces
            .into_iter()
            .flat_map(|iface| iface.addr.into_iter().map(|addr| addr.ip()))
            .collect()
    })
}

fn is_ip_owned_by_local_machine_with_ips(ip: IpAddr, local_ips: Option<&HashSet<IpAddr>>) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    match local_ips {
        Some(ips) => ips.contains(&ip),
        None => UdpSocket::bind((ip, 0)).is_ok(),
    }
}

fn is_socket_addr_owned_by_local_machine(
    addr: SocketAddr,
    local_quic_port: u16,
    local_ips: Option<&HashSet<IpAddr>>,
) -> bool {
    let port_matches = if local_quic_port != 0 {
        addr.port() == local_quic_port || addr.port() == 47999
    } else {
        addr.port() == 47999
    };
    port_matches && is_ip_owned_by_local_machine_with_ips(addr.ip(), local_ips)
}

/// Atomically verifies via the OS kernel whether `ip` belongs to ANY local interface on this machine
/// (including loopback, Wi-Fi, Ethernet, WSL/Hyper-V, EasyTier, or Clash/Mihomo `198.18.0.1` TUN).
pub fn is_ip_owned_by_local_machine(ip: IpAddr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    let local_ips = local_machine_ips();
    is_ip_owned_by_local_machine_with_ips(ip, local_ips.as_ref())
}

pub fn is_endpoint_owned_by_local_machine(endpoint: &str, local_quic_port: u16) -> bool {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(addr) = resolve_first_endpoint_addr(trimmed) else {
        return false;
    };
    let port_matches = if local_quic_port != 0 {
        addr.port() == local_quic_port || addr.port() == 47999
    } else {
        addr.port() == 47999
    };
    port_matches && is_ip_owned_by_local_machine(addr.ip())
}

#[cfg(test)]
std::thread_local! {
    static PERSISTED_HOST_KEY_FALLBACK_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_persisted_local_host_pubkey_fallback_calls() {
    PERSISTED_HOST_KEY_FALLBACK_CALLS.with(|c| c.set(0));
}

#[cfg(test)]
pub(crate) fn persisted_local_host_pubkey_fallback_calls() -> usize {
    PERSISTED_HOST_KEY_FALLBACK_CALLS.with(|c| c.get())
}

pub(crate) fn read_persisted_local_host_pubkey_fallback() -> String {
    #[cfg(test)]
    {
        PERSISTED_HOST_KEY_FALLBACK_CALLS.with(|c| c.set(c.get() + 1));
        return String::new();
    }
    #[cfg(not(test))]
    load_local_host_pubkey()
}

#[cfg(not(test))]
fn load_local_host_pubkey() -> String {
    let candidates: Vec<PathBuf> = if cfg!(windows) {
        let mut v = Vec::new();
        if let Some(pd) = std::env::var_os("PROGRAMDATA") {
            v.push(PathBuf::from(pd).join("VVRemote").join("host_daemon_state.json"));
        } else {
            v.push(PathBuf::from(r"C:\ProgramData\VVRemote\host_daemon_state.json"));
        }
        if let Some(ad) = std::env::var_os("APPDATA") {
            v.push(PathBuf::from(ad).join("VVRemote").join("host_daemon_state.json"));
        }
        v
    } else if cfg!(target_os = "macos") {
        vec![crate::local_store::default_os_app_config_dir().join("host_daemon_state.json")]
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(|p| PathBuf::from(p).join("vvremote").join("host_daemon_state.json"))
            .or_else(|| {
                std::env::var_os("HOME").map(|h| {
                    PathBuf::from(h)
                        .join(".config")
                        .join("vvremote")
                        .join("host_daemon_state.json")
                })
            })
            .into_iter()
            .collect()
    };
    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else { continue };
        if let Some(fp) = val
            .get("host_ed25519_pubkey_hex")
            .and_then(Value::as_str)
            .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
        {
            return fp.to_ascii_lowercase();
        }
    }
    String::new()
}

pub(crate) fn resolve_effective_local_host_fp(local_host_ed25519_hex: &str) -> String {
    let trimmed = local_host_ed25519_hex.trim();
    if trimmed.len() == 64 {
        trimmed.to_ascii_lowercase()
    } else {
        read_persisted_local_host_pubkey_fallback()
    }
}

pub fn assemble_fleet(
    local_host_ed25519_hex: &str,
    local_quic_port: u16,
    saved_hosts: &[FleetDeviceCard],
    controller_identity: &VibeIdentity,
    lan_found: Vec<DiscoveredLanHost>,
) -> Vec<FleetDeviceCard> {
    let effective_local_fp = resolve_effective_local_host_fp(local_host_ed25519_hex);
    assemble_fleet_with_resolved_local_fp(
        &effective_local_fp,
        local_quic_port,
        saved_hosts,
        controller_identity,
        lan_found,
    )
}

pub(crate) fn assemble_fleet_with_resolved_local_fp(
    effective_local_fp: &str,
    local_quic_port: u16,
    saved_hosts: &[FleetDeviceCard],
    controller_identity: &VibeIdentity,
    lan_found: Vec<DiscoveredLanHost>,
) -> Vec<FleetDeviceCard> {
    let ctrl_fp = hex_encode(&controller_identity.ed25519_pubkey);
    let local_ips = local_machine_ips();

    let is_self_target = |fp: &str, endpoint: &str| -> bool {
        (!effective_local_fp.is_empty() && fp.eq_ignore_ascii_case(effective_local_fp))
            || (!fp.is_empty() && fp.eq_ignore_ascii_case(&ctrl_fp))
            || endpoint.parse::<SocketAddr>().is_ok_and(|addr| {
                is_socket_addr_owned_by_local_machine(addr, local_quic_port, local_ips.as_ref())
            })
    };

    let mut merged: Vec<FleetDeviceCard> = saved_hosts
        .iter()
        .filter(|c| !c.is_self_host && !is_self_target(&c.ed25519_pubkey_hex, &c.endpoint))
        .cloned()
        .collect();

    let mut fp_index: HashMap<String, usize> = HashMap::with_capacity(merged.len() + lan_found.len());
    let mut unkeyed_ep_index: HashMap<String, VecDeque<usize>> = HashMap::new();
    for (idx, card) in merged.iter().enumerate() {
        if card.ed25519_pubkey_hex.is_empty() {
            unkeyed_ep_index
                .entry(card.endpoint.clone())
                .or_default()
                .push_back(idx);
        } else {
            fp_index
                .entry(card.ed25519_pubkey_hex.to_ascii_lowercase())
                .or_insert(idx);
        }
    }

    for hit in lan_found {
        let fp = hit.announcement.ed25519_pubkey_hex.to_ascii_lowercase();
        // Never list this local machine itself inside the Remote Control device fleet.
        if fp.len() != 64 || !fp.bytes().all(|c| c.is_ascii_hexdigit()) || is_self_target(&fp, &hit.endpoint) {
            continue;
        }
        let existing_idx = fp_index.get(&fp).copied().or_else(|| {
            let queue = unkeyed_ep_index.get_mut(&hit.endpoint)?;
            let idx = queue.pop_front()?;
            if queue.is_empty() {
                unkeyed_ep_index.remove(&hit.endpoint);
            }
            Some(idx)
        });
        if let Some(idx) = existing_idx {
            merged[idx].endpoint = hit.endpoint;
            merged[idx].rtt_ms = hit.rtt_ms;
            merged[idx].display_name = hit.announcement.host_name;
            merged[idx].os_family = hit.announcement.os_family;
            merged[idx].gpu_encoder = hit.announcement.gpu_encoder;
            merged[idx].max_resolution = hit.announcement.max_resolution;
            merged[idx].max_fps = hit.announcement.max_fps;
            merged[idx].hdr10_capable = hit.announcement.hdr10_capable;
            if merged[idx].ed25519_pubkey_hex.is_empty() {
                fp_index.entry(fp.clone()).or_insert(idx);
                merged[idx].ed25519_pubkey_hex = fp;
                merged[idx].paired = false;
                merged[idx].connectable = false;
            }
            merged[idx].route_badge = FleetRouteBadge::LanDirect;
        } else {
            let new_idx = merged.len();
            fp_index.entry(fp.clone()).or_insert(new_idx);
            merged.push(FleetDeviceCard {
                device_id: format!("lan-{}", &fp[..12]),
                display_name: hit.announcement.host_name,
                os_family: hit.announcement.os_family,
                endpoint: hit.endpoint,
                ed25519_pubkey_hex: fp,
                route_badge: FleetRouteBadge::LanDirect,
                rtt_ms: hit.rtt_ms,
                gpu_encoder: hit.announcement.gpu_encoder,
                max_resolution: hit.announcement.max_resolution,
                max_fps: hit.announcement.max_fps,
                hdr10_capable: hit.announcement.hdr10_capable,
                paired: false,
                is_self_host: false,
                connectable: false,
                apps: vec![RemoteAppTile {
                    app_id: 1,
                    title: crate::ui_language::full_desktop().into(),
                    category: "desktop".into(),
                    supports_hdr10: hit.announcement.hdr10_capable,
                    cmd: None,
                }],
            });
        }
    }

    let mut folded = fold_self_host_in_fleet(merged, effective_local_fp);
    folded.retain(|c| !c.is_self_host);
    use vibe_quic_core::controller_route::ControllerRoute;
    if let Ok(proxy @ ControllerRoute::Socks5 { .. }) = ControllerRoute::current() {
        for card in &mut folded {
            // Preserve the LAN address even when a user explicitly sends it
            // through the proxy. Never resolve hostnames on the UI path.
            let effective = card.endpoint.parse().map_or(proxy, |addr| proxy.for_peer(addr));
            if card.paired && matches!(effective, ControllerRoute::Socks5 { .. }) {
                card.route_badge = FleetRouteBadge::Socks5;
                card.rtt_ms = 0;
            }
        }
    }
    folded
}

fn detect_ipv6_global_connectivity() -> bool {
    let Ok(sock) = UdpSocket::bind("[::]:0") else {
        return false;
    };
    if sock.connect("[2606:4700:4700::1111]:53").is_err() {
        return false;
    }
    sock.local_addr()
        .map(|a| !a.ip().is_loopback() && !a.ip().is_unspecified())
        .unwrap_or(false)
}

pub async fn probe_live_nat_diagnostics(mapped_wan_endpoint: &str) -> NatDiagnosticsReport {
    let wan_copy = mapped_wan_endpoint.to_string();
    tokio::task::spawn_blocking(move || {
        let ipv6_ok = detect_ipv6_global_connectivity();
        let stun_hosts = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];
        let mut samples = Vec::new();
        let mut observed_wan = String::new();

        let bind_addr = vibe_quic_core::lan_discovery::detect_primary_lan_ipv4()
            .map(|ip| SocketAddr::from((ip, 0)))
            .unwrap_or_else(|| "0.0.0.0:0".parse().unwrap());
        if let Ok(sock) = UdpSocket::bind(bind_addr) {
            let _ = sock.set_read_timeout(Some(Duration::from_millis(280)));
            let local_sa = sock
                .local_addr()
                .unwrap_or_else(|_| "0.0.0.0:0".parse().unwrap());
            for (idx, host) in stun_hosts.iter().enumerate() {
                let resolved_addrs: Vec<SocketAddr> =
                    vibe_quic_core::phys_net::resolve_host_bypassing_fake_ip(host, None)
                        .unwrap_or_else(|_| {
                            host.to_socket_addrs()
                                .map(|it| it.collect())
                                .unwrap_or_default()
                        });
                let Some(server_sa) = resolved_addrs.into_iter().find(|a| match a.ip() {
                    IpAddr::V4(v4) => {
                        let o = v4.octets();
                        // Never send binary STUN UDP frames into Clash/Mihomo Fake-IP (`198.18.0.0/15`) or loopback!
                        !v4.is_loopback()
                            && !v4.is_private()
                            && !(o[0] == 198 && (o[1] == 18 || o[1] == 19))
                            && !(o[0] == 100 && (64..=127).contains(&o[1]))
                    }
                    IpAddr::V6(_) => false,
                }) else {
                    continue;
                };
                let mut tx_id = [0u8; 12];
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                tx_id[..8].copy_from_slice(&(nanos as u64).to_le_bytes());
                tx_id[8..12].copy_from_slice(&(idx as u32 + 1).to_le_bytes());

                let mut req = [0u8; VspTraversalPolicy::STUN_MAX_PRFLX_RESPONSE_BYTES];
                let req_len = encode_vsp_zero_amp_stun_request_stack(
                    &tx_id,
                    PrflxProbePayload {
                        punch_token: 0,
                        role: 0,
                        flags: 1,
                        wave_seq: idx as u16,
                    },
                    &mut req,
                );
                if sock.send_to(&req[..req_len], server_sa).is_ok() {
                    let mut rbuf = [0u8; 256];
                    if let Ok((n, from)) = sock.recv_from(&mut rbuf)
                        && from.ip() == server_sa.ip()
                        && let Some((mapped, _)) = parse_stun_binding_response(&rbuf[..n], &tx_id)
                    {
                        if observed_wan.is_empty() {
                            observed_wan = mapped.to_string();
                        }
                        samples.push(NatStunSample {
                            probe_idx: idx as u16,
                            local_addr: local_sa,
                            server_addr: server_sa,
                            mapped_addr: mapped,
                        });
                    }
                }
            }
        }

        let behavior = classify_nat_samples(&samples);
        let upnp_pcp_status = if !wan_copy.is_empty() {
            crate::ui_language::gateway_endpoint(&wan_copy)
        } else if !observed_wan.is_empty() {
            crate::ui_language::stun_endpoint(&observed_wan)
        } else {
            crate::ui_language::no_mapping().to_string()
        };

        nat_diagnostics_from_behavior(behavior, upnp_pcp_status, ipv6_ok)
    })
    .await
    .unwrap_or_else(|_| NatDiagnosticsReport {
        nat_tier_code: 6,
        nat_tier_label: crate::ui_language::nat_failed().into(),
        detected_port_stride: 0,
        punch_strategy: crate::ui_language::lan().into(),
        upnp_pcp_status: crate::ui_language::unknown().into(),
        ipv6_global_available: false,
        fallback_recommended: false,
        recommended_transport_mode: None,
    })
}

pub fn nat_diagnostics_from_behavior(
    behavior: NatMappingBehavior,
    upnp_pcp_status: String,
    ipv6_global_available: bool,
) -> NatDiagnosticsReport {
    let (tier_code, tier_label, stride, strategy, fallback_recommended, recommended_transport_mode) =
        match behavior {
            NatMappingBehavior::OpenInternet => (
                1,
                crate::ui_language::open_nat().to_string(),
                0i16,
                crate::ui_language::open_direct().to_string(),
                false,
                None,
            ),
            NatMappingBehavior::EndpointIndependentCone => (
                2,
                crate::ui_language::cone_nat().to_string(),
                0i16,
                crate::ui_language::cone_direct().to_string(),
                false,
                None,
            ),
            NatMappingBehavior::SymmetricLinearInc { stride } => (
                3,
                crate::ui_language::increment_nat(&stride),
                stride as i16,
                crate::ui_language::increment_hint(&stride),
                false,
                None,
            ),
            NatMappingBehavior::SymmetricLinearDec { stride } => (
                4,
                crate::ui_language::decrement_nat(&stride),
                -(stride as i16),
                crate::ui_language::decrement_hint(&stride),
                false,
                None,
            ),
            NatMappingBehavior::SymmetricRandom => (
                5,
                crate::ui_language::random_nat().to_string(),
                0i16,
                crate::ui_language::random_hint().to_string(),
                false,
                None,
            ),
            NatMappingBehavior::UdpBlocked => (
                6,
                crate::ui_language::stun_timeout().to_string(),
                0i16,
                crate::ui_language::lan_available().to_string(),
                true,
                Some("tcp_ws_only".to_string()),
            ),
        };

    NatDiagnosticsReport {
        nat_tier_code: tier_code,
        nat_tier_label: tier_label,
        detected_port_stride: stride,
        punch_strategy: strategy,
        upnp_pcp_status,
        ipv6_global_available,
        fallback_recommended,
        recommended_transport_mode,
    }
}

pub use crate::controller_probe::probe_fleet_nodes_live;

/// Preserve the core's physical-network DNS policy. Numeric endpoints never
/// reach the blocking pool. A slow resolver cannot starve the async workers.
pub(crate) async fn resolve_endpoint(endpoint: &str) -> Result<SocketAddr, String> {
    if let Ok(addr) = endpoint.trim().parse() {
        return Ok(addr);
    }
    static DNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = DNS.acquire().await.map_err(|e| e.to_string())?;
    let endpoint = endpoint.to_string();
    tokio::task::spawn_blocking(move || {
        let _guard = permit;
        resolve_first_endpoint_addr(&endpoint)
    }).await.map_err(|e| e.to_string())?
}

pub async fn pair_with_remote_vsp_host(
    endpoint_or_uri: &str,
    pin_or_uri: &str,
    controller_identity: &VibeIdentity,
    device_uuid: &str,
    device_name: &str,
) -> Result<FleetDeviceCard, crate::ui_error::UiErrorPayload> {
    use crate::ui_error::{UiErrorPayload, map_pair_error};

    let ep_trim = endpoint_or_uri.trim();
    let pin_trim = pin_or_uri.trim();

    let (server_pk, resolved_endpoint, addr) = if pin_trim.starts_with("vsp://") || ep_trim.starts_with("vsp://") {
        let uri = if pin_trim.starts_with("vsp://") {
            pin_trim
        } else {
            ep_trim
        };
        let parsed = vibe_quic_core::pake_pair::EnrollmentUri::parse(uri)
            .map_err(map_pair_error)?;
        // Resolve once outside the async worker. Keep the original host name
        // on the card and carry the authenticated path into bootstrap.
        // The invitation and any nested host value may contain secrets.
        let addr = resolve_endpoint(&parsed.host_addr).await
            .map_err(|_| UiErrorPayload::new("pair.invalidAddress"))?;
        let mut numeric = url::Url::parse("vsp://pair")
            .map_err(|e| map_pair_error(e.to_string()))?;
        numeric.query_pairs_mut()
            .append_pair("host", &addr.to_string())
            .append_pair("fp", &hex_encode(&parsed.pinned_server_ed25519))
            .append_pair("token", &parsed.secret_token);
        let (pk, connected) = VibeQuicClient::pair_with_enrollment_uri_resolved(
            numeric.as_str(), controller_identity, device_uuid, device_name,
        ).await.map_err(map_pair_error)?;
        (pk, parsed.host_addr, connected)
    } else {
        let digits: String = pin_trim.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() != 6 {
            return Err(UiErrorPayload::new("pair.invalidPinOrKey"));
        }
        let addr = resolve_endpoint(ep_trim).await.map_err(|_| UiErrorPayload::new("pair.invalidAddress"))?;
        let allow_overlay = vibe_quic_core::phys_net::allow_overlay_adapters();
        let overlay_subnets = if allow_overlay { vibe_quic_core::lan_discovery::enumerate_local_overlay_ipv4_subnets() } else { Vec::new() };
        if !vibe_quic_core::pake_pair::is_allowed_short_pin_source(addr, allow_overlay, &overlay_subnets) {
            return Err(UiErrorPayload::new("pair.remoteRequiresKey"));
        }
        let wait_pin = format!("wait:{digits}");
        let pk = VibeQuicClient::pair_with_server(
            addr,
            controller_identity,
            device_uuid,
            device_name,
            &wait_pin,
        )
        .await
        .map_err(map_pair_error)?;
        (pk, ep_trim.to_string(), addr)
    };

    let server_fp = hex_encode(&server_pk);
    let started = Instant::now();
    let client = VibeQuicClient::connect_pinned(addr, controller_identity, server_pk)
        .await
        .map_err(map_pair_error)?;
    let rtt_ms = (started.elapsed().as_millis() as u32).max(1);
    let boot = client.fetch_bootstrap("").await.map_err(map_pair_error)?;
    let _ = client.send_graceful_teardown().await;

    let apps: Vec<RemoteAppTile> = if boot.apps.is_empty() {
        vec![RemoteAppTile {
            app_id: 1,
            title: crate::ui_language::full_desktop().into(),
            category: "desktop".into(),
            supports_hdr10: false,
            cmd: None,
        }]
    } else {
        boot.apps
            .into_iter()
            .map(|a| RemoteAppTile {
                app_id: a.app_id,
                title: a.title,
                category: if a.app_id == 1 {
                    "desktop".into()
                } else {
                    "app".into()
                },
                supports_hdr10: a.hdr_supported,
                cmd: None,
            })
            .collect()
    };

    Ok(FleetDeviceCard {
        device_id: format!("paired-{}", &server_fp[..12]),
        display_name: if boot.host_name.trim().is_empty() {
            format!("VSP Host ({resolved_endpoint})")
        } else {
            boot.host_name
        },
        // The authenticated bootstrap identifies the host but does not carry
        // an OS. The workbench can fill this display hint from discovery.
        os_family: "unknown".into(),
        endpoint: resolved_endpoint,
        ed25519_pubkey_hex: server_fp,
        route_badge: FleetRouteBadge::LanDirect,
        rtt_ms,
        gpu_encoder: crate::ui_language::hardware_encoder().into(),
        max_resolution: "3840x2160".into(),
        max_fps: 120,
        hdr10_capable: apps.iter().any(|a| a.supports_hdr10),
        paired: true,
        is_self_host: false,
        connectable: true,
        apps,
    })
}

async fn connect_authenticated_helper(
    endpoint: &str,
    pinned_ed25519_hex: &str,
    controller_identity: &VibeIdentity,
) -> Result<VibeQuicClient, crate::ui_error::UiErrorPayload> {
    use crate::ui_error::{UiErrorPayload, map_ime_error};

    let pk = hex_decode_32(pinned_ed25519_hex)
        .map_err(|_| UiErrorPayload::new("ime.untrusted"))?;
    let addr = resolve_endpoint(endpoint).await.map_err(|e| {
        UiErrorPayload::with_params_and_detail(
            "ime.resolveFailed",
            vec![endpoint.to_string()],
            e,
        )
    })?;
    tokio::time::timeout(
        Duration::from_millis(2500),
        VibeQuicClient::connect_pinned(addr, controller_identity, pk),
    )
    .await
    .map_err(|_| UiErrorPayload::with_params("ime.timeout", vec![endpoint.to_string()]))?
    .map_err(map_ime_error)
}

pub async fn send_ime_to_remote_host(
    endpoint: &str,
    pinned_ed25519_hex: &str,
    text: &str,
    controller_identity: &VibeIdentity,
) -> Result<usize, crate::ui_error::UiErrorPayload> {
    use crate::ui_error::{UiErrorPayload, map_ime_error};

    if text.is_empty() {
        return Err(UiErrorPayload::new("ime.emptyText"));
    }
    let client = connect_authenticated_helper(endpoint, pinned_ed25519_hex, controller_identity).await?;
    let msg = ImeTextMessage {
        action: VSP_IME_ACTION_COMMIT_UTF8,
        text_utf8: text.to_string(),
        cursor_char_offset: text.chars().count() as i32,
        delete_before_chars: 0,
        track_id: 0,
    };
    client.send_ime_utf8(&msg).await.map_err(map_ime_error)?;
    tokio::time::sleep(Duration::from_millis(40)).await;
    let _ = client.send_graceful_teardown().await;
    Ok(text.len())
}

async fn transfer_clipboard(
    endpoint: &str, pinned: &str, identity: &VibeIdentity, text: Option<&str>,
) -> Result<Option<String>, crate::ui_error::UiErrorPayload> {
    use crate::ui_error::{UiErrorPayload, map_clipboard_error};

    let peer = hex_decode_32(pinned)
        .map_err(|_| UiErrorPayload::new("clipboard.pairFirst"))?;
    let route = vibe_quic_core::controller_route::ControllerRoute::current()
        .map_err(map_clipboard_error)?;
    let addr = resolve_endpoint(endpoint).await
        .map_err(map_clipboard_error)?;
    tokio::time::timeout(Duration::from_secs(7),
        VibeQuicClient::transfer_clipboard_once(addr, identity, peer, route, text))
        .await.map_err(|_| UiErrorPayload::new("clipboard.timeout"))?
        .map_err(|e| UiErrorPayload::with_detail("clipboard.invalid", e))
}

pub async fn push_clipboard_to_remote_host(
    endpoint: &str, pinned_ed25519_hex: &str, text: &str, controller_identity: &VibeIdentity,
) -> Result<(), crate::ui_error::UiErrorPayload> {
    transfer_clipboard(endpoint, pinned_ed25519_hex, controller_identity, Some(text)).await.map(drop)
}

pub async fn pull_clipboard_from_remote_host(
    endpoint: &str, pinned_ed25519_hex: &str, controller_identity: &VibeIdentity,
) -> Result<String, crate::ui_error::UiErrorPayload> {
    transfer_clipboard(endpoint, pinned_ed25519_hex, controller_identity, None).await?
        .ok_or_else(|| crate::ui_error::UiErrorPayload::new("clipboard.empty"))
}

pub async fn upload_file_to_remote_host(
    endpoint: &str,
    pinned_ed25519_hex: &str,
    source_path: &str,
    controller_identity: &VibeIdentity,
    pool: &crate::file_session_pool::FileSessionPool,
) -> Result<Value, crate::ui_error::UiErrorPayload> {
    use crate::file_session_pool::FileSessionError;
    use crate::ui_error::{UiErrorPayload, map_transfer_error};

    let path = Path::new(source_path);
    let meta = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|e| {
            UiErrorPayload::with_params_and_detail(
                "transfer.sourceUnreadable",
                vec![source_path.to_string()],
                e.to_string(),
            )
        })?;
    if meta.file_type().is_symlink() {
        return Err(UiErrorPayload::new("transfer.symlinkUnsupported"));
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(UiErrorPayload::with_params(
            "transfer.notRegularFile",
            vec![source_path.to_string()],
        ));
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("upload")
        .to_string();

    let pk = hex_decode_32(pinned_ed25519_hex)
        .map_err(|_| UiErrorPayload::new("transfer.pairFirst"))?;
    let pooled = pool
        .acquire_session(
            endpoint, pinned_ed25519_hex, pk, controller_identity, Duration::from_millis(3500),
        )
        .await
        .map_err(|err| match err {
            FileSessionError::Pairing => UiErrorPayload::new("transfer.pairFirst"),
            FileSessionError::Resolve(detail) => UiErrorPayload::with_params_and_detail(
                "transfer.resolveFailed", vec![endpoint.to_string()], detail,
            ),
            FileSessionError::Timeout => UiErrorPayload::with_params(
                "transfer.timeout", vec![endpoint.to_string()],
            ),
            FileSessionError::Transport(detail) => map_transfer_error(detail),
        })?;

    let started = Instant::now();
    // Losing the commit acknowledgement does not tell us whether the host
    // already saved the file. Evict a closed session without replaying writes.
    let (total_bytes, file_count, _) = upload_local_path_resumable(
        &pooled.session.connection,
        pooled.session.pacing.clone(),
        path,
        "",
    )
    .await
    .map_err(|err| {
        if pooled.session.connection.close_reason().is_some() {
            pool.evict_if_same(&pooled.key, &pooled.session);
        }
        map_transfer_error(err)
    })?;

    let elapsed_sec = started.elapsed().as_secs_f64().max(0.001);
    let mbps = ((total_bytes as f64) / (1024.0 * 1024.0)) / elapsed_sec;
    let size_label = if meta.is_dir() {
        crate::ui_language::item_count(format_byte_size_label(total_bytes), &file_count)
    } else {
        format_byte_size_label(total_bytes)
    };

    Ok(json!({
        "ok": true,
        "transfer_id": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64,
        "file_name": file_name,
        "bytes_sent": total_bytes,
        "size_label": size_label,
        "throughput_mb_s": (mbps * 10.0).round() / 10.0,
    }))
}

#[cfg(target_os = "linux")]
fn choose_linux_paths(folder: bool, initial_dir: String) -> Vec<String> {
    use gtk::prelude::*;
    use gtk::{FileChooserAction, FileChooserNative, ResponseType};
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    // Tauri owns GTK's main loop. Wait only on the existing blocking worker.
    gtk::glib::idle_add_once(move || {
        let (title, action) = if folder {
            (crate::ui_language::download_dialog(), FileChooserAction::SelectFolder)
        } else {
            (crate::ui_language::upload_dialog(), FileChooserAction::Open)
        };
        let dialog = FileChooserNative::new(Some(title), None::<&gtk::Window>, action, None, None);
        dialog.set_modal(true);
        dialog.set_select_multiple(!folder);
        if !initial_dir.is_empty() {
            dialog.set_current_folder(&initial_dir);
        }
        let files = if dialog.run() == ResponseType::Accept {
            dialog.filenames().into_iter().filter_map(|p| p.into_os_string().into_string().ok()).collect()
        } else {
            Vec::new()
        };
        dialog.destroy();
        let _ = send.send(files);
    });
    recv.recv().unwrap_or_default()
}

pub async fn pick_native_folder_for_transfer() -> Option<PickedFileEntry> {
    let dir = pick_native_directory_dialog(String::new()).await?;
    let name = Path::new(&dir)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&dir)
        .to_string();
    Some(PickedFileEntry {
        path: dir,
        file_name: name,
        size_bytes: 0,
        size_label: crate::ui_language::folder().into(),
    })
}

pub async fn pick_native_directory_dialog(initial_dir: String) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let escaped = initial_dir.replace('\'', "''");
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; \
                 $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
                 $d.Description = $env:VVREMOTE_DIALOG_TITLE; \
                 if ('{escaped}' -ne '' -and (Test-Path '{escaped}')) {{ $d.SelectedPath = '{escaped}' }}; \
                 if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{ \
                   [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
                   Write-Output $d.SelectedPath \
                 }}"
            );
            let out = Command::new("powershell")
                .env("VVREMOTE_DIALOG_TITLE", crate::ui_language::download_dialog())
                .args(["-NoProfile", "-Sta", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()?;
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        #[cfg(target_os = "linux")]
        { choose_linux_paths(true, initial_dir).into_iter().next() }
        #[cfg(target_os = "macos")]
        { crate::macos::pick_paths(true, &initial_dir).into_iter().next() }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let mut cmd = Command::new("zenity");
            cmd.args(["--file-selection", "--directory", "--title", crate::ui_language::download_dialog()]);
            if !initial_dir.trim().is_empty() {
                cmd.arg(format!("--filename={}/", initial_dir.trim()));
            }
            let out = cmd.output().ok()?;
            if !out.status.success() {
                return None;
            }
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        }
    })
    .await
    .ok()
    .flatten()
}

pub async fn pick_native_files_dialog() -> Vec<PickedFileEntry> {
    tokio::task::spawn_blocking(move || {
        let raw_paths: Vec<String> = {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let script = "Add-Type -AssemblyName System.Windows.Forms; \
                    $d = New-Object System.Windows.Forms.OpenFileDialog; \
                    $d.Multiselect = $true; \
                    $d.Title = $env:VVREMOTE_DIALOG_TITLE; \
                    if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { \
                      [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
                      $d.FileNames | ForEach-Object { Write-Output $_ } \
                    }";
                Command::new("powershell")
                    .env("VVREMOTE_DIALOG_TITLE", crate::ui_language::upload_dialog())
                    .args(["-NoProfile", "-Sta", "-Command", script])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output()
                    .ok()
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            }
            #[cfg(target_os = "linux")]
            { choose_linux_paths(false, String::new()) }
            #[cfg(target_os = "macos")]
            { crate::macos::pick_paths(false, "") }
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            {
                Command::new("zenity")
                    .args([
                        "--file-selection",
                        "--multiple",
                        "--separator=\n",
                        "--title", crate::ui_language::upload_dialog(),
                    ])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            }
        };

        raw_paths
            .into_iter()
            .filter_map(|p| {
                let meta = std::fs::metadata(&p).ok()?;
                if !meta.is_file() {
                    return None;
                }
                let name = Path::new(&p)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file.bin")
                    .to_string();
                let sz = meta.len();
                Some(PickedFileEntry {
                    path: p,
                    file_name: name,
                    size_bytes: sz,
                    size_label: format_byte_size_label(sz),
                })
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
#[path = "controller_net_tests.rs"]
mod tests;
