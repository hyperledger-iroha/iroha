//! Public SDK boundary evidence: genuine QCs over synthetic execution, never network qualification.
use super::*;
use std::{fs::OpenOptions, io::Write, path::Path};

fn observation(
    native: &NativeFinalityFixture,
    intent: &SettleAtomic,
    proofs: &[String],
    state: &ReceiptVerifierState,
) -> json::Value {
    let movements = intent.movements.resolve().unwrap();
    norito::json!({
        "genesis_hex": (hex::encode(native.genesis().encode_wire().unwrap())),
        "pins_json": (pins_json(native)),
        "intent_json": (json::to_json(intent).unwrap()),
        "proofs_hex": (proofs.to_vec()),
        "evidence_hex": (hex::encode(current_evidence(state))),
        "destination": (movements.as_slice()[0].destination.to_string()),
    })
}

/// Export only public inputs. The optional path is a test-driver output, never runtime configuration.
fn publish_original(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    assert!(path.is_absolute());
    let parent = path.parent().unwrap();
    assert_eq!(parent.canonicalize().unwrap(), parent);
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[test]
fn current_native_boundary_fixture_authenticates_success_rejection_and_linked_return() {
    let _guard = ChainDiscriminantGuard::enter(DISCRIMINANT);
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
    let mut proofs = Vec::new();
    for proof in [native.genesis_proof(), native.latest()] {
        let wire = norito::encode_canonical(proof).unwrap();
        verify_next_original(&mut state, &wire).unwrap();
        proofs.push(hex::encode(wire));
    }
    let original = verify_receipt_original(
        &state,
        &intent,
        None,
        &current_evidence(&state),
        DISCRIMINANT,
    )
    .unwrap();
    let applied = observation(&native, &intent, &proofs, &state);
    let fee = json::to_json(&FeePaymentIntent::authority(Vec::new(), None)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    let mut config = options(root.path(), &native);
    config.authority = AccountId::new(key.public_key().clone()).to_string();
    config.private_key = input(key.private_key().to_bytes().1);
    let session = open_session_original(
        config,
        input(native.genesis().encode_wire().unwrap()),
        pins_json(&native),
    )
    .unwrap();
    let operation = session
        .full_return(&original, "100".into(), fee.clone())
        .unwrap();
    let PaymentOperation::FullReturn(owner) = &operation.operation else {
        panic!("wrong owner")
    };
    let reverse_intent = owner.request().payment().intent().clone();
    append_exact_return(&mut native, &reverse_intent);
    let proof = norito::encode_canonical(native.latest()).unwrap();
    verify_next_original(&mut state, &proof).unwrap();
    proofs.push(hex::encode(proof));
    let reverse = verify_receipt_original(
        &state,
        &reverse_intent,
        None,
        &current_evidence(&state),
        DISCRIMINANT,
    )
    .unwrap();
    let linked =
        verify_full_return_original(&original, &reverse, "100".into(), fee.clone()).unwrap();
    assert!(linked.failure.is_none() && linked.linked_return.is_some());
    let returned = observation(&native, &reverse_intent, &proofs, &state);
    let (rejected_native, rejected_intent) = certified_payment(true);
    let receiver = open_native_payment_receipt_verifier_v1(
        input(rejected_native.genesis().encode_wire().unwrap()),
        pins_json(&rejected_native),
        json::to_json(&rejected_intent).unwrap(),
        None,
        DISCRIMINANT,
        128 * 1024 * 1024,
    )
    .unwrap();
    let mut rejected_state = receiver.state.lock().unwrap();
    let mut rejected_proofs = Vec::new();
    for proof in [rejected_native.genesis_proof(), rejected_native.latest()] {
        let wire = norito::encode_canonical(proof).unwrap();
        verify_next_original(&mut rejected_state, &wire).unwrap();
        rejected_proofs.push(hex::encode(wire));
    }
    assert!(
        verify_receipt_original(
            &rejected_state,
            &rejected_intent,
            None,
            &current_evidence(&rejected_state),
            DISCRIMINANT
        )
        .is_err()
    );
    let rejected = observation(
        &rejected_native,
        &rejected_intent,
        &rejected_proofs,
        &rejected_state,
    );
    let fixture = norito::json!({
        "schema": "iroha.payment-sdk-boundary.v1",
        "scope": "genuine QCs over synthetic execution; no network qualification",
        "discriminant": DISCRIMINANT, "applied": applied, "reverse": returned,
        "rejected": rejected, "fee_json": fee, "expiry": "100",
        "original_transaction": (original.transaction_hash()),
        "reverse_transaction": (reverse.transaction_hash()),
        "link_json": (json::to_json(owner.request().link()).unwrap()),
    });
    let encoded = json::to_json(&fixture).unwrap();
    let output = root
        .path()
        .canonicalize()
        .unwrap()
        .join("public-boundary.json");
    publish_original(&output, encoded.as_bytes()).unwrap();
    let reopened: json::Value = json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(reopened, fixture);
    assert_eq!(
        publish_original(&output, encoded.as_bytes())
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(&output).unwrap(), encoded.as_bytes());
    if let Some(output) = std::env::var_os("IROHA_PAYMENT_SDK_FIXTURE_OUTPUT") {
        publish_original(Path::new(&output), encoded.as_bytes()).unwrap();
    }
}
