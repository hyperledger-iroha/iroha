//! Runtime-only Torii admission for independently signed private test roots.

use eyre::Result;
use iroha_crypto::{Algorithm, KeyPair};
use sha2::{Digest as _, Sha256};

/// Generate a listener credential independently of account and consensus keys.
pub fn listener_credential() -> Result<iroha::secrecy::SecretString> {
    Ok(iroha::secrecy::SecretString::new(hex::encode(
        Sha256::digest(
            KeyPair::try_random_with_algorithm(Algorithm::Ed25519)?
                .public_key()
                .to_string()
                .as_bytes(),
        ),
    )))
}
