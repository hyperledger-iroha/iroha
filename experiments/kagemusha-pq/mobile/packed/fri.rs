//! Fixed-geometry FRI tail over a combined polynomial, starting immediately
//! before alpha. The caller must authenticate every returned initial value
//! against its own commitments at the exact returned index, in query order.

use crate::{
    F,
    suite::{Config, H},
};
use anyhow::{Result, ensure};
use plonky2::{
    field::{
        extension::{flatten, quadratic::QuadraticExtension},
        polynomial::PolynomialCoeffs,
        types::{Field, Field64, PrimeField64},
    },
    fri::{
        FriChallenger, FriParams, FriReductionStrategy,
        oracle::PolynomialBatch,
        proof::{FriInitialTreeProof, FriProof, FriQueryRound, FriQueryStep},
        prover::fri_proof,
        verifier::{compute_evaluation, fri_verify_proof_of_work},
    },
    hash::{
        hash_types::HashOut,
        merkle_proofs::{MerkleProof, verify_merkle_proof_to_cap},
        merkle_tree::MerkleCap,
    },
    iop::challenger::Challenger,
    util::{reverse_bits, timing::TimingTree},
};

type E = QuadraticExtension<F>;
const DEGREE_BITS: usize = 17;
const DOMAIN_BITS: usize = 23;
const QUERY_COUNT: usize = 22;
const STEP_BITS: usize = 4;
const ARITY: usize = 1 << STEP_BITS;
const DEPTHS: [usize; 3] = [19, 15, 11];
const FINAL_LEN: usize = 32;
/// Exact number of base-field words on the wire. Indices are derived.
pub(super) const WORDS: usize = 4 * DEPTHS.len()
    + 2 * FINAL_LEN
    + 1
    + QUERY_COUNT * (2 * ARITY * DEPTHS.len() + 4 * (DEPTHS[0] + DEPTHS[1] + DEPTHS[2]));
const _: () = assert!(WORDS == 6149 && (1 << DEGREE_BITS) == FINAL_LEN * ARITY * ARITY * ARITY);

/// The 17-bit degree uses three four-bit folds, ending at 32 coefficients.
/// The initial salted trees are an independent obligation of the caller.
pub(super) fn params() -> FriParams {
    let suite = crate::suite::config();
    assert_eq!(suite.security_bits, 128);
    let mut config = suite.fri_config;
    assert_eq!(
        (
            config.rate_bits,
            config.cap_height,
            config.proof_of_work_bits,
            config.num_query_rounds
        ),
        (DOMAIN_BITS - DEGREE_BITS, 0, 1, QUERY_COUNT)
    );
    config.reduction_strategy = FriReductionStrategy::Fixed(vec![STEP_BITS; DEPTHS.len()]);
    config.fri_params(DEGREE_BITS, false)
}

/// The standard proof object, with no initial-oracle witnesses in its rounds.
#[derive(Clone, Debug)]
pub(super) struct Tail {
    pub(super) proof: FriProof<F, H, 2>,
}

impl Tail {
    fn shape(&self) -> Result<()> {
        let p = &self.proof;
        ensure!(
            p.commit_phase_merkle_caps.len() == DEPTHS.len()
                && p.commit_phase_merkle_caps
                    .iter()
                    .all(|cap| cap.0.len() == 1)
                && p.final_poly.coeffs.len() == FINAL_LEN
                && p.query_round_proofs.len() == QUERY_COUNT,
            "wrong FRI dimensions"
        );
        for round in &p.query_round_proofs {
            ensure!(
                round.initial_trees_proof.evals_proofs.is_empty()
                    && round.steps.len() == DEPTHS.len()
                    && round
                        .steps
                        .iter()
                        .zip(DEPTHS)
                        .all(|(s, depth)| s.evals.len() == ARITY
                            && s.merkle_proof.siblings.len() == depth),
                "wrong FRI query shape"
            );
        }
        Ok(())
    }

    /// Caps, final coefficients, nonce, then each query in transcript order.
    /// For each step encode all 16 evaluations, then the bottom-up siblings.
    pub(super) fn words(&self) -> Vec<u64> {
        self.shape().expect("only encode a validated FRI tail");
        let p = &self.proof;
        let mut out = Vec::with_capacity(WORDS);
        let mut put = |xs: &[F]| out.extend(xs.iter().map(PrimeField64::to_canonical_u64));
        for cap in &p.commit_phase_merkle_caps {
            put(&cap.0[0].elements);
        }
        for x in &p.final_poly.coeffs {
            put(&x.0);
        }
        put(&[p.pow_witness]);
        for round in &p.query_round_proofs {
            for step in &round.steps {
                for x in &step.evals {
                    put(&x.0);
                }
                for h in &step.merkle_proof.siblings {
                    put(&h.elements);
                }
            }
        }
        assert_eq!(out.len(), WORDS);
        out
    }

    /// Validate the entire fixed-width input before allocating proof vectors.
    pub(super) fn read(words: &[u64]) -> Result<Self> {
        ensure!(
            words.len() == WORDS && words.iter().all(|&w| w < F::ORDER),
            "invalid FRI width or noncanonical field word"
        );
        let mut fields = words.iter().copied().map(F::from_canonical_u64);
        let mut next = || fields.next().expect("checked fixed FRI dimensions");
        let commit_phase_merkle_caps = (0..DEPTHS.len())
            .map(|_| {
                MerkleCap(vec![HashOut {
                    elements: std::array::from_fn(|_| next()),
                }])
            })
            .collect();
        let final_poly = PolynomialCoeffs::new(
            (0..FINAL_LEN)
                .map(|_| QuadraticExtension([next(), next()]))
                .collect(),
        );
        let pow_witness = next();
        let mut query_round_proofs = Vec::with_capacity(QUERY_COUNT);
        for _ in 0..QUERY_COUNT {
            let mut steps = Vec::with_capacity(DEPTHS.len());
            for depth in DEPTHS {
                let evals = (0..ARITY)
                    .map(|_| QuadraticExtension([next(), next()]))
                    .collect();
                let siblings = (0..depth)
                    .map(|_| HashOut {
                        elements: std::array::from_fn(|_| next()),
                    })
                    .collect();
                steps.push(FriQueryStep {
                    evals,
                    merkle_proof: MerkleProof { siblings },
                });
            }
            query_round_proofs.push(FriQueryRound {
                initial_trees_proof: FriInitialTreeProof {
                    evals_proofs: Vec::new(),
                },
                steps,
            });
        }
        ensure!(fields.next().is_none());
        let tail = Self {
            proof: FriProof {
                commit_phase_merkle_caps,
                query_round_proofs,
                final_poly,
                pow_witness,
            },
        };
        tail.shape()?;
        Ok(tail)
    }
}

fn distinct(indices: &[usize]) -> Result<()> {
    ensure!(indices.len() == QUERY_COUNT);
    for (i, &x) in indices.iter().enumerate() {
        ensure!(
            x < 1 << DOMAIN_BITS && indices[..i].iter().all(|&other| other >> 2 != x >> 2),
            "invalid or repeated FRI quartet"
        );
    }
    Ok(())
}

/// Generate a real degree-bounded FFT proof with the standard backend.
/// The input may omit trailing zero coefficients. The domain stays fixed.
pub(super) fn prove(coeffs: Vec<E>, c: &mut Challenger<F, H>) -> Result<(Tail, Vec<usize>)> {
    ensure!(
        !coeffs.is_empty() && coeffs.len() <= 1 << DEGREE_BITS,
        "invalid combined polynomial length"
    );
    let fri = params();
    let mut padded = PolynomialCoeffs::new(coeffs);
    padded.pad(fri.lde_size())?;
    let values = PolynomialBatch::<F, Config, 2>::fri_lde(&padded, fri.config.rate_bits);
    let mut prover = c.clone();
    let _alpha = prover.get_extension_challenge::<2>();
    let proof = fri_proof::<F, Config, 2>(
        &[],
        padded,
        values,
        &mut prover,
        &fri,
        None,
        None,
        &mut TimingTree::default(),
    );
    let tail = Tail { proof };
    let mut checked = c.clone();
    let expected = verify(&tail, &mut checked)?;
    ensure!(
        prover.sponge_state() == checked.sponge_state()
            && prover.input_buffer() == checked.input_buffer()
            && prover.get_n_challenges(16) == checked.clone().get_n_challenges(16),
        "inconsistent FRI transcript"
    );
    *c = checked;
    Ok((tail, expected.into_iter().map(|(i, _)| i).collect()))
}

/// Verify all FRI layers and return the expected initial polynomial values.
/// The caller must check those values against the first-layer openings.
#[must_use = "initial-oracle consistency still has to be checked"]
pub(super) fn verify(tail: &Tail, c: &mut Challenger<F, H>) -> Result<Vec<(usize, E)>> {
    tail.shape()?;
    let fri = params();
    let p = &tail.proof;
    let mut transcript = c.clone();
    let ch = transcript.fri_challenges::<Config, 2>(
        &p.commit_phase_merkle_caps,
        &p.final_poly,
        p.pow_witness,
        DEGREE_BITS,
        &fri.config,
        None,
        None,
    );
    fri_verify_proof_of_work::<F, 2>(ch.fri_pow_response, &fri.config)?;
    distinct(&ch.fri_query_indices)?;
    let root = F::primitive_root_of_unity(DOMAIN_BITS);
    let mut expected = Vec::with_capacity(QUERY_COUNT);
    for (&index, round) in ch.fri_query_indices.iter().zip(&p.query_round_proofs) {
        let mut i = index;
        let mut x = F::coset_shift() * root.exp_u64(reverse_bits(i, DOMAIN_BITS) as u64);
        let mut value = round.steps[0].evals[i % ARITY];
        expected.push((i, value));
        for (j, step) in round.steps.iter().enumerate() {
            let slot = i % ARITY;
            i >>= STEP_BITS;
            ensure!(step.evals[slot] == value, "FRI fold mismatch");
            verify_merkle_proof_to_cap::<F, H>(
                flatten::<F, 2>(&step.evals),
                i,
                &p.commit_phase_merkle_caps[j],
                &step.merkle_proof,
            )?;
            value = compute_evaluation::<F, 2>(x, slot, STEP_BITS, &step.evals, ch.fri_betas[j]);
            x = x.exp_power_of_2(STEP_BITS);
        }
        ensure!(
            p.final_poly.eval(x.into()) == value,
            "FRI final value mismatch"
        );
    }
    *c = transcript;
    Ok(expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_geometry_and_quartet_indices() {
        let settings = params();
        assert_eq!(settings.lde_size(), 1 << 23);
        assert_eq!(settings.reduction_arity_bits, [4, 4, 4]);
        assert_eq!(settings.final_poly_len(), 32);
        let mut positions: Vec<_> = (0..QUERY_COUNT).map(|i| i * 4).collect();
        assert!(distinct(&positions).is_ok());
        assert!(distinct(&positions[1..]).is_err());
        positions[1] = 3;
        assert!(distinct(&positions).is_err());
        positions[1] = 1 << DOMAIN_BITS;
        assert!(distinct(&positions).is_err());
        assert!(prove(Vec::new(), &mut Challenger::new()).is_err());
        assert!(
            prove(
                vec![E::ZERO; (1 << DEGREE_BITS) + 1],
                &mut Challenger::new()
            )
            .is_err()
        );
    }

    #[test]
    fn fft_commitment_and_all_query_obligations() -> Result<()> {
        let coefficients: Vec<_> = (0..1usize << DEGREE_BITS)
            .map(|i| {
                QuadraticExtension([
                    F::from_canonical_usize(i + 17),
                    F::from_canonical_usize(3 * i + 7),
                ])
            })
            .collect();
        let mut before = Challenger::<F, H>::new();
        before.observe_elements(&[F::ONE, F::TWO]);
        let mut committed = before.clone();
        // One worker fixes the backend's find_any work search in this test.
        let (tail, indices) = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()?
            .install(|| prove(coefficients.clone(), &mut committed))?;
        let wire = tail.words();
        assert_eq!(wire.len(), 6149);
        let read = Tail::read(&wire)?;
        assert_eq!(read.words(), wire);
        assert_eq!(read.proof, tail.proof);
        let mut verifier = before.clone();
        let expected = verify(&read, &mut verifier)?;
        assert_eq!(expected.len(), QUERY_COUNT);
        let mut manual = before.clone();
        let _alpha = manual.get_extension_challenge::<2>();
        let mut folded = coefficients.clone();
        for cap in &tail.proof.commit_phase_merkle_caps {
            manual.observe_cap::<H>(cap);
            let beta = manual.get_extension_challenge::<2>();
            folded = folded
                .chunks_exact(ARITY)
                .map(|e| e.iter().rev().fold(E::ZERO, |x, &v| x * beta + v))
                .collect();
        }
        assert_eq!(folded, tail.proof.final_poly.coeffs);
        manual.observe_extension_elements::<2>(&folded);
        manual.observe_element(tail.proof.pow_witness);
        assert!(manual.get_challenge().to_canonical_u64().leading_zeros() >= 1);
        for (&index, (i, y)) in indices.iter().zip(expected) {
            assert_eq!(
                manual.get_challenge().to_canonical_u64() as usize & ((1 << DOMAIN_BITS) - 1),
                index
            );
            assert_eq!(i, index);
            let x: E = (F::coset_shift()
                * F::primitive_root_of_unity(DOMAIN_BITS)
                    .exp_u64(reverse_bits(i, DOMAIN_BITS) as u64))
            .into();
            assert_eq!(
                coefficients.iter().rev().fold(E::ZERO, |v, &c| v * x + c),
                y
            );
        }
        let next = manual.get_n_challenges(16);
        assert_eq!(next, committed.get_n_challenges(16));
        assert_eq!(next, verifier.get_n_challenges(16));
        assert!(Tail::read(&wire[..WORDS - 1]).is_err());
        let mut invalid = wire.clone();
        invalid.push(0);
        assert!(Tail::read(&invalid).is_err());
        invalid.pop();
        invalid[WORDS - 1] = F::ORDER;
        assert!(Tail::read(&invalid).is_err());
        for level in 0..3 {
            let mut changed = tail.clone();
            changed.proof.query_round_proofs[0].steps[level]
                .merkle_proof
                .siblings[0]
                .elements[1] += F::ONE;
            assert!(verify(&changed, &mut before.clone()).is_err());
            let mut short = tail.clone();
            short.proof.query_round_proofs[0].steps[level].evals.pop();
            assert!(verify(&short, &mut before.clone()).is_err());
        }
        Ok(())
    }
}
