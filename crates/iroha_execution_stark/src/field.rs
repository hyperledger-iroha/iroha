//! Goldilocks prime field `p = 2^64 - 2^32 + 1` and its quartic extension `Fp4 = Fp[X]/(X^4 - 7)`.
//!
//! Elements are kept canonical (`< p`). The base field holds every committed trace value; the
//! extension holds every verifier challenge, the LogUp columns, the composition quotient and all
//! out-of-domain evaluations, so that field-size terms of the soundness bound are about `2^-190`.

use std::fmt;
use std::ops::{Add, AddAssign, Mul, MulAssign, Neg, Sub, SubAssign};

/// The Goldilocks modulus.
pub const MODULUS: u64 = 0xffff_ffff_0000_0001;
/// `2^64 mod p`, also `2^32 - 1`.
const EPSILON: u64 = 0xffff_ffff;
/// Multiplicative generator of `Fp^*`; it is a quadratic non-residue, so `X^4 - 7` is irreducible.
pub const GENERATOR: u64 = 7;
/// Largest `k` with `2^k | p - 1`.
pub const TWO_ADICITY: u32 = 32;
/// The constant `W` of the extension modulus `X^4 - W`.
pub const EXTENSION_W: u64 = 7;

/// A canonical Goldilocks field element.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Fp(u64);

impl fmt::Debug for Fp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A fixed transform factor scaled by R = 2^64 modulo p.
#[derive(Clone, Copy, Default)]
pub(crate) struct MontgomeryTwiddle(u64);

impl MontgomeryTwiddle {
    #[cfg(all(feature = "metal", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn scaled_word(self) -> u64 {
        self.0
    }

    pub(crate) fn new(factor: Fp) -> Self {
        Self((factor * Fp(EPSILON)).0)
    }

    /// Computes (a + b·factor, a − b·factor), keeping both results canonical.
    #[inline]
    pub(crate) fn butterfly(self, a: Fp, b: Fp) -> (Fp, Fp) {
        let product = u128::from(b.0) * u128::from(self.0);
        let lo = product as u64;
        let hi = (product >> 64) as u64;
        // p^-1 = 1 + 2^32 modulo R, so m·p has the same low word as product.
        let (m, carry) = lo.overflowing_add(lo << 32);
        // Writing m = H·2^32 + L gives ceil(m·EPSILON/R) = H + [L > H].
        // L is lo's low half and H is the sum of its halves modulo 2^32,
        // so the carry in that sum is exactly [L > H].
        let mp_hi = m - (m >> 32) - u64::from(carry);
        // Both high words are < p. Their field difference is (product − m·p)/R.
        let t = Fp(hi) - Fp(mp_hi);

        // a + EPSILON fits in one word. The next addition carries iff a+t >= p.
        let (sum, carry) = (a.0 + EPSILON).overflowing_add(t.0);
        let plus = if carry {
            sum
        } else {
            sum.wrapping_sub(EPSILON)
        };
        (Fp(plus), a - t)
    }
}

#[inline]
const fn reduce128(x: u128) -> u64 {
    let lo = x as u64;
    let hi = (x >> 64) as u64;
    let hi_hi = hi >> 32;
    let hi_lo = hi & EPSILON;
    let (mut t0, borrow) = lo.overflowing_sub(hi_hi);
    if borrow {
        // 2^96 = -1, so subtracting hi_hi borrowed 2^64 = EPSILON (mod p).
        t0 = t0.wrapping_sub(EPSILON);
    }
    let t1 = hi_lo * EPSILON;
    let (sum, carry) = t0.overflowing_add(t1);
    let res = sum.wrapping_add(EPSILON * (carry as u64));
    if res >= MODULUS { res - MODULUS } else { res }
}

impl Fp {
    /// Additive identity.
    pub const ZERO: Self = Self(0);
    /// Multiplicative identity.
    pub const ONE: Self = Self(1);
    /// The element two.
    pub const TWO: Self = Self(2);

    /// Builds an element from any `u64`, reducing modulo `p`.
    #[inline]
    pub const fn new(value: u64) -> Self {
        Self(if value >= MODULUS {
            value - MODULUS
        } else {
            value
        })
    }

    /// Embeds a signed integer with `|value| < p`.
    #[inline]
    pub const fn from_i64(value: i64) -> Self {
        if value >= 0 {
            Self::new(value as u64)
        } else {
            Self(MODULUS - value.unsigned_abs())
        }
    }

    /// Embeds a signed 128-bit integer reduced modulo `p`.
    pub fn from_i128(value: i128) -> Self {
        if let Ok(small) = i64::try_from(value) {
            return Self::from_i64(small);
        }
        let magnitude = Self(reduce128(value.unsigned_abs()));
        if value < 0 { -magnitude } else { magnitude }
    }

    /// The canonical representative in `[0, p)`.
    #[inline]
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Interprets the element as a signed integer in `(-p/2, p/2]`.
    #[inline]
    pub const fn as_i64_centered(self) -> i64 {
        // Both branches are below p/2 < 2^63, so the conversions are exact.
        if self.0 > MODULUS / 2 {
            -(MODULUS - self.0).cast_signed()
        } else {
            self.0.cast_signed()
        }
    }

    /// Whether this is zero.
    #[inline]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// `self * self`.
    #[inline]
    #[must_use]
    pub fn square(self) -> Self {
        self * self
    }

    /// `self^exponent`.
    #[must_use]
    pub fn pow(self, mut exponent: u64) -> Self {
        let mut base = self;
        let mut acc = Self::ONE;
        while exponent > 0 {
            if exponent & 1 == 1 {
                acc *= base;
            }
            base = base.square();
            exponent >>= 1;
        }
        acc
    }

    /// Multiplicative inverse, or `None` for zero.
    pub fn inverse(self) -> Option<Self> {
        if self.is_zero() {
            None
        } else {
            Some(self.pow(MODULUS - 2))
        }
    }

    /// A primitive `2^log_n`-th root of unity.
    ///
    /// # Panics
    /// Panics if `log_n > 32`.
    pub fn two_adic_generator(log_n: u32) -> Self {
        assert!(log_n <= TWO_ADICITY, "Goldilocks has two-adicity 32");
        let root = Self(GENERATOR).pow((MODULUS - 1) >> TWO_ADICITY);
        root.pow(1u64 << (TWO_ADICITY - log_n))
    }

    /// Little-endian bytes of the canonical representative.
    pub const fn to_le_bytes(self) -> [u8; 8] {
        self.0.to_le_bytes()
    }

    /// Parses canonical little-endian bytes, rejecting values `>= p`.
    pub fn from_canonical_le_bytes(bytes: [u8; 8]) -> Option<Self> {
        let value = u64::from_le_bytes(bytes);
        (value < MODULUS).then_some(Self(value))
    }
}

impl Add for Fp {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        let (sum, overflow) = self.0.overflowing_add(rhs.0);
        if overflow {
            Self(sum + EPSILON)
        } else if sum >= MODULUS {
            Self(sum - MODULUS)
        } else {
            Self(sum)
        }
    }
}

impl Sub for Fp {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        let (diff, borrow) = self.0.overflowing_sub(rhs.0);
        if borrow {
            Self(diff.wrapping_sub(EPSILON))
        } else {
            Self(diff)
        }
    }
}

impl Neg for Fp {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        if self.0 == 0 {
            self
        } else {
            Self(MODULUS - self.0)
        }
    }
}

impl Mul for Fp {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self(reduce128(u128::from(self.0) * u128::from(rhs.0)))
    }
}

impl AddAssign for Fp {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl SubAssign for Fp {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}

impl MulAssign for Fp {
    #[inline]
    fn mul_assign(&mut self, rhs: Self) {
        *self = *self * rhs;
    }
}

impl From<u64> for Fp {
    fn from(value: u64) -> Self {
        Self::new(value)
    }
}

impl From<u32> for Fp {
    fn from(value: u32) -> Self {
        Self(u64::from(value))
    }
}

/// Inverts every nonzero element in place with one field inversion (Montgomery's trick).
///
/// # Panics
/// Panics if any element is zero.
pub fn batch_inverse(values: &mut [Fp]) {
    if values.is_empty() {
        return;
    }
    let mut prefix = Vec::with_capacity(values.len());
    let mut acc = Fp::ONE;
    for value in values.iter() {
        prefix.push(acc);
        acc *= *value;
    }
    let mut inv = acc.inverse().expect("batch_inverse input contains zero");
    for (value, before) in values.iter_mut().zip(prefix).rev() {
        let original = *value;
        *value = inv * before;
        inv *= original;
    }
}

/// An element `c0 + c1 X + c2 X^2 + c3 X^3` of `Fp[X]/(X^4 - 7)`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Fp4(pub [Fp; 4]);

impl fmt::Debug for Fp4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fp4{:?}", self.0)
    }
}

#[inline]
fn mul_w(x: Fp) -> Fp {
    // 7x = 8x - x.
    let doubled = x + x;
    let quadrupled = doubled + doubled;
    quadrupled + quadrupled - x
}

#[derive(Clone, Copy, Default)]
struct WeightedSum {
    low: [u128; 4],
    carries: [u64; 4],
}

impl WeightedSum {
    #[inline]
    fn add(&mut self, scalar: Fp, weight: Fp4) {
        for i in 0..4 {
            let product = u128::from(scalar.0) * u128::from(weight.0[i].0);
            let (sum, carry) = self.low[i].overflowing_add(product);
            self.low[i] = sum;
            self.carries[i] += u64::from(carry);
        }
    }

    #[inline]
    fn finish(self) -> Fp4 {
        // 2^128 is congruent to −2^32 modulo the Goldilocks prime.
        Fp4(std::array::from_fn(|i| {
            Fp(reduce128(self.low[i])) - Fp(reduce128(u128::from(self.carries[i]) << 32))
        }))
    }
}

impl Fp4 {
    /// Dot product of base-field scalars and extension weights. Each coordinate accumulates the
    /// integer products first. An iterator with a `usize` length adds at most `u64::MAX` carries.
    #[inline]
    pub(crate) fn weighted_sum(terms: impl ExactSizeIterator<Item = (Fp, Fp4)>) -> Self {
        let mut sum = WeightedSum::default();
        for (scalar, weight) in terms {
            sum.add(scalar, weight);
        }
        sum.finish()
    }

    /// Combine neighboring polynomial coefficients with identical extension weights.
    #[inline]
    pub(crate) fn weighted_column_tile<const T: usize>(
        terms: &[(&[Fp], Self)],
        start: usize,
        output: &mut [Self],
    ) {
        assert!(output.len() <= T);
        let mut tile = [WeightedSum::default(); T];
        for &(column, weight) in terms {
            let coefficients = &column[start..start + output.len()];
            for (sum, &scalar) in tile.iter_mut().zip(coefficients) {
                sum.add(scalar, weight);
            }
        }
        for (dest, sum) in output.iter_mut().zip(tile) {
            *dest = sum.finish();
        }
    }

    /// Additive identity.
    pub const ZERO: Self = Self([Fp::ZERO; 4]);
    /// Multiplicative identity.
    pub const ONE: Self = Self([Fp::ONE, Fp::ZERO, Fp::ZERO, Fp::ZERO]);

    /// Embeds a base-field element.
    #[inline]
    pub const fn from_base(value: Fp) -> Self {
        Self([value, Fp::ZERO, Fp::ZERO, Fp::ZERO])
    }

    /// Whether every coefficient is zero.
    pub fn is_zero(self) -> bool {
        self.0.iter().all(|c| c.is_zero())
    }

    /// Multiplies by a base-field element.
    #[inline]
    #[must_use]
    pub fn mul_base(self, rhs: Fp) -> Self {
        Self([
            self.0[0] * rhs,
            self.0[1] * rhs,
            self.0[2] * rhs,
            self.0[3] * rhs,
        ])
    }

    /// Adds a base-field element.
    #[inline]
    #[must_use]
    pub fn add_base(self, rhs: Fp) -> Self {
        Self([self.0[0] + rhs, self.0[1], self.0[2], self.0[3]])
    }

    /// `self * self`.
    #[inline]
    #[must_use]
    pub fn square(self) -> Self {
        self * self
    }

    /// `self^exponent`.
    #[must_use]
    pub fn pow(self, mut exponent: u64) -> Self {
        let mut base = self;
        let mut acc = Self::ONE;
        while exponent > 0 {
            if exponent & 1 == 1 {
                acc *= base;
            }
            base = base.square();
            exponent >>= 1;
        }
        acc
    }

    /// Multiplicative inverse through the tower `Fp2[X]/(X^2 - u)`, `u = X^2`, `u^2 = 7`.
    pub fn inverse(self) -> Option<Self> {
        let [a0, a1, a2, a3] = self.0;
        // self = A + X B with A = a0 + a2 u and B = a1 + a3 u in Fp2 = Fp[u]/(u^2 - 7).
        let fp2_mul =
            |x0: Fp, x1: Fp, y0: Fp, y1: Fp| (x0 * y0 + mul_w(x1 * y1), x0 * y1 + x1 * y0);
        let (aa0, aa1) = fp2_mul(a0, a2, a0, a2);
        let (bb0, bb1) = fp2_mul(a1, a3, a1, a3);
        // u * B^2 = (bb0 + bb1 u) u = 7 bb1 + bb0 u.
        let norm0 = aa0 - mul_w(bb1);
        let norm1 = aa1 - bb0;
        // Inverse of the Fp2 norm: (n0 - n1 u) / (n0^2 - 7 n1^2).
        let denom = norm0 * norm0 - mul_w(norm1 * norm1);
        let denom_inv = denom.inverse()?;
        let inv0 = norm0 * denom_inv;
        let inv1 = -norm1 * denom_inv;
        // (A - X B) / N.
        let (c0, c2) = fp2_mul(a0, a2, inv0, inv1);
        let (d0, d2) = fp2_mul(-a1, -a3, inv0, inv1);
        Some(Self([c0, d0, c2, d2]))
    }

    /// Little-endian bytes of the four canonical coefficients.
    pub fn to_le_bytes(self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (chunk, coefficient) in out.chunks_exact_mut(8).zip(self.0) {
            chunk.copy_from_slice(&coefficient.to_le_bytes());
        }
        out
    }
}

impl Add for Fp4 {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
            self.0[3] + rhs.0[3],
        ])
    }
}

impl Sub for Fp4 {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self([
            self.0[0] - rhs.0[0],
            self.0[1] - rhs.0[1],
            self.0[2] - rhs.0[2],
            self.0[3] - rhs.0[3],
        ])
    }
}

impl Neg for Fp4 {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self([-self.0[0], -self.0[1], -self.0[2], -self.0[3]])
    }
}

impl Mul for Fp4 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        let [b0, b1, b2, b3] = rhs.0;
        let [w1, w2, w3] = [b1, b2, b3].map(|coefficient| coefficient * Fp::new(EXTENSION_W));
        // X^4 = 7: each multiplication of rhs by X rotates its coordinates and
        // wraps the top coefficient to the bottom with a factor of seven.
        let shifts = [
            rhs,
            Self([w3, b0, b1, b2]),
            Self([w2, w3, b0, b1]),
            Self([w1, w2, w3, b0]),
        ];
        Self::weighted_sum(self.0.into_iter().zip(shifts))
    }
}

impl AddAssign for Fp4 {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        *self = *self + rhs;
    }
}

impl SubAssign for Fp4 {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        *self = *self - rhs;
    }
}

impl MulAssign for Fp4 {
    #[inline]
    fn mul_assign(&mut self, rhs: Self) {
        *self = *self * rhs;
    }
}

impl From<Fp> for Fp4 {
    fn from(value: Fp) -> Self {
        Self::from_base(value)
    }
}

/// Inverts every nonzero extension element in place with one inversion.
///
/// # Panics
/// Panics if any element is zero.
pub fn batch_inverse_ext(values: &mut [Fp4]) {
    if values.is_empty() {
        return;
    }
    let mut prefix = Vec::with_capacity(values.len());
    let mut acc = Fp4::ONE;
    for value in values.iter() {
        prefix.push(acc);
        acc *= *value;
    }
    let mut inv = acc
        .inverse()
        .expect("batch_inverse_ext input contains zero");
    for (value, before) in values.iter_mut().zip(prefix).rev() {
        let original = *value;
        *value = inv * before;
        inv *= original;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_twiddle_butterflies_match_integer_remainders() {
        let p = u128::from(MODULUS);
        let check = |a: u64, b: u64, factor: u64| {
            let t = u128::from(b) * u128::from(factor) % p;
            let (plus, minus) = MontgomeryTwiddle::new(Fp(factor)).butterfly(Fp(a), Fp(b));
            assert_eq!(u128::from(plus.as_u64()), (u128::from(a) + t) % p);
            assert_eq!(u128::from(minus.as_u64()), (u128::from(a) + p - t) % p);
        };
        let edges = [
            0,
            1,
            2,
            EPSILON,
            EPSILON + 1,
            1 << 63,
            MODULUS - 2,
            MODULUS - 1,
        ];
        for a in edges {
            for b in edges {
                for factor in edges {
                    check(a, b, factor);
                }
            }
        }
        let mut state = 0xc71a_5b23_34dc_79bd_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % MODULUS
        };
        for _ in 0..8192 {
            check(next(), next(), next());
        }
    }

    #[test]
    fn delayed_dot_matches_termwise_reduction_with_carries() {
        let mut seed = 0x121;
        let terms: Vec<_> = (0..8192)
            .map(|i| {
                let weight = Fp4([Fp::ZERO, Fp::ONE, -Fp::ONE, Fp::new(lcg(&mut seed))]);
                let scalar = if i % 2 == 0 {
                    -Fp::ONE
                } else {
                    Fp::new(lcg(&mut seed))
                };
                (scalar, weight)
            })
            .collect();
        for length in [0, 1, 2, 17, terms.len()] {
            let terms = &terms[..length];
            let expected = terms
                .iter()
                .fold(Fp4::ZERO, |sum, (v, w)| sum + w.mul_base(*v));
            assert_eq!(Fp4::weighted_sum(terms.iter().copied()), expected);
        }
    }

    fn lcg(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *state ^ (*state >> 29)
    }

    fn reference_mul(a: u64, b: u64) -> u64 {
        ((u128::from(a) * u128::from(b)) % u128::from(MODULUS)) as u64
    }

    #[test]
    fn base_arithmetic_matches_u128_reference() {
        let mut state = 7;
        let edge = [
            0,
            1,
            2,
            EPSILON,
            EPSILON + 1,
            MODULUS - 1,
            MODULUS - 2,
            1 << 63,
            (1 << 32) - 1,
        ];
        let mut samples: Vec<u64> = edge.to_vec();
        for _ in 0..2_000 {
            samples.push(lcg(&mut state) % MODULUS);
        }
        for &a in &samples {
            for &b in samples.iter().step_by(37) {
                let (x, y) = (Fp::new(a), Fp::new(b));
                assert_eq!((x * y).as_u64(), reference_mul(a, b));
                assert_eq!(
                    (x + y).as_u64(),
                    ((u128::from(a) + u128::from(b)) % u128::from(MODULUS)) as u64
                );
                assert_eq!(
                    (x - y).as_u64(),
                    ((u128::from(a) + u128::from(MODULUS) - u128::from(b)) % u128::from(MODULUS))
                        as u64
                );
            }
        }
    }

    #[test]
    fn signed_reduction_matches_euclidean_remainder() {
        let p = i128::from(MODULUS);
        let check = |v: i128| assert_eq!(Fp::from_i128(v).as_u64(), v.rem_euclid(p) as u64);
        for v in [
            i128::MIN,
            i128::MAX,
            -(1i128 << 96),
            -p,
            i128::from(i64::MIN),
            0,
            i128::from(i64::MAX),
            p,
            1i128 << 96,
        ] {
            for offset in -1..=1 {
                if let Some(x) = v.checked_add(offset) {
                    check(x);
                }
            }
        }
        let mut state = 31;
        for _ in 0..4096 {
            check(((i128::from(lcg(&mut state))) << 64) | i128::from(lcg(&mut state)));
        }
    }

    #[test]
    fn inverse_and_signed_embedding() {
        let mut state = 11;
        for _ in 0..200 {
            let x = Fp::new(lcg(&mut state));
            if x.is_zero() {
                continue;
            }
            assert_eq!(x * x.inverse().unwrap(), Fp::ONE);
        }
        assert_eq!(Fp::from_i64(-5) + Fp::from_i64(5), Fp::ZERO);
        assert_eq!(Fp::from_i64(-123_456).as_i64_centered(), -123_456);
        assert_eq!(Fp::from_i128(-(1i128 << 70)), -Fp::from_i128(1i128 << 70));
        let mut values: Vec<Fp> = (1..50u64).map(Fp::new).collect();
        let original = values.clone();
        batch_inverse(&mut values);
        for (a, b) in values.iter().zip(original) {
            assert_eq!(*a * b, Fp::ONE);
        }
    }

    #[test]
    fn roots_of_unity_have_exact_order() {
        for log_n in [1u32, 2, 5, 13, 20, 32] {
            let root = Fp::two_adic_generator(log_n);
            assert_eq!(root.pow(1u64 << log_n), Fp::ONE);
            assert_ne!(root.pow(1u64 << (log_n - 1)), Fp::ONE);
        }
        // 7 is a non-residue, as required for X^4 - 7 to be irreducible.
        assert_eq!(Fp::new(EXTENSION_W).pow((MODULUS - 1) / 2), -Fp::ONE);
    }

    #[test]
    fn extension_products_match_termwise_polynomial_multiplication() {
        fn check(a: Fp4, b: Fp4) {
            let mut coefficients = [Fp::ZERO; 7];
            for (i, x) in a.0.into_iter().enumerate() {
                for (j, y) in b.0.into_iter().enumerate() {
                    coefficients[i + j] += x * y;
                }
            }
            for k in 4..7 {
                coefficients[k - 4] += Fp::new(EXTENSION_W) * coefficients[k];
            }
            assert_eq!(a * b, Fp4(std::array::from_fn(|i| coefficients[i])));
        }

        let mut edges = vec![Fp4::ZERO, Fp4::ONE];
        for c in [
            Fp::ONE,
            -Fp::ONE,
            -Fp::TWO,
            Fp::new(1 << 32),
            Fp::new(1 << 63),
        ] {
            edges.push(Fp4([c; 4]));
            for i in 0..4 {
                let mut monomial = Fp4::ZERO;
                monomial.0[i] = c;
                edges.push(monomial);
            }
        }
        for &a in &edges {
            for &b in &edges {
                check(a, b);
            }
        }
        let mut seed = 0x3366_aa55;
        let mut random = || Fp4(std::array::from_fn(|_| Fp::new(lcg(&mut seed))));
        for _ in 0..4096 {
            check(random(), random());
        }
    }

    #[test]
    fn extension_field_axioms() {
        let mut state = 99;
        let mut rand4 = || {
            Fp4([
                Fp::new(lcg(&mut state)),
                Fp::new(lcg(&mut state)),
                Fp::new(lcg(&mut state)),
                Fp::new(lcg(&mut state)),
            ])
        };
        for _ in 0..200 {
            let (a, b, c) = (rand4(), rand4(), rand4());
            assert_eq!(a * b, b * a);
            assert_eq!((a * b) * c, a * (b * c));
            assert_eq!(a * (b + c), a * b + a * c);
            assert_eq!(a * a.inverse().unwrap(), Fp4::ONE);
            assert_eq!(a - a, Fp4::ZERO);
        }
        // X^4 = 7.
        let x = Fp4([Fp::ZERO, Fp::ONE, Fp::ZERO, Fp::ZERO]);
        assert_eq!(x.pow(4), Fp4::from_base(Fp::new(7)));
        // Frobenius-order check: a^(p^4 - 1) = 1 for nonzero a, via the multiplicative group size.
        let a = rand4();
        let p = MODULUS;
        let pow_p = |v: Fp4| v.pow(p);
        assert_eq!(pow_p(pow_p(pow_p(pow_p(a)))), a);
        let mut values: Vec<Fp4> = (0..20).map(|_| rand4()).collect();
        let original = values.clone();
        batch_inverse_ext(&mut values);
        for (a, b) in values.iter().zip(original) {
            assert_eq!(*a * b, Fp4::ONE);
        }
    }
}
