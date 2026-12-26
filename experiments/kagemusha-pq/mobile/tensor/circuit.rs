//! Recursively verify the transposed tensor opening under the two original
//! FRI denominators. Precompute the change of basis once per parent.

use super::{BLOCKS, Plan, Projection, ROUNDS, blocks, domain};
use crate::{
    field::extension::Extendable,
    fri::{
        FriParams,
        proof::FriInitialTreeProofTarget,
        structure::{FriInstanceInfoTarget, FriOpeningsTarget},
    },
    hash::hash_types::RichField,
    iop::{challenger::RecursiveChallenger, ext_target::ExtensionTarget, target::Target},
    plonk::{
        circuit_builder::CircuitBuilder, circuit_data::CommonCircuitData, config::AlgebraicHasher,
        dot::dot,
    },
    util::reducing::ReducingFactorTarget,
};

type Ext<const D: usize> = ExtensionTarget<D>;

pub(crate) fn bind<F: RichField + Extendable<D>, H: AlgebraicHasher<F>, const D: usize>(
    b: &mut CircuitBuilder<F, D>,
    transcript: &mut RecursiveChallenger<F, H, D>,
    common: &CommonCircuitData<F, D>,
    z: Ext<D>,
    claims: &FriOpeningsTarget<D>,
) -> Plan<Ext<D>> {
    assert!(D == 2 && common.num_lookup_polys == 0 && common.luts.is_empty());
    let log = common.degree_bits();
    let groups = blocks(common);
    assert!(groups.iter().all(|g| g.width >= 2));
    let one = b.one_extension();
    let _ = b.inverse(z.0[1]);
    let zn = b.exp_power_of_2_extension(z, log);
    let denominator = b.sub_extension(zn, one);
    let inv = b.inverse_extension(denominator);
    let gz = b.mul_const_extension(F::primitive_root_of_unity(log), z);
    let scales = [z, gz].map(|x| {
        let numerator = b.sub_extension(x, one);
        b.mul_extension(numerator, inv)
    });
    transcript.observe_elements(&b.constants(&domain::<F>(log, &groups)));
    let mut rows = Vec::with_capacity(BLOCKS * ROUNDS);
    for slot in 0..ROUNDS {
        for block in groups {
            let n = block.width.next_power_of_two();
            let coords = transcript.get_n_extension_challenges(b, n.ilog2() as usize);
            // Split the most significant bit first. Omit subtrees that are
            // entirely in the prescribed zero padding of a narrow table.
            let mut weights = vec![scales[block.batch]];
            for (bit, &x) in coords.iter().enumerate().rev() {
                let mut next = Vec::with_capacity(weights.len() * 2);
                for (i, &w) in weights.iter().enumerate() {
                    let hi = b.mul_extension(w, x);
                    next.push(b.sub_extension(w, hi));
                    if ((2 * i + 1) << bit) < block.width {
                        next.push(hi);
                    }
                }
                weights = next;
            }
            assert_eq!(weights.len(), block.width);
            let y = &claims.batches[block.batch].values[block.start..block.start + block.width];
            let value = weights
                .iter()
                .zip(y)
                .fold(b.zero_extension(), |sum, (&w, &x)| {
                    b.mul_add_extension(w, x, sum)
                });
            rows.push(Projection {
                block,
                slot,
                weights,
                value,
            });
        }
    }
    for i in 0..BLOCKS {
        let x = &rows[i].weights;
        let y = &rows[i + BLOCKS].weights;
        let right = b.mul_extension(x[1], y[0]);
        let det = b.mul_sub_extension(x[0], y[1], right);
        let _ = b.inverse_extension(det);
    }
    let plan = Plan {
        points: [z, gz],
        rows,
    };
    transcript.observe_extension_elements(&plan.values());
    plan
}

pub(crate) struct Reduction<const D: usize> {
    coefficients: Vec<Vec<Ext<D>>>,
    evaluations: Vec<Ext<D>>,
    shift: Ext<D>,
}

impl<const D: usize> Reduction<D> {
    pub(crate) fn new<F: RichField + Extendable<D>>(
        b: &mut CircuitBuilder<F, D>,
        plan: &Plan<Ext<D>>,
        mut claims: FriOpeningsTarget<D>,
        alpha: Ext<D>,
    ) -> Self {
        assert_eq!(claims.batches.len(), 2);
        let _ = b.inverse_extension(alpha);
        let max = claims.batches[0].values.len();
        let shifted = claims.batches[1].values.len();
        assert!(max >= shifted);
        let mut powers = vec![b.one_extension()];
        for j in 1..=max {
            let next = b.mul_extension(powers[j - 1], alpha);
            powers.push(next);
        }
        // T is the block diagonal change of basis. The claimed value
        // uses T*y and the queried base-field rows use T^t * (1, α, ...).
        let mut coefficients = vec![powers[..max].to_vec(), powers[..shifted].to_vec()];
        for row in &plan.rows[..BLOCKS] {
            let g = row.block;
            coefficients[g.batch][g.start..g.start + ROUNDS].fill(b.zero_extension());
        }
        for row in &plan.rows {
            let g = row.block;
            let i = g.start + row.slot;
            claims.batches[g.batch].values[i] = row.value;
            for (j, &w) in row.weights.iter().enumerate() {
                let a = &mut coefficients[g.batch][g.start + j];
                *a = b.mul_add_extension(powers[i], w, *a);
            }
        }
        let evaluations = claims
            .batches
            .iter()
            .map(|batch| ReducingFactorTarget::new(alpha).reduce(&batch.values, b))
            .collect();
        Self {
            coefficients,
            evaluations,
            shift: powers[shifted],
        }
    }

    pub(crate) fn combine<F: RichField + Extendable<D>>(
        &self,
        b: &mut CircuitBuilder<F, D>,
        instance: &FriInstanceInfoTarget<F, D>,
        proof: &FriInitialTreeProofTarget,
        x: Target,
        params: &FriParams,
    ) -> Ext<D> {
        let x = b.convert_to_ext(x);
        let mut sum = b.zero_extension();
        assert_eq!(instance.batches.len(), 2);
        for (k, batch) in instance.batches.iter().enumerate() {
            let raw: Vec<_> = batch
                .openings
                .iter()
                .map(|expression| {
                    let [term] = expression.terms.as_slice() else {
                        panic!("expected a raw PLONK column")
                    };
                    assert!(matches!(
                        term.coefficient,
                        crate::fri::structure::FriCoefficient::One
                    ));
                    let p = term.polynomial;
                    let salted = params.leaf_hiding && instance.oracles[p.oracle_index].blinding;
                    proof.unsalted_eval(p.oracle_index, p.polynomial_index, salted)
                })
                .collect();
            // The shifted Z batch has just two columns. Use the shared
            // arithmetic gates instead of padding a whole twelve-term row.
            let weights = &self.coefficients[k];
            assert_eq!(raw.len(), weights.len());
            let reduced = if raw.len() == 2 {
                let zero = b.zero_extension();
                let first = b.scalar_mul_add_extension(raw[0], weights[0], zero);
                b.scalar_mul_add_extension(raw[1], weights[1], first)
            } else {
                dot(b, &raw, weights)
            };
            let numerator = b.sub_extension(reduced, self.evaluations[k]);
            let denominator = b.sub_extension(x, batch.point);
            if k != 0 {
                sum = b.mul_extension(sum, self.shift);
            }
            sum = b.div_add_extension(numerator, denominator, sum);
        }
        sum
    }
}
