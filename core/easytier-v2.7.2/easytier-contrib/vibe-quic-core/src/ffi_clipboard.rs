//! Clipboard callbacks are process-lifetime function pointers supplied by the
//! native host. No borrowed OS buffer or window address survives an invocation.
use std::ffi::{CStr, CString, c_char};
use std::ptr;
use std::sync::Arc;

use crate::client::VibeQuicClient;
use crate::clipboard_sync::{
    ClipboardFailure, ClipboardIo, ClipboardPayload, MAX_IMAGE_PNG_BYTES, MAX_TEXT_BYTES,
    valid_text,
};
use crate::controller_route::ControllerRoute;
use crate::crypto_pair::hex_decode_32;
use crate::ffi_types::cstr_to_string_strict_utf8;
use crate::phys_dns::resolve_host_bypassing_fake_ip;
use crate::{IDENTITIES, ffi_block_on, ffi_catch, get_client, get_server, string_to_c_ptr};

type ReadClipboard = unsafe extern "C" fn(*mut u8, usize, i32) -> isize;
type WriteClipboard = unsafe extern "C" fn(*const u8, usize) -> i32;

type ReadClipboardPayload =
    unsafe extern "C" fn(*mut c_char, usize, *mut u8, usize, i32) -> isize;
type WriteClipboardPayload = unsafe extern "C" fn(*const c_char, *const u8, usize) -> i32;

const MAX_MIME_TYPE_BYTES: usize = 128;

#[repr(C)]
pub struct VibeClipboardPayload {
    pub mime_type: *mut c_char,
    pub data: *mut u8,
    pub len: usize,
}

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

struct NativePayloadClipboard(ReadClipboardPayload, WriteClipboardPayload);

impl ClipboardIo for NativePayloadClipboard {
    fn read_payload(&self, automatic: bool) -> Option<ClipboardPayload> {
        let mut mime_buf = [0u8; MAX_MIME_TYPE_BYTES];
        let mut bytes = vec![0u8; MAX_IMAGE_PNG_BYTES];
        let len = unsafe {
            (self.0)(
                mime_buf.as_mut_ptr() as *mut c_char,
                mime_buf.len(),
                bytes.as_mut_ptr(),
                bytes.len(),
                i32::from(automatic),
            )
        };
        if len <= 0 || len as usize > bytes.len() {
            return None;
        }
        let nul = mime_buf.iter().position(|&b| b == 0)?;
        let mime_type = std::str::from_utf8(&mime_buf[..nul]).ok()?.to_string();
        bytes.truncate(len as usize);
        bytes.shrink_to_fit();
        let payload = ClipboardPayload {
            mime_type,
            data: bytes,
        };
        payload.validate().ok()?;
        Some(payload)
    }

    fn write_payload(&self, payload: &ClipboardPayload) -> bool {
        let Ok(mime) = CString::new(payload.mime_type.as_str()) else {
            return false;
        };
        unsafe { (self.1)(mime.as_ptr(), payload.data.as_ptr(), payload.data.len()) == 1 }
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

/// # Safety
/// The callbacks must be thread-safe, remain valid for the lifetime of the
/// host process and access only the supplied buffers for the duration of a call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_bind_clipboard_payload_io(
    handle: u64,
    read: Option<ReadClipboardPayload>,
    write: Option<WriteClipboardPayload>,
) -> i32 {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else {
            return -1;
        };
        match (read, write) {
            (Some(read), Some(write)) => {
                server.set_clipboard_io(Some(Arc::new(NativePayloadClipboard(read, write))))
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

/// Explicit, pinned, non-evicting clipboard request. Only a failure before
/// sending (-1) permits another route. Never retry an unacknowledged write.
/// # Safety
/// Inputs are NUL-terminated UTF-8. A null text requests a read. out_text
/// must point to writable storage. Free a returned value with vibe_free_string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_clipboard_transfer_once(
    address: *const c_char,
    client_identity_handle: u64,
    pinned_server_ed25519_hex: *const c_char,
    text: *const c_char,
    out_text: *mut *mut c_char,
) -> i32 {
    ffi_catch!(-2, || {
        if out_text.is_null() {
            return -2;
        }
        unsafe { *out_text = ptr::null_mut() };
        let Some(target) = cstr_to_string_strict_utf8(address) else {
            return -2;
        };
        let Some(id) = IDENTITIES.get(&client_identity_handle).map(|v| v.clone()) else {
            return -2;
        };
        let Some(peer) = cstr_to_string_strict_utf8(pinned_server_ed25519_hex)
            .and_then(|s| hex_decode_32(&s).ok())
        else {
            return -2;
        };
        let write = cstr_to_string_strict_utf8(text);
        if !text.is_null() && !write.as_deref().is_some_and(valid_text) {
            return -2;
        }
        let Ok(addresses) = resolve_host_bypassing_fake_ip(&target, None) else {
            return -1;
        };
        for addr in addresses {
            let result = ffi_block_on(VibeQuicClient::transfer_clipboard_checked(
                addr,
                &id,
                peer,
                ControllerRoute::System,
                write.as_deref(),
            ));
            match result {
                Err(ClipboardFailure::Connect(_)) => continue,
                Err(ClipboardFailure::Request(_)) => return -2,
                Ok(Some(value)) => unsafe { *out_text = string_to_c_ptr(&value) },
                Ok(None) => {}
            }
            return 0;
        }
        -1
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

/// Wait is event-driven. A disable, close or loss of permission ends it.
/// # Safety
/// `out_payload` must be a valid writable pointer. On success (return 0), the
/// caller owns the fields and must release them with `vibe_free_clipboard_payload`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_receive_clipboard_payload(
    handle: u64,
    wait: i32,
    out_payload: *mut VibeClipboardPayload,
) -> i32 {
    ffi_catch!(-1, || {
        if out_payload.is_null() {
            return -1;
        }
        unsafe {
            *out_payload = VibeClipboardPayload {
                mime_type: ptr::null_mut(),
                data: ptr::null_mut(),
                len: 0,
            };
        }
        let Some(client) = get_client(handle) else {
            return -1;
        };
        let result = if wait != 0 {
            ffi_block_on(client.next_clipboard_payload())
        } else {
            ffi_block_on(client.read_clipboard_payload())
        };
        let Ok(payload) = result else {
            return -1;
        };
        let Ok(mime) = CString::new(payload.mime_type) else {
            return -1;
        };
        let boxed = payload.data.into_boxed_slice();
        let len = boxed.len();
        let data = if len > 0 {
            Box::into_raw(boxed) as *mut u8
        } else {
            ptr::null_mut()
        };
        unsafe {
            *out_payload = VibeClipboardPayload {
                mime_type: mime.into_raw(),
                data,
                len,
            };
        }
        0
    })
}

/// # Safety
/// `payload` must either be null or point to a `VibeClipboardPayload` populated by
/// `vibe_client_receive_clipboard_payload`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_free_clipboard_payload(payload: *mut VibeClipboardPayload) {
    if payload.is_null() {
        return;
    }
    let _ = ffi_catch!((), || unsafe {
        let p = &mut *payload;
        if !p.mime_type.is_null() {
            drop(CString::from_raw(p.mime_type));
            p.mime_type = ptr::null_mut();
        }
        if !p.data.is_null() && p.len > 0 {
            drop(Box::from_raw(ptr::slice_from_raw_parts_mut(p.data, p.len)));
        }
        p.data = ptr::null_mut();
        p.len = 0;
    });
}

pub(crate) unsafe fn cstr_to_mime(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_string)
}
