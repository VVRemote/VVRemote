//! Persistent OS user-profile state store (`local_store.rs`, `< 260` lines):
//! - Generates & persists a stable controller Ed25519 `VibeIdentity` (`controller_identity.json`) so
//!   CPace-paired grants on remote hosts remain valid across restarts and `--connect` direct launches;
//! - Persists paired & manually registered remote hosts (`saved_fleet.json`), per-device Wake-on-LAN MACs,
//!   and user file-transfer download directory (defaulting to real OS `~/Downloads/VVRemote`).

use crate::controller_settings::{ControllerProfiles, ThemeChoice};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use vibe_quic_core::crypto_pair::VibeIdentity;

use crate::fleet_discovery::FleetDeviceCard;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControllerIdentityRecord {
    pub device_uuid: String,
    pub display_name: String,
    pub ed25519_pubkey_hex: String,
    pub pkcs8_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistedFleetData {
    #[serde(default)]
    pub hosts: Vec<FleetDeviceCard>,
    #[serde(default)]
    pub wol_macs: HashMap<String, String>,
    #[serde(default)]
    pub download_dir: String,
    #[serde(default)]
    pub controller_profiles: ControllerProfiles,
    #[serde(default)]
    pub updater: crate::update_precheck::UpdaterPreferences,
    // A saved profile stays available for a verified re-pair with the same identity.
    #[serde(default)]
    suspended_keys: std::collections::HashSet<String>,
    #[serde(skip)]
    authorizations: HashMap<String, u64>,
}

impl PersistedFleetData {
    fn public_card(&self, card: &FleetDeviceCard) -> FleetDeviceCard {
        let mut view = card.clone();
        if self
            .suspended_keys
            .contains(&view.ed25519_pubkey_hex.to_ascii_lowercase())
        {
            view.paired = false;
            view.connectable = false;
            view.apps.clear();
        }
        view
    }

    fn suspend(&mut self, key: &str, revision: u64) -> Option<FleetDeviceCard> {
        let key = key.to_ascii_lowercase();
        if key.len() != 64 || self.authorizations.get(&key).copied().unwrap_or_default() != revision
        {
            return None;
        }
        let card = self.hosts.iter().find(|c| {
            c.paired && !c.is_self_host && c.ed25519_pubkey_hex.eq_ignore_ascii_case(&key)
        })?;
        self.suspended_keys.insert(key);
        Some(self.public_card(card))
    }

    fn accept_pairing(&mut self, key: &str) {
        let key = key.to_ascii_lowercase();
        self.suspended_keys.remove(&key);
        *self.authorizations.entry(key).or_default() += 1;
    }

    fn prune_pairing_state(&mut self) {
        self.suspended_keys.retain(|key| {
            self.hosts
                .iter()
                .any(|c| c.ed25519_pubkey_hex.eq_ignore_ascii_case(key))
        });
    }
}

pub struct LocalDesktopStore {
    config_dir: PathBuf,
    identity: VibeIdentity,
    identity_rec: ControllerIdentityRecord,
    fleet_data: Mutex<PersistedFleetData>,
    write_gate: Arc<tokio::sync::Mutex<()>>,
}

pub fn default_os_app_config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return PathBuf::from(appdata).join("VVRemote");
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME").filter(|path| Path::new(path).is_absolute()) {
        return PathBuf::from(home).join("Library/Application Support/VVRemote");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("vvremote");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home).join(".config").join("vvremote");
        }
    }
    std::env::temp_dir().join("vvremote")
}

pub fn default_os_downloads_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return PathBuf::from(profile).join("Downloads").join("VVRemote");
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home).join("Downloads").join("VVRemote");
        }
    }
    std::env::temp_dir().join("VVRemote-Downloads")
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec_pretty(value) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, bytes).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::copy(&tmp, path);
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn detect_controller_hostname() -> String {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            return crate::ui_language::window_peer(val.trim());
        }
    }
    "VV Remote".to_string()
}

impl Default for LocalDesktopStore {
    fn default() -> Self {
        Self::open(default_os_app_config_dir())
    }
}

impl LocalDesktopStore {
    pub fn open(config_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&config_dir);
        let id_path = config_dir.join("controller_identity.json");
        let fleet_path = config_dir.join("saved_fleet.json");
        let default_dl = default_os_downloads_dir();
        // On Mac the transfer itself creates this directory. Avoid triggering
        // Files and Folders consent merely by opening the workbench.
        #[cfg(not(target_os = "macos"))]
        let _ = fs::create_dir_all(&default_dl);

        let display_name = detect_controller_hostname();
        let (identity, identity_rec) = Self::load_or_create_identity(&id_path, &display_name);

        let mut fleet_data: PersistedFleetData = fs::read(&fleet_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if fleet_data.download_dir.trim().is_empty() {
            fleet_data.download_dir = default_dl.to_string_lossy().into_owned();
        }

        let old_profiles = fleet_data.controller_profiles.clone();
        fleet_data.controller_profiles.reconcile(&fleet_data.hosts);
        if old_profiles != fleet_data.controller_profiles {
            atomic_write_json(&fleet_path, &fleet_data);
        }
        Self {
            config_dir,
            identity,
            identity_rec,
            fleet_data: Mutex::new(fleet_data),
            write_gate: Arc::default(),
        }
    }

    fn load_or_create_identity(
        id_path: &Path,
        display_name: &str,
    ) -> (VibeIdentity, ControllerIdentityRecord) {
        if let Ok(raw) = fs::read(id_path)
            && let Ok(saved) = serde_json::from_slice::<ControllerIdentityRecord>(&raw)
            && !saved.pkcs8_hex.trim().is_empty()
            && let Ok(restored) =
                VibeIdentity::from_pkcs8_hex("vvremote-controller", saved.pkcs8_hex.trim())
        {
            return (restored, saved);
        }

        let fresh = VibeIdentity::generate("vvremote-controller")
            .expect("Failed to generate controller Ed25519 identity");
        let pub_hex = fresh.ed25519_pubkey_hex();
        let rec = ControllerIdentityRecord {
            device_uuid: format!("vd-{}", &pub_hex[..16]),
            display_name: display_name.to_string(),
            ed25519_pubkey_hex: pub_hex,
            pkcs8_hex: fresh.pkcs8_der_hex(),
        };
        atomic_write_json(id_path, &rec);
        (fresh, rec)
    }

    pub fn controller_identity(&self) -> &VibeIdentity {
        &self.identity
    }

    pub fn controller_record(&self) -> &ControllerIdentityRecord {
        &self.identity_rec
    }

    pub fn recent_network_log(&self) -> String {
        crate::network_report::recent_controller_log(&self.config_dir)
    }

    /// All runtime updates enter through this FIFO gate. Keep the permit with
    /// the blocking job even if its UI caller is dropped during a save.
    pub(crate) async fn write<T: Send + 'static>(
        self: &Arc<Self>,
        edit: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> Result<T, String> {
        let permit = self.write_gate.clone().lock_owned().await;
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = permit;
            edit(&store)
        })
        .await
        .map_err(|e| e.to_string())
    }

    fn persist_snapshot(&self, data: MutexGuard<'_, PersistedFleetData>) {
        let snapshot = data.clone();
        drop(data);
        atomic_write_json(&self.config_dir.join("saved_fleet.json"), &snapshot);
    }

    pub fn append_network_sample(&self, sample: &serde_json::Value) {
        use std::io::Write;
        use std::time::{SystemTime, UNIX_EPOCH};
        let mut row = serde_json::json!({
            "utc_ms": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
        });
        for key in [
            "frame",
            "rttUs",
            "jitterUs",
            "decodeUs",
            "captureUs",
            "encodeUs",
            "flightUs",
            "totalUs",
        ] {
            if let Some(n) = sample[key].as_i64() {
                row[key] = n.into();
            }
        }
        if let Some(raw) = sample.get("duplex") {
            let Some(checked) = crate::network_report::checked_pair(raw) else {
                return;
            };
            row = checked;
        }
        let log = self.config_dir.join("network-debug.jsonl");
        if fs::metadata(&log).is_ok_and(|m| m.len() > 512 * 1024) {
            let _ = fs::rename(&log, self.config_dir.join("network-debug.previous.jsonl"));
        }
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(file, "{row}");
        }
    }

    pub fn profiles(&self) -> ControllerProfiles {
        self.fleet_data
            .lock()
            .expect("fleet store mutex")
            .controller_profiles
            .clone()
    }

    pub fn language(&self) -> crate::ui_language::Language {
        self.fleet_data
            .lock()
            .expect("fleet store mutex")
            .controller_profiles
            .language
    }

    pub fn save_language(&self, language: crate::ui_language::Language) -> Result<(), String> {
        if self.language() == language {
            return Ok(());
        }
        self.change_profiles(|profile| {
            profile.language = language;
            Ok(())
        })
    }

    pub fn theme(&self) -> ThemeChoice {
        self.fleet_data
            .lock()
            .expect("fleet store mutex")
            .controller_profiles
            .theme
    }

    pub fn save_theme(&self, choice: ThemeChoice) -> Result<(), String> {
        if self.theme() == choice {
            return Ok(());
        }
        self.change_profiles(|p| {
            p.theme = choice;
            Ok(())
        })
    }

    pub fn updater_preferences(&self) -> crate::update_precheck::UpdaterPreferences {
        self.fleet_data.lock().expect("fleet store mutex").updater
    }

    pub fn save_updater_preferences(&self, next: crate::update_precheck::UpdaterPreferences) {
        let mut data = self.fleet_data.lock().expect("fleet store mutex");
        if data.updater != next {
            data.updater = next;
            self.persist_snapshot(data);
        }
    }

    pub fn remember_capabilities(&self, key: &str, value: u8) {
        let key = key.trim().to_ascii_lowercase();
        let mut data = self.fleet_data.lock().expect("fleet store mutex");
        if data.controller_profiles.devices.contains_key(&key)
            && data.controller_profiles.capabilities.get(&key) != Some(&value)
        {
            data.controller_profiles.capabilities.insert(key, value);
            self.persist_snapshot(data);
        }
    }

    pub fn update_profile(
        &self,
        key: Option<&str>,
        mut settings: serde_json::Value,
    ) -> Result<(), String> {
        let dir = settings
            .as_object_mut()
            .and_then(|map| map.remove("downloadDir"));
        if dir.is_some() && key.is_some() {
            return Err(crate::ui_language::unsupported_settings().into());
        }
        self.change_fleet_data(|next| {
            if let Some(raw) = dir {
                let dir = raw
                    .as_str()
                    .map(str::trim)
                    .filter(|d| Path::new(d).is_absolute())
                    .ok_or_else(|| crate::ui_language::invalid_settings().to_string())?;
                fs::create_dir_all(dir).map_err(|e| crate::ui_language::save_failure(&e))?;
                next.download_dir = dir.to_string();
                if settings.as_object().is_some_and(|map| map.is_empty()) {
                    return Ok(());
                }
            }
            next.controller_profiles.set(key, &settings)
        })
    }

    pub fn update_live(&self, key: &str, patch: &serde_json::Value) -> Result<(), String> {
        self.change_profiles(|p| p.apply_live(key, patch))
    }

    fn change_profiles(
        &self,
        apply: impl FnOnce(&mut ControllerProfiles) -> Result<(), String>,
    ) -> Result<(), String> {
        self.change_fleet_data(|next| apply(&mut next.controller_profiles))
    }

    fn change_fleet_data(
        &self,
        apply: impl FnOnce(&mut PersistedFleetData) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut next = self.fleet_data.lock().expect("fleet store mutex").clone();
        apply(&mut next)?;
        let path = self.config_dir.join("saved_fleet.json");
        let tmp = path.with_extension("json.tmp");
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?,
        )
        .and_then(|_| fs::rename(&tmp, &path))
        .map_err(|e| crate::ui_language::save_failure(&e))?;
        // Readers continue to see the last successfully saved preferences
        // until the replacement file is in place.
        *self.fleet_data.lock().expect("fleet store mutex") = next;
        Ok(())
    }

    pub fn saved_hosts(&self) -> Vec<FleetDeviceCard> {
        let data = self.fleet_data.lock().expect("fleet store mutex");
        data.hosts
            .iter()
            .map(|card| data.public_card(card))
            .collect()
    }

    pub fn pairing_revision(&self, key: &str) -> u64 {
        let data = self.fleet_data.lock().expect("fleet store mutex");
        data.authorizations
            .get(&key.to_ascii_lowercase())
            .copied()
            .unwrap_or_default()
    }

    pub fn requires_pairing(&self, key: &str) -> bool {
        self.fleet_data
            .lock()
            .expect("fleet store mutex")
            .suspended_keys
            .contains(&key.to_ascii_lowercase())
    }

    pub fn is_paired_pubkey(&self, key: &str) -> bool {
        let trimmed = key.trim();
        if trimmed.len() != 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return false;
        }
        let data = self.fleet_data.lock().expect("fleet store mutex");
        let lower = trimmed.to_ascii_lowercase();
        !data.suspended_keys.contains(&lower)
            && data
                .hosts
                .iter()
                .any(|card| card.paired && card.ed25519_pubkey_hex.eq_ignore_ascii_case(&lower))
    }

    pub fn suspend_pairing(&self, key: &str, revision: u64) -> Option<FleetDeviceCard> {
        let mut data = self.fleet_data.lock().expect("fleet store mutex");
        let card = data.suspend(key, revision)?;
        self.persist_snapshot(data);
        Some(card)
    }

    pub fn upsert_saved_host(&self, card: FleetDeviceCard) {
        self.save_card(card, false);
    }

    pub fn save_verified_host(&self, card: FleetDeviceCard) -> FleetDeviceCard {
        self.save_card(card.clone(), true);
        card
    }

    fn save_card(&self, card: FleetDeviceCard, verified: bool) {
        let mut data = self.fleet_data.lock().expect("fleet store mutex");
        if verified && card.paired {
            data.accept_pairing(&card.ed25519_pubkey_hex);
        }

        let matched_idx = data.hosts.iter().position(|c| {
            (!card.ed25519_pubkey_hex.is_empty()
                && c.ed25519_pubkey_hex
                    .eq_ignore_ascii_case(&card.ed25519_pubkey_hex))
                || c.device_id == card.device_id
                || c.endpoint == card.endpoint
        });
        if let Some(idx) = matched_idx {
            let keep_id = card.device_id.clone();
            let keep_fp = card.ed25519_pubkey_hex.clone();
            let keep_ep = card.endpoint.clone();
            data.hosts[idx] = card;
            let mut seen = false;
            data.hosts.retain(|c| {
                let same = c.device_id == keep_id
                    || (!keep_fp.is_empty() && c.ed25519_pubkey_hex.eq_ignore_ascii_case(&keep_fp))
                    || (c.endpoint == keep_ep
                        && (c.ed25519_pubkey_hex.is_empty()
                            || c.ed25519_pubkey_hex.eq_ignore_ascii_case(&keep_fp)));
                if same {
                    if seen {
                        return false;
                    }
                    seen = true;
                }
                true
            });
        } else {
            data.hosts.insert(0, card);
        }
        data.prune_pairing_state();
        let PersistedFleetData {
            hosts,
            controller_profiles,
            ..
        } = &mut *data;
        controller_profiles.reconcile(hosts);
        self.persist_snapshot(data);
    }

    pub fn remove_saved_host(&self, device_id: &str) -> Result<(), String> {
        self.change_fleet_data(|data| {
            data.hosts.retain(|c| c.device_id != device_id);
            data.wol_macs.remove(device_id);
            data.prune_pairing_state();
            data.controller_profiles.reconcile(&data.hosts);
            Ok(())
        })
    }

    pub fn wol_macs(&self) -> HashMap<String, String> {
        self.fleet_data
            .lock()
            .expect("fleet store mutex")
            .wol_macs
            .clone()
    }

    pub fn set_device_wol_mac(&self, device_id: &str, mac: &str) {
        let mut data = self.fleet_data.lock().expect("fleet store mutex");
        if mac.trim().is_empty() {
            data.wol_macs.remove(device_id);
        } else {
            data.wol_macs
                .insert(device_id.to_string(), mac.trim().to_string());
        }
        self.persist_snapshot(data);
    }

    pub fn download_dir(&self) -> String {
        self.fleet_data
            .lock()
            .expect("fleet store mutex")
            .download_dir
            .clone()
    }

    pub fn register_remote_custom_app(
        &self,
        device_id: &str,
        pinned_key: &str,
        app_id: u32,
        title: String,
        cmd: String,
    ) -> Result<(), String> {
        // Local metadata only. Never associate a command with a new device
        // just because discovery reused the previous device's address.
        let key = pinned_key.to_ascii_lowercase();
        if !self.is_paired_pubkey(&key) {
            return Err(crate::ui_language::choose_paired().into());
        }
        self.change_fleet_data(|next| {
            let card = next
                .hosts
                .iter_mut()
                .find(|c| {
                    c.device_id == device_id
                        && c.ed25519_pubkey_hex.eq_ignore_ascii_case(&key)
                        && c.paired
                        && !c.is_self_host
                })
                .ok_or_else(|| crate::ui_language::choose_paired().to_string())?;
            if app_id <= 1
                || title.trim().is_empty()
                || card.apps.iter().any(|a| a.app_id == app_id)
            {
                return Err(crate::ui_language::invalid_settings().into());
            }
            card.apps.push(crate::fleet_discovery::RemoteAppTile {
                app_id,
                title,
                category: "custom".into(),
                supports_hdr10: false,
                cmd: (!cmd.trim().is_empty()).then(|| cmd.trim().to_string()),
            });
            Ok(())
        })
    }
}

#[cfg(test)]
mod pairing_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn writes_are_serialized_off_thread_without_blocking_reads() {
        let identity = VibeIdentity::generate("test").unwrap();
        let store = Arc::new(LocalDesktopStore {
            config_dir: PathBuf::new(),
            identity,
            identity_rec: ControllerIdentityRecord {
                device_uuid: String::new(),
                display_name: String::new(),
                ed25519_pubkey_hex: String::new(),
                pkcs8_hex: String::new(),
            },
            fleet_data: Mutex::default(),
            write_gate: Arc::default(),
        });
        let caller = std::thread::current().id();
        let (begun, started) = tokio::sync::oneshot::channel();
        let (release, paused) = std::sync::mpsc::channel();
        let first = store.clone();
        let writing = tokio::spawn(async move {
            first
                .write(move |s| {
                    assert_ne!(std::thread::current().id(), caller);
                    begun.send(()).unwrap();
                    paused
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    s.fleet_data.lock().unwrap().download_dir = "saved".into();
                })
                .await
        });
        started.await.unwrap();
        assert!(store.download_dir().is_empty());
        assert!(store.write_gate.try_lock().is_err());
        release.send(()).unwrap();
        let next = store.write(|s| s.download_dir()).await.unwrap();
        assert_eq!(next, "saved");
        writing.await.unwrap().unwrap();
    }

    #[test]
    fn rejection_is_scoped_persistent_and_reversible_only_for_the_matching_key() {
        let key = "ab".repeat(32);
        let host: FleetDeviceCard = serde_json::from_value(json!({
            "device_id":"paired-studio","display_name":"Studio","os_family":"windows",
            "endpoint":"192.0.2.1:47999","ed25519_pubkey_hex":key,"route_badge":"lan_direct",
            "rtt_ms":2,"gpu_encoder":"AV1","max_resolution":"1920x1080","max_fps":120,
            "hdr10_capable":true,"paired":true,"is_self_host":false,"connectable":true,"apps":[]
        }))
        .unwrap();
        let mut data = PersistedFleetData {
            hosts: vec![host],
            ..Default::default()
        };
        data.controller_profiles.reconcile(&data.hosts);
        data.controller_profiles
            .apply_live(&key, &json!({"fps":120}))
            .unwrap();
        assert!(data.suspend(&"cd".repeat(32), 0).is_none());
        assert!(data.public_card(&data.hosts[0]).connectable);
        let suspended = data.suspend(&key.to_uppercase(), 0).unwrap();
        assert!(!suspended.paired && !suspended.connectable);
        let mut reloaded: PersistedFleetData =
            serde_json::from_value(serde_json::to_value(&data).unwrap()).unwrap();
        assert!(!reloaded.public_card(&reloaded.hosts[0]).paired);
        reloaded.accept_pairing(&key);
        assert!(reloaded.public_card(&reloaded.hosts[0]).paired);
        assert_eq!(reloaded.controller_profiles.get(&key).unwrap().fps, 120);
        assert!(
            reloaded.suspend(&key, 0).is_none(),
            "a delayed rejection must not undo a new pairing"
        );
    }

    #[test]
    fn custom_remote_app_cmd_and_download_dir_persist_across_reload() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("vvremote-store-test-{unique}"));
        let dl_target = dir.join("custom-downloads");
        let dl_str = dl_target.to_string_lossy().into_owned();
        let key = "cd".repeat(32);

        // Legacy saved_fleet.json without `cmd` on RemoteAppTile must deserialize cleanly.
        let legacy_card: FleetDeviceCard = serde_json::from_value(json!({
            "device_id": "remote-1",
            "display_name": "Studio",
            "os_family": "linux",
            "endpoint": "192.0.2.5:47999",
            "ed25519_pubkey_hex": key,
            "route_badge": "lan_direct",
            "rtt_ms": 2,
            "gpu_encoder": "NVENC",
            "max_resolution": "1920x1080",
            "max_fps": 120,
            "hdr10_capable": true,
            "paired": true,
            "is_self_host": false,
            "connectable": true,
            "apps": [{
                "app_id": 1,
                "title": "Desktop",
                "category": "desktop",
                "supports_hdr10": false
            }]
        }))
        .unwrap();
        assert_eq!(legacy_card.apps[0].cmd, None);

        {
            let store = LocalDesktopStore::open(dir.clone());
            store.upsert_saved_host(legacy_card);
            assert!(
                store
                    .register_remote_custom_app(
                        "remote-1",
                        &"ab".repeat(32),
                        101,
                        "Not saved".into(),
                        String::new()
                    )
                    .is_err()
            );
            store
                .register_remote_custom_app(
                    "remote-1",
                    &key,
                    101,
                    "Blender 4.3".into(),
                    "/usr/bin/blender --background".into(),
                )
                .expect("persist custom app");
            assert!(
                store
                    .update_profile(Some(&key), json!({ "downloadDir": dl_str }))
                    .is_err()
            );
            assert!(
                store
                    .update_profile(None, json!({ "downloadDir": "" }))
                    .is_err()
            );
            store
                .update_profile(None, json!({ "downloadDir": dl_str }))
                .expect("downloadDir should persist via update_profile");
        }

        let reloaded = LocalDesktopStore::open(dir.clone());
        assert_eq!(reloaded.download_dir(), dl_str);
        let hosts = reloaded.saved_hosts();
        let custom = hosts[0]
            .apps
            .iter()
            .find(|a| a.app_id == 101)
            .expect("custom app should persist across reload");
        assert_eq!(custom.title, "Blender 4.3");
        assert_eq!(custom.cmd.as_deref(), Some("/usr/bin/blender --background"));

        let _ = fs::remove_dir_all(&dir);
    }
}
