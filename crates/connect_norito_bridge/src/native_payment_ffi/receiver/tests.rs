//! Genuine QCs over synthetic execution for receiver/inbox boundary controls; not network qualification.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    block::{BlockSignatures, builder::BlockBuilder},
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettlementId,
        SettlementInstructionBox,
    },
    query::CommittedTransaction,
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::{
        FeePaymentIntent, TransactionBuilder,
        error::{TransactionLimitError, TransactionRejectionReason},
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;
use norito::json;
use std::{num::NonZeroU64, time::Duration};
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

fn current_evidence(state: &State) -> Vec<u8> {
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
fn open_receiver(native: &NativeFinalityFixture, intent: &SettleAtomic) -> Arc<Receiver> {
    Receiver::open(br#"{"expected_transaction_hash":null,"allocation_budget_bytes":134217728,"account_chain_discriminant":753}"#,
        &native.genesis().encode_wire().unwrap(), pins_json(native).as_bytes(), json::to_json(intent).unwrap().as_bytes()).unwrap()
}
#[test]
fn independent_receiver_only_credits_success_and_reopened_inbox_remains_unique() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let (native, intent) = certified_payment(false);
    let receiver = open_receiver(&native, &intent);
    for proof in [native.genesis_proof(), native.latest()] {
        let outcome = receiver.verify_next(&norito::encode_canonical(proof).unwrap());
        assert!(outcome.failure.is_none());
        assert!(outcome.receipt.is_none());
    }
    let evidence = current_evidence(&receiver.state.lock().unwrap());
    let outcome = receiver.receipt(&evidence);
    assert!(outcome.failure.is_none());
    let receipt = outcome.receipt.as_ref().unwrap();
    assert_eq!(receipt.bytes(3).unwrap().as_ref(), evidence);
    let destination = intent.movements.resolve().unwrap().as_slice()[0]
        .destination
        .to_string();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("inbox");
    let options = json::to_vec(&norito::json!({"path": (path.to_str().unwrap()),
        "allocation_budget_bytes": 134217728, "account_chain_discriminant": 753}))
    .unwrap();
    let inbox = super::super::outcomes::Inbox::open(&options).unwrap();
    assert_eq!(
        inbox
            .credit(receipt, b"customer", destination.as_bytes())
            .unwrap(),
        0
    );
    assert!(
        inbox
            .notification(receipt, b"customer", destination.as_bytes())
            .unwrap()
            .is_some()
    );
    drop(inbox);
    let inbox = super::super::outcomes::Inbox::open(&options).unwrap();
    assert_eq!(
        inbox
            .credit(receipt, b"customer", destination.as_bytes())
            .unwrap(),
        1
    );
    assert!(
        inbox
            .credit(receipt, b"other", destination.as_bytes())
            .is_err()
    );
    inbox
        .acknowledge(receipt, b"customer", destination.as_bytes())
        .unwrap();
    assert_eq!(
        inbox
            .credit(receipt, b"customer", destination.as_bytes())
            .unwrap(),
        2
    );
    assert!(
        inbox
            .notification(receipt, b"customer", destination.as_bytes())
            .unwrap()
            .is_none()
    );
}
#[test]
fn included_rejected_execution_and_changed_terms_cannot_produce_mobile_receipt() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let (native, intent) = certified_payment(true);
    let receiver = open_receiver(&native, &intent);
    for proof in [native.genesis_proof(), native.latest()] {
        assert!(
            receiver
                .verify_next(&norito::encode_canonical(proof).unwrap())
                .failure
                .is_none()
        );
    }
    let evidence = current_evidence(&receiver.state.lock().unwrap());
    let outcome = receiver.receipt(&evidence);
    assert!(outcome.receipt.is_none());
    assert_eq!(outcome.kind(), Some("receipt_verification_failed"));
    let (native, mut changed) = certified_payment(false);
    changed.metadata.insert(
        "changed_reference".parse().unwrap(),
        iroha_primitives::json::Json::new("changed"),
    );
    let expected_changed = open_receiver(&native, &changed);
    for proof in [native.genesis_proof(), native.latest()] {
        assert!(
            expected_changed
                .verify_next(&norito::encode_canonical(proof).unwrap())
                .failure
                .is_none()
        );
    }
    let original_evidence = current_evidence(&expected_changed.state.lock().unwrap());
    let refused = expected_changed.receipt(&original_evidence);
    assert!(refused.receipt.is_none());
    assert_eq!(refused.kind(), Some("receipt_verification_failed"));
}
#[test]
fn original_receiver_local_refusal_survives_closed_category_projection() {
    let frame = norito::encode_canonical(&vec![1_u8; 32]).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let attempt = norito::with_decode_limits_scope(limits, || {
        norito::core::classify_decode_attempt(|| norito::decode_canonical::<Vec<u8>>(&frame))
    })
    .unwrap_err();
    let original = attempt.local_refusal().unwrap();
    let source = ReceiverFailure::Finality(attempt.into());
    assert_eq!(source.kind(), "local_unavailable");
    let ReceiverFailure::Finality(FinalityReadError::DecodeResource(retained)) = source else {
        panic!("source erased")
    };
    assert_eq!(retained.local_refusal(), Some(original));
    assert_eq!(
        norito::decode_canonical::<Vec<u8>>(&frame).unwrap(),
        vec![1_u8; 32]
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
fn native_linked_return_handles_keep_original_success_and_refuse_changed_terms() {
    use crate::native_payment_ffi::{self as bridge, registry::Owner};
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
    let (mut native, intent) = certified_payment(false);
    let original_proof = native.latest().clone();
    let receiver = open_receiver(&native, &intent);
    for proof in [native.genesis_proof(), native.latest()] {
        assert!(
            receiver
                .verify_next(&norito::encode_canonical(proof).unwrap())
                .failure
                .is_none()
        );
    }
    let evidence = current_evidence(&receiver.state.lock().unwrap());
    let original = receiver
        .receipt(&evidence)
        .receipt
        .as_ref()
        .unwrap()
        .clone();
    let fees = json::to_vec(&FeePaymentIntent::authority(Vec::new(), None)).unwrap();
    let request = bridge::context::full_return_request(&original, b"100", &fees).unwrap();
    let invalid_fees = FeePaymentIntent::sponsor(
        iroha_data_model::nexus::FeeSponsorProgramId::new(
            request.settlement_id().owner().clone(),
            "sponsor".parse().unwrap(),
        ),
        0,
        Vec::new(),
        None,
    );
    let refusal = bridge::context::full_return_request(
        &original,
        b"100",
        &json::to_vec(&invalid_fees).unwrap(),
    )
    .unwrap_err();
    assert_eq!(bridge::context_code(&refusal), bridge::INVALID);
    let original_id = bridge::insert(Owner::Receipt(original.clone())).unwrap();
    let root = tempfile::tempdir().unwrap();
    let key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    let config = json::to_vec(&norito::json!({
        "network_id": (native.network_id()), "chain_id": (native.chain_id()),
        "authority": (AccountId::new(key.public_key().clone()).to_string()),
        "account_chain_discriminant": 753, "torii_url": "http://127.0.0.1:1/", "signing_algorithm": "ed25519",
        "journals": (root.path().join("journals").to_str().unwrap()),
        "finality_checkpoints": (root.path().join("checkpoints").to_str().unwrap()),
        "allocation_budget_bytes": (128*1024*1024_u32), "retained_decisions": 3,
        "max_accepted_calls": 1, "max_blocking_workers": 1,
    })).unwrap();
    let session_id = bridge::session_open(
        &config,
        &native.genesis().encode_wire().unwrap(),
        pins_json(&native).as_bytes(),
        &key.private_key().to_bytes().1,
        b"",
        &[21; 32],
    )
    .unwrap();
    let operation_id = bridge::full_return_create(session_id, original_id, b"100", &fees).unwrap();
    let review = bridge::operation_return_terms(operation_id).unwrap();
    let review_json: norito::json::Value =
        norito::json::from_slice(bridge::bytes(review).unwrap().as_ref()).unwrap();
    assert_eq!(
        review_json["intent"],
        json::to_value(request.payment().intent()).unwrap()
    );
    assert_eq!(
        review_json["fee_payment"],
        json::to_value(request.payment().fee_payment()).unwrap()
    );
    assert_eq!(review_json["link"], json::to_value(request.link()).unwrap());
    let identity_bytes = bridge::operation_id(operation_id).unwrap();
    let second_operation =
        bridge::full_return_create(session_id, original_id, b"100", &fees).unwrap();
    let second_identity = bridge::operation_id(second_operation).unwrap();
    assert_eq!(
        bridge::bytes(identity_bytes).unwrap().as_ref(),
        bridge::bytes(second_identity).unwrap().as_ref()
    );
    let owner = bridge::operation(operation_id).unwrap();
    let bridge::context::OperationKind::FullReturn(bound) = &owner.original else {
        panic!("full return must retain the linked SDK operation")
    };
    assert_eq!(
        bound.request().original().transaction_hash(),
        original.original.transaction_hash()
    );
    assert_eq!(bound.request().link(), request.link());
    assert_eq!(
        bound.request().payment().intent(),
        request.payment().intent()
    );
    assert_eq!(
        bound.request().payment().fee_payment(),
        request.payment().fee_payment()
    );
    assert_eq!(bound.settlement_id(), request.settlement_id());
    assert_eq!(
        bridge::bytes(identity_bytes).unwrap().as_ref(),
        bound.id().to_hex().as_bytes()
    );

    // Changing only the expiry keeps the same business reference, but it must
    // select a different signed workflow and a separate finality record.
    let changed = bridge::full_return_create(session_id, original_id, b"101", &fees).unwrap();
    let changed_owner = bridge::operation(changed).unwrap();
    let bridge::context::OperationKind::FullReturn(revised) = &changed_owner.original else {
        panic!("changed expiry lost the linked SDK operation")
    };
    assert_eq!(revised.settlement_id(), bound.settlement_id());
    assert_ne!(
        revised.request().payment().intent(),
        bound.request().payment().intent()
    );
    assert_ne!(revised.id(), bound.id());
    assert_eq!(
        root.path().join("checkpoints").read_dir().unwrap().count(),
        2
    );
    assert!(
        owner
            .session
            .storage
            .load(&owner.original.id())
            .unwrap()
            .is_none()
    );
    let run = br#"{"observation_timeout_ms":1000,"poll_interval_ms":10,"max_finality_proof_reads":3,"retransmit_identical_bytes":false,"retry_rejected_step":false}"#;
    let call = bridge::start(operation_id, 2, run).unwrap();
    bridge::call_cancel(call).unwrap();
    let cancelled = bridge::call_wait(call).unwrap();
    assert_eq!(bridge::outcome_linked_return(cancelled).unwrap(), 0);
    assert_eq!(bridge::outcome_receipt(cancelled).unwrap(), 0);
    for (id, kind) in [
        (session_id, 0),
        (operation_id, 1),
        (second_operation, 1),
        (changed, 1),
        (review, 7),
        (identity_bytes, 7),
        (second_identity, 7),
        (call, 2),
        (cancelled, 3),
    ] {
        bridge::close(id, kind).unwrap();
    }
    append_exact_return(&mut native, request.payment().intent());
    let reverse_receiver = open_receiver(&native, request.payment().intent());
    for proof in [native.genesis_proof(), &original_proof, native.latest()] {
        assert!(
            reverse_receiver
                .verify_next(&norito::encode_canonical(proof).unwrap())
                .failure
                .is_none()
        );
    }
    let evidence = current_evidence(&reverse_receiver.state.lock().unwrap());
    let reverse = reverse_receiver
        .receipt(&evidence)
        .receipt
        .as_ref()
        .unwrap()
        .clone();
    let reverse_id = bridge::insert(Owner::Receipt(reverse.clone())).unwrap();
    let linked_id = bridge::full_return_verify(original_id, reverse_id, b"100", &fees).unwrap();
    // The caller's wait must move the shared, verified pair without copying either proof.
    let linked = bridge::linked_return(linked_id).unwrap();
    let recovered = bridge::runtime::Recovery::FullReturn {
        receipt: Some(Arc::clone(&linked.original)),
        carrier: None,
    };
    let outcome = bridge::outcomes::wait_recovered(owner, recovered);
    assert!(outcome.failure.is_none());
    assert!(outcome.carrier.is_none());
    assert!(Arc::ptr_eq(
        &outcome.linked_return.as_ref().unwrap().original,
        &linked.original
    ));
    assert_eq!(
        outcome
            .receipt
            .as_ref()
            .unwrap()
            .original
            .transaction_hash(),
        reverse.original.transaction_hash()
    );
    let original_copy = bridge::linked_return_receipt(linked_id, true).unwrap();
    let reverse_copy = bridge::linked_return_receipt(linked_id, false).unwrap();
    assert_eq!(
        bridge::receipt(original_copy)
            .unwrap()
            .original
            .transaction_hash(),
        original.original.transaction_hash()
    );
    assert_eq!(
        bridge::receipt(reverse_copy)
            .unwrap()
            .original
            .transaction_hash(),
        reverse.original.transaction_hash()
    );
    let link = bridge::linked_return_link(linked_id).unwrap();
    assert!(bridge::bytes(link).unwrap().as_ref().starts_with(b"{"));
    let changed = bridge::full_return_verify(original_id, reverse_id, b"101", &fees).unwrap_err();
    assert_eq!(bridge::code(&changed), bridge::INVALID);
    assert!(bridge::full_return_verify(original_id, original_id, b"100", &fees).is_err());
    assert!(bridge::close(linked_id, 4).is_err());
    bridge::close(linked_id, 8).unwrap();
    assert!(bridge::linked_return_receipt(linked_id, true).is_err());
    assert_eq!(
        bridge::receipt(original_id)
            .unwrap()
            .original
            .transaction_hash(),
        original.original.transaction_hash()
    );
    for id in [original_id, reverse_id, original_copy, reverse_copy] {
        bridge::close(id, 4).unwrap();
    }
    bridge::close(link, 7).unwrap();
}
