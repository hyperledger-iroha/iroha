//! First-signing operations for the isolated paired candidate.
//! Callers retain the original reservation through either backend's refusal.

use iroha_allocation::AllocationBudget;

use super::{HybridProposalAuthority, HybridProposalEvidence, HybridVerifier};
use crate::{
    crypto::{Signer, SigningError},
    message::{ProposalMessage, VoteKind},
    pq::{PqSignature, PqSigner},
    preimage,
    prepare_admission::{ExecutionAdmission, PrepareSigningRequest},
    proposal_admission::{ProposalAdmission, ProposalSigningRequest},
    types::{EpochId, Hash32, Signature, ValidatorIndex},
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

    /// Sign a first Prepare using the original execution admission.
    ///
    /// # Errors
    /// Refuses foreign sources or certified exceptions. Preserves the original
    /// application or backend refusal without returning either signature.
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
