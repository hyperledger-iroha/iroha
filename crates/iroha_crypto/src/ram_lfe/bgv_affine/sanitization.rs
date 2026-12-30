//! Local affine output sanitizer with private intermediate ciphertexts.
//!
//! The key generator supplies a move-only evaluator and a restricted opener.
//! Only the evaluator sees the tape. It evaluates all 64 broadcasts at level
//! four, applies the conditional construction in [`AffineSanitizationKey`]
//! and commits only the final level-one frame. The opening key checks the
//! resulting bound and all key and policy bindings before opening.
//!
//! TODO(R.11): link the mask key equations and randomized transformation to
//! the public execution proof. Enforce query accounting across rotations and
//! restarts in State. This local candidate grants no remote proof admission.

use super::*;
use crate::RamLfeRelationIdV1;
use iroha_fhe::bgv::AffineSanitizationKey;

const RELATION: &[u8] =
    b"iroha.ram_lfe.v1.experimental.affine_sanitized/f257/n32768-q6/64-broadcasts-level4/40-zero-samples/signed40/flood192/level1/limit1048576";

/// Local evaluator for a single generated affine key set and one pinned policy.
///
/// This owner exposes neither the raw evaluation keys nor the intermediate
/// result. A mutable borrow serializes its per-key release budget. There is no
/// import, clone or reset operation. A fresh key set needs a fresh policy.
pub struct RamLfeBgvAffineSanitizerV1<'a> {
    profile: &'a BgvProfile,
    plan: RamLfeBgvAffinePlanV1,
    keys: EvaluationKeys,
    masks: AffineSanitizationKey,
    profile_id: RamLfeProfileIdV1,
    encryption: RamLfeEncryptionKeyCommitmentV1,
    evaluation: RamLfeEvaluationKeyCommitmentV1,
    opening: RamLfeOpeningKeyCommitmentV1,
    policy: Option<RamLfePolicyCommitmentV1>,
    attempts: u64,
}

impl<'a> RamLfeBgvAffineSanitizerV1<'a> {
    /// Distinct identity for the local arithmetic and release schedule.
    ///
    /// # Errors
    /// Propagates a canonical descriptor encoding failure.
    pub fn relation_id() -> Result<RamLfeRelationIdV1, RamLfeError> {
        RamLfeRelationIdV1::from_descriptor(RELATION)
    }

    /// Generate the opener, client public key and evaluator under one secret.
    ///
    /// No tape or program key is needed at key generation. The evaluation
    /// commitment covers SHA3-384 over the fixed relation descriptor, the
    /// 48-byte Galois/relinearization key commitment and the 40 ordered
    /// fixed-size canonical public zero-sample frames. Frames are streamed.
    ///
    /// # Errors
    /// Rejects another profile, insufficient headroom, unavailable entropy
    /// or any key generation, arithmetic or encoding failure.
    pub fn generate(
        profile: &'a BgvProfile,
    ) -> Result<(RamLfeBgvAffineOpeningKeyV1, PublicKey, Self), RamLfeBgvAffineFunctionErrorV1>
    {
        RamLfeBgvAffinePlanV1::require_review_parameters(profile)?;
        let plan =
            RamLfeBgvAffinePlanV1::plan_broadcasts(profile, AffineSanitizationKey::SOURCE_LEVEL)?;
        let (mut opener, public, keys) = RamLfeBgvAffineOpeningKeyV1::generate(profile, &plan)?;
        let masks = AffineSanitizationKey::generate(profile, &opener.secret, plan.output_shape())
            .map_err(RamLfeBgvAffineErrorV1::from)?;
        let mut hash = Sha3_384::new()
            .chain_update(RELATION)
            .chain_update(opener.evaluation_key.as_hash());
        for sample in masks.samples() {
            hash.update(
                sample
                    .to_bytes(profile)
                    .map_err(RamLfeBgvAffineErrorV1::from)?,
            );
        }
        opener.evaluation_key = RamLfeEvaluationKeyCommitmentV1::commit(&hash.finalize())?;
        opener.shape = masks.output_shape().clone();
        let evaluator = Self {
            profile,
            plan,
            keys,
            masks,
            profile_id: opener.profile,
            encryption: opener.encryption_key,
            evaluation: opener.evaluation_key,
            opening: opener.opening_key,
            policy: None,
            attempts: 0,
        };
        Ok((opener, public, evaluator))
    }

    /// Evaluate one locally encrypted input and return only the randomized result.
    ///
    /// Prepare the function and encrypt the input with
    /// [`RamLfeBgvAffinePlanV1::for_proof`]. This reuses its fresh input and
    /// private coefficient layout. The level-four arithmetic, randomization
    /// and final level change are fixed here. The first admitted attempt pins
    /// the complete policy including its query limit. Each attempt costs one
    /// release before private work, including on entropy failure or unwind.
    /// This ceiling is local to the key. Replay, authorization and lifetime
    /// queries across key sets require separate State checks.
    ///
    /// # Errors
    /// Rejects policy, function, input or schedule substitutions, an exhausted
    /// budget and any arithmetic, randomness or commitment failure.
    pub fn evaluate(
        &mut self,
        policy: &RamLfePolicyV1,
        function: &RamLfeBgvAffineFunctionV1<'_>,
        input: &RamLfeBgvAffineInputV1,
        associated_data: &[u8],
        context: RamLfeExecutionContextIdV1,
    ) -> Result<RamLfeBgvAffineResultV1, RamLfeBgvAffineFunctionErrorV1> {
        let commitment = policy.commitment()?;
        if policy.relation != Self::relation_id()?
            || policy.profile != self.profile_id
            || policy.encryption_key != self.encryption
            || policy.evaluation_key != self.evaluation
            || policy.opening_key != self.opening
            || policy.function.id()? != function.function
            || input.policy != commitment
            || self.policy.is_some_and(|bound| bound != commitment)
        {
            return Err(RamLfeError::CommitmentMismatch.into());
        }
        if !matches!(function.plan.schedule, AffineSchedule::Proof(_))
            || function.plan.input != self.plan.input
            || function.plan.galois != self.plan.galois
            || input.ciphertext().shape() != self.plan.input
        {
            return Err(RamLfeBgvAffineErrorV1::ScheduleMismatch.into());
        }
        if self.attempts >= AffineSanitizationKey::RELEASE_LIMIT {
            return Err(RamLfeError::ReceiptLimitExhausted {
                limit: AffineSanitizationKey::RELEASE_LIMIT,
            }
            .into());
        }
        self.attempts = policy.function.query_limit.charge_receipt(self.attempts)?;
        self.policy = Some(commitment);

        let (raw, initialized_memory) = function.evaluate_at(
            self.profile,
            &self.plan,
            input.ciphertext(),
            &self.keys,
            associated_data,
            context,
        )?;
        let output = self
            .masks
            .apply(self.profile, raw)
            .map_err(RamLfeBgvAffineErrorV1::from)?;
        RamLfeBgvAffineResultV1::bind(
            self.profile,
            input,
            associated_data,
            context,
            initialized_memory,
            output,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HiddenRamFheInstruction as Op, RamLfePrfKeyCommitmentV1, RamLfeQueryLimitV1};

    #[test]
    fn sanitized_full_degree_column_execution_binds_the_output_and_caps_attempts() {
        let wrong = BgvProfile::candidate(BgvCandidate::AffineF257).unwrap();
        assert!(RamLfeBgvAffineSanitizerV1::generate(&wrong).is_err());
        let profile =
            BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
        let (opener, public, mut sanitizer) =
            RamLfeBgvAffineSanitizerV1::generate(&profile).unwrap();
        let plan = RamLfeBgvAffinePlanV1::for_proof(&profile).unwrap();
        assert_eq!(sanitizer.plan.galois_applications(), 448);
        assert_eq!(sanitizer.plan.output.level(), 4);
        assert_eq!(opener.shape.level(), 1);
        assert_ne!(opener.shape, *plan.output_shape());
        let mut tape = HiddenRamFheProgram::builder().unwrap();
        tape.push(Op::LoadInput(0, 1)).unwrap();
        tape.push(Op::AddPlain(0, 0, 1)).unwrap();
        for _ in 0..190 {
            tape.push(Op::AddPlain(0, 0, 0)).unwrap();
        }
        for _ in 0..64 {
            tape.push(Op::Output(0)).unwrap();
        }
        let tape = tape.finish().unwrap();
        let key = RamLfeProgramKeyV1::from_bytes([0x52; 32]).unwrap();
        let policy = RamLfePolicyV1 {
            function: RamLfeFunctionIdentityV1::commit(
                RamLfeClassV1::Affine,
                &key,
                &tape,
                RamLfeQueryLimitV1::new(2, 2).unwrap(),
            )
            .unwrap(),
            profile: RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())
                .unwrap(),
            encryption_key: opener.encryption_key(),
            evaluation_key: opener.evaluation_key(),
            opening_key: opener.opening_key(),
            prf_key: RamLfePrfKeyCommitmentV1::commit(b"test key").unwrap(),
            relation: RamLfeBgvAffineSanitizerV1::relation_id().unwrap(),
        };
        let prepare =
            |plan| RamLfeBgvAffineFunctionV1::prepare(&policy.function, &key, &tape, plan).unwrap();
        let function = prepare(&plan);
        let encrypt = |policy: &RamLfePolicyV1| {
            plan.encrypt(
                policy,
                &profile,
                &public,
                &RamLfeReferenceInputV1::from_bytes(&[255; 63]).unwrap(),
            )
            .unwrap()
        };
        let context = RamLfeExecutionContextIdV1::commit(b"sanitization test").unwrap();
        let encrypted = encrypt(&policy);
        for wrong in [
            RamLfePolicyV1 {
                evaluation_key: evaluation_commitment(&profile, &sanitizer.keys).unwrap(),
                ..policy
            },
            RamLfePolicyV1 {
                relation: RamLfeRelationIdV1::from_descriptor(b"another relation").unwrap(),
                ..policy
            },
        ] {
            assert!(
                sanitizer
                    .evaluate(&wrong, &function, &encrypt(&wrong), b"ad", context)
                    .is_err()
            );
        }
        let packed = RamLfeBgvAffinePlanV1::new(&profile, profile.master_plaintext()).unwrap();
        assert!(
            sanitizer
                .evaluate(&policy, &prepare(&packed), &encrypted, b"ad", context)
                .is_err()
        );
        assert_eq!(sanitizer.attempts, 0);

        let mut first = None;
        for attempt in 1..=2 {
            let result = sanitizer
                .evaluate(&policy, &function, &encrypted, b"ad", context)
                .unwrap();
            assert_eq!(sanitizer.attempts, attempt);
            let opening = opener
                .open(
                    &profile,
                    &policy,
                    result.statement(),
                    &result,
                    &RamLfeOutputBlindingV1::from_bytes([attempt as u8; 32]).unwrap(),
                )
                .unwrap();
            assert_eq!(opening.output().scalars(), &[256; 64]);
            let frame = result.ciphertext().to_bytes(&profile).unwrap();
            assert_eq!(
                result.statement().output_ciphertext,
                RamLfeOutputCiphertextCommitmentV1::commit(&frame).unwrap()
            );
            if let Some(previous) = first.replace(frame.clone()) {
                assert_ne!(previous, frame);
            }
            let swapped = RamLfePolicyV1 {
                prf_key: RamLfePrfKeyCommitmentV1::commit(b"other").unwrap(),
                ..policy
            };
            assert!(
                sanitizer
                    .evaluate(&swapped, &function, &encrypt(&swapped), b"ad", context)
                    .is_err()
            );
        }
        for limit in [2, AffineSanitizationKey::RELEASE_LIMIT] {
            sanitizer.attempts = limit;
            assert!(matches!(
                sanitizer.evaluate(&policy, &function, &encrypted, b"ad", context),
                Err(RamLfeBgvAffineFunctionErrorV1::Canonical(
                    RamLfeError::ReceiptLimitExhausted { limit: actual }
                )) if actual == limit
            ));
        }
    }
}
