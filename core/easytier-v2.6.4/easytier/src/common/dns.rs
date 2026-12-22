use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::Context;
use hickory_proto::runtime::TokioRuntimeProvider;
use hickory_proto::xfer::Protocol;
use hickory_resolver::config::{LookupIpStrategy, NameServerConfig, ResolverConfig, ResolverOpts};
use hickory_resolver::name_server::{GenericConnector, TokioConnectionProvider};
use hickory_resolver::system_conf::read_system_conf;
use hickory_resolver::{Resolver, TokioResolver};
use once_cell::sync::Lazy;
use tokio::net::lookup_host;

use super::error::Error;

/// Returns `true` iff `ip` lies in the RFC 2544 `198.18.0.0/15` Fake-IP benchmark range
/// (including IPv4-mapped `::ffff:198.18.x.y` and RFC 6052 NAT64 `64:ff9b::198.18.x.y`).
#[inline]
pub fn is_fake_ip_addr(ip: IpAddr) -> bool {
    let v4_opt = match ip {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                Some(mapped)
            } else {
                let s = v6.segments();
                if (s[0] == 0x0064 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0])
                    || (s[0..6] == [0, 0, 0, 0, 0, 0] && !(s[6] == 0 && s[7] <= 1))
                {
                    let o = v6.octets();
                    Some(Ipv4Addr::new(o[12], o[13], o[14], o[15]))
                } else {
                    None
                }
            }
        }
    };
    v4_opt.is_some_and(|v4| {
        let o = v4.octets();
        o[0] == 198 && (o[1] == 18 || o[1] == 19)
    })
}

pub fn get_default_resolver_config() -> ResolverConfig {
    let mut default_resolve_config = ResolverConfig::new();
    for addr_str in ["223.5.5.5:53", "119.29.29.29:53", "1.1.1.1:53", "8.8.8.8:53"] {
        if let Ok(addr) = addr_str.parse() {
            default_resolve_config.add_name_server(NameServerConfig::new(addr, Protocol::Udp));
        }
    }
    default_resolve_config
}

fn build_tokio_resolver(
    custom_servers: &[SocketAddr],
    include_system_conf: bool,
) -> Arc<Resolver<GenericConnector<TokioRuntimeProvider>>> {
    let mut cfg = ResolverConfig::new();
    for &addr in custom_servers {
        if !include_system_conf && (is_fake_ip_addr(addr.ip()) || addr.ip().is_loopback()) {
            continue;
        }
        cfg.add_name_server(NameServerConfig::new(addr, Protocol::Udp));
        cfg.add_name_server(NameServerConfig::new(addr, Protocol::Tcp));
    }
    let mut opt = ResolverOpts::default();
    if include_system_conf && let Ok((sys_cfg, sys_opt)) = read_system_conf() {
        for ns in sys_cfg.name_servers() {
            if !is_fake_ip_addr(ns.socket_addr.ip()) {
                cfg.add_name_server(ns.clone());
            }
        }
        opt = sys_opt;
    }
    for ns in get_default_resolver_config().name_servers() {
        cfg.add_name_server(ns.clone());
    }
    opt.ip_strategy = LookupIpStrategy::Ipv4AndIpv6;
    let builder = TokioResolver::builder_with_config(cfg, TokioConnectionProvider::default())
        .with_options(opt);
    Arc::new(builder.build())
}

pub static ALLOW_USE_SYSTEM_DNS_RESOLVER: Lazy<AtomicBool> = Lazy::new(|| AtomicBool::new(true));

pub static RESOLVER: Lazy<arc_swap::ArcSwap<Resolver<GenericConnector<TokioRuntimeProvider>>>> =
    Lazy::new(|| arc_swap::ArcSwap::from(build_tokio_resolver(&[], true)));

static PUBLIC_DIRECT_RESOLVER: Lazy<
    arc_swap::ArcSwap<Resolver<GenericConnector<TokioRuntimeProvider>>>,
> = Lazy::new(|| arc_swap::ArcSwap::from(build_tokio_resolver(&[], false)));

pub fn set_custom_dns_servers(servers: Vec<SocketAddr>) {
    RESOLVER.store(build_tokio_resolver(&servers, true));
    PUBLIC_DIRECT_RESOLVER.store(build_tokio_resolver(&servers, false));
}

pub async fn resolve_txt_record(domain_name: &str) -> Result<String, Error> {
    let r = RESOLVER.load_full();
    let response = r
        .txt_lookup(domain_name)
        .await
        .with_context(|| format!("txt_lookup failed, domain_name: {}", domain_name))?;

    let txt_record = response
        .iter()
        .next()
        .with_context(|| format!("no txt record found, domain_name: {}", domain_name))?;

    let txt_data = String::from_utf8_lossy(&txt_record.txt_data()[0]);
    tracing::info!(?txt_data, ?domain_name, "get txt record");

    Ok(txt_data.to_string())
}

pub async fn socket_addrs(
    url: &url::Url,
    default_port_number: impl Fn() -> Option<u16>,
) -> Result<Vec<SocketAddr>, Error> {
    let host = url.host().ok_or(Error::InvalidUrl(url.to_string()))?;
    let port = url
        .port()
        .or_else(default_port_number)
        .ok_or(Error::InvalidUrl(url.to_string()))?;

    // if host is an ip address, return it directly
    match host {
        url::Host::Ipv4(ip) => return Ok(vec![SocketAddr::new(IpAddr::V4(ip), port)]),
        url::Host::Ipv6(ip) => return Ok(vec![SocketAddr::new(IpAddr::V6(ip), port)]),
        _ => {}
    }
    let host = host.to_string();
    if host.starts_with('.') || host.contains("..") {
        return Err(Error::InvalidUrl(url.to_string()));
    }
    if let Some(stripped_v4) = host.strip_suffix('.')
        && let Ok(v4) = stripped_v4.parse::<Ipv4Addr>()
    {
        return Ok(vec![SocketAddr::new(IpAddr::V4(v4), port)]);
    }
    let clean_domain = host.trim_end_matches('.');
    if !clean_domain.is_empty()
        && !clean_domain.contains(':')
        && clean_domain.parse::<Ipv4Addr>().is_err()
        && clean_domain.split('.').count() <= 4
        && clean_domain.split('.').all(|tok| {
            let b = tok.as_bytes();
            if b.len() >= 2 && b[0] == b'0' && (b[1] == b'x' || b[1] == b'X') {
                b[2..].iter().all(u8::is_ascii_hexdigit)
            } else {
                !b.is_empty() && b.iter().all(u8::is_ascii_digit)
            }
        })
    {
        return Err(Error::InvalidUrl(url.to_string()));
    }

    if ALLOW_USE_SYSTEM_DNS_RESOLVER.load(std::sync::atomic::Ordering::Relaxed) {
        let socket_addr = format!("{}:{}", host, port);
        match lookup_host(socket_addr).await {
            Ok(a) => {
                let clean: Vec<SocketAddr> = a.filter(|sa| !is_fake_ip_addr(sa.ip())).collect();
                if !clean.is_empty() {
                    tracing::debug!(?clean, "system dns lookup done");
                    return Ok(clean);
                }
                tracing::warn!(host = %host, "system dns returned only 198.18.0.0/15 Fake-IP; falling back to direct Hickory resolver");
            }
            Err(e) => {
                tracing::error!(?e, "system dns lookup failed");
            }
        }
    }

    if let Ok(ret) = RESOLVER.load_full().lookup_ip(&host).await {
        let clean: Vec<SocketAddr> = ret
            .iter()
            .filter(|&ip| !is_fake_ip_addr(ip))
            .map(|ip| SocketAddr::new(ip, port))
            .collect();
        if !clean.is_empty() {
            return Ok(clean);
        }
        tracing::warn!(host = %host, "system-seeded Hickory resolver returned only Fake-IP; falling back to pure public DNS");
    }

    let direct_ret = PUBLIC_DIRECT_RESOLVER
        .load_full()
        .lookup_ip(&host)
        .await
        .with_context(|| {
            format!(
                "hickory public direct dns lookup_ip failed, host: {}, port: {}",
                host, port
            )
        })?;
    let clean_direct: Vec<SocketAddr> = direct_ret
        .iter()
        .filter(|&ip| !is_fake_ip_addr(ip))
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    if clean_direct.is_empty() {
        return Err(anyhow::anyhow!(
            "dns lookup for {}:{} returned only 198.18.0.0/15 Fake-IP placeholders",
            host,
            port
        )
        .into());
    }
    Ok(clean_direct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use guarden::defer;

    #[test]
    fn test_is_fake_ip_addr_v4_mapped_and_rfc6052_nat64() {
        assert!(is_fake_ip_addr("198.18.0.42".parse().unwrap()));
        assert!(is_fake_ip_addr("198.19.255.1".parse().unwrap()));
        assert!(is_fake_ip_addr("::ffff:198.18.1.9".parse().unwrap()));
        assert!(is_fake_ip_addr("64:ff9b::198.19.2.3".parse().unwrap()));
        assert!(!is_fake_ip_addr("58.213.44.9".parse().unwrap()));
        assert!(!is_fake_ip_addr("64:ff9b::58.213.44.9".parse().unwrap()));
    }

    #[tokio::test]
    async fn test_socket_addrs() {
        let url = url::Url::parse("tcp://github-ci-test.easytier.cn:80").unwrap();
        let addrs = socket_addrs(&url, || Some(80)).await.unwrap();
        assert_eq!(2, addrs.len(), "addrs: {:?}", addrs);
        println!("addrs: {:?}", addrs);

        ALLOW_USE_SYSTEM_DNS_RESOLVER.store(false, std::sync::atomic::Ordering::Relaxed);
        defer!(
            ALLOW_USE_SYSTEM_DNS_RESOLVER.store(true, std::sync::atomic::Ordering::Relaxed);
        );
        let addrs = socket_addrs(&url, || Some(80)).await.unwrap();
        assert_eq!(2, addrs.len(), "addrs: {:?}", addrs);
        println!("addrs2: {:?}", addrs);
    }

    #[tokio::test]
    async fn socket_addrs_preserves_explicit_zero_port() {
        let cases = [
            ("ws://127.0.0.1:0", 80, 0),
            ("wss://127.0.0.1:0", 443, 0),
            ("ws://127.0.0.1", 80, 80),
            ("wss://127.0.0.1", 443, 443),
        ];

        for (raw_url, default_port, expected_port) in cases {
            let url = url::Url::parse(raw_url).unwrap();
            let addrs = socket_addrs(&url, || Some(default_port)).await.unwrap();
            assert_eq!(
                addrs,
                vec![SocketAddr::from(([127, 0, 0, 1], expected_port))]
            );
        }
    }
}
