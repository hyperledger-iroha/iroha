//! Verifies that the genesis block signatures match the expected public key.
//!
//! Checks the committed native-finality genesis by default. `IROHA_GENESIS_FILE` and
//! `IROHA_GENESIS_PUBLIC_KEY`, set together, select another signed genesis and its key.
use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::block::decode_framed_signed_block;
use std::str::FromStr;

/// Signed genesis of `fixtures/sumeragi/native-finality/c10-mixed`.
const GENESIS_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/sumeragi/native-finality/c10-mixed/signed-genesis.nrt"
);

/// Public key of the seeded genesis authority that signs [`GENESIS_FIXTURE`].
fn fixture_genesis_key() -> PublicKey {
    KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519)
        .public_key()
        .clone()
}

#[test]
fn check_genesis_signature() {
    let (genesis_path, public_key) = match (
        std::env::var("IROHA_GENESIS_FILE"),
        std::env::var("IROHA_GENESIS_PUBLIC_KEY"),
    ) {
        (Ok(path), Ok(key)) => (path, PublicKey::from_str(&key).expect("parse pub key")),
        (Err(_), Err(_)) => (GENESIS_FIXTURE.to_owned(), fixture_genesis_key()),
        _ => panic!("set IROHA_GENESIS_FILE and IROHA_GENESIS_PUBLIC_KEY together"),
    };
    let bytes = std::fs::read(&genesis_path).expect("read genesis");
    let block = decode_framed_signed_block(&bytes).expect("decode genesis block");
    let signatures: Vec<_> = block.signatures().collect();
    assert!(!signatures.is_empty(), "genesis carries no signature");
    for signature in signatures {
        signature
            .signature()
            .verify_hash(&public_key, block.hash())
            .expect("verify signature");
        let other = KeyPair::try_random().expect("unrelated key");
        assert!(
            signature
                .signature()
                .verify_hash(other.public_key(), block.hash())
                .is_err(),
            "an unrelated key must not verify the genesis signature"
        );
    }
}
