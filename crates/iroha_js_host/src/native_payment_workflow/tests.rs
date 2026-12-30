//! Native bridge controls with genuine QCs over synthetic execution; no network qualification.

use super::*;
use iroha_crypto::Algorithm;
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalanceScope, AssetDefinitionId},
    block::{BlockSignatures, builder::BlockBuilder},
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettlementId,
        SettlementInstructionBox,
    },
    query::CommittedTransaction,
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::{
        TransactionBuilder,
        error::{TransactionLimitError, TransactionRejectionReason},
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;
use std::{
    num::NonZeroU64,
    sync::atomic::{AtomicBool, Ordering},
};

fn input<const MAXIMUM: usize>(bytes: Vec<u8>) -> PaymentInputBytes<MAXIMUM> {
    PaymentInputBytes(Zeroizing::new(bytes))
}

const DISCRIMINANT: u16 = 753;

fn signer() -> KeyPair {
    KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519)
}

fn terms(native: &NativeFinalityFixture) -> SettleAtomic {
    let owner = AccountId::new(signer().public_key().clone());
    let recipient = AccountId::new(
        KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    SettleAtomic::new(
        native.network_id(),
        SettlementId::new(owner.clone(), "js_payment".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::with_scope(asset, owner, AssetBalanceScope::Global),
            recipient,
            quantity: Quantity::from(3_u32),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(100).unwrap(),
        Metadata::default(),
    )
}

fn pins_json(native: &NativeFinalityFixture) -> String {
    let verifier = native.verifier();
    let epoch = verifier.initial_epoch();
    let roster: Vec<_> = epoch
        .committee
        .iter()
        .map(|member| member.validator.clone())
        .collect();
    json::to_json(&norito::json!({
        "chain_id": (native.chain_id()), "network_id": (native.network_id()),
        "genesis_hash": (native.genesis().hash()),
        "signed_genesis_sha256": (hex::encode(iroha_crypto::sha256(native.genesis().encode_wire().unwrap()))),
        "genesis_public_key": (signer().public_key().clone()), "roster": roster, "mode": (epoch.mode),
    })).unwrap()
}

fn options(
    root: &std::path::Path,
    native: &NativeFinalityFixture,
) -> JsNativePaymentSessionOptionsV1 {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    JsNativePaymentSessionOptionsV1 {
        network_id: native.network_id().to_string(),
        chain_id: native.chain_id().into(),
        authority: AccountId::new(signer().public_key().clone()).to_string(),
        account_chain_discriminant: DISCRIMINANT,
        torii_url: "http://127.0.0.1:1/".into(),
        signing_algorithm: "ed25519".into(),
        private_key: input(signer().private_key().to_bytes().1),
        api_token: None,
        journals: root.join("journals").to_str().unwrap().into(),
        finality_checkpoints: root.join("checkpoints").to_str().unwrap().into(),
        finality_key: input(vec![79; 32]),
        retained_decisions: 3,
    }
}

fn run() -> JsNativePaymentRunOptionsV1 {
    JsNativePaymentRunOptionsV1 {
        observation_timeout_ms: 1000,
        poll_interval_ms: 10,
        max_finality_proof_reads: 3,
        retransmit_identical_bytes: false,
        retry_rejected_step: false,
    }
}

#[test]
fn session_requires_original_trust_and_reopens_the_same_unsubmitted_identity() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let root = tempfile::tempdir().unwrap();
    let native = NativeFinalityFixture::start_with_explicit_parameters("js-native-payment");
    let wire = native.genesis().encode_wire().unwrap();
    let pins = pins_json(&native);
    let session = open_native_payment_session_v1(
        options(root.path(), &native),
        input(wire.clone()),
        pins.clone(),
    )
    .unwrap();
    let intent = json::to_json(&terms(&native)).unwrap();
    let fee = json::to_json(&FeePaymentIntent::authority(Vec::new(), None)).unwrap();
    let first = session.payment(intent.clone(), fee.clone()).unwrap();
    let identity = first.workflow_id();
    let exported = crate::native_payment_create_v1(&session, intent.clone(), fee.clone()).unwrap();
    assert_eq!(crate::native_payment_workflow_id_v1(&exported), identity);
    drop(exported);
    assert!(
        session
            .storage
            .load(&first.operation.id())
            .unwrap()
            .is_none()
    );
    assert!(session.finality_root.is_dir());
    for key in [
        vec![79; 31],
        vec![0; 32],
        signer().private_key().to_bytes().1,
    ] {
        let mut wrong = options(root.path(), &native);
        wrong.finality_key = input(key);
        assert!(open_native_payment_session_v1(wrong, input(wire.clone()), pins.clone()).is_err());
    }
    drop(first);
    drop(session);
    let resumed = open_native_payment_session_v1(
        options(root.path(), &native),
        input(wire.clone()),
        pins.clone(),
    )
    .unwrap();
    assert_eq!(
        resumed.payment(intent.clone(), fee).unwrap().workflow_id(),
        identity
    );
    let mut wrong = options(root.path(), &native);
    wrong.chain_id.push_str("-foreign");
    assert!(open_native_payment_session_v1(wrong, input(wire.clone()), pins.clone()).is_err());
    let mut wrong = options(root.path(), &native);
    wrong.private_key = input(vec![43; 32]);
    assert!(open_native_payment_session_v1(wrong, input(wire.clone()), pins.clone()).is_err());
    let mut altered = wire;
    *altered.last_mut().unwrap() ^= 1;
    assert!(
        open_native_payment_session_v1(options(root.path(), &native), input(altered), pins)
            .is_err()
    );
    let operation = resumed
        .payment(
            intent,
            json::to_json(&FeePaymentIntent::authority(Vec::new(), None)).unwrap(),
        )
        .unwrap();
    let mut replacement = run();
    replacement.retry_rejected_step = true;
    assert!(operation.resume(replacement).is_err());
    let mut retransmit = run();
    retransmit.retransmit_identical_bytes = true;
    assert!(operation.recover(retransmit).is_err());
    assert!(operation.submit(run()).is_ok());
    assert!(operation.resume(run()).is_ok());
    assert!(operation.recover(run()).is_ok());
    assert!(
        resumed
            .storage
            .load(&operation.operation.id())
            .unwrap()
            .is_none(),
        "constructing a call is not submission"
    );
}

#[tokio::test]
async fn cancellation_drops_only_the_original_future_and_never_polls_after_pre_cancel() {
    struct OnDrop(Arc<AtomicBool>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let polled = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicBool::new(false));
    let guard = OnDrop(dropped.clone());
    let observe = polled.clone();
    let future: PaymentFuture = Box::pin(async move {
        let _guard = guard;
        observe.store(true, Ordering::SeqCst);
        std::future::pending().await
    });
    let call = JsNativePaymentCallV1 {
        future: Mutex::new(Some(future)),
        cancellation: watch::channel(false).0,
        discriminant: DISCRIMINANT,
    };
    call.cancel();
    let future = call.future.lock().unwrap().take().unwrap();
    assert!(
        wait_call(future, call.cancellation.subscribe())
            .await
            .is_err()
    );
    assert!(!polled.load(Ordering::SeqCst));
    assert!(dropped.load(Ordering::SeqCst));
    let (sender, receiver) = watch::channel(false);
    let result = wait_call(
        Box::pin(async {
            Ok(PaymentRecovery::Payment(NativePaymentRecovery {
                carrier: None,
                receipt: None,
            }))
        }),
        receiver,
    )
    .await
    .unwrap();
    assert!(matches!(
        result.unwrap(),
        PaymentRecovery::Payment(NativePaymentRecovery { receipt: None, .. })
    ));
    drop(sender);
}

#[test]
fn local_bounds_and_unresolved_outcomes_never_create_receipt_capabilities() {
    for zero in 0..3 {
        let mut options = run();
        match zero {
            0 => options.observation_timeout_ms = 0,
            1 => options.poll_interval_ms = 0,
            _ => options.max_finality_proof_reads = 0,
        }
        assert!(run_options(options).is_err());
    }
    let exact = run_options(run()).unwrap();
    assert_eq!(
        exact.workflow.observation_timeout,
        Duration::from_millis(1000)
    );
    assert_eq!(exact.workflow.poll_interval, Duration::from_millis(10));
    assert_eq!(exact.max_finality_proof_reads.get(), 3);
    assert!(!exact.workflow.retransmit_identical_bytes && !exact.workflow.retry_rejected_step);
    assert!(original_pins(&" ".repeat(INPUT_JSON_MAX_BYTES + 1)).is_err());
    assert!(original_pins("{}").is_err());
    assert!(mapping("", "not-an-asset").is_err());
    assert!(open_payment_inbox_v1("unused".into(), 0).is_err());
    for (error, kind, reason) in [
        (
            NativePaymentError::Unresolved { progress: None },
            "unresolved",
            "unresolved",
        ),
        (
            NativePaymentError::NewAttemptAuthorizationRequired { progress: None },
            "new_attempt_authorization_required",
            "new_attempt_authorization_required",
        ),
        (
            NativePaymentError::from(NativePaymentObservationError::ReadBudgetExhausted),
            "observation",
            "proof_read_budget_exhausted",
        ),
    ] {
        let output = outcome(Err(error), DISCRIMINANT);
        assert!(output.receipt().is_none());
        assert!(output.carrier_json().unwrap().is_none());
        assert_eq!(output.failure_kind(), Some(kind));
        assert_eq!(output.failure_reason(), Some(reason));
    }
}

fn certified_payment(rejected: bool) -> (NativeFinalityFixture, SettleAtomic) {
    let mut native = NativeFinalityFixture::start_with_explicit_parameters("js-receiver-payment");
    let intent = append_payment(&mut native, rejected);
    (native, intent)
}

fn append_payment(native: &mut NativeFinalityFixture, rejected: bool) -> SettleAtomic {
    let intent = terms(native);
    let header = native.next_header();
    let mut builder = TransactionBuilder::new(
        native.network_id(),
        intent.settlement_id.owner().clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([SettlementInstructionBox::Atomic(intent.clone())]);
    builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let transaction = builder.sign(signer().private_key());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(transaction);
    let mut block = builder.build(BlockSignatures::default());
    let result = if rejected {
        Err(TransactionRejectionReason::LimitCheck(
            TransactionLimitError {
                reason: "synthetic rejected execution".into(),
            },
        ))
    } else {
        Ok(Vec::new())
    };
    NativeFinalityFixture::install_network_results(&mut block, vec![result]);
    native.certify(block);
    intent
}

fn current_evidence(state: &ReceiptVerifierState) -> Vec<u8> {
    let block = state.latest.as_ref().unwrap().block();
    let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
    let (index, _) = block.network_output_at(0).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    norito::encode_canonical(&CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(0).unwrap(),
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    })
    .unwrap()
}

#[test]
fn independent_receiver_authenticates_success_and_inbox_keeps_exactly_one_credit_across_reopen() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let (native, intent) = certified_payment(false);
    let receiver = open_native_payment_receipt_verifier_v1(
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
        json::to_json(&intent).unwrap(),
        None,
        DISCRIMINANT,
        128 * 1024 * 1024,
    )
    .unwrap();
    let mut state = receiver.state.lock().unwrap();
    assert!(verify_receipt_original(&state, &intent, None, &[], DISCRIMINANT).is_err());
    for proof in [native.genesis_proof(), native.latest()] {
        verify_next_original(&mut state, &norito::encode_canonical(proof).unwrap()).unwrap();
    }
    let evidence = current_evidence(&state);
    let receipt = verify_receipt_original(&state, &intent, None, &evidence, DISCRIMINANT).unwrap();
    assert_eq!(receipt.evidence_norito().unwrap().as_ref(), evidence);
    assert_eq!(receipt.fee_json().unwrap(), None);
    let projection: iroha_data_model::isi::SettlementReceipt =
        json::from_str(&receipt.settlement_json().unwrap()).unwrap();
    assert_eq!(&projection, receipt.receipt.settlement());
    assert_eq!(
        receipt.transaction_hash(),
        receipt.receipt.transaction_hash().to_string()
    );
    assert!(
        verify_next_original(
            &mut state,
            &norito::encode_canonical(native.latest()).unwrap()
        )
        .is_err(),
        "replaying a proof cannot advance the authenticated prefix"
    );
    let mut changed = intent.clone();
    changed.metadata.insert(
        "different_reference".parse().unwrap(),
        iroha_primitives::json::Json::new("changed"),
    );
    assert!(verify_receipt_original(&state, &changed, None, &evidence, DISCRIMINANT).is_err());
    let root = tempfile::tempdir().unwrap();
    let inbox_path = root.path().join("receiver").to_str().unwrap().to_owned();
    let inbox = open_payment_inbox_v1(inbox_path.clone(), DISCRIMINANT).unwrap();
    let movements = intent.movements.resolve().unwrap();
    let movement = &movements.as_slice()[0];
    let destination = movement.destination.to_string();
    assert_eq!(
        inbox
            .credit(&receipt, "customer".into(), destination.clone())
            .unwrap(),
        "recorded"
    );
    assert!(
        inbox
            .pending_notification_norito(&receipt, "customer".into(), destination.clone())
            .unwrap()
            .is_some()
    );
    drop(inbox);
    let inbox = open_payment_inbox_v1(inbox_path, DISCRIMINANT).unwrap();
    assert_eq!(
        inbox
            .credit(&receipt, "customer".into(), destination.clone())
            .unwrap(),
        "already_recorded_notification_pending"
    );
    assert!(
        inbox
            .credit(&receipt, "other".into(), destination.clone())
            .is_err()
    );
    inbox
        .acknowledge_notification(&receipt, "customer".into(), destination.clone())
        .unwrap();
    assert!(
        inbox
            .pending_notification_norito(&receipt, "customer".into(), destination.clone())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        inbox
            .credit(&receipt, "customer".into(), destination)
            .unwrap(),
        "already_recorded_notification_acknowledged"
    );
}

#[test]
fn included_but_rejected_execution_never_constructs_a_receiver_receipt() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let (native, intent) = certified_payment(true);
    let receiver = open_native_payment_receipt_verifier_v1(
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
        json::to_json(&intent).unwrap(),
        None,
        DISCRIMINANT,
        128 * 1024 * 1024,
    )
    .unwrap();
    let mut state = receiver.state.lock().unwrap();
    for proof in [native.genesis_proof(), native.latest()] {
        verify_next_original(&mut state, &norito::encode_canonical(proof).unwrap()).unwrap();
    }
    assert!(
        verify_receipt_original(
            &state,
            &intent,
            None,
            &current_evidence(&state),
            DISCRIMINANT
        )
        .is_err()
    );
}

#[tokio::test]
async fn dropping_the_call_handle_does_not_cancel_its_owned_wait() {
    let (complete, ready) = tokio::sync::oneshot::channel();
    let call = JsNativePaymentCallV1 {
        future: Mutex::new(Some(Box::pin(async move {
            ready.await.unwrap();
            Ok(PaymentRecovery::Payment(NativePaymentRecovery {
                carrier: None,
                receipt: None,
            }))
        }))),
        cancellation: watch::channel(false).0,
        discriminant: DISCRIMINANT,
    };
    let future = call.future.lock().unwrap().take().unwrap();
    let owner = call.cancellation.clone();
    let pending = tokio::spawn(wait_owned_call(future, owner));
    drop(call);
    tokio::task::yield_now().await;
    assert!(
        !pending.is_finished(),
        "GC of the handle must not authorize cancellation"
    );
    complete.send(()).unwrap();
    assert!(matches!(
        pending.await.unwrap().unwrap().unwrap(),
        PaymentRecovery::Payment(NativePaymentRecovery { receipt: None, .. })
    ));
}

#[test]
fn receiver_retains_original_local_refusal_until_terminal_projection_without_poison() {
    let frame = norito::encode_canonical(&vec![1_u8; 32]).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let attempt = norito::with_decode_limits_scope(limits, || {
        norito::core::classify_decode_attempt(|| norito::decode_canonical::<Vec<u8>>(&frame))
    })
    .unwrap_err();
    let original = attempt.local_refusal().unwrap();
    let outcome = JsNativePaymentReceiverOutcomeV1::from_result(Err(ReceiverFailure::Finality(
        attempt.into(),
    )));
    assert_eq!(outcome.failure_kind().as_deref(), Some("local_unavailable"));
    assert!(outcome.receipt().is_none());
    let ReceiverFailure::Finality(FinalityReadError::DecodeResource(retained)) =
        outcome.failure.as_deref().unwrap()
    else {
        panic!("original unfinished decoder attempt must survive category projection");
    };
    assert_eq!(retained.local_refusal(), Some(original));
    assert_eq!(
        norito::decode_canonical::<Vec<u8>>(&frame).unwrap(),
        vec![1_u8; 32]
    );
    let completed = ReceiverFailure::Finality(
        iroha_data_model::sumeragi_finality::FinalityError("completed invalid proof".into()).into(),
    );
    assert_eq!(completed.kind(), "finality_rejected");
    let unavailable = WorkflowBytes::copy_from(&[1], 1, &AllocationBudget::new(0)).unwrap_err();
    let outcome =
        JsNativePaymentReceiverOutcomeV1::from_result(Err(ReceiverFailure::Bytes(unavailable)));
    assert_eq!(outcome.failure_kind().as_deref(), Some("local_unavailable"));
    assert!(matches!(
        outcome.failure.as_deref(),
        Some(ReceiverFailure::Bytes(WorkflowBytesError::Admission(_)))
    ));
    assert!(outcome.receipt().is_none());
}

#[tokio::test]
async fn receiver_admits_one_original_call_and_retains_the_prefix_after_capacity_refusal() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let (native, intent) = certified_payment(false);
    let receiver = open_receiver_original(
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
        json::to_json(&intent).unwrap(),
        None,
        DISCRIMINANT,
        128 * 1024 * 1024,
    )
    .unwrap();
    let genesis = norito::encode_canonical(native.genesis_proof()).unwrap();
    let held = receiver.verification(input(genesis.clone()), ReceiverAction::Advance);
    let busy = receiver
        .verification(input(genesis), ReceiverAction::Advance)
        .await;
    assert!(matches!(
        busy.failure.as_deref(),
        Some(ReceiverFailure::Busy)
    ));
    assert_eq!(busy.failure_kind().as_deref(), Some("local_unavailable"));
    assert!(held.await.failure.is_none());
    let proof = norito::encode_canonical(native.latest()).unwrap();
    assert!(
        receiver
            .verification(input(proof), ReceiverAction::Advance)
            .await
            .failure
            .is_none()
    );
    let evidence = current_evidence(&receiver.state.lock().unwrap());
    let outcome = receiver
        .verification(input(evidence), ReceiverAction::Receipt)
        .await;
    assert!(outcome.failure.is_none());
    assert!(outcome.receipt().is_some());
}

#[test]
fn receiver_preserves_its_original_prefix_beyond_sixty_four_proof_calls() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let mut native =
        NativeFinalityFixture::start_with_explicit_parameters("js-long-pending-receipt");
    let intent = terms(&native);
    let receiver = open_receiver_original(
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
        json::to_json(&intent).unwrap(),
        None,
        DISCRIMINANT,
        128 * 1024 * 1024,
    )
    .unwrap();
    let mut state = receiver.state.lock().unwrap();
    verify_next_original(
        &mut state,
        &norito::encode_canonical(native.genesis_proof()).unwrap(),
    )
    .unwrap();
    for _ in 2..=65 {
        let header = native.next_header();
        let mut transaction = TransactionBuilder::new(
            native.network_id(),
            intent.settlement_id.owner().clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([iroha_data_model::isi::Log::new(
            iroha_data_model::level::Level::INFO,
            "synthetic prefix".into(),
        )]);
        transaction.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(transaction.sign(signer().private_key()));
        let mut block = builder.build(BlockSignatures::default());
        NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
        native.certify(block);
        verify_next_original(
            &mut state,
            &norito::encode_canonical(native.latest()).unwrap(),
        )
        .unwrap();
    }
    append_payment(&mut native, false);
    verify_next_original(
        &mut state,
        &norito::encode_canonical(native.latest()).unwrap(),
    )
    .unwrap();
    assert!(
        verify_receipt_original(
            &state,
            &intent,
            None,
            &current_evidence(&state),
            DISCRIMINANT
        )
        .is_ok()
    );
    assert_eq!(
        state.latest.as_ref().unwrap().block().header().height.get(),
        66
    );
}

fn append_exact_return(native: &mut NativeFinalityFixture, intent: &SettleAtomic) {
    let key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    let header = native.next_header();
    let mut transaction = TransactionBuilder::new(
        native.network_id(),
        intent.settlement_id.owner().clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([SettlementInstructionBox::Atomic(intent.clone())]);
    transaction.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(transaction.sign(key.private_key()));
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
    native.certify(block);
}

#[test]
fn native_linked_return_preserves_original_and_reopens_same_exact_operation() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    for invalid in [
        "",
        "0",
        "01",
        "-1",
        "+1",
        "1.0",
        "1 ",
        "18446744073709551616",
    ] {
        assert!(return_expiry(invalid).is_err());
    }
    assert_eq!(
        return_expiry("18446744073709551615").unwrap().get(),
        u64::MAX
    );
    let (mut native, intent) = certified_payment(false);
    let receiver = open_native_payment_receipt_verifier_v1(
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
        json::to_json(&intent).unwrap(),
        None,
        DISCRIMINANT,
        128 * 1024 * 1024,
    )
    .unwrap();
    let mut state = receiver.state.lock().unwrap();
    for proof in [native.genesis_proof(), native.latest()] {
        verify_next_original(&mut state, &norito::encode_canonical(proof).unwrap()).unwrap();
    }
    let original = verify_receipt_original(
        &state,
        &intent,
        None,
        &current_evidence(&state),
        DISCRIMINANT,
    )
    .unwrap();
    let before = original.settlement_json().unwrap();
    let fee = json::to_json(&FeePaymentIntent::authority(Vec::new(), None)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    let make_options = || {
        let mut config = options(root.path(), &native);
        config.authority = AccountId::new(key.public_key().clone()).to_string();
        config.private_key = input(key.private_key().to_bytes().1);
        config
    };
    let session = open_session_original(
        make_options(),
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
    )
    .unwrap();
    let operation = session
        .full_return(&original, "100".into(), fee.clone())
        .unwrap();
    let identity = operation.workflow_id();
    let review = operation.return_terms_json().unwrap().unwrap();
    let PaymentOperation::FullReturn(owner) = &operation.operation else {
        panic!("wrong owner")
    };
    let reverse_intent = owner.request().payment().intent().clone();
    assert_eq!(owner.id().to_hex(), identity);
    assert_eq!(
        owner.request().original().transaction_hash(),
        original.receipt.transaction_hash()
    );
    assert!(session.storage.load(&owner.id()).unwrap().is_none());
    assert_eq!(
        session
            .full_return(&original, "100".into(), fee.clone())
            .unwrap()
            .workflow_id(),
        identity
    );
    assert_eq!(
        session
            .full_return(&original, "100".into(), fee.clone())
            .unwrap()
            .return_terms_json()
            .unwrap()
            .unwrap(),
        review
    );
    let wrong_root = tempfile::tempdir().unwrap();
    let wrong = open_session_original(
        options(wrong_root.path(), &native),
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
    )
    .unwrap();
    assert!(
        wrong
            .full_return(&original, "100".into(), fee.clone())
            .is_err()
    );
    append_exact_return(&mut native, &reverse_intent);
    verify_next_original(
        &mut state,
        &norito::encode_canonical(native.latest()).unwrap(),
    )
    .unwrap();
    let reverse = verify_receipt_original(
        &state,
        &reverse_intent,
        None,
        &current_evidence(&state),
        DISCRIMINANT,
    )
    .unwrap();
    let checked =
        verify_full_return_original(&original, &reverse, "100".into(), fee.clone()).unwrap();
    assert!(checked.failure.is_none());
    let linked = JsVerifiedPaymentReturnV1 {
        original: checked.linked_return.unwrap(),
        discriminant: DISCRIMINANT,
    };
    assert_eq!(linked.receipt(true).settlement_json().unwrap(), before);
    assert_eq!(
        linked.receipt(false).transaction_hash(),
        reverse.transaction_hash()
    );
    assert_eq!(
        linked.link_json().unwrap(),
        json::to_json(owner.request().link()).unwrap()
    );
    let changed = verify_full_return_original(&original, &reverse, "101".into(), fee).unwrap();
    assert!(matches!(
        changed.failure,
        Some(NativePaymentError::InvalidRequest(_))
    ));
    assert!(changed.linked_return.is_none() && changed.receipt.is_none());
    assert_eq!(original.settlement_json().unwrap(), before);
}

mod boundary_fixtures;
