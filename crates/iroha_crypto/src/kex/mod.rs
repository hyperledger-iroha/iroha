//! A suite of Diffie-Hellman key exchange methods.
//!
//! [`X25519Sha256`] provides standalone X25519 key agreement. The SoraNet peer
//! handshake combines X25519 with ML-KEM-768 by default. Connect v1 uses ML-KEM-768.
//!
//! [`X25519Sha256`]: crate::kex::X25519Sha256
mod x25519;
use crate::{Error, KeyGenOption, SessionKey, error::ParseError};
pub use x25519::X25519Sha256;
/// Return `true` when an X25519 public key is low-order.
pub(crate) fn is_x25519_low_order_public_key(public_key: &x25519_dalek::PublicKey) -> bool {
    x25519::is_x25519_low_order_public_key(public_key)
}

/// A Generic trait for key exchange schemes. Each scheme provides a way to generate keys and
/// do a diffie-hellman computation
pub trait KeyExchangeScheme {
    /// Public key used by the scheme.
    type PublicKey: Send;
    /// Private key used by the scheme.
    type PrivateKey: Send;
    /// Generate a new instance of the scheme.
    fn new() -> Self;
    /// Create new keypairs. Prefer [`Self::try_keypair`] when the caller can
    /// propagate key generation failures. If
    /// - `options` is [`Random`](KeyGenOption::Random), the keys are generated ephemerally from the [`SysRng`](rand::rngs::SysRng)
    /// - `options` is [`UseSeed`](KeyGenOption::UseSeed), the keys are generated ephemerally from the sha256 hash of the seed which is
    ///   then used to seed the [`ChaChaRng`](rand_chacha::ChaChaRng)
    /// - `options` is [`FromPrivateKey`](KeyGenOption::FromPrivateKey), the corresponding public key is returned. This should be used for
    ///   static Diffie-Hellman and loading a long-term key.
    fn keypair(
        &self,
        options: KeyGenOption<Self::PrivateKey>,
    ) -> (Self::PublicKey, Self::PrivateKey);
    /// Create new keypairs while reporting key generation failures.
    ///
    /// # Errors
    ///
    /// Returns [`Error::KeyGen`] when random key material cannot be generated
    /// or the selected scheme rejects the generated material.
    fn try_keypair(
        &self,
        options: KeyGenOption<Self::PrivateKey>,
    ) -> Result<(Self::PublicKey, Self::PrivateKey), Error> {
        Ok(self.keypair(options))
    }
    /// Compute the diffie-hellman shared secret.
    /// `local_private_key` is the key generated from calling `keypair` while
    /// `remote_public_key` is the key received from a different call to `keypair` from another party.
    ///
    /// # Errors
    ///
    /// Returns an error when the shared secret fails contributory checks (e.g. low-order points).
    fn compute_shared_secret(
        &self,
        local_private_key: &Self::PrivateKey,
        remote_public_key: &Self::PublicKey,
    ) -> Result<SessionKey, Error>;
    /// Get byte representation of a public key.
    fn encode_public_key(pk: &Self::PublicKey) -> Vec<u8>;
    /// Decode public key from byte representation.
    ///
    /// # Errors
    ///
    /// Any error during key decoding, e.g. wrong `bytes` length.
    fn decode_public_key(bytes: &[u8]) -> Result<Self::PublicKey, ParseError>;
    /// Size of the shared secret in bytes.
    const SHARED_SECRET_SIZE: usize;
    /// Size of the public key in bytes.
    const PUBLIC_KEY_SIZE: usize;
    /// Size of the private key in bytes.
    const PRIVATE_KEY_SIZE: usize;
}

#[cfg(test)]
mod tests {
    #[test]
    fn low_order_validation_is_available_without_pqc() {
        assert!(super::is_x25519_low_order_public_key(
            &x25519_dalek::PublicKey::from([0_u8; 32])
        ));
        let mut basepoint = [0_u8; 32];
        basepoint[0] = 9;
        assert!(!super::is_x25519_low_order_public_key(
            &x25519_dalek::PublicKey::from(basepoint)
        ));
    }
}
