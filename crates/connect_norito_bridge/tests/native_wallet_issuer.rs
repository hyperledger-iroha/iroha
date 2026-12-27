//! Keep native startup in its own process so other wallet tests stay unprovisioned.
use connect_norito_bridge::kagemusha_wallet_ffi::bind_native_wallet_issuer;
use iroha_crypto::{Algorithm, KeyPair};

#[test]
fn only_one_native_issuer_can_be_bound() {
    let unsupported = KeyPair::from_seed(vec![21; 32], Algorithm::Secp256k1);
    let first = KeyPair::from_seed(vec![22; 32], Algorithm::Ed25519);
    let other = KeyPair::from_seed(vec![23; 32], Algorithm::Ed25519);
    let rejected = |pair: &KeyPair| {
        let key = pair.public_key().clone();
        assert_eq!(bind_native_wallet_issuer(key.clone()), Err(key));
    };
    rejected(&unsupported);
    bind_native_wallet_issuer(first.public_key().clone()).unwrap();
    rejected(&other);
    rejected(&first);
}
