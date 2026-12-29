//! One desktop recording survives workbench recreation. Only filtered,
//! bounded telemetry is retained; export never accepts a path from JS.
mod archive;
mod data;
mod filters;

use crate::host_ipc_client::{HostIpcClient, default_local_ipc_endpoint_path};
use data::{Files, Raw, Timeline};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::Manager;
use tokio::sync::oneshot;

fn utc_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Serialize)]
pub(crate) struct Status {
    phase: &'static str,
    elapsed_ms: u64,
    samples: u64,
    path: Option<PathBuf>,
    truncated: bool,
}

enum Phase {
    Idle,
    Recording(oneshot::Sender<()>),
    Saving,
    Failed(Arc<Files>),
    Saved(PathBuf),
}

struct Recording {
    phase: Phase,
    start: Instant,
    utc: u64,
    duration: u64,
    samples: u64,
    truncated: bool,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            start: Instant::now(),
            utc: 0,
            duration: 0,
            samples: 0,
            truncated: false,
        }
    }
}

impl Recording {
    fn status(&self) -> Status {
        let mut path = None;
        let mut elapsed_ms = self.duration;
        let phase = match &self.phase {
            Phase::Idle => "idle",
            Phase::Recording(_) => {
                elapsed_ms = self.start.elapsed().as_millis() as u64;
                "recording"
            }
            Phase::Saving => "saving",
            Phase::Failed(_) => "failed",
            Phase::Saved(file) => {
                path = Some(file.clone());
                "saved"
            }
        };
        Status {
            phase,
            elapsed_ms,
            samples: self.samples,
            path,
            truncated: self.truncated,
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct Recorder(Arc<Mutex<Recording>>);

impl Recorder {
    fn lock(&self) -> std::sync::MutexGuard<'_, Recording> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn begin(&self) -> Result<(Status, oneshot::Receiver<()>), &'static str> {
        let mut rec = self.lock();
        if !matches!(rec.phase, Phase::Idle | Phase::Saved(_)) {
            return Err("diagnostics.captureBusy");
        }
        let (send, receive) = oneshot::channel();
        *rec = Recording {
            phase: Phase::Recording(send),
            utc: utc_ms(),
            ..Default::default()
        };
        Ok((rec.status(), receive))
    }

    fn stop(&self) -> (Status, Option<Arc<Files>>) {
        let mut rec = self.lock();
        let mut retry = None;
        match std::mem::replace(&mut rec.phase, Phase::Saving) {
            Phase::Recording(stop) => {
                rec.duration = rec.start.elapsed().as_millis() as u64;
                if stop.send(()).is_err() {
                    rec.phase = Phase::Idle;
                }
            }
            Phase::Failed(files) => retry = Some(files),
            other => rec.phase = other,
        }
        (rec.status(), retry)
    }

    async fn save(&self, dir: Option<PathBuf>, files: Arc<Files>) {
        let utc = self.lock().utc;
        let content = files.clone();
        let result = tokio::task::spawn_blocking(move || {
            archive::save(&dir.ok_or(std::io::ErrorKind::NotFound)?, utc, &content)
        })
        .await;
        self.lock().phase = match result {
            Ok(Ok(path)) => Phase::Saved(path),
            _ => Phase::Failed(files),
        };
    }
}

async fn read(client: &HostIpcClient, method: &str, params: Value) -> Option<Value> {
    tokio::time::timeout(
        Duration::from_millis(1800),
        client.call_raw_ipc(method, params),
    )
    .await
    .ok()?
    .ok()
    .filter(Value::is_object)
}

async fn snapshot(client: &HostIpcClient, full: bool, include_system: bool) -> Raw {
    let (diag, telemetry, network) = tokio::join!(
        read(
            client,
            "host.get_diagnostics",
            json!({"include_gpu_debug":true,"debug_only":!full,"include_system":include_system})
        ),
        read(client, "host.get_telemetry", json!({})),
        read(client, "host.network_debug", json!({"full":true})),
    );
    Raw {
        diag,
        telemetry,
        network,
    }
}

async fn controller_log(dir: PathBuf) -> String {
    tokio::task::spawn_blocking(move || crate::network_report::recent_controller_log(&dir))
        .await
        .unwrap_or_default()
}

async fn run(
    rec: Recorder,
    mut stop: oneshot::Receiver<()>,
    dir: Option<PathBuf>,
    ipc: HostIpcClient,
    controller_dir: PathBuf,
) {
    let (start, utc) = {
        let r = rec.lock();
        (r.start, r.utc)
    };
    let mut timeline = Timeline::default();
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    let initial = snapshot(&ipc, true, true).await;
    let first = data::snapshot(&initial);
    timeline.add(&initial, utc, start.elapsed().as_millis() as u64, "");
    loop {
        {
            let mut r = rec.lock();
            r.samples = timeline.count;
            r.truncated = timeline.truncated;
        }
        tokio::select! {
            biased;
            _=&mut stop=>break,
            _=interval.tick()=>{}
        }
        let refresh = timeline.count % 5 == 0;
        let raw = snapshot(&ipc, false, refresh).await;
        let controller = if refresh {
            controller_log(controller_dir.clone()).await
        } else {
            String::new()
        };
        if !matches!(rec.lock().phase, Phase::Recording(_)) {
            break;
        }
        timeline.add(&raw, utc, start.elapsed().as_millis() as u64, &controller);
    }
    let duration = rec.lock().duration;
    let end = utc.saturating_add(duration);
    let system = tokio::task::spawn_blocking(move || crate::debug_system::collect(utc, end));
    let (final_raw, controller) =
        tokio::join!(snapshot(&ipc, true, true), controller_log(controller_dir));
    timeline.add(&final_raw, utc, duration, &controller);
    let last = data::snapshot(&final_raw);
    {
        let mut r = rec.lock();
        r.samples = timeline.count;
        r.truncated = timeline.truncated;
    }
    let os = system
        .await
        .unwrap_or_else(|_| json!({"status":"unavailable"}));
    let files = timeline.finish(utc, end, first, last, os);
    rec.save(dir, Arc::new(files)).await;
}

#[tauri::command]
pub(crate) async fn start_host_debug_capture(
    app: tauri::AppHandle,
    rec: tauri::State<'_, Recorder>,
) -> Result<Status, Value> {
    let (status, stop) = rec.begin().map_err(|code| json!({"code":code}))?;
    tokio::spawn(run(
        rec.inner().clone(),
        stop,
        app.path().download_dir().ok(),
        HostIpcClient::new(default_local_ipc_endpoint_path()),
        crate::local_store::default_os_app_config_dir(),
    ));
    Ok(status)
}

#[tauri::command]
pub(crate) fn host_debug_capture_status(rec: tauri::State<'_, Recorder>) -> Status {
    rec.lock().status()
}

#[tauri::command]
pub(crate) async fn stop_host_debug_capture(
    app: tauri::AppHandle,
    rec: tauri::State<'_, Recorder>,
) -> Result<Status, &'static str> {
    let (status, retry) = rec.stop();
    if let Some(files) = retry {
        let owner = rec.inner().clone();
        tokio::spawn(async move {
            owner.save(app.path().download_dir().ok(), files).await;
        });
    }
    Ok(status)
}

#[tauri::command]
pub(crate) async fn reveal_host_debug_bundle(
    rec: tauri::State<'_, Recorder>,
) -> Result<(), &'static str> {
    const ERROR: &str = "diagnostics.revealFailed";
    let path = rec.lock().status().path.ok_or(ERROR)?;
    tokio::task::spawn_blocking(move || archive::reveal(&path))
        .await
        .map_err(|_| ERROR)?
        .map_err(|_| ERROR)
}

#[cfg(test)]
mod tests;
