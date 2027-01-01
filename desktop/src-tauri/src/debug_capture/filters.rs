//! Copy only known scalar fields into the support bundle. Neither an IPC
//! response nor an entry from the network journal is itself safe to export.
use serde_json::{Value, json};

fn copy(dst: &mut Value, src: &Value, keys: &str, valid: fn(&Value) -> bool) {
    for key in keys.split_ascii_whitespace() {
        if let Some(value) = src.get(key).filter(|v| valid(v)) {
            dst[key] = value.clone();
        }
    }
}

fn counters(src: &Value, keys: &str) -> Value {
    let mut out = json!({});
    copy(&mut out, src, keys, Value::is_u64);
    out
}

fn encoder(value: &Value) -> bool {
    let Some(name) = value.as_str() else {
        return false;
    };
    matches!(
        name,
        "standby"
            | "unavailable"
            | "uninitialized"
            | "unknown"
            | "libx264"
            | "libx265"
            | "libopenh264"
            | "libaom-av1"
    ) || name.split_once('_').is_some_and(|(codec, backend)| {
        matches!(codec, "h264" | "hevc" | "av1")
            && matches!(
                backend,
                "amf" | "nvenc" | "qsv" | "mf" | "vaapi" | "v4l2m2m" | "videotoolbox"
            )
    })
}

fn capture(value: &Value) -> bool {
    let Some(name) = value.as_str() else {
        return false;
    };
    matches!(
        name.strip_suffix("-sdr").unwrap_or(name),
        "standby"
            | "initializing"
            | "suspended"
            | "unknown"
            | "unavailable"
            | "headless-synthetic"
            | "dxgi-dd"
            | "dxgi-d3d11"
            | "wgc-d3d11"
            | "wgc-cpu"
            | "win32-gdi"
            | "winlogon-vram"
            | "screencapturekit-bgra"
            | "screencapturekit-420v"
            | "x11-damage-shm"
            | "x11-damage"
            | "x11-poll-shm"
            | "x11-poll"
    )
}

pub(super) fn host(diag: &Value) -> Value {
    let mut out = counters(
        diag,
        "video_codecs_mask hardware_video_codecs_mask audio_physical_render_count
        easytier_min_route_cost easytier_bootstrap_rtt_us",
    );
    copy(&mut out, diag, "udp_quic_listening uplink_mic_supported easytier_running easytier_connected
        easytier_route_sync_pending easytier_route_sync_stalled audio_supported_os audio_virtual_sink_installed",
        Value::is_boolean);
    copy(&mut out, diag, "hw_encoder", encoder);
    copy(&mut out, diag, "capture_backend", capture);
    copy(&mut out, diag, "native_resolution", |v| {
        v.as_str()
            .and_then(|s| s.split_once('x'))
            .is_some_and(|(w, h)| {
                [w, h]
                    .iter()
                    .all(|n| n.len() <= 5 && n.parse::<u16>().is_ok_and(|v| v > 0))
            })
    });
    out
}

pub(super) fn telemetry(input: &Value) -> Value {
    let mut out = counters(input, "capture_dur_us encode_dur_us host_processing_us requested_fps active_fps
        frame_budget_us last_frame_work_us peak_admitted_permille budget_misses deferred_encodes
        video_saved_in_slot peak_video_overrun_us
        frames_admitted idle_skipped keyframes coalesced lan_patch_count lan_patch_bytes
        same_frame_skipped reduced_full_damage copy_bytes_saved multi_updates move_updates refinements
        confirmed_patches video_codec video_frames coded_width coded_height desktop_idle large_motion
        engine_cost_us video_fps_x100 patch_fps_x100 target_max_bitrate_kbps active_fec_pct
        uplink_mic_frames_decoded frames_encoded vdd_phase");
    // -1 denotes an unavailable engine counter.
    copy(&mut out, input, "video_engine_permille", Value::is_i64);
    out
}

fn gpu_name(value: &Value) -> bool {
    let Some(name) = value.as_str() else {
        return false;
    };
    if matches!(name, "auto" | "unknown" | "unavailable") {
        return true;
    }
    // Only driver model labels. Exclude paths, addresses, identifiers,
    // user aliases and long uninterrupted tokens.
    name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ()[]+-®™".contains(c))
        && name.split(' ').all(|part| part.len() <= 28)
        && name.split([' ', '(', ')', '-']).any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "nvidia"
                    | "amd"
                    | "intel"
                    | "apple"
                    | "radeon"
                    | "geforce"
                    | "graphics"
                    | "gpu"
                    | "adreno"
                    | "qualcomm"
                    | "mali"
                    | "powervr"
                    | "mtt"
                    | "摩尔线程"
            )
        })
}

pub(super) fn gpu(input: &Value) -> Value {
    let mut out = counters(input, "schema render_request");
    copy(&mut out, input, "active", Value::is_boolean);
    copy(
        &mut out,
        input,
        "requested_gpu selected_gpu capture_gpu encoder_gpu",
        gpu_name,
    );
    copy(&mut out, input, "encoder", encoder);
    copy(&mut out, input, "capture_backend", capture);
    if let Some(devices) = input["gpus"].as_array() {
        out["gpus"] = Value::Array(
            devices
                .iter()
                .take(32)
                .filter(|d| d.is_object())
                .map(|d| {
                    let mut device = counters(d, "dedicated_mb vendor_id device_id");
                    copy(&mut device, d, "name", gpu_name);
                    device
                })
                .collect(),
        );
    }
    out
}

pub(super) fn sample(input: &Value) -> Value {
    counters(
        input,
        "sample_id age_ms capture_us encode_us active_fps requested_fps video_frames
        damage_compare_us damage_map_us scroll_check_us motion_fast_frames
        wake_late_us late_starts combined_snapshots
        requested_width requested_height observed_width observed_height mismatch_width mismatch_height
        mode_attempts mode_restored mode_exhausted mode_yielded mode_change_ms mode_repair_ms mode_warning
        keyframes patches budget_misses video_saved_in_slot peak_video_overrun_us
        source_changes encode_failures recovery_requests
        display_rebinds capture_failures late_frames send_failures directive_kbps codec width
        height virtual_display driver_failures recreates gpu_input",
    )
}

pub(super) fn system(input: &Value) -> Value {
    let mut out = counters(
        input,
        "os_build host_cpu_us dwm_cpu_us logical_processors host_private_bytes host_working_set_bytes dwm_private_bytes
        dwm_working_set_bytes display_error active_targets sudovda_interfaces",
    );
    copy(&mut out, input, "displays_truncated", Value::is_boolean);
    if let Some(displays) = input["displays"].as_array() {
        out["displays"] = Value::Array(
            displays
                .iter()
                .take(32)
                .filter(|d| d.is_object())
                .map(|d| {
                    let mut display = counters(
                        d,
                        "width height refresh_millihz scale_percent technology rotation",
                    );
                    copy(&mut display, d, "x y", |v| {
                        v.as_i64().is_some_and(|n| i32::try_from(n).is_ok())
                    });
                    copy(
                        &mut display,
                        d,
                        "primary virtual sudovda available",
                        Value::is_boolean,
                    );
                    display
                })
                .collect(),
        );
        if displays.len() > 32 {
            out["displays_truncated"] = json!(true);
        }
    }
    out
}

fn endpoint(input: &Value) -> Value {
    let mut out = counters(input, "path_generation rtt_us cwnd_bytes mtu interval_ms tx_kbps rx_kbps
        sent_packets lost_packets lost_bytes congestion_events mtu_black_holes ip_version initial_ttl
        remaining_ttl overlay_cost target_kbps encoder_kbps fec_percent reliable_queue reliable_queue_bytes
        reliable_frames keyframes largest_frame_bytes queue_rejected send_expired preempted relay_blocked
        dgram_missing dgram_expected dgram_reordered dgram_duplicates dgram_beyond_window dgram_max_back
        jitter_us frames_held reorder_timeouts reorder_overflows frames_received frames_submitted submit_gaps
        queue_depth queue_drops max_queue_us repair_count presentation_drops max_submit_gap_us frame_id
        capture_us encode_us reassembly_us decode_queue_us decode_us submit_us p50_us p95_us p99_us
        delay_samples tx_packets rx_packets width height fps_x100 codec video_datagram_frames frame_age_ms
        media_epoch peak_tx_10ms_kbps peak_tx_100ms_kbps max_packet_bytes inputs input_frame_gaps unique_datagrams");
    copy(&mut out, input, "route", Value::is_i64);
    if let Some(startup) = input.get("p2p_startup").filter(|v| v.is_object()) {
        let mut clean = counters(
            startup,
            "outcome race_us prepare_us stun_us mapped_rpc_us remote_candidates
            mapping_source handshake_us",
        );
        copy(
            &mut clean,
            startup,
            "warmed network_retry",
            Value::is_boolean,
        );
        out["p2p_startup"] = clean;
    }
    out
}

pub(super) fn network(row: &Value) -> Option<Value> {
    if row["schema"] != 1 || !row["host"].is_object() {
        return None;
    }
    let mut out = json!({"schema": 1, "sample": row["sample"].as_u64()?,
        "utc_ms": row["utc_ms"].as_u64()?, "host": endpoint(&row["host"])});
    copy(&mut out, row, "up_hops down_hops", Value::is_u64);
    copy(&mut out, row, "up_change down_change", Value::is_i64);
    if row["controller"].is_object() {
        out["controller"] = endpoint(&row["controller"]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_identifiers_and_wrong_types_are_not_exported() {
        let raw = json!({"host_name":"private","lan_ip":"192.0.2.55","download_dir":"C:\\private",
            "received_files":[{"file_name":"private"}],"easytier_network_info_json":"private",
            "easytier_server_rtt_us":{"private":13},"capture_backend":"dxgi-d3d11-sdr",
            "hw_encoder":"hevc_nvenc","native_resolution":"2560x1600","video_codecs_mask":7,
            "udp_quic_listening":true,"audio_physical_render_count":-1,"keyframes":"private",
            "video_engine_permille":-1,"frames_encoded":5.5,"driver_failures":3,"capture_us":false});
        assert_eq!(
            host(&raw),
            json!({"capture_backend":"dxgi-d3d11-sdr","hw_encoder":"hevc_nvenc",
            "native_resolution":"2560x1600","video_codecs_mask":7,"udp_quic_listening":true})
        );
        assert_eq!(telemetry(&raw), json!({"video_engine_permille":-1}));
        assert_eq!(sample(&raw), json!({"driver_failures":3}));
        assert_eq!(
            host(
                &json!({"hw_encoder":"private_nvenc","native_resolution":"private",
            "capture_backend":"dxgi-private"})
            ),
            json!({})
        );
    }

    #[test]
    fn device_models_and_negative_display_offsets_survive() {
        let raw = json!({"requested_gpu":"auto","selected_gpu":"GPU 设备 2",
            "capture_gpu":"Intel(R) UHD Graphics","encoder":"av1_qsv","session":"private",
            "gpus":[{"name":"NVIDIA GeForce RTX 4060 Laptop GPU","luid":1,"vendor_id":4318},
                    {"name":"AMD C:\\private","dedicated_mb":512},{"name":"Intel 192.0.2.55"}]});
        assert_eq!(
            gpu(&raw),
            json!({"requested_gpu":"auto","selected_gpu":"GPU 设备 2",
            "capture_gpu":"Intel(R) UHD Graphics","encoder":"av1_qsv",
            "gpus":[{"name":"NVIDIA GeForce RTX 4060 Laptop GPU","vendor_id":4318},
                    {"dedicated_mb":512},{}]})
        );
        let displays = vec![
            json!({"x":-1920,"y":0,"width":1920,"virtual":true,"primary":"private","serial":1});
            33
        ];
        let out = system(&json!({"displays":displays,"os_build":26300,"host_private_bytes":-1}));
        assert_eq!(out["displays"].as_array().unwrap().len(), 32);
        assert_eq!(out["displays_truncated"], true);
        assert_eq!(
            out["displays"][0],
            json!({"x":-1920,"y":0,"width":1920,"virtual":true})
        );
        assert!(out.get("host_private_bytes").is_none());
    }

    #[test]
    fn host_only_and_matched_rows_never_export_session_or_arbitrary_numeric_fields() {
        let mut raw = json!({"schema":1,"session":"0000000000000001","sample":1,"utc_ms":42,
            "host":{"route":-1,"rtt_us":2300,"peer_id":123,"token":"private"},
            "down_change":-1,"up_hops":2,"controller":null});
        let mut expected = json!({"schema":1,"sample":1,"utc_ms":42,"down_change":-1,"up_hops":2,
            "host":{"route":-1,"rtt_us":2300}});
        assert_eq!(network(&raw), Some(expected.clone()));
        raw["controller"] = json!({"lost_packets":-1,"decode_us":"private","queue_depth":2,
            "p2p_startup":{"warmed":true,"race_us":14,"address":"private","token":123}});
        expected["controller"] =
            json!({"queue_depth":2,"p2p_startup":{"warmed":true,"race_us":14}});
        assert_eq!(network(&raw), Some(expected));
        raw["sample"] = json!("invalid");
        assert!(network(&raw).is_none());
    }
}
