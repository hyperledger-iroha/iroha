//! Offline comparison of signed ordinary transfers against the Rust data model.
//!
//! Pass the published transfer_asset signed wire file. Each output line has seven
//! tab-separated columns in this order: label, signed V1 wire hex, bare payload
//! hex, canonical frame length, fee-metered bytes, signing digest hex and execution hash hex.
//! Pass --limbs after the path to include zero and the signed 64-bit boundary.
//! Generated cases use an intentionally public test seed and never leave this process
//! except as signed fixture bytes. No live state or clock input determines the output.

use std::{env, fmt::Write, fs, num::NonZeroU32, num::NonZeroU64, time::Duration};

use iroha_data_model::{
    Encode,
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    isi::Transfer,
    prelude::{AccountId, Algorithm, Hash, Json, KeyPair, Quantity},
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction, TransactionBuilder,
    },
};
use iroha_version::codec::DecodeVersioned;

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(text, "{b:02x}").unwrap();
    }
    text
}

fn inspect(label: &str, bytes: &[u8]) -> SignedTransaction {
    let tx = SignedTransaction::decode_all_versioned(bytes).expect("canonical V1 transaction");
    assert_eq!(tx.encode_wire_v1().unwrap(), bytes);
    tx.verify_signature()
        .expect("valid authority and signature");
    let payload = tx.payload().encode();
    let identities = tx.canonical_identities().unwrap();
    let entrypoint = tx.try_hash_as_entrypoint().unwrap();
    assert_eq!(Hash::from(identities.payload_hash), Hash::new(&payload));
    assert_eq!(identities.entrypoint.hash(), entrypoint);
    assert_eq!(identities.envelope_len + 1, bytes.len());
    assert_eq!(Hash::from(identities.envelope_hash), Hash::new(&bytes[1..]));
    // Signature bytes are outside the execution identity. Changing a
    // network byte changes that identity. Both envelopes remain decodable.
    let mut changed = bytes.to_vec();
    let first_signature = 14;
    assert_eq!(changed[first_signature - 1], 1);
    changed[first_signature] ^= 1;
    let bad_signature = SignedTransaction::decode_all_versioned(&changed).unwrap();
    assert_eq!(bad_signature.payload().encode(), payload);
    assert_eq!(bad_signature.try_hash_as_entrypoint().unwrap(), entrypoint);
    assert!(bad_signature.verify_signature().is_err());

    let first_payload = bytes.len() - 53 - payload.len();
    assert_eq!(
        &bytes[first_payload..first_payload + payload.len()],
        payload
    );
    assert_eq!(&payload[..6], &[37, 0, 0, 0, 0, 32]);
    changed.copy_from_slice(bytes);
    changed[first_payload + 6] ^= 1;
    let wrong_network = SignedTransaction::decode_all_versioned(&changed).unwrap();
    assert_ne!(wrong_network.try_hash_as_entrypoint().unwrap(), entrypoint);
    assert!(wrong_network.verify_signature().is_err());
    println!(
        "{label}\t{}\t{}\t{}\t{}\t{}\t{}",
        hex(bytes),
        hex(&payload),
        tx.canonical_frame_len().unwrap(),
        iroha_data_model::transaction::fee_metered_bytes(&tx).unwrap(),
        hex(identities.payload_hash.as_ref()),
        hex(entrypoint.as_ref()),
    );
    tx
}

struct Case {
    label: &'static str,
    amount: &'static str,
    nonce: Option<NonZeroU32>,
    replay: Option<(u64, u64)>,
    fees: bool,
    scope: AssetBalanceScope,
}

fn generate(original: &SignedTransaction, key: &KeyPair, case: Case) {
    // The UUID of the asset definition in transfer_asset.
    let id = AssetDefinitionId::from_uuid_bytes([
        0xa1, 0x58, 0x6b, 0x9b, 0xe1, 0x64, 0x4b, 0x04, 0x88, 0x9a, 0x88, 0xc0, 0x8e, 0x40, 0x15,
        0x44,
    ])
    .unwrap();
    let actor = AccountId::new(key.public_key().clone());
    let source = AssetId::with_scope(id.clone(), actor.clone(), case.scope);
    let transfer = Transfer::asset_quantity(
        source,
        case.amount.parse::<Quantity>().unwrap(),
        original.authority().clone(),
    );
    let fees = if case.fees {
        FeePaymentIntent::authority(
            vec![
                FeeChargeLimit::new(FeeChargeKind::Nexus, id.clone(), "1.25".parse().unwrap()),
                FeeChargeLimit::new(FeeChargeKind::PipelineGas, id, "0.005".parse().unwrap()),
            ],
            NonZeroU64::new(250_000),
        )
    } else {
        FeePaymentIntent::authority(Vec::new(), None)
    };
    let mut metadata = original.metadata().clone();
    if let Some((seq, expiry)) = case.replay {
        metadata.insert("tx_sequence".parse().unwrap(), Json::new(seq));
        metadata.insert("expires_at_height".parse().unwrap(), Json::new(expiry));
    }
    let mut builder = TransactionBuilder::new(*original.network_id().unwrap(), actor, fees)
        .with_instructions([transfer])
        .with_metadata(metadata);
    builder.set_creation_time(original.creation_time());
    builder.set_ttl(Duration::from_millis(4_000));
    if let Some(nonce) = case.nonce {
        builder.set_nonce(nonce);
    }
    let tx = builder.try_sign(key.private_key()).unwrap();
    let decoded = inspect(case.label, &tx.encode_wire_v1().unwrap());
    assert_eq!(decoded.nonce(), case.nonce);
    assert_eq!(decoded.tx_sequence().unwrap(), case.replay.map(|r| r.0));
    assert_eq!(
        decoded.expires_at_height().unwrap(),
        case.replay.map(|r| r.1)
    );
    assert_eq!(
        decoded.fee_payment_intent().charge_limits().len(),
        if case.fees { 2 } else { 0 }
    );
    assert_eq!(
        decoded.fee_payment_intent().gas_limit().is_some(),
        case.fees
    );
}

fn main() {
    let path = env::args_os()
        .nth(1)
        .expect("path to transfer_asset signed V1 wire");
    let original = inspect("fixture", &fs::read(path).unwrap());
    let key = KeyPair::from_seed(
        b"iroha:fastpq:payload-oracle:test-only:v1".to_vec(),
        Algorithm::Ed25519,
    );
    if env::args_os().nth(2).is_some_and(|arg| arg == "--limbs") {
        for (label, amount) in [
            ("zero", "0"),
            ("narrow", "9223372036854775807"),
            ("signpad", "9223372036854775808"),
        ] {
            generate(
                &original,
                &key,
                Case {
                    label,
                    amount,
                    nonce: None,
                    replay: None,
                    fees: false,
                    scope: AssetBalanceScope::Global,
                },
            );
        }
    }
    let cases = [
        Case {
            label: "minimal",
            amount: "0.0000000000000000000000000001",
            nonce: None,
            replay: None,
            fees: false,
            scope: AssetBalanceScope::Global,
        },
        Case {
            label: "replay",
            amount: "128",
            nonce: NonZeroU32::new(99),
            replay: Some((42, 1000)),
            fees: false,
            scope: AssetBalanceScope::Global,
        },
        Case {
            label: "fees",
            amount: "14.75",
            nonce: NonZeroU32::new(u32::MAX),
            replay: Some((43, 1001)),
            fees: true,
            scope: AssetBalanceScope::Global,
        },
        Case {
            label: "scoped",
            amount: "12.345",
            nonce: NonZeroU32::new(2),
            replay: Some((44, 1002)),
            fees: true,
            scope: AssetBalanceScope::Dataspace(7u64.into()),
        },
        Case {
            label: "wide",
            amount: "18446744073709551616",
            nonce: None,
            replay: Some((u64::MAX, u64::MAX)),
            fees: false,
            scope: AssetBalanceScope::Dataspace(u64::MAX.into()),
        },
    ];
    for case in cases {
        generate(&original, &key, case);
    }
}
