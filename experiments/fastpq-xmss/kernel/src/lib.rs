//! Checked Keccak-f batch verifier for the experimental Sumeragi XMSS relation.
//!
//! The caller derives the public statement independently and verifies the XMSS
//! wiring sumcheck. This kernel checks its terminal permutation claims against
//! the same authenticated commitment. It has no bytecode or execution path.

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

/// The wiring sumcheck's shared instance point, input bit weights and value,
/// then output bit weights and value. Each weight vector covers all 1,600 bits.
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

/// Verify the wiring, permutation reduction and polynomial openings together.
///
/// The caller must bind the expected shape, public votes, keys and signer
/// order into the statement, and supply the trusted relation verifier as
/// `wiring`. The transcript starts with the commitment and its out-of-domain
/// evaluation. The proof has depth 12 and inverse rate 4.
///
/// # Errors
/// Rejects unsupported dimensions, invalid wiring or permutation and opening
/// claims, malformed encodings, missing bytes and trailing data.
pub fn verify_xmss_kernel(
    iv: [u8; 32],
    statement: [u8; 32],
    log_steps: usize,
    proof: &[u8],
    wiring: impl FnOnce(&mut Transcript<'_>) -> Result<WiringClaims, VerifierError>,
) -> Result<(), VerifierError> {
    let shape = KeccakShape {
        log_steps,
        depth: KECCAK_DEPTH,
    };
    let stack_log = log_steps
        .checked_add(shape.slot_bits())
        .ok_or(VerifierError::CommittedSize)?;
    require(
        log_steps >= KECCAK_MIN_STEPS_LOG
            && (MIN_STACKED_LOG..=MAX_STACKED_LOG).contains(&stack_log),
        VerifierError::CommittedSize,
    )?;
    let mut transcript = Transcript::new(proof, Digest(iv), Digest(statement), true);
    let root = transcript.next_digest()?;
    let ood = read_ood(&mut transcript, stack_log)?;
    let (instance, inputs, input_value, outputs, output_value) = wiring(&mut transcript)?;
    let (point, slices) = verify_keccak(
        &mut transcript,
        shape,
        &instance,
        (&outputs, output_value),
        (&inputs, input_value),
    )?;
    let (target, weight) = ring_switch(point, &slices, &mut transcript);
    let claims: [StackClaim; 2] = [(Box::new(weight), target), ood];
    let states = (STATE_LANES * shape.segments()) as u64;
    let lanes = layout::committed_lanes(states << log_steps, stack_log);
    verify_stacked_opening(&mut transcript, root, stack_log, lanes, 2, &claims)?;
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
    fn malformed_shape_and_missing_prefix_fail_before_wiring() {
        for size in [0, 9, 27, usize::MAX] {
            assert_eq!(
                verify_xmss_kernel([1; 32], [2; 32], size, &[], |_| unreachable!()),
                Err(VerifierError::CommittedSize),
            );
        }
        assert_eq!(
            verify_xmss_kernel([1; 32], [2; 32], 10, &[0; 55], |_| unreachable!()),
            Err(VerifierError::ProofExhausted)
        );
    }

    #[test]
    fn wiring_follows_ood_and_has_exact_dimensions() {
        for (instance, inputs, outputs) in
            [(9, BITS, BITS), (10, BITS - 1, BITS), (10, BITS, BITS + 1)]
        {
            let result = verify_xmss_kernel([1; 32], [2; 32], 10, &[0; 56], |t| {
                assert!(t.checked());
                assert_eq!(t.scalars_read(), 3);
                Ok((
                    vec![E::ZERO; instance],
                    vec![E::ONE; inputs],
                    E::ONE,
                    vec![E::ONE; outputs],
                    E::ZERO,
                ))
            });
            assert_eq!(result, Err(VerifierError::AnnouncedTableSizes));
        }
    }
}
