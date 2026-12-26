//! Share three top levels of a binary tree among all queries. Each path
//! still supplies every sibling. The four high-bit pairs are common to the
//! initial trees and all three folds because FRI drops only low bits.

use super::*;
use plonky2::hash::hash_types::MerkleCapTarget;

const DEPTH: usize = 3;
const BASE: usize = 1 << DEPTH;
pub(super) struct Top([Hash; 2 * BASE]);
pub(super) struct Visits([BoolTarget; 4]);

impl Visits {
    pub(super) fn new(b: &mut B) -> Self {
        Self([b._false(); 4])
    }
    pub(super) fn add(&mut self, b: &mut B, bits: &[BoolTarget]) {
        let hi = bits[BITS - 1];
        let lo = bits[BITS - 2];
        let high = [b.not(hi), hi];
        let low = [b.not(lo), lo];
        for (i, flag) in self.0.iter_mut().enumerate() {
            let match_pair = b.and(high[i >> 1], low[i & 1]);
            *flag = b.or(*flag, match_pair);
        }
    }
}

impl Top {
    pub(super) fn new(b: &mut B, root: Hash) -> Self {
        let mut heap = [root; 2 * BASE];
        for child in &mut heap[2..] {
            *child = b.add_virtual_hash();
        }
        Self(heap)
    }

    pub(super) fn verify(
        &self,
        b: &mut B,
        leaf: Vec<Target>,
        bits: &[BoolTarget],
        path: &MerkleProofTarget,
    ) {
        let n = bits.len();
        assert_eq!(path.siblings.len(), n);
        let (lower, upper) = path.siblings.split_at(n - DEPTH);
        // This also constrains the computed lower digest to the selected
        // frontier node, using the original three most significant bits.
        b.verify_merkle_proof_to_cap::<H>(
            leaf,
            bits,
            &MerkleCapTarget(self.0[BASE..].to_vec()),
            &MerkleProofTarget {
                siblings: lower.to_vec(),
            },
        );
        for (depth, &sibling) in (1..=DEPTH).rev().zip(upper) {
            let start = 1 << depth;
            let pos = b.le_sum(bits[n - depth..].iter());
            let siblings = (0..start).map(|j| self.0[start + (j ^ 1)]).collect();
            let expected = b.random_access_hash(pos, siblings);
            b.connect_hashes(sibling, expected);
        }
    }

    pub(super) fn finish(&self, b: &mut B, visits: &Visits) {
        // A subtree seen only as a sibling authenticates its digest, not
        // its children. Every traversed branch MUST be recompressed.
        let q = visits.0;
        let used = [b.or(q[0], q[1]), b.or(q[2], q[3]), q[0], q[1], q[2], q[3]];
        for i in 1..BASE {
            let input = self.0[i * 2..i * 2 + 2]
                .iter()
                .flat_map(|x| x.elements)
                .collect();
            // Two digests fill exactly one rate block, as in H::two_to_one.
            let digest = b.hash_n_to_hash_no_pad::<H>(input);
            if i == 1 {
                b.connect_hashes(digest, self.0[1]);
            } else {
                for (a, t) in digest.elements.into_iter().zip(self.0[i].elements) {
                    b.conditional_assert_eq(used[i - 2].target, a, t);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Assignment([Option<Digest>; 2 * BASE]);
impl Assignment {
    pub(super) fn path(&mut self, mut position: usize, leaf: &[F], path: &[Digest]) -> Result<()> {
        ensure!(path.len() >= DEPTH && position < 1 << path.len());
        let mut current = H::hash_leaf(leaf);
        for (height, &sibling) in path.iter().enumerate() {
            let depth = path.len() - height;
            if depth <= DEPTH {
                let node = (1 << depth) + position;
                for (at, value) in [(node, current), (node ^ 1, sibling)] {
                    ensure!(
                        self.0[at].is_none_or(|d| d == value),
                        "inconsistent Merkle frontier"
                    );
                    self.0[at] = Some(value);
                }
            }
            current = if position & 1 == 0 {
                H::two_to_one(current, sibling)
            } else {
                H::two_to_one(sibling, current)
            };
            position >>= 1;
        }
        Ok(())
    }
    pub(super) fn set(&self, pw: &mut PartialWitness<F>, top: &Top) -> Result<()> {
        for (&target, value) in top.0[2..].iter().zip(&self.0[2..]) {
            // No child preimages are needed below an unvisited sibling.
            pw.set_hash_target(target, value.unwrap_or_default())?;
        }
        Ok(())
    }
}

#[test]
fn sparse_and_full_frontiers_follow_the_same_tree() -> Result<()> {
    // Exercise every nonempty set of high-bit pairs, including queries
    // confined to a single fourth of the tree. No proof fixtures are needed.
    let rows: Vec<_> = (0..16).map(|i| [F::from_canonical_usize(i); 5]).collect();
    let mut heap = [Digest::ZERO; 32];
    for (h, leaf) in heap[16..].iter_mut().zip(&rows) {
        *h = H::hash_leaf(leaf);
    }
    for i in (1..16).rev() {
        heap[i] = H::two_to_one(heap[i * 2], heap[i * 2 + 1]);
    }
    let mut b = B::new(crate::suite::config());
    let root = b.constant_hash(heap[1]);
    let mut pw = PartialWitness::new();
    for mask in 1..16 {
        let tree = Top::new(&mut b, root);
        let mut visits = Visits::new(&mut b);
        let mut assignment = Assignment::default();
        for (i, row) in rows.iter().enumerate() {
            if mask & (1 << (i / 4)) == 0 {
                continue;
            }
            let siblings: Vec<_> = (0..4).map(|s| heap[((i + 16) >> s) ^ 1]).collect();
            assignment.path(i, row, &siblings)?;
            let bits: Vec<_> = (0..4).map(|j| b.constant_bool(i & (1 << j) != 0)).collect();
            let mut original = vec![b._false(); BITS - 4];
            original.extend_from_slice(&bits);
            visits.add(&mut b, &original);
            let leaf = b.constants(row);
            let path = MerkleProofTarget {
                siblings: siblings.iter().map(|&h| b.constant_hash(h)).collect(),
            };
            tree.verify(&mut b, leaf, &bits, &path);
        }
        assignment.set(&mut pw, &tree)?;
        tree.finish(&mut b, &visits);
        for (i, flag) in visits.0.iter().enumerate() {
            let expected = b.constant_bool(mask & (1 << i) != 0);
            b.connect(flag.target, expected.target);
        }
    }
    let data = b.build_with_options::<Config>(false);
    generate_partial_witness(pw, &data.prover_only, &data.common)?;
    Ok(())
}
