//! Exact public-input point predicates for Iroha's strict Ed25519 relations.
//!
//! Every input here is public (a key or a signature `R`), so the predicates use
//! variable-time arithmetic. Each one returns exactly what the corresponding
//! curve25519-dalek construction returns for the same bytes; they only avoid a
//! field inversion (`compress`) or a constant-time ladder that the public inputs
//! do not need. Group arithmetic is exact, so results are identical on every
//! platform and backend.

use curve25519_dalek::{
    edwards::{CompressedEdwardsY, EdwardsPoint},
    scalar::Scalar,
    traits::IsIdentity,
};

/// Little-endian bytes of `p - 1 = 2^255 - 20`, the canonical encoding of `y = -1`.
const Y_MINUS_ONE: [u8; 32] = {
    let mut bytes = [0xff; 32];
    bytes[0] = 0xec;
    bytes[31] = 0x7f;
    bytes
};

/// Return `decompress(bytes)?.compress() == bytes` without the field inversion.
///
/// Precondition: `bytes` decompressed successfully. Decompression reads the low
/// 255 bits as `y` without reducing them and negates `x` when the sign bit is set;
/// compression emits canonical `y` and the parity of canonical `x`. The round trip
/// therefore changes the encoding exactly when `y >= p`, or when `x = 0` (only the
/// points with `y = 1` or `y = -1`, of order one and two) carries a set sign bit.
#[inline]
pub(super) fn is_canonical_encoding(bytes: &[u8; 32]) -> bool {
    let sign = bytes[31] & 0x80 != 0;
    let mut y = *bytes;
    y[31] &= 0x7f;
    // `y >= p = 2^255 - 19` holds only for the 19 values `2^255 - 19 ..= 2^255 - 1`.
    let y_at_least_p = y[0] >= 0xed && y[1..31].iter().all(|byte| *byte == 0xff) && y[31] == 0x7f;
    if y_at_least_p {
        return false;
    }
    if !sign {
        return true;
    }
    let y_is_one = y[0] == 1 && y[1..].iter().all(|byte| *byte == 0);
    !(y_is_one || y == Y_MINUS_ONE)
}

/// Return `point.is_torsion_free()` using variable-time arithmetic.
///
/// Dalek computes the integer multiple `[l]P` with a constant-time ladder. The
/// canonical scalar `-1` is the integer `l - 1`, and the width-5 NAF multiple below
/// is the same integer multiple, so `[l - 1]P == -P` holds exactly when `[l]P` is
/// the identity.
#[inline]
pub(super) fn is_torsion_free_vartime(point: &EdwardsPoint) -> bool {
    let l_minus_one_times_point =
        EdwardsPoint::vartime_double_scalar_mul_basepoint(&-Scalar::ONE, point, &Scalar::ZERO);
    (l_minus_one_times_point + point).is_identity()
}

/// Decompress a signature `R` that satisfies Iroha's strict canonical relation.
///
/// Returns the point exactly when the encoding decompresses, is canonical, is not
/// of small order and lies in the prime-order subgroup; this is the relation the
/// strict batch verifier needs and the strict single verifier repeats.
#[inline]
pub(super) fn decompress_strict_r(r_bytes: &[u8; 32]) -> Option<EdwardsPoint> {
    decompress_canonical_r_for_subgroup_key(r_bytes).filter(is_torsion_free_vartime)
}

/// Decompress a signature `R` with every strict check except the subgroup check.
///
/// Only for a single verification against a key that passed the strict key
/// relation: the verification relation itself then implies that an accepted `R`
/// is torsion-free (see `Ed25519Sha512::verify_uncached_with_strict_key`).
#[inline]
pub(super) fn decompress_canonical_r_for_subgroup_key(r_bytes: &[u8; 32]) -> Option<EdwardsPoint> {
    let point = CompressedEdwardsY(*r_bytes).decompress()?;
    if !is_canonical_encoding(r_bytes) || point.is_small_order() {
        return None;
    }
    Some(point)
}

#[cfg(test)]
mod tests {
    use super::*;
    use curve25519_dalek::constants::{ED25519_BASEPOINT_POINT, EIGHT_TORSION};

    /// Every byte string whose canonicality is decided by a boundary of the predicate.
    fn boundary_encodings() -> Vec<[u8; 32]> {
        let mut out = Vec::new();
        let mut push_with_signs = |mut bytes: [u8; 32]| {
            bytes[31] &= 0x7f;
            out.push(bytes);
            bytes[31] |= 0x80;
            out.push(bytes);
        };
        // y = p - 40 ..= 2^255 - 1 covers both sides of the `y >= p` boundary,
        // including y = p - 1, p and p + 1 (the non-canonical encodings of -1, 0, 1).
        for offset in 0..=40_u8 {
            let mut bytes = [0xff; 32];
            bytes[31] = 0x7f;
            bytes[0] = 0xff - offset;
            push_with_signs(bytes);
        }
        for low in 0..=8_u8 {
            let mut bytes = [0; 32];
            bytes[0] = low;
            push_with_signs(bytes);
        }
        // Low limb wraps and near-boundary values in other bytes.
        for index in 0..32 {
            let mut bytes = [0xff; 32];
            bytes[31] = 0x7f;
            bytes[index] = if index == 31 { 0x7e } else { 0xfe };
            push_with_signs(bytes);
        }
        for torsion in EIGHT_TORSION {
            push_with_signs(torsion.compress().to_bytes());
        }
        // Prime-order points and points with every kind of torsion component.
        let mut point = ED25519_BASEPOINT_POINT;
        for step in 0..256 {
            push_with_signs(point.compress().to_bytes());
            push_with_signs((point + EIGHT_TORSION[step % 8]).compress().to_bytes());
            point = point + point + ED25519_BASEPOINT_POINT;
        }
        for seed in 0..=255_u8 {
            push_with_signs([seed; 32]);
            let mut bytes = [seed.wrapping_mul(37); 32];
            bytes[usize::from(seed) % 32] ^= 0x5a;
            push_with_signs(bytes);
        }
        out
    }

    #[test]
    fn canonical_encoding_matches_compress_round_trip() {
        let mut decompressed = 0_usize;
        for bytes in boundary_encodings() {
            let Some(point) = CompressedEdwardsY(bytes).decompress() else {
                continue;
            };
            decompressed += 1;
            assert_eq!(
                is_canonical_encoding(&bytes),
                point.compress().to_bytes() == bytes,
                "canonical predicate differs for {bytes:02x?}"
            );
        }
        assert!(
            decompressed > 600,
            "boundary corpus must exercise many points"
        );
    }

    #[test]
    fn canonical_encoding_rejects_every_noncanonical_torsion_spelling() {
        // y = 1 and y = -1 with a set sign bit decompress to x = 0 and are rejected.
        let mut identity_negative_zero = [0; 32];
        identity_negative_zero[0] = 1;
        identity_negative_zero[31] = 0x80;
        assert!(
            CompressedEdwardsY(identity_negative_zero)
                .decompress()
                .is_some()
        );
        assert!(!is_canonical_encoding(&identity_negative_zero));
        let mut minus_one_negative_zero = Y_MINUS_ONE;
        minus_one_negative_zero[31] |= 0x80;
        assert!(
            CompressedEdwardsY(minus_one_negative_zero)
                .decompress()
                .is_some()
        );
        assert!(!is_canonical_encoding(&minus_one_negative_zero));
        assert!(is_canonical_encoding(&Y_MINUS_ONE));
    }

    #[test]
    fn vartime_torsion_check_matches_dalek_on_every_coset() {
        let mut point = ED25519_BASEPOINT_POINT;
        for step in 0..64 {
            for torsion in EIGHT_TORSION {
                let candidate = point + torsion;
                assert_eq!(
                    is_torsion_free_vartime(&candidate),
                    candidate.is_torsion_free(),
                    "torsion predicate differs at step {step}"
                );
                assert_eq!(is_torsion_free_vartime(&torsion), torsion.is_torsion_free());
            }
            point = point + point + ED25519_BASEPOINT_POINT;
        }
        assert!(is_torsion_free_vartime(&EdwardsPoint::default()));
    }

    #[test]
    fn public_key_relation_matches_reference_rejections() {
        use crate::signature::ed25519::public_key::{KeyRejection, parse_array};
        // The key relation previously spelled with a compress round trip and dalek's
        // constant-time torsion ladder, in the same rejection order.
        fn reference(bytes: &[u8; 32]) -> Result<[u8; 32], KeyRejection> {
            if bytes.iter().all(|byte| *byte == 0) {
                return Err(KeyRejection::AllZero);
            }
            let point = CompressedEdwardsY(*bytes)
                .decompress()
                .ok_or(KeyRejection::Encoding)?;
            if point.compress().as_bytes() != bytes {
                return Err(KeyRejection::NonCanonical);
            }
            if point.is_small_order() {
                return Err(KeyRejection::SmallOrder);
            }
            if !point.is_torsion_free() {
                return Err(KeyRejection::Torsion);
            }
            Ok(point.compress().to_bytes())
        }
        let mut accepted = 0_usize;
        for bytes in boundary_encodings() {
            let actual = parse_array(&bytes).map(|key| key.to_bytes());
            accepted += usize::from(actual.is_ok());
            assert_eq!(
                actual,
                reference(&bytes),
                "key relation differs for {bytes:02x?}"
            );
        }
        assert!(accepted > 100, "corpus must contain accepted keys");
    }

    #[test]
    fn strict_r_matches_reference_relation() {
        // The relation previously spelled with dalek's constant-time torsion ladder and
        // a compress round trip.
        fn reference(r_bytes: &[u8; 32]) -> Option<EdwardsPoint> {
            let point = CompressedEdwardsY(*r_bytes).decompress()?;
            if point.is_small_order()
                || !point.is_torsion_free()
                || point.compress().as_bytes() != r_bytes
            {
                return None;
            }
            Some(point)
        }
        for bytes in boundary_encodings() {
            assert_eq!(
                decompress_strict_r(&bytes),
                reference(&bytes),
                "strict R differs for {bytes:02x?}"
            );
        }
    }
}
