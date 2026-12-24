use super::*;
use crate::android_diagnostics::SecretRedactor;
use bytes::Bytes;
use easytier::{
    common::config::{
        ConfigLoader as _, NetworkIdentity, PortForwardConfig, TomlConfigLoader, gen_default_flags,
    },
    tokio,
};
use std::ffi::{CStr, CString, c_char};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::ptr;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub(crate) static FFI_TEST_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn read_c_string_and_free(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        free_string(p);
        s
    }
}

pub(crate) fn read_last_err() -> String {
    unsafe {
        let mut p: *const c_char = ptr::null();
        get_error_msg(&mut p);
        read_c_string_and_free(p)
    }
}

fn read_last_err_json() -> String {
    unsafe {
        let mut p: *const c_char = ptr::null();
        get_last_error_json(&mut p);
        read_c_string_and_free(p)
    }
}

fn pick_free_loopback_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn test_peer_pipe_config_self_loop_sanitization_and_headless_builder() {
    let mut empty_inst = PeerPipeConfig {
        instance_name: "   ".to_string(),
        hostname: "noir-phone".to_string(),
        network_name: "vsp-mesh".to_string(),
        ..Default::default()
    };
    assert!(empty_inst.validate_and_sanitize().is_err());

    let mut empty_net = PeerPipeConfig {
        instance_name: "vvremote-pipe".to_string(),
        hostname: "noir-phone".to_string(),
        network_name: "".to_string(),
        ..Default::default()
    };
    assert!(empty_net.validate_and_sanitize().is_err());

    let mut cfg = PeerPipeConfig {
        instance_name: "vvremote-pipe".to_string(),
        hostname: "vvremote-test".to_string(),
        network_name: "vsp-home-mesh".to_string(),
        network_secret: "PipeSecret#2026".to_string(),
        listen_port: 22020,
        bootstrap_peers: vec![
            "udp://127.0.0.1:22020".to_string(),
            "udp://127.99.88.77:11010".to_string(),
            "udp://[::1]:11010".to_string(),
            "tcp://0.0.0.0:11010".to_string(),
            "udp://[::ffff:127.0.0.1]:11010".to_string(),
            "udp://localhost:11010".to_string(),
            "udp://203.0.113.45:11010".to_string(),
            "wss://relay.example.com:443/ws".to_string(),
        ],
        enable_ipv6: true,
        enable_upnp: false,
        need_p2p: true,
        sym_hole_punching: true,
        latency_first: true,
        strict_p2p_only: false,
    };

    let stripped = cfg
        .validate_and_sanitize()
        .expect("validate_and_sanitize should succeed");
    assert_eq!(stripped, 6);
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "udp://203.0.113.45:11010".to_string(),
            "wss://relay.example.com/ws".to_string(),
        ]
    );

    let toml_cfg = cfg.build_toml_config().expect("build_toml_config must succeed");
    let flags = toml_cfg.get_flags();
    assert!(flags.no_tun);
    assert!(flags.need_p2p && !flags.disable_p2p && !flags.disable_udp_hole_punching);
    let forced_relay = PeerPipeConfig { need_p2p: false, ..cfg.clone() };
    let relay = forced_relay.build_toml_config().unwrap().get_flags();
    assert!(!relay.need_p2p && relay.disable_p2p);
    assert!(relay.disable_udp_hole_punching && relay.disable_tcp_hole_punching);
    assert!(relay.disable_sym_hole_punching && !relay.disable_relay_data);
    assert!(!flags.use_smoltcp);
    assert!(!toml_cfg.get_dhcp());
    assert!(toml_cfg.get_ipv4().is_none());
    assert!(flags.enable_encryption);
    assert_eq!(flags.encryption_algorithm, "aes-gcm");
    let net_ident = toml_cfg.get_network_identity();
    assert_eq!(net_ident.network_name, "vsp-home-mesh");
    assert!(!net_ident.network_secret.unwrap_or_default().is_empty());
    assert_eq!(flags.data_compress_algo, 1);
    assert!(!flags.enable_kcp_proxy);
    assert!(flags.disable_kcp_input);
    assert!(!flags.enable_quic_proxy);
    assert!(flags.disable_quic_input);
    assert!(!flags.enable_exit_node);
    assert!(toml_cfg.get_port_forwards().is_empty());
    assert!(toml_cfg.get_proxy_cidrs().is_empty());
    assert!(toml_cfg.get_tcp_whitelist().is_empty());
    assert!(toml_cfg.get_udp_whitelist().is_empty());
    assert!(toml_cfg.get_acl().is_none());

    let valid_json = serde_json::to_string(&cfg).unwrap();
    let valid_c = CString::new(valid_json).unwrap();
    unsafe {
        assert_eq!(easytier_pipe_validate_json(valid_c.as_ptr()), 0);
    }
}

#[test]
fn test_udp_socket_df_options_and_dual_raw_pipe_1350b_vsp_and_emsgsize() {
    let _serial = FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    #[cfg(unix)]
    rt.block_on(async {
        use easytier::tunnel::udp::configure_udp_socket_df;
        use std::os::fd::AsRawFd;

        let sock_v4 = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        configure_udp_socket_df(&sock_v4);
        unsafe {
            let mut val: easytier::nix::libc::c_int = 0;
            let mut len =
                std::mem::size_of::<easytier::nix::libc::c_int>() as easytier::nix::libc::socklen_t;
            let rc = easytier::nix::libc::getsockopt(
                sock_v4.as_raw_fd(),
                easytier::nix::libc::IPPROTO_IP,
                easytier::nix::libc::IP_MTU_DISCOVER,
                (&mut val as *mut easytier::nix::libc::c_int).cast(),
                &mut len,
            );
            assert_eq!(rc, 0);
            assert!(
                val == easytier::nix::libc::IP_PMTUDISC_PROBE
                    || val == easytier::nix::libc::IP_PMTUDISC_DO
            );
        }

        if let Ok(sock_v6) = tokio::net::UdpSocket::bind("[::1]:0").await {
            configure_udp_socket_df(&sock_v6);
            unsafe {
                let mut df6: easytier::nix::libc::c_int = 0;
                let mut len = std::mem::size_of::<easytier::nix::libc::c_int>()
                    as easytier::nix::libc::socklen_t;
                let rc = easytier::nix::libc::getsockopt(
                    sock_v6.as_raw_fd(),
                    easytier::nix::libc::IPPROTO_IPV6,
                    62,
                    (&mut df6 as *mut easytier::nix::libc::c_int).cast(),
                    &mut len,
                );
                assert_eq!(rc, 0);
                assert_eq!(df6, 1);
            }
        }
    });

    let cfg_a = PeerPipeConfig {
        instance_name: "vsp-pipe-alpha".to_string(),
        hostname: "vibepollo-host".to_string(),
        network_name: "vsp-lan-test".to_string(),
        network_secret: "SharedMeshToken#A1".to_string(),
        bootstrap_peers: Vec::new(),
        listen_port: 0,
        enable_ipv6: false,
        enable_upnp: false,
        need_p2p: true,
        sym_hole_punching: true,
        latency_first: true,
        strict_p2p_only: false,
    };

    let (handle_a, pipe_a) = start_raw_pipe(cfg_a).expect("failed to start pipe_a");
    let port_a = pipe_a.local_udp_port();
    assert!(port_a > 0);

    let mut peer_url = url::Url::parse("udp://127.0.0.1:0").unwrap();
    peer_url.set_port(Some(port_a)).unwrap();

    let cfg_b = PeerPipeConfig {
        instance_name: "vsp-pipe-beta".to_string(),
        hostname: "vvremote-client".to_string(),
        network_name: "vsp-lan-test".to_string(),
        network_secret: "SharedMeshToken#A1".to_string(),
        bootstrap_peers: vec![peer_url.to_string()],
        listen_port: 0,
        enable_ipv6: false,
        enable_upnp: false,
        need_p2p: true,
        sym_hole_punching: true,
        latency_first: true,
        strict_p2p_only: false,
    };

    let cfg_b_json = CString::new(serde_json::to_string(&cfg_b).unwrap()).unwrap();
    let handle_b_i64 = unsafe { easytier_pipe_start_json(cfg_b_json.as_ptr()) };
    assert!(handle_b_i64 > 0, "easytier_pipe_start_json failed: {}", read_last_err());
    let handle_b = handle_b_i64 as u64;
    let pipe_b = get_raw_pipe(handle_b).expect("pipe_b must be registered");
    assert!(active_default_raw_pipe().is_some());

    let peer_id_a = pipe_a.my_peer_id();
    let peer_id_b = pipe_b.my_peer_id();
    assert_ne!(peer_id_a, peer_id_b);

    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if pipe_a.classify_peer_path(peer_id_b) == Some(RawPeerLinkKind::PunchedP2p)
            && pipe_b.classify_peer_path(peer_id_a) == Some(RawPeerLinkKind::PunchedP2p)
        {
            break;
        }
        pipe_a.refresh_topology();
        pipe_b.refresh_topology();
        std::thread::sleep(Duration::from_millis(50));
    }

    assert_eq!(pipe_a.classify_peer_path(peer_id_b), Some(RawPeerLinkKind::PunchedP2p));
    assert_eq!(pipe_b.classify_peer_path(peer_id_a), Some(RawPeerLinkKind::PunchedP2p));
    assert!(
        pipe_a
            .reachable_peers()
            .iter()
            .any(|p| p.peer_id == peer_id_b && p.link_kind == RawPeerLinkKind::PunchedP2p)
    );

    unsafe {
        let mut status_ptr: *const c_char = ptr::null();
        assert_eq!(easytier_pipe_status_json(handle_a, &mut status_ptr), 0);
        let status_str = read_c_string_and_free(status_ptr);
        let report: RawPipeStatusReport = serde_json::from_str(&status_str).unwrap();
        assert_eq!(report.my_peer_id, peer_id_a);
        assert!(report.running);
        assert!(report.reachable_peers.iter().any(|p| p.peer_id == peer_id_b));
    }

    let frame_a_to_b: Vec<u8> = (0..1350).map(|i| ((i * 7 + 3) & 0xFF) as u8).collect();
    let frame_b_to_a: Vec<u8> = (0..1350).map(|i| ((i * 13 + 9) & 0xFF) as u8).collect();

    pipe_a
        .try_send_vsp_frame(peer_id_b, Bytes::from(frame_a_to_b.clone()))
        .unwrap();
    pipe_b
        .try_send_vsp_frame(peer_id_a, Bytes::from(frame_b_to_a.clone()))
        .unwrap();

    rt.block_on(async {
        let (src_on_b, payload_on_b) =
            tokio::time::timeout(Duration::from_secs(3), pipe_b.recv_vsp_frame())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(src_on_b, peer_id_a);
        assert_eq!(&payload_on_b[..], &frame_a_to_b[..]);

        let (src_on_a, payload_on_a) =
            tokio::time::timeout(Duration::from_secs(3), pipe_a.recv_vsp_frame())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(src_on_a, peer_id_b);
        assert_eq!(&payload_on_a[..], &frame_b_to_a[..]);
    });

    let oversized_probe = Bytes::from(vec![0xA5u8; 65_480]);
    pipe_a.try_send_vsp_frame(peer_id_b, oversized_probe).unwrap();
    std::thread::sleep(Duration::from_millis(80));

    let post_probe_frame: Vec<u8> = (0..1350).map(|i| ((i * 19 + 5) & 0xFF) as u8).collect();
    pipe_a
        .try_send_vsp_frame(peer_id_b, Bytes::from(post_probe_frame.clone()))
        .unwrap();

    rt.block_on(async {
        let (src, received) =
            tokio::time::timeout(Duration::from_secs(3), pipe_b.recv_vsp_frame())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(src, peer_id_a);
        assert_eq!(&received[..], &post_probe_frame[..]);
    });

    assert_eq!(easytier_pipe_stop(handle_b), 0);
    assert!(stop_raw_pipe(handle_a));
    assert!(get_raw_pipe(handle_a).is_none());
    assert!(get_raw_pipe(handle_b).is_none());
}

#[test]
fn test_anti_loopback_route_refresh_toml_override_and_patch_port_forwards_rejection() {
    let _serial = FFI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        assert_eq!(init_native_diagnostics(DIAG_LEVEL_INFO), 0);
        clear_diagnostic_events();
    }

    let ctx = LocalVipContext {
        static_v4: Some(Ipv4Addr::new(10, 144, 144, 9)),
        static_v4_bcast: Some(Ipv4Addr::new(10, 144, 144, 255)),
        runtime_v4: Some(Ipv4Addr::new(10, 144, 144, 42)),
        static_v6: Some("fd00::9".parse().unwrap()),
    };

    for raw in [
        "127.0.0.1",
        "0.0.0.0",
        "169.254.10.20",
        "10.144.144.9",
        "::1",
        "::ffff:127.0.0.1",
        "64:ff9b::10.144.144.9",
    ] {
        let ip: IpAddr = raw.parse().unwrap();
        assert!(!is_valid_forward_dst_ip(ip, &ctx));
    }
    assert!(is_valid_forward_dst_ip("10.144.144.1".parse().unwrap(), &ctx));

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_inner = calls.clone();
    let passes = refresh_network_routes_with_hook(|| {
        if calls_inner.fetch_add(1, Ordering::SeqCst) == 0 {
            assert_eq!(refresh_network_routes_with_hook(|| {}), 0);
        }
    });
    assert_eq!(passes, 2);

    let pf_port = pick_free_loopback_port();
    let loader = TomlConfigLoader::default();
    loader.set_inst_name("vvremote-legacy-toml".to_string());
    loader.set_hostname(Some("vvremote-phone".to_string()));
    loader.set_dhcp(false);
    loader.set_network_identity(NetworkIdentity::new(
        "vvremote-home-mesh".to_string(),
        "TopSecretMeshKey#2026".to_string(),
    ));
    let mut listen_url = url::Url::parse("udp://0.0.0.0:0").unwrap();
    listen_url.set_port(Some(0)).unwrap();
    loader.set_listeners(vec![listen_url]);
    loader.set_port_forwards(vec![PortForwardConfig {
        proto: "tcp".to_string(),
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), pf_port),
        dst_addr: "10.144.144.1:47989".parse().unwrap(),
    }]);
    let mut flags = gen_default_flags();
    flags.use_smoltcp = true;
    flags.enable_kcp_proxy = true;
    flags.enable_quic_proxy = true;
    flags.no_tun = false;
    loader.set_flags(flags);

    let c_toml = CString::new(loader.dump()).unwrap();
    const MALFORMED_WITH_SECRET: &str = "instance_name = \"bad\"\nnetwork_secret = \"UltraSensitiveSecret9988\"\n[flags]\nmulti_thread = \"bad_UltraSensitiveSecret9988\"\n";
    let c_malformed = CString::new(MALFORMED_WITH_SECRET).unwrap();

    unsafe {
        assert_eq!(parse_config(c_toml.as_ptr()), 0);
        assert_eq!(parse_config(c_malformed.as_ptr()), -1);
        assert!(!read_last_err().contains("UltraSensitiveSecret9988"));
        assert!(!read_last_err_json().contains("UltraSensitiveSecret9988"));
        assert!(
            !SecretRedactor::redact("wss://BearerTokenSecret88@relay.example.com:443/ws")
                .contains("BearerTokenSecret88")
        );

        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
        assert_eq!(run_network_instance(c_toml.as_ptr()), 0);
        std::thread::sleep(Duration::from_millis(250));

        let check_unbound = TcpListener::bind(("127.0.0.1", pf_port));
        assert!(check_unbound.is_ok());
        drop(check_unbound);

        let inst_c = CString::new("vvremote-legacy-toml").unwrap();
        let rules_json = serde_json::json!([{
            "proto": "tcp",
            "bind_addr": SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), pf_port).to_string(),
            "dst_addr": "10.144.144.1:47989"
        }])
        .to_string();
        let rules_c = CString::new(rules_json).unwrap();
        assert_eq!(patch_port_forwards(inst_c.as_ptr(), rules_c.as_ptr()), -2);

        let dns_c = CString::new("8.8.8.8").unwrap();
        let dns_arr = [dns_c.as_ptr()];
        assert_eq!(set_system_dns_servers(dns_arr.as_ptr(), 1), 1);

        let mut diag_ptr: *const c_char = ptr::null();
        let ev_count = collect_diagnostic_events(0, 128, &mut diag_ptr);
        assert!(ev_count > 0);
        let diag_str = read_c_string_and_free(diag_ptr);
        let diag_val: serde_json::Value = serde_json::from_str(&diag_str).unwrap();
        assert!(diag_val["events"].as_array().unwrap().iter().any(|ev| {
            ev["level"] == "WARN" && ev["code_name"] == "ET_PORT_FORWARDS_DISABLED"
        }));

        assert_eq!(retain_network_instance(ptr::null(), 0), 0);
    }
}

#[test]
fn test_r8_d2_pipe_config_http_txt_srv_default_port_11010_and_synthetic_ip_stripping() {
    let mut cfg = PeerPipeConfig {
        instance_name: "vvremote-easytier".to_string(),
        hostname: "vvremote-test".to_string(),
        network_name: "vsp-r8-mesh".to_string(),
        network_secret: "Secret#R8".to_string(),
        listen_port: 0,
        bootstrap_peers: vec![
            "udp://203.0.113.10".to_string(),
            "tcp://public.easytier.cn".to_string(),
            "https://boot.example.com/peers".to_string(),
            "txt://mesh.example.com".to_string(),
            "srv://mesh.example.com".to_string(),
            "udp://[fd56:5350:0100:0001::1]:11010".to_string(),
            "udp://198.19.254.1:11010".to_string(),
            "udp://198.18.0.42:11010".to_string(),
        ],
        ..Default::default()
    };
    let stripped = cfg.validate_and_sanitize().expect("R8 PeerPipeConfig schemes must validate");
    assert_eq!(stripped, 2, "must strip synthetic ULA and 198.19.254.0/24 while keeping Fake-IP 198.18.0.42");
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "udp://203.0.113.10:11010".to_string(),
            "tcp://public.easytier.cn:11010".to_string(),
            "https://boot.example.com/peers".to_string(),
            "txt://mesh.example.com".to_string(),
            "srv://mesh.example.com".to_string(),
            "udp://198.18.0.42:11010".to_string(),
        ]
    );
}

#[test]
fn test_r9_d3_pipe_config_link_local_class_e_and_self_hostname_stripping_parity() {
    let mut cfg = PeerPipeConfig {
        instance_name: "vibepollo-host".to_string(),
        hostname: "Vibepollo-PC".to_string(),
        network_name: "vsp-r9-mesh".to_string(),
        network_secret: "Secret#R9".to_string(),
        listen_port: 11_010,
        bootstrap_peers: vec![
            "udp://169.254.12.34:11010".to_string(),
            "udp://[::ffff:169.254.12.34]:11010".to_string(),
            "udp://[fe80::1234:5678]:11010".to_string(),
            "udp://240.0.0.1:11010".to_string(),
            "tcp://vibepollo-pc:11010".to_string(),
            "tcp://vibepollo-pc:22020".to_string(),
            "tcp://public.easytier.top:11010".to_string(),
        ],
        ..Default::default()
    };
    let stripped = cfg
        .validate_and_sanitize()
        .expect("R9 PeerPipeConfig sanitizer must succeed");
    assert_eq!(
        stripped, 5,
        "must strip IPv4/mapped link-local, IPv6 fe80::/10, Class-E 240/4, and self-hostname:listen_port"
    );
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "tcp://vibepollo-pc:22020".to_string(),
            "tcp://public.easytier.top:11010".to_string(),
        ]
    );
}

#[test]
fn test_r10_d1_pipe_config_whatwg_octal_hex_dword_aliases_and_trailing_dot_localhost_parity() {
    let mut cfg = PeerPipeConfig {
        instance_name: "vvremote-easytier".to_string(),
        hostname: "phone-node".to_string(),
        network_name: "vsp-r10-mesh".to_string(),
        network_secret: "Secret#R10".to_string(),
        listen_port: 11_010,
        bootstrap_peers: vec![
            // Non-special WHATWG schemes (stored as opaque Host::Domain by `url::Url::parse`):
            "tcp://0177.0.0.1:11010".to_string(),
            "udp://012.0.0.1:11010".to_string(),
            "tcp://0x7f.0.0.1:11010".to_string(),
            "udp://0x7f000001:11010".to_string(),
            "tcp://2130706433:11010".to_string(),
            "udp://127.1:11010".to_string(),
            "tcp://0306.023.0376.1:11010".to_string(), // 198.19.254.1 in octal
            "udp://0251.0376.1.2:11010".to_string(),   // 169.254.1.2 in octal
            "tcp://0:11010".to_string(),               // 0.0.0.0 dword
            "srv://0177.0.0.1".to_string(),
            // Special WHATWG schemes (`http`, `ws`) carrying octal/hex aliases:
            "http://0177.0.0.1:80".to_string(),
            "ws://012.0.0.1:80".to_string(),
            "http://0xc613fe01:80".to_string(),
            // RFC 4291 IPv4-compatible IPv6 encodings of loopback & VSP synthetic overlay:
            "udp://[::7f00:1]:11010".to_string(),
            "udp://[::c613:fe01]:11010".to_string(),
            // Trailing-dot FQDN localhost & self-hostname:
            "tcp://localhost.:11010".to_string(),
            "http://sub.localhost.:80".to_string(),
            "tcp://phone-node.:11010".to_string(),
            // Legitimate peers that must survive untouched:
            "tcp://7950x-pc:11010".to_string(),
            "udp://198.18.0.42:11010".to_string(),
        ],
        ..Default::default()
    };
    let stripped = cfg
        .validate_and_sanitize()
        .expect("R10 PeerPipeConfig WHATWG alias & trailing-dot sanitizer must succeed");
    assert_eq!(stripped, 18);
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "tcp://7950x-pc:11010".to_string(),
            "udp://198.18.0.42:11010".to_string(),
        ]
    );
}

#[test]
fn test_r11_d1_schemeless_udp_promotion_unbracketed_ipv6_zone_and_8scheme_whitelist_parity() {
    let mut cfg = PeerPipeConfig {
        instance_name: "vibepollo-host".to_string(),
        hostname: "phone-node".to_string(),
        network_name: "vsp-r11-mesh".to_string(),
        network_secret: "Secret#R11".to_string(),
        listen_port: 11_010,
        bootstrap_peers: vec![
            // Schemeless host[:port] & IPv6 entries promoted to `udp://...:11010`:
            "203.0.113.10:11010".to_string(),
            "203.0.113.55".to_string(),
            "public.easytier.top:22020".to_string(),
            "public.easytier.cn".to_string(),
            "[2001:db8::55]:11010".to_string(),
            "2001:db8::66".to_string(),
            "udp://2001:db8::77".to_string(),
            "tcp://[2001:db8::88%wlan0]:11010".to_string(),
            // Schemeless forbidden loopback / WHATWG alias / synthetic / self-host entries -> stripped:
            "127.0.0.1:11010".to_string(),
            "0177.0.0.1:11010".to_string(),
            "198.19.254.1:11010".to_string(),
            "fd56:5350:0100::1".to_string(),
            "phone-node:11010".to_string(),
            // Unsupported schemes & unbracketed synthetic IPv6 on txt:// -> stripped gracefully:
            "wg://wg.example.com:11011".to_string(),
            "quic://quic.example.com:11012".to_string(),
            "faketcp://ft.example.com:11013".to_string(),
            "txt://fd56:5350:0100::1".to_string(),
            // Unbracketed IPv6 on http:// (ambiguous without brackets) -> stripped matching pipe_spec_compiler.cpp:
            "http://2001:db8::99".to_string(),
        ],
        ..Default::default()
    };
    let stripped = cfg
        .validate_and_sanitize()
        .expect("R11 schemeless promotion & 8-scheme whitelist sanitizer must succeed");
    assert_eq!(stripped, 10);
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "udp://203.0.113.10:11010".to_string(),
            "udp://203.0.113.55:11010".to_string(),
            "udp://public.easytier.top:22020".to_string(),
            "udp://public.easytier.cn:11010".to_string(),
            "udp://[2001:db8::55]:11010".to_string(),
            "udp://[2001:db8::66]:11010".to_string(),
            "udp://[2001:db8::77]:11010".to_string(),
            "tcp://[2001:db8::88]:11010".to_string(),
        ]
    );
}

#[test]
fn test_r12_d1_trailing_dot_ipv4_double_dot_empty_zone_and_fqdn_parity() {
    let mut cfg = PeerPipeConfig {
        instance_name: "easytier-android".to_string(),
        hostname: "phone-node".to_string(),
        network_name: "vsp-mesh".to_string(),
        network_secret: "secret-r12".to_string(),
        listen_port: 11_010,
        bootstrap_peers: vec![
            "https://2001:db8::55".to_string(),            // stripped: unbracketed IPv6 on https
            "ws://2001:db8::55/ws".to_string(),            // stripped: unbracketed IPv6 on ws
            "udp://2001:db8::55".to_string(),              // normalized -> udp://[2001:db8::55]:11010
            "udp://[not:valid:ipv6]:11010".to_string(),    // stripped: malformed IPv6 brackets
            "udp://[2001:db8::77%]:11010".to_string(),     // stripped: empty % zone suffix
            "udp://203.0.113.10..:11010".to_string(),      // stripped: double trailing dot invalid in WHATWG URL
            "udp://.example.com:11010".to_string(),        // stripped: leading empty DNS label
            "udp://foo..bar.com:11010".to_string(),        // stripped: interior empty DNS label
            "udp://example.com\x7f:11010".to_string(),    // stripped: ASCII control char
            "udp://127.0.0.1.:11010".to_string(),          // stripped: trailing-dot loopback
            "http://198.19.254.1.".to_string(),            // stripped: trailing-dot VSP synthetic overlay bus
            "udp://phone-node.".to_string(),               // stripped: trailing-dot self-hostname on default :11010
            "udp://203.0.113.10.:11010".to_string(),       // normalized -> udp://203.0.113.10:11010
            "203.0.113.11.".to_string(),                   // schemeless trailing-dot IPv4 -> udp://203.0.113.11:11010
            "tcp://198.18.0.10:11010".to_string(),         // preserved: Clash Fake-IP TUN route
            "https://[2001:db8::99]/mesh".to_string(),     // preserved: bracketed IPv6 on https
            "txt://peers.example.com.".to_string(),        // preserved: single trailing-dot FQDN TXT record
            "txt://peers.example.com..".to_string(),       // stripped: double trailing dot on TXT domain
        ],
        ..Default::default()
    };
    let stripped = cfg
        .validate_and_sanitize()
        .expect("R12 trailing-dot IPv4 & empty-label sanitizer must succeed");
    assert_eq!(stripped, 12);
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "udp://[2001:db8::55]:11010".to_string(),
            "udp://203.0.113.10:11010".to_string(),
            "udp://203.0.113.11:11010".to_string(),
            "tcp://198.18.0.10:11010".to_string(),
            "https://[2001:db8::99]/mesh".to_string(),
            "txt://peers.example.com.".to_string(),
        ]
    );
}

#[test]
fn test_r14_d1_txt_srv_trailing_slashes_opaque_host_case_dedup_and_bracketed_non_ipv6_rejection() {
    let mut cfg = PeerPipeConfig {
        instance_name: "easytier-android".to_string(),
        hostname: "phone-node".to_string(),
        network_name: "vsp-r14-mesh".to_string(),
        network_secret: "secret-r14".to_string(),
        listen_port: 11_010,
        bootstrap_peers: vec![
            "txt://mesh.example.com".to_string(),
            "txt://mesh.example.com/".to_string(),
            "txt://mesh.example.com///".to_string(),
            "TXT://MESH.EXAMPLE.COM///".to_string(),
            "srv://[2001:db8::66]".to_string(),
            "srv://[2001:db8::66]/".to_string(),
            "srv://[2001:DB8::66%wlan0]///".to_string(),
            "srv://2001:DB8::66/".to_string(),
            "udp://PUBLIC.EASYTIER.CN:11010/".to_string(),
            "public.easytier.cn".to_string(),
            "txt://peers.example.com./".to_string(),
            // Malformed bracketed non-IPv6 & non-IPv6 %zone -> stripped:
            "txt://[mesh.example.com]".to_string(),
            "srv://[peers.example.com]/".to_string(),
            "txt://example.com%eth0/".to_string(),
            "udp://example.com%eth0:11010".to_string(),
        ],
        ..Default::default()
    };
    let stripped = cfg
        .validate_and_sanitize()
        .expect("R14 canonical authority dedup & trailing-slash sanitizer must succeed");
    assert_eq!(stripped, 4);
    assert_eq!(
        cfg.bootstrap_peers,
        vec![
            "txt://mesh.example.com".to_string(),
            "srv://[2001:db8::66]".to_string(),
            "udp://public.easytier.cn:11010".to_string(),
            "txt://peers.example.com.".to_string(),
        ]
    );
}

#[test]
fn test_concurrent_client_subscribers_do_not_hijack_or_preempt_active_stream() {
    use crate::pipe_scheduler::InboundVspQueue;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn noop_waker() -> Waker {
        unsafe fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        unsafe fn noop(_: *const ()) {}
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }

    let q = InboundVspQueue::new();
    let host_peer_id = 0xABCD_1234;
    let stream_sub = q.open_client_sub();
    q.bind_client_sub_peer(stream_sub, host_peer_id);

    // Auxiliary status / file / clipboard session opens a second subscriber to the same host peer.
    let aux_sub = q.open_client_sub();
    q.bind_client_sub_peer(aux_sub, host_peer_id);

    let payload = Bytes::from_static(&[0x45, 1, 2, 3, 4, 5, 6, 7]);
    q.push(host_peer_id, 2, payload.clone());

    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert_eq!(
        q.poll_pop_client_sub(stream_sub, &mut cx),
        Poll::Ready(Some((host_peer_id, 2, payload.clone()))),
        "Active video stream subscriber must NEVER be starved by a newer status/file subscriber"
    );
    assert_eq!(
        q.poll_pop_client_sub(aux_sub, &mut cx),
        Poll::Ready(Some((host_peer_id, 2, payload))),
        "Auxiliary status/file subscriber must also receive the frame"
    );
    q.close_client_sub(aux_sub);
    q.close_client_sub(stream_sub);
}
