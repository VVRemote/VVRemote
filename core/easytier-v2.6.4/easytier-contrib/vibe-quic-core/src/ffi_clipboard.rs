//! Clipboard callbacks are process-lifetime function pointers supplied by the
//! native host. No borrowed OS buffer or window address survives an invocation.
use std::ffi::c_char;
use std::ptr;
use std::sync::Arc;

use crate::clipboard_sync::{ClipboardIo, MAX_TEXT_BYTES};
use crate::{ffi_block_on, ffi_catch, get_client, get_server, string_to_c_ptr};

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
