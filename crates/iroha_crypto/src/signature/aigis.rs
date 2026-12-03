//! Account seed custody and domain separation for Aigis-Sig2-SM3.

use crate::{Algorithm, Error, KeyPair, ParseError, PrivateKey, PublicKey};
use zeroize::Zeroizing;

#[derive(Clone)]
pub(crate) struct SigningKey {
    pub(crate) seed: Zeroizing<[u8; iroha_aigis::SEED_BYTES]>,
    pub(crate) public: PublicKey,
}

impl zeroize::ZeroizeOnDrop for SigningKey {}

impl SigningKey {
    pub(crate) fn from_seed(payload: &[u8]) -> Result<Self, ParseError> {
        let seed: &[u8; iroha_aigis::SEED_BYTES] = payload.try_into().map_err(|_| {
            ParseError::Invalid("invalid Aigis-Sig2-SM3 private seed length".into())
        })?;
        if crate::is_all_zero_material(seed) {
            return Err(ParseError::Invalid(
                "all-zero Aigis-Sig2-SM3 private seed".into(),
            ));
        }
        let bytes = iroha_aigis::public_key(seed).ok_or_else(|| {
            ParseError::Invalid("Aigis-Sig2-SM3 seed could not produce a key".into())
        })?;
        Ok(Self {
            seed: Zeroizing::new(*seed),
            public: PublicKey::from_bytes(Algorithm::AigisSig2Sm3, &bytes)?,
        })
    }
}

pub(crate) fn keypair_from_seed(material: Zeroizing<Vec<u8>>) -> Result<KeyPair, Error> {
    if material.is_empty() || crate::is_all_zero_material(&material) {
        return Err(Error::KeyGen(
            "Aigis-Sig2-SM3 requires nonzero seed material".into(),
        ));
    }
    let mut seed = Zeroizing::new([0; iroha_aigis::SEED_BYTES]);
    hkdf::Hkdf::<sha2::Sha512>::new(Some(b"iroha:aigis-sig2-sm3:keygen:v1"), &material)
        .expand(b"iroha:aigis-sig2-sm3:keypair", seed.as_mut())
        .map_err(|_| Error::KeyGen("Aigis-Sig2-SM3 HKDF expansion failed".into()))?;
    KeyPair::from_private_key(PrivateKey::from_bytes(
        Algorithm::AigisSig2Sm3,
        seed.as_slice(),
    )?)
}

#[cfg(feature = "rand")]
pub(crate) fn random_keypair() -> Result<KeyPair, Error> {
    use rand_core::TryRng as _;
    let mut seed = Zeroizing::new([0; iroha_aigis::SEED_BYTES]);
    rand::rngs::SysRng
        .try_fill_bytes(seed.as_mut())
        .map_err(|err| Error::KeyGen(format!("Aigis-Sig2-SM3 OS RNG failed: {err}")))?;
    KeyPair::from_private_key(PrivateKey::from_bytes(
        Algorithm::AigisSig2Sm3,
        seed.as_slice(),
    )?)
}
