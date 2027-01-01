//! Mandatory rollback-local quantity commitments independent of optional proof tapes.
//!
//! Physical shortage defers the original local attempt before the business callback.
//! Unsupported mutation coverage remains a deterministic nonexportable status; it
//! must not be replaced with an optional archive-capacity observation in D7.

use super::super::fastpq_quantity_write_plan::QuantityWritePlanError;
use super::*;
mod finalized_source;
use crate::execution_attempt::ExecutionDeferred;
use finalized_source::FinalizedQuantitySource;
pub use finalized_source::{AdmittedQuantityArchive, CapturedExecWitness, CapturedQuantityEntry};
use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBufferError};
use iroha_data_model::fastpq::{FastpqExecutionEffectCommitmentV1, FastpqExecutionEffectRefV1};

/// One fixed-width source journal and its parent occurrence at original preparation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    commitment: FastpqExecutionEffectCommitmentV1,
    baseline: Option<FastpqExecutionEffectCommitmentV1>,
}

/// Exact deterministic coverage evidence from the original mutation boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CoverageGap {
    /// An original quantity storage owner observed an untyped actual write or mutable lease.
    RawQuantityWrite,
    /// At least one exact typed port applied, but the complete operation did not finish.
    PartialTypedOperation,
}

/// Original source journal; optional tape refusal never sets this status.
#[derive(Default)]
pub(super) struct QuantityCommitmentJournal {
    entries: QuantityArchiveMap<Entry>,
    parent_backing: Option<ChargedBuffer<(Hash, Entry)>>,
    unsupported: Option<CoverageGap>,
    /// Local custody violation; never serialized as unsupported operation semantics.
    invalid: bool,
    sealed: Option<iroha_allocation::ChargedShared<FinalizedQuantitySource>>,
}

impl QuantityCommitmentJournal {
    /// Every retained commitment in source order with the coverage status.
    #[cfg(test)]
    pub(super) fn facts_for_test(&self) -> String {
        format!(
            "{:?} {:?} {}",
            self.entries.iter().collect::<Vec<_>>(),
            self.unsupported,
            self.invalid
        )
    }

    /// Rows the present physical table can hold.
    #[cfg(test)]
    pub(super) fn capacity_for_test(&self) -> usize {
        self.entries.capacity_after(None)
    }

    pub(super) fn plan_appends(&mut self, count: usize, scratch: &AllocationBudget) {
        self.entries.plan_appends(count, scratch);
    }

    pub(super) fn unsupported(&mut self, issue: CoverageGap) {
        if self.unsupported.is_none() {
            self.unsupported = Some(issue);
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.invalid = true;
    }

    #[cfg(test)]
    pub(super) fn coverage_gap(&self) -> Option<CoverageGap> {
        self.unsupported
    }
    #[cfg(test)]
    pub(super) fn is_invalid(&self) -> bool {
        self.invalid
    }

    /// Verify original typed coverage before projecting any optional tape source seal.
    /// Report physical presence separately: an explicit zero-count row participates
    /// in the journal inventory, while an implicit empty commitment does not.
    pub(super) fn original(
        &self,
        context: FastpqExecutionEffectContextV1,
    ) -> Result<(FastpqExecutionEffectCommitmentV1, bool), QuantityCaptureIssue> {
        if self.invalid || self.unsupported.is_some() {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let Some(commitment) = self.get(&context.entry.entry_hash) else {
            return Ok((FastpqExecutionEffectCommitmentV1::new(context), false));
        };
        if commitment.context() != &context {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        Ok((*commitment, true))
    }

    pub(super) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn get(&self, hash: &Hash) -> Option<&FastpqExecutionEffectCommitmentV1> {
        self.entries.get(hash).map(|entry| &entry.commitment)
    }

    /// Borrow live, covered rows in storage order. Indexed appends often keep
    /// source order, but a merged run can place any key at the next position.
    pub(super) fn covered_rows(
        &self,
    ) -> Option<impl Iterator<Item = (&Hash, &FastpqExecutionEffectCommitmentV1)>> {
        if self.invalid || self.unsupported.is_some() {
            return None;
        }
        Some(self.entries.iter().map(|(key, row)| (key, &row.commitment)))
    }

    /// Apply exactly the pre-admitted child replacements after original World apply.
    /// No admission, allocation, serialization or payload clone occurs here.
    pub(super) fn apply(&mut self, mut pending: Self) {
        if self.sealed.is_some() || pending.sealed.is_some() {
            self.invalid = true;
            return;
        }
        self.invalid |= pending.invalid;
        if let Some(issue) = pending.unsupported {
            self.unsupported(issue);
        }
        let mut required = self.entries.len();
        for (hash, entry) in pending.entries.iter() {
            if entry.baseline.as_ref() != self.get(hash) {
                self.invalid = true;
                return;
            }
            // This key is new iff its just-verified parent baseline was absent.
            let Some(next) = required.checked_add(usize::from(entry.baseline.is_none())) else {
                self.invalid = true;
                return;
            };
            required = next;
        }
        if pending.entries.is_empty() {
            return;
        }
        let backing = pending.parent_backing.take();
        if required > self.entries.capacity_after(backing.as_ref()) {
            self.invalid = true;
            return;
        }
        pending.entries.for_each_mut(|entry| entry.baseline = None);
        self.entries.apply_pending(pending.entries, backing);
    }
}

/// One checked run of fresh entries inside the present backing. No row is
/// published yet.
pub(super) struct PreparedRunJournal {
    count: usize,
    parent_len: usize,
}

impl QuantityCommitmentJournal {
    /// Entries that fit before the ordinary owner has to grow the table, or
    /// `None` if a run may not append here at all.
    pub(super) fn run_room(&self) -> Option<usize> {
        (!self.invalid
            && self.unsupported.is_none()
            && self.sealed.is_none()
            && !self.entries.is_frozen())
        .then(|| {
            self.entries
                .capacity_after(None)
                .saturating_sub(self.entries.len())
        })
    }

    /// Check a run of complete new commitments before its World child is applied.
    /// Growth is a mandatory admission of the ordinary owner, so a run never
    /// asks for it. `None` leaves the journal unchanged.
    pub(super) fn prepare_run(
        &self,
        mut hashes: impl ExactSizeIterator<Item = Hash>,
    ) -> Option<PreparedRunJournal> {
        let count = hashes.len();
        (count <= self.run_room()? && !hashes.any(|hash| self.entries.get(&hash).is_some()))
            .then_some(PreparedRunJournal {
                count,
                parent_len: self.entries.len(),
            })
    }

    /// Publish the run in source order after its World child was applied.
    pub(super) fn append_run(
        &mut self,
        prepared: PreparedRunJournal,
        rows: impl ExactSizeIterator<Item = FastpqExecutionEffectCommitmentV1>,
    ) {
        if self.sealed.is_some()
            || self.entries.is_frozen()
            || self.entries.len() != prepared.parent_len
            || rows.len() != prepared.count
            || self.run_room().is_none_or(|room| room < prepared.count)
        {
            self.invalid = true;
            return;
        }
        for commitment in rows {
            self.entries.insert_reserved(
                commitment.context().entry.entry_hash,
                Entry {
                    commitment,
                    baseline: None,
                },
            );
        }
        // Distinct keys were checked against the parent. A repeated key inside
        // the run would have replaced a row instead of adding one.
        self.invalid |= self.entries.len() != prepared.parent_len + prepared.count;
    }
}

/// Original local retry is never converted to consensus-visible unsupported semantics.
pub(super) enum PrepareError {
    Unsupported(QuantityCaptureIssue),
    Deferred(ExecutionDeferred),
}
impl From<QuantityCaptureIssue> for PrepareError {
    fn from(issue: QuantityCaptureIssue) -> Self {
        Self::Unsupported(issue)
    }
}
fn buffer_error(error: ChargedBufferError) -> PrepareError {
    PrepareError::Deferred(match error {
        ChargedBufferError::Admission(refusal) => refusal.into(),
        ChargedBufferError::Allocator { .. } => {
            ivm::error::ExecutionDeferral::AllocationUnavailable.into()
        }
    })
}

/// Prepared next fixed journal row and exact original write permits.
pub(super) struct PreparedQuantityJournal {
    hash: Hash,
    before: Option<FastpqExecutionEffectCommitmentV1>,
    pending_len: usize,
    row: Entry,
    pending_backing: Option<ChargedBuffer<(Hash, Entry)>>,
    parent_backing: Option<ChargedBuffer<(Hash, Entry)>>,
    pub(super) write_plan: Option<QuantityWritePlan<QuantityWriteKey, Quantity>>,
}

/// Ephemeral measurement, never retained with the journal or its allocation.
pub(super) struct MeasuredQuantityFrame {
    pub(super) ordinal: u32,
    pub(super) bytes: usize,
}

impl PreparedQuantityJournal {
    pub(super) fn prepare<'a, I>(
        state: &StateTransaction<'_, '_>,
        context: FastpqExecutionEffectContextV1,
        authority_digest: Hash,
        authorization_context: Hash,
        kinds: I,
    ) -> Result<(Self, Option<MeasuredQuantityFrame>), PrepareError>
    where
        I: Clone + ExactSizeIterator<Item = Result<QuantityKindInput<'a>, QuantityCaptureIssue>>,
    {
        let hash = context.entry.entry_hash;
        let parent = &state.block_fastpq_quantity_candidate.commitments;
        let pending = &state.pending_fastpq_quantity_candidate.commitments;
        let insert = parent.entries.prepare_insert(&pending.entries, &hash);
        let baseline = insert.baseline.map(|row| &row.commitment);
        let current = insert.current;
        let before = current.map(|row| &row.commitment).or(baseline);
        if let Some(row) = current
            && row.baseline.as_ref() != baseline
        {
            return Err(QuantityCaptureIssue::InvalidFacts.into());
        }
        if before.is_some_and(|prior| prior.context() != &context) {
            return Err(QuantityCaptureIssue::InvalidFacts.into());
        }
        // A predicted step already includes its complete new commitment. Only
        // materialize a mutable copy of the old prefix for a scalar append.
        // The prepared journal still owns both snapshots across the callback.
        let initial = || {
            before
                .copied()
                .unwrap_or_else(|| FastpqExecutionEffectCommitmentV1::new(context))
        };
        let mut commitment = None;
        let mut frame = None;
        for kind in kinds.clone() {
            let kind = kind?;
            // The caller froze a singleton before validation. Reuse only a complete
            // match for the actual rollback-local prefix. Write and capacity permits
            // below are always computed from the validated live operation.
            if kinds.len() == 1
                && commitment.is_none()
                && let Some(&(next, bytes)) = state.block_fastpq_quantity_candidate.prepared_step(
                    state.current_entrypoint_index,
                    before,
                    &context,
                    &authority_digest,
                    &authorization_context,
                    &kind,
                )
            {
                let ordinal = before.map_or(0, FastpqExecutionEffectCommitmentV1::count);
                commitment = Some(next);
                frame = Some(MeasuredQuantityFrame { ordinal, bytes });
                continue;
            }
            let chain = commitment.get_or_insert_with(initial);
            let ordinal = chain.count();
            let measured = chain
                .append_measured(FastpqExecutionEffectRefV1 {
                    ordinal,
                    authority_digest,
                    authorization_context,
                    kind: kind.commitment_input(),
                })
                .map_err(|_| PrepareError::Unsupported(QuantityCaptureIssue::InvalidFacts))?;
            if kinds.len() == 1 {
                frame = measured.map(|bytes| MeasuredQuantityFrame { ordinal, bytes });
            }
        }
        let commitment = commitment.unwrap_or_else(initial);
        let budget: &AllocationBudget = state.pipeline_ivm_prepared_cache.execution_budget();
        let pending_capacity = insert
            .pending_capacity
            .ok_or_else(|| PrepareError::Deferred(AllocationRefusal::DemandOverflow.into()))?;
        let parent_capacity = insert
            .parent_capacity
            .ok_or_else(|| PrepareError::Deferred(AllocationRefusal::DemandOverflow.into()))?;
        let max_ports = kinds
            .len()
            .checked_mul(2)
            .ok_or_else(|| PrepareError::Deferred(AllocationRefusal::DemandOverflow.into()))?;
        let write_plan = QuantityWritePlan::from_inputs(kinds, max_ports, budget).map_err(
            |error| match error {
                QuantityWritePlanError::Deferred(refusal) => PrepareError::Deferred(refusal),
                _ => PrepareError::Unsupported(QuantityCaptureIssue::InvalidFacts),
            },
        )?;
        // Original mandatory permits and the pending table take precedence over
        // spare capacity for future transactions on the same physical pool.
        let pending_backing = if pending_capacity > pending.entries.capacity_after(None) {
            Some(ChargedBuffer::new(pending_capacity, budget).map_err(buffer_error)?)
        } else {
            None
        };
        let parent_backing = parent
            .entries
            .prepare_growth(pending.parent_backing.as_ref(), parent_capacity, budget)
            .map_err(buffer_error)?;
        if !state.quantity_pre_state_matches(&write_plan) {
            return Err(QuantityCaptureIssue::InvalidFacts.into());
        }
        let journal = Self {
            hash,
            before: before.copied(),
            pending_len: pending.entries.len(),
            row: Entry {
                commitment,
                baseline: baseline.copied(),
            },
            pending_backing,
            parent_backing,
            write_plan: Some(write_plan),
        };
        Ok((journal, frame))
    }

    /// Publish only after exact original permits and live poststate were verified.
    pub(super) fn publish(
        self,
        state: &mut StateTransaction<'_, '_>,
    ) -> Result<(), QuantityCaptureIssue> {
        let parent = &state.block_fastpq_quantity_candidate.commitments;
        let pending = &mut state.pending_fastpq_quantity_candidate.commitments;
        if self.pending_len != pending.entries.len()
            || self.row.baseline.as_ref() != parent.get(&self.hash)
            || self.before.as_ref() != pending.get(&self.hash).or(self.row.baseline.as_ref())
        {
            return Err(QuantityCaptureIssue::InterruptedScope);
        }
        if let Some(backing) = self.pending_backing {
            pending.entries.grow(backing);
        }
        pending.entries.insert_reserved(self.hash, self.row);
        if let Some(backing) = self.parent_backing {
            pending.parent_backing = Some(backing);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::HashOf;
    use iroha_data_model::{
        NetworkId,
        fastpq::{
            FastpqSourceExecutionKindV1, FastpqSourceRouteV1, FastpqSourceStatementContextV1,
        },
    };
    use iroha_model_base::topology::DataSpaceId;

    fn original(hash: Hash) -> FastpqExecutionEffectCommitmentV1 {
        FastpqExecutionEffectCommitmentV1::new(FastpqExecutionEffectContextV1 {
            source: FastpqSourceStatementContextV1 {
                network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                    Hash::new(b"genesis"),
                )),
                height: 1,
            },
            entry: FastpqSourceExecutionEntryV1 {
                entry_hash: hash,
                execution_kind: FastpqSourceExecutionKindV1::ExecutionCall,
                route: FastpqSourceRouteV1::Unrouted,
                dataspace_id: DataSpaceId::UNIVERSAL,
            },
        })
    }

    #[test]
    fn covered_rows_preserve_physical_keys_and_require_live_coverage() {
        let pool = AllocationBudget::new(4096 + 2 * size_of::<(Hash, Entry)>());
        let mut keys = [Hash::new([1]), Hash::new([2])];
        keys.sort_unstable_by(|a, b| b.cmp(a));
        for invalid in [false, true] {
            let mut journal = QuantityCommitmentJournal::default();
            journal.plan_appends(128, &pool);
            journal
                .entries
                .grow(QuantityArchiveMap::reserve(2, &pool).unwrap());
            for hash in keys {
                journal.entries.insert_reserved(
                    hash,
                    Entry {
                        commitment: original(hash),
                        baseline: None,
                    },
                );
            }
            {
                let mut rows = journal.covered_rows().unwrap().peekable();
                assert!(rows.next_if(|(key, _)| **key == keys[1]).is_none());
                for hash in keys {
                    let (key, value) = rows.next().unwrap();
                    assert_eq!(*key, hash);
                    assert_eq!(Some(value), journal.get(key));
                    assert_eq!(value.count(), 0);
                }
                assert!(rows.next().is_none());
            }
            if invalid {
                journal.invalidate();
            } else {
                journal.unsupported(CoverageGap::RawQuantityWrite);
            }
            assert!(journal.covered_rows().is_none());
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn census_rejects_a_changed_commitment_in_the_matching_physical_row() {
        super::super::tests::with_sealed_quantity_source_census(|block, _, _, _| {
            let archive = &mut block.fields.as_mut().unwrap().fastpq_quantity_candidate;
            let super::super::source_census::QuantitySourceCensusState::Sealed(census) =
                &archive.source_census
            else {
                panic!("the original census must be live");
            };
            let first = census.entries()[0].commitment;
            let key = first.context().entry.entry_hash;
            assert_eq!(
                archive.commitments.covered_rows().unwrap().next(),
                Some((&key, &first))
            );
            assert!(first.count() > 0);
            // Keep the exact key and context but remove the live effect chain.
            archive.commitments.entries.for_each_mut(|row| {
                if row.commitment == first {
                    row.commitment = FastpqExecutionEffectCommitmentV1::new(*first.context());
                }
            });
            block.observe_quantity_block_journals();
            assert_eq!(
                block.fastpq_quantity_candidate.issue,
                Some(QuantityCaptureIssue::InvalidFacts)
            );
        });
    }

    #[test]
    fn journal_counts_explicit_empty_rows_and_replacements_once() {
        let pool = AllocationBudget::new(8 * size_of::<(Hash, Entry)>());
        let mut parent = QuantityCommitmentJournal::default();
        parent
            .entries
            .grow(QuantityArchiveMap::reserve(2, &pool).unwrap());
        let first = Hash::new([1]);
        let next = Hash::new([2]);
        let empty = original(first);
        assert_eq!(parent.original(*empty.context()).unwrap(), (empty, false));
        parent.entries.insert_reserved(
            first,
            Entry {
                commitment: empty,
                baseline: None,
            },
        );
        assert_eq!(parent.original(*empty.context()).unwrap(), (empty, true));

        // One replacement and one addition fit exactly in the two admitted rows.
        let mut child = QuantityCommitmentJournal::default();
        child
            .entries
            .grow(QuantityArchiveMap::reserve(2, &pool).unwrap());
        for (key, baseline) in [(first, Some(empty)), (next, None)] {
            child.entries.insert_reserved(
                key,
                Entry {
                    commitment: original(key),
                    baseline,
                },
            );
        }
        parent.apply(child);
        assert!(!parent.is_invalid());
        assert_eq!(parent.entry_count(), 2);
        for hash in [first, next] {
            assert_eq!(
                parent.original(*original(hash).context()).unwrap(),
                (original(hash), true)
            );
        }
        let mut changed = *empty.context();
        changed.source.height += 1;
        assert_eq!(
            parent.original(changed),
            Err(QuantityCaptureIssue::InvalidFacts)
        );
    }

    #[test]
    fn spare_parent_credit_only_accepts_children_with_the_original_baseline() {
        let pool = AllocationBudget::new(16 * size_of::<(Hash, Entry)>());
        let mut parent = QuantityCommitmentJournal::default();
        parent
            .entries
            .grow(QuantityArchiveMap::reserve(2, &pool).unwrap());
        let first = Hash::new([1]);
        let second = Hash::new([2]);
        let child = |key, baseline| {
            let mut child = QuantityCommitmentJournal::default();
            child
                .entries
                .grow(QuantityArchiveMap::reserve(1, &pool).unwrap());
            child.entries.insert_reserved(
                key,
                Entry {
                    commitment: original(key),
                    baseline,
                },
            );
            child
        };
        parent.apply(child(first, None));
        parent.apply(child(second, None));
        assert_eq!(parent.entry_count(), 2);
        assert!(!parent.is_invalid());
        parent.apply(child(first, Some(original(first))));
        assert!(!parent.is_invalid());
        parent.apply(child(first, Some(original(second))));
        assert!(parent.is_invalid());
        assert_eq!(parent.get(&first), Some(&original(first)));

        // A funded child row cannot also pay for expanding the parent.
        let mut full = QuantityCommitmentJournal::default();
        full.entries
            .grow(QuantityArchiveMap::reserve(1, &pool).unwrap());
        full.apply(child(first, None));
        full.apply(child(second, None));
        assert!(full.is_invalid());
        assert_eq!(full.get(&second), None);
        assert_eq!(full.get(&first), Some(&original(first)));
    }
}
