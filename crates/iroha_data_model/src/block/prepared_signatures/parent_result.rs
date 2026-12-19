//! Overlap the two large owning leaves of a previously checked parent.
//!
//! An ordinary read has already admitted this exact simple transfer frame.
//! The prepared read still decodes every byte. Only its result leaf is
//! independent of the payload's registry, signatures and funded children.
//! The record walk remains the sole owner of order, errors and admission.

use std::sync::LazyLock;

use super::{AllocationBudget, BlockResult};
use crate::account::address::{ChainDiscriminantGuard, chain_discriminant};
use norito::core::{self, DecodeBudgetContext, DecodeFlagsGuard, DecodeLimits};

// One temporary counter per running worker, across all stores. An optional
// worker cannot consume the original reader's pool or wait for capacity.
static WORKERS: LazyLock<AllocationBudget> =
    LazyLock::new(|| AllocationBudget::new(2 * DecodeBudgetContext::allocation_layout().size()));

pub(super) fn after_payload<'a>(input: &'a [u8], payload: &[u8]) -> Option<&'a [u8]> {
    let start = payload.as_ptr().addr().checked_sub(input.as_ptr().addr())?;
    input.get(start.checked_add(payload.len())?..)
}

pub(super) struct Candidate<'a> {
    bytes: &'a [u8],
    value: BlockResult,
    limits: DecodeLimits,
    charges: DecodeBudgetContext,
}

impl<'a> Candidate<'a> {
    fn decode(
        tail: &'a [u8],
        limits: DecodeLimits,
        charges: DecodeBudgetContext,
        discriminant: u16,
    ) -> Option<Self> {
        let _discriminant = ChainDiscriminantGuard::enter(discriminant);
        let _flags = DecodeFlagsGuard::enter(core::default_encode_flags());
        let (bytes, value) = charges.with(|| {
            let mut end = 0;
            let field = core::framed_field::<Option<BlockResult>>(tail, &mut end).ok()?;
            let bytes = tail.get(end.checked_sub(field.bytes().len())?..end)?;
            Some((bytes, field.decode_owned().ok()??))
        })?;
        Some(Self {
            bytes,
            value,
            limits,
            charges,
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
            || remaining.max_nesting_depth() < self.limits.max_nesting_depth()
            || remaining.max_field_bytes() < self.limits.max_field_bytes()
            || remaining.max_sequence_elements() < self.limits.max_sequence_elements()
        {
            return None;
        }
        self.charges.charge_to_active().ok()?;
        Some(self.value)
    }
}

/// Join before leaving the payload callback, including on failure. Neither
/// a worker failure nor its speculative quota can displace a payload error.
pub(super) fn alongside_payload<R>(
    tail: &[u8],
    payload: impl FnOnce() -> R,
) -> (R, Option<Candidate<'_>>) {
    let Some(limits) = core::active_decode_limits_remaining() else {
        return (payload(), None);
    };
    let Ok(charges) = DecodeBudgetContext::try_new_owned(limits, &WORKERS) else {
        return (payload(), None);
    };
    let discriminant = chain_discriminant();
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn_scoped(scope, move || {
                Candidate::decode(tail, limits, charges, discriminant)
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
            let (payload, candidate) = alongside_payload(tail, || {
                assert_eq!(core::active_decode_limits_remaining(), Some(limits));
                42
            });
            assert_eq!(payload, 42);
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
        let attempt = || {
            Candidate::decode(
                &framed,
                limits,
                DecodeBudgetContext::new(limits),
                chain_discriminant(),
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
                limits,
                DecodeBudgetContext::new(limits),
                chain_discriminant(),
            )
            .is_none()
        );
    }
}
