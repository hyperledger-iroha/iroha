//! Generic RAM-LFE program-policy instruction handlers.
use super::prelude::*;
#[cfg(test)]
use iroha_crypto::BfvIdentifierPublicParameters;
use iroha_crypto::{Hash, LocalCodecRefusal, RamLfeBackend, RamLfeVerificationMode};
use iroha_data_model::ram_lfe::{
    RamLfeExecutionReceipt, RamLfeProgramPolicy, RamLfeReceiptAttestation, TairaBfvPolicyError,
    taira_bfv_execution_metadata, taira_bfv_parameter_digests,
};
use iroha_model_base::chain::ChainId;
use iroha_telemetry::metrics;
use ivm::error::ExecutionDeferral;

use crate::execution_attempt::ExecutionAttemptError;

// TODO: replace this refusal only with a compiled RAM-LFE program-execution
// relation. A four-limb payload hash binding is not an execution proof.
const PROOF_RELATION_UNAVAILABLE: &str =
    "RAM-LFE proof mode is unavailable: no compiled program-execution proof relation";
const INVALID_ATTESTATION_KEYS: &str =
    "RAM-LFE resolver and output-opening authorities must use ML-DSA-87";

/// Execution handlers for RAM-LFE program-policy ISIs.
pub mod isi {
    use super::*;
    use crate::state::StateTransaction;
    impl Execute for iroha_data_model::isi::ram_lfe::RegisterRamLfeProgramPolicy {
        #[metrics(+"register_ram_lfe_program_policy")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let policy = self.policy;
            if authority != &policy.owner {
                return Err(Error::InvariantViolation(
                    "Only the program owner can register a RAM-LFE program policy"
                        .to_owned()
                        .into(),
                ));
            }
            if state_transaction
                .world
                .ram_lfe_program_policies
                .get(&policy.program_id)
                .is_some()
            {
                return Err(Error::InvariantViolation(
                    format!(
                        "RAM-LFE program policy {} is already registered",
                        policy.program_id
                    )
                    .into(),
                ));
            }
            validate_program_policy_for_chain(&policy, &state_transaction.chain_id)
                .map_err(|error| state_transaction.attempt_error_to_instruction_error(error))?;
            state_transaction
                .world
                .ram_lfe_program_policies
                .insert(policy.program_id.clone(), policy);
            Ok(())
        }
    }
    impl Execute for iroha_data_model::isi::ram_lfe::ActivateRamLfeProgramPolicy {
        #[metrics(+"activate_ram_lfe_program_policy")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let policy = state_transaction
                .world
                .ram_lfe_program_policies
                .get_mut(&self.program_id)
                .ok_or_else(|| {
                    Error::InvariantViolation(
                        format!(
                            "RAM-LFE program policy {} is not registered",
                            self.program_id
                        )
                        .into(),
                    )
                })?;
            ensure_program_policy_owner(authority, policy)?;
            if policy.active {
                return Err(Error::InvariantViolation(
                    format!(
                        "RAM-LFE program policy {} is already active",
                        policy.program_id
                    )
                    .into(),
                ));
            }
            if let Err(error) =
                validate_program_policy_for_chain(policy, &state_transaction.chain_id)
            {
                return Err(state_transaction.attempt_error_to_instruction_error(error));
            }
            policy.active = true;
            Ok(())
        }
    }
    impl Execute for iroha_data_model::isi::ram_lfe::DeactivateRamLfeProgramPolicy {
        #[metrics(+"deactivate_ram_lfe_program_policy")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let policy = state_transaction
                .world
                .ram_lfe_program_policies
                .get_mut(&self.program_id)
                .ok_or_else(|| {
                    Error::InvariantViolation(
                        format!(
                            "RAM-LFE program policy {} is not registered",
                            self.program_id
                        )
                        .into(),
                    )
                })?;
            ensure_program_policy_owner(authority, policy)?;
            if !policy.active {
                return Err(Error::InvariantViolation(
                    format!(
                        "RAM-LFE program policy {} is already inactive",
                        policy.program_id
                    )
                    .into(),
                ));
            }
            policy.active = false;
            Ok(())
        }
    }
    fn ensure_program_policy_owner(
        authority: &AccountId,
        policy: &RamLfeProgramPolicy,
    ) -> Result<(), Error> {
        if authority == &policy.owner {
            return Ok(());
        }
        Err(Error::InvariantViolation(
            "Only the program owner can mutate this RAM-LFE program policy"
                .to_owned()
                .into(),
        ))
    }
}
/// Identifier claims and other production-only consumers always require the qualified backend.
pub(crate) fn validate_program_policy(policy: &RamLfeProgramPolicy) -> Result<(), Error> {
    validate_policy_header(policy, None).map_err(|reason| Error::InvariantViolation(reason.into()))
}

/// Check the registered backend and all its public material on the serving chain.
///
/// # Errors
/// Refuses proof mode on every chain, BFV outside Taira, mismatched backend
/// tags, unsupported authority suites and malformed or contradictory parameters.
/// Codec work this node did not finish defers: it is no verdict on the policy.
pub fn validate_program_policy_for_chain(
    policy: &RamLfeProgramPolicy,
    chain_id: &ChainId,
) -> Result<(), ExecutionAttemptError<Error>> {
    validate_policy_header(policy, Some(chain_id))
        .map_err(|reason| Error::InvariantViolation(reason.into()))?;
    if policy.backend != RamLfeBackend::HkdfSha3_512PrfV1 {
        taira_bfv_parameter_digests(policy, chain_id).map_err(policy_attempt_error)?;
    }
    Ok(())
}

fn policy_attempt_error(error: TairaBfvPolicyError) -> ExecutionAttemptError<Error> {
    match error {
        TairaBfvPolicyError::Unfinished(LocalCodecRefusal::Allocation) => {
            ExecutionAttemptError::Deferred(ExecutionDeferral::AllocationUnavailable.into())
        }
        TairaBfvPolicyError::Unfinished(LocalCodecRefusal::CallerLimit) => {
            ExecutionAttemptError::Deferred(ExecutionDeferral::ActiveMemoryCapacity.into())
        }
        TairaBfvPolicyError::Invalid(reason) => {
            ExecutionAttemptError::Rejected(Error::InvariantViolation(reason.into()))
        }
    }
}

fn validate_policy_header(
    policy: &RamLfeProgramPolicy,
    chain_id: Option<&ChainId>,
) -> Result<(), String> {
    if policy.backend != policy.commitment.backend {
        return Err(format!(
            "RAM-LFE program policy {} backend does not match commitment backend",
            policy.program_id
        ));
    }
    if policy.verification_mode == RamLfeVerificationMode::Proof {
        return Err(PROOF_RELATION_UNAVAILABLE.to_owned());
    }
    if !chain_id.is_some_and(iroha_data_model::is_taira_testnet) {
        policy
            .backend
            .require_production_support()
            .map_err(|error| error.to_string())?;
    }
    policy
        .require_attestation_keys()
        .map_err(|_| INVALID_ATTESTATION_KEYS.to_owned())
}

/// Validate a stateless RAM-LFE execution receipt against the published program policy and clock.
///
/// Use the chain and genesis identity from trusted state. Signed BFV receipts
/// are only available on Taira and cannot authorize identifier claims.
/// Proof mode requires a complete program-execution relation and is unavailable.
///
/// # Errors
/// Returns an error for an inactive, mismatched or unsupported program/backend/proof policy,
/// invalid execution or expiry times, a lease longer than 120000ms, inconsistent
/// input/output/metadata commitments, or a missing or invalid resolver signature.
pub fn validate_execution_receipt_at(
    receipt: &RamLfeExecutionReceipt,
    program_policy: &RamLfeProgramPolicy,
    now_ms: u64,
    _guardrails: crate::zk::ZkVerifyGuardrails,
    chain_id: &ChainId,
    network_id: &iroha_data_model::NetworkId,
) -> Result<(), String> {
    let payload = &receipt.payload;
    if payload.program_id != program_policy.program_id {
        return Err(format!(
            "RAM-LFE receipt program {} does not match program policy {}",
            payload.program_id, program_policy.program_id
        ));
    }
    if payload.backend != program_policy.backend {
        return Err(format!(
            "RAM-LFE receipt backend {} does not match program policy {} backend {}",
            payload.backend.as_str(),
            program_policy.program_id,
            program_policy.backend.as_str()
        ));
    }
    if payload.verification_mode != program_policy.verification_mode {
        return Err(format!(
            "RAM-LFE receipt verification mode does not match program policy {}",
            program_policy.program_id
        ));
    }
    validate_policy_header(program_policy, Some(chain_id))?;
    if !program_policy.active {
        return Err(format!(
            "RAM-LFE program policy {} is inactive",
            program_policy.program_id
        ));
    }
    if let Some(expires_at_ms) = payload.expires_at_ms {
        if expires_at_ms <= payload.executed_at_ms {
            return Err(format!(
                "RAM-LFE receipt for program {} expires at or before execution time",
                program_policy.program_id
            ));
        }
        if expires_at_ms <= now_ms {
            return Err(format!(
                "RAM-LFE receipt for program {} is expired",
                program_policy.program_id
            ));
        }
    }
    if payload.executed_at_ms > now_ms {
        return Err(format!(
            "RAM-LFE receipt for program {} was executed in the future",
            program_policy.program_id
        ));
    }
    let expected = match program_policy.backend {
        RamLfeBackend::HkdfSha3_512PrfV1 => {
            iroha_data_model::identifier::hkdf_identifier_execution_metadata_v1(
                &program_policy.commitment,
            )
            .map_err(|error| error.to_string())?
        }
        RamLfeBackend::BfvAffineV1 | RamLfeBackend::BfvProgrammedV1 => {
            taira_bfv_execution_metadata(program_policy, chain_id, network_id)
                .map_err(|error| error.to_string())?
        }
    };
    if (
        payload.program_digest,
        payload.parameter_digest,
        payload.evaluation_key_digest,
    ) != expected
    {
        return Err(
            "RAM-LFE receipt metadata differs from the pinned policy or network".to_owned(),
        );
    }
    let expires = payload
        .expires_at_ms
        .ok_or_else(|| "RAM-LFE owner receipt requires an original bounded expiry".to_owned())?;
    if now_ms == 0 || payload.executed_at_ms == 0 || expires - payload.executed_at_ms > 120_000 {
        return Err(
            "RAM-LFE owner receipt requires a positive original lease of at most 120000ms"
                .to_owned(),
        );
    }
    if payload.output_hash != payload.output_ciphertext_hash
        || payload.output_hash == Hash::prehashed([0; Hash::LENGTH])
        || payload.input_ciphertext_hash == Hash::prehashed([0; Hash::LENGTH])
    {
        return Err("RAM-LFE receipt differs from its output or input commitment".to_owned());
    }
    if payload.associated_data_hash != expected_associated_data_hash(program_policy)? {
        return Err("RAM-LFE receipt associated data differs from the current program".to_owned());
    }
    if !matches!(&receipt.attestation, RamLfeReceiptAttestation::Signed(_)) {
        return Err("RAM-LFE owner receipt requires the pinned resolver signature".to_owned());
    }
    receipt
        .verify_signature(&program_policy.resolver_public_key)
        .map_err(|error| format!("RAM-LFE receipt signature is invalid: {error}"))?;
    Ok(())
}
fn expected_associated_data_hash(program_policy: &RamLfeProgramPolicy) -> Result<Hash, String> {
    norito::encode_canonical(&program_policy.program_id)
        .map(Hash::new)
        .map_err(|err| {
            format!(
                "Failed to canonically encode RAM-LFE program id {}: {err}",
                program_policy.program_id
            )
        })
}

#[cfg(test)]
fn test_network(seed: u8) -> iroha_data_model::NetworkId {
    iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new([seed]),
    ))
}

#[cfg(test)]
fn validate_production_receipt(
    receipt: &RamLfeExecutionReceipt,
    policy: &RamLfeProgramPolicy,
    now_ms: u64,
    guardrails: crate::zk::ZkVerifyGuardrails,
) -> Result<(), String> {
    validate_execution_receipt_at(
        receipt,
        policy,
        now_ms,
        guardrails,
        &ChainId::from("ordinary-chain"),
        &test_network(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair, PolicyCommitment, RamLfeProofVerifierMetadata};
    use iroha_data_model::{
        account::AccountId,
        proof::{ProofBox, VerifyingKeyBox},
        ram_lfe::{
            RamLfeAttestationPayload, RamLfeExecutionReceiptPayload, RamLfeProgramId,
            RamLfeReceiptAttestation,
        },
        zk::{BackendTag, OpenVerifyEnvelope},
    };
    use std::str::FromStr as _;
    /// A random Ed25519 key pair. The test genesis policy admits Ed25519 and Secp256k1 but
    /// not the default ML-DSA, which would refuse every account these fixtures register.
    fn checked_keypair() -> KeyPair {
        KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
            .expect("RAM-LFE fixture key generation should succeed")
    }
    fn checked_account_id() -> AccountId {
        AccountId::new(checked_keypair().public_key().clone())
    }
    fn test_guardrails() -> crate::zk::ZkVerifyGuardrails {
        crate::zk::ZkVerifyGuardrails {
            pipa_r_enabled: true,
            pipa_r_max_envelope_bytes: usize::MAX,
            pipa_r_max_proof_bytes: usize::MAX,

            stark_enabled: true,
            stark_max_envelope_bytes: usize::MAX,
            stark_max_proof_bytes: usize::MAX,
        }
    }
    #[test]
    fn checked_keypair_helper_uses_an_admitted_algorithm() {
        assert_eq!(
            checked_keypair().algorithm(),
            iroha_crypto::Algorithm::Ed25519
        );
    }
    #[test]
    fn unavailable_proof_policy_and_receipt_reject_before_parameter_or_proof_work() {
        for backend in [
            RamLfeBackend::HkdfSha3_512PrfV1,
            RamLfeBackend::BfvAffineV1,
            RamLfeBackend::BfvProgrammedV1,
        ] {
            let mut policy = sample_policy();
            policy.backend = backend;
            policy.commitment.backend = backend;
            policy.verification_mode = RamLfeVerificationMode::Proof;
            policy.commitment.public_parameters = vec![0xff];
            let error = validate_program_policy(&policy).expect_err("no compiled relation");
            assert!(error.to_string().contains(PROOF_RELATION_UNAVAILABLE));
            let receipt = sample_receipt(&policy, 100, None);
            assert_eq!(
                validate_production_receipt(&receipt, &policy, 100, test_guardrails()),
                Err(PROOF_RELATION_UNAVAILABLE.to_owned())
            );
        }
        let mut signed = sample_policy();
        signed.backend = RamLfeBackend::HkdfSha3_512PrfV1;
        signed.commitment.backend = signed.backend;
        validate_program_policy(&signed).expect("signed policy remains supported");
    }
    #[test]
    fn signed_program_and_receipt_require_both_mldsa87_authorities() {
        let policy = sample_policy();
        policy.require_attestation_keys().unwrap();
        let receipt = sample_receipt(&policy, 100, Some(200));
        for suite in [Algorithm::Ed25519, Algorithm::MlDsa] {
            let signer = KeyPair::try_random_with_algorithm(suite).unwrap();
            for opening in [false, true] {
                let mut changed = policy.clone();
                if opening {
                    changed.output_opening_public_key = signer.public_key().clone();
                } else {
                    changed.resolver_public_key = signer.public_key().clone();
                }
                assert!(changed.require_attestation_keys().is_err());
                assert!(
                    validate_program_policy(&changed)
                        .unwrap_err()
                        .to_string()
                        .contains(INVALID_ATTESTATION_KEYS)
                );
                assert_eq!(
                    validate_production_receipt(&receipt, &changed, 101, test_guardrails()),
                    Err(INVALID_ATTESTATION_KEYS.to_owned())
                );
            }
        }
    }

    #[test]
    fn signed_diagnostic_bfv_policies_and_receipts_are_unavailable() {
        for backend in [RamLfeBackend::BfvAffineV1, RamLfeBackend::BfvProgrammedV1] {
            let mut policy = sample_policy();
            policy.backend = backend;
            policy.commitment.backend = backend;
            policy.commitment.public_parameters = vec![0xff];
            let error = validate_program_policy(&policy).unwrap_err();
            assert!(error.to_string().contains("noiseless public-key equation"));
            let receipt = sample_receipt(&policy, 100, None);
            assert_eq!(
                validate_production_receipt(&receipt, &policy, 100, test_guardrails()),
                Err(iroha_crypto::RamLfeError::InsecureBfvProfile.to_string())
            );
        }
    }
    const TEST_BFV_SEED: [u8; 32] = [0x63; 32];

    fn taira_policy(
        backend: RamLfeBackend,
    ) -> (RamLfeProgramPolicy, KeyPair, BfvIdentifierPublicParameters) {
        let signer = KeyPair::try_random_with_algorithm(Algorithm::MlDsa87).unwrap();
        let program: RamLfeProgramId = "taira_bfv".parse().unwrap();
        let ad = norito::encode_canonical(&program).unwrap();
        let (public, _, relinearization_key) = iroha_crypto::taira_bfv_key_material(
            iroha_primitives::chain_id::TAIRA_CHAIN_ID,
            iroha_crypto::RAM_LFE_BFV_IDENTIFIER_MAX_INPUT_BYTES,
            &TEST_BFV_SEED,
            &ad,
        )
        .unwrap();
        let commitment = match backend {
            RamLfeBackend::BfvAffineV1 => iroha_crypto::bfv_affine_policy_commitment(
                &TEST_BFV_SEED,
                &norito::encode_canonical(&public).unwrap(),
            )
            .unwrap(),
            RamLfeBackend::BfvProgrammedV1 => {
                let keys = iroha_crypto::BfvEvaluationKeyBundle {
                    relinearization_key,
                    rotation_keys: Vec::new(),
                    galois_keys: Vec::new(),
                    bootstrap_key: None,
                };
                let params =
                    iroha_crypto::try_bfv_programmed_public_parameters(public.clone(), keys)
                        .unwrap();
                iroha_crypto::bfv_programmed_policy_commitment(
                    &TEST_BFV_SEED,
                    &norito::encode_canonical(&params).unwrap(),
                )
                .unwrap()
            }
            RamLfeBackend::HkdfSha3_512PrfV1 => unreachable!(),
        };
        let policy = RamLfeProgramPolicy::new(
            program,
            checked_account_id(),
            backend,
            RamLfeVerificationMode::Signed,
            commitment,
            signer.public_key().clone(),
        );
        (policy, signer, public)
    }

    #[test]
    fn taira_bfv_policies_and_receipts_bind_genesis_and_material() {
        let chain = ChainId::from(iroha_primitives::chain_id::TAIRA_CHAIN_ID);
        let other_chain = ChainId::from("ordinary-chain");
        let network = test_network(2);
        for backend in [RamLfeBackend::BfvAffineV1, RamLfeBackend::BfvProgrammedV1] {
            let (mut policy, signer, public) = taira_policy(backend);
            validate_program_policy_for_chain(&policy, &chain).unwrap();
            assert!(validate_program_policy_for_chain(&policy, &other_chain).is_err());
            assert!(validate_program_policy(&policy).is_err());
            assert!(taira_bfv_execution_metadata(&policy, &other_chain, &network).is_err());
            let mut invalid = policy.clone();
            invalid.commitment.public_parameters = vec![0xff];
            assert!(validate_program_policy_for_chain(&invalid, &chain).is_err());
            let mut invalid = policy.clone();
            invalid.commitment.backend = RamLfeBackend::HkdfSha3_512PrfV1;
            assert!(validate_program_policy_for_chain(&invalid, &chain).is_err());
            let mut invalid = policy.clone();
            invalid.verification_mode = RamLfeVerificationMode::Proof;
            assert!(validate_program_policy_for_chain(&invalid, &chain).is_err());
            let mut invalid = policy.clone();
            invalid.output_opening_public_key = checked_keypair().public_key().clone();
            assert!(validate_program_policy_for_chain(&invalid, &chain).is_err());

            let request = iroha_crypto::ClientRequest {
                normalized_input: iroha_crypto::encrypt_taira_bfv_input(
                    chain.as_str(),
                    &public,
                    b"public test data",
                )
                .unwrap(),
                associated_data: norito::encode_canonical(&policy.program_id).unwrap(),
            };
            let hidden_program = (backend == RamLfeBackend::BfvProgrammedV1)
                .then(iroha_crypto::default_bfv_programmed_hidden_program);
            let evaluated = iroha_crypto::evaluate_taira_bfv_with_hidden_program(
                chain.as_str(),
                &TEST_BFV_SEED,
                &policy.commitment,
                &request,
                hidden_program.as_ref(),
            )
            .unwrap();
            let mut receipt = sample_receipt(&policy, 100, Some(200));
            let payload = &mut receipt.payload;
            (
                payload.program_digest,
                payload.parameter_digest,
                payload.evaluation_key_digest,
            ) = taira_bfv_execution_metadata(&policy, &chain, &network).unwrap();
            payload.associated_data_hash = Hash::new(&request.associated_data);
            payload.input_ciphertext_hash = Hash::new(&request.normalized_input);
            payload.output_hash = iroha_crypto::ram_lfe_output_hash(&evaluated.output);
            payload.output_ciphertext_hash = payload.output_hash;
            receipt.attestation = RamLfeReceiptAttestation::Signed(
                payload.sign_attestation(signer.private_key()).unwrap(),
            );
            let check = |receipt: &RamLfeExecutionReceipt,
                         policy: &RamLfeProgramPolicy,
                         now_ms: u64,
                         chain: &ChainId,
                         network: &iroha_data_model::NetworkId| {
                validate_execution_receipt_at(
                    receipt,
                    policy,
                    now_ms,
                    test_guardrails(),
                    chain,
                    network,
                )
            };
            assert!(check(&receipt, &policy, 101, &chain, &network).is_err());
            policy.active = true;
            check(&receipt, &policy, 101, &chain, &network).unwrap();
            assert!(check(&receipt, &policy, 101, &other_chain, &network).is_err());
            assert!(check(&receipt, &policy, 101, &chain, &test_network(3)).is_err());
            assert!(check(&receipt, &policy, 200, &chain, &network).is_err());
            let mut changed = policy.clone();
            changed.commitment.policy_hash = Hash::new(b"other-secret");
            assert!(check(&receipt, &changed, 101, &chain, &network).is_err());
            let mut altered = receipt.clone();
            altered.payload.input_ciphertext_hash = Hash::new(b"other-ciphertext");
            assert!(
                check(&altered, &policy, 101, &chain, &network)
                    .unwrap_err()
                    .contains("signature")
            );
            altered.payload.output_ciphertext_hash = Hash::new(b"other-output");
            altered.attestation = RamLfeReceiptAttestation::Signed(
                altered
                    .payload
                    .sign_attestation(signer.private_key())
                    .unwrap(),
            );
            assert!(check(&altered, &policy, 101, &chain, &network).is_err());
        }
    }

    #[test]
    fn taira_bfv_registration_and_activation_require_the_policy_owner() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            account::Account,
            isi::ram_lfe::{ActivateRamLfeProgramPolicy, RegisterRamLfeProgramPolicy},
        };
        let (policy, _, _) = taira_policy(RamLfeBackend::BfvAffineV1);
        let owner = policy.owner.clone();
        let stranger = checked_account_id();
        let state = State::new_with_chain_for_testing(
            World::with([], [Account::new(owner.clone()).build(&owner)], []),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from(iroha_primitives::chain_id::TAIRA_CHAIN_ID),
        );
        let header =
            iroha_data_model::block::BlockHeader::new(std::num::NonZeroU64::MIN, None, None, 0, 0);
        let mut block = state.block(header);
        let mut tx = block.transaction();
        let register = RegisterRamLfeProgramPolicy {
            policy: policy.clone(),
        };
        assert!(register.clone().execute(&stranger, &mut tx).is_err());
        register.clone().execute(&owner, &mut tx).unwrap();
        assert!(register.execute(&owner, &mut tx).is_err());
        let activate = ActivateRamLfeProgramPolicy {
            program_id: policy.program_id.clone(),
        };
        assert!(activate.clone().execute(&stranger, &mut tx).is_err());
        activate.execute(&owner, &mut tx).unwrap();
        assert!(
            tx.world
                .ram_lfe_program_policies
                .get(&policy.program_id)
                .unwrap()
                .active
        );
    }

    /// Codec work this node did not finish is no verdict on a policy: registration and activation
    /// defer, publish nothing, and complete once the same node can finish the work.
    #[test]
    fn unfinished_policy_codec_work_defers_registration_and_activation() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            account::Account,
            isi::ram_lfe::{ActivateRamLfeProgramPolicy, RegisterRamLfeProgramPolicy},
        };
        fn without_memory<R>(read: impl FnOnce() -> R) -> R {
            norito::core::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                read,
            )
        }
        for backend in [RamLfeBackend::BfvAffineV1, RamLfeBackend::BfvProgrammedV1] {
            let (policy, _, _) = taira_policy(backend);
            let owner = policy.owner.clone();
            let chain = ChainId::from(iroha_primitives::chain_id::TAIRA_CHAIN_ID);
            assert!(matches!(
                without_memory(|| validate_program_policy_for_chain(&policy, &chain)),
                Err(ExecutionAttemptError::Deferred(reason))
                    if reason.reason() == ExecutionDeferral::ActiveMemoryCapacity
            ));
            let mut malformed = policy.clone();
            malformed.commitment.public_parameters = vec![0xff];
            assert!(matches!(
                without_memory(|| validate_program_policy_for_chain(&malformed, &chain)),
                Err(ExecutionAttemptError::Rejected(Error::InvariantViolation(
                    _
                )))
            ));
            let state = State::new_with_chain_for_testing(
                World::with([], [Account::new(owner.clone()).build(&owner)], []),
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
                chain,
            );
            let header = iroha_data_model::block::BlockHeader::new(
                std::num::NonZeroU64::MIN,
                None,
                None,
                0,
                0,
            );
            let register = RegisterRamLfeProgramPolicy {
                policy: policy.clone(),
            };
            let activate = ActivateRamLfeProgramPolicy {
                program_id: policy.program_id.clone(),
            };
            let mut block = state.block(header);
            {
                let mut tx = block.transaction();
                without_memory(|| register.clone().execute(&owner, &mut tx)).unwrap_err();
                assert!(tx.is_execution_deferred());
                assert!(
                    tx.world
                        .ram_lfe_program_policies
                        .get(&policy.program_id)
                        .is_none()
                );
            }
            let mut tx = block.transaction();
            register.execute(&owner, &mut tx).unwrap();
            without_memory(|| activate.clone().execute(&owner, &mut tx)).unwrap_err();
            assert!(tx.is_execution_deferred());
            assert!(
                !tx.world
                    .ram_lfe_program_policies
                    .get(&policy.program_id)
                    .unwrap()
                    .active
            );
        }
    }

    #[test]
    fn malformed_bfv_parameters_are_rejected_without_panicking() {
        let resolver = checked_keypair();
        let mut policy = RamLfeProgramPolicy::new(
            RamLfeProgramId::from_str("malformed_bfv").expect("program id"),
            checked_account_id(),
            RamLfeBackend::BfvAffineV1,
            RamLfeVerificationMode::Signed,
            PolicyCommitment {
                backend: RamLfeBackend::BfvAffineV1,
                policy_hash: Hash::new(b"malformed-bfv-policy"),
                public_parameters: vec![0xFF, 0x00, 0x7F],
            },
            resolver.public_key().clone(),
        );
        policy.active = true;
        let error = validate_program_policy(&policy)
            .expect_err("malformed BFV parameters must fail policy admission");
        assert!(
            error.to_string().contains("noiseless public-key equation"),
            "unexpected error: {error}"
        );
    }
    fn sample_policy() -> RamLfeProgramPolicy {
        let owner = checked_account_id();
        let resolver = KeyPair::try_random_with_algorithm(Algorithm::MlDsa87).unwrap();
        let mut policy = RamLfeProgramPolicy::new(
            RamLfeProgramId::from_str("test_program").expect("program id"),
            owner,
            RamLfeBackend::HkdfSha3_512PrfV1,
            RamLfeVerificationMode::Signed,
            PolicyCommitment {
                backend: RamLfeBackend::HkdfSha3_512PrfV1,
                policy_hash: Hash::new(b"policy"),
                public_parameters: Vec::new(),
            },
            resolver.public_key().clone(),
        );
        policy.active = true;
        policy
    }
    fn sample_receipt(
        policy: &RamLfeProgramPolicy,
        executed_at_ms: u64,
        expires_at_ms: Option<u64>,
    ) -> RamLfeExecutionReceipt {
        RamLfeExecutionReceipt {
            payload: RamLfeExecutionReceiptPayload {
                program_id: policy.program_id.clone(),
                program_digest: Hash::new(b"program"),
                backend: policy.backend,
                verification_mode: policy.verification_mode,
                input_ciphertext_hash: Hash::new(b"input-ciphertext"),
                output_ciphertext_hash: Hash::new(b"output-ciphertext"),
                parameter_digest: Hash::new(b"parameters"),
                evaluation_key_digest: Hash::new(b"evaluation-keys"),
                output_hash: Hash::new(b"output"),
                associated_data_hash: Hash::new(b"associated-data"),
                executed_at_ms,
                expires_at_ms,
            },
            attestation: RamLfeReceiptAttestation::Proof(ProofBox::new(
                "unsupported".into(),
                vec![0xAA],
            )),
        }
    }
    #[test]
    fn validate_execution_receipt_rejects_expired_receipts() {
        let policy = sample_policy();
        let receipt = sample_receipt(&policy, 100, Some(200));
        let err = validate_production_receipt(&receipt, &policy, 200, test_guardrails())
            .expect_err("expired");
        assert!(err.contains("is expired"));
    }
    #[test]
    fn validate_execution_receipt_rejects_malformed_expiry() {
        let policy = sample_policy();
        let receipt = sample_receipt(&policy, 100, Some(100));
        let err = validate_production_receipt(&receipt, &policy, 150, test_guardrails())
            .expect_err("bad expiry");
        assert!(err.contains("expires at or before execution time"));
    }
    #[test]
    fn validate_execution_receipt_rejects_future_execution_time() {
        let policy = sample_policy();
        let receipt = sample_receipt(&policy, 200, None);
        let err = validate_production_receipt(&receipt, &policy, 100, test_guardrails())
            .expect_err("future");
        assert!(err.contains("executed in the future"));
    }
    fn sample_proof_payload() -> RamLfeExecutionReceiptPayload {
        RamLfeExecutionReceiptPayload {
            program_id: RamLfeProgramId::from_str("proof_program").expect("program id"),
            program_digest: Hash::new(b"program"),
            backend: RamLfeBackend::BfvProgrammedV1,
            verification_mode: RamLfeVerificationMode::Proof,
            input_ciphertext_hash: Hash::new(b"input-ciphertext"),
            output_ciphertext_hash: Hash::new(b"output-ciphertext"),
            parameter_digest: Hash::new(b"parameters"),
            evaluation_key_digest: Hash::new(b"evaluation-keys"),
            output_hash: Hash::new(b"output"),
            associated_data_hash: Hash::new(b"associated-data"),
            executed_at_ms: 100,
            expires_at_ms: None,
        }
    }
    /// Submit the original adversarial proof and metadata to actual policy and receipt admission.
    fn validate_proof_receipt(
        proof: &ProofBox,
        execution: &RamLfeExecutionReceiptPayload,
        verifier: &RamLfeProofVerifierMetadata,
        guardrails: crate::zk::ZkVerifyGuardrails,
    ) -> Result<(), String> {
        let resolver = KeyPair::try_from_seed(vec![0x72; 32], Algorithm::Ed25519)
            .expect("deterministic proof-refusal fixture key");
        let policy = RamLfeProgramPolicy::new(
            execution.program_id.clone(),
            AccountId::new(resolver.public_key().clone()),
            execution.backend,
            execution.verification_mode,
            PolicyCommitment {
                backend: execution.backend,
                policy_hash: Hash::new(b"unavailable-execution-relation-policy"),
                // Deliberately incomplete public parameters retain every supplied verifier
                // field. Proof-mode admission must refuse before attempting to parse them.
                public_parameters: norito::encode_canonical(verifier)
                    .expect("encode adversarial verifier metadata"),
            },
            resolver.public_key().clone(),
        );
        let policy_error = validate_program_policy(&policy)
            .expect_err("proof mode must fail actual program-policy admission");
        assert!(
            policy_error
                .to_string()
                .contains(PROOF_RELATION_UNAVAILABLE)
        );
        let receipt = RamLfeExecutionReceipt {
            payload: execution.clone(),
            attestation: RamLfeReceiptAttestation::Proof(proof.clone()),
        };
        validate_production_receipt(&receipt, &policy, execution.executed_at_ms, guardrails)
    }
    fn sample_proof_verifier() -> RamLfeProofVerifierMetadata {
        RamLfeProofVerifierMetadata {
            proof_backend: crate::zk::ZK_BACKEND_NATIVE_PIPA_R.to_owned(),
            circuit_id: crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID.to_owned(),
            public_inputs_schema_hash: Hash::new(b"ram-lfe-proof-schema"),
            verifying_key_bytes: b"ram-lfe-proof-vk".to_vec(),
        }
    }
    #[test]
    fn unavailable_execution_relation_rejects_a_valid_unrelated_native_proof() {
        let fixture = crate::zk::test_utils::stark_public_binding_fixture_envelope();
        let proof = fixture.proof_box(crate::zk::ZK_BACKEND_STARK_FRI_V1);
        let key = fixture
            .vk_box(crate::zk::ZK_BACKEND_STARK_FRI_V1)
            .expect("key");
        crate::zk::verify_for_relation(
            crate::zk::ProofRelation::PublicInputBinding,
            &proof,
            &key,
            test_guardrails(),
        )
        .map_err(|error| match error {
            iroha_core_zk::VerificationAttemptError::Rejected(error) => error,
            iroha_core_zk::VerificationAttemptError::Deferred(original) => {
                panic!("unexpected local verification refusal: {original}")
            }
        })
        .expect("control is a valid native public-input binding proof");
        let verifier = RamLfeProofVerifierMetadata {
            proof_backend: proof.backend.clone(),
            circuit_id: format!("{}:public-binding-demo", crate::zk::ZK_BACKEND_STARK_FRI_V1),
            public_inputs_schema_hash: Hash::new(&fixture.public_inputs),
            verifying_key_bytes: key.bytes,
        };
        assert_eq!(
            validate_proof_receipt(
                &proof,
                &sample_proof_payload(),
                &verifier,
                test_guardrails()
            ),
            Err(PROOF_RELATION_UNAVAILABLE.to_owned()),
        );
    }

    #[test]
    fn unavailable_execution_relation_rejects_before_reading_proof_or_envelope_metadata() {
        let proof = ProofBox::new(String::new(), vec![0xff]);
        let verifier = RamLfeProofVerifierMetadata {
            proof_backend: String::new(),
            circuit_id: String::new(),
            public_inputs_schema_hash: Hash::prehashed([0; 32]),
            verifying_key_bytes: vec![0xff],
        };
        assert_eq!(
            validate_proof_receipt(
                &proof,
                &sample_proof_payload(),
                &verifier,
                test_guardrails()
            ),
            Err(PROOF_RELATION_UNAVAILABLE.to_owned()),
        );
        let malformed_envelope = sample_proof_box(&verifier, |_| {});
        assert_eq!(
            validate_proof_receipt(
                &malformed_envelope,
                &sample_proof_payload(),
                &verifier,
                test_guardrails(),
            ),
            Err(PROOF_RELATION_UNAVAILABLE.to_owned()),
        );
    }
    fn sample_proof_box(
        verifier: &RamLfeProofVerifierMetadata,
        mutate: impl FnOnce(&mut OpenVerifyEnvelope),
    ) -> ProofBox {
        let vk = VerifyingKeyBox::new(
            verifier.proof_backend.clone(),
            verifier.verifying_key_bytes.clone(),
        );
        let mut envelope = OpenVerifyEnvelope {
            backend: BackendTag::NativePipaRPasta,
            circuit_id: verifier.circuit_id.clone(),
            vk_hash: crate::zk::hash_vk(&vk),
            public_inputs: b"ram-lfe-proof-schema".to_vec(),
            proof_bytes: vec![0xCA, 0xFE],
            aux: Vec::new(),
        };
        mutate(&mut envelope);
        ProofBox::new(
            verifier.proof_backend.clone(),
            norito::encode_canonical(&envelope).expect("encode canonical OpenVerifyEnvelope"),
        )
    }
    #[test]
    fn verify_execution_proof_rejects_noncanonical_envelope_metadata_before_proof_decode() {
        let verifier = sample_proof_verifier();
        let execution = sample_proof_payload();
        let bad_backend = sample_proof_box(&verifier, |envelope| {
            envelope.backend = BackendTag::Stark;
        });
        let err = validate_proof_receipt(&bad_backend, &execution, &verifier, test_guardrails())
            .expect_err("wrong envelope backend tag must reject before proof parsing");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
        let aux = sample_proof_box(&verifier, |envelope| {
            envelope.aux = b"unbound-ram-lfe-proof-metadata".to_vec();
        });
        let err = validate_proof_receipt(&aux, &execution, &verifier, test_guardrails())
            .expect_err("non-empty auxiliary bytes must reject before proof parsing");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
        let zero_vk_hash = sample_proof_box(&verifier, |envelope| {
            envelope.vk_hash = [0u8; Hash::LENGTH];
        });
        let err = validate_proof_receipt(&zero_vk_hash, &execution, &verifier, test_guardrails())
            .expect_err("zero verifier-key hash must reject before proof parsing");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
        let schema_drift = sample_proof_box(&verifier, |envelope| {
            envelope.public_inputs.extend_from_slice(b":schema-drift");
        });
        let err = validate_proof_receipt(&schema_drift, &execution, &verifier, test_guardrails())
            .expect_err("public-input schema drift must reject before proof parsing");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
        let wrong_vk_hash = sample_proof_box(&verifier, |envelope| {
            envelope.vk_hash = [0xA5; Hash::LENGTH];
        });
        let err = validate_proof_receipt(&wrong_vk_hash, &execution, &verifier, test_guardrails())
            .expect_err("wrong verifier-key hash must reject before proof parsing");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
    }
    #[test]
    fn verify_execution_proof_rejects_nonproduction_labels_before_decode() {
        let execution = sample_proof_payload();
        for backend in [
            "halo2/ipa:debug",
            "halo2/ipa:trusted-setup",
            "halo2/ipa:production-ready",
        ] {
            let mut verifier = sample_proof_verifier();
            verifier.proof_backend = backend.to_owned();
            let malformed = ProofBox::new(backend.to_owned(), vec![0xFF]);
            let err = validate_proof_receipt(&malformed, &execution, &verifier, test_guardrails())
                .expect_err("non-production backend labels must reject before decoding");
            assert!(
                err.contains(PROOF_RELATION_UNAVAILABLE),
                "backend {backend}: unexpected error: {err}"
            );
        }
    }
    #[test]
    fn verify_execution_proof_rejects_alternate_norito_layout_before_proof_decode() {
        let verifier = sample_proof_verifier();
        let execution = sample_proof_payload();
        let canonical = sample_proof_box(&verifier, |_| {});
        let envelope = norito::decode_canonical::<OpenVerifyEnvelope>(&canonical.bytes)
            .expect("decode canonical RAM-LFE proof envelope");
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let alternate_bytes = {
            let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
            norito::to_bytes(&envelope).expect("encode alternate-layout RAM-LFE proof envelope")
        };
        assert_ne!(alternate_bytes, canonical.bytes);
        let alternate = ProofBox::new(canonical.backend, alternate_bytes);
        let err = validate_proof_receipt(&alternate, &execution, &verifier, test_guardrails())
            .expect_err("alternate-layout RAM-LFE proof envelope must reject");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
    }
    #[test]
    fn associated_data_hash_is_independent_of_ambient_norito_layout() {
        let policy = sample_policy();
        let expected = expected_associated_data_hash(&policy)
            .expect("derive canonical RAM-LFE associated-data hash");
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        assert_eq!(
            expected_associated_data_hash(&policy)
                .expect("derive RAM-LFE associated-data hash under alternate ambient layout"),
            expected
        );
    }
    #[test]
    fn verify_execution_proof_refuses_regardless_of_node_guardrails() {
        let verifier = sample_proof_verifier();
        let execution = sample_proof_payload();
        let proof = sample_proof_box(&verifier, |_| {});
        let mut disabled = test_guardrails();
        disabled.pipa_r_enabled = false;
        let err = validate_proof_receipt(&proof, &execution, &verifier, disabled)
            .expect_err("disabled native PIPA-R verification must reject");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
        let mut envelope_limited = test_guardrails();
        envelope_limited.pipa_r_max_envelope_bytes = proof.bytes.len().saturating_sub(1);
        let err = validate_proof_receipt(&proof, &execution, &verifier, envelope_limited)
            .expect_err("oversized envelope must reject before decode");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
        let mut proof_limited = test_guardrails();
        proof_limited.pipa_r_max_proof_bytes = 1;
        let err = validate_proof_receipt(&proof, &execution, &verifier, proof_limited)
            .expect_err("oversized inner proof must reject");
        assert!(
            err.contains(PROOF_RELATION_UNAVAILABLE),
            "unexpected error: {err}"
        );
    }
}

#[cfg(test)]
mod current_hkdf_execution_tests {
    use super::*;
    use iroha_data_model::ram_lfe::{RamLfeAttestationPayload, RamLfeExecutionReceiptPayload};
    #[test]
    fn native_hkdf_execution_signature_metadata_and_original_lease_validate() {
        let signer =
            iroha_crypto::KeyPair::try_from_seed(vec![0x73; 32], iroha_crypto::Algorithm::MlDsa87)
                .unwrap();
        let secret = iroha_crypto::RamLfeSecret::try_from(vec![0x74; 32]).unwrap();
        let commitment = iroha_crypto::policy_commitment(secret.as_ref(), Vec::new()).unwrap();
        let program: iroha_data_model::ram_lfe::RamLfeProgramId = "current_owner".parse().unwrap();
        let mut policy = RamLfeProgramPolicy::new(
            program.clone(),
            iroha_data_model::account::AccountId::new(signer.public_key().clone()),
            RamLfeBackend::HkdfSha3_512PrfV1,
            RamLfeVerificationMode::Signed,
            commitment,
            signer.public_key().clone(),
        );
        let request = iroha_crypto::ClientRequest {
            normalized_input: b"native-hkdf-component-input".to_vec(),
            associated_data: norito::encode_canonical(&program).unwrap(),
        };
        let evaluated = iroha_crypto::evaluate_commitment_with_hidden_program(
            secret.as_ref(),
            &policy.commitment,
            &request,
            None,
        )
        .unwrap();
        let output = iroha_crypto::ram_lfe_output_hash(evaluated.opaque_id.as_ref());
        let (program_digest, parameter_digest, evaluation_key_digest) =
            iroha_data_model::identifier::hkdf_identifier_execution_metadata_v1(&policy.commitment)
                .unwrap();
        let payload = RamLfeExecutionReceiptPayload {
            program_id: program,
            program_digest,
            backend: policy.backend,
            verification_mode: policy.verification_mode,
            input_ciphertext_hash: Hash::new(b"private-commitment"),
            output_ciphertext_hash: output,
            parameter_digest,
            evaluation_key_digest,
            output_hash: output,
            associated_data_hash: Hash::new(&request.associated_data),
            executed_at_ms: 1_000,
            expires_at_ms: Some(31_000),
        };
        let receipt = RamLfeExecutionReceipt {
            attestation: RamLfeReceiptAttestation::Signed(
                payload.sign_attestation(signer.private_key()).unwrap(),
            ),
            payload,
        };
        let guardrails = crate::zk::ZkVerifyGuardrails {
            pipa_r_enabled: true,
            pipa_r_max_envelope_bytes: usize::MAX,
            pipa_r_max_proof_bytes: usize::MAX,
            stark_enabled: true,
            stark_max_envelope_bytes: usize::MAX,
            stark_max_proof_bytes: usize::MAX,
        };
        assert!(
            validate_production_receipt(&receipt, &policy, 1_001, guardrails)
                .unwrap_err()
                .contains("inactive")
        );
        policy.active = true;
        validate_production_receipt(&receipt, &policy, 1_001, guardrails).unwrap();
        for expiry in [None, Some(1_000), Some(121_001)] {
            let mut changed = receipt.clone();
            changed.payload.expires_at_ms = expiry;
            changed.attestation = RamLfeReceiptAttestation::Signed(
                changed
                    .payload
                    .sign_attestation(signer.private_key())
                    .unwrap(),
            );
            assert!(validate_production_receipt(&changed, &policy, 1_001, guardrails).is_err());
        }
        let mut changed = receipt.clone();
        changed.payload.program_digest = Hash::new(b"other-program");
        changed.attestation = RamLfeReceiptAttestation::Signed(
            changed
                .payload
                .sign_attestation(signer.private_key())
                .unwrap(),
        );
        assert!(validate_production_receipt(&changed, &policy, 1_001, guardrails).is_err());
    }
}
