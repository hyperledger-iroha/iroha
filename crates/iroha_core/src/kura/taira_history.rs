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

use super::{BlockCount, Config, Error, InitMode, Kura, LaneCatalog, LaneConfig};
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
}

/// Certified predecessor metadata at A and fingerprints of the two physical
/// frames borrowed by parent service. The staged QC need not be the local QC.
#[derive(Debug)]
pub(super) struct AuditedParent {
    anchor: Arc<TairaSourceAnchorV1>,
    wire_hashes: [Hash; 2],
}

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
            || anchor.block_hash() != self.boundary.archived_block
            || anchor.result() != self.boundary.archived_result
        {
            return Err(Error::CanonicalBlockWireMismatch { height });
        }
        Ok(AuditedParent {
            anchor: Arc::new(anchor),
            wire_hashes,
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
            Some(Arc::new(archive)),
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
        let first = crate::archive_fixture::proof(1);
        let second = crate::archive_fixture::proof(2);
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
        let third = crate::archive_fixture::proof(3);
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
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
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
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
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
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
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
