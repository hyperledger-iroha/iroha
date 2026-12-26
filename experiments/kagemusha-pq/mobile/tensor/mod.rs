//! A two-point tensor opening for the isolated no-lookup PLONK wallet.
//!
//! A column with coefficients c_j has multilinear value P(a) / S(a) at
//! u_i = a^(2^i) / (1 + a^(2^i)), S(a) = (a^N - 1)/(a - 1).
//! The first two coordinates in each column block are replaced by two
//! normalized projections. The remaining coordinates are the identity.
//! The two-by-two leading minor must be invertible, even in recursion.
//! TODO: this still uses full FRI frontiers. Establish adaptive hiding and
//! post-quantum composition before considering a protocol change.

use crate::{
    field::{
        extension::{Extendable, FieldExtension},
        types::Field,
    },
    fri::structure::{
        FriCoefficient, FriInstanceInfo, FriOpeningExpression, FriOpeningTerm, FriOpenings,
        FriPolynomialInfo,
    },
    hash::hash_types::RichField,
    iop::challenger::Challenger,
    plonk::{circuit_data::CommonCircuitData, config::Hasher},
};
use anyhow::{Result, ensure};

pub(crate) mod circuit;

const DOMAIN: &[u8] = b"KP/TENSOR/BASIS/1";
const BLOCKS: usize = 5;
const ROUNDS: usize = 2;

#[derive(Copy, Clone, Debug)]
struct Block {
    batch: usize,
    oracle: usize,
    start: usize,
    width: usize,
}

fn blocks<F: RichField + Extendable<D>, const D: usize>(
    c: &CommonCircuitData<F, D>,
) -> [Block; BLOCKS] {
    let f = c.sigmas_range().end;
    let w = c.config.num_wires;
    let z = c.config.num_challenges;
    let p = z * (1 + c.num_partial_products);
    let q = z * c.quotient_degree_factor;
    [
        Block {
            batch: 0,
            oracle: 1,
            start: f,
            width: w,
        },
        Block {
            batch: 0,
            oracle: 2,
            start: f + w,
            width: p,
        },
        Block {
            batch: 0,
            oracle: 3,
            start: f + w + p,
            width: q,
        },
        Block {
            batch: 1,
            oracle: 2,
            start: 0,
            width: z,
        },
        Block {
            batch: 0,
            oracle: 0,
            start: 0,
            width: f,
        },
    ]
}

fn domain<F: RichField>(bits: usize, groups: &[Block; BLOCKS]) -> Vec<F> {
    DOMAIN
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .chain(core::iter::once(F::from_canonical_usize(bits)))
        .chain(groups.iter().map(|g| F::from_canonical_usize(g.width)))
        .collect()
}

#[derive(Debug)]
struct Projection<T> {
    block: Block,
    slot: usize,
    weights: Vec<T>,
    value: T,
}

/// A locally derived basis. Neither the coefficients nor the projections
/// are supplied by a peer. Each verifier recomputes them from its transcript.
#[derive(Debug)]
pub struct Plan<T> {
    points: [T; 2],
    rows: Vec<Projection<T>>,
}

impl<T: Copy> Plan<T> {
    /// The ten values in transcript order, including both shifted evaluations.
    pub fn values(&self) -> [T; BLOCKS * ROUNDS] {
        core::array::from_fn(|i| self.rows[i].value)
    }

    /// Change both sides of the FRI relation, preserving its two points and
    /// the exact number of openings. Called during sparse inference as well.
    pub fn apply<F: RichField + Extendable<D, Extension = T>, const D: usize>(
        &self,
        instance: &mut FriInstanceInfo<F, D>,
        claims: &mut FriOpenings<F, D>,
    ) -> Result<()>
    where
        T: Field,
    {
        ensure!(instance.batches.len() == 2 && claims.batches.len() == 2);
        // The sparse decoder constructs its own instance. Require exactly the
        // same raw column layout and claims before overwriting either batch.
        let widths = [
            self.rows[2].block.start + self.rows[2].block.width,
            self.rows[3].block.width,
        ];
        for (i, width) in widths.into_iter().enumerate() {
            let batch = &instance.batches[i];
            ensure!(
                batch.point == self.points[i]
                    && batch.openings.len() == width
                    && claims.batches[i].values.len() == width,
                "wrong tensor batch"
            );
        }
        for row in &self.rows {
            let g = row.block;
            let range = g.start..g.start + g.width;
            let raw = &instance.batches[g.batch].openings[range.clone()];
            if row.slot == 0 {
                for (j, expression) in raw.iter().enumerate() {
                    ensure!(
                        matches!(expression.terms.as_slice(), [term]
                        if term.polynomial.oracle_index==g.oracle && term.polynomial.polynomial_index==j
                            && matches!(term.coefficient,FriCoefficient::One)),
                        "wrong tensor columns"
                    );
                }
            }
            let inputs = &claims.batches[g.batch].values[range];
            ensure!(
                row.weights
                    .iter()
                    .zip(inputs)
                    .map(|(&w, &x)| w * x)
                    .sum::<T>()
                    == row.value,
                "mismatched tensor projection"
            );
        }
        for row in &self.rows {
            let b = row.block;
            let i = b.start + row.slot;
            let batch = &mut instance.batches[b.batch].openings;
            let values = &mut claims.batches[b.batch].values;
            let terms = row
                .weights
                .iter()
                .enumerate()
                .map(|(polynomial_index, &w)| FriOpeningTerm {
                    polynomial: FriPolynomialInfo {
                        oracle_index: b.oracle,
                        polynomial_index,
                    },
                    coefficient: FriCoefficient::Constant(w),
                })
                .collect();
            batch[i] = FriOpeningExpression { terms };
            values[i] = row.value;
        }
        Ok(())
    }
}

// Low-bit-first equality weights. Drop the unused high columns only after
// expanding the full power-of-two width. At gz this width is exactly two.
fn weights<T: Field>(scale: T, coords: &[T], width: usize) -> Vec<T> {
    let mut w = vec![scale];
    for &x in coords {
        for i in 0..w.len() {
            let hi = x * w[i];
            w[i] -= hi;
            w.push(hi);
        }
    }
    w.truncate(width);
    w
}

/// Bind the ten logical openings between the original PLONK claims and
/// FRI alpha. All four commitment phases retain their original deadlines.
pub fn bind<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    transcript: &mut Challenger<F, H>,
    common: &CommonCircuitData<F, D>,
    z: F::Extension,
    claims: &FriOpenings<F, D>,
) -> Result<Plan<F::Extension>> {
    let groups = blocks(common);
    ensure!(
        D == 2
            && common.num_lookup_polys == 0
            && common.luts.is_empty()
            && groups.iter().all(|g| g.width >= 2),
        "unsupported tensor geometry"
    );
    ensure!(
        claims.batches.len() == 2
            && claims.batches[0].values.len() == groups[2].start + groups[2].width
            && claims.batches[1].values.len() == groups[3].width,
        "tensor claim count"
    );
    let log = common.degree_bits();
    let one = F::Extension::ONE;
    let zn = z.exp_power_of_2(log);
    ensure!(
        zn != one && z.to_basefield_array()[1] != F::ZERO,
        "singular tensor row"
    );
    let gz = F::Extension::primitive_root_of_unity(log) * z;
    let inv = (zn - one).inverse();
    let scales = [(z - one) * inv, (gz - one) * inv];
    transcript.observe_elements(&domain::<F>(log, &groups));
    let mut rows = Vec::with_capacity(ROUNDS * BLOCKS);
    for slot in 0..ROUNDS {
        for block in groups {
            let bits = block.width.next_power_of_two().ilog2() as usize;
            let coords = transcript.get_n_extension_challenges::<D>(bits);
            let weights = weights(scales[block.batch], &coords, block.width);
            let inputs =
                &claims.batches[block.batch].values[block.start..block.start + block.width];
            let value = weights.iter().zip(inputs).map(|(&w, &x)| w * x).sum();
            rows.push(Projection {
                block,
                slot,
                weights,
                value,
            });
        }
    }
    for i in 0..BLOCKS {
        let a = &rows[i].weights;
        let b = &rows[i + BLOCKS].weights;
        ensure!(a[0] * b[1] != a[1] * b[0], "singular tensor basis");
    }
    let plan = Plan {
        points: [z, gz],
        rows,
    };
    for y in plan.values() {
        transcript.observe_elements(&y.to_basefield_array());
    }
    Ok(plan)
}
