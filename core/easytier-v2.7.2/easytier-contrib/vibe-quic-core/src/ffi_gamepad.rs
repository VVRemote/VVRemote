//! Non-blocking, session-scoped gamepad extensions. Motion and rumble use
//! existing QUIC datagram readers. Only grant changes open a control stream.
use crate::client::VibeQuicClient;
use crate::gamepad::ClientPads;
use crate::{ffi_catch, get_client, get_server};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VibeCGamepadMotion {
    pub timestamp_us: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub controller_id: u8,
    pub kind: u8,
    pub reserved: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VibeCGamepadRumble {
    pub low: u16,
    pub high: u16,
    pub duration_ms: u16,
    pub controller_id: u8,
    pub reserved: u8,
}

const _: () = assert!(std::mem::size_of::<VibeCGamepadMotion>() == 24);
const _: () = assert!(std::mem::size_of::<VibeCGamepadRumble>() == 8);

fn with_client(handle: u64, f: impl FnOnce(&VibeQuicClient, &mut ClientPads) -> i32) -> i32 {
    let Some(client) = get_client(handle) else {
        return -1;
    };
    let mut pads = client.gamepads.lock().unwrap();
    if client.connection.close_reason().is_some() {
        pads.begin(0);
        return -1;
    }
    f(&client, &mut pads)
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_set_gamepad_capabilities(handle: u64, id: u8, flags: u8) -> i32 {
    ffi_catch!(-1, || with_client(handle, |_, pads| pads
        .configure(id, flags)))
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_gamepad_allowed_capabilities(handle: u64, id: u8) -> i32 {
    ffi_catch!(-1, || with_client(handle, |_, pads| pads.allowed(id)))
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_send_gamepad_motion(
    handle: u64,
    id: u8,
    kind: u8,
    timestamp_us: u64,
    x: f32,
    y: f32,
    z: f32,
) -> i32 {
    ffi_catch!(-1, || {
        let event = VibeCGamepadMotion {
            timestamp_us,
            x,
            y,
            z,
            controller_id: id,
            kind,
            reserved: 0,
        };
        if !event.valid() {
            return -1;
        }
        with_client(handle, |client, pads| {
            let Some(raw) = pads.motion(event) else {
                return 1;
            };
            match client.connection.send_datagram(raw) {
                Ok(()) => 0,
                Err(_) => -1,
            }
        })
    })
}

/// # Safety
/// `out` must point to a writable, aligned VibeCGamepadRumble for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pop_gamepad_rumble(
    handle: u64,
    out: *mut VibeCGamepadRumble,
) -> i32 {
    ffi_catch!(-1, || {
        if out.is_null() {
            return -1;
        }
        with_client(handle, |_, pads| {
            let Some(event) = pads.pop() else { return 0 };
            unsafe { out.write(event) };
            1
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_gamepad_capabilities(
    handle: u64,
    session: u64,
    id: u8,
    flags: u8,
) -> i32 {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else {
            return -1;
        };
        server
            .state
            .with_gamepads(None, Some(session), |pads, conn| pads.set(conn, id, flags))
            .unwrap_or(1)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_send_gamepad_rumble(
    handle: u64,
    session: u64,
    id: u8,
    low: u16,
    high: u16,
    duration_ms: u16,
) -> i32 {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else {
            return -1;
        };
        let event = VibeCGamepadRumble {
            low,
            high,
            duration_ms: if low | high == 0 { 0 } else { duration_ms },
            controller_id: id,
            reserved: 0,
        };
        if !event.valid() {
            return -1;
        }
        server
            .state
            .with_gamepads(None, Some(session), |pads, conn| pads.rumble(conn, event))
            .unwrap_or(1)
    })
}

/// # Safety
/// `out` must point to a writable, aligned VibeCGamepadMotion for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pop_gamepad_motion(
    handle: u64,
    session: u64,
    out: *mut VibeCGamepadMotion,
) -> i32 {
    ffi_catch!(-1, || {
        if out.is_null() {
            return -1;
        }
        let Some(server) = get_server(handle) else {
            return -1;
        };
        let event = server
            .state
            .with_gamepads(None, Some(session), |pads, _| pads.pop_motion());
        let Some(Some(event)) = event else { return 0 };
        unsafe { out.write(event) };
        1
    })
}
