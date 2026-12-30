//! History of the original Taira NPoS testnet. The fixed origin was checked
//! with the predecessor release's signed-genesis reader and the first commit.
//! Historical actions remain opaque. A restart can also exclude a direct
//! SCCP forgery submission from one authenticated decision by its dispatch
//! envelope. This reader cannot issue a transaction, State, or payment receipt.
//!
//! An adoption exporter supplies the original committed fields and the same
//! signatures in the current certificate container. No retired account or
//! signature decoder is available here. Only the tagged Taira policy can
//! continue this prefix into ordinary, fully decoded current decisions.

mod boundary;
pub use boundary::TairaEncodingBoundaryV1;
pub(super) mod checkpoint_root;
mod lanes;
pub mod migration;
mod origin;
mod sccp;
mod source_anchor;
pub use source_anchor::{TairaHeaderCursorV1, TairaSourceAnchorV1};
#[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
mod test_before_archived;
#[cfg(test)]
mod tests;

use super::*;
use crate::{
    block::{CommitCertificate, MAX_PROPOSAL_PREFIX_BYTES, parse_proposal_prefix},
    parameter::system::ConsensusMode,
};
use norito::core as codec;
use sha2::{Digest as _, Sha256};

/// Digest of the original signed resultless proposal, independently authenticated
/// by the Taira predecessor. It includes every original signed transaction.
pub const TAIRA_SIGNED_GENESIS_SHA256: [u8; 32] = [
    0xc9, 0x4d, 0x70, 0x9d, 0x3c, 0x13, 0xdd, 0x07, 0xca, 0xd1, 0x47, 0x8c, 0x86, 0x64, 0xe2, 0xa6,
    0xcb, 0x7d, 0x7b, 0xd9, 0x22, 0xbe, 0x5e, 0x67, 0xff, 0x07, 0x81, 0x08, 0xe8, 0x11, 0x6e, 0xec,
];
const GENESIS_RESULT: [u8; 32] = [
    0xf7, 0xf0, 0xff, 0x4d, 0xbd, 0x2a, 0xeb, 0x3c, 0x8c, 0xea, 0x74, 0xe7, 0xd6, 0x33, 0x17, 0xeb,
    0xe7, 0x5d, 0x34, 0x7e, 0xb4, 0xd5, 0x08, 0x18, 0x0c, 0x5f, 0x99, 0x12, 0x3d, 0x21, 0xde, 0x68,
];
const GENESIS_KEY: &str = "ed0120A2C21C82180812C164B94878DEAAD0AF678891CACC1EC8902F514AB39D6C27A5";

/// Exact historical root, with the independently pinned signer and electorate.
#[derive(Debug, Clone)]
pub struct TairaOriginV1 {
    header: BlockHeader,
    commitment: ExecutionResultCommitment,
    pub(super) native: SumeragiFinalityVerifier,
    proposal: Vec<u8>,
    authority: PublicKey,
    genesis: Decision,
    archive_wire_sha256: [u8; 32],
}

impl TairaOriginV1 {
    /// Return the original public signer for deterministic identity derivation.
    /// Call [`Self::authenticate`] to verify a genesis proof and its electorate.
    ///
    /// # Errors
    /// Returns a malformed-key error if the compiled signer pin cannot be parsed.
    pub fn pinned_authority() -> Result<PublicKey, FinalityReadError> {
        GENESIS_KEY.parse().map_err(|error| malformed(error).into())
    }

    /// Authenticate Taira's signed genesis image and original result. No input
    /// may select a different chain, signing key, proposal, result or roster.
    ///
    /// # Errors
    /// Refuses any mismatch with the predecessor pins or malformed proof.
    pub fn authenticate(proof: &SumeragiFinalityProof) -> Result<Self, FinalityReadError> {
        need(
            proof.height() == 1
                && proof.committee.len() == 4
                && NetworkId::from_genesis_hash(proof.block_header.hash()).as_bytes()
                    == &pq::TAIRA_NETWORK_ID_V1,
            "wrong Taira genesis",
        )?;
        let wire = Image::read(proof)?;
        let proposal = wire.proposal()?;
        need(
            <[u8; 32]>::from(Sha256::digest(&proposal)) == TAIRA_SIGNED_GENESIS_SHA256,
            "wrong original Taira signed proposal",
        )?;
        let authority = Self::pinned_authority()?;
        let signatures = codec::classify_decode_attempt(|| {
            codec::with_decode_limits_scope(norito::canonical_decode_limits(proposal.len()), || {
                let _layout = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
                let mut fields = wire.proposal_prefix;
                let bytes = field(&mut fields)?;
                let (signatures, used) =
                    codec::decode_field_canonical::<crate::block::BlockSignatures>(bytes)?;
                if used != bytes.len() {
                    return Err(codec::Error::LengthMismatch);
                }
                Ok(signatures)
            })
        });
        codec::reset_decode_state();
        let signatures = signatures?;
        let [signature] = signatures.as_slice() else {
            return Err(malformed("invalid Taira authority signature count").into());
        };
        need(signature.index() == 0, "invalid genesis signature index")?;
        signature
            .signature()
            .verify_hash(&authority, proof.block_header.hash())
            .map_err(malformed)?;
        let (genesis, checked, _) = wire.check(proof)?;
        need(
            genesis.result.0 == GENESIS_RESULT,
            "wrong Taira genesis result",
        )?;
        ConsensusSchedule::from_genesis_outcome(&genesis.schedule).map_err(malformed)?;
        let native = SumeragiFinalityVerifier::from_taira_origin(
            proof.block_header,
            genesis.schedule.current.clone(),
            proof.committee.clone(),
        )?;
        Ok(Self {
            native,
            proposal,
            authority,
            header: proof.block_header,
            commitment: checked.certified_result.commitment().clone(),
            genesis,
            archive_wire_sha256: Sha256::digest(&proof.block_wire).into(),
        })
    }

    /// Original ordered validator keys and proofs of possession.
    #[must_use]
    pub fn validators(&self) -> &[FinalityValidator] {
        &self.native.genesis_committee
    }

    /// Public key that signed the pinned proposal.
    #[must_use]
    pub fn authority(&self) -> &PublicKey {
        &self.authority
    }

    /// Original signed resultless genesis frame.
    #[must_use]
    pub fn proposal(&self) -> &[u8] {
        &self.proposal
    }

    /// Begin a contiguous audit at Taira's fixed root. This grants no authority
    /// over a live state snapshot or the separate execution quorum.
    #[must_use]
    pub fn into_history(mut self) -> TairaHistoryV1 {
        self.native.decisions.insert(1, self.genesis);
        TairaHistoryV1 {
            native: self.native,
            current: false,
            archive_wire_sha256: self.archive_wire_sha256,
        }
    }
}

/// Bounded audit of the original BLS history before the governed handoff.
#[derive(Clone, Debug)]
pub struct TairaHistoryV1 {
    pub(super) native: SumeragiFinalityVerifier,
    current: bool,
    // Only the current archived slot can be inspected again for SCCP restart.
    archive_wire_sha256: [u8; 32],
}

impl TairaHistoryV1 {
    /// Authenticate one consecutive BLS decision including its NPoS election,
    /// availability, parent, and quorum. Failure leaves the old tip intact.
    ///
    /// # Errors
    /// Refuses gaps, replays, malformed certificates and early voting changes.
    pub fn advance(&mut self, proof: &SumeragiFinalityProof) -> Result<(), FinalityReadError> {
        self.advance_archive(proof).map(drop)
    }

    /// Verify an archive decision and return the commitments needed for
    /// checkpoint comparison. This is not a transaction inclusion receipt.
    ///
    /// # Errors
    /// Rejects any invalid historical edge without advancing the tip.
    pub fn advance_with_commitment(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<ExecutionResultCommitment, FinalityReadError> {
        Ok(self.advance_archive(proof)?.certified_result.into_parts().1)
    }

    fn advance_archive(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<ArchivedEdge, FinalityReadError> {
        need(
            !self.current,
            "current history cannot switch back to archive mode",
        )?;
        let verified = advance(&mut self.native, proof)?;
        self.archive_wire_sha256 = Sha256::digest(&proof.block_wire).into();
        Ok(verified)
    }

    /// Authenticate the full current-format block following an adopted prefix.
    ///
    /// # Errors
    /// Performs every current body, certificate, continuity and availability check.
    pub fn advance_current(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<VerifiedSumeragiBlock, FinalityReadError> {
        let verified = self.native.verify(proof)?;
        self.current = true;
        self.native.retain_recent_decisions(3);
        Ok(verified)
    }

    /// Last authenticated height, consensus hash, and execution result.
    #[must_use]
    pub fn tip(&self) -> (u64, [u8; 32], [u8; 32]) {
        let (height, decision) = self
            .native
            .decisions
            .last_key_value()
            .expect("initialized by genesis");
        (*height, decision.core_hash.0, decision.result.0)
    }
}

// Moved from this exact verified image, never reconstructed by a second
// decoder or borrowed from an independently supplied block.
pub(super) struct ArchivedEdge {
    header: CoreHeader,
    certificate: CommitCertificate,
    certified_result: CertifiedResultV1,
}

pub(super) fn advance(
    native: &mut SumeragiFinalityVerifier,
    proof: &SumeragiFinalityProof,
) -> Result<ArchivedEdge, FinalityReadError> {
    // A test can name the committee that it signed A with. No release contains this.
    #[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
    if let Some(named) = test_before_archived::advance(native, proof) {
        return named;
    }
    let height = proof.height();
    need(
        matches!(&native.genesis, GenesisOrigin::TairaArchive(_))
            && native.authenticated_height().and_then(|h| h.checked_add(1)) == Some(height),
        "Taira archive must extend the authenticated prefix",
    )?;
    let wire = Image::read(proof)?;
    let (decision, checked, crypto) = wire.check(proof)?;
    let (Some(header), Some(availability), Some(proposal)) =
        (checked.header, checked.availability, checked.payload)
    else {
        return Err(FinalityError("missing Taira successor certificate".into()).into());
    };
    native.check_successor(
        height,
        &proof.block_header,
        &header,
        &checked.certified_result,
        &availability,
        &proposal,
        &crypto,
        None,
    )?;
    native.decisions.insert(height, decision);
    native.retain_recent_decisions(3);
    Ok(ArchivedEdge {
        header,
        certificate: wire.certificate,
        certified_result: checked.certified_result,
    })
}

/// Compare an archived execution to the read-only Kura frame. Replicas
/// can retain different valid commit witnesses for the same decision.
/// Neither the original vote container nor this equality check confers
/// finality. Callers must also authenticate the staged quorum on the
/// contiguous prefix and check the independent durable journal.
///
/// # Errors
/// Rejects malformed frames or a difference in any signed proposal or
/// execution field, original decision preimage, header or availability.
pub fn same_archived_execution(
    proof: &SumeragiFinalityProof,
    original_wire: &[u8],
) -> Result<(), FinalityReadError> {
    if proof.height() == 1 {
        need(
            original_wire == proof.block_wire.as_slice(),
            "original Taira genesis wire differs",
        )?;
        TairaOriginV1::authenticate(proof)?;
        return Ok(());
    }
    let staged = Image::read(proof)?;
    let original = Image::from_wire(original_wire, proof.block_header)?;
    let left = &staged.certificate;
    let right = &original.certificate;
    need(
        staged.executed_prefix == original.executed_prefix
            && left.consensus_header() == right.consensus_header()
            && left.result_preimage() == right.result_preimage()
            && left.availability() == right.availability()
            && !left.commit_qc().is_empty()
            && !right.commit_qc().is_empty(),
        "Taira archive differs from original Kura execution",
    )?;
    // Check integrity of the original witness container. Retired signature
    // encoding is interpreted only in the isolated one-time adoption export.
    codec::classify_decode_attempt(|| {
        codec::with_decode_limits_scope(
            norito::canonical_decode_limits(right.commit_qc().len()),
            || codec::from_bytes_view(right.commit_qc()).map(|_| ()),
        )
    })?;
    Ok(())
}

// Fields 1-2 and 1-3 are exactly the authenticated proposal and execution
// projections after appending the canonical absent options. The certificate
// itself is outside both identities. No transaction body is materialized.
struct Image<'a> {
    proposal_prefix: &'a [u8],
    merged: Option<lanes::Merged<'a>>,
    executed_prefix: &'a [u8],
    certificate: CommitCertificate,
}

impl<'a> Image<'a> {
    fn read(proof: &'a SumeragiFinalityProof) -> Result<Self, FinalityReadError> {
        Self::from_wire(&proof.block_wire, proof.block_header)
    }

    fn from_wire(wire: &'a [u8], header: BlockHeader) -> Result<Self, FinalityReadError> {
        need(
            !wire.is_empty() && wire.len() <= MAX_FINALITY_BLOCK_BYTES,
            "Taira block size outside bounds",
        )?;
        let parsed = codec::classify_decode_attempt(|| {
            codec::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
                let parsed = parse_proposal_prefix(
                    &wire[..wire.len().min(MAX_PROPOSAL_PREFIX_BYTES)],
                    wire.len(),
                )
                .map_err(codec::DecodeAttemptError::into_error)?
                .ok_or(codec::Error::LengthMismatch)?;
                if *parsed.header() != header {
                    return Err(codec::Error::LengthMismatch);
                }
                codec::from_bytes_view(&wire[1..])?;
                let payload = wire
                    .get(1 + codec::Header::SIZE..)
                    .ok_or(codec::Error::LengthMismatch)?;
                let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
                let mut rest = payload;
                field(&mut rest)?;
                field(&mut rest)?;
                let proposal_prefix = &payload[..payload.len() - rest.len()];
                let result = field(&mut rest)?;
                if result.first() != Some(&1) {
                    return Err(codec::Error::LengthMismatch);
                }
                let executed_prefix = &payload[..payload.len() - rest.len()];
                let bytes = field(&mut rest)?;
                let (certificate, used) =
                    codec::decode_field_canonical::<Option<CommitCertificate>>(bytes)?;
                if !rest.is_empty() || used != bytes.len() {
                    return Err(codec::Error::LengthMismatch);
                }
                Ok(Self {
                    proposal_prefix,
                    merged: lanes::original(proposal_prefix, header)?,
                    executed_prefix,
                    certificate: certificate.ok_or(codec::Error::LengthMismatch)?,
                })
            })
        });
        codec::reset_decode_state();
        Ok(parsed?)
    }

    fn proposal(&self) -> Result<Vec<u8>, FinalityReadError> {
        match &self.merged {
            Some(proposal) => checked_wire::encode_proposal(proposal),
            None => checked_wire::encode_proposal(&checked_wire::Projection {
                prefix: self.proposal_prefix,
                keep_result: false,
            }),
        }
    }

    fn check(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> Result<(Decision, CheckedCertificate, ProofCrypto), FinalityReadError> {
        let (crypto, committee) = ProofCrypto::new(&proof.committee)?;
        let checked = proof.check_certificate(
            CertifiedResultScope::TairaGlobal,
            None,
            &self.certificate,
            &crypto,
            &committee,
            |result| {
                let executed = checked_wire::Projection {
                    prefix: self.executed_prefix,
                    keep_result: true,
                };
                let (length, hash) =
                    SignedBlock::hash_executed_projection(&executed).map_err(malformed)?;
                let execution = &result.commitment().execution;
                need(
                    length == execution.executed_block_wire_len
                        && hash == execution.executed_block_wire_hash,
                    "Taira execution bytes differ from certified result",
                )?;
                Ok(())
            },
            || self.proposal(),
        )?;
        let commitment = checked.certified_result.commitment();
        let schedule = &commitment.schedule;
        need(
            schedule.current.network_id.as_bytes() == &pq::TAIRA_NETWORK_ID_V1
                && schedule.current.mode == ConsensusMode::Npos
                && schedule.current.validator_algorithm().map_err(malformed)?
                    == Algorithm::BlsNormal
                && schedule.boundary.as_ref().is_none_or(|boundary| {
                    boundary.next.mode == ConsensusMode::Npos
                        && boundary.next.validator_algorithm().ok() == Some(Algorithm::BlsNormal)
                }),
            "historical Taira requires the original NPoS BLS elections",
        )?;
        let decision = Decision {
            block_hash: proof.block_header.hash(),
            core_hash: checked.core_hash,
            result: checked.result,
            committee_digest: chain_hash(&committee_digest_preimage(&committee)).0,
            schedule: schedule.clone(),
            beacon: commitment.beacon.map(super::DecisionBeacon::Threshold),
            executed_hash: commitment.execution.executed_block_wire_hash,
            executed_len: commitment.execution.executed_block_wire_len,
        };
        Ok((decision, checked, crypto))
    }
}

fn field<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], codec::Error> {
    let (len, prefix) = codec::inspect_len_from_slice(rest)?;
    let bytes = rest.get(prefix..).ok_or(codec::Error::LengthMismatch)?;
    let (value, tail) = bytes
        .split_at_checked(len)
        .ok_or(codec::Error::LengthMismatch)?;
    *rest = tail;
    Ok(value)
}

// Chain readers lane: test-only seam, gated exactly like `sumeragi_finality::test_fixtures`.
#[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
impl TairaHistoryV1 {
    /// Replace the schedule that the last archived decision certified. For tests only.
    ///
    /// The keys of the original committee are not available to tests, so no test can sign the
    /// first current block for it. With `schedule` naming test keys, every other check of that
    /// block and of its successors stays the production check. The identity of the tip, its
    /// result and its beacon do not change.
    #[must_use]
    pub fn with_test_committee_for_tests(mut self, schedule: ScheduleOutcome) -> Self {
        let mut tip = self
            .native
            .decisions
            .last_entry()
            .expect("initialized by genesis");
        tip.get_mut().schedule = schedule;
        self
    }
}
