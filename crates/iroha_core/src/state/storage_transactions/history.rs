//! Prepaid historical membership and original resumable pre-World preparation.
use super::{
    run_cell::{Cut, Runs, Work, Writer},
    run_merge::{admit_before_merge, is_pool_full},
    runs::{Run, build_list, list_layouts, run_from_rows, tip_bytes},
    *,
};
use concread::bptree::{OwnedWriteError, PlanningError};
use iroha_allocation::release::{DeferredReleaseBatch, ReleaseNotification};
use iroha_allocation::{AllocationRefusal, AllocationReservation, ChargedBufferError};

#[derive(Debug, Default)]
pub(super) struct IdentityState {
    loaned: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    retirement_observer: std::sync::OnceLock<Arc<()>>,
}
#[cfg(test)]
impl IdentityState {
    /// Observe this actual payload's retirement without retaining the charged owner.
    /// The marker is allocated only when a destruction-observer test requests it.
    pub(super) fn observe_retirement_for_tests(&self) -> std::sync::Weak<()> {
        Arc::downgrade(self.retirement_observer.get_or_init(|| Arc::new(())))
    }
}
pub(super) type Identity = Shared<IdentityState, AllocationCharge>;

/// Exact allocation of each of the three membership release controls: logical
/// membership, the history writer and the history reader lock.
pub(super) fn release_control_layout() -> Layout {
    ReleaseNotification::allocation_layout::<AllocationCharge>()
}

/// Local resource refusal, never a deterministic transaction or block verdict.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MembershipAdmissionError {
    /// The original membership or history lock is owned by another operation.
    #[error("transaction membership is busy")]
    Busy(iroha_allocation::release::ReleaseWait),
    /// The original configured pool refused this allocation.
    #[error("transaction membership capacity: {0}")]
    Capacity(AllocationRefusal),
    /// Checked native allocation planning failed.
    #[error("transaction membership planning failed: {0:?}")]
    Planning(PlanningError),
    /// A failed mutation poisoned the original native generation.
    #[error("transaction membership history is poisoned")]
    Poisoned,
    /// A different committed membership generation replaced this predecessor.
    #[error("transaction membership predecessor changed")]
    Changed(iroha_allocation::release::ReleaseWait),
    /// The allocator refused an already prepaid membership allocation.
    #[error("transaction membership allocator refused {requested_bytes} bytes")]
    Allocator {
        /// Actual requested layout size.
        requested_bytes: usize,
    },
    /// An ordinary signed carrier reached membership staging without its
    /// original pre-effect source allocation.
    #[error("ordinary carrier membership source was not prepaid")]
    SourceNotFunded,
}
impl MembershipAdmissionError {
    /// Borrow only the original resource release that can permit a retry.
    pub fn release_wait(&self) -> Option<&iroha_allocation::release::ReleaseWait> {
        match self {
            Self::Busy(wait) | Self::Changed(wait) => Some(wait),
            Self::Capacity(AllocationRefusal::Capacity { release, .. }) => Some(release),
            _ => None,
        }
    }
}
impl From<ChargedBufferError> for MembershipAdmissionError {
    fn from(error: ChargedBufferError) -> Self {
        match error {
            ChargedBufferError::Admission(e) => Self::Capacity(e),
            ChargedBufferError::Allocator { requested_bytes } => {
                Self::Allocator { requested_bytes }
            }
        }
    }
}
pub(super) fn physical_error(
    error: OwnedWriteError,
    wait: iroha_allocation::release::ReleaseWait,
) -> MembershipAdmissionError {
    match error {
        OwnedWriteError::Busy => MembershipAdmissionError::Busy(wait),
        OwnedWriteError::Changed => MembershipAdmissionError::Changed(wait),
        OwnedWriteError::Poisoned => MembershipAdmissionError::Poisoned,
    }
}
#[cfg(test)]
pub(super) fn new_identity(
    budget: &AllocationBudget,
) -> Result<Identity, MembershipAdmissionError> {
    let layout = Identity::layout();
    let mut reservation = budget
        .try_reserve(layout)
        .map_err(MembershipAdmissionError::Capacity)?;
    Ok(Identity::new(
        IdentityState::default(),
        reservation
            .try_split(layout)
            .expect("exact identity layout"),
    ))
}

/// One original preparation: the private successor of the generation it read.
/// Its allocations are admitted together, so a refusal leaves nothing behind
/// and a retry starts from the same tip and predecessor.
pub struct Pending {
    pub(super) predecessor: Identity,
    pub(super) latest: Option<Tip>,
    pub(super) replacement: bool,
    pub(super) next_sequence: u64,
    pub(super) work: Option<Work>,
    pub(super) next_identity: Option<Identity>,
    pub(super) baseline: Option<Cut>,
    leased: bool,
    // Last: clear the original loan and retire payloads before its actual wake.
    lease_release: Option<iroha_allocation::release::DeferredRelease>,
    pub(super) attachment_releases: DeferredReleaseBatch,
}
impl Pending {
    fn new(
        predecessor: Identity,
        latest: Option<Tip>,
        replacement: bool,
        next_sequence: u64,
        attachment_releases: DeferredReleaseBatch,
    ) -> Self {
        Self {
            predecessor,
            latest,
            replacement,
            next_sequence,
            work: None,
            next_identity: None,
            baseline: None,
            leased: false,
            lease_release: None,
            attachment_releases,
        }
    }
    pub(super) fn release_loan(&mut self) -> Option<iroha_allocation::release::DeferredRelease> {
        if self.leased {
            self.predecessor.loaned.store(false, Ordering::Release);
            self.leased = false;
        }
        self.lease_release.take()
    }
    /// The committed tip this successor adds to history. A replacement undoes
    /// that tip instead, and an empty tip has nothing to add.
    fn promoted(&self) -> Option<&Tip> {
        self.latest
            .as_ref()
            .filter(|tip| !self.replacement && tip.transactions.len() != 0)
    }
    fn advance(
        &mut self,
        storage: &TransactionsStorage,
        releases: &mut DeferredReleaseBatch,
    ) -> Result<(), MembershipAdmissionError> {
        if self.work.is_some() {
            return Ok(());
        }
        let (work, identity) = storage.try_history_writer(releases, |writer| {
            admit_before_merge(
                &storage.budget,
                &storage.blocks,
                || self.build_successor(storage, writer),
                is_pool_full,
            )
        })?;
        self.baseline = Some(work.predecessor().clone());
        self.work = Some(work);
        self.next_identity = Some(identity);
        Ok(())
    }
    /// Admit and build the next generation and identity under the acquired
    /// writer. The tip is shared, never copied: this takes a few handles
    /// however many keys the tip and the history hold.
    fn build_successor(
        &self,
        storage: &TransactionsStorage,
        writer: &Writer<'_>,
    ) -> Result<(Work, Identity), MembershipAdmissionError> {
        let overflow = || MembershipAdmissionError::Capacity(AllocationRefusal::DemandOverflow);
        let current = writer.current();
        let runs = current.runs();
        // A finished merge takes the places of its unchanged inputs here and
        // nowhere else, and never in a replacement. The merge funded the output.
        let (merged, output) = (!self.replacement)
            .then(|| storage.blocks.merged_runs(current))
            .flatten()
            .map_or((0..0, None), |(inputs, output)| (inputs, Some(output)));
        let promoted = self.promoted();
        let count = (runs.len() - merged.len())
            .checked_add(usize::from(output.is_some()))
            .and_then(|count| count.checked_add(usize::from(promoted.is_some())))
            .ok_or_else(overflow)?;
        let identity_layout = Identity::layout();
        let demand = list_layouts(count)?
            .into_iter()
            .try_fold(identity_layout.size(), |total, layout| {
                total.checked_add(layout.size())
            })
            .ok_or_else(overflow)?;
        // Distinguish a permanently impossible successor from credits retained
        // by readers or a merge: it needs both generations, the tip it shares
        // and the fixed controls at once.
        let required = current
            .charged_bytes()
            .checked_add(self.latest.as_ref().map_or(0, tip_bytes))
            .and_then(|total| total.checked_add(identity_layout.size()))
            .and_then(|total| total.checked_add(release_control_layout().size().checked_mul(3)?))
            .and_then(|total| total.checked_add(demand))
            .ok_or_else(overflow)?;
        let limit_bytes = storage.budget.limit_bytes();
        if required > limit_bytes {
            return Err(MembershipAdmissionError::Capacity(
                AllocationRefusal::ExceedsLimit {
                    requested_bytes: required,
                    limit_bytes,
                },
            ));
        }
        let mut reservation = storage
            .budget
            .try_reserve_bytes(demand)
            .map_err(MembershipAdmissionError::Capacity)?;
        let identity = funded_identity(&mut reservation)?;
        let next = build_list(
            count,
            runs[..merged.start]
                .iter()
                .cloned()
                .chain(output)
                .chain(runs[merged.end..].iter().cloned())
                .chain(promoted.cloned().map(Run::Tip)),
            &mut reservation,
        )?;
        debug_assert_eq!(reservation.remaining_bytes(), 0);
        Ok((Work::new(&storage.blocks, current.clone(), next), identity))
    }
}

/// Take one identity from an already admitted reservation.
fn funded_identity(
    reservation: &mut AllocationReservation,
) -> Result<Identity, MembershipAdmissionError> {
    let charge = reservation
        .try_split(Identity::layout())
        .expect("complete original identity layout was admitted");
    let shell = Reserved::<IdentityState, AllocationCharge>::try_new(charge).map_err(
        |(_charge, error)| MembershipAdmissionError::Allocator {
            requested_bytes: error.layout().size(),
        },
    )?;
    Ok(shell.initialize(IdentityState::default()))
}

/// Take one release control from an already admitted reservation.
fn funded_control(
    reservation: &mut AllocationReservation,
) -> Result<ReleaseNotification, MembershipAdmissionError> {
    let charge = reservation
        .try_split(release_control_layout())
        .expect("complete release control layout was admitted");
    ReleaseNotification::try_new_charged(charge).map_err(|(_charge, error)| {
        MembershipAdmissionError::Allocator {
            requested_bytes: error.layout().size(),
        }
    })
}

impl Drop for Pending {
    fn drop(&mut self) {
        // The actual release remains a last field, after the flag and all payloads.
        if self.leased {
            self.predecessor.loaned.store(false, Ordering::Release);
        }
    }
}

impl TransactionsStorage {
    /// Run one preparation under the original physical writer and preserve its
    /// source through success, refusal and unwind. The caller owns the batch
    /// before logical locks. An unwind of `prepare` poisons the writer.
    pub(super) fn try_history_writer<R>(
        &self,
        releases: &mut DeferredReleaseBatch,
        prepare: impl FnOnce(&Writer<'_>) -> Result<R, MembershipAdmissionError>,
    ) -> Result<R, MembershipAdmissionError> {
        let wait = self.history_release_wait();
        let writer = self
            .blocks
            .try_acquire_writer()
            .ok_or_else(|| MembershipAdmissionError::Busy(wait))?;
        self.history_released
            .guard(writer)
            .try_release_into_observed(
                releases,
                |writer| {
                    if writer.is_poisoned() {
                        Err(MembershipAdmissionError::Poisoned)
                    } else {
                        prepare(&writer)
                    }
                },
                || self.blocks.is_poisoned(),
            )
            .unwrap_or_else(|_| unreachable!("original physical history release family"))
    }

    /// Construct the sole historical representation from an explicit original pool.
    pub fn try_new(budget: AllocationBudget) -> Result<Self, MembershipAdmissionError> {
        budget.clone().with_deferred_refund_notifications(|_| {
            let control = release_control_layout();
            let [shell, runs] = list_layouts(0)?;
            let mut reservation = budget
                .try_reserve_layouts([shell, runs, Identity::layout(), control, control, control])
                .map_err(MembershipAdmissionError::Capacity)?;
            let history_released = funded_control(&mut reservation)?;
            let released = funded_control(&mut reservation)?;
            let active_released = funded_control(&mut reservation)?;
            let identity = funded_identity(&mut reservation)?;
            let empty = build_list(0, None, &mut reservation)?;
            debug_assert_eq!(reservation.remaining_bytes(), 0);
            Ok(Self {
                latest_block: TipStore::default(),
                blocks: Runs::new(empty, active_released),
                write_lock: Mutex::new(identity),
                released,
                history_released,
                budget,
                pending: Mutex::new(None),
                publication_sequence: AtomicU64::new(0),
            })
        })
    }
    /// Install decoded snapshot rows as one run, before this storage is shared.
    pub(super) fn restore_history(
        &mut self,
        mut rows: Vec<(Key, Value)>,
    ) -> Result<(), MembershipAdmissionError> {
        // A canonical snapshot is already ascending and unique. For any other
        // accepted spelling of a key, the last row wins as it did in the map.
        rows.sort_by_key(|(key, _)| *key);
        rows.dedup_by(|later, kept| {
            let repeated = later.0 == kept.0;
            if repeated {
                kept.1 = later.1;
            }
            repeated
        });
        let Some(run) = run_from_rows(&self.budget, &rows)? else {
            return Ok(());
        };
        let mut reservation = self
            .budget
            .try_reserve_layouts(list_layouts(1)?)
            .map_err(MembershipAdmissionError::Capacity)?;
        self.blocks
            .restore(build_list(1, Some(run), &mut reservation)?);
        Ok(())
    }

    /// Return the unchanged admission owner after a later physical attachment
    /// refusal. The caller has already released World and all sibling writers.
    pub(crate) fn retain_preparation(&self, mut original: Pending) {
        self.budget.with_deferred_refund_notifications(|_| {
            // This method is called only after the enclosing aggregate releases
            // all physical fences. No other accepted preparation may be displaced.
            let guard = self.released.guard(self.write_lock.lock());
            let mut pending = self.pending.lock();
            let current = Identity::ptr_eq(&original.predecessor, &guard);
            if current {
                assert!(
                    original.leased && pending.is_none(),
                    "exclusive original preparation loan"
                );
            }
            let notice = original.release_loan();
            let attachments = std::mem::replace(
                &mut original.attachment_releases,
                self.released.deferred_batch(),
            );
            let stale = if current {
                *pending = Some(original);
                None
            } else {
                Some(original)
            };
            drop(pending);
            drop(guard);
            drop(stale);
            drop(attachments);
            drop(notice);
        });
    }
    /// Add the original previous tip to one private generation before
    /// acquiring World or any State effect/publication fence. The returned owner
    /// holds no physical writer; attaching it still checks its exact predecessor.
    pub(crate) fn prepare_next_block(
        &self,
        replacement: bool,
    ) -> Result<Pending, MembershipAdmissionError> {
        self.budget.with_deferred_refund_notifications(|_| {
            // This custody is declared before either lock so actual retained
            // notices also retire after both locks on unwind, not only success.
            let mut physical_releases = self.history_released.deferred_batch();
            let mut retired = None;
            let wait = self.released.observe();
            let guard = self
                .write_lock
                .try_lock()
                .ok_or_else(|| MembershipAdmissionError::Busy(wait.clone()))?;
            let guard = self.released.guard(guard);
            if guard.loaned.load(Ordering::Acquire) {
                let identity = guard.clone();
                drop(guard);
                // Observe after this read-only acquisition releases; its own
                // release must not turn an outstanding loan into a busy loop.
                let after_release = self.released.observe();
                return Err(MembershipAdmissionError::Busy(
                    if identity.loaned.load(Ordering::Acquire) {
                        after_release
                    } else {
                        wait
                    },
                ));
            }
            let next_sequence = self
                .publication_sequence
                .load(Ordering::Relaxed)
                .checked_add(2)
                .ok_or(MembershipAdmissionError::Planning(PlanningError::Overflow))?;
            let mut pending = self.pending.lock();
            if pending.as_ref().is_some_and(|p| {
                !Identity::ptr_eq(&p.predecessor, &guard) || p.replacement != replacement
            }) {
                retired = pending.take();
            }
            let original = pending.get_or_insert_with(|| {
                Pending::new(
                    guard.clone(),
                    self.latest_block.load_full(),
                    replacement,
                    next_sequence,
                    self.released.deferred_batch(),
                )
            });
            #[cfg(test)]
            tests::panic_before_advance();
            let result = original.advance(self, &mut physical_releases);
            let mut ready = result
                .is_ok()
                .then(|| pending.take().expect("completed original preparation"));
            if let Some(ready) = ready.as_mut() {
                ready.predecessor.loaned.store(true, Ordering::Release);
                ready.leased = true;
            }
            drop(pending);
            if let Some(ready) = ready.as_mut() {
                ready.lease_release = Some(guard.release_deferred(drop).1);
            } else {
                drop(guard);
            }
            drop(retired);
            result?;
            Ok(ready.expect("successful original preparation"))
        })
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
