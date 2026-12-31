//! Decode the last routing field while the caller owns the entrypoints.
//!
//! This field is closed data: route identifiers, hashes, legs and lane merge
//! references. No transaction, instruction, signature or custody decoder is
//! selected by the worker. The original walk still frames every field.

use super::{ResultCredit, SLOT_BYTES, WORKERS, after_payload, with_credit};
use crate::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    block::BlockExecutionContextBundle,
};
use norito::core::{self, DecodeFlagsGuard, header_flags::COMPACT_LEN};

const MIN_ENTRIES_BYTES: usize = 128 * 1024;
const MIN_CONTEXT_BYTES: usize = 32 * 1024;

pub(super) fn eligible_profile() -> bool {
    core::effective_decode_flags() == Some(COMPACT_LEN)
        && core::default_encode_flags() == COMPACT_LEN
        && core::at_encode_value_root()
        && !core::encode_work_accounting_active()
        && !core::prepaid_validation_active()
}

pub(in crate::block::prepared_signatures) struct Candidate<'a> {
    bytes: &'a [u8],
    value: BlockExecutionContextBundle,
    credit: ResultCredit,
    discriminant: u16,
}

impl<'a> Candidate<'a> {
    fn decode(mut tail: &'a [u8], credit: ResultCredit, discriminant: u16) -> Option<Self> {
        let _chain = ChainDiscriminantGuard::enter(discriminant);
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        // Probe only the five intervening prefixes, on the worker so these
        // accesses cannot advance the original payload's consumption cursor.
        for _ in 2..7 {
            let (len, prefix) =
                core::inspect_raw_len_from_slice_with_flags(tail, COMPACT_LEN).ok()?;
            tail = tail.get(prefix.checked_add(len)?..)?;
        }
        if tail.len() < MIN_CONTEXT_BYTES {
            return None;
        }
        let (bytes, value) = credit.charges.with(|| {
            let mut end = 0;
            let field =
                core::framed_field::<Option<BlockExecutionContextBundle>>(tail, &mut end).ok()?;
            if end != tail.len() {
                return None;
            }
            let bytes = tail.get(end.checked_sub(field.bytes().len())?..end)?;
            Some((bytes, field.decode_owned().ok()??))
        })?;
        Some(Self {
            bytes,
            value,
            credit,
            discriminant,
        })
    }

    // Field seven is a sibling of field one. Only admit its exact original
    // slice at that same depth, after all earlier fields have consumed their
    // quotas. Failed admission leaves the ordinary owning leaf responsible.
    pub(in crate::block::prepared_signatures) fn admit(
        self,
        bytes: &[u8],
    ) -> Option<BlockExecutionContextBundle> {
        if !std::ptr::eq(self.bytes, bytes)
            || !eligible_profile()
            || self.discriminant != chain_discriminant()
            || core::active_decode_limits_remaining()?.max_nesting_depth()
                != self.credit.limits.max_nesting_depth()
        {
            return None;
        }
        self.credit.admit()?;
        core::note_payload_access(bytes, bytes.len());
        #[cfg(test)]
        ADMISSIONS.set(ADMISSIONS.get() + 1);
        Some(self.value)
    }
}

#[cfg(test)]
thread_local! {
    static WORKER: std::cell::Cell<Option<iroha_allocation::AllocationBudget>> = const { std::cell::Cell::new(None) };
    static ADMISSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(in crate::block::prepared_signatures) fn after_entries<'a>(
    payload: Option<&'a [u8]>,
    entries: &[u8],
) -> Option<&'a [u8]> {
    // Never request the second slot. The block result may already hold it.
    payload
        .filter(|_| entries.len() >= MIN_ENTRIES_BYTES && eligible_profile())
        .and_then(|bytes| after_payload(bytes, entries))
        .filter(|tail| (MIN_CONTEXT_BYTES..=SLOT_BYTES / 8).contains(&tail.len()))
}

pub(in crate::block::prepared_signatures) fn alongside_entries<'a, R>(
    tail: Option<&'a [u8]>,
    caller: impl FnOnce() -> R,
) -> (R, Option<Candidate<'a>>) {
    let Some(tail) = tail else {
        return (caller(), None);
    };
    let workers = &*WORKERS;
    #[cfg(test)]
    let test_workers = WORKER.take();
    #[cfg(test)]
    let workers = test_workers.as_ref().unwrap_or(workers);
    with_credit(tail.len(), workers, caller, |credit, discriminant| {
        Candidate::decode(tail, credit, discriminant)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::ExternalExecutionContext;
    use iroha_allocation::AllocationBudget;
    use iroha_crypto::{Hash, HashOf};
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use norito::{
        codec::Encode,
        core::{DecodeBudgetContext, DecodeLimits},
    };

    fn rows() -> BlockExecutionContextBundle {
        BlockExecutionContextBundle::new(
            (0_u32..1024)
                .map(|i| {
                    ExternalExecutionContext::new(
                        HashOf::from_untyped_unchecked(Hash::new(i.to_le_bytes())),
                        LaneId::new(7),
                        DataSpaceId::new(99),
                    )
                })
                .collect(),
        )
    }

    fn input() -> Vec<u8> {
        let mut input = vec![0; MIN_ENTRIES_BYTES];
        for _ in 2..7 {
            input.extend_from_slice(&[1, 0]);
        }
        let bytes = Some(rows()).encode();
        assert!(bytes.len() > MIN_CONTEXT_BYTES);
        core::write_len_to_vec_with_flags(&mut input, bytes.len() as u64, COMPACT_LEN);
        input.extend_from_slice(&bytes);
        input
    }

    fn worker() -> AllocationBudget {
        AllocationBudget::new(DecodeBudgetContext::allocation_layout().size())
    }

    #[test]
    fn context_debits_only_the_original_sibling_position_and_matches_serial() {
        let input = input();
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        let tail = after_entries(Some(&input), &input[..MIN_ENTRIES_BYTES]).unwrap();
        let limits = norito::canonical_decode_limits(input.len());
        let run = |slot: AllocationBudget, expected: bool| {
            WORKER.set(Some(slot.clone()));
            DecodeBudgetContext::new(limits).with(|| {
                let (value, candidate) = alongside_entries(Some(tail), || 42);
                assert_eq!(value, 42);
                assert_eq!(candidate.is_some(), expected);
                assert_eq!(slot.reserved_bytes() != 0, expected);
                assert_eq!(core::active_decode_limits_remaining(), Some(limits));
                let mut end = 0;
                for _ in 2..7 {
                    let field = core::framed_field::<Option<u8>>(tail, &mut end).unwrap();
                    assert_eq!(field.decode_owned().unwrap(), None);
                }
                let field =
                    core::framed_field::<Option<BlockExecutionContextBundle>>(tail, &mut end)
                        .unwrap();
                assert_eq!(end, tail.len());
                let actual = match candidate {
                    Some(candidate) => candidate.admit(field.bytes()).unwrap(),
                    None => field.decode_owned().unwrap().unwrap(),
                };
                assert_eq!(slot.reserved_bytes(), 0);
                assert_eq!(actual, rows());
                core::active_decode_limits_remaining().unwrap()
            })
        };
        let serial = run(AllocationBudget::new(0), false);
        assert!(serial.max_total_allocated_bytes() < limits.max_total_allocated_bytes());
        assert!(serial.max_total_elements() < limits.max_total_elements());
        assert_eq!(run(worker(), true), serial);
    }

    #[test]
    fn context_preserves_failed_prefix_and_rejects_foreign_or_over_budget_fields() {
        let input = input();
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        let tail = after_entries(Some(&input), &input[..MIN_ENTRIES_BYTES]).unwrap();
        let limits = norito::canonical_decode_limits(input.len());
        let workers = worker();
        let candidate = || {
            WORKER.set(Some(workers.clone()));
            DecodeBudgetContext::new(limits).with(|| {
                let (earlier, candidate) =
                    alongside_entries(Some(tail), || Err::<(), _>("entries"));
                assert_eq!(earlier, Err("entries"));
                assert_eq!(core::active_decode_limits_remaining(), Some(limits));
                candidate.unwrap()
            })
        };
        drop(candidate());
        assert_eq!(workers.reserved_bytes(), 0);
        let foreign = candidate();
        let copy = foreign.bytes.to_vec();
        DecodeBudgetContext::new(limits).with(|| {
            assert!(foreign.admit(&copy).is_none());
            assert_eq!(core::active_decode_limits_remaining(), Some(limits));
        });
        for (bytes, depth) in [
            (0, limits.max_nesting_depth()),
            (
                limits.max_total_allocated_bytes(),
                limits.max_nesting_depth() - 1,
            ),
        ] {
            let refused = DecodeLimits::new(
                limits.max_sequence_elements(),
                limits.max_field_bytes(),
                limits.max_total_elements(),
                bytes,
                depth,
            );
            let pending = candidate();
            let exact = pending.bytes;
            DecodeBudgetContext::new(refused).with(|| {
                assert!(pending.admit(exact).is_none());
                assert_eq!(core::active_decode_limits_remaining(), Some(refused));
                if bytes == 0 {
                    assert!(
                        core::decode_field_canonical::<Option<BlockExecutionContextBundle>>(exact)
                            .is_err()
                    );
                }
            });
        }
        assert_eq!(workers.reserved_bytes(), 0);
    }

    #[test]
    fn large_intervening_field_does_not_turn_an_absent_context_into_a_candidate() {
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        let mut bytes = vec![0; MIN_ENTRIES_BYTES];
        core::write_len_to_vec_with_flags(&mut bytes, MIN_CONTEXT_BYTES as u64, COMPACT_LEN);
        bytes.resize(bytes.len() + MIN_CONTEXT_BYTES, 0);
        // Four intervening fields and the original absent context.
        for _ in 3..=7 {
            bytes.extend_from_slice(&[1, 0]);
        }
        let tail = after_entries(Some(&bytes), &bytes[..MIN_ENTRIES_BYTES]).unwrap();
        let limits = norito::canonical_decode_limits(bytes.len());
        let slot = worker();
        WORKER.set(Some(slot.clone()));
        DecodeBudgetContext::new(limits).with(|| {
            let (entries, candidate) = alongside_entries(Some(tail), || 11);
            assert_eq!(entries, 11);
            assert!(candidate.is_none());
            assert_eq!(core::active_decode_limits_remaining(), Some(limits));
            assert_eq!(slot.reserved_bytes(), 0);
            let mut offset = tail.len() - 2;
            let field =
                core::framed_field::<Option<BlockExecutionContextBundle>>(tail, &mut offset)
                    .unwrap();
            assert!(field.decode_owned().unwrap().is_none());
            assert_eq!(offset, tail.len());
        });
    }

    #[test]
    fn context_skips_metered_reads_and_drops_bad_framing_without_charging() {
        let input = input();
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        let entries = &input[..MIN_ENTRIES_BYTES];
        let tail = after_entries(Some(&input), entries).unwrap();
        core::with_bounded_encode_work(
            core::EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 256,
            },
            || {
                assert!(after_entries(Some(&input), entries).is_none());
                Ok(())
            },
        )
        .unwrap();
        let mut malformed = tail.to_vec();
        malformed[..10].fill(0x80);
        let mut extra = tail.to_vec();
        extra.push(0);
        let mut invalid = tail.to_vec();
        let (_, prefix) =
            core::inspect_raw_len_from_slice_with_flags(&tail[10..], COMPACT_LEN).unwrap();
        invalid[10 + prefix] = 2;
        let limits = norito::canonical_decode_limits(input.len());
        for bad in [&tail[..tail.len() - 1], &malformed, &extra, &invalid] {
            let workers = worker();
            WORKER.set(Some(workers.clone()));
            DecodeBudgetContext::new(limits).with(|| {
                let (value, candidate) = alongside_entries(Some(bad), || 17);
                assert_eq!(value, 17);
                assert!(candidate.is_none());
                assert_eq!(core::active_decode_limits_remaining(), Some(limits));
                assert_eq!(workers.reserved_bytes(), 0);
            });
        }
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn context_full_prepared_frame_preserves_offset_identity_and_retry() {
        use crate::block::prepared_signatures::PreparedSignedBlockSignaturesDecode;
        use iroha_allocation::ChargedBuffer;
        use norito::core::SequenceSpan;

        let mut block = crate::block::output_test_support::proposal(1);
        let first = block.payload.external_entrypoints[0].clone();
        block.payload.external_entrypoints = vec![first; 1024];
        block.set_execution_context(Some(rows()));
        let wire = block.encode_wire().unwrap();
        let pool = AllocationBudget::new(wire.len() + 1024 * 1024);
        let mut source = ChargedBuffer::new(wire.len() + 10, &pool).unwrap();
        source.append(&[0xa5; 7]).unwrap();
        source.append(&wire).unwrap();
        source.append(&[0x5a; 3]).unwrap();
        let span = SequenceSpan {
            start: 7,
            end: 7 + wire.len(),
        };
        let limits = norito::canonical_decode_limits(wire.len());
        let workers = worker();
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        for expected in [1, 0] {
            ADMISSIONS.set(0);
            WORKER.set(Some(workers.clone()));
            let decoded = decoder.decode(&source, span, limits).unwrap();
            assert_eq!(decoded, block);
            assert_eq!(decoded.encode_wire().unwrap(), wire);
            assert_eq!(ADMISSIONS.get(), expected);
            assert_eq!(WORKER.take().is_none(), expected == 1);
            assert_eq!(workers.reserved_bytes(), 0);
        }
    }
}
