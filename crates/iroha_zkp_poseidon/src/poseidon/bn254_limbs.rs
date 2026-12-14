//! Four-limb Montgomery arithmetic for the BN254 scalar field on the width-three path.
//!
//! A value is the fully reduced Montgomery residue `aR mod q` with `R = 2^256`.
//! Conversion to and from the field crate goes only through canonical
//! integers, so this module does not depend on that crate's memory layout.
//! Multiplication is the CIOS method without the extra carry word, which is
//! valid because the modulus's top limb is below `(2^64 - 1) / 2 - 1`
//! (Koç et al. 1996; the bound is from the gnark-crypto field generator).
//! Linear layers add at most four unreduced 512-bit products and reduce
//! once: `4q^2 < qR`, so a single Montgomery reduction leaves a value below
//! `2q` and one conditional subtraction makes it canonical. All operations
//! use only integer arithmetic, so every platform computes identical limbs.

use halo2curves::{bn256::Fr, ff::PrimeField};

/// Little-endian limbs of the BN254 scalar-field modulus `q`.
const MODULUS: [u64; 4] = [
    0x43e1_f593_f000_0001,
    0x2833_e848_79b9_7091,
    0xb850_45b6_8181_585d,
    0x3064_4e72_e131_a029,
];
/// `-q^-1 mod 2^64`.
const INV: u64 = 0xc2e1_f593_efff_ffff;
/// `R^2 mod q`, which maps a canonical integer to its Montgomery residue.
const R2: Fe = Fe([
    0x1bb8_e645_ae21_6da7,
    0x53fe_3ab1_e35c_59e3,
    0x8c49_833d_53bb_8085,
    0x0216_d0b1_7f4e_44a5,
]);

/// A fully reduced BN254 scalar in Montgomery form.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Fe([u64; 4]);

#[inline(always)]
fn mac(acc: u64, a: u64, b: u64, carry: u64) -> (u64, u64) {
    let wide = u128::from(acc) + u128::from(a) * u128::from(b) + u128::from(carry);
    (wide as u64, (wide >> 64) as u64)
}

#[inline(always)]
fn adc(a: u64, b: u64, carry: u64) -> (u64, u64) {
    let wide = u128::from(a) + u128::from(b) + u128::from(carry);
    (wide as u64, (wide >> 64) as u64)
}

/// Subtract `q` once when `value >= q`. Callers guarantee `value < 2q`.
#[inline(always)]
fn reduce_once(value: [u64; 4]) -> [u64; 4] {
    let (d0, b0) = value[0].overflowing_sub(MODULUS[0]);
    let (d1, b1) = value[1].overflowing_sub(MODULUS[1]);
    let (d1, b1x) = d1.overflowing_sub(u64::from(b0));
    let (d2, b2) = value[2].overflowing_sub(MODULUS[2]);
    let (d2, b2x) = d2.overflowing_sub(u64::from(b1 | b1x));
    let (d3, b3) = value[3].overflowing_sub(MODULUS[3]);
    let (d3, b3x) = d3.overflowing_sub(u64::from(b2 | b2x));
    if b3 | b3x { value } else { [d0, d1, d2, d3] }
}

/// Unreduced 512-bit product of two residues.
#[inline(always)]
fn mul_wide(a: Fe, b: Fe) -> [u64; 8] {
    let (a, b) = (a.0, b.0);
    let mut product = [0_u64; 8];
    for (i, &a_limb) in a.iter().enumerate() {
        let mut carry = 0;
        for (j, &b_limb) in b.iter().enumerate() {
            (product[i + j], carry) = mac(product[i + j], a_limb, b_limb, carry);
        }
        product[i + 4] = carry;
    }
    product
}

#[inline(always)]
fn add_wide(a: [u64; 8], b: [u64; 8]) -> [u64; 8] {
    let mut sum = [0_u64; 8];
    let mut carry = 0;
    for ((limb, a_limb), b_limb) in sum.iter_mut().zip(a).zip(b) {
        (*limb, carry) = adc(a_limb, b_limb, carry);
    }
    debug_assert_eq!(carry, 0, "sums of at most four products fit 512 bits");
    sum
}

/// Montgomery reduction of `t < qR` to the canonical residue `t / R mod q`.
#[inline(always)]
fn reduce_wide(mut t: [u64; 8]) -> Fe {
    let mut high_carry = 0;
    for i in 0..4 {
        let m = t[i].wrapping_mul(INV);
        let mut carry = 0;
        for (j, &modulus_limb) in MODULUS.iter().enumerate() {
            (t[i + j], carry) = mac(t[i + j], m, modulus_limb, carry);
        }
        (t[i + 4], high_carry) = adc(t[i + 4], carry, high_carry);
    }
    debug_assert_eq!(high_carry, 0, "inputs below qR reduce below 2q");
    Fe(reduce_once([t[4], t[5], t[6], t[7]]))
}

impl Fe {
    pub(super) const ZERO: Self = Self([0; 4]);

    /// Montgomery residue of a canonical integer below `q`.
    #[inline(always)]
    pub(super) fn from_canonical(limbs: [u64; 4]) -> Self {
        debug_assert!(
            limbs.iter().rev().cmp(MODULUS.iter().rev()).is_lt(),
            "canonical limbs are below the modulus"
        );
        Self(limbs).mul(R2)
    }

    /// Residue of a 64-bit integer, equal to the field element `Fr::from(value)`.
    #[inline(always)]
    pub(super) fn from_u64(value: u64) -> Self {
        Self::from_canonical([value, 0, 0, 0])
    }

    /// Residue of a field-crate element, through its canonical encoding.
    pub(super) fn from_fr(value: Fr) -> Self {
        let repr = value.to_repr();
        let bytes = repr.as_ref();
        Self::from_canonical(std::array::from_fn(|limb| {
            u64::from_le_bytes(
                bytes[limb * 8..limb * 8 + 8]
                    .try_into()
                    .expect("eight-byte limb"),
            )
        }))
    }

    /// The one canonical integer below `q` that this residue represents.
    #[inline(always)]
    fn canonical(self) -> [u64; 4] {
        self.mul(Self([1, 0, 0, 0])).0
    }

    /// Canonical little-endian field bytes, identical to `Fr::to_repr`.
    #[inline(always)]
    pub(super) fn to_bytes(self) -> [u8; 32] {
        let limbs = self.canonical();
        let mut bytes = [0_u8; 32];
        for (chunk, limb) in bytes.chunks_exact_mut(8).zip(limbs) {
            chunk.copy_from_slice(&limb.to_le_bytes());
        }
        bytes
    }

    /// Low 64 bits of the canonical integer.
    #[inline(always)]
    pub(super) fn low_u64(self) -> u64 {
        self.canonical()[0]
    }

    /// The same element in the field crate's representation.
    pub(super) fn to_fr(self) -> Fr {
        Fr::from_raw(self.canonical())
    }

    #[inline(always)]
    pub(super) fn add(self, other: Self) -> Self {
        let (d0, carry) = adc(self.0[0], other.0[0], 0);
        let (d1, carry) = adc(self.0[1], other.0[1], carry);
        let (d2, carry) = adc(self.0[2], other.0[2], carry);
        let (d3, carry) = adc(self.0[3], other.0[3], carry);
        debug_assert_eq!(carry, 0, "the sum of two residues is below 2q < 2^256");
        Self(reduce_once([d0, d1, d2, d3]))
    }

    /// Montgomery product `ab / R mod q` (CIOS without the extra carry word).
    #[inline(always)]
    pub(super) fn mul(self, other: Self) -> Self {
        let (a, b) = (self.0, other.0);
        let mut t = [0_u64; 4];
        for &word in &b {
            let (t0, mut product_carry) = mac(t[0], a[0], word, 0);
            let m = t0.wrapping_mul(INV);
            let (_, mut reduce_carry) = mac(t0, m, MODULUS[0], 0);
            for j in 1..4 {
                let (tj, next_product) = mac(t[j], a[j], word, product_carry);
                product_carry = next_product;
                let (shifted, next_reduce) = mac(tj, m, MODULUS[j], reduce_carry);
                reduce_carry = next_reduce;
                t[j - 1] = shifted;
            }
            t[3] = reduce_carry.wrapping_add(product_carry);
        }
        Self(reduce_once(t))
    }

    /// The Poseidon S-box `x^5`.
    #[inline(always)]
    pub(super) fn pow5(self) -> Self {
        let square = self.mul(self);
        square.mul(square).mul(self)
    }

    /// `row · column` with one reduction for the whole sum.
    #[inline(always)]
    pub(super) fn dot<const N: usize>(row: [Self; N], column: [Self; N]) -> Self {
        const {
            assert!(N >= 2 && N <= 4);
            assert!(MODULUS[3] < 1 << 62); // 4q < R
        }
        let mut sum = mul_wide(row[0], column[0]);
        for i in 1..N {
            sum = add_wide(sum, mul_wide(row[i], column[i]));
        }
        reduce_wide(sum)
    }
}

impl std::ops::AddAssign for Fe {
    #[inline(always)]
    fn add_assign(&mut self, other: Self) {
        *self = self.add(other);
    }
}

/// The residue of one, used by the sponge padding.
pub(super) fn one() -> Fe {
    Fe::from_canonical([1, 0, 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo2curves::ff::Field;

    fn xorshift(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn random_fr(seed: &mut u64) -> Fr {
        Fr::from_raw(std::array::from_fn(|_| xorshift(seed)))
    }

    fn edge_values() -> Vec<Fr> {
        vec![
            Fr::ZERO,
            Fr::ONE,
            -Fr::ONE,
            Fr::from(2),
            -Fr::from(2),
            Fr::from(u64::MAX),
            Fr::from_raw([0, 0, 0, 1 << 61]),
            Fr::from_raw([u64::MAX, u64::MAX, u64::MAX, 0x3064_4e72_e131_a028]),
        ]
    }

    #[test]
    fn modulus_inverse_and_montgomery_constants_match_the_field_crate() {
        assert_eq!(
            MODULUS[0].wrapping_mul(INV),
            u64::MAX,
            "q * INV = -1 mod 2^64"
        );
        let modulus_hex = MODULUS
            .iter()
            .rev()
            .map(|limb| format!("{limb:016x}"))
            .collect::<String>();
        assert_eq!(format!("0x{modulus_hex}"), Fr::MODULUS);
        assert!(MODULUS[3] < (u64::MAX >> 1) - 1, "no-carry CIOS bound");
        // R2 is the integer 2^512 mod q, computed here independently in the field crate.
        assert_eq!(Fr::from_raw(R2.0), Fr::from(2).pow_vartime([512]));
        assert_eq!(one().to_fr(), Fr::ONE);
        assert_eq!(Fe::ZERO.to_fr(), Fr::ZERO);
    }

    #[test]
    fn conversions_round_trip_through_canonical_bytes() {
        let mut seed = 0x5851_f42d_4c95_7f2d;
        let mut values = edge_values();
        values.extend((0..2000).map(|_| random_fr(&mut seed)));
        for value in values {
            let residue = Fe::from_fr(value);
            assert_eq!(residue.to_fr(), value);
            let repr: [u8; 32] = value.to_repr().into();
            assert_eq!(residue.to_bytes(), repr);
            assert_eq!(
                residue.low_u64(),
                u64::from_le_bytes(repr[..8].try_into().unwrap())
            );
        }
        for value in [0, 1, 2, 0xffff_ffff, u64::MAX, MODULUS[0], MODULUS[3]] {
            assert_eq!(Fe::from_u64(value).to_fr(), Fr::from(value));
        }
    }

    #[test]
    fn arithmetic_matches_the_field_crate_on_random_and_boundary_values() {
        let mut seed = 0x2545_f491_4f6c_dd1d;
        let mut values = edge_values();
        values.extend((0..400).map(|_| random_fr(&mut seed)));
        for (index, &a) in values.iter().enumerate() {
            let b = values[(index * 7 + 3) % values.len()];
            let c = values[(index * 13 + 5) % values.len()];
            let (fa, fb, fc) = (Fe::from_fr(a), Fe::from_fr(b), Fe::from_fr(c));
            assert_eq!(fa.add(fb).to_fr(), a + b);
            assert_eq!(fa.mul(fb).to_fr(), a * b);
            assert_eq!(fa.pow5().to_fr(), a.square().square() * a);
            assert_eq!(Fe::dot([fa, fb], [fb, fc]).to_fr(), a * b + b * c);
            assert_eq!(
                Fe::dot([fa, fb, fc], [fc, fa, fb]).to_fr(),
                a * c + b * a + c * b
            );
            assert_eq!(
                Fe::dot([fa, fb, fc, fa], [fc, fa, fb, fa]).to_fr(),
                a * c + b * a + c * b + a.square()
            );
            let mut sum = fa;
            sum += fc;
            assert_eq!(sum.to_fr(), a + c);
        }
    }

    #[test]
    fn dot_accumulates_maximum_montgomery_residues_without_overflow() {
        // q-1 in the raw limbs represents -1/R in the field.
        let mut top = MODULUS;
        top[0] -= 1;
        let top = Fe(top);
        let square = Fr::from(2).pow_vartime([512]).invert().unwrap();
        assert_eq!(Fe::dot([top; 2], [top; 2]).to_fr(), Fr::from(2) * square);
        assert_eq!(Fe::dot([top; 3], [top; 3]).to_fr(), Fr::from(3) * square);
        assert_eq!(Fe::dot([top; 4], [top; 4]).to_fr(), Fr::from(4) * square);
    }
}
