//! Open the vote projections against a dense Keccak trace. The low
//! coordinates bind the offset within a column, then the high nine
//! coordinates bind the column. These divisions only affect prover work.

use fastpq_xmss_kernel::{Transcript, VerifierError, WiringClaims};
use fiat_shamir_prover::ProverState;
use keccak_gkr::{OutputClaim, Shape};
use primitives::{
    bits::bit_transpose_64bytes,
    multilinear::{eq_table_serial, interp},
};
use rayon::prelude::*;

use super::{
    Circuit, F, LOCAL, Layout, STRIDE, State, byte_dot, circuit::BITS, decode, encode, offset,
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

/// For a row R overlapping column h, let t denote the low coordinates.
/// The two polynomials are the rank weight (zero outside the overlap)
/// and the row's bit coefficients dotted with X and Y at h*B + t.
/// The latter must cover the entire column, including both neighbors.
struct Fragment {
    row: usize,
    column: usize,
    selector: Vec<F>,
    values: Vec<F>,
}

fn fragments(
    layout: &Layout,
    votes: &[F],
    weights: &[Vec<F>; 2],
    states: [&[State]; 2],
) -> Vec<Fragment> {
    let ranks = eq_table_serial(votes);
    let width = states[0].len() / STRIDE;
    (0..LOCAL)
        .into_par_iter()
        .flat_map_iter(|row| {
            let run = layout.interval(row);
            if run.is_empty() {
                return Vec::new();
            }
            let first = run.start / width;
            let end = run.end.div_ceil(width);
            let span = first * width..end * width;
            let mut values = vec![F::ZERO; span.len()];
            for (w, states) in weights.iter().zip(states) {
                byte_dot::compress(&w[row * BITS..][..BITS], &states[span.clone()], &mut values);
            }
            (first..end)
                .map(|column| {
                    let offset = column * width;
                    let lo = run.start.max(offset);
                    let hi = run.end.min(offset + width);
                    let mut selector = vec![F::ZERO; width];
                    selector[lo - offset..hi - offset]
                        .copy_from_slice(&ranks[lo - run.start..hi - run.start]);
                    let start = offset - span.start;
                    Fragment {
                        row,
                        column,
                        selector,
                        values: values[start..start + width].to_vec(),
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(super) fn prove(
    ps: &mut ProverState,
    shape: Shape,
    circuit: &Circuit,
    layout: &Layout,
    votes: Vec<F>,
    mix: &[F],
    states: [&[State]; 2],
) -> OutputClaim {
    let local = circuit.weights(mix, None);
    let mut pieces = fragments(layout, &votes, &local, states);
    let mut instance = Vec::with_capacity(shape.n_log());
    // Low coordinates. Reduce scalar products of rank weights and
    // compressed column values before expanding individual state bits.
    for _ in SLOT_LOG..shape.n_log() {
        let g = pieces
            .par_iter()
            .map(|p| coefficients(&p.selector, &p.values))
            .reduce(|| [F::ZERO; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
        ps.add_scalars(&g);
        let r = ps.sample();
        instance.push(r);
        pieces.par_iter_mut().for_each(|p| {
            bind(&mut p.selector, r);
            bind(&mut p.values, r);
        });
    }
    instance.reverse();
    let eq = eq_table_serial(&instance);
    let mut padding = [0; 25];
    primitives::hash::keccak_f(&mut padding);
    let mut bits = [
        at_blocks(states[0], &eq, [0; 25]),
        at_blocks(states[1], &eq, padding),
    ];
    // At the low point, each physical column can receive contributions
    // from multiple logical rows. They add before the high-coordinate check.
    let mut weights = local.map(|local| {
        let mut weights = vec![F::ZERO; STRIDE * BITS];
        for p in &pieces {
            let chunk = &mut weights[p.column * BITS..][..BITS];
            for (dest, &term) in chunk.iter_mut().zip(&local[p.row * BITS..][..BITS]) {
                *dest += p.selector[0] * term;
            }
        }
        weights
    });
    drop(pieces);
    let low = instance.len();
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
    instance[low..].reverse();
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
    layout: &Layout,
    log_n: usize,
    votes: Vec<F>,
    projections: &[F],
    mix: &[F],
) -> Result<WiringClaims, VerifierError> {
    let mut claim = dot(projections, mix);
    let mut instance = Vec::with_capacity(log_n);
    for count in [log_n - SLOT_LOG, SLOT_LOG] {
        let start = instance.len();
        for _ in 0..count {
            let g0 = decode(tr.next_scalar()?);
            let g2 = decode(tr.next_scalar()?);
            let r = decode(tr.sample());
            // g(0) + g(1) = g1 + g2 in characteristic two.
            claim = g0 + r * (claim + g2 + r * g2);
            instance.push(r);
        }
        instance[start..].reverse();
    }
    let input = tr.next_scalar()?;
    let output = tr.next_scalar()?;
    if claim != decode(input) + decode(output) {
        return Err(VerifierError::KeccakOpening);
    }
    // Compute the complete shifted rank selector directly at the final
    // point. No fragments, rank tables or per-signature reads are needed.
    let local: [F; LOCAL] = std::array::from_fn(|row| {
        let run = layout.interval(row);
        offset::weight(&votes, &instance, run.start, run.len())
    });
    let [wx, wy] = circuit.weights(mix, Some(&local));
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
    fn adjacent_partial_rows_share_columns_without_sharing_rank_weights() {
        use crate::stark::Statement;
        let mut widths = [1; 32];
        widths[0] = 15;
        let layout = Layout::new(&Statement {
            count: 15,
            root: [0; 32],
            widths,
        })
        .unwrap();
        let n = layout.shape().n();
        let width = n / STRIDE;
        let votes: Vec<_> = (2..6).map(|i| F::new(i, 1, 3)).collect();
        let ranks = eq_table_serial(&votes);
        let mut x = vec![[0; 25]; n];
        let mut y = x.clone();
        for i in 0..n {
            x[i][0] = (i & 1) as u64;
            y[i][24] = (((i >> 1) & 1) as u64) << 63;
        }
        let mut weights = [vec![F::ZERO; LOCAL * BITS], vec![F::ZERO; LOCAL * BITS]];
        for row in 0..LOCAL {
            weights[0][row * BITS] = F::new(row as u64, 2, 3);
            weights[1][(row + 1) * BITS - 1] = F::new(4, row as u64, 5);
        }
        let parts = fragments(&layout, &votes, &weights, [&x, &y]);
        let mut hits = vec![0; n];
        let mut occupancy = [0; STRIDE];
        for p in parts {
            occupancy[p.column] += 1;
            let run = layout.interval(p.row);
            for t in 0..width {
                let pos = p.column * width + t;
                let mut value = F::ZERO;
                if pos & 1 != 0 {
                    value += weights[0][p.row * BITS];
                }
                if pos & 2 != 0 {
                    value += weights[1][(p.row + 1) * BITS - 1];
                }
                assert_eq!(p.values[t], value);
                let selector = if run.contains(&pos) {
                    hits[pos] += 1;
                    ranks[pos - run.start]
                } else {
                    F::ZERO
                };
                assert_eq!(p.selector[t], selector);
            }
        }
        assert!(occupancy.iter().any(|&k| k > 2));
        assert!(hits[..layout.written()].iter().all(|&v| v == 1));
        assert!(hits[layout.written()..].iter().all(|&v| v == 0));
    }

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
