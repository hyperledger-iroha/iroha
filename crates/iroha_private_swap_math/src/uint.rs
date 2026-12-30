//! Minimal fixed-width 512-bit unsigned integer with checked arithmetic.
//!
//! 512 bits is the width of the contract's numeric mantissa domain and leaves a
//! margin above the largest intermediate of the swap arithmetic (408 bits, see
//! the crate documentation). Every operation that could exceed the width is
//! checked and returns `None`; nothing wraps.

use std::{cmp::Ordering, fmt};

const LIMBS: usize = 16;

/// A 512-bit unsigned integer (sixteen little-endian 32-bit limbs).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct U512 {
    limbs: [u32; LIMBS],
}

impl U512 {
    /// Zero.
    pub const ZERO: Self = Self { limbs: [0; LIMBS] };
    /// One.
    pub const ONE: Self = Self::from_u128(1);
    /// Width in bits.
    pub const BITS: u32 = 512;

    /// Widen a `u128`.
    pub const fn from_u128(value: u128) -> Self {
        let mut limbs = [0u32; LIMBS];
        let mut index = 0;
        while index < 4 {
            limbs[index] = (value >> (32 * index)) as u32;
            index += 1;
        }
        Self { limbs }
    }

    /// Narrow to `u128`, or `None` if the value does not fit.
    pub fn to_u128(self) -> Option<u128> {
        if self.limbs[4..].iter().any(|limb| *limb != 0) {
            return None;
        }
        Some(
            self.limbs[..4]
                .iter()
                .rev()
                .fold(0u128, |acc, limb| (acc << 32) | u128::from(*limb)),
        )
    }

    /// Whether the value is zero.
    pub fn is_zero(&self) -> bool {
        self.limbs.iter().all(|limb| *limb == 0)
    }

    /// Number of significant limbs.
    fn len(&self) -> usize {
        self.limbs
            .iter()
            .rposition(|limb| *limb != 0)
            .map_or(0, |index| index + 1)
    }

    /// Bit length (zero for zero).
    pub fn bits(&self) -> u32 {
        match self.len() {
            0 => 0,
            len => 32 * len as u32 - self.limbs[len - 1].leading_zeros(),
        }
    }

    /// `self + other`, or `None` on overflow.
    pub fn checked_add(&self, other: &Self) -> Option<Self> {
        let mut limbs = [0u32; LIMBS];
        let mut carry = 0u64;
        for (index, limb) in limbs.iter_mut().enumerate() {
            let sum = u64::from(self.limbs[index]) + u64::from(other.limbs[index]) + carry;
            *limb = sum as u32;
            carry = sum >> 32;
        }
        (carry == 0).then_some(Self { limbs })
    }

    /// `self - other`, or `None` if negative.
    pub fn checked_sub(&self, other: &Self) -> Option<Self> {
        let mut limbs = [0u32; LIMBS];
        let mut borrow = 0i64;
        for (index, limb) in limbs.iter_mut().enumerate() {
            let difference = i64::from(self.limbs[index]) - i64::from(other.limbs[index]) - borrow;
            *limb = difference as u32;
            borrow = i64::from(difference < 0);
        }
        (borrow == 0).then_some(Self { limbs })
    }

    /// `self * other`, or `None` on overflow.
    pub fn checked_mul(&self, other: &Self) -> Option<Self> {
        let mut wide = [0u32; 2 * LIMBS];
        for (i, left) in self.limbs.iter().enumerate() {
            if *left == 0 {
                continue;
            }
            let mut carry = 0u64;
            for (j, right) in other.limbs.iter().enumerate() {
                let product = u64::from(*left) * u64::from(*right) + u64::from(wide[i + j]) + carry;
                wide[i + j] = product as u32;
                carry = product >> 32;
            }
            wide[i + LIMBS] = carry as u32;
        }
        if wide[LIMBS..].iter().any(|limb| *limb != 0) {
            return None;
        }
        let mut limbs = [0u32; LIMBS];
        limbs.copy_from_slice(&wide[..LIMBS]);
        Some(Self { limbs })
    }

    /// `10^exponent`, or `None` above 512 bits.
    pub fn checked_pow10(exponent: u32) -> Option<Self> {
        let mut value = Self::ONE;
        let mut left = exponent;
        while left > 0 {
            let step = left.min(19);
            value = value.checked_mul(&Self::from_u128(10u128.pow(step)))?;
            left -= step;
        }
        Some(value)
    }

    /// Truncating `(quotient, remainder)`, or `None` for a zero divisor.
    ///
    /// Knuth's algorithm D (TAOCP 4.3.1) on 32-bit digits.
    pub fn div_rem(&self, divisor: &Self) -> Option<(Self, Self)> {
        if divisor.is_zero() {
            return None;
        }
        if self < divisor {
            return Some((Self::ZERO, *self));
        }
        let n = divisor.len();
        let m = self.len();
        let mut quotient = [0u32; LIMBS];
        if n == 1 {
            let digit = u64::from(divisor.limbs[0]);
            let mut remainder = 0u64;
            for index in (0..m).rev() {
                let current = (remainder << 32) | u64::from(self.limbs[index]);
                quotient[index] = (current / digit) as u32;
                remainder = current % digit;
            }
            return Some((
                Self { limbs: quotient },
                Self::from_u128(u128::from(remainder)),
            ));
        }
        let shift = divisor.limbs[n - 1].leading_zeros();
        let high = |value: u32| (u64::from(value) >> (32 - shift)) as u32;
        let mut vn = [0u32; LIMBS];
        for index in (1..n).rev() {
            vn[index] = (divisor.limbs[index] << shift) | high(divisor.limbs[index - 1]);
        }
        vn[0] = divisor.limbs[0] << shift;
        let mut un = [0u32; LIMBS + 1];
        un[m] = high(self.limbs[m - 1]);
        for index in (1..m).rev() {
            un[index] = (self.limbs[index] << shift) | high(self.limbs[index - 1]);
        }
        un[0] = self.limbs[0] << shift;

        let base = 1u64 << 32;
        let top = u64::from(vn[n - 1]);
        for j in (0..=m - n).rev() {
            let numerator = (u64::from(un[j + n]) << 32) | u64::from(un[j + n - 1]);
            let mut qhat = numerator / top;
            let mut rhat = numerator % top;
            while qhat >= base
                || u128::from(qhat) * u128::from(vn[n - 2])
                    > (u128::from(rhat) << 32) + u128::from(un[j + n - 2])
            {
                qhat -= 1;
                rhat += top;
                if rhat >= base {
                    break;
                }
            }
            let mut carry = 0i128;
            for index in 0..n {
                let product = u128::from(qhat) * u128::from(vn[index]);
                let t = i128::from(un[index + j]) - carry - i128::from(product as u32);
                un[index + j] = t as u32;
                carry = i128::from((product >> 32) as u64) - (t >> 32);
            }
            let t = i128::from(un[j + n]) - carry;
            un[j + n] = t as u32;
            if t < 0 {
                quotient[j] = (qhat - 1) as u32;
                let mut add_carry = 0u64;
                for index in 0..n {
                    let sum = u64::from(un[index + j]) + u64::from(vn[index]) + add_carry;
                    un[index + j] = sum as u32;
                    add_carry = sum >> 32;
                }
                un[j + n] = un[j + n].wrapping_add(add_carry as u32);
            } else {
                quotient[j] = qhat as u32;
            }
        }
        let mut remainder = [0u32; LIMBS];
        for index in 0..n - 1 {
            remainder[index] =
                (un[index] >> shift) | ((u64::from(un[index + 1]) << (32 - shift)) as u32);
        }
        remainder[n - 1] = un[n - 1] >> shift;
        Some((Self { limbs: quotient }, Self { limbs: remainder }))
    }
}

impl From<u128> for U512 {
    fn from(value: u128) -> Self {
        Self::from_u128(value)
    }
}

impl From<u64> for U512 {
    fn from(value: u64) -> Self {
        Self::from_u128(u128::from(value))
    }
}

impl From<u32> for U512 {
    fn from(value: u32) -> Self {
        Self::from_u128(u128::from(value))
    }
}

impl Ord for U512 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.limbs.iter().rev().cmp(other.limbs.iter().rev())
    }
}

impl PartialOrd for U512 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for U512 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_zero() {
            return f.write_str("0");
        }
        let chunk = Self::from_u128(1_000_000_000);
        let mut parts = Vec::new();
        let mut value = *self;
        while !value.is_zero() {
            let (quotient, remainder) = value.div_rem(&chunk).ok_or(fmt::Error)?;
            parts.push(remainder.to_u128().ok_or(fmt::Error)?);
            value = quotient;
        }
        let mut parts = parts.into_iter().rev();
        if let Some(first) = parts.next() {
            write!(f, "{first}")?;
        }
        for part in parts {
            write!(f, "{part:09}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for U512 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(value: u128) -> U512 {
        U512::from(value)
    }

    fn p10(exponent: u32) -> U512 {
        U512::checked_pow10(exponent).unwrap()
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn value(&mut self, max_limbs: usize) -> U512 {
            let mut limbs = [0u32; LIMBS];
            let len = (self.next() as usize) % (max_limbs + 1);
            for limb in limbs.iter_mut().take(len) {
                *limb = match self.next() % 5 {
                    0 => 0,
                    1 => u32::MAX,
                    _ => self.next() as u32,
                };
            }
            U512 { limbs }
        }
    }

    #[test]
    fn conversions_bits_and_display() {
        assert_eq!(n(u128::MAX).to_u128(), Some(u128::MAX));
        assert_eq!(U512::from(7u64), n(7));
        assert_eq!(U512::from(7u32), n(7));
        assert_eq!(p10(39).to_u128(), None);
        assert_eq!(U512::ZERO.bits(), 0);
        assert_eq!(n(1).bits(), 1);
        assert_eq!(n(u128::MAX).bits(), 128);
        assert_eq!(p10(28).bits(), 94);
        assert!(U512::ZERO.is_zero() && !U512::ONE.is_zero());
        assert_eq!(p10(30).to_string(), format!("1{}", "0".repeat(30)));
        assert_eq!(format!("{:?}", n(1_000_000_007)), "1000000007");
        assert_eq!(U512::ZERO.to_string(), "0");
        assert_eq!(U512::BITS, 512);
    }

    #[test]
    fn checked_arithmetic() {
        assert_eq!(n(2).checked_add(&n(3)), Some(n(5)));
        assert_eq!(n(2).checked_sub(&n(3)), None);
        assert_eq!(n(3).checked_sub(&n(3)), Some(U512::ZERO));
        assert_eq!(n(u128::MAX).checked_add(&n(1)).unwrap().bits(), 129);
        let max = U512 {
            limbs: [u32::MAX; LIMBS],
        };
        assert_eq!(max.checked_add(&n(1)), None);
        assert_eq!(max.checked_mul(&n(2)), None);
        assert_eq!(max.checked_mul(&n(1)), Some(max));
        assert_eq!(U512::checked_pow10(154).map(|v| v.bits()), Some(512));
        assert_eq!(U512::checked_pow10(155), None);
        assert_eq!(p10(20).checked_mul(&p10(20)), Some(p10(40)));
        assert!(n(5) < n(6) && p10(40) > n(u128::MAX));
    }

    #[test]
    fn division_known_values() {
        assert_eq!(n(7).div_rem(&U512::ZERO), None);
        assert_eq!(n(7).div_rem(&n(9)), Some((U512::ZERO, n(7))));
        assert_eq!(
            p10(34).div_rem(&n(1_001_000)).unwrap().0.to_string(),
            "9990009990009990009990009990"
        );
        let (q, r) = p10(60)
            .div_rem(&p10(30).checked_add(&n(1)).unwrap())
            .unwrap();
        assert_eq!(q.to_string(), "999999999999999999999999999999");
        assert_eq!(r.to_string(), "1");
    }

    #[test]
    fn division_identity_random() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        for _ in 0..20_000 {
            let a = rng.value(LIMBS);
            let b = rng.value(9);
            let Some((q, r)) = a.div_rem(&b) else {
                assert!(b.is_zero());
                continue;
            };
            assert!(r < b);
            assert_eq!(q.checked_mul(&b).unwrap().checked_add(&r), Some(a));
        }
        // Small divisors against u128 arithmetic.
        for _ in 0..5_000 {
            let a = (u128::from(rng.next()) << 64) | u128::from(rng.next());
            let b = u128::from(rng.next() >> (rng.next() % 64)).max(1);
            let (q, r) = n(a).div_rem(&n(b)).unwrap();
            assert_eq!((q.to_u128(), r.to_u128()), (Some(a / b), Some(a % b)));
        }
    }
}
