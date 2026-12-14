//! Exact linked full and partial return controls with independent native certificates.

use super::*;
use crate::workflow::file_test::FILE_TESTS;
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    block::{BlockSignatures, builder::BlockBuilder},
    query::CommittedTransaction,
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::{FeeChargeKind, FeeChargeLimit, TransactionBuilder},
};
use std::time::Duration;

fn evidence(block: &iroha_data_model::block::SignedBlock) -> CommittedTransaction {
    let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
    let (index, _) = block.network_output_at(0).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(0).unwrap(),
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    }
}
fn original() -> (NativeFinalityFixture, VerifiedPaymentReceipt) {
    let (native, intent, transaction) =
        super::super::verified_payment::payment_operation_fixture_for_testing(false);
    let verified = native
        .verifier()
        .verify_retained_decision(native.latest())
        .unwrap();
    let receipt = VerifiedPaymentReceipt::verify(
        &verified,
        native.network_id(),
        transaction.hash(),
        &intent,
        evidence(verified.block()),
    )
    .unwrap();
    (native, receipt)
}
fn return_fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap(),
            Quantity::one(),
        )],
        None,
    )
}

fn certified_reverse(
    native: &mut NativeFinalityFixture,
    intent: &SettleAtomic,
    rejected: bool,
) -> Result<VerifiedPaymentReceipt, super::super::PaymentReceiptVerificationError> {
    certified_carrier(native, intent, rejected, 42)
}

fn certified_carrier(
    native: &mut NativeFinalityFixture,
    intent: &SettleAtomic,
    rejected: bool,
    signer: u8,
) -> Result<VerifiedPaymentReceipt, super::super::PaymentReceiptVerificationError> {
    let key = KeyPair::from_seed(vec![signer; 32], Algorithm::Ed25519);
    let header = native.next_header();
    let mut builder = TransactionBuilder::new(
        native.network_id(),
        iroha_data_model::account::AccountId::new(key.public_key().clone()),
        return_fee(),
    )
    .with_instructions([iroha_data_model::isi::SettlementInstructionBox::Atomic(
        intent.clone(),
    )]);
    builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let transaction = builder.sign(key.private_key());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(transaction.clone());
    let mut block = builder.build(BlockSignatures::default());
    super::super::verified_payment::install_payment_output_for_testing(
        &mut block,
        &transaction,
        rejected,
        1,
    );
    let proof = native.certify(block);
    let verified = native.verifier().verify_retained_decision(&proof).unwrap();
    VerifiedPaymentReceipt::verify(
        &verified,
        native.network_id(),
        transaction.hash(),
        intent,
        evidence(verified.block()),
    )
}
fn request(original: VerifiedPaymentReceipt) -> NativePaymentFullReturnRequest {
    NativePaymentFullReturnRequest::new(original, NonZeroU64::new(100).unwrap(), return_fee())
        .unwrap()
}
#[test]
fn native_payment_full_return_identity_is_canonical_and_original_stays_successful() {
    let _files = FILE_TESTS.blocking_acquire().unwrap();
    let (mut native, original) = original();
    let original_receipt = original.settlement().clone();
    let first = request(original.clone());
    let independent = request(original.clone());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("returns");
    first.open_finality(&path, &[7; 32]).unwrap();
    independent
        .payment()
        .open_finality(&path, &[7; 32])
        .unwrap();
    assert_eq!(path.read_dir().unwrap().count(), 1);
    let link_json = norito::json::to_json(first.link()).unwrap();
    assert_eq!(
        norito::json::from_str::<NativePaymentReturnLink>(&link_json).unwrap(),
        *first.link()
    );
    let wire: norito::json::Value = norito::json::from_json(&link_json).unwrap();
    let expected_network: norito::json::Value =
        norito::json::from_json(&norito::json::to_json(&original.network()).unwrap()).unwrap();
    assert_eq!(wire.get("original_network"), Some(&expected_network));
    assert!(wire.get("network").is_none());
    assert!(
        norito::json::from_str::<NativePaymentReturnLink>(
            &link_json.replace("\"original_network\":", "\"network\":")
        )
        .is_err(),
        "the signed metadata has one field name, with no Rust-name alias"
    );
    assert_eq!(first.settlement_id(), independent.settlement_id());
    assert_eq!(first.payment().intent(), independent.payment().intent());
    let original_move = match &original.settlement().details {
        SettlementDetails::Atomic(details) => &details.movements.as_slice()[0],
        _ => unreachable!(),
    };
    assert_eq!(
        first.settlement_id().owner(),
        original_move.destination.account()
    );
    let reverse = certified_reverse(&mut native, first.payment().intent(), false).unwrap();
    let linked = first.verify_return(reverse.clone()).unwrap();
    independent.verify_return(reverse).unwrap();
    assert_eq!(linked.original().settlement(), &original_receipt);
    assert_eq!(
        linked.original().transaction_hash(),
        original.transaction_hash()
    );
    assert_ne!(
        linked.reverse().transaction_hash(),
        original.transaction_hash()
    );
    assert!(linked.original().evidence().result().is_ok());
    assert!(linked.reverse().evidence().result().is_ok());
}
#[test]
fn native_payment_full_return_rejects_changed_link_amount_and_bucket() {
    for change in 0..3 {
        let (mut native, original) = original();
        let expected = request(original);
        let mut intent = expected.payment().intent().clone();
        if change == 0 {
            intent.metadata = Metadata::default();
        } else {
            let details = intent.movements.resolve().unwrap();
            let movement = &details.as_slice()[0];
            intent.movements =
                AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                    source: movement.source.clone(),
                    recipient: if change == 2 {
                        iroha_data_model::account::AccountId::new(
                            KeyPair::from_seed(vec![49; 32], Algorithm::Ed25519)
                                .public_key()
                                .clone(),
                        )
                    } else {
                        movement.destination.account().clone()
                    },
                    quantity: if change == 1 {
                        1_u32.into()
                    } else {
                        movement.quantity.clone()
                    },
                }])
                .unwrap();
        }
        let reverse = certified_reverse(&mut native, &intent, false).unwrap();
        assert!(expected.verify_return(reverse).is_err());
    }
}
#[test]
fn native_payment_full_return_requires_independently_successful_reverse_execution() {
    let (mut native, original) = original();
    let expected = request(original);
    assert!(certified_reverse(&mut native, expected.payment().intent(), true).is_err());
    assert!(expected.verify_return(expected.original().clone()).is_err());
}

fn partial(
    original: VerifiedPaymentReceipt,
    part: u64,
    amount: u32,
) -> Result<NativePaymentPartialReturnRequest, NativePaymentError> {
    NativePaymentPartialReturnRequest::new(
        original,
        NonZeroU64::new(part).unwrap(),
        amount.into(),
        NonZeroU64::new(100).unwrap(),
        return_fee(),
    )
}

#[test]
fn shared_session_keeps_full_and_partial_return_workflows_distinct() {
    use crate::{
        client::{NativePaymentSession, evidence_http_tests::client_with_base_url},
        workflow::FileWorkflowStorage,
    };
    use std::num::NonZeroUsize;

    let _files = FILE_TESTS.blocking_acquire().unwrap();
    let (native, original) = original();
    let full = request(original.clone());
    let part = partial(original, 1, 100_000).unwrap();
    let mut client = client_with_base_url("http://mock.local/".parse().unwrap());
    client.chain = native.chain_id().parse().unwrap();
    client.network_id = native.network_id();
    client.key_pair = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    client.account = full.settlement_id().owner().clone();
    let account = client.account_client().unwrap();
    let session =
        NativePaymentSession::new(native.verifier(), NonZeroUsize::new(3).unwrap()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let storage =
        Arc::new(FileWorkflowStorage::open_or_create(root.path().join("journals")).unwrap());
    let path = root.path().join("returns");
    let full_finality = full.open_finality(&path, &[7; 32]).unwrap();
    let part_finality = part.open_finality(&path, &[7; 32]).unwrap();
    let full_op = account
        .native_payment_return_with_session(full, storage.clone(), full_finality, session.clone())
        .unwrap();
    let expected = account.native_payment_workflow_id(part.payment()).unwrap();
    let part_op = account
        .native_payment_return_with_session(part, storage, part_finality, session)
        .unwrap();
    assert_eq!(part_op.id(), expected);
    assert_ne!(part_op.id(), full_op.id());
    assert_eq!(part_op.request().link(), full_op.request().link());
    assert_ne!(part_op.settlement_id(), full_op.settlement_id());
    assert_eq!(path.read_dir().unwrap().count(), 2);
}

#[test]
fn native_payment_partial_return_requires_an_exact_part_amount_and_paid_reverse() {
    let (mut native, original) = original();
    for invalid in [0, 250_000, 250_001] {
        assert!(partial(original.clone(), 1, invalid).is_err());
    }
    let first = partial(original.clone(), 1, 100_000).unwrap();
    let changed = partial(original.clone(), 1, 99_999).unwrap();
    let next = partial(original.clone(), 2, 100_000).unwrap();
    let full = request(original.clone());
    assert_eq!(first.settlement_id(), changed.settlement_id());
    assert_ne!(first.settlement_id(), next.settlement_id());
    assert_ne!(first.settlement_id(), full.settlement_id());
    let intent = first.payment().intent();
    let (name, metadata) = intent.metadata.iter().next().unwrap();
    assert_eq!(name.as_ref(), "native_payment_partial_return");
    let signed = metadata
        .try_into_any_norito::<NativePaymentPartialReturnLink>()
        .unwrap();
    assert_eq!(signed.original, *first.link());
    assert_eq!(signed.part.get(), 1);
    let reverse = certified_reverse(&mut native, intent, false).unwrap();
    assert!(changed.verify_return(reverse.clone()).is_err());
    assert!(next.verify_return(reverse.clone()).is_err());
    assert!(full.verify_return(reverse.clone()).is_err());
    let linked = first.verify_return(reverse).unwrap();
    assert_eq!(linked.original().settlement(), original.settlement());
    assert_eq!(
        linked.reverse().nexus_fee_receipt().unwrap().fee_amount,
        Quantity::one()
    );
    assert_eq!(
        linked
            .reverse()
            .settlement()
            .details
            .movements()
            .next()
            .unwrap()
            .quantity,
        100_000_u32.into()
    );
    assert!(certified_reverse(&mut native, next.payment().intent(), true).is_err());
}

#[test]
fn native_payment_returns_refuse_reverse_and_delegated_originals() {
    let (mut native, payment) = original();
    let full = request(payment.clone());
    let part = partial(payment, 1, 100_000).unwrap();
    for reverse in [full.payment().intent(), part.payment().intent()] {
        let linked = certified_reverse(&mut native, reverse, false).unwrap();
        assert!(partial(linked.clone(), 1, 100).is_err());
        assert!(
            NativePaymentFullReturnRequest::new(
                linked,
                NonZeroU64::new(100).unwrap(),
                return_fee(),
            )
            .is_err()
        );
    }
    let mut delegated = full.payment().intent().clone();
    delegated.metadata = Metadata::default();
    let delegated = certified_carrier(&mut native, &delegated, false, 49).unwrap();
    assert!(partial(delegated, 2, 50_000).is_err());
}

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/sdk/native_payment_v1.json"
);

// Rust owns every Norito preimage. Consumers independently reproduce the hashes and
// payment effects. These synthetic certified outputs do not establish World execution.
fn effect_vector(intent: &SettleAtomic, receipt: &VerifiedPaymentReceipt) -> norito::json::Value {
    let movement = receipt.settlement().details.movements().next().unwrap();
    let fee = receipt.nexus_fee_receipt().unwrap();
    assert_eq!(movement.source.scope(), &AssetBalanceScope::Global);
    assert_eq!(movement.destination.scope(), &AssetBalanceScope::Global);
    assert_eq!(fee.source_id, *receipt.transaction_hash().as_ref());
    assert_eq!(fee.fee_amount, Quantity::one());
    assert_eq!(
        fee.settlement,
        iroha_data_model::block::consensus::NexusFeeSettlementV1::Burn
    );
    norito::json!({
        "network": (hex::encode(receipt.network().as_bytes())),
        "transaction": (hex::encode(receipt.transaction_hash().as_ref())),
        "reference": (receipt.settlement_id().reference().to_string()),
        "source": (movement.source.account().to_string()),
        "recipient": (movement.destination.account().to_string()),
        "asset": (movement.source.definition().to_string()),
        "scope": "Global",
        "quantity": (movement.quantity.to_string()),
        "fee_asset": (fee.fee_asset_id.to_string()),
        "burn": (fee.fee_amount.to_string()),
        "intent_frame_hex": (hex::encode(norito::encode_canonical(intent).unwrap())),
        "intent_hash": (hex::encode(intent.intent_hash().unwrap().as_ref())),
        "receipt_frame_hex": (hex::encode(norito::encode_canonical(receipt.settlement()).unwrap())),
        "fee_frame_hex": (hex::encode(norito::encode_canonical(fee).unwrap()))
    })
}

fn return_vector(
    native: &mut NativeFinalityFixture,
    request: NativePaymentReturnRequest,
    part: Option<NonZeroU64>,
) -> norito::json::Value {
    let link = request.link();
    let id = link.original_settlement_id.clone();
    let identity = if let Some(part) = part {
        norito::encode_canonical(&(link.network, id, link.original_transaction, part))
    } else {
        norito::encode_canonical(&(link.network, id, link.original_transaction))
    }
    .unwrap();
    let intent = request.payment().intent();
    let reverse = certified_reverse(native, intent, false).unwrap();
    let checked = request.verify_return(reverse).unwrap();
    norito::json!({
        "part": (part.map(NonZeroU64::get)),
        "identity_frame_hex": (hex::encode(identity)),
        "effect": (effect_vector(intent, checked.reverse()))
    })
}

fn payment_vectors() -> String {
    let (mut full_chain, payment) = original();
    let (mut partial_chain, same_payment) = original();
    assert_eq!(payment.transaction_hash(), same_payment.transaction_hash());
    let (_, intent, _) =
        super::super::verified_payment::payment_operation_fixture_for_testing(false);
    let full = return_vector(&mut full_chain, request(payment.clone()).into(), None);
    let mut parts = Vec::new();
    for (part, amount) in [(1, 150_000), (2, 100_000)] {
        let request = partial(same_payment.clone(), part, amount).unwrap();
        parts.push(return_vector(
            &mut partial_chain,
            request.into(),
            NonZeroU64::new(part),
        ));
    }
    let vectors = norito::json!({
        "version": 1,
        "payment": (effect_vector(&intent, &payment)),
        "full_return": full,
        "partial_returns": parts
    });
    format!("{}\n", norito::json::to_string_pretty(&vectors).unwrap())
}

#[test]
fn native_payment_sdk_vectors_bind_certified_effects_and_return_identities() {
    assert_eq!(std::fs::read_to_string(VECTORS).unwrap(), payment_vectors());
}

#[test]
#[ignore = "explicit regeneration of the shared native payment SDK vectors"]
fn write_native_payment_sdk_vectors() {
    std::fs::write(VECTORS, payment_vectors()).unwrap();
}
