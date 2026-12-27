//! Reconstruct the evaluation omitted from each first-round FRI coset.
//! Positions are untrusted hints until the caller has recovered all caps
//! and replayed the complete ordered Fiat-Shamir transcript.

use std::collections::{BTreeMap, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use plonky2::{
    field::types::Field,
    fri::{
        oracle::SALT_SIZE,
        structure::{
            FriBatchInfo, FriInstanceInfo, FriOpeningBatch, FriOpeningExpression, FriOpenings,
            FriOracleInfo, FriPolynomialInfo,
        },
        verifier::{PrecomputedReducedOpenings, fri_combine_initial},
    },
    util::reverse_bits,
};

use super::{Common, Compressed, E, F};
use crate::suite::Config;

/// Evaluate the backend's opening combination once per distinct hinted row.
/// No challenge derived from a provisional FRI cap is used here.
pub(super) fn combined(
    proof: &Compressed,
    common: &Common,
    zeta: E,
    alpha: E,
) -> Result<BTreeMap<usize, E>> {
    let c = &common.config;
    let params = &common.fri_params;
    let queries = &proof.proof.opening_proof.query_round_proofs;
    let bits = params
        .degree_bits
        .checked_add(params.config.rate_bits)
        .context("FRI domain overflow")?;
    ensure!(
        common.quotient_degree_factor > 0
            && common.degree_bits() > 0
            && bits <= F::TWO_ADICITY
            && bits < usize::BITS as usize
            && params.config == c.fri_config
            && !queries.indices.is_empty()
            && queries.indices.len() == params.config.num_query_rounds,
        "invalid initial FRI geometry"
    );
    common.check_valid().map_err(anyhow::Error::msg)?;
    // Multiplication by a trace root preserves both subgroup tests, so
    // this also excludes a zero denominator for the second opening batch.
    ensure!(
        alpha != E::ZERO
            && zeta != E::ZERO
            && zeta.exp_power_of_2(common.degree_bits()) != E::ONE
            && zeta.exp_power_of_2(bits) != E::from(F::coset_shift().exp_power_of_2(bits)),
        "degenerate initial FRI challenge"
    );

    // qp-plonky2 1.6 keeps get_fri_instance and to_fri_openings private.
    // The wallet opens all four oracles in order at zeta, then just the
    // permutation Z columns of oracle 2 at the next trace point.
    let o = &proof.proof.openings;
    ensure!(
        common.num_lookup_polys == 0
            && common.luts.is_empty()
            && o.lookup_zs.is_empty()
            && o.lookup_zs_next.is_empty()
            && o.constants.len() == common.num_constants
            && o.plonk_sigmas.len() == c.num_routed_wires
            && o.wires.len() == c.num_wires
            && o.plonk_zs.len() == c.num_challenges
            && o.plonk_zs_next.len() == c.num_challenges
            && Some(o.partial_products.len())
                == common.num_partial_products.checked_mul(c.num_challenges)
            && Some(o.quotient_polys.len())
                == common.quotient_degree_factor.checked_mul(c.num_challenges),
        "invalid no-lookup FRI claims"
    );
    let widths = [
        o.constants.len() + o.plonk_sigmas.len(),
        o.wires.len(),
        o.plonk_zs.len() + o.partial_products.len(),
        o.quotient_polys.len(),
    ];
    let raw = |(oracle_index, count): (usize, usize)| {
        (0..count).map(move |polynomial_index| {
            FriOpeningExpression::raw(FriPolynomialInfo {
                oracle_index,
                polynomial_index,
            })
        })
    };
    let instance = FriInstanceInfo::<F, 2> {
        oracles: widths
            .into_iter()
            .enumerate()
            .map(|(i, num_polys)| FriOracleInfo {
                num_polys,
                blinding: i != 0,
            })
            .collect(),
        batches: vec![
            FriBatchInfo {
                point: zeta,
                openings: widths.into_iter().enumerate().flat_map(raw).collect(),
            },
            FriBatchInfo {
                point: E::primitive_root_of_unity(common.degree_bits()) * zeta,
                openings: raw((2, c.num_challenges)).collect(),
            },
        ],
    };
    let claims = FriOpenings::<F, 2> {
        batches: vec![
            FriOpeningBatch {
                values: [
                    o.constants.as_slice(),
                    o.plonk_sigmas.as_slice(),
                    o.wires.as_slice(),
                    o.plonk_zs.as_slice(),
                    o.partial_products.as_slice(),
                    o.quotient_polys.as_slice(),
                ]
                .concat(),
            },
            FriOpeningBatch {
                values: o.plonk_zs_next.clone(),
            },
        ],
    };
    let reduced = PrecomputedReducedOpenings::from_os_and_alpha(&claims, alpha);
    let root = F::primitive_root_of_unity(bits);
    let mut result = BTreeMap::new();
    for &i in &queries.indices {
        ensure!(i < params.lde_size(), "initial FRI query outside domain");
        let Entry::Vacant(entry) = result.entry(i) else {
            continue;
        };
        let row = queries
            .initial_trees_proofs
            .get(&i)
            .context("missing initial FRI row")?;
        // fri_combine_initial indexes these rows directly. Salt words are
        // included in the leaf lengths but never in the opening expressions.
        ensure!(
            row.evals_proofs.len() == instance.oracles.len()
                && row
                    .evals_proofs
                    .iter()
                    .zip(&instance.oracles)
                    .all(|((values, _), oracle)| {
                        let salt = if params.leaf_hiding && oracle.blinding {
                            SALT_SIZE
                        } else {
                            0
                        };
                        values.len() == oracle.num_polys + salt
                    }),
            "wrong initial FRI row shape"
        );
        let x = F::coset_shift() * root.exp_u64(reverse_bits(i, bits) as u64);
        entry.insert(fri_combine_initial::<F, Config, 2>(
            &instance, row, alpha, x, &reduced, params,
        ));
    }
    ensure!(
        result.len() == queries.initial_trees_proofs.len(),
        "extra initial FRI row"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use plonky2::{fri::FriReductionStrategy, gates::noop::NoopGate, iop::witness::PartialWitness};

    use super::*;
    use crate::{B, multiproof::compress, suite};

    #[test]
    fn combined_matches_first_coset_values_and_checks_hints() -> Result<()> {
        let mut config = suite::config();
        config.fri_config.rate_bits = 3;
        config.fri_config.num_query_rounds = 44;
        config.fri_config.reduction_strategy = FriReductionStrategy::ConstantArityBits(2, 1);
        let mut builder = B::new(config);
        for _ in 0..8 {
            builder.add_gate(NoopGate, vec![]);
        }
        let one = builder.one();
        builder.register_public_input(one);
        let circuit = builder.build::<Config>();
        let common = &circuit.common;
        let p = circuit.prove(PartialWitness::new())?;
        let challenges = p.get_challenges(
            p.get_public_inputs_hash(),
            &circuit.verifier_only.circuit_digest,
            common,
        )?;
        let zeta = challenges.plonk_zeta;
        let alpha = challenges.fri_challenges.fri_alpha;
        let indices = &challenges.fri_challenges.fri_query_indices;
        let proof = compress(&p, indices, common, true)?;
        let values = combined(&proof, common, zeta, alpha)?;
        for (&index, round) in indices
            .iter()
            .zip(&p.proof.opening_proof.query_round_proofs)
        {
            let row = &round.steps[0].evals;
            assert_eq!(values[&index], row[index % row.len()]);
        }

        for bad in [E::ZERO, E::ONE, E::from(F::coset_shift())] {
            assert!(combined(&proof, common, bad, alpha).is_err());
        }
        assert!(combined(&proof, common, zeta, E::ZERO).is_err());
        let first = indices[0];
        let mut repeated = proof.clone();
        let q = &mut repeated.proof.opening_proof.query_round_proofs;
        q.indices.fill(first);
        q.initial_trees_proofs.retain(|&i, _| i == first);
        assert_eq!(
            combined(&repeated, common, zeta, alpha)?,
            BTreeMap::from([(first, values[&first])])
        );
        for fault in 0..9 {
            let mut bad = repeated.clone();
            let q = &mut bad.proof.opening_proof.query_round_proofs;
            match fault {
                0 => q.indices[0] = common.fri_params.lde_size(),
                1 => q.initial_trees_proofs.clear(),
                2 => {
                    let row = q.initial_trees_proofs[&first].clone();
                    q.initial_trees_proofs.insert(first ^ 1, row);
                }
                3 => bad.proof.openings.lookup_zs.push(E::ZERO),
                4 => bad.proof.openings.plonk_zs_next.clear(),
                i => q.initial_trees_proofs.get_mut(&first).unwrap().evals_proofs[i - 5]
                    .0
                    .clear(),
            }
            assert!(combined(&bad, common, zeta, alpha).is_err());
        }
        Ok(())
    }
}
