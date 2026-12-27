//! Bound concurrent Prometheus collection without blocking HTTP workers.
use std::sync::Arc;

use axum::body::Bytes;
use parking_lot::Mutex;
use tokio::sync::broadcast;

use crate::{Error, panic_recovery};

type Sample = Result<Bytes, Arc<str>>;

struct Scrape {
    collect: Box<dyn FnOnce() -> eyre::Result<String> + Send>,
    result: broadcast::Sender<Sample>,
}

impl Scrape {
    fn publish(self) {
        if self.result.receiver_count() == 0 {
            return;
        }
        // Isolate a provider panic to this batch, including when a later
        // request is already queued for the same physical worker.
        let result = iroha_panic_hook::catch_unwind_suppressed(self.collect)
            .map_err(|_| eyre::Report::new(panic_recovery::RecoverableTaskError::Panicked))
            .and_then(|sample| sample)
            .map(Bytes::from)
            .map_err(|error| Arc::from(format!("{error:#}")));
        let _ = self.result.send(result);
    }
}

#[derive(Default)]
struct Queue {
    active: bool,
    waiting: Option<Scrape>,
}

/// Only the physical worker owns the right to collect. An HTTP timeout can
/// unsubscribe a receiver but cannot release a running collector.
struct Worker {
    queue: Arc<Mutex<Queue>>,
    armed: bool,
}

impl Worker {
    fn spawn(self) {
        // The worker publishes directly to subscribers. No HTTP task has to
        // resume to join the worker, wake its peers or start the next scrape.
        drop(panic_recovery::spawn_blocking_recoverable(move || {
            self.run()
        }));
    }

    fn run(mut self) {
        // Keep the batch open until the blocking pool actually assigns a
        // worker. Only this worker can detach it while the queue is active.
        let batch = self.queue.lock().waiting.take();
        if let Some(batch) = batch {
            batch.publish();
        }
        let mut queue = self.queue.lock();
        if queue.waiting.is_some() {
            drop(queue);
            // Give notified tasks a scheduling turn before the next gather.
            // Immediately looping here splits bursts into smaller batches and
            // competes with HTTP writes. Keep exclusive ownership through the
            // handoff, independent of the progress of any individual waiter.
            drop(panic_recovery::spawn_joined_recoverable(async move {
                self.spawn();
            }));
        } else {
            queue.active = false;
            self.armed = false;
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.armed {
            // A runtime can cancel a queued task before it starts. Close its
            // channel outside the lock and let a new request start a worker.
            let mut queue = self.queue.lock();
            queue.active = false;
            let cancelled = queue.waiting.take();
            drop(queue);
            drop(cancelled);
        }
    }
}

/// Per-router coordination. Only callers waiting for the next collection share
/// a snapshot. A request arriving during a collection must sample again.
#[derive(Default)]
pub(super) struct MetricsScrapes {
    queue: Arc<Mutex<Queue>>,
}

impl MetricsScrapes {
    fn subscribe(
        &self,
        collect: impl FnOnce() -> eyre::Result<String> + Send + 'static,
    ) -> (broadcast::Receiver<Sample>, Option<Worker>) {
        let mut queue = self.queue.lock();
        if let Some(batch) = &queue.waiting {
            return (batch.result.subscribe(), None);
        }
        // Each batch has one publication, so even a slow reader cannot lag.
        let (result, receiver) = broadcast::channel(1);
        queue.waiting = Some(Scrape {
            collect: Box::new(collect),
            result,
        });
        let worker = (!queue.active).then(|| {
            queue.active = true;
            Worker {
                queue: Arc::clone(&self.queue),
                armed: true,
            }
        });
        (receiver, worker)
    }

    pub(super) async fn render(
        &self,
        collect: impl FnOnce() -> eyre::Result<String> + Send + 'static,
    ) -> Result<Bytes, Error> {
        let (mut receiver, worker) = self.subscribe(collect);
        if let Some(worker) = worker {
            worker.spawn();
        }
        receiver
            .recv()
            .await
            .map_err(|error| Error::Prometheus(eyre::eyre!("metrics worker stopped: {error}")))?
            .map_err(|error| Error::Prometheus(eyre::eyre!("{error}")))
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;

    async fn hold_collector(scrapes: &MetricsScrapes) -> mpsc::Sender<()> {
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let mut first = std::pin::pin!(scrapes.render(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            Ok("held".into())
        }));
        assert!(futures::poll!(&mut first).is_pending());
        running.await.unwrap();
        release
    }

    #[tokio::test]
    async fn concurrent_waiters_share_only_the_next_scrape() {
        let scrapes = MetricsScrapes::default();
        let guard = hold_collector(&scrapes).await;
        let mut first = std::pin::pin!(scrapes.render(|| Ok("batch".into())));
        let mut second = std::pin::pin!(scrapes.render(|| panic!("collected twice")));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        guard.send(()).unwrap();
        // Even if the first HTTP future is never polled again, a subscriber
        // must be able to observe the completed scrape independently.
        let second = tokio::time::timeout(Duration::from_secs(30), second)
            .await
            .expect("subscriber waited for initializer")
            .expect("shared scrape");
        let first = first.await.expect("first scrape");
        assert_eq!(first, "batch");
        assert_eq!(first.as_ptr(), second.as_ptr());
        let fresh = scrapes.render(|| Ok("fresh".into())).await.unwrap();
        assert_eq!(fresh, "fresh");
    }

    #[test]
    fn callers_join_while_the_blocking_pool_is_saturated() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let scrapes = MetricsScrapes::default();
            let (occupied, running) = tokio::sync::oneshot::channel();
            let (release, blocked) = mpsc::channel();
            let busy = panic_recovery::spawn_blocking_recoverable(move || {
                occupied.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            });
            running.await.unwrap();

            let mut first = std::pin::pin!(scrapes.render(|| Ok("batch".into())));
            let mut second = std::pin::pin!(scrapes.render(|| Ok("collected twice".into())));
            assert!(futures::poll!(&mut first).is_pending());
            assert!(scrapes.queue.lock().active);
            assert!(futures::poll!(&mut second).is_pending());
            release.send(()).unwrap();
            panic_recovery::join_recoverable(busy).await.unwrap();
            let (first, second) = tokio::join!(first, second);
            let first = first.unwrap();
            let second = second.unwrap();
            assert_eq!(first, "batch");
            assert_eq!(first.as_ptr(), second.as_ptr());
        });
    }

    #[tokio::test]
    async fn cancellation_before_worker_start_does_not_poison_the_waiting_batch() {
        let scrapes = MetricsScrapes::default();
        let (mut receiver, queued) = scrapes.subscribe(|| panic!("cancelled task"));
        let mut second = std::pin::pin!(scrapes.render(|| panic!("worker already queued")));
        assert!(futures::poll!(&mut second).is_pending());
        drop(queued);
        assert!(receiver.recv().await.is_err());
        assert!(matches!(second.await, Err(Error::Prometheus(_))));
        assert_eq!(
            scrapes.render(|| Ok("retry".into())).await.unwrap(),
            "retry"
        );
    }

    #[tokio::test]
    async fn abandoned_waiting_batch_skips_physical_collection() {
        let scrapes = MetricsScrapes::default();
        let release = hold_collector(&scrapes).await;
        let (collected, observed) = tokio::sync::oneshot::channel();
        let mut next = Box::pin(scrapes.render(move || {
            let _ = collected.send(());
            Ok("unused".into())
        }));
        assert!(futures::poll!(&mut next).is_pending());
        drop(next);
        release.send(()).unwrap();
        assert!(observed.await.is_err());
        assert_eq!(
            scrapes.render(|| Ok("fresh".into())).await.unwrap(),
            "fresh"
        );
    }

    #[test]
    fn worker_yields_to_queued_blocking_work_between_collections() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let scrapes = MetricsScrapes::default();
            let release_first = hold_collector(&scrapes).await;
            let (order, mut seen) = tokio::sync::mpsc::unbounded_channel();
            let (release_second, blocked) = mpsc::channel();
            let started = order.clone();
            let mut second = std::pin::pin!(scrapes.render(move || {
                started.send("second").unwrap();
                blocked.recv_timeout(Duration::from_secs(30)).unwrap();
                Ok("second".into())
            }));
            assert!(futures::poll!(&mut second).is_pending());
            let unrelated = order.clone();
            let other = panic_recovery::spawn_blocking_recoverable(move || {
                unrelated.send("other").unwrap();
            });
            release_first.send(()).unwrap();
            // Intentionally leave all HTTP futures unpolled until all three
            // jobs have started on the only blocking thread.
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(30), seen.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                "other"
            );
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(30), seen.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                "second"
            );
            let mut third = std::pin::pin!(scrapes.render(move || {
                order.send("third").unwrap();
                Ok("third".into())
            }));
            assert!(futures::poll!(&mut third).is_pending());
            release_second.send(()).unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(30), seen.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                "third"
            );
            panic_recovery::join_recoverable(other).await.unwrap();
            assert_eq!(second.await.unwrap(), "second");
            assert_eq!(third.await.unwrap(), "third");
        });
    }

    #[tokio::test]
    async fn cancelling_the_initializer_preserves_the_running_scrape_for_other_waiters() {
        let scrapes = MetricsScrapes::default();
        let guard = hold_collector(&scrapes).await;
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let mut first = Box::pin(scrapes.render(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            Ok("original".into())
        }));
        let mut second = std::pin::pin!(scrapes.render(|| Ok("collected twice".into())));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        guard.send(()).unwrap();
        running.await.unwrap();

        drop(first);
        release.send(()).unwrap();
        assert_eq!(second.await.unwrap(), "original");
        assert_eq!(
            scrapes.render(|| Ok("fresh".into())).await.unwrap(),
            "fresh"
        );
    }

    #[tokio::test]
    async fn late_arrivals_wait_for_a_fresh_scrape() {
        let scrapes = MetricsScrapes::default();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let mut first = std::pin::pin!(scrapes.render(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            Ok("first".into())
        }));
        assert!(futures::poll!(&mut first).is_pending());
        running.await.unwrap();
        let mut second = std::pin::pin!(scrapes.render(|| Ok("fresh".into())));
        assert!(futures::poll!(&mut second).is_pending());
        release.send(()).unwrap();
        let (first, second) = tokio::join!(first, second);
        assert_eq!(first.unwrap(), "first");
        assert_eq!(second.unwrap(), "fresh");
    }

    #[tokio::test]
    async fn failed_collection_is_shared_and_the_next_batch_can_retry() {
        let scrapes = MetricsScrapes::default();
        let guard = hold_collector(&scrapes).await;
        let mut first = std::pin::pin!(scrapes.render(|| Err(eyre::eyre!("failed"))));
        let mut second = std::pin::pin!(scrapes.render(|| Ok("collected twice".into())));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        guard.send(()).unwrap();
        let (first, second) = tokio::join!(first, second);
        assert!(matches!(first, Err(Error::Prometheus(_))));
        assert!(matches!(second, Err(Error::Prometheus(_))));
        assert_eq!(
            scrapes.render(|| Ok("retry".into())).await.unwrap(),
            "retry"
        );
    }

    #[tokio::test]
    async fn cancelling_a_scrape_does_not_release_a_running_collector() {
        let scrapes = MetricsScrapes::default();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let mut first = Box::pin(scrapes.render(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            Ok("cancelled".into())
        }));
        assert!(futures::poll!(&mut first).is_pending());
        running.await.unwrap();
        drop(first);
        let mut next = std::pin::pin!(scrapes.render(|| Ok("next".into())));
        assert!(futures::poll!(&mut next).is_pending());
        assert!(scrapes.queue.lock().active);
        release.send(()).unwrap();
        assert_eq!(next.await.unwrap(), "next");
    }

    #[tokio::test]
    async fn collector_panic_is_recoverable_and_does_not_poison_future_scrapes() {
        let scrapes = MetricsScrapes::default();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let mut first = std::pin::pin!(scrapes.render(move || {
            started.send(iroha_panic_hook::is_suppressed()).unwrap();
            blocked.recv_timeout(Duration::from_secs(30)).unwrap();
            panic!("collector failed")
        }));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(running.await.unwrap());
        let mut next = std::pin::pin!(scrapes.render(|| Ok("queued".into())));
        assert!(futures::poll!(&mut next).is_pending());
        release.send(()).unwrap();
        let Err(Error::Prometheus(error)) = first.await else {
            panic!("expected recoverable scrape failure");
        };
        assert_eq!(error.to_string(), "recoverable operation panicked");
        assert_eq!(next.await.unwrap(), "queued");
        assert_eq!(scrapes.render(|| Ok("ok".into())).await.unwrap(), "ok");
    }
}
