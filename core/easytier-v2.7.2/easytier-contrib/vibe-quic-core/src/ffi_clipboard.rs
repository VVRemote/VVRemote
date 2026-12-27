//! Clipboard callbacks are process-lifetime function pointers supplied by the
//! native host. No borrowed OS buffer or window address survives an invocation.
use std::ffi::c_char;
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use crate::client::VibeQuicClient;
use crate::clipboard_sync::{ClipboardIo, MAX_TEXT_BYTES};
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::hex_decode_32;
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::{
    IDENTITIES, cstr_to_string, ffi_block_on, ffi_catch, get_client, get_server, string_to_c_ptr,
};

type ReadClipboard = unsafe extern "C" fn(*mut u8, usize, i32) -> isize;
type WriteClipboard = unsafe extern "C" fn(*const u8, usize) -> i32;

struct NativeClipboard(ReadClipboard, WriteClipboard);

impl ClipboardIo for NativeClipboard {
    fn read(&self, automatic: bool) -> Option<String> {
        let mut bytes = vec![0u8; MAX_TEXT_BYTES];
        let len = unsafe { (self.0)(bytes.as_mut_ptr(), bytes.len(), i32::from(automatic)) };
        if len <= 0 || len as usize > bytes.len() {
            return None;
        }
        bytes.truncate(len as usize);
        String::from_utf8(bytes).ok()
    }

    fn write(&self, text: &str) -> bool {
        unsafe { (self.1)(text.as_ptr(), text.len()) == 1 }
    }
}

/// # Safety
/// The callbacks must be thread-safe, remain valid for the lifetime of the
/// host process and access only the supplied range for the duration of a call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_bind_clipboard_io(
    handle: u64,
    read: Option<ReadClipboard>,
    write: Option<WriteClipboard>,
) -> i32 {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else {
            return -1;
        };
        match (read, write) {
            (Some(read), Some(write)) => {
                server.set_clipboard_io(Some(Arc::new(NativeClipboard(read, write))))
            }
            (None, None) => server.set_clipboard_io(None),
            _ => return -1,
        }
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_clipboard_changed(handle: u64) -> i32 {
    ffi_catch!(0, || i32::from(
        get_server(handle).is_some_and(|server| server.clipboard_changed())
    ))
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_clipboard_subscribe(handle: u64, enable: i32) -> i32 {
    ffi_catch!(-1, || {
        let Some(client) = get_client(handle) else {
            return -1;
        };
        if enable == 0 {
            client.stop_clipboard_feed();
            return 0;
        }
        ffi_block_on(client.start_clipboard_feed()).map_or(-1, |_| 0)
    })
}

/// Wait is event-driven. A disable, close or loss of permission ends it.
/// # Safety
/// The returned string belongs to the caller and must be released with vibe_free_string.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_receive_clipboard(handle: u64, wait: i32) -> *mut c_char {
    ffi_catch!(ptr::null_mut(), || {
        let Some(client) = get_client(handle) else {
            return ptr::null_mut();
        };
        let result = if wait != 0 {
            ffi_block_on(client.next_clipboard_text())
        } else {
            ffi_block_on(client.read_clipboard_text())
        };
        result.map_or(ptr::null_mut(), |s| string_to_c_ptr(&s))
    })
}

/// Standalone one-shot clipboard transfer without an active video stream.
/// When `utf8_write_text` is non-null, pushes that UTF-8 text to the host.
/// When `utf8_write_text` is null, reads the host clipboard into `*out_read_utf8`
/// (caller must release via `vibe_free_string`).
/// Returns `0` on success, `-1` on error.
///
/// # Safety
/// Pointer arguments must be valid NUL-terminated UTF-8 strings (or null as documented)
/// and `out_read_utf8` must be a valid writable pointer when reading.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_clipboard_transfer_once(
    server_addr_str: *const c_char,
    client_identity_handle: u64,
    pinned_server_ed25519_hex: *const c_char,
    utf8_write_text: *const c_char,
    out_read_utf8: *mut *mut c_char,
) -> i32 {
    ffi_catch!(-1, || {
        if !out_read_utf8.is_null() {
            unsafe {
                *out_read_utf8 = ptr::null_mut();
            }
        }
        let Some(target) = cstr_to_string(server_addr_str) else {
            return -1;
        };
        let Some(cid) = IDENTITIES.get(&client_identity_handle).map(|v| v.clone()) else {
            return -1;
        };
        let Some(ed_pub) = cstr_to_string(pinned_server_ed25519_hex)
            .and_then(|h| hex_decode_32(&h).ok())
        else {
            return -1;
        };
        let write_text = if utf8_write_text.is_null() {
            if out_read_utf8.is_null() {
                return -1;
            }
            None
        } else {
            let Some(text) = cstr_to_string(utf8_write_text) else {
                return -1;
            };
            if text.is_empty() {
                return -1;
            }
            Some(text)
        };
        let addrs = match resolve_host_bypassing_fake_ip(&target, None) {
            Ok(v) if !v.is_empty() => v,
            _ => match target.parse::<std::net::SocketAddr>() {
                Ok(a) => vec![a],
                Err(_) => return -1,
            },
        };
        let outcome = ffi_block_on(async {
            let mut last_err = String::new();
            for addr in addrs {
                match tokio::time::timeout(
                    Duration::from_secs(7),
                    VibeQuicClient::transfer_clipboard_once(
                        addr,
                        &cid,
                        ed_pub,
                        ControllerRoute::System,
                        write_text.as_deref(),
                    ),
                )
                .await
                {
                    Ok(Ok(res)) => return Ok(res),
                    Ok(Err(e)) => last_err = e.to_string(),
                    Err(_) => last_err = "clipboard transfer timed out".to_string(),
                }
            }
            Err(last_err)
        });
        match outcome {
            Ok(Some(text)) => {
                if !out_read_utf8.is_null() {
                    unsafe {
                        *out_read_utf8 = string_to_c_ptr(&text);
                    }
                    0
                } else {
                    -1
                }
            }
            Ok(None) => {
                if write_text.is_some() {
                    0
                } else {
                    -1
                }
            }
            Err(_) => -1,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::sync::Mutex;
    use crate::crypto_pair::{VibeIdentity, hex_encode};
    use crate::protocol::PERM_ALL_DEFAULT;
    use crate::server::VibeQuicServer;
    use crate::{NEXT_HANDLE_ID, vibe_free_string};

    struct MemClipboard(Mutex<String>);
    impl ClipboardIo for MemClipboard {
        fn read(&self, _automatic: bool) -> Option<String> {
            let g = self.0.lock().unwrap();
            if g.is_empty() { None } else { Some(g.clone()) }
        }
        fn write(&self, text: &str) -> bool {
            *self.0.lock().unwrap() = text.to_string();
            true
        }
    }

    #[test]
    fn standalone_clipboard_ffi_push_and_pull_roundtrip() {
        let server_id = VibeIdentity::generate("host-clip-ffi").unwrap();
        let client_id = VibeIdentity::generate("ctrl-clip-ffi").unwrap();
        let server_pub_hex = hex_encode(&server_id.ed25519_pubkey);
        let mem = Arc::new(MemClipboard(Mutex::new(String::new())));

        let (addr, _server) = ffi_block_on(async {
            let srv = VibeQuicServer::bind(
                "127.0.0.1:0".parse().unwrap(),
                server_id,
                crate::tests::build_test_bootstrap(),
            )
            .unwrap();
            srv.authorize_ed25519_pubkey(client_id.ed25519_pubkey, PERM_ALL_DEFAULT);
            srv.set_clipboard_io(Some(mem.clone()));
            let a = srv.local_addr();
            (a, srv)
        });

        let id_handle = NEXT_HANDLE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        IDENTITIES.insert(id_handle, client_id);

        let c_addr = CString::new(addr.to_string()).unwrap();
        let c_key = CString::new(server_pub_hex).unwrap();
        let c_text = CString::new("hello standalone clipboard 🚀").unwrap();

        let push_rc = unsafe {
            vibe_clipboard_transfer_once(
                c_addr.as_ptr(),
                id_handle,
                c_key.as_ptr(),
                c_text.as_ptr(),
                ptr::null_mut(),
            )
        };
        assert_eq!(push_rc, 0);
        assert_eq!(mem.0.lock().unwrap().as_str(), "hello standalone clipboard 🚀");

        let mut out_ptr: *mut c_char = ptr::null_mut();
        let pull_rc = unsafe {
            vibe_clipboard_transfer_once(
                c_addr.as_ptr(),
                id_handle,
                c_key.as_ptr(),
                ptr::null(),
                &mut out_ptr,
            )
        };
        assert_eq!(pull_rc, 0);
        assert!(!out_ptr.is_null());
        let pulled = unsafe { CStr::from_ptr(out_ptr).to_str().unwrap().to_string() };
        vibe_free_string(out_ptr);
        assert_eq!(pulled, "hello standalone clipboard 🚀");

        IDENTITIES.remove(&id_handle);
    }
}
