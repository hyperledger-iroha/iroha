//! Inverse negacyclic transform for the 128 scalar slots of the F257 profile.
//! The caller checks the 64 input scalars and binds every fresh wire.

use iroha_fhe::{modular::mod_pow_u64, ntt::bit_reverse_permute};
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

const SLOTS: usize = 128;
const WIDTH: usize = 9;
const MODULUS: u64 = 257;
const INVERSE_ROOT: u64 = 86; // 3 * 86 = 1 mod 257.
const INVERSE_SLOTS: u64 = 255; // 128 * 255 = 1 mod 257.

/// Six stages of 64 butterflies each bind one scale (one bit product
/// and nine outputs) and two reductions (three carries, two prefix bits
/// and nine outputs). The final scaling and twist use another 128 scales.
pub(in crate::ram_lfe_proof) const BINDINGS: usize = 6 * 64 * (10 + 2 * 14) + SLOTS * 10;

/// Scratch shared across all public multipliers and butterflies.
struct Scratch<V: Zeroize> {
    selectors: Zeroizing<Vec<V>>,
    table: Zeroizing<Vec<V>>,
    raw: Zeroizing<Vec<V>>,
    prefix: Zeroizing<Vec<V>>,
}

impl<V: Copy + Zeroize> Scratch<V> {
    fn new(zero: V) -> Self {
        Self {
            selectors: Zeroizing::new(vec![zero; 64]),
            table: Zeroizing::new(vec![zero; 4 * WIDTH]),
            raw: Zeroizing::new(vec![zero; WIDTH]),
            prefix: Zeroizing::new(vec![zero; WIDTH]),
        }
    }

    // Select the low six bits of the input without a private table index.
    // Binding their first bit product makes all four two-bit indicators
    // affine. The other four bits raise the degree to five. Two more
    // selectors choose one of four public rows at degree at most seven.
    fn scale<C: ConstraintSystem<Value = V>>(
        &mut self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, V) -> V,
        word: &[V],
        factor: u64,
        output: &mut [V],
    ) {
        let selectors = &mut self.selectors;
        selectors[3] = bind(cs, cs.mul(word[0], word[1]));
        selectors[2] = cs.add(word[1], selectors[3]);
        selectors[1] = cs.add(word[0], selectors[3]);
        selectors[0] = cs.add_bit(cs.add(word[0], selectors[2]), true);
        for (i, &bit) in word.iter().enumerate().take(6).skip(2) {
            let split = 1 << i;
            let (low, high) = selectors[..2 * split].split_at_mut(split);
            for (a, b) in low.iter_mut().zip(high) {
                *b = cs.mul(*a, bit);
                *a = cs.add(*a, *b);
            }
        }
        for (hi, row) in self.table.chunks_exact_mut(WIDTH).enumerate() {
            row.fill(cs.zero());
            for (lo, &selected) in selectors.iter().enumerate() {
                // Only public constants control which additions are emitted.
                let mut value = ((hi * 64 + lo) as u64 * factor) % MODULUS;
                while value != 0 {
                    let bit = value.trailing_zeros() as usize;
                    row[bit] = cs.add(row[bit], selected);
                    value &= value - 1;
                }
            }
        }
        for (i, dst) in output.iter_mut().enumerate() {
            let row = &self.table[i..];
            let low = cs.mul_add(word[6], cs.add(row[0], row[WIDTH]), row[0]);
            let high = cs.mul_add(
                word[6],
                cs.add(row[2 * WIDTH], row[3 * WIDTH]),
                row[2 * WIDTH],
            );
            let selected = cs.mul_add(word[7], cs.add(low, high), low);
            // 256 has a zero low byte, whose table product is zero.
            // Since 256 is -1 modulo 257, add the bits of -factor.
            let correction = cs.bit((MODULUS - factor) & (1 << i) != 0);
            *dst = bind(cs, cs.mul_add(word[8], correction, selected));
        }
    }

    // Compute a ± b in F257. Bind every third carry so the nine sum bits
    // have degrees at most 1,2,3 repeated. Prefix degrees restart after
    // each triple, allowing the final adjustment at degree at most seven.
    fn combine<C: ConstraintSystem<Value = V>>(
        &mut self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, V) -> V,
        a: &[V],
        b: &[V],
        subtract: bool,
        output: &mut [V],
    ) {
        let mut carry = cs.bit(subtract);
        for i in 0..WIDTH {
            let rhs = cs.add_bit(b[i], subtract);
            let pair = cs.add(a[i], rhs);
            self.raw[i] = cs.add(pair, carry);
            carry = cs.mul_add(pair, carry, cs.mul(a[i], rhs));
            if i % 3 == 2 {
                carry = bind(cs, carry);
            }
        }
        self.prefix[0] = cs.one();
        for i in 0..8 {
            let bit = cs.add_bit(self.raw[i], !subtract);
            let prefix = cs.mul(self.prefix[i], bit);
            self.prefix[i + 1] = if i == 2 || i == 5 {
                bind(cs, prefix)
            } else {
                prefix
            };
        }
        let mut adjust = if subtract {
            // A borrow represents a negative difference. Adding 257
            // increments the low byte and yields 256 only for -1.
            let borrow = cs.add_bit(carry, true);
            output[8] = bind(
                cs,
                cs.mul_add(borrow, self.prefix[8], cs.mul(carry, self.raw[8])),
            );
            borrow
        } else {
            // The only sum with bit eight after reduction is 256.
            // Sums 257..511 and the carry case 512 decrement the low byte.
            output[8] = bind(cs, cs.mul(self.raw[8], self.prefix[8]));
            cs.add(carry, cs.add(self.raw[8], output[8]))
        };
        for (i, dst) in output[..8].iter_mut().enumerate() {
            *dst = bind(cs, cs.mul_add(adjust, self.prefix[i], self.raw[i]));
        }
        adjust.zeroize();
        carry.zeroize();
    }
}

/// Map 64 range-checked little-endian u16 slots followed by 64 implicit
/// zeros to 128 little-endian u16 coefficients in natural order. Coefficient
/// `k` occupies position `k * SlotEncoding::stride()` of the native plaintext.
pub(in crate::ram_lfe_proof) fn encode<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    slots: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    assert_eq!(slots.len(), SLOTS / 2 * 16);
    // Bit reversal pairs every supplied slot with a zero from the upper half.
    // The length-two butterfly (a, 0) therefore emits (a, a) without gates.
    let mut order: [u64; SLOTS / 2] = std::array::from_fn(|i| i as u64);
    bit_reverse_permute(&mut order);
    let mut words = Zeroizing::new(vec![cs.bit(false); SLOTS * WIDTH]);
    for (pair, index) in words.chunks_exact_mut(2 * WIDTH).zip(order) {
        let start = index as usize * 16;
        let scalar = &slots[start..start + WIDTH];
        pair[..WIDTH].copy_from_slice(scalar);
        pair[WIDTH..].copy_from_slice(scalar);
    }

    let mut scratch = Scratch::new(cs.zero());
    let mut product = Zeroizing::new(vec![cs.zero(); WIDTH]);
    let mut plus = Zeroizing::new(vec![cs.zero(); WIDTH]);
    for length in [4, 8, 16, 32, 64, 128] {
        let step = mod_pow_u64(INVERSE_ROOT, (2 * SLOTS / length) as u64, MODULUS);
        for block in words.chunks_exact_mut(length * WIDTH) {
            let (lo, hi) = block.split_at_mut(length / 2 * WIDTH);
            let mut twiddle = 1;
            for (a, b) in lo.chunks_exact_mut(WIDTH).zip(hi.chunks_exact_mut(WIDTH)) {
                scratch.scale(cs, bind, b, twiddle, &mut product);
                scratch.combine(cs, bind, a, &product, false, &mut plus);
                scratch.combine(cs, bind, a, &product, true, b);
                a.copy_from_slice(&plus);
                twiddle = twiddle * step % MODULUS;
            }
        }
    }

    // Coefficient k is scaled by 128^-1 * 3^-k. All upper seven bits of
    // each output word stay zero.
    let mut coefficients = Zeroizing::new(vec![cs.bit(false); SLOTS * 16]);
    let mut factor = INVERSE_SLOTS;
    for (out, word) in coefficients
        .chunks_exact_mut(16)
        .zip(words.chunks_exact(WIDTH))
    {
        scratch.scale(cs, bind, word, factor, &mut out[..WIDTH]);
        factor = factor * INVERSE_ROOT % MODULUS;
    }
    coefficients
}

#[cfg(test)]
mod tests {
    use iroha_fhe::bgv::{BgvCandidate, BgvProfile, SlotEncoding};

    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    #[test]
    fn all_residues_match_modular_arithmetic() {
        let bits = |n: u64| -> [bool; WIDTH] { std::array::from_fn(|i| n & (1 << i) != 0) };
        let mut cs = Trace::empty(0);
        let mut scratch = Scratch::new(false);
        let mut output = [false; WIDTH];
        for a in 0..MODULUS {
            for b in 0..MODULUS {
                let mut count = 0;
                let mut bind = |_: &mut Trace, bit| {
                    count += 1;
                    bit
                };
                scratch.combine(&mut cs, &mut bind, &bits(a), &bits(b), false, &mut output);
                assert_eq!(output, bits((a + b) % MODULUS));
                scratch.combine(&mut cs, &mut bind, &bits(a), &bits(b), true, &mut output);
                assert_eq!(output, bits((a + MODULUS - b) % MODULUS));
                if b != 0 {
                    scratch.scale(&mut cs, &mut bind, &bits(a), b, &mut output);
                    assert_eq!(output, bits(a * b % MODULUS));
                }
                assert_eq!(count, if b == 0 { 28 } else { 38 });
            }
        }
    }

    struct Degree;

    impl ConstraintSystem for Degree {
        type Field = Gf256;
        type Value = u8;

        fn witness(&self, _: usize) -> u8 {
            1
        }
        fn constant(&self, _: Gf256) -> u8 {
            0
        }
        fn add(&self, a: u8, b: u8) -> u8 {
            a.max(b)
        }
        fn mul(&self, a: u8, b: u8) -> u8 {
            a + b
        }
        fn scale(&self, a: u8, _: Gf256) -> u8 {
            a
        }
        fn constrain(&mut self, _: u8) {
            unreachable!("the caller supplies all transform bindings")
        }
    }

    #[test]
    fn every_binding_fits_quicksilver_and_each_output_is_affine() {
        let mut peak = 0;
        let output = encode(
            &mut Degree,
            &mut |_, degree| {
                peak = degree.max(peak);
                1
            },
            &[1; 1024],
        );
        assert_eq!(peak, 7);
        assert!(output.iter().all(|&degree| degree <= 1));
    }

    #[test]
    fn all_basis_vectors_and_dense_boundaries_match_native_encoding() {
        let profile =
            BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
        let encoding = SlotEncoding::new(&profile, profile.master_plaintext()).unwrap();
        assert_eq!((encoding.slots(), encoding.root()), (128, 3));
        assert_eq!(BINDINGS, 15_872);
        assert_eq!(BINDINGS % 8, 0);
        let check = |slots: [u64; 64]| {
            let native = encoding.encode(&profile, &slots).unwrap();
            let bits: [bool; 1024] = std::array::from_fn(|i| slots[i / 16] & (1 << (i % 16)) != 0);
            let mut trace = Trace::empty(0);
            let mut count = 0;
            let output = encode(
                &mut trace,
                &mut |_, bit| {
                    count += 1;
                    bit
                },
                &bits,
            );
            assert_eq!(count, BINDINGS);
            assert_eq!(trace.constraints, 0);
            assert_eq!(output.len(), 2048);
            for (k, word) in output.chunks_exact(16).enumerate() {
                let expected = native.coefficients()[k * encoding.stride()];
                for (i, &value) in word.iter().enumerate() {
                    assert_eq!(value, expected & (1 << i) != 0, "coefficient {k} bit {i}");
                }
            }
        };
        for i in 0..64 {
            let mut basis = [0; 64];
            basis[i] = 1;
            check(basis);
        }
        check([0; 64]);
        check([256; 64]);
        check(std::array::from_fn(|i| [0, 1, 255, 256][i % 4]));
        check(std::array::from_fn(|i| (67 * i as u64 + 13) % 257));
    }
}
