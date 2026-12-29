#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    str::FromStr,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use iroha_crypto::{Algorithm, KeyPair, Signature as IrohaSignature, SignatureOf};
use iroha_data_model::{
    ChainId,
    isi::{InstructionBox, sorafs::CompleteReplicationOrder},
    metadata::Metadata,
    name::Name,
    sorafs::{
        capacity::{CapacityDeclarationRecord, ProviderId},
        moderation::{
            ADVERSARIAL_CORPUS_VERSION_V1, AdversarialCorpusManifestV1,
            AdversarialPerceptualFamilyV1, AdversarialPerceptualVariantV1,
            MODERATION_REPRO_MANIFEST_VERSION_V1, MODERATION_TRUST_POLICY_VERSION_V1,
            ModerationModelFingerprintV1, ModerationReproBodyV1, ModerationReproManifestV1,
            ModerationReproSignatureV1, ModerationSeedMaterialV1, ModerationThresholdsV1,
            ModerationTrustPolicyBodyV1, ModerationTrustPolicySignatureV1, ModerationTrustPolicyV1,
            ModerationTrustedSignerV1,
        },
        moderation_ledger::{
            REPAIR_LEDGER_TASK_VERSION_V1, RepairFinalizedCursorV1, RepairFinalizedStatusV1,
            RepairLedgerStatusV1, RepairLedgerTaskPageV1, RepairLedgerTaskV1,
            RepairLedgerTerminalKindV1, sorafs_repair_task_id_v1,
        },
        pin_registry::{
            ChunkerProfileHandle, ManifestDigest, ManifestRootCid, PinManifestFinalizedCursorV1,
            PinManifestRecord, PinPolicy as RegistryPinPolicy, ProviderIngestCompletionAuthorityV1,
            ProviderIngestFinalizedAnchorV1, ReplicationOrderId, ReplicationOrderRecord,
            ReplicationOrderStatus, StorageClass,
        },
        reserve::{ReserveDuration, ReservePolicyV1, ReserveTier},
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_telemetry::metrics::global_or_default;
use norito::to_bytes;
use sorafs_car::{CarBuildPlan, CarWriter, compute_chunk_plan_digest_sha3};
use sorafs_manifest::PorReportIsoWeek;
use sorafs_manifest::{
    DagCodecId, ManifestBuilder, PinPolicy, REPUTATION_PROVIDER_INPUT_VERSION_V1,
    REPUTATION_PROVIDER_METRICS_VERSION_V1, REPUTATION_SCORING_EVIDENCE_VERSION_V1,
    REPUTATION_SNAPSHOT_TRUST_POLICY_VERSION_V1, REPUTATION_TRUSTED_SIGNER_VERSION_V1,
    ReputationProviderInputV1, ReputationProviderMetricsV1, ReputationReserveStageV1,
    ReputationScoringEvidenceV1, ReputationSnapshotSignatureV1, ReputationSnapshotTrustPolicyV1,
    ReputationTrustedSignerV1, ReputationWeightsV1, SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
    SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1, SORAFS_APPEAL_FINANCE_SETTLEMENT_RECEIPT_VERSION_V1,
    SORAFS_MODERATION_BALLOT_GOVERNANCE_EVENT_VERSION_V1, SORAFS_RECONCILIATION_REPORT_VERSION_V1,
    SignedReputationSnapshotV1, SoraFsAppealFinanceAccountFlowV1, SoraFsAppealFinanceJurorPayoutV1,
    SoraFsAppealFinanceOutcomeV1, SoraFsAppealFinanceReportV1,
    SoraFsAppealFinanceSettlementReceiptV1, SoraFsAppealFinanceWeeklyRollupV1,
    SoraFsModerationBallotGovernanceEventKindV1, SoraFsModerationBallotGovernanceEventV1,
    SoraFsModerationBallotGovernanceTallyV1, SoraFsModerationVoteChoiceV1,
    SoraFsModerationVoteCountsV1, SorafsReconciliationReportV1, build_reputation_snapshot,
    capacity::{
        CAPACITY_DECLARATION_VERSION_V1, CapacityDeclarationV1, CapacityMetadataEntry,
        ChunkerCommitmentV1, LaneCommitmentV1, REPLICATION_ORDER_VERSION_V1,
        ReplicationAssignmentV1, ReplicationOrderSlaV1, ReplicationOrderV1,
    },
    deal::DealSettlementV1,
    repair::{
        GC_AUDIT_EVENT_VERSION_V1, GC_AUDIT_PAYLOAD_VERSION_V1, GcAuditEventV1,
        REPAIR_EVIDENCE_VERSION_V1, REPAIR_REPORT_VERSION_V1, RepairCauseV1, RepairEvidenceV1,
        RepairManualCauseV1, RepairReportV1, RepairTicketId,
    },
};
use tempfile::TempDir;

use super::*;
use crate::config::RuntimeRetentionPolicy;
use crate::por::test_support::{
    resign_sample_verdict as resign_por_sample_verdict,
    sample_auditor_keys as por_sample_auditor_keys, sample_challenge as por_sample_challenge,
    sample_proof as por_sample_proof, sample_provider_key as por_sample_provider_key,
    sample_replay_archive_head as por_sample_replay_archive_head,
    sample_replay_archive_record_and_head as por_sample_replay_archive_record_and_head,
    sample_verdict as por_sample_verdict,
};
use crate::repair_ledger_projection::RepairLedgerTaskProjectionBuilderV1;

#[test]
fn finalized_capacity_projection_has_no_production_local_mutation_entrypoints() {
    let source = include_str!("../../lib.rs");
    for (prefix, method) in [
        ("pub fn ", "record_capacity_declaration"),
        ("pub fn ", "schedule_replication_order"),
        ("pub fn ", "complete_replication_order"),
        ("fn ", "record_uptime_observation"),
        ("fn ", "record_por_observation"),
        ("fn ", "record_replication_failure"),
    ] {
        let retired = format!("{prefix}{method}(");
        assert!(
            !source.contains(&retired),
            "retired local capacity mutation entrypoint reappeared: {retired}"
        );
    }
    for method in [
        "record_capacity_declaration",
        "schedule_replication_order",
        "complete_replication_order",
    ] {
        let test_only = format!("pub(crate) fn {method}(");
        let offset = source.find(&test_only).expect("test-only capacity helper");
        let prefix = &source[offset.saturating_sub(32)..offset];
        assert!(
            prefix.contains("#[cfg(test)]"),
            "capacity mutation helper must remain cfg(test)-gated: {test_only}"
        );
    }
}

#[derive(Debug)]
struct SuccessfulPorRepairHandoff;

impl PorRepairHandoff for SuccessfulPorRepairHandoff {
    fn enqueue_failed_por_repair(
        &self,
        intent: &PorFailedRepairIntentV1,
    ) -> Result<[u8; 32], PorRepairHandoffError> {
        Ok(intent.repair_task_id())
    }
}

#[derive(Debug, Default)]
struct RecordingReputationAdmission {
    retained: Mutex<
        Option<(
            ProviderId,
            iroha_data_model::sorafs::reputation::PorTerminalOutcomeV1,
        )>,
    >,
    calls: AtomicU64,
}

impl reputation::runtime::ReputationNativeOutcomeAdmissionApiV1 for RecordingReputationAdmission {
    fn activation_state(
        &self,
    ) -> Result<
        reputation::runtime::ReputationNativeOutcomeAdmissionStateV1,
        reputation::runtime::ReputationRuntimeError,
    > {
        Ok(reputation::runtime::ReputationNativeOutcomeAdmissionStateV1::Active)
    }

    fn record_por_terminal(
        &self,
        provider_id: ProviderId,
        outcome: iroha_data_model::sorafs::reputation::PorTerminalOutcomeV1,
    ) -> Result<
        reputation::runtime::ReputationJournalEnqueueOutcomeV1,
        reputation::runtime::ReputationRuntimeError,
    > {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let mut retained = self
            .retained
            .lock()
            .map_err(|_| reputation::runtime::ReputationRuntimeError::RuntimePoisoned)?;
        let event_id = iroha_data_model::sorafs::reputation::ReputationJournalEventIdV1([0xE1; 32]);
        match retained.as_ref() {
            None => {
                *retained = Some((provider_id, outcome));
                Ok(reputation::runtime::ReputationJournalEnqueueOutcomeV1::Inserted { event_id })
            }
            Some((retained_provider, retained_outcome))
                if *retained_provider == provider_id && *retained_outcome == outcome =>
            {
                Ok(
                    reputation::runtime::ReputationJournalEnqueueOutcomeV1::ExactReplay {
                        event_id,
                    },
                )
            }
            Some(_) => Err(reputation::runtime::ReputationRuntimeError::JournalSourceConflict),
        }
    }

    fn record_authenticated_stream_token_validation(
        &self,
        _provider_id: ProviderId,
        _outcome: iroha_data_model::sorafs::reputation::StreamTokenValidationOutcomeV1,
    ) -> Result<
        reputation::runtime::StreamTokenReputationAdmissionOutcomeV1,
        reputation::runtime::ReputationRuntimeError,
    > {
        Err(reputation::runtime::ReputationRuntimeError::RuntimeBindingMismatch)
    }
}

fn startup_por_archive_binding(seed: u8) -> PorFinalizedReplayArchiveBindingV1 {
    let key_pair =
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("test Ed25519 key");
    let public_key = key_pair.public_key().to_bytes().1;
    let mut signing_public_key = [0_u8; 32];
    signing_public_key.copy_from_slice(&public_key);
    PorFinalizedReplayArchiveBindingV1::try_new(
        [seed.wrapping_add(1); 32],
        7,
        [seed.wrapping_add(2); 32],
        signing_public_key,
    )
    .expect("valid archive binding")
}

fn storage_config_with_por_archive(
    binding: PorFinalizedReplayArchiveBindingV1,
) -> (StorageConfig, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    let policy = config::PorReplayArchivePolicyV1::try_new(
        "hsm://sorafs/por-replay-archive/primary",
        binding,
        Duration::from_secs(1),
        16,
        iroha_config::parameters::defaults::sorafs::storage::por_replay_archive::MAX_SUCCESSOR_RECEIPTS,
        iroha_config::parameters::defaults::sorafs::storage::por_replay_archive::MAX_SUCCESSOR_PROOF_BYTES,
    )
    .expect("valid replay-archive worker policy");
    let config = StorageConfig::builder()
        .enabled(true)
        .data_dir(root.join("storage"))
        .por_replay_archive_policy(Some(policy))
        .build();
    (config, temp_dir)
}

#[derive(Debug)]
struct StartupPorReplayArchive {
    handle: &'static str,
    first_binding: PorFinalizedReplayArchiveBindingV1,
    later_binding: Option<PorFinalizedReplayArchiveBindingV1>,
    readiness_error: Option<PorFinalizedReplayArchiveExternalErrorV1>,
    current_head: Option<PorFinalizedReplayArchiveReceiptV1>,
    lookup_result: Option<PorFinalizedReplayArchiveLookupV1>,
    binding_calls: AtomicUsize,
    lookup_calls: AtomicUsize,
}

impl StartupPorReplayArchive {
    fn exact(binding: PorFinalizedReplayArchiveBindingV1) -> Self {
        Self {
            handle: "hsm://sorafs/por-replay-archive/primary",
            first_binding: binding,
            later_binding: None,
            readiness_error: None,
            current_head: None,
            lookup_result: None,
            binding_calls: AtomicUsize::new(0),
            lookup_calls: AtomicUsize::new(0),
        }
    }
}

impl PorFinalizedReplayArchiveV1 for StartupPorReplayArchive {
    fn runtime_handle(&self) -> &str {
        self.handle
    }

    fn binding(
        &self,
    ) -> Result<PorFinalizedReplayArchiveBindingV1, PorFinalizedReplayArchiveExternalErrorV1> {
        let call = self.binding_calls.fetch_add(1, Ordering::Relaxed);
        Ok(if call == 0 {
            self.first_binding
        } else {
            self.later_binding.unwrap_or(self.first_binding)
        })
    }

    fn check_readiness(&self) -> Result<(), PorFinalizedReplayArchiveExternalErrorV1> {
        self.readiness_error.map_or(Ok(()), Err)
    }

    fn current_head(
        &self,
    ) -> Result<Option<PorFinalizedReplayArchiveReceiptV1>, PorFinalizedReplayArchiveExternalErrorV1>
    {
        Ok(self.current_head)
    }

    fn append(
        &self,
        _record: &PorFinalizedReplayArchiveRecordV1,
        _expected_previous_head: Option<[u8; 32]>,
    ) -> Result<PorFinalizedReplayArchiveReceiptV1, PorFinalizedReplayArchiveExternalErrorV1> {
        Err(PorFinalizedReplayArchiveExternalErrorV1::Rejected)
    }

    fn lookup(
        &self,
        challenge_id: [u8; 32],
        expected_checkpoint_head: PorFinalizedReplayArchiveReceiptV1,
        _proof_bounds: PorFinalizedReplayArchiveProofBoundsV1,
    ) -> Result<PorFinalizedReplayArchiveLookupV1, PorFinalizedReplayArchiveExternalErrorV1> {
        self.lookup_calls.fetch_add(1, Ordering::Relaxed);
        if self.current_head != Some(expected_checkpoint_head) {
            return Err(PorFinalizedReplayArchiveExternalErrorV1::Rejected);
        }
        match self.lookup_result.as_ref() {
            Some(PorFinalizedReplayArchiveLookupV1::Found(readback))
                if readback.record.challenge_id() == challenge_id =>
            {
                Ok(PorFinalizedReplayArchiveLookupV1::Found(readback.clone()))
            }
            Some(PorFinalizedReplayArchiveLookupV1::Absent(absence))
                if absence.challenge_id() == challenge_id =>
            {
                Ok(PorFinalizedReplayArchiveLookupV1::Absent(absence.clone()))
            }
            _ => Err(PorFinalizedReplayArchiveExternalErrorV1::Rejected),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum PostQualificationDrift {
    Handle,
    Readiness,
}

#[derive(Debug)]
struct PostQualificationDriftArchive {
    inner: StartupPorReplayArchive,
    drift: PostQualificationDrift,
    armed: AtomicBool,
    calls_after_arm: AtomicUsize,
}

impl PostQualificationDriftArchive {
    fn new(binding: PorFinalizedReplayArchiveBindingV1, drift: PostQualificationDrift) -> Self {
        Self {
            inner: StartupPorReplayArchive::exact(binding),
            drift,
            armed: AtomicBool::new(false),
            calls_after_arm: AtomicUsize::new(0),
        }
    }

    fn arm(&self) {
        self.calls_after_arm.store(0, Ordering::Relaxed);
        self.armed.store(true, Ordering::Relaxed);
    }

    fn drifted_on_second_call(&self, operation: PostQualificationDrift) -> bool {
        matches!(
            (self.drift, operation),
            (
                PostQualificationDrift::Handle,
                PostQualificationDrift::Handle
            ) | (
                PostQualificationDrift::Readiness,
                PostQualificationDrift::Readiness
            )
        ) && self.armed.load(Ordering::Relaxed)
            && self.calls_after_arm.fetch_add(1, Ordering::Relaxed) != 0
    }
}

impl PorFinalizedReplayArchiveV1 for PostQualificationDriftArchive {
    fn runtime_handle(&self) -> &str {
        if self.drifted_on_second_call(PostQualificationDrift::Handle) {
            "test://substituted/por-replay-archive"
        } else {
            self.inner.runtime_handle()
        }
    }

    fn binding(
        &self,
    ) -> Result<PorFinalizedReplayArchiveBindingV1, PorFinalizedReplayArchiveExternalErrorV1> {
        self.inner.binding()
    }

    fn check_readiness(&self) -> Result<(), PorFinalizedReplayArchiveExternalErrorV1> {
        if self.drifted_on_second_call(PostQualificationDrift::Readiness) {
            Err(PorFinalizedReplayArchiveExternalErrorV1::Unavailable)
        } else {
            self.inner.check_readiness()
        }
    }

    fn current_head(
        &self,
    ) -> Result<Option<PorFinalizedReplayArchiveReceiptV1>, PorFinalizedReplayArchiveExternalErrorV1>
    {
        self.inner.current_head()
    }

    fn append(
        &self,
        record: &PorFinalizedReplayArchiveRecordV1,
        expected_previous_head: Option<[u8; 32]>,
    ) -> Result<PorFinalizedReplayArchiveReceiptV1, PorFinalizedReplayArchiveExternalErrorV1> {
        self.inner.append(record, expected_previous_head)
    }

    fn lookup(
        &self,
        challenge_id: [u8; 32],
        expected_checkpoint_head: PorFinalizedReplayArchiveReceiptV1,
        proof_bounds: PorFinalizedReplayArchiveProofBoundsV1,
    ) -> Result<PorFinalizedReplayArchiveLookupV1, PorFinalizedReplayArchiveExternalErrorV1> {
        self.inner
            .lookup(challenge_id, expected_checkpoint_head, proof_bounds)
    }
}

#[test]
fn node_archive_injection_is_exact_and_standard_challenge_path_uses_it() {
    let binding = startup_por_archive_binding(0xD1);
    let (config, _temp_dir) = storage_config_with_por_archive(binding);
    let archive = Arc::new(StartupPorReplayArchive::exact(binding));
    let handle = NodeHandle::try_new_with_runtime_deps(
        config,
        NodeRuntimeDeps::default().with_por_finalized_replay_archive(archive.clone()),
    )
    .expect("exact replay archive starts");

    handle
        .record_por_challenge(&por_sample_challenge())
        .expect("standard challenge path records fresh local state");
    assert_eq!(
        archive.lookup_calls.load(Ordering::Relaxed),
        0,
        "without a checkpointed archive head the node must not fabricate an absence lookup"
    );
    assert!(
        archive.binding_calls.load(Ordering::Relaxed) >= 4,
        "startup and route admission must each observe a stable binding twice"
    );
}

#[test]
fn node_archive_operation_rolls_back_on_post_handle_or_readiness_drift() {
    for (seed, drift) in [
        (0xD5, PostQualificationDrift::Handle),
        (0xD6, PostQualificationDrift::Readiness),
    ] {
        let binding = startup_por_archive_binding(seed);
        let (config, _temp_dir) = storage_config_with_por_archive(binding);
        let archive = Arc::new(PostQualificationDriftArchive::new(binding, drift));
        let node = NodeHandle::try_new_with_runtime_deps(
            config,
            NodeRuntimeDeps::default().with_por_finalized_replay_archive(archive.clone()),
        )
        .expect("exact provider starts before drift is armed");
        let before = node.por.checkpoint();
        archive.arm();
        assert!(
            node.record_por_challenge(&por_sample_challenge()).is_err(),
            "post-operation {drift:?} drift must fail closed"
        );
        assert_eq!(
            node.por.checkpoint(),
            before,
            "post-operation {drift:?} drift must roll local state back"
        );
    }
}

#[test]
fn node_archive_startup_rejects_nonempty_head_without_a_restored_local_head() {
    let (binding, current_head) = por_sample_replay_archive_head(0xD3);
    let (config, _temp_dir) = storage_config_with_por_archive(binding);
    let mut archive = StartupPorReplayArchive::exact(binding);
    archive.current_head = Some(current_head);
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            config,
            NodeRuntimeDeps::default().with_por_finalized_replay_archive(Arc::new(archive))
        ),
        Err(NodeInitError::PorReplayArchive { .. })
    ));
}

#[test]
fn node_archive_startup_reconciles_and_persists_an_exact_first_append_prefix() {
    let (binding, record, current_head) = por_sample_replay_archive_record_and_head(0xD4);
    let (config, _temp_dir) = storage_config_with_por_archive(binding);
    let initial_archive = Arc::new(StartupPorReplayArchive::exact(binding));
    let node = NodeHandle::try_new_with_runtime_deps(
        config.clone(),
        NodeRuntimeDeps::default().with_por_finalized_replay_archive(initial_archive),
    )
    .expect("start against an empty exact archive");
    let challenge = por_sample_challenge();
    let proof = por_sample_proof(&challenge);
    let verdict = por_sample_verdict(&challenge, proof.proof_digest());
    node.record_por_challenge(&challenge)
        .expect("checkpoint challenge");
    node.record_por_proof(&proof, &por_sample_provider_key())
        .expect("checkpoint proof");
    node.record_por_verdict(
        &verdict,
        &por_sample_auditor_keys(),
        1,
        &SuccessfulPorRepairHandoff,
    )
    .expect("checkpoint finalized terminal");
    let work = node
        .next_por_reputation_terminal_work()
        .expect("read retained terminal")
        .expect("one retained terminal");
    node.acknowledge_por_reputation_terminal(work.sequence, work.work_digest)
        .expect("checkpoint acknowledgement before external append");
    assert!(node.por.checkpoint().replay_archive_receipt().is_none());
    drop(node);

    let mut live_ahead = StartupPorReplayArchive::exact(binding);
    live_ahead.current_head = Some(current_head);
    live_ahead.lookup_result = Some(PorFinalizedReplayArchiveLookupV1::Found(Box::new(
        PorFinalizedReplayArchiveReadbackV1 {
            record,
            receipt: current_head,
            successor_receipts: Vec::new(),
        },
    )));
    let reopened = NodeHandle::try_new_with_runtime_deps(
        config.clone(),
        NodeRuntimeDeps::default().with_por_finalized_replay_archive(Arc::new(live_ahead)),
    )
    .expect("reconcile an exact acknowledged first-append crash window");
    let reconciled = reopened.por.checkpoint();
    assert!(reconciled.has_no_finalized_challenges());
    assert_eq!(reconciled.replay_archive_receipt(), Some(current_head));
    drop(reopened);

    let mut persisted = StartupPorReplayArchive::exact(binding);
    persisted.current_head = Some(current_head);
    let reopened_again = NodeHandle::try_new_with_runtime_deps(
        config,
        NodeRuntimeDeps::default().with_por_finalized_replay_archive(Arc::new(persisted)),
    )
    .expect("reopen from the reconciled local checkpoint without another lookup");
    assert_eq!(
        reopened_again.por.checkpoint().replay_archive_receipt(),
        Some(current_head)
    );
}

#[test]
fn node_archive_injection_rejects_missing_unrequested_substituted_and_stale_adapters() {
    let binding = startup_por_archive_binding(0xD2);
    let (missing_config, _missing_dir) = storage_config_with_por_archive(binding);
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(missing_config, NodeRuntimeDeps::default()),
        Err(NodeInitError::PorReplayArchive { .. })
    ));

    let (unrequested_config, _unrequested_dir) = storage_config_with_temp_dir();
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            unrequested_config,
            NodeRuntimeDeps::default().with_por_finalized_replay_archive(Arc::new(
                StartupPorReplayArchive::exact(binding),
            ))
        ),
        Err(NodeInitError::PorReplayArchive { .. })
    ));

    let (substituted_config, _substituted_dir) = storage_config_with_por_archive(binding);
    let mut substituted = StartupPorReplayArchive::exact(binding);
    substituted.handle = "hsm://sorafs/por-replay-archive/substituted";
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            substituted_config,
            NodeRuntimeDeps::default().with_por_finalized_replay_archive(Arc::new(substituted))
        ),
        Err(NodeInitError::PorReplayArchive { .. })
    ));

    let (stale_config, _stale_dir) = storage_config_with_por_archive(binding);
    let mut stale = StartupPorReplayArchive::exact(binding);
    stale.readiness_error = Some(PorFinalizedReplayArchiveExternalErrorV1::Rejected);
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            stale_config,
            NodeRuntimeDeps::default().with_por_finalized_replay_archive(Arc::new(stale))
        ),
        Err(NodeInitError::PorReplayArchive { .. })
    ));
}

fn xor(value: &str) -> XorQuantity {
    value.parse().expect("canonical XOR quantity")
}

fn capacity_declaration(
    provider_id: [u8; 32],
    pool_id: [u8; 32],
    committed_capacity_gib: u64,
    valid_from: u64,
    valid_until: u64,
) -> CapacityDeclarationV1 {
    CapacityDeclarationV1 {
        version: CAPACITY_DECLARATION_VERSION_V1,
        provider_id,
        stake: sorafs_manifest::provider_advert::StakePointer {
            pool_id,
            stake_amount: xor("1"),
        },
        committed_capacity_gib,
        chunker_commitments: vec![ChunkerCommitmentV1 {
            profile_id: "sorafs.sf1@1.0.0".into(),
            profile_aliases: None,
            committed_gib: committed_capacity_gib,
            capability_refs: Vec::new(),
        }],
        lane_commitments: vec![LaneCommitmentV1 {
            lane_id: "default".into(),
            max_gib: committed_capacity_gib,
        }],
        pricing: None,
        valid_from,
        valid_until,
        metadata: Vec::new(),
    }
}

fn capacity_declaration_record(
    declaration: &CapacityDeclarationV1,
    sequence: u64,
    metadata: Metadata,
) -> CapacityDeclarationRecord {
    CapacityDeclarationRecord::new(
        ProviderId::new(declaration.provider_id),
        to_bytes(declaration).expect("encode capacity declaration"),
        declaration.committed_capacity_gib,
        sequence,
        declaration.valid_from,
        declaration.valid_until,
        metadata,
    )
}

fn replication_order_fixture(
    provider_id: [u8; 32],
    order_id: [u8; 32],
    manifest_digest: [u8; 32],
    slice_gib: u64,
) -> ReplicationOrderV1 {
    ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id,
        manifest_cid: vec![0x55; 32],
        manifest_digest,
        chunking_profile: "sorafs.sf1@1.0.0".into(),
        target_replicas: 1,
        assignments: vec![ReplicationAssignmentV1 {
            provider_id,
            slice_gib,
            lane: Some("default".into()),
        }],
        issued_at: 10,
        deadline_at: 20,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs: 600,
            min_availability_percent_milli: 99_000,
            min_por_success_percent_milli: 99_000,
        },
        metadata: Vec::new(),
    }
}

fn manifest_builder_for_plan(payload: &[u8], plan: &CarBuildPlan) -> ManifestBuilder {
    let car_stats = CarWriter::new(plan, payload)
        .expect("prepare canonical fixture CAR")
        .write_to(std::io::sink())
        .expect("compute canonical fixture CAR");
    ManifestBuilder::new()
        .root_cid(
            car_stats
                .root_cids
                .first()
                .cloned()
                .expect("fixture CAR root"),
        )
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_from_profile(
            plan.chunk_profile,
            sorafs_manifest::BLAKE3_256_MULTIHASH_CODE,
        )
        .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(
            sorafs_car::compute_por_root(payload, plan).expect("derive canonical fixture PoR root"),
        )
        .content_length(plan.content_length)
        .car_digest(*car_stats.car_archive_digest.as_bytes())
        .car_size(car_stats.car_size)
}

fn canonical_temp_dir() -> (TempDir, std::path::PathBuf) {
    let temp_dir = tempfile::tempdir().expect("create test temp dir");
    let root = temp_dir
        .path()
        .canonicalize()
        .expect("canonical test temp dir");
    (temp_dir, root)
}

fn storage_config_with_temp_dir() -> (StorageConfig, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(root.join("storage"))
        .build();
    (cfg, temp_dir)
}

fn test_quarantine_key_provider_config()
-> iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
    test_quarantine_key_provider_config_for(TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION)
}

fn test_quarantine_key_provider_config_for(
    qualification: ModerationQuarantineKeyProviderQualificationV1,
) -> iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
    iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
        handle: TEST_QUARANTINE_KEY_PROVIDER_HANDLE.to_owned(),
        revision: qualification.revision(),
        policy_digest: qualification.policy_digest(),
    }
}

fn storage_config_with_temp_dir_and_quarantine_key_provider() -> (StorageConfig, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(root.join("storage"))
        .moderation_quarantine_key_provider(Some(test_quarantine_key_provider_config()))
        .build();
    (cfg, temp_dir)
}

#[derive(Debug)]
struct StartupProviderIngestCheckpointRuntime {
    handle: String,
    qualification: ProviderIngestCheckpointProviderQualificationV1,
    latest: Mutex<Option<ProviderIngestSealedCheckpointRecordV1>>,
}

impl StartupProviderIngestCheckpointRuntime {
    fn new(handle: &str, seed: u8) -> Self {
        Self {
            handle: handle.to_owned(),
            qualification: ProviderIngestCheckpointProviderQualificationV1::new(1, [seed; 32]),
            latest: Mutex::new(None),
        }
    }
}

impl ProviderIngestCheckpointRuntimeV1 for StartupProviderIngestCheckpointRuntime {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        ProviderIngestCheckpointProviderQualificationV1,
        ProviderIngestCheckpointExternalErrorV1,
    > {
        Ok(self.qualification)
    }

    fn load_latest(
        &self,
    ) -> Result<
        Option<ProviderIngestSealedCheckpointRecordV1>,
        ProviderIngestCheckpointExternalErrorV1,
    > {
        self.latest
            .lock()
            .map(|latest| latest.clone())
            .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)
    }

    fn compare_and_swap_latest(
        &self,
        expected_revision: Option<[u8; 32]>,
        next: &ProviderIngestSealedCheckpointRecordV1,
    ) -> Result<(), ProviderIngestCheckpointExternalErrorV1> {
        let mut latest = self
            .latest
            .lock()
            .map_err(|_| ProviderIngestCheckpointExternalErrorV1::Unavailable)?;
        if latest.as_ref().map(|record| record.revision) != expected_revision {
            return Err(ProviderIngestCheckpointExternalErrorV1::Rejected);
        }
        *latest = Some(next.clone());
        Ok(())
    }
}

fn provider_ingest_checkpoint_binding(
    handle: &str,
    seed: u8,
) -> ProviderIngestCheckpointProviderBindingV1 {
    ProviderIngestCheckpointProviderBindingV1 {
        handle: handle.to_owned(),
        revision: 1,
        policy_digest: [seed; 32],
    }
}

fn storage_config_with_provider_ingest_checkpoint(
    handle: &str,
    seed: u8,
) -> (StorageConfig, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    let config = StorageConfig::builder()
        .enabled(true)
        .provider_id(Some(ProviderId::new([seed; 32])))
        .provider_ingest_outbox_policy(Some(ProviderIngestOutboxPolicyV1::default()))
        .provider_ingest_checkpoint_provider(Some(provider_ingest_checkpoint_binding(handle, seed)))
        .data_dir(root.join("storage"))
        .build();
    (config, temp_dir)
}

struct FinalizedProviderIngestFixture {
    config: StorageConfig,
    provider_id: ProviderId,
    declaration: CapacityDeclarationRecord,
    order: ReplicationOrderRecord,
    finalized_pin: PinManifestFinalizedRecordV1,
    manifest: ManifestV1,
    plan: CarBuildPlan,
    payload: Vec<u8>,
    capacity_cursor: CapacityFinalizedCursorV1,
    ingest_cursor: ProviderIngestFinalizedCursorV1,
}

impl FinalizedProviderIngestFixture {
    fn installed_handle(&self) -> NodeHandle {
        let handle = NodeHandle::new(self.config.clone());
        install_finalized_provider_ingest_projection(&handle, self);
        handle
    }

    fn enqueue(&self, handle: &NodeHandle, expectation: &str) -> ProviderIngestEnqueueResultV1 {
        handle
            .enqueue_finalized_provider_ingest(&self.finalized_pin, *self.order.order_id.as_bytes())
            .expect(expectation)
    }
}

fn finalized_provider_ingest_fixture(seed: u8) -> (FinalizedProviderIngestFixture, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    let provider_id = ProviderId::new([seed; 32]);
    let config = StorageConfig::builder()
        .enabled(true)
        .provider_id(Some(provider_id))
        .provider_ingest_outbox_policy(Some(ProviderIngestOutboxPolicyV1::default()))
        .data_dir(root.join("storage"))
        .build();
    let authority_key = KeyPair::try_from_seed(vec![seed.wrapping_add(1); 32], Algorithm::Ed25519)
        .expect("provider-ingest fixture authority key");
    let authority = AccountId::new(authority_key.public_key().clone());

    let declaration_body = capacity_declaration(
        *provider_id.as_bytes(),
        [seed.wrapping_add(2); 32],
        8,
        1,
        100,
    );
    let declaration = capacity_declaration_record(&declaration_body, 1, Metadata::default());

    let payload = format!("finalized-provider-ingest-{seed}").into_bytes();
    let plan = CarBuildPlan::single_file(&payload).expect("provider-ingest CAR plan");
    let manifest = manifest_builder_for_plan(&payload, &plan)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("provider-ingest manifest");
    let root_cid = manifest.root_cid.clone();
    let manifest_digest: [u8; 32] = manifest.digest().expect("manifest digest").into();
    let manifest_root_cid =
        ManifestRootCid::try_from_slice(&manifest.root_cid).expect("canonical manifest CID");
    let chunker = ChunkerProfileHandle {
        profile_id: manifest.chunking.profile_id.0,
        namespace: manifest.chunking.namespace.clone(),
        name: manifest.chunking.name.clone(),
        semver: manifest.chunking.semver.clone(),
        multihash_code: manifest.chunking.multihash_code,
    };
    let order_id = [seed.wrapping_add(4); 32];
    let mut order_body =
        replication_order_fixture(*provider_id.as_bytes(), order_id, manifest_digest, 1);
    order_body.manifest_cid = root_cid;
    order_body.chunking_profile = chunker.to_handle();
    order_body.issued_at = 2;
    order_body.deadline_at = 50;
    order_body.sla.ingest_deadline_secs = 30;
    let order = ReplicationOrderRecord {
        order_id: ReplicationOrderId::new(order_id),
        manifest_digest: ManifestDigest::new(manifest_digest),
        manifest_root_cid,
        issued_by: authority.clone(),
        issued_epoch: order_body.issued_at,
        deadline_epoch: order_body.deadline_at,
        canonical_order: to_bytes(&order_body).expect("encode replication order"),
        assignment_revision: 1,
        provider_completions: Vec::new(),
        status: ReplicationOrderStatus::Pending,
    };
    let mut pin = PinManifestRecord::new(
        ManifestDigest::new(manifest_digest),
        manifest_root_cid,
        chunker,
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        manifest.content_length,
        RegistryPinPolicy {
            min_replicas: manifest.pin_policy.min_replicas,
            storage_class: StorageClass::Hot,
            retention_epoch: manifest.pin_policy.retention_epoch,
        },
        authority,
        2,
        None,
        None,
        Metadata::default(),
    );
    pin.approve(3, Some([seed.wrapping_add(5); 32]));
    let capacity_cursor = CapacityFinalizedCursorV1 {
        height: 9,
        block_hash: [seed.wrapping_add(6); 32],
    };
    let ingest_cursor = ProviderIngestFinalizedCursorV1 {
        height: capacity_cursor.height,
        block_hash: capacity_cursor.block_hash,
    };
    let finalized_pin = PinManifestFinalizedRecordV1 {
        finalized_cursor: PinManifestFinalizedCursorV1 {
            height: capacity_cursor.height,
            block_hash: capacity_cursor.block_hash,
        },
        manifest: pin,
    };
    (
        FinalizedProviderIngestFixture {
            config,
            provider_id,
            declaration,
            order,
            finalized_pin,
            manifest,
            plan,
            payload,
            capacity_cursor,
            ingest_cursor,
        },
        temp_dir,
    )
}

#[test]
fn provider_ingest_outbox_is_not_opened_when_runtime_policy_is_absent() {
    let (config, _temp_dir) = storage_config_with_temp_dir();
    assert!(config.provider_ingest_outbox_policy().is_none());
    let handle = NodeHandle::try_new(config).expect("open storage without provider ingest");
    assert!(matches!(
        handle.finalized_provider_ingest_status_page(None, 1),
        Err(FinalizedProviderIngestError::Disabled)
    ));
}

#[test]
fn provider_ingest_startup_requires_exact_sealed_checkpoint_injection() {
    const HANDLE: &str = "sealed.sorafs.provider-ingest.startup";
    let (config, _temp_dir) = storage_config_with_provider_ingest_checkpoint(HANDLE, 0x61);
    assert!(matches!(
        NodeHandle::try_new(config.clone()),
        Err(NodeInitError::ProviderIngestOutbox { .. })
    ));

    let substituted = Arc::new(StartupProviderIngestCheckpointRuntime::new(
        "sealed.sorafs.provider-ingest.substituted",
        0x61,
    ));
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            config,
            NodeRuntimeDeps::default().with_provider_ingest_checkpoint_runtime(substituted),
        ),
        Err(NodeInitError::ProviderIngestOutbox { .. })
    ));
}

#[test]
fn provider_ingest_startup_rejects_unexpected_and_test_marked_checkpoint_providers() {
    const HANDLE: &str = "sealed.sorafs.provider-ingest.unexpected";
    let (config, _temp_dir) = storage_config_with_temp_dir();
    let unexpected = Arc::new(StartupProviderIngestCheckpointRuntime::new(HANDLE, 0x62));
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            config,
            NodeRuntimeDeps::default().with_provider_ingest_checkpoint_runtime(unexpected),
        ),
        Err(NodeInitError::ProviderIngestOutbox { .. })
    ));

    let (test_marked_config, _test_marked_temp_dir) =
        storage_config_with_provider_ingest_checkpoint("sealed.sorafs.provider-ingest.test", 0x63);
    let test_marked = Arc::new(StartupProviderIngestCheckpointRuntime::new(
        "sealed.sorafs.provider-ingest.test",
        0x63,
    ));
    assert!(matches!(
        NodeHandle::try_new_with_runtime_deps(
            test_marked_config,
            NodeRuntimeDeps::default().with_provider_ingest_checkpoint_runtime(test_marked),
        ),
        Err(NodeInitError::ProviderIngestOutbox { .. })
    ));
}

fn install_finalized_provider_ingest_projection(
    handle: &NodeHandle,
    fixture: &FinalizedProviderIngestFixture,
) {
    let outcome = handle
        .reconcile_finalized_capacity(
            fixture.capacity_cursor,
            CapacityReconcileModeV1::FullRebuild,
            fixture.provider_id,
            Some(&fixture.declaration),
            std::slice::from_ref(&fixture.order),
        )
        .expect("install finalized provider-ingest projection");
    assert_eq!(outcome.pending_order_count, 1);
}

#[test]
fn finalized_provider_ingest_local_storage_awaits_signing_and_survives_restart() {
    let (fixture, _temp_dir) = finalized_provider_ingest_fixture(0x71);
    let handle = fixture.installed_handle();

    let inserted = fixture.enqueue(&handle, "enqueue finalized provider ingest");
    assert!(matches!(
        inserted,
        ProviderIngestEnqueueResultV1::Inserted { .. }
    ));
    let replay = fixture.enqueue(&handle, "replay finalized provider ingest admission");
    assert!(matches!(
        replay,
        ProviderIngestEnqueueResultV1::ExistingActive { .. }
    ));
    assert_eq!(replay.job_id(), inserted.job_id());

    let claim = handle
        .claim_finalized_provider_ingest_source(
            inserted.job_id(),
            ProviderIngestClaimOwnerV1::new([0x72; 32]).expect("source owner"),
            1_000,
            fixture.ingest_cursor,
        )
        .expect("claim finalized provider ingest");
    let mut reader = fixture.payload.as_slice();
    let manifest_id = handle
        .ingest_finalized_provider_payload(
            &claim,
            &fixture.manifest,
            &fixture.plan,
            &mut reader,
            1_001,
            fixture.ingest_cursor,
        )
        .expect("store finalized provider payload");
    assert_eq!(
        manifest_id,
        hex::encode(
            fixture
                .manifest
                .digest()
                .expect("manifest digest")
                .as_bytes()
        )
    );

    let completion_epoch = 4;
    let completion_signer_policy = ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0xA1; 32],
        revision: 1,
        predecessor_digest: None,
        policy_digest: [0xA2; 32],
    };
    let completion_authority = ProviderIngestCompletionAuthorityV1::new(
        fixture.order.issued_by.clone(),
        completion_signer_policy,
    );
    let mut completion_builder = TransactionBuilder::new(
        ChainId::from("provider-ingest-node-test"),
        fixture.order.issued_by.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(CompleteReplicationOrder {
        order_id: fixture.order.order_id,
        provider_id: fixture.provider_id,
        completion_epoch,
        expected_authority: completion_authority,
        expected_assignment_revision: fixture.order.assignment_revision,
        finalized_anchor: ProviderIngestFinalizedAnchorV1 {
            height: fixture.ingest_cursor.height,
            block_hash: fixture.ingest_cursor.block_hash,
        },
    })]);
    completion_builder.set_creation_time(Duration::from_secs(1));
    completion_builder.set_ttl(Duration::from_secs(30));
    let completion_payload = completion_builder
        .into_payload()
        .expect("exact provider completion payload");
    let outbox = handle
        .provider_ingest_outbox
        .as_ref()
        .expect("provider ingest outbox");
    outbox
        .observe_finalized_snapshot(fixture.ingest_cursor, 1_000)
        .expect("observe finalized provider-ingest snapshot");
    let signing_claim = outbox
        .claim_completion_signing(
            inserted.job_id(),
            ProviderIngestCompletionSigningContextV1 {
                baseline_finalized_cursor: fixture.ingest_cursor,
                chain_id: completion_payload.chain.clone(),
                provider_owner: completion_payload.authority.clone(),
                signer_policy: completion_signer_policy,
                assignment_revision: fixture.order.assignment_revision,
                completion_epoch,
                expected_payload: completion_payload,
            },
            1_002,
        )
        .expect("claim exact completion signing");
    assert_eq!(signing_claim.job_id(), inserted.job_id());
    assert_eq!(signing_claim.generation(), 1);
    let signing_status = outbox
        .status(inserted.job_id())
        .expect("signing provider ingest status");
    assert!(matches!(
        &signing_status.state,
        ProviderIngestDeliveryStateV1::LocalStored {
            completion: ProviderIngestCompletionStateV1::Signing {
                completion_epoch: 4,
                ..
            },
            ..
        }
    ));
    assert!(!matches!(
        &signing_status.state,
        ProviderIngestDeliveryStateV1::FinalizedCompleted { .. }
    ));
    let signing_retry = outbox
        .release_completion_signing(&signing_claim, 1_003, fixture.ingest_cursor)
        .expect("release exact signing claim");
    let next_signing_attempt_at_ms = match signing_retry {
        ProviderIngestRetryOutcomeV1::RetryScheduled {
            attempts: 1,
            next_attempt_at_ms,
        } => next_attempt_at_ms,
        other => panic!("unexpected signing retry outcome: {other:?}"),
    };

    let page = handle
        .finalized_provider_ingest_status_page(None, 1)
        .expect("provider ingest status page");
    assert_eq!(page.rows.len(), 1);
    assert!(page.next_after_job_id.is_none());
    assert_eq!(page.rows[0].job_id, inserted.job_id());
    assert!(matches!(
        &page.rows[0].state,
        ProviderIngestDeliveryStateV1::LocalStored {
            manifest_id: stored_manifest_id,
            completion: ProviderIngestCompletionStateV1::Ready {
                attempts: 1,
                next_attempt_at_ms,
                last_failure_class: Some(
                    ProviderIngestFailureClassV1::SignerUnavailable
                ),
            },
        } if stored_manifest_id == &manifest_id
            && *next_attempt_at_ms == next_signing_attempt_at_ms
    ));
    assert!(
        !matches!(
            &page.rows[0].state,
            ProviderIngestDeliveryStateV1::FinalizedCompleted { .. }
        ),
        "LocalStored must never imply finalized ledger completion"
    );

    drop(handle);
    let restored = NodeHandle::new(fixture.config);
    let restored_page = restored
        .finalized_provider_ingest_status_page(None, 1)
        .expect("restored provider ingest status page");
    assert_eq!(restored_page, page);
}

#[test]
fn finalized_provider_ingest_source_mismatch_is_retryable_and_payload_free() {
    let (fixture, _temp_dir) = finalized_provider_ingest_fixture(0x81);
    let handle = fixture.installed_handle();
    let inserted = fixture.enqueue(&handle, "enqueue finalized provider ingest");
    let claim = handle
        .claim_finalized_provider_ingest_source(
            inserted.job_id(),
            ProviderIngestClaimOwnerV1::new([0x82; 32]).expect("source owner"),
            2_000,
            fixture.ingest_cursor,
        )
        .expect("claim finalized provider ingest");
    let mut substituted_manifest = fixture.manifest.clone();
    substituted_manifest.content_length = substituted_manifest.content_length.saturating_add(1);
    let mut reader = fixture.payload.as_slice();
    let error = handle
        .ingest_finalized_provider_payload(
            &claim,
            &substituted_manifest,
            &fixture.plan,
            &mut reader,
            2_001,
            fixture.ingest_cursor,
        )
        .expect_err("substituted manifest must be rejected");
    assert!(matches!(
        error,
        FinalizedProviderIngestError::BindingMismatch(
            "manifest bytes disagree with finalized authorization"
        )
    ));
    assert!(handle.storage().expect("storage").manifests().is_empty());

    let page = handle
        .finalized_provider_ingest_status_page(None, 1)
        .expect("provider ingest status page");
    assert_eq!(page.rows.len(), 1);
    assert!(matches!(
        &page.rows[0].state,
        ProviderIngestDeliveryStateV1::RetryScheduled {
            attempts: 1,
            next_attempt_at_ms,
            failure_class: ProviderIngestFailureClassV1::SourceRejected,
        } if *next_attempt_at_ms > 2_001
    ));
    let checkpoint = std::fs::read(
        fixture
            .config
            .data_dir()
            .join(PROVIDER_INGEST_OUTBOX_FILE_V1),
    )
    .expect("read provider ingest checkpoint");
    assert!(
        !checkpoint
            .windows(fixture.payload.len())
            .any(|window| window == fixture.payload),
        "provider-ingest checkpoint must remain payload-free"
    );
}

#[test]
fn finalized_provider_ingest_uses_typed_cancellation_evidence() {
    let (fixture, _temp_dir) = finalized_provider_ingest_fixture(0x91);
    let handle = fixture.installed_handle();
    let inserted = fixture.enqueue(&handle, "enqueue finalized provider ingest");
    let cancellation_cursor = ProviderIngestFinalizedCursorV1 {
        height: fixture.ingest_cursor.height + 1,
        block_hash: [0x92; 32],
    };
    let outbox = handle
        .provider_ingest_outbox
        .as_ref()
        .expect("provider ingest outbox");
    outbox
        .observe_finalized_snapshot(cancellation_cursor, 2_000)
        .expect("observe finalized cancellation snapshot");
    outbox
        .cancel(
            inserted.job_id(),
            ProviderIngestFinalizedCancellationV1 {
                finalized_cursor: cancellation_cursor,
                provider_id: *fixture.provider_id.as_bytes(),
                order_id: *fixture.order.order_id.as_bytes(),
                manifest_digest: fixture.manifest.digest().expect("manifest digest").into(),
                reason: ProviderIngestCancellationReasonV1::OrderExpired,
            },
        )
        .expect("apply typed finalized cancellation");
    let status = handle
        .finalized_provider_ingest_status_page(None, 1)
        .expect("cancelled provider ingest status");
    assert!(matches!(
        &status.rows[0].state,
        ProviderIngestDeliveryStateV1::Cancelled {
            reason: ProviderIngestCancellationReasonV1::OrderExpired,
            observed_finalized_cursor,
        } if *observed_finalized_cursor == cancellation_cursor
    ));
}

#[test]
fn orderbook_forwarder_survives_restart_when_worker_and_provider_are_disabled() {
    use iroha_data_model::{
        ChainId,
        isi::sorafs::MatchSorafsOrderbook,
        sorafs::orderbook::{
            ORDERBOOK_ADMISSION_POLICY_VERSION_V1, OrderbookAdmissionPolicyRecord,
            OrderbookAdmissionPolicyV1, OrderbookFinalizedCursorV1,
        },
    };

    let temp_dir = tempfile::tempdir().expect("create orderbook forwarder temp dir");
    let data_dir = temp_dir.path().join("validator-state");
    let config = StorageConfig::builder()
        .enabled(false)
        .data_dir(data_dir.clone())
        .build();
    assert!(!config.orderbook_worker_policy().enabled());

    let matcher = KeyPair::try_from_seed(vec![0x61; 32], Algorithm::Ed25519).expect("matcher key");
    let settlement =
        KeyPair::try_from_seed(vec![0x62; 32], Algorithm::Ed25519).expect("settlement key");
    let matcher_authority = AccountId::new(matcher.public_key().clone());
    let policy = OrderbookAdmissionPolicyV1 {
        version: ORDERBOOK_ADMISSION_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        market_id: [0x63; 32],
        matcher_authority: matcher_authority.clone(),
        settlement_authority: AccountId::new(settlement.public_key().clone()),
        paused: false,
        min_order_gib: 1,
        max_order_gib: 1_024,
        price_tick_micro_xor: 1,
        max_maker_fee_bps: 100,
        max_taker_fee_bps: 100,
        max_order_lifetime_secs: 86_400,
        max_receipt_age_secs: 3_600,
        max_clock_skew_secs: 30,
        max_receipt_bytes: 1 << 30,
        max_receipts_per_channel: 128,
    };
    let policy_digest = policy.digest().expect("digest orderbook policy");
    let context = OrderbookTransactionContextV1 {
        chain_id: ChainId::from("orderbook-forwarder-restart-test"),
        policy_record: OrderbookAdmissionPolicyRecord {
            policy,
            policy_digest,
            activated_at_unix: 1,
            activated_by: matcher_authority,
        },
        book_revision: 7,
        finalized_cursor: OrderbookFinalizedCursorV1 {
            height: 11,
            block_hash: [0x64; 32],
        },
    };
    let operation = OrderbookOperationV1::Match(MatchSorafsOrderbook::new(
        policy_digest,
        context.book_revision,
        8,
    ));

    let operation_id = {
        let node = NodeHandle::try_new(config.clone()).expect("start validator-only node");
        assert!(node.storage.is_none());
        let operation_id = node
            .enqueue_orderbook_transaction(operation, &context)
            .expect("persist orderbook operation")
            .operation_id();
        assert_eq!(
            node.pending_orderbook_transactions(1)
                .expect("read pending operation")[0]
                .operation_id,
            operation_id
        );
        let claimed = node
            .claim_orderbook_transaction_for_signing(operation_id)
            .expect("persist signer-only claim before restart");
        assert_eq!(claimed.operation_id, operation_id);
        let signing = node
            .pending_orderbook_transactions(1)
            .expect("read signing handoff");
        assert_eq!(
            signing[0].state,
            crate::orderbook_transaction_forwarder::OrderbookTransactionDeliveryStateV1::Signing
        );
        operation_id
    };

    assert!(
        data_dir
            .join("orderbook-transaction-forwarder")
            .join(
                crate::orderbook_transaction_forwarder::ORDERBOOK_TRANSACTION_FORWARDER_CHECKPOINT_FILE_NAME_V1,
            )
            .is_file()
    );
    let recovered = NodeHandle::try_new(config).expect("restart validator-only node");
    assert!(recovered.storage.is_none());
    let pending = recovered
        .pending_orderbook_transactions(1)
        .expect("recover pending orderbook operation");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].operation_id, operation_id);
    assert_eq!(pending[0].expected_book_revision, Some(7));
    assert_eq!(
        pending[0].state,
        crate::orderbook_transaction_forwarder::OrderbookTransactionDeliveryStateV1::Ready,
        "restart must recover an interrupted signer-only claim for handoff"
    );
    assert_eq!(
        pending[0].attempts, 1,
        "restart recovery must not refund the consumed signing attempt"
    );
}

#[test]
fn reserve_forwarder_survives_restart_when_worker_and_provider_are_disabled() {
    use iroha_data_model::{
        ChainId,
        asset::AssetDefinitionId,
        domain::DomainId,
        isi::sorafs::RegisterSorafsReserveAccount,
        sorafs::reserve::{
            RESERVE_AUTHORITY_POLICY_VERSION_V1, ReserveAuthorityPolicyRecordV1,
            ReserveAuthorityPolicyV1, ReserveFinalizedCursorV1, ReserveProviderTermsV1,
        },
    };

    let temp_dir = tempfile::tempdir().expect("create reserve forwarder temp dir");
    let data_dir = temp_dir.path().join("validator-state");
    let config = StorageConfig::builder()
        .enabled(false)
        .data_dir(data_dir.clone())
        .build();
    assert!(!config.reserve_worker_policy().enabled());

    let operations =
        KeyPair::try_from_seed(vec![0x71; 32], Algorithm::Ed25519).expect("operations key");
    let decision =
        KeyPair::try_from_seed(vec![0x72; 32], Algorithm::Ed25519).expect("decision key");
    let provider =
        KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Ed25519).expect("provider key");
    let operations_authority = AccountId::new(operations.public_key().clone());
    let provider_authority = AccountId::new(provider.public_key().clone());
    let policy = ReserveAuthorityPolicyV1 {
        version: RESERVE_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        economics: ReservePolicyV1::default(),
        asset_definition: AssetDefinitionId::new(
            DomainId::try_new("reserve", "universal").expect("reserve domain"),
            "xor".parse().expect("reserve asset name"),
        ),
        custody_account: AccountId::new(
            KeyPair::try_from_seed(vec![0x74; 32], Algorithm::Ed25519)
                .expect("custody key")
                .public_key()
                .clone(),
        ),
        treasury_account: AccountId::new(
            KeyPair::try_from_seed(vec![0x75; 32], Algorithm::Ed25519)
                .expect("treasury key")
                .public_key()
                .clone(),
        ),
        operations_authority: operations_authority.clone(),
        decision_authority: AccountId::new(decision.public_key().clone()),
        grace_period_days: 7,
        default_after_days: 30,
        max_provider_debt: XorQuantity::try_from_micro(1_000_000_000)
            .expect("valid reserve debt cap"),
        max_pending_movements_per_provider: 8,
        max_open_appeals_per_provider: 4,
    };
    let policy_digest = policy.digest().expect("digest reserve policy");
    let context = ReserveTransactionContextV1 {
        chain_id: ChainId::from("reserve-forwarder-restart-test"),
        policy_record: ReserveAuthorityPolicyRecordV1 {
            policy,
            policy_digest,
            activated_by: operations_authority,
            activated_at_unix: 1,
        },
        projection:
            crate::reserve_transaction_forwarder::ReserveTransactionProjectionV1::Registration {
                provider_owner: provider_authority.clone(),
            },
        finalized_cursor: ReserveFinalizedCursorV1 {
            height: 11,
            block_hash: [0x76; 32],
        },
    };
    let operation = ReserveOperationV1::RegisterProvider(RegisterSorafsReserveAccount::new(
        ReserveProviderTermsV1 {
            provider_id: ProviderId::new([0x77; 32]),
            provider_account: provider_authority,
            tier: ReserveTier::TierA,
            storage_class: StorageClass::Hot,
            duration: ReserveDuration::Monthly,
            capacity_gib: 64,
        },
        policy_digest,
    ));

    let operation_id = {
        let node = NodeHandle::try_new(config.clone()).expect("start validator-only node");
        assert!(node.storage.is_none());
        let operation_id = node
            .enqueue_reserve_transaction(operation, &context)
            .expect("persist reserve operation")
            .operation_id();
        assert_eq!(
            node.pending_reserve_transactions(1)
                .expect("read pending operation")[0]
                .operation_id,
            operation_id
        );
        let claimed = node
            .claim_reserve_transaction_for_signing(operation_id)
            .expect("persist signer-only claim before restart");
        assert_eq!(claimed.operation_id, operation_id);
        let signing = node
            .pending_reserve_transactions(1)
            .expect("read signing handoff");
        assert_eq!(
            signing[0].state,
            crate::reserve_transaction_forwarder::ReserveTransactionDeliveryStateV1::Signing
        );
        operation_id
    };

    assert!(
        data_dir
            .join("reserve-transaction-forwarder")
            .join(
                crate::reserve_transaction_forwarder::RESERVE_TRANSACTION_FORWARDER_CHECKPOINT_FILE_NAME_V1,
            )
            .is_file()
    );
    let recovered = NodeHandle::try_new(config).expect("restart validator-only node");
    assert!(recovered.storage.is_none());
    let pending = recovered
        .pending_reserve_transactions(1)
        .expect("recover pending reserve operation");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].operation_id, operation_id);
    assert_eq!(
        pending[0].state,
        crate::reserve_transaction_forwarder::ReserveTransactionDeliveryStateV1::Ready,
        "restart must recover an interrupted signer-only claim for handoff"
    );
    assert_eq!(
        pending[0].attempts, 1,
        "restart recovery must not refund the consumed signing attempt"
    );
}

#[test]
fn node_startup_rejects_unsafe_programmatic_reserve_worker_policy() {
    let temp_dir = tempfile::tempdir().expect("create invalid reserve policy temp dir");
    let mut actual = iroha_config::parameters::actual::SorafsStorage::default();
    actual.enabled = false;
    actual.data_dir = temp_dir.path().join("validator-state");
    actual.reserve_worker.scan_batch_limit = 0;

    let error = NodeHandle::try_new(StorageConfig::from(actual))
        .expect_err("unsafe programmatic reserve worker policy must fail closed");
    assert!(matches!(error, NodeInitError::ReserveWorkerConfig { .. }));
}

const TEST_QUARANTINE_KEY_PROVIDER_HANDLE: &str = "kms://moderation/quarantine/primary";
const TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION: ModerationQuarantineKeyProviderQualificationV1 =
    ModerationQuarantineKeyProviderQualificationV1::new(1, [0x51; 32]);
const TEST_ROTATED_QUARANTINE_KEY_PROVIDER_QUALIFICATION:
    ModerationQuarantineKeyProviderQualificationV1 =
    ModerationQuarantineKeyProviderQualificationV1::new(2, [0x52; 32]);

#[derive(Debug)]
struct TestQuarantineKeyWrapper {
    qualification: ModerationQuarantineKeyProviderQualificationV1,
    active_key_id: String,
    keys: BTreeMap<String, [u8; 32]>,
}

impl TestQuarantineKeyWrapper {
    fn single(key_id: &str, seed: u8) -> Self {
        Self::single_with_qualification(key_id, seed, TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION)
    }

    fn single_with_qualification(
        key_id: &str,
        seed: u8,
        qualification: ModerationQuarantineKeyProviderQualificationV1,
    ) -> Self {
        Self {
            qualification,
            active_key_id: key_id.to_owned(),
            keys: BTreeMap::from([(key_id.to_owned(), [seed; 32])]),
        }
    }

    fn rotated(old_key_id: &str, old_seed: u8, new_key_id: &str, new_seed: u8) -> Self {
        Self {
            qualification: TEST_ROTATED_QUARANTINE_KEY_PROVIDER_QUALIFICATION,
            active_key_id: new_key_id.to_owned(),
            keys: BTreeMap::from([
                (old_key_id.to_owned(), [old_seed; 32]),
                (new_key_id.to_owned(), [new_seed; 32]),
            ]),
        }
    }

    fn wrapping_key(
        &self,
        key_id: &str,
    ) -> Result<[u8; 32], ModerationQuarantineKeyOperationErrorV1> {
        self.keys
            .get(key_id)
            .copied()
            .ok_or(ModerationQuarantineKeyOperationErrorV1::StaleOrRevoked)
    }

    fn nonce(key_id: &str, context_digest: [u8; 32], key: [u8; 32]) -> [u8; 12] {
        let mut hasher = blake3::Hasher::new_keyed(&key);
        hasher.update(b"sorafs.node.test-quarantine-wrapper.nonce.v1");
        hasher.update(key_id.as_bytes());
        hasher.update(&context_digest);
        let mut nonce = [0_u8; 12];
        nonce.copy_from_slice(&hasher.finalize().as_bytes()[..12]);
        nonce
    }
}

impl ModerationQuarantineKeyWrapper for TestQuarantineKeyWrapper {
    fn provider_handle(&self) -> &str {
        TEST_QUARANTINE_KEY_PROVIDER_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        ModerationQuarantineKeyProviderQualificationV1,
        ModerationQuarantineKeyProviderReadinessErrorV1,
    > {
        Ok(self.qualification)
    }

    fn active_key_id(&self) -> &str {
        &self.active_key_id
    }

    fn wrap_dek(
        &self,
        context_digest: [u8; 32],
        dek: &[u8; 32],
    ) -> Result<Vec<u8>, ModerationQuarantineKeyOperationErrorV1> {
        use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};

        let key = self.wrapping_key(&self.active_key_id)?;
        let nonce = Self::nonce(&self.active_key_id, context_digest, key);
        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .encrypt(nonce.as_slice(), context_digest.as_slice(), dek.as_slice())
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })
    }

    fn unwrap_dek(
        &self,
        key_id: &str,
        context_digest: [u8; 32],
        wrapped_dek: &[u8],
    ) -> Result<[u8; 32], ModerationQuarantineKeyOperationErrorV1> {
        use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};

        let key = self.wrapping_key(key_id)?;
        let nonce = Self::nonce(key_id, context_digest, key);
        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .decrypt(nonce.as_slice(), context_digest.as_slice(), wrapped_dek)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .try_into()
            .map_err(|_| ModerationQuarantineKeyOperationErrorV1::Rejected)
    }
}

fn test_quarantine_key_wrapper() -> Arc<dyn ModerationQuarantineKeyWrapper> {
    Arc::new(TestQuarantineKeyWrapper::single(
        "kms:test/quarantine-v1",
        0xA5,
    ))
}

fn node_with_test_quarantine_key_wrapper(config: StorageConfig) -> NodeHandle {
    NodeHandle::try_new_with_quarantine_key_wrapper(config, test_quarantine_key_wrapper())
        .expect("initialise node with test-only quarantine key wrapper")
}

#[test]
fn node_startup_rejects_quarantine_key_wrapper_without_configured_binding() {
    let temp_dir = tempfile::tempdir().expect("create unbound-wrapper temp dir");
    let config = StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_dir.path().join("storage"))
        .build();
    let error =
        NodeHandle::try_new_with_quarantine_key_wrapper(config, test_quarantine_key_wrapper())
            .expect_err("runtime quarantine-key wrapper must have an exact configured binding");
    assert!(matches!(
        error,
        NodeInitError::ModerationQuarantineKeyWrapperInvalid { .. }
    ));
}

#[derive(Debug, Clone, Copy)]
enum TestPrivacyCyclePrfMode {
    Bound,
    Failure(PrivacyCyclePrfProviderErrorV1),
}

const TEST_PRIVACY_CYCLE_PRF_PROVIDER_HANDLE: &str = "threshold-prf:transparency:primary";
const TEST_PRIVACY_RELEASE_ANCHOR_HANDLE: &str = "governance-dag:transparency:primary";
const TEST_TRANSPARENCY_LEADER_LEASE_HANDLE: &str = "sealed-cas:transparency:leader-primary";
const TEST_FENCED_TRANSPARENCY_PROVIDER_HANDLE: &str =
    "governance-cas:transparency:privacy-primary";

fn test_privacy_cycle_prf_provider_binding() -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(
        TEST_PRIVACY_CYCLE_PRF_PROVIDER_HANDLE,
        1,
        [0xC7; 32],
    )
    .expect("valid test threshold-PRF provider binding")
}

fn test_privacy_release_anchor_binding() -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(TEST_PRIVACY_RELEASE_ANCHOR_HANDLE, 1, [0xD7; 32])
        .expect("valid test release-anchor provider binding")
}

fn test_transparency_leader_lease_binding() -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(
        TEST_TRANSPARENCY_LEADER_LEASE_HANDLE,
        1,
        [0xE7; 32],
    )
    .expect("valid test transparency leader-lease binding")
}

fn test_fenced_transparency_provider_binding() -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(
        TEST_FENCED_TRANSPARENCY_PROVIDER_HANDLE,
        1,
        [0xF7; 32],
    )
    .expect("valid test fused transparency provider binding")
}

fn with_test_signed_governance_config(
    builder: config::StorageConfigBuilder,
    root: &Path,
) -> config::StorageConfigBuilder {
    let signer = TestGovernanceDagSigner::new();
    with_test_governance_signer_binding(
        builder.governance_dir(Some(root.join("governance"))),
        &signer,
        signer.handle(),
        TestGovernanceDagSigner::expected_qualification(),
    )
}

fn with_test_governance_signer_binding(
    builder: config::StorageConfigBuilder,
    signer: &TestGovernanceDagSigner,
    configured_handle: &str,
    qualification: GovernanceDagRuntimeProviderQualificationV1,
) -> config::StorageConfigBuilder {
    builder
        .governance_dag_publisher_peer_id(Some(
            String::from_utf8(signer.publisher_peer_id().to_vec())
                .expect("test Governance peer id is UTF-8"),
        ))
        .governance_dag_signer_handle(Some(configured_handle.to_owned()))
        .governance_dag_signer_qualification(Some(qualification))
        .governance_dag_checkpoint_store_handle(Some(
            TestGovernanceDagCheckpointStore::HANDLE.to_owned(),
        ))
        .governance_dag_checkpoint_store_qualification(Some(
            TestGovernanceDagCheckpointStore::expected_qualification(),
        ))
        .governance_dag_publisher_public_key_hex(Some(hex::encode(signer.public_key())))
}

fn test_governance_runtime_deps(signer: Arc<TestGovernanceDagSigner>) -> NodeRuntimeDeps {
    test_governance_runtime_deps_with_store(
        signer,
        Arc::new(TestGovernanceDagCheckpointStore::default()),
    )
}

fn test_governance_runtime_deps_with_store(
    signer: Arc<TestGovernanceDagSigner>,
    store: Arc<TestGovernanceDagCheckpointStore>,
) -> NodeRuntimeDeps {
    NodeRuntimeDeps::default()
        .with_governance_dag_signer(signer)
        .with_governance_dag_checkpoint_store(store)
}

struct TestPrivacyCyclePrfProvider {
    mode: TestPrivacyCyclePrfMode,
    handle: &'static str,
    revision: u64,
    policy_digest: [u8; 32],
    qualification_error: bool,
    requests: Mutex<Vec<PrivacyCyclePrfRequestV1>>,
}

impl std::fmt::Debug for TestPrivacyCyclePrfProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TEST-PRF-VENDOR-DIAGNOSTIC-MUST-NOT-LEAK")
    }
}

impl TestPrivacyCyclePrfProvider {
    fn bound() -> Self {
        Self {
            mode: TestPrivacyCyclePrfMode::Bound,
            handle: TEST_PRIVACY_CYCLE_PRF_PROVIDER_HANDLE,
            revision: 1,
            policy_digest: [0xC7; 32],
            qualification_error: false,
            requests: Mutex::new(Vec::new()),
        }
    }

    fn failing(error: PrivacyCyclePrfProviderErrorV1) -> Self {
        Self {
            mode: TestPrivacyCyclePrfMode::Failure(error),
            ..Self::bound()
        }
    }

    fn with_qualification(
        handle: &'static str,
        revision: u64,
        policy_digest: [u8; 32],
        qualification_error: bool,
    ) -> Self {
        Self {
            mode: TestPrivacyCyclePrfMode::Bound,
            handle,
            revision,
            policy_digest,
            qualification_error,
            requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<PrivacyCyclePrfRequestV1> {
        self.requests.lock().expect("test PRF requests").clone()
    }
}

impl PrivacyCyclePrfProviderV1 for TestPrivacyCyclePrfProvider {
    fn derive_cycle_output(
        &self,
        request: &PrivacyCyclePrfRequestV1,
    ) -> Result<PrivacyCyclePrfOutputV1, PrivacyCyclePrfProviderErrorV1> {
        self.requests
            .lock()
            .expect("test PRF requests")
            .push(*request);
        match self.mode {
            TestPrivacyCyclePrfMode::Bound => {
                let mut hasher = blake3::Hasher::new();
                hasher.update(b"sorafs.node.test-privacy-cycle-prf.v1");
                hasher.update(&request.binding_digest());
                let output = *hasher.finalize().as_bytes();
                debug_assert_ne!(output, [0; 32]);
                Ok(PrivacyCyclePrfOutputV1::new(output)
                    .expect("test PRF hash cannot be all zeroes"))
            }
            TestPrivacyCyclePrfMode::Failure(error) => Err(error),
        }
    }
}

impl ProductionTransparencyRuntimeProviderV1 for TestPrivacyCyclePrfProvider {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
        if self.qualification_error {
            return Err("provider_secret=must-never-escape".to_owned());
        }
        Ok(TransparencyRuntimeProviderQualificationV1::new(
            self.revision,
            self.policy_digest,
        ))
    }
}

#[derive(Default)]
struct TestPrivacyReleaseAnchor {
    heads: Mutex<BTreeMap<[u8; 32], PrivacyReleaseAnchorHeadV1>>,
}

impl PrivacyReleaseAnchorV1 for TestPrivacyReleaseAnchor {
    fn finalized_head(
        &self,
        query_id: [u8; 32],
    ) -> Result<PrivacyReleaseAnchorHeadV1, PrivacyReleaseAnchorErrorV1> {
        Ok(self
            .heads
            .lock()
            .map_err(|_| PrivacyReleaseAnchorErrorV1::Internal)?
            .get(&query_id)
            .copied()
            .unwrap_or_else(|| PrivacyReleaseAnchorHeadV1::genesis(query_id)))
    }

    fn compare_and_set_finalized_head(
        &self,
        expected: PrivacyReleaseAnchorHeadV1,
        next: PrivacyReleaseAnchorHeadV1,
        _lease: &TransparencyLeaderLeaseGrantV1,
    ) -> Result<(), PrivacyReleaseAnchorErrorV1> {
        if expected.query_id() != next.query_id()
            || next.sequence() != expected.sequence().saturating_add(1)
        {
            return Err(PrivacyReleaseAnchorErrorV1::InvalidState);
        }
        let mut heads = self
            .heads
            .lock()
            .map_err(|_| PrivacyReleaseAnchorErrorV1::Internal)?;
        let current = heads
            .get(&expected.query_id())
            .copied()
            .unwrap_or_else(|| PrivacyReleaseAnchorHeadV1::genesis(expected.query_id()));
        if current != expected {
            return Err(PrivacyReleaseAnchorErrorV1::Conflict);
        }
        heads.insert(next.query_id(), next);
        Ok(())
    }
}

impl ProductionTransparencyRuntimeProviderV1 for TestPrivacyReleaseAnchor {
    fn handle(&self) -> &str {
        TEST_PRIVACY_RELEASE_ANCHOR_HANDLE
    }

    fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
        Ok(TransparencyRuntimeProviderQualificationV1::new(
            1, [0xD7; 32],
        ))
    }
}

fn test_privacy_cycle_prf_provider() -> Arc<dyn ProductionPrivacyCyclePrfProviderV1> {
    Arc::new(TestPrivacyCyclePrfProvider::bound())
}

fn test_privacy_release_anchor() -> Arc<dyn ProductionPrivacyReleaseAnchorV1> {
    Arc::new(TestPrivacyReleaseAnchor::default())
}

#[derive(Default)]
struct TestTransparencyLeaderLeaseProvider {
    state: Mutex<Option<TransparencyLeaderLeaseGrantV1>>,
    fencing_token: AtomicU64,
}

impl ProductionTransparencyRuntimeProviderV1 for TestTransparencyLeaderLeaseProvider {
    fn handle(&self) -> &str {
        TEST_TRANSPARENCY_LEADER_LEASE_HANDLE
    }

    fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
        Ok(TransparencyRuntimeProviderQualificationV1::new(
            1, [0xE7; 32],
        ))
    }
}

impl TransparencyLeaderLeaseProviderV1 for TestTransparencyLeaderLeaseProvider {
    fn acquire(
        &self,
        request: &TransparencyLeaderLeaseAcquireRequestV1,
    ) -> Result<TransparencyLeaderLeaseGrantV1, TransparencyLeaderLeaseProviderErrorV1> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        if state
            .as_ref()
            .is_some_and(|active| request.acquire_at_unix() < active.expires_at_unix())
        {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let fencing_token = self
            .fencing_token
            .load(Ordering::SeqCst)
            .max(request.fencing_floor())
            .checked_add(1)
            .ok_or(TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        self.fencing_token.store(fencing_token, Ordering::SeqCst);
        let mut lease_id = [0xA7; 32];
        lease_id[..8].copy_from_slice(&fencing_token.to_le_bytes());
        let grant = TransparencyLeaderLeaseGrantV1::try_new(
            lease_id,
            request.scope(),
            fencing_token,
            request.acquire_at_unix(),
            request.expires_at_unix(),
            test_transparency_leader_lease_binding(),
        )
        .map_err(|_| TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        *state = Some(grant.clone());
        Ok(grant)
    }

    fn renew(
        &self,
        request: &TransparencyLeaderLeaseRenewRequestV1,
    ) -> Result<TransparencyLeaderLeaseGrantV1, TransparencyLeaderLeaseProviderErrorV1> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        if state.as_ref() != Some(request.current_grant()) {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let fencing_token = self
            .fencing_token
            .load(Ordering::SeqCst)
            .max(request.fencing_floor())
            .checked_add(1)
            .ok_or(TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        self.fencing_token.store(fencing_token, Ordering::SeqCst);
        let grant = TransparencyLeaderLeaseGrantV1::try_new(
            request.current_grant().lease_id(),
            request.current_grant().scope(),
            fencing_token,
            request.renew_at_unix(),
            request.expires_at_unix(),
            test_transparency_leader_lease_binding(),
        )
        .map_err(|_| TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        *state = Some(grant.clone());
        Ok(grant)
    }

    fn release(
        &self,
        request: &TransparencyLeaderLeaseReleaseRequestV1,
    ) -> Result<TransparencyLeaderLeaseReleaseReceiptV1, TransparencyLeaderLeaseProviderErrorV1>
    {
        let mut state = self
            .state
            .lock()
            .map_err(|_| TransparencyLeaderLeaseProviderErrorV1::Internal)?;
        if state.as_ref() != Some(request.current_grant()) {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let grant = state
            .take()
            .ok_or(TransparencyLeaderLeaseProviderErrorV1::Conflict)?;
        TransparencyLeaderLeaseReleaseReceiptV1::try_new(
            grant.lease_id(),
            grant.scope(),
            grant.fencing_token(),
            request.release_at_unix(),
            test_transparency_leader_lease_binding(),
        )
        .map_err(|_| TransparencyLeaderLeaseProviderErrorV1::Internal)
    }
}

fn test_transparency_leader_lease_provider() -> Arc<dyn ProductionTransparencyLeaderLeaseProviderV1>
{
    Arc::new(TestTransparencyLeaderLeaseProvider::default())
}

fn test_privacy_crypto_runtime_deps(
    provider: Arc<dyn ProductionPrivacyCyclePrfProviderV1>,
    anchor: Arc<dyn ProductionPrivacyReleaseAnchorV1>,
) -> NodeRuntimeDeps {
    NodeRuntimeDeps::default()
        .with_privacy_cycle_prf_provider(provider)
        .with_privacy_release_anchor(anchor)
        .with_transparency_leader_lease_provider(test_transparency_leader_lease_provider())
}

fn test_privacy_crypto_runtime_deps_with_anchor(
    anchor: Arc<TestPrivacyReleaseAnchor>,
) -> NodeRuntimeDeps {
    test_privacy_crypto_runtime_deps(test_privacy_cycle_prf_provider(), anchor)
}

#[derive(Debug, Default)]
struct TestFencedTransparencyState {
    head: Option<FencedTransparencyTargetHeadV1>,
    publications:
        BTreeMap<([u8; 32], [u8; 16]), ([u8; 32], [u8; 32], FencedTransparencyTargetHeadV1)>,
    receipts: BTreeMap<
        [u8; 32],
        (
            FencedPrivacyPublicationRequestV1,
            FencedPrivacyPublicationReceiptV1,
        ),
    >,
    history: Vec<FencedTransparencyTargetHeadV1>,
}

struct TestFencedTransparencyProvider {
    handle: &'static str,
    qualification: GovernanceDagRuntimeProviderQualificationV1,
    qualification_error: bool,
    state: Mutex<TestFencedTransparencyState>,
    head_override: Mutex<Option<Option<FencedTransparencyTargetHeadV1>>>,
    governance_checkpoint_store: Arc<TestGovernanceDagCheckpointStore>,
}

impl std::fmt::Debug for TestFencedTransparencyProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TestFencedTransparencyProvider(<runtime-only>)")
    }
}

impl TestFencedTransparencyProvider {
    fn bound() -> Self {
        Self::with_qualification(
            TEST_FENCED_TRANSPARENCY_PROVIDER_HANDLE,
            GovernanceDagRuntimeProviderQualificationV1::new(1, [0xF7; 32]),
            false,
        )
    }

    fn with_qualification(
        handle: &'static str,
        qualification: GovernanceDagRuntimeProviderQualificationV1,
        qualification_error: bool,
    ) -> Self {
        Self {
            handle,
            qualification,
            qualification_error,
            state: Mutex::new(TestFencedTransparencyState::default()),
            head_override: Mutex::new(None),
            governance_checkpoint_store: Arc::new(TestGovernanceDagCheckpointStore::default()),
        }
    }

    fn override_authoritative_head(&self, head: Option<Option<FencedTransparencyTargetHeadV1>>) {
        *self
            .head_override
            .lock()
            .expect("test authoritative-head override") = head;
    }
}

impl FencedTransparencyPublisherV1 for TestFencedTransparencyProvider {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        if self.qualification_error {
            return Err("target_credential=must-never-escape".to_owned());
        }
        Ok(self.qualification)
    }

    fn compare_and_append_privacy(
        &self,
        request: &FencedPrivacyPublicationRequestV1,
    ) -> Result<FencedPrivacyPublicationReceiptV1, FencedTransparencyPublishErrorV1> {
        request.validate()?;
        let mut state = self
            .state
            .lock()
            .map_err(|_| FencedTransparencyPublishErrorV1::Ambiguous)?;
        if let Some((retained_request, receipt)) = state.receipts.get(&request.request_digest()) {
            return if retained_request == request {
                Ok(receipt.clone())
            } else {
                Err(FencedTransparencyPublishErrorV1::InvalidRequest)
            };
        }
        if let Some((idempotency_digest, payload_digest, included_head)) = state
            .publications
            .get(&request.publication_scope())
            .copied()
        {
            if idempotency_digest != request.publication_idempotency_digest()
                || payload_digest != request.payload_digest()
            {
                return Err(FencedTransparencyPublishErrorV1::PublicationConflict);
            }
            let readback_head = state
                .head
                .ok_or(FencedTransparencyPublishErrorV1::InvalidReceipt)?;
            let receipt = FencedPrivacyPublicationReceiptV1::from_verified_existing(
                request,
                self.handle,
                self.qualification,
                included_head,
                readback_head,
            )?;
            state
                .receipts
                .insert(request.request_digest(), (request.clone(), receipt.clone()));
            return Ok(receipt);
        }
        if state.head != request.expected_authoritative_head() {
            return Err(FencedTransparencyPublishErrorV1::CompareConflict);
        }
        if request.fencing_token()
            <= state
                .head
                .map_or(0, FencedTransparencyTargetHeadV1::fencing_floor)
        {
            return Err(FencedTransparencyPublishErrorV1::StaleFencingToken);
        }
        let receipt = FencedPrivacyPublicationReceiptV1::from_verified_append(
            request,
            self.handle,
            self.qualification,
        )?;
        state.head = Some(receipt.included_head());
        state.history.push(receipt.included_head());
        state.publications.insert(
            request.publication_scope(),
            (
                request.publication_idempotency_digest(),
                request.payload_digest(),
                receipt.included_head(),
            ),
        );
        state
            .receipts
            .insert(request.request_digest(), (request.clone(), receipt.clone()));
        Ok(receipt)
    }
}

impl FencedTransparencyAuthoritativeHeadReaderV1 for TestFencedTransparencyProvider {
    fn handle(&self) -> &str {
        self.handle
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        if self.qualification_error {
            return Err("target_credential=must-never-escape".to_owned());
        }
        Ok(self.qualification)
    }

    fn read_authoritative_head_with_ancestry(
        &self,
        required_ancestors: &[FencedTransparencyTargetHeadV1],
        required_publications: &[FencedTransparencyPublicationInclusionV1],
    ) -> Result<FencedTransparencyHeadAncestryProofV1, String> {
        let head_override = *self
            .head_override
            .lock()
            .map_err(|_| "target_credential=must-never-escape".to_owned())?;
        let state = self
            .state
            .lock()
            .map_err(|_| "target_credential=must-never-escape".to_owned())?;
        let authoritative_head = head_override.unwrap_or(state.head);
        if authoritative_head != state.head {
            return Err("target ancestry proof unavailable".to_owned());
        }
        let current_index = authoritative_head
            .map(|head| {
                state
                    .history
                    .iter()
                    .position(|candidate| *candidate == head)
                    .ok_or_else(|| "target ancestry proof unavailable".to_owned())
            })
            .transpose()?;
        for ancestor in required_ancestors {
            let ancestor_index = state
                .history
                .iter()
                .position(|candidate| candidate == ancestor)
                .ok_or_else(|| "target ancestry proof unavailable".to_owned())?;
            if current_index.is_none_or(|current| ancestor_index > current) {
                return Err("target ancestry proof unavailable".to_owned());
            }
        }
        for publication in required_publications {
            if !state.publications.values().any(
                |(publication_idempotency_digest, payload_digest, included_head)| {
                    *publication_idempotency_digest == publication.publication_idempotency_digest()
                        && *payload_digest == publication.payload_digest()
                        && *included_head == publication.included_head()
                },
            ) {
                return Err("target publication inclusion proof unavailable".to_owned());
            }
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"sorafs.test.node.fenced-head-ancestry-proof.v1");
        fenced_privacy_digest_head(&mut hasher, authoritative_head);
        for ancestor in required_ancestors {
            fenced_privacy_digest_head(&mut hasher, Some(*ancestor));
        }
        for publication in required_publications {
            hasher.update(&publication.publication_idempotency_digest());
            hasher.update(&publication.payload_digest());
            fenced_privacy_digest_head(&mut hasher, Some(publication.included_head()));
        }
        FencedTransparencyHeadAncestryProofV1::try_new(
            authoritative_head,
            required_ancestors.to_vec(),
            required_publications.to_vec(),
            *hasher.finalize().as_bytes(),
        )
        .map_err(|_| "target ancestry proof malformed".to_owned())
    }
}

fn with_test_fenced_privacy_runtime(
    deps: NodeRuntimeDeps,
    provider: Arc<TestFencedTransparencyProvider>,
) -> NodeRuntimeDeps {
    let publisher: Arc<dyn FencedTransparencyPublisherV1> = provider.clone();
    let head_reader: Arc<dyn FencedTransparencyAuthoritativeHeadReaderV1> = provider.clone();
    deps.with_governance_dag_signer(Arc::new(TestGovernanceDagSigner::new()))
        .with_governance_dag_checkpoint_store(provider.governance_checkpoint_store.clone())
        .with_fenced_transparency_publisher(publisher)
        .with_fenced_transparency_head_reader(head_reader)
}

fn with_fresh_test_fenced_privacy_runtime(deps: NodeRuntimeDeps) -> NodeRuntimeDeps {
    with_test_fenced_privacy_runtime(deps, Arc::new(TestFencedTransparencyProvider::bound()))
}

fn test_privacy_runtime_deps_without_fenced_target() -> NodeRuntimeDeps {
    test_privacy_crypto_runtime_deps(
        test_privacy_cycle_prf_provider(),
        test_privacy_release_anchor(),
    )
    .with_governance_dag_signer(Arc::new(TestGovernanceDagSigner::new()))
    .with_governance_dag_checkpoint_store(Arc::new(TestGovernanceDagCheckpointStore::default()))
}

fn node_with_test_privacy_cycle_prf_provider(config: StorageConfig) -> NodeHandle {
    NodeHandle::try_new_with_runtime_deps(
        config,
        with_fresh_test_fenced_privacy_runtime(test_privacy_runtime_deps_without_fenced_target()),
    )
    .expect("initialise node with test-only privacy cycle PRF provider")
}

fn reputation_signing_key() -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::try_from_seed(vec![0x5A; 32], Algorithm::Ed25519)
        .expect("derive reputation signing key")
}

fn reputation_trust_policy_fixture() -> ReputationSnapshotTrustPolicyV1 {
    ReputationSnapshotTrustPolicyV1 {
        version: REPUTATION_SNAPSHOT_TRUST_POLICY_VERSION_V1,
        policy_id: [0xA5; 32],
        valid_from_unix: 1_700_000_000,
        valid_until_unix: 2_000_000_000,
        max_snapshot_age_secs: 600,
        max_future_skew_secs: 30,
        min_signatures: 1,
        signers: vec![ReputationTrustedSignerV1 {
            version: REPUTATION_TRUSTED_SIGNER_VERSION_V1,
            signer_id: "council-1".to_owned(),
            public_key: reputation_signing_key()
                .public_key()
                .try_to_bytes()
                .expect("export reputation verifying key")
                .1
                .try_into()
                .expect("Ed25519 public key is fixed-width"),
        }],
        revoked_signer_ids: Vec::new(),
    }
}

fn storage_config_with_reputation_policy() -> (StorageConfig, TempDir) {
    storage_config_with_reputation_policy_fixture(&reputation_trust_policy_fixture())
}

fn storage_config_with_reputation_policy_fixture(
    policy: &ReputationSnapshotTrustPolicyV1,
) -> (StorageConfig, TempDir) {
    let (temp_dir, root) = canonical_temp_dir();
    let policy_path = root.join("reputation-trust-policy.to");
    let policy_bytes = policy
        .canonical_bytes()
        .expect("encode reputation trust policy");
    write_local_checkpoint_atomic(&policy_path, &policy_bytes)
        .expect("write reputation trust policy");
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(root.join("storage"))
        .reputation_trust_policy_path(Some(policy_path))
        .build();
    (cfg, temp_dir)
}

fn disabled_reputation_policy_config(path: std::path::PathBuf) -> StorageConfig {
    StorageConfig::builder()
        .enabled(false)
        .reputation_trust_policy_path(Some(path))
        .build()
}

fn enabled_repair_config(max_attempts: u32) -> RepairConfig {
    RepairConfig::from(&iroha_config::parameters::actual::SorafsRepair {
        enabled: true,
        max_attempts,
        ..Default::default()
    })
}

fn enabled_gc_config(max_deletions_per_run: u32) -> GcConfig {
    GcConfig::from(&iroha_config::parameters::actual::SorafsGc {
        enabled: true,
        retention_grace_secs: 0,
        max_deletions_per_run,
        ..Default::default()
    })
}

fn node_with_gc(config: StorageConfig) -> NodeHandle {
    NodeHandle::new_with_policies(config, RepairConfig::default(), enabled_gc_config(1))
}

fn node_with_bulk_gc(config: StorageConfig) -> NodeHandle {
    NodeHandle::new_with_policies(config, RepairConfig::default(), enabled_gc_config(10))
}

fn try_node_with_gc(config: StorageConfig) -> Result<NodeHandle, NodeInitError> {
    NodeHandle::try_new_with_policies(config, RepairConfig::default(), enabled_gc_config(1))
}

fn ensure_test_capacity_provider(handle: &NodeHandle) -> [u8; 32] {
    if let Some(provider_id) = handle.capacity_usage().provider_id {
        return provider_id;
    }
    let provider_id = [0xAB; 32];
    let declaration = capacity_declaration(provider_id, [0xAC; 32], 100, 1, u64::MAX);
    let record = capacity_declaration_record(&declaration, 1, Metadata::default());
    handle
        .record_capacity_declaration(&record)
        .expect("record test capacity declaration");
    provider_id
}

fn run_test_gc(
    handle: &NodeHandle,
    now_unix: u64,
    repair_projection: &RepairLedgerTaskProjectionV1,
) -> GcSweepReport {
    ensure_test_capacity_provider(handle);
    handle.run_gc_once(now_unix, repair_projection)
}

fn prepare_test_gc_eviction_intent<'a>(
    handle: &'a NodeHandle,
    storage: &StorageBackend,
    target: &StoredManifest,
    now_unix: u64,
) -> (
    std::sync::MutexGuard<'a, ()>,
    std::sync::MutexGuard<'a, ()>,
    GcEvictionIntentV1,
) {
    let gc_guard = handle.gc_mutation_lock.lock().expect("GC mutation lock");
    let drain_guard = handle
        .governance_outbox_drain_lock
        .lock()
        .expect("outbox drain lock");
    let intent = handle
        .prepare_gc_eviction_intent(
            (&gc_guard, &drain_guard),
            storage,
            target,
            [0; 32],
            now_unix,
            GC_AUDIT_REASON_RETENTION_EXPIRED_PROVIDER_MISSING_V1,
        )
        .expect("persist test GC eviction intent");
    (gc_guard, drain_guard, intent)
}

fn finalized_repair_projection(tasks: Vec<RepairLedgerTaskV1>) -> RepairLedgerTaskProjectionV1 {
    let finalized_cursor = RepairFinalizedCursorV1 {
        height: 42,
        block_hash: [0xA5; 32],
    };
    let mut status = RepairLedgerStatusV1::default();
    status.tasks = u64::try_from(tasks.len()).expect("test task count fits u64");
    if !tasks.is_empty() {
        status.updated_at_unix_ms = 1_700_000_000_000;
    }
    for task in &tasks {
        status.leased_tasks += u64::from(task.lease.is_some());
        status.slash_proposals += u64::from(task.slash.is_some());
        status.appeals += u64::from(task.appeal.is_some());
        let Some(terminal) = task.terminal_outcome.as_ref() else {
            continue;
        };
        status.terminal_outcomes += 1;
        match &terminal.kind {
            RepairLedgerTerminalKindV1::Completed(_) => status.completed += 1,
            RepairLedgerTerminalKindV1::Failed(_) => status.failed += 1,
            RepairLedgerTerminalKindV1::Escalated(_) => status.escalated += 1,
        }
    }
    let mut builder = RepairLedgerTaskProjectionBuilderV1::new(RepairFinalizedStatusV1 {
        finalized_cursor,
        status,
    })
    .expect("initialize finalized repair projection");
    builder
        .push_page(RepairLedgerTaskPageV1 {
            finalized_cursor,
            tasks,
            has_more: false,
            next_after_task_id: None,
        })
        .expect("append finalized repair projection page");
    builder.finish().expect("finish repair projection")
}

fn empty_finalized_repair_projection() -> RepairLedgerTaskProjectionV1 {
    finalized_repair_projection(Vec::new())
}

fn active_native_repair_task(
    manifest_digest: [u8; 32],
    provider_id: [u8; 32],
) -> RepairLedgerTaskV1 {
    let source_identity = [0x61; 32];
    let auditor = AccountId::new(
        KeyPair::try_from_seed(vec![0x60; 32], Algorithm::Ed25519)
            .expect("repair auditor key")
            .public_key()
            .clone(),
    );
    let report = RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: RepairTicketId("REP-GC-NATIVE-001".to_owned()),
        auditor_account: auditor.to_string(),
        submitted_at_unix: 1_700_000_000,
        evidence: RepairEvidenceV1 {
            version: REPAIR_EVIDENCE_VERSION_V1,
            manifest_digest,
            provider_id,
            por_history_id: None,
            cause: RepairCauseV1::Manual(RepairManualCauseV1 {
                reason: "native finalized GC exclusion".to_owned(),
            }),
            evidence_json: None,
            notes: None,
        },
        notes: None,
    };
    RepairLedgerTaskV1 {
        version: REPAIR_LEDGER_TASK_VERSION_V1,
        task_id: sorafs_repair_task_id_v1(source_identity),
        source_identity,
        ticket_id: report.ticket_id.0.clone(),
        canonical_report: norito::to_bytes(&report).expect("encode repair report"),
        manifest_digest,
        provider_id,
        submitted_by: auditor,
        submitted_at_unix_ms: report.submitted_at_unix * 1_000,
        revision: 1,
        lease: None,
        terminal_outcome: None,
        slash: None,
        appeal: None,
        action_receipts: Vec::new(),
        updated_at_unix_ms: report.submitted_at_unix * 1_000,
    }
}

#[test]
fn bounded_event_history_preserves_monotonic_sequences_and_reports_gaps() {
    let mut history = BoundedEventHistory::new(2);
    assert_eq!(history.append(|sequence| sequence).unwrap(), 1);
    assert_eq!(history.append(|sequence| sequence).unwrap(), 2);
    assert_eq!(history.append(|sequence| sequence).unwrap(), 3);

    let replay = history.replay(Some(0), 10, |sequence| *sequence);
    assert_eq!(replay.oldest_available_sequence, Some(2));
    assert_eq!(replay.latest_sequence, Some(3));
    assert!(replay.gap);
    assert_eq!(replay.events, vec![2, 3]);
    assert_eq!(history.append(|sequence| sequence).unwrap(), 4);
    assert_eq!(history.retained(), vec![3, 4]);
}

#[test]
fn bounded_event_history_rejects_non_monotonic_restore() {
    let mut history = BoundedEventHistory::new(4);
    let error = history
        .restore(vec![1_u64, 3, 3], |sequence| *sequence)
        .expect_err("duplicate checkpoint sequence must fail");
    assert!(error.to_string().contains("strictly consecutive"));
    assert!(history.retained().is_empty());
}

#[test]
fn local_checkpoint_roundtrip_is_bounded_and_atomic() {
    let (_temp, root) = canonical_temp_dir();
    let path = root.join("runtime").join("checkpoint.to");
    write_local_checkpoint_atomic_bounded(&path, b"checkpoint", 10)
        .expect("write bounded checkpoint");
    assert_eq!(
        read_local_checkpoint_bounded(&path, 10).expect("read checkpoint"),
        Some(b"checkpoint".to_vec())
    );
    assert!(write_local_checkpoint_atomic_bounded(&path, b"too-large", 4).is_err());
    assert!(read_local_checkpoint_bounded(&path, 4).is_err());
}

#[test]
fn local_checkpoint_decoder_rejects_trailing_bytes_and_sequence_bombs() {
    let value = vec![1_u64, 2];
    let canonical = norito::to_bytes(&value).expect("encode canonical checkpoint fixture");
    assert_eq!(
        decode_local_checkpoint_canonical::<Vec<u64>>(&canonical, 4_096, 2)
            .expect("decode canonical checkpoint fixture"),
        value
    );

    let mut trailing = canonical;
    trailing.push(0);
    assert!(
        decode_local_checkpoint_canonical::<Vec<u64>>(&trailing, 4_096, 2).is_err(),
        "trailing bytes must not be accepted as an equivalent checkpoint"
    );

    let oversized_sequence =
        norito::to_bytes(&vec![1_u64, 2, 3]).expect("encode sequence bomb fixture");
    assert!(
        decode_local_checkpoint_canonical::<Vec<u64>>(&oversized_sequence, 4_096, 2).is_err(),
        "declared sequence length must fail before allocation beyond the configured bound"
    );
}

#[test]
fn local_checkpoint_decode_limits_follow_actual_wire_size() {
    let limits = local_checkpoint_decode_limits(64, 4_096, usize::MAX)
        .expect("derive bounded checkpoint limits");
    assert_eq!(limits.max_sequence_elements(), 64 * 8);
    assert_eq!(limits.max_field_bytes(), 64);
    assert_eq!(limits.max_total_elements(), 64 * 8);
    assert_eq!(limits.max_total_allocated_bytes(), 4_096 * 4);
    assert_eq!(limits.max_nesting_depth(), 64);

    assert!(local_checkpoint_decode_limits(0, 4_096, 1).is_err());
    assert!(local_checkpoint_decode_limits(4_097, 4_096, 1).is_err());
}

#[test]
fn local_checkpoint_distinguishes_precommit_and_visible_uncertain_failures() {
    fn fail_parent_sync(_: &Path) -> io::Result<()> {
        Err(io::Error::other("injected parent sync failure"))
    }

    let (_temp, root) = canonical_temp_dir();
    let path = root.join("checkpoint.to");
    let precommit = write_local_checkpoint_atomic_bounded(&path, b"too-large", 4)
        .expect_err("size limit fails before commit");
    assert!(!precommit.committed);
    assert!(!path.exists());

    let uncertain = write_local_checkpoint_atomic_with_mode_and_parent_sync(
        &path,
        b"visible-state",
        false,
        fail_parent_sync,
    )
    .expect_err("parent sync failure follows rename");
    assert!(uncertain.committed);
    assert_eq!(
        fs::read(&path).expect("visible committed bytes"),
        b"visible-state"
    );
}
