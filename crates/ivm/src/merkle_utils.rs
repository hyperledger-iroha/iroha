//! Utilities for working with Merkle proofs emitted by the VM.
use crate::{Memory, Registers, VMError};
use iroha_crypto::{CompactMerkleProof, Hash, HashOf, MerkleError, MerkleProof};
use norito::codec::{Decode, Encode};
use sha2::Digest as _;
/// Decode a compact Merkle proof from bytes written by the GET_MERKLE_COMPACT syscall.
///
/// Layout: `[u8 depth][u32 dirs_le][u32 count][count*32 siblings]`
/// - `depth` and `count` must be equal; `count <= 32`.
/// - `dirs` encodes direction bits for each level (0: accumulator is left child; 1: right child).
/// - Siblings are 32-byte digests (all-zero encodes a missing sibling / promotion).
///
/// Returns the decoded `CompactMerkleProof<[u8;32]>` and the total number of bytes consumed.
pub fn decode_compact_proof_bytes(
    data: &[u8],
) -> Result<(CompactMerkleProof<[u8; 32]>, usize), &'static str> {
    if data.len() < 1 + 4 + 4 {
        return Err("buffer too short for compact proof header");
    }
    let depth = data[0] as usize;
    let dirs = u32::from_le_bytes(
        data[1..5]
            .try_into()
            .map_err(|_| "invalid dirs in compact header")?,
    );
    let count = u32::from_le_bytes(
        data[5..9]
            .try_into()
            .map_err(|_| "invalid count in compact header")?,
    ) as usize;
    if depth != count || depth > 32 {
        return Err("invalid compact header depth/count");
    }
    let need = 1 + 4 + 4 + depth * 32;
    if data.len() < need {
        return Err("buffer too short for compact siblings");
    }
    let mut siblings = Vec::with_capacity(depth);
    let mut off = 1 + 4 + 4;
    for _ in 0..depth {
        let mut b = [0u8; 32];
        b.copy_from_slice(&data[off..off + 32]);
        off += 32;
        if b == [0u8; 32] {
            siblings.push(None);
        } else {
            siblings.push(Some(HashOf::from_untyped_unchecked(Hash::prehashed(b))));
        }
    }
    let proof = CompactMerkleProof::from_parts(depth as u8, dirs, siblings);
    // This is an externally supplied protocol encoding. Reject unused
    // direction bits here instead of allowing malleable encodings to flow
    // into later verification code.
    proof
        .clone()
        .try_into_full()
        .map_err(|_| "non-canonical compact proof")?;
    Ok((proof, need))
}
/// Build a compact Merkle proof for a given leaf index from a vector of
/// authentication siblings encoded as raw bytes (leaf→root). Zeros encode
/// missing siblings. `depth_cap` limits the number of levels used (<= 32).
pub fn make_compact_from_path_bytes(
    path: &[[u8; 32]],
    leaf_index: u32,
    depth_cap: Option<usize>,
) -> CompactMerkleProof<[u8; 32]> {
    let depth = depth_cap.map_or_else(|| path.len().min(32), |cap| path.len().min(cap).min(32));
    // Direction bits follow leaf-index semantics; depth caps use low bits.
    let dirs = if depth == 32 {
        leaf_index
    } else {
        leaf_index & ((1u32 << depth) - 1)
    };
    let siblings = path
        .iter()
        .take(depth)
        .map(|b| {
            if *b == [0u8; 32] {
                None
            } else {
                Some(HashOf::from_untyped_unchecked(Hash::prehashed(*b)))
            }
        })
        .collect();
    CompactMerkleProof::from_parts(depth as u8, dirs, siblings)
}
/// Compute the SHA-256 digest used as a memory leaf from a 32-byte chunk. The memory leaf is
/// `SHA-256(chunk)` where the last partial chunk is zero-padded to 32 bytes before hashing.
pub fn compute_memory_leaf_digest(chunk: &[u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&sha2::Sha256::digest(chunk));
    out
}
/// A path produced by the VM, before it is published to guest memory.
pub(crate) struct CompactPath {
    pub(crate) proof: CompactMerkleProof<[u8; 32]>,
    pub(crate) root: [u8; 32],
}

impl CompactPath {
    /// One encoding for guest stores and contiguous embedding responses.
    /// The independently addressed root follows the proof only when requested.
    pub(crate) fn emit_proof(
        &self,
        mut write: impl FnMut(&[u8]) -> Result<(), VMError>,
    ) -> Result<(), VMError> {
        let depth = self.proof.depth();
        write(&[depth])?;
        write(&self.proof.dirs().to_le_bytes())?;
        write(&u32::from(depth).to_le_bytes())?;
        for sibling in self.proof.siblings() {
            write(&sibling.map(|hash| *hash.as_ref()).unwrap_or([0; 32]))?;
        }
        Ok(())
    }

    pub(crate) fn into_bundle(self) -> Result<CompactProofBundle, VMError> {
        let mut siblings = Vec::new();
        siblings
            .try_reserve_exact(self.proof.siblings().len())
            .map_err(|_| {
                VMError::Deferred(crate::error::VmDeferral::ExecutionDeferred(
                    crate::error::ExecutionDeferral::AllocationUnavailable,
                ))
            })?;
        siblings.extend(
            self.proof
                .siblings()
                .iter()
                .map(|opt| opt.map(|hash| *hash.as_ref()).unwrap_or([0; 32])),
        );
        Ok(CompactProofBundle {
            depth: self.proof.depth(),
            dirs: self.proof.dirs(),
            siblings,
            root: self.root,
        })
    }
}
/// A compact proof bundle suitable for IPC: includes the compact proof header
/// (depth, dirs), the sibling list encoded as raw bytes (32‑zero indicates a
/// missing sibling), and the proof-local root bytes.
///
/// When a builder is given a depth cap shorter than the complete audit path,
/// `root` is a partial-path root. Such a root does not authenticate a leaf
/// count and must not be treated as a Merkle membership commitment.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "ivm::merkle_utils::CompactProofBundle")]
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
pub struct CompactProofBundle {
    /// Number of levels in the proof (≤ 32).
    pub depth: u8,
    /// Direction bitset (bit i is the direction at level i).
    pub dirs: u32,
    /// Sibling list (leaf→root), with 32‑byte zero indicating a missing node.
    pub siblings: Vec<[u8; 32]>,
    /// Full-tree root, or a partial-path root when the proof was depth-capped.
    pub root: [u8; 32],
}
impl CompactProofBundle {
    /// Convert this bundle back into a typed `CompactMerkleProof` using `None` for zero-siblings.
    pub fn to_compact_proof(&self) -> CompactMerkleProof<[u8; 32]> {
        let siblings = self
            .siblings
            .iter()
            .map(|b| {
                if *b == [0u8; 32] {
                    None
                } else {
                    Some(HashOf::from_untyped_unchecked(Hash::prehashed(*b)))
                }
            })
            .collect();
        CompactMerkleProof::from_parts(self.depth, self.dirs, siblings)
    }
    /// Expand the canonical compact encoding into a full proof.
    ///
    /// The direction bitset already is the proof's leaf index; accepting a
    /// second caller-provided index would permit the path and index to diverge.
    ///
    /// # Errors
    /// Returns [`MerkleError::NonCanonicalCompactProof`] when the encoded
    /// depth, sibling count, or unused direction bits are inconsistent.
    pub fn try_into_full_proof(self) -> Result<MerkleProof<[u8; 32]>, MerkleError> {
        if crate::dev_env::debug_compact_enabled() {
            eprintln!(
                "[bundle→full] depth={} dirs=0x{:08x}",
                self.depth, self.dirs
            );
        }
        self.to_compact_proof().try_into_full()
    }
}
// Norito encoding/decoding derives are used so bundles can be passed via INPUT/OUTPUT.
/// Build a `CompactProofBundle` for a memory address using the in‑process compact builder.
///
/// # Errors
/// Returns [`crate::error::VmTrap::MemoryOutOfBounds`] unless `addr` names an exact byte in the memory image.
pub fn memory_compact_bundle(
    mem: &mut Memory,
    addr: u64,
    depth_cap: Option<usize>,
) -> Result<CompactProofBundle, VMError> {
    let (cp, root) = mem.merkle_compact(addr, depth_cap)?;
    if crate::dev_env::debug_compact_enabled() {
        eprintln!(
            "[mem-compact] addr=0x{addr:08x} depth={} dirs=0x{:08x}",
            cp.depth(),
            cp.dirs(),
            addr = addr,
        );
    }
    CompactPath {
        proof: cp,
        root: *root.as_ref(),
    }
    .into_bundle()
}
/// Build a `CompactProofBundle` for a register index using the in-process compact builder.
///
/// # Errors
/// Returns [`crate::error::VmTrap::RegisterOutOfBounds`] when `idx` is not a register index.
pub fn registers_compact_bundle(
    regs: &Registers,
    idx: usize,
    depth_cap: Option<usize>,
) -> Result<CompactProofBundle, VMError> {
    let (cp, root) = regs.merkle_compact(idx, depth_cap)?;
    CompactPath {
        proof: cp,
        root: *root.as_ref(),
    }
    .into_bundle()
}
