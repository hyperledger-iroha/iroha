#[test]
fn checked_keypair_helpers_preserve_requested_algorithms() {
    assert_eq!(
        super::checked_keypair().algorithm(),
        iroha_crypto::Algorithm::default()
    );
    for algorithm in [
        iroha_crypto::Algorithm::Ed25519,
        iroha_crypto::Algorithm::BlsNormal,
    ] {
        assert_eq!(
            super::checked_keypair_with_algorithm(algorithm).algorithm(),
            algorithm
        );
    }
}
