use crate::fleet_discovery::validate_easytier_bootstrap_uris;
use serde_json::{Value, json};

fn is_tcp_ws_uri(uri: &str) -> bool {
    uri.split_once("://").is_some_and(|(scheme, _)| {
        matches!(scheme.to_ascii_lowercase().as_str(), "tcp" | "ws" | "wss")
    })
}

/// Only the effective server list can reach Stage. Catalog metadata stays local.
pub(crate) fn stage_mesh(host_cfg: &Value, name: &str) -> String {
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

        // Route preferences never confer consent for a session. The player asks
        // for that separately, after the authenticated route has been selected.
        let requested_force = !relay_disallowed && policy == "force_relay"
            && host_cfg.get("easytier_enable_relay").and_then(Value::as_bool) == Some(true);
        let tcp_ws_only = requested_force && requested_mode == "tcp_ws_only"
            && !tcp_ws_relay_peers.is_empty();
        let force_relay = requested_force && !relay_peers.is_empty()
            && (requested_mode == "auto" || tcp_ws_only);
        let direct_only = relay_disallowed || relay_peers.is_empty()
            || (policy == "force_relay" && !force_relay);
        let (effective_bootstrap_peers, effective_relay_peers) = if direct_only {
            (uri_rep.valid_uris, Vec::new())
        } else if tcp_ws_only {
            (tcp_ws_relay_peers.clone(), tcp_ws_relay_peers)
        } else if force_relay {
            (relay_peers.clone(), relay_peers)
        } else {
            (uri_rep.valid_uris, relay_peers)
        };
        let mut server_pubkeys = serde_json::Map::new();
        if let Some(saved) = host_cfg.get("easytier_saved_servers").and_then(Value::as_array) {
            for entry in saved {
                let Some(raw_uri) = entry.get("uri").and_then(Value::as_str) else { continue };
                let Some(norm_uri) = validate_easytier_bootstrap_uris(raw_uri).valid_uris.into_iter().next() else {
                    continue;
                };
                if !effective_bootstrap_peers.iter().any(|u| u == &norm_uri)
                    || crate::ssot_constants::official_mesh_only(std::slice::from_ref(&norm_uri))
                    || crate::ssot_constants::is_official_mesh_domain(&norm_uri)
                {
                    continue;
                }
                let raw_key = entry
                    .get("serverPubkeyHex")
                    .or_else(|| entry.get("server_pubkey_hex"))
                    .and_then(Value::as_str);
                if let Some(hex) = raw_key
                    && vibe_quic_core::relay_bundle::validate_server_pubkey_hex(hex).is_ok()
                {
                    server_pubkeys.insert(norm_uri, Value::String(hex.to_string()));
                }
            }
        }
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
            "server_pubkeys": server_pubkeys,
            "listen_port": 0,
            "enable_ipv6": host_cfg.get("easytier_enable_ipv6").and_then(Value::as_bool).unwrap_or(true),
            "enable_upnp": !force_relay && host_cfg.get("easytier_enable_upnp").and_then(Value::as_bool) == Some(true),
            "need_p2p": need_p2p,
            "sym_hole_punching": sym_hole_punching,
            "latency_first": host_cfg.get("easytier_latency_first").and_then(Value::as_bool).unwrap_or(true),
            "strict_p2p_only": direct_only,
            "relay_transport_mode": relay_transport_mode,
        }).to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_never_grants_a_disabled_or_official_node() {
        let official = crate::ssot_constants::DEFAULT_EASYTIER_BOOTSTRAP_PEER;
        let active = "udp://server.example:11010";
        let inactive = "tcp://inactive.example:11010";
        let valid_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let mut config = json!({"easytier_enabled":true,"easytier_network_name":"unit",
            "easytier_peers":format!("{official}, {active}"),
            "easytier_server_relay_rules":{(official):true,(active):true,(inactive):true},
            "easytier_saved_servers":[
                {"uri":official,"enabled":true,"allowRelay":true,"serverPubkeyHex":valid_key},
                {"uri":active,"enabled":true,"allowRelay":true,"serverPubkeyHex":valid_key},
                {"uri":inactive,"enabled":false,"allowRelay":true,"serverPubkeyHex":valid_key}
            ]});
        let wire: Value = serde_json::from_str(&stage_mesh(&config, "stage")).unwrap();
        assert_eq!(wire["bootstrap_peers"], json!([official, active]));
        assert_eq!(wire["relay_peers"], json!([active]));
        assert_eq!(wire["relay_transport_mode"], "auto");
        assert_eq!(wire["server_pubkeys"], json!({(active): valid_key}));
        config["easytier_saved_servers"] = json!([
            {"uri":active,"enabled":true,"allowRelay":true,"serverPubkeyHex":"UPPERCASE_INVALID"}
        ]);
        let wire_bad: Value = serde_json::from_str(&stage_mesh(&config, "stage")).unwrap();
        assert_eq!(wire_bad["server_pubkeys"], json!({}));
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
            "easytier_enable_relay": true
        });
        let wire: Value = serde_json::from_str(&stage_mesh(&config, "stage")).unwrap();
        assert_eq!(wire["need_p2p"], false);
        assert_eq!(wire["sym_hole_punching"], false);
        assert_eq!(wire["strict_p2p_only"], false);
        assert_eq!(wire["relay_transport_mode"], "tcp_ws_only");
        assert_eq!(wire["enable_upnp"], false);
        assert_eq!(wire["bootstrap_peers"], json!([tcp_relay, wss_relay]));
        assert_eq!(wire["relay_peers"], json!([tcp_relay, wss_relay]));
    }

    #[test]
    fn stale_force_policy_never_grants_relay_or_maps_a_port() {
        let official = crate::ssot_constants::DEFAULT_EASYTIER_BOOTSTRAP_PEER;
        let relay = "tcp://relay.example:11010";
        let mut config = json!({
            "easytier_enabled": true, "easytier_network_name": "test",
            "easytier_peers": format!("{official}, {relay}"),
            "easytier_server_relay_rules": {(official): true, (relay): true},
            "easytier_transport_policy": "force_relay",
            "easytier_relay_transport_mode": "tcp_ws_only",
        });
        for case in 0..3 {
            if case == 1 {
                config["easytier_enable_relay"] = json!(true);
                config["easytier_p2p_only"] = json!(true);
            } else if case == 2 {
                config["easytier_p2p_only"] = json!(false);
                config["easytier_peers"] = json!(official);
            }
            let wire: Value = serde_json::from_str(&stage_mesh(&config,"stage")).unwrap();
            assert_eq!(wire["enable_upnp"], false);
            assert_eq!(wire["strict_p2p_only"], true);
            assert_eq!(wire["relay_peers"], json!([]));
            assert_eq!(wire["need_p2p"], true);
            assert_eq!(wire["relay_transport_mode"], "auto");
        }
    }
}
