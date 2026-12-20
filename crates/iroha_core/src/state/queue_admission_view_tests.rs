//! Queue readers must let a publisher acquire the lane fence between view attempts.

use std::{
    sync::{Arc, mpsc},
    task::{Context, Wake, Waker},
    thread,
    time::Duration,
};

use iroha_config::parameters::actual::Queue as QueueConfig;
use iroha_primitives::time::TimeSource;

use super::{State, World};
use crate::{kura::Kura, query::store::LiveQueryStore, queue::Queue};

struct RetryProbe {
    state: Arc<State>,
    observed: mpsc::Sender<bool>,
}

impl Wake for RetryProbe {
    fn wake(self: Arc<Self>) {
        // Run synchronously at the first failed attempt's reader release. A
        // competing thread polling the fence could miss the gap between retries.
        let available = self.state.lane_lifecycle_lock.try_lock().is_some();
        let _ = self.observed.send(available);
    }
}

fn check_contended_view(operation: impl FnOnce(&Queue, &State) + Send + 'static) {
    const TIMEOUT: Duration = Duration::from_secs(30);
    let state = Arc::new(State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let queue = Queue::test(QueueConfig::default(), &TimeSource::new_system());
    let (observed, released) = mpsc::channel();
    let waker = Waker::from(Arc::new(RetryProbe {
        state: Arc::clone(&state),
        observed,
    }));
    let mut registration =
        crate::unit_test_support::release_registration(&state.ivm_execution_budget());
    let wait = state.transactions.reader_release_wait_for_tests();
    assert!(
        registration
            .poll_wait(&wait, &mut Context::from_waker(&waker))
            .is_pending()
    );

    let reader = Arc::clone(&state);
    let (done, finished) = mpsc::channel();
    // View acquisition reads membership before the prepared cache. Holding
    // the latter forces a real Busy result after membership was observed.
    let writer = state.pipeline_ivm_prepared_cache.write();
    let worker = thread::spawn(move || {
        operation(&queue, &reader);
        drop((queue, reader));
        let _ = done.send(());
    });
    let available = released.recv_timeout(TIMEOUT);
    // Always release the writer before asserting, including on a regression.
    drop(writer);
    finished
        .recv_timeout(TIMEOUT)
        .expect("queue reader resumed");
    worker.join().expect("queue reader");
    assert!(
        available.expect("first contended view released its membership reader"),
        "queue reader held the lane fence across a busy State view"
    );
}

#[test]
fn gossip_releases_the_lane_fence_before_retrying_a_busy_view() {
    check_contended_view(|queue, state| {
        assert!(queue.gossip_batch_with_state(1, state).is_empty());
    });
}

#[test]
fn ingress_releases_the_lane_fence_during_retry_and_keeps_it_during_admission() {
    check_contended_view(|queue, state| {
        queue
            .with_ingress_admission(state, 0, |_| {
                assert!(state.lane_lifecycle_lock.try_lock().is_none());
            })
            .expect("admission against the stable view");
    });
}
