//! Route A+ Zero-NIC Capability-Pipe Configuration Sanitizer & HKDF-Blinded `TomlConfigLoader` Builder.
//!
//! ## Network Isolation & Security Invariants
//! - **Zero-NIC / Zero-TUN Hardening**: Always configures `no_tun = true`, `use_smoltcp = false`,
//!   `dhcp = false`, `ipv4 = None`, `ipv6 = None`, `enable_exit_node = false`, `accept_dns = false`,
//!   and disables KCP/QUIC proxy inputs so the EasyTier mesh instance acts purely as a NAT-punched
//!   `PeerManager` packet pipe for `VspRawPacketFilter` without touching Android `VpnService` or OS routes.
//! - **Whitelist-Compatible Room Identity**: Passes `network_name` verbatim to `NetworkIdentity::new`
//!   (which SHA-256 digests `network_secret`) so public/managed EasyTier rendezvous relays enforcing
//!   `check_network_in_whitelist` (`et-*`) accept the room without exposing raw user passphrases.
//! - **8-Scheme Route A+ Whitelist, Schemeless `udp://...:11010` Promotion & Anti-Loopback Stripping**:
//!   Promotes schemeless `host[:port]` peers to `udp://`, brackets unbracketed IPv6 literals on
//!   `udp`/`tcp`/`txt`/`srv`, strips `%zone` suffixes, strips unsupported schemes (`wg`, `quic`,
//!   `faketcp`), and strips loopback, unspecified, link-local (`169.254.0.0/16`, `fe80::/10`),
//!   multicast/Class-E (`>= 224.0.0.0`, `ff00::/8`), WHATWG octal/hex/dword/shorthand IPv4 aliases,
//!   VSP/1 synthetic overlay (`fd56:5350:0100::/48`, `198.19.254.0/24`), and self-hostname /
//!   local-NIC self-port URLs in 1:1 parity with `pipe_spec_compiler.cpp` & `EasyTierTomlBuilder.java`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdUdpSocket};

use easytier::{
    common::config::{ConfigLoader as _, Flags, NetworkIdentity, PeerConfig, TomlConfigLoader},
    proto::common::CompressionAlgoPb,
};
use serde::{Deserialize, Serialize};
use url::Url;
use vibe_quic_core::net_policy::VspSyntheticFirewallPolicy;

/// Default Route A+ bootstrap scheme (`"udp"`) promoted onto schemeless `host[:port]` entries,
/// matching `vsp_network_policy.h::kDefaultEasyTierPeerScheme` and `EasyTierConfig.DEFAULT_PROTOCOL`.
pub const DEFAULT_PEER_SCHEME: &str = "udp";

const VV_SEED: &str = include!("../../vv_mesh_seed.inc");

pub(crate) fn status_key(uri: &str) -> String {
    if official_seed(uri) {
        VV_SEED.to_owned()
    } else {
        uri.trim_end_matches('/').to_owned()
    }
}

fn parse_peer_scheme_host_port(uri: &str) -> Option<(&str, &str, Option<&str>)> {
    let (scheme, after) = uri.trim().trim_end_matches('/').split_once("://")?;
    let authority = after.split(['/', '?', '#']).next().unwrap_or(after);
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() || host_port.starts_with('[') {
        return None;
    }
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (host_port, None),
    };
    Some((scheme, host.strip_suffix('.').unwrap_or(host), port))
}

pub(crate) fn official_domain_peer(uri: &str) -> bool {
    let (domain, _) = VV_SEED
        .trim_start_matches("udp://")
        .rsplit_once(':')
        .unwrap();
    parse_peer_scheme_host_port(uri).is_some_and(|(scheme, host, _)| {
        is_supported_pipe_scheme(&scheme.to_ascii_lowercase()) && host.eq_ignore_ascii_case(domain)
    })
}

pub(crate) fn official_seed(uri: &str) -> bool {
    let (domain, service) = VV_SEED
        .trim_start_matches("udp://")
        .rsplit_once(':')
        .unwrap();
    parse_peer_scheme_host_port(uri).is_some_and(|(scheme, host, port_opt)| {
        (scheme.eq_ignore_ascii_case("udp") || scheme.eq_ignore_ascii_case("tcp"))
            && port_opt.unwrap_or(service) == service
            && host.eq_ignore_ascii_case(domain)
    })
}

/// Default EasyTier `tcp://` & `udp://` peer port (`11010`), matching `EasyTierConfig.DEFAULT_PEER_PORT_TCP_UDP`.
pub const DEFAULT_PEER_PORT_TCP_UDP: u16 = 11_010;

use crate::{android_diagnostics::SecretRedactor, android_sanitize::canonicalize_embedded_ip};

fn default_true() -> bool {
    true
}

pub const RELAY_TRANSPORT_MODE_AUTO: &str = "auto";
pub const RELAY_TRANSPORT_MODE_TCP_WS_ONLY: &str = "tcp_ws_only";

fn default_relay_transport_mode() -> String {
    RELAY_TRANSPORT_MODE_AUTO.to_string()
}

fn is_tcp_ws_scheme(uri: &str) -> bool {
    uri.split_once("://").is_some_and(|(scheme, _)| {
        matches!(scheme.to_ascii_lowercase().as_str(), "tcp" | "ws" | "wss")
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PeerPipeConfig {
    pub instance_name: String,
    pub hostname: String,
    #[serde(default)]
    pub network_name: String,
    #[serde(default)]
    pub network_secret: String,
    #[serde(default)]
    pub bootstrap_peers: Vec<String>,
    /// Only active, explicitly authorized server URLs. Missing on older callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_peers: Option<Vec<String>>,
    #[serde(default)]
    pub listen_port: u16,
    #[serde(default = "default_true")]
    pub enable_ipv6: bool,
    #[serde(default)]
    pub enable_upnp: bool,
    #[serde(default = "default_true")]
    pub need_p2p: bool,
    #[serde(default = "default_true")]
    pub sym_hole_punching: bool,
    #[serde(default = "default_true")]
    pub latency_first: bool,
    #[serde(default)]
    pub strict_p2p_only: bool,
    #[serde(default = "default_relay_transport_mode")]
    pub relay_transport_mode: String,
}

impl Default for PeerPipeConfig {
    fn default() -> Self {
        Self {
            instance_name: String::new(),
            hostname: String::new(),
            network_name: String::new(),
            network_secret: String::new(),
            bootstrap_peers: Vec::new(),
            relay_peers: None,
            listen_port: 0,
            enable_ipv6: true,
            enable_upnp: false,
            need_p2p: true,
            sym_hole_punching: true,
            latency_first: true,
            strict_p2p_only: false,
            relay_transport_mode: default_relay_transport_mode(),
        }
    }
}

fn is_local_interface_ip(ip: IpAddr) -> bool {
    StdUdpSocket::bind(SocketAddr::new(canonicalize_embedded_ip(ip), 0)).is_ok()
}

fn is_supported_pipe_scheme(scheme: &str) -> bool {
    matches!(
        scheme,
        "udp" | "tcp" | "ws" | "wss" | "http" | "https" | "txt" | "srv"
    )
}

fn is_dns_discovery_scheme(scheme: &str) -> bool {
    matches!(scheme, "txt" | "srv")
}

fn strip_valid_ipv6_zone(raw_v6: &str) -> Option<&str> {
    match raw_v6.find('%') {
        Some(0) => None,
        Some(idx) if idx + 1 >= raw_v6.len() => None,
        Some(idx) => Some(&raw_v6[..idx]),
        None => Some(raw_v6),
    }
}

/// Validates and canonicalizes a non-IPv6 DNS hostname or IPv4 literal:
/// - Rejects leading-dot (`.example.com`), empty-label/double-dot (`..`), stray bracket/percent,
///   and non-canonical WHATWG octal/hex/dword/shorthand IPv4 aliases;
/// - Strips a single root-zone trailing dot on canonical IPv4 (`203.0.113.10.` -> `203.0.113.10`)
///   while preserving a single root-zone trailing dot on non-IPv4 FQDNs (`peers.example.com.`).
fn normalize_non_ipv6_pipe_host(raw_host: &str) -> Option<String> {
    if raw_host.is_empty()
        || raw_host.starts_with('.')
        || raw_host.contains("..")
        || raw_host.contains(['[', ']', '%'])
        || VspSyntheticFirewallPolicy::is_non_canonical_whatwg_ipv4_alias(raw_host)
    {
        return None;
    }
    if let Some(dot_stripped) = raw_host.strip_suffix('.')
        && dot_stripped.parse::<Ipv4Addr>().is_ok()
    {
        return Some(dot_stripped.to_string());
    }
    Some(raw_host.to_ascii_lowercase())
}

/// Normalizes a raw bootstrap peer string before `Url::parse` in 1:1 parity with
/// `Vibepollo/src/easytier/pipe_spec_compiler.cpp` and Android `EasyTierTomlBuilder.java`:
/// - Promotes schemeless `host[:port]` / `[ipv6][:port]` / unbracketed `ipv6` to `udp://...`;
/// - Strips unsupported schemes (`wg://`, `quic://`, `faketcp://`) or control/whitespace-corrupted entries;
/// - Brackets unbracketed IPv6 literals on `udp` / `tcp` / `txt` / `srv`, strips `%zone` and non-HTTP suffixes,
///   ASCII-lowercases opaque non-special hosts for canonical deduplication, and rejects `[non-ipv6]` brackets;
/// - Canonicalizes single-trailing-dot IPv4 (`203.0.113.10.`) and rejects `..` / WHATWG IPv4 aliases.
fn prepare_bootstrap_peer_uri(trimmed: &str) -> Option<String> {
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_ascii_control())
    {
        return None;
    }
    let promoted: String;
    let with_scheme = if trimmed.contains("://") {
        trimmed
    } else {
        promoted = format!("{}://{}", DEFAULT_PEER_SCHEME, trimmed);
        &promoted
    };
    let (raw_scheme, after_scheme) = with_scheme.split_once("://")?;
    let scheme = raw_scheme.to_ascii_lowercase();
    if !is_supported_pipe_scheme(&scheme) || after_scheme.is_empty() {
        return None;
    }

    if is_dns_discovery_scheme(&scheme) {
        let domain = after_scheme.trim_end_matches('/');
        if domain.is_empty() || domain.contains(['/', '?', '#', '@']) {
            return None;
        }
        if let Some(inner) = domain.strip_prefix('[') {
            let raw_v6 = inner.strip_suffix(']').filter(|s| !s.is_empty())?;
            let host = strip_valid_ipv6_zone(raw_v6)?;
            let _ = host.parse::<Ipv6Addr>().ok()?;
            return Some(format!("{}://[{}]", scheme, host));
        }
        if domain.contains(':') {
            let host = strip_valid_ipv6_zone(domain)?;
            let _ = host.parse::<Ipv6Addr>().ok()?;
            return Some(format!("{}://[{}]", scheme, host));
        }
        let norm_host = normalize_non_ipv6_pipe_host(domain)?;
        return Some(format!("{}://{}", scheme, norm_host));
    }

    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let suffix = if matches!(scheme.as_str(), "ws" | "wss" | "http" | "https") {
        &after_scheme[authority_end..]
    } else {
        ""
    };
    if authority.is_empty() {
        return None;
    }
    let (userinfo, host_port) = match authority.rfind('@') {
        Some(at_idx) => (&authority[..=at_idx], &authority[at_idx + 1..]),
        None => ("", authority),
    };
    if host_port.is_empty() {
        return None;
    }

    if let Some(after_open) = host_port.strip_prefix('[') {
        let close = after_open.find(']')?;
        if close == 0 {
            return None;
        }
        let raw_v6 = &after_open[..close];
        let port_tail = &after_open[close + 1..];
        if !port_tail.is_empty() {
            let port_digits = port_tail.strip_prefix(':')?;
            if port_digits.is_empty() || port_digits.parse::<u16>().is_err() {
                return None;
            }
        }
        let clean_v6 = strip_valid_ipv6_zone(raw_v6)?;
        let _ = clean_v6.parse::<Ipv6Addr>().ok()?;
        return Some(format!(
            "{}://{}[{}]{}{}",
            scheme, userinfo, clean_v6, port_tail, suffix
        ));
    }
    if host_port.contains(']') {
        return None;
    }

    match host_port.split_once(':') {
        Some((_, rest)) if rest.contains(':') => {
            if !matches!(scheme.as_str(), "udp" | "tcp") {
                return None;
            }
            let clean_v6 = strip_valid_ipv6_zone(host_port)?;
            let _ = clean_v6.parse::<Ipv6Addr>().ok()?;
            Some(format!("{}://{}[{}]{}", scheme, userinfo, clean_v6, suffix))
        }
        Some((raw_host, raw_port)) => {
            if raw_port.is_empty() || raw_port.parse::<u16>().is_err() {
                return None;
            }
            let norm_host = normalize_non_ipv6_pipe_host(raw_host)?;
            Some(format!(
                "{}://{}{}:{}{}",
                scheme, userinfo, norm_host, raw_port, suffix
            ))
        }
        None => {
            let norm_host = normalize_non_ipv6_pipe_host(host_port)?;
            Some(format!("{}://{}{}{}", scheme, userinfo, norm_host, suffix))
        }
    }
}

fn is_forbidden_bootstrap_peer(url: &Url, listen_port: u16, self_hostname: &str) -> bool {
    let Some(host_raw) = url.host_str() else {
        return true;
    };
    let host_unbracketed = host_raw.trim_start_matches('[').trim_end_matches(']');
    let host_no_zone = host_unbracketed
        .split('%')
        .next()
        .unwrap_or(host_unbracketed);
    let host = host_no_zone.trim_end_matches('.');
    if host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost")
        || VspSyntheticFirewallPolicy::is_non_canonical_whatwg_ipv4_alias(host)
    {
        return true;
    }
    let peer_port = if is_dns_discovery_scheme(url.scheme()) {
        None
    } else {
        let Some(p) = url.port_or_known_default() else {
            return true;
        };
        if p == 0 {
            return true;
        }
        Some(p)
    };
    let self_clean = self_hostname.trim_end_matches('.');
    if listen_port != 0
        && peer_port == Some(listen_port)
        && !self_clean.is_empty()
        && host.eq_ignore_ascii_case(self_clean)
    {
        return true;
    }
    if let Ok(parsed_ip) = host.parse::<IpAddr>() {
        let canon = canonicalize_embedded_ip(parsed_ip);
        let forbidden_ip = VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(canon)
            || match canon {
                IpAddr::V4(v4) => {
                    v4.is_loopback()
                        || v4.is_unspecified()
                        || v4.octets()[0] == 0
                        || v4.is_link_local()
                        || v4.octets()[0] >= 224
                }
                IpAddr::V6(v6) => {
                    v6.is_loopback()
                        || v6.is_unspecified()
                        || v6.is_unicast_link_local()
                        || v6.is_multicast()
                }
            };
        if forbidden_ip
            || (listen_port != 0
                && peer_port == Some(listen_port)
                && is_local_interface_ip(parsed_ip))
        {
            return true;
        }
    }
    false
}

impl PeerPipeConfig {
    pub fn validate_and_sanitize(&mut self) -> Result<usize, String> {
        self.instance_name = self.instance_name.trim().to_string();
        if self.instance_name.is_empty() {
            return Err("instance_name must not be empty".to_string());
        }
        self.network_name = self.network_name.trim().to_string();
        if self.network_name.is_empty() {
            return Err("network_name must not be empty".to_string());
        }
        self.hostname = self.hostname.trim().to_string();
        if self.hostname.is_empty() {
            self.hostname = self.instance_name.clone();
        }
        if !self.network_secret.is_empty() {
            SecretRedactor::register_literal_secret(&self.network_secret);
        }
        let normalized_mode = self.relay_transport_mode.trim().to_ascii_lowercase();
        self.relay_transport_mode = if normalized_mode.is_empty() {
            RELAY_TRANSPORT_MODE_AUTO.to_string()
        } else if matches!(
            normalized_mode.as_str(),
            RELAY_TRANSPORT_MODE_AUTO | RELAY_TRANSPORT_MODE_TCP_WS_ONLY
        ) {
            normalized_mode
        } else {
            return Err(format!(
                "unsupported relay_transport_mode '{}': expected '{}' or '{}'",
                self.relay_transport_mode,
                RELAY_TRANSPORT_MODE_AUTO,
                RELAY_TRANSPORT_MODE_TCP_WS_ONLY
            ));
        };
        let tcp_ws_only = self.relay_transport_mode == RELAY_TRANSPORT_MODE_TCP_WS_ONLY;

        let mut sanitized = Vec::with_capacity(self.bootstrap_peers.len());
        let mut stripped = 0usize;
        for raw_entry in &self.bootstrap_peers {
            let trimmed = raw_entry.trim();
            let Some(prepared) = prepare_bootstrap_peer_uri(trimmed) else {
                stripped += 1;
                continue;
            };
            let Ok(mut parsed) = Url::parse(&prepared) else {
                stripped += 1;
                continue;
            };
            if matches!(parsed.scheme(), "udp" | "tcp") && parsed.port().is_none() {
                let _ = parsed.set_port(Some(DEFAULT_PEER_PORT_TCP_UDP));
            }
            let missing_port = !is_dns_discovery_scheme(parsed.scheme())
                && parsed.port_or_known_default().is_none();
            if parsed.host_str().is_none()
                || missing_port
                || is_forbidden_bootstrap_peer(&parsed, self.listen_port, &self.hostname)
            {
                stripped += 1;
                continue;
            }
            let normalized = parsed.to_string();
            if !sanitized.contains(&normalized) {
                sanitized.push(normalized);
            }
        }
        // The official node only coordinates connections. Keep the user's
        // saved peers unchanged; give the native connector a second transport.
        if let Some(pos) = sanitized.iter().position(|s| official_seed(s)) {
            sanitized.retain(|s| !official_seed(s));
            sanitized.insert(pos, VV_SEED.to_owned());
            sanitized.push(VV_SEED.replacen("udp://", "tcp://", 1));
        }
        if tcp_ws_only {
            let before = sanitized.len();
            sanitized.retain(|s| is_tcp_ws_scheme(s));
            stripped += before - sanitized.len();
        }
        if let Some(grants) = &mut self.relay_peers {
            let requested: std::collections::HashSet<_> = grants
                .iter()
                .filter_map(|s| {
                    let raw = prepare_bootstrap_peer_uri(s.trim())?;
                    let mut u = Url::parse(&raw).ok()?;
                    if matches!(u.scheme(), "udp" | "tcp") && u.port().is_none() {
                        u.set_port(Some(DEFAULT_PEER_PORT_TCP_UDP)).ok()?;
                    }
                    Some(u.to_string())
                })
                .collect();
            *grants = sanitized
                .iter()
                .filter(|s| {
                    !official_seed(s)
                        && !official_domain_peer(s)
                        && (!tcp_ws_only || is_tcp_ws_scheme(s))
                        && requested.contains(*s)
                })
                .cloned()
                .collect();
        }
        if tcp_ws_only {
            let has_authorized_tcp_ws_relay = !self.strict_p2p_only
                && self
                    .relay_peers
                    .as_ref()
                    .is_some_and(|peers| !peers.is_empty());
            if !has_authorized_tcp_ws_relay {
                return Err(
                    "relay_transport_mode 'tcp_ws_only' requires at least one authorized tcp://, ws://, or wss:// relay peer"
                        .to_string(),
                );
            }
            self.need_p2p = false;
            self.sym_hole_punching = false;
            self.enable_upnp = false;
            let grants = self.relay_peers.as_ref().unwrap();
            sanitized.retain(|uri| grants.contains(uri));
        } else if (!sanitized.is_empty() && self.relay_peers.is_none())
            || self.relay_peers.as_ref().is_some_and(Vec::is_empty)
        {
            self.strict_p2p_only = true;
            self.need_p2p = true;
        }
        self.bootstrap_peers = sanitized;
        Ok(stripped)
    }

    pub(crate) fn relay_rules(&self) -> Vec<(String, bool)> {
        self.bootstrap_peers
            .iter()
            .map(|s| {
                let allowed = !self.strict_p2p_only
                    && !official_seed(s)
                    && !official_domain_peer(s)
                    && self
                        .relay_peers
                        .as_ref()
                        .is_some_and(|peers| peers.contains(s));
                (s.clone(), allowed)
            })
            .collect()
    }

    pub fn build_toml_config(&self) -> Result<TomlConfigLoader, String> {
        self.build_toml_config_with_extra_peers(&[])
    }

    pub(crate) fn build_toml_config_with_extra_peers(
        &self,
        extra_peers: &[Url],
    ) -> Result<TomlConfigLoader, String> {
        let loader = TomlConfigLoader::default();
        loader.set_id(uuid::Uuid::new_v4());
        loader.set_inst_name(self.instance_name.clone());
        loader.set_hostname(Some(self.hostname.clone()));
        loader.set_dhcp(false);
        loader.set_ipv4(None);
        loader.set_ipv6(None);
        loader.set_ipv6_public_addr_auto(false);
        loader.set_ipv6_public_addr_provider(false);
        loader.set_network_identity(NetworkIdentity::new(
            self.network_name.clone(),
            self.network_secret.clone(),
        ));

        let tcp_ws_only = self
            .relay_transport_mode
            .trim()
            .eq_ignore_ascii_case(RELAY_TRANSPORT_MODE_TCP_WS_ONLY);
        // Note: EasyTier `ListenerManager::prepare_listeners()` automatically adds an optional
        // (`must_succ = false`) `udp://[::]:<port>` listener whenever `flags.enable_ipv6 == true`.
        // Do not push a second mandatory `udp://[::]:<port>` listener here.
        if tcp_ws_only {
            // An outbound-only relay needs no new listening port.
            loader.set_listeners(Vec::new());
        } else {
            let mut v4_listen = Url::parse("udp://0.0.0.0:0").map_err(|e| e.to_string())?;
            let _ = v4_listen.set_port(Some(self.listen_port));
            loader.set_listeners(vec![v4_listen]);
        }
        let mut peers = Vec::with_capacity(self.bootstrap_peers.len() + extra_peers.len());
        for peer_str in &self.bootstrap_peers {
            if tcp_ws_only && !is_tcp_ws_scheme(peer_str) {
                continue;
            }
            let uri = Url::parse(peer_str).map_err(|e| {
                format!(
                    "invalid bootstrap_peer '{}': {}",
                    SecretRedactor::redact(peer_str),
                    e
                )
            })?;
            peers.push(PeerConfig {
                uri,
                peer_public_key: None,
            });
        }
        for uri in extra_peers {
            if tcp_ws_only {
                continue;
            }
            if !peers.iter().any(|p| &p.uri == uri) {
                peers.push(PeerConfig {
                    uri: uri.clone(),
                    peer_public_key: None,
                });
            }
        }
        loader.set_peers(peers);
        loader.set_port_forwards(Vec::new());
        loader.clear_proxy_cidrs();
        loader.set_routes(None);
        loader.set_exit_nodes(Vec::new());
        loader.set_socks5_portal(None);
        loader.set_mapped_listeners(None);
        loader.set_acl(None);
        loader.set_tcp_whitelist(Vec::new());
        loader.set_udp_whitelist(Vec::new());

        let mut flags = Flags::defaults();
        // Local sibling pipes run over the loopback adapter. Binding their
        // connector to a physical NIC fails with WSAEADDRNOTAVAIL on Windows.
        if self.bootstrap_peers.is_empty() && !extra_peers.is_empty() {
            flags.bind_device = false;
        }
        flags.default_protocol = if tcp_ws_only { "tcp" } else { "udp" }.to_string();
        (flags.no_tun, flags.use_smoltcp, flags.enable_encryption) = (true, false, true);
        flags.encryption_algorithm = "aes-gcm".to_string();
        flags.data_compress_algo = CompressionAlgoPb::None as i32;
        (flags.enable_kcp_proxy, flags.disable_kcp_input) = (false, true);
        (flags.enable_quic_proxy, flags.disable_quic_input) = (false, true);
        (flags.enable_exit_node, flags.accept_dns, flags.multi_thread) = (false, false, true);
        (flags.enable_ipv6, flags.disable_upnp, flags.latency_first) = (
            !tcp_ws_only && self.enable_ipv6,
            tcp_ws_only || !self.enable_upnp,
            self.latency_first,
        );
        let effective_need_p2p = !tcp_ws_only && self.need_p2p;
        (flags.need_p2p, flags.disable_p2p) = (effective_need_p2p, !effective_need_p2p);
        (flags.p2p_only, flags.disable_relay_data) = (self.strict_p2p_only, self.strict_p2p_only);
        (
            flags.disable_sym_hole_punching,
            flags.disable_udp_hole_punching,
            flags.disable_tcp_hole_punching,
        ) = (
            tcp_ws_only || !effective_need_p2p || !self.sym_hole_punching,
            tcp_ws_only || !effective_need_p2p,
            true,
        );
        (flags.relay_all_peer_rpc, flags.enable_udp_broadcast_relay) = (false, false);
        flags.relay_network_whitelist = String::new();
        loader.set_flags(flags);
        Ok(loader)
    }
}

#[cfg(test)]
mod official_bootstrap_tests {
    use super::*;

    #[test]
    fn built_in_seed_is_direct_only_with_two_transports() {
        let mut cfg = PeerPipeConfig {
            instance_name: "fixture".into(),
            network_name: "fixture".into(),
            bootstrap_peers: vec![VV_SEED.into()],
            need_p2p: false,
            ..Default::default()
        };
        cfg.validate_and_sanitize().unwrap();
        cfg.validate_and_sanitize().unwrap();
        let expected = [VV_SEED.to_owned(), VV_SEED.replacen("udp://", "tcp://", 1)];
        assert_eq!(cfg.bootstrap_peers, expected);
        cfg.bootstrap_peers = vec![
            expected[1]
                .replace(":11010", ".:11010")
                .to_ascii_uppercase(),
        ];
        cfg.strict_p2p_only = false;
        cfg.validate_and_sanitize().unwrap();
        assert_eq!(cfg.bootstrap_peers, expected);
        let flags = cfg.build_toml_config().unwrap().get_flags();
        assert!(flags.p2p_only && flags.need_p2p && flags.disable_relay_data);
    }

    #[test]
    fn custom_nodes_are_neither_rewritten_nor_granted_any_extra_permissions() {
        for peers in [
            vec!["udp://custom.example:11010"],
            vec![VV_SEED, "tcp://custom.example:11010"],
        ] {
            let mut cfg = PeerPipeConfig {
                instance_name: "custom".into(),
                network_name: "custom".into(),
                bootstrap_peers: peers.iter().map(|s| s.to_string()).collect(),
                relay_peers: Some(vec![
                    "udp://custom.example:11010".into(),
                    "tcp://custom.example:11010".into(),
                    VV_SEED.into(),
                    "udp://disabled.invalid:11010".into(),
                ]),
                strict_p2p_only: false,
                ..Default::default()
            };
            cfg.validate_and_sanitize().unwrap();
            assert!(
                peers
                    .iter()
                    .all(|s| cfg.bootstrap_peers.iter().any(|c| c == s))
            );
            assert_eq!(
                cfg.relay_rules()
                    .iter()
                    .filter(|(_, allowed)| *allowed)
                    .count(),
                1
            );
            assert_eq!(cfg.relay_peers.as_ref().unwrap().len(), 1);
            cfg.relay_peers = None;
            assert!(!cfg.relay_rules().iter().any(|(_, allowed)| *allowed));
            assert!(!cfg.strict_p2p_only);
        }
    }

    #[test]
    fn official_domain_variants_with_userinfo_or_websocket_never_receive_relay_grants() {
        let domain = VV_SEED
            .trim_start_matches("udp://")
            .split_once(':')
            .unwrap()
            .0;
        let userinfo_udp = format!("udp://user@{domain}:11010");
        let ws_official = format!("wss://{domain}:11010");
        assert!(official_seed(&userinfo_udp));
        assert!(official_domain_peer(&ws_official));
        let mut cfg = PeerPipeConfig {
            instance_name: "official-variants".into(),
            network_name: "official-variants".into(),
            bootstrap_peers: vec![userinfo_udp.clone(), ws_official.clone()],
            relay_peers: Some(vec![userinfo_udp, ws_official]),
            strict_p2p_only: false,
            ..Default::default()
        };
        cfg.validate_and_sanitize().unwrap();
        assert!(cfg.relay_peers.as_ref().unwrap().is_empty());
        assert!(cfg.strict_p2p_only);
        assert!(!cfg.relay_rules().iter().any(|(_, allowed)| *allowed));
    }

    #[test]
    fn tcp_ws_only_switches_protocol_filters_udp_and_disables_p2p() {
        let mut cfg = PeerPipeConfig {
            instance_name: "tcp-only".into(),
            network_name: "tcp-only".into(),
            bootstrap_peers: vec![
                VV_SEED.into(),
                "udp://udp-only.example:11010".into(),
                "tcp://relay.example:11010".into(),
                "wss://edge.example:443/et".into(),
            ],
            relay_peers: Some(vec![
                VV_SEED.into(),
                "udp://udp-only.example:11010".into(),
                "tcp://relay.example:11010".into(),
                "wss://edge.example:443/et".into(),
            ]),
            relay_transport_mode: RELAY_TRANSPORT_MODE_TCP_WS_ONLY.into(),
            ..Default::default()
        };
        cfg.validate_and_sanitize().unwrap();
        assert!(!cfg.bootstrap_peers.iter().any(|p| p.starts_with("udp://")));
        assert!(
            cfg.bootstrap_peers
                .iter()
                .any(|p| p == "tcp://relay.example:11010")
        );
        assert!(
            cfg.bootstrap_peers
                .iter()
                .any(|p| p == "wss://edge.example/et")
        );
        assert_eq!(
            cfg.relay_peers.as_ref().unwrap(),
            &vec![
                "tcp://relay.example:11010".to_string(),
                "wss://edge.example/et".to_string(),
            ]
        );
        assert!(!cfg.need_p2p && !cfg.sym_hole_punching && !cfg.strict_p2p_only);

        let toml = cfg.build_toml_config().unwrap();
        let flags = toml.get_flags();
        assert_eq!(flags.default_protocol, "tcp");
        assert!(flags.disable_p2p);
        assert!(!flags.need_p2p);
        assert!(flags.disable_udp_hole_punching);
        assert!(flags.disable_sym_hole_punching);
        assert!(flags.disable_tcp_hole_punching);
        let listeners = toml.get_listeners().unwrap();
        assert!(listeners.is_empty());
        assert!(flags.disable_upnp && !flags.enable_ipv6);
        assert_eq!(cfg.bootstrap_peers, cfg.relay_peers.clone().unwrap());
        assert!(toml.get_peers().iter().all(|p| p.uri.scheme() != "udp"));
    }

    #[test]
    fn tcp_ws_only_rejects_configs_without_authorized_tcp_ws_relay_peer() {
        let mut udp_only = PeerPipeConfig {
            instance_name: "udp-only".into(),
            network_name: "udp-only".into(),
            bootstrap_peers: vec!["udp://relay.example:11010".into()],
            relay_peers: Some(vec!["udp://relay.example:11010".into()]),
            relay_transport_mode: RELAY_TRANSPORT_MODE_TCP_WS_ONLY.into(),
            ..Default::default()
        };
        let err = udp_only.validate_and_sanitize().unwrap_err();
        assert!(err.contains("tcp_ws_only"));

        let mut official_only = PeerPipeConfig {
            instance_name: "official-only".into(),
            network_name: "official-only".into(),
            bootstrap_peers: vec![VV_SEED.into()],
            relay_peers: Some(vec![VV_SEED.into()]),
            relay_transport_mode: RELAY_TRANSPORT_MODE_TCP_WS_ONLY.into(),
            ..Default::default()
        };
        assert!(official_only.validate_and_sanitize().is_err());

        let legacy: PeerPipeConfig =
            serde_json::from_str(r#"{"instance_name":"legacy","hostname":"h","network_name":"n"}"#)
                .unwrap();
        assert_eq!(legacy.relay_transport_mode, RELAY_TRANSPORT_MODE_AUTO);
    }
}
