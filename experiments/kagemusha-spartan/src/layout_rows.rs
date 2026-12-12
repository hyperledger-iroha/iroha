//! Layout-indexed Hyrax rows (Receive time and memory lane, 2026-11-23).
//!
//! A committed witness row holds a value only where the build's public layout
//! places a present cell ([`crate::uniform::UniformCircuit::build_rows`]
//! records them as `taken`). Every writer (the build, product masks, the link
//! phase, LogUp helpers, challenge fills) addresses a placed cell through
//! `cell_index`, and every other column of an honest witness is zero. A
//! [`PackedRow`] keeps only the placed values, in column order, with the
//! public presence bitmap and the count of present cells before each 64-column
//! word.
//!
//! Reads, writes, commitments and opening rows give the dense row's exact
//! field elements: an absent column is zero. Which columns a pass touches
//! follows only from the public presence; a private value is never tested for
//! zero except in the constant-time layout check of [`PackedRow::from_dense`],
//! which decides one bit per row (a refusal is a build defect).
use ff::Field;
use rayon::prelude::*;

/// A layout-indexed row refused its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// A dense row held a nonzero value at a column its public layout leaves
    /// absent.
    AbsentValue,
    /// A write addressed a column its public layout leaves absent.
    AbsentWrite,
    /// The dense row, the presence words or the column count disagree, or a
    /// present column lies beyond the committed columns.
    Shape,
}

/// One row's public presence: a bit per column, and the number of present
/// cells before each 64-column word (the last entry is the row's total).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presence {
    cols: usize,
    words: Vec<u64>,
    rank: Vec<u32>,
}

impl Presence {
    /// Bit `c % 64` of `words[c / 64]` marks column `c` present.
    pub fn from_words(cols: usize, words: &[u64]) -> Result<Self, LayoutError> {
        if !cols.is_power_of_two() || cols < 64 || words.len() != cols / 64 {
            return Err(LayoutError::Shape);
        }
        let mut rank = Vec::with_capacity(words.len() + 1);
        let mut total = 0u32;
        for word in words {
            rank.push(total);
            total = total
                .checked_add(word.count_ones())
                .ok_or(LayoutError::Shape)?;
        }
        rank.push(total);
        Ok(Presence {
            cols,
            words: words.to_vec(),
            rank,
        })
    }

    /// Present cells.
    pub fn count(&self) -> usize {
        self.rank[self.words.len()] as usize
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// One past the highest present column (0 for an empty row).
    pub fn end(&self) -> usize {
        self.words.iter().rposition(|w| *w != 0).map_or(0, |i| {
            (i << 6) + 64 - self.words[i].leading_zeros() as usize
        })
    }

    /// The value slot of column `col`, when present.
    #[inline]
    pub fn slot(&self, col: usize) -> Option<usize> {
        let (word, bit) = (col >> 6, col & 63);
        let w = self.words[word];
        if w >> bit & 1 == 0 {
            return None;
        }
        Some(self.rank[word] as usize + (w & ((1u64 << bit) - 1)).count_ones() as usize)
    }

    /// The present columns, ascending.
    pub fn columns(&self) -> impl Iterator<Item = usize> + '_ {
        self.words
            .iter()
            .enumerate()
            .flat_map(|(i, &w)| Bits(w).map(move |b| (i << 6) | b))
    }

    /// Heap bytes of the bitmap and the rank words.
    pub fn heap_bytes(&self) -> usize {
        self.words.capacity() * size_of::<u64>() + self.rank.capacity() * size_of::<u32>()
    }
}

/// The set bits of a word, ascending.
struct Bits(u64);

impl Iterator for Bits {
    type Item = usize;
    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.0 == 0 {
            return None;
        }
        let bit = self.0.trailing_zeros() as usize;
        self.0 &= self.0 - 1;
        Some(bit)
    }
}

/// A row's private values at its present columns, in column order. The
/// owner wipes the values ([`PackedRow::values_mut`]); this type has no
/// destructor so that it can sit in the prover's generic row view.
pub struct PackedRow<F> {
    presence: Presence,
    values: Vec<F>,
}

impl<F: Field> PackedRow<F> {
    /// A row the build never wrote, ready for the prover's placed writes.
    pub fn zeros(presence: Presence) -> Self {
        let values = vec![F::ZERO; presence.count()];
        PackedRow { presence, values }
    }

    /// The present values of a dense row. An honest build leaves every absent
    /// column zero; that is checked over the whole row in constant time and
    /// decided once. On refusal the taken values are wiped before returning.
    pub fn from_dense(dense: &[F], presence: Presence) -> Result<Self, LayoutError>
    where
        F: zeroize::Zeroize,
    {
        if dense.len() != presence.cols {
            return Err(LayoutError::Shape);
        }
        let mut values = Vec::with_capacity(presence.count());
        // A false constant-time choice (the crate names no `subtle` type).
        let mut absent_nonzero = F::ONE.is_zero();
        for (word, chunk) in presence.words.iter().zip(dense.chunks_exact(64)) {
            for (bit, value) in chunk.iter().enumerate() {
                // The branch reads the public presence only.
                if word >> bit & 1 == 1 {
                    values.push(*value);
                } else {
                    absent_nonzero |= !value.is_zero();
                }
            }
        }
        if bool::from(absent_nonzero) {
            values.iter_mut().for_each(zeroize::Zeroize::zeroize);
            return Err(LayoutError::AbsentValue);
        }
        Ok(PackedRow { presence, values })
    }

    /// The value at column `col` (zero where the layout places nothing).
    #[inline]
    pub fn get(&self, col: usize) -> F {
        self.presence
            .slot(col)
            .map_or(F::ZERO, |slot| self.values[slot])
    }

    /// Writes a placed column; an absent column is refused, never added.
    #[inline]
    pub fn set(&mut self, col: usize, value: F) -> Result<(), LayoutError> {
        match self.presence.slot(col) {
            Some(slot) => {
                self.values[slot] = value;
                Ok(())
            }
            None => Err(LayoutError::AbsentWrite),
        }
    }

    pub fn presence(&self) -> &Presence {
        &self.presence
    }

    /// The present values, in column order.
    pub fn values(&self) -> &[F] {
        &self.values
    }

    /// For the owner's wipe.
    pub fn values_mut(&mut self) -> &mut [F] {
        &mut self.values
    }

    /// `x[c] += e * row[c]` at every present column, a 64-column word per
    /// task; `x` covers at least the row's present columns.
    pub fn add_scaled_into(&self, e: F, x: &mut [F])
    where
        F: Send + Sync,
    {
        assert!(
            x.len() >= self.presence.end(),
            "the opening row covers the present columns"
        );
        let (words, rank, values) = (&self.presence.words, &self.presence.rank, &self.values);
        x.par_chunks_mut(64)
            .zip(words.par_iter().zip(rank.par_iter()))
            .with_min_len(64)
            .for_each(|(out, (&word, &start))| {
                for (k, bit) in Bits(word).enumerate() {
                    out[bit] += e * values[start as usize + k];
                }
            });
    }

    /// Heap bytes of the values, bitmap and rank words.
    pub fn heap_bytes(&self) -> usize {
        self.presence.heap_bytes() + self.values.capacity() * size_of::<F>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_pasta::Fp;

    fn presence(cols: usize, mut f: impl FnMut(usize) -> bool) -> Presence {
        let mut words = vec![0u64; cols / 64];
        for c in 0..cols {
            if f(c) {
                words[c >> 6] |= 1 << (c & 63);
            }
        }
        Presence::from_words(cols, &words).unwrap()
    }

    /// The bit of column `col`, read straight from the words: the oracle the
    /// rank-based reads (`slot`, `columns`) are checked against.
    fn contains(p: &Presence, col: usize) -> bool {
        p.words[col >> 6] >> (col & 63) & 1 == 1
    }

    fn dense_row(p: &Presence, seed: u64) -> Vec<Fp> {
        (0..p.cols)
            .map(|c| {
                if contains(p, c) {
                    // Present cells include present zeros, as a build writes them.
                    Fp::from((c as u64).wrapping_mul(seed) % 7)
                } else {
                    Fp::ZERO
                }
            })
            .collect()
    }

    #[test]
    fn packed_rows_read_and_write_the_dense_values() {
        let cols = 1 << 12;
        for (seed, density) in [(3u64, 2usize), (11, 5), (29, 97), (31, 64)] {
            let p = presence(cols, |c| {
                (c as u64 * 2_654_435_761) % 100 < density as u64 || c == cols - 1
            });
            let dense = dense_row(&p, seed);
            let mut row = PackedRow::from_dense(&dense, p.clone()).unwrap();
            assert_eq!(row.values().len(), p.count());
            for (c, v) in dense.iter().enumerate() {
                assert_eq!(row.get(c), *v);
                assert_eq!(contains(&p, c), p.slot(c).is_some());
            }
            assert_eq!(
                p.columns().collect::<Vec<_>>(),
                (0..cols).filter(|c| contains(&p, *c)).collect::<Vec<_>>()
            );
            assert_eq!(p.end(), cols);
            let mut copy = dense.clone();
            for c in p.columns().step_by(3) {
                let v = Fp::from(c as u64 + 1);
                row.set(c, v).unwrap();
                copy[c] = v;
            }
            let absent = (0..cols).find(|c| !contains(&p, *c)).unwrap();
            assert_eq!(row.set(absent, Fp::ONE), Err(LayoutError::AbsentWrite));
            for (c, v) in copy.iter().enumerate() {
                assert_eq!(row.get(c), *v);
            }
            // Opening row contributions equal the dense sum.
            let e = Fp::from(0x1234_5678u64);
            let mut x = vec![Fp::from(5u64); cols];
            let mut y = x.clone();
            row.add_scaled_into(e, &mut x);
            for (out, v) in y.iter_mut().zip(&copy) {
                *out += e * v;
            }
            assert_eq!(x, y);
        }
    }

    #[test]
    fn absent_values_and_shapes_are_refused() {
        let cols = 256;
        let p = presence(cols, |c| c % 5 == 0);
        let mut dense = dense_row(&p, 7);
        dense[1] = Fp::ONE;
        assert_eq!(
            PackedRow::from_dense(&dense, p.clone()).err(),
            Some(LayoutError::AbsentValue)
        );
        assert_eq!(
            PackedRow::<Fp>::from_dense(&dense[..128], p.clone()).err(),
            Some(LayoutError::Shape)
        );
        assert_eq!(
            Presence::from_words(100, &[0, 0]).err(),
            Some(LayoutError::Shape)
        );
        assert_eq!(
            Presence::from_words(256, &[0; 3]).err(),
            Some(LayoutError::Shape)
        );
        let empty = presence(cols, |_| false);
        assert_eq!((empty.count(), empty.end()), (0, 0));
        let zeros = PackedRow::<Fp>::zeros(p.clone());
        assert!(zeros.values().iter().all(|v| bool::from(v.is_zero())));
    }
}
