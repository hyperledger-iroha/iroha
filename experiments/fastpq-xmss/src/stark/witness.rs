//! Logical rows for each leanXMSS signature, its public vote path and WOTS openings.

use lean_xmss::{
    LOG_LIFETIME, LeanXmssSignature as Signature,
    internals::{
        Adrs, CHAIN_LEN, Digest, N, PREFIX_LEN, PublicParam, TARGET_SUM, V, blocks, chain_adrs,
        codeword, digest_input, node_adrs, pk_public_param, pk_root, sig_chain_values, sig_path,
        sig_randomizer, wots_pk_adrs,
    },
};
use primitives::hash::{PAD_FIRST, PAD_LAST, RATE, STATE_LANES, digest_of, keccak_f, truncate};
use rayon::prelude::*;

use super::{
    ADDERS, CARRIES, LOCAL,
    public::{Statement, Tree, Vote},
};
use crate::schedule::Batch;

type State = [u64; STATE_LANES];
const LEAF: usize = 1 + V * (CHAIN_LEN - 1) - TARGET_SUM;
const LEAF_BLOCKS: usize = blocks(V * N);
const TREE: usize = LEAF + LEAF_BLOCKS;
const AUX: usize = TREE + LOG_LIFETIME;
const PUBLIC_LEAF: usize = AUX + 1;
const OPENINGS: usize = 141;
const OPENING_ROWS: usize = 8;
const _: () = assert!(LEAF == 81 && LEAF_BLOCKS == 13 && AUX == 126 && LOCAL == 160);
const _: () = assert!(V * N == OPENING_ROWS * 8 * STATE_LANES && OPENINGS + OPENING_ROWS <= LOCAL);

/// Keccak numbers bits little-endian within each lane.
fn lanes(bytes: [u8; 8 * STATE_LANES]) -> State {
    let words = bytes.as_chunks::<8>().0;
    std::array::from_fn(|i| u64::from_le_bytes(words[i]))
}

/// A single padded rate block with zero capacity.
fn single(input: &[u8]) -> State {
    debug_assert!(input.len() < RATE);
    let mut bytes = [0; 8 * STATE_LANES];
    bytes[..input.len()].copy_from_slice(input);
    bytes[input.len()] = PAD_FIRST;
    bytes[RATE - 1] ^= PAD_LAST;
    lanes(bytes)
}

/// Record each absorption before the permutation, carrying the entire previous
/// state forward between the 13 blocks of the WOTS public key.
fn record<const BLOCKS: usize>(
    output: &mut std::slice::IterMut<'_, State>,
    pp: &PublicParam,
    address: Adrs,
    payload: &[u8],
) -> Option<Digest> {
    let mut padded = [[0u8; RATE]; BLOCKS];
    let bytes = padded.as_flattened_mut();
    let end = PREFIX_LEN + payload.len();
    bytes[..N].copy_from_slice(pp);
    bytes[N..PREFIX_LEN].copy_from_slice(&address);
    bytes[PREFIX_LEN..end].copy_from_slice(payload);
    bytes[end] = PAD_FIRST;
    bytes[BLOCKS * RATE - 1] ^= PAD_LAST;
    let mut state = [0; STATE_LANES];
    for block in &padded {
        for (lane, chunk) in state.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane ^= u64::from_le_bytes(*chunk);
        }
        *output.next()? = state;
        keccak_f(&mut state);
    }
    Some(truncate(digest_of(&state)))
}

/// Pack only the carry bits of a balanced addition tree. All intermediate
/// sum bits are linear combinations of the original digits and these bits.
pub(super) fn additions(digits: &[u8; V]) -> State {
    let mut state = [0u64; STATE_LANES];
    let mut at = 0;
    let mut sums = *digits;
    for (count, width) in ADDERS {
        for i in 0..count / 2 {
            let (a, b) = (sums[2 * i], sums[2 * i + 1]);
            let sum = a + b;
            let carry = (a & b) | ((a | b) & !sum);
            for j in 0..width {
                state[at / 64] |= u64::from((carry >> j) & 1) << (at % 64);
                at += 1;
            }
            sums[i] = sum;
        }
        if count % 2 != 0 {
            sums[count / 2] = sums[count - 1];
        }
    }
    debug_assert_eq!(at, CARRIES);
    debug_assert_eq!(usize::from(sums[0]), TARGET_SUM);
    state
}

fn vote(vote: &Vote<'_>, sig: &Signature, states: &mut [State]) -> Option<Digest> {
    let pp = pk_public_param(vote.key);
    let root = pk_root(vote.key);
    let e = vote.index;
    if sig.leaf_index() != e {
        return None;
    }
    let mut output = states[..TREE + vote.levels].iter_mut();
    let mut message = single(&digest_input(
        sig_randomizer(sig),
        pp,
        root,
        e,
        &vote.message,
    ));
    *output.next()? = message;
    keccak_f(&mut message);
    let digits = codeword(&digest_of(&message))?;
    let openings = sig_chain_values(sig);
    let mut ends = *openings;
    for (i, (end, digit)) in ends.iter_mut().zip(digits).enumerate() {
        // The target sum fixes the total at 80 even when individual chains
        // have no active steps. There is no placeholder for a skipped step.
        for j in usize::from(digit)..CHAIN_LEN - 1 {
            *end = record::<1>(&mut output, pp, chain_adrs(e, i, j), end)?;
        }
    }
    let mut value = record::<LEAF_BLOCKS>(&mut output, pp, wots_pk_adrs(e), ends.as_flattened())?;
    let mut index = e;
    for (z, &sibling) in sig_path(sig).iter().take(vote.levels).enumerate() {
        let children = if index & 1 == 0 {
            [value, sibling]
        } else {
            [sibling, value]
        };
        index >>= 1;
        value = record::<1>(
            &mut output,
            pp,
            node_adrs(z + 1, index),
            children.as_flattened(),
        )?;
    }
    if output.len() != 0 || (vote.levels == LOG_LIFETIME && value != *root) {
        return None;
    }
    states[AUX] = additions(&digits);
    states[PUBLIC_LEAF] = single(&vote.leaf());
    // Retain all 80 original signature values, including those whose chains
    // were already at their ends. Each state holds ten consecutive digests.
    let packed = openings.as_flattened().as_chunks::<{ 8 * STATE_LANES }>().0;
    for (row, bytes) in states[OPENINGS..OPENINGS + OPENING_ROWS]
        .iter_mut()
        .zip(packed)
    {
        *row = lanes(*bytes);
    }
    Some(value)
}

/// Votes and their public paths follow descending path length. Signatures
/// and merge targets retain QC-major indexing. Unused rows remain zero.
pub(super) fn inputs(batch: &Batch, signatures: &[Signature]) -> Option<(Statement, Vec<State>)> {
    let tree = Tree::new(batch)?;
    if tree.statement.count != signatures.len() || PUBLIC_LEAF + 1 + tree.parents.len() > OPENINGS {
        return None;
    }
    let mut states = vec![[0; STATE_LANES]; signatures.len().checked_mul(LOCAL)?];
    states
        .par_chunks_exact_mut(LOCAL)
        .enumerate()
        .try_for_each(|(rank, chunk)| {
            let slot = tree.order[rank];
            let v = &tree.votes[slot];
            let value = vote(v, &signatures[slot], chunk)?;
            if v.levels < LOG_LIFETIME && value != sig_path(&signatures[v.target])[v.levels] {
                return None;
            }
            let mut node = rank;
            for (row, level) in chunk[PUBLIC_LEAF + 1..OPENINGS]
                .iter_mut()
                .zip(&tree.parents)
            {
                node >>= 1;
                *row = single(&level[node]);
            }
            Some(())
        })?;
    // Each retiring right subtree must also have received the correct
    // left digest and the same upper path as its owner. Check all redundant
    // signature bytes without rehashing a single shared parent.
    let mut rank_of = vec![0; tree.order.len()];
    for (rank, &slot) in tree.order.iter().enumerate() {
        rank_of[slot] = rank;
    }
    for (v, sig) in tree.votes.iter().zip(signatures) {
        let j = v.levels;
        if j < LOG_LIFETIME {
            let owner = states[rank_of[v.target] * LOCAL + TREE + j].map(u64::to_le_bytes);
            let path = sig_path(sig);
            if path[j] != owner.as_flattened()[PREFIX_LEN..PREFIX_LEN + N]
                || path[j + 1..] != sig_path(&signatures[v.target])[j + 1..]
            {
                return None;
            }
        }
    }
    Some((tree.statement, states))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lean_xmss::internals::{chain_ends, message_digest, wots_pk};

    #[test]
    fn every_tree_carry_matches_binary_addition() {
        // Include a short final group and carries across byte boundaries.
        let mut digits = [3; V];
        digits[40..].fill(1);
        let state = additions(&digits);
        let mut values = digits.to_vec();
        let mut offset = 0;
        let mut width = 2;
        while values.len() > 1 {
            let mut parents = Vec::new();
            for pair in values.chunks(2) {
                let &[a, b] = pair else {
                    parents.push(pair[0]);
                    continue;
                };
                let mut carry = 0;
                for bit in 0..width {
                    carry = (((a >> bit) & 1) + ((b >> bit) & 1) + carry) >> 1;
                    assert_eq!((state[offset / 64] >> (offset % 64)) & 1, u64::from(carry));
                    offset += 1;
                }
                parents.push(a + b);
            }
            values = parents;
            width += 1;
        }
        assert_eq!(values, [160]);
        assert_eq!(offset, CARRIES);
    }

    #[test]
    fn pre_states_match_upstream_chain_leaf_and_root_in_rank_order() {
        let (batch, signatures) = crate::fixture::generate(4, 2);
        let (statement, states) = inputs(&batch, &signatures).unwrap();
        assert_eq!(states.len(), 6 * LOCAL);
        assert_eq!(Some(statement), super::super::public::prepare(&batch));
        let tree = Tree::new(&batch).unwrap();
        assert_eq!(tree.order, [0, 1, 2, 5, 3, 4]);
        let mut seen_digits = [false; CHAIN_LEN];
        let jobs = batch.jobs();
        for (rank, &slot) in tree.order.iter().enumerate() {
            let (_, seat, message) = jobs[slot];
            let sig = &signatures[slot];
            let pp = pk_public_param(&batch.keys[seat]);
            let root = pk_root(&batch.keys[seat]);
            let e = sig.leaf_index();
            let digest = message_digest(sig_randomizer(sig), pp, root, e, &message);
            let digits = codeword(&digest).unwrap();
            let ends = chain_ends(pp, e, &digits, sig_chain_values(sig));
            let rows = &states[rank * LOCAL..][..LOCAL];
            let after = |mut state: State| {
                keccak_f(&mut state);
                digest_of(&state)
            };
            assert_eq!(after(rows[0]), digest);
            assert_eq!(rows[126], additions(&digits));
            let mut next = 1;
            for (i, digit) in digits.into_iter().enumerate() {
                seen_digits[usize::from(digit)] = true;
                let mut value = sig_chain_values(sig)[i];
                for j in usize::from(digit)..3 {
                    let raw = rows[next].map(u64::to_le_bytes);
                    let bytes = raw.as_flattened();
                    assert_eq!(&bytes[..20], pp);
                    assert_eq!(&bytes[20..42], &chain_adrs(e, i, j));
                    assert_eq!(&bytes[42..62], &value);
                    assert_eq!(bytes[62], PAD_FIRST);
                    assert_eq!(bytes[RATE - 1], PAD_LAST);
                    value = truncate(after(rows[next]));
                    next += 1;
                }
                assert_eq!(value, ends[i]);
            }
            assert_eq!(next, 81);
            assert_eq!(digits.iter().copied().sum::<u8>(), 160);
            let first = rows[81].map(u64::to_le_bytes);
            assert_eq!(&first.as_flattened()[..20], pp);
            assert_eq!(&first.as_flattened()[20..42], &wots_pk_adrs(e));
            let mut value: Digest = truncate(after(rows[93]));
            assert_eq!(value, wots_pk(pp, e, &ends));
            let mut index = e;
            let v = &tree.votes[slot];
            for (level, row) in rows[TREE..TREE + v.levels].iter().enumerate() {
                let raw = row.map(u64::to_le_bytes);
                let bytes = raw.as_flattened();
                let at = 42 + (index as usize & 1) * N;
                assert_eq!(&bytes[at..at + N], &value);
                index >>= 1;
                assert_eq!(&bytes[..20], pp);
                assert_eq!(&bytes[20..42], &node_adrs(level + 1, index));
                value = truncate(after(*row));
            }
            let expected = if v.levels == LOG_LIFETIME {
                *root
            } else {
                sig_path(&signatures[v.target])[v.levels]
            };
            assert_eq!(value, expected);
            assert!(rows[TREE + v.levels..AUX].iter().all(|s| *s == [0; 25]));

            assert_eq!(rows[127], single(&v.leaf()));
            let mut child = after(rows[127]);
            for (level, row) in rows[128..131].iter().enumerate() {
                let at = 2 + ((rank >> level) & 1) * 32;
                let raw = row.map(u64::to_le_bytes);
                assert_eq!(&raw.as_flattened()[at..at + 32], &child);
                child = after(*row);
            }
            assert_eq!(child, statement.root);
            assert!(rows[131..141].iter().all(|s| *s == [0; 25]));
            for (i, row) in rows[141..149].iter().enumerate() {
                let raw = row.map(u64::to_le_bytes);
                assert_eq!(
                    raw.as_flattened(),
                    sig_chain_values(sig)[i * 10..][..10].as_flattened()
                );
            }
            assert!(rows[149..].iter().all(|s| *s == [0; 25]));
        }
        assert_eq!(seen_digits, [true; CHAIN_LEN]);
    }

    #[test]
    fn witness_rejects_mismatched_inputs_and_invalid_paths() {
        let (batch, mut signatures) = crate::fixture::generate(4, 3);
        assert!(inputs(&batch, &signatures).is_some());
        assert!(inputs(&batch, &signatures[1..]).is_none());
        signatures.swap(0, 1);
        assert!(inputs(&batch, &signatures).is_none());
        signatures.swap(0, 1);
        let mut wrong_index = signatures.clone();
        let mut bytes = wrong_index[0].to_bytes();
        bytes[3] ^= 1;
        wrong_index[0] = Signature::from_bytes(&bytes);
        assert!(inputs(&batch, &wrong_index).is_none());
        let tree = Tree::new(&batch).unwrap();
        let (slot, v) = tree
            .votes
            .iter()
            .enumerate()
            // Exercise an owner whose state moved away from its QC-major slot.
            .find(|(_, v)| v.levels < LOG_LIFETIME && tree.order[v.target] != v.target)
            .unwrap();
        // Both sides of a merge and the discarded tail are still checked.
        for (i, level) in [
            (slot, v.levels),
            (v.target, v.levels),
            (slot, LOG_LIFETIME - 1),
        ] {
            let mut changed = signatures.clone();
            let mut bytes = changed[i].to_bytes();
            let pos = bytes.len() - (LOG_LIFETIME - level) * N;
            bytes[pos] ^= 1;
            changed[i] = Signature::from_bytes(&bytes);
            assert!(inputs(&batch, &changed).is_none());
        }
        let mut corrupted = signatures[0].to_bytes();
        *corrupted.last_mut().unwrap() ^= 1;
        signatures[0] = Signature::from_bytes(&corrupted);
        assert!(inputs(&batch, &signatures).is_none());
    }
}
