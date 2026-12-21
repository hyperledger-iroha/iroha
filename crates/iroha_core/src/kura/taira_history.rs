//! Strict adoption source for the original Taira testnet. The predecessor
//! prefix is audited as archived commitments, never decoded as current bodies.

mod commission;

use std::{num::NonZeroUsize, sync::Arc};

use iroha_allocation::AllocationBudget;
use iroha_crypto::{HashOf, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_finality::{
        SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{
            TairaEncodingBoundaryV1, TairaHistoryV1, TairaOriginV1, same_archived_execution,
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
    ) -> Result<SumeragiFinalityProof, String> {
        if height > self.boundary.last_archived {
            return Err("current Taira block cannot be read as an archive proof".into());
        }
        let proof = PqArchivedDecisionV1::read_staged_taira(&self.directory, height)
            .map_err(|e| e.to_string())?;
        if proof.block_header.hash() != hash {
            return Err(format!(
                "Taira proof differs from the durable journal at {height}"
            ));
        }
        same_archived_execution(&proof, wire).map_err(|e| e.to_string())?;
        Ok(proof)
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
    ) -> Result<SumeragiFinalityProof, String> {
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
        let source = self
            .native_frame_read(height, hash)
            .map_err(|e| e.to_string())?
            .ok_or("no durable Taira frame")?;
        let length = source.wire_len();
        let bytes = source
            .read(length, budget)
            .map_err(|e| e.to_string())?
            .ok_or("original Taira frame disappeared")?;
        selected.match_slot(height, hash, bytes.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_fs::{OwnerDirectory, PublishMode};

    #[test]
    fn authority_and_archive_must_match_the_original_testnet_slots() {
        let home = tempfile::tempdir().unwrap();
        let root = OwnerDirectory::open(home.path()).unwrap();
        let public = root.create_private_child("pq-finality").unwrap();
        let staged = public.create_child("taira-history").unwrap();
        let first = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/1.norito");
        let second = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/2.norito");
        staged
            .write_atomic("1.norito", first, PublishMode::CreateNew)
            .unwrap();
        staged
            .write_atomic("2.norito", second, PublishMode::CreateNew)
            .unwrap();
        let first = PqArchivedDecisionV1::read_staged_taira(&staged, 1).unwrap();
        let second = PqArchivedDecisionV1::read_staged_taira(&staged, 2).unwrap();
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
        let third = PqArchivedDecisionV1::read_staged_taira(&staged, 3).unwrap();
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
    }
}
