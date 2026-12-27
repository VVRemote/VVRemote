//! Client-side standalone non-evicting `ALPN_VIBE_TERMINAL` (`vsp.terminal.v1`) session.

use std::net::SocketAddr;
use std::sync::Arc;

use quinn::{Connection, Endpoint, RecvStream, SendStream, VarInt};

use crate::channels::{
    CHANNEL_TERMINAL, TerminalMessage, VSP_TERMINAL_ACTION_CLOSE, VSP_TERMINAL_ACTION_DATA,
    VSP_TERMINAL_ACTION_ERROR, VSP_TERMINAL_ACTION_OPEN, VSP_TERMINAL_ACTION_RESIZE,
    write_channel_open_header,
};
use crate::client::VibeQuicClient;
use crate::congestion::{KeepAliveTier, SharedGccPacingHandle};
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::VibeIdentity;
use crate::protocol::ALPN_VIBE_TERMINAL;
use crate::terminal::{clamp_terminal_size, recv_terminal_msg, send_terminal_msg};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Data(Vec<u8>),
    Closed(i32),
    Error(String),
}

pub struct StandaloneTerminalSession {
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub pacing: Arc<SharedGccPacingHandle>,
}

pub struct TerminalWriter {
    tx: SendStream,
}

pub struct TerminalReader {
    rx: RecvStream,
}

impl StandaloneTerminalSession {
    pub async fn connect(
        server_addr: SocketAddr,
        identity: &VibeIdentity,
        pinned_ed25519: [u8; 32],
        route: ControllerRoute,
    ) -> Result<Self, String> {
        let bind = if server_addr.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = crate::transport::VibeHybridUdpSocket::bind_hybrid(bind.parse().unwrap(), 2)
            .map_err(|e| e.to_string())?;
        socket.set_client_canonical_remote(Some(server_addr));
        let (endpoint, connection, pacing, _) = VibeQuicClient::pinned_transport(
            socket,
            server_addr,
            identity,
            pinned_ed25519,
            KeepAliveTier::ForegroundPresence,
            route,
            ALPN_VIBE_TERMINAL,
        )
        .await?;
        Ok(Self {
            endpoint,
            connection,
            pacing,
        })
    }

    pub async fn open_shell(
        &self,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalWriter, TerminalReader), String> {
        let (mut tx, rx) = self
            .connection
            .open_bi()
            .await
            .map_err(|e| format!("open terminal bi-stream failed: {e}"))?;
        write_channel_open_header(&mut tx, CHANNEL_TERMINAL, 0).await?;
        let (c, r) = clamp_terminal_size(cols as u32, rows as u32);
        send_terminal_msg(
            &mut tx,
            &TerminalMessage {
                action: VSP_TERMINAL_ACTION_OPEN,
                cols: c as u32,
                rows: r as u32,
                ..Default::default()
            },
        )
        .await?;
        Ok((TerminalWriter { tx }, TerminalReader { rx }))
    }

    pub fn close(&self) {
        self.connection
            .close(VarInt::from_u32(0), b"terminal-session-closed");
    }
}

impl TerminalWriter {
    pub async fn send_data(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        send_terminal_msg(
            &mut self.tx,
            &TerminalMessage {
                action: VSP_TERMINAL_ACTION_DATA,
                data: bytes.to_vec(),
                ..Default::default()
            },
        )
        .await
    }

    pub async fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
        let (c, r) = clamp_terminal_size(cols as u32, rows as u32);
        send_terminal_msg(
            &mut self.tx,
            &TerminalMessage {
                action: VSP_TERMINAL_ACTION_RESIZE,
                cols: c as u32,
                rows: r as u32,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn close(&mut self) -> Result<(), String> {
        let _ = send_terminal_msg(
            &mut self.tx,
            &TerminalMessage {
                action: VSP_TERMINAL_ACTION_CLOSE,
                ..Default::default()
            },
        )
        .await;
        let _ = self.tx.finish();
        Ok(())
    }
}

impl TerminalReader {
    pub async fn recv_event(&mut self) -> Result<Option<TerminalEvent>, String> {
        match recv_terminal_msg(&mut self.rx).await {
            Ok(msg) => match msg.action {
                VSP_TERMINAL_ACTION_DATA => Ok(Some(TerminalEvent::Data(msg.data))),
                VSP_TERMINAL_ACTION_CLOSE => Ok(Some(TerminalEvent::Closed(msg.exit_code))),
                VSP_TERMINAL_ACTION_ERROR => {
                    let detail = String::from_utf8_lossy(&msg.data).into_owned();
                    Ok(Some(TerminalEvent::Error(detail)))
                }
                _ => Ok(Some(TerminalEvent::Data(Vec::new()))),
            },
            Err(e) if e.contains("unexpected EOF") || e.contains("early eof") => Ok(None),
            Err(e) => Err(e),
        }
    }
}
