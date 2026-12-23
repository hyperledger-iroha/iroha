//! Constrain the pinned parent statement and the two PLONK identities.
//! The caller must open the same fixed targets against the verifier's
//! constants and permutation commitment in the batched opening.

use super::*;
use plonky2::{
    fri::FriParamsObserveTarget,
    hash::hash_types::HashOutTarget,
    iop::{challenger::RecursiveChallenger, ext_target::ExtensionTarget, target::Target},
    plonk::{vanishing_poly::eval_vanishing_poly_circuit, vars::EvaluationTargets},
    util::reducing::ReducingFactorTarget,
};

/// Return the challenger just before drawing the batched opening weights.
/// The fourth root is bound later, after the correction polynomial.
pub(super) fn constrain(
    b: &mut crate::B,
    v: &Verifier,
    inputs: &[Target],
    roots: &[HashOutTarget; 3],
    claims: &[ExtensionTarget<2>],
    fixed: &[ExtensionTarget<2>],
) -> (RecursiveChallenger<F, H, 2>, ExtensionTarget<2>) {
    plonk::geometry(v).expect("unsupported pinned PLONK geometry");
    let common = &v.data.common;
    let vk = &v.data.verifier_only;
    assert_eq!(inputs.len(), WIDTH);
    assert_eq!(claims.len(), COLUMNS + NEXT);
    assert_eq!(fixed.len(), common.sigmas_range().end);
    assert_eq!(vk.constants_sigmas_cap.0.len(), 1);

    // The eight key words in the cyclic public inputs are circuit constants.
    let digest = b.constant_hash(vk.circuit_digest);
    let cap = b.constant_hash(vk.constants_sigmas_cap.0[0]);
    let mut public = inputs.to_vec();
    public.extend(digest.elements);
    public.extend(cap.elements);
    let pi_hash = b.hash_n_to_hash_no_pad::<H>(public);
    let mut sponge = RecursiveChallenger::<F, H, 2>::new(b);
    sponge.observe_elements(&b.constants(&plonk::domain()));
    common.fri_params.observe_target(b, &mut sponge);
    sponge.observe_hash(&digest);
    sponge.observe_hash(&pi_hash);
    sponge.observe_hash(&roots[0]);
    let betas = sponge.get_n_challenges(b, NEXT);
    let gammas = sponge.get_n_challenges(b, NEXT);
    sponge.observe_hash(&roots[1]);
    let alphas = sponge.get_n_challenges(b, NEXT);
    sponge.observe_hash(&roots[2]);
    let z = sponge.get_extension_challenge(b);

    // These inverse gadgets enforce a product of one. Exclude base-field
    // opening points and enforce the native subgroup rejection explicitly.
    let _ = b.inverse(z.0[1]);
    let zn = b.exp_power_of_2_extension(z, LOG_N);
    let one = b.one_extension();
    let zh = b.sub_extension(zn, one);
    let _ = b.inverse_extension(zh);

    let w = WIDTHS[0];
    let q = w + WIDTHS[1];
    let vars = EvaluationTargets {
        local_constants: &fixed[common.constants_range()],
        local_wires: &claims[..w],
        public_inputs_hash: &pi_hash,
    };
    let vanishing = eval_vanishing_poly_circuit::<F, 2>(
        b,
        common,
        z,
        zn,
        vars,
        &claims[w..w + NEXT],
        &claims[COLUMNS..],
        &[],
        &[],
        &claims[w + NEXT..q],
        &fixed[common.sigmas_range()],
        &betas,
        &gammas,
        &alphas,
        &[],
    );
    assert_eq!(vanishing.len(), NEXT);
    for (value, chunk) in vanishing
        .into_iter()
        .zip(claims[q..COLUMNS].chunks_exact(common.quotient_degree_factor))
    {
        let quotient = ReducingFactorTarget::new(zn).reduce(chunk, b);
        let expected = b.mul_extension(zh, quotient);
        b.connect_extension(value, expected);
    }
    sponge.observe_extension_elements(claims);
    sponge.observe_extension_elements(fixed);
    (sponge, z)
}
