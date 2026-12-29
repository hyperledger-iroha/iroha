//! Accumulate one weighted block of centered F257 plaintext coefficients
//! into a single residue of the encrypted affine execution.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

use super::{
    super::arithmetic::{nibble, reduction_bindings, remainder, window},
    machine::add,
};

const COEFFICIENTS: usize = 17 * 128;
const WIDTH: usize = 50;
const ACCUMULATOR: usize = 63;

/// Check the previous residue, bind two sign intermediates and four pair
/// products, then add three residues per coefficient and reduce the sum.
pub(super) const BINDINGS: usize =
    WIDTH + COEFFICIENTS * (6 + 3 * ACCUMULATOR) + reduction_bindings(ACCUMULATOR);
/// Direct checks for the previous residue and each canonical u16 coefficient.
pub(super) const CONSTRAINTS: usize = 1 + COEFFICIENTS * (7 + 8);

/// Compute `previous + sum(weights[i] * centered(packed[i]))` modulo a
/// public 50-bit prime. The packed u16 words and both residues are
/// little-endian. The caller binds every intermediate to a fresh bit.
pub(super) fn accumulate<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    modulus: u64,
    weights: &[u64],
    packed: &[C::Value],
    previous: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    if weights.len() != COEFFICIENTS
        || packed.len() != COEFFICIENTS * 16
        || previous.len() != WIDTH
        || !(1_u64 << (WIDTH - 1)..1_u64 << WIDTH).contains(&modulus)
        || weights.iter().any(|&w| w >= modulus)
    {
        cs.constrain(cs.bit(true));
        return Zeroizing::new(vec![cs.bit(false); WIDTH]);
    }

    // Adding 2^50 - q carries exactly when the previous residue is at least q.
    let offset = (1_u64 << WIDTH) - modulus;
    let minus: [C::Value; WIDTH] = std::array::from_fn(|i| cs.bit(offset & (1 << i) != 0));
    let comparison = add(cs, bind, previous, &minus, false);
    cs.constrain(comparison[WIDTH]);

    let mut sum = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    sum[..WIDTH].copy_from_slice(previous);
    let mut term = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    for (&weight, word) in weights.iter().zip(packed.chunks_exact(16)) {
        // Bit eight is allowed only in the single representation of 256.
        for &bit in &word[9..] {
            cs.constrain(bit);
        }
        for &bit in &word[..8] {
            cs.constrain(cs.mul(word[8], bit));
        }

        // 129..=255 have bit seven and a nonzero low part. The disjoint
        // case 256 is also negative. Bind the degree-seven zero test first.
        let mut low_zero = bind(
            cs,
            word[..7]
                .iter()
                .fold(cs.bit(true), |acc, &bit| cs.mul(acc, cs.add_bit(bit, true))),
        );
        let mut negative = bind(cs, cs.mul_add(word[7], cs.add_bit(low_zero, true), word[8]));
        low_zero.zeroize();

        // The two low nibbles give the unsigned byte. Select the
        // remaining 256 and -257 contributions together. At most
        // 1 + 3 * 2176 residues below 2^50 fit in 63 bits.
        for (shift, digit) in word[..8].chunks_exact(4).enumerate() {
            nibble(
                cs,
                bind,
                digit,
                (weight << (4 * shift)) % modulus,
                modulus,
                false,
                &mut term,
            );
            sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
        }
        let correction = (modulus - 257 * weight % modulus) % modulus;
        let pair = Zeroizing::new([word[8], negative]);
        window(
            cs,
            &pair[..],
            256 * weight % modulus,
            correction,
            modulus,
            &mut term,
        );
        sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
        negative.zeroize();
    }
    remainder(cs, bind, modulus, &sum[..ACCUMULATOR])
}

#[cfg(test)]
mod tests {
    use iroha_fhe::bgv::BgvCandidate;

    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    fn evaluate(q: u64, weights: &[u64], packed: &[u16], previous: u64) -> Option<u64> {
        let bits: Vec<_> = packed
            .iter()
            .flat_map(|&v| (0..16).map(move |i| v & (1 << i) != 0))
            .collect();
        let initial: [bool; WIDTH] = std::array::from_fn(|i| previous & (1 << i) != 0);
        let mut trace = Trace::empty(0);
        let mut count = 0;
        let result = accumulate(
            &mut trace,
            &mut |_, bit| {
                count += 1;
                bit
            },
            q,
            weights,
            &bits,
            &initial,
        );
        assert_eq!(count, BINDINGS);
        assert_eq!(trace.constraints, CONSTRAINTS);
        assert_eq!(result.len(), WIDTH);
        let value = result
            .iter()
            .rev()
            .fold(0, |v, &bit| 2 * v + u64::from(bit));
        assert!(value < q);
        (!trace.invalid).then_some(value)
    }

    #[test]
    fn all_centered_lifts_match_signed_integer_accumulation() {
        assert_eq!(BINDINGS, 425_784);
        assert_eq!(CONSTRAINTS, 32_641);
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        let packed: Vec<_> = (0..COEFFICIENTS).map(|i| (i % 257) as u16).collect();
        for q in profile.main_primes {
            let weights: Vec<_> = (0..COEFFICIENTS)
                .map(|i| q - 1 - i as u64 * 77_777)
                .collect();
            let expected = packed
                .iter()
                .zip(&weights)
                .fold(i128::from(q - 1), |sum, (&v, &w)| {
                    let centered = if v <= 128 {
                        i128::from(v)
                    } else {
                        i128::from(v) - 257
                    };
                    sum + centered * i128::from(w)
                });
            let expected = u64::try_from(expected.rem_euclid(i128::from(q))).unwrap();
            assert_eq!(evaluate(q, &weights, &packed, q - 1), Some(expected));
        }
    }

    #[test]
    fn midpoint_and_negative_lifts_chain_across_blocks() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let mut packed = vec![0; COEFFICIENTS];
        let mut weights = vec![0; COEFFICIENTS];
        packed[..3].copy_from_slice(&[128, 129, 256]);
        weights[..3].copy_from_slice(&[1, 2, 3]);
        let previous = evaluate(q, &weights, &packed, 0).unwrap();
        assert_eq!(previous, q - 131);
        weights[..3].copy_from_slice(&[2, 1, q - 3]);
        assert_eq!(evaluate(q, &weights, &packed, previous), Some(0));
    }

    #[test]
    fn noncanonical_words_and_previous_residues_fail_even_with_zero_weights() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let weights = vec![0; COEFFICIENTS];
        let mut packed = vec![0; COEFFICIENTS];
        assert_eq!(evaluate(q, &weights, &packed, q), None);
        for invalid in [257, 384, 511, 512, 1 << 15, u16::MAX] {
            packed[COEFFICIENTS - 1] = invalid;
            assert_eq!(evaluate(q, &weights, &packed, 0), None);
        }
    }

    #[test]
    fn malformed_public_arguments_fail_before_binding() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let bits = COEFFICIENTS * 16;
        for (modulus, weight, n, len, width) in [
            (1 << 48, 0, COEFFICIENTS, bits, WIDTH),
            (1 << 50, 0, COEFFICIENTS, bits, WIDTH),
            (q, q, COEFFICIENTS, bits, WIDTH),
            (q, 0, COEFFICIENTS - 1, bits, WIDTH),
            (q, 0, COEFFICIENTS, bits - 1, WIDTH),
            (q, 0, COEFFICIENTS, bits, WIDTH - 1),
        ] {
            let mut trace = Trace::empty(0);
            let _ = accumulate(
                &mut trace,
                &mut |_, _| unreachable!("malformed public block"),
                modulus,
                &vec![weight; n],
                &vec![false; len],
                &vec![false; width],
            );
            assert!(trace.invalid);
        }
    }
}
