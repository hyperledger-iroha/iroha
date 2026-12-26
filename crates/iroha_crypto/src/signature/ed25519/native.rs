//! Ed25519 signing and borrowed verification using Graviola's s2n-bignum kernels.
//!
//! Each secret owns one expanded signing key. Clones share that key. The final
//! owner invokes the backend's zeroizing destructor. Only a locally derived
//! public key can become part of the RFC 8032 signing transcript.

use std::{fmt, sync::Arc};

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use graviola::signing::eddsa::{Ed25519SigningKey, Ed25519VerifyingKey};
use subtle::ConstantTimeEq as _;
use zeroize::{ZeroizeOnDrop, Zeroizing};

use super::{UncachedRejection, public_key};

pub(super) fn available() -> bool {
    // Graviola 0.4.5's scalar kernels use MULX and ADCX/ADOX. Check their
    // CPUID bits explicitly, including when a hypervisor masks features.
    #[cfg(target_arch = "x86_64")]
    if !(std::is_x86_feature_detected!("bmi2")
        && std::is_x86_feature_detected!("adx")
        && std::is_x86_feature_detected!("ssse3"))
    {
        return false;
    }
    graviola::util::is_cpu_supported()
}

/// Check key rejection first. The native decoder then supplies an affine point
/// directly to the uncofactored double-scalar kernel.
pub(super) fn verify_borrowed(
    key: &[u8],
    signature: &[u8],
    message: &[u8],
) -> Result<(), UncachedRejection> {
    use curve25519_dalek::{edwards::CompressedEdwardsY, traits::Identity};
    let bytes = public_key::array(key).map_err(UncachedRejection::Key)?;
    public_key::validate(bytes).map_err(UncachedRejection::Key)?;
    let sig: &[u8; 64] = signature
        .try_into()
        .map_err(|_| UncachedRejection::Signature)?;
    // Graviola checks canonical S and compares R to the canonical encoding of
    // [S]B - [H(R,A,M)]A. Identity is the one excluded member of this subgroup.
    if sig[..32] == CompressedEdwardsY::identity().to_bytes() {
        return Err(UncachedRejection::Signature);
    }
    Ed25519VerifyingKey::from_bytes(bytes)
        .and_then(|key| key.verify(sig, message))
        .map_err(|_| UncachedRejection::Signature)
}

#[derive(Clone)]
pub(crate) enum PrivateKey {
    Native(Arc<Ed25519SigningKey>),
    Portable(Arc<SigningKey>),
}

impl PrivateKey {
    pub(crate) fn from_bytes(seed: &[u8; 32]) -> Self {
        if available() {
            // The seed length is the sole precondition of this constructor.
            let key = Ed25519SigningKey::from_bytes(seed).expect("fixed Ed25519 seed length");
            Self::Native(Arc::new(key))
        } else {
            Self::Portable(Arc::new(SigningKey::from_bytes(seed)))
        }
    }

    pub(crate) fn to_bytes(&self) -> [u8; 32] {
        match self {
            Self::Native(key) => key.as_seed(),
            Self::Portable(key) => key.to_bytes(),
        }
    }

    pub(crate) fn verifying_key(&self) -> VerifyingKey {
        match self {
            Self::Native(key) => VerifyingKey::from_bytes(&key.public_key().as_bytes())
                .expect("locally generated Ed25519 point"),
            Self::Portable(key) => key.verifying_key(),
        }
    }

    pub(crate) fn sign(&self, message: &[u8]) -> Signature {
        match self {
            Self::Native(key) => Signature::from_bytes(&key.sign(message)),
            Self::Portable(key) => key.sign(message),
        }
    }
}

impl From<SigningKey> for PrivateKey {
    fn from(key: SigningKey) -> Self {
        if available() {
            Self::from_bytes(key.as_bytes())
        } else {
            Self::Portable(Arc::new(key))
        }
    }
}

impl fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ed25519SigningKey").finish_non_exhaustive()
    }
}

impl PartialEq for PrivateKey {
    fn eq(&self, other: &Self) -> bool {
        let left = Zeroizing::new(self.to_bytes());
        let right = Zeroizing::new(other.to_bytes());
        bool::from(left.as_slice().ct_eq(right.as_slice()))
    }
}

impl ZeroizeOnDrop for PrivateKey {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signing_backends_and_clones_match_dalek() {
        for n in 1..=32 {
            let seed = [n; 32];
            let dalek = SigningKey::from_bytes(&seed);
            let portable = PrivateKey::Portable(Arc::new(dalek.clone()));
            let selected = PrivateKey::from_bytes(&seed);
            let imported = PrivateKey::from(dalek.clone());
            let copy = selected.clone();
            assert_eq!(selected, portable);
            assert_eq!(copy, imported);
            assert_eq!(copy.to_bytes(), seed);
            assert_eq!(selected.verifying_key(), dalek.verifying_key());
            assert_eq!(portable.verifying_key(), dalek.verifying_key());
            let message = [n; 257];
            for len in [0, 1, 32, 63, 64, 127, 128, 129, 257] {
                let msg = &message[..len];
                let expected = dalek.sign(msg);
                assert_eq!(copy.sign(msg), expected);
                assert_eq!(imported.sign(msg), expected);
                assert_eq!(portable.sign(msg), expected);
            }
        }
    }
}
