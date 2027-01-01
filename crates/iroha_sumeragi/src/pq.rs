//! The ML-DSA half of the hybrid consensus signature suite.
//!
//! `specs/sumeragi_pq_finality.md` (sections 4.1 to 4.7) specifies the hybrid suite. Under it every
//! proposal, vote, timeout and Echo carries a BLS signature and an ML-DSA-65 signature over the same
//! allowlisted preimage. Every PrepareQC, CommitQC and TimeoutCert carries the BLS aggregate and
//! exactly one ML-DSA signature per signer, in ascending signer index. This module holds the
//! ML-DSA half as pure components:
//!
//! - [`PqPublicKey`], [`PqSignature`] and [`PqSignatures`], the wire values;
//! - [`PqRoster`], the ML-DSA keys aligned to the canonical seats of one committee;
//! - [`PqCrypto`] and [`PqSigner`], the verification and signing seams (FIPS 204 deterministic
//!   ML-DSA-65 with context `"sumeragi/consensus"` in the native tests, through
//!   `iroha_crypto::mldsa_consensus`; [`fake`] in tests and the simulator);
//! - [`PqVerifier`], the position-bound check of a certificate's list and the check of one
//!   message's signature;
//! - [`PqSignatures::from_signer_order`] for certificate formation and
//!   [`PqSignatures::put_digest_suffix`] for the certificate digests.
//!
//! [`HybridVerifier`] checks and forms paired QCs and verifies paired votes and
//! individual timeouts at a fixed authorized height, including the high QC.
//! It forms and verifies paired timeout certificates from exact quorums.
//! Their digests commit the carried hybrid PrepareQC and its signature list.
//! Paired proposal checks bind those digests to the round leader and verify
//! the original author's signed manifest and every classical RS16 row.
//! Probe echoes use the same authenticated height and ordered key mapping.
//!
//! The Lean counterpart is `formal/lean/Sumeragi/HybridOrigin.lean`: `listAgg` is the list check
//! of [`PqVerifier`], and `routeOrigin_of_list` shows that a list checked position by position
//! against distinct seat keys meets the certificate origin premise whenever the individual ML-DSA
//! scheme meets the vote premise. [`PqRoster::new`] enforces the distinct seat keys and
//! [`PqVerifier`] the position binding.
//!
//! TODO: unit R3b of `specs/sumeragi_pq_finality.md` selects this module from the certificate and
//! message types, `crypto::Verifier`, certificate formation, the certificate digests and the
//! per-height configuration under the hybrid suite. Until then no `Core` path calls it.

mod hybrid;
// First-signature experiments must not add calls to the production
// reducer’s closed inventory of signing sites.
#[cfg(any(test, feature = "sim"))]
pub use hybrid::HybridSigner;
pub use hybrid::{
    HybridCrypto, HybridError, HybridProposalAuthority, HybridProposalEvidence, HybridVerifier,
    VerifiedHybridCommit,
};

use core::fmt;
use std::collections::BTreeMap;

use iroha_schema::IntoSchema;
use norito::{Decode, Encode};

use crate::{
    crypto::{FormError, SigningError},
    message::{Qc, TimeoutCert},
    types::{Committee, KeyError, ValidatorIndex, index_of, usize_of},
};

#[cfg(any(test, feature = "sim"))]
pub mod fake;
#[cfg(test)]
mod tests;

/// Length in bytes of every ML-DSA-65 signature (FIPS 204, table 2).
///
/// The length is fixed so that the Norito layout of a signature carries no length and the
/// framing of [`PqSignatures::put_digest_suffix`] is a count of fixed-size items.
pub const PQ_SIGNATURE_LEN: usize = 3309;

/// Largest ML-DSA public key in bytes (ML-DSA-65: 1,952). Simulator keys are shorter.
pub const MAX_PQ_PUBLIC_KEY_LEN: usize = 1952;

/// Largest committee the hybrid suite accepts (`MAX_VALIDATORS`).
///
/// Per-signer certificates are sized for this bound: at `n = 31` an ML-DSA-65 list holds
/// `q = 21` signatures (69,489 bytes). The generic core bound
/// ([`crate::types::MAX_COMMITTEE_SIZE`]) would allow 2.26 MB lists.
pub const MAX_HYBRID_COMMITTEE_SIZE: usize = 31;

/// The consensus signature suite named by an epoch's authenticated context.
///
/// The suite is never inferred from a message or certificate: a verifier takes it from the
/// configuration of the height it checks, and refuses an artifact whose layout does not match.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Encode, Decode, IntoSchema)]
#[repr(u8)]
pub enum SignatureSuite {
    /// BLS12-381 (min-pk) only; certificates carry one 96-byte aggregate.
    Bls = 0,
    /// BLS12-381 and ML-DSA-65 over the same preimages, both required.
    HybridMlDsa65 = 1,
}

impl SignatureSuite {
    /// Whether messages and certificates of this suite carry ML-DSA signatures.
    pub const fn requires_pq(self) -> bool {
        matches!(self, Self::HybridMlDsa65)
    }
}

/// An ML-DSA consensus public key as raw bytes (opaque to the core).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, IntoSchema)]
pub struct PqPublicKey(Vec<u8>);

impl PqPublicKey {
    /// Wrap raw key bytes; fails unless `1 ≤ len ≤ MAX_PQ_PUBLIC_KEY_LEN`.
    ///
    /// # Errors
    /// [`KeyError`] if the length is out of range.
    pub fn new(raw: Vec<u8>) -> Result<Self, KeyError> {
        let key = Self(raw);
        key.is_well_formed().then_some(key).ok_or(KeyError)
    }

    /// The raw key bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Whether the length is within `1..=MAX_PQ_PUBLIC_KEY_LEN` (decoded keys are checked with
    /// this before they enter a [`PqRoster`]).
    pub fn is_well_formed(&self) -> bool {
        (1..=MAX_PQ_PUBLIC_KEY_LEN).contains(&self.0.len())
    }

    /// A key without the length check (tests of malformed input only).
    #[cfg(test)]
    pub(crate) fn unchecked(raw: Vec<u8>) -> Self {
        Self(raw)
    }
}

impl fmt::Debug for PqPublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("pqpk:")?;
        write_hex(f, self.0.get(..4).unwrap_or(&self.0))
    }
}

/// One ML-DSA signature ([`PQ_SIGNATURE_LEN`] bytes).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, IntoSchema)]
pub struct PqSignature(pub [u8; PQ_SIGNATURE_LEN]);

impl fmt::Debug for PqSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("pqsig:")?;
        write_hex(f, &self.0[..4])
    }
}

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    for byte in bytes {
        write!(f, "{byte:02x}")?;
    }
    Ok(())
}

/// The ML-DSA list of one certificate: one signature per signer, in ascending signer index.
///
/// A decoded list may have any length; [`PqVerifier`] requires exactly one signature per signer of
/// the certificate it accompanies.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default, Encode, Decode, IntoSchema)]
pub struct PqSignatures(Vec<PqSignature>);

impl PqSignatures {
    /// Wrap signatures as given (decoding and malformed-input tests); formation uses
    /// [`PqSignatures::from_signer_order`].
    pub fn new(signatures: Vec<PqSignature>) -> Self {
        Self(signatures)
    }

    /// The signatures in list order.
    pub fn as_slice(&self) -> &[PqSignature] {
        &self.0
    }

    /// The number of signatures.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the list is empty (never valid for a hybrid certificate).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The list of a certificate formed from verified votes: `entries` are `(signer, signature)`
    /// in strictly ascending signer order, which is the order certificate formation sorts by.
    ///
    /// # Errors
    /// [`FormError::BadSigner`] if the signers are not strictly ascending.
    pub fn from_signer_order(
        entries: &[(ValidatorIndex, &PqSignature)],
    ) -> Result<Self, FormError> {
        let ascending = entries
            .windows(2)
            .all(|pair| matches!(pair, [(a, _), (b, _)] if a < b));
        if !ascending {
            return Err(FormError::BadSigner);
        }
        Ok(Self(
            entries
                .iter()
                .map(|(_, signature)| (*signature).clone())
                .collect(),
        ))
    }

    /// Append `be32(len) ‖ sig_0 ‖ … ‖ sig_(len−1)` to a certificate digest preimage.
    ///
    /// Under the hybrid suite `qc_digest` and `tc_digest` end with this suffix (section 4.5 of
    /// `specs/sumeragi_pq_finality.md`). The BLS-suite preimage before it parses left to right
    /// (fixed fields, length-framed bitmap or entries, length-prefixed aggregate, tagged optional
    /// digest), and the suffix is a count of fixed-size items, so two certificates share a
    /// digest only if they share every byte, the ML-DSA list included.
    pub fn put_digest_suffix(&self, out: &mut Vec<u8>) {
        let len = u32::try_from(self.0.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        // MQ5: the digest frames the list's length but omits its signatures, so certificates
        // with different ML-DSA lists share one digest (and one cached verification verdict).
        if cfg!(sumeragi_mutation = "MQ5") {
            return;
        }
        for signature in &self.0 {
            out.extend_from_slice(&signature.0);
        }
    }
}

/// The ML-DSA keys of one committee, aligned to its canonical seats: key `i` belongs to the member
/// with canonical index `i`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PqRoster {
    keys: Vec<PqPublicKey>,
}

/// Why a [`PqRoster`] was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PqRosterError {
    /// The committee is larger than [`MAX_HYBRID_COMMITTEE_SIZE`].
    CommitteeTooLarge {
        /// Committee size.
        n: usize,
    },
    /// The roster does not hold exactly one key per member.
    LengthMismatch {
        /// Committee size.
        members: usize,
        /// Roster size.
        keys: usize,
    },
    /// A key length is out of range.
    MalformedKey {
        /// Seat of the key.
        seat: ValidatorIndex,
    },
    /// Two seats share one key, so one signature would count for both.
    SharedKey {
        /// The lower seat.
        first: ValidatorIndex,
        /// The higher seat.
        second: ValidatorIndex,
    },
}

impl fmt::Display for PqRosterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CommitteeTooLarge { n } => {
                write!(
                    f,
                    "hybrid committee of {n} members exceeds {MAX_HYBRID_COMMITTEE_SIZE}"
                )
            }
            Self::LengthMismatch { members, keys } => {
                write!(f, "{keys} ML-DSA keys for {members} members")
            }
            Self::MalformedKey { seat } => write!(f, "malformed ML-DSA key at seat {seat}"),
            Self::SharedKey { first, second } => {
                write!(f, "seats {first} and {second} share one ML-DSA key")
            }
        }
    }
}

impl std::error::Error for PqRosterError {}

impl PqRoster {
    /// Align `keys` to the canonical seats of `committee` (`keys[i]` is the key of member `i`).
    ///
    /// A vote preimage names no signer, so the keys must be pairwise distinct: with a shared key,
    /// one ML-DSA signature would verify at two seats of a certificate.
    ///
    /// # Errors
    /// A committee above [`MAX_HYBRID_COMMITTEE_SIZE`], a roster of another length, a malformed
    /// key or a key shared by two seats.
    pub fn new(committee: &Committee, keys: Vec<PqPublicKey>) -> Result<Self, PqRosterError> {
        let n = committee.n();
        if n > MAX_HYBRID_COMMITTEE_SIZE {
            return Err(PqRosterError::CommitteeTooLarge { n });
        }
        if keys.len() != n {
            return Err(PqRosterError::LengthMismatch {
                members: n,
                keys: keys.len(),
            });
        }
        if let Some(seat) = keys.iter().position(|key| !key.is_well_formed()) {
            return Err(PqRosterError::MalformedKey {
                seat: index_of(seat),
            });
        }
        // MQ6: the distinctness check is skipped, so a key shared by two seats is accepted.
        #[cfg(not(sumeragi_mutation = "MQ6"))]
        {
            let mut seats: BTreeMap<&PqPublicKey, usize> = BTreeMap::new();
            for (seat, key) in keys.iter().enumerate() {
                if let Some(first) = seats.insert(key, seat) {
                    return Err(PqRosterError::SharedKey {
                        first: index_of(first),
                        second: index_of(seat),
                    });
                }
            }
        }
        Ok(Self { keys })
    }

    /// The committee size.
    pub fn n(&self) -> usize {
        self.keys.len()
    }

    /// The key of canonical seat `seat`.
    pub fn get(&self, seat: ValidatorIndex) -> Option<&PqPublicKey> {
        self.keys.get(usize_of(seat))
    }

    /// The keys in seat order.
    pub fn keys(&self) -> &[PqPublicKey] {
        &self.keys
    }
}

/// Pure ML-DSA verification (FIPS 204 ML-DSA-65 in production, a fake scheme in the simulator).
pub trait PqCrypto {
    /// Verify one signature by `key` over the exact preimage `msg`. Production verifies under the
    /// context string `"sumeragi/consensus"` and accepts only allowlisted preimages.
    fn verify_pq(&self, key: &PqPublicKey, msg: &[u8], sig: &PqSignature) -> bool;
}

/// A local ML-DSA signing key beside the BLS [`crate::crypto::Signer`].
///
/// Signing MUST be deterministic for the same reason as BLS signing: after a restart the core
/// re-creates Commits and timeouts from their recorded preimages, and the bytes must be identical.
/// Production uses FIPS 204 deterministic ML-DSA-65 (`rnd = 0^32`).
pub trait PqSigner: Send + Sync {
    /// The ML-DSA consensus public key.
    fn pq_public_key(&self) -> &PqPublicKey;
    /// Sign `preimage`.
    ///
    /// # Errors
    /// A local backend refusal; callers publish nothing and keep their reservations.
    fn pq_sign(&self, preimage: &[u8]) -> Result<PqSignature, SigningError>;
}

/// Why the ML-DSA half of a message or certificate failed verification.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PqCertError {
    /// A signer index has no seat in the roster.
    SignerOutOfRange,
    /// The certificate's bitmap is not `ceil(n/8)` bytes with zero spare bits.
    MalformedBitmap,
    /// The list does not hold exactly one signature per signer.
    ListLength {
        /// Signers of the certificate.
        signers: usize,
        /// Signatures in the list.
        signatures: usize,
    },
    /// The signature at `position` does not verify under its signer's seat key.
    BadSignature {
        /// Position in the list (and in ascending signer order).
        position: usize,
    },
    /// The caller supplied no timeout preimage for the `hq` of the entry at `position`.
    MissingPreimage {
        /// Position of the entry.
        position: usize,
    },
}

/// ML-DSA verification bound to the roster of one authenticated committee.
///
/// Construct this from the configuration of the height being checked, never from the artifact.
#[derive(Clone, Copy)]
pub struct PqVerifier<'a> {
    crypto: &'a dyn PqCrypto,
    roster: &'a PqRoster,
}

impl<'a> PqVerifier<'a> {
    /// Bind a verifier to one authenticated roster.
    pub fn new(crypto: &'a dyn PqCrypto, roster: &'a PqRoster) -> Self {
        Self { crypto, roster }
    }

    /// Verify the ML-DSA signature of one message by `signer` over its preimage.
    ///
    /// # Errors
    /// [`PqCertError::SignerOutOfRange`] or [`PqCertError::BadSignature`] (position 0).
    pub fn verify_one(
        &self,
        signer: ValidatorIndex,
        preimage: &[u8],
        sig: &PqSignature,
    ) -> Result<(), PqCertError> {
        let key = self
            .roster
            .get(signer)
            .ok_or(PqCertError::SignerOutOfRange)?;
        if self.crypto.verify_pq(key, preimage, sig) {
            Ok(())
        } else {
            Err(PqCertError::BadSignature { position: 0 })
        }
    }

    /// Verify the ML-DSA list of a PrepareQC or CommitQC. With set signer bits
    /// `s_0 < … < s_(k−1)`, the list must hold exactly `k` signatures and signature `i` must verify
    /// under the seat key of `s_i` over the certificate's preimage.
    ///
    /// The BLS half, the instance and epoch, and `k = q` are checked by
    /// [`crate::crypto::Verifier::verify_qc`].
    ///
    /// # Errors
    /// The first failed check.
    pub fn verify_qc_list(&self, qc: &Qc, list: &PqSignatures) -> Result<(), PqCertError> {
        if !qc.signers.is_well_formed(self.roster.n()) {
            return Err(PqCertError::MalformedBitmap);
        }
        let seats: Vec<ValidatorIndex> = qc.signers.ones().collect();
        let preimage = qc.preimage();
        let preimages = vec![preimage.as_slice(); seats.len()];
        self.verify_list(&seats, &preimages, list)
    }

    /// Verify the ML-DSA list of a TimeoutCert: signature `j` must verify under the seat key of
    /// entry `j`'s signer over the timeout preimage of that entry's own `hq`.
    ///
    /// `preimages` maps every signed `hq` to `tmo_preimage(tc.instance, tc.epoch, tc.height,
    /// tc.view, hq)`. These are the group messages that [`crate::crypto::Verifier::verify_tc`]
    /// builds for the BLS multi-aggregate; taking them from that caller keeps one timeout encoder
    /// call site per verifier (the compiled `tmo_preimage` call link of
    /// `scripts/formal/sumeragi_tmo_encoder_mir.py`). The BLS half, entry order, counts and the
    /// carried `high_pqc` (with its own list) are checked by `verify_tc`.
    ///
    /// # Errors
    /// The first failed check; [`PqCertError::MissingPreimage`] if an entry's `hq` has no
    /// preimage.
    pub fn verify_tc_list(
        &self,
        tc: &TimeoutCert,
        preimages: &BTreeMap<Option<u64>, Vec<u8>>,
        list: &PqSignatures,
    ) -> Result<(), PqCertError> {
        let seats: Vec<ValidatorIndex> = tc.entries.iter().map(|entry| entry.signer).collect();
        let mut messages: Vec<&[u8]> = Vec::with_capacity(tc.entries.len());
        for (position, entry) in tc.entries.iter().enumerate() {
            let message = preimages
                .get(&entry.hq)
                .ok_or(PqCertError::MissingPreimage { position })?;
            messages.push(message.as_slice());
        }
        self.verify_list(&seats, &messages, list)
    }

    /// The position-bound list check shared by both certificate kinds (Lean `listAgg`):
    /// `preimages[i]` is the message signed by `seats[i]`.
    fn verify_list(
        &self,
        seats: &[ValidatorIndex],
        preimages: &[&[u8]],
        list: &PqSignatures,
    ) -> Result<(), PqCertError> {
        let signatures = list.as_slice();
        // MQ2: an absent list passes, as if the suite were read from the certificate instead of
        // the authenticated configuration (a BLS-only certificate under the hybrid suite).
        #[cfg(sumeragi_mutation = "MQ2")]
        if signatures.is_empty() {
            return Ok(());
        }
        // MQ1: a list longer than the signer set is accepted and its extra signatures ignored.
        let over = signatures.len() > seats.len() && !cfg!(sumeragi_mutation = "MQ1");
        if signatures.len() < seats.len() || over {
            return Err(PqCertError::ListLength {
                signers: seats.len(),
                signatures: signatures.len(),
            });
        }
        for (position, (seat, signature)) in seats.iter().zip(signatures).enumerate() {
            #[cfg(not(sumeragi_mutation = "MQ4"))]
            let key_seat = *seat;
            // MQ4: signature `i` is checked under the key of seat `i`, not of signer `s_i`.
            #[cfg(sumeragi_mutation = "MQ4")]
            let key_seat = {
                let _ = seat;
                index_of(position)
            };
            let key = self
                .roster
                .get(key_seat)
                .ok_or(PqCertError::SignerOutOfRange)?;
            let msg = preimages.get(position).copied().unwrap_or_default();
            #[cfg(not(sumeragi_mutation = "MQ3"))]
            let verified = self.crypto.verify_pq(key, msg, signature);
            // MQ3: the list is not position-bound: a signature passes under any signer's key.
            #[cfg(sumeragi_mutation = "MQ3")]
            let verified = self.crypto.verify_pq(key, msg, signature)
                || seats
                    .iter()
                    .filter_map(|other| self.roster.get(*other))
                    .any(|other| self.crypto.verify_pq(other, msg, signature));
            if !verified {
                return Err(PqCertError::BadSignature { position });
            }
        }
        Ok(())
    }
}
