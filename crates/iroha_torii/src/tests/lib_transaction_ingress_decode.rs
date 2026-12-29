use super::*;
use iroha_data_model::{
    isi::Log,
    transaction::{TransactionBuilder, signed::TransactionSignature},
};
use iroha_logger::Level;

fn signed_transaction_for_test() -> SignedTransaction {
    signed_transaction_for_test_with_message("batch decode")
}

fn signed_transaction_for_test_with_message(message: &str) -> SignedTransaction {
    let chain: ChainId = "torii-batch-decode".parse().expect("chain id");
    let keypair = checked_transaction_batch_test_keypair(0xa1, iroha_crypto::Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, message.to_owned())])
    .sign(keypair.private_key())
}

fn signed_transaction_for_test_with_keypair(
    chain: ChainId,
    keypair: &KeyPair,
    message: &str,
) -> SignedTransaction {
    let authority = AccountId::new(keypair.public_key().clone());
    TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, message.to_owned())])
    .sign(keypair.private_key())
}

fn checked_transaction_batch_test_keypair(seed: u8, algorithm: iroha_crypto::Algorithm) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], algorithm).expect("derive transaction batch fixture key")
}

fn versioned_signed_transaction(tx: &SignedTransaction) -> Vec<u8> {
    <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx)
}

const SMALL_ORDER_ED25519_SIGNATURE_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

const NONCANONICAL_ED25519_SIGNATURE_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

fn transaction_with_invalid_signature(message: &str) -> SignedTransaction {
    let mut tx = signed_transaction_for_test_with_message(message);
    let mut signature = tx.signature().payload().payload().to_vec();
    let last = signature
        .last_mut()
        .expect("test signature payload is non-empty");
    *last ^= 0xff;
    tx.set_signature(TransactionSignature(SignatureOf::from_signature(
        iroha_crypto::Signature::from_bytes(&signature),
    )));
    tx
}

fn transaction_with_malformed_signature_r(
    message: &str,
    replacement_r: &[u8; 32],
) -> SignedTransaction {
    let mut tx = signed_transaction_for_test_with_message(message);
    let mut signature = tx.signature().payload().payload().to_vec();
    signature[..replacement_r.len()].copy_from_slice(replacement_r);
    tx.set_signature(TransactionSignature(SignatureOf::from_signature(
        iroha_crypto::Signature::from_bytes(&signature),
    )));
    tx
}

fn assert_batch_precheck(
    label: &str,
    transactions: &[&SignedTransaction],
    prechecked: bool,
    rejected: bool,
) {
    let decoded = decode_transaction_batch_payloads(
        transactions
            .iter()
            .map(|transaction| versioned_signed_transaction(transaction))
            .collect(),
    )
    .unwrap_or_else(|error| panic!("{label}: batch decode failed: {error}"));
    let prechecks = precheck_transaction_batch_ed25519(&decoded, 64);
    assert_eq!(prechecks.len(), transactions.len(), "{label}");
    assert!(
        prechecks.iter().all(|result| {
            result.single_ed25519_prechecked == prechecked
                && result.precheck_rejection.is_some() == rejected
        }),
        "{label}"
    );
}

#[test]
fn transaction_batch_fixture_keypair_rejects_all_zero_seed_material() {
    assert!(
        KeyPair::try_from_seed(vec![0; 32], iroha_crypto::Algorithm::Ed25519).is_err(),
        "checked transaction batch fixtures must reject invalid Ed25519 seed material"
    );
    assert!(
        KeyPair::try_from_seed(vec![0; 32], iroha_crypto::Algorithm::Secp256k1).is_err(),
        "checked transaction batch fixtures must reject invalid Secp256k1 seed material"
    );
}

#[test]
fn decode_transaction_batch_payloads_prepares_exact_lengths() {
    let signed = signed_transaction_for_test();
    let expected_len = norito::to_bytes(&signed)
        .expect("signed transaction encodes")
        .len();
    let versioned = versioned_signed_transaction(&signed);

    let decoded =
        decode_transaction_batch_payloads(vec![versioned]).expect("batch transaction decodes");

    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].hash(), signed.hash());
    assert_eq!(decoded[0].hash_as_entrypoint(), signed.hash_as_entrypoint());
    assert_eq!(decoded[0].encoded_len(), expected_len);
}

#[test]
fn decode_transaction_batch_payloads_rejects_trailing_payload() {
    let signed = signed_transaction_for_test();
    let mut versioned = versioned_signed_transaction(&signed);
    versioned.push(0);

    match decode_transaction_batch_payloads(vec![versioned]) {
        Err(Error::AppQueryValidation { code, .. }) => {
            assert_eq!(code, "invalid_transaction_batch_payload");
        }
        other => panic!("expected invalid batch payload, got {other:?}"),
    }
}

#[test]
fn transaction_batch_ed25519_precheck_handles_valid_duplicate_and_repeated_authority_batches() {
    let tx1 = signed_transaction_for_test_with_message("ed25519-precheck-valid-1");
    let tx2 = signed_transaction_for_test_with_message("ed25519-precheck-valid-2");
    assert_batch_precheck("valid single-key", &[&tx1, &tx2], true, false);

    let tx = signed_transaction_for_test_with_message("ed25519-precheck-duplicate");
    assert_batch_precheck("exact duplicate", &[&tx, &tx], true, false);

    let tx = transaction_with_invalid_signature("ed25519-precheck-duplicate-invalid");
    assert_batch_precheck("invalid exact duplicate", &[&tx, &tx], false, true);

    let chain: ChainId = "torii-batch-decode".parse().expect("chain id");
    let keypair = checked_transaction_batch_test_keypair(0xa2, iroha_crypto::Algorithm::Ed25519);
    let tx1 = signed_transaction_for_test_with_keypair(
        chain.clone(),
        &keypair,
        "ed25519-precheck-repeat-1",
    );
    let tx2 =
        signed_transaction_for_test_with_keypair(chain, &keypair, "ed25519-precheck-repeat-2");
    assert_batch_precheck("repeated authority", &[&tx1, &tx2], true, false);
}

#[test]
fn transaction_batch_ed25519_precheck_rejects_malformed_signature_r() {
    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_SIGNATURE_R),
        ("noncanonical", NONCANONICAL_ED25519_SIGNATURE_R),
    ] {
        let tx = transaction_with_malformed_signature_r(
            &format!("ed25519-precheck-malformed-r-{label}"),
            &replacement_r,
        );
        let decoded = decode_transaction_batch_payloads(vec![versioned_signed_transaction(&tx)])
            .expect("well-formed malformed-signature transaction decodes");

        let mut prechecks = precheck_transaction_batch_ed25519(&decoded, 64);

        assert_eq!(prechecks.len(), 1);
        assert!(
            !prechecks[0].single_ed25519_prechecked,
            "{label} signature R must not be marked prechecked"
        );
        let rejection = prechecks[0]
            .precheck_rejection
            .take()
            .expect("malformed signature R should be marked");
        match rejection {
            AcceptTransactionFail::SignatureVerification(fail) => {
                assert_eq!(
                    fail.code(),
                    SignatureRejectionCode::InvalidSignature,
                    "{label} signature R produced unexpected rejection code"
                );
            }
            other => panic!("expected invalid signature rejection, got {other:?}"),
        }
    }
}

#[test]
fn transaction_batch_ed25519_precheck_identifies_first_invalid_signature() {
    let valid = signed_transaction_for_test_with_message("ed25519-precheck-valid");
    let invalid = transaction_with_invalid_signature("ed25519-precheck-invalid");
    let decoded = decode_transaction_batch_payloads(vec![
        versioned_signed_transaction(&valid),
        versioned_signed_transaction(&invalid),
    ])
    .expect("well-formed invalid-signature batch decodes");

    let mut prechecks = precheck_transaction_batch_ed25519(&decoded, 64);

    assert_eq!(prechecks.len(), 2);
    assert!(!prechecks[0].single_ed25519_prechecked);
    assert!(prechecks[0].precheck_rejection.is_none());
    let rejection = prechecks[1]
        .precheck_rejection
        .take()
        .expect("invalid signature should be marked");
    match rejection {
        AcceptTransactionFail::SignatureVerification(fail) => {
            assert_eq!(fail.code(), SignatureRejectionCode::InvalidSignature);
        }
        other => panic!("expected invalid signature rejection, got {other:?}"),
    }
}

#[test]
fn transaction_batch_ed25519_precheck_matches_single_signature_verification() {
    let valid = signed_transaction_for_test_with_message("ed25519-precheck-equivalence-valid");
    let invalid = transaction_with_invalid_signature("ed25519-precheck-equivalence-invalid");

    for signed in [valid, invalid] {
        let decoded =
            decode_transaction_batch_payloads(vec![versioned_signed_transaction(&signed)])
                .expect("singleton transaction decodes");
        let single_ok = decoded[0].signed().verify_signature().is_ok();
        let prechecks = precheck_transaction_batch_ed25519(&decoded, 64);
        let precheck_ok =
            prechecks[0].single_ed25519_prechecked && prechecks[0].precheck_rejection.is_none();

        assert_eq!(precheck_ok, single_ok);
        assert_eq!(prechecks[0].precheck_rejection.is_some(), !single_ok);
    }
}

#[test]
fn transaction_batch_non_ed25519_bypasses_ed25519_precheck() {
    let chain: ChainId = "torii-batch-decode".parse().expect("chain id");
    let keypair = checked_transaction_batch_test_keypair(0xa3, iroha_crypto::Algorithm::Secp256k1);
    let authority = AccountId::new(keypair.public_key().clone());
    let signed = TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "batch secp".to_owned())])
    .sign(keypair.private_key());
    let decoded = decode_transaction_batch_payloads(vec![versioned_signed_transaction(&signed)])
        .expect("non-Ed25519 signed transaction decodes");

    let prechecks = precheck_transaction_batch_ed25519(&decoded, 64);

    assert_eq!(prechecks.len(), 1);
    assert!(!prechecks[0].single_ed25519_prechecked);
    assert!(prechecks[0].precheck_rejection.is_none());
}

#[tokio::test]
async fn transaction_batch_rate_limit_collapses_same_authority_run() {
    let keypair = checked_transaction_batch_test_keypair(0xa4, iroha_crypto::Algorithm::Ed25519);
    let authority = AccountId::new(keypair.public_key().clone());
    let chain: ChainId = "torii-batch-decode".parse().expect("chain id");
    let decoded = decode_transaction_batch_payloads(
        (0..3)
            .map(|index| {
                let signed = TransactionBuilder::new(
                    chain.clone(),
                    authority.clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([Log::new(
                    Level::INFO,
                    format!("same-authority-rate-limit-{index}"),
                )])
                .sign(keypair.private_key());
                versioned_signed_transaction(&signed)
            })
            .collect(),
    )
    .expect("same-authority batch decodes");
    let limiter = crate::limits::RateLimiter::new(Some(1), Some(2));
    let authority_key = authority.to_string();

    assert!(!allow_transaction_batch_rate_limit(&limiter, None, &decoded).await);
    assert!(
        !limiter.allow(&authority_key).await,
        "failed same-authority run should consume the accepted prefix"
    );
}

#[tokio::test]
async fn transaction_batch_rate_limit_preserves_authority_ordering() {
    let keypair_a = checked_transaction_batch_test_keypair(0xa5, iroha_crypto::Algorithm::Ed25519);
    let keypair_b = checked_transaction_batch_test_keypair(0xa6, iroha_crypto::Algorithm::Ed25519);
    let authority_a = AccountId::new(keypair_a.public_key().clone());
    let authority_b = AccountId::new(keypair_b.public_key().clone());
    let chain: ChainId = "torii-batch-decode".parse().expect("chain id");
    let signed_a1 = TransactionBuilder::new(
        chain.clone(),
        authority_a.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "authority-a-1".to_owned())])
    .sign(keypair_a.private_key());
    let signed_b = TransactionBuilder::new(
        chain.clone(),
        authority_b.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "authority-b".to_owned())])
    .sign(keypair_b.private_key());
    let signed_a2 = TransactionBuilder::new(
        chain,
        authority_a.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "authority-a-2".to_owned())])
    .sign(keypair_a.private_key());
    let decoded = decode_transaction_batch_payloads(vec![
        versioned_signed_transaction(&signed_a1),
        versioned_signed_transaction(&signed_b),
        versioned_signed_transaction(&signed_a2),
    ])
    .expect("mixed-authority batch decodes");
    let limiter = crate::limits::RateLimiter::new(Some(1), Some(1));

    assert!(!allow_transaction_batch_rate_limit(&limiter, None, &decoded).await);
    assert!(
        !limiter.allow(&authority_a.to_string()).await,
        "authority A should fail after its first transaction consumed the only token"
    );
    assert!(
        !limiter.allow(&authority_b.to_string()).await,
        "authority B should have been consumed before the later authority A rejection"
    );
}
