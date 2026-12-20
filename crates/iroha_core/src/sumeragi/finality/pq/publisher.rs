//! Stateful validator publication for one locally provisioned Global root.
//!
//! Drive one height at a time. Supply the original signed genesis and replay
//! archived public votes from height two on every restart. Heights below the
//! durable signing intent are strictly read-only. The intent itself permits an
//! exact retry, including a crash between reservation and delivery. The caller
//! must retain and retry an emitted frame until its publication succeeds.
//!
//! No State view or original block is kept between polls. The pending candidate
//! retains its authenticated vote challenge and at most one quorum of signatures.
//! On completion the exact execution is checked again against durable local
//! history before a result is released.

use std::{collections::BTreeMap, num::NonZeroUsize};

use iroha_crypto::{Algorithm, ML_DSA_65_PUBLIC_KEY_BYTES, PublicKey, Signature};
use iroha_data_model::{NetworkId, sumeragi_finality::VerifiedSumeragiBlock};
use iroha_model_base::topology::is_valid_committee_size;

use super::{
    LocalCandidate, NodeIdentity, PqFinalitySignerV1, PqSigningErrorV1, PqVoteErrorV1,
    StateReadOnly, SumeragiFinalityProof, SumeragiPqVerifierV1, original_proof, require_durable,
    transport::PendingVotesV1,
};

/// Local publication refusal. Invalid remote votes are counted separately.
#[derive(Debug, thiserror::Error)]
pub enum PqPublisherErrorV1 {
    /// The prefix must be rooted at the independently verified genesis.
    #[error("Sumeragi PQ publication requires a genesis-only verifier")]
    Genesis,
    /// Invalid locally pinned key transition plan.
    #[error("invalid Sumeragi PQ transition plan")]
    Transition,
    /// The caller must split the transport batch before retrying.
    #[error("too many Sumeragi PQ vote frames in one step")]
    Batch,
    /// The next height cannot be represented by this node.
    #[error("Sumeragi PQ publication height exhausted")]
    Height,
    /// Local source, identity, or durable reservation failure.
    #[error(transparent)]
    Local(#[from] PqSigningErrorV1),
    /// The challenge, local vote, or final quorum failed verification.
    #[error(transparent)]
    Quorum(#[from] PqVoteErrorV1),
}

/// The exact native execution and the ordered quorum needed for independent replay.
#[derive(Debug)]
#[non_exhaustive]
pub struct PqPublishedDecisionV1 {
    /// Original proof from local committed State and durable Kura history.
    pub proof: SumeragiFinalityProof,
    /// Locally selected key assignment ratified at this boundary, if any.
    pub next_keys: Option<Vec<PublicKey>>,
    /// Exact sorted ML-DSA-65 quorum over the selected execution and lineage.
    pub votes: Vec<(u8, Signature)>,
    /// Execution receipt released only after the hybrid verifier advances.
    pub block: VerifiedSumeragiBlock,
}

/// One bounded publication step. A vote alone never establishes finality.
#[derive(Debug)]
#[non_exhaustive]
pub struct PqPublisherStepV1 {
    /// The one local height attempted.
    pub height: u64,
    /// New standalone vote to archive and relay. Emitted once per live round.
    pub local_frame: Option<Vec<u8>>,
    /// Invalid, duplicate or surplus remote frames in this step.
    pub rejected: usize,
    /// Missing votes, or `None` while awaiting the local durable execution.
    pub remaining: Option<usize>,
    /// Present only after successful verification of the complete quorum.
    pub finalized: Option<PqPublishedDecisionV1>,
}

struct Round {
    votes: PendingVotesV1,
    unpublished: Option<Vec<u8>>,
}

/// Drives local execution signing, untrusted vote ingestion and contiguous
/// publication. Only the immutable provisioned plan can select successor keys.
pub struct PqFinalityPublisherV1 {
    signer: PqFinalitySignerV1,
    network: NetworkId,
    verifier: SumeragiPqVerifierV1,
    transitions: BTreeMap<u64, Vec<PublicKey>>,
    pending: Option<Round>,
}

impl PqFinalityPublisherV1 {
    /// Maximum number of remote frames admitted per call, including refusals.
    pub const MAX_FRAMES_PER_STEP: usize = 64;
    /// Maximum number of locally provisioned epoch boundaries.
    pub const MAX_TRANSITIONS: usize = 64;

    pub(super) fn archive_inputs(&self) -> (&PqFinalitySignerV1, &SumeragiPqVerifierV1) {
        (&self.signer, &self.verifier)
    }

    /// Provision the original verified genesis and the keys for each known
    /// boundary, indexed by the last height of the incumbent epoch. An absent
    /// assignment at a boundary or an assignment elsewhere fails closed.
    ///
    /// # Errors
    /// Missing or advanced genesis, invalid plan, unknown signer or lost custody.
    pub fn new(
        signer: PqFinalitySignerV1,
        verifier: SumeragiPqVerifierV1,
        transitions: BTreeMap<u64, Vec<PublicKey>>,
    ) -> Result<Self, PqPublisherErrorV1> {
        if verifier.authenticated_height() != Some(1) || verifier.tip_digest().is_none() {
            return Err(PqPublisherErrorV1::Genesis);
        }
        if transitions.len() > Self::MAX_TRANSITIONS
            || transitions.iter().any(|(&height, keys)| {
                height < 2
                    || !is_valid_committee_size(keys.len())
                    || keys.iter().enumerate().any(|(index, key)| {
                        key.try_algorithm().ok() != Some(Algorithm::MlDsa)
                            || key.input_payload_len() != ML_DSA_65_PUBLIC_KEY_BYTES
                            || keys[..index].contains(key)
                    })
            })
        {
            return Err(PqPublisherErrorV1::Transition);
        }
        let network = {
            let record = signer.record.lock().map_err(|_| PqSigningErrorV1::Record)?;
            signer.recheck(&record)?;
            if !verifier.keys().contains(&record.signing_key)
                && !transitions
                    .values()
                    .any(|keys| keys.contains(&record.signing_key))
            {
                return Err(PqSigningErrorV1::Identity.into());
            }
            record.network
        };
        Ok(Self {
            signer,
            network,
            verifier,
            transitions,
            pending: None,
        })
    }

    /// Check the locked durable signing identity against the running node.
    #[must_use]
    pub fn matches(&self, network: NetworkId, identity: &NodeIdentity) -> bool {
        self.signer.record.lock().is_ok_and(|record| {
            record.network == network
                && &record.validator == identity.node_id.public_key()
                && &record.signing_key == self.signer.key_pair.public_key()
                && self.signer.recheck(&record).is_ok()
        })
    }

    /// Exact height whose archived or live votes are needed next.
    #[must_use]
    pub fn next_height(&self) -> Option<u64> {
        self.verifier.authenticated_height()?.checked_add(1)
    }

    /// Consume only votes for the locally selected next execution. The caller
    /// must also bound each transport read by [`super::PqVoteCollectorV1::MAX_FRAME_BYTES`].
    /// Each valid vote is retained across calls regardless of arrival order.
    /// The local vote is admitted before remote frames can fill the quorum.
    ///
    /// # Errors
    /// A batch exceeds the bound, the signed local source or durable lock is
    /// inconsistent, a transition is missing or invalid, or the quorum fails.
    /// No local failure advances the prefix. Retry with the same durable inputs.
    pub fn step(
        &mut self,
        view: &impl StateReadOnly,
        incoming: &[&[u8]],
    ) -> Result<PqPublisherStepV1, PqPublisherErrorV1> {
        if incoming.len() > Self::MAX_FRAMES_PER_STEP {
            return Err(PqPublisherErrorV1::Batch);
        }
        if self.network != *view.network_id() {
            return Err(PqSigningErrorV1::Source.into());
        }
        let height = self.next_height().ok_or(PqPublisherErrorV1::Height)?;
        let target = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or(PqPublisherErrorV1::Height)?;
        let mut result = PqPublisherStepV1 {
            height,
            local_frame: None,
            rejected: 0,
            remaining: None,
            finalized: None,
        };
        if target.get() > view.block_hashes().len()
            || target.get()
                > view
                    .kura()
                    .exact_durable_blocks_count()
                    .map_err(|_| PqSigningErrorV1::Source)?
        {
            return Ok(result);
        }

        let next_keys = self.transitions.get(&height).map(Vec::as_slice);
        let original = if self.pending.is_none() {
            let candidate = LocalCandidate::read(view, &self.verifier, next_keys)?;
            let challenge = &candidate.challenge;
            let sign = {
                let record = self
                    .signer
                    .record
                    .lock()
                    .map_err(|_| PqSigningErrorV1::Record)?;
                self.signer.recheck(&record)?;
                if record.network != challenge.network_id() {
                    return Err(PqSigningErrorV1::Source.into());
                }
                // A replacement PQ key must be able to replay its validator's
                // earlier epochs as an observer, even with the same BLS key.
                if record.last.is_some_and(|vote| height < vote.height) {
                    false
                } else if challenge.keys().contains(&record.signing_key) {
                    record.intent(challenge)?;
                    true
                } else if record.last.is_some_and(|vote| vote.height == height) {
                    return Err(PqSigningErrorV1::Conflict.into());
                } else if challenge
                    .committee()
                    .iter()
                    .any(|member| member.public_key == record.validator)
                    && !self
                        .transitions
                        .values()
                        .any(|keys| keys.contains(&record.signing_key))
                {
                    return Err(PqSigningErrorV1::Identity.into());
                } else {
                    false
                }
            };
            let unpublished = if sign {
                Some(self.signer.sign_candidate_frame(view, &candidate)?)
            } else {
                require_durable(view, target, &candidate.proof)?;
                None
            };
            let mut votes = PendingVotesV1::new(candidate.challenge);
            if let Some(frame) = &unpublished {
                votes.accept(frame)?;
            }
            self.pending = Some(Round { votes, unpublished });
            Some(candidate.proof)
        } else {
            None
        };
        let round = self.pending.as_mut().ok_or(PqSigningErrorV1::Source)?;
        for frame in incoming {
            if round.votes.accept(frame).is_err() {
                result.rejected += 1;
            }
        }
        result.remaining = Some(round.votes.remaining());
        if round.votes.remaining() == 0 {
            let proof = match original {
                Some(proof) => proof,
                None => original_proof(view, target, height)?,
            };
            require_durable(view, target, &proof)?;
            {
                let record = self
                    .signer
                    .record
                    .lock()
                    .map_err(|_| PqSigningErrorV1::Record)?;
                self.signer.recheck(&record)?;
            }
            let (block, votes) = round.votes.verify(&mut self.verifier, &proof, next_keys)?;
            result.finalized = Some(PqPublishedDecisionV1 {
                proof,
                next_keys: self.transitions.remove(&height),
                votes,
                block,
            });
        }
        result.local_frame = round.unpublished.take();
        if result.finalized.is_some() {
            self.pending = None;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, identity, initialized, roster};
    use super::*;

    #[test]
    fn publishes_once_then_recovers_archived_heights_and_retries_only_the_last_intent() {
        let root = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        let keys = roster();
        let network = chain.network_id();
        let genesis = initialized(&chain, &keys);
        let identity0 = identity(&chain, 0);
        let path = root.path().join("local");
        let signer =
            PqFinalitySignerV1::create(&path, network, &identity0, keys[0].clone()).unwrap();
        let mut worker =
            PqFinalityPublisherV1::new(signer, genesis.clone(), BTreeMap::new()).unwrap();
        assert!(worker.matches(network, &identity0));
        assert!(!worker.matches(network, &identity(&chain, 1)));
        let waiting = worker.step(&chain.state().view(), &[]).unwrap();
        assert_eq!(waiting.height, 2);
        assert_eq!(waiting.remaining, None);
        assert!(waiting.local_frame.is_none() && waiting.finalized.is_none());
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let view = chain.state().view();
        let remote = |slot: usize| {
            PqFinalitySignerV1::create(
                &root.path().join(format!("peer-{slot}")),
                network,
                &identity(&chain, slot),
                keys[slot].clone(),
            )
            .unwrap()
        };
        let a = remote(1);
        let b = remote(2);
        let (_, a2) = a.sign_frame(&view, &genesis, None).unwrap();
        let (_, b2) = b.sign_frame(&view, &genesis, None).unwrap();
        let oversized = vec![a2.as_slice(); PqFinalityPublisherV1::MAX_FRAMES_PER_STEP + 1];
        assert!(matches!(
            worker.step(&view, &oversized),
            Err(PqPublisherErrorV1::Batch)
        ));
        let first = worker.step(&view, &[b"invalid", &a2, &a2]).unwrap();
        assert_eq!(first.remaining, Some(1));
        assert_eq!(first.rejected, 2);
        assert!(first.finalized.is_none());
        let local2 = first.local_frame.unwrap();
        let still_waiting = worker.step(&view, &[&local2]).unwrap();
        assert!(still_waiting.local_frame.is_none() && still_waiting.finalized.is_none());
        assert_eq!(still_waiting.remaining, Some(1));
        let complete = worker.step(&view, &[&b2]).unwrap();
        assert!(complete.local_frame.is_none());
        assert_eq!(complete.remaining, Some(0));
        let decision = complete.finalized.unwrap();
        assert_eq!(decision.block.height(), 2);
        assert!(decision.votes.iter().map(|v| v.0).eq([0, 1, 2]));
        let mut independent = genesis.clone();
        independent
            .verify(&decision.proof, None, &decision.votes)
            .unwrap();
        assert_eq!(worker.next_height(), Some(3));

        // A new key for the same validator has no authority in the old epoch.
        // It can recover the prefix using only the public archive.
        let replacement = iroha_crypto::KeyPair::from_seed(vec![88; 32], Algorithm::MlDsa);
        let mut next = genesis.keys().to_vec();
        next[0] = replacement.public_key().clone();
        let new_signer = PqFinalitySignerV1::create(
            &root.path().join("replacement"),
            network,
            &identity0,
            replacement,
        )
        .unwrap();
        let mut replacement_worker =
            PqFinalityPublisherV1::new(new_signer, genesis.clone(), BTreeMap::from([(100, next)]))
                .unwrap();
        let historical = replacement_worker
            .step(&view, &[&a2, &b2, &local2])
            .unwrap();
        assert_eq!(historical.finalized.unwrap().block.height(), 2);
        assert!(historical.local_frame.is_none());
        assert!(
            replacement_worker
                .signer
                .record
                .lock()
                .unwrap()
                .last
                .is_none()
        );

        let interrupted = worker.step(&view, &[&a2]).unwrap();
        assert_eq!(interrupted.rejected, 1);
        assert!(interrupted.local_frame.is_some() && interrupted.finalized.is_none());
        // Discard the latest frame before delivery. Persistent intent is the sole recovery input.
        drop(worker);
        let signer = PqFinalitySignerV1::open(&path, &identity0, keys[0].clone()).unwrap();
        let mut resumed = PqFinalityPublisherV1::new(signer, genesis, BTreeMap::new()).unwrap();
        let replay = resumed.step(&view, &[&b2, &local2, &a2]).unwrap();
        assert!(replay.local_frame.is_none());
        let replayed = replay.finalized.unwrap();
        assert_eq!(replayed.block.height(), 2);
        assert_eq!(replayed.proof, decision.proof);
        let (_, a3) = a.sign_frame(&view, &independent, None).unwrap();
        let (_, b3) = b.sign_frame(&view, &independent, None).unwrap();
        let retry = resumed.step(&view, &[&b3, &a3]).unwrap();
        assert!(retry.local_frame.is_some());
        let verified = retry.finalized.unwrap();
        assert_eq!(verified.block.height(), 3);
        assert!(verified.votes.iter().map(|v| v.0).eq([0, 1, 2]));
        independent
            .verify(&verified.proof, None, &verified.votes)
            .unwrap();
        assert_eq!(resumed.next_height(), Some(4));
    }

    #[test]
    fn locally_pinned_plan_must_match_the_certified_boundary_before_signing() {
        let root = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        chain.commit(Vec::new());
        let keys = roster();
        let genesis = initialized(&chain, &keys);
        let create = |name: &str| {
            PqFinalitySignerV1::create(
                &root.path().join(name),
                chain.network_id(),
                &identity(&chain, 0),
                keys[0].clone(),
            )
            .unwrap()
        };
        let repeated = BTreeMap::from([(2, vec![keys[0].public_key().clone(); 4])]);
        assert!(matches!(
            PqFinalityPublisherV1::new(create("bad-keys"), genesis.clone(), repeated),
            Err(PqPublisherErrorV1::Transition)
        ));
        let mut wrong_seat = keys.clone();
        wrong_seat.swap(0, 1);
        let mut worker = PqFinalityPublisherV1::new(
            create("wrong-seat"),
            initialized(&chain, &wrong_seat),
            BTreeMap::new(),
        )
        .unwrap();
        assert!(matches!(
            worker.step(&chain.state().view(), &[]),
            Err(PqPublisherErrorV1::Local(PqSigningErrorV1::Identity))
        ));
        assert!(worker.signer.record.lock().unwrap().last.is_none());
        let premature = BTreeMap::from([(2, genesis.keys().to_vec())]);
        let mut worker =
            PqFinalityPublisherV1::new(create("wrong-height"), genesis, premature).unwrap();
        assert!(matches!(
            worker.step(&chain.state().view(), &[]),
            Err(PqPublisherErrorV1::Local(PqSigningErrorV1::Finality(_)))
        ));
        assert!(worker.signer.record.lock().unwrap().last.is_none());
        assert_eq!(worker.next_height(), Some(2));
    }
}
