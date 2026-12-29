//! Borrowed evidence for the proposed suite. There is no wire decoder or
//! production signing operation here. The schedule and committed tip must
//! come from the reader's trusted history, independently of the proposal.

use iroha_allocation::AllocationBudget;

use super::{CertError, HybridError, HybridVerifier, PqSignature, PqSignatures, PqVerifier};
use crate::{
    availability::{self, AvailabilityFrame},
    message::{BlockHeader, Echo, ProposalMessage},
    preimage,
    topology::Topology,
    types::{Hash32, ValidatorIndex},
};

/// Inputs from the already authenticated prefix. A hybrid verifier is
/// mandatory for every non-genesis parent in this isolated experiment.
#[derive(Clone, Copy)]
pub struct HybridProposalAuthority<'a> {
    /// Height of the chain's authenticated genesis.
    pub genesis_height: u64,
    /// Hash and execution result of the committed tip at height h−1.
    pub tip: (Hash32, Hash32),
    /// Historical verifier of h−1. Absent only for the genesis parent.
    pub parent: Option<&'a HybridVerifier<'a>>,
    /// Demotions in protocol order derived from the committed skip window.
    pub demoted: &'a [ValidatorIndex],
}

/// The ML-DSA attachments of a paired proposal.
/// All optional lists must correspond one-to-one with the classical objects.
#[derive(Clone, Copy)]
pub struct HybridProposalEvidence<'a> {
    /// Signature by the original author, even on reproposal.
    pub manifest: &'a PqSignature,
    /// Ordered timeout list, required after view zero.
    pub justify: Option<&'a PqSignatures>,
    /// Ordered list for the justification's high PrepareQC, when carried.
    pub high: Option<&'a PqSignatures>,
    /// Ordered timeout list of the exclusion certificate, when carried.
    pub exclusion: Option<&'a PqSignatures>,
    /// Ordered list for the exclusion certificate's own high PrepareQC.
    pub exclusion_high: Option<&'a PqSignatures>,
    /// Ordered list for the parent CommitQC.
    pub parent_qc: Option<&'a PqSignatures>,
}

impl HybridVerifier<'_> {
    /// Authenticate an outstanding probe reply at this reported height.
    /// The recovery reducer still owns freshness, local-key filtering and
    /// counting distinct replies before changing an anchoring decision.
    ///
    /// # Errors
    /// A stale nonce, wrong epoch, foreign key or either invalid signature.
    pub fn verify_echo(
        &self,
        expected_nonce: u64,
        echo: &Echo,
        sig: &PqSignature,
    ) -> Result<(), HybridError> {
        if echo.nonce != expected_nonce {
            return Err(HybridError::Probe);
        }
        if echo.epoch != self.config.epoch.id {
            return Err(HybridError::Bls(CertError::WrongEpoch));
        }
        let seat = self
            .config
            .committee
            .index_of(&echo.key)
            .ok_or(HybridError::Bls(CertError::SignerOutOfRange))?;
        let msg = preimage::echo_preimage(self.instance, &echo.epoch, expected_nonce, self.height);
        if !self.crypto.verify(&echo.key, &msg, &echo.sig) {
            return Err(HybridError::Bls(CertError::BadSignature));
        }
        PqVerifier::new(self.crypto, &self.roster)
            .verify_one(seat, &msg, sig)
            .map_err(HybridError::Pq)
    }

    /// Check both manifest signatures and all original BLS row signatures.
    /// The result is only a block identity. It cannot establish payload custody.
    ///
    /// # Errors
    /// Wrong source, malformed table, invalid signature or foreign allocation.
    pub fn verify_manifest(
        &self,
        header: &BlockHeader,
        frame: &AvailabilityFrame,
        sig: &PqSignature,
        budget: &AllocationBudget,
    ) -> Result<Hash32, HybridError> {
        if header.height != self.height {
            return Err(HybridError::Height);
        }
        if header.skipped_leaders.len() > self.config.committee.n() {
            return Err(HybridError::Proposal(
                crate::message::Defect::SkippedLeaders,
            ));
        }
        let manifest = availability::verify_manifest(
            *self.instance,
            self.config,
            header,
            frame,
            budget,
            self.crypto,
        )
        .map_err(HybridError::Availability)?;
        let (bytes, used) = availability::verified_manifest_statement(&manifest);
        PqVerifier::new(self.crypto, &self.roster)
            .verify_one(header.proposer, &bytes[..used], sig)
            .map_err(HybridError::Pq)?;
        Ok(manifest.block_hash())
    }

    /// Check a proposal together with both paired TCs, their nested high PrepareQCs,
    /// parent CommitQC and signed RS16 table. Return the block and attachment
    /// digests only after verifying both leader signatures on that exact pair.
    ///
    /// # Errors
    /// Missing or spurious evidence, invalid signature or inconsistent history.
    /// A refusal alone makes no attribution of a signed protocol defect.
    pub fn verify_proposal(
        &self,
        authority: HybridProposalAuthority<'_>,
        message: &ProposalMessage,
        evidence: HybridProposalEvidence<'_>,
        signature: &PqSignature,
        budget: &AllocationBudget,
    ) -> Result<(Hash32, Hash32), HybridError> {
        let (bh, ad, leader) = self.proposal_subject(authority, message, evidence, budget)?;
        let key = self
            .config
            .committee
            .get(leader)
            .ok_or(HybridError::History)?;
        let msg = preimage::prop_preimage(
            self.instance,
            &message.proposal.header.epoch,
            self.height,
            message.proposal.view,
            &bh,
            &ad,
        );
        if !self.crypto.verify(key, &msg, &message.proposal.sig) {
            return Err(HybridError::Bls(CertError::BadSignature));
        }
        PqVerifier::new(self.crypto, &self.roster)
            .verify_one(leader, &msg, signature)
            .map_err(HybridError::Pq)?;
        Ok((bh, ad))
    }

    // Shared by the reader and first signer. No leader signature is
    // examined until all paired attachments and the body header agree.
    pub(super) fn proposal_subject(
        &self,
        authority: HybridProposalAuthority<'_>,
        message: &ProposalMessage,
        evidence: HybridProposalEvidence<'_>,
        budget: &AllocationBudget,
    ) -> Result<(Hash32, Hash32, ValidatorIndex), HybridError> {
        let p = &message.proposal;
        if p.height != self.height || p.header.height != self.height {
            return Err(HybridError::Height);
        }
        if p.instance != *self.instance {
            return Err(HybridError::Bls(CertError::WrongInstance));
        }
        let parent_height = self.height - 1;
        let genesis = parent_height == authority.genesis_height;
        if parent_height < authority.genesis_height
            || genesis != authority.parent.is_none()
            || authority.demoted.len() > self.config.committee.f()
        {
            return Err(HybridError::History);
        }
        let topology = Topology::from_demoted(
            self.crypto,
            self.instance,
            &self.config.epoch,
            &self.config.committee,
            self.height,
            authority.demoted,
        );
        if topology.demoted() != authority.demoted {
            return Err(HybridError::History);
        }
        if let Some(prev) = authority.parent
            && (prev.height != parent_height
                || prev.instance != self.instance
                || !(self.config.same_authority(prev.config) || self.config.follows(prev.config))
                || (prev.config.epoch.authority_generation
                    == self.config.epoch.authority_generation
                    && prev.roster.keys() != self.roster.keys()))
        {
            return Err(HybridError::History);
        }
        if p.parent_qc.is_some() != evidence.parent_qc.is_some()
            || p.justify.is_some() != evidence.justify.is_some()
            || p.justify
                .as_ref()
                .and_then(|tc| tc.high_pqc.as_ref())
                .is_some()
                != evidence.high.is_some()
            || p.exclusion.is_some() != evidence.exclusion.is_some()
            || p.exclusion
                .as_ref()
                .and_then(|tc| tc.high_pqc.as_ref())
                .is_some()
                != evidence.exclusion_high.is_some()
        {
            return Err(HybridError::Attachments);
        }
        let mut parent = None;
        if let Some(reason) = p.parent_defect(genesis, parent_height, authority.tip, |qc| {
            parent = authority
                .parent
                .zip(evidence.parent_qc)
                .and_then(|(verifier, list)| verifier.verify_qc(qc, list).ok());
            parent.is_some()
        }) {
            return Err(HybridError::Proposal(reason));
        }
        let mut justify = None;
        let mut exclusion = None;
        if let Some(reason) = p.justify_defect(self.height, |tc| {
            // The shared shape check visits the justification first and the optional
            // exclusion second. Each must verify both of its own signature lists.
            let (list, high, digest) = if justify.is_none() {
                (evidence.justify, evidence.high, &mut justify)
            } else {
                (evidence.exclusion, evidence.exclusion_high, &mut exclusion)
            };
            *digest = list.and_then(|list| self.verify_tc(tc, list, high).ok());
            digest.is_some()
        }) {
            return Err(HybridError::Proposal(reason));
        }
        if justify.is_some() != p.justify.is_some() || exclusion.is_some() != p.exclusion.is_some()
        {
            return Err(HybridError::Attachments);
        }
        let bh =
            self.verify_manifest(&p.header, &message.availability, evidence.manifest, budget)?;
        if let Some(reason) = p.header_defect(
            *self.instance,
            self.height,
            authority.tip,
            self.config,
            &topology,
            bh,
            |_| true,
        ) {
            return Err(HybridError::Proposal(reason));
        }
        let ad = preimage::attachment_hash(
            self.crypto,
            justify.as_ref(),
            parent.as_ref(),
            exclusion.as_ref(),
        );
        let leader = topology.leader(p.view);
        Ok((bh, ad, leader))
    }
}
