//! One canonical Ed25519 public-key relation with fixed rejection custody.

use super::{PublicKey, ValidatedPublicPoint, strict_point};
use crate::ParseError;
use curve25519_dalek::edwards::CompressedEdwardsY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyRejection {
    Length(usize),
    AllZero,
    Encoding,
    NonCanonical,
    SmallOrder,
    Torsion,
}
impl KeyRejection {
    pub(crate) fn into_parse_error(self) -> ParseError {
        let message = match self {
            Self::Length(length) => {
                return ParseError::Invalid(format!(
                    "the payload size is incorrect: expected 32, but got {length}"
                ));
            }
            Self::AllZero => "ed25519 public key material must not be all zero",
            Self::Encoding => "invalid ed25519 public key encoding",
            Self::NonCanonical => "non-canonical ed25519 public key encoding",
            Self::SmallOrder => "ed25519 public key is small-order (weak); rejected",
            Self::Torsion => "ed25519 public key is outside the prime-order subgroup; rejected",
        };
        ParseError::Invalid(message.to_owned())
    }
}

pub(super) fn array(payload: &[u8]) -> Result<&[u8; 32], KeyRejection> {
    payload
        .try_into()
        .map_err(|_| KeyRejection::Length(payload.len()))
}

pub(super) fn parse(payload: &[u8]) -> Result<ValidatedPublicPoint<'_>, KeyRejection> {
    let bytes = array(payload)?;
    Ok(ValidatedPublicPoint {
        bytes,
        point: parse_array(bytes)?.to_edwards(),
    })
}

pub(super) fn parse_array(bytes: &[u8; 32]) -> Result<PublicKey, KeyRejection> {
    validate(bytes)?;
    // Dalek keeps the supplied canonical bytes alongside the decoded point.
    PublicKey::from_bytes(bytes).map_err(|_| KeyRejection::Encoding)
}

pub(super) fn validate(bytes: &[u8; 32]) -> Result<(), KeyRejection> {
    if strict_point::is_strict_encoding(bytes) {
        return Ok(());
    }
    // Preserve detailed rejection order for typed admission errors. The
    // quartic check has already ruled out every admissible key.
    if bytes.iter().all(|&b| b == 0) {
        return Err(KeyRejection::AllZero);
    }
    // The point decoder returns Option, so malformed inputs need no boxed dalek error.
    let point = CompressedEdwardsY(*bytes)
        .decompress()
        .ok_or(KeyRejection::Encoding)?;
    if !strict_point::is_canonical_encoding(bytes) {
        return Err(KeyRejection::NonCanonical);
    }
    if point.is_small_order() {
        return Err(KeyRejection::SmallOrder);
    }
    Err(KeyRejection::Torsion)
}
