//! AMX proofs: the sparse-Merkle path of a record's write, the certified block that commits it,
//! and the record and handoff proofs relayed between instances (§11.4, §11.6, §11.7).
//!
//! The write set of a block is the canonical last-write-wins set of its execution witness. Its
//! root (`ExecutionCommitment::ordinary_writes_root`, part of the certified result `R`) is a
//! binary sparse Merkle tree of depth 256 over `H(key)`: a leaf is `H(0x00 ‖ H(key) ‖ H(value))`,
//! an inner node `H(0x01 ‖ left ‖ right)`, an empty subtree `H("")`, and the node at depth `L`
//! branches on bit `L` of `H(key)` (bit `i` is bit `i mod 8` of byte `i / 8`).

use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{AmxError, AmxRecordV1};
use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize, block::CommitCertificate,
    sumeragi_finality::CertifiedResultV1,
};

/// Depth of the write-set tree.
const DEPTH: usize = 256;
/// Largest canonical core header accepted in a proof.
pub const MAX_AMX_HEADER_BYTES: usize = 8 * 1024;
/// Finite canonical `CommitQC` frame bound for the exact-quorum BLS proof reader.
pub const MAX_AMX_QC_BYTES: usize = 128 * 1024;

fn empty() -> Hash {
    Hash::new([])
}

pub(super) fn leaf(path: &[u8; 32], value: &[u8]) -> Hash {
    let value = Hash::new(value);
    Hash::new_from_chunks(&[&[0], path, value.as_ref()])
}

pub(super) fn node(left: &[u8; 32], right: &[u8; 32]) -> Hash {
    Hash::new_from_chunks(&[&[1], left, right])
}

fn bit(path: &[u8; 32], index: usize) -> bool {
    path[index / 8] & (1 << (index % 8)) != 0
}

/// Lexicographic order of these bytes is the tree's LSB-first branch order.
pub(super) fn tree_order(path: [u8; 32]) -> [u8; 32] {
    path.map(u8::reverse_bits)
}

/// The sparse-Merkle path of one write: the non-empty siblings from the leaf level up, and a
/// bitmap of the levels that have one (bit `l` of the map = level `l`, the leaf level is 0).
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxWriteProofV1")]
pub struct AmxWriteProofV1 {
    /// Levels with a non-empty sibling.
    #[norito(
        with = "crate::json_helpers::fixed_bytes_hex",
        bounded_with = "crate::json_helpers::fixed_bytes_hex::serialize_bounded"
    )]
    pub present: [u8; 32],
    /// The non-empty siblings, leaf level first.
    pub siblings: Vec<[u8; 32]>,
}

impl AmxWriteProofV1 {
    /// The root this path proves for the write `(key, value)`.
    ///
    /// # Errors
    /// The sibling count differs from the bitmap or a sibling lacks the chain hash marker.
    pub fn root(&self, key: &[u8], value: &[u8]) -> Result<Hash, AmxError> {
        let present = self
            .present
            .iter()
            .map(|byte| byte.count_ones() as usize)
            .sum::<usize>();
        if present != self.siblings.len() {
            return Err(AmxError::Proof(
                "sibling count differs from the bitmap".into(),
            ));
        }
        // Validate the entire bounded shape before hashing a potentially large value.
        if self
            .siblings
            .iter()
            .any(|hash| Hash::from_marked_bytes(*hash).is_none())
        {
            return Err(AmxError::Proof("sibling is not a chain hash".into()));
        }
        let path: [u8; 32] = Hash::new(key).into();
        let mut current = leaf(&path, value);
        let empty = empty();
        let mut siblings = self.siblings.iter();
        for level in 0..DEPTH {
            let sibling = if bit(&self.present, level) {
                siblings.next().expect("checked bitmap population")
            } else {
                empty.as_ref()
            };
            current = if bit(&path, DEPTH - level - 1) {
                node(sibling, current.as_ref())
            } else {
                node(current.as_ref(), sibling)
            };
        }
        Ok(current)
    }

    /// Build the path of `key` in the write set `writes` (canonical last write wins per key).
    /// Returns the path and the value of the key's last write.
    ///
    /// # Errors
    /// The key is not written, or two different keys collide on `H(key)`.
    pub fn from_writes<'a>(
        writes: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
        key: &[u8],
    ) -> Result<(Self, Vec<u8>), AmxError> {
        let leaves = canonical_leaves(writes)?;
        let target = tree_order(Hash::new(key).into());
        let mut index = leaves
            .binary_search_by_key(&target, |leaf| leaf.path)
            .ok()
            .filter(|&i| leaves[i].key == key)
            .ok_or_else(|| AmxError::Proof("the key is not in the write set".into()))?;
        let value = leaves[index].value.to_vec();
        let empty = empty();
        let mut present = [0; 32];
        let mut siblings = Vec::new();
        let mut branch = leaves.as_slice();
        while branch.len() > 1 {
            let (depth, left, right) = fork(branch);
            let other;
            if index < left.len() {
                (branch, other) = (left, right);
            } else {
                index -= left.len();
                (branch, other) = (right, left);
            }
            let hash = subtree(other, depth + 1, empty);
            if hash != empty {
                let level = DEPTH - depth - 1;
                present[level / 8] |= 1 << (level % 8);
                siblings.push(hash.into());
            }
        }
        siblings.reverse();
        Ok((Self { present, siblings }, value))
    }
}

/// The root of a write set (canonical last write wins per key), as `R`'s ordinary-write root.
///
/// # Errors
/// Two different keys collide on `H(key)`.
pub fn write_set_root<'a>(
    writes: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
) -> Result<Hash, AmxError> {
    let leaves = canonical_leaves(writes)?;
    let empty = empty();
    Ok(if leaves.is_empty() {
        empty
    } else {
        subtree(&leaves, 0, empty)
    })
}

struct Leaf<'a> {
    /// Bit-reversed per byte so every subtree occupies one contiguous slice.
    path: [u8; 32],
    key: &'a [u8],
    value: &'a [u8],
    order: usize,
}

fn canonical_leaves<'a>(
    writes: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
) -> Result<Vec<Leaf<'a>>, AmxError> {
    let mut leaves: Vec<_> = writes
        .into_iter()
        .enumerate()
        .map(|(order, (key, value))| Leaf {
            path: tree_order(Hash::new(key).into()),
            key,
            value,
            order,
        })
        .collect();
    // Keep the latest write first in each run. Check all raw keys before discarding any.
    leaves.sort_unstable_by(|a, b| a.path.cmp(&b.path).then_with(|| b.order.cmp(&a.order)));
    if leaves
        .windows(2)
        .any(|pair| pair[0].path == pair[1].path && pair[0].key != pair[1].key)
    {
        return Err(AmxError::Proof("write keys collide on their path".into()));
    }
    leaves.dedup_by_key(|leaf| leaf.path);
    Ok(leaves)
}

/// The extreme paths of a sorted range determine its first branching bit. Both
/// children are nonempty because canonical leaves have distinct paths.
fn fork<'s, 'a>(leaves: &'s [Leaf<'a>]) -> (usize, &'s [Leaf<'a>], &'s [Leaf<'a>]) {
    let first = &leaves[0].path;
    let last = &leaves[leaves.len() - 1].path;
    let byte = first
        .iter()
        .zip(last)
        .position(|(a, b)| a != b)
        .expect("distinct paths");
    let shared_bits = (first[byte] ^ last[byte]).leading_zeros() as usize;
    let mask = 0x80 >> shared_bits;
    let split = leaves.partition_point(|leaf| leaf.path[byte] & mask == 0);
    let (left, right) = leaves.split_at(split);
    (byte * 8 + shared_bits, left, right)
}

/// Recurse only at forks. Every skipped unary level still contributes its
/// domain-separated hash, in leaf-to-root order, to the certified root.
fn subtree(leaves: &[Leaf<'_>], depth: usize, empty: Hash) -> Hash {
    let first = &leaves[0];
    let (mut hash, height) = if leaves.len() == 1 {
        (leaf(&tree_order(first.path), first.value), DEPTH)
    } else {
        let (fork_depth, left, right) = fork(leaves);
        (
            node(
                subtree(left, fork_depth + 1, empty).as_ref(),
                subtree(right, fork_depth + 1, empty).as_ref(),
            ),
            fork_depth,
        )
    };
    for index in (depth..height).rev() {
        hash = if first.path[index / 8] & (0x80 >> (index % 8)) != 0 {
            node(empty.as_ref(), hash.as_ref())
        } else {
            node(hash.as_ref(), empty.as_ref())
        };
    }
    hash
}

/// A certified block of a Sumeragi instance, without its payload: the canonical core header,
/// its `CommitQC` and the canonical preimage of the certified result `R` (the three parts of the
/// block's `CommitCertificate`).
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxCertifiedBlockV1")]
pub struct AmxCertifiedBlockV1 {
    /// Canonical core `BlockHeader`.
    #[norito(
        with = "crate::json_helpers::base64_vec",
        bounded_with = "crate::json_helpers::base64_vec::serialize_bounded"
    )]
    pub consensus_header: Vec<u8>,
    /// Canonical `CommitQC` of the header.
    #[norito(
        with = "crate::json_helpers::base64_vec",
        bounded_with = "crate::json_helpers::base64_vec::serialize_bounded"
    )]
    pub commit_qc: Vec<u8>,
    /// Canonical preimage of `R`: the fixed native header `X` followed by the
    /// canonical `ExecutionResultCommitment` body (`CertifiedResultV1`).
    #[norito(
        with = "crate::json_helpers::base64_vec",
        bounded_with = "crate::json_helpers::base64_vec::serialize_bounded"
    )]
    pub result_preimage: Vec<u8>,
}

impl AmxCertifiedBlockV1 {
    /// The three parts of a stored block's commit certificate. Genesis carries a result-only
    /// certificate, which no tracker accepts.
    #[must_use]
    pub fn from_certificate(certificate: &CommitCertificate) -> Self {
        Self {
            consensus_header: certificate.consensus_header().to_vec(),
            commit_qc: certificate.commit_qc().to_vec(),
            result_preimage: certificate.result_preimage().to_vec(),
        }
    }
}

/// A proof that an instance recorded `record`: the certified block that wrote it and the path of
/// the write in that block's ordinary-write root (§11.4, §11.6).
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxRecordProofV1")]
pub struct AmxRecordProofV1 {
    /// The certified block.
    pub block: AmxCertifiedBlockV1,
    /// The proven record.
    pub record: AmxRecordV1,
    /// The path of the record's write.
    pub write: AmxWriteProofV1,
}

impl AmxRecordProofV1 {
    /// Build a record proof from the block's certificate and the write set its execution
    /// produced (the complete execution witness writes, including mandatory context writes).
    /// The resulting path must match the ordinary-write root in the canonical result preimage.
    /// This checks the supplied write set; the receiving foreign-instance tracker still
    /// authenticates the certificate and its binding to that preimage. The producer
    /// supplies its selected root `scope`; the result header cannot select authority.
    ///
    /// # Errors
    /// The result preimage is malformed or exceeds its bound, the record is not written in
    /// `writes`, its written value is not the record, or the write set differs from the result.
    pub fn from_writes<'a>(
        block: AmxCertifiedBlockV1,
        writes: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
        record: AmxRecordV1,
        scope: crate::sumeragi_finality::CertifiedResultScope,
    ) -> Result<Self, AmxError> {
        let commitment = CertifiedResultV1::decode(&block.result_preimage, scope)
            .map_err(super::certified_result_error)?;
        let key = record.witness_key();
        let (write, value) = AmxWriteProofV1::from_writes(writes, &key)?;
        if value != record.witness_value()? {
            return Err(AmxError::Proof(
                "the written value is not the record".into(),
            ));
        }
        if write.root(&key, &value)? != commitment.commitment().execution.ordinary_writes_root {
            return Err(AmxError::Proof(
                "the write set differs from the block's ordinary-write root".into(),
            ));
        }
        Ok(Self {
            block,
            record,
            write,
        })
    }

    /// The ordinary-write root this proof's path yields for its record.
    ///
    /// # Errors
    /// A malformed record or path.
    pub fn claimed_root(&self) -> Result<Hash, AmxError> {
        self.record.validate()?;
        self.write
            .root(&self.record.witness_key(), &self.record.witness_value()?)
    }
}

/// A handoff proof (§11.7): the certified last block `s − 1` of a tracked epoch `e`, whose result
/// commits the complete authenticated context of epoch `e + 1` (its boundary decision).
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_amx::AmxHandoffProofV1")]
pub struct AmxHandoffProofV1 {
    /// The certified boundary block.
    pub block: AmxCertifiedBlockV1,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fork_and_subtree_follow_lsb_first_at_every_depth() {
        let empty = empty();
        for depth in 0..DEPTH {
            // Synthetic canonical paths make late forks reachable deterministically.
            let left_path = [0_u8; 32];
            let mut right_path = left_path;
            right_path[depth / 8] |= 1 << (depth % 8);
            let leaves = [left_path, right_path].map(|path| Leaf {
                path: tree_order(path),
                key: b"",
                value: b"value",
                order: 0,
            });
            let (split, left, right) = fork(&leaves);
            assert_eq!((split, left.len(), right.len()), (depth, 1, 1));
            let mut left = leaf(&left_path, b"value");
            let mut right = leaf(&right_path, b"value");
            for _ in depth + 1..DEPTH {
                left = node(left.as_ref(), empty.as_ref());
                right = node(right.as_ref(), empty.as_ref());
            }
            let mut expected = node(left.as_ref(), right.as_ref());
            for _ in 0..depth {
                expected = node(expected.as_ref(), empty.as_ref());
            }
            assert_eq!(subtree(&leaves, 0, empty), expected);
        }
    }
}
