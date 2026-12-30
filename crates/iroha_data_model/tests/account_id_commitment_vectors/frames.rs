//! Cross-SDK address and signing examples captured with the production Norito codec.

use std::{num::NonZeroU64, time::Duration};

use iroha_data_model::{
    query::{QueryRequest, SignedQuery, SingularQueryBox, executor::FindExecutorDataModel},
    transaction::signed::{
        SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
        compute_sealed_transaction_commitment,
    },
};
use iroha_version::codec::{DecodeVersioned as _, EncodeVersioned as _};
use norito::codec::Encode as _;

use super::*;

fn account_frame(account: &AccountId) -> String {
    // The account payload is the byte string, including its count, even for a protocol ID.
    assert_eq!(
        account.encode(),
        account.id_bytes().as_bytes().to_vec().encode()
    );
    let bytes = norito::to_bytes(account).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<AccountId>(&bytes).unwrap(),
        *account
    );
    hex::encode(bytes)
}

fn signed_frames() -> Value {
    let key = KeyPair::try_from_seed(vec![12; 32], Algorithm::Ed25519).unwrap();
    let id = AccountId::new(key.public_key().clone());
    let network = test_network();
    let mut builder = TransactionBuilder::new(
        network,
        id.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(1_000_000));
    let tx = builder.sign(key.private_key());
    let query = QueryRequest::Singular(SingularQueryBox::FindExecutorDataModel(
        FindExecutorDataModel,
    ))
    .with_authority(
        network,
        id.clone(),
        1_000_000,
        NonZeroU64::new(10_000).unwrap(),
        [0x5a; 32],
    )
    .try_sign(&key)
    .unwrap();
    let commitment = compute_sealed_transaction_commitment(&network, &tx, [0xa5; 32], 42);
    let sealed = SignedSealedTransactionCommitment::sign(
        SealedTransactionCommitmentPayload::new(
            network,
            id.clone(),
            commitment,
            10,
            42,
            NonZeroU64::new(7),
        ),
        key.private_key(),
    );
    let tx_bytes = tx.encode_versioned();
    let query_bytes = query.encode_versioned();
    let sealed_bytes = norito::to_bytes(&sealed).unwrap();
    SignedTransaction::decode_all_versioned(&tx_bytes)
        .unwrap()
        .verify_signature()
        .unwrap();
    SignedQuery::decode_all_versioned(&query_bytes)
        .unwrap()
        .verify_signature()
        .unwrap();
    norito::decode_from_bytes::<SignedSealedTransactionCommitment>(&sealed_bytes)
        .unwrap()
        .verify_signature()
        .unwrap();
    norito::json!({
        "authority_i105": (id.id_bytes().to_i105(SORA)),
        "signed_transaction_versioned_hex": (hex::encode(tx_bytes)),
        "signed_query_versioned_hex": (hex::encode(query_bytes)),
        "sealed_commitment_frame_hex": (hex::encode(sealed_bytes))
    })
}

fn address_vectors() -> Value {
    // Retain the five independently chosen controllers and the SDK case names.
    // Read only the public-key fields. Never decode a predecessor address.
    let inputs = read_fixture("address_vectors.json");
    let cases = field(&inputs, "cases");
    let mut ids = Vec::new();
    let mut positive = Vec::new();
    for entry in list(cases, "positive") {
        let controller = field(entry, "controller");
        let key = |value: &Value| {
            assert_eq!(text(value, "curve"), "ed25519");
            PublicKey::from_bytes(Algorithm::Ed25519, &hex_bytes(value, "public_key_hex")).unwrap()
        };
        let controller = match text(controller, "kind") {
            "single" => AccountController::single(key(controller)),
            "multisig" => {
                let members = list(controller, "members")
                    .iter()
                    .map(|m| {
                        MultisigMember::new(key(m), u16::try_from(number(m, "weight")).unwrap())
                            .unwrap()
                    })
                    .collect();
                AccountController::multisig(
                    MultisigPolicy::new(
                        u16::try_from(number(controller, "threshold")).unwrap(),
                        members,
                    )
                    .unwrap(),
                )
            }
            _ => panic!("unexpected controller"),
        };
        let account = controller.account_id().unwrap();
        let id = *account.id_bytes();
        ids.push(id);
        let mut value = entry.clone();
        assert_eq!(id.as_bytes().len(), 50);
        value.as_object_mut().unwrap().insert(
            "encodings".into(),
            norito::json!({
                "canonical_hex": (id.to_canonical_hex()),
                "i105": {"prefix": SORA, "string": (id.to_i105(SORA))},
                "account_id_frame_hex": (account_frame(&account))
            }),
        );
        positive.push(value);
    }
    let mut negative = list(cases, "negative").to_vec();
    for entry in &mut negative {
        let mut literal = ids[0].to_i105(SORA);
        let input = match text(entry, "case_id") {
            "i105-prefix-mismatch" => ids[0].to_i105(SORA + 1),
            "i105-invalid-character" => {
                literal.pop();
                literal.push('0');
                literal
            }
            "i105-checksum-mismatch" | "i105-checksum-mismatch-default-sentinel" => {
                let last = literal.pop().unwrap();
                literal.push(if last == '1' { '2' } else { '1' });
                literal
            }
            "canonical-invalid-hex" => format!("{}zz", &ids[0].to_canonical_hex()[..100]),
            "canonical-trailing-bytes" => format!("{}00", ids[0].to_canonical_hex()),
            "canonical-multisig-truncated" => ids[2].to_canonical_hex()[..100].to_owned(),
            other => panic!("unexpected negative case {other}"),
        };
        entry
            .as_object_mut()
            .unwrap()
            .insert("input".into(), Value::String(input));
    }
    let root = vectors();
    let mut frames = Vec::new();
    for entry in list(&root, "positive") {
        let account = AccountId::from_id_bytes(id_of(entry));
        let witness = if text(entry, "class") == "protocol" {
            None
        } else {
            let witness = witness_of(entry);
            assert_eq!(witness.commitment_id_bytes().unwrap(), *account.id_bytes());
            Some(hex::encode(norito::to_bytes(&witness).unwrap()))
        };
        frames.push(norito::json!({
            "case_id": (text(entry, "case_id")),
            "account_id_frame_hex": (account_frame(&account)),
            "authority_witness_frame_hex": witness
        }));
    }
    let mut refusals = Vec::new();
    for entry in list(&root, "negative") {
        let admission = if text(entry, "layer") == "admission" {
            entry
        } else if let Some(admission) = entry.get("admission") {
            admission
        } else {
            continue;
        };
        let witness = admission_witness(&root, field(admission, "witness"));
        let bytes = norito::to_bytes(&witness).unwrap();
        assert_eq!(
            norito::decode_from_bytes::<AuthorityWitness>(&bytes).unwrap(),
            witness
        );
        refusals.push(norito::json!({
            "case_id": (text(admission, "case_id")),
            "expected_step": (text(admission, "expected_step")),
            "authority_witness_frame_hex": (hex::encode(bytes))
        }));
    }
    norito::json!({
        "format_version": 2,
        "default_network_prefix": SORA,
        "cases": {"positive": positive, "negative": negative},
        "commitment_frames": frames,
        "refused_witness_frames": refusals,
        "signed_frames": (signed_frames())
    })
}

#[test]
fn address_frames_match_the_rust_codec() {
    assert_eq!(read_fixture("address_vectors.json"), address_vectors());
}

#[test]
#[ignore = "writes the SDK fixture from the current Rust codec"]
fn regenerate_address_frames() {
    let output =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/account/address_vectors.json");
    let json = norito::json::to_string_pretty(&address_vectors()).unwrap();
    std::fs::write(output, format!("{json}\n")).unwrap();
}
