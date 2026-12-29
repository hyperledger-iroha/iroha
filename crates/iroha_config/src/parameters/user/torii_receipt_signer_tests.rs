use super::*;

#[test]
fn torii_receipt_signer_accepts_checked_non_bls_key_pair() {
    let key_pair = KeyPair::try_from_seed(
        b"iroha:config:test:torii-receipt-signer".to_vec(),
        Algorithm::Ed25519,
    )
    .expect("fixture seed derives Torii receipt Ed25519 keypair");
    let private_key = ExposedPrivateKey(key_pair.private_key().clone());

    let parsed = Torii::parse_receipt_signer(Some(key_pair.public_key()), Some(&private_key))
        .expect("receipt signer");

    assert_eq!(
        parsed
            .public_key()
            .try_algorithm()
            .expect("receipt signer public key is valid"),
        Algorithm::Ed25519
    );
}
