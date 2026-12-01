//! Signed fixed-base combs for repeated verification with a public key.
//!
//! All indices and branches depend only on public verification inputs. For
//! related signed-comb geometry, see [Owens et al.](https://par.nsf.gov/servlets/purl/10586515).

use std::{cell::RefCell, sync::LazyLock};

use curve25519_dalek::{
    constants::ED25519_BASEPOINT_POINT, edwards::EdwardsPoint, scalar::Scalar, traits::Identity,
};
use hex_literal::hex;

const ORDER: [u8; 32] = hex!("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");
const WARMUP: u8 = 8;

/// Use q = x for odd x and q = x + L otherwise. Both represent x for a
/// prime-order point, and q < 2L fits in 254 bits. Transpose (q-1)/2 into
/// 32 row digits with eight columns spaced 32 bits apart.
fn comb_digits(scalar: &Scalar) -> [u8; 32] {
    let mut q = scalar.to_bytes();
    if q[0] & 1 == 0 {
        let mut carry = 0_u16;
        for (byte, order) in q.iter_mut().zip(ORDER) {
            carry += u16::from(*byte) + u16::from(order);
            *byte = carry as u8;
            carry >>= 8;
        }
    }
    let mut carry = 0;
    for byte in q.iter_mut().rev() {
        let next = *byte << 7;
        *byte = (*byte >> 1) | carry;
        carry = next;
    }
    std::array::from_fn(|row| {
        let mut digit = 0;
        for col in 0..8 {
            digit |= ((q[4 * col + row / 8] >> (row % 8)) & 1) << col;
        }
        digit
    })
}

struct Comb {
    top: EdwardsPoint,
    points: Box<[EdwardsPoint]>,
}

impl Comb {
    fn new(base: EdwardsPoint) -> Self {
        // C_j = [2^(32j)]P. A digit d selects D(d) = sum_j (2*d_j - 1) C_j.
        // D(!d) = -D(d), so only the 128 entries with d_7 = 0 are stored.
        let mut columns = [base; 8];
        for i in 1..8 {
            let mut column = columns[i - 1];
            for _ in 0..10 {
                column = column.mul_by_cofactor();
            }
            column = column + column;
            columns[i] = column + column;
        }
        let mut points = Vec::with_capacity(128);
        points.push(
            columns
                .iter()
                .fold(EdwardsPoint::identity(), |sum, c| sum - c),
        );
        for c in &columns[..7] {
            let twice = c + c;
            for i in 0..points.len() {
                points.push(points[i] + twice);
            }
        }
        Self {
            top: columns[7],
            points: points.into_boxed_slice(),
        }
    }

    #[inline]
    fn add_digit(&self, acc: EdwardsPoint, digit: u8) -> EdwardsPoint {
        if digit < 128 {
            acc + self.points[usize::from(digit)]
        } else {
            acc - self.points[usize::from(!digit)]
        }
    }

    fn double_scalar(&self, h: &Scalar, s: &Scalar) -> EdwardsPoint {
        static BASE: LazyLock<Comb> = LazyLock::new(|| Comb::new(ED25519_BASEPOINT_POINT));
        let base = &*BASE;
        let h = comb_digits(h);
        let s = comb_digits(s);
        // For each comb the 32 digit rows sum to [q - 2^256]P.
        // Starting with C_7 restores [2^256]P after the 32 doublings.
        let mut acc = self.top + base.top;
        for row in (0..32).rev() {
            acc = self.add_digit(acc + acc, h[row]);
            acc = base.add_digit(acc, s[row]);
        }
        acc
    }
}

#[derive(Default)]
struct RepeatedKey {
    last: [u8; 32],
    successes: u8,
    hot: Option<([u8; 32], Comb)>,
}

thread_local! {
    static REPEATED: RefCell<RepeatedKey> = RefCell::default();
}

/// Compare the uncofactored equation. Build one table per thread after enough
/// successful verifications with the same key to amortize its setup cost.
pub(super) fn matches(
    key: &[u8; 32],
    point: &EdwardsPoint,
    h: &Scalar,
    s: &Scalar,
    r: &[u8; 32],
) -> bool {
    REPEATED.with_borrow_mut(|cache| {
        if let Some((bytes, comb)) = &cache.hot
            && bytes == key
        {
            return comb.double_scalar(h, s).compress().as_bytes() == r;
        }
        let valid = EdwardsPoint::vartime_double_scalar_mul_basepoint(h, &-point, s)
            .compress()
            .as_bytes()
            == r;
        if valid {
            if &cache.last != key {
                cache.last = *key;
                cache.successes = 0;
            }
            cache.successes = cache.successes.saturating_add(1);
            if cache.successes == WARMUP {
                cache.hot = Some((*key, Comb::new(-point)));
            }
        }
        valid
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, SeedableRng};

    #[test]
    fn signed_combs_match_dalek_at_scalar_boundaries_and_randomly() {
        let point = ED25519_BASEPOINT_POINT * Scalar::from(12345_u64);
        let comb = Comb::new(-point);
        let mut scalars = vec![Scalar::ZERO, Scalar::ONE, -Scalar::ONE, Scalar::from(2u8)];
        for bit in 0..253 {
            let mut bytes = [0; 32];
            bytes[bit / 8] = 1 << (bit % 8);
            scalars.push(Scalar::from_bytes_mod_order(bytes));
        }
        let mut rng = rand_chacha::ChaCha20Rng::from_seed([0x93; 32]);
        for _ in 0..256 {
            let mut wide = [0; 64];
            rng.fill_bytes(&mut wide);
            scalars.push(Scalar::from_bytes_mod_order_wide(&wide));
        }
        for (h, s) in scalars.iter().zip(scalars.iter().rev()) {
            assert_eq!(
                comb.double_scalar(h, s),
                EdwardsPoint::vartime_double_scalar_mul_basepoint(h, &-point, s)
            );
        }
    }

    #[test]
    fn repeated_key_rejects_mismatches_before_and_after_warming() {
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKey::default());
        let response = Scalar::from(17_u8);
        let challenge = Scalar::from(23_u8);
        for secret in [9_u8, 11, 9] {
            let point = ED25519_BASEPOINT_POINT * Scalar::from(secret);
            let key = point.compress().to_bytes();
            let commitment =
                EdwardsPoint::vartime_double_scalar_mul_basepoint(&challenge, &-point, &response)
                    .compress()
                    .to_bytes();
            let wrong_response = response + Scalar::ONE;
            for _ in 0..WARMUP {
                assert!(!matches(
                    &key,
                    &point,
                    &challenge,
                    &wrong_response,
                    &commitment
                ));
            }
            REPEATED.with_borrow(|cache| assert!(cache.hot.as_ref().is_none_or(|v| v.0 != key)));
            for _ in 0..WARMUP + 2 {
                assert!(!matches(
                    &key,
                    &point,
                    &challenge,
                    &wrong_response,
                    &commitment
                ));
                assert!(matches(&key, &point, &challenge, &response, &commitment));
            }
            REPEATED.with_borrow(|cache| assert!(cache.hot.as_ref().is_some_and(|v| v.0 == key)));
        }
    }
}
