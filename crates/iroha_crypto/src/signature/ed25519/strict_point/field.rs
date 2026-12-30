//! Arithmetic modulo 2^255 - 19 for the public-input subgroup predicate.

use core::ops::{Add, Mul, Neg, Sub};
use fiat::{fiat_25519_loose_field_element as Loose, fiat_25519_tight_field_element as Tight};
#[cfg(not(target_pointer_width = "64"))]
use fiat_crypto::curve25519_32 as fiat;
#[cfg(target_pointer_width = "64")]
use fiat_crypto::curve25519_64 as fiat;

#[cfg(target_pointer_width = "64")]
const LIMBS: usize = 5;
#[cfg(not(target_pointer_width = "64"))]
const LIMBS: usize = 10;

/// Every result has Fiat's tight limb bounds. Equality uses canonical field bytes.
#[derive(Clone, Copy)]
pub(super) struct Fp(Tight);

impl Fp {
    pub(super) const ZERO: Self = Self(Tight([0; LIMBS]));
    pub(super) const ONE: Self = Self::from_bytes(hex_literal::hex!(
        "0100000000000000000000000000000000000000000000000000000000000000"
    ));

    /// Read a little-endian field element, discarding the Edwards sign bit.
    pub(super) const fn from_bytes(mut bytes: [u8; 32]) -> Self {
        bytes[31] &= 0x7f;
        let mut out = Self::ZERO;
        fiat::fiat_25519_from_bytes(&mut out.0, &bytes);
        out
    }

    fn to_bytes(self) -> [u8; 32] {
        let mut bytes = [0; 32];
        fiat::fiat_25519_to_bytes(&mut bytes, &self.0);
        bytes
    }

    fn loose(self) -> Loose {
        let mut out = Loose([0; LIMBS]);
        fiat::fiat_25519_relax(&mut out, &self.0);
        out
    }

    fn carry(value: Loose) -> Self {
        let mut out = Self::ZERO;
        fiat::fiat_25519_carry(&mut out.0, &value);
        out
    }

    pub(super) fn square(self) -> Self {
        self.square_n(1)
    }

    // Share the squaring kernel between individual squares and long runs.
    #[inline(never)]
    fn square_n(mut self, n: usize) -> Self {
        for _ in 0..n {
            let mut out = Self::ZERO;
            fiat::fiat_25519_carry_square(&mut out.0, &self.loose());
            self = out;
        }
        self
    }

    /// z^((p - 5)/8) = z^(2^252 - 3). Each t_k has exponent 2^k - 1.
    pub(super) fn pow_p58(self) -> Self {
        let z2 = self.square();
        let z9 = z2.square_n(2) * self;
        let t5 = (z9 * z2).square() * z9;
        let t10 = t5.square_n(5) * t5;
        let t20 = t10.square_n(10) * t10;
        let t40 = t20.square_n(20) * t20;
        let t50 = t40.square_n(10) * t10;
        let t100 = t50.square_n(50) * t50;
        let t200 = t100.square_n(100) * t100;
        let t250 = t200.square_n(50) * t50;
        t250.square_n(2) * self
    }
}

impl PartialEq for Fp {
    fn eq(&self, rhs: &Self) -> bool {
        self.to_bytes() == rhs.to_bytes()
    }
}

impl Add for Fp {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        let mut out = Loose([0; LIMBS]);
        fiat::fiat_25519_add(&mut out, &self.0, &rhs.0);
        Self::carry(out)
    }
}

impl Sub for Fp {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        let mut out = Loose([0; LIMBS]);
        fiat::fiat_25519_sub(&mut out, &self.0, &rhs.0);
        Self::carry(out)
    }
}

impl Neg for Fp {
    type Output = Self;
    fn neg(self) -> Self {
        let mut out = Loose([0; LIMBS]);
        fiat::fiat_25519_opp(&mut out, &self.0);
        Self::carry(out)
    }
}

impl Mul for Fp {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        let mut out = Self::ZERO;
        fiat::fiat_25519_carry_mul(&mut out.0, &self.loose(), &rhs.loose());
        out
    }
}
