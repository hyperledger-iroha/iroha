//! The verifier equation agrees with the folded witness and stays logarithmic in scalar
//! multiplications.
use super::*;
use crate::{
    ipa::{IpaProof as Proof, verify_ipa_equation},
    params::Params as BackendParams,
    poly::Polynomial as BackendPolynomial,
};
use std::cell::Cell;

type Opening<B> = (
    <B as IpaBackend>::Scalar,
    <B as IpaBackend>::Group,
    <B as IpaBackend>::Scalar,
    Proof<B>,
);

fn scalar<B: IpaBackend>(value: u8) -> B::Scalar {
    let mut wide = [0_u8; 64];
    wide[0] = value;
    B::Scalar::from_uniform(&wide)
}

fn opening<B: IpaBackend>(params: &BackendParams<B>) -> Opening<B> {
    let count = u8::try_from(params.n()).expect("small test domain");
    let polynomial =
        BackendPolynomial::<B>::from_coeffs((1..=count).map(scalar::<B>).collect::<Vec<_>>());
    let commitment = polynomial.commit(params).expect("commitment");
    let z = scalar::<B>(5);
    let (proof, value) = polynomial
        .open(params, &mut Transcript::new("equation"), z, commitment)
        .expect("opening");
    (z, commitment, value, proof)
}

/// Decide one opening with the equation and with the complete folded witness.
fn decide<B: IpaBackend>(
    params: &BackendParams<B>,
    (z, commitment, value, proof): &Opening<B>,
) -> Result<(), Error> {
    let metadata = PolyOpenTranscriptMetadata::default();
    let mut transcript = Transcript::new("equation");
    let decision = BackendPolynomial::<B>::verify_open_with_metadata(
        params,
        &mut transcript,
        *z,
        *commitment,
        *value,
        proof,
        metadata,
    );
    let mut witness_transcript = Transcript::new("equation");
    let witness = BackendPolynomial::<B>::derive_open_verifier_witness_with_metadata(
        params,
        &mut witness_transcript,
        *z,
        *commitment,
        *value,
        proof,
        metadata,
    )
    .map(|_| ());
    assert_eq!(format!("{decision:?}"), format!("{witness:?}"));
    assert_eq!(transcript.cur_digest(), witness_transcript.cur_digest());
    decision
}

fn decisions_match<B: IpaBackend>() {
    for n in [2, 4, 8, 32] {
        let params = BackendParams::<B>::new(n).expect("parameters");
        let honest = opening::<B>(&params);
        decide(&params, &honest).expect("the honest opening verifies");
        let one = B::Scalar::one();
        let refused = |change: &dyn Fn(&mut Opening<B>)| {
            let mut changed: Opening<B> = (
                honest.0,
                honest.1,
                honest.2,
                Proof {
                    l_vec: honest.3.l_vec.clone(),
                    r_vec: honest.3.r_vec.clone(),
                    a_final: honest.3.a_final,
                    b_final: honest.3.b_final,
                },
            );
            change(&mut changed);
            assert!(matches!(
                decide(&params, &changed),
                Err(Error::VerificationFailed)
            ));
        };
        refused(&|o| o.0 = o.0.add(one));
        refused(&|o| o.1 = o.1.mul(params.u()));
        refused(&|o| o.1 = B::Group::identity());
        refused(&|o| o.2 = o.2.add(one));
        refused(&|o| o.3.a_final = o.3.a_final.add(one));
        refused(&|o| o.3.a_final = B::Scalar::zero());
        refused(&|o| o.3.b_final = o.3.b_final.add(one));
        for round in 0..honest.3.rounds() {
            refused(&|o| o.3.l_vec[round] = B::Group::identity());
            refused(&|o| o.3.r_vec[round] = B::Group::identity());
            refused(&|o| o.3.r_vec[round] = o.3.r_vec[round].mul(params.g()[0]));
            refused(&|o| o.3.l_vec[round] = params.h()[0]);
        }
    }
    // The zero polynomial opens with identity commitments in every round.
    let params = BackendParams::<B>::new(8).expect("parameters");
    let zero = BackendPolynomial::<B>::from_coeffs(vec![B::Scalar::zero(); 8]);
    let commitment = zero.commit(&params).expect("commitment");
    assert_eq!(commitment, B::Group::identity());
    let z = B::Scalar::zero();
    let (proof, value) = zero
        .open(&params, &mut Transcript::new("equation"), z, commitment)
        .expect("opening");
    decide(&params, &(z, commitment, value, proof)).expect("the zero opening verifies");
}

#[test]
fn equation_and_folded_witness_decide_every_opening_alike() {
    decisions_match::<PallasBackend>();
    decisions_match::<Bn254Backend>();
}

/// Openings with up to three generated changes, including the number of rounds.
fn generated_openings_match<B: IpaBackend>() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(bound).expect("small bound")).expect("small value")
    };
    let (mut accepted, mut unequal, mut misshapen) = (0, 0, 0);
    for n in [2, 4, 8, 16] {
        let params = BackendParams::<B>::new(n).expect("parameters");
        let honest = opening::<B>(&params);
        for _ in 0..48 {
            let mut changed: Opening<B> = (
                honest.0,
                honest.1,
                honest.2,
                Proof {
                    l_vec: honest.3.l_vec.clone(),
                    r_vec: honest.3.r_vec.clone(),
                    a_final: honest.3.a_final,
                    b_final: honest.3.b_final,
                },
            );
            for _ in 0..next(4) {
                // A zero difference leaves the opening as it is.
                let difference = match next(3) {
                    0 => B::Scalar::zero(),
                    1 => B::Scalar::one(),
                    _ => B::Scalar::zero().sub(scalar::<B>(7)),
                };
                let base = if next(2) == 0 {
                    params.g()[next(n)]
                } else {
                    params.h()[next(n)]
                };
                let proof = &mut changed.3;
                let left = next(proof.l_vec.len().max(1));
                let right = next(proof.r_vec.len().max(1));
                match next(10) {
                    0 => changed.0 = changed.0.add(difference),
                    1 => changed.1 = changed.1.mul(base.pow(difference)),
                    2 => changed.2 = changed.2.add(difference),
                    3 => proof.a_final = proof.a_final.add(difference),
                    4 => proof.b_final = proof.b_final.add(difference),
                    5 => {
                        if let Some(l) = proof.l_vec.get_mut(left) {
                            *l = l.mul(base.pow(difference));
                        }
                    }
                    6 => {
                        if let Some(r) = proof.r_vec.get_mut(right) {
                            *r = r.mul(params.u().pow(difference));
                        }
                    }
                    7 => core::mem::swap(&mut proof.l_vec, &mut proof.r_vec),
                    8 => {
                        proof.l_vec.pop();
                    }
                    _ => proof.r_vec.push(B::Group::identity()),
                }
            }
            match decide(&params, &changed) {
                Ok(()) => accepted += 1,
                Err(Error::VerificationFailed) => unequal += 1,
                Err(_) => misshapen += 1,
            }
        }
    }
    assert!(
        accepted > 0 && unequal > 0 && misshapen > 0,
        "{accepted} accepted, {unequal} unequal, {misshapen} misshapen"
    );
}

#[test]
fn equation_and_folded_witness_decide_generated_openings_alike() {
    generated_openings_match::<PallasBackend>();
    generated_openings_match::<Bn254Backend>();
}

thread_local! {
    static SCALAR_MULTIPLICATIONS: Cell<usize> = const { Cell::new(0) };
    static MSM_BASES: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CountedGroup(pallas::Group);
impl IpaGroup for CountedGroup {
    type Scalar = pallas::Scalar;
    fn identity() -> Self {
        Self(pallas::Group::identity())
    }
    fn mul(self, rhs: Self) -> Self {
        Self(self.0.mul(rhs.0))
    }
    fn inv(self) -> Result<Self, Error> {
        self.0.inv().map(Self)
    }
    fn pow(self, exp: Self::Scalar) -> Self {
        SCALAR_MULTIPLICATIONS.set(SCALAR_MULTIPLICATIONS.get() + 1);
        Self(self.0.pow(exp))
    }
    fn to_bytes(self) -> [u8; 32] {
        self.0.to_bytes()
    }
    fn from_bytes(bytes: &[u8; 32]) -> Result<Self, Error> {
        pallas::Group::from_bytes(bytes).map(Self)
    }
}

#[derive(Clone, Copy, Debug)]
struct CountedBackend;
impl IpaBackend for CountedBackend {
    type Scalar = pallas::Scalar;
    type Group = CountedGroup;
    const CURVE_ID: ZkCurveId = ZkCurveId::Pallas;
    fn derive_group_elem(kind: &[u8], n: u64, i: u64) -> Self::Group {
        CountedGroup(PallasBackend::derive_group_elem(kind, n, i))
    }
    fn msm(bases: &[Self::Group], scalars: &[Self::Scalar]) -> Result<Self::Group, Error> {
        MSM_BASES.set(MSM_BASES.get() + bases.len());
        let bases: Vec<_> = bases.iter().map(|base| base.0).collect();
        PallasBackend::msm(&bases, scalars).map(CountedGroup)
    }
}

#[test]
fn verification_scalar_multiplications_grow_with_the_rounds_not_the_domain() {
    for n in [8, 128] {
        let params = BackendParams::<CountedBackend>::new(n).expect("parameters");
        let (z, commitment, value, proof) = opening::<CountedBackend>(&params);
        SCALAR_MULTIPLICATIONS.set(0);
        MSM_BASES.set(0);
        BackendPolynomial::<CountedBackend>::verify_open(
            &params,
            &mut Transcript::new("equation"),
            z,
            commitment,
            value,
            &proof,
        )
        .expect("the honest opening verifies");
        assert_eq!(SCALAR_MULTIPLICATIONS.get(), 2 * proof.rounds() + 1);
        assert_eq!(MSM_BASES.get(), 2 * n);

        // A wrong folded evaluation vector costs no group operation at all.
        SCALAR_MULTIPLICATIONS.set(0);
        MSM_BASES.set(0);
        let mut changed = proof.clone();
        changed.b_final = changed.b_final.add(pallas::Scalar::one());
        assert!(matches!(
            BackendPolynomial::<CountedBackend>::verify_open(
                &params,
                &mut Transcript::new("equation"),
                z,
                commitment,
                value,
                &changed,
            ),
            Err(Error::VerificationFailed)
        ));
        assert_eq!((SCALAR_MULTIPLICATIONS.get(), MSM_BASES.get()), (0, 0));
    }
}

#[test]
fn equation_rejects_a_foreign_evaluation_vector_length() {
    let params = BackendParams::<PallasBackend>::new(4).expect("parameters");
    let (_, commitment, value, proof) = opening::<PallasBackend>(&params);
    assert!(matches!(
        verify_ipa_equation::<PallasBackend>(
            &params,
            &mut Transcript::new("equation"),
            &[pallas::Scalar::one(); 3],
            commitment,
            value,
            &proof,
        ),
        Err(Error::DimensionMismatch {
            expected: 4,
            actual: 3
        })
    ));
}

#[test]
fn malformed_proof_bytes_are_refused_before_generators_are_derived() {
    // Only this test uses the size, so a registry entry can come from this envelope alone.
    const N: u32 = 1 << 11;
    let mut envelope = sample_pallas_envelope(8, "order");
    envelope.params.n = N;
    envelope.public.n = N;
    let point = envelope.proof.l[0];
    envelope.proof.l = vec![point; 11];
    envelope.proof.r = vec![point; 11];
    for (curve, registered) in [
        (
            ZkCurveId::Pallas,
            crate::params::params_registry_contains_for_tests::<PallasBackend> as fn(usize) -> bool,
        ),
        (
            ZkCurveId::Bn254,
            crate::params::params_registry_contains_for_tests::<Bn254Backend>,
        ),
    ] {
        let mut malformed = envelope.clone();
        malformed.params.curve_id = curve.as_u16();
        malformed.public.curve_id = curve.as_u16();
        malformed.proof.r[10] = [0xff; 32];
        assert!(matches!(
            nh::decode_envelope(&malformed),
            Err(Error::InvalidEncoding)
        ));
        assert!(!registered(N as usize), "{curve:?}");
    }
}
