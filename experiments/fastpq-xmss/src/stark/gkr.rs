//! One Keccak reduction over a virtual cube backed by the compact WHIR stack.

use fastpq_xmss_kernel::StackLayout;
use fiat_shamir_prover::ProverState;
use keccak_gkr::{Opening, Shape};
use pcs::stack_open::{RingSwitchClaim, RingSwitchOpen};
use primitives::{
    bit_fold::BitFold,
    bits::bit_transpose_64bytes,
    field::{F64, F192 as F, F192Unreduced},
    multilinear::eq_table_serial,
};

use super::wiring::{decode, encode};

/// Gather the two live intervals from the slot-major GKR block. The joint
/// opening includes every spare slot, so reflect the shared words back into
/// the virtual block before its GKR fold. Padding beyond the tail stays the
/// generator's zero-input trace, including its nonzero round-12 state.
pub(super) fn compact(
    layout: &StackLayout,
    shape: Shape,
    block: &mut [F64],
    tail_len: usize,
) -> Vec<F64> {
    let n = shape.n();
    let head_len = n / 2;
    let mut stack = vec![F64(0); 1 << layout.log];
    let mut tail = vec![F64(0); tail_len << shape.slot_log()];
    for (slot, row) in block.chunks_exact(n).take(shape.slots()).enumerate() {
        stack[slot * head_len..][..head_len].copy_from_slice(&row[..head_len]);
        tail[slot * tail_len..][..tail_len].copy_from_slice(&row[head_len..][..tail_len]);
    }
    layout.place_tail(&mut stack, &mut tail);
    for (slot, row) in block.chunks_exact_mut(n).enumerate().skip(shape.slots()) {
        row[..head_len].copy_from_slice(&stack[slot * head_len..][..head_len]);
        row[head_len..][..tail_len].copy_from_slice(&tail[slot * tail_len..][..tail_len]);
    }
    stack.truncate(layout.words());
    stack
}

/// Evaluate the 64 bit slices of just the tail at the terminal step and
/// slot point. Factor out the low eight coordinates to reuse the same
/// SIMD (or portable) bit fold across all slots and 256-word chunks.
fn tail_slices(block: &[F64], log_n: usize, log_tail: usize, point: &[F]) -> [F; 64] {
    const LOW: usize = 8;
    const CHUNK: usize = 1 << LOW;
    let n = 1 << log_n;
    let per_slot = 1 << (log_tail - LOW);
    let fold = BitFold::new(&eq_table_serial(&point[..LOW]));
    let high = eq_table_serial(&[&point[LOW..log_tail], &point[log_n..]].concat());
    let sums = parallel::fold_reduce(
        high.len(),
        || [F192Unreduced::ZERO; 64],
        |acc, i| {
            let start = (i / per_slot) * n + n / 2 + (i % per_slot) * CHUNK;
            let mut columns = [[0u8; 64]; CHUNK / 8];
            for (column, words) in columns
                .iter_mut()
                .zip(block[start..][..CHUNK].as_chunks::<8>().0)
            {
                let bytes = words.map(|word| word.0.to_le_bytes());
                bit_transpose_64bytes(bytes.as_flattened().try_into().unwrap(), column);
            }
            let mut bits = [F::ZERO; 64];
            fold.fold_columns(&columns, &mut bits);
            for (dst, bit) in acc.iter_mut().zip(bits) {
                *dst ^= high[i].mul_unreduced(bit);
            }
        },
        |mut a, b| {
            for (dst, src) in a.iter_mut().zip(b) {
                *dst ^= src;
            }
            a
        },
    );
    sums.map(|x| x.reduce())
}

/// The GKR has already sent the virtual slices. Bind only the tail slices
/// before the joint ring map. Both parties recover the head identically.
pub(super) fn opening(
    ps: &mut ProverState,
    layout: &StackLayout,
    logs: &[usize],
    block: &[F64],
    reduction: Opening,
) -> Option<RingSwitchOpen> {
    let tail = logs.get(1).map(|&log| {
        let slices = tail_slices(block, logs[0] + 1, log, &reduction.point);
        ps.add_scalars(&slices);
        slices.into_iter().map(encode).collect()
    });
    let local = layout
        .split_opening(
            reduction.point.into_iter().map(encode).collect(),
            reduction.slices.into_iter().map(encode).collect(),
            tail,
        )
        .ok()?;
    let claims = local
        .into_iter()
        .map(|(point, bits)| RingSwitchClaim {
            suffix_point: point.into_iter().map(decode).collect(),
            s_hat_v: Some(bits.into_iter().map(decode).collect()),
        })
        .collect();
    Some(RingSwitchOpen { offset: 0, claims })
}

#[cfg(test)]
mod tests {
    use keccak_gkr::Witness;
    use verifier::Digest;

    use super::*;
    use crate::stark::DEPTH;

    // Reference evaluation works directly on bits, independent of folding,
    // block placement and the head reconstruction identity.
    fn reference(words: &[F64], point: &[F]) -> Vec<F> {
        let mut result = vec![F::ZERO; 64];
        for (word, weight) in words.iter().zip(eq_table_serial(point)) {
            let mut bits = word.0;
            while bits != 0 {
                result[bits.trailing_zeros() as usize] += weight;
                bits &= bits - 1;
            }
        }
        result
    }

    #[test]
    fn virtual_gkr_slices_match_direct_evaluations_of_the_compact_commitment() {
        for h in [11, 12, 13] {
            let logs = [h, 10];
            let stack = StackLayout::new(&logs).unwrap();
            let shape = Shape::new(2 << h, DEPTH);
            let mut inputs = vec![[0u64; 25]; (1 << h) + 833];
            for (i, state) in inputs.iter_mut().enumerate() {
                state[0] = i as u64 + 1;
                state[24] = (i as u64).rotate_left(49);
            }
            let mut storage = primitives::uninit_vec::<F64>(1 << shape.stack_log());
            drop(Witness::generate(shape, &inputs, &mut storage));
            // SAFETY: generate initializes the full block including padding.
            let mut block = unsafe { primitives::assume_init_vec(storage) };
            let held = compact(&stack, shape, &mut block, 1024);
            assert_eq!(held.len(), stack.words());
            let point: Vec<_> = (0..shape.stack_log())
                .map(|i| F::new(3 + i as u64, 17, 5))
                .collect();
            let slices = reference(&block, &point);
            let mut ps = ProverState::new(Digest([1; 32]).words(), Digest([2; 32]).words());
            let ring = opening(&mut ps, &stack, &logs, &block, Opening { point, slices }).unwrap();
            assert_eq!(ps.into_proof().len(), 64 * 24);
            assert_eq!(ring.offset, 0);
            assert_eq!(ring.claims.len(), 2);
            for claim in ring.claims {
                assert_eq!(claim.suffix_point.len(), stack.log);
                assert_eq!(
                    claim.s_hat_v.unwrap(),
                    reference(&held, &claim.suffix_point)
                );
            }
        }
    }
}
