//! A batch owns all stream futures. No spawned task can outlive the FFI progress callback.
use super::TRANSFER_CANCELLED;
use std::future::{Future, poll_fn};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::task::Poll;

pub(super) const BATCH_STREAM_CONCURRENCY: usize = 8;

pub(super) struct BatchProgress<'a> {
    callback: &'a (dyn Fn(u64, u64) -> i32 + Sync),
    bytes: AtomicU64,
    peak: AtomicU64,
    stop: AtomicI32,
}

impl<'a> BatchProgress<'a> {
    pub(super) fn new(callback: &'a (dyn Fn(u64, u64) -> i32 + Sync)) -> Self {
        Self {
            callback,
            bytes: 0.into(),
            peak: 0.into(),
            stop: 0.into(),
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
    pub(super) fn high_water(&self) -> u64 {
        self.peak.load(Ordering::Relaxed)
    }
    pub(super) fn add(&self, n: u64) {
        let total = self.bytes.fetch_add(n, Ordering::Relaxed) + n;
        self.peak.fetch_max(total, Ordering::Relaxed);
    }

    // On a changed source the next attempt starts over. Count its bytes only once.
    pub(super) fn rollback(&self, n: u64) {
        self.bytes.fetch_sub(n, Ordering::Relaxed);
    }

    pub(super) fn report(&self, total: u64) -> i32 {
        let stop = self.stop.load(Ordering::Relaxed);
        if stop != 0 {
            return stop;
        }
        let status = (self.callback)(self.high_water(), total);
        self.stop.store(status, Ordering::Relaxed);
        status
    }

    pub(super) fn check(&self, total: u64) -> Result<(), String> {
        if self.report(total) == 0 {
            Ok(())
        } else {
            Err(TRANSFER_CANCELLED.into())
        }
    }
}

// Poll at most eight borrowed streams. On failure stop scheduling and drain the
// active operations so their disk writes and ABORT/FIN acknowledgements finish.
pub(super) async fn run_bounded<I, F, T>(
    jobs: impl IntoIterator<Item = I>,
    batch: &BatchProgress<'_>,
    mut work: impl FnMut(I) -> F,
) -> Result<Option<T>, String>
where
    F: Future<Output = Result<T, String>>,
{
    let mut waiting = jobs.into_iter().enumerate();
    let mut active = Vec::with_capacity(BATCH_STREAM_CONCURRENCY);
    let mut first = None;
    let mut failure = None;
    loop {
        while failure.is_none() && active.len() < BATCH_STREAM_CONCURRENCY {
            let Some((idx, item)) = waiting.next() else {
                break;
            };
            active.push((idx, Box::pin(work(item))));
        }
        if active.is_empty() {
            return match failure {
                None => Ok(first),
                Some(error) => Err(error),
            };
        }
        let (slot, result) = poll_fn(|cx| {
            for (slot, (_, job)) in active.iter_mut().enumerate() {
                if let Poll::Ready(result) = job.as_mut().poll(cx) {
                    return Poll::Ready((slot, result));
                }
            }
            Poll::Pending
        })
        .await;
        let (idx, _) = active.swap_remove(slot);
        match result {
            Ok(saved) if idx == 0 => first = Some(saved),
            Err(error) if failure.is_none() => {
                let stop = if error.starts_with("ERR:3:") { 1 } else { 2 };
                // An explicit cancellation or pause takes priority over this fallback.
                let _ = batch
                    .stop
                    .compare_exchange(0, stop, Ordering::Relaxed, Ordering::Relaxed);
                failure = Some(error);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::task::{Context, Waker};

    #[test]
    fn concurrent_retry_counts_logical_bytes_once_and_latches_stop_reason() {
        for stop in [1, 2] {
            let callback = |done, _| if done >= 100 { stop } else { 0 };
            let batch = BatchProgress::new(&callback);
            batch.add(50);
            batch.add(30);
            batch.rollback(50);
            assert_eq!(batch.bytes(), 30);
            assert_eq!(batch.high_water(), 80);
            assert_eq!(batch.report(100), 0);
            batch.add(70);
            assert_eq!(batch.report(100), stop);
            batch.rollback(70);
            assert_eq!(batch.report(100), stop);
            assert_eq!(batch.check(100).unwrap_err(), TRANSFER_CANCELLED);
        }
    }

    #[test]
    fn streams_fill_the_limit_and_drain_on_the_first_error() {
        for fail in [false, true] {
            let batch = BatchProgress::new(&|_, _| 0);
            let started = Cell::new(0);
            let drained = Cell::new(0);
            let released = Cell::new(false);
            let (tracker, count, ready) = (&batch, &drained, &released);
            let mut work = std::pin::pin!(run_bounded(0..25, &batch, |id| {
                started.set(started.get() + 1);
                async move {
                    poll_fn(|_| {
                        if ready.get() {
                            Poll::Ready(())
                        } else {
                            Poll::Pending
                        }
                    })
                    .await;
                    count.set(count.get() + 1);
                    if fail && id == 0 {
                        return Err("ERR:3:missing".into());
                    }
                    tracker.check(0)?;
                    Ok(id)
                }
            }));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(work.as_mut().poll(&mut cx).is_pending());
            assert_eq!(started.get(), BATCH_STREAM_CONCURRENCY);
            released.set(true);
            let outcome = work.as_mut().poll(&mut cx);
            if fail {
                assert_eq!(outcome, Poll::Ready(Err("ERR:3:missing".into())));
                assert_eq!(started.get(), BATCH_STREAM_CONCURRENCY);
            } else {
                assert_eq!(outcome, Poll::Ready(Ok(Some(0))));
                assert_eq!(started.get(), 25);
            }
            assert_eq!(drained.get(), started.get());
        }
    }
}
