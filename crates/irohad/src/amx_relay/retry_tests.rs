//! Authenticated rejection replacement and bounded exhaustion through the existing journal.

use super::super::crash::{self, CUTS, INTERRUPTED, InterruptedStore};
use super::*;
use iroha::workflow::{
    BuiltStepPayload, DriverIdentityV1, FileWorkflowStorage, SignedStepTransaction, StepContext,
    StepDescriptorV1, StepFailure, TransactionStateV1, WorkflowAccount, WorkflowBindingV1,
    WorkflowClock, WorkflowDriver, WorkflowEngine, WorkflowErrorCode, WorkflowJournalV1,
    WorkflowKindV1, WorkflowPlanV1, WorkflowRunOptions, WorkflowStorage, WorkflowStorageDurability,
};
use iroha_data_model::{
    executor::ValidationFail, sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::error::TransactionRejectionReason,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::AtomicU64,
    time::Duration,
};

struct RetrySource {
    proofs: BTreeMap<u64, SumeragiFinalityProof>,
    identities: Vec<TransactionIdentityV1>,
    sent: Arc<AtomicUsize>,
}
impl Source for RetrySource {
    fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>> {
        // One block per transport submission. A crash before transport must
        // not expose the precomputed future certificate through the tip hint.
        Box::pin(async { Ok(1 + self.sent.load(Ordering::Relaxed) as u64) })
    }
    fn locate(&self, hash: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>> {
        Box::pin(async move {
            Ok(self
                .identities
                .iter()
                .take(self.sent.load(Ordering::Relaxed))
                .position(|identity| &identity.signed_transaction_hash == Hash::from(hash).as_ref())
                .map_or(Location::Absent, |index| {
                    Location::Observed(Some(index as u64 + 2))
                }))
        })
    }
    fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>> {
        Box::pin(async move {
            self.proofs
                .get(&height.get())
                .cloned()
                .map(|proof| ProofInput::Fixture(Box::new(proof)))
                .ok_or_else(|| eyre!("no unrelated successor exists"))
        })
    }
}
struct Account {
    transactions: Vec<SignedTransaction>,
    identities: Vec<TransactionIdentityV1>,
    // External effects outlive the interrupted relay process. Keep only the
    // public identity in the test's independent signer and transport receipts.
    receipts: Option<PathBuf>,
    signs: AtomicUsize,
    sent: Arc<AtomicUsize>,
}
impl Account {
    fn receipt(identity: &TransactionIdentityV1) -> Vec<u8> {
        norito::encode_canonical(&[identity.signed_transaction_hash, identity.entrypoint_hash])
            .unwrap()
    }

    fn record_once(&self, name: &str, identity: &TransactionIdentityV1) {
        use std::io::Write as _;
        if let Some(root) = &self.receipts {
            let mut file = std::fs::File::create_new(root.join(name)).unwrap();
            file.write_all(&Self::receipt(identity)).unwrap();
            file.sync_all().unwrap();
        }
    }
}

impl WorkflowAccount for Account {
    fn binding(&self) -> WorkflowBindingV1 {
        WorkflowBindingV1 {
            network: "relay_retry_fixture".into(),
            authority: "relay_funder_fixture".into(),
        }
    }
    fn sign<'a>(
        &'a self,
        payload: &'a [u8],
    ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
        Box::pin(async move {
            let index = self
                .transactions
                .iter()
                .position(|transaction| {
                    norito::encode_canonical(transaction.payload()).unwrap() == payload
                })
                .unwrap();
            assert_eq!(self.signs.fetch_add(1, Ordering::Relaxed), index);
            self.record_once("signed", &self.identities[index]);
            Ok(SignedStepTransaction {
                signed_transaction: self.transactions[index].encode_wire_v1().unwrap(),
                identity: self.identities[index],
            })
        })
    }
    fn identify(&self, bytes: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
        self.transactions
            .iter()
            .position(|transaction| transaction.encode_wire_v1().unwrap() == bytes)
            .map(|index| self.identities[index])
            .ok_or_else(|| {
                StepFailure::new(WorkflowErrorCode::BindingMismatch, "unknown fixture bytes")
            })
    }
}
impl WorkflowLedger for Account {
    fn dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        Box::pin(async move {
            assert_eq!(self.identify(bytes).unwrap(), *identity);
            let index = self.sent.fetch_add(1, Ordering::Relaxed);
            assert_eq!(self.identities[index], *identity);
            self.record_once("admitted", identity);
            DispatchOutcome::Accepted
        })
    }
    fn committed_outcome<'a>(
        &'a self,
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        panic!("only proof-gated outcome adapter may decide")
    }
}
struct ReauthenticatedDriver {
    payload: Mutex<Option<Vec<u8>>>,
    ordinal: u8,
}
impl WorkflowDriver for ReauthenticatedDriver {
    fn identity(&self) -> DriverIdentityV1 {
        super::super::driver_identity()
    }
    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            // Like the production move-only intent, each acquisition prepares only one carrier.
            let payload = self.payload.lock().unwrap().take().ok_or_else(|| {
                StepFailure::new(
                    WorkflowErrorCode::LocalResourceUnavailable,
                    "requires the next authenticated source acquisition",
                )
            })?;
            assert_eq!(context.identity_ordinal, self.ordinal);
            Ok(BuiltStepPayload {
                intent_digest: context.descriptor.intent_digest,
                unsigned_payload: payload,
            })
        })
    }
}
#[derive(Default)]
struct Clock(AtomicU64);
impl WorkflowClock for Clock {
    fn now_unix_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
    fn sleep(&self, duration: Duration) -> WorkflowFuture<'_, ()> {
        Box::pin(async move {
            self.0.fetch_add(
                u64::try_from(duration.as_millis()).expect("fixture duration fits u64"),
                Ordering::Relaxed,
            );
        })
    }
}

fn retry_fixture(
    rejections: &[bool],
    receipts: Option<&Path>,
) -> (RelayLedger, Arc<Account>, Hash) {
    let mut fixture = NativeFinalityFixture::start("relay-funded-replacement");
    let verifier = fixture.verifier();
    let mut proofs: BTreeMap<_, _> = [(1, fixture.genesis_proof().clone())].into();
    let mut transactions = Vec::new();
    for rejected in rejections {
        let mut block = fixture.block_with_submitted_work(fixture.next_header());
        transactions.push(block.external_transactions().next().unwrap().clone());
        if *rejected {
            NativeFinalityFixture::install_network_results(
                &mut block,
                vec![Err(TransactionRejectionReason::Validation(
                    ValidationFail::NotPermitted("fixture fee funding unavailable".into()),
                ))],
            );
        }
        let proof = fixture.certify(block);
        proofs.insert(proof.height(), proof);
    }
    let identities: Vec<_> = transactions
        .iter()
        .map(|transaction| TransactionIdentityV1 {
            signed_transaction_hash: *Hash::from(transaction.hash()).as_ref(),
            entrypoint_hash: *Hash::from(transaction.hash_as_entrypoint()).as_ref(),
        })
        .collect();
    let count = |name: &str| {
        let Some(root) = receipts else { return 0 };
        assert_eq!(identities.len(), 1);
        let path = root.join(name);
        if !path.try_exists().unwrap() {
            return 0;
        }
        assert_eq!(
            std::fs::read(path).unwrap(),
            Account::receipt(&identities[0])
        );
        1
    };
    let signs = count("signed");
    let sent = Arc::new(AtomicUsize::new(count("admitted")));
    let account = Arc::new(Account {
        transactions,
        identities: identities.clone(),
        receipts: receipts.map(Path::to_path_buf),
        signs: AtomicUsize::new(signs),
        sent: sent.clone(),
    });
    let Executable::Instructions(instructions) = account.transactions[0].instructions() else {
        panic!("native fixture")
    };
    let digest = instruction_digest(&instructions[0]).unwrap();
    let ledger = RelayLedger {
        source: Arc::new(RetrySource {
            proofs,
            identities,
            sent,
        }),
        dispatch: account.clone(),
        custody: match receipts {
            Some(root) => Arc::new(
                PendingCustody::open(
                    root.join("pending"),
                    iroha_crypto::KeyPair::from_seed(
                        vec![71; 32],
                        iroha_crypto::Algorithm::Ed25519,
                    ),
                    account.transactions[0].authority().clone(),
                    verifier.clone(),
                    16,
                )
                .unwrap(),
            ),
            None => {
                PendingCustody::for_test(&verifier, account.transactions[0].authority().clone())
            }
        },
        original: verifier.into_genesis_verifier(),
        network: fixture.network_id(),
        authority: account.transactions[0].authority().clone(),
        fee_payment: account.transactions[0].fee_payment_intent().clone(),
        instruction: Mutex::new(None).into(),
        approval: Mutex::new(None).into(),
        source_plan: Mutex::new(None).into(),
        handoff: Mutex::new(None).into(),
        test_lease: Mutex::new(None).into(),
        max_reads: 8,
        reads: AtomicUsize::new(0).into(),
    };
    (ledger, account, digest)
}

async fn replacement_case(rejections: &[bool]) {
    let (ledger, account, digest) = retry_fixture(rejections, None);
    let ledger = Arc::new(ledger);
    let directory = tempfile::tempdir().unwrap();
    let plan = WorkflowPlanV1 {
        kind: WorkflowKindV1::AmxRelay,
        instance: "exact_source".into(),
        driver: super::super::driver_identity(),
        request_context_digest: [8; 32],
        steps: vec![
            StepDescriptorV1::transaction("relay", [8; 32])
                .with_max_transaction_identities(super::super::MAX_CARRIER_IDENTITIES),
        ],
    };
    // Reopen the durable workflow journal on each acquisition. No in-memory
    // workflow handle or local clock state can carry an earlier verdict.
    let reopen = || {
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("relay")).unwrap());
        WorkflowEngine::new(
            storage,
            account.clone(),
            ledger.clone(),
            Arc::new(Clock::default()),
        )
        .workflow(plan.clone())
        .unwrap()
    };
    let options = WorkflowRunOptions {
        observation_timeout: Duration::from_millis(2),
        poll_interval: Duration::from_millis(1),
        retransmit_identical_bytes: true,
        retry_rejected_step: true,
    };
    for (index, rejected) in rejections.iter().enumerate() {
        ledger.begin_test_observation(digest, None).unwrap();
        let driver = ReauthenticatedDriver {
            payload: Mutex::new(Some(
                norito::encode_canonical(account.transactions[index].payload()).unwrap(),
            )),
            ordinal: u8::try_from(index).expect("fixture index fits u8") + 1,
        };
        let result = reopen().run(&driver, &options).await;
        if *rejected {
            let error = result.unwrap_err();
            assert!(
                error
                    .progress
                    .unwrap()
                    .partial_completion
                    .confirmed_steps
                    .is_empty()
            );
        } else {
            assert_eq!(result.unwrap().partial_completion.confirmed_steps, vec![0]);
        }
        assert_eq!(account.signs.load(Ordering::Relaxed), index + 1);
        assert_eq!(account.sent.load(Ordering::Relaxed), index + 1);
    }
    if rejections.last() == Some(&false) {
        // A lost local success acknowledgement must not spend a new carrier.
        ledger.begin_test_observation(digest, None).unwrap();
        let driver = ReauthenticatedDriver {
            payload: Mutex::new(None),
            ordinal: 0,
        };
        let progress = reopen().run(&driver, &options).await.unwrap();
        assert_eq!(progress.partial_completion.confirmed_steps, vec![0]);
        let attempts = &progress.steps[0].identities;
        assert_eq!(attempts.len(), rejections.len());
        let last = attempts.last().unwrap().identity.as_ref().unwrap();
        assert_eq!(last, account.identities.last().unwrap());
        assert!(matches!(
            ledger.committed_outcome(last).await,
            CommittedOutcome::Applied { .. }
        ));
        assert_eq!(account.signs.load(Ordering::Relaxed), rejections.len());
        assert_eq!(account.sent.load(Ordering::Relaxed), rejections.len());
    }
    assert!(
        account.signs.load(Ordering::Relaxed) <= usize::from(super::super::MAX_CARRIER_IDENTITIES)
    );
}

#[tokio::test]
async fn relay_authenticated_rejection_allows_funded_fresh_source_retry() {
    replacement_case(&[true, false]).await;
}

#[tokio::test]
async fn relay_last_funded_carrier_survives_restart_and_lost_completion_acknowledgement() {
    replacement_case(&[true, true, false]).await;
}

#[tokio::test]
async fn relay_replacement_bound_exhaustion_never_claims_delivery() {
    replacement_case(&[true, true, true]).await;
}

// Exercise the real relay adapter and file workflow. Only the transport
// response is scripted. The one admitted send still needs a native proof.
struct Transport {
    account: Arc<Account>,
    response: DispatchOutcome,
    calls: AtomicUsize,
}
impl WorkflowLedger for Transport {
    fn dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        identity: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        Box::pin(async move {
            assert_eq!(self.account.identify(bytes).unwrap(), *identity);
            assert_eq!(self.calls.fetch_add(1, Ordering::Relaxed), 0);
            self.response.clone()
        })
    }
    fn committed_outcome<'a>(
        &'a self,
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        panic!("transport cannot confirm delivery")
    }
}

#[tokio::test]
async fn validated_backpressure_preserves_signed_custody_and_prior_ambiguity_on_restart() {
    use iroha::workflow::contract::MAX_DISPATCHES_PER_IDENTITY_V1;

    let directory = tempfile::tempdir().unwrap();
    let (mut ledger, account, digest) = retry_fixture(&[false], None);
    let identity = account.identities[0];
    let signed = account.transactions[0].encode_wire_v1().unwrap();
    let driver = ReauthenticatedDriver {
        payload: Mutex::new(Some(
            norito::encode_canonical(account.transactions[0].payload()).unwrap(),
        )),
        ordinal: 1,
    };
    let plan = WorkflowPlanV1 {
        kind: WorkflowKindV1::AmxRelay,
        instance: "backpressure".into(),
        driver: super::super::driver_identity(),
        request_context_digest: *digest.as_ref(),
        steps: vec![StepDescriptorV1::transaction("relay", *digest.as_ref())],
    };
    let refusals = MAX_DISPATCHES_PER_IDENTITY_V1 + 1;
    // Lose a response after repeated deferral. Another definite deferral
    // cannot undo the possible admission. A read-only turn must not resend.
    for turn in 0..=refusals + 3 {
        let admit = turn == refusals + 3;
        let read_only = turn == refusals + 2;
        let transport = Arc::new(Transport {
            account: account.clone(),
            response: if turn == refusals {
                DispatchOutcome::Ambiguous {
                    detail: "response lost".into(),
                }
            } else {
                DispatchOutcome::NotAdmitted {
                    code: WorkflowErrorCode::LocalResourceUnavailable,
                    detail: "validated queue backpressure".into(),
                }
            },
            calls: AtomicUsize::new(0),
        });
        ledger.dispatch = if admit {
            account.clone()
        } else {
            transport.clone()
        };
        ledger.custody = ledger.custody.reopen_for_test();
        ledger.begin_test_observation(digest, None).unwrap();
        let current = Arc::new(ledger.clone());
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("relay")).unwrap());
        let handle = WorkflowEngine::new(
            storage.clone(),
            Arc::new(RelayAccount {
                account: account.clone(),
                ledger: current.clone(),
            }),
            current,
            Arc::new(Clock::default()),
        )
        .workflow(plan.clone())
        .unwrap();
        let result = handle
            .run(
                &driver,
                &WorkflowRunOptions {
                    observation_timeout: Duration::ZERO,
                    poll_interval: Duration::from_millis(1),
                    retransmit_identical_bytes: turn > refusals && !read_only,
                    retry_rejected_step: false,
                },
            )
            .await;
        assert_eq!(account.signs.load(Ordering::Relaxed), 1);
        assert_eq!(account.sent.load(Ordering::Relaxed), usize::from(admit));
        assert_eq!(
            transport.calls.load(Ordering::Relaxed),
            usize::from(!admit && !read_only)
        );
        let journal =
            WorkflowJournalV1::decode_record(&storage.load(&handle.id()).unwrap().unwrap())
                .unwrap();
        let operation = journal.steps[0].transaction.as_ref().unwrap();
        assert_eq!(operation.attempts.len(), 1);
        let attempt = &operation.attempts[0];
        assert_eq!(attempt.identity, Some(identity));
        if admit {
            assert_eq!(result.unwrap().partial_completion.confirmed_steps, [0]);
            assert_eq!(
                (attempt.dispatch_ordinal, attempt.possible_admissions),
                (3, 2)
            );
            assert_eq!(attempt.evidence.as_ref().unwrap().block_height, Some(2));
            break;
        }
        let error = result.unwrap_err();
        assert_eq!(operation.signed_transaction.as_ref(), Some(&signed));
        assert!(attempt.evidence.is_none());
        let saved = ledger
            .custody
            .load(&Slot::Pending(ledger.carrier_key().unwrap()))
            .unwrap()
            .unwrap();
        assert_eq!(saved.progress, Progress::SignedCarrier { identity });
        if turn < refusals {
            assert_eq!(
                operation.state,
                TransactionStateV1::Signed,
                "validated backpressure must retain a never-admitted signed carrier"
            );
            assert_eq!(error.code, WorkflowErrorCode::LocalResourceUnavailable);
            assert_eq!(
                (attempt.dispatch_ordinal, attempt.possible_admissions),
                (0, 0)
            );
        } else {
            assert_eq!(operation.state, TransactionStateV1::OutcomeUnknown);
            assert_eq!(error.code, WorkflowErrorCode::SubmissionOutcomeUnknown);
            assert_eq!(
                attempt.dispatch_ordinal,
                if turn == refusals { 1 } else { 2 }
            );
            assert_eq!(attempt.possible_admissions, 1);
        }
    }
}

#[tokio::test]
async fn relay_reopens_each_durable_workflow_boundary_with_one_exact_effect() {
    use TransactionStateV1 as S;
    const CHILD: &str = "IROHA_TEST_AMX_RELAY_CRASH_CUT";
    if let Ok(index) = std::env::var(CHILD) {
        let index = index.parse::<usize>().unwrap();
        let root = std::env::current_dir().unwrap();
        run_boundary(&root, index, Interruption::Crash).await;
        panic!("isolated relay missed the publication boundary");
    }
    let module = module_path!().split_once("::").unwrap().1;
    for (index, (cut, after)) in CUTS.into_iter().enumerate() {
        // Check both an ambiguous store error and abrupt process exit.
        let refused = tempfile::tempdir().unwrap();
        run_boundary(refused.path(), index, Interruption::WriteUncertain).await;
        run_boundary(refused.path(), index, Interruption::Resume).await;

        let crashed = tempfile::tempdir().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!(
                "{module}::relay_reopens_each_durable_workflow_boundary_with_one_exact_effect"
            ))
            .env(CHILD, index.to_string())
            .current_dir(crashed.path())
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(INTERRUPTED),
            "child missed {cut:?} after={after}"
        );
        let receipt = crashed.path().join(format!("relay.crash-{index}"));
        let id = std::fs::read_to_string(&receipt).unwrap();
        assert_eq!(id.len(), 64);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(receipt).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        let path = crashed.path().join("relay").join(&id).join("journal");
        let journal = WorkflowJournalV1::decode_record(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(journal.id().to_hex(), id);
        let durable = match (cut, after) {
            (S::Pending, false) => S::Submitting,
            (S::Finalized, false) => S::Pending,
            (state, true) => state,
            _ => panic!("missing expected predecessor"),
        };
        assert_eq!(
            journal.steps[0].transaction.as_ref().unwrap().state,
            durable
        );
        run_boundary(crashed.path(), index, Interruption::Resume).await;
    }
}

enum Interruption {
    WriteUncertain,
    Crash,
    Resume,
}

async fn run_boundary(root: &Path, index: usize, mode: Interruption) {
    let (cut, after) = CUTS[index];
    let (ledger, account, digest) = retry_fixture(&[false], Some(root));
    let path = root.join("relay");
    let plan = WorkflowPlanV1 {
        kind: WorkflowKindV1::AmxRelay,
        instance: "interrupted_source".into(),
        driver: super::super::driver_identity(),
        request_context_digest: *digest.as_ref(),
        steps: vec![StepDescriptorV1::transaction("relay", *digest.as_ref())],
    };
    let options = WorkflowRunOptions {
        observation_timeout: Duration::from_millis(2),
        poll_interval: Duration::from_millis(1),
        retransmit_identical_bytes: true,
        retry_rejected_step: true,
    };
    let restart = matches!(mode, Interruption::Resume);
    let files: Arc<dyn WorkflowStorage> =
        Arc::new(FileWorkflowStorage::open_or_create(&path).unwrap());
    let network = account.binding().network;
    let storage: Arc<dyn WorkflowStorage> = match mode {
        Interruption::Resume => files,
        Interruption::WriteUncertain => Arc::new(InterruptedStore {
            files,
            cut: (cut, after),
            network,
            receipt: None,
        }),
        Interruption::Crash => {
            crash::install_test_amx_crash(index, path.clone(), network.clone()).unwrap();
            assert!(crash::install_test_amx_crash(index, path.clone(), network.clone()).is_err());
            assert!(crash::validate_target(root, [network.clone()].into_iter()).is_err());
            assert!(crash::validate_target(&path, ["foreign".into()].into_iter()).is_err());
            crash::validate_target(&path, [network.clone()].into_iter()).unwrap();
            let unselected =
                crash::scoped_storage(files.clone(), "foreign", ledger.custody.clone()).unwrap();
            assert!(Arc::ptr_eq(&files, &unselected));
            let stale = root.join(format!("relay.crash-{index}"));
            std::fs::write(&stale, b"stale").unwrap();
            assert!(
                crash::scoped_storage(files.clone(), &network, ledger.custody.clone()).is_err()
            );
            assert_eq!(std::fs::read(&stale).unwrap(), b"stale");
            std::fs::remove_file(stale).unwrap();
            crash::scoped_storage(files, &network, ledger.custody.clone()).unwrap()
        }
    };
    assert_eq!(storage.durability(), WorkflowStorageDurability::Durable);
    ledger.begin_test_observation(digest, None).unwrap();
    let current = Arc::new(ledger.clone());
    let engine = WorkflowEngine::new(
        storage,
        Arc::new(RelayAccount {
            account: account.clone(),
            ledger: current.clone(),
        }),
        current,
        Arc::new(Clock::default()),
    );
    let driver = ReauthenticatedDriver {
        payload: Mutex::new(Some(
            norito::encode_canonical(account.transactions[0].payload()).unwrap(),
        )),
        ordinal: 1,
    };
    let result = engine
        .workflow(plan.clone())
        .unwrap()
        .run(&driver, &options)
        .await;
    if !restart {
        assert_eq!(
            result.unwrap_err().detail,
            "interrupted relay publication",
            "{cut:?} {after}"
        );
        return;
    }
    let progress = result.unwrap();
    assert_eq!(progress.partial_completion.confirmed_steps, [0]);
    let attempts = &progress.steps[0].identities;
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].identity, Some(account.identities[0]));
    assert_eq!(
        ledger.committed_outcome(&account.identities[0]).await,
        CommittedOutcome::Applied {
            block_height: Some(2)
        },
    );
    assert_eq!(account.signs.load(Ordering::Relaxed), 1, "{cut:?} {after}");
    assert_eq!(account.sent.load(Ordering::Relaxed), 1, "{cut:?} {after}");
}

#[tokio::test]
async fn certified_expiry_requires_complete_history_strictly_after_signed_deadline() {
    assert!(!certified_expiry(1, 21, 20, false));
    assert!(!certified_expiry(2, 21, 20, true));
    assert!(
        !certified_expiry(2, 20, 20, false),
        "the signed carrier remains admissible at equality"
    );
    assert!(certified_expiry(2, 21, 20, false));

    for observe_before_reload in [false, true] {
        expiry_across_restart(observe_before_reload, false).await;
    }
}

#[tokio::test]
async fn certified_expiry_after_backpressure_preserves_zero_admissions() {
    expiry_across_restart(false, true).await;
}

async fn expiry_across_restart(observe_before_reload: bool, backpressure: bool) {
    use iroha::workflow::AttemptEvidenceKindV1;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::transaction::TransactionBuilder;
    // H2 has the last admissible timestamp, H3 is the first certified
    // exclusion and H4 contains the replacement. No successor is available.
    let (mut ledger, original, digest) = retry_fixture(&[false, false, false], None);
    let mut draft =
        TransactionBuilder::from_payload(original.transactions[0].payload().clone()).unwrap();
    draft.set_ttl(Duration::from_millis(1));
    let expired = draft.sign(KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519).private_key());
    expired.verify_signature().unwrap();
    let expired_id = TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(expired.hash()).as_ref(),
        entrypoint_hash: *Hash::from(expired.hash_as_entrypoint()).as_ref(),
    };
    assert!(!original.identities.contains(&expired_id));
    let account = Arc::new(Account {
        transactions: vec![expired, original.transactions[2].clone()],
        identities: vec![expired_id, original.identities[2]],
        signs: AtomicUsize::new(0),
        sent: Arc::new(AtomicUsize::new(0)),
        receipts: None,
    });
    let refused = Arc::new(Transport {
        account: account.clone(),
        response: DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::LocalResourceUnavailable,
            detail: "validated queue backpressure".into(),
        },
        calls: AtomicUsize::new(0),
    });
    ledger.dispatch = if backpressure {
        refused.clone()
    } else {
        account.clone()
    };
    let source = ledger.source.clone();
    let directory = tempfile::tempdir().unwrap();
    let plan = WorkflowPlanV1 {
        kind: WorkflowKindV1::AmxRelay,
        instance: "certified_expiry".into(),
        driver: super::super::driver_identity(),
        request_context_digest: *digest.as_ref(),
        steps: vec![
            StepDescriptorV1::transaction("relay", *digest.as_ref())
                .with_max_transaction_identities(super::super::MAX_CARRIER_IDENTITIES),
        ],
    };
    let options = WorkflowRunOptions {
        observation_timeout: Duration::ZERO,
        poll_interval: Duration::from_millis(1),
        retransmit_identical_bytes: false,
        retry_rejected_step: true,
    };

    // The outer workflow is deliberately left pending through the first
    // expiry publication. A new process must recover that cut without a read.
    for (turn, available) in [
        &[1_u64, 3][..],   // H2 missing, even though H3 is available
        &[2][..],          // exact deadline
        &[3][..],          // the one remaining exclusion proof
        &[][..],           // crash before workflow acknowledgement
        &[1, 2, 3, 4][..], // independent walk for the new identity
    ]
    .into_iter()
    .enumerate()
    {
        let mut proofs = BTreeMap::new();
        for &height in available {
            let proof = source
                .proof(NonZeroU64::new(height).unwrap())
                .await
                .unwrap();
            proofs.insert(height, proof.decode_checked().unwrap());
        }
        ledger.source = Arc::new(super::proof_tests::FixtureSource {
            proofs,
            location: Some(Location::Observed(Some(u64::MAX))),
        });
        ledger.test_lease.lock().unwrap().take();
        ledger.custody = ledger.custody.reopen_for_test();
        ledger.begin_test_observation(digest, None).unwrap();
        assert!(
            ledger
                .custody
                .carrier_deadline(expired_id)
                .unwrap()
                .is_none()
        );
        let current = Arc::new(ledger.clone());
        let signer = Arc::new(RelayAccount {
            account: account.clone(),
            ledger: current.clone(),
        });
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("relay")).unwrap());
        let engine = WorkflowEngine::new(
            storage.clone(),
            signer.clone(),
            current,
            Arc::new(Clock::default()),
        );
        let handle = engine.workflow(plan.clone()).unwrap();
        let driver = |index: usize| ReauthenticatedDriver {
            payload: Mutex::new(Some(
                norito::encode_canonical(account.transactions[index].payload()).unwrap(),
            )),
            ordinal: u8::try_from(index + 1).unwrap(),
        };
        match turn {
            0 => {
                assert!(handle.run(&driver(0), &options).await.is_err());
                if backpressure {
                    // Reopen Signed without an ordinal. Read-only inspection
                    // can retain H1 but cannot jump across the missing H2.
                    let result = handle.recover(None, &options).await;
                    let key = ledger.carrier_key().unwrap();
                    let saved = ledger.custody.load(&Slot::Pending(key)).unwrap().unwrap();
                    assert_eq!(
                        saved.tip.map(|tip| tip.height()),
                        Some(1),
                        "an undispatched carrier must resume its certified exclusion walk"
                    );
                    assert!(
                        result.is_err(),
                        "a gap cannot establish the disposition of an undispatched carrier"
                    );
                    assert_eq!(refused.calls.load(Ordering::Relaxed), 1);
                }
                assert!(ledger.authorize_new_identity().await.is_err());
            }
            1 | 2 => {
                if turn == 2 && observe_before_reload {
                    // A handoff search can lend the carrier its final read
                    // without loading the workflow wire. This is still open.
                    ledger.reads.store(1, Ordering::Relaxed);
                    assert!(matches!(
                        ledger.committed_outcome(&expired_id).await,
                        CommittedOutcome::ReadFailed { .. }
                    ));
                    assert!(ledger.authorize_new_identity().await.is_err());
                    assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
                }
                assert_eq!(
                    signer
                        .identify(&account.transactions[0].encode_wire_v1().unwrap())
                        .unwrap(),
                    expired_id
                );
                assert_eq!(
                    ledger
                        .custody
                        .carrier_deadline(account.identities[1])
                        .unwrap(),
                    None
                );
                let outcome = ledger.committed_outcome(&expired_id).await;
                if turn == 1 {
                    assert!(matches!(outcome, CommittedOutcome::ReadFailed { .. }));
                    assert!(ledger.authorize_new_identity().await.is_err());
                } else {
                    assert_eq!(outcome, CommittedOutcome::Expired);
                    assert!(
                        ledger
                            .prepare_dispatch(
                                &account.transactions[0].encode_wire_v1().unwrap(),
                                &expired_id
                            )
                            .await
                            .is_err()
                    );
                    let slot = ledger.carrier_key().unwrap();
                    let saved = ledger
                        .custody
                        .load(&Slot::Pending(slot.clone()))
                        .unwrap()
                        .unwrap();
                    assert_eq!(saved.tip.unwrap().height(), 3);
                    assert!(
                        ledger
                            .custody
                            .rebind_after_durable_expiry(&slot, &saved.digest, expired_id)
                            .is_err()
                    );
                    assert!(
                        ledger
                            .custody
                            .rebind_after_durable_expiry(&slot, &[0; 32], account.identities[1])
                            .is_err()
                    );
                }
                assert!(
                    handle.progress().unwrap().unwrap().steps[0].identities[0]
                        .evidence
                        .is_none()
                );
            }
            3 => {
                // Exercise the read-only carrier check used after a separate
                // business Decision. It must not mark this transfer successful.
                super::super::expiry::recover_carrier(
                    &engine,
                    &ledger,
                    plan.clone(),
                    Duration::from_millis(1),
                )
                .await
                .unwrap();
                let progress = handle.progress().unwrap().unwrap();
                let record = storage.load(&handle.id()).unwrap().unwrap();
                let journal = WorkflowJournalV1::decode_record(&record).unwrap();
                let operation = journal.steps[0].transaction.as_ref().unwrap();
                assert_eq!(operation.state, TransactionStateV1::Rejected);
                let attempt = &operation.attempts[0];
                assert_eq!(
                    (attempt.dispatch_ordinal, attempt.possible_admissions),
                    if backpressure { (0, 0) } else { (1, 1) },
                    "certified expiry must not invent an admission"
                );
                assert_eq!(
                    progress.steps[0].identities[0]
                        .evidence
                        .as_ref()
                        .unwrap()
                        .kind,
                    AttemptEvidenceKindV1::LedgerExpired
                );
                assert!(progress.partial_completion.confirmed_steps.is_empty());
                assert_eq!(ledger.reads.load(Ordering::Relaxed), ledger.max_reads);
                if backpressure {
                    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
                    assert_eq!(refused.calls.load(Ordering::Relaxed), 1);
                    assert_eq!(account.sent.load(Ordering::Relaxed), 0);
                    return;
                }
            }
            4 => {
                let progress = handle.run(&driver(1), &options).await.unwrap();
                assert_eq!(progress.partial_completion.confirmed_steps, vec![0]);
                let attempts = &progress.steps[0].identities;
                assert_eq!(attempts.len(), 2);
                assert_eq!(attempts[0].identity, Some(expired_id));
                assert_eq!(
                    attempts[0].evidence.as_ref().unwrap().kind,
                    AttemptEvidenceKindV1::LedgerExpired
                );
                assert_eq!(attempts[1].identity, Some(account.identities[1]));
                assert_eq!(attempts[1].evidence.as_ref().unwrap().block_height, Some(4));
            }
            _ => unreachable!(),
        }
        let count = if turn == 4 { 2 } else { 1 };
        assert_eq!(account.signs.load(Ordering::Relaxed), count);
        assert_eq!(
            account.sent.load(Ordering::Relaxed),
            if backpressure { 0 } else { count }
        );
    }
}
