//! Paired, event-driven UTF-8 clipboard on the VSP clipboard channel.
//! One bidirectional stream carries a read or acknowledged write. A second,
//! long-lived stream can deliver changes only to a subscribed live controller.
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
const TEXT: u32 = 1;
const READ: u32 = 2;
const SUBSCRIBE: u32 = 3;
const OK: u32 = 4;
const DECLINED: u32 = 5;
const DEADLINE: Duration = Duration::from_secs(3);
const UNAVAILABLE: &str = "clipboard unavailable or permission not granted";
type Result<T> = std::result::Result<T, String>;

pub fn valid_text(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT_BYTES && !text.contains('\0')
}

fn control(action: u32) -> ClipboardMessage {
    ClipboardMessage {
        action,
        ..Default::default()
    }
}

fn text_message(text: &str) -> Result<ClipboardMessage> {
    if !valid_text(text) {
        return Err("unsupported clipboard text".into());
    }
    Ok(ClipboardMessage {
        action: TEXT,
        mime_type: "text/plain;charset=utf-8".into(),
        total_bytes: text.len() as u64,
        sha256: Sha256::digest(text.as_bytes()).to_vec(),
        data: text.as_bytes().to_vec(),
        ..Default::default()
    })
}

fn decode_text(msg: ClipboardMessage) -> Result<String> {
    if msg.action != TEXT
        || msg.chunk_offset != 0
        || msg.total_bytes != msg.data.len() as u64
        || msg.data.len() > MAX_TEXT_BYTES
        || msg.mime_type != "text/plain;charset=utf-8"
        || msg.sha256 != Sha256::digest(&msg.data).to_vec()
    {
        return Err("invalid clipboard frame".into());
    }
    let text = String::from_utf8(msg.data).map_err(|_| "invalid clipboard text")?;
    if !valid_text(&text) {
        return Err("unsupported clipboard text".into());
    }
    Ok(text)
}

async fn receive(recv: &mut RecvStream) -> Result<ClipboardMessage> {
    let (ty, bytes) = recv_extension_message_raw(recv).await?;
    if ty != EXT_FRAME_CLIPBOARD || bytes.len() > MAX_TEXT_BYTES + 256 {
        return Err("invalid clipboard message".into());
    }
    ClipboardMessage::decode(bytes).map_err(|_| "invalid clipboard message".into())
}

async fn send(tx: &mut SendStream, msg: &ClipboardMessage) -> Result<()> {
    send_extension_message(tx, EXT_FRAME_CLIPBOARD, msg).await
}

pub trait ClipboardIo: Send + Sync {
    fn read(&self, automatic: bool) -> Option<String>;
    fn write(&self, text: &str) -> bool;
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
        let Some(text) = self.state.clipboard_io.get().and_then(|io| io.read(true)) else {
            return false;
        };
        if !owns(&self.state, &client, session) {
            return false;
        }
        text_message(&text).is_ok_and(|msg| client.clipboard_events.send(msg).is_ok())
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

async fn transfer(
    state: Arc<VibeServerState>,
    req: ClipboardMessage,
    permitted: impl Fn(&VibeServerState) -> bool + Send + 'static,
) -> ClipboardMessage {
    tokio::task::spawn_blocking(move || {
        let io = state.clipboard_io.get()?;
        if !permitted(&state) {
            return None;
        }
        match req.action {
            READ => {
                let text = io.read(false)?;
                if !permitted(&state) {
                    return None;
                }
                text_message(&text).ok()
            }
            TEXT => {
                let text = decode_text(req).ok()?;
                if !permitted(&state) || !io.write(&text) {
                    return None;
                }
                Some(control(OK))
            }
            _ => None,
        }
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| control(DECLINED))
}

pub(crate) async fn serve_live(
    tx: &mut SendStream,
    rx: &mut RecvStream,
    conn: &Connection,
    state: Arc<VibeServerState>,
) -> Result<()> {
    let req = timeout(DEADLINE, receive(rx))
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
        let result = transfer(state, req, move |s| owns(s, &client, session)).await;
        return send(tx, &result).await;
    }
    let mut changes = client.clipboard_events.subscribe();
    send(tx, &control(OK)).await?;
    loop {
        tokio::select! {
            biased;
            _ = conn.closed() => break,
            _ = tx.stopped() => break,
            event = changes.recv() => match event {
                Ok(msg) if owns(&state,&client,session) => {
                    timeout(DEADLINE,send(tx,&msg)).await.map_err(|_| UNAVAILABLE)??;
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
    let (mut tx, mut rx) = conn.accept_bi().await.map_err(|_| UNAVAILABLE)?;
    let (channel, _) = read_channel_open_header(&mut rx).await?;
    if channel != CHANNEL_CLIPBOARD {
        return Err(UNAVAILABLE.into());
    }
    let request = receive(&mut rx).await?;
    let result = transfer(state, request, move |s| {
        s.authorized_ed25519
            .get(&peer)
            .is_some_and(|current| current.permissions_mask & PERM_CLIPBOARD != 0)
    })
    .await;
    send(&mut tx, &result).await?;
    let _ = tx.finish();
    let _ = tx.stopped().await;
    Ok(())
}

async fn exchange(
    conn: &Connection,
    message: ClipboardMessage,
) -> Result<(ClipboardMessage, RecvStream)> {
    let action = message.action;
    timeout(DEADLINE, async {
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| UNAVAILABLE)?;
        write_channel_open_header(&mut tx, CHANNEL_CLIPBOARD, 0).await?;
        send(&mut tx, &message).await?;
        let _ = tx.finish();
        let response = receive(&mut rx).await?;
        if response.action != if action == READ { TEXT } else { OK } {
            return Err(UNAVAILABLE.into());
        }
        Ok((response, rx))
    })
    .await
    .map_err(|_| "clipboard request timed out".to_string())?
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
    pub async fn write_clipboard_text(&self, text: &str) -> Result<()> {
        exchange(&self.connection, text_message(text)?)
            .await
            .map(drop)
    }
    pub async fn read_clipboard_text(&self) -> Result<String> {
        decode_text(exchange(&self.connection, control(READ)).await?.0)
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
        let (_, rx) = exchange(&self.connection, control(SUBSCRIBE)).await?;
        let mut slot = self.clipboard_feed.stream.lock().await;
        if epoch != *self.clipboard_feed.epoch.borrow() {
            return Err(UNAVAILABLE.into());
        }
        *slot = Some((epoch, rx));
        Ok(())
    }
    pub async fn next_clipboard_text(&self) -> Result<String> {
        let mut stop = self.clipboard_feed.epoch.subscribe();
        let mut slot = self.clipboard_feed.stream.lock().await;
        let Some((epoch, rx)) = slot.as_mut() else {
            return Err(UNAVAILABLE.into());
        };
        if *epoch != *stop.borrow_and_update() {
            slot.take();
            return Err(UNAVAILABLE.into());
        }
        let result = tokio::select! {
            biased;
            _ = stop.changed() => Err(UNAVAILABLE.into()),
            _ = self.connection.closed() => Err(UNAVAILABLE.into()),
            event = receive(rx) => event.and_then(decode_text),
        };
        if result.is_err() {
            slot.take();
        }
        result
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
        let req = match write {
            Some(text) => text_message(text).map_err(ClipboardFailure::Request)?,
            None => control(READ),
        };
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
        let result = exchange(&conn, req).await;
        conn.close(VarInt::from_u32(0), b"clipboard-finished");
        let (reply, _) = result.map_err(ClipboardFailure::Request)?;
        if write.is_none() {
            decode_text(reply)
                .map(Some)
                .map_err(ClipboardFailure::Request)
        } else {
            Ok(None)
        }
    }
}
