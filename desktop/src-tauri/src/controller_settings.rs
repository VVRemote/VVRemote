//! Device identity, not address or app id, determines the controller's stream settings.
use crate::fleet_discovery::FleetDeviceCard;
use crate::stage_supervisor::StageLaunchRequest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ControllerSettings {
    pub resolution: String,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub p2p_resolution: String,
    pub p2p_fps: i32,
    pub p2p_bitrate_kbps: u32,
    pub relay_resolution: String,
    pub relay_fps: i32,
    pub relay_bitrate_kbps: u32,
    pub codec: String,
    pub enable_hdr10: bool,
    pub enable_duplex_mic: bool,
    pub auto_sync_clipboard: bool,
    pub drag_drop_transfer: bool,
    pub render_cursor: bool,
    pub direct_touch: bool,
    pub gamepad_input: bool,
    pub stream_warnings: bool,
    pub show_stats: bool,
    pub display_mode: String,
    pub audio_output_mode: String,
    pub as_secondary: bool,
    pub stretch_to_fit: bool,
    pub viewport_mode: String,
    pub viewport_zoom_percent: u32,
    pub privacy_curtain: bool,
    pub privacy_screen: bool,
    pub experiment_requests: i32,
    pub virtual_scale: u32,
    pub physical_scale: u32,
}

impl Default for ControllerSettings {
    fn default() -> Self {
        Self {
            resolution: "native".into(),
            fps: 240,
            bitrate_kbps: 80000,
            p2p_resolution: "lan".into(),
            p2p_fps: -1,
            p2p_bitrate_kbps: 0,
            relay_resolution: "lan".into(),
            relay_fps: -1,
            relay_bitrate_kbps: 0,
            codec: "auto".into(),
            enable_hdr10: false,
            enable_duplex_mic: false,
            auto_sync_clipboard: true,
            drag_drop_transfer: true,
            render_cursor: true,
            show_stats: false,
            display_mode: "virtual".into(),
            direct_touch: true,
            gamepad_input: true,
            stream_warnings: true,
            audio_output_mode: "controller".into(),
            as_secondary: false,
            stretch_to_fit: false,
            privacy_curtain: false,
            viewport_mode: "auto".into(),
            viewport_zoom_percent: 100,
            privacy_screen: false,
            virtual_scale: 0,
            physical_scale: 0,
            experiment_requests: 0,
        }
    }
}

impl ControllerSettings {
    fn validate(&self) -> Result<(), String> {
        let valid_tier_res = |s: &str| {
            matches!(
                s,
                "lan" | "3840x2160" | "2560x1440" | "1920x1080" | "1280x720" | "native" | "host"
            )
        };
        let valid_tier_fps = |f: i32| matches!(f, -1 | 0 | 30 | 60 | 90 | 120 | 144 | 165 | 240);
        let valid_tier_br = |b: u32| b == 0 || (1500..=250000).contains(&b);
        if !matches!(
            self.resolution.as_str(),
            "3840x2160" | "2560x1440" | "1920x1080" | "1280x720" | "native" | "host"
        ) || !matches!(self.fps, 0 | 30 | 60 | 90 | 120 | 144 | 165 | 240)
            || !valid_tier_res(self.p2p_resolution.as_str())
            || !valid_tier_res(self.relay_resolution.as_str())
            || !valid_tier_fps(self.p2p_fps)
            || !valid_tier_fps(self.relay_fps)
            || !valid_tier_br(self.p2p_bitrate_kbps)
            || !valid_tier_br(self.relay_bitrate_kbps)
            || !(-1..=255).contains(&self.experiment_requests)
            || !(1500..=250000).contains(&self.bitrate_kbps)
            || !matches!(self.codec.as_str(), "auto" | "h264" | "hevc" | "av1")
            || !matches!(
                self.display_mode.as_str(),
                "virtual" | "physical" | "mirror"
            )
            || !matches!(
                self.audio_output_mode.as_str(),
                "controller" | "host" | "both"
            )
            || !matches!(
                self.viewport_mode.as_str(),
                "auto" | "fit" | "actual" | "stretch" | "custom"
            )
            || !(50..=200).contains(&self.viewport_zoom_percent)
            || [self.physical_scale, self.virtual_scale].iter().any(|s| {
                *s != 0
                    && !matches!(
                        s,
                        100 | 125 | 150 | 175 | 200 | 225 | 250 | 300 | 350 | 400 | 450 | 500
                    )
            })
        {
            return Err(crate::ui_language::out_of_range().into());
        }
        Ok(())
    }

    pub fn apply(&self, req: &mut StageLaunchRequest) {
        let ep = req.target_endpoint.trim();
        let is_off_lan = ep.starts_with("10.144.")
            || ep.starts_with("[fd56:5350:0100:")
            || !is_strict_lan_endpoint(ep);
        let eff_res = if is_off_lan && self.p2p_resolution != "lan" {
            self.p2p_resolution.as_str()
        } else {
            self.resolution.as_str()
        };
        let eff_fps = if is_off_lan && self.p2p_fps >= 0 {
            self.p2p_fps as u32
        } else {
            self.fps
        };
        let eff_br = if is_off_lan && self.p2p_bitrate_kbps > 0 {
            self.p2p_bitrate_kbps
        } else {
            self.bitrate_kbps
        };
        if let Some((w, h)) = eff_res.split_once('x') {
            req.width = w.parse().unwrap_or(req.width);
            req.height = h.parse().unwrap_or(req.height);
        }
        if eff_fps != 0 {
            req.fps_x100 = eff_fps * 100;
        }
        req.target_max_bitrate_kbps = eff_br;
        req.enable_duplex_mic = self.enable_duplex_mic;
        req.enable_hdr10 = self.enable_hdr10 && self.codec != "h264";
    }
}

fn is_strict_lan_endpoint(endpoint: &str) -> bool {
    let host = endpoint
        .strip_prefix('[')
        .and_then(|s| s.split_once(']').map(|(h, _)| h))
        .or_else(|| endpoint.rsplit_once(':').map(|(h, _)| h))
        .unwrap_or(endpoint)
        .trim();
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            let o = v4.octets();
            if (o[0] == 10 && (o[1] == 144 || o[1] == 126))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
            {
                return false;
            }
            v4.is_private() || v4.is_loopback() || v4.is_link_local()
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                let o = v4.octets();
                if (o[0] == 10 && (o[1] == 144 || o[1] == 126))
                    || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                {
                    return false;
                }
                return v4.is_private() || v4.is_loopback() || v4.is_link_local();
            }
            v6.is_loopback() || v6.is_unicast_link_local()
        }
        Err(_) => host.eq_ignore_ascii_case("localhost") || host.ends_with(".local"),
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn tag(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    #[cfg(feature = "desktop-shell")]
    pub fn native(self) -> Option<tauri::Theme> {
        match self {
            Self::System => None,
            Self::Light => Some(tauri::Theme::Light),
            Self::Dark => Some(tauri::Theme::Dark),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(from = "StoredProfiles")]
pub struct ControllerProfiles {
    // Workbench and native player share a single appearance, across hosts.
    pub theme: ThemeChoice,
    pub language: crate::ui_language::Language,
    pub defaults: ControllerSettings,
    // Keep resolved values for both the player and webview. An empty set means
    // follow all defaults. Only legacy snapshots have no entry for a device.
    pub devices: HashMap<String, ControllerSettings>,
    pub overrides: HashMap<String, BTreeSet<String>>,
    // An absent entry is unknown. A known zero means none of the eight are supported.
    pub capabilities: HashMap<String, u8>,
}

// Read old snapshots before serde fills omitted settings with factory values.
// A field unknown to an older client must follow the user's current default.
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredProfiles {
    theme: ThemeChoice,
    language: crate::ui_language::Language,
    defaults: ControllerSettings,
    devices: HashMap<String, Value>,
    overrides: HashMap<String, BTreeSet<String>>,
    capabilities: HashMap<String, u8>,
}

impl From<StoredProfiles> for ControllerProfiles {
    fn from(stored: StoredProfiles) -> Self {
        let mut defaults = stored.defaults;
        if defaults.validate().is_err() {
            defaults = ControllerSettings::default();
        }
        let inherited = defaults.inherited().fields();
        let mut devices = HashMap::new();
        for (key, raw) in stored.devices {
            let Some(fields) = raw.as_object() else {
                continue;
            };
            let pinned = stored.overrides.get(&key);
            let mut merged = inherited.clone();
            for (field, value) in fields {
                if merged.get(field).is_some()
                    && (player_scale(field) || pinned.is_none_or(|keys| keys.contains(field)))
                {
                    merged[field] = value.clone();
                }
            }
            if let Ok(settings) = ControllerSettings::checked(merged) {
                devices.insert(key, settings);
            }
        }
        Self {
            theme: stored.theme,
            language: stored.language,
            defaults,
            devices,
            overrides: stored.overrides,
            capabilities: stored.capabilities,
        }
    }
}

fn player_scale(field: &str) -> bool {
    matches!(field, "virtualScale" | "physicalScale")
}

impl ControllerSettings {
    // Display scaling belongs to the paired display. Experiments have their
    // own inheritance sentinel, interpreted by the player at launch.
    fn inherited(&self) -> Self {
        Self {
            experiment_requests: -1,
            virtual_scale: 0,
            physical_scale: 0,
            ..self.clone()
        }
    }

    fn fields(&self) -> Value {
        serde_json::to_value(self).expect("controller settings contain only primitive fields")
    }

    fn checked(fields: Value) -> Result<Self, String> {
        let settings: Self = serde_json::from_value(fields)
            .map_err(|_| crate::ui_language::invalid_settings().to_string())?;
        settings.validate()?;
        Ok(settings)
    }
}

impl ControllerProfiles {
    pub fn reconcile(&mut self, hosts: &[FleetDeviceCard]) {
        let keys: std::collections::HashSet<_> = hosts
            .iter()
            .filter(|h| h.paired && !h.is_self_host)
            .map(|h| h.ed25519_pubkey_hex.trim().to_ascii_lowercase())
            .filter(|k| k.len() == 64 && k.bytes().all(|c| c.is_ascii_hexdigit()))
            .collect();
        if self.defaults.validate().is_err() {
            self.defaults = ControllerSettings::default();
        }
        self.defaults.experiment_requests = self.defaults.experiment_requests.max(0);
        self.devices
            .retain(|k, s| keys.contains(k) && s.validate().is_ok());
        self.overrides.retain(|k, _| self.devices.contains_key(k));
        self.capabilities.retain(|k, _| keys.contains(k));
        let inherited = self.defaults.inherited();
        for key in keys {
            let profile = self
                .devices
                .entry(key.clone())
                .or_insert_with(|| inherited.clone());
            self.overrides.entry(key).or_insert_with(|| {
                // Older snapshots did not record which fields were edited.
                // Preserve differences, including explicit experiment masks.
                let baseline = inherited.fields();
                profile
                    .fields()
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(field, value)| !player_scale(field) && baseline[*field] != **value)
                    .map(|(field, _)| field.clone())
                    .collect()
            });
        }
    }

    pub fn get(&self, key: &str) -> Option<&ControllerSettings> {
        self.devices.get(&key.trim().to_ascii_lowercase())
    }

    // The workbench submits just the fields it changed. A null value resumes
    // following the current default, even when the displayed values match.
    pub fn set(&mut self, key: Option<&str>, patch: &Value) -> Result<(), String> {
        let changes = patch
            .as_object()
            .ok_or(crate::ui_language::invalid_settings())?;
        if changes.keys().any(|field| player_scale(field)) {
            return Err(crate::ui_language::unsupported_settings().into());
        }
        if let Some(key) = key {
            return self.patch_device(key, changes);
        }
        let mut merged = self.defaults.fields();
        for (field, value) in changes {
            if merged.get(field).is_none() || value.is_null() {
                return Err(crate::ui_language::unsupported_settings().into());
            }
            merged[field] = value.clone();
        }
        let mut defaults = ControllerSettings::checked(merged)?;
        defaults.experiment_requests = defaults.experiment_requests.max(0);
        let inherited = defaults.inherited().fields();
        for (key, device) in &mut self.devices {
            let pinned = self
                .overrides
                .get(key)
                .ok_or(crate::ui_language::no_profile())?;
            let mut effective = device.fields();
            for field in changes.keys().filter(|field| !pinned.contains(*field)) {
                effective[field] = inherited[field].clone();
            }
            *device = ControllerSettings::checked(effective)?;
        }
        self.defaults = defaults;
        Ok(())
    }

    fn patch_device(
        &mut self,
        key: &str,
        changes: &serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        let key = key.trim().to_ascii_lowercase();
        let device = self
            .devices
            .get_mut(&key)
            .ok_or(crate::ui_language::no_profile())?;
        let mut merged = device.fields();
        let mut pinned = self
            .overrides
            .get(&key)
            .ok_or(crate::ui_language::no_profile())?
            .clone();
        let inherited = self.defaults.inherited().fields();
        for (field, value) in changes {
            if merged.get(field).is_none() {
                return Err(crate::ui_language::unsupported_settings().into());
            }
            if value.is_null() || (field == "experimentRequests" && value == -1) {
                pinned.remove(field);
                merged[field] = inherited[field].clone();
            } else {
                if !player_scale(field) {
                    pinned.insert(field.clone());
                }
                merged[field] = value.clone();
            }
        }
        *device = ControllerSettings::checked(merged)?;
        self.overrides.insert(key, pinned);
        Ok(())
    }

    // The pipe never chooses a device or modifies the default template. A launch can
    // only update its own confirmed settings. Diagnostic sessions are deliberately absent.
    pub(crate) fn apply_live(&mut self, key: &str, patch: &Value) -> Result<(), String> {
        let changes = patch
            .as_object()
            .ok_or(crate::ui_language::invalid_settings())?;
        for (field, value) in changes {
            if value.is_null()
                || !matches!(
                    field.as_str(),
                    "resolution"
                        | "fps"
                        | "bitrateKbps"
                        | "p2pResolution"
                        | "p2pFps"
                        | "p2pBitrateKbps"
                        | "relayResolution"
                        | "relayFps"
                        | "relayBitrateKbps"
                        | "autoSyncClipboard"
                        | "renderCursor"
                        | "showStats"
                        | "privacyCurtain"
                        | "privacyScreen"
                        | "audioOutputMode"
                        | "physicalScale"
                        | "virtualScale"
                        | "experimentRequests"
                        | "directTouch"
                        | "gamepadInput"
                        | "streamWarnings"
                        | "dragDropTransfer"
                        | "stretchToFit"
                        | "viewportMode"
                        | "viewportZoomPercent"
                )
            {
                return Err(crate::ui_language::unsupported_settings().into());
            }
        }
        self.patch_device(key, changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn device(id: &str, paired: bool) -> FleetDeviceCard {
        serde_json::from_value(json!({"device_id":id,"display_name":"screen","os_family":"windows",
            "endpoint":"192.0.2.1:47999","ed25519_pubkey_hex":id,"route_badge":"lan_direct",
            "rtt_ms":1,"gpu_encoder":"","max_resolution":"1920x1080","max_fps":120,"hdr10_capable":true,
            "paired":paired,"is_self_host":false,"connectable":paired,"apps":[]})).unwrap()
    }

    #[test]
    fn viewport_follows_defaults_without_changing_host_geometry_or_other_devices() {
        let a = "ab".repeat(32);
        let b = "cd".repeat(32);
        let mut profiles = ControllerProfiles::default();
        profiles.reconcile(&[device(&a, true), device(&b, true)]);
        profiles.set(None, &json!({"stretchToFit":true})).unwrap();
        assert_eq!(profiles.get(&a).unwrap().viewport_mode, "auto");
        profiles
            .apply_live(
                &a,
                &json!({"viewportMode":"custom","viewportZoomPercent":150}),
            )
            .unwrap();
        profiles
            .set(
                None,
                &json!({"viewportMode":"actual","viewportZoomPercent":75}),
            )
            .unwrap();
        let before = profiles.clone();
        assert!(
            profiles
                .apply_live(&a, &json!({"viewportMode":"unknown"}))
                .is_err()
        );
        assert!(
            profiles
                .apply_live(&a, &json!({"viewportZoomPercent":201}))
                .is_err()
        );
        assert_eq!(profiles, before);
        let view = profiles.get(&a).unwrap();
        assert_eq!(
            (view.viewport_mode.as_str(), view.viewport_zoom_percent),
            ("custom", 150)
        );
        assert!(view.stretch_to_fit);
        profiles
            .set(
                Some(&a),
                &json!({"viewportMode":null,"viewportZoomPercent":null}),
            )
            .unwrap();
        assert_eq!(profiles.get(&a), profiles.get(&b));
        assert_eq!(profiles.get(&b).unwrap().viewport_mode, "actual");
    }

    #[test]
    fn new_clipboard_default_preserves_explicit_opt_out() {
        let fresh: ControllerSettings = serde_json::from_value(json!({})).unwrap();
        let opted_out: ControllerSettings =
            serde_json::from_value(json!({"autoSyncClipboard":false})).unwrap();
        assert!(fresh.auto_sync_clipboard);
        assert!(!opted_out.auto_sync_clipboard);
        let mut profiles = ControllerProfiles::default();
        let id = "cd".repeat(32);
        profiles.reconcile(&[device(&id, true)]);
        assert!(profiles.get(&id).unwrap().auto_sync_clipboard);
        profiles
            .apply_live(&id, &json!({"autoSyncClipboard":false}))
            .unwrap();
        profiles.reconcile(&[device(&id, true)]);
        assert!(!profiles.get(&id).unwrap().auto_sync_clipboard);
        assert!(profiles.defaults.auto_sync_clipboard);
    }

    #[test]
    fn follow_defaults_preserve_rediscovery_and_forget_on_removal() {
        let a = "AB".repeat(32);
        let b = "12".repeat(32);
        let mut profiles = ControllerProfiles::default();
        profiles.reconcile(&[device(&a, true), device(&b, false)]);
        assert_eq!(profiles.devices.len(), 1);
        profiles.set(None, &json!({"fps":60})).unwrap();
        profiles.reconcile(&[device(&a, true), device(&b, true)]);
        assert_eq!(profiles.get(&a).unwrap().fps, 60);
        assert_eq!(profiles.get(&b).unwrap().fps, 60);
        profiles
            .apply_live(
                &a,
                &json!({"showStats":true,"bitrateKbps":47000,"fps":0,"privacyScreen":true}),
            )
            .unwrap();
        assert!(!profiles.defaults.show_stats);
        assert!(!profiles.defaults.privacy_screen);
        assert!(profiles.get(&a).unwrap().privacy_screen);
        assert!(!profiles.get(&a).unwrap().privacy_curtain);
        assert_eq!(profiles.get(&b).unwrap().bitrate_kbps, 80000);
        assert_eq!(profiles.get(&a).unwrap().fps, 0);
        let copy: ControllerProfiles =
            serde_json::from_str(&serde_json::to_string(&profiles).unwrap()).unwrap();
        assert_eq!(copy, profiles);
        assert!(profiles.apply_live(&a, &json!({"fps":999})).is_err());
        assert!(
            profiles
                .apply_live(&a, &json!({"networkDebug":true}))
                .is_err()
        );
        assert_eq!(profiles, copy);
        profiles.capabilities.insert(a.to_ascii_lowercase(), 0);
        profiles.capabilities.insert(b.to_ascii_lowercase(), 7);
        profiles.reconcile(&[device(&b, true)]);
        assert!(!profiles.overrides.contains_key(&a.to_ascii_lowercase()));
        assert_eq!(profiles.capabilities.get(&b), Some(&7));
        assert!(!profiles.capabilities.contains_key(&a.to_ascii_lowercase()));
        assert!(profiles.apply_live(&a, &json!({"fps":90})).is_err());
        profiles.reconcile(&[device(&a, true)]);
        let mut inherited = profiles.defaults.clone();
        inherited.experiment_requests = -1;
        assert_eq!(profiles.get(&a).unwrap(), &inherited);
        assert!(profiles.get(&b).is_none());
    }

    #[test]
    fn edits_survive_matching_defaults_and_restore_individually_across_routes() {
        let a = "ab".repeat(32);
        let b = "ef".repeat(32);
        let hosts = [device(&a, true), device(&b, true)];
        let mut profiles = ControllerProfiles::default();
        profiles.reconcile(&hosts);
        profiles
            .set(Some(&a), &json!({"codec":"hevc", "p2pBitrateKbps":24000}))
            .unwrap();
        profiles
            .apply_live(
                &a,
                &json!({"relayFps":60, "virtualScale":175, "physicalScale":150}),
            )
            .unwrap();
        profiles
            .set(None, &json!({"codec":"hevc", "fps":144, "relayFps":60}))
            .unwrap();
        let mut profiles: ControllerProfiles =
            serde_json::from_value(serde_json::to_value(profiles).unwrap()).unwrap();
        profiles.reconcile(&hosts);
        profiles
            .set(
                None,
                &json!({"codec":"av1", "fps":120, "relayFps":30, "p2pBitrateKbps":32000}),
            )
            .unwrap();
        let saved = profiles.get(&a).unwrap();
        assert_eq!(
            (
                saved.codec.as_str(),
                saved.fps,
                saved.relay_fps,
                saved.p2p_bitrate_kbps
            ),
            ("hevc", 120, 60, 24000)
        );
        assert_eq!(profiles.get(&b).unwrap(), &profiles.defaults.inherited());
        assert_eq!(profiles.overrides[&a].len(), 3);
        profiles
            .set(Some(&a), &json!({"relayFps":null, "codec":null}))
            .unwrap();
        profiles
            .set(None, &json!({"relayFps":-1, "p2pBitrateKbps":0}))
            .unwrap();
        let saved = profiles.get(&a).unwrap();
        assert_eq!(
            (
                saved.codec.as_str(),
                saved.relay_fps,
                saved.p2p_bitrate_kbps
            ),
            ("av1", -1, 24000)
        );
        assert_eq!((saved.virtual_scale, saved.physical_scale), (175, 150));
        assert_eq!(
            profiles.overrides[&a],
            BTreeSet::from(["p2pBitrateKbps".into()])
        );
    }

    #[test]
    fn migrate_snapshots_preserves_differences_and_explicit_experiment_zero() {
        let id = "12".repeat(32);
        let old = ControllerSettings {
            bitrate_kbps: 65000,
            experiment_requests: 0,
            physical_scale: 150,
            ..Default::default()
        };
        let mut profiles: ControllerProfiles = serde_json::from_value(json!({
            "defaults": ControllerSettings::default(), "devices": { (id.clone()): old }
        }))
        .unwrap();
        profiles.reconcile(&[device(&id, true)]);
        assert_eq!(
            profiles.overrides[&id],
            BTreeSet::from(["bitrateKbps".into(), "experimentRequests".into()])
        );
        profiles
            .set(
                None,
                &json!({"fps":60, "bitrateKbps":50000, "experimentRequests":127}),
            )
            .unwrap();
        let saved = profiles.get(&id).unwrap();
        assert_eq!(
            (saved.fps, saved.bitrate_kbps, saved.experiment_requests),
            (60, 65000, 0)
        );
        profiles
            .set(Some(&id), &json!({"experimentRequests":null}))
            .unwrap();
        profiles
            .apply_live(&id, &json!({"experimentRequests":127}))
            .unwrap();
        profiles
            .set(None, &json!({"experimentRequests":8}))
            .unwrap();
        assert_eq!(profiles.get(&id).unwrap().experiment_requests, 127);
        profiles
            .apply_live(&id, &json!({"experimentRequests":-1}))
            .unwrap();
        assert_eq!(profiles.get(&id).unwrap().experiment_requests, -1);
        assert!(!profiles.overrides[&id].contains("experimentRequests"));
        assert_eq!(profiles.get(&id).unwrap().physical_scale, 150);
    }

    #[test]
    fn older_snapshots_follow_fields_that_did_not_exist_when_saved() {
        let id = "12".repeat(32);
        let mut profiles: ControllerProfiles = serde_json::from_value(json!({
            "defaults":{"fps":120,"autoSyncClipboard":false,"experimentRequests":127},
            "devices":{ (id.clone()): {"fps":60} }
        }))
        .unwrap();
        profiles.reconcile(&[device(&id, true)]);
        let saved = profiles.get(&id).unwrap();
        assert_eq!(saved.experiment_requests, -1);
        assert!(!saved.auto_sync_clipboard);
        assert_eq!(profiles.overrides[&id], BTreeSet::from(["fps".into()]));
    }

    #[test]
    fn invalid_changes_cannot_reset_overrides_or_write_to_another_scope() {
        let id = "56".repeat(32);
        let mut profiles = ControllerProfiles::default();
        profiles.reconcile(&[device(&id, true)]);
        profiles
            .set(Some(&id), &json!({"resolution":"host"}))
            .unwrap();
        let before = profiles.clone();
        assert!(
            profiles
                .set(Some(&id), &json!({"resolution":null, "fps":999}))
                .is_err()
        );
        assert!(profiles.set(None, &json!({"fps":null})).is_err());
        assert!(
            profiles
                .set(Some(&id), &json!({"physicalScale":150}))
                .is_err()
        );
        assert!(
            profiles
                .set(Some(&id), &json!({"networkDebug":true}))
                .is_err()
        );
        assert!(
            profiles
                .set(Some("removed"), &json!({"showStats":true}))
                .is_err()
        );
        assert!(
            profiles
                .apply_live(&id, &json!({"resolution":null}))
                .is_err()
        );
        assert_eq!(profiles, before);
    }

    #[test]
    fn three_tier_route_profiles_inherit_lan_by_default_and_persist_independently() {
        let id = "ef".repeat(32);
        let mut profiles = ControllerProfiles::default();
        profiles.reconcile(&[device(&id, true)]);

        let base_req = |ep: &str| StageLaunchRequest {
            target_endpoint: ep.into(),
            client_ed25519_pubkey_hex: String::new(),
            client_pkcs8_hex: String::new(),
            pinned_server_ed25519_hex: id.clone(),
            app_id: 1,
            width: 1920,
            height: 1080,
            fps_x100: 6000,
            target_max_bitrate_kbps: 20000,
            display_index: 0,
            enable_hdr10: false,
            enable_duplex_mic: false,
            target_supports_vsp1: true,
            easytier_pipe_json: String::new(),
        };

        // A new device follows the local display across routes. The worker
        // probes the pixel size on launch and keeps explicit profiles intact.
        assert_eq!(profiles.get(&id).unwrap().resolution, "native");
        let mut off_lan_inherited = base_req("10.144.0.8:47999");
        off_lan_inherited.width = 2560;
        off_lan_inherited.height = 1440;
        profiles.get(&id).unwrap().apply(&mut off_lan_inherited);
        assert_eq!(
            (off_lan_inherited.width, off_lan_inherited.height),
            (2560, 1440)
        );
        profiles
            .apply_live(&id, &json!({"resolution":"3840x2160"}))
            .unwrap();
        profiles.get(&id).unwrap().apply(&mut off_lan_inherited);
        assert_eq!(off_lan_inherited.width, 3840);
        assert_eq!(profiles.defaults.resolution, "native");
        assert_eq!(off_lan_inherited.fps_x100, 24000);
        assert_eq!(off_lan_inherited.target_max_bitrate_kbps, 80000);

        // Live-editing P2P and Relay saves independently without mutating LAN.
        profiles
            .apply_live(
                &id,
                &json!({
                    "p2pResolution": "2560x1440",
                    "p2pFps": 120,
                    "p2pBitrateKbps": 32000,
                    "relayBitrateKbps": 12000
                }),
            )
            .unwrap();
        let saved = profiles.get(&id).unwrap();
        assert_eq!(saved.resolution, "3840x2160");
        assert_eq!(saved.fps, 240);
        assert_eq!(saved.bitrate_kbps, 80000);
        assert_eq!(saved.p2p_bitrate_kbps, 32000);
        assert_eq!(saved.relay_bitrate_kbps, 12000);
        assert_eq!(saved.relay_resolution, "lan");
        assert_eq!(saved.relay_fps, -1);

        let mut lan_req = base_req("192.168.1.20:47999");
        saved.apply(&mut lan_req);
        assert_eq!(lan_req.width, 3840);
        assert_eq!(lan_req.target_max_bitrate_kbps, 80000);

        let mut p2p_req = base_req("10.144.0.8:47999");
        saved.apply(&mut p2p_req);
        assert_eq!(p2p_req.width, 2560);
        assert_eq!(p2p_req.height, 1440);
        assert_eq!(p2p_req.fps_x100, 12000);
        assert_eq!(p2p_req.target_max_bitrate_kbps, 32000);

        // Out-of-range P2P/Relay bitrates (neither 0 nor 1500..=250000) are rejected.
        assert!(
            profiles
                .apply_live(&id, &json!({"p2pBitrateKbps": 500}))
                .is_err()
        );
        assert!(
            profiles
                .apply_live(&id, &json!({"relayBitrateKbps": 300000}))
                .is_err()
        );
    }
}

#[test]
fn appearance_is_a_choice_not_the_current_palette() {
    assert_eq!(ControllerProfiles::default().theme, ThemeChoice::System);
    for theme in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
        let profiles = ControllerProfiles {
            theme,
            ..Default::default()
        };
        let stored = serde_json::to_value(&profiles).unwrap();
        assert_eq!(stored["theme"], theme.tag());
        assert_eq!(
            serde_json::from_value::<ControllerProfiles>(stored).unwrap(),
            profiles
        );
    }
    assert!(serde_json::from_str::<ThemeChoice>("true").is_err());
    assert!(serde_json::from_str::<ThemeChoice>("\"unknown\"").is_err());
}
