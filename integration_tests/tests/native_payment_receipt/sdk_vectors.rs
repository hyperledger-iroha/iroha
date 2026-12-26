//! Canonical SDK vectors from two certified histories sharing the original payment.
//! The Rust SDK checks signed inputs and projections. JavaScript checks the wire identities.

use super::*;
use iroha::client::{NativePaymentPartialReturnRequest, NativePaymentReturnRequest};
use iroha_data_model::asset::AssetBalanceScope;

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../fixtures/sdk/native_payment_v1.json"
);

fn execute(
    chain: &mut CertifiedTestChain,
    trusted: &mut SumeragiFinalityVerifier,
    transaction: SignedTransaction,
    intent: &SettleAtomic,
) -> VerifiedPaymentReceipt {
    let hash = transaction.hash();
    assert_eq!(chain.commit(vec![transaction]), vec![true]);
    let block = trusted
        .verify(&build_proof(&chain.state().view(), chain.height()).unwrap())
        .unwrap();
    VerifiedPaymentReceipt::verify(
        &block,
        chain.network_id(),
        hash,
        intent,
        evidence(block.block(), 0),
    )
    .unwrap()
}

fn effect_vector(
    chain: &CertifiedTestChain,
    payment: &SettleAtomic,
    intent: &SettleAtomic,
    receipt: &VerifiedPaymentReceipt,
) -> norito::json::Value {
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
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .settlement_receipts()
            .get(receipt.settlement_id()),
        Some(receipt.settlement())
    );
    let (carrier, remaining) = allowance(chain, payment).unwrap();
    let header = chain.committed(chain.height()).block().header();
    assert_eq!(receipt.settlement().block_hash, header.hash());
    norito::json!({
        "original_transaction": (hex::encode(carrier.as_ref())),
        "remaining": (remaining.to_string()),
        "header_frame_hex": (hex::encode(norito::encode_canonical(&header).unwrap())),
        "evidence_frame_hex": (hex::encode(norito::encode_canonical(receipt.evidence()).unwrap())),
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
    chain: &mut CertifiedTestChain,
    trusted: &mut SumeragiFinalityVerifier,
    payment: &SettleAtomic,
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
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        recipient(),
        request.payment().fee_payment().clone(),
    )
    .with_instructions([intent.clone()]);
    builder.set_creation_time(Duration::from_millis(1_000 + chain.height()));
    let reverse = execute(
        chain,
        trusted,
        builder.sign(recipient_key().private_key()),
        intent,
    );
    let checked = request.verify_return(reverse).unwrap();
    assert_eq!(allowance(chain, intent), None);
    norito::json!({
        "part": (part.map(NonZeroU64::get)),
        "identity_frame_hex": (hex::encode(identity)),
        "effect": (effect_vector(chain, payment, intent, checked.reverse()))
    })
}

fn payment_vectors() -> String {
    let mut chain = CertifiedTestChain::start(config()).unwrap();
    let (wire, pins) = pinned_genesis(&chain);
    let mut trusted = verifier(&wire, &pins);
    trusted
        .verify(&build_proof(&chain.state().view(), 1).unwrap())
        .unwrap();
    let intent = intent(&chain);
    let tx = signed(&chain, &intent, 1_001);
    let original = execute(&mut chain, &mut trusted, tx, &intent);
    let payment = effect_vector(&chain, &intent, &intent, &original);
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    );

    // Fork by replaying the certified prefix, never by constructing an output.
    let mut split = CertifiedTestChain::start(config()).unwrap();
    split.replay_from(&chain).unwrap();
    assert_payment_replay(&chain, &split);
    let mut split_verifier = verifier(&wire, &pins);
    for height in 1..=2 {
        split_verifier
            .verify(&build_proof(&split.state().view(), height).unwrap())
            .unwrap();
    }
    let request = NativePaymentFullReturnRequest::new(
        original.clone(),
        NonZeroU64::new(3).unwrap(),
        fee.clone(),
    )
    .unwrap();
    let full = return_vector(&mut chain, &mut trusted, &intent, request.into(), None);
    let mut parts = Vec::new();
    for (number, amount) in [(1, 150_000_u32), (2, 100_000)] {
        let part = NonZeroU64::new(number).unwrap();
        let request = NativePaymentPartialReturnRequest::new(
            original.clone(),
            part,
            amount.into(),
            NonZeroU64::new(4).unwrap(),
            fee.clone(),
        )
        .unwrap();
        parts.push(return_vector(
            &mut split,
            &mut split_verifier,
            &intent,
            request.into(),
            Some(part),
        ));
    }
    for (history, fees) in [(&chain, 99_u32), (&split, 98)] {
        assert_eq!(
            allowance(history, &intent),
            Some((original.transaction_hash(), Quantity::zero()))
        );
        assert_eq!(balance(history, principal(), payer()), 1_000_000_u32.into());
        assert_eq!(balance(history, principal(), recipient()), Quantity::zero());
        assert_eq!(balance(history, fee_asset(), payer()), 99_u32.into());
        assert_eq!(balance(history, fee_asset(), recipient()), fees.into());
    }
    let vectors = norito::json!({
        "version": 1,
        "payment": payment,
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
