//! One batch of the projected affine BGV equations at a 50-bit prime.
//! The caller constrains the ternary indicators and signed bounds,
//! and binds the canonical residue passed between batches.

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
const ACCUMULATOR: usize = 61;
const RECORDS: usize = 128;
const ERROR_BITS: usize = 6;
const PHASE_BITS: usize = 64;
const RECORD_BITS: usize = 2 + ERROR_BITS + PHASE_BITS;

/// A signed error uses one sextet. A phase uses ten unsigned sextets
/// followed by a signed nibble. Each pair of digit bits uses one binding.
pub(super) const fn bindings(phase: bool) -> usize {
    let digits = if phase { 11 } else { 0 };
    let pairs = if phase { PHASE_BITS / 2 } else { 0 };
    ACCUMULATOR * (1 + RECORDS * (2 + digits))
        + RECORDS * (ERROR_BITS / 2 + pairs)
        + reduction_bindings(ACCUMULATOR)
}

/// Add the public constant and the weighted secret, error and optional phase
/// to the incoming residue. Each record has two ternary indicators followed
/// by 6-bit and 64-bit two's-complement values.
pub(super) fn accumulate<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    weights: &Weights,
    previous: &[C::Value],
    terms: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let q = weights.prime;
    if previous.len() != WIDTH
        || terms.len() != RECORDS * RECORD_BITS
        || !(1_u64 << (WIDTH - 1)..1_u64 << WIDTH).contains(&q)
        || weights.constant >= q
        || weights
            .secret
            .iter()
            .chain(&weights.error)
            .chain(weights.phase.iter().flatten())
            .any(|&w| w >= q)
    {
        cs.constrain(cs.bit(true));
        return Zeroizing::new(vec![cs.bit(false); WIDTH]);
    }

    // With phase there are at most 2 + 128 * 13 residues below q. Their
    // unreduced sum fits in 61 bits, so the final carries can be discarded.
    let mut incoming = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    incoming[..WIDTH].copy_from_slice(previous);
    let mut term = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    for (i, dst) in term[..WIDTH].iter_mut().enumerate() {
        *dst = cs.bit(weights.constant & (1 << i) != 0);
    }
    let mut sum = add(cs, bind, &incoming, &term, false);
    for (i, record) in terms.chunks_exact(RECORD_BITS).enumerate() {
        let secret = weights.secret[i];
        window(cs, &record[..2], secret, (q - secret) % q, q, &mut term);
        sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
        let (error, rest) = record[2..].split_at(ERROR_BITS);
        let phase = weights.phase.as_ref().map(|w| (w[i], rest));
        for (mut low, bits) in std::iter::once((weights.error[i], error)).chain(phase) {
            for (j, digit) in bits.chunks(6).enumerate() {
                if digit.len() == 4 {
                    nibble(cs, bind, digit, low, q, true, &mut term);
                } else {
                    sextet(
                        cs,
                        bind,
                        digit,
                        low,
                        q,
                        6 * (j + 1) == bits.len(),
                        &mut term,
                    );
                }
                sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
                low = 64 * low % q;
            }
        }
    }
    remainder(cs, bind, q, &sum[..ACCUMULATOR])
}

#[cfg(test)]
mod tests {
    use iroha_fhe::{bgv::BgvCandidate, ntt::negacyclic_multiply_ntt};

    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    fn evaluate(weights: &Weights, previous: u64, terms: &[bool]) -> u64 {
        let mut trace = Trace::empty(0);
        let mut count = 0;
        let incoming: [bool; WIDTH] = std::array::from_fn(|i| previous & (1 << i) != 0);
        let residue = accumulate(
            &mut trace,
            &mut |_, bit| {
                count += 1;
                bit
            },
            weights,
            &incoming,
            terms,
        );
        assert_eq!(count, bindings(weights.phase.is_some()));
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
    fn signed_limits_and_all_error_values_match_integer_dot_products() {
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        assert_eq!(bindings(false), 17_273);
        assert_eq!(bindings(true), 107_257);
        for q in profile.main_primes {
            let modulus = i128::from(q);
            let mut weights = Weights {
                prime: q,
                constant: q - 1,
                secret: std::array::from_fn(|i| q - 1 - i as u64 * 123_457),
                error: std::array::from_fn(|i| (i as u64 + 1) * 65_537),
                phase: None,
            };
            let phase = std::array::from_fn(|i| q - 1 - i as u64 * 987_653);
            let mut terms = vec![false; RECORDS * RECORD_BITS];
            let previous = q - 2;
            let mut key_sum = i128::from(previous + weights.constant);
            let mut phase_sum = 0;
            for (i, record) in terms.chunks_exact_mut(RECORD_BITS).enumerate() {
                let secret = [1_i128, -1, 0][i % 3];
                let error = (i % 64) as i128 - 32;
                let value = [
                    i128::from(i64::MIN),
                    i128::from(i64::MAX),
                    -1,
                    0,
                    1,
                    0x1234_5678_9abc_def0,
                ][i % 6];
                record[0] = secret == 1;
                record[1] = secret == -1;
                for (j, bit) in record[2..8].iter_mut().enumerate() {
                    *bit = error >> j & 1 != 0;
                }
                for (j, bit) in record[8..].iter_mut().enumerate() {
                    *bit = value >> j & 1 != 0;
                }
                key_sum +=
                    secret * i128::from(weights.secret[i]) + error * i128::from(weights.error[i]);
                phase_sum += value.rem_euclid(modulus) * i128::from(phase[i]);
            }
            assert_eq!(
                i128::from(evaluate(&weights, previous, &terms)),
                key_sum.rem_euclid(modulus)
            );
            weights.phase = Some(phase);
            assert_eq!(
                i128::from(evaluate(&weights, previous, &terms)),
                (key_sum + phase_sum).rem_euclid(modulus)
            );
        }
    }

    #[test]
    fn chained_batches_match_full_native_negacyclic_product() {
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        let n = 1_usize << profile.log_degree;
        let q = profile.main_primes[0];
        let mask: Vec<_> = (0..n).map(|i| q - 1 - i as u64 * 123_457).collect();
        let native: Vec<_> = (0..n).map(|i| [1, q - 1, 0][i % 3]).collect();
        let product = negacyclic_multiply_ntt(&mask, &native, profile.main_roots[0], q).unwrap();
        let index = n / 2 + 1;
        let mut terms = vec![false; RECORDS * RECORD_BITS];
        let mut previous = 0;
        for offset in (0..n).step_by(RECORDS) {
            let weights = Weights {
                prime: q,
                constant: if offset == 0 { q - 1 } else { 0 },
                secret: std::array::from_fn(|i| {
                    let j = offset + i;
                    if j <= index {
                        mask[index - j]
                    } else {
                        q - mask[n + index - j]
                    }
                }),
                error: [0; RECORDS],
                phase: None,
            };
            for (i, record) in terms.chunks_exact_mut(RECORD_BITS).enumerate() {
                record[0] = native[offset + i] == 1;
                record[1] = native[offset + i] == q - 1;
            }
            previous = evaluate(&weights, previous, &terms);
        }
        assert_eq!(previous, (product[index] + q - 1) % q);
    }

    #[test]
    fn malformed_public_shape_fails_before_any_binding() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let len = RECORDS * RECORD_BITS;
        for (prime, constant, secret, error, phase, previous, terms) in [
            (1 << 48, 0, 0, 0, 0, WIDTH, len),
            (1 << 50, 0, 0, 0, 0, WIDTH, len),
            (q, q, 0, 0, 0, WIDTH, len),
            (q, 0, q, 0, 0, WIDTH, len),
            (q, 0, 0, q, 0, WIDTH, len),
            (q, 0, 0, 0, q, WIDTH, len),
            (q, 0, 0, 0, 0, WIDTH - 1, len),
            (q, 0, 0, 0, 0, WIDTH + 1, len),
            (q, 0, 0, 0, 0, WIDTH, len - 1),
            (q, 0, 0, 0, 0, WIDTH, len + 1),
        ] {
            let mut trace = Trace::empty(0);
            let weights = Weights {
                prime,
                constant,
                secret: [secret; RECORDS],
                error: [error; RECORDS],
                phase: Some([phase; RECORDS]),
            };
            let residue = accumulate(
                &mut trace,
                &mut |_, _| unreachable!("malformed public batch"),
                &weights,
                &vec![false; previous],
                &vec![false; terms],
            );
            assert!(trace.invalid);
            assert_eq!(trace.constraints, 1);
            assert_eq!(&residue[..], &[false; WIDTH]);
        }
    }
}
