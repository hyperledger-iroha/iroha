//! A failed proof read can precede an authenticated execution within the same call.

use super::*;
use crate::workflow::{AttemptEvidenceKindV1, TransactionStateV1, WorkflowStage};

fn polling_options() -> PrivateSettlementRunOptions {
    let mut options = PrivateSettlementRunOptions::default();
    options.workflow.poll_interval = Duration::from_millis(1);
    options.workflow.observation_timeout = Duration::from_secs(30);
    options
}

fn assert_original_refusal(error: PrivateSettlementError, expected: u64) {
    let PrivateSettlementError::Protocol(report) = error else {
        panic!("expected a typed transport refusal, got {error:?}");
    };
    assert!(
        matches!(report.downcast_ref::<norito::Error>(), Some(norito::Error::AllocationFailed { bytes }) if *bytes == expected),
        "expected AllocationFailed({expected}), got {report:?}"
    );
}

fn rejected_identity(journal: &WorkflowJournalV1, step: usize) -> TransactionIdentityV1 {
    let carrier = journal.steps[step].transaction.as_ref().unwrap();
    assert_eq!(carrier.state, TransactionStateV1::Rejected);
    assert_eq!(carrier.attempts.len(), 1);
    let attempt = &carrier.attempts[0];
    assert_eq!(attempt.dispatch_ordinal, 1);
    assert_eq!(
        attempt.evidence.as_ref().unwrap().kind,
        AttemptEvidenceKindV1::LedgerRejected
    );
    attempt.identity.unwrap()
}

fn assert_rejection(error: PrivateSettlementError, journal: &WorkflowJournalV1, step: usize) {
    let identity = rejected_identity(journal, step);
    let PrivateSettlementError::Workflow(error) = error else {
        panic!("authenticated rejection hidden by {error:?}");
    };
    assert_eq!(error.code, WorkflowErrorCode::Rejected);
    assert_eq!(error.stage, WorkflowStage::Reconcile);
    assert_eq!(error.step_index, Some(step as u32));
    assert_eq!(error.transaction.as_deref(), Some(&identity));
    assert_eq!(error.last_validated_sequence, Some(journal.sequence));
    assert_eq!(error.progress.as_deref(), Some(&journal.progress()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_transient_read_yields_to_authenticated_carrier_rejection() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    for (phase, height) in [(REGISTER, 2), (FINALIZE, 3)] {
        let (open, transport, _) = restart_fixture(100, false, false);
        {
            let mut world = transport.0.lock().unwrap();
            world.reject_register = phase == REGISTER;
            world.reject_finalize = phase == FINALIZE;
            world.fail_next_proof_at = Some(height);
        }
        let operation = open();
        let error = operation.run(&polling_options()).await.unwrap_err();
        let journal = operation.load().unwrap().unwrap();
        assert_rejection(error, &journal, phase);
        assert_eq!(journal.steps[COMMIT].is_done(), phase == FINALIZE);
        let world = transport.0.lock().unwrap();
        assert!(world.fail_next_proof_at.is_none());
        assert_eq!(world.submissions, if phase == REGISTER { 1 } else { 2 });
        assert!(world.receipt.is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_transient_read_yields_to_rejected_abort_child() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(3, true, false);
    let mut interrupted = polling_options();
    interrupted.workflow.observation_timeout = Duration::ZERO;
    assert!(open().run(&interrupted).await.is_err());
    // The sponsor knows only Register at height two. The ordinary Abort lands past expiry.
    advance_tip(&transport, 3);
    {
        let mut world = transport.0.lock().unwrap();
        world.defer_registration_observation = false;
        world.fail_next_proof_at = Some(4);
    }
    let operation = open();
    let reason = PrivateSettlementAbortReasonV1::ParticipantRejected;
    let error = operation
        .abort(reason, &polling_options())
        .await
        .unwrap_err();
    let abort = operation.active_abort().unwrap().unwrap();
    assert_eq!(abort.reason, reason);
    assert_rejection(error, &abort.handle.journal_snapshot().unwrap().unwrap(), 0);
    let world = transport.0.lock().unwrap();
    assert!(world.fail_next_proof_at.is_none());
    assert_eq!(world.submissions, 2);
    assert!(world.receipt.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_recovery_returns_rejected_progress_after_transient_read() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(100, true, false);
    transport.0.lock().unwrap().reject_register = true;
    let mut interrupted = polling_options();
    interrupted.workflow.observation_timeout = Duration::ZERO;
    assert!(open().run(&interrupted).await.is_err());
    let original = open().load().unwrap().unwrap();
    let carrier = original.steps[REGISTER].transaction.as_ref().unwrap();
    assert!(carrier.state.may_still_commit());
    let retained = carrier.current_identity().unwrap();
    {
        let mut world = transport.0.lock().unwrap();
        world.defer_registration_observation = false;
        world.fail_next_proof_at = Some(2);
    }
    let operation = open();
    let recovered = operation.recover(&polling_options()).await.unwrap();
    let journal = operation.load().unwrap().unwrap();
    assert_eq!(rejected_identity(&journal, REGISTER), retained);
    assert_eq!(recovered.progress, Some(journal.progress()));
    assert!(recovered.outcome.is_none());
    let world = transport.0.lock().unwrap();
    assert!(world.fail_next_proof_at.is_none());
    assert_eq!(world.submissions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_unresolved_read_preserves_original_failure() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(100, false, false);
    let mut options = polling_options();
    options.workflow.observation_timeout = Duration::ZERO;
    transport.0.lock().unwrap().fail_next_proof_at = Some(2);
    let operation = open();
    assert_original_refusal(operation.run(&options).await.unwrap_err(), 17);
    let journal = operation.load().unwrap().unwrap();
    let carrier = journal.steps[REGISTER].transaction.as_ref().unwrap();
    assert!(carrier.state.may_still_commit());
    assert_eq!(carrier.attempts.len(), 1);
    assert!(carrier.attempts[0].identity.is_some());
    assert!(carrier.attempts[0].evidence.is_none());
    assert_eq!(transport.0.lock().unwrap().submissions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_authenticated_rejection_preserves_fresh_recovery_failure() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(100, false, false);
    {
        let mut world = transport.0.lock().unwrap();
        world.reject_register = true;
        world.fail_next_proof_at = Some(2);
        world.fail_next_receipt = true;
    }
    let operation = open();
    assert_original_refusal(operation.run(&polling_options()).await.unwrap_err(), 29);
    rejected_identity(&operation.load().unwrap().unwrap(), REGISTER);
    let world = transport.0.lock().unwrap();
    assert!(world.fail_next_proof_at.is_none());
    assert!(!world.fail_next_receipt);
    assert_eq!(world.submissions, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_transient_read_keeps_verified_business_success_first() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(100, false, false);
    transport.0.lock().unwrap().fail_next_proof_at = Some(3);
    let operation = open();
    let settled = operation.run(&polling_options()).await.unwrap();
    let receipt = settled.outcome.settled_receipt().unwrap();
    let journal = operation.load().unwrap().unwrap();
    let carrier = journal.steps[FINALIZE].transaction.as_ref().unwrap();
    assert_eq!(carrier.attempts.len(), 1);
    let attempt = &carrier.attempts[0];
    assert_eq!(
        attempt.evidence.as_ref().unwrap().kind,
        AttemptEvidenceKindV1::Applied
    );
    assert_eq!(
        receipt.transaction_hash(),
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed(
            attempt.identity.unwrap().signed_transaction_hash
        ))
    );
    assert_eq!(receipt.receipt().finalized_height, 3);
    let world = transport.0.lock().unwrap();
    assert!(world.fail_next_proof_at.is_none());
    assert_eq!(world.submissions, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_settlement_rejection_preserves_unrelated_read_and_driver_failures() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (open, transport, _) = restart_fixture(100, false, false);
    transport.0.lock().unwrap().reject_register = true;
    let operation = open();
    assert!(operation.run(&polling_options()).await.is_err());
    let identity = rejected_identity(&operation.load().unwrap().unwrap(), REGISTER);
    let ledger = &operation.ledger;
    // Only the exact persisted rejection can be reverified without another proof read.
    ledger.begin_call(0).unwrap();
    let mut other = identity;
    other.entrypoint_hash[0] ^= 1;
    assert!(matches!(
        ledger.committed_outcome(&other).await,
        CommittedOutcome::ReadFailed { .. }
    ));
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::Rejected { .. }
    ));
    assert!(matches!(
        ledger.take_error().unwrap(),
        Some(PrivateSettlementError::ReadBudget)
    ));
    ledger.remember_error(PrivateSettlementError::Capacity);
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::Rejected { .. }
    ));
    assert!(matches!(
        ledger.take_error().unwrap(),
        Some(PrivateSettlementError::Capacity)
    ));
}
