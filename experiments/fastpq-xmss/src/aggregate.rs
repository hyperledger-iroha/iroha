//! Aggregate XMSS authentication paths separately for each validator. The public batch is
//! externally supplied in both paths. No signer indices, messages or roots come from the proof.
//! The separate `xmss-stark` benchmark proves the WOTS+C checks with a committed relation.

use fastpq_prover::XmssPathPlan;
use iroha_sumeragi::types::quorum;
use lean_xmss::{
    LOG_LIFETIME, LeanXmssSignature as Signature, Message, Randomizer, SIG_SIZE,
    internals::{
        Digest, N, V, node, pk_public_param, pk_root, sig_chain_values, sig_path, sig_randomizer,
        wots_leaf,
    },
};

use crate::fixture::Batch;

/// A successful direct verification admits these exact bytes for path removal.
pub(crate) struct Verified<'a> {
    batch: &'a Batch,
    signatures: &'a [Signature],
}

/// One signature minus its authentication path, retained in QC and signer order.
#[derive(Clone)]
struct Opening {
    index: u32,
    randomizer: Randomizer,
    chains: [Digest; V],
}

/// One flat frontier, ordered by signer and then by FASTPQ's canonical path schedule.
#[derive(Clone)]
pub(crate) struct Aggregate {
    openings: Vec<Opening>,
    siblings: Vec<Digest>,
}

type Job = (usize, Message);

/// Sort per key only. Keep the original QC and signer position paired with its message.
fn ordered(batch: &Batch, count: usize, index: impl Fn(usize) -> u32) -> Option<Vec<Vec<Job>>> {
    let mut groups = batch.schedule()?;
    if count != batch.commits.len() * quorum(batch.keys.len()) {
        return None;
    }
    for group in &mut groups {
        group.sort_unstable_by_key(|&(slot, _)| index(slot));
        if group
            .windows(2)
            .any(|pair| index(pair[0].0) == index(pair[1].0))
        {
            return None;
        }
    }
    Some(groups)
}

pub(crate) fn verify_direct<'a>(
    batch: &'a Batch,
    signatures: &'a [Signature],
) -> Option<Verified<'a>> {
    let groups = ordered(batch, signatures.len(), |i| signatures[i].leaf_index())?;
    for (pk, jobs) in batch.keys.iter().zip(groups) {
        for (slot, message) in jobs {
            if !lean_xmss::verify(pk, &message, &signatures[slot]) {
                return None;
            }
        }
    }
    Some(Verified { batch, signatures })
}

fn plan(jobs: &[Job], openings: &[Opening]) -> Option<XmssPathPlan> {
    let indices: Vec<_> = jobs
        .iter()
        .map(|&(slot, _)| openings[slot].index as usize)
        .collect();
    XmssPathPlan::new(&indices).ok()
}

impl Verified<'_> {
    /// An untrusted packer needs only the published signature bytes and public inputs.
    pub fn aggregate(&self) -> Option<Aggregate> {
        let signatures = self.signatures;
        let groups = ordered(self.batch, signatures.len(), |i| signatures[i].leaf_index())?;
        let openings: Vec<_> = signatures
            .iter()
            .map(|sig| Opening {
                index: sig.leaf_index(),
                randomizer: *sig_randomizer(sig),
                chains: *sig_chain_values(sig),
            })
            .collect();
        let mut siblings = Vec::new();
        for jobs in groups.iter().filter(|jobs| !jobs.is_empty()) {
            let shape = plan(jobs, &openings)?;
            siblings.extend(
                shape
                    .siblings()
                    .map(|(i, level)| sig_path(&signatures[jobs[i].0])[level]),
            );
        }
        Some(Aggregate { openings, siblings })
    }
}

impl Aggregate {
    /// Count fixed-width cryptographic material only, excluding common statements and framing.
    pub fn payload_bytes(&self) -> usize {
        self.openings.len() * (SIG_SIZE - LOG_LIFETIME * N) + self.siblings.len() * N
    }

    /// Rebuild every one-time leaf and authenticate each signer's exact set with FASTPQ.
    pub fn verify(&self, batch: &Batch) -> bool {
        self.check(batch).is_some()
    }

    fn check(&self, batch: &Batch) -> Option<()> {
        let groups = ordered(batch, self.openings.len(), |i| self.openings[i].index)?;
        let mut rest = self.siblings.as_slice();
        for (pk, jobs) in batch
            .keys
            .iter()
            .zip(groups)
            .filter(|(_, jobs)| !jobs.is_empty())
        {
            let shape = plan(&jobs, &self.openings)?;
            let (siblings, tail) = rest.split_at_checked(shape.siblings().len())?;
            rest = tail;
            let pp = pk_public_param(pk);
            let root = pk_root(pk);
            let mut leaves = Vec::with_capacity(jobs.len());
            for (slot, message) in jobs {
                let opening = &self.openings[slot];
                leaves.push(wots_leaf(
                    pp,
                    root,
                    opening.index,
                    &message,
                    &opening.randomizer,
                    &opening.chains,
                )?);
            }
            shape
                .verify(*root, &leaves, siblings, |level, index, left, right| {
                    node(pp, level, index, &[left, right])
                })
                .ok()?;
        }
        rest.is_empty().then_some(())
    }
}

#[cfg(test)]
mod tests;
