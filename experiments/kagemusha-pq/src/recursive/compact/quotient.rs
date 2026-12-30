//! Recover one extension word per PLONK quotient identity at zeta.
//! The pinned backend keeps its vanishing evaluation private. Use its
//! public filtered gates and reducers for the no-lookup wallet profile.
//! This only reconstructs the transcript. The unmodified backend still
//! checks every identity, the FRI openings and the cyclic verifier key.

use anyhow::{Result, ensure};
use plonky2::{
    field::{extension::FieldExtension, types::Field},
    hash::hash_types::HashOut,
    plonk::{
        plonk_common::{eval_l_0, reduce_with_powers, reduce_with_powers_multi},
        proof::{OpeningSet, ProofChallenges},
        vars::EvaluationVars,
    },
};

use super::{E, F};
use crate::recursive::Common;

pub(super) const GROUPS: usize = 2;
pub(super) const CHUNKS: usize = 8;

/// Given V(z) = (z^n - 1) * sum_j Q_j(z) (z^n)^j, solve for Q_0(z).
/// The other seven evaluations are carried verbatim in the transcript.
pub(super) fn restore(chunks: &mut [E], zn: E, vanishing: &[E]) -> Result<()> {
    ensure!(
        chunks.len() == GROUPS * CHUNKS && vanishing.len() == GROUPS,
        "wrong PLONK quotient dimensions"
    );
    ensure!(zn != E::ZERO && zn != E::ONE, "singular quotient point");
    let inverse = (zn - E::ONE).inverse();
    for (chunk, &value) in chunks.chunks_exact_mut(CHUNKS).zip(vanishing) {
        chunk[0] = value * inverse - zn * reduce_with_powers(&chunk[1..], zn);
    }
    Ok(())
}

/// Reproduce qp-plonky2 1.6.0's vanishing term order. All slice dimensions
/// are fixed by the local circuit and checked by the raw proof decoder.
pub(super) fn complete(
    common: &Common,
    openings: &mut OpeningSet<F, 2>,
    challenges: &ProofChallenges<F, 2>,
    public_hash: HashOut<F>,
) -> Result<()> {
    let z = challenges.plonk_zeta;
    let zn = z.exp_power_of_2(common.degree_bits());
    ensure!(zn != E::ZERO && zn != E::ONE, "singular quotient point");
    let width = common.config.num_routed_wires;
    let stride = common.permutation_partial_product_degree();
    let partials = common.num_partial_products;
    ensure!(
        stride == CHUNKS && width.div_ceil(stride) == partials + 1,
        "unexpected PLONK permutation geometry"
    );

    // All Z(1) constraints precede the permutation constraints.
    let l0 = eval_l_0(common.degree(), z);
    let mut terms: Vec<E> = openings
        .plonk_zs
        .iter()
        .map(|&v| l0 * (v - E::ONE))
        .collect();
    for i in 0..GROUPS {
        let beta = challenges.plonk_betas[i];
        let gamma = E::from(challenges.plonk_gammas[i]);
        let products = &openings.partial_products[i * partials..(i + 1) * partials];
        let mut prior = openings.plonk_zs[i];
        for (k, &next) in products
            .iter()
            .chain([&openings.plonk_zs_next[i]])
            .enumerate()
        {
            let start = k * stride;
            let mut numerator = E::ONE;
            let mut denominator = E::ONE;
            for j in start..width.min(start + stride) {
                let wire = openings.wires[j] + gamma;
                numerator *= wire + FieldExtension::<2>::scalar_mul(&z, common.k_is[j] * beta);
                denominator *=
                    wire + FieldExtension::<2>::scalar_mul(&openings.plonk_sigmas[j], beta);
            }
            terms.push(prior * numerator - next * denominator);
            prior = next;
        }
    }

    // Each gate contributes to the same vector of constraint slots.
    let vars = EvaluationVars {
        local_constants: &openings.constants,
        local_wires: &openings.wires,
        public_inputs_hash: &public_hash,
    };
    let selectors = &common.selectors_info;
    let mut gates = vec![E::ZERO; common.num_gate_constraints];
    for (i, gate) in common.gates.iter().enumerate() {
        let selector = selectors.selector_indices[i];
        let values = gate.0.eval_filtered(
            vars,
            i,
            selector,
            selectors.groups[selector].clone(),
            selectors.num_selectors(),
            common.num_lookup_selectors,
        );
        ensure!(values.len() <= gates.len(), "too many gate constraints");
        for (acc, value) in gates.iter_mut().zip(values) {
            *acc += value;
        }
    }
    terms.extend(gates);
    let alphas: Vec<_> = challenges
        .plonk_alphas
        .iter()
        .copied()
        .map(E::from)
        .collect();
    let vanishing = reduce_with_powers_multi(&terms, &alphas);
    restore(&mut openings.quotient_polys, zn, &vanishing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_both_quotient_heads_and_rejects_singular_or_wrong_shapes() -> Result<()> {
        let zn = E::from_basefield_array([F::TWO, F::ONE]);
        let original: [E; GROUPS * CHUNKS] = std::array::from_fn(|i| {
            E::from_basefield_array([F::from_canonical_usize(i + 1), F::ONE])
        });
        let vanishing: Vec<_> = original
            .chunks_exact(CHUNKS)
            .map(|q| (zn - E::ONE) * reduce_with_powers(q, zn))
            .collect();
        let mut decoded = original;
        decoded[0] = E::ZERO;
        decoded[CHUNKS] = E::ONE;
        restore(&mut decoded, zn, &vanishing)?;
        assert_eq!(decoded, original);
        assert!(restore(&mut decoded, E::ONE, &vanishing).is_err());
        assert!(restore(&mut decoded, E::ZERO, &vanishing).is_err());
        assert!(restore(&mut decoded[1..], zn, &vanishing).is_err());
        assert!(restore(&mut decoded, zn, &vanishing[..1]).is_err());
        Ok(())
    }
}
