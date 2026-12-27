use super::*;
use crate::dgram_input::{
    CONTROLLER_ID_KEYBOARD_MOUSE, POINTER_HAS_WHEEL_RX_RY, POINTER_MODE_ABSOLUTE,
};
use crate::server_input::TrackInputAccumulator;

fn sample(seq: u32, at: u64) -> Sample {
    Sample {
        packet: InputSnapshotPacket {
            input_seq: seq,
            client_ts_us: at,
            controller_id: CONTROLLER_ID_KEYBOARD_MOUSE,
            pointer_mode_and_mods: POINTER_HAS_WHEEL_RX_RY,
            accum_mouse_x: seq as i32,
            ..Default::default()
        },
        at,
    }
}

#[test]
fn burst_preserves_relative_totals_wraparound_and_last_original_sequence() {
    let mut window = Window::default();
    let mut server = TrackInputAccumulator::new();
    let mut sent = 0;
    for i in 0..=8001u32 {
        let mut movement = sample((u32::MAX - 2).wrapping_add(i), u64::from(i) * 125);
        movement.packet.accum_mouse_x = (i32::MAX - 2).wrapping_add(i as i32);
        movement.packet.accum_mouse_y = -(i as i32);
        match window.offer(movement, false) {
            Action::Send { preceding } => {
                assert!(preceding.is_none());
                assert_eq!(i % 8, 0);
                assert!(server.ingest_snapshot(&movement.packet).0);
                sent += 1;
            }
            Action::Wake => assert_eq!(i % 8, 1),
            Action::Merged => assert!(i % 8 >= 2),
        }
    }
    assert_eq!(sent, 1001);
    let tail = window.finish().unwrap();
    assert_eq!(tail.packet.input_seq, 7998);
    assert_eq!(tail.packet.client_ts_us, 1_000_125);
    assert!(server.ingest_snapshot(&tail.packet).0);
    assert_eq!(server.take_pointer_delta(), (8001, -8001));
    assert!(window.finish().is_none());
}

#[test]
fn high_refresh_and_regular_polling_never_wait_for_a_worker() {
    for interval in [1000, 2000, 4166, 6944, 8333] {
        let mut window = Window::default();
        for i in 1..=1000 {
            let movement = sample(i, u64::from(i) * interval);
            assert!(matches!(
                window.offer(movement, false),
                Action::Send { preceding: None }
            ));
        }
        assert!(window.finish().is_none());
    }
}

#[test]
fn every_non_motion_transition_flushes_the_preceding_position_first() {
    let changes: [fn(&mut InputSnapshotPacket); 11] = [
        |p| p.button_flags = 1,
        |p| p.rx = 120,
        |p| p.ry = -120,
        |p| p.pointer_mode_and_mods |= POINTER_MODE_ABSOLUTE,
        |p| p.pointer_mode_and_mods ^= POINTER_HAS_WHEEL_RX_RY,
        |p| p.pointer_mode_and_mods |= 4,
        |p| p.track_id = 2,
        |p| p.controller_id = 0,
        |p| p.edge_count = 1,
        |p| p.input_seq = 2,
        |p| p.input_seq = 7,
    ];
    for change in changes {
        let mut window = Window::default();
        window.offer(sample(1, 0), false);
        assert!(matches!(window.offer(sample(2, 5), false), Action::Wake));
        assert!(matches!(window.offer(sample(3, 6), false), Action::Merged));
        let mut next = sample(4, 7);
        change(&mut next.packet);
        let Action::Send {
            preceding: Some(tail),
        } = window.offer(next, false)
        else {
            panic!("lost a state transition or its preceding motion");
        };
        assert_eq!(tail.packet, sample(3, 6).packet);
        assert!(window.finish().is_none());
    }
}

#[test]
fn absolute_drag_release_wheel_reversal_and_ordered_keys_are_immediate() {
    let mut window = Window::default();
    let mut drag = sample(1, 0);
    drag.packet.pointer_mode_and_mods |= POINTER_MODE_ABSOLUTE;
    drag.packet.button_flags = 1;
    drag.packet.rx = 120;
    window.offer(drag, false);
    for seq in 2..=4 {
        drag.packet.input_seq = seq;
        drag.packet.accum_mouse_x = seq as i32 * 100;
        assert!(!matches!(window.offer(drag, false), Action::Send { .. }));
    }
    let mut up = drag;
    up.packet.input_seq = 5;
    up.packet.button_flags = 0;
    let Action::Send {
        preceding: Some(tail),
    } = window.offer(up, false)
    else {
        panic!("button release delayed");
    };
    assert_eq!(tail.packet, drag.packet);
    up.packet.input_seq = 6;
    up.packet.rx = 0;
    assert!(matches!(
        window.offer(up, false),
        Action::Send { preceding: None }
    ));
    up.packet.input_seq = 7;
    assert!(matches!(window.offer(up, false), Action::Wake));
    up.packet.input_seq = 8;
    assert!(matches!(
        window.offer(up, true),
        Action::Send { preceding: Some(_) }
    ));
    up.packet.input_seq = 9;
    assert!(matches!(
        window.offer(up, true),
        Action::Send { preceding: None }
    ));
    assert!(window.finish().is_none());
}

#[test]
fn session_clear_discards_only_its_own_deferred_sample() {
    let a = PointerDispatch::default();
    let b = PointerDispatch::default();
    for slot in [&a, &b] {
        let mut state = slot.window.lock().unwrap();
        state.offer(sample(1, 0), false);
        state.offer(sample(2, 100), false);
    }
    a.clear();
    let mut state = a.window.lock().unwrap();
    assert!(state.finish().is_none());
    assert!(matches!(
        state.offer(sample(3, 200), false),
        Action::Send { preceding: None }
    ));
    assert_eq!(
        b.window.lock().unwrap().finish().unwrap().packet.input_seq,
        2
    );
}
