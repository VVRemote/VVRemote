//! Unit and integration tests for `vsp.terminal.v1` / `ALPN_VIBE_TERMINAL` PTY side-channel.

use std::time::Duration;

use prost::Message;

use crate::channels::{
    CHANNEL_TERMINAL, EXT_FRAME_TERMINAL, TerminalMessage, VSP_TERMINAL_ACTION_CLOSE,
    VSP_TERMINAL_ACTION_DATA, VSP_TERMINAL_ACTION_OPEN, VSP_TERMINAL_ACTION_RESIZE,
    default_supported_channels, read_channel_open_header, recv_extension_message_raw,
    send_extension_message, write_channel_open_header,
};
use crate::client::VibeQuicClient;
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::VibeIdentity;
use crate::endpoint::{HostBootstrapSnapshot, VibeQuicServer};
use crate::protocol::{
    AppSummary, HostCapabilities, PERM_ALL_DEFAULT, PERM_RESERVED, PERM_TERMINAL,
};
use crate::terminal::clamp_terminal_size;
use crate::terminal_client::StandaloneTerminalSession;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::terminal_client::{TerminalEvent, TerminalReader};

fn make_test_server() -> (VibeQuicServer, VibeIdentity) {
    let srv_id = VibeIdentity::generate("term-host").unwrap();
    let bootstrap = HostBootstrapSnapshot {
        server_uuid: "term-host-uuid".into(),
        host_name: "Term-Host".into(),
        running_app_id: 0,
        running_app_title: String::new(),
        active_width: 1920,
        active_height: 1080,
        active_fps_x100: 6000,
        applist_etag: "etag-term".into(),
        capabilities: HostCapabilities {
            video_codecs_mask: 0x0F,
            hdr10_capable: false,
            virtual_display_capable: false,
            ltr_frame_repair_capable: false,
            dynamic_session_reconfigure: true,
            max_quic_datagram_payload: 1200,
            supported_extension_channels: default_supported_channels(),
            media_catalog: None,
            toggleable_e2e_observability: true,
        },
        apps: vec![AppSummary {
            app_id: 1,
            app_uuid: "desktop-1".into(),
            title: "Desktop".into(),
            hdr_supported: false,
        }],
    };
    let server = VibeQuicServer::bind("127.0.0.1:0".parse().unwrap(), srv_id.clone(), bootstrap)
        .expect("bind test server");
    (server, srv_id)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn collect_until(reader: &mut TerminalReader, needle: &str, timeout: Duration) -> String {
    let mut acc = String::new();
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(rem, reader.recv_event()).await {
            Ok(Ok(Some(TerminalEvent::Data(bytes)))) => {
                acc.push_str(&String::from_utf8_lossy(&bytes));
                if acc.contains(needle) {
                    return acc;
                }
            }
            Ok(Ok(Some(TerminalEvent::Closed(_)))) | Ok(Ok(None)) | Ok(Err(_)) | Err(_) => break,
            Ok(Ok(Some(TerminalEvent::Error(e)))) => {
                acc.push_str(&e);
                break;
            }
        }
    }
    acc
}

#[tokio::test]
async fn terminal_vch1_framing_and_channel_advertisement() {
    assert!(
        default_supported_channels()
            .iter()
            .any(|c| c == CHANNEL_TERMINAL)
    );
    assert_eq!(PERM_TERMINAL, 1 << 8);
    assert_eq!(PERM_ALL_DEFAULT & PERM_TERMINAL, PERM_TERMINAL);
    assert_eq!(PERM_ALL_DEFAULT & PERM_RESERVED, 0);
    assert_eq!(clamp_terminal_size(0, 0), (80, 24));
    assert_eq!(clamp_terminal_size(999, 999), (500, 200));

    let (mut w, mut r) = tokio::io::duplex(1024);
    write_channel_open_header(&mut w, CHANNEL_TERMINAL, 0)
        .await
        .unwrap();
    let sent = TerminalMessage {
        action: VSP_TERMINAL_ACTION_OPEN,
        cols: 120,
        rows: 40,
        data: Vec::new(),
        exit_code: 0,
    };
    send_extension_message(&mut w, EXT_FRAME_TERMINAL, &sent)
        .await
        .unwrap();
    let resize = TerminalMessage {
        action: VSP_TERMINAL_ACTION_RESIZE,
        cols: 132,
        rows: 43,
        ..Default::default()
    };
    send_extension_message(&mut w, EXT_FRAME_TERMINAL, &resize)
        .await
        .unwrap();
    let data = TerminalMessage {
        action: VSP_TERMINAL_ACTION_DATA,
        data: b"echo hi\n".to_vec(),
        ..Default::default()
    };
    send_extension_message(&mut w, EXT_FRAME_TERMINAL, &data)
        .await
        .unwrap();
    let close = TerminalMessage {
        action: VSP_TERMINAL_ACTION_CLOSE,
        exit_code: 0,
        ..Default::default()
    };
    send_extension_message(&mut w, EXT_FRAME_TERMINAL, &close)
        .await
        .unwrap();

    let (ch, flags) = read_channel_open_header(&mut r).await.unwrap();
    assert_eq!(ch, CHANNEL_TERMINAL);
    assert_eq!(flags, 0);

    for expected in [sent, resize, data, close] {
        let (ty, raw) = recv_extension_message_raw(&mut r).await.unwrap();
        assert_eq!(ty, EXT_FRAME_TERMINAL);
        let decoded = TerminalMessage::decode(raw).unwrap();
        assert_eq!(decoded, expected);
    }
}

#[tokio::test]
async fn terminal_permission_denied_when_perm_terminal_cleared() {
    let (server, srv_id) = make_test_server();
    let cli_id = VibeIdentity::generate("term-client-denied").unwrap();
    server.authorize_ed25519_pubkey(cli_id.ed25519_pubkey, PERM_ALL_DEFAULT & !PERM_TERMINAL);

    let session = StandaloneTerminalSession::connect(
        server.local_addr(),
        &cli_id,
        srv_id.ed25519_pubkey,
        ControllerRoute::System,
    )
    .await;

    // Server either closes immediately after handshake or rejects stream open.
    if let Ok(sess) = session {
        let closed = tokio::time::timeout(Duration::from_secs(2), sess.connection.closed()).await;
        assert!(
            closed.is_ok(),
            "connection without PERM_TERMINAL must be closed by server"
        );
    }
    server.shutdown();
}

#[tokio::test]
async fn terminal_session_does_not_evict_active_stream_and_runs_pty_io_resize_cleanup() {
    let (server, srv_id) = make_test_server();
    let stream_cli = VibeIdentity::generate("stream-client").unwrap();
    let term_cli = VibeIdentity::generate("term-client").unwrap();
    server.authorize_ed25519_pubkey(stream_cli.ed25519_pubkey, PERM_ALL_DEFAULT);
    server.authorize_ed25519_pubkey(term_cli.ed25519_pubkey, PERM_ALL_DEFAULT);

    // 1. Open an active ALPN_VIBE_STREAM session first.
    let stream_session =
        VibeQuicClient::connect_pinned(server.local_addr(), &stream_cli, srv_id.ed25519_pubkey)
            .await
            .expect("connect stream client");
    let stream_stable_id = {
        let mut found = None;
        for _ in 0..40 {
            if let Some(active) = server.state.active_connection.read().unwrap().as_ref() {
                found = Some(active.conn.stable_id());
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        found.expect("active stream connection registered")
    };

    // 2. Open a standalone ALPN_VIBE_TERMINAL session alongside the active video stream.
    let term_session = StandaloneTerminalSession::connect(
        server.local_addr(),
        &term_cli,
        srv_id.ed25519_pubkey,
        ControllerRoute::System,
    )
    .await
    .expect("connect terminal session");
    let (mut writer, mut reader) = term_session
        .open_shell(80, 24)
        .await
        .expect("open remote shell");

    // Verify active video stream was NOT evicted!
    assert!(
        stream_session.connection.close_reason().is_none(),
        "opening ALPN_VIBE_TERMINAL must not close active ALPN_VIBE_STREAM"
    );
    let current_active_id = server
        .state
        .active_connection
        .read()
        .unwrap()
        .as_ref()
        .map(|c| c.conn.stable_id());
    assert_eq!(
        current_active_id,
        Some(stream_stable_id),
        "ALPN_VIBE_TERMINAL must never replace active_connection"
    );

    // 3. Verify interactive shell I/O + live RESIZE propagation + child cleanup on disconnect.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        writer
            .send_data(b"echo \"VVTERM_\"\"PID=$$\"\n")
            .await
            .expect("send pid echo");
        let out = collect_until(&mut reader, "VVTERM_PID=", Duration::from_secs(5)).await;
        assert!(
            out.contains("VVTERM_PID="),
            "expected shell output containing VVTERM_PID=, got: {out:?}"
        );

        // Extract shell PID from output line `VVTERM_PID=<digits>`
        let child_pid: Option<i32> = out
            .lines()
            .filter_map(|line| {
                let idx = line.find("VVTERM_PID=")?;
                let rest = &line[idx + "VVTERM_PID=".len()..];
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if digits.is_empty() {
                    None
                } else {
                    digits.parse::<i32>().ok()
                }
            })
            .next();
        let pid =
            child_pid.unwrap_or_else(|| panic!("parsed remote shell PID from PTY output: {out:?}"));

        // Test live RESIZE propagation via `stty size`
        writer.resize(117, 37).await.expect("send resize");
        tokio::time::sleep(Duration::from_millis(80)).await;
        writer
            .send_data(b"stty size\n")
            .await
            .expect("send stty size");
        let size_out = collect_until(&mut reader, "37 117", Duration::from_secs(5)).await;
        assert!(
            size_out.contains("37 117"),
            "expected resized PTY dimensions '37 117' from stty size, got: {size_out:?}"
        );

        // Close terminal session and verify child shell process is terminated promptly.
        let _ = writer.close().await;
        term_session.close();

        let mut gone = false;
        for _ in 0..40 {
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            if !alive {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            gone,
            "remote shell pid {pid} should be terminated on disconnect"
        );
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        writer.resize(117, 37).await.expect("send resize");
        let _ = writer.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(2), reader.recv_event()).await;
        term_session.close();
    }

    // Stream session must STILL be alive after terminal closed.
    assert!(stream_session.connection.close_reason().is_none());
    stream_session.close();
    server.shutdown();
}
