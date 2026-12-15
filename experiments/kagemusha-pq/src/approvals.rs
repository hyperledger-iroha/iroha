//! Verifier-side ML-DSA-65 authentication of every state head in a proof.
//!
//! For each occupied position, in increasing order, the owner signs the grant
//! root, position and exact state commitment. The circuit authenticates which
//! heads are present. No host-provided "checked" bit enters a proof.

use crate::{
    auth::{self, Domain, Key},
    digest_bytes,
    grant::Grant,
    history::{COUNT, EVENTS},
    relation::{Digest, Statement},
};
use anyhow::{Result, ensure};

const SIZE: usize = 3309;
pub(crate) const MAX_BYTES: usize = SIZE * COUNT;

#[derive(Clone, Default)]
pub(crate) struct Approvals([Vec<u8>; COUNT]);

fn message(root: Digest, index: usize, head: Digest) -> [u8; 68] {
    let mut data = [0; 68];
    data[..32].copy_from_slice(&digest_bytes(root));
    data[32..36].copy_from_slice(&(index as u32).to_le_bytes());
    data[36..].copy_from_slice(&digest_bytes(head));
    data
}

impl Approvals {
    /// Both parent sets are local or previously verified. Their nonempty
    /// intersections have identical heads as enforced by the relation.
    pub(crate) fn extend(
        &self,
        other: Option<&Self>,
        key: &Key,
        state: &Statement,
    ) -> Result<Self> {
        let mut next = self.clone();
        let pos = state.slot as usize * EVENTS + state.seq as usize;
        ensure!(
            state.history.get(pos) == Some(&state.head) && state.head != Digest::ZERO,
            "missing new head"
        );
        for (i, &head) in state.history.iter().enumerate() {
            let slot = &mut next.0[i];
            if let Some(peer) = other
                && slot.is_empty()
            {
                slot.clone_from(&peer.0[i]);
            }
            if i == pos {
                ensure!(slot.is_empty(), "approval slot already occupied");
                *slot = key.sign(Domain::Head, &[&message(state.root, i, head)])?;
            }
            ensure!(
                slot.len() == if head == Digest::ZERO { 0 } else { SIZE },
                "missing or extra approval"
            );
        }
        Ok(next)
    }

    /// Fixed-width signatures. The authenticated history determines both
    /// ordering and exact length, with no independent list of claimed owners.
    pub(crate) fn encode(&self) -> Vec<u8> {
        self.0.concat()
    }

    pub(crate) fn verify(grant: &Grant, state: &Statement, bytes: &[u8]) -> Result<Self> {
        ensure!(state.root == grant.root(), "approval grant mismatch");
        let count = state
            .history
            .iter()
            .filter(|&&head| head != Digest::ZERO)
            .count();
        ensure!(count != 0 && bytes.len() == count * SIZE, "approval length");
        let mut out = Self::default();
        let mut signatures = bytes.as_chunks::<SIZE>().0.iter();
        for (i, &head) in state.history.iter().enumerate() {
            if head == Digest::ZERO {
                continue;
            }
            let key = &grant.entry((i / EVENTS) as u32)?.key;
            let signature = signatures
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing approval"))?;
            auth::verify(
                key,
                Domain::Head,
                &[&message(state.root, i, head)],
                signature,
            )?;
            out.0[i] = signature.to_vec();
        }
        Ok(out)
    }
}
