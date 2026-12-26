//! Fixed-storage SM2 public-key parsing, identity hashing and verification.
//!
//! Owned and compact-key verification share this relation. The distinguishing
//! identifier is always read from the original caller; no default is substituted.

use sm2::{
    AffinePoint, ProjectivePoint, PublicKey, Scalar,
    dsa::Signature,
    elliptic_curve::{
        Group,
        ops::{LinearCombination, Reduce},
        point::AffineCoordinates,
        sec1::ToSec1Point,
    },
};
use sm3::{Digest, Sm3};

use super::{
    SM2_DISTID_INITIAL, SM2_EQUATION_A_BYTES, SM2_EQUATION_B_BYTES, SM2_GENERATOR_X_BYTES,
    SM2_GENERATOR_Y_BYTES, SM2_PUBLIC_KEY_UNCOMPRESSED_LEN,
};
use crate::{Error, ParseError};

/// Fixed rejection before the ordinary public diagnostic adapter allocates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRejection {
    MissingPrefix,
    TruncatedIdentity,
    IdentityUtf8,
    IdentityOverflow,
    IdentityTooLong,
    PublicKeyLength,
    ZeroKey,
    ZeroCoordinates,
    InvalidPoint,
    NonCanonical,
}

impl KeyRejection {
    pub(crate) fn into_parse_error(self) -> ParseError {
        let message = match self {
            Self::MissingPrefix => "SM2 payload missing distid length prefix",
            Self::TruncatedIdentity => "SM2 payload truncated distid",
            Self::IdentityUtf8 => "SM2 distid must be valid UTF-8",
            Self::IdentityOverflow => "SM2 distinguishing identifier length overflowed",
            Self::IdentityTooLong => "SM2 distinguishing identifier exceeds 65535 bits",
            Self::PublicKeyLength => "SM2 public key payload must be 65 bytes",
            Self::ZeroKey => "invalid SM2 public key: all-zero SEC1 payload",
            Self::ZeroCoordinates => "invalid SM2 public key: all-zero SEC1 coordinate payload",
            Self::InvalidPoint => "invalid SM2 public key",
            Self::NonCanonical => "non-canonical SM2 public key encoding",
        };
        ParseError::Invalid(message.into())
    }
}

pub fn identity_bits(distid: &str) -> Result<u16, KeyRejection> {
    let bits = distid
        .len()
        .checked_mul(8)
        .ok_or(KeyRejection::IdentityOverflow)?;
    u16::try_from(bits).map_err(|_| KeyRejection::IdentityTooLong)
}

pub fn split_payload(payload: &[u8]) -> Result<(&str, &[u8]), KeyRejection> {
    let prefix = payload.get(..2).ok_or(KeyRejection::MissingPrefix)?;
    let length = usize::from(u16::from_be_bytes([prefix[0], prefix[1]]));
    // A u16 byte length plus this fixed prefix fits every supported std target.
    let end = 2 + length;
    let id = payload.get(2..end).ok_or(KeyRejection::TruncatedIdentity)?;
    let distid = std::str::from_utf8(id).map_err(|_| KeyRejection::IdentityUtf8)?;
    identity_bits(distid)?;
    Ok((distid, &payload[end..]))
}

pub fn parse_point(distid: &str, bytes: &[u8]) -> Result<PublicKey, KeyRejection> {
    check_point_shape(distid, bytes.len(), || bytes.iter().all(|byte| *byte == 0))?;
    decode_point(bytes)
}

pub(super) fn parse_hex_point(distid: &str, pairs: &[[u8; 2]]) -> Result<PublicKey, KeyRejection> {
    check_point_shape(distid, pairs.len(), || {
        pairs.iter().all(|pair| pair == b"00")
    })?;
    let mut raw = [0; SM2_PUBLIC_KEY_UNCOMPRESSED_LEN];
    let bytes = &mut raw[..pairs.len()];
    crate::multihash::decode_hex_pairs(pairs, bytes);
    decode_point(bytes)
}

fn check_point_shape(
    distid: &str,
    len: usize,
    all_zero: impl FnOnce() -> bool,
) -> Result<(), KeyRejection> {
    identity_bits(distid)?;
    if len != 0 && all_zero() {
        return Err(KeyRejection::ZeroKey);
    }
    if len > SM2_PUBLIC_KEY_UNCOMPRESSED_LEN {
        return Err(KeyRejection::InvalidPoint);
    }
    Ok(())
}

fn decode_point(bytes: &[u8]) -> Result<PublicKey, KeyRejection> {
    if bytes.len() == SM2_PUBLIC_KEY_UNCOMPRESSED_LEN
        && bytes.first() == Some(&4)
        && bytes[1..].iter().all(|byte| *byte == 0)
    {
        return Err(KeyRejection::ZeroCoordinates);
    }
    PublicKey::from_sec1_bytes(bytes).map_err(|_| KeyRejection::InvalidPoint)
}

/// Decode the canonical compact point once for both borrowed and owned keys.
pub(super) fn parse_public_payload(payload: &[u8]) -> Result<(&str, PublicKey), KeyRejection> {
    let (distid, bytes) = split_payload(payload)?;
    if bytes.len() != SM2_PUBLIC_KEY_UNCOMPRESSED_LEN {
        return Err(KeyRejection::PublicKeyLength);
    }
    let point = parse_point(distid, bytes)?;
    // The SEC1 decoder checks that each uncompressed coordinate is a
    // canonical field element and that the point satisfies the curve equation.
    if bytes[0] != 4 {
        return Err(KeyRejection::NonCanonical);
    }
    Ok((distid, point))
}

pub fn identity_hash(distid: &str, point: &AffinePoint) -> Result<[u8; 32], KeyRejection> {
    let bits = identity_bits(distid)?;
    let encoded = point.to_sec1_point(false);
    let coordinates = encoded
        .as_bytes()
        .last_chunk::<64>()
        .ok_or(KeyRejection::InvalidPoint)?;
    Ok(identity_hash_coordinates(
        distid.as_bytes(),
        bits,
        coordinates,
    ))
}

fn identity_prefix(distid: &[u8], bits: u16) -> Sm3 {
    let mut hash = Sm3::new();
    hash.update(bits.to_be_bytes());
    hash.update(distid);
    hash.update(SM2_EQUATION_A_BYTES);
    hash.update(SM2_EQUATION_B_BYTES);
    hash.update(SM2_GENERATOR_X_BYTES);
    hash.update(SM2_GENERATOR_Y_BYTES);
    hash
}

fn identity_hash_coordinates(distid: &[u8], bits: u16, coordinates: &[u8; 64]) -> [u8; 32] {
    // The 146-byte prefix for this exact identifier includes two complete SM3
    // blocks. Only its public, key-independent state is shared across callers.
    static STANDARD_PREFIX: std::sync::OnceLock<Sm3> = std::sync::OnceLock::new();
    let mut hash = if distid == SM2_DISTID_INITIAL.as_bytes() {
        STANDARD_PREFIX
            .get_or_init(|| identity_prefix(distid, bits))
            .clone()
    } else {
        identity_prefix(distid, bits)
    };
    hash.update(coordinates);
    hash.finalize().into()
}

/// Parsed point and its canonical envelope. The fixed SEC1 suffix locates the identifier.
#[derive(Clone, Copy)]
pub struct BorrowedKey<'a> {
    payload: &'a [u8],
    point: PublicKey,
}

impl<'a> BorrowedKey<'a> {
    pub(crate) fn parse(payload: &'a [u8]) -> Result<Self, KeyRejection> {
        let (_, point) = parse_public_payload(payload)?;
        Ok(Self { payload, point })
    }

    pub(crate) fn payload(&self) -> &'a [u8] {
        self.payload
    }

    fn identity_hash(&self) -> [u8; 32] {
        // The point occupies the final 65 bytes. Both the UTF-8 identifier and
        // its bit length were checked on this immutable envelope during parse.
        let (distid, [_, coordinates @ ..]) = self.payload[super::SM2_DISTID_LEN_BYTES..]
            .split_last_chunk::<SM2_PUBLIC_KEY_UNCOMPRESSED_LEN>()
            .expect("validated SM2 point");
        identity_hash_coordinates(distid, (distid.len() * 8) as u16, coordinates)
    }

    pub(crate) fn verify(&self, message: &[u8], signature: &[u8]) -> Result<(), Error> {
        verify(
            self.point.as_affine(),
            || Ok(self.identity_hash()),
            message,
            signature,
        )
    }
}

/// SM2 relation over the existing fixed scalar and point implementation.
/// The pinned dependency parses r/s and supplies the group arithmetic.
/// Infinity is rejected before affine-coordinate extraction.
/// There is no ECDSA, backend-specific or cache-based verdict.
pub fn verify(
    point: &AffinePoint,
    identity_hash: impl FnOnce() -> Result<[u8; 32], Error>,
    message: &[u8],
    signature: &[u8],
) -> Result<(), Error> {
    let signature = Signature::from_slice(signature).map_err(|_| Error::BadSignature)?;
    let (r, s) = signature.split_scalars();
    let t = *r + *s;
    if bool::from(t.is_zero()) {
        return Err(Error::BadSignature);
    }
    let digest: [u8; 32] = Sm3::new_with_prefix(identity_hash()?)
        .chain_update(message)
        .finalize()
        .into();
    let digest_scalar = <Scalar as Reduce<sm2::FieldBytes>>::reduce(&digest.into());
    // Both scalars come solely from the public signature. Interleaved wNAF
    // skips additions for zero digits and shares the doublings across terms.
    // The fixed array selects the allocation-free implementation.
    let combined = ProjectivePoint::lincomb_vartime(&[
        (ProjectivePoint::generator(), *s),
        (ProjectivePoint::from(*point), t),
    ]);
    // B6 requires a finite affine point. The arithmetic library's identity
    // sentinel has x=0, which is not an affine coordinate for infinity.
    if bool::from(combined.is_identity()) {
        return Err(Error::BadSignature);
    }
    let x_coordinate = combined.to_affine().x();
    if *r == digest_scalar + <Scalar as Reduce<sm2::FieldBytes>>::reduce(&x_coordinate) {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}

#[cfg(test)]
mod tests;
