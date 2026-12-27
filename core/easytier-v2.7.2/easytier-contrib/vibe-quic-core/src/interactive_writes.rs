//! Admission for the IME and pointer channels. No network wait on a capture,
//! UI or presentation thread. A worker never looks up a replacement client.
use crate::channels::{CursorShapeMessage, ImeTextMessage};
use crate::client::VibeQuicClient;
use crate::ffi_server_io::VIBE_ERR_ENOSPC;
use crate::server::ServerClient;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

const WRITE_BUDGET: Duration = Duration::from_millis(225);
const IME_QUEUE: usize = 32;
type Commit = (u64, ImeTextMessage, OwnedSemaphorePermit);

#[derive(Default)]
pub(crate) struct ImeWrites {
    session: watch::Sender<u64>,
    sender: OnceLock<mpsc::Sender<Commit>>,
    bytes: OnceLock<Arc<Semaphore>>,
    stalled: AtomicBool,
    failed: AtomicBool,
}

impl ImeWrites {
    pub fn begin(&self, session: u64) {
        self.session.send_replace(session);
        self.failed.store(false, Ordering::Release);
    }
}

impl VibeQuicClient {
    // As with touches, 0 means accepted for this session. Never evict a
    // previous commit, coalesce text, or wait behind it to release a key.
    pub(crate) fn enqueue_ime(self: &Arc<Self>, msg: ImeTextMessage) -> i32 {
        let lane = &self.ime_writes;
        let session = *lane.session.borrow();
        if session == 0
            || self.connection.close_reason().is_some()
            || lane.failed.swap(false, Ordering::AcqRel)
        {
            return -1;
        }
        if lane.stalled.load(Ordering::Acquire) {
            return VIBE_ERR_ENOSPC;
        }
        // Bound the entire queue, including a commit currently being split
        // into code-point aligned chunks. Do not truncate a long paste.
        let bytes = lane
            .bytes
            .get_or_init(|| Arc::new(Semaphore::new(crate::protocol::MAX_CONTROL_FRAME_BYTES)));
        let Ok(count) = u32::try_from(msg.text_utf8.len()) else {
            return VIBE_ERR_ENOSPC;
        };
        let Ok(permit) = bytes.clone().try_acquire_many_owned(count) else {
            return VIBE_ERR_ENOSPC;
        };
        let tx = lane.sender.get_or_init(|| {
            let (tx, rx) = mpsc::channel(IME_QUEUE);
            crate::vibe_runtime().spawn(write_ime(
                Arc::downgrade(self),
                lane.session.subscribe(),
                rx,
            ));
            tx
        });
        match tx.try_send((session, msg, permit)) {
            Ok(()) => 0,
            Err(mpsc::error::TrySendError::Full(_)) => VIBE_ERR_ENOSPC,
            Err(mpsc::error::TrySendError::Closed(_)) => -1,
        }
    }
}

async fn write_ime(
    client: Weak<VibeQuicClient>,
    mut session: watch::Receiver<u64>,
    mut rx: mpsc::Receiver<Commit>,
) {
    while let Some((id, msg, _permit)) = rx.recv().await {
        let Some(c) = client.upgrade() else { break };
        if *session.borrow_and_update() != id {
            continue;
        }
        let lane = &c.ime_writes;
        let result = {
            let write = c.send_ime_utf8(&msg);
            tokio::pin!(write);
            tokio::select! {
                biased;
                _ = c.connection.closed() => break,
                _ = session.changed() => None,
                result = async {
                    match tokio::time::timeout(WRITE_BUDGET, &mut write).await {
                        Ok(result) => result,
                        Err(_) => {
                            // Resume the exact same write. Restarting or cancelling
                            // here can duplicate a prefix or truncate multi-part text.
                            lane.stalled.store(true, Ordering::Release);
                            write.await
                        }
                    }
                } => Some(result),
            }
        };
        if !matches!(result, Some(Ok(()))) {
            c.persistent_ime_uni.set_stream(None).await;
            if result.is_some() && *session.borrow() == id {
                lane.failed.store(true, Ordering::Release);
                eprintln!("VV Remote: IME stream write failed");
            }
        }
        lane.stalled.store(false, Ordering::Release);
    }
}

struct CursorUpdate {
    session: u64,
    overlay: bool,
    msg: CursorShapeMessage,
}

impl CursorUpdate {
    // A move normally carries only the hash of the preceding shape. It must
    // inherit an unsent bitmap if it supersedes that shape in the mailbox.
    fn supersede(&mut self, previous: Self) {
        if self.session == previous.session
            && self.overlay == previous.overlay
            && self.msg.pixels_rgba.is_empty()
            && self.msg.visible
            && self.msg.shape_hash == previous.msg.shape_hash
            && self.msg.track_id == previous.msg.track_id
            && self.msg.standard_kind == previous.msg.standard_kind
            && self.msg.width == previous.msg.width
            && self.msg.height == previous.msg.height
        {
            self.msg.pixels_rgba = previous.msg.pixels_rgba;
        }
    }
}

#[derive(Default)]
pub(crate) struct CursorWrites {
    pending: Mutex<Option<CursorUpdate>>,
    sender: OnceLock<mpsc::Sender<()>>,
}

impl ServerClient {
    fn wants_cursor(&self, session: u64, overlay: bool) -> bool {
        session != 0
            && self.media_session_id.load(Ordering::Acquire) == session
            && (!overlay || self.local_cursor.load(Ordering::Acquire))
            && self.conn.close_reason().is_none()
    }

    pub(crate) fn enqueue_cursor(
        self: &Arc<Self>,
        session: u64,
        overlay: bool,
        msg: CursorShapeMessage,
    ) -> i32 {
        if !self.wants_cursor(session, overlay) {
            return -1;
        }
        let lane = &self.cursor_writes;
        let tx = lane.sender.get_or_init(|| {
            let (tx, rx) = mpsc::channel(1);
            crate::vibe_runtime().spawn(write_cursor(Arc::downgrade(self), rx));
            tx
        });
        let mut queue = lane.pending.lock().unwrap();
        if !self.wants_cursor(session, overlay) {
            return -1;
        }
        if queue.as_ref().is_some_and(|pending| {
            pending.session == session && pending.msg.track_id != msg.track_id
        }) {
            return VIBE_ERR_ENOSPC;
        }
        let mut update = CursorUpdate {
            session,
            overlay,
            msg,
        };
        if let Some(old) = queue.take() {
            update.supersede(old);
        }
        *queue = Some(update);
        match tx.try_send(()) {
            Err(mpsc::error::TrySendError::Closed(_)) => -1,
            _ => 0, // Full means a wakeup is already pending.
        }
    }
}

async fn write_cursor(client: Weak<ServerClient>, mut rx: mpsc::Receiver<()>) {
    'outer: while rx.recv().await.is_some() {
        let Some(c) = client.upgrade() else { break };
        let mut failed = None;
        loop {
            if c.conn.close_reason().is_some() {
                break 'outer;
            }
            let next = c.cursor_writes.pending.lock().unwrap().take();
            let mut update = match (next, failed.take()) {
                (Some(mut latest), Some(old)) => {
                    latest.supersede(old);
                    latest
                }
                (Some(m), None) | (None, Some(m)) => m,
                (None, None) => break,
            };
            if !c.wants_cursor(update.session, update.overlay) {
                continue;
            }
            let m = &mut update.msg;
            // Only the legacy DXGI shape sender requests LRU deduplication.
            // Commit a tentative cache change only after a successful write.
            let mut lru = (!update.overlay && !m.pixels_rgba.is_empty())
                .then(|| c.cursor_lru.lock().unwrap().clone());
            let mut pixels = None;
            if let Some(cache) = &mut lru
                && cache.record_cursor(m.shape_hash, m.width, m.height).0
            {
                pixels = Some(std::mem::take(&mut m.pixels_rgba));
            }
            let result = tokio::time::timeout(WRITE_BUDGET, c.cursor.send(&c.conn, m)).await;
            if matches!(result, Ok(Ok(()))) {
                if let Some(cache) = lru {
                    *c.cursor_lru.lock().unwrap() = cache;
                }
            } else {
                if c.conn.close_reason().is_some() {
                    break 'outer;
                }
                // Cursor updates are idempotent. Retry only the latest state,
                // always on a clean stream after an interrupted frame.
                if let Some(pixels) = pixels {
                    m.pixels_rgba = pixels;
                }
                c.cursor.set_stream(None).await;
                c.cursor_lru.lock().unwrap().clear();
                failed = Some(update);
                tokio::select! {
                    _ = c.conn.closed() => break 'outer,
                    _ = tokio::time::sleep(Duration::from_millis(16)) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::CURSOR_KIND_CUSTOM_RGBA;
    use crate::crypto_pair::VibeIdentity;
    use crate::endpoint::VibeQuicServer;
    use crate::protocol::{PERM_ALL_DEFAULT, StartSessionRequest};
    use std::ffi::CString;

    #[test]
    fn coalescing_preserves_the_bitmap_but_never_crosses_sessions() {
        let update = |session, pixels_rgba| CursorUpdate {
            session,
            overlay: true,
            msg: CursorShapeMessage {
                width: 2,
                height: 2,
                shape_hash: 7,
                pixels_rgba,
                visible: true,
                standard_kind: CURSOR_KIND_CUSTOM_RGBA,
                ..Default::default()
            },
        };
        let mut latest = update(41, vec![]);
        latest.supersede(update(41, vec![3; 16]));
        assert_eq!(latest.msg.pixels_rgba, vec![3; 16]);
        let mut next = update(42, vec![]);
        next.supersede(latest);
        assert!(next.msg.pixels_rgba.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_cursor_and_ime_do_not_block_ffi_or_replay_text() {
        let host = VibeIdentity::generate("write-host").unwrap();
        let viewer = VibeIdentity::generate("write-viewer").unwrap();
        let server = Arc::new(
            VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                host.clone(),
                crate::tests::build_test_bootstrap(),
            )
            .unwrap(),
        );
        server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client = Arc::new(
            VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
                .await
                .unwrap(),
        );
        let req = StartSessionRequest {
            app_id: 1,
            width: 1280,
            height: 720,
            fps_x100: 6000,
            codec: crate::media_caps::CODEC_H264,
            target_max_bitrate_kbps: 20000,
            min_floor_bitrate_kbps: 1500,
            prefer_local_cursor_channel: true,
            client_media_catalog: Some(
                crate::media_caps::MediaCapabilityCatalog::default_desktop_host_catalog(),
            ),
            ..Default::default()
        };
        let started = client.start_session(&req).await.unwrap();
        assert!(started.accepted);
        let owner = server.state.streaming_client().unwrap();
        let sid = crate::NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        let cid = crate::NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        crate::CLIENTS.insert(cid, client.clone());
        crate::SERVERS.insert(sid, server.clone());
        let ime_lock = client.persistent_ime_uni.stream.lock().await;
        let cursor_lock = owner.cursor.stream.lock().await;
        let session = started.session_id;
        let mut writes = tokio::task::spawn_blocking(move || {
            let commit = |s| {
                let value = CString::new(s).unwrap();
                unsafe { crate::ffi_vsp_ext::vibe_client_send_ime_commit(cid, value.as_ptr()) }
            };
            assert_eq!(commit("甲"), 0);
            assert_eq!(commit("乙"), 0);
            let mut meta = [0, CURSOR_KIND_CUSTOM_RGBA as i32, 1, 0, 0, 2, 2, 7, 0, 8, 9];
            for i in 0..80 {
                meta[9] = i;
                let bytes = [4u8; 16];
                assert_eq!(
                    unsafe {
                        crate::ffi_cursor::vibe_server_cursor_event(
                            sid,
                            session,
                            &meta,
                            bytes.as_ptr(),
                            if i == 0 { 16 } else { 0 },
                        )
                    },
                    0
                );
            }
        });
        tokio::time::timeout(Duration::from_millis(200), &mut writes)
            .await
            .expect("FFI waited for a stalled transport")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !client.ime_writes.stalled.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            client.enqueue_ime(ImeTextMessage::default()),
            VIBE_ERR_ENOSPC
        );
        drop(ime_lock);
        drop(cursor_lock);
        tokio::time::timeout(Duration::from_secs(2), async {
            let mut text = Vec::new();
            let mut shape = false;
            let mut last = None;
            loop {
                while let Some(m) = server.pop_latest_ime() {
                    text.push(m.text_utf8);
                }
                while let Some(m) = client.received_cursors.lock().unwrap().pop_front() {
                    if m.pixels_rgba == [4u8; 16] {
                        shape = true;
                    }
                    last = m.position.map(|p| p & 0xffff);
                }
                if text.len() >= 2 && last == Some(79) {
                    assert_eq!(text, ["甲", "乙"]);
                    assert!(shape);
                    assert!(!client.ime_writes.stalled.load(Ordering::Acquire));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        crate::CLIENTS.remove(&cid);
        crate::SERVERS.remove(&sid);
        client.close();
        server.shutdown();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_push_cursor_shape_coalesces_deduplicates_and_stops_on_close() {
        let host = VibeIdentity::generate("cursor-push-host").unwrap();
        let viewer = VibeIdentity::generate("cursor-push-viewer").unwrap();
        let server = Arc::new(
            VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                host.clone(),
                crate::tests::build_test_bootstrap(),
            )
            .unwrap(),
        );
        server.authorize_ed25519_pubkey(viewer.ed25519_pubkey, PERM_ALL_DEFAULT);
        let client = Arc::new(
            VibeQuicClient::connect_pinned(server.local_addr(), &viewer, host.ed25519_pubkey)
                .await
                .unwrap(),
        );
        let req = StartSessionRequest {
            app_id: 1,
            width: 1280,
            height: 720,
            fps_x100: 6000,
            codec: crate::media_caps::CODEC_H264,
            target_max_bitrate_kbps: 20000,
            min_floor_bitrate_kbps: 1500,
            prefer_local_cursor_channel: true,
            client_media_catalog: Some(
                crate::media_caps::MediaCapabilityCatalog::default_desktop_host_catalog(),
            ),
            ..Default::default()
        };
        let started = client.start_session(&req).await.unwrap();
        assert!(started.accepted);
        let owner = server.state.streaming_client().unwrap();
        let sid = crate::NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        crate::SERVERS.insert(sid, server.clone());

        // Hold the cursor stream mutex to simulate QUIC flow-control backpressure.
        let cursor_lock = owner.cursor.stream.lock().await;
        let mut writes = tokio::task::spawn_blocking(move || {
            let stale_rgba = [0xAAu8; 16];
            let latest_rgba = [0xBBu8; 16];
            assert_eq!(
                unsafe {
                    crate::ffi_phase2_ext::vibe_server_push_cursor_shape(
                        sid,
                        0x1111,
                        CURSOR_KIND_CUSTOM_RGBA,
                        true,
                        2,
                        2,
                        1,
                        1,
                        stale_rgba.as_ptr(),
                        stale_rgba.len(),
                    )
                },
                0
            );
            assert_eq!(
                unsafe {
                    crate::ffi_phase2_ext::vibe_server_push_cursor_shape(
                        sid,
                        0x2222,
                        CURSOR_KIND_CUSTOM_RGBA,
                        true,
                        2,
                        2,
                        2,
                        3,
                        latest_rgba.as_ptr(),
                        latest_rgba.len(),
                    )
                },
                0
            );
            // Hash-only follow-up for 0x2222 must preserve the unsent RGBA bitmap.
            assert_eq!(
                unsafe {
                    crate::ffi_phase2_ext::vibe_server_push_cursor_shape(
                        sid,
                        0x2222,
                        CURSOR_KIND_CUSTOM_RGBA,
                        true,
                        2,
                        2,
                        2,
                        3,
                        std::ptr::null(),
                        0,
                    )
                },
                0
            );
        });
        tokio::time::timeout(Duration::from_millis(200), &mut writes)
            .await
            .expect("vibe_server_push_cursor_shape blocked on stalled cursor channel")
            .unwrap();

        drop(cursor_lock);

        let delivered = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(m) = client.received_cursors.lock().unwrap().pop_front() {
                    if m.shape_hash == 0x2222 {
                        return m;
                    }
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("latest coalesced cursor shape was not delivered");
        assert_eq!(delivered.pixels_rgba, vec![0xBBu8; 16]);
        assert_eq!((delivered.hotspot_x, delivered.hotspot_y), (2, 3));

        // Pushing the same shape hash again should be deduplicated by cursor_lru.
        let latest_rgba = [0xBBu8; 16];
        assert_eq!(
            unsafe {
                crate::ffi_phase2_ext::vibe_server_push_cursor_shape(
                    sid,
                    0x2222,
                    CURSOR_KIND_CUSTOM_RGBA,
                    true,
                    2,
                    2,
                    2,
                    3,
                    latest_rgba.as_ptr(),
                    latest_rgba.len(),
                )
            },
            0
        );
        let deduped = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(m) = client.received_cursors.lock().unwrap().pop_front() {
                    return m;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("LRU-deduplicated cursor update was not delivered");
        assert_eq!(deduped.shape_hash, 0x2222);
        assert!(deduped.pixels_rgba.is_empty());

        // Closing the QUIC connection stops the cursor writer cleanly and rejects further enqueues.
        client.close();
        tokio::time::timeout(Duration::from_secs(2), owner.conn.closed())
            .await
            .expect("server connection did not observe close");
        assert_eq!(
            unsafe {
                crate::ffi_phase2_ext::vibe_server_push_cursor_shape(
                    sid,
                    0x3333,
                    CURSOR_KIND_CUSTOM_RGBA,
                    true,
                    2,
                    2,
                    0,
                    0,
                    latest_rgba.as_ptr(),
                    latest_rgba.len(),
                )
            },
            -1
        );

        crate::SERVERS.remove(&sid);
        server.shutdown();
    }
}
