//! One independently replaceable, cumulative update over an ordered QUIC uni stream.
//! Never append a patch to a codec access unit or make another patch depend on it.
use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::{BufMut, Bytes, BytesMut};
use miniz_oxide::deflate::core::{
    CompressorOxide, TDEFLFlush, TDEFLStatus, compress_to_output, create_comp_flags_from_zip_params,
};

use crate::media_caps::CapabilityExtension;
use crate::seq_arith::seq_gt_u32;

pub const URI: &str = "vsp.desktop-patch.v1";
pub const MAGIC: [u8; 4] = *b"VDP1";
pub const MAX_PIXELS: usize = 16_384;
pub const HEADER: usize = 36;
pub const MAX_WIRE: usize = HEADER + 4 * MAX_PIXELS;
pub const RECT_HEADER: usize = 12;
/// Only a negotiated move may carry a larger *decompressed* edge strip.
/// Never increase MAX_WIRE or the active per-frame transport allowance.
pub const MAX_MOVE_BYTES: usize = 256 * 1024 - RECT_HEADER;
const DEFLATE: u8 = 1;

pub fn capability() -> CapabilityExtension {
    CapabilityExtension {
        namespace_uri: URI.into(),
        version: 1,
        critical: false,
        payload: vec![],
    }
}

/// A zero width reserves the six-word header for a negotiated batch:
/// 0, rectangle_count, move_count, purpose, byte_length_lo, byte_length_hi.
/// The (possibly deflated) body contains 12-byte pixel descriptors, 16-byte
/// move descriptors, then tightly packed BGRA planes in descriptor order.
pub const MAX_REGIONS: usize = 16;
pub const MAX_MOVES: usize = 8;
pub const REFINE: u16 = 1;

fn geometry_at(data: &[u8]) -> [u16; 6] {
    std::array::from_fn(|i| u16::from_le_bytes([data[2 * i], data[2 * i + 1]]))
}

fn declared_size(g: &[u16; 6], options: u32) -> Option<usize> {
    use crate::performance_options::{DETAIL, MOVES, REGIONS};
    if g[0] != 0 {
        return pixel_bytes(g, MAX_PIXELS);
    }
    let (rects, moves) = (g[1] as usize, g[2] as usize);
    let len = g[4] as usize | ((g[5] as usize) << 16);
    if rects > MAX_REGIONS
        || moves > MAX_MOVES
        || rects + moves == 0
        || g[3] > REFINE
        || (moves > 0 && g[3] == REFINE)
        || (rects == 0 && len != moves * 16)
        || len
            > if moves > 0 {
                MAX_MOVE_BYTES
            } else {
                MAX_PIXELS * 4
            }
        || len < rects * RECT_HEADER + moves * 16
        || (rects > 1 && options & REGIONS == 0)
        || (moves != 0 && options & MOVES == 0)
        || (g[3] == REFINE && options & DETAIL == 0)
        || (moves == 0 && g[3] == 0 && options & REGIONS == 0)
    {
        return None;
    }
    Some(len)
}

/// Validate before exposing any part of the update to a compositor.
pub(crate) fn validate(g: &[u16; 6], data: &[u8], options: u32) -> bool {
    if declared_size(g, options) != Some(data.len()) {
        return false;
    }
    if g[0] != 0 {
        return true;
    }
    let (n, m) = (g[1] as usize, g[2] as usize);
    let max = if m > 0 {
        MAX_MOVE_BYTES / 4
    } else {
        MAX_PIXELS
    };
    let mut size = n * RECT_HEADER + m * 16;
    for chunk in data[..n * RECT_HEADER].chunks_exact(RECT_HEADER) {
        let Some(bytes) = pixel_bytes(&geometry_at(chunk), max) else {
            return false;
        };
        size += bytes;
    }
    if size != data.len() {
        return false;
    }
    for rect in data[n * RECT_HEADER..n * RECT_HEADER + m * 16].chunks_exact(16) {
        let v: [u16; 8] =
            std::array::from_fn(|i| u16::from_le_bytes([rect[2 * i], rect[2 * i + 1]]));
        for j in [0, 1] {
            let Some(src) = v[j + 2].checked_sub(v[j]) else {
                return false;
            };
            let Some(dst) = v[j + 6].checked_sub(v[j + 4]) else {
                return false;
            };
            if src == 0 || dst == 0 || src.abs_diff(dst) > 1 {
                return false;
            }
        }
    }
    true
}

fn pixel_bytes(geometry: &[u16; 6], maximum: usize) -> Option<usize> {
    let [w, h, left, top, right, bottom] = *geometry;
    let pixels = w as usize * h as usize;
    (left < right && top < bottom && (1..=maximum).contains(&pixels) && w <= 4096 && h <= 4096)
        .then(|| pixels * 4)
}

thread_local! {
    static DEFLATER: RefCell<CompressorOxide> = RefCell::new(
        CompressorOxide::new(create_comp_flags_from_zip_params(1, 0, 0))
    );
}

/// VDP1 | session | base video id | serial | w,h,x0,y0,x1,y1 | flags,padding | BGRA.
/// The four destination coordinates are normalized against the coded canvas.
pub(crate) fn encode(
    session: u64,
    base: u32,
    serial: u32,
    geometry: &[u16; 6],
    pixels: &[u8],
    limit: usize,
) -> Option<Bytes> {
    let limit = limit.min(MAX_WIRE);
    if session == 0 || !validate(geometry, pixels, u32::MAX) || limit <= HEADER {
        return None;
    }
    let mut wire = BytesMut::with_capacity((HEADER + pixels.len()).min(limit));
    wire.extend_from_slice(&MAGIC);
    wire.put_u64_le(session);
    wire.put_u32_le(base);
    wire.put_u32_le(serial);
    for &v in geometry {
        wire.put_u16_le(v);
    }
    wire.put_u32_le(0);
    if pixels.len() >= 4096 || pixels.len() + HEADER > limit {
        // Tiny patches cost less raw. For larger ones bound the compressed
        // result and require a useful size reduction before using DEFLATE.
        let max = limit.min(HEADER + pixels.len() * 7 / 8);
        let compressed = DEFLATER.with_borrow_mut(|codec| {
            codec.reset();
            let (status, used) = compress_to_output(codec, pixels, TDEFLFlush::Finish, |block| {
                if wire.len() + block.len() > max {
                    return false;
                }
                wire.extend_from_slice(block);
                true
            });
            status == TDEFLStatus::Done && used == pixels.len()
        });
        if compressed {
            wire[32] = DEFLATE;
            return Some(wire.freeze());
        }
        wire.truncate(HEADER);
    }
    if HEADER + pixels.len() > limit {
        return None;
    }
    wire.extend_from_slice(pixels);
    Some(wire.freeze())
}

pub struct DesktopPatch {
    pub base: u32,
    pub serial: u32,
    /// Shared JNI / desktop layout: 12 bytes geometry and tightly packed BGRA8.
    pub payload: Bytes,
}

fn decode_body(body: &[u8], session: u64, options: u32) -> Option<DesktopPatch> {
    if session == 0
        || !(HEADER - 4..=MAX_WIRE - 4).contains(&body.len())
        || u64::from_le_bytes(body[..8].try_into().ok()?) != session
    {
        return None;
    }
    let base = u32::from_le_bytes(body[8..12].try_into().ok()?);
    let serial = u32::from_le_bytes(body[12..16].try_into().ok()?);
    let geometry = geometry_at(&body[16..28]);
    let len = declared_size(&geometry, options)?;
    let flags = u32::from_le_bytes(body[28..32].try_into().ok()?);
    let data = &body[32..];
    if flags > u32::from(DEFLATE) || (flags == 0 && data.len() != len) {
        return None;
    }
    let mut payload = BytesMut::with_capacity(RECT_HEADER + len);
    payload.extend_from_slice(&body[16..28]);
    match flags {
        0 if data.len() == len => payload.extend_from_slice(data),
        1 => {
            payload.resize(RECT_HEADER + len, 0);
            let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
                &mut payload[RECT_HEADER..],
                std::iter::once(data),
                false,
                false,
            )
            .ok()?;
            if written != len {
                return None;
            }
        }
        _ => return None,
    }
    if !validate(&geometry, &payload[RECT_HEADER..], options) {
        return None;
    }
    Some(DesktopPatch {
        base,
        serial,
        payload: payload.freeze(),
    })
}

#[derive(Default)]
struct Latest {
    serial: Option<u32>,
    patch: Option<DesktopPatch>,
}

/// A single replaceable pending patch keeps memory and latency bounded.
/// Sequence filtering also applies after the last patch has been consumed.
#[derive(Default)]
pub struct PatchInbox {
    session: AtomicU64,
    video_base: AtomicU64,
    latest: Mutex<Latest>,
    options: std::sync::atomic::AtomicU32,
}

impl PatchInbox {
    #[cfg(test)]
    pub(crate) fn start(&self, session: u64) {
        self.start_with_flags(session, 0);
    }

    pub(crate) fn start_with_flags(&self, session: u64, flags: u32) {
        let mut guard = self.latest.lock().unwrap();
        self.video_base.store(0, Ordering::Release);
        self.options.store(flags, Ordering::Release);
        self.session.store(session, Ordering::Release);
        *guard = Latest::default();
    }

    pub(crate) async fn receive(&self, mut stream: quinn::RecvStream) {
        let session = self.session.load(Ordering::Acquire);
        if session == 0 {
            return;
        }
        let Ok(Ok(body)) =
            tokio::time::timeout(Duration::from_millis(50), stream.read_to_end(MAX_WIRE - 4)).await
        else {
            return;
        };
        self.insert(&body, session);
    }

    pub(crate) fn insert(&self, body: &[u8], session: u64) {
        let Some(patch) = decode_body(body, session, self.options.load(Ordering::Acquire)) else {
            return;
        };
        let mut latest = self.latest.lock().unwrap();
        if self.session.load(Ordering::Acquire) != session
            || latest
                .serial
                .is_some_and(|prev| !seq_gt_u32(patch.serial, prev))
        {
            return;
        }
        latest.serial = Some(patch.serial);
        latest.patch = Some(patch);
    }

    pub fn note_video_base(&self, frame_id: u32) {
        self.video_base
            .store(1 + u64::from(frame_id), Ordering::Release);
    }

    pub fn take_current(&self) -> Option<(u32, u32, Bytes)> {
        let frame = self.video_base.load(Ordering::Acquire).checked_sub(1)? as u32;
        self.take_with_serial(frame)
            .map(|(serial, data)| (frame, serial, data))
    }

    /// Only expose a patch when its exact base is already in the decoder.
    pub fn take_for(&self, base_id: u32) -> Option<Bytes> {
        self.take_with_serial(base_id).map(|(_, data)| data)
    }

    pub(crate) fn receipt(&self, base: u32, serial: u32) -> Option<Bytes> {
        let session = self.session.load(Ordering::Acquire);
        if session == 0
            || base == 0
            || serial == 0
            || self.options.load(Ordering::Acquire) & crate::performance_options::DETAIL == 0
        {
            return None;
        }
        let mut data = BytesMut::with_capacity(17);
        data.put_u8(crate::protocol::DGRAM_DESKTOP_PRESENTED);
        data.put_u64_le(session);
        data.put_u32_le(base);
        data.put_u32_le(serial);
        Some(data.freeze())
    }

    pub(crate) fn take_with_serial(&self, base_id: u32) -> Option<(u32, Bytes)> {
        if self.session.load(Ordering::Acquire) == 0 {
            return None;
        }
        let mut guard = self.latest.lock().unwrap();
        let base = guard.patch.as_ref()?.base;
        if base == base_id {
            let want_ack =
                self.options.load(Ordering::Acquire) & crate::performance_options::DETAIL != 0;
            guard
                .patch
                .take()
                .map(|p| (if want_ack { p.serial } else { 0 }, p.payload))
        } else {
            if seq_gt_u32(base_id, base) {
                guard.patch = None;
            }
            None
        }
    }
}
