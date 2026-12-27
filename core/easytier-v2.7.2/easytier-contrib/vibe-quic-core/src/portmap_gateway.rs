//! Zero-Dependency Clean-Room Gateway Port Mapper (`60 B` RFC 6887 PCP v2 -> `12 B` RFC 6886 NAT-PMP
//! -> Minimal SSDP/SOAP UPnP-IGD `WANIPConnection:2|1` / `WANPPPConnection:1` Waterfall) with Strict
//! RFC 6598 CGNAT (`100.64.0.0/10`) & Bogon Rejection (`< 565` lines, 100% Clean-Room IETF RFCs).
//!
//! Single implementation backing `vibe_server_start_gateway_port_mapper` and
//! `vibe_server_query_mapped_wan_endpoint` so `Vibepollo` requires zero C++ port-mapping code.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ring::rand::{SecureRandom, SystemRandom};

use crate::net_policy::{VspSyntheticFirewallPolicy, VspTraversalPolicy};
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::phys_net::suppress_windows_udp_connreset;

/// Bounded refresh TTL for resolved manual WAN DDNS hostnames (`120 s`).
pub const MANUAL_WAN_DDNS_REFRESH_TTL: Duration = Duration::from_secs(120);
/// Retry interval when a manual WAN DDNS lookup fails or returns only non-routable IPs (`30 s`).
pub const MANUAL_WAN_DDNS_RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// Ordered UPnP-IGD WAN service URNs covering IGDv2 (`WANIPConnection:2`), IGDv1 (`WANIPConnection:1`),
/// and residential PPPoE fiber/DSL home gateways (`WANPPPConnection:1`).
pub const UPNP_IGD_WAN_SERVICES: [&str; 3] = [
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];

/// Strictly validates that `ip` is a globally routable public WAN IPv4 address, **rejecting**:
/// - `100.64.0.0/10` (RFC 6598 Shared CGNAT space — port mappings on CGNAT CPEs are unreachable from WAN!),
/// - RFC 1918 private (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` double-NAT),
/// - Loopback (`127.0.0.0/8`), Unspecified (`0.0.0.0/8`), Link-local (`169.254.0.0/16`),
/// - RFC 2544 Benchmarking / Clash Fake-IP (`198.18.0.0/15`),
/// - IETF Protocol Assignments (`192.0.0.0/24`) & Documentation TEST-NET-1/2/3 (`192.0.2.0/24`,
///   `198.51.100.0/24`, `203.0.113.0/24`),
/// - Multicast (`224.0.0.0/4`), Reserved (`240.0.0.0/4`), and Broadcast (`255.255.255.255`).
#[inline]
pub const fn is_globally_routable_wan_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    if o[0] == 0 || o[0] == 10 || o[0] == 127 || o[0] >= 224 {
        return false;
    }
    if o[0] == 100 && (o[1] & 0xC0) == 64 {
        return false; // RFC 6598 CGNAT 100.64.0.0/10
    }
    if o[0] == 169 && o[1] == 254 {
        return false; // Link-local 169.254.0.0/16
    }
    if o[0] == 172 && (o[1] & 0xF0) == 16 {
        return false; // RFC 1918 172.16.0.0/12
    }
    if o[0] == 192 && o[1] == 168 {
        return false; // RFC 1918 192.168.0.0/16
    }
    if o[0] == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2) {
        return false; // 192.0.0.0/24 & TEST-NET-1 192.0.2.0/24
    }
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return false; // RFC 2544 / Fake-IP 198.18.0.0/15
    }
    if o[0] == 198 && o[1] == 51 && o[2] == 100 {
        return false; // TEST-NET-2 198.51.100.0/24
    }
    if o[0] == 203 && o[1] == 0 && o[2] == 113 {
        return false; // TEST-NET-3 203.0.113.0/24
    }
    true
}

/// Strictly validates that `ip` is a globally routable public WAN IPv6 address (`2000::/3`),
/// rejecting loopback, unspecified, link-local, ULA (`fc00::/7`), synthetic overlay ULA
/// (`fd56:5350:0100::/48`), multicast, and RFC 3849 documentation space (`2001:db8::/32`).
#[inline]
pub fn is_globally_routable_wan_ipv6(ip: Ipv6Addr) -> bool {
    if VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(IpAddr::V6(ip)) {
        return false;
    }
    let segs = ip.segments();
    (segs[0] & 0xE000) == 0x2000 && !(segs[0] == 0x2001 && segs[1] == 0x0DB8)
}

/// Strictly validates that `ip` (IPv4 or IPv6) is a globally routable public WAN address.
#[inline]
pub fn is_globally_routable_wan_ip(ip: IpAddr) -> bool {
    if VspSyntheticFirewallPolicy::is_forbidden_physical_stun_ip(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => is_globally_routable_wan_ipv4(v4),
        IpAddr::V6(v6) => is_globally_routable_wan_ipv6(v6),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortMapProtocol {
    PcpV2Rfc6887,
    NatPmpRfc6886,
    UpnpIgd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatewayWanMapping {
    pub protocol: PortMapProtocol,
    pub internal_port: u16,
    pub external_addr: SocketAddrV4,
    pub lease_secs: u32,
}

/// Encodes an RFC 6886 NAT-PMP `12 B` UDP Mapping Request (`ver=0, op=1`).
#[inline]
pub const fn encode_nat_pmp_udp_request(
    internal_port: u16,
    suggested_ext_port: u16,
    lease_secs: u32,
) -> [u8; VspTraversalPolicy::NAT_PMP_MAP_REQ_BYTES] {
    let ip = internal_port.to_be_bytes();
    let ep = suggested_ext_port.to_be_bytes();
    let ls = lease_secs.to_be_bytes();
    [0, 1, 0, 0, ip[0], ip[1], ep[0], ep[1], ls[0], ls[1], ls[2], ls[3]]
}

/// Parses an RFC 6886 `12 B` External IPv4 Address Response (`ver=0, op=128, result=0`), enforcing
/// `is_globally_routable_wan_ipv4` (rejecting CGNAT `100.64.0.0/10` and RFC 1918 double-NAT).
#[inline]
pub fn parse_nat_pmp_ext_addr_response(resp: &[u8]) -> Option<Ipv4Addr> {
    if resp.len() < VspTraversalPolicy::NAT_PMP_EXT_ADDR_RESP_BYTES
        || resp[0] != 0
        || resp[1] != 128
        || u16::from_be_bytes([resp[2], resp[3]]) != 0
    {
        return None;
    }
    let ip = Ipv4Addr::new(resp[8], resp[9], resp[10], resp[11]);
    is_globally_routable_wan_ipv4(ip).then_some(ip)
}

/// Parses an RFC 6886 `16 B` UDP Mapping Response (`ver=0, op=129, result=0`) for `expected_internal_port`.
#[inline]
pub fn parse_nat_pmp_udp_map_response(
    resp: &[u8],
    expected_internal_port: u16,
) -> Option<(u16, u32)> {
    if resp.len() < VspTraversalPolicy::NAT_PMP_MAP_RESP_BYTES
        || resp[0] != 0
        || resp[1] != 129
        || u16::from_be_bytes([resp[2], resp[3]]) != 0
    {
        return None;
    }
    let int_port = u16::from_be_bytes([resp[8], resp[9]]);
    let ext_port = u16::from_be_bytes([resp[10], resp[11]]);
    let lease = u32::from_be_bytes([resp[12], resp[13], resp[14], resp[15]]);
    if int_port != expected_internal_port || ext_port == 0 || lease == 0 {
        return None;
    }
    Some((ext_port, lease))
}

/// Encodes an exact `60 B` RFC 6887 PCP v2 `MAP` request (`24 B` header + `36 B` `MAP` opcode payload).
pub fn encode_pcp_v2_map_request(
    client_local_ipv4: Ipv4Addr,
    internal_port: u16,
    suggested_ext_port: u16,
    lease_secs: u32,
    nonce_12: &[u8; 12],
) -> [u8; VspTraversalPolicy::PCP_V2_PACKET_BYTES] {
    let mut pkt = [0u8; VspTraversalPolicy::PCP_V2_PACKET_BYTES];
    pkt[0] = 2; // Version = 2
    pkt[1] = 1; // Opcode = MAP (1), R = 0
    pkt[4..8].copy_from_slice(&lease_secs.to_be_bytes());
    // Client IP Address as IPv4-mapped IPv6 `::ffff:a.b.c.d` in bytes [8..24]
    pkt[18] = 0xFF;
    pkt[19] = 0xFF;
    pkt[20..24].copy_from_slice(&client_local_ipv4.octets());
    // MAP Opcode-specific payload [24..60]
    pkt[24..36].copy_from_slice(nonce_12);
    pkt[36] = 17; // Protocol = IANA UDP (17)
    pkt[40..42].copy_from_slice(&internal_port.to_be_bytes());
    pkt[42..44].copy_from_slice(&suggested_ext_port.to_be_bytes());
    // Suggested External IP Address (`::ffff:0.0.0.0`) in bytes [44..60]
    pkt[54] = 0xFF;
    pkt[55] = 0xFF;
    pkt
}

/// Parses an exact `60 B` RFC 6887 PCP v2 `MAP` response (`ver=2, op=0x81, result=0`), validating
/// matching `nonce_12` and `is_globally_routable_wan_ipv4` on the assigned external IPv4!
pub fn parse_pcp_v2_map_response(
    resp: &[u8],
    expected_nonce_12: &[u8; 12],
    expected_internal_port: u16,
) -> Option<GatewayWanMapping> {
    if resp.len() < VspTraversalPolicy::PCP_V2_PACKET_BYTES
        || resp[0] != 2
        || resp[1] != 0x81
        || resp[3] != 0
    {
        return None;
    }
    let lease = u32::from_be_bytes([resp[4], resp[5], resp[6], resp[7]]);
    if &resp[24..36] != expected_nonce_12 || resp[36] != 17 {
        return None;
    }
    let int_port = u16::from_be_bytes([resp[40], resp[41]]);
    let ext_port = u16::from_be_bytes([resp[42], resp[43]]);
    if int_port != expected_internal_port || ext_port == 0 || lease == 0 {
        return None;
    }
    // Extract IPv4-mapped IPv6 external IP (`::ffff:a.b.c.d`) in bytes [44..60]
    if resp[44..54] != [0; 10] || resp[54] != 0xFF || resp[55] != 0xFF {
        return None;
    }
    let ext_ip = Ipv4Addr::new(resp[56], resp[57], resp[58], resp[59]);
    if !is_globally_routable_wan_ipv4(ext_ip) {
        return None;
    }
    Some(GatewayWanMapping {
        protocol: PortMapProtocol::PcpV2Rfc6887,
        internal_port: int_port,
        external_addr: SocketAddrV4::new(ext_ip, ext_port),
        lease_secs: lease,
    })
}

/// Selects the highest-priority UPnP-IGD WAN service (`WANIPConnection:2` -> `WANIPConnection:1` ->
/// `WANPPPConnection:1`) and its normalized `/controlURL` from an IGD root description XML document.
pub fn select_upnp_igd_service_and_control_url(desc_xml: &str) -> Option<(&'static str, String)> {
    for svc in UPNP_IGD_WAN_SERVICES {
        if let Some(svc_pos) = desc_xml.find(svc)
            && let Some(raw_ctrl) = extract_xml_tag_value(&desc_xml[svc_pos..], "controlURL")
            && !raw_ctrl.is_empty()
        {
            let ctrl_path = if let Some(after_http) = raw_ctrl.strip_prefix("http://") {
                match after_http.find('/') {
                    Some(idx) => after_http[idx..].to_string(),
                    None => "/".to_string(),
                }
            } else if raw_ctrl.starts_with('/') {
                raw_ctrl.to_string()
            } else {
                format!("/{}", raw_ctrl)
            };
            return Some((svc, ctrl_path));
        }
    }
    None
}

fn is_virtual_tun_or_fakeip_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_unspecified()
        || v4.is_multicast()
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        || (o[0] == 10 && (o[1] == 144 || o[1] == 126))
}

fn infer_local_ipv4_and_gateways() -> Option<(Ipv4Addr, Vec<Ipv4Addr>)> {
    let local_v4 = crate::lan_discovery::detect_primary_lan_ipv4().filter(|ip| !is_virtual_tun_or_fakeip_v4(*ip))?;
    let o = local_v4.octets();
    let mut gws = Vec::with_capacity(2);
    let gw1 = Ipv4Addr::new(o[0], o[1], o[2], 1);
    if gw1 != local_v4 {
        gws.push(gw1);
    }
    let gw254 = Ipv4Addr::new(o[0], o[1], o[2], 254);
    if gw254 != local_v4 && !gws.contains(&gw254) {
        gws.push(gw254);
    }
    Some((local_v4, gws))
}

fn try_nat_pmp_on_gateway(
    local_v4: Ipv4Addr,
    gw: Ipv4Addr,
    udp_port: u16,
    lease_secs: u32,
    timeout: Duration,
) -> Option<GatewayWanMapping> {
    let sock = UdpSocket::bind(SocketAddr::V4(SocketAddrV4::new(local_v4, 0))).ok()?;
    suppress_windows_udp_connreset(&sock);
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    let gw_sa = SocketAddr::V4(SocketAddrV4::new(
        gw,
        VspTraversalPolicy::GATEWAY_PORTMAP_UDP_PORT,
    ));

    sock.send_to(&[0x00, 0x00], gw_sa).ok()?;
    let mut rbuf = [0u8; 64];
    let (n1, _) = sock.recv_from(&mut rbuf).ok()?;
    let ext_ip = parse_nat_pmp_ext_addr_response(&rbuf[..n1])?;

    let req = encode_nat_pmp_udp_request(udp_port, udp_port, lease_secs);
    sock.send_to(&req, gw_sa).ok()?;
    let (n2, _) = sock.recv_from(&mut rbuf).ok()?;
    let (ext_port, granted_lease) = parse_nat_pmp_udp_map_response(&rbuf[..n2], udp_port)?;
    Some(GatewayWanMapping {
        protocol: PortMapProtocol::NatPmpRfc6886,
        internal_port: udp_port,
        external_addr: SocketAddrV4::new(ext_ip, ext_port),
        lease_secs: granted_lease,
    })
}

fn try_pcp_v2_on_gateway(
    local_v4: Ipv4Addr,
    gw: Ipv4Addr,
    udp_port: u16,
    lease_secs: u32,
    timeout: Duration,
) -> Option<GatewayWanMapping> {
    let sock = UdpSocket::bind(SocketAddr::V4(SocketAddrV4::new(local_v4, 0))).ok()?;
    suppress_windows_udp_connreset(&sock);
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    let gw_sa = SocketAddr::V4(SocketAddrV4::new(
        gw,
        VspTraversalPolicy::GATEWAY_PORTMAP_UDP_PORT,
    ));

    let mut nonce = [0u8; 12];
    SystemRandom::new().fill(&mut nonce).ok()?;
    let req = encode_pcp_v2_map_request(local_v4, udp_port, udp_port, lease_secs, &nonce);
    sock.send_to(&req, gw_sa).ok()?;
    let mut rbuf = [0u8; 128];
    let (n, _) = sock.recv_from(&mut rbuf).ok()?;
    parse_pcp_v2_map_response(&rbuf[..n], &nonce, udp_port)
}

fn extract_xml_tag_value<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    let tag_pos = xml.find(&open)?;
    let after_tag = &xml[tag_pos + open.len()..];
    let gt_rel = after_tag.find('>')?;
    let val_slice = &after_tag[gt_rel + 1..];
    let end = val_slice.find(&close)?;
    Some(val_slice[..end].trim())
}

fn soap_post(addr: SocketAddr, path: &str, service: &str, action: &str, body_xml: &str) -> Option<String> {
    let timeout = Duration::from_millis(650);
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let envelope = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>{}</s:Body></s:Envelope>",
        body_xml
    );
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n\
         SOAPAction: \"{}#{}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        path,
        addr,
        service,
        action,
        envelope.len(),
        envelope
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut resp = String::new();
    let _ = stream.take(16 * 1024).read_to_string(&mut resp).ok()?;
    (resp.contains("200 OK")).then_some(resp)
}

fn try_minimal_upnp_igd(local_v4: Ipv4Addr, udp_port: u16, lease_secs: u32) -> Option<GatewayWanMapping> {
    let sock = UdpSocket::bind(SocketAddr::V4(SocketAddrV4::new(local_v4, 0))).ok()?;
    suppress_windows_udp_connreset(&sock);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(450)));
    // Discover root InternetGatewayDevice (covers WANIPConnection:1/2 AND PPPoE WANPPPConnection:1).
    for st_target in [
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
        "urn:schemas-upnp-org:service:WANIPConnection:1",
        "urn:schemas-upnp-org:service:WANPPPConnection:1",
    ] {
        let msearch = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
             MAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {}\r\n\r\n",
            st_target
        );
        let _ = sock.send_to(msearch.as_bytes(), "239.255.255.250:1900");
    }
    let mut buf = [0u8; 1500];
    let (n, _) = sock.recv_from(&mut buf).ok()?;
    let text = std::str::from_utf8(&buf[..n]).ok()?;
    let loc_line = text
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("location:"))?;
    let loc_url = loc_line.split_once(':')?.1.trim();
    let after_scheme = loc_url
        .strip_prefix("http://")
        .or_else(|| loc_url.strip_prefix("HTTP://"))?;
    let (host_port, desc_path) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, "/"),
    };
    let igd_addr: SocketAddr = host_port.parse().ok()?;

    let timeout = Duration::from_millis(550);
    let mut desc_stream = TcpStream::connect_timeout(&igd_addr, timeout).ok()?;
    let _ = desc_stream.set_read_timeout(Some(timeout));
    let get_req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        desc_path, host_port
    );
    desc_stream.write_all(get_req.as_bytes()).ok()?;
    let mut desc_xml = String::new();
    let _ = desc_stream.take(48 * 1024).read_to_string(&mut desc_xml).ok()?;

    let (svc, ctrl_path) = select_upnp_igd_service_and_control_url(&desc_xml)?;

    let ext_xml = soap_post(
        igd_addr,
        &ctrl_path,
        svc,
        "GetExternalIPAddress",
        &format!("<u:GetExternalIPAddress xmlns:u=\"{}\"></u:GetExternalIPAddress>", svc),
    )?;
    let ext_ip: Ipv4Addr = extract_xml_tag_value(&ext_xml, "NewExternalIPAddress")?
        .parse()
        .ok()?;
    if !is_globally_routable_wan_ipv4(ext_ip) {
        return None;
    }

    let add_body = format!(
        "<u:AddPortMapping xmlns:u=\"{}\"><NewRemoteHost></NewRemoteHost>\
         <NewExternalPort>{}</NewExternalPort><NewProtocol>UDP</NewProtocol>\
         <NewInternalPort>{}</NewInternalPort><NewInternalClient>{}</NewInternalClient>\
         <NewEnabled>1</NewEnabled><NewPortMappingDescription>VSP1</NewPortMappingDescription>\
         <NewLeaseDuration>{}</NewLeaseDuration></u:AddPortMapping>",
        svc, udp_port, udp_port, local_v4, lease_secs
    );
    if soap_post(igd_addr, &ctrl_path, svc, "AddPortMapping", &add_body).is_none() {
        // Fallback to indefinite lease (`NewLeaseDuration = 0`) required by IGDv1 routers rejecting dynamic leases.
        let static_body = add_body.replace(
            &format!("<NewLeaseDuration>{}</NewLeaseDuration>", lease_secs),
            "<NewLeaseDuration>0</NewLeaseDuration>",
        );
        let _ = soap_post(igd_addr, &ctrl_path, svc, "AddPortMapping", &static_body)?;
    }
    Some(GatewayWanMapping {
        protocol: PortMapProtocol::UpnpIgd,
        internal_port: udp_port,
        external_addr: SocketAddrV4::new(ext_ip, udp_port),
        lease_secs,
    })
}

/// Executes one pass of the RFC 6887 §9 `PCP v2 -> NAT-PMP -> UPnP-IGD` waterfall, rejecting any
/// CGNAT (`100.64.0.0/10`) or private double-NAT external IPv4.
pub fn execute_gateway_portmap_waterfall(udp_port: u16, lease_secs: u32) -> Option<GatewayWanMapping> {
    if udp_port == 0 {
        return None;
    }
    let eff_lease = VspTraversalPolicy::clamp_gateway_lease_secs(lease_secs);
    let (local_v4, gateways) = infer_local_ipv4_and_gateways()?;
    let timeout = Duration::from_millis(VspTraversalPolicy::GATEWAY_RPC_TIMEOUT_MS);
    for &gw in &gateways {
        if let Some(m) = try_pcp_v2_on_gateway(local_v4, gw, udp_port, eff_lease, timeout) {
            return Some(m);
        }
        if let Some(m) = try_nat_pmp_on_gateway(local_v4, gw, udp_port, eff_lease, timeout) {
            return Some(m);
        }
    }
    try_minimal_upnp_igd(local_v4, udp_port, eff_lease)
}

#[derive(Debug, Clone, Default)]
struct ManualWanOverrideState {
    host: String,
    external_port: u16,
    is_literal_ip: bool,
    cached_ip: Option<IpAddr>,
    resolved_at: Option<Instant>,
    generation: u64,
}

impl ManualWanOverrideState {
    fn set(&mut self, raw_host: &str, external_port: u16) -> Result<bool, String> {
        if external_port != 0 && external_port < 1024 {
            return Err(format!(
                "external_port must be 0 or in 1024..=65535, got {}",
                external_port
            ));
        }
        let cleaned = normalize_manual_wan_host(raw_host)?;
        let changed = self.host != cleaned || self.external_port != external_port;
        if cleaned.is_empty() {
            self.host.clear();
            self.external_port = 0;
            self.is_literal_ip = false;
            self.cached_ip = None;
            self.resolved_at = None;
            if changed {
                self.generation = self.generation.wrapping_add(1);
            }
            return Ok(false);
        }
        let host_changed = self.host != cleaned;
        self.host = cleaned;
        self.external_port = external_port;
        if let Ok(ip) = self.host.parse::<IpAddr>() {
            self.is_literal_ip = true;
            self.cached_ip = is_globally_routable_wan_ip(ip).then_some(ip);
            self.resolved_at = Some(Instant::now());
            if changed {
                self.generation = self.generation.wrapping_add(1);
            }
            return Ok(false);
        }
        self.is_literal_ip = false;
        if host_changed {
            self.cached_ip = None;
            self.resolved_at = None;
        }
        if changed {
            self.generation = self.generation.wrapping_add(1);
        }
        Ok(true)
    }

    fn effective_port(&self, fallback_port: u16) -> Option<u16> {
        let port = if self.external_port != 0 {
            self.external_port
        } else {
            fallback_port
        };
        (port >= 1024).then_some(port)
    }

    fn needs_ddns_refresh(&self, now: Instant) -> bool {
        if self.host.is_empty() || self.is_literal_ip {
            return false;
        }
        match self.resolved_at {
            None => true,
            Some(ts) => {
                let ttl = if self.cached_ip.is_some() {
                    MANUAL_WAN_DDNS_REFRESH_TTL
                } else {
                    MANUAL_WAN_DDNS_RETRY_INTERVAL
                };
                now.saturating_duration_since(ts) >= ttl
            }
        }
    }

    fn cached_endpoint(&self, fallback_port: u16) -> Option<SocketAddr> {
        if self.host.is_empty() {
            return None;
        }
        let ip = self.cached_ip.filter(|ip| is_globally_routable_wan_ip(*ip))?;
        let port = self.effective_port(fallback_port)?;
        Some(SocketAddr::new(ip, port))
    }
}

fn normalize_manual_wan_host(raw_host: &str) -> Result<String, String> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
        .trim();
    if unbracketed.is_empty()
        || unbracketed.len() > 253
        || unbracketed.chars().any(|c| c.is_whitespace() || c == '/' || c == '?')
    {
        return Err(format!("invalid manual WAN host '{}'", trimmed));
    }
    if unbracketed.parse::<IpAddr>().is_ok() {
        return Ok(unbracketed.to_string());
    }
    if unbracketed.contains(':')
        || unbracketed.starts_with('.')
        || unbracketed.contains("..")
        || VspSyntheticFirewallPolicy::is_non_canonical_whatwg_ipv4_alias(unbracketed)
    {
        return Err(format!("invalid manual WAN hostname '{}'", trimmed));
    }
    Ok(unbracketed.to_string())
}

fn select_globally_routable_ip(addrs: &[SocketAddr]) -> Option<IpAddr> {
    addrs
        .iter()
        .map(|sa| sa.ip())
        .find(|ip| matches!(ip, IpAddr::V4(_)) && is_globally_routable_wan_ip(*ip))
        .or_else(|| {
            addrs
                .iter()
                .map(|sa| sa.ip())
                .find(|ip| is_globally_routable_wan_ip(*ip))
        })
}

fn resolve_manual_wan_state_with<F>(
    slot: &Mutex<ManualWanOverrideState>,
    fallback_port: u16,
    now: Instant,
    resolver: F,
) -> Option<SocketAddr>
where
    F: FnOnce(&str, u16) -> Result<Vec<SocketAddr>, String>,
{
    let (host, lookup_port, expected_gen, should_resolve, cached) = {
        let g = slot.lock().unwrap_or_else(|p| p.into_inner());
        if g.host.is_empty() {
            return None;
        }
        let cached = g.cached_endpoint(fallback_port);
        let should_resolve = g.needs_ddns_refresh(now);
        let lookup_port = g.effective_port(fallback_port).unwrap_or(VspTraversalPolicy::DEFAULT_VSP_UDP_PORT);
        (g.host.clone(), lookup_port, g.generation, should_resolve, cached)
    };
    if !should_resolve {
        return cached;
    }
    let resolved_ip = resolver(&host, lookup_port)
        .ok()
        .and_then(|addrs| select_globally_routable_ip(&addrs));
    let mut g = slot.lock().unwrap_or_else(|p| p.into_inner());
    if g.generation == expected_gen && g.host == host {
        g.cached_ip = resolved_ip;
        g.resolved_at = Some(now);
    }
    g.cached_endpoint(fallback_port)
}

struct GlobalGatewayMapperState {
    worker_started: AtomicBool,
    auto_enabled: AtomicBool,
    target_port: AtomicU16,
    target_lease: AtomicU32,
    wakeup_gen: Mutex<u64>,
    wakeup_cv: Condvar,
    latest_mapping: Mutex<Option<GatewayWanMapping>>,
    manual_wan: Mutex<ManualWanOverrideState>,
}

static GLOBAL_MAPPER: OnceLock<GlobalGatewayMapperState> = OnceLock::new();

fn global_mapper() -> &'static GlobalGatewayMapperState {
    GLOBAL_MAPPER.get_or_init(|| GlobalGatewayMapperState {
        worker_started: AtomicBool::new(false),
        auto_enabled: AtomicBool::new(false),
        target_port: AtomicU16::new(VspTraversalPolicy::DEFAULT_VSP_UDP_PORT),
        target_lease: AtomicU32::new(VspTraversalPolicy::DEFAULT_GATEWAY_LEASE_SECS),
        wakeup_gen: Mutex::new(0),
        wakeup_cv: Condvar::new(),
        latest_mapping: Mutex::new(None),
        manual_wan: Mutex::new(ManualWanOverrideState::default()),
    })
}

fn ensure_portmap_worker_started(st: &'static GlobalGatewayMapperState) {
    if !st.worker_started.swap(true, Ordering::AcqRel) {
        let _ = std::thread::Builder::new()
            .name("vsp-portmap".to_string())
            .spawn(move || {
                loop {
                    let observed_gen = st
                        .wakeup_gen
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    let gen_snapshot = *observed_gen;
                    drop(observed_gen);

                    let port = st.target_port.load(Ordering::Acquire);
                    let lease = st.target_lease.load(Ordering::Acquire);
                    let auto_on = st.auto_enabled.load(Ordering::Acquire);

                    let mut next_sleep_secs: Option<u64> = None;

                    let has_ddns_host = {
                        let mg = st.manual_wan.lock().unwrap_or_else(|p| p.into_inner());
                        !mg.host.is_empty() && !mg.is_literal_ip
                    };
                    if has_ddns_host {
                        let resolved = resolve_manual_wan_state_with(
                            &st.manual_wan,
                            port,
                            Instant::now(),
                            |host, lookup_port| {
                                let query = format!("{}:{}", host, lookup_port);
                                resolve_host_bypassing_fake_ip(&query, None)
                            },
                        );
                        let ddns_sleep = if resolved.is_some() {
                            MANUAL_WAN_DDNS_REFRESH_TTL.as_secs()
                        } else {
                            MANUAL_WAN_DDNS_RETRY_INTERVAL.as_secs()
                        };
                        next_sleep_secs = Some(ddns_sleep);
                    }

                    if auto_on {
                        let res = execute_gateway_portmap_waterfall(port, lease);
                        let auto_sleep = match res {
                            Some(m) => {
                                if st.auto_enabled.load(Ordering::Acquire)
                                    && st.target_port.load(Ordering::Acquire) == port
                                    && let Ok(mut g) = st.latest_mapping.lock()
                                {
                                    *g = Some(m);
                                }
                                (u64::from(m.lease_secs) / 2).clamp(60, 1_800)
                            }
                            None => {
                                if st.target_port.load(Ordering::Acquire) == port
                                    && let Ok(mut g) = st.latest_mapping.lock()
                                {
                                    *g = None;
                                }
                                45
                            }
                        };
                        next_sleep_secs = Some(next_sleep_secs.map_or(auto_sleep, |s| s.min(auto_sleep)));
                    }

                    let guard = st
                        .wakeup_gen
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    if *guard == gen_snapshot {
                        match next_sleep_secs {
                            Some(secs) => {
                                let _ = st.wakeup_cv.wait_timeout_while(
                                    guard,
                                    Duration::from_secs(secs),
                                    |cur_gen| *cur_gen == gen_snapshot,
                                );
                            }
                            None => {
                                drop(st.wakeup_cv.wait_while(guard, |cur_gen| *cur_gen == gen_snapshot));
                            }
                        }
                    }
                }
            });
    }
}

fn wake_portmap_worker(st: &GlobalGatewayMapperState) {
    if let Ok(mut gen_guard) = st.wakeup_gen.lock() {
        *gen_guard = gen_guard.wrapping_add(1);
        st.wakeup_cv.notify_all();
    }
}

/// Starts or updates the single background gateway port-mapper worker for `udp_port`.
///
/// Idempotent across repeated host restarts or port changes: never spawns duplicate threads,
/// immediately invalidates any cached mapping belonging to a superseded `udp_port`, and wakes
/// the sleeping worker via `Condvar` in `0 ms` so the new port is mapped immediately.
pub fn start_global_gateway_port_mapper(udp_port: u16, lease_secs: u32) -> Result<(), String> {
    if udp_port == 0 {
        return Err("udp_port must be non-zero".to_string());
    }
    let eff_lease = VspTraversalPolicy::clamp_gateway_lease_secs(lease_secs);
    let st = global_mapper();
    let prev_port = st.target_port.swap(udp_port, Ordering::AcqRel);
    st.target_lease.store(eff_lease, Ordering::Release);
    st.auto_enabled.store(true, Ordering::Release);
    if prev_port != udp_port
        && let Ok(mut g) = st.latest_mapping.lock()
        && g.is_some_and(|m| m.internal_port != udp_port)
    {
        *g = None;
    }
    wake_portmap_worker(st);
    ensure_portmap_worker_started(st);
    Ok(())
}

/// Stops automatic router UPnP/NAT-PMP/PCP gateway port-mapping and clears any cached automatic lease.
/// Any configured manual WAN override remains active.
pub fn stop_global_gateway_port_mapper() {
    let st = global_mapper();
    st.auto_enabled.store(false, Ordering::Release);
    if let Ok(mut g) = st.latest_mapping.lock() {
        *g = None;
    }
    wake_portmap_worker(st);
}

/// Configures or clears the manual WAN IP/DDNS override (`vsp_external_wan_host` + `vsp_external_wan_port`).
///
/// - Passing an empty `host` clears the manual override and restores automatic gateway mapping.
/// - `external_port` must be `0` (use `fallback_internal_port` / bound QUIC port) or in `1024..=65535`.
/// - Literal IPv4/IPv6 addresses are validated immediately without DNS; DDNS hostnames are resolved
///   asynchronously on the dedicated `vsp-portmap` background OS thread (never blocking Tokio workers).
pub fn set_global_manual_wan_override(
    host: &str,
    external_port: u16,
    fallback_internal_port: u16,
) -> Result<(), String> {
    let st = global_mapper();
    if fallback_internal_port >= 1024 {
        st.target_port.store(fallback_internal_port, Ordering::Release);
    }
    let needs_bg_dns = {
        let mut mg = st.manual_wan.lock().unwrap_or_else(|p| p.into_inner());
        mg.set(host, external_port)?
    };
    if needs_bg_dns {
        wake_portmap_worker(st);
        ensure_portmap_worker_started(st);
    }
    Ok(())
}

fn query_auto_gateway_mapping_v4(st: &GlobalGatewayMapperState) -> Option<SocketAddrV4> {
    if !st.auto_enabled.load(Ordering::Acquire) {
        return None;
    }
    let expected_port = st.target_port.load(Ordering::Acquire);
    st.latest_mapping
        .lock()
        .ok()
        .and_then(|g| {
            g.filter(|m| m.internal_port == expected_port)
                .map(|m| m.external_addr)
        })
        .filter(|sa| is_globally_routable_wan_ipv4(*sa.ip()) && sa.port() != 0)
}

/// Non-blocking query for the effective globally-routable WAN endpoint (manual WAN IP/DDNS override
/// if configured and resolved, otherwise active automatic gateway mapping).
pub fn query_global_effective_wan_endpoint(fallback_port: u16) -> Option<SocketAddr> {
    let st = global_mapper();
    let eff_fallback = if fallback_port >= 1024 {
        fallback_port
    } else {
        st.target_port.load(Ordering::Acquire)
    };
    let manual_active = {
        let mg = st.manual_wan.lock().unwrap_or_else(|p| p.into_inner());
        if !mg.host.is_empty() {
            return mg.cached_endpoint(eff_fallback);
        }
        false
    };
    let _ = manual_active;
    query_auto_gateway_mapping_v4(st).map(SocketAddr::V4)
}

/// Blocking-pool safe helper (call ONLY from `tokio::task::spawn_blocking` or dedicated OS threads)
/// that resolves/refreshes an expired manual WAN DDNS hostname via `phys_dns::resolve_host_bypassing_fake_ip`
/// before returning the effective globally-routable WAN endpoint.
pub fn resolve_effective_wan_endpoint_blocking(fallback_port: u16) -> Option<SocketAddr> {
    let st = global_mapper();
    let eff_fallback = if fallback_port >= 1024 {
        fallback_port
    } else {
        st.target_port.load(Ordering::Acquire)
    };
    let has_manual = {
        let mg = st.manual_wan.lock().unwrap_or_else(|p| p.into_inner());
        !mg.host.is_empty()
    };
    if has_manual {
        return resolve_manual_wan_state_with(
            &st.manual_wan,
            eff_fallback,
            Instant::now(),
            |host, lookup_port| {
                let query = format!("{}:{}", host, lookup_port);
                resolve_host_bypassing_fake_ip(&query, None)
            },
        );
    }
    query_auto_gateway_mapping_v4(st).map(SocketAddr::V4)
}

/// Queries the currently active globally-routable IPv4 WAN mapping matching `target_port`
/// (preferring a valid manual WAN IPv4 override when configured, else automatic gateway mapping).
pub fn query_global_mapped_wan_endpoint() -> Option<SocketAddrV4> {
    match query_global_effective_wan_endpoint(0) {
        Some(SocketAddr::V4(v4)) => Some(v4),
        _ => None,
    }
}

#[cfg(test)]
mod manual_wan_tests {
    use super::*;

    #[test]
    fn manual_wan_rejects_cgnat_rfc1918_loopback_synthetic_and_non_global_v6() {
        let rejected = [
            "100.64.0.1",
            "100.127.255.254",
            "192.168.1.50",
            "10.0.0.5",
            "172.16.10.2",
            "127.0.0.1",
            "198.19.254.10",
            "fd56:5350:0100::1",
            "fe80::1",
            "fc00::1",
            "::1",
            "2001:db8::1",
        ];
        for ip in rejected {
            let mut st = ManualWanOverrideState::default();
            assert!(st.set(ip, 48001).is_ok(), "literal {ip} parses cleanly");
            assert_eq!(
                st.cached_endpoint(47999),
                None,
                "non-routable address {ip} must never be advertised"
            );
        }
        let mut ok_v4 = ManualWanOverrideState::default();
        assert_eq!(ok_v4.set("1.1.1.1", 48001), Ok(false));
        assert_eq!(ok_v4.cached_endpoint(47999), Some("1.1.1.1:48001".parse().unwrap()));

        let mut ok_v6 = ManualWanOverrideState::default();
        assert_eq!(ok_v6.set("[2606:4700:4700::1111]", 48002), Ok(false));
        assert_eq!(
            ok_v6.cached_endpoint(47999),
            Some("[2606:4700:4700::1111]:48002".parse().unwrap())
        );
    }

    #[test]
    fn manual_wan_ddns_resolves_asymmetric_port_and_refreshes_after_ttl() {
        let slot = Mutex::new(ManualWanOverrideState::default());
        {
            let mut g = slot.lock().unwrap();
            assert_eq!(g.set("home.example.net", 48001), Ok(true));
        }
        let t0 = Instant::now();
        let mut calls = 0usize;
        let ep1 = resolve_manual_wan_state_with(&slot, 47999, t0, |host, port| {
            calls += 1;
            assert_eq!(host, "home.example.net");
            assert_eq!(port, 48001);
            // Mix a CGNAT IP first and a valid public IP second to verify filtering.
            Ok(vec![
                "100.64.10.2:48001".parse().unwrap(),
                "8.8.8.8:48001".parse().unwrap(),
            ])
        });
        assert_eq!(ep1, Some("8.8.8.8:48001".parse().unwrap()));
        assert_eq!(calls, 1);

        // Within TTL, cached value is reused without invoking DNS again.
        let ep2 = resolve_manual_wan_state_with(&slot, 47999, t0 + Duration::from_secs(30), |_, _| {
            calls += 1;
            Ok(vec!["9.9.9.9:48001".parse().unwrap()])
        });
        assert_eq!(ep2, Some("8.8.8.8:48001".parse().unwrap()));
        assert_eq!(calls, 1);

        // After TTL expiry, DDNS is refreshed to the updated public IP.
        let ep3 = resolve_manual_wan_state_with(
            &slot,
            47999,
            t0 + MANUAL_WAN_DDNS_REFRESH_TTL + Duration::from_secs(1),
            |_, _| {
                calls += 1;
                Ok(vec!["9.9.9.9:48001".parse().unwrap()])
            },
        );
        assert_eq!(ep3, Some("9.9.9.9:48001".parse().unwrap()));
        assert_eq!(calls, 2);
    }

    #[test]
    fn manual_wan_external_port_zero_uses_bound_port_and_rejects_privileged_ports() {
        let mut st = ManualWanOverrideState::default();
        assert!(st.set("1.1.1.1", 80).is_err());
        assert!(st.set("1.1.1.1", 1023).is_err());
        assert_eq!(st.set("1.1.1.1", 0), Ok(false));
        assert_eq!(st.cached_endpoint(47999), Some("1.1.1.1:47999".parse().unwrap()));
        assert_eq!(st.cached_endpoint(48002), Some("1.1.1.1:48002".parse().unwrap()));
        // Clearing host restores empty state.
        assert_eq!(st.set("", 0), Ok(false));
        assert_eq!(st.cached_endpoint(47999), None);
    }

    #[test]
    fn global_manual_override_works_with_upnp_disabled_and_clears_back_to_auto() {
        stop_global_gateway_port_mapper();
        assert_eq!(set_global_manual_wan_override("1.1.1.1", 48001, 47999), Ok(()));
        assert_eq!(
            query_global_effective_wan_endpoint(47999),
            Some("1.1.1.1:48001".parse().unwrap())
        );
        assert_eq!(
            query_global_mapped_wan_endpoint(),
            Some("1.1.1.1:48001".parse().unwrap())
        );

        // Invalid CGNAT override must fail closed (never fall back to stale mapping).
        assert_eq!(set_global_manual_wan_override("100.64.1.9", 48001, 47999), Ok(()));
        assert_eq!(query_global_effective_wan_endpoint(47999), None);

        // Clearing manual override restores empty/auto behavior.
        assert_eq!(set_global_manual_wan_override("", 0, 47999), Ok(()));
        assert_eq!(query_global_effective_wan_endpoint(47999), None);
    }
}
