use super::*;
use std::io::Read;

fn raw() -> Raw {
    Raw {
        diag: Some(
            json!({"lan_ip":"PRIVATE","received_files":[{"saved_path":"PRIVATE"}],
            "gpu_debug":{"schema":1,"active":true,"capture_gpu":"Intel UHD Graphics",
                "selected_gpu":"NVIDIA GeForce RTX 4060","encoder_gpu":"Intel UHD Graphics",
                "encoder":"hevc_qsv","capture_backend":"dxgi-d3d11","render_request":1,
                "system":{"os_build":26000,"displays":[{"width":2560,"height":1600,"name":"PRIVATE"}]},
                "samples":[{"sample_id":42,"age_ms":50,"keyframes":12,"driver_failures":2,
                    "video_saved_in_slot":7,"peak_video_overrun_us":525,"gpu_input":1,"id":"PRIVATE",
                    "damage_compare_us":312,"damage_map_us":229,"scroll_check_us":18,"motion_fast_frames":40,
                    "wake_late_us":421,"late_starts":2,"combined_snapshots":38,
                    "requested_width":3200,"requested_height":2136,"mismatch_width":3840,"mismatch_height":2160,
                    "mode_attempts":4,"mode_restored":3,"mode_exhausted":0,"mode_warning":0,"mode_repair_ms":177}]}}),
        ),
        telemetry: Some(json!({"encode_dur_us":33000,"video_saved_in_slot":7,
            "peak_video_overrun_us":525,"private":"PRIVATE"})),
        network: Some(
            json!({"available":true,"active":true,"latest":{"schema":1,"session":"PRIVATE",
            "sample":5,"utc_ms":1200,"host":{"rtt_us":111,"alias":"PRIVATE"}}}),
        ),
    }
}

#[test]
fn only_current_measurements_are_included_once() {
    let mut timeline = Timeline::default();
    let input = raw();
    let snapshot = data::snapshot(&input);
    let own = r#"{"schema":1,"sample":6,"utc_ms":1200,"host":{"rtt_us":3,"secret":"PRIVATE"}}"#;
    for ms in [10, 300, 1400] {
        timeline.add(&input, 1000, ms, own);
    }
    assert!(data::new_pairs(own, None, 1300, 1500, &mut None).is_empty());
    let files = timeline.finish(1000, 2400, snapshot.clone(), snapshot, json!({}));
    for (_, bytes) in &files {
        assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE"));
    }
    let entry =
        |s: &str| String::from_utf8_lossy(&files.iter().find(|(name, _)| *name == s).unwrap().1);
    let gpu = entry("03_media/gpu_and_capture.jsonl");
    assert_eq!(gpu.matches("\"sample_id\":42").count(), 1);
    assert!(gpu.contains("\"gpu_input\":1") && gpu.contains("\"render_request\":1"));
    assert!(gpu.contains("\"damage_compare_us\":312"));
    assert!(gpu.contains("\"damage_map_us\":229"));
    assert!(gpu.contains("\"scroll_check_us\":18"));
    assert!(gpu.contains("\"motion_fast_frames\":40"));
    assert!(gpu.contains("\"wake_late_us\":421"));
    assert!(gpu.contains("\"late_starts\":2"));
    assert!(gpu.contains("\"combined_snapshots\":38"));
    assert!(gpu.contains("\"mismatch_width\":3840"));
    assert!(gpu.contains("\"mode_restored\":3"));
    assert!(gpu.contains("\"mode_repair_ms\":177"));
    for log in [gpu, entry("03_media/frame_metrics.jsonl")] {
        assert!(log.contains("\"video_saved_in_slot\":7"));
        assert!(log.contains("\"peak_video_overrun_us\":525"));
    }
    assert_eq!(
        entry("04_network/host.jsonl")
            .matches("\"rtt_us\":111")
            .count(),
        1
    );
    assert_eq!(
        entry("04_network/controller.jsonl")
            .matches("\"rtt_us\":3")
            .count(),
        1
    );
}

#[test]
fn rapid_network_updates_are_not_reduced_to_the_last_row() {
    let rows: Vec<_> = (0..8)
        .map(|n| json!({"schema":1,"sample":n,"utc_ms":1000+n*100,"host":{"lost_packets":n}}))
        .collect();
    let history = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let mut last = None;
    let burst = data::new_pairs(&history, rows.last(), 1100, 1500, &mut last);
    assert_eq!(burst.len(), 5);
    assert_eq!(burst[0]["host"]["lost_packets"], 1);
    let next = data::new_pairs(&history, rows.last(), 1100, 1700, &mut last);
    assert_eq!(next.len(), 2);
    assert_eq!(next[1]["host"]["lost_packets"], 7);
}

#[test]
fn bounded_recording_survives_a_missing_host() {
    let raw = Raw {
        diag: None,
        network: None,
        telemetry: None,
    };
    let mut rows = Timeline::default();
    for i in 0..3630 {
        rows.add(&raw, 0, i, "");
    }
    assert!(rows.truncated);
    let files = rows.finish(
        0,
        3630,
        data::snapshot(&raw),
        data::snapshot(&raw),
        json!({}),
    );
    let manifest: Value = serde_json::from_slice(&files[0].1).unwrap();
    assert_eq!(manifest["samples_kept"], 3600);
    assert_eq!(manifest["truncated"], true);
}

#[tokio::test]
async fn start_sample_stop_and_export_with_no_host() {
    let root = std::env::temp_dir().join(format!("vv-debug-{}-{}", std::process::id(), utc_ms()));
    let ipc = HostIpcClient::new(format!(
        r"\\.\pipe\vvremote-missing-{}-{}",
        std::process::id(),
        utc_ms()
    ));
    let rec = Recorder::default();
    let (_, signal) = rec.begin().unwrap();
    let handle = tokio::spawn(run(
        rec.clone(),
        signal,
        Some(root.clone()),
        ipc,
        root.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let before = rec.lock().status();
    assert_eq!(before.phase, "recording");
    assert_eq!(rec.stop().0.phase, "saving");
    tokio::time::timeout(Duration::from_secs(22), handle)
        .await
        .unwrap()
        .unwrap();
    let saved = rec.lock().status();
    assert_eq!(saved.phase, "saved");
    assert!(saved.elapsed_ms >= 1000 && saved.samples >= 2);
    let file = saved.path.unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
    for name in [
        "manifest.json",
        "01_system/os_and_drivers.json",
        "02_display/start.json",
        "02_display/end.json",
        "03_media/host.json",
        "05_events/display_and_application.json",
    ] {
        let mut text = String::new();
        zip.by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        let obj: Value = serde_json::from_str(&text).unwrap();
        if name.ends_with("host.json") {
            assert_eq!(obj["available_at_start"], false);
        }
        assert!(!text.contains("vvremote-missing-"));
    }
    assert!(zip.by_name("04_network/host.jsonl").is_ok());
    drop(zip);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[tokio::test]
async fn stop_is_idempotent_and_save_retry_keeps_the_same_data() {
    let rec = Recorder::default();
    let (status, signal) = rec.begin().unwrap();
    assert_eq!(status.phase, "recording");
    assert!(rec.begin().is_err());
    assert_eq!(rec.stop().0.phase, "saving");
    signal.await.unwrap();
    assert!(rec.stop().1.is_none());
    let files = Arc::new(vec![("03_media/test.json", b"{}".to_vec())]);
    rec.save(None, files).await;
    assert_eq!(rec.lock().status().phase, "failed");
    assert!(rec.begin().is_err());
    let dir = std::env::temp_dir().join(format!("vvretry-{}-{}", std::process::id(), utc_ms()));
    let (_, retry) = rec.stop();
    rec.save(Some(dir.clone()), retry.unwrap()).await;
    let file = rec.lock().status().path.unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
    let mut body = String::new();
    zip.by_name("03_media/test.json")
        .unwrap()
        .read_to_string(&mut body)
        .unwrap();
    assert_eq!(body, "{}");
    drop(zip);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
