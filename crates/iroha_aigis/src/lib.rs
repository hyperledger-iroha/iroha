//! Chinese Aigis-Sig2 lattice signatures with PQMagic's SM3 transcript.
//!
//! Iroha uses a 32-byte key-generation seed and an empty signing context.
#![forbid(unsafe_code)]

/// Length of the private seed accepted by deterministic key generation.
pub const SEED_BYTES: usize = 32;
/// Length of an encoded Aigis-Sig2 public key.
pub const PUBLIC_KEY_BYTES: usize = 1_312;
/// Length of a detached Aigis-Sig2 signature.
pub const SIGNATURE_BYTES: usize = 2_445;

/// Check Iroha's public-key admission rules, including the rounded polynomial range.
pub fn valid_public_key(bytes: &[u8]) -> bool {
    bytes.len() == PUBLIC_KEY_BYTES
        && bytes[SEED_BYTES..]
            .iter()
            .all(|&coefficient| coefficient <= 236)
        && bytes[SEED_BYTES..]
            .iter()
            .any(|&coefficient| coefficient != 0)
}

#[cfg(feature = "crypto")]
mod math;
#[cfg(feature = "crypto")]
mod sampling;
#[cfg(feature = "crypto")]
mod signature;
#[cfg(feature = "crypto")]
pub use signature::{public_key, sign, verify};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_key_geometry_and_rounded_bounds() {
        let mut pk = [0; PUBLIC_KEY_BYTES];
        pk[0] = 255;
        assert!(!valid_public_key(&pk));
        pk[SEED_BYTES] = 236;
        assert!(valid_public_key(&pk));
        assert!(!valid_public_key(&pk[1..]));
        pk[PUBLIC_KEY_BYTES - 1] = 237;
        assert!(!valid_public_key(&pk));
    }
}
