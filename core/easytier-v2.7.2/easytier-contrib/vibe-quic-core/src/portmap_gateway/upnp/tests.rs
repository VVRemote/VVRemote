//! Offline route, SSDP, and IGD description fixtures. No sockets or OS route queries.
use super::*;
use std::net::SocketAddr;

const LOCAL: Ipv4Addr = Ipv4Addr::new(192, 168, 3, 35);
const ROUTER: Ipv4Addr = Ipv4Addr::new(192, 168, 3, 46);
const LAN: LanGateway = LanGateway {
    local: LOCAL,
    router: ROUTER,
};
const IGD: SocketAddrV4 = SocketAddrV4::new(ROUTER, 5000);

#[test]
fn gateway_must_be_a_distinct_host_on_an_active_lan() {
    let lan = [(LOCAL, 28)];
    assert_eq!(LanGateway::on_lan(ROUTER, &lan), Some(LAN));
    for addr in [
        LOCAL,
        Ipv4Addr::LOCALHOST,
        Ipv4Addr::UNSPECIFIED,
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(192, 168, 3, 32),
        Ipv4Addr::new(192, 168, 3, 47),
        Ipv4Addr::new(192, 168, 3, 1),
        Ipv4Addr::new(192, 168, 3, 254),
    ] {
        assert_eq!(LanGateway::on_lan(addr, &lan), None);
    }
    assert_eq!(
        LanGateway::on_lan(ROUTER, &[(LOCAL, 28), (ROUTER, 24)]),
        None
    );
    assert_eq!(LanGateway::on_lan(ROUTER, &[]), None);
}

#[test]
fn os_route_fixtures_select_up_default_gateway_by_metric() {
    let router = u32::from_ne_bytes(ROUTER.octets());
    let routes = format!(
        "Iface Destination Gateway Flags RefCnt Use Metric Mask\n\
         lan0 00000000 0100000A 0203 0 0 1 00000000\n\
         lan0 00000000 0100000A 0002 0 0 2 00000000\n\
         lan0 00000000 0100000A 0003 0 0 5 00FFFFFF\n\
         lan0 00000000 0100000A 0003 0 0 30 00000000\n\
         lan1 00000000 {router:08X} 0003 0 0 20 00000000\n"
    );
    assert_eq!(route::linux_gateway(&routes), Some(ROUTER));
    assert_eq!(route::linux_gateway("Iface Destination Gateway"), None);
    let macos = format!("   route to: default\n  gateway: {ROUTER}\n interface: en0\n");
    assert_eq!(route::macos_gateway(&macos), Some(ROUTER));
    assert_eq!(route::macos_gateway("gateway: link#1\n"), None);
}

fn location(sender: Ipv4Addr, url: &str) -> Option<(SocketAddrV4, String)> {
    let response = format!("HTTP/1.1 200 OK\r\nLoCaTiOn: {url}\r\n\r\n");
    ssdp_location(LAN, SocketAddr::from((sender, 1900)), response.as_bytes())
}

#[test]
fn ssdp_requires_router_and_location_to_agree() {
    let url = format!("HTTP://{IGD}/root.xml?device=1");
    assert_eq!(
        location(ROUTER, &url),
        Some((IGD, "/root.xml?device=1".into()))
    );
    assert_eq!(
        location(ROUTER, &format!("http://{ROUTER}")),
        Some((SocketAddrV4::new(ROUTER, 80), "/".into()))
    );
    let other = Ipv4Addr::new(192, 168, 3, 40);
    assert_eq!(location(other, &url), None);
    assert_eq!(location(other, &format!("http://{other}/root.xml")), None);
    for host in [
        other.to_string(),
        LOCAL.to_string(),
        "router.local".into(),
        format!("{ROUTER}:0"),
        format!("{ROUTER}:65536"),
        format!("{ROUTER}:+80"),
    ] {
        assert_eq!(location(ROUTER, &format!("http://{host}/root.xml")), None);
    }
}

#[test]
fn ssdp_uses_only_one_location_header_of_a_success_response() {
    let sender = SocketAddr::from((ROUTER, 1900));
    let field = format!("LOCATION: http://{IGD}/root.xml");
    for message in [
        format!("HTTP/1.1 404 Not Found\r\n{field}\r\n\r\n"),
        format!("HTTP/1.1 200 OK\r\n{field}\r\n{field}\r\n\r\n"),
        format!("HTTP/1.1 200 OK\r\n\r\n{field}\r\n\r\n"),
        format!("HTTP/1.1 200 OK\r\n{field}"),
    ] {
        assert_eq!(ssdp_location(LAN, sender, message.as_bytes()), None);
    }
}

fn service(index: usize, url: &str) -> String {
    format!(
        "<service><serviceType>{}</serviceType><controlURL id=\"ctl\">{url}</controlURL></service>",
        UPNP_IGD_WAN_SERVICES[index]
    )
}

#[test]
fn control_paths_use_the_igd_description_origin() {
    for url in [
        "ctl/ip".to_owned(),
        "/ctl/ip".to_owned(),
        format!("http://{IGD}/ctl/ip"),
    ] {
        assert_eq!(
            service_and_path(&service(0, &url), Some(IGD)),
            Some((UPNP_IGD_WAN_SERVICES[0], "/ctl/ip".into()))
        );
    }
    for url in [
        format!("http://{ROUTER}:5001/ctl/ip"),
        format!("http://{LOCAL}:5000/ctl/ip"),
        format!("https://{IGD}/ctl/ip"),
        format!("//{IGD}/ctl/ip"),
    ] {
        assert_eq!(service_and_path(&service(0, &url), Some(IGD)), None);
    }
    let descriptions = format!("{}{}", service(2, "ctl/ppp"), service(0, "/ctl/ip"));
    assert_eq!(
        select_upnp_igd_service_and_control_url(&descriptions),
        Some((UPNP_IGD_WAN_SERVICES[0], "/ctl/ip".into()))
    );
}

#[test]
fn invalid_request_characters_are_rejected_before_normalization() {
    assert!(valid_target("/ctl/device%20name?wan=1"));
    for path in [
        "/ctl\r", "/ctl\n", "\r/ctl", "/c\ntl", "/c\rtl", "/c\tl", "/c tl", "/ctl\0", "/ctl%0a",
        "/ctl%0D", "/ctl%xy", "/ctl#id", "/ctl\\ip",
    ] {
        assert!(!valid_target(path));
        assert_eq!(
            select_upnp_igd_service_and_control_url(&service(2, path)),
            None
        );
        assert_eq!(location(ROUTER, &format!("http://{IGD}{path}")), None);
    }
}
