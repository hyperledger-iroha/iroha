use std::{
    collections::VecDeque,
    io::{Read as _, Seek, SeekFrom, Write as _},
    sync::{Arc, Barrier, Mutex},
    thread,
};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    events::data::sorafs::{
        SorafsOrderbookLedgerEvent, SorafsOrderbookLedgerEventKind, SorafsRepairLedgerEvent,
        SorafsRepairLedgerEventKind, SorafsReserveLedgerEvent, SorafsReserveLedgerEventKind,
    },
    sorafs::{
        capacity::{CapacityDisputeId, CapacityDisputeOutcome},
        orderbook::OrderbookFinalizedEventV1,
        pin_registry::{ManifestDigest, StorageClass},
        proof_ledger::{
            PdpOutcomeProjectionV1, PdpOutcomeStatusV1, ProofOutcomeFinalizedEventV1,
            ProofOutcomeProjectionV1, ProofOutcomeRecordV1,
        },
        reputation::{
            PorTerminalOutcomeV1, PorTerminalStatusV1, ProviderDisputeEventV1,
            ProviderDisputeKindV1, ProviderDisputeResolutionV1, ProviderDisputeStatusV1,
            REPUTATION_JOURNAL_AUTHORITY_POLICY_VERSION_V1,
            REPUTATION_JOURNAL_MAX_SOURCE_AGE_MS_V1, ReputationJournalAuthorityPolicyRecordV1,
            ReputationJournalAuthorityPolicyV1, ReputationJournalEntryV1,
            ReputationJournalPayloadV1,
        },
        reserve::{
            ReserveDuration, ReserveFinalizedEventV1, ReserveLifecycleStage,
            ReserveProviderAccountV1, ReserveProviderTermsV1, ReserveTier,
        },
    },
};
use sorafs_manifest::deal::XorQuantity;
use tempfile::tempdir;

use super::*;

fn account(seed: u8) -> AccountId {
    let keypair = KeyPair::try_from_seed(vec![seed.max(1); 32], Algorithm::Ed25519)
        .expect("construct deterministic test key");
    AccountId::new(keypair.public_key().clone())
}

fn bounds() -> ReputationFinalizedArchiveBounds {
    ReputationFinalizedArchiveBounds::try_new(1 << 20, 16, 16 << 20)
        .expect("valid test archive bounds")
}

fn archive_root(directory: &tempfile::TempDir) -> PathBuf {
    fs::canonicalize(directory.path()).expect("canonicalize temporary archive root")
}

fn open_archive(
    directory: &tempfile::TempDir,
    bounds: ReputationFinalizedArchiveBounds,
) -> ReputationFinalizedArchive {
    ReputationFinalizedArchive::try_open_unsealed_for_test(archive_root(directory), bounds)
        .expect("open finalized archive")
}

fn assert_invalid_checkpoint(directory: &tempfile::TempDir, expected_reason: &'static str) {
    assert!(matches!(
        ReputationFinalizedArchive::try_open(archive_root(directory), bounds()),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint { reason })
            if reason == expected_reason
    ));
}

fn assert_invalid_unsealed_checkpoint(
    directory: &tempfile::TempDir,
    expected_reason: &'static str,
) {
    assert!(matches!(
        ReputationFinalizedArchive::try_open_unsealed_for_test(
            archive_root(directory),
            bounds(),
        ),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint { reason })
            if reason == expected_reason
    ));
}

fn assert_any_invalid_unsealed_checkpoint(directory: &tempfile::TempDir) {
    assert!(matches!(
        ReputationFinalizedArchive::try_open_unsealed_for_test(archive_root(directory), bounds(),),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint { .. })
    ));
}

fn assert_directory_entry_count(path: &Path, read_error: &'static str, expected: usize) {
    assert_eq!(fs::read_dir(path).expect(read_error).count(), expected);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestRetentionCasBehavior {
    Apply,
    ApplyAmbiguous,
    LeaveUnchanged,
    Equivocate,
}

#[derive(Debug)]
struct TestRetentionAuthority {
    handle: String,
    qualification: ReputationFinalizedArchiveRetentionAuthorityQualificationV1,
    latest: Mutex<Option<ReputationFinalizedArchiveRetentionApprovalRecordV1>>,
    behavior: Mutex<TestRetentionCasBehavior>,
    competing: Mutex<Option<ReputationFinalizedArchiveRetentionApprovalRecordV1>>,
    qualification_count: Mutex<usize>,
    load_count: Mutex<usize>,
    cas_count: Mutex<usize>,
}

impl TestRetentionAuthority {
    fn new() -> Self {
        Self {
            handle: "sealed.reputation.archive.primary".to_owned(),
            qualification: ReputationFinalizedArchiveRetentionAuthorityQualificationV1::new(
                7, [0xA7; 32],
            ),
            latest: Mutex::new(None),
            behavior: Mutex::new(TestRetentionCasBehavior::Apply),
            competing: Mutex::new(None),
            qualification_count: Mutex::new(0),
            load_count: Mutex::new(0),
            cas_count: Mutex::new(0),
        }
    }

    fn binding(&self) -> ReputationFinalizedArchiveRetentionAuthorityBindingV1 {
        ReputationFinalizedArchiveRetentionAuthorityBindingV1::try_new(
            self.handle.clone(),
            self.qualification.revision(),
            self.qualification.policy_digest(),
        )
        .expect("valid test retention authority binding")
    }

    fn set_behavior(&self, behavior: TestRetentionCasBehavior) {
        *self.behavior.lock().expect("lock CAS behavior") = behavior;
    }

    fn set_competing(&self, record: ReputationFinalizedArchiveRetentionApprovalRecordV1) {
        *self.competing.lock().expect("lock competing approval") = Some(record);
    }

    fn load_count(&self) -> usize {
        *self.load_count.lock().expect("lock load count")
    }

    fn qualification_count(&self) -> usize {
        *self
            .qualification_count
            .lock()
            .expect("lock qualification count")
    }

    fn cas_count(&self) -> usize {
        *self.cas_count.lock().expect("lock CAS count")
    }
}

impl ReputationFinalizedArchiveRetentionAuthorityV1 for TestRetentionAuthority {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<
        ReputationFinalizedArchiveRetentionAuthorityQualificationV1,
        ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1,
    > {
        *self
            .qualification_count
            .lock()
            .expect("lock qualification count") += 1;
        Ok(self.qualification)
    }

    fn load_latest(
        &self,
        _chain_id: &ChainId,
    ) -> Result<
        Option<ReputationFinalizedArchiveRetentionApprovalRecordV1>,
        ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1,
    > {
        *self.load_count.lock().expect("lock load count") += 1;
        Ok(self.latest.lock().expect("lock latest approval").clone())
    }

    fn compare_and_swap_latest(
        &self,
        _chain_id: &ChainId,
        expected_revision: Option<[u8; 32]>,
        next: &ReputationFinalizedArchiveRetentionApprovalRecordV1,
    ) -> Result<(), ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1> {
        *self.cas_count.lock().expect("lock CAS count") += 1;
        let mut latest = self.latest.lock().expect("lock latest approval");
        if latest
            .as_ref()
            .map(ReputationFinalizedArchiveRetentionApprovalRecordV1::revision)
            != expected_revision
        {
            return Err(ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Rejected);
        }
        match *self.behavior.lock().expect("lock CAS behavior") {
            TestRetentionCasBehavior::Apply => {
                *latest = Some(next.clone());
                Ok(())
            }
            TestRetentionCasBehavior::ApplyAmbiguous => {
                *latest = Some(next.clone());
                Err(ReputationFinalizedArchiveRetentionAuthorityExternalErrorV1::Ambiguous)
            }
            TestRetentionCasBehavior::LeaveUnchanged => Ok(()),
            TestRetentionCasBehavior::Equivocate => {
                *latest = self
                    .competing
                    .lock()
                    .expect("lock competing approval")
                    .clone();
                Ok(())
            }
        }
    }
}

fn retention_test_proposal(
    height: u64,
    marker: u8,
) -> ReputationFinalizedArchiveCompactionProposalV1 {
    let key = ReputationFinalizedArchiveKeyV1::try_new(
        ChainId::from("reputation-retention-test"),
        height,
        [marker; 32],
    )
    .expect("valid retention test key");
    let fence = ReputationFinalizedArchiveRetentionFenceV1::try_new(
        key,
        [marker.wrapping_add(1); 32],
        None,
        height,
    )
    .expect("valid retention test fence");
    ReputationFinalizedArchiveCompactionProposalV1::try_new(
        fence,
        [marker.wrapping_add(2); 32],
        [marker.wrapping_add(3); 32],
        1,
        [marker.wrapping_add(4); 32],
    )
    .expect("valid retention test proposal")
}

#[test]
fn retention_authority_binding_rejects_test_stale_and_substituted_identity() {
    assert!(matches!(
        ReputationFinalizedArchiveRetentionAuthorityBindingV1::try_new(
            "sealed.reputation.archive.test".to_owned(),
            7,
            [0xA7; 32],
        ),
        Err(ReputationFinalizedArchiveError::InvalidRetentionAuthorityBinding)
    ));
    assert!(matches!(
        ReputationFinalizedArchiveRetentionAuthorityBindingV1::try_new(
            "sealed.reputation.archive.primary".to_owned(),
            0,
            [0xA7; 32],
        ),
        Err(ReputationFinalizedArchiveError::InvalidRetentionAuthorityBinding)
    ));

    let expected = TestRetentionAuthority::new();
    let binding = expected.binding();
    let mut substituted = TestRetentionAuthority::new();
    substituted.handle = "sealed.reputation.archive.secondary".to_owned();
    assert!(matches!(
        assert_retention_authority_identity(&binding, &substituted),
        Err(ReputationFinalizedArchiveError::RetentionAuthoritySubstitution)
    ));
    let mut stale = TestRetentionAuthority::new();
    stale.qualification =
        ReputationFinalizedArchiveRetentionAuthorityQualificationV1::new(8, [0xA7; 32]);
    assert!(matches!(
        assert_retention_authority_identity(&binding, &stale),
        Err(ReputationFinalizedArchiveError::RetentionAuthoritySubstitution)
    ));
}

#[test]
fn retention_approval_codec_and_cas_readback_fail_closed() {
    let authority = TestRetentionAuthority::new();
    let binding = authority.binding();
    let proposal = retention_test_proposal(1, 0x31);
    let approval = ReputationFinalizedArchiveRetentionApprovalRecordV1::try_new(
        1,
        binding.qualification(),
        proposal,
        None,
        None,
    )
    .expect("valid first approval");
    let canonical = approval.to_canonical_bytes().expect("encode approval");
    assert_eq!(
        ReputationFinalizedArchiveRetentionApprovalRecordV1::from_canonical_bytes(&canonical)
            .expect("decode canonical approval"),
        approval
    );
    let mut trailing = canonical;
    trailing.push(0);
    assert!(
        ReputationFinalizedArchiveRetentionApprovalRecordV1::from_canonical_bytes(&trailing)
            .is_err()
    );
    assert!(
        ReputationFinalizedArchiveRetentionApprovalRecordV1::from_canonical_bytes(&vec![
            0;
            RETENTION_APPROVAL_MAX_CANONICAL_BYTES_V1
                + 1
        ])
        .is_err()
    );

    authority.set_behavior(TestRetentionCasBehavior::ApplyAmbiguous);
    compare_and_read_back_retention_approval(
        &binding,
        &authority,
        &proposal_chain_id(&approval),
        None,
        &approval,
    )
    .expect("applied ambiguous CAS is proven by exact readback");
    compare_and_read_back_retention_approval(
        &binding,
        &authority,
        &proposal_chain_id(&approval),
        None,
        &approval,
    )
    .expect("replica that loses an identical CAS converges by exact readback");

    let unchanged = TestRetentionAuthority::new();
    unchanged.set_behavior(TestRetentionCasBehavior::LeaveUnchanged);
    assert!(matches!(
        compare_and_read_back_retention_approval(
            &unchanged.binding(),
            &unchanged,
            &proposal_chain_id(&approval),
            None,
            &approval,
        ),
        Err(ReputationFinalizedArchiveError::RetentionAuthorityCasUnchanged)
    ));

    let equivocation = TestRetentionAuthority::new();
    equivocation.set_behavior(TestRetentionCasBehavior::Equivocate);
    let competing_proposal = retention_test_proposal(1, 0x41);
    let competing = ReputationFinalizedArchiveRetentionApprovalRecordV1::try_new(
        1,
        equivocation.binding().qualification(),
        competing_proposal,
        None,
        None,
    )
    .expect("valid competing approval");
    equivocation.set_competing(competing);
    assert!(matches!(
        compare_and_read_back_retention_approval(
            &equivocation.binding(),
            &equivocation,
            &proposal_chain_id(&approval),
            None,
            &approval,
        ),
        Err(ReputationFinalizedArchiveError::RetentionAuthorityEquivocation)
    ));
}

fn proposal_chain_id(approval: &ReputationFinalizedArchiveRetentionApprovalRecordV1) -> ChainId {
    approval
        .proposal()
        .fence()
        .compact_through()
        .chain_id
        .clone()
}

#[test]
fn complete_namespace_empty_check_rejects_any_record() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    assert!(archive.is_empty().expect("inspect empty archive"));
    archive
        .insert(sample_projection(1, [0x11; 32]))
        .expect("insert projection");
    assert!(!archive.is_empty().expect("inspect populated archive"));
}

fn sample_projection(height: u64, block_hash: [u8; 32]) -> ReputationFinalizedProjectionV1 {
    let policy = ReputationJournalAuthorityPolicyV1 {
        version: REPUTATION_JOURNAL_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        por_recorder_authority: account(1),
        dispute_recorder_authority: account(2),
        token_recorder_authority: account(3),
        max_source_age_ms: REPUTATION_JOURNAL_MAX_SOURCE_AGE_MS_V1,
    };
    ReputationFinalizedProjectionV1 {
        key: ReputationFinalizedArchiveKeyV1::try_new(
            ChainId::from("reputation-test-chain"),
            height,
            block_hash,
        )
        .expect("valid exact key"),
        finalized_at_unix_ms: 1_750_000_000_000 + height,
        authority_policy: ReputationJournalAuthorityPolicyRecordV1::try_new(
            policy,
            account(4),
            1_700_000_000_000,
        )
        .expect("valid activated authority policy"),
        proof_outcomes: Vec::new(),
        journal_events: Vec::new(),
        repair_events: Vec::new(),
        orderbook_events: Vec::new(),
        reserve_events: Vec::new(),
        reserve_providers: Vec::new(),
    }
}

fn rotated_projection(
    predecessor: &ReputationFinalizedProjectionV1,
    height: u64,
    block_hash: [u8; 32],
    recorder_marker: u8,
) -> ReputationFinalizedProjectionV1 {
    let mut projection = sample_projection(height, block_hash);
    let mut policy = predecessor.authority_policy.policy.clone();
    policy.revision = policy.revision.checked_add(1).expect("test revision");
    policy.predecessor_policy_digest = Some(predecessor.authority_policy.policy_digest);
    policy.por_recorder_authority = account(recorder_marker);
    projection.authority_policy = ReputationJournalAuthorityPolicyRecordV1::try_new(
        policy,
        account(4),
        predecessor.finalized_at_unix_ms.saturating_add(1),
    )
    .expect("rotated authority policy");
    projection
}

fn rotated_policy_record(
    predecessor: &ReputationJournalAuthorityPolicyRecordV1,
    recorder_marker: u8,
    activated_at_unix_ms: u64,
) -> ReputationJournalAuthorityPolicyRecordV1 {
    let mut policy = predecessor.policy.clone();
    policy.revision = policy.revision.checked_add(1).expect("test revision");
    policy.predecessor_policy_digest = Some(predecessor.policy_digest);
    policy.por_recorder_authority = account(recorder_marker);
    ReputationJournalAuthorityPolicyRecordV1::try_new(policy, account(4), activated_at_unix_ms)
        .expect("rotated authority policy record")
}

fn journal_event(
    policy: &ReputationJournalAuthorityPolicyV1,
    sequence: u64,
    block_height: u64,
    block_hash: [u8; 32],
    marker: u8,
) -> ReputationJournalFinalizedEventV1 {
    let issued_at_unix_ms = 1_710_000_000_000 + sequence * 10;
    let outcome = PorTerminalOutcomeV1 {
        challenge_id: [marker; 32],
        manifest_digest: [0x41; 32],
        epoch_id: 7,
        drand_round: 11,
        forced: false,
        sample_count: 4,
        failed_samples: 0,
        issued_at_unix_ms,
        deadline_at_unix_ms: issued_at_unix_ms + 8,
        responded_at_unix_ms: Some(issued_at_unix_ms + 4),
        decided_at_unix_ms: issued_at_unix_ms + 6,
        proof_digest: Some([marker.wrapping_add(1); 32]),
        repair_task_id: None,
        verifier_latency_ms: Some(17),
        status: PorTerminalStatusV1::Verified,
    };
    let entry = ReputationJournalEntryV1::try_new(
        ProviderId::new([marker; 32]),
        policy.canonical_digest().expect("canonical policy digest"),
        policy.por_recorder_authority.clone(),
        outcome.decided_at_unix_ms,
        None,
        ReputationJournalPayloadV1::PorTerminal(outcome),
    )
    .expect("valid reputation journal entry");
    ReputationJournalFinalizedEventV1 {
        sequence,
        block_height,
        block_hash,
        event_index: 0,
        recorded_at_unix_ms: issued_at_unix_ms + 7,
        entry,
    }
}

fn opened_dispute_journal_event(
    policy: &ReputationJournalAuthorityPolicyV1,
    sequence: u64,
    block_height: u64,
    block_hash: [u8; 32],
    event_index: u32,
    marker: u8,
) -> ReputationJournalFinalizedEventV1 {
    let submitted_at_unix_ms = 1_710_100_000_000 + u64::from(marker);
    let entry = ReputationJournalEntryV1::try_new(
        ProviderId::new([marker; 32]),
        policy.canonical_digest().expect("canonical policy digest"),
        policy.dispute_recorder_authority.clone(),
        submitted_at_unix_ms,
        None,
        ReputationJournalPayloadV1::ProviderDispute(ProviderDisputeEventV1 {
            dispute_id: CapacityDisputeId::new([marker.wrapping_add(1); 32]),
            kind: ProviderDisputeKindV1::FeeDispute,
            evidence_digest: [marker.wrapping_add(2); 32],
            submitted_at_unix_ms,
            status: ProviderDisputeStatusV1::Opened,
        }),
    )
    .expect("valid opened dispute journal entry");
    ReputationJournalFinalizedEventV1 {
        sequence,
        block_height,
        block_hash,
        event_index,
        recorded_at_unix_ms: submitted_at_unix_ms + 1,
        entry,
    }
}

fn resolved_dispute_journal_event(
    policy: &ReputationJournalAuthorityPolicyV1,
    sequence: u64,
    block_height: u64,
    block_hash: [u8; 32],
    event_index: u32,
    opened: &ReputationJournalFinalizedEventV1,
) -> ReputationJournalFinalizedEventV1 {
    let ReputationJournalPayloadV1::ProviderDispute(opened_payload) = &opened.entry.payload else {
        panic!("opened fixture must contain a provider dispute");
    };
    let resolved_at_unix_ms = opened_payload.submitted_at_unix_ms + 10;
    let entry = ReputationJournalEntryV1::try_new(
        opened.entry.provider_id,
        policy.canonical_digest().expect("canonical policy digest"),
        policy.dispute_recorder_authority.clone(),
        resolved_at_unix_ms,
        Some(opened.entry.event_id),
        ReputationJournalPayloadV1::ProviderDispute(ProviderDisputeEventV1 {
            dispute_id: opened_payload.dispute_id,
            kind: opened_payload.kind,
            evidence_digest: opened_payload.evidence_digest,
            submitted_at_unix_ms: opened_payload.submitted_at_unix_ms,
            status: ProviderDisputeStatusV1::Resolved(ProviderDisputeResolutionV1 {
                outcome: CapacityDisputeOutcome::Upheld,
                resolved_at_unix_ms,
                decision_digest: [0xD1; 32],
                rationale: Some("canonical retained-source resolution".to_owned()),
            }),
        }),
    )
    .expect("valid resolved dispute journal entry");
    ReputationJournalFinalizedEventV1 {
        sequence,
        block_height,
        block_hash,
        event_index,
        recorded_at_unix_ms: resolved_at_unix_ms + 1,
        entry,
    }
}

fn successor_dispute_lifecycle(
    policy: &ReputationJournalAuthorityPolicyV1,
) -> (
    ReputationJournalFinalizedEventV1,
    ReputationJournalFinalizedEventV1,
) {
    let opened = opened_dispute_journal_event(policy, 1, 8, [0x81; 32], 0, 0x61);
    let resolved = resolved_dispute_journal_event(policy, 2, 8, [0x81; 32], 1, &opened);
    (opened, resolved)
}

fn orderbook_event(block_height: u64, block_hash: [u8; 32]) -> OrderbookFinalizedEventV1 {
    OrderbookFinalizedEventV1 {
        sequence: 1,
        block_height,
        block_hash,
        event_index: 0,
        event: SorafsOrderbookLedgerEvent {
            kind: SorafsOrderbookLedgerEventKind::TradeMatched,
            order_id: Some([0x11; 32]),
            trade_id: Some([0x22; 32]),
            channel_id: Some([0x33; 32]),
            receipt_id: None,
            provider_id: Some(ProviderId::new([0x44; 32])),
            book_revision: 9,
            authority: account(0x51),
            occurred_at_unix_ms: 1_710_000_000_000,
        },
    }
}

fn proof_event(block_height: u64, block_hash: [u8; 32]) -> ProofOutcomeFinalizedEventV1 {
    ProofOutcomeFinalizedEventV1 {
        sequence: 1,
        block_height,
        block_hash,
        event_index: 0,
        outcome: ProofOutcomeRecordV1 {
            version: 1,
            identity_digest: [0x11; 32],
            outcome_digest: [0x12; 32],
            provider_id: ProviderId::new([0x13; 32]),
            manifest_digest: ManifestDigest::new([0x14; 32]),
            admission_envelope_digest: [0x15; 32],
            submitted_by: account(0x16),
            committed_at_unix_ms: 1_710_000_000_000,
            projection: ProofOutcomeProjectionV1::Pdp(PdpOutcomeProjectionV1 {
                source_sequence: 1,
                epoch_id: 2,
                status: PdpOutcomeStatusV1::DeadlineExpired,
                proof_digest: None,
                provider_attestation: None,
                sampled_segments: 1,
                sampled_hot_leaves: 0,
                sampled_bytes: 0,
                issued_at_unix: 1_700_000_000,
                response_deadline_unix: 1_700_000_010,
                decided_at_unix: 1_700_000_011,
            }),
        },
    }
}

fn repair_event(block_height: u64, block_hash: [u8; 32]) -> RepairFinalizedEventV1 {
    RepairFinalizedEventV1 {
        sequence: 1,
        block_height,
        block_hash,
        event_index: 0,
        event: SorafsRepairLedgerEvent {
            kind: SorafsRepairLedgerEventKind::TaskSubmitted,
            ticket_id: "REP-CAPTURE-1".to_owned(),
            task_id: [0x21; 32],
            provider_id: ProviderId::new([0x22; 32]),
            manifest_digest: ManifestDigest::new([0x23; 32]),
            revision: 1,
            authority: account(0x24),
            occurred_at_unix_ms: 1_710_000_000_000,
        },
    }
}

fn reserve_event(block_height: u64, block_hash: [u8; 32]) -> ReserveFinalizedEventV1 {
    ReserveFinalizedEventV1 {
        sequence: 1,
        block_height,
        block_hash,
        event_index: 0,
        event: SorafsReserveLedgerEvent {
            kind: SorafsReserveLedgerEventKind::ProviderRegistered,
            provider_id: Some(ProviderId::new([0x31; 32])),
            operation_id: None,
            policy_digest: [0x32; 32],
            provider_revision: 1,
            resulting_lifecycle_stage: Some(ReserveLifecycleStage::Active),
            authority: account(0x33),
            occurred_at_unix_ms: 1_710_000_000_000,
        },
    }
}

fn projection_with_all_feeds(height: u64, block_hash: [u8; 32]) -> ReputationFinalizedProjectionV1 {
    let mut projection = sample_projection(height, block_hash);
    projection
        .proof_outcomes
        .push(proof_event(height, block_hash));
    projection.journal_events.push(journal_event(
        &projection.authority_policy.policy,
        1,
        height,
        block_hash,
        0x41,
    ));
    projection
        .repair_events
        .push(repair_event(height, block_hash));
    projection
        .orderbook_events
        .push(orderbook_event(height, block_hash));
    projection
        .reserve_events
        .push(reserve_event(height, block_hash));
    projection
}

fn compacted_all_feed_archive() -> (tempfile::TempDir, ReputationFinalizedProjectionV1) {
    let directory = tempdir().expect("create archive directory");
    let projection = projection_with_all_feeds(7, [0x71; 32]);
    {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert all-feed retention floor");
        publish_test_checkpoint(&archive, &projection.key);
    }
    (directory, projection)
}

fn captured_all_feed_successor(
    previous: &ReputationReconstructionStateV1,
    height: u64,
    block_hash: [u8; 32],
) -> CapturedReputationSuccessorV1 {
    let mut proof = proof_event(height, block_hash);
    proof.sequence = 2;
    let mut journal = journal_event(
        &previous.authority_policy.policy,
        2,
        height,
        block_hash,
        0x42,
    );
    journal.event_index = 0;
    let mut repair = repair_event(height, block_hash);
    repair.sequence = 2;
    let mut orderbook = orderbook_event(height, block_hash);
    orderbook.sequence = 2;
    let mut reserve = reserve_event(height, block_hash);
    reserve.sequence = 2;
    CapturedReputationSuccessorV1 {
        key: ReputationFinalizedArchiveKeyV1::try_new(
            previous.key.chain_id.clone(),
            height,
            block_hash,
        )
        .expect("construct captured successor key"),
        finalized_at_unix_ms: previous.finalized_at_unix_ms + 1,
        authority_policy: previous.authority_policy.clone(),
        proof_outcomes: vec![proof],
        journal_events: vec![journal],
        repair_events: vec![repair],
        orderbook_events: vec![orderbook],
        reserve_events: vec![reserve],
        reserve_providers: previous.reserve_providers.clone(),
    }
}

fn assert_invalid_captured_successor(
    previous: &ReputationReconstructionStateV1,
    successor: CapturedReputationSuccessorV1,
) {
    assert!(matches!(
        build_captured_successor_state(
            Some(previous),
            successor,
            std::slice::from_ref(&previous.authority_policy),
        ),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint { .. })
    ));
}

fn reserve_account(marker: u8, revision: u64) -> ReserveProviderAccountV1 {
    ReserveProviderAccountV1 {
        terms: ReserveProviderTermsV1 {
            provider_id: ProviderId::new([marker; 32]),
            provider_account: account(marker),
            tier: ReserveTier::TierA,
            storage_class: StorageClass::Hot,
            duration: ReserveDuration::Monthly,
            capacity_gib: 1,
        },
        policy_digest: [0x41; 32],
        revision,
        reserve_balance: XorQuantity::zero(),
        debt_principal: XorQuantity::zero(),
        accrued_interest: XorQuantity::zero(),
        credit_cap: XorQuantity::try_from_micro(1_000_000_000).expect("credit cap fixture"),
        lifecycle_stage: ReserveLifecycleStage::Warning,
        days_past_due: 0,
        pending_movements: 0,
        open_appeals: 0,
        rent_charged_through_unix: 1_700_000_000,
        interest_accrued_at_unix: 1_700_000_000,
        updated_at_unix: 1_700_000_000 + revision,
    }
}

fn invalid_reserve_projection_fixture()
-> (ReputationFinalizedProjectionV1, ReserveProviderAccountV1) {
    (sample_projection(8, [0x81; 32]), reserve_account(0x31, 1))
}

fn assert_invalid_reserve_projection(
    projection: &mut ReputationFinalizedProjectionV1,
    account: ReserveProviderAccountV1,
) {
    projection.reserve_providers.push(account);
    assert!(matches!(
        projection.validate(),
        Err(ReputationFinalizedArchiveError::InvalidProjection { .. })
    ));
}

fn test_checkpoint_artifact(
    archive: &ReputationFinalizedArchive,
    target_key: &ReputationFinalizedArchiveKeyV1,
) -> (
    PersistedReputationFinalizedVirtualBaseCheckpointV1,
    Vec<u8>,
    PathBuf,
) {
    let index = archive.read_index().expect("read archive index");
    let target = index
        .by_height
        .get(&(target_key.chain_id.clone(), target_key.height))
        .expect("target anchor is indexed")
        .clone();
    assert_eq!(&target.manifest.key, target_key);
    let state = archive
        .reconstruct_state(&index, &target)
        .expect("reconstruct checkpoint state");
    let anchors = index
        .by_height
        .range((
            std::ops::Bound::Included((target_key.chain_id.clone(), 0)),
            std::ops::Bound::Included((target_key.chain_id.clone(), target_key.height)),
        ))
        .map(|(_, entry)| entry.clone())
        .collect::<Vec<_>>();
    let mut cumulative_anchor_prefix_digest = [0; 32];
    let mut cumulative_pruned_anchor_bytes = 0_u64;
    for anchor in &anchors {
        cumulative_anchor_prefix_digest = rolling_domain_digest(
            ANCHOR_PREFIX_DIGEST_DOMAIN_V1,
            cumulative_anchor_prefix_digest,
            &anchor.anchor_digest,
        )
        .expect("roll test anchor digest");
        cumulative_pruned_anchor_bytes += fs::metadata(&anchor.path)
            .expect("read anchor metadata")
            .len();
    }
    let authority_policy_history_digest = authority_policy_history_digest(
        &resolve_authority_policy_history(
            &index,
            &state.authority_policy,
            state.finalized_at_unix_ms,
        )
        .expect("resolve test policy history"),
    )
    .expect("digest test policy history");
    let mut checkpoint = ReputationFinalizedVirtualBaseCheckpointV1 {
        original_activation_floor: anchors
            .first()
            .expect("checkpoint prefix is non-empty")
            .manifest
            .key
            .clone(),
        retention_floor: state.key.clone(),
        retention_floor_finalized_at_unix_ms: state.finalized_at_unix_ms,
        retention_floor_anchor_digest: target.anchor_digest,
        kura_finality_artifact_digest: [0xA5; 32],
        prior_checkpoint_digest: None,
        checkpoint_generation: 1,
        cumulative_pruned_anchor_count: bounded_len(anchors.len()).expect("bounded test prefix"),
        cumulative_pruned_anchor_bytes,
        cumulative_anchor_prefix_digest,
        authority_policy: state.authority_policy.clone(),
        authority_policy_history_digest,
        proof_prefix: compact_retained_feed(
            PROOF_PREFIX_DIGEST_DOMAIN_V1,
            &state.proof_outcomes,
            proof_event_identity,
        )
        .expect("compact proof prefix"),
        journal_prefix: compact_retained_feed(
            JOURNAL_PREFIX_DIGEST_DOMAIN_V1,
            &state.journal_events,
            journal_event_identity,
        )
        .expect("compact journal prefix"),
        journal_prefix_source_heads: merge_journal_source_heads(
            &state.journal_prefix_source_heads,
            &state.journal_events.retained_suffix,
        )
        .expect("compact journal source-head index"),
        journal_source_head_delta: state.journal_events.retained_suffix.clone(),
        repair_prefix: compact_retained_feed(
            REPAIR_PREFIX_DIGEST_DOMAIN_V1,
            &state.repair_events,
            repair_event_identity,
        )
        .expect("compact repair prefix"),
        orderbook_prefix: compact_retained_feed(
            ORDERBOOK_PREFIX_DIGEST_DOMAIN_V1,
            &state.orderbook_events,
            orderbook_event_identity,
        )
        .expect("compact orderbook prefix"),
        reserve_prefix: compact_retained_feed(
            RESERVE_PREFIX_DIGEST_DOMAIN_V1,
            &state.reserve_events,
            reserve_event_identity,
        )
        .expect("compact reserve prefix"),
        proof_retained_suffix: Vec::new(),
        journal_retained_suffix: Vec::new(),
        repair_retained_suffix: Vec::new(),
        orderbook_retained_suffix: Vec::new(),
        reserve_retained_suffix: Vec::new(),
        reserve_providers: state.reserve_providers,
        validation_summary: ReputationCheckpointValidationSummaryV1 {
            high_water_marks: ReputationFeedHighWaterMarksV1::default(),
            policy_record_digest: [0; 32],
            journal_prefix_source_head_count: 0,
            journal_prefix_source_head_root: [0; 32],
            reserve_provider_count: 0,
            reserve_provider_state_root: [0; 32],
        },
        validation_summary_digest: [0; 32],
    };
    checkpoint.validation_summary =
        checkpoint_validation_summary(&checkpoint).expect("summarize test checkpoint");
    checkpoint.validation_summary_digest = canonical_domain_digest(
        CHECKPOINT_VALIDATION_DIGEST_DOMAIN_V1,
        &checkpoint.validation_summary,
    )
    .expect("digest test checkpoint summary");
    let persisted = PersistedReputationFinalizedVirtualBaseCheckpointV1::try_new(checkpoint)
        .expect("construct test checkpoint");
    let bytes = encode_bounded_artifact(&persisted, archive.bounds)
        .expect("encode bounded test checkpoint");
    let path = archive
        .checkpoints
        .join(checkpoint_file_name(persisted.checkpoint_digest));
    drop(index);
    (persisted, bytes, path)
}

fn publish_test_checkpoint(
    archive: &ReputationFinalizedArchive,
    target_key: &ReputationFinalizedArchiveKeyV1,
) -> PersistedReputationFinalizedVirtualBaseCheckpointV1 {
    let (persisted, bytes, path) = test_checkpoint_artifact(archive, target_key);
    publish_immutable_bytes(
        &archive.checkpoints,
        archive.checkpoints_identity,
        &path,
        &bytes,
    )
    .expect("publish test checkpoint");
    persisted
}

#[test]
fn production_open_rejects_a_checkpoint_without_retention_authority() {
    let directory = tempdir().expect("create archive directory");
    let projection = sample_projection(7, [0x71; 32]);
    {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert retention-floor projection");
        publish_test_checkpoint(&archive, &projection.key);
    }

    assert!(matches!(
        ReputationFinalizedArchive::try_open(archive_root(&directory), bounds()),
        Err(ReputationFinalizedArchiveError::RetentionAuthorityRequired)
    ));
}

fn replace_test_checkpoint_with_recomputed_content_address(
    checkpoints: &Path,
    mut persisted: PersistedReputationFinalizedVirtualBaseCheckpointV1,
) -> PathBuf {
    let original_digest = persisted.checkpoint_digest;
    persisted.checkpoint.validation_summary = checkpoint_validation_summary(&persisted.checkpoint)
        .expect("recompute test checkpoint validation summary");
    persisted.checkpoint.validation_summary_digest = canonical_domain_digest(
        CHECKPOINT_VALIDATION_DIGEST_DOMAIN_V1,
        &persisted.checkpoint.validation_summary,
    )
    .expect("recompute test checkpoint validation summary digest");
    persisted.checkpoint_digest =
        checkpoint_content_digest(persisted.version, &persisted.checkpoint)
            .expect("recompute test checkpoint content digest");
    assert_ne!(
        persisted.checkpoint_digest, original_digest,
        "semantic checkpoint rewrite must change its content address"
    );
    replace_test_checkpoint_file(checkpoints, original_digest, persisted)
}

fn replace_test_checkpoint_with_recomputed_checkpoint_digest(
    checkpoints: &Path,
    mut persisted: PersistedReputationFinalizedVirtualBaseCheckpointV1,
) -> PathBuf {
    let original_digest = persisted.checkpoint_digest;
    persisted.checkpoint_digest =
        checkpoint_content_digest(persisted.version, &persisted.checkpoint)
            .expect("recompute test checkpoint content digest");
    assert_ne!(
        persisted.checkpoint_digest, original_digest,
        "checkpoint mutation must change its content address"
    );

    replace_test_checkpoint_file(checkpoints, original_digest, persisted)
}

fn replace_test_checkpoint_file(
    checkpoints: &Path,
    original_digest: [u8; 32],
    persisted: PersistedReputationFinalizedVirtualBaseCheckpointV1,
) -> PathBuf {
    let original_path = checkpoints.join(checkpoint_file_name(original_digest));
    let replacement_path = checkpoints.join(checkpoint_file_name(persisted.checkpoint_digest));
    fs::remove_file(original_path).expect("remove original test checkpoint");
    fs::write(
        &replacement_path,
        norito::to_bytes(&persisted).expect("encode recommitted test checkpoint"),
    )
    .expect("write recommitted test checkpoint");
    replacement_path
}

fn archive_with_two_source_checkpoint() -> (
    tempfile::TempDir,
    PersistedReputationFinalizedVirtualBaseCheckpointV1,
) {
    let directory = tempdir().expect("create archive directory");
    let mut projection = sample_projection(7, [0x71; 32]);
    let first = journal_event(
        &projection.authority_policy.policy,
        1,
        projection.key.height,
        projection.key.block_hash,
        0x31,
    );
    let mut second = journal_event(
        &projection.authority_policy.policy,
        2,
        projection.key.height,
        projection.key.block_hash,
        0x41,
    );
    second.event_index = 1;
    projection.journal_events = vec![first, second];
    let persisted = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert two-source checkpoint projection");
        publish_test_checkpoint(&archive, &projection.key)
    };
    (directory, persisted)
}

#[test]
fn checkpoint_reopen_rejects_duplicate_and_reordered_source_heads() {
    let (duplicate_directory, mut duplicate) = archive_with_two_source_checkpoint();
    let duplicate_head = duplicate.checkpoint.journal_prefix_source_heads[0].clone();
    duplicate
        .checkpoint
        .journal_prefix_source_heads
        .push(duplicate_head);
    replace_test_checkpoint_with_recomputed_content_address(
        &archive_root(&duplicate_directory).join(CHECKPOINTS_DIRECTORY),
        duplicate,
    );
    assert_any_invalid_unsealed_checkpoint(&duplicate_directory);

    let (reordered_directory, mut reordered) = archive_with_two_source_checkpoint();
    reordered.checkpoint.journal_prefix_source_heads.swap(0, 1);
    replace_test_checkpoint_with_recomputed_content_address(
        &archive_root(&reordered_directory).join(CHECKPOINTS_DIRECTORY),
        reordered,
    );
    assert_any_invalid_unsealed_checkpoint(&reordered_directory);
}

#[test]
fn checkpoint_reopen_rejects_substituted_source_head_and_committed_root() {
    let directory = tempdir().expect("create archive directory");
    let mut projection = sample_projection(7, [0x71; 32]);
    projection.journal_events.push(journal_event(
        &projection.authority_policy.policy,
        1,
        projection.key.height,
        projection.key.block_hash,
        0x51,
    ));
    let mut substituted = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert one-source checkpoint projection");
        publish_test_checkpoint(&archive, &projection.key)
    };
    let substituted_head = journal_event(
        &substituted.checkpoint.authority_policy.policy,
        1,
        substituted.checkpoint.retention_floor.height,
        substituted.checkpoint.retention_floor.block_hash,
        0x52,
    );
    substituted.checkpoint.journal_prefix_source_heads[0] = substituted_head;
    replace_test_checkpoint_with_recomputed_checkpoint_digest(
        &archive_root(&directory).join(CHECKPOINTS_DIRECTORY),
        substituted,
    );
    assert_invalid_unsealed_checkpoint(
        &directory,
        "initial checkpoint source-lineage delta is incomplete or substituted",
    );

    let (root_directory, mut substituted_root) = archive_with_two_source_checkpoint();
    substituted_root
        .checkpoint
        .validation_summary
        .journal_prefix_source_head_root[0] ^= 0xFF;
    substituted_root.checkpoint.validation_summary_digest = canonical_domain_digest(
        CHECKPOINT_VALIDATION_DIGEST_DOMAIN_V1,
        &substituted_root.checkpoint.validation_summary,
    )
    .expect("recommit substituted source-head root summary");
    replace_test_checkpoint_with_recomputed_checkpoint_digest(
        &archive_root(&root_directory).join(CHECKPOINTS_DIRECTORY),
        substituted_root,
    );
    assert!(matches!(
        ReputationFinalizedArchive::try_open_unsealed_for_test(
            archive_root(&root_directory),
            bounds(),
        ),
        Err(ReputationFinalizedArchiveError::CheckpointDigestMismatch)
    ));
}

fn archive_with_source_revision_checkpoint() -> (
    tempfile::TempDir,
    PersistedReputationFinalizedVirtualBaseCheckpointV1,
    ReputationJournalFinalizedEventV1,
    ReputationJournalFinalizedEventV1,
    ReputationJournalFinalizedEventV1,
) {
    let directory = tempdir().expect("create archive directory");
    let mut projection = sample_projection(7, [0x71; 32]);
    let opened = opened_dispute_journal_event(
        &projection.authority_policy.policy,
        1,
        projection.key.height,
        projection.key.block_hash,
        0,
        0x61,
    );
    let resolved = resolved_dispute_journal_event(
        &projection.authority_policy.policy,
        2,
        projection.key.height,
        projection.key.block_hash,
        1,
        &opened,
    );
    let mut terminal = journal_event(
        &projection.authority_policy.policy,
        3,
        projection.key.height,
        projection.key.block_hash,
        0x71,
    );
    terminal.event_index = 2;
    terminal.recorded_at_unix_ms = resolved.recorded_at_unix_ms + 1;
    projection.journal_events = vec![opened.clone(), resolved.clone(), terminal.clone()];
    let persisted = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert source-revision checkpoint projection");
        publish_test_checkpoint(&archive, &projection.key)
    };
    (directory, persisted, opened, resolved, terminal)
}

fn approved_cleaned_source_revision_checkpoint() -> (
    tempfile::TempDir,
    PersistedReputationFinalizedVirtualBaseCheckpointV1,
    ReputationJournalFinalizedEventV1,
    ReputationJournalFinalizedEventV1,
    ReputationJournalFinalizedEventV1,
    TestRetentionAuthority,
) {
    let (directory, persisted, opened, resolved, terminal) =
        archive_with_source_revision_checkpoint();
    let fence = ReputationFinalizedArchiveRetentionFenceV1::try_new(
        persisted.checkpoint.retention_floor.clone(),
        persisted.checkpoint.retention_floor_anchor_digest,
        None,
        1,
    )
    .expect("construct approved cleanup fence");
    let checkpoint_bytes =
        norito::to_bytes(&persisted).expect("encode approved cleanup checkpoint");
    let source_summary = &persisted.checkpoint.validation_summary;
    let proposal = ReputationFinalizedArchiveCompactionProposalV1::try_new(
        fence,
        persisted.checkpoint_digest,
        canonical_bytes_domain_digest(
            RETENTION_CHECKPOINT_BYTES_DIGEST_DOMAIN_V1,
            &checkpoint_bytes,
        ),
        source_summary.journal_prefix_source_head_count,
        source_summary.journal_prefix_source_head_root,
    )
    .expect("construct approved cleanup proposal");
    let authority = TestRetentionAuthority::new();
    let approval = ReputationFinalizedArchiveRetentionApprovalRecordV1::try_new(
        1,
        authority.binding().qualification(),
        proposal,
        None,
        None,
    )
    .expect("construct approved cleanup record");
    *authority
        .latest
        .lock()
        .expect("lock approved cleanup record") = Some(approval);
    {
        let cleaned = open_archive(&directory, bounds());
        assert_eq!(
            fs::read_dir(&cleaned.anchors)
                .expect("read cleaned anchor namespace")
                .count(),
            0,
            "the physical retention-floor anchor must already be absent"
        );
        assert_directory_entry_count(&cleaned.checkpoints, "read cleaned checkpoint namespace", 1);
    }
    (directory, persisted, opened, resolved, terminal, authority)
}

fn recommit_checkpoint_journal_history(
    checkpoints: &Path,
    mut persisted: PersistedReputationFinalizedVirtualBaseCheckpointV1,
    journal_history: Vec<ReputationJournalFinalizedEventV1>,
) {
    persisted.checkpoint.journal_prefix =
        journal_prefix_after_events(ReputationFeedPrefixSummaryV1::default(), &journal_history)
            .expect("recommit complete checkpoint journal history");
    persisted.checkpoint.journal_prefix_source_heads =
        merge_journal_source_heads(&[], &journal_history)
            .expect("recommit complete checkpoint source heads");
    persisted.checkpoint.journal_source_head_delta = journal_history;
    persisted.checkpoint.journal_retained_suffix.clear();
    replace_test_checkpoint_with_recomputed_content_address(checkpoints, persisted);
}

#[test]
fn sealed_reopen_rejects_self_consistent_source_omission_and_stale_head_after_cleanup() {
    let (omitted_directory, omitted, _opened, _resolved, mut terminal, omitted_authority) =
        approved_cleaned_source_revision_checkpoint();
    terminal.sequence = 1;
    terminal.event_index = 0;
    recommit_checkpoint_journal_history(
        &archive_root(&omitted_directory).join(CHECKPOINTS_DIRECTORY),
        omitted,
        vec![terminal],
    );
    let omitted_binding = omitted_authority.binding();
    let omitted_kura = Kura::blank_kura_for_testing();
    assert!(matches!(
        ReputationFinalizedArchive::try_open_with_retention_authority(
            archive_root(&omitted_directory),
            bounds(),
            &ChainId::from("reputation-test-chain"),
            omitted_kura.as_ref(),
            &omitted_binding,
            &omitted_authority,
        ),
        Err(ReputationFinalizedArchiveError::UnapprovedRetentionCheckpoint)
    ));
    assert!(omitted_authority.load_count() > 0);
    assert_eq!(omitted_authority.cas_count(), 0);
    assert_directory_entry_count(
        &archive_root(&omitted_directory).join(ANCHORS_DIRECTORY),
        "read omitted-history anchor namespace",
        0,
    );

    let (stale_directory, stale, opened, _resolved, mut terminal, stale_authority) =
        approved_cleaned_source_revision_checkpoint();
    terminal.sequence = 2;
    terminal.event_index = 1;
    recommit_checkpoint_journal_history(
        &archive_root(&stale_directory).join(CHECKPOINTS_DIRECTORY),
        stale,
        vec![opened, terminal],
    );
    let stale_binding = stale_authority.binding();
    let stale_kura = Kura::blank_kura_for_testing();
    assert!(matches!(
        ReputationFinalizedArchive::try_open_with_retention_authority(
            archive_root(&stale_directory),
            bounds(),
            &ChainId::from("reputation-test-chain"),
            stale_kura.as_ref(),
            &stale_binding,
            &stale_authority,
        ),
        Err(ReputationFinalizedArchiveError::UnapprovedRetentionCheckpoint)
    ));
    assert!(stale_authority.load_count() > 0);
    assert_eq!(stale_authority.cas_count(), 0);
    assert_directory_entry_count(
        &archive_root(&stale_directory).join(ANCHORS_DIRECTORY),
        "read stale-history anchor namespace",
        0,
    );
}

#[test]
fn checkpoint_reopen_rejects_recommitted_omitted_and_stale_source_heads() {
    let (omitted_directory, mut omitted, _opened, resolved, _terminal) =
        archive_with_source_revision_checkpoint();
    omitted
        .checkpoint
        .journal_prefix_source_heads
        .retain(|event| event.entry.source_id != resolved.entry.source_id);
    replace_test_checkpoint_with_recomputed_content_address(
        &archive_root(&omitted_directory).join(CHECKPOINTS_DIRECTORY),
        omitted,
    );
    assert_invalid_unsealed_checkpoint(
        &omitted_directory,
        "initial checkpoint source-lineage delta is incomplete or substituted",
    );

    let (stale_directory, mut stale, opened, resolved, _terminal) =
        archive_with_source_revision_checkpoint();
    let stale_head = stale
        .checkpoint
        .journal_prefix_source_heads
        .iter_mut()
        .find(|event| event.entry.source_id == resolved.entry.source_id)
        .expect("resolved source head exists");
    *stale_head = opened;
    replace_test_checkpoint_with_recomputed_content_address(
        &archive_root(&stale_directory).join(CHECKPOINTS_DIRECTORY),
        stale,
    );
    assert_invalid_unsealed_checkpoint(
        &stale_directory,
        "initial checkpoint source-lineage delta is incomplete or substituted",
    );
}

fn successor_checkpoint_with_journal_delta(
    previous: &PersistedReputationFinalizedVirtualBaseCheckpointV1,
    retention_floor_block_hash: [u8; 32],
    journal_source_head_delta: Vec<ReputationJournalFinalizedEventV1>,
) -> ReputationFinalizedVirtualBaseCheckpointV1 {
    let mut current = previous.checkpoint.clone();
    current.retention_floor = ReputationFinalizedArchiveKeyV1::try_new(
        current.retention_floor.chain_id.clone(),
        current.retention_floor.height + 1,
        retention_floor_block_hash,
    )
    .expect("construct source-lineage successor floor");
    current.retention_floor_finalized_at_unix_ms += 1;
    current.retention_floor_anchor_digest = [0xD1; 32];
    current.kura_finality_artifact_digest = [0xD2; 32];
    current.prior_checkpoint_digest = Some(previous.checkpoint_digest);
    current.checkpoint_generation += 1;
    current.cumulative_pruned_anchor_count += 1;
    current.cumulative_pruned_anchor_bytes += 1;
    current.cumulative_anchor_prefix_digest = rolling_domain_digest(
        ANCHOR_PREFIX_DIGEST_DOMAIN_V1,
        current.cumulative_anchor_prefix_digest,
        &current.retention_floor_anchor_digest,
    )
    .expect("extend source-lineage anchor commitment");
    let previous_prefix = journal_prefix_after_events(
        previous.checkpoint.journal_prefix,
        &previous.checkpoint.journal_retained_suffix,
    )
    .expect("summarize predecessor journal");
    let previous_heads = journal_source_head_commitment(
        &previous.checkpoint.journal_prefix_source_heads,
        &previous.checkpoint.journal_retained_suffix,
    )
    .expect("summarize predecessor source heads")
    .0;
    current.journal_prefix =
        journal_prefix_after_events(previous_prefix, &journal_source_head_delta)
            .expect("extend source-lineage journal prefix");
    current.journal_prefix_source_heads =
        merge_journal_source_heads(&previous_heads, &journal_source_head_delta)
            .expect("extend source-lineage source heads");
    current.journal_source_head_delta = journal_source_head_delta;
    current.journal_retained_suffix.clear();
    current.validation_summary =
        checkpoint_validation_summary(&current).expect("summarize source-lineage successor");
    current.validation_summary_digest = canonical_domain_digest(
        CHECKPOINT_VALIDATION_DIGEST_DOMAIN_V1,
        &current.validation_summary,
    )
    .expect("digest source-lineage successor summary");
    current
}

#[test]
fn checkpoint_source_head_lineage_accepts_new_resolved_dispute_with_complete_delta() {
    let directory = tempdir().expect("create archive directory");
    let projection = sample_projection(7, [0x71; 32]);
    let previous = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection)
            .expect("insert empty-journal predecessor");
        publish_test_checkpoint(
            &archive,
            &ReputationFinalizedArchiveKeyV1::try_new(
                ChainId::from("reputation-test-chain"),
                7,
                [0x71; 32],
            )
            .expect("construct predecessor key"),
        )
    };
    let (opened, resolved) =
        successor_dispute_lifecycle(&previous.checkpoint.authority_policy.policy);
    let current = successor_checkpoint_with_journal_delta(
        &previous,
        [0x81; 32],
        vec![opened, resolved.clone()],
    );

    PersistedReputationFinalizedVirtualBaseCheckpointV1::try_new(current.clone())
        .expect("complete new dispute lifecycle is standalone canonical");
    validate_journal_source_head_lineage(&previous.checkpoint, &current)
        .expect("complete new dispute lifecycle extends checkpoint lineage");
    assert_eq!(
        current.journal_prefix_source_heads,
        vec![resolved],
        "the resolved revision is the authenticated latest source head"
    );
}

#[test]
fn checkpoint_reopen_accepts_new_resolved_dispute_with_complete_delta() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let (previous, resolved_source_id) = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(first.clone())
            .expect("insert empty-journal predecessor");
        let previous = publish_test_checkpoint(&archive, &first.key);
        let (opened, resolved) = successor_dispute_lifecycle(&first.authority_policy.policy);
        let resolved_source_id = resolved.entry.source_id;
        let mut second = first;
        second.key =
            ReputationFinalizedArchiveKeyV1::try_new(second.key.chain_id.clone(), 8, [0x81; 32])
                .expect("construct source-lineage successor key");
        second.finalized_at_unix_ms += 1;
        second.journal_events = vec![opened.clone(), resolved];
        archive
            .insert(second.clone())
            .expect("insert complete new dispute lifecycle");
        let (anchor_digest, anchor_bytes) = {
            let index = archive.read_index().expect("read successor anchor index");
            let entry = index
                .by_height
                .get(&(second.key.chain_id.clone(), second.key.height))
                .expect("source-lineage successor anchor");
            (
                entry.anchor_digest,
                fs::metadata(&entry.path)
                    .expect("read successor anchor metadata")
                    .len(),
            )
        };
        let mut current = successor_checkpoint_with_journal_delta(
            &previous,
            second.key.block_hash,
            second.journal_events,
        );
        current.retention_floor_anchor_digest = anchor_digest;
        current.cumulative_anchor_prefix_digest = rolling_domain_digest(
            ANCHOR_PREFIX_DIGEST_DOMAIN_V1,
            previous.checkpoint.cumulative_anchor_prefix_digest,
            &anchor_digest,
        )
        .expect("bind actual successor anchor digest");
        current.cumulative_pruned_anchor_bytes = previous
            .checkpoint
            .cumulative_pruned_anchor_bytes
            .checked_add(anchor_bytes)
            .expect("accumulate successor anchor bytes");
        let persisted = PersistedReputationFinalizedVirtualBaseCheckpointV1::try_new(current)
            .expect("construct successor checkpoint");
        let bytes =
            encode_bounded_artifact(&persisted, bounds()).expect("encode successor checkpoint");
        let path = archive
            .checkpoints
            .join(checkpoint_file_name(persisted.checkpoint_digest));
        publish_immutable_bytes(
            &archive.checkpoints,
            archive.checkpoints_identity,
            &path,
            &bytes,
        )
        .expect("publish successor checkpoint");
        (previous, resolved_source_id)
    };

    let reopened = open_archive(&directory, bounds());
    let floor = reopened
        .retention_floor(&previous.checkpoint.retention_floor.chain_id)
        .expect("read successor retention floor")
        .expect("successor checkpoint is active");
    assert_eq!(floor.height, 8);
    let view = reopened
        .journal_event_by_source_at_exact(&floor, resolved_source_id)
        .expect("read resolved source at reopened floor")
        .expect("reopened floor source view");
    assert_eq!(
        view.event
            .expect("resolved source head survives checkpoint reopen")
            .entry
            .source_revision,
        2
    );
    assert_eq!(
        fs::read_dir(&reopened.checkpoints)
            .expect("read reconciled checkpoint namespace")
            .count(),
        1,
        "reopen must retain only the valid successor checkpoint"
    );
    assert_eq!(
        fs::read_dir(&reopened.anchors)
            .expect("read reconciled anchor namespace")
            .count(),
        0,
        "reopen may clean physical anchors only after lineage validation succeeds"
    );
}

#[test]
fn checkpoint_source_head_lineage_rejects_new_resolved_dispute_without_opener() {
    let directory = tempdir().expect("create archive directory");
    let projection = sample_projection(7, [0x71; 32]);
    let previous = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert empty-journal predecessor");
        publish_test_checkpoint(&archive, &projection.key)
    };
    let (_opened, mut resolved) =
        successor_dispute_lifecycle(&previous.checkpoint.authority_policy.policy);
    resolved.sequence = 1;
    resolved.event_index = 0;
    let mut forged = previous.checkpoint.clone();
    forged.retention_floor = ReputationFinalizedArchiveKeyV1::try_new(
        forged.retention_floor.chain_id.clone(),
        8,
        [0x81; 32],
    )
    .expect("construct forged successor floor");
    forged.retention_floor_finalized_at_unix_ms += 1;
    forged.checkpoint_generation = 2;
    forged.prior_checkpoint_digest = Some(previous.checkpoint_digest);
    forged.journal_prefix = journal_prefix_after_events(
        previous.checkpoint.journal_prefix,
        std::slice::from_ref(&resolved),
    )
    .expect("recommit forged journal prefix");
    forged.journal_prefix_source_heads = vec![resolved.clone()];
    forged.journal_source_head_delta = vec![resolved];
    forged.validation_summary =
        checkpoint_validation_summary(&forged).expect("recommit forged source summary");
    forged.validation_summary_digest = canonical_domain_digest(
        CHECKPOINT_VALIDATION_DIGEST_DOMAIN_V1,
        &forged.validation_summary,
    )
    .expect("digest forged source summary");

    assert!(matches!(
        validate_journal_source_head_lineage(&previous.checkpoint, &forged),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint {
            reason: "journal source-head index is missing, substituted, or lifecycle-discontinuous",
        })
    ));
}

#[test]
fn checkpoint_source_head_lineage_rejects_omission_and_rollback() {
    let (_directory, previous, opened, resolved, _terminal) =
        archive_with_source_revision_checkpoint();
    let unchanged = successor_checkpoint_with_journal_delta(&previous, [0x81; 32], Vec::new());
    validate_journal_source_head_lineage(&previous.checkpoint, &unchanged)
        .expect("unchanged checkpoint source heads extend through an empty delta");

    let mut omitted = unchanged.clone();
    omitted
        .journal_prefix_source_heads
        .retain(|event| event.entry.source_id != resolved.entry.source_id);
    assert!(matches!(
        validate_journal_source_head_lineage(&previous.checkpoint, &omitted),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint {
            reason: "checkpoint source-head lineage omitted, rolled back, or substituted a source",
        })
    ));

    let mut rolled_back = unchanged;
    *rolled_back
        .journal_prefix_source_heads
        .iter_mut()
        .find(|event| event.entry.source_id == resolved.entry.source_id)
        .expect("resolved source head exists") = opened;
    assert!(matches!(
        validate_journal_source_head_lineage(&previous.checkpoint, &rolled_back),
        Err(ReputationFinalizedArchiveError::InvalidCheckpoint {
            reason: "checkpoint source-head lineage omitted, rolled back, or substituted a source",
        })
    ));
}

fn archive_with_historical_source_checkpoint() -> (
    tempfile::TempDir,
    PersistedReputationFinalizedVirtualBaseCheckpointV1,
    ReputationJournalSourceIdV1,
) {
    let directory = tempdir().expect("create archive directory");
    let mut first = sample_projection(7, [0x71; 32]);
    let historical = journal_event(
        &first.authority_policy.policy,
        1,
        first.key.height,
        first.key.block_hash,
        0x51,
    );
    let historical_source_id = historical.entry.source_id;
    first.journal_events.push(historical);
    let mut second = first.clone();
    second.key = ReputationFinalizedArchiveKeyV1::try_new(
        first.key.chain_id.clone(),
        first.key.height + 1,
        [0x81; 32],
    )
    .expect("construct historical-source checkpoint floor");
    second.finalized_at_unix_ms += 1;
    let mut terminal = journal_event(
        &second.authority_policy.policy,
        2,
        second.key.height,
        second.key.block_hash,
        0x52,
    );
    terminal.event_index = 0;
    second.journal_events.push(terminal);
    let persisted = {
        let archive = open_archive(&directory, bounds());
        archive.insert(first).expect("insert historical source");
        archive
            .insert(second.clone())
            .expect("insert checkpoint floor");
        publish_test_checkpoint(&archive, &second.key)
    };
    (directory, persisted, historical_source_id)
}

#[test]
fn checkpoint_reopen_rejects_recommitted_source_head_block_hash_and_timestamp_substitution() {
    let (hash_directory, mut substituted_hash, source_id) =
        archive_with_historical_source_checkpoint();
    substituted_hash
        .checkpoint
        .journal_prefix_source_heads
        .iter_mut()
        .find(|event| event.entry.source_id == source_id)
        .expect("historical source head exists")
        .block_hash = [0x72; 32];
    replace_test_checkpoint_with_recomputed_content_address(
        &archive_root(&hash_directory).join(CHECKPOINTS_DIRECTORY),
        substituted_hash,
    );
    assert_invalid_unsealed_checkpoint(
        &hash_directory,
        "retained feeds disagree on a finalized block hash",
    );

    let (timestamp_directory, mut substituted_timestamp, source_id) =
        archive_with_historical_source_checkpoint();
    substituted_timestamp
        .checkpoint
        .journal_prefix_source_heads
        .iter_mut()
        .find(|event| event.entry.source_id == source_id)
        .expect("historical source head exists")
        .recorded_at_unix_ms += 1;
    replace_test_checkpoint_with_recomputed_content_address(
        &archive_root(&timestamp_directory).join(CHECKPOINTS_DIRECTORY),
        substituted_timestamp,
    );
    assert_invalid_unsealed_checkpoint(
        &timestamp_directory,
        "initial checkpoint source-lineage delta is incomplete or substituted",
    );
}

#[test]
fn anchor_reopen_rejects_recommitted_source_head_root_substitution() {
    let directory = tempdir().expect("create archive directory");
    let mut projection = sample_projection(7, [0x71; 32]);
    projection.journal_events.push(journal_event(
        &projection.authority_policy.policy,
        1,
        projection.key.height,
        projection.key.block_hash,
        0x51,
    ));
    let anchor_path = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert source-committed anchor");
        archive
            .record_path(&projection.key)
            .expect("derive source-committed anchor path")
    };
    let bytes = fs::read(&anchor_path).expect("read source-committed anchor");
    let mut persisted: PersistedReputationFinalizedAnchorV1 =
        decode_from_bytes_with_limits(&bytes, bounds().decode_limits())
            .expect("decode source-committed anchor");
    persisted.manifest.journal_source_head_root[0] ^= 0xFF;
    persisted.manifest_digest =
        canonical_domain_digest(MANIFEST_DIGEST_DOMAIN_V1, &persisted.manifest)
            .expect("recommit substituted anchor manifest");
    fs::write(
        &anchor_path,
        norito::to_bytes(&persisted).expect("encode recommitted anchor"),
    )
    .expect("write recommitted anchor");

    assert!(matches!(
        ReputationFinalizedArchive::try_open(archive_root(&directory), bounds()),
        Err(ReputationFinalizedArchiveError::InvalidManifest {
            reason: "anchor journal source-head commitment does not match its reconstructed event history",
        })
    ));
}

#[test]
fn public_compaction_paths_reject_oversize_checkpoint_before_approval_or_pruning() {
    let directory = tempdir().expect("create archive directory");
    let mut projection = sample_projection(7, [0x71; 32]);
    projection.journal_events = (0_u8..16)
        .map(|offset| {
            let mut event = journal_event(
                &projection.authority_policy.policy,
                u64::from(offset) + 1,
                projection.key.height,
                projection.key.block_hash,
                0x20 + offset,
            );
            event.event_index = u32::from(offset);
            event
        })
        .collect();
    let (persisted, checkpoint_bytes, anchor_bytes, fence) = {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(projection.clone())
            .expect("insert many-source projection");
        let (persisted, checkpoint_bytes, _) = test_checkpoint_artifact(&archive, &projection.key);
        let fence = archive
            .retention_fence_for(&projection.key)
            .expect("freeze oversize checkpoint fence");
        let anchor_bytes = fs::metadata(
            archive
                .record_path(&projection.key)
                .expect("derive retained anchor path"),
        )
        .expect("read retained anchor metadata")
        .len();
        (persisted, checkpoint_bytes, anchor_bytes, fence)
    };
    let checkpoint_canonical_digest = canonical_bytes_domain_digest(
        RETENTION_CHECKPOINT_BYTES_DIGEST_DOMAIN_V1,
        &checkpoint_bytes,
    );
    let checkpoint_bytes_len =
        u64::try_from(checkpoint_bytes.len()).expect("checkpoint size fits u64");
    assert!(
        checkpoint_bytes_len > anchor_bytes,
        "inline source-head snapshot must contribute to the checkpoint ceiling"
    );
    let tight_bounds = ReputationFinalizedArchiveBounds::try_new(
        checkpoint_bytes_len - 1,
        bounds().max_entries(),
        bounds().max_total_bytes(),
    )
    .expect("construct anchor-fitting checkpoint-rejecting bounds");
    assert!(anchor_bytes <= tight_bounds.max_record_bytes());
    let archive = open_archive(&directory, tight_bounds);
    let kura = Kura::blank_kura_for_testing();
    assert!(matches!(
        archive.prepare_kura_authenticated_compaction(&fence, kura.as_ref()),
        Err(ReputationFinalizedArchiveError::RecordTooLarge {
            size,
            maximum,
        }) if size == checkpoint_bytes_len && maximum == checkpoint_bytes_len - 1
    ));

    let source_summary = &persisted.checkpoint.validation_summary;
    let proposal = ReputationFinalizedArchiveCompactionProposalV1::try_new(
        fence,
        persisted.checkpoint_digest,
        checkpoint_canonical_digest,
        source_summary.journal_prefix_source_head_count,
        source_summary.journal_prefix_source_head_root,
    )
    .expect("construct valid oversize install proposal");
    let authority = TestRetentionAuthority::new();
    let binding = authority.binding();
    assert!(matches!(
        archive.approve_and_install_kura_authenticated_compaction(
            &proposal,
            kura.as_ref(),
            &binding,
            &authority,
        ),
        Err(ReputationFinalizedArchiveError::RecordTooLarge {
            size,
            maximum,
        }) if size == checkpoint_bytes_len && maximum == checkpoint_bytes_len - 1
    ));
    assert_eq!(authority.qualification_count(), 0);
    assert_eq!(authority.load_count(), 0);
    assert_eq!(authority.cas_count(), 0);
    assert!(
        authority
            .latest
            .lock()
            .expect("lock unmodified retention approval")
            .is_none(),
        "oversize install must not publish external retention state"
    );
    assert_eq!(
        archive
            .get_exact(&projection.key)
            .expect("record ceiling failure leaves anchor queryable"),
        Some(projection.clone())
    );
    assert_eq!(
        archive
            .retention_floor(&projection.key.chain_id)
            .expect("record ceiling failure publishes no checkpoint"),
        None
    );
    assert_directory_entry_count(&archive.anchors, "read retained anchor namespace", 1);
    assert_eq!(
        fs::read_dir(&archive.checkpoints)
            .expect("read checkpoint namespace after rejected preparation")
            .count(),
        0,
        "public prepare and install must fail before checkpoint publication"
    );
}

#[test]
fn predecessor_link_binds_the_exact_anchor_digest() {
    let directory = tempdir().expect("create archive directory");
    let first = sample_projection(7, [0x71; 32]);
    let second = sample_projection(8, [0x81; 32]);
    let second_path = {
        let archive = open_archive(&directory, bounds());
        archive.insert(first).expect("insert predecessor");
        archive.insert(second.clone()).expect("insert successor");
        archive
            .record_path(&second.key)
            .expect("derive successor path")
    };
    let bytes = fs::read(&second_path).expect("read successor anchor");
    let mut persisted: PersistedReputationFinalizedAnchorV1 =
        decode_from_bytes_with_limits(&bytes, bounds().decode_limits())
            .expect("decode successor anchor");
    persisted.manifest.predecessor_anchor_digest = Some([0xDD; 32]);
    persisted.manifest_digest =
        canonical_domain_digest(MANIFEST_DIGEST_DOMAIN_V1, &persisted.manifest)
            .expect("recommit tampered manifest");
    fs::write(
        &second_path,
        norito::to_bytes(&persisted).expect("encode tampered successor"),
    )
    .expect("write tampered successor");

    assert!(matches!(
        ReputationFinalizedArchive::try_open(archive_root(&directory), bounds()),
        Err(ReputationFinalizedArchiveError::InvalidManifest { .. })
    ));
}

#[test]
fn retention_fence_rejects_generation_drift_before_kura_work() {
    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let first = sample_projection(7, [0x71; 32]);
    let second = sample_projection(8, [0x81; 32]);
    archive.insert(first.clone()).expect("insert fenced anchor");
    let fence = archive
        .retention_fence_for(&first.key)
        .expect("freeze exact retention fence");
    archive
        .insert(second)
        .expect("advance archive after fence freeze");
    let kura = Kura::blank_kura_for_testing();
    assert!(matches!(
        archive.compact_kura_authenticated_prefix(&fence, &kura),
        Err(ReputationFinalizedArchiveError::RetentionFenceChanged {
            expected_generation: 1,
            observed_generation: 2,
        })
    ));
}

#[test]
fn post_link_checkpoint_error_reconciles_live_index_and_stales_prior_fence() {
    const INJECTED_ERROR: &str = "injected post-link checkpoint publication failure";

    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let first = sample_projection(7, [0x71; 32]);
    let mut second = first.clone();
    second.key = ReputationFinalizedArchiveKeyV1::try_new(
        second.key.chain_id.clone(),
        first.key.height + 1,
        [0x81; 32],
    )
    .expect("construct retained successor key");
    second.finalized_at_unix_ms += 1;
    archive
        .insert(first.clone())
        .expect("insert retention-floor anchor");
    archive
        .insert(second.clone())
        .expect("insert retained successor");
    let stale_fence = archive
        .retention_fence_for(&second.key)
        .expect("freeze pre-checkpoint fence");
    assert_eq!(stale_fence.expected_generation(), 2);
    assert_eq!(stale_fence.expected_checkpoint_digest(), None);

    let (persisted, checkpoint_bytes, _checkpoint_path) =
        test_checkpoint_artifact(&archive, &first.key);
    let checkpoint_digest = persisted.checkpoint_digest;
    let injected_namespace = archive.checkpoints.clone();
    let error = {
        let mut index = archive.write_index().expect("lock pre-checkpoint index");
        archive
            .publish_checkpoint_and_reconcile(
                &mut index,
                &first.key.chain_id,
                &persisted,
                &checkpoint_bytes,
                stale_fence.expected_generation() + 1,
                move || {
                    Err(ReputationFinalizedArchiveError::NamespaceSync {
                        path: injected_namespace,
                        source: io::Error::other(INJECTED_ERROR),
                    })
                },
            )
            .expect_err("inject failure after the canonical checkpoint link")
    };
    assert!(matches!(
        error,
        ReputationFinalizedArchiveError::NamespaceSync { ref path, .. }
            if path == &archive.checkpoints
    ));
    assert_eq!(
        fs::read_dir(&archive.anchors)
            .expect("read anchors after injected failure")
            .count(),
        2,
        "ambiguous publication must not begin physical cleanup"
    );
    assert_eq!(
        archive
            .retention_floor(&first.key.chain_id)
            .expect("read reconciled retention floor"),
        Some(first.key.clone())
    );
    assert!(matches!(
        archive.get_exact(&first.key),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
    assert_eq!(
        archive
            .get_exact(&second.key)
            .expect("read retained successor"),
        Some(second.clone())
    );
    assert_eq!(
        archive
            .health_generation()
            .expect("read reconciled generation"),
        3
    );

    let kura = Kura::blank_kura_for_testing();
    assert!(matches!(
        archive.compact_kura_authenticated_prefix(&stale_fence, &kura),
        Err(ReputationFinalizedArchiveError::RetentionFenceChanged {
            expected_generation: 2,
            observed_generation: 3,
        })
    ));
    let fresh_fence = archive
        .retention_fence_for(&second.key)
        .expect("freeze post-checkpoint fence");
    assert_eq!(fresh_fence.expected_generation(), 3);
    assert_eq!(
        fresh_fence.expected_checkpoint_digest(),
        Some(checkpoint_digest)
    );
    assert!(matches!(
        ReputationFinalizedArchiveRetentionFenceV1::try_new(
            second.key.clone(),
            fresh_fence.compact_through_anchor_digest(),
            Some([0; 32]),
            fresh_fence.expected_generation(),
        ),
        Err(ReputationFinalizedArchiveError::InvalidRetentionFence { .. })
    ));
    {
        let index = archive.read_index().expect("read reconciled index");
        validate_qualification_archive_boundary(
            &index,
            &first.key.chain_id,
            3,
            Some(checkpoint_digest),
        )
        .expect("qualification boundary binds the active checkpoint");
        assert!(matches!(
            validate_qualification_archive_boundary(&index, &first.key.chain_id, 3, None,),
            Err(
                ReputationFinalizedArchiveError::QualificationBoundaryChanged {
                    boundary: "archive",
                }
            )
        ));
    }
    let mut substituted_fence = fresh_fence;
    substituted_fence.expected_checkpoint_digest = None;
    assert!(matches!(
        archive.compact_kura_authenticated_prefix(&substituted_fence, &kura),
        Err(ReputationFinalizedArchiveError::InvalidRetentionFence {
            reason: "retention fence does not bind the active checkpoint head",
        })
    ));

    drop(archive);
    let reopened = open_archive(&directory, bounds());
    assert_directory_entry_count(&reopened.anchors, "read anchors after recovery cleanup", 1);
    assert_eq!(
        reopened
            .get_exact(&second.key)
            .expect("read retained successor after reopen"),
        Some(second)
    );
    assert_eq!(
        reopened
            .health_generation()
            .expect("read reopened generation"),
        3
    );
}

#[test]
fn unrecoverable_post_link_checkpoint_error_latches_until_reopen() {
    const INJECTED_ERROR: &str = "injected post-link checkpoint publication failure";

    let directory = tempdir().expect("create archive directory");
    let archive = open_archive(&directory, bounds());
    let first = sample_projection(7, [0x71; 32]);
    archive
        .insert(first.clone())
        .expect("insert retention-floor anchor");
    let (persisted, checkpoint_bytes, _checkpoint_path) =
        test_checkpoint_artifact(&archive, &first.key);
    let obstruction = archive.checkpoints.join("injected-recovery-obstruction");
    let injected_namespace = archive.checkpoints.clone();
    let error = {
        let mut index = archive.write_index().expect("lock pre-checkpoint index");
        archive
            .publish_checkpoint_and_reconcile(
                &mut index,
                &first.key.chain_id,
                &persisted,
                &checkpoint_bytes,
                2,
                || {
                    fs::write(&obstruction, b"force deterministic inventory failure")
                        .expect("install inventory obstruction");
                    Err(ReputationFinalizedArchiveError::NamespaceSync {
                        path: injected_namespace,
                        source: io::Error::other(INJECTED_ERROR),
                    })
                },
            )
            .expect_err("unrecoverable rescan must fail closed")
    };
    assert!(matches!(
        error,
        ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        }
    ));
    assert!(matches!(
        archive.get_exact(&first.key),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        })
    ));
    assert!(matches!(
        archive.retention_floor(&first.key.chain_id),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        })
    ));
    assert!(matches!(
        archive.retention_fence_for(&first.key),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        })
    ));
    assert!(matches!(
        archive.health_generation(),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        })
    ));
    let successor = sample_projection(8, [0x81; 32]);
    assert!(matches!(
        archive.insert(successor),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        })
    ));

    fs::remove_file(&obstruction).expect("remove inventory obstruction");
    assert!(matches!(
        archive.retention_floor(&first.key.chain_id),
        Err(ReputationFinalizedArchiveError::ArchiveUnavailable {
            reason: CHECKPOINT_PUBLICATION_REOPEN_REQUIRED_REASON,
        })
    ));
    drop(archive);

    let reopened = open_archive(&directory, bounds());
    assert!(matches!(
        reopened.get_exact(&first.key),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
    assert_eq!(
        reopened
            .health_generation()
            .expect("reopen clears the in-memory latch"),
        2
    );
}

#[test]
fn checkpoint_reopen_finishes_crash_cleanup_and_pages_retained_suffix() {
    let directory = tempdir().expect("create archive directory");
    let mut first = sample_projection(7, [0x71; 32]);
    first.journal_events.push(journal_event(
        &first.authority_policy.policy,
        1,
        first.key.height,
        first.key.block_hash,
        0x21,
    ));
    let mut second_prefix_event = journal_event(
        &first.authority_policy.policy,
        2,
        first.key.height,
        first.key.block_hash,
        0x22,
    );
    second_prefix_event.event_index = 1;
    first.journal_events.push(second_prefix_event);
    let mut second = first.clone();
    second.key =
        ReputationFinalizedArchiveKeyV1::try_new(second.key.chain_id.clone(), 8, [0x81; 32])
            .expect("construct successor key");
    second.finalized_at_unix_ms += 1;
    second.journal_events.push(journal_event(
        &second.authority_policy.policy,
        3,
        second.key.height,
        second.key.block_hash,
        0x23,
    ));
    {
        let archive = open_archive(&directory, bounds());
        archive.insert(first.clone()).expect("insert prefix anchor");
        archive
            .insert(second.clone())
            .expect("insert retained anchor");
        publish_test_checkpoint(&archive, &first.key);
        assert_eq!(
            fs::read_dir(&archive.anchors)
                .expect("read pre-crash anchors")
                .count(),
            2,
            "checkpoint publication precedes unlink"
        );
    }

    let reopened = open_archive(&directory, bounds());
    assert_eq!(
        reopened
            .retention_floor(&first.key.chain_id)
            .expect("read retention floor"),
        Some(first.key.clone())
    );
    assert_eq!(
        reopened
            .activation_floor(&first.key.chain_id)
            .expect("read original floor"),
        Some(first.key.clone())
    );
    assert_eq!(
        fs::read_dir(&reopened.anchors)
            .expect("read recovered anchors")
            .count(),
        1,
        "reopen finishes the checkpoint-first unlink"
    );
    assert!(matches!(
        reopened.get_exact(&first.key),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
    assert!(matches!(
        reopened
            .page_journal_events(&second.key, None, REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1)
            .expect("return typed pruned boundary"),
        ReputationFinalizedArchivePageV1::HistoryPruned { .. }
    ));
    assert!(matches!(
        reopened
            .page_journal_events(
                &second.key,
                first.journal_events.first().map(|event| event.cursor()),
                REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1,
            )
            .expect("return typed boundary for an older retained cursor"),
        ReputationFinalizedArchivePageV1::HistoryPruned { .. }
    ));
    let page = reopened
        .page_journal_events(
            &second.key,
            first.journal_events.last().map(|event| event.cursor()),
            REPUTATION_JOURNAL_QUERY_MAX_ITEMS_V1,
        )
        .expect("page retained suffix from exact compacted cursor");
    assert_eq!(
        page,
        ReputationFinalizedArchivePageV1::Page {
            events: vec![second.journal_events[2].clone()],
            has_more: false,
            next_after: None,
            prefix: ReputationFinalizedFeedPrefixV1 {
                pruned_through: first
                    .journal_events
                    .last()
                    .map(journal_event_identity)
                    .map(event_position),
                rolling_prefix_digest: first
                    .journal_events
                    .iter()
                    .try_fold([0; 32], |digest, event| {
                        rolling_domain_digest(JOURNAL_PREFIX_DIGEST_DOMAIN_V1, digest, event)
                    })
                    .expect("digest expected journal prefix"),
                pruned_event_count: 2,
            },
        }
    );
    assert_eq!(reopened.health_generation().expect("stable generation"), 3);
}

#[test]
fn checkpoint_source_head_lookup_survives_reopen_and_preserves_absence_boundaries() {
    let directory = tempdir().expect("create archive directory");
    let mut floor = sample_projection(7, [0x71; 32]);
    let opened = opened_dispute_journal_event(
        &floor.authority_policy.policy,
        1,
        floor.key.height,
        floor.key.block_hash,
        0,
        0x51,
    );
    let resolved = resolved_dispute_journal_event(
        &floor.authority_policy.policy,
        2,
        floor.key.height,
        floor.key.block_hash,
        1,
        &opened,
    );
    let source_id = resolved.entry.source_id;
    floor.journal_events = vec![opened, resolved.clone()];
    {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(floor.clone())
            .expect("insert source-indexed retention floor");
        publish_test_checkpoint(&archive, &floor.key);
    }

    let reopened = open_archive(&directory, bounds());
    let exact = reopened
        .journal_event_by_source_at_exact(&floor.key, source_id)
        .expect("query exact checkpoint source head")
        .expect("checkpoint floor exists");
    assert_eq!(exact.key, floor.key);
    assert_eq!(exact.finalized_at_unix_ms, floor.finalized_at_unix_ms);
    assert_eq!(exact.event, Some(resolved.clone()));

    let latest = reopened
        .latest_journal_event_by_source_at_or_before(
            &floor.key.chain_id,
            floor.key.height,
            source_id,
        )
        .expect("query latest checkpoint source head")
        .expect("checkpoint floor is selectable");
    assert_eq!(latest, exact);

    let absent_source = ReputationJournalSourceIdV1::for_por_challenge([0xFE; 32]);
    let absent = reopened
        .journal_event_by_source_at_exact(&floor.key, absent_source)
        .expect("query authoritative checkpoint absence")
        .expect("checkpoint floor exists");
    assert_eq!(absent.key, floor.key);
    assert_eq!(absent.event, None);

    let wrong_hash = ReputationFinalizedArchiveKeyV1::try_new(
        floor.key.chain_id.clone(),
        floor.key.height,
        [0x72; 32],
    )
    .expect("construct wrong-hash exact key");
    assert_eq!(
        reopened
            .journal_event_by_source_at_exact(&wrong_hash, source_id)
            .expect("wrong hash is a missing exact anchor"),
        None
    );
    let missing_successor = ReputationFinalizedArchiveKeyV1::try_new(
        floor.key.chain_id.clone(),
        floor.key.height + 1,
        [0x81; 32],
    )
    .expect("construct missing successor key");
    assert_eq!(
        reopened
            .journal_event_by_source_at_exact(&missing_successor, source_id)
            .expect("missing retained successor is not substituted"),
        None
    );
    let below_floor = ReputationFinalizedArchiveKeyV1::try_new(
        floor.key.chain_id.clone(),
        floor.key.height - 1,
        [0x61; 32],
    )
    .expect("construct pre-checkpoint key");
    assert!(matches!(
        reopened.journal_event_by_source_at_exact(&below_floor, source_id),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
    assert!(matches!(
        reopened.latest_journal_event_by_source_at_or_before(
            &floor.key.chain_id,
            floor.key.height - 1,
            source_id,
        ),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
    assert!(matches!(
        reopened.journal_event_by_source_at_exact(&floor.key, ReputationJournalSourceIdV1::ZERO,),
        Err(ReputationFinalizedArchiveError::InvalidKey { .. })
    ));
    assert!(matches!(
        reopened.latest_journal_event_by_source_at_or_before(&floor.key.chain_id, 0, source_id,),
        Err(ReputationFinalizedArchiveError::InvalidKey { .. })
    ));
    assert!("".parse::<ChainId>().is_err());
}

#[test]
fn checkpoint_source_index_merges_retained_source_updates_and_new_sources() {
    let directory = tempdir().expect("create archive directory");
    let mut floor = sample_projection(7, [0x71; 32]);
    let opened = opened_dispute_journal_event(
        &floor.authority_policy.policy,
        1,
        floor.key.height,
        floor.key.block_hash,
        0,
        0x61,
    );
    let dispute_source_id = opened.entry.source_id;
    floor.journal_events.push(opened.clone());

    let mut successor = floor.clone();
    successor.key = ReputationFinalizedArchiveKeyV1::try_new(
        floor.key.chain_id.clone(),
        floor.key.height + 1,
        [0x81; 32],
    )
    .expect("construct retained successor key");
    successor.finalized_at_unix_ms += 1;
    let resolved = resolved_dispute_journal_event(
        &successor.authority_policy.policy,
        2,
        successor.key.height,
        successor.key.block_hash,
        0,
        &opened,
    );
    let mut new_source = journal_event(
        &successor.authority_policy.policy,
        3,
        successor.key.height,
        successor.key.block_hash,
        0x62,
    );
    new_source.event_index = 1;
    let new_source_id = new_source.entry.source_id;
    successor.journal_events.push(resolved.clone());
    successor.journal_events.push(new_source.clone());
    {
        let archive = open_archive(&directory, bounds());
        archive
            .insert(floor.clone())
            .expect("insert source-indexed checkpoint floor");
        archive
            .insert(successor.clone())
            .expect("insert retained source successor");
        publish_test_checkpoint(&archive, &floor.key);
    }

    let reopened = open_archive(&directory, bounds());
    assert_eq!(
        reopened
            .journal_event_by_source_at_exact(&floor.key, dispute_source_id)
            .expect("read compacted dispute opening")
            .expect("checkpoint floor exists")
            .event,
        Some(opened)
    );
    assert_eq!(
        reopened
            .journal_event_by_source_at_exact(&successor.key, dispute_source_id)
            .expect("read retained dispute resolution")
            .expect("retained successor exists")
            .event,
        Some(resolved.clone())
    );
    assert_eq!(
        reopened
            .latest_journal_event_by_source_at_or_before(
                &successor.key.chain_id,
                successor.key.height,
                dispute_source_id,
            )
            .expect("select retained dispute resolution")
            .expect("retained successor is selectable")
            .event,
        Some(resolved)
    );
    assert_eq!(
        reopened
            .latest_journal_event_by_source_at_or_before(
                &successor.key.chain_id,
                successor.key.height,
                new_source_id,
            )
            .expect("select new retained source")
            .expect("retained successor is selectable")
            .event,
        Some(new_source)
    );
}

#[test]
fn compacted_capture_accepts_no_new_feed_events_without_querying_pruned_history() {
    let (directory, first) = compacted_all_feed_archive();
    let archive = open_archive(&directory, bounds());
    let previous = archive
        .latest_reconstruction_state_at_or_before(&first.key.chain_id, first.key.height)
        .expect("reconstruct compacted capture predecessor")
        .expect("checkpoint state exists");
    assert_eq!(
        retained_capture_cursor(
            &previous.proof_outcomes,
            ProofOutcomeFinalizedEventV1::cursor,
            |position| {
                iroha_data_model::sorafs::proof_ledger::ProofOutcomeFinalizedEventCursorV1 {
                    sequence: position.sequence,
                    block_height: position.block_height,
                    block_hash: position.block_hash,
                    event_index: position.event_index,
                }
            },
        ),
        first
            .proof_outcomes
            .last()
            .map(ProofOutcomeFinalizedEventV1::cursor)
    );
    assert_eq!(
        retained_capture_cursor(
            &previous.journal_events,
            ReputationJournalFinalizedEventV1::cursor,
            |position| {
                iroha_data_model::sorafs::reputation::ReputationJournalFinalizedEventCursorV1 {
                    sequence: position.sequence,
                    block_height: position.block_height,
                    block_hash: position.block_hash,
                    event_index: position.event_index,
                }
            },
        ),
        first
            .journal_events
            .last()
            .map(ReputationJournalFinalizedEventV1::cursor)
    );
    assert_eq!(
        retained_capture_cursor(
            &previous.repair_events,
            RepairFinalizedEventV1::cursor,
            |position| {
                iroha_data_model::sorafs::moderation_ledger::RepairFinalizedEventCursorV1 {
                    sequence: position.sequence,
                    block_height: position.block_height,
                    block_hash: position.block_hash,
                    event_index: position.event_index,
                }
            },
        ),
        first
            .repair_events
            .last()
            .map(RepairFinalizedEventV1::cursor)
    );
    assert_eq!(
        retained_capture_cursor(
            &previous.orderbook_events,
            OrderbookFinalizedEventV1::cursor,
            |position| {
                iroha_data_model::sorafs::orderbook::OrderbookFinalizedEventCursorV1 {
                    sequence: position.sequence,
                    block_height: position.block_height,
                    block_hash: position.block_hash,
                    event_index: position.event_index,
                }
            },
        ),
        first
            .orderbook_events
            .last()
            .map(OrderbookFinalizedEventV1::cursor)
    );
    assert_eq!(
        retained_capture_cursor(
            &previous.reserve_events,
            ReserveFinalizedEventV1::cursor,
            |position| {
                iroha_data_model::sorafs::reserve::ReserveFinalizedEventCursorV1 {
                    sequence: position.sequence,
                    block_height: position.block_height,
                    block_hash: position.block_hash,
                    event_index: position.event_index,
                }
            },
        ),
        first
            .reserve_events
            .last()
            .map(ReserveFinalizedEventV1::cursor)
    );

    let next = build_captured_successor_state(
        Some(&previous),
        CapturedReputationSuccessorV1 {
            key: ReputationFinalizedArchiveKeyV1::try_new(
                first.key.chain_id.clone(),
                8,
                [0x81; 32],
            )
            .expect("construct empty captured successor"),
            finalized_at_unix_ms: previous.finalized_at_unix_ms + 1,
            authority_policy: previous.authority_policy.clone(),
            proof_outcomes: Vec::new(),
            journal_events: Vec::new(),
            repair_events: Vec::new(),
            orderbook_events: Vec::new(),
            reserve_events: Vec::new(),
            reserve_providers: previous.reserve_providers.clone(),
        },
        std::slice::from_ref(&previous.authority_policy),
    )
    .expect("capture empty retained suffixes");
    assert_eq!(next.proof_outcomes, previous.proof_outcomes);
    assert_eq!(next.journal_events, previous.journal_events);
    assert_eq!(next.repair_events, previous.repair_events);
    assert_eq!(next.orderbook_events, previous.orderbook_events);
    assert_eq!(next.reserve_events, previous.reserve_events);
    let next_key = next.key.clone();
    let authority_policy_history = vec![next.authority_policy.clone()];
    assert_eq!(
        archive
            .insert_captured_state(next, authority_policy_history)
            .expect("insert empty captured successor"),
        ReputationFinalizedArchiveInsertOutcome::Inserted
    );
    assert!(matches!(
        archive.get_exact(&next_key),
        Err(ReputationFinalizedArchiveError::HistoryPruned { .. })
    ));
}
