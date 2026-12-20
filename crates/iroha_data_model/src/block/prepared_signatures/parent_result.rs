//! Overlap the two large owning leaves of a native parent.
//!
//! On a first read, a resident simple transfer result can prove the precise
//! bytes safe for speculative decoding. No graph or validation is borrowed.
//! A prepared read can also have an exact prior ordinary comparison. Both
//! modes still own every field, charge at the original position and verify
//! the entire canonical frame before exposing the block.

use std::sync::LazyLock;

use super::{
    AllocationBudget, BlockPayload, BlockResult, BlockSignatures, CommitCertificate, SignedBlock,
};
use crate::account::address::{ChainDiscriminantGuard, chain_discriminant};
use crate::block::SharedSignedBlock;
use iroha_allocation::AllocationReservation;
use norito::core::{
    self, CanonicalField, DecodeBudgetContext, DecodeField, DecodeFlagsGuard, DecodeIntoError,
    DecodeLimits, DecodeRecordFields, FieldDestination,
};

#[derive(Clone, Copy)]
#[allow(
    variant_size_differences,
    reason = "copy the fixed digest out of the cache lock without an uncharged allocation"
)]
pub(crate) enum ResultOverlap<'a> {
    Serial,
    /// The complete current input matches the previously checked image.
    Checked(&'a [u8], Option<iroha_crypto::Hash>),
    /// Only the exact result field can enable speculation. An untrusted
    /// length prefix, height or header is never sufficient.
    Compare(&'a SharedSignedBlock),
}

// The generated positional record walk and ordinary owning leaves are the
// same as OwnedFields. The only extra state is a candidate for field two.
struct Ordinary<'a> {
    bytes: &'a [u8],
    resident: &'a SharedSignedBlock,
    result: Option<Candidate<'a>>,
}

impl FieldDestination for Ordinary<'_> {
    type Error = std::convert::Infallible;
}

impl DecodeField<0, BlockSignatures> for Ordinary<'_> {
    type Value = BlockSignatures;
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, BlockSignatures>,
    ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
        Ok(field.decode_owned()?)
    }
}

impl DecodeField<1, BlockPayload> for Ordinary<'_> {
    type Value = BlockPayload;
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, BlockPayload>,
    ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
        let Some(tail) = after_payload(self.bytes, field.bytes()) else {
            return Ok(field.decode_owned()?);
        };
        let (payload, result) =
            alongside_payload(tail, ResultOverlap::Compare(self.resident), || {
                field.decode_owned()
            });
        let payload = payload?;
        self.result = result;
        Ok(payload)
    }
}

impl DecodeField<2, Option<BlockResult>> for Ordinary<'_> {
    type Value = Option<BlockResult>;
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, Option<BlockResult>>,
    ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
        if let Some(result) = self.result.take().and_then(|r| r.admit(field.bytes())) {
            return Ok(Some(result));
        }
        Ok(field.decode_owned()?)
    }
}

impl DecodeField<3, Option<CommitCertificate>> for Ordinary<'_> {
    type Value = Option<CommitCertificate>;
    fn decode_field(
        &mut self,
        field: CanonicalField<'_, Option<CommitCertificate>>,
    ) -> Result<Self::Value, DecodeIntoError<Self::Error>> {
        Ok(field.decode_owned()?)
    }
}

// ArchiveView still checks the signed block's exact schema, padding,
// payload-derived limits, advertised layout and complete consumption. The
// parent call site uses the same final canonical comparison on both paths.
pub(in crate::block) fn decode_ordinary(
    view: core::ArchiveView<'_>,
    resident: &SharedSignedBlock,
) -> Result<SignedBlock, norito::Error> {
    view.decode_exact_with::<SignedBlock, _, _>(|bytes| {
        let mut destination = Ordinary {
            bytes,
            resident,
            result: None,
        };
        let ((signatures, payload, result, commit_certificate), used) =
            SignedBlock::decode_fields(bytes, &mut destination)
                .map_err(DecodeIntoError::into_codec)?;
        Ok((
            SignedBlock {
                signatures,
                payload,
                result,
                commit_certificate,
            },
            used,
        ))
    })
}

// One counter layout per slot, across all stores. A large result reserves
// both slots atomically or takes the serial path. A worker never consumes
// the original reader's pool or waits for capacity.
static WORKERS: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(2 * DecodeBudgetContext::allocation_layout().size()));

pub(super) fn after_payload<'a>(input: &'a [u8], payload: &[u8]) -> Option<&'a [u8]> {
    let start = payload.as_ptr().addr().checked_sub(input.as_ptr().addr())?;
    input.get(start.checked_add(payload.len())?..)
}

pub(super) struct Candidate<'a> {
    bytes: &'a [u8],
    value: BlockResult,
    credit: ResultCredit,
}

// This is a bound on speculative Norito charges, separate from the
// physical counter reservation. Keep any unused second slot until the
// graph is either dropped or admitted to the original decoder.
const SLOT_BYTES: usize = 64 * 1024 * 1024;

struct ResultCredit {
    limits: DecodeLimits,
    charges: DecodeBudgetContext,
    _remaining: AllocationReservation,
}

impl ResultCredit {
    fn reserve(tail_len: usize, limits: DecodeLimits, workers: &AllocationBudget) -> Option<Self> {
        // Success-heavy payment results cost more than four times their wire
        // size in cumulative allocation charges. Allow headroom for a larger
        // graph. The untrusted length can only influence local scheduling.
        let large = tail_len > SLOT_BYTES / 8 && limits.max_total_allocated_bytes() > SLOT_BYTES;
        let slots = if large { 2 } else { 1 };
        let limits = DecodeLimits::new(
            limits.max_sequence_elements(),
            limits.max_field_bytes(),
            limits.max_total_elements(),
            limits.max_total_allocated_bytes().min(slots * SLOT_BYTES),
            limits.max_nesting_depth(),
        );
        let mut reservation = workers
            .try_reserve_layouts(std::iter::repeat_n(
                DecodeBudgetContext::allocation_layout(),
                slots,
            ))
            .ok()?;
        let charges = DecodeBudgetContext::from_reservation(limits, &mut reservation).ok()?;
        Some(Self {
            limits,
            charges,
            _remaining: reservation,
        })
    }
}

impl<'a> Candidate<'a> {
    fn decode(
        tail: &'a [u8],
        credit: ResultCredit,
        discriminant: u16,
        overlap: ResultOverlap<'_>,
    ) -> Option<Self> {
        let _discriminant = ChainDiscriminantGuard::enter(discriminant);
        let _flags = DecodeFlagsGuard::enter(core::default_encode_flags());
        match overlap {
            ResultOverlap::Serial => return None,
            ResultOverlap::Checked(_, _) => {}
            ResultOverlap::Compare(resident) => {
                // This optional check runs outside every decoder budget. An
                // altered field cannot introduce arbitrary trigger decoders
                // on a worker. It returns to the original serial leaf.
                let result = resident.result.as_ref()?;
                if !result.axt_envelopes.is_empty()
                    || !result
                        .outputs
                        .iter()
                        .all(crate::block::payload::simple_network_success)
                {
                    return None;
                }
                let mut end = 0;
                let field = core::framed_field::<Option<BlockResult>>(tail, &mut end).ok()?;
                norito::codec::verify_exact_payload(&resident.result, field.bytes()).ok()?;
            }
        }
        let (bytes, value) = credit.charges.with(|| {
            let mut end = 0;
            let field = core::framed_field::<Option<BlockResult>>(tail, &mut end).ok()?;
            let bytes = tail.get(end.checked_sub(field.bytes().len())?..end)?;
            Some((bytes, field.decode_owned().ok()??))
        })?;
        Some(Self {
            bytes,
            value,
            credit,
        })
    }

    /// The generated walk has now reached and framed field two on the caller.
    /// Both slices borrow the same live, immutable input. Sibling positions
    /// have identical field, sequence and depth ceilings. Their remaining
    /// cumulative quotas can differ, so debit every active layer here. These
    /// are private workspace layers with no concurrent writers. On any miss,
    /// the ordinary leaf runs at this position with its exact remaining quota.
    pub(super) fn admit(self, bytes: &[u8]) -> Option<BlockResult> {
        let remaining = core::active_decode_limits_remaining()?;
        if !std::ptr::eq(self.bytes, bytes)
            || remaining.max_nesting_depth() < self.credit.limits.max_nesting_depth()
            || remaining.max_field_bytes() < self.credit.limits.max_field_bytes()
            || remaining.max_sequence_elements() < self.credit.limits.max_sequence_elements()
        {
            return None;
        }
        self.credit.charges.charge_to_active().ok()?;
        Some(self.value)
    }
}

/// Join before leaving the payload callback, including on failure. Neither
/// a worker failure nor its speculative quota can displace a payload error.
pub(super) fn alongside_payload<'a, R>(
    tail: &'a [u8],
    overlap: ResultOverlap<'_>,
    payload: impl FnOnce() -> R,
) -> (R, Option<Candidate<'a>>) {
    schedule(tail, overlap, payload, &WORKERS)
}

fn schedule<'a, R>(
    tail: &'a [u8],
    overlap: ResultOverlap<'_>,
    payload: impl FnOnce() -> R,
    workers: &AllocationBudget,
) -> (R, Option<Candidate<'a>>) {
    let Some(limits) = core::active_decode_limits_remaining() else {
        return (payload(), None);
    };
    let Some(credit) = ResultCredit::reserve(tail.len(), limits, workers) else {
        return (payload(), None);
    };
    let discriminant = chain_discriminant();
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn_scoped(scope, move || {
                Candidate::decode(tail, credit, discriminant, overlap)
            });
        let value = payload();
        let candidate = handle.ok().and_then(|worker| worker.join().ok()).flatten();
        (value, candidate)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use norito::codec::Encode;

    #[test]
    fn parent_result_shares_a_fixed_ceiling_until_admission_or_drop() {
        let layout = DecodeBudgetContext::allocation_layout().size();
        let workers = AllocationBudget::new(2 * layout);
        let limits = norito::canonical_decode_limits(32 * 1024 * 1024);
        let cutoff = SLOT_BYTES / 8;
        let one = ResultCredit::reserve(cutoff, limits, &workers).unwrap();
        assert_eq!(one.limits.max_total_allocated_bytes(), SLOT_BYTES);
        assert!(ResultCredit::reserve(cutoff + 1, limits, &workers).is_none());
        assert_eq!(workers.reserved_bytes(), layout);
        let two = ResultCredit::reserve(0, limits, &workers).unwrap();
        assert_eq!(workers.reserved_bytes(), 2 * layout);
        drop((one, two));

        let (bytes, framed) = result_field();
        let both = ResultCredit::reserve(cutoff + 1, limits, &workers).unwrap();
        assert_eq!(both.limits.max_total_allocated_bytes(), 2 * SLOT_BYTES);
        let candidate = Candidate::decode(
            &framed,
            both,
            chain_discriminant(),
            ResultOverlap::Checked(&framed, None),
        )
        .unwrap();
        assert!(ResultCredit::reserve(0, limits, &workers).is_none());
        let exact = candidate.bytes;
        let value = DecodeBudgetContext::new(limits).with(|| candidate.admit(exact));
        assert_eq!(value.encode(), bytes);
        assert_eq!(workers.reserved_bytes(), 0);
        let limited = DecodeLimits::new(10, 20, 30, SLOT_BYTES + 1, 40);
        let both = ResultCredit::reserve(cutoff + 1, limited, &workers).unwrap();
        assert_eq!(both.limits, limited);
        drop(both);
        assert_eq!(workers.reserved_bytes(), 0);
    }

    fn result_field() -> (Vec<u8>, Vec<u8>) {
        let mut result = BlockResult::default();
        result
            .outputs
            .push(crate::block::output_test_support::network(
                0,
                Ok(Vec::new()),
            ));
        let bytes = Some(result).encode();
        let mut framed = Vec::new();
        core::write_len_to_vec_with_flags(
            &mut framed,
            bytes.len() as u64,
            core::default_encode_flags(),
        );
        framed.extend_from_slice(&bytes);
        (bytes, framed)
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn parent_result_requires_exact_result_bytes_before_speculation() {
        let (bytes, framed) = result_field();
        let mut block = crate::block::output_test_support::proposal(1);
        let (result, used) = core::decode_field_canonical::<Option<BlockResult>>(&bytes).unwrap();
        assert_eq!(used, bytes.len());
        block.result = result;
        let budget = AllocationBudget::new(SharedSignedBlock::allocation_layout().size());
        let resident = SharedSignedBlock::try_new(block, &budget).unwrap();
        let limits = norito::canonical_decode_limits(1024 * 1024);
        let workers = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
        let candidate = |input: &[u8]| {
            Candidate::decode(
                input,
                ResultCredit::reserve(framed.len(), limits, &workers).unwrap(),
                chain_discriminant(),
                ResultOverlap::Compare(&resident),
            )
            .map(|r| r.value)
        };
        assert_eq!(candidate(&framed), resident.result);
        let mut other = resident.result.clone();
        other.as_mut().unwrap().committed_fragment_count = 1;
        let mut changed = framed[..framed.len() - bytes.len()].to_vec();
        changed.extend_from_slice(&other.encode());
        assert_eq!(changed.len(), framed.len());
        assert!(candidate(&changed).is_none());
        assert!(candidate(&framed[..framed.len() - 1]).is_none());
        drop(resident);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn parent_result_debits_the_same_original_quotas_only_at_the_result() {
        let (bytes, framed) = result_field();
        let mut input = vec![4, 5, 6, 7];
        input.extend_from_slice(&framed);
        let tail = after_payload(&input, &input[1..4]).unwrap();
        assert_eq!(tail, framed);
        let limits = norito::canonical_decode_limits(1024 * 1024);
        let serial = DecodeBudgetContext::new(limits);
        let expected = serial.with(|| {
            let mut end = 0;
            let field = core::framed_field::<Option<BlockResult>>(tail, &mut end).unwrap();
            assert_eq!(field.decode_owned().unwrap().encode(), bytes);
            core::active_decode_limits_remaining().unwrap()
        });
        assert!(expected.max_total_allocated_bytes() < limits.max_total_allocated_bytes());
        let parallel = DecodeBudgetContext::new(limits);
        parallel.with(|| {
            // Concurrent tests can use both process-wide slots. Exercise the
            // identical scheduler with a dedicated exact counter reservation.
            let workers = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
            let (payload, candidate) = schedule(
                tail,
                ResultOverlap::Checked(&framed, None),
                || {
                    assert_eq!(core::active_decode_limits_remaining(), Some(limits));
                    42
                },
                &workers,
            );
            assert_eq!(payload, 42);
            let (payload, busy) =
                schedule(tail, ResultOverlap::Checked(&framed, None), || 43, &workers);
            assert_eq!(payload, 43);
            assert!(busy.is_none());
            assert_eq!(core::active_decode_limits_remaining(), Some(limits));
            let mut end = 0;
            let field = core::framed_field::<Option<BlockResult>>(tail, &mut end).unwrap();
            let value = candidate.unwrap().admit(field.bytes()).unwrap();
            assert_eq!(Some(value).encode(), bytes);
            assert_eq!(core::active_decode_limits_remaining(), Some(expected));
        });
    }

    #[test]
    fn parent_result_rejects_other_slices_and_does_not_spend_on_a_quota_miss() {
        let (bytes, framed) = result_field();
        let limits = norito::canonical_decode_limits(1024 * 1024);
        let workers = AllocationBudget::new(DecodeBudgetContext::allocation_layout().size());
        let attempt = || {
            Candidate::decode(
                &framed,
                ResultCredit::reserve(framed.len(), limits, &workers).unwrap(),
                chain_discriminant(),
                ResultOverlap::Checked(&framed, None),
            )
            .unwrap()
        };
        let candidate = attempt();
        // A separate allocation with identical bytes cannot claim the field.
        DecodeBudgetContext::new(limits).with(|| {
            assert!(candidate.admit(&bytes).is_none());
            assert_eq!(core::active_decode_limits_remaining(), Some(limits));
        });
        let refused = DecodeLimits::new(
            limits.max_sequence_elements(),
            limits.max_field_bytes(),
            limits.max_total_elements(),
            0,
            limits.max_nesting_depth(),
        );
        let candidate = attempt();
        let exact = candidate.bytes;
        DecodeBudgetContext::new(refused).with(|| {
            assert!(candidate.admit(exact).is_none());
            assert_eq!(core::active_decode_limits_remaining(), Some(refused));
            assert!(core::decode_field_canonical::<Option<BlockResult>>(exact).is_err());
        });
        assert!(
            Candidate::decode(
                &framed[..framed.len() - 1],
                ResultCredit::reserve(framed.len(), limits, &workers).unwrap(),
                chain_discriminant(),
                ResultOverlap::Checked(&framed, None),
            )
            .is_none()
        );
    }
}
