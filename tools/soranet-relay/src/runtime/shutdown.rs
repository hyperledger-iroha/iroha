//! The order in which a relay ends.
//!
//! [`Circuits`] owns every circuit from its first packet to its last disk write.
//! An orderly end has three phases:
//!
//! 1. `Draining`: the relay admits nothing new. A circuit stops taking work,
//!    completes what is in progress and ends.
//! 2. `Closing`: the drain time is over. A circuit drops the work that is left,
//!    completes its records and ends.
//! 3. A circuit that still runs after the time for its records is abandoned.
//!
//! A circuit must never be cancelled before its records are complete. Its task
//! therefore watches the [`ShutdownSignal`] and cancels its own work.
use std::{future::Future, time::Duration};
use tokio::{
    sync::watch,
    task::{JoinError, JoinHandle, JoinSet},
    time::{Instant, timeout, timeout_at},
};
use tracing::warn;

/// Time that the work of one circuit has to notice that its connection closed.
pub(super) const WORK_DEADLINE: Duration = Duration::from_secs(5);
/// Time that one circuit has for the records it writes after its work ended.
pub(super) const RECORDS_DEADLINE: Duration = Duration::from_secs(10);
/// Time that all circuits have after the drain. It covers both of the above,
/// because a circuit may begin to end only now.
pub(super) const CLOSE_DEADLINE: Duration = Duration::from_secs(17);
/// Time to wait for tasks that were cancelled.
pub(super) const CANCEL_DEADLINE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Serving,
    Draining,
    Closing,
}

/// Tells a circuit how far the shutdown of its relay is.
#[derive(Debug, Clone)]
pub(super) struct ShutdownSignal(watch::Receiver<Phase>);

impl ShutdownSignal {
    /// Wait until the relay takes no new work.
    pub(super) async fn draining(&self) {
        self.reached(Phase::Draining).await;
    }

    /// Wait until the time for work in progress is over.
    pub(super) async fn closing(&self) {
        self.reached(Phase::Closing).await;
    }

    async fn reached(&self, phase: Phase) {
        let reached = self
            .0
            .clone()
            .wait_for(|current| *current >= phase)
            .await
            .is_ok();
        if !reached {
            // The owner is gone without an orderly end and has cancelled its circuits. One that
            // another thread still polls must not take this for a phase and record it as its end.
            std::future::pending().await
        }
    }
}

/// How the circuits ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DrainReport {
    /// Circuits that were open when the drain started.
    pub(super) open: usize,
    /// Circuits that needed more than the drain time.
    pub(super) late: usize,
    /// Circuits that did not complete their records in time.
    pub(super) abandoned: usize,
}

/// Owner of all circuit tasks. Dropping it cancels them.
#[derive(Debug)]
pub(super) struct Circuits {
    phase: watch::Sender<Phase>,
    tasks: JoinSet<()>,
}

impl Circuits {
    pub(super) fn new() -> Self {
        Self {
            phase: watch::Sender::new(Phase::Serving),
            tasks: JoinSet::new(),
        }
    }

    pub(super) fn signal(&self) -> ShutdownSignal {
        ShutdownSignal(self.phase.subscribe())
    }

    pub(super) fn spawn(&mut self, circuit: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn(circuit);
    }

    /// Release the next circuit that ended. Without circuits this never returns.
    pub(super) async fn reap(&mut self) {
        match self.tasks.join_next().await {
            Some(ended) => report(ended),
            None => std::future::pending().await,
        }
    }

    /// End every circuit. This returns once none of them runs any more.
    pub(super) async fn drain(self, deadline: Duration) -> DrainReport {
        self.drain_within(deadline, CLOSE_DEADLINE).await
    }

    async fn drain_within(mut self, drain: Duration, close: Duration) -> DrainReport {
        let open = self.tasks.len();
        self.phase.send_replace(Phase::Draining);
        self.join_until(Instant::now() + drain).await;
        let late = self.tasks.len();
        self.phase.send_replace(Phase::Closing);
        self.join_until(Instant::now() + close).await;
        let abandoned = self.tasks.len();
        self.tasks.abort_all();
        self.join_until(Instant::now() + CANCEL_DEADLINE).await;
        DrainReport {
            open,
            late,
            abandoned,
        }
    }

    async fn join_until(&mut self, deadline: Instant) {
        let _ = timeout_at(deadline, async {
            while let Some(ended) = self.tasks.join_next().await {
                report(ended);
            }
        })
        .await;
    }
}

/// The panic hook has already printed the details of a panic.
fn report(ended: Result<(), JoinError>) {
    if ended.is_err_and(|error| error.is_panic()) {
        warn!("circuit task panicked");
    }
}

/// A task that ends with its owner.
#[derive(Debug)]
pub(super) struct OwnedTask(JoinHandle<()>);

impl OwnedTask {
    pub(super) const fn new(task: JoinHandle<()>) -> Self {
        Self(task)
    }
}

impl Drop for OwnedTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A task that serves the relay as a whole. Dropping it cancels the task.
#[derive(Debug)]
pub(super) struct Worker {
    name: &'static str,
    task: JoinSet<()>,
}

impl Worker {
    pub(super) fn spawn(
        name: &'static str,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        let mut task = JoinSet::new();
        task.spawn(work);
        Self { name, task }
    }

    /// Wait for the unexpected end of the task and return its name.
    pub(super) async fn ended(&mut self) -> &'static str {
        let _ = self.task.join_next().await;
        self.name
    }

    /// Cancel the task and wait until it no longer uses anything.
    pub(super) async fn cancel(mut self) {
        self.task.abort_all();
        self.finish(CANCEL_DEADLINE).await;
    }

    /// Wait for a task that ends by itself. Cancel it when the time is over.
    pub(super) async fn finish(mut self, deadline: Duration) {
        if timeout(deadline, self.task.join_next()).await.is_err() {
            warn!(task = self.name, "relay task did not end in time");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// Longer than any test should take, so only a hang reaches it.
    const NEVER: Duration = Duration::from_secs(600);
    const SHORT: Duration = Duration::from_millis(30);

    /// Counts a circuit whose task no longer holds anything.
    struct Released(Arc<AtomicUsize>);
    impl Drop for Released {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn circuits_that_follow_the_signal_drain_without_waiting() {
        let mut circuits = Circuits::new();
        for _ in 0..3 {
            let signal = circuits.signal();
            circuits.spawn(async move { signal.draining().await });
        }
        assert_eq!(
            circuits.drain_within(NEVER, NEVER).await,
            DrainReport {
                open: 3,
                late: 0,
                abandoned: 0
            }
        );
    }

    #[tokio::test]
    async fn a_late_circuit_still_completes_its_records() {
        let records = Arc::new(AtomicUsize::new(0));
        let mut circuits = Circuits::new();
        let signal = circuits.signal();
        let written = Arc::clone(&records);
        circuits.spawn(async move {
            tokio::select! {
                () = std::future::pending::<()>() => {}
                () = signal.closing() => {}
            }
            // Longer than the drain itself: its deadline must not cut this off.
            tokio::time::sleep(3 * SHORT).await;
            written.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(
            circuits.drain_within(SHORT, NEVER).await,
            DrainReport {
                open: 1,
                late: 1,
                abandoned: 0
            }
        );
        assert_eq!(records.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_relay_that_is_dropped_reaches_no_phase() {
        let circuits = Circuits::new();
        let signal = circuits.signal();
        let phase = async || {
            tokio::select! {
                () = signal.draining() => {}
                () = signal.closing() => {}
            }
        };
        timeout(SHORT, phase()).await.expect_err("the relay serves");
        drop(circuits);
        timeout(SHORT, phase())
            .await
            .expect_err("nothing was shut down in order");
    }

    #[tokio::test]
    async fn a_phase_outlives_the_drain_that_reached_it() {
        let circuits = Circuits::new();
        let signal = circuits.signal();
        circuits.drain_within(NEVER, NEVER).await;
        timeout(NEVER, async {
            signal.draining().await;
            signal.closing().await;
        })
        .await
        .expect("tasks outside the drain learn that the relay has stopped");
    }

    #[tokio::test]
    async fn a_stuck_circuit_is_cancelled_and_counted() {
        let released = Arc::new(AtomicUsize::new(0));
        let mut circuits = Circuits::new();
        let guard = Released(Arc::clone(&released));
        circuits.spawn(async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        });
        let signal = circuits.signal();
        circuits.spawn(async move { signal.draining().await });
        assert_eq!(
            circuits.drain_within(SHORT, SHORT).await,
            DrainReport {
                open: 2,
                late: 1,
                abandoned: 1
            }
        );
        assert_eq!(
            released.load(Ordering::SeqCst),
            1,
            "nothing runs any more when the drain returns"
        );
    }

    #[tokio::test]
    async fn ended_and_panicking_circuits_are_reaped() {
        let released = Arc::new(AtomicUsize::new(0));
        let mut circuits = Circuits::new();
        for index in 0..20 {
            let guard = Released(Arc::clone(&released));
            circuits.spawn(async move {
                let _guard = guard;
                assert!(index % 5 != 0, "injected circuit failure");
            });
        }
        for left in (0..20).rev() {
            circuits.reap().await;
            assert_eq!(circuits.tasks.len(), left);
        }
        assert_eq!(released.load(Ordering::SeqCst), 20);
        assert!(
            timeout(SHORT, circuits.reap()).await.is_err(),
            "nothing is left to reap"
        );
    }

    #[tokio::test]
    async fn dropping_the_owner_ends_every_circuit() {
        let released = Arc::new(AtomicUsize::new(0));
        let mut circuits = Circuits::new();
        let guard = Released(Arc::clone(&released));
        circuits.spawn(async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        });
        drop(circuits);
        while released.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn an_owned_task_ends_with_its_owner() {
        let released = Arc::new(AtomicUsize::new(0));
        let guard = Released(Arc::clone(&released));
        let task = OwnedTask::new(tokio::spawn(async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        }));
        tokio::task::yield_now().await;
        assert_eq!(released.load(Ordering::SeqCst), 0);
        drop(task);
        while released.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    }

    #[test]
    fn the_time_to_close_covers_one_whole_circuit() {
        assert!(CLOSE_DEADLINE > WORK_DEADLINE + RECORDS_DEADLINE);
    }

    #[tokio::test]
    async fn workers_report_their_end_and_release_what_they_hold() {
        let mut worker = Worker::spawn("sweep", async { panic!("injected worker failure") });
        assert_eq!(worker.ended().await, "sweep");
        worker.cancel().await;

        for ends_itself in [true, false] {
            let released = Arc::new(AtomicUsize::new(0));
            let guard = Released(Arc::clone(&released));
            let circuits = Circuits::new();
            let signal = circuits.signal();
            let worker = Worker::spawn("uptime", async move {
                let _guard = guard;
                signal.draining().await;
            });
            if ends_itself {
                circuits.drain_within(NEVER, NEVER).await;
                worker.finish(NEVER).await;
            } else {
                worker.cancel().await;
            }
            assert_eq!(released.load(Ordering::SeqCst), 1);
        }
    }
}
