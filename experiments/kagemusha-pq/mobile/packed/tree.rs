//! A checkpointed, cap-height-zero Merkle tree for interleaved oracle rows.
//!
//! Callbacks write complete leaf digests in Merkle index order. The caller
//! owns the evaluation order, salt replay and length-tagged leaf hash. This
//! layer only compresses adjacent children, always left then right.

use crate::{F, suite::H};
use anyhow::{Result, ensure};
use plonky2::{field::types::Field, hash::hash_types::HashOut, plonk::config::Hasher};
use rayon::prelude::*;

/// Maximum consecutive leaves replayed to open one index.
pub const GROUP: usize = 1 << 9;
/// Maximum consecutive leaf digests requested by one commitment callback.
pub const CHUNK: usize = 1 << 17;
const _: () = assert!(GROUP.is_power_of_two() && CHUNK.is_power_of_two() && GROUP <= CHUNK);

/// Complete upper tree in heap order. Slot 1 is the root and the second
/// half of the allocation holds one checkpoint per group.
pub struct Tree {
    upper: Vec<HashOut<F>>,
    leaves: usize,
}

// Fold in place. Reading the sibling before each reduction gives the
// bottom part of a path, while commitment uses a zero-cost empty visitor.
fn reduce(level: &mut [HashOut<F>], mut visit: impl FnMut(&[HashOut<F>])) -> HashOut<F> {
    let mut n = level.len();
    debug_assert!(n.is_power_of_two());
    while n > 1 {
        visit(&level[..n]);
        n /= 2;
        for i in 0..n {
            level[i] = H::two_to_one(level[2 * i], level[2 * i + 1]);
        }
    }
    level[0]
}

impl Tree {
    /// Commit to 2^log_size leaves. Calls build on the caller's thread,
    /// in increasing order, with (first index, reusable output buffer).
    /// Each buffer spans min(CHUNK, number of leaves) entries. Fill every
    /// slot, using parallel generation inside the callback if desired.
    pub fn commit(
        log_size: usize,
        build: impl Fn(usize, &mut [HashOut<F>]) + Sync,
    ) -> Result<Self> {
        ensure!(
            log_size <= F::TWO_ADICITY && log_size < usize::BITS as usize,
            "unsupported oracle domain"
        );
        let leaves = 1usize << log_size;
        let group = GROUP.min(leaves);
        let chunk = CHUNK.min(leaves);
        let count = leaves / group;
        let mut upper = Vec::new();
        upper.try_reserve_exact(2 * count)?;
        upper.resize(2 * count, HashOut::ZERO);
        let mut scratch = Vec::new();
        scratch.try_reserve_exact(chunk)?;
        scratch.resize(chunk, HashOut::ZERO);
        for (block, roots) in upper[count..].chunks_exact_mut(chunk / group).enumerate() {
            build(block * chunk, &mut scratch);
            roots
                .par_iter_mut()
                .zip_eq(scratch.par_chunks_exact_mut(group))
                .for_each(|(root, part)| *root = reduce(part, |_| {}));
        }
        drop(scratch);
        let mut n = count;
        while n > 1 {
            let (top, lower) = upper.split_at_mut(n);
            let parents = &mut top[n / 2..];
            let children = &lower[..n];
            if n >= 256 {
                parents
                    .par_iter_mut()
                    .with_min_len(8)
                    .zip_eq(children.par_chunks_exact(2))
                    .for_each(|(p, pair)| *p = H::two_to_one(pair[0], pair[1]));
            } else {
                for (p, pair) in parents.iter_mut().zip(children.chunks_exact(2)) {
                    *p = H::two_to_one(pair[0], pair[1]);
                }
            }
            n /= 2;
        }
        Ok(Self { upper, leaves })
    }

    /// The same root as a full qp-plonky2 tree with cap height zero.
    pub fn root(&self) -> HashOut<F> {
        self.upper[1]
    }

    /// Replay one aligned group and return siblings from leaf to root.
    /// Each group spans min(GROUP, number of leaves) entries. Reject replay
    /// if the regenerated subgroup differs from the retained checkpoint.
    pub fn open(
        &self,
        index: usize,
        build: impl FnOnce(usize, &mut [HashOut<F>]),
    ) -> Result<Vec<HashOut<F>>> {
        ensure!(index < self.leaves, "oracle leaf outside tree");
        let group = GROUP.min(self.leaves);
        let first = index & !(group - 1);
        let mut node = self.upper.len() / 2 + first / group;
        let mut siblings = Vec::with_capacity(self.leaves.ilog2() as usize);
        let mut hashes = [HashOut::ZERO; GROUP];
        let part = &mut hashes[..group];
        build(first, part);
        let mut slot = index - first;
        let checkpoint = reduce(part, |level| {
            siblings.push(level[slot ^ 1]);
            slot >>= 1;
        });
        ensure!(checkpoint == self.upper[node], "oracle replay differs");
        while node > 1 {
            siblings.push(self.upper[node ^ 1]);
            node >>= 1;
        }
        Ok(siblings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::hash::merkle_tree::MerkleTree;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Public test words. Four trailing coordinates stand for replayed salts.
    fn row<const W: usize>(i: usize) -> [F; W] {
        std::array::from_fn(|j| F::from_canonical_usize(i * W + j + 1))
    }
    fn fill<const W: usize>(first: usize, out: &mut [HashOut<F>]) {
        for (i, h) in out.iter_mut().enumerate() {
            *h = H::hash_leaf(&row::<W>(first + i));
        }
    }

    fn compare<const W: usize>(bits: usize) -> Result<()> {
        let n = 1usize << bits;
        let full = MerkleTree::<F, H>::new((0..n).map(|i| row::<W>(i).to_vec()).collect(), 0);
        let cursor = AtomicUsize::new(0);
        let small = Tree::commit(bits, |first, out| {
            assert_eq!(out.len(), CHUNK.min(n));
            assert_eq!(cursor.fetch_add(out.len(), Ordering::Relaxed), first);
            fill::<W>(first, out);
        })?;
        assert_eq!(cursor.into_inner(), n);
        assert_eq!(small.upper.len(), 2 * n.div_ceil(GROUP));
        assert_eq!(small.root(), full.cap.0[0]);
        for i in [0, 1, GROUP - 1, GROUP, GROUP + 1, n / 2, n - 1]
            .into_iter()
            .filter(|&i| i < n)
        {
            let path = small.open(i, |first, out| {
                assert_eq!(first, i / GROUP * GROUP);
                assert_eq!(out.len(), GROUP.min(n));
                fill::<W>(first, out);
            })?;
            assert_eq!(path, full.prove(i).siblings);
            assert_eq!(path.len(), bits);
        }
        Ok(())
    }

    #[test]
    fn matches_dense_roots_and_ordered_siblings() -> Result<()> {
        compare::<5>(0)?;
        compare::<12>(4)?;
        compare::<5>(9)?;
        compare::<12>(12)
    }

    #[test]
    fn boundaries_and_worker_counts_agree() -> Result<()> {
        let threaded = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()?
                .install(|| {
                    Tree::commit(18, |first, out| {
                        for (i, h) in out.iter_mut().enumerate() {
                            *h = HashOut {
                                elements: row(first + i),
                            };
                        }
                    })
                })
        };
        let a = threaded(1)?;
        let b = threaded(4)?;
        assert_eq!(a.upper, b.upper);
        for i in [CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK - 1] {
            let path = a.open(i, |first, out| {
                for (j, h) in out.iter_mut().enumerate() {
                    *h = HashOut {
                        elements: row(first + j),
                    };
                }
            })?;
            let mut acc = HashOut { elements: row(i) };
            for (level, sibling) in path.into_iter().enumerate() {
                acc = if i >> level & 1 == 0 {
                    H::two_to_one(acc, sibling)
                } else {
                    H::two_to_one(sibling, acc)
                };
            }
            assert_eq!(acc, b.root());
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_size_index_and_changed_replay() -> Result<()> {
        assert!(Tree::commit(usize::MAX, |_, _| panic!("invalid size")).is_err());
        let tree = Tree::commit(10, fill::<12>)?;
        assert!(tree.open(1024, |_, _| panic!("invalid index")).is_err());
        for slot in [0, GROUP - 1] {
            assert!(
                tree.open(GROUP, |first, out| {
                    fill::<12>(first, out);
                    out[slot].elements[0] += F::ONE;
                })
                .is_err()
            );
        }
        Ok(())
    }
}
