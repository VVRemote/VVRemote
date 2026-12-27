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
    connect_controller_any(&[endpoint.to_owned()], client, host).await
}

pub(crate) async fn connect_controller_any(
    endpoints: &[String],
    client: &VibeIdentity,
    host: [u8; 32],
) -> Result<VibeQuicClient, String> {
    if host == client.ed25519_pubkey {
        return Err(crate::protocol::VibeError::SelfLoopbackForbidden.to_string());
    }
    let route = ControllerRoute::current()?;
    if cfg!(not(target_os = "android"))
        && !matches!(route, ControllerRoute::Socks5 { .. })
        && !STAGE_HINT_CONSUMED.swap(true, Ordering::AcqRel)
        && let Ok(raw) = std::env::var(STAGE_HINT_ENV)
        && let Ok(hint) = serde_json::from_str::<DirectHint>(&raw)
        && endpoints.first().is_some_and(|first| hint.endpoint == first.as_str())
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
    let mut addrs: Vec<SocketAddr> = Vec::with_capacity(endpoints.len());
    let mut last_resolve_err: Option<String> = None;
    for raw in endpoints {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(addr) = trimmed.parse::<SocketAddr>() {
            if !addrs.contains(&addr) {
                addrs.push(addr);
            }
            continue;
        }
        let target = trimmed.to_owned();
        match tokio::task::spawn_blocking(move || resolve_host_bypassing_fake_ip(&target, iface))
            .await
        {
            Ok(Ok(resolved)) => {
                for addr in resolved {
                    if !addrs.contains(&addr) {
                        addrs.push(addr);
                    }
                }
            }
            Ok(Err(e)) => last_resolve_err = Some(e),
            Err(e) => last_resolve_err = Some(e.to_string()),
        }
    }
    if addrs.is_empty() {
        return Err(last_resolve_err.unwrap_or_else(|| "无法解析远端主机".to_string()));
    }
    let primary = tokio::time::timeout(
        Duration::from_millis(3_500),
        VibeQuicClient::connect_routed_any(
            &addrs,
            client,
            host,
            KeepAliveTier::ActiveStream,
            route,
        ),
    )
    .await
    .map_err(|_| "QUIC 连接超时".to_string())
    .and_then(|res| res);
    match primary {
        Ok(connected) => Ok(connected),
        Err(err)
            if !matches!(route, ControllerRoute::Socks5 { .. })
                && !addrs.iter().all(|a| crate::ffi_vsp_ext::is_physical_lan_peer(*a))
                && !crate::client::is_fatal_connect_error(&err) =>
        {
            // Run LAN discovery at most once per connect_controller_any() call when all candidates fail.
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
                && !addrs.contains(&lan_addr)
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
        let active = server.state.active_connection.read().unwrap();
        assert_eq!(
            active.as_ref().unwrap().conn.remote_address().port(),
            hint.local_port
        );
        drop(active);
        next.send_graceful_teardown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connect_controller_any_races_past_blackhole_under_600ms() {
        let host_id = VibeIdentity::generate("race-host").unwrap();
        let client_id = VibeIdentity::generate("race-client").unwrap();
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

        // Silent UDP sink that never responds (guarantees real blackhole stall even without WAN route).
        let blackhole = UdpSocket::bind("127.0.0.1:0").unwrap();
        let endpoints = vec![
            blackhole.local_addr().unwrap().to_string(),
            server.local_addr().to_string(),
        ];

        let started = Instant::now();
        let client = connect_controller_any(&endpoints, &client_id, host_id.ed25519_pubkey)
            .await
            .expect("connect_controller_any must succeed via live index-1 candidate");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(600),
            "expected race to succeed within 600 ms, took {:?}",
            elapsed
        );
        let boot = client.fetch_bootstrap("").await.unwrap();
        assert_eq!(boot.host_name, build_test_bootstrap().host_name);
        client.send_graceful_teardown().await.unwrap();
        drop(blackhole);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connect_controller_any_two_live_servers_launches_only_once() {
        let host_id = VibeIdentity::generate("dual-live-host").unwrap();
        let client_id = VibeIdentity::generate("dual-live-client").unwrap();
        let server_a = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        let server_b = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        server_a.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
        server_b.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

        let endpoints = vec![
            server_a.local_addr().to_string(),
            server_b.local_addr().to_string(),
        ];
        let client = connect_controller_any(&endpoints, &client_id, host_id.ed25519_pubkey)
            .await
            .expect("connect_controller_any must succeed with two live servers");
        let _ = client.fetch_bootstrap("").await.unwrap();
        let req = crate::protocol::StartSessionRequest {
            app_id: 1,
            width: 1920,
            height: 1080,
            fps_x100: 6000,
            codec: crate::media_caps::CODEC_H264,
            target_max_bitrate_kbps: 20_000,
            min_floor_bitrate_kbps: 1_500,
            audio_channels: 2,
            ..Default::default()
        };
        let resp = client.start_session(&req).await.unwrap();
        assert!(resp.accepted);

        // Exactly one server must hold the launched session; the other must not have launched.
        let a_launched = server_a
            .state
            .streaming_client()
            .is_some_and(|c| c.media_session_id.load(Ordering::Acquire) > 0);
        let b_launched = server_b
            .state
            .streaming_client()
            .is_some_and(|c| c.media_session_id.load(Ordering::Acquire) > 0);
        assert_ne!(
            a_launched, b_launched,
            "StartSessionRequest must run on exactly one server (a={a_launched}, b={b_launched})"
        );
        // Winning connection must still be active and not evicted.
        assert!(client.connection.close_reason().is_none());
        client.send_graceful_teardown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connect_controller_any_403_aborts_immediately_without_trying_next_candidate() {
        let host_id = VibeIdentity::generate("auth-host").unwrap();
        let wrong_host_id = VibeIdentity::generate("wrong-host").unwrap();
        let client_id = VibeIdentity::generate("auth-client").unwrap();
        // Candidate 0 presents a mismatched Ed25519 certificate -> TLS pin rejection (-403).
        let mismatch_server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            wrong_host_id,
            build_test_bootstrap(),
        )
        .unwrap();
        // Candidate 1 is the real pinned host that would accept client_id if dialed.
        let accepting_server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        accepting_server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

        let endpoints = vec![
            mismatch_server.local_addr().to_string(),
            accepting_server.local_addr().to_string(),
        ];
        let started = Instant::now();
        let err = match connect_controller_any(&endpoints, &client_id, host_id.ed25519_pubkey).await
        {
            Ok(_) => panic!("expected -403 rejection from candidate 0"),
            Err(e) => e,
        };
        assert!(
            crate::ffi_abr::is_connect_error_security_rejection(&err),
            "expected security rejection (-403), got: {err}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "expected immediate abort on -403, took {:?}",
            started.elapsed()
        );
        assert!(
            accepting_server.state.active_connection.read().unwrap().is_none(),
            "candidate 1 must never be connected after -403 on candidate 0"
        );

        // Also verify server-side ApplicationClosed(403) on unauthorized client never dials candidate 1.
        let unauth_server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        let endpoints2 = vec![
            unauth_server.local_addr().to_string(),
            accepting_server.local_addr().to_string(),
        ];
        let client = connect_controller_any(&endpoints2, &client_id, host_id.ed25519_pubkey)
            .await
            .expect("transport connects to candidate 0 before server closes with 403");
        let boot_err = client
            .fetch_bootstrap("")
            .await
            .expect_err("unauthorized client must be rejected with 403 on bootstrap");
        assert!(
            crate::ffi_abr::is_connect_error_security_rejection(&boot_err),
            "expected security rejection on bootstrap, got: {boot_err}"
        );
        assert!(
            accepting_server.state.active_connection.read().unwrap().is_none(),
            "candidate 1 must never be connected after candidate 0 responds"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connect_controller_any_409_self_loopback_aborts_immediately() {
        let id = VibeIdentity::generate("self-host").unwrap();
        let endpoints = vec!["192.0.2.1:47999".to_string(), "127.0.0.1:47999".to_string()];
        let err = match connect_controller_any(&endpoints, &id, id.ed25519_pubkey).await {
            Ok(_) => panic!("self-loopback must fail"),
            Err(e) => e,
        };
        assert!(
            crate::ffi_abr::is_connect_error_self_loopback(&err),
            "expected -409 self-loopback error, got: {err}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "latency benchmark harness (~25s); run with --ignored --nocapture"]
    async fn benchmark_sequential_vs_raced_connect_and_file_reuse() {
        use crate::file_transfer::{StandaloneFileSession, client_list_dir_json};

        fn percentile(sorted: &[u128], pct: usize) -> u128 {
            let idx = ((sorted.len() * pct).saturating_sub(1)) / 100;
            sorted[idx.min(sorted.len() - 1)]
        }

        let host_id = VibeIdentity::generate("bench-host").unwrap();
        let client_id = VibeIdentity::generate("bench-client").unwrap();
        let server = VibeQuicServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            host_id.clone(),
            build_test_bootstrap(),
        )
        .unwrap();
        server.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);

        // Silent UDP blackhole guarantees genuine silent packet drop (3,500ms timeout)
        // regardless of whether the host has a default route for RFC 5737 192.0.2.1.
        let blackhole_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let blackhole_addr = blackhole_sock.local_addr().unwrap();
        let live_addr = server.local_addr();
        let endpoints = vec![blackhole_addr.to_string(), live_addr.to_string()];

        // 1. Baseline stream connect: sequential connect_controller(dead) -> connect_controller(live).
        let mut baseline_stream_ms = Vec::new();
        for _ in 0..3 {
            let t0 = Instant::now();
            let _ = connect_controller(&endpoints[0], &client_id, host_id.ed25519_pubkey).await;
            let cli = connect_controller(&endpoints[1], &client_id, host_id.ed25519_pubkey)
                .await
                .unwrap();
            baseline_stream_ms.push(t0.elapsed().as_millis());
            let _ = cli.send_graceful_teardown().await;
        }
        baseline_stream_ms.sort();

        // 2. Post-fix stream connect: connect_controller_any(&[dead, live]).
        let mut raced_stream_ms = Vec::new();
        for _ in 0..5 {
            let t0 = Instant::now();
            let cli = connect_controller_any(&endpoints, &client_id, host_id.ed25519_pubkey)
                .await
                .unwrap();
            raced_stream_ms.push(t0.elapsed().as_millis());
            let _ = cli.send_graceful_teardown().await;
        }
        raced_stream_ms.sort();

        // 3. Baseline 5 lobby folder listings: sequential connect(dead 3500ms timeout) -> connect(live) -> list -> close, x5.
        let t_base_files = Instant::now();
        let mut base_handshakes = 0usize;
        for _ in 0..5 {
            let _ = tokio::time::timeout(
                Duration::from_millis(3_500),
                StandaloneFileSession::connect(
                    blackhole_addr,
                    &client_id,
                    host_id.ed25519_pubkey,
                    ControllerRoute::System,
                ),
            )
            .await;
            let fs = StandaloneFileSession::connect(
                live_addr,
                &client_id,
                host_id.ed25519_pubkey,
                ControllerRoute::System,
            )
            .await
            .unwrap();
            base_handshakes += 1;
            let _ = client_list_dir_json(&fs.connection, "").await.unwrap();
            fs.close();
        }
        let baseline_5_listings_ms = t_base_files.elapsed().as_millis();

        // 4. Post-fix 5 lobby folder listings: 1x StandaloneFileSession::connect_any + 5 reused listings.
        let t_raced_files = Instant::now();
        let fs = StandaloneFileSession::connect_any(
            &[blackhole_addr, live_addr],
            &client_id,
            host_id.ed25519_pubkey,
            ControllerRoute::System,
        )
        .await
        .unwrap();
        let raced_handshakes = 1usize;
        for _ in 0..5 {
            let _ = client_list_dir_json(&fs.connection, "").await.unwrap();
        }
        let raced_5_listings_ms = t_raced_files.elapsed().as_millis();
        fs.close();

        println!(
            "BENCHMARK RESULTS:\n  baseline_stream_ms={:?} (p50={}ms, p95={}ms)\n  raced_stream_ms={:?} (p50={}ms, p95={}ms)\n  baseline_5_listings={}ms (handshakes={})\n  raced_5_listings={}ms (handshakes={})",
            baseline_stream_ms,
            percentile(&baseline_stream_ms, 50),
            percentile(&baseline_stream_ms, 95),
            raced_stream_ms,
            percentile(&raced_stream_ms, 50),
            percentile(&raced_stream_ms, 95),
            baseline_5_listings_ms,
            base_handshakes,
            raced_5_listings_ms,
            raced_handshakes,
        );

        assert!(percentile(&baseline_stream_ms, 95) >= 3_500);
        assert!(percentile(&raced_stream_ms, 95) < 600);
        assert!(baseline_5_listings_ms >= 17_500);
        assert!(raced_5_listings_ms < 700);
        assert_eq!(raced_handshakes, 1);
        drop(blackhole_sock);
    }
}
