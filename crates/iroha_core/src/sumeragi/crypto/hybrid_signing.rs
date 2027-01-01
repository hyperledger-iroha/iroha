//! Local validator custody for the paired consensus signing context.
//! Native ML-DSA keys and this context must never be interchanged.
use super::{Algorithm, KeyPair, PrivateKey, SigningError, consensus};

/// Deterministic ML-DSA-65 half for the paired consensus suite.
/// Borrows the original key owner. No key path, live role or suite is selected.
pub struct MlDsaSigner<'a> {
    public: iroha_sumeragi::pq::PqPublicKey,
    private: &'a PrivateKey,
}

impl<'a> MlDsaSigner<'a> {
    /// Borrow a dedicated ML-DSA-65 consensus key.
    ///
    /// # Errors
    /// Refuses other key kinds and malformed or non-65 public keys.
    pub fn new(pair: &'a KeyPair) -> Result<Self, SigningError> {
        let (algorithm, payload) = pair
            .public_key()
            .try_to_bytes()
            .map_err(|_| SigningError::InvalidInput)?;
        if algorithm != Algorithm::MlDsa
            || pair.private_key().algorithm() != Algorithm::MlDsa
            || payload.len() != iroha_crypto::mldsa_consensus::PUBLIC_KEY_LEN
        {
            return Err(SigningError::InvalidInput);
        }
        let public = iroha_sumeragi::pq::PqPublicKey::new(payload.to_vec())
            .map_err(|_| SigningError::InvalidInput)?;
        Ok(Self {
            public,
            private: pair.private_key(),
        })
    }
}

impl iroha_sumeragi::pq::PqSigner for MlDsaSigner<'_> {
    fn pq_public_key(&self) -> &iroha_sumeragi::pq::PqPublicKey {
        &self.public
    }

    fn pq_sign(&self, preimage: &[u8]) -> Result<iroha_sumeragi::pq::PqSignature, SigningError> {
        use consensus::ConsensusContext;
        // The original RS16 table keeps one BLS signature per row.
        if matches!(
            ConsensusContext::of_preimage(preimage),
            None | Some(ConsensusContext::AvailabilityRow)
        ) {
            return Err(SigningError::InvalidInput);
        }
        iroha_crypto::mldsa_consensus::sign(self.private, preimage)
            .map(iroha_sumeragi::pq::PqSignature)
            .map_err(|_| SigningError::Refused)
    }
}
