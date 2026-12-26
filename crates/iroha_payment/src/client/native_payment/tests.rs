//! Durable SDK operation controls using genuine QCs over synthetic execution outputs.
//! World execution and live network qualification belong to the cross-component suite.

use super::observation::{CarrierLocation, PaymentLocator, PaymentProof};
use super::*;
use crate::workflow::file_test::FILE_TESTS;
use crate::workflow::{
    CommittedOutcome, DispatchOutcome, FileWorkflowStorage, SignedStepTransaction,
    TransactionIdentityV1, WorkflowBindingV1, WorkflowLedger, WorkflowRunnerLease,
    WorkflowStatusV1, WorkflowStorageError, WorkflowStorageErrorKind,
};
use iroha_data_model::{
    sumeragi_finality::{SumeragiFinalityProof, test_fixtures::NativeFinalityFixture},
    transaction::TransactionBuilder,
};
use iroha_model_base::metadata::Metadata;
use iroha_version::codec::DecodeVersioned;
use std::{
    collections::BTreeMap,
    num::NonZeroU64,
    sync::atomic::{AtomicBool, AtomicU8},
    time::Duration,
};

#[test]
fn expired_payment_proof_cannot_publish_a_retained_or_budgeted_checkpoint() {
    let native = NativeFinalityFixture::start("payment-proof-deadline");
    let tip = native.genesis_proof();
    let fresh =
        SumeragiFinalityVerifier::new(native.genesis(), native.chain_id(), tip.committee.clone())
            .unwrap();
    let check_expiry = |cursor| {
        let proof = tip.clone();
        let checks = std::cell::Cell::new(0);
        let response = PaymentProof::new(
            NonZeroU64::MIN,
            move || Ok(proof),
            move || {
                // The read and structural check succeed. The deadline then expires
                // during verification, before the checkpoint can leave the worker.
                checks.set(checks.get() + 1);
                eyre::ensure!(checks.get() < 3, "payment proof deadline expired");
                Ok(())
            },
        );
        assert!(matches!(
            response.advance(1, cursor),
            Err(NativePaymentObservationError::Transport(error))
                if error.to_string() == "payment proof deadline expired"
        ));
    };
    let retained = native.verifier();
    assert_eq!(retained.authenticated_height(), Some(1));
    check_expiry(retained);
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    norito::with_decode_limits_scope(limits, || check_expiry(fresh));
}

struct Source {
    finality_root: Arc<tempfile::TempDir>,
    proofs: BTreeMap<u64, SumeragiFinalityProof>,
    locator: PaymentLocator,
    visible: AtomicBool,
    carrier_height: Option<u64>,
    exact_absence: AtomicBool,
    fail_read: AtomicBool,
    fail_next_proof: AtomicBool,
    fail_lookup_after_dispatch: AtomicBool,
    proof_reads: AtomicUsize,
    submitted: AtomicBool,
    /// Settlement reads still to refuse with the node's parallel-query capacity envelope.
    capacity_refusals: AtomicUsize,
}
fn query_capacity_refusal() -> NativePaymentObservationError {
    NativePaymentObservationError::Query(crate::query::QueryError::Http {
        status: http::StatusCode::TOO_MANY_REQUESTS,
        code: "query_validation_failed".into(),
        message: iroha_data_model::query::error::QueryExecutionFail::CapacityLimit.to_string(),
    })
}
impl PaymentSource for Source {
    fn settlement<'a>(
        &'a self,
        _: &'a iroha_data_model::isi::SettlementId,
    ) -> WorkflowFuture<'a, Result<Option<PaymentLocator>, NativePaymentObservationError>> {
        Box::pin(async {
            if self.submitted.load(Ordering::Relaxed)
                && self.fail_lookup_after_dispatch.load(Ordering::Relaxed)
            {
                return Err(NativePaymentObservationError::Encoding(
                    norito::Error::AllocationFailed { bytes: 29 },
                ));
            }
            if self
                .capacity_refusals
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            {
                return Err(query_capacity_refusal());
            }
            Ok(self.visible.load(Ordering::Relaxed).then_some(self.locator))
        })
    }
    fn carrier(
        &self,
        _: HashOf<SignedTransaction>,
    ) -> WorkflowFuture<'_, Result<CarrierLocation, NativePaymentObservationError>> {
        Box::pin(async {
            Ok(if self.exact_absence.load(Ordering::Relaxed) {
                CarrierLocation::Absent
            } else {
                CarrierLocation::Observed(self.carrier_height)
            })
        })
    }
    fn proof(
        &self,
        height: NonZeroU64,
    ) -> WorkflowFuture<'_, Result<PaymentProof, NativePaymentObservationError>> {
        Box::pin(async move {
            self.proof_reads.fetch_add(1, Ordering::Relaxed);
            if self.fail_read.load(Ordering::Relaxed)
                || self.fail_next_proof.swap(false, Ordering::Relaxed)
            {
                return Err(NativePaymentObservationError::Encoding(
                    norito::Error::AllocationFailed { bytes: 17 },
                ));
            }
            self.proofs
                .get(&height.get())
                .cloned()
                .map(|proof| PaymentProof::new(height, move || Ok(proof), || Ok(())))
                .ok_or(NativePaymentObservationError::CandidateMismatch)
        })
    }
}
struct Account {
    transaction: SignedTransaction,
    signs: AtomicUsize,
    preflights: AtomicUsize,
    dispatches: AtomicUsize,
    lose_next_ack: AtomicBool,
    source: Arc<Source>,
}
fn identity(transaction: &SignedTransaction) -> TransactionIdentityV1 {
    TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(transaction.hash()).as_ref(),
        entrypoint_hash: *Hash::from(transaction.hash_as_entrypoint()).as_ref(),
    }
}
impl WorkflowAccount for Account {
    fn binding(&self) -> WorkflowBindingV1 {
        WorkflowBindingV1 {
            network: self.transaction.network_id().unwrap().to_string(),
            authority: "fixture_payer".into(),
        }
    }
    fn sign<'a>(
        &'a self,
        payload: &'a [u8],
    ) -> WorkflowFuture<'a, Result<SignedStepTransaction, StepFailure>> {
        Box::pin(async move {
            assert_eq!(
                payload,
                norito::encode_canonical(self.transaction.payload()).unwrap()
            );
            self.signs.fetch_add(1, Ordering::Relaxed);
            Ok(SignedStepTransaction {
                signed_transaction: self.transaction.encode_wire_v1().unwrap(),
                identity: identity(&self.transaction),
            })
        })
    }
    fn identify(&self, bytes: &[u8]) -> Result<TransactionIdentityV1, StepFailure> {
        Ok(identity(
            &SignedTransaction::decode_all_versioned(bytes).unwrap(),
        ))
    }
}
impl WorkflowLedger for Account {
    fn prepare_dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        expected: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, Result<WorkflowFuture<'a, DispatchOutcome>, StepFailure>> {
        Box::pin(async move {
            self.preflights.fetch_add(1, Ordering::Relaxed);
            Ok(self.dispatch(bytes, expected))
        })
    }

    fn dispatch<'a>(
        &'a self,
        bytes: &'a [u8],
        expected: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        Box::pin(async move {
            assert_eq!(
                bytes,
                self.transaction.encode_wire_v1().unwrap(),
                "dispatch must retain the exact original signed carrier bytes"
            );
            assert_eq!(self.identify(bytes).unwrap(), *expected);
            self.dispatches.fetch_add(1, Ordering::Relaxed);
            self.source.submitted.store(true, Ordering::Relaxed);
            if self.lose_next_ack.swap(false, Ordering::Relaxed) {
                return DispatchOutcome::Ambiguous {
                    detail: "transport lost the dispatch acknowledgement".into(),
                };
            }
            DispatchOutcome::Accepted
        })
    }
    fn committed_outcome<'a>(
        &'a self,
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        Box::pin(async { panic!("payment must never use the status-only workflow ledger") })
    }
}
struct Driver {
    transaction: SignedTransaction,
    digest: Digest32,
}
impl WorkflowDriver for Driver {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }
    fn build_transaction<'a>(
        &'a self,
        _: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async {
            Ok(BuiltStepPayload {
                intent_digest: self.digest,
                unsigned_payload: norito::encode_canonical(self.transaction.payload()).unwrap(),
            })
        })
    }
}
fn fixture(
    rejected: bool,
) -> (
    NativeFinalityFixture,
    NativePaymentRequest,
    SignedTransaction,
    Arc<Source>,
) {
    let (native, intent, transaction) =
        super::super::verified_payment::payment_operation_fixture_for_testing(rejected);
    let request =
        NativePaymentRequest::new(intent, transaction.fee_payment_intent().clone()).unwrap();
    let source = Arc::new(Source {
        finality_root: Arc::new(tempfile::tempdir().unwrap()),
        proofs: BTreeMap::from([
            (1, native.genesis_proof().clone()),
            (2, native.latest().clone()),
        ]),
        locator: PaymentLocator {
            height: 2,
            block_hash: native
                .verifier()
                .verify_retained_decision(native.latest())
                .unwrap()
                .header()
                .hash(),
        },
        visible: AtomicBool::new(false),
        carrier_height: Some(2),
        exact_absence: AtomicBool::new(false),
        fail_read: AtomicBool::new(false),
        fail_next_proof: AtomicBool::new(false),
        fail_lookup_after_dispatch: AtomicBool::new(false),
        proof_reads: AtomicUsize::new(0),
        submitted: AtomicBool::new(false),
        capacity_refusals: AtomicUsize::new(0),
    });
    (native, request, transaction, source)
}
fn test_finality(source: &Source) -> Arc<FileNativePaymentFinality> {
    Arc::new(
        FileNativePaymentFinality::open(
            source.finality_root.path().join("pending"),
            &[81; 32],
            MAX_NATIVE_PAYMENT_FINALITY_BYTES,
        )
        .unwrap(),
    )
}
fn operation(
    request: NativePaymentRequest,
    transaction: SignedTransaction,
    source: Arc<Source>,
    native: &NativeFinalityFixture,
    storage: Arc<dyn WorkflowStorage>,
) -> (NativePaymentOperation, Arc<Account>) {
    let driver = Arc::new(Driver {
        transaction: transaction.clone(),
        digest: request.digest,
    });
    let account = Arc::new(Account {
        transaction,
        signs: AtomicUsize::new(0),
        preflights: AtomicUsize::new(0),
        dispatches: AtomicUsize::new(0),
        lose_next_ack: AtomicBool::new(false),
        source: source.clone(),
    });
    let finality = test_finality(&source);
    let handle = NativePaymentOperation::create(
        request,
        storage,
        finality,
        NativePaymentSession::new(native.verifier(), std::num::NonZeroUsize::new(64).unwrap())
            .unwrap(),
        account.clone(),
        account.clone(),
        source,
        driver,
    )
    .unwrap();
    (handle, account)
}
fn options() -> NativePaymentRunOptions {
    NativePaymentRunOptions {
        workflow: WorkflowRunOptions {
            observation_timeout: Duration::from_millis(2),
            poll_interval: Duration::from_millis(1),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn store_carrier_journal(
    storage: &dyn WorkflowStorage,
    operation: &NativePaymentOperation,
    account: &Account,
    request: &NativePaymentRequest,
    payload: Vec<u8>,
    signed: Option<&SignedTransaction>,
) {
    use crate::workflow::{TransactionInputV1, WorkflowJournalV1};

    let mut journal =
        WorkflowJournalV1::new(&request.plan().unwrap(), &account.binding(), 0).unwrap();
    journal.sequence = 1;
    for input in [
        TransactionInputV1::OpenAttempt,
        TransactionInputV1::BuildStarted,
        TransactionInputV1::PayloadBuilt { payload },
    ] {
        journal.apply_transaction(0, input).unwrap();
    }
    if let Some(transaction) = signed {
        journal
            .apply_transaction(
                0,
                TransactionInputV1::Signed {
                    signed_transaction: transaction.encode_wire_v1().unwrap(),
                    identity: identity(transaction),
                },
            )
            .unwrap();
    }
    // This is a fully canonical, digest-consistent replacement. Structural journal
    // integrity alone must not authorize its substituted monetary instructions.
    let bytes = journal.encode_record().unwrap();
    assert_eq!(WorkflowJournalV1::decode_record(&bytes).unwrap(), journal);
    storage
        .compare_and_store(&operation.id(), None, &bytes)
        .unwrap();
}

#[test]
fn native_payment_canonical_journal_substitution_never_reaches_the_signer() {
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    use iroha_data_model::{
        isi::{InstructionBox, Log},
        level::Level,
        transaction::{Executable, TransactionDomain},
    };
    use iroha_primitives::json::Json;

    let rt = tokio::runtime::Runtime::new().unwrap();
    for mutation in [
        "instruction",
        "amount",
        "fee",
        "metadata",
        "network",
        "authority",
    ] {
        let (native, request, transaction, source) = fixture(false);
        let mut payload = transaction.payload().clone();
        match mutation {
            "instruction" => {
                payload.instructions = Executable::Instructions(
                    vec![InstructionBox::from(Log::new(
                        Level::INFO,
                        "unrelated".into(),
                    ))]
                    .into(),
                );
            }
            "amount" => {
                let mut intent = request.intent.clone();
                let mut movements = intent.movements.as_slice().to_vec();
                movements[0].quantity = 250_001_u32.into();
                intent.movements = movements.try_into().unwrap();
                payload.instructions = Executable::Instructions(
                    vec![InstructionBox::from(SettlementInstructionBox::Atomic(
                        intent,
                    ))]
                    .into(),
                );
            }
            "fee" => payload.fee_payment = FeePaymentIntent::authority(Vec::new(), None),
            "metadata" => {
                payload
                    .metadata
                    .insert("unexpected".parse().unwrap(), Json::new(true));
            }
            "network" => {
                payload.domain =
                    TransactionDomain::Network(iroha_data_model::NetworkId::from_genesis_hash(
                        HashOf::from_untyped_unchecked(Hash::new(b"substituted carrier network")),
                    ));
            }
            "authority" => {
                payload.authority = request.intent.movements.as_slice()[0].recipient.clone()
            }
            _ => unreachable!(),
        }
        let bytes = norito::encode_canonical(&payload).unwrap();
        let decoded: iroha_data_model::transaction::TransactionPayload =
            norito::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded, payload);
        let root = tempfile::tempdir().unwrap();
        let storage =
            Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
        let (operation, account) = operation(
            request.clone(),
            transaction,
            source,
            &native,
            storage.clone(),
        );
        store_carrier_journal(
            storage.as_ref(),
            &operation,
            &account,
            &request,
            bytes,
            None,
        );
        assert!(
            matches!(rt.block_on(operation.submit(&options())), Err(NativePaymentError::Workflow(error))
            if error.code == WorkflowErrorCode::BindingMismatch),
            "{mutation}"
        );
        assert_eq!(account.signs.load(Ordering::Relaxed), 0, "{mutation}");
        assert_eq!(account.dispatches.load(Ordering::Relaxed), 0, "{mutation}");
    }
}

#[test]
fn native_payment_canonical_signed_substitution_never_reaches_transport() {
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::isi::InstructionBox;

    let rt = tokio::runtime::Runtime::new().unwrap();
    let (native, request, transaction, source) = fixture(false);
    let mut intent = request.intent.clone();
    let mut movements = intent.movements.as_slice().to_vec();
    movements[0].quantity = 250_001_u32.into();
    intent.movements = movements.try_into().unwrap();
    let substituted = TransactionBuilder::new(
        native.network_id(),
        request.intent.settlement_id.owner().clone(),
        request.fee_payment.clone(),
    )
    .with_instructions([InstructionBox::from(SettlementInstructionBox::Atomic(
        intent,
    ))])
    .sign(KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519).private_key());
    substituted.verify_signature().unwrap();
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(
        request.clone(),
        transaction,
        source,
        &native,
        storage.clone(),
    );
    store_carrier_journal(
        storage.as_ref(),
        &operation,
        &account,
        &request,
        norito::encode_canonical(substituted.payload()).unwrap(),
        Some(&substituted),
    );
    assert!(
        matches!(rt.block_on(operation.resume(&options())), Err(NativePaymentError::Workflow(error))
        if error.code == WorkflowErrorCode::StorageCorrupted)
    );
    assert!(matches!(
        rt.block_on(operation.ledger.dispatch(
            &substituted.encode_wire_v1().unwrap(),
            &identity(&substituted)
        )),
        DispatchOutcome::NotAdmitted {
            code: WorkflowErrorCode::BindingMismatch,
            ..
        }
    ));
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn payment_preflight_binds_the_carrier_and_dropping_the_send_never_dispatches() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let wire = transaction.encode_wire_v1().unwrap();
    let id = identity(&transaction);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(request, transaction, source, &native, storage);
    let mut foreign = id;
    foreign.signed_transaction_hash[0] ^= 1;
    assert!(matches!(
        operation.ledger.prepare_dispatch(&wire, &foreign).await,
        Err(StepFailure {
            code: WorkflowErrorCode::BindingMismatch,
            ..
        })
    ));
    assert_eq!(account.preflights.load(Ordering::Relaxed), 0);
    let send = operation.ledger.prepare_dispatch(&wire, &id).await.unwrap();
    assert_eq!(account.preflights.load(Ordering::Relaxed), 1);
    drop(send);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    let send = operation.ledger.prepare_dispatch(&wire, &id).await.unwrap();
    assert_eq!(send.await, DispatchOutcome::Accepted);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
}

#[test]
fn native_payment_request_validates_fees_before_workflow_binding() {
    use iroha_data_model::nexus::FeeSponsorProgramId;
    use iroha_primitives::numeric::Quantity;

    let (_, request, _, _) = fixture(false);
    let intent = request.intent();
    let limit = request.fee_payment().charge_limits()[0].clone();
    let mut zero = limit.clone();
    zero.max_amount = Quantity::zero();
    let sponsor = FeeSponsorProgramId::new(
        intent.settlement_id.owner().clone(),
        "sponsor".parse().unwrap(),
    );
    for invalid in [
        FeePaymentIntent::authority(vec![zero], None),
        FeePaymentIntent::authority(vec![limit.clone(), limit.clone()], None),
        FeePaymentIntent::sponsor(sponsor.clone(), 0, vec![limit.clone()], None),
    ] {
        assert!(matches!(
            NativePaymentRequest::new(intent.clone(), invalid),
            Err(NativePaymentError::InvalidRequest(_))
        ));
    }
    let authorized = FeePaymentIntent::sponsor(sponsor, 1, vec![limit], None);
    let sponsored = NativePaymentRequest::new(intent.clone(), authorized.clone()).unwrap();
    assert_eq!(sponsored.fee_payment(), &authorized);
    assert_ne!(sponsored.digest, request.digest);
}

#[test]
fn native_payment_driver_preserves_unsigned_carrier_writer_exhaustion() {
    use iroha_crypto::{Algorithm, KeyPair};
    use norito::core::{
        BoundedEncodeWorkError, EncodeWorkLimits, EncodeWorkRefusal, with_bounded_encode_work,
    };
    use std::task::{Context, Poll, Waker};

    let (_, request, _, _) = fixture(false);
    let mut client = crate::mobile::test_config();
    client.network_id = request.intent.network_id;
    client.key_pair = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
    client.account = request.intent.settlement_id.owner().clone();
    let account = client.bind().unwrap().0;
    let plan = request.plan().unwrap();
    let journal = crate::workflow::WorkflowJournalV1::new(&plan, &account.binding(), 7).unwrap();
    let driver = NativePaymentDriver { account, request };
    let build = || {
        let mut future = driver.build_transaction(StepContext {
            workflow_id: journal.id(),
            step_index: 0,
            descriptor: &plan.steps[0],
            identity_ordinal: 1,
            journal: &journal,
        });
        let Poll::Ready(result) = future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
        else {
            panic!("preparing a native payment must stay local");
        };
        result
    };
    let limits = EncodeWorkLimits {
        max_operations: 0,
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_depth: usize::MAX,
    };
    let refused = with_bounded_encode_work(limits, || {
        assert_eq!(
            build().unwrap_err().code,
            WorkflowErrorCode::LocalResourceUnavailable
        );
        Ok(())
    });
    assert!(matches!(
        refused,
        Err(BoundedEncodeWorkError::Refused(
            EncodeWorkRefusal::Operations
        ))
    ));
    let retried = build().unwrap();
    assert_eq!(retried.intent_digest, driver.request.digest);
    let payload =
        super::super::workflow_ledger::decode_unsigned(&retried.unsigned_payload).unwrap();
    driver.request.validate_payload(&payload).unwrap();
}

#[test]
fn native_payment_workflow_id_matches_operation_without_opening_storage() {
    use iroha_crypto::{Algorithm, KeyPair};

    let _files = FILE_TESTS.blocking_acquire().unwrap();
    let (native, request, _, source) = fixture(false);
    let mut client = crate::mobile::test_config();
    client.chain = native.chain_id().parse().unwrap();
    client.network_id = native.network_id();
    assert!(matches!(
        client
            .clone()
            .bind()
            .unwrap()
            .native_payment_workflow_id(&request),
        Err(NativePaymentError::InvalidRequest(_))
    ));
    client.key_pair = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
    client.account = request.intent.settlement_id.owner().clone();
    let account = client.clone().bind().unwrap();
    let id = account.native_payment_workflow_id(&request).unwrap();
    let without_fee = NativePaymentRequest::new(
        request.intent().clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .unwrap();
    assert_ne!(
        account.native_payment_workflow_id(&without_fee).unwrap(),
        id
    );
    client.network_id = crate::mobile::test_network_id();
    assert!(matches!(
        client.bind().unwrap().native_payment_workflow_id(&request),
        Err(NativePaymentError::InvalidRequest(_))
    ));
    assert_eq!(source.finality_root.path().read_dir().unwrap().count(), 0);
    let storage = Arc::new(
        FileWorkflowStorage::open_or_create(source.finality_root.path().join("journals")).unwrap(),
    );
    let operation = account
        .native_payment(
            request,
            storage.clone(),
            test_finality(&source),
            native.verifier(),
        )
        .unwrap();
    assert_eq!(operation.id(), id);
    assert!(storage.load(&id).unwrap().is_none());
}

#[test]
fn native_payment_finality_directories_follow_request_terms() {
    let (_, request, _, _) = fixture(false);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("finality");
    assert!(request.open_finality(&path, &[0; 32]).is_err());
    assert!(!path.exists());
    request.open_finality(&path, &[7; 32]).unwrap();
    request.clone().open_finality(&path, &[7; 32]).unwrap();
    assert_eq!(path.read_dir().unwrap().count(), 1);
    let mut changed = request.intent().clone();
    changed.expires_at_height = NonZeroU64::new(changed.expires_at_height.get() + 1).unwrap();
    NativePaymentRequest::new(changed, request.fee_payment().clone())
        .unwrap()
        .open_finality(&path, &[7; 32])
        .unwrap();
    assert_eq!(path.read_dir().unwrap().count(), 2);
}

#[test]
fn native_payment_request_requires_one_global_movement_from_its_namespace_owner() {
    use iroha_data_model::{
        NetworkId,
        asset::{AssetDefinitionId, AssetId},
        block::BlockHeader,
        isi::{
            AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements,
            SettlementId,
        },
    };
    use iroha_model_base::topology::DataSpaceId;
    use iroha_primitives::numeric::Quantity;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    let asset = AssetDefinitionId::from_uuid_bytes([
        1, 2, 3, 4, 5, 6, 0x47, 8, 0x89, 10, 11, 12, 13, 14, 15, 16,
    ])
    .unwrap();
    let movement = AtomicSettlementMovement {
        source: AssetId::with_scope(asset.clone(), ALICE_ID.clone(), AssetBalanceScope::Global),
        recipient: BOB_ID.clone(),
        quantity: Quantity::one(),
    };
    let intent = SettleAtomic::new(
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"native-payment-request-constructor",
        ))),
        SettlementId::new(ALICE_ID.clone(), "constructor".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![movement.clone()]).unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(100).unwrap(),
        Metadata::default(),
    );
    let fees = FeePaymentIntent::authority(Vec::new(), None);
    let accepted = NativePaymentRequest::new(intent.clone(), fees.clone()).unwrap();
    assert_eq!(accepted.intent(), &intent);
    assert_eq!(accepted.fee_payment(), &fees);

    // One visible movement can still fund an additional escrow. Core applies
    // composite fee and replay rules to that intent and opens no return limit.
    let mut composite = intent.clone();
    composite.escrows =
        AtomicSettlementEscrows::try_from(vec![iroha_data_model::isi::AtomicSettlementEscrow {
            source: movement.source.clone(),
            escrow_id: iroha_data_model::escrow::EscrowId::new(Hash::new(b"extra-debit")),
            beneficiary: BOB_ID.clone(),
            amount: Quantity::one(),
            conditions: vec![],
            expires_at_ms: 1_800_000_000_000,
            evidence_hashes: vec![],
        }])
        .unwrap();
    composite.validate().unwrap();
    assert!(matches!(
        NativePaymentRequest::new(composite, fees.clone()),
        Err(NativePaymentError::InvalidRequest(
            "native payment requires one Global movement owned by the payment namespace"
        ))
    ));

    let mut multiple = intent.clone();
    let mut movements = vec![
        movement.clone(),
        AtomicSettlementMovement {
            source: AssetId::with_scope(asset.clone(), BOB_ID.clone(), AssetBalanceScope::Global),
            recipient: ALICE_ID.clone(),
            quantity: Quantity::one(),
        },
    ];
    movements.sort_by(|a, b| (&a.source, &a.recipient).cmp(&(&b.source, &b.recipient)));
    multiple.movements = AtomicSettlementMovements::try_from(movements).unwrap();
    multiple.validate().unwrap();
    assert!(matches!(
        NativePaymentRequest::new(multiple, fees.clone()),
        Err(NativePaymentError::InvalidRequest(
            "native payment requires one Global movement owned by the payment namespace"
        ))
    ));

    let mut scoped = intent.clone();
    let mut movement = movement;
    movement.source = AssetId::with_scope(
        asset,
        ALICE_ID.clone(),
        AssetBalanceScope::Dataspace(DataSpaceId::new(1)),
    );
    scoped.movements = AtomicSettlementMovements::try_from(vec![movement]).unwrap();
    scoped.validate().unwrap();
    assert!(matches!(
        NativePaymentRequest::new(scoped, fees.clone()),
        Err(NativePaymentError::InvalidRequest(
            "native payment requires one Global movement owned by the payment namespace"
        ))
    ));

    let mut foreign_owner = intent;
    foreign_owner.settlement_id = SettlementId::new(BOB_ID.clone(), "constructor".parse().unwrap());
    assert!(matches!(
        NativePaymentRequest::new(foreign_owner, fees),
        Err(NativePaymentError::InvalidRequest(
            "settlement id owner must participate as an authorized debit owner"
        ))
    ));
}

#[tokio::test]
async fn native_payment_final_tip_receipt_survives_restart_without_dispatch() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    let result = operation.submit(&options()).await.unwrap();
    assert_eq!(result.receipt.transaction_hash(), transaction.hash());
    assert_eq!(result.carrier.status, WorkflowStatusV1::Completed);
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    assert_eq!(
        source.proofs.keys().copied().collect::<Vec<_>>(),
        [1, 2],
        "no later block exists"
    );
    let before = source.proof_reads.load(Ordering::Relaxed);
    drop(operation);
    let (resumed, account) =
        operation_for_restart(request, transaction, source.clone(), &native, storage);
    let recovered = resumed.recover(&options()).await.unwrap();
    assert!(recovered.receipt.is_some());
    assert_eq!(
        source.proof_reads.load(Ordering::Relaxed),
        before,
        "the original authenticated checkpoint is natively reverified without another network read"
    );
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}
#[test]
fn only_the_exact_parallel_query_refusal_is_retryable() {
    assert!(is_query_capacity_refusal(&query_capacity_refusal()));
    let http = |status, code: &str, message: String| {
        NativePaymentObservationError::Query(crate::query::QueryError::Http {
            status,
            code: code.into(),
            message,
        })
    };
    let capacity = iroha_data_model::query::error::QueryExecutionFail::CapacityLimit.to_string();
    for refusal in [
        http(
            http::StatusCode::BAD_REQUEST,
            "query_validation_failed",
            capacity.clone(),
        ),
        http(
            http::StatusCode::TOO_MANY_REQUESTS,
            "query_capacity_exceeded",
            capacity,
        ),
        http(
            http::StatusCode::TOO_MANY_REQUESTS,
            "query_validation_failed",
            "permanent validation failure".into(),
        ),
        NativePaymentObservationError::ReadBudgetExhausted,
    ] {
        assert!(!is_query_capacity_refusal(&refusal), "{refusal}");
    }
}

#[tokio::test]
async fn business_lookup_waits_out_parallel_query_refusals_within_its_deadline() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    source.visible.store(true, Ordering::Relaxed);
    source.capacity_refusals.store(2, Ordering::Relaxed);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(
        request,
        transaction.clone(),
        source.clone(),
        &native,
        storage,
    );
    let mut bounded = options();
    bounded.workflow.observation_timeout = Duration::from_secs(30);
    let settled = operation.submit(&bounded).await.unwrap();
    assert_eq!(settled.receipt.transaction_hash(), transaction.hash());
    assert_eq!(source.capacity_refusals.load(Ordering::Relaxed), 0);
    assert_eq!(
        account.signs.load(Ordering::Relaxed),
        0,
        "the recovered receipt needs no new carrier"
    );
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn business_lookup_returns_the_refusal_when_its_deadline_cannot_wait() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    source.visible.store(true, Ordering::Relaxed);
    source.capacity_refusals.store(2, Ordering::Relaxed);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(request, transaction, source.clone(), &native, storage);
    let error = operation.submit(&options()).await.unwrap_err();
    assert!(
        matches!(&error, NativePaymentError::Observation { cause, .. } if is_query_capacity_refusal(cause)),
        "{error}"
    );
    assert_eq!(source.capacity_refusals.load(Ordering::Relaxed), 1);
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

fn operation_for_restart(
    request: NativePaymentRequest,
    transaction: SignedTransaction,
    source: Arc<Source>,
    native: &NativeFinalityFixture,
    storage: Arc<dyn WorkflowStorage>,
) -> (NativePaymentOperation, Arc<Account>) {
    operation(request, transaction, source, native, storage)
}

#[tokio::test]
async fn native_payment_rejected_inclusion_and_status_only_expiry_never_complete_business() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(true);
    let root = tempfile::tempdir().unwrap();
    let (operation, _) = operation(
        request,
        transaction,
        source,
        &native,
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap()),
    );
    assert!(operation.submit(&options()).await.is_err());
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    assert_eq!(journal.status, WorkflowStatusV1::InProgress);
    assert_eq!(journal.progress().steps[0].state, "rejected");
    assert!(journal.native_payment_completion.is_none());

    let (native, request, transaction, source) = fixture(false);
    let mut source = Arc::try_unwrap(source).ok().unwrap();
    source.carrier_height = None; // Includes a status-only Expired response with no certified output.
    let source = Arc::new(source);
    let root = tempfile::tempdir().unwrap();
    let (operation, account) = operation_for_restart(
        request,
        transaction,
        source.clone(),
        &native,
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap()),
    );
    assert!(operation.submit(&options()).await.is_err());
    assert!(
        operation
            .recover(&options())
            .await
            .unwrap()
            .receipt
            .is_none()
    );
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    assert_eq!(source.proof_reads.load(Ordering::Relaxed), 0);
    assert!(
        operation.handle.journal_snapshot().unwrap().unwrap().steps[0]
            .transaction
            .as_ref()
            .unwrap()
            .state
            .may_still_commit()
    );
}

#[tokio::test]
async fn native_payment_preserves_resource_error_and_resumes_exact_carrier() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    source.fail_read.store(true, Ordering::Relaxed);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    let error = operation.submit(&options()).await.unwrap_err();
    assert!(matches!(
        error,
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(), NativePaymentObservationError::Encoding(norito::Error::AllocationFailed { .. }))
    ));
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    assert!(matches!(
        operation.recover(&options()).await.unwrap_err(),
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(), NativePaymentObservationError::Encoding(norito::Error::AllocationFailed {
                bytes: 17
            }))
    ));
    drop(operation);
    source.fail_read.store(false, Ordering::Relaxed);
    let (resumed, account) = operation_for_restart(request, transaction, source, &native, storage);
    assert!(resumed.recover(&options()).await.unwrap().receipt.is_some());
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn native_payment_original_recovery_binds_intent_fees_and_stored_completion() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    source.visible.store(true, Ordering::Relaxed);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (operation, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    let recovered = operation.resume(&options()).await.unwrap();
    assert_eq!(recovered.receipt.transaction_hash(), transaction.hash());
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    assert_eq!(
        recovered.carrier.status,
        WorkflowStatusV1::InProgress,
        "original business success is not this unsubmitted carrier"
    );
    assert!(
        operation
            .handle
            .run(operation.driver.as_ref(), &options().workflow)
            .await
            .is_err(),
        "generic engine must refuse dispatch after completion marker"
    );
    let journal = operation.handle.journal_snapshot().unwrap().unwrap();
    let stored = storage.load(&operation.id()).unwrap().unwrap();
    let mut altered = journal;
    altered
        .native_payment_completion
        .as_mut()
        .unwrap()
        .transaction_hash[0] ^= 1;
    storage
        .compare_and_store(
            &operation.id(),
            Some(&crate::workflow::record_digest(&stored)),
            &altered.encode_record().unwrap(),
        )
        .unwrap();
    assert!(matches!(
        operation.recover(&options()).await.unwrap_err(),
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(), NativePaymentObservationError::CompletionMismatch)
    ));
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);

    let changed = NativePaymentRequest::new(
        request.intent.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let (operation, account) = operation_for_restart(
        changed.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap()),
    );
    assert!(matches!(
        operation.resume(&options()).await.unwrap_err(),
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(),
            NativePaymentObservationError::FinalityCustody(NativePaymentFinalityStorageError::Binding))
    ));
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);

    // A fresh gateway has no authenticated pending record to compare. Its independent
    // fee authorization must still reject the original transaction's verified receipt.
    let fresh_source = Arc::new(Source {
        finality_root: Arc::new(tempfile::tempdir().unwrap()),
        proofs: source.proofs.clone(),
        locator: source.locator,
        visible: AtomicBool::new(true),
        carrier_height: source.carrier_height,
        exact_absence: AtomicBool::new(false),
        fail_read: AtomicBool::new(false),
        fail_next_proof: AtomicBool::new(false),
        fail_lookup_after_dispatch: AtomicBool::new(false),
        proof_reads: AtomicUsize::new(0),
        submitted: AtomicBool::new(false),
        capacity_refusals: AtomicUsize::new(0),
    });
    let fresh = tempfile::tempdir().unwrap();
    let (operation, account) = operation_for_restart(
        changed,
        transaction,
        fresh_source,
        &native,
        Arc::new(FileWorkflowStorage::open_or_create(fresh.path().join("payment")).unwrap()),
    );
    assert!(matches!(
        operation.resume(&options()).await.unwrap_err(),
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(), NativePaymentObservationError::FeeAuthorizationMismatch)
    ));
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

struct CompletionInterruptedStorage {
    inner: FileWorkflowStorage,
    fail: AtomicU8,
}
impl WorkflowStorage for CompletionInterruptedStorage {
    fn durability(&self) -> WorkflowStorageDurability {
        self.inner.durability()
    }
    fn load(&self, id: &WorkflowId) -> Result<Option<Vec<u8>>, WorkflowStorageError> {
        self.inner.load(id)
    }
    fn acquire_runner(
        &self,
        id: &WorkflowId,
    ) -> Result<Box<dyn WorkflowRunnerLease>, WorkflowStorageError> {
        self.inner.acquire_runner(id)
    }
    fn compare_and_store(
        &self,
        id: &WorkflowId,
        expected: Option<&Digest32>,
        record: &[u8],
    ) -> Result<(), WorkflowStorageError> {
        let journal = crate::workflow::WorkflowJournalV1::decode_record(record).unwrap();
        if journal.native_payment_completion.is_some() && self.fail.swap(0, Ordering::Relaxed) == 1
        {
            self.inner.compare_and_store(id, expected, record)?;
            return Err(WorkflowStorageError::new(
                WorkflowStorageErrorKind::WriteUncertain,
                "interrupted after verified completion publication",
            ));
        }
        self.inner.compare_and_store(id, expected, record)
    }
}

#[tokio::test]
async fn native_payment_recovers_uncertain_completion_write_without_second_dispatch() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let root = tempfile::tempdir().unwrap();
    let storage = Arc::new(CompletionInterruptedStorage {
        inner: FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap(),
        fail: AtomicU8::new(1),
    });
    let (handle, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    assert!(matches!(
        handle.submit(&options()).await.unwrap_err(),
        NativePaymentError::Workflow(WorkflowError {
            code: WorkflowErrorCode::LocalResourceUnavailable,
            ..
        })
    ));
    assert!(
        handle
            .handle
            .journal_snapshot()
            .unwrap()
            .unwrap()
            .native_payment_completion
            .is_some()
    );
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    drop(handle);
    let (resumed, account) = operation(request, transaction, source, &native, storage);
    assert!(resumed.recover(&options()).await.unwrap().receipt.is_some());
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn native_payment_rejected_retry_recovers_original_without_relabeling_carrier() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        block::{BlockSignatures, builder::BlockBuilder},
        executor::{SettlementReplayDispositionV1, SettlementReplayV1, ValidationFail},
        transaction::error::TransactionRejectionReason,
    };
    let (mut native, request, original, source) = fixture(false);
    let mut source = Arc::try_unwrap(source).ok().unwrap();
    let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
    let header = native.next_header();
    let mut builder = TransactionBuilder::new(
        request.intent.network_id,
        original.authority().clone(),
        request.fee_payment.clone(),
    )
    .with_instructions([SettlementInstructionBox::Atomic(request.intent.clone())]);
    builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let retry = builder.sign(key.private_key());
    assert_ne!(retry.hash(), original.hash());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(retry.clone());
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(
        &mut block,
        vec![Err(TransactionRejectionReason::Validation(
            ValidationFail::SettlementReplay(Box::new(SettlementReplayV1 {
                settlement_id: request.intent.settlement_id.clone(),
                disposition: SettlementReplayDispositionV1::AlreadySettled,
                committed_block_height: source.locator.height,
                committed_block_hash: source.locator.block_hash,
            })),
        ))],
    );
    source.proofs.insert(3, native.certify(block));
    source.carrier_height = Some(3);
    let source = Arc::new(source);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (handle, account) = operation(
        request.clone(),
        retry.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    let limited = NativePaymentRunOptions {
        max_finality_proof_reads: NonZeroU16::new(1).unwrap(),
        ..options()
    };
    assert!(matches!(
        handle.submit(&limited).await.unwrap_err(),
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(), NativePaymentObservationError::ReadBudgetExhausted)
    ));
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    drop(handle);
    drop(account);
    drop(storage);
    let cold = NativeFinalityFixture::start(native.chain_id());
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap());
    let (handle, account) = operation(request, retry, source.clone(), &cold, storage);
    let settled = handle.resume(&options()).await.unwrap();
    assert_eq!(settled.receipt.transaction_hash(), original.hash());
    assert_eq!(
        settled.carrier.status,
        WorkflowStatusV1::InProgress,
        "unused retry capacity leaves the rejected carrier intact"
    );
    assert_eq!(settled.carrier.steps[0].state, "rejected");
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    assert!(
        !source.visible.load(Ordering::Relaxed),
        "recovery used authenticated rejection's original locator"
    );
    assert_eq!(
        source.proofs.keys().copied().collect::<Vec<_>>(),
        [1, 2, 3],
        "no block follows final retry"
    );
}

#[tokio::test]
async fn native_payment_changed_terms_never_dispatch() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    source.visible.store(true, Ordering::Relaxed);
    let mut changed = request.intent.clone();
    changed.metadata.insert(
        "changed".parse().unwrap(),
        iroha_primitives::json::Json::new("terms"),
    );
    let changed = NativePaymentRequest::new(changed, request.fee_payment.clone()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let (handle, account) = operation(
        changed,
        transaction,
        source,
        &native,
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("payment")).unwrap()),
    );
    assert!(matches!(
        handle.submit(&options()).await.unwrap_err(),
        NativePaymentError::Observation { cause, .. } if matches!(cause.as_ref(), NativePaymentObservationError::Receipt(
                super::super::PaymentReceiptVerificationError::IntentMismatch
            ))
    ));
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn native_payment_fresh_gateway_unknown_resume_requires_submission_authorization() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_fresh_gateway_requires_submission_authorization(false).await;
}

#[tokio::test]
async fn native_payment_fresh_gateway_rejected_resume_requires_submission_authorization() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    assert_fresh_gateway_requires_submission_authorization(true).await;
}

async fn assert_fresh_gateway_requires_submission_authorization(rejected: bool) {
    let (native, request, transaction, source) = fixture(rejected);
    let source = if rejected {
        source
    } else {
        let mut source = Arc::try_unwrap(source).ok().unwrap();
        source.carrier_height = None;
        Arc::new(source)
    };
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("fresh_gateway")).unwrap());
    let (fresh, account) = operation(request, transaction, source, &native, storage);
    let mut resume_options = options();
    resume_options.workflow.retry_rejected_step = true;
    resume_options.workflow.retransmit_identical_bytes = true;
    let result = fresh.resume(&resume_options).await;
    assert!(matches!(
        result,
        Err(NativePaymentError::NewAttemptAuthorizationRequired { progress: None })
    ));
    assert_eq!(
        account.signs.load(Ordering::Relaxed),
        0,
        "fresh-gateway resume cannot sign another paid carrier without new submission authorization"
    );
    assert_eq!(
        account.dispatches.load(Ordering::Relaxed),
        0,
        "fresh-gateway resume cannot dispatch another potentially paid carrier"
    );
    assert!(
        fresh.handle.journal_snapshot().unwrap().is_none(),
        "absence of business success does not authorize creation of a new carrier journal"
    );
}

#[tokio::test]
async fn native_payment_unsigned_resume_preserves_journal_without_signing_or_building() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("unsigned")).unwrap());
    let (payment, account) = operation(
        request.clone(),
        transaction.clone(),
        source,
        &native,
        storage.clone(),
    );
    store_carrier_journal(
        storage.as_ref(),
        &payment,
        &account,
        &request,
        norito::encode_canonical(transaction.payload()).unwrap(),
        None,
    );
    let original = storage.load(&payment.id()).unwrap().unwrap();
    let mut resume_options = options();
    resume_options.workflow.retry_rejected_step = true;
    assert!(matches!(
        payment.resume(&resume_options).await,
        Err(NativePaymentError::NewAttemptAuthorizationRequired { progress: Some(_) })
    ));
    assert_eq!(storage.load(&payment.id()).unwrap().unwrap(), original);
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    // Both resume capabilities refuse construction, even if a future engine path asks.
    assert!(payment.resume_handle.progress().unwrap().is_some());
    let journal = payment.handle.journal_snapshot().unwrap().unwrap();
    let plan = request.plan().unwrap();
    let context = StepContext {
        workflow_id: payment.id(),
        step_index: 0,
        descriptor: &plan.steps[0],
        identity_ordinal: 1,
        journal: &journal,
    };
    assert_eq!(
        payment
            .resume_driver
            .build_transaction(context)
            .await
            .unwrap_err()
            .code,
        WorkflowErrorCode::UnsupportedOperation
    );
    let resume_account = carrier::ResumePaymentAccount::new(account.binding(), request);
    assert_eq!(
        resume_account
            .sign(&norito::encode_canonical(transaction.payload()).unwrap())
            .await
            .unwrap_err()
            .code,
        WorkflowErrorCode::UnsupportedOperation
    );
}

#[tokio::test]
async fn native_payment_signed_resume_dispatches_only_original_bytes_without_signing() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("signed")).unwrap());
    let (payment, account) = operation(
        request.clone(),
        transaction.clone(),
        source,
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
    let settled = payment.resume(&options()).await.unwrap();
    assert_eq!(settled.receipt.transaction_hash(), transaction.hash());
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    let journal = payment.handle.journal_snapshot().unwrap().unwrap();
    let attempts = &journal.steps[0].transaction.as_ref().unwrap().attempts;
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].identity.as_ref(), Some(&identity(&transaction)));
}

#[tokio::test]
async fn native_payment_lost_ack_reopens_after_signed_ttl_without_rotated_authority_or_new_debit() {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::AccountId;
    use iroha_primitives::numeric::Quantity;
    use std::time::SystemTime;

    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let root = tempfile::tempdir().unwrap();
    let reopen =
        || Arc::new(FileWorkflowStorage::open_or_create(root.path().join("lost")).unwrap());
    let (payment, payer) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        reopen(),
    );
    payer.lose_next_ack.store(true, Ordering::Relaxed);
    source.exact_absence.store(true, Ordering::Relaxed);
    assert!(matches!(
        payment.submit(&options()).await,
        Err(NativePaymentError::Workflow(WorkflowError {
            code: WorkflowErrorCode::SubmissionOutcomeUnknown,
            ..
        }))
    ));
    assert!(source.submitted.load(Ordering::Relaxed));
    assert_eq!(payer.signs.load(Ordering::Relaxed), 1);
    assert_eq!(payer.dispatches.load(Ordering::Relaxed), 1);
    let original = payment.handle.journal_snapshot().unwrap().unwrap();
    assert!(original.native_payment_completion.is_none());
    let id = payment.id();
    drop(payment);
    drop(payer);

    // The certified block includes the payment within its signed TTL. The
    // SDK restarts long after expiry, before the receipt is locally known.
    let expiry = transaction.creation_time() + transaction.time_to_live().unwrap();
    assert!(Duration::from_millis(native.latest().block_header.creation_time_ms) < expiry);
    assert!(SystemTime::UNIX_EPOCH.elapsed().unwrap() > expiry);
    let cold = NativeFinalityFixture::start(native.chain_id());
    let storage = reopen();
    let before = storage.load(&id).unwrap().unwrap();
    let mut rotated = crate::mobile::test_config();
    rotated.network_id = native.network_id();
    rotated.chain = native.chain_id().parse().unwrap();
    rotated.account = transaction.authority().clone();
    rotated.key_pair = KeyPair::from_seed(vec![43; 32], Algorithm::Ed25519);
    assert!(matches!(
        rotated.clone().bind(),
        Err(crate::Error::Context(
            crate::client::AuthorityContextError::AccountSigningKeyMismatch
        ))
    ));
    rotated.account = AccountId::new(rotated.key_pair.public_key().clone());
    assert!(matches!(
        rotated.bind().unwrap().native_payment(
            request.clone(),
            storage.clone(),
            test_finality(&source),
            cold.verifier(),
        ),
        Err(NativePaymentError::InvalidRequest(_))
    ));
    assert_eq!(storage.load(&id).unwrap().unwrap(), before);

    source.visible.store(true, Ordering::Relaxed);
    source.exact_absence.store(false, Ordering::Relaxed);
    let (restarted, payer) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &cold,
        storage,
    );
    let mut retry = options();
    retry.workflow.retry_rejected_step = true;
    retry.workflow.retransmit_identical_bytes = true;
    let recovered = restarted.resume(&retry).await.unwrap().receipt;
    assert_eq!(recovered.transaction_hash(), transaction.hash());
    assert_eq!(recovered.settlement_id(), request.intent.settlement_id());
    assert_eq!(
        recovered.nexus_fee_receipt().unwrap().fee_amount,
        Quantity::one()
    );
    let completed = restarted.handle.journal_snapshot().unwrap().unwrap();
    assert!(completed.native_payment_completion.is_some());
    assert_eq!(completed.steps, original.steps);
    assert_eq!(payer.signs.load(Ordering::Relaxed), 0);
    assert_eq!(payer.dispatches.load(Ordering::Relaxed), 0);
    drop(restarted);

    // Even with no further proof available, the pinned decision can be
    // reverified after another cold restart without a second dispatch.
    source.visible.store(false, Ordering::Relaxed);
    source.fail_read.store(true, Ordering::Relaxed);
    let (restarted, payer) = operation(request, transaction, source, &cold, reopen());
    let repeated = restarted.resume(&retry).await.unwrap().receipt;
    assert_eq!(repeated.settlement(), recovered.settlement());
    assert_eq!(repeated.nexus_fee_receipt(), recovered.nexus_fee_receipt());
    assert_eq!(
        restarted.handle.journal_snapshot().unwrap().unwrap(),
        completed
    );
    assert_eq!(payer.signs.load(Ordering::Relaxed), 0);
    assert_eq!(payer.dispatches.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn native_payment_unknown_resume_reconciles_before_exact_byte_retransmission() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(false);
    let mut source = Arc::try_unwrap(source).ok().unwrap();
    source.carrier_height = None;
    let source = Arc::new(source);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("unknown")).unwrap());
    let (payment, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    assert!(payment.submit(&options()).await.is_err());
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    let original = payment.handle.journal_snapshot().unwrap().unwrap();
    let original_transaction = original.steps[0].transaction.as_ref().unwrap();
    let original_bytes = original_transaction.signed_transaction.clone();
    assert_eq!(original_transaction.attempts.len(), 1);
    drop(payment);
    let (resumed, account) = operation(
        request,
        transaction.clone(),
        source.clone(),
        &native,
        storage,
    );
    let mut resume_options = options();
    resume_options.workflow.retry_rejected_step = true;
    resume_options.workflow.retransmit_identical_bytes = true;
    assert!(resumed.resume(&resume_options).await.is_err());
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(
        account.dispatches.load(Ordering::Relaxed),
        0,
        "unknown status is not exact absence and cannot authorize even identical retransmission"
    );
    source.exact_absence.store(true, Ordering::Relaxed);
    assert!(resumed.resume(&resume_options).await.is_err());
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    let journal = resumed.handle.journal_snapshot().unwrap().unwrap();
    let retained = journal.steps[0].transaction.as_ref().unwrap();
    assert_eq!(retained.attempts.len(), 1);
    assert_eq!(retained.signed_transaction, original_bytes);
    assert_eq!(
        retained.attempts[0].identity.as_ref(),
        Some(&identity(&transaction))
    );
    assert_eq!(retained.attempts[0].dispatch_ordinal, 2);
}

#[tokio::test]
async fn native_payment_rejected_resume_ignores_new_identity_authorization_options() {
    let _files = FILE_TESTS.acquire().await.unwrap();
    let (native, request, transaction, source) = fixture(true);
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("rejected")).unwrap());
    let (payment, account) = operation(
        request.clone(),
        transaction.clone(),
        source.clone(),
        &native,
        storage.clone(),
    );
    assert!(matches!(
        payment.submit(&options()).await,
        Err(NativePaymentError::Workflow(WorkflowError {
            code: WorkflowErrorCode::Rejected,
            ..
        }))
    ));
    assert_eq!(account.signs.load(Ordering::Relaxed), 1);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 1);
    let original = storage.load(&payment.id()).unwrap().unwrap();
    drop(payment);
    let (resumed, account) = operation(
        request,
        transaction.clone(),
        source,
        &native,
        storage.clone(),
    );
    let mut resume_options = options();
    resume_options.workflow.retry_rejected_step = true;
    resume_options.workflow.retransmit_identical_bytes = true;
    assert!(matches!(
        resumed.resume(&resume_options).await,
        Err(NativePaymentError::Workflow(WorkflowError {
            code: WorkflowErrorCode::Rejected,
            ..
        }))
    ));
    assert_eq!(storage.load(&resumed.id()).unwrap().unwrap(), original);
    assert_eq!(account.signs.load(Ordering::Relaxed), 0);
    assert_eq!(account.dispatches.load(Ordering::Relaxed), 0);
    let journal = resumed.handle.journal_snapshot().unwrap().unwrap();
    let attempts = &journal.steps[0].transaction.as_ref().unwrap().attempts;
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].identity.as_ref(), Some(&identity(&transaction)));
}

#[test]
fn native_payment_error_retains_typed_cause_without_inline_progress_graph() {
    use std::error::Error as _;
    let cause =
        NativePaymentObservationError::Encoding(norito::Error::AllocationFailed { bytes: 17 });
    let expected = cause.to_string();
    let error = NativePaymentError::from(cause);
    assert!(std::mem::size_of::<NativePaymentError>() <= 128);
    assert_eq!(error.source().unwrap().to_string(), expected);
    let NativePaymentError::Observation { cause, progress } = error else {
        panic!("observation conversion retains its original typed cause");
    };
    assert!(matches!(
        cause.as_ref(),
        NativePaymentObservationError::Encoding(norito::Error::AllocationFailed { bytes: 17 })
    ));
    assert!(progress.is_none());
}

mod retry;
mod session_tests;
