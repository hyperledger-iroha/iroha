//! Standalone receiver for XMSS attestations over finalized Sumeragi Commit votes.
//!
//! The caller authenticates the ordered seat keys and the exact native Commit
//! preimages independently. No statement, count, key, or root comes from the proof.
//! This experimental module neither admits a committee nor signs validator votes.
#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(feature = "prover")]
pub mod enrollment;

extern crate self as fastpq_prover;
#[path = "../../../crates/fastpq_prover/src/backend/xmss_stark.rs"]
mod relation;
pub use relation::{XmssGate, XmssRelation};

mod schedule {
    pub use super::{Batch, MAX_QCS};
}
// Shared benchmark diagnostics and trace counters are intentionally unused here.
#[allow(dead_code, unused_imports)]
mod stark;

use lean_xmss::{LeanXmssPublicKey as Key, Message, PUB_KEY_SIZE};
use primitives::hash::shake256;

#[cfg(feature = "prover")]
pub use lean_xmss::{
    LeanXmssExpandedSecretKey as ValidatorKey, LeanXmssPublicKey as ValidatorPublic,
    LeanXmssSignature as AttestationSignature, SIG_SIZE, sign as sign_at_index,
    verify as verify_at_index,
};

/// The development relation supports at most 21 signatures per QC.
pub const MAX_SEATS: usize = 31;
/// Maximum consecutive QCs in an independently verified batch.
pub const MAX_QCS: usize = 256;
/// Reject oversized transfers before allocating a transcript.
pub const MAX_PROOF_BYTES: usize = stark::MAX_PROOF_BYTES;
/// TAG_SIG, Commit, instance, epoch, context, height, header view, block hash and result.
pub const COMMIT_BYTES: usize = 13 + 32 + 8 + 32 + 8 + 8 + 32 + 32;

const HEIGHT_OFFSET: usize = 13 + 32 + 8 + 32;
const DOMAIN: &[u8] = b"iroha/experiment/fastpq-xmss/finalized-commit/v1/";

fn quorum(n: usize) -> usize {
    n - (n - 1) / 3
}

struct Commit {
    height: u64,
    signers: u32,
    message: Message,
}

/// One authenticated epoch, preserving the native committee seat order.
pub struct Batch {
    keys: Vec<Key>,
    roster: [u8; 32],
    prefix: Option<[u8; HEIGHT_OFFSET]>,
    commits: Vec<Commit>,
}

impl Batch {
    /// Keys must come from the authenticated epoch, never a prover-selected roster.
    pub fn new(keys: &[[u8; PUB_KEY_SIZE]]) -> Option<Self> {
        if !(4..=MAX_SEATS).contains(&keys.len())
            || !(keys.len() - 1).is_multiple_of(3)
            || keys
                .iter()
                .enumerate()
                .any(|(i, k)| *k == [0; PUB_KEY_SIZE] || keys[..i].contains(k))
        {
            return None;
        }
        let mut roster = [0; 32];
        shake256(&[DOMAIN, b"roster/", keys.as_flattened()], &mut roster);
        Some(Self {
            keys: keys.iter().map(Key::from_bytes).collect(),
            roster,
            prefix: None,
            commits: Vec::new(),
        })
    }

    /// Append a locally reconstructed native vote_preimage(Commit, ...) in the view of
    /// the block header, which is the same for every certificate of the block.
    /// Bit i identifies seat i. A batch cannot span a gap or epoch boundary.
    pub fn push(&mut self, vote: &[u8; COMMIT_BYTES], signers: u32) -> Option<()> {
        let n = self.keys.len();
        let prefix: [u8; HEIGHT_OFFSET] = vote[..HEIGHT_OFFSET].try_into().ok()?;
        let height = u64::from_be_bytes(vote[HEIGHT_OFFSET..HEIGHT_OFFSET + 8].try_into().ok()?);
        if !vote.starts_with(b"sumeragi/sig\x03")
            || self.prefix.is_some_and(|p| p != prefix)
            || !(2..=1u64 << 31).contains(&height)
            || self.commits.len() >= MAX_QCS
            || self.commits.last().is_some_and(|c| c.height + 1 != height)
            || signers >> n != 0
            || signers.count_ones() as usize != quorum(n)
        {
            return None;
        }
        let mut message = [0; 40];
        shake256(&[DOMAIN, b"vote/", &self.roster, vote], &mut message);
        self.prefix = Some(prefix);
        self.commits.push(Commit {
            height,
            signers,
            message,
        });
        Some(())
    }

    fn schedule(&self) -> Option<Vec<Vec<(usize, Message)>>> {
        if self.commits.is_empty() {
            return None;
        }
        let mut groups = vec![Vec::new(); self.keys.len()];
        let mut slot = 0;
        for c in &self.commits {
            for (seat, group) in groups.iter_mut().enumerate() {
                if (c.signers >> seat) & 1 == 1 {
                    group.push((slot, c.message));
                    slot += 1;
                }
            }
        }
        Some(groups)
    }

    /// Verify this complete statement with the benchmark's checked proof kernel.
    #[must_use]
    pub fn verify(&self, proof: &[u8]) -> bool {
        if proof.is_empty() || proof.len() > MAX_PROOF_BYTES {
            return false;
        }
        stark::prepare(self).is_some_and(|s| {
            stark::Proof {
                bytes: proof.to_vec(),
            }
            .verify(&s)
        })
    }

    /// Required attestations in QC then seat order. Only attest after native finality.
    /// An index is single-use across restarts, forks, and deployments of the key.
    #[cfg(feature = "prover")]
    pub fn attestations(&self) -> impl Iterator<Item = (usize, u32, Message)> + '_ {
        self.commits.iter().flat_map(|c| {
            (0..self.keys.len())
                .filter(move |seat| c.signers >> seat & 1 == 1)
                .map(move |seat| (seat, (2 * c.height - 1) as u32, c.message))
        })
    }

    /// Check one producer's signature before retaining a share for this batch.
    /// The message is determined by the authenticated commit, independent of
    /// which exact quorum the receiving validator retained for the same vote.
    #[cfg(feature = "prover")]
    pub fn verify_share(
        &self,
        seat: usize,
        height: u64,
        sig: &lean_xmss::LeanXmssSignature,
    ) -> bool {
        let Some(key) = self.keys.get(seat) else {
            return false;
        };
        let Some(commit) = self.commits.iter().find(|c| c.height == height) else {
            return false;
        };
        sig.leaf_index() == (2 * height - 1) as u32 && lean_xmss::verify(key, &commit.message, sig)
    }

    /// Aggregate already-issued signatures. Verify the full input before proving.
    #[cfg(feature = "prover")]
    pub fn prove(&self, signatures: &[lean_xmss::LeanXmssSignature]) -> Option<Vec<u8>> {
        if self.commits.is_empty()
            || signatures.len() != self.commits.len() * quorum(self.keys.len())
        {
            return None;
        }
        for ((seat, index, message), sig) in self.attestations().zip(signatures) {
            if sig.leaf_index() != index || !lean_xmss::verify(&self.keys[seat], &message, sig) {
                return None;
            }
        }
        let bytes = stark::prove(self, signatures)?.bytes;
        self.verify(&bytes).then_some(bytes)
    }
}
