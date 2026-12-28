//! Minimal UPnP IGD fallback for the optional port mapper.
mod route;
mod validation;

#[cfg(test)]
mod tests;

use super::{
    GatewayWanMapping, PortMapProtocol, UPNP_IGD_WAN_SERVICES, is_globally_routable_wan_ipv4,
};
use crate::phys_net::suppress_windows_udp_connreset;
use route::LanGateway;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::{Duration, Instant};
use validation::{ok_status, service_and_path, ssdp_location, valid_target, xml_tag};

/// Inspect a description without contacting the device. The mapper also checks
/// the absolute control URL against the router and port that served the XML.
pub fn select_upnp_igd_service_and_control_url(desc_xml: &str) -> Option<(&'static str, String)> {
    service_and_path(desc_xml, None)
}

struct Igd {
    lan: LanGateway,
    addr: SocketAddrV4,
}

impl Igd {
    fn discover(lan: LanGateway) -> Option<(Self, String)> {
        let sock = UdpSocket::bind((lan.local, 0)).ok()?;
        suppress_windows_udp_connreset(&sock);
        for target in [
            "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
            "urn:schemas-upnp-org:service:WANIPConnection:1",
            "urn:schemas-upnp-org:service:WANPPPConnection:1",
        ] {
            let msearch = format!(
                "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
                 MAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {target}\r\n\r\n"
            );
            let _ = sock.send_to(msearch.as_bytes(), "239.255.255.250:1900");
        }

        // Unrelated replies must neither end discovery nor extend its deadline.
        let deadline = Instant::now() + Duration::from_millis(450);
        let mut buf = [0u8; 1500];
        loop {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            sock.set_read_timeout(Some(remaining)).ok()?;
            let (n, sender) = sock.recv_from(&mut buf).ok()?;
            if let Some((addr, path)) = ssdp_location(lan, sender, &buf[..n]) {
                return Some((Self { lan, addr }, path));
            }
        }
    }

    fn exchange(&self, request: &str, timeout_ms: u64, limit: u64) -> Option<String> {
        let timeout = Duration::from_millis(timeout_ms);
        let mut stream = TcpStream::connect_timeout(&self.addr.into(), timeout).ok()?;
        if stream.local_addr().ok()?.ip() != IpAddr::V4(self.lan.local) {
            return None;
        }
        stream.set_read_timeout(Some(timeout)).ok()?;
        stream.set_write_timeout(Some(timeout)).ok()?;
        stream.write_all(request.as_bytes()).ok()?;
        let mut response = String::new();
        stream.take(limit).read_to_string(&mut response).ok()?;
        let (headers, body) = response.split_once("\r\n\r\n")?;
        ok_status(headers.lines().next()?).then(|| body.to_owned())
    }

    fn description(&self, path: &str) -> Option<String> {
        if !valid_target(path) {
            return None;
        }
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.addr
        );
        self.exchange(&request, 550, 48 * 1024)
    }

    fn soap_post(&self, path: &str, service: &str, action: &str, body_xml: &str) -> Option<String> {
        if !valid_target(path)
            || !UPNP_IGD_WAN_SERVICES.contains(&service)
            || !matches!(action, "GetExternalIPAddress" | "AddPortMapping")
        {
            return None;
        }
        let envelope = format!(
            "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
             s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>{body_xml}</s:Body></s:Envelope>"
        );
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n\
             SOAPAction: \"{service}#{action}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{envelope}",
            self.addr,
            envelope.len()
        );
        self.exchange(&request, 650, 16 * 1024)
    }
}

pub(super) fn try_minimal_upnp_igd(udp_port: u16, lease_secs: u32) -> Option<GatewayWanMapping> {
    let lan = LanGateway::current()?;
    let (igd, desc_path) = Igd::discover(lan)?;
    let desc_xml = igd.description(&desc_path)?;
    let (svc, ctrl_path) = service_and_path(&desc_xml, Some(igd.addr))?;
    let ext_xml = igd.soap_post(
        &ctrl_path,
        svc,
        "GetExternalIPAddress",
        &format!("<u:GetExternalIPAddress xmlns:u=\"{svc}\"></u:GetExternalIPAddress>"),
    )?;
    let ext_ip: Ipv4Addr = xml_tag(&ext_xml, "NewExternalIPAddress")?
        .trim()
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
        svc, udp_port, udp_port, lan.local, lease_secs
    );
    if igd
        .soap_post(&ctrl_path, svc, "AddPortMapping", &add_body)
        .is_none()
    {
        // IGDv1 routers may require an indefinite lease.
        let static_body = add_body.replace(
            &format!("<NewLeaseDuration>{lease_secs}</NewLeaseDuration>"),
            "<NewLeaseDuration>0</NewLeaseDuration>",
        );
        igd.soap_post(&ctrl_path, svc, "AddPortMapping", &static_body)?;
    }
    Some(GatewayWanMapping {
        protocol: PortMapProtocol::UpnpIgd,
        internal_port: udp_port,
        external_addr: SocketAddrV4::new(ext_ip, udp_port),
        lease_secs,
    })
}
