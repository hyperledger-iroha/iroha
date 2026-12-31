//! Bound concurrent Prometheus collection without blocking HTTP workers.
use std::sync::{Arc, OnceLock};

use axum::body::Bytes;
use parking_lot::Mutex;
use tokio::sync::Notify;

use crate::{Error, panic_recovery};

type Sample = Result<Bytes, Arc<str>>;

/// A detached batch publishes once. Readers share the immutable sample without
/// contending for a broadcast slot or updating a channel cursor on drop.
#[derive(Default)]
struct Completion {
    sample: OnceLock<Sample>,
    ready: Notify,
}

impl Completion {
    async fn wait(&self) -> Sample {
        // notify_waiters covers futures from creation, even before their first
        // poll. Create this one before checking for an earlier publication.
        let ready = self.ready.notified();
        if let Some(sample) = self.sample.get() {
            return sample.clone();
        }
        ready.await;
        self.sample
            .get()
            .expect("sample precedes notification")
            .clone()
    }
}

/// Only the worker can publish, including on cancellation or unwind.
struct Publisher(Arc<Completion>);

impl Publisher {
    // Once detached from the queue the only other owners are subscribers.
    fn has_subscribers(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }

    fn send(&self, sample: Sample) {
        if self.0.sample.set(sample).is_ok() {
            self.0.ready.notify_waiters();
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        if self.0.sample.get().is_none() && self.has_subscribers() {
            self.send(Err(Arc::from("metrics worker stopped: channel closed")));
        }
    }
}

struct Scrape {
    collect: Box<dyn FnOnce() -> eyre::Result<String> + Send>,
    result: Publisher,
}

impl Scrape {
    fn publish(self) {
        if !self.result.has_subscribers() {
            return;
        }
        // Isolate a provider panic to this batch, including when a later
        // request is already queued for the same physical worker.
        let result = iroha_panic_hook::catch_unwind_suppressed(self.collect)
            .map_err(|_| eyre::Report::new(panic_recovery::RecoverableTaskError::Panicked))
            .and_then(|sample| sample)
            .map(Bytes::from)
            .map_err(|error| Arc::from(format!("{error:#}")));
        self.result.send(result);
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
        // Drain one follow-up batch in place. Yield the blocking pool to other
        // queued jobs after that even if requests keep arriving.
        let mut queue = self.queue.lock();
        for _ in 0..2 {
            // Detach only when the physical worker is ready to sample. This
            // also covers requests admitted while the pool is saturated.
            let Some(batch) = queue.waiting.take() else {
                break;
            };
            drop(queue);
            batch.publish();
            queue = self.queue.lock();
        }
        if queue.waiting.is_some() {
            drop(queue);
            self.spawn();
        } else {
            queue.active = false;
            self.armed = false;
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.armed {
            // A runtime can cancel a queued task before it starts. Wake its
            // subscribers outside the lock and let a new request start a worker.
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
    fn subscribe<C>(&self, prepare: impl FnOnce() -> C) -> (Arc<Completion>, Option<Worker>)
    where
        C: FnOnce() -> eyre::Result<String> + Send + 'static,
    {
        let mut queue = self.queue.lock();
        if let Some(batch) = &queue.waiting {
            return (Arc::clone(&batch.result.0), None);
        }
        let completion = Arc::new(Completion::default());
        queue.waiting = Some(Scrape {
            collect: Box::new(prepare()),
            result: Publisher(Arc::clone(&completion)),
        });
        let worker = (!queue.active).then(|| {
            queue.active = true;
            Worker {
                queue: Arc::clone(&self.queue),
                armed: true,
            }
        });
        (completion, worker)
    }

    /// Only the first subscriber takes ownership of the telemetry handle.
    /// Preparation runs under the queue lock and must only capture the handle.
    /// Collection runs separately on the blocking worker.
    pub(super) async fn render_with<C>(&self, prepare: impl FnOnce() -> C) -> Result<Bytes, Error>
    where
        C: FnOnce() -> eyre::Result<String> + Send + 'static,
    {
        let (completion, worker) = self.subscribe(prepare);
        if let Some(worker) = worker {
            worker.spawn();
        }
        completion
            .wait()
            .await
            .map_err(|error| Error::Prometheus(eyre::eyre!("{error}")))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    impl MetricsScrapes {
        async fn render(
            &self,
            collect: impl FnOnce() -> eyre::Result<String> + Send + 'static,
        ) -> Result<Bytes, Error> {
            self.render_with(|| collect).await
        }
    }

    #[tokio::test]
    async fn one_collector_is_prepared_for_all_waiting_subscribers() {
        let scrapes = MetricsScrapes::default();
        let release = hold_collector(&scrapes).await;
        let prepared = std::cell::Cell::new(0);
        let prepare = || {
            prepared.set(prepared.get() + 1);
            || Ok("shared".to_owned())
        };
        let mut waiters: Vec<_> = (0..31)
            .map(|_| Box::pin(scrapes.render_with(prepare)))
            .collect();
        for waiter in &mut waiters {
            assert!(futures::poll!(waiter).is_pending());
        }
        assert_eq!(prepared.get(), 1);
        release.send(()).unwrap();
        for waiter in waiters {
            assert_eq!(waiter.await.unwrap(), "shared");
        }
        assert_eq!(scrapes.render_with(prepare).await.unwrap(), "shared");
        assert_eq!(prepared.get(), 2);
    }

    async fn hold_collector(scrapes: &MetricsScrapes) -> mpsc::Sender<()> {
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, blocked) = mpsc::channel();
        let mut first = std::pin::pin!(scrapes.render(move || {
            started.send(()).unwrap();
            blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
        let second = tokio::time::timeout(crate::test_utils::HANG_LIMIT, second)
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
                blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
    async fn publication_wakes_a_parked_subscriber_and_survives_a_late_first_poll() {
        let scrapes = MetricsScrapes::default();
        let (early, worker) = scrapes.subscribe(|| || Ok("sample".into()));
        let (late, extra_worker) = scrapes.subscribe(|| || panic!("collected twice"));
        assert!(extra_worker.is_none());
        let (parked, waiting) = tokio::sync::oneshot::channel();
        let reader = tokio::spawn(async move {
            let mut pending = std::pin::pin!(early.wait());
            assert!(futures::poll!(&mut pending).is_pending());
            parked.send(()).unwrap();
            pending.await.unwrap()
        });
        // On this current-thread runtime the reader has returned Pending.
        // Only publication can wake it. The second subscriber hasn't polled.
        waiting.await.unwrap();
        worker.unwrap().spawn();
        let sample = tokio::time::timeout(crate::test_utils::HANG_LIMIT, reader)
            .await
            .expect("subscriber missed the wake")
            .unwrap();
        assert_eq!(sample, "sample");
        let late = std::pin::pin!(late.wait());
        assert_eq!(futures::poll!(late), std::task::Poll::Ready(Ok(sample)));
    }

    #[tokio::test]
    async fn cancellation_before_worker_start_does_not_poison_the_waiting_batch() {
        let scrapes = MetricsScrapes::default();
        let (completion, queued) = scrapes.subscribe(|| || panic!("cancelled task"));
        let mut second = std::pin::pin!(scrapes.render(|| panic!("worker already queued")));
        assert!(futures::poll!(&mut second).is_pending());
        drop(queued);
        let err = completion.wait().await.unwrap_err();
        assert_eq!(&*err, "metrics worker stopped: channel closed");
        let Err(Error::Prometheus(error)) = second.await else {
            panic!("expected a cancelled worker error");
        };
        assert_eq!(error.to_string(), &*err);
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
    fn worker_drains_one_follow_up_then_yields_to_queued_blocking_work() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let scrapes = MetricsScrapes::default();
            let release_first = hold_collector(&scrapes).await;
            let (order, seen) = mpsc::channel();
            let (release_second, blocked) = mpsc::channel();
            let started = order.clone();
            let mut second = std::pin::pin!(scrapes.render(move || {
                started.send("second").unwrap();
                blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
            let observe = || seen.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
            assert_eq!(observe(), "second");
            let mut third = std::pin::pin!(scrapes.render(move || {
                order.send("third").unwrap();
                Ok("third".into())
            }));
            assert!(futures::poll!(&mut third).is_pending());
            release_second.send(()).unwrap();
            assert_eq!(observe(), "other");
            assert_eq!(observe(), "third");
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
            blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
            blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
            blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
            blocked.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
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
