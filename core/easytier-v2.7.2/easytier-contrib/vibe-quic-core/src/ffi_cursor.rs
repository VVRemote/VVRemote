//! Cursor metadata is independent of the video stream. No work waits on a video frame.
use crate::channels::{CURSOR_KIND_CUSTOM_RGBA, CURSOR_KIND_HIDDEN, CursorShapeMessage};
use crate::{ffi_block_on, ffi_catch, get_client, get_server};
use std::collections::VecDeque;
use std::sync::{Mutex, atomic::Ordering};
use tokio::sync::Notify;

pub const META: usize = 11;
const MAX_SIDE: u32 = 256;

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_set_cursor_mode(client: u64, local: i32) -> i32 {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client) else {
            return -1;
        };
        ffi_block_on(c.set_cursor_mode(local != 0)).map_or(-1, |_| 0)
    })
}

/// -1 = no such live session; 0 = host composites the pointer; 1 = client overlay.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_cursor_mode(handle: u64, session: u64) -> i32 {
    ffi_catch!(-1, || get_server(handle)
        .and_then(|s| s.state.streaming_client())
        .filter(|c| session != 0 && c.media_session_id.load(Ordering::Acquire) == session)
        .map_or(-1, |c| i32::from(c.local_cursor.load(Ordering::Acquire))))
}

fn valid(m: &CursorShapeMessage) -> bool {
    (1..=CURSOR_KIND_CUSTOM_RGBA).contains(&m.standard_kind)
        && m.track_id <= 255
        && m.width <= MAX_SIDE
        && m.height <= MAX_SIDE
        && (m.pixels_rgba.is_empty()
            || m.pixels_rgba.len() == m.width as usize * m.height as usize * 4)
}

pub(crate) fn enqueue(
    q: &Mutex<VecDeque<CursorShapeMessage>>,
    ready: &Notify,
    m: CursorShapeMessage,
) {
    if !valid(&m) {
        return;
    }
    let mut queue = q.lock().unwrap();
    // Replace a pending move, preserving the first packet carrying a new bitmap.
    if m.position.is_some()
        && m.pixels_rgba.is_empty()
        && queue.back().is_some_and(|p| {
            p.position.is_some()
                && p.pixels_rgba.is_empty()
                && p.track_id == m.track_id
                && p.visible == m.visible
                && p.standard_kind == m.standard_kind
                && p.shape_hash == m.shape_hash
        })
    {
        queue.pop_back();
    }
    if queue.len() >= 32 {
        queue.pop_front();
    }
    queue.push_back(m);
    drop(queue);
    ready.notify_one();
}

pub fn metadata(m: &CursorShapeMessage) -> [i32; META] {
    [
        m.track_id as i32,
        m.standard_kind as i32,
        i32::from(m.visible),
        m.hotspot_x,
        m.hotspot_y,
        m.width as i32,
        m.height as i32,
        m.shape_hash as i32,
        (m.shape_hash >> 32) as i32,
        m.position.map_or(-1, |p| (p & 0xffff) as i32),
        m.position.map_or(-1, |p| (p >> 16) as i32),
    ]
}

impl crate::VibeQuicClient {
    pub async fn next_cursor(&self) -> Option<CursorShapeMessage> {
        loop {
            let notified = self.cursor_ready.notified();
            if self.connection.close_reason().is_some() {
                return None;
            }
            if let Some(m) = self.received_cursors.lock().ok()?.pop_front() {
                return Some(m);
            }
            tokio::select! {
                _ = self.connection.closed() => return None,
                _ = notified => {}
            }
        }
    }

    pub async fn wait_cursor(&self, timeout: std::time::Duration) -> i32 {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.cursor_ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.connection.close_reason().is_some() {
                return -1;
            }
            match self.received_cursors.lock() {
                Ok(q) if !q.is_empty() => return 1,
                Err(_) => return -1,
                Ok(_) => {}
            }
            tokio::select! {
                _ = self.connection.closed() => return -1,
                _ = &mut notified => {}
                _ = tokio::time::sleep_until(deadline) => {
                    if self.connection.close_reason().is_some() {
                        return -1;
                    }
                    return match self.received_cursors.lock() {
                        Ok(q) => i32::from(!q.is_empty()),
                        Err(_) => -1,
                    };
                }
            }
        }
    }
}

/// # Safety
/// `meta` points at 11 signed 32-bit values, `rgba` to exactly `len` bytes when not empty.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_cursor_event(
    handle: u64,
    session: u64,
    meta: *const [i32; META],
    rgba: *const u8,
    len: usize,
) -> i32 {
    ffi_catch!(-1, || {
        let Some(a) = (unsafe { meta.as_ref() }) else {
            return -1;
        };
        if session == 0
            || len > MAX_SIDE as usize * MAX_SIDE as usize * 4
            || (len != 0 && rgba.is_null())
        {
            return -1;
        }
        let Some(owner) = get_server(handle)
            .and_then(|s| s.state.streaming_client())
            .filter(|c| {
                c.media_session_id.load(Ordering::Acquire) == session
                    && c.local_cursor.load(Ordering::Acquire)
            })
        else {
            return -1;
        };
        let shown = a[2] != 0 && a[1] != CURSOR_KIND_HIDDEN as i32;
        let m = CursorShapeMessage {
            track_id: a[0] as u32,
            standard_kind: a[1] as u32,
            visible: shown,
            hotspot_x: a[3],
            hotspot_y: a[4],
            width: a[5] as u32,
            height: a[6] as u32,
            shape_hash: (a[7] as u32 as u64) | ((a[8] as u32 as u64) << 32),
            position: if shown {
                Some(
                    u16::try_from(a[9]).unwrap_or(0) as u32
                        | ((u16::try_from(a[10]).unwrap_or(0) as u32) << 16),
                )
            } else {
                None
            },
            pixels_rgba: if len == 0 {
                vec![]
            } else {
                unsafe { std::slice::from_raw_parts(rgba, len) }.to_vec()
            },
        };
        if !valid(&m) {
            return -1;
        }
        // The event source already emits bitmap bytes only on a shape transition.
        // A receiver which disabled rendering must also be able to resume after an eviction.
        owner.enqueue_cursor(session, true, m)
    })
}

/// # Safety
/// `meta` has room for 11 integers and `rgba` is writable for `cap` bytes.
/// Returns -1 if there is no update, 0 for a cached/standard shape or the new bitmap length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_take_cursor(
    handle: u64,
    meta: *mut [i32; META],
    rgba: *mut u8,
    cap: usize,
) -> isize {
    ffi_catch!(-1, || {
        let Some(c) = get_client(handle) else {
            return -1;
        };
        if meta.is_null() {
            return -1;
        }
        let Some(m) = c.received_cursors.lock().unwrap().pop_front() else {
            return -1;
        };
        let size = m.pixels_rgba.len();
        if size > cap || (size > 0 && rgba.is_null()) {
            return -1;
        }
        unsafe {
            *meta = metadata(&m);
            if size > 0 {
                std::ptr::copy_nonoverlapping(m.pixels_rgba.as_ptr(), rgba, size);
            }
        }
        size as isize
    })
}

/// Bounded blocking wait for synchronous cursor consumers after an empty
/// `vibe_client_take_cursor()`. Never call from inside a Tokio worker thread.
/// Returns `1` when at least one cursor packet is queued, `0` on healthy timeout,
/// and `-1` when the client handle is invalid or the connection is closed.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_wait_cursor(client_handle: u64, timeout_ms: u32) -> i32 {
    ffi_catch!(-1, || {
        let Some(c) = get_client(client_handle) else {
            return -1;
        };
        if c.connection.close_reason().is_some() {
            return -1;
        }
        match c.received_cursors.lock() {
            Ok(q) if !q.is_empty() => return 1,
            Err(_) => return -1,
            Ok(_) => {}
        }
        if timeout_ms == 0 {
            return 0;
        }
        let timeout = std::time::Duration::from_millis(timeout_ms.min(1000) as u64);
        ffi_block_on(c.wait_cursor(timeout))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::time::{Duration, Instant};

    #[test]
    fn moves_keep_shape_and_latest_position_without_a_video_frame() {
        let q = Mutex::new(VecDeque::new());
        let notify = Notify::new();
        let mut message = CursorShapeMessage {
            standard_kind: CURSOR_KIND_CUSTOM_RGBA,
            visible: true,
            width: 2,
            height: 2,
            shape_hash: 0xfedcba9898765432,
            pixels_rgba: vec![5; 16],
            position: Some(0),
            ..Default::default()
        };
        enqueue(&q, &notify, message.clone());
        message.pixels_rgba.clear();
        for i in 1..=65535u32 {
            message.position = Some(i | (i << 16));
            enqueue(&q, &notify, message.clone());
        }
        let queue = q.lock().unwrap();
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].pixels_rgba.len(), 16);
        let meta = metadata(&queue[1]);
        assert_eq!(&meta[9..], &[65535, 65535]);
        assert_eq!(meta[7] as u32, 0x98765432);
        assert_eq!(meta[8] as u32, 0xfedcba98);
    }

    #[test]
    fn wait_cursor_handles_queued_enqueue_timeout_and_close() {
        assert_eq!(vibe_client_wait_cursor(0, 50), -1);
        assert_eq!(vibe_client_wait_cursor(u64::MAX, 50), -1);

        let (mut srv_hex, mut cli_hex) = (std::ptr::null_mut(), std::ptr::null_mut());
        let cn_s = CString::new("HostCur").unwrap();
        let cn_c = CString::new("CliCur").unwrap();
        let bind_c = CString::new("127.0.0.1:0").unwrap();
        let cat =
            CString::new(r#"{"videoProfiles":[{"codec":1}],"preferLocalCursorChannel":true}"#)
                .unwrap();

        unsafe {
            let sh_id = crate::ffi::vibe_identity_generate(cn_s.as_ptr(), &mut srv_hex);
            let ch_id = crate::ffi::vibe_identity_generate(cn_c.as_ptr(), &mut cli_hex);
            let mut port = 0u16;
            let srv_h = crate::vibe_server_start(bind_c.as_ptr(), sh_id, cn_s.as_ptr(), &mut port);
            assert!(
                srv_h != 0
                    && crate::vibe_server_authorize_ed25519(
                        srv_h,
                        cli_hex,
                        crate::protocol::PERM_ALL_DEFAULT
                    ) == 0
            );
            let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
            let mut init_kbps = 0u32;
            let cli_h = crate::vibe_client_connect_and_launch_with_catalog(
                addr_c.as_ptr(),
                ch_id,
                srv_hex,
                1,
                1280,
                720,
                6000,
                15000,
                cat.as_ptr(),
                &mut init_kbps,
            );
            assert_ne!(cli_h, 0);
            let client = get_client(cli_h).expect("client handle must exist");

            // 1. Empty queue returns 0 after bounded timeout.
            let t_timeout = Instant::now();
            assert_eq!(vibe_client_wait_cursor(cli_h, 30), 0);
            assert!(t_timeout.elapsed() >= Duration::from_millis(20));

            let sample = CursorShapeMessage {
                standard_kind: CURSOR_KIND_CUSTOM_RGBA,
                visible: true,
                width: 2,
                height: 2,
                shape_hash: 0x1122334455667788,
                pixels_rgba: vec![0xaa; 16],
                position: Some(100 | (200 << 16)),
                ..Default::default()
            };

            // 2. Returns 1 immediately when a cursor packet is already queued.
            enqueue(
                &client.received_cursors,
                &client.cursor_ready,
                sample.clone(),
            );
            assert_eq!(vibe_client_wait_cursor(cli_h, 0), 1);
            let mut meta = [0i32; META];
            let mut rgba = [0u8; 64];
            assert_eq!(
                vibe_client_take_cursor(cli_h, &mut meta, rgba.as_mut_ptr(), rgba.len()),
                16
            );

            // 3. Enqueue wakes the waiter before its deadline. Allow scheduler jitter on CI.
            let waiter = std::thread::spawn(move || {
                let rc = vibe_client_wait_cursor(cli_h, 1000);
                (rc, Instant::now())
            });
            std::thread::sleep(Duration::from_millis(15));
            let t_enqueue = Instant::now();
            enqueue(&client.received_cursors, &client.cursor_ready, sample);
            let (rc, t_wake) = waiter.join().unwrap();
            assert_eq!(rc, 1);
            let wake_latency = t_wake.saturating_duration_since(t_enqueue);
            assert!(
                wake_latency < Duration::from_millis(500),
                "expected enqueue to wake the cursor waiter, got {:?}",
                wake_latency
            );
            assert_eq!(
                vibe_client_take_cursor(cli_h, &mut meta, rgba.as_mut_ptr(), rgba.len()),
                16
            );

            // 4. Returns -1 promptly when the connection closes while blocked.
            let close_waiter = std::thread::spawn(move || {
                let rc = vibe_client_wait_cursor(cli_h, 1000);
                (rc, Instant::now())
            });
            std::thread::sleep(Duration::from_millis(15));
            let t_close = Instant::now();
            crate::vibe_client_close(cli_h);
            let (close_rc, t_close_wake) = close_waiter.join().unwrap();
            assert_eq!(close_rc, -1);
            assert!(t_close_wake.saturating_duration_since(t_close) < Duration::from_millis(750));
            assert_eq!(vibe_client_wait_cursor(cli_h, 250), -1);

            crate::vibe_server_stop(srv_h);
            crate::ffi::vibe_identity_destroy(sh_id);
            crate::ffi::vibe_identity_destroy(ch_id);
            crate::ffi::vibe_free_string(srv_hex);
            crate::ffi::vibe_free_string(cli_hex);
        }
    }
}
