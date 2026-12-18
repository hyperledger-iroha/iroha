//! Strict adoption source for the original Taira testnet. The predecessor
//! prefix is audited as archived commitments, never decoded as current bodies.

use std::{num::NonZeroUsize, sync::Arc};

use iroha_allocation::AllocationBudget;
use iroha_crypto::{HashOf, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_finality::{
        SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{TairaHistoryV1, TairaOriginV1, same_archived_execution},
    },
};
use iroha_fs::PrivateDirectory;

use super::{BlockCount, Config, Error, InitMode, Kura, LaneCatalog, LaneConfig};
use crate::{
    state::upgrade_checkpoint::UpgradeCheckpointV1,
    sumeragi::finality::pq::archive::PqArchivedDecisionV1,
};

/// Independently configured Taira origin and predecessor adoption boundary.
/// Only a strict journal audit followed by certified snapshot restoration
/// can admit this history. This owner grants no runtime or signing authority.
pub struct TairaArchiveV1 {
    origin: TairaOriginV1,
    directory: PrivateDirectory,
    pub(super) checkpoint: UpgradeCheckpointV1,
}

impl core::fmt::Debug for TairaArchiveV1 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TairaArchiveV1")
            .field("checkpoint", &self.checkpoint)
            .finish_non_exhaustive()
    }
}

impl TairaArchiveV1 {
    /// Authenticate the original proposal, signature, result and electorate.
    ///
    /// # Errors
    /// Rejects foreign networks, authority substitutions, absent original
    /// proofs or an adoption boundary without a certified successor to H1.
    pub fn open(
        network: NetworkId,
        chain: &str,
        authority: &PublicKey,
        checkpoint: UpgradeCheckpointV1,
        directory: PrivateDirectory,
    ) -> Result<Self, String> {
        if network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || chain != TAIRA_CHAIN_ID_V1
            || checkpoint.height < 2
        {
            return Err("Taira adoption requires the original network and checkpoint".into());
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
            directory,
            checkpoint,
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
        let cut = usize::try_from(self.checkpoint.height).map_err(|e| e.to_string())?;
        if cut
            .checked_add(2)
            .is_none_or(|minimum| minimum > hashes.len())
            || hashes.get(cut - 1) != Some(&self.checkpoint.block_hash)
            || hashes.first() != Some(&self.origin.header().hash())
        {
            return Err(
                "Taira requires the original checkpoint, snapshot and certified successor".into(),
            );
        }
        Ok(self.origin.clone().into_history())
    }

    pub(super) fn match_slot(
        &self,
        height: u64,
        hash: HashOf<BlockHeader>,
        wire: &[u8],
    ) -> Result<SumeragiFinalityProof, String> {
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
    /// checkpoint installed on this same Kura owner.
    #[must_use]
    pub fn taira_origin(&self) -> Option<&TairaOriginV1> {
        let selected = self.taira_history.as_ref()?;
        (self.upgrade_checkpoint()? == &selected.checkpoint).then_some(&selected.origin)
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
        if self.taira_origin().is_none() || height > selected.checkpoint.height {
            return Err("staged Taira proof outside adoption prefix".into());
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
        let staged = root.create_private_child("taira-history").unwrap();
        let reopen = || root.open_private_child("taira-history").unwrap();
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
        assert!(
            TairaArchiveV1::open(network, "other", origin.authority(), checkpoint, reopen())
                .is_err()
        );
        assert!(
            TairaArchiveV1::open(
                network,
                TAIRA_CHAIN_ID_V1,
                &first.committee[0].public_key,
                checkpoint,
                reopen()
            )
            .is_err()
        );
        let archive = TairaArchiveV1::open(
            network,
            TAIRA_CHAIN_ID_V1,
            origin.authority(),
            checkpoint,
            staged,
        )
        .unwrap();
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
