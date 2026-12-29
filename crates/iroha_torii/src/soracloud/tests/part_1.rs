use super::*;

use std::{
    fs,
    num::{NonZeroU16, NonZeroU32, NonZeroU64},
    path::{Path, PathBuf},
    sync::Arc,
};

use iroha_core::soracloud_runtime::{
    SORACLOUD_APARTMENT_AUTONOMY_EXECUTION_SUMMARY_VERSION_V1,
    SoracloudApartmentAutonomyExecutionSummaryV1, SoracloudApartmentExecutionRequest,
    SoracloudApartmentExecutionResult, SoracloudLocalReadRequest, SoracloudLocalReadResponse,
    SoracloudOrderedMailboxExecutionRequest, SoracloudOrderedMailboxExecutionResult,
    SoracloudRuntime, SoracloudRuntimeExecutionError, SoracloudRuntimeExecutionErrorKind,
    SoracloudRuntimeReadHandle, SoracloudRuntimeSnapshot,
};
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::{
    Encode,
    account::{Account, AccountId},
    asset::AssetDefinitionId,
    domain::{Domain, DomainId},
    isi::Grant,
    metadata::Metadata,
    name::Name,
    permission::Permission,
    prelude::Register,
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    sns::{NameControllerV1, NameRecordV1},
    soracloud::{
        AgentApartmentManifestV1, CiphertextQueryMetadataLevelV1, CiphertextQuerySpecV1,
        DecryptionAuthorityPolicyV1, DecryptionRequestV1, FheExecutionPolicyV1, FheJobSpecV1,
        FheParamSetV1, SORA_AGENT_APARTMENT_AUDIT_EVENT_VERSION_V1,
        SORA_DEPLOYMENT_BUNDLE_VERSION_V1, SORA_HF_SHARED_LEASE_AUDIT_EVENT_VERSION_V1,
        SORA_HF_SHARED_LEASE_MEMBER_VERSION_V1, SORA_HF_SHARED_LEASE_POOL_VERSION_V1,
        SORA_HF_SOURCE_RECORD_VERSION_V1, SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
        SORA_SERVICE_LEASE_STATE_VERSION_V1, SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1, SecretEnvelopeEncryptionV1, SecretEnvelopeV1,
        SoraAgentApartmentActionV1, SoraAgentApartmentAuditEventV1, SoraAgentAutonomyRunRecordV1,
        SoraAgentPersistentStateV1, SoraAgentRuntimeStatusV1, SoraContainerManifestV1,
        SoraHfSharedLeaseActionV1, SoraHfSharedLeaseAuditEventV1, SoraHfSharedLeaseMemberStatusV1,
        SoraHfSharedLeaseMemberV1, SoraHfSharedLeasePoolV1, SoraHfSharedLeaseStatusV1,
        SoraHfSourceRecordV1, SoraHfSourceStatusV1, SoraModelProvenanceKindV1,
        SoraModelProvenanceRefV1, SoraRouteTargetV1, SoraRouteVisibilityV1,
        SoraServiceAuditEventV1, SoraServiceConfigEntryV1, SoraServiceDeploymentStateV1,
        SoraServiceHandlerV1, SoraServiceLeaseStateV1, SoraServiceLeaseStatusV1,
        SoraServiceLifecycleActionV1, SoraServiceManifestV1, SoraServiceSecretEntryV1,
        SoraServiceStateEntryV1, SoraStateEncryptionV1, SoraTlsModeV1, SoraUploadedModelBundleV1,
        SoraUploadedModelPricingPolicyV1, SoraUploadedModelRuntimeFormatV1,
        SoracloudFheFullBootstrapMaterialProofV1, SoracloudManifestError,
    },
    sorafs::pin_registry::{
        ChunkerProfileHandle, ManifestDigest, ManifestRootCid, PinManifestRecord, PinPolicy,
        StorageClass,
    },
    zk::{BackendTag, OpenVerifyEnvelope, StarkFriOpenProofV1},
};
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, BOB_ID, SAMPLE_GENESIS_ACCOUNT_ID};

use crate::tests_runtime_handlers::mk_app_state_for_tests_with_world;

fn checked_test_signature(private_key: &iroha_crypto::PrivateKey, payload: &[u8]) -> Signature {
    Signature::try_new(private_key, payload).expect("test fixture signing should succeed")
}

fn checked_test_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("test fixture key derivation should succeed")
}

fn checked_test_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm).unwrap_or_else(|err| {
        panic!("{algorithm:?} Soracloud fixture key generation should succeed: {err}")
    })
}

fn checked_test_bls_keypair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
        .expect("test fixture BLS key derivation should succeed")
}

const SMALL_ORDER_ED25519_SIGNATURE_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

const NONCANONICAL_ED25519_SIGNATURE_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

fn signature_with_malformed_ed25519_r(
    signature: &Signature,
    replacement_r: &[u8; 32],
) -> Signature {
    let mut payload = signature.payload().to_vec();
    payload[..replacement_r.len()].copy_from_slice(replacement_r);
    Signature::from_bytes(&payload)
}

#[test]
fn checked_test_keypair_uses_fallible_seed_derivation() {
    assert_eq!(checked_test_keypair(0x50).algorithm(), Algorithm::Ed25519);
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

#[test]
fn soracloud_provenance_helper_rejects_malformed_ed25519_signature_r() {
    let keypair = checked_test_keypair(0x51);
    let payload = b"torii-soracloud-provenance";
    let signature = checked_test_signature(keypair.private_key(), payload);
    verify_signature_for_signer(&signature, keypair.public_key(), payload)
        .expect("valid Soracloud provenance signature should verify");

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_SIGNATURE_R),
        ("noncanonical", NONCANONICAL_ED25519_SIGNATURE_R),
    ] {
        let malformed_signature = signature_with_malformed_ed25519_r(&signature, &replacement_r);
        assert_eq!(
            verify_signature_for_signer(&malformed_signature, keypair.public_key(), payload)
                .expect_err("malformed Soracloud provenance signature R must fail admission"),
            iroha_crypto::Error::BadSignature,
            "{label} Soracloud provenance signature R was not rejected"
        );
    }
}

#[test]
fn soracloud_provenance_helper_rejects_malformed_mldsa_signature_lengths() {
    let keypair = checked_test_keypair_with_algorithm(Algorithm::MlDsa);
    let payload = b"torii-soracloud-provenance-mldsa";
    let signature = checked_test_signature(keypair.private_key(), payload);
    verify_signature_for_signer(&signature, keypair.public_key(), payload)
        .expect("valid Soracloud ML-DSA provenance signature should verify");
    let valid_signature = signature.payload().to_vec();

    for (label, replacement_signature) in [
        (
            "short",
            valid_signature[..valid_signature.len() - 1].to_vec(),
        ),
        ("overlong", {
            let mut payload = valid_signature.clone();
            payload.push(0x63);
            payload
        }),
    ] {
        let malformed_signature = Signature::from_bytes(&replacement_signature);
        assert_eq!(
            verify_signature_for_signer(&malformed_signature, keypair.public_key(), payload)
                .expect_err("malformed Soracloud ML-DSA signature length must fail admission"),
            iroha_crypto::Error::BadSignature,
            "{label} Soracloud ML-DSA signature length was not rejected"
        );
    }
}

struct TestHfRuntimeHandle {
    snapshot: SoracloudRuntimeSnapshot,
    state_dir: PathBuf,
}

impl SoracloudRuntimeReadHandle for TestHfRuntimeHandle {
    fn snapshot(&self) -> SoracloudRuntimeSnapshot {
        self.snapshot.clone()
    }

    fn state_dir(&self) -> PathBuf {
        self.state_dir.clone()
    }
}

impl SoracloudRuntime for TestHfRuntimeHandle {
    fn execute_local_read(
        &self,
        _request: SoracloudLocalReadRequest,
    ) -> Result<SoracloudLocalReadResponse, SoracloudRuntimeExecutionError> {
        Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            "test hf runtime handle exposes only the runtime snapshot",
        ))
    }

    fn execute_ordered_mailbox(
        &self,
        _request: SoracloudOrderedMailboxExecutionRequest,
    ) -> Result<SoracloudOrderedMailboxExecutionResult, SoracloudRuntimeExecutionError> {
        Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            "test hf runtime handle exposes only the runtime snapshot",
        ))
    }

    fn execute_apartment(
        &self,
        _request: SoracloudApartmentExecutionRequest,
    ) -> Result<SoracloudApartmentExecutionResult, SoracloudRuntimeExecutionError> {
        Err(SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            "test hf runtime handle exposes only the runtime snapshot",
        ))
    }
}

fn workspace_fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(path)
}

fn load_json<T>(path: &Path) -> T
where
    T: norito::json::JsonDeserialize,
{
    let bytes = fs::read(path).expect("read fixture");
    norito::json::from_slice(&bytes).expect("decode fixture")
}

fn fixture_bundle(version: &str) -> SoraDeploymentBundleV1 {
    let container: SoraContainerManifestV1 = load_json(&workspace_fixture(
        "fixtures/soracloud/sora_container_manifest_v1.json",
    ));
    let mut service: SoraServiceManifestV1 = load_json(&workspace_fixture(
        "fixtures/soracloud/sora_service_manifest_v1.json",
    ));
    service.service_version = version.to_string();
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    }
}

fn fixture_bundle_with_training(
    version: &str,
    allow_model_training: bool,
) -> SoraDeploymentBundleV1 {
    let mut bundle = fixture_bundle(version);
    bundle.container.capabilities.allow_model_training = allow_model_training;
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    bundle
}

fn service_deployment_fixture(
    bundle: &SoraDeploymentBundleV1,
    service_lease: Option<SoraServiceLeaseStateV1>,
) -> SoraServiceDeploymentStateV1 {
    SoraServiceDeploymentStateV1 {
        schema_version: SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
        service_name: bundle.service.service_name.clone(),
        current_service_version: bundle.service.service_version.clone(),
        current_service_manifest_hash: bundle.service_manifest_hash(),
        current_container_manifest_hash: bundle.container_manifest_hash(),
        revision_count: 1,
        process_generation: 1,
        process_started_sequence: 1,
        active_rollout: None,
        last_rollout: None,
        config_generation: 0,
        secret_generation: 0,
        service_configs: BTreeMap::new(),
        service_secrets: BTreeMap::new(),
        service_lease,
        lease_volume_states: Vec::new(),
    }
}

fn active_service_lease(lease_expires_sequence: u64) -> SoraServiceLeaseStateV1 {
    SoraServiceLeaseStateV1 {
        schema_version: SORA_SERVICE_LEASE_STATE_VERSION_V1,
        status: SoraServiceLeaseStatusV1::Active,
        quota_class: "taira-open".to_string(),
        deployment_deposit: "1".parse().expect("deployment deposit quantity"),
        prepaid_runtime_balance: "50".parse().expect("prepaid runtime quantity"),
        runtime_price_per_sequence: "0.00025".parse().expect("runtime price quantity"),
        storage_price_per_gib_sequence: "0.000025".parse().expect("storage price quantity"),
        egress_price_per_mib: "0.000005".parse().expect("egress price quantity"),
        lease_started_sequence: 0,
        lease_expires_sequence,
        last_billed_sequence: 0,
        accounted_egress_bytes: 0,
        last_status_reason: None,
    }
}

fn insert_service_fixture(
    world: &mut iroha_core::state::World,
    bundle: &SoraDeploymentBundleV1,
    deployment: SoraServiceDeploymentStateV1,
) {
    world.soracloud_service_revisions_mut_for_testing().insert(
        (
            bundle.service.service_name.to_string(),
            bundle.service.service_version.clone(),
        ),
        bundle.clone(),
    );
    world
        .soracloud_service_deployments_mut_for_testing()
        .insert(bundle.service.service_name.clone(), deployment);
}

fn insert_default_service_fixture(
    world: &mut iroha_core::state::World,
    bundle: &SoraDeploymentBundleV1,
) {
    insert_service_fixture(world, bundle, service_deployment_fixture(bundle, None));
}

fn fixture_fhe_param_set() -> FheParamSetV1 {
    load_json(&workspace_fixture(
        "fixtures/soracloud/fhe_param_set_v1.json",
    ))
}

fn fixture_fhe_execution_policy() -> FheExecutionPolicyV1 {
    let evaluation_keys = fixture_bfv_evaluation_key_bundle();
    let transcript = fixture_bfv_evaluation_key_refresh_transcript();
    fixture_fhe_execution_policy_for_evaluation_material(&evaluation_keys, &transcript)
}

fn fixture_fhe_execution_policy_for_evaluation_material(
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
) -> FheExecutionPolicyV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let mut policy: FheExecutionPolicyV1 = load_json(&workspace_fixture(
        "fixtures/soracloud/fhe_execution_policy_v1.json",
    ));
    policy.evaluation_key_digest = evaluation_keys
        .digest(&params)
        .expect("fixture evaluation-key digest");
    policy.evaluation_key_refresh_transcript_digest = transcript
        .digest_for_evaluation_keys_with_mode(
            &params,
            evaluation_keys,
            policy.refresh_transcript_mode,
        )
        .expect("fixture refresh transcript digest");
    policy.public_key_proof_statement_digest = Some(
        transcript
            .public_key_proof_statement_digest_with_mode(&params, policy.refresh_transcript_mode)
            .expect("fixture public-key proof statement digest"),
    );
    if let Some(statement) = transcript
        .full_bootstrap_material_proof_statement_digest_for_evaluation_keys(
            &params,
            evaluation_keys,
        )
        .expect("fixture full-bootstrap material proof statement digest")
    {
        policy.bootstrap_key_zero_refresh_proof_statement_digest = None;
        policy.full_bootstrap_material_proof_statement_digest = Some(statement);
    } else {
        policy.bootstrap_key_zero_refresh_proof_statement_digest = transcript
            .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
                &params,
                evaluation_keys,
                policy.refresh_transcript_mode,
            )
            .expect("fixture bootstrap proof statement digest")
            .or(policy.bootstrap_key_zero_refresh_proof_statement_digest);
        policy.full_bootstrap_material_proof_statement_digest = None;
    }
    policy
}

fn fixture_fhe_job_spec() -> FheJobSpecV1 {
    load_json(&workspace_fixture(
        "fixtures/soracloud/fhe_job_spec_v1.json",
    ))
}

fn fixture_full_bootstrap_job_spec() -> FheJobSpecV1 {
    let mut job = fixture_fhe_job_spec();
    job.operation = FheJobOperationV1::Bootstrap;
    job.inputs.truncate(1);
    job.bootstrap_count = 1;
    job
}

fn fixture_bfv_evaluation_key_bundle() -> BfvEvaluationKeyBundle {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, relinearization_key) =
        iroha_crypto::fhe_bfv::keygen_from_seed(&params, b"torii-soracloud-fhe-preflight-keygen")
            .expect("fixture BFV keygen");
    BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: vec![
            iroha_crypto::fhe_bfv::rotation_key_from_seed(
                &params,
                &public_key,
                1,
                b"torii-soracloud-fhe-preflight-rotation",
            )
            .expect("fixture BFV rotation key"),
        ],
        galois_keys: Vec::new(),
        bootstrap_key: Some(
            iroha_crypto::fhe_bfv::bootstrap_key_with_max_refresh_rounds_from_seed(
                &params,
                &public_key,
                "torii-soracloud-fhe-preflight-bootstrap",
                2,
                b"torii-soracloud-fhe-preflight-bootstrap",
            )
            .expect("fixture BFV bootstrap key"),
        ),
    }
}

fn fixture_bfv_evaluation_key_refresh_transcript() -> BfvEvaluationKeyRefreshTranscriptV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, _relinearization_key) =
        iroha_crypto::fhe_bfv::keygen_from_seed(&params, b"torii-soracloud-fhe-preflight-keygen")
            .expect("fixture BFV keygen");
    BfvEvaluationKeyRefreshTranscriptV1 {
        public_key,
        rotation_transcripts: vec![
            iroha_data_model::soracloud::BfvRotationRefreshTranscriptV1 {
                rotation_steps: 1,
                seed: b"torii-soracloud-fhe-preflight-rotation".to_vec(),
            },
        ],
        bootstrap_transcript: Some(
            iroha_data_model::soracloud::BfvBootstrapRefreshTranscriptV1 {
                key_id: "torii-soracloud-fhe-preflight-bootstrap".to_owned(),
                max_refresh_rounds: 2,
                seed: b"torii-soracloud-fhe-preflight-bootstrap".to_vec(),
            },
        ),
    }
}

fn fixture_full_bootstrap_evaluation_key_refresh_transcript() -> BfvEvaluationKeyRefreshTranscriptV1
{
    let mut transcript = fixture_bfv_evaluation_key_refresh_transcript();
    transcript.bootstrap_transcript = None;
    transcript
}

const SAMPLE_FULL_BOOTSTRAP_RELEASE_AUDIT_REVIEWER_ID: &str = "sora-zk-audit-wg-2026";

fn attach_full_bootstrap_release_audit_policy_fields(
    policy: &mut FheExecutionPolicyV1,
    evaluation_keys: &BfvEvaluationKeyBundle,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) {
    let reviewer_keypair = checked_test_keypair(0x91);
    let params = ram_lfe_bfv_parameters_v1();
    let material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect("fixture evaluation keys carry full-bootstrap material");
    let (generated_report_bytes, generated_archive_bytes) =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_and_archive_bytes_for_artifacts_v1(
            &params,
            material,
            artifacts,
        )
        .expect("fixture release audit generated report/archive bytes");
    let generated_report_body = generated_report_bytes
        .strip_prefix(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1)
        .expect("generated report bytes carry canonical header");
    let generated_archive_body = generated_archive_bytes
        .strip_prefix(iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1)
        .expect("generated archive bytes carry canonical header");
    let report_suffix = generated_report_body
        .strip_prefix(b"machine-generated BFV full-bootstrap release audit report inventory v1")
        .expect("generated report body carries deterministic inventory prefix");
    let archive_suffix = generated_archive_body
        .strip_prefix(b"machine-generated BFV full-bootstrap release evidence archive inventory v1")
        .expect("generated archive body carries deterministic inventory prefix");
    let report_body = [
        b"external-review-approved: independent BFV full-bootstrap release audit report v1"
            .as_slice(),
        report_suffix,
    ]
    .concat();
    let archive_body = [
        b"external-review-evidence-archive: independent BFV full-bootstrap prover verifier evidence v1"
            .as_slice(),
        archive_suffix,
    ]
    .concat();
    let report_bytes =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_report_bytes_v1(&report_body)
            .expect("fixture external-review report bytes");
    let archive_bytes =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_release_audit_archive_bytes_v1(&archive_body)
            .expect("fixture external-review archive bytes");
    let built = iroha_crypto::fhe_bfv::build_bfv_full_bootstrap_release_audit_package_v1(
        &params,
        material,
        artifacts,
        &report_bytes,
        &archive_bytes,
        SAMPLE_FULL_BOOTSTRAP_RELEASE_AUDIT_REVIEWER_ID,
        reviewer_keypair.private_key(),
    )
    .expect("fixture external-review release audit package and digest");
    policy.full_bootstrap_release_audit_package = Some(built.package);
    policy.full_bootstrap_release_audit_package_digest = Some(built.digests.package_digest);
    policy.full_bootstrap_release_audit_trusted_reviewer_id =
        Some(SAMPLE_FULL_BOOTSTRAP_RELEASE_AUDIT_REVIEWER_ID.to_string());
    policy.full_bootstrap_release_audit_trusted_reviewer_public_key =
        Some(reviewer_keypair.public_key().clone());
}

fn fixture_release_audited_full_bootstrap_policy(
    evaluation_keys: &BfvEvaluationKeyBundle,
    transcript: &BfvEvaluationKeyRefreshTranscriptV1,
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> FheExecutionPolicyV1 {
    let mut policy =
        fixture_fhe_execution_policy_for_evaluation_material(evaluation_keys, transcript);
    attach_full_bootstrap_release_audit_policy_fields(&mut policy, evaluation_keys, artifacts);
    policy
}

fn sample_fhe_public_key_proof() -> SoracloudFhePublicKeyProofV1 {
    sample_fhe_public_key_proof_with_statement(Hash::new(b"torii-public-key-proof-statement"))
}

fn sample_fhe_public_key_proof_for_policy(
    policy: &FheExecutionPolicyV1,
) -> SoracloudFhePublicKeyProofV1 {
    sample_fhe_public_key_proof_with_statement(
        policy
            .public_key_proof_statement_digest
            .expect("fixture policy binds public-key proof statement"),
    )
}

fn attach_public_key_proof_for_policy(payload: &mut FheJobRunPayload) {
    payload.public_key_proof = Some(sample_fhe_public_key_proof_for_policy(&payload.policy));
}

fn fixture_release_audited_full_bootstrap_payload(governance_tx_hash: Hash) -> FheJobRunPayload {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_release_audited_full_bootstrap_policy(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
        &artifacts,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
        &policy,
        &evaluation_keys,
    );
    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: vec![sample_fhe_full_bootstrap_execution_proof()],
        governance_tx_hash,
    };
    attach_public_key_proof_for_policy(&mut payload);
    payload
}

fn sample_fhe_public_key_proof_with_statement(
    statement_hash: Hash,
) -> SoracloudFhePublicKeyProofV1 {
    let vk_hash = [0x51; Hash::LENGTH];
    let open_proof = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: vec![0xA5; 32],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        vk_hash,
        SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        norito::to_bytes(&open_proof).expect("encode FHE public-key STARK wrapper"),
    );
    let proof_box = ProofBox::new(
        "stark/fri/sha256-goldilocks".into(),
        norito::to_bytes(&envelope).expect("encode FHE public-key OpenVerifyEnvelope"),
    );
    let mut proof = ProofAttachment::new_ref(
        "stark/fri/sha256-goldilocks".into(),
        proof_box,
        VerifyingKeyId::new(
            "stark/fri/sha256-goldilocks",
            SORACLOUD_FHE_PUBLIC_KEY_PROOF_CIRCUIT_ID_V1,
        ),
    );
    proof.vk_commitment = Some(vk_hash);
    proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&proof.proof.bytes)));
    SoracloudFhePublicKeyProofV1 {
        schema_version: SORACLOUD_FHE_PUBLIC_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof,
    }
}

fn sample_fhe_bootstrap_key_proof() -> SoracloudFheBootstrapKeyProofV1 {
    sample_fhe_bootstrap_key_proof_with_statement(Hash::new(b"torii-bootstrap-key-proof-statement"))
}

fn sample_fhe_bootstrap_key_proof_with_statement(
    statement_hash: Hash,
) -> SoracloudFheBootstrapKeyProofV1 {
    let vk_hash = [0x52; Hash::LENGTH];
    let open_proof = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: vec![0xB5; 32],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        iroha_data_model::soracloud::SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        vk_hash,
        iroha_data_model::soracloud::SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1
            .to_vec(),
        norito::to_bytes(&open_proof).expect("encode FHE bootstrap-key STARK wrapper"),
    );
    let proof_box = ProofBox::new(
        "stark/fri/sha256-goldilocks".into(),
        norito::to_bytes(&envelope).expect("encode FHE bootstrap-key OpenVerifyEnvelope"),
    );
    let mut proof = ProofAttachment::new_ref(
        "stark/fri/sha256-goldilocks".into(),
        proof_box,
        VerifyingKeyId::new(
            "stark/fri/sha256-goldilocks",
            iroha_data_model::soracloud::SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
        ),
    );
    proof.vk_commitment = Some(vk_hash);
    proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&proof.proof.bytes)));
    SoracloudFheBootstrapKeyProofV1 {
        schema_version: iroha_data_model::soracloud::SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
        statement_hash,
        proof,
    }
}

fn sample_fhe_full_bootstrap_material_proof() -> SoracloudFheFullBootstrapMaterialProofV1 {
    sample_fhe_full_bootstrap_material_proof_with_statement(Hash::new(
        b"torii-full-bootstrap-material-proof-statement",
    ))
}

fn sample_fhe_full_bootstrap_material_proof_with_statement(
    statement_hash: Hash,
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    sample_fhe_full_bootstrap_material_proof_with_statement_and_vk_commitment(
        statement_hash,
        [0x62; Hash::LENGTH],
    )
}

fn sample_fhe_full_bootstrap_material_proof_with_statement_and_vk_commitment(
    statement_hash: Hash,
    vk_hash: [u8; Hash::LENGTH],
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    let open_proof = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: vec![0xC5; 32],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        vk_hash,
        iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1
            .to_vec(),
        norito::to_bytes(&open_proof)
            .expect("encode FHE full-bootstrap material STARK wrapper"),
    );
    let proof_box = ProofBox::new(
        "stark/fri/sha256-goldilocks".into(),
        norito::to_bytes(&envelope).expect("encode FHE full-bootstrap material OpenVerifyEnvelope"),
    );
    let mut proof = ProofAttachment::new_ref(
        "stark/fri/sha256-goldilocks".into(),
        proof_box,
        VerifyingKeyId::new(
            "stark/fri/sha256-goldilocks",
            iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
        ),
    );
    proof.vk_commitment = Some(vk_hash);
    proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&proof.proof.bytes)));
    SoracloudFheFullBootstrapMaterialProofV1 {
        schema_version:
            iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1,
        statement_hash,
        proof,
    }
}

fn sample_fhe_full_bootstrap_material_proof_for_policy(
    policy: &FheExecutionPolicyV1,
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    sample_fhe_full_bootstrap_material_proof_with_statement(
        policy
            .full_bootstrap_material_proof_statement_digest
            .expect("fixture policy binds full-bootstrap material proof statement"),
    )
}

fn sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
    policy: &FheExecutionPolicyV1,
    evaluation_keys: &BfvEvaluationKeyBundle,
) -> SoracloudFheFullBootstrapMaterialProofV1 {
    let statement_hash = policy
        .full_bootstrap_material_proof_statement_digest
        .expect("fixture policy binds full-bootstrap material proof statement");
    let material = evaluation_keys
        .bootstrap_key
        .as_ref()
        .and_then(|bootstrap_key| bootstrap_key.full_bootstrap_material.as_ref())
        .expect("fixture evaluation keys carry full-bootstrap material");
    sample_fhe_full_bootstrap_material_proof_with_statement_and_vk_commitment(
        statement_hash,
        <[u8; Hash::LENGTH]>::from(material.verifier_key_material_commitment),
    )
}

fn sample_fhe_full_bootstrap_execution_proof() -> SoracloudFheFullBootstrapExecutionProofV1 {
    sample_fhe_full_bootstrap_execution_proof_with_statement(Hash::new(
        b"torii-full-bootstrap-execution-proof-statement",
    ))
}

fn sample_fhe_full_bootstrap_execution_proof_with_statement(
    statement_hash: Hash,
) -> SoracloudFheFullBootstrapExecutionProofV1 {
    let vk_hash = [0x63; Hash::LENGTH];
    let open_proof = StarkFriOpenProofV1 {
        version: 1,
        public_inputs: vec![vec![<[u8; Hash::LENGTH]>::from(statement_hash)]],
        envelope_bytes: vec![0xD5; 32],
    };
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Stark,
        iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        vk_hash,
        iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1
            .to_vec(),
        norito::to_bytes(&open_proof)
            .expect("encode FHE full-bootstrap execution STARK wrapper"),
    );
    let proof_box = ProofBox::new(
        "stark/fri/sha256-goldilocks".into(),
        norito::to_bytes(&envelope)
            .expect("encode FHE full-bootstrap execution OpenVerifyEnvelope"),
    );
    let mut proof = ProofAttachment::new_ref(
        "stark/fri/sha256-goldilocks".into(),
        proof_box,
        VerifyingKeyId::new(
            "stark/fri/sha256-goldilocks",
            iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        ),
    );
    proof.vk_commitment = Some(vk_hash);
    proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&proof.proof.bytes)));
    SoracloudFheFullBootstrapExecutionProofV1 {
        schema_version:
            iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
        statement_hash,
        proof,
    }
}

fn open_verify_envelope_with_native_envelope_bytes(
    proof: &ProofAttachment,
    native_envelope_bytes: &[u8],
) -> OpenVerifyEnvelope {
    let mut envelope = norito::decode_from_bytes::<OpenVerifyEnvelope>(&proof.proof.bytes)
        .expect("decode sample OpenVerifyEnvelope");
    let mut open_proof = norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
        .expect("decode sample STARK public-input wrapper");
    open_proof.envelope_bytes = native_envelope_bytes.to_vec();
    envelope.proof_bytes =
        norito::to_bytes(&open_proof).expect("encode mutated STARK public-input wrapper");
    envelope
}

fn replace_open_verify_envelope(proof: &mut ProofAttachment, envelope: &OpenVerifyEnvelope) {
    proof.proof.bytes = norito::to_bytes(envelope).expect("encode mutated OpenVerifyEnvelope");
    proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(&proof.proof.bytes)));
}

fn replace_fhe_full_bootstrap_execution_open_verify_envelope(
    proof: &mut SoracloudFheFullBootstrapExecutionProofV1,
    envelope: &OpenVerifyEnvelope,
) {
    replace_open_verify_envelope(&mut proof.proof, envelope);
}

fn sample_full_bootstrap_circuit_artifacts() -> BfvFullBootstrapCircuitArtifactBundleV1 {
    BfvFullBootstrapCircuitArtifactBundleV1 {
        coefficient_to_slot_key: b"soracloud-full-bootstrap-coeff-to-slot".to_vec(),
        slot_to_coefficient_key: b"soracloud-full-bootstrap-slot-to-coeff".to_vec(),
        blind_rotation_key: b"soracloud-full-bootstrap-blind-rotation".to_vec(),
        sample_extraction_key: b"soracloud-full-bootstrap-sample-extraction".to_vec(),
        accumulator: b"soracloud-full-bootstrap-accumulator".to_vec(),
        proof_public_input_schema: b"soracloud-full-bootstrap-proof-schema".to_vec(),
        arithmetic_air_constraint_system: b"soracloud-full-bootstrap-arithmetic-air".to_vec(),
        prover_key: b"soracloud-full-bootstrap-prover-key".to_vec(),
        verifier_key: b"soracloud-full-bootstrap-verifier-key".to_vec(),
    }
}

fn valid_full_bootstrap_linear_transform_artifact_payload(
    params: &BfvParameters,
    role: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1,
) -> Vec<u8> {
    let transform = iroha_crypto::fhe_bfv::BfvFullBootstrapLinearTransformV1 {
        input_slot_count: params.polynomial_degree,
        output_slot_count: params.polynomial_degree,
        diagonals: vec![
            iroha_crypto::fhe_bfv::BfvFullBootstrapLinearTransformDiagonalV1 {
                rotation_steps: 0,
                plaintext: iroha_crypto::fhe_bfv::encode_packed_plaintext_slots(
                    params,
                    &vec![1; usize::from(params.polynomial_degree)],
                )
                .expect("encode identity packed-slot mask"),
            },
        ],
    };
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_linear_transform_artifact_v1(
        params, 1, role, &transform,
    )
    .expect("encode valid full-bootstrap linear transform artifact")
}

fn valid_full_bootstrap_accumulator_artifact_payload(params: &BfvParameters) -> Vec<u8> {
    let accumulator = iroha_crypto::fhe_bfv::BfvFullBootstrapAccumulatorV1 {
        slot_count: params.polynomial_degree,
        test_vector: iroha_crypto::fhe_bfv::encode_packed_plaintext_slots(
            params,
            &vec![1; usize::from(params.polynomial_degree)],
        )
        .expect("encode full-bootstrap accumulator test vector"),
    };
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_accumulator_artifact_v1(
        params,
        1,
        &accumulator,
    )
    .expect("encode valid full-bootstrap accumulator artifact")
}

fn valid_full_bootstrap_sample_extraction_switch_key_artifact_payload(
    params: &BfvParameters,
    secret_key: &iroha_crypto::fhe_bfv::BfvSecretKey,
) -> Vec<u8> {
    let sample_extraction = iroha_crypto::fhe_bfv::BfvFullBootstrapSampleExtractionV1 {
        source_slot_count: params.polynomial_degree,
        source_ciphertext_component_count: 2,
        extracted_coefficient_index: 0,
        output_ciphertext_component_count: 2,
    };
    let switch_key =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_sample_extraction_switch_key_from_seed_v1(
            params,
            secret_key,
            sample_extraction,
            b"torii-full-bootstrap-valid-sample-switch-artifact",
        )
        .expect("build valid full-bootstrap sample switch key");
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_sample_extraction_switch_key_artifact_v1(
        params,
        1,
        &switch_key,
    )
    .expect("encode valid full-bootstrap sample switch-key artifact")
}

fn valid_full_bootstrap_blind_rotation_artifact_payload(
    params: &BfvParameters,
    accumulator_digest: Hash,
) -> Vec<u8> {
    let blind_rotation =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_blind_rotation_key_for_packed_left_rotation_v1(
            params,
            accumulator_digest,
            1,
        )
        .expect("build valid full-bootstrap blind-rotation key");
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_blind_rotation_artifact_v1(
        params,
        1,
        &blind_rotation,
    )
    .expect("encode valid full-bootstrap blind-rotation artifact")
}

fn valid_full_bootstrap_proof_public_input_schema_artifact_payload(
    params: &BfvParameters,
) -> Vec<u8> {
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_proof_public_input_schema_artifact_v1(
        params,
        1,
        &iroha_crypto::fhe_bfv::bfv_full_bootstrap_proof_public_input_schema_v1(),
    )
    .expect("encode valid full-bootstrap proof public-input schema artifact")
}

fn valid_full_bootstrap_proof_key_artifact_payload(
    params: &BfvParameters,
    role: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1,
    key: &iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1,
) -> Vec<u8> {
    iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_proof_key_artifact_v1(params, 1, role, key)
        .expect("encode valid full-bootstrap proof key artifact")
}

fn valid_full_bootstrap_circuit_artifacts() -> BfvFullBootstrapCircuitArtifactBundleV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, _public_key, _relinearization_key) = iroha_crypto::fhe_bfv::keygen_from_seed(
        &params,
        b"torii-valid-full-bootstrap-artifact-keygen",
    )
    .expect("valid full-bootstrap artifact keygen");
    let accumulator = valid_full_bootstrap_accumulator_artifact_payload(&params);
    let accumulator_digest = Hash::new(&accumulator);
    let proof_public_input_schema =
        valid_full_bootstrap_proof_public_input_schema_artifact_payload(&params);
    let proof_public_input_schema_digest = Hash::new(&proof_public_input_schema);
    let arithmetic_air_constraint_system =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_arithmetic_air_constraint_system_artifact_v1(
            &params,
            1,
            &iroha_crypto::fhe_bfv::bfv_full_bootstrap_arithmetic_air_constraint_system_material_v1(),
        )
        .expect("encode valid full-bootstrap arithmetic AIR constraint-system artifact");
    let coefficient_to_slot_key = valid_full_bootstrap_linear_transform_artifact_payload(
        &params,
        iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::CoefficientToSlotKey,
    );
    let slot_to_coefficient_key = valid_full_bootstrap_linear_transform_artifact_payload(
        &params,
        iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::SlotToCoefficientKey,
    );
    let blind_rotation_key =
        valid_full_bootstrap_blind_rotation_artifact_payload(&params, accumulator_digest);
    let sample_extraction_key =
        valid_full_bootstrap_sample_extraction_switch_key_artifact_payload(&params, &secret_key);
    let evaluator_artifact_set_digest =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_evaluator_artifact_set_digest_v1(
            &params,
            1,
            &coefficient_to_slot_key,
            &slot_to_coefficient_key,
            &blind_rotation_key,
            &sample_extraction_key,
            &accumulator,
            &proof_public_input_schema,
            &arithmetic_air_constraint_system,
        )
        .expect("derive valid full-bootstrap evaluator artifact-set digest");
    let prover_key_material =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1(
            iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect("valid native full-bootstrap prover-key material");
    let verifier_key_material =
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_v1(
            iroha_data_model::soracloud::SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
        )
        .expect("valid native full-bootstrap verifier-key material");
    let (prover_key, verifier_key) =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_proof_key_pair_from_key_material_v1(
            &params,
            1,
            proof_public_input_schema_digest,
            evaluator_artifact_set_digest,
            &prover_key_material,
            &verifier_key_material,
        )
        .expect("valid full-bootstrap proof-key pair");
    BfvFullBootstrapCircuitArtifactBundleV1 {
        coefficient_to_slot_key,
        slot_to_coefficient_key,
        blind_rotation_key,
        sample_extraction_key,
        accumulator,
        proof_public_input_schema,
        arithmetic_air_constraint_system,
        prover_key: valid_full_bootstrap_proof_key_artifact_payload(
            &params,
            iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
            &prover_key,
        ),
        verifier_key: valid_full_bootstrap_proof_key_artifact_payload(
            &params,
            iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            &verifier_key,
        ),
    }
}

fn full_bootstrap_proof_key_artifact_with_stale_material_commitment(
    params: &BfvParameters,
    role: iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1,
    artifact: &[u8],
    stale_commitment_domain: &[u8],
) -> (Vec<u8>, Hash) {
    let artifact_payload = norito::decode_from_bytes::<
        iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactPayloadV1,
    >(artifact)
    .expect("decode valid full-bootstrap proof-key artifact envelope");
    let mut key = norito::decode_from_bytes::<iroha_crypto::fhe_bfv::BfvFullBootstrapProofKeyV1>(
        &artifact_payload.payload,
    )
    .expect("decode valid full-bootstrap proof-key payload");
    let proof_key_pair_commitment = key.proof_key_pair_commitment;
    key.key_material_commitment = Hash::new(stale_commitment_domain);
    (
        iroha_crypto::fhe_bfv::encode_bfv_full_bootstrap_circuit_artifact_payload_v1(
            params,
            1,
            role,
            &norito::to_bytes(&key).expect("encode stale proof-key payload"),
        )
        .expect("encode stale proof-key artifact envelope"),
        proof_key_pair_commitment,
    )
}

fn sample_full_bootstrap_material_for_artifacts(
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitMaterialV1 {
    let params = ram_lfe_bfv_parameters_v1();
    let prover_key_material_commitment =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_proof_key_material_commitment_from_artifact_v1(
            &params,
            1,
            iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::ProverKey,
            &artifacts.prover_key,
        )
        .unwrap_or_else(|_| {
            Hash::new(b"torii-malformed-full-bootstrap-prover-key-material-commitment")
        });
    let verifier_key_material_commitment =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_proof_key_material_commitment_from_artifact_v1(
            &params,
            1,
            iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitArtifactRoleV1::VerifierKey,
            &artifacts.verifier_key,
        )
        .unwrap_or_else(|_| {
            Hash::new(b"torii-malformed-full-bootstrap-verifier-key-material-commitment")
        });
    let proof_key_pair_commitment =
        iroha_crypto::fhe_bfv::bfv_full_bootstrap_proof_key_pair_commitment_from_artifacts_v1(
            &params,
            1,
            &artifacts.prover_key,
            &artifacts.verifier_key,
        )
        .unwrap_or_else(|_| Hash::new(b"torii-malformed-full-bootstrap-proof-key-pair-commitment"));
    iroha_crypto::fhe_bfv::BfvFullBootstrapCircuitMaterialV1 {
        circuit_id: iroha_crypto::fhe_bfv::BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(),
        parameter_digest: iroha_crypto::fhe_bfv::registered_bfv_parameter_digest(&params)
            .expect("registered BFV parameter digest"),
        rns_modulus_chain_digest: iroha_crypto::fhe_bfv::registered_bfv_rns_modulus_chain_digest(
            &params,
        )
        .expect("registered BFV RNS digest"),
        key_switch_decomposition_chain_digest:
            iroha_crypto::fhe_bfv::registered_bfv_key_switch_decomposition_chain_digest(&params)
                .expect("registered BFV decomposition digest"),
        centered_scale_round_source_chain_digest:
            iroha_crypto::fhe_bfv::registered_bfv_centered_scale_round_source_chain_digest(&params)
                .expect("registered BFV centered-scale source-chain digest"),
        coefficient_to_slot_key_digest: Hash::new(&artifacts.coefficient_to_slot_key),
        slot_to_coefficient_key_digest: Hash::new(&artifacts.slot_to_coefficient_key),
        blind_rotation_key_digest: Hash::new(&artifacts.blind_rotation_key),
        sample_extraction_key_digest: Hash::new(&artifacts.sample_extraction_key),
        accumulator_digest: Hash::new(&artifacts.accumulator),
        proof_public_input_schema_digest: Hash::new(&artifacts.proof_public_input_schema),
        arithmetic_air_constraint_system_artifact_digest: Hash::new(
            &artifacts.arithmetic_air_constraint_system,
        ),
        prover_key_digest: Hash::new(&artifacts.prover_key),
        prover_key_material_commitment,
        verifier_key_digest: Hash::new(&artifacts.verifier_key),
        verifier_key_material_commitment,
        proof_key_pair_commitment,
        max_bootstrap_depth: 1,
    }
}

fn fixture_full_bootstrap_evaluation_key_bundle(
    artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
) -> BfvEvaluationKeyBundle {
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, _relinearization_key) =
        iroha_crypto::fhe_bfv::keygen_from_seed(&params, b"torii-soracloud-fhe-preflight-keygen")
            .expect("fixture BFV keygen");
    let material = sample_full_bootstrap_material_for_artifacts(artifacts);
    let mut evaluation_keys = fixture_bfv_evaluation_key_bundle();
    evaluation_keys.bootstrap_key = Some(
        iroha_crypto::fhe_bfv::full_bootstrap_key_from_material_v1(
            &params,
            &public_key,
            "torii-soracloud-fhe-preflight-full-bootstrap",
            material,
        )
        .expect("fixture full-bootstrap key"),
    );
    evaluation_keys
}

fn fixture_decryption_authority_policy() -> DecryptionAuthorityPolicyV1 {
    load_json(&workspace_fixture(
        "fixtures/soracloud/decryption_authority_policy_v1.json",
    ))
}

fn fixture_decryption_request() -> DecryptionRequestV1 {
    load_json(&workspace_fixture(
        "fixtures/soracloud/decryption_request_v1.json",
    ))
}

fn fixture_ciphertext_query_spec() -> CiphertextQuerySpecV1 {
    load_json(&workspace_fixture(
        "fixtures/soracloud/ciphertext_query_spec_v1.json",
    ))
}

fn hf_shared_lease_asset_definition() -> AssetDefinitionId {
    AssetDefinitionId::from_uuid_bytes([
        0x2f, 0x17, 0xc7, 0x24, 0x66, 0xf8, 0x4a, 0x4b, 0xb8, 0xa8, 0xe2, 0x48, 0x84, 0xfd, 0xcd,
        0x2f,
    ])
    .expect("valid asset definition")
}

fn signed_bundle_request(
    bundle: SoraDeploymentBundleV1,
    key_pair: &KeyPair,
) -> SignedBundleRequest {
    let initial_service_configs = BTreeMap::new();
    let initial_service_secrets = BTreeMap::new();
    let payload = encode_bundle_signature_payload(
        &bundle,
        &initial_service_configs,
        &initial_service_secrets,
    )
    .expect("encode bundle payload");
    let signature = checked_test_signature(key_pair.private_key(), &payload);
    SignedBundleRequest {
        bundle,
        initial_service_configs,
        initial_service_secrets,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_rollback_request(
    service_name: &str,
    target_version: Option<&str>,
    key_pair: &KeyPair,
) -> SignedRollbackRequest {
    let payload = RollbackPayload {
        service_name: service_name.to_string(),
        target_version: target_version.map(ToOwned::to_owned),
    };
    let encoded = encode_rollback_signature_payload(&payload).expect("encode rollback payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedRollbackRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn verified_request_headers(account: &AccountId, signer: &PublicKey) -> axum::http::HeaderMap {
    verified_request_headers_with_signers(account, signer, std::slice::from_ref(signer))
}

fn verified_request_headers_with_signers(
    account: &AccountId,
    signer: &PublicKey,
    verified_signers: &[PublicKey],
) -> axum::http::HeaderMap {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        VERIFIED_ACCOUNT_HEADER,
        axum::http::HeaderValue::from_bytes(account.to_string().as_bytes())
            .expect("valid utf-8 account header"),
    );
    headers.insert(
        VERIFIED_SIGNER_HEADER,
        signer.to_string().parse().expect("valid signer header"),
    );
    headers.insert(
        VERIFIED_SIGNERS_HEADER,
        BASE64_STANDARD
            .encode(norito::to_bytes(&verified_signers.to_vec()).expect("encode signers"))
            .parse()
            .expect("valid signer-set header"),
    );
    headers
}

fn test_soracloud_mutation_signer(key_pair: &KeyPair) -> SoracloudMutationSigner {
    SoracloudMutationSigner {
        authority: AccountId::new(key_pair.public_key().clone()),
        request_signer: key_pair.public_key().clone(),
    }
}

fn signed_generated_service_provenance(
    bundle: &SoraDeploymentBundleV1,
    key_pair: &KeyPair,
) -> ManifestProvenance {
    let payload = encode_bundle_signature_payload(bundle, &BTreeMap::new(), &BTreeMap::new())
        .expect("bundle payload");
    ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_test_signature(key_pair.private_key(), &payload),
    }
}

fn signed_generated_apartment_provenance(
    manifest: &AgentApartmentManifestV1,
    key_pair: &KeyPair,
) -> ManifestProvenance {
    let payload = encode_agent_deploy_provenance_payload(
        manifest.clone(),
        HF_GENERATED_AGENT_LEASE_TICKS,
        Some(HF_GENERATED_AGENT_AUTONOMY_BUDGET_UNITS),
    )
    .expect("agent deploy payload");
    ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_test_signature(key_pair.private_key(), &payload),
    }
}

fn fixture_agent_run_record(
    apartment_name: &str,
    run_id: &str,
    approved_sequence: u64,
    process_generation: u64,
) -> SoraAgentAutonomyRunRecordV1 {
    let artifact_hash = "hash:artifact#1".to_owned();
    let provenance_hash = Some("hash:prov#1".to_owned());
    let budget_units = 25;
    let run_label = "nightly".to_owned();
    let workflow_input_json = Some("{\"inputs\":\"nightly\"}".to_owned());
    let request_commitment = iroha_data_model::soracloud::derive_agent_autonomy_request_commitment(
        apartment_name,
        &artifact_hash,
        provenance_hash.as_deref(),
        budget_units,
        run_id,
        &run_label,
        workflow_input_json.as_deref(),
        process_generation,
    );
    SoraAgentAutonomyRunRecordV1 {
        run_id: run_id.to_owned(),
        artifact_hash,
        provenance_hash,
        budget_units,
        run_label,
        workflow_input_json,
        approved_process_generation: process_generation,
        request_commitment,
        approved_sequence,
    }
}

fn fixture_agent_apartment_record(
    manifest: AgentApartmentManifestV1,
    run: SoraAgentAutonomyRunRecordV1,
    process_generation: u64,
) -> SoraAgentApartmentRecordV1 {
    SoraAgentApartmentRecordV1 {
        schema_version: iroha_data_model::soracloud::SORA_AGENT_APARTMENT_RECORD_VERSION_V1,
        manifest_hash: Hash::new(Encode::encode(&manifest)),
        manifest,
        status: SoraAgentRuntimeStatusV1::Running,
        deployed_sequence: 1,
        lease_started_sequence: 1,
        lease_expires_sequence: 100,
        last_renewed_sequence: 1,
        restart_count: 0,
        last_restart_sequence: None,
        last_restart_reason: None,
        process_generation,
        process_started_sequence: 1,
        last_active_sequence: run.approved_sequence,
        last_checkpoint_sequence: None,
        checkpoint_count: 0,
        persistent_state: SoraAgentPersistentStateV1 {
            total_bytes: 0,
            key_sizes: BTreeMap::new(),
        },
        revoked_policy_capabilities: BTreeSet::new(),
        pending_wallet_requests: BTreeMap::new(),
        wallet_daily_spend: BTreeMap::new(),
        mailbox_queue: Vec::new(),
        autonomy_budget_ceiling_units: 100,
        autonomy_budget_remaining_units: 75,
        artifact_allowlist: BTreeMap::new(),
        autonomy_run_history: vec![run],
    }
}

fn fixture_autonomy_approval_event(
    apartment_name: &str,
    manifest_hash: Hash,
    signer: &KeyPair,
    run: &SoraAgentAutonomyRunRecordV1,
) -> SoraAgentApartmentAuditEventV1 {
    SoraAgentApartmentAuditEventV1 {
        schema_version: SORA_AGENT_APARTMENT_AUDIT_EVENT_VERSION_V1,
        sequence: run.approved_sequence,
        action: SoraAgentApartmentActionV1::AutonomyRunApproved,
        apartment_name: apartment_name.parse().expect("valid apartment name"),
        status: SoraAgentRuntimeStatusV1::Running,
        lease_expires_sequence: 100,
        manifest_hash,
        restart_count: 0,
        signer: signer.public_key().clone(),
        request_id: Some(run.run_id.clone()),
        asset_definition: None,
        amount: None,
        capability: None,
        reason: None,
        from_apartment: None,
        to_apartment: None,
        channel: None,
        payload_hash: None,
        artifact_hash: Some(run.artifact_hash.clone()),
        provenance_hash: run.provenance_hash.clone(),
        run_id: Some(run.run_id.clone()),
        run_label: Some(run.run_label.clone()),
        budget_units: Some(run.budget_units),
        service_name: None,
        service_version: None,
        handler_name: None,
        result_commitment: None,
        runtime_receipt_id: None,
        journal_artifact_hash: None,
        checkpoint_artifact_hash: None,
        succeeded: None,
    }
}

fn attach_test_runtime(app: &mut SharedAppState, state_dir: PathBuf) {
    Arc::get_mut(app)
        .expect("unique app state")
        .soracloud_runtime = Some(Arc::new(TestHfRuntimeHandle {
        snapshot: SoracloudRuntimeSnapshot::default(),
        state_dir,
    }));
}

fn seed_domain_name_lease(
    world: &mut iroha_core::state::World,
    owner: &AccountId,
    domain_id: &iroha_data_model::domain::DomainId,
) {
    let selector = iroha_core::sns::selector_for_domain(domain_id).expect("domain selector");
    let address =
        iroha_data_model::account::AccountAddress::from_account_id(owner).expect("address");
    let record = NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        iroha_core::sns::record_storage_key(&selector),
        Encode::encode(&record),
    );
}

#[test]
fn signed_mutation_request_matcher_targets_only_soracloud_posts() {
    assert!(requires_signed_mutation_request(
        &axum::http::Method::POST,
        "/v1/soracloud/deploy",
    ));
    assert!(!requires_signed_mutation_request(
        &axum::http::Method::GET,
        "/v1/soracloud/deploy",
    ));
    assert!(!requires_signed_mutation_request(
        &axum::http::Method::POST,
        "/v1/zk/attachments",
    ));
}

#[test]
fn signed_mutation_request_rejects_inline_signing_material() {
    let key_pair = checked_test_keypair(0x60);
    let request = signed_rollback_request("inline-secret-test", None, &key_pair);
    let mut payload = norito::json::Map::new();
    payload.insert(
        "service_name".to_owned(),
        norito::json::Value::from(request.payload.service_name),
    );
    payload.insert("target_version".to_owned(), norito::json::Value::Null);
    let mut fields = norito::json::Map::new();
    fields.insert("payload".to_owned(), norito::json::Value::Object(payload));
    fields.insert(
        "provenance".to_owned(),
        norito::json::to_value(&request.provenance).expect("serialize valid request provenance"),
    );
    fields.insert(
        "authority".to_owned(),
        norito::json::Value::from("inline-authority-is-forbidden"),
    );

    let error =
        norito::json::from_value::<SignedRollbackRequest>(norito::json::Value::Object(fields))
            .expect_err("inline signing material must be rejected during decoding");

    assert!(
        error.to_string().contains("unknown field `authority`"),
        "unexpected inline-authority rejection: {error}"
    );
}

#[test]
fn soracloud_post_requests_reject_inline_signing_fields_during_decode() {
    macro_rules! assert_rejects_inline_signing_fields {
        ($($request:ty),+ $(,)?) => {
            $(
                for field in ["authority", "private_key"] {
                    let json = format!(r#"{{"{field}":"must-not-cross-torii"}}"#);
                    let error = norito::json::from_str::<$request>(&json)
                        .expect_err("retired inline signing field must fail JSON admission");
                    let message = error.to_string();
                    assert!(
                        message.contains("unknown field") && message.contains(field),
                        "{} admitted retired field `{field}`: {message}",
                        stringify!($request),
                    );
                }
            )+
        };
    }

    assert_rejects_inline_signing_fields!(
        SignedBundleRequest,
        SignedAppInfraRequest,
        SignedRollbackRequest,
        SignedStateMutationRequest,
        SignedServiceConfigSetRequest,
        SignedServiceConfigDeleteRequest,
        SignedServiceSecretSetRequest,
        SignedServiceSecretDeleteRequest,
        SignedRolloutAdvanceRequest,
        SignedAgentDeployRequest,
        SignedAgentLeaseRenewRequest,
        SignedHfDeployRequest,
        SignedHfLeaseLeaveRequest,
        SignedHfLeaseRenewRequest,
        SignedModelHostAdvertiseRequest,
        SignedModelHostHeartbeatRequest,
        SignedModelHostWithdrawRequest,
        SignedAgentRestartRequest,
        SignedAgentPolicyRevokeRequest,
        SignedAgentWalletSpendRequest,
        SignedAgentWalletApproveRequest,
        SignedAgentMessageSendRequest,
        SignedAgentMessageAckRequest,
        SignedAgentArtifactAllowRequest,
        SignedAgentAutonomyRunRequest,
        SignedFheJobRunRequest,
        SignedTrainingJobStartRequest,
        SignedTrainingJobCheckpointRequest,
        SignedTrainingJobRetryRequest,
        SignedModelWeightRegisterRequest,
        SignedModelWeightPromoteRequest,
        SignedModelWeightRollbackRequest,
        SignedModelArtifactRegisterRequest,
        SignedUploadedModelRegisterRequest,
        SignedDecryptionRequest,
        SignedCiphertextQueryRequest,
        PrivateUploadedModelExecuteRequest,
        AgentAutonomyFinalizeRequest,
    );
}

#[test]
fn require_soracloud_mutation_signer_derives_authority_from_verified_headers() {
    let key_pair = checked_test_keypair(0x60);
    let account = AccountId::new(key_pair.public_key().clone());
    let headers = verified_request_headers(&account, key_pair.public_key());
    let provenance = ManifestProvenance {
        signer: key_pair.public_key().clone(),
        signature: checked_test_signature(key_pair.private_key(), b"mutation"),
    };

    let signer = require_soracloud_mutation_signer(&headers, &provenance)
        .expect("verified headers and matching provenance must identify the mutation signer");
    assert_eq!(signer.authority, account);
    assert_eq!(signer.request_signer, provenance.signer);
}

#[test]
fn app_infra_request_rejects_inline_signing_fields_in_nested_service_bundles() {
    for field in ["authority", "private_key"] {
        let json = format!(r#"{{"deploy_services":[{{"{field}":"must-not-cross-torii"}}]}}"#);
        let error = norito::json::from_str::<SignedAppInfraRequest>(&json)
            .expect_err("nested service bundle signing material must fail JSON admission");
        let message = error.to_string();
        assert!(
            message.contains("unknown field") && message.contains(field),
            "nested retired field `{field}` was not rejected: {message}"
        );
    }
}

#[test]
fn require_soracloud_mutation_signer_binds_provenance_to_request_signer() {
    let request_keypair = checked_test_keypair(0x61);
    let provenance_keypair = checked_test_keypair(0x62);
    let account = AccountId::new(request_keypair.public_key().clone());
    let headers = verified_request_headers(&account, request_keypair.public_key());
    let provenance = ManifestProvenance {
        signer: provenance_keypair.public_key().clone(),
        signature: checked_test_signature(provenance_keypair.private_key(), b"mutation"),
    };

    let error = match require_soracloud_mutation_signer(&headers, &provenance) {
        Ok(_) => panic!("provenance signer mismatch must be rejected"),
        Err(error) => error,
    };

    assert_eq!(error.status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn require_soracloud_mutation_signer_accepts_multisig_member_provenance() {
    let primary_request_keypair = checked_test_keypair(0x63);
    let provenance_keypair = checked_test_keypair(0x64);
    let account = AccountId::new(primary_request_keypair.public_key().clone());
    let headers = verified_request_headers_with_signers(
        &account,
        primary_request_keypair.public_key(),
        &[
            primary_request_keypair.public_key().clone(),
            provenance_keypair.public_key().clone(),
        ],
    );
    let provenance = ManifestProvenance {
        signer: provenance_keypair.public_key().clone(),
        signature: checked_test_signature(provenance_keypair.private_key(), b"mutation"),
    };

    let signer = require_soracloud_mutation_signer(&headers, &provenance)
        .expect("multisig member provenance must be accepted");
    assert_eq!(signer.authority, account);
    assert_eq!(signer.request_signer, provenance.signer);
}

#[test]
fn control_plane_snapshot_uses_authoritative_soracloud_state() -> Result<(), eyre::Report> {
    use iroha_core::{smartcontracts::Execute, state::World};
    use iroha_data_model::block::BlockHeader;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let wonderland: iroha_data_model::domain::DomainId =
            DomainId::try_new("wonderland", "universal")?;
        let mut world = World::default();
        seed_domain_name_lease(&mut world, &SAMPLE_GENESIS_ACCOUNT_ID, &wonderland);
        let app = mk_app_state_for_tests_with_world(world);
        let block_header = BlockHeader {
            height: NonZeroU64::new(1).expect("non-zero block height"),
            prev_block_hash: None,
            merkle_root: None,
            result_merkle_root: None,
            da_proof_policies_hash: None,
            da_commitments_hash: None,
            da_pin_intents_hash: None,
            prev_roster_evidence_hash: None,
            npos_effects_hash: None,
            sccp_commitment_root: None,
            execution_context_hash: None,
            creation_time_ms: 0,
            view_change_index: 0,
            confidential_features: None,
        };
        let mut state_block = app.state.block(block_header);
        let mut stx = state_block.transaction();
        Register::domain(Domain::new(wonderland.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        Register::account(Account::new(ALICE_ID.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        Grant::account_permission(
            Permission::new("CanManageSoracloud".into(), Json::new(())),
            ALICE_ID.clone(),
        )
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;

        let mut bundle = fixture_bundle("1.0.0");
        bundle.container.required_config_names = vec!["ui/theme".to_string()];
        bundle.container.config_exports = vec![
            SoraConfigExportV1 {
                config_name: "ui/theme".to_string(),
                target: iroha_data_model::soracloud::SoraConfigExportTargetV1::Env(
                    "UI_THEME_JSON".to_string(),
                ),
            },
            SoraConfigExportV1 {
                config_name: "ui/theme".to_string(),
                target: iroha_data_model::soracloud::SoraConfigExportTargetV1::File(
                    "runtime/ui/theme.json".to_string(),
                ),
            },
        ];
        bundle.service.container.manifest_hash = bundle.container_manifest_hash();
        let initial_service_configs = BTreeMap::from([(
            "ui/theme".to_string(),
            Json::from(norito::json!({
                "accent": "citrus",
                "mode": "light",
            })),
        )]);
        let provenance = {
            let payload = encode_bundle_signature_payload(
                &bundle,
                &initial_service_configs,
                &BTreeMap::new(),
            )
            .expect("encode bundle payload");
            ManifestProvenance {
                signer: ALICE_ID.expect_single_signatory().clone(),
                signature: checked_test_signature(
                    iroha_test_samples::ALICE_KEYPAIR.private_key(),
                    &payload,
                ),
            }
        };
        isi::soracloud::DeploySoracloudService {
            bundle,
            initial_service_configs,
            initial_service_secrets: BTreeMap::new(),
            provenance,
        }
        .execute(&ALICE_ID, &mut stx)?;
        stx.apply();
        state_block.commit()?;

        let snapshot = control_plane_snapshot(&app, Some("web_portal"), 10)?;
        assert_eq!(snapshot.service_count, 1);
        assert_eq!(snapshot.audit_event_count, 1);
        assert_eq!(snapshot.services[0].current_version, "1.0.0");
        assert_eq!(
            snapshot.services[0]
                .latest_revision
                .as_ref()
                .expect("latest revision")
                .signed_by,
            ALICE_ID.expect_single_signatory().to_string()
        );
        assert_eq!(
            snapshot.services[0]
                .latest_revision
                .as_ref()
                .expect("latest revision")
                .config_exports
                .len(),
            2
        );
        assert_eq!(snapshot.recent_audit_events.len(), 1);
        Ok(())
    })
}

#[test]
fn error_chain_message_includes_nested_validation_details() {
    let error = iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
        iroha_data_model::ValidationFail::InstructionFailed(
            iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(
                iroha_data_model::isi::error::InvalidParameterError::SmartContract(
                    "resources.cpu_millis exceeds SCR cap".to_owned(),
                ),
            ),
        ),
    );
    let message = transaction_rejection_message(&error);
    assert!(message.contains("Validation failed"));
    assert!(message.contains("Instruction execution failed"));
    assert!(message.contains("Invalid instruction parameter"));
    assert!(message.contains("resources.cpu_millis exceeds SCR cap"));
}

#[test]
fn admit_scr_host_bundle_rejects_over_cap_cpu() {
    let mut bundle = fixture_bundle("1.0.0");
    bundle.container.resources.cpu_millis = NonZeroU32::new(64_001).expect("non-zero cpu");
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    let error = admit_scr_host_bundle(&bundle).expect_err("SCR over-cap cpu should fail");
    assert!(
        error
            .message
            .contains("container.resources.cpu_millis exceeds SCR cap")
    );
}

#[tokio::test]
async fn resolve_public_local_read_route_uses_authoritative_service_route_state() {
    use iroha_core::state::World;

    let mut world = World::new();
    let bundle = fixture_bundle("2026.02.0");
    insert_default_service_fixture(&mut world, &bundle);
    let app = mk_app_state_for_tests_with_world(world);

    let assets = resolve_public_local_read_route(&app, "portal.sora:443", "/app/assets")
        .expect("asset route");
    assert_eq!(assets.service_name, "web_portal");
    assert_eq!(assets.service_version, "2026.02.0");
    assert_eq!(assets.handler_name, "assets");
    assert_eq!(assets.handler_class, SoracloudLocalReadKind::Asset);
    assert_eq!(assets.handler_path, "/");

    let query = resolve_public_local_read_route(&app, "portal.sora", "/app/query/stats")
        .expect("query route");
    assert_eq!(query.handler_name, "query");
    assert_eq!(query.handler_class, SoracloudLocalReadKind::Query);
    assert_eq!(query.handler_path, "/stats");

    assert!(
        resolve_public_local_read_route(&app, "portal.sora", "/app/private/update").is_none(),
        "replicated write handlers must not resolve through the local read fast path"
    );
    assert!(
        resolve_public_local_read_route(&app, "wrong.sora", "/app/assets").is_none(),
        "host matching must stay authoritative"
    );
}

#[tokio::test]
async fn resolve_public_route_projects_http_service_inrous() {
    use iroha_core::state::World;

    let mut world = World::new();
    let mut bundle = fixture_bundle("2026.04.0");
    bundle.container.runtime = iroha_data_model::soracloud::SoraContainerRuntimeV1::Inrou;
    bundle.service.execution_plane =
        iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService;
    bundle.service.state_bindings.clear();
    bundle.service.handlers.clear();
    let deployment = service_deployment_fixture(&bundle, Some(active_service_lease(100)));
    insert_service_fixture(&mut world, &bundle, deployment);
    let app = mk_app_state_for_tests_with_world(world);

    let route_match = resolve_public_route(&app, "portal.sora", "GET", "/app/v1/health")
        .expect("http service route");
    match route_match {
        PublicRouteMatch::HostedHttp(route_match) => {
            assert_eq!(route_match.service_name, "web_portal");
            assert_eq!(route_match.service_version, "2026.04.0");
            assert_eq!(route_match.request_path, "/v1/health");
        }
        other => panic!("expected hosted-http route, got {other:?}"),
    }

    assert!(
        resolve_public_route(&app, "wrong.sora", "GET", "/app/v1/health").is_none(),
        "host matching must stay authoritative for hosted http services"
    );
}

#[tokio::test]
async fn resolve_public_route_splits_hosted_live_search_from_vault_handlers() {
    use iroha_core::state::World;
    use iroha_data_model::soracloud::SoraMailboxContractV1;

    let mut world = World::new();

    let mut live_bundle = fixture_bundle("2026.04.0");
    live_bundle.service.service_name = "travel_ops_live".parse().expect("service name");
    live_bundle.container.runtime = iroha_data_model::soracloud::SoraContainerRuntimeV1::Inrou;
    live_bundle.service.execution_plane =
        iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService;
    live_bundle.service.route = Some(SoraRouteTargetV1 {
        host: "travel.sora".to_owned(),
        path_prefix: "/api/v1".to_owned(),
        service_port: NonZeroU16::new(8787).expect("nonzero literal"),
        visibility: SoraRouteVisibilityV1::Public,
        tls_mode: SoraTlsModeV1::Required,
    });
    live_bundle.service.state_bindings.clear();
    live_bundle.service.handlers.clear();

    let mut vault_bundle = fixture_bundle("2026.04.0");
    vault_bundle.service.service_name = "travel_ops_vault".parse().expect("service name");
    vault_bundle.service.route = Some(SoraRouteTargetV1 {
        host: "travel.sora".to_owned(),
        path_prefix: "/api".to_owned(),
        service_port: NonZeroU16::new(8788).expect("nonzero literal"),
        visibility: SoraRouteVisibilityV1::Public,
        tls_mode: SoraTlsModeV1::Required,
    });
    vault_bundle.service.handlers = vec![
        SoraServiceHandlerV1 {
            handler_name: "auth_me".parse().expect("handler"),
            class: SoraServiceHandlerClassV1::Query,
            entrypoint: "serve_auth_me".to_owned(),
            route_path: Some("/auth/me".to_owned()),
            certified_response: SoraCertifiedResponsePolicyV1::AuditReceipt,
            mailbox: None,
        },
        SoraServiceHandlerV1 {
            handler_name: "saved_searches_get".parse().expect("handler"),
            class: SoraServiceHandlerClassV1::Query,
            entrypoint: "serve_saved_searches".to_owned(),
            route_path: Some("/v1/user/saved-searches".to_owned()),
            certified_response: SoraCertifiedResponsePolicyV1::AuditReceipt,
            mailbox: None,
        },
        SoraServiceHandlerV1 {
            handler_name: "saved_searches_put".parse().expect("handler"),
            class: SoraServiceHandlerClassV1::PrivateUpdate,
            entrypoint: "store_saved_search".to_owned(),
            route_path: Some("/v1/user/saved-searches".to_owned()),
            certified_response: SoraCertifiedResponsePolicyV1::None,
            mailbox: Some(SoraMailboxContractV1 {
                queue_name: "private_updates".parse().expect("queue"),
                max_pending_messages: NonZeroU32::new(128).expect("pending"),
                max_message_bytes: NonZeroU64::new(131_072).expect("bytes"),
                retention_blocks: NonZeroU32::new(64).expect("retention"),
            }),
        },
    ];

    for bundle in [live_bundle.clone(), vault_bundle.clone()] {
        let service_lease = (bundle.service.execution_plane
            == iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService)
            .then(|| active_service_lease(100));
        let deployment = service_deployment_fixture(&bundle, service_lease);
        insert_service_fixture(&mut world, &bundle, deployment);
    }

    let app = mk_app_state_for_tests_with_world(world);

    let live_route = resolve_public_route(&app, "travel.sora", "POST", "/api/v1/search")
        .expect("hosted live route");
    match live_route {
        PublicRouteMatch::HostedHttp(route_match) => {
            assert_eq!(route_match.service_name, "travel_ops_live");
            assert_eq!(route_match.request_path, "/search");
        }
        other => panic!("expected hosted-http live route, got {other:?}"),
    }

    let auth_route =
        resolve_public_route(&app, "travel.sora", "GET", "/api/auth/me").expect("auth route");
    match auth_route {
        PublicRouteMatch::LocalRead(route_match) => {
            assert_eq!(route_match.handler_name, "auth_me");
        }
        other => panic!("expected local-read auth route, got {other:?}"),
    }

    let saved_search_route =
        resolve_public_route(&app, "travel.sora", "GET", "/api/v1/user/saved-searches")
            .expect("saved searches route");
    match saved_search_route {
        PublicRouteMatch::LocalRead(route_match) => {
            assert_eq!(route_match.handler_name, "saved_searches_get");
        }
        other => panic!("expected local-read saved searches route, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_public_route_rejects_http_service_with_expired_lease() {
    use iroha_core::state::World;

    let mut world = World::new();
    let mut bundle = fixture_bundle("2026.04.1");
    bundle.container.runtime = iroha_data_model::soracloud::SoraContainerRuntimeV1::Inrou;
    bundle.service.execution_plane =
        iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService;
    bundle.service.state_bindings.clear();
    bundle.service.handlers.clear();
    let deployment = service_deployment_fixture(&bundle, Some(active_service_lease(0)));
    insert_service_fixture(&mut world, &bundle, deployment);
    let app = mk_app_state_for_tests_with_world(world);

    assert!(
        resolve_public_route(&app, "portal.sora", "GET", "/app/v1/health").is_none(),
        "expired hosted leases must fail closed before proxy routing"
    );
}

#[tokio::test]
async fn resolve_public_route_projects_ordered_mailbox_handlers() {
    use iroha_core::state::World;

    let mut world = World::new();
    let bundle = fixture_bundle("2026.02.0");
    insert_default_service_fixture(&mut world, &bundle);
    let app = mk_app_state_for_tests_with_world(world);

    let route_match = resolve_public_route(&app, "portal.sora", "POST", "/app/update/search")
        .expect("ordered mailbox route");
    match route_match {
        PublicRouteMatch::OrderedMailbox(route_match) => {
            assert_eq!(route_match.service_name, "web_portal");
            assert_eq!(route_match.service_version, "2026.02.0");
            assert_eq!(route_match.handler_name, "update");
            assert_eq!(route_match.handler_class, SoraServiceHandlerClassV1::Update);
            assert_eq!(route_match.handler_path, "/search");
        }
        other => panic!("expected ordered-mailbox route, got {other:?}"),
    }

    let private_route =
        resolve_public_route(&app, "portal.sora", "POST", "/app/private/update/vault")
            .expect("private ordered mailbox route");
    match private_route {
        PublicRouteMatch::OrderedMailbox(route_match) => {
            assert_eq!(route_match.handler_name, "private_update");
            assert_eq!(
                route_match.handler_class,
                SoraServiceHandlerClassV1::PrivateUpdate
            );
            assert_eq!(route_match.handler_path, "/vault");
        }
        other => panic!("expected private ordered-mailbox route, got {other:?}"),
    }
}

#[tokio::test]
async fn resolve_public_route_prefers_handler_class_for_http_method() {
    use iroha_core::state::World;
    use iroha_data_model::soracloud::SoraMailboxContractV1;

    let mut world = World::new();
    let mut bundle = fixture_bundle("2026.03.0");
    bundle.service.handlers = vec![
        SoraServiceHandlerV1 {
            handler_name: "preferences_get".parse().expect("handler"),
            class: SoraServiceHandlerClassV1::Query,
            entrypoint: "serve_user_preferences".to_owned(),
            route_path: Some("/v1/user/preferences".to_owned()),
            certified_response: SoraCertifiedResponsePolicyV1::AuditReceipt,
            mailbox: None,
        },
        SoraServiceHandlerV1 {
            handler_name: "preferences_put".parse().expect("handler"),
            class: SoraServiceHandlerClassV1::PrivateUpdate,
            entrypoint: "store_user_preferences".to_owned(),
            route_path: Some("/v1/user/preferences".to_owned()),
            certified_response: SoraCertifiedResponsePolicyV1::None,
            mailbox: Some(SoraMailboxContractV1 {
                queue_name: "private_updates".parse().expect("queue"),
                max_pending_messages: std::num::NonZeroU32::new(128).expect("pending"),
                max_message_bytes: std::num::NonZeroU64::new(131_072).expect("bytes"),
                retention_blocks: std::num::NonZeroU32::new(64).expect("retention"),
            }),
        },
    ];
    insert_default_service_fixture(&mut world, &bundle);
    let app = mk_app_state_for_tests_with_world(world);

    let get_route = resolve_public_route(&app, "portal.sora", "GET", "/app/v1/user/preferences")
        .expect("query route");
    match get_route {
        PublicRouteMatch::LocalRead(route_match) => {
            assert_eq!(route_match.handler_name, "preferences_get");
            assert_eq!(route_match.handler_class, SoracloudLocalReadKind::Query);
        }
        other => panic!("expected query route, got {other:?}"),
    }

    let put_route = resolve_public_route(&app, "portal.sora", "PUT", "/app/v1/user/preferences")
        .expect("private update route");
    match put_route {
        PublicRouteMatch::OrderedMailbox(route_match) => {
            assert_eq!(route_match.handler_name, "preferences_put");
            assert_eq!(
                route_match.handler_class,
                SoraServiceHandlerClassV1::PrivateUpdate
            );
        }
        other => panic!("expected private update route, got {other:?}"),
    }
}

#[test]
fn authoritative_ciphertext_query_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle("1.0.0");
        let service_name = bundle.service.service_name.clone();
        let binding_name: Name = "patient_records".parse()?;
        let state_key = "/state/health/patient-1".to_string();
        let governance_tx_hash = Hash::new(b"gov-state");
        insert_default_service_fixture(&mut world, &bundle);
        world
            .soracloud_service_audit_events_mut_for_testing()
            .insert(
                1,
                SoraServiceAuditEventV1 {
                    schema_version:
                        iroha_data_model::soracloud::SORA_SERVICE_AUDIT_EVENT_VERSION_V1,
                    sequence: 1,
                    action: SoraServiceLifecycleActionV1::StateMutation,
                    service_name: service_name.clone(),
                    from_version: None,
                    to_version: bundle.service.service_version.clone(),
                    service_manifest_hash: bundle.service_manifest_hash(),
                    container_manifest_hash: bundle.container_manifest_hash(),
                    governance_tx_hash: Some(governance_tx_hash),
                    binding_name: Some(binding_name.clone()),
                    state_key: Some(state_key.clone()),
                    config_name: None,
                    secret_name: None,
                    rollout_handle: None,
                    policy_name: None,
                    policy_snapshot_hash: None,
                    jurisdiction_tag: None,
                    consent_evidence_hash: None,
                    break_glass: None,
                    break_glass_reason: None,
                    signer: checked_test_keypair(0x70).public_key().clone(),
                },
            );
        world
            .soracloud_service_state_entries_mut_for_testing()
            .insert(
                (
                    service_name.as_ref().to_owned(),
                    binding_name.as_ref().to_owned(),
                    state_key.clone(),
                ),
                SoraServiceStateEntryV1 {
                    schema_version:
                        iroha_data_model::soracloud::SORA_SERVICE_STATE_ENTRY_VERSION_V1,
                    service_name: service_name.clone(),
                    service_version: bundle.service.service_version.clone(),
                    binding_name: binding_name.clone(),
                    state_key: state_key.clone(),
                    encryption: SoraStateEncryptionV1::FheCiphertext,
                    payload: b"ciphertext".to_vec(),
                    payload_bytes: NonZeroU64::new(10).expect("nonzero"),
                    payload_commitment: Hash::new(b"ciphertext"),
                    fhe_public_key_digest: None,
                    fhe_residual_multiple_bound: None,
                    fhe_bound_mode: None,
                    last_update_sequence: 1,
                    governance_tx_hash,
                    source_action: SoraServiceLifecycleActionV1::StateMutation,
                },
            );

        let query_signer = checked_test_keypair(0x71);
        let app = mk_app_state_for_tests_with_world(world);
        let response = authoritative_ciphertext_query_response(
            &app,
            signed_ciphertext_query_request(fixture_ciphertext_query_spec(), &query_signer),
        )
        .map_err(|err| eyre::eyre!("authoritative ciphertext query failed: {err:?}"))?;
        assert_eq!(response.action, SoracloudAction::CiphertextQuery);
        assert_eq!(response.response.result_count, 1);
        assert_eq!(
            response.response.results[0].ciphertext_commitment,
            Hash::new(b"ciphertext")
        );
        assert_eq!(
            response.response.results[0]
                .proof
                .as_ref()
                .expect("inclusion proof")
                .event_sequence,
            1
        );
        Ok(())
    })
}

#[test]
fn authoritative_health_compliance_report_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle("1.0.0");
        let service_name = bundle.service.service_name.clone();
        let policy = fixture_decryption_authority_policy();
        let policy_snapshot_hash = Hash::new(Encode::encode(&policy));
        insert_default_service_fixture(&mut world, &bundle);
        for (sequence, state_key, break_glass, consent_evidence_hash) in [
            (
                2,
                "/state/health/patient-1",
                false,
                Some(Hash::new(b"consent-1")),
            ),
            (3, "/state/health/patient-2", true, None),
        ] {
            world
                .soracloud_service_audit_events_mut_for_testing()
                .insert(
                    sequence,
                    SoraServiceAuditEventV1 {
                        schema_version:
                            iroha_data_model::soracloud::SORA_SERVICE_AUDIT_EVENT_VERSION_V1,
                        sequence,
                        action: SoraServiceLifecycleActionV1::DecryptionRequest,
                        service_name: service_name.clone(),
                        from_version: None,
                        to_version: bundle.service.service_version.clone(),
                        service_manifest_hash: bundle.service_manifest_hash(),
                        container_manifest_hash: bundle.container_manifest_hash(),
                        governance_tx_hash: Some(Hash::new(Encode::encode(&(
                            "gov-health",
                            sequence,
                        )))),
                        binding_name: Some("patient_records".parse()?),
                        state_key: Some(state_key.to_string()),
                        config_name: None,
                        secret_name: None,
                        rollout_handle: None,
                        policy_name: Some(policy.policy_name.clone()),
                        policy_snapshot_hash: Some(policy_snapshot_hash),
                        jurisdiction_tag: Some(policy.jurisdiction_tag.clone()),
                        consent_evidence_hash,
                        break_glass: Some(break_glass),
                        break_glass_reason: break_glass.then(|| "emergency override".to_string()),
                        signer: checked_test_keypair(0x70u8.wrapping_add(sequence as u8))
                            .public_key()
                            .clone(),
                    },
                );
        }

        let app = mk_app_state_for_tests_with_world(world);
        let report = authoritative_health_compliance_report(
            &app,
            Some(service_name.as_ref()),
            Some("us_hipaa"),
            20,
        )
        .map_err(|err| eyre::eyre!("authoritative health report failed: {err:?}"))?;
        assert_eq!(report.total_access_events, 2);
        assert_eq!(report.break_glass_events, 1);
        assert_eq!(report.non_break_glass_events, 1);
        assert_eq!(report.consent_evidence_present_events, 1);
        assert_eq!(report.consent_evidence_coverage_bps, 5_000);
        assert_eq!(report.recent_access_events.len(), 2);
        assert!(
            report
                .data_flow_attestations
                .iter()
                .any(|entry| entry.binding_name == "patient_records"),
            "expected authoritative data-flow attestation"
        );
        assert_eq!(report.policy_diff_history.len(), 1);
        assert_eq!(
            report.policy_diff_history[0].policy_snapshot_hash,
            policy_snapshot_hash
        );
        Ok(())
    })
}

#[tokio::test]
async fn health_compliance_report_rate_limit_keys_transport_remote_when_internal_header_missing() {
    let mut app = mk_app_state_for_tests_with_world(Default::default());
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .rate_limiter = crate::limits::RateLimiter::new(Some(1), Some(1));

    let first = handle_health_compliance_report(
        State(app.clone()),
        HeaderMap::new(),
        axum::extract::ConnectInfo(std::net::SocketAddr::from(([198, 51, 100, 20], 0))),
        NoritoQuery(HealthComplianceReportQuery::default()),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK);

    let second = handle_health_compliance_report(
        State(app),
        HeaderMap::new(),
        axum::extract::ConnectInfo(std::net::SocketAddr::from(([198, 51, 100, 21], 0))),
        NoritoQuery(HealthComplianceReportQuery::default()),
    )
    .await;
    assert_eq!(second.status(), StatusCode::OK);
}

#[test]
fn authoritative_training_job_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle_with_training("1.0.0", true);
        let service_name = bundle.service.service_name.clone();
        insert_default_service_fixture(&mut world, &bundle);
        world.soracloud_training_jobs_mut_for_testing().insert(
            (service_name.as_ref().to_owned(), "job-1".to_string()),
            iroha_data_model::soracloud::SoraTrainingJobRecordV1 {
                schema_version: iroha_data_model::soracloud::SORA_TRAINING_JOB_RECORD_VERSION_V1,
                service_name: service_name.clone(),
                service_version: bundle.service.service_version.clone(),
                model_name: "vision_model".to_string(),
                job_id: "job-1".to_string(),
                status: iroha_data_model::soracloud::SoraTrainingJobStatusV1::Completed,
                worker_group_size: 4,
                target_steps: 100,
                completed_steps: 100,
                checkpoint_interval_steps: 20,
                last_checkpoint_step: Some(100),
                checkpoint_count: 5,
                retry_count: 1,
                max_retries: 3,
                step_compute_units: 50,
                compute_budget_units: 40_000,
                compute_consumed_units: 20_000,
                storage_budget_bytes: 8_192,
                storage_consumed_bytes: 4_096,
                latest_metrics_hash: Some(Hash::new(b"metrics")),
                last_failure_reason: None,
                created_sequence: 1,
                updated_sequence: 5,
            },
        );

        let app = mk_app_state_for_tests_with_world(world);
        let response = authoritative_training_job_status_response(&app, "web_portal", "job-1")
            .map_err(|err| {
                eyre::eyre!("authoritative training job status query failed: {err:?}")
            })?;
        assert_eq!(response.job.job_id, "job-1");
        assert_eq!(response.job.status, TrainingJobStatus::Completed);
        assert_eq!(response.job.compute_remaining_units, 20_000);
        Ok(())
    })
}

#[test]
fn authoritative_service_config_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle("1.0.0");
        let config_value = norito::json!({
            "theme": "dark",
            "max_connections": 32
        });
        let mut deployment = service_deployment_fixture(&bundle, None);
        deployment.config_generation = 4;
        deployment.service_configs.insert(
            "ui/theme".to_string(),
            SoraServiceConfigEntryV1 {
                schema_version: iroha_data_model::soracloud::SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
                config_name: "ui/theme".to_string(),
                value_hash: Hash::new(
                    norito::json::to_vec(&config_value).expect("config json should encode"),
                ),
                value_json: Json::from(config_value.clone()),
                last_update_sequence: 12,
            },
        );
        insert_service_fixture(&mut world, &bundle, deployment);

        let app = mk_app_state_for_tests_with_world(world);
        let response =
            authoritative_service_config_status_response(&app, "web_portal", Some("ui/theme"))
                .map_err(|err| {
                    eyre::eyre!("authoritative service config status query failed: {err:?}")
                })?;
        assert_eq!(response.service_name, "web_portal");
        assert_eq!(response.current_version, "1.0.0");
        assert_eq!(response.config_generation, 4);
        assert_eq!(response.config_entry_count, 1);
        assert_eq!(response.configs[0].config_name, "ui/theme");
        assert_eq!(response.configs[0].value_json, config_value);
        assert_eq!(response.configs[0].last_update_sequence, 12);
        Ok(())
    })
}
