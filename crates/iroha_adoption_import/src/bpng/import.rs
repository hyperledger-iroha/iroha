//! Prepare typed rows for the isolated, offline World writer. Never write to
//! validators or derive a read-back from the prepared rows.

use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    asset::AssetId,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaHistoryV1},
};

use super::*;

/// An independently selected cut checked against the original Taira decisions.
/// This proves the commitment, not possession of the World or permission to deploy.
pub struct PublishedTairaCut(TairaCheckpoint);

impl TairaCheckpoint {
    pub(super) fn check_identity(&self) -> Result<(), BpngError> {
        if self.chain_id != TAIRA_CHAIN_ID_V1
            || self.network != TAIRA_NETWORK_ID_V1
            || self.height <= 1
            || self.block_hash == [0; 32]
            || self.world_root == [0; 32]
        {
            return Err(BpngError::Checkpoint);
        }
        Ok(())
    }

    /// Match the approved snapshot anchor at H to verified history through H
    /// and the independently pinned original successor at H + 1. Consume the
    /// walk so callers cannot retain a partially accepted successor.
    ///
    /// # Errors
    ///
    /// Refuse any gap, bad quorum, different decision or unpublished state root.
    pub fn verify_published(
        &self,
        mut history: TairaHistoryV1,
        predecessor_result: [u8; 32],
        successor: &SumeragiFinalityProof,
        successor_block: [u8; 32],
        successor_result: [u8; 32],
    ) -> Result<PublishedTairaCut, BpngError> {
        self.check_identity()?;
        let (height, _, result) = history.tip();
        if height != self.height
            || result != predecessor_result
            || height.checked_add(1) != Some(successor.height())
            || <[u8; 32]>::from(Hash::from(successor.block_header.hash())) != successor_block
            || successor
                .block_header
                .prev_block_hash()
                .map(|hash| <[u8; 32]>::from(Hash::from(hash)))
                != Some(self.block_hash)
        {
            return Err(BpngError::Checkpoint);
        }
        let decision = history
            .advance_with_commitment(successor)
            .map_err(|_| BpngError::Checkpoint)?;
        if history.tip().2 != successor_result
            || decision.execution.parent_world_state_root.0 != self.world_root
        {
            return Err(BpngError::Checkpoint);
        }
        Ok(PublishedTairaCut(self.clone()))
    }
}

/// Complete BPNG projection for a new, unpublished store. This is intentionally
/// a different type from the independent reader's [`BpngState`].
pub struct BpngImport {
    expected: BpngCheckpoint,
    route: KinaRoute,
    supply: Quantity,
    originals: BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>>,
}

impl PublishedTairaCut {
    /// Borrow the independently published predecessor identity for other
    /// projections that must be checked at the same authenticated cut.
    pub(crate) fn anchor(&self) -> &TairaCheckpoint {
        &self.0
    }

    /// Stage the BPNG projection from one of the two retained Taira backups.
    /// Select the immutable registration from the authenticated public originals.
    /// The predecessor reader still has to authenticate the complete World, and
    /// an independent installed reader must pass [`BpngCheckpoint::reconcile`].
    ///
    /// # Errors
    ///
    /// Reject any other checkpoint, changed public originals, incomplete donor
    /// coverage or failure of [`Self::stage_bpng`].
    pub fn stage_bpng_recovery(
        &self,
        accounts: &AccountTable,
        authorities: &[(&str, &str)],
        source: BpngState<Vec<u8>>,
    ) -> Result<BpngImport, BpngError> {
        if !recovery::selected(self.anchor())? {
            return Err(BpngError::Checkpoint);
        }
        self.stage_bpng(accounts, authorities, recovery::registration_key()?, source)
    }

    /// Convert a projection from a separately authenticated predecessor World.
    /// Resolve all subjects and verify the entire projection before exposing
    /// any rows to the writer. Keep signed wallet originals under their old keys.
    ///
    /// # Errors
    ///
    /// Every [`BpngCheckpoint::prepare`] refusal cancels the entire conversion.
    pub fn stage_bpng(
        &self,
        accounts: &AccountTable,
        authorities: &[(&str, &str)],
        registration: KagemushaWalletLedgerKeyV1,
        source: BpngState<Vec<u8>>,
    ) -> Result<BpngImport, BpngError> {
        let expected =
            BpngCheckpoint::validate(&self.0, accounts, authorities, registration, &source)?;
        Ok(BpngImport {
            expected,
            route: source.route,
            supply: source.supply,
            originals: source.wallet.into_iter().collect(),
        })
    }
}

impl BpngImport {
    /// Existing definition, converted owner and independently checked supply.
    #[must_use]
    pub fn definition(&self) -> (&KinaRoute, AccountId, &Quantity) {
        (
            &self.route,
            AccountId::from_id_bytes(self.expected.owner),
            &self.supply,
        )
    }

    /// Controllers for every projected account, including non-holder authorities.
    pub fn controllers(&self) -> impl Iterator<Item = (AccountId, &AccountController)> {
        self.expected
            .controllers
            .iter()
            .map(|(&id, c)| (AccountId::from_id_bytes(id), c))
    }

    /// Complete balances under current Global bucket keys, ordered by holder.
    pub fn balances(&self) -> impl Iterator<Item = (AssetId, &Quantity)> {
        self.expected.balances.iter().map(|(&id, quantity)| {
            (
                AssetId::new(self.route.definition.clone(), AccountId::from_id_bytes(id)),
                quantity,
            )
        })
    }

    /// Preserve all alias bindings, including multiple names for one authority.
    pub fn aliases(&self) -> impl Iterator<Item = (&str, AccountId)> {
        self.expected
            .aliases
            .iter()
            .map(|(name, &id)| (name.as_str(), AccountId::from_id_bytes(id)))
    }

    /// Original wallet objects, historical credentials and permanent replay indexes.
    #[must_use]
    pub fn wallet(&self) -> &BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>> {
        &self.originals
    }

    /// Release the original bytes after staging. Keep the donor checks for
    /// [`BpngCheckpoint::reconcile`] against a fresh read of the restored World.
    #[must_use]
    pub fn into_checkpoint(self) -> BpngCheckpoint {
        self.expected
    }
}
