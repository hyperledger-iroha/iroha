//! What a relayer computes off chain: the square roots and the inverse of `h2c`.
use super::{
    constants::P,
    fp::{Fp, Fp2},
    h2c::{HINT_LEN, candidates, denominator, hash_to_field, map},
};

/// `base^((P - k) >> shift)`, for the fixed exponents of `P = 3 mod 4`.
fn pow(base: &Fp2, k: u64, shift: usize) -> Fp2 {
    // The low limb of P is above every k used here, so nothing borrows.
    let bit = |i: usize| {
        let limb = if i < 28 { P[0] - k } else { P[i / 28] };
        (limb >> (i % 28)) & 1 == 1
    };
    let mut acc = Fp2::ONE;
    for i in (shift..28 * P.len()).rev() {
        acc = acc.sqr();
        if bit(i) {
            acc = acc.mul(base);
        }
    }
    acc
}

pub fn invert(a: &Fp2) -> Option<Fp2> {
    if a.is_zero() {
        return None;
    }
    let norm = a.c0.mul(&a.c0).add(&a.c1.mul(&a.c1));
    let inverse = pow(
        &Fp2 {
            c0: norm,
            c1: Fp::ZERO,
        },
        2,
        0,
    );
    Some(a.conj().mul(&inverse))
}

/// A square root in `Fp2`, if there is one.
pub fn sqrt(a: &Fp2) -> Option<Fp2> {
    if a.is_zero() {
        return Some(*a);
    }
    let a1 = pow(a, 3, 2);
    let x0 = a1.mul(a);
    let alpha = a1.mul(&x0);
    let root = if alpha == Fp2::ONE.neg() {
        Fp2 {
            c0: x0.c1.neg(),
            c1: x0.c0,
        }
    } else {
        pow(&alpha.add(&Fp2::ONE), 1, 1).mul(&x0)
    };
    (root.sqr() == *a).then_some(root)
}

/// The hint for one signed message.
pub fn hint(message: &[u8; 32]) -> Option<[u8; HINT_LEN]> {
    let us = hash_to_field(message);
    let root = |u: &Fp2| {
        let c = candidates(u)?;
        let d3_inv = invert(&c.d3)?;
        sqrt(&c.g1.mul(&d3_inv)).or_else(|| sqrt(&c.g2.mul(&d3_inv)))
    };
    let (r0, r1) = (root(&us[0])?, root(&us[1])?);
    let inverse = invert(&denominator(&*map(&us[0], &r0)?, &*map(&us[1], &r1)?))?;
    let mut out = [0u8; HINT_LEN];
    r0.write_le(&mut out[..96]);
    r1.write_le(&mut out[96..192]);
    inverse.write_le(&mut out[192..]);
    Some(out)
}
