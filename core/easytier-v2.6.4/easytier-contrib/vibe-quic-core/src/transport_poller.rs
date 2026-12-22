//! `rebind_gen`-Aware Dual-Stack `DualBundlePoller` & Dekker-Safe `IoPollerWakers` (`< 240` lines).
//!
//! ## Polling, Hot-Swap Waker & Anti-Spin Semantics
//! - **Dekker-Ordered Hot-Swap Wakers (`IoPollerWakers`, `[R6-D8]`)**: Both `VibeHybridUdpSocket::poll_recv`
//!   and `DualBundlePoller::poll_writable` register `cx.waker()` **before** loading `ArcSwap<OsBundleSnapshot>`,
//!   while `rebind_physical_sockets()`, `adopt_physical_socket()`, and `attach_tunnel()` call `wake_all()`
//!   **after** publishing the new snapshot. This eliminates the lost-wakeup race when an old NIC dies silently
//!   while `quinn::EndpointDriver` is parked in `Poll::Pending`.
//! - **Hot-Swap Generation Tracking**: Compares `OsBundleSnapshot::rebind_gen` against `cached_gen`
//!   on every `poll_writable`, seamlessly rebuilding `v4_poller` and `v6_poller` from the newly
//!   installed `DualOsUdpBundle` without dropping `quinn::Endpoint`'s poller.
//! - **Targeted Single-Family Backpressure (`NET-R5-01`)**: Reads `active.blocked_tx_family` with
//!   `Ordering::Acquire`. When a specific family (`4` or `6`) returned `ErrorKind::WouldBlock` in
//!   `try_send_os`, `poll_writable` waits **exclusively** on that stalled family's poller.
//! - **Unblocked Logical-OR High Availability (`NET-R4-02`)**: When `blocked_tx_family == 0`, returns
//!   `Ready(Ok(()))` if *either* IPv4 or IPv6 is writable.

use std::fmt::{self, Debug};
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use arc_swap::ArcSwap;
use quinn::UdpPoller;

use crate::transport_os_bundle::{
    BLOCKED_TX_IPV4, BLOCKED_TX_IPV6, BLOCKED_TX_NONE, OsBundleSnapshot,
};

#[derive(Default)]
pub(crate) struct IoPollerWakers {
    recv: Mutex<Option<Waker>>,
    tx: Mutex<Option<Waker>>,
}

impl IoPollerWakers {
    #[inline]
    pub fn register_recv(&self, cx: &Context<'_>) {
        let mut g = self.recv.lock().unwrap();
        if !g.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            *g = Some(cx.waker().clone());
        }
    }

    #[inline]
    pub fn register_tx(&self, cx: &Context<'_>) {
        let mut g = self.tx.lock().unwrap();
        if !g.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            *g = Some(cx.waker().clone());
        }
    }

    #[inline]
    pub fn wake_all(&self) {
        let recv_w = self.recv.lock().unwrap().take();
        let tx_w = self.tx.lock().unwrap().take();
        if let Some(w) = recv_w {
            w.wake();
        }
        if let Some(w) = tx_w {
            w.wake();
        }
    }
}

pub(crate) struct DualBundlePoller {
    bundles: Arc<ArcSwap<OsBundleSnapshot>>,
    wakers: Arc<IoPollerWakers>,
    cached_gen: u64,
    v4_poller: Option<Pin<Box<dyn UdpPoller>>>,
    v6_poller: Option<Pin<Box<dyn UdpPoller>>>,
}

impl Debug for DualBundlePoller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DualBundlePoller")
            .field("cached_gen", &self.cached_gen)
            .field("has_v4", &self.v4_poller.is_some())
            .field("has_v6", &self.v6_poller.is_some())
            .finish()
    }
}

impl DualBundlePoller {
    pub fn new(
        bundles: Arc<ArcSwap<OsBundleSnapshot>>,
        wakers: Arc<IoPollerWakers>,
    ) -> Pin<Box<Self>> {
        let snap = bundles.load();
        let v4_poller = snap
            .active
            .v4_sock
            .as_ref()
            .map(|(s, _)| s.clone().create_io_poller());
        let v6_poller = snap
            .active
            .v6_sock
            .as_ref()
            .map(|(s, _)| s.clone().create_io_poller());
        let cached_gen = snap.rebind_gen;
        drop(snap);
        Box::pin(Self {
            bundles,
            wakers,
            cached_gen,
            v4_poller,
            v6_poller,
        })
    }

    fn poll_blocked_primary(
        primary: &mut Pin<Box<dyn UdpPoller>>,
        fallback: &mut Option<Pin<Box<dyn UdpPoller>>>,
        blocked_flag: &AtomicU8,
        expected_tag: u8,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        match primary.as_mut().poll_writable(cx) {
            Poll::Ready(Ok(())) => {
                let _ = blocked_flag.compare_exchange(
                    expected_tag,
                    BLOCKED_TX_NONE,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                Poll::Ready(Ok(()))
            }
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(primary_err)) => {
                let _ = blocked_flag.compare_exchange(
                    expected_tag,
                    BLOCKED_TX_NONE,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                match fallback {
                    Some(fb) => match fb.as_mut().poll_writable(cx) {
                        Poll::Ready(Ok(())) => Poll::Ready(Ok(())),
                        Poll::Pending => Poll::Pending,
                        Poll::Ready(Err(_)) => Poll::Ready(Err(primary_err)),
                    },
                    None => Poll::Ready(Err(primary_err)),
                }
            }
        }
    }
}

impl UdpPoller for DualBundlePoller {
    fn poll_writable(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        self.wakers.register_tx(cx);
        let snap = self.bundles.load();
        if snap.rebind_gen != self.cached_gen {
            self.v4_poller = snap
                .active
                .v4_sock
                .as_ref()
                .map(|(s, _)| s.clone().create_io_poller());
            self.v6_poller = snap
                .active
                .v6_sock
                .as_ref()
                .map(|(s, _)| s.clone().create_io_poller());
            self.cached_gen = snap.rebind_gen;
        }
        let active = snap.active.clone();
        drop(snap);

        let blocked = active.blocked_tx_family.load(Ordering::Acquire);
        let this = &mut *self;
        if blocked == BLOCKED_TX_IPV6
            && let Some(ref mut p6) = this.v6_poller
        {
            return Self::poll_blocked_primary(
                p6,
                &mut this.v4_poller,
                &active.blocked_tx_family,
                BLOCKED_TX_IPV6,
                cx,
            );
        }
        if blocked == BLOCKED_TX_IPV4
            && let Some(ref mut p4) = this.v4_poller
        {
            return Self::poll_blocked_primary(
                p4,
                &mut this.v6_poller,
                &active.blocked_tx_family,
                BLOCKED_TX_IPV4,
                cx,
            );
        }

        let mut any_ready_ok = false;
        let mut any_pending = false;
        let mut first_err: Option<io::Error> = None;
        if let Some(ref mut p4) = this.v4_poller {
            match p4.as_mut().poll_writable(cx) {
                Poll::Ready(Ok(())) => any_ready_ok = true,
                Poll::Ready(Err(e)) => first_err = Some(e),
                Poll::Pending => any_pending = true,
            }
        }
        if let Some(ref mut p6) = this.v6_poller {
            match p6.as_mut().poll_writable(cx) {
                Poll::Ready(Ok(())) => any_ready_ok = true,
                Poll::Ready(Err(e)) if first_err.is_none() => first_err = Some(e),
                Poll::Ready(Err(_)) => {}
                Poll::Pending => any_pending = true,
            }
        }
        if any_ready_ok {
            return Poll::Ready(Ok(()));
        }
        if any_pending {
            return Poll::Pending;
        }
        if let Some(err) = first_err {
            return Poll::Ready(Err(err));
        }
        Poll::Ready(Ok(()))
    }
}
