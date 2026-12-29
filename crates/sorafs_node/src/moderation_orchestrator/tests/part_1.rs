use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        mpsc,
    },
    thread,
};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    ChainId,
    events::data::sorafs::SorafsModerationLedgerEvent,
    metadata::Metadata,
    prelude::Json,
    sorafs::{
        moderation::{
            SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1, SoraFsModerationBallotContextV1,
        },
        moderation_ledger::{
            MODERATION_APPEAL_INTAKE_VERSION_V1, MODERATION_LEDGER_CASE_VERSION_V1,
            MODERATION_LEDGER_POLICY_VERSION_V1, ModerationAppealIntakeV1,
            ModerationAppealRecordV1, ModerationCaseRecordV1, ModerationCaseSpecV1,
            ModerationJurorEligibilityClassV1, ModerationJurorEligibilityRecordV1,
            ModerationLedgerPolicyRecord, ModerationLedgerPolicyV1, ModerationLedgerStatusV1,
            ModerationNoShowKindV1, ModerationNoShowRecordV1, ModerationOutcomeKindV1,
            ModerationOutcomeRecordV1, ModerationPanelSelectionV1, ModerationPoPRegistrySnapshotV1,
            ModerationVoteCountsV1, sorafs_moderation_panel_roster_hash_v1,
        },
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use tempfile::TempDir;

use super::*;

const TEST_ENVELOPE_CREATION_UNIX_MS: u64 = 1_700_000_000_000;
const TRANSACTION_SIGNER_HANDLE: &str = "moderation-hsm-primary";
const STRICT_INGRESS_HANDLE: &str = "moderation-ingress-primary";
const HANDOFF_PROVIDER_HANDLE: &str = "moderation-handoff-primary";
const PANEL_NOTIFICATION_PROVIDER_HANDLE: &str = "moderation-notification-primary";
const CHECKPOINT_STORE_HANDLE: &str = "sealed-cas:moderation-checkpoint-primary";
const TRANSACTION_SIGNER_QUALIFICATION: ModerationRuntimeProviderQualificationV1 =
    ModerationRuntimeProviderQualificationV1::new(1, [0xA1; 32]);
const STRICT_INGRESS_QUALIFICATION: ModerationRuntimeProviderQualificationV1 =
    ModerationRuntimeProviderQualificationV1::new(1, [0xA2; 32]);
const HANDOFF_PROVIDER_QUALIFICATION: ModerationRuntimeProviderQualificationV1 =
    ModerationRuntimeProviderQualificationV1::new(1, [0xA3; 32]);
const PANEL_NOTIFICATION_PROVIDER_QUALIFICATION: ModerationRuntimeProviderQualificationV1 =
    ModerationRuntimeProviderQualificationV1::new(1, [0xA4; 32]);
const CHECKPOINT_STORE_QUALIFICATION: ModerationRuntimeProviderQualificationV1 =
    ModerationRuntimeProviderQualificationV1::new(7, [0xA7; 32]);

#[derive(Debug)]
struct MockRuntimeProvider {
    handle: String,
    qualification: Mutex<
        Result<ModerationRuntimeProviderQualificationV1, ModerationRuntimeProviderReadinessErrorV1>,
    >,
}

impl MockRuntimeProvider {
    fn new(
        handle: impl Into<String>,
        qualification: ModerationRuntimeProviderQualificationV1,
    ) -> Self {
        Self {
            handle: handle.into(),
            qualification: Mutex::new(Ok(qualification)),
        }
    }

    fn set_qualification(&self, qualification: ModerationRuntimeProviderQualificationV1) {
        *self
            .qualification
            .lock()
            .expect("provider qualification lock") = Ok(qualification);
    }

    fn set_readiness(&self, readiness: ModerationRuntimeProviderReadinessErrorV1) {
        *self
            .qualification
            .lock()
            .expect("provider qualification lock") = Err(readiness);
    }
}

impl ModerationRuntimeProviderV1 for MockRuntimeProvider {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn qualification(
        &self,
    ) -> Result<ModerationRuntimeProviderQualificationV1, ModerationRuntimeProviderReadinessErrorV1>
    {
        *self
            .qualification
            .lock()
            .expect("provider qualification lock")
    }
}

#[derive(Debug)]
struct MockSnapshotReader {
    snapshot: Mutex<ModerationFinalizedLedgerSnapshotV1>,
    checkpoint_store: Arc<MockCheckpointStore>,
}

impl MockSnapshotReader {
    fn new(snapshot: ModerationFinalizedLedgerSnapshotV1) -> Self {
        Self {
            snapshot: Mutex::new(snapshot),
            checkpoint_store: Arc::new(MockCheckpointStore::default()),
        }
    }

    fn replace(&self, snapshot: ModerationFinalizedLedgerSnapshotV1) {
        *self.snapshot.lock().expect("snapshot lock") = snapshot;
    }
}

impl ModerationFinalizedSnapshotReaderV1 for MockSnapshotReader {
    fn read_finalized_snapshot(
        &self,
        _max_cases: usize,
        _max_events: usize,
    ) -> Result<ModerationFinalizedLedgerSnapshotV1, ModerationSnapshotReadErrorV1> {
        Ok(self.snapshot.lock().expect("snapshot lock").clone())
    }
}

#[derive(Debug)]
struct MockSubmitterState {
    calls: usize,
    sign_calls: usize,
    actions: Vec<ModerationNativeActionV1>,
    signed: BTreeMap<([u8; 32], u32), ModerationSignedTransactionV1>,
    operations: BTreeMap<([u8; 32], [u8; 32]), ModerationSubmissionLookupV1>,
    fallback: ModerationSubmissionLookupV1,
    sign_failure: Option<ModerationSubmissionFailureV1>,
    failure: Option<ModerationSubmissionFailureV1>,
    ambiguous_is_applied: bool,
}

#[derive(Debug)]
struct MockSubmitter {
    state: Mutex<MockSubmitterState>,
    transaction_signer_provider: MockRuntimeProvider,
    strict_ingress_provider: MockRuntimeProvider,
}

impl MockSubmitter {
    fn new(fallback: ModerationSubmissionLookupV1) -> Self {
        Self {
            state: Mutex::new(MockSubmitterState {
                calls: 0,
                sign_calls: 0,
                actions: Vec::new(),
                signed: BTreeMap::new(),
                operations: BTreeMap::new(),
                fallback,
                sign_failure: None,
                failure: None,
                ambiguous_is_applied: false,
            }),
            transaction_signer_provider: MockRuntimeProvider::new(
                TRANSACTION_SIGNER_HANDLE,
                TRANSACTION_SIGNER_QUALIFICATION,
            ),
            strict_ingress_provider: MockRuntimeProvider::new(
                STRICT_INGRESS_HANDLE,
                STRICT_INGRESS_QUALIFICATION,
            ),
        }
    }

    fn ambiguous_applied(fallback: ModerationSubmissionLookupV1) -> Self {
        Self {
            state: Mutex::new(MockSubmitterState {
                calls: 0,
                sign_calls: 0,
                actions: Vec::new(),
                signed: BTreeMap::new(),
                operations: BTreeMap::new(),
                fallback,
                sign_failure: None,
                failure: Some(ModerationSubmissionFailureV1::Ambiguous),
                ambiguous_is_applied: true,
            }),
            transaction_signer_provider: MockRuntimeProvider::new(
                TRANSACTION_SIGNER_HANDLE,
                TRANSACTION_SIGNER_QUALIFICATION,
            ),
            strict_ingress_provider: MockRuntimeProvider::new(
                STRICT_INGRESS_HANDLE,
                STRICT_INGRESS_QUALIFICATION,
            ),
        }
    }

    fn calls(&self) -> usize {
        self.state.lock().expect("submitter lock").calls
    }

    fn actions(&self) -> Vec<ModerationNativeActionV1> {
        self.state.lock().expect("submitter lock").actions.clone()
    }

    fn sign_calls(&self) -> usize {
        self.state.lock().expect("submitter lock").sign_calls
    }

    fn set_failure(&self, failure: Option<ModerationSubmissionFailureV1>) {
        self.state.lock().expect("submitter lock").failure = failure;
    }

    fn set_sign_failure(&self, failure: Option<ModerationSubmissionFailureV1>) {
        self.state.lock().expect("submitter lock").sign_failure = failure;
    }

    fn set_lookup(
        &self,
        operation_id: [u8; 32],
        transaction_id: [u8; 32],
        lookup: ModerationSubmissionLookupV1,
    ) {
        self.state
            .lock()
            .expect("submitter lock")
            .operations
            .insert((operation_id, transaction_id), lookup);
    }
}

impl ModerationTransactionSubmitterV1 for MockSubmitter {
    fn transaction_signer_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        &self.transaction_signer_provider
    }

    fn strict_ingress_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        &self.strict_ingress_provider
    }

    fn chain_id(&self) -> ChainId {
        ChainId::from("moderation-orchestrator-test")
    }

    fn sign(
        &self,
        request: &ModerationTransactionRequestV1,
    ) -> Result<ModerationSignedTransactionV1, ModerationSubmissionFailureV1> {
        let mut state = self.state.lock().expect("submitter lock");
        state.sign_calls = state.sign_calls.saturating_add(1);
        if let Some(failure) = state.sign_failure {
            return Err(failure);
        }
        let signed_key = (request.operation_id, request.envelope_generation);
        if let Some(signed) = state.signed.get(&signed_key) {
            return Ok(signed.clone());
        }
        let signer = key_for_authority(&request.authority);
        let mut builder = TransactionBuilder::new(
            request.chain_id.clone(),
            request.authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_ttl(core::time::Duration::from_millis(
            MODERATION_TRANSACTION_TTL_MS_V1,
        ));
        let generation_offset = u64::from(request.envelope_generation.saturating_sub(1))
            .checked_mul(MODERATION_TRANSACTION_TTL_MS_V1.saturating_add(1))
            .ok_or(ModerationSubmissionFailureV1::PermanentRejection)?;
        let creation_time = TEST_ENVELOPE_CREATION_UNIX_MS
            .checked_add(generation_offset)
            .ok_or(ModerationSubmissionFailureV1::PermanentRejection)?;
        builder.set_creation_time(core::time::Duration::from_millis(creation_time));
        let transaction = builder
            .with_instructions([request.action.instruction()])
            .sign(signer.private_key());
        let signed = ModerationSignedTransactionV1::from_signed_transaction(request, &transaction)?;
        state.signed.insert(signed_key, signed.clone());
        Ok(signed)
    }

    fn submit_signed(
        &self,
        request: &ModerationTransactionRequestV1,
        signed: &ModerationSignedTransactionV1,
    ) -> Result<ModerationTransactionReceiptV1, ModerationSubmissionFailureV1> {
        signed.decode_for_request(request)?;
        let mut state = self.state.lock().expect("submitter lock");
        let lookup_key = (request.operation_id, signed.transaction_id);
        if let Some(existing) = state.operations.get(&lookup_key).copied() {
            let existing_transaction_id = match existing {
                ModerationSubmissionLookupV1::Pending { transaction_id }
                | ModerationSubmissionLookupV1::Applied { transaction_id } => transaction_id,
                ModerationSubmissionLookupV1::Rejected {
                    transaction_id: Some(transaction_id),
                    ..
                } => transaction_id,
                ModerationSubmissionLookupV1::NotFound { .. }
                | ModerationSubmissionLookupV1::Rejected {
                    transaction_id: None,
                    ..
                }
                | ModerationSubmissionLookupV1::Unknown => {
                    return Err(ModerationSubmissionFailureV1::Ambiguous);
                }
            };
            return if existing_transaction_id == signed.transaction_id {
                Ok(ModerationTransactionReceiptV1 {
                    transaction_id: signed.transaction_id,
                    observed_finalized_height: request.baseline_finalized_height,
                })
            } else {
                Err(ModerationSubmissionFailureV1::Ambiguous)
            };
        }
        state.calls = state.calls.saturating_add(1);
        state.actions.push(request.action.clone());
        if state.ambiguous_is_applied {
            state.operations.insert(
                lookup_key,
                ModerationSubmissionLookupV1::Applied {
                    transaction_id: signed.transaction_id,
                },
            );
        }
        if let Some(failure) = state.failure {
            return Err(failure);
        }
        state.operations.insert(
            lookup_key,
            ModerationSubmissionLookupV1::Pending {
                transaction_id: signed.transaction_id,
            },
        );
        Ok(ModerationTransactionReceiptV1 {
            transaction_id: signed.transaction_id,
            observed_finalized_height: request.baseline_finalized_height,
        })
    }

    fn lookup(
        &self,
        operation_id: [u8; 32],
        transaction_id: Option<[u8; 32]>,
    ) -> ModerationSubmissionLookupV1 {
        let state = self.state.lock().expect("submitter lock");
        transaction_id
            .and_then(|transaction_id| {
                state
                    .operations
                    .get(&(operation_id, transaction_id))
                    .copied()
            })
            .unwrap_or(state.fallback)
    }
}

fn not_found(observed_finalized_height: u64) -> ModerationSubmissionLookupV1 {
    ModerationSubmissionLookupV1::NotFound {
        observed_finalized_height,
    }
}

#[derive(Debug)]
struct MockHandoffSink {
    provider: MockRuntimeProvider,
    delivered: Mutex<Vec<[u8; 32]>>,
    calls: AtomicUsize,
}

impl Default for MockHandoffSink {
    fn default() -> Self {
        Self {
            provider: MockRuntimeProvider::new(
                HANDOFF_PROVIDER_HANDLE,
                HANDOFF_PROVIDER_QUALIFICATION,
            ),
            delivered: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        }
    }
}

impl MockHandoffSink {
    fn delivered(&self) -> Vec<[u8; 32]> {
        self.delivered.lock().expect("handoff sink lock").clone()
    }

    fn calls(&self) -> usize {
        self.calls.load(AtomicOrdering::Relaxed)
    }
}

impl ModerationRuntimeProviderV1 for MockHandoffSink {
    fn handle(&self) -> &str {
        self.provider.handle()
    }

    fn qualification(
        &self,
    ) -> Result<ModerationRuntimeProviderQualificationV1, ModerationRuntimeProviderReadinessErrorV1>
    {
        self.provider.qualification()
    }
}

impl ModerationTerminalHandoffSinkV1 for MockHandoffSink {
    fn deliver(
        &self,
        handoff: &ModerationTerminalHandoffV1,
    ) -> Result<(), ModerationHandoffFailureV1> {
        self.calls.fetch_add(1, AtomicOrdering::Relaxed);
        let mut delivered = self.delivered.lock().expect("handoff sink lock");
        if !delivered.contains(&handoff.handoff_id) {
            delivered.push(handoff.handoff_id);
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct ReentrantLockProbe {
    orchestrator: Mutex<Option<Weak<ModerationOrchestratorV1>>>,
    checks: AtomicUsize,
}

impl ReentrantLockProbe {
    fn attach(&self, orchestrator: &Arc<ModerationOrchestratorV1>) {
        *self.orchestrator.lock().expect("probe lock") = Some(Arc::downgrade(orchestrator));
    }

    fn check(&self) {
        let orchestrator = self
            .orchestrator
            .lock()
            .expect("probe lock")
            .as_ref()
            .and_then(Weak::upgrade);
        let Some(orchestrator) = orchestrator else {
            return;
        };
        assert!(
            orchestrator.state.try_lock().is_ok(),
            "external collaborator ran while the orchestrator mutex was held"
        );
        let _ = orchestrator.snapshot();
        self.checks.fetch_add(1, AtomicOrdering::Relaxed);
    }

    fn checks(&self) -> usize {
        self.checks.load(AtomicOrdering::Relaxed)
    }
}

#[derive(Debug)]
struct ProbedSnapshotReader {
    inner: Arc<MockSnapshotReader>,
    probe: Arc<ReentrantLockProbe>,
}

impl ModerationFinalizedSnapshotReaderV1 for ProbedSnapshotReader {
    fn read_finalized_snapshot(
        &self,
        max_cases: usize,
        max_events: usize,
    ) -> Result<ModerationFinalizedLedgerSnapshotV1, ModerationSnapshotReadErrorV1> {
        self.probe.check();
        self.inner.read_finalized_snapshot(max_cases, max_events)
    }
}

#[derive(Debug)]
struct ProbedSubmitter {
    inner: Arc<MockSubmitter>,
    probe: Arc<ReentrantLockProbe>,
}

impl ModerationTransactionSubmitterV1 for ProbedSubmitter {
    fn transaction_signer_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        self.inner.transaction_signer_provider()
    }

    fn strict_ingress_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        self.inner.strict_ingress_provider()
    }

    fn chain_id(&self) -> ChainId {
        self.inner.chain_id()
    }

    fn sign(
        &self,
        request: &ModerationTransactionRequestV1,
    ) -> Result<ModerationSignedTransactionV1, ModerationSubmissionFailureV1> {
        self.probe.check();
        self.inner.sign(request)
    }

    fn submit_signed(
        &self,
        request: &ModerationTransactionRequestV1,
        signed: &ModerationSignedTransactionV1,
    ) -> Result<ModerationTransactionReceiptV1, ModerationSubmissionFailureV1> {
        self.probe.check();
        self.inner.submit_signed(request, signed)
    }

    fn lookup(
        &self,
        operation_id: [u8; 32],
        transaction_id: Option<[u8; 32]>,
    ) -> ModerationSubmissionLookupV1 {
        self.probe.check();
        self.inner.lookup(operation_id, transaction_id)
    }
}

#[derive(Debug)]
struct ProbedHandoffSink {
    inner: Arc<MockHandoffSink>,
    probe: Arc<ReentrantLockProbe>,
}

impl ModerationRuntimeProviderV1 for ProbedHandoffSink {
    fn handle(&self) -> &str {
        self.inner.handle()
    }

    fn qualification(
        &self,
    ) -> Result<ModerationRuntimeProviderQualificationV1, ModerationRuntimeProviderReadinessErrorV1>
    {
        self.inner.qualification()
    }
}

impl ModerationTerminalHandoffSinkV1 for ProbedHandoffSink {
    fn deliver(
        &self,
        handoff: &ModerationTerminalHandoffV1,
    ) -> Result<(), ModerationHandoffFailureV1> {
        self.probe.check();
        self.inner.deliver(handoff)
    }
}

#[derive(Debug)]
struct BlockingSignSubmitter {
    inner: Arc<MockSubmitter>,
    entered: Mutex<Option<mpsc::Sender<()>>>,
    released: Mutex<bool>,
    release: Condvar,
}

impl BlockingSignSubmitter {
    fn new(inner: Arc<MockSubmitter>, entered: mpsc::Sender<()>) -> Self {
        Self {
            inner,
            entered: Mutex::new(Some(entered)),
            released: Mutex::new(false),
            release: Condvar::new(),
        }
    }

    fn release(&self) {
        *self.released.lock().expect("release lock") = true;
        self.release.notify_all();
    }
}

impl ModerationTransactionSubmitterV1 for BlockingSignSubmitter {
    fn transaction_signer_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        self.inner.transaction_signer_provider()
    }

    fn strict_ingress_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        self.inner.strict_ingress_provider()
    }

    fn chain_id(&self) -> ChainId {
        self.inner.chain_id()
    }

    fn sign(
        &self,
        request: &ModerationTransactionRequestV1,
    ) -> Result<ModerationSignedTransactionV1, ModerationSubmissionFailureV1> {
        let entered = self.entered.lock().expect("entered lock").take();
        if let Some(entered) = entered {
            entered.send(()).expect("signal blocking signer");
            let released = self.released.lock().expect("release lock");
            drop(
                self.release
                    .wait_while(released, |released| !*released)
                    .expect("wait for signer release"),
            );
        }
        self.inner.sign(request)
    }

    fn submit_signed(
        &self,
        request: &ModerationTransactionRequestV1,
        signed: &ModerationSignedTransactionV1,
    ) -> Result<ModerationTransactionReceiptV1, ModerationSubmissionFailureV1> {
        self.inner.submit_signed(request, signed)
    }

    fn lookup(
        &self,
        operation_id: [u8; 32],
        transaction_id: Option<[u8; 32]>,
    ) -> ModerationSubmissionLookupV1 {
        self.inner.lookup(operation_id, transaction_id)
    }
}

#[derive(Debug)]
struct DriftingSubmitter {
    inner: Arc<MockSubmitter>,
    signer_after_sign: Option<ModerationRuntimeProviderQualificationV1>,
    ingress_after_submit: Option<ModerationRuntimeProviderQualificationV1>,
    ingress_after_lookup: Option<ModerationRuntimeProviderQualificationV1>,
}

impl ModerationTransactionSubmitterV1 for DriftingSubmitter {
    fn transaction_signer_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        self.inner.transaction_signer_provider()
    }

    fn strict_ingress_provider(&self) -> &dyn ModerationRuntimeProviderV1 {
        self.inner.strict_ingress_provider()
    }

    fn chain_id(&self) -> ChainId {
        self.inner.chain_id()
    }

    fn sign(
        &self,
        request: &ModerationTransactionRequestV1,
    ) -> Result<ModerationSignedTransactionV1, ModerationSubmissionFailureV1> {
        let result = self.inner.sign(request);
        if let Some(qualification) = self.signer_after_sign {
            self.inner
                .transaction_signer_provider
                .set_qualification(qualification);
        }
        result
    }

    fn submit_signed(
        &self,
        request: &ModerationTransactionRequestV1,
        signed: &ModerationSignedTransactionV1,
    ) -> Result<ModerationTransactionReceiptV1, ModerationSubmissionFailureV1> {
        let result = self.inner.submit_signed(request, signed);
        if let Some(qualification) = self.ingress_after_submit {
            self.inner
                .strict_ingress_provider
                .set_qualification(qualification);
        }
        result
    }

    fn lookup(
        &self,
        operation_id: [u8; 32],
        transaction_id: Option<[u8; 32]>,
    ) -> ModerationSubmissionLookupV1 {
        let result = self.inner.lookup(operation_id, transaction_id);
        if let Some(qualification) = self.ingress_after_lookup {
            self.inner
                .strict_ingress_provider
                .set_qualification(qualification);
        }
        result
    }
}

#[derive(Debug)]
struct DriftingHandoffSink {
    inner: Arc<MockHandoffSink>,
    qualification_after_delivery: ModerationRuntimeProviderQualificationV1,
}

impl ModerationRuntimeProviderV1 for DriftingHandoffSink {
    fn handle(&self) -> &str {
        self.inner.handle()
    }

    fn qualification(
        &self,
    ) -> Result<ModerationRuntimeProviderQualificationV1, ModerationRuntimeProviderReadinessErrorV1>
    {
        self.inner.qualification()
    }
}

impl ModerationTerminalHandoffSinkV1 for DriftingHandoffSink {
    fn deliver(
        &self,
        handoff: &ModerationTerminalHandoffV1,
    ) -> Result<(), ModerationHandoffFailureV1> {
        let result = self.inner.deliver(handoff);
        self.inner
            .provider
            .set_qualification(self.qualification_after_delivery);
        result
    }
}

#[derive(Debug)]
struct MockPanelNotificationSink {
    provider: MockRuntimeProvider,
    calls: Mutex<usize>,
    receipts: Mutex<BTreeMap<[u8; 32], ModerationPanelNotificationDeliveryReceiptV1>>,
}

impl Default for MockPanelNotificationSink {
    fn default() -> Self {
        Self {
            provider: MockRuntimeProvider::new(
                PANEL_NOTIFICATION_PROVIDER_HANDLE,
                PANEL_NOTIFICATION_PROVIDER_QUALIFICATION,
            ),
            calls: Mutex::new(0),
            receipts: Mutex::new(BTreeMap::new()),
        }
    }
}

impl MockPanelNotificationSink {
    fn deliver(
        &self,
        claim: &ModerationPanelNotificationClaimV1,
        delivered_at_unix_ms: u64,
    ) -> ModerationPanelNotificationDeliveryReceiptV1 {
        let mut calls = self.calls.lock().expect("panel sink calls lock");
        *calls = calls.saturating_add(1);
        let mut receipts = self.receipts.lock().expect("panel sink receipt lock");
        *receipts
            .entry(claim.notification.notification_id)
            .or_insert_with(|| ModerationPanelNotificationDeliveryReceiptV1 {
                notification_id: claim.notification.notification_id,
                receipt_digest: domain_hash(
                    b"sorafs.moderation.test-panel-receipt.v1",
                    &[&claim.notification.notification_id],
                ),
                delivered_at_unix_ms,
            })
    }

    fn calls(&self) -> usize {
        *self.calls.lock().expect("panel sink calls lock")
    }

    fn unique_deliveries(&self) -> usize {
        self.receipts.lock().expect("panel sink receipt lock").len()
    }
}

impl ModerationRuntimeProviderV1 for MockPanelNotificationSink {
    fn handle(&self) -> &str {
        self.provider.handle()
    }

    fn qualification(
        &self,
    ) -> Result<ModerationRuntimeProviderQualificationV1, ModerationRuntimeProviderReadinessErrorV1>
    {
        self.provider.qualification()
    }
}

impl ModerationPanelNotificationSinkV1 for MockPanelNotificationSink {
    fn deliver(
        &self,
        claim: &ModerationPanelNotificationClaimV1,
    ) -> Result<ModerationPanelNotificationDeliveryReceiptV1, ModerationPanelNotificationFailureV1>
    {
        Ok(MockPanelNotificationSink::deliver(
            self,
            claim,
            claim
                .notification
                .source_occurred_at_unix_ms
                .saturating_add(1),
        ))
    }
}

fn account(seed: u8) -> AccountId {
    let keypair = KeyPair::try_from_seed(vec![seed.max(1); 32], Algorithm::Ed25519)
        .expect("deterministic account");
    AccountId::new(keypair.public_key().clone())
}

fn key_for_authority(authority: &AccountId) -> KeyPair {
    (1_u8..=u8::MAX)
        .map(|seed| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("deterministic authority key")
        })
        .find(|key| key.public_key() == authority.expect_single_signatory())
        .expect("test authority must use the deterministic account fixture")
}

fn policy(revision: u64) -> ModerationLedgerPolicyV1 {
    ModerationLedgerPolicyV1 {
        version: MODERATION_LEDGER_POLICY_VERSION_V1,
        revision,
        predecessor_policy_digest: (revision > 1).then_some([0xA5; 32]),
        max_panel_size: 5,
        max_candidate_pool_size: 32,
        max_waitlist_size: 5,
        max_exclusions_per_case: 16,
        max_total_window_ms: 60_000,
        max_challenges_per_case: 4,
        missing_commit_penalty_points: 10,
        unrevealed_commit_penalty_points: 20,
    }
}

fn policy_action(policy: ModerationLedgerPolicyV1) -> ModerationNativeActionV1 {
    ModerationNativeActionV1::SetPolicy(SetSorafsModerationPolicy::new(policy))
}

fn empty_snapshot(height: u64, block_hash: [u8; 32]) -> ModerationFinalizedLedgerSnapshotV1 {
    ModerationFinalizedLedgerSnapshotV1 {
        version: MODERATION_FINALIZED_SNAPSHOT_VERSION_V1,
        finalized_height: height,
        finalized_block_hash: block_hash,
        finalized_at_unix_ms: height.max(1),
        policy: None,
        status: None,
        appeals: Vec::new(),
        cases: Vec::new(),
        events: Vec::new(),
    }
}

fn empty_snapshot_at(
    height: u64,
    block_hash: [u8; 32],
    finalized_at_unix_ms: u64,
) -> ModerationFinalizedLedgerSnapshotV1 {
    let mut snapshot = empty_snapshot(height, block_hash);
    snapshot.finalized_at_unix_ms = finalized_at_unix_ms;
    snapshot
}

fn snapshot_with_policy(
    height: u64,
    block_hash: [u8; 32],
    policy: ModerationLedgerPolicyV1,
    authority: AccountId,
) -> ModerationFinalizedLedgerSnapshotV1 {
    let policy_digest = policy.digest().expect("policy digest");
    ModerationFinalizedLedgerSnapshotV1 {
        version: MODERATION_FINALIZED_SNAPSHOT_VERSION_V1,
        finalized_height: height,
        finalized_block_hash: block_hash,
        finalized_at_unix_ms: height.max(1),
        policy: Some(ModerationLedgerPolicyRecord {
            policy,
            policy_digest,
            activated_at_unix_ms: 1,
            activated_by: authority.clone(),
        }),
        status: Some(ModerationLedgerStatusV1 {
            updated_at_unix_ms: 1,
            ..ModerationLedgerStatusV1::default()
        }),
        appeals: Vec::new(),
        cases: Vec::new(),
        events: vec![ModerationFinalizedEventV1 {
            sequence: 1,
            block_height: height,
            block_hash,
            event_index: 0,
            event: SorafsModerationLedgerEvent::new(
                SorafsModerationLedgerEventKind::PolicyActivated,
                None,
                None,
                authority,
                1,
            ),
        }],
    }
}

fn awaiting_acceptance_snapshot(
    height: u64,
    block_hash: [u8; 32],
    governance: AccountId,
) -> (ModerationFinalizedLedgerSnapshotV1, [u8; 32]) {
    let active_policy = policy(1);
    let policy_digest = active_policy.digest().expect("policy digest");
    let appellant = account(90);
    let pop_snapshot = ModerationPoPRegistrySnapshotV1 {
        issuer_policy_digest: [0x31; 32],
        commitment_root: [0x32; 32],
        commitment_tree_version: 1,
        revocation_root: [0x33; 32],
        revocation_list_version: 1,
        registry_audit_sequence: 1,
        registry_audit_head: [0x34; 32],
        captured_at_unix_ms: 2,
    };
    let pop_snapshot_digest = pop_snapshot.digest().expect("PoP snapshot digest");
    let intake = ModerationAppealIntakeV1 {
        version: MODERATION_APPEAL_INTAKE_VERSION_V1,
        case_id: "case-failover".to_owned(),
        round_id: "round-1".to_owned(),
        appellant: appellant.clone(),
        appealed_decision_digest: [0x41; 32],
        proof_token_digest: [0x42; 32],
        evidence_bundle_digest: [0x43; 32],
        appeal_deposit_lock_digest: [0x44; 32],
        appeal_finance_config_version: "finance-v1".to_owned(),
        policy_reference: "policy-v1".to_owned(),
        evidence_uri: Some("ipfs://case-failover".to_owned()),
        panel_size: 2,
        waitlist_size: 1,
        quorum: 1,
        exclusions: vec![appellant.clone()],
        registration_deadline_unix_ms: 20,
        acceptance_deadline_unix_ms: 30,
        commit_deadline_unix_ms: 40,
        challenge_deadline_unix_ms: 50,
        reveal_deadline_unix_ms: 60,
        policy_digest,
    };
    let intake_digest = intake.digest().expect("intake digest");
    let mut eligibility = (1_u8..=3)
        .map(|seed| ModerationJurorEligibilityRecordV1 {
            case_id: intake.case_id.clone(),
            round_id: intake.round_id.clone(),
            juror: account(seed),
            eligibility_class: ModerationJurorEligibilityClassV1::General,
            proof_digest: [seed.saturating_add(0x50); 32],
            nullifier: [seed.saturating_add(0x60); 32],
            pop_snapshot_digest,
            credential_expires_at_epoch: 1_000,
            registered_at_unix_ms: 10 + u64::from(seed),
        })
        .collect::<Vec<_>>();
    eligibility.sort_by_key(|record| record.juror.to_string());
    let eligible_jurors = eligibility
        .iter()
        .map(|record| record.juror.clone())
        .collect::<Vec<_>>();
    let randomness_anchor = [0x71; 32];
    let (jurors, waitlist, seed_digest, sortition_digest) = sorafs_moderation_select_panel_v1(
        intake_digest,
        pop_snapshot_digest,
        randomness_anchor,
        &eligibility,
        intake.panel_size,
        intake.waitlist_size,
        intake.quorum,
    )
    .expect("deterministic sortition");
    let selection = ModerationPanelSelectionV1 {
        randomness_anchor,
        seed_digest,
        jurors,
        waitlist,
        sortition_digest,
        selected_at_unix_ms: 21,
        selected_by: governance.clone(),
    };
    let appeal = ModerationAppealRecordV1 {
        intake,
        intake_digest,
        policy: active_policy,
        pop_snapshot,
        pop_snapshot_digest,
        status: ModerationAppealStatusV1::AwaitingAcceptance,
        submitted_by: appellant,
        submitted_at_unix_ms: 3,
        eligible_jurors,
        selection: Some(selection),
        accepted_jurors: Vec::new(),
        replacements: Vec::new(),
        activated_at_unix_ms: None,
        finalized_at_unix_ms: None,
    };
    (
        ModerationFinalizedLedgerSnapshotV1 {
            version: MODERATION_FINALIZED_SNAPSHOT_VERSION_V1,
            finalized_height: height,
            finalized_block_hash: block_hash,
            finalized_at_unix_ms: 31,
            policy: Some(ModerationLedgerPolicyRecord {
                policy: active_policy,
                policy_digest,
                activated_at_unix_ms: 1,
                activated_by: governance.clone(),
            }),
            status: Some(ModerationLedgerStatusV1 {
                appeal_intakes: 1,
                eligibility_proofs: 3,
                panel_selections: 1,
                updated_at_unix_ms: 21,
                ..ModerationLedgerStatusV1::default()
            }),
            appeals: vec![ModerationFinalizedAppealViewV1 {
                appeal,
                eligibility,
            }],
            cases: Vec::new(),
            events: vec![ModerationFinalizedEventV1 {
                sequence: 5,
                block_height: height,
                block_hash,
                event_index: 0,
                event: SorafsModerationLedgerEvent::new(
                    SorafsModerationLedgerEventKind::SortitionFinalized,
                    Some("case-failover".to_owned()),
                    Some("round-1".to_owned()),
                    governance,
                    21,
                ),
            }],
        },
        sortition_digest,
    )
}

fn activated_case_snapshot(
    height: u64,
    block_hash: [u8; 32],
    governance: AccountId,
) -> ModerationFinalizedLedgerSnapshotV1 {
    let (mut snapshot, _) = awaiting_acceptance_snapshot(height, block_hash, governance.clone());
    let appeal_view = snapshot.appeals.first_mut().expect("appeal projection");
    let appeal = &mut appeal_view.appeal;
    let selection = appeal.selection.clone().expect("panel selection");
    let mut accepted_jurors = selection.jurors.clone();
    accepted_jurors.sort_by_key(ToString::to_string);
    appeal.status = ModerationAppealStatusV1::BallotOpen;
    appeal.accepted_jurors = accepted_jurors;
    appeal.activated_at_unix_ms = Some(31);

    let intake = &appeal.intake;
    let jurors = selection.jurors;
    let case = ModerationCaseRecordV1 {
        spec: ModerationCaseSpecV1 {
            version: MODERATION_LEDGER_CASE_VERSION_V1,
            context: SoraFsModerationBallotContextV1 {
                version: SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1,
                case_id: intake.case_id.clone(),
                evidence_bundle_digest: intake.evidence_bundle_digest,
                appeal_finance_config_version: intake.appeal_finance_config_version.clone(),
                panel_roster_hash: sorafs_moderation_panel_roster_hash_v1(&jurors, intake.quorum),
                policy_reference: intake.policy_reference.clone(),
                evidence_uri: intake.evidence_uri.clone(),
            },
            round_id: intake.round_id.clone(),
            jurors,
            quorum: intake.quorum,
            commit_deadline_unix_ms: intake.commit_deadline_unix_ms,
            challenge_deadline_unix_ms: intake.challenge_deadline_unix_ms,
            reveal_deadline_unix_ms: intake.reveal_deadline_unix_ms,
            policy_digest: intake.policy_digest,
        },
        policy: appeal.policy,
        status: ModerationCaseStatusV1::Open,
        opened_at_unix_ms: 31,
        opened_by: governance.clone(),
        commitment_count: 0,
        reveal_count: 0,
        challenge_count: 0,
        challenge_ids: Vec::new(),
        pending_challenge_count: 0,
        accepted_challenge_count: 0,
        expired_challenge_count: 0,
    };
    snapshot.cases = vec![ModerationFinalizedCaseViewV1 {
        case,
        commits: Vec::new(),
        reveals: Vec::new(),
        challenges: Vec::new(),
        outcome: None,
        no_shows: Vec::new(),
    }];
    snapshot.status = Some(ModerationLedgerStatusV1 {
        appeal_intakes: 1,
        eligibility_proofs: 3,
        panel_selections: 1,
        assignment_acceptances: 2,
        open_cases: 1,
        updated_at_unix_ms: 31,
        ..ModerationLedgerStatusV1::default()
    });
    snapshot.events = vec![ModerationFinalizedEventV1 {
        sequence: 6,
        block_height: height,
        block_hash,
        event_index: 0,
        event: SorafsModerationLedgerEvent::new(
            SorafsModerationLedgerEventKind::CaseActivated,
            Some("case-failover".to_owned()),
            Some("round-1".to_owned()),
            governance,
            31,
        ),
    }];
    snapshot
}

fn finalized_case_snapshot(
    mut snapshot: ModerationFinalizedLedgerSnapshotV1,
    height: u64,
    block_hash: [u8; 32],
    governance: AccountId,
) -> ModerationFinalizedLedgerSnapshotV1 {
    const FINALIZED_AT_UNIX_MS: u64 = 61;

    snapshot.finalized_height = height;
    snapshot.finalized_block_hash = block_hash;
    snapshot.finalized_at_unix_ms = FINALIZED_AT_UNIX_MS;
    let appeal = &mut snapshot
        .appeals
        .first_mut()
        .expect("appeal projection")
        .appeal;
    appeal.status = ModerationAppealStatusV1::Finalized;
    appeal.finalized_at_unix_ms = Some(FINALIZED_AT_UNIX_MS);
    let case_view = snapshot.cases.first_mut().expect("case projection");
    case_view.case.status = ModerationCaseStatusV1::Finalized;
    let policy_digest = case_view.case.spec.policy_digest;
    case_view.no_shows = case_view
        .case
        .spec
        .jurors
        .iter()
        .cloned()
        .map(|juror| ModerationNoShowRecordV1 {
            case_id: "case-failover".to_owned(),
            round_id: "round-1".to_owned(),
            juror,
            kind: ModerationNoShowKindV1::MissingCommit,
            penalty_points: case_view.case.policy.missing_commit_penalty_points,
            policy_digest,
            recorded_at_unix_ms: FINALIZED_AT_UNIX_MS,
        })
        .collect();
    case_view
        .no_shows
        .sort_by_key(|record| record.juror.to_string());
    case_view.outcome = Some(ModerationOutcomeRecordV1 {
        case_id: "case-failover".to_owned(),
        round_id: "round-1".to_owned(),
        kind: ModerationOutcomeKindV1::QuorumNotMet,
        counts: ModerationVoteCountsV1::default(),
        votes_total: 0,
        quorum: case_view.case.spec.quorum,
        no_show_count: u32::try_from(case_view.no_shows.len()).expect("bounded no-show count"),
        finalized_at_unix_ms: FINALIZED_AT_UNIX_MS,
        finalized_by: governance.clone(),
    });
    snapshot.status = Some(ModerationLedgerStatusV1 {
        appeal_intakes: 1,
        eligibility_proofs: 3,
        panel_selections: 1,
        assignment_acceptances: 2,
        finalized_cases: 1,
        outcomes: 1,
        no_shows: u64::try_from(case_view.no_shows.len()).expect("bounded no-show count"),
        updated_at_unix_ms: FINALIZED_AT_UNIX_MS,
        ..ModerationLedgerStatusV1::default()
    });
    snapshot.events = vec![ModerationFinalizedEventV1 {
        sequence: 7,
        block_height: height,
        block_hash,
        event_index: 0,
        event: SorafsModerationLedgerEvent::new(
            SorafsModerationLedgerEventKind::CaseFinalized,
            Some("case-failover".to_owned()),
            Some("round-1".to_owned()),
            governance,
            FINALIZED_AT_UNIX_MS,
        ),
    }];
    snapshot
}

fn config(temp: &TempDir, name: &str) -> ModerationOrchestratorConfigV1 {
    let canonical_temp = temp.path().canonicalize().expect("canonical tempdir");
    ModerationOrchestratorConfigV1 {
        checkpoint_path: canonical_temp.join(name),
        checkpoint_store_handle: CHECKPOINT_STORE_HANDLE.to_owned(),
        expected_checkpoint_store_qualification: CHECKPOINT_STORE_QUALIFICATION,
        max_cases: 64,
        max_events: 256,
        max_outbox_entries: 16,
        max_idempotency_records: 64,
        max_handoffs: 64,
        max_submit_attempts: 3,
        checkpoint_max_bytes: 4 * 1024 * 1024,
        transaction_signer_handle: TRANSACTION_SIGNER_HANDLE.to_owned(),
        expected_transaction_signer_qualification: TRANSACTION_SIGNER_QUALIFICATION,
        strict_ingress_handle: STRICT_INGRESS_HANDLE.to_owned(),
        expected_strict_ingress_qualification: STRICT_INGRESS_QUALIFICATION,
        settlement_handoff_handle: HANDOFF_PROVIDER_HANDLE.to_owned(),
        expected_settlement_handoff_qualification: HANDOFF_PROVIDER_QUALIFICATION,
        publication_handoff_handle: HANDOFF_PROVIDER_HANDLE.to_owned(),
        expected_publication_handoff_qualification: HANDOFF_PROVIDER_QUALIFICATION,
        panel_notification_handle: PANEL_NOTIFICATION_PROVIDER_HANDLE.to_owned(),
        expected_panel_notification_qualification: PANEL_NOTIFICATION_PROVIDER_QUALIFICATION,
    }
}

fn provider_test_request() -> ModerationTransactionRequestV1 {
    ModerationTransactionRequestV1::new(
        ChainId::from("moderation-orchestrator-test"),
        1,
        account(41),
        policy_action(policy(1)),
        [0x71; 32],
        7,
        [0x72; 32],
    )
    .expect("canonical provider test request")
}

#[test]
fn runtime_provider_handles_use_canonical_production_grammar() {
    for handle in [
        "hsm://sorafs/moderation/signer-primary",
        "https-pinned-source-pool:moderation-ingress-primary",
    ] {
        assert_eq!(
            validate_moderation_runtime_provider_handle(handle, true),
            Ok(())
        );
    }
    for handle in [
        "hsm://sorafs/moderation/operator@signer",
        "hsm://sorafs/moderation/signer?token",
        "hsm://sorafs/moderation/signer#fragment",
        "hsm://sorafs/moderation/%73igner",
        "hsm://sorafs/moderation/signer\\primary",
    ] {
        assert_eq!(
            validate_moderation_runtime_provider_handle(handle, true),
            Err(ModerationRuntimeProviderQualificationErrorV1::InvalidConfiguredHandle)
        );
        assert_eq!(
            validate_moderation_runtime_provider_handle(handle, false),
            Err(ModerationRuntimeProviderQualificationErrorV1::InvalidProviderHandle)
        );
    }
    assert_eq!(
        validate_moderation_runtime_provider_handle("hsm://sorafs/moderation/dummy", true,),
        Err(ModerationRuntimeProviderQualificationErrorV1::TestMarkedConfiguredHandle)
    );
    assert_eq!(
        validate_moderation_runtime_provider_handle("hsm://sorafs/moderation/dummy", false,),
        Err(ModerationRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle)
    );
}

#[test]
fn external_providers_are_qualified_before_checkpoint_access() {
    let temp = TempDir::new().expect("tempdir");
    let mut config = config(&temp, "missing/checkpoint.bin");
    let missing_parent = config
        .checkpoint_path
        .parent()
        .expect("checkpoint parent")
        .to_path_buf();
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    submitter
        .transaction_signer_provider
        .set_readiness(ModerationRuntimeProviderReadinessErrorV1::Rejected);

    let error = ModerationOrchestratorV1::open(config.clone(), deps(reader, submitter))
        .expect_err("unqualified signer must fail before checkpoint access");

    assert!(matches!(
        error,
        ModerationOrchestratorError::InvalidConfiguration(message)
            if message.contains("runtime provider binding")
    ));
    assert!(!missing_parent.exists());

    config.transaction_signer_handle = "moderation-hsm-secondary".to_owned();
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    assert!(matches!(
        ModerationOrchestratorV1::open(config.clone(), deps(reader, submitter)),
        Err(ModerationOrchestratorError::InvalidConfiguration(message))
            if message.contains("runtime provider binding")
    ));
    assert!(!missing_parent.exists());

    config.transaction_signer_handle = TRANSACTION_SIGNER_HANDLE.to_owned();
    for settlement in [true, false] {
        let mut boundary_config = config.clone();
        if settlement {
            boundary_config.settlement_handoff_handle =
                "moderation-settlement-secondary".to_owned();
        } else {
            boundary_config.publication_handoff_handle =
                "moderation-publication-secondary".to_owned();
        }
        let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
        let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
        assert!(matches!(
            ModerationOrchestratorV1::open(
                boundary_config,
                deps(reader, submitter),
            ),
            Err(ModerationOrchestratorError::InvalidConfiguration(message))
                if message.contains("runtime provider binding")
        ));
        assert!(!missing_parent.exists());
    }

    config.panel_notification_handle = "moderation-notification-secondary".to_owned();
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    assert!(matches!(
        ModerationOrchestratorV1::open(config, deps(reader, submitter)),
        Err(ModerationOrchestratorError::InvalidConfiguration(message))
            if message.contains("runtime provider binding")
    ));
    assert!(!missing_parent.exists());
}

#[test]
fn signer_policy_drift_discards_the_returned_envelope() {
    let temp = TempDir::new().expect("tempdir");
    let config = config(&temp, "signer-drift.bin");
    let inner = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let submitter: Arc<dyn ModerationTransactionSubmitterV1> = Arc::new(DriftingSubmitter {
        inner: Arc::clone(&inner),
        signer_after_sign: Some(ModerationRuntimeProviderQualificationV1::new(2, [0xB1; 32])),
        ingress_after_submit: None,
        ingress_after_lookup: None,
    });
    let qualified = QualifiedModerationTransactionSubmitterV1::try_new(&config, submitter)
        .expect("initially qualified submitter");

    assert_eq!(
        qualified.sign(&provider_test_request()),
        Err(ModerationSubmissionFailureV1::RuntimeUnavailable)
    );
    assert_eq!(inner.sign_calls(), 1);
}

#[test]
fn ingress_policy_drift_after_admission_is_ambiguous() {
    let temp = TempDir::new().expect("tempdir");
    let config = config(&temp, "ingress-drift.bin");
    let inner = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let submitter: Arc<dyn ModerationTransactionSubmitterV1> = Arc::new(DriftingSubmitter {
        inner: Arc::clone(&inner),
        signer_after_sign: None,
        ingress_after_submit: Some(ModerationRuntimeProviderQualificationV1::new(2, [0xB2; 32])),
        ingress_after_lookup: None,
    });
    let qualified = QualifiedModerationTransactionSubmitterV1::try_new(&config, submitter)
        .expect("initially qualified submitter");
    let request = provider_test_request();
    let signed = qualified.sign(&request).expect("qualified signer result");

    assert_eq!(
        qualified.submit_signed(&request, &signed),
        Err(ModerationSubmissionFailureV1::Ambiguous)
    );
    assert_eq!(inner.calls(), 1);
}

#[test]
fn ingress_policy_drift_discards_a_positive_lookup() {
    let temp = TempDir::new().expect("tempdir");
    let config = config(&temp, "lookup-drift.bin");
    let inner = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    let submitter: Arc<dyn ModerationTransactionSubmitterV1> = Arc::new(DriftingSubmitter {
        inner: Arc::clone(&inner),
        signer_after_sign: None,
        ingress_after_submit: None,
        ingress_after_lookup: Some(ModerationRuntimeProviderQualificationV1::new(2, [0xC2; 32])),
    });
    let qualified = QualifiedModerationTransactionSubmitterV1::try_new(&config, submitter)
        .expect("initially qualified submitter");
    let request = provider_test_request();
    let signed = qualified.sign(&request).expect("qualified signer result");
    qualified
        .submit_signed(&request, &signed)
        .expect("qualified admission");

    assert_eq!(
        qualified.lookup(request.operation_id, Some(signed.transaction_id)),
        ModerationSubmissionLookupV1::Unknown
    );
}

#[test]
fn canonical_committed_event_sequence_must_be_contiguous() {
    let temp = TempDir::new().expect("tempdir");
    let config = config(&temp, "event-sequence.bin");
    let authority = account(7);
    let mut snapshot = snapshot_with_policy(5, [0x55; 32], policy(1), authority.clone());
    snapshot.events.clear();
    assert!(matches!(
        validate_finalized_snapshot(&snapshot, &config),
        Err(ModerationOrchestratorError::InvalidFinalizedSnapshot(message))
            if message.contains("no committed event")
    ));
    snapshot.events.push(ModerationFinalizedEventV1 {
        sequence: 7,
        block_height: 4,
        block_hash: [0x44; 32],
        event_index: 0,
        event: SorafsModerationLedgerEvent::new(
            SorafsModerationLedgerEventKind::PolicyActivated,
            None,
            None,
            authority.clone(),
            1,
        ),
    });
    validate_finalized_snapshot(&snapshot, &config).expect("single retained event suffix");

    let mut skipped_block_index = snapshot.clone();
    skipped_block_index.events.push(ModerationFinalizedEventV1 {
        sequence: 8,
        block_height: 4,
        block_hash: [0x44; 32],
        event_index: 2,
        event: SorafsModerationLedgerEvent::new(
            SorafsModerationLedgerEventKind::PolicyActivated,
            None,
            None,
            authority.clone(),
            1,
        ),
    });
    assert!(matches!(
        validate_finalized_snapshot(&skipped_block_index, &config),
        Err(ModerationOrchestratorError::InvalidFinalizedSnapshot(message))
            if message.contains("block index")
    ));

    snapshot.events.push(ModerationFinalizedEventV1 {
        sequence: 9,
        block_height: 4,
        block_hash: [0x44; 32],
        event_index: 1,
        event: SorafsModerationLedgerEvent::new(
            SorafsModerationLedgerEventKind::PolicyActivated,
            None,
            None,
            authority,
            1,
        ),
    });
    assert!(matches!(
        validate_finalized_snapshot(&snapshot, &config),
        Err(ModerationOrchestratorError::InvalidFinalizedSnapshot(message))
            if message.contains("sequence")
    ));
}

fn deps(
    reader: Arc<MockSnapshotReader>,
    submitter: Arc<MockSubmitter>,
) -> ModerationOrchestratorDepsV1 {
    ModerationOrchestratorDepsV1 {
        checkpoint_store: reader.checkpoint_store.clone(),
        submitter,
        snapshot_reader: reader,
        settlement_sink: Arc::new(MockHandoffSink::default()),
        publication_sink: Arc::new(MockHandoffSink::default()),
        panel_notification_sink: Arc::new(MockPanelNotificationSink::default()),
    }
}

fn seed_ready_operation_without_delivery(
    orchestrator: &ModerationOrchestratorV1,
    authority: AccountId,
    action: ModerationNativeActionV1,
    request_binding_digest: [u8; 32],
) -> [u8; 32] {
    orchestrator.reconcile().expect("initial reconciliation");
    let action_digest = action.action_digest().expect("action digest");
    let operation_id = action
        .operation_id(&orchestrator.chain_id, &authority)
        .expect("operation id");
    let mut state = orchestrator.state.lock().expect("orchestrator state");
    state.operations.push(StoredOperationV1 {
        operation_id,
        authority: authority.clone(),
        action_digest,
        status: StoredOperationStatusV1::Pending,
        transaction_id: None,
    });
    state.outbox.push(StoredOutboxEntryV1 {
        operation_id,
        authority,
        action,
        action_digest,
        request_binding_digest,
        envelope_generation: 1,
        retired_envelopes: Vec::new(),
        baseline_finalized_height: 0,
        baseline_finalized_block_hash: [0; 32],
        transaction_id: None,
        signed_transaction_digest: None,
        signed_transaction_bytes: None,
        attempts: 0,
        state: StoredOutboxStateV1::Ready,
        work_generation: 0,
        work_claim: None,
        last_lookup_finalized_height: 0,
        last_lookup_finalized_block_hash: [0; 32],
    });
    orchestrator
        .persist_checkpoint_locked(&mut state)
        .expect("persist ready operation");
    operation_id
}

fn seed_policy_operation(
    orchestrator: &ModerationOrchestratorV1,
    authority_seed: u8,
    policy_revision: u64,
    request_binding_digest: iroha_data_model::soranet::Digest32,
) -> iroha_data_model::soranet::Digest32 {
    seed_ready_operation_without_delivery(
        orchestrator,
        account(authority_seed),
        policy_action(policy(policy_revision)),
        request_binding_digest,
    )
}

fn execute_one_prepared_sign(orchestrator: &ModerationOrchestratorV1, operation_id: [u8; 32]) {
    let prepared = {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .prepare_next_external_work_locked(&mut state, &BTreeSet::new(), &BTreeSet::new())
            .expect("prepare signer work")
            .expect("one signer claim")
    };
    assert!(matches!(
        &prepared,
        PreparedExternalWorkV1::Sign { identity, .. }
            if identity.identity == operation_id
    ));
    orchestrator
        .execute_external_work(prepared)
        .expect("execute signer work");
}

fn prepare_one_submit(
    orchestrator: &ModerationOrchestratorV1,
    operation_id: [u8; 32],
) -> PreparedExternalWorkV1 {
    let prepared = {
        let mut state = orchestrator.state.lock().expect("orchestrator state");
        orchestrator
            .prepare_next_external_work_locked(&mut state, &BTreeSet::new(), &BTreeSet::new())
            .expect("prepare ingress work")
            .expect("one ingress claim")
    };
    assert!(matches!(
        &prepared,
        PreparedExternalWorkV1::Submit { identity, .. }
            if identity.identity == operation_id
    ));
    prepared
}

fn retained_envelope(
    orchestrator: &ModerationOrchestratorV1,
) -> (
    [u8; 32],
    u32,
    ModerationSignedTransactionV1,
    SignedEnvelopeTimingV1,
    StoredOutboxStateV1,
) {
    let state = orchestrator.state.lock().expect("orchestrator state");
    let [entry] = state.outbox.as_slice() else {
        panic!("one retained moderation envelope");
    };
    let request = moderation_transaction_request(&orchestrator.chain_id, entry)
        .expect("retained transaction request");
    let signed = moderation_signed_transaction(entry).expect("retained signed transaction");
    let transaction = signed
        .decode_for_request(&request)
        .expect("valid retained signed transaction");
    let timing = signed_envelope_timing(&transaction).expect("retained envelope timing");
    (
        entry.operation_id,
        entry.envelope_generation,
        signed,
        timing,
        entry.state,
    )
}

fn assert_finalized_authority_rejection_has_no_native_mutation(
    snapshot: ModerationFinalizedLedgerSnapshotV1,
    authenticated: AccountId,
    required: &AccountId,
    action: ModerationNativeActionV1,
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let finalized_height = snapshot.finalized_height;
    let reader = Arc::new(MockSnapshotReader::new(snapshot));
    let submitter = Arc::new(MockSubmitter::new(not_found(finalized_height)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "authority-negative.norito"),
        deps(reader, Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let action_label = action.label();

    let error = orchestrator
        .submit(authenticated.clone(), action, [0xE1; 32])
        .expect_err("non-ledger authority must fail closed");
    assert_eq!(
        error,
        ModerationOrchestratorError::AuthorityMismatch {
            action: action_label,
            authenticated: authenticated.to_string(),
            native: required.to_string(),
        }
    );
    assert_eq!(submitter.calls(), 0);
    let state = orchestrator.state.lock().expect("orchestrator state");
    assert!(state.operations.is_empty());
    assert!(state.outbox.is_empty());
    assert!(state.dead_letters.is_empty());
}

#[test]
fn duplicate_cross_replica_submission_reuses_one_transaction() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let first = ModerationOrchestratorV1::open(
        config(&temp, "first.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("first orchestrator");
    let second = ModerationOrchestratorV1::open(
        config(&temp, "second.norito"),
        deps(reader, Arc::clone(&submitter)),
    )
    .expect("second orchestrator");
    let authority = account(1);
    let action = policy_action(policy(1));

    let first_outcome = first
        .submit(authority.clone(), action.clone(), [0x11; 32])
        .expect("first submit");
    let second_outcome = second
        .submit(authority, action, [0x22; 32])
        .expect("second submit");

    assert_eq!(submitter.calls(), 1);
    assert_eq!(first_outcome.operation_id, second_outcome.operation_id);
    assert_eq!(first_outcome.transaction_id, second_outcome.transaction_id);
}

#[test]
fn finalize_sortition_rejects_non_policy_authority_without_mutation() {
    let governance = account(90);
    let imposter = account(91);
    let action =
        ModerationNativeActionV1::FinalizeSortition(FinalizeSorafsModerationSortition::new(
            "case-authority".to_owned(),
            "round-1".to_owned(),
            [0x31; 32],
            [0x32; 32],
            Vec::new(),
            Vec::new(),
        ));
    assert_finalized_authority_rejection_has_no_native_mutation(
        snapshot_with_policy(1, [1; 32], policy(1), governance.clone()),
        imposter,
        &governance,
        action,
    );
}

#[test]
fn selection_governed_actions_reject_non_selected_authority_without_mutation() {
    let governance = account(90);
    let imposter = account(91);
    let (awaiting, sortition_digest) = awaiting_acceptance_snapshot(2, [2; 32], governance.clone());
    assert_finalized_authority_rejection_has_no_native_mutation(
        awaiting,
        imposter.clone(),
        &governance,
        ModerationNativeActionV1::ActivateCase(ActivateSorafsModerationCase::new(
            "case-failover".to_owned(),
            "round-1".to_owned(),
            sortition_digest,
        )),
    );

    for action in [
        ModerationNativeActionV1::ResolveChallenge(ResolveSorafsModerationChallenge::new(
            "case-failover".to_owned(),
            "round-1".to_owned(),
            "challenge-authority".to_owned(),
            ModerationChallengeDecisionV1::Rejected,
        )),
        ModerationNativeActionV1::FinalizeCase(FinalizeSorafsModerationCase::new(
            "case-failover".to_owned(),
            "round-1".to_owned(),
        )),
    ] {
        assert_finalized_authority_rejection_has_no_native_mutation(
            activated_case_snapshot(2, [2; 32], governance.clone()),
            imposter.clone(),
            &governance,
            action,
        );
    }
}

#[test]
fn historical_operation_replay_precedes_rotated_finalized_authority() {
    let temp = tempfile::tempdir().expect("tempdir");
    let original_governance = account(90);
    let rotated_governance = account(91);
    let reader = Arc::new(MockSnapshotReader::new(snapshot_with_policy(
        1,
        [1; 32],
        policy(1),
        original_governance.clone(),
    )));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "authority-replay.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let action =
        ModerationNativeActionV1::FinalizeSortition(FinalizeSorafsModerationSortition::new(
            "case-authority-replay".to_owned(),
            "round-1".to_owned(),
            [0x41; 32],
            [0x42; 32],
            Vec::new(),
            Vec::new(),
        ));
    let first = orchestrator
        .submit(original_governance.clone(), action.clone(), [0xA1; 32])
        .expect("initial submission");
    assert!(!first.replay);
    assert_eq!(submitter.calls(), 1);

    let mut rotated_snapshot = snapshot_with_policy(2, [2; 32], policy(2), rotated_governance);
    rotated_snapshot.events[0].sequence = 2;
    reader.replace(rotated_snapshot);
    let replay = orchestrator
        .submit(original_governance, action, [0xA1; 32])
        .expect("retained historical replay");
    assert!(replay.replay);
    assert_eq!(replay.operation_id, first.operation_id);
    assert_eq!(submitter.calls(), 1);
}

#[test]
fn same_semantic_identity_with_different_action_is_rejected() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let orchestrator =
        ModerationOrchestratorV1::open(config(&temp, "checkpoint.norito"), deps(reader, submitter))
            .expect("orchestrator");
    let authority = account(1);
    orchestrator
        .submit(authority.clone(), policy_action(policy(1)), [0x11; 32])
        .expect("first submit");
    let mut conflicting = policy(1);
    conflicting.missing_commit_penalty_points = 11;

    let error = orchestrator
        .submit(authority, policy_action(conflicting), [0x22; 32])
        .expect_err("conflicting replay must fail");
    assert!(matches!(
        error,
        ModerationOrchestratorError::IdempotencyConflict { .. }
    ));
}

#[test]
fn stale_and_equivocating_finalized_cursors_fail_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(2, [2; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "checkpoint.norito"),
        deps(Arc::clone(&reader), submitter),
    )
    .expect("orchestrator");
    orchestrator.reconcile().expect("initial reconcile");

    reader.replace(empty_snapshot(1, [1; 32]));
    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::StaleFinalizedCursor { .. })
    ));

    reader.replace(empty_snapshot(2, [9; 32]));
    assert!(matches!(
        orchestrator.reconcile(),
        Err(ModerationOrchestratorError::FinalizedEquivocation { .. })
    ));
}

#[test]
fn every_external_collaborator_is_reentrant_without_holding_the_state_mutex() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let settlement = Arc::new(MockHandoffSink::default());
    let publication = Arc::new(MockHandoffSink::default());
    let probe = Arc::new(ReentrantLockProbe::default());
    let orchestrator = Arc::new(
        ModerationOrchestratorV1::open(
            config(&temp, "reentrant-collaborators.norito"),
            ModerationOrchestratorDepsV1 {
                checkpoint_store: Arc::new(MockCheckpointStore::default()),
                submitter: Arc::new(ProbedSubmitter {
                    inner: Arc::clone(&submitter),
                    probe: Arc::clone(&probe),
                }),
                snapshot_reader: Arc::new(ProbedSnapshotReader {
                    inner: Arc::clone(&reader),
                    probe: Arc::clone(&probe),
                }),
                settlement_sink: Arc::new(ProbedHandoffSink {
                    inner: Arc::clone(&settlement),
                    probe: Arc::clone(&probe),
                }),
                publication_sink: Arc::new(ProbedHandoffSink {
                    inner: Arc::clone(&publication),
                    probe: Arc::clone(&probe),
                }),
                panel_notification_sink: Arc::new(MockPanelNotificationSink::default()),
            },
        )
        .expect("orchestrator"),
    );
    probe.attach(&orchestrator);

    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x45; 32])
        .expect("sign and submit outside the mutex");
    orchestrator.reconcile().expect("lookup outside the mutex");

    let governance = account(99);
    let open = activated_case_snapshot(2, [2; 32], governance.clone());
    reader.replace(finalized_case_snapshot(open, 3, [3; 32], governance));
    orchestrator
        .reconcile()
        .expect("terminal sinks outside the mutex");

    assert!(probe.checks() >= 6);
    assert_eq!(settlement.delivered().len(), 1);
    assert_eq!(publication.delivered().len(), 1);
}

#[test]
fn blocking_signer_claim_allows_concurrent_duplicate_worker_to_exit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let inner = Arc::new(MockSubmitter::new(not_found(1)));
    let (entered_tx, entered_rx) = mpsc::channel();
    let blocking = Arc::new(BlockingSignSubmitter::new(Arc::clone(&inner), entered_tx));
    let orchestrator = Arc::new(
        ModerationOrchestratorV1::open(
            config(&temp, "blocking-duplicate-workers.norito"),
            ModerationOrchestratorDepsV1 {
                checkpoint_store: Arc::new(MockCheckpointStore::default()),
                submitter: blocking.clone(),
                snapshot_reader: reader,
                settlement_sink: Arc::new(MockHandoffSink::default()),
                publication_sink: Arc::new(MockHandoffSink::default()),
                panel_notification_sink: Arc::new(MockPanelNotificationSink::default()),
            },
        )
        .expect("orchestrator"),
    );
    seed_policy_operation(&orchestrator, 1, 1, [0x46; 32]);

    let first = {
        let orchestrator = Arc::clone(&orchestrator);
        thread::spawn(move || orchestrator.drive_external_work())
    };
    entered_rx
        .recv_timeout(core::time::Duration::from_secs(5))
        .expect("signer entered");
    let lock_was_free = orchestrator.state.try_lock().is_ok();
    let (duplicate_tx, duplicate_rx) = mpsc::channel();
    let duplicate = {
        let orchestrator = Arc::clone(&orchestrator);
        thread::spawn(move || {
            let result = orchestrator.drive_external_work();
            duplicate_tx.send(result).expect("signal duplicate worker");
        })
    };
    let duplicate_result = duplicate_rx.recv_timeout(core::time::Duration::from_secs(5));
    blocking.release();
    first
        .join()
        .expect("first worker thread")
        .expect("first worker finishes");
    duplicate.join().expect("duplicate worker thread");

    assert!(lock_was_free);
    duplicate_result
        .expect("duplicate worker exits while signer is blocked")
        .expect("duplicate worker exits without duplicate work");
    assert_eq!(inner.sign_calls(), 1);
    assert_eq!(inner.calls(), 1);
}

#[test]
fn generic_signed_envelope_contract_rejects_chain_ttl_nonce_metadata_and_action_substitution() {
    let chain_id = ChainId::from("moderation-orchestrator-test");
    let authority = account(1);
    let action = policy_action(policy(1));
    let request = ModerationTransactionRequestV1::new(
        chain_id.clone(),
        1,
        authority.clone(),
        action.clone(),
        [0x71; 32],
        7,
        [0x72; 32],
    )
    .expect("canonical generic request");
    let other_chain_request = ModerationTransactionRequestV1::new(
        ChainId::from("other-moderation-chain"),
        1,
        authority.clone(),
        action.clone(),
        [0x71; 32],
        7,
        [0x72; 32],
    )
    .expect("canonical cross-chain request");
    assert_ne!(request.operation_id, other_chain_request.operation_id);
    let next_generation_request = ModerationTransactionRequestV1::new(
        chain_id.clone(),
        2,
        authority.clone(),
        action.clone(),
        [0x71; 32],
        8,
        [0x73; 32],
    )
    .expect("canonical next-generation request");
    assert_eq!(request.operation_id, next_generation_request.operation_id);
    let mut zero_generation_request = request.clone();
    zero_generation_request.envelope_generation = 0;
    assert!(matches!(
        zero_generation_request.validate(),
        Err(ModerationOrchestratorError::InvalidAction(message))
            if message.contains("generation")
    ));
    let signer = key_for_authority(&authority);

    let exact_builder = || {
        TransactionBuilder::new(
            chain_id.clone(),
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
    };
    let sign_exact = |mut builder: TransactionBuilder, instruction: InstructionBox| {
        builder.set_ttl(core::time::Duration::from_millis(
            MODERATION_TRANSACTION_TTL_MS_V1,
        ));
        builder
            .with_instructions([instruction])
            .sign(signer.private_key())
    };

    let exact = sign_exact(exact_builder(), action.instruction());
    ModerationSignedTransactionV1::from_signed_transaction(&request, &exact)
        .expect("exact generic signed envelope");

    let wrong_chain = sign_exact(
        TransactionBuilder::new(
            ChainId::from("other-moderation-chain"),
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        ),
        action.instruction(),
    );
    assert_eq!(
        ModerationSignedTransactionV1::from_signed_transaction(&request, &wrong_chain),
        Err(ModerationSubmissionFailureV1::PermanentRejection),
    );

    let mut wrong_ttl_builder = exact_builder();
    wrong_ttl_builder.set_ttl(core::time::Duration::from_millis(
        MODERATION_TRANSACTION_TTL_MS_V1 + 1,
    ));
    let wrong_ttl = wrong_ttl_builder
        .with_instructions([action.instruction()])
        .sign(signer.private_key());
    assert_eq!(
        ModerationSignedTransactionV1::from_signed_transaction(&request, &wrong_ttl),
        Err(ModerationSubmissionFailureV1::PermanentRejection),
    );

    let mut nonce_builder = exact_builder();
    nonce_builder.set_ttl(core::time::Duration::from_millis(
        MODERATION_TRANSACTION_TTL_MS_V1,
    ));
    nonce_builder.set_nonce(NonZeroU32::new(9).expect("non-zero nonce"));
    let with_nonce = nonce_builder
        .with_instructions([action.instruction()])
        .sign(signer.private_key());
    assert_eq!(
        ModerationSignedTransactionV1::from_signed_transaction(&request, &with_nonce),
        Err(ModerationSubmissionFailureV1::PermanentRejection),
    );

    let mut metadata = Metadata::default();
    metadata.insert(
        "moderation_action_hint"
            .parse()
            .expect("valid metadata key"),
        Json::new("set_policy".to_owned()),
    );
    let with_metadata = sign_exact(
        exact_builder().with_metadata(metadata),
        action.instruction(),
    );
    assert_eq!(
        ModerationSignedTransactionV1::from_signed_transaction(&request, &with_metadata),
        Err(ModerationSubmissionFailureV1::PermanentRejection),
    );

    let substituted_action = ModerationNativeActionV1::FinalizeCase(
        FinalizeSorafsModerationCase::new("case-substitute".to_owned(), "round-1".to_owned()),
    );
    let substituted = sign_exact(exact_builder(), substituted_action.instruction());
    assert_eq!(
        ModerationSignedTransactionV1::from_signed_transaction(&request, &substituted),
        Err(ModerationSubmissionFailureV1::PermanentRejection),
    );
}

#[test]
fn expired_finalized_not_found_renews_one_generation_and_preserves_history() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "renew-expired.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x81; 32])
        .expect("initial submission");
    let (operation_id, generation, first_signed, first_timing, state) =
        retained_envelope(&orchestrator);
    assert_eq!(generation, 1);
    assert_eq!(state, StoredOutboxStateV1::Submitted);

    submitter.set_lookup(operation_id, first_signed.transaction_id, not_found(2));
    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        first_timing.expires_at_unix_ms,
    ));
    orchestrator
        .reconcile()
        .expect("renew after exact finalized absence");

    let (_, generation, second_signed, _, state) = retained_envelope(&orchestrator);
    assert_eq!(generation, 2);
    assert_eq!(state, StoredOutboxStateV1::Submitted);
    assert_ne!(second_signed.transaction_id, first_signed.transaction_id);
    assert_ne!(
        second_signed.canonical_bytes_digest,
        first_signed.canonical_bytes_digest
    );
    assert_eq!(submitter.sign_calls(), 2);
    assert_eq!(submitter.calls(), 2);
    let state = orchestrator.state.lock().expect("orchestrator state");
    let [entry] = state.outbox.as_slice() else {
        panic!("one renewed outbox entry");
    };
    let [retired] = entry.retired_envelopes.as_slice() else {
        panic!("one retired envelope");
    };
    assert_eq!(retired.generation, 1);
    assert_eq!(retired.transaction_id, first_signed.transaction_id);
    assert_eq!(
        retired.signed_transaction_digest,
        first_signed.canonical_bytes_digest
    );
    assert_eq!(
        retired.disposition,
        StoredRetiredEnvelopeDispositionV1::NotFound
    );
    assert_eq!(
        retired.record_digest,
        retired_envelope_record_digest(operation_id, retired)
    );
}

#[test]
fn expired_envelope_does_not_renew_for_positive_unknown_rejected_or_stale_absence() {
    let scenarios = [
        (
            "pending",
            ModerationSubmissionLookupV1::Pending {
                transaction_id: [0; 32],
            },
        ),
        (
            "applied",
            ModerationSubmissionLookupV1::Applied {
                transaction_id: [0; 32],
            },
        ),
        ("unknown", ModerationSubmissionLookupV1::Unknown),
        (
            "rejected",
            ModerationSubmissionLookupV1::Rejected {
                transaction_id: Some([0; 32]),
                observed_finalized_height: 2,
            },
        ),
        ("stale-not-found", not_found(2)),
    ];
    for (index, (label, lookup)) in scenarios.into_iter().enumerate() {
        let temp = tempfile::tempdir().expect("tempdir");
        let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
        let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
        let orchestrator = ModerationOrchestratorV1::open(
            config(&temp, &format!("no-renew-{label}.norito")),
            deps(Arc::clone(&reader), Arc::clone(&submitter)),
        )
        .expect("orchestrator");
        orchestrator
            .submit(
                account(1),
                policy_action(policy(1)),
                [u8::try_from(index).unwrap_or(0).saturating_add(1); 32],
            )
            .expect("initial submission");
        let (operation_id, _, signed, timing, _) = retained_envelope(&orchestrator);
        let exact_lookup = match lookup {
            ModerationSubmissionLookupV1::Pending { .. } => ModerationSubmissionLookupV1::Pending {
                transaction_id: signed.transaction_id,
            },
            ModerationSubmissionLookupV1::Applied { .. } => ModerationSubmissionLookupV1::Applied {
                transaction_id: signed.transaction_id,
            },
            ModerationSubmissionLookupV1::Rejected {
                observed_finalized_height,
                ..
            } => ModerationSubmissionLookupV1::Rejected {
                transaction_id: Some(signed.transaction_id),
                observed_finalized_height,
            },
            other => other,
        };
        submitter.set_lookup(operation_id, signed.transaction_id, exact_lookup);
        let finalized_height = if label == "stale-not-found" { 3 } else { 2 };
        reader.replace(empty_snapshot_at(
            finalized_height,
            [u8::try_from(finalized_height).unwrap_or(9); 32],
            timing.expires_at_unix_ms.saturating_add(1),
        ));
        orchestrator
            .reconcile()
            .expect("expired non-renewal reconciliation");
        assert_eq!(submitter.sign_calls(), 1, "{label}");
        let state = orchestrator.state.lock().expect("orchestrator state");
        if label == "rejected" {
            assert!(state.outbox.is_empty(), "{label}");
            assert_eq!(
                state.operations[0].status,
                StoredOperationStatusV1::Rejected
            );
        } else {
            let [entry] = state.outbox.as_slice() else {
                panic!("{label}: one retained envelope");
            };
            assert_eq!(entry.envelope_generation, 1, "{label}");
            assert!(entry.retired_envelopes.is_empty(), "{label}");
            if matches!(label, "unknown" | "stale-not-found") {
                assert_eq!(entry.state, StoredOutboxStateV1::Ambiguous, "{label}");
            }
        }
    }
}

#[test]
fn ambiguous_submission_never_renews_without_exact_finalized_absence() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(ModerationSubmissionLookupV1::Unknown));
    submitter.set_failure(Some(ModerationSubmissionFailureV1::Ambiguous));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "ambiguous-no-renew.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x82; 32])
        .expect("ambiguous submission retained");
    let (_, _, _, timing, state) = retained_envelope(&orchestrator);
    assert_eq!(state, StoredOutboxStateV1::Ambiguous);
    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        timing.expires_at_unix_ms.saturating_add(1),
    ));
    orchestrator
        .reconcile()
        .expect("unknown lookup remains ambiguous");
    let (_, generation, _, _, state) = retained_envelope(&orchestrator);
    assert_eq!(generation, 1);
    assert_eq!(state, StoredOutboxStateV1::Ambiguous);
    assert_eq!(submitter.sign_calls(), 1);
}

#[test]
fn late_applied_retired_envelope_fences_new_generation_until_semantic_finality() {
    let temp = tempfile::tempdir().expect("tempdir");
    let authority = account(1);
    let active_policy = policy(1);
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let orchestrator = ModerationOrchestratorV1::open(
        config(&temp, "late-old-envelope.norito"),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(authority.clone(), policy_action(active_policy), [0x83; 32])
        .expect("initial submission");
    let (operation_id, _, first_signed, first_timing, _) = retained_envelope(&orchestrator);
    submitter.set_lookup(operation_id, first_signed.transaction_id, not_found(2));
    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        first_timing.expires_at_unix_ms,
    ));
    orchestrator.reconcile().expect("renew envelope");
    let (_, generation, second_signed, second_timing, _) = retained_envelope(&orchestrator);
    assert_eq!(generation, 2);

    submitter.set_lookup(
        operation_id,
        first_signed.transaction_id,
        ModerationSubmissionLookupV1::Pending {
            transaction_id: first_signed.transaction_id,
        },
    );
    submitter.set_lookup(operation_id, second_signed.transaction_id, not_found(3));
    reader.replace(empty_snapshot_at(
        3,
        [3; 32],
        second_timing.expires_at_unix_ms.saturating_add(1),
    ));
    orchestrator
        .reconcile()
        .expect("late old pending result fences replacement");
    {
        let state = orchestrator.state.lock().expect("orchestrator state");
        let [entry] = state.outbox.as_slice() else {
            panic!("fenced renewed entry");
        };
        assert_eq!(entry.envelope_generation, 2);
        assert_eq!(
            entry.retired_envelopes[0].disposition,
            StoredRetiredEnvelopeDispositionV1::Pending
        );
        assert_eq!(
            state.operations[0].transaction_id,
            Some(first_signed.transaction_id)
        );
    }
    assert_eq!(submitter.sign_calls(), 2);
    assert_eq!(submitter.calls(), 2);

    submitter.set_lookup(
        operation_id,
        first_signed.transaction_id,
        ModerationSubmissionLookupV1::Applied {
            transaction_id: first_signed.transaction_id,
        },
    );
    reader.replace(empty_snapshot_at(
        4,
        [4; 32],
        second_timing
            .expires_at_unix_ms
            .saturating_add(MODERATION_TRANSACTION_TTL_MS_V1),
    ));
    orchestrator
        .reconcile()
        .expect("late old application makes the history fence terminal");
    {
        let state = orchestrator.state.lock().expect("orchestrator state");
        assert_eq!(
            state.outbox[0].retired_envelopes[0].disposition,
            StoredRetiredEnvelopeDispositionV1::Applied
        );
    }

    submitter.set_lookup(operation_id, first_signed.transaction_id, not_found(5));
    reader.replace(empty_snapshot_at(
        5,
        [5; 32],
        second_timing
            .expires_at_unix_ms
            .saturating_add(MODERATION_TRANSACTION_TTL_MS_V1.saturating_mul(2)),
    ));
    orchestrator
        .reconcile()
        .expect("applied history fence is sticky");
    assert_eq!(retained_envelope(&orchestrator).1, 2);
    assert_eq!(submitter.sign_calls(), 2);

    let mut finalized = snapshot_with_policy(6, [6; 32], active_policy, authority);
    finalized.finalized_at_unix_ms = second_timing
        .expires_at_unix_ms
        .saturating_add(MODERATION_TRANSACTION_TTL_MS_V1.saturating_mul(3));
    reader.replace(finalized);
    orchestrator
        .reconcile()
        .expect("authoritative semantic effect finalizes operation");
    let state = orchestrator.state.lock().expect("orchestrator state");
    assert!(state.outbox.is_empty());
    assert_eq!(
        state.operations[0].status,
        StoredOperationStatusV1::Finalized
    );
    assert_eq!(
        state.operations[0].transaction_id,
        Some(first_signed.transaction_id)
    );
}

#[test]
fn restart_recovers_retired_generation_after_signer_outage() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let checkpoint = config(&temp, "retired-before-resign.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x84; 32])
        .expect("initial submission");
    let (operation_id, _, first_signed, first_timing, _) = retained_envelope(&orchestrator);
    submitter.set_lookup(operation_id, first_signed.transaction_id, not_found(2));
    submitter.set_sign_failure(Some(ModerationSubmissionFailureV1::RuntimeUnavailable));
    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        first_timing.expires_at_unix_ms,
    ));
    orchestrator
        .reconcile()
        .expect("persist retired generation despite signer outage");
    {
        let state = orchestrator.state.lock().expect("orchestrator state");
        let [entry] = state.outbox.as_slice() else {
            panic!("one retired ready entry");
        };
        assert_eq!(entry.envelope_generation, 2);
        assert_eq!(entry.state, StoredOutboxStateV1::Ready);
        assert_eq!(entry.retired_envelopes.len(), 1);
        assert!(entry.transaction_id.is_none());
    }
    drop(orchestrator);

    submitter.set_sign_failure(None);
    let restarted =
        ModerationOrchestratorV1::open(checkpoint, deps(reader, Arc::clone(&submitter)))
            .expect("restart from retired ready generation");
    restarted
        .reconcile()
        .expect("sign and submit the next generation after restart");
    let (_, generation, second_signed, _, state) = retained_envelope(&restarted);
    assert_eq!(generation, 2);
    assert_eq!(state, StoredOutboxStateV1::Submitted);
    assert_ne!(second_signed.transaction_id, first_signed.transaction_id);
    assert_eq!(submitter.sign_calls(), 3);
}

#[test]
fn renewed_envelope_restart_replays_byte_identical_bytes_without_resigning() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let checkpoint = config(&temp, "renewed-byte-identical.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x85; 32])
        .expect("initial submission");
    let (operation_id, _, first_signed, first_timing, _) = retained_envelope(&orchestrator);
    submitter.set_lookup(operation_id, first_signed.transaction_id, not_found(2));
    submitter.set_failure(Some(ModerationSubmissionFailureV1::NotSubmittedUnavailable));
    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        first_timing.expires_at_unix_ms,
    ));
    orchestrator
        .reconcile()
        .expect("retain renewed envelope after definite non-submission");
    let (_, generation, retained, _, state) = retained_envelope(&orchestrator);
    assert_eq!(generation, 2);
    assert_eq!(state, StoredOutboxStateV1::Signed);
    assert_eq!(submitter.sign_calls(), 2);
    drop(orchestrator);

    submitter.set_failure(None);
    let restarted =
        ModerationOrchestratorV1::open(checkpoint, deps(reader, Arc::clone(&submitter)))
            .expect("restart with renewed retained bytes");
    restarted
        .reconcile()
        .expect("replay exact renewed envelope");
    let (_, generation, replayed, _, state) = retained_envelope(&restarted);
    assert_eq!(generation, 2);
    assert_eq!(state, StoredOutboxStateV1::Submitted);
    assert_eq!(replayed, retained);
    assert_eq!(submitter.sign_calls(), 2);
}

#[test]
fn tampered_retired_envelope_history_fails_closed_on_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(1)));
    let checkpoint = config(&temp, "tampered-retired-history.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    orchestrator
        .submit(account(1), policy_action(policy(1)), [0x86; 32])
        .expect("initial submission");
    let (operation_id, _, first_signed, first_timing, _) = retained_envelope(&orchestrator);
    submitter.set_lookup(operation_id, first_signed.transaction_id, not_found(2));
    reader.replace(empty_snapshot_at(
        2,
        [2; 32],
        first_timing.expires_at_unix_ms,
    ));
    orchestrator.reconcile().expect("renew envelope");
    drop(orchestrator);

    let original = fs::read(&checkpoint.checkpoint_path).expect("read checkpoint");
    for tamper in 0_u8..3 {
        let mut state: ModerationOrchestratorCheckpointV1 =
            norito::decode_from_bytes(&original).expect("decode checkpoint");
        let retired = state.outbox[0]
            .retired_envelopes
            .first_mut()
            .expect("retired history");
        match tamper {
            0 => retired.transaction_id[0] ^= 0x80,
            1 => retired.signed_transaction_digest[0] ^= 0x80,
            2 => retired.record_digest[0] ^= 0x80,
            _ => unreachable!(),
        }
        write_atomic(
            &checkpoint.checkpoint_path,
            &norito::to_bytes(&state).expect("encode tampered history"),
        )
        .expect("write tampered history");
        assert!(matches!(
            ModerationOrchestratorV1::open(
                checkpoint.clone(),
                deps(Arc::clone(&reader), Arc::clone(&submitter)),
            ),
            Err(ModerationOrchestratorError::CheckpointCorrupt(_))
        ));
        write_atomic(&checkpoint.checkpoint_path, &original).expect("restore checkpoint");
    }
}

#[test]
fn envelope_generation_increment_fails_closed_on_overflow() {
    assert_eq!(
        next_envelope_generation(u32::MAX),
        Err(ModerationOrchestratorError::GenerationOverflow)
    );
}

#[test]
fn restart_reconciles_crash_before_ingress_without_replacing_signed_bytes() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let checkpoint = config(&temp, "crash-before-ingress.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x47; 32]);
    execute_one_prepared_sign(&orchestrator, operation_id);
    let interrupted = prepare_one_submit(&orchestrator, operation_id);
    let retained = match &interrupted {
        PreparedExternalWorkV1::Submit { signed, .. } => signed.clone(),
        _ => unreachable!("submit claim"),
    };
    drop(interrupted);
    drop(orchestrator);

    reader.replace(empty_snapshot(2, [2; 32]));
    let restarted =
        ModerationOrchestratorV1::open(checkpoint, deps(reader, Arc::clone(&submitter)))
            .expect("restart");
    restarted
        .reconcile()
        .expect("lookup proves no ingress before exact retry");

    let state = restarted.state.lock().expect("restarted state");
    let entry = state
        .outbox
        .iter()
        .find(|entry| entry.operation_id == operation_id)
        .expect("submitted entry");
    assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
    assert_eq!(
        moderation_signed_transaction(entry).expect("retained exact envelope"),
        retained
    );
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 1);
}

#[test]
fn restart_reconciles_crash_after_ingress_effect_without_duplicate_submit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let reader = Arc::new(MockSnapshotReader::new(empty_snapshot(1, [1; 32])));
    let submitter = Arc::new(MockSubmitter::new(not_found(2)));
    let checkpoint = config(&temp, "crash-after-ingress.norito");
    let orchestrator = ModerationOrchestratorV1::open(
        checkpoint.clone(),
        deps(Arc::clone(&reader), Arc::clone(&submitter)),
    )
    .expect("orchestrator");
    let operation_id = seed_policy_operation(&orchestrator, 1, 1, [0x48; 32]);
    execute_one_prepared_sign(&orchestrator, operation_id);
    let interrupted = prepare_one_submit(&orchestrator, operation_id);
    let retained = match &interrupted {
        PreparedExternalWorkV1::Submit {
            request, signed, ..
        } => {
            submitter
                .submit_signed(request, signed)
                .expect("ingress effect before crash");
            signed.clone()
        }
        _ => unreachable!("submit claim"),
    };
    drop(interrupted);
    drop(orchestrator);

    reader.replace(empty_snapshot(2, [2; 32]));
    let restarted =
        ModerationOrchestratorV1::open(checkpoint, deps(reader, Arc::clone(&submitter)))
            .expect("restart");
    restarted
        .reconcile()
        .expect("lookup finds the pre-crash ingress effect");

    let state = restarted.state.lock().expect("restarted state");
    let entry = state
        .outbox
        .iter()
        .find(|entry| entry.operation_id == operation_id)
        .expect("submitted entry");
    assert_eq!(entry.state, StoredOutboxStateV1::Submitted);
    assert_eq!(
        moderation_signed_transaction(entry).expect("retained exact envelope"),
        retained
    );
    assert_eq!(submitter.sign_calls(), 1);
    assert_eq!(submitter.calls(), 1);
}
