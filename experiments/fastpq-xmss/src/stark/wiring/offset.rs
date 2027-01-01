//! Evaluate a translated prefix of the vote domain at a physical row point.

use super::F;

/// Sum `eq(votes, v) * eq(instance, offset + v)` for `v < width`.
/// The prefix must fit the vote domain and its translation must fit the
/// larger instance domain. Both points use low-bit-first coordinates.
pub(super) fn weight(votes: &[F], instance: &[F], offset: usize, width: usize) -> F {
    if width == 0 {
        return F::ZERO;
    }
    let (low, high) = instance.split_at(votes.len());
    // Each entry sums all low-bit assignments with the same outgoing carry
    // in offset + v and borrow in v - width. Initially both are zero.
    let mut paths = [[F::ONE, F::ZERO], [F::ZERO; 2]];
    let (mut base, mut limit) = (offset, width);
    for (&a, &b) in votes.iter().zip(low) {
        // The four (vote bit, row bit) weights share one multiplication
        // because the zero-bit factors are 1 + a and 1 + b.
        let ab = a * b;
        let factors = [[F::ONE + a + b + ab, b + ab], [a + ab, ab]];
        let mut next = [[F::ZERO; 2]; 2];
        for (carry, pair) in paths.into_iter().enumerate() {
            for (bit, row_weights) in factors.iter().enumerate() {
                let sum = (base & 1) + bit + carry;
                let factor = row_weights[sum & 1];
                for (borrow, value) in pair.into_iter().enumerate() {
                    let below = bit < (limit & 1) + borrow;
                    next[sum >> 1][usize::from(below)] += value * factor;
                }
            }
        }
        paths = next;
        base >>= 1;
        limit >>= 1;
    }

    // A borrow selects the strict prefix. A full-width prefix has one
    // remaining limit bit above the vote domain, so every vote qualifies.
    // The remaining row bits are determined by the final carry alone.
    let mut result = F::ZERO;
    for (carry, [other, below]) in paths.into_iter().enumerate() {
        let mut term = if limit == 1 { other + below } else { below };
        let mut row = base + carry;
        for &b in high {
            term *= if row & 1 == 0 { F::ONE + b } else { b };
            row >>= 1;
        }
        if row == 0 {
            result += term;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use primitives::multilinear::eq_table_serial;

    #[test]
    fn every_small_prefix_and_translation_matches_the_tables() {
        for vote_bits in 0..=5 {
            let votes: Vec<_> = (0..vote_bits).map(|i| F::new(3 + i, 11 + i, 7)).collect();
            let a = eq_table_serial(&votes);
            for extra in 1..=3 {
                let instance: Vec<_> = (0..vote_bits + extra)
                    .map(|i| F::new(19 + i, 2, 31 + i))
                    .collect();
                let b = eq_table_serial(&instance);
                for offset in 0..=b.len() {
                    let mut expected = F::ZERO;
                    assert_eq!(weight(&votes, &instance, offset, 0), expected);
                    for (i, (&x, &y)) in a.iter().zip(&b[offset..]).enumerate() {
                        expected += x * y;
                        assert_eq!(
                            weight(&votes, &instance, offset, i + 1),
                            expected,
                            "vote bits {vote_bits}, extra {extra}, offset {offset}, width {}",
                            i + 1
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn irregular_columns_cross_binary_boundaries_and_end_at_the_last_row() {
        let votes: Vec<_> = (0..13).map(|i| F::new(5, i + 7, i * 19)).collect();
        let instance: Vec<_> = (0..16).map(|i| F::new(3 * i, 17, 57 - i)).collect();
        let a = eq_table_serial(&votes);
        let b = eq_table_serial(&instance);
        for width in [
            0, 1, 21, 31, 32, 33, 336, 1344, 4095, 4096, 4097, 5376, 8191, 8192,
        ] {
            for offset in [
                0,
                1,
                255,
                263,
                5376,
                8191,
                8192,
                8193,
                32767,
                b.len() - width,
            ] {
                let expected: F = a[..width]
                    .iter()
                    .zip(&b[offset..])
                    .map(|(&x, &y)| x * y)
                    .sum();
                assert_eq!(
                    weight(&votes, &instance, offset, width),
                    expected,
                    "offset {offset}, width {width}"
                );
            }
        }
    }

    #[test]
    fn boolean_points_select_only_the_translated_vote_inside_the_prefix() {
        for vote in 0usize..8 {
            let votes =
                std::array::from_fn::<_, 3, _>(
                    |i| {
                        if vote >> i & 1 == 0 { F::ZERO } else { F::ONE }
                    },
                );
            for row in 0usize..32 {
                let instance = std::array::from_fn::<_, 5, _>(|i| {
                    if row >> i & 1 == 0 { F::ZERO } else { F::ONE }
                });
                for (offset, width) in [(0, 8), (7, 5), (15, 8), (23, 7), (29, 3)] {
                    let expected = if vote < width && row == offset + vote {
                        F::ONE
                    } else {
                        F::ZERO
                    };
                    assert_eq!(weight(&votes, &instance, offset, width), expected);
                }
            }
        }
    }
}
