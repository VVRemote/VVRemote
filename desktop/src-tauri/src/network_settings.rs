//! VVRemote-only routing. No OS proxy, adapter, DNS or route-table writes.
use network_interface::{NetworkInterface, NetworkInterfaceConfig};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use vibe_quic_core::controller_route::ControllerRoute;
use vibe_quic_core::phys_net::{
    is_blocked_virtual_interface_name, is_overlay_interface_name, set_allow_overlay_adapters,
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum WebRoute {
    #[default]
    System,
    Direct,
    Http {
        server: SocketAddr,
    },
    Socks5 {
        server: SocketAddr,
    },
}

impl WebRoute {
    fn url(self) -> Result<Option<url::Url>, String> {
        let (scheme, server) = match self {
            Self::System | Self::Direct => return Ok(None),
            Self::Http { server } => ("http", server),
            Self::Socks5 { server } => ("socks5", server),
        };
        if server.port() == 0
            || server.ip().is_unspecified()
            || server.ip().is_multicast()
            || server.ip() == std::net::Ipv4Addr::BROADCAST
        {
            return Err(crate::ui_language::web_proxy_addr().into());
        }
        url::Url::parse(&format!("{scheme}://{server}"))
            .map(Some)
            .map_err(|_| crate::ui_language::web_proxy_invalid().into())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkPreferences {
    pub stream: ControllerRoute,
    pub web: WebRoute,
    pub background_checks: bool,
    pub allow_overlay_adapters: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Adapter {
    name: String,
    index: u32,
    virtual_adapter: bool,
    overlay_adapter: bool,
}

fn adapters() -> Vec<Adapter> {
    let mut entries = NetworkInterface::show()
        .unwrap_or_default()
        .into_iter()
        .filter(|n| {
            !n.internal
                && n.index != 0
                && n.addr.iter().any(|a| {
                    let ip = a.ip();
                    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast()
                })
        })
        .map(|n| {
            let has_synthetic_or_fake_ip = n.addr.iter().any(|a| {
                let ip = a.ip();
                vibe_quic_core::net_policy::VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(ip)
                    || vibe_quic_core::net_policy::VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(
                        ip,
                    )
                    || vibe_quic_core::net_policy::VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(
                        ip,
                    )
            });
            let blocked = is_blocked_virtual_interface_name(&n.name) || has_synthetic_or_fake_ip;
            let overlay_adapter = !blocked && is_overlay_interface_name(&n.name);
            let virtual_adapter = blocked || overlay_adapter;
            Adapter {
                virtual_adapter,
                overlay_adapter,
                name: n.name,
                index: n.index,
            }
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|item| (item.virtual_adapter, !item.overlay_adapter, item.index));
    entries
}

impl NetworkPreferences {
    fn validate(self) -> Result<(), String> {
        self.validate_with_adapters(&adapters())
    }

    fn validate_with_adapters(self, available: &[Adapter]) -> Result<(), String> {
        self.stream.validate()?;
        if let ControllerRoute::Direct { interface_index } = self.stream
            && !available.iter().any(|n| {
                n.index == interface_index
                    && (!n.virtual_adapter || (self.allow_overlay_adapters && n.overlay_adapter))
            })
        {
            return Err(crate::ui_language::adapter_gone().into());
        }
        self.web.url()?;
        #[cfg(not(windows))]
        if matches!(self.web, WebRoute::Direct) {
            return Err(crate::ui_language::proxy_unsupported().into());
        }
        Ok(())
    }
}

pub struct NetworkSettings {
    file: PathBuf,
    active_web: WebRoute,
    saved: Mutex<NetworkPreferences>,
}

impl NetworkSettings {
    pub fn open(dir: PathBuf) -> Self {
        let file = dir.join("controller-network.json");
        let initial = fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<NetworkPreferences>(&bytes).ok())
            .filter(|settings| settings.stream.validate().is_ok() && settings.web.url().is_ok())
            .unwrap_or_default();
        set_allow_overlay_adapters(initial.allow_overlay_adapters);
        let _ = initial.stream.install();
        Self {
            file,
            active_web: initial.web,
            saved: Mutex::new(initial),
        }
    }

    pub fn background_checks(&self) -> bool {
        self.saved
            .lock()
            .map(|s| s.background_checks && !matches!(s.stream, ControllerRoute::Socks5 { .. }))
            .unwrap_or(false)
    }

    pub fn web_route(&self) -> WebRoute {
        self.saved.lock().map(|s| s.web).unwrap_or(self.active_web)
    }

    fn snapshot(&self) -> Result<NetworkSnapshot, String> {
        let preferences = *self.saved.lock().map_err(|_| crate::ui_language::network_unavailable())?;
        Ok(NetworkSnapshot {
            preferences,
            adapters: adapters(),
            web_restart: preferences.web != self.active_web,
            can_disable_web_proxy: cfg!(windows),
        })
    }

    fn save(&self, next: NetworkPreferences) -> Result<(), String> {
        next.validate()?;
        persist(&self.file, next)?;
        let mut saved = self.saved.lock().map_err(|_| crate::ui_language::network_unavailable())?;
        set_allow_overlay_adapters(next.allow_overlay_adapters);
        next.stream.install()?;
        *saved = next;
        Ok(())
    }

    // WebView2 reuses one browser process per user data directory. Keep the
    // launch arguments stable across hide/show until the desktop process exits.
    #[cfg(feature = "desktop-shell")]
    pub fn configure_webview<'a, R: tauri::Runtime, M: tauri::Manager<R>>(
        &self,
        builder: tauri::WebviewWindowBuilder<'a, R, M>,
    ) -> Result<tauri::WebviewWindowBuilder<'a, R, M>, String> {
        #[cfg(windows)]
        if matches!(self.active_web, WebRoute::Direct) {
            return Ok(builder.additional_browser_args("--no-proxy-server"));
        }
        Ok(match self.active_web.url()? {
            Some(address) => builder.proxy_url(address),
            None => builder,
        })
    }
}

fn persist(path: &Path, value: NetworkPreferences) -> Result<(), String> {
    let parent = path.parent().ok_or(crate::ui_language::network_location())?;
    fs::create_dir_all(parent).map_err(|e| crate::ui_language::network_directory(&e))?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let data = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
    fs::write(&temp, data)
        .and_then(|()| fs::rename(&temp, path))
        .map_err(|e| crate::ui_language::network_save(&e))
}

#[derive(Serialize)]
pub struct NetworkSnapshot {
    preferences: NetworkPreferences,
    adapters: Vec<Adapter>,
    web_restart: bool,
    can_disable_web_proxy: bool,
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn get_controller_network(
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<NetworkSnapshot, String> {
    let network = state.network.clone();
    tokio::task::spawn_blocking(move || network.snapshot()).await.map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn save_controller_network(
    preferences: NetworkPreferences,
    state: tauri::State<'_, crate::AppDaemonState>,
) -> Result<NetworkSnapshot, String> {
    static WRITER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = WRITER.acquire().await.map_err(|e| e.to_string())?;
    let network = state.network.clone();
    let peers = state.stage_sup.peers.clone();
    let nat = state.cached_nat.clone();
    let file_sessions = state.file_sessions.clone();
    let snapshot = tokio::task::spawn_blocking(move || {
        let _guard = permit;
        network.save(preferences)?;
        peers.invalidate();
        file_sessions.close_all();
        if let Ok(mut cached) = nat.lock() { *cached = None; }
        network.snapshot()
    }).await.map_err(|e| e.to_string())??;
    state.host_ipc.invalidate_reads();
    Ok(snapshot)
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn test_controller_network(preferences: NetworkPreferences) -> Result<String, String> {
    tokio::task::spawn_blocking(move || preferences.validate()).await.map_err(|e| e.to_string())??;
    let mut report = Vec::new();
    preferences
        .stream
        .check_with_overlay(preferences.allow_overlay_adapters)
        .await?;
    report.push(match preferences.stream {
        ControllerRoute::Socks5 { .. } => crate::ui_language::socks_forwarding(),
        ControllerRoute::Direct { .. } => crate::ui_language::adapter_bound(),
        ControllerRoute::System => crate::ui_language::default_route(),
    });
    if let WebRoute::Http { server } | WebRoute::Socks5 { server } = preferences.web {
        let _conn = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            tokio::net::TcpStream::connect(server),
        )
        .await
        .map_err(|_| crate::ui_language::web_proxy_timeout())?
        .map_err(|e| crate::ui_language::web_proxy_failed(&e))?;
        report.push(crate::ui_language::web_proxy_open());
    }
    Ok(crate::ui_language::join_sentences(&report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_settings_default_does_not_contact_saved_devices() {
        let defaults = NetworkPreferences::default();
        assert!(!defaults.background_checks);
        assert!(!defaults.allow_overlay_adapters);
        assert_eq!(defaults.stream, ControllerRoute::System);
        assert_eq!(defaults.web, WebRoute::System);
        assert_eq!(WebRoute::Direct.url().unwrap(), None);
        assert_eq!(
            WebRoute::Http {
                server: "127.0.0.1:7890".parse().unwrap()
            }
            .url()
            .unwrap()
            .unwrap()
            .as_str(),
            "http://127.0.0.1:7890/"
        );
        assert!(
            WebRoute::Socks5 {
                server: "[::1]:0".parse().unwrap()
            }
            .url()
            .is_err()
        );
        assert!(
            serde_json::from_str::<WebRoute>(r#"{"mode":"http","server":"user:pass@host:123"}"#)
                .is_err()
        );
    }

    #[test]
    fn controller_proxy_and_web_proxy_persist_independently() {
        let path = std::env::temp_dir().join(format!("vibe-network-{}.json", std::process::id()));
        let prefs = NetworkPreferences {
            stream: ControllerRoute::Socks5 {
                server: "127.0.0.1:7890".parse().unwrap(),
                bypass_private: true,
            },
            web: WebRoute::Http {
                server: "[::1]:7891".parse().unwrap(),
            },
            background_checks: false,
            allow_overlay_adapters: true,
        };
        persist(&path, NetworkPreferences::default()).unwrap();
        persist(&path, prefs).unwrap();
        let read: NetworkPreferences = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(prefs, read);
        assert!(read.allow_overlay_adapters);
        assert_eq!(
            read.web.url().unwrap().unwrap().as_str(),
            "http://[::1]:7891/"
        );
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn direct_route_accepts_overlay_adapter_only_when_opted_in() {
        let list = [
            Adapter {
                name: "eth0".into(),
                index: 1,
                virtual_adapter: false,
                overlay_adapter: false,
            },
            Adapter {
                name: "tailscale0".into(),
                index: 2,
                virtual_adapter: true,
                overlay_adapter: true,
            },
            Adapter {
                name: "clash0".into(),
                index: 3,
                virtual_adapter: true,
                overlay_adapter: false,
            },
        ];

        // Physical adapter is always accepted.
        let phys = NetworkPreferences {
            stream: ControllerRoute::Direct { interface_index: 1 },
            ..Default::default()
        };
        assert!(phys.validate_with_adapters(&list).is_ok());

        // Overlay adapter is rejected by default (allow_overlay_adapters = false).
        let overlay_off = NetworkPreferences {
            stream: ControllerRoute::Direct { interface_index: 2 },
            allow_overlay_adapters: false,
            ..Default::default()
        };
        assert!(overlay_off.validate_with_adapters(&list).is_err());

        // Overlay adapter is accepted when opted in (allow_overlay_adapters = true).
        let overlay_on = NetworkPreferences {
            stream: ControllerRoute::Direct { interface_index: 2 },
            allow_overlay_adapters: true,
            ..Default::default()
        };
        assert!(overlay_on.validate_with_adapters(&list).is_ok());

        // Blocked virtual adapter (Clash/Docker/EasyTier) is always rejected even with opt-in.
        let blocked = NetworkPreferences {
            stream: ControllerRoute::Direct { interface_index: 3 },
            allow_overlay_adapters: true,
            ..Default::default()
        };
        assert!(blocked.validate_with_adapters(&list).is_err());
    }
}
