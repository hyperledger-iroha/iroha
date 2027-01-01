//! Bind the ordered Commit votes and their shared XMSS authentication paths
//! to one public Merkle root, using only the independently supplied schedule.

use iroha_sumeragi::types::quorum;
use lean_xmss::{LOG_LIFETIME, LeanXmssPublicKey as Key, MESSAGE_LEN, Message, PUB_KEY_SIZE};
use primitives::hash::{Hash, OUT_LEN, hash_many};

use crate::fixture::Batch;

const LEAF_BYTES: usize =
    2 + PUB_KEY_SIZE + MESSAGE_LEN + 3 * size_of::<u32>() + 2 * size_of::<[u16; 4]>();
const NODE_BYTES: usize = 2 + 2 * OUT_LEN;
const _: () = assert!(LEAF_BYTES == 110 && NODE_BYTES == 66 && LOG_LIFETIME == 32);

/// Derived from the expected batch, independently of the proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Statement {
    pub(super) count: usize,
    pub(super) root: Hash,
    /// The first `widths[d]` ranks own the parents at level `d + 1`.
    pub(super) widths: [u16; 32],
}

#[derive(Clone, Copy)]
pub(super) struct Vote<'a> {
    pub(super) key: &'a Key,
    pub(super) message: Message,
    pub(super) index: u32,
    /// Number of consecutive parent levels owned by this vote from the leaf up.
    pub(super) levels: usize,
    /// Bit l-1 means another active vote supplies the right child at level l.
    pub(super) merges: u32,
    /// Global receiving slot for the last owned parent, or zero at the root.
    pub(super) target: usize,
    slot: usize,
}

/// Four low-nibble-first one-hot words, in little-endian byte order.
fn ordinal(slot: usize) -> [[u8; 2]; 4] {
    std::array::from_fn(|i| (1u16 << ((slot >> (4 * i)) & 15)).to_le_bytes())
}

impl Vote<'_> {
    /// The two-byte leaf domain is [0, 0]. Only the index uses XMSS byte order.
    pub(super) fn leaf(&self) -> [u8; LEAF_BYTES] {
        let mut leaf = [0; LEAF_BYTES];
        leaf[2..42].copy_from_slice(&self.key.to_bytes());
        leaf[42..82].copy_from_slice(&self.message);
        leaf[82..86].copy_from_slice(&self.index.to_be_bytes());
        let mask = u32::MAX >> (LOG_LIFETIME - self.levels);
        leaf[86..90].copy_from_slice(&mask.to_le_bytes());
        leaf[90..94].copy_from_slice(&self.merges.to_le_bytes());
        leaf[94..102].copy_from_slice(ordinal(self.slot).as_flattened());
        leaf[102..110].copy_from_slice(ordinal(self.target).as_flattened());
        leaf
    }
}

/// For each key, collapse adjacent active siblings in increasing index order.
/// A node keeps its leftmost selected descendant as owner. Its right child
/// supplies a digest and retires exactly once, so each owner has a prefix.
fn plan(batch: &Batch) -> Option<Vec<Vote<'_>>> {
    let groups = batch.schedule()?;
    let q = quorum(batch.keys.len());
    let count = q.checked_mul(batch.commits.len())?;
    u16::try_from(count.checked_sub(1)?).ok()?;
    let mut ordered = vec![None; count];
    for (key, group) in batch.keys.iter().zip(groups) {
        let mut active = Vec::with_capacity(group.len());
        for (slot, message) in group {
            // The fixture reserves the even leaf of each height for Prepare.
            let height = batch.commits.get(slot / q)?.height;
            let index = height.checked_sub(1)?.checked_mul(2)?.checked_add(1)?;
            let index = u32::try_from(index).ok()?;
            *ordered.get_mut(slot)? = Some(Vote {
                key,
                message,
                index,
                levels: LOG_LIFETIME,
                merges: 0,
                target: 0,
                slot,
            });
            active.push((index, slot));
        }
        // All selected leaves are odd, so each owns at least its first
        // parent. Shifting one bit at a time handles the root at level 32.
        for depth in 0..LOG_LIFETIME {
            if active.len() <= 1 {
                break;
            }
            let mut written = 0usize;
            for read in 0..active.len() {
                let (index, slot) = active[read];
                let parent = index >> 1;
                if written > 0 && active[written - 1].0 == parent {
                    let owner = active[written - 1].1;
                    ordered[owner].as_mut()?.merges |= 1u32 << depth;
                    let child = ordered[slot].as_mut()?;
                    child.levels = depth;
                    child.target = owner;
                } else {
                    active[written] = (parent, slot);
                    written += 1;
                }
            }
            active.truncate(written);
        }
    }
    ordered.into_iter().collect()
}

/// Count distinct parent hashes and the sibling digests outside the selected
/// subtrees. Each parent without a merge needs exactly one frontier sibling.
pub(crate) fn counts(batch: &Batch) -> Option<(usize, usize)> {
    let votes = plan(batch)?;
    let parents = votes.iter().map(|v| v.levels).sum::<usize>();
    let merges = votes
        .iter()
        .map(|v| v.merges.count_ones() as usize)
        .sum::<usize>();
    Some((parents, parents - merges))
}

/// Each level holds the preimages of its parents, starting one level above the leaves.
pub(super) struct Tree<'a> {
    /// Votes and their merge targets retain their original QC slot numbers.
    pub(super) votes: Vec<Vote<'a>>,
    /// Original slot at each physical rank in the public tree.
    pub(super) order: Vec<usize>,
    pub(super) parents: Vec<Vec<[u8; NODE_BYTES]>>,
    pub(super) statement: Statement,
}

impl<'a> Tree<'a> {
    pub(super) fn new(batch: &'a Batch) -> Option<Self> {
        let votes = plan(batch)?;
        let count = votes.len();
        // Stable counting sort puts every level's owners in a prefix
        // while keeping original QC order within ties. Each bucket starts
        // after all longer paths. Those starting positions are also the
        // counts of active votes at the next level.
        let mut next = [0usize; LOG_LIFETIME];
        for vote in &votes {
            next[vote.levels - 1] += 1;
        }
        let mut active = 0;
        let mut widths = [0; LOG_LIFETIME];
        for i in (0..LOG_LIFETIME).rev() {
            let size = next[i];
            next[i] = active;
            active += size;
            widths[i] = u16::try_from(active).ok()?;
        }
        let mut order = vec![0; count];
        for (slot, vote) in votes.iter().enumerate() {
            let rank = &mut next[vote.levels - 1];
            order[*rank] = slot;
            *rank += 1;
        }
        let leaves = order
            .iter()
            .map(|&slot| votes[slot].leaf())
            .collect::<Vec<_>>();
        // Absent leaves are zero digests. All internal nodes, including those
        // above two absent children, use the [1, 0] domain and ordered children.
        let mut hashes = vec![[0; OUT_LEN]; count.checked_next_power_of_two()?];
        hash_many(
            leaves.as_flattened(),
            LEAF_BYTES,
            hashes[..count].as_flattened_mut(),
        );
        let mut parents = Vec::new();
        while hashes.len() > 1 {
            let mut level = vec![[0; NODE_BYTES]; hashes.len() / 2];
            for (node, pair) in level.iter_mut().zip(hashes.as_chunks::<2>().0) {
                node[0] = 1;
                node[2..].copy_from_slice(pair.as_flattened());
            }
            hashes.truncate(level.len());
            hash_many(level.as_flattened(), NODE_BYTES, hashes.as_flattened_mut());
            parents.push(level);
        }
        Some(Self {
            votes,
            order,
            parents,
            statement: Statement {
                count,
                root: hashes[0],
                widths,
            },
        })
    }
}

/// Compute the verifier's public statement without reading any signatures.
pub(crate) fn prepare(batch: &Batch) -> Option<Statement> {
    Some(Tree::new(batch)?.statement)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::fixture::generate;
    use primitives::hash::hash;

    #[test]
    fn root_commits_to_exact_slots_and_zero_padded_leaves() {
        let (batch, _) = generate(4, 2);
        let mut leaves = [[0; 32]; 8];
        for (slot, seat, message) in batch.jobs() {
            let index = if slot < 3 { 1u32 } else { 3u32 };
            // Seats 1 and 2 sign at both heights. Slots 3 and 4 feed their
            // first parents to slots 1 and 2 at the second level.
            let mask = [u32::MAX, u32::MAX, u32::MAX, 1, 1, u32::MAX][slot];
            let merges = [0u32, 2, 2, 0, 0, 0][slot];
            let target = [0, 0, 0, 1, 2, 0][slot];
            leaves[slot] = hash(
                &[
                    &[0, 0][..],
                    &batch.keys[seat].to_bytes(),
                    &message,
                    &index.to_be_bytes(),
                    &mask.to_le_bytes(),
                    &merges.to_le_bytes(),
                    &[1 << slot, 0, 1, 0, 1, 0, 1, 0],
                    &[1 << target, 0, 1, 0, 1, 0, 1, 0],
                ]
                .concat(),
            );
        }
        let parent = |left: Hash, right: Hash| hash(&[&[1, 0][..], &left, &right].concat());
        let [a, b, c, d, e, f, g, h] = leaves;
        // The fourth full-length path belongs to slot 5, ahead of slots
        // 3 and 4. The two absent leaves remain on the right.
        let root = parent(
            parent(parent(a, b), parent(c, f)),
            parent(parent(d, e), parent(g, h)),
        );
        let mut widths = [4; 32];
        widths[0] = 6;
        assert_eq!(
            prepare(&batch),
            Some(Statement {
                count: 6,
                root,
                widths
            })
        );
        let tree = Tree::new(&batch).unwrap();
        assert_eq!(tree.order, [0, 1, 2, 5, 3, 4]);
        for (rank, &slot) in tree.order.iter().enumerate() {
            let mut child = leaves[slot];
            assert_eq!(hash(&tree.votes[slot].leaf()), child);
            for (depth, level) in tree.parents.iter().enumerate() {
                let node = &level[rank >> (depth + 1)];
                let offset = 2 + ((rank >> depth) & 1) * OUT_LEN;
                assert_eq!(&node[offset..offset + OUT_LEN], &child);
                child = hash(node);
            }
            assert_eq!(child, root);
        }
        assert_eq!(counts(&batch), Some((130, 128)));
        let mut changed = batch;
        changed.commits[1].view += 1;
        assert_ne!(prepare(&changed).unwrap().root, root);
    }

    #[test]
    fn masks_and_ordinals_cover_all_merge_depths() {
        assert_eq!(ordinal(0xf807), [[128, 0], [1, 0], [0, 1], [0, 128]]);
        let (mut batch, _) = generate(4, 2);
        for depth in 1..32 {
            // Adjacent heights straddle a power-of-two subtree boundary.
            batch.commits[0].height = 1u64 << (depth - 1);
            batch.commits[1].height = batch.commits[0].height + 1;
            let votes = plan(&batch).unwrap();
            for (owner, child) in [(1, 3), (2, 4)] {
                assert_eq!(votes[owner].levels, 32);
                assert_eq!(votes[owner].merges, 1u32 << depth);
                assert_eq!(votes[owner].target, 0);
                assert_eq!(votes[child].levels, depth);
                assert_eq!(votes[child].target, owner);
                assert_eq!(votes[child].merges, 0);
                assert_eq!(
                    &votes[child].leaf()[86..90],
                    &((1u32 << depth) - 1).to_le_bytes()
                );
                assert_eq!(&votes[owner].leaf()[86..90], &[255; 4]);
            }
        }
    }

    #[test]
    fn each_selected_parent_has_one_owner_and_each_missing_sibling_is_counted() {
        let (mut batch, _) = generate(7, 4);
        let templates = batch.commits.clone();
        for count in [1, 3, 16, 64, 256] {
            batch.commits = templates.iter().cycle().take(count).cloned().collect();
            for (i, commit) in batch.commits.iter_mut().enumerate() {
                commit.height = i as u64 + 1;
            }
            let tree = Tree::new(&batch).unwrap();
            let votes = &tree.votes;
            let mut parents = 0;
            let mut frontier = 0;
            let mut owners: [BTreeSet<usize>; 32] = std::array::from_fn(|_| BTreeSet::new());
            for group in batch.schedule().unwrap() {
                let mut nodes = group
                    .into_iter()
                    .map(|(slot, _)| {
                        let index = 2 * (slot / quorum(batch.keys.len())) as u32 + 1;
                        (index, slot)
                    })
                    .collect::<BTreeMap<_, _>>();
                for (depth, selected) in owners.iter_mut().enumerate() {
                    let mut next = BTreeMap::new();
                    for (&index, &slot) in &nodes {
                        let owner = *next.entry(index / 2).or_insert(slot);
                        if owner == slot {
                            assert!(votes[slot].levels > depth);
                            let sibling = nodes.contains_key(&(index ^ 1));
                            assert_eq!(votes[slot].merges & (1 << depth) != 0, sibling);
                            frontier += usize::from(!sibling);
                        } else {
                            assert_eq!(votes[slot].levels, depth);
                            assert_eq!(votes[slot].target, owner);
                        }
                    }
                    parents += next.len();
                    selected.extend(next.values().copied());
                    nodes = next;
                }
                if let Some(&owner) = nodes.get(&0) {
                    assert_eq!((votes[owner].levels, votes[owner].target), (32, 0));
                }
            }
            // Independent per-key parent sets must equal the physical
            // rank prefixes, including at sparse upper levels.
            let widths = tree.statement.widths;
            assert_eq!(usize::from(widths[0]), votes.len());
            assert!(widths.windows(2).all(|w| w[0] >= w[1]));
            assert_eq!(widths.into_iter().map(usize::from).sum::<usize>(), parents);
            for (width, expected) in widths.into_iter().zip(owners) {
                assert_eq!(usize::from(width), expected.len());
                let prefix = &tree.order[..usize::from(width)];
                assert_eq!(prefix.iter().copied().collect::<BTreeSet<_>>(), expected);
            }
            for pair in tree.order.windows(2) {
                if votes[pair[0]].levels == votes[pair[1]].levels {
                    assert!(pair[0] < pair[1]);
                }
            }
            assert_eq!(counts(&batch), Some((parents, frontier)));
        }
    }

    #[test]
    fn rejects_bad_schedules_and_heights_outside_xmss_lifetime() {
        let (mut batch, _) = generate(4, 1);
        batch.commits[0].height = 1 << 31;
        let tree = Tree::new(&batch).unwrap();
        assert!(tree.votes.iter().all(|v| v.index == u32::MAX));
        for height in [0, (1 << 31) + 1, u64::MAX] {
            batch.commits[0].height = height;
            assert!(prepare(&batch).is_none());
            assert_eq!(counts(&batch), None);
        }
        batch.commits.clear();
        assert!(prepare(&batch).is_none());
    }
}
