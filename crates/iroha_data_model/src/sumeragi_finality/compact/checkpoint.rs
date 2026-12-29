//! Fixed-cardinality restart records for locally selected native epoch authority.
//!
//! These records omit the boundary certificate history. Their exact bytes must therefore be
//! selected through authenticated local custody before restoration; decoding network input
//! cannot turn a claimed epoch into authority. The independently authenticated signed genesis
//! remains a separate required input, even for a locally selected record.

use super::*;

/// Finite canonical frame bound for two epoch contexts and their root identity.
///
/// Each context has at most 31 keys of up to 1952 bytes and proofs of possession of up to 3309 bytes;
/// its availability layout, authorization, seeds and other fields have fixed size. The
/// existing 512 KiB result-preimage allowance more than covers each such context. Two of
/// those allowances plus 4 KiB cover both contexts, the existing 1024-byte local-checkpoint
/// chain-label bound, fixed root identities and canonical framing. This is a local-reader
/// resource limit, not a new consensus epoch-size rule.
pub const MAX_COMMIT_CHECKPOINT_BYTES: usize = 2 * MAX_RESULT_PREIMAGE_BYTES + 4 * 1024;

/// An untrusted, bounded serialization of one locally authenticated epoch selection.
///
/// There are exactly two context fields: the signed genesis context and one selected epoch.
/// They may be identical. The record never contains a growing map or a history prefix.
/// Its genesis identity is the native signed-header hash, which commits the original proposal
/// contents; it is not an execution-overlay or signature-wire digest.
///
/// [`Self::from_authenticated_genesis`] constructs the initial record without reading retained
/// decisions; [`SumeragiCommitVerifierV1::export_epoch_checkpoint`] exports an already
/// authenticated epoch. A decoded record is still DATA. Before calling
/// [`SumeragiCommitVerifierV1::from_trusted_epoch_checkpoint`], the wallet must authenticate
/// its exact bytes through the selected protected local manifest and archive record. This is
/// not an API for accepting peer-supplied checkpoints or changing the selected trust root.
#[derive(
    Debug, Clone, PartialEq, Eq, Encode, Decode, iroha_schema::IntoSchema, norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::SumeragiCommitCheckpointV1")]
pub struct SumeragiCommitCheckpointV1 {
    genesis_hash: HashOf<BlockHeader>,
    network: NetworkId,
    chain: String,
    instance: Hash32,
    initial: ValidatorEpochContextV1,
    selected: ValidatorEpochContextV1,
}

impl SumeragiCommitCheckpointV1 {
    /// Select only the initial authority of independently authenticated global genesis.
    ///
    /// This copies the root identity and two bounded initial contexts directly. It never
    /// visits or imports `native`'s retained decisions, even when that owner has a long
    /// authenticated history. Later authority still requires separately selected local
    /// checkpoint custody or a verified boundary certificate.
    ///
    /// The original Taira network has no readable certificate up to its last archived block.
    /// There the record keeps the genesis epoch as identity and selects the epoch of the first
    /// current block. `native` must come from a checkpoint above the archive.
    ///
    /// # Errors
    /// Rejects a private root, an oversized chain label or malformed initial authority.
    pub fn from_authenticated_genesis(
        native: &SumeragiFinalityVerifier,
    ) -> Result<Self, FinalityError> {
        Self::from_authenticated_genesis_with_validation(native, None)
    }

    /// Select initial authority while borrowing exact context validation for this operation.
    /// No source or authority verdict is retained in the workspace. An active enclosing
    /// decoder owner keeps the original independent validation work.
    ///
    /// # Errors
    /// The same root, chain-label and initial-authority errors as [`Self::from_authenticated_genesis`].
    pub fn from_authenticated_genesis_with_validation(
        native: &SumeragiFinalityVerifier,
        validation: Option<&mut EpochValidationScope>,
    ) -> Result<Self, FinalityError> {
        let validation = if norito::core::decode_limits_active() {
            None
        } else {
            validation
        };
        need(
            matches!(
                native.root_scope(),
                crate::block::consensus::SumeragiRootScope::Global
            ),
            "compact global finality requires global signed genesis",
        )?;
        // Check the only variable-length root label before allocating its owned copy.
        need(
            !native.chain_id().is_empty() && native.chain_id().len() <= 1024,
            "compact checkpoint chain label exceeds bound",
        )?;
        // The native owner has already admitted this exact initial roster. Its size is
        // bounded independently of the number of retained authenticated decisions.
        let initial = native.initial_epoch();
        let selected = native
            .taira_current_root()
            .map_or(initial, |root| root.first_current_epoch());
        let checkpoint = Self {
            genesis_hash: native.restart_genesis_hash()?,
            network: initial.network_id,
            chain: native.chain_id().into(),
            instance: native.instance(),
            initial: initial.clone(),
            selected: selected.clone(),
        };
        checkpoint.validate_bounds_with_validation(validation)?;
        Ok(checkpoint)
    }

    /// Claimed genesis-derived network; decoding alone does not authenticate it.
    #[must_use]
    pub const fn network(&self) -> NetworkId {
        self.network
    }

    /// Claimed chain label; decoding alone does not authenticate it.
    #[must_use]
    pub fn chain_id(&self) -> &str {
        &self.chain
    }

    /// The one selected epoch body, not an independently authenticated capability.
    #[must_use]
    pub const fn selected_epoch(&self) -> &ValidatorEpochContextV1 {
        &self.selected
    }

    /// Encode the sole canonical bounded local-checkpoint layout.
    ///
    /// # Errors
    /// Rejects malformed context/root geometry, an oversized frame or encoding failure.
    pub fn encode_canonical(&self) -> Result<Vec<u8>, FinalityError> {
        self.validate_bounds()?;
        norito::encode_canonical(self).map_err(malformed)
    }

    /// Decode bounded canonical DATA without authenticating the selected epoch.
    ///
    /// # Errors
    /// Rejects an empty, oversized, noncanonical or structurally malformed record.
    pub fn decode_canonical(bytes: &[u8]) -> Result<Self, FinalityReadError> {
        Self::decode_canonical_with_validation(bytes, None)
    }

    /// Decode the original bounded frame while borrowing pure validation for one operation.
    /// This does not authenticate the selected source. Sample an enclosing decoder owner
    /// before the original input-derived decoder runs; that owner disables reuse entirely.
    ///
    /// # Errors
    /// The same canonical frame, structural and resource failures as [`Self::decode_canonical`].
    pub fn decode_canonical_with_validation(
        bytes: &[u8],
        validation: Option<&mut EpochValidationScope>,
    ) -> Result<Self, FinalityReadError> {
        let validation = if norito::core::decode_limits_active() {
            None
        } else {
            validation
        };
        need(
            !bytes.is_empty() && bytes.len() <= MAX_COMMIT_CHECKPOINT_BYTES,
            "compact checkpoint frame exceeds bound",
        )?;
        let value: Self = norito::decode_canonical_for_admission(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(FinalityReadError::from)?;
        value.validate_bounds_with_validation(validation)?;
        Ok(value)
    }

    fn validate_bounds(&self) -> Result<(), FinalityError> {
        self.validate_bounds_with_validation(None)
    }

    fn validate_bounds_with_validation(
        &self,
        mut validation: Option<&mut EpochValidationScope>,
    ) -> Result<(), FinalityError> {
        need(
            !self.chain.is_empty() && self.chain.len() <= 1024,
            "compact checkpoint chain label exceeds bound",
        )?;
        // Check the frame size before encoding an owned buffer or validating BLS PoPs.
        need(
            norito::canonical_frame_len(self).map_err(malformed)? <= MAX_COMMIT_CHECKPOINT_BYTES,
            "compact checkpoint frame exceeds bound",
        )?;
        let mut validate = |context: &ValidatorEpochContextV1| {
            validation.as_deref_mut().map_or_else(
                || context.validate(),
                |validation| validation.validate_context(context),
            )
        };
        validate(&self.initial).map_err(malformed)?;
        validate(&self.selected).map_err(malformed)?;
        need(
            self.initial.authorization.epoch == 0
                && self.network == NetworkId::from_genesis_hash(self.genesis_hash)
                && self.initial.network_id == self.network
                && self.selected.network_id == self.network
                && self.selected.mode == self.initial.mode
                && self.selected.da_layout == self.initial.da_layout,
            "compact checkpoint root or consensus scope differs",
        )?;
        if self.selected.authorization.epoch == self.initial.authorization.epoch {
            need(
                self.selected == self.initial,
                "compact checkpoint substitutes the initial epoch",
            )?;
        } else {
            need(
                self.selected.authorization.first_height > self.initial.authorization.last_height,
                "compact checkpoint selected epoch overlaps genesis authority",
            )?;
            if self.selected.authorization.epoch == 1 {
                self.selected
                    .validate_successor_with_context_validation(&self.initial, &mut validate)
                    .map_err(malformed)?;
            }
        }
        Ok(())
    }
}

impl SumeragiCommitVerifierV1 {
    /// Export one exact epoch already authenticated by this native reader.
    ///
    /// Keep older records in authenticated archive custody if delayed receipts still need
    /// their authority. Export does not remove or otherwise alter the reader's epoch map.
    ///
    /// # Errors
    /// Rejects an unauthenticated epoch or a record outside the local encoding bounds.
    pub fn export_epoch_checkpoint(
        &self,
        epoch: u64,
    ) -> Result<SumeragiCommitCheckpointV1, FinalityError> {
        let selected = self
            .epochs
            .get(&epoch)
            .ok_or_else(|| FinalityError("cannot checkpoint an unauthenticated epoch".into()))?;
        let checkpoint = SumeragiCommitCheckpointV1 {
            genesis_hash: self.genesis_hash,
            network: self.network,
            chain: self.chain.clone(),
            instance: self.instance,
            initial: self.initial.clone(),
            selected: selected.clone(),
        };
        checkpoint.validate_bounds()?;
        Ok(checkpoint)
    }

    /// Restore exactly the initial epoch and one protected, locally selected epoch record.
    ///
    /// **Trust contract:** the caller must first authenticate `checkpoint`'s exact bytes
    /// through its manifest-selected protected local custody. Matching genesis identities
    /// alone cannot authenticate a later epoch. Never pass arbitrary incoming checkpoint
    /// bytes to this function. The separate `native` owner must already have authenticated
    /// and independently selected the intended signed global genesis. Its later decisions
    /// are not imported or needed; no earlier ordinary blocks are replayed here. The record
    /// contains no frozen election. Before crossing an activation or cancellation boundary,
    /// authenticate the earlier selecting certificate under its own incumbent epoch.
    ///
    /// On the original Taira network an archived block can have frozen that election, and no
    /// client can read its certificate. `native` then supplies the election from its root. Its
    /// root is bound to the encoding boundary that the client pins.
    ///
    /// # Errors
    /// Rejects malformed/bounded layout, a private root, or any difference in genesis,
    /// network, chain, native instance or complete initial authority. On the original Taira
    /// network it also rejects an epoch that ended at or below the last archived block, and
    /// any change of the epoch that signs the first current block.
    pub fn from_trusted_epoch_checkpoint(
        checkpoint: &SumeragiCommitCheckpointV1,
        native: &SumeragiFinalityVerifier,
    ) -> Result<Self, FinalityError> {
        Self::from_trusted_epoch_checkpoint_with_validation(checkpoint, native, None)
    }

    /// Restore protected local authority with pure context work borrowed by one operation.
    /// The exact local-source and independently selected signed-genesis trust contract of
    /// [`Self::from_trusted_epoch_checkpoint`] is unchanged. Frame, root, complete initial
    /// authority and successor relationships are checked on every call. An active enclosing
    /// decoder owner ignores the workspace, even if a previous call already warmed it.
    ///
    /// # Errors
    /// The same malformed layout, private root and selected-genesis failures as
    /// [`Self::from_trusted_epoch_checkpoint`].
    pub fn from_trusted_epoch_checkpoint_with_validation(
        checkpoint: &SumeragiCommitCheckpointV1,
        native: &SumeragiFinalityVerifier,
        validation: Option<&mut EpochValidationScope>,
    ) -> Result<Self, FinalityError> {
        let validation = if norito::core::decode_limits_active() {
            None
        } else {
            validation
        };
        checkpoint.validate_bounds_with_validation(validation)?;
        need(
            matches!(
                native.root_scope(),
                crate::block::consensus::SumeragiRootScope::Global
            ) && checkpoint.genesis_hash == native.restart_genesis_hash()?
                && checkpoint.network == native.initial_epoch().network_id
                && checkpoint.chain == native.chain_id()
                && checkpoint.instance == native.instance()
                && checkpoint.initial == *native.initial_epoch(),
            "compact checkpoint differs from independently selected global genesis",
        )?;
        if let Some(root) = native.taira_current_root() {
            let selected = &checkpoint.selected;
            let last_archived = root.boundary().last_archived;
            need(
                selected.authorization.last_height > last_archived,
                "compact checkpoint selects an epoch below the original Taira archive boundary",
            )?;
            // The boundary fixes one epoch. The record must be that one if it governs any of
            // its heights above the archive.
            let first_governed = selected
                .authorization
                .first_height
                .max(last_archived.saturating_add(1));
            root.check_first_current_epoch(first_governed, selected)?;
        }
        Ok(Self::from_checked_epoch(checkpoint).with_archived_election(native))
    }

    // The election that the archive froze for the end of the one selected epoch, if any.
    fn with_archived_election(mut self, native: &SumeragiFinalityVerifier) -> Self {
        let Some(root) = native.taira_current_root() else {
            return self;
        };
        self.selections.extend(
            self.epochs
                .values()
                .filter_map(|epoch| root.election_during(epoch))
                .filter_map(|slot| slot.decision.schedule.boundary.as_ref())
                .map(|boundary| {
                    (
                        boundary.next.authorization.epoch,
                        boundary.preparation.clone(),
                    )
                }),
        );
        self
    }

    /// Genesis-rooted initial epoch of this installed compact verifier.
    #[must_use]
    pub const fn initial_commit_epoch(&self) -> u64 {
        self.initial.authorization.epoch
    }

    /// Restore one previously certified epoch retrieved from rollback-protected local custody.
    /// A peer-supplied checkpoint has no authority and must never be passed here.
    ///
    /// On the original Taira network the genesis is the same for every encoding boundary, so it
    /// proves too little. There the record must also agree with the epochs that this reader
    /// holds. They come from a verifier that was started at the pinned boundary: a held epoch
    /// must be identical, and any other must begin after the first later epoch held. That
    /// refuses an archived epoch which the root does not authenticate itself. It also refuses a
    /// readable epoch older than the installed reader; open that one with
    /// [`Self::from_trusted_epoch_checkpoint`].
    ///
    /// # Errors
    /// Rejects a malformed checkpoint or any disagreement with the independently installed genesis.
    pub fn restore_trusted_local_epoch(
        &self,
        checkpoint: &SumeragiCommitCheckpointV1,
    ) -> Result<Self, FinalityError> {
        checkpoint.validate_bounds()?;
        need(
            checkpoint.genesis_hash == self.genesis_hash
                && checkpoint.network == self.network
                && checkpoint.chain == self.chain
                && checkpoint.instance == self.instance
                && checkpoint.initial == self.initial,
            "compact checkpoint differs from installed genesis",
        )?;
        need(
            self.network.as_bytes() != &pq::TAIRA_NETWORK_ID_V1
                || self.continues_installed_epochs(&checkpoint.selected),
            "compact checkpoint leaves the installed epochs of the original Taira network",
        )?;
        Ok(Self::from_checked_epoch(checkpoint).with_installed_election(self))
    }

    // An election that an archived block froze is in no block that a client can read. So a
    // restored epoch of the original Taira network keeps the one that `installed` holds for it.
    // Every other network fetches the earlier certificate, as before.
    fn with_installed_election(mut self, installed: &Self) -> Self {
        if self.network.as_bytes() == &pq::TAIRA_NETWORK_ID_V1 {
            self.selections.extend(
                installed
                    .selections
                    .iter()
                    .filter(|(epoch, _)| self.epochs.contains_key(*epoch))
                    .map(|(epoch, election)| (*epoch, election.clone())),
            );
        }
        self
    }

    // Whether `selected` is held here already or follows the first later epoch held here.
    fn continues_installed_epochs(&self, selected: &ValidatorEpochContextV1) -> bool {
        if let Some(held) = self.epochs.get(&selected.authorization.epoch) {
            return held == selected;
        }
        self.epochs
            .values()
            .find(|epoch| epoch.authorization.epoch > self.initial.authorization.epoch)
            .is_none_or(|first| {
                selected.authorization.first_height > first.authorization.last_height
            })
    }

    fn from_checked_epoch(checkpoint: &SumeragiCommitCheckpointV1) -> Self {
        let mut epochs = BTreeMap::new();
        epochs.insert(
            checkpoint.initial.authorization.epoch,
            checkpoint.initial.clone(),
        );
        epochs.insert(
            checkpoint.selected.authorization.epoch,
            checkpoint.selected.clone(),
        );
        Self {
            genesis_hash: checkpoint.genesis_hash,
            network: checkpoint.network,
            chain: checkpoint.chain.clone(),
            instance: checkpoint.instance,
            initial: checkpoint.initial.clone(),
            epochs,
            selections: BTreeMap::new(),
        }
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod taira_tests;
#[cfg(all(test, feature = "transparent_api"))]
mod tests;

#[cfg(all(test, feature = "transparent_api"))]
mod validation_tests;
