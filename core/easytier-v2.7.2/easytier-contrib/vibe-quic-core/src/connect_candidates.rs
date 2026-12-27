//! Ordered routes of a single paired device. Stream handshakes evict the
//! active client on the server, so only non-evicting transports may race.
use std::ffi::c_char;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::client::VibeQuicClient;
use crate::congestion::KeepAliveTier;
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::{VibeIdentity, hex_decode_32};
use crate::ffi_abr::{is_connect_error_security_rejection, is_connect_error_self_loopback};
use crate::file_transfer::StandaloneFileSession;
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::protocol::{
    ALPN_VIBE_STATUS, CONNECT_ERR_SECURITY_PIN_REJECTED, CONNECT_ERR_SELF_LOOPBACK,
};
use crate::transport::VibeHybridUdpSocket;
use crate::{IDENTITIES, NEXT_HANDLE_ID, cstr_to_string, ffi_block_on, ffi_catch};

const STAGGER: Duration = Duration::from_millis(250);
const MAX_ENDPOINTS: usize = 4;
const UNREACHABLE: i64 = -408;

fn parse(raw: &str) -> Option<Vec<String>> {
    if raw.len() > 4096 {
        return None;
    }
    let endpoints: Vec<String> = serde_json::from_str(raw).ok()?;
    if endpoints.is_empty() || endpoints.len() > MAX_ENDPOINTS {
        return None;
    }
    for (i, s) in endpoints.iter().enumerate() {
        if s.is_empty()
            || s.len() > 264
            || s.contains('\0')
            || s.trim() != s
            || endpoints[..i].contains(s)
        {
            return None;
        }
    }
    Some(endpoints)
}

fn classify(message: &str) -> i64 {
    if is_connect_error_self_loopback(message) {
        CONNECT_ERR_SELF_LOOPBACK
    } else if is_connect_error_security_rejection(message) {
        CONNECT_ERR_SECURITY_PIN_REJECTED
    } else {
        UNREACHABLE
    }
}

// Each endpoint has at most one active socket. Drop all losing tasks on
// cancellation, timeout or the first authenticated handshake / hard rejection.
async fn race<T, F, Fut>(endpoints: Vec<String>, launch: F) -> Result<(usize, T), i64>
where
    T: Send + 'static,
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<T, i64>> + Send + 'static,
{
    let mut pending = tokio::task::JoinSet::new();
    let mut candidates = endpoints.into_iter().enumerate().peekable();
    let mut next = tokio::time::Instant::now();
    while !pending.is_empty() || candidates.peek().is_some() {
        tokio::select! {
            biased;
            result = pending.join_next(), if !pending.is_empty() => match result {
                Some(Ok((index, Ok(value)))) => return Ok((index, value)),
                Some(Ok((_, Err(code)))) if code != UNREACHABLE => return Err(code),
                _ => {}
            },
            _ = tokio::time::sleep_until(next), if candidates.peek().is_some() && !pending.is_empty() => {},
            else => {}
        }
        if (pending.is_empty() || tokio::time::Instant::now() >= next)
            && let Some((index, endpoint)) = candidates.next()
        {
            let task = launch(endpoint);
            pending.spawn(async move { (index, task.await) });
            next = tokio::time::Instant::now() + STAGGER;
        }
    }
    Err(UNREACHABLE)
}

async fn attempt(
    endpoint: String,
    identity: Arc<VibeIdentity>,
    host: [u8; 32],
    route: ControllerRoute,
    file: bool,
) -> Result<Option<StandaloneFileSession>, i64> {
    let iface = match route {
        ControllerRoute::Direct { interface_index } => Some(interface_index),
        _ => None,
    };
    let addresses = if let Ok(a) = endpoint.parse::<SocketAddr>() {
        vec![a]
    } else {
        tokio::task::spawn_blocking(move || resolve_host_bypassing_fake_ip(&endpoint, iface))
            .await
            .map_err(|_| UNREACHABLE)?
            .map_err(|_| UNREACHABLE)?
    };
    for addr in addresses {
        if addr.port() == 0 || addr.ip().is_unspecified() || addr.ip().is_multicast() {
            continue;
        }
        let result = if file {
            StandaloneFileSession::connect(addr, &identity, host, route)
                .await
                .map(Some)
        } else {
            // No presence RPC, stream, launch request or access to host data.
            // The actual stream still authorizes the client and rechecks the pin.
            let bind = if addr.is_ipv6() {
                "[::]:0"
            } else {
                "0.0.0.0:0"
            };
            let socket = VibeHybridUdpSocket::bind_hybrid(bind.parse().unwrap(), 2)
                .map_err(|_| UNREACHABLE)?;
            socket.set_client_canonical_remote(Some(addr));
            VibeQuicClient::pinned_transport(
                socket,
                addr,
                &identity,
                host,
                KeepAliveTier::ForegroundPresence,
                route,
                ALPN_VIBE_STATUS,
            )
            .await
            .map(|(_, conn, _, _)| {
                conn.close(0u32.into(), b"route-selected");
                None
            })
        };
        match result {
            Ok(value) => return Ok(value),
            Err(err) if classify(&err) != UNREACHABLE => return Err(classify(&err)),
            Err(_) => {}
        }
    }
    Err(UNREACHABLE)
}

fn select(
    raw: *const c_char,
    client: u64,
    key: *const c_char,
    file: bool,
) -> Result<(usize, Option<StandaloneFileSession>), i64> {
    let endpoints = cstr_to_string(raw)
        .and_then(|s| parse(&s))
        .ok_or(UNREACHABLE)?;
    let identity = Arc::new(IDENTITIES.get(&client).ok_or(UNREACHABLE)?.value().clone());
    let host = cstr_to_string(key)
        .and_then(|s| hex_decode_32(&s).ok())
        .ok_or(UNREACHABLE)?;
    if identity.ed25519_pubkey == host {
        return Err(CONNECT_ERR_SELF_LOOPBACK);
    }
    let route = ControllerRoute::current().map_err(|_| UNREACHABLE)?;
    let budget = Duration::from_millis(if file { 3500 } else { 1800 });
    ffi_block_on(async {
        tokio::time::timeout(
            budget,
            race(endpoints, |s| {
                attempt(s, identity.clone(), host, route, file)
            }),
        )
        .await
        .map_err(|_| UNREACHABLE)?
    })
}

/// Index of the preferred endpoint for a single subsequent stream launch.
/// # Safety
/// Both pointers must refer to NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_prefer_stream_candidate(
    raw: *const c_char,
    client: u64,
    key: *const c_char,
) -> i32 {
    ffi_catch!(UNREACHABLE as i32, || {
        match select(raw, client, key, false) {
            Ok((i, _)) => i as i32,
            Err(code) => code as i32,
        }
    })
}

/// # Safety
/// Both pointers must refer to NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_file_session_connect_any(
    raw: *const c_char,
    client: u64,
    key: *const c_char,
) -> i64 {
    ffi_catch!(UNREACHABLE, || {
        match select(raw, client, key, true) {
            Ok((_, Some(session))) => {
                let h = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
                super::FILE_SESSIONS.insert(h, Arc::new(session));
                h as i64
            }
            Ok(_) => UNREACHABLE,
            Err(code) => code,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_candidates_without_a_socket() {
        for raw in [
            "[]",
            "[1]",
            r#"["a:1","a:1"]"#,
            r#"["a","b","c","d","e"]"#,
            r#"["\u0000"]"#,
        ] {
            assert!(parse(raw).is_none());
        }
        assert_eq!(parse(r#"["[::1]:1","localhost:1"]"#).unwrap().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn ordered_probe_skips_a_silent_route_and_stops_on_rejection() {
        let start = tokio::time::Instant::now();
        let found = race(vec!["silent".into(), "live".into()], |s| async move {
            if s == "silent" {
                std::future::pending::<()>().await;
            }
            Ok(s)
        })
        .await;
        assert_eq!(found, Ok((1, "live".to_owned())));
        assert_eq!(start.elapsed(), STAGGER);
        for code in [CONNECT_ERR_SELF_LOOPBACK, CONNECT_ERR_SECURITY_PIN_REJECTED] {
            let result = race(vec!["reject".into(), "never".into()], |s| async move {
                assert_eq!(s, "reject");
                Err::<(), _>(code)
            })
            .await;
            assert_eq!(result, Err(code));
        }
    }
}
