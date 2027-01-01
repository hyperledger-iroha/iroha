//! Rollback-local mandatory quantity commitments and optional original proof tapes.
//!
//! This journal is diagnostic preparation for the complete ordinary relation. It
//! cannot export proof/source authority: raw storage mutation coverage and every
//! retained mandatory supply owner must be closed before that boundary is added.
//! Optional tape failures preserve current business execution. Mandatory journal
//! allocation shortages defer the local attempt through its original retry owner.
//! Facts, deterministic coverage status and rollback remain with the original World.

use super::fastpq_quantity_archive::{
    QuantityArchiveMap, QuantityBalanceInput, QuantityKindInput, QuantitySupplyInput, QuantityTape,
    QuantityTransferInput,
};
use super::fastpq_quantity_write_plan::{QuantityWriteKey, QuantityWritePlan};
mod commitment_journal;
pub(super) mod ordered;
pub use commitment_journal::{AdmittedQuantityArchive, CapturedExecWitness, CapturedQuantityEntry};
mod source_census;
use super::*;
use commitment_journal::{
    CoverageGap, MeasuredQuantityFrame, PreparedQuantityJournal, QuantityCommitmentJournal,
};
use iroha_allocation::ChargedBuffer;
use iroha_data_model::fastpq::{
    FastpqExecutionAssetV1, FastpqExecutionEffectContextV1, FastpqExecutionEffectKindV1,
    FastpqExecutionEffectsV1, FastpqSourceExecutionEntryV1,
};
#[cfg(test)]
use iroha_data_model::fastpq::{
    FastpqExecutionBalanceV1, FastpqExecutionEffectV1, FastpqExecutionSupplyChangeV1,
    FastpqExecutionTransferV1,
};
use iroha_data_model::isi::error::InstructionExecutionError;
use source_census::QuantitySourceCensusState;

#[cfg(test)]
thread_local! {
    /// One original quantity preparation at which a competing owner takes all
    /// but the specified number of bytes. Consumed before the first admission.
    pub(super) static QUANTITY_PRESSURE: std::cell::Cell<Option<(Hash, usize)>> =
        const { std::cell::Cell::new(None) };
    /// Starve just the optional parent backing after all mandatory admissions.
    pub(super) static ARCHIVE_PRESSURE: std::cell::Cell<Option<Hash>> =
        const { std::cell::Cell::new(None) };
}

/// A finite diagnostic; no attacker-controlled message or unbounded evidence is retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuantityCaptureIssue {
    /// No exact retained invocation/purpose owner authorized capture.
    UnsupportedOwner,
    /// A quantity helper changed state outside a supported typed operation scope.
    UnownedMutation,
    /// Definition lifecycle was absent or noncanonical at the actual mutation boundary.
    MissingIncarnation,
    /// Full exact source, identity, scope or checked quantity facts were inconsistent.
    InvalidFacts,
    /// Configured finite geometry or an already erased physical refusal.
    /// This diagnostic alone never establishes retryability.
    Capacity,
    /// Original finite-pool refusal; clones preserve its exact release identity.
    Admission(iroha_allocation::AllocationRefusal),
    /// A callback did not return through its original capture scope.
    InterruptedScope,
    /// Raw storage owners and mandatory supply admission are not completely integrated.
    #[cfg(test)]
    IncompleteCoverage,
}

impl QuantityCaptureIssue {
    pub(super) fn from_buffer(original: iroha_allocation::ChargedBufferError) -> Self {
        match original {
            iroha_allocation::ChargedBufferError::Admission(original) => Self::Admission(original),
            // TODO: retain the move-only physical allocator owner through optional
            // rollback/census sharing. The erased category stays terminal.
            iroha_allocation::ChargedBufferError::Allocator { .. } => Self::Capacity,
        }
    }
    pub(super) fn from_prepaid(original: iroha_allocation::PrepaidBufferError) -> Self {
        match original {
            iroha_allocation::PrepaidBufferError::Allocation(original) => {
                Self::from_buffer(original)
            }
            iroha_allocation::PrepaidBufferError::Reservation(_) => Self::Capacity,
        }
    }
}

/// Transaction-owned mutation observation, discarded with its original World overlay.
#[derive(Debug, Default)]
pub struct QuantityMutationObservation {
    owned: bool,
    unowned: bool,
    plan: Option<QuantityWritePlan<QuantityWriteKey, Quantity>>,
}
impl QuantityMutationObservation {
    /// Whether no typed or raw operation is still open or was left unowned.
    pub(super) const fn is_unused(&self) -> bool {
        !self.owned && !self.unowned && self.plan.is_none()
    }

    /// Mark an actual mutation after fallible prechecks and before the first write.
    pub(crate) fn changed(&mut self) {
        if !self.owned {
            self.unowned = true;
        }
    }
}

/// Original signed invocation and quota custody retained by a single teardown.
/// Private fields and no serializer/constructor outside State prevent digest-only
/// authority. This observer grants neither execution permission nor source finality.
pub struct QuantityRetirementInvocation {
    source: crate::fastpq::FastpqCapturedTranscriptSource,
    owner: crate::fastpq::source_reservation::entry_bundle::EntryBundleOwner,
    pool: iroha_allocation::AllocationBudget,
}

/// Exact logical-entry frame accounting, retained with its original rollback owner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct QuantityCandidateUsage {
    entries: u64,
    deltas: u64,
    input_bytes: u64,
    statement_bytes: u64,
}
impl QuantityCandidateUsage {
    fn checked_add(self, rhs: Self) -> Option<Self> {
        Some(Self {
            entries: self.entries.checked_add(rhs.entries)?,
            deltas: self.deltas.checked_add(rhs.deltas)?,
            input_bytes: self.input_bytes.checked_add(rhs.input_bytes)?,
            statement_bytes: self.statement_bytes.checked_add(rhs.statement_bytes)?,
        })
    }
    fn checked_sub(self, rhs: Self) -> Option<Self> {
        Some(Self {
            entries: self.entries.checked_sub(rhs.entries)?,
            deltas: self.deltas.checked_sub(rhs.deltas)?,
            input_bytes: self.input_bytes.checked_sub(rhs.input_bytes)?,
            statement_bytes: self.statement_bytes.checked_sub(rhs.statement_bytes)?,
        })
    }
}

/// Pending entries retain the original applied length and their full logical replacement.
/// Applied entries have a zero baseline and retain their complete measured length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct QuantityEntryMeasurement {
    baseline: QuantityCandidateUsage,
    full: QuantityCandidateUsage,
}

/// Size the two-field compact tape from its measured context and standalone
/// effect frames. The generic sequence count is a fixed u64 in this layout.
/// No additional length or credit is retained in the archive.
struct QuantityTapeLength {
    fixed: usize,
    sequence: usize,
}

impl QuantityTapeLength {
    fn span(bytes: usize) -> Option<usize> {
        bytes.checked_add(norito::core::len_prefix_len_with_flags(
            bytes,
            norito::core::header_flags::COMPACT_LEN,
        ))
    }

    fn new(context: FastpqExecutionEffectContextV1, previous: Option<u64>) -> Option<Self> {
        use iroha_data_model::fastpq::FastpqSourceRouteV1;
        use norito::core::{default_encode_flags, header_flags, unmetered_encode_root};
        use std::sync::OnceLock;
        if !unmetered_encode_root() || default_encode_flags() != header_flags::COMPACT_LEN {
            return None;
        }
        // In the canonical compact layout the context consists of fixed-width
        // hashes and integers, a unit execution tag, and the route. The route
        // alone selects whether the fixed lane ID and incarnation are present.
        // Retain just these two sizes, measured by the canonical codec. A
        // nested or metered caller above always measures its own entire tape.
        static UNROUTED: OnceLock<usize> = OnceLock::new();
        static LANE: OnceLock<usize> = OnceLock::new();
        let size = match context.entry.route {
            FastpqSourceRouteV1::Unrouted => &UNROUTED,
            FastpqSourceRouteV1::Lane(_) => &LANE,
        };
        let count = size_of::<u64>();
        let fixed = if let Some(&fixed) = size.get() {
            fixed
        } else {
            let empty = FastpqExecutionEffectsV1 {
                context,
                effects: Vec::new(),
            };
            let measured = norito::canonical_frame_len(&empty)
                .ok()?
                .checked_sub(Self::span(count)?)?;
            *size.get_or_init(|| measured)
        };
        let sequence = if let Some(bytes) = previous {
            // The previous tape has the same exact context and owns its
            // measurement. Invert n + varint_len(n), a strictly increasing
            // function. A span can straddle a varint boundary, so verify the
            // candidate with the codec. A miss uses ordinary serialization.
            let span = usize::try_from(bytes).ok()?.checked_sub(fixed)?;
            (1..=norito::core::varint_len_prefix_len(span)).find_map(|width| {
                let n = span.checked_sub(width)?;
                (n >= count && Self::span(n)? == span).then_some(n)
            })?
        } else {
            count
        };
        Some(Self { fixed, sequence })
    }

    fn append(mut self, frame: usize) -> Option<Self> {
        use iroha_data_model::fastpq::FastpqExecutionEffectV1;
        use norito::core::{Header, WireLayout, payload_padding_for_layout};
        let payload =
            frame
                .checked_sub(Header::SIZE)?
                .checked_sub(payload_padding_for_layout::<FastpqExecutionEffectV1>(
                    WireLayout::Compact,
                ))?;
        self.sequence = self.sequence.checked_add(Self::span(payload)?)?;
        Some(self)
    }

    fn bytes(self) -> Option<usize> {
        self.fixed.checked_add(Self::span(self.sequence)?)
    }
}

/// One immutable full tape and its exact logical accounting share original custody.
#[derive(Debug)]
struct QuantityArchivedEntry {
    tape: QuantityTape,
    measurement: QuantityEntryMeasurement,
}
impl std::ops::Deref for QuantityArchivedEntry {
    type Target = FastpqExecutionEffectsV1;
    fn deref(&self) -> &Self::Target {
        self.tape.wire()
    }
}
impl QuantityArchivedEntry {
    fn wire(&self) -> &FastpqExecutionEffectsV1 {
        self.tape.wire()
    }
}

/// Whole candidate facts, never an authenticated source manifest.
#[derive(Default)]
pub struct QuantityCandidateArchive {
    /// Disposable lookahead for the network stage only. Never merged or sealed.
    window: Option<ordered::Window>,
    entries: QuantityArchiveMap<QuantityArchivedEntry>,
    /// Mandatory fixed source commitments, independent of optional archive capacity.
    commitments: QuantityCommitmentJournal,
    /// Exact pre-admitted map backing for the parent's eventual complete replacement.
    parent_backing: Option<ChargedBuffer<(Hash, QuantityArchivedEntry)>>,
    /// Applied full usage, or pending incremental usage beyond `base_usage`.
    usage: QuantityCandidateUsage,
    /// Original applied aggregate against which this transaction prepared its deltas.
    base_usage: Option<QuantityCandidateUsage>,
    issue: Option<QuantityCaptureIssue>,
    applied_world_transactions: u64,
    source_census: QuantitySourceCensusState,
}
impl std::fmt::Debug for QuantityCandidateArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuantityCandidateArchive")
            .field("entries", &self.entries)
            .field("usage", &self.usage)
            .field("issue", &self.issue)
            .field(
                "applied_world_transactions",
                &self.applied_world_transactions,
            )
            .finish_non_exhaustive()
    }
}
impl QuantityCandidateArchive {
    /// Borrow the mandatory original commitment after the Network overlay
    /// applied. Optional proof tape storage cannot change receipt contents.
    pub(super) fn receipt_commitment(
        &self,
        call: &Hash,
    ) -> Option<&iroha_data_model::fastpq::FastpqExecutionEffectCommitmentV1> {
        self.commitments.get(call)
    }

    /// Apply one successful migration child with its actual quantity observation.
    /// Rejected and deferred children never enter this path.
    pub(crate) fn apply_migration_child(&mut self, child: Box<WorldTransaction<'_, '_>>) {
        let mut pending = Self::default();
        pending.observe(&child);
        child.apply();
        self.apply(pending);
    }

    /// Every retained source fact in archive order. The count of applied World
    /// children is left out: it is checked against the original storage owners.
    #[cfg(test)]
    pub(super) fn facts_for_test(&self) -> (Vec<(Hash, Vec<u8>)>, String) {
        use iroha_data_model::fastpq::FastpqExecutionEffectCommitmentV1;

        // QuantityTape's Debug output only gives the number of effects. Compare
        // the actual canonical frame and independently replay each complete tape.
        let tapes = self
            .entries
            .iter()
            .map(|(hash, entry)| {
                let wire = entry.wire();
                if self.issue.is_none() {
                    let replay = FastpqExecutionEffectCommitmentV1::try_from(wire).unwrap();
                    assert_eq!(self.commitments.get(hash), Some(&replay));
                }
                (*hash, norito::encode_canonical(wire).unwrap())
            })
            .collect();
        let accounting = format!(
            "{:?} {:?} {:?} {}",
            self.entries
                .iter()
                .map(|(_, entry)| entry.measurement)
                .collect::<Vec<_>>(),
            self.usage,
            self.issue,
            self.commitments.facts_for_test()
        );
        (tapes, accounting)
    }

    /// Distinguish an optional tape prefix from the full mandatory journal.
    #[cfg(test)]
    pub(super) fn payment_counts_for_test(&self) -> (usize, usize) {
        (self.entries.len(), self.commitments.entry_count())
    }

    /// Give a single disposable observation a data space fee balance.
    #[cfg(test)]
    pub(super) fn substitute_payment_fee_scope_for_test(&mut self, dataspace: DataSpaceId) {
        assert_eq!(self.entries.len(), 1);
        self.entries.for_each_mut(|entry| {
            entry.tape.substitute_fee_scope_for_test(
                iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace),
            );
        });
    }

    /// Inspect the original optional-capture diagnostic without changing custody.
    #[cfg(test)]
    pub(super) fn issue_for_test(&self) -> Option<QuantityCaptureIssue> {
        self.issue.clone()
    }

    fn poison(&mut self, issue: QuantityCaptureIssue) {
        // Retire the exact census and its original credit on every later refusal.
        self.source_census = QuantitySourceCensusState::Failed;
        if self.issue.is_none() {
            self.issue = Some(issue);
        }
    }
    /// Candidate export is explicitly refused until the remaining mutation owners join.
    /// TODO: replace this refusal only with complete, independently owned coverage and quotas.
    #[cfg(test)]
    pub(crate) fn require_complete(&self) -> Result<(), QuantityCaptureIssue> {
        Err(self
            .issue
            .clone()
            .unwrap_or(QuantityCaptureIssue::IncompleteCoverage))
    }
    pub(super) fn observe(&mut self, world: &WorldTransaction<'_, '_>) {
        let observation = &world.quantity_mutation_observation;
        if observation.unowned
            || world.assets.has_raw_write()
            || world.asset_definitions.has_raw_write()
        {
            self.poison(QuantityCaptureIssue::UnownedMutation);
            self.commitments.unsupported(CoverageGap::RawQuantityWrite);
        }
        if observation.owned || observation.plan.is_some() {
            self.poison(QuantityCaptureIssue::InterruptedScope);
            self.commitments.invalidate();
        }
    }
    pub(super) fn apply(&mut self, mut pending: Self) {
        if self.source_census.is_preparing_or_sealed()
            || pending.source_census.is_preparing_or_sealed()
            || self.entries.is_frozen()
            || pending.entries.is_frozen()
        {
            self.poison(QuantityCaptureIssue::InvalidFacts);
            self.commitments.invalidate();
            // Business World application already completed in its original
            // owner. Refuse only optional capture; never mutate a frozen tape.
            return;
        }
        self.commitments
            .apply(std::mem::take(&mut pending.commitments));
        let Some(next) = self.applied_world_transactions.checked_add(1) else {
            self.poison(QuantityCaptureIssue::Capacity);
            return;
        };
        self.applied_world_transactions = next;
        if let Some(issue) = pending.issue {
            self.poison(issue);
        }
        let reconciled = (|| {
            if self.base_usage.is_some()
                || (!pending.entries.is_empty() && pending.base_usage != Some(self.usage))
            {
                return None;
            }
            let mut increment = QuantityCandidateUsage::default();
            let mut required = self.entries.len();
            for (hash, entry) in pending.entries.iter() {
                let measured = entry.measurement;
                let applied = self.entries.get(hash);
                let original = applied
                    .map(|entry| entry.measurement.full)
                    .unwrap_or_default();
                if measured.baseline != original
                    || measured.full.entries != 1
                    || applied.is_some_and(|existing| existing.context != entry.context)
                    || u64::try_from(entry.effects.len()).ok()? != measured.full.deltas
                {
                    return None;
                }
                increment = increment.checked_add(measured.full.checked_sub(measured.baseline)?)?;
                required = required.checked_add(usize::from(applied.is_none()))?;
            }
            if increment != pending.usage {
                return None;
            }
            Some((self.usage.checked_add(increment)?, required))
        })();
        let Some((usage, required)) = reconciled else {
            self.poison(QuantityCaptureIssue::InvalidFacts);
            return;
        };
        if !pending.entries.is_empty() {
            let backing = pending.parent_backing.take();
            if required > self.entries.capacity_after(backing.as_ref()) {
                self.poison(QuantityCaptureIssue::InvalidFacts);
                return;
            }
            // Measurements become complete parent frames in place; payloads stay immutable.
            // The destination backing was retained before the original callback executed.
            pending.entries.for_each_mut(|entry| {
                entry.measurement.baseline = QuantityCandidateUsage::default()
            });
            self.entries.apply_pending(pending.entries, backing);
        }
        self.usage = usage;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreparedQuantityAccounting {
    parent_before: QuantityCandidateUsage,
    pending_before: QuantityCandidateUsage,
    old_full: QuantityCandidateUsage,
    measurement: QuantityEntryMeasurement,
    pending_after: QuantityCandidateUsage,
}

/// Original tape chronology prepared before the business mutation. Ordinary tapes
/// retain the existing allocation-free linear path. Mixed lifecycle tapes reserve
/// only fixed-width indices from the same original execution pool, then sort those
/// indices in place; the immutable source effects and their order never change.
struct QuantityLifecycleOrder {
    effect_count: usize,
    indices: Option<ChargedBuffer<usize>>,
    #[cfg(test)]
    work: QuantityLifecycleWork,
}

#[cfg(test)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct QuantityLifecycleWork {
    preparation_visits: usize,
    sort_comparisons: usize,
    group_comparisons: usize,
    effect_checks: usize,
    retired_group_checks: usize,
}

impl QuantityLifecycleOrder {
    fn asset(kind: &FastpqExecutionEffectKindV1) -> &FastpqExecutionAssetV1 {
        match kind {
            FastpqExecutionEffectKindV1::Transfer(value) => &value.source.asset,
            FastpqExecutionEffectKindV1::Mint(value) | FastpqExecutionEffectKindV1::Burn(value) => {
                &value.balance.asset
            }
            FastpqExecutionEffectKindV1::Retire(asset) => asset,
        }
    }

    fn prepare(
        effects: &[iroha_data_model::fastpq::FastpqExecutionEffectV1],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<Self, QuantityCaptureIssue> {
        #[cfg(test)]
        let mut work = QuantityLifecycleWork::default();
        let mixed = effects.iter().any(|effect| {
            #[cfg(test)]
            {
                work.preparation_visits += 1;
            }
            matches!(effect.kind, FastpqExecutionEffectKindV1::Retire(_))
        });
        let indices = if mixed {
            let mut indices = ChargedBuffer::new(effects.len(), budget)
                .map_err(QuantityCaptureIssue::from_buffer)?;
            for index in 0..effects.len() {
                indices.push_reserved(index);
            }
            // Asset definition and incarnation are fixed-width; original position
            // totally orders repeated effects without changing their chronology.
            // sort_unstable_by uses no allocation and has O(E log E) worst-case work.
            indices.as_mut_slice().sort_unstable_by(|left, right| {
                #[cfg(test)]
                {
                    work.sort_comparisons += 1;
                }
                Self::asset(&effects[*left].kind)
                    .cmp(Self::asset(&effects[*right].kind))
                    .then(left.cmp(right))
            });
            Some(indices)
        } else {
            None
        };
        Ok(Self {
            effect_count: effects.len(),
            indices,
            #[cfg(test)]
            work,
        })
    }

    /// Visit each original fact exactly once. Every retired group has one terminal
    /// Retire and actual final absence; every other group keeps original live checks.
    fn matches(
        &mut self,
        effects: &[iroha_data_model::fastpq::FastpqExecutionEffectV1],
        mut check_kind: impl FnMut(QuantityKindInput<'_>, bool) -> bool,
        mut check_retired: impl FnMut(&FastpqExecutionAssetV1) -> bool,
    ) -> bool {
        if effects.len() != self.effect_count {
            return false;
        }
        let Some(indices) = &self.indices else {
            return effects.iter().all(|effect| {
                #[cfg(test)]
                {
                    self.work.effect_checks += 1;
                }
                check_kind((&effect.kind).into(), false)
            });
        };
        let indices = indices.as_slice();
        let mut start = 0;
        while start < indices.len() {
            let asset = Self::asset(&effects[indices[start]].kind);
            let mut end = start + 1;
            while end < indices.len() {
                #[cfg(test)]
                {
                    self.work.group_comparisons += 1;
                }
                if Self::asset(&effects[indices[end]].kind) != asset {
                    break;
                }
                end += 1;
            }
            let retired = matches!(
                effects[indices[end - 1]].kind,
                FastpqExecutionEffectKindV1::Retire(_)
            );
            if retired {
                #[cfg(test)]
                {
                    self.work.retired_group_checks += 1;
                }
                if !check_retired(asset) {
                    return false;
                }
            }
            for position in start..end {
                let kind = &effects[indices[position]].kind;
                if matches!(kind, FastpqExecutionEffectKindV1::Retire(_)) && position + 1 != end {
                    return false;
                }
                #[cfg(test)]
                {
                    self.work.effect_checks += 1;
                }
                if !check_kind(kind.into(), retired) {
                    return false;
                }
            }
            start = end;
        }
        true
    }
}

/// Move-only captured tape and exact write plan, still bound to its original execution owner.
pub struct PreparedQuantityCapture {
    journal: Result<PreparedQuantityJournal, crate::execution_attempt::ExecutionDeferred>,
    archive: Result<PreparedQuantityArchive, QuantityCaptureIssue>,
}

struct PreparedQuantityArchive {
    lifecycle_order: QuantityLifecycleOrder,
    accounting: PreparedQuantityAccounting,
    tape: QuantityTape,
    pending_backing: Option<ChargedBuffer<(Hash, QuantityArchivedEntry)>>,
    parent_backing: Option<ChargedBuffer<(Hash, QuantityArchivedEntry)>>,
}

impl StateBlock<'_> {
    /// Compare the original MV writer lineage with every classified State transaction.
    /// Direct `WorldBlock` mutation and a raw `WorldTransaction` apply cannot disappear
    /// merely because the final quantities happen to equal the captured post-state.
    pub(super) fn observe_quantity_block_journals(&mut self) {
        let balances = self.world.assets.write_observation();
        let supplies = self.world.asset_definitions.write_observation();
        let expected = self.fastpq_quantity_candidate.applied_world_transactions;
        if balances.0 || supplies.0 || balances.1 != expected || supplies.1 != expected {
            self.fields
                .as_mut()
                .expect("original quantity observation owner")
                .fastpq_quantity_candidate
                .poison(QuantityCaptureIssue::UnownedMutation);
            self.fields
                .as_mut()
                .expect("original quantity observation owner")
                .fastpq_quantity_candidate
                .commitments
                .unsupported(CoverageGap::RawQuantityWrite);
        }
        self.observe_quantity_source_census();
    }
}

impl StateTransaction<'_, '_> {
    /// Initialize the exact authorized registration, deriving its incarnation from
    /// this original execution entry. Zero initialization introduces no monetary
    /// effect; every later Mint still requires its ordinary supply/balance permits.
    pub(crate) fn register_quantity_definition(
        &mut self,
        definition_id: AssetDefinitionId,
        definition: iroha_data_model::asset::AssetDefinition,
    ) -> Result<iroha_data_model::nexus::AxtAssetIncarnationV1, InstructionExecutionError> {
        let registration_header_hash = self._curr_block.hash();
        let (execution_identity, lifecycle_ordinal) = self
            .next_lifecycle_transition_seed()
            .map_err(|error| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "asset-definition registration lacks deterministic execution identity: {error}"
                    ).into(),
                )
            })?;
        let incarnation = iroha_data_model::nexus::AxtAssetIncarnationV1::derive(
            self.network_id(),
            &definition_id,
            &registration_header_hash,
            &execution_identity,
            lifecycle_ordinal,
        );
        self.world
            .register_empty_asset_definition_entry(&(definition_id.clone()), definition)?;
        self.world
            .axt_asset_incarnations
            .insert(definition_id, incarnation);
        Ok(incarnation)
    }
}

impl WorldTransaction<'_, '_> {
    /// Edit only metadata/policy fields; no mutable supply or balance-scope lease escapes.
    pub(crate) fn asset_definition_metadata_mut(
        &mut self,
        id: &AssetDefinitionId,
    ) -> Result<super::fastpq_quantity_storage::AssetDefinitionMetadataMut<'_>, FindError> {
        self.asset_definitions
            .metadata_mut(id)
            .ok_or_else(|| FindError::AssetDefinition(id.clone()))
    }

    /// Apply the prechecked total through one exact operation-owned write port.
    pub(super) fn assign_quantity_supply(&mut self, id: &AssetDefinitionId, value: Quantity) {
        if let Some(plan) = self.quantity_mutation_observation.plan.as_mut() {
            assert!(
                self.asset_definitions.write_supply(id, value, plan),
                "prechecked original definition remains"
            );
        } else {
            self.asset_definitions
                .get_mut(id)
                .expect("prechecked original definition remains")
                .total_quantity = value;
        }
    }

    /// Validate every fallible balance-assignment input before any paired write.
    pub(crate) fn precheck_quantity_balance_assignment(
        &self,
        id: &AssetId,
        value: &Quantity,
    ) -> Result<(), Error> {
        let (spec, _) = super::asset_quantity_fields(self, id.definition())?;
        self.account(id.account())?;
        // With no scale limit both quantities satisfy the spec unconditionally.
        // Leave the live balance lookup to the write port in that case.
        if spec == NumericSpec::unconstrained() {
            return Ok(());
        }
        ensure_asset_quantity_value(value, spec)?;
        if let Some(existing) = self.assets.get(id) {
            ensure_asset_quantity_value(existing.as_ref(), spec)?;
        }
        Ok(())
    }

    /// Assign after all paired inputs passed their original checks under this same
    /// exclusive World transaction; no fallible business step follows the first write.
    pub(crate) fn assign_prechecked_quantity_balance(&mut self, id: &AssetId, value: Quantity) {
        let Err(value) = self.assets.replace_present_balance(
            id,
            AssetValue::new(value),
            self.quantity_mutation_observation.plan.as_mut(),
        ) else {
            return;
        };
        self.emit_asset_event(AssetEvent::Created(Asset::new(
            id.clone(),
            Quantity::zero(),
        )));
        self.track_asset_holder(id);
        if let Some(plan) = self.quantity_mutation_observation.plan.as_mut() {
            self.assets.write_balance(id.clone(), Some(value), plan);
        } else {
            self.assets.insert(id.clone(), value);
        }
    }

    /// Check and assign one exact balance while preserving its zero-valued creation
    /// event and holder-index behavior. Paired writes precheck both sides first.
    pub(crate) fn assign_quantity_balance_exact(
        &mut self,
        id: &AssetId,
        value: Quantity,
    ) -> Result<(), Error> {
        self.precheck_quantity_balance_assignment(id, &value)?;
        self.assign_prechecked_quantity_balance(id, value);
        Ok(())
    }

    /// Remove the actual definition through its retained lifecycle port.
    /// The caller keeps mutation observation and definition/index cleanup ordering;
    /// the private plan never escapes its original quantity observation owner.
    pub(super) fn remove_quantity_definition(
        &mut self,
        definition_id: &AssetDefinitionId,
    ) -> Option<AssetDefinition> {
        if let Some(plan) = self.quantity_mutation_observation.plan.as_mut() {
            self.asset_definitions.retire_definition(
                definition_id,
                self.axt_asset_incarnations.get(definition_id).copied(),
                plan,
            )
        } else {
            self.asset_definitions.remove(definition_id.clone())
        }
    }

    /// Remove the actual balance through its exact port; the caller retains metadata cleanup.
    pub(super) fn remove_quantity_balance(&mut self, id: &AssetId) -> Option<AssetValue> {
        if let Some(plan) = self.quantity_mutation_observation.plan.as_mut() {
            self.assets.write_balance(id.clone(), None, plan)
        } else {
            self.assets.remove(id.clone())
        }
    }
}

#[cfg(test)]
thread_local! {
    static SINGLETON_TRANSFER_RESOLUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static REUSED_EFFECT_FRAMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl StateTransaction<'_, '_> {
    /// Record an unsupported authenticated owner without changing its business execution.
    pub(crate) fn poison_quantity_candidate_owner(&mut self) {
        self.quantity_candidate_issue(QuantityCaptureIssue::UnsupportedOwner);
    }

    /// Check original exact arithmetic independently of whether its lifecycle has
    /// subsequently ended. Retirement carries no caller-selected presence values.
    fn quantity_kind_arithmetic_matches(kind: QuantityKindInput<'_>) -> bool {
        match kind {
            QuantityKindInput::Retire(_, incarnation) => incarnation.validate().is_ok(),
            QuantityKindInput::Transfer(value) => {
                value.source.definition == value.destination.definition
                    && value.source.incarnation == value.destination.incarnation
                    && value.source.incarnation.validate().is_ok()
                    && value
                        .source_after
                        .checked_add_equals(value.amount, value.source_before)
                    && value
                        .destination_before
                        .checked_add_equals(value.amount, value.destination_after)
                    && (value.source != value.destination
                        || value.source_after == value.destination_before)
            }
            QuantityKindInput::Mint(value) => {
                value.balance.incarnation.validate().is_ok()
                    && !value.amount.is_zero()
                    && value
                        .balance_before
                        .checked_add_equals(value.amount, value.balance_after)
                    && value
                        .supply_before
                        .checked_add_equals(value.amount, value.supply_after)
            }
            QuantityKindInput::Burn(value) => {
                value.balance.incarnation.validate().is_ok()
                    && value
                        .balance_after
                        .checked_add_equals(value.amount, value.balance_before)
                    && value
                        .supply_after
                        .checked_add_equals(value.amount, value.supply_before)
            }
        }
    }

    /// Check arithmetic and exact live lifecycle without allocating a projection map.
    fn quantity_kind_matches_live_lifecycle(&self, kind: QuantityKindInput<'_>) -> bool {
        if !Self::quantity_kind_arithmetic_matches(kind) {
            return false;
        }
        let live = |balance: QuantityBalanceInput<'_>| {
            self.world
                .asset_definitions
                .get(balance.definition)
                .is_some()
                && self.world.axt_asset_incarnations.get(balance.definition)
                    == Some(&balance.incarnation)
        };
        match kind {
            QuantityKindInput::Retire(id, incarnation) => {
                self.world.axt_asset_incarnations.get(id) == Some(&incarnation)
                    && self
                        .world
                        .asset_definitions
                        .get(id)
                        .is_some_and(|definition| definition.total_quantity().is_zero())
                    && self.quantity_retirement_indexes_empty(id)
            }
            // Arithmetic validation above also binds the two definition IDs
            // and incarnations. Both legs name the same immutable lookup.
            QuantityKindInput::Transfer(value) => live(value.source),
            QuantityKindInput::Mint(value) | QuantityKindInput::Burn(value) => live(value.balance),
        }
    }

    /// The actual original indexes and storage agree on absence before retirement.
    /// The bounded candidate observes the original business enumeration; it cannot
    /// certify a zero-supply definition that still owns a persisted zero balance.
    fn quantity_retirement_indexes_empty(&self, id: &AssetDefinitionId) -> bool {
        // The original definition/domain producer owns and validates its exact
        // enumeration. These original reverse indexes are updated by the same
        // typed balance mutator; raw writes remain sticky refusal. Do not add a
        // full-world scan to each domain-owned definition retirement.
        super::index_members(&self.world.asset_definition_assets, id)
            .next()
            .is_none()
            && super::index_members(&self.world.asset_definition_holders, id)
                .next()
                .is_none()
            && super::index_members(&self.world.asset_definition_nonzero_holders, id)
                .next()
                .is_none()
    }

    /// Check mandatory writes and optional tape against one immutable World.
    /// The mandatory result must remain independent of optional tape failure.
    fn quantity_post_checks(
        &self,
        plan: &QuantityWritePlan<QuantityWriteKey, Quantity>,
        archive: Option<(
            &[iroha_data_model::fastpq::FastpqExecutionEffectV1],
            &mut QuantityLifecycleOrder,
        )>,
    ) -> (bool, bool) {
        if !self.quantity_post_state_matches(plan) {
            return (false, false);
        }
        let Some((effects, order)) = archive else {
            return (true, false);
        };
        // The just-checked port proves presence for its exact live lifecycle.
        // A retirement proves absence instead and cannot serve as a live hit.
        let live = plan
            .lifecycles()
            .first()
            .filter(|(id, token)| !plan.retires(id, *token));
        let valid = order.matches(
            effects,
            |kind, retired| {
                let balance = match kind {
                    QuantityKindInput::Transfer(value) => Some(value.source),
                    QuantityKindInput::Mint(value) | QuantityKindInput::Burn(value) => {
                        Some(value.balance)
                    }
                    QuantityKindInput::Retire(..) => None,
                };
                let already_live = live.zip(balance).is_some_and(|((id, token), balance)| {
                    id == balance.definition && *token == balance.incarnation
                });
                if retired || already_live {
                    // Arithmetic still binds both transfer legs, including the
                    // destination definition, incarnation and self-transfer chain.
                    Self::quantity_kind_arithmetic_matches(kind)
                } else {
                    self.quantity_kind_matches_live_lifecycle(kind)
                }
            },
            |asset| {
                asset.incarnation.validate().is_ok()
                    && self
                        .world
                        .asset_definitions
                        .get(&asset.definition)
                        .is_none()
                    && self
                        .world
                        .axt_asset_incarnations
                        .get(&asset.definition)
                        .is_none()
                    && self.quantity_retirement_indexes_empty(&asset.definition)
            },
        );
        (true, valid)
    }

    #[cfg(test)]
    fn quantity_facts_match_live_lifecycle(&self, kinds: &[FastpqExecutionEffectKindV1]) -> bool {
        kinds
            .iter()
            .all(|kind| self.quantity_kind_matches_live_lifecycle(kind.into()))
    }

    fn quantity_projection(&self, key: &QuantityWriteKey) -> Option<&Quantity> {
        match key {
            QuantityWriteKey::Balance(id) => self.world.assets.get(id).map(AsRef::as_ref),
            QuantityWriteKey::Retire(asset) => self
                .world
                .asset_definitions
                .get(&asset.definition)
                .map(iroha_data_model::asset::AssetDefinition::total_quantity),
            QuantityWriteKey::Supply(id) => self
                .world
                .asset_definitions
                .get(id)
                .map(iroha_data_model::asset::AssetDefinition::total_quantity),
        }
    }

    fn quantity_pre_state_matches(
        &self,
        plan: &QuantityWritePlan<QuantityWriteKey, Quantity>,
    ) -> bool {
        let zero = Quantity::zero();
        let mut previous: Option<(&QuantityWriteKey, &Quantity)> = None;
        for (key, before, after) in plan.ordered_projections() {
            if let QuantityWriteKey::Retire(asset) = key
                && !self.quantity_kind_matches_live_lifecycle(QuantityKindInput::Retire(
                    &asset.definition,
                    asset.incarnation,
                ))
            {
                return false;
            }
            let expected = match previous {
                Some((previous_key, after)) if previous_key == key => after,
                _ => self.quantity_projection(key).unwrap_or(&zero),
            };
            if expected != before {
                return false;
            }
            previous = Some((key, after));
        }
        true
    }

    fn quantity_post_state_matches(
        &self,
        plan: &QuantityWritePlan<QuantityWriteKey, Quantity>,
    ) -> bool {
        // Both ports of a movement normally name one immutable lifecycle.
        // Keep their individual write checks below, sharing only identical
        // post-state lookups within this borrow.
        if !plan.lifecycles().chunk_by(|a, b| a == b).all(|group| {
            let (id, incarnation) = &group[0];
            if plan.retires(id, *incarnation) {
                self.world.asset_definitions.get(id).is_none()
                    && self.world.axt_asset_incarnations.get(id).is_none()
                    && self.quantity_retirement_indexes_empty(id)
            } else {
                self.world.asset_definitions.get(id).is_some()
                    && self.world.axt_asset_incarnations.get(id) == Some(incarnation)
            }
        }) {
            return false;
        }
        let zero = Quantity::zero();
        let mut projections = plan.ordered_projections().peekable();
        while let Some((key, _, after)) = projections.next() {
            if projections.peek().is_some_and(|(next, _, _)| *next == key) {
                continue;
            }
            if self.quantity_projection(key).unwrap_or(&zero) != after {
                return false;
            }
        }
        true
    }

    #[cfg(test)]
    fn quantity_expected_state(
        &self,
        kinds: &[FastpqExecutionEffectKindV1],
    ) -> Result<QuantityWritePlan<QuantityWriteKey, Quantity>, QuantityCaptureIssue> {
        if !self.quantity_facts_match_live_lifecycle(kinds) {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let effects = kinds
            .iter()
            .enumerate()
            .map(|(ordinal, kind)| FastpqExecutionEffectV1 {
                ordinal: u32::try_from(ordinal).unwrap(),
                authority_digest: Hash::new([]),
                authorization_context: Hash::new([]),
                kind: kind.clone(),
            })
            .collect::<Vec<_>>();
        let plan = QuantityWritePlan::from_effects(
            &effects,
            kinds.len() * 2,
            self.pipeline_ivm_prepared_cache.execution_budget(),
        )
        .map_err(|_| QuantityCaptureIssue::Capacity)?;
        if !self.quantity_pre_state_matches(&plan) {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        Ok(plan)
    }

    fn quantity_candidate_issue(&mut self, issue: QuantityCaptureIssue) {
        self.pending_fastpq_quantity_candidate.poison(issue);
    }
    fn quantity_balance_input<'a>(
        &self,
        id: &'a AssetId,
    ) -> Result<QuantityBalanceInput<'a>, QuantityCaptureIssue> {
        if self.world.asset_definitions.get(id.definition()).is_none() {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let incarnation = self
            .world
            .axt_asset_incarnations
            .get(id.definition())
            .copied()
            .ok_or(QuantityCaptureIssue::MissingIncarnation)?;
        incarnation
            .validate()
            .map_err(|_| QuantityCaptureIssue::MissingIncarnation)?;
        Ok(QuantityBalanceInput {
            definition: id.definition(),
            incarnation,
            account: id.account(),
            scope: *id.scope(),
        })
    }
    #[cfg(test)]
    fn quantity_balance_identity(
        &self,
        id: &AssetId,
    ) -> Result<FastpqExecutionBalanceV1, QuantityCaptureIssue> {
        let input = self.quantity_balance_input(id)?;
        Ok(FastpqExecutionBalanceV1 {
            asset: FastpqExecutionAssetV1 {
                definition: input.definition.clone(),
                incarnation: input.incarnation,
            },
            account: input.account.clone(),
            scope: input.scope,
        })
    }
    #[cfg(test)]
    fn prepare_quantity_candidate(
        &self,
        authority: &AccountId,
        entry_hash: Hash,
        authorization_context: Hash,
        kinds: &[FastpqExecutionEffectKindV1],
    ) -> Result<PreparedQuantityCapture, QuantityCaptureIssue> {
        self.prepare_quantity_candidate_inputs(
            authority,
            entry_hash,
            authorization_context,
            kinds.iter().map(|kind| Ok(kind.into())),
        )
    }
    fn prepare_quantity_candidate_inputs<'a, Inputs>(
        &self,
        authority: &AccountId,
        entry_hash: Hash,
        authorization_context: Hash,
        mut kinds: Inputs,
    ) -> Result<PreparedQuantityCapture, QuantityCaptureIssue>
    where
        Inputs:
            Clone + ExactSizeIterator<Item = Result<QuantityKindInput<'a>, QuantityCaptureIssue>>,
    {
        if self.world.assets.has_raw_write() || self.world.asset_definitions.has_raw_write() {
            return Err(QuantityCaptureIssue::UnownedMutation);
        }
        // A generic iterator's Clone need not reproduce the same values.
        // Freeze the singleton once, after the raw-write guard, so validation,
        // commitment, write permits and the funded tape copy all use exactly
        // the same borrowed quantities, scopes and operation tag.
        if kinds.len() == 1 {
            let kind = kinds.next().ok_or(QuantityCaptureIssue::InvalidFacts)??;
            if kinds.next().is_some() {
                return Err(QuantityCaptureIssue::InvalidFacts);
            }
            // Both transfer and fee preparation now clone one pointer for each
            // pass over this exact input. Keep the larger caller iterator out
            // of the journal, write plan and tape loops for the singleton case.
            return self.prepare_resolved_quantity_inputs::<true, _>(
                authority,
                entry_hash,
                authorization_context,
                std::iter::once(&kind).copied().map(Ok),
            );
        }
        self.prepare_resolved_quantity_inputs::<false, _>(
            authority,
            entry_hash,
            authorization_context,
            kinds,
        )
    }

    fn prepare_resolved_quantity_inputs<'a, const FROZEN_SINGLETON: bool, Inputs>(
        &self,
        authority: &AccountId,
        entry_hash: Hash,
        authorization_context: Hash,
        kinds: Inputs,
    ) -> Result<PreparedQuantityCapture, QuantityCaptureIssue>
    where
        Inputs:
            Clone + ExactSizeIterator<Item = Result<QuantityKindInput<'a>, QuantityCaptureIssue>>,
    {
        for kind in kinds.clone() {
            if !self.quantity_kind_matches_live_lifecycle(kind?) {
                return Err(QuantityCaptureIssue::InvalidFacts);
            }
        }
        let captured = self
            .capture_original_fastpq_transcript_source(entry_hash)
            .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
        self.fastpq_source_quota
            .require_existing_quantity_capture_entry(entry_hash, captured.is_protocol_purpose())
            .map_err(|_| QuantityCaptureIssue::UnsupportedOwner)?;
        let context = FastpqExecutionEffectContextV1 {
            source: captured.source(),
            entry: FastpqSourceExecutionEntryV1 {
                entry_hash,
                execution_kind: captured.execution_kind(),
                route: captured.route(),
                dataspace_id: captured.dataspace_id(),
            },
        };
        let authority_digest = self.prepared_transfer_digests.authority_digest(authority);
        #[cfg(test)]
        let _pressure = QUANTITY_PRESSURE.get().and_then(|(target, leave)| {
            if target != entry_hash {
                return None;
            }
            QUANTITY_PRESSURE.set(None);
            let budget = self.pipeline_ivm_prepared_cache.execution_budget();
            let take = budget.limit_bytes() - budget.reserved_bytes() - leave;
            Some(budget.try_reserve_bytes(take).unwrap())
        });
        let (journal, frame) = match PreparedQuantityJournal::prepare(
            self,
            context,
            authority_digest,
            authorization_context,
            kinds.clone(),
        ) {
            Ok((journal, frame)) => (Ok(journal), frame),
            Err(commitment_journal::PrepareError::Unsupported(issue)) => return Err(issue),
            Err(commitment_journal::PrepareError::Deferred(refusal)) => (Err(refusal), None),
        };
        // Do not allocate an optional proof tape after the mandatory owner refused.
        let archive = if journal.is_ok() {
            self.prepare_quantity_archive_inputs(
                context,
                authority_digest,
                authorization_context,
                if FROZEN_SINGLETON { frame } else { None },
                kinds,
            )
        } else {
            Err(QuantityCaptureIssue::Capacity)
        };
        Ok(PreparedQuantityCapture { journal, archive })
    }

    // The mandatory journal and the optional tape observe the same immutable
    // pre-movement State. Reuse its validated lifecycle, route and quota identity.
    fn prepare_quantity_archive_inputs<'a, Inputs>(
        &self,
        context: FastpqExecutionEffectContextV1,
        authority_digest: Hash,
        authorization_context: Hash,
        frame: Option<MeasuredQuantityFrame>,
        kinds: Inputs,
    ) -> Result<PreparedQuantityArchive, QuantityCaptureIssue>
    where
        Inputs:
            Clone + ExactSizeIterator<Item = Result<QuantityKindInput<'a>, QuantityCaptureIssue>>,
    {
        if self.pending_fastpq_quantity_candidate.issue.is_some()
            || self.block_fastpq_quantity_candidate.issue.is_some()
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let entry_hash = context.entry.entry_hash;
        let parent = &*self.block_fastpq_quantity_candidate;
        let pending_archive = &self.pending_fastpq_quantity_candidate;
        let insert = parent
            .entries
            .prepare_insert(&pending_archive.entries, &entry_hash);
        let block = insert.baseline;
        let pending = insert.current;
        if block
            .into_iter()
            .chain(pending)
            .any(|entry| entry.context != context)
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let previous = pending.or(block);
        let prefix = previous.map_or(&[][..], |entry| entry.effects.as_slice());
        let old_full = previous
            .map(|entry| entry.measurement.full)
            .unwrap_or_default();
        let ordinal = prefix.len();
        let total = ordinal
            .checked_add(kinds.len())
            .ok_or(QuantityCaptureIssue::Capacity)?;
        let profile = self.fastpq_source_policy.0;
        let limit = if context.entry.execution_kind
            == iroha_data_model::fastpq::FastpqSourceExecutionKindV1::ProtocolPurpose
            && !self.fastpq_source_quota.is_native_purpose(entry_hash)
        {
            profile.mandatory.per_obligation
        } else {
            profile.intrinsic
        };
        let tape = QuantityTape::prepare_inputs(
            context,
            prefix,
            kinds,
            authority_digest,
            authorization_context,
            limit.max_deltas as usize,
            self.pipeline_ivm_prepared_cache.execution_budget(),
        )?;
        // The prefix is copied from the immutable tape that owns this measurement.
        // Standalone frame lengths add exactly, irrespective of the outer tape layout.
        let mut frames = old_full.input_bytes;
        let mut length = QuantityTapeLength::new(
            context,
            previous.map(|entry| entry.measurement.full.statement_bytes),
        );
        let added = &tape.effects[ordinal..];
        for effect in added {
            // Only a complete compact root measurement of this singleton can
            // replace the standalone count. The independent census still
            // re-encodes and commits every effect from the owned tape.
            let frame_len = if let Some(measured) = &frame
                && length.is_some()
                && added.len() == 1
                && effect.ordinal == measured.ordinal
            {
                #[cfg(test)]
                REUSED_EFFECT_FRAMES.set(REUSED_EFFECT_FRAMES.get() + 1);
                measured.bytes
            } else {
                norito::canonical_frame_len(effect)
                    .map_err(|_| QuantityCaptureIssue::InvalidFacts)?
            };
            length = length.and_then(|size| size.append(frame_len));
            frames = frames
                .checked_add(u64::try_from(frame_len).map_err(|_| QuantityCaptureIssue::Capacity)?)
                .ok_or(QuantityCaptureIssue::Capacity)?;
            if frames > limit.max_input_transcript_bytes {
                return Err(QuantityCaptureIssue::Capacity);
            }
        }
        let bytes = match length.and_then(QuantityTapeLength::bytes) {
            Some(bytes) => bytes,
            None => norito::canonical_frame_len(tape.wire())
                .map_err(|_| QuantityCaptureIssue::InvalidFacts)?,
        };
        if u64::try_from(bytes).map_err(|_| QuantityCaptureIssue::Capacity)?
            > limit.max_statement_bytes
        {
            return Err(QuantityCaptureIssue::Capacity);
        }
        if pending_archive
            .base_usage
            .is_some_and(|base| base != parent.usage)
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let baseline = block
            .map(|entry| entry.measurement.full)
            .unwrap_or_default();
        if pending.is_some_and(|entry| entry.measurement.baseline != baseline) {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let full = QuantityCandidateUsage {
            entries: 1,
            deltas: u64::try_from(total).map_err(|_| QuantityCaptureIssue::Capacity)?,
            input_bytes: frames,
            statement_bytes: u64::try_from(bytes).map_err(|_| QuantityCaptureIssue::Capacity)?,
        };
        let aggregate = parent
            .usage
            .checked_add(pending_archive.usage)
            .and_then(|usage| usage.checked_sub(old_full))
            .and_then(|usage| usage.checked_add(full))
            .ok_or(QuantityCaptureIssue::Capacity)?;
        if aggregate.entries > u64::from(profile.block.max_executed_entries)
            || aggregate.deltas > u64::from(profile.block.max_deltas)
            || aggregate.input_bytes > profile.block.max_input_transcript_bytes
            || aggregate.statement_bytes > profile.block.max_total_statement_bytes
        {
            return Err(QuantityCaptureIssue::Capacity);
        }
        let accounting = PreparedQuantityAccounting {
            parent_before: parent.usage,
            pending_before: pending_archive.usage,
            old_full,
            measurement: QuantityEntryMeasurement { baseline, full },
            pending_after: aggregate
                .checked_sub(parent.usage)
                .ok_or(QuantityCaptureIssue::InvalidFacts)?,
        };
        let pending_capacity = insert
            .pending_capacity
            .ok_or(QuantityCaptureIssue::Capacity)?;
        let parent_capacity = insert
            .parent_capacity
            .ok_or(QuantityCaptureIssue::Capacity)?;
        let budget = self.pipeline_ivm_prepared_cache.execution_budget();
        let pending_backing = pending_archive
            .entries
            .prepare_growth(None, pending_capacity, budget)
            .map_err(QuantityCaptureIssue::from_buffer)?;
        #[cfg(test)]
        let _archive_pressure = (ARCHIVE_PRESSURE.get() == Some(entry_hash)).then(|| {
            ARCHIVE_PRESSURE.set(None);
            budget
                .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
                .unwrap()
        });
        let parent_backing = parent
            .entries
            .prepare_growth(
                pending_archive.parent_backing.as_ref(),
                parent_capacity,
                budget,
            )
            .map_err(QuantityCaptureIssue::from_buffer)?;
        let lifecycle_order = QuantityLifecycleOrder::prepare(
            &tape.effects,
            self.pipeline_ivm_prepared_cache.execution_budget(),
        )?;
        Ok(PreparedQuantityArchive {
            lifecycle_order,
            accounting,
            tape,
            pending_backing,
            parent_backing,
        })
    }
    /// Apply only after original mandatory journal admission; retain optional tape refusal.
    pub(crate) fn apply_with_quantity_candidate<T>(
        &mut self,
        prepared: Result<PreparedQuantityCapture, QuantityCaptureIssue>,
        apply: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.is_execution_deferred() {
            return Err(InstructionExecutionError::InvariantViolation(
                "local execution attempt did not complete".into(),
            ));
        }
        let (mut journal, mut prepared) = match prepared {
            Ok(PreparedQuantityCapture {
                journal: Err(refusal),
                ..
            }) => {
                let _ = self.defer_execution(refusal);
                return Err(InstructionExecutionError::InvariantViolation(
                    "local execution attempt did not complete".into(),
                ));
            }
            Ok(PreparedQuantityCapture {
                journal: Ok(journal),
                archive,
            }) => {
                let archive = match archive {
                    Ok(archive) => Some(archive),
                    Err(issue) => {
                        self.quantity_candidate_issue(issue);
                        None
                    }
                };
                (Some(journal), archive)
            }
            Err(issue) => {
                self.quantity_candidate_issue(issue);
                (None, None)
            }
        };
        if self.world.quantity_mutation_observation.owned {
            self.quantity_candidate_issue(QuantityCaptureIssue::InterruptedScope);
            self.pending_fastpq_quantity_candidate
                .commitments
                .invalidate();
        }
        let previous_owned = self.world.quantity_mutation_observation.owned;
        let previous_plan = self.world.quantity_mutation_observation.plan.take();
        if previous_plan.is_some() {
            self.quantity_candidate_issue(QuantityCaptureIssue::InterruptedScope);
            self.pending_fastpq_quantity_candidate
                .commitments
                .invalidate();
        }
        self.world.quantity_mutation_observation.owned = true;
        self.world.quantity_mutation_observation.plan = journal
            .as_mut()
            .and_then(|journal| journal.write_plan.take());
        let result = apply(self);
        let completed_plan = self.world.quantity_mutation_observation.plan.take();
        let (post_state_matches, tape_matches) =
            completed_plan.as_ref().map_or((false, false), |plan| {
                let archive = prepared
                    .as_mut()
                    .filter(|_| result.is_ok())
                    .map(|prepared| {
                        (
                            prepared.tape.effects.as_slice(),
                            &mut prepared.lifecycle_order,
                        )
                    });
                self.quantity_post_checks(plan, archive)
            });
        self.world.quantity_mutation_observation.plan = previous_plan;
        self.world.quantity_mutation_observation.owned = previous_owned;
        let applied_ports = completed_plan
            .as_ref()
            .map_or(0, QuantityWritePlan::applied_count);
        let permits_complete = completed_plan.is_some_and(|plan| plan.finish().is_ok());
        if journal.is_some() && (!permits_complete || !post_state_matches) {
            self.quantity_candidate_issue(QuantityCaptureIssue::InvalidFacts);
            if applied_ports != 0 {
                self.pending_fastpq_quantity_candidate
                    .commitments
                    .unsupported(CoverageGap::PartialTypedOperation);
            }
        }
        if self.world.assets.has_raw_write() || self.world.asset_definitions.has_raw_write() {
            self.world.quantity_mutation_observation.unowned = true;
            self.quantity_candidate_issue(QuantityCaptureIssue::UnownedMutation);
            self.pending_fastpq_quantity_candidate
                .commitments
                .unsupported(CoverageGap::RawQuantityWrite);
        }
        if result.is_err() {
            // A caller may catch an error after partial writes. Such a candidate can never export.
            self.quantity_candidate_issue(QuantityCaptureIssue::InterruptedScope);
        }
        // A later error may be caught by an enclosing owner. Retain every complete
        // actual operation in this same rollback journal; dropping the transaction
        // discards it together with its World effects.
        if permits_complete
            && post_state_matches
            && let Some(journal) = journal.take()
            && journal.publish(self).is_err()
        {
            self.pending_fastpq_quantity_candidate
                .commitments
                .invalidate();
        }
        if result.is_ok()
            && let Some(prepared) = prepared
        {
            let hash = prepared.tape.context.entry.entry_hash;
            let current_full = self
                .pending_fastpq_quantity_candidate
                .entries
                .get(&hash)
                .or_else(|| self.block_fastpq_quantity_candidate.entries.get(&hash))
                .map(|entry| entry.measurement.full)
                .unwrap_or_default();
            if self.pending_fastpq_quantity_candidate.issue.is_some()
                || self.block_fastpq_quantity_candidate.issue.is_some()
                || self.pending_fastpq_quantity_candidate.usage
                    != prepared.accounting.pending_before
                || self.block_fastpq_quantity_candidate.usage != prepared.accounting.parent_before
                || current_full != prepared.accounting.old_full
            {
                self.quantity_candidate_issue(QuantityCaptureIssue::InterruptedScope);
                return result;
            }
            if !tape_matches {
                self.quantity_candidate_issue(QuantityCaptureIssue::InvalidFacts);
                return result;
            }
            let pending = &mut self.pending_fastpq_quantity_candidate;
            if let Some(backing) = prepared.pending_backing {
                pending.entries.grow(backing);
            }
            pending.entries.insert_reserved(
                hash,
                QuantityArchivedEntry {
                    tape: prepared.tape,
                    measurement: prepared.accounting.measurement,
                },
            );
            if prepared.parent_backing.is_some() {
                pending.parent_backing = prepared.parent_backing;
            }
            pending.usage = prepared.accounting.pending_after;
            pending.base_usage = Some(prepared.accounting.parent_before);
        }
        result
    }
    /// Observe an already-authorized exact transfer; physical journal shortage defers locally.
    /// The caller supplies actual resolved storage IDs, never reconstructed legacy transcript keys.
    pub(crate) fn apply_with_quantity_transfer_candidate<T>(
        &mut self,
        authority: &AccountId,
        entry_hash: Hash,
        authorization_context: Hash,
        legs: &[(AssetId, AssetId, TransferDeltaTranscript)],
        apply: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let prepared = {
            // Singleton resolution and freezing happen after the raw-write
            // guard. The borrowed view expires before the business callback.
            let kinds = legs.iter().map(|(source, destination, delta)| {
                if source.definition() != destination.definition()
                    || source.definition() != &delta.asset_definition
                    || source.account() != &delta.from_account
                    || destination.account() != &delta.to_account
                {
                    return Err(QuantityCaptureIssue::InvalidFacts);
                }
                // Resolve the shared definition once in this exclusive view.
                // Account and balance scope are independent for each leg.
                let source = self.quantity_balance_input(source)?;
                let kind = QuantityKindInput::Transfer(QuantityTransferInput {
                    source,
                    destination: QuantityBalanceInput {
                        definition: destination.definition(),
                        incarnation: source.incarnation,
                        account: destination.account(),
                        scope: *destination.scope(),
                    },
                    amount: &delta.amount,
                    source_before: &delta.from_balance_before,
                    source_after: &delta.from_balance_after,
                    destination_before: &delta.to_balance_before,
                    destination_after: &delta.to_balance_after,
                });
                #[cfg(test)]
                if legs.len() == 1 {
                    SINGLETON_TRANSFER_RESOLUTIONS.set(SINGLETON_TRANSFER_RESOLUTIONS.get() + 1);
                }
                Ok(kind)
            });
            self.prepare_quantity_candidate_inputs(
                authority,
                entry_hash,
                authorization_context,
                kinds,
            )
        };
        self.apply_with_quantity_candidate(prepared, apply)
    }
    /// Reserve the complete original retirement census from the existing execution
    /// pool before any fixed-width lifecycle copy. No detached allocation owner exists.
    pub(crate) fn reserve_quantity_retirement_lifecycles(
        &self,
        count: usize,
    ) -> Result<
        ChargedBuffer<(
            AssetDefinitionId,
            iroha_data_model::nexus::AxtAssetIncarnationV1,
        )>,
        QuantityCaptureIssue,
    > {
        ChargedBuffer::new(count, self.pipeline_ivm_prepared_cache.execution_budget()).map_err(
            |error| {
                let refusal: crate::execution_attempt::ExecutionDeferred = match error {
                    iroha_allocation::ChargedBufferError::Admission(refusal) => refusal.into(),
                    iroha_allocation::ChargedBufferError::Allocator { .. } => {
                        ivm::error::ExecutionDeferral::AllocationUnavailable.into()
                    }
                };
                let _ = self.world.defer_execution(refusal);
                QuantityCaptureIssue::Capacity
            },
        )
    }

    /// Retain the actual signed-call source and its existing quota owner after the
    /// original instruction's authorization/custody checks, before its removals.
    pub(crate) fn retain_quantity_retirement_invocation(
        &self,
    ) -> Result<QuantityRetirementInvocation, QuantityCaptureIssue> {
        let hash = self
            .tx_call_hash
            .ok_or(QuantityCaptureIssue::UnsupportedOwner)?;
        let source = self
            .capture_original_fastpq_transcript_source(hash)
            .map_err(|_| QuantityCaptureIssue::UnsupportedOwner)?;
        let owner = self
            .fastpq_source_quota
            .retain_quantity_retirement_entry(hash)
            .ok_or(QuantityCaptureIssue::UnsupportedOwner)?;
        Ok(QuantityRetirementInvocation {
            source,
            owner,
            pool: self.pipeline_ivm_prepared_cache.execution_budget().clone(),
        })
    }

    /// Reject replacement source, quota or allocation custody even when public
    /// values are equal. Retaining an owner never opens a new logical entry.
    pub(crate) fn validate_quantity_retirement_invocation(
        &self,
        retained: &QuantityRetirementInvocation,
    ) -> Result<Hash, QuantityCaptureIssue> {
        let hash = retained.source.entry_hash();
        let actual = self
            .capture_original_fastpq_transcript_source(hash)
            .map_err(|_| QuantityCaptureIssue::UnsupportedOwner)?;
        if self.tx_call_hash != Some(hash)
            || actual != retained.source
            || !retained
                .pool
                .same_pool(self.pipeline_ivm_prepared_cache.execution_budget())
            || !self
                .fastpq_source_quota
                .matches_quantity_retirement_entry(hash, &retained.owner)
        {
            return Err(QuantityCaptureIssue::UnsupportedOwner);
        }
        Ok(hash)
    }

    /// TODO: retain complete registration and mandatory-owner coverage before
    /// admitting this diagnostic source in any finalized proof dispatcher.
    /// Prepare the original definition erasure after all original selected balances
    /// have been removed. This retains one closed lifecycle fact and one exact permit.
    pub(crate) fn prepare_quantity_retirement_candidate(
        &self,
        authority: &AccountId,
        entry_hash: Hash,
        authorization_context: Hash,
        id: &AssetDefinitionId,
    ) -> Result<PreparedQuantityCapture, QuantityCaptureIssue> {
        let incarnation = self
            .world
            .axt_asset_incarnations
            .get(id)
            .copied()
            .ok_or(QuantityCaptureIssue::MissingIncarnation)?;
        self.prepare_quantity_candidate_inputs(
            authority,
            entry_hash,
            authorization_context,
            std::iter::once(Ok(QuantityKindInput::Retire(id, incarnation))),
        )
    }

    /// Prepare an exact complete-removal burn without changing its original write order.
    /// The existing signed invocation and quota checks still own every captured fact.
    pub(crate) fn prepare_quantity_removal_candidate(
        &self,
        authority: &AccountId,
        entry_hash: Hash,
        authorization_context: Hash,
        id: &AssetId,
        amount: &Quantity,
        supply_after: &Quantity,
    ) -> Result<PreparedQuantityCapture, QuantityCaptureIssue> {
        let mut prepared = self.prepare_quantity_supply_candidate(
            authority,
            (entry_hash, authorization_context),
            id,
            amount,
            false,
            (&Quantity::zero(), supply_after),
        )?;
        if let Ok(journal) = &mut prepared.journal {
            journal
                .write_plan
                .as_mut()
                .ok_or(QuantityCaptureIssue::InvalidFacts)?
                .order_supply_before_complete_removal(id, amount)
                .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
        }
        Ok(prepared)
    }

    /// Borrow exact before-state and the values retained by the original supply owner.
    /// No capture-only arithmetic or intermediate owned effect allocation occurs here.
    pub(crate) fn prepare_quantity_supply_candidate(
        &self,
        authority: &AccountId,
        (entry_hash, authorization_context): (Hash, Hash),
        id: &AssetId,
        amount: &Quantity,
        mint: bool,
        (balance_after, supply_after): (&Quantity, &Quantity),
    ) -> Result<PreparedQuantityCapture, QuantityCaptureIssue> {
        let zero = Quantity::zero();
        let balance = self.quantity_balance_input(id)?;
        // Capture the live overlay total without copying display metadata or resolving aliases.
        let (_, supply_before) = super::asset_quantity_fields(&self.world, id.definition())
            .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
        let change = QuantitySupplyInput {
            balance,
            amount,
            balance_before: self.world.assets.get(id).map_or(&zero, AsRef::as_ref),
            balance_after,
            supply_before,
            supply_after,
        };
        let kind = if mint {
            QuantityKindInput::Mint(change)
        } else {
            QuantityKindInput::Burn(change)
        };
        self.prepare_quantity_candidate_inputs(
            authority,
            entry_hash,
            authorization_context,
            std::iter::once(Ok(kind)),
        )
    }
}

#[cfg(test)]
#[path = "fastpq_quantity_capture_tests.rs"]
mod tests;

#[cfg(test)]
mod migration_child_tests {
    use super::*;

    #[test]
    fn successful_migration_child_keeps_actual_quantity_observation_and_child_count() {
        let world = crate::state::World::default();
        let mut block = world.block();
        let mut archive = QuantityCandidateArchive::default();
        let mut child = block.transaction_without_telemetry(Default::default(), 0);
        // The existing original native observation is what the new apply seam
        // must consume; this control does not grant a quantity capture receipt.
        child.quantity_mutation_observation.unowned = true;
        archive.apply_migration_child(child);
        assert_eq!(archive.applied_world_transactions, 1);
        assert_eq!(archive.issue, Some(QuantityCaptureIssue::UnownedMutation));
        assert_eq!(block.assets.write_observation().1, 1);
        assert_eq!(block.asset_definitions.write_observation().1, 1);
    }

    #[test]
    fn discarded_migration_child_never_advances_quantity_observation() {
        let world = crate::state::World::default();
        let mut block = world.block();
        let archive = QuantityCandidateArchive::default();
        let mut child = block.transaction_without_telemetry(Default::default(), 0);
        child.quantity_mutation_observation.unowned = true;
        drop(child);
        assert_eq!(archive.applied_world_transactions, 0);
        assert_eq!(archive.issue, None);
        assert_eq!(block.assets.write_observation().1, 0);
        assert_eq!(block.asset_definitions.write_observation().1, 0);
    }
}
