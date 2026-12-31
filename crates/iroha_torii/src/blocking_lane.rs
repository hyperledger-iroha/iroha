//! Blocking threads for one kind of synchronous work, a few at a time.

use tokio::sync::Semaphore;

/// Runs synchronous operations on blocking threads and lets only some of them run at once.
///
/// Disk reads, syncs and long computations on an async worker stall every other task of the
/// node, consensus included. Operations above the limit wait without occupying a thread.
#[derive(Debug)]
pub struct BlockingLane {
    permits: Semaphore,
}

impl BlockingLane {
    /// Let at most `width` operations run at once.
    pub const fn new(width: usize) -> Self {
        Self {
            permits: Semaphore::const_new(width),
        }
    }

    /// Run one operation. Its place in the lane is free only once it has really ended, even if
    /// the caller stops waiting.
    ///
    /// # Errors
    ///
    /// Returns an error if the operation panicked.
    pub async fn run<T: Send + 'static>(
        &'static self,
        operation: impl FnOnce() -> T + Send + 'static,
    ) -> std::io::Result<T> {
        let permit = self
            .permits
            .acquire()
            .await
            .map_err(std::io::Error::other)?;
        let worker = crate::panic_recovery::spawn_blocking_recoverable(move || {
            let _permit = permit;
            operation()
        });
        crate::panic_recovery::join_recoverable(worker)
            .await
            .map_err(std::io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::BlockingLane;
    use crate::test_utils::HANG_LIMIT;

    #[tokio::test]
    async fn operations_leave_the_async_thread_and_keep_their_place_until_they_end() {
        static LANE: BlockingLane = BlockingLane::new(1);
        let caller = std::thread::current().id();
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let mut first = Box::pin(LANE.run(move || {
            assert_ne!(std::thread::current().id(), caller);
            started.send(()).unwrap();
            let _ = held.recv();
        }));
        assert!(futures::poll!(first.as_mut()).is_pending());
        tokio::time::timeout(HANG_LIMIT, running)
            .await
            .expect("the operation starts")
            .unwrap();
        // Nobody waits for the first operation any more, but it still runs.
        drop(first);
        let mut second = Box::pin(LANE.run(|| 7));
        assert!(futures::poll!(second.as_mut()).is_pending());
        release.send(()).unwrap();
        let answer = tokio::time::timeout(HANG_LIMIT, second).await;
        assert_eq!(answer.expect("the lane is free again").unwrap(), 7);
    }
}
