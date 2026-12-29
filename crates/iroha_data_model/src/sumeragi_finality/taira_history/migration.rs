//! Four-seat certification for the original Taira monetary migration.
//!
//! An archive attestation is never a vote, spending permission or substitute
//! for a current block. Certification binds independently reconstructed rows
//! to a particular source, release and target. The encoding pin is available
//! only after ordinary finality has certified the first two current decisions.

use super::{TairaEncodingBoundaryV1, TairaHistoryV1, TairaSourceAnchorV1};
use crate::{
    block::BlockHeader,
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
    },
};
use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, Signature};

/// Height ratified on the original network. A stop height never moves this anchor.
pub const FOUNDATION_HEIGHT: u64 = 5527;
/// Block present in all four original durable foundation markers.
pub const FOUNDATION_BLOCK: [u8; 32] = [
    0x9a, 0x8f, 0xeb, 0xac, 0x85, 0xdd, 0xc1, 0x7b, 0x5d, 0x13, 0xda, 0xc9, 0x2f, 0xfa, 0xce, 0xc7,
    0xe4, 0x05, 0x44, 0x83, 0x9b, 0x46, 0x1a, 0x55, 0x1d, 0x09, 0x5a, 0xea, 0xde, 0x7e, 0x62, 0x29,
];
const DOMAIN: &[u8] = b"iroha:taira:monetary-migration:attest:v1\0";
const MAX_CERTIFICATE: usize = 8192;

/// Commitments independently computed by each validator. Each digest
/// covers an entire canonical artifact, never an unframed list of fields.
///
/// The names of the three types in their frames begin with `TairaCut`. An earlier layout, which
/// nobody signed, had other names. So no reader of one layout takes a frame of the other.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::TairaCutEvidenceV1")]
pub struct TairaMigrationEvidenceV1 {
    /// SHA-256 of the predecessor snapshot payload, authenticated by each seat.
    pub source_snapshot: [u8; 32],
    /// Source World *after* publication. Confirmed by the next certified block.
    pub published_source: [u8; 32],
    /// SHA-256 of the ordered controller, issuer and balance import.
    pub monetary_rows: [u8; 32],
    /// Original replay membership, including rejects and the separately stored tip.
    pub external_index: [u8; 32],
    /// Original signed transaction inputs, positions, outcomes and receipts.
    pub external_receipts: [u8; 32],
    /// Historical commitments including anonymous ballot leaves.
    pub all_index: [u8; 32],
    /// Original receipts including those leaves.
    pub all_receipts: [u8; 32],
    /// Application financial history, grants, reserves and spend protections.
    pub obligations: [u8; 32],
    /// Independently authorized scope and effective change set.
    pub authorization: [u8; 32],
    /// Exact host release and execution profile approved for this change.
    pub release: [u8; 32],
    /// Immutable successor snapshot payload at A+1.
    pub target_snapshot: [u8; 32],
    /// Published target World recomputed from restored A+1 storage.
    pub published_target: [u8; 32],
    /// SHA-256 of the canonical native-context record of A+1, which every seat installs.
    /// The certified result of A+1 fixes the last write of each key, but not the order of the
    /// writes nor an earlier write of the same key. So two records can fit it.
    pub target_context: [u8; 32],
    /// The one block A+2 that all four seats hold. Its parent root alone does not select it:
    /// another valid A+2 over the same A+1 names the same root.
    pub successor_block: HashOf<BlockHeader>,
    /// Execution result certified for that block A+2.
    pub successor_result: [u8; 32],
    /// Number of finished multisig proposals of the predecessor whose names stay reserved.
    /// Never 0. A node cannot read the signed choices, so the statement repeats this pair.
    pub reservations_count: u32,
    /// Digest over those proposals, as in the signed choices.
    pub reservations_sha256: [u8; 32],
}

impl TairaMigrationEvidenceV1 {
    fn validate(&self) -> Result<(), MigrationError> {
        if [
            self.source_snapshot,
            self.published_source,
            self.monetary_rows,
            self.external_index,
            self.external_receipts,
            self.all_index,
            self.all_receipts,
            self.obligations,
            self.authorization,
            self.release,
            self.target_snapshot,
            self.published_target,
            self.target_context,
            self.successor_result,
            self.reservations_sha256,
        ]
        .contains(&[0; 32])
            || self.reservations_count == 0
            || self.source_snapshot == self.target_snapshot
            || self.published_source == self.published_target
        {
            return Err(MigrationError::Evidence);
        }
        Ok(())
    }

    /// Require exactly the certified block A+2 that these facts name.
    ///
    /// The caller has verified the block itself. Every reader of this evidence that sees A+2
    /// calls this in addition to the comparison of its parent block and parent root.
    ///
    /// # Errors
    /// Refuses the A+2 of another run, and the same block with another execution result.
    pub fn check_successor(
        &self,
        block: HashOf<BlockHeader>,
        result: [u8; 32],
    ) -> Result<(), MigrationError> {
        if block != self.successor_block || result != self.successor_result {
            return Err(MigrationError::Successor);
        }
        Ok(())
    }
}

/// A single, non-transferable transition from the authenticated archived tip A.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::TairaCutStatementV1")]
pub struct TairaMigrationPlanV1 {
    boundary: TairaEncodingBoundaryV1,
    source_consensus: [u8; 32],
    source_execution_world: [u8; 32],
    source_state: [u8; 32],
    committee: [PublicKey; 4],
    evidence: TairaMigrationEvidenceV1,
}

/// A complete set of signatures over one canonical plan in finalizing committee order.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::TairaCutCertificateV1")]
pub struct TairaMigrationCertificateV1 {
    plan: TairaMigrationPlanV1,
    signatures: [Signature; 4],
}

/// A certification refusal exposes no account, financial or signature data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MigrationError {
    /// Invalid provenance or stale source decision.
    #[error("Taira migration source mismatch")]
    Source,
    /// Missing or changed authorization, inventory, snapshot or release evidence.
    #[error("Taira migration evidence mismatch")]
    Evidence,
    /// Wrong electorate or signature.
    #[error("Taira migration requires all four authenticated validator signatures")]
    Signatures,
    /// Missing canonical certificate.
    #[error("Taira migration certificate is malformed or noncanonical")]
    Encoding,
    /// The existing native finality verifier refused a current successor.
    #[error("Taira migration current decisions or published roots differ")]
    Successor,
}

fn foundation() -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::prehashed(FOUNDATION_BLOCK))
}

impl TairaMigrationPlanV1 {
    /// Construct exactly the statement independently reproduced by a validator.
    /// The caller supplies the reviewed first current decision and locally
    /// computed evidence. No key, chain identity or source height comes from a file of signatures.
    ///
    /// # Errors
    /// Refuses a foreign network, an invalid boundary, empty evidence or a non-BLS electorate.
    pub fn prepare(
        anchor: &TairaSourceAnchorV1,
        current_block: HashOf<BlockHeader>,
        current_result: [u8; 32],
        evidence: TairaMigrationEvidenceV1,
    ) -> Result<Self, MigrationError> {
        if anchor.network_id().as_bytes() != &TAIRA_NETWORK_ID_V1
            || anchor.genesis_hash() != anchor.network_id().into_genesis_hash()
            || anchor.committee().len() != 4
        {
            return Err(MigrationError::Source);
        }
        let boundary = TairaEncodingBoundaryV1 {
            network: anchor.network_id(),
            foundation_height: FOUNDATION_HEIGHT,
            foundation_block: foundation(),
            last_archived: anchor.height(),
            archived_block: anchor.block_hash(),
            archived_result: anchor.result(),
            current_block,
            current_result,
        };
        let plan = Self {
            boundary,
            source_consensus: anchor.core_hash(),
            source_execution_world: anchor.world_state_root().0,
            source_state: anchor.post_state_root().into(),
            committee: std::array::from_fn(|i| {
                anchor.committee()[i].validator.public_key().clone()
            }),
            evidence,
        };
        plan.validate()?;
        Ok(plan)
    }

    fn validate(&self) -> Result<(), MigrationError> {
        self.boundary
            .validate(self.boundary.network, FOUNDATION_HEIGHT, foundation())
            .map_err(|_| MigrationError::Source)?;
        self.evidence.validate()?;
        if [
            self.boundary.foundation_block,
            self.boundary.archived_block,
            self.boundary.current_block,
        ]
        .contains(&self.evidence.successor_block)
        {
            return Err(MigrationError::Evidence);
        }
        if [
            self.source_consensus,
            self.source_execution_world,
            self.source_state,
        ]
        .contains(&[0; 32])
        {
            return Err(MigrationError::Source);
        }
        for (i, key) in self.committee.iter().enumerate() {
            if key.try_algorithm().ok() != Some(Algorithm::BlsNormal)
                || self.committee[..i].contains(key)
            {
                return Err(MigrationError::Signatures);
            }
        }
        Ok(())
    }

    /// Reproduce the exact plan and encoding boundary from an authenticated prefix and
    /// both certified current decisions before requesting any detached attestations.
    /// The caller must compare the boundary and the local evidence with independent pins.
    /// This check grants no migration authority. It leaves the original history unchanged.
    ///
    /// # Errors
    /// Refuses a mismatched source, noncontiguous decision, changed consensus mode,
    /// invalid plan, either inconsistent published World root, or an A+2 that the evidence
    /// does not name.
    pub fn prepare_handoff(
        before_last: &TairaHistoryV1,
        last: &SumeragiFinalityProof,
        current: &SumeragiFinalityProof,
        successor: &SumeragiFinalityProof,
        local: TairaMigrationEvidenceV1,
    ) -> Result<(Self, TairaEncodingBoundaryV1), MigrationError> {
        let mut history = before_last.clone();
        let anchor = history
            .advance_with_source_anchor(last)
            .map_err(|_| MigrationError::Source)?;
        let first = history
            .advance_current(current)
            .map_err(|_| MigrationError::Successor)?;
        let expected = Self::prepare(&anchor, first.header().hash(), first.result().0, local)?;
        let second = history
            .advance_current(successor)
            .map_err(|_| MigrationError::Successor)?;
        second
            .verify_immediate_global_successor_of(&first, anchor.network_id(), TAIRA_CHAIN_ID_V1)
            .map_err(|_| MigrationError::Successor)?;
        for block in [&first, &second] {
            let schedule = &block.commitment().schedule;
            if schedule.current.mode != ConsensusMode::Npos
                || schedule
                    .boundary
                    .as_ref()
                    .is_some_and(|b| b.next.mode != ConsensusMode::Npos)
            {
                return Err(MigrationError::Successor);
            }
        }
        if first.header().prev_block_hash() != Some(anchor.block_hash())
            || first.commitment().execution.parent_world_state_root.0 != local.published_source
            || second.commitment().execution.parent_world_state_root.0 != local.published_target
        {
            return Err(MigrationError::Successor);
        }
        local.check_successor(second.header().hash(), second.result().0)?;
        let boundary = expected.boundary;
        Ok((expected, boundary))
    }

    /// Domain-separated canonical message for each validator's local signing service.
    ///
    /// # Errors
    /// Refuses malformed evidence or a noncanonical statement.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, MigrationError> {
        self.validate()?;
        let mut bytes = DOMAIN.to_vec();
        bytes.extend_from_slice(TAIRA_CHAIN_ID_V1.as_bytes());
        bytes.extend_from_slice(
            &norito::encode_canonical(self).map_err(|_| MigrationError::Encoding)?,
        );
        Ok(bytes)
    }

    /// Read back a statement that [`Self::signing_bytes`] wrote, for the program that signs it.
    /// This proves the form only. The signer still compares every value with its own files.
    ///
    /// # Errors
    /// Refuses another domain or chain, trailing or noncanonical bytes, and an invalid plan.
    pub fn from_signing_bytes(bytes: &[u8]) -> Result<Self, MigrationError> {
        let frame = bytes
            .strip_prefix(DOMAIN)
            .and_then(|rest| rest.strip_prefix(TAIRA_CHAIN_ID_V1.as_bytes()))
            .filter(|frame| !frame.is_empty() && frame.len() <= MAX_CERTIFICATE)
            .ok_or(MigrationError::Encoding)?;
        let plan: Self = norito::decode_canonical_with_limits(
            frame,
            norito::canonical_decode_limits(frame.len()),
        )
        .map_err(|_| MigrationError::Encoding)?;
        if plan.signing_bytes()? != bytes {
            return Err(MigrationError::Encoding);
        }
        Ok(plan)
    }

    /// The foundation, A and A+1, each with its height or result.
    #[must_use]
    pub fn boundary(&self) -> &TairaEncodingBoundaryV1 {
        &self.boundary
    }

    /// Consensus hash, execution World root and State root of A, in this order.
    #[must_use]
    pub fn source_commitments(&self) -> [[u8; 32]; 3] {
        [
            self.source_consensus,
            self.source_execution_world,
            self.source_state,
        ]
    }

    /// The four validators that finalized A, in the order of their signatures.
    #[must_use]
    pub fn committee(&self) -> &[PublicKey; 4] {
        &self.committee
    }

    /// The values that this statement certifies.
    #[must_use]
    pub fn evidence(&self) -> &TairaMigrationEvidenceV1 {
        &self.evidence
    }

    /// Collect signatures without accepting a roster selected by the submitter.
    ///
    /// # Errors
    /// Rejects any missing, reordered, unrelated or substituted signature.
    pub fn assemble(
        &self,
        signatures: [Signature; 4],
    ) -> Result<TairaMigrationCertificateV1, MigrationError> {
        let message = self.signing_bytes()?;
        for (key, sig) in self.committee.iter().zip(&signatures) {
            sig.verify(key, &message)
                .map_err(|_| MigrationError::Signatures)?;
        }
        Ok(TairaMigrationCertificateV1 {
            plan: self.clone(),
            signatures,
        })
    }
}

impl TairaMigrationCertificateV1 {
    /// Exact bytes for independent transport to another validator.
    ///
    /// # Errors
    /// Rejects an invalid certificate or oversized encoding.
    pub fn to_bytes(&self) -> Result<Vec<u8>, MigrationError> {
        self.plan.assemble(self.signatures.clone())?;
        let bytes = norito::encode_canonical(self).map_err(|_| MigrationError::Encoding)?;
        if bytes.len() > MAX_CERTIFICATE {
            return Err(MigrationError::Encoding);
        }
        Ok(bytes)
    }

    /// Authenticate a certificate against an independently reproduced plan.
    ///
    /// # Errors
    /// Refuses unbounded, noncanonical, self-authorized or stale certificates.
    pub fn verify_bytes(
        bytes: &[u8],
        expected: &TairaMigrationPlanV1,
    ) -> Result<Self, MigrationError> {
        if bytes.is_empty() || bytes.len() > MAX_CERTIFICATE {
            return Err(MigrationError::Encoding);
        }
        let cert: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| MigrationError::Encoding)?;
        if cert.plan != *expected {
            return Err(MigrationError::Evidence);
        }
        if cert.to_bytes()? != bytes {
            return Err(MigrationError::Encoding);
        }
        Ok(cert)
    }

    /// Verify the final archive decision, first two current decisions and
    /// publication roots on a copy. Return the exact commissioning boundary.
    /// The original history remains untouched on failure and success.
    ///
    /// # Errors
    /// Refuses any mismatch with local read-back, an invalid archive,
    /// failed signature, noncontiguous native decision or wrong published World.
    pub fn verify_handoff(
        certificate: &[u8],
        before_last: &TairaHistoryV1,
        last: &SumeragiFinalityProof,
        current: &SumeragiFinalityProof,
        successor: &SumeragiFinalityProof,
        local: TairaMigrationEvidenceV1,
    ) -> Result<TairaEncodingBoundaryV1, MigrationError> {
        let (expected, boundary) =
            TairaMigrationPlanV1::prepare_handoff(before_last, last, current, successor, local)?;
        Self::verify_bytes(certificate, &expected)?;
        Ok(boundary)
    }
}

#[cfg(test)]
mod tests;
