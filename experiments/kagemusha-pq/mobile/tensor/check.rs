//! Check the tensor basis against independently folded PLONK evaluations.

use super::*;
use crate::{
    B,
    suite::{self, H},
};
use plonky2::{
    fri::{FriChallenger, FriParamsObserve, FriReductionStrategy, verifier::verify_fri_proof},
    iop::{
        challenger::Challenger,
        witness::{PartialWitness, WitnessWrite},
    },
};

// Fold adjacent evaluations directly, without generating equality weights.
fn project(fs: &mut Challenger<F, H>, values: &[E], scale: E) -> E {
    let mut layer = values.to_vec();
    layer.resize(values.len().next_power_of_two(), E::ZERO);
    while layer.len() > 1 {
        let x = fs.get_extension_challenge::<2>();
        layer = layer
            .chunks_exact(2)
            .map(|v| v[0] + x * (v[1] - v[0]))
            .collect();
    }
    layer[0] / scale
}

#[test]
fn ten_projections_are_bound_under_frozen_fri_challenges() -> Result<()> {
    // Match the adjacent first-coset test's smaller domain and 132 query bits.
    let mut config = suite::config();
    config.fri_config.rate_bits = 3;
    config.fri_config.num_query_rounds = 44;
    config.fri_config.reduction_strategy = FriReductionStrategy::ConstantArityBits(2, 1);
    let mut b = B::new(config);
    let x = b.add_virtual_target();
    let square = b.mul(x, x);
    b.register_public_input(square);
    let data = b.build::<Config>();
    let mut pw = PartialWitness::new();
    pw.set_target(x, F::from_canonical_u8(7))?;
    let p = data.prove(pw)?;
    assert_eq!(p.public_inputs, [F::from_canonical_u8(49)]);
    data.verify(p.clone())?;
    let common = &data.common;
    let vk = &data.verifier_only;
    let pi = p.get_public_inputs_hash();
    let ch = p.get_challenges(pi, &vk.circuit_digest, common)?;
    // Restoration must be independent of every opening being restored.
    let mut incomplete = p.clone();
    incomplete.proof.openings.constants.clear();
    incomplete.proof.openings.plonk_sigmas.clear();
    incomplete.proof.openings.quotient_polys.clear();
    let prefix = incomplete.plonk_prefix(pi, &vk.circuit_digest, common);
    assert_eq!(prefix.plonk_zeta, ch.plonk_zeta);
    assert_eq!(prefix.plonk_alphas, ch.plonk_alphas);
    assert_eq!(prefix.plonk_betas, ch.plonk_betas);
    assert_eq!(prefix.plonk_gammas, ch.plonk_gammas);
    assert_eq!(prefix.plonk_deltas, ch.plonk_deltas);
    let proof = p.proof;
    let caps = [
        vk.constants_sigmas_cap.clone(),
        proof.wires_cap,
        proof.plonk_zs_partial_products_cap,
        proof.quotient_polys_cap,
    ];
    let o = proof.openings;
    let fixed = [o.constants, o.plonk_sigmas].concat();
    let products = [o.plonk_zs, o.partial_products].concat();
    let local = [fixed.as_slice(), &o.wires, &products, &o.quotient_polys];
    let mut claims = FriOpenings::<F, 2> {
        batches: vec![
            FriOpeningBatch {
                values: local.concat(),
            },
            FriOpeningBatch {
                values: o.plonk_zs_next.clone(),
            },
        ],
    };

    // Replay the prefix separately. Each shifted projection uses exactly the
    // two next-row Z values, with the same normalization at its own point.
    let mut fs = Challenger::<F, H>::new();
    common.fri_params.observe(&mut fs);
    fs.observe_hash::<H>(vk.circuit_digest);
    fs.observe_hash::<H>(pi);
    fs.observe_cap::<H>(&caps[1]);
    let count = common.config.num_challenges;
    assert_eq!(fs.get_n_challenges(count), ch.plonk_betas);
    assert_eq!(fs.get_n_challenges(count), ch.plonk_gammas);
    fs.observe_cap::<H>(&caps[2]);
    assert_eq!(fs.get_n_challenges(count), ch.plonk_alphas);
    fs.observe_cap::<H>(&caps[3]);
    let z = fs.get_extension_challenge::<2>();
    assert_eq!(z, ch.plonk_zeta);
    let gz = z * E::primitive_root_of_unity(common.degree_bits());
    fs.observe_openings(&claims);
    for &byte in b"KP/TENSOR/BASIS/1" {
        fs.observe_element(F::from_canonical_u8(byte));
    }
    fs.observe_element(F::from_canonical_usize(common.degree_bits()));
    let columns = [local[1], local[2], local[3], &o.plonk_zs_next, local[0]];
    for group in columns {
        fs.observe_element(F::from_canonical_usize(group.len()));
    }
    let scales = [z, gz].map(|a| a.powers().take(common.degree()).sum::<E>());
    let expected: [E; 10] = core::array::from_fn(|i| {
        let group = i % columns.len();
        project(&mut fs, columns[group], scales[usize::from(group == 3)])
    });
    assert_eq!(ch.tensor.values(), expected);
    fs.observe_extension_elements::<2>(&expected);
    assert_eq!(
        fs.get_extension_challenge::<2>(),
        ch.fri_challenges.fri_alpha
    );

    let raw = |(oracle, n)| {
        FriPolynomialInfo::from_range(oracle, 0..n)
            .into_iter()
            .map(FriOpeningExpression::raw)
    };
    let widths = local.map(<[E]>::len);
    let mut instance = FriInstanceInfo::<F, 2> {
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
                point: z,
                openings: widths.into_iter().enumerate().flat_map(raw).collect(),
            },
            FriBatchInfo {
                point: gz,
                openings: raw((2, count)).collect(),
            },
        ],
    };
    let mut misplaced = instance.clone();
    misplaced.batches[1].point = z;
    assert!(ch.tensor.apply(&mut misplaced, &mut claims).is_err());
    let mut reordered = instance.clone();
    reordered.batches[0].openings.swap(0, 1);
    assert!(ch.tensor.apply(&mut reordered, &mut claims).is_err());
    claims.batches[1].values[1] += E::ONE;
    assert!(ch.tensor.apply(&mut instance, &mut claims).is_err());
    claims.batches[1].values[1] -= E::ONE;
    ch.tensor.apply(&mut instance, &mut claims)?;
    assert!(ch.tensor.apply(&mut instance, &mut claims).is_err());
    let verify = |claims: &FriOpenings<F, 2>| {
        verify_fri_proof::<F, Config, 2>(
            &instance,
            claims,
            &ch.fri_challenges,
            &caps,
            &proof.opening_proof,
            &common.fri_params,
        )
    };
    verify(&claims)?;
    // Hold all caps, expressions, query positions and challenges fixed.
    let [f, w, p, _] = widths;
    let offsets = [(0, f), (0, f + w), (0, f + w + p), (1, 0), (0, 0)];
    for (i, value) in expected.into_iter().enumerate() {
        let (batch, offset) = offsets[i % offsets.len()];
        let slot = offset + i / offsets.len();
        assert_eq!(claims.batches[batch].values[slot], value);
        claims.batches[batch].values[slot] += E::ONE;
        assert!(verify(&claims).is_err(), "accepted changed projection {i}");
        claims.batches[batch].values[slot] = value;
    }
    verify(&claims)
}
