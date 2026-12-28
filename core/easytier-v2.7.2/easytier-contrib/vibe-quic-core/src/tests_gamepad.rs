use crate::ffi::*;
use crate::gamepad::{Binding, ClientPads};
use crate::protocol::{PERM_ALL_DEFAULT, PERM_INPUT};
use std::ffi::CString;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

// Keep these values independent of the codec to exercise the published C ABI.
const RUMBLE: u8 = 1;
const ACCEL: u8 = 2;
const GYRO: u8 = 4;
const REMOVED: u8 = 8;
const ALL: u8 = RUMBLE | ACCEL | GYRO;

#[test]
fn rumble_cannot_restart_after_stop_revocation_unplug_or_reconnect() {
    let mut pads = ClientPads::default();
    pads.begin(42);
    assert_eq!(pads.configure(2, RUMBLE), 0);
    let key = Binding {
        session: 42,
        generation: 1,
        revision: 1,
    };
    let grant = key.header(1, 2, RUMBLE, 20);
    pads.receive_grant(&grant[..19]);
    pads.receive_grant(&key.header(1, 2, ALL, 20));
    assert_eq!(pads.allowed(2), 0);
    pads.receive_grant(&grant);
    let stop = VibeCGamepadRumble {
        controller_id: 2,
        ..Default::default()
    };
    let run = VibeCGamepadRumble {
        low: 0x1234,
        high: 0xabcd,
        duration_ms: 500,
        ..stop
    };
    let wire = run.encode(key, u32::MAX);
    assert_eq!(&wire[..4], &[0x0c, 2, 0, 0]);
    assert_eq!(&wire[24..], &[0x34, 0x12, 0xcd, 0xab, 0xf4, 0x01]);
    pads.receive_rumble(&wire[..29]);
    pads.receive_rumble(&run.encode(key, 0));
    assert!(pads.pop().is_none());
    pads.receive_rumble(&wire);
    pads.receive_rumble(&stop.encode(key, 1));
    pads.receive_rumble(&wire);
    assert_eq!(pads.pop().unwrap().duration_ms, 0);
    assert!(pads.pop().is_none());

    let revoked = Binding { revision: 2, ..key };
    pads.receive_grant(&revoked.header(1, 2, 0, 20));
    pads.receive_grant(&grant);
    assert_eq!(pads.allowed(2), 0);
    assert_eq!(pads.pop().unwrap().duration_ms, 0);
    let restored = Binding { revision: 3, ..key };
    pads.receive_grant(&restored.header(1, 2, RUMBLE, 20));
    assert_eq!(pads.allowed(2), i32::from(RUMBLE));
    pads.receive_rumble(&run.encode(key, 2));
    assert!(pads.pop().is_none());
    let pulse = VibeCGamepadRumble {
        duration_ms: 1,
        ..run
    };
    pads.receive_rumble(&pulse.encode(restored, 1));
    std::thread::sleep(Duration::from_millis(2));
    assert_eq!(pads.pop().unwrap().duration_ms, 0);
    pads.receive_rumble(&run.encode(restored, 2));
    assert_eq!(pads.configure(2, REMOVED), 0);
    assert_eq!(pads.configure(2, RUMBLE), 0);
    pads.receive_grant(&grant);
    assert_eq!(pads.allowed(2), 0);
    assert!(pads.pop().is_none());
    pads.begin(43);
    assert_eq!(pads.configure(2, RUMBLE), 0);
    pads.receive_grant(&grant);
    assert_eq!(pads.allowed(2), 0);
}

#[test]
fn sensor_and_motor_limits_reject_bursts_but_never_delay_a_stop() {
    use crate::gamepad::{Rate, Sensor};
    let now = Instant::now();
    let mut sensor = Sensor::default();
    assert!(sensor.admit(10_000, now));
    assert!(!sensor.admit(20_000, now));
    assert!(sensor.admit(20_000, now + Duration::from_millis(8)));
    assert!(!sensor.admit(27_999, now + Duration::from_millis(16)));
    let mut motor = Rate::default();
    let run = VibeCGamepadRumble {
        low: 123,
        duration_ms: 100,
        ..Default::default()
    };
    assert!(motor.rumble(run, now));
    assert!(!motor.rumble(run, now));
    assert!(motor.rumble(VibeCGamepadRumble::default(), now));
    assert!(motor.rumble(run, now + Duration::from_millis(10)));
}

#[test]
fn motion_wire_rejects_invalid_bindings_types_and_axes() {
    let mut raw = [0u8; 40];
    raw[..4].copy_from_slice(&[0x0b, 15, 2, 0]);
    raw[4] = 1; // media session
    raw[12] = 2; // slot generation
    raw[16] = 3; // grant revision
    raw[20..28].copy_from_slice(&0x1_1234_5678_u64.to_le_bytes());
    raw[28..32].copy_from_slice(&(-1.25_f32).to_le_bytes());
    let (key, sample) = VibeCGamepadMotion::read(&raw).unwrap();
    assert_eq!((key.session, key.generation, key.revision), (1, 2, 3));
    assert_eq!(
        (
            sample.controller_id,
            sample.kind,
            sample.timestamp_us,
            sample.x
        ),
        (15, 2, 0x1_1234_5678, -1.25)
    );
    assert!(VibeCGamepadMotion::read(&raw[..39]).is_none());
    for (offset, value) in [(0, 0x0c), (1, 16), (2, 3), (3, 1), (4, 0), (12, 0), (16, 0)] {
        let mut bad = raw;
        bad[offset] = value;
        assert!(VibeCGamepadMotion::read(&bad).is_none());
    }
    for invalid in [f32::NAN, f32::NEG_INFINITY, 1000.] {
        raw[36..40].copy_from_slice(&invalid.to_le_bytes());
        assert!(VibeCGamepadMotion::read(&raw).is_none());
    }
}

#[track_caller]
fn wait_until(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !check() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for gamepad event"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn announce(server: u64, client: u64, id: u8, flags: u8) {
    assert_eq!(vibe_client_set_gamepad_capabilities(client, id, flags), 0);
    assert_eq!(vibe_client_gamepad_allowed_capabilities(client, id), 0);
    let axes = (i16::MIN, 124, -527, i16::MAX);
    let (lx, ly, rx, ry) = axes;
    assert_eq!(
        vibe_client_send_gamepad_state(client, id, 1, 0x4812, 13, 253, lx, ly, rx, ry),
        0
    );
    let mut ev = VibeCServerGamepadEvent::default();
    wait_until(|| unsafe { vibe_server_pop_gamepad_event(server, &mut ev) == 1 });
    assert_eq!((ev.controller_id, ev.reserved), (id, u32::from(flags)));
    assert_eq!((ev.button_flags, ev.lt, ev.rt), (0x4812, 13, 253));
    assert_eq!((ev.lx, ev.ly, ev.rx, ev.ry), axes);
}

#[test]
fn gamepad_extensions_follow_live_permissions_slot_and_media_session() {
    let (mut host_key, mut peer_key) = (null_mut(), null_mut());
    unsafe {
        let host = vibe_identity_generate(c"pad-host".as_ptr(), &mut host_key);
        let peer = vibe_identity_generate(c"pad-viewer".as_ptr(), &mut peer_key);
        let mut port = 0;
        let server =
            vibe_server_start_desktop(c"127.0.0.1:0".as_ptr(), host, c"pad".as_ptr(), &mut port);
        assert_eq!(
            vibe_server_set_desktop_media_capabilities(server, 1 << 16, 0, 10_000, 0),
            0
        );
        let authorize = |mask| assert_eq!(vibe_server_authorize_ed25519(server, peer_key, mask), 0);
        let addr = CString::new(format!("127.0.0.1:{port}")).unwrap();
        let open = || {
            let client = vibe_client_connect_and_launch_with_catalog(
                addr.as_ptr(),
                peer,
                host_key,
                1,
                1920,
                1080,
                6000,
                15000,
                cr#"{"videoProfiles":[{"codec":1}]}"#.as_ptr(),
                null_mut(),
            );
            let session = vibe_server_active_media_session_id(server);
            assert!((client as i64) > 0 && session != 0);
            (client, session)
        };
        authorize(PERM_ALL_DEFAULT);
        let (client, first) = open();
        let grant = |id, flags| vibe_server_set_gamepad_capabilities(server, first, id, flags);
        let allowed = |id| vibe_client_gamepad_allowed_capabilities(client, id);
        let sample =
            |id, kind, ts| vibe_client_send_gamepad_motion(client, id, kind, ts, -1.5, 2.25, 0.75);
        let shake = |id, ms| vibe_server_send_gamepad_rumble(server, first, id, 0xf012, 0x3410, ms);
        let mut motion = VibeCGamepadMotion::default();
        let mut rumble = VibeCGamepadRumble::default();

        assert_ne!(vibe_client_set_gamepad_capabilities(client, 16, ALL), 0);
        assert_ne!(
            vibe_client_set_gamepad_capabilities(client, 2, REMOVED | RUMBLE),
            0
        );
        assert_ne!(grant(2, GYRO), 0);
        assert_ne!(shake(2, 100), 0);
        announce(server, client, 2, GYRO | RUMBLE);
        assert_ne!(sample(2, 2, 100_000), 0);
        assert_ne!(grant(2, ALL), 0);
        assert_eq!(grant(2, GYRO), 0);
        wait_until(|| allowed(2) == i32::from(GYRO));
        assert_ne!(shake(2, 100), 0);
        assert_ne!(sample(2, 1, 100_000), 0);

        // The same snapshot sequence on a different slot must be independent.
        announce(server, client, 3, ALL);
        assert_eq!(grant(3, ALL), 0);
        wait_until(|| allowed(3) == i32::from(ALL));
        assert_ne!(sample(3, 3, 100_000), 0);
        assert_ne!(sample(3, 1, 0), 0);
        for invalid in [f32::NAN, f32::INFINITY] {
            assert_ne!(
                vibe_client_send_gamepad_motion(client, 3, 1, 100_000, 0., invalid, 0.),
                0
            );
        }
        for (id, kind) in [(2, 2), (3, 1), (3, 2)] {
            assert_eq!(sample(id, kind, 100_000), 0);
            wait_until(|| vibe_server_pop_gamepad_motion(server, first, &mut motion) == 1);
            assert_eq!(
                (motion.controller_id, motion.kind, motion.timestamp_us),
                (id, kind, 100_000)
            );
            assert_eq!((motion.x, motion.y, motion.z), (-1.5, 2.25, 0.75));
        }
        // Wait past the wall-clock throttle so these failures exercise sensor timestamps.
        std::thread::sleep(Duration::from_millis(12));
        for ts in [90_000, 100_000, 107_999] {
            assert_ne!(sample(3, 2, ts), 0);
        }
        assert_eq!(sample(3, 2, 120_000), 0);
        wait_until(|| vibe_server_pop_gamepad_motion(server, first, &mut motion) == 1);
        assert_eq!(motion.timestamp_us, 120_000);
        assert_ne!(shake(3, 501), 0);
        // No video is produced by this host. Grants, pulses and stops must
        // wake an idle consumer while remaining distinct from video.
        let ready = crate::get_client(client).unwrap().video_ready.clone();
        let expect_feedback = || {
            assert_eq!(
                ready.wait_event(Duration::from_secs(1)),
                crate::video_signal::Wake::Feedback
            );
        };
        expect_feedback();
        assert_eq!(shake(3, 500), 0);
        expect_feedback();
        wait_until(|| vibe_client_pop_gamepad_rumble(client, &mut rumble) == 1);
        assert_eq!(
            (rumble.controller_id, rumble.low, rumble.high),
            (3, 0xf012, 0x3410)
        );
        assert!((1..=500).contains(&rumble.duration_ms));
        assert_eq!(
            vibe_server_send_gamepad_rumble(server, first, 3, 0, 0, 0),
            0
        );
        expect_feedback();
        wait_until(|| vibe_client_pop_gamepad_rumble(client, &mut rumble) == 1);
        assert_eq!((rumble.low, rumble.high, rumble.duration_ms), (0, 0, 0));

        // Drop the unplug datagram: advance the client's generation but only
        // transmit the new pad's first snapshot, with identical capabilities.
        let mut ev = VibeCServerGamepadEvent::default();
        assert_eq!(vibe_client_set_gamepad_capabilities(client, 2, REMOVED), 0);
        assert_eq!(
            vibe_client_set_gamepad_capabilities(client, 2, GYRO | RUMBLE),
            0
        );
        assert_eq!(
            vibe_client_send_gamepad_state(client, 2, 1, 0x2000, 3, 4, 5, 6, 7, 8),
            0
        );
        wait_until(|| vibe_server_pop_gamepad_event(server, &mut ev) == 1);
        assert_eq!(
            ev,
            VibeCServerGamepadEvent {
                controller_id: 2,
                reserved: u32::from(REMOVED),
                ..Default::default()
            }
        );
        assert_ne!(grant(2, GYRO | RUMBLE), 0);
        assert_ne!(shake(2, 100), 0);
        assert_eq!(allowed(2), 0);
        assert_eq!(allowed(3), i32::from(ALL));
        assert_eq!(vibe_server_pop_gamepad_event(server, &mut ev), 1);
        assert_eq!(
            (ev.controller_id, ev.reserved),
            (2, u32::from(GYRO | RUMBLE))
        );
        assert_eq!((ev.button_flags, ev.lt, ev.rt), (0x2000, 3, 4));
        assert_eq!((ev.lx, ev.ly, ev.rx, ev.ry), (5, 6, 7, 8));
        assert_eq!(vibe_server_pop_gamepad_event(server, &mut ev), 0);
        assert_eq!(grant(2, GYRO), 0);
        wait_until(|| allowed(2) == i32::from(GYRO));

        assert_eq!(vibe_client_set_gamepad_capabilities(client, 2, REMOVED), 0);
        assert_eq!(allowed(2), 0);
        assert_eq!(
            vibe_client_send_gamepad_state(client, 2, 2, 0, 0, 0, 0, 0, 0, 0),
            0
        );
        wait_until(|| vibe_server_pop_gamepad_event(server, &mut ev) == 1);
        assert_eq!(
            (ev.controller_id, ev.button_flags, ev.reserved),
            (2, 0, u32::from(REMOVED))
        );
        assert_ne!(grant(2, GYRO), 0);
        assert_eq!(allowed(3), i32::from(ALL));

        authorize(PERM_ALL_DEFAULT & !PERM_INPUT);
        wait_until(|| allowed(3) == 0);
        assert_eq!(vibe_server_active_media_session_id(server), first);
        assert_eq!(vibe_server_pop_gamepad_event(server, &mut ev), 1);
        assert_eq!(
            (ev.controller_id, ev.button_flags, ev.reserved),
            (3, 0, u32::from(REMOVED))
        );
        assert_eq!(vibe_client_pop_gamepad_rumble(client, &mut rumble), 1);
        assert_eq!((rumble.controller_id, rumble.duration_ms), (3, 0));
        assert_ne!(grant(3, ALL), 0);
        assert_ne!(shake(3, 100), 0);
        assert_ne!(sample(3, 1, 150_000), 0);
        authorize(PERM_ALL_DEFAULT);
        assert_ne!(grant(3, ALL), 0);
        vibe_client_close(client);

        // Reuse the same identity and slot. A delayed host callback still owns only "first".
        let (next, second) = open();
        assert_ne!(first, second);
        announce(server, next, 3, ALL);
        assert_ne!(grant(3, ALL), 0);
        assert_eq!(
            vibe_server_set_gamepad_capabilities(server, second, 3, ALL),
            0
        );
        wait_until(|| vibe_client_gamepad_allowed_capabilities(next, 3) == i32::from(ALL));
        assert_ne!(shake(3, 100), 0);
        assert_eq!(vibe_client_pop_gamepad_rumble(next, &mut rumble), 0);
        assert_eq!(
            vibe_server_pop_gamepad_motion(server, second, &mut motion),
            0
        );
        vibe_client_close(next);
        vibe_server_stop(server);
        vibe_identity_destroy(host);
        vibe_identity_destroy(peer);
        vibe_free_string(host_key);
        vibe_free_string(peer_key);
    }
}
