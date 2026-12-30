//! Reservation lifecycle and accounting regressions without transcript construction.

use super::*;

fn context() -> ReservationContext {
    ReservationContext {
        height: 7,
        policy_digest: [3; 32],
        scope_tag: 2,
    }
}

fn generous() -> SourceUsage {
    SourceUsage {
        executed_entries: 20,
        transcripts: 100,
        deltas: 1000,
        input_transcript_bytes: 10000,
        max_statement_bytes: 1000,
        total_statement_bytes: 10000,
    }
}

fn ledger() -> ReservationLedger {
    ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic: generous(),
            block: generous(),
        },
    )
    .unwrap()
}

fn occurrence(deltas: u64, input: u64, statement: u64) -> OccurrenceUsage {
    OccurrenceUsage::new(deltas, input, statement).unwrap()
}

fn invariant(error: ReservationError, expected: ReservationInvariant) {
    assert_eq!(error, ReservationError::Invariant(expected));
}

pub(super) fn assert_consistent(tx: &ReservationTransaction<'_>) {
    let mut block = SourceUsage::ZERO;
    let mut maxima = BTreeMap::new();
    let mut sum = [0_u128; 3];
    for owner in tx.ledger.owners.values() {
        let mut local = SourceUsage {
            executed_entries: 1,
            ..SourceUsage::ZERO
        };
        let mut local_sums = [0_u128; 3];
        let mut local_maxima = BTreeMap::new();
        for index in 0..owner.slots.len() {
            let slot = owner
                .slots
                .get(u64::try_from(index).unwrap())
                .expect("live slot IDs form a dense prefix");
            local.transcripts += slot.usage.transcripts;
            local.deltas += slot.usage.deltas;
            local_sums[0] += u128::from(slot.usage.input_bytes);
            local_sums[1] += u128::from(slot.usage.statement_bytes);
            local.max_statement_bytes = local.max_statement_bytes.max(slot.usage.statement_bytes);
            *local_maxima
                .entry(slot.usage.statement_bytes)
                .or_insert(0_u64) += 1;
        }
        local.input_transcript_bytes = local_sums[0].try_into().unwrap();
        local.total_statement_bytes = local_sums[1].try_into().unwrap();
        assert_eq!(owner.usage, local);
        match &owner.slots {
            OwnerSlots::Empty => assert!(local_maxima.is_empty()),
            OwnerSlots::One(slot) => {
                assert_eq!(
                    local_maxima,
                    BTreeMap::from([(slot.usage.statement_bytes, 1)])
                );
            }
            OwnerSlots::Many { slots, maxima } => {
                assert!(slots.len() >= 2);
                assert_eq!(maxima, &local_maxima);
            }
        }
        block.executed_entries += 1;
        block.transcripts += local.transcripts;
        sum[0] += u128::from(local.deltas);
        sum[1] += u128::from(local.input_transcript_bytes);
        sum[2] += u128::from(local.total_statement_bytes);
        block.max_statement_bytes = block.max_statement_bytes.max(local.max_statement_bytes);
        *maxima.entry(local.max_statement_bytes).or_insert(0_u64) += 1;
    }
    block.deltas = sum[0].try_into().unwrap();
    block.input_transcript_bytes = sum[1].try_into().unwrap();
    block.total_statement_bytes = sum[2].try_into().unwrap();
    assert_eq!(tx.usage(), block);
    assert_eq!(tx.ledger.maxima, maxima);
}

#[test]
fn singleton_promotion_and_rollback_preserve_slot_identity_and_duplicate_maxima() {
    let mut ledger = ledger();
    let mut tx = ledger.transaction(context()).unwrap();
    let owner = tx.open_owner().unwrap();
    let empty = tx.checkpoint();
    let first = tx.reserve(&owner, occurrence(1, 2, 40)).unwrap();
    assert_eq!(first.id, 0);
    let singleton = tx.checkpoint();
    let usage = tx.usage();
    let generation = tx.ledger.next_generation;
    assert!(matches!(
        tx.reserve(&owner, occurrence(1, 2, 1001)),
        Err(ReservationError::Intrinsic { .. })
    ));
    assert_eq!(tx.usage(), usage);
    assert_eq!(tx.ledger.next_generation, generation);
    assert!(matches!(
        tx.validate_owner(&owner).unwrap().slots,
        OwnerSlots::One(_)
    ));
    assert_consistent(&tx);

    let second = tx.reserve(&owner, occurrence(2, 4, 40)).unwrap();
    let changed = tx.replace(&owner, &first, occurrence(1, 1, 8)).unwrap();
    assert_eq!(tx.usage().max_statement_bytes, 40);
    assert!(matches!(
        tx.validate_owner(&owner).unwrap().slots,
        OwnerSlots::Many { .. }
    ));
    assert_consistent(&tx);

    assert_eq!(tx.rollback(&singleton).unwrap(), usage);
    assert!(matches!(
        tx.validate_owner(&owner).unwrap().slots,
        OwnerSlots::One(_)
    ));
    assert!(tx.validate_slot(&owner, &first).is_ok());
    assert!(tx.validate_slot(&owner, &changed).is_err());
    let reused = tx.reserve(&owner, occurrence(2, 4, 50)).unwrap();
    assert_eq!(second.id, reused.id);
    assert_ne!(second.generation, reused.generation);
    invariant(
        tx.replace(&owner, &second, occurrence(1, 1, 3))
            .unwrap_err(),
        ReservationInvariant::StaleSlot,
    );
    assert_consistent(&tx);
    tx.rollback(&empty).unwrap();
    assert!(matches!(
        tx.validate_owner(&owner).unwrap().slots,
        OwnerSlots::Empty
    ));
    let new_first = tx.reserve(&owner, occurrence(1, 2, 40)).unwrap();
    assert_eq!(new_first.id, first.id);
    assert_ne!(new_first.generation, first.generation);
    assert!(tx.validate_slot(&owner, &first).is_err());
    assert_consistent(&tx);
}

#[cfg(target_pointer_width = "64")]
#[test]
fn inline_slots_fit_the_previous_owner_storage() {
    let original = size_of::<u64>() // next slot
        + size_of::<BTreeMap<u64, SlotState>>()
        + size_of::<BTreeMap<u64, u64>>();
    assert!(size_of::<OwnerSlots>() <= original);
}

#[test]
fn whole_prefix_replacement_grows_and_shrinks_without_counting_another_transcript() {
    let mut ledger = ledger();
    let mut tx = ledger.transaction(context()).unwrap();
    let owner = tx.open_owner().unwrap();
    let first = tx.reserve(&owner, occurrence(1, 10, 12)).unwrap();
    let grown = tx.replace(&owner, &first, occurrence(3, 35, 40)).unwrap();
    assert_eq!(
        tx.owner_usage(&owner).unwrap(),
        SourceUsage {
            executed_entries: 1,
            transcripts: 1,
            deltas: 3,
            input_transcript_bytes: 35,
            max_statement_bytes: 40,
            total_statement_bytes: 40,
        }
    );
    invariant(
        tx.replace(&owner, &first, occurrence(1, 2, 3)).unwrap_err(),
        ReservationInvariant::StaleSlot,
    );
    tx.replace(&owner, &grown, occurrence(2, 15, 10)).unwrap();
    assert_eq!(
        tx.usage(),
        SourceUsage {
            executed_entries: 1,
            transcripts: 1,
            deltas: 2,
            input_transcript_bytes: 15,
            max_statement_bytes: 10,
            total_statement_bytes: 10,
        }
    );
    assert_consistent(&tx);
    let committed = tx.commit();
    assert_eq!(ledger.usage(), committed);
}

#[test]
fn duplicate_owner_maxima_and_block_maxima_remain_exact_on_decreases() {
    let mut limits = generous();
    limits.max_statement_bytes = 30;
    let mut ledger = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic: limits,
            block: limits,
        },
    )
    .unwrap();
    let mut tx = ledger.transaction(context()).unwrap();
    let a = tx.open_owner().unwrap();
    let b = tx.open_owner().unwrap();
    let a0 = tx.reserve(&a, occurrence(1, 1, 30)).unwrap();
    let a1 = tx.reserve(&a, occurrence(1, 1, 30)).unwrap();
    let b0 = tx.reserve(&b, occurrence(1, 1, 25)).unwrap();
    tx.replace(&a, &a0, occurrence(1, 1, 10)).unwrap();
    assert_eq!(tx.usage().max_statement_bytes, 30);
    tx.replace(&a, &a1, occurrence(1, 1, 20)).unwrap();
    assert_eq!(tx.owner_usage(&a).unwrap().max_statement_bytes, 20);
    assert_eq!(tx.usage().max_statement_bytes, 25);
    tx.replace(&b, &b0, occurrence(1, 1, 5)).unwrap();
    assert_eq!(tx.usage().max_statement_bytes, 20);
    assert_eq!(tx.usage().total_statement_bytes, 35);
    assert_consistent(&tx);
}

#[test]
fn failed_capacity_replacement_is_atomic_and_excludes_the_whole_old_owner() {
    let mut limits = generous();
    limits.deltas = 5;
    let mut ledger = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic: limits,
            block: limits,
        },
    )
    .unwrap();
    let mut tx = ledger.transaction(context()).unwrap();
    let a = tx.open_owner().unwrap();
    let b = tx.open_owner().unwrap();
    let slot = tx.reserve(&a, occurrence(2, 4, 6)).unwrap();
    tx.reserve(&b, occurrence(2, 4, 6)).unwrap();
    let before = (tx.usage(), tx.journal.len(), tx.ledger.next_generation);
    assert_eq!(
        tx.replace(&a, &slot, occurrence(4, 8, 12)).unwrap_err(),
        ReservationError::RemainingBlock {
            dimension: SourceDimension::Deltas,
            required: 4,
            available: 3,
        }
    );
    assert_eq!(
        (tx.usage(), tx.journal.len(), tx.ledger.next_generation),
        before
    );
    tx.replace(&a, &slot, occurrence(3, 6, 9)).unwrap();
    assert_eq!(tx.usage().deltas, 5);
    assert_consistent(&tx);
}

#[test]
fn intrinsic_classification_uses_every_owner_occurrence_before_block_capacity() {
    let mut intrinsic = generous();
    intrinsic.deltas = 5;
    let mut block = generous();
    block.deltas = 6;
    let mut ledger =
        ReservationLedger::new(context(), ReservationPolicy { intrinsic, block }).unwrap();
    let mut tx = ledger.transaction(context()).unwrap();
    let a = tx.open_owner().unwrap();
    let b = tx.open_owner().unwrap();
    let a0 = tx.reserve(&a, occurrence(2, 2, 2)).unwrap();
    tx.reserve(&a, occurrence(2, 2, 2)).unwrap();
    tx.reserve(&b, occurrence(2, 2, 2)).unwrap();
    assert_eq!(
        tx.replace(&a, &a0, occurrence(4, 4, 4)).unwrap_err(),
        ReservationError::Intrinsic {
            dimension: SourceDimension::Deltas,
            actual: 6,
            maximum: 5,
        }
    );
    assert_eq!(tx.usage().deltas, 6);
    assert_consistent(&tx);
}

#[test]
fn committed_logical_owner_survives_fragments_and_aborted_business_scope() {
    let mut ledger = ledger();
    let mut seed = ledger.transaction(context()).unwrap();
    let owner = seed.open_owner().unwrap();
    seed.commit(); // Body-owned E survives ordinary business rejection.
    let mut fragment = ledger.transaction(context()).unwrap();
    let committed_slot = fragment.reserve(&owner, occurrence(2, 3, 4)).unwrap();
    fragment.commit();
    let committed = ledger.usage();
    {
        let mut business = ledger.transaction(context()).unwrap();
        business.reserve(&owner, occurrence(3, 5, 7)).unwrap();
        business
            .replace(&owner, &committed_slot, occurrence(4, 7, 9))
            .unwrap();
        assert_consistent(&business);
    }
    assert_eq!(ledger.usage(), committed);
    let mut fee_fragment = ledger.transaction(context()).unwrap();
    fee_fragment.reserve(&owner, occurrence(1, 2, 3)).unwrap();
    assert_eq!(fee_fragment.usage().executed_entries, 1);
    assert_eq!(fee_fragment.usage().transcripts, 2);
    assert_eq!(fee_fragment.usage().deltas, 3);
    assert_consistent(&fee_fragment);
    fee_fragment.commit();
}

#[test]
fn checkpoint_rollback_restores_old_handles_without_reviving_discarded_generations() {
    let mut ledger = ledger();
    let mut tx = ledger.transaction(context()).unwrap();
    let owner = tx.open_owner().unwrap();
    let old = tx.reserve(&owner, occurrence(1, 2, 10)).unwrap();
    let checkpoint = tx.checkpoint();
    let discarded = tx.replace(&owner, &old, occurrence(2, 4, 20)).unwrap();
    let discarded_extra = tx.reserve(&owner, occurrence(1, 2, 30)).unwrap();
    let future_checkpoint = tx.checkpoint();
    tx.rollback(&(checkpoint)).unwrap();
    let replacement = tx.replace(&owner, &old, occurrence(3, 6, 15)).unwrap();
    assert_ne!(replacement.generation, discarded.generation);
    invariant(
        tx.replace(&owner, &discarded, occurrence(1, 1, 1))
            .unwrap_err(),
        ReservationInvariant::StaleSlot,
    );
    let extra = tx.reserve(&owner, occurrence(1, 2, 5)).unwrap();
    assert_eq!(extra.id, discarded_extra.id);
    assert_ne!(extra.generation, discarded_extra.generation);
    invariant(
        tx.replace(&owner, &discarded_extra, occurrence(1, 1, 1))
            .unwrap_err(),
        ReservationInvariant::StaleSlot,
    );
    invariant(
        tx.rollback(&(future_checkpoint)).unwrap_err(),
        ReservationInvariant::StaleCheckpoint,
    );
    assert_consistent(&tx);
    tx.commit();
}

#[test]
fn paged_owners_restore_exact_generations_across_boundaries() {
    let mut limits = generous();
    limits.executed_entries = (3 * OWNERS_PER_PAGE) as u64;
    let mut ledger = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic: limits,
            block: limits,
        },
    )
    .unwrap();
    let mut tx = ledger.transaction(context()).unwrap();
    let mut stable = Vec::new();
    for _ in 0..OWNERS_PER_PAGE - 1 {
        stable.push(tx.open_owner().unwrap());
    }
    let marker = tx.checkpoint();
    let mut discarded = Vec::new();
    for _ in 0..OWNERS_PER_PAGE + 2 {
        let owner = tx.open_owner().unwrap();
        let slot = tx.reserve(&owner, occurrence(1, 2, 3)).unwrap();
        discarded.push((owner, slot));
    }
    let abandoned = tx.checkpoint();
    assert_eq!(tx.ledger.owners.pages.len(), 3);
    tx.rollback(&marker).unwrap();
    assert_eq!(tx.ledger.owners.pages.len(), 1);
    for (old, slot) in discarded {
        let current = tx.open_owner().unwrap();
        assert_eq!(old.binding.row, current.binding.row);
        assert_ne!(old.binding.generation, current.binding.generation);
        invariant(
            tx.owner_usage(&old).unwrap_err(),
            ReservationInvariant::StaleOwner,
        );
        tx.reserve(&current, occurrence(1, 2, 3)).unwrap();
        invariant(
            tx.replace(&current, &slot, occurrence(1, 2, 3))
                .unwrap_err(),
            ReservationInvariant::ForeignSlotOwner,
        );
    }
    invariant(
        tx.rollback(&abandoned).unwrap_err(),
        ReservationInvariant::StaleCheckpoint,
    );
    for owner in &stable {
        assert_eq!(tx.owner_usage(owner).unwrap().transcripts, 0);
    }
    assert_consistent(&tx);
    tx.commit();
    assert_eq!(ledger.spare.capacity(), 0);
    let usage = ledger.usage();
    let mut tx = ledger.transaction(context()).unwrap();
    tx.reserve(&stable[0], occurrence(1, 2, 4)).unwrap();
    let backing = tx.journal.as_ptr();
    drop(tx);
    assert_eq!(ledger.usage(), usage);
    let tx = ledger.transaction(context()).unwrap();
    assert_eq!(tx.journal.as_ptr(), backing);
    assert!(tx.journal.is_empty());
    assert_consistent(&tx);
    tx.commit();
}

#[test]
fn abort_does_not_reuse_owner_or_slot_generations_even_when_slot_ordinal_restarts() {
    let mut ledger = ledger();
    let mut seed = ledger.transaction(context()).unwrap();
    let stable = seed.open_owner().unwrap();
    seed.commit();
    let (discarded_owner, discarded_owner_slot, discarded_slot) = {
        let mut tx = ledger.transaction(context()).unwrap();
        let owner = tx.open_owner().unwrap();
        let own_slot = tx.reserve(&owner, occurrence(1, 1, 1)).unwrap();
        let slot = tx.reserve(&stable, occurrence(1, 1, 1)).unwrap();
        (owner, own_slot, slot)
    };
    let mut tx = ledger.transaction(context()).unwrap();
    let fresh_owner = tx.open_owner().unwrap();
    assert_ne!(
        fresh_owner.binding.generation,
        discarded_owner.binding.generation
    );
    invariant(
        tx.owner_usage(&discarded_owner).unwrap_err(),
        ReservationInvariant::StaleOwner,
    );
    invariant(
        tx.replace(&fresh_owner, &discarded_owner_slot, occurrence(1, 1, 1))
            .unwrap_err(),
        ReservationInvariant::ForeignSlotOwner,
    );
    let fresh = tx.reserve(&stable, occurrence(1, 1, 1)).unwrap();
    assert_eq!(fresh.id, discarded_slot.id);
    assert_ne!(fresh.generation, discarded_slot.generation);
    invariant(
        tx.replace(&stable, &discarded_slot, occurrence(1, 1, 1))
            .unwrap_err(),
        ReservationInvariant::StaleSlot,
    );
    assert_consistent(&tx);
}

#[test]
fn owner_context_ledger_and_slot_bindings_are_checked_before_accounting() {
    let mut first = ledger();
    let mut tx = first.transaction(context()).unwrap();
    let a = tx.open_owner().unwrap();
    let b = tx.open_owner().unwrap();
    let slot = tx.reserve(&a, occurrence(1, 2, 3)).unwrap();
    invariant(
        tx.replace(&b, &slot, occurrence(1, 1, 1)).unwrap_err(),
        ReservationInvariant::ForeignSlotOwner,
    );
    let mut stale_owner = a.clone();
    stale_owner.binding.generation += 1;
    invariant(
        tx.owner_usage(&stale_owner).unwrap_err(),
        ReservationInvariant::StaleOwner,
    );
    let mut wrong_context = a.clone();
    wrong_context.binding.context.scope_tag += 1;
    invariant(
        tx.owner_usage(&wrong_context).unwrap_err(),
        ReservationInvariant::ContextMismatch,
    );
    let mut stale_slot = slot.clone();
    stale_slot.generation += 1;
    invariant(
        tx.replace(&a, &stale_slot, occurrence(1, 1, 1))
            .unwrap_err(),
        ReservationInvariant::StaleSlot,
    );
    tx.commit();
    let mut second = ledger();
    let mut other = second.transaction(context()).unwrap();
    let foreign_slot_owner = other.open_owner().unwrap();
    invariant(
        other.owner_usage(&a).unwrap_err(),
        ReservationInvariant::ForeignLedger,
    );
    invariant(
        other
            .replace(&foreign_slot_owner, &slot, occurrence(1, 1, 1))
            .unwrap_err(),
        ReservationInvariant::ForeignLedger,
    );
    let before = first.next_generation;
    assert!(matches!(
        first.transaction(ReservationContext {
            height: 8,
            ..context()
        }),
        Err(ReservationError::Invariant(
            ReservationInvariant::ContextMismatch
        ))
    ));
    assert_eq!(first.next_generation, before);
}

#[test]
fn checkpoints_reject_foreign_transactions_ledgers_contexts_and_discarded_branches() {
    let mut ledger = ledger();
    let first = ledger.transaction(context()).unwrap();
    let old_transaction = first.checkpoint();
    first.commit();
    let mut tx = ledger.transaction(context()).unwrap();
    invariant(
        tx.rollback(&(old_transaction)).unwrap_err(),
        ReservationInvariant::ForeignTransaction,
    );
    let mut other_ledger = ReservationLedger::new(context(), tx.ledger.policy).unwrap();
    let other = other_ledger.transaction(context()).unwrap();
    invariant(
        tx.rollback(&(other.checkpoint())).unwrap_err(),
        ReservationInvariant::ForeignLedger,
    );
    let mut wrong_context = tx.checkpoint();
    wrong_context.context.policy_digest[0] ^= 1;
    invariant(
        tx.rollback(&(wrong_context)).unwrap_err(),
        ReservationInvariant::ContextMismatch,
    );
    let root = tx.checkpoint();
    let owner = tx.open_owner().unwrap();
    let inner = tx.checkpoint();
    tx.reserve(&owner, occurrence(1, 1, 1)).unwrap();
    let discarded = tx.checkpoint();
    tx.rollback(&(inner)).unwrap();
    tx.reserve(&owner, occurrence(2, 2, 2)).unwrap(); // Refill the same offset.
    invariant(
        tx.rollback(&(discarded)).unwrap_err(),
        ReservationInvariant::StaleCheckpoint,
    );
    tx.rollback(&(root)).unwrap(); // The retained ancestor remains valid.
    assert_eq!(tx.usage(), SourceUsage::ZERO);
    assert_consistent(&tx);
}

#[test]
fn inclusive_caps_zero_caps_and_nonempty_occurrence_shapes_are_exact() {
    let cap = SourceUsage {
        executed_entries: 1,
        transcripts: 1,
        deltas: 1,
        input_transcript_bytes: 10,
        max_statement_bytes: 20,
        total_statement_bytes: 20,
    };
    let mut ledger = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic: cap,
            block: cap,
        },
    )
    .unwrap();
    let mut tx = ledger.transaction(context()).unwrap();
    let owner = tx.open_owner().unwrap();
    tx.reserve(&owner, occurrence(1, 10, 20)).unwrap();
    assert_eq!(tx.usage(), cap);
    assert_eq!(
        tx.open_owner().unwrap_err(),
        ReservationError::RemainingBlock {
            dimension: SourceDimension::ExecutedEntries,
            required: 1,
            available: 0,
        }
    );
    assert_consistent(&tx);
    let mut empty = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic: SourceUsage::ZERO,
            block: SourceUsage::ZERO,
        },
    )
    .unwrap();
    let mut empty_tx = empty.transaction(context()).unwrap();
    assert_eq!(
        empty_tx.open_owner().unwrap_err(),
        ReservationError::Intrinsic {
            dimension: SourceDimension::ExecutedEntries,
            actual: 1,
            maximum: 0,
        }
    );
    for values in [(0, 1, 1), (1, 0, 1), (1, 1, 0)] {
        invariant(
            OccurrenceUsage::new(values.0, values.1, values.2).unwrap_err(),
            ReservationInvariant::EmptyOccurrence,
        );
    }
}

#[test]
fn fixed_width_overflow_and_underflow_are_invariants_in_dimension_order() {
    for dimension in DIMENSIONS {
        if dimension == SourceDimension::IndividualStatementBytes {
            continue;
        }
        let mut maximum = SourceUsage::ZERO;
        maximum.set(dimension, u64::MAX);
        let mut one = SourceUsage::ZERO;
        one.set(dimension, 1);
        invariant(
            maximum.replaced(SourceUsage::ZERO, one, 0).unwrap_err(),
            ReservationInvariant::UsageOverflow { dimension },
        );
        invariant(
            SourceUsage::ZERO
                .replaced(one, SourceUsage::ZERO, 0)
                .unwrap_err(),
            ReservationInvariant::UsageUnderflow { dimension },
        );
    }
    let all = SourceUsage {
        executed_entries: u64::MAX,
        transcripts: u64::MAX,
        deltas: u64::MAX,
        input_transcript_bytes: u64::MAX,
        max_statement_bytes: u64::MAX,
        total_statement_bytes: u64::MAX,
    };
    for large in [
        occurrence(u64::MAX, 1, 1),
        occurrence(1, u64::MAX, 1),
        occurrence(1, 1, u64::MAX),
    ] {
        let mut ledger = ReservationLedger::new(
            context(),
            ReservationPolicy {
                intrinsic: all,
                block: all,
            },
        )
        .unwrap();
        let mut tx = ledger.transaction(context()).unwrap();
        let owner = tx.open_owner().unwrap();
        tx.reserve(&owner, large).unwrap();
        let before = tx.usage();
        let dimension = if large.deltas == u64::MAX {
            SourceDimension::Deltas
        } else if large.input_bytes == u64::MAX {
            SourceDimension::InputTranscriptBytes
        } else {
            SourceDimension::TotalStatementBytes
        };
        invariant(
            tx.reserve(&owner, occurrence(1, 1, 1)).unwrap_err(),
            ReservationInvariant::UsageOverflow { dimension },
        );
        assert_eq!(tx.usage(), before);
        assert_consistent(&tx);
    }
}

#[test]
fn inconsistent_intrinsic_profiles_are_rejected_without_invented_defaults() {
    for dimension in DIMENSIONS {
        let block = generous();
        let mut intrinsic = block;
        intrinsic.set(dimension, block.get(dimension) + 1);
        assert!(
            matches!(ReservationLedger::new(context(), ReservationPolicy { intrinsic, block }),
            Err(ReservationError::Invariant(ReservationInvariant::InvalidPolicy { dimension: actual })) if actual == dimension)
        );
    }
}

#[test]
fn exhausted_generations_fail_atomically_and_drop_rollback_needs_no_new_generation() {
    let mut ledger = ledger();
    let mut seed = ledger.transaction(context()).unwrap();
    let owner = seed.open_owner().unwrap();
    let slot = seed.reserve(&owner, occurrence(1, 2, 3)).unwrap();
    seed.commit();
    let committed = ledger.usage();
    {
        let mut tx = ledger.transaction(context()).unwrap();
        let checkpoint = tx.checkpoint();
        tx.reserve(&owner, occurrence(1, 2, 3)).unwrap();
        tx.ledger.next_generation = u64::MAX;
        let before = (tx.usage(), tx.journal.len());
        invariant(
            tx.replace(&owner, &slot, occurrence(2, 4, 6)).unwrap_err(),
            ReservationInvariant::GenerationOverflow,
        );
        assert_eq!((tx.usage(), tx.journal.len()), before);
        assert_eq!(tx.rollback(&(checkpoint)).unwrap(), committed);
        assert_eq!(tx.ledger.next_generation, u64::MAX);
        assert_consistent(&tx);
    }
    assert_eq!(ledger.usage(), committed);
    assert!(matches!(
        ledger.transaction(context()),
        Err(ReservationError::Invariant(
            ReservationInvariant::GenerationOverflow
        ))
    ));
}

#[test]
fn nested_inner_rollback_then_outer_entry_rollback_preserves_prior_shared_transaction_work() {
    let mut ledger = ledger();
    let mut tx = ledger.transaction(context()).unwrap();
    let prior = tx.open_owner().unwrap();
    tx.reserve(&prior, occurrence(1, 2, 3)).unwrap();
    let prior_usage = tx.usage();
    let outer = tx.checkpoint();
    let entry = tx.open_owner().unwrap();
    let original = tx.reserve(&entry, occurrence(1, 2, 30)).unwrap();
    let inner = tx.checkpoint();
    tx.replace(&entry, &original, occurrence(2, 4, 40)).unwrap();
    tx.rollback(&(inner)).unwrap();
    assert_eq!(tx.owner_usage(&entry).unwrap().max_statement_bytes, 30);
    tx.rollback(&(outer)).unwrap();
    assert_eq!(tx.usage(), prior_usage);
    invariant(
        tx.owner_usage(&entry).unwrap_err(),
        ReservationInvariant::StaleOwner,
    );
    assert_consistent(&tx);
    tx.commit();
    assert_eq!(ledger.usage(), prior_usage);
}

#[test]
fn preseeded_entry_keeps_one_e_across_rejected_business_penalty_and_fee_fragments() {
    let mut intrinsic = generous();
    intrinsic.deltas = 3;
    let mut ledger = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic,
            block: generous(),
        },
    )
    .unwrap();
    let mut seed = ledger.transaction(context()).unwrap();
    let owner = seed.open_owner().unwrap();
    seed.commit();
    {
        let mut business = ledger.transaction(context()).unwrap();
        business.reserve(&owner, occurrence(3, 30, 40)).unwrap();
    }
    assert_eq!(
        ledger.usage(),
        SourceUsage {
            executed_entries: 1,
            ..SourceUsage::ZERO
        }
    );
    let mut penalty = ledger.transaction(context()).unwrap();
    penalty.reserve(&owner, occurrence(2, 20, 12)).unwrap();
    penalty.commit();
    let mut fee = ledger.transaction(context()).unwrap();
    assert_eq!(
        fee.reserve(&owner, occurrence(2, 15, 18)).unwrap_err(),
        ReservationError::Intrinsic {
            dimension: SourceDimension::Deltas,
            actual: 4,
            maximum: 3,
        }
    );
    fee.reserve(&owner, occurrence(1, 15, 18)).unwrap();
    assert_eq!(
        fee.owner_usage(&owner).unwrap(),
        SourceUsage {
            executed_entries: 1,
            transcripts: 2,
            deltas: 3,
            input_transcript_bytes: 35,
            max_statement_bytes: 18,
            total_statement_bytes: 30,
        }
    );
    assert_consistent(&fee);
    let final_usage = fee.commit();
    assert_eq!(ledger.usage(), final_usage);
}

#[test]
fn intrinsic_dimensions_reject_in_source_order_before_any_failed_slot_mutation() {
    for dimension in [
        SourceDimension::Transcripts,
        SourceDimension::Deltas,
        SourceDimension::InputTranscriptBytes,
        SourceDimension::IndividualStatementBytes,
        SourceDimension::TotalStatementBytes,
    ] {
        let mut intrinsic = generous();
        intrinsic.set(dimension, 1);
        let mut ledger = ReservationLedger::new(
            context(),
            ReservationPolicy {
                intrinsic,
                block: generous(),
            },
        )
        .unwrap();
        let mut tx = ledger.transaction(context()).unwrap();
        let owner = tx.open_owner().unwrap();
        let old = tx.reserve(&owner, occurrence(1, 1, 1)).unwrap();
        let before = (tx.usage(), tx.journal.len(), tx.ledger.next_generation);
        let result = match dimension {
            SourceDimension::Transcripts | SourceDimension::TotalStatementBytes => {
                tx.reserve(&owner, occurrence(1, 1, 1))
            }
            SourceDimension::Deltas => tx.replace(&owner, &old, occurrence(2, 2, 2)),
            SourceDimension::InputTranscriptBytes => tx.replace(&owner, &old, occurrence(1, 2, 2)),
            SourceDimension::IndividualStatementBytes => {
                tx.replace(&owner, &old, occurrence(1, 1, 2))
            }
            SourceDimension::ExecutedEntries => unreachable!(),
        };
        assert_eq!(
            result.unwrap_err(),
            ReservationError::Intrinsic {
                dimension,
                actual: 2,
                maximum: 1
            }
        );
        assert_eq!(
            (tx.usage(), tx.journal.len(), tx.ledger.next_generation),
            before
        );
        assert_consistent(&tx);
    }
}

#[test]
fn failed_incremental_replacement_keeps_live_prefix_until_whole_attempt_drop() {
    let mut intrinsic = generous();
    intrinsic.deltas = 3;
    let mut ledger = ReservationLedger::new(
        context(),
        ReservationPolicy {
            intrinsic,
            block: generous(),
        },
    )
    .unwrap();
    let mut seed = ledger.transaction(context()).unwrap();
    let owner = seed.open_owner().unwrap();
    seed.reserve(&owner, occurrence(1, 2, 5)).unwrap();
    seed.commit();
    let before_loop = ledger.usage();
    {
        let mut attempt = ledger.transaction(context()).unwrap();
        let first = attempt.reserve(&owner, occurrence(1, 2, 10)).unwrap();
        let second = attempt
            .replace(&owner, &first, occurrence(2, 4, 20))
            .unwrap();
        let before_failure = attempt.usage();
        assert_eq!(
            attempt
                .replace(&owner, &second, occurrence(3, 6, 30))
                .unwrap_err(),
            ReservationError::Intrinsic {
                dimension: SourceDimension::Deltas,
                actual: 4,
                maximum: 3,
            }
        );
        assert_eq!(attempt.usage(), before_failure);
        assert!(attempt.validate_slot(&owner, &second).is_ok());
        assert_consistent(&attempt);
        // The adapter must unwind the whole attempt, not classify this as a rejected leg.
    }
    assert_eq!(ledger.usage(), before_loop);
}

#[test]
fn predeclared_time_e_survives_failure_but_lazy_dynamic_work_disappears_on_drop() {
    let mut ledger = ledger();
    let mut seed = ledger.transaction(context()).unwrap();
    let time_owner = seed.open_owner().unwrap();
    seed.commit();
    {
        let mut failed_time = ledger.transaction(context()).unwrap();
        failed_time
            .reserve(&time_owner, occurrence(1, 2, 3))
            .unwrap();
    }
    let time_e = SourceUsage {
        executed_entries: 1,
        ..SourceUsage::ZERO
    };
    assert_eq!(ledger.usage(), time_e);
    {
        let mut failed_dynamic = ledger.transaction(context()).unwrap();
        let dynamic = failed_dynamic.open_owner().unwrap();
        failed_dynamic
            .reserve(&dynamic, occurrence(1, 2, 3))
            .unwrap();
    }
    assert_eq!(ledger.usage(), time_e);
    // A transcript-free dynamic/quarantine fragment never mints another owner.
    let empty_dynamic = ledger.transaction(context()).unwrap();
    assert_eq!(empty_dynamic.commit(), time_e);
    assert_eq!(ledger.usage(), time_e);
}

fn ledger_with_retained_contribution() -> (ReservationLedger, EntryOwner, OccurrenceSlot) {
    let mut ledger = ledger();
    let mut transaction = ledger.transaction(context()).unwrap();
    let owner = transaction.open_owner().unwrap();
    let slot = transaction.reserve(&owner, occurrence(1, 10, 12)).unwrap();
    transaction.commit();
    (ledger, owner, slot)
}

#[test]
fn retained_commit_seal_preserves_dropped_unwound_and_empty_children() {
    let (mut ledger, owner, slot) = ledger_with_retained_contribution();
    let seal = ledger.retain_commit_seal();
    let before = ledger.usage();
    {
        let mut transaction = ledger.transaction(context()).unwrap();
        transaction
            .replace(&owner, &slot, occurrence(2, 20, 24))
            .unwrap();
    }
    assert!(ledger.matches_commit_seal(&seal));
    assert_eq!(ledger.usage(), before);
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut transaction = ledger.transaction(context()).unwrap();
        transaction
            .replace(&owner, &slot, occurrence(2, 20, 24))
            .unwrap();
        panic!("drop the original source journal during unwinding");
    }));
    assert!(unwind.is_err());
    assert!(ledger.matches_commit_seal(&seal));
    ledger.transaction(context()).unwrap().commit();
    assert_eq!(ledger.usage(), before);
    assert!(ledger.matches_commit_seal(&seal));
}

#[test]
fn retained_commit_seal_rejects_applied_same_value_restore_and_replacement() {
    let (mut ledger, owner, slot) = ledger_with_retained_contribution();
    let seal = ledger.retain_commit_seal();
    let before = ledger.usage();
    let mut transaction = ledger.transaction(context()).unwrap();
    let changed = transaction
        .replace(&owner, &slot, occurrence(2, 20, 24))
        .unwrap();
    let restored = transaction
        .replace(&owner, &changed, occurrence(1, 10, 12))
        .unwrap();
    transaction.commit();
    assert_eq!(ledger.usage(), before);
    assert!(!ledger.matches_commit_seal(&seal));
    let current = ledger.retain_commit_seal();
    let mut transaction = ledger.transaction(context()).unwrap();
    transaction
        .replace(&owner, &restored, occurrence(1, 10, 12))
        .unwrap();
    transaction.commit();
    assert_eq!(ledger.usage(), before);
    assert!(!ledger.matches_commit_seal(&current));
}

#[test]
fn retained_commit_seal_distinguishes_original_allocation_from_equal_reconstruction() {
    let (original, _, _) = ledger_with_retained_contribution();
    let seal = original.retain_commit_seal();
    let original_allocation = Arc::as_ptr(&seal.identity);
    let (reconstructed, _, _) = ledger_with_retained_contribution();
    assert_eq!(original.context, reconstructed.context);
    assert_eq!(original.policy, reconstructed.policy);
    assert_eq!(
        original.applied_generation,
        reconstructed.applied_generation
    );
    assert_eq!(original.usage(), reconstructed.usage());
    assert!(!reconstructed.matches_commit_seal(&seal));
    drop(original);
    assert_eq!(Arc::as_ptr(&seal.identity), original_allocation);
    assert_eq!(Arc::strong_count(&seal.identity), 1);
    assert!(!reconstructed.matches_commit_seal(&seal));
}

#[test]
fn retained_commit_seal_tracks_surviving_nested_prefix_only() {
    let (mut ledger, owner, slot) = ledger_with_retained_contribution();
    let seal = ledger.retain_commit_seal();
    let before = ledger.usage();
    let mut transaction = ledger.transaction(context()).unwrap();
    let root = transaction.checkpoint();
    let outer = transaction
        .replace(&owner, &slot, occurrence(2, 20, 24))
        .unwrap();
    let inner = transaction.checkpoint();
    transaction
        .replace(&owner, &outer, occurrence(3, 30, 36))
        .unwrap();
    transaction.rollback(&(inner)).unwrap();
    transaction.rollback(&(root)).unwrap();
    transaction.commit();
    assert_eq!(ledger.usage(), before);
    assert!(ledger.matches_commit_seal(&seal));
    let mut transaction = ledger.transaction(context()).unwrap();
    let outer = transaction
        .replace(&owner, &slot, occurrence(1, 10, 12))
        .unwrap();
    let inner = transaction.checkpoint();
    transaction
        .replace(&owner, &outer, occurrence(3, 30, 36))
        .unwrap();
    transaction.rollback(&(inner)).unwrap();
    transaction.commit();
    assert_eq!(ledger.usage(), before);
    assert!(!ledger.matches_commit_seal(&seal));
}

#[test]
fn retained_commit_generation_exhaustion_never_wraps_or_revives_an_old_seal() {
    let (mut ledger, owner, slot) = ledger_with_retained_contribution();
    let seal = ledger.retain_commit_seal();
    ledger.next_generation = u64::MAX - 2;
    let mut transaction = ledger.transaction(context()).unwrap();
    transaction
        .replace(&owner, &slot, occurrence(1, 10, 12))
        .unwrap();
    transaction.commit();
    assert_eq!(ledger.applied_generation, u64::MAX - 2);
    assert_eq!(ledger.next_generation, u64::MAX);
    assert!(!ledger.matches_commit_seal(&seal));
    let final_seal = ledger.retain_commit_seal();
    for _ in 0..2 {
        assert!(matches!(
            ledger.transaction(context()),
            Err(ReservationError::Invariant(
                ReservationInvariant::GenerationOverflow
            ))
        ));
        assert_eq!(ledger.applied_generation, u64::MAX - 2);
        assert_eq!(ledger.next_generation, u64::MAX);
        assert!(!ledger.matches_commit_seal(&seal));
        assert!(ledger.matches_commit_seal(&final_seal));
    }
}
