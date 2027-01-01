//! Open the vote projections against a dense Keccak trace. The low
//! coordinates bind the offset within a column, then up to nine high
//! coordinates bind the column. Both parties derive the same fold order.

use fastpq_xmss_kernel::{Transcript, VerifierError, WiringClaims};
#[cfg(feature = "prover")]
use fiat_shamir_prover::ProverState;
#[cfg(feature = "prover")]
use keccak_gkr::{OutputClaim, Shape};
#[cfg(feature = "prover")]
use primitives::{
    bits::bit_transpose_64bytes,
    multilinear::{eq_table_serial, interp},
};
#[cfg(feature = "prover")]
use rayon::prelude::*;

use super::{Circuit, F, LOCAL, Layout, STRIDE, decode, domains, encode, offset};
#[cfg(feature = "prover")]
use super::{DEPTH, State, byte_dot, circuit::BITS};

/// Balance the dimensions on small traces. At most 512 columns keep the
/// expanded bit matrices bounded. Every domain spans whole columns.
fn column_log(log_n: usize) -> usize {
    (log_n / 2).min(STRIDE.ilog2() as usize)
}

#[cfg(feature = "prover")]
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
#[cfg(feature = "prover")]
fn at_blocks(states: &[State], eq: &[F], padding: State, columns: usize) -> Vec<F> {
    let count = eq.len();
    // Only committed columns have a Keccak image. The omitted suffix
    // projects to zero for both X and Y, including at non-Boolean points.
    debug_assert!(states.len() <= count * columns && states.len().is_multiple_of(count));
    let tables: Vec<_> = eq[..count].chunks(8).map(subset).collect();
    let mut out = vec![F::ZERO; columns * BITS];
    out[..states.len() / count * BITS]
        .par_chunks_exact_mut(BITS)
        .enumerate()
        .for_each(|(slot, dst)| {
            let mut skipped = F::ZERO;
            for (group, table) in tables.iter().enumerate() {
                let first = group * 8;
                let votes = (count - first).min(8);
                // The last physical domain can contain complete padding groups.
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

/// Each round pairs consecutive groups of `stride` elements. Within
/// columns the groups are two halves. Across columns they are adjacent
/// 1,600-bit rows, so a domain collapses before it mixes with its neighbor.
#[cfg(feature = "prover")]
fn coefficients(weights: &[F], bits: &[F], stride: usize) -> [F; 2] {
    let mut g = [F::ZERO; 2];
    for (w, values) in weights
        .chunks_exact(2 * stride)
        .zip(bits.chunks_exact(2 * stride))
    {
        let (a, b) = w.split_at(stride);
        let (x, y) = values.split_at(stride);
        for i in 0..stride {
            g[0] += a[i] * x[i];
            g[1] += (a[i] + b[i]) * (x[i] + y[i]);
        }
    }
    g
}

#[cfg(feature = "prover")]
fn bind(v: &mut Vec<F>, r: F, stride: usize) {
    for row in 0..v.len() / (2 * stride) {
        let src = row * 2 * stride;
        for i in 0..stride {
            v[row * stride + i] = interp(v[src + i], v[src + stride + i], r);
        }
    }
    v.truncate(v.len() / 2);
}

/// For a row R overlapping column h, let t denote the low coordinates.
/// The two polynomials are the rank weight (zero outside the overlap)
/// and the row's bit coefficients dotted with X and Y at h*B + t.
/// The latter must cover the entire column, including both neighbors.
#[cfg(feature = "prover")]
struct Fragment {
    row: usize,
    column: usize,
    selector: Vec<F>,
    values: Vec<F>,
}

#[cfg(feature = "prover")]
fn fragments(
    layout: &Layout,
    votes: &[F],
    weights: &[Vec<F>; 2],
    states: [&[State]; 2],
) -> Vec<Fragment> {
    let ranks = eq_table_serial(votes);
    let width = 1 << (layout.log_n() - column_log(layout.log_n()));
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

#[cfg(feature = "prover")]
pub(super) fn prove(
    ps: &mut ProverState,
    circuit: &Circuit,
    layout: &Layout,
    votes: Vec<F>,
    mix: &[F],
    states: [&[State]; 2],
) -> Vec<OutputClaim> {
    let local = circuit.weights(mix, None);
    let mut pieces = fragments(layout, &votes, &local, states);
    let mut instance = Vec::with_capacity(layout.log_n());
    // Low coordinates. Reduce scalar products of rank weights and
    // compressed column values before expanding individual state bits.
    let high = column_log(layout.log_n());
    let columns = 1 << high;
    for _ in high..layout.log_n() {
        let g = pieces
            .par_iter()
            .map(|p| coefficients(&p.selector, &p.values, p.values.len() / 2))
            .reduce(|| [F::ZERO; 2], |a, b| [a[0] + b[0], a[1] + b[1]]);
        ps.add_scalars(&g);
        let r = ps.sample();
        instance.push(r);
        pieces.par_iter_mut().for_each(|p| {
            let stride = p.values.len() / 2;
            bind(&mut p.selector, r, stride);
            bind(&mut p.values, r, stride);
        });
    }
    instance.reverse();
    let eq = eq_table_serial(&instance);
    let mut padding = [0; 25];
    primitives::hash::keccak_f(&mut padding);
    let mut bits = [
        at_blocks(states[0], &eq, [0; 25], columns),
        at_blocks(states[1], &eq, padding, columns),
    ];
    // At the low point, each physical column can receive contributions
    // from multiple logical rows. They add before the high-coordinate check.
    let mut weights = local.map(|local| {
        let mut weights = vec![F::ZERO; columns * BITS];
        for p in &pieces {
            let chunk = &mut weights[p.column * BITS..][..BITS];
            for (dest, &term) in chunk.iter_mut().zip(&local[p.row * BITS..][..BITS]) {
                *dest += p.selector[0] * term;
            }
        }
        weights
    });
    drop(pieces);
    // Save only two weighted state vectors per domain. After binding
    // log2(size) low coordinates, its states have reduced to one row.
    let mut reduced = vec![[Vec::new(), Vec::new()]; layout.domains.len()];
    for round in 0..=high {
        let mut start = 0;
        for (saved, &size) in reduced.iter_mut().zip(&layout.domains) {
            if size == 1 << instance.len() {
                let index = (start / size) * BITS;
                for side in 0..2 {
                    saved[side].extend_from_slice(&bits[side][index..index + BITS]);
                }
            }
            start += size;
        }
        if round == high {
            break;
        }
        let a = coefficients(&weights[0], &bits[0], BITS);
        let b = coefficients(&weights[1], &bits[1], BITS);
        ps.add_scalars(&[a[0] + b[0], a[1] + b[1]]);
        let r = ps.sample();
        instance.push(r);
        for v in weights.iter_mut().chain(bits.iter_mut()) {
            bind(v, r, BITS);
        }
    }
    let [wx, wy] = weights;
    let mut claims = Vec::with_capacity(layout.domains.len());
    for (&size, [x, y]) in layout.domains.iter().zip(reduced) {
        let shape = Shape::new(size, DEPTH);
        debug_assert_eq!(x.len(), BITS);
        debug_assert_eq!(y.len(), BITS);
        let input = dot(&wx, &x);
        let value = dot(&wy, &y);
        ps.add_scalars(&[input, value]);
        let mut block_weights = wx.clone();
        block_weights.resize(64 << shape.slot_log(), F::ZERO);
        claims.push(OutputClaim {
            instance: instance[..shape.n_log()].to_vec(),
            weights: wy.clone(),
            value,
            block_weights,
        });
    }
    claims
}

pub(super) fn verify(
    tr: &mut Transcript<'_>,
    circuit: &Circuit,
    layout: &Layout,
    votes: Vec<F>,
    projections: &[F],
    mix: &[F],
) -> Result<Vec<WiringClaims>, VerifierError> {
    let log_n = layout.log_n();
    let mut claim = dot(projections, mix);
    let mut instance = Vec::with_capacity(log_n);
    for _ in 0..log_n {
        let g0 = decode(tr.next_scalar()?);
        let g2 = decode(tr.next_scalar()?);
        let r = decode(tr.sample());
        // g(0) + g(1) = g1 + g2 in characteristic two.
        claim = g0 + r * (claim + g2 + r * g2);
        instance.push(r);
    }
    // The low coordinates were bound high-to-low, followed by the
    // column coordinates low-to-high.
    instance[..log_n - column_log(log_n)].reverse();
    // Compute the complete shifted rank selector directly at the final
    // point. No fragments, rank tables or per-signature reads are needed.
    let local: [F; LOCAL] = std::array::from_fn(|row| {
        let run = layout.interval(row);
        offset::weight(&votes, &instance, run.start, run.len())
    });
    let [wx, wy] = circuit.weights(mix, Some(&local));
    // The global multilinear evaluation is the sum of the two local
    // evaluations times their high-bit selectors. Bind all local claims
    // before either Keccak reduction draws its first challenge.
    let mut claims = Vec::with_capacity(layout.domains.len());
    let mut start = 0;
    for &size in &layout.domains {
        let log = size.ilog2() as usize;
        let input = tr.next_scalar()?;
        let output = tr.next_scalar()?;
        claim += domains::selector(&instance, start, log) * (decode(input) + decode(output));
        claims.push((
            instance[..log].iter().copied().map(encode).collect(),
            wx.iter().copied().map(encode).collect(),
            input,
            wy.iter().copied().map(encode).collect(),
            output,
        ));
        start += size;
    }
    if claim != F::ZERO {
        return Err(VerifierError::KeccakOpening);
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_columns_fold_into_independent_domain_evaluations() {
        for written in [1024usize, 2961, 39500] {
            let sizes = domains::plan(written);
            let n = written.next_power_of_two();
            let log = n.ilog2() as usize;
            let point: Vec<_> = (0..log).map(|i| F::new(i as u64 + 2, 4, 9)).collect();
            let low = log - column_log(log);
            let mut padding = [0; 25];
            primitives::hash::keccak_f(&mut padding);
            let mut states = vec![padding; sizes.iter().sum()];
            for (i, state) in states[..written].iter_mut().enumerate() {
                state[0] = (i as u64).wrapping_mul(37);
            }
            let mut bits = at_blocks(&states, &eq_table_serial(&point[..low]), padding, n >> low);
            let mut expected = F::ZERO;
            let mut start = 0;
            let bit = 5;
            for size in sizes {
                let k = size.ilog2() as usize;
                let weights = eq_table_serial(&point[..k]);
                let local: F = weights
                    .iter()
                    .zip(&states[start..start + size])
                    .filter(|(_, state)| state[0] >> bit & 1 == 1)
                    .map(|(&w, _)| w)
                    .sum();
                let mut copy = bits.clone();
                for &r in &point[low..k] {
                    bind(&mut copy, r, BITS);
                }
                assert_eq!(copy[(start >> k) * BITS + bit], local);
                expected += domains::selector(&point, start, k) * local;
                start += size;
            }
            for &r in &point[low..] {
                bind(&mut bits, r, BITS);
            }
            assert_eq!(bits[bit], expected);
        }
    }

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
        let n = 1 << layout.log_n();
        let width = n >> column_log(layout.log_n());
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
            let bits = at_blocks(&states, &eq, padding, STRIDE);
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
