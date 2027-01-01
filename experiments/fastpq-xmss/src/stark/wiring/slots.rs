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

use super::{Circuit, F, GROUP_BITS, GROUPS, LOCAL, STRIDE, State, circuit::BITS, decode, encode};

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
fn at_blocks(states: &[State], eq: &[F]) -> Vec<F> {
    let count = eq.len();
    debug_assert_eq!(states.len(), count * STRIDE);
    let tables: Vec<_> = eq[..count].chunks(8).map(subset).collect();
    let mut out = vec![F::ZERO; STRIDE * BITS];
    out.par_chunks_exact_mut(BITS)
        .enumerate()
        .for_each(|(slot, dst)| {
            for (group, table) in tables.iter().enumerate() {
                let first = group * 8;
                let votes = (count - first).min(8);
                for (lane, target) in dst.as_chunks_mut::<64>().0.iter_mut().enumerate() {
                    let mut bytes = [0; 64];
                    for (v, word) in bytes
                        .as_chunks_mut::<8>()
                        .0
                        .iter_mut()
                        .take(votes)
                        .enumerate()
                    {
                        *word = states[(first + v) * STRIDE + slot][lane].to_le_bytes();
                    }
                    let mut indices = [0; 64];
                    bit_transpose_64bytes(&bytes, &mut indices);
                    for (value, mask) in target.iter_mut().zip(indices) {
                        *value += table[mask as usize];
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
    let mut bits = [at_blocks(x, &eq), at_blocks(y, &eq)];
    // The vote point's high coordinates weight each local copy of the
    // circuit. No bit claim is made on the tail or the virtual fourth copy.
    let mut weights = circuit.weights(mix, None).map(|local| {
        let mut weights = vec![F::ZERO; STRIDE * BITS];
        for (i, &weight) in groups[..GROUPS].iter().enumerate() {
            let chunk = &mut weights[i * LOCAL * BITS..][..LOCAL * BITS];
            for (dest, &term) in chunk.iter_mut().zip(&local) {
                *dest = weight * term;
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
    instance.extend_from_slice(blocks);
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
    for (chunk, &weight) in slots.as_chunks::<LOCAL>().0.iter().zip(&groups[..GROUPS]) {
        for (dest, &term) in local.iter_mut().zip(chunk) {
            *dest += weight * term;
        }
    }
    let [wx, wy] = circuit.weights(mix, Some(&local));
    instance.extend_from_slice(blocks);
    Ok((
        instance.into_iter().map(encode).collect(),
        wx.into_iter().map(encode).collect(),
        input,
        wy.into_iter().map(encode).collect(),
        output,
    ))
}
