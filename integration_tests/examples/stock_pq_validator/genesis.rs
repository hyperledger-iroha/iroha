//! Public test seed for the disposable Stock network only. The daemon pins
//! this exact authority independently of the observer's proposed policy.
use iroha_crypto::{Algorithm, KeyPair};

pub(super) fn authority() -> KeyPair {
    KeyPair::try_from_seed(vec![86; 32], Algorithm::MlDsa).expect("fixed Stock test genesis seed")
}
