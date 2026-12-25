//! Android / Headless FFI IP Sanitization, Loopback Port-Forward Stripping, and LinkProperties
//! DNS Resolver Injection (`easytier-ffi`).
//!
//! `canonicalize_embedded_ip` delegates directly to `vibe_quic_core::net_policy::VspSyntheticFirewallPolicy`
//! so `::ffff:a.b.c.d`, RFC 6052 `64:ff9b::a.b.c.d`, and deprecated `::a.b.c.d` share one unified
//! canonicalizer across OS socket firewalls, bootstrap peer filtering, and VIP forward guards.

use std::ffi::{CStr, c_char, c_int};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use easytier::common::{
    config::{ConfigLoader as _, TomlConfigLoader},
    dns::set_custom_dns_servers,
};
use vibe_quic_core::net_policy::VspSyntheticFirewallPolicy;

use crate::android_diagnostics::{DIAG_LEVEL_INFO, DIAG_LEVEL_WARN, DIAGNOSTIC_RING};

#[cfg(unix)]
#[inline]
fn interface_name_to_scope_id(zone: &str) -> Option<u32> {
    nix::net::if_::if_nametoindex(zone).ok()
}

#[cfg(not(unix))]
#[inline]
fn interface_name_to_scope_id(_zone: &str) -> Option<u32> {
    None
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LocalVipContext {
    pub static_v4: Option<Ipv4Addr>,
    pub static_v4_bcast: Option<Ipv4Addr>,
    pub runtime_v4: Option<Ipv4Addr>,
    pub static_v6: Option<Ipv6Addr>,
}

impl LocalVipContext {
    pub fn from_config(cfg: &TomlConfigLoader, runtime_v4: Option<Ipv4Addr>) -> Self {
        let (static_v4, static_v4_bcast) = match cfg.get_ipv4() {
            Some(inet) => {
                let addr = inet.address();
                let bcast = if inet.network_length() < 31 {
                    Some(inet.last_address())
                } else {
                    None
                };
                (Some(addr), bcast)
            }
            None => (None, None),
        };
        let static_v6 = cfg.get_ipv6().map(|inet| inet.address());
        Self {
            static_v4,
            static_v4_bcast,
            runtime_v4,
            static_v6,
        }
    }
}

/// Delegates embedded-IPv4 canonicalization (`::ffff:a.b.c.d`, RFC 6052 `64:ff9b::a.b.c.d`,
/// deprecated `::a.b.c.d`) to `VspSyntheticFirewallPolicy::canonicalize_embedded_ip`.
#[inline]
pub fn canonicalize_embedded_ip(ip: IpAddr) -> IpAddr {
    VspSyntheticFirewallPolicy::canonicalize_embedded_ip(ip)
}

/// Strict semantic check for port-forward destination IPs (rejecting loopback, unspecified,
/// link-local, multicast, and self virtual IPs).
pub fn is_valid_forward_dst_ip(raw_dst_ip: IpAddr, local_ctx: &LocalVipContext) -> bool {
    match canonicalize_embedded_ip(raw_dst_ip) {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            if oct[0] == 0
                || oct[0] == 127
                || (oct[0] == 169 && oct[1] == 254)
                || oct[0] >= 224
            {
                return false;
            }
            if local_ctx.static_v4 == Some(v4)
                || local_ctx.runtime_v4 == Some(v4)
                || local_ctx.static_v4_bcast == Some(v4)
            {
                return false;
            }
            true
        }
        IpAddr::V6(v6) => {
            if v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unicast_link_local()
            {
                return false;
            }
            if local_ctx.static_v6 == Some(v6) {
                return false;
            }
            true
        }
    }
}

pub fn is_valid_forward_dst_socket_addr(dst_sa: SocketAddr, local_ctx: &LocalVipContext) -> bool {
    if dst_sa.port() == 0 {
        return false;
    }
    is_valid_forward_dst_ip(dst_sa.ip(), local_ctx)
}

pub fn sanitize_config_loopback_forwards(
    cfg: &TomlConfigLoader,
    runtime_v4: Option<Ipv4Addr>,
) -> usize {
    let local_ctx = LocalVipContext::from_config(cfg, runtime_v4);
    let inst_name = cfg.get_inst_name();
    let existing = cfg.get_port_forwards();
    if existing.is_empty() {
        return 0;
    }
    let orig_len = existing.len();
    let mut safe_forwards = Vec::with_capacity(orig_len);
    for pf in existing {
        if is_valid_forward_dst_socket_addr(pf.rule.dst_addr, &local_ctx) && pf.rule.bind_addr.port() != 0 {
            safe_forwards.push(pf);
        } else {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_WARN,
                "WARN",
                "sanitize",
                1115,
                "ET_UNSAFE_PORT_FORWARD_STRIPPED",
                "sanitize_config_loopback_forwards",
                &inst_name,
                &format!(
                    "Stripped unsafe port_forward proto={} bind={} dst={}",
                    pf.rule.proto, pf.rule.bind_addr, pf.rule.dst_addr
                ),
            );
        }
    }
    let stripped = orig_len.saturating_sub(safe_forwards.len());
    if stripped > 0 {
        cfg.set_port_forwards(safe_forwards);
    }
    stripped
}

pub(crate) unsafe fn apply_system_dns_servers(
    dns_ips: *const *const c_char,
    length: usize,
) -> c_int {
    let max_items = (isize::MAX as usize) / std::mem::size_of::<*const c_char>();
    if length > 0 && (dns_ips.is_null() || length > max_items) {
        return -1;
    }
    let mut servers = Vec::new();
    if !dns_ips.is_null() && length > 0 {
        let slice = unsafe { std::slice::from_raw_parts(dns_ips, length) };
        for &item_ptr in slice {
            if item_ptr.is_null() {
                continue;
            }
            let raw = unsafe { CStr::from_ptr(item_ptr).to_string_lossy() };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.splitn(2, '%');
            let addr_part = parts.next().unwrap_or(trimmed);
            let zone_part = parts
                .next()
                .map(|z| z.trim_end_matches(']').split(':').next().unwrap_or(z));
            let scope_id: u32 = match zone_part {
                Some(z) if !z.is_empty() => z
                    .parse::<u32>()
                    .ok()
                    .or_else(|| interface_name_to_scope_id(z))
                    .unwrap_or(0),
                _ => 0,
            };

            let parsed_sa: Option<SocketAddr> = if let Ok(mut sa) = addr_part.parse::<SocketAddr>()
            {
                if let SocketAddr::V6(ref mut v6) = sa
                    && v6.scope_id() == 0
                    && scope_id != 0
                {
                    v6.set_scope_id(scope_id);
                }
                Some(sa)
            } else if let Ok(ip) = addr_part
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
            {
                Some(match ip {
                    IpAddr::V4(v4) => SocketAddr::V4(std::net::SocketAddrV4::new(v4, 53)),
                    IpAddr::V6(v6) => {
                        SocketAddr::V6(std::net::SocketAddrV6::new(v6, 53, 0, scope_id))
                    }
                })
            } else {
                None
            };

            if let Some(sa) = parsed_sa {
                if let SocketAddr::V6(ref v6) = sa
                    && v6.ip().is_unicast_link_local()
                    && v6.scope_id() == 0
                {
                    continue;
                }
                if !servers.contains(&sa) {
                    servers.push(sa);
                }
            }
        }
    }
    let count = servers.len();
    set_custom_dns_servers(servers);
    DIAGNOSTIC_RING.push(
        DIAG_LEVEL_INFO,
        "INFO",
        "ffi",
        1104,
        "ET_DNS_UPDATED",
        "set_system_dns_servers",
        "",
        &format!("Updated active DNS resolver with {} system servers", count),
    );
    count as c_int
}
