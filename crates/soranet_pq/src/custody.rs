//! Global beacon custody root and the derivations that feed ML-KEM.
//!
//! A beacon seat holds one long-term secret, its 32-byte custody root, in the
//! same custody as its consensus key. The Global beacon custody derivation
//! (D1 to D5 of the Makoto data model's `ceremony/runtime/src/ceremony_owner.spec.mkt`,
//! implemented by `iroha_crypto::threshold_bls::custody`) makes every secret of
//! a DKG session a function of that root, the canonical session encoding and
//! the seat. This module holds the root and the parts of the derivation whose
//! outputs are ML-KEM inputs: the key-generation seed `d || z` (D4) and the
//! encapsulation randomness `m` (D5). Both are derived inside this module
//! under fixed labels and never leave it.
//!
//! No public function of this crate takes ML-KEM coins. A derandomized
//! ML-KEM key pair or ciphertext therefore requires a [`DkgCustodyRootV1`],
//! and its coins are an HKDF output under a fixed label: a caller cannot choose
//! them. [`DkgCustodySessionKeyV1::expand`] serves the other labels of the
//! derivation and refuses the two whose outputs feed ML-KEM.
//!
//! ```compile_fail
//! // The raw-coins entry points of an earlier draft do not exist.
//! use soranet_pq::mlkem_encaps_internal_derandomized_into;
//! ```
//!
//! ```compile_fail
//! use soranet_pq::mlkem_keygen_internal_derandomized_into;
//! ```
//!
//! ```compile_fail
//! // An envelope key comes only from a session key, never from bytes.
//! let key = soranet_pq::custody::DkgCustodyEnvelopeKeyV1 { key: [1; 32].into() };
//! ```

use ::hkdf::Hkdf;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::mlkem::{
    MlKemSuite, encapsulate_mlkem_from_coins_into, generate_mlkem_keypair_from_coins_into,
};

/// Length of the canonical Norito encoding of a version-1 Global DKG session.
pub const DKG_CUSTODY_SESSION_BYTES_V1: usize = 186;

const CUSTODY_SALT_V1: &[u8] = b"iroha.global-threshold-beacon.custody.v1";
const SESSION_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-session.v1";
const MLKEM_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-mlkem768.v1";
const ENVELOPE_KEY_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-envelope-key.v1";
const ENVELOPE_LABEL_V1: &[u8] = b"iroha.global-threshold-beacon.custody-envelope.v1";

/// A custody derivation refused its input or produced inert material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustodyError {
    /// The root is all zero.
    #[error("beacon custody root is all zero")]
    InertRoot,
    /// The session encoding has another length, or the seat is zero.
    #[error("beacon custody session encoding or seat refused")]
    Binding,
    /// The label is one whose output feeds ML-KEM.
    #[error("beacon custody label reserved for ML-KEM inputs")]
    ReservedLabel,
    /// HKDF refused the requested output length.
    #[error("beacon custody expansion refused its output length")]
    Expand,
    /// A derived value is all zero.
    #[error("beacon custody derivation produced inert material")]
    InertMaterial,
    /// ML-KEM refused the recipient key, an output buffer or the derived input.
    #[error("ML-KEM refused a beacon custody operation")]
    MlKem,
}

/// The 32-byte custody root of one validator's beacon seat.
///
/// The same class of secret as the validator's consensus key, held in the
/// same custody. Not cloneable, printable or serializable.
pub struct DkgCustodyRootV1 {
    root: Zeroizing<[u8; 32]>,
}

impl DkgCustodyRootV1 {
    /// Take custody of a root.
    ///
    /// # Errors
    /// An all-zero root is refused.
    pub fn from_bytes(root: Zeroizing<[u8; 32]>) -> Result<Self, CustodyError> {
        if root.iter().all(|&byte| byte == 0) {
            return Err(CustodyError::InertRoot);
        }
        Ok(Self { root })
    }

    /// D1: `K = HKDF-SHA-256(salt "…custody.v1", root, "…custody-session.v1"
    /// || 00 || S || BE2(seat))`, the key of one seat in one certified session.
    ///
    /// `session` is the 186-byte canonical session encoding `S`; `seat` is the
    /// one-based seat index.
    ///
    /// # Errors
    /// A session encoding of another length or seat zero is refused.
    pub fn session(&self, session: &[u8], seat: u16) -> Result<DkgCustodySessionKeyV1, CustodyError> {
        if session.len() != DKG_CUSTODY_SESSION_BYTES_V1 || seat == 0 {
            return Err(CustodyError::Binding);
        }
        let hkdf = Hkdf::<Sha256>::new(Some(CUSTODY_SALT_V1), self.root.as_slice());
        let mut key = Zeroizing::new([0_u8; 32]);
        hkdf.expand_multi_info(
            &[SESSION_LABEL_V1, &[0], session, &seat.to_be_bytes()],
            key.as_mut_slice(),
        )
        .map_err(|_| CustodyError::Expand)?;
        Ok(DkgCustodySessionKeyV1 { key, seat })
    }
}

/// The derived key `K` of one seat in one session (D1). Not cloneable,
/// printable or serializable.
pub struct DkgCustodySessionKeyV1 {
    key: Zeroizing<[u8; 32]>,
    seat: u16,
}

impl DkgCustodySessionKeyV1 {
    /// The one-based seat this key was derived for.
    #[must_use]
    pub fn seat(&self) -> u16 {
        self.seat
    }

    /// `Expand(K, label || 00 || context…, out.len())` for the labels of D2, D3
    /// and the X25519 secret of D4.
    ///
    /// # Errors
    /// The ML-KEM seed label and the envelope-key label are refused, as is an
    /// output length HKDF refuses.
    pub fn expand(&self, label: &[u8], context: &[&[u8]], out: &mut [u8]) -> Result<(), CustodyError> {
        if label == MLKEM_LABEL_V1 || label == ENVELOPE_KEY_LABEL_V1 {
            return Err(CustodyError::ReservedLabel);
        }
        let mut parts: [&[u8]; 6] = [label, &[0], &[], &[], &[], &[]];
        if context.len() > parts.len() - 2 {
            return Err(CustodyError::Expand);
        }
        for (slot, part) in parts[2..].iter_mut().zip(context) {
            *slot = part;
        }
        expand(&self.key, &parts[..2 + context.len()], out)
    }

    /// D4: the ML-KEM key pair from `d || z = Expand(K, "…custody-mlkem768.v1"
    /// || 00, 64)` by FIPS 203 `ML-KEM.KeyGen_internal`.
    ///
    /// # Errors
    /// Wrong output lengths, an all-zero seed or a backend failure are refused;
    /// the secret output is erased on error.
    pub fn mlkem_keypair_into(
        &self,
        suite: MlKemSuite,
        public_key: &mut [u8],
        secret_key: &mut [u8],
    ) -> Result<(), CustodyError> {
        let mut seed = Zeroizing::new([0_u8; 64]);
        expand(&self.key, &[MLKEM_LABEL_V1, &[0]], seed.as_mut_slice())?;
        generate_mlkem_keypair_from_coins_into(suite, &seed, public_key, secret_key)
            .map_err(|_| CustodyError::MlKem)
    }

    /// D5: `E = Expand(K, "…custody-envelope-key.v1" || 00, 32)`.
    ///
    /// # Errors
    /// Fails only if HKDF refuses the output length.
    pub fn envelope_key(&self) -> Result<DkgCustodyEnvelopeKeyV1, CustodyError> {
        let mut key = Zeroizing::new([0_u8; 32]);
        expand(&self.key, &[ENVELOPE_KEY_LABEL_V1, &[0]], key.as_mut_slice())?;
        Ok(DkgCustodyEnvelopeKeyV1 { key })
    }
}

/// The per-seat envelope key `E` of D5. Not cloneable, printable or
/// serializable, and constructed only by [`DkgCustodySessionKeyV1::envelope_key`].
pub struct DkgCustodyEnvelopeKeyV1 {
    key: Zeroizing<[u8; 32]>,
}

impl DkgCustodyEnvelopeKeyV1 {
    /// `M = Expand(E, "…custody-envelope.v1" || 00 || SHA-256(aad), 76)`.
    fn material(&self, aad: &[u8]) -> Result<Zeroizing<[u8; 76]>, CustodyError> {
        if aad.is_empty() {
            return Err(CustodyError::Binding);
        }
        let digest: [u8; 32] = Sha256::digest(aad).into();
        let mut material = Zeroizing::new([0_u8; 76]);
        expand(
            &self.key,
            &[ENVELOPE_LABEL_V1, &[0], &digest],
            material.as_mut_slice(),
        )?;
        Ok(material)
    }

    /// The envelope values of D5 outside ML-KEM: the ephemeral X25519 secret
    /// `M[0..32]` and the AEAD nonce `M[64..76]`.
    ///
    /// # Errors
    /// Empty associated data or an all-zero ephemeral secret are refused.
    pub fn envelope_values(&self, aad: &[u8]) -> Result<(Zeroizing<[u8; 32]>, [u8; 12]), CustodyError> {
        let material = self.material(aad)?;
        let mut ephemeral = Zeroizing::new([0_u8; 32]);
        ephemeral.copy_from_slice(&material[..32]);
        if ephemeral.iter().all(|&byte| byte == 0) {
            return Err(CustodyError::InertMaterial);
        }
        let mut nonce = [0_u8; 12];
        nonce.copy_from_slice(&material[64..76]);
        Ok((ephemeral, nonce))
    }

    /// D5 within ML-KEM: FIPS 203 `ML-KEM.Encaps_internal(ek, m)` with
    /// `m = M[32..64]` derived here from `aad`. The same key, recipient and
    /// associated data always give the same ciphertext and shared secret.
    ///
    /// # Errors
    /// Empty associated data, an invalid recipient key, wrong output lengths,
    /// an all-zero `m` or a backend failure are refused; the shared-secret
    /// output is erased on error.
    pub fn mlkem_encapsulate_into(
        &self,
        suite: MlKemSuite,
        public_key: &[u8],
        aad: &[u8],
        shared_secret: &mut [u8],
        ciphertext: &mut [u8],
    ) -> Result<(), CustodyError> {
        let material = self.material(aad)?;
        let mut m = Zeroizing::new([0_u8; 32]);
        m.copy_from_slice(&material[32..64]);
        encapsulate_mlkem_from_coins_into(suite, public_key, &m, shared_secret, ciphertext)
            .map_err(|_| CustodyError::MlKem)
    }
}

fn expand(prk: &[u8; 32], parts: &[&[u8]], out: &mut [u8]) -> Result<(), CustodyError> {
    Hkdf::<Sha256>::from_prk(prk)
        .map_err(|_| CustodyError::Expand)?
        .expand_multi_info(parts, out)
        .map_err(|_| CustodyError::Expand)
}

#[cfg(test)]
mod tests;
