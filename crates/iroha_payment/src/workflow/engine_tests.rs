//! Engine tests that need more than the shared scenarios: durable files, custody, observers.

use crate::workflow::file_test::FILE_TESTS;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use super::{
    contract::{
        AttemptEvidenceKindV1, WorkflowErrorCode, WorkflowKindV1, WorkflowStage, WorkflowStatusV1,
    },
    engine::{
        BuiltStepPayload, CommittedOutcome, DispatchOutcome, RoundContext, RoundRecovery,
        RoundReport, RoundStatusReport, StepContext, StepFailure, SystemWorkflowClock,
        WorkflowAccount, WorkflowClock, WorkflowDriver, WorkflowEngine, WorkflowFuture,
        WorkflowLedger, WorkflowObserver, WorkflowRunOptions,
    },
    journal::{
        CustodyHandleV1, Digest32, DriverIdentityV1, StepDescriptorV1, TransactionIdentityV1,
        TransactionInputV1, WorkflowBindingV1, WorkflowId, WorkflowJournalV1, WorkflowPlanV1,
        WorkflowProgressV1,
    },
    journal_tests::encode_unchecked,
    storage::{
        FileWorkflowStorage, MemoryWorkflowStorage, WorkflowRunnerLease, WorkflowStorage,
        WorkflowStorageDurability, WorkflowStorageError, WorkflowStorageErrorKind,
    },
    testing::{
        FakeDispatch, FakeSign, FakeStatus, FakeWorkflowWorld, fixture_digest,
        run_until_interrupted,
    },
};

fn binding() -> WorkflowBindingV1 {
    WorkflowBindingV1 {
        network: "fixture-network".to_owned(),
        authority: "fixture-authority".to_owned(),
    }
}

fn driver_identity() -> DriverIdentityV1 {
    DriverIdentityV1 {
        id: "engine-test-driver".to_owned(),
        schema_version: 1,
    }
}

fn plan(steps: Vec<StepDescriptorV1>) -> WorkflowPlanV1 {
    WorkflowPlanV1 {
        kind: WorkflowKindV1::Dkg,
        instance: "engine-test".to_owned(),
        driver: driver_identity(),
        request_context_digest: fixture_digest("context:engine-test"),
        steps,
    }
}

fn single_transaction() -> WorkflowPlanV1 {
    plan(vec![StepDescriptorV1::transaction(
        "register",
        fixture_digest("intent:register"),
    )])
}

fn engine(world: &Arc<FakeWorkflowWorld>, storage: Arc<dyn WorkflowStorage>) -> WorkflowEngine {
    let account: Arc<dyn WorkflowAccount> = world.clone();
    let ledger: Arc<dyn WorkflowLedger> = world.clone();
    let clock: Arc<dyn WorkflowClock> = world.clone();
    WorkflowEngine::new(storage, account, ledger, clock)
}

fn world() -> Arc<FakeWorkflowWorld> {
    Arc::new(FakeWorkflowWorld::new(binding()))
}

#[test]
fn journal_snapshot_never_creates_or_mutates_stored_custody() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let handle = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    assert!(handle.journal_snapshot().unwrap().is_none());
    assert!(storage.load(&handle.id()).unwrap().is_none());

    let mut journal = WorkflowJournalV1::new(&single_transaction(), &binding(), 7).unwrap();
    journal.sequence = 1;
    let original = journal.encode_record().unwrap();
    storage
        .compare_and_store(&handle.id(), None, &original)
        .unwrap();
    let _runner = storage.acquire_runner(&handle.id()).unwrap();
    let mut snapshot = handle.journal_snapshot().unwrap().unwrap();
    assert_eq!(snapshot.encode_record().unwrap(), original);
    snapshot.cancel_requested = true;
    assert!(!handle.journal_snapshot().unwrap().unwrap().cancel_requested);
    assert_eq!(storage.load(&handle.id()).unwrap(), Some(original));
    assert!(world.take_trace().is_empty());
}

#[test]
fn journal_snapshot_rejects_foreign_and_corrupt_records_without_repair() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let handle = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    let mut foreign_binding = binding();
    foreign_binding.network = "foreign-network".into();
    let mut foreign = WorkflowJournalV1::new(&single_transaction(), &foreign_binding, 7).unwrap();
    foreign.sequence = 1;
    for (record, expected) in [
        (
            foreign.encode_record().unwrap(),
            WorkflowErrorCode::BindingMismatch,
        ),
        (vec![1], WorkflowErrorCode::StorageCorrupted),
    ] {
        storage.overwrite_unchecked(&handle.id(), record.clone());
        assert_eq!(handle.journal_snapshot().unwrap_err().code, expected);
        assert_eq!(storage.load(&handle.id()).unwrap(), Some(record));
    }
    assert!(world.take_trace().is_empty());
}

#[test]
fn exhausted_sequence_preserves_custody_before_build_sign_and_cancel() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let handle = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    let mut journal = WorkflowJournalV1::new(&single_transaction(), &binding(), 7).unwrap();
    journal.sequence = u64::MAX;
    for change in [
        None,
        Some(TransactionInputV1::OpenAttempt),
        Some(TransactionInputV1::BuildStarted),
        Some(TransactionInputV1::PayloadBuilt {
            payload: FakeWorkflowWorld::payload("0#1"),
        }),
    ] {
        if let Some(input) = change {
            journal.apply_transaction(0, input).unwrap();
        }
        let original = journal.encode_record().unwrap();
        storage.overwrite_unchecked(&handle.id(), original.clone());
        for error in [
            handle.cancel().unwrap_err(),
            run_until_interrupted(&world, handle.run(&NoCapabilities, &options()))
                .unwrap()
                .unwrap_err(),
        ] {
            assert_eq!(error.code, WorkflowErrorCode::ResourceLimitExceeded);
            assert_eq!(error.stage, WorkflowStage::Store);
            assert_eq!(error.step_index, Some(0));
            assert_eq!(error.last_validated_sequence, Some(u64::MAX));
            assert_eq!(error.progress.as_deref(), Some(&journal.progress()));
            let bounds = error.bounds.unwrap();
            assert_eq!((bounds.actual, bounds.maximum), (1, 0));
        }
        assert_eq!(storage.load(&handle.id()).unwrap(), Some(original));
        assert!(world.take_trace().is_empty());
    }
}

fn sign_restored_transaction(
    world: &FakeWorkflowWorld,
    journal: &mut WorkflowJournalV1,
) -> TransactionIdentityV1 {
    let bytes = b"signed:0#1".to_vec();
    let identity = world.identify(&bytes).unwrap();
    for input in [
        TransactionInputV1::OpenAttempt,
        TransactionInputV1::BuildStarted,
        TransactionInputV1::PayloadBuilt {
            payload: FakeWorkflowWorld::payload("0#1"),
        },
        TransactionInputV1::Signed {
            signed_transaction: bytes,
            identity,
        },
    ] {
        journal.apply_transaction(0, input).unwrap();
    }
    identity
}

#[test]
fn insufficient_sequence_preserves_signed_bytes_and_allows_pre_effect_cancellation() {
    let world = world();
    let driver = CustodyDriver {
        secret_share: Vec::new(),
        custody: Mutex::new(Vec::new()),
    };
    let mut payment = single_transaction();
    payment.kind = WorkflowKindV1::NativePayment;
    for (plan, needed) in [
        (single_transaction(), 5),
        (payment, 6),
        (
            plan(vec![StepDescriptorV1::offchain_round(
                "deal",
                fixture_digest("intent:deal"),
                true,
                2,
                1,
            )]),
            4,
        ),
    ] {
        let storage = Arc::new(MemoryWorkflowStorage::new());
        let mut journal = WorkflowJournalV1::new(&plan, &binding(), 7).unwrap();
        let handle = engine(&world, storage.clone()).workflow(plan).unwrap();
        let expected_identity = journal.steps[0]
            .transaction
            .is_some()
            .then(|| sign_restored_transaction(&world, &mut journal));
        for remaining in 1..needed {
            journal.sequence = u64::MAX - remaining;
            let original = journal.encode_record().unwrap();
            storage.overwrite_unchecked(&handle.id(), original.clone());
            world.script(
                vec![],
                vec![FakeDispatch::Outcome(DispatchOutcome::Accepted)],
                vec![FakeStatus::Outcome(CommittedOutcome::Applied {
                    block_height: Some(2),
                })],
            );
            let error = run_until_interrupted(&world, handle.run(&driver, &options()))
                .unwrap()
                .unwrap_err();
            assert!(world.take_trace().is_empty());
            assert_eq!(error.code, WorkflowErrorCode::ResourceLimitExceeded);
            assert_eq!(error.stage, WorkflowStage::Store);
            assert_eq!(error.transaction.as_deref(), expected_identity.as_ref());
            assert_eq!(error.progress.as_deref(), Some(&journal.progress()));
            let bounds = error.bounds.unwrap();
            assert_eq!((bounds.actual, bounds.maximum), (needed, remaining));
            assert_eq!(storage.load(&handle.id()).unwrap(), Some(original));
            assert!(driver.custody.lock().unwrap().is_empty());

            let cancelled = handle.cancel().unwrap();
            assert_eq!(cancelled.sequence, journal.sequence + 1);
            assert_eq!(cancelled.status, WorkflowStatusV1::Cancelled);
            assert_eq!(handle.cancel().unwrap(), cancelled);
            assert_eq!(handle.progress().unwrap(), Some(cancelled));
        }
    }
}

#[test]
fn last_native_payment_sequences_cover_ambiguous_dispatch_cancellation_and_receipt() {
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"engine-payment")),
    );
    let mut binding = binding();
    binding.network = network.to_string();
    let world = Arc::new(FakeWorkflowWorld::new(binding.clone()));
    let mut plan = single_transaction();
    plan.kind = WorkflowKindV1::NativePayment;
    let mut journal = WorkflowJournalV1::new(&plan, &binding, 7).unwrap();
    let identity = sign_restored_transaction(&world, &mut journal);
    journal.sequence = u64::MAX - 6;
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let handle = engine(&world, storage.clone()).workflow(plan).unwrap();
    storage
        .compare_and_store(&handle.id(), None, &journal.encode_record().unwrap())
        .unwrap();
    let cancel = handle.clone();
    world.set_effect_hook(Some(Arc::new(move |effect| {
        if effect.starts_with("dispatch:") {
            let progress = cancel.cancel().unwrap();
            assert_eq!(progress.status, WorkflowStatusV1::Cancelling);
            assert_eq!(progress.sequence, u64::MAX - 4);
        }
    })));
    world.script(
        vec![],
        vec![FakeDispatch::Outcome(DispatchOutcome::Ambiguous {
            detail: "response lost".into(),
        })],
        vec![
            FakeStatus::Outcome(CommittedOutcome::ObservedNotFinal),
            FakeStatus::Outcome(CommittedOutcome::Applied {
                block_height: Some(2),
            }),
        ],
    );
    let result = run_until_interrupted(&world, handle.run(&NoCapabilities, &options())).unwrap();
    world.set_effect_hook(None);
    assert_eq!(result.unwrap_err().progress.unwrap().sequence, u64::MAX - 2);
    let progress = run_until_interrupted(&world, handle.recover(None, &options()))
        .unwrap()
        .unwrap();
    assert_eq!(progress.sequence, u64::MAX - 1);
    assert_eq!(progress.status, WorkflowStatusV1::Completed);
    assert_eq!(world.unconsumed(), 0);
    let completion = super::journal::NativePaymentCompletionV1 {
        network: *network.as_bytes(),
        request_digest: journal.identity.request_context_digest,
        transaction_hash: identity.signed_transaction_hash,
        block_height: 2,
        block_hash: [3; 32],
        context_id: [4; 32],
        receipt_digest: [5; 32],
    };
    let settled = handle
        .record_native_payment_completion(&completion)
        .unwrap();
    assert_eq!(settled.sequence, u64::MAX);
    assert_eq!(
        handle
            .record_native_payment_completion(&completion)
            .unwrap(),
        settled
    );
    assert_eq!(
        handle
            .journal_snapshot()
            .unwrap()
            .unwrap()
            .native_payment_completion,
        Some(completion)
    );
}

#[test]
fn cancellation_cannot_consume_the_last_pending_finality_write() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let handle = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    let mut journal = WorkflowJournalV1::new(&single_transaction(), &binding(), 7).unwrap();
    sign_restored_transaction(&world, &mut journal);
    journal
        .apply_transaction(
            0,
            TransactionInputV1::DispatchIntent {
                retransmission_after_exact_absence: false,
            },
        )
        .unwrap();
    journal
        .apply_transaction(0, TransactionInputV1::DispatchAccepted)
        .unwrap();
    journal.sequence = u64::MAX - 1;
    let original = journal.encode_record().unwrap();
    storage
        .compare_and_store(&handle.id(), None, &original)
        .unwrap();
    let refusal = handle.cancel().unwrap_err();
    assert_eq!(refusal.code, WorkflowErrorCode::ResourceLimitExceeded);
    assert_eq!(refusal.progress.as_deref(), Some(&journal.progress()));
    assert_eq!(storage.load(&handle.id()).unwrap(), Some(original));
    world.script(
        vec![],
        vec![],
        vec![FakeStatus::Outcome(CommittedOutcome::Applied {
            block_height: Some(2),
        })],
    );
    let progress = run_until_interrupted(&world, handle.recover(None, &options()))
        .unwrap()
        .unwrap();
    assert_eq!(progress.sequence, u64::MAX);
    assert_eq!(progress.status, WorkflowStatusV1::Completed);
}

#[test]
fn journal_read_refusal_preserves_stored_custody_and_cancellation_retries() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let mut journal = WorkflowJournalV1::new(&single_transaction(), &binding(), 7).unwrap();
    journal.sequence = 1;
    let id = journal.id();
    let original = journal.encode_record().unwrap();
    storage.compare_and_store(&id, None, &original).unwrap();
    let storage_owner: Arc<dyn WorkflowStorage> = storage.clone();
    let engine = engine(&world, storage_owner);
    let limits =
        |allocation| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, allocation, 64);
    let (progress, usage) =
        norito::core::with_decode_limits_measured(limits(usize::MAX), || engine.progress_by_id(id));
    assert_eq!(progress.unwrap(), Some(journal.progress()));
    assert!(usage.total_allocated_bytes() > 0);
    for allocation in [0, usage.total_allocated_bytes() - 1] {
        let read_error = norito::with_decode_limits_scope(limits(allocation), || {
            engine
                .progress_by_id(id)
                .expect_err("original journal refusal")
        });
        let cancel_error = norito::with_decode_limits_scope(limits(allocation), || {
            engine
                .cancel_by_id(id)
                .expect_err("cancellation must first read its exact journal")
        });
        for error in [read_error, cancel_error] {
            assert_eq!(error.code, WorkflowErrorCode::LocalResourceUnavailable);
            assert!(error.is_resumable());
            assert!(error.progress.is_none());
            norito::with_decode_limits_scope(limits(allocation), || {
                assert!(error.is_resumable());
            });
        }
        assert_eq!(storage.load(&id).unwrap(), Some(original.clone()));
        assert_eq!(engine.progress_by_id(id).unwrap(), Some(journal.progress()));
    }
    let cancelled = engine
        .cancel_by_id(id)
        .expect("same journal retries cancellation");
    assert!(cancelled.cancel_requested);
    assert_eq!(cancelled.sequence, 2);
}

fn options() -> WorkflowRunOptions {
    WorkflowRunOptions {
        observation_timeout: Duration::ZERO,
        ..WorkflowRunOptions::default()
    }
}

/// A dealer that keeps its secret share in its own custody and returns only a reference.
struct CustodyDriver {
    secret_share: Vec<u8>,
    custody: Mutex<Vec<(Vec<u8>, Vec<u8>)>>,
}

impl WorkflowDriver for CustodyDriver {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }

    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            // The public transcript of the earlier round is available to later steps.
            let public = context
                .journal
                .steps
                .iter()
                .filter_map(|step| step.round.as_ref())
                .filter_map(|round| round.transcript.as_ref())
                .count();
            Ok(BuiltStepPayload {
                intent_digest: context.descriptor.intent_digest,
                unsigned_payload: FakeWorkflowWorld::payload(&format!(
                    "{}#{}+{public}",
                    context.step_index, context.identity_ordinal
                )),
            })
        })
    }

    fn start_round<'a>(
        &'a self,
        context: RoundContext<'a>,
    ) -> WorkflowFuture<'a, Result<RoundReport, StepFailure>> {
        Box::pin(async move {
            let reference = b"keystore://dkg/share/1".to_vec();
            self.custody
                .lock()
                .expect("custody")
                .push((reference.clone(), self.secret_share.clone()));
            let mut participants = vec![
                fixture_digest("participant:p1"),
                fixture_digest("participant:p2"),
            ];
            participants.sort_unstable();
            Ok(RoundReport::Completed {
                status: RoundStatusReport {
                    round_id: context.round_id,
                    context_digest: context.descriptor.intent_digest,
                    participants,
                },
                transcript: b"public commitments of the dealing round".to_vec(),
                custody_handles: vec![CustodyHandleV1 {
                    label: "share".to_owned(),
                    reference,
                }],
            })
        })
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn a_secret_held_by_the_driver_never_reaches_the_durable_journal() {
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    let temporary = tempfile::tempdir().expect("temporary directory");
    let directory = temporary.path().join("journals");
    let storage: Arc<dyn WorkflowStorage> =
        Arc::new(FileWorkflowStorage::open_or_create(&directory).expect("storage"));
    let world = world();
    let secret_share = b"SECRET-SHARE-0f3a9c5e7b1d-never-on-disk".to_vec();
    let driver = CustodyDriver {
        secret_share: secret_share.clone(),
        custody: Mutex::new(Vec::new()),
    };
    let handle = engine(&world, storage)
        .workflow(plan(vec![
            StepDescriptorV1::offchain_round("deal", fixture_digest("intent:deal"), true, 2, 1),
            StepDescriptorV1::transaction("publish", fixture_digest("intent:publish")),
        ]))
        .expect("handle");
    // Stop while the publication is unresolved so the journal still holds signed bytes.
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(DispatchOutcome::Ambiguous {
            detail: "timeout".to_owned(),
        })],
        vec![FakeStatus::Outcome(CommittedOutcome::ExactAbsence)],
    );
    let error = run_until_interrupted(&world, handle.run(&driver, &options()))
        .expect("not interrupted")
        .expect_err("unknown outcome");
    assert_eq!(error.code, WorkflowErrorCode::SubmissionOutcomeUnknown);
    assert_eq!(
        world.take_trace(),
        ["sign:1#1+1", "dispatch:1#1+1", "status:1#1+1"]
    );
    assert_eq!(driver.custody.lock().expect("custody").len(), 1);

    let mut files = 0;
    let mut directories = vec![directory];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).expect("directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                directories.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).expect("file");
            assert!(
                !contains(&bytes, &secret_share),
                "{} must not contain the secret share",
                path.display()
            );
            if path.file_name().is_some_and(|name| name == "journal") {
                files += 1;
                // What is persisted: the custody reference, the public transcript, signed bytes.
                assert!(contains(&bytes, b"keystore://dkg/share/1"));
                assert!(contains(&bytes, b"public commitments of the dealing round"));
                assert!(contains(&bytes, b"signed:1#1+1"));
            }
        }
    }
    assert_eq!(files, 1);
    let rendered = norito::json::to_string(&error.progress.expect("progress").to_json())
        .expect("progress JSON");
    assert!(!rendered.contains("SECRET-SHARE"));
    assert!(!format!("{:?}", handle.progress()).contains("SECRET-SHARE"));
}

#[test]
fn a_file_backed_workflow_resumes_in_a_new_process_without_resubmitting() {
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    let temporary = tempfile::tempdir().expect("temporary directory");
    let directory = temporary.path().join("journals");
    let driver = CustodyDriver {
        secret_share: Vec::new(),
        custody: Mutex::new(Vec::new()),
    };
    let id = {
        // First process: the submission times out and the process exits.
        let storage: Arc<dyn WorkflowStorage> =
            Arc::new(FileWorkflowStorage::open_or_create(&directory).expect("storage"));
        assert_eq!(storage.durability(), WorkflowStorageDurability::Durable);
        let world = world();
        let handle = engine(&world, storage)
            .workflow(single_transaction())
            .expect("handle");
        world.script(
            vec![FakeSign::Ok],
            vec![FakeDispatch::Outcome(DispatchOutcome::Ambiguous {
                detail: "timeout".to_owned(),
            })],
            vec![FakeStatus::Outcome(CommittedOutcome::ExactAbsence)],
        );
        let error = run_until_interrupted(&world, handle.run(&driver, &options()))
            .expect("not interrupted")
            .expect_err("unknown");
        assert_eq!(error.code, WorkflowErrorCode::SubmissionOutcomeUnknown);
        assert!(error.transaction.is_some());
        handle.id()
    };
    // Second process: nothing is shared but the directory. The same plan and account
    // rebuild the same handle, and the first effect is a read of the original identity.
    let storage: Arc<dyn WorkflowStorage> =
        Arc::new(FileWorkflowStorage::open_or_create(&directory).expect("storage"));
    let world = world();
    let handle = engine(&world, storage)
        .workflow(single_transaction())
        .expect("handle");
    assert_eq!(handle.id(), id);
    let before = handle.progress().expect("progress").expect("journal");
    assert_eq!(before.steps[0].state, "outcome_unknown");
    assert!(before.is_partially_complete());
    world.script(
        Vec::new(),
        Vec::new(),
        vec![FakeStatus::Outcome(CommittedOutcome::Applied {
            block_height: Some(11),
        })],
    );
    let progress = run_until_interrupted(&world, handle.run(&driver, &options()))
        .expect("not interrupted")
        .expect("completed");
    assert_eq!(progress.status, WorkflowStatusV1::Completed);
    // No build, no sign, no dispatch: only the read-only reconciliation.
    assert_eq!(world.take_trace(), ["status:unknown-identity"]);
    let attempt = &progress.steps[0].identities[0];
    assert_eq!(attempt.dispatch_ordinal, 1);
    assert_eq!(
        attempt
            .evidence
            .as_ref()
            .and_then(|evidence| evidence.block_height),
        Some(11)
    );
}

#[derive(Default)]
struct Sequences(Mutex<Vec<(u64, &'static str)>>);

impl WorkflowObserver for Sequences {
    fn on_progress(&self, progress: &WorkflowProgressV1) {
        self.0
            .lock()
            .expect("sequences")
            .push((progress.sequence, progress.steps[0].state));
    }
}

#[test]
fn the_observer_sees_every_stored_record_in_order() {
    let world = world();
    let observer = Arc::new(Sequences::default());
    let reporting: Arc<dyn WorkflowObserver> = observer.clone();
    let handle = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .with_observer(reporting)
        .workflow(single_transaction())
        .expect("handle");
    assert_eq!(handle.progress().expect("progress"), None);
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(DispatchOutcome::Accepted)],
        vec![FakeStatus::Outcome(CommittedOutcome::Applied {
            block_height: None,
        })],
    );
    let driver = CustodyDriver {
        secret_share: Vec::new(),
        custody: Mutex::new(Vec::new()),
    };
    run_until_interrupted(&world, handle.run(&driver, &options()))
        .expect("not interrupted")
        .expect("completed");
    assert_eq!(
        *observer.0.lock().expect("sequences"),
        [
            (1, "planned"),
            (2, "prepared"),
            (3, "proving"),
            (4, "ready_to_sign"),
            (5, "signed"),
            (6, "submitting"),
            (7, "pending"),
            (8, "finalized"),
        ]
    );
    // The same plan and account give the same handle; another instance does not.
    let again = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .workflow(single_transaction())
        .expect("handle");
    assert_eq!(again.id(), handle.id());
    assert_eq!(again.plan(), handle.plan());
    let mut other = single_transaction();
    other.instance = "another".to_owned();
    let other = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .workflow(other)
        .expect("handle");
    assert_ne!(other.id(), handle.id());
    let debug = format!("{handle:?}");
    assert!(debug.contains("NonDurable") && debug.contains("fixture-authority"));
}

/// A driver that implements no capability.
struct NoCapabilities;

impl WorkflowDriver for NoCapabilities {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }
}

#[test]
fn a_driver_without_capabilities_reports_unsupported_operation() {
    let world = world();
    let transaction = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .workflow(single_transaction())
        .expect("handle");
    let error = run_until_interrupted(&world, transaction.run(&NoCapabilities, &options()))
        .expect("not interrupted")
        .expect_err("unsupported");
    assert_eq!(
        (error.code, error.stage, error.step_index),
        (
            WorkflowErrorCode::UnsupportedOperation,
            WorkflowStage::Prove,
            Some(0)
        )
    );
    let progress = error.progress.expect("progress");
    assert_eq!(progress.steps[0].state, "prepared");
    assert_eq!(progress.status, WorkflowStatusV1::InProgress);

    let round = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .workflow(plan(vec![StepDescriptorV1::offchain_round(
            "deal",
            fixture_digest("intent:deal"),
            true,
            2,
            0,
        )]))
        .expect("handle");
    for _ in 0..2 {
        // First the start, then the recovery of the persisted round: both unsupported.
        let error = run_until_interrupted(&world, round.run(&NoCapabilities, &options()))
            .expect("not interrupted")
            .expect_err("unsupported");
        assert_eq!(
            (error.code, error.stage),
            (
                WorkflowErrorCode::UnsupportedOperation,
                WorkflowStage::Round
            )
        );
        assert_eq!(
            error.progress.expect("progress").steps[0].state,
            "round_started"
        );
    }
    assert!(world.take_trace().is_empty());
}

#[test]
fn calls_are_validated_before_any_journal_is_touched() {
    let world = world();
    let handle = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .workflow(single_transaction())
        .expect("handle");
    let zero = WorkflowRunOptions {
        poll_interval: Duration::ZERO,
        ..WorkflowRunOptions::default()
    };
    let error = run_until_interrupted(&world, handle.run(&NoCapabilities, &zero))
        .expect("not interrupted")
        .expect_err("zero poll interval");
    assert_eq!(error.code, WorkflowErrorCode::InvalidInput);
    assert_eq!(handle.progress().expect("progress"), None);

    // Read-only recovery and cancellation never create a journal.
    let error = run_until_interrupted(&world, handle.recover(None, &options()))
        .expect("not interrupted")
        .expect_err("no journal");
    assert_eq!(
        (error.code, error.stage),
        (WorkflowErrorCode::InvalidInput, WorkflowStage::Load)
    );
    let error = handle.cancel().expect_err("no journal");
    assert_eq!(
        (error.code, error.stage),
        (WorkflowErrorCode::InvalidInput, WorkflowStage::Cancel)
    );
    assert_eq!(handle.progress().expect("progress"), None);

    // An invalid plan or binding never yields a handle.
    let mut invalid = single_transaction();
    invalid.steps.clear();
    assert_eq!(
        engine(&world, Arc::new(MemoryWorkflowStorage::new()))
            .workflow(invalid)
            .expect_err("invalid plan")
            .code,
        WorkflowErrorCode::InvalidInput
    );
    let defaults = WorkflowRunOptions::default();
    assert_eq!(defaults.observation_timeout, Duration::from_secs(30));
    assert_eq!(defaults.poll_interval, Duration::from_millis(500));
    assert!(!defaults.retransmit_identical_bytes && !defaults.retry_rejected_step);
}

#[test]
fn retained_bytes_that_do_not_hash_to_their_identity_are_corruption() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let journal_storage: Arc<dyn WorkflowStorage> = storage.clone();
    let handle = engine(&world, journal_storage)
        .workflow(single_transaction())
        .expect("handle");
    // A self-consistent journal whose signed bytes belong to another identity.
    let mut journal =
        WorkflowJournalV1::new(&single_transaction(), &binding(), 1).expect("journal");
    journal.sequence = 1;
    for input in [
        TransactionInputV1::OpenAttempt,
        TransactionInputV1::BuildStarted,
        TransactionInputV1::PayloadBuilt {
            payload: FakeWorkflowWorld::payload("0#1"),
        },
        TransactionInputV1::Signed {
            signed_transaction: b"signed:0#1".to_vec(),
            identity: TransactionIdentityV1 {
                signed_transaction_hash: fixture_digest("another transaction"),
                entrypoint_hash: fixture_digest("another entrypoint"),
            },
        },
    ] {
        journal.apply_transaction(0, input).expect("transition");
    }
    storage.overwrite_unchecked(&handle.id(), journal.encode_record().expect("record"));
    for result in [
        run_until_interrupted(&world, handle.run(&NoCapabilities, &options()))
            .expect("not interrupted"),
        run_until_interrupted(&world, handle.recover(None, &options())).expect("not interrupted"),
        handle.cancel(),
    ] {
        let error = result.expect_err("corrupted");
        assert_eq!(
            (error.code, error.stage, error.step_index),
            (
                WorkflowErrorCode::StorageCorrupted,
                WorkflowStage::Load,
                Some(0)
            )
        );
        assert!(error.progress.is_none());
        assert!(!error.is_resumable());
    }
    assert!(
        world.take_trace().is_empty(),
        "nothing is dispatched or read"
    );

    // Bytes that are not a signed transaction at all are corruption too.
    let mut foreign = journal;
    foreign.steps[0]
        .transaction
        .as_mut()
        .expect("operation")
        .signed_transaction = Some(b"garbage".to_vec());
    storage.overwrite_unchecked(&handle.id(), encode_unchecked(&foreign));
    assert_eq!(
        handle.progress().expect_err("corrupted").code,
        WorkflowErrorCode::StorageCorrupted
    );
}

/// A store that cannot be read.
struct Offline;

impl WorkflowStorage for Offline {
    fn durability(&self) -> WorkflowStorageDurability {
        WorkflowStorageDurability::Durable
    }

    fn load(&self, _id: &WorkflowId) -> Result<Option<Vec<u8>>, WorkflowStorageError> {
        Err(WorkflowStorageError::new(
            WorkflowStorageErrorKind::Unavailable,
            "offline",
        ))
    }

    fn compare_and_store(
        &self,
        _id: &WorkflowId,
        _expected: Option<&Digest32>,
        _record: &[u8],
    ) -> Result<(), WorkflowStorageError> {
        Err(WorkflowStorageError::new(
            WorkflowStorageErrorKind::Unavailable,
            "offline",
        ))
    }

    fn acquire_runner(
        &self,
        _id: &WorkflowId,
    ) -> Result<Box<dyn WorkflowRunnerLease>, WorkflowStorageError> {
        struct Lease;
        impl WorkflowRunnerLease for Lease {}
        Ok(Box::new(Lease))
    }
}

#[test]
fn an_unreadable_store_is_a_local_resource_failure_not_an_empty_workflow() {
    let world = world();
    let handle = engine(&world, Arc::new(Offline))
        .workflow(single_transaction())
        .expect("handle");
    let error = run_until_interrupted(&world, handle.run(&NoCapabilities, &options()))
        .expect("not interrupted")
        .expect_err("offline");
    assert_eq!(
        (error.code, error.stage),
        (
            WorkflowErrorCode::LocalResourceUnavailable,
            WorkflowStage::Store
        )
    );
    assert!(error.progress.is_none());
    assert_eq!(
        handle.progress().expect_err("offline").code,
        WorkflowErrorCode::LocalResourceUnavailable
    );
    assert!(world.take_trace().is_empty());
}

#[tokio::test]
async fn the_system_clock_is_monotonic_and_sleeps_on_the_timer() {
    let clock = SystemWorkflowClock::default();
    let before = clock.now_unix_ms();
    assert!(before > 1_600_000_000_000, "Unix milliseconds");
    clock.sleep(Duration::from_millis(5)).await;
    let after = clock.now_unix_ms();
    assert!(after >= before + 5);
    assert!(SystemWorkflowClock::new().now_unix_ms() >= before);
}

/// A recovery that reports a waiting round as never started contradicts the journal.
struct Contradiction;

impl WorkflowDriver for Contradiction {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }

    fn start_round<'a>(
        &'a self,
        context: RoundContext<'a>,
    ) -> WorkflowFuture<'a, Result<RoundReport, StepFailure>> {
        Box::pin(async move {
            Ok(RoundReport::Waiting(RoundStatusReport {
                round_id: context.round_id,
                context_digest: context.descriptor.intent_digest,
                participants: vec![fixture_digest("participant:p1")],
            }))
        })
    }

    fn recover_round<'a>(
        &'a self,
        _context: RoundContext<'a>,
    ) -> WorkflowFuture<'a, Result<RoundRecovery, StepFailure>> {
        Box::pin(async { Ok(RoundRecovery::NotStarted) })
    }
}

/// A driver with another identity than the plan is bound to.
struct Other;

impl WorkflowDriver for Other {
    fn identity(&self) -> DriverIdentityV1 {
        DriverIdentityV1 {
            id: "other".to_owned(),
            schema_version: 1,
        }
    }
}

#[test]
fn a_waiting_round_cannot_be_recovered_as_never_started() {
    let world = world();
    let handle = engine(&world, Arc::new(MemoryWorkflowStorage::new()))
        .workflow(plan(vec![StepDescriptorV1::offchain_round(
            "deal",
            fixture_digest("intent:deal"),
            true,
            2,
            0,
        )]))
        .expect("handle");
    let pending = run_until_interrupted(&world, handle.run(&Contradiction, &options()))
        .expect("not interrupted")
        .expect_err("waiting");
    assert_eq!(pending.code, WorkflowErrorCode::RoundPending);
    assert!(pending.detail.contains("1 of 2"));
    let error = run_until_interrupted(&world, handle.run(&Contradiction, &options()))
        .expect("not interrupted")
        .expect_err("contradiction");
    assert_eq!(
        (error.code, error.stage),
        (WorkflowErrorCode::BindingMismatch, WorkflowStage::Round)
    );
    // The recorded participant is kept: a restart never replaces a round by a fresh one.
    let progress = error.progress.expect("progress");
    assert_eq!(progress.steps[0].state, "round_waiting");
    assert_eq!(progress.steps[0].participants_received, 1);
    // A driver bound to another identity cannot recover this workflow.
    let error = run_until_interrupted(&world, handle.recover(Some(&Other), &options()))
        .expect("not interrupted")
        .expect_err("wrong driver");
    assert_eq!(error.code, WorkflowErrorCode::BindingMismatch);
}

#[path = "round_continuation_tests.rs"]
mod round_continuation_tests;

#[test]
fn explicit_retry_signs_once_per_call_from_fresh_unsigned_and_presign_journals_until_cap() {
    use super::contract::MAX_TRANSACTION_IDENTITIES_PER_STEP_V1;
    for initial_phase in 0..=2 {
        let world = world();
        let storage = Arc::new(MemoryWorkflowStorage::new());
        let plan = plan(vec![
            StepDescriptorV1::transaction("register", fixture_digest("intent:register"))
                .with_max_transaction_identities(MAX_TRANSACTION_IDENTITIES_PER_STEP_V1),
        ]);
        let handle = engine(&world, storage.clone())
            .workflow(plan.clone())
            .unwrap();
        if initial_phase > 0 {
            let mut journal = WorkflowJournalV1::new(&plan, &binding(), 1).unwrap();
            journal.sequence = 1;
            journal
                .apply_transaction(0, TransactionInputV1::OpenAttempt)
                .unwrap();
            journal
                .apply_transaction(0, TransactionInputV1::BuildStarted)
                .unwrap();
            if initial_phase == 2 {
                journal
                    .apply_transaction(
                        0,
                        TransactionInputV1::PayloadBuilt {
                            payload: FakeWorkflowWorld::payload("0#1+0"),
                        },
                    )
                    .unwrap();
            }
            storage
                .compare_and_store(&handle.id(), None, &journal.encode_record().unwrap())
                .unwrap();
        }
        let driver = CustodyDriver {
            secret_share: Vec::new(),
            custody: Mutex::new(Vec::new()),
        };
        let mut retry = options();
        retry.retry_rejected_step = true;
        for ordinal in 1..=MAX_TRANSACTION_IDENTITIES_PER_STEP_V1 {
            // Each fresh handle loads the same bounded plan and original journal.
            let handle = engine(&world, storage.clone())
                .workflow(plan.clone())
                .unwrap();
            let detail = format!("original rejection of identity {ordinal}");
            world.script(
                vec![FakeSign::Ok],
                vec![FakeDispatch::Outcome(DispatchOutcome::Accepted)],
                vec![FakeStatus::Outcome(CommittedOutcome::Rejected {
                    detail: detail.clone(),
                })],
            );
            let error = run_until_interrupted(&world, handle.run(&driver, &retry))
                .unwrap()
                .unwrap_err();
            assert_eq!(error.code, WorkflowErrorCode::Rejected);
            assert_eq!(error.detail, detail);
            assert_eq!(
                world.take_trace(),
                [
                    format!("sign:0#{ordinal}+0"),
                    format!("dispatch:0#{ordinal}+0"),
                    format!("status:0#{ordinal}+0")
                ],
                "one call cannot cascade into another paid identity, including after resumed unsigned work"
            );
            assert_eq!(world.unconsumed(), 0);
            let journal = handle.journal_snapshot().unwrap().unwrap();
            let operation = journal.steps[0].transaction.as_ref().unwrap();
            assert_eq!(operation.attempts.len(), usize::from(ordinal));
            assert!(
                operation
                    .attempts
                    .iter()
                    .all(|attempt| attempt.identity.is_some() && attempt.evidence.is_some())
            );
            assert_eq!(
                error.transaction.as_deref().copied(),
                operation.current_identity()
            );
            assert_eq!(
                journal.status,
                if ordinal == MAX_TRANSACTION_IDENTITIES_PER_STEP_V1 {
                    WorkflowStatusV1::Failed
                } else {
                    WorkflowStatusV1::InProgress
                }
            );
            assert!(
                run_until_interrupted(&world, handle.run(&driver, &options()))
                    .unwrap()
                    .is_err(),
                "default options cannot replace a closed identity"
            );
            assert!(world.take_trace().is_empty());
            run_until_interrupted(&world, handle.recover(Some(&driver), &retry))
                .unwrap()
                .unwrap();
            assert!(
                world.take_trace().is_empty(),
                "recovery never signs even with retry requested"
            );
        }
        let handle = engine(&world, storage).workflow(plan).unwrap();
        let error = run_until_interrupted(&world, handle.run(&driver, &retry))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, WorkflowErrorCode::Rejected);
        assert_eq!(
            handle.journal_snapshot().unwrap().unwrap().steps[0]
                .transaction
                .as_ref()
                .unwrap()
                .attempts
                .len(),
            usize::from(MAX_TRANSACTION_IDENTITIES_PER_STEP_V1)
        );
        assert!(
            world.take_trace().is_empty(),
            "a fresh explicit call cannot reopen exhausted capacity"
        );
    }
}

#[test]
fn retransmission_needs_sequence_space_through_finality() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let driver = CustodyDriver {
        secret_share: Vec::new(),
        custody: Mutex::new(Vec::new()),
    };
    let handle = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(DispatchOutcome::Ambiguous {
            detail: "lost response".into(),
        })],
        vec![FakeStatus::Outcome(CommittedOutcome::ExactAbsence)],
    );
    let first = run_until_interrupted(&world, handle.run(&driver, &options()))
        .unwrap()
        .unwrap_err();
    assert_eq!(first.code, WorkflowErrorCode::SubmissionOutcomeUnknown);
    assert_eq!(
        world.take_trace(),
        ["sign:0#1+0", "dispatch:0#1+0", "status:0#1+0"]
    );
    let mut journal = handle.journal_snapshot().unwrap().unwrap();
    journal.sequence = u64::MAX - 1;
    let original = journal.encode_record().unwrap();
    storage.overwrite_unchecked(&handle.id(), original.clone());
    let reopened = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    world.script(
        vec![],
        vec![],
        vec![FakeStatus::Outcome(CommittedOutcome::ExactAbsence)],
    );
    let retry = WorkflowRunOptions {
        retransmit_identical_bytes: true,
        ..options()
    };
    let error = run_until_interrupted(&world, reopened.run(&driver, &retry))
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, WorkflowErrorCode::ResourceLimitExceeded);
    assert_eq!(error.stage, WorkflowStage::Store);
    assert_eq!(error.transaction, first.transaction);
    assert!(error.transaction.is_some());
    let bounds = error.bounds.unwrap();
    assert_eq!((bounds.actual, bounds.maximum), (5, 1));
    assert_eq!(world.take_trace(), ["status:0#1+0"]);
    assert_eq!(world.unconsumed(), 0);
    assert_eq!(storage.load(&handle.id()).unwrap(), Some(original));
}

#[test]
fn preflight_refusal_preserves_earlier_ambiguous_dispatch() {
    struct Denied;
    impl WorkflowLedger for Denied {
        fn prepare_dispatch<'a>(
            &'a self,
            _: &'a [u8],
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, Result<WorkflowFuture<'a, DispatchOutcome>, StepFailure>> {
            Box::pin(async {
                Err(StepFailure::new(
                    WorkflowErrorCode::AuthorizationDenied,
                    "grant revoked",
                ))
            })
        }
        fn dispatch<'a>(
            &'a self,
            _: &'a [u8],
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, DispatchOutcome> {
            panic!("a denied preflight cannot reach transport")
        }
        fn committed_outcome<'a>(
            &'a self,
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, CommittedOutcome> {
            Box::pin(async { CommittedOutcome::ExactAbsence })
        }
    }
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let original = engine(&world, storage.clone())
        .workflow(single_transaction())
        .unwrap();
    let driver = CustodyDriver {
        secret_share: Vec::new(),
        custody: Mutex::new(Vec::new()),
    };
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(DispatchOutcome::Ambiguous {
            detail: "acknowledgement lost".into(),
        })],
        vec![FakeStatus::Outcome(CommittedOutcome::ExactAbsence)],
    );
    let first = run_until_interrupted(&world, original.run(&driver, &options()))
        .unwrap()
        .unwrap_err();
    assert_eq!(first.code, WorkflowErrorCode::SubmissionOutcomeUnknown);
    let before = original.journal_snapshot().unwrap().unwrap();
    let retry = WorkflowRunOptions {
        retransmit_identical_bytes: true,
        ..options()
    };
    let denied = WorkflowEngine::new(storage, world.clone(), Arc::new(Denied), world.clone())
        .workflow(single_transaction())
        .unwrap();
    let refusal = run_until_interrupted(&world, denied.run(&driver, &retry))
        .unwrap()
        .unwrap_err();
    let after = original.journal_snapshot().unwrap().unwrap();
    assert_eq!(
        before.steps[0].transaction, after.steps[0].transaction,
        "preflight refusal consumed a dispatch without a send"
    );
    assert_eq!(first.transaction, refusal.transaction);
    assert_eq!(first.code, refusal.code);
    assert!(refusal.detail.contains("AuthorizationDenied"));
    assert!(refusal.detail.contains("grant revoked"));

    // A *polled* send that reports no new admission still uses its ordinal
    // because the first send may have committed.
    world.script(
        vec![],
        vec![FakeDispatch::Outcome(DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::AuthorizationDenied,
            detail: "transport declined".into(),
        })],
        vec![
            FakeStatus::Outcome(CommittedOutcome::ExactAbsence),
            FakeStatus::Outcome(CommittedOutcome::ExactAbsence),
        ],
    );
    let refusal = run_until_interrupted(&world, original.run(&driver, &retry))
        .unwrap()
        .unwrap_err();
    assert_eq!(refusal.code, first.code);
    let saved = original.journal_snapshot().unwrap().unwrap();
    let attempt = saved.steps[0]
        .transaction
        .as_ref()
        .unwrap()
        .current()
        .unwrap();
    assert_eq!(
        (attempt.dispatch_ordinal, attempt.possible_admissions),
        (2, 1)
    );
    assert_eq!(world.unconsumed(), 0);
}

#[test]
fn reopened_amx_signed_expiry_spends_no_dispatch_and_requires_new_authority() {
    struct ProofLedger {
        world: Arc<FakeWorkflowWorld>,
        result: Result<bool, StepFailure>,
    }
    impl WorkflowLedger for ProofLedger {
        fn certified_undispatched_expiry<'a>(
            &'a self,
            identity: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, Result<bool, StepFailure>> {
            Box::pin(async move {
                assert_eq!(*identity, self.world.identify(b"signed:0#1+0").unwrap());
                self.world.push_effect("expiry");
                self.result.clone()
            })
        }
        fn dispatch<'a>(
            &'a self,
            bytes: &'a [u8],
            identity: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, DispatchOutcome> {
            self.world.dispatch(bytes, identity)
        }
        fn committed_outcome<'a>(
            &'a self,
            identity: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, CommittedOutcome> {
            self.world.committed_outcome(identity)
        }
    }
    for read_only in [false, true] {
        let world = world();
        let storage = Arc::new(MemoryWorkflowStorage::new());
        let mut plan = single_transaction();
        plan.kind = WorkflowKindV1::AmxRelay;
        plan.steps[0].max_transaction_identities = 2;
        let reopen = |result| {
            let ledger = Arc::new(ProofLedger {
                world: world.clone(),
                result,
            });
            WorkflowEngine::new(storage.clone(), world.clone(), ledger, world.clone())
                .workflow(plan.clone())
                .unwrap()
        };
        let driver = CustodyDriver {
            secret_share: Vec::new(),
            custody: Mutex::new(Vec::new()),
        };
        // A new signature skips the hook. Backpressure releases the first ordinal.
        world.script(
            vec![FakeSign::Ok],
            vec![FakeDispatch::Outcome(DispatchOutcome::NotAdmitted {
                code: WorkflowErrorCode::LocalResourceUnavailable,
                detail: "busy".into(),
            })],
            vec![],
        );
        let handle = reopen(Ok(true));
        let first = run_until_interrupted(&world, handle.run(&driver, &options()))
            .unwrap()
            .unwrap_err();
        assert_eq!(first.code, WorkflowErrorCode::LocalResourceUnavailable);
        assert_eq!(world.take_trace(), ["sign:0#1+0", "dispatch:0#1+0"]);
        let before = storage.load(&handle.id()).unwrap();

        let refused = reopen(Err(StepFailure::new(
            WorkflowErrorCode::EvidenceUnavailable,
            "no proof",
        )));
        let error = run_until_interrupted(&world, refused.run(&driver, &options()))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.stage, WorkflowStage::Reconcile);
        assert_eq!(error.code, WorkflowErrorCode::EvidenceUnavailable);
        assert_eq!(world.take_trace(), ["expiry"]);
        assert_eq!(storage.load(&handle.id()).unwrap(), before);
        let idle = reopen(Ok(false));
        run_until_interrupted(&world, idle.recover(None, &options()))
            .unwrap()
            .unwrap();
        assert_eq!(world.take_trace(), ["expiry"]);
        assert_eq!(storage.load(&handle.id()).unwrap(), before);

        if read_only {
            let progress = run_until_interrupted(&world, handle.recover(None, &options()))
                .unwrap()
                .unwrap();
            assert_eq!(progress.status, WorkflowStatusV1::InProgress);
        } else {
            let closed = run_until_interrupted(&world, handle.run(&driver, &options()))
                .unwrap()
                .unwrap_err();
            assert_eq!(closed.code, WorkflowErrorCode::Expired);
        }
        assert_eq!(world.take_trace(), ["expiry"]);
        let journal = handle.journal_snapshot().unwrap().unwrap();
        let op = journal.steps[0].transaction.as_ref().unwrap();
        let attempt = op.current().unwrap();
        assert_eq!(
            (attempt.dispatch_ordinal, attempt.possible_admissions),
            (0, 0)
        );
        assert_eq!(
            attempt.evidence.as_ref().unwrap().kind,
            AttemptEvidenceKindV1::LedgerExpired
        );
        assert!(op.signed_transaction.is_none());
        assert_eq!(op.attempts.len(), 1);

        let retry = WorkflowRunOptions {
            retry_rejected_step: true,
            ..options()
        };
        world.script(
            vec![FakeSign::Ok],
            vec![FakeDispatch::Outcome(DispatchOutcome::Accepted)],
            vec![FakeStatus::Outcome(CommittedOutcome::Applied {
                block_height: Some(4),
            })],
        );
        let done = run_until_interrupted(&world, handle.run(&driver, &retry))
            .unwrap()
            .unwrap();
        assert_eq!(done.status, WorkflowStatusV1::Completed);
        assert_eq!(
            world.take_trace(),
            ["sign:0#2+0", "dispatch:0#2+0", "status:0#2+0"]
        );
        assert_eq!(world.unconsumed(), 0);
    }
}

#[test]
fn retained_signed_identity_may_authorize_one_replacement_but_not_a_cascade() {
    let world = world();
    let storage = Arc::new(MemoryWorkflowStorage::new());
    let plan = plan(vec![
        StepDescriptorV1::transaction("register", fixture_digest("intent:register"))
            .with_max_transaction_identities(
                super::contract::MAX_TRANSACTION_IDENTITIES_PER_STEP_V1,
            ),
    ]);
    let driver = CustodyDriver {
        secret_share: Vec::new(),
        custody: Mutex::new(Vec::new()),
    };
    let handle = engine(&world, storage.clone())
        .workflow(plan.clone())
        .unwrap();
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(DispatchOutcome::Accepted)],
        vec![FakeStatus::Outcome(CommittedOutcome::ObservedNotFinal)],
    );
    assert!(
        run_until_interrupted(&world, handle.run(&driver, &options()))
            .unwrap()
            .is_err()
    );
    assert_eq!(
        world.take_trace(),
        ["sign:0#1+0", "dispatch:0#1+0", "status:0#1+0"]
    );
    let handle = engine(&world, storage).workflow(plan).unwrap();
    world.script(
        vec![FakeSign::Ok],
        vec![FakeDispatch::Outcome(DispatchOutcome::Accepted)],
        vec![
            FakeStatus::Outcome(CommittedOutcome::Rejected {
                detail: "original closed".into(),
            }),
            FakeStatus::Outcome(CommittedOutcome::Rejected {
                detail: "replacement closed".into(),
            }),
        ],
    );
    let mut retry = options();
    retry.retry_rejected_step = true;
    let error = run_until_interrupted(&world, handle.run(&driver, &retry))
        .unwrap()
        .unwrap_err();
    assert_eq!(error.detail, "replacement closed");
    assert_eq!(
        world.take_trace(),
        [
            "status:0#1+0",
            "sign:0#2+0",
            "dispatch:0#2+0",
            "status:0#2+0"
        ]
    );
    assert_eq!(
        handle.journal_snapshot().unwrap().unwrap().steps[0]
            .transaction
            .as_ref()
            .unwrap()
            .attempts
            .len(),
        2
    );
    assert_eq!(world.unconsumed(), 0);
}
