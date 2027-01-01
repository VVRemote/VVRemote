//! Only overlap independent, parameter-free workbench queries. All mutations
//! and interactive requests retain their own connection and response.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{OnceCell, Semaphore};

type Reply = Result<Value, String>;

pub(crate) fn read_key(method: &str, params: &Value) -> Option<&'static str> {
    if !params.as_object().is_some_and(|p| p.is_empty()) {
        return None;
    }
    [
        "host.get_status",
        "host.list_clients",
        "host.get_diagnostics",
        "host.get_telemetry",
        "host.get_config",
        "host.list_apps",
        "host.list_windows",
        "host.easytier_probe_peers",
    ]
    .into_iter()
    .find(|&key| key == method)
}

pub(crate) struct HostReads {
    slots: Semaphore,
    pending: Mutex<HashMap<&'static str, Weak<OnceCell<Reply>>>>,
}

impl Default for HostReads {
    fn default() -> Self {
        Self {
            // Leave the fourth host worker available for interactive commands.
            slots: Semaphore::new(3),
            pending: Mutex::new(HashMap::new()),
        }
    }
}

impl HostReads {
    pub(crate) fn invalidate(&self) {
        self.pending.lock().expect("host queries").clear();
    }

    pub(crate) async fn run(
        &self,
        key: &'static str,
        request: impl Future<Output = Reply>,
    ) -> Reply {
        let cell = {
            let mut pending = self.pending.lock().expect("host queries");
            let entry = pending.entry(key).or_default();
            entry
                .upgrade()
                .filter(|cell| !cell.initialized())
                .unwrap_or_else(|| {
                    let cell = Arc::new(OnceCell::new());
                    *entry = Arc::downgrade(&cell);
                    cell
                })
        };
        // The last caller drops the reply. A cancelled leader leaves OnceCell
        // uninitialized, allowing another waiter to complete the request.
        cell.get_or_init(|| async {
            let _slot = self.slots.acquire().await.expect("host query gate");
            if key == "host.easytier_probe_peers" {
                // This RPC performs its own per-peer network checks.
                request.await
            } else {
                tokio::time::timeout(Duration::from_secs(3), request)
                    .await
                    .map_err(|_| format!("Local IPC timed out ({key})"))?
            }
        })
        .await;
        // Move the common single-reader reply out instead of deep-cloning
        // diagnostics, application lists or an entire host configuration.
        match Arc::try_unwrap(cell) {
            Ok(cell) => cell.into_inner().expect("completed host query"),
            Err(cell) => cell.get().expect("completed host query").clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[tokio::test]
    async fn concurrent_reads_share_only_an_inflight_reply() {
        let reads = HostReads::default();
        let count = AtomicUsize::new(0);
        let query = || {
            reads.run("host.get_status", async {
                let n = count.fetch_add(1, SeqCst);
                tokio::task::yield_now().await;
                Ok(json!(n))
            })
        };
        let (a, b) = tokio::join!(query(), query());
        assert_eq!(a.unwrap(), json!(0));
        assert_eq!(b.unwrap(), json!(0));
        assert_eq!(query().await.unwrap(), json!(1));

        let (before, after) = tokio::join!(biased; query(), async {
            reads.invalidate();
            query().await
        });
        assert_eq!(before.unwrap(), json!(2));
        assert_eq!(after.unwrap(), json!(3));
        assert!(read_key("host.set_enabled", &json!({})).is_none());
        assert!(read_key("host.get_status", &json!({"other": 1})).is_none());
    }

    #[tokio::test]
    async fn independent_reads_leave_a_worker_for_controls() {
        let reads = HostReads::default();
        let live = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let query = |key| {
            reads.run(key, async {
                peak.fetch_max(live.fetch_add(1, SeqCst) + 1, SeqCst);
                tokio::task::yield_now().await;
                live.fetch_sub(1, SeqCst);
                Ok(Value::Null)
            })
        };
        tokio::try_join!(
            query("host.get_status"),
            query("host.get_diagnostics"),
            query("host.list_clients"),
            query("host.get_telemetry"),
        )
        .unwrap();
        assert_eq!(peak.load(SeqCst), 3);
    }
}
