//! Resolve a short list of ambiguous glyph differences with the binary image
//! of the existing K code. Whitening is an XOR offset. Each possible change
//! therefore has a fixed syndrome independent of the other glyphs.
use super::*;
use crate::rs::{gf_exp, gf_mul};

// Six more independent moves leave 26 bits for the residual join.
// Bound reconstruction separately from the number of table lookups.
const BASIS: usize = 230;
const JOIN_LIMIT: usize = 32;
const EXTRAS: usize = 512;
const TRIPLE_PREFIX: usize = 320;
const THIRD_LIMIT: usize = 384;
const PAIR_CAPACITY: usize = 13_776;
const LIMIT: usize = BASIS + EXTRAS;
const MAX_GAP: i32 = 6144;

#[derive(Clone, Copy)]
struct Change {
    byte: usize,
    delta: u8,
}

type Word = [u8; KANA_GLYPH_WORD];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ranking {
    Optical,
    Recalibrated,
    Spatial,
    Spill,
}

impl Ranking {
    /// First indices to insert when the second index is `j`. Later
    /// rankings spend the same pair budget on different combinations.
    /// Spatial correction can move a cluster of plausible changes down
    /// the list, so reserve a second window for pairs within that group.
    fn first_indices(self, j: usize) -> std::ops::Range<usize> {
        match self {
            Self::Optical if j < 192 => 0..j.min(96),
            Self::Spatial if j < 160 => 0..j.min(104),
            Self::Spatial if j < 192 => 0..16,
            Self::Spatial if j < 256 => 192..j,
            Self::Recalibrated if j < 160 => 0..j.min(128),
            Self::Recalibrated if j < 192 => 0..48,
            // Taper the last pass more gradually to include pairs with
            // one strong candidate and one farther down the list.
            Self::Spill if j < 152 => 0..j.min(128),
            Self::Spill if j < 176 => 0..80,
            Self::Spill if j < 192 => 0..40,
            _ => 0..0,
        }
    }
}

/// Fixed-point multiplier for ordering only. Close optical alternatives
/// with the same gap have different reliability on light and dark tiles.
/// After spill correction a weak, nearly flat response surrounded by the
/// same colour gives little evidence against the other glyphs.
fn gap_scale(
    ranking: Ranking,
    row: &Scores,
    best: usize,
    margin: i32,
    context: impl FnOnce() -> Option<(bool, u8)>,
) -> i32 {
    match ranking {
        Ranking::Optical if (1..1024).contains(&margin) => match context() {
            Some((true, _)) => 61,
            Some((false, _)) => 67,
            None => 64,
        },
        Ranking::Spill if row[best] < 6144 => {
            let Some((light, mask)) = context() else {
                return 64;
            };
            if row[best] < 4096
                && mask == (if light { 15 } else { 0 })
                && row.iter().filter(|&&v| v > 0).count() >= 12
            {
                return 40;
            }
            // With light on both sides, near-tied alternatives behind a
            // moderate peak can indicate blurred strokes. Count the winner
            // and two competitors within 31 units of the runner-up.
            if mask & 3 == 3 && (1024..1536).contains(&margin) {
                let runner = row[best] - margin;
                if row.iter().filter(|&&v| v > runner - 32).nth(2).is_some() {
                    return 48;
                }
            }
            64
        }
        _ => 64,
    }
}

/// On the spatial pass, compare support on either side of an XOR change.
/// Applying best -> glyph also maps k -> mate. Compare the two pairs
/// (best, k) and (glyph, mate) when k >= glyph >= mate by score.
/// Use only the strongest imbalance so correlated alternatives cannot
/// accumulate. This moves a bucket by at most 80 without changing scores.
fn spatial_gap(row: &Scores, best: usize, glyph: usize, gap: i32) -> i32 {
    const WINDOW: i32 = 320;
    if gap == 0 {
        return 0;
    }
    let delta = best ^ glyph;
    let mut gain: i32 = 0;
    for (k, &value) in row.iter().enumerate() {
        if k == best || k == glyph || value < row[glyph] {
            continue;
        }
        let distance = row[glyph] - row[delta ^ k];
        if distance >= 0 {
            let support = (WINDOW - distance).max(0) - (WINDOW - (row[best] - value)).max(0);
            if support.abs() > gain.abs() {
                gain = support;
            }
        }
    }
    (gap - gain / 4).clamp(1, MAX_GAP - 1)
}

/// A nibble has at most four independent differences. Include cheaper
/// differences first, even when several belong to the same tile.
fn alternatives(
    scores: &[Scores],
    ranking: Ranking,
    context: &impl Fn(usize) -> Option<(bool, u8)>,
) -> (Word, Vec<Change>) {
    let mut word = [0; KANA_GLYPH_WORD];
    // Bucket by the bounded integer gap. Reverse insertion keeps the
    // tile and glyph tie-breaks without sorting thousands of tuples.
    const END: u16 = u16::MAX;
    let mut head = vec![END; MAX_GAP as usize];
    let mut next = vec![END; KANA_DATA_TILES * GLYPH_COUNT];
    for (i, row) in scores.iter().enumerate().rev() {
        // A missing tile has all-zero scores, so all four bits are free.
        let (best, margin) = peak(row);
        let scale = gap_scale(ranking, row, best, margin, || context(i));
        word[i / 2] |= (best as u8) << (4 - 4 * (i % 2));
        for (glyph, &value) in row.iter().enumerate().rev() {
            let gap = row[best] - value;
            if gap < MAX_GAP && glyph != best {
                // Test eligibility before rounding and never promote a positive
                // gap into the bucket reserved for ties and missing tiles.
                let rank = if ranking == Ranking::Spatial {
                    spatial_gap(row, best, glyph, gap)
                } else {
                    ((gap * scale + 32) >> 6).min(MAX_GAP - 1)
                };
                let index = i * GLYPH_COUNT + glyph;
                next[index] = std::mem::replace(&mut head[rank as usize], index as u16);
            }
        }
    }
    let mut span = [1u16; KANA_DATA_TILES];
    let mut changes = Vec::with_capacity(LIMIT);
    for mut link in head {
        while link != END {
            let index = usize::from(link);
            link = next[index];
            let i = index / GLYPH_COUNT;
            let shift = 4 - 4 * (i % 2);
            let d = (index as u8 ^ (word[i / 2] >> shift)) & 15;
            let mut bits = span[i];
            if bits & (1 << d) != 0 {
                continue;
            }
            while bits != 0 {
                span[i] |= 1 << (bits.trailing_zeros() ^ u32::from(d));
                bits &= bits - 1;
            }
            changes.push(Change {
                byte: i / 2,
                delta: d << shift,
            });
            if changes.len() == LIMIT {
                return (word, changes);
            }
        }
    }
    (word, changes)
}

// Two halves keep both the syndrome and its witness in vector-sized chunks.
type Bits = [u128; 2];

/// Columns for roots 0..31. The last root is reserved for verification.
fn syndrome(byte: usize, mut value: u8) -> Bits {
    static COLUMNS: OnceLock<Vec<Bits>> = OnceLock::new();
    let columns = COLUMNS.get_or_init(|| {
        (0..KANA_GLYPH_WORD * 8)
            .map(|i| {
                let power = KANA_GLYPH_WORD - 1 - i / 8;
                std::array::from_fn(|half| {
                    u128::from_le_bytes(std::array::from_fn(|j| {
                        gf_mul(1 << (i % 8), gf_exp(power * (16 * half + j)))
                    }))
                })
            })
            .collect()
    });
    let mut s = [0; 2];
    while value != 0 {
        let col = columns[byte * 8 + value.trailing_zeros() as usize];
        s[0] ^= col[0];
        s[1] ^= col[1];
        value &= value - 1;
    }
    s
}

#[derive(Clone, Copy, Default)]
struct Column {
    residual: Bits,
    selected: Bits,
}

impl Column {
    fn xor(&mut self, other: &Self) {
        for i in 0..2 {
            self.residual[i] ^= other.residual[i];
            self.selected[i] ^= other.selected[i];
        }
    }
}

/// Project onto the non-pivot bits. Including the witness in each XOR
/// lets us reconstruct the word once, after an exact residual match.
fn reduce(mut column: Column, pivots: &[Column], used: Bits) -> Column {
    for (half, mask) in used.into_iter().enumerate() {
        loop {
            let bits = column.residual[half] & mask;
            if bits == 0 {
                break;
            }
            column.xor(&pivots[128 * half + bits.trailing_zeros() as usize]);
        }
    }
    column
}

const BUCKETS: usize = 4096;

/// Fold the residual for indexing only. Even when several columns land
/// in one bucket, only an exact match of all non-pivot bits can pass.
fn folded([a, b]: Bits) -> usize {
    let x = a ^ b;
    let x = x ^ (x >> 64);
    let x = x ^ (x >> 32);
    (x ^ (x >> 16)) as usize
}

fn bucket(bits: Bits) -> usize {
    folded(bits) & (BUCKETS - 1)
}

struct Residuals {
    heads: [u16; BUCKETS],
    previous: [u16; EXTRAS],
    columns: Vec<Column>,
}

impl Residuals {
    fn new() -> Self {
        Self {
            heads: [0; BUCKETS],
            previous: [0; EXTRAS],
            columns: Vec::with_capacity(EXTRAS),
        }
    }

    fn push(&mut self, col: Column) {
        let head = &mut self.heads[bucket(col.residual)];
        let j = self.columns.len();
        self.previous[j] = *head;
        *head = (j + 1) as u16;
        self.columns.push(col);
    }

    /// Links are one-based, newest first. Walk back to the earliest
    /// qualifying move so equal residuals retain their score order.
    fn find(&self, need: Bits, start: usize) -> Option<usize> {
        let mut link = usize::from(self.heads[bucket(need)]);
        let mut found = None;
        while link > start {
            let index = link - 1;
            if self.columns[index].residual == need {
                found = Some(index);
            }
            link = usize::from(self.previous[index]);
        }
        found
    }

    /// Resolve i < j < k. Only the first two indices must
    /// fit in the prefix, giving at most 51,040 lookups.
    fn triples(&self, target: Bits, visit: &mut impl FnMut(&[usize]) -> bool) -> bool {
        for j in 1..self.columns.len().min(TRIPLE_PREFIX) {
            let [a, b] = self.columns[j].residual;
            let partial = [target[0] ^ a, target[1] ^ b];
            for i in 0..j {
                let [c, d] = self.columns[i].residual;
                let need = [partial[0] ^ c, partial[1] ^ d];
                let mut start = j + 1;
                while let Some(k) = self.find(need, start) {
                    if visit(&[i, j, k]) {
                        return true;
                    }
                    start = k + 1;
                }
            }
        }
        false
    }

    /// Join pairs of reduced columns without building a table of every pair.
    /// At k, only pairs i < j < k are present. Newest first breaks ties by
    /// decreasing j, then decreasing i. The last index can use the full list.
    fn quadruples(&self, target: Bits, ranking: Ranking, visit: &mut impl FnMut(&[usize]) -> bool) {
        let n = self.columns.len();
        if n < 4 {
            return;
        }
        const MASK: usize = (1 << 15) - 1;
        const { assert!(PAIR_CAPACITY < u16::MAX as usize) };
        let mut heads = vec![0u16; MASK + 1];
        let mut pairs = Vec::with_capacity(PAIR_CAPACITY);
        let keys: Vec<_> = self
            .columns
            .iter()
            .map(|c| folded(c.residual) & MASK)
            .collect();
        let wanted = folded(target) & MASK;
        for k in 2..(n - 1).min(THIRD_LIMIT) {
            let j = k - 1;
            for i in ranking.first_indices(j) {
                let head = &mut heads[keys[i] ^ keys[j]];
                pairs.push((i as u8, j as u8, *head));
                *head = pairs.len() as u16;
            }
            let need = wanted ^ keys[k];
            for (l, &key) in keys.iter().enumerate().skip(k + 1) {
                let mut link = heads[need ^ key];
                while link != 0 {
                    let (a, b, prev) = pairs[usize::from(link) - 1];
                    let indices = [usize::from(a), usize::from(b), k, l];
                    if (0..2).all(|h| {
                        indices
                            .iter()
                            .fold(target[h], |r, &q| r ^ self.columns[q].residual[h])
                            == 0
                    }) && visit(&indices)
                    {
                        return;
                    }
                    link = prev;
                }
            }
        }
    }

    /// Only exact residual matches consume a slot. Triples come first.
    fn joins(&self, target: Bits, ranking: Ranking, mut accept: impl FnMut(&[usize]) -> bool) {
        let mut remaining = JOIN_LIMIT;
        let mut visit = |indices: &[usize]| {
            remaining -= 1;
            accept(indices) || remaining == 0
        };
        if !self.triples(target, &mut visit) {
            self.quadruples(target, ranking, &mut visit);
        }
    }
}

#[derive(Debug, PartialEq)]
enum Failure {
    Dependent,
    Exhausted,
}

fn apply_basis(word: &mut Word, basis: &[Change], selected: Bits) {
    for (half, mut bits) in selected.into_iter().enumerate() {
        while bits != 0 {
            let c = basis[128 * half + bits.trailing_zeros() as usize];
            word[c.byte] ^= c.delta;
            bits &= bits - 1;
        }
    }
}

fn solve(
    target: Bits,
    ranking: Ranking,
    changes: &[Change],
    word: &mut Word,
    scores: &[Scores],
) -> Result<(), Failure> {
    let (basis, extra) = changes.split_at(BASIS.min(changes.len()));
    let mut pivots = vec![Column::default(); 256];
    let mut used = [0; 2];
    for (i, c) in basis.iter().enumerate() {
        let mut col = Column {
            residual: syndrome(c.byte, c.delta),
            selected: [0; 2],
        };
        col.selected[i / 128] = 1 << (i % 128);
        let col = reduce(col, &pivots, used);
        let half = col
            .residual
            .iter()
            .position(|&bits| bits != 0)
            .ok_or(Failure::Dependent)?;
        let bit = col.residual[half].trailing_zeros() as usize;
        used[half] |= 1 << bit;
        pivots[128 * half + bit] = col;
    }
    let mut rhs = reduce(
        Column {
            residual: target,
            selected: [0; 2],
        },
        &pivots,
        used,
    );
    if rhs.residual != [0; 2] {
        // Check each single before its pairs. Only then use the same
        // reduced columns for triples and the bounded pair join.
        let mut previous = Residuals::new();
        for c in extra {
            let col = reduce(
                Column {
                    residual: syndrome(c.byte, c.delta),
                    selected: [0; 2],
                },
                &pivots,
                used,
            );
            let mut need = rhs;
            need.xor(&col);
            if need.residual != [0; 2] {
                let Some(i) = previous.find(need.residual, 0) else {
                    previous.push(col);
                    continue;
                };
                need.xor(&previous.columns[i]);
                word[extra[i].byte] ^= extra[i].delta;
            }
            word[c.byte] ^= c.delta;
            rhs = need;
            break;
        }
        if rhs.residual != [0; 2] {
            // A residual collision often implies many implausible pivot
            // changes. Score the reconstructed glyphs before retiring this
            // ranking. No independent check is used to choose among them.
            let hard = *word;
            let mut found = false;
            previous.joins(rhs.residual, ranking, |indices| {
                let mut candidate = hard;
                let mut witness = rhs;
                for &i in indices {
                    let c = extra[i];
                    candidate[c.byte] ^= c.delta;
                    witness.xor(&previous.columns[i]);
                }
                debug_assert_eq!(witness.residual, [0; 2]);
                apply_basis(&mut candidate, basis, witness.selected);
                let accept = plausible(scores, &hard, &candidate);
                if !found || accept {
                    *word = candidate;
                    found = true;
                }
                accept
            });
            return if found {
                Ok(())
            } else {
                Err(Failure::Exhausted)
            };
        }
    }
    apply_basis(word, basis, rhs.selected);
    Ok(())
}

fn candidate(
    scores: &[Scores],
    lane: KanaLane,
    ranking: Ranking,
    context: &impl Fn(usize) -> Option<(bool, u8)>,
) -> Result<(Word, Word), Failure> {
    let (hard, changes) = alternatives(scores, ranking, context);
    let mut target = [0; 2];
    for (i, (&byte, mask)) in hard.iter().zip(lane.whitening()).enumerate() {
        let s = syndrome(i, byte ^ mask);
        target[0] ^= s[0];
        target[1] ^= s[1];
    }
    let mut word = hard;
    solve(target, ranking, &changes, &mut word, scores)?;
    Ok((hard, word))
}

/// Re-estimate glyph likelihoods for a strongly blurred band. Keep all
/// sixteen optical scores, including close competitors. Missing tiles
/// must stay neutral even when the table has a nonzero intercept.
pub(super) fn recalibrate(row: Scores, table: &[Row; GLYPH_COUNT + 1]) -> Scores {
    let mut sums = [128; GLYPH_COUNT];
    for (value, weights) in row.into_iter().zip(table) {
        accumulate(&mut sums, value, weights);
    }
    std::array::from_fn(|i| (sums[i] >> 8) + i32::from(table[GLYPH_COUNT][i]))
}

/// A solution for 32 roots can still be a chance match. Measure the cost
/// of the actual glyph substitutions, including combined bit differences.
fn plausible(scores: &[Scores], hard: &Word, word: &Word) -> bool {
    let mut cost = 0;
    for (i, row) in scores.iter().enumerate() {
        let shift = 4 - 4 * (i % 2);
        let nibble = |bytes: &Word| usize::from((bytes[i / 2] >> shift) & 15);
        cost += row[nibble(hard)] - row[nibble(word)];
        if cost >= 65_536 {
            return false;
        }
    }
    true
}

/// Keep the first high-cost solution in reserve. Prefer a low-cost one
/// from the same camera samples before spending the single verification.
pub(super) fn recover(
    scores: &mut [Scores],
    lane: KanaLane,
    header: LaneHeader,
    context: impl Fn(usize) -> Option<(bool, u8)>,
) -> Option<KanaResult> {
    let mut selected = None;
    for ranking in [
        Ranking::Optical,
        Ranking::Recalibrated,
        Ranking::Spatial,
        Ranking::Spill,
    ] {
        match ranking {
            Ranking::Optical => {}
            Ranking::Recalibrated => {
                for (i, row) in scores.iter_mut().enumerate() {
                    if let Some((light, _)) = context(i) {
                        *row = recalibrate(*row, &weights::RECALIBRATED[usize::from(light)]);
                    }
                }
            }
            Ranking::Spatial => {
                spatial::adjust(scores, lane.band, &|i| context(i).map(|(light, _)| light))
            }
            Ranking::Spill => spill::adjust(scores, &context),
        }
        match candidate(scores, lane, ranking, &context) {
            Ok((hard, word)) if plausible(scores, &hard, &word) => {
                selected = Some((hard, word));
                break;
            }
            Ok(pair) => {
                selected.get_or_insert(pair);
            }
            Err(Failure::Dependent) => break,
            Err(Failure::Exhausted) => {}
        }
    }
    let (hard, word) = selected?;
    // The search has no access to the CRC. Require an exact RS word
    // (all 33 roots) and the verified polarity lane's exact frame.
    let mut result = checked_kana(lane, header.tag, &[header.frame], &word, &[])?;
    if result.result.corrected != 0 {
        return None;
    }
    result.result.corrected = hard.iter().zip(&word).filter(|(a, b)| a != b).count();
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        decode::{DecodeOptions, decode},
        stream::StreamEncoder,
    };

    #[test]
    fn solve_rejects_dependent_columns_and_inconsistent_residuals() {
        let c = Change {
            byte: 148,
            delta: 0x91,
        };
        assert_eq!(
            syndrome(c.byte, c.delta),
            [u128::from_le_bytes([0x91; 16]); 2]
        );
        let mut word = [0; KANA_GLYPH_WORD];
        assert_eq!(
            solve([0; 2], Ranking::Optical, &[c, c], &mut word, &[]),
            Err(Failure::Dependent)
        );
        assert_eq!(
            solve(syndrome(0, 1), Ranking::Optical, &[c], &mut word, &[]),
            Err(Failure::Exhausted)
        );
        assert_eq!(word, [0; KANA_GLYPH_WORD]);
    }

    #[test]
    fn residual_collisions_and_repeated_keys_keep_the_first_eligible_index() {
        let mut index = Residuals::new();
        let a = [1, 0];
        let b = [0, 1];
        assert_eq!(bucket(a), bucket(b));
        for residual in [a, b, a, b] {
            index.push(Column {
                residual,
                ..Column::default()
            });
        }
        assert_eq!(index.find(a, 0), Some(0));
        assert_eq!(index.find(b, 0), Some(1));
        assert_eq!(index.find(b, 2), Some(3));
        assert_eq!(index.find(a, 3), None);
        assert_eq!(index.find([2, 3], 0), None);
    }

    fn first_triple(index: &Residuals, target: Bits) -> Option<Vec<usize>> {
        let mut result = None;
        index.triples(target, &mut |indices| {
            result = Some(indices.to_vec());
            true
        });
        result
    }

    fn first_quad(index: &Residuals, target: Bits) -> Option<Vec<usize>> {
        let mut result = None;
        index.quadruples(target, Ranking::Optical, &mut |indices| {
            result = Some(indices.to_vec());
            true
        });
        result
    }

    #[test]
    fn triple_uses_distinct_indices_and_bounds_only_the_first_pair() {
        let mut index = Residuals::new();
        for i in 0..EXTRAS {
            let key = match i {
                0 => 1,
                1 | 2 => 2,
                TRIPLE_PREFIX => 4,
                _ if i == EXTRAS - 1 => 8,
                _ => 16,
            };
            index.push(Column {
                residual: [0, key],
                ..Column::default()
            });
        }
        assert_eq!(first_triple(&index, [0, 11]), Some(vec![0, 1, EXTRAS - 1]));
        // This sum would have to use two moves outside the prefix.
        assert_eq!(first_triple(&index, [0, 13]), None);
        let mut tiny = Residuals::new();
        for _ in 0..2 {
            tiny.push(Column::default());
        }
        assert_eq!(first_triple(&tiny, [0, 0]), None);
    }

    #[test]
    fn pair_windows_keep_the_index_bounded_and_the_indices_distinct() {
        for (ranking, expected) in [
            (Ranking::Optical, 13_776),
            (Ranking::Recalibrated, 13_760),
            (Ranking::Spatial, 13_708),
            (Ranking::Spill, 13_760),
        ] {
            let mut count = 0;
            for j in 0..THIRD_LIMIT {
                for i in ranking.first_indices(j) {
                    assert!(i < j && u8::try_from(j).is_ok());
                    count += 1;
                }
            }
            assert_eq!(count, expected);
            assert!(count <= PAIR_CAPACITY);
        }
        assert_eq!(Ranking::Recalibrated.first_indices(159), 0..128);
        assert_eq!(Ranking::Recalibrated.first_indices(160), 0..48);
        assert_eq!(Ranking::Recalibrated.first_indices(191), 0..48);
        assert!(Ranking::Recalibrated.first_indices(192).is_empty());
        assert_eq!(Ranking::Spill.first_indices(151), 0..128);
        assert_eq!(Ranking::Spill.first_indices(152), 0..80);
        assert_eq!(Ranking::Spill.first_indices(175), 0..80);
        assert_eq!(Ranking::Spill.first_indices(176), 0..40);
        assert_eq!(Ranking::Spill.first_indices(191), 0..40);
        assert!(Ranking::Spill.first_indices(192).is_empty());
        assert_eq!(Ranking::Spatial.first_indices(159), 0..104);
        assert_eq!(Ranking::Spatial.first_indices(160), 0..16);
        assert_eq!(Ranking::Spatial.first_indices(191), 0..16);
        assert!(Ranking::Spatial.first_indices(192).is_empty());
        assert_eq!(Ranking::Spatial.first_indices(193), 192..193);
        assert_eq!(Ranking::Spatial.first_indices(255), 192..255);
        assert!(Ranking::Spatial.first_indices(256).is_empty());
    }

    #[test]
    fn later_pair_windows_resolve_separated_and_clustered_changes() {
        for (rank, indices) in [
            (Ranking::Recalibrated, [127, 130, 197, 203]),
            (Ranking::Spatial, [0, 177, 192, 207]),
            (Ranking::Spatial, [204, 252, 296, 447]),
            (Ranking::Spill, [7, 165, 184, 214]),
            (Ranking::Spill, [64, 164, 202, 285]),
        ] {
            let mut index = Residuals::new();
            for i in 0..=indices[3] {
                // One distinct bit per required index, no shorter solution.
                let bits = indices.iter().position(|&n| n == i).map_or(0, |b| 1 << b);
                index.push(Column {
                    residual: [bits, 0],
                    ..Column::default()
                });
            }
            let mut hits = Vec::new();
            index.joins([15, 0], rank, |hit| {
                hits.push(hit.to_vec());
                false
            });
            assert_eq!(hits, [indices]);
        }
    }

    #[test]
    fn pair_join_respects_each_prefix_and_compares_full_residuals() {
        let [a, b, c] = [96, 192, THIRD_LIMIT];
        let mut index = Residuals::new();
        for i in 0..EXTRAS {
            let residual = match i {
                n if n == a - 1 => [1, 0],
                n if n == b - 1 => [0, 1], // Same bucket as [1,0].
                n if n == c - 1 => [4, 0],
                n if n == EXTRAS - 1 => [8, 0],
                n if n == a => [16, 0],
                n if n == b => [32, 0],
                n if n == c => [64, 0],
                _ => [128, 0],
            };
            index.push(Column {
                residual,
                ..Column::default()
            });
        }
        assert_eq!(
            first_quad(&index, [13, 1]),
            Some(vec![a - 1, b - 1, c - 1, EXTRAS - 1])
        );
        assert_eq!(first_quad(&index, [28, 1]), None);
        assert_eq!(first_quad(&index, [45, 0]), None);
        assert_eq!(first_quad(&index, [73, 1]), None);
        assert_eq!(first_quad(&Residuals::new(), [0; 2]), None);
    }

    #[test]
    fn optical_and_spill_keys_preserve_eligibility_and_exact_ties() {
        let mut row = [-MAX_GAP; GLYPH_COUNT];
        row[0] = 0;
        row[1] = -1023;
        row[2] = 1 - MAX_GAP;
        let scale =
            |margin, light| gap_scale(Ranking::Optical, &row, 0, margin, || Some((light, 0)));
        assert_eq!(scale(0, false), 64);
        assert_eq!(scale(1, true), 61);
        assert_eq!(scale(1023, false), 67);
        assert_eq!(scale(1024, true), 64);
        let (hard, moves) = alternatives(&[row, row], Ranking::Optical, &|i| Some((i == 1, 0)));
        assert_eq!(hard[0], 0);
        // Light before dark, even though the dark tile came first. The
        // largest eligible dark gap saturates and 6144 stays excluded.
        assert_eq!(
            moves.iter().map(|m| m.delta).collect::<Vec<_>>(),
            [1, 16, 2, 32]
        );

        let spill = |scores: &Scores, light, mask| {
            gap_scale(Ranking::Spill, scores, 0, 1, || Some((light, mask)))
        };
        row.fill(0);
        row[..12].fill(4094);
        row[0] = 4095;
        assert_eq!(spill(&row, false, 0), 40);
        assert_eq!(spill(&row, true, 15), 40);
        assert_eq!(spill(&row, true, 14), 64);
        assert_eq!(spill(&row, false, 15), 64);
        row[0] = 4096;
        assert_eq!(spill(&row, true, 15), 64);
        row[0] = 4095;
        row[11] = 0;
        assert_eq!(spill(&row, true, 15), 64);
    }

    #[test]
    fn spill_reorders_near_tied_competitors_only_between_light_neighbours() {
        let scale = |high, margin, separation, mask| {
            let mut scores = [0; GLYPH_COUNT];
            scores[8] = high;
            scores[13] = high - margin;
            scores[1] = high - margin - separation;
            let (best, gap) = peak(&scores);
            gap_scale(Ranking::Spill, &scores, best, gap, || Some((false, mask)))
        };
        assert_eq!(scale(6143, 1024, 31, 3), 48);
        assert_eq!(scale(6143, 1535, 0, 15), 48);
        assert_eq!(scale(6144, 1024, 31, 3), 64);
        assert_eq!(scale(6143, 1023, 31, 3), 64);
        assert_eq!(scale(6143, 1536, 31, 3), 64);
        assert_eq!(scale(6143, 1024, 32, 3), 64);
        for mask in [1, 2, 12] {
            assert_eq!(scale(6143, 1024, 31, mask), 64);
        }
        let mut scores = [2048; GLYPH_COUNT];
        scores[0] = 3072;
        let spill = |context| gap_scale(Ranking::Spill, &scores, 0, 1024, || context);
        assert_eq!(spill(Some((true, 15))), 40);
        assert_eq!(spill(Some((true, 3))), 48);
        assert_eq!(spill(None), 64);
    }

    #[test]
    fn spatial_ranking_uses_one_strongest_pair_and_preserves_raw_cutoffs() {
        let mut row = [-MAX_GAP; GLYPH_COUNT];
        row[8] = 0;
        row[9] = -500;
        // The 8 -> 9 change takes 10 -> 11 or 12 -> 13 too. Equal
        // support in opposite directions keeps the first pair (+319).
        row[10] = -350;
        row[11] = -501;
        row[12] = -1;
        assert_eq!(spatial_gap(&row, 8, 9, 500), 421);
        row[11] = -502;
        assert_eq!(spatial_gap(&row, 8, 9, 500), 579);
        row[11] = -499; // A stronger mate cannot promote the weaker glyph.
        row[12] = -400;
        assert_eq!(spatial_gap(&row, 8, 9, 500), 500);
        assert_eq!(spatial_gap(&[0; GLYPH_COUNT], 0, 1, 0), 0);

        // Even if 8 -> 9 would benefit from a second pair at the cutoff,
        // it must stay excluded. A demoted eligible move stays in range.
        row[9] = -MAX_GAP;
        row[11] = -MAX_GAP;
        let (hard, moves) = alternatives(&[row], Ranking::Spatial, &|_| None);
        assert_eq!(hard[0], 0x80);
        assert_eq!(
            moves.iter().map(|m| m.delta).collect::<Vec<_>>(),
            [0x20, 0x40]
        );
        row[9] += 1;
        row[10] = -1;
        row[11] = -MAX_GAP - 320;
        row[12] = -MAX_GAP - 320;
        assert_eq!(spatial_gap(&row, 8, 9, MAX_GAP - 1), MAX_GAP - 1);
        assert_eq!(alternatives(&[row], Ranking::Spatial, &|_| None).1.len(), 2);
    }

    #[test]
    fn tied_scores_include_only_independent_differences_in_tile_order() {
        let rows = [[0; GLYPH_COUNT]; KANA_DATA_TILES];
        let (word, changes) = alternatives(&rows, Ranking::Optical, &|_| None);
        assert_eq!(word, [0; KANA_GLYPH_WORD]);
        assert_eq!(changes.len(), LIMIT);
        assert_eq!(changes.len(), 742);
        for (i, c) in changes.iter().enumerate() {
            assert_eq!(c.byte, i / 8);
            assert_eq!(c.delta, 1 << ((i % 8) ^ 4));
        }
        let mut row = [-MAX_GAP; GLYPH_COUNT];
        row[15] = 0;
        row[2] = -MAX_GAP + 1;
        let (word, changes) = alternatives(&[row], Ranking::Optical, &|_| None);
        assert_eq!(word[0], 0xf0);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].delta, 0xd0);
    }

    #[test]
    fn recalibration_rounds_signed_scores_and_preserves_missing_tiles() {
        let scores = std::array::from_fn(|i| 301 * i as i32 - 2701);
        for light in [false, true] {
            let table = &weights::RECALIBRATED[usize::from(light)];
            let actual = recalibrate(scores, table);
            for (g, value) in actual.into_iter().enumerate() {
                let dot: i64 = scores
                    .iter()
                    .zip(table)
                    .map(|(&x, row)| i64::from(x) * i64::from(row[g]))
                    .sum();
                let expected = (dot + 128).div_euclid(256) + i64::from(table[GLYPH_COUNT][g]);
                assert_eq!(i64::from(value), expected);
            }
        }

        // Only the clipped nibble can change, leaving an inconsistent target.
        // The clipped tile must not pick up the classifier's intercept.
        let mut rows = vec![[-MAX_GAP; GLYPH_COUNT]; KANA_DATA_TILES];
        for row in &mut rows {
            row[0] = 0;
        }
        rows[0] = [0; GLYPH_COUNT];
        let mut expected = rows.clone();
        for (i, row) in expected.iter_mut().enumerate().skip(1) {
            *row = recalibrate(*row, &weights::RECALIBRATED[usize::from(i % 2 == 0)]);
        }
        let header = LaneHeader {
            tag: 42,
            frame: 900,
        };
        let _ = recover(&mut rows, KanaLane::ALL[1], header, |i| {
            (i > 0).then_some((i % 2 == 0, 0))
        });
        assert_eq!(rows[0], [0; GLYPH_COUNT]);
        assert_eq!(rows, expected);
    }

    #[test]
    fn missing_nibbles_are_free_but_full_parity_and_exact_crc_are_required() {
        let header = LaneHeader {
            tag: 42,
            frame: 900,
        };
        let lane = KanaLane::ALL[3];
        let data = kana_data(header, lane, &[0xa3; KANA_GLYPH_ATOMS * ATOM_LEN]);
        let word = encode_kana_lane(lane, &data);
        let hard_scores = |bytes: &[u8]| {
            let mut rows = vec![[-MAX_GAP; GLYPH_COUNT]; KANA_DATA_TILES];
            for (i, row) in rows.iter_mut().enumerate() {
                let nibble = (bytes[i / 2] >> (4 - 4 * (i % 2))) & 15;
                row[usize::from(nibble)] = 0;
            }
            rows
        };
        let mut rows = hard_scores(&word);
        for row in rows.iter_mut().take(50).step_by(2) {
            *row = [0; GLYPH_COUNT];
        }
        let no_retry = |_| panic!("an exact residual ends the search");
        let result = recover(&mut rows, lane, header, no_retry).unwrap();
        assert_eq!(result.result.data, data);
        assert_eq!(result.result.erasures, 0);
        assert_eq!(
            result.result.corrected,
            word[..25].iter().filter(|&&v| v >= 16).count()
        );
        assert!(
            recover(
                &mut rows,
                lane,
                LaneHeader {
                    frame: 901,
                    ..header
                },
                no_retry
            )
            .is_none()
        );
        assert!(recover(&mut rows, lane, LaneHeader { tag: 43, ..header }, no_retry).is_none());
        assert!(recover(&mut rows, KanaLane::ALL[1], header, |_| Some((false, 0))).is_none());

        // Add a nonzero codeword with just 32 roots in the parity tail.
        // The candidate still has the right payload and CRC and zero
        // search residual. The independent 33rd root must reject it.
        let mut bad = word;
        for (v, delta) in bad[lane.data_len()..]
            .iter_mut()
            .zip(ReedSolomon::new(32).encode(&[1]))
        {
            *v ^= delta;
        }
        assert!(recover(&mut hard_scores(&bad), lane, header, no_retry).is_none());
    }

    #[test]
    fn ranking_uses_strict_cost_limit_and_keeps_the_first_expensive_solution() {
        let lane = KanaLane::ALL[1];
        let header = LaneHeader { tag: 4, frame: 0 };
        let data = kana_data(header, lane, &[0; KANA_GLYPH_ATOMS * ATOM_LEN]);
        let word = encode_kana_lane(lane, &data);
        for (parity, first_gap, corrected) in [(0, 4095, 16), (0, 4096, 0), (1, 4096, 16)] {
            let mut rows = vec![[0; GLYPH_COUNT]; KANA_DATA_TILES];
            let mut changed = 0;
            for (i, row) in rows.iter_mut().enumerate() {
                let g = usize::from((word[i / 2] >> (4 - 4 * (i % 2))) & 15);
                row[g] = 262_144;
                if i % 2 == 0 && g >= 2 && g % 2 == parity && changed < 16 {
                    row[g ^ 1] = row[g] + if changed == 0 { first_gap } else { 4096 };
                    changed += 1;
                }
            }
            assert_eq!(changed, 16);
            let result = recover(&mut rows, lane, header, |_| Some((true, 0))).unwrap();
            assert_eq!(result.result.data, data);
            assert_eq!(result.result.corrected, corrected);
        }
    }

    #[test]
    fn ambiguous_residuals_get_only_one_independent_check() {
        let lane = KanaLane::ALL[1];
        let header = LaneHeader { tag: 4, frame: 0 };
        let data = kana_data(header, lane, &[0; KANA_GLYPH_ATOMS * ATOM_LEN]);
        let word = encode_kana_lane(lane, &data);
        // Each permutation gives two sets of flips with identical residuals
        // after elimination. Only one may reach the independent checks.
        let solve = |stride: usize, errors: &[usize], scale: i32| {
            let position = |rank: usize| rank * stride % (4 * KANA_DATA_TILES);
            let mut hard: [u8; KANA_DATA_TILES] =
                std::array::from_fn(|i| (word[i / 2] >> (4 - 4 * (i % 2))) & 15);
            for index in errors {
                let bit = position(BASIS + index);
                hard[bit / 4] ^= 1 << (bit % 4);
            }
            let mut scores = vec![[8192 - 743 * scale; GLYPH_COUNT]; KANA_DATA_TILES];
            for (row, &glyph) in scores.iter_mut().zip(&hard) {
                row[usize::from(glyph)] = 8192;
            }
            for rank in 0..LIMIT {
                let bit = position(rank);
                let alt = hard[bit / 4] ^ (1 << (bit % 4));
                scores[bit / 4][usize::from(alt)] = 8192 - (rank as i32 + 1) * scale;
            }
            // Keep the same ranking if the list exhausts its budget.
            recover(&mut scores, lane, header, |_| None)
        };
        // Gap 743 leaves unranked alternatives affordable. Both solutions
        // pass the cost test, so only the first can reach root 33 and CRC.
        for (stride, early, late) in [
            (37, &[3, 9, 418][..], &[1, 10, 290][..]), // smaller middle index
            (3, &[27, 100, 102, 511], &[30, 34, 102, 511]), // latest prefix pair
            (37, &[0, 319, 511], &[1, 72, 78, 376]),   // triple before quadruple
        ] {
            let first = solve(stride, early, 1).unwrap();
            assert_eq!(first.result.data, data);
            assert_eq!(first.result.corrected, early.len());
            assert!(solve(stride, late, 1).is_none());

            // Now the same earlier match conflicts with too many image
            // scores. Select the later match before any integrity check.
            let next = solve(stride, late, 8).unwrap_or_else(|| panic!("late {late:?}"));
            assert_eq!(next.result.data, data);
            assert_eq!(next.result.corrected, late.len());
        }

        // The first word is optical match 32. The next is optical match
        // 33 but becomes match 32 with the recalibrated pair window.
        let last = solve(3, &[40, 116, 251, 435], 8).unwrap();
        assert_eq!(last.result.data, data);
        let later = solve(3, &[64, 114, 263, 490], 8).unwrap();
        assert_eq!(later.result.data, data);
        // Recalibrated match 33 is outside the other windows too.
        assert!(solve(3, &[126, 127, 268, 333], 8).is_none());
    }

    #[test]
    fn join_budget_counts_exact_matches_across_both_lengths() {
        let mut index = Residuals::new();
        for _ in 0..6 {
            index.push(Column::default());
        }
        // With six identical columns there are 20 triples, followed by
        // 15 quadruples. The same allowance applies across that boundary.
        let mut hits = Vec::new();
        index.joins([0; 2], Ranking::Optical, |indices| {
            hits.push(indices.to_vec());
            false
        });
        assert_eq!(hits.len(), 32);
        assert_eq!(hits[0], [0, 1, 2]);
        assert_eq!(hits[19], [3, 4, 5]);
        assert_eq!(hits[20], [0, 1, 2, 3]);
        let mut visits = 0;
        index.joins([0; 2], Ranking::Optical, |_| {
            visits += 1;
            visits == 4
        });
        assert_eq!(visits, 4);
    }

    #[test]
    fn android_bitmaps_recover_both_bands_with_the_later_rankings() {
        let spill = include_bytes!("../../../../../fixtures/petal/narrow_320_android.y");
        let spatial = include_bytes!("../../../../../fixtures/petal/narrow_320_spatial.y");
        let payload: Vec<_> = (0..900u32)
            .map(|i| (i.wrapping_mul(0x9e37_79b1) >> 11) as u8)
            .collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        for (raw, frame, counts) in [
            (spill, 15447, [[(0, 0), (20, 0)], [(2, 0), (41, 0)]]),
            // K0 requires the late pair (204, 252) and suffix (296, 447).
            (spatial, 44150, [[(0, 0), (34, 0)], [(0, 0), (16, 7)]]),
        ] {
            let header = LaneHeader {
                tag: encoder.meta().tag(),
                frame,
            };
            let expected = encoder.lane_data(frame);
            let image = Luma::from_raw(640, 480, raw.to_vec()).unwrap();
            let decoded = decode(&image, &DecodeOptions::default()).unwrap();
            for (band, corrections) in counts.iter().enumerate() {
                let pair = read(&image, &decoded, band as u8, header).unwrap();
                for (i, lane) in pair.iter().enumerate() {
                    assert_eq!(lane.header, header);
                    assert_eq!(lane.result.data, expected.kana[band][i]);
                    assert_eq!(
                        (lane.result.corrected, lane.result.erasures),
                        corrections[i]
                    );
                }
            }
        }
    }

    #[test]
    fn older_optics_recover_with_up_to_four_extra_differences() {
        let raw = include_bytes!("../../../../../fixtures/petal/narrow_320_legacy.y");
        let mut rng = Xorshift32::new(20_261_215);
        let payload: Vec<_> = (0..15_411).map(|_| rng.next_byte()).collect();
        let encoder = StreamEncoder::new(&payload, 2).unwrap();
        let header = LaneHeader {
            tag: encoder.meta().tag(),
            frame: 36937,
        };
        let expected = encoder.lane_data(header.frame);
        // The 16-level step needs candidates beyond the first 160 extras
        // in both bands. The 18-level step needs a pair in the lower band.
        for (step, percent, corrected) in [
            (1, 80, [23, 19]),
            (14, 100, [19, 23]),
            // The lower band needs the wider first index on the spill pass.
            (14, 79, [32, 22]),
            (16, 100, [20, 25]),
            (18, 100, [19, 27]),
            (18, 95, [22, 30]),
            (13, 91, [34, 31]),
            // K1 needs recalibration at step 9. Step 10 needs two four-move joins.
            (9, 81, [23, 30]),
            (10, 79, [26, 27]),
            // A local fit to the recalibrated scores is needed for these.
            (19, 100, [43, 34]),
            (15, 79, [38, 39]),
            // The lower band needs spatial and neighbour correction respectively.
            (19, 95, [41, 32]),
            (18, 90, [23, 26]),
            // K1 needs later matches of the spatial ranking.
            (19, 98, [44, 32]),
            (19, 91, [44, 30]),
            // Paired alternatives move the lower word into the bounded list.
            (17, 78, [30, 33]),
            // Optical polarity weighting recovers K1 on its second match.
            (15, 77, [28, 39]),
        ] {
            let pixels = raw
                .iter()
                .map(|&v| (u16::from(v / step * step) * percent / 100) as u8)
                .collect();
            let image = Luma::from_raw(640, 480, pixels).unwrap();
            let frame = decode(&image, &DecodeOptions::default()).unwrap();
            for band in [0, 1] {
                let j = usize::from(band);
                let pair = read(
                    &image,
                    &frame,
                    band,
                    LaneHeader {
                        frame: header.frame + 1,
                        ..header
                    },
                )
                .unwrap();
                for (k, r) in pair.iter().enumerate() {
                    assert_eq!(r.header, header);
                    assert_eq!(r.result.data, expected.kana[j][k]);
                }
                assert_eq!(
                    (pair[1].result.corrected, pair[1].result.erasures),
                    (corrected[j], 0)
                );
            }
        }
        // The spill ranking can recover the lower band independently.
        let pixels = raw
            .iter()
            .map(|&v| (u16::from(v / 19 * 19) * 86 / 100) as u8)
            .collect();
        let image = Luma::from_raw(640, 480, pixels).unwrap();
        let frame = decode(&image, &DecodeOptions::default()).unwrap();
        assert!(read(&image, &frame, 0, header).is_none());
        let pair = read(&image, &frame, 1, header).unwrap();
        for (i, lane) in pair.iter().enumerate() {
            assert_eq!(lane.header, header);
            assert_eq!(lane.result.data, expected.kana[1][i]);
        }
        assert_eq!((pair[1].result.corrected, pair[1].result.erasures), (38, 0));

        // Rounding instead of truncating creates near-tied alternatives
        // behind a stronger peak. Promoting those loses the upper word.
        let pixels = raw
            .iter()
            .map(|&v| (((u16::from(v) + 12) / 25 * 25 * 82 + 50) / 100) as u8)
            .collect();
        let image = Luma::from_raw(640, 480, pixels).unwrap();
        let frame = decode(&image, &DecodeOptions::default()).unwrap();
        let pair = read(&image, &frame, 0, header).unwrap();
        assert_eq!(pair[1].header, header);
        assert_eq!(pair[1].result.data, expected.kana[0][1]);
        assert_eq!((pair[1].result.corrected, pair[1].result.erasures), (35, 0));
    }
}
