//! One projected affine BGV decryption equation at a 50-bit prime.
//! The caller constrains the ternary indicators and signed bounds,
//! and binds the canonical residue passed between batches.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::Zeroizing;

use super::{
    super::arithmetic::{
        ResidueSum, nibble, reduction_bindings, remainder, sextet, sum_bindings, window,
    },
    relation::Weights,
};

const WIDTH: usize = 50;
const ACCUMULATOR: usize = 61;
const RECORDS: usize = 128;
const PHASE_BITS: usize = 64;
const RECORD_BITS: usize = 2 + PHASE_BITS;

/// Each record contributes a ternary secret and a signed phase in eleven
/// digits. Each pair of phase bits binds one product for digit selection.
pub(super) const BINDINGS: usize = sum_bindings(2 + RECORDS * 12, WIDTH)
    + RECORDS * (PHASE_BITS / 2)
    + reduction_bindings(ACCUMULATOR);

/// Add the public constant and weighted secret and phase to the incoming
/// residue. Each record starts with the +1 and −1 secret indicators followed
/// by the 64 little-endian bits of the two's-complement phase.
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
        || weights.secret.iter().chain(&weights.phase).any(|&w| w >= q)
    {
        cs.constrain(cs.bit(true));
        return Zeroizing::new(vec![cs.bit(false); WIDTH]);
    }

    // Start with the prior residue and the public constant. Every leaf
    // fits in WIDTH bits. Pairwise merging retains the top carry at each level.
    let mut sum = ResidueSum::new();
    sum.push(cs, bind, previous);
    let mut term = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    for (i, dst) in term[..WIDTH].iter_mut().enumerate() {
        *dst = cs.bit(weights.constant & (1 << i) != 0);
    }
    sum.push(cs, bind, &term);
    for (i, record) in terms.chunks_exact(RECORD_BITS).enumerate() {
        let secret = weights.secret[i];
        window(cs, &record[..2], secret, (q - secret) % q, q, &mut term);
        sum.push(cs, bind, &term);
        let mut weight = weights.phase[i];
        // The first 60 bits are unsigned base-64 digits. Only the high
        // nibble contains the sign bit of the phase.
        let mut digits = record[2..].chunks_exact(6);
        for digit in &mut digits {
            sextet(cs, bind, digit, weight, q, false, &mut term);
            sum.push(cs, bind, &term);
            weight = 64 * weight % q;
        }
        nibble(cs, bind, digits.remainder(), weight, q, true, &mut term);
        sum.push(cs, bind, &term);
    }
    let total = sum.finish(cs, bind);
    remainder(cs, bind, q, &total)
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
    fn signed_phase_limits_and_ternary_secrets_match_integer_dot_products() {
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        assert_eq!(BINDINGS, 83_692);
        for q in profile.main_primes {
            let modulus = i128::from(q);
            let weights = Weights {
                prime: q,
                constant: q - 1,
                secret: std::array::from_fn(|i| q - 1 - i as u64 * 123_457),
                phase: std::array::from_fn(|i| q - 1 - i as u64 * 987_653),
            };
            let mut terms = vec![false; RECORDS * RECORD_BITS];
            let previous = q - 2;
            let mut sum = i128::from(previous + weights.constant);
            for (i, record) in terms.chunks_exact_mut(RECORD_BITS).enumerate() {
                let secret = [1_i128, -1, 0][i % 3];
                let value = [
                    i128::from(i64::MIN),
                    i128::from(i64::MAX),
                    -1,
                    0,
                    1,
                    0x1234_5678_9abc_def0,
                    -(1_i128 << 60),
                    (1_i128 << 60) - 1,
                ][i % 8];
                record[0] = secret == 1;
                record[1] = secret == -1;
                for (j, bit) in record[2..].iter_mut().enumerate() {
                    *bit = value >> j & 1 != 0;
                }
                sum += secret * i128::from(weights.secret[i])
                    + value.rem_euclid(modulus) * i128::from(weights.phase[i]);
            }
            assert_eq!(
                i128::from(evaluate(&weights, previous, &terms)),
                sum.rem_euclid(modulus)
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
                phase: std::array::from_fn(|i| if offset + i == index { q - 1 } else { 0 }),
            };
            for (i, record) in terms.chunks_exact_mut(RECORD_BITS).enumerate() {
                record[0] = native[offset + i] == 1;
                record[1] = native[offset + i] == q - 1;
                let phase = i64::try_from(offset + i).unwrap() - i64::try_from(n).unwrap();
                for (j, bit) in record[2..].iter_mut().enumerate() {
                    *bit = phase >> j & 1 != 0;
                }
            }
            previous = evaluate(&weights, previous, &terms);
        }
        assert_eq!(previous, (product[index] + q - 1 + (n - index) as u64) % q);
    }

    #[test]
    fn malformed_public_shape_fails_before_any_binding() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let len = RECORDS * RECORD_BITS;
        for (prime, constant, secret, phase, previous, terms) in [
            (1 << 48, 0, 0, 0, WIDTH, len),
            (1 << 50, 0, 0, 0, WIDTH, len),
            (q, q, 0, 0, WIDTH, len),
            (q, 0, q, 0, WIDTH, len),
            (q, 0, 0, q, WIDTH, len),
            (q, 0, 0, 0, WIDTH - 1, len),
            (q, 0, 0, 0, WIDTH + 1, len),
            (q, 0, 0, 0, WIDTH, len - 1),
            (q, 0, 0, 0, WIDTH, len + 1),
        ] {
            let mut trace = Trace::empty(0);
            let weights = Weights {
                prime,
                constant,
                secret: [secret; RECORDS],
                phase: [phase; RECORDS],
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
