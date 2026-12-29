use std::time::Duration;

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{ChainId, account::AccountId, transaction::TransactionBuilder};
use iroha_version::codec::EncodeVersioned as _;

use super::decode_signed_transaction;

// Matches account::address::DEFAULT_CHAIN_DISCRIMINANT (i105 discriminant).
const FIXTURE_CHAIN_DISCRIMINANT: u16 = 0x02F1;

fn fixture_key_pair() -> KeyPair {
    KeyPair::try_from_seed(vec![0xA5; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair")
}

fn fixture_signed_transaction() -> iroha_data_model::transaction::SignedTransaction {
    let keypair = fixture_key_pair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain_id: ChainId = "00000004".parse().expect("valid chain id");
    let mut builder = TransactionBuilder::new(
        chain_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(1));
    builder.sign(keypair.private_key())
}

#[test]
fn fixture_key_pair_uses_checked_seed_derivation() {
    assert_eq!(fixture_key_pair().algorithm(), Algorithm::Ed25519);
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

#[test]
fn signed_transaction_decoder_accepts_only_versioned_bytes() {
    let _scope = super::test_support::ChainDiscriminantScope::enter(FIXTURE_CHAIN_DISCRIMINANT);
    let tx = fixture_signed_transaction();
    let versioned = tx.encode_versioned();
    decode_signed_transaction(&versioned).expect("decode versioned signed tx");
    let bytes = norito::codec::encode_adaptive(&tx);
    assert!(decode_signed_transaction(&bytes).is_err());
    let framed = norito::to_bytes(&tx).expect("encode framed signed tx");
    assert!(decode_signed_transaction(&framed).is_err());
}

#[test]
fn signed_transaction_versioned_reencode_match() {
    let _scope = super::test_support::ChainDiscriminantScope::enter(FIXTURE_CHAIN_DISCRIMINANT);
    let tx = fixture_signed_transaction();
    let bytes = tx.encode_versioned();
    let signed = decode_signed_transaction(&bytes).expect("decode versioned signed tx");
    assert_eq!(signed.encode_versioned(), bytes);
}

#[test]
fn generated_signed_transaction_versioned_bytes_prefix_bare_payload() {
    let _scope = super::test_support::ChainDiscriminantScope::enter(FIXTURE_CHAIN_DISCRIMINANT);
    let tx = fixture_signed_transaction();
    let versioned = tx.encode_versioned();
    let bare = norito::codec::encode_adaptive(&tx);

    assert_eq!(versioned.first().copied(), Some(1));
    assert_eq!(&versioned[1..], bare.as_slice());
}
