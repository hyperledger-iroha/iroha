//! Exact counts for explicit extension-field FRI answers, granting free source
//! queries, free authentication paths and all possible within-round reuse.
//! This is a format screen for a specified model, not an information bound.
use std::collections::BTreeSet;
use std::{env, fs};

const QUERIES: usize = 22;
const BITS: usize = 17;
const RATE: usize = 6;
const SCALAR: usize = 16;
const ROOT: usize = 32;
const NONCE: usize = 8;
const OPENING: usize = 4649;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Choice {
    cost: usize,
    final_log: usize,
    folds: Vec<usize>,
}

/// bit i partitions an ordered string of k binary folds. Every composition
/// of every k in 0..=degree occurs once, including sending all coefficients.
fn schedule(mask: usize) -> Vec<usize> {
    let mut steps = Vec::new();
    let mut start = 0;
    for bit in 0..BITS {
        if mask & (1 << bit) != 0 {
            steps.push(bit + 1 - start);
            start = bit + 1;
        }
    }
    steps
}

fn profile(degree: usize, indices: &[usize]) -> Vec<usize> {
    assert!((1..=BITS).contains(&degree));
    assert_eq!(indices.len(), QUERIES);
    assert!(indices.iter().all(|&i| i < (1 << (degree + RATE))));
    let n: Vec<_> = (0..=degree)
        .map(|k| {
            indices
                .iter()
                .map(|i| i >> k)
                .collect::<BTreeSet<_>>()
                .len()
        })
        .collect();
    assert_eq!(n[0], QUERIES);
    n
}

fn price(n: &[usize], steps: Vec<usize>, roots: bool) -> Choice {
    let mut start = 0;
    let mut elements = 0;
    for &step in &steps {
        assert!(step > 0);
        // Every touched parent needs a full coset. Previously derived
        // children are already known, including all collisions.
        let end = start + step;
        elements += n[end] * (1 << step) - n[start];
        start = end;
    }
    let final_log = n.len() - 1 - start;
    elements += 1 << final_log;
    let cost = elements * SCALAR + if roots { steps.len() * ROOT + NONCE } else { 0 };
    Choice {
        cost,
        final_log,
        folds: steps,
    }
}
fn optimum(n: &[usize], roots: bool) -> Choice {
    (0..1 << (n.len() - 1))
        .map(|mask| price(n, schedule(mask), roots))
        .min()
        .unwrap()
}

fn report(name: &str, degree: usize, indices: &[usize]) {
    let n = profile(degree, indices);
    let values = optimum(&n, false);
    let framed = optimum(&n, true);
    println!(
        "case={name} bits={degree} schedules={} responses={} with_roots_nonce={} final_log={} folds={:?} ceiling={OPENING} with_roots_minus_ceiling={}",
        1 << degree,
        values.cost,
        framed.cost,
        framed.final_log,
        framed.folds,
        framed.cost as isize - OPENING as isize
    );
}
fn main() {
    for degree in [BITS, 15] {
        // A legal pattern of distinct quartets throughout all fold levels.
        // No proof or transcript is generated here.
        report(
            "distinct",
            degree,
            &(0..QUERIES).map(|i| i << degree).collect::<Vec<_>>(),
        );
    }
    if let Some(path) = env::args().nth(1) {
        let text = fs::read_to_string(path).unwrap();
        let mut records = 0;
        for line in text.lines().filter(|s| s.starts_with("recovered=")) {
            let (_, indices) = line.split_once(" indices=").unwrap();
            let indices = indices
                .split(',')
                .map(|i| i.parse().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(profile(BITS, &indices)[2], QUERIES);
            records += 1;
            report(&format!("signed{records}"), BITS, &indices);
        }
        assert_eq!(records, 8);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_partition_once() {
        for d in 1..=BITS {
            let all = (0..1 << d).map(schedule).collect::<BTreeSet<_>>();
            assert_eq!(all.len(), 1 << d);
            assert!(all.iter().all(|s| s.iter().sum::<usize>() <= d));
        }
    }
    #[test]
    fn optimized_fixed_width_profiles() {
        for (degree, values, total) in [(17, 4736, 5128), (15, 4032, 4360)] {
            let n = profile(
                degree,
                &(0..QUERIES).map(|i| i << degree).collect::<Vec<_>>(),
            );
            assert_eq!(optimum(&n, false).cost, values);
            assert_eq!(optimum(&n, true).cost, total);
            assert_eq!(optimum(&n, true).folds, vec![1; degree - 5]);
        }
    }
    #[test]
    fn derived_child_and_merged_cosets_count_once() {
        let n = profile(17, &(0..QUERIES).map(|i| i * 4).collect::<Vec<_>>());
        assert_eq!(n[2], QUERIES);
        assert_eq!(n[4], 6);
        assert_eq!(
            price(&n, vec![4], false).cost,
            (16 * 6 - 22 + (1 << 13)) * 16
        );
        let distinct = vec![QUERIES; 18];
        assert_eq!(price(&distinct, vec![4, 4, 4], false).cost, 16_352);
        assert_eq!(
            price(&distinct, vec![4, 4, 4], true).cost + QUERIES * 3 * SCALAR + 31680,
            6149 * 8
        );
    }
}
