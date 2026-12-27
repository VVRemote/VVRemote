//! Short-lived direct route hints for a paired controller. A probe does not
//! create a streaming connection. The stage still performs the full pinned handshake.
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::client::VibeQuicClient;
use crate::congestion::KeepAliveTier;
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::VibeIdentity;
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::phys_net::{bind_socket_to_physical_if, suppress_windows_udp_connreset};
use crate::stun_mux::{
    current_vp01_time_slot, derive_prflx_punch_token, probe_stun_on_bound_socket,
};
use crate::transport::VibeHybridUdpSocket;

pub const STAGE_HINT_ENV: &str = "VVREMOTE_PREPARED_PEER";
pub const ROUTE_LIFETIME: Duration = Duration::from_secs(20);
static STAGE_HINT_CONSUMED: AtomicBool = AtomicBool::new(false);

/// Own the probed port until launch to prevent accidental reuse by another socket.
pub struct PreparedRoute {
    socket: UdpSocket,
    hint: DirectHint,
    verified: Instant,
}

#[derive(Debug, Serialize, Deserialize)]
struct DirectHint {
    endpoint: String,
    address: SocketAddr,
    route: ControllerRoute,
    local_port: u16,
    rtt_ms: u32,
}

fn bind(route: ControllerRoute, target: SocketAddr, port: u16) -> Result<UdpSocket, String> {
    let mut local: SocketAddr = if target.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    }
    .parse()
    .unwrap();
    local.set_port(port);
    let sock = UdpSocket::bind(local).map_err(|e| e.to_string())?;
    suppress_windows_udp_connreset(&sock);
    match route {
        ControllerRoute::Direct { interface_index } => {
            bind_socket_to_physical_if(&sock, interface_index, target.is_ipv6())
                .map_err(|e| e.to_string())?
        }
        ControllerRoute::Socks5 { .. } => return Err("代理不使用直连预热".into()),
        ControllerRoute::System => {}
    }
    Ok(sock)
}

impl PreparedRoute {
    /// Called on a blocking worker, for one saved device only.
    pub fn probe(
        endpoint: &str,
        host: [u8; 32],
        client: &VibeIdentity,
        route: ControllerRoute,
    ) -> Result<Self, String> {
        route.validate()?;
        let iface = match route {
            ControllerRoute::Socks5 { .. } => return Err("代理不使用直连预热".into()),
            ControllerRoute::Direct { interface_index } => Some(interface_index),
            ControllerRoute::System => None,
        };
        if host == client.ed25519_pubkey {
            return Err("本机不参与预热".into());
        }
        let secret = client
            .derive_static_pair_punch_secret(&host)
            .ok_or("缺少配对信息")?;
        let token = derive_prflx_punch_token(&secret, current_vp01_time_slot());
        let mut families = [false; 2];
        // One request per address family. Never try guessed ports or unrelated peers.
        for address in resolve_host_bypassing_fake_ip(endpoint, iface)? {
            let kind = address.is_ipv6() as usize;
            if families[kind] || address.port() == 0 {
                continue;
            }
            families[kind] = true;
            let Ok(socket) = bind(route, address, 0) else {
                continue;
            };
            let Ok(reply) =
                probe_stun_on_bound_socket(&socket, address, token, Duration::from_millis(320))
            else {
                continue;
            };
            if !reply
                .prflx_echo
                .is_some_and(|echo| echo.punch_token == token && echo.flags & 0x80 != 0)
            {
                continue;
            }
            let local_port = socket.local_addr().map_err(|e| e.to_string())?.port();
            let hint = DirectHint {
                endpoint: endpoint.to_owned(),
                address,
                local_port,
                route,
                rtt_ms: reply.rtt_us.div_ceil(1000).clamp(1, u32::MAX as u64) as u32,
            };
            return Ok(Self {
                socket,
                hint,
                verified: Instant::now(),
            });
        }
        Err("没有可用的已配对直连地址".into())
    }

    pub fn is_fresh(&self) -> bool {
        self.verified.elapsed() < ROUTE_LIFETIME
    }

    pub fn matches(&self, endpoint: &str, route: ControllerRoute) -> bool {
        self.is_fresh()
            && self.hint.endpoint == endpoint
            && self.hint.route == route
            && self.socket.local_addr().is_ok()
    }

    pub fn rtt_ms(&self) -> u32 {
        self.hint.rtt_ms
    }

    pub fn address(&self) -> SocketAddr {
        self.hint.address
    }

    pub fn refresh_due(&self) -> bool {
        self.verified.elapsed() >= Duration::from_secs(14)
    }

    pub fn launch_hint(&self) -> Option<String> {
        serde_json::to_string(&self.hint).ok()
    }
}

async fn connect_prepared(
    hint: &DirectHint,
    client: &VibeIdentity,
    host: [u8; 32],
) -> Option<Result<VibeQuicClient, String>> {
    if hint.local_port < 1024 || hint.address.port() == 0 {
        return None;
    }
    let socket = bind(hint.route, hint.address, hint.local_port).ok()?;
    let base = VibeHybridUdpSocket::bind_hybrid(
        if hint.address.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        }
        .parse()
        .unwrap(),
        2,
    )
    .ok()?;
    base.adopt_physical_socket(socket).ok()?;
    // The adopted socket is already bound to the requested NIC. A second
    // binding would discard the warmed NAT mapping.
    let attempt = VibeQuicClient::connect_routed(
        base,
        hint.address,
        client,
        host,
        KeepAliveTier::ActiveStream,
        ControllerRoute::System,
    );
    // Only a transport timeout can retry the original address. A peer rejection
    // must be returned unchanged.
    tokio::time::timeout(
        Duration::from_millis((hint.rtt_ms as u64 * 6).clamp(650, 2000)),
        attempt,
    )
    .await
    .ok()
}

pub(crate) async fn connect_controller(
    endpoint: &str,
    client: &VibeIdentity,
    host: [u8; 32],
) -> Result<VibeQuicClient, String> {
    let route = ControllerRoute::current()?;
    if cfg!(not(target_os = "android"))
        && !matches!(route, ControllerRoute::Socks5 { .. })
        && !STAGE_HINT_CONSUMED.swap(true, Ordering::AcqRel)
        && let Ok(raw) = std::env::var(STAGE_HINT_ENV)
        && let Ok(hint) = serde_json::from_str::<DirectHint>(&raw)
        && hint.endpoint == endpoint
        && hint.route == route
        && let Some(outcome) = connect_prepared(&hint, client, host).await
    {
        return outcome;
    }
    let iface = if let ControllerRoute::Direct { interface_index } = route {
        Some(interface_index)
    } else {
        None
    };
    let server = if let Ok(addr) = endpoint.trim().parse::<SocketAddr>() {
        addr
    } else {
        let target = endpoint.to_owned();
        tokio::task::spawn_blocking(move || resolve_host_bypassing_fake_ip(&target, iface))
            .await
            .map_err(|e| e.to_string())??
            .into_iter()
            .next()
            .ok_or("无法解析远端主机")?
    };
    let primary = tokio::time::timeout(
        Duration::from_millis(3_500),
        VibeQuicClient::connect_pinned(server, client, host),
    )
    .await
    .map_err(|_| "QUIC 连接超时".to_string())
    .and_then(|res| res);
    match primary {
        Ok(connected) => Ok(connected),
        Err(err)
            if !matches!(route, ControllerRoute::Socks5 { .. })
                && !crate::ffi_vsp_ext::is_physical_lan_peer(server)
                && !err.contains("(-403)")
                && !err.contains("(-409)") =>
        {
            let lan_opt = tokio::task::spawn_blocking(move || {
                crate::lan_handover::discover_pinned_lan_socket_addr(
                    host,
                    Duration::from_millis(200),
                )
            })
            .await
            .ok()
            .flatten();
            if let Some(lan_addr) = lan_opt
                && let Ok(Ok(connected)) = tokio::time::timeout(
                    Duration::from_millis(2_000),
                    VibeQuicClient::connect_pinned(lan_addr, client, host),
                )
                .await
            {
                return Ok(connected);
            }
            Err(err)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::VibeQuicServer;
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::tests::build_test_bootstrap;

    #[test]
    fn expired_routes_and_other_interfaces_are_never_reused() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let endpoint = "127.0.0.1:47999";
        let hint = DirectHint {
            endpoint: endpoint.into(),
            address: endpoint.parse().unwrap(),
            route: ControllerRoute::System,
            local_port: socket.local_addr().unwrap().port(),
            rtt_ms: 1,
        };
        let mut route = PreparedRoute {
            socket,
            hint,
            verified: Instant::now(),
        };
        assert!(route.matches(endpoint, ControllerRoute::System));
        assert!(!route.matches("127.0.0.1:48000", ControllerRoute::System));
        assert!(!route.matches(endpoint, ControllerRoute::Direct { interface_index: 1 }));
        route.verified -= Duration::from_secs(15);
        assert!(route.refresh_due() && route.is_fresh());
        route.verified -= Duration::from_secs(6);
        assert!(!route.matches(endpoint, ControllerRoute::System));
    }

    // Run the receiving half in a separate process, just like the media
    // worker. Only a disposable test identity passes through its stdin pipe.
    #[cfg(not(target_os = "android"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn controller_worker_port_handoff() {
        use std::io::{Read, Write};
        use std::process::{Command, Stdio};
        const CHILD: &str = "VVREMOTE_TEST_PORT_HANDOFF";
        if std::env::var_os(CHILD).is_some() {
            let mut fixture = String::new();
            std::io::stdin().read_to_string(&mut fixture).unwrap();
            let (endpoint, peer, key): (String, [u8; 32], String) =
                serde_json::from_str(&fixture).unwrap();
            let client = VibeIdentity::from_pkcs8_hex("controller", &key).unwrap();
            let connection = connect_controller(&endpoint, &client, peer).await.unwrap();
            connection.fetch_bootstrap("").await.unwrap();
            tokio::time::sleep(Duration::from_millis(350)).await;
            connection.send_graceful_teardown().await.unwrap();
            return;
        }
        let id = VibeIdentity::generate("loopback").unwrap();
        let client = VibeIdentity::generate("controller").unwrap();
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client.ed25519_pubkey, PERM_ALL_DEFAULT);
        let address = server.local_addr().to_string();
        let warm = PreparedRoute::probe(
            &address,
            id.ed25519_pubkey,
            &client,
            ControllerRoute::System,
        )
        .unwrap();
        let port = warm.hint.local_port;
        let mut command = Command::new(std::env::current_exe().unwrap());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command
            .args([
                "--exact",
                "p2p_prewarm::tests::controller_worker_port_handoff",
            ])
            .env(CHILD, "1")
            .env(STAGE_HINT_ENV, warm.launch_hint().unwrap())
            .env(
                crate::controller_route::STAGE_ROUTE_ENV,
                serde_json::to_string(&ControllerRoute::System).unwrap(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        drop(warm);
        let input =
            serde_json::to_vec(&(address, id.ed25519_pubkey, client.pkcs8_der_hex())).unwrap();
        child.stdin.take().unwrap().write_all(&input).unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut observed = None;
        loop {
            if let Some(live) = server.state.active_connection.read().unwrap().as_ref() {
                observed = Some(live.conn.remote_address().port());
            }
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("local stage process did not complete");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(observed, Some(port));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn prepared_probe_leaves_active_session_intact_and_new_launch_reuses_udp_port() {
        let id = VibeIdentity::generate("test-host").unwrap();
        let device = VibeIdentity::generate("controller").unwrap();
        let first = VibeIdentity::generate("already-connected").unwrap();
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(device.ed25519_pubkey, PERM_ALL_DEFAULT);
        server.authorize_ed25519_pubkey(first.ed25519_pubkey, PERM_ALL_DEFAULT);
        let live = VibeQuicClient::connect_pinned(server.local_addr(), &first, id.ed25519_pubkey)
            .await
            .unwrap();
        live.fetch_bootstrap("").await.unwrap();
        let endpoint = server.local_addr().to_string();
        let warm = PreparedRoute::probe(
            &endpoint,
            id.ed25519_pubkey,
            &device,
            ControllerRoute::System,
        )
        .unwrap();
        assert!(warm.matches(&endpoint, ControllerRoute::System));
        assert!(!warm.matches(&endpoint, ControllerRoute::Direct { interface_index: 7 }));
        assert!(!warm.matches("changed-endpoint", ControllerRoute::System));
        let original_owner = server
            .state
            .active_connection
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .conn
            .stable_id();
        let status = VibeQuicClient::query_status(
            warm.address(),
            &device,
            id.ed25519_pubkey,
            ControllerRoute::System,
        )
        .await
        .unwrap();
        assert_eq!(status.host_name, build_test_bootstrap().host_name);
        assert_eq!(
            server
                .state
                .active_connection
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .conn
                .stable_id(),
            original_owner
        );
        assert!(server.pop_privacy_curtain_event().is_none());
        let unpaired = VibeIdentity::generate("not-paired").unwrap();
        assert!(
            VibeQuicClient::query_status(
                warm.address(),
                &unpaired,
                id.ed25519_pubkey,
                ControllerRoute::System
            )
            .await
            .is_err()
        );
        server.authorize_ed25519_pubkey(unpaired.ed25519_pubkey, crate::protocol::PERM_INPUT);
        assert!(
            VibeQuicClient::query_status(
                warm.address(),
                &unpaired,
                id.ed25519_pubkey,
                ControllerRoute::System
            )
            .await
            .is_err()
        );
        live.fetch_bootstrap("").await.unwrap();
        let hint: DirectHint = serde_json::from_str(&warm.launch_hint().unwrap()).unwrap();
        drop(warm);
        let next = connect_prepared(&hint, &device, id.ed25519_pubkey)
            .await
            .unwrap()
            .unwrap();
        next.fetch_bootstrap("").await.unwrap();
        {
            let active = server.state.active_connection.read().unwrap();
            assert_eq!(
                active.as_ref().unwrap().conn.remote_address().port(),
                hint.local_port
            );
        }
        next.send_graceful_teardown().await.unwrap();
    }
}
