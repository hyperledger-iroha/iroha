//! Remove residual light spill conditioned on verified neighbour colours.
//! Pool all visible tiles, including predictions in either polarity.

use super::*;

const PATTERNS: usize = 32;
const DIRECTIONS: usize = 4;

#[derive(Default, Clone, Copy)]
struct Group {
    count: i32,
    sum: Scores,
}

impl Group {
    fn add(&mut self, row: &Scores, light: bool) {
        let reference = &weights::EXPECTED[usize::from(light)][peak(row).0];
        self.count += 1;
        for ((sum, &value), &mean) in self.sum.iter_mut().zip(row).zip(reference) {
            *sum += (value - i32::from(mean)).clamp(-3072, 3072);
        }
    }

    fn merge(&mut self, other: &Self) {
        self.count += other.count;
        for (sum, value) in self.sum.iter_mut().zip(other.sum) {
            *sum += value;
        }
    }

    fn mean(&self) -> Scores {
        // At most 298 × 3072 × 256 fits in a signed 32-bit accumulator.
        let n = self.count.max(1);
        self.sum.map(|v| (256 * v) / n)
    }
}

/// Low four bits describe lit neighbours. High four bits describe
/// neighbours with the same polarity as this tile.
fn features(pattern: usize) -> usize {
    let mask = pattern & 15;
    let same = if pattern < 16 { mask ^ 15 } else { mask };
    mask | (same << DIRECTIONS)
}

pub(super) fn adjust(scores: &mut [Scores], context: &impl Fn(usize) -> Option<(bool, u8)>) {
    let mut patterns = [Group::default(); PATTERNS];
    let mut keys = [u8::MAX; KANA_DATA_TILES];
    for (i, row) in scores.iter().enumerate() {
        if let Some((light, mask)) = context(i) {
            keys[i] = (u8::from(light) << DIRECTIONS) | mask;
            patterns[usize::from(keys[i])].add(row, light);
        }
    }

    // Bin once by the 32 possible patterns. Both the eight binary
    // partitions and the final corrections can then work on bins.
    let mut total = Group::default();
    let mut groups = [[Group::default(); 2]; DIRECTIONS * 2];
    for (key, bin) in patterns.iter().enumerate() {
        let bits = features(key);
        total.merge(bin);
        for (k, pair) in groups.iter_mut().enumerate() {
            pair[(bits >> k) & 1].merge(bin);
        }
    }
    let global = total.mean();
    let means = groups.map(|pair| pair.map(|g| g.mean()));
    for (key, bin) in patterns.iter_mut().enumerate() {
        if bin.count == 0 {
            continue;
        }
        let bits = features(key);
        // Reuse the bin for its correction. Agreement with the central
        // tile has twice the weight of absolute neighbour brightness.
        bin.sum.fill(0);
        for (k, pair) in means.iter().enumerate() {
            let weight = if k < DIRECTIONS { 3 } else { 6 };
            for ((v, mean), base) in bin.sum.iter_mut().zip(pair[(bits >> k) & 1]).zip(global) {
                *v += weight * (mean - base);
            }
        }
        bin.sum = bin.sum.map(|v| (v + 512) >> 10);
    }
    for (row, key) in scores.iter_mut().zip(keys) {
        if let Some(bin) = patterns.get(usize::from(key)) {
            for (value, bias) in row.iter_mut().zip(bin.sum) {
                *value -= bias;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_uniform_partitions_leave_the_rows_alone() {
        let rows = [[-4000; GLYPH_COUNT], [0; GLYPH_COUNT], [7000; GLYPH_COUNT]];
        for side in [None, Some((true, 15)), Some((false, 0))] {
            let mut actual = rows;
            adjust(&mut actual, &|i| if i == 1 { None } else { side });
            assert_eq!(actual, rows);
        }
    }

    #[test]
    fn binned_bias_matches_direct_conditional_means_for_every_pattern() {
        let context = |i: usize| (i % 11 != 0).then_some((i & 16 != 0, (i % 16) as u8));
        let mut rows: Vec<Scores> = (0..KANA_DATA_TILES)
            .map(|i| std::array::from_fn(|j| ((i * 829 + j * 1579) % 15001) as i32 - 7500))
            .collect();
        rows[1].fill(0);
        let original = rows.clone();
        adjust(&mut rows, &context);
        // Sum directly over visible tiles, independently of the 32-bin cache.
        for j in 0..GLYPH_COUNT {
            let mut sums = [0_i64; 17];
            let mut counts = [0; 17];
            let groups = |light: bool, mask: u8| {
                std::array::from_fn::<_, 8, _>(|k| {
                    let lit = mask & (1 << (k % 4)) != 0;
                    2 * k + usize::from(if k < 4 { lit } else { lit == light })
                })
            };
            for (i, row) in original.iter().enumerate() {
                let Some((light, mask)) = context(i) else {
                    continue;
                };
                let g = row
                    .iter()
                    .position(|v| v == row.iter().max().unwrap())
                    .unwrap();
                let mean = weights::EXPECTED[usize::from(light)][g][j];
                let error = (row[j] - i32::from(mean)).clamp(-3072, 3072);
                for group in groups(light, mask).into_iter().chain([16]) {
                    counts[group] += 1;
                    sums[group] += i64::from(error);
                }
            }
            let mean = |k: usize| 256 * sums[k] / counts[k];
            for (i, row) in rows.iter().enumerate() {
                let Some((light, mask)) = context(i) else {
                    assert_eq!(*row, original[i]);
                    continue;
                };
                let m = groups(light, mask).map(|k| mean(k) - mean(16));
                let bias = 3 * m[..4].iter().sum::<i64>() + 6 * m[4..].iter().sum::<i64>();
                assert_eq!(
                    i64::from(original[i][j] - row[j]),
                    (bias + 512).div_euclid(1024)
                );
            }
        }
    }
}
