use std::{collections::VecDeque, fs, path::Path};

use ed25519_dalek::{Signer, SigningKey};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::sorafs::reputation::{
    PorTerminalStatusV1, REPUTATION_JOURNAL_AUTHORITY_POLICY_VERSION_V1,
    ReputationJournalFinalizedEventV1, StreamTokenExcludedKindV1,
    StreamTokenValidationBindingV1, StreamTokenValidationStatusV1,
};
use sorafs_manifest::reputation::{
    REPUTATION_PROVIDER_INPUT_VERSION_V1, REPUTATION_PROVIDER_METRICS_VERSION_V1,
    ReputationProviderInputV1, ReputationProviderMetricsV1, ReputationReserveStageV1,
    ReputationWeightsV1, build_reputation_snapshot,
    signed::{
        REPUTATION_SNAPSHOT_TRUST_POLICY_VERSION_V1, REPUTATION_TRUSTED_SIGNER_VERSION_V1,
        ReputationScoringEvidenceV1, ReputationSnapshotSignatureV1, ReputationTrustedSignerV1,
        SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
    },
};
use sorafs_manifest::{GOVERNANCE_DAG_HEAD_VERSION_V1, GovernanceSignatureAlgorithm};
use tempfile::TempDir;

use super::*;

const FINALIZED_AT_MS: u64 = 1_800_000_010_000;

fn account(seed: u8) -> AccountId {
    let keypair = KeyPair::try_from_seed(vec![seed.max(1); 32], Algorithm::Ed25519)
        .expect("derive deterministic account");
    AccountId::new(keypair.public_key().clone())
}

const fn provider(seed: u8) -> ProviderId {
    ProviderId::new([seed; 32])
}

fn journal_authority_policy() -> ReputationJournalAuthorityPolicyV1 {
    ReputationJournalAuthorityPolicyV1 {
        version: REPUTATION_JOURNAL_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        por_recorder_authority: account(1),
        dispute_recorder_authority: account(2),
        token_recorder_authority: account(3),
        max_source_age_ms: 24 * 60 * 60 * 1_000,
    }
}

fn producer_policy() -> ReputationJournalProducerPolicyV1 {
    ReputationJournalProducerPolicyV1::strict_v1(
        ChainId::from("reputation-runtime-test"),
        journal_authority_policy(),
    )
    .expect("valid producer policy")
}

const SEALED_CHECKPOINT_HANDLE: &str = "sealed://sorafs/reputation/journal-primary";
const SEALED_CHECKPOINT_POLICY_DIGEST: [u8; 32] = [0xAC; 32];

fn sealed_checkpoint_policy() -> ReputationJournalCheckpointSealingPolicyV1 {
    ReputationJournalCheckpointSealingPolicyV1::try_new(
        SEALED_CHECKPOINT_HANDLE.to_owned(),
        REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
        SEALED_CHECKPOINT_POLICY_DIGEST,
    )
    .expect("valid sealed checkpoint policy")
}

#[derive(Debug)]
struct TestJournalCheckpointRuntime {
    latest: Mutex<Option<ReputationJournalSealedCheckpointRecordV1>>,
    next_cas_error: Mutex<Option<ReputationJournalCheckpointExternalErrorV1>>,
    commit_ambiguous: AtomicBool,
    cas_calls: AtomicU64,
}

impl TestJournalCheckpointRuntime {
    fn new() -> Self {
        Self {
            latest: Mutex::new(None),
            next_cas_error: Mutex::new(None),
            commit_ambiguous: AtomicBool::new(false),
            cas_calls: AtomicU64::new(0),
        }
    }

    fn arm_cas_error(
        &self,
        error: ReputationJournalCheckpointExternalErrorV1,
        commit_ambiguous: bool,
    ) {
        *self
            .next_cas_error
            .lock()
            .expect("checkpoint CAS error lock") = Some(error);
        self.commit_ambiguous
            .store(commit_ambiguous, Ordering::Release);
    }

    fn latest(&self) -> Option<ReputationJournalSealedCheckpointRecordV1> {
        self.latest.lock().expect("sealed checkpoint lock").clone()
    }
}

impl ReputationRuntimeProviderV1 for TestJournalCheckpointRuntime {
    fn handle(&self) -> &str {
        SEALED_CHECKPOINT_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(ReputationRuntimeProviderQualificationV1::new(
            REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
            SEALED_CHECKPOINT_POLICY_DIGEST,
        ))
    }
}

impl ReputationJournalCheckpointRuntimeV1 for TestJournalCheckpointRuntime {
    fn load_latest(
        &self,
    ) -> Result<
        Option<ReputationJournalSealedCheckpointRecordV1>,
        ReputationJournalCheckpointExternalErrorV1,
    > {
        Ok(self.latest())
    }

    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &ReputationJournalSealedCheckpointRecordV1,
    ) -> Result<(), ReputationJournalCheckpointExternalErrorV1> {
        self.cas_calls.fetch_add(1, Ordering::Relaxed);
        let mut latest = self.latest.lock().expect("sealed checkpoint lock");
        if latest
            .as_ref()
            .map(ReputationJournalSealedCheckpointRecordV1::revision)
            != expected_revision
        {
            return Err(ReputationJournalCheckpointExternalErrorV1::Rejected);
        }
        if let Some(error) = self
            .next_cas_error
            .lock()
            .expect("checkpoint CAS error lock")
            .take()
        {
            if error == ReputationJournalCheckpointExternalErrorV1::Ambiguous
                && self.commit_ambiguous.load(Ordering::Acquire)
            {
                *latest = Some(next.clone());
            }
            return Err(error);
        }
        *latest = Some(next.clone());
        Ok(())
    }
}

fn authority_record(
    policy: ReputationJournalAuthorityPolicyV1,
    activated_at_unix_ms: u64,
) -> ReputationJournalAuthorityPolicyRecordV1 {
    ReputationJournalAuthorityPolicyRecordV1::try_new(
        policy,
        account(0x44),
        activated_at_unix_ms,
    )
    .expect("authority policy record")
}

fn successor_authority_policy(
    predecessor: &ReputationJournalAuthorityPolicyV1,
    recorder_marker: u8,
) -> ReputationJournalAuthorityPolicyV1 {
    let mut successor = predecessor.clone();
    successor.revision = predecessor.revision.checked_add(1).expect("test revision");
    successor.predecessor_policy_digest = Some(
        predecessor
            .canonical_digest()
            .expect("predecessor policy digest"),
    );
    successor.por_recorder_authority = account(recorder_marker);
    successor
}

fn open_initialized_producer_outbox(
    root: &Path,
    policy: ReputationJournalProducerPolicyV1,
) -> ReputationJournalProducerOutboxV1 {
    let record = authority_record(
        policy.authority_policy.clone(),
        FINALIZED_AT_MS.saturating_sub(1_000),
    );
    let outbox =
        ReputationJournalProducerOutboxV1::open(root, policy).expect("producer outbox");
    assert!(matches!(
        outbox
            .synchronize_authority_policy(
                record,
                ReputationJournalFinalizedCursorV1 {
                    height: 1,
                    block_hash: [0x70; 32],
                    finalized_at_unix_ms: FINALIZED_AT_MS,
                },
            )
            .expect("initialize producer authority policy"),
        ReputationJournalPolicySyncOutcomeV1::Initialized
            | ReputationJournalPolicySyncOutcomeV1::ExactReplay
    ));
    outbox
}

fn open_initialized_sealed_producer_outbox(
    root: &Path,
    policy: ReputationJournalProducerPolicyV1,
    runtime: Arc<TestJournalCheckpointRuntime>,
) -> ReputationJournalProducerOutboxV1 {
    let record = authority_record(
        policy.authority_policy.clone(),
        FINALIZED_AT_MS.saturating_sub(1_000),
    );
    let runtime: Arc<dyn ReputationJournalCheckpointRuntimeV1> = runtime;
    ReputationJournalProducerOutboxV1::open_sealed_with_authority_policy_history(
        root,
        policy,
        &[record],
        ReputationJournalFinalizedCursorV1 {
            height: 1,
            block_hash: [0x70; 32],
            finalized_at_unix_ms: FINALIZED_AT_MS,
        },
        sealed_checkpoint_policy(),
        runtime,
    )
    .expect("sealed producer outbox")
}

fn delivery_view(
    height: u64,
    block_hash: [u8; 32],
    finalized_at_unix_ms: u64,
    authority_policy: ReputationJournalAuthorityPolicyRecordV1,
    events: Vec<ReputationJournalFinalizedEventV1>,
) -> ReputationJournalDeliveryFinalizedViewV1 {
    ReputationJournalDeliveryFinalizedViewV1 {
        anchor: ReputationFinalizedAnchorV1 {
            chain_id: ChainId::from("reputation-runtime-test"),
            identity: ReputationFinalizedIdentityV1 { height, block_hash },
            finalized_at_unix_ms,
        },
        authority_policy_history: vec![authority_policy.clone()],
        authority_policy,
        journal_page: ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height,
                block_hash,
                finalized_at_unix_ms,
            },
            events,
            has_more: false,
            next_after: None,
        },
    }
}

fn reconcile_empty_journal(
    outbox: &ReputationJournalProducerOutboxV1,
    height: u64,
    block_hash: [u8; 32],
    finalized_at_unix_ms: u64,
) {
    outbox
        .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
            finalized_cursor: ReputationJournalFinalizedCursorV1 {
                height,
                block_hash,
                finalized_at_unix_ms,
            },
            events: Vec::new(),
            has_more: false,
            next_after: None,
        })
        .expect("reconcile terminal empty journal page");
}

fn verified_por(challenge_marker: u8) -> PorTerminalOutcomeV1 {
    PorTerminalOutcomeV1 {
        challenge_id: [challenge_marker; 32],
        manifest_digest: [0x41; 32],
        epoch_id: 7,
        drand_round: 11,
        forced: false,
        sample_count: 4,
        failed_samples: 0,
        issued_at_unix_ms: FINALIZED_AT_MS - 2_000,
        deadline_at_unix_ms: FINALIZED_AT_MS - 500,
        responded_at_unix_ms: Some(FINALIZED_AT_MS - 750),
        decided_at_unix_ms: FINALIZED_AT_MS,
        proof_digest: Some([0x42; 32]),
        repair_task_id: None,
        verifier_latency_ms: Some(17),
        status: PorTerminalStatusV1::Verified,
    }
}

fn por_journal_entry(
    provider_id: ProviderId,
    outcome: PorTerminalOutcomeV1,
) -> ReputationJournalEntryV1 {
    let policy = journal_authority_policy();
    ReputationJournalEntryV1::try_new(
        provider_id,
        policy.canonical_digest().expect("authority policy digest"),
        policy.por_recorder_authority,
        outcome.decided_at_unix_ms,
        None,
        ReputationJournalPayloadV1::PorTerminal(outcome),
    )
    .expect("canonical PoR journal entry")
}

fn counted_token(validation_marker: u8, request_marker: u8) -> StreamTokenValidationOutcomeV1 {
    StreamTokenValidationOutcomeV1 {
        binding: StreamTokenValidationBindingV1 {
            gateway_id: [validation_marker; 32],
            gateway_sequence: 1,
            request_context_digest: [request_marker; 32],
        },
        token_body_digest: Some([0x52; 32]),
        token_key_version: Some(1),
        validated_at_unix_ms: FINALIZED_AT_MS,
        status: StreamTokenValidationStatusV1::Accepted,
    }
}

fn excluded_token(validation_marker: u8) -> StreamTokenValidationOutcomeV1 {
    StreamTokenValidationOutcomeV1 {
        binding: StreamTokenValidationBindingV1 {
            gateway_id: [validation_marker; 32],
            gateway_sequence: 1,
            request_context_digest: [0x61; 32],
        },
        token_body_digest: None,
        token_key_version: None,
        validated_at_unix_ms: FINALIZED_AT_MS,
        status: StreamTokenValidationStatusV1::Excluded(
            StreamTokenExcludedKindV1::MissingToken,
        ),
    }
}

fn stream_token_entry(outcome: StreamTokenValidationOutcomeV1) -> ReputationJournalEntryV1 {
    let policy = journal_authority_policy();
    ReputationJournalEntryV1::try_new(
        provider(9),
        policy.canonical_digest().expect("authority policy digest"),
        policy.token_recorder_authority,
        outcome.validated_at_unix_ms,
        None,
        ReputationJournalPayloadV1::StreamTokenValidation(outcome),
    )
    .expect("canonical stream-token journal entry")
}

fn finalized_journal_event(
    sequence: u64,
    block_height: u64,
    block_hash: [u8; 32],
    event_index: u32,
    entry: ReputationJournalEntryV1,
) -> ReputationJournalFinalizedEventV1 {
    ReputationJournalFinalizedEventV1 {
        sequence,
        block_height,
        block_hash,
        event_index,
        recorded_at_unix_ms: entry.source_time_unix_ms.saturating_add(10),
        entry,
    }
}

fn counted_validation(
    validated_at_unix_ms: u64,
    status: StreamTokenValidationStatusV1,
) -> StreamTokenCountedValidationV1 {
    StreamTokenCountedValidationV1 {
        token_body_digest: [0x52; 32],
        token_key_version: 1,
        validated_at_unix_ms,
        status,
    }
}

fn counted_request_context(nonce: &str) -> StreamTokenValidationRequestContextV1 {
    StreamTokenValidationRequestContextV1::try_new(
        provider(9),
        [0x33; 32],
        sorafs_manifest::canonical_manifest_root_cid([0x44; 32]),
        "sorafs.sf1@1.0.0".to_owned(),
        nonce,
        Some(b"Q2Fub25pY2FsVG9rZW4="),
        iroha_data_model::sorafs::reputation::StreamTokenRequestRouteV1::car_range(64, 1_023)
            .expect("canonical CAR range"),
    )
    .expect("canonical payload-free request context")
}

fn trust_policy() -> ReputationSnapshotTrustPolicyV1 {
    let signing_key = SigningKey::from_bytes(&[0x71; 32]);
    ReputationSnapshotTrustPolicyV1 {
        version: REPUTATION_SNAPSHOT_TRUST_POLICY_VERSION_V1,
        policy_id: [0x72; 32],
        valid_from_unix: FINALIZED_AT_MS / 1_000 - 1_000,
        valid_until_unix: FINALIZED_AT_MS / 1_000 + 1_000,
        max_snapshot_age_secs: 600,
        max_future_skew_secs: 30,
        min_signatures: 1,
        signers: vec![ReputationTrustedSignerV1 {
            version: REPUTATION_TRUSTED_SIGNER_VERSION_V1,
            signer_id: "threshold-a".to_owned(),
            public_key: signing_key.verifying_key().to_bytes(),
        }],
        revoked_signer_ids: Vec::new(),
    }
}

fn ingest_policy(trust_policy: &ReputationSnapshotTrustPolicyV1) -> ReputationIngestPolicyV1 {
    ReputationIngestPolicyV1::strict_v1(
        ChainId::from("reputation-runtime-test"),
        1,
        10,
        trust_policy
            .canonical_digest()
            .expect("canonical trust policy"),
        ReputationWeightsV1::default(),
    )
}

fn publication_policy(
    trust_policy: &ReputationSnapshotTrustPolicyV1,
) -> ReputationPublicationPolicyV1 {
    ReputationPublicationPolicyV1::try_new(
        trust_policy,
        "signer-a",
        "dag-a",
        b"peer-a".to_vec(),
        SigningKey::from_bytes(&[0xB1; 32])
            .verifying_key()
            .to_bytes(),
        REPUTATION_PUBLICATION_MAX_CHECKPOINT_BYTES_V1,
    )
    .expect("publication policy")
}

fn reputation_input(provider_id: &str) -> ReputationProviderInputV1 {
    ReputationProviderInputV1 {
        version: REPUTATION_PROVIDER_INPUT_VERSION_V1,
        provider_id: provider_id.to_owned(),
        metrics: ReputationProviderMetricsV1 {
            version: REPUTATION_PROVIDER_METRICS_VERSION_V1,
            por_success_bps: 9_800,
            pdp_success_bps: 9_700,
            potr_success_bps: 9_600,
            latency_health_bps: 9_500,
            dispute_rate_bps: 0,
            token_violation_rate_bps: 0,
            repair_breach_rate_bps: 0,
        },
        reserve_stage: ReputationReserveStageV1::Active,
        previous_score_bps: None,
        active_dispute: false,
        slashing_event: false,
    }
}

fn signed_snapshot(
    trust_policy: &ReputationSnapshotTrustPolicyV1,
    snapshot_id: [u8; 16],
    previous_snapshot_id: Option<[u8; 16]>,
    generated_at_unix: u64,
) -> SignedReputationSnapshotV1 {
    let scoring_evidence = ReputationScoringEvidenceV1 {
        version: 1,
        provider_inputs: vec![reputation_input("provider-a")],
        trust_edges: Vec::new(),
    };
    let snapshot = build_reputation_snapshot(
        snapshot_id,
        generated_at_unix,
        ReputationWeightsV1::default(),
        &scoring_evidence.provider_inputs,
        previous_snapshot_id,
    )
    .expect("reputation snapshot");
    let scoring_evidence_digest = scoring_evidence
        .canonical_digest()
        .expect("scoring evidence digest");
    let policy_digest = trust_policy
        .canonical_digest()
        .expect("trust policy digest");
    let signing_digest = sorafs_manifest::reputation::signed::snapshot_signing_digest(
        &snapshot,
        policy_digest,
        scoring_evidence_digest,
    )
    .expect("snapshot signing digest");
    SignedReputationSnapshotV1 {
        version: SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
        policy_digest,
        snapshot,
        scoring_evidence_digest,
        scoring_evidence,
        signatures: vec![ReputationSnapshotSignatureV1 {
            signer_id: "threshold-a".to_owned(),
            signature: SigningKey::from_bytes(&[0x71; 32])
                .sign(&signing_digest)
                .to_bytes(),
        }],
    }
}

fn empty_governance_signature() -> GovernanceLogSignatureV1 {
    GovernanceLogSignatureV1 {
        algorithm: GovernanceSignatureAlgorithm::Ed25519,
        public_key: Vec::new(),
        signature: Vec::new(),
    }
}

fn sign_governance_node(node: &mut GovernanceLogNodeV1) {
    let signing_key = SigningKey::from_bytes(&[0xB1; 32]);
    let payload = node
        .signature_payload_bytes()
        .expect("encode governance node signature payload");
    node.publisher_signature = GovernanceLogSignatureV1 {
        algorithm: GovernanceSignatureAlgorithm::Ed25519,
        public_key: signing_key.verifying_key().to_bytes().to_vec(),
        signature: signing_key.sign(&payload).to_bytes().to_vec(),
    };
}

fn governance_block_after(
    signed_result: &SignedReputationSnapshotV1,
    previous: Option<&GovernanceDagBlockV1>,
) -> GovernanceDagBlockV1 {
    let signing_key = SigningKey::from_bytes(&[0xB1; 32]);
    let publisher_peer_id = b"peer-a".to_vec();
    let publication_timestamp =
        previous.map_or(signed_result.snapshot.generated_at_unix, |block| {
            block
                .timestamp
                .max(signed_result.snapshot.generated_at_unix)
        });
    let mut node = GovernanceLogNodeV1 {
        version: GOVERNANCE_LOG_VERSION_V1,
        node_cid: Vec::new(),
        prev_cid: previous.map(|block| block.node.node_cid.clone()),
        timestamp: publication_timestamp,
        publisher_peer_id: publisher_peer_id.clone(),
        payload: GovernanceLogPayloadV1::SignedReputationSnapshot(signed_result.clone()),
        publisher_signature: empty_governance_signature(),
    };
    node.node_cid = node
        .recompute_node_cid()
        .expect("derive governance node CID");
    sign_governance_node(&mut node);

    let mut block = GovernanceDagBlockV1 {
        version: GOVERNANCE_DAG_BLOCK_VERSION_V1,
        block_cid: Vec::new(),
        prev_block_cid: previous.map(|block| block.block_cid.clone()),
        sequence: previous.map_or(0, |block| {
            block.sequence.checked_add(1).expect("fixture sequence")
        }),
        timestamp: publication_timestamp,
        publisher_peer_id,
        node,
        block_signature: empty_governance_signature(),
    };
    block.block_cid = block
        .recompute_block_cid()
        .expect("derive governance block CID");
    let payload = block
        .signature_payload_bytes()
        .expect("encode governance block signature payload");
    block.block_signature = GovernanceLogSignatureV1 {
        algorithm: GovernanceSignatureAlgorithm::Ed25519,
        public_key: signing_key.verifying_key().to_bytes().to_vec(),
        signature: signing_key.sign(&payload).to_bytes().to_vec(),
    };
    block.validate().expect("validate governance block fixture");
    block
}

fn governance_head(path: &[GovernanceDagBlockV1]) -> GovernanceDagHeadV1 {
    let signing_key = SigningKey::from_bytes(&[0xB1; 32]);
    let tip = path.last().expect("non-empty Governance DAG path");
    let block_count = tip.sequence.checked_add(1).expect("fixture block count");
    let mut head = GovernanceDagHeadV1 {
        version: GOVERNANCE_DAG_HEAD_VERSION_V1,
        head_block_cid: tip.block_cid.clone(),
        block_count,
        generated_at: tip.timestamp,
        publisher_peer_id: b"peer-a".to_vec(),
        checkpoint_cid: (block_count
            > u64::try_from(REPUTATION_GOVERNANCE_DAG_MAX_INCLUSION_BLOCKS_V1)
                .expect("fixture bound"))
        .then(|| path.first().expect("non-empty path").block_cid.clone()),
        head_signature: empty_governance_signature(),
    };
    let payload = head
        .signature_payload_bytes()
        .expect("encode Governance DAG head signature payload");
    head.head_signature = GovernanceLogSignatureV1 {
        algorithm: GovernanceSignatureAlgorithm::Ed25519,
        public_key: signing_key.verifying_key().to_bytes().to_vec(),
        signature: signing_key.sign(&payload).to_bytes().to_vec(),
    };
    head.validate()
        .expect("validate Governance DAG head fixture");
    head
}

fn governance_readback_after(
    policy: &ReputationPublicationPolicyV1,
    sequence: u64,
    material_digest: [u8; 32],
    signed_result_digest: [u8; 32],
    signed_result: &SignedReputationSnapshotV1,
    previous_readback: Option<&ReputationGovernanceDagReadbackV1>,
) -> (
    ReputationGovernanceDagAcknowledgementV1,
    StoredReputationGovernanceDagReadbackV1,
) {
    let previous_tip = previous_readback.and_then(|readback| readback.inclusion_path.last());
    let block = governance_block_after(signed_result, previous_tip);
    let readback = ReputationGovernanceDagReadbackV1 {
        version: REPUTATION_GOVERNANCE_DAG_READBACK_VERSION_V1,
        head: governance_head(std::slice::from_ref(&block)),
        inclusion_path: vec![block],
    };
    let (acknowledgement, target_index) = governance_acknowledgement_from_readback(
        policy,
        sequence,
        material_digest,
        signed_result_digest,
        signed_result,
        &readback,
        previous_readback,
    )
    .expect("derive governance acknowledgement");
    (
        acknowledgement,
        StoredReputationGovernanceDagReadbackV1::from_readback(&readback, target_index)
            .expect("store Governance DAG readback"),
    )
}

fn governance_readback(
    policy: &ReputationPublicationPolicyV1,
    sequence: u64,
    material_digest: [u8; 32],
    signed_result_digest: [u8; 32],
    signed_result: &SignedReputationSnapshotV1,
) -> (
    ReputationGovernanceDagAcknowledgementV1,
    StoredReputationGovernanceDagReadbackV1,
) {
    governance_readback_after(
        policy,
        sequence,
        material_digest,
        signed_result_digest,
        signed_result,
        None,
    )
}

fn signing_delivery(
    signed_result: &SignedReputationSnapshotV1,
) -> ReputationUnsignedMaterialDeliveryV1 {
    let material = ReputationUnsignedSigningMaterialV1 {
        version: crate::reputation::REPUTATION_UNSIGNED_MATERIAL_VERSION_V1,
        chain_id: ChainId::from("reputation-runtime-test"),
        ingest_policy_digest: [0xD1; 32],
        snapshot_trust_policy_digest: signed_result.policy_digest,
        window_start_height: 1,
        window_end_height: 10,
        target_finalized: ReputationFinalizedIdentityV1 {
            height: 10,
            block_hash: [0xD2; 32],
        },
        target_finalized_at_unix_ms: FINALIZED_AT_MS,
        source_finality: Vec::new(),
        scoring_evidence: signed_result.scoring_evidence.clone(),
        scoring_evidence_digest: signed_result.scoring_evidence_digest,
        snapshot: signed_result.snapshot.clone(),
        snapshot_signing_digest: signed_result
            .signing_digest()
            .expect("snapshot signing digest"),
    };
    let material_digest = hash_canonical(
        b"sorafs-reputation-unsigned-material-delivery-v1",
        &material,
    )
    .expect("unsigned material digest");
    ReputationUnsignedMaterialDeliveryV1 {
        version: crate::reputation::REPUTATION_UNSIGNED_MATERIAL_DELIVERY_VERSION_V1,
        sequence: 1,
        material_digest,
        material,
        failed_attempts: 0,
        state: ReputationUnsignedMaterialDeliveryStateV1::Pending,
    }
}

#[derive(Debug)]
struct NullQuery {
    handle: String,
    qualification: Mutex<ReputationRuntimeProviderQualificationV1>,
    drift_after_anchor: bool,
}

impl ReputationRuntimeProviderV1 for NullQuery {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(*self.qualification.lock().expect("qualification lock"))
    }
}

impl ReputationFinalizedQueryV1 for NullQuery {
    fn finalized_at_or_before(
        &self,
        chain_id: &ChainId,
        maximum_height: u64,
    ) -> Result<ReputationFinalizedAnchorV1, ReputationExternalFailureV1> {
        if self.drift_after_anchor {
            self.qualification
                .lock()
                .expect("qualification lock")
                .revision = REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1 + 1;
            return Ok(ReputationFinalizedAnchorV1 {
                chain_id: chain_id.clone(),
                identity: ReputationFinalizedIdentityV1 {
                    height: maximum_height,
                    block_hash: [0x91; 32],
                },
                finalized_at_unix_ms: FINALIZED_AT_MS,
            });
        }
        Err(ReputationExternalFailureV1::try_new([1; 32]).expect("failure"))
    }

    fn reputation_journal_delivery_view(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
        _policy_query: FindSorafsReputationJournalAuthorityPolicy,
        _after: Option<ReputationJournalFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReputationJournalDeliveryFinalizedViewV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([8; 32]).expect("failure"))
    }

    fn reputation_journal_event_by_source_id(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
        _query: FindSorafsReputationJournalEventBySourceId,
    ) -> Result<ReputationJournalSourceFinalizedViewV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([9; 32]).expect("failure"))
    }

    fn proof_outcome_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ProofOutcomeFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ProofOutcomeFinalizedEventPageV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([2; 32]).expect("failure"))
    }

    fn reputation_journal_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ReputationJournalFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReputationJournalFinalizedEventPageV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([3; 32]).expect("failure"))
    }

    fn repair_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<RepairFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<RepairFinalizedEventPageV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([4; 32]).expect("failure"))
    }

    fn orderbook_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<OrderbookFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<OrderbookFinalizedEventPageV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([5; 32]).expect("failure"))
    }

    fn reserve_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ReserveFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReserveFinalizedEventPageV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([6; 32]).expect("failure"))
    }

    fn reserve_provider_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after_provider_id: Option<ProviderId>,
        _limit: u32,
    ) -> Result<ReserveProviderAccountPageV1, ReputationExternalFailureV1> {
        Err(ReputationExternalFailureV1::try_new([7; 32]).expect("failure"))
    }
}

#[derive(Debug)]
struct ScriptedDeliveryQuery {
    handle: String,
    qualification: ReputationRuntimeProviderQualificationV1,
    views: Mutex<VecDeque<ReputationJournalDeliveryFinalizedViewV1>>,
}

impl ReputationRuntimeProviderV1 for ScriptedDeliveryQuery {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(self.qualification)
    }
}

impl ReputationFinalizedQueryV1 for ScriptedDeliveryQuery {
    fn finalized_at_or_before(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
    ) -> Result<ReputationFinalizedAnchorV1, ReputationExternalFailureV1> {
        self.views
            .lock()
            .expect("script lock")
            .front()
            .map(|view| view.anchor.clone())
            .ok_or_else(|| ReputationExternalFailureV1::try_new([0xE1; 32]).expect("failure"))
    }

    fn reputation_journal_delivery_view(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
        _policy_query: FindSorafsReputationJournalAuthorityPolicy,
        _after: Option<ReputationJournalFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReputationJournalDeliveryFinalizedViewV1, ReputationExternalFailureV1> {
        self.views
            .lock()
            .expect("script lock")
            .pop_front()
            .ok_or_else(|| ReputationExternalFailureV1::try_new([0xE2; 32]).expect("failure"))
    }

    fn reputation_journal_event_by_source_id(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
        _query: FindSorafsReputationJournalEventBySourceId,
    ) -> Result<ReputationJournalSourceFinalizedViewV1, ReputationExternalFailureV1> {
        unreachable!("delivery test does not query one source")
    }

    fn proof_outcome_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ProofOutcomeFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ProofOutcomeFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("delivery test does not query proof outcomes")
    }

    fn reputation_journal_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ReputationJournalFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReputationJournalFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("delivery test uses the coherent view method")
    }

    fn repair_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<RepairFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<RepairFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("delivery test does not query repairs")
    }

    fn orderbook_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<OrderbookFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<OrderbookFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("delivery test does not query orderbook")
    }

    fn reserve_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ReserveFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReserveFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("delivery test does not query reserve events")
    }

    fn reserve_provider_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after_provider_id: Option<ProviderId>,
        _limit: u32,
    ) -> Result<ReserveProviderAccountPageV1, ReputationExternalFailureV1> {
        unreachable!("delivery test does not query reserve providers")
    }
}

type ScriptedSourceQueryResult =
    Result<ReputationJournalSourceFinalizedViewV1, ReputationExternalFailureV1>;
type ScriptedSourceQueryHook = Box<dyn FnOnce() + Send>;

struct ScriptedSourceQuery {
    handle: String,
    qualification: Mutex<ReputationRuntimeProviderQualificationV1>,
    responses: Mutex<VecDeque<ScriptedSourceQueryResult>>,
    drift_after_lookup: AtomicBool,
    lookup_hooks: Mutex<VecDeque<ScriptedSourceQueryHook>>,
}

impl fmt::Debug for ScriptedSourceQuery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScriptedSourceQuery")
            .field("handle", &self.handle)
            .field(
                "drift_after_lookup",
                &self.drift_after_lookup.load(Ordering::Acquire),
            )
            .finish_non_exhaustive()
    }
}

impl ReputationRuntimeProviderV1 for ScriptedSourceQuery {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(*self.qualification.lock().expect("qualification lock"))
    }
}

impl ReputationFinalizedQueryV1 for ScriptedSourceQuery {
    fn finalized_at_or_before(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
    ) -> Result<ReputationFinalizedAnchorV1, ReputationExternalFailureV1> {
        unreachable!("source replay test uses the combined source view")
    }

    fn reputation_journal_delivery_view(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
        _policy_query: FindSorafsReputationJournalAuthorityPolicy,
        _after: Option<ReputationJournalFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReputationJournalDeliveryFinalizedViewV1, ReputationExternalFailureV1> {
        unreachable!("source replay test uses the combined source view")
    }

    fn reputation_journal_event_by_source_id(
        &self,
        _chain_id: &ChainId,
        _maximum_height: u64,
        _query: FindSorafsReputationJournalEventBySourceId,
    ) -> Result<ReputationJournalSourceFinalizedViewV1, ReputationExternalFailureV1> {
        let response = {
            let mut responses = self.responses.lock().expect("source responses lock");
            if responses.len() > 1 {
                responses.pop_front().expect("non-empty response queue")
            } else {
                responses
                    .front()
                    .expect("source response queue must not be empty")
                    .clone()
            }
        };
        if let Some(hook) = self
            .lookup_hooks
            .lock()
            .expect("lookup hooks lock")
            .pop_front()
        {
            hook();
        }
        if self.drift_after_lookup.load(Ordering::Acquire) {
            self.qualification
                .lock()
                .expect("qualification lock")
                .revision = REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1 + 1;
        }
        response
    }

    fn proof_outcome_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ProofOutcomeFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ProofOutcomeFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("source replay test does not query proof outcomes")
    }

    fn reputation_journal_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ReputationJournalFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReputationJournalFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("source replay test uses the combined source view")
    }

    fn repair_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<RepairFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<RepairFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("source replay test does not query repairs")
    }

    fn orderbook_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<OrderbookFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<OrderbookFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("source replay test does not query orderbook")
    }

    fn reserve_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after: Option<ReserveFinalizedEventCursorV1>,
        _limit: u32,
    ) -> Result<ReserveFinalizedEventPageV1, ReputationExternalFailureV1> {
        unreachable!("source replay test does not query reserve events")
    }

    fn reserve_provider_page(
        &self,
        _anchor: &ReputationFinalizedAnchorV1,
        _after_provider_id: Option<ProviderId>,
        _limit: u32,
    ) -> Result<ReserveProviderAccountPageV1, ReputationExternalFailureV1> {
        unreachable!("source replay test does not query reserve providers")
    }
}

const SOURCE_QUERY_HANDLE: &str = "ledger.reputation.source.primary";
const SOURCE_QUERY_QUALIFICATION: ReputationRuntimeProviderQualificationV1 =
    ReputationRuntimeProviderQualificationV1::new(
        REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1,
        [0xC7; 32],
    );

fn source_finalized_view(
    event: Option<ReputationJournalFinalizedEventV1>,
) -> ReputationJournalSourceFinalizedViewV1 {
    source_finalized_view_at(10, [0xB7; 32], FINALIZED_AT_MS.saturating_add(1_000), event)
}

fn source_finalized_view_at(
    height: u64,
    block_hash: [u8; 32],
    finalized_at_unix_ms: u64,
    event: Option<ReputationJournalFinalizedEventV1>,
) -> ReputationJournalSourceFinalizedViewV1 {
    ReputationJournalSourceFinalizedViewV1 {
        anchor: ReputationFinalizedAnchorV1 {
            chain_id: ChainId::from("reputation-runtime-test"),
            identity: ReputationFinalizedIdentityV1 { height, block_hash },
            finalized_at_unix_ms,
        },
        event,
    }
}

fn scripted_source_query(response: ScriptedSourceQueryResult) -> Arc<ScriptedSourceQuery> {
    scripted_source_query_sequence([response])
}

fn scripted_source_query_sequence(
    responses: impl IntoIterator<Item = ScriptedSourceQueryResult>,
) -> Arc<ScriptedSourceQuery> {
    let responses = responses.into_iter().collect::<VecDeque<_>>();
    assert!(!responses.is_empty(), "script at least one source response");
    Arc::new(ScriptedSourceQuery {
        handle: SOURCE_QUERY_HANDLE.to_owned(),
        qualification: Mutex::new(SOURCE_QUERY_QUALIFICATION),
        responses: Mutex::new(responses),
        drift_after_lookup: AtomicBool::new(false),
        lookup_hooks: Mutex::new(VecDeque::new()),
    })
}

fn por_producer_with_query(
    outbox: Arc<ReputationJournalProducerOutboxV1>,
    query: Arc<ScriptedSourceQuery>,
) -> PorReputationJournalProducerV1 {
    let policy = ReputationJournalDeliveryPolicyV1::strict_v1(
        outbox.policy.chain_id.clone(),
        SOURCE_QUERY_HANDLE,
        SOURCE_QUERY_QUALIFICATION,
        "queue.reputation.journal",
    )
    .expect("source replay query policy");
    let query: Arc<dyn ReputationFinalizedQueryV1> = query;
    PorReputationJournalProducerV1::new(outbox, query, policy)
        .expect("qualified PoR journal producer")
}

fn por_producer(
    outbox: Arc<ReputationJournalProducerOutboxV1>,
) -> PorReputationJournalProducerV1 {
    por_producer_with_query(
        outbox,
        scripted_source_query(Ok(source_finalized_view(None))),
    )
}

fn stream_token_producer_with_query(
    outbox: Arc<ReputationJournalProducerOutboxV1>,
    query: Arc<ScriptedSourceQuery>,
) -> StreamTokenReputationJournalProducerV1 {
    let policy = ReputationJournalDeliveryPolicyV1::strict_v1(
        outbox.policy.chain_id.clone(),
        SOURCE_QUERY_HANDLE,
        SOURCE_QUERY_QUALIFICATION,
        "queue.reputation.journal",
    )
    .expect("source replay query policy");
    let query: Arc<dyn ReputationFinalizedQueryV1> = query;
    StreamTokenReputationJournalProducerV1::new(outbox, query, policy)
        .expect("qualified stream-token journal producer")
}

fn stream_token_producer(
    outbox: Arc<ReputationJournalProducerOutboxV1>,
) -> StreamTokenReputationJournalProducerV1 {
    let view = outbox
        .state
        .lock()
        .expect("producer state")
        .checkpoint
        .observed_finalized
        .map_or_else(
            || source_finalized_view(None),
            |cursor| {
                source_finalized_view_at(
                    cursor.height,
                    cursor.block_hash,
                    cursor.finalized_at_unix_ms,
                    None,
                )
            },
        );
    stream_token_producer_with_query(outbox, scripted_source_query(Ok(view)))
}

fn insert_commit_and_compact_por_source(
    outbox: &ReputationJournalProducerOutboxV1,
    target_provider: ProviderId,
    target: PorTerminalOutcomeV1,
    filler: PorTerminalOutcomeV1,
) -> ReputationJournalEventIdV1 {
    let target_event_id = match outbox
        .enqueue_payload(
            target_provider,
            target.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(target),
        )
        .expect("insert racing target")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id } => event_id,
        ReputationJournalEnqueueOutcomeV1::ExactReplay { .. } => {
            panic!("racing target must be a first insert")
        }
    };
    let filler_event_id = match outbox
        .enqueue_payload(
            provider(9),
            filler.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(filler),
        )
        .expect("insert racing compaction filler")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id } => event_id,
        ReputationJournalEnqueueOutcomeV1::ExactReplay { .. } => {
            panic!("racing compaction filler must be a first insert")
        }
    };
    let baseline = ReputationFinalizedIdentityV1 {
        height: 9,
        block_hash: [0xB5; 32],
    };
    outbox
        .begin_submission(target_event_id, baseline)
        .expect("begin racing target");
    outbox
        .begin_submission(filler_event_id, baseline)
        .expect("begin racing compaction filler");
    outbox
        .acknowledge_committed(
            target_event_id,
            ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xB7; 32],
                event_index: 0,
            },
        )
        .expect("commit racing target");
    outbox
        .acknowledge_committed(
            filler_event_id,
            ReputationCommittedEventIdentityV1 {
                sequence: 2,
                block_height: 11,
                block_hash: [0xB8; 32],
                event_index: 0,
            },
        )
        .expect("commit racing compaction filler");
    target_event_id
}

fn durable_journal_checkpoint_snapshot(
    root: &Path,
    outbox: &ReputationJournalProducerOutboxV1,
) -> (Vec<u8>, Option<[u8; 32]>) {
    let bytes = fs::read(root.join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1))
        .expect("read durable journal checkpoint");
    let fingerprint = outbox.state.lock().expect("producer state").fingerprint;
    (bytes, fingerprint)
}

fn assert_source_replay_rejected_without_mutation(
    root: &Path,
    outbox: &Arc<ReputationJournalProducerOutboxV1>,
    view: ReputationJournalSourceFinalizedViewV1,
    terminal_marker: u8,
    expected: ReputationRuntimeError,
) {
    let before = durable_journal_checkpoint_snapshot(root, outbox);
    let (generation_before, store_calls_before) = {
        let state = outbox.state.lock().expect("producer state");
        (
            state.mutation_generation,
            outbox.store_commit_calls.load(Ordering::Relaxed),
        )
    };
    let producer = por_producer_with_query(Arc::clone(outbox), scripted_source_query(Ok(view)));
    assert_eq!(
        producer.enqueue_terminal(provider(7), verified_por(terminal_marker)),
        Err(expected)
    );
    assert_eq!(durable_journal_checkpoint_snapshot(root, outbox), before);
    let state = outbox.state.lock().expect("producer state after rejection");
    assert_eq!(state.mutation_generation, generation_before);
    assert_eq!(
        outbox.store_commit_calls.load(Ordering::Relaxed),
        store_calls_before
    );
}

#[derive(Debug)]
struct RecordingJournalSubmitter {
    handle: String,
    qualification: ReputationRuntimeProviderQualificationV1,
    requests: Mutex<Vec<ReputationJournalTransactionRequestV1>>,
}

impl ReputationRuntimeProviderV1 for RecordingJournalSubmitter {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(self.qualification)
    }
}

impl ReputationJournalTransactionSubmitterV1 for RecordingJournalSubmitter {
    fn supports_authority(&self, _authority: &AccountId) -> bool {
        true
    }

    fn submit(
        &self,
        request: &ReputationJournalTransactionRequestV1,
    ) -> ReputationJournalTransactionSubmitOutcomeV1 {
        self.requests
            .lock()
            .expect("request lock")
            .push(request.clone());
        ReputationJournalTransactionSubmitOutcomeV1::Queued {
            receipt: request.idempotency_key,
        }
    }
}

#[derive(Debug)]
struct NullThresholdSigner {
    handle: String,
    qualification: ReputationRuntimeProviderQualificationV1,
}

impl ReputationRuntimeProviderV1 for NullThresholdSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(self.qualification)
    }
}

impl ReputationThresholdSignerClientV1 for NullThresholdSigner {
    fn reconcile_signature(
        &self,
        _request: &ReputationThresholdSigningRequestV1,
    ) -> Result<Option<SignedReputationSnapshotV1>, ReputationExternalFailureV1> {
        Ok(None)
    }
}

#[derive(Debug)]
struct NullGovernanceDag {
    handle: String,
    qualification: ReputationRuntimeProviderQualificationV1,
}

impl ReputationRuntimeProviderV1 for NullGovernanceDag {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(self.qualification)
    }
}

impl ReputationGovernanceDagClientV1 for NullGovernanceDag {
    fn reconcile_publication(
        &self,
        _request: &ReputationGovernanceDagPublicationRequestV1,
    ) -> Result<Option<ReputationGovernanceDagReadbackV1>, ReputationExternalFailureV1>
    {
        Ok(None)
    }
}

#[derive(Debug)]
struct DriftingGovernanceDag {
    handle: String,
    qualification: Mutex<ReputationRuntimeProviderQualificationV1>,
    readback: ReputationGovernanceDagReadbackV1,
}

impl ReputationRuntimeProviderV1 for DriftingGovernanceDag {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ReputationRuntimeProviderQualificationV1, ReputationExternalFailureV1> {
        Ok(*self.qualification.lock().expect("qualification lock"))
    }
}

impl ReputationGovernanceDagClientV1 for DriftingGovernanceDag {
    fn reconcile_publication(
        &self,
        _request: &ReputationGovernanceDagPublicationRequestV1,
    ) -> Result<Option<ReputationGovernanceDagReadbackV1>, ReputationExternalFailureV1>
    {
        self.qualification
            .lock()
            .expect("qualification lock")
            .revision = REPUTATION_RUNTIME_PROVIDER_QUALIFICATION_REVISION_V1 + 1;
        Ok(Some(self.readback.clone()))
    }
}

fn open_publication_reconciler(
    root: &Path,
    projector: Arc<ReputationIngestService>,
    trust_policy: ReputationSnapshotTrustPolicyV1,
    policy: ReputationPublicationPolicyV1,
) -> ReputationPublicationReconcilerV1 {
    let signer_qualification = policy.threshold_signer_qualification();
    let dag_qualification = policy.governance_dag_qualification();
    ReputationPublicationReconcilerV1::open(
        root,
        projector,
        trust_policy,
        policy,
        Arc::new(NullThresholdSigner {
            handle: "signer-a".to_owned(),
            qualification: signer_qualification,
        }),
        Arc::new(NullGovernanceDag {
            handle: "dag-a".to_owned(),
            qualification: dag_qualification,
        }),
    )
    .expect("publication reconciler")
}

#[test]
fn strict_construction_rejects_query_handle_substitution() {
    let temp = TempDir::new().expect("tempdir");
    let trust = trust_policy();
    let ingest = ingest_policy(&trust);
    let projector = Arc::new(
        ReputationIngestService::open(temp.path(), ingest.clone()).expect("projector"),
    );
    let policy = ReputationFinalizedQueryPolicyV1::try_new(&ingest, "query-a", 32, 1_024)
        .expect("query policy");
    let query_qualification = policy.query_qualification();
    let result = ReputationCommittedProjectorRuntimeV1::new(
        projector,
        &ingest,
        policy,
        Arc::new(NullQuery {
            handle: "query-b".to_owned(),
            qualification: Mutex::new(query_qualification),
            drift_after_anchor: false,
        }),
    );
    assert!(matches!(
        result,
        Err(ReputationRuntimeError::RuntimeBindingMismatch)
    ));
}

#[test]
fn runtime_handles_use_canonical_production_grammar() {
    for handle in [
        "hsm://sorafs/reputation/threshold-primary",
        "https-pinned-source-pool:reputation-finalized-primary",
    ] {
        assert_eq!(
            validate_runtime_handle(handle.to_owned()),
            Ok(handle.to_owned())
        );
    }
    for handle in [
        "hsm://sorafs/reputation/operator@threshold",
        "hsm://sorafs/reputation/threshold?token",
        "hsm://sorafs/reputation/threshold#fragment",
        "hsm://sorafs/reputation/%74hreshold",
        "hsm://sorafs/reputation/threshold\\primary",
    ] {
        assert_eq!(
            validate_runtime_handle(handle.to_owned()),
            Err(ReputationRuntimeError::InvalidRuntimePolicy)
        );
    }
}

#[test]
fn finalized_query_result_is_discarded_when_qualification_drifts() {
    let temp = TempDir::new().expect("tempdir");
    let trust = trust_policy();
    let ingest = ingest_policy(&trust);
    let projector = Arc::new(
        ReputationIngestService::open(temp.path(), ingest.clone()).expect("projector"),
    );
    let policy = ReputationFinalizedQueryPolicyV1::try_new(&ingest, "query-a", 32, 1_024)
        .expect("query policy");
    let query = Arc::new(NullQuery {
        handle: "query-a".to_owned(),
        qualification: Mutex::new(policy.query_qualification()),
        drift_after_anchor: true,
    });
    let runtime = ReputationCommittedProjectorRuntimeV1::new(
        Arc::clone(&projector),
        &ingest,
        policy,
        query,
    )
    .expect("qualified runtime");

    assert!(matches!(
        runtime.reconcile_once(),
        Err(ReputationRuntimeError::RuntimeBindingChanged)
    ));
    assert!(
        projector
            .status()
            .expect("projector status")
            .latest_finalized
            .is_none(),
        "the anchor returned during qualification drift must not reach durable ingest"
    );
}

#[test]
fn query_policy_reserves_capacity_for_authoritative_provider_projection() {
    let trust = trust_policy();
    let ingest = ingest_policy(&trust);
    assert!(matches!(
        ReputationFinalizedQueryPolicyV1::try_new(&ingest, "query-a", 32, 516),
        Err(ReputationRuntimeError::InvalidRuntimePolicy)
    ));
    ReputationFinalizedQueryPolicyV1::try_new(&ingest, "query-a", 32, 517)
        .expect("exact worst-case provider-page budget");
}

#[test]
fn exact_journal_view_validation_rejects_malformed_bootstrap_projection() {
    let chain_id = ChainId::from("reputation-runtime-test");
    let authority_policy =
        authority_record(journal_authority_policy(), FINALIZED_AT_MS - 1_000);
    let view = delivery_view(
        10,
        [0x81; 32],
        FINALIZED_AT_MS,
        authority_policy.clone(),
        Vec::new(),
    );
    view.validate_for_request(&chain_id, None, 1, u64::MAX)
        .expect("valid exact bootstrap view");
    assert!(matches!(
        view.validate_for_request(&chain_id, None, 0, u64::MAX),
        Err(ReputationRuntimeError::QueryResourceExhausted)
    ));
    assert!(matches!(
        view.validate_for_request(&chain_id, None, 1, 9),
        Err(ReputationRuntimeError::FinalizedAnchorPastTarget)
    ));

    let mut malformed_continuation = view.clone();
    malformed_continuation.journal_page.has_more = true;
    assert!(matches!(
        malformed_continuation.validate_for_request(&chain_id, None, 1, u64::MAX),
        Err(ReputationRuntimeError::InvalidQueryPage)
    ));

    let mut missing_policy_history = view.clone();
    missing_policy_history.authority_policy_history.clear();
    assert!(matches!(
        missing_policy_history.validate_for_request(&chain_id, None, 1, u64::MAX),
        Err(ReputationRuntimeError::AuthorityPolicyLineage)
    ));

    let mut future_policy = view.clone();
    future_policy.authority_policy =
        authority_record(journal_authority_policy(), FINALIZED_AT_MS + 1);
    assert!(matches!(
        future_policy.validate_for_request(&chain_id, None, 1, u64::MAX),
        Err(ReputationRuntimeError::InvalidAuthorityPolicy)
    ));

    let mut mismatched_cursor = view;
    mismatched_cursor
        .journal_page
        .finalized_cursor
        .finalized_at_unix_ms += 1;
    assert!(matches!(
        mismatched_cursor.validate_for_request(&chain_id, None, 1, u64::MAX),
        Err(ReputationRuntimeError::InvalidQueryPage)
    ));
}

#[test]
fn source_finalized_view_validation_rejects_request_and_event_substitution() {
    let chain_id = ChainId::from("reputation-runtime-test");
    let outcome = verified_por(0x19);
    let source_id = ReputationJournalSourceIdV1::for_por_challenge(outcome.challenge_id);
    let query = FindSorafsReputationJournalEventBySourceId::new(source_id, None);
    let event = finalized_journal_event(
        1,
        10,
        [0xB7; 32],
        0,
        por_journal_entry(provider(7), outcome),
    );
    let view = source_finalized_view(Some(event));
    view.validate_for_request(&chain_id, u64::MAX, query)
        .expect("exact source response");

    let expected_cursor = ReputationJournalFinalizedCursorV1 {
        height: view.anchor.identity.height,
        block_hash: view.anchor.identity.block_hash,
        finalized_at_unix_ms: view.anchor.finalized_at_unix_ms,
    };
    view.validate_for_request(
        &chain_id,
        u64::MAX,
        FindSorafsReputationJournalEventBySourceId::new(source_id, Some(expected_cursor)),
    )
    .expect("exact requested finalized cursor");

    let mut wrong_cursor = expected_cursor;
    wrong_cursor.block_hash[0] ^= 1;
    assert!(matches!(
        view.validate_for_request(
            &chain_id,
            u64::MAX,
            FindSorafsReputationJournalEventBySourceId::new(source_id, Some(wrong_cursor),),
        ),
        Err(ReputationRuntimeError::InvalidQueryPage)
    ));
    assert!(matches!(
        view.validate_for_request(
            &chain_id,
            9,
            FindSorafsReputationJournalEventBySourceId::new(source_id, None),
        ),
        Err(ReputationRuntimeError::FinalizedAnchorPastTarget)
    ));

    let substituted_source =
        ReputationJournalSourceIdV1::for_por_challenge(verified_por(0x1A).challenge_id);
    assert!(matches!(
        view.validate_for_request(
            &chain_id,
            u64::MAX,
            FindSorafsReputationJournalEventBySourceId::new(substituted_source, None),
        ),
        Err(ReputationRuntimeError::InvalidQueryPage)
    ));
}

#[test]
fn continuation_validation_rejects_replay_and_anchor_substitution() {
    let target = ReputationFinalizedIdentityV1 {
        height: 10,
        block_hash: [0x81; 32],
    };
    let previous = ReputationCommittedEventIdentityV1 {
        sequence: 4,
        block_height: 9,
        block_hash: [0x82; 32],
        event_index: 0,
    };
    assert!(matches!(
        validate_event_page(
            target,
            Some(previous),
            1,
            true,
            Some(previous),
            Some(previous),
            target.height,
            target.block_hash,
            32,
        ),
        Err(ReputationRuntimeError::InvalidQueryContinuation)
    ));
    let next = ReputationCommittedEventIdentityV1 {
        sequence: 5,
        ..previous
    };
    assert!(matches!(
        validate_event_page(
            target,
            Some(previous),
            1,
            false,
            None,
            Some(next),
            target.height,
            [0x99; 32],
            32,
        ),
        Err(ReputationRuntimeError::InvalidQueryPage)
    ));
}

#[test]
fn producer_rejects_first_seen_material_before_policy_record_initialization() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(
        ReputationJournalProducerOutboxV1::open(temp.path(), producer_policy())
            .expect("producer outbox"),
    );
    assert!(matches!(
        por_producer(outbox).enqueue_terminal(provider(9), verified_por(0x10)),
        Err(ReputationRuntimeError::AuthorityPolicyLineage)
    ));
}

#[test]
fn por_source_lookup_releases_outbox_lock_and_rechecks_racing_insert() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let terminal = verified_por(0x11);
    let query = scripted_source_query(Ok(source_finalized_view(None)));
    let raced_outcome = Arc::new(Mutex::new(None));
    let raced_outcome_for_hook = Arc::clone(&raced_outcome);
    let outbox_for_hook = Arc::clone(&outbox);
    let terminal_for_hook = terminal.clone();
    query
        .lookup_hooks
        .lock()
        .expect("lookup hooks lock")
        .push_back(Box::new(move || {
            let outcome = outbox_for_hook
                .enqueue_payload(
                    provider(7),
                    terminal_for_hook.decided_at_unix_ms,
                    ReputationJournalPayloadV1::PorTerminal(terminal_for_hook),
                )
                .expect("racing producer insert");
            *raced_outcome_for_hook.lock().expect("raced outcome lock") = Some(outcome);
        }));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);

    let outcome = producer
        .enqueue_terminal(provider(7), terminal)
        .expect("outer replay after racing insert");
    let raced = raced_outcome
        .lock()
        .expect("raced outcome lock")
        .expect("lookup hook inserted the source");
    let ReputationJournalEnqueueOutcomeV1::Inserted {
        event_id: raced_event_id,
    } = raced
    else {
        panic!("the racing first writer must insert");
    };
    assert_eq!(
        outcome,
        ReputationJournalEnqueueOutcomeV1::ExactReplay {
            event_id: raced_event_id
        }
    );
    assert_eq!(outbox.status().expect("producer status").ready, 1);
}

#[test]
fn por_source_lookup_retries_insert_commit_compact_race_as_exact_replay() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 1;
    let outbox = Arc::new(open_initialized_producer_outbox(temp.path(), policy));
    let terminal = verified_por(0x51);
    let authoritative_entry = por_journal_entry(provider(7), terminal.clone());
    let authoritative_event_id = authoritative_entry.event_id;
    let authoritative_source_id = authoritative_entry.source_id;
    let authoritative_event =
        finalized_journal_event(1, 10, [0xB7; 32], 0, authoritative_entry);
    let query = scripted_source_query_sequence([
        Ok(source_finalized_view_at(
            9,
            [0xB5; 32],
            FINALIZED_AT_MS.saturating_add(500),
            None,
        )),
        Ok(source_finalized_view_at(
            11,
            [0xB8; 32],
            FINALIZED_AT_MS.saturating_add(1_000),
            Some(authoritative_event),
        )),
    ]);
    let post_compaction_snapshot = Arc::new(Mutex::new(None));
    let post_compaction_snapshot_for_hook = Arc::clone(&post_compaction_snapshot);
    let outbox_for_hook = Arc::clone(&outbox);
    let checkpoint_root = temp.path().to_path_buf();
    let terminal_for_hook = terminal.clone();
    query
        .lookup_hooks
        .lock()
        .expect("lookup hooks lock")
        .push_back(Box::new(move || {
            assert_eq!(
                insert_commit_and_compact_por_source(
                    &outbox_for_hook,
                    provider(7),
                    terminal_for_hook,
                    verified_por(0x52),
                ),
                authoritative_event_id
            );
            *post_compaction_snapshot_for_hook
                .lock()
                .expect("post-compaction snapshot lock") = Some(
                durable_journal_checkpoint_snapshot(&checkpoint_root, &outbox_for_hook),
            );
        }));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);

    assert_eq!(
        producer
            .enqueue_terminal(provider(7), terminal)
            .expect("retry authoritative exact replay after compaction"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay {
            event_id: authoritative_event_id
        }
    );
    let expected_snapshot = post_compaction_snapshot
        .lock()
        .expect("post-compaction snapshot lock")
        .clone()
        .expect("race hook captured the durable state");
    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), &outbox),
        expected_snapshot,
        "authoritative replay must not rewrite durable bytes or fingerprint"
    );
    let state = outbox.state.lock().expect("producer state");
    assert_eq!(
        state.checkpoint.source_replay_evicted_committed,
        Some(ReputationCommittedEventIdentityV1 {
            sequence: 1,
            block_height: 10,
            block_hash: [0xB7; 32],
            event_index: 0,
        })
    );
    assert_eq!(state.checkpoint.source_replay_eviction_count, 1);
    assert!(
        retained_journal_identities(&state.checkpoint)
            .all(|retained| retained.source_id != authoritative_source_id)
    );
}

#[test]
fn por_source_lookup_retries_insert_commit_compact_race_as_conflict() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 1;
    let outbox = Arc::new(open_initialized_producer_outbox(temp.path(), policy));
    let terminal = verified_por(0x53);
    let authoritative_entry = por_journal_entry(provider(8), terminal.clone());
    let authoritative_source_id = authoritative_entry.source_id;
    let authoritative_event =
        finalized_journal_event(1, 10, [0xB7; 32], 0, authoritative_entry);
    let query = scripted_source_query_sequence([
        Ok(source_finalized_view_at(
            9,
            [0xB5; 32],
            FINALIZED_AT_MS.saturating_add(500),
            None,
        )),
        Ok(source_finalized_view_at(
            11,
            [0xB8; 32],
            FINALIZED_AT_MS.saturating_add(1_000),
            Some(authoritative_event),
        )),
    ]);
    let post_compaction_snapshot = Arc::new(Mutex::new(None));
    let post_compaction_snapshot_for_hook = Arc::clone(&post_compaction_snapshot);
    let outbox_for_hook = Arc::clone(&outbox);
    let checkpoint_root = temp.path().to_path_buf();
    let terminal_for_hook = terminal.clone();
    query
        .lookup_hooks
        .lock()
        .expect("lookup hooks lock")
        .push_back(Box::new(move || {
            insert_commit_and_compact_por_source(
                &outbox_for_hook,
                provider(8),
                terminal_for_hook,
                verified_por(0x54),
            );
            *post_compaction_snapshot_for_hook
                .lock()
                .expect("post-compaction snapshot lock") = Some(
                durable_journal_checkpoint_snapshot(&checkpoint_root, &outbox_for_hook),
            );
        }));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);

    assert!(matches!(
        producer.enqueue_terminal(provider(7), terminal),
        Err(ReputationRuntimeError::JournalSourceConflict)
    ));
    let expected_snapshot = post_compaction_snapshot
        .lock()
        .expect("post-compaction snapshot lock")
        .clone()
        .expect("race hook captured the durable state");
    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), &outbox),
        expected_snapshot,
        "authoritative conflict must not rewrite durable bytes or fingerprint"
    );
    let state = outbox.state.lock().expect("producer state");
    assert_eq!(
        state.checkpoint.source_replay_evicted_committed,
        Some(ReputationCommittedEventIdentityV1 {
            sequence: 1,
            block_height: 10,
            block_hash: [0xB7; 32],
            event_index: 0,
        })
    );
    assert_eq!(state.checkpoint.source_replay_eviction_count, 1);
    assert!(
        retained_journal_identities(&state.checkpoint)
            .all(|retained| retained.source_id != authoritative_source_id)
    );
}

#[test]
fn por_source_lookup_recovers_exact_replay_after_local_tombstone_eviction() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 1;
    let outbox = Arc::new(open_initialized_producer_outbox(temp.path(), policy));
    let producer = por_producer(Arc::clone(&outbox));
    let first_terminal = verified_por(0x12);
    let second_terminal = verified_por(0x13);
    let first = match producer
        .enqueue_terminal(provider(7), first_terminal.clone())
        .expect("first terminal")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let second = match producer
        .enqueue_terminal(provider(8), second_terminal)
        .expect("second terminal")
    {
        ReputationJournalEnqueueOutcomeV1::Inserted { event_id }
        | ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id } => event_id,
    };
    let baseline = ReputationFinalizedIdentityV1 {
        height: 9,
        block_hash: [0xB5; 32],
    };
    outbox
        .begin_submission(first, baseline)
        .expect("begin first");
    outbox
        .begin_submission(second, baseline)
        .expect("begin second");
    outbox
        .acknowledge_committed(
            first,
            ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xB7; 32],
                event_index: 0,
            },
        )
        .expect("commit first");
    outbox
        .acknowledge_committed(
            second,
            ReputationCommittedEventIdentityV1 {
                sequence: 2,
                block_height: 10,
                block_hash: [0xB7; 32],
                event_index: 1,
            },
        )
        .expect("commit second");
    let first_source =
        ReputationJournalSourceIdV1::for_por_challenge(first_terminal.challenge_id);
    {
        let state = outbox.state.lock().expect("producer state");
        assert!(
            retained_journal_identities(&state.checkpoint)
                .all(|retained| retained.source_id != first_source),
            "the first local tombstone must be evicted before authoritative replay"
        );
    }

    let finalized = finalized_journal_event(
        1,
        10,
        [0xB7; 32],
        0,
        por_journal_entry(provider(7), first_terminal.clone()),
    );
    let query = scripted_source_query(Ok(source_finalized_view(Some(finalized))));
    let producer = por_producer_with_query(Arc::clone(&outbox), query);
    let before = outbox.status().expect("status before replay");
    assert_eq!(
        producer
            .enqueue_terminal(provider(7), first_terminal)
            .expect("authoritative exact replay"),
        ReputationJournalEnqueueOutcomeV1::ExactReplay { event_id: first }
    );
    assert_eq!(outbox.status().expect("status after replay"), before);
}

#[test]
fn source_replay_exact_floor_survives_restart_and_rejects_stale_or_forked_absence() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 1;
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        policy.clone(),
    ));
    insert_commit_and_compact_por_source(
        &outbox,
        provider(7),
        verified_por(0x55),
        verified_por(0x56),
    );
    {
        let state = outbox.state.lock().expect("producer state");
        assert_eq!(
            state.checkpoint.source_replay_evicted_committed,
            Some(ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xB7; 32],
                event_index: 0,
            })
        );
        assert_eq!(state.checkpoint.source_replay_eviction_count, 1);
        assert_ne!(state.mutation_generation, 0);
    }
    drop(outbox);

    let restored = Arc::new(
        ReputationJournalProducerOutboxV1::open(temp.path(), policy)
            .expect("restore replay-height floor"),
    );
    {
        let state = restored.state.lock().expect("restored producer state");
        assert_eq!(
            state.checkpoint.source_replay_evicted_committed,
            Some(ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xB7; 32],
                event_index: 0,
            })
        );
        assert_eq!(state.checkpoint.source_replay_eviction_count, 1);
        assert_eq!(
            state.mutation_generation, 0,
            "the concurrency generation is intentionally process-local"
        );
    }
    let stale_query = scripted_source_query(Ok(source_finalized_view_at(
        9,
        [0xB5; 32],
        FINALIZED_AT_MS.saturating_add(500),
        None,
    )));
    let producer = por_producer_with_query(Arc::clone(&restored), stale_query);
    let durable_before = durable_journal_checkpoint_snapshot(temp.path(), &restored);

    assert!(matches!(
        producer.enqueue_terminal(provider(10), verified_por(0x57)),
        Err(ReputationRuntimeError::FinalizedRollback)
    ));
    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), &restored),
        durable_before,
        "a view behind the persisted replay floor must not mutate bytes or fingerprint"
    );
    assert_eq!(
        restored
            .state
            .lock()
            .expect("restored producer state")
            .mutation_generation,
        0
    );

    let forked_query = scripted_source_query(Ok(source_finalized_view_at(
        10,
        [0xBA; 32],
        FINALIZED_AT_MS.saturating_add(500),
        None,
    )));
    let producer = por_producer_with_query(Arc::clone(&restored), forked_query);
    assert!(matches!(
        producer.enqueue_terminal(provider(11), verified_por(0x5A)),
        Err(ReputationRuntimeError::FinalizedFork)
    ));
    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), &restored),
        durable_before,
        "a same-height fork of the exact replay floor must not mutate durable state"
    );
}

#[test]
fn observed_tombstone_compaction_advances_exact_source_replay_floor() {
    let temp = TempDir::new().expect("tempdir");
    let mut policy = producer_policy();
    policy.max_completed = 1;
    let outbox = open_initialized_producer_outbox(temp.path(), policy);
    let block_hash = [0xB9; 32];
    let first = finalized_journal_event(
        1,
        10,
        block_hash,
        0,
        por_journal_entry(provider(7), verified_por(0x58)),
    );
    let second = finalized_journal_event(
        2,
        10,
        block_hash,
        1,
        por_journal_entry(provider(8), verified_por(0x59)),
    );
    let first_source = first.entry.source_id;
    let second_source = second.entry.source_id;

    assert_eq!(
        outbox
            .reconcile_finalized_journal_page(ReputationJournalFinalizedEventPageV1 {
                finalized_cursor: ReputationJournalFinalizedCursorV1 {
                    height: 10,
                    block_hash,
                    finalized_at_unix_ms: FINALIZED_AT_MS.saturating_add(100),
                },
                events: vec![first, second],
                has_more: false,
                next_after: None,
            })
            .expect("reconcile external finalized events"),
        0
    );

    let state = outbox.state.lock().expect("producer state");
    assert_eq!(
        state.checkpoint.source_replay_evicted_committed,
        Some(ReputationCommittedEventIdentityV1 {
            sequence: 1,
            block_height: 10,
            block_hash,
            event_index: 0,
        })
    );
    assert_eq!(state.checkpoint.source_replay_eviction_count, 1);
    assert_eq!(state.checkpoint.observed.len(), 1);
    assert_eq!(state.checkpoint.observed[0].source_id, second_source);
    assert!(
        retained_journal_identities(&state.checkpoint)
            .all(|retained| retained.source_id != first_source)
    );
}

#[test]
fn por_source_lookup_fails_closed_after_bounded_generation_races() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let initial_generation = outbox
        .state
        .lock()
        .expect("producer state")
        .mutation_generation;
    let query = scripted_source_query(Ok(source_finalized_view(None)));
    for marker in [0x61, 0x62, 0x63] {
        let outbox_for_hook = Arc::clone(&outbox);
        query
            .lookup_hooks
            .lock()
            .expect("lookup hooks lock")
            .push_back(Box::new(move || {
                let terminal = verified_por(marker);
                assert!(matches!(
                    outbox_for_hook.enqueue_payload(
                        provider(marker),
                        terminal.decided_at_unix_ms,
                        ReputationJournalPayloadV1::PorTerminal(terminal),
                    ),
                    Ok(ReputationJournalEnqueueOutcomeV1::Inserted { .. })
                ));
            }));
    }
    let candidate = verified_por(0x60);
    let candidate_source =
        ReputationJournalSourceIdV1::for_por_challenge(candidate.challenge_id);
    let producer = por_producer_with_query(Arc::clone(&outbox), query);

    assert!(matches!(
        producer.enqueue_terminal(provider(7), candidate),
        Err(ReputationRuntimeError::JournalReplayRaceExhausted)
    ));
    let state = outbox.state.lock().expect("producer state");
    assert_eq!(
        state.mutation_generation,
        initial_generation
            + u64::try_from(NATIVE_SOURCE_REPLAY_MAX_QUERY_ATTEMPTS_V1)
                .expect("retry bound fits u64")
    );
    assert_eq!(state.checkpoint.pending.len(), 3);
    assert!(
        retained_journal_identities(&state.checkpoint)
            .all(|retained| retained.source_id != candidate_source)
    );
}

#[test]
fn failed_durable_commit_does_not_advance_mutation_generation() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = open_initialized_producer_outbox(temp.path(), producer_policy());
    let (generation_before, checkpoint_before, fingerprint_before) = {
        let state = outbox.state.lock().expect("producer state");
        (
            state.mutation_generation,
            state.checkpoint.clone(),
            state.fingerprint,
        )
    };
    let checkpoint_path = temp
        .path()
        .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1);
    let mut concurrent_bytes =
        fs::read(&checkpoint_path).expect("read producer checkpoint bytes");
    concurrent_bytes.push(0);
    fs::write(&checkpoint_path, concurrent_bytes).expect("simulate concurrent durable writer");

    let terminal = verified_por(0x64);
    assert!(matches!(
        outbox.enqueue_payload(
            provider(7),
            terminal.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(terminal),
        ),
        Err(ReputationRuntimeError::CheckpointStale)
    ));
    let state = outbox
        .state
        .lock()
        .expect("producer state after stale commit");
    assert_eq!(state.mutation_generation, generation_before);
    assert_eq!(state.checkpoint, checkpoint_before);
    assert_eq!(state.fingerprint, fingerprint_before);
}

#[test]
fn durability_poison_is_rechecked_after_waiting_for_state_lock() {
    let temp = TempDir::new().expect("tempdir");
    let outbox = Arc::new(open_initialized_producer_outbox(
        temp.path(),
        producer_policy(),
    ));
    let checkpoint_before = durable_journal_checkpoint_snapshot(temp.path(), outbox.as_ref());
    let state_guard = outbox.state.lock().expect("hold producer state");
    let state_before = (
        state_guard.checkpoint.clone(),
        state_guard.fingerprint,
        state_guard.mutation_generation,
    );
    let store_calls_before = outbox.store_commit_calls.load(Ordering::Relaxed);
    let (passed_early_check_tx, passed_early_check_rx) = std::sync::mpsc::channel();
    let waiter_outbox = Arc::clone(&outbox);
    let waiter = std::thread::spawn(move || {
        waiter_outbox
            .ensure_durable()
            .expect("legacy early durability observation");
        passed_early_check_tx
            .send(())
            .expect("signal early durability observation");
        waiter_outbox.status()
    });
    passed_early_check_rx
        .recv()
        .expect("waiter passed early durability observation");
    outbox.durability_poisoned.store(true, Ordering::Release);
    drop(state_guard);

    assert!(matches!(
        waiter.join().expect("join durability waiter"),
        Err(ReputationRuntimeError::CheckpointDurabilityUncertain)
    ));
    assert_eq!(
        durable_journal_checkpoint_snapshot(temp.path(), outbox.as_ref()),
        checkpoint_before
    );
    let state = outbox.state.lock().expect("producer state after poison");
    assert_eq!(
        (
            state.checkpoint.clone(),
            state.fingerprint,
            state.mutation_generation
        ),
        state_before
    );
    assert_eq!(
        outbox.store_commit_calls.load(Ordering::Relaxed),
        store_calls_before
    );
}

#[test]
fn sealed_checkpoint_exact_and_one_predecessor_local_cache_recover() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let runtime = Arc::new(TestJournalCheckpointRuntime::new());
    let outbox = open_initialized_sealed_producer_outbox(
        temp.path(),
        policy.clone(),
        Arc::clone(&runtime),
    );
    let exact_bytes = fs::read(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
    )
    .expect("exact local cache");
    let exact_record = runtime.latest().expect("exact sealed record");
    let canonical_record = exact_record
        .to_canonical_bytes(policy.checkpoint_max_bytes)
        .expect("canonical sealed record");
    assert_eq!(
        ReputationJournalSealedCheckpointRecordV1::from_canonical_bytes(
            &canonical_record,
            policy.checkpoint_max_bytes,
        )
        .expect("decode canonical sealed record"),
        exact_record
    );
    let mut trailing_record = canonical_record;
    trailing_record.push(0);
    assert!(matches!(
        ReputationJournalSealedCheckpointRecordV1::from_canonical_bytes(
            &trailing_record,
            policy.checkpoint_max_bytes,
        ),
        Err(ReputationRuntimeError::InvalidSealedCheckpoint)
    ));
    let exact_cas_calls = runtime.cas_calls.load(Ordering::Relaxed);
    drop(outbox);

    let exact = open_initialized_sealed_producer_outbox(
        temp.path(),
        policy.clone(),
        Arc::clone(&runtime),
    );
    assert_eq!(
        fs::read(
            temp.path()
                .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1)
        )
        .expect("reopened exact local cache"),
        exact_bytes
    );
    assert_eq!(runtime.latest().as_ref(), Some(&exact_record));
    assert_eq!(
        runtime.cas_calls.load(Ordering::Relaxed),
        exact_cas_calls,
        "an exact restart must not reseal unchanged bytes"
    );

    let terminal = verified_por(0xD1);
    assert!(matches!(
        exact.enqueue_payload(
            provider(7),
            terminal.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(terminal),
        ),
        Ok(ReputationJournalEnqueueOutcomeV1::Inserted { .. })
    ));
    let successor = runtime.latest().expect("sealed successor");
    assert_eq!(
        successor.predecessor_checkpoint_digest(),
        Some(exact_record.checkpoint_digest())
    );
    drop(exact);
    fs::write(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
        &exact_bytes,
    )
    .expect("restore one-predecessor cache");

    let recovered = open_initialized_sealed_producer_outbox(
        temp.path(),
        policy.clone(),
        Arc::clone(&runtime),
    );
    assert_eq!(
        fs::read(
            temp.path()
                .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1)
        )
        .expect("recovered local cache"),
        successor.checkpoint_bytes()
    );
    assert_eq!(recovered.status().expect("recovered status").ready, 1);
    drop(recovered);
    fs::remove_file(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
    )
    .expect("remove local cache");
    let absent =
        open_initialized_sealed_producer_outbox(temp.path(), policy, Arc::clone(&runtime));
    assert_eq!(
        fs::read(
            temp.path()
                .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1)
        )
        .expect("recovered absent local cache"),
        successor.checkpoint_bytes()
    );
    assert_eq!(absent.status().expect("absent recovery status").ready, 1);
}

#[test]
fn sealed_checkpoint_rejects_an_old_but_valid_local_checkpoint() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let runtime = Arc::new(TestJournalCheckpointRuntime::new());
    let outbox = open_initialized_sealed_producer_outbox(
        temp.path(),
        policy.clone(),
        Arc::clone(&runtime),
    );
    let old_bytes = fs::read(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
    )
    .expect("old valid checkpoint");
    for marker in [0xD2, 0xD3] {
        let terminal = verified_por(marker);
        outbox
            .enqueue_payload(
                provider(marker),
                terminal.decided_at_unix_ms,
                ReputationJournalPayloadV1::PorTerminal(terminal),
            )
            .expect("advance sealed checkpoint");
    }
    drop(outbox);
    fs::write(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
        old_bytes,
    )
    .expect("install old valid local checkpoint");
    let record = authority_record(
        policy.authority_policy.clone(),
        FINALIZED_AT_MS.saturating_sub(1_000),
    );
    let runtime_trait: Arc<dyn ReputationJournalCheckpointRuntimeV1> = runtime;
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open_sealed_with_authority_policy_history(
            temp.path(),
            policy,
            &[record],
            ReputationJournalFinalizedCursorV1 {
                height: 1,
                block_hash: [0x70; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS,
            },
            sealed_checkpoint_policy(),
            runtime_trait,
        ),
        Err(ReputationRuntimeError::JournalCheckpointRollback)
    ));
}

#[test]
fn sealed_checkpoint_rejects_a_missing_external_head_for_local_state() {
    let temp = TempDir::new().expect("tempdir");
    let policy = producer_policy();
    let runtime = Arc::new(TestJournalCheckpointRuntime::new());
    let outbox = open_initialized_sealed_producer_outbox(
        temp.path(),
        policy.clone(),
        Arc::clone(&runtime),
    );
    drop(outbox);
    *runtime.latest.lock().expect("sealed checkpoint lock") = None;
    let record = authority_record(
        policy.authority_policy.clone(),
        FINALIZED_AT_MS.saturating_sub(1_000),
    );
    let runtime_trait: Arc<dyn ReputationJournalCheckpointRuntimeV1> = runtime;
    assert!(matches!(
        ReputationJournalProducerOutboxV1::open_sealed_with_authority_policy_history(
            temp.path(),
            policy,
            &[record],
            ReputationJournalFinalizedCursorV1 {
                height: 1,
                block_hash: [0x70; 32],
                finalized_at_unix_ms: FINALIZED_AT_MS,
            },
            sealed_checkpoint_policy(),
            runtime_trait,
        ),
        Err(ReputationRuntimeError::JournalCheckpointSealMissing)
    ));
}

#[test]
fn sealed_checkpoint_rejects_canonical_floor_and_count_substitution() {
    for case in 0_u8..5 {
        let temp = TempDir::new().expect("tempdir");
        let mut policy = producer_policy();
        policy.max_completed = 1;
        let runtime = Arc::new(TestJournalCheckpointRuntime::new());
        let outbox = open_initialized_sealed_producer_outbox(
            temp.path(),
            policy.clone(),
            Arc::clone(&runtime),
        );
        let first_terminal = verified_por(0xD6);
        let second_terminal = verified_por(0xD7);
        let first = match outbox
            .enqueue_payload(
                provider(7),
                first_terminal.decided_at_unix_ms,
                ReputationJournalPayloadV1::PorTerminal(first_terminal),
            )
            .expect("first compacted source")
        {
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id } => event_id,
            ReputationJournalEnqueueOutcomeV1::ExactReplay { .. } => {
                panic!("first source must be new")
            }
        };
        let second = match outbox
            .enqueue_payload(
                provider(8),
                second_terminal.decided_at_unix_ms,
                ReputationJournalPayloadV1::PorTerminal(second_terminal),
            )
            .expect("second compacted source")
        {
            ReputationJournalEnqueueOutcomeV1::Inserted { event_id } => event_id,
            ReputationJournalEnqueueOutcomeV1::ExactReplay { .. } => {
                panic!("second source must be new")
            }
        };
        let baseline = ReputationFinalizedIdentityV1 {
            height: 9,
            block_hash: [0xB5; 32],
        };
        outbox
            .begin_submission(first, baseline)
            .expect("begin first source");
        outbox
            .begin_submission(second, baseline)
            .expect("begin second source");
        outbox
            .acknowledge_committed(
                first,
                ReputationCommittedEventIdentityV1 {
                    sequence: 1,
                    block_height: 10,
                    block_hash: [0xB7; 32],
                    event_index: 5,
                },
            )
            .expect("commit first source");
        outbox
            .acknowledge_committed(
                second,
                ReputationCommittedEventIdentityV1 {
                    sequence: 2,
                    block_height: 11,
                    block_hash: [0xB8; 32],
                    event_index: 0,
                },
            )
            .expect("commit second source");
        drop(outbox);

        let sealed = runtime.latest().expect("sealed compacted checkpoint");
        let policy_digest = policy.digest().expect("producer policy digest");
        let mut substituted =
            decode_journal_checkpoint(sealed.checkpoint_bytes(), &policy, policy_digest)
                .expect("decode sealed compacted checkpoint");
        assert_eq!(
            substituted.source_replay_evicted_committed,
            Some(ReputationCommittedEventIdentityV1 {
                sequence: 1,
                block_height: 10,
                block_hash: [0xB7; 32],
                event_index: 5,
            })
        );
        assert_eq!(substituted.source_replay_eviction_count, 1);
        let expected = match case {
            0 => {
                substituted.source_replay_evicted_committed = None;
                substituted.source_replay_eviction_count = 0;
                ReputationRuntimeError::JournalCheckpointRollback
            }
            1 => {
                substituted
                    .source_replay_evicted_committed
                    .as_mut()
                    .expect("evicted floor")
                    .event_index = 4;
                ReputationRuntimeError::JournalCheckpointFork
            }
            2 => {
                substituted
                    .source_replay_evicted_committed
                    .as_mut()
                    .expect("evicted floor")
                    .event_index = 6;
                ReputationRuntimeError::JournalCheckpointFork
            }
            3 => {
                substituted
                    .source_replay_evicted_committed
                    .as_mut()
                    .expect("evicted floor")
                    .block_hash = [0xEE; 32];
                ReputationRuntimeError::JournalCheckpointFork
            }
            4 => {
                substituted.source_replay_eviction_count = 2;
                ReputationRuntimeError::JournalCheckpointFork
            }
            _ => unreachable!("bounded test case"),
        };
        validate_journal_checkpoint(&substituted, &policy, policy_digest)
            .expect("substituted local checkpoint remains canonical");
        let substituted_bytes =
            norito::to_bytes(&substituted).expect("encode canonical substituted checkpoint");
        assert_ne!(substituted_bytes, sealed.checkpoint_bytes());
        fs::write(
            temp.path()
                .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
            substituted_bytes,
        )
        .expect("install substituted canonical local checkpoint");
        let record = authority_record(
            policy.authority_policy.clone(),
            FINALIZED_AT_MS.saturating_sub(1_000),
        );
        let runtime_trait: Arc<dyn ReputationJournalCheckpointRuntimeV1> = runtime;
        let result =
            ReputationJournalProducerOutboxV1::open_sealed_with_authority_policy_history(
                temp.path(),
                policy,
                &[record],
                ReputationJournalFinalizedCursorV1 {
                    height: 1,
                    block_hash: [0x70; 32],
                    finalized_at_unix_ms: FINALIZED_AT_MS,
                },
                sealed_checkpoint_policy(),
                runtime_trait,
            );
        assert_eq!(
            result.err(),
            Some(expected),
            "floor substitution case {case}"
        );
    }
}

#[test]
fn ambiguous_sealed_cas_poisons_without_advancing_local_state() {
    let temp = TempDir::new().expect("tempdir");
    let runtime = Arc::new(TestJournalCheckpointRuntime::new());
    let outbox = open_initialized_sealed_producer_outbox(
        temp.path(),
        producer_policy(),
        Arc::clone(&runtime),
    );
    let local_before = fs::read(
        temp.path()
            .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1),
    )
    .expect("local cache before ambiguous CAS");
    let sealed_before = runtime.latest().expect("sealed head before ambiguous CAS");
    let state_before = {
        let state = outbox.state.lock().expect("producer state");
        (
            state.checkpoint.clone(),
            state.fingerprint,
            state.mutation_generation,
            state.sealed_record.clone(),
        )
    };
    runtime.arm_cas_error(ReputationJournalCheckpointExternalErrorV1::Ambiguous, true);
    let terminal = verified_por(0xD4);

    assert_eq!(
        outbox.enqueue_payload(
            provider(7),
            terminal.decided_at_unix_ms,
            ReputationJournalPayloadV1::PorTerminal(terminal),
        ),
        Err(ReputationRuntimeError::JournalCheckpointSealAmbiguous)
    );
    assert_eq!(
        fs::read(
            temp.path()
                .join(REPUTATION_JOURNAL_PRODUCER_CHECKPOINT_FILE_NAME_V1)
        )
        .expect("local cache after ambiguous CAS"),
        local_before
    );
    let state = outbox
        .state
        .lock()
        .expect("producer state after ambiguous CAS");
    assert_eq!(
        (
            state.checkpoint.clone(),
            state.fingerprint,
            state.mutation_generation,
            state.sealed_record.clone(),
        ),
        state_before
    );
    drop(state);
    assert_ne!(runtime.latest().as_ref(), Some(&sealed_before));
    assert!(matches!(
        outbox.status(),
        Err(ReputationRuntimeError::CheckpointDurabilityUncertain)
    ));
}

