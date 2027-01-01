//! Strict adoption source for the original Taira testnet. The predecessor
//! prefix is audited as archived commitments, never decoded as current bodies.

mod commission;

use std::{
    num::NonZeroUsize,
    sync::{Arc, OnceLock},
};

use crate::execution_attempt::{ExecutionAttemptError as Attempt, kura_read_attempt_error};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{Hash, HashOf, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_finality::{
        FinalityReadError, FinalityValidator, ScheduledSlot, SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{
            TairaEncodingBoundaryV1, TairaHistoryV1, TairaOriginV1, TairaSourceAnchorV1,
            same_archived_execution,
        },
    },
};
use iroha_fs::PrivateDirectory;

use super::{BlockCount, Config, Error, InitMode, Kura, LaneCatalog, LaneConfig, NativeFrameBytes};
use crate::{
    state::upgrade_checkpoint::UpgradeCheckpointV1,
    sumeragi::finality::pq::archive::PqArchivedDecisionV1,
};

const ENCODING_PINS: &str = "taira-encoding.norito";

/// Independent Taira origin, foundation checkpoint F and archive boundary A.
/// Only a strict journal audit followed by certified snapshot restoration
/// can admit this history. This owner grants no runtime or signing authority.
pub struct TairaArchiveV1 {
    origin: TairaOriginV1,
    commission: Option<commission::Commission>,
    directory: PrivateDirectory,
    pub(super) checkpoint: UpgradeCheckpointV1,
    pub(super) boundary: TairaEncodingBoundaryV1,
    // Populated only by the final Strict audit, never by marker recovery.
    pub(super) audited: OnceLock<AuditedParent>,
    // Cut source: the audited decision before A. Set only by `open_at_cut`.
    #[cfg(feature = "taira-cut")]
    cut_predecessor: Option<CutPredecessor>,
}

/// Certified predecessor metadata at A and fingerprints of the two physical
/// frames borrowed by parent service. The staged QC need not be the local QC.
#[derive(Debug)]
pub(super) struct AuditedParent {
    anchor: Arc<TairaSourceAnchorV1>,
    wire_hashes: [Hash; 2],
    record: AuditRecord,
}

// --- chain readers: begin audit record -----------------------------------------------------
/// Digests of the staged proofs that one strict audit verified, in height order. Memory only.
///
/// A later read of an archived height accepts a staged proof only if its digest is here. The
/// record costs 32 bytes a height. It is never written to disk, so every process start runs the
/// audit again before any of it exists.
#[derive(Debug, Default)]
pub(super) struct AuditRecord(Vec<Hash>);

impl AuditRecord {
    /// Verify the next archived decision with [`TairaHistoryV1::advance`], then retain it.
    pub(super) fn advance(
        &mut self,
        walk: &mut TairaHistoryV1,
        proof: &SumeragiFinalityProof,
    ) -> super::Result<()> {
        walk.advance(proof)
            .map_err(|error| proof_failure(proof.height(), error))?;
        self.retain(proof)
    }

    /// Retain the digest of a proof that the caller has just verified at the next height.
    ///
    /// A header that commits to a data-availability bundle ends the audit. The current release
    /// cannot read an archived body, so it could not rebuild the indexes of that bundle. A
    /// complete record therefore shows that no height from 1 to A has one.
    pub(super) fn retain(&mut self, proof: &SumeragiFinalityProof) -> super::Result<()> {
        let height = proof.height();
        if u64::try_from(self.0.len()).ok() != height.checked_sub(1) {
            return Err(Error::CanonicalBlockWireMismatch { height });
        }
        let header = &proof.block_header;
        if header.da_commitments_hash().is_some() || header.da_pin_intents_hash().is_some() {
            return Err(Error::IO(
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    format!(
                        "archived Taira height {height} commits to a data-availability bundle, \
                         which this release cannot index"
                    ),
                ),
                format!("taira-history/{height}.norito").into(),
            ));
        }
        self.0.push(proof_digest(proof)?);
        Ok(())
    }

    /// Complete the record at A and attach it to the audited parent.
    pub(super) fn finish(
        mut self,
        mut parent: AuditedParent,
        proof: &SumeragiFinalityProof,
    ) -> super::Result<AuditedParent> {
        self.retain(proof)?;
        parent.record = self;
        Ok(parent)
    }

    fn holds(&self, proof: &SumeragiFinalityProof) -> bool {
        usize::try_from(proof.height())
            .ok()
            .and_then(|height| height.checked_sub(1))
            .and_then(|index| self.0.get(index))
            .is_some_and(|audited| proof_digest(proof).is_ok_and(|current| current == *audited))
    }
}

// The staged reader accepts only canonical files, so this is the digest of the file itself.
fn proof_digest(proof: &SumeragiFinalityProof) -> super::Result<Hash> {
    norito::encode_canonical(proof)
        .map(Hash::new)
        .map_err(|_| Error::CanonicalBlockWireMismatch {
            height: proof.height(),
        })
}

impl Kura {
    /// Last archived height A, once the strict audit of this process start has admitted 1 to A.
    ///
    /// The audit ends at the first archived header that commits to a data-availability bundle,
    /// so no height from 1 to the returned height has one.
    pub(crate) fn taira_heights_without_da(&self) -> Option<u64> {
        let history = self.taira_history.as_ref()?;
        history.audited.get()?;
        Some(history.boundary.last_archived)
    }

    /// One original archived frame and the staged proof that the strict audit verified for it.
    ///
    /// The frame is compared to that proof here. Its own certificate is not checked here.
    /// Nothing is returned before the audit and the foundation checkpoint are installed.
    pub(crate) fn taira_audited_slot(
        &self,
        height: u64,
        budget: &AllocationBudget,
    ) -> Result<(NativeFrameBytes, SumeragiFinalityProof), Attempt<String>> {
        self.taira_archived_parent()
            .ok_or("Taira archive is not audited")?;
        let history = self.taira_history.as_ref();
        let (history, audited) = history
            .and_then(|history| Some((history, history.audited.get()?)))
            .ok_or("Taira archive is not audited")?;
        if height > history.boundary.last_archived {
            return Err("height is after the Taira archive".into());
        }
        let index = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or("archived height is zero or not addressable")?;
        let hash = self
            .get_durable_block_hash(index)
            .ok_or("missing Taira journal slot")?;
        let failure = |error| kura_read_attempt_error(error, |error| error.to_string());
        let frame = self
            .native_frame_read(height, hash)
            .map_err(failure)?
            .ok_or("no durable Taira frame")?;
        let length = frame.wire_len();
        let bytes = frame
            .read(length, budget)
            .map_err(failure)?
            .ok_or("original Taira frame disappeared")?;
        let proof = history
            .match_slot(height, hash, bytes.as_slice())
            .map_err(failure)?;
        if !audited.record.holds(&proof) {
            return Err("staged Taira proof changed after its audit".into());
        }
        Ok((bytes, proof))
    }
}

impl TairaArchiveV1 {
    /// Authenticate heights 1 to A from this archive alone, for an offline committee journal.
    ///
    /// This is the complete contiguous walk from the pinned signed genesis. It also requires
    /// the foundation block, the pinned decision at A and the migration certificate of the
    /// electorate that finalized A. It needs no block store and no State, and it reads only the
    /// private archive. It does not compare the archive to a journal: a node does that in its
    /// strict startup audit. `budget` funds one staged proof at a time and is refunded.
    ///
    /// # Errors
    /// An uncommissioned, incomplete, changed or foreign archive, a decision at A that differs
    /// from the encoding pins, an invalid migration certificate, or a budget that cannot hold
    /// one staged proof.
    pub fn journal_prefix(
        &self,
        budget: &AllocationBudget,
    ) -> Result<crate::sumeragi::certified_chain::TairaJournalPrefixV1, String> {
        let commission = self
            .commission
            .as_ref()
            .ok_or("Taira committee evidence requires a commissioned migration")?;
        let pins = &self.boundary;
        let mut walk = self.origin.clone().into_history();
        let mut selection = None;
        for height in 2..=pins.last_archived {
            // Held until this height is verified and its proof retires.
            let _charge = budget
                .try_reserve_bytes(PqArchivedDecisionV1::MAX_NATIVE_BYTES)
                .map_err(|error| format!("Taira archive read at {height}: {error}"))?;
            let failure = |error: String| format!("Taira archive at height {height}: {error}");
            let proof = PqArchivedDecisionV1::read_staged_taira(&self.directory, height)
                .map_err(|error| failure(error.to_string()))?;
            let anchor = walk
                .advance_with_source_anchor(&proof)
                .map_err(|error| failure(error.to_string()))?;
            if height == pins.foundation_height && anchor.block_hash() != pins.foundation_block {
                return Err(failure("foundation block differs from its pin".into()));
            }
            let last = height == pins.last_archived;
            if anchor.commitment().schedule.boundary.is_some() {
                selection = Some((anchor.clone(), proof));
            }
            if last {
                // This also compares the anchor to every encoding pin at A.
                commission.verify_source(pins, &anchor)?;
                return crate::sumeragi::certified_chain::TairaJournalPrefixV1::new(
                    &self.origin,
                    pins,
                    anchor,
                    selection,
                    commission.published_roots(),
                    commission.signed_successor(),
                );
            }
        }
        Err("Taira archive has no commissioned last height".into())
    }
}
// --- chain readers: end audit record -------------------------------------------------------

/// Preserve recoverable local refusals from the original finality verifier.
pub(super) fn proof_failure(height: u64, error: FinalityReadError) -> Error {
    use crate::sumeragi::finality::ProofError;

    match ProofError::from(error) {
        ProofError::Deferred(local) => Error::CheckpointPrefixDeferred(Box::new(local)),
        _ => Error::CanonicalBlockWireMismatch { height },
    }
}

impl core::fmt::Debug for TairaArchiveV1 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TairaArchiveV1")
            .field("checkpoint", &self.checkpoint)
            .field("last_archived", &self.boundary.last_archived)
            .finish_non_exhaustive()
    }
}

impl TairaArchiveV1 {
    /// Read the operator's explicit encoding pins from private commissioning
    /// storage, separately from the untrusted predecessor proof directory.
    /// These pins alone authorize neither an upgrade nor any ledger state.
    ///
    /// # Errors
    /// Refuses missing, oversized, noncanonical or structurally invalid pins.
    pub fn read_boundary(root: &PrivateDirectory) -> Result<TairaEncodingBoundaryV1, String> {
        let bytes = root
            .read(ENCODING_PINS, 1024)
            .map_err(|e| format!("missing or unreadable Taira encoding pins: {e}"))?;
        let pins: TairaEncodingBoundaryV1 = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|e| format!("invalid Taira encoding pins: {e}"))?;
        pins.validate(pins.network, pins.foundation_height, pins.foundation_block)
            .map_err(|e| e.to_string())?;
        Ok(pins)
    }

    /// Authenticate the original proposal, signature, result and electorate.
    /// The supplied directory is the private `pq-finality` root.
    ///
    /// # Errors
    /// Rejects foreign networks, authority substitutions, absent original
    /// proofs, incomplete exports or substituted foundation checkpoints.
    pub fn open(
        network: NetworkId,
        chain: &str,
        authority: &PublicKey,
        checkpoint: UpgradeCheckpointV1,
        root: &PrivateDirectory,
    ) -> Result<Self, String> {
        if network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || chain != TAIRA_CHAIN_ID_V1
            || checkpoint.height < 2
        {
            return Err(
                "Taira recovery requires the original network and foundation checkpoint".into(),
            );
        }
        let boundary = Self::read_boundary(root)?;
        boundary
            .validate(network, checkpoint.height, checkpoint.block_hash)
            .map_err(|e| e.to_string())?;
        let commission = commission::Commission::read(root, &boundary)?;
        let directory = root
            .open_child("taira-history")
            .map_err(|e| e.to_string())?;
        if directory
            .read_optional("INCOMPLETE", 1)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Err("Taira history export is incomplete".into());
        }
        let first =
            PqArchivedDecisionV1::read_staged_taira(&directory, 1).map_err(|e| e.to_string())?;
        let origin = TairaOriginV1::authenticate(&first).map_err(|e| e.to_string())?;
        if origin.authority() != authority
            || first.block_header.hash() != network.into_genesis_hash()
        {
            return Err("Taira genesis differs from the configured trust anchor".into());
        }
        Ok(Self {
            origin,
            commission,
            directory,
            checkpoint,
            boundary,
            audited: OnceLock::new(),
            #[cfg(feature = "taira-cut")]
            cut_predecessor: None,
        })
    }

    /// Signed origin for independent startup policy validation.
    #[must_use]
    pub fn origin(&self) -> &TairaOriginV1 {
        &self.origin
    }

    pub(super) fn start_walk(
        &self,
        hashes: &[HashOf<BlockHeader>],
    ) -> Result<TairaHistoryV1, String> {
        #[cfg(feature = "taira-cut")]
        if self.cut_predecessor.is_some() {
            return self.start_walk_at_cut(hashes);
        }
        self.boundary
            .check_prefix(hashes)
            .map_err(|e| e.to_string())?;
        let cut = usize::try_from(self.boundary.last_archived).map_err(|e| e.to_string())?;
        if cut
            .checked_add(2)
            .is_none_or(|minimum| minimum > hashes.len())
        {
            return Err("Taira requires a current snapshot and its certified successor".into());
        }
        Ok(self.origin.clone().into_history())
    }

    pub(super) fn match_slot(
        &self,
        height: u64,
        hash: HashOf<BlockHeader>,
        wire: &[u8],
    ) -> super::Result<SumeragiFinalityProof> {
        if height > self.boundary.last_archived {
            return Err(Error::CanonicalBlockWireMismatch { height });
        }
        let proof =
            PqArchivedDecisionV1::read_staged_taira(&self.directory, height).map_err(|error| {
                match error {
                    Attempt::Deferred(original) => {
                        Error::CheckpointPrefixDeferred(Box::new(original))
                    }
                    Attempt::Rejected(_) => Error::CanonicalBlockWireMismatch { height },
                }
            })?;
        if proof.block_header.hash() != hash {
            return Err(Error::CanonicalBlockWireMismatch { height });
        }
        same_archived_execution(&proof, wire).map_err(|error| proof_failure(height, error))?;
        Ok(proof)
    }

    /// Retain the last authenticated archived decision, without interpreting
    /// its predecessor-format transaction body as an executable block.
    ///
    /// The walk compared the instance of every header, so a foreign one cannot reach this
    /// point. The comparison here states what each reader of the parent relies on.
    pub(super) fn capture_parent(
        &self,
        walk: &mut TairaHistoryV1,
        proof: &SumeragiFinalityProof,
        wire_hashes: [Hash; 2],
    ) -> super::Result<AuditedParent> {
        let height = self.boundary.last_archived;
        let anchor = walk
            .advance_with_source_anchor(proof)
            .map_err(|error| proof_failure(height, error))?;
        if anchor.height() != height
            || anchor.network_id() != self.boundary.network
            || anchor.genesis_hash() != self.origin.header().hash()
            || anchor.core_header().instance != self.origin.instance()
            || anchor.block_hash() != self.boundary.archived_block
            || anchor.result() != self.boundary.archived_result
        {
            return Err(Error::CanonicalBlockWireMismatch { height });
        }
        Ok(AuditedParent {
            anchor: Arc::new(anchor),
            wire_hashes,
            record: AuditRecord::default(),
        })
    }

    /// Bind A+1 to A's certified successor committee, both encoding pins and
    /// the actual current-format frame. Return the scan buffer for reuse.
    pub(super) fn check_first_current(
        &self,
        walk: &mut TairaHistoryV1,
        parent: &AuditedParent,
        block_header: BlockHeader,
        buffer: &mut Vec<u8>,
    ) -> super::Result<()> {
        let height = block_header.height().get();
        let ScheduledSlot::Ready(next) = &parent.anchor.commitment().schedule.next else {
            return Err(Error::CanonicalBlockWireMismatch { height });
        };
        // Chain readers: a test can name the keys that it signed A+1 with. No release has this.
        #[cfg(any(test, feature = "iroha-core-tests"))]
        let electorate =
            crate::sumeragi::certified_chain::taira_test_committee(walk, &self.boundary);
        #[cfg(any(test, feature = "iroha-core-tests"))]
        let next = match electorate.as_deref().map(|schedule| &schedule.next) {
            Some(ScheduledSlot::Ready(next)) => next,
            _ => next,
        };
        let committee = next
            .epoch
            .committee
            .iter()
            .map(|member| FinalityValidator {
                public_key: member.validator.public_key().clone(),
                proof_of_possession: member.proof_of_possession.clone(),
            })
            .collect();
        let proof = SumeragiFinalityProof {
            block_header,
            block_wire: std::mem::take(buffer),
            committee,
        };
        let verified = self.boundary.advance_first_current(walk, &proof);
        *buffer = proof.block_wire;
        verified
            .map(drop)
            .map_err(|error| proof_failure(height, error))
    }
}

// --- cut source: begin ---------------------------------------------------------------------
// Compiled only with the feature `taira-cut`, which no node package enables. It opens a store
// that ends at A, for the separate program that makes A+1 and A+2 (working choice 17).
// TODO: delete this block with the feature after the adoption.

/// Pins for the foundation F and the last archived block A of the original Taira network.
///
/// The encoding boundary names A+1, so it does not exist before the run that makes A+1. These
/// pins alone authorize nothing: the archive walk and the strict audit must reproduce them.
#[cfg(feature = "taira-cut")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TairaCutPinsV1 {
    /// The original network.
    pub network: NetworkId,
    /// Foundation height F.
    pub foundation_height: u64,
    /// Ledger hash of F.
    pub foundation_block: HashOf<BlockHeader>,
    /// Last archived height A.
    pub last_archived: u64,
    /// Ledger hash of A.
    pub archived_block: HashOf<BlockHeader>,
    /// Certified result of A.
    pub archived_result: [u8; 32],
}

/// The audited decision before A, with the walk that stands on it.
///
/// The walk can verify one more proof file of A. It keeps three decisions, no history.
#[cfg(feature = "taira-cut")]
struct CutPredecessor {
    decision: Arc<TairaSourceAnchorV1>,
    walk: TairaHistoryV1,
}

#[cfg(feature = "taira-cut")]
impl TairaCutPinsV1 {
    fn check(&self, chain: &str) -> Result<(), String> {
        if self.network.as_bytes() != &TAIRA_NETWORK_ID_V1 || chain != TAIRA_CHAIN_ID_V1 {
            return Err("the Taira cut requires the original network".into());
        }
        if self.foundation_height <= 1
            || self.last_archived <= self.foundation_height
            || self.last_archived.checked_add(2).is_none()
            || self.foundation_block == self.archived_block
            || self.archived_result == [0; 32]
        {
            return Err("invalid Taira cut pins".into());
        }
        Ok(())
    }

    // A boundary whose A+1 is A itself. `TairaEncodingBoundaryV1::validate` refuses that value,
    // so every reader that needs a commissioned boundary keeps refusing this archive.
    fn unfinished_boundary(&self) -> TairaEncodingBoundaryV1 {
        TairaEncodingBoundaryV1 {
            network: self.network,
            foundation_height: self.foundation_height,
            foundation_block: self.foundation_block,
            last_archived: self.last_archived,
            archived_block: self.archived_block,
            archived_result: self.archived_result,
            current_block: self.archived_block,
            current_result: self.archived_result,
        }
    }
}

#[cfg(feature = "taira-cut")]
impl TairaArchiveV1 {
    /// Open the archive of a store that ends at A, before A+1 exists.
    ///
    /// `root` is the private `pq-finality` root with the staged proofs of 1 to A. This walks all
    /// of them from the pinned signed genesis and retains the decision before A, whose committee
    /// finalized A. The archive has no commission, so no node start accepts it. `budget` funds
    /// one staged proof at a time and is refunded.
    ///
    /// # Errors
    /// Another network, chain or genesis key, malformed pins, a boundary file in `root`, an
    /// incomplete or changed export, a decision at F or A that differs from its pin, or a budget
    /// that cannot hold one staged proof.
    pub fn open_at_cut(
        chain: &str,
        authority: &PublicKey,
        pins: &TairaCutPinsV1,
        root: &PrivateDirectory,
        budget: &AllocationBudget,
    ) -> Result<Self, String> {
        pins.check(chain)?;
        if root
            .read_optional(ENCODING_PINS, 1024)
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("the Taira cut accepts only pins for F and A, \
                        but this archive already names a first current block"
                .into());
        }
        let directory = root
            .open_child("taira-history")
            .map_err(|error| error.to_string())?;
        if directory
            .read_optional("INCOMPLETE", 1)
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("Taira history export is incomplete".into());
        }
        let first = PqArchivedDecisionV1::read_staged_taira(&directory, 1)
            .map_err(|error| error.to_string())?;
        let origin = TairaOriginV1::authenticate(&first).map_err(|error| error.to_string())?;
        if origin.authority() != authority
            || first.block_header.hash() != pins.network.into_genesis_hash()
        {
            return Err("Taira genesis differs from the configured trust anchor".into());
        }
        let mut walk = origin.clone().into_history();
        let mut predecessor = None;
        for height in 2..=pins.last_archived {
            let failure = |error: String| format!("Taira archive at height {height}: {error}");
            // Held until this height is verified and its proof retires.
            let _charge = budget
                .try_reserve_bytes(PqArchivedDecisionV1::MAX_NATIVE_BYTES)
                .map_err(|error| failure(error.to_string()))?;
            let proof = PqArchivedDecisionV1::read_staged_taira(&directory, height)
                .map_err(|error| failure(error.to_string()))?;
            let anchor = walk
                .advance_with_source_anchor(&proof)
                .map_err(|error| failure(error.to_string()))?;
            if height == pins.foundation_height && anchor.block_hash() != pins.foundation_block {
                return Err(failure("foundation block differs from its pin".into()));
            }
            if height == pins.last_archived {
                if anchor.block_hash() != pins.archived_block
                    || anchor.result() != pins.archived_result
                {
                    return Err(failure("last archived block differs from its pin".into()));
                }
            } else if height.checked_add(1) == Some(pins.last_archived) {
                // A test can name the keys that it signed A with. No release contains this.
                #[cfg(any(test, feature = "iroha-core-tests"))]
                let anchor = anchor.with_test_schedule_for_tests(&pins.archived_result);
                predecessor = Some(CutPredecessor {
                    decision: Arc::new(anchor),
                    walk: walk.clone(),
                });
            }
        }
        // The pins keep A above F, and F above genesis, so a decision before A always exists.
        let predecessor = predecessor.ok_or("Taira archive has no decision before A")?;
        Ok(Self {
            origin,
            commission: None,
            directory,
            checkpoint: UpgradeCheckpointV1 {
                height: pins.foundation_height,
                block_hash: pins.foundation_block,
            },
            boundary: pins.unfinished_boundary(),
            audited: OnceLock::new(),
            cut_predecessor: Some(predecessor),
        })
    }

    // The strict audit of a store at the cut: all of 1 to A, and nothing after A.
    fn start_walk_at_cut(&self, hashes: &[HashOf<BlockHeader>]) -> Result<TairaHistoryV1, String> {
        let pins = &self.boundary;
        if usize::try_from(pins.last_archived).ok() != Some(hashes.len()) {
            return Err(format!(
                "the Taira cut requires a store that ends exactly at height {}, but it ends at {}",
                pins.last_archived,
                hashes.len()
            ));
        }
        let stored = |height: u64| {
            usize::try_from(height)
                .ok()
                .and_then(|height| height.checked_sub(1))
                .and_then(|index| hashes.get(index))
        };
        if stored(1) != Some(&self.origin.header().hash())
            || stored(pins.foundation_height) != Some(&pins.foundation_block)
            || stored(pins.last_archived) != Some(&pins.archived_block)
        {
            return Err("the Taira store differs from the pins of the cut".into());
        }
        Ok(self.origin.clone().into_history())
    }
}

#[cfg(feature = "taira-cut")]
impl Kura {
    /// Open a private copy of a seat's block store that ends exactly at A.
    ///
    /// The strict audit compares every durable frame with its staged proof. The returned Kura
    /// owns `store` and removes it. It is never the seat's own store: blocks made on it reach
    /// that store only through the separate append step.
    ///
    /// # Errors
    /// An archive that [`TairaArchiveV1::open_at_cut`] did not open, a store that does not end
    /// at A, or any refusal of the ordinary strict opening.
    pub fn adopt_temporary_at_cut(
        config: &Config,
        lane_config: &LaneConfig,
        catalog: &LaneCatalog,
        store: tempfile::TempDir,
        archive: TairaArchiveV1,
    ) -> super::Result<Arc<Self>> {
        if archive.cut_predecessor.is_none() {
            return Err(Error::IO(
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "this Taira archive was not opened with the pins of the cut",
                ),
                store.path().to_path_buf(),
            ));
        }
        Self::adopt_temporary_with_history(
            config,
            lane_config,
            catalog,
            store,
            Some(super::PredecessorHistory::Taira(Box::new(archive))),
        )
    }

    /// The audited decision of A, only on an audited private copy that was opened at the cut.
    ///
    /// Every other store returns `None`, also after its adoption.
    #[must_use]
    pub fn taira_cut_tip(&self) -> Option<&TairaSourceAnchorV1> {
        self.taira_cut_decisions()
            .map(|[_, archived]| archived.as_ref())
    }

    /// The audited decision before A, under the same conditions as [`Self::taira_cut_tip`].
    ///
    /// Its schedule names the committee that finalized A.
    #[must_use]
    pub fn taira_cut_predecessor(&self) -> Option<&TairaSourceAnchorV1> {
        self.taira_cut_decisions()
            .map(|[predecessor, _]| predecessor.as_ref())
    }

    /// The original owners of the audited decisions before A and of A, in this order.
    ///
    /// A retained copy of these handles proves by identity that a later reader still uses the
    /// same audited archive.
    pub(crate) fn taira_cut_decisions(&self) -> Option<[&Arc<TairaSourceAnchorV1>; 2]> {
        let archived = self.taira_archived_parent()?;
        let predecessor = self.taira_history.as_ref()?.cut_predecessor.as_ref()?;
        self.is_temporary_staging()
            .then_some([&predecessor.decision, archived])
    }

    /// The audited decision of A with the certificate of another proof file of A.
    ///
    /// Any quorum of the committee of A makes a valid certificate, so two seats can hold
    /// different proof files of one block. The archive verifier checks `proof` as the block
    /// after A-1, exactly as the walk checked the file of this seat. Nothing is replaced: this
    /// store keeps its own audited decision.
    ///
    /// # Errors
    /// A store that was not opened at the cut, a proof of another height, block or result, a
    /// certificate that the committee of A did not sign, or a local resource refusal.
    pub(crate) fn taira_cut_tip_from(
        &self,
        proof: &SumeragiFinalityProof,
    ) -> super::Result<Arc<TairaSourceAnchorV1>> {
        let height = proof.height();
        let mismatch = || Error::CanonicalBlockWireMismatch { height };
        let [_, archived] = self.taira_cut_decisions().ok_or_else(mismatch)?;
        let mut walk = self
            .taira_history
            .as_ref()
            .and_then(|archive| archive.cut_predecessor.as_ref())
            .map(|predecessor| predecessor.walk.clone())
            .ok_or_else(mismatch)?;
        let decision = walk
            .advance_with_source_anchor(proof)
            .map_err(|error| proof_failure(height, error))?;
        if decision.height() != archived.height()
            || decision.block_hash() != archived.block_hash()
            || decision.core_hash() != archived.core_hash()
            || decision.result() != archived.result()
        {
            return Err(mismatch());
        }
        Ok(Arc::new(decision))
    }
}
// --- cut source: end -----------------------------------------------------------------------

// Every operand comes from a different owner: the signed receipt, the commissioned
// encoding pins, the durable journal and the certified migration evidence.
fn same_runtime_source(
    cut: &crate::runtime::lifecycle_activation::taira_migration::SourceCut,
    boundary: &TairaEncodingBoundaryV1,
    durable: Option<HashOf<BlockHeader>>,
    snapshot: [u8; 32],
) -> Result<(), String> {
    if cut.height != boundary.last_archived
        || &cut.block != boundary.archived_block.as_ref()
        || durable != Some(boundary.archived_block)
        || cut.snapshot_sha256 != snapshot
    {
        return Err("Taira runtime migration names another predecessor cut".into());
    }
    Ok(())
}

impl Kura {
    /// Open only the original Taira journal in strict mode. Every archived
    /// execution must match its durable frame and the contiguous verified
    /// native chain before storage recovery can adopt the supplied boundary.
    ///
    /// # Errors
    /// Rejects Fast mode, missing frames, changed indexes, noncanonical proofs,
    /// broken native history, and any ordinary configured-store refusal.
    pub fn new_with_taira_history(
        config: &Config,
        lane_config: &LaneConfig,
        catalog: &LaneCatalog,
        archive: TairaArchiveV1,
    ) -> super::Result<(Arc<Self>, BlockCount)> {
        if config.init_mode != InitMode::Strict {
            return Err(Error::CanonicalBlockWireMismatch { height: 1 });
        }
        Self::new_with_configured_lane_catalog_inner(
            config,
            lane_config,
            catalog,
            Some(super::PredecessorHistory::Taira(Box::new(archive))),
        )
    }

    /// Original authenticated Taira authority, only with its exact configured
    /// foundation checkpoint F installed on this same Kura owner.
    #[must_use]
    pub fn taira_origin(&self) -> Option<&TairaOriginV1> {
        let selected = self.taira_history.as_ref()?;
        (self.upgrade_checkpoint()? == &selected.checkpoint).then_some(&selected.origin)
    }

    /// The commissioned encoding pins of this journal, available only with
    /// the immutable foundation checkpoint installed on this owner.
    #[must_use]
    pub fn taira_encoding_boundary(&self) -> Option<&TairaEncodingBoundaryV1> {
        self.taira_origin()?;
        self.taira_history.as_ref().map(|history| &history.boundary)
    }

    /// A configured archive without its commissioned checkpoint must fail closed.
    pub(crate) fn has_taira_archive(&self) -> bool {
        self.taira_history.is_some()
    }

    /// Whether a height belongs to the configured archive. Only the predecessor release can decode
    /// its body, so an ordinary body read has to answer "unavailable" there.
    pub(crate) fn is_taira_predecessor(&self, height: u64) -> bool {
        self.taira_history
            .as_ref()
            .is_some_and(|history| height <= history.boundary.last_archived)
    }

    /// The verified predecessor of the first current block, only after the
    /// original foundation checkpoint has been installed on this same owner.
    pub(crate) fn taira_archived_parent(&self) -> Option<&Arc<TairaSourceAnchorV1>> {
        self.taira_origin()?;
        Some(&self.taira_history.as_ref()?.audited.get()?.anchor)
    }

    /// Physical wire fingerprints at genesis and A, in that order. Recheck
    /// original storage against these before lending archived context.
    pub(crate) fn taira_archived_wire_hashes(&self) -> Option<[Hash; 2]> {
        self.taira_origin()?;
        Some(self.taira_history.as_ref()?.audited.get()?.wire_hashes)
    }

    /// Source payload and certified second current header on this Kura.
    /// Unavailable until the signed source and both publications verify.
    pub(crate) fn published_taira_source_snapshot(
        &self,
    ) -> Option<([u8; 32], HashOf<BlockHeader>)> {
        self.taira_encoding_boundary()?;
        self.taira_history
            .as_ref()?
            .commission
            .as_ref()?
            .published_source_snapshot()
    }

    // --- commission: begin -----------------------------------------------------------------
    /// The signed value for the multisig reservation table of a restored World.
    /// Unavailable until the signed migration statement verifies.
    pub(crate) fn taira_signed_reservations(
        &self,
    ) -> Option<crate::smartcontracts::isi::multisig::TairaReservationCommitment> {
        self.taira_encoding_boundary()?;
        self.taira_history
            .as_ref()?
            .commission
            .as_ref()?
            .signed_reservations()
    }
    // --- commission: end -------------------------------------------------------------------

    /// The initial current-format snapshot must be the actual payload
    /// covered by the local migration statement. The archive walk below
    /// independently verifies the statement against all four seats.
    pub(crate) fn verify_taira_migration_snapshot(
        &self,
        height: u64,
        tip: Option<HashOf<BlockHeader>>,
        payload_sha256: [u8; 32],
    ) -> Result<(), String> {
        let Some(source) = self.taira_history.as_ref() else {
            return Ok(());
        };
        source
            .commission
            .as_ref()
            .ok_or("uncommissioned Taira migration")?
            .verify_snapshot(&source.boundary, height, tip, payload_sha256)
    }

    /// Verify every migration signature against the electorate that finalized
    /// the last archived block. No signer is selected by a snapshot.
    pub(crate) fn verify_taira_migration_source(
        &self,
        anchor: &iroha_data_model::sumeragi_finality::taira_history::TairaSourceAnchorV1,
    ) -> Result<(), String> {
        let source = self
            .taira_history
            .as_ref()
            .ok_or("Taira history unavailable")?;
        source
            .commission
            .as_ref()
            .ok_or("uncommissioned Taira migration")?
            .verify_source(&source.boundary, anchor)
    }

    /// Check publication at both sides of the format transition. This is
    /// additional to ordinary block verification and cold State recovery.
    pub(crate) fn verify_taira_migration_publication(
        &self,
        current: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
    ) -> Result<(), String> {
        let source = self
            .taira_history
            .as_ref()
            .ok_or("Taira history unavailable")?;
        source
            .commission
            .as_ref()
            .ok_or("uncommissioned Taira migration")?
            .verify_publication(&source.boundary, current)
    }

    /// Match the cut signed in the runtime migration receipt with this owner's
    /// encoding pins, durable predecessor block and certified source snapshot.
    /// Unavailable until the certified walk has verified both publications.
    pub(crate) fn verify_taira_runtime_source(
        &self,
        cut: &crate::runtime::lifecycle_activation::taira_migration::SourceCut,
    ) -> Result<(), String> {
        let boundary = self
            .taira_encoding_boundary()
            .ok_or("missing Taira encoding pins")?;
        let (snapshot, _) = self
            .published_taira_source_snapshot()
            .ok_or("Taira source snapshot is not certified")?;
        let slot = usize::try_from(boundary.last_archived)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or("invalid Taira archive height")?;
        same_runtime_source(cut, boundary, self.get_durable_block_hash(slot), snapshot)
    }

    // A staged proof has no authority until the contiguous history verifies it.
    pub(crate) fn staged_taira_proof(
        &self,
        height: u64,
        budget: &AllocationBudget,
    ) -> Result<SumeragiFinalityProof, Attempt<String>> {
        self.with_taira_slot(height, budget, |_, proof| Ok(proof))
    }

    /// Borrow a physical archived frame on an isolated Taira replay copy.
    /// The frame must match its durable slot and staged execution. The caller
    /// must separately complete native replay before publishing readback.
    /// This observation grants no execution or finality authority.
    ///
    /// # Errors
    /// Refuses non-temporary stores, unavailable or mismatched archive slots,
    /// allocation or I/O failures, and propagates a visitor refusal unchanged.
    pub fn visit_taira_original(
        &self,
        height: u64,
        visit: impl FnOnce(&[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        if !self.is_temporary_staging() {
            return Err("Taira readback requires the temporary replay store".into());
        }
        let limit =
            usize::try_from(super::STRICT_INIT_MAX_BLOCK_BYTES).map_err(|e| e.to_string())?;
        self.with_taira_slot(height, &AllocationBudget::new(limit), |bytes, _| {
            visit(bytes)
        })
        .map_err(|error| error.to_string())
    }

    fn with_taira_slot<T>(
        &self,
        height: u64,
        budget: &AllocationBudget,
        visit: impl FnOnce(&[u8], SumeragiFinalityProof) -> Result<T, String>,
    ) -> Result<T, Attempt<String>> {
        let selected = self
            .taira_history
            .as_ref()
            .ok_or("Taira history unavailable")?;
        if self.taira_origin().is_none() || height > selected.boundary.last_archived {
            return Err("staged Taira proof outside archived prefix".into());
        }
        let index = NonZeroUsize::new(usize::try_from(height).map_err(|e| e.to_string())?)
            .ok_or("height zero")?;
        let hash = self
            .get_durable_block_hash(index)
            .ok_or("missing Taira journal slot")?;
        let failure = |error| kura_read_attempt_error(error, |e| e.to_string());
        let source = self
            .native_frame_read(height, hash)
            .map_err(failure)?
            .ok_or("no durable Taira frame")?;
        let length = source.wire_len();
        let bytes = source
            .read(length, budget)
            .map_err(failure)?
            .ok_or("original Taira frame disappeared")?;
        let proof = selected
            .match_slot(height, hash, bytes.as_slice())
            .map_err(failure)?;
        visit(bytes.as_slice(), proof).map_err(Attempt::Rejected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_fs::{OwnerDirectory, PublishMode};

    struct Fixture {
        proofs: [SumeragiFinalityProof; 3],
        origin: TairaOriginV1,
        checkpoint: UpgradeCheckpointV1,
        pins: TairaEncodingBoundaryV1,
    }

    #[test]
    fn a_runtime_receipt_must_name_the_archived_block_height_and_snapshot() {
        use crate::runtime::lifecycle_activation::taira_migration::SourceCut;
        let block = |n: u8| HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new([n]));
        let boundary = TairaEncodingBoundaryV1 {
            network: NetworkId::from_genesis_hash(block(1)),
            foundation_height: 2,
            foundation_block: block(2),
            last_archived: 30,
            archived_block: block(3),
            archived_result: [4; 32],
            current_block: block(5),
            current_result: [6; 32],
        };
        let cut = SourceCut {
            height: 30,
            block: *block(3).as_ref(),
            snapshot_sha256: [7; 32],
        };
        let durable = Some(block(3));
        same_runtime_source(&cut, &boundary, durable, [7; 32]).unwrap();
        assert!(same_runtime_source(&cut, &boundary, durable, [8; 32]).is_err());
        assert!(same_runtime_source(&cut, &boundary, Some(block(5)), [7; 32]).is_err());
        assert!(same_runtime_source(&cut, &boundary, None, [7; 32]).is_err());
        for other in [
            SourceCut { height: 31, ..cut },
            SourceCut { height: 29, ..cut },
            SourceCut {
                block: *block(5).as_ref(),
                ..cut
            },
            SourceCut {
                snapshot_sha256: [8; 32],
                ..cut
            },
        ] {
            assert!(same_runtime_source(&other, &boundary, durable, [7; 32]).is_err());
        }
    }

    #[test]
    fn archive_verification_preserves_local_resource_refusals() {
        let local =
            FinalityReadError::ScratchLimit(iroha_allocation::AllocationRefusal::DemandOverflow);
        assert!(matches!(
            proof_failure(3, local),
            Error::CheckpointPrefixDeferred(_)
        ));
        let invalid = FinalityReadError::Invalid(
            iroha_data_model::sumeragi_finality::FinalityError("mismatch".into()),
        );
        assert!(matches!(
            proof_failure(3, invalid),
            Error::CanonicalBlockWireMismatch { height: 3 }
        ));
    }

    fn stage_archive(staged: &PrivateDirectory) -> Fixture {
        let first = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/1.norito");
        let second = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/2.norito");
        staged
            .write_atomic("1.norito", first, PublishMode::CreateNew)
            .unwrap();
        staged
            .write_atomic("2.norito", second, PublishMode::CreateNew)
            .unwrap();
        let first = PqArchivedDecisionV1::read_staged_taira(staged, 1).unwrap();
        let second = PqArchivedDecisionV1::read_staged_taira(staged, 2).unwrap();
        let origin = TairaOriginV1::authenticate(&first).unwrap();
        let network = origin.initial_epoch().network_id;
        let checkpoint = UpgradeCheckpointV1 {
            height: 2,
            block_hash: second.block_header.hash(),
        };
        let third = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/3.norito");
        staged
            .write_atomic("3.norito", third, PublishMode::CreateNew)
            .unwrap();
        let third = PqArchivedDecisionV1::read_staged_taira(staged, 3).unwrap();
        let mut authenticated = origin.clone().into_history();
        authenticated.advance(&second).unwrap();
        authenticated.advance(&third).unwrap();
        let pins = TairaEncodingBoundaryV1 {
            network,
            foundation_height: checkpoint.height,
            foundation_block: checkpoint.block_hash,
            last_archived: 3,
            archived_block: third.block_header.hash(),
            archived_result: authenticated.tip().2,
            current_block: HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"current")),
            current_result: [4; 32],
        };
        Fixture {
            proofs: [first, second, third],
            origin,
            checkpoint,
            pins,
        }
    }

    #[test]
    fn staged_slot_defer_survives_strict_kura_and_retries_the_same_proof() {
        let home = tempfile::tempdir().unwrap();
        let root = OwnerDirectory::open(home.path()).unwrap();
        let public = root.create_private_child("pq-finality").unwrap();
        let staged = public.create_child("taira-history").unwrap();
        let Fixture {
            proofs: [_, second, _],
            origin,
            checkpoint,
            pins,
        } = stage_archive(&staged);
        let archive = TairaArchiveV1 {
            origin,
            commission: None,
            directory: staged,
            checkpoint,
            boundary: pins,
            audited: OnceLock::new(),
            #[cfg(feature = "taira-cut")]
            cut_predecessor: None,
        };
        let read = || archive.match_slot(2, second.block_header.hash(), &second.block_wire);
        let refused = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            read,
        )
        .unwrap_err();
        let Attempt::Deferred(original) =
            kura_read_attempt_error(refused, |error| error.to_string())
        else {
            panic!("staged proof decode was misclassified as corrupt storage");
        };
        assert_eq!(
            original.decode_refusal().unwrap().kind(),
            norito::core::DecodeLocalRefusalKind::EnclosingLimit
        );
        assert_eq!(read().unwrap(), second);
        archive
            .directory
            .write_atomic("2.norito", b"invalid", PublishMode::Replace)
            .unwrap();
        assert!(matches!(
            read(),
            Err(Error::CanonicalBlockWireMismatch { height: 2 })
        ));
    }

    #[test]
    fn archived_parent_requires_the_pinned_decision_and_installed_foundation() {
        let home = tempfile::tempdir().unwrap();
        let root = OwnerDirectory::open(home.path()).unwrap();
        let public = root.create_private_child("pq-finality").unwrap();
        let staged = public.create_child("taira-history").unwrap();
        let Fixture {
            proofs: [first, second, third],
            origin,
            checkpoint,
            pins,
        } = stage_archive(&staged);
        public
            .write_atomic(
                ENCODING_PINS,
                &norito::encode_canonical(&pins).unwrap(),
                PublishMode::CreateNew,
            )
            .unwrap();
        let mut archive = TairaArchiveV1::open(
            pins.network,
            TAIRA_CHAIN_ID_V1,
            origin.authority(),
            checkpoint,
            &public,
        )
        .unwrap();
        let mut walk = archive.origin().clone().into_history();
        let wires = [Hash::new(&first.block_wire), Hash::new(&third.block_wire)];
        assert!(archive.capture_parent(&mut walk, &third, wires).is_err());
        walk.advance(&second).unwrap();
        archive.boundary.archived_result[0] ^= 1;
        assert!(
            archive
                .capture_parent(&mut walk.clone(), &third, wires)
                .is_err()
        );
        archive.boundary = pins;
        let parent = archive.capture_parent(&mut walk, &third, wires).unwrap();
        assert_eq!(parent.anchor.height(), pins.last_archived);
        assert_eq!(parent.anchor.block_hash(), pins.archived_block);
        assert_eq!(parent.anchor.result(), pins.archived_result);
        assert_eq!(parent.anchor.core_hash(), walk.tip().1);
        // Retrying the archived frame as the first current block is never valid.
        let mut buffer = third.block_wire.clone();
        let before = walk.tip();
        assert!(
            archive
                .check_first_current(&mut walk, &parent, third.block_header, &mut buffer)
                .is_err()
        );
        assert_eq!(buffer, third.block_wire);
        assert_eq!(walk.tip(), before);
        assert!(archive.audited.get().is_none());

        // Isolate the accessor gate with a genuine A. This fixture has no
        // certified current successor and does not exercise successful replay.
        let anchor = Arc::clone(&parent.anchor);
        archive.audited.set(parent).unwrap();
        let mut kura = Kura::blank_kura_for_testing();
        assert!(!kura.has_taira_archive());
        Arc::get_mut(&mut kura).unwrap().taira_history = Some(Arc::new(archive));
        assert!(kura.has_taira_archive());
        assert!(kura.taira_archived_parent().is_none());
        assert!(kura.taira_archived_wire_hashes().is_none());
        let wrong = UpgradeCheckpointV1 {
            height: pins.last_archived,
            block_hash: pins.archived_block,
        };
        assert!(kura.set_upgrade_checkpoint(&wrong).is_err());
        assert!(kura.taira_archived_parent().is_none());
        kura.set_upgrade_checkpoint(&checkpoint).unwrap();
        assert!(Arc::ptr_eq(kura.taira_archived_parent().unwrap(), &anchor));
        assert_eq!(kura.taira_archived_wire_hashes(), Some(wires));
        assert!(matches!(
            kura.staged_taira_proof(4, &AllocationBudget::new(0)),
            Err(Attempt::Rejected(_))
        ));
        assert!(matches!(
            kura.staged_taira_proof(3, &AllocationBudget::new(0)),
            Err(Attempt::Rejected(_))
        ));
    }

    #[test]
    fn authority_and_archive_must_match_the_original_testnet_slots() {
        let home = tempfile::tempdir().unwrap();
        let root = OwnerDirectory::open(home.path()).unwrap();
        let public = root.create_private_child("pq-finality").unwrap();
        let staged = public.create_child("taira-history").unwrap();
        let Fixture {
            proofs: [first, second, third],
            origin,
            checkpoint,
            pins,
        } = stage_archive(&staged);
        let network = pins.network;
        let open = || {
            TairaArchiveV1::open(
                network,
                TAIRA_CHAIN_ID_V1,
                origin.authority(),
                checkpoint,
                &public,
            )
        };
        assert!(open().is_err());
        let bytes = norito::encode_canonical(&pins).unwrap();
        public
            .write_atomic(ENCODING_PINS, &bytes, PublishMode::CreateNew)
            .unwrap();
        assert_eq!(TairaArchiveV1::read_boundary(&public).unwrap(), pins);
        staged
            .write_atomic("INCOMPLETE", b"x", PublishMode::CreateNew)
            .unwrap();
        assert!(open().is_err());
        assert!(staged.remove_private("INCOMPLETE").unwrap());
        assert!(
            TairaArchiveV1::open(network, "other", origin.authority(), checkpoint, &public)
                .is_err()
        );
        assert!(
            TairaArchiveV1::open(
                network,
                TAIRA_CHAIN_ID_V1,
                &first.committee[0].public_key,
                checkpoint,
                &public
            )
            .is_err()
        );
        let archive = open().unwrap();
        let hashes = [
            first.block_header.hash(),
            checkpoint.block_hash,
            pins.archived_block,
            pins.current_block,
            HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"successor")),
        ];
        assert!(archive.start_walk(&hashes).is_ok());
        assert!(archive.start_walk(&hashes[..4]).is_err());
        for height in [3, 4, 5] {
            let replacement = UpgradeCheckpointV1 {
                height,
                block_hash: hashes[height as usize - 1],
            };
            assert!(
                TairaArchiveV1::open(
                    network,
                    TAIRA_CHAIN_ID_V1,
                    origin.authority(),
                    replacement,
                    &public
                )
                .is_err()
            );
        }
        assert!(archive.match_slot(3, hashes[2], &third.block_wire).is_ok());
        assert!(archive.match_slot(4, hashes[3], &third.block_wire).is_err());
        assert!(
            archive
                .start_walk(&[first.block_header.hash(), second.block_header.hash()])
                .is_err()
        );
        assert!(archive.start_walk(&[first.block_header.hash(); 4]).is_err());
        assert!(
            archive
                .match_slot(1, first.block_header.hash(), &second.block_wire)
                .is_err()
        );
        assert!(
            archive
                .match_slot(2, second.block_header.hash(), &first.block_wire)
                .is_err()
        );
        assert!(
            archive
                .match_slot(2, first.block_header.hash(), &second.block_wire)
                .is_err()
        );
        let mut walk = archive.origin().clone().into_history();
        let original = archive
            .match_slot(2, second.block_header.hash(), &second.block_wire)
            .unwrap();
        walk.advance(&original).unwrap();
        assert_eq!(walk.tip().0, 2);
        assert!(walk.advance(&original).is_err());

        check_physical_readback(archive, hashes, [&first, &second, &third]);
    }

    fn check_physical_readback(
        archive: TairaArchiveV1,
        hashes: [HashOf<BlockHeader>; 5],
        [first, second, third]: [&SumeragiFinalityProof; 3],
    ) {
        let checkpoint = archive.checkpoint;
        let network = archive.boundary.network;
        // The three archived frames are real. The two successor slots hold
        // hash placeholders solely to test the physical membership reader.
        // These fixtures supply no current execution or finality evidence.
        let mut kura = Kura::blank_kura_for_testing();
        assert!(kura.visit_taira_original(1, |_| unreachable!()).is_err());
        Arc::get_mut(&mut kura).unwrap().taira_history = Some(Arc::new(archive));
        kura.set_upgrade_checkpoint(&checkpoint).unwrap();
        let mut state = crate::state::State::new_with_chain_and_network_id_for_testing(
            crate::state::World::default(),
            Arc::clone(&kura),
            crate::query::store::LiveQueryStore::start_test(),
            TAIRA_CHAIN_ID_V1.into(),
            network,
        );
        assert!(state.taira_replay_membership().is_err());
        {
            let mut store = kura.block_store.lock();
            let mut offset = 0;
            for (i, hash) in hashes.iter().enumerate() {
                let wire: &[u8] = match i {
                    0 => first.block_wire.as_slice(),
                    1 => second.block_wire.as_slice(),
                    2 => third.block_wire.as_slice(),
                    _ => hash.as_ref(),
                };
                store.write_block_data(offset, wire).unwrap();
                store
                    .write_block_index(i as u64, offset, wire.len() as u64)
                    .unwrap();
                store.write_block_hash(i as u64, *hash).unwrap();
                offset += wire.len() as u64;
            }
            store.publish_commit_marker(hashes.len() as u64).unwrap();
            // The full prefix reaches the invalid current frame at A+1.
            // A verified archived prefix alone must never publish context.
            store.taira_history = kura.taira_history.clone();
            assert!(matches!(
                Kura::init_canonical_chain(&mut store, hashes.len()),
                Err(Error::CodecAttempt(_))
            ));
            assert!(kura.taira_archived_parent().is_none());
            assert!(kura.taira_archived_wire_hashes().is_none());
        }
        let mut seen = false;
        kura.visit_taira_original(2, |wire| {
            assert_eq!(wire, second.block_wire.as_slice());
            seen = true;
            Ok(())
        })
        .unwrap();
        assert!(seen);
        assert_eq!(
            kura.visit_taira_original(1, |_| Err("stop".into()))
                .unwrap_err(),
            "stop"
        );
        for height in [0, 4] {
            assert!(
                kura.visit_taira_original(height, |_| unreachable!())
                    .is_err()
            );
        }

        for hash in hashes {
            state.push_block_hash_for_testing(hash);
        }
        assert!(state.taira_replay_membership().is_err());
        let entry = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"genesis entry"));
        state
            .transactions
            .record_committed_entrypoint_membership_for_tests([entry], NonZeroUsize::MIN);
        let later = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"later entry"));
        state
            .transactions
            .record_committed_entrypoint_membership_for_tests(
                [later],
                NonZeroUsize::new(hashes.len()).unwrap(),
            );
        assert_eq!(
            state.taira_replay_membership().unwrap(),
            vec![(*entry.as_ref(), 1)]
        );

        // A matching staged proof cannot substitute for a damaged physical frame.
        kura.block_store
            .lock()
            .write_block_data(0, &[first.block_wire[0] ^ 1])
            .unwrap();
        assert!(kura.visit_taira_original(1, |_| unreachable!()).is_err());
    }
}
