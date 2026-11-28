//! One canonical Ed25519 public-key relation with fixed rejection custody.

use super::ValidatedPublicPoint;
use crate::ParseError;
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};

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
        point: parse_array(bytes)?,
    })
}

pub(super) fn parse_array(bytes: &[u8; 32]) -> Result<EdwardsPoint, KeyRejection> {
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(KeyRejection::AllZero);
    }
    let point = CompressedEdwardsY(*bytes)
        .decompress()
        .ok_or(KeyRejection::Encoding)?;
    // ZIP-215 accepts encodings excluded by Iroha's canonical key relation.
    // Exactly `point.compress() != bytes`, without the field inversion.
    if !super::strict_point::is_canonical_encoding(bytes) {
        return Err(KeyRejection::NonCanonical);
    }
    if point.is_small_order() {
        return Err(KeyRejection::SmallOrder);
    }
    // Exactly `!point.is_torsion_free()`; the key is public, so no ladder is needed.
    if !super::strict_point::is_torsion_free_vartime(&point) {
        return Err(KeyRejection::Torsion);
    }
    Ok(point)
}
