//! Physical reader ownership issued exclusively by the network connection owner.
//! A cancelled operation drops its I/O and ledger before publishing release;
//! already delivered messages retain their independent, shared `PeerId` owners.
use futures::task::AtomicWaker;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
};
use tokio::sync::{oneshot, watch};

/// One wakeup source for the connection owner. Only an individual permit's
/// closed channel identifies a reader whose I/O has finished.
#[derive(Default)]
pub(crate) struct ReaderReleases {
    pending: AtomicBool,
    waker: AtomicWaker,
}
impl ReaderReleases {
    pub(crate) fn register(&self, waker: &Waker) {
        self.waker.register(waker);
    }
    pub(crate) fn take_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) && self.pending.swap(false, Ordering::AcqRel)
    }
    pub(crate) fn mark_pending(&self) {
        // Chain concurrent publications so one coalesced scan observes
        // every preceding channel close, including across budget turns.
        self.pending.swap(true, Ordering::AcqRel);
    }
}

struct WakeOnRelease(Arc<ReaderReleases>);
impl Drop for WakeOnRelease {
    fn drop(&mut self) {
        self.0.mark_pending();
        self.0.waker.wake();
    }
}

/// Non-cloneable permission for one authenticated connection to bind its reader.
pub struct ReaderPermit {
    // Fields drop in declaration order. Close the exact fence before waking
    // the owner, even when a permit never reaches its reader.
    _released: oneshot::Sender<()>,
    _wake: WakeOnRelease,
}
impl ReaderPermit {
    /// Create a permit and its exact physical-release observation.
    pub(crate) fn channel(releases: Arc<ReaderReleases>) -> (Self, oneshot::Receiver<()>) {
        let (released, receiver) = oneshot::channel();
        (
            Self {
                _released: released,
                _wake: WakeOnRelease(releases),
            },
            receiver,
        )
    }
    /// Own the complete I/O operation before releasing the reader permission.
    /// The one boxed future is bounded by the already admitted connection count.
    pub(crate) fn run<F: Future<Output = ()>>(self, operation: F) -> ReaderOperation<F> {
        ReaderOperation {
            operation: Box::pin(operation),
            _permit: self,
        }
    }
}
/// Field drop order is the cancellation fence: operation first, permit second.
pub struct ReaderOperation<F: Future<Output = ()>> {
    operation: Pin<Box<F>>,
    _permit: ReaderPermit,
}
impl<F: Future<Output = ()>> Future for ReaderOperation<F> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().operation.as_mut().poll(cx)
    }
}
/// Wait for cancellation even if it was published before this future was polled.
pub async fn cancelled(receiver: &mut watch::Receiver<bool>) {
    loop {
        if *receiver.borrow_and_update() || receiver.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;
    use std::sync::Mutex;

    #[test]
    fn release_wakes_registered_owner_only_after_closing_the_exact_fence() {
        struct CheckWake {
            receiver: Mutex<oneshot::Receiver<()>>,
            releases: std::sync::Weak<ReaderReleases>,
            woken: AtomicBool,
        }
        impl std::task::Wake for CheckWake {
            fn wake(self: Arc<Self>) {
                assert!(matches!(
                    self.receiver.lock().unwrap().try_recv(),
                    Err(oneshot::error::TryRecvError::Closed)
                ));
                assert!(self.releases.upgrade().unwrap().take_pending());
                self.woken.store(true, Ordering::Release);
            }
        }
        let releases = Arc::new(ReaderReleases::default());
        let (permit, receiver) = ReaderPermit::channel(Arc::clone(&releases));
        let check = Arc::new(CheckWake {
            receiver: Mutex::new(receiver),
            releases: Arc::downgrade(&releases),
            woken: AtomicBool::new(false),
        });
        releases.register(&Waker::from(Arc::clone(&check)));
        assert!(!releases.take_pending());
        drop(permit);
        assert!(check.woken.load(Ordering::Acquire));
        assert!(!releases.take_pending());
    }

    struct PhysicalProbe {
        released: Arc<Mutex<oneshot::Receiver<()>>>,
        dropped: Arc<AtomicBool>,
    }
    impl Drop for PhysicalProbe {
        fn drop(&mut self) {
            assert!(
                matches!(
                    self.released.lock().unwrap().try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ),
                "physical I/O must drop before permission"
            );
            self.dropped.store(true, Ordering::SeqCst);
        }
    }
    fn probe() -> (
        ReaderPermit,
        Arc<Mutex<oneshot::Receiver<()>>>,
        Arc<AtomicBool>,
        PhysicalProbe,
    ) {
        let (permit, receiver) = ReaderPermit::channel(Arc::default());
        let receiver = Arc::new(Mutex::new(receiver));
        let dropped = Arc::new(AtomicBool::new(false));
        let probe = PhysicalProbe {
            released: Arc::clone(&receiver),
            dropped: Arc::clone(&dropped),
        };
        (permit, receiver, dropped, probe)
    }
    #[test]
    fn cancellation_before_first_poll_drops_owned_io_before_reader_permission() {
        let (permit, receiver, dropped, probe) = probe();
        let operation = permit.run(async move {
            let _physical = probe;
            std::future::pending::<()>().await;
        });
        drop(operation);
        assert!(dropped.load(Ordering::SeqCst));
        assert!(matches!(
            receiver.lock().unwrap().try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
    }
    #[tokio::test]
    async fn cancellation_after_poll_and_success_both_publish_only_physical_release() {
        for complete in [false, true] {
            let (permit, receiver, dropped, probe) = probe();
            let mut operation = Box::pin(permit.run(async move {
                let _physical = probe;
                if !complete {
                    std::future::pending::<()>().await;
                }
            }));
            if complete {
                operation.await;
            } else {
                assert!(operation.as_mut().now_or_never().is_none());
                assert!(!dropped.load(Ordering::SeqCst));
                drop(operation);
            }
            assert!(dropped.load(Ordering::SeqCst));
            assert!(matches!(
                receiver.lock().unwrap().try_recv(),
                Err(oneshot::error::TryRecvError::Closed)
            ));
        }
    }
    #[tokio::test(start_paused = true)]
    async fn queued_permission_and_partial_geometry_share_original_deadline() {
        use crate::preauth::{DeadlineElapsed, PreauthDeadline};
        use std::time::Duration;
        let deadline = PreauthDeadline::from_now(Duration::from_secs(5)).unwrap();
        let (permit, receiver, dropped, probe) = probe();
        tokio::time::advance(Duration::from_secs(4)).await;
        let result = deadline
            .run(
                None,
                permit.run(async move {
                    let _physical = probe;
                    std::future::pending::<()>().await;
                }),
            )
            .await;
        assert_eq!(result, Err(DeadlineElapsed::Absolute));
        assert!(dropped.load(Ordering::SeqCst));
        assert!(matches!(
            receiver.lock().unwrap().try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        let before = tokio::time::Instant::now();
        assert_eq!(
            deadline.run(None, std::future::pending::<()>()).await,
            Err(DeadlineElapsed::Absolute)
        );
        assert_eq!(
            tokio::time::Instant::now(),
            before,
            "no replacement deadline"
        );
    }
    #[tokio::test]
    async fn cancellation_observes_preexisting_signal_and_closed_owner() {
        let (sender, mut receiver) = watch::channel(false);
        sender.send_replace(true);
        assert!(cancelled(&mut receiver).now_or_never().is_some());
        let (sender, mut receiver) = watch::channel(false);
        drop(sender);
        assert!(cancelled(&mut receiver).now_or_never().is_some());
    }
}
