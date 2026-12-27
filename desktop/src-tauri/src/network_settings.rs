//! VVRemote-only routing. No OS proxy, adapter, DNS or route-table writes.
use network_interface::{NetworkInterface, NetworkInterfaceConfig};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use vibe_quic_core::controller_route::ControllerRoute;
use vibe_quic_core::phys_net::is_tunnel_or_vpn_interface_name;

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
}

#[derive(Serialize)]
pub struct Adapter {
    name: String,
    index: u32,
    virtual_adapter: bool,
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
        .map(|n| Adapter {
            virtual_adapter: is_tunnel_or_vpn_interface_name(&n.name)
                || n.addr.iter().any(|a| {
                    vibe_quic_core::net_policy::VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(
                        a.ip(),
                    )
                }),
            name: n.name,
            index: n.index,
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|item| (item.virtual_adapter, item.index));
    entries
}

impl NetworkPreferences {
    fn validate(self) -> Result<(), String> {
        self.stream.validate()?;
        if let ControllerRoute::Direct { interface_index } = self.stream
            && !adapters()
                .iter()
                .any(|n| n.index == interface_index && !n.virtual_adapter)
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
    preferences.stream.check().await?;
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
        };
        persist(&path, NetworkPreferences::default()).unwrap();
        persist(&path, prefs).unwrap();
        let read: NetworkPreferences = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(prefs, read);
        assert_eq!(
            read.web.url().unwrap().unwrap().as_str(),
            "http://[::1]:7891/"
        );
        fs::remove_file(&path).unwrap();
    }
}
