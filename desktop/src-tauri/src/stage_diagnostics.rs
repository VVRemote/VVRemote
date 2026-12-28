use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pStartupDiagnostic {
    pub outcome: u32,
    pub race_us: u32,
    #[serde(default)]
    pub stun_us: Option<u32>,
    #[serde(default)]
    pub mapped_rpc_us: Option<u32>,
    #[serde(default)]
    pub mapping_source: Option<u32>,
    #[serde(default)]
    pub remote_candidates: Option<u32>,
    #[serde(default)]
    pub handshake_us: Option<u32>,
    #[serde(default)]
    pub strict_p2p_only: bool,
    #[serde(default)]
    pub connect_error_kind: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageProgressInfo {
    pub phase: String,
    pub elapsed_ms: u64,
}

pub(super) fn parse_stage_progress_event(ev: &Value) -> Option<StageProgressInfo> {
    let phase = ev.get("phase").and_then(Value::as_str)?.trim();
    if !matches!(phase, "mesh_route_discovery" | "quic_handshake") {
        return None;
    }
    let elapsed_ms = ev.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0);
    Some(StageProgressInfo {
        phase: phase.to_string(),
        elapsed_ms,
    })
}

pub(super) fn parse_stage_abort_event(
    ev: &Value,
) -> (Option<i32>, Option<String>, Option<P2pStartupDiagnostic>) {
    let code = ev
        .get("code")
        .and_then(Value::as_i64)
        .and_then(|c| i32::try_from(c).ok());
    let reason = ev
        .get("reason")
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
        })
        .map(String::from);
    let p2p_startup = ev
        .get("p2p_startup")
        .and_then(|v| serde_json::from_value::<P2pStartupDiagnostic>(v.clone()).ok());
    (code, reason, p2p_startup)
}

pub(super) fn resolve_p2p_failure_banner(
    abort_reason: Option<&str>,
    p2p_startup: Option<&P2pStartupDiagnostic>,
) -> Option<String> {
    match abort_reason {
        Some("p2p_udp_blocked") => return Some(crate::ui_language::p2p_udp_blocked().into()),
        Some("p2p_direct_only_failed") => {
            return Some(crate::ui_language::p2p_direct_only_failed().into());
        }
        Some("p2p_nat_traversal_failed") => {
            return Some(crate::ui_language::p2p_nat_traversal_failed().into());
        }
        _ => {}
    }
    let diag = p2p_startup?;
    if diag.outcome == 5 {
        if diag.mapping_source == Some(0) && diag.stun_us.is_some() {
            return Some(crate::ui_language::p2p_udp_blocked().into());
        }
        if diag.strict_p2p_only {
            return Some(crate::ui_language::p2p_direct_only_failed().into());
        }
        return Some(crate::ui_language::p2p_nat_traversal_failed().into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_stage_progress_and_p2p_abort_events() {
        let progress = parse_stage_progress_event(&json!({
            "event": "STAGE_PROGRESS",
            "phase": "mesh_route_discovery",
            "elapsed_ms": 240
        }))
        .expect("progress parsed");
        assert_eq!(progress.phase, "mesh_route_discovery");
        assert_eq!(progress.elapsed_ms, 240);

        let (code, reason, diag) = parse_stage_abort_event(&json!({
            "event": "STAGE_ABORT",
            "code": -22,
            "reason": "p2p_direct_only_failed",
            "p2p_startup": {
                "outcome": 5,
                "race_us": 1450000,
                "stun_us": 28000,
                "mapping_source": 2,
                "remote_candidates": 1,
                "strict_p2p_only": true
            }
        }));
        assert_eq!(code, Some(-22));
        assert_eq!(reason.as_deref(), Some("p2p_direct_only_failed"));
        let diag = diag.expect("p2p_startup parsed");
        assert_eq!(diag.outcome, 5);
        assert!(diag.strict_p2p_only);
        assert_eq!(
            resolve_p2p_failure_banner(reason.as_deref(), Some(&diag)).as_deref(),
            Some(crate::ui_language::p2p_direct_only_failed())
        );
    }

    #[test]
    fn maps_udp_blocked_and_falls_back_when_p2p_startup_absent() {
        let (_, udp_reason, udp_diag) = parse_stage_abort_event(&json!({
            "event": "STAGE_ABORT",
            "code": -408,
            "reason": "p2p_udp_blocked",
            "p2p_startup": {
                "outcome": 5,
                "race_us": 1450000,
                "stun_us": 400000,
                "mapping_source": 0,
                "strict_p2p_only": true
            }
        }));
        assert_eq!(
            resolve_p2p_failure_banner(udp_reason.as_deref(), udp_diag.as_ref()).as_deref(),
            Some(crate::ui_language::p2p_udp_blocked())
        );

        let (legacy_code, legacy_reason, legacy_diag) = parse_stage_abort_event(&json!({
            "event": "STAGE_ABORT",
            "code": -22,
            "reason": "connect_failed"
        }));
        assert_eq!(legacy_code, Some(-22));
        assert_eq!(legacy_reason.as_deref(), Some("connect_failed"));
        assert!(legacy_diag.is_none());
        assert!(
            resolve_p2p_failure_banner(legacy_reason.as_deref(), legacy_diag.as_ref()).is_none()
        );
    }
}
