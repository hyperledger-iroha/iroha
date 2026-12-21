//! Proof-bound inputs for checking a separate authorization against an
//! archived finalizing committee. An anchor carries no transition authority.

use super::{FinalityReadError, SumeragiFinalityProof, TairaHistoryV1};
use crate::{
    NetworkId,
    block::{BlockHeader, CommitCertificate},
    sumeragi::epoch::ValidatorCommitteeMemberV1,
    sumeragi_finality::{ExecutionResultCommitment, KeyedStateRoot},
};
use iroha_crypto::{Hash, HashOf};
use iroha_sumeragi::message::BlockHeader as CoreHeader;

/// The authenticated decision and exact BLS electorate at one archived
/// height. There is deliberately no public constructor or wire decoder.
/// Rebuild this evidence by verifying the contiguous history from the
/// original signed genesis. A consumer must independently pin the intended
/// cut and verify any new statement under its own authorization rules.
#[derive(Clone, Debug)]
pub struct TairaSourceAnchorV1 {
    genesis_hash: HashOf<BlockHeader>,
    header: BlockHeader,
    core_header: CoreHeader,
    certificate: CommitCertificate,
    active_result: bool,
    core_hash: [u8; 32],
    result: [u8; 32],
    commitment: ExecutionResultCommitment,
}

impl TairaHistoryV1 {
    /// Advance one archived decision and retain its authenticated identity,
    /// execution and ordered current committee. The ordinary archive verifier
    /// checks the exact proposal and certificate, including every election,
    /// roster and proof of possession, before this evidence is available.
    ///
    /// # Errors
    /// Same refusals as [`Self::advance`]. A failed edge leaves the tip unchanged.
    pub fn advance_with_source_anchor(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<TairaSourceAnchorV1, FinalityReadError> {
        let edge = self.advance_archive(proof)?;
        let (result_header, commitment) = edge.certified_result.into_parts();
        let (_, core_hash, result) = self.tip();
        Ok(TairaSourceAnchorV1 {
            genesis_hash: self.native.genesis.hash(),
            header: proof.block_header,
            core_header: edge.header,
            certificate: edge.certificate,
            active_result: result_header.is_active(),
            core_hash,
            result,
            commitment,
        })
    }
}

impl TairaSourceAnchorV1 {
    /// Genesis-derived network of the authenticated finalizing epoch.
    #[must_use]
    pub fn network_id(&self) -> NetworkId {
        self.commitment.schedule.current.network_id
    }

    /// Header hash of the original independently pinned signed genesis.
    #[must_use]
    pub fn genesis_hash(&self) -> HashOf<BlockHeader> {
        self.genesis_hash
    }

    /// One-based certified source height H, strictly after genesis.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.commitment.height
    }

    /// Original header including its authenticated parent hash.
    #[must_use]
    pub fn header(&self) -> BlockHeader {
        self.header
    }

    /// Original consensus header authenticated against the parent, scheduled
    /// authority, availability table and proposal on this archive walk.
    #[must_use]
    pub fn core_header(&self) -> &CoreHeader {
        &self.core_header
    }

    /// Original canonical certificate in the archive exporter’s container.
    /// This includes the QC of this height, independent of any earlier QC
    /// embedded in its payload. Reading this grants no native body custody.
    #[must_use]
    pub fn archive_certificate(&self) -> &CommitCertificate {
        &self.certificate
    }

    /// Activity of the exact certified result header at this height.
    #[must_use]
    pub fn active_result(&self) -> bool {
        self.active_result
    }

    /// Ledger block hash at H.
    #[must_use]
    pub fn block_hash(&self) -> HashOf<BlockHeader> {
        self.header.hash()
    }

    /// Native consensus block hash at H, distinct from the ledger header hash.
    #[must_use]
    pub fn core_hash(&self) -> [u8; 32] {
        self.core_hash
    }

    /// Native result certified at H.
    #[must_use]
    pub fn result(&self) -> [u8; 32] {
        self.result
    }

    /// Ordered electorate that finalized H, including keys and proofs of
    /// possession. The scheduled successor committee may differ.
    #[must_use]
    pub fn committee(&self) -> &[ValidatorCommitteeMemberV1] {
        &self.commitment.schedule.current.committee
    }

    /// Certified execution and complete epoch schedule at H.
    #[must_use]
    pub fn commitment(&self) -> &ExecutionResultCommitment {
        &self.commitment
    }

    /// Complete World after publication of H - 1, on which H executed.
    #[must_use]
    pub fn parent_world_state_root(&self) -> KeyedStateRoot {
        self.commitment.execution.parent_world_state_root
    }

    /// Complete World immediately after H executed. To establish the
    /// published World at H, verify the parent World root at H + 1.
    #[must_use]
    pub fn world_state_root(&self) -> KeyedStateRoot {
        self.commitment.execution.world_state_root
    }

    /// Pre-state root of the witnessed keys at H, not the complete World.
    #[must_use]
    pub fn parent_state_root(&self) -> Hash {
        self.commitment.execution.parent_state_root
    }

    /// Post-state root of the witnessed keys at H, not the complete World.
    #[must_use]
    pub fn post_state_root(&self) -> Hash {
        self.commitment.execution.post_state_root
    }
}
