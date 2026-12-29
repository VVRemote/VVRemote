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

    // All workers are polled by run_bounded on the same task. After the first
    // error, it polls every remaining worker again, even if QUIC never wakes
    // a pending read. Do not race filesystem futures against cancellation.
    pub(super) async fn network<T>(
        &self,
        operation: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let mut operation = std::pin::pin!(operation);
        poll_fn(|cx| {
            if self.stopped() != 0 {
                Poll::Ready(Err(TRANSFER_CANCELLED.into()))
            } else {
                operation.as_mut().poll(cx)
            }
        })
        .await
    }

    pub(super) fn cancel(&self) {
        // Preserve an earlier pause or a sibling's failure during drain.
        let _ = self
            .stop
            .compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed);
    }

    pub(super) fn stopped(&self) -> i32 {
        self.stop.load(Ordering::Relaxed)
    }

    pub(super) fn check(&self, total: u64) -> Result<(), String> {
        if self.report(total) == 0 {
            Ok(())
        } else {
            Err(TRANSFER_CANCELLED.into())
        }
    }
}

// Each stream accounts for the logical offset it has already reported.
// A failed attempt can be rolled back without changing the UI high-water mark.
pub(crate) struct UploadProgress<'a> {
    batch: &'a BatchProgress<'a>,
    total: u64,
    sent: u64,
}

impl<'a> UploadProgress<'a> {
    pub(super) fn new(batch: &'a BatchProgress<'a>, total: u64) -> Self {
        Self {
            batch,
            total,
            sent: 0,
        }
    }

    pub(super) fn rollback(self) {
        self.batch.rollback(self.sent);
    }

    pub(crate) fn report(&mut self, offset: u64) -> i32 {
        self.batch.add(offset.saturating_sub(self.sent));
        self.sent = offset;
        self.batch.report(self.total)
    }

    pub(crate) fn stopped(&self) -> i32 {
        self.batch.stopped()
    }

    pub(crate) async fn write_chunk(
        &self,
        write: impl Future<Output = Result<(), String>>,
    ) -> Result<(), String> {
        let mut write = std::pin::pin!(write);
        let result = self.batch.network(&mut write).await;
        if self.stopped() == 0 {
            return result;
        }
        // A frame may already be partially written. Finish this exact write
        // before sending ABORT or FIN. On timeout the caller drops the stream.
        tokio::time::timeout(std::time::Duration::from_secs(1), write)
            .await
            .map_err(|_| "upload write timed out during cancellation".to_owned())?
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

    #[tokio::test]
    async fn stalled_upload_writes_drain_without_losing_the_first_error() {
        let batch = BatchProgress::new(&|_, _| 0);
        let polls = Cell::new(0);
        let (tracker, counter) = (&batch, &polls);
        let work = run_bounded(0..3, &batch, |index| async move {
            match index {
                0 => {
                    let progress = UploadProgress::new(tracker, 64);
                    progress
                        .write_chunk(poll_fn(|_| {
                            counter.set(counter.get() + 1);
                            Poll::Pending
                        }))
                        .await
                }
                1 => {
                    tracker
                        .network(std::future::pending::<Result<(), String>>())
                        .await
                }
                _ => Err("original failure".to_owned()),
            }
        });
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), work)
            .await
            .expect("a stuck frame must not prevent the rest of the batch from draining");
        assert!(polls.get() >= 2);
        assert_eq!(result.unwrap_err(), "original failure");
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
