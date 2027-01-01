//! Canonical Keccak commitment sizes and their selectors in the virtual row domain.

use primitives::field::F192 as F;

const MIN_ROWS: usize = 1024;
// At most 256 certificates with 21 votes each and 149 populated rows per vote.
const MAX_WRITTEN: usize = 5_376 * 149;

/// Return row counts for one or two consecutive, power-of-two domains.
/// Both parties derive these sizes from the number of written rows. A split
/// saves padding only when the rounded tail is smaller than the first half.
/// Each domain has at least 1,024 rows and covers at least 1/512 of the
/// virtual domain, so its selector fixes at most nine high coordinates.
pub(super) fn plan(written: usize) -> Vec<usize> {
    assert!((1..=MAX_WRITTEN).contains(&written));
    if written <= MIN_ROWS {
        return vec![MIN_ROWS];
    }
    let size = written.next_power_of_two();
    if written == size {
        return vec![size];
    }
    let first = size / 2;
    let tail = (written - first)
        .next_power_of_two()
        .max(MIN_ROWS)
        .max(size / 512);
    if tail >= first {
        vec![size]
    } else {
        vec![first, tail]
    }
}

/// Multilinear indicator for the aligned interval starting at `start` with
/// `2^log` rows. The low coordinates vary freely within that interval.
pub(super) fn selector(point: &[F], start: usize, log: usize) -> F {
    assert!(log <= point.len() && point.len() < usize::BITS as usize);
    assert!(start < 1usize << point.len() && start.is_multiple_of(1usize << log));
    point[log..]
        .iter()
        .enumerate()
        .map(|(i, &r)| {
            if start >> (log + i) & 1 == 0 {
                F::ONE + r
            } else {
                r
            }
        })
        .product()
}

#[cfg(test)]
mod tests {
    use super::*;
    use primitives::multilinear::eq_table_serial;

    #[test]
    fn exact_boundaries_choose_the_smaller_tail_only_when_useful() {
        assert_eq!(plan(1), [1024]);
        assert_eq!(plan(1024), [1024]);
        assert_eq!(plan(1025), [2048]);
        assert_eq!(plan(2048), [2048]);
        assert_eq!(plan(2049), [2048, 1024]);
        assert_eq!(plan(3072), [2048, 1024]);
        assert_eq!(plan(3073), [4096]);
        assert_eq!(plan(4096), [4096]);
        assert_eq!(plan(5120), [4096, 1024]);
        assert_eq!(plan(5121), [4096, 2048]);
        // The relative floor first exceeds the absolute minimum here.
        assert_eq!(plan(524_288), [524_288]);
        assert_eq!(plan(524_289), [524_288, 2048]);
        assert_eq!(plan(526_336), [524_288, 2048]);
        assert_eq!(plan(526_337), [524_288, 4096]);
        assert_eq!(plan(786_432), [524_288, 262_144]);
        assert_eq!(plan(786_433), [1_048_576]);
        assert_eq!(plan(MAX_WRITTEN), [1_048_576]);
    }

    #[test]
    fn every_supported_row_count_has_a_canonical_aligned_cover() {
        for written in 1..=MAX_WRITTEN {
            let size = written.next_power_of_two().max(MIN_ROWS);
            let floor = MIN_ROWS.max(size / 512);
            match *plan(written).as_slice() {
                [single] => {
                    assert_eq!(single, size);
                    assert!(size <= 2 * MIN_ROWS || written > 3 * size / 4);
                }
                [first, tail] => {
                    assert_eq!(first, size / 2);
                    assert!(tail.is_power_of_two() && (floor..first).contains(&tail));
                    assert!(first.is_multiple_of(tail));
                    assert!(first < written && written <= first + tail);
                    assert!(tail == floor || first + tail / 2 < written);
                }
                _ => panic!("invalid domain count"),
            }
        }
    }

    #[test]
    fn selectors_factor_every_aligned_interval_of_the_equality_table() {
        for seed in [2, 7, 41] {
            for bits in 0..=8 {
                let point: Vec<_> = (0..bits)
                    .map(|i| F::new(seed + i as u64, 3 * seed, 13 + i as u64))
                    .collect();
                let table = eq_table_serial(&point);
                for log in 0..=bits {
                    let local = eq_table_serial(&point[..log]);
                    for (index, interval) in table.chunks_exact(local.len()).enumerate() {
                        let scale = selector(&point, index << log, log);
                        assert_eq!(scale, interval.iter().copied().sum::<F>());
                        for (&full, &low) in interval.iter().zip(&local) {
                            assert_eq!(full, scale * low);
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[should_panic]
    fn too_many_rows_are_rejected_before_rounding() {
        let _ = plan(usize::MAX);
    }

    #[test]
    #[should_panic]
    fn misaligned_interval_is_rejected() {
        let _ = selector(&[F::ONE; 4], 6, 2);
    }
}
