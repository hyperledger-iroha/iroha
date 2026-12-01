//! FIPS 204 ML-DSA-87 keys and signatures for explicitly selected protocols.
//!
//! These fixed-width identities are separate from the algorithm registry used
//! by first-release account keys and ordinary transaction signatures.

/// Encoded ML-DSA-87 verification key width.
pub const PUBLIC_KEY_BYTES: usize = 2_592;
/// Encoded ML-DSA-87 detached signature width.
pub const SIGNATURE_BYTES: usize = 4_627;
/// Encoded ML-DSA-87 expanded signing key width.
pub const SECRET_KEY_BYTES: usize = 4_896;

/// Rejection from the borrowed, fixed-suite verification interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VerificationError {
    /// The key has the wrong width or contains only zeroes.
    #[error("invalid ML-DSA-87 public key")]
    PublicKey,
    /// The signature has the wrong width, contains only zeroes, or fails verification.
    #[error("invalid ML-DSA-87 signature")]
    Signature,
    /// FIPS 204 contexts are at most 255 bytes.
    #[error("ML-DSA-87 context is longer than 255 bytes")]
    Context,
    /// The local binary has no native FIPS 204 verifier.
    #[error("ML-DSA-87 verification implementation unavailable")]
    Unavailable,
}

/// Borrowed, structurally validated verification key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicKey<'a>(&'a [u8; PUBLIC_KEY_BYTES]);

impl<'a> PublicKey<'a> {
    /// Borrow a FIPS 204 public key after checking its fixed geometry.
    ///
    /// # Errors
    /// Rejects a wrong width or all-zero material.
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, VerificationError> {
        let bytes: &[u8; PUBLIC_KEY_BYTES] =
            bytes.try_into().map_err(|_| VerificationError::PublicKey)?;
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(VerificationError::PublicKey);
        }
        Ok(Self(bytes))
    }

    /// Borrow the original FIPS 204 encoding.
    pub const fn as_bytes(self) -> &'a [u8; PUBLIC_KEY_BYTES] {
        self.0
    }

    /// Verify an exact FIPS 204 message and context with the native verifier.
    ///
    /// # Errors
    /// Rejects unsupported verification, oversized contexts and failed signatures.
    pub fn verify(
        self,
        context: &[u8],
        message: &[u8],
        signature: Signature<'_>,
    ) -> Result<(), VerificationError> {
        if context.len() > usize::from(u8::MAX) {
            return Err(VerificationError::Context);
        }
        #[cfg(feature = "pqc")]
        {
            soranet_pq::verify_mldsa(SUITE, self.0, context, message, signature.0)
                .map_err(|_| VerificationError::Signature)
        }
        #[cfg(not(feature = "pqc"))]
        {
            let _ = (message, signature);
            Err(VerificationError::Unavailable)
        }
    }
}

/// Borrowed, structurally validated detached signature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Signature<'a>(&'a [u8; SIGNATURE_BYTES]);

impl<'a> Signature<'a> {
    /// Borrow a FIPS 204 signature after checking its fixed geometry.
    ///
    /// # Errors
    /// Rejects a wrong width or all-zero material.
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, VerificationError> {
        let bytes: &[u8; SIGNATURE_BYTES] =
            bytes.try_into().map_err(|_| VerificationError::Signature)?;
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(VerificationError::Signature);
        }
        Ok(Self(bytes))
    }

    /// Borrow the original FIPS 204 encoding.
    pub const fn as_bytes(self) -> &'a [u8; SIGNATURE_BYTES] {
        self.0
    }
}

#[cfg(feature = "pqc")]
const SUITE: soranet_pq::MlDsaSuite = soranet_pq::MlDsaSuite::MlDsa87;

/// A shared ML-DSA-87 signing key and its validated public key. The final
/// owner's drop wipes the expanded secret.
#[cfg(feature = "pqc")]
#[derive(Clone, Debug)]
pub struct KeyPair(std::sync::Arc<soranet_pq::MlDsaKeyPair>);

#[cfg(feature = "pqc")]
impl KeyPair {
    /// Derive an Iroha ML-DSA-87 key from non-empty, nonzero seed material.
    ///
    /// # Errors
    /// Rejects invalid seed material or failure in native key generation.
    pub fn from_seed(seed: &[u8]) -> Result<Self, crate::Error> {
        use hkdf::Hkdf;
        use sha2::Sha512;
        use zeroize::Zeroizing;

        if seed.is_empty() || seed.iter().all(|byte| *byte == 0) {
            return Err(crate::Error::KeyGen(
                "invalid ML-DSA-87 seed material".into(),
            ));
        }
        let mut fips_seed = Zeroizing::new([0; 32]);
        Hkdf::<Sha512>::new(Some(b"iroha:ml-dsa:keygen:v1"), seed)
            .expand(b"iroha:ml-dsa-87:fips204:keypair", fips_seed.as_mut())
            .map_err(|_| crate::Error::KeyGen("ML-DSA-87 seed expansion failed".into()))?;
        Self::from_fips_seed(&fips_seed).map_err(|error| crate::Error::KeyGen(error.to_string()))
    }

    /// Derive a keypair from its exact 32-byte FIPS 204 seed.
    ///
    /// # Errors
    /// Rejects an inert seed or an inconsistent generated keypair.
    pub fn from_fips_seed(seed: &[u8; 32]) -> Result<Self, soranet_pq::MlDsaError> {
        soranet_pq::generate_mldsa_keypair_from_fips_seed(SUITE, seed)
            .map(|pair| Self(std::sync::Arc::new(pair)))
    }

    /// Generate a new keypair from operating-system entropy.
    ///
    /// # Errors
    /// Returns a native entropy or key-generation error.
    pub fn generate() -> Result<Self, soranet_pq::MlDsaError> {
        soranet_pq::generate_mldsa_keypair_from_os(SUITE)
            .map(|pair| Self(std::sync::Arc::new(pair)))
    }

    /// Recover the public key and validate every committed component of the
    /// expanded private key before retaining it.
    ///
    /// # Errors
    /// Rejects wrong-width or inconsistent secret material.
    pub fn from_secret_key(bytes: &[u8]) -> Result<Self, soranet_pq::MlDsaError> {
        let public_key = soranet_pq::mldsa_public_key_from_secret_key(SUITE, bytes)?;
        Ok(Self(std::sync::Arc::new(soranet_pq::MlDsaKeyPair {
            public_key,
            secret_key: zeroize::Zeroizing::new(bytes.to_vec()),
        })))
    }

    /// Borrow this pair's validated public key.
    pub fn public_key(&self) -> PublicKey<'_> {
        PublicKey(
            self.0
                .public_key()
                .try_into()
                .expect("validated ML-DSA-87 key width"),
        )
    }

    /// Borrow the expanded FIPS 204 signing key for an explicit private export.
    pub fn secret_key_bytes(&self) -> &[u8] {
        self.0.secret_key()
    }

    /// Sign an exact message under the supplied context with hedged OS entropy.
    ///
    /// # Errors
    /// Propagates FIPS 204 context, native signing and entropy errors.
    pub fn sign(
        &self,
        context: &[u8],
        message: &[u8],
    ) -> Result<soranet_pq::MlDsaSignature, soranet_pq::MlDsaError> {
        soranet_pq::sign_mldsa_from_os(SUITE, self.0.secret_key(), context, message)
    }

    /// Sign using a caller-owned hedged generator.
    ///
    /// # Errors
    /// Propagates FIPS 204 context and native signing errors.
    pub fn sign_with_hedged_rng(
        &self,
        context: &[u8],
        message: &[u8],
        rng: &mut soranet_pq::HedgedChaCha20Rng,
    ) -> Result<soranet_pq::MlDsaSignature, soranet_pq::MlDsaError> {
        soranet_pq::sign_mldsa(SUITE, self.0.secret_key(), context, message, rng)
    }
}

#[cfg(test)]
#[path = "mldsa87_tests.rs"]
mod tests;
