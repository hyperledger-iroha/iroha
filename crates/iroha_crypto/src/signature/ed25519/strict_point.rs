//! Exact public-input predicates for canonical, nonidentity prime-order Ed25519 points.
//!
//! The subgroup test specializes Dai, El Housni, Koshelev and Reijnders'
//! [Divide-and-Pair](https://eprint.iacr.org/2026/749) to a compressed Edwards y.
//! Code here operates only on public keys and signature commitments.

mod field;

use field::Fp;
use hex_literal::hex;

/// Little-endian bytes of `p - 1 = 2^255 - 20`, the canonical encoding of `y = -1`.
const Y_MINUS_ONE: [u8; 32] = {
    let mut bytes = [0xff; 32];
    bytes[0] = 0xec;
    bytes[31] = 0x7f;
    bytes
};

/// Check canonical y and the sign of x when x is zero.
///
/// For a decodable point this equals the compression roundtrip. Decompression reads the low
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

// Edwards d = -121665/121666. The isogenous Montgomery model uses A = 2(a+d)
// and B = (a-d)^2, where a = -1. Constants are canonical little-endian.
const D: Fp = Fp::from_bytes(hex!(
    "a3785913ca4deb75abd841414d0a700098e879777940c78c73fe6f2bee6c0352"
));
const A_MINUS_D: Fp = Fp::from_bytes(hex!(
    "4987a6ec35b2148a5427bebeb2f58fff6717868886bf38738c0190d41193fc2d"
));
const A: Fp = Fp::from_bytes(hex!(
    "57f1b226949bd6eb56b183829a14e00030d1f3eef2808e19e7fcdf56dcd90624"
));
const SQRT_M1: Fp = Fp::from_bytes(hex!(
    "b0a00e4a271beec478e42fad0618432fa7d7fb3d99004d2b0bdfc14f8024832b"
));
const SQRT_2_B_PRIME: Fp = Fp::from_bytes(hex!(
    "4c40eb97c83e9f1a09e458feee48bedc8d4b8660e4a7cfecdf760a985b374e18"
)); // sqrt(2(A² - 4B))
/// For nonsquare z the same exponentiation yields a root of 2z:
/// (1 ∓ i)² = ∓2i, where i² = -1 and r² = ±iz. The flag identifies a square z.
#[inline(never)]
fn sqrt_or_twice(z: Fp) -> (Fp, bool) {
    let r = z.pow_p58() * z;
    let square = r.square();
    if square == z {
        (r, true)
    } else if square == -z {
        (r * SQRT_M1, true)
    } else if square == SQRT_M1 * z {
        (r - r * SQRT_M1, false)
    } else {
        (r + r * SQRT_M1, false)
    }
}

/// Test a canonical compressed y directly, including curve membership and all
/// low-order exclusions. Changing the sign of x negates P, preserving membership.
pub(crate) fn is_strict_encoding(bytes: &[u8; 32]) -> bool {
    if !is_canonical_encoding(bytes) {
        return false;
    }
    let y = Fp::from_bytes(*bytes);
    let y2 = y.square();
    let delta = Fp::ONE - y2;
    let denom = Fp::ONE + D * y2;
    // Exclude x = 0 and y = 0 before the isogenies. Points of exact order
    // eight have no rational half and fail the first square-root check.
    if delta == Fp::ZERO || y == Fp::ZERO {
        return false;
    }

    // Scale the Montgomery coordinates by e = 1-y, giving u=(a-d)(1-y²),
    // w=2e/x. Inverting the first 2-isogeny needs wp²=4u and wp*w. Take
    // wp=2 sqrt(u) and wp*w=4e sqrt(-(a-d)(1+d y²)). These roots also
    // prove that x exists: their squared ratio is x². The denominator cannot
    // vanish because -1/d is a nonsquare. Either sign of x gives the same verdict.
    let mut e = Fp::ONE - y;
    let u = A_MINUS_D * delta;
    let (root_u, true) = sqrt_or_twice(u) else {
        return false;
    };
    let (root_product, true) = sqrt_or_twice(-A_MINUS_D * denom) else {
        return false;
    };
    let mut wp = root_u + root_u;
    let mut e2 = e.square();
    let twice_e = e + e;
    let twice_u = u + u;
    let up = twice_u + A * e2 - (twice_e + twice_e) * root_product;

    // Invert the second 2-isogeny. For nonsquare up, switch to the isomorphic
    // model scaled by sqrt(2up), taking the other preimage with negative w.
    let (root, is_square) = sqrt_or_twice(up);
    let v = if is_square {
        root
    } else {
        wp = wp * root;
        let v = SQRT_2_B_PRIME * e2;
        e = e * root;
        e2 = e.square();
        v
    };
    let twice_half_u = v.square() - A * e2 - v * wp;
    let half_w = if is_square { v } else { -v };

    // A half is divisible by four iff its reduced Tate pairing is trivial.
    // Its Miller value f = half_u (half_w + 2ie)² is a fourth power iff
    // f^((p-1)/4) = 1. Use 2f to omit the division by two in half_u:
    // 2^((p-1)/4) = i. Scaling the model multiplies f by a fourth power.
    let twice_f = twice_half_u * (half_w + SQRT_M1 * (e + e)).square();
    twice_f.pow_p58().square() * twice_f == SQRT_M1
}

#[cfg(test)]
mod tests {
    use super::*;
    use curve25519_dalek::{
        constants::{ED25519_BASEPOINT_POINT, EIGHT_TORSION},
        edwards::{CompressedEdwardsY, EdwardsPoint},
    };

    #[test]
    fn field_constants_and_roots_satisfy_the_curve_identities() {
        let from_u8 = |n: u8| {
            let mut bytes = [0; 32];
            bytes[0] = n;
            Fp::from_bytes(bytes)
        };
        let two = from_u8(2);
        let mut numerator = [0; 32];
        numerator[..4].copy_from_slice(&121665_u32.to_le_bytes());
        let numerator = Fp::from_bytes(numerator);
        assert!(D * (numerator + Fp::ONE) == -numerator);
        assert!(A_MINUS_D == -Fp::ONE - D);
        assert!(A == two * (D - Fp::ONE));
        assert!(SQRT_M1.square() == -Fp::ONE);
        assert!(SQRT_2_B_PRIME.square() == two * (A.square() - from_u8(4) * A_MINUS_D.square()));
        assert!(two.pow_p58().square() * two == SQRT_M1);
        for n in 0..=63 {
            let z = from_u8(n);
            let (root, true) = sqrt_or_twice(z.square()) else {
                panic!("a square must have a root");
            };
            assert!(root.square() == z.square());
            let (r, is_square) = sqrt_or_twice(z);
            assert!(r.square() == if is_square { z } else { z + z });
        }
    }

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
    fn quartic_membership_matches_dalek_on_every_coset() {
        let mut point = ED25519_BASEPOINT_POINT;
        for step in 0..64 {
            for torsion in EIGHT_TORSION {
                let candidate = point + torsion;
                assert_eq!(
                    is_strict_encoding(candidate.compress().as_bytes()),
                    candidate.is_torsion_free(),
                    "torsion predicate differs at step {step}"
                );
                assert!(!is_strict_encoding(torsion.compress().as_bytes()));
            }
            point = point + point + ED25519_BASEPOINT_POINT;
        }
        assert!(!is_strict_encoding(
            EdwardsPoint::default().compress().as_bytes()
        ));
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
            let actual = crate::test_allocations::without_allocations(|| parse_array(&bytes))
                .map(|key| key.to_bytes());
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
                is_strict_encoding(&bytes),
                reference(&bytes).is_some(),
                "strict R differs for {bytes:02x?}"
            );
        }
    }
}
