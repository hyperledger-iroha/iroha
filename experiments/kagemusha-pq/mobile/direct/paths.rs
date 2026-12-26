//! Sparse binary Merkle openings for one committed tree at a time.
//!
//! The transcript fixes the positions and depth. Callers check repeated
//! queries for equality before collecting them into maps. Concatenate the
//! four frontiers in commitment order and reject any words left at the end.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use plonky2::{
    hash::hash_types::{HashOut, NUM_HASH_OUT_ELTS},
    plonk::config::Hasher,
};

use crate::{F, suite::H};

pub(super) type Paths = BTreeMap<usize, Vec<HashOut<F>>>;

// Both directions visit parents from left to right, one level at a time.
// Exactly one external digest is needed for each parent with a single child.
fn ascend<T>(
    mut nodes: BTreeMap<usize, T>,
    depth: usize,
    mut parent: impl FnMut(usize, usize, T, Option<T>) -> Result<T>,
) -> Result<T> {
    let (&last, _) = nodes.last_key_value().context("empty Merkle opening")?;
    ensure!(
        depth < usize::BITS as usize && last < 1usize << depth,
        "invalid Merkle depth or position"
    );
    for level in 0..depth {
        let mut next = BTreeMap::new();
        while let Some((index, node)) = nodes.pop_first() {
            let sibling = nodes.remove(&(index ^ 1));
            next.insert(index >> 1, parent(level, index, node, sibling)?);
        }
        nodes = next;
    }
    nodes.remove(&0).context("missing Merkle root")
}

/// Emit only the siblings outside the subtree spanned by the queried leaves.
pub(super) fn pack(paths: &Paths, depth: usize) -> Result<Vec<F>> {
    ensure!(
        paths.values().all(|path| path.len() == depth),
        "incorrect Merkle path length"
    );
    let mut words = Vec::new();
    let nodes = paths
        .iter()
        .map(|(&i, path)| (i, path.as_slice()))
        .collect::<BTreeMap<_, _>>();
    ascend(nodes, depth, |_, _, path, sibling| {
        let (hash, rest) = path.split_first().context("short Merkle path")?;
        if let Some(other) = sibling {
            ensure!(rest == &other[1..], "inconsistent shared Merkle path");
        } else {
            words.extend_from_slice(&hash.elements);
        }
        Ok(rest)
    })?;
    Ok(words)
}

/// Authenticate prehashed leaves and advance the input only on success.
/// Only the verifier-circuit tests retain the reconstructed paths.
pub(super) fn verify(
    leaves: BTreeMap<usize, HashOut<F>>,
    depth: usize,
    root: HashOut<F>,
    words: &mut &[F],
) -> Result<Paths> {
    let mut input = *words;
    let mut paths = Paths::new();
    if cfg!(test) {
        paths.extend(leaves.keys().map(|&i| (i, Vec::new())));
    }
    let actual = ascend(leaves, depth, |level, index, node, sibling| {
        let sibling = if let Some(hash) = sibling {
            hash
        } else {
            let (elements, rest) = input
                .split_first_chunk::<NUM_HASH_OUT_ELTS>()
                .context("truncated Merkle frontier")?;
            input = rest;
            HashOut {
                elements: *elements,
            }
        };
        if cfg!(test) {
            // Every queried descendant of one child needs the other
            // child's digest, whether received or computed from leaves.
            for (child, digest) in [(index, sibling), (index ^ 1, node)] {
                let range = (child << level)..((child + 1) << level);
                for (_, path) in paths.range_mut(range) {
                    path.push(digest);
                }
            }
        }
        Ok(if index & 1 == 0 {
            H::two_to_one(node, sibling)
        } else {
            H::two_to_one(sibling, node)
        })
    })?;
    ensure!(actual == root, "Merkle root mismatch");
    *words = input;
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::{field::types::Field, hash::merkle_tree::MerkleTree};

    fn tree(tag: u32) -> MerkleTree<F, H> {
        let rows = (0..8)
            .map(|i| vec![F::from_canonical_u32(tag), F::from_canonical_u32(i)])
            .collect();
        MerkleTree::new(rows, 0)
    }

    #[test]
    fn every_nonempty_subset_has_the_exact_ordered_frontier() {
        let tree = tree(1);
        for mask in 1usize..256 {
            let mut paths = BTreeMap::new();
            let mut leaves = BTreeMap::new();
            let mut frontier = BTreeMap::new();
            for i in (0..8).filter(|&i| mask & (1 << i) != 0) {
                let siblings = tree.prove(i).siblings;
                for (level, &hash) in siblings.iter().enumerate() {
                    let side = (i >> level) ^ 1;
                    if !(0usize..8).any(|j| mask & (1 << j) != 0 && j >> level == side) {
                        frontier.insert((level, side), hash);
                    }
                }
                paths.insert(i, siblings);
                leaves.insert(i, H::hash_leaf(&tree.leaves[i]));
            }
            let packed = pack(&paths, 3).unwrap();
            let expected: Vec<_> = frontier.values().flat_map(|h| h.elements).collect();
            assert_eq!(packed, expected);
            let mut input = packed.as_slice();
            let recovered = verify(leaves, 3, tree.cap.0[0], &mut input).unwrap();
            assert_eq!(recovered, paths);
            assert!(input.is_empty());
        }
    }

    #[test]
    fn repeated_queries_share_paths_but_each_tree_authenticates_separately() {
        let mut words = Vec::new();
        let mut openings = Vec::new();
        for tag in 0..4 {
            let tree = tree(tag);
            let mut paths = BTreeMap::new();
            let mut leaves = BTreeMap::new();
            for i in [7, 2, 3, 7, 2] {
                let path = tree.prove(i).siblings;
                if let Some(previous) = paths.insert(i, path.clone()) {
                    assert_eq!(previous, path);
                }
                leaves.insert(i, H::hash_leaf(&tree.leaves[i]));
            }
            assert_eq!(paths.len(), 3);
            words.extend(pack(&paths, 3).unwrap());
            openings.push((leaves, tree.cap.0[0]));
        }
        words.push(F::ONE);
        let mut input = words.as_slice();
        for (leaves, root) in openings {
            verify(leaves, 3, root, &mut input).unwrap();
        }
        assert_eq!(input, &[F::ONE]);
    }

    #[test]
    fn invalid_shapes_and_inconsistent_shared_paths_are_rejected() {
        let tree = tree(2);
        let root = tree.cap.0[0];
        let mut input: &[F] = &[];
        assert!(pack(&BTreeMap::new(), 3).is_err());
        assert!(verify(BTreeMap::new(), 3, root, &mut input).is_err());
        for (i, depth) in [(8, 3), (1, 0), (0, usize::BITS as usize)] {
            let paths = BTreeMap::from([(i, vec![root; depth])]);
            assert!(pack(&paths, depth).is_err());
            assert!(verify(BTreeMap::from([(i, root)]), depth, root, &mut input).is_err());
        }
        assert!(pack(&BTreeMap::from([(0, vec![])]), 0).unwrap().is_empty());
        verify(BTreeMap::from([(0, root)]), 0, root, &mut input).unwrap();
        let mut paths = BTreeMap::from([(0, tree.prove(0).siblings), (1, tree.prove(1).siblings)]);
        assert!(pack(&paths, 2).is_err());
        assert!(pack(&paths, 4).is_err());
        paths.get_mut(&1).unwrap()[1].elements[0] += F::ONE;
        assert!(pack(&paths, 3).is_err());
    }

    #[test]
    fn truncated_or_corrupt_frontiers_leave_the_cursor_unchanged() {
        let tree = tree(3);
        let root = tree.cap.0[0];
        let leaves = BTreeMap::from([(5, H::hash_leaf(&tree.leaves[5]))]);
        let packed = pack(&BTreeMap::from([(5, tree.prove(5).siblings)]), 3).unwrap();
        for i in 0..packed.len() {
            let mut input = &packed[..i];
            assert!(verify(leaves.clone(), 3, root, &mut input).is_err());
            assert_eq!(input, &packed[..i]);
            let mut corrupt = packed.clone();
            corrupt[i] += F::ONE;
            let mut input = corrupt.as_slice();
            assert!(verify(leaves.clone(), 3, root, &mut input).is_err());
            assert_eq!(input, corrupt.as_slice());
        }
        let mut input = packed.as_slice();
        assert!(verify(leaves, 3, HashOut::ZERO, &mut input).is_err());
        assert_eq!(input, packed.as_slice());
    }
}
