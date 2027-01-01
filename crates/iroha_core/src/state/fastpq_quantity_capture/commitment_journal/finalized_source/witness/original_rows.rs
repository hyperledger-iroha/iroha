//! The only pairing of immutable statement leaves and original frozen tapes.
//! Both sides are checked against the same journal under one State borrow.
//! There is no constructor from handles, hash keys or caller-supplied digests.

use super::*;

/// A verified projection and the exact State cut it was verified against.
pub(super) struct CheckedSource<'a, 'state> {
    /// Keeps the journal, census and inventory fixed through witness assembly.
    block: &'a StateBlock<'state>,
    /// Every leaf, including its digest, was compared with this cut's journal.
    source: &'a ChargedShared<FinalizedQuantitySource>,
}

impl<'a, 'state> CheckedSource<'a, 'state> {
    /// Keep the original source check before any witness or D7 allocation.
    pub(super) fn begin(block: &'a StateBlock<'state>) -> SourceResult<Self> {
        let source = block
            .fastpq_quantity_candidate
            .commitments
            .sealed
            .as_ref()
            .ok_or_else(|| {
                owner("ordinary capture requires the completed original quantity source")
            })?;
        source.verify_current(block)?;
        Ok(Self { block, source })
    }

    /// Borrow the original while preparing the wire.
    pub(super) fn source(&self) -> &'a ChargedShared<FinalizedQuantitySource> {
        self.source
    }

    /// At the original archive admission point, recheck the census against
    /// this same journal. An optional refusal stays attached to its source.
    pub(super) fn finish(self) -> OriginalRows {
        let block = self.block;
        let archive = match &block.fastpq_quantity_candidate.source_census {
            QuantitySourceCensusState::Sealed(census) => census.retained_archive_for_work(block),
            _ => Err(block
                .fastpq_quantity_candidate
                .issue
                .clone()
                .unwrap_or(QuantityCaptureIssue::InvalidFacts)),
        };
        OriginalRows {
            source: self.source.clone(),
            archive,
            #[cfg(test)]
            skipped: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            corrupt_replay: false,
        }
    }
}

/// Existing charged owners, kept inseparable for the lifetime of the witness.
/// The census replayed each original tape before freezing the unique-key map.
/// It checked its digest against the journal and retained the journal inputs.
/// At capture both that seal and the leaf were checked against the same live
/// row. Neither charged owner exposes mutation after this join.
pub(super) struct OriginalRows {
    /// The complete source and its verified leaf digests.
    source: ChargedShared<FinalizedQuantitySource>,
    /// Exactly the replayed map or its original refusal.
    archive:
        Result<ChargedShared<FrozenQuantityArchive<QuantityArchivedEntry>>, QuantityCaptureIssue>,
    /// Successful skips across this witness's workers, isolated from other witnesses.
    #[cfg(test)]
    skipped: std::sync::atomic::AtomicUsize,
    /// Change one byte only after an ordinary fallback computed its digest.
    #[cfg(test)]
    corrupt_replay: bool,
}

impl OriginalRows {
    /// Read the exact mandatory projection, even on optional capture failure.
    pub(super) fn source(&self) -> &ChargedShared<FinalizedQuantitySource> {
        &self.source
    }

    /// Report availability without cloning an allocation refusal.
    pub(super) fn has_archive(&self) -> bool {
        self.archive.is_ok()
    }

    /// Borrow the original frozen backing or propagate its exact failure.
    pub(super) fn archive(
        &self,
    ) -> Result<&ChargedShared<FrozenQuantityArchive<QuantityArchivedEntry>>, QuantityCaptureIssue>
    {
        self.archive.as_ref().map_err(Clone::clone)
    }

    /// Read only after the verification workers have joined.
    #[cfg(test)]
    pub(super) fn skipped(&self) -> usize {
        self.skipped.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Test loss of the optional owner without admitting a substitute.
    #[cfg(test)]
    pub(super) fn withhold(&mut self, issue: QuantityCaptureIssue) {
        self.archive = Err(issue);
    }

    /// Check the actual selected row and original custody on every access.
    /// Only the already-proven digest equality can be reused.
    pub(super) fn checked_entry(
        &self,
        statement_index: usize,
    ) -> Result<CapturedQuantityEntry<'_>, QuantityCaptureIssue> {
        let archive = self.archive()?;
        let source = self.source();
        let leaf = source
            .leaves
            .as_slice()
            .get(statement_index)
            .ok_or(QuantityCaptureIssue::InvalidFacts)?;
        if !archive.belongs_to(&source.pool) {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        let index = archive
            .rows()
            .binary_search_by_key(&leaf.entry_hash, |(hash, _)| *hash)
            .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
        let row = &archive.rows()[index].1;
        let effects = row.wire();
        let entry = source
            .inventory
            .entries()
            .get(
                usize::try_from(leaf.entry_index)
                    .map_err(|_| QuantityCaptureIssue::InvalidFacts)?,
            )
            .ok_or(QuantityCaptureIssue::InvalidFacts)?;
        if effects.context
            != (FastpqExecutionEffectContextV1 {
                source: leaf.source,
                entry: *entry,
            })
            || usize::try_from(leaf.effect_count).ok() != Some(effects.effects.len())
        {
            return Err(QuantityCaptureIssue::InvalidFacts);
        }
        #[cfg(test)]
        work_counts::tape();
        if reusable(row) {
            #[cfg(test)]
            self.skipped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        } else {
            let digest = iroha_data_model::fastpq::execution_effects_digest_v1(effects)
                .map_err(|_| QuantityCaptureIssue::InvalidFacts)?;
            let digest: [u8; 32] = digest.into();
            #[cfg(test)]
            let digest = {
                let mut bytes = digest;
                if self.corrupt_replay {
                    bytes[0] ^= 1;
                }
                bytes
            };
            if digest != leaf.effects_digest {
                return Err(QuantityCaptureIssue::InvalidFacts);
            }
        }
        Ok(CapturedQuantityEntry {
            effects,
            leaf,
            pool: &source.pool,
        })
    }
}

/// Restrict reuse to small, allocation-free payment frames. In a codec scope,
/// with a smaller archive cap, or for a general tape, run the original digest
/// so all depth, work, byte and error behavior belongs to the current caller.
fn reusable(row: &QuantityArchivedEntry) -> bool {
    use FastpqExecutionEffectKindV1::{Burn, Transfer};
    use norito::core as codec;

    if !codec::unmetered_encode_root()
        || codec::effective_decode_flags().is_some()
        || codec::prepaid_validation_active()
        || codec::default_encode_flags() != codec::header_flags::COMPACT_LEN
        || row.measurement.full.statement_bytes > 1024
        || codec::max_archive_len() < 1024
    {
        return false;
    }
    let [first, rest @ ..] = row.effects.as_slice() else {
        return false;
    };
    let Transfer(t) = &first.kind else {
        return false;
    };
    let inline = |values: [&Quantity; 5]| {
        values
            .into_iter()
            .all(|q| q.mantissa().try_to_u64().is_some())
    };
    inline([
        &t.amount,
        &t.source_before,
        &t.source_after,
        &t.destination_before,
        &t.destination_after,
    ]) && match rest {
        [] => true,
        [fee] => {
            matches!(&fee.kind, Burn(b) if inline([&b.amount, &b.balance_before, &b.balance_after, &b.supply_before, &b.supply_after]))
        }
        _ => false,
    }
}

/// A real output cut contains a transfer, an empty call and a rejected burn.
/// Only the transfer has a leaf. Losing the optional owner cannot be repaired
/// from the mandatory source, even with a valid index and unchanged digest.
#[test]
fn frozen_row_reuses_only_the_checked_pair_and_preserves_refusals() {
    use crate::state::fastpq_quantity_capture::tests::with_sealed_quantity_source_census;
    use iroha_data_model::fastpq::execution_effects_digest_v1;
    use norito::core as codec;

    with_sealed_quantity_source_census(|block, _, _, _| {
        let checked = CheckedSource::begin(block).unwrap();
        let source = checked.source();
        let reserved = source.pool.reserved_bytes();
        let mut rows = checked.finish();
        assert!(ChargedShared::ptr_eq(source, rows.source()));
        assert_eq!(source.inventory.entries().len(), 3);
        assert_eq!(source.leaves.as_slice().len(), 1);
        let QuantitySourceCensusState::Sealed(census) =
            &block.fastpq_quantity_candidate.source_census
        else {
            unreachable!()
        };
        assert!(ChargedShared::ptr_eq(
            rows.archive().unwrap(),
            &census.retained_archive()
        ));
        let before = rows.skipped();
        let original = rows.checked_entry(0).unwrap();
        assert_eq!(rows.skipped(), before + 1);
        assert_eq!(
            <[u8; 32]>::from(execution_effects_digest_v1(original.effects()).unwrap()),
            original.leaf().effects_digest
        );
        assert!(matches!(
            rows.checked_entry(1),
            Err(QuantityCaptureIssue::InvalidFacts)
        ));
        // A skipped computation cannot encounter this fault. Under each guard,
        // the very same original must pass normally and reject a changed digest.
        let mut faulty = CheckedSource::begin(block).unwrap().finish();
        faulty.corrupt_replay = true;
        assert!(faulty.checked_entry(0).is_ok());
        let check_replay = || {
            let replay = rows.checked_entry(0).unwrap();
            assert!(std::ptr::eq(replay.effects(), original.effects()));
            assert!(std::ptr::eq(replay.leaf(), original.leaf()));
            assert_eq!(rows.skipped(), before + 1);
            assert!(matches!(
                faulty.checked_entry(0),
                Err(QuantityCaptureIssue::InvalidFacts)
            ));
        };
        {
            let _nested = codec::EncodeValueDepthGuard::enter().unwrap();
            check_replay();
        }
        for layout in [codec::WireLayout::Compact, codec::WireLayout::Dense] {
            let _layout = codec::WireLayoutGuard::enter(layout);
            check_replay();
        }
        drop(faulty);
        let limits = codec::EncodeWorkLimits {
            max_operations: 0,
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_depth: 256,
        };
        let refusal = codec::with_bounded_encode_work(limits, || {
            assert!(matches!(
                rows.checked_entry(0),
                Err(QuantityCaptureIssue::InvalidFacts)
            ));
            Ok(())
        });
        assert!(matches!(
            refusal,
            Err(codec::BoundedEncodeWorkError::Refused(
                codec::EncodeWorkRefusal::Operations
            ))
        ));
        assert_eq!(rows.skipped(), before + 1);
        assert_eq!(source.pool.reserved_bytes(), reserved);
        assert!(ChargedShared::ptr_eq(source, rows.source()));
        assert!(ChargedShared::ptr_eq(
            rows.archive().unwrap(),
            &census.retained_archive()
        ));
        assert!(std::ptr::eq(original.leaf(), &source.leaves.as_slice()[0]));
        assert_eq!(
            <[u8; 32]>::from(execution_effects_digest_v1(original.effects()).unwrap()),
            original.leaf().effects_digest
        );
        rows.withhold(QuantityCaptureIssue::Capacity);
        for index in [0, 1] {
            assert!(matches!(
                rows.checked_entry(index),
                Err(QuantityCaptureIssue::Capacity)
            ));
        }
        assert_eq!(rows.skipped(), before + 1);
        assert_eq!(source.pool.reserved_bytes(), reserved);
    });
}

/// The actual compact two-effect shape must take the same branch as the
/// single-transfer fixture. Larger magnitudes and codec scopes must miss.
#[test]
fn paid_transfer_and_burn_fit_the_unmetered_reuse_guard() {
    use crate::state::fastpq_quantity_capture::ordered::tests::pair;

    let mut wire = pair();
    for wide in [false, true] {
        if wide {
            let FastpqExecutionEffectKindV1::Burn(fee) = &mut wire.effects[1].kind else {
                unreachable!()
            };
            fee.supply_before = u128::MAX.into();
        }
        let pool = AllocationBudget::new(64 * 1024);
        let tape = QuantityTape::prepare_inputs(
            wire.context,
            &wire.effects,
            std::iter::empty(),
            wire.effects[0].authority_digest,
            wire.effects[0].authorization_context,
            2,
            &pool,
        )
        .unwrap();
        let mut measurement = QuantityEntryMeasurement::default();
        measurement.full.statement_bytes =
            u64::try_from(norito::canonical_frame_len(tape.wire()).unwrap()).unwrap();
        let row = QuantityArchivedEntry { tape, measurement };
        assert_eq!(reusable(&row), !wide);
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            assert!(!reusable(&row));
        });
        drop(row);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
