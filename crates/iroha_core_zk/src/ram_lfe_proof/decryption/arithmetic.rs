//! One batch of the projected affine BGV equations at a 50-bit prime.
//! The caller constrains the ternary indicators and signed bounds,
//! and binds the canonical residue passed between batches.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::Zeroizing;

use super::{super::execution::machine::add, relation::Weights};

const WIDTH: usize = 50;
const ACCUMULATOR: usize = 62;
const RECORDS: usize = 128;
const ERROR_BITS: usize = 6;
const PHASE_BITS: usize = 64;
const RECORD_BITS: usize = 2 + ERROR_BITS + PHASE_BITS;

/// One wide addition for the incoming residue and constant, then one per
/// digit. Four-bit digits also bind both pair products. Reduction binds 51
/// subtraction carries and 50 selected bits per bit of the accumulator.
pub(super) const fn bindings(phase: bool) -> usize {
    let nibbles = ERROR_BITS / 4 + if phase { PHASE_BITS / 4 } else { 0 };
    // The ternary and the top two error bits use the two-bit selector.
    ACCUMULATOR * (1 + RECORDS * (2 + nibbles) + 2 * WIDTH + 1) + 2 * RECORDS * nibbles
}

/// Reduce little-endian bits modulo a 50-bit prime from the most significant
/// bit down. After each shift the candidate is below 2q. The carry of
/// candidate + 2^51 - q selects the subtracted result.
pub(in crate::ram_lfe_proof) fn remainder<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    modulus: u64,
    bits: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let offset = (1_u64 << (WIDTH + 1)) - modulus;
    let minus: [C::Value; WIDTH + 1] = std::array::from_fn(|i| cs.bit(offset & (1 << i) != 0));
    let mut result = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    let mut shifted = Zeroizing::new(vec![cs.bit(false); WIDTH + 1]);
    for &bit in bits.iter().rev() {
        shifted[0] = bit;
        shifted[1..].copy_from_slice(&result);
        let reduced = add(cs, bind, &shifted, &minus, false);
        for i in 0..WIDTH {
            result[i] = bind(
                cs,
                cs.mul_add(
                    reduced[WIDTH + 1],
                    cs.add(shifted[i], reduced[i]),
                    shifted[i],
                ),
            );
        }
    }
    result
}

/// For input bits a and b, select 0, low, high or (low + high) mod q.
/// A public output bit with truth table (0, x, y, z) is the polynomial
/// xa + yb + (x XOR y XOR z)ab. Only public bits index the table.
pub(in crate::ram_lfe_proof) fn window<C: ConstraintSystem<Field = Gf256>>(
    cs: &C,
    pair: &[C::Value],
    low: u64,
    high: u64,
    modulus: u64,
    term: &mut [C::Value],
) {
    let mut table = Zeroizing::new([cs.bit(false); 8]);
    table[1] = pair[0];
    table[2] = pair[1];
    table[3] = cs.add(pair[0], pair[1]);
    table[4] = cs.mul(pair[0], pair[1]);
    for i in 1..4 {
        table[4 + i] = cs.add(table[4], table[i]);
    }
    let cross = ((low + high) % modulus) ^ low ^ high;
    for (i, dst) in term[..WIDTH].iter_mut().enumerate() {
        let index = ((low >> i) & 1) | (((high >> i) & 1) << 1) | (((cross >> i) & 1) << 2);
        *dst = table[index as usize];
    }
}

/// Select the weighted residue for a four-bit digit. The most significant
/// phase digit represents -8 through 7, all other digits represent 0 through 15.
pub(in crate::ram_lfe_proof) fn nibble<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bits: &[C::Value],
    weight: u64,
    modulus: u64,
    signed: bool,
    term: &mut [C::Value],
) {
    let mut indicators = |a, b| {
        let both = bind(cs, cs.mul(a, b));
        Zeroizing::new([
            cs.add_bit(cs.add(cs.add(a, b), both), true),
            cs.add(a, both),
            cs.add(b, both),
            both,
        ])
    };
    let low = indicators(bits[0], bits[1]);
    let high = indicators(bits[2], bits[3]);
    // The two sets of one-hot wires have degree one after binding. Their
    // products select individual digits at degree two. For each high pair
    // precompute the XORs for all 16 subsets of possible low pairs.
    let mut table = Zeroizing::new([[cs.bit(false); 16]; 4]);
    for (h, row) in table.iter_mut().enumerate() {
        for l in 0..4 {
            let column = 1 << l;
            row[column] = cs.mul(low[l], high[h]);
            for mask in 1..column {
                row[column + mask] = cs.add(row[column], row[mask]);
            }
        }
    }
    let residues: [u64; 16] = std::array::from_fn(|digit| {
        let d = digit as u64;
        if signed && d >= 8 {
            (modulus - (16 - d) * weight % modulus) % modulus
        } else {
            d * weight % modulus
        }
    });
    // Only the public residue bits decide which subsets to include.
    for (i, dst) in term[..WIDTH].iter_mut().enumerate() {
        *dst = cs.bit(false);
        for (row, group) in table.iter().zip(residues.chunks_exact(4)) {
            let mut mask = 0;
            for (l, word) in group.iter().enumerate() {
                mask |= ((word >> i) & 1) << l;
            }
            *dst = cs.add(*dst, row[mask as usize]);
        }
    }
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

    // With phase there are at most 2 + 128 * 19 residues below q. Their
    // unreduced sum fits in 62 bits, so the final carries can be discarded.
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
            for (j, digit) in bits.chunks(4).enumerate() {
                if digit.len() == 2 {
                    // Bits 4 and 5 of the error carry weights +16 and -32.
                    let high = (q - 2 * low % q) % q;
                    window(cs, digit, low, high, q, &mut term);
                } else {
                    nibble(
                        cs,
                        bind,
                        digit,
                        low,
                        q,
                        4 * (j + 1) == bits.len(),
                        &mut term,
                    );
                }
                // Rebinding each carry keeps the sum bits at degree at most two.
                sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
                low = 16 * low % q;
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
    fn all_window_digits_select_canonical_residues() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let trace = Trace::empty(0);
        let mut term = [false; ACCUMULATOR];
        for (low, high) in [(0, 0), (q - 1, 1), (q - 1, q - 2), (123_456, 654_321)] {
            for a in [false, true] {
                for b in [false, true] {
                    window(&trace, &[a, b], low, high, q, &mut term);
                    let selected = (u64::from(a) * low + u64::from(b) * high) % q;
                    assert_eq!(
                        term,
                        std::array::from_fn(|i| i < WIDTH && selected & (1 << i) != 0)
                    );
                }
            }
        }
    }

    #[test]
    fn all_signed_and_unsigned_nibbles_select_canonical_residues() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let mut trace = Trace::empty(0);
        let mut term = [false; ACCUMULATOR];
        for weight in [0, 1, 123_457, q / 3, q - 1] {
            for signed in [false, true] {
                for digit in 0_i128..16 {
                    let bits: [bool; 4] = std::array::from_fn(|i| digit & (1 << i) != 0);
                    let mut count = 0;
                    nibble(
                        &mut trace,
                        &mut |_, bit| {
                            count += 1;
                            bit
                        },
                        &bits,
                        weight,
                        q,
                        signed,
                        &mut term,
                    );
                    assert_eq!(count, 2);
                    let d = if signed && digit >= 8 {
                        digit - 16
                    } else {
                        digit
                    };
                    let expected = (d * i128::from(weight)).rem_euclid(i128::from(q));
                    assert_eq!(term, std::array::from_fn(|i| expected & (1 << i) != 0));
                }
            }
        }
        assert_eq!(trace.constraints, 0);
    }

    #[test]
    fn signed_limits_and_all_error_values_match_integer_dot_products() {
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        assert_eq!(bindings(false), 30_388);
        assert_eq!(bindings(true), 161_460);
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
    fn reduction_covers_the_full_accumulator_width() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[2];
        for value in [0, 1, q as u128, (1_u128 << ACCUMULATOR) - 1] {
            let input: [bool; ACCUMULATOR] = std::array::from_fn(|i| value & (1 << i) != 0);
            let residue = remainder(&mut Trace::empty(0), &mut |_, bit| bit, q, &input);
            let expected = (value % u128::from(q)) as u64;
            assert_eq!(
                residue
                    .iter()
                    .rev()
                    .fold(0, |x, &bit| 2 * x + u64::from(bit)),
                expected
            );
        }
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
