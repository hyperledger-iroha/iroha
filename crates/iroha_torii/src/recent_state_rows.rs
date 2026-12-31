//! Recent executions whose certified State rows this node still proves.
//!
//! `POST /v1/ledger/state-proof/{height}` answers for the present height and for the few heights
//! before it that this window keeps (`specs/ledger_state_finality.md`). Block execution and
//! publication do nothing for the window: its worker copies references afterwards, and it gives
//! them back by count, by age and as soon as the State's execution pool fills up. Who may read is
//! never decided here.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use iroha_core::state::{KeyedExecution, State};
use iroha_futures::supervisor::ShutdownSignal;
use tokio::time::Instant;

use crate::ToriiCriticalWorkerExit;

/// Most heights before the present one. At ten blocks a second they cover three seconds.
pub(crate) const EARLIER_HEIGHTS: usize = 32;
/// How long a replaced execution stays, also if no block follows and the count never fills.
pub(crate) const EARLIER_AGE: Duration = Duration::from_secs(10);
/// How soon an expired or unaffordable execution goes while no block commits.
const CHECK_INTERVAL: Duration = Duration::from_millis(100);

struct Kept {
    execution: KeyedExecution,
    /// When the window learned of the next height.
    replaced: Option<Instant>,
}

/// Consecutive executions under one schema. The last one is the newest that the worker has seen.
#[derive(Default)]
pub(crate) struct RecentStateRows(Mutex<VecDeque<Kept>>);

impl RecentStateRows {
    /// The kept execution of one height.
    pub(crate) fn at(&self, height: u64) -> Option<KeyedExecution> {
        self.lock()
            .iter()
            .find(|kept| kept.execution.tip().height() == height)
            .map(|kept| kept.execution.clone())
    }

    /// The first and the last kept height.
    pub(crate) fn heights(&self) -> Option<(u64, u64)> {
        let kept = self.lock();
        let height = |kept: &Kept| kept.execution.tip().height();
        kept.front().map(height).zip(kept.back().map(height))
    }

    /// Take up what `state` published since the last call and let go of what is too much or too
    /// old. The caller drops the result, which can free many tree nodes.
    pub(crate) fn follow(&self, state: &State, now: Instant) -> Vec<KeyedExecution> {
        // Genesis has no certificate, so nobody can verify its rows.
        let [previous, present] = state
            .keyed_executions()
            .map(|execution| execution.filter(|execution| execution.tip().height() > 1));
        let pool = state.ivm_execution_budget();
        // Execution can always claim half of its pool, whatever the window holds.
        let crowded = pool.reserved_bytes() > pool.limit_bytes() / 2;
        let mut kept = self.lock();
        let mut dropped = Vec::new();
        // One missed height is still there. After a longer gap the window starts again.
        if let Some(previous) = previous.filter(|previous| extends(&kept, previous)) {
            push(&mut kept, previous, now);
        }
        let newest = kept.back().map(|last| last.execution.tip());
        match present {
            Some(present) if newest == Some(present.tip()) => {}
            Some(present) => {
                if !extends(&kept, &present) {
                    dropped.extend(kept.drain(..).map(|kept| kept.execution));
                }
                push(&mut kept, present, now);
            }
            None => dropped.extend(kept.drain(..).map(|kept| kept.execution)),
        }
        while kept.front().is_some_and(|first| {
            first
                .replaced
                .is_some_and(|at| crowded || now.duration_since(at) >= EARLIER_AGE)
                || kept.len() > EARLIER_HEIGHTS + 1
        }) {
            dropped.extend(kept.pop_front().map(|kept| kept.execution));
        }
        dropped
    }

    fn holds_earlier(&self) -> bool {
        self.lock().len() > 1
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Kept>> {
        // Every change leaves consecutive executions, also if the thread stops after it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether `next` directly follows the newest kept execution and shares its rows.
fn extends(kept: &VecDeque<Kept>, next: &KeyedExecution) -> bool {
    kept.back().is_some_and(|last| {
        last.execution.tip().height().checked_add(1) == Some(next.tip().height())
            && last.execution.same_schema(next)
    })
}

fn push(kept: &mut VecDeque<Kept>, execution: KeyedExecution, now: Instant) {
    if let Some(last) = kept.back_mut() {
        last.replaced = Some(now);
    }
    kept.push_back(Kept {
        execution,
        replaced: None,
    });
}

/// Keep `window` on the heels of `state` until shutdown.
pub(crate) async fn keep(
    window: Arc<RecentStateRows>,
    state: Arc<State>,
    shutdown: ShutdownSignal,
) -> ToriiCriticalWorkerExit {
    loop {
        // The height can be ahead of its rows during a publication, so wait for that one to end.
        let height = u64::try_from(state.committed_height()).unwrap_or(u64::MAX);
        tokio::select! {
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            () = state.wait_for_committed_height(height) => {}
        }
        let dropped = window.follow(&state, Instant::now());
        if !dropped.is_empty() {
            // Freeing a tree can take longer than an async thread may block.
            let freed = tokio::task::spawn_blocking(move || drop(dropped)).await;
            if freed.is_err_and(|error| error.is_panic()) {
                return ToriiCriticalWorkerExit::UnexpectedExit;
            }
        }
        tokio::select! {
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            () = state.wait_for_committed_height(height.saturating_add(1)) => {}
            () = tokio::time::sleep(CHECK_INTERVAL), if window.holds_earlier() => {}
        }
    }
}

#[cfg(test)]
mod tests;
