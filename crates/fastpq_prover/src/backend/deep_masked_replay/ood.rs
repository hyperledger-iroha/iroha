//! Evaluate the base-field trace and its vanishing masks at the two DEEP points.

use rayon::prelude::*;

use super::{F, MaskedTraceReplay, dot_base};
use crate::backend::polynomial_field::PolynomialField;

const BLOCK: usize = 64;

/// Powers of a public challenge, transposed into the four base-field coordinates.
struct BlockPowers {
    coordinates: [[u64; BLOCK]; 4],
    stride: F,
}

// These shared tables go out of scope before composition takes its charged workspace.
const _: () =
    assert!(size_of::<[BlockPowers; 2]>() <= super::super::deep_polynomial::WORKSPACE_BYTES);

impl BlockPowers {
    fn new(point: F) -> Self {
        let mut coordinates = [[0; BLOCK]; 4];
        let mut power = F::ONE;
        for degree in 0..BLOCK {
            for (lane, word) in coordinates.iter_mut().zip(power.coefficients()) {
                lane[degree] = word;
            }
            power = power.mul(point);
        }
        Self {
            coordinates,
            stride: power,
        }
    }

    // P(x) = sum_b (x^BLOCK)^b * sum_i c[b*BLOCK+i] x^i.
    // Each inner sum is four base-field dot products; only the outer Horner
    // step needs a general extension multiplication. Short top blocks use a
    // prefix of the same powers, including the degree-zero term.
    fn evaluate(&self, coefficients: &[u64]) -> F {
        coefficients
            .chunks(BLOCK)
            .rev()
            .fold(F::ZERO, |sum, block| {
                let words = self
                    .coordinates
                    .each_ref()
                    .map(|powers| dot_base(block, &powers[..block.len()]));
                let inner = F::new(words).expect("base-field dot products are canonical");
                sum.mul(self.stride).add(inner)
            })
    }
}

impl MaskedTraceReplay {
    /// Evaluate each masked column C(x) + (x^N - 1)r(x), in committed order.
    pub(in crate::backend) fn evaluate_trace_at(&self, points: [F; 2]) -> Vec<[F; 2]> {
        let powers = points.map(BlockPowers::new);
        let vanishing = points.map(|point| point.power(self.plan.rows as u64).sub(F::ONE));
        self.coefficients
            .par_chunks_exact(self.plan.rows)
            .zip(self.entropy.trace.par_chunks_exact(self.plan.trace_mask))
            .map(|(column, mask)| {
                core::array::from_fn(|i| {
                    powers[i]
                        .evaluate(column)
                        .add(vanishing[i].mul(powers[i].evaluate(mask)))
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::GOLDILOCKS_MODULUS_V1;

    #[test]
    fn blocked_evaluation_matches_horner_at_block_edges_and_dense_field_coordinates() {
        let p = GOLDILOCKS_MODULUS_V1;
        for point in [F::ZERO, F::ONE, F::new([p - 1, 37, p - 2, 7]).unwrap()] {
            let powers = BlockPowers::new(point);
            let coefficients: Vec<_> = (0..=3 * BLOCK)
                .map(|i| if i % 3 == 0 { 0 } else { p - 1 - i as u64 })
                .collect();
            for len in [
                0,
                1,
                BLOCK - 1,
                BLOCK,
                BLOCK + 1,
                2 * BLOCK,
                coefficients.len(),
            ] {
                let expected = coefficients[..len]
                    .iter()
                    .rev()
                    .fold(F::ZERO, |value, &c| value.mul(point).add(F::embed_base(c)));
                assert_eq!(powers.evaluate(&coefficients[..len]), expected);
            }
        }
    }
}
