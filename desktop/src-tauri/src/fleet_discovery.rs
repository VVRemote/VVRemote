//! Controller fleet discovery, self-Ed25519 anti-loopback folding (`§5.4`), custom host registry,
//! RFC-compliant 102-byte Wake-on-LAN UDP magic packet broadcaster, and EasyTier Route A+ 8-scheme
//! bootstrap URI normalizer (`§4.1`).

use std::net::{IpAddr, UdpSocket};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::ssot_constants::{
    DEFAULT_EASYTIER_LISTENER_PORT, DEFAULT_VSP_QUIC_PORT, SUPPORTED_EASYTIER_PIPE_SCHEMES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FleetRouteBadge {
    LanDirect,
    P2pHolePunched,
    MeshPending,
    Socks5,
    RelayPendingAuth,
    SelfLocalHost,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteAppTile {
    pub app_id: u32,
    pub title: String,
    pub category: String,
    pub supports_hdr10: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetDeviceCard {
    pub device_id: String,
    pub display_name: String,
    pub os_family: String,
    pub endpoint: String,
    pub ed25519_pubkey_hex: String,
    pub route_badge: FleetRouteBadge,
    pub rtt_ms: u32,
    pub gpu_encoder: String,
    pub max_resolution: String,
    pub max_fps: u32,
    pub hdr10_capable: bool,
    pub paired: bool,
    /// §5.4 When `true`, `ed25519_pubkey_hex` matches this machine's local `Vibepollo` service:
    /// UI folds/disables the remote connect button and routes clicks to the `本机被控` tab instead!
    pub is_self_host: bool,
    pub connectable: bool,
    pub apps: Vec<RemoteAppTile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EasyTierUriValidationReport {
    pub valid_uris: Vec<String>,
    pub stripped_loopback_or_synthetic: Vec<String>,
    pub rejected_entries: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NatDiagnosticsReport {
    pub nat_tier_code: u8,
    pub nat_tier_label: String,
    pub detected_port_stride: i16,
    pub punch_strategy: String,
    pub upnp_pcp_status: String,
    pub ipv6_global_available: bool,
    #[serde(default)]
    pub fallback_recommended: bool,
    #[serde(default)]
    pub recommended_transport_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WakeOnLanDispatchResult {
    pub ok: bool,
    pub normalized_mac: String,
    pub bytes_sent: usize,
    pub broadcast_target: String,
    pub message: String,
}

/// Parses a `AA:BB:CC:DD:EE:FF` or `AA-BB-CC-DD-EE-FF` MAC address into 6 raw octets.
pub fn parse_mac_address_6(raw_mac: &str) -> Result<[u8; 6], String> {
    let cleaned: Vec<&str> = raw_mac
        .trim()
        .split([':', '-'])
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.len() != 6 {
        return Err(crate::ui_language::bad_mac(&raw_mac));
    }
    let mut mac = [0u8; 6];
    for (idx, part) in cleaned.iter().enumerate() {
        if part.len() != 2 {
            return Err(crate::ui_language::bad_segment(&part));
        }
        mac[idx] = u8::from_str_radix(part, 16)
            .map_err(|_| crate::ui_language::bad_hex(&part))?;
    }
    Ok(mac)
}

/// Builds a canonical 102-byte IEEE Wake-on-LAN magic packet (`6x 0xFF` + `16x 6-byte MAC`).
pub fn build_wake_on_lan_magic_packet(raw_mac: &str) -> Result<([u8; 102], String), String> {
    let mac = parse_mac_address_6(raw_mac)?;
    let mut pkt = [0xFFu8; 102];
    for rep in 0..16 {
        let start = 6 + rep * 6;
        pkt[start..start + 6].copy_from_slice(&mac);
    }
    let normalized = format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    );
    Ok((pkt, normalized))
}

/// Broadcasts a real 102-byte UDP Wake-on-LAN magic packet over `255.255.255.255:<port>`.
pub fn broadcast_wake_on_lan_magic_packet(raw_mac: &str, udp_port: u16) -> WakeOnLanDispatchResult {
    let port = if udp_port == 0 { 9 } else { udp_port };
    let target = format!("255.255.255.255:{port}");
    let (packet, normalized_mac) = match build_wake_on_lan_magic_packet(raw_mac) {
        Ok(v) => v,
        Err(err) => {
            return WakeOnLanDispatchResult {
                ok: false,
                normalized_mac: String::new(),
                bytes_sent: 0,
                broadcast_target: target,
                message: err,
            };
        }
    };
    let sock = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(e) => {
            return WakeOnLanDispatchResult {
                ok: false,
                normalized_mac,
                bytes_sent: 0,
                broadcast_target: target,
                message: crate::ui_language::wol_socket(&e),
            };
        }
    };
    let _ = sock.set_broadcast(true);
    match sock.send_to(&packet, &target) {
        Ok(sent) => WakeOnLanDispatchResult {
            ok: true,
            message: crate::ui_language::wol_sent(&normalized_mac),
            normalized_mac,
            bytes_sent: sent,
            broadcast_target: target,
        },
        Err(e) => WakeOnLanDispatchResult {
            ok: false,
            message: crate::ui_language::wol_failed(&normalized_mac, &e),
            normalized_mac,
            bytes_sent: 0,
            broadcast_target: target,
        },
    }
}

/// Applies `§5.4` UI-layer anti-self-loopback folding across discovered LAN mDNS & EasyTier peers.
pub fn fold_self_host_in_fleet(
    raw_candidates: Vec<FleetDeviceCard>,
    local_host_ed25519_hex: &str,
) -> Vec<FleetDeviceCard> {
    let normalized_self = local_host_ed25519_hex.trim().to_ascii_lowercase();
    raw_candidates
        .into_iter()
        .map(|mut card| {
            let is_self = !normalized_self.is_empty()
                && card.ed25519_pubkey_hex.trim().eq_ignore_ascii_case(&normalized_self);
            if is_self {
                card.is_self_host = true;
                card.connectable = false;
                card.route_badge = FleetRouteBadge::SelfLocalHost;
            } else {
                card.is_self_host = false;
                card.connectable = card.paired;
            }
            card
        })
        .collect()
}

fn is_forbidden_loopback_or_synthetic_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback() || v4.is_unspecified() || (o[0] == 198 && o[1] == 19 && o[2] == 254)
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unspecified() {
                return true;
            }
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_loopback_or_synthetic_ip(IpAddr::V4(mapped));
            }
            let segs = v6.segments();
            let is_nat64_loop = segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2..6] == [0, 0, 0, 0]
                && (segs[6] >> 8) == 127;
            let is_synthetic_ula =
                segs[0] == 0xfd56 && segs[1] == 0x5350 && segs[2] == 0x0100;
            is_nat64_loop || is_synthetic_ula
        }
    }
}

/// Validates and normalizes comma/newline-separated EasyTier Route A+ bootstrap URIs using the
/// authoritative 8-scheme whitelist (`udp`, `tcp`, `ws`, `wss`, `http`, `https`, `txt`, `srv`).
pub fn validate_easytier_bootstrap_uris(raw_input: &str) -> EasyTierUriValidationReport {
    let mut valid_uris = Vec::new();
    let mut stripped_loopback_or_synthetic = Vec::new();
    let mut rejected_entries = Vec::new();

    for token in raw_input.split([',', '\n', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = if token.contains("://") {
            token.to_string()
        } else {
            format!("udp://{token}")
        };
        let Ok(parsed) = Url::parse(&candidate) else {
            rejected_entries.push(token.to_string());
            continue;
        };
        let scheme = parsed.scheme().to_ascii_lowercase();
        if !SUPPORTED_EASYTIER_PIPE_SCHEMES.contains(&scheme.as_str()) {
            rejected_entries.push(token.to_string());
            continue;
        };
        let Some(host_str) = parsed.host_str() else {
            rejected_entries.push(token.to_string());
            continue;
        };
        let clean_ip_host = host_str.trim_start_matches('[').trim_end_matches(']');
        if clean_ip_host.eq_ignore_ascii_case("localhost") {
            stripped_loopback_or_synthetic.push(token.to_string());
            continue;
        }
        if let Ok(ip) = clean_ip_host.parse::<IpAddr>()
            && is_forbidden_loopback_or_synthetic_ip(ip)
        {
            stripped_loopback_or_synthetic.push(token.to_string());
            continue;
        }
        let is_dns_discovery = scheme == "txt" || scheme == "srv";
        if is_dns_discovery {
            valid_uris.push(format!("{scheme}://{host_str}"));
            continue;
        }
        let default_port = match scheme.as_str() {
            "ws" | "http" => 80,
            "wss" | "https" => 443,
            _ => DEFAULT_EASYTIER_LISTENER_PORT,
        };
        let port = parsed.port().unwrap_or(default_port);
        if !(1024..=65534).contains(&port) && port != 80 && port != 443 {
            rejected_entries.push(token.to_string());
            continue;
        }
        valid_uris.push(format!("{scheme}://{host_str}:{port}"));
    }

    EasyTierUriValidationReport {
        valid_uris,
        stripped_loopback_or_synthetic,
        rejected_entries,
    }
}

/// Merges user-saved custom hosts with the local self-host identity card (when active),
/// enforcing `§5.4` self-Ed25519 anti-loopback folding across all entries (zero fictional demo hosts).
pub fn merge_discovered_and_saved_fleet(
    local_host_ed25519_hex: &str,
    local_host_name: &str,
    saved_custom_hosts: &[FleetDeviceCard],
) -> Vec<FleetDeviceCard> {
    let mut raw = Vec::with_capacity(1 + saved_custom_hosts.len());
    raw.extend_from_slice(saved_custom_hosts);
    if !local_host_ed25519_hex.trim().is_empty() {
        raw.push(FleetDeviceCard {
            device_id: "host-self-local".into(),
            display_name: crate::ui_language::this_host(&local_host_name),
            os_family: std::env::consts::OS.into(),
            endpoint: format!("127.0.0.1:{DEFAULT_VSP_QUIC_PORT}"),
            ed25519_pubkey_hex: local_host_ed25519_hex.to_string(),
            route_badge: FleetRouteBadge::SelfLocalHost,
            rtt_ms: 0,
            gpu_encoder: "VV Remote".into(),
            max_resolution: "1920x1080".into(),
            max_fps: 60,
            hdr10_capable: false,
            paired: true,
            is_self_host: true,
            connectable: false,
            apps: vec![],
        });
    }
    fold_self_host_in_fleet(raw, local_host_ed25519_hex)
}

pub fn sample_discovered_fleet(local_host_ed25519_hex: &str, local_host_name: &str) -> Vec<FleetDeviceCard> {
    merge_discovered_and_saved_fleet(local_host_ed25519_hex, local_host_name, &[])
}

pub fn build_nat_diagnostics_report(mapped_wan_endpoint: &str) -> NatDiagnosticsReport {
    let upnp_status = if mapped_wan_endpoint.is_empty() {
        crate::ui_language::gateway_wait().to_string()
    } else {
        crate::ui_language::pcp_mapping(&mapped_wan_endpoint)
    };
    NatDiagnosticsReport {
        nat_tier_code: 2,
        nat_tier_label: crate::ui_language::restricted_nat().into(),
        detected_port_stride: 0,
        punch_strategy: crate::ui_language::authenticated_probes().into(),
        upnp_pcp_status: upnp_status,
        ipv6_global_available: true,
        fallback_recommended: false,
        recommended_transport_mode: None,
    }
}
