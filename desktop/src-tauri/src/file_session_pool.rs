//! Per-peer `ALPN_VIBE_FILE` QUIC session pool with single-flight connect
//! deduplication, liveness + idle TTL eviction, and safe concurrent retry.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use vibe_quic_core::controller_route::ControllerRoute;
use vibe_quic_core::crypto_pair::VibeIdentity;
use vibe_quic_core::file_transfer::StandaloneFileSession;

pub const DEFAULT_FILE_SESSION_IDLE_TTL: Duration = Duration::from_secs(50);
pub const FILE_SESSION_SWEEP_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileSessionKey {
    pub pinned_ed25519_hex: String,
    pub endpoint: String,
}

impl FileSessionKey {
    pub fn new(endpoint: &str, pinned_ed25519_hex: &str) -> Self {
        Self {
            pinned_ed25519_hex: normalize_hex(pinned_ed25519_hex),
            endpoint: endpoint.trim().to_string(),
        }
    }
}

fn normalize_hex(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

struct PooledEntry {
    session: Arc<StandaloneFileSession>,
    route: ControllerRoute,
    last_used: Instant,
}

#[derive(Default)]
struct PoolState {
    entries: HashMap<FileSessionKey, PooledEntry>,
    inflight: HashMap<FileSessionKey, Arc<tokio::sync::Mutex<()>>>,
    generation: u64,
}

impl Drop for PoolState {
    fn drop(&mut self) {
        for (_, entry) in self.entries.drain() {
            entry.session.close();
        }
    }
}

/// Borrowed handle to a pooled `StandaloneFileSession`.
/// Updates `last_used` on drop so idle TTL measures time since the last
/// operation completed rather than when it started.
pub struct PooledFileSession {
    pub session: Arc<StandaloneFileSession>,
    pub key: FileSessionKey,
    pub reused: bool,
    pool: FileSessionPool,
}

impl Drop for PooledFileSession {
    fn drop(&mut self) {
        self.pool.touch(&self.key, &self.session);
    }
}

#[derive(Clone)]
pub struct FileSessionPool {
    inner: Arc<Mutex<PoolState>>,
    idle_ttl: Duration,
    connect_count: Arc<AtomicU64>,
}

impl Default for FileSessionPool {
    fn default() -> Self {
        Self::with_idle_ttl(DEFAULT_FILE_SESSION_IDLE_TTL)
    }
}

impl FileSessionPool {
    pub fn with_idle_ttl(idle_ttl: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PoolState::default())),
            idle_ttl,
            connect_count: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn connect_count(&self) -> u64 {
        self.connect_count.load(Ordering::Relaxed)
    }

    pub fn active_session_count(&self) -> usize {
        self.inner
            .lock()
            .map(|st| st.entries.len())
            .unwrap_or_default()
    }

    /// Spawns a lightweight periodic sweeper that evicts closed or idle-expired
    /// sessions. Exits automatically when all clones of the pool are dropped.
    pub fn spawn_periodic_sweep(&self) {
        let weak = Arc::downgrade(&self.inner);
        let idle_ttl = self.idle_ttl;
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(FILE_SESSION_SWEEP_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await;
            loop {
                interval.tick().await;
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let evicted = {
                    let Ok(mut st) = inner.lock() else {
                        break;
                    };
                    collect_expired_locked(&mut st, idle_ttl)
                };
                for session in evicted {
                    session.close();
                }
            }
        });
    }

    /// Returns a live, non-expired pooled session for the normalized peer key
    /// and active route without calling `fleet_for_store` or `resolve_endpoint`.
    pub fn get_live_for_peer(
        &self,
        pinned_ed25519_hex: &str,
        route: ControllerRoute,
    ) -> Option<PooledFileSession> {
        let norm_hex = normalize_hex(pinned_ed25519_hex);
        if norm_hex.is_empty() {
            return None;
        }
        let (found, evicted) = {
            let mut st = self.inner.lock().ok()?;
            let evicted = collect_expired_locked(&mut st, self.idle_ttl);
            let matched_key = st
                .entries
                .iter()
                .filter(|(k, e)| {
                    k.pinned_ed25519_hex == norm_hex
                        && e.route == route
                        && e.session.connection.close_reason().is_none()
                        && (e.last_used.elapsed() < self.idle_ttl
                            || Arc::strong_count(&e.session) > 1)
                })
                .max_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let found = matched_key.and_then(|key| {
                let entry = st.entries.get_mut(&key)?;
                entry.last_used = Instant::now();
                Some(PooledFileSession {
                    session: Arc::clone(&entry.session),
                    key,
                    reused: true,
                    pool: self.clone(),
                })
            });
            (found, evicted)
        };
        for session in evicted {
            session.close();
        }
        found
    }

    /// Acquires a live pooled session for `(pinned_ed25519_hex, endpoint)`,
    /// deduplicating concurrent connection handshakes per key without holding
    /// the pool map mutex across async awaits.
    #[allow(clippy::too_many_arguments)]
    pub async fn acquire(
        &self,
        endpoint: &str,
        pinned_ed25519_hex: &str,
        pk: [u8; 32],
        identity: &VibeIdentity,
        timeout: Duration,
        timeout_error: impl FnOnce() -> String,
        resolve_error: impl FnOnce(String) -> String,
    ) -> Result<PooledFileSession, String> {
        let key = FileSessionKey::new(endpoint, pinned_ed25519_hex);
        let route = ControllerRoute::current()?;

        // 1. Fast path: check existing live entry under short std::sync::Mutex.
        let (fast_hit, flight_lock, evicted) = {
            let mut st = self.inner.lock().map_err(|e| e.to_string())?;
            let evicted = collect_expired_locked(&mut st, self.idle_ttl);
            if let Some(entry) = st.entries.get_mut(&key)
                && entry.route == route
                && entry.session.connection.close_reason().is_none()
            {
                entry.last_used = Instant::now();
                (
                    Some(PooledFileSession {
                        session: Arc::clone(&entry.session),
                        key: key.clone(),
                        reused: true,
                        pool: self.clone(),
                    }),
                    None,
                    evicted,
                )
            } else {
                let lock = st
                    .inflight
                    .entry(key.clone())
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                    .clone();
                (None, Some(lock), evicted)
            }
        };
        for session in evicted {
            session.close();
        }
        if let Some(hit) = fast_hit {
            return Ok(hit);
        }

        // 2. Single-flight path: serialize concurrent connects for the same peer key.
        let flight_lock = flight_lock.expect("flight lock present on pool miss");
        let _flight_guard = flight_lock.lock().await;

        // Re-check after acquiring per-key flight lock in case another task connected first.
        let (recheck_hit, generation, evicted) = {
            let mut st = self.inner.lock().map_err(|e| e.to_string())?;
            let evicted = collect_expired_locked(&mut st, self.idle_ttl);
            if let Some(entry) = st.entries.get_mut(&key)
                && entry.route == route
                && entry.session.connection.close_reason().is_none()
            {
                entry.last_used = Instant::now();
                (
                    Some(PooledFileSession {
                        session: Arc::clone(&entry.session),
                        key: key.clone(),
                        reused: true,
                        pool: self.clone(),
                    }),
                    st.generation,
                    evicted,
                )
            } else {
                (None, st.generation, evicted)
            }
        };
        for session in evicted {
            session.close();
        }
        if let Some(hit) = recheck_hit {
            return Ok(hit);
        }

        // 3. Connect outside the pool map mutex.
        let addr = crate::controller_net::resolve_endpoint(&key.endpoint)
            .await
            .map_err(resolve_error)?;
        let session = tokio::time::timeout(
            timeout,
            StandaloneFileSession::connect(addr, identity, pk, route),
        )
        .await
        .map_err(|_| timeout_error())??;
        self.connect_count.fetch_add(1, Ordering::Relaxed);
        let session = Arc::new(session);

        // 4. Store in pool unless an invalidation/eviction raced with our connect.
        let replaced = {
            let mut st = self.inner.lock().map_err(|e| e.to_string())?;
            if st.generation == generation {
                st.entries
                    .insert(
                        key.clone(),
                        PooledEntry {
                            session: Arc::clone(&session),
                            route,
                            last_used: Instant::now(),
                        },
                    )
                    .map(|old| old.session)
            } else {
                None
            }
        };
        if let Some(old) = replaced {
            old.close();
        }

        Ok(PooledFileSession {
            session,
            key,
            reused: false,
            pool: self.clone(),
        })
    }

    /// Evicts and closes the pooled entry for `key` only if it still points to `session`.
    pub fn evict_if_same(&self, key: &FileSessionKey, session: &Arc<StandaloneFileSession>) {
        let removed = {
            let Ok(mut st) = self.inner.lock() else {
                return;
            };
            if st
                .entries
                .get(key)
                .is_some_and(|e| Arc::ptr_eq(&e.session, session))
            {
                st.entries.remove(key).map(|e| e.session)
            } else {
                None
            }
        };
        if let Some(s) = removed {
            s.close();
        }
    }

    /// Evicts and closes all pooled sessions for the given normalized peer public key.
    pub fn evict_peer(&self, pinned_ed25519_hex: &str) {
        let norm = normalize_hex(pinned_ed25519_hex);
        if norm.is_empty() {
            return;
        }
        let evicted = {
            let Ok(mut st) = self.inner.lock() else {
                return;
            };
            st.generation = st.generation.wrapping_add(1);
            let keys: Vec<_> = st
                .entries
                .keys()
                .filter(|k| k.pinned_ed25519_hex == norm)
                .cloned()
                .collect();
            keys.into_iter()
                .filter_map(|k| st.entries.remove(&k).map(|e| e.session))
                .collect::<Vec<_>>()
        };
        for session in evicted {
            session.close();
        }
    }

    /// Evicts and closes all pooled sessions targeting the given endpoint.
    pub fn evict_endpoint(&self, endpoint: &str) {
        let norm = endpoint.trim();
        if norm.is_empty() {
            return;
        }
        let evicted = {
            let Ok(mut st) = self.inner.lock() else {
                return;
            };
            st.generation = st.generation.wrapping_add(1);
            let keys: Vec<_> = st
                .entries
                .keys()
                .filter(|k| k.endpoint.eq_ignore_ascii_case(norm))
                .cloned()
                .collect();
            keys.into_iter()
                .filter_map(|k| st.entries.remove(&k).map(|e| e.session))
                .collect::<Vec<_>>()
        };
        for session in evicted {
            session.close();
        }
    }

    /// Closes and removes all pooled sessions (daemon exit, route change, etc.).
    pub fn close_all(&self) {
        let evicted = {
            let Ok(mut st) = self.inner.lock() else {
                return;
            };
            st.generation = st.generation.wrapping_add(1);
            st.entries
                .drain()
                .map(|(_, e)| e.session)
                .collect::<Vec<_>>()
        };
        for session in evicted {
            session.close();
        }
    }

    /// Evicts all closed or idle-expired sessions and returns how many were removed.
    pub fn sweep_expired(&self) -> usize {
        let evicted = {
            let Ok(mut st) = self.inner.lock() else {
                return 0;
            };
            collect_expired_locked(&mut st, self.idle_ttl)
        };
        let count = evicted.len();
        for session in evicted {
            session.close();
        }
        count
    }

    fn touch(&self, key: &FileSessionKey, session: &Arc<StandaloneFileSession>) {
        if let Ok(mut st) = self.inner.lock()
            && let Some(entry) = st.entries.get_mut(key)
            && Arc::ptr_eq(&entry.session, session)
            && entry.session.connection.close_reason().is_none()
        {
            entry.last_used = Instant::now();
        }
    }
}

fn collect_expired_locked(
    st: &mut PoolState,
    idle_ttl: Duration,
) -> Vec<Arc<StandaloneFileSession>> {
    let mut to_remove = Vec::new();
    for (k, entry) in &st.entries {
        let closed = entry.session.connection.close_reason().is_some();
        let idle_expired =
            entry.last_used.elapsed() >= idle_ttl && Arc::strong_count(&entry.session) == 1;
        if closed || idle_expired {
            to_remove.push(k.clone());
        }
    }
    let evicted = to_remove
        .into_iter()
        .filter_map(|k| st.entries.remove(&k).map(|e| e.session))
        .collect();
    st.inflight
        .retain(|_, lock| Arc::strong_count(lock) > 1 || lock.try_lock().is_err());
    evicted
}

/// Returns `true` when an error occurred because a pooled QUIC connection
/// closed remotely rather than because of an application-level `ERR:...` reply.
pub fn is_retryable_closed_session(session: &StandaloneFileSession, err: &str) -> bool {
    if err.starts_with("ERR:") {
        return false;
    }
    if session.connection.close_reason().is_some() {
        return true;
    }
    let low = err.to_ascii_lowercase();
    low.contains("connection closed")
        || low.contains("connection lost")
        || low.contains("closed by peer")
        || low.contains("application closed")
        || low.contains("locally closed")
        || low.contains("transport error")
}
