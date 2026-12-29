//! One projected BGV encryption equation across a block of 256 coefficients.
//! The caller constrains the ternary mask, error bounds, record padding and
//! packed F257 word, and links each incoming residue to its predecessor.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::Zeroizing;

use super::{
    super::{
        arithmetic::{nibble, reduction_bindings, remainder, sextet, window},
        execution::machine::add,
    },
    relation::Weights,
};

const WIDTH: usize = 50;
const ACCUMULATOR: usize = 60;
const RECORDS: usize = 256;
const RECORD_BITS: usize = 16;

/// Each record contributes three additions and two sextets. The single
/// plaintext word adds three residues, two nibbles and two sign bindings.
/// The high 49 bits need no reduction.
pub(super) const BINDINGS: usize =
    ACCUMULATOR * (1 + 3 * RECORDS + 3) + 6 * RECORDS + 6 + reduction_bindings(ACCUMULATOR);

/// Advance one canonical residue by the public constant, the weighted
/// ternary mask and both signed errors, and the centered message term.
/// The message at the start of this block is the only on-stride word.
pub(super) fn accumulate<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    weights: &Weights,
    previous: &[C::Value],
    terms: &[C::Value],
    word: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let q = weights.prime;
    if previous.len() != WIDTH
        || terms.len() != RECORDS * RECORD_BITS
        || word.len() != 16
        || !(1_u64 << (WIDTH - 1)..1_u64 << WIDTH).contains(&q)
        || weights.constant >= q
        || weights.plaintext >= q
        || weights
            .mask
            .iter()
            .chain(&weights.error0)
            .chain(&weights.error1)
            .any(|&w| w >= q)
    {
        cs.constrain(cs.bit(true));
        return Zeroizing::new(vec![cs.bit(false); WIDTH]);
    }

    // All 2 + 3 * 256 + 3 terms are below 2^50, so no addition can
    // overflow 60 bits. The high bits of the term buffer remain zero.
    let mut incoming = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    incoming[..WIDTH].copy_from_slice(previous);
    let mut term = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    for (i, dst) in term[..WIDTH].iter_mut().enumerate() {
        *dst = cs.bit(weights.constant & (1 << i) != 0);
    }
    let mut sum = add(cs, bind, &incoming, &term, false);
    for (i, record) in terms.chunks_exact(RECORD_BITS).enumerate() {
        let mask = weights.mask[i];
        window(cs, &record[..2], mask, (q - mask) % q, q, &mut term);
        sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
        for (weight, error) in [
            (weights.error0[i], &record[2..8]),
            (weights.error1[i], &record[8..14]),
        ] {
            sextet(cs, bind, error, weight, q, true, &mut term);
            sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
        }
    }

    // Centering subtracts 257 for 129..=256. The canonical word 256
    // has only bit eight set. Binding the low zero test caps degree at seven.
    let low_zero = Zeroizing::new(bind(
        cs,
        word[..7]
            .iter()
            .fold(cs.bit(true), |acc, &bit| cs.mul(acc, cs.add_bit(bit, true))),
    ));
    let correction = Zeroizing::new([
        word[8],
        bind(
            cs,
            cs.mul_add(word[7], cs.add_bit(*low_zero, true), word[8]),
        ),
    ]);
    let weight = weights.plaintext;
    for (digit, factor) in word[..8].chunks_exact(4).zip([weight, 16 * weight % q]) {
        nibble(cs, bind, digit, factor, q, false, &mut term);
        sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
    }
    window(
        cs,
        &correction[..],
        256 * weight % q,
        (q - 257 * weight % q) % q,
        q,
        &mut term,
    );
    sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
    remainder(cs, bind, q, &sum[..ACCUMULATOR])
}

#[cfg(test)]
mod tests {
    use iroha_fhe::bgv::BgvCandidate;

    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    fn evaluate(weights: &Weights, previous: u64, terms: &[bool], message: u16) -> u64 {
        let mut trace = Trace::empty(0);
        let mut count = 0;
        let incoming: [bool; WIDTH] = std::array::from_fn(|i| previous & (1 << i) != 0);
        let word: [bool; 16] = std::array::from_fn(|i| message & (1 << i) != 0);
        let residue = accumulate(
            &mut trace,
            &mut |_, bit| {
                count += 1;
                bit
            },
            weights,
            &incoming,
            terms,
            &word,
        );
        assert_eq!(count, BINDINGS);
        assert_eq!(trace.constraints, 0);
        assert!(!trace.invalid);
        assert_eq!(residue.len(), WIDTH);
        let value = residue
            .iter()
            .rev()
            .fold(0, |x, &bit| 2 * x + u64::from(bit));
        assert!(value < weights.prime);
        value
    }

    #[test]
    fn signed_masks_and_errors_match_integer_equations_at_every_prime() {
        assert_eq!(BINDINGS, 48_973);
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        for prime in profile.main_primes {
            let weights = Weights {
                prime,
                constant: prime - 1,
                mask: std::array::from_fn(|i| prime - 1 - i as u64 * 123_457),
                error0: std::array::from_fn(|i| i as u64 * 65_537),
                error1: std::array::from_fn(|i| prime - 1 - i as u64 * 987_653),
                plaintext: prime - 9,
            };
            let mut terms = vec![false; RECORDS * RECORD_BITS];
            let previous = prime - 2;
            let mut expected = i128::from(previous + weights.constant);
            for (i, record) in terms.chunks_exact_mut(RECORD_BITS).enumerate() {
                let mask = [0_i128, 1, -1][i % 3];
                let e0 = (i % 64) as i128 - 32;
                let e1 = ((5 * i + 3) % 64) as i128 - 32;
                record[0] = mask == 1;
                record[1] = mask == -1;
                for j in 0..6 {
                    record[2 + j] = (e0 >> j) & 1 != 0;
                    record[8 + j] = (e1 >> j) & 1 != 0;
                }
                expected += i128::from(weights.mask[i]) * mask
                    + i128::from(weights.error0[i]) * e0
                    + i128::from(weights.error1[i]) * e1;
            }
            for message in [0, 1, 127, 128, 129, 255, 256] {
                let centered = if message > 128 {
                    i128::from(message) - 257
                } else {
                    i128::from(message)
                };
                let sum = expected + centered * i128::from(weights.plaintext);
                assert_eq!(
                    i128::from(evaluate(&weights, previous, &terms, message)),
                    sum.rem_euclid(i128::from(prime))
                );
            }
        }
    }

    #[test]
    fn chained_blocks_keep_the_high_accumulator_bit() {
        let prime = (1_u64 << WIDTH) - 27;
        let weights = Weights {
            prime,
            constant: prime - 1,
            mask: [prime - 1; RECORDS],
            error0: [prime - 1; RECORDS],
            error1: [prime - 1; RECORDS],
            plaintext: 1,
        };
        // +1, +17, +17 yield three residues close to q in every record.
        let mut terms = vec![false; RECORDS * RECORD_BITS];
        for record in terms.chunks_exact_mut(RECORD_BITS) {
            for bit in [0, 2, 6, 8, 12] {
                record[bit] = true;
            }
        }
        let first = evaluate(&weights, prime - 1, &terms, 129);
        assert_eq!(first, prime - 2 - 35 * RECORDS as u64 - 128);
        assert_eq!(
            evaluate(&weights, first, &terms, 128),
            prime - 3 - 70 * RECORDS as u64
        );
    }

    #[test]
    fn malformed_public_shape_or_weights_fail_before_any_binding() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let len = RECORDS * RECORD_BITS;
        for (prime, constant, mask, e0, e1, plaintext, previous, terms, word) in [
            (1 << 48, 0, 0, 0, 0, 0, WIDTH, len, 16),
            (1 << 50, 0, 0, 0, 0, 0, WIDTH, len, 16),
            (q, q, 0, 0, 0, 0, WIDTH, len, 16),
            (q, 0, q, 0, 0, 0, WIDTH, len, 16),
            (q, 0, 0, q, 0, 0, WIDTH, len, 16),
            (q, 0, 0, 0, q, 0, WIDTH, len, 16),
            (q, 0, 0, 0, 0, q, WIDTH, len, 16),
            (q, 0, 0, 0, 0, 0, WIDTH - 1, len, 16),
            (q, 0, 0, 0, 0, 0, WIDTH + 1, len, 16),
            (q, 0, 0, 0, 0, 0, WIDTH, len - 1, 16),
            (q, 0, 0, 0, 0, 0, WIDTH, len + 1, 16),
            (q, 0, 0, 0, 0, 0, WIDTH, len, 15),
            (q, 0, 0, 0, 0, 0, WIDTH, len, 17),
        ] {
            let mut trace = Trace::empty(0);
            let weights = Weights {
                prime,
                constant,
                mask: [mask; RECORDS],
                error0: [e0; RECORDS],
                error1: [e1; RECORDS],
                plaintext,
            };
            let result = accumulate(
                &mut trace,
                &mut |_, _| unreachable!("invalid public arguments"),
                &weights,
                &vec![false; previous],
                &vec![false; terms],
                &vec![false; word],
            );
            assert!(trace.invalid);
            assert_eq!(trace.constraints, 1);
            assert_eq!(&result[..], &[false; WIDTH]);
        }
    }
}
