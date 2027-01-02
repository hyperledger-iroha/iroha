//! Step sumcheck with one analytic contribution for the constant Keccak suffix.

use fiat_shamir_prover::ProverState;
use primitives::{
    field::{F192 as F, F192Unreduced as Wide},
    multilinear::{eq_table, interp},
};

use crate::{open::rows_and_sums, protocol::Claim};

const LOW: usize = 9;
const BLOCK: usize = 1 << LOW;

/// The two products per step have weights that factor across a block boundary.
/// Keep the arbitrary 16 pack coefficients in the low factor of the first one.
/// Every omitted block has the same two values at all steps, so until the low
/// bits are bound it contributes only to the constant term of each round.
pub(crate) fn sumcheck(
    ps: &mut ProverState,
    claim: &Claim,
    instance: &[F],
    sums: impl Fn(usize) -> [F; 2] + Sync,
    live: usize,
    pad: [F; 2],
) -> ([F; 2], Vec<F>) {
    let log = instance.len();
    let n = 1 << log;
    assert!(live > 0 && live <= n && live.is_multiple_of(BLOCK));
    let blocks = live / BLOCK;
    let pack = &claim.point[..log - 4];
    let local = eq_table(&pack[..LOW - 4]);
    let mut low: Vec<_> = eq_table(&instance[..LOW])
        .into_iter()
        .enumerate()
        .map(|(i, w)| [claim.mu[i % 16] * local[i / 16], w])
        .collect();
    let high: Vec<_> = eq_table(&pack[LOW - 4..])
        .into_iter()
        .zip(eq_table(&instance[LOW..]))
        .map(|(x, y)| [x, y])
        .collect();
    let padding: [F; 2] =
        std::array::from_fn(|k| pad[k] * high[blocks..].iter().map(|w| w[k]).sum::<F>());

    // Stream the first round without constructing an n-row table. Each
    // block's two high weights multiply its accumulated coefficients once.
    let (mut zero, mut infinity) = parallel::fold_reduce(
        blocks,
        || (F::ZERO, F::ZERO),
        |(zero, infinity), block| {
            let mut z = [Wide::ZERO; 2];
            let mut d = [Wide::ZERO; 2];
            for i in (0..BLOCK).step_by(2) {
                let at = block * BLOCK + i;
                let (x, y) = (sums(at), sums(at + 1));
                for k in 0..2 {
                    z[k] ^= low[i][k].mul_unreduced(x[k]);
                    d[k] ^= (low[i][k] + low[i + 1][k]).mul_unreduced(x[k] + y[k]);
                }
            }
            for k in 0..2 {
                *zero += high[block][k] * z[k].reduce();
                *infinity += high[block][k] * d[k].reduce();
            }
        },
        |(a, b), (c, d)| (a + c, b + d),
    );

    let mut point = Vec::with_capacity(log);
    let mut rows: Vec<[F; 4]> = Vec::new();
    for round in 0..log {
        if round < LOW && blocks < high.len() {
            for k in 0..2 {
                zero += padding[k] * low.iter().step_by(2).map(|w| w[k]).sum::<F>();
            }
        }
        ps.add_round_poly(&[zero, F::ZERO, infinity], false);
        let r = ps.sample();
        point.push(r);
        if round < LOW {
            for i in 0..low.len() / 2 {
                low[i] = std::array::from_fn(|k| interp(low[2 * i][k], low[2 * i + 1][k], r));
            }
            low.truncate(low.len() / 2);
        }
        // At one row per block the next variable can pair a real block
        // with a padding block. Restore the missing rows exactly then.
        let count = if round + 1 < LOW { live } else { n } >> (round + 1);
        let previous = rows;
        (rows, (zero, infinity)) = rows_and_sums(count, |i| {
            if round == 0 {
                let lo = low[i % (BLOCK / 2)];
                let hi = high[i / (BLOCK / 2)];
                let (x, y) = (sums(2 * i), sums(2 * i + 1));
                [
                    lo[0] * hi[0],
                    lo[1] * hi[1],
                    interp(x[0], y[0], r),
                    interp(x[1], y[1], r),
                ]
            } else if round + 1 == LOW && i >= blocks {
                [
                    low[0][0] * high[i][0],
                    low[0][1] * high[i][1],
                    pad[0],
                    pad[1],
                ]
            } else {
                std::array::from_fn(|k| interp(previous[2 * i][k], previous[2 * i + 1][k], r))
            }
        });
    }
    ([rows[0][0], rows[0][1]], point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_suffix_has_the_dense_transcript_and_terminal_weights() {
        for (log, blocks) in [(9, 1), (10, 2), (12, 5), (12, 6), (12, 7), (14, 17)] {
            let live = blocks * BLOCK;
            let mut rng = ProverState::new([log as u64; 4], [blocks as u64; 4]);
            let instance = rng.sample_vec(log);
            let claim = Claim {
                value: F::ZERO,
                mu: std::array::from_fn(|_| rng.sample()),
                point: rng.sample_vec(log - 4 + 1),
                weights: Vec::new(),
            };
            let pad = [rng.sample(), rng.sample()];
            let values: Vec<_> = (0..live).map(|_| [rng.sample(), rng.sample()]).collect();
            let pack = eq_table(&claim.point[..log - 4]);
            let eq = eq_table(&instance);
            let mut dense = ProverState::new([1; 4], [2; 4]);
            let mut folded = ProverState::new([1; 4], [2; 4]);
            let reference = crate::open::step_sumcheck(&mut dense, 1 << log, |i| {
                let [x, y] = values.get(i).copied().unwrap_or(pad);
                [claim.mu[i % 16] * pack[i / 16], eq[i], x, y]
            });
            let actual = sumcheck(&mut folded, &claim, &instance, |i| values[i], live, pad);
            assert_eq!(actual, reference);
            assert_eq!(folded.into_proof(), dense.into_proof());
        }
    }
}
