//! Pace pre-signed batches from their original arrival times, allowing writes to overlap replies.

use std::{future::Future, ops::Range, thread, time::Instant};

use futures_util::{StreamExt as _, stream};
use tokio::time::{Instant as Clock, sleep_until};

use super::{
    TxHash,
    accounting::{Schedule, SubmissionCounts},
};

type Counts = (SubmissionCounts, SubmissionCounts, SubmissionCounts);

#[derive(Clone, Copy)]
pub(super) struct Dispatch {
    pub schedule: Schedule,
    pub payments: usize,
    pub peers: usize,
    pub start: Instant,
    pub deadline: Instant,
}

impl Dispatch {
    pub fn run<F, R>(self, runtime: &tokio::runtime::Runtime, submit: F) -> Counts
    where
        F: Fn(usize, Range<usize>) -> R + Sync,
        R: Future<Output = eyre::Result<Vec<TxHash>>>,
    {
        thread::scope(|scope| {
            let submit = &submit;
            let handles: Vec<_> = (0..self.peers)
                .map(|peer| scope.spawn(move || runtime.block_on(self.run_peer(peer, submit))))
                .collect();
            let mut dispatched = SubmissionCounts::new(self.schedule);
            let mut acknowledged = SubmissionCounts::new(self.schedule);
            let mut partial = SubmissionCounts::new(self.schedule);
            for handle in handles {
                let (sent, acked, partial_acks) =
                    handle.join().expect("transfer dispatcher panicked");
                dispatched.merge(sent);
                acknowledged.merge(acked);
                partial.merge(partial_acks);
            }
            (dispatched, acknowledged, partial)
        })
    }

    #[expect(
        clippy::future_not_send,
        reason = "never spawned: `run` drives each peer's future with `runtime.block_on` on that peer's scoped thread, and the unit test awaits it on a current-thread runtime with a `Cell`-based submit, so it need not be Send"
    )]
    async fn run_peer<F, R>(self, peer: usize, submit: &F) -> Counts
    where
        F: Fn(usize, Range<usize>) -> R,
        R: Future<Output = eyre::Result<Vec<TxHash>>>,
    {
        let schedule = self.schedule;
        let batch_size = (schedule.offer_tps / 400).clamp(1, 64);
        // One second of this peer's scheduled requests bounds both live SDK futures
        // and connections even when ingress stalls. Other peers have independent capacity.
        let concurrency = schedule.offer_tps.div_ceil(batch_size * self.peers);
        let start = Clock::from_std(self.start);
        let deadline = Clock::from_std(self.deadline);
        let batches = (peer..self.payments.div_ceil(batch_size))
            .step_by(self.peers)
            .map(|batch| {
                let first = batch * batch_size;
                let end = (first + batch_size).min(self.payments);
                (first..end, start + schedule.arrival(end - 1))
            })
            .take_while(|(_, due)| *due < deadline && Clock::now() < deadline);
        let mut replies = stream::iter(batches)
            .map(|(range, due)| async move {
                sleep_until(due).await;
                let sent = Clock::now();
                if sent >= deadline {
                    return None;
                }
                let count = range.len();
                let result = submit(peer, range).await;
                Some((count, sent - start, Clock::now() - start, result))
            })
            .buffer_unordered(concurrency);
        let mut dispatched = SubmissionCounts::new(schedule);
        let mut acknowledged = SubmissionCounts::new(schedule);
        let mut partial = SubmissionCounts::new(schedule);
        let mut first_error = None;
        while let Some(reply) = replies.next().await {
            let Some((count, sent, received, result)) = reply else {
                continue;
            };
            dispatched.record(schedule, sent, count);
            match result {
                Ok(_) => acknowledged.record(schedule, received, count),
                Err(error) => {
                    let outcomes = error
                        .downcast_ref::<iroha::client::TransactionBatchAdmissionError>()
                        .and_then(|batch| batch.outcomes());
                    if let Some(rows) = outcomes {
                        partial.record_partial(
                            schedule,
                            received,
                            rows.iter().map(|row| row.status),
                        );
                    }
                    if first_error.is_none() {
                        if let Some(row) =
                            outcomes.and_then(|rows| rows.iter().find(|row| row.status != 202))
                        {
                            eprintln!(
                                "submit_worker={peer} first_unacknowledged_hash={} status={} reject_code={:?}",
                                row.signed_transaction_hash, row.status, row.reject_code
                            );
                        }
                        first_error = Some(error.to_string());
                    }
                }
            }
        }
        if let Some(error) = first_error {
            eprintln!("submit_worker={peer} first_batch_error={error}");
        }
        (dispatched, acknowledged, partial)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        sync::Mutex,
        time::Duration,
    };

    use super::*;

    const SCHEDULE: Schedule = Schedule {
        offer_tps: 1000,
        target_tps: 1000,
        warmup_secs: 0,
        window_secs: 1,
        windows: 2,
        latency_limit: Duration::from_secs(1),
    };

    #[test]
    fn run_offers_every_original_index_once_to_its_original_peer_including_the_tail() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        let seen = Mutex::new(Vec::new());
        let dispatch = Dispatch {
            schedule: SCHEDULE,
            peers: 4,
            payments: 17,
            start: Instant::now()
                .checked_sub(Duration::from_millis(500))
                .unwrap(),
            deadline: Instant::now() + Duration::from_secs(10),
        };
        let (sent, acked, partial) = dispatch.run(&runtime, |peer, range| {
            seen.lock()
                .unwrap()
                .extend(range.map(|index| (index, peer)));
            std::future::ready(Ok(Vec::new()))
        });
        let mut seen = seen.into_inner().unwrap();
        seen.sort_unstable();
        assert_eq!(
            seen,
            (0..17).map(|idx| (idx, idx / 2 % 4)).collect::<Vec<_>>()
        );
        assert_eq!((sent.total, acked.total, partial.total), (17, 17, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn overlap_is_bounded_and_accounted_at_actual_start_and_reply() {
        let start = Clock::now();
        let deadline = start + Duration::from_millis(1250);
        // At 4 singletons/s across two peers, two requests may overlap on each peer.
        let schedule = Schedule {
            offer_tps: 4,
            ..SCHEDULE
        };
        let dispatch = Dispatch {
            schedule,
            peers: 2,
            payments: 20,
            start: start.into_std(),
            deadline: deadline.into_std(),
        };
        let live = Cell::new(0);
        let peak = Cell::new(0);
        let seen = RefCell::new(Vec::new());
        let (sent, acked, partial) = dispatch
            .run_peer(0, &|_, range| {
                let now = Clock::now();
                assert!(now >= start + schedule.arrival(range.end - 1) && now < deadline);
                seen.borrow_mut().push(range.start);
                live.set(live.get() + 1);
                peak.set(peak.get().max(live.get()));
                let live = &live;
                async move {
                    tokio::time::sleep(Duration::from_millis(1100)).await;
                    live.set(live.get() - 1);
                    Ok(Vec::new())
                }
            })
            .await;
        assert_eq!(peak.get(), 2);
        assert_eq!(seen.into_inner(), [0, 2, 4]);
        assert_eq!((sent.total, acked.total, partial.total), (3, 3, 0));
        assert_eq!(sent.per_window, [2, 1]);
        assert_eq!(acked.per_window, [0, 2]);
    }
}
