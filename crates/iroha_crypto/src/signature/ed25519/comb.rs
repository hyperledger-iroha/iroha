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
const KEY_LIMIT: usize = 64;

/// Use q = x for odd x and q = x + L otherwise. Both represent x for a
/// prime-order point, and q < 2L fits in 254 bits. Transpose (q-1)/2 into
/// 16 row digits with 16 columns spaced 16 bits apart.
fn comb_digits(scalar: &Scalar) -> [u16; 16] {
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
        for col in 0..16 {
            let bit = (q[2 * col + row / 8] >> (row % 8)) & 1;
            digit |= u16::from(bit) << col;
        }
        digit
    })
}

/// C_j = [2^(16j)]P. Split the 16 columns into independent signed tables.
/// A digit selects D(d) = sum_j (2*d_j - 1) C_j. Since D(!d) = -D(d),
/// store only entries with the high bit clear, followed by C_15 once.
fn build_table(base: EdwardsPoint, widths: &[usize]) -> Option<Box<[EdwardsPoint]>> {
    let mut columns = [base; 16];
    for i in 1..16 {
        let mut column = columns[i - 1];
        for _ in 0..5 {
            column = column.mul_by_cofactor();
        }
        columns[i] = column + column;
    }
    let size: usize = widths.iter().map(|width| 1 << (width - 1)).sum();
    let mut points = Vec::new();
    points.try_reserve_exact(size + 1).ok()?;
    let mut rest = &columns[..];
    for &width in widths {
        let (group, next) = rest.split_at(width);
        rest = next;
        let start = points.len();
        points.push(
            group
                .iter()
                .fold(EdwardsPoint::identity(), |sum, c| sum - c),
        );
        for c in &group[..width - 1] {
            let twice = c + c;
            for i in start..points.len() {
                points.push(points[i] + twice);
            }
        }
    }
    debug_assert!(rest.is_empty());
    points.push(columns[15]);
    Some(points.into_boxed_slice())
}

#[inline]
fn add_digit(acc: EdwardsPoint, table: &[EdwardsPoint], digit: u16) -> EdwardsPoint {
    let digit = usize::from(digit);
    let sign = table.len();
    if digit & sign == 0 {
        acc + table[digit & (sign - 1)]
    } else {
        acc - table[!digit & (sign - 1)]
    }
}

pub(super) struct Comb {
    key: Box<[EdwardsPoint]>,
    base: &'static [EdwardsPoint],
}

impl Comb {
    pub(super) fn try_new(base: EdwardsPoint) -> Option<Self> {
        // Three smaller tables cost only 16+16+32 entries per public key.
        // The two wider tables for B are shared across all keys and threads.
        static BASE: LazyLock<Option<Box<[EdwardsPoint]>>> =
            LazyLock::new(|| build_table(ED25519_BASEPOINT_POINT, &[8, 8]));
        Some(Self {
            base: BASE.as_deref()?,
            key: build_table(base, &[5, 5, 6])?,
        })
    }

    pub(super) fn double_scalar(&self, h: &Scalar, s: &Scalar) -> EdwardsPoint {
        let base = self.base;
        let key = &self.key;
        let h = comb_digits(h);
        let s = comb_digits(s);
        // Signed rows sum to [q - 2^256]P. Starting at C_15 restores
        // [2^256]P after the 16 doublings for both operands.
        let mut acc = key[64] + base[256];
        for row in (0..16).rev() {
            acc = add_digit(acc + acc, &key[..16], h[row]);
            acc = add_digit(acc, &key[16..32], h[row] >> 5);
            acc = add_digit(acc, &key[32..64], h[row] >> 10);
            acc = add_digit(acc, &base[..128], s[row]);
            acc = add_digit(acc, &base[128..256], s[row] >> 8);
        }
        acc
    }
}

struct RepeatedKey {
    bytes: [u8; 32],
    successes: u8,
    last_used: u64,
    hot: Option<Comb>,
}

// Keep warmup counters across interleaved signers. Only successful equations
// occupy a slot or refresh it. At most 64 × 65 points (650 KiB with 160-byte
// points) are retained per thread, allocated lazily after warmup.
struct RepeatedKeys {
    tick: u64,
    slots: [Option<RepeatedKey>; KEY_LIMIT],
}

impl RepeatedKeys {
    const EMPTY: Self = Self {
        tick: 0,
        slots: [const { None }; KEY_LIMIT],
    };
}

thread_local! {
    static REPEATED: RefCell<RepeatedKeys> = const { RefCell::new(RepeatedKeys::EMPTY) };
}

/// Stack-only equation for one-off keys and verification without retained tables.
/// Keep the variable-base multiplication and its temporaries off the hot path.
#[inline(never)]
pub(super) fn matches_direct(point: &EdwardsPoint, h: &Scalar, s: &Scalar, r: &[u8; 32]) -> bool {
    EdwardsPoint::vartime_double_scalar_mul_basepoint(h, &-point, s)
        .compress()
        .as_bytes()
        == r
}

/// Compare the uncofactored equation. Use the original double-scalar kernel
/// until enough successful verifications amortize precomputation for this key.
pub(super) fn matches(
    key: &[u8; 32],
    point: &EdwardsPoint,
    h: &Scalar,
    s: &Scalar,
    r: &[u8; 32],
) -> bool {
    REPEATED.with_borrow_mut(|cache| {
        let slot = cache
            .slots
            .iter_mut()
            .flatten()
            .find(|entry| &entry.bytes == key);
        let valid = if let Some(comb) = slot.as_ref().and_then(|entry| entry.hot.as_ref()) {
            comb.double_scalar(h, s).compress().as_bytes() == r
        } else {
            matches_direct(point, h, s, r)
        };
        if !valid {
            return false;
        }

        cache.tick = cache.tick.wrapping_add(1);
        if let Some(entry) = slot {
            entry.last_used = cache.tick;
            if entry.successes < WARMUP {
                entry.successes += 1;
                if entry.successes == WARMUP {
                    entry.hot = Comb::try_new(-point);
                }
            }
        } else {
            let victim = cache
                .slots
                .iter_mut()
                .min_by_key(|slot| slot.as_ref().map(|entry| entry.last_used))
                .expect("nonempty comb cache");
            *victim = Some(RepeatedKey {
                bytes: *key,
                successes: 1,
                last_used: cache.tick,
                hot: None,
            });
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, SeedableRng};

    #[test]
    fn signed_combs_match_dalek_at_scalar_boundaries_and_randomly() {
        let point = ED25519_BASEPOINT_POINT * Scalar::from(12345_u64);
        let comb = Comb::try_new(-point).unwrap();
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
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKeys::EMPTY);
        let s = Scalar::from(17_u8);
        let h = Scalar::from(23_u8);
        for (n, already_hot) in [(9_u8, false), (11, false), (9, true)] {
            let point = ED25519_BASEPOINT_POINT * Scalar::from(n);
            let key = point.compress().to_bytes();
            let r_bytes = EdwardsPoint::vartime_double_scalar_mul_basepoint(&h, &-point, &s)
                .compress()
                .to_bytes();
            for _ in 0..WARMUP {
                assert!(!matches(&key, &point, &h, &(s + Scalar::ONE), &r_bytes));
            }
            let hot = || {
                REPEATED.with_borrow(|cache| {
                    cache
                        .slots
                        .iter()
                        .flatten()
                        .any(|entry| entry.bytes == key && entry.hot.is_some())
                })
            };
            assert_eq!(hot(), already_hot);
            for _ in 0..WARMUP + 2 {
                assert!(!matches(&key, &point, &h, &(s + Scalar::ONE), &r_bytes));
                assert!(matches(&key, &point, &h, &s, &r_bytes));
            }
            assert!(hot());
        }
    }

    #[test]
    fn interleaved_keys_warm_independently_and_evict_only_on_success() {
        REPEATED.with_borrow_mut(|cache| *cache = RepeatedKeys::EMPTY);
        // Opposite points differ only in the last bit of the encoded key.
        let points = [ED25519_BASEPOINT_POINT, -ED25519_BASEPOINT_POINT];
        let keys = points.map(|point| point.compress().to_bytes());
        let challenge = Scalar::from(37_u8);
        let scalar = Scalar::from(71_u8);
        let expected = points.map(|point| {
            EdwardsPoint::vartime_double_scalar_mul_basepoint(&challenge, &-point, &scalar)
                .compress()
                .to_bytes()
        });
        let check = |index: usize, proof: usize| {
            matches(
                &keys[index],
                &points[index],
                &challenge,
                &scalar,
                &expected[proof],
            )
        };
        for _ in 0..WARMUP {
            assert!(check(0, 0));
            assert!(check(1, 1));
        }
        let hot = |index: usize| {
            REPEATED.with_borrow(|cache| {
                cache
                    .slots
                    .iter()
                    .flatten()
                    .any(|entry| entry.bytes == keys[index] && entry.hot.is_some())
            })
        };
        assert!(hot(0) && hot(1));
        assert!(!check(0, 1));
        assert!(check(0, 0));
        assert!(!check(1, 0));

        // Fill every other slot, then displace the older of the two tables.
        for n in 2..=KEY_LIMIT {
            let point = ED25519_BASEPOINT_POINT * Scalar::from(n as u64);
            let key = point.compress().to_bytes();
            let commitment = (ED25519_BASEPOINT_POINT * scalar - point * challenge)
                .compress()
                .to_bytes();
            assert!(matches(&key, &point, &challenge, &scalar, &commitment));
            assert!(hot(0));
            assert_eq!(hot(1), n < KEY_LIMIT);
        }
        assert!(check(0, 0));
        assert!(check(1, 1));
        assert!(!hot(1));
    }
}
