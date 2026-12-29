use super::*;
use base64::Engine as _;
use iroha_data_model::{
    metadata::Metadata,
    prelude as dm,
    sorafs::capacity::{CapacityDeclarationRecord, CapacityTelemetryRecord, ProviderId},
};
use norito::to_bytes;
use sorafs_manifest::{
    StakePointer,
    capacity::{CapacityDeclarationV1, ChunkerCommitmentV1, PricingScheduleV1},
    por::{
        AUDIT_VERDICT_VERSION_V1, AuditOutcomeV1, AuditVerdictV1, POR_CHALLENGE_VERSION_V1,
        POR_PROOF_VERSION_V1, PorChallengeV1, PorProofSampleV1, PorProofV1, PorReportIsoWeek,
        derive_challenge_id, derive_challenge_seed,
    },
};
use sorafs_node::config::StorageConfig;
use tempfile::TempDir;
fn checked_capacity_keypair(seed: u8) -> iroha_crypto::KeyPair {
    checked_routing_fixture_keypair(
        seed,
        iroha_crypto::Algorithm::Ed25519,
        "capacity test fixture",
    )
}
fn sample_capacity_declaration() -> CapacityDeclarationV1 {
    CapacityDeclarationV1 {
        version: 1,
        provider_id: [0x11; 32],
        stake: StakePointer {
            pool_id: [0xAA; 32],
            stake_amount: "1".parse().unwrap(),
        },
        committed_capacity_gib: 1_024,
        chunker_commitments: vec![ChunkerCommitmentV1 {
            profile_id: "sorafs.sf1@1.0.0".to_owned(),
            profile_aliases: None,
            committed_gib: 1_024,
            capability_refs: Vec::new(),
        }],
        lane_commitments: Vec::new(),
        pricing: Some(PricingScheduleV1 {
            currency: "sora".to_owned(),
            rate_per_gib_hour_milliu: 5_000,
            min_commitment_hours: Some(24),
            notes: None,
        }),
        valid_from: 1_700_000_000,
        valid_until: 1_700_086_400,
        metadata: Vec::new(),
    }
}
fn sample_capacity_declaration_record() -> CapacityDeclarationRecord {
    let declaration = sample_capacity_declaration();
    CapacityDeclarationRecord::new(
        ProviderId::new(declaration.provider_id),
        to_bytes(&declaration).unwrap(),
        declaration.committed_capacity_gib,
        42,
        50,
        75,
        Metadata::default(),
    )
}
fn sample_capacity_telemetry_record() -> CapacityTelemetryRecord {
    CapacityTelemetryRecord::new(
        ProviderId::new([0x11; 32]),
        100,
        120,
        1_024,
        1_000,
        980,
        10,
        9,
        9_500,
        9_200,
        512 * 1_048_576,
        20,
        1,
        30,
        2,
    )
    .with_nonce(120)
}
fn signed_capacity_transaction(
    chain_id: &ChainId,
    authority_key: &iroha_crypto::KeyPair,
    signing_key: &iroha_crypto::KeyPair,
    instructions: impl IntoIterator<Item = dm::InstructionBox>,
) -> SignedTransaction {
    dm::TransactionBuilder::new(
        chain_id.clone(),
        dm::AccountId::new(authority_key.public_key().clone()).into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(signing_key.private_key())
}
fn signed_capacity_declaration_transaction(
    chain_id: &ChainId,
    key_pair: &iroha_crypto::KeyPair,
    record: CapacityDeclarationRecord,
) -> SignedTransaction {
    signed_capacity_transaction(
        chain_id,
        key_pair,
        key_pair,
        [dm::InstructionBox::from(
            iroha_data_model::isi::sorafs::RegisterCapacityDeclaration::new(record),
        )],
    )
}
fn signed_capacity_telemetry_transaction(
    chain_id: &ChainId,
    key_pair: &iroha_crypto::KeyPair,
    record: CapacityTelemetryRecord,
) -> SignedTransaction {
    signed_capacity_transaction(
        chain_id,
        key_pair,
        key_pair,
        [dm::InstructionBox::from(
            iroha_data_model::isi::sorafs::RecordCapacityTelemetry::new(record),
        )],
    )
}
fn capacity_validation_code(error: Error) -> &'static str {
    match error {
        Error::AppQueryValidation { code, .. } => code,
        other => panic!("expected capacity validation error, got {other:?}"),
    }
}
fn sample_por_artifacts() -> (PorChallengeV1, PorProofV1, AuditVerdictV1) {
    use ed25519_dalek::{Signer as _, SigningKey};
    let descriptor = sorafs_manifest::chunker_registry::default_descriptor();
    let chunker_handle = format!(
        "{}.{}@{}",
        descriptor.namespace, descriptor.name, descriptor.semver
    );
    let manifest_digest = [0xB2; 32];
    let provider_id = [0xC3; 32];
    let epoch_id = 222;
    let drand_round = 333;
    let drand_randomness = [0xDD; 32];
    let vrf_output = [0xEE; 32];
    let seed = derive_challenge_seed(
        &drand_randomness,
        Some(&vrf_output),
        &manifest_digest,
        epoch_id,
    );
    let challenge_id =
        derive_challenge_id(&seed, &manifest_digest, &provider_id, epoch_id, drand_round);
    let challenge = PorChallengeV1 {
        version: POR_CHALLENGE_VERSION_V1,
        challenge_id,
        manifest_digest,
        provider_id,
        epoch_id,
        drand_round,
        drand_randomness,
        drand_signature: [0xF1; 48],
        vrf_output: Some(vrf_output),
        vrf_proof: Some(iroha_crypto::vrf::VrfProof::SigInG1([0xF2; 48])),
        forced: false,
        chunking_profile: chunker_handle,
        seed,
        sample_tier: 1,
        sample_count: 1,
        sample_indices: vec![0],
        issued_at: 1_700_000_000,
        deadline_at: 1_700_000_600,
    };
    let provider_key = SigningKey::from_bytes(&[0x44; 32]);
    let mut proof = PorProofV1 {
        version: POR_PROOF_VERSION_V1,
        challenge_id: challenge.challenge_id,
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        samples: vec![PorProofSampleV1 {
            sample_index: 0,
            chunk_offset: 0,
            chunk_size: 65_536,
            chunk_digest: [0x11; 32],
            leaf_digest: [0x22; 32],
        }],
        auth_path: vec![[0x33; 32]],
        signature: sorafs_manifest::provider_advert::AdvertSignature {
            algorithm: sorafs_manifest::provider_advert::SignatureAlgorithm::Ed25519,
            public_key: provider_key.verifying_key().to_bytes().to_vec(),
            signature: vec![0; 64],
        },
        submitted_at: 1_700_000_100,
    };
    let proof_payload = proof.signature_payload_bytes().unwrap();
    proof.signature.signature = provider_key.sign(&proof_payload).to_bytes().to_vec();
    let auditor_key = SigningKey::from_bytes(&[0x66; 32]);
    let mut verdict = AuditVerdictV1 {
        version: AUDIT_VERDICT_VERSION_V1,
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        challenge_id: challenge.challenge_id,
        proof_digest: Some(proof.proof_digest()),
        outcome: AuditOutcomeV1::Success,
        failure_reason: None,
        decided_at: 1_700_000_200,
        auditor_signatures: vec![sorafs_manifest::provider_advert::AdvertSignature {
            algorithm: sorafs_manifest::provider_advert::SignatureAlgorithm::Ed25519,
            public_key: auditor_key.verifying_key().to_bytes().to_vec(),
            signature: vec![0; 64],
        }],
        metadata: Vec::new(),
    };
    let verdict_payload = verdict.signature_payload_bytes().unwrap();
    verdict.auditor_signatures[0].signature =
        auditor_key.sign(&verdict_payload).to_bytes().to_vec();
    (challenge, proof, verdict)
}
pub(super) fn build_por_challenge(
    salt: u8,
    provider_id: [u8; 32],
    epoch_id: u64,
    issued_at: u64,
) -> PorChallengeV1 {
    let descriptor = sorafs_manifest::chunker_registry::default_descriptor();
    let chunker_handle = format!(
        "{}.{}@{}",
        descriptor.namespace, descriptor.name, descriptor.semver
    );
    let manifest_digest = [salt; 32];
    let drand_randomness = [salt.wrapping_add(1); 32];
    let vrf_output = [salt.wrapping_add(2); 32];
    let drand_round = epoch_id + u64::from(salt);
    let seed = derive_challenge_seed(
        &drand_randomness,
        Some(&vrf_output),
        &manifest_digest,
        epoch_id,
    );
    let challenge_id =
        derive_challenge_id(&seed, &manifest_digest, &provider_id, epoch_id, drand_round);
    PorChallengeV1 {
        version: POR_CHALLENGE_VERSION_V1,
        challenge_id,
        manifest_digest,
        provider_id,
        epoch_id,
        drand_round,
        drand_randomness,
        drand_signature: [salt.wrapping_add(3); 48],
        vrf_output: Some(vrf_output),
        vrf_proof: Some(iroha_crypto::vrf::VrfProof::SigInG1(
            [salt.wrapping_add(4); 48],
        )),
        forced: false,
        chunking_profile: chunker_handle,
        seed,
        sample_tier: 1,
        sample_count: 1,
        sample_indices: vec![0],
        issued_at,
        deadline_at: issued_at + 600,
    }
}
fn test_state_components() -> (
    Arc<CoreState>,
    Arc<iroha_core::queue::Queue>,
    Arc<ChainId>,
    MaybeTelemetry,
) {
    let kura = iroha_core::kura::Kura::blank_kura_for_testing();
    let query = iroha_core::query::store::LiveQueryStore::start_test();
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        iroha_core::state::World::default(),
        kura,
        query,
    ));
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let queue = Arc::new(iroha_core::queue::Queue::from_config(queue_cfg, events));
    let chain_id: Arc<ChainId> = Arc::new("chain".parse().unwrap());
    #[cfg(feature = "telemetry")]
    let telemetry = MaybeTelemetry::for_tests();
    #[cfg(not(feature = "telemetry"))]
    let telemetry = MaybeTelemetry::disabled();
    (state, queue, chain_id, telemetry)
}
fn seed_capacity_declaration(node: &sorafs_node::NodeHandle) {
    let declaration = sample_capacity_declaration();
    let payload = to_bytes(&declaration).unwrap();
    let record = CapacityDeclarationRecord::new(
        ProviderId::new(declaration.provider_id),
        payload,
        declaration.committed_capacity_gib,
        1,
        declaration.valid_from,
        declaration.valid_until,
        Metadata::default(),
    );
    node.reconcile_finalized_capacity(
        sorafs_node::capacity::CapacityFinalizedCursorV1 {
            height: 1,
            block_hash: [0xA1; 32],
        },
        sorafs_node::capacity::CapacityReconcileModeV1::FullRebuild,
        record.provider_id,
        Some(&record),
        &[],
    )
    .unwrap();
}
fn sorafs_node_with_temp_storage() -> (sorafs_node::NodeHandle, TempDir) {
    let temp_dir = tempfile::tempdir().unwrap();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_dir.path().join("storage"))
        .build();
    (sorafs_node::NodeHandle::new(cfg), temp_dir)
}
#[tokio::test]
async fn transaction_signature_limit_rejects_and_records_metrics() {
    let (state, queue, chain_id, telemetry) = test_state_components();
    #[cfg(feature = "telemetry")]
    let before = telemetry.metrics().await.torii_signature_limit_total.get();
    let signers: Vec<_> = (0_u8..17)
        .map(|offset| checked_capacity_keypair(0x80 + offset))
        .collect();
    let members = signers
        .iter()
        .map(|kp| dm::MultisigMember::new(kp.public_key().clone(), 1).unwrap())
        .collect::<Vec<_>>();
    let policy = dm::MultisigPolicy::new(1, members).unwrap();
    let authority = dm::AccountId::new_multisig(policy);
    let tx = dm::TransactionBuilder::new(
        (*chain_id).clone(),
        authority.into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([dm::Log::new(dm::Level::INFO, "too many signatures".into())])
    .sign_multisig(signers.iter().map(iroha_crypto::KeyPair::private_key));
    let result = handle_transaction_with_metrics(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        tx,
        telemetry.clone(),
        iroha_torii_shared::uri::TRANSACTION,
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::AcceptTransaction(
            AcceptTransactionFail::TransactionLimit(_)
        ))
    ));
    #[cfg(feature = "telemetry")]
    {
        let after = telemetry.metrics().await.torii_signature_limit_total.get();
        assert_eq!(after, before + 1);
    }
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn capacity_declaration_handler_queues_caller_signed_transaction() {
    let (state, queue, chain_id, telemetry) = test_state_components();
    let kp = checked_capacity_keypair(0x91);
    let transaction = signed_capacity_declaration_transaction(
        chain_id.as_ref(),
        &kp,
        sample_capacity_declaration_record(),
    );
    let expected_hash = transaction.hash();
    let quotas = Arc::new(SorafsQuotaEnforcer::unlimited());
    let resp = handle_post_sorafs_register_capacity_declaration(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        telemetry,
        quotas,
        transaction,
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let v: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    let expected_provider = hex::encode([0x11; 32]);
    assert_eq!(
        v.get("provider_id_hex")
            .and_then(norito::json::Value::as_str),
        Some(expected_provider.as_str())
    );
    assert_eq!(
        v.get("registered_epoch")
            .and_then(norito::json::Value::as_u64),
        Some(42)
    );
    let mut guards = Vec::new();
    queue.get_transactions_for_block(
        &state.view(),
        std::num::NonZeroUsize::new(1).unwrap(),
        &mut guards,
    );
    assert!(
        guards
            .iter()
            .any(|accepted| accepted.as_ref().hash() == expected_hash)
    );
}
#[test]
fn capacity_declaration_signed_envelope_rejects_chain_signature_and_instruction_substitution() {
    let chain_id = ChainId::from("chain");
    let wrong_chain = ChainId::from("other-chain");
    let authority = checked_capacity_keypair(0xA1);
    let attacker = checked_capacity_keypair(0xA2);
    let wrong_chain_transaction = signed_capacity_declaration_transaction(
        &wrong_chain,
        &authority,
        sample_capacity_declaration_record(),
    );
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &wrong_chain_transaction)
                .unwrap_err()
        ),
        "sorafs_capacity_declaration_transaction_chain_mismatch"
    );
    let forged_transaction = signed_capacity_transaction(
        &chain_id,
        &authority,
        &attacker,
        [dm::InstructionBox::from(
            iroha_data_model::isi::sorafs::RegisterCapacityDeclaration::new(
                sample_capacity_declaration_record(),
            ),
        )],
    );
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &forged_transaction)
                .unwrap_err()
        ),
        "sorafs_capacity_declaration_transaction_signature_invalid"
    );
    let no_instructions =
        signed_capacity_transaction(&chain_id, &authority, &authority, std::iter::empty());
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &no_instructions)
                .unwrap_err()
        ),
        "sorafs_capacity_declaration_transaction_instruction_count_invalid"
    );
    let multiple = signed_capacity_transaction(
        &chain_id,
        &authority,
        &authority,
        [
            dm::InstructionBox::from(
                iroha_data_model::isi::sorafs::RegisterCapacityDeclaration::new(
                    sample_capacity_declaration_record(),
                ),
            ),
            dm::InstructionBox::from(dm::Log::new(dm::Level::INFO, "extra".into())),
        ],
    );
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &multiple).unwrap_err()
        ),
        "sorafs_capacity_declaration_transaction_instruction_count_invalid"
    );
    let wrong_instruction = signed_capacity_transaction(
        &chain_id,
        &authority,
        &authority,
        [dm::InstructionBox::from(dm::Log::new(
            dm::Level::INFO,
            "substituted".into(),
        ))],
    );
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &wrong_instruction)
                .unwrap_err()
        ),
        "sorafs_capacity_declaration_transaction_instruction_invalid"
    );
}
#[test]
fn capacity_quota_subject_is_bound_to_transaction_authority() {
    let chain_id = ChainId::from("chain");
    let authority = checked_capacity_keypair(0xB1);
    let other = checked_capacity_keypair(0xB2);
    let declaration = signed_capacity_declaration_transaction(
        &chain_id,
        &authority,
        sample_capacity_declaration_record(),
    );
    let telemetry = signed_capacity_telemetry_transaction(
        &chain_id,
        &authority,
        sample_capacity_telemetry_record(),
    );
    let other_declaration = signed_capacity_declaration_transaction(
        &chain_id,
        &other,
        sample_capacity_declaration_record(),
    );
    assert_eq!(
        sorafs_transaction_quota_subject(&declaration),
        sorafs_transaction_quota_subject(&telemetry)
    );
    assert_ne!(
        sorafs_transaction_quota_subject(&declaration),
        sorafs_transaction_quota_subject(&other_declaration)
    );
}
#[test]
fn capacity_declaration_rejects_noncanonical_bounded_and_mismatched_records() {
    let chain_id = ChainId::from("chain");
    let key_pair = checked_capacity_keypair(0xA3);
    let mut trailing = sample_capacity_declaration_record();
    trailing.declaration.push(0);
    let transaction = signed_capacity_declaration_transaction(&chain_id, &key_pair, trailing);
    let code = capacity_validation_code(
        validate_sorafs_capacity_declaration_transaction(&chain_id, &transaction).unwrap_err(),
    );
    assert!(matches!(
        code,
        "sorafs_capacity_declaration_payload_decode_failed"
            | "sorafs_capacity_declaration_payload_noncanonical"
    ));
    let mut oversized = sample_capacity_declaration_record();
    oversized.declaration = vec![0xA5; SORAFS_CAPACITY_DECLARATION_PAYLOAD_MAX_BYTES + 1];
    let transaction = signed_capacity_declaration_transaction(&chain_id, &key_pair, oversized);
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &transaction).unwrap_err()
        ),
        "sorafs_capacity_declaration_payload_size_invalid"
    );
    let mut provider_mismatch = sample_capacity_declaration_record();
    provider_mismatch.provider_id = ProviderId::new([0xFE; 32]);
    let transaction =
        signed_capacity_declaration_transaction(&chain_id, &key_pair, provider_mismatch);
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &transaction).unwrap_err()
        ),
        "sorafs_capacity_declaration_record_mismatch"
    );
    let mut capacity_mismatch = sample_capacity_declaration_record();
    capacity_mismatch.committed_capacity_gib += 1;
    let transaction =
        signed_capacity_declaration_transaction(&chain_id, &key_pair, capacity_mismatch);
    assert_eq!(
        capacity_validation_code(
            validate_sorafs_capacity_declaration_transaction(&chain_id, &transaction).unwrap_err()
        ),
        "sorafs_capacity_declaration_record_mismatch"
    );
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn capacity_telemetry_handler_queues_caller_signed_record() {
    let (state, queue, chain_id, telemetry) = test_state_components();
    let quotas = Arc::new(SorafsQuotaEnforcer::unlimited());
    let provider_hex = hex::encode([0x11; 32]);
    let kp = checked_capacity_keypair(0x95);
    let transaction = signed_capacity_telemetry_transaction(
        chain_id.as_ref(),
        &kp,
        sample_capacity_telemetry_record(),
    );
    let resp = handle_post_sorafs_record_capacity_telemetry(
        chain_id,
        queue,
        state,
        telemetry,
        quotas,
        transaction,
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let v: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(
        v.get("provider_id_hex")
            .and_then(norito::json::Value::as_str),
        Some(provider_hex.as_str())
    );
    assert_eq!(
        v.get("window_start_epoch")
            .and_then(norito::json::Value::as_u64),
        Some(100)
    );
}
#[tokio::test]
async fn capacity_mutation_replay_is_rejected_by_the_transaction_queue() {
    let (state, queue, chain_id, telemetry) = test_state_components();
    let key_pair = checked_capacity_keypair(0x97);
    let transaction = signed_capacity_telemetry_transaction(
        chain_id.as_ref(),
        &key_pair,
        sample_capacity_telemetry_record(),
    );
    let quotas = Arc::new(SorafsQuotaEnforcer::unlimited());
    handle_post_sorafs_record_capacity_telemetry(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        telemetry.clone(),
        Arc::clone(&quotas),
        transaction.clone(),
    )
    .await
    .unwrap();
    validate_sorafs_capacity_telemetry_transaction(chain_id.as_ref(), &transaction).unwrap();
    assert!(
        handle_post_sorafs_record_capacity_telemetry(
            chain_id,
            queue,
            state,
            telemetry,
            quotas,
            transaction,
        )
        .await
        .is_err()
    );
}
#[test]
fn capacity_telemetry_rejects_invalid_accounting_and_replay_nonce() {
    let chain_id = ChainId::from("chain");
    let kp = checked_capacity_keypair(0x96);
    let mut invalid_records = Vec::new();
    let mut invalid = sample_capacity_telemetry_record();
    invalid.window_start_epoch = invalid.window_end_epoch + 1;
    invalid_records.push(invalid);
    let mut invalid = sample_capacity_telemetry_record();
    invalid.effective_gib = invalid.declared_gib + 1;
    invalid_records.push(invalid);
    let mut invalid = sample_capacity_telemetry_record();
    invalid.utilised_gib = invalid.effective_gib + 1;
    invalid_records.push(invalid);
    let mut invalid = sample_capacity_telemetry_record();
    invalid.orders_completed = invalid.orders_issued + 1;
    invalid_records.push(invalid);
    let mut invalid = sample_capacity_telemetry_record();
    invalid.uptime_bps = 10_001;
    invalid_records.push(invalid);
    let mut invalid = sample_capacity_telemetry_record();
    invalid.pdp_failures = invalid.pdp_challenges + 1;
    invalid_records.push(invalid);
    let mut invalid = sample_capacity_telemetry_record();
    invalid.potr_breaches = invalid.potr_windows + 1;
    invalid_records.push(invalid);
    for record in invalid_records {
        let transaction = signed_capacity_telemetry_transaction(&chain_id, &kp, record);
        assert_eq!(
            capacity_validation_code(
                validate_sorafs_capacity_telemetry_transaction(&chain_id, &transaction)
                    .unwrap_err()
            ),
            "sorafs_capacity_telemetry_record_invalid"
        );
    }
    for invalid_nonce in [0, 119, 121] {
        let mut record = sample_capacity_telemetry_record();
        record.nonce = invalid_nonce;
        let transaction = signed_capacity_telemetry_transaction(&chain_id, &kp, record);
        assert_eq!(
            capacity_validation_code(
                validate_sorafs_capacity_telemetry_transaction(&chain_id, &transaction)
                    .unwrap_err()
            ),
            "sorafs_capacity_telemetry_nonce_invalid"
        );
    }
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn por_handlers_record_pipeline() {
    #[derive(Debug)]
    struct TestPorRepairHandoff;
    impl sorafs_node::PorRepairHandoff for TestPorRepairHandoff {
        fn enqueue_failed_por_repair(
            &self,
            intent: &sorafs_node::PorFailedRepairIntentV1,
        ) -> Result<[u8; 32], sorafs_node::PorRepairHandoffError> {
            Ok(intent.repair_task_id())
        }
    }
    let (_state, _queue, _chain_id, telemetry) = test_state_components();
    let (node, _dir) = sorafs_node_with_temp_storage();
    let por_coordinator = Arc::new(sorafs::PorCoordinator::new());
    seed_capacity_declaration(&node);
    let (challenge, proof, verdict) = sample_por_artifacts();
    let quotas = Arc::new(SorafsQuotaEnforcer::unlimited());
    let provider_signer =
        PublicKey::from_bytes(Algorithm::Ed25519, proof.signature.public_key.as_slice()).unwrap();
    let auditor_signer = PublicKey::from_bytes(
        Algorithm::Ed25519,
        verdict.auditor_signatures[0].public_key.as_slice(),
    )
    .unwrap();
    let trusted_auditor_keys = vec![verdict.auditor_signatures[0].public_key.clone()];
    por_coordinator.record_challenge(&challenge).unwrap();
    node.record_por_challenge(&challenge).unwrap();
    let proof_resp = handle_post_sorafs_record_por_proof(
        telemetry.clone(),
        node.clone(),
        quotas.clone(),
        por_coordinator.clone(),
        proof.clone(),
        provider_signer,
        proof.signature.public_key.clone(),
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(proof_resp.status(), axum::http::StatusCode::OK);
    let verdict_resp = handle_post_sorafs_record_por_verdict(
        telemetry,
        node.clone(),
        quotas.clone(),
        por_coordinator.clone(),
        verdict,
        auditor_signer,
        trusted_auditor_keys,
        1,
        &TestPorRepairHandoff,
    )
    .await
    .unwrap()
    .into_response();
    assert_eq!(verdict_resp.status(), axum::http::StatusCode::OK);
    let bytes = http_body_util::BodyExt::collect(verdict_resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let value: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(
        value.get("status").and_then(Value::as_str),
        Some("accepted")
    );
    let snapshot = node.metering_snapshot();
    assert_eq!(snapshot.por_samples_success, 1);
    assert_eq!(snapshot.por_samples_total, 1);
}
fn expect_por_forbidden_code(error: Error, expected: &str) {
    match error {
        Error::AppForbidden { code, .. } => assert_eq!(code, expected),
        other => panic!("expected PoR forbidden error, got {other:?}"),
    }
}
#[test]
#[cfg(feature = "app_api")]
fn por_proof_authentication_rejects_forged_and_cross_provider_signers() {
    let (_, proof, _) = sample_por_artifacts();
    let provider_signer =
        PublicKey::from_bytes(Algorithm::Ed25519, proof.signature.public_key.as_slice()).unwrap();
    verify_authenticated_por_proof(&proof, &provider_signer, &proof.signature.public_key).unwrap();
    let other_key = iroha_crypto::KeyPair::try_from_seed(
        b"sorafs-por-other-provider".to_vec(),
        Algorithm::Ed25519,
    )
    .unwrap();
    expect_por_forbidden_code(
        verify_authenticated_por_proof(&proof, other_key.public_key(), &proof.signature.public_key)
            .unwrap_err(),
        "sorafs_por_proof_request_signer_mismatch",
    );
    let (_, other_admitted_key) = other_key.public_key().try_to_bytes().unwrap();
    expect_por_forbidden_code(
        verify_authenticated_por_proof(&proof, &provider_signer, other_admitted_key).unwrap_err(),
        "sorafs_por_proof_provider_key_mismatch",
    );
    let mut tampered = proof.clone();
    tampered.submitted_at += 1;
    expect_por_forbidden_code(
        verify_authenticated_por_proof(&tampered, &provider_signer, &tampered.signature.public_key)
            .unwrap_err(),
        "sorafs_por_proof_signature_invalid",
    );
}
#[test]
#[cfg(feature = "app_api")]
fn por_verdict_authentication_rejects_forgery_replay_padding_and_signer_mismatch() {
    let (_, _, verdict) = sample_por_artifacts();
    let auditor_signer = PublicKey::from_bytes(
        Algorithm::Ed25519,
        verdict.auditor_signatures[0].public_key.as_slice(),
    )
    .unwrap();
    let trusted = vec![verdict.auditor_signatures[0].public_key.clone()];
    verify_authenticated_por_verdict(&verdict, &auditor_signer, &trusted, 1).unwrap();
    let other_key = iroha_crypto::KeyPair::try_from_seed(
        b"sorafs-por-other-auditor".to_vec(),
        Algorithm::Ed25519,
    )
    .unwrap();
    expect_por_forbidden_code(
        verify_authenticated_por_verdict(&verdict, other_key.public_key(), &trusted, 1)
            .unwrap_err(),
        "sorafs_por_verdict_request_signer_mismatch",
    );
    let mut tampered = verdict.clone();
    tampered.decided_at += 1;
    expect_por_forbidden_code(
        verify_authenticated_por_verdict(&tampered, &auditor_signer, &trusted, 1).unwrap_err(),
        "sorafs_por_verdict_signature_invalid",
    );
    let mut untrusted_padding = verdict.clone();
    let attacker = ed25519_dalek::SigningKey::from_bytes(&[0x77; 32]);
    let payload = untrusted_padding.signature_payload_bytes().unwrap();
    use ed25519_dalek::Signer as _;
    untrusted_padding
        .auditor_signatures
        .push(sorafs_manifest::provider_advert::AdvertSignature {
            algorithm: sorafs_manifest::provider_advert::SignatureAlgorithm::Ed25519,
            public_key: attacker.verifying_key().to_bytes().to_vec(),
            signature: attacker.sign(&payload).to_bytes().to_vec(),
        });
    expect_por_forbidden_code(
        verify_authenticated_por_verdict(&untrusted_padding, &auditor_signer, &trusted, 1)
            .unwrap_err(),
        "sorafs_por_verdict_signature_invalid",
    );
    let second_trusted = ed25519_dalek::SigningKey::from_bytes(&[0x78; 32]);
    let threshold_policy = vec![
        trusted[0].clone(),
        second_trusted.verifying_key().to_bytes().to_vec(),
    ];
    expect_por_forbidden_code(
        verify_authenticated_por_verdict(&verdict, &auditor_signer, &threshold_policy, 2)
            .unwrap_err(),
        "sorafs_por_verdict_signature_invalid",
    );
    let mut padded = verdict;
    padded
        .auditor_signatures
        .push(padded.auditor_signatures[0].clone());
    expect_por_forbidden_code(
        verify_authenticated_por_verdict(&padded, &auditor_signer, &trusted, 1).unwrap_err(),
        "sorafs_por_verdict_signature_invalid",
    );
}
#[tokio::test]
#[cfg(feature = "app_api")]
async fn por_proof_payload_decoder_rejects_invalid_base64() {
    let err = decode_por_proof_payload("not-base64%%").unwrap_err();
    match err {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(msg),
        )) => assert!(msg.contains("invalid base64")),
        other => panic!("unexpected error: {other:?}"),
    }
}
#[test]
fn por_base64_preflight_enforces_decoded_bound_before_decode() {
    assert_eq!(
        POR_PROOF_SUBMISSION_MAX_HTTP_BODY_BYTES_V1,
        canonical_padded_base64_len(POR_PROOF_MAX_CANONICAL_BYTES_V1)
            + b"{\"proof_b64\":\"\"}".len()
    );
    assert_eq!(
        POR_VERDICT_SUBMISSION_MAX_HTTP_BODY_BYTES_V1,
        canonical_padded_base64_len(AUDIT_VERDICT_MAX_CANONICAL_BYTES_V1)
            + b"{\"verdict_b64\":\"\"}".len()
    );
    assert_eq!(
        decode_bounded_por_base64("AQID", "proof", 3).unwrap(),
        vec![1, 2, 3]
    );
    let err = decode_bounded_por_base64("AQIDBA==", "proof", 3).unwrap_err();
    match err {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(msg),
        )) => assert!(msg.contains("maximum canonical base64 length")),
        other => panic!("unexpected error: {other:?}"),
    }
}
