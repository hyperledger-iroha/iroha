//! Shared Sumeragi signing allowlist and suite-specific proofs of possession.
use crate::{Algorithm, Error, PrivateKey, PublicKey};
#[cfg(feature = "pqc")]
use crate::{MlDsaSuite, Signature};

/// `TAG_SIG` of `specs/sumeragi.md` §3.1.
pub(crate) const TAG_SIG: &[u8] = b"sumeragi/sig";
/// Statement tag of the RS16 availability manifest and rows (`specs/sumeragi.md` §12.8).
pub(crate) const TAG_AVAILABILITY_SIGN: &[u8] = b"sumeragi/availability/sign";
/// `TAG_SIG ‖ kind ‖ I ‖ be64(epoch) ‖ epoch_context`.
pub(crate) const SIG_PREFIX_LEN: usize = TAG_SIG.len() + 1 + 32 + 8 + 32;
/// Offset of the `enc(hq)` discriminant in a timeout preimage.
pub(crate) const TIMEOUT_HQ_OFFSET: usize = SIG_PREFIX_LEN + 8 + 8;

/// One row of the consensus allowlist (`specs/sumeragi.md` §1 item 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConsensusContext {
    /// `prop_preimage`: `TAG_SIG ‖ 0x01`, 165 bytes.
    Proposal,
    /// `vote_preimage(0x02, …)`: `TAG_SIG ‖ 0x02`, 165 bytes.
    Prepare,
    /// `vote_preimage(0x03, …)`: `TAG_SIG ‖ 0x03`, 165 bytes (frozen, `specs/sumeragi.md` §3.3.1).
    Commit,
    /// `tmo_preimage(…, None)`: `TAG_SIG ‖ 0x04`, 102 bytes with byte 101 = `0x00`.
    TimeoutWithoutHighQc,
    /// `tmo_preimage(…, Some(hq))`: `TAG_SIG ‖ 0x04`, 110 bytes with byte 101 = `0x01`.
    TimeoutWithHighQc,
    /// `echo_preimage`: `TAG_SIG ‖ 0x05`, 101 bytes.
    Echo,
    /// RS16 `statement(0)`: `"sumeragi/availability/sign" ‖ 0x00`, 179 bytes.
    AvailabilityManifest,
    /// RS16 `statement(1) ‖ be32(i) ‖ be32(len) ‖ row_hash`: `… ‖ 0x01`, 219 bytes.
    AvailabilityRow,
}

impl ConsensusContext {
    /// Every allowlist row, in table order.
    pub const ALL: [Self; 8] = [
        Self::Proposal,
        Self::Prepare,
        Self::Commit,
        Self::TimeoutWithoutHighQc,
        Self::TimeoutWithHighQc,
        Self::Echo,
        Self::AvailabilityManifest,
        Self::AvailabilityRow,
    ];

    /// The row that `preimage` matches exactly, or `None` if it is not allowlisted.
    #[must_use]
    pub fn of_preimage(preimage: &[u8]) -> Option<Self> {
        if let Some(rest) = preimage.strip_prefix(TAG_SIG) {
            let context = match (rest.first().copied()?, preimage.len()) {
                (0x01, 165) => Self::Proposal,
                (0x02, 165) => Self::Prepare,
                (0x03, 165) => Self::Commit,
                (0x04, 102) if preimage[TIMEOUT_HQ_OFFSET] == 0x00 => Self::TimeoutWithoutHighQc,
                (0x04, 110) if preimage[TIMEOUT_HQ_OFFSET] == 0x01 => Self::TimeoutWithHighQc,
                (0x05, 101) => Self::Echo,
                _ => return None,
            };
            return Some(context);
        }
        let rest = preimage.strip_prefix(TAG_AVAILABILITY_SIGN)?;
        match (rest.first().copied()?, preimage.len()) {
            (0x00, 179) => Some(Self::AvailabilityManifest),
            (0x01, 219) => Some(Self::AvailabilityRow),
            _ => None,
        }
    }

    /// The exact preimage length of this row.
    #[must_use]
    pub const fn preimage_len(self) -> usize {
        match self {
            Self::Proposal | Self::Prepare | Self::Commit => 165,
            Self::TimeoutWithoutHighQc => 102,
            Self::TimeoutWithHighQc => 110,
            Self::Echo => 101,
            Self::AvailabilityManifest => 179,
            Self::AvailabilityRow => 219,
        }
    }
}

#[cfg(feature = "pqc")]
const VOTE: &[u8] = b"iroha.sumeragi.consensus.v1";
#[cfg(feature = "pqc")]
const POP: &[u8] = b"iroha.sumeragi.validator-pop.v1";

#[cfg(feature = "pqc")]
fn sign(private: &PrivateKey, context: &[u8], message: &[u8]) -> Result<Vec<u8>, Error> {
    use crate::secrecy::ExposeSecret as _;
    let crate::PrivateKeyInner::MlDsa(key) = private.0.expose_secret() else {
        return Err(Error::BadSignature);
    };
    if private.algorithm() != Algorithm::MlDsa {
        return Err(Error::BadSignature);
    }
    soranet_pq::sign_mldsa_deterministic(MlDsaSuite::MlDsa65, key.as_secret(), context, message)
        .map(soranet_pq::MlDsaSignature::into_bytes)
        .map_err(|e| Error::Signing(e.to_string()))
}

/// Produce a deterministic, domain-separated signature for durable Sumeragi replay.
///
/// # Errors
/// Rejects messages outside the protocol allowlist and keys other than ML-DSA-65.
#[cfg(feature = "pqc")]
pub fn consensus_sign_mldsa(private: &PrivateKey, preimage: &[u8]) -> Result<Signature, Error> {
    ConsensusContext::of_preimage(preimage).ok_or(Error::BadSignature)?;
    sign(private, VOTE, preimage).map(|bytes| Signature::from_bytes(&bytes))
}

/// Verify one ML-DSA-65 consensus vote or availability statement.
#[cfg(feature = "pqc")]
#[must_use]
pub fn consensus_verify_mldsa(key: &[u8], preimage: &[u8], signature: &[u8]) -> bool {
    ConsensusContext::of_preimage(preimage).is_some()
        && soranet_pq::verify_mldsa(MlDsaSuite::MlDsa65, key, VOTE, preimage, signature).is_ok()
}

/// Verify proof of possession in the suite selected by the validator identity.
///
/// # Errors
/// Rejects unsupported identities, wrong proofs and malformed keys.
pub fn consensus_pop_verify(public: &PublicKey, proof: &[u8]) -> Result<(), Error> {
    match public.try_algorithm().map_err(|_| Error::BadSignature)? {
        #[cfg(feature = "bls")]
        Algorithm::BlsNormal => crate::bls_normal_pop_verify(public, proof),
        #[cfg(feature = "pqc")]
        Algorithm::MlDsa => {
            let (_, key) = public.try_to_bytes().map_err(|_| Error::BadSignature)?;
            soranet_pq::verify_mldsa(MlDsaSuite::MlDsa65, key, POP, key, proof)
                .map_err(|_| Error::BadSignature)
        }
        _ => Err(Error::BadSignature),
    }
}

/// Produce a proof bound to the exact validator key, independently of the vote domain.
///
/// # Errors
/// Rejects unsupported validator suites or invalid secret keys.
pub fn consensus_pop_prove(private: &PrivateKey) -> Result<Vec<u8>, Error> {
    match private.algorithm() {
        #[cfg(feature = "bls")]
        Algorithm::BlsNormal => crate::bls_normal_pop_prove(private),
        #[cfg(feature = "pqc")]
        Algorithm::MlDsa => {
            let public = PublicKey::from_private_key(private)?;
            sign(private, POP, public.to_bytes().1)
        }
        _ => Err(Error::BadSignature),
    }
}

#[cfg(all(test, feature = "pqc"))]
mod tests {
    use super::*;

    #[test]
    fn validator_keys_prove_possession_and_replay_only_consensus_statements() {
        let key = crate::KeyPair::try_from_seed(vec![73; 32], Algorithm::MlDsa).unwrap();
        let other = crate::KeyPair::try_from_seed(vec![74; 32], Algorithm::MlDsa).unwrap();
        let public = key.public_key();
        let proof = consensus_pop_prove(key.private_key()).unwrap();
        consensus_pop_verify(public, &proof).unwrap();
        assert!(consensus_pop_verify(other.public_key(), &proof).is_err());
        assert_eq!(consensus_pop_prove(key.private_key()).unwrap(), proof);
        let mut vote = b"sumeragi/sig\x03".to_vec();
        vote.resize(165, 1);
        let sig = consensus_sign_mldsa(key.private_key(), &vote).unwrap();
        assert_eq!(
            sig.payload(),
            consensus_sign_mldsa(key.private_key(), &vote)
                .unwrap()
                .payload()
        );
        assert!(consensus_verify_mldsa(
            public.to_bytes().1,
            &vote,
            sig.payload()
        ));
        assert!(consensus_pop_verify(public, sig.payload()).is_err());
        assert!(sig.verify(public, &vote).is_err());
        vote[164] ^= 1;
        assert!(!consensus_verify_mldsa(
            public.to_bytes().1,
            &vote,
            sig.payload()
        ));
        assert!(consensus_sign_mldsa(key.private_key(), &vote[..164]).is_err());
    }
}
