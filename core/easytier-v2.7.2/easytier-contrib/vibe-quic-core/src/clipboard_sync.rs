//! Paired, event-driven MIME-typed clipboard on the VSP clipboard channel.
//! One bidirectional stream carries a read or acknowledged write (chunked at 64 KiB
//! for binary PNG payloads up to 8 MiB, single-chunk for backward-compatible UTF-8
//! text up to 256 KiB). A second, long-lived stream delivers changes only to a
//! subscribed live controller.
use std::net::SocketAddr;
use std::sync::{Arc, RwLock, atomic::Ordering};
use std::time::Duration;

use prost::Message;
use quinn::{Connection, RecvStream, SendStream, VarInt};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::time::timeout;

use crate::channels::{
    CHANNEL_CLIPBOARD, ClipboardMessage, EXT_FRAME_CLIPBOARD, read_channel_open_header,
    recv_extension_message_raw, send_extension_message, write_channel_open_header,
};
use crate::client::VibeQuicClient;
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::{DeviceGrant, VibeIdentity};
use crate::protocol::{ALPN_VIBE_CLIPBOARD, PERM_CLIPBOARD};
use crate::server::{ServerClient, VibeServerState};

pub const MAX_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_IMAGE_PNG_BYTES: usize = 8 * 1024 * 1024;
pub const CLIPBOARD_CHUNK_BYTES: usize = 64 * 1024;
pub const MIME_TEXT_UTF8: &str = "text/plain;charset=utf-8";
pub const MIME_IMAGE_PNG: &str = "image/png";

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const PAYLOAD: u32 = 1;
const READ: u32 = 2;
const SUBSCRIBE: u32 = 3;
const OK: u32 = 4;
const DECLINED: u32 = 5;
const CHUNK_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_FRAME_BYTES: usize = MAX_TEXT_BYTES + 256;
const UNAVAILABLE: &str = "clipboard unavailable or permission not granted";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardPayload {
    pub mime_type: String,
    pub data: Vec<u8>,
}

impl ClipboardPayload {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            mime_type: MIME_TEXT_UTF8.to_string(),
            data: text.into().into_bytes(),
        }
    }

    pub fn png(data: Vec<u8>) -> Self {
        Self {
            mime_type: MIME_IMAGE_PNG.to_string(),
            data,
        }
    }

    pub fn is_text(&self) -> bool {
        self.mime_type == MIME_TEXT_UTF8
    }

    pub fn is_png(&self) -> bool {
        self.mime_type == MIME_IMAGE_PNG
    }

    pub fn as_text(&self) -> Option<&str> {
        if !self.is_text() {
            return None;
        }
        std::str::from_utf8(&self.data).ok()
    }

    pub fn validate(&self) -> Result<()> {
        match self.mime_type.as_str() {
            MIME_TEXT_UTF8 => {
                let text =
                    std::str::from_utf8(&self.data).map_err(|_| "invalid clipboard text")?;
                if !valid_text(text) {
                    return Err("unsupported clipboard text".into());
                }
                Ok(())
            }
            MIME_IMAGE_PNG => {
                if !valid_png(&self.data) {
                    return Err("unsupported clipboard png".into());
                }
                Ok(())
            }
            _ => Err("unsupported clipboard mime type".into()),
        }
    }
}

pub fn valid_text(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT_BYTES && !text.contains('\0')
}

pub fn valid_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_MAGIC.len()
        && bytes.len() <= MAX_IMAGE_PNG_BYTES
        && bytes.starts_with(PNG_MAGIC)
}

fn max_bytes_for_mime(mime_type: &str) -> Result<usize> {
    match mime_type {
        MIME_TEXT_UTF8 => Ok(MAX_TEXT_BYTES),
        MIME_IMAGE_PNG => Ok(MAX_IMAGE_PNG_BYTES),
        _ => Err("unsupported clipboard mime type".into()),
    }
}

fn control(action: u32) -> ClipboardMessage {
    ClipboardMessage {
        action,
        ..Default::default()
    }
}

pub(crate) fn encode_payload_chunks(
    payload: &ClipboardPayload,
    sequence: u64,
) -> Result<Vec<ClipboardMessage>> {
    payload.validate()?;
    let sha256 = Sha256::digest(&payload.data).to_vec();
    let total_bytes = payload.data.len() as u64;
    // Keep UTF-8 text single-chunk for backward compatibility with older peers
    // that only decode single-chunk text/plain;charset=utf-8 frames.
    if payload.is_text() {
        return Ok(vec![ClipboardMessage {
            sequence,
            action: PAYLOAD,
            mime_type: payload.mime_type.clone(),
            total_bytes,
            sha256,
            chunk_offset: 0,
            data: payload.data.clone(),
        }]);
    }
    let mut chunks = Vec::with_capacity(payload.data.len().div_ceil(CLIPBOARD_CHUNK_BYTES));
    for (index, slice) in payload.data.chunks(CLIPBOARD_CHUNK_BYTES).enumerate() {
        chunks.push(ClipboardMessage {
            sequence,
            action: PAYLOAD,
            mime_type: payload.mime_type.clone(),
            total_bytes,
            sha256: sha256.clone(),
            chunk_offset: (index * CLIPBOARD_CHUNK_BYTES) as u64,
            data: slice.to_vec(),
        });
    }
    Ok(chunks)
}

async fn receive(recv: &mut RecvStream) -> Result<ClipboardMessage> {
    let (ty, bytes) = recv_extension_message_raw(recv).await?;
    if ty != EXT_FRAME_CLIPBOARD || bytes.len() > MAX_FRAME_BYTES {
        return Err("invalid clipboard message".into());
    }
    ClipboardMessage::decode(bytes).map_err(|_| "invalid clipboard message".into())
}

async fn send(tx: &mut SendStream, msg: &ClipboardMessage) -> Result<()> {
    send_extension_message(tx, EXT_FRAME_CLIPBOARD, msg).await
}

async fn send_payload(
    tx: &mut SendStream,
    payload: &ClipboardPayload,
    sequence: u64,
    permitted: impl Fn() -> bool,
) -> Result<()> {
    let chunks = encode_payload_chunks(payload, sequence)?;
    for chunk in &chunks {
        if !permitted() {
            return Err(UNAVAILABLE.into());
        }
        timeout(CHUNK_TIMEOUT, send(tx, chunk))
            .await
            .map_err(|_| "clipboard request timed out".to_string())??;
    }
    Ok(())
}

async fn receive_payload_from_first(
    rx: &mut RecvStream,
    first: ClipboardMessage,
    permitted: impl Fn() -> bool,
) -> Result<ClipboardPayload> {
    if first.action != PAYLOAD || first.chunk_offset != 0 || first.sha256.len() != 32 {
        return Err("invalid clipboard frame".into());
    }
    let max_bytes = max_bytes_for_mime(&first.mime_type)?;
    if first.total_bytes == 0
        || first.total_bytes > max_bytes as u64
        || first.data.is_empty()
        || first.data.len() as u64 > first.total_bytes
    {
        return Err("invalid clipboard frame".into());
    }
    let expected_seq = first.sequence;
    let expected_mime = first.mime_type;
    let expected_total = first.total_bytes;
    let expected_sha256 = first.sha256;

    let mut data = Vec::with_capacity(expected_total as usize);
    data.extend_from_slice(&first.data);

    while (data.len() as u64) < expected_total {
        if !permitted() {
            return Err(UNAVAILABLE.into());
        }
        let chunk = timeout(CHUNK_TIMEOUT, receive(rx))
            .await
            .map_err(|_| "clipboard request timed out".to_string())??;
        let expected_offset = data.len() as u64;
        if chunk.action != PAYLOAD
            || chunk.sequence != expected_seq
            || chunk.mime_type != expected_mime
            || chunk.total_bytes != expected_total
            || chunk.sha256 != expected_sha256
            || chunk.chunk_offset != expected_offset
            || chunk.data.is_empty()
            || expected_offset
                .checked_add(chunk.data.len() as u64)
                .is_none_or(|next| next > expected_total)
        {
            return Err("invalid clipboard chunk".into());
        }
        data.extend_from_slice(&chunk.data);
    }

    if data.len() as u64 != expected_total
        || Sha256::digest(&data).as_slice() != expected_sha256.as_slice()
    {
        return Err("clipboard sha256 mismatch".into());
    }
    let payload = ClipboardPayload {
        mime_type: expected_mime,
        data,
    };
    payload.validate()?;
    Ok(payload)
}

async fn receive_payload_cancellable(
    rx: &mut RecvStream,
    first: ClipboardMessage,
    stop: &mut watch::Receiver<u64>,
    conn: &Connection,
) -> Result<ClipboardPayload> {
    if first.action != PAYLOAD || first.chunk_offset != 0 || first.sha256.len() != 32 {
        return Err("invalid clipboard frame".into());
    }
    let max_bytes = max_bytes_for_mime(&first.mime_type)?;
    if first.total_bytes == 0
        || first.total_bytes > max_bytes as u64
        || first.data.is_empty()
        || first.data.len() as u64 > first.total_bytes
    {
        return Err("invalid clipboard frame".into());
    }
    let expected_seq = first.sequence;
    let expected_mime = first.mime_type;
    let expected_total = first.total_bytes;
    let expected_sha256 = first.sha256;

    let mut data = Vec::with_capacity(expected_total as usize);
    data.extend_from_slice(&first.data);

    while (data.len() as u64) < expected_total {
        let chunk = tokio::select! {
            biased;
            _ = stop.changed() => return Err(UNAVAILABLE.into()),
            _ = conn.closed() => return Err(UNAVAILABLE.into()),
            res = timeout(CHUNK_TIMEOUT, receive(rx)) => {
                res.map_err(|_| "clipboard request timed out".to_string())??
            }
        };
        let expected_offset = data.len() as u64;
        if chunk.action != PAYLOAD
            || chunk.sequence != expected_seq
            || chunk.mime_type != expected_mime
            || chunk.total_bytes != expected_total
            || chunk.sha256 != expected_sha256
            || chunk.chunk_offset != expected_offset
            || chunk.data.is_empty()
            || expected_offset
                .checked_add(chunk.data.len() as u64)
                .is_none_or(|next| next > expected_total)
        {
            return Err("invalid clipboard chunk".into());
        }
        data.extend_from_slice(&chunk.data);
    }

    if data.len() as u64 != expected_total
        || Sha256::digest(&data).as_slice() != expected_sha256.as_slice()
    {
        return Err("clipboard sha256 mismatch".into());
    }
    let payload = ClipboardPayload {
        mime_type: expected_mime,
        data,
    };
    payload.validate()?;
    Ok(payload)
}

pub trait ClipboardIo: Send + Sync {
    fn read(&self, _automatic: bool) -> Option<String> {
        None
    }
    fn write(&self, _text: &str) -> bool {
        false
    }
    fn read_payload(&self, automatic: bool) -> Option<ClipboardPayload> {
        self.read(automatic).map(ClipboardPayload::text)
    }
    fn write_payload(&self, payload: &ClipboardPayload) -> bool {
        payload.as_text().is_some_and(|text| self.write(text))
    }
}

#[derive(Default)]
pub(crate) struct HostClipboard(RwLock<Option<Arc<dyn ClipboardIo>>>);

impl HostClipboard {
    fn get(&self) -> Option<Arc<dyn ClipboardIo>> {
        self.0.read().ok()?.clone()
    }
}

impl crate::server::VibeQuicServer {
    pub fn set_clipboard_io(&self, io: Option<Arc<dyn ClipboardIo>>) {
        if let Ok(mut target) = self.state.clipboard_io.0.write() {
            *target = io;
        }
    }

    /// Called by the OS change listener. Never read the clipboard on connect,
    /// or while nobody with a current grant has enabled synchronization.
    pub fn clipboard_changed(&self) -> bool {
        let Some(client) = self.state.streaming_client() else {
            return false;
        };
        if client.clipboard_events.receiver_count() == 0
            || client.permissions(&self.state) & PERM_CLIPBOARD == 0
        {
            return false;
        }
        let session = client.media_session_id.load(Ordering::Acquire);
        let Some(payload) = self
            .state
            .clipboard_io
            .get()
            .and_then(|io| io.read_payload(true))
        else {
            return false;
        };
        if !owns(&self.state, &client, session) || payload.validate().is_err() {
            return false;
        }
        client.clipboard_events.send(Arc::new(payload)).is_ok()
    }
}

fn owns(state: &VibeServerState, client: &Arc<ServerClient>, session: u64) -> bool {
    session != 0
        && client.media_session_id.load(Ordering::Acquire) == session
        && client.permissions(state) & PERM_CLIPBOARD != 0
        && state
            .streaming_client()
            .is_some_and(|current| Arc::ptr_eq(&current, client))
}

async fn handle_request(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    state: Arc<VibeServerState>,
    req: ClipboardMessage,
    permitted: Arc<dyn Fn(&VibeServerState) -> bool + Send + Sync>,
) -> Result<()> {
    match req.action {
        READ => {
            let state_read = state.clone();
            let permitted_read = permitted.clone();
            let payload = tokio::task::spawn_blocking(move || {
                let io = state_read.clipboard_io.get()?;
                if !permitted_read(&state_read) {
                    return None;
                }
                let payload = io.read_payload(false)?;
                if !permitted_read(&state_read) || payload.validate().is_err() {
                    return None;
                }
                Some(payload)
            })
            .await
            .ok()
            .flatten();
            let Some(payload) = payload else {
                return timeout(CHUNK_TIMEOUT, send(tx, &control(DECLINED)))
                    .await
                    .map_err(|_| UNAVAILABLE)?;
            };
            send_payload(tx, &payload, 1, || permitted(&state)).await
        }
        PAYLOAD => {
            let payload = match receive_payload_from_first(rx, req, || permitted(&state)).await {
                Ok(payload) => payload,
                Err(_) => {
                    return timeout(CHUNK_TIMEOUT, send(tx, &control(DECLINED)))
                        .await
                        .map_err(|_| UNAVAILABLE)?;
                }
            };
            let state_write = state.clone();
            let permitted_write = permitted.clone();
            let written = tokio::task::spawn_blocking(move || {
                let Some(io) = state_write.clipboard_io.get() else {
                    return false;
                };
                permitted_write(&state_write) && io.write_payload(&payload)
            })
            .await
            .unwrap_or(false);
            let ack = if written { OK } else { DECLINED };
            timeout(CHUNK_TIMEOUT, send(tx, &control(ack)))
                .await
                .map_err(|_| UNAVAILABLE)?
        }
        _ => timeout(CHUNK_TIMEOUT, send(tx, &control(DECLINED)))
            .await
            .map_err(|_| UNAVAILABLE)?,
    }
}

pub(crate) async fn serve_live(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    conn: &Connection,
    state: Arc<VibeServerState>,
) -> Result<()> {
    let req = timeout(CHUNK_TIMEOUT, receive(rx))
        .await
        .map_err(|_| UNAVAILABLE)??;
    let Some(client) = state
        .streaming_client()
        .filter(|c| c.conn.stable_id() == conn.stable_id())
    else {
        return send(tx, &control(DECLINED)).await;
    };
    let session = client.media_session_id.load(Ordering::Acquire);
    if !owns(&state, &client, session) || state.clipboard_io.get().is_none() {
        return send(tx, &control(DECLINED)).await;
    }
    if req.action != SUBSCRIBE {
        let client_check = client.clone();
        let permitted: Arc<dyn Fn(&VibeServerState) -> bool + Send + Sync> =
            Arc::new(move |s| owns(s, &client_check, session));
        return handle_request(tx, rx, state, req, permitted).await;
    }
    let mut changes = client.clipboard_events.subscribe();
    timeout(CHUNK_TIMEOUT, send(tx, &control(OK)))
        .await
        .map_err(|_| UNAVAILABLE)??;
    let mut sequence: u64 = 0;
    loop {
        tokio::select! {
            biased;
            _ = conn.closed() => break,
            _ = tx.stopped() => break,
            event = changes.recv() => match event {
                Ok(payload) if owns(&state, &client, session) => {
                    sequence = sequence.wrapping_add(1);
                    send_payload(tx, &payload, sequence, || owns(&state, &client, session)).await?;
                },
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                _ => break,
            }
        }
    }
    Ok(())
}

/// A workbench copy or paste is not a media launch. Never evict an active
/// controller, and never allow automatic subscriptions on this ALPN.
pub(crate) async fn serve_once(
    conn: &Connection,
    state: Arc<VibeServerState>,
    peer: [u8; 32],
    grant: DeviceGrant,
) -> Result<()> {
    if grant.permissions_mask & PERM_CLIPBOARD == 0 {
        return Err(UNAVAILABLE.into());
    }
    let (mut tx, mut rx) = timeout(CHUNK_TIMEOUT, conn.accept_bi())
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
    let (channel, _) = timeout(CHUNK_TIMEOUT, read_channel_open_header(&mut rx))
        .await
        .map_err(|_| UNAVAILABLE)??;
    if channel != CHANNEL_CLIPBOARD {
        return Err(UNAVAILABLE.into());
    }
    let request = timeout(CHUNK_TIMEOUT, receive(&mut rx))
        .await
        .map_err(|_| UNAVAILABLE)??;
    let permitted: Arc<dyn Fn(&VibeServerState) -> bool + Send + Sync> = Arc::new(move |s| {
        s.authorized_ed25519
            .get(&peer)
            .is_some_and(|current| current.permissions_mask & PERM_CLIPBOARD != 0)
    });
    handle_request(&mut tx, &mut rx, state, request, permitted).await?;
    let _ = tx.finish();
    let _ = timeout(CHUNK_TIMEOUT, tx.stopped()).await;
    Ok(())
}

async fn exchange_write_payload(conn: &Connection, payload: &ClipboardPayload) -> Result<()> {
    payload.validate()?;
    let (mut tx, mut rx) = timeout(CHUNK_TIMEOUT, conn.open_bi())
        .await
        .map_err(|_| "clipboard request timed out".to_string())?
        .map_err(|_| UNAVAILABLE)?;
    timeout(CHUNK_TIMEOUT, write_channel_open_header(&mut tx, CHANNEL_CLIPBOARD, 0))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    send_payload(&mut tx, payload, 1, || true).await?;
    let _ = tx.finish();
    let response = timeout(CHUNK_TIMEOUT, receive(&mut rx))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    if response.action != OK {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

async fn exchange_read_payload(conn: &Connection) -> Result<ClipboardPayload> {
    let (mut tx, mut rx) = timeout(CHUNK_TIMEOUT, conn.open_bi())
        .await
        .map_err(|_| "clipboard request timed out".to_string())?
        .map_err(|_| UNAVAILABLE)?;
    timeout(CHUNK_TIMEOUT, write_channel_open_header(&mut tx, CHANNEL_CLIPBOARD, 0))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    timeout(CHUNK_TIMEOUT, send(&mut tx, &control(READ)))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    let _ = tx.finish();
    let first = timeout(CHUNK_TIMEOUT, receive(&mut rx))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    if first.action != PAYLOAD {
        return Err(UNAVAILABLE.into());
    }
    receive_payload_from_first(&mut rx, first, || true).await
}

async fn exchange_subscribe(conn: &Connection) -> Result<RecvStream> {
    let (mut tx, mut rx) = timeout(CHUNK_TIMEOUT, conn.open_bi())
        .await
        .map_err(|_| "clipboard request timed out".to_string())?
        .map_err(|_| UNAVAILABLE)?;
    timeout(CHUNK_TIMEOUT, write_channel_open_header(&mut tx, CHANNEL_CLIPBOARD, 0))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    timeout(CHUNK_TIMEOUT, send(&mut tx, &control(SUBSCRIBE)))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    let _ = tx.finish();
    let response = timeout(CHUNK_TIMEOUT, receive(&mut rx))
        .await
        .map_err(|_| "clipboard request timed out".to_string())??;
    if response.action != OK {
        return Err(UNAVAILABLE.into());
    }
    Ok(rx)
}

fn payload_into_text(payload: ClipboardPayload) -> Result<String> {
    if !payload.is_text() {
        return Err("unsupported clipboard text".into());
    }
    String::from_utf8(payload.data).map_err(|_| "invalid clipboard text".into())
}

/// Cancellation interrupts a blocked receiver without timer wakeups. Holding
/// the stream across reads also preserves message ordering and QUIC flow control.
pub(crate) struct ClipboardFeed {
    epoch: watch::Sender<u64>,
    stream: Mutex<Option<(u64, RecvStream)>>,
}

impl Default for ClipboardFeed {
    fn default() -> Self {
        Self {
            epoch: watch::channel(0).0,
            stream: Mutex::new(None),
        }
    }
}

/// A lost acknowledgement must not trigger a second write via a different route.
pub(crate) enum ClipboardFailure {
    Connect(String),
    Request(String),
}

impl VibeQuicClient {
    pub async fn write_clipboard_payload(&self, payload: &ClipboardPayload) -> Result<()> {
        exchange_write_payload(&self.connection, payload).await
    }

    pub async fn read_clipboard_payload(&self) -> Result<ClipboardPayload> {
        exchange_read_payload(&self.connection).await
    }

    pub async fn write_clipboard_text(&self, text: &str) -> Result<()> {
        self.write_clipboard_payload(&ClipboardPayload::text(text))
            .await
    }

    pub async fn read_clipboard_text(&self) -> Result<String> {
        payload_into_text(self.read_clipboard_payload().await?)
    }

    pub fn stop_clipboard_feed(&self) {
        self.clipboard_feed
            .epoch
            .send_modify(|v| *v = v.wrapping_add(1));
        if let Ok(mut slot) = self.clipboard_feed.stream.try_lock() {
            slot.take();
        }
    }

    pub async fn start_clipboard_feed(&self) -> Result<()> {
        self.stop_clipboard_feed();
        let epoch = *self.clipboard_feed.epoch.borrow();
        let rx = exchange_subscribe(&self.connection).await?;
        let mut slot = self.clipboard_feed.stream.lock().await;
        if epoch != *self.clipboard_feed.epoch.borrow() {
            return Err(UNAVAILABLE.into());
        }
        *slot = Some((epoch, rx));
        Ok(())
    }

    pub async fn next_clipboard_payload(&self) -> Result<ClipboardPayload> {
        let mut stop = self.clipboard_feed.epoch.subscribe();
        let mut slot = self.clipboard_feed.stream.lock().await;
        let Some((epoch, rx)) = slot.as_mut() else {
            return Err(UNAVAILABLE.into());
        };
        if *epoch != *stop.borrow_and_update() {
            slot.take();
            return Err(UNAVAILABLE.into());
        }
        let first = tokio::select! {
            biased;
            _ = stop.changed() => Err(UNAVAILABLE.into()),
            _ = self.connection.closed() => Err(UNAVAILABLE.into()),
            event = receive(rx) => event,
        };
        let result = match first {
            Ok(msg) => receive_payload_cancellable(rx, msg, &mut stop, &self.connection).await,
            Err(err) => Err(err),
        };
        if result.is_err() {
            slot.take();
        }
        result
    }

    pub async fn next_clipboard_text(&self) -> Result<String> {
        payload_into_text(self.next_clipboard_payload().await?)
    }

    pub async fn transfer_clipboard_payload_once(
        address: SocketAddr,
        id: &VibeIdentity,
        peer: [u8; 32],
        route: ControllerRoute,
        write: Option<&ClipboardPayload>,
    ) -> Result<Option<ClipboardPayload>> {
        Self::transfer_clipboard_payload_checked(address, id, peer, route, write)
            .await
            .map_err(|e| match e {
                ClipboardFailure::Connect(s) | ClipboardFailure::Request(s) => s,
            })
    }

    pub(crate) async fn transfer_clipboard_payload_checked(
        address: SocketAddr,
        id: &VibeIdentity,
        peer: [u8; 32],
        route: ControllerRoute,
        write: Option<&ClipboardPayload>,
    ) -> std::result::Result<Option<ClipboardPayload>, ClipboardFailure> {
        if let Some(payload) = write {
            payload.validate().map_err(ClipboardFailure::Request)?;
        }
        let bind = if address.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = crate::transport::VibeHybridUdpSocket::bind_hybrid(bind.parse().unwrap(), 2)
            .map_err(|e| ClipboardFailure::Connect(e.to_string()))?;
        socket.set_client_canonical_remote(Some(address));
        let (_endpoint, conn, _, _) = Self::pinned_transport(
            socket,
            address,
            id,
            peer,
            crate::congestion::KeepAliveTier::ForegroundPresence,
            route,
            ALPN_VIBE_CLIPBOARD,
        )
        .await
        .map_err(|e| {
            if e.contains("(-403)") || e.contains("(-409)") {
                ClipboardFailure::Request(e)
            } else {
                ClipboardFailure::Connect(e)
            }
        })?;
        let result = match write {
            Some(payload) => exchange_write_payload(&conn, payload).await.map(|()| None),
            None => exchange_read_payload(&conn).await.map(Some),
        };
        conn.close(VarInt::from_u32(0), b"clipboard-finished");
        result.map_err(ClipboardFailure::Request)
    }

    pub async fn transfer_clipboard_once(
        address: SocketAddr,
        id: &VibeIdentity,
        peer: [u8; 32],
        route: ControllerRoute,
        write: Option<&str>,
    ) -> Result<Option<String>> {
        Self::transfer_clipboard_checked(address, id, peer, route, write)
            .await
            .map_err(|e| match e {
                ClipboardFailure::Connect(s) | ClipboardFailure::Request(s) => s,
            })
    }

    pub(crate) async fn transfer_clipboard_checked(
        address: SocketAddr,
        id: &VibeIdentity,
        peer: [u8; 32],
        route: ControllerRoute,
        write: Option<&str>,
    ) -> std::result::Result<Option<String>, ClipboardFailure> {
        let payload = write.map(ClipboardPayload::text);
        let reply = Self::transfer_clipboard_payload_checked(
            address,
            id,
            peer,
            route,
            payload.as_ref(),
        )
        .await?;
        match reply {
            Some(p) => payload_into_text(p)
                .map(Some)
                .map_err(ClipboardFailure::Request),
            None => Ok(None),
        }
    }
}
