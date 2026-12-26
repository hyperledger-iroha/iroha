//! Exact proof-size bound shared by the native binary Merkle proof layouts.

/// Largest minimal frontier over all nonempty subsets of at most `limit` leaves.
///
/// With k opened leaves let a_d be the number of occupied nodes at depth d.
/// Missing siblings at level d+1 contribute 2 a_d - a_(d+1). The sum has
/// positive coefficients for all interior counts and a fixed -k at the bottom.
/// All upper bounds a_d <= min(2^d, k) are attained simultaneously by spreading
/// the openings across distinct subtrees as early as possible.
///
/// At the first level of width w >= k this costs w-k siblings. Each lower
/// level costs k. Increasing k cannot decrease the sum while at least one
/// lower level remains (the formula agrees on each power-of-two boundary).
/// Above half the leaves the cost falls to n-k, so cap k at n/2.
pub(crate) fn maximum_len(leaf_count: usize, limit: usize) -> Option<usize> {
    if !leaf_count.is_power_of_two() || limit == 0 || limit > leaf_count {
        return None;
    }
    if leaf_count == 1 {
        return Some(0);
    }
    let k = limit.min(leaf_count / 2);
    let width = k.next_power_of_two();
    let levels = (leaf_count.ilog2() - width.ilog2()) as usize;
    // Frontier nodes cover disjoint nonempty subtrees, so the sum fits even
    // for the largest representable tree. No tree-sized scratch is needed.
    Some(width - k + k * levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy_engines::aggregate_stark as privacy;

    #[test]
    fn bound_matches_all_small_canonical_frontiers() {
        for n in [1, 2, 4, 8, 16] {
            let mut maxima = vec![0; n + 1];
            for mask in 1..(1_u32 << n) {
                let opened = (0..n)
                    .filter(|&index| mask & (1 << index) != 0)
                    .collect::<Vec<_>>();
                let count = privacy::multiproof_frontier_len_v1(n, &opened).unwrap();
                maxima[opened.len()] = maxima[opened.len()].max(count);
            }
            let mut best = 0;
            for (limit, count) in maxima.into_iter().enumerate().skip(1) {
                best = best.max(count);
                assert_eq!(maximum_len(n, limit), Some(best), "n={n} limit={limit}");
                assert_eq!(
                    privacy::maximum_multiproof_frontier_len_v1(n, limit),
                    Ok(best)
                );
            }
        }
    }

    #[test]
    fn rejects_bad_geometry_and_handles_word_sized_trees() {
        for (n, limit) in [(0, 1), (1, 0), (6, 2), (4, 5), (1, usize::MAX)] {
            assert_eq!(maximum_len(n, limit), None);
            assert_eq!(
                privacy::maximum_multiproof_frontier_len_v1(n, limit),
                Err(privacy::AggregateStarkErrorV1::InvalidLayout)
            );
        }
        let n = 1_usize << (usize::BITS - 1);
        assert_eq!(maximum_len(n, 1), Some(usize::BITS as usize - 1));
        for k in [n / 4, n / 4 + 1, n / 2, n / 2 + 1, n] {
            assert_eq!(maximum_len(n, k), Some(n / 2));
        }
    }
}
