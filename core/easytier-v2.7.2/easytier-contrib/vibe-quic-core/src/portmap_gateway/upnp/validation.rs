//! Parse before formatting HTTP. Never resolve a host name, follow a redirect,
//! or use a control URL's authority to choose a different connection.
use super::{UPNP_IGD_WAN_SERVICES, route::LanGateway};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

pub(super) fn ok_status(line: &str) -> bool {
    let mut parts = line.split(' ');
    matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1")) && parts.next() == Some("200")
}

pub(super) fn ssdp_location(
    lan: LanGateway,
    sender: SocketAddr,
    packet: &[u8],
) -> Option<(SocketAddrV4, String)> {
    // Some IGDs reply from an ephemeral UDP port. The IP must be the actual router.
    let SocketAddr::V4(sender) = sender else {
        return None;
    };
    if *sender.ip() != lan.router || sender.port() == 0 {
        return None;
    }
    let text = std::str::from_utf8(packet).ok()?;
    let (headers, _) = text.split_once("\r\n\r\n")?;
    let mut lines = headers.split("\r\n");
    if !ok_status(lines.next()?) {
        return None;
    }
    let mut location = None;
    for line in lines {
        if line.contains(['\r', '\n']) || line.starts_with([' ', '\t']) {
            return None;
        }
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("location") {
            if location.is_some() {
                return None;
            }
            location = Some(value.trim_matches([' ', '\t']));
        }
    }
    let (addr, path) = http_url(location?)?;
    (*addr.ip() == lan.router).then_some((addr, path))
}

// Keep the raw path and query. Reject controls and whitespace before any URL
// normalization, including when XML wraps a controlURL in line breaks.
pub(super) fn valid_target(path: &str) -> bool {
    if !path.starts_with('/') || path.starts_with("//") {
        return false;
    }
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hex = |b: u8| char::from(b).to_digit(16);
            let (Some(high), Some(low)) = (bytes.next().and_then(hex), bytes.next().and_then(hex))
            else {
                return false;
            };
            if matches!((high << 4) | low, 0..=31 | 127) {
                return false;
            }
        } else if !byte.is_ascii_alphanumeric() && !b"-._~!$&'()*+,;=:@/?".contains(&byte) {
            return false;
        }
    }
    true
}

fn http_url(raw: &str) -> Option<(SocketAddrV4, String)> {
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let (authority, suffix) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let (host, port) = match authority.split_once(':') {
        Some((host, digits)) if digits.bytes().all(|b| b.is_ascii_digit()) => {
            (host, digits.parse::<u16>().ok()?)
        }
        Some(_) => return None,
        None => (authority, 80),
    };
    let ip = host.parse::<Ipv4Addr>().ok()?;
    if !ip.is_private() || port == 0 {
        return None;
    }
    let path = origin_path(suffix)?;
    Some((SocketAddrV4::new(ip, port), path))
}

fn origin_path(raw: &str) -> Option<String> {
    let path = if raw.starts_with('/') {
        raw.to_owned()
    } else {
        format!("/{raw}")
    };
    valid_target(&path).then_some(path)
}

fn control_path(raw: &str, expected: Option<SocketAddrV4>) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if raw.split(['/', '?']).next()?.contains(':') {
        let (addr, path) = http_url(raw)?;
        return expected.is_none_or(|origin| origin == addr).then_some(path);
    }
    origin_path(raw)
}

pub(super) fn xml_tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let value = xml
        .split(&open)
        .skip(1)
        .find(|suffix| suffix.starts_with('>') || suffix.starts_with(char::is_whitespace))?
        .split_once('>')?
        .1;
    Some(value.split_once(&format!("</{name}>"))?.0)
}

pub(super) fn service_and_path(
    desc: &str,
    expected: Option<SocketAddrV4>,
) -> Option<(&'static str, String)> {
    for service in UPNP_IGD_WAN_SERVICES {
        for entry in desc.split_terminator("</service>") {
            if xml_tag(entry, "serviceType").map(str::trim) == Some(service)
                && let Some(path) =
                    xml_tag(entry, "controlURL").and_then(|url| control_path(url, expected))
            {
                return Some((service, path));
            }
        }
    }
    None
}
