//! Development-only aggregation of XMSS authentication paths using the FASTPQ
//! Merkle multiproof schedule. Each signer has an independent tree. The caller
//! reconstructs every one-time public key from its message and signature.

use super::merkle_multiproof::{MultiproofLimits, MultiproofPlan};
use crate::{Error, Result};

const HEIGHT: usize = 32;
const MAX_LEAVES: usize = 256;

/// Minimal shared authentication paths for a single height-32 XMSS public key.
/// This verifies Merkle membership only. It grants no consensus authority.
#[derive(Debug)]
pub struct XmssPathPlan(MultiproofPlan);

impl XmssPathPlan {
    /// Plan a batch of 1–256 strictly increasing 32-bit leaf indices.
    ///
    /// # Errors
    /// Rejects invalid indices, allocation failures and hosts whose `usize`
    /// cannot represent the full tree's leaf count.
    pub fn new(indices: &[usize]) -> Result<Self> {
        let count = usize::try_from(1_u64 << HEIGHT).map_err(|_| Error::InvalidTraceShape {
            details: "XMSS height 32 requires a host able to represent 2^32 leaves".into(),
        })?;
        let limits = MultiproofLimits {
            max_depth: HEIGHT,
            max_queried_leaves: MAX_LEAVES,
            max_siblings: MAX_LEAVES * HEIGHT,
            max_parent_hashes: MAX_LEAVES * HEIGHT,
        };
        MultiproofPlan::new(count, indices, limits).map(Self)
    }

    /// Select the shared frontier in canonical order. Each pair identifies
    /// the position in the input slice and the zero-based level of its path.
    pub fn siblings(&self) -> impl ExactSizeIterator<Item = (usize, usize)> + '_ {
        let indices = self.0.queried_indices();
        self.0.sibling_positions().iter().map(move |sibling| {
            // The other child is a queried subtree by construction. Its first
            // selected leaf carries this sibling in its original XMSS path.
            let subtree = sibling.index ^ 1;
            let position = indices.partition_point(|leaf| leaf >> sibling.level < subtree);
            (position, sibling.level)
        })
    }

    /// Authenticate reconstructed leaves in the original index order against
    /// the signer's trusted root. The XMSS parent hash receives the one-based
    /// parent height, zero-based parent index, left child and right child.
    ///
    /// # Errors
    /// Rejects incorrect leaf or sibling counts, allocation failures and root
    /// mismatches.
    pub fn verify(
        &self,
        root: [u8; 20],
        leaves: &[[u8; 20]],
        siblings: &[[u8; 20]],
        mut hash: impl FnMut(usize, u32, [u8; 20], [u8; 20]) -> [u8; 20],
    ) -> Result<()> {
        self.0
            .verify_with(root, leaves, siblings, |level, index, left, right| {
                // Every parent of a height-32 tree has at most a 31-bit index.
                Ok(hash(level, index as u32, left, right))
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_batches() {
        for indices in [&[][..], &[2, 2], &[2, 1]] {
            assert!(XmssPathPlan::new(indices).is_err());
        }
        assert!(XmssPathPlan::new(&(0..=MAX_LEAVES).collect::<Vec<_>>()).is_err());
        if let Ok(count) = usize::try_from(1_u64 << HEIGHT) {
            assert!(XmssPathPlan::new(&[count]).is_err());
        } else {
            assert!(XmssPathPlan::new(&[0]).is_err());
        }
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn frontier_selects_original_paths_for_sparse_and_dense_indices() {
        let sparse = XmssPathPlan::new(&[0, 1, 3, 5]).unwrap();
        let mut frontier = sparse.siblings();
        assert_eq!(frontier.len(), 32);
        assert_eq!(frontier.next(), Some((2, 0)));
        assert_eq!(frontier.next(), Some((3, 0)));
        assert_eq!(frontier.next(), Some((3, 1)));
        assert!(frontier.eq((3..HEIGHT).map(|level| (0, level))));
        let dense = XmssPathPlan::new(&(0..MAX_LEAVES).collect::<Vec<_>>()).unwrap();
        assert!(dense.siblings().eq((8..HEIGHT).map(|level| (0, level))));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn verifier_uses_xmss_parent_addresses_and_rejects_wrong_root_or_count() {
        let plan = XmssPathPlan::new(&[0xffff_fffe, 0xffff_ffff]).unwrap();
        let leaves = [[1; 20], [2; 20]];
        let path = [[3; 20]; HEIGHT - 1];
        let mut calls = 0;
        plan.verify([32; 20], &leaves, &path, |level, index, left, right| {
            calls += 1;
            assert_eq!(level, calls);
            assert_eq!(index, (u32::MAX as u64 >> level) as u32);
            if level == 1 {
                assert_eq!([left, right], leaves);
            } else {
                assert_eq!(left, [3; 20]);
                assert_eq!(right, [(level - 1) as u8; 20]);
            }
            [level as u8; 20]
        })
        .unwrap();
        assert_eq!(calls, HEIGHT);
        assert!(
            plan.verify([1; 20], &leaves, &path, |_, _, _, _| [0; 20])
                .is_err()
        );
        assert!(
            plan.verify([0; 20], &leaves, &path[1..], |_, _, _, _| unreachable!())
                .is_err()
        );
    }
}
