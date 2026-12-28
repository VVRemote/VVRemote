use super::*;
use std::sync::{Arc, Weak};
use std::task::Wake;

#[test]
fn inbound_client_wakers_allocate_only_for_parked_overflow() {
    let mut cx = Context::from_waker(Waker::noop());
    let packet = Bytes::from_static(b"frame");
    for (clients, parked) in [(1, 0usize), (1, 1), (4, 4), (24, 0), (24, 4), (24, 24)] {
        let queue = InboundVspQueue::new();
        let mut ids = Vec::new();
        for _ in 0..clients {
            let id = queue.open_client_sub();
            queue.bind_client_sub_peer(id, 7);
            ids.push(id);
        }
        for _ in 0..1024 {
            for &id in &ids[..parked] {
                assert!(queue.poll_pop_client_sub(id, &mut cx).is_pending());
            }
            let wakes = queue.enqueue_clients(7, 1, packet.clone()).unwrap();
            // Vec<Waker> has no allocation at zero capacity. Measure only
            // waker storage, independently of the payload and receive rings.
            assert_eq!(wakes.overflow.capacity() == 0, parked <= 4);
            assert_eq!(wakes.overflow.len(), parked.saturating_sub(4));
            assert_eq!(wakes.inline.iter().flatten().count(), parked.min(4));
            wakes.wake();
            for &id in &ids {
                assert_eq!(
                    queue.poll_pop_client_sub(id, &mut cx),
                    Poll::Ready(Some((7, 1, packet.clone())))
                );
            }
        }
        assert_eq!(queue.rx_frames.load(Ordering::Relaxed), 1024);
        assert_eq!(queue.rx_dropped.load(Ordering::Relaxed), 0);
    }
}

struct CheckWake {
    queue: Weak<InboundVspQueue>,
    count: AtomicUsize,
}

impl Wake for CheckWake {
    fn wake(self: Arc<Self>) {
        let queue = self.queue.upgrade().unwrap();
        assert!(queue.client_subs.try_lock().is_ok());
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn inbound_fanout_wakes_every_waiter_after_unlock() {
    let queue = Arc::new(InboundVspQueue::new());
    let mut listeners = Vec::new();
    for peer in [7; 17].into_iter().chain([8]) {
        let id = queue.open_client_sub();
        queue.bind_client_sub_peer(id, peer);
        let listener = Arc::new(CheckWake {
            queue: Arc::downgrade(&queue),
            count: AtomicUsize::new(0),
        });
        let waker = Waker::from(listener.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(queue.poll_pop_client_sub(id, &mut cx).is_pending());
        listeners.push((peer, id, listener));
    }
    let packet = Bytes::from_static(b"frame");
    queue.push(7, 2, packet.clone());
    queue.push(7, 3, packet.clone());
    queue.push(9, 4, packet.clone());
    let mut cx = Context::from_waker(Waker::noop());
    for (peer, id, listener) in listeners {
        if peer == 8 {
            assert_eq!(listener.count.load(Ordering::Relaxed), 0);
            assert!(queue.poll_pop_client_sub(id, &mut cx).is_pending());
            continue;
        }
        assert_eq!(listener.count.load(Ordering::Relaxed), 1);
        for epoch in [2, 3] {
            assert_eq!(
                queue.poll_pop_client_sub(id, &mut cx),
                Poll::Ready(Some((7, epoch, packet.clone())))
            );
        }
    }
    assert_eq!(queue.poll_pop(&mut cx), Poll::Ready(Some((9, 4, packet))));
    assert!(queue.poll_pop(&mut cx).is_pending());
}
