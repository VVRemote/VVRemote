//! Device identity, not address or app id, determines the controller's stream settings.
use crate::fleet_discovery::FleetDeviceCard;
use crate::stage_supervisor::StageLaunchRequest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ControllerSettings {
    pub resolution: String,
    pub fps: u32,
    pub bitrate_kbps: u32,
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
    pub privacy_curtain: bool,
    pub privacy_screen: bool,
    pub experiment_requests: i32,
    pub virtual_scale: u32,
    pub physical_scale: u32,
}

impl Default for ControllerSettings {
    fn default() -> Self {
        Self {
            resolution: "3840x2160".into(), fps: 240, bitrate_kbps: 80000,
            codec: "auto".into(), enable_hdr10: false, enable_duplex_mic: false,
            auto_sync_clipboard: true, drag_drop_transfer: true,
            render_cursor: true, show_stats: false, display_mode: "virtual".into(),
            direct_touch: true, gamepad_input: true, stream_warnings: true,
            audio_output_mode: "controller".into(),
            as_secondary: false, stretch_to_fit: false, privacy_curtain: false,
            privacy_screen: false,
            virtual_scale: 0, physical_scale: 0, experiment_requests: 0,
        }
    }
}

impl ControllerSettings {
    fn validate(&self) -> Result<(), String> {
        if !matches!(self.resolution.as_str(), "3840x2160"|"2560x1440"|"1920x1080"|"1280x720"|"native"|"host")
            || !matches!(self.fps, 0|30|60|90|120|144|165|240)
            || !(-1..=255).contains(&self.experiment_requests)
            || !(1500..=250000).contains(&self.bitrate_kbps)
            || !matches!(self.codec.as_str(), "auto"|"h264"|"hevc"|"av1")
            || !matches!(self.display_mode.as_str(), "virtual"|"physical"|"mirror")
            || !matches!(self.audio_output_mode.as_str(), "controller"|"host"|"both")
            || [self.physical_scale, self.virtual_scale].iter().any(|s| *s != 0 &&
                !matches!(s, 100|125|150|175|200|225|250|300|350|400|450|500))
        {
            return Err(crate::ui_language::out_of_range().into());
        }
        Ok(())
    }

    pub fn apply(&self, req: &mut StageLaunchRequest) {
        if let Some((w,h)) = self.resolution.split_once('x') {
            req.width = w.parse().unwrap_or(req.width);
            req.height = h.parse().unwrap_or(req.height);
        }
        if self.fps != 0 { req.fps_x100 = self.fps * 100; }
        req.target_max_bitrate_kbps = self.bitrate_kbps;
        req.enable_duplex_mic = self.enable_duplex_mic;
        req.enable_hdr10 = self.enable_hdr10 && self.codec != "h264";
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
#[serde(default)]
pub struct ControllerProfiles {
    // Workbench and native player share a single appearance, across hosts.
    pub theme: ThemeChoice,
    pub language: crate::ui_language::Language,
    pub defaults: ControllerSettings,
    pub devices: HashMap<String, ControllerSettings>,
    // An absent entry is unknown. A known zero means none of the eight are supported.
    pub capabilities: HashMap<String, u8>,
}

impl ControllerProfiles {
    pub fn reconcile(&mut self, hosts: &[FleetDeviceCard]) {
        let keys: std::collections::HashSet<_> = hosts.iter()
            .filter(|h| h.paired && !h.is_self_host)
            .map(|h| h.ed25519_pubkey_hex.trim().to_ascii_lowercase())
            .filter(|k| k.len() == 64 && k.bytes().all(|c| c.is_ascii_hexdigit()))
            .collect();
        if self.defaults.validate().is_err() { self.defaults = ControllerSettings::default(); }
        self.defaults.experiment_requests = self.defaults.experiment_requests.max(0);
        self.devices.retain(|k,s| keys.contains(k) && s.validate().is_ok());
        self.capabilities.retain(|k,_| keys.contains(k));
        for key in keys {
            self.devices.entry(key).or_insert_with(|| ControllerSettings {
                experiment_requests: -1,
                ..self.defaults.clone()
            });
        }
    }

    pub fn get(&self, key: &str) -> Option<&ControllerSettings> {
        self.devices.get(&key.trim().to_ascii_lowercase())
    }

    pub fn set(&mut self, key: Option<&str>, settings: ControllerSettings) -> Result<(), String> {
        settings.validate()?;
        if let Some(k) = key {
            *self.devices.get_mut(&k.trim().to_ascii_lowercase()).ok_or("设备不存在或已解除配对")? = settings;
        } else {
            self.defaults = settings;
            self.defaults.experiment_requests = self.defaults.experiment_requests.max(0);
        }
        Ok(())
    }

    // The pipe never chooses a device or modifies the default template. A launch can
    // only update its own confirmed settings. Diagnostic sessions are deliberately absent.
    pub(crate) fn apply_live(&mut self, key: &str, patch: &Value) -> Result<(), String> {
        let cur = self.get(key).ok_or(crate::ui_language::no_profile())?;
        let mut merged = serde_json::to_value(cur).map_err(|e| e.to_string())?;
        for (field, value) in patch.as_object().ok_or(crate::ui_language::invalid_settings())? {
            if !matches!(field.as_str(), "resolution"|"fps"|"bitrateKbps"|"autoSyncClipboard"
                |"renderCursor"|"showStats"|"privacyCurtain"|"privacyScreen"|"audioOutputMode"
                |"physicalScale"|"virtualScale"|"experimentRequests"
                |"directTouch"|"gamepadInput"|"streamWarnings"|"dragDropTransfer"|"stretchToFit") {
                return Err(crate::ui_language::unsupported_settings().into());
            }
            merged[field] = value.clone();
        }
        self.set(Some(key), serde_json::from_value(merged).map_err(|e| e.to_string())?)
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
    fn new_clipboard_default_preserves_explicit_opt_out() {
        let fresh: ControllerSettings = serde_json::from_value(json!({})).unwrap();
        let opted_out: ControllerSettings = serde_json::from_value(json!({"autoSyncClipboard":false})).unwrap();
        assert!(fresh.auto_sync_clipboard);
        assert!(!opted_out.auto_sync_clipboard);
        let mut profiles = ControllerProfiles::default();
        let id = "cd".repeat(32);
        profiles.reconcile(&[device(&id,true)]);
        assert!(profiles.get(&id).unwrap().auto_sync_clipboard);
        profiles.apply_live(&id, &json!({"autoSyncClipboard":false})).unwrap();
        profiles.reconcile(&[device(&id,true)]);
        assert!(!profiles.get(&id).unwrap().auto_sync_clipboard);
        assert!(profiles.defaults.auto_sync_clipboard);
    }

    #[test]
    fn copy_once_preserve_rediscovery_and_forget_on_removal() {
        let a = "AB".repeat(32);
        let b = "12".repeat(32);
        let mut profiles = ControllerProfiles::default();
        profiles.reconcile(&[device(&a,true), device(&b,false)]);
        assert_eq!(profiles.devices.len(), 1);
        profiles.defaults.fps = 60;
        profiles.reconcile(&[device(&a,true), device(&b,true)]);
        assert_eq!(profiles.get(&a).unwrap().fps, 240);
        assert_eq!(profiles.get(&b).unwrap().fps, 60);
        profiles.apply_live(&a, &json!({"showStats":true,"bitrateKbps":47000,"fps":0,"privacyScreen":true})).unwrap();
        assert!(!profiles.defaults.show_stats);
        assert!(!profiles.defaults.privacy_screen);
        assert!(profiles.get(&a).unwrap().privacy_screen);
        assert!(!profiles.get(&a).unwrap().privacy_curtain);
        assert_eq!(profiles.get(&b).unwrap().bitrate_kbps, 80000);
        assert_eq!(profiles.get(&a).unwrap().fps, 0);
        let copy: ControllerProfiles = serde_json::from_str(&serde_json::to_string(&profiles).unwrap()).unwrap();
        assert_eq!(copy, profiles);
        assert!(profiles.apply_live(&a, &json!({"fps":999})).is_err());
        assert!(profiles.apply_live(&a, &json!({"networkDebug":true})).is_err());
        assert_eq!(profiles, copy);
        profiles.capabilities.insert(a.to_ascii_lowercase(), 0);
        profiles.capabilities.insert(b.to_ascii_lowercase(), 7);
        profiles.reconcile(&[device(&b,true)]);
        assert_eq!(profiles.capabilities.get(&b),Some(&7));
        assert!(!profiles.capabilities.contains_key(&a.to_ascii_lowercase()));
        assert!(profiles.apply_live(&a, &json!({"fps":90})).is_err());
        profiles.reconcile(&[device(&a,true)]);
        let mut inherited = profiles.defaults.clone();
        inherited.experiment_requests = -1;
        assert_eq!(profiles.get(&a).unwrap(), &inherited);
        assert!(profiles.get(&b).is_none());
    }
}

#[test]
fn appearance_is_a_choice_not_the_current_palette() {
    assert_eq!(ControllerProfiles::default().theme, ThemeChoice::System);
    for theme in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
        let profiles = ControllerProfiles { theme, ..Default::default() };
        let stored = serde_json::to_value(&profiles).unwrap();
        assert_eq!(stored["theme"], theme.tag());
        assert_eq!(serde_json::from_value::<ControllerProfiles>(stored).unwrap(), profiles);
    }
    assert!(serde_json::from_str::<ThemeChoice>("true").is_err());
    assert!(serde_json::from_str::<ThemeChoice>("\"unknown\"").is_err());
}
