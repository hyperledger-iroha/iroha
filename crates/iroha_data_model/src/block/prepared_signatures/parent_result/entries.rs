//! Decode a large transaction sequence in consecutive parts.
//!
//! Every entry has its own length prefix and decodes independently. The
//! caller still plans and charges the complete sequence, then decodes the
//! first part itself. Helpers decode later parts from the same borrowed bytes
//! under private counters. The caller admits those parts in wire order, and
//! each admission debits the original quotas at the original position. A
//! missed part is decoded there by the ordinary entry decoder, so the first
//! error, its counters and every accepted value match the serial walk.

use std::{
    convert::Infallible,
    sync::{Arc, LazyLock},
};

use super::super::payload_comparison::same_registry;
use super::{AllocationBudget, BlockPayload, ResultCredit, context::eligible_profile};
use crate::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    block::{BlockExecutionContextBundle, BlockHeader},
    consensus::{FinalizedGlobalThresholdBeaconPulseV1, NposConsensusEffects},
    da::{
        commitment::{DaCommitmentBundle, DaProofPolicyBundle},
        pin_intent::DaPinIntentBundle,
    },
    isi::{
        InstructionRegistry, installed_instruction_registry,
        lifecycle_instruction_validation_active,
    },
    transaction::TransactionEntrypoint,
};
use iroha_allocation::AllocationReservation;
use norito::core::{
    self, CanonicalField, DecodeBudgetContext, DecodeField, DecodeFlagsGuard, DecodeIntoError,
    DecodeRecordFields, FieldDestination, SequenceSpan, header_flags::COMPACT_LEN,
};

/// Threads that may join one caller. Each holds one process-wide counter slot.
const HELPERS: usize = 7;
/// Decodes that may use helpers at once: the State thread's proposal and the
/// two decoders that check a published parent.
const MAX_READERS: usize = 3;
/// Below this size the threads would cost more than the decode they share.
const MIN_SPLIT_BYTES: usize = 1024 * 1024;
/// Process ceiling for the entry vectors that helpers fill. The caller has
/// already charged the complete sequence, so this bounds only the second copy.
const MAX_SCRATCH_BYTES: usize = 64 * 1024 * 1024;

// All readers share these slots. A busy slot leaves its part to the caller,
// and nobody waits for one.
static WORKERS: LazyLock<AllocationBudget> = LazyLock::new(|| {
    AllocationBudget::new(MAX_READERS * HELPERS * DecodeBudgetContext::allocation_layout().size())
});
// A refused vector leaves its part to the caller as well.
static SCRATCH: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(MAX_SCRATCH_BYTES));

struct Part {
    entries: Vec<TransactionEntrypoint>,
    // Released after the vector it funds.
    _scratch: AllocationReservation,
    credit: ResultCredit,
}

impl Part {
    fn decode(
        bytes: &[u8],
        spans: &[SequenceSpan],
        credit: ResultCredit,
        scratch: &AllocationBudget,
        discriminant: u16,
        registry: &Option<Arc<InstructionRegistry>>,
    ) -> Option<Self> {
        let _chain = ChainDiscriminantGuard::enter(discriminant);
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        if !same_registry(registry) {
            return None;
        }
        let backing = spans
            .len()
            .checked_mul(size_of::<TransactionEntrypoint>())?;
        let scratch = scratch.try_reserve_bytes(backing).ok()?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(spans.len()).ok()?;
        credit
            .charges
            .with(|| decode_entries(&mut entries, bytes, spans))
            .ok()?;
        same_registry(registry).then_some(Self {
            entries,
            _scratch: scratch,
            credit,
        })
    }

    /// Debit the caller's counters and append this part. The serial walk would
    /// decode it only now, so a registry installed since then refuses it
    /// uncharged. A refused part leaves `entries` and the counters unchanged.
    fn admit(
        mut self,
        registry: &Option<Arc<InstructionRegistry>>,
        entries: &mut Vec<TransactionEntrypoint>,
    ) -> bool {
        if !same_registry(registry) || self.credit.admit().is_none() {
            return false;
        }
        entries.append(&mut self.entries);
        true
    }
}

/// The ordinary owning leaf of a sequence element, once per planned span.
fn decode_entries(
    entries: &mut Vec<TransactionEntrypoint>,
    bytes: &[u8],
    spans: &[SequenceSpan],
) -> Result<(), norito::Error> {
    for span in spans {
        let entry = span.get(bytes)?;
        let (value, used) = core::decode_field_canonical::<TransactionEntrypoint>(entry)?;
        if used != entry.len() {
            return Err(norito::Error::LengthMismatch);
        }
        entries.push(value);
    }
    Ok(())
}

// Helpers start without the caller's thread state. Only accept a caller whose
// state they can reproduce: the compact layout, no enclosing codec pass and
// neither of the scoped validation modes.
fn eligible(len: usize) -> bool {
    len >= MIN_SPLIT_BYTES && eligible_profile() && !lifecycle_instruction_validation_active()
}

/// Decode the owning entry field, sharing a large one with idle helpers.
///
/// # Errors
/// Returns the first error of the ordinary serial decoder.
pub(in crate::block::prepared_signatures) fn decode(
    field: CanonicalField<'_, Vec<TransactionEntrypoint>>,
) -> Result<Vec<TransactionEntrypoint>, norito::Error> {
    if !eligible(field.bytes().len()) {
        return field.decode_owned();
    }
    #[cfg(test)]
    if let Some(workers) = OWN_WORKERS.take() {
        return decode_with(field, &workers, &SCRATCH);
    }
    decode_with(field, &WORKERS, &SCRATCH)
}

fn decode_with(
    field: CanonicalField<'_, Vec<TransactionEntrypoint>>,
    workers: &AllocationBudget,
    scratch: &AllocationBudget,
) -> Result<Vec<TransactionEntrypoint>, norito::Error> {
    field
        .with_payload(|bytes| -> Result<_, DecodeIntoError<Infallible>> {
            Ok(decode_parts(bytes, workers, scratch)?)
        })
        .map_err(DecodeIntoError::into_codec)
}

fn decode_parts(
    bytes: &[u8],
    workers: &AllocationBudget,
    scratch: &AllocationBudget,
) -> Result<Vec<TransactionEntrypoint>, norito::Error> {
    // The owning vector decoder charges in this order: count, framing and
    // spans, element storage, then each element.
    let plan = core::plan_binary_sequence(bytes, COMPACT_LEN)?;
    let count = plan.spans.len();
    let storage = count
        .checked_mul(size_of::<TransactionEntrypoint>())
        .ok_or(norito::Error::LengthMismatch)?;
    core::reserve_decode_allocation(storage)?;
    let mut entries = Vec::new();
    entries
        .try_reserve(count)
        .map_err(|_| norito::Error::AllocationFailed {
            bytes: u64::try_from(storage).unwrap_or(u64::MAX),
        })?;
    // `chunks` needs a nonzero size, also for an empty sequence.
    let mut parts = plan.spans.chunks(count.div_ceil(HELPERS + 1).max(1));
    let first = parts.next().unwrap_or_default();
    let discriminant = chain_discriminant();
    let registry = &installed_instruction_registry();
    std::thread::scope(|scope| {
        let mut jobs = Vec::with_capacity(HELPERS);
        for spans in parts {
            let length = spans.iter().map(SequenceSpan::len).sum::<usize>();
            let job = core::active_decode_limits_remaining()
                .and_then(|limits| ResultCredit::reserve(length, limits, workers))
                .and_then(|credit| {
                    std::thread::Builder::new()
                        .stack_size(16 * 1024 * 1024)
                        .spawn_scoped(scope, move || {
                            Part::decode(bytes, spans, credit, scratch, discriminant, registry)
                        })
                        .ok()
                });
            jobs.push((spans, job));
        }
        let decoded = decode_entries(&mut entries, bytes, first);
        // Join every helper before returning. No helper failure can replace
        // an earlier entry's error.
        let mut helped = Vec::with_capacity(jobs.len());
        for (spans, job) in jobs {
            helped.push((spans, job.and_then(|job| job.join().ok()).flatten()));
        }
        decoded?;
        for (spans, part) in helped {
            if part.is_some_and(|part| part.admit(registry, &mut entries)) {
                #[cfg(test)]
                ADMISSIONS.set(ADMISSIONS.get() + 1);
            } else {
                decode_entries(&mut entries, bytes, spans)?;
            }
        }
        Ok::<_, norito::Error>(())
    })?;
    if plan.used != bytes.len() {
        return Err(norito::Error::LengthMismatch);
    }
    Ok(entries)
}

// The generated payload walk with ordinary owning leaves. Only the entry
// sequence can use helpers.
struct Owned;

impl FieldDestination for Owned {
    type Error = Infallible;
}

impl DecodeField<1, Vec<TransactionEntrypoint>> for Owned {
    type Value = Vec<TransactionEntrypoint>;
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, Vec<TransactionEntrypoint>>,
    ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
        Ok(decode(field)?)
    }
}

macro_rules! owned_fields {
    ($($index:literal => $field:ty),+ $(,)?) => {$(
        impl DecodeField<$index, $field> for Owned {
            type Value = $field;
            fn decode_field(
                &mut self,
                field: CanonicalField<'_, $field>,
            ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
                Ok(field.decode_owned()?)
            }
        }
    )+};
}

owned_fields! {
    0 => BlockHeader,
    2 => Option<DaCommitmentBundle>,
    3 => Option<DaProofPolicyBundle>,
    4 => Option<DaPinIntentBundle>,
    5 => Option<NposConsensusEffects>,
    6 => Option<FinalizedGlobalThresholdBeaconPulseV1>,
    7 => Option<BlockExecutionContextBundle>,
}

/// Decode an ordinary owning payload with the same split entry sequence.
///
/// # Errors
/// Returns the first error of the ordinary serial decoder.
pub(super) fn decode_payload(
    field: CanonicalField<'_, BlockPayload>,
) -> Result<BlockPayload, norito::Error> {
    if !eligible(field.bytes().len()) {
        return field.decode_owned();
    }
    field
        .with_payload(|bytes| -> Result<_, DecodeIntoError<Infallible>> {
            let (
                (
                    header,
                    external_entrypoints,
                    da_commitments,
                    da_proof_policies,
                    da_pin_intents,
                    npos_consensus_effects,
                    global_beacon_pulse,
                    execution_context,
                ),
                used,
            ) = BlockPayload::decode_fields(bytes, &mut Owned)?;
            if used != bytes.len() {
                return Err(norito::Error::LengthMismatch.into());
            }
            Ok(BlockPayload {
                header,
                external_entrypoints,
                da_commitments,
                da_proof_policies,
                da_pin_intents,
                npos_consensus_effects,
                global_beacon_pulse,
                execution_context,
            })
        })
        .map_err(DecodeIntoError::into_codec)
}

#[cfg(test)]
thread_local! {
    static ADMISSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    // Give one large decode its own slots, so another test cannot hold them.
    static OWN_WORKERS: std::cell::Cell<Option<AllocationBudget>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::prepared_signatures::payload_comparison::tests::{
        transfer, with_shared_registry,
    };
    use norito::{codec::Encode, core::DecodeLimits};

    type Entries = Vec<TransactionEntrypoint>;

    fn framed(field: &[u8]) -> Vec<u8> {
        let mut framed = Vec::new();
        core::write_len_to_vec_with_flags(&mut framed, field.len() as u64, COMPACT_LEN);
        framed.extend_from_slice(field);
        framed
    }

    fn workers() -> AllocationBudget {
        AllocationBudget::new(HELPERS * DecodeBudgetContext::allocation_layout().size())
    }

    // The result, the remaining quotas at the next field and the parts taken
    // from helpers. `None` selects the ordinary owning leaf.
    fn read(
        input: &[u8],
        limits: DecodeLimits,
        workers: Option<&AllocationBudget>,
    ) -> (Result<Entries, String>, Option<DecodeLimits>, usize) {
        read_with(input, limits, workers, MAX_SCRATCH_BYTES)
    }

    fn read_with(
        input: &[u8],
        limits: DecodeLimits,
        workers: Option<&AllocationBudget>,
        scratch_bytes: usize,
    ) -> (Result<Entries, String>, Option<DecodeLimits>, usize) {
        let scratch = AllocationBudget::new(scratch_bytes);
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        ADMISSIONS.set(0);
        DecodeBudgetContext::new(limits).with(|| {
            let mut end = 0;
            let field = core::framed_field::<Entries>(input, &mut end).unwrap();
            let value = match workers {
                Some(workers) => decode_with(field, workers, &scratch),
                None => field.decode_owned(),
            };
            if let Some(workers) = workers {
                assert_eq!(workers.reserved_bytes(), 0);
            }
            assert_eq!(scratch.reserved_bytes(), 0);
            (
                value.map_err(|error| error.to_string()),
                core::active_decode_limits_remaining(),
                ADMISSIONS.get(),
            )
        })
    }

    fn assert_same(input: &[u8], limits: DecodeLimits) -> (Result<Entries, String>, usize) {
        let serial = read(input, limits, None);
        let split = read(input, limits, Some(&workers()));
        assert_eq!((&split.0, split.1), (&serial.0, serial.1));
        let busy = read(input, limits, Some(&AllocationBudget::new(0)));
        assert_eq!((busy.0, busy.1, busy.2), (serial.0, serial.1, 0));
        (split.0, split.2)
    }

    #[test]
    fn split_entries_match_the_serial_values_and_remaining_quotas() {
        with_shared_registry(|| {
            for count in [0_u32, 1, 2, 3, 4, 5, 7, 8, 9, 17] {
                let entries: Entries = (1..=count).map(transfer).collect();
                let input = framed(&entries.encode());
                let limits = norito::canonical_decode_limits(input.len());
                // The first decode may install the default registry, which
                // sends its helpers back to the caller.
                drop(read(&input, limits, None));
                let (decoded, admitted) = assert_same(&input, limits);
                assert_eq!(decoded.unwrap(), entries);
                let share = entries.len().div_ceil(HELPERS + 1).max(1);
                assert_eq!(admitted, entries.chunks(share).skip(1).count());
            }
        });
    }

    #[test]
    fn split_entries_return_the_first_serial_error_at_every_position() {
        with_shared_registry(|| {
            let entries: Entries = (1..=12).map(transfer).collect();
            let bytes = entries.encode();
            let limits = norito::canonical_decode_limits(bytes.len());
            drop(read(&framed(&bytes), limits, None));
            let plan = {
                let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
                core::plan_binary_sequence(&bytes, COMPACT_LEN).unwrap()
            };
            for first in 0..entries.len() {
                let start = plan.spans[first].start;
                // One bad entry, then a second one of another kind behind it.
                let mut damaged = bytes.clone();
                damaged[start] = 3;
                let (alone, _) = assert_same(&framed(&damaged), limits);
                assert!(alone.is_err());
                for later in first + 1..entries.len() {
                    let mut both = damaged.clone();
                    both[plan.spans[later].start + 1] = 0xff;
                    let (refused, _) = assert_same(&framed(&both), limits);
                    assert_eq!(refused.unwrap_err(), *alone.as_ref().unwrap_err());
                }
                // A damaged last byte reaches the end of the entry first.
                let mut tail = bytes.clone();
                tail[plan.spans[first].end - 1] ^= 0x80;
                drop(assert_same(&framed(&tail), limits));
            }
            let mut trailing = bytes.clone();
            trailing.push(0);
            // The field bound must admit the extra byte, so the walk refuses it.
            let limits = norito::canonical_decode_limits(trailing.len());
            let trailing = framed(&trailing);
            let refused = read(&trailing, limits, Some(&workers())).0.unwrap_err();
            assert_eq!(refused, read(&trailing, limits, None).0.unwrap_err());
            assert!(
                assert_same(&framed(&bytes[..bytes.len() - 1]), limits)
                    .0
                    .is_err()
            );
        });
    }

    #[test]
    fn a_part_is_not_admitted_after_another_registry_was_installed() {
        with_shared_registry(|| {
            let entries: Entries = vec![transfer(1), transfer(2)];
            let bytes = entries.encode();
            let limits = norito::canonical_decode_limits(bytes.len());
            // The first decode may install the default registry.
            drop(read(&framed(&bytes), limits, None));
            let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
            let registry = installed_instruction_registry();
            let replaced = Some(Arc::new(InstructionRegistry::new()));
            let slots = workers();
            let scratch = AllocationBudget::new(MAX_SCRATCH_BYTES);
            DecodeBudgetContext::new(limits).with(|| {
                let plan = core::plan_binary_sequence(&bytes, COMPACT_LEN).unwrap();
                let before = core::active_decode_limits_remaining();
                // Helpers have no enclosing counters, so decode on their own thread.
                let part = || {
                    std::thread::scope(|scope| {
                        let decode = || {
                            let credit = ResultCredit::reserve(bytes.len(), limits, &slots)?;
                            let chain = chain_discriminant();
                            let spans = &plan.spans;
                            Part::decode(&bytes, spans, credit, &scratch, chain, &registry)
                        };
                        scope.spawn(decode).join().unwrap().unwrap()
                    })
                };
                let mut admitted = Vec::new();
                assert!(!part().admit(&replaced, &mut admitted));
                assert!(admitted.is_empty());
                assert_eq!(core::active_decode_limits_remaining(), before);
                assert_eq!((slots.reserved_bytes(), scratch.reserved_bytes()), (0, 0));
                assert!(part().admit(&registry, &mut admitted));
                assert_eq!(admitted, entries);
                assert_ne!(core::active_decode_limits_remaining(), before);
                assert_eq!((slots.reserved_bytes(), scratch.reserved_bytes()), (0, 0));
            });
        });
    }

    #[test]
    fn helpers_without_scratch_leave_their_parts_to_the_caller() {
        with_shared_registry(|| {
            // Every helper owns two entries.
            let count = 2 * u32::try_from(HELPERS + 1).unwrap();
            let entries: Entries = (1..=count).map(transfer).collect();
            let input = framed(&entries.encode());
            let limits = norito::canonical_decode_limits(input.len());
            let serial = read(&input, limits, None);
            let part = 2 * size_of::<TransactionEntrypoint>();
            let all = HELPERS * part;
            for (bytes, most) in [(0, 0), (part - 1, 0), (part, HELPERS), (all, HELPERS)] {
                let split = read_with(&input, limits, Some(&workers()), bytes);
                assert_eq!((&split.0, split.1), (&serial.0, serial.1));
                assert!(split.2 <= most);
                // One part always fits, so at least one helper succeeds.
                assert_eq!(split.2 == 0, most == 0);
            }
        });
    }

    #[test]
    fn split_entries_preserve_every_quota_refusal() {
        with_shared_registry(|| {
            let entries: Entries = (1..=16).map(transfer).collect();
            let input = framed(&entries.encode());
            let limits = norito::canonical_decode_limits(input.len());
            let (_, remaining, _) = read(&input, limits, None);
            let remaining = remaining.unwrap();
            let allocated =
                limits.max_total_allocated_bytes() - remaining.max_total_allocated_bytes();
            let elements = limits.max_total_elements() - remaining.max_total_elements();
            let bounded = |elements, allocated, depth| {
                DecodeLimits::new(
                    limits.max_sequence_elements(),
                    limits.max_field_bytes(),
                    elements,
                    allocated,
                    depth,
                )
            };
            let depth = limits.max_nesting_depth();
            for part in 0..16 {
                let (refused, _) =
                    assert_same(&input, bounded(elements, allocated * part / 16, depth));
                assert!(refused.is_err());
                let (refused, _) =
                    assert_same(&input, bounded(elements * part / 16, allocated, depth));
                assert!(refused.is_err());
            }
            assert!(
                assert_same(&input, bounded(elements, allocated - 1, depth))
                    .0
                    .is_err()
            );
            let (exact, admitted) = assert_same(&input, bounded(elements, allocated, depth));
            assert_eq!(exact.unwrap(), entries);
            assert_eq!(admitted, HELPERS);
            for depth in 0..8 {
                drop(assert_same(&input, bounded(elements, allocated, depth)));
            }
        });
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn large_owning_payload_matches_the_serial_record_walk() {
        with_shared_registry(|| {
            let mut payload = crate::block::output_test_support::proposal(0)
                .payload
                .clone();
            // The decoder admits repeated entries, so one signature is enough
            // to reach the real threshold.
            let entry = transfer(1);
            let count = 1 + MIN_SPLIT_BYTES / entry.encode().len();
            payload.external_entrypoints = vec![entry; count];
            let input = framed(&payload.encode());
            let limits = norito::canonical_decode_limits(input.len());
            let read = |input: &[u8], split: bool| {
                let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
                ADMISSIONS.set(0);
                DecodeBudgetContext::new(limits).with(|| {
                    let mut end = 0;
                    let field = core::framed_field::<BlockPayload>(input, &mut end).unwrap();
                    let value = if split {
                        // Other tests may hold the shared worker slots.
                        OWN_WORKERS.set(Some(workers()));
                        decode_payload(field)
                    } else {
                        field.decode_owned()
                    };
                    (
                        value
                            .map(|payload| Encode::encode(&payload))
                            .map_err(|error| error.to_string()),
                        core::active_decode_limits_remaining(),
                        ADMISSIONS.get(),
                    )
                })
            };
            let serial = read(&input, false);
            let split = read(&input, true);
            assert_eq!(split.2, HELPERS);
            assert_eq!((&split.0, split.1), (&serial.0, serial.1));
            assert_eq!(split.0.unwrap(), payload.encode());
            // Reach a helper's part and the last field behind the sequence.
            for at in [input.len() / 2, input.len() * 3 / 4, input.len() - 1] {
                let mut damaged = input.clone();
                damaged[at] ^= 0xff;
                let serial = read(&damaged, false);
                let split = read(&damaged, true);
                assert_eq!((split.0, split.1), (serial.0, serial.1));
            }
        });
    }

    #[test]
    fn small_or_metered_sequences_keep_the_ordinary_leaf() {
        let _flags = DecodeFlagsGuard::enter(COMPACT_LEN);
        assert!(!eligible(MIN_SPLIT_BYTES - 1));
        assert!(eligible(MIN_SPLIT_BYTES));
        crate::isi::with_lifecycle_instruction_validation(|| {
            assert!(!eligible(MIN_SPLIT_BYTES));
        });
        let _fixed = DecodeFlagsGuard::enter(0);
        assert!(!eligible(MIN_SPLIT_BYTES));
    }
}
