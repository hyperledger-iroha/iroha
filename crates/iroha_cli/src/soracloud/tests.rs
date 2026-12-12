use super::*;
use iroha::data_model::soracloud::{
    SECRET_ENVELOPE_VERSION_V1, SecretEnvelopeEncryptionV1, SoraInrouGuestIsaV1,
    SoraServiceExecutionPlaneV1,
};
use iroha_crypto::Algorithm;
use iroha_version::codec::EncodeVersioned as _;
use norito::json::Value;
use rand::rand_core::{TryCryptoRng, TryRng};

include!("tests/part_01.rs");
include!("tests/part_02.rs");
include!("tests/part_03.rs");
include!("tests/part_04.rs");
include!("tests/part_05.rs");
include!("tests/part_06.rs");

#[path = "tests/readiness.rs"]
mod readiness_tests;
#[cfg(unix)]
#[path = "tests/rolling_preseed.rs"]
mod rolling_preseed_tests;
#[path = "tests/wait.rs"]
mod wait_tests;
use readiness_tests::mock_commit_app_status;

fn prepared_inrou_test_transaction(key: &KeyPair) -> SignedTransaction {
    use iroha_data_model::{
        Level,
        isi::Log,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    let network = iroha::data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([0x2b; 32])),
    );
    TransactionBuilder::new(
        network,
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "prepared inrou".to_owned())])
    .try_sign(key.private_key())
    .unwrap()
}

fn prepared_inrou_multisig_authority(key: &KeyPair) -> AccountId {
    AccountId::new_multisig(
        iroha::data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha::data_model::account::MultisigMember::new(key.public_key().clone(), 1)
                    .unwrap(),
            ],
        )
        .unwrap(),
    )
}

#[test]
fn prepared_inrou_authority_key_comes_from_the_bound_ed25519_witness() {
    let key = KeyPair::from_seed(vec![0x2c; 32], Algorithm::Ed25519);
    let transaction = prepared_inrou_test_transaction(&key);
    let (_, expected) = key.public_key().to_bytes();
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&transaction).unwrap(),
        <[u8; 32]>::try_from(expected).unwrap()
    );
    let secp = KeyPair::from_seed(vec![0x2d; 32], Algorithm::Secp256k1);
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&prepared_inrou_test_transaction(&secp))
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority must use an Ed25519 key"
    );
    // The carried witness binds the original authority only.
    let other = KeyPair::from_seed(vec![0x2b; 32], Algorithm::Ed25519);
    let foreign = transaction
        .clone()
        .with_authority(AccountId::new(other.public_key().clone()));
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&foreign)
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority witness does not bind the authority"
    );
    let multisig = transaction.with_authority(prepared_inrou_multisig_authority(&key));
    assert_eq!(
        prepared_inrou_authority_ed25519_key(&multisig)
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority must be single-signatory"
    );
}

#[test]
fn prepared_inrou_deployment_signer_must_bind_the_transaction_authority() {
    let key = KeyPair::from_seed(vec![0x2e; 32], Algorithm::Ed25519);
    let transaction = prepared_inrou_test_transaction(&key);
    ensure_prepared_inrou_deployment_signer(&transaction, key.public_key()).unwrap();
    let other = KeyPair::from_seed(vec![0x2f; 32], Algorithm::Ed25519);
    assert_eq!(
        ensure_prepared_inrou_deployment_signer(&transaction, other.public_key())
            .unwrap_err()
            .to_string(),
        "prepared Inrou deployment signer differs from the transaction authority"
    );
    let multisig = transaction.with_authority(prepared_inrou_multisig_authority(&key));
    assert_eq!(
        ensure_prepared_inrou_deployment_signer(&multisig, key.public_key())
            .unwrap_err()
            .to_string(),
        "prepared Inrou authority must be single-signatory"
    );
}
