//! Local-only support for the desktop diagnostics panel.
use serde_json::{Value, json};
use std::path::Path;

const MAX_BYTES: usize = 128 * 1024;
const MAX_ROWS: usize = 120;

// A stage event is not a free-form log entry. Accept only a numeric report,
// never file paths, credential material, clipboard data or controller text.
pub(crate) fn checked_pair(v: &Value) -> Option<Value> {
    let id = v.get("session")?.as_str()?;
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) || v["schema"] != 1 {
        return None;
    }
    let mut pair = json!({"schema":1,"session":id,"sample":v["sample"].as_u64()?,
        "utc_ms":v["utc_ms"].as_u64()?});
    for key in ["up_hops", "down_hops", "up_change", "down_change"] {
        pair[key] = json!(v[key].as_i64());
    }
    for end in ["host", "controller"] {
        let obj = v.get(end)?.as_object()?;
        if obj.len() > 96
            || !obj.iter().all(|(k, n)| {
                k.len() <= 40
                    && k.bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                    && (n.is_u64() || n.is_i64())
            })
        {
            return None;
        }
        pair[end] = v[end].clone();
    }
    Some(pair)
}

pub(crate) fn recent_controller_log(folder: &Path) -> String {
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut session = String::new();
    'files: for file in ["network-debug.jsonl", "network-debug.previous.jsonl"] {
        let path = folder.join(file);
        if !std::fs::metadata(&path).is_ok_and(|m| m.len() <= 600 * 1024) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines().rev() {
            let Some(row) = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| checked_pair(&v))
            else {
                continue;
            };
            let id = row["session"].as_str().unwrap_or_default();
            if session.is_empty() {
                session = id.to_string();
            }
            let line = row.to_string();
            bytes += line.len() + 1;
            if id != session || lines.len() >= MAX_ROWS || bytes > MAX_BYTES {
                break 'files;
            }
            lines.push(line);
        }
    }
    lines.reverse();
    lines.join("\n")
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn stream_network_report(
    state: tauri::State<'_, crate::AppDaemonState>,
    enabled: Option<bool>,
    session: Option<String>,
    full: bool,
    controller: bool,
) -> Result<Value, String> {
    if controller {
        let store = state.store.clone();
        return tokio::task::spawn_blocking(move || {
            let log = store.recent_network_log();
            json!({"count":log.lines().count(),"jsonl":if full {log.as_str()} else {""}})
        })
        .await
        .map_err(|e| e.to_string());
    }
    let mut args = json!({"full":full});
    if let Some(on) = enabled {
        let id = session.unwrap_or_default();
        if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("missing session".into());
        }
        args["enabled"] = json!(on);
        args["session"] = json!(id);
    }
    state
        .host_ipc
        .call_raw_ipc("host.network_debug", args)
        .await
}

#[test]
fn only_numeric_matched_rows_survive_the_export_boundary() {
    let mut row = json!({"schema":1,"session":"0000000000000001","sample":2,"utc_ms":10,
        "controller":{"dgram_reordered":1},"host":{"mtu":1200},"path":"private"});
    assert!(checked_pair(&row).unwrap().get("path").is_none());
    row["host"]["path"] = json!("private");
    assert!(checked_pair(&row).is_none());
    assert!(checked_pair(&Value::Null).is_none());
}
