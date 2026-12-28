use crate::audio_duplex::{AudioUplinkMicHeader, MIC_FLAG_CODEC_G711_VM};
use crate::protocol::{PERM_ALL_DEFAULT, PERM_MIC_UPLINK};
use crate::*;
use std::ffi::{CStr, CString};
use std::time::{Duration, Instant};

#[test]
fn stale_or_early_microphone_notices_never_revive_a_revoked_grant() {
    let mic = crate::server_mic::ClientMic::default();
    mic.receive_stop(&7u64.to_le_bytes());
    mic.begin(7);
    assert!(!mic.active());
    mic.begin(9);
    mic.receive_stop(&7u64.to_le_bytes());
    mic.receive_stop(&[9u8; 7]);
    assert!(mic.active());
    mic.receive_stop(&9u64.to_le_bytes());
    mic.receive_stop(&7u64.to_le_bytes());
    assert!(!mic.active());
    mic.begin(0);
    assert!(!mic.active());
}

fn wait_until(check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !check() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn microphone_requires_device_request_grant_and_live_owner() {
    let mut server_pin = std::ptr::null_mut();
    let mut viewer_pin = std::ptr::null_mut();
    unsafe {
        let host = vibe_identity_generate(c"mic-host".as_ptr(), &mut server_pin);
        let viewer = vibe_identity_generate(c"mic-viewer".as_ptr(), &mut viewer_pin);
        let mut port = 0;
        let handle =
            vibe_server_start_desktop(c"127.0.0.1:0".as_ptr(), host, c"mic".as_ptr(), &mut port);
        let server = get_server(handle).unwrap();
        let configure = |enabled| {
            assert_eq!(
                vibe_server_set_desktop_media_capabilities(handle, 1 << 16, 0, 10_000, enabled),
                0
            );
        };
        let authorize =
            |mask| assert_eq!(vibe_server_authorize_ed25519(handle, viewer_pin, mask), 0);
        authorize(PERM_ALL_DEFAULT);
        let ep = CString::new(format!("127.0.0.1:{port}")).unwrap();
        let open = |catalog: &CStr| {
            let stream = vibe_client_connect_and_launch_with_catalog(
                ep.as_ptr(),
                viewer,
                server_pin,
                1,
                1920,
                1080,
                6000,
                15000,
                catalog.as_ptr(),
                std::ptr::null_mut(),
            );
            assert!((stream as i64) > 0);
            stream
        };
        let request = cr#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#;
        let passive = cr#"{"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#;
        let opus = cr#"{"requestMicUplink":true,"supportsDuplexMicOpus":true,"videoProfiles":[{"codec":1}]}"#;
        let mut vm = [0xff; 164];
        vm[..4].copy_from_slice(&[b'V', b'M', 0xe0, 1]);
        let send = |stream| vibe_client_send_uplink_mic(stream, 1, 1, 0, 0, vm.as_ptr(), vm.len());
        for (available, catalog) in [(0, request), (1, passive), (1, opus)] {
            configure(available);
            let stream = open(catalog);
            assert_eq!(vibe_client_mic_uplink_active(stream), 0);
            assert_eq!(vibe_server_mic_uplink_session(handle), 0);
            assert_ne!(send(stream), 0);
            // A sender bypassing its own UI still cannot enqueue unnegotiated voice.
            let owner = server.state.streaming_client().unwrap();
            let hdr = AudioUplinkMicHeader {
                mic_seq: 1,
                flags: MIC_FLAG_CODEC_G711_VM,
                tw_seq: 1,
                client_capture_ts_us: 1,
                render_ref_audio_seq: 0,
                acoustic_echo_delay_us: 0,
            };
            server
                .state
                .ingest_mic(owner.conn.stable_id(), hdr.encode(&vm));
            assert!(server.state.recent_uplink_mic.lock().unwrap().is_empty());
            vibe_client_close(stream);
        }
        let stream = open(request);
        let first = vibe_server_mic_uplink_session(handle);
        assert_ne!(first, 0);
        assert_eq!(send(stream), 0);
        wait_until(|| !server.state.recent_uplink_mic.lock().unwrap().is_empty());
        authorize(PERM_ALL_DEFAULT & !PERM_MIC_UPLINK);
        wait_until(|| vibe_client_mic_uplink_active(stream) == 0);
        assert_eq!(vibe_server_mic_uplink_session(handle), 0);
        assert_eq!(vibe_server_active_media_session_id(handle), first);
        assert!(server.state.recent_uplink_mic.lock().unwrap().is_empty());
        authorize(PERM_ALL_DEFAULT);
        assert_ne!(send(stream), 0);
        vibe_client_close(stream);

        let next = open(request);
        let second = vibe_server_mic_uplink_session(handle);
        assert_ne!(second, first);
        assert_eq!(send(next), 0);
        wait_until(|| server.pop_latest_uplink_mic().is_some());
        assert_ne!(vibe_server_mic_device_lost(handle, first), 0);
        assert_eq!(vibe_server_mic_uplink_session(handle), second);
        assert_eq!(vibe_server_mic_device_lost(handle, second), 0);
        wait_until(|| vibe_client_mic_uplink_active(next) == 0);
        assert_eq!(vibe_server_mic_uplink_session(handle), 0);
        vibe_client_close(next);
        let absent = open(request);
        assert_eq!(vibe_client_mic_uplink_active(absent), 0);
        vibe_client_close(absent);
        extern "C" fn unplugged() -> u8 {
            0
        }
        configure(1);
        assert_eq!(vibe_server_set_mic_probe(handle, Some(unplugged)), 0);
        let unplugged_stream = open(request);
        assert_eq!(vibe_client_mic_uplink_active(unplugged_stream), 0);
        assert_eq!(vibe_server_mic_uplink_session(handle), 0);
        vibe_client_close(unplugged_stream);
        vibe_server_stop(handle);
        vibe_identity_destroy(host);
        vibe_identity_destroy(viewer);
        vibe_free_string(server_pin);
        vibe_free_string(viewer_pin);
    }
}
