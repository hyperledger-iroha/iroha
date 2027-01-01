//! Fair, bounded admission to the compute slots of DA ingest.
//!
//! One request needs several jobs with replay and custody decisions between them. It takes one
//! place in the lane for all of them, and its jobs then wait for a slot. A request that reaches a
//! full lane is refused before any work, and an admitted one is never refused halfway because
//! another request computes. Waiting requests keep their payload in memory, so places are few.

use std::{num::NonZeroUsize, sync::Arc};

use axum::http::StatusCode;
use iroha_data_model::account::AccountId;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
    panic_recovery,
    shares::{Share, Shares},
};

/// Admitted requests for each compute slot, with the one that computes.
const PLACES_PER_SLOT: usize = 4;

type Refusal = (StatusCode, String);

/// The compute slots and the places in front of them.
#[derive(Debug)]
pub struct ComputeLane {
    slots: Arc<Semaphore>,
    places: Arc<Semaphore>,
    /// Payloads that a resumable upload restores from disk. Body admission covers only bodies
    /// that arrive with their request, so no more of these are in memory than there are slots.
    restores: Arc<Semaphore>,
    /// A producer holds at most as many places as there are slots, a quarter of the lane.
    producers: Shares,
}

/// One admitted request. Every job keeps the place until the job has really ended.
#[derive(Clone, Debug)]
pub struct ComputePlace {
    slots: Arc<Semaphore>,
    restores: Arc<Semaphore>,
    held: Arc<(OwnedSemaphorePermit, Share)>,
}

impl ComputeLane {
    /// Let `slots` jobs run at once. The configuration bounds `slots` far below the semaphore's
    /// own limit.
    pub fn new(slots: NonZeroUsize) -> Self {
        let slots = slots.get();
        let places = slots
            .saturating_mul(PLACES_PER_SLOT)
            .min(Semaphore::MAX_PERMITS);
        Self {
            slots: Arc::new(Semaphore::new(slots)),
            places: Arc::new(Semaphore::new(places)),
            restores: Arc::new(Semaphore::new(slots)),
            producers: Shares::new(u64::try_from(slots).unwrap_or(u64::MAX)),
        }
    }

    /// Admit one request of `producer`, or refuse it at once.
    ///
    /// # Errors
    ///
    /// Answers `429` if the producer holds its share and `503` if the lane is full.
    pub fn enter(&self, producer: &AccountId) -> Result<ComputePlace, Refusal> {
        let share = self
            .producers
            .try_take(producer.to_string(), 1)
            .ok_or_else(|| {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    "DA producer already has a request in progress".to_owned(),
                )
            })?;
        let place = Arc::clone(&self.places).try_acquire_owned().map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "DA ingest compute capacity is saturated".to_owned(),
            )
        })?;
        Ok(ComputePlace {
            slots: Arc::clone(&self.slots),
            restores: Arc::clone(&self.restores),
            held: Arc::new((place, share)),
        })
    }
}

async fn wait_for(permits: &Arc<Semaphore>) -> Result<OwnedSemaphorePermit, Refusal> {
    Arc::clone(permits).acquire_owned().await.map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "DA ingest compute lane is closed".to_owned(),
        )
    })
}

impl ComputePlace {
    /// Wait until one more restored payload may be in memory. Hold the permit as long as it is.
    ///
    /// # Errors
    ///
    /// Answers `503` if the lane is closed.
    pub async fn restored_payload(&self) -> Result<OwnedSemaphorePermit, Refusal> {
        wait_for(&self.restores).await
    }

    /// Wait for a slot and run `job` on a blocking thread.
    ///
    /// Slots are given in the order of arrival. The physical worker owns its slot and the place,
    /// so dropping the request future admits nobody else while the computation still runs.
    ///
    /// # Errors
    ///
    /// Returns the job's own refusal, or `500` if the job panicked.
    pub async fn run<T, F>(&self, job: F) -> Result<T, Refusal>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, Refusal> + Send + 'static,
    {
        let slot = wait_for(&self.slots).await?;
        let place = Arc::clone(&self.held);
        panic_recovery::join_recoverable(panic_recovery::spawn_blocking_recoverable(move || {
            let result = job();
            drop((slot, place));
            result
        }))
        .await
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("DA ingest compute worker failed: {err}"),
            )
        })?
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };

    use iroha_test_samples::{ALICE_ID, BOB_ID};

    use super::*;
    use crate::test_utils::HANG_LIMIT;

    fn producer(seed: u8) -> AccountId {
        let key =
            iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519);
        AccountId::new(key.public_key().clone())
    }

    /// Start a job that reports its start and runs until it is told to end.
    fn held_job(
        place: ComputePlace,
        started: mpsc::Sender<usize>,
        id: usize,
    ) -> (
        tokio::task::JoinHandle<Result<usize, Refusal>>,
        mpsc::Sender<()>,
    ) {
        let (release, released) = mpsc::channel::<()>();
        let task = tokio::spawn(async move {
            place
                .run(move || {
                    started.send(id).expect("report the start");
                    let _ = released.recv();
                    Ok(id)
                })
                .await
        });
        (task, release)
    }

    #[test]
    fn a_producer_and_the_lane_have_separate_limits() {
        let lane = ComputeLane::new(NonZeroUsize::MIN);
        let mut places = vec![lane.enter(&ALICE_ID).expect("the lane is empty")];
        let refused = lane.enter(&ALICE_ID).expect_err("one producer, one place");
        assert_eq!(refused.0, StatusCode::TOO_MANY_REQUESTS);
        for seed in 1..PLACES_PER_SLOT {
            let seed = u8::try_from(seed).expect("few places");
            places.push(lane.enter(&producer(seed)).expect("another producer"));
        }
        let refused = lane.enter(&BOB_ID).expect_err("the lane is full");
        assert_eq!(refused.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            lane.producers.held(&BOB_ID.to_string()),
            0,
            "a refusal costs the producer nothing"
        );
        drop(places.remove(0));
        lane.enter(&BOB_ID).expect("the place is free again");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn admitted_jobs_wait_for_a_slot_and_never_exceed_the_limit() {
        const SLOTS: NonZeroUsize = NonZeroUsize::new(2).unwrap();
        let lane = ComputeLane::new(SLOTS);
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let jobs = (0..SLOTS.get() * PLACES_PER_SLOT).map(|id| {
            let seed = u8::try_from(id / SLOTS.get() + 1).expect("few producers");
            let place = lane.enter(&producer(seed)).expect("the lane has room");
            let (running, peak) = (Arc::clone(&running), Arc::clone(&peak));
            async move {
                // One request runs several jobs and keeps its place between them.
                for _ in 0..3 {
                    let (running, peak) = (Arc::clone(&running), Arc::clone(&peak));
                    place
                        .run(move || {
                            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                            peak.fetch_max(now, Ordering::SeqCst);
                            std::thread::yield_now();
                            running.fetch_sub(1, Ordering::SeqCst);
                            Ok(())
                        })
                        .await?;
                }
                Ok::<_, Refusal>(())
            }
        });
        let results = tokio::time::timeout(HANG_LIMIT, futures::future::join_all(jobs))
            .await
            .expect("every admitted job runs");
        for result in results {
            result.expect("no admitted request is refused");
        }
        assert!(peak.load(Ordering::SeqCst) <= SLOTS.get());
        assert_eq!(lane.places.available_permits(), 8);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_request_keeps_its_slot_and_place_until_its_job_ends() {
        let lane = ComputeLane::new(NonZeroUsize::MIN);
        let (started, starts) = mpsc::channel();
        let place = lane.enter(&ALICE_ID).expect("the lane is empty");
        let (task, release) = held_job(place, started, 0);
        starts.recv_timeout(HANG_LIMIT).expect("the job starts");
        task.abort();
        assert!(task.await.expect_err("aborted").is_cancelled());
        assert_eq!(lane.slots.available_permits(), 0);
        assert_eq!(
            lane.enter(&ALICE_ID).expect_err("still computing").0,
            StatusCode::TOO_MANY_REQUESTS
        );
        release.send(()).expect("the job still runs");
        let slot = tokio::time::timeout(HANG_LIMIT, lane.slots.acquire())
            .await
            .expect("the finished job returns its slot")
            .expect("the lane stays open");
        drop(slot);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_waiting_request_that_goes_away_runs_nothing() {
        let lane = ComputeLane::new(NonZeroUsize::MIN);
        let (started, starts) = mpsc::channel();
        let (first, release) = held_job(
            lane.enter(&ALICE_ID).expect("the lane is empty"),
            started.clone(),
            1,
        );
        assert_eq!(starts.recv_timeout(HANG_LIMIT), Ok(1));
        let mut waiting = Box::pin(async {
            let place = lane.enter(&BOB_ID).expect("a waiting place");
            place
                .run(move || {
                    started
                        .send(2)
                        .map_err(|_| unreachable!("the test listens"))
                })
                .await
        });
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        drop(waiting);
        lane.enter(&BOB_ID).expect("its place is free at once");
        release.send(()).expect("the first job still runs");
        assert_eq!(first.await.expect("join"), Ok(1));
        assert!(
            starts.try_recv().is_err(),
            "the abandoned job must not reach a worker"
        );
    }

    #[tokio::test]
    async fn restored_payloads_wait_for_each_other_without_holding_a_slot() {
        let lane = ComputeLane::new(NonZeroUsize::MIN);
        let first = lane.enter(&ALICE_ID).expect("the lane is empty");
        let second = lane.enter(&BOB_ID).expect("another producer");
        let restored = first.restored_payload().await.expect("the first payload");
        let mut waiting = Box::pin(second.restored_payload());
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        assert_eq!(first.run(|| Ok(1)).await, Ok(1), "slots stay available");
        drop(restored);
        let _next = tokio::time::timeout(HANG_LIMIT, waiting)
            .await
            .expect("the next payload may be restored")
            .expect("the lane stays open");
    }

    #[tokio::test]
    async fn a_panicking_job_returns_its_slot() {
        let lane = ComputeLane::new(NonZeroUsize::MIN);
        let place = lane.enter(&ALICE_ID).expect("the lane is empty");
        let failed = place
            .run(|| -> Result<(), Refusal> { panic!("intentional DA job panic") })
            .await
            .expect_err("the job panicked");
        assert_eq!(failed.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(place.run(|| Ok(7)).await, Ok(7));
    }
}
