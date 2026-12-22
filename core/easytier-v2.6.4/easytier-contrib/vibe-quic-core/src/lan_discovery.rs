//! Zero-Conf UDP LAN Host Presence Beacon & Discovery Scanner (`VSPD1`, port `47998/udp`).
//! - Responder binds `0.0.0.0:47998` (joining IPv4 multicast `239.255.86.83` + broadcast) and replies
//!   immediately to `VSPD1_DISCOVER` probes with the live `LanHostAnnouncement` JSON payload.
//! - Scanner probes loopback (`127.0.0.1`), multicast (`239.255.86.83`), directed `/24` subnet broadcast,
//!   and `255.255.255.255`, measuring real round-trip latency and deduplicating by `ed25519_pubkey_hex`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const VSP_LAN_BEACON_PORT: u16 = 47998;
pub const VSP_LAN_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(239, 255, 86, 83);
pub const VSP_DISCOVER_MAGIC: &[u8] = b"VSPD1_DISCOVER";
pub const VSP_ANNOUNCE_MAGIC: &str = "VSPD1";

const fn default_vdd_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanHostAnnouncement {
    pub magic: String,
    pub host_name: String,
    pub ed25519_pubkey_hex: String,
    pub quic_port: u16,
    pub os_family: String,
    pub gpu_encoder: String,
    pub max_resolution: String,
    pub max_fps: u32,
    pub hdr10_capable: bool,
    #[serde(default = "default_vdd_true")]
    pub virtual_display_capable: bool,
    #[serde(default = "default_vdd_true")]
    pub virtual_display_driver_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredLanHost {
    pub announcement: LanHostAnnouncement,
    pub source_ip: IpAddr,
    pub endpoint: String,
    pub rtt_ms: u32,
}

pub struct LanBeaconResponder {
    stop_flag: Arc<AtomicBool>,
    state: Arc<RwLock<LanHostAnnouncement>>,
    local_port: u16,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl LanBeaconResponder {
    pub fn start(initial: LanHostAnnouncement) -> Result<Self, String> {
        Self::start_on_port(initial, VSP_LAN_BEACON_PORT)
    }

    pub fn start_on_port(initial: LanHostAnnouncement, port: u16) -> Result<Self, String> {
        let sock = UdpSocket::bind(("0.0.0.0", port))
            .map_err(|e| format!("LAN beacon bind 0.0.0.0:{port} failed: {e}"))?;
        let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(port);
        let _ = sock.set_broadcast(true);
        let _ = sock.set_read_timeout(Some(Duration::from_millis(150)));
        let _ = sock.join_multicast_v4(&VSP_LAN_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let state = Arc::new(RwLock::new(initial));
        let stop_inner = stop_flag.clone();
        let state_inner = state.clone();

        let handle = std::thread::Builder::new()
            .name("vsp-lan-beacon".into())
            .spawn(move || {
                let mut buf = [0u8; 512];
                while !stop_inner.load(Ordering::Acquire) {
                    if let Ok((len, peer_addr)) = sock.recv_from(&mut buf)
                        && len >= VSP_DISCOVER_MAGIC.len()
                        && &buf[..VSP_DISCOVER_MAGIC.len()] == VSP_DISCOVER_MAGIC
                    {
                        let snap = state_inner.read().unwrap().clone();
                        if let Ok(payload) = serde_json::to_vec(&snap) {
                            let _ = sock.send_to(&payload, peer_addr);
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn vsp-lan-beacon failed: {e}"))?;

        Ok(Self {
            stop_flag,
            state,
            local_port,
            join_handle: Some(handle),
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn update(&self, mut next: LanHostAnnouncement) {
        next.magic = VSP_ANNOUNCE_MAGIC.to_string();
        if let Ok(mut g) = self.state.write() {
            *g = next;
        }
    }

    pub fn snapshot(&self) -> LanHostAnnouncement {
        self.state.read().unwrap().clone()
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.join_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LanBeaconResponder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn score_lan_ipv4(v4: Ipv4Addr) -> i32 {
    let o = v4.octets();
    if v4.is_loopback() || v4.is_unspecified() || v4.is_multicast() || o[3] == 255 {
        return 0;
    }
    if o[0] == 169 && o[1] == 254 {
        return 0;
    }
    // Clash / Mihomo / Sing-box Fake-IP TUN (`198.18.0.0/15`), EasyTier (`10.126/16`, `10.144/16`), CGNAT (`100.64/10`)
    if (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 10 && (o[1] == 144 || o[1] == 126))
        || (o[0] == 100 && (64..=127).contains(&o[1]))
    {
        return 0;
    }
    if o[0] == 192 && o[1] == 168 {
        return 100;
    }
    if o[0] == 10 {
        return 90;
    }
    if o[0] == 172 && (16..=31).contains(&o[1]) {
        return 75;
    }
    0
}

/// Enumerates physical non-Clash-TUN LAN IPv4 addresses sorted best-first (`192.168.x.x` > `10.x.x.x`).
pub fn enumerate_local_lan_ipv4s() -> Vec<Ipv4Addr> {
    let mut candidates: Vec<(i32, Ipv4Addr)> = Vec::new();
    let mut push_v4 = |v4: Ipv4Addr| {
        let sc = score_lan_ipv4(v4);
        if sc > 0 && !candidates.iter().any(|(_, existing)| *existing == v4) {
            candidates.push((sc, v4));
        }
    };

    for probe in [
        "192.168.1.1:47998",
        "192.168.0.1:47998",
        "192.168.31.1:47998",
        "10.0.0.1:47998",
        "172.16.0.1:47998",
    ] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect(probe).is_ok()
            && let Ok(local) = sock.local_addr()
            && let IpAddr::V4(v4) = local.ip()
        {
            push_v4(v4);
        }
    }

    if let Ok(host) = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"))
        && !host.trim().is_empty()
        && let Ok(addrs) = (host.trim(), 0u16).to_socket_addrs()
    {
        for sa in addrs {
            if let IpAddr::V4(v4) = sa.ip() {
                push_v4(v4);
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().map(|(_, ip)| ip).collect()
}

/// Detects the primary outbound physical LAN IPv4 address without picking Clash TUN (`198.18.0.0/15`).
pub fn detect_primary_lan_ipv4() -> Option<Ipv4Addr> {
    enumerate_local_lan_ipv4s().into_iter().next()
}

pub fn discover_lan_hosts(timeout: Duration) -> Vec<DiscoveredLanHost> {
    discover_lan_hosts_on_port(VSP_LAN_BEACON_PORT, timeout)
}

pub fn discover_lan_hosts_on_port(beacon_port: u16, timeout: Duration) -> Vec<DiscoveredLanHost> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(20)));

    let mut targets = vec![SocketAddr::from((Ipv4Addr::LOCALHOST, beacon_port))];

    let lan_ips = enumerate_local_lan_ipv4s();
    if lan_ips.is_empty() {
        targets.push(SocketAddr::from((VSP_LAN_MULTICAST_V4, beacon_port)));
    }
    let mut iface_socks: Vec<UdpSocket> = Vec::new();
    for lan_ip in &lan_ips {
        let o = lan_ip.octets();
        let bcast = SocketAddr::from((Ipv4Addr::new(o[0], o[1], o[2], 255), beacon_port));
        let self_sa = SocketAddr::from((*lan_ip, beacon_port));
        if !targets.contains(&self_sa) {
            targets.push(self_sa);
        }
        // Bind strictly to physical LAN NIC IP so broadcast/multicast never enters Clash/Mihomo TUN default route.
        if let Ok(if_sock) = UdpSocket::bind((*lan_ip, 0)) {
            let _ = if_sock.set_broadcast(true);
            let _ = if_sock.set_nonblocking(true);
            let _ = if_sock.send_to(VSP_DISCOVER_MAGIC, bcast);
            let _ = if_sock.send_to(
                VSP_DISCOVER_MAGIC,
                SocketAddr::from((VSP_LAN_MULTICAST_V4, beacon_port)),
            );
            iface_socks.push(if_sock);
        }
    }

    let started = Instant::now();
    for t in &targets {
        let _ = sock.send_to(VSP_DISCOVER_MAGIC, t);
    }

    let mut by_fp: HashMap<String, DiscoveredLanHost> = HashMap::new();
    let mut ingest_packet = |raw: &[u8], src: SocketAddr, rtt_ms: u32| {
        let Ok(ann) = serde_json::from_slice::<LanHostAnnouncement>(raw) else {
            return;
        };
        if ann.magic != VSP_ANNOUNCE_MAGIC
            || ann.ed25519_pubkey_hex.len() != 64
            || !ann.ed25519_pubkey_hex.chars().all(|c| c.is_ascii_hexdigit())
            || !(1024..=65534).contains(&ann.quic_port)
        {
            return;
        }
        let fp_key = ann.ed25519_pubkey_hex.to_ascii_lowercase();
        let src_ip = src.ip();
        let is_tun_v4 = matches!(src_ip, IpAddr::V4(v4) if v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19));
        let endpoint = match src_ip {
            IpAddr::V4(v4) => format!("{v4}:{}", ann.quic_port),
            IpAddr::V6(v6) => format!("[{v6}]:{}", ann.quic_port),
        };
        let candidate = DiscoveredLanHost {
            announcement: ann,
            source_ip: src_ip,
            endpoint,
            rtt_ms,
        };
        match by_fp.get(&fp_key) {
            Some(existing)
                if !existing.source_ip.is_loopback() && (src_ip.is_loopback() || is_tun_v4) => {}
            _ => {
                by_fp.insert(fp_key, candidate);
            }
        }
    };

    let mut buf = [0u8; 2048];
    while started.elapsed() < timeout {
        for if_sock in &iface_socks {
            while let Ok((len, src)) = if_sock.recv_from(&mut buf) {
                let rtt_ms = (started.elapsed().as_millis() as u32).max(1);
                ingest_packet(&buf[..len], src, rtt_ms);
            }
        }
        if let Ok((len, src)) = sock.recv_from(&mut buf) {
            let rtt_ms = (started.elapsed().as_millis() as u32).max(1);
            ingest_packet(&buf[..len], src, rtt_ms);
        }
    }

    let mut out: Vec<DiscoveredLanHost> = by_fp.into_values().collect();
    out.sort_by(|a, b| a.rtt_ms.cmp(&b.rtt_ms).then_with(|| a.endpoint.cmp(&b.endpoint)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_discovery_roundtrip_over_ephemeral_loopback_port() {
        let fp = "a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00";
        let responder = LanBeaconResponder::start_on_port(
            LanHostAnnouncement {
                magic: VSP_ANNOUNCE_MAGIC.into(),
                host_name: "Test-Vibepollo".into(),
                ed25519_pubkey_hex: fp.into(),
                quic_port: 47999,
                os_family: "windows".into(),
                gpu_encoder: "h264_nvenc".into(),
                max_resolution: "1920x1080".into(),
                max_fps: 120,
                hdr10_capable: false,
                virtual_display_capable: true,
                virtual_display_driver_ready: true,
            },
            0,
        )
        .expect("bind ephemeral beacon");
        let port = responder.local_port();
        let found = discover_lan_hosts_on_port(port, Duration::from_millis(160));
        assert!(
            found
                .iter()
                .any(|h| h.announcement.ed25519_pubkey_hex == fp && h.announcement.quic_port == 47999)
        );
    }
}
