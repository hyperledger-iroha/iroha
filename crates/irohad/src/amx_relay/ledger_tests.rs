//! Exact-quorum proof controls for relay outcomes; synthetic outputs do not qualify payments.

use super::*;
use iroha_data_model::{
    executor::ValidationFail, sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::error::TransactionRejectionReason,
};
use std::collections::BTreeMap;

pub(super) struct FixtureSource {
    pub(super) proofs: BTreeMap<u64, SumeragiFinalityProof>,
    pub(super) location: Option<Location>,
}
impl Source for FixtureSource {
    fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>> {
        Box::pin(async { Ok(self.proofs.keys().next_back().copied().unwrap_or(0)) })
    }
    fn locate(&self, _: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>> {
        Box::pin(async {
            self.location
                .ok_or_else(|| eyre!("fixture status unavailable"))
        })
    }
    fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>> {
        Box::pin(async move {
            self.proofs
                .get(&height.get())
                .cloned()
                .map(|proof| ProofInput::Fixture(Box::new(proof)))
                .ok_or_else(|| eyre!("fixture has no unrelated later block"))
        })
    }
}
struct NoDispatch;
impl WorkflowLedger for NoDispatch {
    fn dispatch<'a>(
        &'a self,
        _: &'a [u8],
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        panic!("proof observation cannot dispatch")
    }
    fn committed_outcome<'a>(
        &'a self,
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        panic!("proof observation cannot delegate status finality")
    }
}
pub(super) fn fixture(
    rejected: bool,
) -> (RelayLedger, TransactionIdentityV1, SumeragiFinalityVerifier) {
    carrier_fixture(rejected, 2, Some(Location::Observed(Some(2))))
}
fn carrier_fixture(
    rejected: bool,
    height: u64,
    location: Option<Location>,
) -> (RelayLedger, TransactionIdentityV1, SumeragiFinalityVerifier) {
    let mut fixture = NativeFinalityFixture::start("amx-relay-proof");
    let root = fixture.verifier();
    let mut proofs = BTreeMap::from([(1, fixture.genesis_proof().clone())]);
    for prior in 2..height {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        proofs.insert(prior, fixture.certify(block));
    }
    let mut block = fixture.block_with_submitted_work(fixture.next_header());
    let transaction = block.external_transactions().next().unwrap();
    let identity = TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(transaction.hash()).as_ref(),
        entrypoint_hash: *Hash::from(transaction.hash_as_entrypoint()).as_ref(),
    };
    let authority = transaction.authority().clone();
    let fee_payment = transaction.fee_payment_intent().clone();
    let Executable::Instructions(instructions) = transaction.instructions() else {
        panic!("fixture is native")
    };
    let digest = instruction_digest(&instructions[0]).unwrap();
    if rejected {
        NativeFinalityFixture::install_network_results(
            &mut block,
            vec![Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted("synthetic AMX rejection".into()),
            ))],
        );
    }
    proofs.insert(height, fixture.certify(block));
    let source = FixtureSource { proofs, location };
    let ledger = RelayLedger {
        source: Arc::new(source),
        dispatch: Arc::new(NoDispatch),
        custody: PendingCustody::for_test(&root, authority.clone()),
        original: root.clone().into_genesis_verifier(),
        network: fixture.network_id(),
        authority,
        fee_payment,
        instruction: Mutex::new(Some(digest)).into(),
        approval: Mutex::new(None).into(),
        source_plan: Mutex::new(None).into(),
        handoff: Mutex::new(None).into(),
        test_lease: Mutex::new(None).into(),
        max_reads: 4,
        reads: AtomicUsize::new(4).into(),
    }
    .with_test_observation();
    (ledger, identity, root)
}

#[tokio::test]
async fn relay_authenticates_last_payment_without_successor_and_after_restart() {
    let (ledger, identity, root) = fixture(false);
    assert_eq!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::Applied {
            block_height: Some(2)
        }
    );
    // Restart discards verifier caches. The same original H2 is authenticated again.
    ledger.test_lease.lock().unwrap().take();
    let restarted = RelayLedger {
        source: ledger.source.clone(),
        dispatch: Arc::new(NoDispatch),
        custody: ledger.custody.reopen_for_test(),
        original: root.into_genesis_verifier(),
        network: ledger.network,
        authority: ledger.authority.clone(),
        fee_payment: ledger.fee_payment.clone(),
        instruction: Mutex::new(*ledger.instruction.lock().unwrap()).into(),
        approval: Mutex::new(None).into(),
        source_plan: Mutex::new(None).into(),
        handoff: Mutex::new(None).into(),
        test_lease: Mutex::new(None).into(),
        max_reads: 4,
        reads: AtomicUsize::new(4).into(),
    }
    .with_test_observation();
    assert_eq!(
        restarted.committed_outcome(&identity).await,
        CommittedOutcome::Applied {
            block_height: Some(2)
        }
    );
}

#[tokio::test]
async fn relay_recovers_exact_checkpoint_before_pruned_status_or_redispatch() {
    for (rejected, hint) in [(false, 2), (true, 2), (false, 3), (true, 3)] {
        let (mut ledger, identity, _) = fixture(rejected);
        assert!(matches!(
            ledger.select_carrier_identity(&identity).await.unwrap(),
            CarrierSelection::Pending {
                inspected: 0,
                target: 0
            }
        ));
        // Crash after publishing the destination checkpoint, before reporting the
        // outcome to the workflow. No status index or online proof survives.
        ledger.reads.store(2, Ordering::Relaxed);
        let block = ledger
            .carrier_block(&identity, hint)
            .await
            .expect("an inflated locator must not skip the original certified carrier");
        assert_eq!(block.height(), 2);
        // Even a purported deadline before this block cannot turn an
        // authenticated inclusion into proof of non-execution.
        assert!(!verified_expiry(&block, identity, 0).unwrap());
        assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
        let wire = block
            .block()
            .external_transactions()
            .next()
            .unwrap()
            .encode_wire_v1()
            .unwrap();
        drop(block);
        ledger.test_lease.lock().unwrap().take();
        ledger.custody = ledger.custody.reopen_for_test();
        ledger.source = Arc::new(FixtureSource {
            proofs: BTreeMap::new(),
            location: Some(Location::Absent),
        });
        let instruction = ledger.instruction.lock().unwrap().unwrap();
        ledger.begin_test_observation(instruction, None).unwrap();
        let outcome = ledger.committed_outcome(&identity).await;
        if rejected {
            assert!(matches!(outcome, CommittedOutcome::Rejected { .. }));
        } else {
            assert_eq!(
                outcome,
                CommittedOutcome::Applied {
                    block_height: Some(2)
                },
                "pruned status must not override the authenticated carrier checkpoint"
            );
        }
        // A stale journal's dispatch intent cannot send an already executed input.
        assert_eq!(
            ledger.dispatch(&wire, &identity).await,
            DispatchOutcome::AlreadyKnown
        );
        assert_eq!(ledger.reads.load(Ordering::Relaxed), ledger.max_reads);
        let mut wrong = identity;
        wrong.entrypoint_hash[0] ^= 1;
        assert!(matches!(
            ledger.committed_outcome(&wrong).await,
            CommittedOutcome::ReadFailed { .. }
        ));
        assert_eq!(ledger.committed_outcome(&identity).await, outcome);
    }
}

#[tokio::test]
async fn pruned_locator_recovers_each_exact_carrier_before_retry_even_mid_walk() {
    for (rejected, inspected) in [(false, 0u64), (true, 0), (false, 1), (true, 1)] {
        let (mut ledger, identity, _) = fixture(rejected);
        let instruction = ledger.instruction.lock().unwrap().unwrap();
        assert!(matches!(
            ledger.select_carrier_identity(&identity).await.unwrap(),
            CarrierSelection::Pending {
                inspected: 0,
                target: 0
            }
        ));
        if inspected == 1 {
            ledger.reads.store(1, Ordering::Relaxed);
            assert!(ledger.carrier_block(&identity, u64::MAX).await.is_err());
        }
        // Interrupt after selecting the signed bytes or after the first publication.
        // Neither the old locator, the consumed proof nor an H3 is available on reopen.
        let mut proofs = BTreeMap::new();
        for height in inspected + 1..=2 {
            let proof = ledger
                .source
                .proof(NonZeroU64::new(height).unwrap())
                .await
                .unwrap();
            proofs.insert(height, proof.decode_checked().unwrap());
        }
        ledger.test_lease.lock().unwrap().take();
        ledger.custody = ledger.custody.reopen_for_test();
        ledger.source = Arc::new(FixtureSource {
            proofs,
            location: Some(Location::Absent),
        });
        ledger.begin_test_observation(instruction, None).unwrap();
        ledger.reads.store(1, Ordering::Relaxed);
        if inspected == 0 {
            assert!(
                matches!(
                    ledger.committed_outcome(&identity).await,
                    CommittedOutcome::ReadFailed { .. }
                ),
                "one read cannot authenticate H2 or permit redispatch"
            );
            ledger.begin_test_observation(instruction, None).unwrap();
            ledger.reads.store(1, Ordering::Relaxed);
        }
        let outcome = ledger.committed_outcome(&identity).await;
        assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
        if rejected {
            assert!(matches!(outcome, CommittedOutcome::Rejected { .. }));
        } else {
            assert_eq!(
                outcome,
                CommittedOutcome::Applied {
                    block_height: Some(2)
                }
            );
        }
        assert_eq!(ledger.committed_outcome(&identity).await, outcome);
    }
}

#[tokio::test]
async fn stale_or_unavailable_locator_still_recovers_exact_final_tip() {
    for location in [
        Some(Location::Observed(Some(2))),
        Some(Location::Observed(None)),
        None,
    ] {
        let (mut ledger, identity, _) = carrier_fixture(false, 3, location);
        // A complete walk to H2 has no saved target ahead and no matching input.
        // The final H3 must still be discoverable after a restart, with one read.
        ledger.select_carrier_identity(&identity).await.unwrap();
        let prefix = ledger.carrier_block(&identity, 2).await.unwrap();
        assert!(
            RelayLedger::carrier_index(prefix.block(), &identity)
                .unwrap()
                .is_none()
        );
        drop(prefix);
        let instruction = ledger.instruction.lock().unwrap().unwrap();
        ledger.test_lease.lock().unwrap().take();
        ledger.custody = ledger.custody.reopen_for_test();
        ledger.begin_test_observation(instruction, None).unwrap();
        ledger.reads.store(1, Ordering::Relaxed);
        let outcome = ledger.committed_outcome(&identity).await;
        assert_eq!(
            outcome,
            CommittedOutcome::Applied {
                block_height: Some(3)
            },
            "an unusable locator must not strand the original certified carrier"
        );
        assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
        assert_eq!(ledger.committed_outcome(&identity).await, outcome);
    }
}

#[tokio::test]
async fn tip_search_without_canonical_absence_cannot_authorize_retransmission() {
    for location in [Some(Location::Observed(None)), None] {
        let (ledger, _, _) = carrier_fixture(false, 2, location);
        let hash = *Hash::new(b"unsubmitted AMX carrier").as_ref();
        let identity = TransactionIdentityV1 {
            signed_transaction_hash: hash,
            entrypoint_hash: hash,
        };
        ledger.reads.store(2, Ordering::Relaxed);
        for _ in 0..2 {
            let outcome = ledger.committed_outcome(&identity).await;
            if location.is_some() {
                assert_eq!(outcome, CommittedOutcome::ObservedNotFinal);
            } else {
                assert!(matches!(outcome, CommittedOutcome::ReadFailed { .. }));
            }
            assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
            assert!(ledger.authorize_new_identity().await.is_err());
        }
    }
}

#[tokio::test]
async fn inflated_missing_carrier_hint_cannot_require_an_idle_successor() {
    let (mut ledger, _, _) = fixture(false);
    let hash = *Hash::new(b"unsubmitted AMX carrier").as_ref();
    let identity = TransactionIdentityV1 {
        signed_transaction_hash: hash,
        entrypoint_hash: hash,
    };
    ledger.select_carrier_identity(&identity).await.unwrap();
    ledger.reads.store(1, Ordering::Relaxed);
    assert!(ledger.carrier_block(&identity, u64::MAX).await.is_err());
    let h2 = ledger
        .source
        .proof(NonZeroU64::new(2).unwrap())
        .await
        .unwrap();
    ledger.source = Arc::new(FixtureSource {
        proofs: [(2, h2.decode_checked().unwrap())].into(),
        location: Some(Location::Absent),
    });
    ledger.reads.store(1, Ordering::Relaxed);
    assert_eq!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::ExactAbsence
    );
    assert_eq!(ledger.reads.load(Ordering::Relaxed), 0);
    assert_eq!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::ExactAbsence
    );
    assert!(ledger.authorize_new_identity().await.is_err());
}

#[tokio::test]
async fn relay_membership_does_not_turn_rejected_execution_into_delivery() {
    let (ledger, identity, _) = fixture(true);
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::Rejected { .. }
    ));
    let mut wrong = identity;
    wrong.entrypoint_hash[0] ^= 1;
    assert!(matches!(
        ledger.committed_outcome(&wrong).await,
        CommittedOutcome::ReadFailed { .. }
    ));
}

#[tokio::test]
async fn relay_refusal_preserves_verifier_progress_and_never_closes_identity() {
    let (ledger, identity, _) = fixture(false);
    ledger.reads.store(0, Ordering::Relaxed);
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::ReadFailed { .. }
    ));
    let digest = ledger.instruction.lock().unwrap().unwrap();
    ledger.begin_test_observation(digest, None).unwrap();
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::Applied { .. }
    ));
}

#[tokio::test]
async fn relay_rejects_substituted_history_and_locator_without_proof() {
    let (mut ledger, identity, _) = fixture(false);
    ledger.original = NativeFinalityFixture::start("different-amx-network").verifier();
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::ReadFailed { .. }
    ));
    ledger.source = Arc::new(FixtureSource {
        proofs: BTreeMap::new(),
        location: Some(Location::Observed(None)),
    });
    assert_eq!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::ObservedNotFinal
    );
}

#[tokio::test]
async fn relay_journal_identity_cannot_substitute_an_unrelated_successful_carrier() {
    let (ledger, identity, _) = fixture(false);
    ledger
        .begin_test_observation(Hash::new(b"different authenticated source intent"), None)
        .unwrap();
    assert!(matches!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::ReadFailed { .. }
    ));
}

#[tokio::test]
async fn cold_journal_reset_cannot_resign_a_retained_unknown_or_applied_identity() {
    struct CountingSigner {
        signed: SignedTransaction,
        identity: TransactionIdentityV1,
        signs: AtomicUsize,
    }
    impl WorkflowAccount for CountingSigner {
        fn binding(&self) -> WorkflowBindingV1 {
            WorkflowBindingV1 {
                network: "native-amx-fixture".into(),
                authority: "original-signer".into(),
            }
        }
        fn sign<'a>(
            &'a self,
            _: &'a [u8],
        ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
            Box::pin(async move {
                self.signs.fetch_add(1, Ordering::Relaxed);
                Ok(SignedStepTransaction {
                    signed_transaction: self.signed.encode_wire_v1().unwrap(),
                    identity: self.identity,
                })
            })
        }
        fn identify(&self, _: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
            Ok(self.identity)
        }
    }
    for state in ["unknown", "applied", "rejected"] {
        let rejected = state == "rejected";
        let (original, identity, _) = fixture(rejected);
        let mut verifier = original.original.clone();
        let genesis = original
            .source
            .proof(NonZeroU64::new(1).unwrap())
            .await
            .unwrap()
            .decode_checked()
            .unwrap();
        verifier.verify(&genesis).unwrap();
        let proof = original
            .source
            .proof(NonZeroU64::new(2).unwrap())
            .await
            .unwrap()
            .decode_checked()
            .unwrap();
        let block = verifier.verify(&proof).unwrap();
        let signed = block
            .block()
            .external_transactions()
            .next()
            .unwrap()
            .clone();
        assert!(matches!(
            original.select_carrier_identity(&identity).await.unwrap(),
            CarrierSelection::Pending {
                inspected: 0,
                target: 0
            }
        ));
        if state != "unknown" {
            let outcome = original.committed_outcome(&identity).await;
            assert!(matches!(
                outcome,
                CommittedOutcome::Applied { .. } | CommittedOutcome::Rejected { .. }
            ));
        }
        original.test_lease.lock().unwrap().take();
        let (mut reopened, _, _) = fixture(rejected);
        reopened.test_lease.lock().unwrap().take();
        reopened.custody = original.custody.reopen_for_test();
        let reopened = Arc::new(reopened.with_test_observation());
        let counting_signer = Arc::new(CountingSigner {
            signed,
            identity,
            signs: AtomicUsize::new(0),
        });
        let account = RelayAccount {
            account: counting_signer.clone(),
            ledger: reopened,
        };
        // A decoded journal reset asks the actual account wrapper to sign the original
        // unsigned payload again. Native custody, not that label, decides whether it may.
        let payload = norito::encode_canonical(counting_signer.signed.payload()).unwrap();
        let result = account.sign(&payload).await;
        if rejected {
            result.unwrap();
            assert_eq!(counting_signer.signs.load(Ordering::Relaxed), 1);
        } else {
            assert!(
                result.is_err(),
                "original unresolved or applied custody must refuse a fresh signature after journal reset"
            );
            assert_eq!(
                result.unwrap_err().code,
                WorkflowErrorCode::EvidenceUnavailable
            );
            assert_eq!(counting_signer.signs.load(Ordering::Relaxed), 0);
        }
    }
}

#[test]
fn signed_custody_failures_keep_their_original_operational_categories() {
    use super::super::pending_custody::CustodyError;
    assert_eq!(
        carrier_payload_error(norito::Error::AllocationFailed { bytes: 1 }.into()).code,
        WorkflowErrorCode::LocalResourceUnavailable
    );
    assert_eq!(
        carrier_payload_error(norito::Error::NonCanonicalEncoding.into()).code,
        WorkflowErrorCode::BindingMismatch
    );
    for (error, expected) in [
        (CustodyError::Binding, WorkflowErrorCode::BindingMismatch),
        (
            CustodyError::Capacity,
            WorkflowErrorCode::LocalResourceUnavailable,
        ),
        (CustodyError::Busy, WorkflowErrorCode::JournalConflict),
        (CustodyError::Conflict, WorkflowErrorCode::JournalConflict),
        (
            CustodyError::Codec(norito::Error::AllocationFailed { bytes: 1 }),
            WorkflowErrorCode::EvidenceUnavailable,
        ),
        (
            CustodyError::Codec(norito::Error::TotalAllocationExceeded {
                attempted: 2,
                limit: 1,
            }),
            WorkflowErrorCode::EvidenceUnavailable,
        ),
        (
            CustodyError::Codec(norito::Error::InvalidMagic),
            WorkflowErrorCode::NonCanonicalEncoding,
        ),
        (
            CustodyError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            WorkflowErrorCode::LocalResourceUnavailable,
        ),
    ] {
        assert_eq!(approval_evidence_failure(error.into()).code, expected);
    }
    for error in [
        iroha::client::NativeWorkerError::RuntimeUnavailable,
        iroha::client::NativeWorkerError::Panicked,
        iroha::client::NativeWorkerError::CompletionUnavailable,
        iroha::client::NativeWorkerError::ThreadCreation(std::io::Error::from(
            std::io::ErrorKind::PermissionDenied,
        )),
    ] {
        assert_eq!(
            approval_evidence_failure(error.into()).code,
            WorkflowErrorCode::LocalResourceUnavailable
        );
    }
}

#[tokio::test]
async fn occupied_original_native_worker_refuses_before_dispatch() {
    let (ledger, identity, _) = fixture(false);
    let proof = ledger
        .source
        .proof(NonZeroU64::new(2).unwrap())
        .await
        .unwrap()
        .decode_checked()
        .unwrap();
    let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire).unwrap();
    let wire = block
        .external_transactions()
        .next()
        .unwrap()
        .encode_wire_v1()
        .unwrap();
    let (_permit, _original) = ledger.custody.native_custody().unwrap();
    assert!(matches!(
        ledger.dispatch(&wire, &identity).await,
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::LocalResourceUnavailable,
            ..
        }
    ));
}

#[tokio::test]
async fn relay_durable_restart_retransmits_identical_bytes_and_never_resigns_unknown() {
    use iroha::workflow::{
        BuiltStepPayload, DriverIdentityV1, FileWorkflowStorage, SignedStepTransaction,
        StepContext, StepDescriptorV1, StepFailure, WorkflowAccount, WorkflowBindingV1,
        WorkflowClock, WorkflowDriver, WorkflowEngine, WorkflowErrorCode, WorkflowKindV1,
        WorkflowPlanV1, WorkflowRunOptions, WorkflowStorage,
    };
    use std::{
        sync::atomic::{AtomicBool, AtomicU64},
        time::Duration,
    };

    struct GatedSource {
        original: Arc<dyn Source>,
        visible: Arc<AtomicBool>,
    }
    impl Source for GatedSource {
        fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>> {
            // H2 contains the carrier. It cannot be visible before the second send.
            if self.visible.load(Ordering::Relaxed) {
                self.original.applied_height()
            } else {
                Box::pin(async { Ok(1) })
            }
        }
        fn locate(&self, hash: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>> {
            Box::pin(async move {
                if self.visible.load(Ordering::Relaxed) {
                    self.original.locate(hash).await
                } else {
                    Ok(Location::Absent)
                }
            })
        }
        fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>> {
            self.original.proof(height)
        }
    }
    struct ExactAccount {
        signed: Vec<u8>,
        unsigned: Vec<u8>,
        identity: TransactionIdentityV1,
        signs: AtomicUsize,
        sent: Mutex<Vec<Vec<u8>>>,
        visible: Arc<AtomicBool>,
    }
    impl WorkflowAccount for ExactAccount {
        fn binding(&self) -> WorkflowBindingV1 {
            WorkflowBindingV1 {
                network: "fixture_network".into(),
                authority: "fixture_authority".into(),
            }
        }
        fn sign<'a>(
            &'a self,
            payload: &'a [u8],
        ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
            Box::pin(async move {
                assert_eq!(payload, self.unsigned);
                self.signs.fetch_add(1, Ordering::Relaxed);
                Ok(SignedStepTransaction {
                    signed_transaction: self.signed.clone(),
                    identity: self.identity,
                })
            })
        }
        fn identify(&self, bytes: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
            if bytes != self.signed {
                return Err(StepFailure::new(
                    WorkflowErrorCode::BindingMismatch,
                    "substituted fixture transaction",
                ));
            }
            Ok(self.identity)
        }
    }
    impl WorkflowLedger for ExactAccount {
        fn dispatch<'a>(
            &'a self,
            bytes: &'a [u8],
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, DispatchOutcome> {
            Box::pin(async move {
                let mut sent = self.sent.lock().unwrap();
                sent.push(bytes.to_vec());
                if sent.len() == 2 {
                    self.visible.store(true, Ordering::Relaxed);
                }
                DispatchOutcome::Ambiguous {
                    detail: "fixture response lost after sending".into(),
                }
            })
        }
        fn committed_outcome<'a>(
            &'a self,
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, CommittedOutcome> {
            panic!("must use authenticated ledger")
        }
    }
    struct Driver(Vec<u8>);
    impl WorkflowDriver for Driver {
        fn identity(&self) -> DriverIdentityV1 {
            super::super::driver_identity()
        }
        fn build_transaction<'a>(
            &'a self,
            context: StepContext<'a>,
        ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
            Box::pin(async move {
                Ok(BuiltStepPayload {
                    intent_digest: context.descriptor.intent_digest,
                    unsigned_payload: self.0.clone(),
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
    let (mut ledger, identity, root) = fixture(false);
    let proof = ledger
        .source
        .proof(NonZeroU64::new(2).unwrap())
        .await
        .unwrap()
        .decode_checked()
        .unwrap();
    let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire).unwrap();
    let transaction = block.external_transactions().next().unwrap();
    let visible = Arc::new(AtomicBool::new(false));
    let account = Arc::new(ExactAccount {
        signed: transaction.encode_wire_v1().unwrap(),
        unsigned: norito::encode_canonical(transaction.payload()).unwrap(),
        identity,
        signs: AtomicUsize::new(0),
        sent: Mutex::new(Vec::new()),
        visible: visible.clone(),
    });
    ledger.source = Arc::new(GatedSource {
        original: ledger.source,
        visible,
    });
    ledger.dispatch = account.clone();
    let ledger = Arc::new(ledger);
    let plan = WorkflowPlanV1 {
        kind: WorkflowKindV1::AmxRelay,
        instance: "fixture_source_record".into(),
        driver: super::super::driver_identity(),
        request_context_digest: [7; 32],
        steps: vec![StepDescriptorV1::transaction("relay", [7; 32])],
    };
    let directory = tempfile::tempdir().unwrap();
    let storage: Arc<dyn WorkflowStorage> =
        Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("relay")).unwrap());
    let driver = Driver(account.unsigned.clone());
    let options = WorkflowRunOptions {
        observation_timeout: Duration::from_millis(2),
        poll_interval: Duration::from_millis(1),
        retransmit_identical_bytes: true,
        retry_rejected_step: false,
    };
    {
        let engine = WorkflowEngine::new(
            storage.clone(),
            account.clone(),
            ledger.clone(),
            Arc::new(Clock::default()),
        );
        let handle = engine.workflow(plan.clone()).unwrap();
        assert!(
            handle
                .run(
                    &driver,
                    &WorkflowRunOptions {
                        retransmit_identical_bytes: false,
                        ..options
                    }
                )
                .await
                .is_err()
        );
    }
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.sent.lock().unwrap().len(), 1);
    // Fresh verifier and reopened file store reproduce an actual process boundary.
    ledger.test_lease.lock().unwrap().take();
    let restarted = Arc::new(
        RelayLedger {
            source: ledger.source.clone(),
            dispatch: account.clone(),
            custody: ledger.custody.reopen_for_test(),
            original: root.into_genesis_verifier(),
            network: ledger.network,
            authority: ledger.authority.clone(),
            fee_payment: ledger.fee_payment.clone(),
            instruction: Mutex::new(*ledger.instruction.lock().unwrap()).into(),
            approval: Mutex::new(None).into(),
            source_plan: Mutex::new(None).into(),
            handoff: Mutex::new(None).into(),
            test_lease: Mutex::new(None).into(),
            max_reads: 4,
            reads: AtomicUsize::new(4).into(),
        }
        .with_test_observation(),
    );
    drop(storage);
    let reopened =
        Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("relay")).unwrap());
    let engine = WorkflowEngine::new(
        reopened,
        account.clone(),
        restarted,
        Arc::new(Clock::default()),
    );
    engine
        .workflow(plan)
        .unwrap()
        .run(&driver, &options)
        .await
        .unwrap();
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    let sent = account.sent.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
}

#[tokio::test]
async fn relay_canonical_resumed_payload_cannot_cross_signing_or_dispatch_boundary() {
    use iroha::workflow::{
        DriverIdentityV1, FileWorkflowStorage, StepDescriptorV1, SystemWorkflowClock,
        TransactionInputV1, WorkflowDriver, WorkflowEngine, WorkflowJournalV1, WorkflowKindV1,
        WorkflowPlanV1, WorkflowRunOptions, WorkflowStorage,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        isi::Log,
        level::Level,
        transaction::{TransactionBuilder, TransactionDomain},
    };
    use iroha_primitives::json::Json;

    struct OriginalDriver;
    impl WorkflowDriver for OriginalDriver {
        fn identity(&self) -> DriverIdentityV1 {
            super::super::driver_identity()
        }
    }
    struct Counter {
        transaction: SignedTransaction,
        signs: AtomicUsize,
        sends: AtomicUsize,
    }
    impl WorkflowAccount for Counter {
        fn binding(&self) -> WorkflowBindingV1 {
            WorkflowBindingV1 {
                network: "fixture".into(),
                authority: "fixture".into(),
            }
        }
        fn sign<'a>(
            &'a self,
            _: &'a [u8],
        ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
            Box::pin(async {
                self.signs.fetch_add(1, Ordering::Relaxed);
                Ok(SignedStepTransaction {
                    signed_transaction: self.transaction.encode_wire_v1().unwrap(),
                    identity: self.identify(&self.transaction.encode_wire_v1().unwrap())?,
                })
            })
        }
        fn identify(&self, bytes: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
            let tx = SignedTransaction::decode_all_versioned(bytes).unwrap();
            Ok(TransactionIdentityV1 {
                signed_transaction_hash: *Hash::from(tx.hash()).as_ref(),
                entrypoint_hash: *Hash::from(tx.hash_as_entrypoint()).as_ref(),
            })
        }
    }
    impl WorkflowLedger for Counter {
        fn dispatch<'a>(
            &'a self,
            _: &'a [u8],
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, DispatchOutcome> {
            Box::pin(async {
                self.sends.fetch_add(1, Ordering::Relaxed);
                DispatchOutcome::Accepted
            })
        }
        fn committed_outcome<'a>(
            &'a self,
            _: &'a TransactionIdentityV1,
        ) -> WorkflowFuture<'a, CommittedOutcome> {
            panic!("source-bound gate cannot delegate finality")
        }
    }
    let (mut ledger, identity, _) = fixture(false);
    let proof = ledger
        .source
        .proof(NonZeroU64::new(2).unwrap())
        .await
        .unwrap()
        .decode_checked()
        .unwrap();
    let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire).unwrap();
    let transaction = block.external_transactions().next().unwrap().clone();
    let counter = Arc::new(Counter {
        transaction: transaction.clone(),
        signs: AtomicUsize::new(0),
        sends: AtomicUsize::new(0),
    });
    ledger.dispatch = counter.clone();
    let ledger = Arc::new(ledger);
    let signer = Arc::new(RelayAccount {
        account: counter.clone(),
        ledger: ledger.clone(),
    });
    for mutation in ["instruction", "fee", "metadata", "network", "authority"] {
        let mut payload = transaction.payload().clone();
        match mutation {
            "instruction" => {
                payload.instructions = Executable::Instructions(
                    vec![InstructionBox::from(Log::new(
                        Level::INFO,
                        "substituted".into(),
                    ))]
                    .into(),
                )
            }
            "fee" => {
                payload.fee_payment = FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(100))
            }
            "metadata" => {
                payload
                    .metadata
                    .insert("substituted".parse().unwrap(), Json::new(true));
            }
            "network" => {
                payload.domain = TransactionDomain::Network(NetworkId::from_genesis_hash(
                    HashOf::from_untyped_unchecked(Hash::new(b"another network")),
                ))
            }
            "authority" => {
                payload.authority = AccountId::new(
                    KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
                        .public_key()
                        .clone(),
                )
            }
            _ => unreachable!(),
        }
        let bytes = norito::encode_canonical(&payload).unwrap();
        assert_eq!(
            signer.sign(&bytes).await.unwrap_err().code,
            WorkflowErrorCode::BindingMismatch,
            "{mutation}"
        );
        // Recompute every canonical record digest: file integrity is not request
        // authorization. Resume the ReadyToSign state through the real engine.
        let directory = tempfile::tempdir().unwrap();
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(directory.path().join("relay")).unwrap());
        let plan = WorkflowPlanV1 {
            kind: WorkflowKindV1::AmxRelay,
            instance: "source_bound_resume".into(),
            driver: super::super::driver_identity(),
            request_context_digest: [19; 32],
            steps: vec![StepDescriptorV1::transaction("relay", [19; 32])],
        };
        let engine = WorkflowEngine::new(
            storage.clone(),
            signer.clone(),
            ledger.clone(),
            Arc::new(SystemWorkflowClock::new()),
        );
        let handle = engine.workflow(plan.clone()).unwrap();
        let mut journal = WorkflowJournalV1::new(&plan, &signer.binding(), 0).unwrap();
        journal.sequence = 1;
        for input in [
            TransactionInputV1::OpenAttempt,
            TransactionInputV1::BuildStarted,
            TransactionInputV1::PayloadBuilt { payload: bytes },
        ] {
            journal.apply_transaction(0, input).unwrap();
        }
        let record = journal.encode_record().unwrap();
        assert_eq!(WorkflowJournalV1::decode_record(&record).unwrap(), journal);
        storage
            .compare_and_store(&handle.id(), None, &record)
            .unwrap();
        assert_eq!(
            handle
                .run(&OriginalDriver, &WorkflowRunOptions::default())
                .await
                .unwrap_err()
                .code,
            WorkflowErrorCode::BindingMismatch,
            "{mutation}"
        );
        let signing_seed = if mutation == "authority" { 42 } else { 41 };
        let substituted = TransactionBuilder::from_payload(payload)
            .unwrap()
            .sign(KeyPair::from_seed(vec![signing_seed; 32], Algorithm::Ed25519).private_key());
        let submission_wire = substituted.encode_wire_v1().unwrap();
        let substituted_identity = counter.identify(&submission_wire).unwrap();
        assert!(
            matches!(
                ledger
                    .dispatch(&submission_wire, &substituted_identity)
                    .await,
                DispatchOutcome::NotAdmitted {
                    code: WorkflowErrorCode::BindingMismatch,
                    ..
                }
            ),
            "{mutation}"
        );
        assert_eq!(counter.signs.load(Ordering::Relaxed), 0, "{mutation}");
        assert_eq!(counter.sends.load(Ordering::Relaxed), 0, "{mutation}");
    }
    let submission_wire = transaction.encode_wire_v1().unwrap();
    let mut wrong_identity = identity;
    wrong_identity.entrypoint_hash[0] ^= 1;
    assert!(matches!(
        ledger.dispatch(&submission_wire, &wrong_identity).await,
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::BindingMismatch,
            ..
        }
    ));
    assert_eq!(counter.sends.load(Ordering::Relaxed), 0);
    signer
        .sign(&norito::encode_canonical(transaction.payload()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        ledger.dispatch(&submission_wire, &identity).await,
        DispatchOutcome::Accepted
    );
    assert_eq!(counter.signs.load(Ordering::Relaxed), 1);
    assert_eq!(counter.sends.load(Ordering::Relaxed), 1);
    *ledger.instruction.lock().unwrap() = None;
    assert_eq!(
        signer
            .sign(&norito::encode_canonical(transaction.payload()).unwrap())
            .await
            .unwrap_err()
            .code,
        WorkflowErrorCode::BindingMismatch
    );
    assert!(matches!(
        ledger.dispatch(&submission_wire, &identity).await,
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::BindingMismatch,
            ..
        }
    ));
    assert_eq!(counter.signs.load(Ordering::Relaxed), 1);
    assert_eq!(counter.sends.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn relay_changed_fee_policy_preserves_authenticated_delivery_but_cannot_dispatch_old_bytes() {
    let (mut ledger, identity, _) = fixture(false);
    let proof = ledger
        .source
        .proof(NonZeroU64::new(2).unwrap())
        .await
        .unwrap()
        .decode_checked()
        .unwrap();
    let block = iroha_data_model::block::decode_framed_signed_block(&proof.block_wire).unwrap();
    let transaction = block.external_transactions().next().unwrap();
    ledger.fee_payment = FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(100));
    assert_ne!(transaction.fee_payment_intent(), &ledger.fee_payment);
    assert!(
        ledger
            .check_authorized_payload(transaction.payload())
            .is_err()
    );
    assert!(matches!(
        ledger
            .dispatch(&transaction.encode_wire_v1().unwrap(), &identity)
            .await,
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::BindingMismatch,
            ..
        }
    ));
    assert_eq!(
        ledger.committed_outcome(&identity).await,
        CommittedOutcome::Applied {
            block_height: Some(2)
        }
    );
}

#[test]
fn a_revealed_signed_identity_stops_the_negative_walk_even_with_another_outer_hash() {
    use iroha_data_model::transaction::signed::{
        SealedTransactionReveal, compute_sealed_transaction_commitment,
    };
    let fixture = NativeFinalityFixture::new();
    let mut block = fixture.block_with_submitted_work(fixture.next_header());
    let transaction = block.external_transactions().next().unwrap().clone();
    let identity = TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(transaction.hash()).as_ref(),
        entrypoint_hash: *Hash::from(transaction.hash_as_entrypoint()).as_ref(),
    };
    let salt = [37; 32];
    let commitment =
        compute_sealed_transaction_commitment(&fixture.network_id(), &transaction, salt, 100);
    let reveal = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
        commitment,
        transaction,
        salt,
    ));
    assert_ne!(
        Hash::from(reveal.hash()).as_ref(),
        &identity.entrypoint_hash
    );
    block.set_external_entrypoints(vec![reveal]);
    assert_eq!(
        RelayLedger::carrier_index(&block, &identity).unwrap(),
        Some(0)
    );
    let mut foreign = identity;
    foreign.signed_transaction_hash[0] ^= 1;
    foreign.entrypoint_hash[0] ^= 1;
    assert_eq!(RelayLedger::carrier_index(&block, &foreign).unwrap(), None);
}
