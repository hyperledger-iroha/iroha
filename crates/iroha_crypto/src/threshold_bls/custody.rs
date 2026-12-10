//! Global beacon seat secrets derived from a custody root and the certified session.
//!
//! A seat holds one long-term secret for the beacon, its 32-byte custody root,
//! in the same custody as its consensus key. Every secret of a DKG session is a
//! function of that root, the canonical session encoding and the seat, so a
//! process restored from any earlier disk image publishes the same dealer
//! commitment and receiver key it already published and seals the identical
//! envelope for identical associated data. Nothing here changes a byte another
//! validator verifies: commitments, proofs, receiver keys and envelopes have the
//! formats and checks of the random dealer; only their secret inputs differ.
//!
//! The derivation is normative for every implementation and is written down,
//! byte for byte, as D1 to D5 in the Makoto data model
//! (`ceremony/runtime/src/ceremony_owner.spec.mkt`). With `L.` standing for
//! `iroha.global-threshold-beacon.`:
//! - D1 `K = HKDF-SHA-256(salt "L.custody.v1", root,
//!   "L.custody-session.v1" || 00 || S || BE2(seat))`, 32 bytes, where `S` is
//!   the 186-byte canonical session encoding.
//! - `WIDE(K, label, c)`: the first nonzero `Expand(K, label || 00 || c ||
//!   BE1(k), 64) mod r` for `k = 0 ..= 255`, read big-endian.
//! - D2 `a(i, j) = WIDE(K, "L.custody-coefficient.v1", BE1(i) || BE1(j))`; the
//!   two blinding constants `a(0, 1)` and `a(0, 2)` are zero.
//! - D3 the proof nonce is `WIDE(K, "L.custody-pok-nonce.v1", SHA-256(T) ||
//!   BE32(a(0, 0)))`, `T` being the dealer proof challenge input before the
//!   nonce commitment.
//! - D4 `Expand(K, "L.custody-x25519.v1" || 00, 32)` is the X25519 secret and
//!   `Expand(K, "L.custody-mlkem768.v1" || 00, 64)` the ML-KEM-768 `d || z`.
//! - D5 `E = Expand(K, "L.custody-envelope-key.v1" || 00, 32)`; an envelope
//!   with associated data `A` uses `M = Expand(E, "L.custody-envelope.v1" || 00
//!   || SHA-256(A), 76)`: ephemeral X25519 secret, ML-KEM `m`, AEAD nonce.
//!
//! The root, D1, and the two values that feed ML-KEM (the D4 seed `d || z` and
//! the D5 `m`) live in `soranet_pq::custody`, which derives them under their
//! fixed labels and never returns them: no function takes ML-KEM coins, so a
//! derandomized key pair or ciphertext needs a root. This module derives the
//! rest through that session key.

use super::{
    AdaptiveThresholdBlsParameters, DAS_REN_PRIVATE_SHARE_CIPHERTEXT_BYTES_V1, DEALER_POK_DOMAIN_V1,
    DasRenDealerSecret, DasRenPrivateShare, DasRenSecretCoefficientsV1, MAX_DEALER_COEFFICIENTS_V1,
    THRESHOLD_BLS_PROTOCOL_VERSION_V1, THRESHOLD_BLS_PUBLIC_KEY_BYTES, ThresholdBlsError,
    ThresholdBlsPurpose, ValidatedDealerCommitment,
};
use crate::{
    encryption::{ChaCha20Poly1305, SymmetricEncryptor},
    hybrid::{self, HybridKemCiphertext, HybridKeyPair, HybridPublicKey, HybridSuite},
};
use blstrs::Scalar;
use group::ff::Field as _;
use sha2::{Digest as _, Sha256};
use soranet_pq::custody as kem;
use zeroize::Zeroizing;

/// Length of the canonical Norito encoding of a version-1 Global DKG session.
pub use soranet_pq::custody::DKG_CUSTODY_SESSION_BYTES_V1;

const COEFFICIENT_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-coefficient.v1";
const POK_NONCE_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-pok-nonce.v1";
const X25519_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-x25519.v1";

fn refused(_: kem::CustodyError) -> ThresholdBlsError {
    ThresholdBlsError::CustodyDerivation
}

/// The 32-byte custody root of one validator's beacon seat.
///
/// It is the same class of secret as the validator's consensus key and is held
/// in the same custody. Not cloneable, printable or serializable.
pub struct DkgCustodyRootV1 {
    root: kem::DkgCustodyRootV1,
}

impl DkgCustodyRootV1 {
    /// Take custody of a root.
    ///
    /// # Errors
    /// An all-zero root is refused.
    pub fn from_bytes(root: Zeroizing<[u8; 32]>) -> Result<Self, ThresholdBlsError> {
        kem::DkgCustodyRootV1::from_bytes(root)
            .map(|root| Self { root })
            .map_err(refused)
    }

    /// D1: the key of one seat in one certified session.
    ///
    /// `session` is the canonical encoding that follows the domain in every DKG
    /// signature preimage; `seat` is the one-based seat index.
    ///
    /// # Errors
    /// A session encoding of another length or seat zero is refused.
    pub fn session(&self, session: &[u8], seat: u16) -> Result<DkgCustodySessionV1, ThresholdBlsError> {
        self.root
            .session(session, seat)
            .map(|key| DkgCustodySessionV1 { key })
            .map_err(refused)
    }
}

/// The derived key of one seat in one session (D1).
pub struct DkgCustodySessionV1 {
    key: kem::DkgCustodySessionKeyV1,
}

impl DkgCustodySessionV1 {
    fn expand(&self, label: &[u8], context: &[&[u8]], out: &mut [u8]) -> Result<(), ThresholdBlsError> {
        self.key.expand(label, context, out).map_err(refused)
    }

    /// D4: the seat's receiver key pair.
    ///
    /// # Errors
    /// An all-zero derived seed or an ML-KEM failure is refused.
    pub fn receiver_key_pair(&self) -> Result<HybridKeyPair, ThresholdBlsError> {
        let mut x25519 = Zeroizing::new([0_u8; 32]);
        self.expand(X25519_LABEL_V1, &[], x25519.as_mut_slice())?;
        if x25519.iter().all(|&b| b == 0) {
            return Err(ThresholdBlsError::CustodyDerivation);
        }
        HybridKeyPair::from_custody(&x25519, &self.key)
            .map_err(|_| ThresholdBlsError::CustodyDerivation)
    }

    /// D2 and D3: the seat's dealer polynomial and its validated commitment.
    ///
    /// # Errors
    /// Every check of [`DasRenDealerSecret::from_coefficients`] applies.
    pub fn dealer<P: ThresholdBlsPurpose>(
        &self,
        parameters: &AdaptiveThresholdBlsParameters<P>,
    ) -> Result<(DasRenDealerSecret<P>, ValidatedDealerCommitment<P>), ThresholdBlsError> {
        let degree = usize::from(parameters.session().threshold());
        if degree == 0 || degree > MAX_DEALER_COEFFICIENTS_V1 {
            return Err(ThresholdBlsError::InvalidCoefficientCommitment);
        }
        let mut values = Zeroizing::new([[[0_u8; 32]; 3]; MAX_DEALER_COEFFICIENTS_V1]);
        for (i, triple) in values.iter_mut().enumerate().take(degree) {
            let i = u8::try_from(i).map_err(|_| ThresholdBlsError::InvalidCoefficientCommitment)?;
            for j in 0..3_u8 {
                if i == 0 && j != 0 {
                    continue;
                }
                let scalar = self.wide(COEFFICIENT_LABEL_V1, &[&[i, j]])?;
                triple[usize::from(j)] = scalar.to_bytes_be();
            }
        }
        let coefficients = DasRenSecretCoefficientsV1::new(values, degree)?;
        let dealer_index = self.key.seat();
        DasRenDealerSecret::from_coefficients_with_nonce(
            parameters,
            dealer_index,
            coefficients,
            |commitments, constant| {
                let mut prefix = Sha256::new();
                prefix.update(DEALER_POK_DOMAIN_V1);
                prefix.update(THRESHOLD_BLS_PROTOCOL_VERSION_V1.to_be_bytes());
                prefix.update(parameters.digest());
                prefix.update(parameters.session().canonical_bytes());
                prefix.update(dealer_index.to_be_bytes());
                let count = u32::try_from(commitments.len())
                    .map_err(|_| ThresholdBlsError::InvalidCoefficientCommitment)?;
                prefix.update(count.to_be_bytes());
                for commitment in commitments {
                    let commitment: &[u8; THRESHOLD_BLS_PUBLIC_KEY_BYTES] = commitment;
                    prefix.update(commitment);
                }
                let context: [u8; 32] = prefix.finalize().into();
                let rho = self.wide(POK_NONCE_LABEL_V1, &[&context, constant])?;
                Ok(Zeroizing::new(rho.to_bytes_be()))
            },
        )
    }

    /// D5: the key from which every envelope's randomness is derived.
    ///
    /// # Errors
    /// Fails only if HKDF refuses the output length.
    pub fn envelope_key(&self) -> Result<DkgCustodyEnvelopeKeyV1, ThresholdBlsError> {
        self.key
            .envelope_key()
            .map(|key| DkgCustodyEnvelopeKeyV1 { key })
            .map_err(refused)
    }

    /// `WIDE`: the first nonzero 64-byte expansion reduced modulo r.
    fn wide(&self, label: &[u8], context: &[&[u8]]) -> Result<Scalar, ThresholdBlsError> {
        if context.len() > 3 {
            return Err(ThresholdBlsError::CustodyDerivation);
        }
        let mut wide = Zeroizing::new([0_u8; 64]);
        for counter in 0..=u8::MAX {
            let counter = [counter];
            let mut parts: [&[u8]; 4] = [&[], &[], &[], &[]];
            for (slot, part) in parts.iter_mut().zip(context) {
                *slot = part;
            }
            parts[context.len()] = &counter;
            self.expand(label, &parts[..1 + context.len()], wide.as_mut_slice())?;
            let scalar = reduce_wide(&wide);
            if scalar != Scalar::from(0_u64) {
                return Ok(scalar);
            }
        }
        Err(ThresholdBlsError::CustodyDerivation)
    }
}

/// The per-seat key of D5. Not cloneable, printable or serializable.
pub struct DkgCustodyEnvelopeKeyV1 {
    key: kem::DkgCustodyEnvelopeKeyV1,
}

/// Seal one private share with the envelope values of D5.
///
/// The same key, share, recipient and associated data always give the same
/// bytes; another `aad` (for example a later delivery height) gives a fresh
/// encryption of the same share. The format is that of
/// [`super::seal_das_ren_private_share`] and opens with
/// [`super::open_das_ren_private_share`].
///
/// # Errors
/// Empty associated data, all-zero derived values, an all-zero X25519 shared
/// secret or an encryption failure are refused.
pub fn seal_das_ren_private_share_derived<P: ThresholdBlsPurpose>(
    share: &DasRenPrivateShare<P>,
    recipient: &HybridPublicKey,
    aad: &[u8],
    envelope: &DkgCustodyEnvelopeKeyV1,
) -> Result<
    (
        HybridKemCiphertext,
        [u8; DAS_REN_PRIVATE_SHARE_CIPHERTEXT_BYTES_V1],
    ),
    ThresholdBlsError,
> {
    if aad.is_empty() {
        return Err(ThresholdBlsError::PrivateShareEncryption);
    }
    let (ephemeral, nonce) = envelope
        .key
        .envelope_values(aad)
        .map_err(|_| ThresholdBlsError::PrivateShareEncryption)?;
    let (kem, derived) = hybrid::encapsulate_custody(
        HybridSuite::X25519MlKem768ChaCha20Poly1305,
        recipient,
        &envelope.key,
        aad,
        &ephemeral,
    )
    .map_err(|_| ThresholdBlsError::PrivateShareEncryption)?;
    let key = Zeroizing::new(derived.encryption_key());
    let encryptor = SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(&key[..])
        .map_err(|_| ThresholdBlsError::PrivateShareEncryption)?;
    let components = share.components_for_authenticated_encryption();
    let mut plaintext = Zeroizing::new([0_u8; 96]);
    for (offset, component) in components.iter().enumerate() {
        plaintext[offset * 32..(offset + 1) * 32].copy_from_slice(component);
    }
    let body = Zeroizing::new(
        encryptor
            .encrypt(&nonce[..], aad, &plaintext[..])
            .map_err(|_| ThresholdBlsError::PrivateShareEncryption)?,
    );
    if body.len() != DAS_REN_PRIVATE_SHARE_CIPHERTEXT_BYTES_V1 - 12 {
        return Err(ThresholdBlsError::PrivateShareEncryption);
    }
    let mut out = [0_u8; DAS_REN_PRIVATE_SHARE_CIPHERTEXT_BYTES_V1];
    out[..12].copy_from_slice(&nonce);
    out[12..].copy_from_slice(&body);
    Ok((kem, out))
}

/// A 64-byte big-endian integer modulo r, eight bytes at a time.
fn reduce_wide(wide: &[u8; 64]) -> Scalar {
    let shift = Scalar::from(1_u64 << 32).square();
    let mut acc = Scalar::from(0_u64);
    for chunk in wide.chunks_exact(8) {
        let mut limb = [0_u8; 8];
        limb.copy_from_slice(chunk);
        acc = acc * shift + Scalar::from(u64::from_be_bytes(limb));
    }
    acc
}

#[cfg(test)]
mod tests;
