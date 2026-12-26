//! Per-call paid authorization and authenticated carrier rejection across restarts.

use super::*;
use crate::workflow::{
    TransactionInputV1, WorkflowJournalV1, contract::MAX_TRANSACTION_IDENTITIES_PER_STEP_V1,
    record_digest,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    block::{BlockSignatures, builder::BlockBuilder},
    transaction::error::{TransactionLimitError, TransactionRejectionReason},
};

fn retry_options() -> NativePaymentRunOptions {
    let mut policy = options();
    policy.workflow.observation_timeout = Duration::from_secs(30);
    policy.workflow.retry_rejected_step = true;
    policy
}

fn replacement_transaction(
    request: &NativePaymentRequest,
    first: &SignedTransaction,
    creation_time_ms: u64,
) -> SignedTransaction {
    let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
    let mut builder = TransactionBuilder::new(
        request.intent.network_id,
        first.authority().clone(),
        request.fee_payment.clone(),
    )
    .with_instructions([SettlementInstructionBox::Atomic(request.intent.clone())]);
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let replacement = builder.sign(key.private_key());
    assert_ne!(replacement.hash(), first.hash());
    replacement
}

fn persist_inputs(
    storage: &dyn WorkflowStorage,
    id: &WorkflowId,
    inputs: impl IntoIterator<Item = TransactionInputV1>,
) -> WorkflowProgressV1 {
    let record = storage.load(id).unwrap().unwrap();
    let mut journal = WorkflowJournalV1::decode_record(&record).unwrap();
    for input in inputs {
        journal.apply_transaction(0, input).unwrap();
    }
    journal.sequence += 1;
    storage
        .compare_and_store(
            id,
            Some(&record_digest(&record)),
            &journal.encode_record().unwrap(),
        )
        .unwrap();
    journal.progress()
}

fn rejection(error: NativePaymentError) -> WorkflowProgressV1 {
    let NativePaymentError::Workflow(error) = error else {
        panic!("expected a reconciled carrier rejection: {error:?}");
    };
    assert_eq!(error.code, WorkflowErrorCode::Rejected);
    assert_eq!(error.stage, WorkflowStage::Reconcile);
    let progress = *error.progress.unwrap();
    assert_eq!(progress.steps[0].state, "rejected");
    let last = progress.steps[0].identities.last().unwrap();
    assert_eq!(last.identity.as_ref(), error.transaction.as_deref());
    assert_eq!(
        last.evidence.as_ref().unwrap().kind,
        AttemptEvidenceKindV1::LedgerRejected
    );
    progress
}

#[tokio::test]
async fn explicit_retry_reopens_only_the_authenticated_rejection_and_signs_once() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for interrupted in [false, true] {
        check_replacement(interrupted).await;
    }
}

async fn check_replacement(interrupted: bool) {
    let (mut native, request, first, source) = fixture(true);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journal")).unwrap());
    assert_eq!(
        request.plan().unwrap().steps[0].max_transaction_identities,
        MAX_TRANSACTION_IDENTITIES_PER_STEP_V1
    );
    assert_eq!(MAX_TRANSACTION_IDENTITIES_PER_STEP_V1, 8);
    let (original, account) = operation(
        request.clone(),
        first.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    let retry = retry_options();
    // Even with retry selected at the outset, a freshly signed rejection ends this call.
    let closed = rejection(original.submit(&retry).await.unwrap_err());
    assert_eq!(closed.steps[0].identities.len(), 1);
    assert_eq!(
        closed.steps[0].identities[0].identity,
        Some(identity(&first))
    );
    assert_eq!(
        rejection(original.submit(&options()).await.unwrap_err()),
        closed
    );
    assert_eq!(
        rejection(original.resume(&retry).await.unwrap_err()),
        closed
    );
    let recovered = original.recover(&retry).await.unwrap();
    assert_eq!(recovered.carrier.as_ref(), Some(&closed));
    assert!(recovered.receipt.is_none());
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    drop(original);
    drop(account);

    // The only new proof the gateway can now supply is for the replacement.
    // Reopening requires the authenticated first carrier from retained custody.
    let mut source = Arc::try_unwrap(source).ok().unwrap();
    let header = native.next_header();
    let replacement = replacement_transaction(&request, &first, header.creation_time_ms - 1);
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(replacement.clone());
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(
        &mut block,
        vec![Err(TransactionRejectionReason::LimitCheck(
            TransactionLimitError {
                reason: "rejected replacement".into(),
            },
        ))],
    );
    source.proofs.clear();
    source.proofs.insert(3, native.certify(block));
    source.carrier_height = Some(3);
    if interrupted {
        // A crash after persisting the replacement's unsigned payload cannot
        // carry the old call's authorization across a process boundary.
        persist_inputs(
            storage.as_ref(),
            &closed.workflow_id,
            [
                TransactionInputV1::OpenAttempt,
                TransactionInputV1::BuildStarted,
                TransactionInputV1::PayloadBuilt {
                    payload: norito::encode_canonical(replacement.payload()).unwrap(),
                },
            ],
        );
    }
    let (restarted, account) = operation(
        request,
        replacement.clone(),
        Arc::new(source),
        &native,
        storage,
    );
    assert_eq!(restarted.id(), closed.workflow_id);
    if interrupted {
        assert!(matches!(
            restarted.submit(&options()).await,
            Err(NativePaymentError::NewAttemptAuthorizationRequired { .. })
        ));
        assert!(matches!(
            restarted.resume(&retry).await,
            Err(NativePaymentError::NewAttemptAuthorizationRequired { .. })
        ));
        assert_eq!(account.signs.load(Ordering::Relaxed), 0);
        assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    }
    let second = rejection(restarted.submit(&retry).await.unwrap_err());
    let attempts = &second.steps[0].identities;
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0], closed.steps[0].identities[0]);
    assert_eq!(attempts[1].identity, Some(identity(&replacement)));
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
}

// A competing workflow runner publishes its journal after selection but
// immediately before the caller can take the first or second runner lease.
struct CompetingRunner {
    inner: FileWorkflowStorage,
    winner: WorkflowJournalV1,
    until: AtomicU8,
}

impl WorkflowStorage for CompetingRunner {
    fn durability(&self) -> WorkflowStorageDurability {
        self.inner.durability()
    }
    fn load(&self, id: &WorkflowId) -> Result<Option<Vec<u8>>, WorkflowStorageError> {
        self.inner.load(id)
    }
    fn compare_and_store(
        &self,
        id: &WorkflowId,
        expected: Option<&Digest32>,
        record: &[u8],
    ) -> Result<(), WorkflowStorageError> {
        self.inner.compare_and_store(id, expected, record)
    }
    fn acquire_runner(
        &self,
        id: &WorkflowId,
    ) -> Result<Box<dyn WorkflowRunnerLease>, WorkflowStorageError> {
        if *id == self.winner.id()
            && self
                .until
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                == Ok(1)
        {
            let _winner = self.inner.acquire_runner(id)?;
            let previous = self.inner.load(id)?;
            self.inner.compare_and_store(
                id,
                previous.as_deref().map(record_digest).as_ref(),
                &self.winner.encode_record().unwrap(),
            )?;
        }
        self.inner.acquire_runner(id)
    }
}

#[tokio::test]
async fn stale_selection_cannot_sign_dispatch_or_replace_a_competing_attempt() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, first, source) = fixture(true);
    let root = tempfile::tempdir().unwrap();
    let (payment, _) = operation(
        request.clone(),
        first.clone(),
        source.clone(),
        &native,
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("initial")).unwrap()),
    );
    rejection(payment.submit(&options()).await.unwrap_err());
    let closed = payment.handle.journal_snapshot().unwrap().unwrap();
    drop(payment);
    let replacement =
        replacement_transaction(&request, &first, native.next_header().creation_time_ms - 1);
    let mut winner = closed.clone();
    let mut apply = |input| {
        winner.apply_transaction(0, input).unwrap();
        winner.sequence += 1;
        winner.clone()
    };
    let prepared = apply(TransactionInputV1::OpenAttempt);
    apply(TransactionInputV1::BuildStarted);
    apply(TransactionInputV1::PayloadBuilt {
        payload: norito::encode_canonical(replacement.payload()).unwrap(),
    });
    let signed = apply(TransactionInputV1::Signed {
        signed_transaction: replacement.encode_wire_v1().unwrap(),
        identity: identity(&replacement),
    });
    apply(TransactionInputV1::DispatchIntent {
        retransmission_after_exact_absence: false,
    });
    apply(TransactionInputV1::DispatchAccepted);
    let rejected = apply(TransactionInputV1::ReconciledRejected {
        detail: "another runner's rejection has no authenticated checkpoint here".into(),
    });
    for (name, lease, winner) in [
        ("create", 1, &prepared),
        ("submit", 1, &prepared),
        ("resume", 1, &signed),
        ("retry", 2, &rejected),
    ] {
        let storage = Arc::new(CompetingRunner {
            inner: FileWorkflowStorage::open_or_create(root.path().join(name)).unwrap(),
            winner: winner.clone(),
            until: AtomicU8::new(lease),
        });
        if name != "create" {
            storage
                .compare_and_store(&closed.id(), None, &closed.encode_record().unwrap())
                .unwrap();
        }
        let (stale, account) = operation(
            request.clone(),
            replacement.clone(),
            source.clone(),
            &native,
            storage,
        );
        let result = match name {
            "resume" => stale.resume(&retry_options()).await,
            "retry" => stale.submit(&retry_options()).await,
            _ => stale.submit(&options()).await,
        };
        let NativePaymentError::Workflow(error) = result.unwrap_err() else {
            panic!("expected a journal conflict on {name}");
        };
        assert_eq!(error.code, WorkflowErrorCode::JournalConflict, "{name}");
        assert_eq!(error.progress.as_deref(), Some(&winner.progress()));
        assert_eq!(
            stale.handle.journal_snapshot().unwrap().as_ref(),
            Some(winner)
        );
        assert_eq!(account.signs.load(Ordering::Relaxed), 0);
        assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    }
}

#[tokio::test]
async fn journal_rejection_without_a_certified_outcome_cannot_authorize_a_replacement() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(true);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journal")).unwrap());
    let (payment, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    let closed = rejection(payment.submit(&options()).await.unwrap_err());
    drop(payment);
    drop(account);
    let mut source = Arc::try_unwrap(source).ok().unwrap();
    source.finality_root = Arc::new(tempfile::tempdir().unwrap());
    source.exact_absence.store(true, Ordering::Relaxed);
    let (restarted, account) = operation(request, transaction, Arc::new(source), &native, storage);
    assert!(matches!(
        restarted.submit(&retry_options()).await,
        Err(NativePaymentError::Observation { cause, .. })
            if matches!(*cause, NativePaymentObservationError::CandidateMismatch)
    ));
    assert_eq!(restarted.handle.progress().unwrap(), Some(closed));
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn admission_refusal_does_not_authorize_another_paid_identity() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(true);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journal")).unwrap());
    let (payment, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    store_carrier_journal(
        storage.as_ref(),
        &payment,
        &account,
        &request,
        norito::encode_canonical(transaction.payload()).unwrap(),
        Some(&transaction),
    );
    let refused = persist_inputs(
        storage.as_ref(),
        &payment.id(),
        [
            TransactionInputV1::DispatchIntent {
                retransmission_after_exact_absence: false,
            },
            TransactionInputV1::DispatchRefused {
                detail: "admission refused".into(),
            },
        ],
    );
    assert!(matches!(
        payment.submit(&retry_options()).await,
        Err(NativePaymentError::Workflow(WorkflowError {
            code: WorkflowErrorCode::Rejected,
            stage: WorkflowStage::Submit,
            ..
        }))
    ));
    assert_eq!(payment.handle.progress().unwrap(), Some(refused));
    assert_eq!(source.proof_reads.load(Ordering::Relaxed), 0);
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn transient_read_keeps_unresolved_failure_until_exact_rejection_or_success() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for action in ["submit", "resume", "recover", "success", "fresh_failure"] {
        let (native, request, transaction, source) = fixture(action != "success");
        let root = tempfile::tempdir().unwrap();
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journal")).unwrap());
        let (payment, account) = operation(request, transaction, source.clone(), &native, storage);
        if matches!(action, "resume" | "recover") {
            source.fail_next_proof.store(true, Ordering::Relaxed);
            let mut first = options();
            first.workflow.observation_timeout = Duration::ZERO;
            assert!(matches!(
                payment.submit(&first).await,
                Err(NativePaymentError::Observation { cause, .. })
                    if matches!(*cause, NativePaymentObservationError::Encoding(
                        norito::Error::AllocationFailed { bytes: 17 }
                    ))
            ));
            let pending = payment.handle.progress().unwrap().unwrap();
            assert!(pending.steps[0].identities[0].evidence.is_none());
        }
        source.fail_next_proof.store(true, Ordering::Relaxed);
        let mut policy = options();
        policy.workflow.observation_timeout = Duration::from_secs(30);
        match action {
            "submit" => {
                rejection(payment.submit(&policy).await.unwrap_err());
            }
            "resume" => {
                rejection(payment.resume(&policy).await.unwrap_err());
            }
            "recover" => {
                let recovered = payment.recover(&policy).await.unwrap();
                assert!(recovered.receipt.is_none());
                let progress = recovered.carrier.unwrap();
                assert_eq!(progress.steps[0].state, "rejected");
                assert_eq!(
                    progress.steps[0].identities[0]
                        .evidence
                        .as_ref()
                        .unwrap()
                        .kind,
                    AttemptEvidenceKindV1::LedgerRejected
                );
            }
            "success" => {
                let receipt = payment.submit(&policy).await.unwrap().receipt;
                assert_eq!(receipt.transaction_hash(), account.transaction.hash());
            }
            "fresh_failure" => {
                source
                    .fail_lookup_after_dispatch
                    .store(true, Ordering::Relaxed);
                assert!(matches!(
                    payment.submit(&policy).await,
                    Err(NativePaymentError::Observation { cause, .. })
                        if matches!(*cause, NativePaymentObservationError::Encoding(
                            norito::Error::AllocationFailed { bytes: 29 }
                        ))
                ));
                assert_eq!(
                    payment.handle.progress().unwrap().unwrap().steps[0].state,
                    "rejected"
                );
            }
            _ => unreachable!(),
        }
        assert!(!source.fail_next_proof.load(Ordering::Relaxed));
        assert_eq!(account.signs.load(Ordering::Relaxed), 1);
        assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    }
}
