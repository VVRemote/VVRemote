//! Typed, serializable error payloads shared across the Tauri IPC boundary.
//!
//! Raw transport, QUIC, and OS error strings are never interpolated into
//! user-facing messages. Instead, they are mapped to stable semantic error
//! codes. Pairing errors can contain invitation data, so only their codes
//! cross IPC. Other operations may supply optional technical details.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiErrorPayload {
    pub code: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technical_detail: Option<String>,
}

impl UiErrorPayload {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            params: Vec::new(),
            technical_detail: None,
        }
    }

    pub fn with_params(code: impl Into<String>, params: Vec<String>) -> Self {
        Self {
            code: code.into(),
            params,
            technical_detail: None,
        }
    }

    pub fn with_detail(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::with_params_and_detail(code, Vec::new(), detail)
    }

    pub fn with_params_and_detail(
        code: impl Into<String>,
        params: Vec<String>,
        detail: impl Into<String>,
    ) -> Self {
        let raw = detail.into();
        let trimmed = raw.trim();
        Self {
            code: code.into(),
            params,
            technical_detail: if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            },
        }
    }

    pub fn settings_save_failed(detail: impl Into<String>) -> Self {
        Self::with_detail("settings.saveFailed", detail)
    }

    /// Returns a plain-language localized message for the active UI language
    /// without interpolating raw transport or system errors.
    pub fn localized_message(&self) -> String {
        use crate::ui_language as lang;
        let p0 = self.params.first().map(String::as_str).unwrap_or("");
        match self.code.as_str() {
            // Pairing
            "pair.invalidUri" => lang::pair_invalid_uri().to_string(),
            "pair.invalidPinOrKey" => lang::pin_or_key().to_string(),
            "pair.invalidAddress" => {
                if p0.is_empty() {
                    lang::pair_invalid_address().to_string()
                } else {
                    lang::pair_invalid_address_for(p0)
                }
            }
            "pair.remoteRequiresKey" => lang::remote_requires_key().to_string(),
            "pair.selfLoopback" => lang::self_connection().to_string(),
            "pair.busy" => lang::pair_busy().to_string(),
            "pair.rejected" => lang::pair_rejected().to_string(),
            "pair.securityVerificationFailed" => lang::pair_security_failed().to_string(),
            "pair.timeout" => lang::pair_timeout().to_string(),
            "pair.connectFailed" => lang::pair_connect_failed().to_string(),
            "pair.meshUnavailable" => lang::mesh_pair_unavailable().to_string(),
            // File transfer
            "transfer.selectLocalFile" => lang::select_local_file().to_string(),
            "transfer.sourceUnreadable" => lang::transfer_source_unreadable(p0),
            "transfer.symlinkUnsupported" => lang::symlink().to_string(),
            "transfer.notRegularFile" => lang::not_file(p0),
            "transfer.pairFirst" => lang::pair_first().to_string(),
            "transfer.resolveFailed" => lang::resolve_host_failed(p0),
            "transfer.timeout" | "ime.timeout" if p0.is_empty() => {
                lang::connection_timeout().to_string()
            }
            "transfer.timeout" => lang::host_timeout(p0),
            "transfer.failed" => lang::transfer_generic_failed().to_string(),
            // IME / remote text
            "ime.emptyText" => lang::empty_text().to_string(),
            "ime.untrusted" => lang::untrusted().to_string(),
            "ime.resolveFailed" => lang::resolve_host_failed(p0),
            "ime.timeout" => lang::host_timeout(p0),
            "ime.failed" => lang::ime_send_failed().to_string(),
            // Clipboard
            "clipboard.pairFirst" => lang::pair_host().to_string(),
            "clipboard.timeout" => lang::clipboard_timeout().to_string(),
            "clipboard.invalid" => lang::clipboard_invalid().to_string(),
            "clipboard.empty" => lang::clipboard_empty().to_string(),
            "clipboard.failed" => lang::clipboard_failed().to_string(),
            // Settings
            "settings.saveFailed" => lang::settings_save_failed().to_string(),
            _ => lang::unknown_error().to_string(),
        }
    }
}

/// Classifies raw pairing errors emitted by `vibe-quic-core` (`client_pair.rs`,
/// `pake_pair.rs`), `quinn`, or DNS resolution into a typed `UiErrorPayload`.
pub fn map_pair_error(raw: impl Into<String>) -> UiErrorPayload {
    let detail = raw.into();
    let lower = detail.to_ascii_lowercase();

    if lower.contains("self-loopback") || lower.contains("selfloopback") || lower.contains("(409)")
    {
        return UiErrorPayload::new("pair.selfLoopback");
    }
    if lower.contains("enrollment uri")
        || lower.contains("unsupported uri scheme")
        || lower.contains("hex string")
        || lower.contains("invalid hex")
        || lower.contains("empty pairing pin")
    {
        return UiErrorPayload::new("pair.invalidUri");
    }
    if lower.contains("pairing-busy") || lower.contains("busy") {
        return UiErrorPayload::new("pair.busy");
    }
    if lower.contains("mitm")
        || lower.contains("mac verification failed")
        || lower.contains("certificate")
        || lower.contains("ed25519")
        || lower.contains("fingerprint")
        || lower.contains("pin-mismatch")
        || lower.contains("(403)")
    {
        return UiErrorPayload::new("pair.securityVerificationFailed");
    }
    if lower.contains("pairing rejected") {
        return UiErrorPayload::new("pair.rejected");
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return UiErrorPayload::new("pair.timeout");
    }
    UiErrorPayload::new("pair.connectFailed")
}

/// Classifies raw file transfer errors from `vibe-quic-core` / `quinn` / IO.
pub fn map_transfer_error(raw: impl Into<String>) -> UiErrorPayload {
    let detail = raw.into();
    let lower = detail.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        return UiErrorPayload::with_detail("transfer.timeout", detail);
    }
    UiErrorPayload::with_detail("transfer.failed", detail)
}

/// Classifies raw IME / UTF-8 text errors from `vibe-quic-core` / `quinn`.
pub fn map_ime_error(raw: impl Into<String>) -> UiErrorPayload {
    let detail = raw.into();
    let lower = detail.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        return UiErrorPayload::with_detail("ime.timeout", detail);
    }
    UiErrorPayload::with_detail("ime.failed", detail)
}

/// Classifies raw clipboard errors from `vibe-quic-core` / `quinn`.
pub fn map_clipboard_error(raw: impl Into<String>) -> UiErrorPayload {
    let detail = raw.into();
    let lower = detail.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        return UiErrorPayload::with_detail("clipboard.timeout", detail);
    }
    UiErrorPayload::with_detail("clipboard.failed", detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_language::{self, Language};

    #[test]
    fn maps_vibe_quic_core_pairing_errors_without_leaking_raw_strings() {
        let cases = [
            (
                "invalid enrollment URI: relative URL without a base",
                "pair.invalidUri",
            ),
            (
                "unsupported URI scheme 'http', expected 'vsp'",
                "pair.invalidUri",
            ),
            (
                "enrollment URI token must be at least 16 characters",
                "pair.invalidUri",
            ),
            (
                "QUIC direct pairing timed out before tunnel fallback",
                "pair.timeout",
            ),
            ("QUIC pairing connect failed: timed out", "pair.timeout"),
            (
                "QUIC pairing connect failed: connection refused",
                "pair.connectFailed",
            ),
            (
                "QUIC pairing endpoint unavailable: address in use",
                "pair.connectFailed",
            ),
            ("pairing rejected: wrong PIN", "pair.rejected"),
            ("pairing rejected: pairing-busy", "pair.busy"),
            (
                "server CPace PAKE MAC verification failed (potential MITM)",
                "pair.securityVerificationFailed",
            ),
            ("self-loopback-forbidden (409)", "pair.selfLoopback"),
        ];

        for (raw, expected_code) in cases {
            let err = map_pair_error(raw);
            assert_eq!(err.code, expected_code, "raw: {raw}");
            assert!(err.technical_detail.is_none());

            for lang in [Language::English, Language::Chinese] {
                ui_language::set_language(lang);
                let msg = err.localized_message();
                assert!(!msg.trim().is_empty());
                assert!(
                    !msg.contains("QUIC") && !msg.contains("CPace") && !msg.contains("vsp"),
                    "raw jargon leaked into localized message ({lang:?}): {msg}"
                );
            }
        }
    }

    #[test]
    fn pairing_diagnostics_never_echo_invitation_data() {
        let err = map_pair_error("invalid enrollment URI: vsp://pair?token=private");
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            serde_json::json!({"code":"pair.invalidUri"})
        );
    }

    #[test]
    fn serializes_ui_error_payload_compactly() {
        let err = UiErrorPayload::with_params_and_detail(
            "transfer.resolveFailed",
            vec!["studio.local:47999".to_string()],
            "failed to lookup address information",
        );
        let value = serde_json::to_value(&err).unwrap();
        assert_eq!(value["code"], "transfer.resolveFailed");
        assert_eq!(value["params"], serde_json::json!(["studio.local:47999"]));
        assert_eq!(
            value["technical_detail"],
            "failed to lookup address information"
        );

        let minimal = UiErrorPayload::new("ime.emptyText");
        let min_value = serde_json::to_value(&minimal).unwrap();
        assert_eq!(min_value, serde_json::json!({ "code": "ime.emptyText" }));
    }
}
