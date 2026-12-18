//! Replay the PLONK challenges and enforce both quotient identities against
//! the verifier's own public columns. No prover data reaches this verifier.

use super::*;
use plonky2::{
    fri::FriParamsObserve,
    plonk::{vanishing_poly::eval_vanishing_poly, vars::EvaluationVars},
};
use rayon::prelude::*;

pub(super) fn domain() -> Vec<F> {
    b"KP/DIRECT/1/N15-R6-Q64-RADIX4"
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .collect()
}

pub(super) fn geometry(v: &Verifier) -> Result<()> {
    let c = &v.data.common;
    ensure!(
        c.degree_bits() == LOG_N
            && c.fri_params.lde_bits() == DEPTH + 2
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
    roots: &[Digest; 4],
    claims: &[E],
) -> Result<(Sponge, E)> {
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
    for (v, chunk) in vanishing
        .iter()
        .zip(claims[q..COLUMNS].chunks_exact(common.quotient_degree_factor))
    {
        ensure!(
            *v == (zn - E::ONE) * reduce_with_powers(chunk, zn),
            "PLONK quotient mismatch"
        );
    }
    for claim in claims {
        sponge.observe_elements(&FieldExtension::<2>::to_basefield_array(claim));
    }
    sponge.observe_hash::<H>(roots[3]);
    Ok((sponge, z))
}
