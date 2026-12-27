//! Disk operations for incoming files. A dropped stream keeps the partial
//! file and its resume metadata. Only an explicit abort discards them.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use super::{HostFileHub, UploadOpenSpec, commit_part_to_destination, now_unix_ms, staging_paths};

#[derive(Serialize, Deserialize)]
struct StagingMeta {
    size: i64,
    fp_hex: String,
    updated_ms: u64,
}

// Each resume path must have exactly one writer, even across concurrent
// batches on different streams. Keep ownership until pending disk work ends.
static ACTIVE_PARTS: LazyLock<Mutex<std::collections::HashSet<PathBuf>>> =
    LazyLock::new(Mutex::default);

pub(crate) struct PartLease(PathBuf);

impl PartLease {
    pub(crate) fn acquire(path: &Path) -> Result<Self, String> {
        let mut paths = ACTIVE_PARTS.lock().map_err(|e| e.to_string())?;
        if !paths.insert(path.to_owned()) {
            return Err("file transfer already in progress".into());
        }
        Ok(Self(path.to_owned()))
    }
}

impl Drop for PartLease {
    fn drop(&mut self) {
        if let Ok(mut paths) = ACTIVE_PARTS.lock() {
            paths.remove(&self.0);
        }
    }
}

// Renaming several files into one Windows directory at the same instant can
// stall all of those workers. Only serialize the short close/rename phase.
// Fixed lanes bound memory and keep unrelated destinations independent.
#[cfg(windows)]
fn commit_lane(target: &Path) -> &'static tokio::sync::Mutex<()> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    static LANES: [tokio::sync::Mutex<()>; 64] =
        [const { tokio::sync::Mutex::const_new(()) }; 64];
    let mut hash = DefaultHasher::new();
    target.parent().hash(&mut hash);
    &LANES[hash.finish() as usize % LANES.len()]
}

pub(crate) struct StagedFile {
    _lease: PartLease,
    file: File,
    part_path: PathBuf,
    meta_path: PathBuf,
}

impl StagedFile {
    pub(super) async fn open_upload(
        hub: Arc<HostFileHub>,
        peer: [u8; 32],
        spec: &UploadOpenSpec,
        rel: &Path,
        size: i64,
    ) -> Result<(Self, PathBuf, u64), String> {
        let requested_dir = spec.base_dir.trim().to_owned();
        let fp_hex = spec.fp_hex.clone();
        let rel = rel.to_owned();
        spawn_blocking(move || {
            let dir = if requested_dir.is_empty() {
                hub.effective_default_dir()
            } else {
                PathBuf::from(requested_dir)
            };
            fs::create_dir_all(&dir).map_err(|_| "cannot create target directory")?;
            let (part_path, meta_path) = staging_paths(&dir, &peer, &dir.join(rel));
            let lease = PartLease::acquire(&part_path)?;
            let mut offset = 0;
            if size >= 0
                && !fp_hex.is_empty()
                && let Ok(raw) = fs::read_to_string(&meta_path)
                && let Ok(saved) = serde_json::from_str::<StagingMeta>(&raw)
                && saved.size == size
                && saved.fp_hex == fp_hex
                && let Ok(meta) = fs::metadata(&part_path)
                && meta.len() <= size as u64
            {
                offset = meta.len();
            }
            let mut file = OpenOptions::new()
                .read(offset > 0)
                .create(offset == 0)
                .truncate(offset == 0)
                .write(true)
                .open(&part_path)
                .map_err(|e| e.to_string())?;
            if offset > 0 {
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| e.to_string())?;
            } else {
                let meta = StagingMeta {
                    size,
                    fp_hex,
                    updated_ms: now_unix_ms(),
                };
                let raw = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
                fs::write(&meta_path, raw).map_err(|e| e.to_string())?;
            }
            Ok((
                Self {
                    _lease: lease,
                    file,
                    part_path,
                    meta_path,
                },
                dir,
                offset,
            ))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub(crate) async fn open_download(
        lease: PartLease,
        part_path: PathBuf,
        meta_path: PathBuf,
        offset: u64,
        restarted: bool,
        size: u64,
        fp_hex: String,
    ) -> Result<Self, String> {
        spawn_blocking(move || {
            if let Some(parent) = part_path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(offset == 0 || restarted)
                .open(&part_path)
                .map_err(|e| e.to_string())?;
            if offset > 0 && !restarted {
                file.set_len(offset).map_err(|e| e.to_string())?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| e.to_string())?;
            }
            fs::write(&meta_path, format!("{size}|{fp_hex}")).map_err(|e| e.to_string())?;
            Ok(Self {
                _lease: lease,
                file,
                part_path,
                meta_path,
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub(crate) async fn write(mut self, bytes: Vec<u8>) -> Result<Self, String> {
        // Await each write before advancing progress or reading the next
        // frame. This bounds queued disk work even for a very slow target.
        spawn_blocking(move || {
            self.file.write_all(&bytes).map_err(|e| e.to_string())?;
            Ok(self)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub(crate) async fn discard(self) -> Result<(), String> {
        spawn_blocking(move || {
            let _lease = self._lease;
            drop(self.file);
            let _ = fs::remove_file(self.part_path);
            let _ = fs::remove_file(self.meta_path);
        })
        .await
        .map_err(|e| e.to_string())
    }

    pub(crate) async fn commit(mut self, target: PathBuf) -> Result<PathBuf, String> {
        #[cfg(windows)]
        let permit = commit_lane(&target).lock().await;
        spawn_blocking(move || {
            #[cfg(windows)]
            let _permit = permit;
            self.file.flush().map_err(|e| e.to_string())?;
            let _lease = self._lease;
            drop(self.file);
            let committed = commit_part_to_destination(&self.part_path, &target)?;
            let _ = fs::remove_file(self.meta_path);
            Ok(committed)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reserve the only disk worker. The operation must yield back to the
    // current-thread runtime; no timers or filesystem latency assumptions.
    async fn must_defer<F: Future>(work: F) -> F::Output {
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let gate = spawn_blocking(move || {
            started.send(()).unwrap();
            let _ = wait.recv();
        });
        ready.await.unwrap();
        tokio::pin!(work);
        tokio::select! {
            biased;
            _ = &mut work => panic!("disk operation ran on the async worker"),
            _ = std::future::ready(()) => {}
        }
        release.send(()).unwrap();
        gate.await.unwrap();
        work.await
    }

    #[test]
    fn disk_backpressure_yields_and_abort_or_resume_preserve_staging_rules() {
        let dir = std::env::temp_dir().join(format!(
            "vsp-stage-{}-{}",
            std::process::id(),
            now_unix_ms()
        ));
        let hub = Arc::new(HostFileHub::default());
        hub.set_default_dir(Some(dir.clone()));
        let rel = Path::new("sub/sample.bin");
        let target = dir.join(rel);
        let peer = [0x33; 32];
        let (part, meta) = staging_paths(&dir, &peer, &target);
        let spec = UploadOpenSpec {
            fp_hex: "55".repeat(32),
            ..Default::default()
        };
        let open = || StagedFile::open_upload(hub.clone(), peer, &spec, rel, 5);
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(async {
                let (stage, _, offset) = must_defer(open()).await.unwrap();
                assert_eq!(offset, 0);
                assert!(must_defer(open()).await.is_err());
                let stage = must_defer(stage.write(vec![1, 2])).await.unwrap();
                drop(stage);
                assert!(meta.exists() && part.exists() && !target.exists());
                let (stage, _, offset) = must_defer(open()).await.unwrap();
                assert_eq!(offset, 2);
                must_defer(stage.discard()).await.unwrap();
                assert!(!part.exists() && !meta.exists() && !target.exists());
                let (stage, _, offset) = must_defer(open()).await.unwrap();
                assert_eq!(offset, 0);
                let stage = must_defer(stage.write(b"hello".to_vec())).await.unwrap();
                let saved = must_defer(stage.commit(target.clone())).await.unwrap();
                assert_eq!(saved, target);
                assert_eq!(fs::read(saved).unwrap(), b"hello");
                assert!(!part.exists() && !meta.exists());
            });
        fs::remove_dir_all(dir).unwrap();
    }
}
