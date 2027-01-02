//! Seat-bound operations for a paired validator.
//! Callers retain the original reservation through either backend's refusal.
//! Production pairs an existing Commit. First signatures stay in tests and the
//! simulator until the compiled signing model covers their call sites (§13 of
//! `specs/sumeragi_pq_finality.md`).

#[cfg(any(test, feature = "sim"))]
use iroha_allocation::AllocationBudget;

use super::HybridVerifier;
#[cfg(any(test, feature = "sim"))]
use super::{HybridProposalAuthority, HybridProposalEvidence};
use crate::{
    crypto::{Signer, SigningError},
    message::VoteKind,
    pq::{PqSignature, PqSigner},
    types::{EpochId, Hash32, Signature, ValidatorIndex},
};
#[cfg(any(test, feature = "sim"))]
use crate::{
    message::ProposalMessage,
    preimage,
    prepare_admission::{ExecutionAdmission, PrepareSigningRequest},
    proposal_admission::{ProposalAdmission, ProposalSigningRequest},
};

/// A local key pair bound to one seat of an externally authenticated height.
/// No wire input or suite selector can construct a signing request here.
pub struct HybridSigner<'a> {
    verifier: &'a HybridVerifier<'a>,
    seat: ValidatorIndex,
    bls: &'a dyn Signer,
    pq: &'a dyn PqSigner,
}

impl<'a> HybridSigner<'a> {
    /// Match both local signing keys to the same verified roster position.
    ///
    /// # Errors
    /// Refuses absent, stale or mismatched keys before calling either signer.
    pub fn new(
        verifier: &'a HybridVerifier<'a>,
        bls: &'a dyn Signer,
        pq: &'a dyn PqSigner,
    ) -> Result<Self, SigningError> {
        let seat = verifier
            .config
            .committee
            .index_of(bls.public_key())
            .ok_or(SigningError::InvalidInput)?;
        if verifier.roster.get(seat) != Some(pq.pq_public_key()) {
            return Err(SigningError::InvalidInput);
        }
        Ok(Self {
            verifier,
            seat,
            bls,
            pq,
        })
    }

    fn matches(&self, instance: Hash32, epoch: EpochId, height: u64) -> bool {
        instance == *self.verifier.instance
            && epoch == self.verifier.config.epoch.id
            && height == self.verifier.height
    }

    // Verify against the pinned seat, even if a backend returns a successful
    // signature for a different key or preimage. Never expose a partial pair.
    fn finish(&self, msg: &[u8], bls: Signature) -> Result<(Signature, PqSignature), SigningError> {
        let crypto = self.verifier.crypto;
        let key = self
            .verifier
            .config
            .committee
            .get(self.seat)
            .ok_or(SigningError::InvalidInput)?;
        if !crypto.verify(key, msg, &bls) {
            return Err(SigningError::Refused);
        }
        let key = self
            .verifier
            .roster
            .get(self.seat)
            .ok_or(SigningError::InvalidInput)?;
        let pq = self.pq.pq_sign(msg)?;
        if !crypto.verify_pq(key, msg, &pq) {
            return Err(SigningError::Refused);
        }
        Ok((bls, pq))
    }

    /// Attach ML-DSA to the reducer's own Commit. The local safety owner supplies its
    /// current durable record, never a record supplied by the requesting peer. Require
    /// both halves of the exact Prepare lock before entering the signing backend.
    /// No additional classical signing operation is issued here.
    ///
    /// # Errors
    /// Reject a different seat, context, view, decision, expired lock, invalid
    /// Prepare certificate, invalid local vote or a refusal from the signing backend.
    pub fn pair_commit(
        &self,
        saved: &crate::safety::SafetyRecord,
        prepare_signatures: &crate::pq::PqSignatures,
        vote: &crate::message::Vote,
    ) -> Result<PqSignature, SigningError> {
        let invalid = SigningError::InvalidInput;
        let lock = saved.lock.as_ref().ok_or(SigningError::InvalidInput)?;
        if !self.matches(saved.instance, saved.epoch, saved.height)
            || saved.key != *self.bls.public_key()
            || saved.check_consistency().is_err()
            || saved.timeout_view().is_some_and(|v| v >= lock.view)
            || saved.resume_view() != lock.view
            || lock.kind != VoteKind::Prepare
            || vote.kind != VoteKind::Commit
            || vote.signer != self.seat
            || !self.matches(vote.instance, vote.epoch, vote.height)
            || vote.view != lock.view
            || vote.value() != lock.value()
        {
            return Err(invalid);
        }
        self.verifier
            .verify_qc(lock, prepare_signatures)
            .map_err(|_| SigningError::InvalidInput)?;
        let (_, signature) = self.finish(&vote.preimage(), vote.sig.clone())?;
        Ok(signature)
    }

    /// Sign a first Prepare using the original execution admission.
    ///
    /// # Errors
    /// Refuses foreign sources or certified exceptions. Preserves the original
    /// application or backend refusal without returning either signature.
    #[cfg(any(test, feature = "sim"))]
    pub fn sign_prepare(
        &self,
        request: &PrepareSigningRequest,
        admission: &ExecutionAdmission,
    ) -> Result<(Signature, PqSignature), SigningError> {
        if !self.matches(request.instance(), request.epoch(), request.height())
            || request.certified()
            || request.result() != admission.result()
        {
            return Err(SigningError::InvalidInput);
        }
        let msg = preimage::vote_preimage(
            VoteKind::Prepare,
            &request.instance(),
            &request.epoch(),
            request.height(),
            request.view(),
            &request.block_hash(),
            &request.result(),
        );
        self.finish(&msg, self.bls.sign_prepare(request, admission)?)
    }

    /// Check a fresh proposal's exact paired attachments and original paid
    /// payload before the builder's publication check. The draft's leader
    /// signature field is ignored. Only the newly returned pair may be used.
    ///
    /// # Errors
    /// Refuses a foreign source, a certified reproposal, wrong leader, missing
    /// evidence or a classical attachment commitment. Propagates local refusal.
    #[cfg(any(test, feature = "sim"))]
    pub fn sign_proposal(
        &self,
        request: &ProposalSigningRequest,
        admission: &ProposalAdmission,
        authority: HybridProposalAuthority<'_>,
        draft: &ProposalMessage,
        evidence: HybridProposalEvidence<'_>,
        budget: &AllocationBudget,
    ) -> Result<(Signature, PqSignature), SigningError> {
        let proposal = &draft.proposal;
        if !self.matches(request.instance(), request.epoch(), request.height())
            || request.certified()
            || request.view() != proposal.view
            || (request.parent_hash(), request.parent_result()) != authority.tip
            || request.payload_hash() != proposal.header.payload_hash
            || !request.payload().admitted_to(budget)
            || u32::try_from(request.payload().as_slice().len()).ok()
                != Some(proposal.header.payload_len)
        {
            return Err(SigningError::InvalidInput);
        }
        let (bh, ad, leader) = self
            .verifier
            .proposal_subject(authority, draft, evidence, budget)
            .map_err(|_| SigningError::InvalidInput)?;
        // A high PrepareQC permits fresh signing only after the paired exclusion
        // has been verified. It never grants a certified admission exemption.
        if proposal.required_high().is_some()
            || leader != self.seat
            || bh != request.block_hash()
            || ad != request.attachments_digest()
            || preimage::payload_hash(self.verifier.crypto, request.payload().as_slice())
                != request.payload_hash()
        {
            return Err(SigningError::InvalidInput);
        }
        let msg = preimage::prop_preimage(
            &request.instance(),
            &request.epoch(),
            request.height(),
            request.view(),
            &bh,
            &ad,
        );
        self.finish(&msg, self.bls.sign_proposal(request, admission)?)
    }
}
