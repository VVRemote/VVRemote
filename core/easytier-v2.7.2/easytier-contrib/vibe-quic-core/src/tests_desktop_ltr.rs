use crate::media_caps::{
    CODEC_AV1, CODEC_H264, CODEC_HEVC, MediaCapabilityCatalog, negotiate_media_capabilities,
};

#[test]
fn desktop_encoder_keeps_zero_ltr_slots_across_codec_probes() {
    let mut public_key = std::ptr::null_mut();
    let mut port = 0;
    let identity = unsafe { crate::vibe_identity_generate(c"desktop".as_ptr(), &mut public_key) };
    let handle = unsafe {
        crate::vibe_server_start_desktop(
            c"127.0.0.1:0".as_ptr(),
            identity,
            c"desktop".as_ptr(),
            &mut port,
        )
    };
    let server = crate::get_server(handle).unwrap();
    let client = MediaCapabilityCatalog::default_desktop_host_catalog();
    let verify = |codec| {
        let boot = server.state.bootstrap.read().unwrap();
        assert!(!boot.capabilities.ltr_frame_repair_capable);
        let catalog = boot.capabilities.media_catalog.as_ref().unwrap();
        assert_eq!(catalog.max_ltr_slots, 0);
        assert!(catalog.slice_caps.is_empty());
        for peer in [None, Some(&client)] {
            let (video, _) = negotiate_media_capabilities(
                catalog, peer, 1920, 1080, 6000, codec, false, false,
            );
            assert_eq!(video.active_ltr_slots, 0);
        }
    };
    verify(CODEC_H264);
    assert_eq!(crate::vibe_server_set_avc_sdr_only(handle), 0);
    verify(CODEC_H264);
    for codec in [CODEC_AV1, CODEC_HEVC, CODEC_H264] {
        let options = 0xff | (1 << (codec - 1 + 16));
        assert_eq!(crate::vibe_server_set_performance_options(handle, options), 0);
        verify(codec);
    }
    crate::vibe_server_stop(handle);
    crate::vibe_identity_destroy(identity);
    crate::vibe_free_string(public_key);
}

#[test]
fn server_encoder_ltr_slots_toggle_synchronizes_capabilities_and_tracker() {
    let mut public_key = std::ptr::null_mut();
    let mut port = 0;
    let identity = unsafe { crate::vibe_identity_generate(c"desktop-ltr".as_ptr(), &mut public_key) };
    let handle = unsafe {
        crate::vibe_server_start_desktop(
            c"127.0.0.1:0".as_ptr(),
            identity,
            c"desktop-ltr".as_ptr(),
            &mut port,
        )
    };
    let server = crate::get_server(handle).unwrap();
    assert_eq!(server.state.gcc.lock().unwrap().ltr_tracker.active_slots(), 0);

    // Registering an LTR-capable encoder (e.g. NVENC/AMF with 2 slots) enables LTR slots.
    assert_eq!(crate::ffi_server_io::vibe_server_set_encoder_ltr_slots(handle, 2), 0);
    {
        let boot = server.state.bootstrap.read().unwrap();
        assert!(boot.capabilities.ltr_frame_repair_capable);
        assert_eq!(boot.capabilities.media_catalog.as_ref().unwrap().max_ltr_slots, 2);
    }
    assert_eq!(server.state.gcc.lock().unwrap().ltr_tracker.active_slots(), 2);

    // Switching back to a non-LTR encoder (e.g. avcodec/stage-worker) disables LTR cleanly.
    assert_eq!(crate::ffi_server_io::vibe_server_set_encoder_ltr_slots(handle, 0), 0);
    {
        let boot = server.state.bootstrap.read().unwrap();
        assert!(!boot.capabilities.ltr_frame_repair_capable);
        assert_eq!(boot.capabilities.media_catalog.as_ref().unwrap().max_ltr_slots, 0);
    }
    assert_eq!(server.state.gcc.lock().unwrap().ltr_tracker.active_slots(), 0);

    crate::vibe_server_stop(handle);
    crate::vibe_identity_destroy(identity);
    crate::vibe_free_string(public_key);
}
