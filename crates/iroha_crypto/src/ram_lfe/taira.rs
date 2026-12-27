//! Public-data Taira diagnostic for the committed affine RAM-LFE evaluator.
//!
//! One local owner performs both sides of an encrypted evaluation and checks
//! the opening. The result carries no proof or private-application authority.

#[cfg(feature = "rand")]
use iroha_fhe::bgv::{BgvCandidate, BgvError, BgvProfile, KeySet, SlotEncoding};
#[cfg(feature = "rand")]
use thiserror::Error;

use super::RAM_LFE_V1_PLAINTEXT_MODULUS;
#[cfg(feature = "rand")]
use super::{
    HiddenRamFheInstruction as Op, HiddenRamFheProgram, RAM_LFE_V1_INPUT_SLOTS,
    RAM_LFE_V1_MAX_OUTPUTS, RamLfeAssociatedDataHashV1, RamLfeBgvAffineErrorV1,
    RamLfeBgvAffineFunctionErrorV1, RamLfeBgvAffineFunctionV1, RamLfeBgvAffinePlanV1,
    RamLfeClassV1, RamLfeError, RamLfeExecutionContextIdV1, RamLfeFunctionIdentityV1,
    RamLfeInitializedMemoryCommitmentV1, RamLfeOrderedOutputV1, RamLfeProgramKeyV1,
    RamLfeQueryLimitV1, RamLfeReferenceInputV1, ram_lfe_reference_evaluate_v1,
};

/// Public, reproducible results of a successful full-size Taira diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TairaAffineEvaluation {
    /// Identity of the exact BGV parameters used for encryption and evaluation.
    pub profile_identity: [u8; 32],
    /// Opened scalar outputs in emission order, including residues equal to 256.
    pub output: [u16; 32],
    /// Ciphertext level at decryption, with level zero holding one main prime.
    pub output_level: usize,
    /// Galois applications in the padded routing schedule.
    pub galois_applications: usize,
}

/// Derive the expected Taira response with public arithmetic alone.
///
/// The client pins the N32768/q6 F257 parameters and routing schedule
/// independently of the server. Matching this result checks consistency
/// with the challenge. It cannot prove how the server computed the result.
#[must_use]
pub fn expected_taira_affine(challenge: &[u8; 32]) -> TairaAffineEvaluation {
    let mut output = [0; 32];
    for ((i, &byte), value) in (0_u16..).zip(challenge).zip(&mut output) {
        *value = ((i + 1) * u16::from(byte) + 32 + i) % RAM_LFE_V1_PLAINTEXT_MODULUS;
    }
    TairaAffineEvaluation {
        profile_identity: [
            0x7a, 0xc1, 0x5e, 0x5e, 0xc2, 0xf6, 0x12, 0xb7, 0xcf, 0x50, 0x02, 0xc2, 0x7a, 0x5c,
            0x5a, 0xa6, 0x4d, 0xc3, 0x00, 0x1f, 0xfd, 0x9d, 0x30, 0x4c, 0xea, 0xe0, 0x2d, 0xc3,
            0x09, 0xa9, 0x02, 0x2e,
        ],
        output,
        output_level: 0,
        galois_applications: 22,
    }
}

/// Failure of the public affine diagnostic.
#[cfg(feature = "rand")]
#[derive(Debug, Error)]
pub enum TairaAffineError {
    /// Canonical tape, commitment, input or opening failure.
    #[error(transparent)]
    Canonical(#[from] RamLfeError),
    /// Parameter, entropy, key or ciphertext failure.
    #[error(transparent)]
    Bgv(#[from] BgvError),
    /// The review profile or its padded arithmetic schedule failed admission.
    #[error(transparent)]
    Plan(#[from] RamLfeBgvAffineErrorV1),
    /// Preparing or executing the committed function failed.
    #[error(transparent)]
    Function(#[from] RamLfeBgvAffineFunctionErrorV1),
    /// The evaluation disagreed with the expected commitment, shape or output.
    #[error("Taira affine evaluation failed its consistency checks")]
    Mismatch,
}

#[cfg(feature = "rand")]
fn tape() -> Result<HiddenRamFheProgram, RamLfeError> {
    let mut builder = HiddenRamFheProgram::builder()?;
    for i in 0..32_u16 {
        // Slot zero is the admitted input length. Overwrite each state lane
        // before reading it so fresh program keys yield the same public result.
        for op in [
            Op::LoadInput(0, i + 1),
            Op::MulPlain(0, 0, u64::from(i + 1)),
            Op::StoreState(i, 0),
            Op::LoadState(1, i),
            Op::LoadInput(0, 0),
            Op::Add(0, 0, 1),
            Op::AddPlain(0, 0, u64::from(i)),
            Op::Output(0),
        ] {
            builder.push(op)?;
        }
    }
    builder.finish()
}

#[cfg(feature = "rand")]
fn checked_output(
    expected: &[u16; 32],
    opened: &RamLfeOrderedOutputV1,
) -> Result<[u16; 32], TairaAffineError> {
    let slots = opened.scalars();
    if slots.len() != RAM_LFE_V1_MAX_OUTPUTS
        || &slots[..32] != expected
        || slots[32..].iter().any(|&value| value != 0)
    {
        return Err(TairaAffineError::Mismatch);
    }
    slots[..32]
        .try_into()
        .map_err(|_| TairaAffineError::Mismatch)
}

/// Exercise the N32768/q6 affine review profile on a **public** challenge.
///
/// A fresh one-query function, BGV key set and encryption are created from
/// operating-system randomness. A separate BGV ciphertext multiplication
/// and relinearization check squares all 128 input slots at the top level.
/// The fixed 256-instruction tape then runs on the original ciphertext and emits
/// `((i + 1) * challenge[i] + 32 + i) mod 257` for each zero-based index.
/// This expensive local diagnostic uses a plaintext reference and reveals the
/// entire challenge through its output. Run it outside consensus and only on
/// public data. It issues no receipt and makes no security qualification.
///
/// # Errors
/// Returns any construction, admission, entropy, evaluation or opening error.
/// Rejects a mismatch in the initial memory commitment, ciphertext shape,
/// scalar result or any of the 96 zero padding slots.
#[cfg(feature = "rand")]
pub fn evaluate_taira_affine(
    challenge: &[u8; 32],
) -> Result<TairaAffineEvaluation, TairaAffineError> {
    let params = BgvCandidate::AffineF257
        .review_parameters()
        .map_err(BgvError::from)?;
    let profile = BgvProfile::new(params)?;
    let precision = profile.master_plaintext();
    let plan = RamLfeBgvAffinePlanV1::new(&profile, precision)?;
    let expected = expected_taira_affine(challenge);
    if profile.identity() != &expected.profile_identity
        || plan.output_shape().level() != expected.output_level
        || plan.galois_applications() != expected.galois_applications
    {
        return Err(TairaAffineError::Mismatch);
    }
    let program = tape()?;
    let key = RamLfeProgramKeyV1::generate()?;
    let identity = RamLfeFunctionIdentityV1::commit(
        RamLfeClassV1::Affine,
        &key,
        &program,
        RamLfeQueryLimitV1::new(1, 1)?,
    )?;
    let function = RamLfeBgvAffineFunctionV1::prepare(&identity, &key, &program, &plan)?;
    let context = RamLfeExecutionContextIdV1::commit(challenge)?;
    let input = RamLfeReferenceInputV1::from_bytes(challenge)?;
    let mut slots = [0_u64; 2 * RAM_LFE_V1_INPUT_SLOTS];
    for (slot, &scalar) in slots.iter_mut().zip(input.slots()) {
        *slot = u64::from(scalar);
    }
    let encoding = SlotEncoding::new(&profile, precision)?;
    let plaintext = encoding.encode(&profile, &slots)?;
    let keys = KeySet::generate(&profile, plan.galois_elements())?;
    let encrypted = keys.public.encrypt(&profile, &plaintext)?;
    {
        // Exercise the full relinearization key separately from the affine
        // program. Release this product before allocating routing scratch.
        let square = profile.multiply(&encrypted, &encrypted, keys.evaluation.relinearization())?;
        let expected_shape = profile.plan_multiply(&encrypted.shape(), &encrypted.shape())?;
        let squared_slots = encoding.decode(&keys.secret.decrypt(&profile, &square)?)?;
        if square.shape() != expected_shape
            || squared_slots.as_slice()
                != slots.map(|value| value * value % u64::from(RAM_LFE_V1_PLAINTEXT_MODULUS))
        {
            return Err(TairaAffineError::Mismatch);
        }
    }
    let (result, memory) =
        function.evaluate(&profile, &encrypted, &keys.evaluation, challenge, context)?;
    let reference = ram_lfe_reference_evaluate_v1(&identity, &key, &program, challenge, &input)?;
    let expected_memory = RamLfeInitializedMemoryCommitmentV1::commit(
        &key,
        identity.id()?,
        RamLfeAssociatedDataHashV1::commit(challenge)?,
        context,
        reference.initial_memory(),
    )?;
    if (&result.shape(), &memory) != (plan.output_shape(), &expected_memory) {
        return Err(TairaAffineError::Mismatch);
    }
    let decrypted = keys.secret.decrypt(&profile, &result)?;
    // The canonical decoder also rejects nonzero upper slots 64..128.
    let opened = RamLfeOrderedOutputV1::from_bgv_plaintext(&profile, &decrypted)?;
    if opened != reference.output().padded_for_opening() {
        return Err(TairaAffineError::Mismatch);
    }
    Ok(TairaAffineEvaluation {
        profile_identity: *profile.identity(),
        output: checked_output(&expected.output, &opened)?,
        output_level: result.level(),
        galois_applications: plan.galois_applications(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "rand")]
    use crate::ram_lfe::{RamLfeInitialMemoryV1, ram_lfe_reference_execute_v1};

    #[test]
    fn client_expectation_pins_the_review_profile_and_every_challenge_byte() {
        use crate::ram_lfe::RamLfeBgvAffinePlanV1;
        use iroha_fhe::bgv::{BgvCandidate, BgvProfile};

        let params = BgvCandidate::AffineF257.review_parameters().unwrap();
        assert_eq!(params.degree(), 32768);
        assert_eq!(params.main_primes.len(), 6);
        let profile = BgvProfile::new(params).unwrap();
        let plan = RamLfeBgvAffinePlanV1::new(&profile, profile.master_plaintext()).unwrap();
        let expected = expected_taira_affine(&[0; 32]);
        assert_eq!(&expected.profile_identity, profile.identity());
        assert_eq!(expected.galois_applications, plan.galois_applications());
        assert_eq!(expected.output_level, plan.output_shape().level());
        for i in 0..32 {
            let mut challenge = [0; 32];
            challenge[i] = 255;
            let mut changed = expected;
            // 255 = -2 (mod 257), so only scalar i changes by -2 * (i + 1).
            changed.output[i] = u16::try_from((287 - i) % 257).unwrap();
            assert_eq!(expected_taira_affine(&challenge), changed);
        }
    }

    #[cfg(feature = "rand")]
    #[test]
    fn public_tape_covers_all_bytes_and_rejects_modified_outputs_or_padding() {
        let program = tape().unwrap();
        let memory = RamLfeInitialMemoryV1::from_lanes(&[256; 32]).unwrap();
        for challenge in [[0; 32], [224; 32], [255; 32]] {
            let input = RamLfeReferenceInputV1::from_bytes(&challenge).unwrap();
            let reference =
                ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, &program, &memory, &input)
                    .unwrap();
            let opened = reference.output().padded_for_opening();
            let expected = expected_taira_affine(&challenge);
            let checked = checked_output(&expected.output, &opened).unwrap();
            assert_eq!(checked, reference.output().scalars());
            assert!(checked_output(&expected.output, reference.output()).is_err());
            for index in 0..64 {
                let mut modified = opened.scalars().to_vec();
                modified[index] = (modified[index] + 1) % 257;
                let modified = RamLfeOrderedOutputV1::from_scalars(&modified).unwrap();
                assert!(checked_output(&expected.output, &modified).is_err());
            }
        }
    }

    #[cfg(feature = "rand")]
    #[test]
    #[ignore = "full-size N32768 q6 key generation and encrypted affine evaluation"]
    fn full_taira_affine_checks_bgv_square_and_opens_the_review_profile_with_fresh_keys() {
        let mut challenge = std::array::from_fn(|i| u8::try_from(i).unwrap());
        challenge[0] = 224;
        challenge[31] = 255;
        let evaluation = evaluate_taira_affine(&challenge).unwrap();
        assert_eq!(evaluation.output[0], 256);
        assert_eq!(evaluation.output[1], 35);
        assert_eq!(evaluation.output[31], 256);
        assert_eq!(evaluation, expected_taira_affine(&challenge));
    }
}
