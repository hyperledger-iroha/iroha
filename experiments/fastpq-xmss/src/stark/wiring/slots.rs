//! Open a random linear combination of the vote projections. After the
//! vote point has been fixed there are only nine slot variables left.

use fastpq_xmss_kernel::{Transcript, VerifierError, WiringClaims};
use fiat_shamir_prover::ProverState;
use keccak_gkr::{OutputClaim, Shape};
use primitives::{
    bits::bit_transpose_64bytes,
    multilinear::{eq_table_serial, interp},
};
use rayon::prelude::*;

use super::{
    Circuit, F, GROUP_BITS, GROUPS, LOCAL, STRIDE, State, circuit::BITS, column, decode, encode,
};

const SLOT_LOG: usize = STRIDE.ilog2() as usize;

fn subset(weights: &[F]) -> [F; 256] {
    let mut table = [F::ZERO; 256];
    for mask in 1..1usize << weights.len() {
        table[mask] = table[mask & (mask - 1)] + weights[mask.trailing_zeros() as usize];
    }
    table
}

/// Evaluate every slot bit at the vote point. Eight votes at a time are
/// transposed, then a subset lookup accumulates their field weights. This
/// uses the pinned SIMD kernels where available and a portable fallback.
fn at_blocks(states: &[State], eq: &[F], padding: State) -> Vec<F> {
    let count = eq.len();
    debug_assert_eq!(states.len(), count * STRIDE);
    let tables: Vec<_> = eq[..count].chunks(8).map(subset).collect();
    let mut out = vec![F::ZERO; STRIDE * BITS];
    out.par_chunks_exact_mut(BITS)
        .enumerate()
        .for_each(|(slot, dst)| {
            let mut skipped = F::ZERO;
            for (group, table) in tables.iter().enumerate() {
                let first = group * 8;
                let votes = (count - first).min(8);
                // Most shared path suffixes are entire groups of padding.
                // Accumulate their common state once, including Keccak(0).
                if (0..votes).all(|v| states[slot * count + first + v] == padding) {
                    skipped += table[(1 << votes) - 1];
                    continue;
                }
                for (lane, target) in dst.as_chunks_mut::<64>().0.iter_mut().enumerate() {
                    let mut bytes = [0; 64];
                    for (v, word) in bytes
                        .as_chunks_mut::<8>()
                        .0
                        .iter_mut()
                        .take(votes)
                        .enumerate()
                    {
                        *word = states[slot * count + first + v][lane].to_le_bytes();
                    }
                    if bytes == [0; 64] {
                        continue;
                    }
                    let mut indices = [0; 64];
                    bit_transpose_64bytes(&bytes, &mut indices);
                    for (value, mask) in target.iter_mut().zip(indices) {
                        *value += table[mask as usize];
                    }
                }
            }
            if skipped != F::ZERO {
                for (lane, mut word) in padding.into_iter().enumerate() {
                    while word != 0 {
                        dst[64 * lane + word.trailing_zeros() as usize] += skipped;
                        word &= word - 1;
                    }
                }
            }
        });
    out
}

fn dot(a: &[F], b: &[F]) -> F {
    a.iter().zip(b).map(|(&a, &b)| a * b).sum()
}

/// Bind the high slot variable first, keeping each half contiguous.
fn coefficients(weights: &[F], bits: &[F]) -> [F; 2] {
    let half = weights.len() / 2;
    let (a, b) = weights.split_at(half);
    let (x, y) = bits.split_at(half);
    let mut g = [F::ZERO; 2];
    for i in 0..half {
        g[0] += a[i] * x[i];
        g[1] += (a[i] + b[i]) * (x[i] + y[i]);
    }
    g
}

fn bind(v: &mut Vec<F>, r: F) {
    let half = v.len() / 2;
    for i in 0..half {
        v[i] = interp(v[i], v[i + half], r);
    }
    v.truncate(half);
}

pub(super) fn prove(
    ps: &mut ProverState,
    shape: Shape,
    circuit: &Circuit,
    votes: Vec<F>,
    mix: &[F],
    x: &[State],
    y: &[State],
) -> OutputClaim {
    let (blocks, high) = votes.split_at(votes.len() - GROUP_BITS);
    let eq = eq_table_serial(blocks);
    let groups = eq_table_serial(high);
    let mut padding = [0; 25];
    primitives::hash::keccak_f(&mut padding);
    let mut bits = [at_blocks(x, &eq, [0; 25]), at_blocks(y, &eq, padding)];
    // The vote point's high coordinates weight each local copy of the
    // circuit. No bit claim is made on the tail or the virtual fourth copy.
    let mut weights = circuit.weights(mix, None).map(|local| {
        let mut weights = vec![F::ZERO; STRIDE * BITS];
        for (i, &weight) in groups[..GROUPS].iter().enumerate() {
            for (row, terms) in local.as_chunks::<BITS>().0.iter().enumerate() {
                let chunk = &mut weights[column(i, row) * BITS..][..BITS];
                for (dest, &term) in chunk.iter_mut().zip(terms) {
                    *dest = weight * term;
                }
            }
        }
        weights
    });
    let mut instance = Vec::with_capacity(shape.n_log());
    for _ in 0..SLOT_LOG {
        let a = coefficients(&weights[0], &bits[0]);
        let b = coefficients(&weights[1], &bits[1]);
        ps.add_scalars(&[a[0] + b[0], a[1] + b[1]]);
        let r = ps.sample();
        instance.push(r);
        for v in weights.iter_mut().chain(bits.iter_mut()) {
            bind(v, r);
        }
    }
    instance.reverse();
    let instance = [blocks, &instance].concat();
    let [mut block_weights, weights] = weights;
    let input = dot(&block_weights, &bits[0]);
    let value = dot(&weights, &bits[1]);
    ps.add_scalars(&[input, value]);
    block_weights.resize(64 << shape.slot_log(), F::ZERO);
    OutputClaim {
        instance,
        weights,
        value,
        block_weights,
    }
}

pub(super) fn verify(
    tr: &mut Transcript<'_>,
    circuit: &Circuit,
    votes: Vec<F>,
    projections: &[F],
    mix: &[F],
) -> Result<WiringClaims, VerifierError> {
    let mut claim = dot(projections, mix);
    let mut instance = Vec::with_capacity(SLOT_LOG + votes.len());
    for _ in 0..SLOT_LOG {
        let g0 = decode(tr.next_scalar()?);
        let g2 = decode(tr.next_scalar()?);
        let r = decode(tr.sample());
        // g(0) + g(1) = g1 + g2 in characteristic two.
        claim = g0 + r * (claim + g2 + r * g2);
        instance.push(r);
    }
    let input = tr.next_scalar()?;
    let output = tr.next_scalar()?;
    if claim != decode(input) + decode(output) {
        return Err(VerifierError::KeccakOpening);
    }
    instance.reverse();
    let (blocks, high) = votes.split_at(votes.len() - GROUP_BITS);
    let groups = eq_table_serial(high);
    let slots = eq_table_serial(&instance);
    let mut local = [F::ZERO; LOCAL];
    for (i, &weight) in groups[..GROUPS].iter().enumerate() {
        for (row, dest) in local.iter_mut().enumerate() {
            *dest += weight * slots[column(i, row)];
        }
    }
    let [wx, wy] = circuit.weights(mix, Some(&local));
    let instance = [blocks, &instance].concat();
    Ok((
        instance.into_iter().map(encode).collect(),
        wx.into_iter().map(encode).collect(),
        input,
        wy.into_iter().map(encode).collect(),
        output,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_groups_have_the_exact_bit_evaluations() {
        let mut padding = [0; 25];
        primitives::hash::keccak_f(&mut padding);
        for count in [2, 16] {
            let eq = (1..=count)
                .map(|i| F::new(i as u64, 3, 5))
                .collect::<Vec<_>>();
            let mut states = vec![padding; count * STRIDE];
            states[3 * count + 1][19] ^= 0x101;
            states[7 * count + 1] = [0; 25];
            let bits = at_blocks(&states, &eq, padding);
            for row in [0, 3, 7] {
                for bit in 0..BITS {
                    let mut expected = F::ZERO;
                    for (i, &w) in eq.iter().enumerate() {
                        if states[row * count + i][bit / 64] >> (bit % 64) & 1 != 0 {
                            expected += w;
                        }
                    }
                    assert_eq!(bits[row * BITS + bit], expected);
                }
            }
        }
    }
}
