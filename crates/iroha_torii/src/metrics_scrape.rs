//! Bound concurrent Prometheus collection without blocking HTTP workers.
use std::sync::Arc;

use axum::body::Bytes;
use tokio::sync::{Mutex, OnceCell};

use crate::{Error, panic_recovery};

type Scrape = OnceCell<eyre::Result<Bytes>>;

/// Per-router coordination. Only callers waiting for the next collection share
/// a snapshot. A request arriving during a collection must sample again.
#[derive(Default)]
pub(super) struct MetricsScrapes {
    worker: Arc<Mutex<()>>,
    waiting: parking_lot::Mutex<Arc<Scrape>>,
}

impl MetricsScrapes {
    pub(super) async fn render(
        &self,
        collect: impl FnOnce() -> eyre::Result<String> + Send + 'static,
    ) -> Result<Bytes, Error> {
        let batch = Arc::clone(&self.waiting.lock());
        let body = batch
            .get_or_init(|| async {
                let worker = Arc::clone(&self.worker).lock_owned().await;
                {
                    let mut waiting = self.waiting.lock();
                    // A cancelled initializer can be retried by an old waiter.
                    // Never detach a newer batch on that retry.
                    if Arc::ptr_eq(&waiting, &batch) {
                        *waiting = Arc::default();
                    }
                }
                // Keep the permit on the physical worker through a timeout or
                // client disconnect. No registry work runs on the HTTP executor.
                let task = panic_recovery::spawn_blocking_recoverable(move || {
                    let _worker = worker;
                    collect().map(Bytes::from)
                });
                panic_recovery::join_recoverable(task)
                    .await
                    .map_err(eyre::Report::new)?
            })
            .await;
        // A failed collection is shared too. Retrying it once per waiter could
        // otherwise serialize an entire burst behind a failing collector.
        body.as_ref()
            .cloned()
            .map_err(|error| Error::Prometheus(eyre::eyre!("{error:#}")))
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;

    #[tokio::test]
    async fn concurrent_waiters_share_only_the_next_scrape() {
        let scrapes = MetricsScrapes::default();
        let guard = scrapes.worker.lock().await;
        let mut first = std::pin::pin!(scrapes.render(|| Ok("batch".into())));
        let mut second = std::pin::pin!(scrapes.render(|| panic!("collected twice")));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        drop(guard);
        let (first, second) = tokio::join!(first, second);
        let first = first.expect("first scrape");
        let second = second.expect("shared scrape");
        assert_eq!(first, "batch");
        assert_eq!(first.as_ptr(), second.as_ptr());
        let fresh = scrapes.render(|| Ok("fresh".into())).await.unwrap();
        assert_eq!(fresh, "fresh");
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
        let guard = scrapes.worker.lock().await;
        let mut first = std::pin::pin!(scrapes.render(|| Err(eyre::eyre!("failed"))));
        let mut second = std::pin::pin!(scrapes.render(|| Ok("collected twice".into())));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        drop(guard);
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
        assert!(scrapes.worker.try_lock().is_err());
        release.send(()).unwrap();
        assert_eq!(next.await.unwrap(), "next");
    }

    #[tokio::test]
    async fn collector_panic_is_recoverable_and_does_not_poison_future_scrapes() {
        let scrapes = MetricsScrapes::default();
        let result = scrapes.render(|| panic!("collector failed")).await;
        assert!(matches!(result, Err(Error::Prometheus(_))));
        assert_eq!(scrapes.render(|| Ok("ok".into())).await.unwrap(), "ok");
    }
}
