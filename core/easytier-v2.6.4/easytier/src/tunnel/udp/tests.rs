use std::{net::IpAddr, sync::Arc, time::Duration};

use bytes::BytesMut;
use futures::{SinkExt, StreamExt};
use rand::Rng;
use tokio::{net::UdpSocket, time::timeout};

use super::*;
use crate::{
    common::global_ctx::tests::get_mock_global_ctx,
    tunnel::{
        TunnelConnector,
        common::{
            get_interface_name_by_ip,
            tests::{_tunnel_bench, _tunnel_echo_server, _tunnel_pingpong, wait_for_condition},
        },
    },
};

#[test]
fn test_transient_nic_udp_recv_error_classification_enetdown_enonet_eaddrnotavail() {
    assert_eq!(UDP_TRANSIENT_NIC_BACKOFF, Duration::from_millis(20));
    assert!(is_transient_nic_udp_recv_error(&std::io::Error::new(
        std::io::ErrorKind::AddrNotAvailable,
        "addr flap"
    )));
    assert!(is_transient_nic_udp_recv_error(
        &std::io::Error::from_raw_os_error(10049)
    ));
    assert!(is_transient_nic_udp_recv_error(
        &std::io::Error::from_raw_os_error(10050)
    ));
    #[cfg(unix)]
    {
        assert!(is_transient_nic_udp_recv_error(
            &std::io::Error::from_raw_os_error(nix::libc::ENETDOWN)
        ));
        assert!(is_transient_nic_udp_recv_error(
            &std::io::Error::from_raw_os_error(nix::libc::EADDRNOTAVAIL)
        ));
        assert!(is_transient_nic_udp_recv_error(
            &std::io::Error::from_raw_os_error(nix::libc::ENODEV)
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        assert!(is_transient_nic_udp_recv_error(
            &std::io::Error::from_raw_os_error(nix::libc::ENONET)
        ));
    }
    assert!(!is_transient_nic_udp_recv_error(&std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "eacces"
    )));
}

#[tokio::test]
async fn udp_reuses_tail_and_drops_truncated_or_oversized_session_packets() {
    use crate::tunnel::packet_def::UDP_TUNNEL_HEADER_SIZE;
    const MAX: usize = 8 * 1024;
    let rx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let tx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = rx.local_addr().unwrap();
    let mut buf = BytesMut::new();
    let packet =
        |size| new_hole_punch_packet(1, (size - UDP_TUNNEL_HEADER_SIZE) as u16).into_bytes();
    async fn receive(rx: &UdpSocket, buf: &mut BytesMut) -> bytes::Bytes {
        timeout(
            Duration::from_secs(2),
            udp_recv_from_socket_forward_task(rx, buf, false),
        )
        .await
        .unwrap()
        .unwrap()
        .0
        .into_bytes()
    }
    let small = packet(48);
    tx.send_to(&small, addr).await.unwrap();
    let first = receive(&rx, &mut buf).await;
    assert_eq!(first.as_ptr().wrapping_add(first.len()), buf.as_ptr());

    let full = packet(MAX);
    // Even an oversized datagram with a valid prefix must be discarded.
    let mut oversized = full.to_vec();
    oversized.extend_from_slice(&[1, 2]);
    tx.send_to(&oversized, addr).await.unwrap();
    tx.send_to(&packet(MAX + 1), addr).await.unwrap();
    tx.send_to(&small, addr).await.unwrap();
    let next = receive(&rx, &mut buf).await;
    assert_eq!(next, small);
    for _ in 0..3 {
        tx.send_to(&full, addr).await.unwrap();
        assert_eq!(receive(&rx, &mut buf).await, full);
    }
    assert_eq!(first, small);
    assert_eq!(next, small);
}

#[tokio::test]
async fn udp_pingpong() {
    let listener = UdpTunnelListener::new("udp://0.0.0.0:5556".parse().unwrap());
    let connector = UdpTunnelConnector::new("udp://127.0.0.1:5556".parse().unwrap());
    _tunnel_pingpong(listener, connector).await;
}

#[tokio::test]
async fn udp_bench() {
    let listener = UdpTunnelListener::new("udp://0.0.0.0:5555".parse().unwrap());
    let connector = UdpTunnelConnector::new("udp://127.0.0.1:5555".parse().unwrap());
    _tunnel_bench(listener, connector).await
}

#[tokio::test]
async fn udp_bench_with_bind() {
    let listener = UdpTunnelListener::new("udp://127.0.0.1:5554".parse().unwrap());
    let mut connector = UdpTunnelConnector::new("udp://127.0.0.1:5554".parse().unwrap());
    connector.set_bind_addrs(vec!["127.0.0.1:0".parse().unwrap()]);
    _tunnel_pingpong(listener, connector).await
}

#[tokio::test]
#[should_panic]
async fn udp_bench_with_bind_fail() {
    let listener = UdpTunnelListener::new("udp://127.0.0.1:5553".parse().unwrap());
    let mut connector = UdpTunnelConnector::new("udp://127.0.0.1:5553".parse().unwrap());
    connector.set_bind_addrs(vec!["10.0.0.1:0".parse().unwrap()]);
    _tunnel_pingpong(listener, connector).await
}

async fn send_random_data_to_socket(remote_url: url::Url) {
    let socket = UdpSocket::bind("0.0.0.0:0").await.unwrap();
    socket
        .connect(format!(
            "{}:{}",
            remote_url.host().unwrap(),
            remote_url.port().unwrap()
        ))
        .await
        .unwrap();

    loop {
        let mut buf = vec![0u8; 100];
        rand::thread_rng().fill(&mut buf[..]);
        socket.send(&buf).await.unwrap();
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn udp_multiple_conns() {
    let mut listener = UdpTunnelListener::new("udp://0.0.0.0:5557".parse().unwrap());
    listener.listen().await.unwrap();

    let _lis = tokio::spawn(async move {
        loop {
            let ret = listener.accept().await.unwrap();
            assert_eq!(
                ret.info()
                    .unwrap()
                    .local_addr
                    .unwrap_or_default()
                    .to_string(),
                listener.local_url().to_string()
            );
            tokio::spawn(async move { _tunnel_echo_server(ret, false).await });
        }
    });

    let mut connector1 = UdpTunnelConnector::new("udp://127.0.0.1:5557".parse().unwrap());
    let mut connector2 = UdpTunnelConnector::new("udp://127.0.0.1:5557".parse().unwrap());

    let t1 = connector1.connect().await.unwrap();
    let t2 = connector2.connect().await.unwrap();

    tokio::spawn(timeout(
        Duration::from_secs(2),
        send_random_data_to_socket(t1.info().unwrap().local_addr.unwrap().into()),
    ));
    tokio::spawn(timeout(
        Duration::from_secs(2),
        send_random_data_to_socket(t1.info().unwrap().remote_addr.unwrap().into()),
    ));
    tokio::spawn(timeout(
        Duration::from_secs(2),
        send_random_data_to_socket(t2.info().unwrap().remote_addr.unwrap().into()),
    ));

    let sender1 = tokio::spawn(async move {
        let (mut stream, mut sink) = t1.split();
        for i in 0..10 {
            sink.send(ZCPacket::new_with_payload("hello1".as_bytes()))
                .await
                .unwrap();
            let recv = stream.next().await.unwrap().unwrap();
            println!("t1 recv: {:?}, {:?}", recv, i);
            assert_eq!(recv.payload(), "hello1".as_bytes());
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        }
    });

    let sender2 = tokio::spawn(async move {
        let (mut stream, mut sink) = t2.split();
        for i in 0..10 {
            sink.send(ZCPacket::new_with_payload("hello2".as_bytes()))
                .await
                .unwrap();
            let recv = stream.next().await.unwrap().unwrap();
            println!("t2 recv: {:?}, {:?}", recv, i);
            assert_eq!(recv.payload(), "hello2".as_bytes());
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        }
    });

    let _ = tokio::join!(sender1, sender2);
}

#[tokio::test]
async fn bind_multi_ip_to_same_dev() {
    let global_ctx = get_mock_global_ctx();
    let ips = global_ctx
        .get_ip_collector()
        .collect_ip_addrs()
        .await
        .interface_ipv4s;
    if ips.is_empty() {
        return;
    }
    let bind_dev = get_interface_name_by_ip(&IpAddr::V4(ips[0].into()));

    for ip in ips {
        println!("bind to ip: {}, {:?}", ip, bind_dev);
        let addr = SocketAddr::from_url(
            format!("udp://{}:11111", ip).parse().unwrap(),
            IpVersion::Both,
        )
        .await
        .unwrap();
        let _ = bind::<UdpSocket>()
            .addr(addr)
            .maybe_dev(bind_dev.clone())
            .only_v6(true)
            .call()
            .unwrap();
    }
}

#[tokio::test]
async fn bind_same_port() {
    println!("{}", "[::]:8888".parse::<SocketAddr>().unwrap());
    let mut listener = UdpTunnelListener::new("udp://[::]:31014".parse().unwrap());
    let mut listener2 = UdpTunnelListener::new("udp://0.0.0.0:31014".parse().unwrap());
    listener.listen().await.unwrap();
    listener2.listen().await.unwrap();
}

#[tokio::test]
async fn ipv6_pingpong() {
    let listener = UdpTunnelListener::new("udp://[::1]:31015".parse().unwrap());
    let connector = UdpTunnelConnector::new("udp://[::1]:31015".parse().unwrap());
    _tunnel_pingpong(listener, connector).await
}

#[tokio::test]
async fn ipv6_domain_pingpong() {
    let listener = UdpTunnelListener::new("udp://[::1]:31016".parse().unwrap());
    let mut connector = UdpTunnelConnector::new("udp://test.easytier.top:31016".parse().unwrap());
    connector.set_ip_version(IpVersion::V6);
    _tunnel_pingpong(listener, connector).await;

    let listener = UdpTunnelListener::new("udp://127.0.0.1:31016".parse().unwrap());
    let mut connector = UdpTunnelConnector::new("udp://test.easytier.top:31016".parse().unwrap());
    connector.set_ip_version(IpVersion::V4);
    _tunnel_pingpong(listener, connector).await;
}

#[tokio::test]
async fn test_alloc_port() {
    let mut listener = UdpTunnelListener::new("udp://0.0.0.0:0".parse().unwrap());
    listener.listen().await.unwrap();
    let port = listener.local_url().port().unwrap();
    assert!(port > 0);

    let mut listener = UdpTunnelListener::new("udp://[::]:0".parse().unwrap());
    listener.listen().await.unwrap();
    let port = listener.local_url().port().unwrap();
    assert!(port > 0);
}

#[tokio::test]
async fn test_conn_counter() {
    let mut listener = UdpTunnelListener::new("udp://0.0.0.0:5556".parse().unwrap());
    let mut connector = UdpTunnelConnector::new("udp://127.0.0.1:5556".parse().unwrap());
    tokio::spawn(async move {
        tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
        let _c1 = connector.connect().await.unwrap();
        let _c2 = connector.connect().await.unwrap();
    });

    let conn_counter = listener.get_conn_counter();

    listener.listen().await.unwrap();
    let c1 = listener.accept().await.unwrap();
    assert_eq!(conn_counter.get(), Some(1));
    let c2 = listener.accept().await.unwrap();
    assert_eq!(conn_counter.get(), Some(2));

    drop(c2);
    wait_for_condition(
        || async { conn_counter.get() == Some(1) },
        Duration::from_secs(1),
    )
    .await;

    drop(c1);
    wait_for_condition(
        || async { conn_counter.get().unwrap_or(0) == 0 },
        Duration::from_secs(1),
    )
    .await;
}

#[tokio::test]
async fn test_v6_hole_punch_packet() {
    let mut lis = UdpTunnelListener::new("udp://[::]:0".parse().unwrap());
    lis.listen().await.unwrap();

    let socket = Arc::new(UdpSocket::bind("[::]:0").await.unwrap());
    let socket_clone = socket.clone();
    let t = tokio::spawn(async move {
        let mut buf = BytesMut::new();
        buf.resize(128, 0);
        socket_clone.recv_from(&mut buf).await.unwrap();
    });

    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

    send_v6_hole_punch_packet(
        lis.local_url().port().unwrap(),
        match socket.local_addr().unwrap() {
            std::net::SocketAddr::V6(addr_v6) => addr_v6,
            _ => panic!("Expected an IPv6 address"),
        },
    )
    .await
    .unwrap();

    tokio::time::timeout(tokio::time::Duration::from_secs(2), t)
        .await
        .expect("Timeout waiting for v6 hole punch packet")
        .unwrap();
}

#[tokio::test]
async fn test_v4_hole_punch_packet() {
    let mut lis = UdpTunnelListener::new("udp://0.0.0.0:0".parse().unwrap());
    lis.listen().await.unwrap();

    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let socket_clone = socket.clone();
    let t = tokio::spawn(async move {
        let mut buf = BytesMut::new();
        buf.resize(128, 0);
        socket_clone.recv_from(&mut buf).await.unwrap();
    });

    tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

    send_v4_hole_punch_packet(
        lis.local_url().port().unwrap(),
        match socket.local_addr().unwrap() {
            std::net::SocketAddr::V4(addr_v4) => addr_v4,
            _ => panic!("Expected an IPv4 address"),
        },
    )
    .await
    .unwrap();

    tokio::time::timeout(tokio::time::Duration::from_secs(2), t)
        .await
        .expect("Timeout waiting for v4 hole punch packet")
        .unwrap();
}
