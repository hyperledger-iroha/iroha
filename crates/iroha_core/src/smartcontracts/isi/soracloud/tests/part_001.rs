use super::*;
use std::{
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    sync::Arc,
    time::Duration,
};

#[cfg(feature = "zk-stark")]
use iroha_crypto::fhe_bfv::BfvBootstrapKeyMode;
use iroha_crypto::{
    Hash, KeyPair,
    fhe_bfv::{
        BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PREFIX_TRACE_BOUNDS_FIELD_COUNT_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PREFIX_TRACE_FIELD_COUNT_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_CLAIM_FIELD_COUNT_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_CLAIM_VERSION_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUT_HASH_BYTES_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUT_HASH_COUNT_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_MATERIAL_VERSION_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_DOMAIN,
        BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_MATERIAL_FIELD_COUNT_V1,
        BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_MATERIAL_VERSION_V1,
        BFV_FULL_BOOTSTRAP_PROOF_BACKEND_V1, BFV_FULL_BOOTSTRAP_PROOF_KEY_FORMAT_V1, BfvCiphertext,
        BfvEvaluationKeyBundle, BfvFullBootstrapAccumulatorV1,
        BfvFullBootstrapCircuitArtifactBundleV1, BfvFullBootstrapCircuitArtifactRoleV1,
        BfvFullBootstrapCircuitMaterialV1, BfvFullBootstrapLinearTransformDiagonalV1,
        BfvFullBootstrapLinearTransformV1, BfvFullBootstrapProofKeyV1,
        BfvFullBootstrapSampleExtractionV1, BfvIdentifierCiphertext, BfvIdentifierPublicParameters,
        BfvParameters, BfvPublicKey, BfvSecretKey, apply_galois_automorphism_ciphertext,
        bfv_balanced_multiplication_depth, bfv_encrypted_zero_refresh_residual_multiple_bound,
        bfv_fresh_bounded_noise_ciphertext_bound,
        bfv_full_bootstrap_arithmetic_air_constraint_system_material_v1,
        bfv_full_bootstrap_blind_rotation_key_for_packed_left_rotation_v1,
        bfv_full_bootstrap_circuit_material_digest,
        bfv_full_bootstrap_evaluator_artifact_set_digest_v1,
        bfv_full_bootstrap_proof_key_material_commitment_from_artifact_v1,
        bfv_full_bootstrap_proof_key_pair_commitment_from_artifacts_v1,
        bfv_full_bootstrap_proof_key_pair_from_key_material_v1,
        bfv_full_bootstrap_proof_public_input_schema_v1,
        bfv_full_bootstrap_sample_extraction_bounded_noise_switch_key_from_seed_v1,
        bfv_full_bootstrap_sample_extraction_switch_key_from_seed_v1,
        bootstrap_ciphertext_rns_exact_rounds,
        bootstrap_key_bounded_noise_with_max_refresh_rounds_from_seed, bootstrap_key_from_seed,
        bootstrap_key_with_max_refresh_rounds_from_seed,
        decode_bfv_full_bootstrap_blind_rotation_artifact_v1, decode_packed_plaintext_slots,
        decrypt, decrypt_bounded_noise, decrypt_identifier,
        encode_bfv_full_bootstrap_accumulator_artifact_v1,
        encode_bfv_full_bootstrap_arithmetic_air_constraint_system_artifact_v1,
        encode_bfv_full_bootstrap_blind_rotation_artifact_v1,
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1,
        encode_bfv_full_bootstrap_linear_transform_artifact_v1,
        encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1,
        encode_bfv_full_bootstrap_proof_key_artifact_v1,
        encode_bfv_full_bootstrap_proof_public_input_schema_artifact_v1,
        encode_bfv_full_bootstrap_sample_extraction_switch_key_artifact_v1,
        encode_packed_plaintext_slots, encrypt_bounded_noise_from_seed, encrypt_from_seed,
        encrypt_identifier_from_seed, full_bootstrap_key_from_material_v1,
        galois_key_bounded_noise_from_seed, galois_key_from_seed,
        keygen_bounded_noise_with_relinearization_from_seed, keygen_from_seed,
        packed_galois_slot_permutation, packed_left_rotation_galois_automorphism_power,
        packed_left_rotation_galois_automorphism_powers,
        registered_bfv_centered_scale_round_source_chain_digest,
        registered_bfv_key_switch_decomposition_chain,
        registered_bfv_key_switch_decomposition_chain_digest, registered_bfv_parameter_digest,
        registered_bfv_rns_modulus_chain, registered_bfv_rns_modulus_chain_digest,
        rotation_key_bounded_noise_from_seed, rotation_key_from_seed,
        validate_bfv_full_bootstrap_material_proof_profile_v1,
    },
};
use iroha_data_model::{
    Encode,
    account::Account,
    asset::{AssetDefinition, AssetDefinitionId, AssetId},
    domain::Domain,
    isi::{Grant, Mint},
    metadata::Metadata,
    nexus::{
        AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_MANAGED, DataSpaceId, LaneCatalog,
        LaneConfig, LaneId, LaneVisibility, PublicLaneStakeShare, PublicLaneValidatorRecord,
        PublicLaneValidatorStatus,
    },
    permission::Permission,
    prelude::Register,
    soracloud::{
        AgentApartmentManifestV1, BFV_REFRESH_TRANSCRIPT_BOOTSTRAP_KEY_ID_MAX_BYTES,
        BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES, BfvBootstrapRefreshTranscriptV1,
        BfvRefreshTranscriptModeV1, BfvRotationRefreshTranscriptV1, DecryptionAuthorityModeV1,
        DecryptionAuthorityPolicyV1, DecryptionRequestV1, FheDeterministicRoundingModeV1,
        FheExecutionPolicyV1, FheGovernanceBundleV1, FheJobInputRefV1, FheJobOperationV1,
        FheJobSpecV1, FheParamLifecycleV1, FheParamSetV1, FheSchemeV1, SECRET_ENVELOPE_VERSION_V1,
        SORA_HF_PLACEMENT_RECORD_VERSION_V1, SORA_HF_SHARED_LEASE_AUDIT_EVENT_VERSION_V1,
        SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1,
        SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_GAS_SCHEDULE_ID_V1,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_GAS_SCHEDULE_ID_V1,
        SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        SORACLOUD_FHE_INPUT_ADMISSION_GAS_SCHEDULE_ID_V1,
        SORACLOUD_FHE_INPUT_ADMISSION_MAX_STARK_WRAPPER_BYTES, SecretEnvelopeEncryptionV1,
        SecretEnvelopeV1, SoraArtifactKindV1, SoraArtifactRefV1, SoraCapabilityPolicyV1,
        SoraCertifiedResponsePolicyV1, SoraContainerManifestRefV1, SoraContainerManifestV1,
        SoraContainerRuntimeV1, SoraHfBackendFamilyV1, SoraHfModelFormatV1,
        SoraHfPlacementHostAssignmentV1, SoraHfPlacementHostRoleV1, SoraHfPlacementHostStatusV1,
        SoraHfPlacementRecordV1, SoraHfPlacementStatusV1, SoraHfResourceProfileV1,
        SoraHfSharedLeaseActionV1, SoraHfSharedLeaseAuditEventV1, SoraHttpServiceEconomicsV1,
        SoraInrouGuestOsV1, SoraInrouManifestV1, SoraLeaseVolumeBindingV1, SoraLeaseVolumeKindV1,
        SoraLifecycleHooksV1, SoraModelHostCapabilityRecordV1, SoraNetworkAllowlistEntryV1,
        SoraNetworkPolicyV1, SoraPrivateModelArtifactRefV1,
        SoraPrivateUploadedModelExecutionReceiptV1, SoraResourceLimitsV1, SoraRolloutPolicyV1,
        SoraRouteTargetV1, SoraRouteVisibilityV1, SoraServiceHandlerClassV1, SoraServiceHandlerV1,
        SoraServiceManifestV1, SoraStateBindingV1, SoraStateEncryptionV1, SoraStateMutabilityV1,
        SoraStateMutationOperationV1, SoraStateScopeV1, SoraTlsModeV1,
        SoracloudRuntimeProvenancePurposeV1, encode_soracloud_runtime_provenance_preimage_v1,
    },
    sorafs::pin_registry::ManifestDigest,
};
use iroha_primitives::json::Json;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, SAMPLE_GENESIS_ACCOUNT_ID};
use sha2::{Digest, Sha256};

use crate::{
    block::ValidBlock,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World, WorldReadOnly},
};

trait ExpectValue<T> {
    fn expect_value(self) -> T;
}

trait ExpectError<E> {
    fn expect_error(self) -> E;
}

impl<T, E: std::fmt::Debug> ExpectValue<T> for Result<T, E> {
    #[track_caller]
    fn expect_value(self) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("expected success, got {error:?}"),
        }
    }
}

impl<T> ExpectValue<T> for Option<T> {
    #[track_caller]
    fn expect_value(self) -> T {
        match self {
            Some(value) => value,
            None => panic!("expected a value"),
        }
    }
}

impl<T, E> ExpectError<E> for Result<T, E> {
    #[track_caller]
    fn expect_error(self) -> E {
        match self {
            Err(error) => error,
            Ok(_) => panic!("expected an error"),
        }
    }
}

#[derive(Clone, Copy)]
enum VerifierRecordTamper {
    Status,
    Namespace,
    Backend,
    Curve,
    PublicInputs,
    CircuitId,
    Version,
    GasSchedule,
    InactiveCircuitMapping,
    MaxProofBytes,
    MissingKey,
    VkLen,
    Commitment,
    KeyBytes,
}

fn verifier_record_tamper_cases() -> [(VerifierRecordTamper, &'static str); 13] {
    use VerifierRecordTamper as Tamper;

    [
        (Tamper::Status, "verifying key is not active"),
        (Tamper::Namespace, "soracloud namespace"),
        (Tamper::Backend, "must use STARK backend"),
        (Tamper::Curve, "goldilocks STARK field"),
        (Tamper::PublicInputs, "public-input schema mismatch"),
        (Tamper::CircuitId, "canonical v1 circuit"),
        (Tamper::Version, "canonical v1 circuit version"),
        (Tamper::GasSchedule, "gas_schedule_id mismatch"),
        (Tamper::InactiveCircuitMapping, "circuit/version not active"),
        (Tamper::MaxProofBytes, "max_proof_bytes"),
        (Tamper::MissingKey, "verifying key bytes missing"),
        (Tamper::VkLen, "vk_len mismatch"),
        (Tamper::Commitment, "verifying-key commitment mismatch"),
    ]
}

fn verifier_record_for_tamper<'a>(
    state_transaction: &'a mut StateTransaction<'_, '_>,
    vk_id: &iroha_data_model::proof::VerifyingKeyId,
) -> &'a mut iroha_data_model::proof::VerifyingKeyRecord {
    state_transaction
        .world
        .verifying_keys
        .get_mut(vk_id)
        .expect_value()
}

fn tamper_verifier_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    vk_id: &iroha_data_model::proof::VerifyingKeyId,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
    canonical_circuit_id: &str,
    canonical_version: u32,
    tamper: VerifierRecordTamper,
) {
    match tamper {
        VerifierRecordTamper::Status => {
            verifier_record_for_tamper(state_transaction, vk_id).status =
                ConfidentialStatus::Withdrawn;
        }
        VerifierRecordTamper::Namespace => {
            verifier_record_for_tamper(state_transaction, vk_id).namespace = "other".to_owned();
        }
        VerifierRecordTamper::Backend => {
            verifier_record_for_tamper(state_transaction, vk_id).backend =
                BackendTag::Halo2IpaPasta;
        }
        VerifierRecordTamper::Curve => {
            verifier_record_for_tamper(state_transaction, vk_id).curve = "bn254".to_owned();
        }
        VerifierRecordTamper::PublicInputs => {
            verifier_record_for_tamper(state_transaction, vk_id).public_inputs_schema_hash =
                [0xA7; Hash::LENGTH];
        }
        VerifierRecordTamper::CircuitId => {
            verifier_record_for_tamper(state_transaction, vk_id).circuit_id =
                format!("{canonical_circuit_id}_tampered");
        }
        VerifierRecordTamper::Version => {
            verifier_record_for_tamper(state_transaction, vk_id).version =
                canonical_version.saturating_add(1);
        }
        VerifierRecordTamper::GasSchedule => {
            verifier_record_for_tamper(state_transaction, vk_id).gas_schedule_id =
                Some("wrong_soracloud_gas".to_owned());
        }
        VerifierRecordTamper::InactiveCircuitMapping => {
            state_transaction
                .world
                .verifying_keys_by_circuit
                .remove((canonical_circuit_id.to_owned(), canonical_version));
        }
        VerifierRecordTamper::MaxProofBytes => {
            verifier_record_for_tamper(state_transaction, vk_id).max_proof_bytes = 1;
        }
        VerifierRecordTamper::MissingKey => {
            verifier_record_for_tamper(state_transaction, vk_id).key = None;
        }
        VerifierRecordTamper::VkLen => {
            verifier_record_for_tamper(state_transaction, vk_id).vk_len =
                u32::try_from(vk_box.bytes.len())
                    .expect_value()
                    .saturating_add(1);
        }
        VerifierRecordTamper::Commitment => {
            verifier_record_for_tamper(state_transaction, vk_id).commitment = [0xA8; Hash::LENGTH];
        }
        VerifierRecordTamper::KeyBytes => {
            let mut drifted_key = vk_box.clone();
            drifted_key.bytes.push(0xA9);
            let record = verifier_record_for_tamper(state_transaction, vk_id);
            record.vk_len = u32::try_from(drifted_key.bytes.len()).expect_value();
            record.key = Some(drifted_key);
        }
    }
}

fn checked_signature(
    private_key: &iroha_crypto::PrivateKey,
    payload: &[u8],
) -> iroha_crypto::Signature {
    iroha_crypto::Signature::try_new(private_key, payload).expect_value()
}

const SMALL_ORDER_ED25519_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

const NONCANONICAL_ED25519_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

fn signature_with_malformed_ed25519_r(
    signature: &iroha_crypto::Signature,
    replacement_r: &[u8; 32],
) -> iroha_crypto::Signature {
    let mut payload = signature.payload().to_vec();
    payload[..replacement_r.len()].copy_from_slice(replacement_r);
    iroha_crypto::Signature::from_bytes(&payload)
}

#[test]
fn soracloud_provenance_signature_admission_rejects_malformed_ed25519_signature_r() {
    let key_pair =
        KeyPair::try_from_seed(vec![0x61; 32], iroha_crypto::Algorithm::Ed25519).expect_value();
    let payload = b"soracloud-provenance-ed25519-admission";
    let signature = checked_signature(key_pair.private_key(), payload);

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        let malformed_signature = signature_with_malformed_ed25519_r(&signature, &replacement_r);

        assert!(
            verify_signature_for_signer(&malformed_signature, key_pair.public_key(), payload)
                .is_err(),
            "{label} Soracloud provenance Ed25519 admission must reject malformed R before backend verification"
        );
    }
}

#[test]
fn soracloud_provenance_signature_admission_rejects_malformed_mldsa_signature_lengths() {
    let key_pair =
        KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::MlDsa).expect_value();
    let payload = b"soracloud-provenance-mldsa-admission";
    let signature = checked_signature(key_pair.private_key(), payload);
    verify_signature_for_signer(&signature, key_pair.public_key(), payload).expect_value();
    let valid_signature = signature.payload().to_vec();

    for (label, replacement_signature) in [
        (
            "short",
            valid_signature[..valid_signature.len() - 1].to_vec(),
        ),
        ("overlong", {
            let mut payload = valid_signature.clone();
            payload.push(0x64);
            payload
        }),
    ] {
        let malformed_signature = iroha_crypto::Signature::from_bytes(&replacement_signature);

        assert_eq!(
            verify_signature_for_signer(&malformed_signature, key_pair.public_key(), payload)
                .expect_error(),
            iroha_crypto::Error::BadSignature,
            "{label} Soracloud ML-DSA signature length was not rejected"
        );
    }
}

#[track_caller]
fn checked_keypair() -> KeyPair {
    let caller = std::panic::Location::caller();
    let mut seed = Sha256::new();
    seed.update(b"iroha-core-soracloud-test-keypair-v1");
    seed.update(caller.file().as_bytes());
    seed.update(caller.line().to_le_bytes());
    seed.update(caller.column().to_le_bytes());
    KeyPair::try_from_seed(seed.finalize().to_vec(), iroha_crypto::Algorithm::default())
        .expect_value()
}

#[test]
fn checked_keypair_helper_preserves_default_algorithm() {
    assert_eq!(
        checked_keypair().algorithm(),
        iroha_crypto::Algorithm::default()
    );
}

#[test]
fn checked_keypair_helper_is_deterministic_per_call_site() {
    let fixture = || checked_keypair();
    let first = fixture();
    let second = fixture();
    assert_eq!(first.public_key(), second.public_key());

    let other_call_site = checked_keypair();
    assert_ne!(first.public_key(), other_call_site.public_key());
}

#[test]
fn soracloud_provenance_rejects_multisig_authority_without_panicking() {
    let member_key = checked_keypair();
    let member = iroha_data_model::account::MultisigMember::new(member_key.public_key().clone(), 1)
        .expect_value();
    let policy = iroha_data_model::account::MultisigPolicy::new(1, vec![member]).expect_value();
    let authority = AccountId::new_multisig(policy);

    let error = single_signatory_authority(&authority).expect_error();
    assert!(
        matches!(
            &error,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains("single-signatory transaction authority")
        ),
        "unexpected multisig provenance rejection: {error:?}"
    );
}

fn seed_test_call_hash(state_transaction: &mut StateTransaction<'_, '_>, byte: u8) {
    state_transaction.tx_call_hash = Some(Hash::prehashed([byte; Hash::LENGTH]));
}

fn seed_domain_name_lease_tx(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    domain_id: &DomainId,
) {
    let selector = crate::sns::selector_for_domain(domain_id).expect_value();
    let address = iroha_data_model::account::AccountAddress::from_account_id(owner).expect_value();
    let record = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    state_transaction.world.smart_contract_state.insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    );
}

fn state_with_soracloud_permission(kura: &Arc<Kura>) -> Result<State, eyre::Report> {
    state_with_soracloud_permission_on_chain(
        kura,
        iroha_data_model::ChainId::from("00000000-0000-0000-0000-000000000000"),
    )
}

fn sample_soracloud_state() -> Result<State, eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    state_with_soracloud_permission(&kura)
}

#[track_caller]
fn sample_block_header() -> iroha_data_model::block::BlockHeader {
    ValidBlock::new_dummy(&checked_keypair().into_parts().1)
        .as_ref()
        .header()
}

fn sample_block_header_at(creation_time_ms: u64) -> iroha_data_model::block::BlockHeader {
    ValidBlock::new_dummy_and_modify_header(&checked_keypair().into_parts().1, |header| {
        header.creation_time_ms = creation_time_ms;
    })
    .as_ref()
    .header()
}

fn state_with_soracloud_permission_on_chain(
    kura: &Arc<Kura>,
    chain_id: iroha_data_model::ChainId,
) -> Result<State, eyre::Report> {
    let world = World::with([], [], []);
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura.clone(), query_handle, chain_id);
    let mut state_block = state.block(sample_block_header());
    let mut state_transaction = state_block.transaction();
    let wonderland: iroha_data_model::domain::DomainId =
        DomainId::try_new("wonderland", "universal")?;
    seed_domain_name_lease_tx(
        &mut state_transaction,
        &SAMPLE_GENESIS_ACCOUNT_ID,
        &wonderland,
    );
    Register::domain(Domain::new(wonderland.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
    Grant::account_permission(
        Permission::new(CAN_MANAGE_SORACLOUD_PERMISSION.into(), Json::new(())),
        ALICE_ID.clone(),
    )
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
    state_transaction.world.public_lane_validators.insert(
        (LaneId::SINGLE, ALICE_ID.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::SINGLE,
            validator: ALICE_ID.clone(),
            peer_id: PeerId::from(ALICE_ID.expect_single_signatory().clone()),
            stake_account: ALICE_ID.clone(),
            total_stake: Quantity::from(1_000_u64),
            self_stake: Quantity::from(1_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    state_transaction.apply();
    state_block.commit()?;
    Ok(state)
}

#[test]
fn soracloud_permission_allows_granted_authority() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let state_transaction = state_block.transaction();

    require_soracloud_permission(&ALICE_ID, &state_transaction)?;
    Ok(())
}

#[test]
fn soracloud_permission_rejects_ungranted_authority_on_all_supported_chains()
-> Result<(), eyre::Report> {
    for chain_id in [
        "00000000-0000-0000-0000-000000000000",
        TAIRA_TESTNET_CHAIN_ID,
    ] {
        let kura = Kura::blank_kura_for_testing();
        let state = state_with_soracloud_permission_on_chain(
            &kura,
            iroha_data_model::ChainId::from(chain_id),
        )?;
        let mut state_block = state.block(sample_block_header());
        let mut state_transaction = state_block.transaction();
        Register::account(Account::new(BOB_ID.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;

        let error = require_soracloud_permission(&BOB_ID, &state_transaction).expect_error();
        assert!(
            matches!(
                error,
                InstructionExecutionError::InvariantViolation(message)
                    if message.as_ref() == "not permitted: CanManageSoracloud"
            ),
            "ungranted authority was admitted on {chain_id}"
        );
    }
    Ok(())
}

#[test]
fn soracloud_permission_accepts_exact_assigned_role() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut state_transaction = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
    let role_id: RoleId = "soracloud_operator".parse().expect_value();
    let role = Role::new(role_id.clone(), BOB_ID.clone())
        .add_permission(Permission::new(
            CAN_MANAGE_SORACLOUD_PERMISSION.into(),
            Json::new(()),
        ))
        .build(&BOB_ID);
    state_transaction.world.roles.insert(role_id.clone(), role);
    state_transaction.world.account_roles.insert(
        crate::role::RoleIdWithOwner::new(BOB_ID.clone(), role_id),
        (),
    );

    require_soracloud_permission(&BOB_ID, &state_transaction)?;
    Ok(())
}

#[test]
fn soracloud_permission_rejects_same_name_wrong_payload_direct_and_role() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut state_transaction = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
    state_transaction.world.add_account_permission(
        &BOB_ID,
        Permission::new(CAN_MANAGE_SORACLOUD_PERMISSION.into(), Json::new("all")),
    );
    let role_id: RoleId = "malformed_soracloud_operator".parse().expect_value();
    let role = Role::new(role_id.clone(), BOB_ID.clone())
        .add_permission(Permission::new(
            CAN_MANAGE_SORACLOUD_PERMISSION.into(),
            Json::new(true),
        ))
        .build(&BOB_ID);
    state_transaction.world.roles.insert(role_id.clone(), role);
    state_transaction.world.account_roles.insert(
        crate::role::RoleIdWithOwner::new(BOB_ID.clone(), role_id),
        (),
    );

    let error = require_soracloud_permission(&BOB_ID, &state_transaction).expect_error();
    assert!(matches!(
        error,
        InstructionExecutionError::InvariantViolation(message)
            if message.as_ref() == "not permitted: CanManageSoracloud"
    ));
    Ok(())
}

#[test]
fn soracloud_active_validator_authority_rejects_mismatched_public_lane_validator_rows()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut state_transaction = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;

    state_transaction.world.public_lane_validators.insert(
        (LaneId::SINGLE, BOB_ID.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::new(8),
            validator: BOB_ID.clone(),
            peer_id: PeerId::from(BOB_ID.expect_single_signatory().clone()),
            stake_account: BOB_ID.clone(),
            total_stake: Quantity::from(9_000_u64),
            self_stake: Quantity::from(9_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    assert!(
        require_active_public_lane_validator(&BOB_ID, &state_transaction).is_err(),
        "a row whose storage-key lane disagrees with the embedded record lane must not grant Soracloud runtime authority"
    );

    state_transaction.world.public_lane_validators.insert(
        (LaneId::SINGLE, BOB_ID.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::SINGLE,
            validator: ALICE_ID.clone(),
            peer_id: PeerId::from(BOB_ID.expect_single_signatory().clone()),
            stake_account: BOB_ID.clone(),
            total_stake: Quantity::from(8_000_u64),
            self_stake: Quantity::from(8_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    assert!(
        require_active_public_lane_validator(&BOB_ID, &state_transaction).is_err(),
        "a row whose storage-key validator disagrees with the embedded record validator must not grant Soracloud runtime authority"
    );
    Ok(())
}

fn insert_active_public_lane_validator(
    state_transaction: &mut StateTransaction<'_, '_>,
    validator: AccountId,
    total_stake: u64,
) {
    let bonded = Quantity::from(total_stake);
    state_transaction.world.public_lane_validators.insert(
        (LaneId::SINGLE, validator.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::SINGLE,
            validator: validator.clone(),
            peer_id: PeerId::from(validator.expect_single_signatory().clone()),
            stake_account: validator.clone(),
            total_stake: bonded.clone(),
            self_stake: bonded.clone(),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    state_transaction.world.public_lane_stake_shares.insert(
        (LaneId::SINGLE, validator.clone(), validator.clone()),
        PublicLaneStakeShare {
            lane_id: LaneId::SINGLE,
            validator: validator.clone(),
            staker: validator,
            bonded,
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        },
    );
}

fn install_future_created_autoscale_lane(
    state_transaction: &mut StateTransaction<'_, '_>,
    lane_id: LaneId,
    created_height: u64,
) {
    let mut lane = LaneConfig {
        id: lane_id,
        alias: format!("elastic-lane-{}", lane_id.as_u32()),
        dataspace_id: DataSpaceId::UNIVERSAL,
        visibility: LaneVisibility::Public,
        ..LaneConfig::default()
    };
    lane.metadata
        .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
    lane.metadata.insert(
        AUTOSCALE_META_CREATED_HEIGHT.to_owned(),
        created_height.to_string(),
    );
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut lane);
    let lane_count = NonZeroU32::new(lane_id.as_u32().saturating_add(1)).expect_value();
    state_transaction.nexus.enabled = true;
    state_transaction.nexus.autoscale.enabled = true;
    state_transaction.nexus.autoscale.min_lanes = NonZeroU32::new(1).expect_value();
    state_transaction.nexus.autoscale.max_lanes = lane_count;
    state_transaction.nexus.lane_catalog =
        LaneCatalog::new(lane_count, vec![LaneConfig::default(), lane]).expect_value();
    state_transaction.nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(
            &state_transaction.nexus.lane_catalog,
        );
}

fn insert_active_public_lane_validator_on_lane(
    state_transaction: &mut StateTransaction<'_, '_>,
    lane_id: LaneId,
    validator: AccountId,
    total_stake: u64,
) {
    let bonded = Quantity::from(total_stake);
    state_transaction.world.public_lane_validators.insert(
        (lane_id, validator.clone()),
        PublicLaneValidatorRecord {
            lane_id,
            validator: validator.clone(),
            peer_id: PeerId::from(validator.expect_single_signatory().clone()),
            stake_account: validator.clone(),
            total_stake: bonded.clone(),
            self_stake: bonded.clone(),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    state_transaction.world.public_lane_stake_shares.insert(
        (lane_id, validator.clone(), validator.clone()),
        PublicLaneStakeShare {
            lane_id,
            validator: validator.clone(),
            staker: validator,
            bonded,
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        },
    );
}

#[test]
fn soracloud_active_validator_authority_rejects_future_created_autoscale_lane_record()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut state_transaction = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;

    let future_lane = LaneId::new(1);
    install_future_created_autoscale_lane(&mut state_transaction, future_lane, 7);
    insert_active_public_lane_validator_on_lane(
        &mut state_transaction,
        future_lane,
        BOB_ID.clone(),
        9_000,
    );

    assert!(
        require_active_public_lane_validator(&BOB_ID, &state_transaction).is_err(),
        "active validator rows on future-created autoscale lanes must not grant Soracloud runtime authority before activation"
    );
    let stakes = hf_active_validator_stakes(&state_transaction)?;
    assert!(
        !stakes.contains_key(&BOB_ID),
        "future-created autoscale lane validator rows must not contribute HF placement stake"
    );
    Ok(())
}

#[test]
fn hf_active_validator_stakes_ignore_mismatched_public_lane_validator_rows()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut state_transaction = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut state_transaction)?;
    insert_active_public_lane_validator(&mut state_transaction, BOB_ID.clone(), 700);
    let future_lane = LaneId::new(1);
    install_future_created_autoscale_lane(&mut state_transaction, future_lane, 7);
    insert_active_public_lane_validator_on_lane(
        &mut state_transaction,
        future_lane,
        BOB_ID.clone(),
        9_000,
    );

    state_transaction.world.public_lane_validators.insert(
        (LaneId::new(2), BOB_ID.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::new(3),
            validator: BOB_ID.clone(),
            peer_id: PeerId::from(BOB_ID.expect_single_signatory().clone()),
            stake_account: BOB_ID.clone(),
            total_stake: Quantity::from(9_000_u64),
            self_stake: Quantity::from(9_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    state_transaction.world.public_lane_validators.insert(
        (LaneId::new(4), BOB_ID.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::new(4),
            validator: ALICE_ID.clone(),
            peer_id: PeerId::from(BOB_ID.expect_single_signatory().clone()),
            stake_account: BOB_ID.clone(),
            total_stake: Quantity::from(8_000_u64),
            self_stake: Quantity::from(8_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );

    let stakes = hf_active_validator_stakes(&state_transaction)?;
    assert_eq!(stakes.get(&ALICE_ID), Some(&1_000_u128));
    assert_eq!(
        stakes.get(&BOB_ID),
        Some(&700_u128),
        "mismatched key/record validator rows must not inflate HF active stake"
    );
    Ok(())
}

fn configure_staking_assets_for_validator_slash_test(
    state_transaction: &mut StateTransaction<'_, '_>,
    validator: &AccountId,
    escrow_balance: u64,
) -> Result<AssetDefinitionId, eyre::Report> {
    Register::account(Account::new(validator.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, state_transaction)?;
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "stake".parse().expect_value(),
    );
    Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone())
            .with_name(asset_definition_id.name().to_string()),
    )
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, state_transaction)?;
    Mint::asset_quantity(
        escrow_balance,
        AssetId::new(asset_definition_id.clone(), ALICE_ID.clone()),
    )
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, state_transaction)?;
    state_transaction.nexus.staking.stake_asset_id = asset_definition_id.to_string();
    state_transaction.nexus.staking.stake_escrow_account_id = ALICE_ID.to_string();
    state_transaction.nexus.staking.slash_sink_account_id = ALICE_ID.to_string();
    Ok(asset_definition_id)
}

fn sample_hf_shared_lease_pool_record(
    pool_id: Hash,
    source_id: Hash,
    window_started_at_ms: u64,
) -> SoraHfSharedLeasePoolV1 {
    SoraHfSharedLeasePoolV1 {
        schema_version: SORA_HF_SHARED_LEASE_POOL_VERSION_V1,
        pool_id,
        source_id,
        storage_class: StorageClass::Warm,
        lease_asset_definition_id: AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").expect_value(),
            "xor".parse().expect_value(),
        ),
        base_fee: "0.00001".parse().expect_value(),
        lease_term_ms: 60_000,
        window_started_at_ms,
        window_expires_at_ms: window_started_at_ms + 60_000,
        active_member_count: 1,
        status: SoraHfSharedLeaseStatusV1::Active,
        queued_next_window: None,
    }
}

fn sample_bundle(
    service_name: &str,
    service_version: &str,
    canary_percent: u8,
) -> SoraDeploymentBundleV1 {
    let container = SoraContainerManifestV1 {
        schema_version: iroha_data_model::soracloud::SORA_CONTAINER_MANIFEST_VERSION_V1,
        runtime: SoraContainerRuntimeV1::Ivm,
        bundle_hash: Hash::new(format!("bundle:{service_name}:{service_version}").as_bytes()),
        bundle_path: "/bundles/service.ivm".to_string(),
        entrypoint: "main".to_string(),
        args: Vec::new(),
        env: std::collections::BTreeMap::new(),
        inrou: None,
        required_config_names: Vec::new(),
        required_secret_names: Vec::new(),
        config_exports: Vec::new(),
        capabilities: SoraCapabilityPolicyV1 {
            network: SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
                "api.example.test",
                [443],
            )]),
            allow_wallet_signing: false,
            allow_state_writes: false,
            allow_model_inference: false,
            allow_model_training: false,
        },
        resources: SoraResourceLimitsV1 {
            cpu_millis: NonZeroU32::new(500).expect_value(),
            memory_bytes: NonZeroU64::new(64 * 1024 * 1024).expect_value(),
            ephemeral_storage_bytes: NonZeroU64::new(64 * 1024 * 1024).expect_value(),
            max_open_files: NonZeroU32::new(1024).expect_value(),
            max_tasks: NonZeroU16::new(32).expect_value(),
        },
        lifecycle: SoraLifecycleHooksV1 {
            start_grace_secs: NonZeroU32::new(10).expect_value(),
            stop_grace_secs: NonZeroU32::new(10).expect_value(),
            healthcheck_path: Some("/health".to_string()),
        },
    };
    let container_manifest_hash = Hash::new(Encode::encode(&container));

    SoraDeploymentBundleV1 {
        schema_version: iroha_data_model::soracloud::SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service: SoraServiceManifestV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_MANIFEST_VERSION_V1,
            service_name: service_name.parse().expect_value(),
            service_version: service_version.to_string(),
            execution_plane:
                iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::DeterministicService,
            container: SoraContainerManifestRefV1 {
                manifest_hash: container_manifest_hash,
                expected_schema_version:
                    iroha_data_model::soracloud::SORA_CONTAINER_MANIFEST_VERSION_V1,
            },
            replicas: NonZeroU16::new(2).expect_value(),
            route: Some(SoraRouteTargetV1 {
                host: format!("{service_name}.example.test"),
                path_prefix: "/".to_string(),
                service_port: NonZeroU16::new(8080).expect_value(),
                visibility: SoraRouteVisibilityV1::Public,
                tls_mode: SoraTlsModeV1::Required,
            }),
            rollout: SoraRolloutPolicyV1 {
                canary_percent,
                max_unavailable_replicas: 0,
                health_window_secs: NonZeroU32::new(30).expect_value(),
                automatic_rollback_failures: NonZeroU32::new(2).expect_value(),
            },
            economics: Default::default(),
            state_bindings: vec![SoraStateBindingV1 {
                schema_version: iroha_data_model::soracloud::SORA_STATE_BINDING_VERSION_V1,
                binding_name: "session".parse().expect_value(),
                key_prefix: "/state/session".to_string(),
                scope: SoraStateScopeV1::ServiceState,
                encryption: SoraStateEncryptionV1::Plaintext,
                mutability: SoraStateMutabilityV1::ReadOnly,
                max_item_bytes: NonZeroU64::new(1024).expect_value(),
                max_total_bytes: NonZeroU64::new(2048).expect_value(),
            }],
            lease_volumes: Vec::new(),
            handlers: vec![SoraServiceHandlerV1 {
                handler_name: "query".parse().expect_value(),
                class: SoraServiceHandlerClassV1::Query,
                entrypoint: "serve_query".to_string(),
                route_path: Some("/query".to_string()),
                certified_response: SoraCertifiedResponsePolicyV1::AuditReceipt,
                mailbox: None,
            }],
            artifacts: vec![SoraArtifactRefV1 {
                kind: SoraArtifactKindV1::StaticAsset,
                artifact_hash: Hash::new(
                    format!("asset:{service_name}:{service_version}").as_bytes(),
                ),
                artifact_path: "/public/index.html".to_string(),
                handler_name: Some("query".parse().expect_value()),
            }],
        },
    }
}

fn sample_inrou_manifest() -> SoraInrouManifestV1 {
    SoraInrouManifestV1 {
        schema_version: iroha_data_model::soracloud::SORA_INROU_MANIFEST_VERSION_V1,
        guest_os: SoraInrouGuestOsV1::DebianSlim,
        guest_images: std::collections::BTreeMap::from([
            (
                iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664,
                iroha_data_model::soracloud::SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/x86_64/vmlinux".to_string(),
                    rootfs_image_path: "/inrou/x86_64/rootfs.ext4".to_string(),
                    initrd_image_path: None,
                    distribution: Default::default(),
                    published_artifact: None,
                },
            ),
            (
                iroha_data_model::soracloud::SoraInrouGuestIsaV1::Aarch64,
                iroha_data_model::soracloud::SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/aarch64/vmlinux".to_string(),
                    rootfs_image_path: "/inrou/aarch64/rootfs.ext4".to_string(),
                    initrd_image_path: None,
                    distribution: Default::default(),
                    published_artifact: None,
                },
            ),
        ]),
        bootstrap_user_data_path: None,
        ssh_authorized_keys: vec!["ssh-ed25519 test-key soracloud-tests".to_string()],
    }
}

fn sample_inrou_lease_volumes() -> Vec<SoraLeaseVolumeBindingV1> {
    vec![
        SoraLeaseVolumeBindingV1 {
            volume_name: "root_disk".parse().expect_value(),
            kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/".to_string(),
            max_total_bytes: NonZeroU64::new(8 * 1024 * 1024 * 1024).expect_value(),
        },
        SoraLeaseVolumeBindingV1 {
            volume_name: "service_state".parse().expect_value(),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: StorageClass::Warm,
            mount_path: "/var/lib/sora".to_string(),
            max_total_bytes: NonZeroU64::new(1024 * 1024).expect_value(),
        },
    ]
}

fn sample_inrou_replica_runtime_state_for(
    service_name: iroha_data_model::name::Name,
    service_version: &str,
    replica_slot: u16,
    validator_account_id: AccountId,
) -> SoraInrouReplicaRuntimeStateV1 {
    SoraInrouReplicaRuntimeStateV1 {
        schema_version: SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1,
        service_name,
        service_version: service_version.to_string(),
        replica_slot,
        validator_account_id,
        peer_id: "12D3KooWInrouRuntimePeer".to_string(),
        selected_backend: SoraInrouRuntimeBackendV1::PortableVm,
        selected_guest_isa: SoraInrouGuestIsaV1::Aarch64,
        health_status: iroha_data_model::soracloud::SoraServiceHealthStatusV1::Healthy,
        load_factor_bps: 250,
        materialized_bundle_hash: Hash::new(b"inrou-runtime-state-test-bundle"),
        accounted_egress_bytes: 0,
        pending_mailbox_message_count: 0,
        last_receipt_id: None,
        updated_at_ms: 1_000,
        last_error: None,
    }
}

fn sample_inrou_service_placement_record_for(
    service_name: iroha_data_model::name::Name,
    service_version: &str,
    runtime_state: &SoraInrouReplicaRuntimeStateV1,
) -> SoraInrouServicePlacementRecordV1 {
    SoraInrouServicePlacementRecordV1 {
        schema_version: SORA_INROU_SERVICE_PLACEMENT_RECORD_VERSION_V1,
        service_name,
        service_version: service_version.to_string(),
        desired_replica_count: runtime_state.replica_slot,
        eligible_validator_count: 1,
        placements: vec![SoraInrouReplicaPlacementV1 {
            replica_slot: runtime_state.replica_slot,
            validator_account_id: runtime_state.validator_account_id.clone(),
            peer_id: runtime_state.peer_id.clone(),
            selected_backend: runtime_state.selected_backend,
            selected_guest_isa: runtime_state.selected_guest_isa,
            selected_geography_tag: None,
            selection_latency_ms: None,
        }],
        reconciled_at_ms: 1_000,
        last_error: None,
    }
}

fn insert_inrou_service_placement_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    placement: SoraInrouServicePlacementRecordV1,
) {
    state_transaction
        .world
        .soracloud_inrou_service_placements
        .insert(
            (
                placement.service_name.as_ref().to_owned(),
                placement.service_version.clone(),
            ),
            placement,
        );
}

#[test]
fn service_runtime_mutations_require_exact_validator_placement() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
    insert_active_public_lane_validator(&mut stx, BOB_ID.clone(), 500);

    let bundle = sample_bundle("victim_runtime", "1.0.0", 0);
    deploy_service_bundle(&mut stx, &bundle)?;

    let victim_name = bundle.service.service_name.clone();
    let victim_version = bundle.service.service_version.as_str();
    let other_bundle = sample_bundle("assigned_elsewhere", "2.0.0", 0);
    deploy_service_bundle(&mut stx, &other_bundle)?;
    let other_name = other_bundle.service.service_name.clone();
    let other_version = other_bundle.service.service_version.as_str();

    let alice_runtime = sample_inrou_replica_runtime_state_for(
        victim_name.clone(),
        victim_version,
        1,
        ALICE_ID.clone(),
    );
    let alice_placement = sample_inrou_service_placement_record_for(
        victim_name.clone(),
        victim_version,
        &alice_runtime,
    );
    insert_inrou_service_placement_record(&mut stx, alice_placement);

    let bob_other_runtime = sample_inrou_replica_runtime_state_for(
        other_name.clone(),
        other_version,
        1,
        BOB_ID.clone(),
    );
    let bob_other_placement = sample_inrou_service_placement_record_for(
        other_name.clone(),
        other_version,
        &bob_other_runtime,
    );
    insert_inrou_service_placement_record(&mut stx, bob_other_placement);

    assert_eq!(
        require_soracloud_service_runtime_authority(&ALICE_ID, &victim_name, victim_version, &stx,)?,
        SoracloudServiceRuntimeAuthority::Manager
    );
    assert_eq!(
        require_soracloud_service_runtime_authority(&BOB_ID, &other_name, other_version, &stx,)?,
        SoracloudServiceRuntimeAuthority::AssignedValidator
    );
    let cross_service_error =
        require_soracloud_service_runtime_authority(&BOB_ID, &victim_name, victim_version, &stx)
            .expect_error();
    assert!(matches!(
        cross_service_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("is not assigned to service")
    ));
    let stale_runtime =
        sample_inrou_replica_runtime_state_for(victim_name.clone(), "0.9.0", 1, BOB_ID.clone());
    let stale_placement =
        sample_inrou_service_placement_record_for(victim_name.clone(), "0.9.0", &stale_runtime);
    insert_inrou_service_placement_record(&mut stx, stale_placement);
    let stale_placement_error =
        require_soracloud_service_runtime_authority(&BOB_ID, &victim_name, "0.9.0", &stx)
            .expect_error();
    assert!(matches!(
        stale_placement_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("is not an active deployment revision")
    ));

    let runtime_state = SoraServiceRuntimeStateV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
        service_name: victim_name.clone(),
        active_service_version: victim_version.to_owned(),
        health_status: iroha_data_model::soracloud::SoraServiceHealthStatusV1::Healthy,
        load_factor_bps: 125,
        materialized_bundle_hash: bundle.container.bundle_hash,
        rollout_handle: None,
        pending_mailbox_message_count: 0,
        last_receipt_id: None,
    };
    let runtime_state_error = isi::SetSoracloudRuntimeState {
        state: runtime_state.clone(),
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        runtime_state_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("is not assigned to service")
    ));
    assert!(
        stx.world
            .soracloud_service_runtime
            .get(&victim_name)
            .is_none()
    );

    let deployment_before_usage = stx
        .world
        .soracloud_service_deployments
        .get(&victim_name)
        .cloned()
        .expect_value();
    let lease_error = isi::ReportSoracloudServiceLeaseUsage {
        service_name: victim_name.clone(),
        active_service_version: victim_version.to_owned(),
        accounted_egress_bytes: u64::MAX,
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        lease_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("is not assigned to service")
    ));
    assert_eq!(
        stx.world.soracloud_service_deployments.get(&victim_name),
        Some(&deployment_before_usage)
    );

    let mailbox_message = SoraServiceMailboxMessageV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
        message_id: Hash::new(b"cross-service-mailbox-message"),
        from_service: victim_name.clone(),
        from_handler: "query".parse().expect_value(),
        to_service: victim_name.clone(),
        to_handler: "query".parse().expect_value(),
        payload_bytes: b"payload".to_vec(),
        payload_commitment: Hash::new(b"payload"),
        enqueue_sequence: 1,
        available_after_sequence: 1,
        expires_at_sequence: None,
    };
    let mailbox_error = isi::RecordSoracloudMailboxMessage {
        message: mailbox_message.clone(),
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        mailbox_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("is not assigned to service")
    ));
    assert!(
        stx.world
            .soracloud_mailbox_messages
            .get(&mailbox_message.message_id)
            .is_none()
    );

    let mut undeployed_source_message = mailbox_message.clone();
    undeployed_source_message.message_id = Hash::new(b"undeployed-source-mailbox-message");
    undeployed_source_message.from_service = "undeployed_source".parse().expect_value();
    let undeployed_source_error = isi::RecordSoracloudMailboxMessage {
        message: undeployed_source_message.clone(),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        undeployed_source_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("source service")
    ));
    assert!(
        stx.world
            .soracloud_mailbox_messages
            .get(&undeployed_source_message.message_id)
            .is_none()
    );

    isi::RecordSoracloudMailboxMessage {
        message: mailbox_message.clone(),
    }
    .execute(&ALICE_ID, &mut stx)?;
    let mut colliding_mailbox_message = mailbox_message.clone();
    colliding_mailbox_message.from_service = other_name.clone();
    colliding_mailbox_message.payload_bytes = b"replacement".to_vec();
    colliding_mailbox_message.payload_commitment = Hash::new(b"replacement");
    let mailbox_collision_error = isi::RecordSoracloudMailboxMessage {
        message: colliding_mailbox_message,
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        mailbox_collision_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("has already been recorded")
    ));
    assert_eq!(
        stx.world
            .soracloud_mailbox_messages
            .get(&mailbox_message.message_id),
        Some(&mailbox_message)
    );

    let runtime_receipt = SoraRuntimeReceiptV1 {
        schema_version: iroha_data_model::soracloud::SORA_RUNTIME_RECEIPT_VERSION_V1,
        receipt_id: Hash::new(b"cross-service-runtime-receipt"),
        service_name: victim_name.clone(),
        service_version: victim_version.to_owned(),
        handler_name: "query".parse().expect_value(),
        handler_class: SoraServiceHandlerClassV1::Query,
        request_commitment: Hash::new(b"request"),
        result_commitment: Hash::new(b"result"),
        certified_by: SoraCertifiedResponsePolicyV1::AuditReceipt,
        emitted_sequence: 1,
        placement_id: Some(Hash::new(b"placement")),
        selected_validator_account_id: Some(BOB_ID.clone()),
        selected_peer_id: Some("12D3KooWRuntimeReceiptPeer".to_string()),
        mailbox_message_id: None,
        journal_artifact_hash: None,
        checkpoint_artifact_hash: None,
    };
    let receipt_error = isi::RecordSoracloudRuntimeReceipt {
        receipt: runtime_receipt.clone(),
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        receipt_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("is not assigned to service")
    ));
    assert!(
        stx.world
            .soracloud_runtime_receipts
            .get(&runtime_receipt.receipt_id)
            .is_none()
    );
    isi::RecordSoracloudRuntimeReceipt {
        receipt: runtime_receipt.clone(),
    }
    .execute(&ALICE_ID, &mut stx)?;
    let mut colliding_runtime_receipt = runtime_receipt.clone();
    colliding_runtime_receipt.service_name = other_name;
    colliding_runtime_receipt.service_version = other_version.to_owned();
    colliding_runtime_receipt.result_commitment = Hash::new(b"replacement-result");
    let receipt_collision_error = isi::RecordSoracloudRuntimeReceipt {
        receipt: colliding_runtime_receipt,
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        receipt_collision_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("has already been recorded")
    ));
    assert_eq!(
        stx.world
            .soracloud_runtime_receipts
            .get(&runtime_receipt.receipt_id),
        Some(&runtime_receipt)
    );

    let mut private_bundle =
        sample_uploaded_model_bundle("victim_runtime", ManifestDigest::new([0xD1; 32]));
    private_bundle.runtime_format =
        iroha_data_model::soracloud::SoraUploadedModelRuntimeFormatV1::DeterministicQuantizedCpuV1;
    stx.world.soracloud_uploaded_model_bundles.insert(
        (
            private_bundle.service_name.as_ref().to_owned(),
            private_bundle.model_id.clone(),
            private_bundle.weight_version.clone(),
        ),
        private_bundle.clone(),
    );
    let private_artifact = |role: &str, byte: u8| SoraPrivateModelArtifactRefV1 {
        schema_version: iroha_data_model::soracloud::SORA_PRIVATE_MODEL_ARTIFACT_REF_VERSION_V1,
        sorafs_manifest_digest: ManifestDigest::new([byte; 32]),
        artifact_hash: Hash::new([byte; 32]),
        ciphertext_bytes: 64,
        artifact_role: role.to_string(),
    };
    let private_receipt = SoraPrivateUploadedModelExecutionReceiptV1 {
        schema_version:
            iroha_data_model::soracloud::SORA_PRIVATE_UPLOADED_MODEL_EXECUTION_RECEIPT_VERSION_V1,
        receipt_id: Hash::new(b"validator-private-runtime-receipt"),
        service_name: private_bundle.service_name.clone(),
        model_id: private_bundle.model_id.clone(),
        weight_version: private_bundle.weight_version.clone(),
        runtime_version: crate::soracloud_runtime::SORACLOUD_PRIVATE_MODEL_RUNTIME_VERSION_V1
            .to_string(),
        model_manifest_digest: private_bundle.sorafs_manifest_digest,
        model_bundle_root: private_bundle.bundle_root,
        policy_id: private_bundle.decryption_policy_ref.clone(),
        input_artifact: private_artifact("input", 0xD2),
        output_artifact: private_artifact("output", 0xD3),
        input_commitment: Hash::new(b"input-commitment"),
        output_commitment: Hash::new(b"output-commitment"),
        request_commitment: Hash::new(b"private-request-commitment"),
        result_commitment: Hash::new(b"private-result-commitment"),
        emitted_sequence: 1,
    };
    let private_receipt_error = isi::RecordSoracloudPrivateUploadedModelExecutionReceipt {
        receipt: private_receipt.clone(),
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        private_receipt_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.as_ref() == "not permitted: CanManageSoracloud"
    ));
    assert!(
        stx.world
            .soracloud_private_uploaded_model_execution_receipts
            .get(&private_receipt.receipt_id)
            .is_none()
    );
    isi::RecordSoracloudPrivateUploadedModelExecutionReceipt {
        receipt: private_receipt.clone(),
    }
    .execute(&ALICE_ID, &mut stx)?;
    assert_eq!(
        stx.world
            .soracloud_private_uploaded_model_execution_receipts
            .get(&private_receipt.receipt_id),
        Some(&private_receipt)
    );
    let mut colliding_private_receipt = private_receipt.clone();
    colliding_private_receipt.result_commitment =
        Hash::new(b"replacement-private-result-commitment");
    let private_collision_error = isi::RecordSoracloudPrivateUploadedModelExecutionReceipt {
        receipt: colliding_private_receipt,
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        private_collision_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("has already been recorded")
    ));
    assert_eq!(
        stx.world
            .soracloud_private_uploaded_model_execution_receipts
            .get(&private_receipt.receipt_id),
        Some(&private_receipt)
    );

    let bob_victim_runtime = sample_inrou_replica_runtime_state_for(
        victim_name.clone(),
        victim_version,
        1,
        BOB_ID.clone(),
    );
    let bob_victim_placement = sample_inrou_service_placement_record_for(
        victim_name.clone(),
        victim_version,
        &bob_victim_runtime,
    );
    insert_inrou_service_placement_record(&mut stx, bob_victim_placement);
    assert_eq!(
        require_soracloud_service_runtime_authority(&BOB_ID, &victim_name, victim_version, &stx,)?,
        SoracloudServiceRuntimeAuthority::AssignedValidator
    );

    let mut falsely_attributed_receipt = runtime_receipt;
    falsely_attributed_receipt.receipt_id = Hash::new(b"falsely-attributed-runtime-receipt");
    falsely_attributed_receipt.selected_validator_account_id = Some(ALICE_ID.clone());
    let attribution_error = isi::RecordSoracloudRuntimeReceipt {
        receipt: falsely_attributed_receipt.clone(),
    }
    .execute(&BOB_ID, &mut stx)
    .expect_error();
    assert!(matches!(
        attribution_error,
        InstructionExecutionError::InvariantViolation(message)
            if message.contains("must identify submitting validator")
    ));
    assert!(
        stx.world
            .soracloud_runtime_receipts
            .get(&falsely_attributed_receipt.receipt_id)
            .is_none()
    );

    isi::SetSoracloudRuntimeState {
        state: runtime_state.clone(),
    }
    .execute(&BOB_ID, &mut stx)?;
    assert_eq!(
        stx.world.soracloud_service_runtime.get(&victim_name),
        Some(&runtime_state)
    );
    Ok(())
}

fn bundle_provenance(bundle: &SoraDeploymentBundleV1) -> ManifestProvenance {
    let payload = iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
        bundle,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn deploy_service_bundle(
    state_transaction: &mut StateTransaction<'_, '_>,
    bundle: &SoraDeploymentBundleV1,
) -> Result<(), InstructionExecutionError> {
    isi::DeploySoracloudService {
        bundle: bundle.clone(),
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        provenance: bundle_provenance(bundle),
    }
    .execute(&ALICE_ID, state_transaction)
}

fn rollback_provenance(
    service_name: &iroha_data_model::name::Name,
    target_version: Option<&str>,
) -> ManifestProvenance {
    let payload =
        encode_rollback_provenance_payload(service_name.as_ref(), target_version).expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn rollout_provenance(
    service_name: &iroha_data_model::name::Name,
    rollout_handle: &str,
    healthy: bool,
    promote_to_percent: Option<u8>,
    governance_tx_hash: Hash,
) -> ManifestProvenance {
    let payload = encode_rollout_provenance_payload(
        service_name.as_ref(),
        rollout_handle,
        healthy,
        promote_to_percent,
        governance_tx_hash,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn service_config_delete_manifest_provenance(
    service_name: &iroha_data_model::name::Name,
    config_name: &str,
) -> ManifestProvenance {
    let payload =
        encode_delete_service_config_provenance_payload(service_name.as_ref(), config_name)
            .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn sample_bundle_with_state_binding(
    service_name: &str,
    service_version: &str,
    canary_percent: u8,
    binding_name: &str,
    key_prefix: &str,
    encryption: SoraStateEncryptionV1,
    mutability: SoraStateMutabilityV1,
    max_item_bytes: u64,
    max_total_bytes: u64,
) -> SoraDeploymentBundleV1 {
    let mut bundle = sample_bundle(service_name, service_version, canary_percent);
    bundle.container.capabilities.allow_state_writes = true;
    bundle.service.state_bindings = vec![SoraStateBindingV1 {
        schema_version: iroha_data_model::soracloud::SORA_STATE_BINDING_VERSION_V1,
        binding_name: binding_name.parse().expect_value(),
        key_prefix: key_prefix.to_string(),
        scope: SoraStateScopeV1::ServiceState,
        encryption,
        mutability,
        max_item_bytes: NonZeroU64::new(max_item_bytes).expect_value(),
        max_total_bytes: NonZeroU64::new(max_total_bytes).expect_value(),
    }];
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    bundle
}

fn sample_fhe_state_bundle() -> SoraDeploymentBundleV1 {
    sample_bundle_with_state_binding(
        "portal",
        "1.0.0",
        0,
        "vault",
        "/state/private",
        SoraStateEncryptionV1::FheCiphertext,
        SoraStateMutabilityV1::ReadWrite,
        131_072,
        262_144,
    )
}

fn portal_vault_names() -> (Name, Name) {
    (
        "portal".parse().expect_value(),
        "vault".parse().expect_value(),
    )
}

fn sample_fhe_state_entry(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    payload: Vec<u8>,
    residual_multiple_bound: u128,
    governance_tx_hash: Hash,
) -> SoraServiceStateEntryV1 {
    SoraServiceStateEntryV1 {
        schema_version: SORA_SERVICE_STATE_ENTRY_VERSION_V1,
        service_name: service_name.clone(),
        service_version: "1.0.0".to_owned(),
        binding_name: binding_name.clone(),
        state_key: state_key.to_owned(),
        encryption: SoraStateEncryptionV1::FheCiphertext,
        payload_bytes: NonZeroU64::new(u64::try_from(payload.len()).expect_value()).expect_value(),
        payload_commitment: Hash::new(&payload),
        payload,
        fhe_public_key_digest: Some(sample_bfv_public_key_digest()),
        fhe_residual_multiple_bound: Some(residual_multiple_bound),
        fhe_bound_mode: Some(BfvCiphertextBoundModeV1::ExactResidualMultiple),
        last_update_sequence: 1,
        governance_tx_hash,
        source_action: SoraServiceLifecycleActionV1::StateMutation,
    }
}

fn state_mutation_provenance(
    service_name: &iroha_data_model::name::Name,
    binding_name: &iroha_data_model::name::Name,
    state_key: &str,
    operation: SoraStateMutationOperationV1,
    value_size_bytes: Option<u64>,
    payload_commitment: Option<Hash>,
    encryption: SoraStateEncryptionV1,
    governance_tx_hash: Hash,
    fhe_input_admission_proof: Option<SoracloudFheInputAdmissionProofV1>,
) -> ManifestProvenance {
    let operation_label = match operation {
        SoraStateMutationOperationV1::Upsert => "upsert",
        SoraStateMutationOperationV1::Delete => "delete",
    };
    let payload = encode_state_mutation_provenance_payload(
        service_name.as_ref(),
        binding_name.as_ref(),
        state_key,
        operation_label,
        value_size_bytes,
        payload_commitment,
        encryption,
        governance_tx_hash,
        fhe_input_admission_proof,
    )
    .expect_value();
    ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    }
}

fn state_upsert_instruction(
    service_name: &Name,
    binding_name: &Name,
    state_key: &str,
    value_payload: Vec<u8>,
    encryption: SoraStateEncryptionV1,
    governance_tx_hash: Hash,
    fhe_input_admission_proof: Option<SoracloudFheInputAdmissionProofV1>,
) -> iroha_data_model::isi::InstructionBox {
    let value_size_bytes = u64::try_from(value_payload.len()).expect_value();
    let provenance = state_mutation_provenance(
        service_name,
        binding_name,
        state_key,
        SoraStateMutationOperationV1::Upsert,
        Some(value_size_bytes),
        Some(Hash::new(&value_payload)),
        encryption,
        governance_tx_hash,
        fhe_input_admission_proof.clone(),
    );
    iroha_data_model::isi::InstructionBox::from(isi::MutateSoracloudState {
        service_name: service_name.clone(),
        binding_name: binding_name.clone(),
        state_key: state_key.to_owned(),
        operation: SoraStateMutationOperationV1::Upsert,
        value_size_bytes: Some(value_size_bytes),
        value_payload: Some(value_payload),
        encryption,
        governance_tx_hash,
        fhe_input_admission_proof,
        provenance,
    })
}

fn sample_fhe_param_set() -> FheParamSetV1 {
    let registered_params = ram_lfe_bfv_parameters_v1();
    let parameter_digest = registered_bfv_parameter_digest(&registered_params).expect_value();
    let rns_modulus_chain_digest =
        registered_bfv_rns_modulus_chain_digest(&registered_params).expect_value();
    let key_switch_decomposition_chain_digest =
        registered_bfv_key_switch_decomposition_chain_digest(&registered_params).expect_value();
    FheParamSetV1 {
        schema_version: iroha_data_model::soracloud::FHE_PARAM_SET_VERSION_V1,
        param_set: "bfv-default".parse().expect_value(),
        version: NonZeroU32::new(1).expect_value(),
        backend: "fhe/bfv-rns/v1".to_string(),
        scheme: FheSchemeV1::Bfv,
        ciphertext_modulus_bits: vec![
            NonZeroU16::new(53).expect_value(),
            NonZeroU16::new(52).expect_value(),
        ],
        plaintext_modulus_bits: NonZeroU16::new(9).expect_value(),
        polynomial_modulus_degree: NonZeroU32::new(u32::from(registered_params.polynomial_degree))
            .expect_value(),
        slot_count: NonZeroU32::new(u32::from(registered_params.polynomial_degree)).expect_value(),
        security_level_bits: NonZeroU16::new(128).expect_value(),
        max_multiplicative_depth: NonZeroU16::new(1).expect_value(),
        lifecycle: FheParamLifecycleV1::Active,
        activation_height: Some(1),
        deprecation_height: None,
        withdraw_height: None,
        parameter_digest,
        rns_modulus_chain_digest,
        key_switch_decomposition_chain_digest,
    }
}

fn sample_bfv_evaluation_key_bundle() -> BfvEvaluationKeyBundle {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-test-keygen").expect_value();
    let packed_half_rotation = u32::from(params.polynomial_degree) / 2;
    let packed_half_rotation_power =
        packed_left_rotation_galois_automorphism_power(&params, packed_half_rotation)
            .expect_value();
    BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![
            rotation_key_from_seed(&params, &public_key, 1, b"soracloud-fhe-rotation-key")
                .expect_value(),
        ],
        galois_keys: vec![
            galois_key_from_seed(&params, &secret_key, 3, b"soracloud-fhe-galois-key")
                .expect_value(),
            galois_key_from_seed(
                &params,
                &secret_key,
                packed_half_rotation_power,
                b"soracloud-fhe-packed-rotate-galois-key",
            )
            .expect_value(),
        ],
        bootstrap_key: Some(
            bootstrap_key_with_max_refresh_rounds_from_seed(
                &params,
                &public_key,
                "bootstrap-test-key",
                2,
                b"soracloud-fhe-bootstrap-key",
            )
            .expect_value(),
        ),
    }
}

fn install_full_bootstrap_material(
    evaluation_keys: &mut BfvEvaluationKeyBundle,
    params: &BfvParameters,
    public_key: &BfvPublicKey,
    material: BfvFullBootstrapCircuitMaterialV1,
) {
    let key_id = evaluation_keys
        .bootstrap_key
        .as_ref()
        .expect_value()
        .key_id
        .clone();
    evaluation_keys.bootstrap_key = Some(
        full_bootstrap_key_from_material_v1(params, public_key, key_id, material).expect_value(),
    );
}

fn sample_full_bootstrap_material(params: &BfvParameters) -> BfvFullBootstrapCircuitMaterialV1 {
    sample_full_bootstrap_material_and_artifacts(params).0
}

fn sample_full_bootstrap_linear_transform_artifact_payload(
    params: &BfvParameters,
    role: BfvFullBootstrapCircuitArtifactRoleV1,
) -> Vec<u8> {
    let transform = BfvFullBootstrapLinearTransformV1 {
        input_slot_count: params.polynomial_degree,
        output_slot_count: params.polynomial_degree,
        diagonals: vec![BfvFullBootstrapLinearTransformDiagonalV1 {
            rotation_steps: 0,
            plaintext: encode_packed_plaintext_slots(
                params,
                &vec![1; usize::from(params.polynomial_degree)],
            )
            .expect_value(),
        }],
    };
    encode_bfv_full_bootstrap_linear_transform_artifact_v1(params, 1, role, &transform)
        .expect_value()
}

fn sample_full_bootstrap_accumulator_artifact_payload(params: &BfvParameters) -> Vec<u8> {
    let accumulator = BfvFullBootstrapAccumulatorV1 {
        slot_count: params.polynomial_degree,
        test_vector: encode_packed_plaintext_slots(
            params,
            &vec![1; usize::from(params.polynomial_degree)],
        )
        .expect_value(),
    };
    encode_bfv_full_bootstrap_accumulator_artifact_v1(params, 1, &accumulator).expect_value()
}

fn sample_full_bootstrap_sample_extraction_switch_key_artifact_payload(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> Vec<u8> {
    let sample_extraction = BfvFullBootstrapSampleExtractionV1 {
        source_slot_count: params.polynomial_degree,
        source_ciphertext_component_count: 2,
        extracted_coefficient_index: 0,
        output_ciphertext_component_count: 2,
    };
    let switch_key = bfv_full_bootstrap_sample_extraction_switch_key_from_seed_v1(
        params,
        secret_key,
        sample_extraction,
        b"soracloud-full-bootstrap-sample-switch-artifact",
    )
    .expect_value();
    encode_bfv_full_bootstrap_sample_extraction_switch_key_artifact_v1(params, 1, &switch_key)
        .expect_value()
}

fn sample_full_bootstrap_bounded_noise_sample_extraction_switch_key_artifact_payload(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> Vec<u8> {
    let sample_extraction = BfvFullBootstrapSampleExtractionV1 {
        source_slot_count: params.polynomial_degree,
        source_ciphertext_component_count: 2,
        extracted_coefficient_index: 0,
        output_ciphertext_component_count: 2,
    };
    let switch_key = bfv_full_bootstrap_sample_extraction_bounded_noise_switch_key_from_seed_v1(
        params,
        secret_key,
        sample_extraction,
        b"soracloud-full-bootstrap-bounded-sample-switch-artifact",
    )
    .expect_value();
    encode_bfv_full_bootstrap_sample_extraction_switch_key_artifact_v1(params, 1, &switch_key)
        .expect_value()
}

fn sample_full_bootstrap_blind_rotation_artifact_payload(
    params: &BfvParameters,
    accumulator_digest: Hash,
) -> Vec<u8> {
    let blind_rotation_key = bfv_full_bootstrap_blind_rotation_key_for_packed_left_rotation_v1(
        params,
        accumulator_digest,
        1,
    )
    .expect_value();
    encode_bfv_full_bootstrap_blind_rotation_artifact_v1(params, 1, &blind_rotation_key)
        .expect_value()
}

fn sample_full_bootstrap_proof_public_input_schema_artifact_payload(
    params: &BfvParameters,
) -> Vec<u8> {
    encode_bfv_full_bootstrap_proof_public_input_schema_artifact_v1(
        params,
        1,
        &bfv_full_bootstrap_proof_public_input_schema_v1(),
    )
    .expect_value()
}

fn sample_full_bootstrap_proof_key_artifact_payloads(
    params: &BfvParameters,
    public_input_schema_digest: Hash,
    evaluator_artifact_set_digest: Hash,
    prover_key_material: &[u8],
    verifier_key_material: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let (prover_key, verifier_key) = bfv_full_bootstrap_proof_key_pair_from_key_material_v1(
        params,
        1,
        public_input_schema_digest,
        evaluator_artifact_set_digest,
        prover_key_material,
        verifier_key_material,
    )
    .expect_value();
    let prover_key = encode_bfv_full_bootstrap_proof_key_artifact_v1(
        params,
        1,
        BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
        &prover_key,
    )
    .expect_value();
    let verifier_key = encode_bfv_full_bootstrap_proof_key_artifact_v1(
        params,
        1,
        BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
        &verifier_key,
    )
    .expect_value();
    (prover_key, verifier_key)
}

fn sample_full_bootstrap_circuit_artifacts(
    params: &BfvParameters,
) -> BfvFullBootstrapCircuitArtifactBundleV1 {
    let (secret_key, _public_key, _relinearization_key) =
        keygen_from_seed(params, b"soracloud-fhe-test-keygen").expect_value();
    sample_full_bootstrap_circuit_artifacts_for_secret(params, &secret_key)
}

fn sample_full_bootstrap_circuit_artifacts_for_secret(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> BfvFullBootstrapCircuitArtifactBundleV1 {
    #[cfg(feature = "zk-stark")]
    {
        let verifier_key = sample_fhe_full_bootstrap_execution_vk_box();
        let prover_key_material =
            encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value();
        let verifier_key_material =
            sample_full_bootstrap_native_verifier_material_for_core_vk(&verifier_key);
        sample_full_bootstrap_circuit_artifacts_for_secret_and_proof_keys(
            params,
            secret_key,
            &prover_key_material,
            &verifier_key_material,
        )
    }
    #[cfg(not(feature = "zk-stark"))]
    {
        let prover_key_material =
            encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value();
        let verifier_key_material =
            iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value();
        sample_full_bootstrap_circuit_artifacts_for_secret_and_proof_keys(
            params,
            secret_key,
            &prover_key_material,
            &verifier_key_material,
        )
    }
}

fn sample_full_bootstrap_circuit_artifacts_for_secret_and_proof_keys(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
    prover_key_material: &[u8],
    verifier_key_material: &[u8],
) -> BfvFullBootstrapCircuitArtifactBundleV1 {
    let accumulator = sample_full_bootstrap_accumulator_artifact_payload(params);
    let accumulator_digest = Hash::new(&accumulator);
    let proof_public_input_schema =
        sample_full_bootstrap_proof_public_input_schema_artifact_payload(params);
    let proof_public_input_schema_digest = Hash::new(&proof_public_input_schema);
    let arithmetic_air_constraint_system =
        encode_bfv_full_bootstrap_arithmetic_air_constraint_system_artifact_v1(
            params,
            1,
            &bfv_full_bootstrap_arithmetic_air_constraint_system_material_v1(),
        )
        .expect_value();
    let coefficient_to_slot_key = sample_full_bootstrap_linear_transform_artifact_payload(
        params,
        BfvFullBootstrapCircuitArtifactRoleV1::CoefficientToSlotKey,
    );
    let slot_to_coefficient_key = sample_full_bootstrap_linear_transform_artifact_payload(
        params,
        BfvFullBootstrapCircuitArtifactRoleV1::SlotToCoefficientKey,
    );
    let blind_rotation_key =
        sample_full_bootstrap_blind_rotation_artifact_payload(params, accumulator_digest);
    let sample_extraction_key =
        sample_full_bootstrap_sample_extraction_switch_key_artifact_payload(params, secret_key);
    let evaluator_artifact_set_digest = bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
        params,
        1,
        &coefficient_to_slot_key,
        &slot_to_coefficient_key,
        &blind_rotation_key,
        &sample_extraction_key,
        &accumulator,
        &proof_public_input_schema,
        &arithmetic_air_constraint_system,
    )
    .expect_value();
    let (prover_key, verifier_key) = sample_full_bootstrap_proof_key_artifact_payloads(
        params,
        proof_public_input_schema_digest,
        evaluator_artifact_set_digest,
        prover_key_material,
        verifier_key_material,
    );
    BfvFullBootstrapCircuitArtifactBundleV1 {
        coefficient_to_slot_key,
        slot_to_coefficient_key,
        blind_rotation_key,
        sample_extraction_key,
        accumulator,
        proof_public_input_schema,
        arithmetic_air_constraint_system,
        prover_key,
        verifier_key,
    }
}

fn sample_full_bootstrap_bounded_noise_circuit_artifacts_for_secret(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> BfvFullBootstrapCircuitArtifactBundleV1 {
    let mut artifacts = sample_full_bootstrap_circuit_artifacts_for_secret(params, secret_key);
    artifacts.sample_extraction_key =
        sample_full_bootstrap_bounded_noise_sample_extraction_switch_key_artifact_payload(
            params, secret_key,
        );
    #[cfg(feature = "zk-stark")]
    let (prover_key_material, verifier_key_material) = {
        let verifier_key = sample_fhe_full_bootstrap_execution_vk_box();
        let prover_key_material =
            encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value();
        let verifier_key_material =
            sample_full_bootstrap_native_verifier_material_for_core_vk(&verifier_key);
        (prover_key_material, verifier_key_material)
    };
    #[cfg(not(feature = "zk-stark"))]
    let (prover_key_material, verifier_key_material) = {
        let prover_key_material =
            encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value();
        let verifier_key_material =
            iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_v1(
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            )
            .expect_value();
        (prover_key_material, verifier_key_material)
    };
    let proof_public_input_schema_digest = Hash::new(&artifacts.proof_public_input_schema);
    let evaluator_artifact_set_digest = bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
        params,
        1,
        &artifacts.coefficient_to_slot_key,
        &artifacts.slot_to_coefficient_key,
        &artifacts.blind_rotation_key,
        &artifacts.sample_extraction_key,
        &artifacts.accumulator,
        &artifacts.proof_public_input_schema,
        &artifacts.arithmetic_air_constraint_system,
    )
    .expect_value();
    let (prover_key, verifier_key) = sample_full_bootstrap_proof_key_artifact_payloads(
        params,
        proof_public_input_schema_digest,
        evaluator_artifact_set_digest,
        &prover_key_material,
        &verifier_key_material,
    );
    artifacts.prover_key = prover_key;
    artifacts.verifier_key = verifier_key;
    artifacts
}

fn sample_full_bootstrap_material_and_artifacts(
    params: &BfvParameters,
) -> (
    BfvFullBootstrapCircuitMaterialV1,
    BfvFullBootstrapCircuitArtifactBundleV1,
) {
    let artifacts = sample_full_bootstrap_circuit_artifacts(params);
    let material = sample_full_bootstrap_material_for_artifacts(params, &artifacts);
    (material, artifacts)
}

fn sample_full_bootstrap_material_for_artifacts(
    params: &BfvParameters,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> BfvFullBootstrapCircuitMaterialV1 {
    let max_bootstrap_depth = 1;
    let prover_key_material_commitment =
        bfv_full_bootstrap_proof_key_material_commitment_from_artifact_v1(
            params,
            max_bootstrap_depth,
            BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
            &artifacts.prover_key,
        )
        .expect_value();
    let verifier_key_material_commitment =
        bfv_full_bootstrap_proof_key_material_commitment_from_artifact_v1(
            params,
            max_bootstrap_depth,
            BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            &artifacts.verifier_key,
        )
        .expect_value();
    let proof_key_pair_commitment = bfv_full_bootstrap_proof_key_pair_commitment_from_artifacts_v1(
        params,
        max_bootstrap_depth,
        &artifacts.prover_key,
        &artifacts.verifier_key,
    )
    .expect_value();
    BfvFullBootstrapCircuitMaterialV1 {
        circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_string(),
        parameter_digest: registered_bfv_parameter_digest(params).expect_value(),
        rns_modulus_chain_digest: registered_bfv_rns_modulus_chain_digest(params).expect_value(),
        key_switch_decomposition_chain_digest:
            registered_bfv_key_switch_decomposition_chain_digest(params).expect_value(),
        centered_scale_round_source_chain_digest:
            registered_bfv_centered_scale_round_source_chain_digest(params).expect_value(),
        coefficient_to_slot_key_digest: Hash::new(&artifacts.coefficient_to_slot_key),
        slot_to_coefficient_key_digest: Hash::new(&artifacts.slot_to_coefficient_key),
        blind_rotation_key_digest: Hash::new(&artifacts.blind_rotation_key),
        sample_extraction_key_digest: Hash::new(&artifacts.sample_extraction_key),
        accumulator_digest: Hash::new(&artifacts.accumulator),
        proof_public_input_schema_digest: Hash::new(&artifacts.proof_public_input_schema),
        arithmetic_air_constraint_system_artifact_digest: Hash::new(
            &artifacts.arithmetic_air_constraint_system,
        ),
        proof_key_pair_commitment,
        prover_key_digest: Hash::new(&artifacts.prover_key),
        prover_key_material_commitment,
        verifier_key_digest: Hash::new(&artifacts.verifier_key),
        verifier_key_material_commitment,
        max_bootstrap_depth,
    }
}

fn full_bootstrap_proof_key_artifact_with_stale_material_commitment(
    params: &BfvParameters,
    role: BfvFullBootstrapCircuitArtifactRoleV1,
    artifact: &[u8],
    stale_commitment_domain: &[u8],
) -> (Vec<u8>, Hash) {
    let artifact_payload = norito::decode_from_bytes::<
        iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1,
    >(artifact)
    .expect_value();
    let mut key =
        norito::decode_from_bytes::<BfvFullBootstrapProofKeyV1>(&artifact_payload.payload)
            .expect_value();
    let proof_key_pair_commitment = key.proof_key_pair_commitment;
    key.key_material_commitment = Hash::new(stale_commitment_domain);
    (
        encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            params,
            1,
            role,
            &norito::to_bytes(&key).expect_value(),
        )
        .expect_value(),
        proof_key_pair_commitment,
    )
}

fn add_full_bootstrap_blind_rotation_galois_keys(
    evaluation_keys: &mut BfvEvaluationKeyBundle,
    params: &BfvParameters,
    material: &BfvFullBootstrapCircuitMaterialV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) {
    let (secret_key, _public_key, _relinearization_key) =
        keygen_from_seed(params, b"soracloud-fhe-test-keygen").expect_value();
    prune_sample_packed_half_rotation_galois_key(evaluation_keys, params);
    let blind_rotation = decode_bfv_full_bootstrap_blind_rotation_artifact_v1(
        params,
        material,
        &artifacts.blind_rotation_key,
    )
    .expect_value();
    for step in blind_rotation.steps {
        if evaluation_keys
            .galois_keys
            .iter()
            .any(|key| key.automorphism_power == step.automorphism_power)
        {
            continue;
        }
        let seed = format!(
            "soracloud-full-bootstrap-blind-rotation-galois-key-{}",
            step.automorphism_power
        );
        evaluation_keys.galois_keys.push(
            galois_key_from_seed(
                params,
                &secret_key,
                step.automorphism_power,
                seed.as_bytes(),
            )
            .expect_value(),
        );
    }
}

fn add_full_bootstrap_blind_rotation_bounded_galois_keys(
    evaluation_keys: &mut BfvEvaluationKeyBundle,
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
    material: &BfvFullBootstrapCircuitMaterialV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) {
    prune_sample_packed_half_rotation_galois_key(evaluation_keys, params);
    let blind_rotation = decode_bfv_full_bootstrap_blind_rotation_artifact_v1(
        params,
        material,
        &artifacts.blind_rotation_key,
    )
    .expect_value();
    for step in blind_rotation.steps {
        if evaluation_keys
            .galois_keys
            .iter()
            .any(|key| key.automorphism_power == step.automorphism_power)
        {
            continue;
        }
        let seed = format!(
            "soracloud-bounded-full-bootstrap-blind-rotation-galois-key-{}",
            step.automorphism_power
        );
        evaluation_keys.galois_keys.push(
            galois_key_bounded_noise_from_seed(
                params,
                secret_key,
                step.automorphism_power,
                seed.as_bytes(),
            )
            .expect_value(),
        );
    }
}

fn prune_sample_packed_half_rotation_galois_key(
    evaluation_keys: &mut BfvEvaluationKeyBundle,
    params: &BfvParameters,
) {
    let packed_half_rotation = u32::from(params.polynomial_degree) / 2;
    let packed_half_rotation_power =
        packed_left_rotation_galois_automorphism_power(params, packed_half_rotation).expect_value();
    evaluation_keys
        .galois_keys
        .retain(|key| key.automorphism_power != packed_half_rotation_power);
}

fn sample_bfv_evaluation_key_digest() -> Hash {
    let params = ram_lfe_bfv_parameters_v1();
    sample_bfv_evaluation_key_bundle()
        .digest(&params)
        .expect_value()
}

fn sample_bfv_refresh_transcript() -> BfvEvaluationKeyRefreshTranscriptV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, _relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-test-keygen").expect_value();
    BfvEvaluationKeyRefreshTranscriptV1 {
        public_key,
        rotation_transcripts: vec![BfvRotationRefreshTranscriptV1 {
            rotation_steps: 1,
            seed: b"soracloud-fhe-rotation-key".to_vec(),
        }],
        bootstrap_transcript: Some(BfvBootstrapRefreshTranscriptV1 {
            key_id: "bootstrap-test-key".to_string(),
            max_refresh_rounds: 2,
            seed: b"soracloud-fhe-bootstrap-key".to_vec(),
        }),
    }
}

fn sample_full_bootstrap_bfv_refresh_transcript() -> BfvEvaluationKeyRefreshTranscriptV1 {
    let mut transcript = sample_bfv_refresh_transcript();
    transcript.bootstrap_transcript = None;
    transcript
}

fn sample_bfv_refresh_transcript_digest() -> Hash {
    let params = ram_lfe_bfv_parameters_v1();
    sample_bfv_refresh_transcript()
        .digest_for_evaluation_keys(&params, &sample_bfv_evaluation_key_bundle())
        .expect_value()
}

fn sample_bfv_bootstrap_key_proof_statement_digest() -> Hash {
    let params = ram_lfe_bfv_parameters_v1();
    sample_bfv_refresh_transcript()
        .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
            &params,
            &sample_bfv_evaluation_key_bundle(),
            BfvRefreshTranscriptModeV1::ExactLift,
        )
        .expect_value()
        .expect_value()
}

fn sample_bfv_public_key_proof_statement_digest() -> Hash {
    let params = ram_lfe_bfv_parameters_v1();
    sample_bfv_refresh_transcript()
        .public_key_proof_statement_digest(&params)
        .expect_value()
}

fn sample_bfv_public_key() -> BfvPublicKey {
    sample_bfv_refresh_transcript().public_key
}

fn sample_bfv_public_key_digest() -> Hash {
    let params = ram_lfe_bfv_parameters_v1();
    bfv_public_key_digest(&params, &sample_bfv_public_key()).expect_value()
}

fn public_key_proof_statement_digest_for(
    params: &BfvParameters,
    policy: &FheExecutionPolicyV1,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
) -> Hash {
    transcript
        .public_key_proof_statement_digest_with_mode(params, policy.refresh_transcript_mode)
        .expect_value()
}

fn sample_bounded_noise_bfv_refresh_material() -> (
    BfvParameters,
    BfvEvaluationKeyBundle,
    BfvEvaluationKeyRefreshTranscriptV1,
    Hash,
) {
    let params = BfvParameters {
        polynomial_degree: 8,
        ciphertext_modulus: 4_294_967_296,
        plaintext_modulus: 256,
        decomposition_base_log: 12,
    };
    let (_secret_key, public_key, relinearization_key) =
        keygen_bounded_noise_with_relinearization_from_seed(
            &params,
            b"soracloud-core-bounded-refresh-keygen",
        )
        .expect_value();
    let rotation_seed = b"soracloud-core-bounded-refresh-rotation";
    let rotation_key =
        rotation_key_bounded_noise_from_seed(&params, &public_key, 1, rotation_seed).expect_value();
    let bootstrap_seed = b"soracloud-core-bounded-refresh-bootstrap";
    let bootstrap_key = bootstrap_key_bounded_noise_with_max_refresh_rounds_from_seed(
        &params,
        &public_key,
        "soracloud-core-bounded-bootstrap",
        2,
        bootstrap_seed,
    )
    .expect_value();
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![rotation_key],
        galois_keys: Vec::new(),
        bootstrap_key: Some(bootstrap_key),
    };
    let transcript = BfvEvaluationKeyRefreshTranscriptV1 {
        public_key,
        rotation_transcripts: vec![BfvRotationRefreshTranscriptV1 {
            rotation_steps: 1,
            seed: rotation_seed.to_vec(),
        }],
        bootstrap_transcript: Some(BfvBootstrapRefreshTranscriptV1 {
            key_id: "soracloud-core-bounded-bootstrap".to_string(),
            max_refresh_rounds: 2,
            seed: bootstrap_seed.to_vec(),
        }),
    };
    let digest = transcript
        .digest_for_evaluation_keys_with_mode(
            &params,
            &evaluation_keys,
            BfvRefreshTranscriptModeV1::BoundedNoise,
        )
        .expect_value();
    (params, evaluation_keys, transcript, digest)
}

fn sample_registered_bounded_noise_bfv_material() -> (
    BfvSecretKey,
    BfvPublicKey,
    BfvEvaluationKeyBundle,
    BfvEvaluationKeyRefreshTranscriptV1,
    Hash,
) {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_bounded_noise_with_relinearization_from_seed(
            &params,
            b"soracloud-core-registered-bounded-keygen",
        )
        .expect_value();
    let bootstrap_seed = b"soracloud-core-registered-bounded-bootstrap";
    let bootstrap_key = bootstrap_key_bounded_noise_with_max_refresh_rounds_from_seed(
        &params,
        &public_key,
        "soracloud-core-registered-bounded-bootstrap",
        2,
        bootstrap_seed,
    )
    .expect_value();
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: Vec::new(),
        bootstrap_key: Some(bootstrap_key),
    };
    let transcript = BfvEvaluationKeyRefreshTranscriptV1 {
        public_key: public_key.clone(),
        rotation_transcripts: Vec::new(),
        bootstrap_transcript: Some(BfvBootstrapRefreshTranscriptV1 {
            key_id: "soracloud-core-registered-bounded-bootstrap".to_string(),
            max_refresh_rounds: 2,
            seed: bootstrap_seed.to_vec(),
        }),
    };
    let digest = transcript
        .digest_for_evaluation_keys_with_mode(
            &params,
            &evaluation_keys,
            BfvRefreshTranscriptModeV1::BoundedNoise,
        )
        .expect_value();
    (secret_key, public_key, evaluation_keys, transcript, digest)
}

fn sample_bounded_noise_fhe_payload(
    public_key: &BfvPublicKey,
    slot_values: &[u64],
    seed_prefix: &str,
) -> Vec<u8> {
    let params = ram_lfe_bfv_parameters_v1();
    let slots = slot_values
        .iter()
        .enumerate()
        .map(|(index, &value)| {
            encrypt_bounded_noise_from_seed(
                &params,
                public_key,
                &[value],
                format!("{seed_prefix}-{index}").as_bytes(),
            )
            .expect_value()
        })
        .collect::<Vec<_>>();
    norito::encode_canonical(&BfvIdentifierCiphertext { slots }).expect_value()
}

fn sample_fhe_payload(input: &[u8], seed: &[u8]) -> Vec<u8> {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, _relinearization_key) =
        keygen_from_seed(&params, b"soracloud-fhe-test-keygen").expect_value();
    let public_parameters = BfvIdentifierPublicParameters {
        parameters: params,
        public_key,
        max_input_bytes: 8,
    };
    let ciphertext = encrypt_identifier_from_seed(&public_parameters, input, seed).expect_value();
    norito::encode_canonical(&ciphertext).expect_value()
}

fn sample_fhe_envelope(input: &[u8], seed: &[u8]) -> BfvIdentifierCiphertext {
    decode_soracloud_fhe_envelope(&sample_fhe_payload(input, seed)).expect_value()
}

fn sample_oversized_fhe_payload(input: &[u8], seed: &[u8]) -> Vec<u8> {
    let mut envelope = sample_fhe_envelope(input, seed);
    let slot = envelope.slots.first().cloned().expect_value();
    envelope
        .slots
        .resize(RAM_LFE_BFV_IDENTIFIER_SLOT_COUNT + 1, slot);
    norito::encode_canonical(&envelope).expect_value()
}

fn structurally_truncated_fhe_payload() -> Vec<u8> {
    let mut payload = sample_fhe_payload(b"truncated", b"soracloud-truncated-fhe-payload");
    payload.pop().expect("canonical FHE fixture is non-empty");
    payload
}

const FHE_INPUT_ADMISSION_BACKEND: &str = "stark/fri/sha256-goldilocks";
const FHE_INPUT_ADMISSION_CIRCUIT_ID: &str = SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1;

fn encode_alternate_norito_layout<T: norito::NoritoSerialize>(value: &T) -> Vec<u8> {
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(value).expect_value()
    };
    let canonical = norito::encode_canonical(value).expect_value();
    assert_ne!(
        alternate, canonical,
        "adversarial fixture must use a distinct Norito layout"
    );
    alternate
}

type SoracloudProofEnvelopeValidator =
    fn(&ProofAttachment, &OpenVerifyEnvelope, Hash) -> Result<(), InstructionExecutionError>;

struct SoracloudProofCanonicalityCase {
    label: &'static str,
    context: &'static SoracloudFheProofAttachmentDecodeContext,
    circuit_id: &'static str,
    public_inputs_schema: &'static [u8],
    validate: SoracloudProofEnvelopeValidator,
}

fn canonical_proof_attachment_fixture(
    case: &SoracloudProofCanonicalityCase,
    statement_hash: Hash,
) -> (ProofAttachment, OpenVerifyEnvelope, StarkFriOpenProofV1) {
    let open = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: vec![0xA5; 32],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        case.circuit_id,
        [0x5A; Hash::LENGTH],
        case.public_inputs_schema.to_vec(),
        norito::encode_canonical(&open).expect_value(),
    );
    let proof_box = iroha_data_model::proof::ProofBox::new(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        norito::encode_canonical(&envelope).expect_value(),
    );
    let mut attachment = ProofAttachment::new_ref(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        proof_box,
        iroha_data_model::proof::VerifyingKeyId::new(FHE_INPUT_ADMISSION_BACKEND, case.circuit_id),
    );
    attachment.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &attachment.proof.bytes,
    )));
    attachment.vk_commitment = Some(envelope.vk_hash);
    (attachment, envelope, open)
}

#[test]
fn soracloud_fhe_proof_boundaries_reject_alternate_outer_and_wrapper_layouts() {
    let cases = [
        SoracloudProofCanonicalityCase {
            label: "input admission",
            context: &FHE_INPUT_ADMISSION_ATTACHMENT_CONTEXT,
            circuit_id: SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
            public_inputs_schema: SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
            validate: validate_soracloud_fhe_input_admission_envelope,
        },
        SoracloudProofCanonicalityCase {
            label: "public key",
            context: &FHE_PUBLIC_KEY_PROOF_ATTACHMENT_CONTEXT,
            circuit_id: SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
            public_inputs_schema: SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            validate: validate_soracloud_fhe_public_key_proof_envelope,
        },
        SoracloudProofCanonicalityCase {
            label: "bootstrap key",
            context: &FHE_BOOTSTRAP_KEY_PROOF_ATTACHMENT_CONTEXT,
            circuit_id: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            public_inputs_schema: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            validate: validate_soracloud_fhe_bootstrap_key_proof_envelope,
        },
        SoracloudProofCanonicalityCase {
            label: "full-bootstrap material",
            context: &FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_ATTACHMENT_CONTEXT,
            circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            public_inputs_schema:
                SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            validate: validate_soracloud_fhe_full_bootstrap_material_proof_envelope,
        },
        SoracloudProofCanonicalityCase {
            label: "full-bootstrap execution",
            context: &FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_ATTACHMENT_CONTEXT,
            circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            public_inputs_schema:
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
            validate: validate_soracloud_fhe_full_bootstrap_execution_proof_envelope,
        },
    ];

    for case in cases {
        let statement_hash = Hash::new(case.label.as_bytes());
        let (attachment, envelope, open) =
            canonical_proof_attachment_fixture(&case, statement_hash);
        let decoded =
            proof_attachment_envelope_with_context(&attachment, case.context).expect_value();
        (case.validate)(&attachment, &decoded, statement_hash).expect_value();

        let mut alternate_outer = attachment.clone();
        alternate_outer.proof.bytes = encode_alternate_norito_layout(&envelope);
        alternate_outer.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
            &alternate_outer.proof.bytes,
        )));
        let outer_error =
            proof_attachment_envelope_with_context(&alternate_outer, case.context).expect_error();
        assert!(
            outer_error.to_string().contains("non-canonical encoding"),
            "{} alternate outer layout returned the wrong error: {outer_error}",
            case.label
        );

        let mut alternate_wrapper_envelope = envelope;
        alternate_wrapper_envelope.proof_bytes = encode_alternate_norito_layout(&open);
        let mut alternate_wrapper = attachment;
        alternate_wrapper.proof.bytes =
            norito::encode_canonical(&alternate_wrapper_envelope).expect_value();
        alternate_wrapper.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
            &alternate_wrapper.proof.bytes,
        )));
        let decoded =
            proof_attachment_envelope_with_context(&alternate_wrapper, case.context).expect_value();
        let wrapper_error =
            (case.validate)(&alternate_wrapper, &decoded, statement_hash).expect_error();
        assert!(
            wrapper_error.to_string().contains("non-canonical encoding"),
            "{} alternate wrapper layout returned the wrong error: {wrapper_error}",
            case.label
        );
    }
}

#[test]
fn soracloud_fhe_output_payload_is_canonical_under_alternate_ambient_layout() {
    let output = BfvIdentifierCiphertext { slots: Vec::new() };
    let canonical = encode_soracloud_fhe_output_payload(&output).expect_value();
    let alternate = encode_alternate_norito_layout(&output);
    assert_ne!(
        alternate, canonical,
        "FHE output fixture must distinguish alternate framing"
    );

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let under_alternate_ambient = {
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        encode_soracloud_fhe_output_payload(&output).expect_value()
    };
    assert_eq!(under_alternate_ambient, canonical);
    assert!(
        norito::decode_canonical::<BfvIdentifierCiphertext>(&canonical).is_ok(),
        "FHE output must be admitted by the canonical V1 decoder"
    );
    assert!(
        norito::decode_canonical::<BfvIdentifierCiphertext>(&alternate).is_err(),
        "alternate-layout FHE output must not be admitted"
    );
}

#[cfg(feature = "zk-stark")]
fn minimal_stark_verify_envelope() -> crate::zk_stark::StarkVerifyEnvelopeV1 {
    crate::zk_stark::StarkVerifyEnvelopeV1 {
        params: crate::zk_stark::StarkFriParamsV1 {
            version: 1,
            n_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
            blowup_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
            fold_arity: 2,
            queries: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
            merkle_arity: 2,
            hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
            domain_tag: "soracloud-canonicality-test".to_owned(),
        },
        proof: crate::zk_stark::StarkProofV1 {
            version: 1,
            commits: crate::zk_stark::StarkCommitmentsV1 {
                version: 1,
                roots: vec![[0x41; Hash::LENGTH]],
                comp_root: None,
            },
            queries: Vec::new(),
            comp_values: None,
            air: None,
        },
        transcript_label: "soracloud-canonicality-test".to_owned(),
    }
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_proof_families_reject_alternate_native_envelope_layout() {
    let native = minimal_stark_verify_envelope();
    let alternate_native = encode_alternate_norito_layout(&native);
    assert!(
        norito::decode_from_bytes::<crate::zk_stark::StarkVerifyEnvelopeV1>(&alternate_native)
            .is_ok(),
        "ordinary Norito must accept the alternate native-envelope fixture"
    );
    let statement_hash = Hash::new(b"soracloud-native-envelope-canonicality");

    for (label, circuit_id, public_inputs_schema) in [
        (
            "FHE input admission",
            SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
            SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
        ),
        (
            "FHE public-key",
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        ),
        (
            "FHE bootstrap-key",
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        ),
    ] {
        let open = StarkFriOpenProofV1 {
            version: 1,
            public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
            envelope_bytes: alternate_native.clone(),
        };
        let envelope = OpenVerifyEnvelope::new(
            BackendTag::Stark,
            circuit_id,
            [0x5A; Hash::LENGTH],
            public_inputs_schema.to_vec(),
            norito::encode_canonical(&open).expect_value(),
        );
        let error = validate_soracloud_fhe_stark_native_air_binding(
            label,
            FHE_INPUT_ADMISSION_BACKEND,
            &envelope,
            statement_hash,
        )
        .expect_error();
        assert!(
            error.to_string().contains("non-canonical encoding"),
            "{label} alternate native envelope returned the wrong error: {error}"
        );
    }

    for (label, transcript_label, circuit_id) in [
        (
            "FHE full-bootstrap material proof",
            FHE_FULL_BOOTSTRAP_MATERIAL_NATIVE_AIR_TRANSCRIPT_LABEL_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        ),
        (
            "FHE full-bootstrap execution proof",
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_NATIVE_STARK_AIR_TRANSCRIPT_LABEL_V1,
            iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1,
        ),
    ] {
        let error = validate_soracloud_fhe_full_bootstrap_native_air_statement_binding_v1(
            label,
            &alternate_native,
            statement_hash,
            transcript_label,
            circuit_id,
        )
        .expect_error();
        assert!(
            error.to_string().contains("non-canonical encoding"),
            "{label} alternate native envelope returned the wrong error: {error}"
        );
    }
}

#[cfg(feature = "zk-stark")]
fn canonical_stark_verifier_key_box(circuit_id: &str) -> iroha_data_model::proof::VerifyingKeyBox {
    let payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: circuit_id.to_owned(),
        n_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        blowup_log2: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        fold_arity: 2,
        queries: crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
        merkle_arity: 2,
        hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
    };
    iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        norito::encode_canonical(&payload).expect_value(),
    )
}

#[cfg(feature = "zk-stark")]
fn alternate_stark_verifier_key_box(circuit_id: &str) -> iroha_data_model::proof::VerifyingKeyBox {
    let canonical = canonical_stark_verifier_key_box(circuit_id);
    let payload: crate::zk_stark::StarkFriVerifyingKeyV1 =
        norito::decode_canonical(&canonical.bytes).expect_value();
    iroha_data_model::proof::VerifyingKeyBox::new(
        canonical.backend,
        encode_alternate_norito_layout(&payload),
    )
}

#[cfg(feature = "zk-stark")]
#[test]
fn soracloud_fhe_proof_families_reject_alternate_verifier_key_layouts() {
    for (label, circuit_id) in [
        (
            "FHE input admission",
            SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
        ),
        (
            "FHE public-key",
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        ),
        (
            "FHE bootstrap-key",
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        ),
    ] {
        validate_soracloud_fhe_stark_verifier_key_payload(
            label,
            &canonical_stark_verifier_key_box(circuit_id),
            circuit_id,
        )
        .expect_value();
        let error = validate_soracloud_fhe_stark_verifier_key_payload(
            label,
            &alternate_stark_verifier_key_box(circuit_id),
            circuit_id,
        )
        .expect_error();
        assert!(
            error.to_string().contains("non-canonical encoding"),
            "{label} alternate verifier key returned the wrong error: {error}"
        );
    }

    let material_circuit_id = SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1;
    canonical_soracloud_fhe_full_bootstrap_prover_verifier_key(
        "FHE full-bootstrap material proof",
        &canonical_stark_verifier_key_box(material_circuit_id),
        material_circuit_id,
    )
    .expect_value();
    let material_error = canonical_soracloud_fhe_full_bootstrap_prover_verifier_key(
        "FHE full-bootstrap material proof",
        &alternate_stark_verifier_key_box(material_circuit_id),
        material_circuit_id,
    )
    .expect_error();
    assert!(
        material_error
            .to_string()
            .contains("non-canonical encoding"),
        "material-proof alternate verifier key returned the wrong error: {material_error}"
    );

    let execution_circuit_id = SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1;
    let mut canonical_execution = canonical_stark_verifier_key_box(execution_circuit_id);
    validate_governed_full_bootstrap_execution_stark_verifier_key_payload(&mut canonical_execution)
        .expect_value();
    let mut alternate_execution = alternate_stark_verifier_key_box(execution_circuit_id);
    let execution_error = validate_governed_full_bootstrap_execution_stark_verifier_key_payload(
        &mut alternate_execution,
    )
    .expect_error();
    assert!(
        execution_error
            .to_string()
            .contains("non-canonical encoding"),
        "execution-proof alternate verifier key returned the wrong error: {execution_error}"
    );

    let native_bytes =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1(
            execution_circuit_id,
        )
        .expect_value();
    let native_payload: iroha_crypto::fhe_bfv::BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1 =
        norito::decode_canonical(&native_bytes).expect_value();
    let mut alternate_native = iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        encode_alternate_norito_layout(&native_payload),
    );
    let native_error = validate_governed_full_bootstrap_execution_stark_verifier_key_payload(
        &mut alternate_native,
    )
    .expect_error();
    assert!(
        native_error.to_string().contains("non-canonical encoding"),
        "native alternate verifier key returned the wrong error: {native_error}"
    );

    let mut expected_native = iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        native_bytes.clone(),
    );
    validate_governed_full_bootstrap_execution_stark_verifier_key_payload(&mut expected_native)
        .expect_value();
    let mut under_alternate_ambient = iroha_data_model::proof::VerifyingKeyBox::new(
        FHE_INPUT_ADMISSION_BACKEND.to_owned(),
        native_bytes,
    );
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    {
        let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        validate_governed_full_bootstrap_execution_stark_verifier_key_payload(
            &mut under_alternate_ambient,
        )
        .expect_value();
    }
    assert_eq!(under_alternate_ambient.bytes, expected_native.bytes);
    assert!(
        norito::decode_canonical::<crate::zk_stark::StarkFriVerifyingKeyV1>(
            &under_alternate_ambient.bytes
        )
        .is_ok(),
        "normalized governed verifier key must use canonical core STARK bytes"
    );
}

#[cfg(feature = "zk-stark")]
fn canonical_verifier_key_artifact_bytes_with_nested_material(
    outer: &iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1,
    key: &iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1,
    material_envelope: &iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyMaterialEnvelopeV1,
    native_material: &iroha_crypto::fhe_bfv::BfvFullBootstrapNativeProofKeyMaterialV1,
) -> Vec<u8> {
    let mut material_envelope = material_envelope.clone();
    material_envelope.native_key_material =
        norito::encode_canonical(native_material).expect_value();
    let mut key = key.clone();
    key.key_material = norito::encode_canonical(&material_envelope).expect_value();
    let mut outer = outer.clone();
    outer.payload = norito::encode_canonical(&key).expect_value();
    norito::encode_canonical(&outer).expect_value()
}
