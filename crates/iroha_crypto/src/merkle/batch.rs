//! Application-domain hashing over contiguous runs of complete siblings.
//! Only typed leaves are wrapped. Serialized leaves already contain the wrapper.
//! No hash scratch survives a call or grows with the caller's input.

use super::{Hash, HashOf, MerkleTree, TAG_MERKLE_INTERNAL_V1, TAG_MERKLE_LEAF_V1};
use crate::hash::lanes::{Kernel, WIDTH};

/// One perfect subtree fits in a fixed stack buffer. At this size 60 of its
/// 63 hashes are in full groups. Smaller trees stay on the scalar path.
const SUBTREE: usize = 32;

/// Width of a domain-tagged leaf message.
const LEAF: usize = TAG_MERKLE_LEAF_V1.len() + Hash::LENGTH;
/// Width of a domain-tagged pair message.
const PAIR: usize = TAG_MERKLE_INTERNAL_V1.len() + 2 * Hash::LENGTH;

/// Select once per known-size tree, before any level is partitioned.
pub(super) fn kernel(count: usize) -> Kernel {
    if count < SUBTREE {
        Kernel::SCALAR
    } else {
        Kernel::detected()
    }
}

/// Replace a dense range of raw typed leaves with their domain-separated nodes.
pub(super) fn wrap<T>(mut slots: &mut [Option<HashOf<T>>], kernel: Kernel) {
    if kernel != Kernel::SCALAR {
        let (groups, tail) = slots.as_chunks_mut::<WIDTH>();
        for group in groups {
            let mut messages = [[0; LEAF]; WIDTH];
            for (message, leaf) in messages.iter_mut().zip(group.iter()) {
                let (tag, payload) = message.split_at_mut(TAG_MERKLE_LEAF_V1.len());
                tag.copy_from_slice(TAG_MERKLE_LEAF_V1);
                payload.copy_from_slice(leaf.as_ref().expect("dense typed leaves").as_ref());
            }
            let digests = kernel.hash_four(messages.each_ref().map(<[u8; LEAF]>::as_slice));
            *group = digests.map(|digest| Some(HashOf::from_untyped_unchecked(digest)));
        }
        slots = tail;
    }
    for slot in slots {
        *slot = slot.as_ref().map(MerkleTree::leaf_hash);
    }
}

/// Reduce a dense range. The sole odd child, if present, is promoted by
/// the original scalar rule. No missing slot or padding byte is hashed.
pub(super) fn parents<T>(
    mut slots: &mut [Option<HashOf<T>>],
    mut children: &[Option<HashOf<T>>],
    kernel: Kernel,
) {
    debug_assert_eq!(slots.len(), children.len().div_ceil(2));
    if kernel != Kernel::SCALAR {
        while children.len() >= WIDTH * 2 {
            let (group, rest) = children.split_at(WIDTH * 2);
            let mut messages = [[0; PAIR]; WIDTH];
            for (message, pair) in messages.iter_mut().zip(group.chunks_exact(2)) {
                let (tag, payload) = message.split_at_mut(TAG_MERKLE_INTERNAL_V1.len());
                tag.copy_from_slice(TAG_MERKLE_INTERNAL_V1);
                let (left, right) = payload.split_at_mut(Hash::LENGTH);
                left.copy_from_slice(pair[0].as_ref().expect("dense left child").as_ref());
                right.copy_from_slice(pair[1].as_ref().expect("dense right child").as_ref());
            }
            let digests = kernel.hash_four(messages.each_ref().map(<[u8; PAIR]>::as_slice));
            let (output, tail) = slots.split_at_mut(WIDTH);
            for (slot, digest) in output.iter_mut().zip(digests) {
                *slot = Some(HashOf::from_untyped_unchecked(digest));
            }
            slots = tail;
            children = rest;
        }
    }
    for (slot, pair) in slots.iter_mut().zip(children.chunks(2)) {
        *slot = MerkleTree::pair_hash(pair[0].as_ref(), pair.get(1).and_then(Option::as_ref));
    }
}

/// Visit only the populated prefixes of each bottom-up level. All other slots
/// were initialized to None. The callback must finish before the next level.
pub(super) fn levels<T>(
    nodes: &mut [Option<HashOf<T>>],
    mut count: usize,
    mut reduce: impl FnMut(&mut [Option<HashOf<T>>], &[Option<HashOf<T>>]),
) {
    let mut width = count.next_power_of_two();
    while width > 1 {
        let (upper, lower) = nodes.split_at_mut(width - 1);
        width /= 2;
        let parents = count.div_ceil(2);
        reduce(&mut upper[width - 1..][..parents], &lower[..count]);
        count = parents;
    }
}

/// Build cached parents directly in the retained node array.
pub(super) fn serial<T>(nodes: &mut [Option<HashOf<T>>], count: usize, kernel: Kernel) {
    levels(nodes, count, |slots, children| {
        parents(slots, children, kernel)
    });
}

/// Carry a completed, aligned subtree into the same frontier used by a
/// single leaf. Each occupied slot is always the older (left) child.
fn push<T>(
    frontier: &mut [Option<HashOf<T>>],
    mut level: usize,
    mut node: HashOf<T>,
) -> Option<()> {
    loop {
        let slot = frontier.get_mut(level)?;
        if let Some(left) = slot.take() {
            node = MerkleTree::pair_hash(Some(&left), Some(&node))?;
            level = level.checked_add(1)?;
        } else {
            *slot = Some(node);
            return Some(());
        }
    }
}

/// Stream an arbitrary iterator, including non-fused fallible projections with
/// no lower size hint. Stop at the first None, even in a partial subtree.
pub(super) fn root<T>(leaves: impl Iterator<Item = HashOf<T>>) -> Option<HashOf<MerkleTree<T>>> {
    let mut frontier = [None; usize::BITS as usize];
    let kernel = Kernel::detected();
    if kernel == Kernel::SCALAR {
        for leaf in leaves {
            push(&mut frontier, 0, MerkleTree::leaf_hash(&leaf))?;
        }
    } else {
        let mut nodes = [None; 2 * SUBTREE - 1];
        let mut used = 0;
        for leaf in leaves {
            nodes[SUBTREE - 1 + used] = Some(leaf);
            used += 1;
            if used == SUBTREE {
                wrap(&mut nodes[SUBTREE - 1..], kernel);
                serial(&mut nodes, SUBTREE, kernel);
                push(&mut frontier, SUBTREE.ilog2() as usize, nodes[0]?)?;
                used = 0;
            }
        }
        // A partial group cannot enter the frontier at the full subtree height.
        for leaf in &nodes[SUBTREE - 1..][..used] {
            push(&mut frontier, 0, MerkleTree::leaf_hash(leaf.as_ref()?))?;
        }
    }
    let mut right = None;
    for left in frontier.into_iter().flatten() {
        right = Some(match right {
            None => left,
            Some(right) => MerkleTree::pair_hash(Some(&left), Some(&right))?,
        });
    }
    right.map(HashOf::transmute)
}
