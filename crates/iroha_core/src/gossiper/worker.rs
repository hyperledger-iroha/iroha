//! Sequential gossip work retaining the original envelope through local retry.
//!
//! One worker owns three kinds of work. The periodic tick releases due resends and offers
//! one wire batch. The admission wake forwards fresh admissions between ticks: the first
//! wake arms a deadline `linger` ahead, later wakes keep that deadline, and a full wire batch
//! leaves at once. Incoming gossip is admitted one message at a time.
use super::{ExecutionDeferred, RetainedGossip, TransactionGossip, TransactionGossiperStartError};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use std::{sync::Arc, time::Duration};
use tokio::{
    runtime::RuntimeFlavor,
    sync::{Notify, mpsc},
    time::Instant,
};

/// Fresh admissions still waiting for their first offer to peers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FreshBacklog {
    /// Nothing to forward now: none wait, or relay back-pressure leaves them to the tick.
    Idle,
    /// Less than one wire batch arrived after the last offer: wait for companions.
    Linger,
    /// A full wire batch waits, or the last offer left older admissions behind: send now.
    Ready,
}

/// One actor owns periodic fanout, the forward of fresh admissions and the borrowed
/// original incoming attempt.
pub(super) trait Handler: Send + 'static {
    /// Perform periodic outgoing queue fanout.
    fn tick(&mut self);
    /// Offer one bounded wire batch of fresh admissions and classify what still waits.
    fn forward(&mut self) -> FreshBacklog;
    /// Classify fresh admissions without sending anything.
    fn fresh_backlog(&self) -> FreshBacklog;
    /// Complete admission or return its exact unfinished local cause.
    fn incoming(
        &mut self,
        message: &RetainedGossip<Arc<TransactionGossip>>,
    ) -> Result<(), ExecutionDeferred>;
}

/// When the worker offers transactions.
pub(super) struct Schedule {
    /// Period of the tick that releases due resends.
    pub(super) period: Duration,
    /// Longest a fresh admission waits for companions before its first forward.
    pub(super) linger: Duration,
    /// Notified after admissions join the fresh gossip list.
    pub(super) fresh: Arc<Notify>,
}

/// Original source, transport owner and refusal, held without a second allocation.
struct PendingIncoming {
    message: RetainedGossip<Arc<TransactionGossip>>,
    original: ExecutionDeferred,
}

/// Start on a runtime capable of handing off a blocked executor core.
pub(super) fn start<H: Handler>(
    schedule: Schedule,
    messages: mpsc::Receiver<RetainedGossip<Arc<TransactionGossip>>>,
    shutdown: ShutdownSignal,
    handle: H,
) -> Result<Child, TransactionGossiperStartError> {
    if schedule.period.is_zero() {
        return Err(TransactionGossiperStartError::ZeroPeriod);
    }
    let runtime = tokio::runtime::Handle::try_current()
        .map_err(|_| TransactionGossiperStartError::MissingRuntime)?;
    if runtime.runtime_flavor() != RuntimeFlavor::MultiThread {
        return Err(TransactionGossiperStartError::UnsupportedRuntime);
    }
    Ok(Child::new(
        runtime.spawn(run(schedule, messages, shutdown, handle)),
        OnShutdown::Drain,
    ))
}

fn attempt<H: Handler>(
    message: RetainedGossip<Arc<TransactionGossip>>,
    handle: &mut H,
) -> Option<PendingIncoming> {
    match handle.incoming(&message) {
        Ok(()) => None,
        Err(original) => Some(PendingIncoming { message, original }),
    }
}

/// Deadline of the next forward pass. A lingering backlog keeps an armed deadline, so a
/// steady stream of admissions cannot postpone its first forward.
fn forward_deadline(
    armed: Option<Instant>,
    backlog: FreshBacklog,
    now: Instant,
    linger: Duration,
) -> Option<Instant> {
    match backlog {
        FreshBacklog::Idle => None,
        FreshBacklog::Ready => Some(now),
        FreshBacklog::Linger if cfg!(all(test, sumeragi_core_mutation = "HC1027")) => {
            Some(now + linger)
        }
        FreshBacklog::Linger => Some(armed.unwrap_or(now + linger)),
    }
}

async fn run<H: Handler>(
    Schedule {
        period,
        linger,
        fresh,
    }: Schedule,
    mut messages: mpsc::Receiver<RetainedGossip<Arc<TransactionGossip>>>,
    shutdown: ShutdownSignal,
    mut handle: H,
) {
    let mut timer = tokio::time::interval(period);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // This inline slot exists before the first physical attempt. A refused
    // attempt neither allocates retry storage nor emits a transaction verdict.
    let mut pending: Option<PendingIncoming> = None;
    // Armed by fresh admissions; cleared once a forward pass finds nothing left to send.
    let mut forward_at: Option<Instant> = None;
    let mut outbound_last = false;
    loop {
        // Yield one turn to a waiting message after a tick or forward. A retained
        // source still owns the inbound slot until its periodic retry completes.
        let inbound_turn = pending.is_none()
            && (outbound_last || cfg!(all(test, sumeragi_core_mutation = "HC1044")))
            && !cfg!(all(test, sumeragi_core_mutation = "HC1043"))
            && !messages.is_empty();
        let forward_due = async {
            // An already due deadline must beat a busy inbox on the outbound turn,
            // even if the timer would round the deadline up to the next millisecond.
            if let Some(at) = forward_at
                && at > Instant::now()
            {
                tokio::time::sleep_until(at).await;
            }
        };
        let forwarded = tokio::select! {
            biased;
            () = shutdown.receive() => break,
            _ = timer.tick(), if !inbound_turn => {
                outbound_last = true;
                tokio::task::block_in_place(|| {
                    if let Some(PendingIncoming { message, original }) = pending.take() {
                        // Keep the old cause until the same source actually starts its
                        // next physical attempt; no fabricated pool/release wait exists.
                        drop(original);
                        pending = attempt(message, &mut handle);
                    }
                    handle.tick();
                });
                false
            }
            () = forward_due, if forward_at.is_some() && !inbound_turn => {
                outbound_last = true;
                let backlog = tokio::task::block_in_place(|| handle.forward());
                forward_at = forward_deadline(None, backlog, Instant::now(), linger);
                true
            }
            Some(message) = messages.recv(), if pending.is_none() => {
                outbound_last = false;
                pending = tokio::task::block_in_place(|| attempt(message, &mut handle));
                false
            }
            () = fresh.notified() => false,
        };
        if !forwarded {
            // Ticks, relayed admissions and local admissions all change the fresh backlog.
            // A forward pass already classified what it left; back-pressure leaves it idle.
            forward_at =
                forward_deadline(forward_at, handle.fresh_backlog(), Instant::now(), linger);
        }
        tokio::task::yield_now().await;
    }
    // Shutdown explicitly cancels the one pending source and its original cause.
    // The mailbox is dropped after active physical work has naturally returned.
    drop(pending);
    iroha_logger::debug!(
        "Shutting down transactions gossiper after cancelling pending retry and draining current work"
    );
}

#[cfg(test)]
mod tests;
