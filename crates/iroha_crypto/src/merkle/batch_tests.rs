//! Compare application builders against a top-down scalar tree independent of
//! the level reducer, frontier, SIMD code, and production pairing functions.

use super::{Hash, HashOf, MerkleError, MerkleTree, batch};
use crate::hash::lanes::Kernel;
use crate::test_allocations::{allocations_during, with_allocation_failure, without_allocations};

/// A fixed marker type whose digest equality compares all 32 bytes.
type Node = HashOf<u64>;

/// Distinct inputs ensure a transposition, swap or repeated lane is observable.
fn inputs(count: usize) -> Vec<Node> {
    (0..count)
        .map(|i| Node::from_untyped_unchecked(Hash::new((i as u64).to_le_bytes())))
        .collect()
}

/// Fill the complete binary heap recursively. A short right subtree retains
/// its actual positions, with empty branches and unary promotions explicit.
fn reference(
    leaves: &[Node],
    width: usize,
    position: usize,
    nodes: &mut [Option<Node>],
) -> Option<Node> {
    if leaves.is_empty() {
        return None;
    }
    let digest = if width == 1 {
        Hash::new_from_chunks(&[b"iroha:merkle:leaf:v1\0", leaves[0].as_ref()])
    } else {
        let half = width / 2;
        let (left, right) = leaves.split_at(half.min(leaves.len()));
        let a = reference(left, half, position * 2 + 1, nodes).unwrap();
        match reference(right, half, position * 2 + 2, nodes) {
            Some(b) => {
                Hash::new_from_chunks(&[b"iroha:merkle:internal:v1\0", a.as_ref(), b.as_ref()])
            }
            None => a.into(),
        }
    };
    nodes[position] = Some(Node::from_untyped_unchecked(digest));
    nodes[position]
}

/// Compare all cached levels, including internal padding and the truncated
/// bottom level, then check every sibling of every proof by heap position.
fn compare(leaves: &[Node], expected: &[Option<Node>], tree: &MerkleTree<u64>) {
    let count = leaves.len();
    let width = count.next_power_of_two();
    assert_eq!(tree.leaf_count(), count);
    assert_eq!(tree.nodes.len(), expected.len());
    for (index, (actual, reference)) in tree.nodes.iter().zip(expected).enumerate() {
        assert_eq!(actual, reference, "count {count}, node {index}");
    }
    assert_eq!(
        tree.root(),
        expected.first().copied().flatten().map(HashOf::transmute)
    );
    for (index, leaf) in leaves.iter().enumerate() {
        let proof = tree.get_proof(u32::try_from(index).unwrap()).unwrap();
        assert_eq!(proof.leaf_index() as usize, index);
        let mut position = width + index;
        for sibling in proof.audit_path() {
            assert!(position > 1);
            assert_eq!(
                *sibling,
                expected.get((position ^ 1) - 1).copied().flatten()
            );
            position /= 2;
        }
        assert_eq!(position, 1);
        if index == 0 || index == count / 2 || index + 1 == count {
            assert!(proof.verify(leaf, &tree.commitment().unwrap()));
        }
    }
    assert!(tree.get_proof(u32::try_from(count).unwrap()).is_none());
}

/// Compare serial, retained, indexed and caller-pool builders at ragged edges,
/// over the scalar threshold, and at the transaction and event batch sizes.
#[test]
fn recursive_reference_matches_roots_caches_and_all_paths() {
    let all = inputs(100_001);
    #[cfg(feature = "rayon")]
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(3)
        .build()
        .unwrap();
    for count in (0..=300_usize).chain([20_000, 100_001]) {
        let leaves = &all[..count];
        let width = count.next_power_of_two();
        let mut nodes = vec![None; width - 1 + count];
        let root =
            reference(leaves, width, 0, &mut nodes).map(HashOf::transmute::<MerkleTree<u64>>);
        let streamed =
            without_allocations(|| MerkleTree::root_from_typed_leaves(leaves.iter().copied()));
        assert_eq!(streamed, root, "streamed {count}");
        let tree = leaves.iter().copied().collect::<MerkleTree<_>>();
        compare(leaves, &nodes, &tree);
        let indexed = || MerkleTree::try_from_indexed_leaves(count, |i| Some(leaves[i])).unwrap();
        let cached = indexed();
        assert_eq!(cached.allocated_bytes(), tree.allocated_bytes());
        compare(leaves, &nodes, &cached);
        let (fixed, allocations) = allocations_during(|| {
            MerkleTree::try_from_typed_leaves(leaves.iter().copied()).unwrap()
        });
        assert_eq!(allocations, usize::from(count != 0));
        assert_eq!(
            fixed.allocated_bytes(),
            MerkleTree::<u64>::application_node_allocation_bytes(count).unwrap()
        );
        compare(leaves, &nodes, &fixed);
        #[cfg(feature = "rayon")]
        {
            compare(leaves, &nodes, &pool.install(indexed));
            let parallel = MerkleTree::from_typed_leaves_parallel(leaves.iter().copied());
            compare(leaves, &nodes, &parallel);
            let capacity = if count == 0 { 0 } else { width * 2 - 1 };
            assert_eq!(parallel.nodes.capacity(), capacity);
        }
    }
}

/// Every kernel of this machine, the scalar one included, builds the same cache.
/// Processors without vector instructions take the scalar path for large trees too.
#[test]
fn every_kernel_wraps_and_reduces_large_trees_like_the_recursive_reference() {
    let all = inputs(20_000);
    for count in [32_usize, 33, 63, 64, 65, 257, 20_000] {
        let leaves = &all[..count];
        let width = count.next_power_of_two();
        let mut expected = vec![None; width - 1 + count];
        reference(leaves, width, 0, &mut expected).unwrap();
        for kernel in Kernel::available() {
            let mut nodes = vec![None; width - 1];
            nodes.extend(leaves.iter().copied().map(Some));
            batch::wrap(&mut nodes[width - 1..], kernel);
            batch::serial(&mut nodes, count, kernel);
            assert_eq!(nodes, expected, "{kernel:?}, count {count}");
        }
    }
}

/// Wire reconstruction must not apply the leaf domain twice. Check the
/// serialized bytes against a cache assembled entirely by the scalar oracle.
#[test]
fn wrapped_wire_leaves_rebuild_without_rewrapping_or_changing_limits() {
    use super::{MerkleHashScheme, SERIALIZED_MERKLE_TREE_MAX_LEAVES_V1};

    for count in [32_usize, 33, 257, 20_000] {
        let leaves = inputs(count);
        let width = count.next_power_of_two();
        let mut nodes = vec![None; width - 1 + count];
        reference(&leaves, width, 0, &mut nodes).unwrap();
        let plain = MerkleTree {
            hash_scheme: MerkleHashScheme::ApplicationV1,
            nodes,
        };
        let actual = leaves.into_iter().collect::<MerkleTree<_>>();
        let bytes = norito::encode_canonical(&actual).unwrap();
        assert_eq!(bytes, norito::encode_canonical(&plain).unwrap());
        let decoded = norito::decode_from_bytes::<MerkleTree<u64>>(&bytes).unwrap();
        assert_eq!(decoded.nodes, plain.nodes);
    }
    let oversized = inputs(SERIALIZED_MERKLE_TREE_MAX_LEAVES_V1 + 1);
    assert!(
        MerkleTree::from_serialized_parts(super::MERKLE_HASH_SCHEME_APPLICATION_V1, oversized)
            .is_err()
    );
}

/// A failed event projection must not be polled again after the first None.
#[test]
fn partial_subtree_stops_at_first_refusal_without_trusting_size_hints() {
    let data = inputs(130);
    for count in [0, 1, 31, 32, 33, 63, 64, 65, 127, 128, 129] {
        let mut calls = 0;
        let iter = std::iter::from_fn(|| {
            let i = calls;
            calls += 1;
            assert!(i <= count);
            (i < count).then(|| data[i])
        });
        let root = MerkleTree::root_from_typed_leaves(iter);
        assert_eq!(calls, count + 1);
        assert_eq!(
            root,
            data[..count]
                .iter()
                .copied()
                .collect::<MerkleTree<_>>()
                .root()
        );
    }
}

/// Verify refusal before any projection on allocation failure, and exact
/// serial cancellation at group boundaries and inside a group.
#[test]
fn refusal_precedes_projection_and_discards_incomplete_levels() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let count = 513_usize;
    let fixed = MerkleTree::<u64>::application_node_allocation_bytes(count).unwrap();
    let indexed = count.next_power_of_two() * 2 * size_of::<Option<Node>>();
    with_allocation_failure(fixed, || {
        let leaves = (0..count).map(|_| -> Node { panic!("allocation refused") });
        assert!(matches!(
            MerkleTree::try_from_typed_leaves(leaves),
            Err(MerkleError::AllocationUnavailable)
        ));
    });
    with_allocation_failure(indexed, || {
        assert!(
            MerkleTree::<u64>::try_from_indexed_leaves(count, |_| panic!("allocation refused"))
                .is_none()
        );
    });
    let leaf = inputs(1)[0];
    for stop in [0, 3, 4, 63, 64, 65, 511, 512] {
        let calls = AtomicUsize::new(0);
        let tree = MerkleTree::try_from_indexed_leaves(count, |i| {
            assert_eq!(calls.fetch_add(1, Ordering::Relaxed), i);
            (i != stop).then_some(leaf)
        });
        assert!(tree.is_none());
        assert_eq!(calls.load(Ordering::Relaxed), stop + 1);
    }
}
