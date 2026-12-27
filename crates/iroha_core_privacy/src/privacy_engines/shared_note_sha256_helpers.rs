// Shared SHA-256 residue helpers for the IVM private-note and PQ-MASP STARK relations.
// Both engines include this file textually, so every name resolves in the including
// engine's scope.
fn f(value: impl Into<u64>) -> F {
    F(value.into())
}
fn set(columns: &mut [Vec<F>], column: usize, row: usize, value: F) {
    columns[column][row] = value;
}
fn boolean(value: F) -> F {
    value.mul(value.sub(F::ONE))
}
// On the quotient coset the entries need not be bits. Even for arbitrary
// canonical field values the weighted word is below 2^64 * (2^32 - 1).
fn pack_note_word_v1(values: impl ExactSizeIterator<Item = F>) -> F {
    debug_assert!(values.len() <= 32);
    F::reduce(values.enumerate().fold(0_u128, |sum, (bit, value)| {
        sum + (u128::from(value.0) << bit)
    }))
}
fn pack_bits(bits: &[F]) -> F {
    pack_note_word_v1(bits.iter().copied())
}
// Factoring xor(x, y) = x + y - 2xy preserves each polynomial everywhere
// in the field, including at non-Boolean evaluation points.
fn xor_three(x: F, y: F, z: F) -> F {
    let pair = x.mul(y);
    let xy = x.add(y).sub(pair.add(pair));
    let product = xy.mul(z);
    xy.add(z).sub(product.add(product))
}
fn choose(x: F, y: F, z: F) -> F {
    x.mul(y.sub(z)).add(z)
}
fn majority(x: F, y: F, z: F) -> F {
    let pair = x.mul(y);
    let xy = x.add(y).sub(pair.add(pair));
    pair.add(xy.mul(z))
}
fn bit_at(bits: &[F], index: usize) -> F {
    bits[index % 32]
}
fn rotr(bits: &[F], shift: usize, index: usize) -> F {
    bit_at(bits, index + shift)
}
fn shr(bits: &[F], shift: usize, index: usize) -> F {
    if index + shift < 32 {
        bits[index + shift]
    } else {
        F::ZERO
    }
}
fn sigma_small_0_bits(bits: &[F]) -> F {
    pack_note_word_v1((0..32).map(|index| {
        xor_three(
            rotr(bits, 7, index),
            rotr(bits, 18, index),
            shr(bits, 3, index),
        )
    }))
}
fn sigma_small_1_bits(bits: &[F]) -> F {
    pack_note_word_v1((0..32).map(|index| {
        xor_three(
            rotr(bits, 17, index),
            rotr(bits, 19, index),
            shr(bits, 10, index),
        )
    }))
}
fn sigma_big_0_bits(bits: &[F]) -> F {
    pack_note_word_v1((0..32).map(|index| {
        xor_three(
            rotr(bits, 2, index),
            rotr(bits, 13, index),
            rotr(bits, 22, index),
        )
    }))
}
fn sigma_big_1_bits(bits: &[F]) -> F {
    pack_note_word_v1((0..32).map(|index| {
        xor_three(
            rotr(bits, 6, index),
            rotr(bits, 11, index),
            rotr(bits, 25, index),
        )
    }))
}
fn choose_word(e: &[F], f_bits: &[F], g: &[F]) -> F {
    pack_note_word_v1((0..32).map(|index| choose(e[index], f_bits[index], g[index])))
}
fn majority_word(a: &[F], b: &[F], c: &[F]) -> F {
    pack_note_word_v1((0..32).map(|index| majority(a[index], b[index], c[index])))
}
fn selector_sum(fixed: &[F], range: core::ops::Range<usize>) -> F {
    F::reduce(fixed[range].iter().map(|value| u128::from(value.0)).sum())
}
// Split each product into two 64-bit limbs. Each sum is below 2^70,
// and 2^64 = 2^32 - 1 (mod p), so the combined sum is below 2^102.
fn selected_schedule(current: &[F], fixed: &[F], index: impl Fn(usize) -> Option<usize>) -> F {
    let (low, high) = (0..64).fold((0_u128, 0_u128), |(low, high), round| {
        let Some(schedule_index) = index(round) else {
            return (low, high);
        };
        let product = u128::from(fixed[FIXED_ROUND_SELECTOR_OFFSET + round].0)
            * u128::from(current[SHA_SCHEDULE_OFFSET + schedule_index].0);
        (
            low + (product & u128::from(u64::MAX)),
            high + (product >> 64),
        )
    });
    F::reduce(low + high * u128::from(u32::MAX))
}
// All 64 constants are 32-bit, so the sum is below 2^102.
fn selected_round_constant(fixed: &[F]) -> F {
    F::reduce(
        (0..64)
            .map(|round| {
                u128::from(fixed[FIXED_ROUND_SELECTOR_OFFSET + round].0)
                    * u128::from(SHA256_ROUND_CONSTANTS_V1[round])
            })
            .sum(),
    )
}
fn push_weighted(residues: &mut Vec<F>, selector: F, value: F) {
    residues.push(selector.mul(value));
}
fn push_boolean(residues: &mut Vec<F>, selector: F, value: F) {
    push_weighted(residues, selector, boolean(value));
}

#[cfg(test)]
mod shared_note_sha256_tests {
    use super::*;

    #[test]
    fn packed_words_match_expanded_polynomials_off_the_boolean_cube() {
        let word = |bit: &dyn Fn(usize) -> F| {
            (0..32).fold(F::ZERO, |sum, i| sum.add(bit(i).mul(F(1_u64 << i))))
        };
        let max = F::ZERO.sub(F::ONE);
        for x in [
            [F::ONE; 32],
            [max; 32],
            core::array::from_fn(|i| [F::ZERO, F::ONE, max, F(1 << 63), F(7)][i % 5]),
            core::array::from_fn(|i| max.sub(F(i as u64))),
        ] {
            for len in 0..=32 {
                assert_eq!(
                    pack_bits(&x[..len]),
                    word(&|i| if i < len { x[i] } else { F::ZERO })
                );
            }
            let pairs = |a: F, b: F, c: F| a.mul(b).add(a.mul(c)).add(b.mul(c));
            let sigma = |r: usize, s: usize, t: usize, shift: bool| {
                word(&|i| {
                    let a = x[(i + r) % 32];
                    let b = x[(i + s) % 32];
                    let c = if shift && i + t >= 32 {
                        F::ZERO
                    } else {
                        x[(i + t) % 32]
                    };
                    a.add(b)
                        .add(c)
                        .sub(F(2).mul(pairs(a, b, c)))
                        .add(F(4).mul(a.mul(b).mul(c)))
                })
            };
            assert_eq!(sigma_small_0_bits(&x), sigma(7, 18, 3, true));
            assert_eq!(sigma_small_1_bits(&x), sigma(17, 19, 10, true));
            assert_eq!(sigma_big_0_bits(&x), sigma(2, 13, 22, false));
            assert_eq!(sigma_big_1_bits(&x), sigma(6, 11, 25, false));
            let y = core::array::from_fn::<_, 32, _>(|i| x[(i + 5) % 32]);
            let z = core::array::from_fn::<_, 32, _>(|i| x[(i + 19) % 32]);
            assert_eq!(
                choose_word(&x, &y, &z),
                word(&|i| x[i].mul(y[i]).add(F::ONE.sub(x[i]).mul(z[i])))
            );
            assert_eq!(
                majority_word(&x, &y, &z),
                word(&|i| pairs(x[i], y[i], z[i]).sub(F(2).mul(x[i].mul(y[i]).mul(z[i]))))
            );
        }
    }

    #[test]
    fn schedule_and_constants_match_termwise_field_reduction() {
        let max = F::ZERO.sub(F::ONE);
        let first = FIXED_ROUND_SELECTOR_OFFSET;
        let mut fixed = [max; FIXED_ROUND_SELECTOR_OFFSET + 64];
        let mut current = [max; SHA_SCHEDULE_OFFSET + 64];
        for vary in [false, true] {
            if vary {
                for round in 0..64 {
                    fixed[first + round] = max.sub(F(round as u64));
                    current[SHA_SCHEDULE_OFFSET + round] = F(1_u64 << round);
                }
            }
            let selectors = &fixed[first..];
            assert_eq!(
                selector_sum(&fixed, first..first + 64),
                selectors.iter().copied().fold(F::ZERO, F::add)
            );
            let expected_constants = (0..64).fold(F::ZERO, |sum, round| {
                sum.add(selectors[round].mul(F(u64::from(SHA256_ROUND_CONSTANTS_V1[round]))))
            });
            assert_eq!(selected_round_constant(&fixed), expected_constants);
            for lag in [0, 2, 7, 15, 16] {
                let start = if lag == 0 { 0 } else { 16 };
                let expected = (start..64).fold(F::ZERO, |sum, round| {
                    sum.add(selectors[round].mul(current[SHA_SCHEDULE_OFFSET + round - lag]))
                });
                let actual = selected_schedule(&current, &fixed, |round| {
                    (round >= start).then(|| round - lag)
                });
                assert_eq!(actual, expected);
            }
        }
    }
}
