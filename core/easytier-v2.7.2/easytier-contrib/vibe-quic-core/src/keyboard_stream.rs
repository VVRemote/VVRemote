//! Ordered keyboard transitions. The mouse keeps its cumulative datagrams.
//! A held key is leased, so disconnects also stop native typematic repeat.
use crate::dgram_input::InputEdgeEvent;
use crate::server::VibeServerState;
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::mpsc;

pub(crate) const CHANNEL: &str = "vsp.keyboard.v1";
const REFRESH: Duration = Duration::from_millis(60);
const LEASE: Duration = Duration::from_millis(225);
const UP: u8 = 0;
const DOWN: u8 = 1;
const KEEP: [u8; 4] = [0, 2, 0, 0];
const CLEAR: [u8; 4] = [0, 3, 0, 0];
type Held = HashSet<(u8, u16)>;

#[derive(Debug)]
pub(crate) struct KeyboardSender {
    tx: mpsc::Sender<[u8; 4]>,
    overflow: Arc<AtomicBool>,
}

impl KeyboardSender {
    pub(crate) fn new(conn: quinn::Connection) -> Self {
        let (tx, rx) = mpsc::channel(256);
        let overflow = Arc::new(AtomicBool::new(false));
        tokio::spawn(send_loop(conn, rx, overflow.clone()));
        Self { tx, overflow }
    }

    fn enqueue(&self, record: [u8; 4]) -> bool {
        if self.tx.try_send(record).is_err() {
            self.overflow.store(true, Ordering::Release);
            return false;
        }
        true
    }

    pub(crate) fn send(&self, track: u8, down: bool, vk: u16) -> bool {
        let [lo, hi] = vk.to_le_bytes();
        self.enqueue([track, u8::from(down), lo, hi])
    }

    pub(crate) fn release_all(&self) {
        self.enqueue(CLEAR);
    }
}

async fn send_loop(
    conn: quinn::Connection,
    mut rx: mpsc::Receiver<[u8; 4]>,
    overflow: Arc<AtomicBool>,
) {
    let mut held = Held::new();
    let mut lane: Option<quinn::SendStream> = None;
    loop {
        // No stream, timer or network traffic for an idle keyboard.
        let mut record = tokio::select! {
            biased;
            _ = conn.closed() => break,
            event = rx.recv() => match event { Some(e) => e, None => break },
            _ = tokio::time::sleep(REFRESH), if !held.is_empty() => KEEP,
        };
        if overflow.swap(false, Ordering::AcqRel) {
            while rx.try_recv().is_ok() {}
            record = CLEAR;
        }
        if record == CLEAR {
            held.clear();
            if lane.is_none() {
                continue;
            }
        } else if record != KEEP {
            let key = (record[0], u16::from_le_bytes([record[2], record[3]]));
            if record[1] == DOWN {
                held.insert(key);
            } else {
                held.remove(&key);
            }
        }
        if lane.is_none() {
            let Ok(mut tx) = conn.open_uni().await else {
                break;
            };
            let _ = tx.set_priority(10);
            if crate::channels::write_channel_open_header(&mut tx, CHANNEL, 0)
                .await
                .is_err()
            {
                break;
            }
            lane = Some(tx);
        }
        if let Some(tx) = &mut lane
            && tx.write_all(&record).await.is_err()
        {
            break;
        }
    }
}

fn release(held: &mut Held, state: &VibeServerState, owner: usize) {
    if held.is_empty() {
        return;
    }
    let current = state.active_connection.read().unwrap();
    if current
        .as_ref()
        .is_some_and(|c| c.conn.stable_id() == owner)
    {
        let mut queue = state.recent_input_events.lock().unwrap();
        for (track, vk) in held.drain() {
            queue.push_keyboard(track, vk, false);
        }
    } else {
        held.clear();
    }
}

pub(crate) async fn receive(
    rx: &mut quinn::RecvStream,
    state: &VibeServerState,
    owner: usize,
) -> Result<(), String> {
    let mut held = Held::new();
    loop {
        let mut record = [0; 4];
        let result = {
            // Preserve a partial record across the watchdog timeout.
            let mut read = std::pin::pin!(rx.read_exact(&mut record));
            if held.is_empty() {
                read.await
            } else {
                match tokio::time::timeout(LEASE, &mut read).await {
                    Ok(done) => done,
                    Err(_) => {
                        release(&mut held, state, owner);
                        read.await
                    }
                }
            }
        };
        if result.is_err() {
            break;
        }
        if record == KEEP {
            continue;
        }
        if record == CLEAR {
            release(&mut held, state, owner);
            continue;
        }
        let [track, action, lo, hi] = record;
        let vk = InputEdgeEvent::normalize_vk_code(u16::from_le_bytes([lo, hi]));
        if vk == 0 || !matches!(action, UP | DOWN) {
            break;
        }
        let allowed = {
            let current = state.active_connection.read().unwrap();
            current.as_ref().is_some_and(|c| {
                c.conn.stable_id() == owner
                    && (c.permissions(state) & crate::protocol::PERM_INPUT) != 0
            })
        };
        if !allowed {
            break;
        }
        if action == DOWN {
            if held.len() >= 256 {
                break;
            }
            held.insert((track, vk));
        } else if !held.remove(&(track, vk)) {
            // A late UP after a lease expiry is redundant.
            continue;
        }
        state
            .recent_input_events
            .lock()
            .unwrap()
            .push_keyboard(track, vk, action == DOWN);
    }
    release(&mut held, state, owner);
    Ok(())
}
