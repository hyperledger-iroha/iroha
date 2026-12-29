use super::*;
const ED25519_SMALL_ORDER_POINT: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const ED25519_NONCANONICAL_IDENTITY: [u8; ed25519_dalek::PUBLIC_KEY_LENGTH] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];
fn checked_app_api_fixture_keypair(seed: Vec<u8>) -> KeyPair {
    KeyPair::try_from_seed(seed, Algorithm::Ed25519).unwrap()
}
fn expect_conversion(err: Error) -> String {
    match err {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        )) => message,
        other => panic!("expected conversion error, got {other:?}"),
    }
}
#[test]
fn app_api_fixture_keypair_uses_checked_seed_derivation() {
    let seed = b"iroha:torii:routing:test:app-api-transaction-signing".to_vec();
    let key_pair = checked_app_api_fixture_keypair(seed.clone());
    let expected = KeyPair::try_from_seed(seed, Algorithm::Ed25519).unwrap();
    assert_eq!(key_pair.public_key(), expected.public_key());
    assert_eq!(key_pair.private_key(), expected.private_key());
}
#[test]
fn app_api_transaction_checked_signing_verifies() {
    let chain_id: ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let key_pair = checked_app_api_fixture_keypair(
        b"iroha:torii:routing:test:app-api-transaction-signing".to_vec(),
    );
    let authority = AccountId::new(key_pair.public_key().clone());
    let tx = sign_app_api_transaction(
        TransactionBuilder::new(
            chain_id,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "app-api checked signing".to_owned())]),
        key_pair.private_key(),
        "/test/app-api-transaction-signing",
    )
    .unwrap();
    assert_eq!(tx.authority(), &authority);
    tx.verify_signature().unwrap();
}
#[test]
fn app_api_quote_first_signing_preserves_typed_fee_fields_and_drops_no_payload_data() {
    let app = crate::mk_app_state_for_tests();
    let key_pair = checked_app_api_fixture_keypair(
        b"iroha:torii:routing:test:app-api-quote-first-signing".to_vec(),
    );
    let authority = AccountId::new(key_pair.public_key().clone());
    let mut builder = TransactionBuilder::new(
        (*app.chain_id).clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "quote-first signing".to_owned())]);
    builder.set_creation_time(Duration::from_millis(42));
    let tx = quote_and_sign_app_api_transaction(
        builder,
        key_pair.private_key(),
        app.queue.as_ref(),
        app.state.as_ref(),
        "/test/app-api-quote-first-signing",
    )
    .unwrap();
    assert_eq!(tx.authority(), &authority);
    assert_eq!(tx.creation_time(), Duration::from_millis(42));
    assert!(tx.metadata().is_empty());
    assert!(tx.fee_payment_intent().validate().is_ok());
    tx.verify_signature().unwrap();
}
#[test]
fn app_api_scaffold_transaction_preserves_requested_authority() {
    let chain_id: ChainId = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    let requested_authority = AccountId::new(
        checked_app_api_fixture_keypair(
            b"iroha:torii:routing:test:app-api-scaffold-authority".to_vec(),
        )
        .public_key()
        .clone(),
    );
    let tx = sign_app_api_scaffold_transaction(
        TransactionBuilder::new(
            chain_id,
            requested_authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "app-api scaffold transaction".to_owned(),
        )]),
        requested_authority.clone(),
        "/test/app-api-scaffold",
    )
    .unwrap();
    assert_eq!(tx.authority(), &requested_authority);
    tx.verify_signature().unwrap_err();
}
#[test]
fn app_api_detached_signature_rejects_all_zero_payload() {
    use base64::Engine as _;
    let signature_b64 = base64::engine::general_purpose::STANDARD.encode([0_u8; 64]);
    let err = decode_app_api_detached_signature(&signature_b64).unwrap_err();
    assert!(expect_conversion(err).contains("Ed25519 signature failed admission"));
}
#[test]
fn app_api_detached_signature_rejects_noncanonical_base64() {
    use base64::Engine as _;
    let canonical = base64::engine::general_purpose::STANDARD.encode([0x42_u8; 64]);
    let unpadded = canonical.trim_end_matches('=');
    let err = decode_app_api_detached_signature(unpadded).unwrap_err();
    assert!(expect_conversion(err).contains("invalid signature_b64"));
}
#[test]
fn app_api_detached_signature_rejects_malformed_ed25519_payloads() {
    use base64::Engine as _;
    let short_signature_b64 = base64::engine::general_purpose::STANDARD.encode([0xAA_u8; 3]);
    let err = decode_app_api_detached_signature(&short_signature_b64).unwrap_err();
    assert!(expect_conversion(err).contains("Ed25519 signature failed admission"));
    for (label, r_bytes, expected) in [
        (
            "small-order",
            ED25519_SMALL_ORDER_POINT,
            "Ed25519 signature failed admission",
        ),
        (
            "noncanonical",
            ED25519_NONCANONICAL_IDENTITY,
            "Ed25519 signature failed admission",
        ),
    ] {
        let mut signature = [0x42_u8; ed25519_dalek::SIGNATURE_LENGTH];
        signature[..ed25519_dalek::PUBLIC_KEY_LENGTH].copy_from_slice(&r_bytes);
        let signature_b64 = base64::engine::general_purpose::STANDARD.encode(signature);
        let err = decode_app_api_detached_signature(&signature_b64).unwrap_err();
        let message = expect_conversion(err);
        assert!(message.contains(expected), "{label}: {message}");
    }
}
#[test]
fn authority_signature_uses_authority_algorithm_without_redundant_key() {
    use base64::Engine as _;
    for algorithm in [Algorithm::Ed25519, Algorithm::Secp256k1] {
        let key_pair = KeyPair::try_from_seed(
            format!("iroha:torii:sccp:authority-signature:{algorithm:?}").into_bytes(),
            algorithm,
        )
        .unwrap();
        let authority = AccountId::new(key_pair.public_key().clone());
        let signature =
            Signature::try_new(key_pair.private_key(), b"SCCP transaction hash").unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(signature.payload());
        let decoded = decode_app_api_authority_signature(&authority, Some(&encoded))
            .unwrap()
            .unwrap();
        assert_eq!(decoded, signature);
        decoded
            .verify(authority.try_signatory().unwrap(), b"SCCP transaction hash")
            .unwrap();
    }
}
#[test]
fn authority_signature_rejects_noncanonical_and_malformed_base64() {
    use base64::Engine as _;
    let key_pair =
        checked_app_api_fixture_keypair(b"iroha:torii:sccp:signature-adversarial".to_vec());
    let authority = AccountId::new(key_pair.public_key().clone());
    for encoded in [
        String::new(),
        "%%%=".to_owned(),
        base64::engine::general_purpose::STANDARD
            .encode([0_u8; 64])
            .trim_end_matches('=')
            .to_owned(),
        base64::engine::general_purpose::STANDARD.encode([0_u8; 64]),
    ] {
        assert!(decode_app_api_authority_signature(&authority, Some(&encoded)).is_err());
    }
    let oversized = base64::engine::general_purpose::STANDARD.encode(vec![
        0x42_u8;
        SCCP_MAX_DETACHED_SIGNATURE_BYTES_V1
            + 1
    ]);
    assert!(decode_app_api_authority_signature(&authority, Some(&oversized)).is_err());
}
#[test]
fn authority_signature_cannot_submit_for_another_authority() {
    use base64::Engine as _;
    let authority_key =
        checked_app_api_fixture_keypair(b"iroha:torii:sccp:bound-authority".to_vec());
    let attacker_key =
        checked_app_api_fixture_keypair(b"iroha:torii:sccp:attacker-authority".to_vec());
    let authority = AccountId::new(authority_key.public_key().clone());
    let chain_id: ChainId = "sccp-authority-binding-test".parse().unwrap();
    let builder = TransactionBuilder::new(
        chain_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "SCCP authority binding".to_owned())]);
    let attacker_signature =
        Signature::try_new(attacker_key.private_key(), &builder.payload_hash_bytes()).unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(attacker_signature.payload());
    let decoded = decode_app_api_authority_signature(&authority, Some(&encoded))
        .unwrap()
        .unwrap();
    let transaction = builder.build_with_signature(decoded);
    assert!(transaction.verify_signature().is_err());
}
#[test]
fn authority_signature_rejects_direct_multisig_submission() {
    use base64::Engine as _;
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};
    let key_pair =
        checked_app_api_fixture_keypair(b"iroha:torii:sccp:multisig-direct-reject".to_vec());
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(key_pair.public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let authority = AccountId::new_multisig(policy);
    assert!(
        decode_app_api_authority_signature(&authority, None)
            .unwrap()
            .is_none()
    );
    let signature = Signature::try_new(key_pair.private_key(), b"SCCP transaction hash").unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(signature.payload());
    let error = decode_app_api_authority_signature(&authority, Some(&encoded)).unwrap_err();
    let message = expect_conversion(error);
    assert!(message.contains("multisig"));
    assert!(message.contains("prepare"));
    assert!(message.contains("propose/approve"));
}
