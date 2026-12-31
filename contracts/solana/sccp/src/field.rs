//! The base field of BLS12-381 and its quadratic extension, in Montgomery form.
//!
//! Solana has syscalls for the curve groups and the pairing, but none for the field, and hashing
//! a message to G2 needs field arithmetic (`specs/sccp.md` §3.8 step 8).

use std::ops::{Add, Mul, Neg, Sub};

use crate::constants::{MONT_INV, MONT_R, MONT_R2, MONT_R2_HIGH, P, P_DIGITS};

/// Bits of one digit of a product, and the mask of a digit.
const BITS: u32 = 28;
const DIGIT: u64 = (1 << BITS) - 1;

/// An element of the base field, below `P`, in Montgomery form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fp(pub [u64; 6]);

/// `lhs + rhs + carry` as `(low word, carry)`.
#[inline(always)]
const fn adc(lhs: u64, rhs: u64, carry: u64) -> (u64, u64) {
    let sum = lhs as u128 + rhs as u128 + carry as u128;
    (sum as u64, (sum >> 64) as u64)
}

/// `lhs − rhs − borrow` as `(low word, borrow)` with a borrow of 0 or 1.
#[inline(always)]
const fn sbb(lhs: u64, rhs: u64, borrow: u64) -> (u64, u64) {
    let (first, under) = lhs.overflowing_sub(rhs);
    let (second, again) = first.overflowing_sub(borrow);
    (second, under as u64 | again as u64)
}

/// `value` as eight big-endian bytes at word `index` of a 48-byte number, most significant first.
fn word(bytes: &[u8], index: usize) -> u64 {
    let mut out = [0_u8; 8];
    out.copy_from_slice(&bytes[8 * index..8 * index + 8]);
    u64::from_be_bytes(out)
}

/// The digits of a 384-bit number, least significant first.
#[inline(always)]
fn digits(&[a, b, c, d, e, f]: &[u64; 6]) -> [u64; 14] {
    [
        a,
        a >> 28,
        a >> 56 | b << 8,
        b >> 20,
        b >> 48 | c << 16,
        c >> 12,
        c >> 40 | d << 24,
        d >> 4,
        d >> 32,
        d >> 60 | e << 4,
        e >> 24,
        e >> 52 | f << 12,
        f >> 16,
        f >> 44,
    ]
    .map(|digit| digit & DIGIT)
}

/// The inverse of [`digits`] for digits below `2^28`.
#[inline(always)]
fn words(of: &[u64; 14]) -> [u64; 6] {
    [
        of[0] | of[1] << 28 | of[2] << 56,
        of[2] >> 8 | of[3] << 20 | of[4] << 48,
        of[4] >> 16 | of[5] << 12 | of[6] << 40,
        of[6] >> 24 | of[7] << 4 | of[8] << 32 | of[9] << 60,
        of[9] >> 4 | of[10] << 24 | of[11] << 52,
        of[11] >> 12 | of[12] << 16 | of[13] << 44,
    ]
}

impl Fp {
    /// Zero.
    pub const ZERO: Self = Self([0; 6]);
    /// One.
    pub const ONE: Self = Self(MONT_R);

    /// `value − P` if `value ≥ P`, for any `value < 2·P`.
    #[inline(always)]
    fn reduced(value: [u64; 6]) -> Self {
        let mut out = [0_u64; 6];
        let mut borrow = 0;
        for index in 0..6 {
            (out[index], borrow) = sbb(value[index], P[index], borrow);
        }
        if borrow == 0 {
            Self(out)
        } else {
            Self(value)
        }
    }

    /// Montgomery product `lhs · rhs / 2^392`. `lhs` may be any 384-bit number; `rhs` is below `P`.
    ///
    /// The Solana VM has no widening multiplication, and splitting 64-bit words for one costs twice
    /// as much as these digits. A sum holds at most 28 products below `2^56` and 14 carries below
    /// `2^35`, so nothing here wraps: the wrapping operations only leave out the overflow checks.
    #[inline(never)]
    fn product(lhs: &[u64; 6], rhs: &[u64; 6]) -> Self {
        let (lhs, rhs) = (digits(lhs), digits(rhs));
        // The last digit stays zero until the carries are added.
        let mut acc = [0_u64; 14];
        for digit in lhs {
            let low = acc[0].wrapping_add(digit.wrapping_mul(rhs[0]));
            let factor = (low & DIGIT).wrapping_mul(MONT_INV) & DIGIT;
            let carry = low.wrapping_add(factor.wrapping_mul(P_DIGITS[0])) >> BITS;
            for index in 1..14 {
                acc[index - 1] = acc[index]
                    .wrapping_add(digit.wrapping_mul(rhs[index]))
                    .wrapping_add(factor.wrapping_mul(P_DIGITS[index]));
            }
            acc[0] = acc[0].wrapping_add(carry);
        }
        let mut carry = 0;
        for word in &mut acc {
            let sum = word.wrapping_add(carry);
            *word = sum & DIGIT;
            carry = sum >> BITS;
        }
        // The value is below `P + 2^384 · P / 2^392`, so one subtraction reduces it.
        Self::reduced(words(&acc))
    }

    /// Whether this is zero.
    #[must_use]
    pub fn is_zero(self) -> bool {
        self.0 == [0; 6]
    }

    /// Reads 48 big-endian bytes; `None` for a number that is not below `P`.
    #[must_use]
    pub fn from_be_bytes(bytes: &[u8; 48]) -> Option<Self> {
        let raw: [u64; 6] = core::array::from_fn(|index| word(bytes, 5 - index));
        let mut borrow = 0;
        for index in 0..6 {
            (_, borrow) = sbb(raw[index], P[index], borrow);
        }
        (borrow == 1).then(|| Self::product(&raw, &MONT_R2))
    }

    /// Reduces 64 big-endian bytes modulo `P` (RFC 9380 `hash_to_field`).
    #[must_use]
    pub fn from_wide_be_bytes(bytes: &[u8; 64]) -> Self {
        let low: [u64; 6] = core::array::from_fn(|index| word(bytes, 7 - index));
        let high = [word(bytes, 1), word(bytes, 0), 0, 0, 0, 0];
        Self::product(&low, &MONT_R2) + Self::product(&high, &MONT_R2_HIGH)
    }

    /// The canonical 48 big-endian bytes.
    #[must_use]
    pub fn to_be_bytes(self) -> [u8; 48] {
        let raw = self.canonical();
        let mut out = [0_u8; 48];
        for index in 0..6 {
            out[8 * index..8 * index + 8].copy_from_slice(&raw[5 - index].to_be_bytes());
        }
        out
    }

    /// The number itself, least significant word first.
    fn canonical(self) -> [u64; 6] {
        Self::product(&self.0, &[1, 0, 0, 0, 0, 0]).0
    }
}

impl Add for Fp {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        let mut out = [0_u64; 6];
        let mut carry = 0;
        for (index, limb) in out.iter_mut().enumerate() {
            (*limb, carry) = adc(self.0[index], rhs.0[index], carry);
        }
        Self::reduced(out)
    }
}

impl Sub for Fp {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        let mut out = [0_u64; 6];
        let mut borrow = 0;
        for (index, limb) in out.iter_mut().enumerate() {
            (*limb, borrow) = sbb(self.0[index], rhs.0[index], borrow);
        }
        if borrow != 0 {
            let mut carry = 0;
            for index in 0..6 {
                (out[index], carry) = adc(out[index], P[index], carry);
            }
        }
        Self(out)
    }
}

impl Mul for Fp {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        Self::product(&self.0, &rhs.0)
    }
}

impl Neg for Fp {
    type Output = Self;

    fn neg(self) -> Self {
        Self::ZERO - self
    }
}

/// An element `c0 + c1·u` of the quadratic extension, with `u² = −1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fp2 {
    /// Real part.
    pub c0: Fp,
    /// Imaginary part.
    pub c1: Fp,
}

impl Fp2 {
    /// Zero.
    pub const ZERO: Self = Self {
        c0: Fp::ZERO,
        c1: Fp::ZERO,
    };
    /// One.
    pub const ONE: Self = Self {
        c0: Fp::ONE,
        c1: Fp::ZERO,
    };

    /// Conjugate `c0 − c1·u`, which is also the Frobenius map.
    #[must_use]
    pub fn conjugate(self) -> Self {
        Self {
            c0: self.c0,
            c1: -self.c1,
        }
    }

    /// Square.
    #[must_use]
    pub fn square(self) -> Self {
        let cross = self.c0 * self.c1;
        Self {
            c0: (self.c0 + self.c1) * (self.c0 - self.c1),
            c1: cross + cross,
        }
    }

    /// Whether this is zero.
    #[must_use]
    pub fn is_zero(self) -> bool {
        self.c0.is_zero() && self.c1.is_zero()
    }

    /// RFC 9380 `sgn0` for a quadratic extension.
    #[must_use]
    pub fn sgn0(self) -> bool {
        let real = self.c0.canonical();
        if real == [0; 6] {
            self.c1.canonical()[0] & 1 == 1
        } else {
            real[0] & 1 == 1
        }
    }

    /// Reads `c1 ‖ c0`, the order of the big-endian point encodings.
    #[must_use]
    pub fn from_be_bytes(bytes: &[u8; 96]) -> Option<Self> {
        let mut part = [0_u8; 48];
        part.copy_from_slice(&bytes[..48]);
        let c1 = Fp::from_be_bytes(&part)?;
        part.copy_from_slice(&bytes[48..]);
        Some(Self {
            c0: Fp::from_be_bytes(&part)?,
            c1,
        })
    }

    /// Writes `c1 ‖ c0`.
    #[must_use]
    pub fn to_be_bytes(self) -> [u8; 96] {
        let mut out = [0_u8; 96];
        out[..48].copy_from_slice(&self.c1.to_be_bytes());
        out[48..].copy_from_slice(&self.c0.to_be_bytes());
        out
    }
}

impl Add for Fp2 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self {
            c0: self.c0 + rhs.c0,
            c1: self.c1 + rhs.c1,
        }
    }
}

impl Sub for Fp2 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self {
            c0: self.c0 - rhs.c0,
            c1: self.c1 - rhs.c1,
        }
    }
}

impl Mul for Fp2 {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        let real = self.c0 * rhs.c0;
        let imaginary = self.c1 * rhs.c1;
        let cross = (self.c0 + self.c1) * (rhs.c0 + rhs.c1);
        Self {
            c0: real - imaginary,
            c1: cross - real - imaginary,
        }
    }
}

impl Neg for Fp2 {
    type Output = Self;

    fn neg(self) -> Self {
        Self {
            c0: -self.c0,
            c1: -self.c1,
        }
    }
}
