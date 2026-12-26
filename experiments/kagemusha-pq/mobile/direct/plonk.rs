//! Replay the PLONK challenges and enforce both quotient identities against
//! the verifier's own public columns. No prover data reaches this verifier.

use super::*;
use plonky2::{
    fri::FriParamsObserve,
    plonk::{vanishing_poly::eval_vanishing_poly, vars::EvaluationVars},
};
use rayon::prelude::*;

pub(super) fn domain() -> Vec<F> {
    b"KP/BATCH/PUBLIC/N15-D21-Q64-T68-R32-K1024"
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .collect()
}

// Check the original parent geometry separately from the masking layout.
fn parent_geometry(degree_bits: usize, lde_bits: usize) -> bool {
    degree_bits == LOG_N && lde_bits == LOG_N + RATE
}

pub(super) fn geometry(v: &Verifier) -> Result<()> {
    let c = &v.data.common;
    ensure!(
        parent_geometry(c.degree_bits(), c.fri_params.lde_bits())
            && c.config.fri_config.cap_height == 0
            && c.config.zero_knowledge
            && c.num_lookup_polys == 0
            && c.luts.is_empty()
            && c.config.num_challenges == NEXT
            && c.config.num_wires == WIDTHS[0]
            && (c.num_partial_products + 1) * NEXT == WIDTHS[1]
            && c.quotient_degree_factor * NEXT == WIDTHS[2]
            && c.num_public_inputs == WIDTH + 8,
        "unsupported PLONK geometry"
    );
    Ok(())
}

pub(super) fn transcript(
    v: &Verifier,
    inputs: &[F],
    roots: &[Digest; 3],
    claims: &mut [E],
) -> Result<(Sponge, E, Vec<E>)> {
    geometry(v)?;
    let common = &v.data.common;
    let vk = &v.data.verifier_only;
    let mut public = inputs.to_vec();
    public.extend(vk.circuit_digest.elements);
    public.extend(vk.constants_sigmas_cap.0[0].elements);
    ensure!(public.len() == common.num_public_inputs && claims.len() == COLUMNS + NEXT);
    let pi_hash = H::hash_no_pad(&public);
    let mut sponge = Sponge::new();
    sponge.observe_elements(&domain());
    common.fri_params.observe(&mut sponge);
    sponge.observe_hash::<H>(vk.circuit_digest);
    sponge.observe_hash::<H>(pi_hash);
    sponge.observe_hash::<H>(roots[0]);
    let betas = sponge.get_n_challenges(NEXT);
    let gammas = sponge.get_n_challenges(NEXT);
    sponge.observe_hash::<H>(roots[1]);
    let alphas = sponge.get_n_challenges(NEXT);
    sponge.observe_hash::<H>(roots[2]);
    let z = sponge.get_extension_challenge::<2>();
    let zn = z.exp_power_of_2(LOG_N);
    ensure!(zn != E::ONE, "subgroup challenge");
    let powers: Vec<_> = z.powers().take(common.degree()).collect();
    let fixed: Vec<E> = v
        .public_oracle()?
        .polynomials
        .par_iter()
        .map(|poly| {
            poly.coeffs
                .iter()
                .zip(&powers)
                .map(|(&c, x)| FieldExtension::<2>::scalar_mul(x, c))
                .sum()
        })
        .collect();
    let w = WIDTHS[0];
    let q = w + WIDTHS[1];
    let vars = EvaluationVars {
        local_constants: &fixed[common.constants_range()],
        local_wires: &claims[..w],
        public_inputs_hash: &pi_hash,
    };
    let vanishing = eval_vanishing_poly::<F, 2>(
        common,
        z,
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
    ensure!(vanishing.len() == NEXT);
    super::super::quotient::restore(&mut claims[q..COLUMNS], zn, &vanishing)?;
    for (v, chunk) in vanishing
        .iter()
        .zip(claims[q..COLUMNS].chunks_exact(common.quotient_degree_factor))
    {
        ensure!(
            *v == (zn - E::ONE) * reduce_with_powers(chunk, zn),
            "PLONK quotient mismatch"
        );
    }
    for claim in claims.iter().chain(&fixed) {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(claim));
    }
    Ok((sponge, z, fixed))
}

#[test]
fn parent_geometry_is_independent_of_the_masked_domain() {
    let config = crate::suite::config();
    let params = config.fri_config.fri_params(LOG_N, config.zero_knowledge);
    assert!(parent_geometry(params.degree_bits, params.lde_bits()));
    assert!(!parent_geometry(params.degree_bits, DEPTH + 1));
    assert!(!parent_geometry(LOG_N - 1, params.lde_bits()));
}
