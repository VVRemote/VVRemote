use crate::fleet_discovery::{NatDiagnosticsReport, validate_easytier_bootstrap_uris};
use serde_json::{Value, json};

fn is_tcp_ws_uri(uri: &str) -> bool {
    uri.split_once("://").is_some_and(|(scheme, _)| {
        matches!(scheme.to_ascii_lowercase().as_str(), "tcp" | "ws" | "wss")
    })
}

/// Only the effective server list can reach Stage. Catalog metadata stays local.
pub(crate) fn stage_mesh(host_cfg: &Value, name: &str) -> String {
    stage_mesh_with_nat(host_cfg, name, None)
}

/// Builds the Stage worker `PeerPipeConfig` JSON, optionally applying automatic
/// `UdpBlocked` TCP/WSS Force-Relay fallback when an authorized TCP/WSS relay peer exists.
pub(crate) fn stage_mesh_with_nat(
    host_cfg: &Value,
    name: &str,
    nat: Option<&NatDiagnosticsReport>,
) -> String {
    let et_on = host_cfg
        .get("easytier_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let et_net = host_cfg
        .get("easytier_network_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if et_on && !et_net.is_empty() {
        let peers_raw = host_cfg
            .get("easytier_peers")
            .and_then(Value::as_str)
            .unwrap_or("");
        let uri_rep = validate_easytier_bootstrap_uris(peers_raw);
        if uri_rep.valid_uris.is_empty() {
            return String::new();
        }
        let grants = host_cfg
            .get("easytier_server_relay_rules")
            .and_then(Value::as_object);
        let relay_peers: Vec<_> = uri_rep
            .valid_uris
            .iter()
            .filter(|uri| {
                !crate::ssot_constants::official_mesh_only(std::slice::from_ref(*uri))
                    && !crate::ssot_constants::is_official_mesh_domain(uri)
                    && grants.is_some_and(|map| {
                        map.get(uri.as_str()).and_then(Value::as_bool) == Some(true)
                            || map.iter().any(|(k, v)| {
                                v.as_bool() == Some(true)
                                    && validate_easytier_bootstrap_uris(k)
                                        .valid_uris
                                        .first()
                                        .is_some_and(|norm| norm == *uri)
                            })
                    })
            })
            .cloned()
            .collect();

        let policy = host_cfg
            .get("easytier_transport_policy")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase();
        let requested_mode = host_cfg
            .get("easytier_relay_transport_mode")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .trim()
            .to_ascii_lowercase();
        let disable_dscp = host_cfg
            .get("easytier_disable_dscp")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let tcp_ws_relay_peers: Vec<_> = relay_peers
            .iter()
            .filter(|uri| is_tcp_ws_uri(uri))
            .cloned()
            .collect();

        let relay_disallowed = policy == "strict_p2p"
            || host_cfg
                .get("easytier_p2p_only")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || host_cfg
                .get("easytier_enable_relay")
                .and_then(Value::as_bool)
                == Some(false);

        let udp_blocked_fallback = !relay_disallowed
            && !tcp_ws_relay_peers.is_empty()
            && (nat.is_some_and(|report| report.fallback_recommended)
                || host_cfg
                    .get("easytier_udp_blocked_fallback")
                    .and_then(Value::as_bool)
                    == Some(true));

        let explicit_force_relay = !relay_disallowed && policy == "force_relay" && !relay_peers.is_empty();
        let explicit_tcp_ws_only = !relay_disallowed && requested_mode == "tcp_ws_only";
        let force_relay = explicit_force_relay || udp_blocked_fallback || (explicit_tcp_ws_only && !tcp_ws_relay_peers.is_empty());
        let tcp_ws_only = explicit_tcp_ws_only
            || udp_blocked_fallback
            || (explicit_force_relay && !tcp_ws_relay_peers.is_empty());

        let direct_only = !force_relay && (relay_peers.is_empty() || relay_disallowed);
        let (effective_bootstrap_peers, effective_relay_peers) = if tcp_ws_only {
            (tcp_ws_relay_peers.clone(), tcp_ws_relay_peers)
        } else if force_relay {
            (relay_peers.clone(), relay_peers)
        } else {
            (uri_rep.valid_uris, relay_peers)
        };
        let relay_transport_mode = if tcp_ws_only { "tcp_ws_only" } else { "auto" };
        let need_p2p = if force_relay || tcp_ws_only {
            false
        } else {
            direct_only
                || host_cfg
                    .get("easytier_need_p2p")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
        };
        let sym_hole_punching = if force_relay || tcp_ws_only {
            false
        } else {
            host_cfg
                .get("easytier_sym_hole_punching")
                .and_then(Value::as_bool)
                .unwrap_or(true)
        };

        return json!({
            "instance_name": "vibe-stage-client",
            "hostname": format!("{}-stage", name),
            "network_name": et_net,
            "network_secret": host_cfg.get("easytier_network_secret").and_then(Value::as_str).unwrap_or(""),
            "bootstrap_peers": effective_bootstrap_peers,
            "relay_peers": effective_relay_peers,
            "listen_port": 0,
            "enable_ipv6": host_cfg.get("easytier_enable_ipv6").and_then(Value::as_bool).unwrap_or(true),
            "enable_upnp": host_cfg.get("easytier_enable_upnp").and_then(Value::as_bool).unwrap_or(true),
            "need_p2p": need_p2p,
            "sym_hole_punching": sym_hole_punching,
            "latency_first": host_cfg.get("easytier_latency_first").and_then(Value::as_bool).unwrap_or(true),
            "strict_p2p_only": direct_only,
            "relay_transport_mode": relay_transport_mode,
            "disable_dscp": disable_dscp,
        }).to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn udp_blocked_nat() -> NatDiagnosticsReport {
        NatDiagnosticsReport {
            nat_tier_code: 6,
            nat_tier_label: "Tier 6".into(),
            detected_port_stride: 0,
            punch_strategy: "TCP/WSS relay".into(),
            upnp_pcp_status: "none".into(),
            ipv6_global_available: false,
            fallback_recommended: true,
            recommended_transport_mode: Some("tcp_ws_only".into()),
        }
    }

    #[test]
    fn stage_never_grants_a_disabled_or_official_node() {
        let official = crate::ssot_constants::DEFAULT_EASYTIER_BOOTSTRAP_PEER;
        let active = "udp://server.example:11010";
        let inactive = "tcp://inactive.example:11010";
        let mut config = json!({"easytier_enabled":true,"easytier_network_name":"unit",
            "easytier_peers":format!("{official}, {active}"),
            "easytier_server_relay_rules":{(official):true,(active):true,(inactive):true},
            "easytier_saved_servers":[{"uri":inactive,"enabled":false,"allowRelay":true}]});
        let wire: Value = serde_json::from_str(&stage_mesh(&config, "stage")).unwrap();
        assert_eq!(wire["bootstrap_peers"], json!([official, active]));
        assert_eq!(wire["relay_peers"], json!([active]));
        assert_eq!(wire["relay_transport_mode"], "auto");
        config["easytier_peers"] = json!(official);
        let wire: Value = serde_json::from_str(&stage_mesh(&config, "stage")).unwrap();
        assert_eq!(wire["strict_p2p_only"], true);
        assert_eq!(wire["relay_peers"], json!([]));
        config["easytier_peers"] = json!("");
        assert!(stage_mesh(&config, "stage").is_empty());
    }

    #[test]
    fn force_relay_and_tcp_ws_only_emit_relay_only_payload_excluding_official_seed() {
        let official = crate::ssot_constants::DEFAULT_EASYTIER_BOOTSTRAP_PEER;
        let udp_relay = "udp://udp-relay.example:11010";
        let tcp_relay = "tcp://relay.example:11010";
        let wss_relay = "wss://edge.example:443";
        let config = json!({
            "easytier_enabled": true,
            "easytier_network_name": "corp",
            "easytier_peers": format!("{official}, {udp_relay}, {tcp_relay}, {wss_relay}"),
            "easytier_server_relay_rules": {
                (official): true,
                (udp_relay): true,
                (tcp_relay): true,
                (wss_relay): true
            },
            "easytier_transport_policy": "force_relay",
            "easytier_relay_transport_mode": "tcp_ws_only",
            "easytier_disable_dscp": true
        });
        let wire: Value = serde_json::from_str(&stage_mesh(&config, "stage")).unwrap();
        assert_eq!(wire["need_p2p"], false);
        assert_eq!(wire["sym_hole_punching"], false);
        assert_eq!(wire["strict_p2p_only"], false);
        assert_eq!(wire["relay_transport_mode"], "tcp_ws_only");
        assert_eq!(wire["disable_dscp"], true);
        assert_eq!(wire["bootstrap_peers"], json!([tcp_relay, wss_relay]));
        assert_eq!(wire["relay_peers"], json!([tcp_relay, wss_relay]));
    }

    #[test]
    fn udp_blocked_nat_triggers_automatic_tcp_ws_force_relay_when_eligible() {
        let official = crate::ssot_constants::DEFAULT_EASYTIER_BOOTSTRAP_PEER;
        let tcp_relay = "tcp://relay.example:11010";
        let config = json!({
            "easytier_enabled": true,
            "easytier_network_name": "hotel",
            "easytier_peers": format!("{official}, {tcp_relay}"),
            "easytier_server_relay_rules": {(official): true, (tcp_relay): true},
            "easytier_transport_policy": "auto",
            "easytier_relay_transport_mode": "auto"
        });
        let nat = udp_blocked_nat();
        let wire: Value = serde_json::from_str(&stage_mesh_with_nat(&config, "stage", Some(&nat))).unwrap();
        assert_eq!(wire["need_p2p"], false);
        assert_eq!(wire["sym_hole_punching"], false);
        assert_eq!(wire["strict_p2p_only"], false);
        assert_eq!(wire["relay_transport_mode"], "tcp_ws_only");
        assert_eq!(wire["bootstrap_peers"], json!([tcp_relay]));
        assert_eq!(wire["relay_peers"], json!([tcp_relay]));

        // Official-only config must never be promoted to relay even on UdpBlocked.
        let official_only = json!({
            "easytier_enabled": true,
            "easytier_network_name": "hotel",
            "easytier_peers": official,
            "easytier_server_relay_rules": {(official): true}
        });
        let wire_off: Value =
            serde_json::from_str(&stage_mesh_with_nat(&official_only, "stage", Some(&nat))).unwrap();
        assert_eq!(wire_off["strict_p2p_only"], true);
        assert_eq!(wire_off["relay_peers"], json!([]));
        assert_eq!(wire_off["relay_transport_mode"], "auto");
    }
}
