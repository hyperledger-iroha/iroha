//! Transfer one signed decision digest at a time. No private signing record,
//! validator public key, roster transition or block is carried in a vote frame.

use std::collections::BTreeMap;

use iroha_crypto::ML_DSA_65_SIGNATURE_BYTES;
use iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock;

use super::{
    FinalityReadError, IntentV1, NetworkId, PqChallengeV1, PqFinalitySignerV1, PqSigningErrorV1,
    PublicKey, Signature, StateReadOnly, SumeragiFinalityProof, SumeragiPqVerifierV1,
};

const DOMAIN: [u8; 4] = *b"SPQV";
const VERSION: u8 = 1;

// Route fields must equal the locally authenticated challenge. Network, height,
// native execution, ordered keys and lineage are already in the signed digest.
// The slot selects exactly one independently authenticated ML-DSA-65 public key.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::pq::VoteFrameV1")]
pub(super) struct VoteFrameV1 {
    domain: [u8; 4],
    version: u8,
    network: NetworkId,
    height: u64,
    message: [u8; 48],
    slot: u8,
    signature: Vec<u8>,
}

/// A refused vote or quorum. No refusal advances the verifier.
#[derive(Debug, thiserror::Error)]
pub enum PqVoteErrorV1 {
    /// The local validator could not durably sign its selected execution.
    #[error(transparent)]
    Signing(#[from] PqSigningErrorV1),
    /// Native proof, committee transition or exact quorum verification failed.
    #[error(transparent)]
    Finality(#[from] FinalityReadError),
    /// The vote is malformed, noncanonical, oversized or has an unsupported profile.
    #[error("invalid Sumeragi PQ vote frame")]
    Frame,
    /// The vote is for a different decision, network, height or committee.
    #[error("Sumeragi PQ vote differs from the selected successor")]
    Decision,
    /// This exact validator slot already supplied a valid vote.
    #[error("duplicate Sumeragi PQ vote")]
    Duplicate,
    /// The local quorum is full.
    #[error("Sumeragi PQ quorum already complete")]
    Complete,
    /// The collector is missing one or more votes.
    #[error("incomplete Sumeragi PQ quorum")]
    Incomplete,
    /// This signature does not verify under the key selected by its slot.
    #[error("invalid Sumeragi PQ vote signature")]
    Signature,
}

type VoteResult<T> = Result<T, PqVoteErrorV1>;

impl PqFinalitySignerV1 {
    /// Sign the local durable successor and return its original proof and
    /// the standalone public vote frame. Only the frame needs to be mirrored.
    /// The caller selects any boundary key assignment from local policy.
    ///
    /// # Errors
    /// A local signing refusal or an encoding failure. The durable reservation
    /// survives encoding failure so only the same decision can be retried.
    pub fn sign_frame(
        &self,
        view: &impl StateReadOnly,
        verifier: &SumeragiPqVerifierV1,
        next_keys: Option<&[PublicKey]>,
    ) -> VoteResult<(SumeragiFinalityProof, Vec<u8>)> {
        self.sign_frame_with_beacon(view, verifier, next_keys, None)
    }

    /// Authenticate the original local beacon frame before reserving a vote.
    ///
    /// # Errors
    /// Rejects wrong or missing beacon evidence and all [`Self::sign_frame`] failures.
    pub fn sign_frame_with_beacon(
        &self,
        view: &impl StateReadOnly,
        verifier: &SumeragiPqVerifierV1,
        next_keys: Option<&[PublicKey]>,
        beacon: Option<&[u8]>,
    ) -> VoteResult<(SumeragiFinalityProof, Vec<u8>)> {
        let candidate = super::LocalCandidate::read(view, verifier, next_keys, beacon)?;
        let frame = self.sign_candidate_frame(view, &candidate)?;
        Ok((candidate.proof, frame))
    }

    pub(super) fn sign_candidate_frame(
        &self,
        view: &impl StateReadOnly,
        candidate: &super::LocalCandidate,
    ) -> VoteResult<Vec<u8>> {
        let (intent, signature) = self.sign_reserved(view, candidate)?;
        VoteFrameV1::encode(*view.network_id(), intent, &signature)
    }
}

impl VoteFrameV1 {
    pub(super) fn encode(
        network: NetworkId,
        intent: IntentV1,
        signature: &Signature,
    ) -> VoteResult<Vec<u8>> {
        let vote = Self {
            domain: DOMAIN,
            version: VERSION,
            network,
            height: intent.height,
            message: intent.message,
            slot: intent.slot,
            signature: signature.payload().to_vec(),
        };
        let frame = norito::encode_canonical(&vote).map_err(|_| PqVoteErrorV1::Frame)?;
        if frame.len() > PqVoteCollectorV1::MAX_FRAME_BYTES {
            return Err(PqVoteErrorV1::Frame);
        }
        Ok(frame)
    }

    pub(super) fn decode(frame: &[u8], network: NetworkId, height: u64) -> VoteResult<Self> {
        const MAX: usize = PqVoteCollectorV1::MAX_FRAME_BYTES;
        if !(1..=MAX).contains(&frame.len()) {
            return Err(PqVoteErrorV1::Frame);
        }
        let vote: Self = norito::decode_canonical_with_limits(
            frame,
            norito::DecodeLimits::new(ML_DSA_65_SIGNATURE_BYTES, MAX, MAX, 64 * 1024, 8),
        )
        .map_err(|_| PqVoteErrorV1::Frame)?;
        if vote.domain != DOMAIN
            || vote.version != VERSION
            || vote.signature.len() != ML_DSA_65_SIGNATURE_BYTES
        {
            return Err(PqVoteErrorV1::Frame);
        }
        if vote.network != network || vote.height != height {
            return Err(PqVoteErrorV1::Decision);
        }
        Ok(vote)
    }

    pub(super) fn signed_intent(&self, key: &PublicKey) -> VoteResult<IntentV1> {
        Signature::from_bytes(&self.signature)
            .verify(key, &self.message)
            .map_err(|_| PqVoteErrorV1::Signature)?;
        Ok(IntentV1 {
            height: self.height,
            slot: self.slot,
            message: self.message,
        })
    }
}

/// An exact, bounded quorum for one independently selected Global successor.
/// While collecting, the verifier and candidate remain fixed. Dropping the
/// collector releases the verifier without advancing it.
pub struct PqVoteCollectorV1<'a> {
    verifier: &'a mut SumeragiPqVerifierV1,
    proof: &'a SumeragiFinalityProof,
    next_keys: Option<&'a [PublicKey]>,
    beacon: Option<&'a [u8]>,
    votes: PendingVotesV1,
}

// A publisher can release its State view while waiting for asynchronous votes.
// Only this collector's authenticated challenge and verified signatures survive.
pub(super) struct PendingVotesV1 {
    challenge: PqChallengeV1,
    accepted: BTreeMap<u8, Signature>,
}

impl<'a> PqVoteCollectorV1<'a> {
    /// Limit each transport response to this size before buffering it.
    pub const MAX_FRAME_BYTES: usize = 4096;

    /// Authenticate the native successor and derive its PQ challenge before
    /// accepting any vote. Keep the proof and boundary assignment local.
    ///
    /// # Errors
    /// Missing genesis, a noncontiguous or invalid proof, or a bad key transition.
    pub fn new(
        verifier: &'a mut SumeragiPqVerifierV1,
        proof: &'a SumeragiFinalityProof,
        next_keys: Option<&'a [PublicKey]>,
    ) -> VoteResult<Self> {
        Self::new_with_beacon(verifier, proof, next_keys, None)
    }

    /// Keep the exact beacon evidence borrowed until quorum verification.
    ///
    /// # Errors
    /// Rejects wrong or missing beacon evidence and all [`Self::new`] failures.
    pub fn new_with_beacon(
        verifier: &'a mut SumeragiPqVerifierV1,
        proof: &'a SumeragiFinalityProof,
        next_keys: Option<&'a [PublicKey]>,
        beacon: Option<&'a [u8]>,
    ) -> VoteResult<Self> {
        let challenge = verifier.challenge_with_beacon(proof, next_keys, beacon)?;
        Ok(Self {
            verifier,
            proof,
            next_keys,
            beacon,
            votes: PendingVotesV1::new(challenge),
        })
    }

    /// Number of distinct valid votes still required.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.votes.remaining()
    }

    /// Admit one canonical frame from any mirror in any arrival order.
    ///
    /// # Errors
    /// Refuses invalid, foreign, duplicate and surplus votes. No unauthenticated
    /// input can occupy a slot or evict a previously authenticated signature.
    pub fn accept(&mut self, frame: &[u8]) -> VoteResult<()> {
        self.votes.accept(frame)
    }

    /// Whether this slot has already supplied a valid signature on this exact successor.
    /// Does not imply a quorum or advance the prefix.
    #[must_use]
    pub fn has_verified_slot(&self, slot: u8) -> bool {
        self.votes.accepted.contains_key(&slot)
    }

    /// Reverify and advance exactly one decision. The returned votes are in
    /// canonical native slot order for independent verification by other readers.
    ///
    /// # Errors
    /// Missing votes or refusal by the contiguous hybrid verifier.
    pub fn finish(self) -> VoteResult<(VerifiedSumeragiBlock, Vec<(u8, Signature)>)> {
        self.votes
            .verify(self.verifier, self.proof, self.next_keys, self.beacon)
    }
}

impl PendingVotesV1 {
    pub(super) fn new(challenge: PqChallengeV1) -> Self {
        Self {
            challenge,
            accepted: BTreeMap::new(),
        }
    }

    pub(super) fn remaining(&self) -> usize {
        self.challenge.quorum() - self.accepted.len()
    }

    pub(super) fn accept(&mut self, frame: &[u8]) -> VoteResult<()> {
        if self.remaining() == 0 {
            return Err(PqVoteErrorV1::Complete);
        }
        let vote =
            VoteFrameV1::decode(frame, self.challenge.network_id(), self.challenge.height())?;
        if vote.message != *self.challenge.message() {
            return Err(PqVoteErrorV1::Decision);
        }
        let key = self
            .challenge
            .keys()
            .get(usize::from(vote.slot))
            .ok_or(PqVoteErrorV1::Decision)?;
        if self.accepted.contains_key(&vote.slot) {
            return Err(PqVoteErrorV1::Duplicate);
        }
        let signature = Signature::from_bytes(&vote.signature);
        signature
            .verify(key, self.challenge.message())
            .map_err(|_| PqVoteErrorV1::Signature)?;
        self.accepted.insert(vote.slot, signature);
        Ok(())
    }

    pub(super) fn verify(
        &self,
        verifier: &mut SumeragiPqVerifierV1,
        proof: &SumeragiFinalityProof,
        next_keys: Option<&[PublicKey]>,
        beacon: Option<&[u8]>,
    ) -> VoteResult<(VerifiedSumeragiBlock, Vec<(u8, Signature)>)> {
        if self.remaining() != 0 {
            return Err(PqVoteErrorV1::Incomplete);
        }
        let votes: Vec<_> = self
            .accepted
            .iter()
            .map(|(&slot, signature)| (slot, signature.clone()))
            .collect();
        let block = verifier.verify_with_beacon(proof, next_keys, &votes, beacon)?;
        Ok((block, votes))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, identity, initialized, roster};
    use super::*;
    use crate::sumeragi::finality::build_proof;

    #[test]
    fn untrusted_mirrors_cannot_choose_the_successor_or_occupy_another_slot() {
        let root = tempfile::tempdir().unwrap();
        let mut chain = fixture();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let keys = roster();
        let genesis = initialized(&chain, &keys);
        let view = chain.state().view();
        let proof = build_proof(&view, 2).unwrap();
        let mut frames = Vec::new();
        for (slot, key) in keys.iter().enumerate() {
            let signer = PqFinalitySignerV1::create(
                &root.path().join(format!("voter-{slot}")),
                chain.network_id(),
                &identity(&chain, slot),
                key.clone(),
            )
            .unwrap();
            let (local, frame) = signer.sign_frame(&view, &genesis, None).unwrap();
            assert_eq!(local, proof);
            assert!(frame.len() <= PqVoteCollectorV1::MAX_FRAME_BYTES);
            frames.push(frame);
        }

        let mut verifier = genesis.clone();
        let mut partial = PqVoteCollectorV1::new(&mut verifier, &proof, None).unwrap();
        assert!(!partial.has_verified_slot(2));
        partial.accept(&frames[2]).unwrap();
        assert!(partial.has_verified_slot(2));
        assert!(!partial.has_verified_slot(0));
        assert!(matches!(partial.finish(), Err(PqVoteErrorV1::Incomplete)));
        assert_eq!(verifier.tip_digest(), genesis.tip_digest());

        let mut collector = PqVoteCollectorV1::new(&mut verifier, &proof, None).unwrap();
        collector.accept(&frames[3]).unwrap();
        assert!(matches!(
            collector.accept(&frames[3]),
            Err(PqVoteErrorV1::Duplicate)
        ));
        let oversized = vec![0; PqVoteCollectorV1::MAX_FRAME_BYTES + 1];
        let mut extended = frames[0].clone();
        extended.push(0);
        for invalid in [&oversized[..], &extended, &frames[0][..100], &[]] {
            assert!(matches!(
                collector.accept(invalid),
                Err(PqVoteErrorV1::Frame)
            ));
        }

        // Mutate canonical frames, so every refusal must survive valid framing.
        let changed = |alter: fn(&mut VoteFrameV1)| {
            let mut vote = norito::decode_canonical(&frames[0]).unwrap();
            alter(&mut vote);
            norito::encode_canonical(&vote).unwrap()
        };
        assert!(matches!(
            collector.accept(&changed(|v| v.version += 1)),
            Err(PqVoteErrorV1::Frame)
        ));
        assert!(matches!(
            collector.accept(&changed(|v| v.message[0] ^= 1)),
            Err(PqVoteErrorV1::Decision)
        ));
        assert!(matches!(
            collector.accept(&changed(|v| v.slot = u8::MAX)),
            Err(PqVoteErrorV1::Decision)
        ));
        assert!(matches!(
            collector.accept(&changed(|v| v.slot = 1)),
            Err(PqVoteErrorV1::Signature)
        ));
        assert!(matches!(
            collector.accept(&changed(|v| v.signature[10] ^= 1)),
            Err(PqVoteErrorV1::Signature)
        ));
        assert_eq!(collector.remaining(), 2);
        collector.accept(&frames[1]).unwrap();
        collector.accept(&frames[0]).unwrap();
        assert_eq!(collector.remaining(), 0);
        assert!(matches!(
            collector.accept(&frames[2]),
            Err(PqVoteErrorV1::Complete)
        ));
        let (block, votes) = collector.finish().unwrap();
        assert_eq!(block.height(), 2);
        assert_eq!(
            votes.iter().map(|vote| vote.0).collect::<Vec<_>>(),
            [0, 1, 3]
        );
        let mut independent = genesis;
        independent.verify(&proof, None, &votes).unwrap();
        assert_eq!(independent.tip_digest(), verifier.tip_digest());

        let successor = build_proof(&view, 3).unwrap();
        let mut next = PqVoteCollectorV1::new(&mut verifier, &successor, None).unwrap();
        assert!(matches!(
            next.accept(&frames[0]),
            Err(PqVoteErrorV1::Decision)
        ));
        assert_eq!(next.remaining(), 3);
    }
}
