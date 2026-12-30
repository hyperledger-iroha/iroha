//! One isolated native validator's competing credit owner and pre-append observations.
//!
//! Requests, scheduler choices, replies and release notifications pass unchanged. The
//! observer spends actual State credits and refunds them only after the original
//! Prepare has parked. The harness never supplies a block or a refusal.

use std::{
    sync::{Arc, Weak},
    task::{Context, Waker},
};

use iroha_allocation::{
    AllocationBudget, AllocationRefusal, AllocationReservation, release::ReleaseRegistration,
};
use iroha_sumeragi::{availability::AvailableBody, message::Qc, types::Hash32};
use parking_lot::Mutex;

use super::{Commit, CommitWaitPhase, ExecSched, Stage};
use crate::{kura::Kura, state::State};

struct Probe {
    state: Arc<State>,
    kura: Arc<Kura>,
    held: Vec<AllocationReservation>,
    witness: ReleaseRegistration,
    foreign: Option<AllocationReservation>,
    preparing: Option<Qc>,
    parked: Option<Weak<Commit>>,
    retries: usize,
    publications: usize,
}

// The real-node scenario runs in its own process. Other seats in that process
// have distinct pool and State identities, even when they certify the same input.
static PROBE: Mutex<Option<Probe>> = Mutex::new(None);

pub(in crate::sumeragi) struct Watch;

impl Drop for Watch {
    fn drop(&mut self) {
        let probe = PROBE.lock().take();
        drop(probe);
    }
}

pub(in crate::sumeragi) fn watch(state: &Arc<State>, kura: &Arc<Kura>) -> Watch {
    let budget = state.ivm_execution_budget();
    let mut prepaid = budget
        .try_reserve(ReleaseRegistration::allocation_layout())
        .unwrap();
    let mut slot = PROBE.lock();
    assert!(slot.is_none());
    *slot = Some(Probe {
        state: Arc::clone(state),
        kura: Arc::clone(kura),
        held: Vec::with_capacity(64),
        witness: ReleaseRegistration::from_reservation(&mut prepaid).unwrap(),
        foreign: Some(AllocationBudget::new(1).try_reserve_bytes(1).unwrap()),
        preparing: None,
        parked: None,
        retries: 0,
        publications: 0,
    });
    Watch
}

impl Watch {
    pub(in crate::sumeragi) fn verify(&self, hash: Hash32, result: Hash32) {
        let slot = PROBE.lock();
        let probe = slot.as_ref().unwrap();
        let qc = probe.preparing.as_ref().expect("forward preparation");
        assert_eq!((qc.block_hash, qc.result), (hash, result));
        assert!(probe.parked.is_some(), "no capacity-bound Prepare wait");
        assert!(probe.held.is_empty() && probe.foreign.is_none());
        assert!(probe.retries > 0);
        assert_eq!(probe.publications, 1);
    }
}

impl Probe {
    fn assert_parent(&self, durable: usize) {
        assert_eq!(self.state.committed_height(), 1);
        assert_eq!(self.kura.exact_durable_blocks_count().unwrap(), durable);
    }

    fn assert_original(&self, body: &AvailableBody, qc: &Qc) {
        let head = self
            .parked
            .as_ref()
            .unwrap()
            .upgrade()
            .expect("still queued");
        assert_eq!((&head.block, &head.qc), (body, qc));
    }
}

/// Spend credits at the worker boundary after ordinary consensus and before Prepare.
pub(in crate::sumeragi) fn preparing(state: &Arc<State>, body: &AvailableBody, qc: &Qc) {
    let mut slot = PROBE.lock();
    let Some(probe) = slot.as_mut().filter(|p| Arc::ptr_eq(&p.state, state)) else {
        return;
    };
    assert_eq!(qc.height, 2);
    probe.assert_parent(1);
    if probe.parked.is_some() {
        probe.assert_original(body, qc);
        probe.retries += 1;
        return;
    }
    assert_eq!(probe.preparing.get_or_insert_with(|| qc.clone()), qc);
    let pool = state.ivm_execution_budget();
    // An unrelated real refund can make a previous observation ready before
    // the loop parks. In that case compete again on its ordinary retry.
    for _ in 0..64 {
        let free = pool.limit_bytes() - pool.reserved_bytes();
        if free == 0 {
            break;
        }
        if let Ok(owner) = pool.try_reserve_bytes(free) {
            assert!(probe.held.len() < probe.held.capacity());
            probe.held.push(owner);
        }
    }
}

/// Observe after ordinary scheduler polling. An already changed source proves no wait.
pub(in crate::sumeragi) fn observe(budget: &AllocationBudget, exec: &ExecSched, applied: u64) {
    let mut slot = PROBE.lock();
    let Some(probe) = slot
        .as_mut()
        .filter(|p| p.state.ivm_execution_budget().same_pool(budget))
    else {
        return;
    };
    let Some(wait) = &exec.commit_wait else {
        return;
    };
    if probe.parked.is_some() || wait.phase != CommitWaitPhase::Prepare {
        return;
    }
    let Some(AllocationRefusal::Capacity {
        requested_bytes,
        reserved_bytes,
        limit_bytes,
        release,
    }) = exec
        .preparation_refusal()
        .and_then(super::PublicationDeferral::allocation_refusal)
    else {
        return;
    };
    let head = exec.commits.front().unwrap();
    assert_eq!(Some(&head.qc), probe.preparing.as_ref());
    assert_eq!((wait.height, wait.block_hash), (2, head.qc.block_hash));
    assert_eq!((exec.applied(), applied), (1, 1));
    assert!(exec.running.is_none() && exec.stage == Stage::Fresh && !exec.appended);
    assert_eq!(exec.wakeup(), u64::MAX);
    assert_eq!(release, &wait.release);
    assert!(budget.is_source_of(release));
    assert_eq!(*limit_bytes, budget.limit_bytes());
    assert!(*requested_bytes <= *limit_bytes);
    assert!(*requested_bytes > limit_bytes.saturating_sub(*reserved_bytes));
    assert!(!probe.held.is_empty());
    let mut cx = Context::from_waker(Waker::noop());
    if probe.witness.poll_wait(release, &mut cx).is_ready() {
        return;
    }
    probe.assert_parent(1);
    let foreign = probe.foreign.take().unwrap();
    assert!(!foreign.allocation_budget().is_source_of(release));
    drop(foreign);
    if probe.witness.poll_wait(release, &mut cx).is_ready() {
        // A concurrent same-pool refund raced the check. Await a fresh wait.
        probe.foreign = Some(AllocationBudget::new(1).try_reserve_bytes(1).unwrap());
        return;
    }
    probe.parked = Some(Arc::downgrade(head));
    probe.held.clear();
    assert!(probe.witness.poll_wait(release, &mut cx).is_ready());
}

/// The State worker receives Commit only after the original durable append.
pub(in crate::sumeragi) fn publishing(state: &Arc<State>, body: &AvailableBody, qc: &Qc) {
    let mut slot = PROBE.lock();
    let Some(probe) = slot.as_mut().filter(|p| Arc::ptr_eq(&p.state, state)) else {
        return;
    };
    probe.assert_original(body, qc);
    probe.assert_parent(2);
    probe.publications += 1;
}
