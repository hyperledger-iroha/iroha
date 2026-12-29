use std::{
    collections::BTreeMap,
    fs, io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use iroha_crypto::{Algorithm, KeyPair, Signature as IrohaSignature};
use iroha_data_model::sorafs::transparency::{
    MODERATION_PRIVACY_AGGREGATE_VERSION_V1, MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
    ModerationLedgerMetadataV1, ModerationPrivacyAggregateMetricV1, ModerationPrivacyAggregateV1,
    ModerationPrivacyModeV1, ModerationPrivacyNoiseSourceV1, ModerationPrivacyParametersV1,
    ModerationPrivacyThresholdPrfCommitmentV1,
};
use norito::codec::Encode;
use sorafs_manifest::PorReportIsoWeek;
use sorafs_manifest::deal::{
    DEAL_LEDGER_VERSION_V1, DEAL_SETTLEMENT_VERSION_V1, DealLedgerSnapshotV1, XorQuantity,
};
use sorafs_manifest::por::{
    POR_CHALLENGE_VERSION_V1, POR_WEEKLY_REPORT_VERSION_V1, PorChallengeV1, derive_challenge_id,
    derive_challenge_seed,
};
use sorafs_manifest::repair::{
    GC_AUDIT_EVENT_VERSION_V1, GC_AUDIT_PAYLOAD_VERSION_V1, GC_AUDIT_SIGNER_V1, GcAuditEventV1,
    GcAuditPayloadV1, SorafsAuditHeaderV1, gc_audit_payload_digest_v1,
};
use sorafs_manifest::{
    GovernanceDagBlockV1, GovernanceDagHeadV1, GovernanceLogPayloadV1,
    MODERATION_LEDGER_PUBLICATION_VERSION_V1, REPUTATION_PROVIDER_INPUT_VERSION_V1,
    REPUTATION_PROVIDER_METRICS_VERSION_V1, REPUTATION_SCORING_EVIDENCE_VERSION_V1,
    ReputationProviderInputV1, ReputationProviderMetricsV1, ReputationReserveStageV1,
    ReputationScoringEvidenceV1, ReputationSnapshotSignatureV1, ReputationWeightsV1,
    SIGNED_REPUTATION_SNAPSHOT_VERSION_V1, SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1,
    SORAFS_APPEAL_FINANCE_SETTLEMENT_RECEIPT_VERSION_V1,
    SORAFS_MODERATION_BALLOT_GOVERNANCE_EVENT_VERSION_V1, SORAFS_RECONCILIATION_REPORT_VERSION_V1,
    SignedReputationSnapshotV1, SoraFsAppealFinanceAccountFlowV1, SoraFsAppealFinanceJurorPayoutV1,
    SoraFsAppealFinanceOutcomeV1, SoraFsAppealFinanceReportV1,
    SoraFsAppealFinanceSettlementReceiptV1, SoraFsAppealFinanceWeeklyRollupV1,
    SoraFsModerationBallotGovernanceEventKindV1, SoraFsModerationBallotGovernanceEventV1,
    SoraFsModerationBallotGovernanceTallyV1, SoraFsModerationVoteChoiceV1,
    SoraFsModerationVoteCountsV1, SorafsReconciliationReportV1, build_reputation_snapshot,
    validate_governance_dag_head_against_chain_v1,
};
use tempfile::TempDir;

use super::*;
#[test]
fn runtime_dag_decode_allocation_budget_is_scaled_and_absolutely_capped() {
    assert_eq!(
        runtime_dag_decode_allocation_limit(1),
        GOVERNANCE_RUNTIME_DAG_DECODE_ALLOCATION_MULTIPLIER_V1
    );
    let cap_input = GOVERNANCE_RUNTIME_DAG_DECODE_MAX_ALLOCATED_BYTES_V1
        / GOVERNANCE_RUNTIME_DAG_DECODE_ALLOCATION_MULTIPLIER_V1;
    assert_eq!(
        runtime_dag_decode_allocation_limit(cap_input),
        GOVERNANCE_RUNTIME_DAG_DECODE_MAX_ALLOCATED_BYTES_V1
    );
    assert_eq!(
        runtime_dag_decode_allocation_limit(cap_input.saturating_add(1)),
        GOVERNANCE_RUNTIME_DAG_DECODE_MAX_ALLOCATED_BYTES_V1
    );
    assert_eq!(
        runtime_dag_decode_allocation_limit(usize::MAX),
        GOVERNANCE_RUNTIME_DAG_DECODE_MAX_ALLOCATED_BYTES_V1
    );
}

// Keep one target-gated assertion for every ABI branch. Overlapping branches
// fail with duplicate definitions; missing branches fail to resolve the flag.
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    )
))]
#[test]
fn linux_directory_open_flags_match_low_flag_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x8000);
    assert_eq!(platform_directory_only_flag(), 0x4000);
}

#[cfg(all(
    target_os = "linux",
    not(any(
        target_arch = "aarch64",
        target_arch = "arm",
        target_arch = "m68k",
        target_arch = "powerpc",
        target_arch = "powerpc64"
    ))
))]
#[test]
fn linux_directory_open_flags_match_generic_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x20000);
    assert_eq!(platform_directory_only_flag(), 0x10000);
}

#[cfg(all(
    target_os = "android",
    any(target_arch = "aarch64", target_arch = "arm")
))]
#[test]
fn android_arm_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x8000);
    assert_eq!(platform_directory_only_flag(), 0x4000);
}

#[cfg(all(
    target_os = "android",
    any(target_arch = "x86", target_arch = "x86_64")
))]
#[test]
fn android_x86_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x20000);
    assert_eq!(platform_directory_only_flag(), 0x10000);
}

#[cfg(all(target_os = "android", target_arch = "riscv64"))]
#[test]
fn android_riscv64_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x400000);
    assert_eq!(platform_directory_only_flag(), 0x200000);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "riscv32", target_arch = "riscv64")
))]
#[test]
fn linux_riscv_directory_open_flags_remain_generic_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x20000);
    assert_eq!(platform_directory_only_flag(), 0x10000);
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[test]
fn apple_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0010_0000);
}

#[cfg(target_os = "freebsd")]
#[test]
fn freebsd_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0002_0000);
}

#[cfg(target_os = "dragonfly")]
#[test]
fn dragonfly_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0800_0000);
}

#[cfg(target_os = "openbsd")]
#[test]
fn openbsd_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0002_0000);
}

#[cfg(target_os = "netbsd")]
#[test]
fn netbsd_directory_open_flags_match_target_abi() {
    assert_eq!(platform_no_follow_flag(), 0x100);
    assert_eq!(platform_directory_only_flag(), 0x0020_0000);
}

const TEST_RUNTIME_DAG_SIGNER_POLICY_DIGEST: [u8; 32] = [0x71; 32];
const TEST_RUNTIME_DAG_STORE_POLICY_DIGEST: [u8; 32] = [0x73; 32];

fn test_runtime_dag_signer_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
    GovernanceDagRuntimeProviderQualificationV1::new(1, TEST_RUNTIME_DAG_SIGNER_POLICY_DIGEST)
}

#[derive(Debug)]
struct TestRuntimeDagCheckpointStoreState {
    records: [Option<GovernanceDagSealedStateRecord>; 6],
    generation_floors: [u64; 6],
}

impl Default for TestRuntimeDagCheckpointStoreState {
    fn default() -> Self {
        Self {
            records: std::array::from_fn(|_| None),
            generation_floors: [0; 6],
        }
    }
}

#[derive(Debug, Default)]
struct TestRuntimeDagCheckpointStore {
    state: Mutex<TestRuntimeDagCheckpointStoreState>,
    fail_after_next_intent_cas: AtomicBool,
    fail_before_next_checkpoint_cas: AtomicBool,
    fail_after_next_checkpoint_cas: AtomicBool,
}

impl TestRuntimeDagCheckpointStore {
    const HANDLE: &'static str = "kms:governance-dag:producer-checkpoint-primary";

    const fn qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
        GovernanceDagRuntimeProviderQualificationV1::new(1, TEST_RUNTIME_DAG_STORE_POLICY_DIGEST)
    }

    const fn slot_index(slot: GovernanceDagSealedStateSlot) -> usize {
        match slot {
            GovernanceDagSealedStateSlot::Checkpoint => 0,
            GovernanceDagSealedStateSlot::PublishIntent => 1,
            GovernanceDagSealedStateSlot::ProducerCheckpoint => 2,
            GovernanceDagSealedStateSlot::ProducerPublishIntent => 3,
            GovernanceDagSealedStateSlot::IpfsRequestReplay => 4,
            GovernanceDagSealedStateSlot::SignedHeadRequestReplay => 5,
        }
    }
}

impl GovernanceDagSealedCheckpointStore for TestRuntimeDagCheckpointStore {
    fn handle(&self) -> &str {
        Self::HANDLE
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(Self::qualification())
    }

    fn load(
        &self,
        slot: GovernanceDagSealedStateSlot,
    ) -> Result<Option<GovernanceDagSealedStateRecord>, String> {
        let state = self.state.lock().map_err(|_| "poisoned".to_owned())?;
        Ok(state.records[Self::slot_index(slot)].clone())
    }

    fn compare_and_swap(
        &self,
        slot: GovernanceDagSealedStateSlot,
        expected_revision: Option<[u8; 32]>,
        next: GovernanceDagSealedStateRecord,
    ) -> Result<(), String> {
        if slot == GovernanceDagSealedStateSlot::ProducerCheckpoint
            && self
                .fail_before_next_checkpoint_cas
                .swap(false, Ordering::SeqCst)
        {
            return Err("checkpoint CAS refused before install".to_owned());
        }
        let index = Self::slot_index(slot);
        let mut state = self.state.lock().map_err(|_| "poisoned".to_owned())?;
        if state.records[index].as_ref().map(|record| record.revision) != expected_revision {
            return Err("compare-and-swap conflict".to_owned());
        }
        if next.generation <= state.generation_floors[index]
            || next.payload.is_empty()
            || !next.has_valid_revision(slot)
        {
            return Err("invalid or non-monotonic record".to_owned());
        }
        state.generation_floors[index] = next.generation;
        state.records[index] = Some(next);
        drop(state);
        if slot == GovernanceDagSealedStateSlot::ProducerPublishIntent
            && self
                .fail_after_next_intent_cas
                .swap(false, Ordering::SeqCst)
        {
            return Err("ambiguous intent CAS response".to_owned());
        }
        if slot == GovernanceDagSealedStateSlot::ProducerCheckpoint
            && self
                .fail_after_next_checkpoint_cas
                .swap(false, Ordering::SeqCst)
        {
            return Err("ambiguous checkpoint CAS response".to_owned());
        }
        Ok(())
    }

    fn delete(
        &self,
        slot: GovernanceDagSealedStateSlot,
        expected_revision: [u8; 32],
    ) -> Result<(), String> {
        let index = Self::slot_index(slot);
        let mut state = self.state.lock().map_err(|_| "poisoned".to_owned())?;
        if state.records[index].as_ref().map(|record| record.revision) != Some(expected_revision) {
            return Err("delete conflict".to_owned());
        }
        state.records[index] = None;
        Ok(())
    }
}

const TEST_FENCED_PUBLISHER_HANDLE: &str = "hsm:governance:fenced-privacy-primary";
const TEST_FENCED_PUBLISHER_POLICY_DIGEST: [u8; 32] = [0x72; 32];
const TEST_FENCED_HEAD_READER_HANDLE: &str = TEST_FENCED_PUBLISHER_HANDLE;
const TEST_FENCED_HEAD_READER_POLICY_DIGEST: [u8; 32] = TEST_FENCED_PUBLISHER_POLICY_DIGEST;
const TEST_PRIVACY_QUERY_ID: [u8; 32] = [0x91; 32];
const TEST_PRIVACY_CYCLE_START: u64 = 1_800_000_000;
const TEST_PRIVACY_CYCLE_END: u64 = 1_800_604_800;

fn test_fenced_publisher_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
    GovernanceDagRuntimeProviderQualificationV1::new(1, TEST_FENCED_PUBLISHER_POLICY_DIGEST)
}

fn test_fenced_head_reader_qualification() -> GovernanceDagRuntimeProviderQualificationV1 {
    GovernanceDagRuntimeProviderQualificationV1::new(1, TEST_FENCED_HEAD_READER_POLICY_DIGEST)
}

#[derive(Debug, Default)]
struct TestFencedPublisherState {
    head: Option<FencedTransparencyTargetHeadV1>,
    fencing_floor: u64,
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
    append_count: usize,
}

#[derive(Debug, Default)]
struct TestFencedPublisherPause {
    reached: bool,
    released: bool,
}

#[derive(Debug)]
struct TestFencedTransparencyPublisher {
    state: Mutex<TestFencedPublisherState>,
    pause_token: AtomicU64,
    pause: Mutex<TestFencedPublisherPause>,
    pause_changed: Condvar,
    substitute_receipt: AtomicBool,
}

#[derive(Debug)]
struct TestFencedTransparencyHeadReader {
    target: Arc<TestFencedTransparencyPublisher>,
    handle: String,
    revision: AtomicU64,
    policy_digest: [u8; 32],
    head_override: Mutex<Option<Option<FencedTransparencyTargetHeadV1>>>,
    fail_read: AtomicBool,
}

impl TestFencedTransparencyPublisher {
    fn new() -> Self {
        Self {
            state: Mutex::new(TestFencedPublisherState::default()),
            pause_token: AtomicU64::new(0),
            pause: Mutex::new(TestFencedPublisherPause::default()),
            pause_changed: Condvar::new(),
            substitute_receipt: AtomicBool::new(false),
        }
    }

    fn pause_fencing_token(&self, fencing_token: u64) {
        self.pause_token.store(fencing_token, Ordering::Release);
        *self.pause.lock().expect("fenced publisher pause") = TestFencedPublisherPause::default();
    }

    fn wait_until_paused(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut pause = self.pause.lock().expect("fenced publisher pause");
        while !pause.reached {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("fenced publisher reached pause deadline");
            let (next, wait) = self
                .pause_changed
                .wait_timeout(pause, remaining)
                .expect("fenced publisher pause");
            pause = next;
            assert!(!wait.timed_out(), "fenced publisher did not pause");
        }
    }

    fn release_paused(&self) {
        self.pause.lock().expect("fenced publisher pause").released = true;
        self.pause_changed.notify_all();
    }

    fn set_substitute_receipt(&self, substitute: bool) {
        self.substitute_receipt.store(substitute, Ordering::Release);
    }

    fn append_count(&self) -> usize {
        self.state
            .lock()
            .expect("fenced publisher state")
            .append_count
    }

    fn head(&self) -> Option<FencedTransparencyTargetHeadV1> {
        self.state.lock().expect("fenced publisher state").head
    }

    fn pause_if_requested(&self, fencing_token: u64) {
        if self.pause_token.load(Ordering::Acquire) != fencing_token {
            return;
        }
        let mut pause = self.pause.lock().expect("fenced publisher pause");
        pause.reached = true;
        self.pause_changed.notify_all();
        while !pause.released {
            pause = self
                .pause_changed
                .wait(pause)
                .expect("fenced publisher pause");
        }
        self.pause_token.store(0, Ordering::Release);
    }
}

impl TestFencedTransparencyHeadReader {
    fn new(target: Arc<TestFencedTransparencyPublisher>) -> Self {
        Self {
            target,
            handle: TEST_FENCED_HEAD_READER_HANDLE.to_owned(),
            revision: AtomicU64::new(1),
            policy_digest: TEST_FENCED_HEAD_READER_POLICY_DIGEST,
            head_override: Mutex::new(None),
            fail_read: AtomicBool::new(false),
        }
    }

    fn with_handle(
        target: Arc<TestFencedTransparencyPublisher>,
        handle: impl Into<String>,
    ) -> Self {
        Self {
            handle: handle.into(),
            ..Self::new(target)
        }
    }

    fn with_binding(
        target: Arc<TestFencedTransparencyPublisher>,
        handle: impl Into<String>,
        revision: u64,
        policy_digest: [u8; 32],
    ) -> Self {
        Self {
            target,
            handle: handle.into(),
            revision: AtomicU64::new(revision),
            policy_digest,
            head_override: Mutex::new(None),
            fail_read: AtomicBool::new(false),
        }
    }

    fn set_revision(&self, revision: u64) {
        self.revision.store(revision, Ordering::Release);
    }

    fn override_head(&self, head: Option<FencedTransparencyTargetHeadV1>) {
        *self.head_override.lock().expect("head reader override") = Some(head);
    }

    fn set_fail_read(&self, fail: bool) {
        self.fail_read.store(fail, Ordering::Release);
    }
}

impl FencedTransparencyPublisherV1 for TestFencedTransparencyPublisher {
    fn handle(&self) -> &str {
        TEST_FENCED_PUBLISHER_HANDLE
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(test_fenced_publisher_qualification())
    }

    fn compare_and_append_privacy(
        &self,
        request: &FencedPrivacyPublicationRequestV1,
    ) -> Result<FencedPrivacyPublicationReceiptV1, FencedTransparencyPublishErrorV1> {
        request.validate()?;
        self.pause_if_requested(request.fencing_token());
        let mut state = self
            .state
            .lock()
            .map_err(|_| FencedTransparencyPublishErrorV1::UnqualifiedProvider)?;
        if let Some((retained_request, receipt)) = state.receipts.get(&request.request_digest()) {
            return if retained_request == request {
                Ok(receipt.clone())
            } else {
                Err(FencedTransparencyPublishErrorV1::Rejected)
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
                TEST_FENCED_PUBLISHER_HANDLE,
                test_fenced_publisher_qualification(),
                included_head,
                readback_head,
            )?;
            state
                .receipts
                .insert(request.request_digest(), (request.clone(), receipt.clone()));
            return Ok(receipt);
        }
        if request.fencing_token() <= state.fencing_floor {
            return Err(FencedTransparencyPublishErrorV1::StaleFencingToken);
        }
        if request.expected_authoritative_head() != state.head {
            return Err(FencedTransparencyPublishErrorV1::CompareConflict);
        }
        let receipt = FencedPrivacyPublicationReceiptV1::from_verified_append(
            request,
            TEST_FENCED_PUBLISHER_HANDLE,
            test_fenced_publisher_qualification(),
        )?;
        state.head = Some(receipt.included_head());
        state.fencing_floor = request.fencing_token();
        state.append_count += 1;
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
        if self.substitute_receipt.load(Ordering::Acquire) {
            let mut substituted = receipt;
            substituted.head_inclusion_digest[0] ^= 0x80;
            Ok(substituted)
        } else {
            Ok(receipt)
        }
    }
}

impl FencedTransparencyAuthoritativeHeadReaderV1 for TestFencedTransparencyHeadReader {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        Ok(GovernanceDagRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::Acquire),
            self.policy_digest,
        ))
    }

    fn read_authoritative_head_with_ancestry(
        &self,
        required_ancestors: &[FencedTransparencyTargetHeadV1],
        required_publications: &[FencedTransparencyPublicationInclusionV1],
    ) -> Result<FencedTransparencyHeadAncestryProofV1, String> {
        if self.fail_read.load(Ordering::Acquire) {
            return Err("redacted test read failure".to_owned());
        }
        let observed = if let Some(head) = *self.head_override.lock().expect("head reader override")
        {
            head
        } else {
            self.target.head()
        };
        let state = self
            .target
            .state
            .lock()
            .map_err(|_| "redacted test target failure".to_owned())?;
        if observed != state.head {
            return Err("redacted test ancestry failure".to_owned());
        }
        let current_index = observed
            .map(|head| {
                state
                    .history
                    .iter()
                    .position(|candidate| *candidate == head)
                    .ok_or_else(|| "redacted test current-head proof failure".to_owned())
            })
            .transpose()?;
        for ancestor in required_ancestors {
            let ancestor_index = state
                .history
                .iter()
                .position(|candidate| candidate == ancestor)
                .ok_or_else(|| "redacted test ancestry failure".to_owned())?;
            if current_index.is_none_or(|current| ancestor_index > current) {
                return Err("redacted test ancestry failure".to_owned());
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
                return Err("redacted test publication inclusion failure".to_owned());
            }
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"sorafs.test.fenced-head-ancestry-proof.v1");
        crate::fenced_privacy_digest_head(&mut hasher, observed);
        for ancestor in required_ancestors {
            crate::fenced_privacy_digest_head(&mut hasher, Some(*ancestor));
        }
        for publication in required_publications {
            hasher.update(&publication.publication_idempotency_digest());
            hasher.update(&publication.payload_digest());
            crate::fenced_privacy_digest_head(&mut hasher, Some(publication.included_head()));
        }
        FencedTransparencyHeadAncestryProofV1::try_new(
            observed,
            required_ancestors.to_vec(),
            required_publications.to_vec(),
            *hasher.finalize().as_bytes(),
        )
        .map_err(|_| "redacted test ancestry proof encoding failure".to_owned())
    }
}

fn qualified_test_fenced_publisher(
    provider: Arc<TestFencedTransparencyPublisher>,
) -> QualifiedFencedTransparencyPublisherV1 {
    let provider: Arc<dyn FencedTransparencyPublisherV1> = provider;
    QualifiedFencedTransparencyPublisherV1::try_new(
        TEST_FENCED_PUBLISHER_HANDLE.to_owned(),
        test_fenced_publisher_qualification(),
        provider,
    )
    .expect("qualify test fused publisher")
}

fn qualified_test_fenced_head_reader(
    reader: Arc<TestFencedTransparencyHeadReader>,
) -> QualifiedFencedTransparencyHeadReaderV1 {
    let reader: Arc<dyn FencedTransparencyAuthoritativeHeadReaderV1> = reader;
    QualifiedFencedTransparencyHeadReaderV1::try_new(
        TEST_FENCED_HEAD_READER_HANDLE.to_owned(),
        test_fenced_head_reader_qualification(),
        reader,
    )
    .expect("qualify test fused head reader")
}

fn test_fenced_head_reader(
    provider: Arc<TestFencedTransparencyPublisher>,
) -> Arc<TestFencedTransparencyHeadReader> {
    Arc::new(TestFencedTransparencyHeadReader::new(provider))
}

fn xor(value: &str) -> sorafs_manifest::deal::XorQuantity {
    value.parse().expect("canonical XOR quantity")
}

#[derive(Clone, Copy)]
struct SamplePrivacyReleaseSpec {
    query_id: [u8; 32],
    cycle_start_unix: u64,
    cycle_end_unix: u64,
    release_sequence: u64,
    release_record_digest: [u8; 32],
}

impl SamplePrivacyReleaseSpec {
    const fn primary() -> Self {
        Self {
            query_id: TEST_PRIVACY_QUERY_ID,
            cycle_start_unix: TEST_PRIVACY_CYCLE_START,
            cycle_end_unix: TEST_PRIVACY_CYCLE_END,
            release_sequence: 1,
            release_record_digest: [0x98; 32],
        }
    }

    const fn next() -> Self {
        let cycle_seconds = TEST_PRIVACY_CYCLE_END - TEST_PRIVACY_CYCLE_START;
        Self {
            query_id: TEST_PRIVACY_QUERY_ID,
            cycle_start_unix: TEST_PRIVACY_CYCLE_END,
            cycle_end_unix: TEST_PRIVACY_CYCLE_END + cycle_seconds,
            release_sequence: 2,
            release_record_digest: [0xA8; 32],
        }
    }
}

#[derive(Clone, Copy)]
struct SampleFinalizedAnchorSpec {
    sequence: u64,
    release_id: [u8; 16],
    record_digest: [u8; 32],
    latest_publication_block_hash: Option<[u8; 32]>,
}

fn sample_privacy_publication_for(
    spec: SamplePrivacyReleaseSpec,
) -> (ModerationLedgerCyclePublicationV1, Vec<u8>) {
    let cycle_id = crate::privacy_aggregate_cycle_id(
        spec.query_id,
        spec.cycle_start_unix,
        spec.cycle_end_unix,
    );
    let aggregate = ModerationPrivacyAggregateV1 {
        version: MODERATION_PRIVACY_AGGREGATE_VERSION_V1,
        aggregate_id: format!("sfm4c-fenced-publication-{}", spec.release_sequence),
        window_start_unix: spec.cycle_start_unix,
        window_end_unix: spec.cycle_end_unix,
        generated_at_unix: spec.cycle_end_unix,
        population_label: "fenced-population".to_owned(),
        population_digest: [0x92; 32],
        privacy: ModerationPrivacyParametersV1 {
            version: MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
            mode: ModerationPrivacyModeV1::DifferentialPrivacyWithSuppression,
            epsilon_numerator: Some(4),
            epsilon_denominator: Some(5),
            delta_ppb: Some(0),
            per_subject_metric_cap: Some(1),
            suppression_threshold: Some(25),
        },
        noise_source: ModerationPrivacyNoiseSourceV1::ThresholdPrf(
            ModerationPrivacyThresholdPrfCommitmentV1 {
                commitment: [0x93; 32],
            },
        ),
        metrics: vec![ModerationPrivacyAggregateMetricV1 {
            key: "moderation_actions".to_owned(),
            value: 7,
            unit: "count".to_owned(),
        }],
        policy_digest: [0x94; 32],
        metadata: vec![ModerationLedgerMetadataV1 {
            key: "publisher".to_owned(),
            value: "fenced-runtime".to_owned(),
        }],
    };
    let publication = crate::NodeHandle::build_privacy_aggregate_publication(
        cycle_id,
        spec.cycle_start_unix,
        spec.cycle_end_unix,
        spec.cycle_end_unix,
        None,
        vec![aggregate],
    )
    .expect("build privacy publication");
    let encoded = norito::to_bytes(&publication).expect("encode privacy publication");
    (publication, encoded)
}

fn sample_privacy_publication() -> (ModerationLedgerCyclePublicationV1, Vec<u8>) {
    sample_privacy_publication_for(SamplePrivacyReleaseSpec::primary())
}

fn sample_privacy_authorization_for(
    spec: SamplePrivacyReleaseSpec,
    publication: &ModerationLedgerCyclePublicationV1,
    encoded: &[u8],
    fencing_token: u64,
    finalized_anchor: Option<SampleFinalizedAnchorSpec>,
) -> PrivacyPublicationAuthorizationV1 {
    let cycle_seconds = spec.cycle_end_unix - spec.cycle_start_unix;
    let window = crate::PrivacyAggregateCycleWindow {
        cycle_start_unix: spec.cycle_start_unix,
        cycle_end_unix: spec.cycle_end_unix,
        due_at_unix: spec.cycle_end_unix,
    };
    let scope = crate::TransparencyLeaderLeaseScopeV1::try_new(spec.query_id, window, [0x95; 32])
        .expect("privacy leader scope");
    assert_eq!(scope.cycle_id(), publication.block.cycle_id);
    let lease_binding = crate::TransparencyRuntimeProviderBindingV1::try_new(
        "hsm:transparency:leader-primary",
        1,
        [0x96; 32],
    )
    .expect("privacy leader provider binding");
    let mut lease_id = [0x97; 32];
    lease_id[..8].copy_from_slice(&fencing_token.to_le_bytes());
    let lease = crate::TransparencyLeaderLeaseGrantV1::try_new(
        lease_id,
        scope,
        fencing_token,
        spec.cycle_end_unix,
        spec.cycle_end_unix + 300,
        lease_binding,
    )
    .expect("privacy leader lease");
    let payload_digest = *blake3::hash(encoded).as_bytes();
    let block_hash = publication
        .block
        .block_hash()
        .expect("privacy publication block hash");
    let release = crate::transparency::PrivacyReleaseRecordV1 {
        sequence: spec.release_sequence,
        release_id: publication.block.cycle_id,
        query_id: spec.query_id,
        first_cycle_start_unix: spec.cycle_start_unix,
        cycle_seconds,
        publish_delay_seconds: 0,
        cycle_start_unix: spec.cycle_start_unix,
        cycle_end_unix: spec.cycle_end_unix,
        due_at_unix: spec.cycle_end_unix,
        private_source_digest: [0x99; 32],
        policy_digest: [0x94; 32],
        population_inventory_digest: [0x9A; 32],
        metric_schema_digest: [0x9B; 32],
        privacy: publication.privacy_aggregates[0].privacy,
        prf_request_binding: Some([0x9C; 32]),
        prf_commitment: Some([0x93; 32]),
        budget_charge_digest: None,
        publication_payload_digest: Some(payload_digest),
        published_aggregate_inventory_digest: Some([0x9D; 32]),
        previous_publication_block_hash: None,
        publication_block_hash: Some(block_hash),
        status: crate::transparency::PrivacyReleaseStatusV1::Published,
        previous_record_digest: None,
        record_digest: spec.release_record_digest,
    };
    let finalized_anchor = finalized_anchor.unwrap_or(SampleFinalizedAnchorSpec {
        sequence: spec.release_sequence,
        release_id: publication.block.cycle_id,
        record_digest: spec.release_record_digest,
        latest_publication_block_hash: Some(block_hash),
    });
    let anchor = crate::PrivacyReleaseAnchorHeadV1::try_from_parts(
        spec.query_id,
        finalized_anchor.sequence,
        finalized_anchor.release_id,
        finalized_anchor.record_digest,
        finalized_anchor.latest_publication_block_hash,
    )
    .expect("privacy finalized anchor");
    PrivacyPublicationAuthorizationV1::try_new(&lease, anchor, &release, payload_digest)
        .expect("privacy publication authorization")
}

fn sample_privacy_authorization(
    publication: &ModerationLedgerCyclePublicationV1,
    encoded: &[u8],
    fencing_token: u64,
) -> PrivacyPublicationAuthorizationV1 {
    sample_privacy_authorization_for(
        SamplePrivacyReleaseSpec::primary(),
        publication,
        encoded,
        fencing_token,
        None,
    )
}

fn sample_fenced_request(
    fencing_token: u64,
    expected_head: Option<FencedTransparencyTargetHeadV1>,
) -> FencedPrivacyPublicationRequestV1 {
    let (publication, encoded) = sample_privacy_publication();
    let authorization = sample_privacy_authorization(&publication, &encoded, fencing_token);
    FencedPrivacyPublicationRequestV1::try_new(
        authorization,
        &publication,
        encoded,
        expected_head,
        expected_head.map_or(0, |head| head.fencing_floor()),
    )
    .expect("fenced privacy request")
}

fn assert_no_privacy_publication_side_effects(root: &Path) {
    assert!(
        !root.join("transparency").exists(),
        "privacy artifacts must remain absent"
    );
    assert!(
        !root.join(GOVERNANCE_PUBLISH_INDEX_FILE).exists(),
        "publish index must remain absent"
    );
    assert!(
        !root.join(GOVERNANCE_RUNTIME_DAG_INDEX_FILE).exists(),
        "runtime DAG index must remain absent"
    );
    assert!(
        !fenced_privacy_head_cache_path(root).exists(),
        "authoritative-head cache must remain absent"
    );
}

struct CanonicalTempDir {
    _inner: TempDir,
    path: PathBuf,
}

impl CanonicalTempDir {
    fn path(&self) -> &Path {
        &self.path
    }
}

fn tempdir() -> std::io::Result<CanonicalTempDir> {
    let inner = tempfile::tempdir()?;
    let path = inner.path().canonicalize()?;
    Ok(CanonicalTempDir {
        _inner: inner,
        path,
    })
}

fn canonical_temp_path(dir: &CanonicalTempDir) -> PathBuf {
    dir.path().to_path_buf()
}

fn sample_settlement() -> (DealSettlementV1, Vec<u8>) {
    let deal_id = [0xAB; 32];
    let provider_id = [0xCD; 32];
    let client_id = [0xEF; 32];
    let mut ledger = DealLedgerSnapshotV1 {
        version: DEAL_LEDGER_VERSION_V1,
        snapshot_id: [0; 32],
        sequence: 1,
        previous_snapshot_id: None,
        deal_id,
        terms_digest: [0xA4; 32],
        provider_id,
        client_id,
        deal_start_epoch: 1_699_999_990,
        deal_end_epoch: 1_699_999_999,
        settlement_window_epochs: 10,
        window_start_epoch: 1_699_999_990,
        window_end_epoch: 1_700_000_000,
        provider_accrual: xor("0.5"),
        client_liability: xor("0.5"),
        micropayment_credit_generated: XorQuantity::zero(),
        micropayment_credit_applied: XorQuantity::zero(),
        micropayment_credit_carry: XorQuantity::zero(),
        client_debit: xor("0.5"),
        outstanding_liability: XorQuantity::zero(),
        bond_total: xor("1"),
        bond_locked: XorQuantity::zero(),
        bond_slashed: XorQuantity::zero(),
        bond_released: xor("1"),
        window_expected_charge: xor("0.5"),
        window_micropayment_generated: XorQuantity::zero(),
        window_micropayment_applied: XorQuantity::zero(),
        window_client_debit: xor("0.5"),
        window_bond_slashed: XorQuantity::zero(),
        window_bond_released: xor("1"),
        captured_at: 1_700_000_000,
    };
    ledger.snapshot_id = ledger.derive_snapshot_id().expect("ledger id");
    let mut settlement = DealSettlementV1 {
        version: DEAL_SETTLEMENT_VERSION_V1,
        settlement_id: [0; 32],
        deal_id,
        ledger,
        status: DealSettlementStatusV1::Completed,
        settled_at: 1_700_000_000,
        audit_notes: None,
    };
    settlement.settlement_id = settlement.derive_settlement_id().expect("settlement id");
    let encoded = norito::to_bytes(&settlement).expect("encode settlement");
    (settlement, encoded)
}

fn sample_por_challenge_publication() -> (PorChallengePublicationV1, Vec<u8>) {
    let manifest_digest = [0x41; 32];
    let provider_id = [0x42; 32];
    let epoch_id = 7;
    let drand_round = 11;
    let drand_randomness = [0x43; 32];
    let seed = derive_challenge_seed(&drand_randomness, None, &manifest_digest, epoch_id);
    let challenge = PorChallengeV1 {
        version: POR_CHALLENGE_VERSION_V1,
        challenge_id: derive_challenge_id(
            &seed,
            &manifest_digest,
            &provider_id,
            epoch_id,
            drand_round,
        ),
        manifest_digest,
        provider_id,
        epoch_id,
        drand_round,
        drand_randomness,
        drand_signature: [0x44; iroha_crypto::drand::DRAND_SIGNATURE_BYTES],
        vrf_output: None,
        vrf_proof: None,
        forced: true,
        chunking_profile: "sorafs.sf1@1.0.0".to_owned(),
        seed,
        sample_tier: 1,
        sample_count: 3,
        sample_indices: vec![5, 5, 9],
        issued_at: 1_800_000_000,
        deadline_at: 1_800_000_900,
    };
    let publication =
        PorChallengePublicationV1::try_new(challenge, 1).expect("challenge publication");
    let encoded = norito::to_bytes(&publication).expect("encode challenge publication");
    (publication, encoded)
}

fn sample_por_weekly_report() -> (PorWeeklyReportV1, Vec<u8>) {
    let report = PorWeeklyReportV1 {
        version: POR_WEEKLY_REPORT_VERSION_V1,
        cycle: PorReportIsoWeek {
            year: 2026,
            week: 30,
        },
        generated_at: 1_800_604_800,
        challenges_total: 3,
        challenges_verified: 2,
        challenges_failed: 1,
        forced_challenges: 1,
        repairs_enqueued: 1,
        repairs_completed: 1,
        mean_latency_ms: Some(75),
        p95_latency_ms: Some(120),
        slashing_events: Vec::new(),
        providers_missing_vrf: vec![[0x42; 32]],
        top_offenders: Vec::new(),
        notes: None,
    };
    report.validate().expect("weekly report");
    let encoded = norito::to_bytes(&report).expect("encode weekly report");
    (report, encoded)
}

fn sample_reputation_snapshot() -> (SignedReputationSnapshotV1, Vec<u8>) {
    let metrics = ReputationProviderMetricsV1 {
        version: REPUTATION_PROVIDER_METRICS_VERSION_V1,
        por_success_bps: 9_800,
        pdp_success_bps: 9_700,
        potr_success_bps: 9_600,
        latency_health_bps: 9_000,
        dispute_rate_bps: 100,
        token_violation_rate_bps: 50,
        repair_breach_rate_bps: 0,
    };
    let input = ReputationProviderInputV1 {
        version: REPUTATION_PROVIDER_INPUT_VERSION_V1,
        provider_id: "provider-a".to_string(),
        metrics,
        reserve_stage: ReputationReserveStageV1::Active,
        previous_score_bps: None,
        active_dispute: false,
        slashing_event: false,
    };
    let inputs = vec![input];
    let snapshot = build_reputation_snapshot(
        [0x42; 16],
        1_800_000_000,
        ReputationWeightsV1::default(),
        &inputs,
        None,
    )
    .expect("reputation snapshot");
    let scoring_evidence = ReputationScoringEvidenceV1 {
        version: REPUTATION_SCORING_EVIDENCE_VERSION_V1,
        provider_inputs: inputs,
        trust_edges: Vec::new(),
    };
    let mut envelope = SignedReputationSnapshotV1 {
        version: SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
        policy_digest: [0xA5; 32],
        snapshot,
        scoring_evidence_digest: scoring_evidence
            .canonical_digest()
            .expect("scoring evidence digest"),
        scoring_evidence,
        signatures: Vec::new(),
    };
    let signing_key = KeyPair::try_from_seed(vec![0x5A; 32], Algorithm::Ed25519)
        .expect("derive reputation signing key");
    let signature = IrohaSignature::try_new(
        signing_key.private_key(),
        &envelope.signing_digest().expect("signing digest"),
    )
    .expect("sign reputation snapshot");
    envelope.signatures.push(ReputationSnapshotSignatureV1 {
        signer_id: "council-1".to_owned(),
        signature: signature
            .payload()
            .try_into()
            .expect("Ed25519 signature is fixed-width"),
    });
    let encoded = envelope
        .canonical_bytes()
        .expect("encode signed reputation snapshot");
    (envelope, encoded)
}

fn sample_moderation_ballot_event() -> (SoraFsModerationBallotGovernanceEventV1, Vec<u8>) {
    let event = SoraFsModerationBallotGovernanceEventV1 {
        version: SORAFS_MODERATION_BALLOT_GOVERNANCE_EVENT_VERSION_V1,
        sequence: 6,
        kind: SoraFsModerationBallotGovernanceEventKindV1::BallotTallied,
        generated_at_unix_ms: 1_800_000_030_000,
        case_id: "case-42".to_string(),
        round_id: "round-1".to_string(),
        juror_id: None,
        committed_count: 2,
        revealed_count: 2,
        challenge_count: 0,
        tally: Some(SoraFsModerationBallotGovernanceTallyV1 {
            case_id: "case-42".to_string(),
            round_id: "round-1".to_string(),
            counts: SoraFsModerationVoteCountsV1 {
                uphold: 2,
                overturn: 0,
                modify: 0,
                escalate: 0,
            },
            votes_total: 2,
            quorum: 2,
            winning_choice: Some(SoraFsModerationVoteChoiceV1::Uphold),
            contested: false,
            tallied_at_unix_ms: 1_800_000_030_000,
        }),
        challenge: None,
    };
    let encoded = norito::to_bytes(&event).expect("encode moderation ballot event");
    (event, encoded)
}

fn sample_transparency_ledger_publication() -> (ModerationLedgerCyclePublicationV1, Vec<u8>) {
    use iroha_data_model::sorafs::transparency::{
        MODERATION_LEDGER_ENTRY_VERSION_V1, ModerationLedgerEntryKindV1, ModerationLedgerEntryV1,
        ModerationLedgerMetadataV1,
    };

    let cycle_id = *b"cycle-2026-wk-03";
    let entries = [
        ModerationLedgerEntryV1 {
            version: MODERATION_LEDGER_ENTRY_VERSION_V1,
            cycle_id,
            entry_id: [0x32; 16],
            sequence: 2,
            occurred_at_unix: 1_800_000_032,
            kind: ModerationLedgerEntryKindV1::GarEnforcementReceipt,
            subject: "gar-receipt-32".to_string(),
            subject_digest: [0x32; 32],
            payload_digest: [0x33; 32],
            summary_digest: [0x34; 32],
            policy_digest: Some([0x35; 32]),
            evidence_uris: vec!["sora://transparency/32".to_string()],
            metadata: vec![ModerationLedgerMetadataV1 {
                key: "source".to_string(),
                value: "gar".to_string(),
            }],
        },
        ModerationLedgerEntryV1 {
            version: MODERATION_LEDGER_ENTRY_VERSION_V1,
            cycle_id,
            entry_id: [0x31; 16],
            sequence: 1,
            occurred_at_unix: 1_800_000_031,
            kind: ModerationLedgerEntryKindV1::ModerationAction,
            subject: "moderation-case-31".to_string(),
            subject_digest: [0x31; 32],
            payload_digest: [0x32; 32],
            summary_digest: [0x33; 32],
            policy_digest: Some([0x34; 32]),
            evidence_uris: vec!["sora://transparency/31".to_string()],
            metadata: vec![ModerationLedgerMetadataV1 {
                key: "source".to_string(),
                value: "moderation".to_string(),
            }],
        },
    ];
    let publication = ModerationLedgerCyclePublicationV1::from_entries(
        cycle_id,
        1_800_000_000,
        1_800_604_800,
        1_800_604_801,
        None,
        &entries,
    )
    .expect("transparency ledger publication");
    let encoded = norito::to_bytes(&publication).expect("encode transparency ledger publication");
    (publication, encoded)
}

fn sample_proof_token_issuance() -> (ProofTokenIssuanceV1, Vec<u8>) {
    let issuance = ProofTokenIssuanceV1 {
        version: PROOF_TOKEN_ISSUANCE_VERSION_V1,
        token_id: [0x61; 16],
        issued_at_unix: 1_800_000_030,
        expires_at_unix: Some(1_800_086_430),
        moderation_action_code: 2,
        signer_key: [0x62; 32],
        token_blake3: [0x63; 32],
        blinded_digest: [0x64; 32],
        entry_ids: vec!["denylist/global".to_string(), "gar/policy/42".to_string()],
        evidence_digest: Some([0x65; 32]),
        policy_digest: Some([0x66; 32]),
        metadata: Vec::new(),
    };
    let encoded = norito::to_bytes(&issuance).expect("encode proof-token issuance");
    (issuance, encoded)
}

fn sample_appeal_finance_report() -> (SoraFsAppealFinanceReportV1, Vec<u8>) {
    let report = SoraFsAppealFinanceReportV1 {
        version: SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1,
        report_id: [0x42; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_031_000,
        appeal_finance_config_version: "baseline-v1".to_string(),
        evidence_bundle_digest: Some([0xA7; 32]),
        outcome: SoraFsAppealFinanceOutcomeV1::Overturn,
        deposit_xor: xor("420"),
        refund: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "refund-account".to_string(),
            amount_xor: xor("420"),
        },
        treasury: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "treasury-account".to_string(),
            amount_xor: xor("50"),
        },
        held: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "escrow-account".to_string(),
            amount_xor: xor("0"),
        },
        panel_size: 3,
        panel_reward_total_xor: xor("85"),
        rewards_paid_total_xor: xor("60"),
        rewards_forfeited_treasury_xor: xor("25"),
        juror_payouts: vec![
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-a".to_string(),
                stipend_xor: xor("25"),
                bonus_xor: xor("5"),
                total_xor: xor("30"),
            },
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-b".to_string(),
                stipend_xor: xor("25"),
                bonus_xor: xor("5"),
                total_xor: xor("30"),
            },
        ],
        no_show_juror_ids: vec!["juror-c".to_string()],
    };
    let encoded = norito::to_bytes(&report).expect("encode appeal finance report");
    (report, encoded)
}

fn sample_appeal_finance_weekly_rollup() -> (SoraFsAppealFinanceWeeklyRollupV1, Vec<u8>) {
    let (report, _) = sample_appeal_finance_report();
    let rollup = SoraFsAppealFinanceWeeklyRollupV1::from_reports(
        PorReportIsoWeek {
            year: 2026,
            week: 26,
        },
        1_800_000_100_000,
        &[report],
    )
    .expect("appeal finance weekly rollup");
    let encoded = norito::to_bytes(&rollup).expect("encode appeal finance weekly rollup");
    (rollup, encoded)
}

fn sample_appeal_finance_settlement_receipt() -> (SoraFsAppealFinanceSettlementReceiptV1, Vec<u8>) {
    let receipt = SoraFsAppealFinanceSettlementReceiptV1 {
        version: SORAFS_APPEAL_FINANCE_SETTLEMENT_RECEIPT_VERSION_V1,
        receipt_id: [0x52; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_032_000,
        finalized_block_height: 42,
        finalized_block_hash: [0x43; 32],
        appeal_finance_config_version: "baseline-v1".to_string(),
        appeal_finance_policy_digest: [0x44; 32],
        outcome: SoraFsAppealFinanceOutcomeV1::Frivolous,
        escrow_id_hex: "11".repeat(32),
        payer_account: "payer-account".to_string(),
        destination_account: "escrow-account".to_string(),
        release_authority_account: Some("release-authority".to_string()),
        submitted_step: "drawdown_non_refund".to_string(),
        required_authority: "release-authority".to_string(),
        amount_xor: xor("420"),
        tx_hash_hex: "22".repeat(32),
        reconciliation_digest_hex: "33".repeat(32),
        reconciliation_status: "settled".to_string(),
        observed_lifecycle_status: "drawn_down".to_string(),
        observed_remaining_xor: xor("0"),
        deposit_xor: xor("420"),
        refund_xor: xor("0"),
        treasury_xor: xor("210"),
        held_xor: xor("210"),
        panel_size: 7,
        configured_signer_count: 1,
    };
    let encoded = norito::to_bytes(&receipt).expect("encode appeal finance settlement receipt");
    (receipt, encoded)
}

#[test]
fn governance_car_queue_pending_count_tracks_unassembled_segments() {
    let mut assembled = JsonMap::new();
    assembled.insert("status".into(), JsonValue::from("assembled"));
    let mut pending = JsonMap::new();
    pending.insert("status".into(), JsonValue::from("pending"));
    let malformed = JsonValue::from("not-a-segment");

    assert_eq!(
        governance_car_queue_pending_count(&[
            JsonValue::Object(assembled),
            JsonValue::Object(pending),
            malformed,
        ]),
        2
    );
}

#[test]
fn governance_dag_head_age_seconds_saturates_for_future_heads() {
    assert_eq!(
        governance_dag_head_age_seconds(1_800_000_000, 1_800_000_045),
        45
    );
    assert_eq!(
        governance_dag_head_age_seconds(1_800_000_100, 1_800_000_045),
        0
    );
}

#[test]
fn governance_dag_head_generated_at_from_index_prefers_head_timestamp() {
    let mut index = JsonMap::new();
    assert_eq!(governance_dag_head_generated_at_from_index(&index), None);

    index.insert("generated_at".into(), JsonValue::from(1_800_000_000u64));
    assert_eq!(
        governance_dag_head_generated_at_from_index(&index),
        Some(1_800_000_000)
    );

    index.insert(
        "head_generated_at".into(),
        JsonValue::from(1_800_000_045u64),
    );
    assert_eq!(
        governance_dag_head_generated_at_from_index(&index),
        Some(1_800_000_045)
    );
}

#[test]
fn bounded_governance_state_reader_rejects_oversized_file() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("index.json");
    fs::write(&path, b"123456789").expect("write oversized state");

    let error = read_bounded_governance_state_file(&path, 8)
        .expect_err("oversized governance state must fail before allocation");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("exceeds 8 bytes"));
}

#[cfg(unix)]
#[test]
fn bounded_governance_state_reader_rejects_symlink() {
    let temp = tempdir().expect("tempdir");
    let target = temp.path().join("target.json");
    let path = temp.path().join("index.json");
    fs::write(&target, b"{}").expect("write target");
    std::os::unix::fs::symlink(&target, &path).expect("create index symlink");

    let error = read_bounded_governance_state_file(&path, 8)
        .expect_err("governance state symlink must fail closed");
    assert!(error.to_string().contains("must not be a symlink"));
}

#[cfg(unix)]
#[test]
fn bounded_governance_state_reader_rejects_hard_link() {
    let temp = tempdir().expect("tempdir");
    let target = temp.path().join("target.json");
    let path = temp.path().join("index.json");
    fs::write(&target, b"{}").expect("write target");
    fs::hard_link(&target, &path).expect("create index hard link");

    let error = read_bounded_governance_state_file(&path, 8)
        .expect_err("hard-linked governance state must fail closed");
    assert!(error.to_string().contains("exactly one hard link"));
}

struct TestRuntimeDagSigner {
    handle: String,
    publisher_peer_id: Vec<u8>,
    key_pair: KeyPair,
    public_key_override: Option<[u8; 32]>,
    qualification_revision: AtomicU64,
    qualification_reads: AtomicU64,
    drift_on_second_qualification_read: AtomicBool,
    qualification_error: Option<String>,
    drift_during_sign: AtomicBool,
    refuse_with: Option<String>,
    corrupt_signature: bool,
}

impl fmt::Debug for TestRuntimeDagSigner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TestRuntimeDagSigner")
            .field("handle", &self.handle)
            .field("publisher_peer_id", &self.publisher_peer_id)
            .finish_non_exhaustive()
    }
}

impl TestRuntimeDagSigner {
    fn new(handle: &str, publisher_peer_id: &[u8], seed: u8) -> Self {
        Self {
            handle: handle.to_owned(),
            publisher_peer_id: publisher_peer_id.to_vec(),
            key_pair: KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("derive test runtime DAG signer"),
            public_key_override: None,
            qualification_revision: AtomicU64::new(1),
            qualification_reads: AtomicU64::new(0),
            drift_on_second_qualification_read: AtomicBool::new(false),
            qualification_error: None,
            drift_during_sign: AtomicBool::new(false),
            refuse_with: None,
            corrupt_signature: false,
        }
    }

    fn public_key_bytes(&self) -> [u8; 32] {
        let (algorithm, bytes) = self
            .key_pair
            .public_key()
            .try_to_bytes()
            .expect("serialize test public key");
        assert_eq!(algorithm, Algorithm::Ed25519);
        bytes.try_into().expect("Ed25519 public key is fixed-width")
    }
}

impl GovernanceDagRuntimeSigner for TestRuntimeDagSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(&self) -> Result<GovernanceDagRuntimeProviderQualificationV1, String> {
        if let Some(error) = &self.qualification_error {
            return Err(error.clone());
        }
        let read_index = self.qualification_reads.fetch_add(1, Ordering::SeqCst);
        let revision = self.qualification_revision.load(Ordering::SeqCst);
        let revision = if self
            .drift_on_second_qualification_read
            .load(Ordering::SeqCst)
            && read_index == 1
        {
            revision.saturating_add(1)
        } else {
            revision
        };
        Ok(GovernanceDagRuntimeProviderQualificationV1::new(
            revision,
            TEST_RUNTIME_DAG_SIGNER_POLICY_DIGEST,
        ))
    }

    fn publisher_peer_id(&self) -> &[u8] {
        &self.publisher_peer_id
    }

    fn public_key(&self) -> [u8; 32] {
        self.public_key_override
            .unwrap_or_else(|| self.public_key_bytes())
    }

    fn sign(&self, payload: &[u8]) -> Result<[u8; 64], String> {
        if self.drift_during_sign.swap(false, Ordering::SeqCst) {
            self.qualification_revision.fetch_add(1, Ordering::SeqCst);
        }
        if let Some(error) = &self.refuse_with {
            return Err(error.clone());
        }
        let mut signature: [u8; 64] = IrohaSignature::try_new(self.key_pair.private_key(), payload)
            .expect("test runtime signer can sign")
            .payload()
            .try_into()
            .expect("Ed25519 signature is fixed-width");
        if self.corrupt_signature {
            signature[0] ^= 0x80;
        }
        Ok(signature)
    }
}

fn qualified_test_runtime_dag_signer(revision: u64, seed: u8) -> GovernanceRuntimeDagSigner {
    let peer_id = b"12D3KooWRuntimeDagPublisher".to_vec();
    let signer = Arc::new(TestRuntimeDagSigner::new(
        "pkcs11:governance-dag:primary",
        &peer_id,
        seed,
    ));
    signer
        .qualification_revision
        .store(revision, Ordering::SeqCst);
    let public_key = signer.public_key();
    GovernanceRuntimeDagSigner::try_new(
        "pkcs11:governance-dag:primary".to_owned(),
        peer_id,
        public_key,
        GovernanceDagRuntimeProviderQualificationV1::new(
            revision,
            TEST_RUNTIME_DAG_SIGNER_POLICY_DIGEST,
        ),
        signer,
    )
    .expect("qualify runtime DAG signer")
}

fn qualified_test_runtime_dag_checkpoint_store(
    store: Arc<TestRuntimeDagCheckpointStore>,
) -> GovernanceRuntimeDagCheckpointStore {
    GovernanceRuntimeDagCheckpointStore::try_new(
        TestRuntimeDagCheckpointStore::HANDLE.to_owned(),
        TestRuntimeDagCheckpointStore::qualification(),
        store,
    )
    .expect("qualify runtime DAG checkpoint store")
}

fn signed_runtime_publisher_with_store(
    root: &Path,
    store: Arc<TestRuntimeDagCheckpointStore>,
) -> FilesystemGovernancePublisher {
    FilesystemGovernancePublisher::try_new(root.to_path_buf())
        .expect("publisher")
        .with_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(1, 0x31),
            qualified_test_runtime_dag_checkpoint_store(store),
        )
        .expect("runtime DAG providers")
}

fn signed_runtime_publisher(root: &Path) -> FilesystemGovernancePublisher {
    signed_runtime_publisher_with_store(root, Arc::new(TestRuntimeDagCheckpointStore::default()))
}

fn runtime_index(root: &Path) -> JsonValue {
    let bytes =
        fs::read(root.join(GOVERNANCE_RUNTIME_DAG_INDEX_FILE)).expect("runtime index exists");
    norito::json::from_slice(&bytes).expect("runtime index parses")
}

fn assert_payload_kind_count(index: &JsonValue, payload_kind: &str, expected: usize) {
    assert_eq!(
        index
            .get("by_payload_kind")
            .and_then(|value| value.get(payload_kind))
            .and_then(JsonValue::as_array)
            .map(Vec::len),
        Some(expected)
    );
}

fn runtime_blocks_from_index(root: &Path, index: &JsonValue) -> Vec<GovernanceDagBlockV1> {
    index
        .get("blocks")
        .and_then(JsonValue::as_array)
        .expect("runtime blocks")
        .iter()
        .map(|entry| {
            let block_path = entry
                .get("block_path")
                .and_then(JsonValue::as_str)
                .expect("block path");
            let block_path = resolve_index_path(root, block_path).expect("resolve block path");
            let bytes = fs::read(block_path).expect("read runtime block");
            norito::decode_from_bytes(&bytes).expect("decode runtime block")
        })
        .collect()
}

fn assert_single_runtime_external(root: &Path, kind: &str, encoded: &[u8]) {
    let index = runtime_index(root);
    let blocks = runtime_blocks_from_index(root, &index);
    assert_eq!(blocks.len(), 1);
    match &blocks[0].node.payload {
        GovernanceLogPayloadV1::ExternalPayload(payload) => {
            payload.validate().expect("external payload validates");
            assert_eq!(payload.payload_kind, kind);
            assert_eq!(payload.encoded_payload, encoded);
            assert_eq!(payload.encoded_blake3, *blake3::hash(encoded).as_bytes());
        }
        other => panic!("expected external runtime payload, found {other:?}"),
    }
}

#[test]
fn filesystem_publisher_rejects_noncanonical_or_mismatched_payload_bytes() {
    let temp = tempdir().expect("tempdir");
    let publisher =
        FilesystemGovernancePublisher::try_new(temp.path().to_path_buf()).expect("publisher");
    let (settlement, canonical) = sample_settlement();

    let bare = settlement.encode();
    let error = publisher
        .publish_deal_settlement(&settlement, &bare)
        .expect_err("bare payload without a Norito header must fail");
    assert!(error.to_string().contains("canonical header-bearing"));

    let mut conflicting = settlement.clone();
    conflicting.audit_notes = Some("different typed payload".to_owned());
    let error = publisher
        .publish_deal_settlement(&conflicting, &canonical)
        .expect_err("typed payload and canonical bytes must match");
    assert!(error.to_string().contains("do not match"));
    assert!(
        !temp.path().join("settlements").exists(),
        "validation must fail before any governance artifact is written"
    );
}

#[test]
fn filesystem_publisher_rejects_semantically_invalid_payload_before_writes() {
    let temp = tempdir().expect("tempdir");
    let publisher =
        FilesystemGovernancePublisher::try_new(temp.path().to_path_buf()).expect("publisher");
    let (mut settlement, _) = sample_settlement();
    settlement.deal_id[0] ^= 0x80;
    let encoded = norito::to_bytes(&settlement).expect("encode invalid settlement");

    let error = publisher
        .publish_deal_settlement(&settlement, &encoded)
        .expect_err("ledger and settlement deal identifiers must match");
    assert!(error.to_string().contains("invalid deal settlement"));
    assert!(
        !temp.path().join("settlements").exists(),
        "semantic validation must fail before any governance artifact is written"
    );
}

#[test]
fn filesystem_publisher_writes_por_payloads_into_one_signed_canonical_chain() {
    let temp = tempdir().expect("tempdir");
    let publisher = signed_runtime_publisher(temp.path());
    let (publication, publication_encoded) = sample_por_challenge_publication();
    let (report, report_encoded) = sample_por_weekly_report();

    publisher
        .publish_por_challenge_publication(&publication, &publication_encoded)
        .expect("publish PoR challenge");
    publisher
        .publish_por_weekly_report(&report, &report_encoded)
        .expect("publish PoR weekly report");

    let challenge_path = temp
        .path()
        .join("por")
        .join("challenges")
        .join(format!("{:020}", publication.challenge.epoch_id))
        .join(hex::encode(publication.challenge.challenge_id))
        .with_extension("to");
    assert_eq!(
        fs::read(&challenge_path).expect("read canonical challenge publication"),
        publication_encoded
    );

    let report_digest = blake3::hash(&report_encoded).to_hex().to_string();
    let report_path = temp
        .path()
        .join("por")
        .join("reports")
        .join(format!(
            "{:04}-W{:02}_{:020}_{}",
            report.cycle.year,
            report.cycle.week,
            report.generated_at,
            &report_digest[..16],
        ))
        .with_extension("to");
    assert_eq!(
        fs::read(&report_path).expect("read canonical weekly report"),
        report_encoded
    );

    let index = runtime_index(temp.path());
    let blocks = runtime_blocks_from_index(temp.path(), &index);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[1].prev_block_cid, Some(blocks[0].block_cid.clone()));
    assert_eq!(
        blocks[1].node.prev_cid,
        Some(blocks[0].node.node_cid.clone())
    );
    assert_eq!(
        blocks[0].node.payload,
        GovernanceLogPayloadV1::PorChallengePublication(publication)
    );
    assert_eq!(
        blocks[1].node.payload,
        GovernanceLogPayloadV1::PorWeeklyReport(report)
    );
    let head_bytes =
        fs::read(runtime_dag_head_path(temp.path())).expect("read signed runtime head");
    let head: GovernanceDagHeadV1 =
        norito::decode_from_bytes(&head_bytes).expect("decode signed runtime head");
    validate_governance_dag_head_against_chain_v1(&head, &blocks)
        .expect("PoR runtime chain and head validate");
}

#[test]
fn filesystem_publisher_root_has_a_single_process_owner() {
    let temp = tempdir().expect("tempdir");
    let owner = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("acquire publisher root");

    let error = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect_err("a second publisher must not share mutable index state");
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert!(error.to_string().contains("already in use"));

    drop(owner);
    FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("publisher root ownership releases on drop");
}

#[test]
fn filesystem_publisher_restart_rejects_runtime_signer_revision_substitution() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    {
        let publisher =
            signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
        let (settlement, encoded) = sample_settlement();
        publisher
            .publish_deal_settlement(&settlement, &encoded)
            .expect("seed signed runtime DAG");
    }
    let index = runtime_index(temp.path());
    assert_eq!(
        index.get("signer_revision").and_then(JsonValue::as_u64),
        Some(1)
    );
    let expected_policy_digest = hex::encode(TEST_RUNTIME_DAG_SIGNER_POLICY_DIGEST);
    assert_eq!(
        index
            .get("signer_policy_digest_hex")
            .and_then(JsonValue::as_str),
        Some(expected_policy_digest.as_str())
    );

    let peer_id = b"12D3KooWRuntimeDagPublisher".to_vec();
    let provider = Arc::new(TestRuntimeDagSigner::new(
        "pkcs11:governance-dag:primary",
        &peer_id,
        0x31,
    ));
    provider.qualification_revision.store(2, Ordering::SeqCst);
    let signer = GovernanceRuntimeDagSigner::try_new(
        "pkcs11:governance-dag:primary".to_owned(),
        peer_id,
        provider.public_key(),
        GovernanceDagRuntimeProviderQualificationV1::new(2, TEST_RUNTIME_DAG_SIGNER_POLICY_DIGEST),
        provider,
    )
    .expect("qualify rotated runtime signer");
    let error = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("reopen publisher root")
        .with_qualified_runtime_dag_providers(
            signer,
            qualified_test_runtime_dag_checkpoint_store(checkpoint_store),
        )
        .expect_err("implicit signer revision rotation must fail startup");
    assert!(
        error.to_string().contains("malformed")
            || error.to_string().contains("another root or signer")
            || error.to_string().contains("provider binding")
    );
}

#[test]
fn filesystem_publisher_replays_authenticated_provider_transition_after_ambiguous_cas() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    let mut publisher =
        signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    let (settlement, encoded) = sample_settlement();
    publisher
        .publish_deal_settlement(&settlement, &encoded)
        .expect("seed signed runtime DAG");

    checkpoint_store
        .fail_after_next_checkpoint_cas
        .store(true, Ordering::SeqCst);
    let next_store = publisher
        .runtime_dag_checkpoint_store
        .as_ref()
        .expect("checkpoint store")
        .clone();
    let error = publisher
        .transition_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(2, 0x31),
            next_store,
        )
        .expect_err("ambiguous provider-transition checkpoint CAS must surface");
    assert!(error.to_string().contains("compare-and-swap failed"));
    drop(publisher);

    let recovered = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("reopen publisher")
        .with_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(2, 0x31),
            qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store)),
        )
        .expect("replay exact signed provider transition");
    let index = runtime_index(temp.path());
    assert_eq!(
        index.get("signer_revision").and_then(JsonValue::as_u64),
        Some(2)
    );
    let binding = runtime_dag_provider_binding(
        recovered
            .runtime_dag_signer
            .as_ref()
            .expect("recovered signer"),
        recovered
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("recovered store"),
    );
    let (_, summary) = read_runtime_dag_qualification_history(temp.path(), Some(&binding))
        .expect("read transition history")
        .expect("transition history exists");
    assert_eq!(summary.transition_generation, 1);
    assert_ne!(summary.transition_digest, [0; 32]);
    drop(recovered);
}

#[test]
fn filesystem_publisher_rotates_signing_keys_with_authenticated_authority_segments() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    let initial_signer = qualified_test_runtime_dag_signer(1, 0x31);
    let initial_public_key = initial_signer.public_key;
    let mut publisher = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("publisher")
        .with_qualified_runtime_dag_providers(
            initial_signer,
            qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store)),
        )
        .expect("initial runtime DAG providers");
    let (settlement, settlement_encoded) = sample_settlement();
    publisher
        .publish_deal_settlement(&settlement, &settlement_encoded)
        .expect("publish under the outgoing authority");

    let next_signer = qualified_test_runtime_dag_signer(2, 0x32);
    let next_public_key = next_signer.public_key;
    assert_ne!(initial_public_key, next_public_key);
    let next_store = publisher
        .runtime_dag_checkpoint_store
        .as_ref()
        .expect("checkpoint store")
        .clone();
    publisher
        .transition_qualified_runtime_dag_providers(next_signer, next_store)
        .expect("rotate to a distinct authenticated signing key");

    let current_signer = publisher
        .runtime_dag_signer
        .as_ref()
        .expect("rotated signer");
    let current_store = publisher
        .runtime_dag_checkpoint_store
        .as_ref()
        .expect("rotated checkpoint store");
    validate_existing_runtime_dag_root(temp.path(), current_signer, current_store)
        .expect("an outgoing-signed tip remains valid until the incoming key appends");
    let current_binding = runtime_dag_provider_binding(current_signer, current_store);
    let lineage = runtime_dag_authority_lineage(temp.path(), &current_binding)
        .expect("read authenticated authority lineage");
    assert_eq!(lineage.segments.len(), 2);
    assert_eq!(lineage.transitions.len(), 1);
    assert_eq!(lineage.segments[0].activation_block_count, 0);
    assert_eq!(lineage.segments[0].revision, 1);
    assert_eq!(
        lineage.segments[0].binding.publisher_public_key,
        initial_public_key
    );
    assert_eq!(lineage.segments[1].activation_block_count, 1);
    assert_eq!(lineage.segments[1].revision, 2);
    assert_eq!(
        lineage.segments[1].binding.publisher_public_key,
        next_public_key
    );
    validate_runtime_dag_qualification_transition(
        &lineage.transitions[0],
        runtime_dag_producer_root_digest(temp.path()).expect("root digest"),
    )
    .expect("both continuity signatures authenticate the key transition");

    let (publication, publication_encoded) = sample_por_challenge_publication();
    publisher
        .publish_por_challenge_publication(&publication, &publication_encoded)
        .expect("publish under the incoming authority");
    let index = runtime_index(temp.path());
    let blocks = runtime_blocks_from_index(temp.path(), &index);
    assert_eq!(blocks.len(), 2);
    assert_eq!(
        blocks[0].block_signature.public_key,
        initial_public_key.to_vec()
    );
    assert_eq!(
        blocks[1].block_signature.public_key,
        next_public_key.to_vec()
    );
    let head_bytes =
        fs::read(runtime_dag_head_path(temp.path())).expect("read rotated signed head");
    let head: GovernanceDagHeadV1 =
        norito::decode_from_bytes(&head_bytes).expect("decode rotated signed head");
    assert_eq!(head.head_signature.public_key, next_public_key.to_vec());
    validate_existing_runtime_dag_root(temp.path(), current_signer, current_store)
        .expect("segmented chain validates after the incoming key appends");
    drop(publisher);

    let recovered = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("reopen publisher after key rotation")
        .with_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(2, 0x32),
            qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store)),
        )
        .expect("recover using only the current runtime providers");
    validate_existing_runtime_dag_root(
        temp.path(),
        recovered
            .runtime_dag_signer
            .as_ref()
            .expect("recovered signer"),
        recovered
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("recovered checkpoint store"),
    )
    .expect("bounded recovery authenticates every historical signer segment");
}

#[test]
fn qualification_compaction_seals_archive_before_prune_and_recovers_idempotently() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    let mut publisher =
        signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    let (settlement, encoded) = sample_settlement();
    publisher
        .publish_deal_settlement(&settlement, &encoded)
        .expect("seed signed runtime DAG");
    for revision in 2..=4 {
        let next_store = publisher
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("checkpoint store")
            .clone();
        publisher
            .transition_qualified_runtime_dag_providers(
                qualified_test_runtime_dag_signer(revision, 0x31),
                next_store,
            )
            .expect("append provider transition");
    }

    checkpoint_store
        .fail_before_next_checkpoint_cas
        .store(true, Ordering::SeqCst);
    let error = publisher
        .compact_runtime_dag_qualification_history(1)
        .expect_err("archive checkpoint refusal must surface after durable archive install");
    assert!(error.to_string().contains("compare-and-swap failed"));
    drop(publisher);

    let mut recovered = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("reopen publisher")
        .with_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(4, 0x31),
            qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store)),
        )
        .expect("finish archive prune from sealed checkpoint");
    let binding = runtime_dag_provider_binding(
        recovered
            .runtime_dag_signer
            .as_ref()
            .expect("recovered signer"),
        recovered
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("recovered store"),
    );
    let (history, summary) = read_runtime_dag_qualification_history(temp.path(), Some(&binding))
        .expect("read compacted history")
        .expect("compacted history exists");
    assert_eq!(history.transitions.len(), 1);
    assert_eq!(history.archived_through_generation, 2);
    assert_eq!(summary.transition_generation, 3);
    assert_eq!(summary.archive_generation, 1);
    assert_ne!(summary.archive_digest, [0; 32]);
    let archive_path = runtime_dag_qualification_archive_path(
        temp.path(),
        summary.archive_generation,
        summary.archive_digest,
    );
    fs::remove_file(digest_sidecar_path_for(&archive_path))
        .expect("simulate crash before archive sidecar install");
    let archive = read_runtime_dag_qualification_archive(
        temp.path(),
        summary.archive_generation,
        summary.archive_digest,
        history.root_digest,
    )
    .expect("read signed qualification archive");
    assert!(
        digest_sidecar_path_for(&archive_path).is_file(),
        "authenticated archive replay restores its missing sidecar"
    );
    let mut tampered_archive = archive;
    tampered_archive.signature[0] ^= 0x80;
    assert!(
        validate_runtime_dag_qualification_archive(&tampered_archive, history.root_digest,)
            .is_err()
    );
    assert_eq!(
        recovered
            .compact_runtime_dag_qualification_history(1)
            .expect("idempotent compaction replay"),
        0
    );
    for revision in 5..=6 {
        let next_store = recovered
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("checkpoint store")
            .clone();
        recovered
            .transition_qualified_runtime_dag_providers(
                qualified_test_runtime_dag_signer(revision, 0x31),
                next_store,
            )
            .expect("append post-archive provider transition");
    }
    checkpoint_store
        .fail_after_next_checkpoint_cas
        .store(true, Ordering::SeqCst);
    let error = recovered
        .compact_runtime_dag_qualification_history(1)
        .expect_err("ambiguous post-CAS archive checkpoint response must surface");
    assert!(error.to_string().contains("compare-and-swap failed"));
    drop(recovered);

    let recovered = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("reopen publisher after post-CAS crash")
        .with_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(6, 0x31),
            qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store)),
        )
        .expect("finish post-CAS archive prune");
    let binding = runtime_dag_provider_binding(
        recovered
            .runtime_dag_signer
            .as_ref()
            .expect("recovered signer"),
        recovered
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("recovered store"),
    );
    let (history, summary) = read_runtime_dag_qualification_history(temp.path(), Some(&binding))
        .expect("read twice-compacted history")
        .expect("twice-compacted history exists");
    assert_eq!(history.transitions.len(), 1);
    assert_eq!(summary.transition_generation, 5);
    assert_eq!(summary.archive_generation, 2);
    assert_eq!(
        recovered
            .compact_runtime_dag_qualification_history(1)
            .expect("second idempotent compaction replay"),
        0
    );
    drop(recovered);
}

#[test]
fn qualification_history_rejects_tamper_fork_duplicate_rollback_and_bad_bytes() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    let mut publisher =
        signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    let (settlement, encoded) = sample_settlement();
    publisher
        .publish_deal_settlement(&settlement, &encoded)
        .expect("seed signed runtime DAG");
    for revision in 2..=4 {
        let next_store = publisher
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("checkpoint store")
            .clone();
        publisher
            .transition_qualified_runtime_dag_providers(
                qualified_test_runtime_dag_signer(revision, 0x31),
                next_store,
            )
            .expect("append provider transition");
    }
    let binding = runtime_dag_provider_binding(
        publisher
            .runtime_dag_signer
            .as_ref()
            .expect("current signer"),
        publisher
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("current store"),
    );
    let (history, _) = read_runtime_dag_qualification_history(temp.path(), Some(&binding))
        .expect("read qualification history")
        .expect("qualification history exists");
    assert_eq!(history.transitions.len(), 3);
    let history_path = runtime_dag_qualification_history_path(temp.path());
    fs::remove_file(digest_sidecar_path_for(&history_path))
        .expect("simulate crash before history sidecar install");
    read_runtime_dag_qualification_history(temp.path(), Some(&binding))
        .expect("replay signed history with a missing sidecar")
        .expect("signed history remains present");
    assert!(
        digest_sidecar_path_for(&history_path).is_file(),
        "authenticated history replay restores its missing sidecar"
    );

    let mut tampered = history.clone();
    tampered.transitions[1].key_transition.incoming_signature[0] ^= 0x80;
    assert!(
        validate_runtime_dag_qualification_history(temp.path(), &tampered, Some(&binding), None,)
            .is_err()
    );

    let mut outgoing_tampered = history.clone();
    outgoing_tampered.transitions[1]
        .key_transition
        .outgoing_signature[0] ^= 0x80;
    assert!(
        validate_runtime_dag_qualification_history(
            temp.path(),
            &outgoing_tampered,
            Some(&binding),
            None,
        )
        .is_err()
    );

    let mut segment_revision_rollback = history.clone();
    let outgoing_revision = segment_revision_rollback.transitions[1]
        .key_transition
        .outgoing_segment_revision;
    segment_revision_rollback.transitions[1]
        .key_transition
        .incoming_segment_revision = outgoing_revision;
    assert!(
        validate_runtime_dag_qualification_history(
            temp.path(),
            &segment_revision_rollback,
            Some(&binding),
            None,
        )
        .is_err()
    );

    let mut replayed_envelope = history.clone();
    replayed_envelope.transitions[1].key_transition =
        replayed_envelope.transitions[0].key_transition.clone();
    assert!(
        validate_runtime_dag_qualification_history(
            temp.path(),
            &replayed_envelope,
            Some(&binding),
            None,
        )
        .is_err()
    );

    let mut forked = history.clone();
    forked.transitions.swap(1, 2);
    assert!(
        validate_runtime_dag_qualification_history(temp.path(), &forked, Some(&binding), None,)
            .is_err()
    );

    let mut duplicated = history.clone();
    duplicated
        .transitions
        .insert(1, duplicated.transitions[0].clone());
    assert!(
        validate_runtime_dag_qualification_history(temp.path(), &duplicated, Some(&binding), None,)
            .is_err()
    );

    let mut rolled_back = history.clone();
    rolled_back.transitions.pop();
    assert!(
        validate_runtime_dag_qualification_history(
            temp.path(),
            &rolled_back,
            Some(&binding),
            None,
        )
        .is_err()
    );

    let mut substituted = history.clone();
    substituted.transitions[2].body.next.signer_revision += 1;
    assert!(
        validate_runtime_dag_qualification_history(
            temp.path(),
            &substituted,
            Some(&binding),
            None,
        )
        .is_err()
    );

    let bytes = norito::to_bytes(&history).expect("encode canonical history");
    assert!(
        decode_canonical_runtime_dag::<RuntimeDagQualificationHistoryV1>(
            &bytes[..bytes.len() - 1],
            "truncated qualification history",
        )
        .is_err()
    );
    let mut trailing = bytes;
    trailing.push(0);
    assert!(
        decode_canonical_runtime_dag::<RuntimeDagQualificationHistoryV1>(
            &trailing,
            "qualification history with trailing bytes",
        )
        .is_err()
    );
}

#[test]
fn filesystem_publisher_recovers_all_atomic_temp_boundaries_from_sealed_intent() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    checkpoint_store
        .fail_after_next_intent_cas
        .store(true, Ordering::SeqCst);
    {
        let publisher =
            signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
        let (settlement, encoded) = sample_settlement();
        let error = publisher
            .publish_deal_settlement(&settlement, &encoded)
            .expect_err("ambiguous intent CAS response must surface");
        assert!(error.to_string().contains("compare-and-swap failed"));
    }

    let intent_record = checkpoint_store
        .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
        .expect("load sealed producer intent")
        .expect("ambiguous CAS retained producer intent");
    let intent: RuntimeDagProducerPublishIntentV1 =
        norito::decode_from_bytes(&intent_record.payload).expect("decode producer intent");
    let block_path = runtime_dag_producer_block_path_from_intent(temp.path(), &intent)
        .expect("resolve intent block path");
    let head_path = runtime_dag_head_path(temp.path());
    let index_path = temp.path().join(GOVERNANCE_RUNTIME_DAG_INDEX_FILE);
    let mut stale_temps = Vec::new();
    for (target_index, target) in [&block_path, &head_path, &index_path]
        .into_iter()
        .flat_map(|target| [target.clone(), digest_sidecar_path_for(target)])
        .enumerate()
    {
        fs::create_dir_all(target.parent().expect("transaction target parent"))
            .expect("create transaction target parent");
        let stale = temp_path_for_atomic(
            &target,
            40_000 + u32::try_from(target_index).expect("small target index"),
            u64::try_from(target_index).expect("small target index"),
        );
        fs::write(&stale, b"crash-before-rename").expect("seed stale atomic temp");
        stale_temps.push(stale);
    }

    let publisher = signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    for stale in stale_temps {
        assert!(
            !stale.exists(),
            "sealed recovery must remove only its exact stale transaction temp"
        );
    }
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("reload producer intent")
            .is_none()
    );
    let index = runtime_index(temp.path());
    assert_eq!(
        index.get("block_count").and_then(JsonValue::as_u64),
        Some(1)
    );
    drop(publisher);
}

#[test]
fn filesystem_publisher_reconstructs_each_missing_transaction_boundary() {
    for missing_boundary in 0..6 {
        let temp = tempdir().expect("tempdir");
        let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
        let publisher =
            signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
        let (first, first_encoded) = sample_settlement();
        publisher
            .publish_deal_settlement(&first, &first_encoded)
            .expect("seed predecessor runtime DAG block");

        let mut successor = first;
        successor.deal_id = [0x42; 32];
        successor.ledger.deal_id = successor.deal_id;
        successor.ledger.snapshot_id = successor
            .ledger
            .derive_snapshot_id()
            .expect("reseal successor ledger snapshot");
        successor.settlement_id = successor
            .derive_settlement_id()
            .expect("reseal successor settlement");
        let successor_encoded = norito::to_bytes(&successor).expect("encode successor settlement");
        checkpoint_store
            .fail_after_next_intent_cas
            .store(true, Ordering::SeqCst);
        publisher
            .publish_deal_settlement(&successor, &successor_encoded)
            .expect_err("retain sealed successor intent before filesystem apply");

        let intent_record = checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("load retained producer intent")
            .expect("producer intent exists");
        let intent: RuntimeDagProducerPublishIntentV1 =
            norito::decode_from_bytes(&intent_record.payload).expect("decode producer intent");
        let staged = load_runtime_dag_producer_staged_transaction(
            temp.path(),
            publisher.root_guard(),
            &intent,
        )
        .expect("load exact staged transaction");
        let signer = publisher
            .runtime_dag_signer
            .as_ref()
            .expect("test publisher signer");
        let store = publisher
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("test publisher checkpoint store");
        let previous_record = store
            .load(GovernanceDagSealedStateSlot::ProducerCheckpoint)
            .expect("load predecessor checkpoint")
            .expect("predecessor checkpoint exists");
        let previous = decode_runtime_dag_producer_checkpoint_record(
            &previous_record,
            temp.path(),
            signer,
            store,
        )
        .expect("decode predecessor checkpoint");
        validate_runtime_dag_producer_intent_successor(
            temp.path(),
            signer,
            &intent,
            &staged,
            Some(&previous),
        )
        .expect("authenticate successor before applying it");
        apply_runtime_dag_producer_intent(
            temp.path(),
            &publisher.root_guard,
            signer,
            store,
            &intent,
            &staged,
            Some(&previous),
        )
        .expect("materialize all successor transaction files without checkpoint CAS");

        let block_path = runtime_dag_producer_block_path_from_intent(temp.path(), &intent)
            .expect("resolve successor block path");
        let head_path = runtime_dag_head_path(temp.path());
        let index_path = temp.path().join(GOVERNANCE_RUNTIME_DAG_INDEX_FILE);
        let boundaries = [
            block_path.clone(),
            digest_sidecar_path_for(&block_path),
            head_path.clone(),
            digest_sidecar_path_for(&head_path),
            index_path.clone(),
            digest_sidecar_path_for(&index_path),
        ];
        let missing = boundaries
            .get(missing_boundary)
            .expect("six transaction boundaries");
        fs::remove_file(missing).expect("simulate lost renamed transaction boundary");
        drop(publisher);

        let recovered =
            signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
        assert!(
            missing.is_file(),
            "sealed recovery did not reconstruct boundary {missing_boundary}: {}",
            missing.display()
        );
        for primary in [&block_path, &head_path, &index_path] {
            let max_bytes = if primary == &block_path {
                GOVERNANCE_RUNTIME_DAG_BLOCK_MAX_BYTES
            } else {
                GOVERNANCE_MUTABLE_INDEX_MAX_BYTES
            };
            let bytes = read_bounded_governance_state_file(primary, max_bytes)
                .expect("read reconstructed primary");
            verify_digest_sidecar(primary, &bytes)
                .expect("reconstructed primary has its exact digest sidecar");
        }
        assert!(
            checkpoint_store
                .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
                .expect("reload producer intent")
                .is_none()
        );
        assert_eq!(
            runtime_index(temp.path())
                .get("block_count")
                .and_then(JsonValue::as_u64),
            Some(2)
        );
        drop(recovered);
    }
}

#[test]
fn filesystem_publisher_clamps_clock_regression_before_sealing_and_recovers() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    let publisher = signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    let (first, first_encoded) = sample_settlement();
    publisher
        .publish_deal_settlement(&first, &first_encoded)
        .expect("seed predecessor runtime DAG block");
    let predecessor_timestamp = runtime_index(temp.path())
        .get("head_generated_at")
        .and_then(JsonValue::as_u64)
        .expect("predecessor head timestamp");
    publisher.set_runtime_dag_observed_timestamp_for_test(predecessor_timestamp.saturating_sub(1));

    let mut successor = first;
    successor.deal_id = [0x43; 32];
    successor.ledger.deal_id = successor.deal_id;
    successor.ledger.snapshot_id = successor
        .ledger
        .derive_snapshot_id()
        .expect("reseal successor ledger snapshot");
    successor.settlement_id = successor
        .derive_settlement_id()
        .expect("reseal successor settlement");
    let successor_encoded = norito::to_bytes(&successor).expect("encode successor settlement");
    checkpoint_store
        .fail_after_next_intent_cas
        .store(true, Ordering::SeqCst);
    publisher
        .publish_deal_settlement(&successor, &successor_encoded)
        .expect_err("retain the monotonically timestamped successor intent");
    let intent_record = checkpoint_store
        .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
        .expect("load retained producer intent")
        .expect("producer intent exists");
    let intent: RuntimeDagProducerPublishIntentV1 =
        norito::decode_from_bytes(&intent_record.payload).expect("decode producer intent");
    let staged =
        load_runtime_dag_producer_staged_transaction(temp.path(), publisher.root_guard(), &intent)
            .expect("load staged clock-regression successor");
    let block: GovernanceDagBlockV1 =
        decode_canonical_runtime_dag(&staged.block_bytes, "clock-regression successor block")
            .expect("decode successor block");
    assert_eq!(block.timestamp, predecessor_timestamp);
    assert_eq!(block.node.timestamp, predecessor_timestamp);
    drop(publisher);

    let recovered = signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("reload producer intent")
            .is_none(),
        "restart must complete the clamped successor rather than wedge on timestamp regression"
    );
    assert_eq!(
        runtime_index(temp.path())
            .get("block_count")
            .and_then(JsonValue::as_u64),
        Some(2)
    );
    drop(recovered);
}

#[test]
fn filesystem_publisher_recovers_checkpoint_cas_applied_response_error() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    checkpoint_store
        .fail_after_next_checkpoint_cas
        .store(true, Ordering::SeqCst);
    {
        let publisher =
            signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
        let (settlement, encoded) = sample_settlement();
        let error = publisher
            .publish_deal_settlement(&settlement, &encoded)
            .expect_err("ambiguous checkpoint CAS response must surface");
        assert!(error.to_string().contains("compare-and-swap failed"));
    }
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("load retained producer intent")
            .is_some()
    );
    fs::remove_dir_all(
        temp.path()
            .join(GOVERNANCE_RUNTIME_DAG_PRODUCER_STAGING_DIR),
    )
    .expect("simulate loss of staging bytes after committed checkpoint CAS");

    let publisher = signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("reload producer intent")
            .is_none(),
        "restart must authenticate the committed target and delete its retained intent"
    );
    let index = runtime_index(temp.path());
    assert_eq!(
        index.get("block_count").and_then(JsonValue::as_u64),
        Some(1)
    );
    drop(publisher);
}

#[test]
fn runtime_dag_producer_bounds_accept_exact_limits_and_reject_successors() {
    let mutable_limit = GOVERNANCE_MUTABLE_INDEX_MAX_BYTES;
    let block_limit = GOVERNANCE_RUNTIME_DAG_BLOCK_MAX_BYTES;
    validate_runtime_dag_producer_file_lengths(block_limit, mutable_limit, mutable_limit)
        .expect("exact per-file limits are accepted");
    assert!(
        validate_runtime_dag_producer_file_lengths(block_limit + 1, 1, 1).is_err(),
        "block limit + 1 must fail before sealing"
    );
    assert!(
        validate_runtime_dag_producer_file_lengths(1, mutable_limit + 1, 1).is_err(),
        "head limit + 1 must fail before sealing"
    );
    assert!(
        validate_runtime_dag_producer_file_lengths(1, 1, mutable_limit + 1).is_err(),
        "index limit + 1 must fail before sealing"
    );
    assert!(
        GOVERNANCE_RUNTIME_DAG_BLOCK_MAX_BYTES > GOVERNANCE_RUNTIME_DAG_SOURCE_PAYLOAD_MAX_BYTES
    );
    validate_runtime_dag_producer_entry_count(
        GOVERNANCE_RUNTIME_DAG_ENTRY_HARD_CAP_V1,
        u64::try_from(GOVERNANCE_RUNTIME_DAG_ENTRY_HARD_CAP_V1).expect("entry cap fits u64"),
    )
    .expect("exact entry cap is accepted");
    assert!(
        validate_runtime_dag_producer_entry_count(
            GOVERNANCE_RUNTIME_DAG_ENTRY_HARD_CAP_V1 + 1,
            u64::try_from(GOVERNANCE_RUNTIME_DAG_ENTRY_HARD_CAP_V1 + 1)
                .expect("entry cap successor fits u64"),
        )
        .is_err(),
        "entry cap + 1 must fail before sealing"
    );
    let mut total = GOVERNANCE_RUNTIME_DAG_TOTAL_BYTES_HARD_CAP_V1 - 1;
    add_runtime_dag_audit_bytes(&mut total, 1).expect("exact root byte cap is accepted");
    assert!(
        add_runtime_dag_audit_bytes(&mut total, 1).is_err(),
        "root byte cap + 1 must fail before sealing"
    );
    assert_eq!(
        governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::ProducerCheckpoint,
        ),
        64 * 1024
    );
    assert_eq!(
        governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::ProducerPublishIntent,
        ),
        64 * 1024
    );
    assert_eq!(
        governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::IpfsRequestReplay,
        ),
        256 * 1024
    );
    assert_eq!(
        governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::SignedHeadRequestReplay,
        ),
        256 * 1024
    );
    assert!(
        governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::ProducerPublishIntent,
        ) < governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::PublishIntent,
        ),
        "the digest-only producer intent must retain its small independent ceiling"
    );
    assert!(
        governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::ProducerCheckpoint,
        ) < governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::Checkpoint,
        ),
        "the bounded producer checkpoint must retain its small independent ceiling"
    );
}

#[test]
fn runtime_dag_producer_intent_is_digest_only_and_stage_tamper_fails_closed() {
    let temp = tempdir().expect("tempdir");
    let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
    checkpoint_store
        .fail_after_next_intent_cas
        .store(true, Ordering::SeqCst);
    {
        let publisher =
            signed_runtime_publisher_with_store(temp.path(), Arc::clone(&checkpoint_store));
        let (settlement, encoded) = sample_settlement();
        publisher
            .publish_deal_settlement(&settlement, &encoded)
            .expect_err("retain the digest-only producer intent");
    }
    let intent_record = checkpoint_store
        .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
        .expect("load retained producer intent")
        .expect("producer intent exists");
    assert!(
        intent_record.payload.len()
            <= governance_dag_sealed_state_payload_max_bytes_v1(
                GovernanceDagSealedStateSlot::ProducerPublishIntent,
            )
    );
    let intent: RuntimeDagProducerPublishIntentV1 =
        norito::decode_from_bytes(&intent_record.payload).expect("decode digest-only intent");
    let root_guard =
        GovernanceFilesystemRootGuard::capture_writer(temp.path()).expect("retain producer root");
    let staged = load_runtime_dag_producer_staged_transaction(temp.path(), &root_guard, &intent)
        .expect("authenticate the durable staged transaction");
    assert_eq!(
        intent.index.byte_len,
        u64::try_from(staged.index_bytes.len()).expect("staged index length fits u64")
    );

    let index_path = runtime_dag_producer_staging_paths(temp.path())[2].clone();
    let mut substituted = staged.index_bytes;
    substituted[0] ^= 0x80;
    fs::write(&index_path, &substituted).expect("substitute staged index");
    write_digest_sidecar(&root_guard, &index_path, &substituted)
        .expect("refresh only the unauthenticated sidecar");

    let error = FilesystemGovernancePublisher::try_new(temp.path().to_path_buf())
        .expect("reopen publisher root")
        .with_qualified_runtime_dag_providers(
            qualified_test_runtime_dag_signer(1, 0x31),
            qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store)),
        )
        .expect_err("staged index substitution must fail closed");
    assert!(error.to_string().contains("staged index is substituted"));
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("reload retained producer intent")
            .is_some(),
        "a failed staged readback must not erase the recovery intent"
    );
}

#[test]
fn runtime_dag_checkpoint_wrapper_rejects_oversized_producer_records() {
    for slot in [
        GovernanceDagSealedStateSlot::ProducerCheckpoint,
        GovernanceDagSealedStateSlot::ProducerPublishIntent,
    ] {
        let checkpoint_store = Arc::new(TestRuntimeDagCheckpointStore::default());
        let oversized_payload =
            vec![0xA5; governance_dag_sealed_state_payload_max_bytes_v1(slot) + 1];
        let record = GovernanceDagSealedStateRecord::new(slot, 1, oversized_payload);
        let mut state = checkpoint_store
            .state
            .lock()
            .expect("lock test checkpoint store");
        state.records[TestRuntimeDagCheckpointStore::slot_index(slot)] = Some(record);
        drop(state);
        let qualified = qualified_test_runtime_dag_checkpoint_store(Arc::clone(&checkpoint_store));
        let error = qualified
            .load(slot)
            .expect_err("oversized producer record must fail before canonical decode");
        assert!(error.to_string().contains("oversized record"));
    }
}

#[test]
fn runtime_dag_staging_root_is_created_through_the_retained_root() {
    let temp = tempdir().expect("tempdir");
    let publisher =
        FilesystemGovernancePublisher::try_new(temp.path().to_path_buf()).expect("publisher");
    ensure_runtime_dag_producer_staging_root(temp.path(), publisher.root_guard())
        .expect("create and synchronize the producer staging root");
    publisher
        .root_guard()
        .rooted_directory()
        .open_directory(OsStr::new(GOVERNANCE_RUNTIME_DAG_PRODUCER_STAGING_DIR))
        .expect("staging root remains bound below the retained producer root");
}

#[test]
fn runtime_dag_payload_preflight_counts_without_allocating_dummy_envelopes() {
    let (settlement, encoded) = sample_settlement();
    let payload = GovernanceLogPayloadV1::DealSettlement(Box::new(settlement));

    assert_eq!(
        canonical_runtime_source_payload_len(&payload).expect("count canonical source"),
        encoded.len()
    );
    preflight_runtime_signed_dag_payload(&payload, encoded.len())
        .expect("small canonical payload fits every runtime DAG envelope");
    assert!(
        preflight_runtime_signed_dag_payload(&payload, encoded.len().saturating_add(1)).is_err(),
        "source-length substitution must fail before publication"
    );
}

#[test]
fn runtime_dag_audit_rejects_substituted_generated_at_with_fresh_sidecar() {
    let temp = tempdir().expect("tempdir");
    let publisher = signed_runtime_publisher(temp.path());
    let (settlement, encoded) = sample_settlement();
    publisher
        .publish_deal_settlement(&settlement, &encoded)
        .expect("seed signed runtime DAG");
    let index_path = temp.path().join(GOVERNANCE_RUNTIME_DAG_INDEX_FILE);
    let mut index = runtime_index(temp.path());
    let head_generated_at = index
        .get("head_generated_at")
        .and_then(JsonValue::as_u64)
        .expect("head timestamp");
    index.as_object_mut().expect("runtime index object").insert(
        "generated_at".to_owned(),
        JsonValue::from(head_generated_at.saturating_add(1)),
    );
    let bytes = json::to_json_pretty(&index)
        .expect("encode tampered runtime index")
        .into_bytes();
    fs::write(&index_path, &bytes).expect("replace runtime index");
    write_digest_sidecar(publisher.root_guard(), &index_path, &bytes)
        .expect("replace index sidecar");

    let error = validate_existing_runtime_dag_root(
        temp.path(),
        publisher
            .runtime_dag_signer
            .as_ref()
            .expect("signed publisher"),
        publisher
            .runtime_dag_checkpoint_store
            .as_ref()
            .expect("signed publisher store"),
    )
    .expect_err("unchecked generated_at substitution must fail");
    assert!(error.to_string().contains("index and signed head"));
}

#[cfg(windows)]
#[test]
fn atomic_temp_recovery_deletes_the_exact_opened_windows_object() {
    let temp = tempdir().expect("tempdir");
    let target = temp.path().join(GOVERNANCE_RUNTIME_DAG_INDEX_FILE);
    let stale = temp_path_for_atomic(&target, 42_000, 1);
    fs::write(&stale, b"recover-exact-object").expect("seed matching crash temp");
    let root_guard = GovernanceFilesystemRootGuard::capture_writer(temp.path())
        .expect("retain Windows producer root");
    remove_recoverable_atomic_temps_for_target(&root_guard, &target)
        .expect("delete exact matching crash temp");
    assert!(!stale.exists());
}
