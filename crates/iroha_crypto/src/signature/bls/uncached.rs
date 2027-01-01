//! The sole Iroha contextual BLS single-signature relation, without retained caches.

use super::{canonical, pairing::StackPairing};
use crate::{Algorithm, Error};
use blstrs::{G1Affine, G1Projective, G2Affine, G2Projective};
use group::{Curve as _, Group as _, prime::PrimeCurveAffine as _};
use std::collections::BTreeSet;

/// The two existing Iroha BLS public-key/signature orientations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Orientation {
    /// Public key in G1 and signature in G2.
    Normal,
    /// Public key in G2 and signature in G1.
    Small,
}

impl Orientation {
    /// Select only an existing BLS algorithm; this is not backend policy.
    pub(crate) const fn for_algorithm(algorithm: Algorithm) -> Option<Self> {
        match algorithm {
            Algorithm::BlsNormal => Some(Self::Normal),
            Algorithm::BlsSmall => Some(Self::Small),
            _ => None,
        }
    }

    const fn signature_len(self) -> usize {
        match self {
            Self::Normal => 96,
            Self::Small => 48,
        }
    }
}

/// Unformatted failures from canonical parsing or the signature relation.
#[derive(Debug)]
pub(crate) enum Rejection {
    /// Exact deterministic canonical input failure.
    Parse(canonical::Failure),
    /// Canonical inputs fail the relation, or generic signature geometry is invalid.
    Verification,
}

impl Rejection {
    /// Materialize the existing ordinary API error outside the fixed core.
    pub(crate) fn into_error(self) -> Error {
        match self {
            Self::Parse(failure) => failure.into_parse_error().into(),
            Self::Verification => Error::BadSignature,
        }
    }
}

impl From<canonical::Failure> for Rejection {
    fn from(failure: canonical::Failure) -> Self {
        Self::Parse(failure)
    }
}

/// A canonical nonidentity public key whose subgroup has been checked.
pub(super) enum PublicKey {
    /// Normal BLS key.
    Normal(G1Affine),
    /// Compact BLS key.
    Small(G2Affine),
}

/// A canonical nonidentity signature whose subgroup has been checked.
pub(super) enum Signature {
    /// Normal BLS signature.
    Normal(G2Affine),
    /// Compact BLS signature.
    Small(G1Affine),
}

impl Signature {
    /// The canonical compressed encoding.
    pub(super) fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Normal(point) => point.to_compressed().to_vec(),
            Self::Small(point) => point.to_compressed().to_vec(),
        }
    }
}

// w3f-bls 0.1.9 prefixes the Basic ciphersuite and MESSAGE_CONTEXT to the
// message, then hashes with the single-byte DST [1]. These are augmentation
// INPUT, not IETF/Ethereum ciphersuite DSTs.
pub(super) const NORMAL_PREFIX: &[u8] =
    b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_NUL_for signing messages";
pub(super) const SMALL_PREFIX: &[u8] =
    b"BLS_SIG_BLS12381G1_XMD:SHA-256_SSWU_RO_NUL_for signing messages";
pub(super) const HASH_TO_FIELD_DST: &[u8] = &[1];

fn g1(bytes: &[u8]) -> Option<G1Affine> {
    let encoded: &[u8; 48] = bytes.try_into().ok()?;
    let point = G1Affine::from_compressed(encoded).into_option()?;
    (!bool::from(point.is_identity()) && point.to_compressed() == *encoded).then_some(point)
}

fn g2(bytes: &[u8]) -> Option<G2Affine> {
    let encoded: &[u8; 96] = bytes.try_into().ok()?;
    let point = G2Affine::from_compressed(encoded).into_option()?;
    (!bool::from(point.is_identity()) && point.to_compressed() == *encoded).then_some(point)
}

/// Decode a canonical nonidentity public key once.
///
/// The fixed core and the typed decoder accept the same bytes: the canonical compressed
/// encoding of a nonidentity point of the prime-order subgroup. Acceptance therefore needs
/// the fixed core alone. A refused input runs the typed decoder only to name the reason;
/// whatever that decoder answers, the input stays refused. The reason still has to be exact:
/// a refused consensus-key registration records its text in the block.
pub(super) fn public_key(
    orientation: Orientation,
    bytes: &[u8],
) -> Result<PublicKey, canonical::Failure> {
    let point = match orientation {
        Orientation::Normal => g1(bytes).map(PublicKey::Normal),
        Orientation::Small => g2(bytes).map(PublicKey::Small),
    };
    point.ok_or_else(|| {
        match orientation {
            Orientation::Normal => canonical::public_key::<w3f_bls::ZBLS>(bytes).err(),
            Orientation::Small => canonical::public_key::<w3f_bls::TinyBLS381>(bytes).err(),
        }
        .unwrap_or(canonical::Failure::PublicKeyInvalid)
    })
}

/// Decode a canonical nonidentity signature once, before any positive-verdict cache is read.
///
/// Acceptance and refusal follow the same rule as [`public_key`].
pub(super) fn signature(
    orientation: Orientation,
    bytes: &[u8],
) -> Result<Signature, canonical::Failure> {
    let point = match orientation {
        Orientation::Normal => g2(bytes).map(Signature::Normal),
        Orientation::Small => g1(bytes).map(Signature::Small),
    };
    point.ok_or_else(|| {
        match orientation {
            Orientation::Normal => canonical::signature::<w3f_bls::ZBLS>(bytes).err(),
            Orientation::Small => canonical::signature::<w3f_bls::TinyBLS381>(bytes).err(),
        }
        .unwrap_or(canonical::Failure::SignatureInvalid)
    })
}

/// Sum distinct canonical public keys into the key of a same-message aggregate.
///
/// The caller has verified a proof of possession for every key. Keys are read in order, so
/// the first malformed or repeated key decides the refusal. An empty list and keys that sum
/// to the identity are refused.
pub(super) fn aggregate_public_keys(
    orientation: Orientation,
    keys: &[&[u8]],
) -> Result<PublicKey, Rejection> {
    let mut seen = BTreeSet::new();
    let mut normal = G1Projective::identity();
    let mut small = G2Projective::identity();
    for &bytes in keys {
        match public_key(orientation, bytes)? {
            PublicKey::Normal(point) => normal += point,
            PublicKey::Small(point) => small += point,
        }
        if !seen.insert(bytes) {
            return Err(Rejection::Verification);
        }
    }
    let (identity, sum) = match orientation {
        Orientation::Normal => (normal.is_identity(), PublicKey::Normal(normal.to_affine())),
        Orientation::Small => (small.is_identity(), PublicKey::Small(small.to_affine())),
    };
    if bool::from(identity) {
        return Err(Rejection::Verification);
    }
    Ok(sum)
}

/// Sum canonical signatures over one message; an empty list or an identity sum is refused.
pub(super) fn aggregate_signatures(
    orientation: Orientation,
    signatures: &[&[u8]],
) -> Result<Signature, Rejection> {
    let mut normal = G2Projective::identity();
    let mut small = G1Projective::identity();
    for bytes in signatures {
        match signature(orientation, bytes)? {
            Signature::Normal(point) => normal += point,
            Signature::Small(point) => small += point,
        }
    }
    let (identity, sum) = match orientation {
        Orientation::Normal => (normal.is_identity(), Signature::Normal(normal.to_affine())),
        Orientation::Small => (small.is_identity(), Signature::Small(small.to_affine())),
    };
    if bool::from(identity) {
        return Err(Rejection::Verification);
    }
    Ok(sum)
}

/// Preserve generic `Signature::verify`'s public-key-first rejection order.
pub(super) fn prepare_facade(
    orientation: Orientation,
    key: &[u8],
    proof: &[u8],
) -> Result<(PublicKey, Signature), Rejection> {
    let key = public_key(orientation, key)?;
    if proof.len() != orientation.signature_len()
        || (!proof.is_empty() && proof.iter().all(|byte| *byte == 0))
    {
        return Err(Rejection::Verification);
    }
    let signature = signature(orientation, proof)?;
    Ok((key, signature))
}

/// Verify the generic public facade with no key or positive-result cache.
pub(crate) fn verify_facade(
    orientation: Orientation,
    key: &[u8],
    proof: &[u8],
    message: &[u8],
) -> Result<(), Rejection> {
    let (key, proof) = prepare_facade(orientation, key, proof)?;
    verify_parsed(&key, &proof, message)
}

/// Verify borrowed canonical inputs using the typed parser diagnostics.
#[cfg(test)]
fn verify(
    orientation: Orientation,
    key: &[u8],
    proof: &[u8],
    message: &[u8],
) -> Result<(), Rejection> {
    let key = public_key(orientation, key)?;
    let proof = signature(orientation, proof)?;
    verify_parsed(&key, &proof, message)
}

/// Apply the sole contextual single-signature relation to checked fixed points.
///
/// The synchronous C core retains no pointers or allocations. Its pairing
/// context has fixed capacity. The paired Miller loop and hash-to-field
/// backing are bounded independently of the borrowed message length.
///
/// # Errors
/// Returns the fixed verification failure if the signature relation is false.
pub(super) fn verify_parsed(
    public_key: &PublicKey,
    signature: &Signature,
    message: &[u8],
) -> Result<(), Rejection> {
    let valid = match (public_key, signature) {
        (PublicKey::Normal(public_key), Signature::Normal(signature)) => {
            let hash = G2Projective::hash_to_curve(message, HASH_TO_FIELD_DST, NORMAL_PREFIX);
            StackPairing::verify_normal(HASH_TO_FIELD_DST, public_key, &hash.to_affine(), signature)
        }
        (PublicKey::Small(public_key), Signature::Small(signature)) => {
            let hash = G1Projective::hash_to_curve(message, HASH_TO_FIELD_DST, SMALL_PREFIX);
            StackPairing::verify_small(HASH_TO_FIELD_DST, public_key, &hash.to_affine(), signature)
        }
        _ => return Err(Rejection::Verification),
    };
    if valid {
        Ok(())
    } else {
        Err(Rejection::Verification)
    }
}

#[cfg(test)]
#[path = "uncached_tests.rs"]
pub(super) mod tests;
