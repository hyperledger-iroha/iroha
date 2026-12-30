//! Shared weighted digit selection and reduction for the 50-bit main and 60-bit special primes.
use super::execution::machine::add;
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};
const WIDTH: usize = 50;

/// Each full pair binds one carry per input bit. An unpaired entry
/// advances to the next level by public zero extension, without a binding.
pub(super) const fn sum_bindings(mut count: usize, mut width: usize) -> usize {
    let mut cost = 0;
    while count > 1 {
        cost += (count / 2) * width;
        count = count.div_ceil(2);
        width += 1;
    }
    cost
}

/// Streaming sum of equal-width, little-endian terms. Each peak holds
/// a complete subtree. Their sizes are the set bits of the term count,
/// largest first. Only logarithmically many partial sums remain live.
pub(super) struct ResidueSum<V: Zeroize> {
    peaks: Vec<Zeroizing<Vec<V>>>,
}

impl<V: Copy + Zeroize> ResidueSum<V> {
    pub(super) fn new() -> Self {
        Self { peaks: Vec::new() }
    }

    /// Every merge retains the top carry. Since each carry is bound, the
    /// sum bits stay at degree at most three for degree-three inputs and
    /// each carry constraint has degree at most six.
    pub(super) fn push<C: ConstraintSystem<Value = V>>(
        &mut self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, V) -> V,
        term: &[V],
    ) {
        let Some(left) = self.peaks.pop_if(|peak| peak.len() == term.len()) else {
            self.peaks.push(Zeroizing::new(term.to_vec()));
            return;
        };
        let mut sum = add(cs, bind, &left, term, false);
        while let Some(left) = self.peaks.pop_if(|peak| peak.len() == sum.len()) {
            sum = add(cs, bind, &left, &sum, false);
        }
        self.peaks.push(sum);
    }

    /// Fold the remaining peaks from smallest to largest. For a nonempty
    /// sum this gives exactly ceil(log2(count)) extra bits.
    pub(super) fn finish<C: ConstraintSystem<Value = V>>(
        mut self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, V) -> V,
    ) -> Zeroizing<Vec<V>> {
        let Some(mut sum) = self.peaks.pop() else {
            return Zeroizing::new(Vec::new());
        };
        while let Some(left) = self.peaks.pop() {
            if sum.len() < left.len() {
                // Allocate before copying so no secret buffer is reallocated.
                let mut padded = Zeroizing::new(vec![cs.bit(false); left.len()]);
                padded[..sum.len()].copy_from_slice(&sum);
                sum = padded;
            }
            debug_assert_eq!(left.len(), sum.len());
            sum = add(cs, bind, &left, &sum, false);
        }
        sum
    }
}

/// Each tail bit binds one subtraction carry per input bit and one selector per residue bit.
pub(super) const fn reduction_bindings(bits: usize) -> usize {
    reduction_cost(bits, WIDTH)
}

pub(super) const fn reduction_cost(bits: usize, width: usize) -> usize {
    (bits - (width - 1)) * (2 * width + 1)
}

/// Reduce little-endian bits modulo a main or special prime from the most significant
/// bit down. After each shift the candidate is below 2q. The carry of
/// candidate + 2^(width + 1) - q selects the subtracted result.
pub(super) fn remainder<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    modulus: u64,
    bits: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let width = modulus.ilog2() as usize + 1;
    let offset = (1_u64 << (width + 1)) - modulus;
    let minus: Vec<_> = (0..=width)
        .map(|i| cs.bit(offset & (1 << i) != 0))
        .collect();
    let mut result = Zeroizing::new(vec![cs.bit(false); width]);
    let mut shifted = Zeroizing::new(vec![cs.bit(false); width + 1]);
    // The high width - 1 bits already
    // form a canonical residue, so only the remaining bits need reduction.
    let (tail, high) = bits.split_at(bits.len() - (width - 1));
    result[..width - 1].copy_from_slice(high);
    for &bit in tail.iter().rev() {
        shifted[0] = bit;
        shifted[1..].copy_from_slice(&result);
        let reduced = add(cs, bind, &shifted, &minus, false);
        for i in 0..width {
            result[i] = bind(
                cs,
                cs.mul_add(
                    reduced[width + 1],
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
pub(super) fn window<C: ConstraintSystem<Field = Gf256>>(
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
    for (i, dst) in term[..=modulus.ilog2() as usize].iter_mut().enumerate() {
        let index = ((low >> i) & 1) | (((high >> i) & 1) << 1) | (((cross >> i) & 1) << 2);
        *dst = table[index as usize];
    }
}

/// One binding makes every selector for a two-bit digit linear.
fn indicators<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bits: &[C::Value],
) -> Zeroizing<[C::Value; 4]> {
    let (a, b) = (bits[0], bits[1]);
    let both = bind(cs, cs.mul(a, b));
    Zeroizing::new([
        cs.add_bit(cs.add(cs.add(a, b), both), true),
        cs.add(a, both),
        cs.add(b, both),
        both,
    ])
}

// For each high digit compute the selected contribution for every subset
// of low digits. Table indices depend only on the public weight and modulus.
fn select<C: ConstraintSystem<Field = Gf256>>(
    cs: &C,
    low: &[C::Value],
    high: &[C::Value],
    weight: u64,
    modulus: u64,
    signed: bool,
    term: &mut [C::Value],
) {
    let size = 4 * high.len();
    let mut table = Zeroizing::new(vec![[cs.bit(false); 16]; high.len()]);
    for (h, row) in table.iter_mut().enumerate() {
        for l in 0..4 {
            let column = 1 << l;
            row[column] = cs.mul(low[l], high[h]);
            for mask in 1..column {
                row[column + mask] = cs.add(row[column], row[mask]);
            }
        }
    }
    let mut residues = [0u64; 64];
    for (d, v) in residues[..size].iter_mut().enumerate() {
        *v = if signed && d >= size / 2 {
            (modulus - ((size - d) as u128 * u128::from(weight) % u128::from(modulus)) as u64)
                % modulus
        } else {
            (d as u128 * u128::from(weight) % u128::from(modulus)) as u64
        };
    }
    // Only the public residue bits decide which subsets to include.
    for (i, dst) in term[..=modulus.ilog2() as usize].iter_mut().enumerate() {
        *dst = cs.bit(false);
        for (row, group) in table.iter().zip(residues[..size].chunks_exact(4)) {
            let mut mask = 0;
            for (l, word) in group.iter().enumerate() {
                mask |= ((word >> i) & 1) << l;
            }
            *dst = cs.add(*dst, row[mask as usize]);
        }
    }
}

/// Select the weighted residue for a four-bit digit. The high nibble
/// of a signed phase represents −8 through 7. An unsigned nibble is 0 through 15.
pub(super) fn nibble<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bits: &[C::Value],
    weight: u64,
    modulus: u64,
    signed: bool,
    term: &mut [C::Value],
) {
    let low = indicators(cs, bind, &bits[..2]);
    let high = indicators(cs, bind, &bits[2..]);
    select(cs, &low[..], &high[..], weight, modulus, signed, term);
}

/// Select a six-bit weighted digit. The three two-bit selectors are
/// linear after binding. Products have degree at most three, so adding
/// two such sum bits and a bound carry requires at most degree six.
pub(super) fn sextet<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bits: &[C::Value],
    weight: u64,
    modulus: u64,
    signed: bool,
    term: &mut [C::Value],
) {
    let low = indicators(cs, bind, &bits[..2]);
    let middle = indicators(cs, bind, &bits[2..4]);
    let upper = indicators(cs, bind, &bits[4..]);
    let high = Zeroizing::new(std::array::from_fn::<_, 16, _>(|i| {
        cs.mul(middle[i % 4], upper[i / 4])
    }));
    select(cs, &low[..], &high[..], weight, modulus, signed, term);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;
    use iroha_fhe::bgv::BgvCandidate;
    const ACCUMULATOR: usize = 63;

    #[test]
    fn balanced_sums_keep_the_high_carry_and_match_the_binding_budget() {
        for (count, width, cost) in [
            (0usize, 50usize, 0),
            (1, 50, 0),
            (2, 50, 50),
            (3, 50, 101),
            (4, 50, 151),
            (9, 60, 487),
            (738, 50, 37_582),
            (738, 60, 44_952),
            (773, 50, 39_369),
            (1_538, 50, 78_384),
            (6_529, 50, 332_924),
        ] {
            assert_eq!(sum_bindings(count, width), cost);
            let mask = (1u128 << width) - 1;
            for maximal in [false, true] {
                let mut trace = Trace::empty(0);
                let mut sum = ResidueSum::new();
                let mut expected = 0u128;
                let mut bindings = 0;
                let mut bind = |_: &mut Trace, bit| {
                    bindings += 1;
                    bit
                };
                for i in 0..count {
                    let value = if maximal { mask } else { mask >> (i % width) };
                    expected += value;
                    let bits: Vec<_> = (0..width).map(|j| value & (1 << j) != 0).collect();
                    sum.push(&mut trace, &mut bind, &bits);
                }
                let result = sum.finish(&mut trace, &mut bind);
                let bits = if count == 0 {
                    0
                } else {
                    width + count.next_power_of_two().ilog2() as usize
                };
                assert_eq!(result.len(), bits);
                assert_eq!(bindings, cost);
                assert_eq!(
                    result
                        .iter()
                        .rev()
                        .fold(0u128, |n, &b| 2 * n + u128::from(b)),
                    expected
                );
            }
        }
    }

    struct Degrees;

    impl ConstraintSystem for Degrees {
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
            unreachable!("all carry constraints pass through the binder")
        }
    }

    #[test]
    fn balanced_sum_of_cubic_terms_binds_at_most_degree_six() {
        let mut sum = ResidueSum::new();
        let mut peak = 0;
        let mut bind = |_: &mut Degrees, degree: u8| {
            peak = peak.max(degree);
            1
        };
        for _ in 0..773 {
            sum.push(&mut Degrees, &mut bind, &[3; 50]);
        }
        let result = sum.finish(&mut Degrees, &mut bind);
        assert_eq!(peak, 6);
        assert!(result.iter().all(|&degree| degree <= 3));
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
    fn reduction_covers_the_full_accumulator_width() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[2];
        for value in [
            0,
            1,
            (1_u128 << 49) - 1,
            1_u128 << 49,
            q as u128 - 1,
            q as u128,
            q as u128 + 1,
            (1_u128 << ACCUMULATOR) - 1,
        ] {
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
    fn all_signed_and_unsigned_sextets_select_canonical_residues() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        let mut trace = Trace::empty(0);
        let mut term = [false; ACCUMULATOR];
        for weight in [0, 1, 123_457, q / 3, q - 1] {
            for signed in [false, true] {
                for digit in 0_i128..64 {
                    let bits: [bool; 6] = std::array::from_fn(|i| digit & (1 << i) != 0);
                    let mut count = 0;
                    sextet(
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
                    assert_eq!(count, 3);
                    let d = if signed && digit >= 32 {
                        digit - 64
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
}
