//! Exact rational numbers.

use core::{
    cmp::Ordering,
    fmt,
    ops::{Add, AddAssign, Mul, Neg, Sub},
};
pub use num_bigint::{BigInt, Sign};
use num_traits::{One, Signed, Zero};

/// An exact rational in lowest terms with a positive denominator.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Rational {
    num: BigInt,
    den: BigInt,
}

/// Greatest common divisor of two integers, non-negative.
#[must_use]
pub fn gcd(a: &BigInt, b: &BigInt) -> BigInt {
    let mut a = a.abs();
    let mut b = b.abs();
    while !b.is_zero() {
        let r = &a % &b;
        a = b;
        b = r;
    }
    a
}

/// `floor(a / b)` for `b > 0`.
#[must_use]
pub fn floor_div(a: &BigInt, b: &BigInt) -> BigInt {
    let q = a / b;
    let r = a % b;
    if r.sign() == Sign::Minus { q - 1 } else { q }
}

impl Rational {
    /// `num / den`, or `None` for a zero denominator.
    #[must_use]
    pub fn new(num: BigInt, den: BigInt) -> Option<Self> {
        if den.is_zero() {
            return None;
        }
        let g = gcd(&num, &den);
        let (mut num, mut den) = if g.is_one() || g.is_zero() {
            (num, den)
        } else {
            (num / &g, den / &g)
        };
        if den.is_negative() {
            num = -num;
            den = -den;
        }
        Some(Self { num, den })
    }

    /// The integer `value`.
    #[must_use]
    pub fn from_integer(value: BigInt) -> Self {
        Self {
            num: value,
            den: BigInt::one(),
        }
    }

    /// Zero.
    #[must_use]
    pub fn zero() -> Self {
        Self::from_integer(BigInt::zero())
    }

    /// One.
    #[must_use]
    pub fn one() -> Self {
        Self::from_integer(BigInt::one())
    }

    /// Numerator in lowest terms.
    #[must_use]
    pub const fn numer(&self) -> &BigInt {
        &self.num
    }

    /// Positive denominator in lowest terms.
    #[must_use]
    pub const fn denom(&self) -> &BigInt {
        &self.den
    }

    /// Whether the value is zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.num.is_zero()
    }

    /// Whether the value is a whole number.
    #[must_use]
    pub fn is_integer(&self) -> bool {
        self.den.is_one()
    }

    /// Whether the value is greater than zero.
    #[must_use]
    pub fn is_positive(&self) -> bool {
        self.num.is_positive()
    }

    /// Whether the value is less than zero.
    #[must_use]
    pub fn is_negative(&self) -> bool {
        self.num.is_negative()
    }

    /// Multiplicative inverse, or `None` for zero.
    #[must_use]
    pub fn recip(&self) -> Option<Self> {
        Self::new(self.den.clone(), self.num.clone())
    }

    /// Largest integer not above the value.
    #[must_use]
    pub fn floor(&self) -> BigInt {
        floor_div(&self.num, &self.den)
    }

    /// Smallest integer not below the value.
    #[must_use]
    pub fn ceil(&self) -> BigInt {
        -floor_div(&-&self.num, &self.den)
    }

    /// Parse `-?digits(/digits)?`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.split_once('/') {
            Some((n, d)) => Self::new(n.parse().ok()?, d.parse().ok()?),
            None => Some(Self::from_integer(text.parse().ok()?)),
        }
    }
}

impl From<i64> for Rational {
    fn from(value: i64) -> Self {
        Self::from_integer(BigInt::from(value))
    }
}

impl From<BigInt> for Rational {
    fn from(value: BigInt) -> Self {
        Self::from_integer(value)
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den.is_one() {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

impl fmt::Debug for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rational {
    fn cmp(&self, other: &Self) -> Ordering {
        if self.den == other.den {
            self.num.cmp(&other.num)
        } else {
            (&self.num * &other.den).cmp(&(&other.num * &self.den))
        }
    }
}

impl Add for &Rational {
    type Output = Rational;
    fn add(self, rhs: &Rational) -> Rational {
        if self.den == rhs.den {
            if self.den.is_one() {
                return Rational::from_integer(&self.num + &rhs.num);
            }
            return Rational::new(&self.num + &rhs.num, self.den.clone())
                .expect("denominator is positive");
        }
        Rational::new(
            &self.num * &rhs.den + &rhs.num * &self.den,
            &self.den * &rhs.den,
        )
        .expect("denominators are positive")
    }
}

impl Sub for &Rational {
    type Output = Rational;
    fn sub(self, rhs: &Rational) -> Rational {
        self + &-rhs
    }
}

impl Mul for &Rational {
    type Output = Rational;
    fn mul(self, rhs: &Rational) -> Rational {
        if self.den.is_one() && rhs.den.is_one() {
            return Rational::from_integer(&self.num * &rhs.num);
        }
        Rational::new(&self.num * &rhs.num, &self.den * &rhs.den)
            .expect("denominators are positive")
    }
}

impl Neg for &Rational {
    type Output = Rational;
    fn neg(self) -> Rational {
        Rational {
            num: -&self.num,
            den: self.den.clone(),
        }
    }
}

impl AddAssign<&Rational> for Rational {
    fn add_assign(&mut self, rhs: &Rational) {
        *self = &*self + rhs;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(n: i64, d: i64) -> Rational {
        Rational::new(n.into(), d.into()).expect("nonzero denominator")
    }

    #[test]
    fn normalizes_sign_and_common_factors() {
        assert_eq!(q(2, -4), q(-1, 2));
        assert_eq!(q(0, 7), Rational::zero());
        assert!(Rational::new(1.into(), 0.into()).is_none());
        assert_eq!(q(6, 3).to_string(), "2");
        assert_eq!(q(-6, 4).to_string(), "-3/2");
    }

    #[test]
    fn arithmetic_is_exact() {
        assert_eq!(&q(1, 3) + &q(1, 6), q(1, 2));
        assert_eq!(&q(1, 3) - &q(1, 3), Rational::zero());
        assert_eq!(&q(2, 3) * &q(9, 4), q(3, 2));
        assert_eq!(q(-7, 2).recip(), Some(q(-2, 7)));
        assert!(Rational::zero().recip().is_none());
        assert!(q(1, 3) < q(1, 2));
        assert!(q(-1, 2) < q(-1, 3));
    }

    #[test]
    fn floor_and_ceiling_round_towards_the_right_side() {
        assert_eq!(q(-1, 2).floor(), BigInt::from(-1));
        assert_eq!(q(-1, 2).ceil(), BigInt::from(0));
        assert_eq!(q(7, 2).floor(), BigInt::from(3));
        assert_eq!(q(7, 2).ceil(), BigInt::from(4));
        assert_eq!(q(4, 2).floor(), BigInt::from(2));
        assert_eq!(q(4, 2).ceil(), BigInt::from(2));
    }

    #[test]
    fn parses_its_own_rendering() {
        for value in [q(0, 1), q(-5, 3), q(17, 1)] {
            assert_eq!(Rational::parse(&value.to_string()), Some(value));
        }
        assert!(Rational::parse("1/0").is_none());
        assert!(Rational::parse("x").is_none());
    }
}
