//! Original completed source census joined to immutable candidate quantity tapes.
//!
//! Every producer invocation remains explicit, including rejected and zero-effect
//! calls. This local owner grants no finality, proof availability or publication.
//! TODO: close lifecycle, mandatory supply and full physical source ownership, then
//! integrate the complete relation and atomic D7/finalized custody before export.

use super::*;
use crate::state::fastpq_quantity_archive::FrozenQuantityArchive;
use iroha_allocation::{AllocationBudget, ChargedShared, ReservedChargedShared};
use iroha_data_model::fastpq::{FastpqExecutionEffectCommitmentV1, FastpqSourceStatementContextV1};
use std::sync::Arc;

/// A failed or interrupted original attempt cannot be replaced with another census.
#[derive(Default)]
#[expect(
    clippy::large_enum_variant,
    reason = "The sealed census stays in its original owner; phase transitions do not allocate new backing"
)]
pub(super) enum QuantitySourceCensusState {
    #[default]
    Unsealed,
    Preparing,
    Sealed(QuantitySourceCensus),
    Failed,
}

impl QuantitySourceCensusState {
    pub(super) fn is_preparing_or_sealed(&self) -> bool {
        matches!(self, Self::Preparing | Self::Sealed(_))
    }
}

/// Fixed-size facts for one position in the original producer's complete order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct QuantitySourceEntrySeal {
    // Retain the exact context, count and chain that produced the checked digest.
    // The chain occupies the same space as the final digest.
    pub(super) commitment: FastpqExecutionEffectCommitmentV1,
    pub(super) frame_bytes: u64,
}

impl QuantitySourceEntrySeal {
    pub(super) fn verify_journal(
        &self,
        archive: &QuantityCandidateArchive,
    ) -> Result<bool, QuantityCaptureIssue> {
        // Always consult the live journal, including its coverage and invalidation
        // flags. Equality includes every input of the canonical source digest.
        let (original, present) = archive.commitments.original(*self.commitment.context())?;
        if original != self.commitment {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        // A nested caller can still hit a depth refusal even without a work meter.
        if !norito::core::unmetered_encode_root() {
            original
                .digest()
                .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
        }
        Ok(present)
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static TAPE_MEASUREMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Independent tape replays whose final context hash was redundant.
    static EQUAL_CHAINS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Move-only retention of the exact original inventory and its quantity projection.
///
/// The new fixed backing is charged before allocation. The inventory and frozen
/// source contexts retain their existing Arc allocations without cloning contents.
/// Original inventory allocation and canonical serializer scratch remain their
/// existing owners' obligations; this does not claim complete physical capture.
pub(super) struct QuantitySourceCensus {
    entries: ChargedBuffer<QuantitySourceEntrySeal>,
    inventory: Arc<FastpqSourceInventoryV1>,
    frozen: Arc<crate::fastpq::FastpqBlockStartSourceContext>,
    creation_time_ms: u64,
    /// Final execution role/permission/epoch table, not account-role authority.
    permission: crate::fastpq::permission_context::PermissionContextSeal,
    applied_world_transactions: u64,
    usage: QuantityCandidateUsage,
    /// Reserved before any capture backing, then consumed by the original finalizer.
    pending_archive: Option<ReservedChargedShared<FrozenQuantityArchive<QuantityArchivedEntry>>>,
    /// The exact original immutable tape-map allocation and all nested credits.
    archive: Option<ChargedShared<FrozenQuantityArchive<QuantityArchivedEntry>>>,
    /// Same finite execution pool; cloning this handle creates no capacity.
    pool: AllocationBudget,
}

/// Replay from ordinal zero, counting the same immutable effects as we hash.
/// No counter, prefix or commitment from the execution journal is an input.
/// Compact tapes contain a length-prefixed context and a length-prefixed sequence of
/// bare effects. `QuantityTapeLength` removes the standalone headers and
/// padding and accounts for both the element and sequence length prefixes.
/// A miss leaves the caller's original count and ordered replay untouched.
fn measured_replay(
    wire: &FastpqExecutionEffectsV1,
) -> Option<(u64, FastpqExecutionEffectCommitmentV1)> {
    if norito::core::effective_decode_flags().is_some() || norito::core::prepaid_validation_active()
    {
        return None;
    }
    let FastpqExecutionEffectsV1 { context, effects } = wire;
    // This also requires an unmetered compact encoding root.
    let mut length = QuantityTapeLength::new(*context, None)?;
    let mut tape = FastpqExecutionEffectCommitmentV1::new(*context);
    for effect in effects {
        let frame = tape.append_measured(effect.into()).ok()??;
        length = length.append(frame)?;
    }
    let bytes = u64::try_from(length.bytes()?).ok()?;
    (bytes <= norito::core::max_archive_len()).then_some((bytes, tape))
}

/// Check one original tape's size, ordered commitment and live journal binding.
fn entry_seal(
    archive: &QuantityCandidateArchive,
    source: FastpqSourceStatementContextV1,
    entry: FastpqSourceExecutionEntryV1,
    encoded_contexts: bool,
) -> Result<(QuantitySourceEntrySeal, QuantityCandidateUsage, bool), QuantityCaptureIssue> {
    let context = FastpqExecutionEffectContextV1 { source, entry };
    let empty = FastpqExecutionEffectsV1 {
        context,
        effects: Vec::new(),
    };
    let captured = archive.entries.get(&entry.entry_hash);
    let wire = captured.map_or(&empty, |captured| &**captured);
    #[cfg(test)]
    TAPE_MEASUREMENTS.set(TAPE_MEASUREMENTS.get() + 1);
    let effect_count =
        u32::try_from(wire.effects.len()).map_err(|_| QuantityCaptureIssue::Capacity)?;
    let replayed = measured_replay(wire);
    let frame_bytes = match replayed {
        Some((bytes, _)) => bytes,
        None => u64::try_from(
            norito::canonical_frame_len(wire).map_err(|_| QuantityCaptureIssue::InvalidFacts)?,
        )
        .map_err(|_| QuantityCaptureIssue::Capacity)?,
    };
    let usage = if let Some(captured) = captured {
        if captured.context != context
            || wire.context != context
            || effect_count == 0
            || captured.measurement.baseline != QuantityCandidateUsage::default()
            || captured.measurement.full.entries != 1
            || captured.measurement.full.deltas != u64::from(effect_count)
            || captured.measurement.full.statement_bytes != frame_bytes
            // A completed append_measured already checked each contiguous ordinal.
            || (replayed.is_none()
                && wire
                    .effects
                    .iter()
                    .enumerate()
                    .any(|(index, effect)| usize::try_from(effect.ordinal).ok() != Some(index)))
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        captured.measurement.full
    } else {
        QuantityCandidateUsage::default()
    };
    // Replay every effect from ordinal zero without reading the journal.
    let tape = match replayed {
        Some((_, tape)) => tape,
        None => FastpqExecutionEffectCommitmentV1::try_from(wire)
            .map_err(|_| QuantityCaptureIssue::InvalidFacts)?,
    };
    // Looking up the original is pure. Only consume its verdict early on
    // exact equality, including context, count and the independently rebuilt
    // chain. The mandatory dense projection already encoded this very context.
    // A measured replay requires an unmetered compact root and the complete
    // tape (which contains the context) still fits the current archive cap.
    // No output of the redundant final two hashes survives this comparison.
    if encoded_contexts
        && effect_count != 0
        && replayed.is_some()
        && frame_bytes <= norito::core::max_archive_len()
        && let Ok((commitment, true)) = archive.commitments.original(context)
        && tape == commitment
    {
        #[cfg(test)]
        EQUAL_CHAINS.set(EQUAL_CHAINS.get() + 1);
        let seal = QuantitySourceEntrySeal {
            commitment,
            frame_bytes,
        };
        return Ok((seal, usage, true));
    }
    // Retain the original encoding error before any journal error. Unequal
    // chains still compare their final digests, even on an unmetered thread.
    let effects_digest = tape
        .digest()
        .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
    let (commitment, present) = archive.commitments.original(context)?;
    if commitment.count() != effect_count {
        return Err(QuantityCaptureIssue::InvalidFacts);
    }
    // Identical context, count and ordered chain give the very same digest.
    // Preserve the second encoding under metering or nesting and the original
    // digest comparison whenever the two independently built inputs differ.
    if (!norito::core::unmetered_encode_root() || tape != commitment)
        && commitment
            .digest()
            .map_err(|_| QuantityCaptureIssue::InvalidFacts)?
            != effects_digest
    {
        return Err(QuantityCaptureIssue::InvalidFacts);
    }
    let seal = QuantitySourceEntrySeal {
        commitment,
        frame_bytes,
    };
    Ok((seal, usage, present))
}

/// Replay the original immutable tapes directly into their prepaid, ordered slots.
/// Only nonnegative checked sums cross worker boundaries. A refused parallel pass
/// is discarded and the serial pass reports the first failure in source order.
pub(super) fn seal_entries(
    archive: &QuantityCandidateArchive,
    source: FastpqSourceStatementContextV1,
    inputs: &[FastpqSourceExecutionEntryV1],
    entries: &mut ChargedBuffer<QuantitySourceEntrySeal>,
    pool: Option<&rayon::ThreadPool>,
) -> Result<(QuantityCandidateUsage, usize), QuantityCaptureIssue> {
    use rayon::prelude::*;

    // This borrow spans every worker and any ordered retry. A different
    // slice, even one with equal entries, never inherits the encoding check.
    let encoded = archive.commitments.encoded_all_contexts(source, inputs);

    // A small block cannot amortize dispatch. Nesting, meters, explicit layouts
    // and prepaid validation must stay on the caller's original thread.
    if inputs.len() >= 256
        && norito::core::unmetered_encode_root()
        && norito::core::effective_decode_flags().is_none()
        && !norito::core::prepaid_validation_active()
        && let Some(pool) = pool.filter(|pool| pool.current_num_threads() > 1)
    {
        let (first, usage, found) = entry_seal(archive, source, inputs[0], encoded)?;
        // Initialize the fixed backing without a second result vector. Every
        // position except the first is overwritten before a successful return.
        for _ in inputs {
            entries.push_reserved(first);
        }
        let tail = &mut entries.as_mut_slice()[1..];
        let totals = pool.install(|| {
            tail.par_chunks_mut(64)
                .zip_eq(inputs[1..].par_chunks(64))
                .map(|(slots, chunk)| {
                    if !norito::core::unmetered_encode_root() {
                        return None;
                    }
                    let mut subtotal = QuantityCandidateUsage::default();
                    let mut present = 0usize;
                    for (slot, &input) in slots.iter_mut().zip(chunk) {
                        let (seal, contribution, found) =
                            entry_seal(archive, source, input, encoded).ok()?;
                        *slot = seal;
                        subtotal = subtotal.checked_add(contribution)?;
                        present += usize::from(found);
                    }
                    Some((subtotal, present))
                })
                .try_reduce(
                    || (QuantityCandidateUsage::default(), 0usize),
                    |(a, n), (b, m)| Some((a.checked_add(b)?, n.checked_add(m)?)),
                )
        });
        if let Some((rest, count)) = totals
            && let Some(total) = usage.checked_add(rest)
        {
            return Ok((total, count + usize::from(found)));
        }
        entries.truncate(0);
    }
    let mut usage = QuantityCandidateUsage::default();
    let mut present = 0usize;
    for &entry in inputs {
        let (seal, contribution, found) = entry_seal(archive, source, entry, encoded)?;
        present += usize::from(found);
        usage = usage
            .checked_add(contribution)
            .ok_or(QuantityCaptureIssue::Capacity)?;
        entries.push_reserved(seal);
    }
    Ok((usage, present))
}

impl QuantitySourceCensus {
    pub(super) fn prepare(
        block: &StateBlock<'_>,
        budget: &AllocationBudget,
    ) -> Result<Self, QuantityCaptureIssue> {
        let archive = &block.fastpq_quantity_candidate;
        if let Some(issue) = archive.issue.clone() {
            return Err(issue);
        }
        let inventory = block
            .verified_fastpq_source_inventory_for_capture()
            .map_err(|_| QuantityCaptureIssue::UnsupportedOwner)?;
        let frozen = block
            .fastpq_source_context
            .as_ref()
            .ok_or(QuantityCaptureIssue::UnsupportedOwner)?;
        let limits = block.fastpq_source_policy_at_block_start().0.block;
        if u64::try_from(inventory.entries().len()).map_err(|_| QuantityCaptureIssue::Capacity)?
            > u64::from(limits.max_executed_entries)
            || archive.usage.entries > u64::from(limits.max_executed_entries)
            || archive.usage.deltas > u64::from(limits.max_deltas)
            || archive.usage.input_bytes > limits.max_input_transcript_bytes
            || archive.usage.statement_bytes > limits.max_total_statement_bytes
        {
            return Err(QuantityCaptureIssue::Capacity);
        }
        let entry_layout =
            std::alloc::Layout::array::<QuantitySourceEntrySeal>(inventory.entries().len())
                .map_err(|_| QuantityCaptureIssue::Capacity)?;
        let permission_layout = crate::fastpq::permission_context::permission_table_backing_layout(
            block.world.roles.iter(),
        )
        .map_err(|_| QuantityCaptureIssue::Capacity)?;
        let archive_layout =
            ChargedShared::<FrozenQuantityArchive<QuantityArchivedEntry>>::allocation_layout();
        let required = entry_layout
            .size()
            .checked_add(permission_layout.size())
            .and_then(|bytes| bytes.checked_add(archive_layout.size()))
            .ok_or(QuantityCaptureIssue::Capacity)?;
        // One original admission funds both complete explicit backings before
        // allocating either. The role scratch is freed after its digest is made.
        let mut reservation = budget
            .try_reserve_bytes(required)
            .map_err(QuantityCaptureIssue::Admission)?;
        let mut entries =
            ChargedBuffer::from_reservation(inventory.entries().len(), &mut reservation)
                .map_err(QuantityCaptureIssue::from_prepaid)?;
        let pending_archive = ChargedShared::reserve_from(&mut reservation)
            .map_err(|_| QuantityCaptureIssue::Capacity)?;
        let pool = block.state_ref.pipeline_parallelism().pool();
        let (usage, present) = seal_entries(
            archive,
            inventory.source(),
            inventory.entries(),
            &mut entries,
            pool.as_deref(),
        )?;
        if usage != archive.usage
            || present != archive.commitments.entry_count()
            || usize::try_from(usage.entries).ok() != Some(archive.entries.len())
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let permission = crate::fastpq::permission_context::prepaid_permission_table_seal(
            || block.world.roles.iter(),
            &mut reservation,
        )
        .map_err(|error| match error {
            crate::fastpq::permission_context::PermissionContextError::Capacity => {
                QuantityCaptureIssue::Capacity
            }
            crate::fastpq::permission_context::PermissionContextError::Encoding => {
                QuantityCaptureIssue::InvalidFacts
            }
        })?;
        if reservation.remaining_bytes() != 0 {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        Ok(Self {
            entries,
            inventory,
            frozen: Arc::clone(frozen),
            creation_time_ms: block._curr_block.creation_time_ms,
            permission,
            applied_world_transactions: archive.applied_world_transactions,
            usage,
            pending_archive: Some(pending_archive),
            archive: None,
            pool: budget.clone(),
        })
    }

    /// Consume the original tape-map backing into its prepaid immutable shell.
    /// Called only within the same completed producer finalizer after preparation.
    fn retain_original_archive(
        &mut self,
        archive: &mut QuantityCandidateArchive,
    ) -> Result<(), QuantityCaptureIssue> {
        let incoming_issue = &archive.issue;
        if incoming_issue.is_some()
            || self.archive.is_some()
            || archive.applied_world_transactions != self.applied_world_transactions
            || archive.usage != self.usage
            || !archive.entries.belongs_to(&self.pool)
            || archive
                .entries
                .iter()
                .any(|(_, entry)| !entry.tape.belongs_to(&self.pool))
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let shell = self
            .pending_archive
            .take()
            .ok_or(QuantityCaptureIssue::InvalidFacts)?;
        self.archive = Some(archive.entries.freeze(shell)?);
        Ok(())
    }

    fn verify_current(&self, block: &StateBlock<'_>) -> Result<(), QuantityCaptureIssue> {
        let archive = &block.fastpq_quantity_candidate;
        let current = block
            .verified_fastpq_source_inventory_for_capture()
            .map_err(|_| QuantityCaptureIssue::UnsupportedOwner)?;
        if !Arc::ptr_eq(&self.inventory, &current)
            || self.pending_archive.is_some()
            || self
                .archive
                .as_ref()
                .is_none_or(|retained| !archive.entries.retains_frozen(retained))
            || !archive.entries.belongs_to(&self.pool)
            || block
                .fastpq_source_context
                .as_ref()
                .is_none_or(|frozen| !Arc::ptr_eq(&self.frozen, frozen))
            || self.creation_time_ms != block._curr_block.creation_time_ms
            || self.applied_world_transactions != archive.applied_world_transactions
            || self.usage != archive.usage
            || self.entries.as_slice().len() != self.inventory.entries().len()
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        if !self
            .permission
            .matches(block.world.roles.iter())
            .map_err(|_| QuantityCaptureIssue::InvalidFacts)?
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        // Preparation measured every original tape (including synthetic empty rows)
        // and summed its usage before the same exclusive finalizer froze the map.
        // The map, inventory, source context and aggregate usage were checked above.
        // The independent commitment journal still has to match on every read.
        let metered =
            norito::core::decode_limits_active() || norito::core::encode_work_accounting_active();
        let mut rows = if norito::core::unmetered_encode_root() {
            archive.commitments.covered_rows().map(Iterator::peekable)
        } else {
            None
        };
        let mut present = 0usize;
        for (retained, original) in self.entries.as_slice().iter().zip(self.inventory.entries()) {
            let found = if metered || retained.frame_bytes > norito::core::max_archive_len() {
                let (current, _, found) =
                    entry_seal(archive, self.inventory.source(), *original, false)?;
                if retained != &current {
                    return Err(QuantityCaptureIssue::InvalidFacts);
                }
                found
            } else {
                // A matching physical row proves presence, including explicit
                // empty commitments. A missing or out-of-order key still needs
                // the original lookup and must not consume the next row.
                let found = if let Some((_, live)) = rows
                    .as_mut()
                    .and_then(|rows| rows.next_if(|(key, _)| **key == original.entry_hash))
                {
                    if live != &retained.commitment {
                        return Err(QuantityCaptureIssue::InvalidFacts);
                    }
                    true
                } else {
                    retained.verify_journal(archive)?
                };
                if retained.commitment.context().entry != *original {
                    return Err(QuantityCaptureIssue::InvalidFacts);
                }
                found
            };
            present += usize::from(found);
        }
        if present != archive.commitments.entry_count()
            || usize::try_from(self.usage.entries).ok() != Some(archive.entries.len())
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        Ok(())
    }

    /// Retain only the actual sealed optional archive for later original-pool work.
    pub(super) fn retained_archive_for_work(
        &self,
        block: &StateBlock<'_>,
    ) -> Result<ChargedShared<FrozenQuantityArchive<QuantityArchivedEntry>>, QuantityCaptureIssue>
    {
        self.verify_current(block)?;
        self.archive
            .clone()
            .ok_or(QuantityCaptureIssue::InvalidFacts)
    }

    #[cfg(test)]
    pub(super) fn entries(&self) -> &[QuantitySourceEntrySeal] {
        self.entries.as_slice()
    }

    #[cfg(test)]
    pub(super) fn retained_archive(
        &self,
    ) -> ChargedShared<FrozenQuantityArchive<QuantityArchivedEntry>> {
        self.archive
            .as_ref()
            .expect("original completed source archive")
            .clone()
    }

    #[cfg(test)]
    pub(super) fn statement_context(
        &self,
        entry_index: usize,
    ) -> Option<iroha_data_model::fastpq::FastpqPublicInputs> {
        let entry = self.entries.as_slice().get(entry_index)?;
        Some(iroha_data_model::fastpq::FastpqPublicInputs {
            dsid: crate::fastpq::dataspace_id_bytes(entry.commitment.context().entry.dataspace_id),
            slot: self.creation_time_ms.saturating_mul(1_000_000),
            old_root: [0; 32],
            new_root: [0; 32],
            perm_root: self.permission.root(),
            tx_set_hash: self.inventory.tx_set_hash(),
        })
    }
}

impl StateBlock<'_> {
    /// Called solely by the original completed output producer's successful finalizer.
    pub(in crate::state) fn retain_quantity_source_census(&mut self) {
        self.observe_quantity_block_journals();
        if self.fastpq_quantity_candidate.issue.is_some() {
            return;
        }
        if !matches!(
            self.fastpq_quantity_candidate.source_census,
            QuantitySourceCensusState::Unsealed
        ) {
            self.fastpq_quantity_candidate
                .poison(QuantityCaptureIssue::InvalidFacts);
            return;
        }
        // A caught unwind leaves Preparing; observation refuses it and cannot retry.
        self.fastpq_quantity_candidate.source_census = QuantitySourceCensusState::Preparing;
        let prepared = QuantitySourceCensus::prepare(
            self,
            self.pipeline_ivm_prepared_cache.execution_budget(),
        );
        match prepared {
            Ok(mut census) => {
                match census.retain_original_archive(&mut self.fastpq_quantity_candidate) {
                    Ok(()) => {
                        self.fastpq_quantity_candidate.source_census =
                            QuantitySourceCensusState::Sealed(census)
                    }
                    Err(issue) => self.fastpq_quantity_candidate.poison(issue),
                }
            }
            Err(issue) => self.fastpq_quantity_candidate.poison(issue),
        }
    }

    pub(in crate::state) fn reject_quantity_source_census(&mut self) {
        assert!(
            matches!(
                self.execution_output_plan,
                Some(super::super::output_capacity::ExecutionOutputPlanState::Poisoned)
            ) && matches!(self.fastpq_source_inventory, Some(Err(_))),
            "quantity rejection requires the original failed source owner"
        );
        self.fields
            .as_mut()
            .expect("original source failure owner")
            .fastpq_quantity_candidate
            .poison(QuantityCaptureIssue::UnsupportedOwner);
    }

    pub(super) fn observe_quantity_source_census(&mut self) {
        let result = match &self.fastpq_quantity_candidate.source_census {
            QuantitySourceCensusState::Preparing => Err(QuantityCaptureIssue::InterruptedScope),
            QuantitySourceCensusState::Sealed(census) => census.verify_current(self),
            QuantitySourceCensusState::Unsealed | QuantitySourceCensusState::Failed => Ok(()),
        };
        if let Err(issue) = result {
            self.fields
                .as_mut()
                .expect("original quantity observation owner")
                .fastpq_quantity_candidate
                .poison(issue);
        }
    }
}

/// Differential checks against the complete tape writer and ordinary replay.
#[cfg(test)]
mod replay_tests {
    use super::super::tests::with_sealed_quantity_source_census;
    use super::*;
    use crate::state::fastpq_source_inventory::native_capture_fixture::{
        seal_native_source, with_native_capture_source,
    };
    use iroha_data_model::fastpq::{FastpqSourceExecutionKindV1, FastpqSourceRouteV1};
    use norito::core as codec;

    /// Only the original dense slice can consume the prior encoding. Check
    /// both paths with the same paid tape, exact backing and nested codec.
    #[test]
    fn dense_replay_matches_detached_slice_and_nested_replay() {
        with_native_capture_source(true, |_, mut block, _recording, mut proposal, _| {
            let before = EQUAL_CHAINS.get();
            seal_native_source(&mut block, &mut proposal).unwrap();
            assert_eq!(EQUAL_CHAINS.get(), before + 1);
            let archive = &block.fastpq_quantity_candidate;
            let QuantitySourceCensusState::Sealed(census) = &archive.source_census else {
                panic!("missing census")
            };
            let source = census.inventory.source();
            let inputs = census.inventory.entries();
            let copy = inputs.to_vec();
            assert!(archive.commitments.encoded_all_contexts(source, inputs));
            assert!(!archive.commitments.encoded_all_contexts(source, &copy));
            let mut foreign = source;
            foreign.height += 1;
            assert!(!archive.commitments.encoded_all_contexts(foreign, inputs));
            let short = AllocationBudget::new(0);
            let visits = TAPE_MEASUREMENTS.get();
            assert!(matches!(
                QuantitySourceCensus::prepare(&block, &short),
                Err(QuantityCaptureIssue::Admission(_))
            ));
            assert_eq!(TAPE_MEASUREMENTS.get(), visits);
            assert_eq!(short.reserved_bytes(), 0);
            let budget = AllocationBudget::new(size_of::<QuantitySourceEntrySeal>());
            let replay = |rows: &[FastpqSourceExecutionEntryV1]| {
                let mut out = ChargedBuffer::new(rows.len(), &budget).unwrap();
                let totals = seal_entries(archive, source, rows, &mut out, None).unwrap();
                assert_eq!(out.as_slice(), census.entries());
                totals
            };
            let expected = replay(&copy);
            {
                let _depth = codec::EncodeValueDepthGuard::enter().unwrap();
                assert_eq!(replay(inputs), expected);
            }
            assert_eq!(EQUAL_CHAINS.get(), before + 1);
            assert_eq!(replay(inputs), expected);
            assert_eq!(EQUAL_CHAINS.get(), before + 2);
            assert_eq!(budget.reserved_bytes(), 0);
        });
    }

    /// Even an explicit selection of the default layout requires caller-side
    /// replay. Count real tape visits so an identical worker result cannot pass.
    #[test]
    fn explicit_layout_keeps_parallel_size_census_on_caller() {
        with_sealed_quantity_source_census(|block, _, _, _| {
            let archive = &block.fastpq_quantity_candidate;
            let QuantitySourceCensusState::Sealed(census) = &archive.source_census else {
                panic!("missing census")
            };
            let context = *census.entries()[0].commitment.context();
            let mut inputs: Vec<_> = (0_u32..257)
                .map(|index| FastpqSourceExecutionEntryV1 {
                    entry_hash: Hash::new(index.to_le_bytes()),
                    ..context.entry
                })
                .collect();
            inputs[129] = context.entry;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .build()
                .unwrap();
            let budget =
                AllocationBudget::new(2 * inputs.len() * size_of::<QuantitySourceEntrySeal>());
            let run = |workers| {
                let before = TAPE_MEASUREMENTS.get();
                let mut out = ChargedBuffer::new(inputs.len(), &budget).unwrap();
                let totals =
                    seal_entries(archive, context.source, &inputs, &mut out, workers).unwrap();
                (TAPE_MEASUREMENTS.get() - before, totals, out)
            };
            assert_eq!(run(Some(&pool)).0, 1);
            for layout in [codec::WireLayout::Compact, codec::WireLayout::Dense] {
                let _layout = codec::WireLayoutGuard::enter(layout);
                assert!(codec::unmetered_encode_root());
                let (_, expected, serial) = run(None);
                let (visits, actual, guarded) = run(Some(&pool));
                assert_eq!(visits, inputs.len());
                assert_eq!(actual, expected);
                assert_eq!(guarded.as_slice(), serial.as_slice());
            }
            assert_eq!(budget.reserved_bytes(), 0);
        });
    }

    /// A changed effect keeps its context, ordinal, count and encoded size.
    /// The mandatory journal still seals, but the optional tape must fail.
    #[test]
    fn a_dense_manifest_cannot_certify_a_changed_tape() {
        use crate::state::{StateReadOnly, output_capacity::ExecutionOutputSealMetadata};
        use iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1;

        with_native_capture_source(true, |_, mut block, _recording, mut proposal, _| {
            let budget = block.pipeline_ivm_prepared_cache.execution_budget().clone();
            let altered = Hash::new(b"different tape authorization");
            let before = EQUAL_CHAINS.get();
            let mut changed = 0;
            block.fastpq_quantity_candidate.entries.for_each_mut(|row| {
                let mut effects = row.effects.clone();
                assert_ne!(effects[0].authorization_context, altered);
                effects[0].authorization_context = altered;
                let tape = QuantityTape::prepare(
                    row.context,
                    &effects,
                    &[],
                    altered,
                    altered,
                    effects.len(),
                    &budget,
                )
                .unwrap();
                assert_eq!(
                    measured_replay(tape.wire()).unwrap().0,
                    row.measurement.full.statement_bytes
                );
                row.tape = tape;
                changed += 1;
            });
            assert_eq!(changed, 1);
            block
                .seal_execution_outputs(&mut proposal, |state, source, _| {
                    Ok::<_, String>(ExecutionOutputSealMetadata {
                        sccp_finality_header: SccpFinalityHeaderV1::inactive(
                            *state.network_id().as_bytes(),
                            source.header().height().get(),
                            source.header().creation_time_ms,
                        )
                        .unwrap(),
                        committed_fragment_count: u64::try_from(state.committed_fragment_count())
                            .unwrap(),
                    })
                })
                .unwrap();
            let archive = &block.fastpq_quantity_candidate;
            let inventory = block
                .fastpq_source_inventory
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            assert!(
                archive
                    .commitments
                    .encoded_all_contexts(inventory.source(), inventory.entries())
            );
            assert_eq!(archive.issue, Some(QuantityCaptureIssue::InvalidFacts));
            assert_eq!(EQUAL_CHAINS.get(), before);
        });
    }

    /// Cover a paid transfer, all other effect tags and a long compact sequence.
    #[test]
    fn measured_replay_matches_full_frames_and_ordered_commitments() {
        with_sealed_quantity_source_census(|block, _, _, _| {
            let archive = &block.fastpq_quantity_candidate;
            let QuantitySourceCensusState::Sealed(census) = &archive.source_census else {
                panic!("original census retained")
            };
            let context = *census.entries()[0].commitment.context();
            let original = archive.entries[&context.entry.entry_hash].wire();
            let (transfer, values) = original
                .effects
                .iter()
                .find_map(|effect| match &effect.kind {
                    FastpqExecutionEffectKindV1::Transfer(values) => Some((effect, values)),
                    _ => None,
                })
                .expect("signed transfer");
            let change = FastpqExecutionSupplyChangeV1 {
                balance: values.source.clone(),
                amount: Quantity::from(1_u32),
                balance_before: Quantity::from(128_u32),
                balance_after: Quantity::from(127_u32),
                supply_before: Quantity::from(u64::MAX),
                supply_after: Quantity::from(u64::MAX - 1),
            };
            let kinds = [
                transfer.kind.clone(),
                FastpqExecutionEffectKindV1::Burn(change.clone()),
                FastpqExecutionEffectKindV1::Mint(change),
                FastpqExecutionEffectKindV1::Retire(values.source.asset.clone()),
            ];
            for route in [context.entry.route, FastpqSourceRouteV1::Unrouted] {
                let mut wire = FastpqExecutionEffectsV1 {
                    context,
                    effects: Vec::new(),
                };
                wire.context.entry.route = route;
                if route == FastpqSourceRouteV1::Unrouted {
                    wire.context.entry.execution_kind =
                        FastpqSourceExecutionKindV1::ProtocolPurpose;
                }
                for count in [0, 1, 2, 4, 64, 129] {
                    for index in wire.effects.len()..count {
                        wire.effects.push(FastpqExecutionEffectV1 {
                            ordinal: u32::try_from(index).unwrap(),
                            kind: kinds[index % kinds.len()].clone(),
                            ..transfer.clone()
                        });
                    }
                    let full = norito::encode_canonical(&wire).unwrap();
                    let expected = FastpqExecutionEffectCommitmentV1::try_from(&wire).unwrap();
                    let (bytes, replay) = measured_replay(&wire).unwrap();
                    assert_eq!(bytes, u64::try_from(full.len()).unwrap());
                    assert_eq!(replay, expected);
                    assert_eq!(replay.digest().unwrap(), expected.digest().unwrap());
                }
                wire.effects[128].ordinal = 127;
                assert!(measured_replay(&wire).is_none());
                assert!(FastpqExecutionEffectCommitmentV1::try_from(&wire).is_err());
            }
        });
    }

    /// A scoped traversal must still see the original visits and refusals.
    #[test]
    fn census_replays_in_scope_and_preserves_codec_refusal() {
        with_sealed_quantity_source_census(|block, _, _, _| {
            let archive = &block.fastpq_quantity_candidate;
            let QuantitySourceCensusState::Sealed(census) = &archive.source_census else {
                panic!("original census retained")
            };
            let context = *census.entries()[0].commitment.context();
            let wire = archive.entries[&context.entry.entry_hash].wire();
            let run = || entry_seal(archive, context.source, context.entry, false);
            let expected = run().unwrap();
            assert_eq!(expected.0, census.entries()[0]);
            let check = || {
                assert!(measured_replay(wire).is_none());
                assert_eq!(run().unwrap(), expected);
            };
            {
                let _depth = codec::EncodeValueDepthGuard::enter().unwrap();
                check();
            }
            {
                let _layout = codec::DecodeFlagsGuard::enter(codec::WireLayout::Dense.code());
                check();
            }
            codec::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), check);
            let limits = codec::EncodeWorkLimits {
                max_frame_bytes: 1 << 20,
                max_byte_visits: usize::MAX,
                max_operations: 0,
                max_depth: 256,
            };
            let result = codec::with_bounded_encode_work(limits, || {
                assert!(measured_replay(wire).is_none());
                assert_eq!(run(), Err(QuantityCaptureIssue::InvalidFacts));
                Ok(())
            });
            assert!(matches!(
                result,
                Err(codec::BoundedEncodeWorkError::Refused(
                    codec::EncodeWorkRefusal::Operations
                ))
            ));
            assert_eq!(run().unwrap(), expected);
        });
    }
}
