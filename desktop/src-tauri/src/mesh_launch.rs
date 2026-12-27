use crate::fleet_discovery::validate_easytier_bootstrap_uris;
use serde_json::{Value, json};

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
        let mut server_pubkeys = serde_json::Map::new();
        if let Some(saved) = host_cfg.get("easytier_saved_servers").and_then(Value::as_array) {
            for entry in saved {
                let Some(raw_uri) = entry.get("uri").and_then(Value::as_str) else { continue };
                let Some(norm_uri) = validate_easytier_bootstrap_uris(raw_uri).valid_uris.into_iter().next() else {
                    continue;
                };
                if !uri_rep.valid_uris.iter().any(|u| u == &norm_uri)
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
        let direct_only = relay_peers.is_empty()
            || host_cfg
                .get("easytier_p2p_only")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || host_cfg
                .get("easytier_enable_relay")
                .and_then(Value::as_bool)
                == Some(false);
        return json!({
            "instance_name": "vibe-stage-client",
            "hostname": format!("{}-stage", name),
            "network_name": et_net,
            "network_secret": host_cfg.get("easytier_network_secret").and_then(Value::as_str).unwrap_or(""),
            "bootstrap_peers": uri_rep.valid_uris,
            "relay_peers": relay_peers,
            "server_pubkeys": server_pubkeys,
            "listen_port": 0,
            "enable_ipv6": host_cfg.get("easytier_enable_ipv6").and_then(Value::as_bool).unwrap_or(true),
            "enable_upnp": host_cfg.get("easytier_enable_upnp").and_then(Value::as_bool).unwrap_or(true),
            "need_p2p": direct_only || host_cfg.get("easytier_need_p2p").and_then(Value::as_bool).unwrap_or(true),
            "sym_hole_punching": host_cfg.get("easytier_sym_hole_punching").and_then(Value::as_bool).unwrap_or(true),
            "latency_first": host_cfg.get("easytier_latency_first").and_then(Value::as_bool).unwrap_or(true),
            "strict_p2p_only": direct_only,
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
}
