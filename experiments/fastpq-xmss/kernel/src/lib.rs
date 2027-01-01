//! Checked Keccak-f batch verifier for the experimental Sumeragi XMSS relation.
//!
//! The caller derives the public statement independently and verifies the XMSS
//! wiring sumcheck. This kernel checks its terminal permutation claims against
//! each domain's authenticated commitment in one transcript. It has no
//! bytecode or execution path.

#![forbid(unsafe_code)]

// Cargo uses its private build output. An isolated rustc run can use
// `python3 prepare.py` without building the enclosing experiment.
#[cfg(kernel_cargo_build)]
include!(concat!(env!("OUT_DIR"), "/verifier.rs"));
#[cfg(not(kernel_cargo_build))]
include!("../generated/verifier.rs");

use field::powers;
use hash::{Digest, STATE_LANES};
use keccak::{KeccakShape, verify_keccak};
use layout::{KECCAK_DEPTH, KECCAK_MIN_STEPS_LOG, MAX_STACKED_LOG, MIN_STACKED_LOG};
use multilinear::dot;
use ring_switch::ring_switch;
use whir::{KeccakTree, derive_config, verify_whir};

pub use field::{E, K};
pub use multilinear::{eq_eval, eq_kernel};
pub use transcript::{Read, Transcript};

/// One domain's shared instance point, input bit weights and value, then
/// output bit weights and value. Each weight vector covers all 1,600 bits.
pub type WiringClaims = (Vec<E>, Vec<E>, E, Vec<E>, E);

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

/// Verify the wiring, permutation reductions and polynomial openings together.
///
/// The caller must bind the expected shapes, public votes, keys and signer
/// order into the statement and supply the trusted relation verifier as
/// `wiring`. The `log_steps` slice specifies one or two strictly decreasing
/// base-two logarithms of permutation counts, each at least ten. All roots
/// precede all out-of-domain evaluations. The callback then provides one
/// claim per domain in the same order. Each domain has depth 12 and inverse
/// rate 4 and uses its own commitment for the polynomial opening.
///
/// # Errors
/// Rejects unsupported dimensions, invalid wiring or permutation and opening
/// claims, malformed encodings, missing bytes and trailing data.
pub fn verify_xmss_kernel(
    iv: [u8; 32],
    statement: [u8; 32],
    log_steps: &[usize],
    proof: &[u8],
    wiring: impl FnOnce(&mut Transcript<'_>) -> Result<Vec<WiringClaims>, VerifierError>,
) -> Result<(), VerifierError> {
    // Check the entire shape before reading even the first root.
    require(
        (1..=2).contains(&log_steps.len()) && log_steps.windows(2).all(|pair| pair[0] > pair[1]),
        VerifierError::CommittedSize,
    )?;
    let mut shapes = Vec::with_capacity(log_steps.len());
    for &log_steps in log_steps {
        let shape = KeccakShape {
            log_steps,
            depth: KECCAK_DEPTH,
        };
        let stack_log = log_steps
            .checked_add(shape.slot_bits())
            .ok_or(VerifierError::CommittedSize)?;
        require(
            log_steps >= KECCAK_MIN_STEPS_LOG.max(10)
                && (MIN_STACKED_LOG..=MAX_STACKED_LOG).contains(&stack_log),
            VerifierError::CommittedSize,
        )?;
        shapes.push((shape, stack_log));
    }

    let mut transcript = Transcript::new(proof, Digest(iv), Digest(statement), true);
    let roots = log_steps
        .iter()
        .map(|_| transcript.next_digest())
        .collect::<Result<Vec<_>, _>>()?;
    let mut domains = Vec::with_capacity(shapes.len());
    for ((shape, stack_log), root) in shapes.into_iter().zip(roots) {
        let ood = read_ood(&mut transcript, stack_log)?;
        domains.push((shape, stack_log, root, ood));
    }

    let claims = wiring(&mut transcript)?;
    // Validate every domain's wiring before starting any permutation proof.
    require(
        claims.len() == log_steps.len()
            && claims
                .iter()
                .zip(log_steps)
                .all(|((point, x, _, y, _), &log)| {
                    point.len() == log && x.len() == keccak::BITS && y.len() == keccak::BITS
                }),
        VerifierError::AnnouncedTableSizes,
    )?;
    for ((shape, stack_log, root, ood), claim) in domains.into_iter().zip(claims) {
        let (instance, inputs, input_value, outputs, output_value) = claim;
        let (point, slices) = verify_keccak(
            &mut transcript,
            shape,
            &instance,
            (&outputs, output_value),
            (&inputs, input_value),
        )?;
        let (target, weight) = ring_switch(point, &slices, &mut transcript);
        let opening: [StackClaim; 2] = [(Box::new(weight), target), ood];
        let states = (STATE_LANES * shape.segments()) as u64;
        let lanes = layout::committed_lanes(states << shape.log_steps, stack_log);
        verify_stacked_opening(&mut transcript, root, stack_log, lanes, 2, &opening)?;
    }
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
    fn truncated_roots_or_evaluations_fail_before_wiring() {
        for logs in [&[10][..], &[26, 10]] {
            for len in 0..56 * logs.len() {
                let proof = &[0; 112][..len];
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
    fn wiring_follows_all_roots_then_all_evaluations_in_order() {
        let bytes = std::array::from_fn::<_, 112, _>(|i| i as u8);
        for logs in [&[10][..], &[11, 10]] {
            let proof = &bytes[..56 * logs.len()];
            let mut reference = Transcript::new(proof, Digest([1; 32]), Digest([2; 32]), true);
            for _ in logs {
                reference.next_digest().unwrap();
            }
            for &log in logs {
                // Two 25-lane segments occupy six additional stack bits.
                let _ = reference.samples(log + 6);
                reference.next_scalar().unwrap();
            }
            let mut called = false;
            let result = verify_xmss_kernel([1; 32], [2; 32], logs, proof, |t| {
                called = true;
                assert!(t.checked());
                assert_eq!(t.scalars_read(), 3 * logs.len());
                assert_eq!(t.sample(), reference.sample());
                Ok(logs.iter().copied().map(claim).collect())
            });
            assert!(called);
            // The prefix is complete, but the first permutation proof is absent.
            assert_eq!(result, Err(VerifierError::ProofExhausted));
        }
    }

    #[test]
    fn all_wiring_dimensions_are_checked_before_the_first_permutation() {
        let mut short_inputs = claim(10);
        short_inputs.1.pop();
        let mut long_outputs = claim(10);
        long_outputs.3.push(E::ONE);
        for claims in [
            vec![],
            vec![claim(11)],
            vec![claim(11), claim(10), claim(10)],
            vec![claim(10), claim(11)],
            vec![claim(11), claim(9)],
            vec![claim(11), short_inputs],
            vec![claim(11), long_outputs],
        ] {
            let result = verify_xmss_kernel([1; 32], [2; 32], &[11, 10], &[0; 112], |_| Ok(claims));
            assert_eq!(result, Err(VerifierError::AnnouncedTableSizes));
        }
    }
}
