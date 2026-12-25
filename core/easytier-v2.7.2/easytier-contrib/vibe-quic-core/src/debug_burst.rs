//! Passive per-peer QUIC transmit aggregates. No packet contents are retained.
use std::net::SocketAddr;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

#[derive(Default)]
struct Bin {
    number: u64,
    bytes: u64,
    peak: u64,
}
impl Bin {
    fn add(&mut self, bucket: u64, bytes: u64) {
        if self.number != bucket {
            self.number = bucket;
            self.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.peak = self.peak.max(self.bytes);
    }
    fn take(&mut self, ms: u64) -> u32 {
        let peak = std::mem::take(&mut self.peak);
        (peak.saturating_mul(8) / ms).min(u32::MAX as u64) as u32
    }
}

struct Active {
    peer: SocketAddr,
    start: Instant,
    short: Bin,
    long: Bin,
    max_datagram: usize,
}

#[derive(Default)]
pub(crate) struct BurstMeter {
    enabled: AtomicBool,
    active: Mutex<Option<Active>>,
}

impl BurstMeter {
    #[inline]
    pub fn record(&self, peer: SocketAddr, bytes: usize, segment: Option<usize>) {
        if self.enabled.load(Ordering::Relaxed) {
            self.observe(peer, bytes, segment);
        }
    }

    #[inline(never)]
    fn observe(&self, peer: SocketAddr, bytes: usize, segment: Option<usize>) {
        let Ok(mut g) = self.active.try_lock() else {
            return;
        };
        let Some(a) = g.as_mut() else { return };
        if peer.port() != a.peer.port() || peer.ip().to_canonical() != a.peer.ip().to_canonical() {
            return;
        }
        let ms = a.start.elapsed().as_millis() as u64;
        a.short.add(ms / 10, bytes as u64);
        a.long.add(ms / 100, bytes as u64);
        a.max_datagram = a.max_datagram.max(segment.unwrap_or(bytes).min(bytes));
    }

    pub fn sample(&self, peer: SocketAddr) -> Option<(u32, u32, u32)> {
        let mut g = self.active.lock().unwrap();
        if let Some(a) = g.as_mut()
            && a.peer == peer
        {
            return Some((
                a.short.take(10),
                a.long.take(100),
                std::mem::take(&mut a.max_datagram) as u32,
            ));
        }
        *g = Some(Active {
            peer,
            start: Instant::now(),
            short: Bin::default(),
            long: Bin::default(),
            max_datagram: 0,
        });
        self.enabled.store(true, Ordering::Release);
        None
    }

    pub fn stop(&self) {
        let mut guard = self.active.lock().unwrap();
        self.enabled.store(false, Ordering::Release);
        *guard = None;
    }
}

#[test]
fn packet_burst_meter_is_scoped_and_counts_segments_in_bytes() {
    let mut bin = Bin::default();
    bin.add(1, 30_000);
    bin.add(1, 50_000);
    bin.add(2, 5_000);
    assert_eq!(bin.take(10), 64_000);
    let meter = BurstMeter::default();
    let peer = "127.0.0.1:55500".parse().unwrap();
    assert!(meter.sample(peer).is_none());
    meter.record("127.0.0.1:55501".parse().unwrap(), 15_000, None);
    meter.record(peer, 12_000, Some(1200));
    assert_eq!(meter.sample(peer), Some((9600, 960, 1200)));
    meter.stop();
    assert!(meter.sample(peer).is_none());
}
