//! Exact subset interpolation and its allocation-free checked-share boundary.

use super::*;
use crate::test_allocations::without_allocations;

const PAYLOAD: &[u8] = b"original-checked-partial-interpolation";

fn signed_partials() -> (AdaptiveFixture, Vec<DasRenPartialSignature<BeaconPurpose>>) {
    let fixture = adaptive_fixture();
    let mut rng = ChaCha20Rng::from_seed([0x6d; 32]);
    let partials = (1..=fixture.transcript.session().committee_size())
        .map(|index| {
            adaptive_secret(&fixture, index)
                .sign_payload_with_rng(&fixture.transcript, PAYLOAD, &mut rng)
                .expect("actual session-bound partial proof")
        })
        .collect();
    (fixture, partials)
}

#[test]
fn checked_interpolation_has_no_allocation_and_preserves_every_accepted_subset() {
    let (fixture, partials) = signed_partials();
    // The three fixture dealers have unblinded constants 11, 12 and 13.
    // This independent direct BLS signature pins the exact bytes, rather than
    // only comparing two executions of the changed interpolation routine.
    let expected = sign(fixture.transcript.session(), 36, PAYLOAD);
    let expected_seed = fixture
        .transcript
        .finalized_seed(PAYLOAD, &expected)
        .expect("direct group signature is valid");
    let mut accepted = 0;
    for mask in 1_u8..16 {
        if mask.count_ones() < u32::from(fixture.transcript.session().threshold()) {
            continue;
        }
        // Input ownership and real representation proofs precede the measured
        // interpolation boundary, exactly as in combine_partial_signatures.
        let subset: Vec<_> = partials
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1_u8 << *index) != 0)
            .map(|(_, partial)| *partial)
            .collect();
        for partial in &subset {
            fixture
                .transcript
                .verify_partial_signature(PAYLOAD, partial)
                .expect("checked original proof");
        }
        let point = without_allocations(|| interpolate_partial_signatures(&subset))
            .expect("borrowed original checked shares interpolate");
        if let [first, second] = subset.as_slice() {
            let indices = [first.index, second.index];
            let direct = subset.iter().fold(G1Projective::identity(), |sum, share| {
                sum + G1Projective::from(decode_g1(&share.sigma).unwrap())
                    * direct_lagrange_weight(share.index, &indices)
            });
            let verify = fixture.transcript.partial_verifier(PAYLOAD);
            let pair = without_allocations(|| {
                interpolate_two_points(
                    (first.index, verify(first)?),
                    (second.index, verify(second)?),
                )
            })
            .expect("interpolate both proof-verified points");
            assert_eq!(pair, direct, "two-seat interpolation at {indices:?}");
        }
        assert_eq!(point.to_affine().to_compressed(), *expected.as_bytes());
        let actual = fixture
            .transcript
            .combine_partial_signatures(PAYLOAD, &subset)
            .expect("all canonical threshold-or-larger subsets remain accepted");
        assert_eq!(actual.as_bytes(), expected.as_bytes());
        assert_eq!(
            fixture.transcript.finalized_seed(PAYLOAD, &actual).unwrap(),
            expected_seed
        );
        accepted += 1;
    }
    assert_eq!(accepted, 11, "six pairs, four triples and the complete set");
}

fn direct_lagrange_weight(index: u16, indices: &[u16]) -> Scalar {
    let x = Scalar::from(u64::from(index));
    let mut numerator = Scalar::ONE;
    let mut denominator = Scalar::ONE;
    for &other in indices {
        if other != index {
            let y = Scalar::from(u64::from(other));
            numerator *= -y;
            denominator *= x - y;
        }
    }
    numerator * denominator.invert().unwrap()
}

#[test]
fn batch_lagrange_weights_match_individual_inversions_and_reconstruct_polynomials() {
    let all: [u16; THRESHOLD_BLS_MAX_COMMITTEE_SIZE_V1 as usize] =
        core::array::from_fn(|index| u16::try_from(index + 1).unwrap());
    let sparse: [u16; THRESHOLD_BLS_MAX_COMMITTEE_SIZE_V1 as usize] =
        core::array::from_fn(|index| u16::try_from(index * 2 + 1).unwrap());
    for committee in (4..=usize::from(THRESHOLD_BLS_MAX_COMMITTEE_SIZE_V1)).step_by(3) {
        let threshold = (committee - 1) / 3 + 1;
        for indices in [
            &all[..threshold],
            &all[committee - threshold..committee],
            &sparse[..threshold],
            &all[..committee],
        ] {
            assert!(indices.iter().all(|index| usize::from(*index) <= committee));
            let weights = without_allocations(|| lagrange_weights_at_zero(indices.iter().copied()));
            assert_eq!(weights.len(), indices.len());
            for (&index, weight) in indices.iter().zip(&weights) {
                assert_eq!(*weight, direct_lagrange_weight(index, indices));
            }
            for degree in 0..threshold {
                // p(x) = 1 + 2x + ... + (degree + 1)x^degree.
                // Reconstructing p(0) must yield one for every permitted size,
                // including sparse seats and accepted supersets of threshold.
                let constant = without_allocations(|| {
                    indices.iter().zip(&weights).fold(
                        Scalar::from(0_u64),
                        |sum, (index, weight)| {
                            let x = Scalar::from(u64::from(*index));
                            let value =
                                (0..=degree).rev().fold(Scalar::from(0_u64), |acc, power| {
                                    acc * x + Scalar::from(u64::try_from(power + 1).unwrap())
                                });
                            sum + value * weight
                        },
                    )
                });
                assert_eq!(constant, Scalar::from(1_u64));
            }
        }
    }
}

#[test]
fn interpolation_keeps_count_session_order_and_proof_error_precedence() {
    let (fixture, partials) = signed_partials();
    let combine = |subset: &[DasRenPartialSignature<BeaconPurpose>]| {
        fixture
            .transcript
            .combine_partial_signatures(PAYLOAD, subset)
    };
    for subset in [
        &partials[..0],
        &partials[..1],
        &[partials[0]; 5][..],
        &[partials[1], partials[0]][..],
        &[partials[0], partials[0]][..],
    ] {
        assert_eq!(
            combine(subset),
            Err(ThresholdBlsError::NonCanonicalPartialSignatureSet)
        );
    }

    let mut forged = partials[0];
    forged.z_r = (decode_scalar(&forged.z_r).unwrap() + Scalar::from(1_u64)).to_bytes_be();
    // Proof failure in an earlier share wins over a later duplicate index.
    assert_eq!(
        combine(&[forged, partials[1], partials[1]]),
        Err(ThresholdBlsError::InvalidPartialSignatureProof)
    );
    // Every proof is still checked once the shared message and generators
    // have been initialized by an earlier valid share.
    let mut forged_later = partials[1];
    forged_later.z_u = (decode_scalar(&forged_later.z_u).unwrap() + Scalar::ONE).to_bytes_be();
    assert_eq!(
        combine(&[partials[0], forged_later]),
        Err(ThresholdBlsError::InvalidPartialSignatureProof)
    );
    // Count rejection still precedes the first proof.
    assert_eq!(
        combine(&[forged]),
        Err(ThresholdBlsError::NonCanonicalPartialSignatureSet)
    );
    // A share's context/index is checked before its proof.
    let mut foreign = forged;
    foreign.session_id = binding(99);
    assert_eq!(
        combine(&[foreign, partials[1]]),
        Err(ThresholdBlsError::NonCanonicalPartialSignatureSet)
    );
    let mut absent = forged;
    absent.index = 0;
    assert_eq!(
        combine(&[absent, partials[1]]),
        Err(ThresholdBlsError::NonCanonicalPartialSignatureSet)
    );
    let oversized = vec![0_u8; THRESHOLD_BLS_MAX_MESSAGE_PAYLOAD_BYTES_V1 + 1];
    assert_eq!(
        fixture
            .transcript
            .combine_partial_signatures(&oversized, &[absent, partials[1]]),
        Err(ThresholdBlsError::NonCanonicalPartialSignatureSet)
    );
    assert_eq!(
        fixture
            .transcript
            .combine_partial_signatures(&oversized, &[partials[0], absent]),
        Err(ThresholdBlsError::MessageTooLarge)
    );
    absent.index = fixture.transcript.session().committee_size() + 1;
    assert_eq!(
        combine(&[absent, partials[1]]),
        Err(ThresholdBlsError::NonCanonicalPartialSignatureSet)
    );
    assert_eq!(
        fixture
            .transcript
            .combine_partial_signatures(b"foreign-pulse", &partials[..2]),
        Err(ThresholdBlsError::InvalidPartialSignatureProof)
    );
}
