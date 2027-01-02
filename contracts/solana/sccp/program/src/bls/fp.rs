//! `Fp` and `Fp2` of BLS12-381 in Montgomery form with `R = 2^392`.
//!
//! Solana has syscalls for the curve groups and the pairing but none for the map to the curve,
//! so the map's field arithmetic runs in the program. The VM multiplies 64-bit registers and
//! drops the high half, so a limb has 28 bits: a product fits one register, and so does the sum
//! of the 14 `N` partial products of `N` field products and the 14 of the reduction, for
//! `N <= 17`. A sum of products therefore needs one reduction (`Wide`).
//!
//! Every function takes and returns values below `P` with limbs below `2^28`.
use super::constants::{ONE, P, P_INV_NEG, R2, R2_HIGH};

const LIMBS: usize = 14;
const BITS: u32 = 28;
const MASK: u64 = (1 << BITS) - 1;

/// A base field element in Montgomery form, limbs least significant first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fp(pub [u64; LIMBS]);

/// `c0 + c1 * I` with `I^2 = -1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fp2 {
    pub c0: Fp,
    pub c1: Fp,
}

/// An unreduced sum of at most `Wide::MAX_TERMS` products of field elements.
pub struct Wide([u64; 2 * LIMBS]);

// The loops are written out because the VM charges one unit per instruction and the compiler
// leaves them as loops, which costs about half as much again.

/// Column `k` of the schoolbook product: every `a[i] * b[k - i]`.
macro_rules! column {
    ($t:ident, $a:ident, $b:ident, $k:literal: $($i:literal)*) => {{
        let mut acc = $t[$k];
        $(acc = acc.wrapping_add($a[$i].wrapping_mul($b[$k - $i]));)*
        $t[$k] = acc;
    }};
}

/// Column `k < 14` of the reduction: choose `m[k]` so that the low 28 bits cancel.
macro_rules! reduce_low {
    ($t:ident, $m:ident, $carry:ident, $k:literal: $($i:literal)*) => {{
        #[allow(unused_mut)]
        let mut acc = $t[$k].wrapping_add($carry);
        $(acc = acc.wrapping_add($m[$i].wrapping_mul(P[$k - $i]));)*
        let digit = acc.wrapping_mul(P_INV_NEG) & MASK;
        $m[$k] = digit;
        acc.wrapping_add(digit.wrapping_mul(P[0])) >> BITS
    }};
}

/// Column `k >= 14` of the reduction: limb `k - 14` of the quotient.
macro_rules! reduce_high {
    ($t:ident, $m:ident, $out:ident, $carry:ident, $k:literal: $($i:literal)*) => {{
        let mut acc = $t[$k].wrapping_add($carry);
        $(acc = acc.wrapping_add($m[$i].wrapping_mul(P[$k - $i]));)*
        $out[$k - 14] = acc & MASK;
        acc >> BITS
    }};
}

impl Wide {
    /// `(17 * 14 + 14) * (2^28 - 1)^2 + 2^36 < 2^64`.
    pub const MAX_TERMS: usize = 17;

    #[inline(always)]
    pub fn new() -> Wide {
        Wide([0; 2 * LIMBS])
    }

    /// Add `a * b`.
    #[inline(never)]
    pub fn add_product(&mut self, a: &Fp, b: &Fp) {
        let (t, a, b) = (&mut self.0, &a.0, &b.0);
        column!(t, a, b, 0: 0);
        column!(t, a, b, 1: 0 1);
        column!(t, a, b, 2: 0 1 2);
        column!(t, a, b, 3: 0 1 2 3);
        column!(t, a, b, 4: 0 1 2 3 4);
        column!(t, a, b, 5: 0 1 2 3 4 5);
        column!(t, a, b, 6: 0 1 2 3 4 5 6);
        column!(t, a, b, 7: 0 1 2 3 4 5 6 7);
        column!(t, a, b, 8: 0 1 2 3 4 5 6 7 8);
        column!(t, a, b, 9: 0 1 2 3 4 5 6 7 8 9);
        column!(t, a, b, 10: 0 1 2 3 4 5 6 7 8 9 10);
        column!(t, a, b, 11: 0 1 2 3 4 5 6 7 8 9 10 11);
        column!(t, a, b, 12: 0 1 2 3 4 5 6 7 8 9 10 11 12);
        column!(t, a, b, 13: 0 1 2 3 4 5 6 7 8 9 10 11 12 13);
        column!(t, a, b, 14: 1 2 3 4 5 6 7 8 9 10 11 12 13);
        column!(t, a, b, 15: 2 3 4 5 6 7 8 9 10 11 12 13);
        column!(t, a, b, 16: 3 4 5 6 7 8 9 10 11 12 13);
        column!(t, a, b, 17: 4 5 6 7 8 9 10 11 12 13);
        column!(t, a, b, 18: 5 6 7 8 9 10 11 12 13);
        column!(t, a, b, 19: 6 7 8 9 10 11 12 13);
        column!(t, a, b, 20: 7 8 9 10 11 12 13);
        column!(t, a, b, 21: 8 9 10 11 12 13);
        column!(t, a, b, 22: 9 10 11 12 13);
        column!(t, a, b, 23: 10 11 12 13);
        column!(t, a, b, 24: 11 12 13);
        column!(t, a, b, 25: 12 13);
        column!(t, a, b, 26: 13);
    }

    /// Divide by `R` modulo `P`. The quotient is below `P (1 + 17 P / R) < 2 P`.
    #[inline(never)]
    pub fn reduce(&self) -> Fp {
        let t = &self.0;
        let mut m = [0u64; LIMBS];
        let mut out = [0u64; LIMBS];
        let mut carry = 0u64;
        carry = reduce_low!(t, m, carry, 0: );
        carry = reduce_low!(t, m, carry, 1: 0);
        carry = reduce_low!(t, m, carry, 2: 0 1);
        carry = reduce_low!(t, m, carry, 3: 0 1 2);
        carry = reduce_low!(t, m, carry, 4: 0 1 2 3);
        carry = reduce_low!(t, m, carry, 5: 0 1 2 3 4);
        carry = reduce_low!(t, m, carry, 6: 0 1 2 3 4 5);
        carry = reduce_low!(t, m, carry, 7: 0 1 2 3 4 5 6);
        carry = reduce_low!(t, m, carry, 8: 0 1 2 3 4 5 6 7);
        carry = reduce_low!(t, m, carry, 9: 0 1 2 3 4 5 6 7 8);
        carry = reduce_low!(t, m, carry, 10: 0 1 2 3 4 5 6 7 8 9);
        carry = reduce_low!(t, m, carry, 11: 0 1 2 3 4 5 6 7 8 9 10);
        carry = reduce_low!(t, m, carry, 12: 0 1 2 3 4 5 6 7 8 9 10 11);
        carry = reduce_low!(t, m, carry, 13: 0 1 2 3 4 5 6 7 8 9 10 11 12);
        carry = reduce_high!(t, m, out, carry, 14: 1 2 3 4 5 6 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 15: 2 3 4 5 6 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 16: 3 4 5 6 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 17: 4 5 6 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 18: 5 6 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 19: 6 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 20: 7 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 21: 8 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 22: 9 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 23: 10 11 12 13);
        carry = reduce_high!(t, m, out, carry, 24: 11 12 13);
        carry = reduce_high!(t, m, out, carry, 25: 12 13);
        carry = reduce_high!(t, m, out, carry, 26: 13);
        out[LIMBS - 1] = t[2 * LIMBS - 1].wrapping_add(carry);
        subtract_once(&out)
    }
}

impl Default for Wide {
    fn default() -> Self {
        Wide::new()
    }
}

/// `v - P` when that is not negative, else `v`.
#[inline(always)]
fn subtract_once(v: &[u64; LIMBS]) -> Fp {
    let mut out = [0u64; LIMBS];
    let mut borrow = 0u64;
    for i in 0..LIMBS {
        let d = v[i].wrapping_sub(P[i]).wrapping_sub(borrow);
        out[i] = d & MASK;
        borrow = d >> 63;
    }
    Fp(if borrow == 1 { *v } else { out })
}

/// Read a little-endian integer of at most 48 bytes into limbs.
fn limbs_le(bytes: &[u8]) -> [u64; LIMBS] {
    let mut out = [0u64; LIMBS];
    let (mut acc, mut bits, mut at) = (0u64, 0u32, 0usize);
    for byte in bytes {
        acc |= u64::from(*byte) << bits;
        bits += 8;
        if bits >= BITS {
            out[at] = acc & MASK;
            acc >>= BITS;
            bits -= BITS;
            at += 1;
        }
    }
    if at < LIMBS {
        out[at] = acc;
    }
    out
}

impl Fp {
    pub const ZERO: Fp = Fp([0; LIMBS]);

    /// Read 48 canonical little-endian bytes.
    #[inline(never)]
    pub fn from_le(bytes: &[u8]) -> Option<Fp> {
        if bytes.len() != 48 {
            return None;
        }
        let raw = limbs_le(bytes);
        let mut borrow = 0u64;
        for i in 0..LIMBS {
            borrow = raw[i].wrapping_sub(P[i]).wrapping_sub(borrow) >> 63;
        }
        (borrow == 1).then(|| Fp(raw).mul(&R2))
    }

    /// Write 48 canonical little-endian bytes.
    #[inline(never)]
    pub fn write_le(&self, out: &mut [u8]) {
        let limbs = self.canonical();
        let (mut acc, mut bits, mut at) = (0u64, 0u32, 0usize);
        for byte in out[..48].iter_mut() {
            if bits < 8 && at < LIMBS {
                acc |= limbs[at] << bits;
                bits += BITS;
                at += 1;
            }
            *byte = acc as u8;
            acc >>= 8;
            bits = bits.saturating_sub(8);
        }
    }

    /// `OS2IP(bytes) mod P` for 64 big-endian bytes (RFC 9380 `hash_to_field`).
    #[inline(never)]
    pub fn from_be_wide(bytes: &[u8; 64]) -> Fp {
        let mut le = *bytes;
        le.reverse();
        // Both halves are below 2^256 and therefore below P.
        let mut sum = Wide::new();
        sum.add_product(&Fp(limbs_le(&le[..32])), &R2);
        sum.add_product(&Fp(limbs_le(&le[32..])), &R2_HIGH);
        sum.reduce()
    }

    /// The canonical integer in 28-bit limbs.
    pub fn canonical(&self) -> [u64; LIMBS] {
        let mut wide = Wide::new();
        wide.0[..LIMBS].copy_from_slice(&self.0);
        wide.reduce().0
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; LIMBS]
    }

    #[inline(never)]
    pub fn add(&self, o: &Fp) -> Fp {
        let mut sum = [0u64; LIMBS];
        let mut carry = 0u64;
        for i in 0..LIMBS {
            let v = self.0[i].wrapping_add(o.0[i]).wrapping_add(carry);
            sum[i] = v & MASK;
            carry = v >> BITS;
        }
        subtract_once(&sum)
    }

    #[inline(never)]
    pub fn sub(&self, o: &Fp) -> Fp {
        let mut out = [0u64; LIMBS];
        let mut borrow = 0u64;
        for i in 0..LIMBS {
            let d = self.0[i].wrapping_sub(o.0[i]).wrapping_sub(borrow);
            out[i] = d & MASK;
            borrow = d >> 63;
        }
        if borrow == 1 {
            let mut carry = 0u64;
            for i in 0..LIMBS {
                let v = out[i].wrapping_add(P[i]).wrapping_add(carry);
                out[i] = v & MASK;
                carry = v >> BITS;
            }
        }
        Fp(out)
    }

    pub fn neg(&self) -> Fp {
        Fp::ZERO.sub(self)
    }

    pub fn mul(&self, o: &Fp) -> Fp {
        let mut wide = Wide::new();
        wide.add_product(self, o);
        wide.reduce()
    }
}

impl Fp2 {
    pub const ZERO: Fp2 = Fp2 {
        c0: Fp::ZERO,
        c1: Fp::ZERO,
    };
    pub const ONE: Fp2 = Fp2 {
        c0: ONE,
        c1: Fp::ZERO,
    };

    /// Read `c0 ‖ c1`, each 48 canonical little-endian bytes.
    pub fn from_le(bytes: &[u8]) -> Option<Fp2> {
        if bytes.len() != 96 {
            return None;
        }
        Some(Fp2 {
            c0: Fp::from_le(&bytes[..48])?,
            c1: Fp::from_le(&bytes[48..])?,
        })
    }

    pub fn write_le(&self, out: &mut [u8]) {
        self.c0.write_le(&mut out[..48]);
        self.c1.write_le(&mut out[48..96]);
    }

    pub fn is_zero(&self) -> bool {
        self.c0.is_zero() && self.c1.is_zero()
    }

    pub fn add(&self, o: &Fp2) -> Fp2 {
        Fp2 {
            c0: self.c0.add(&o.c0),
            c1: self.c1.add(&o.c1),
        }
    }

    pub fn sub(&self, o: &Fp2) -> Fp2 {
        Fp2 {
            c0: self.c0.sub(&o.c0),
            c1: self.c1.sub(&o.c1),
        }
    }

    pub fn neg(&self) -> Fp2 {
        Fp2 {
            c0: self.c0.neg(),
            c1: self.c1.neg(),
        }
    }

    pub fn conj(&self) -> Fp2 {
        Fp2 {
            c0: self.c0,
            c1: self.c1.neg(),
        }
    }

    pub fn mul(&self, o: &Fp2) -> Fp2 {
        Fp2::sum_of_products(&[(self, o)])
    }

    /// `sum a_i * b_i` with one reduction per coordinate, for at most eight terms.
    #[inline(never)]
    pub fn sum_of_products<const N: usize>(terms: &[(&Fp2, &Fp2); N]) -> Fp2 {
        const { assert!(2 * N <= Wide::MAX_TERMS) };
        let (mut real, mut imaginary) = (Wide::new(), Wide::new());
        for (a, b) in terms {
            real.add_product(&a.c0, &b.c0);
            real.add_product(&a.c1, &b.c1.neg());
            imaginary.add_product(&a.c0, &b.c1);
            imaginary.add_product(&a.c1, &b.c0);
        }
        Fp2 {
            c0: real.reduce(),
            c1: imaginary.reduce(),
        }
    }

    #[inline(never)]
    pub fn sqr(&self) -> Fp2 {
        Fp2 {
            c0: self.c0.add(&self.c1).mul(&self.c0.sub(&self.c1)),
            c1: self.c0.mul(&self.c1.add(&self.c1)),
        }
    }

    pub fn mul_fp(&self, k: &Fp) -> Fp2 {
        Fp2 {
            c0: self.c0.mul(k),
            c1: self.c1.mul(k),
        }
    }

    /// `sgn0` of RFC 9380 §4.1 for `m = 2`.
    pub fn sgn0(&self) -> bool {
        let c0 = self.c0.canonical();
        if c0 == [0; LIMBS] {
            self.c1.canonical()[0] & 1 == 1
        } else {
            c0[0] & 1 == 1
        }
    }
}
