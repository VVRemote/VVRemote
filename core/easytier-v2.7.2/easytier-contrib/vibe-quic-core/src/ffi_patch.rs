//! Synchronous bounded inputs, independent of codec ownership and lifetime.
use crate::desktop_patch::{MAX_MOVE_BYTES, MAX_PIXELS, RECT_HEADER};
use crate::{ffi_catch, get_client, get_server};
use std::ffi::c_int;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Bits 0..7 declare available features. Bits 16..18 are probed 8-bit hardware
/// codecs; bits 20..22 encode probed 10-bit HDR10 PQ hardware codecs (bit 21=HEVC,
/// bit 22=AV1). The controller alone supplies the requested options.
#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_set_performance_options(handle: u64, options: u32) -> c_int {
    ffi_catch!(-1, || {
        let Some(s) = get_server(handle) else {
            return -1;
        };
        // Older callers supply a hardware mask only. Keep the desktop
        // discriminator and do not assume a failed probe supports an old codec.
        let mut boot = s.state.bootstrap.write().unwrap();
        let desktop = s.state.performance_options.load(Ordering::Acquire)
            & crate::desktop_media::DESKTOP;
        let mask = (options >> 16) & 7;
        let hdr10_mask = (options >> 20) & 6;
        if mask != 0 || hdr10_mask != 0 || desktop != 0 {
            let caps = &mut boot.capabilities;
            caps.video_codecs_mask = mask | hdr10_mask;
            caps.hdr10_capable = hdr10_mask != 0;
            if let Some(catalog) = caps.media_catalog.as_mut() {
                let mut profiles: Vec<_> = (1..=3)
                    .filter(|c| mask & (1 << (c - 1)) != 0)
                    .map(crate::performance_options::profile)
                    .collect();
                for c in [crate::media_caps::CODEC_HEVC, crate::media_caps::CODEC_AV1] {
                    if hdr10_mask & (1 << (c - 1)) != 0 {
                        profiles.push(crate::performance_options::hdr10_profile(c));
                    }
                }
                catalog.video_profiles = profiles;
                catalog.dynamic_hdr = if hdr10_mask != 0 {
                    Some(crate::media_caps::DynamicHdrCap {
                        hdr10_static_st2086: true,
                        hdr10_plus_st2094_40: false,
                        dolby_vision_profiles_mask: 0,
                        prefer_out_of_band_sideband: false,
                    })
                } else {
                    None
                };
                catalog.slice_caps.clear();
            }
            for app in &mut boot.apps {
                app.hdr_supported = false;
            }
        }
        s.state.performance_options.store(
            (options & 0x6700ff) | crate::performance_options::HOST_PROBED | desktop,
            Ordering::Release,
        );
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_performance_plan(handle: u64, session: u64) -> u64 {
    ffi_catch!(0, || {
        let Some(s) = get_server(handle) else {
            return 0;
        };
        let Some(c) = s.state.streaming_client() else {
            return 0;
        };
        let plan = c.performance_plan.load(Ordering::Acquire);
        if session == 0 || c.media_session_id.load(Ordering::Acquire) != session {
            return 0;
        }
        plan
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_performance_plan(handle: u64) -> u64 {
    ffi_catch!(0, || {
        get_client(handle).map_or(0, |c| c.performance_plan.load(Ordering::Acquire))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_enable_desktop_patches(handle: u64, enable: u8) -> c_int {
    ffi_catch!(-1, || {
        let Some(s) = get_server(handle) else {
            return -1;
        };
        s.state.patch_enabled.store(enable != 0, Ordering::Release);
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_desktop_patch_limit(handle: u64, session: u64) -> usize {
    ffi_catch!(0, || {
        get_server(handle).map_or(0, |s| s.state.patch_limit(session))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_patch_presented(handle: u64, session: u64, base: u32) -> c_int {
    ffi_catch!(0, || {
        let Some(s) = get_server(handle) else {
            return 0;
        };
        s.state.streaming_client().is_some_and(|client| {
            client.media_session_id.load(Ordering::Acquire) == session
                && client.patches.is_presented(session, s.state.media_epoch.load(Ordering::Acquire), base)
        }) as c_int
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_patch_presented(handle: u64, base: u32, serial: u32) -> c_int {
    ffi_catch!(0, || {
        let Some(c) = get_client(handle) else {
            return 0;
        };
        let Some(data) = c.desktop_patches.receipt(base, serial) else {
            return 0;
        };
        c.connection.send_datagram(data).is_ok() as c_int
    })
}

/// Only positive results indicate admission. The caller keeps ownership of
/// both buffers and can reuse them immediately after the function returns.
/// # Safety
/// geometry points to six u16 fields and bgra to len readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_try_desktop_patch(
    handle: u64,
    session: u64,
    base: u32,
    geometry: *const u16,
    bgra: *const u8,
    len: usize,
    remaining_us: u32,
) -> usize {
    ffi_catch!(0, || {
        if geometry.is_null()
            || bgra.is_null()
            || len == 0
            || len > MAX_MOVE_BYTES
            || remaining_us == 0
        {
            return 0;
        }
        let deadline = Instant::now() + Duration::from_micros(remaining_us.into());
        let Some(s) = get_server(handle) else {
            return 0;
        };
        let bounds = unsafe { std::ptr::read_unaligned(geometry.cast::<[u16; 6]>()) };
        let data = unsafe { std::slice::from_raw_parts(bgra, len) };
        s.state.send_patch(session, base, &bounds, data, deadline)
    })
}

/// # Safety
/// out points to at least cap writable bytes. If non-null, serial points
/// to a writable u32. Only the latest matching update is returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_client_pop_desktop_patch(
    handle: u64,
    base: u32,
    out: *mut u8,
    cap: usize,
    serial: *mut u32,
) -> usize {
    ffi_catch!(0, || {
        if out.is_null() || cap < RECT_HEADER + 4 * MAX_PIXELS {
            return 0;
        }
        let Some(c) = get_client(handle) else {
            return 0;
        };
        let Some((id, patch)) = c.desktop_patches.take_with_serial(base) else {
            return 0;
        };
        if patch.len() > cap {
            return 0;
        }
        if !serial.is_null() {
            unsafe {
                std::ptr::write_unaligned(serial, id);
            }
        }
        unsafe {
            std::ptr::copy_nonoverlapping(patch.as_ptr(), out, patch.len());
        }
        patch.len()
    })
}
