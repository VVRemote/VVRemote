use std::collections::VecDeque;

use bytes::{BufMut, Bytes, BytesMut};
use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::protocol::{read_control_frame_raw, write_control_frame};

pub const VCH_MAGIC: &[u8; 4] = b"VCH1";
pub const SCAVENGER_FILE_STREAM_PRIORITY: i32 = -50;
pub const MAX_CHANNEL_NAME_LEN: usize = 128;
pub const MAX_IME_FRAME_UTF8_BYTES: usize = 4096;
pub const MAX_TOUCH_CONTACTS_PER_FRAME: usize = 32;

// Standardized VSP/1 Named Extension Channel Identifiers
pub const CHANNEL_PRESENCE: &str = "vsp.presence.v1";
pub const CHANNEL_IME: &str = "vsp.ime.v1";
pub const CHANNEL_CLIPBOARD: &str = "vsp.clipboard.v1";
pub const CHANNEL_CURSOR: &str = "vsp.cursor.v1";
pub const CHANNEL_FILE: &str = "vsp.file.v1";
pub const CHANNEL_TOUCH: &str = "vsp.touch.v1";
pub const CHANNEL_TERMINAL: &str = "vsp.terminal.v1";

pub const EXT_FRAME_IME: u8 = 0x31;
pub const EXT_FRAME_CLIPBOARD: u8 = 0x32;
pub const EXT_FRAME_CURSOR: u8 = 0x33;
pub const EXT_FRAME_FILE: u8 = 0x34;
pub const EXT_FRAME_TOUCH: u8 = 0x35;
pub const EXT_FRAME_TERMINAL: u8 = 0x36;

// Cross-repository SSOT `vsp.terminal.v1` action discriminators
pub const VSP_TERMINAL_ACTION_OPEN: u32 = 1;
pub const VSP_TERMINAL_ACTION_DATA: u32 = 2;
pub const VSP_TERMINAL_ACTION_RESIZE: u32 = 3;
pub const VSP_TERMINAL_ACTION_CLOSE: u32 = 4;
pub const VSP_TERMINAL_ACTION_ERROR: u32 = 5;

// Cross-repository SSOT `vsp.ime.v1` action discriminators (`vibe_quic_ffi.h::VSP_IME_ACTION_*`)
pub const VSP_IME_ACTION_PREEDIT_COMPOSITION: u32 = 1;
pub const VSP_IME_ACTION_COMMIT_UTF8: u32 = 2;
pub const VSP_IME_ACTION_DELETE_SURROUNDING: u32 = 3;
pub const VSP_IME_ACTION_CLEAR_COMPOSITION: u32 = 4;

// Cross-repository SSOT `vsp.touch.v1` tool_type & phase constants (`TOUCH-R5-01`)
pub const VSP_TOUCH_TOOL_FINGER: u32 = 1;
pub const VSP_TOUCH_TOOL_PEN_STYLUS: u32 = 2;
pub const VSP_TOUCH_TOOL_PEN_ERASER: u32 = 3;

pub const VSP_TOUCH_PHASE_DOWN: u32 = 1;
pub const VSP_TOUCH_PHASE_MOVE: u32 = 2;
pub const VSP_TOUCH_PHASE_UP: u32 = 3;
pub const VSP_TOUCH_PHASE_HOVER: u32 = 4;
pub const VSP_TOUCH_PHASE_CANCEL: u32 = 5;
pub const VSP_TOUCH_PHASE_BUTTON_ONLY: u32 = 6;
pub const VSP_TOUCH_PHASE_HOVER_LEAVE: u32 = 7;
pub const VSP_TOUCH_PHASE_CANCEL_ALL: u32 = 8;

// CursorShapeMessage.standard_kind constants
pub const CURSOR_KIND_ARROW: u32 = 1;
pub const CURSOR_KIND_IBEAM: u32 = 2;
pub const CURSOR_KIND_HAND: u32 = 3;
pub const CURSOR_KIND_CROSSHAIR: u32 = 4;
pub const CURSOR_KIND_RESIZE_EW: u32 = 5;
pub const CURSOR_KIND_RESIZE_NS: u32 = 6;
pub const CURSOR_KIND_RESIZE_NWSE: u32 = 7;
pub const CURSOR_KIND_RESIZE_NESW: u32 = 8;
pub const CURSOR_KIND_WAIT: u32 = 9;
pub const CURSOR_KIND_HIDDEN: u32 = 10;
pub const CURSOR_KIND_CUSTOM_RGBA: u32 = 11;

pub const ANDROID_CURSOR_SHAPE_HIDDEN: u32 = 0;
pub const ANDROID_CURSOR_SHAPE_CUSTOM_BITMAP: u32 = 100;

/// Canonical wire `CURSOR_KIND_* (1..11)` + `visible` -> Android `VibeLocalCursorOverlayView.SHAPE_*`
/// mapping, preventing `7..11` enum collisions across `RESIZE_NWSE/NESW`, `WAIT`, `HIDDEN`, and `CUSTOM_RGBA`.
#[inline]
pub const fn map_cursor_kind_to_android_overlay_shape(standard_kind: u32, visible: bool) -> u32 {
    if !visible || standard_kind == CURSOR_KIND_HIDDEN {
        return ANDROID_CURSOR_SHAPE_HIDDEN;
    }
    if standard_kind == CURSOR_KIND_CUSTOM_RGBA {
        return ANDROID_CURSOR_SHAPE_CUSTOM_BITMAP;
    }
    if standard_kind >= CURSOR_KIND_ARROW && standard_kind <= CURSOR_KIND_WAIT {
        return standard_kind;
    }
    CURSOR_KIND_ARROW
}

pub const MAX_CURSOR_LRU_ENTRIES: usize = 64;
pub const MAX_CURSOR_LRU_BYTES: usize = 4 * 1024 * 1024; // 4 MiB hard cap against animated cursor leaks

/// Advertises only extension channels with active wire codecs and server stream handlers.
pub fn default_supported_channels() -> Vec<String> {
    vec![
        CHANNEL_PRESENCE.to_string(),
        CHANNEL_IME.to_string(),
        CHANNEL_CLIPBOARD.to_string(),
        CHANNEL_CURSOR.to_string(),
        CHANNEL_FILE.to_string(),
        CHANNEL_TOUCH.to_string(),
        CHANNEL_TERMINAL.to_string(),
    ]
}

/// Safely splits a UTF-8 `&str` into non-empty chunks each `<= max_chunk_bytes.max(4)` bytes,
/// cutting strictly on valid Unicode scalar (`char`) boundaries so multi-byte CJK/Emoji are never torn.
pub fn split_utf8_codepoint_chunks(text: &str, max_chunk_bytes: usize) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let cap = max_chunk_bytes.max(4);
    if text.len() <= cap {
        return vec![text];
    }
    let mut chunks = Vec::with_capacity(text.len().div_ceil(cap));
    let mut start = 0usize;
    while start < text.len() {
        let remaining = text.len() - start;
        if remaining <= cap {
            chunks.push(&text[start..]);
            break;
        }
        let mut end = start + cap;
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = start
                + text[start..]
                    .chars()
                    .next()
                    .map_or(remaining, char::len_utf8);
        }
        chunks.push(&text[start..end]);
        start = end;
    }
    chunks
}

/// Self-describing QUIC Named Sub-Channel Open Header:
/// `[4B "VCH1"][u8 flags][u16_be name_len][utf8 channel_name]`
pub async fn write_channel_open_header<W>(
    writer: &mut W,
    channel_name: &str,
    flags: u8,
) -> Result<(), String>
where
    W: AsyncWrite + Unpin,
{
    let name_bytes = channel_name.as_bytes();
    if name_bytes.is_empty() || name_bytes.len() > MAX_CHANNEL_NAME_LEN {
        return Err(format!("invalid extension channel name '{}'", channel_name));
    }
    let mut buf = BytesMut::with_capacity(7 + name_bytes.len());
    buf.extend_from_slice(VCH_MAGIC);
    buf.put_u8(flags);
    buf.put_u16(name_bytes.len() as u16);
    buf.extend_from_slice(name_bytes);
    writer
        .write_all(&buf)
        .await
        .map_err(|e| format!("write_channel_open_header failed: {}", e))
}

/// Reads `[u8 flags][u16_be name_len][utf8 channel_name]` after `VCH_MAGIC` has already been matched,
/// enforcing `1..=MAX_CHANNEL_NAME_LEN (128)` and strict UTF-8 decoding.
pub async fn read_channel_open_header_after_magic<R>(reader: &mut R) -> Result<(String, u8), String>
where
    R: AsyncRead + Unpin,
{
    let mut meta = [0u8; 3];
    reader
        .read_exact(&mut meta)
        .await
        .map_err(|e| format!("read_channel_open_header meta failed: {}", e))?;
    let flags = meta[0];
    let name_len = u16::from_be_bytes([meta[1], meta[2]]) as usize;
    if name_len == 0 || name_len > MAX_CHANNEL_NAME_LEN {
        return Err(format!("invalid channel name length {}", name_len));
    }
    let mut name_buf = vec![0u8; name_len];
    reader
        .read_exact(&mut name_buf)
        .await
        .map_err(|e| format!("read channel name failed: {}", e))?;
    let name = String::from_utf8(name_buf)
        .map_err(|_| "extension channel name is not valid UTF-8".to_string())?;
    Ok((name, flags))
}

pub async fn read_channel_open_header<R>(reader: &mut R) -> Result<(String, u8), String>
where
    R: AsyncRead + Unpin,
{
    let mut magic = [0u8; 4];
    reader
        .read_exact(&mut magic)
        .await
        .map_err(|e| format!("read_channel_open_header failed: {}", e))?;
    if &magic != VCH_MAGIC {
        return Err("invalid VCH1 magic on extension stream".to_string());
    }
    read_channel_open_header_after_magic(reader).await
}

/// Unified persistent QUIC unidirectional extension stream wrapper (`ARCH-R2-02`) eliminating
/// repeated lazy-open / reconnect boilerplate across `ime`, `touch`, `clipboard`, `file`, and `cursor`.
pub struct PersistentUniChannel {
    channel_name: &'static str,
    frame_type: u8,
    priority: i32,
    pub(crate) stream: tokio::sync::Mutex<Option<quinn::SendStream>>,
}

impl PersistentUniChannel {
    pub fn new(channel_name: &'static str, frame_type: u8) -> Self {
        Self::new_with_priority(channel_name, frame_type, 0)
    }

    pub fn new_with_priority(channel_name: &'static str, frame_type: u8, priority: i32) -> Self {
        Self {
            channel_name,
            frame_type,
            priority,
            stream: tokio::sync::Mutex::new(None),
        }
    }

    pub fn with_preopened(
        channel_name: &'static str,
        frame_type: u8,
        preopened: Option<quinn::SendStream>,
    ) -> Self {
        Self {
            channel_name,
            frame_type,
            priority: 0,
            stream: tokio::sync::Mutex::new(preopened),
        }
    }

    pub async fn set_stream(&self, stream: Option<quinn::SendStream>) {
        *self.stream.lock().await = stream;
    }

    pub async fn is_open(&self) -> bool {
        self.stream.lock().await.is_some()
    }

    pub async fn send<M: Message>(&self, conn: &quinn::Connection, msg: &M) -> Result<(), String> {
        let mut guard = self.stream.lock().await;
        if let Some(ref mut uni) = *guard
            && send_extension_message(uni, self.frame_type, msg)
                .await
                .is_ok()
        {
            return Ok(());
        }
        let mut uni = conn.open_uni().await.map_err(|e| e.to_string())?;
        let _ = uni.set_priority(self.priority);
        write_channel_open_header(&mut uni, self.channel_name, 0).await?;
        send_extension_message(&mut uni, self.frame_type, msg).await?;
        *guard = Some(uni);
        Ok(())
    }
}

/// `vsp.ime.v1`: Native Mobile/Desktop UTF-8 IME Preedit & Commit Message.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct ImeTextMessage {
    #[prost(uint32, tag = "1")]
    pub action: u32,
    #[prost(string, tag = "2")]
    pub text_utf8: String,
    #[prost(int32, tag = "3")]
    pub cursor_char_offset: i32,
    #[prost(uint32, tag = "4")]
    pub delete_before_chars: u32,
    #[prost(uint32, tag = "5")]
    pub track_id: u32,
}

/// `vsp.touch.v1`: Single Touch Finger or Active Stylus/Pen Contact Descriptor.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct TouchPenContact {
    #[prost(uint32, tag = "1")]
    pub pointer_id: u32,
    #[prost(uint32, tag = "2")]
    pub tool_type: u32,
    #[prost(uint32, tag = "3")]
    pub phase: u32,
    #[prost(float, tag = "4")]
    pub norm_x: f32,
    #[prost(float, tag = "5")]
    pub norm_y: f32,
    #[prost(float, tag = "6")]
    pub pressure: f32,
    #[prost(sint32, tag = "7")]
    pub tilt_x_deg: i32,
    #[prost(sint32, tag = "8")]
    pub tilt_y_deg: i32,
    #[prost(uint32, tag = "9")]
    pub twist_deg: u32,
    #[prost(uint32, tag = "10")]
    pub barrel_buttons: u32,
    #[serde(default)]
    #[prost(float, tag = "11")]
    pub contact_major_norm: f32,
    #[serde(default)]
    #[prost(float, tag = "12")]
    pub contact_minor_norm: f32,
    #[serde(default)]
    #[prost(float, tag = "13")]
    pub tilt_x_f32: f32,
    #[serde(default)]
    #[prost(float, tag = "14")]
    pub tilt_y_f32: f32,
}

/// `vsp.touch.v1`: Atomic Multi-Touch & Tilt/Pressure Pen Contact Frame.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct TouchPenContactFrame {
    #[prost(uint32, tag = "1")]
    pub track_id: u32,
    #[prost(uint32, tag = "2")]
    pub frame_seq: u32,
    #[prost(uint64, tag = "3")]
    pub client_ts_us: u64,
    #[prost(message, repeated, tag = "4")]
    pub contacts: Vec<TouchPenContact>,
}

impl TouchPenContactFrame {
    pub fn validate(&self) -> Result<(), String> {
        if self.contacts.is_empty() || self.contacts.len() > MAX_TOUCH_CONTACTS_PER_FRAME {
            return Err(format!(
                "TouchPenContactFrame contacts count {} out of 1..={}",
                self.contacts.len(),
                MAX_TOUCH_CONTACTS_PER_FRAME
            ));
        }
        for c in &self.contacts {
            if !(VSP_TOUCH_TOOL_FINGER..=VSP_TOUCH_TOOL_PEN_ERASER).contains(&c.tool_type)
                || !(VSP_TOUCH_PHASE_DOWN..=VSP_TOUCH_PHASE_CANCEL_ALL).contains(&c.phase)
            {
                return Err(format!(
                    "TouchPenContact tool_type={} or phase={} out of SSOT range",
                    c.tool_type, c.phase
                ));
            }
            if !c.norm_x.is_finite()
                || !c.norm_y.is_finite()
                || !c.pressure.is_finite()
                || !c.contact_major_norm.is_finite()
                || !c.contact_minor_norm.is_finite()
                || !c.tilt_x_f32.is_finite()
                || !c.tilt_y_f32.is_finite()
            {
                return Err("TouchPenContact coordinates/pressure/tilt must be finite".to_string());
            }
        }
        Ok(())
    }

    pub fn encode_bytes(&self) -> Result<Bytes, String> {
        self.validate()?;
        let mut buf = BytesMut::with_capacity(self.encoded_len());
        self.encode(&mut buf).map_err(|e| e.to_string())?;
        Ok(buf.freeze())
    }

    pub fn decode_bytes(raw: Bytes) -> Result<Self, String> {
        let frame = Self::decode(raw).map_err(|e| e.to_string())?;
        frame.validate()?;
        Ok(frame)
    }
}

/// `vsp.clipboard.v1`: MIME-Typed Structured & Chunked Clipboard Sync.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct ClipboardMessage {
    #[prost(uint64, tag = "1")]
    pub sequence: u64,
    #[prost(uint32, tag = "2")]
    pub action: u32,
    #[prost(string, tag = "3")]
    pub mime_type: String,
    #[prost(uint64, tag = "4")]
    pub total_bytes: u64,
    #[prost(bytes = "vec", tag = "5")]
    pub sha256: Vec<u8>,
    #[prost(uint64, tag = "6")]
    pub chunk_offset: u64,
    #[prost(bytes = "vec", tag = "7")]
    pub data: Vec<u8>,
}

/// `vsp.cursor.v1`: Decoupled Host Cursor Shape Cache & Hotspot Update.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct CursorShapeMessage {
    #[prost(uint64, tag = "1")]
    pub shape_hash: u64,
    #[prost(uint32, tag = "2")]
    pub standard_kind: u32,
    #[prost(bool, tag = "3")]
    pub visible: bool,
    #[prost(uint32, tag = "4")]
    pub width: u32,
    #[prost(uint32, tag = "5")]
    pub height: u32,
    #[prost(int32, tag = "6")]
    pub hotspot_x: i32,
    #[prost(int32, tag = "7")]
    pub hotspot_y: i32,
    #[prost(bytes = "vec", tag = "8")]
    pub pixels_rgba: Vec<u8>,
    #[prost(uint32, tag = "9")]
    pub track_id: u32,
    /// Normalized video coordinates (x in low 16 bits, y in high 16). Omitted for shape-only events.
    #[prost(fixed32, optional, tag = "10")]
    pub position: Option<u32>,
}

/// Unified 64-slot / 4 MiB byte-bounded Cursor Shape LRU Tracker (`ARCH-R2-02`, consolidating
/// `CursorShapeLruTracker` & `CursorLruByteTracker` into a single implementation).
#[derive(Debug, Clone)]
pub struct CursorShapeLruTracker {
    entries: VecDeque<(u64, usize)>,
    used_bytes: usize,
    max_bytes: usize,
}

impl Default for CursorShapeLruTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CursorShapeLruTracker {
    pub fn new() -> Self {
        Self::with_max_bytes(MAX_CURSOR_LRU_BYTES)
    }

    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(MAX_CURSOR_LRU_ENTRIES),
            used_bytes: 0,
            max_bytes: max_bytes.max(1024),
        }
    }

    #[inline]
    pub const fn raw_rgba_bytes(width: u32, height: u32) -> usize {
        (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.used_bytes = 0;
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn total_bytes(&self) -> usize {
        self.used_bytes
    }

    #[inline]
    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    fn record_cost(&mut self, shape_hash: u64, byte_cost: usize) -> Option<(bool, Vec<u64>)> {
        if shape_hash == 0 || byte_cost == 0 || byte_cost > self.max_bytes {
            return None;
        }
        if let Some(pos) = self.entries.iter().position(|(h, _)| *h == shape_hash) {
            let item = self.entries.remove(pos).unwrap();
            self.entries.push_back(item);
            return Some((true, Vec::new()));
        }
        let mut evicted = Vec::new();
        while self.entries.len() >= MAX_CURSOR_LRU_ENTRIES
            || (self.used_bytes + byte_cost > self.max_bytes && !self.entries.is_empty())
        {
            if let Some((ev_hash, evicted_bytes)) = self.entries.pop_front() {
                self.used_bytes = self.used_bytes.saturating_sub(evicted_bytes);
                evicted.push(ev_hash);
            }
        }
        self.entries.push_back((shape_hash, byte_cost));
        self.used_bytes += byte_cost;
        Some((false, evicted))
    }

    pub fn record_cursor(&mut self, shape_hash: u64, width: u32, height: u32) -> (bool, Vec<u64>) {
        let raw_bytes = Self::raw_rgba_bytes(width, height);
        self.record_cost(shape_hash, raw_bytes)
            .unwrap_or((false, Vec::new()))
    }

    pub fn deduplicate_outgoing(&mut self, mut msg: CursorShapeMessage) -> CursorShapeMessage {
        if msg.shape_hash == 0 || msg.pixels_rgba.is_empty() {
            return msg;
        }
        let byte_cost = msg.pixels_rgba.len().max(64);
        if let Some((true, _)) = self.record_cost(msg.shape_hash, byte_cost) {
            msg.pixels_rgba.clear();
        }
        msg
    }
}

/// `vsp.file.v1`: Flow-Controlled Chunked File Drag-and-Drop / Transfer Channel.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct FileTransferMessage {
    #[prost(uint64, tag = "1")]
    pub transfer_id: u64,
    #[prost(uint32, tag = "2")]
    pub action: u32,
    #[prost(string, tag = "3")]
    pub file_name: String,
    #[prost(uint64, tag = "4")]
    pub total_bytes: u64,
    #[prost(uint64, tag = "5")]
    pub chunk_offset: u64,
    #[prost(bytes = "vec", tag = "6")]
    pub sha256: Vec<u8>,
    #[prost(bytes = "vec", tag = "7")]
    pub chunk_bytes: Vec<u8>,
}

/// `vsp.terminal.v1`: Interactive Remote PTY / ConPTY Shell Channel Message.
#[derive(Clone, PartialEq, Message, Serialize, Deserialize)]
pub struct TerminalMessage {
    #[prost(uint32, tag = "1")]
    pub action: u32,
    #[prost(uint32, tag = "2")]
    pub cols: u32,
    #[prost(uint32, tag = "3")]
    pub rows: u32,
    #[prost(bytes = "vec", tag = "4")]
    pub data: Vec<u8>,
    #[prost(int32, tag = "5")]
    pub exit_code: i32,
}

pub async fn send_extension_message<W, M>(
    writer: &mut W,
    frame_type: u8,
    msg: &M,
) -> Result<(), String>
where
    W: AsyncWrite + Unpin,
    M: Message,
{
    write_control_frame(writer, frame_type, msg).await
}

pub async fn recv_extension_message_raw<R>(reader: &mut R) -> Result<(u8, Bytes), String>
where
    R: AsyncRead + Unpin,
{
    read_control_frame_raw(reader).await
}
