//! Process-local desktop controller routing. The receiving host and the system
//! route table are never modified. Existing sessions keep their original socket.
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{Arc, RwLock};

use quinn::AsyncUdpSocket;
use serde::{Deserialize, Serialize};

use crate::net_policy::VspSyntheticFirewallPolicy as Policy;
use crate::phys_net::{
    allow_overlay_adapters, bind_socket_to_direct_if, suppress_windows_udp_connreset,
};
use crate::socks5_udp::Socks5Udp;
use crate::transport::VibeHybridUdpSocket;

pub const STAGE_ROUTE_ENV: &str = "VVREMOTE_STAGE_OUTBOUND_ROUTE";
static ROUTE: RwLock<Option<ControllerRoute>> = RwLock::new(None);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControllerRoute {
    #[default]
    System,
    Direct {
        interface_index: u32,
    },
    Socks5 {
        server: SocketAddr,
        bypass_private: bool,
    },
}

impl ControllerRoute {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Direct { interface_index: 0 } => Err("请选择直连网卡".into()),
            Self::Socks5 { server, .. }
                if server.port() == 0
                    || server.ip().is_unspecified()
                    || server.ip().is_multicast()
                    || Policy::is_forbidden_physical_stun_ip(server.ip()) =>
            {
                Err("请填写有效的 SOCKS5 代理 IP 地址和端口".into())
            }
            _ => Ok(()),
        }
    }

    pub fn install(self) -> Result<(), String> {
        self.validate()?;
        *ROUTE.write().map_err(|_| "网络配置暂不可用")? = Some(self);
        Ok(())
    }

    pub fn current() -> Result<Self, String> {
        if let Some(value) = *ROUTE.read().map_err(|_| "网络配置暂不可用")? {
            return Ok(value);
        }
        // The desktop launches its media process with a snapshot, not global
        // HTTP_PROXY / ALL_PROXY variables that affect unrelated libraries.
        #[cfg(not(target_os = "android"))]
        if let Some(value) = std::env::var_os(STAGE_ROUTE_ENV) {
            let route: Self =
                serde_json::from_str(&value.to_string_lossy()).map_err(|_| "串流网络设置无效")?;
            route.validate()?;
            return Ok(route);
        }
        Ok(Self::System)
    }

    pub async fn check(self) -> Result<(), String> {
        self.check_with_overlay(allow_overlay_adapters()).await
    }

    pub async fn check_with_overlay(self, allow_overlay: bool) -> Result<(), String> {
        self.validate()?;
        match self {
            Self::System => Ok(()),
            Self::Direct { interface_index } => {
                bind_direct(interface_index, false, allow_overlay).map(drop)
            }
            Self::Socks5 { server, .. } => crate::socks5_udp::check(server)
                .await
                .map_err(|e| format!("SOCKS5 UDP 协商失败，{e}")),
        }
    }

    pub fn for_peer(self, addr: SocketAddr) -> Self {
        let ip = Policy::canonicalize_embedded_ip(addr.ip());
        if ip.is_loopback()
            || ip.is_multicast()
            || ip.is_unspecified()
            || Policy::is_os_forbidden_synthetic_ip(addr.ip())
            || crate::transport_ula::default_client_tunnel()
                .is_some_and(|t| t.resolve_virtual_ip(ip).is_some())
        {
            return Self::System;
        }
        let (local, private) = match ip {
            IpAddr::V4(ip) => (ip.is_link_local() || ip.is_broadcast(), ip.is_private()),
            IpAddr::V6(ip) => (ip.is_unicast_link_local(), ip.is_unique_local()),
        };
        if local
            || (private
                && matches!(
                    self,
                    Self::Socks5 {
                        bypass_private: true,
                        ..
                    }
                ))
        {
            return Self::System;
        }
        self
    }

    pub(crate) async fn socket(
        self,
        base: Arc<VibeHybridUdpSocket>,
        peer: SocketAddr,
        short_pin: bool,
    ) -> Result<(Arc<dyn AsyncUdpSocket>, bool), String> {
        self.validate()?;
        match self.for_peer(peer) {
            Self::System => Ok((base, false)),
            Self::Direct { interface_index } => {
                if Policy::is_rfc2544_fake_ip(peer.ip())
                    || Policy::is_os_forbidden_synthetic_ip(peer.ip())
                {
                    return Err("直连无法使用虚拟网卡的合成地址，请填写目标的真实地址".into());
                }
                base.adopt_physical_socket(bind_direct(
                    interface_index,
                    peer.is_ipv6(),
                    allow_overlay_adapters(),
                )?)
                .map_err(|e| format!("无法绑定所选网卡，{e}"))?;
                Ok((base, false))
            }
            Self::Socks5 { server, .. } => {
                if short_pin {
                    return Err(
                        "短码配对必须在局域网直连，请开启跳过局域网或使用完整配对邀请".into(),
                    );
                }
                let relay = Socks5Udp::connect(server, peer)
                    .await
                    .map_err(|e| format!("无法建立 SOCKS5 UDP 连接，{e}"))?;
                Ok((relay, true))
            }
        }
    }
}

fn bind_direct(index: u32, ipv6: bool, allow_overlay: bool) -> Result<UdpSocket, String> {
    let socket =
        UdpSocket::bind(if ipv6 { "[::]:0" } else { "0.0.0.0:0" }).map_err(|e| e.to_string())?;
    suppress_windows_udp_connreset(&socket);
    bind_socket_to_direct_if(&socket, index, ipv6, allow_overlay)
        .map_err(|e| format!("无法使用所选网卡，请重新选择，{e}"))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_scope_and_validation() {
        let proxy = ControllerRoute::Socks5 {
            server: "127.0.0.1:7890".parse().unwrap(),
            bypass_private: true,
        };
        assert!(proxy.validate().is_ok());
        let encoded = serde_json::to_string(&proxy).unwrap();
        assert_eq!(
            serde_json::from_str::<ControllerRoute>(&encoded).unwrap(),
            proxy
        );
        for address in [
            "127.0.0.1:1",
            "[::1]:1",
            "169.254.1.2:1",
            "192.168.1.22:1",
            "172.20.0.5:1",
            "10.0.0.2:1",
            "[::ffff:10.0.0.2]:1",
            "[fd02::42]:1",
            "198.19.254.1:1",
        ] {
            assert_eq!(
                proxy.for_peer(address.parse().unwrap()),
                ControllerRoute::System,
                "{address}"
            );
        }
        assert_eq!(proxy.for_peer("192.0.2.1:47999".parse().unwrap()), proxy);
        assert!(
            ControllerRoute::Direct { interface_index: 0 }
                .validate()
                .is_err()
        );
        let direct = ControllerRoute::Direct { interface_index: 7 };
        assert_eq!(
            direct.for_peer("100.64.12.34:47999".parse().unwrap()),
            direct
        );
        assert_eq!(
            direct.for_peer("198.19.254.1:47999".parse().unwrap()),
            ControllerRoute::System
        );
        assert_eq!(
            direct.for_peer("[fd56:5350:0100::1]:47999".parse().unwrap()),
            ControllerRoute::System
        );
        for invalid in [
            "0.0.0.0:7890",
            "127.0.0.1:0",
            "224.0.0.1:7890",
            "198.18.1.1:1234",
        ] {
            let route = ControllerRoute::Socks5 {
                server: invalid.parse().unwrap(),
                bypass_private: true,
            };
            assert!(route.validate().is_err(), "{invalid}");
        }
    }
}
