//! Checked Keccak-f batch verifier for the experimental Sumeragi XMSS relation.
//!
//! The caller derives the public statement independently and verifies the XMSS
//! wiring sumcheck. This kernel checks one virtual Keccak reduction against
//! a compact authenticated stack. It has no bytecode or execution path.

#![forbid(unsafe_code)]

// Cargo uses its private build output. An isolated rustc run can use
// `python3 prepare.py` without building the enclosing experiment.
#[cfg(kernel_cargo_build)]
include!(concat!(env!("OUT_DIR"), "/verifier.rs"));
#[cfg(not(kernel_cargo_build))]
include!("../generated/verifier.rs");

mod stack;

use std::rc::Rc;

use field::powers;
use hash::Digest;
use keccak::{KeccakShape, verify_keccak};
use layout::{K_BITS, KECCAK_DEPTH};
use multilinear::dot;
use ring_switch::{RING_MAP_WIDTH, ring_coefficients, ring_target, ring_weight};
use whir::{KeccakTree, derive_config, verify_whir};

pub use field::{E, K};
pub use multilinear::{eq_eval, eq_kernel};
pub use stack::StackLayout;
pub use transcript::{Read, Transcript};

/// The virtual instance point, input bit weights and value, then output bit
/// weights and value. Each weight vector covers all 1,600 bits.
pub type WiringClaims = (Vec<E>, Vec<E>, E, Vec<E>, E);

/// A point in the compact stack and its 64 bit-slice evaluations.
pub type StackOpening = (Vec<E>, Vec<E>);

/// Evaluate the initial-state weights at the slot point. Remaining slots
/// hold committed intermediate states or padding, with zero input weight.
fn input_slice_weights(weights: &[E], slots: &[E]) -> [E; 64] {
    let lanes = weights.as_chunks::<64>().0;
    std::array::from_fn(|bit| {
        lanes
            .iter()
            .zip(slots)
            .map(|(lane, &s)| lane[bit] * s)
            .sum()
    })
}

/// Read the tail immediately after the virtual reduction, before sampling
/// the ring map. A single block needs no additional scalars.
fn read_tail(
    transcript: &mut Transcript<'_>,
    split: bool,
) -> Result<Option<Vec<E>>, VerifierError> {
    split.then(|| transcript.next_scalars(K_BITS)).transpose()
}

/// Sample one ring map once both local points and slices are bound. Each
/// claim uses that same map at its own point in the joint stack.
fn ring_claims(
    transcript: &mut Transcript<'_>,
    openings: Vec<StackOpening>,
) -> Vec<StackClaim<'static>> {
    let challenges = transcript.samples(2 * RING_MAP_WIDTH);
    let (f, g) = challenges.split_at(RING_MAP_WIDTH);
    let coefficients = Rc::new(ring_coefficients(f, g));
    let mut claims: Vec<StackClaim<'static>> = Vec::with_capacity(openings.len() + 1);
    for (point, slices) in openings {
        let coefficients = Rc::clone(&coefficients);
        let weight = move |r: &[E]| ring_weight(&point, r, &coefficients);
        claims.push((Box::new(weight), ring_target(&slices, f, g)));
    }
    claims
}

/// Verify the wiring, virtual permutation reduction and joint polynomial opening.
///
/// The caller must bind the expected shapes, public votes, keys and signer
/// order into the statement and supply the trusted relation verifier as
/// `wiring`. The `log_steps` slice specifies one or two strictly decreasing
/// base-two logarithms of permutation counts, each at least ten. The callback
/// follows the single commitment and out-of-domain evaluation. It provides
/// one claim for the depth-12 Keccak reduction. Its instance point has
/// `log_steps[0]` coordinates plus one if there are two blocks. The local
/// openings share one ring map and one WHIR opening at inverse rate 4.
///
/// # Errors
/// Rejects unsupported dimensions, invalid wiring or permutation and opening
/// claims, malformed encodings, missing bytes and trailing data.
pub fn verify_xmss_kernel(
    iv: [u8; 32],
    statement: [u8; 32],
    log_steps: &[usize],
    proof: &[u8],
    wiring: impl FnOnce(&mut Transcript<'_>) -> Result<WiringClaims, VerifierError>,
) -> Result<(), VerifierError> {
    let layout = StackLayout::new(log_steps).ok_or(VerifierError::CommittedSize)?;
    let shape = KeccakShape {
        log_steps: layout.virtual_steps_log(),
        depth: KECCAK_DEPTH,
    };
    let mut transcript = Transcript::new(proof, Digest(iv), Digest(statement), true);
    let root = transcript.next_digest()?;
    let ood = read_ood(&mut transcript, layout.log)?;
    let (instance, inputs, input_value, outputs, output_value) = wiring(&mut transcript)?;
    // The checked reduction validates the point and both weight dimensions
    // before reading its first scalar.
    let (point, slices) = verify_keccak(
        &mut transcript,
        shape,
        &instance,
        (&outputs, output_value),
        (&inputs, input_value),
    )?;
    let tail = read_tail(&mut transcript, log_steps.len() == 2)?;
    let local = layout.split_opening(point, slices, tail)?;
    let mut opening = ring_claims(&mut transcript, local);
    opening.push(ood);
    verify_stacked_opening(&mut transcript, root, layout.log, layout.lanes, 2, &opening)?;
    transcript.finish().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use keccak::BITS;

    #[test]
    fn raw_weights_use_only_the_initial_state_lanes() {
        let mut weights = vec![E::ZERO; BITS];
        weights[0] = E::new(3, 1, 2);
        weights[BITS - 1] = E::new(9, 2, 7);
        let mut slots = [E::ONE; 64];
        slots[0] = E::new(2, 4, 1);
        slots[24] = E::new(3, 2, 4);
        let mut expected = [E::ZERO; 64];
        expected[0] = slots[0] * weights[0];
        expected[63] = slots[24] * weights[BITS - 1];
        assert_eq!(input_slice_weights(&weights, &slots), expected);
        slots[25..].fill(E::ZERO);
        assert_eq!(input_slice_weights(&weights, &slots), expected);
    }

    #[test]
    fn malformed_domain_lists_fail_before_reading_the_proof() {
        for logs in [
            &[][..],
            &[0],
            &[9],
            &[27],
            &[usize::MAX],
            &[11, 0],
            &[26, 9],
            &[26, 25], // Both fit separately, but the joint stack is too large.
            &[11, 11],
            &[10, 11],
            &[12, 11, 10],
        ] {
            assert_eq!(
                verify_xmss_kernel([1; 32], [2; 32], logs, &[], |_| unreachable!()),
                Err(VerifierError::CommittedSize),
                "logs {logs:?}",
            );
        }
    }

    #[test]
    fn truncated_joint_root_or_evaluation_fails_before_wiring() {
        for logs in [&[10][..], &[24, 10]] {
            for len in 0..56 {
                let proof = &[0; 56][..len];
                assert_eq!(
                    verify_xmss_kernel([1; 32], [2; 32], logs, proof, |_| unreachable!()),
                    Err(VerifierError::ProofExhausted),
                    "logs {logs:?}, prefix length {len}",
                );
            }
        }
    }

    fn claim(log: usize) -> WiringClaims {
        (
            vec![E::ZERO; log],
            vec![E::ONE; BITS],
            E::ONE,
            vec![E::ONE; BITS],
            E::ZERO,
        )
    }

    #[test]
    fn wiring_follows_one_root_and_one_joint_evaluation() {
        let proof = &std::array::from_fn::<_, 56, _>(|i| i as u8);
        for (logs, joint_log, virtual_steps) in [
            (&[10][..], 16, 10),
            (&[11, 10], 18, 12),
            (&[12, 10], 18, 13),
            (&[24, 10], 30, 25),
        ] {
            let mut reference = Transcript::new(proof, Digest([1; 32]), Digest([2; 32]), true);
            reference.next_digest().unwrap();
            let _ = reference.samples(joint_log);
            reference.next_scalar().unwrap();
            let mut called = false;
            let result = verify_xmss_kernel([1; 32], [2; 32], logs, proof, |t| {
                called = true;
                assert!(t.checked());
                assert_eq!(t.scalars_read(), 3);
                assert_eq!(t.sample(), reference.sample());
                Ok(claim(virtual_steps))
            });
            assert!(called);
            // The prefix is complete, but the permutation proof is absent.
            assert_eq!(result, Err(VerifierError::ProofExhausted));
        }
    }

    #[test]
    fn virtual_wiring_dimensions_are_checked_before_the_permutation() {
        let mut short_inputs = claim(12);
        short_inputs.1.pop();
        let mut long_outputs = claim(12);
        long_outputs.3.push(E::ONE);
        for claims in [claim(10), claim(11), claim(13), short_inputs, long_outputs] {
            let result = verify_xmss_kernel([1; 32], [2; 32], &[11, 10], &[0; 56], |_| Ok(claims));
            assert_eq!(result, Err(VerifierError::AnnouncedTableSizes));
        }
    }

    #[test]
    fn tail_is_observed_exactly_once_before_the_ring_challenges() {
        let tail = std::array::from_fn::<_, 64, _>(|i| E::new(11, i as u64, 9));
        let encoded = tail.map(|x| x.to_bytes());
        let bytes = encoded.as_flattened();
        let mut actual = Transcript::new(bytes, Digest([1; 32]), Digest([2; 32]), true);
        let mut expected = Transcript::new(bytes, Digest([1; 32]), Digest([2; 32]), true);
        assert_eq!(read_tail(&mut actual, false).unwrap(), None);
        assert_eq!(actual.scalars_read(), 0);
        assert_eq!(read_tail(&mut actual, true).unwrap().unwrap(), tail);
        for value in tail {
            assert_eq!(expected.next_scalar().unwrap(), value);
        }
        assert_eq!(actual.sample(), expected.sample());
        actual.finish().unwrap();
        let mut short = Transcript::new(
            &bytes[..bytes.len() - 1],
            Digest([1; 32]),
            Digest([2; 32]),
            true,
        );
        assert_eq!(
            read_tail(&mut short, true),
            Err(VerifierError::ProofExhausted)
        );
    }

    #[test]
    fn one_ring_map_preserves_domain_order_and_distinct_stack_points() {
        let transcript = || Transcript::new(&[], Digest([1; 32]), Digest([2; 32]), true);
        let mut reference = transcript();
        let (f, g) = (reference.samples(8), reference.samples(8));
        // At one the Frobenius sum is just the sum of its coefficients.
        let image: E = ring_coefficients(&f, &g).into_iter().sum();
        assert_ne!(image, E::ZERO);
        let left = vec![E::ZERO; 18];
        let mut right = left.clone();
        right[17] = E::ONE;
        let mut first = vec![E::ZERO; 64];
        first[0] = E::ONE;
        let mut second = vec![E::ZERO; 64];
        second[1] = E::ONE;
        let mut actual = transcript();
        let claims = ring_claims(
            &mut actual,
            vec![(left.clone(), first), (right.clone(), second)],
        );
        assert_eq!(actual.sample(), reference.sample());
        assert_eq!(claims.len(), 2);
        assert_eq!(claims[0].1, image);
        assert_eq!(claims[1].1, E::GEN * image);
        assert_eq!((claims[0].0)(&left), image);
        assert_eq!((claims[0].0)(&right), E::ZERO);
        assert_eq!((claims[1].0)(&left), E::ZERO);
        assert_eq!((claims[1].0)(&right), image);
    }
}
