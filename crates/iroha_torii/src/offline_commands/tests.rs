use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::Barrier,
    time::Duration,
};

use axum::response::IntoResponse as _;
use iroha_config::{
    base::WithOrigin,
    kura::{FsyncMode, InitMode},
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig as RuntimeLaneConfig},
        defaults::kura,
    },
};
use iroha_core::kura::Kura;
use iroha_crypto::{Algorithm, Hash, Signature, SignatureOf};
use iroha_data_model::{
    ChainId, Registrable as _,
    account::Account,
    asset::{Asset, AssetDefinition, AssetDefinitionId, AssetId},
    block::{
        BlockExecutionContextBundle, BlockHeader, BlockSignature, CertifiedMergeLedgerReference,
        SignedBlock,
        consensus::{
            CertPhase, LaneBlockCommitment, LaneBlockDescriptorV1, LaneBlockProposalV1,
            LaneBlockQcV1,
        },
    },
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    domain::DomainId,
    merge::{
        MergeExecutionBatch, MergeLaneBinding, MergeLaneExecution, MergeLaneSnapshot,
        MergeLedgerEntry, MergeQuorumCertificate,
    },
    nexus::{DataSpaceId, LaneId},
    offline::{
        KAGEMUSHA_REQUEST_AUTHORIZATION_MAX_TTL_MS_V2, KagemushaRecursiveSpendArtifactBindingV4,
        KagemushaRequestAuthorizationV2, KagemushaScaledAmountV2,
        KagemushaSpendableNoteDescriptorV2, KagemushaTopUpShieldEvidenceV2,
    },
    peer::PeerId,
    permission::{Permission, Permissions},
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    transaction::signed::TransactionResultInner,
    trigger::DataTriggerSequence,
};
use tempfile::TempDir;

use super::*;
use iroha_core::state::World;

fn submission_test_issuer() -> Arc<OfflineCommandRuntime> {
    submission_test_issuer_with_limits(64, 64 * ADMITTED_OPERATION_ACCOUNTED_BYTES)
}

fn submission_test_issuer_with_limits(
    max_entries: usize,
    max_accounted_bytes: usize,
) -> Arc<OfflineCommandRuntime> {
    let key_pair = KeyPair::try_from_seed(vec![0x51; 32], Algorithm::Ed25519)
        .expect("derive offline submission coordinator fixture key");
    Arc::new(OfflineCommandRuntime {
        authority: AccountId::new(key_pair.public_key().clone()),
        key_pair,
        minimum_xor_balance: Quantity::from(25_u32),
        max_tx_value: Quantity::from(1_000_u32),
        admission: Arc::new(Mutex::new(OfflineOperationRegistry::new(
            NonZeroUsize::new(max_entries).expect("positive registry count"),
            NonZeroUsize::new(max_accounted_bytes).expect("positive registry byte budget"),
        ))),
    })
}

fn command_authority_readiness_world(
    issuer: &OfflineCommandRuntime,
    permission: Permission,
    xor_balance: Quantity,
) -> (World, String) {
    let fee_asset_definition_id: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
            .parse()
            .expect("canonical XOR asset definition id");
    let account = Account::new(issuer.authority.clone()).build(&issuer.authority);
    let definition =
        AssetDefinition::numeric(fee_asset_definition_id.clone()).build(&issuer.authority);
    let asset = Asset::new(
        AssetId::new(fee_asset_definition_id.clone(), issuer.authority.clone()),
        xor_balance,
    );
    let mut world = World::with_assets([], [account], [definition], [asset], []);
    let mut permissions = Permissions::new();
    permissions.insert(permission);
    world
        .account_permissions_mut_for_testing()
        .insert(issuer.authority.clone(), permissions);
    (world, fee_asset_definition_id.to_string())
}

fn assert_offline_readiness_code(error: Error, expected: &'static str) {
    match error {
        Error::AppServiceUnavailable { code, .. } => assert_eq!(code, expected),
        other => panic!("unexpected offline readiness error: {other:?}"),
    }
}

#[test]
fn command_authority_readiness_requires_exact_permission_and_xor_floor() {
    let issuer = submission_test_issuer();
    let wrong_permission = Permission::new(
        "CanManageOfflineEscrow".to_owned(),
        iroha_primitives::json::Json::new("wildcard"),
    );
    let (mut world, fee_asset_selector) = command_authority_readiness_world(
        &issuer,
        wrong_permission,
        issuer.minimum_xor_balance.clone(),
    );
    let error = ensure_offline_command_authority_ready_in_world(
        &world.view(),
        &issuer,
        &fee_asset_selector,
        0,
    )
    .expect_err("same-name wildcard payload must not authorize offline commands");
    assert_offline_readiness_code(error, "offline_command_authority_not_ready");

    world.account_permissions_mut_for_testing().insert(
        issuer.authority.clone(),
        [iroha_core::smartcontracts::isi::offline::isi::offline_escrow_manager_permission()]
            .into_iter()
            .collect(),
    );
    ensure_offline_command_authority_ready_in_world(&world.view(), &issuer, &fee_asset_selector, 0)
        .expect("exact manager permission and configured XOR floor must be ready");

    let (underfunded_world, underfunded_fee_asset_selector) = command_authority_readiness_world(
        &issuer,
        iroha_core::smartcontracts::isi::offline::isi::offline_escrow_manager_permission(),
        Quantity::from(24_u32),
    );
    let error = ensure_offline_command_authority_ready_in_world(
        &underfunded_world.view(),
        &issuer,
        &underfunded_fee_asset_selector,
        0,
    )
    .expect_err("balance below the configured XOR floor must stay unavailable");
    assert_offline_readiness_code(error, "offline_command_authority_unfunded");
}

fn submission_test_request(operation_seed: u8) -> OfflineTopUpRequest {
    let key_pair = KeyPair::try_from_seed(vec![0x52; 32], Algorithm::Ed25519)
        .expect("derive offline submission request fixture key");
    let authority = AccountId::new(key_pair.public_key().clone());
    let chain_id: ChainId = "offline-submission-coordinator"
        .parse()
        .expect("fixture chain id");
    let domain_id = DomainId::try_new("offline", "universal").expect("fixture domain id");
    let definition = AssetDefinitionId::new(
        domain_id,
        "coordinator".parse().expect("fixture asset name"),
    );
    let amount = KagemushaScaledAmountV2 {
        atomic_units: 7,
        scale: 0,
    };
    let operation_id = [operation_seed; 32];
    let issued_at_ms = now_ms().max(1);
    let mut request = OfflineTopUpRequest {
        version: 4,
        asset: AssetId::new(definition.clone(), authority.clone()),
        amount,
        current_note: KagemushaSpendableNoteDescriptorV2 {
            chain_id: chain_id.clone(),
            asset: definition.clone(),
            note_commitment: [0x61; 32],
            spend_nullifier: [0x62; 32],
            amount,
        },
        shield_evidence: KagemushaTopUpShieldEvidenceV2 {
            initial_root: [0x65; 32],
            finalized_root: [0x66; 32],
            leaf_index: 0,
            proof: {
                let backend = "halo2/ipa";
                let mut attachment = ProofAttachment::new_ref(
                    backend.into(),
                    ProofBox::new(backend.to_owned(), vec![0x67]),
                    VerifyingKeyId::new(backend, "kagemusha-topup-shield-v2"),
                );
                attachment.vk_commitment = Some([0x68; 32]);
                attachment
            },
        },
        artifact_binding: KagemushaRecursiveSpendArtifactBindingV4 {
            version: 4,
            generation: "submission-coordinator-fixture".to_owned(),
            manifest_sha256: [0x69; 32],
        },
        operation_id,
        authorization: KagemushaRequestAuthorizationV2 {
            authority,
            device_id: "submission-coordinator-device".to_owned(),
            asset_definition_id: definition,
            operation_id,
            issued_at_ms,
            expires_at_ms: issued_at_ms
                .saturating_add(KAGEMUSHA_REQUEST_AUTHORIZATION_MAX_TTL_MS_V2),
            nonce: [0x63; 32],
            payload_digest: [0x64; 32],
            registration_hash: [0x6A; 32],
            hardware_assertion:
                iroha_data_model::offline::KagemushaOnlineHardwareAssertionV1::AndroidKeyMint(
                    iroha_data_model::offline::KagemushaAndroidKeyMintHardwareAssertionV1 {
                        signature:
                            iroha_data_model::offline::KagemushaDeviceSignatureV2::from_raw_bytes(
                                &[1_u8; 64],
                            )
                            .expect("fixture hardware signature"),
                    },
                ),
        },
    };
    let signing_bytes = request
        .authorization
        .signing_bytes()
        .expect("encode exact offline authorization signing bytes");
    use p256::{ecdsa::signature::Signer as _, elliptic_curve::sec1::ToEncodedPoint as _};
    let hardware_key =
        p256::ecdsa::SigningKey::from_slice(&[1_u8; 32]).expect("fixed P-256 fixture key");
    let hardware_signature: p256::ecdsa::Signature = hardware_key.sign(&signing_bytes);
    let hardware_signature = hardware_signature
        .normalize_s()
        .unwrap_or(hardware_signature);
    request.authorization.set_hardware_signature(
        iroha_data_model::offline::KagemushaDeviceSignatureV2::from_raw_bytes(
            hardware_signature.to_bytes().as_slice(),
        )
        .expect("canonical hardware fixture signature"),
    );
    request
        .authorization
        .verify_hardware_signature(
            hardware_key
                .verifying_key()
                .to_encoded_point(false)
                .as_bytes(),
        )
        .expect("offline hardware fixture signature must bind the exact typed fields");
    request
}

fn claim_test_leader(
    issuer: &Arc<OfflineCommandRuntime>,
    request: &OfflineTopUpRequest,
) -> SubmissionLeader {
    match issuer
        .claim_submission(submission_test_binding(request))
        .expect("claim fixture submission")
    {
        SubmissionClaim::Leader(leader) => leader,
        SubmissionClaim::Accepted(_) | SubmissionClaim::Follower(_) => {
            panic!("fresh fixture request must elect one leader")
        }
    }
}

fn submission_test_binding(request: &OfflineTopUpRequest) -> OfflineOperationRequestBinding {
    OfflineOperationRequestBinding::from_request(OfflineOperationRequest::TopUp(request))
        .expect("canonical submission fixture binding")
}

fn submission_test_hash(seed: u8) -> HashOf<SignedTransaction> {
    HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32]))
}

fn admitted_record_fixture(
    operation_seed: u8,
    submitted_at_ms: u64,
    expires_at_ms: u64,
) -> AdmittedOfflineOperationRecord {
    AdmittedOfflineOperationRecord {
        binding: OfflineOperationRequestBinding {
            operation_id: [operation_seed; 32],
            kind: KagemushaV2OperationKind::TopUp,
            canonical_request_digest: [operation_seed.wrapping_add(1); 32],
            submitted_at_ms,
            expires_at_ms,
        },
        transaction_hash: submission_test_hash(operation_seed),
    }
}

fn submission_test_transaction(requests: Vec<OfflineTopUpRequest>) -> SignedTransaction {
    let issuer = submission_test_issuer();
    let instructions = requests
        .into_iter()
        .map(TopUpKagemushaRecursiveV4::new)
        .map(InstructionBox::from)
        .collect::<Vec<_>>();
    let transaction = TransactionBuilder::new(
        ChainId::from("offline-submission-coordinator"),
        issuer.authority.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(issuer.key_pair.private_key());
    transaction
        .verify_signature()
        .expect("offline history fixture transaction must carry an exact valid signature");
    transaction
}

fn history_block_signer() -> KeyPair {
    KeyPair::try_from_seed(vec![0x53; 32], Algorithm::Ed25519)
        .expect("derive offline history block fixture key")
}

fn signed_history_block(
    height: u64,
    prev_block_hash: Option<HashOf<BlockHeader>>,
    creation_time_ms: u64,
    transactions: Vec<SignedTransaction>,
    results: Vec<TransactionResultInner>,
) -> SignedBlock {
    let entrypoint_hashes = transactions
        .iter()
        .map(SignedTransaction::hash_as_entrypoint)
        .collect::<Vec<_>>();
    assert_eq!(
        entrypoint_hashes.len(),
        results.len(),
        "every ordinary history entrypoint needs one deterministic result"
    );
    let header = BlockHeader::new(
        NonZeroU64::new(height).expect("offline history block height is non-zero"),
        prev_block_hash,
        None,
        None,
        creation_time_ms,
        0,
    );
    let signer = history_block_signer();
    let signature = SignatureOf::try_from_hash(signer.private_key(), header.hash())
        .expect("sign offline history block header");
    let mut block = SignedBlock::presigned(BlockSignature::new(0, signature), header, transactions);
    block
        .set_transaction_results(Vec::new(), &entrypoint_hashes, results)
        .expect("offline history block results must align with its signed entrypoints");
    let final_signature = SignatureOf::try_from_hash(signer.private_key(), block.header().hash())
        .expect("sign finalized offline history block header");
    block
        .replace_signatures(
            [BlockSignature::new(0, final_signature)]
                .into_iter()
                .collect(),
        )
        .expect("replace provisional history block signature with finalized signature");
    block
}

fn persistent_kura_config(directory: &TempDir) -> KuraConfig {
    KuraConfig {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(
            directory
                .path()
                .to_str()
                .expect("temporary Kura path is UTF-8")
                .into(),
        ),
        max_disk_usage_bytes: kura::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: NonZeroUsize::new(1).expect("one retained block is non-zero"),
        debug_output_new_blocks: false,
        merge_ledger_cache_capacity: kura::MERGE_LEDGER_CACHE_CAPACITY,
        fsync_mode: FsyncMode::Batched,
        fsync_interval: kura::FSYNC_INTERVAL,
        block_sync_roster_retention: kura::BLOCK_SYNC_ROSTER_RETENTION,
        roster_sidecar_retention: kura::ROSTER_SIDECAR_RETENTION,
        replica_advert: kura::REPLICA_ADVERT_POLICY,
    }
}

fn app_with_offline_history(kura: Arc<Kura>, issuer: Arc<OfflineCommandRuntime>) -> SharedAppState {
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let inner = Arc::get_mut(&mut app).expect("fresh test AppState must be uniquely owned");
    inner.kura = kura;
    inner.offline_commands = Some(issuer);
    app
}

fn assert_offline_history_error(error: Error, expected_code: &'static str) {
    match &error {
        Error::AppServiceUnavailable { code, .. } => assert_eq!(*code, expected_code),
        other => panic!("offline history returned the wrong error class: {other:?}"),
    }
    assert_eq!(
        error.into_response().status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
}

async fn decode_offline_operation_status(response: AxResponse) -> OfflineOperationStatus {
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("collect offline status response body");
    norito::decode_from_bytes(&bytes).expect("decode typed Norito offline status response")
}

fn merge_history_settlement(lane_incarnation: Hash) -> LaneBlockCommitment {
    LaneBlockCommitment {
        block_height: 1,
        lane_id: LaneId::SINGLE,
        lane_incarnation,
        dataspace_id: DataSpaceId::UNIVERSAL,
        tx_count: 1,
        total_local_amount: "0".parse().expect("valid settlement quantity"),
        total_xor_due: "0".parse().expect("valid settlement quantity"),
        total_xor_after_haircut: "0".parse().expect("valid settlement quantity"),
        total_xor_variance: "0".parse().expect("valid settlement quantity"),
        swap_metadata: None,
        receipts: Vec::new(),
        nexus_fee_receipts: Vec::new(),
        native_amx_receipts: Vec::new(),
    }
}

fn committed_merge_history_entry(
    transaction: SignedTransaction,
    result: TransactionResult,
    carrier_header: &BlockHeader,
) -> MergeLedgerEntry {
    let entrypoint = TransactionEntrypoint::External(transaction);
    let entrypoint_hashes = vec![Hash::from(entrypoint.hash())];
    let result_hashes = vec![Hash::from(result.hash())];
    let validator_set = Vec::<PeerId>::new();
    let lane_incarnation = Hash::new(b"offline-status-merge-lane-incarnation");
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_incarnation,
        proposal_height: carrier_header.height().get(),
        previous_lane_block_height: 0,
        previous_lane_block_descriptor_hash: None,
        lane_block_height: 1,
        lane_block_view: 0,
        subject_hash: Hash::new(b"offline-status-merge-subject"),
        payload_ownership_hash: Hash::new(b"offline-status-merge-ownership"),
        rbc_instance_hash: Hash::new(b"offline-status-merge-rbc"),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: entrypoint_hashes.clone(),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set: validator_set.clone(),
        validator_count: 0,
        min_quorum: 0,
        qc_mode_tag: "offline-status-merge-fixture".to_owned(),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    let lane_qc = |phase| LaneBlockQcV1 {
        body: proposal.vote_body(phase),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set: validator_set.clone(),
        signers_bitmap: Vec::new(),
        bls_aggregate_signature: Vec::new(),
        payload_availability_qc: None,
    };
    let prepare_qc = lane_qc(CertPhase::Prepare);
    let commit_qc = lane_qc(CertPhase::Commit);
    let settlement_commitment = merge_history_settlement(lane_incarnation);
    let settlement_hash = iroha_data_model::nexus::compute_settlement_hash(&settlement_commitment)
        .expect("hash offline merge settlement fixture");
    let execution = MergeLaneExecution {
        source_bundle: vec![0xA5],
        source_bundle_hash: Hash::new(b"offline-status-merge-source"),
        proposal: proposal.clone(),
        origin_proposal: proposal,
        prepare_qc,
        commit_qc,
        signer_proofs: Vec::new(),
        autonomous_chain_id_hash: Hash::new(b"offline-status-merge-chain"),
        autonomous_epoch: 1,
        autonomous_payload_hash: Hash::new(b"offline-status-merge-payload"),
        entrypoint_hashes,
        entrypoints: vec![entrypoint],
        reservation_keys: vec![vec![0x01]],
        routing_plans: vec![vec![0x02]],
        native_amx_receipts: vec![None],
        result_hashes,
        results: vec![result],
        settlement_commitment: settlement_commitment.clone(),
        settlement_hash,
    };
    let lanes = vec![execution];
    let entrypoint_merkle_root = iroha_core::merge::merge_execution_entrypoint_merkle_root(&lanes)
        .expect("offline merge fixture has one entrypoint");
    let result_merkle_root = iroha_core::merge::merge_execution_result_merkle_root(&lanes)
        .expect("offline merge fixture has one result");
    let base_state_hash = carrier_header
        .prev_block_hash()
        .expect("merge carrier has a canonical parent");
    let write_set_root = Hash::new(b"offline-status-merge-write-set");
    let mut execution_batch = MergeExecutionBatch {
        version: 1,
        base_state_height: carrier_header.height().get().saturating_sub(1),
        base_state_hash,
        application_block_header: carrier_header.clone(),
        execution_root: iroha_core::merge::merge_execution_root(&lanes),
        lanes,
        entrypoint_count: 1,
        entrypoint_merkle_root,
        result_merkle_root,
        application_write_set_root: Hash::new(b"offline-status-merge-application-write-set"),
        write_set_root,
        expected_post_state_hash: iroha_core::merge::merge_expected_post_state_hash(
            carrier_header.height().get().saturating_sub(1),
            base_state_hash,
            write_set_root,
        ),
        batch_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    execution_batch.batch_hash = iroha_core::merge::merge_execution_batch_hash(&execution_batch);

    let merge_hint_root = Hash::new(b"offline-status-merge-hint");
    let lane_snapshot = MergeLaneSnapshot {
        lane_id: LaneId::SINGLE,
        lane_incarnation,
        incarnation_activation_height: 1,
        proposal_height: carrier_header.height().get(),
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_block_height: 1,
        tip_hash: HashOf::from_untyped_unchecked(Hash::new(b"offline-status-merge-tip")),
        merge_hint_root,
        settlement_commitment,
        settlement_hash,
        relay_envelope: None,
    };
    MergeLedgerEntry {
        version: MergeLedgerEntry::VERSION,
        epoch_id: 1,
        lane_catalog_hash: Hash::new(b"offline-status-merge-catalog"),
        active_lanes: vec![MergeLaneBinding {
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            lane_config_hash: Hash::new(b"offline-status-merge-lane-config"),
            incarnation: lane_incarnation,
            activation_height: 1,
        }],
        incarnation_root: Hash::new(b"offline-status-merge-incarnation-root"),
        activation_root: Hash::new(b"offline-status-merge-activation-root"),
        lane_snapshots: vec![lane_snapshot],
        global_state_root: iroha_core::merge::reduce_merge_hint_roots(&[merge_hint_root]),
        merge_qc: MergeQuorumCertificate::new(
            carrier_header.view_change_index(),
            1,
            carrier_header.height().get(),
            base_state_hash,
            Hash::new(b"offline-status-merge-chain"),
            VALIDATOR_SET_HASH_VERSION_V1,
            HashOf::new(&validator_set),
            validator_set.clone(),
            Vec::new(),
            Vec::new(),
            vec![0xAA],
            Hash::new(b"offline-status-merge-qc-message"),
        ),
        execution_batch: Some(execution_batch),
        lane_drain_certificates: Vec::new(),
        queue_plan_admissions: Vec::new(),
    }
}

fn attach_committed_merge_reference(
    mut carrier: SignedBlock,
    entry: &MergeLedgerEntry,
) -> SignedBlock {
    let context = BlockExecutionContextBundle::new(Vec::new())
        .with_merge_entry(CertifiedMergeLedgerReference::new(entry));
    carrier.set_execution_context(Some(context));
    carrier
}

async fn retry_outcome(receiver: watch::Receiver<SubmissionOutcome>) {
    let outcome = tokio::time::timeout(
        Duration::from_secs(1),
        wait_for_submission_outcome(receiver),
    )
    .await
    .expect("submission follower must be released promptly");
    assert!(matches!(outcome, SubmissionOutcome::Retry));
}

async fn response_json(response: AxResponse) -> norito::json::Value {
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("collect offline response body");
    norito::json::from_slice(&body).expect("decode offline JSON response")
}

#[test]
fn transaction_recovery_uses_the_authorized_nonzero_id_and_exact_matching_instruction() {
    let issuer = submission_test_issuer();
    let first = submission_test_request(0x15);
    let second = submission_test_request(0x16);
    let transaction = submission_test_transaction(vec![first.clone(), second.clone()]);

    let recovered = offline_operation_record_in_transaction(
        &transaction,
        &issuer.authority,
        second.authorization.operation_id,
    )
    .expect("matching second instruction must be recovered");
    assert_eq!(
        recovered.request,
        OfflineOperationRequest::TopUp(&second).into_owned()
    );
    assert_eq!(recovered.transaction_hash, transaction.hash());
    assert_eq!(recovered.submitted_at_ms, second.authorization.issued_at_ms);
    assert!(
        offline_operation_record_in_transaction(&transaction, &issuer.authority, [0x17; 32],)
            .is_none(),
        "an attacker-controlled miss must not recover an unrelated instruction"
    );
    assert!(
        offline_operation_record_in_transaction(&transaction, &issuer.authority, [0; 32]).is_none(),
        "zero is never a valid operation identity"
    );

    let mut mismatched = submission_test_request(0x18);
    let authorized_id = mismatched.authorization.operation_id;
    mismatched.operation_id = [0x19; 32];
    let malformed_transaction = submission_test_transaction(vec![mismatched.clone()]);
    let recovered = offline_operation_record_in_transaction(
        &malformed_transaction,
        &issuer.authority,
        authorized_id,
    )
    .expect("authorization remains the canonical retry identity");
    assert_eq!(
        recovered.request,
        OfflineOperationRequest::TopUp(&mismatched).into_owned()
    );
    assert!(
        offline_operation_record_in_transaction(
            &malformed_transaction,
            &issuer.authority,
            mismatched.operation_id,
        )
        .is_none(),
        "a forged duplicate top-level id must not create another lookup identity"
    );

    let unrelated = TransactionBuilder::new(
        ChainId::from("offline-submission-coordinator"),
        issuer.authority.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([iroha_data_model::isi::Log::new(
        iroha_data_model::Level::INFO,
        "unrelated".to_owned(),
    )])
    .sign(issuer.key_pair.private_key());
    assert!(
        offline_operation_record_in_transaction(&unrelated, &issuer.authority, authorized_id,)
            .is_none(),
        "ordinary transactions must never enter offline recovery"
    );
}

#[test]
fn unauthorized_outer_authority_cannot_poison_offline_recovery() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x1C);
    let operation_id = request.authorization.operation_id;
    let front_runner = KeyPair::try_from_seed(vec![0x1D; 32], Algorithm::Ed25519)
        .expect("derive unauthorized offline front-run fixture key");
    let front_runner_transaction = TransactionBuilder::new(
        ChainId::from("offline-submission-coordinator"),
        AccountId::new(front_runner.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(TopUpKagemushaRecursiveV4::new(
        request.clone(),
    ))])
    .sign(front_runner.private_key());
    let rejected_result = TransactionResult::new(Err(TransactionRejectionReason::Validation(
        ValidationFail::NotPermitted(
            "outer authority is not the configured Kagemusha submission authority".to_owned(),
        ),
    )));

    assert!(
        offline_operation_record_in_transaction(
            &front_runner_transaction,
            &issuer.authority,
            operation_id,
        )
        .is_none(),
        "an observed signed request wrapped by another outer authority is not an admitted operation"
    );
    assert!(
        terminal_offline_operation_in_transaction(
            &front_runner_transaction,
            &rejected_result,
            &issuer.authority,
            operation_id,
            1,
            1,
        )
        .is_none(),
        "a rejected front-run must not become a terminal idempotency record"
    );

    let issuer_transaction = submission_test_transaction(vec![request]);
    assert!(
        offline_operation_record_in_transaction(
            &issuer_transaction,
            &issuer.authority,
            operation_id,
        )
        .is_some(),
        "the same signed request remains recoverable under the configured issuer authority"
    );
}

#[test]
fn terminal_recovery_binds_the_exact_operation_and_preserves_both_outcomes() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x1A);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request.clone()]);
    let applied_result = TransactionResult::new(Ok(DataTriggerSequence::default()));
    let (applied_record, applied) = terminal_offline_operation_in_transaction(
        &transaction,
        &applied_result,
        &issuer.authority,
        operation_id,
        17,
        23,
    )
    .expect("matching applied operation must be reconstructed");
    assert_eq!(applied_record.transaction_hash, transaction.hash());
    assert_eq!(applied.operation_id, operation_id);
    assert_eq!(applied.transaction_hash, transaction.hash().to_string());
    assert_eq!(applied.finalized_block_height, 17);
    assert_eq!(applied.server_time_ms, 23);
    assert_eq!(applied.outcome, KagemushaV2TerminalOutcome::Applied);
    assert!(
        terminal_offline_operation_in_transaction(
            &transaction,
            &applied_result,
            &issuer.authority,
            [0x1B; 32],
            17,
            23,
        )
        .is_none(),
        "a transaction containing another operation must not satisfy the lookup"
    );

    let rejected_result = TransactionResult::new(Err(TransactionRejectionReason::Validation(
        ValidationFail::TooComplex,
    )));
    let expected_rejection = rejected_result
        .0
        .as_ref()
        .expect_err("fixture is rejected")
        .to_string();
    let (_, rejected) = terminal_offline_operation_in_transaction(
        &transaction,
        &rejected_result,
        &issuer.authority,
        operation_id,
        19,
        29,
    )
    .expect("matching rejected operation must be reconstructed");
    assert_eq!(
        rejected.outcome,
        KagemushaV2TerminalOutcome::Rejected(expected_rejection)
    );
    assert_eq!(rejected.finalized_block_height, 19);
    assert_eq!(rejected.server_time_ms, 29);
}

#[tokio::test]
async fn ordinary_canonical_history_survives_restart_with_an_empty_operation_registry() {
    let request = submission_test_request(0x81);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request.clone()]);
    let transaction_hash = transaction.hash();
    let creation_time_ms = request.authorization.issued_at_ms;
    let block = signed_history_block(
        1,
        None,
        creation_time_ms,
        vec![transaction],
        vec![TransactionResultInner::Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "canonical offline history rejection".to_owned(),
            )),
        )],
    );
    let kura = Kura::blank_kura_for_testing();
    kura.store_block(block)
        .expect("store canonical offline history block");

    let restarted_issuer = submission_test_issuer();
    {
        let admission = restarted_issuer.admission.lock();
        assert!(
            admission.records.is_empty() && admission.in_flight.is_empty(),
            "restart fixture must not rely on the process-local admission registry"
        );
    }
    let app = app_with_offline_history(Arc::clone(&kura), Arc::clone(&restarted_issuer));
    let (record, finality) =
        find_terminal_offline_operation_by_id(&app, &restarted_issuer.authority, operation_id)
            .expect("canonical history lookup must remain available")
            .expect("canonical history must contain the signed operation");
    assert_eq!(
        record.request,
        OfflineOperationRequest::TopUp(&request).into_owned()
    );
    assert_eq!(record.transaction_hash, transaction_hash);
    assert_eq!(finality.finalized_block_height, 1);
    assert_eq!(finality.server_time_ms, creation_time_ms);
    assert!(matches!(
        finality.outcome,
        KagemushaV2TerminalOutcome::Rejected(_)
    ));

    let response = handle_operation_status(&app, &hex::encode(operation_id))
        .expect("restart status must reconstruct the operation from canonical history");
    match decode_offline_operation_status(response).await {
        OfflineOperationStatus::Rejected {
            operation_id: actual_operation_id,
            kind,
            transaction_hash: actual_transaction_hash,
            ..
        } => {
            assert_eq!(actual_operation_id, hex::encode(operation_id));
            assert_eq!(kind, OfflineOperationKind::TopUp);
            assert_eq!(actual_transaction_hash, transaction_hash.to_string());
        }
        other => panic!("canonical rejection returned the wrong status: {other:?}"),
    }
}

#[tokio::test]
async fn committed_merge_execution_history_is_resolved_from_its_carrier_sidecar() {
    let request = submission_test_request(0x82);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request.clone()]);
    let transaction_hash = transaction.hash();
    let kura = Kura::blank_kura_for_testing();
    let parent = signed_history_block(1, None, 101, Vec::new(), Vec::new());
    let parent_hash = parent.hash();
    kura.store_block(parent)
        .expect("store merge carrier parent block");
    let carrier = signed_history_block(2, Some(parent_hash), 202, Vec::new(), Vec::new());
    let entry = committed_merge_history_entry(
        transaction,
        TransactionResult::new(Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted("certified merge rejection".to_owned()),
        ))),
        &carrier.header(),
    );
    let carrier = attach_committed_merge_reference(carrier, &entry);
    kura.store_block_with_merge_entry(carrier, &entry)
        .expect("commit merge execution carrier and exact sidecar");

    assert!(
        kura.get_merge_entry_by_carrier_height(
            NonZeroUsize::new(2).expect("merge carrier height is non-zero")
        )
        .expect("read committed merge carrier")
        .is_some(),
        "the operation must be recovered from a durable carrier association"
    );
    let restarted_issuer = submission_test_issuer();
    let app = app_with_offline_history(Arc::clone(&kura), Arc::clone(&restarted_issuer));
    let (record, finality) =
        find_terminal_offline_operation_by_id(&app, &restarted_issuer.authority, operation_id)
            .expect("merge history lookup must remain available")
            .expect("merge sidecar must contain the signed operation");
    assert_eq!(
        record.request,
        OfflineOperationRequest::TopUp(&request).into_owned()
    );
    assert_eq!(record.transaction_hash, transaction_hash);
    assert_eq!(finality.finalized_block_height, 2);
    assert_eq!(finality.server_time_ms, 202);
    assert!(matches!(
        finality.outcome,
        KagemushaV2TerminalOutcome::Rejected(_)
    ));

    let response = handle_operation_status(&app, &hex::encode(operation_id))
        .expect("status must reconstruct a committed merge-side operation");
    assert!(matches!(
        decode_offline_operation_status(response).await,
        OfflineOperationStatus::Rejected { .. }
    ));
}

#[test]
fn partially_reconstructed_kura_index_fails_closed_instead_of_reporting_not_found() {
    let request = submission_test_request(0x83);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request]);
    let kura = Kura::blank_kura_for_testing();
    let block1 = signed_history_block(
        1,
        None,
        301,
        vec![transaction],
        vec![TransactionResultInner::Err(
            TransactionRejectionReason::Validation(ValidationFail::TooComplex),
        )],
    );
    let block1_hash = block1.hash();
    kura.store_block(block1)
        .expect("store indexed history prefix before snapshot recovery");
    let snapshot_tail_hash =
        HashOf::from_untyped_unchecked(Hash::new(b"offline-status-verified-snapshot-tail"));
    assert_eq!(
        kura.extend_hash_only_suffix_from_verified_snapshot(&[block1_hash, snapshot_tail_hash,])
            .expect("publish verified snapshot hash-only suffix"),
        1,
    );
    assert_eq!(kura.blocks_count(), 2);
    assert!(
        kura.get_block(NonZeroUsize::new(2).expect("snapshot tail height is non-zero"))
            .is_none(),
        "verified snapshot recovery deliberately leaves one body pending reconstruction"
    );
    let issuer = submission_test_issuer();
    assert_eq!(
        kura.get_earliest_block_height_by_offline_operation_id(&issuer.authority, operation_id,),
        None,
        "a verified snapshot suffix must expose reconstruction as unknown, not as a miss"
    );
    let app = app_with_offline_history(kura, issuer);
    let error = handle_operation_status(&app, &hex::encode(operation_id))
        .expect_err("partial canonical index must make status temporarily unavailable");
    assert_offline_history_error(error, "offline_operation_index_unavailable");
}

#[test]
fn indexed_operation_with_missing_block_body_fails_closed() {
    let request = submission_test_request(0x84);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request]);
    let directory = TempDir::new().expect("create evicted Kura fixture directory");
    let config = persistent_kura_config(&directory);
    let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default())
        .expect("create evicted offline history Kura");
    let block1 = signed_history_block(1, None, 401, Vec::new(), Vec::new());
    let block1_hash = block1.hash();
    kura.store_block(block1).expect("store eviction block 1");
    let block2 = signed_history_block(
        2,
        Some(block1_hash),
        402,
        vec![transaction],
        vec![TransactionResultInner::Err(
            TransactionRejectionReason::Validation(ValidationFail::TooComplex),
        )],
    );
    let block2_hash = block2.hash();
    kura.store_block(block2)
        .expect("store indexed offline history block");
    let block3 = signed_history_block(3, Some(block2_hash), 403, Vec::new(), Vec::new());
    let block3_hash = block3.hash();
    kura.store_block(block3).expect("store eviction block 3");
    kura.store_block(signed_history_block(
        4,
        Some(block3_hash),
        404,
        Vec::new(),
        Vec::new(),
    ))
    .expect("store eviction block 4");
    let issuer = submission_test_issuer();
    let indexed_height = NonZeroUsize::new(2).expect("history height is non-zero");
    assert_eq!(
        kura.get_earliest_block_height_by_offline_operation_id(&issuer.authority, operation_id,),
        Some(Some(indexed_height)),
    );
    let data_path = RuntimeLaneConfig::default()
        .primary()
        .blocks_dir(directory.path())
        .join("blocks.data");
    assert!(
        data_path.exists(),
        "the canonical body data file must exist before adversarial loss"
    );
    std::fs::remove_file(&data_path)
        .expect("simulate adversarial loss of the indexed local block body");
    assert!(
        kura.get_block(indexed_height).is_none(),
        "the index remains authoritative while the local body is unavailable"
    );

    let app = app_with_offline_history(kura, issuer);
    let error = handle_operation_status(&app, &hex::encode(operation_id))
        .expect_err("an indexed operation cannot be answered without its canonical body");
    assert_offline_history_error(error, "offline_operation_history_unavailable");
}

#[test]
fn misaligned_committed_merge_execution_is_never_zipped_or_partially_trusted() {
    let request = submission_test_request(0x85);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request]);
    let kura = Kura::blank_kura_for_testing();
    let parent = signed_history_block(1, None, 501, Vec::new(), Vec::new());
    let parent_hash = parent.hash();
    kura.store_block(parent)
        .expect("store malformed merge carrier parent");
    let carrier = signed_history_block(2, Some(parent_hash), 502, Vec::new(), Vec::new());
    let mut entry = committed_merge_history_entry(
        transaction,
        TransactionResult::new(Err(TransactionRejectionReason::Validation(
            ValidationFail::TooComplex,
        ))),
        &carrier.header(),
    );
    entry
        .execution_batch
        .as_mut()
        .expect("merge fixture has an execution batch")
        .lanes[0]
        .results
        .clear();
    let carrier = attach_committed_merge_reference(carrier, &entry);
    kura.store_block_with_merge_entry(carrier, &entry)
        .expect("persist adversarial misaligned merge history fixture");
    let issuer = submission_test_issuer();
    assert_eq!(
        kura.get_earliest_block_height_by_offline_operation_id(&issuer.authority, operation_id,),
        Some(NonZeroUsize::new(2)),
        "the index deliberately points at the malformed carrier under test"
    );
    let app = app_with_offline_history(kura, Arc::clone(&issuer));
    let error = find_terminal_offline_operation_by_id(&app, &issuer.authority, operation_id)
        .expect_err("misaligned entrypoint/result history must fail closed");
    assert_offline_history_error(error, "offline_operation_index_inconsistent");
}

#[test]
fn pipeline_applied_ram_hint_cannot_manufacture_canonical_offline_finality() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x86);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request.clone()]);
    let transaction_hash = transaction.hash();
    issuer
        .admission
        .lock()
        .insert_reserved(AdmittedOfflineOperationRecord {
            binding: submission_test_binding(&request),
            transaction_hash,
        });
    let kura = Kura::blank_kura_for_testing();
    assert_eq!(
        kura.get_earliest_block_height_by_offline_operation_id(&issuer.authority, operation_id,),
        Some(None),
        "the canonical operation index deliberately has no matching history"
    );
    let app = app_with_offline_history(kura, issuer);
    app.pipeline_status_cache.record_entry(
        transaction_hash,
        crate::PipelineStatusEntry::fresh(
            crate::PipelineStatusKind::Applied,
            NonZeroU64::new(1),
            None,
        ),
    );

    let error = handle_operation_status(&app, &hex::encode(operation_id))
        .expect_err("RAM-only Applied must not become a durable applied operation response");
    assert_offline_history_error(error, "offline_operation_index_inconsistent");
}

#[tokio::test]
async fn submission_claim_deduplicates_and_binds_the_complete_typed_request() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x11);
    let leader = claim_test_leader(&issuer, &request);

    let follower = match issuer
        .claim_submission(submission_test_binding(&request))
        .expect("identical concurrent request must join the leader")
    {
        SubmissionClaim::Follower(receiver) => receiver,
        SubmissionClaim::Accepted(_) | SubmissionClaim::Leader(_) => {
            panic!("identical in-flight request must be a follower")
        }
    };

    let mut conflicting = request.clone();
    conflicting.artifact_binding.generation.push_str("-forged");
    let error = match issuer.claim_submission(submission_test_binding(&conflicting)) {
        Err(error) => error,
        Ok(_) => panic!("same operation id with changed fields must conflict"),
    };
    assert!(matches!(
        error,
        Error::AppConflict {
            code: "operation_id_conflict",
            ..
        }
    ));

    let transaction_hash = submission_test_hash(0x71);
    let admitted = leader
        .accept(transaction_hash)
        .expect("reserved fixture transition must succeed");
    let observed = tokio::time::timeout(
        Duration::from_secs(1),
        wait_for_submission_outcome(follower),
    )
    .await
    .expect("accepted submission must release every follower");
    let SubmissionOutcome::Accepted(observed) = observed else {
        panic!("accepted leader must publish the admitted operation")
    };
    assert_eq!(observed.binding, admitted.binding);
    assert_eq!(observed.transaction_hash, transaction_hash);

    match issuer
        .claim_submission(submission_test_binding(&request))
        .expect("admitted replay must be returned without resubmission")
    {
        SubmissionClaim::Accepted(replayed) => {
            assert_eq!(replayed.transaction_hash, transaction_hash);
            assert_eq!(replayed.binding, admitted.binding);
        }
        SubmissionClaim::Leader(_) | SubmissionClaim::Follower(_) => {
            panic!("admitted replay must never create or join another submission")
        }
    }
    let error = match issuer.claim_submission(submission_test_binding(&conflicting)) {
        Err(error) => error,
        Ok(_) => panic!("admitted operation id must stay bound to its original request"),
    };
    assert!(matches!(
        error,
        Error::AppConflict {
            code: "operation_id_conflict",
            ..
        }
    ));
    assert_eq!(issuer.admission.lock().records.len(), 1);
    assert!(issuer.admission.lock().in_flight.is_empty());
}

#[tokio::test]
async fn cancelled_submission_leader_releases_followers_for_retry() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x12);
    let leader = claim_test_leader(&issuer, &request);
    let follower = match issuer
        .claim_submission(submission_test_binding(&request))
        .expect("claim cancellation follower")
    {
        SubmissionClaim::Follower(receiver) => receiver,
        SubmissionClaim::Accepted(_) | SubmissionClaim::Leader(_) => {
            panic!("concurrent request must follow the elected leader")
        }
    };
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _leader = leader;
        let _ = ready_tx.send(());
        std::future::pending::<()>().await;
    });
    ready_rx.await.expect("leader task entered pending state");
    task.abort();
    assert!(
        task.await
            .expect_err("leader task must be cancelled")
            .is_cancelled()
    );
    retry_outcome(follower).await;

    let replacement = claim_test_leader(&issuer, &request);
    drop(replacement);
    assert!(issuer.admission.lock().in_flight.is_empty());
    assert!(issuer.admission.lock().records.is_empty());
}

#[tokio::test]
async fn panicking_submission_leader_releases_followers_without_poisoning_coordinator() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x13);
    let leader = claim_test_leader(&issuer, &request);
    let follower = match issuer
        .claim_submission(submission_test_binding(&request))
        .expect("claim panic follower")
    {
        SubmissionClaim::Follower(receiver) => receiver,
        SubmissionClaim::Accepted(_) | SubmissionClaim::Leader(_) => {
            panic!("concurrent request must follow the elected leader")
        }
    };
    let task = tokio::spawn(async move {
        let _leader = leader;
        panic!("adversarial leader panic");
    });
    assert!(task.await.expect_err("leader task must panic").is_panic());
    retry_outcome(follower).await;

    let replacement = claim_test_leader(&issuer, &request);
    drop(replacement);
    assert!(issuer.admission.lock().in_flight.is_empty());
}

#[tokio::test]
async fn stale_submission_leader_cannot_remove_a_newer_generation() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x14);
    let stale_leader = claim_test_leader(&issuer, &request);
    let operation_id = request.authorization.operation_id;
    let replacement_token = Arc::new(());
    let (replacement_updates, replacement_receiver) = watch::channel(SubmissionOutcome::Pending);
    {
        let mut admission = issuer.admission.lock();
        admission.in_flight.insert(
            operation_id,
            InFlightSubmission {
                binding: OfflineOperationRequestBinding::from_request(
                    OfflineOperationRequest::TopUp(&request),
                )
                .expect("canonical replacement binding"),
                token: Arc::clone(&replacement_token),
                updates: replacement_updates.clone(),
            },
        );
    }

    drop(stale_leader);

    let admission = issuer.admission.lock();
    let replacement = admission
        .in_flight
        .get(&operation_id)
        .expect("newer generation must survive stale leader drop");
    assert!(Arc::ptr_eq(&replacement.token, &replacement_token));
    drop(admission);
    assert!(matches!(
        &*replacement_receiver.borrow(),
        SubmissionOutcome::Pending
    ));

    issuer.admission.lock().in_flight.remove(&operation_id);
    let _ = replacement_updates.send_replace(SubmissionOutcome::Retry);
    retry_outcome(replacement_receiver).await;
}

#[tokio::test]
async fn accepted_submission_with_lost_reservation_fails_closed_and_releases_followers() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x1F);
    let stale_leader = claim_test_leader(&issuer, &request);
    let stale_follower = stale_leader.updates.subscribe();
    let operation_id = request.authorization.operation_id;
    let replacement_token = Arc::new(());
    let (replacement_updates, replacement_receiver) = watch::channel(SubmissionOutcome::Pending);
    {
        let mut admission = issuer.admission.lock();
        admission.in_flight.insert(
            operation_id,
            InFlightSubmission {
                binding: submission_test_binding(&request),
                token: Arc::clone(&replacement_token),
                updates: replacement_updates.clone(),
            },
        );
    }

    let error = stale_leader
        .accept(submission_test_hash(0x7F))
        .expect_err("a stale leader must not publish a false accepted cache transition");
    assert!(matches!(
        error,
        Error::AppServiceUnavailable {
            code: "offline_operation_admission_inconsistent",
            ..
        }
    ));
    retry_outcome(stale_follower).await;

    {
        let admission = issuer.admission.lock();
        assert!(admission.records.get(&operation_id).is_none());
        let replacement = admission
            .in_flight
            .get(&operation_id)
            .expect("newer reservation survives stale acceptance");
        assert!(Arc::ptr_eq(&replacement.token, &replacement_token));
    }
    issuer.admission.lock().in_flight.remove(&operation_id);
    let _ = replacement_updates.send_replace(SubmissionOutcome::Retry);
    retry_outcome(replacement_receiver).await;
}

#[tokio::test]
async fn closed_submission_channel_fails_safe_to_retry() {
    let (updates, receiver) = watch::channel(SubmissionOutcome::Pending);
    drop(updates);
    retry_outcome(receiver).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_and_duplicate_claim_race_never_elects_a_second_leader() {
    for seed in 0x20..0x30 {
        let issuer = submission_test_issuer();
        let request = submission_test_request(seed);
        let leader = claim_test_leader(&issuer, &request);
        let barrier = Arc::new(Barrier::new(2));
        let claim_issuer = Arc::clone(&issuer);
        let claim_request = request.clone();
        let claim_barrier = Arc::clone(&barrier);
        let claim = tokio::task::spawn_blocking(move || {
            claim_barrier.wait();
            claim_issuer.claim_submission(submission_test_binding(&claim_request))
        });
        barrier.wait();
        let admitted = leader
            .accept(submission_test_hash(seed))
            .expect("reserved race winner transition must succeed");
        match claim
            .await
            .expect("duplicate claim task")
            .expect("duplicate claim must not fail")
        {
            SubmissionClaim::Accepted(record) => {
                assert_eq!(record.transaction_hash, admitted.transaction_hash);
            }
            SubmissionClaim::Follower(receiver) => {
                let outcome = wait_for_submission_outcome(receiver).await;
                assert!(matches!(
                    outcome,
                    SubmissionOutcome::Accepted(ref record)
                        if record.transaction_hash == admitted.transaction_hash
                ));
            }
            SubmissionClaim::Leader(_) => {
                panic!("admission race elected a duplicate submission leader")
            }
        }
    }
}

#[tokio::test]
async fn duplicate_submission_waiter_observes_only_terminal_coordinator_outcomes() {
    let (updates, receiver) = watch::channel(SubmissionOutcome::Pending);
    let waiter = tokio::spawn(wait_for_submission_outcome(receiver));
    tokio::task::yield_now().await;
    assert!(
        !waiter.is_finished(),
        "a duplicate caller must not treat an in-flight reservation as accepted"
    );

    let _ = updates.send_replace(SubmissionOutcome::Retry);
    assert!(matches!(
        waiter.await.expect("waiter task"),
        SubmissionOutcome::Retry
    ));
}

#[test]
fn v4_snapshot_admission_authenticates_exact_release_without_global_backend_flag() {
    let runtime_source = include_str!("../offline_commands.rs")
        .split("#[cfg(test)]")
        .next()
        .expect("offline command runtime source");
    assert!(
        !runtime_source.contains("KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE"),
        "Torii V4 admission must authenticate a concrete release instead of treating compile capability as runtime readiness",
    );
    assert!(
        runtime_source.contains("resolve_kagemusha_recursive_transaction_release_v4")
            && runtime_source.contains("ensure_kagemusha_v4_transaction_release"),
        "Torii V4 admission must authenticate the exact activated release",
    );
    assert_eq!(
        runtime_source
            .matches("resolve_kagemusha_recursive_transaction_release_v4")
            .count(),
        3,
        "top-up, redemption parent, and optional redemption change each resolve an exact binding",
    );
    assert!(
        runtime_source.contains("&request.bundle.statement.artifact_binding")
            && runtime_source.contains("&change.bundle.statement.artifact_binding"),
        "redemption must authenticate parent and change bindings independently",
    );
}

#[test]
fn v4_issuance_window_distinguishes_historic_redemption_from_new_notes() {
    ensure_kagemusha_v4_issuance_window(false, false)
        .expect("full redemption remains valid after parent issuance withdrawal");
    for operation in ["top-up", "redemption change"] {
        let error = ensure_kagemusha_v4_issuance_window(false, true)
            .expect_err("new note issuance must reject a withdrawn release");
        assert!(
            matches!(
                &error,
                Error::AppServiceUnavailable {
                    code: "offline_recursive_release_outside_issuance_window",
                    ..
                }
            ),
            "unexpected {operation} error: {error:?}",
        );
    }
}

#[test]
fn v4_rotated_change_accepts_withdrawn_parent_and_active_successor() {
    ensure_kagemusha_v4_issuance_window(false, false)
        .expect("the exact withdrawn parent remains valid for redemption");
    ensure_kagemusha_v4_issuance_window(true, true)
        .expect("an independently selected active successor may issue change");
}

#[test]
fn operation_ids_use_one_canonical_path_spelling() {
    let operation_id = [0xAB; 32];
    let encoded = "ab".repeat(32);
    assert_eq!(
        parse_operation_id(&encoded).expect("canonical id"),
        operation_id
    );
    assert_eq!(
        offline_operation_status_uri(operation_id),
        format!("/v1/offline/operations/{encoded}")
    );
    let uppercase = "AB".repeat(32);
    let non_hex = "gg".repeat(32);
    let zero = "00".repeat(32);
    for invalid in ["ab", uppercase.as_str(), non_hex.as_str(), zero.as_str()] {
        assert!(
            parse_operation_id(invalid).is_err(),
            "invalid id: {invalid}"
        );
    }
}

#[test]
fn idempotency_key_must_equal_the_signed_operation_id() {
    let operation_id = [0x11; 32];
    let mut headers = HeaderMap::new();
    let zero_error =
        require_idempotency_key(&headers, [0; 32]).expect_err("zero signed operation id must fail");
    assert!(matches!(
        zero_error,
        Error::AppQueryValidation {
            code: "operation_id_invalid",
            ..
        }
    ));
    let error = require_idempotency_key(&headers, operation_id)
        .expect_err("missing idempotency key must fail");
    assert!(matches!(
        error,
        Error::AppQueryValidation {
            code: "idempotency_key_missing",
            ..
        }
    ));

    headers.insert(
        "idempotency-key",
        axum::http::HeaderValue::from_static(
            "1111111111111111111111111111111111111111111111111111111111111111",
        ),
    );
    require_idempotency_key(&headers, operation_id).expect("matching idempotency key");

    headers.append(
        "idempotency-key",
        axum::http::HeaderValue::from_static(
            "1111111111111111111111111111111111111111111111111111111111111111",
        ),
    );
    let error = require_idempotency_key(&headers, operation_id)
        .expect_err("duplicate idempotency keys must fail");
    assert!(matches!(
        error,
        Error::AppQueryValidation {
            code: "idempotency_key_invalid",
            ..
        }
    ));
    headers.remove("idempotency-key");

    for malformed in [
        "11",
        "111111111111111111111111111111111111111111111111111111111111111g",
        "111111111111111111111111111111111111111111111111111111111111111A",
    ] {
        headers.insert(
            "idempotency-key",
            axum::http::HeaderValue::from_str(malformed).expect("ASCII fixture header"),
        );
        let error = require_idempotency_key(&headers, operation_id)
            .expect_err("malformed idempotency keys must fail validation");
        assert!(matches!(
            error,
            Error::AppQueryValidation {
                code: "idempotency_key_invalid",
                ..
            }
        ));
    }

    headers.insert(
        "idempotency-key",
        axum::http::HeaderValue::from_static(
            "2222222222222222222222222222222222222222222222222222222222222222",
        ),
    );
    let error = require_idempotency_key(&headers, operation_id)
        .expect_err("mismatched idempotency key must fail");
    assert!(matches!(
        error,
        Error::AppConflict {
            code: "idempotency_key_conflict",
            ..
        }
    ));
}

#[test]
fn only_duplicate_queue_outcomes_enter_idempotent_recovery() {
    for source in [
        iroha_core::queue::Error::InBlockchain,
        iroha_core::queue::Error::IsInQueue,
    ] {
        let error = Error::PushIntoQueue {
            source: Box::new(source),
            backpressure: iroha_core::queue::BackpressureState::default(),
        };
        assert!(is_duplicate_queue_admission_error(&error));
    }

    for source in [
        iroha_core::queue::Error::Full,
        iroha_core::queue::Error::LatencySaturated,
        iroha_core::queue::Error::MaximumTransactionsPerUser,
        iroha_core::queue::Error::Expired,
    ] {
        let error = Error::PushIntoQueue {
            source: Box::new(source),
            backpressure: iroha_core::queue::BackpressureState::default(),
        };
        assert!(
            !is_duplicate_queue_admission_error(&error),
            "non-duplicate queue failure must retain its original semantics: {error}"
        );
    }
    assert!(!is_duplicate_queue_admission_error(&operation_id_conflict()));
}

#[test]
fn operation_binding_covers_the_full_typed_request_and_route() {
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct RequestFixture {
        operation_id: [u8; 32],
        amount: u64,
    }

    let original = RequestFixture {
        operation_id: [0x11; 32],
        amount: 7,
    };
    let identical = original;
    let different_amount = RequestFixture {
        amount: 8,
        ..original
    };
    let top_up = OfflineOperationRequest::<&RequestFixture, &RequestFixture>::TopUp(&original);
    let identical_top_up =
        OfflineOperationRequest::<&RequestFixture, &RequestFixture>::TopUp(&identical);
    let changed_top_up =
        OfflineOperationRequest::<&RequestFixture, &RequestFixture>::TopUp(&different_amount);
    let different_route =
        OfflineOperationRequest::<&RequestFixture, &RequestFixture>::Redeem(&identical);

    ensure_same_offline_request(&top_up, &identical_top_up)
        .expect("identical typed request is an idempotent replay");
    for mismatch in [&changed_top_up, &different_route] {
        let error = ensure_same_offline_request(&top_up, mismatch)
            .expect_err("a changed field or route must conflict");
        assert!(matches!(
            error,
            Error::AppConflict {
                code: "operation_id_conflict",
                ..
            }
        ));
    }
}

#[test]
fn admission_registry_retention_has_an_inclusive_saturating_boundary() {
    let expires_at_ms = 1_000_u64;
    let retained_until = expires_at_ms.saturating_add(OFFLINE_OPERATION_RETENTION_AFTER_EXPIRY_MS);
    assert!(offline_operation_is_retained(expires_at_ms, retained_until));
    assert!(!offline_operation_is_retained(
        expires_at_ms,
        retained_until + 1
    ));
    assert!(offline_operation_is_retained(u64::MAX, u64::MAX));
}

#[test]
fn transaction_signing_failure_does_not_expose_the_signer_error() {
    let error = offline_transaction_signing_error(
        "offline_redeem_transaction",
        "sensitive signer backend detail",
    );
    let Error::Query(ValidationFail::InternalError(message)) = error else {
        panic!("signer failure must remain a typed internal error")
    };
    assert_eq!(
        message,
        "Offline operation signer failed to sign the transaction."
    );
    assert!(!message.contains("sensitive"));
}

#[test]
fn admitted_bindings_are_fixed_size_and_cover_every_canonical_request_byte() {
    assert!(
        !std::mem::needs_drop::<OfflineOperationRequestBinding>(),
        "a binding must not own request buffers"
    );
    assert!(
        !std::mem::needs_drop::<AdmittedOfflineOperationRecord>(),
        "an admitted record must not own request buffers"
    );
    assert!(
        std::mem::size_of::<AdmittedOfflineOperationRecord>() <= 128,
        "the admitted record unexpectedly grew beyond its fixed-size metadata budget"
    );

    let mut request = submission_test_request(0x44);
    request.shield_evidence.proof.proof.bytes = vec![0xA5; 2 * 1024 * 1024];
    let original =
        OfflineOperationRequestBinding::from_request(OfflineOperationRequest::TopUp(&request))
            .expect("canonical large request binding");
    request.shield_evidence.proof.proof.bytes[1_048_576] ^= 0xFF;
    let changed =
        OfflineOperationRequestBinding::from_request(OfflineOperationRequest::TopUp(&request))
            .expect("canonical changed request binding");

    assert_eq!(original.operation_id, changed.operation_id);
    assert_ne!(
        original.canonical_request_digest, changed.canonical_request_digest,
        "a changed byte in a multi-MiB request must change the retained binding"
    );
    assert!(matches!(
        ensure_same_offline_request_binding(&original, &changed),
        Err(Error::AppConflict {
            code: "operation_id_conflict",
            ..
        })
    ));
}

#[test]
fn count_capacity_covers_admitted_and_in_flight_without_evicting_replays() {
    let issuer = submission_test_issuer_with_limits(2, 2 * ADMITTED_OPERATION_ACCOUNTED_BYTES);
    let admitted_request = submission_test_request(0x01);
    let admitted_binding = submission_test_binding(&admitted_request);
    claim_test_leader(&issuer, &admitted_request)
        .accept(submission_test_hash(0x71))
        .expect("reserved admitted fixture transition");
    let pending_request = submission_test_request(0x02);
    let pending_binding = submission_test_binding(&pending_request);
    let pending_leader = claim_test_leader(&issuer, &pending_request);

    assert!(matches!(
        issuer
            .claim_submission(admitted_binding)
            .expect("an admitted replay bypasses capacity"),
        SubmissionClaim::Accepted(_)
    ));
    assert!(matches!(
        issuer
            .claim_submission(pending_binding)
            .expect("an in-flight replay bypasses capacity"),
        SubmissionClaim::Follower(_)
    ));

    let mut conflicting = pending_binding;
    conflicting.canonical_request_digest[0] ^= 1;
    assert!(matches!(
        issuer.claim_submission(conflicting),
        Err(Error::AppConflict {
            code: "operation_id_conflict",
            ..
        })
    ));

    let capacity_error =
        match issuer.claim_submission(submission_test_binding(&submission_test_request(0x03))) {
            Err(error) => error,
            Ok(_) => panic!("a third identity must fail closed at capacity"),
        };
    assert!(matches!(
        &capacity_error,
        Error::AppServiceUnavailable {
            code: "offline_operation_capacity_exhausted",
            ..
        }
    ));
    assert_eq!(
        capacity_error.into_response().status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );

    pending_leader
        .accept(submission_test_hash(0x72))
        .expect("reserved pending fixture transition");
    let admission = issuer.admission.lock();
    assert_eq!(admission.records.len(), 2);
    assert!(admission.in_flight.is_empty());
    assert_eq!(admission.tracked_entries(), 2);
    assert_eq!(
        admission.accounted_bytes(),
        2 * ADMITTED_OPERATION_ACCOUNTED_BYTES
    );
}

#[test]
fn byte_capacity_bounds_stalled_reservations_and_releases_on_drop() {
    let issuer = submission_test_issuer_with_limits(32, ADMITTED_OPERATION_ACCOUNTED_BYTES);
    let first = submission_test_request(0x11);
    let first_leader = claim_test_leader(&issuer, &first);
    let error =
        match issuer.claim_submission(submission_test_binding(&submission_test_request(0x12))) {
            Err(error) => error,
            Ok(_) => panic!("the byte budget permits only one reservation"),
        };
    assert!(matches!(
        error,
        Error::AppServiceUnavailable {
            code: "offline_operation_capacity_exhausted",
            ..
        }
    ));
    drop(first_leader);

    let replacement = claim_test_leader(&issuer, &submission_test_request(0x12));
    assert_eq!(issuer.admission.lock().tracked_entries(), 1);
    drop(replacement);
    assert_eq!(issuer.admission.lock().tracked_entries(), 0);
}

#[test]
fn concurrent_unique_claims_cannot_overbook_admission_capacity() {
    const CAPACITY: usize = 8;
    const ATTEMPTS: usize = 32;
    let issuer =
        submission_test_issuer_with_limits(CAPACITY, CAPACITY * ADMITTED_OPERATION_ACCOUNTED_BYTES);
    let barrier = Arc::new(Barrier::new(ATTEMPTS));
    let mut handles = Vec::with_capacity(ATTEMPTS);
    for index in 0..ATTEMPTS {
        let claim_issuer = Arc::clone(&issuer);
        let claim_barrier = Arc::clone(&barrier);
        let request =
            submission_test_request(u8::try_from(index + 0x40).expect("fixture seed fits u8"));
        handles.push(std::thread::spawn(move || {
            let binding = submission_test_binding(&request);
            claim_barrier.wait();
            claim_issuer.claim_submission(binding)
        }));
    }

    let mut leaders = Vec::with_capacity(CAPACITY);
    let mut rejected = 0;
    for handle in handles {
        match handle.join().expect("claim thread must not panic") {
            Ok(SubmissionClaim::Leader(leader)) => leaders.push(leader),
            Err(Error::AppServiceUnavailable {
                code: "offline_operation_capacity_exhausted",
                ..
            }) => rejected += 1,
            Ok(SubmissionClaim::Accepted(_) | SubmissionClaim::Follower(_)) => {
                panic!("unique operation ids cannot be replays")
            }
            Err(error) => panic!("unexpected claim error: {error:?}"),
        }
    }

    assert_eq!(leaders.len(), CAPACITY);
    assert_eq!(rejected, ATTEMPTS - CAPACITY);
    {
        let admission = issuer.admission.lock();
        assert_eq!(admission.tracked_entries(), CAPACITY);
        assert_eq!(admission.in_flight.len(), CAPACITY);
        assert_eq!(
            admission.accounted_bytes(),
            CAPACITY * ADMITTED_OPERATION_ACCOUNTED_BYTES
        );
    }
    drop(leaders);
    assert_eq!(issuer.admission.lock().tracked_entries(), 0);
}

#[test]
fn admission_registry_prunes_only_past_retention_and_never_capacity_evicts() {
    let mut registry = OfflineOperationRegistry::new(
        NonZeroUsize::new(1).expect("positive count"),
        NonZeroUsize::new(ADMITTED_OPERATION_ACCOUNTED_BYTES).expect("positive bytes"),
    );
    let expires_at = 10;
    registry.insert_reserved(admitted_record_fixture(0x31, 1, expires_at));
    let retained_until = expires_at + OFFLINE_OPERATION_RETENTION_AFTER_EXPIRY_MS;
    registry.prune_expired(retained_until);
    assert!(registry.get(&[0x31; 32]).is_some());
    assert!(!registry.has_capacity_for_new_operation());

    registry.prune_expired(retained_until + 1);
    assert!(registry.records.is_empty());
    assert!(registry.has_capacity_for_new_operation());
}

#[test]
fn retention_pruning_leaves_queue_and_kura_records_authoritative_for_conflicts() {
    let issuer = submission_test_issuer();
    let mut original = submission_test_request(0x35);
    original.authorization.expires_at_ms = 10;
    let operation_id = original.authorization.operation_id;
    let transaction = submission_test_transaction(vec![original.clone()]);
    let recovered =
        offline_operation_record_in_transaction(&transaction, &issuer.authority, operation_id)
            .expect("authoritative transaction retains the complete request");

    let mut registry = OfflineOperationRegistry::new(
        NonZeroUsize::new(1).expect("positive count"),
        NonZeroUsize::new(ADMITTED_OPERATION_ACCOUNTED_BYTES).expect("positive bytes"),
    );
    let admitted = AdmittedOfflineOperationRecord {
        binding: recovered.binding().expect("canonical recovered binding"),
        transaction_hash: recovered.transaction_hash,
    };
    registry.insert_reserved(admitted);
    registry.prune_expired(10 + OFFLINE_OPERATION_RETENTION_AFTER_EXPIRY_MS + 1);
    assert!(
        registry.get(&operation_id).is_none(),
        "fixture prunes only after the normative retention window"
    );

    ensure_same_offline_request(
        &recovered.request.as_ref(),
        &OfflineOperationRequest::TopUp(&original),
    )
    .expect("identical authoritative replay remains idempotent");
    let mut conflicting = original;
    conflicting
        .artifact_binding
        .generation
        .push_str("-conflict");
    assert!(matches!(
        ensure_same_offline_request(
            &recovered.request.as_ref(),
            &OfflineOperationRequest::TopUp(&conflicting),
        ),
        Err(Error::AppConflict {
            code: "operation_id_conflict",
            ..
        })
    ));
}

#[test]
fn admitted_binding_recovery_rejects_digest_or_transaction_mismatch() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x37);
    let transaction = submission_test_transaction(vec![request]);
    let recovered =
        offline_operation_record_in_transaction(&transaction, &issuer.authority, [0x37; 32])
            .expect("recover admitted fixture");
    let matching = AdmittedOfflineOperationRecord {
        binding: recovered.binding().expect("canonical binding"),
        transaction_hash: recovered.transaction_hash,
    };
    ensure_admitted_operation_matches_recovered_record(&matching, &recovered)
        .expect("matching authoritative record");

    let mut wrong_digest = matching.clone();
    wrong_digest.binding.canonical_request_digest[0] ^= 1;
    let mut wrong_hash = matching;
    wrong_hash.transaction_hash = submission_test_hash(0x38);
    for adversarial in [wrong_digest, wrong_hash] {
        let error = ensure_admitted_operation_matches_recovered_record(&adversarial, &recovered)
            .expect_err("mismatched metadata must fail closed");
        assert!(matches!(
            error,
            Error::AppServiceUnavailable {
                code: "offline_operation_index_inconsistent",
                ..
            }
        ));
    }
}

#[test]
fn applied_kagemusha_v4_finality_preserves_requested_operation_id() {
    let operation_id = [0x5A; 32];
    let finality =
        kagemusha_v4_applied_finality(operation_id, "transaction-hash".to_owned(), 7, 11);

    assert_eq!(finality.operation_id, operation_id);
    assert_eq!(finality.transaction_hash, "transaction-hash");
    assert_eq!(finality.finalized_block_height, 7);
    assert_eq!(finality.outcome, KagemushaV2TerminalOutcome::Applied);
    assert_eq!(finality.server_time_ms, 11);
}

#[tokio::test]
async fn canonical_operation_references_and_applied_redeem_status_preserve_operation_id() {
    let operation_id = [0x5B; 32];
    let transaction_hash = submission_test_hash(0x6B).to_string();
    let make_reference = || {
        crate::utils::with_current_response_format(crate::utils::ResponseFormat::Json, async {
            offline_operation_reference_response(
                operation_id,
                OfflineOperationKind::Redeem,
                transaction_hash.clone(),
                17,
            )
            .expect("build accepted operation reference")
        })
    };

    let first = make_reference().await;
    let replay = make_reference().await;
    assert_eq!(first.status(), axum::http::StatusCode::ACCEPTED);
    assert_eq!(replay.status(), axum::http::StatusCode::ACCEPTED);
    for response in [&first, &replay] {
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some(offline_operation_status_uri(operation_id).as_str())
        );
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
    }
    let first_json = response_json(first).await;
    let replay_json = response_json(replay).await;
    assert_eq!(
        first_json, replay_json,
        "an exact replay must return the same operation resource"
    );
    assert_eq!(
        first_json
            .get("operation_id")
            .and_then(norito::json::Value::as_str),
        Some(hex::encode(operation_id).as_str())
    );
    assert_eq!(
        first_json
            .get("status_uri")
            .and_then(norito::json::Value::as_str),
        Some(offline_operation_status_uri(operation_id).as_str())
    );

    let applied =
        crate::utils::with_current_response_format(crate::utils::ResponseFormat::Json, async {
            respond_with_offline_operation_status(OfflineOperationStatus::Applied {
                operation_id: hex::encode(operation_id),
                result: OfflineOperationResult::Redeem(OfflineRedeemResult {
                    transaction_hash: transaction_hash.clone(),
                    finalized_block_height: 23,
                    server_time_ms: 29,
                }),
            })
        })
        .await;
    assert!(
        applied
            .headers()
            .get(axum::http::header::RETRY_AFTER)
            .is_none(),
        "a terminal operation must never tell clients to keep polling"
    );
    let applied_json = response_json(applied).await;
    assert_eq!(
        applied_json
            .get("state")
            .and_then(norito::json::Value::as_str),
        Some("applied")
    );
    assert_eq!(
        applied_json
            .get("value")
            .and_then(norito::json::Value::as_object)
            .and_then(|value| value.get("operation_id"))
            .and_then(norito::json::Value::as_str),
        Some(hex::encode(operation_id).as_str())
    );
    let applied_json_text =
        norito::json::to_string(&applied_json).expect("response JSON must re-serialize");
    assert!(
        !applied_json_text.contains("topup_anchor"),
        "an applied redeem result must not regain an unused top-up field"
    );
}

#[test]
fn terminal_finality_requires_nonzero_exact_identity_hash_height_and_time() {
    let issuer = submission_test_issuer();
    let request = submission_test_request(0x2A);
    let operation_id = request.authorization.operation_id;
    let transaction = submission_test_transaction(vec![request]);
    let record =
        offline_operation_record_in_transaction(&transaction, &issuer.authority, operation_id)
            .expect("fixture operation must be recoverable");
    let matching =
        kagemusha_v4_applied_finality(operation_id, record.transaction_hash.to_string(), 41, 43);
    ensure_kagemusha_v4_terminal_finality_matches_record(&record, &matching)
        .expect("matching canonical finality");
    let rejected = kagemusha_v4_committed_finality(
        operation_id,
        record.transaction_hash.to_string(),
        41,
        43,
        Some("canonical rejection".to_owned()),
    );
    ensure_kagemusha_v4_terminal_finality_matches_record(&record, &rejected)
        .expect("a canonical rejection is terminal finality, not incomplete finality");

    for (label, finality) in [
        (
            "zero operation identity",
            KagemushaV2CommittedFinality {
                operation_id: [0; 32],
                ..matching.clone()
            },
        ),
        (
            "operation identity",
            KagemushaV2CommittedFinality {
                operation_id: [0x2B; 32],
                ..matching.clone()
            },
        ),
        (
            "transaction hash",
            KagemushaV2CommittedFinality {
                transaction_hash: submission_test_hash(0x2C).to_string(),
                ..matching.clone()
            },
        ),
        (
            "block height",
            KagemushaV2CommittedFinality {
                finalized_block_height: 0,
                ..matching.clone()
            },
        ),
        (
            "block timestamp",
            KagemushaV2CommittedFinality {
                server_time_ms: 0,
                ..matching.clone()
            },
        ),
    ] {
        let error = ensure_kagemusha_v4_terminal_finality_matches_record(&record, &finality)
            .expect_err("terminal mismatch must fail closed");
        match &error {
            Error::AppServiceUnavailable { code, .. } => {
                assert_eq!(*code, "offline_operation_index_inconsistent", "{label}");
            }
            other => panic!("{label} returned the wrong error class: {other:?}"),
        }
        assert_eq!(
            error.into_response().status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "{label}"
        );
    }
}

#[tokio::test]
async fn rejected_and_expired_pipeline_entries_are_terminal_without_retry() {
    let operation_id = [0x2F; 32];
    let transaction_hash = submission_test_hash(0x3F);
    for kind in [
        crate::PipelineStatusKind::Rejected,
        crate::PipelineStatusKind::Expired,
    ] {
        let entry = crate::PipelineStatusEntry::fresh(kind, None, None);
        let status = terminal_rejected_or_expired_offline_operation_status(
            &entry,
            operation_id,
            KagemushaV2OperationKind::Redeem,
            &transaction_hash,
        )
        .expect("rejected and expired cache entries are terminal");
        let response =
            crate::utils::with_current_response_format(crate::utils::ResponseFormat::Json, async {
                respond_with_offline_operation_status(status)
            })
            .await;
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        assert!(
            response
                .headers()
                .get(axum::http::header::RETRY_AFTER)
                .is_none(),
            "{kind:?} must resolve immediately instead of masquerading as pending"
        );
        let value = response_json(response).await;
        assert_eq!(
            value.get("state").and_then(norito::json::Value::as_str),
            Some("rejected"),
            "{kind:?}"
        );
        assert_eq!(
            value
                .get("value")
                .and_then(norito::json::Value::as_object)
                .and_then(|value| value.get("operation_id"))
                .and_then(norito::json::Value::as_str),
            Some(hex::encode(operation_id).as_str()),
            "{kind:?}"
        );
    }
    for kind in [
        crate::PipelineStatusKind::Queued,
        crate::PipelineStatusKind::Approved,
        crate::PipelineStatusKind::Committed,
        crate::PipelineStatusKind::Applied,
    ] {
        let entry = crate::PipelineStatusEntry::fresh(kind, None, None);
        assert!(
            terminal_rejected_or_expired_offline_operation_status(
                &entry,
                operation_id,
                KagemushaV2OperationKind::Redeem,
                &transaction_hash,
            )
            .is_none(),
            "{kind:?} must not be synthesized as a rejection"
        );
    }
}

#[test]
fn unproven_pending_state_fails_closed_after_signed_expiry() {
    ensure_unproven_pending_window_is_live(9_999, 10_000)
        .expect("a pre-expiry operation may still acquire authoritative provenance");
    ensure_unproven_pending_window_is_live(10_000, 10_000)
        .expect("the signed expiry boundary is inclusive");

    let error = ensure_unproven_pending_window_is_live(10_001, 10_000)
        .expect_err("an expired operation without provenance must not remain pending forever");
    assert!(matches!(
        &error,
        Error::AppServiceUnavailable {
            code: "offline_operation_index_inconsistent",
            ..
        }
    ));
    assert_eq!(
        error.into_response().status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
}

#[test]
fn kagemusha_v4_anchor_finality_binding_rejects_identity_hash_or_height_mismatch() {
    let operation_id = [0x31; 32];
    let transaction_hash = submission_test_hash(0x73);
    let anchor_transaction_hash = *transaction_hash.as_ref();
    ensure_kagemusha_v4_anchor_finality_binding(
        operation_id,
        anchor_transaction_hash,
        42,
        operation_id,
        &transaction_hash,
        42,
    )
    .expect("matching anchor and finality");

    for (case, anchor_operation_id, anchor_hash, anchor_height, finalized_height) in [
        (
            "operation id mismatch",
            [0x32; 32],
            anchor_transaction_hash,
            42,
            42,
        ),
        (
            "transaction hash mismatch",
            operation_id,
            [0x75; 32],
            42,
            42,
        ),
        (
            "height mismatch",
            operation_id,
            anchor_transaction_hash,
            43,
            42,
        ),
        (
            "zero finality height",
            operation_id,
            anchor_transaction_hash,
            0,
            0,
        ),
    ] {
        let result = ensure_kagemusha_v4_anchor_finality_binding(
            anchor_operation_id,
            anchor_hash,
            anchor_height,
            operation_id,
            &transaction_hash,
            finalized_height,
        );
        let error = match result {
            Err(error) => error,
            Ok(()) => panic!("{case} must fail closed"),
        };
        match &error {
            Error::AppServiceUnavailable { code, .. } => {
                assert_eq!(*code, "offline_operation_index_inconsistent");
            }
            other => panic!("anchor mismatch returned the wrong error class: {other:?}"),
        }
        assert_eq!(
            error.into_response().status(),
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        );
    }

    let zero_transaction_hash = submission_test_hash(0);
    let error = ensure_kagemusha_v4_anchor_finality_binding(
        [0; 32],
        [0; 32],
        42,
        [0; 32],
        &zero_transaction_hash,
        42,
    )
    .expect_err("matching all-zero identities must still fail closed");
    assert!(matches!(
        error,
        Error::AppServiceUnavailable {
            code: "offline_operation_index_inconsistent",
            ..
        }
    ));
}

#[test]
fn authorization_refresh_cannot_alias_a_second_anchor_or_bypass_exact_replay() {
    let original = submission_test_request(0x33);
    let mut refreshed = original.clone();
    refreshed.authorization.issued_at_ms = 2;
    refreshed.authorization.expires_at_ms = u64::MAX - 1;

    assert_eq!(
        kagemusha_v4_anchor_state_key(original.authorization.operation_id)
            .expect("original anchor key"),
        kagemusha_v4_anchor_state_key(refreshed.authorization.operation_id)
            .expect("refreshed anchor key"),
        "one operation id has exactly one direct canonical anchor key"
    );
    assert!(
        kagemusha_v4_anchor_state_key([0; 32]).is_err(),
        "the all-zero operation id must never address chain state"
    );

    let original_binding = submission_test_binding(&original);
    let refreshed_binding = submission_test_binding(&refreshed);
    assert_eq!(
        original_binding.operation_id,
        refreshed_binding.operation_id
    );
    assert_ne!(
        original_binding.canonical_request_digest, refreshed_binding.canonical_request_digest,
        "changing the signed authorization window changes the exact request binding"
    );
    assert!(matches!(
        ensure_same_offline_request_binding(&original_binding, &refreshed_binding),
        Err(Error::AppConflict {
            code: "operation_id_conflict",
            ..
        })
    ));
}

#[test]
fn kagemusha_v4_rejection_detail_formats_borrowed_reason() {
    assert_eq!(kagemusha_v4_rejection_detail(None), "no rejection reason");

    let rejection = TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
        "fixture rejection".to_owned(),
    ));
    assert_eq!(
        kagemusha_v4_rejection_detail(Some(&rejection)),
        rejection.to_string()
    );

    let adversarial = TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
        "attacker-controlled\nmessage".to_owned(),
    ));
    let message = kagemusha_v4_rejection_detail(Some(&adversarial));
    assert_eq!(message, adversarial.to_string());
    assert_eq!(message, "Validation failed");
    assert!(!message.contains("attacker-controlled"));
    assert!(!message.contains('\n'));
    assert!(crate::utils::is_valid_error_message(&message));
}

#[test]
fn terminal_rejection_messages_replace_control_characters_before_nesting() {
    const FALLBACK: &str = "The offline operation was rejected.";

    for adversarial in [
        "line\nbreak",
        "carriage\rreturn",
        "tab\tseparated",
        "nul\0byte",
        "next-line\u{85}control",
    ] {
        let message = canonical_offline_rejection_message(adversarial.to_owned());
        assert_eq!(message, FALLBACK, "input={adversarial:?}");
        assert!(crate::utils::is_valid_error_message(&message));
    }

    let finality = kagemusha_v4_committed_finality(
        [0x2D; 32],
        submission_test_hash(0x2E).to_string(),
        47,
        53,
        Some("attacker-controlled\nterminal rejection".to_owned()),
    );
    let KagemushaV2TerminalOutcome::Rejected(message) = finality.outcome else {
        panic!("a rejected finality fixture must remain rejected")
    };
    assert_eq!(message, FALLBACK);
    assert!(crate::utils::is_valid_error_message(&message));
}
