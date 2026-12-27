//! Inverse negacyclic transform for the 128 scalar slots of the F257 profile.
//! The caller checks the 64 input scalars and binds every fresh wire.

use iroha_fhe::{modular::mod_pow_u64, ntt::bit_reverse_permute};
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::Zeroizing;

use super::super::execution::machine::{add, residue_sum};

const SLOTS: usize = 128;
const WIDTH: usize = 9;
const MODULUS: u64 = 257;
const INVERSE_ROOT: u64 = 86; // 3 * 86 = 1 mod 257.
const INVERSE_SLOTS: u64 = 255; // 128 * 255 = 1 mod 257.

/// Six stages of 64 butterflies each bind a nine-bit negation and two
/// residue sums. Public twiddles take 1,753 more sums and the final inverse
/// scaling and twist take 1,131. Each residue sum binds 28 wires.
pub(in crate::ram_lfe_proof) const BINDINGS: usize =
    6 * 64 * (WIDTH + 2 * 28) + (1_753 + 1_131) * 28;

// Binary multiplication by a nonzero public transform constant. The leading
// one selects the input, so each remaining bit needs one doubling and each
// remaining one also needs one addition.
fn scale<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    word: &[C::Value],
    factor: u64,
) -> Zeroizing<Vec<C::Value>> {
    let mut product = Zeroizing::new(word.to_vec());
    for bit in (0..factor.ilog2()).rev() {
        product = residue_sum(cs, bind, &product, &product);
        if factor & (1 << bit) != 0 {
            product = residue_sum(cs, bind, &product, word);
        }
    }
    product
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

    let modulus: [C::Value; WIDTH] = std::array::from_fn(|i| cs.bit(MODULUS & (1 << i) != 0));
    let mut inverted = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    let cost = |factor: u64| factor.ilog2() + factor.count_ones() - 1;
    for length in [4, 8, 16, 32, 64, 128] {
        let step = mod_pow_u64(INVERSE_ROOT, (2 * SLOTS / length) as u64, MODULUS);
        for block in words.chunks_exact_mut(length * WIDTH) {
            let (lo, hi) = block.split_at_mut(length / 2 * WIDTH);
            let mut twiddle = 1;
            for (a, b) in lo.chunks_exact_mut(WIDTH).zip(hi.chunks_exact_mut(WIDTH)) {
                // Using -w instead of w exchanges the two butterfly outputs.
                // Only public twiddles determine the choice and gate schedule.
                let opposite = MODULUS - twiddle;
                let swap = cost(opposite) < cost(twiddle);
                let product = scale(cs, bind, b, if swap { opposite } else { twiddle });
                for (dst, &bit) in inverted.iter_mut().zip(product.iter()) {
                    *dst = cs.add_bit(bit, true);
                }
                // The low nine bits hold 257 - product, including 257 for zero.
                let negative = add(cs, bind, &modulus, &inverted, true);
                let plus = residue_sum(cs, bind, a, &product);
                let minus = residue_sum(cs, bind, a, &negative[..WIDTH]);
                let (left, right) = if swap { (minus, plus) } else { (plus, minus) };
                a.copy_from_slice(&left);
                b.copy_from_slice(&right);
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
        out[..WIDTH].copy_from_slice(&scale(cs, bind, word, factor));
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
    fn all_basis_vectors_and_dense_boundaries_match_native_encoding() {
        let profile =
            BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
        let encoding = SlotEncoding::new(&profile, profile.master_plaintext()).unwrap();
        assert_eq!((encoding.slots(), encoding.root()), (128, 3));
        assert_eq!(BINDINGS, 105_712);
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
