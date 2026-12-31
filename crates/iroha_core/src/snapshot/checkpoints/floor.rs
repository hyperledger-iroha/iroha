//! Exact retained-checkpoint restore and certified replay, with original custody through signing.

use std::{num::NonZeroUsize, sync::Arc};

use iroha_allocation::{AllocationBudget, ChargedBuffer, ChargedBufferError};
use iroha_config::parameters::actual::SnapshotResourcePolicy;
use iroha_crypto::{Hash, KeyPair, Signature};
use iroha_data_model::{
    account::AccountId,
    block::SharedSignedBlock,
    runtime::adoption::certificate::VerifiedAdoption,
    runtime::checkpoint::{
        STARTUP_FLOOR_ATTESTATION_DOMAIN, STARTUP_FLOOR_DOMAIN, SignedStartupFloorAttestationV1,
        StartupFloorAttestationV1, StartupFloorV1,
    },
    sumeragi_finality::KeyedStateRoot,
};

use super::SnapshotCheckpoints;
use crate::{
    execution_attempt::ExecutionAttemptError,
    kura::Kura,
    snapshot::{
        BoundSnapshotGeneration, SnapshotLocation, SnapshotRestorePurpose, TryReadError,
        bind_snapshot_location_with_mode, checkpoint_store, try_read_snapshot_bundle,
    },
    state::{State, StateReadOnly as _},
    sumeragi::{
        certified_chain::{CertifiedChain, ChainReadError},
        node::replay_check::{self, MatchedReplay, ReplayCheckError, ReplayCheckInputs},
    },
};

/// An original restore, storage, execution or signing refusal. No report grants authority.
#[derive(Debug, thiserror::Error)]
pub enum FloorRehearsalError {
    /// The requested checkpoint or source owner does not satisfy the contract.
    #[error("checkpoint floor rehearsal: {0}")]
    Invalid(&'static str),
    /// Original bounded snapshot admission or restore failure.
    #[error(transparent)]
    Snapshot(#[from] TryReadError),
    /// Original durable storage observation failure.
    #[error(transparent)]
    Storage(#[from] crate::kura::Error),
    /// Original funded native frame read refusal.
    #[error(transparent)]
    Read(#[from] ExecutionAttemptError<crate::kura::Error>),
    /// Ordinary restored-State preparation or certified suffix replay failed.
    #[error(transparent)]
    Replay(#[from] ReplayCheckError),
    /// Original certified history verification refusal.
    #[error(transparent)]
    Chain(#[from] ExecutionAttemptError<ChainReadError>),
    /// Original signed genesis execution-context decoding refusal.
    #[error(transparent)]
    Genesis(#[from] ExecutionAttemptError<iroha_data_model::sumeragi_finality::GenesisReadError>),
    /// The same replay State could not be observed.
    #[error(transparent)]
    View(#[from] crate::state::StateViewError),
    /// Original materialized restored policy and geometry preparation refusal.
    #[error(transparent)]
    Configuration(#[from] crate::state::RestoredReplayConfigurationError),
    /// Original canonical statement encoding refusal.
    #[error(transparent)]
    Codec(#[from] norito::core::DecodeAttemptError),
    /// The original finite execution pool refused the exact statement backing.
    #[error(transparent)]
    Buffer(#[from] ChargedBufferError),
    /// Original signing refusal, including unavailable local cryptography.
    #[error(transparent)]
    Crypto(#[from] iroha_crypto::Error),
}

/// Only a verified certificate already installed by Strict audit can replace a current
/// genesis reader. The read-only source never chooses the authority of the replay copy.
enum SourceGenesis {
    Signed(SharedSignedBlock),
    Approved(Arc<VerifiedAdoption>),
}

/// A stopped source and its exact terminal original frames, retained until signing ends.
struct StoppedSource {
    kura: Arc<Kura>,
    journals: crate::kura::StoppedReplayJournals,
    budget: AllocationBudget,
    through: usize,
    genesis: SourceGenesis,
    tip: SharedSignedBlock,
}

fn read(
    kura: &Kura,
    budget: &AllocationBudget,
    height: usize,
) -> Result<SharedSignedBlock, FloorRehearsalError> {
    let height =
        NonZeroUsize::new(height).ok_or(FloorRehearsalError::Invalid("zero source height"))?;
    kura.get_block(height, budget)?
        .ok_or(FloorRehearsalError::Invalid(
            "original certified body is absent",
        ))
}

impl StoppedSource {
    fn capture(
        kura: Arc<Kura>,
        copy: &Arc<Kura>,
        budget: AllocationBudget,
    ) -> Result<Self, FloorRehearsalError> {
        if !kura.is_locked_read_only_source() {
            return Err(FloorRehearsalError::Invalid(
                "original source must own the stopped store's read-only root lock",
            ));
        }
        if !copy.is_temporary_staging()
            || copy.emergency_fast_startup_enabled()
            || Arc::ptr_eq(&kura, copy)
            || kura.store_root() == copy.store_root()
        {
            return Err(FloorRehearsalError::Invalid(
                "replay requires a distinct temporary Strict Kura",
            ));
        }
        let through = kura.exact_durable_blocks_count()?;
        let genesis = if let Some(approval) = copy.adoption_handle() {
            // The terminal witness always comes from a genuine current-format successor.
            if u64::try_from(through).map_or(true, |tip| tip <= approval.record().height) {
                return Err(FloorRehearsalError::Invalid(
                    "requested checkpoint requires its actual certified successor",
                ));
            }
            SourceGenesis::Approved(approval)
        } else {
            SourceGenesis::Signed(read(&kura, &budget, 1)?)
        };
        let source = Self {
            journals: kura.retain_stopped_replay_journals()?,
            genesis,
            tip: read(&kura, &budget, through)?,
            kura,
            budget,
            through,
        };
        source.revalidate(copy)?;
        Ok(source)
    }

    fn revalidate(&self, copy: &Kura) -> Result<(), FloorRehearsalError> {
        self.journals.revalidate()?;
        if self.kura.exact_durable_blocks_count()? != self.through
            || copy.exact_durable_blocks_count()? != self.through
            || read(&self.kura, &self.budget, self.through)? != self.tip
            || read(copy, &self.budget, self.through)? != self.tip
        {
            return Err(FloorRehearsalError::Invalid(
                "original stopped source and replay copy no longer name the exact same tip",
            ));
        }
        match &self.genesis {
            SourceGenesis::Signed(genesis) => {
                if copy.verified_adoption().is_some()
                    || read(&self.kura, &self.budget, 1)? != *genesis
                    || read(copy, &self.budget, 1)? != *genesis
                {
                    return Err(FloorRehearsalError::Invalid(
                        "original stopped source and replay copy differ at genesis",
                    ));
                }
            }
            SourceGenesis::Approved(approval) => {
                if copy
                    .verified_adoption()
                    .is_none_or(|held| !std::ptr::eq(held, approval.as_ref()))
                    || self.kura.exact_replay_boundary()? != copy.exact_replay_boundary()?
                {
                    return Err(FloorRehearsalError::Invalid(
                        "replayed adoption authority or stopped journal changed",
                    ));
                }
                // Do not decode a retired layout. Each raw read independently checks the
                // stable slot, durable hash and exact bytes from the original Strict audit.
                let changed = || FloorRehearsalError::Invalid("approved predecessor frame changed");
                for height in [1, approval.record().height] {
                    let hash = approval.ledger_header(height).ok_or_else(changed)?.hash();
                    let index = usize::try_from(height - 1).map_err(|_| changed())?;
                    let expected = approval
                        .facts()
                        .wire_hashes
                        .get(index)
                        .ok_or_else(changed)?;
                    for store in [self.kura.as_ref(), copy] {
                        let mut source =
                            store.native_frame_read(height, hash)?.ok_or_else(changed)?;
                        let bytes = source
                            .read_original(source.wire_len(), &self.budget)?
                            .ok_or_else(changed)?;
                        if Hash::new(bytes.as_slice()) != *expected {
                            return Err(changed());
                        }
                    }
                }
            }
        }
        self.journals.revalidate()?;
        Ok(())
    }
}

/// The exact requested checkpoint decoded from its retained original files.
///
/// Its State stays private; only ordinary H+1 authentication and replay can advance this owner.
/// This is neither a startup-floor statement nor permission to delete history.
pub struct RestoredFloorCheckpoint {
    checkpoints: SnapshotCheckpoints,
    generation: BoundSnapshotGeneration,
    source: StoppedSource,
    floor: StartupFloorV1,
    state: Arc<State>,
}

/// Actual successful H+1 authentication and complete suffix replay of one exact checkpoint.
///
/// No codec, public constructor, clone, mutable State accessor or report conversion exists.
/// Original stopped-store and checkpoint handles remain alive through the consuming signer.
pub struct ReplayedFloorCheckpoint {
    checkpoints: SnapshotCheckpoints,
    generation: BoundSnapshotGeneration,
    source: StoppedSource,
    floor: StartupFloorV1,
    replay: MatchedReplay,
}

impl SnapshotCheckpoints {
    /// Restore exactly `height` from the retained checkpoint store onto an isolated copy.
    ///
    /// `original_stopped` retains the original node store's exclusive read-only lock.
    /// `configuration_source` is a configured template on the distinct temporary Strict copy;
    /// only its installed settings, query handle and original pool are borrowed. The explicit
    /// SORA Nexus configuration and frozen manifest/compliance sources follow ordinary
    /// restored startup.
    /// No World rows are copied from the template, no newest-checkpoint fallback exists, and
    /// no block executes before the returned owner's ordinary complete-State authentication.
    ///
    /// # Errors
    /// Missing/ambiguous exact checkpoint, invalid custody or signature, missing H+1,
    /// mismatched source/copy, or the original restore/resource refusal.
    #[expect(
        clippy::too_many_arguments,
        reason = "each parameter retains an independent original restoration or configuration owner"
    )]
    pub fn restore_exact_for_floor(
        &self,
        height: u64,
        original_stopped: Arc<Kura>,
        configuration_source: &State,
        configured_nexus: &iroha_config::parameters::actual::Nexus,
        lane_manifests: &crate::governance::manifest::LaneManifestRegistryHandle,
        compliance: Option<Arc<crate::compliance::LaneComplianceEngine>>,
        resource_policy: SnapshotResourcePolicy,
    ) -> Result<RestoredFloorCheckpoint, FloorRehearsalError> {
        let copy = configuration_source.kura_handle();
        let budget = configuration_source.ivm_execution_budget();
        let source = StoppedSource::capture(original_stopped, &copy, budget.clone())?;
        if height == 1 {
            // The ordinary native-tip decoder requires actual genesis replay for H1;
            // it cannot grant complete-State restore authority to a genesis snapshot.
            return Err(TryReadError::NativeExecutionReplayRequired.into());
        }
        if height == 0
            || u64::try_from(source.through)
                .ok()
                .is_none_or(|tip| height >= tip)
        {
            return Err(FloorRehearsalError::Invalid(
                "requested checkpoint requires its actual certified successor",
            ));
        }
        let network = match &source.genesis {
            SourceGenesis::Signed(genesis) => {
                iroha_data_model::NetworkId::from_genesis_hash(genesis.hash())
            }
            SourceGenesis::Approved(approval) => {
                if approval.facts().chain_id != *configuration_source.chain_id_ref()
                    || height < approval.record().height
                {
                    return Err(FloorRehearsalError::Invalid(
                        "requested floor differs from its approved predecessor",
                    ));
                }
                approval.record().network
            }
        };
        if network != *configuration_source.network_id_ref() {
            return Err(FloorRehearsalError::Invalid(
                "configured network differs from the original signed genesis",
            ));
        }
        let entries = checkpoint_store::entries(&self.store_dir).map_err(|error| {
            TryReadError::IO(error, checkpoint_store::checkpoints_dir(&self.store_dir))
        })?;
        let mut selected = entries
            .iter()
            .filter(|(candidate, _, _)| *candidate == height);
        let (_, committed_ms, path) = selected.next().ok_or(FloorRehearsalError::Invalid(
            "requested height has no retained checkpoint",
        ))?;
        if selected.next().is_some() {
            return Err(FloorRehearsalError::Invalid(
                "requested height has ambiguous retained checkpoints",
            ));
        }
        let digest_path = path.join(super::super::SNAPSHOT_DIGEST_FILE_NAME);
        let (digest_file, bytes) = super::super::bind_required_snapshot_file(
            &digest_path,
            super::super::SNAPSHOT_DIGEST_MAX_BYTES,
        )?;
        let digest = super::super::parse_snapshot_current_pointer(&bytes, &digest_path)?;
        let generation = bind_snapshot_location_with_mode(
            &self.store_dir,
            self.max_payload_bytes.get() as u64,
            self.merkle_chunk_size,
            false,
            Some(&SnapshotLocation::Checkpoint {
                name: format!("{height}-{committed_ms}"),
                digest,
            }),
        )?;
        super::super::verify_bound_snapshot_file(&digest_file)?;
        let mut outcome = try_read_snapshot_bundle(
            &budget,
            &generation,
            SnapshotRestorePurpose::Startup,
            &copy,
            lane_manifests,
            configured_nexus,
            &configuration_source.query_handle,
            source.through,
            self.merkle_chunk_size,
            resource_policy,
            &self.verification_key,
            configuration_source.chain_id_ref(),
            configuration_source.network_id_ref(),
            &|state| {
                state
                    .install_snapshot_reconciliation_configuration(configuration_source)
                    .map_err(TryReadError::ReconciliationConfiguration)
            },
            #[cfg(feature = "telemetry")]
            crate::telemetry::StateTelemetry::default(),
            &self.read_buffer_budget,
        )?;
        outcome.state.prepare_restored_replay_configuration(
            configured_nexus.clone(),
            lane_manifests,
            compliance,
        )?;
        let state: Arc<State> = Arc::from(outcome.state);
        if state.committed_height() as u64 != height
            || !state.ivm_execution_budget().same_pool(&budget)
            || !Arc::ptr_eq(&state.kura_handle(), &copy)
        {
            return Err(FloorRehearsalError::Invalid(
                "restored checkpoint owner changed",
            ));
        }
        let hash = state
            .latest_block_hash_fast()
            .ok_or(FloorRehearsalError::Invalid(
                "restored checkpoint has no native block hash",
            ))?;
        let floor = StartupFloorV1 {
            network: *state.network_id_ref(),
            height,
            block_hash: *hash.as_ref(),
            // NativeExecutionTipSnapshot::restore reconstructs this time from the
            // authenticated native block or portable prefix header. It is not a
            // timestamp claim decoded from the signed snapshot or its directory.
            committed_ms: state
                .try_view_once()?
                .native_execution_tip()
                .ok_or(FloorRehearsalError::Invalid(
                    "checkpoint lacks authenticated native time",
                ))?
                .creation_time_ms(),
        };
        source.revalidate(&copy)?;
        Ok(RestoredFloorCheckpoint {
            checkpoints: self.clone(),
            generation,
            source,
            floor,
            state,
        })
    }
}

impl RestoredFloorCheckpoint {
    /// Authenticate the exact complete State against H+1 and replay every later certified body.
    ///
    /// This uses the same prepared executor and final cold commitment check as normal startup.
    /// Genesis authority and consensus mode come from the original signed genesis or
    /// the verified, pinned facts about the original genesis at adoption.
    /// Progress is an observation only; it cannot supply a result or authorize a signature.
    ///
    /// # Errors
    /// Original certificate/resource refusal, missing history, divergence, or changed custody.
    pub fn replay(
        self,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<ReplayedFloorCheckpoint, FloorRehearsalError> {
        let Self {
            checkpoints,
            generation,
            source,
            floor,
            state,
        } = self;
        generation.verify_generation_unchanged()?;
        source.revalidate(state.kura())?;
        let (genesis_account, consensus_mode) = match &source.genesis {
            SourceGenesis::Signed(genesis) => {
                let authority = genesis
                    .external_transactions()
                    .next()
                    .ok_or(FloorRehearsalError::Invalid(
                        "original signed genesis has no authority",
                    ))?
                    .authority()
                    .clone();
                let metadata =
                    iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(genesis)
                        .map_err(|error| {
                            crate::execution_attempt::genesis_read_attempt_error(
                                error,
                                |original| original,
                            )
                        })?;
                (authority, metadata.mode.into())
            }
            SourceGenesis::Approved(approval) => {
                let genesis = &approval.facts().genesis;
                (
                    AccountId::new(genesis.authority.clone()),
                    genesis.handshake.mode.into(),
                )
            }
        };
        let source_lanes = state.kura().store_root().join("lanes");
        let replay = replay_check::check_replay_retained(
            ReplayCheckInputs {
                state,
                source_lanes,
                genesis_account,
                consensus_mode,
            },
            progress,
        )?;
        let completed = ReplayedFloorCheckpoint {
            checkpoints,
            generation,
            source,
            floor,
            replay,
        };
        completed.revalidate()?;
        Ok(completed)
    }
}

impl ReplayedFloorCheckpoint {
    /// Check the original snapshot height and the final ratified record before release of a
    /// stopped-node floor statement or acceptance of a received package.
    ///
    /// # Errors
    /// The source, exact checkpoint, approved predecessor or replayed anchor is inconsistent.
    pub fn require_adoption(
        &self,
        configured: Option<&iroha_config::parameters::user::UpgradeCheckpoint>,
    ) -> Result<(), String> {
        self.revalidate().map_err(|error| error.to_string())?;
        crate::state::upgrade_checkpoint::require_restored_adoption(
            self.replay.state(),
            &self.floor.network,
            configured,
            Some(self.floor.height),
        )
    }

    /// Bind an exact, replayed, portable H to the received package, retaining the stopped
    /// source and the original checkpoint files until the receiver finishes signing.
    pub(in crate::snapshot) fn received_generation(
        &self,
        manifest: &crate::snapshot::transfer::CheckpointTransferV1,
        package: &std::path::Path,
    ) -> Result<(&BoundSnapshotGeneration, &AllocationBudget), FloorRehearsalError> {
        use crate::snapshot::direct_snapshot_directory_identity;

        let root = self.revalidate()?;
        let state = self.replay.state();
        if manifest.version != 1
            || manifest.height != self.floor.height
            || manifest.network_id != self.floor.network
            || &manifest.chain_id != state.chain_id_ref()
            || manifest.block_hash.as_ref() != &self.floor.block_hash
            || manifest.snapshot_verification_key != self.checkpoints.verification_key
            || state.kura().checkpoint_prefix_height() != Some(self.floor.height)
            || manifest.height.checked_add(1) != u64::try_from(self.source.through).ok()
            || self.generation.store_dir_identity
                != direct_snapshot_directory_identity(&package.join("snapshots"))?
            || direct_snapshot_directory_identity(&self.source.kura.store_root())?
                != direct_snapshot_directory_identity(&package.join("kura"))?
        {
            return Err(FloorRehearsalError::Invalid(
                "package does not name this replayed portable checkpoint",
            ));
        }
        if root != manifest.published_state_root {
            return Err(FloorRehearsalError::Invalid(
                "package State root differs from its certified successor",
            ));
        }
        Ok((&self.generation, &self.checkpoints.read_buffer_budget))
    }

    /// Borrow the original completed State for the candidate-linked deletion rehearsal.
    /// The retained stopped source and checkpoint must still be unchanged.
    #[cfg(test)]
    pub(crate) fn checked_replayed_state(&self) -> Result<&State, FloorRehearsalError> {
        self.revalidate()?;
        Ok(self.replay.state())
    }

    fn revalidate(&self) -> Result<KeyedStateRoot, FloorRehearsalError> {
        self.generation.verify_generation_unchanged()?;
        let state = self.replay.state();
        self.source.revalidate(state.kura())?;
        if state.committed_height() != self.source.through {
            return Err(FloorRehearsalError::Invalid(
                "replay did not reach the original tip",
            ));
        }
        let view = state.try_view_once()?;
        let history = CertifiedChain::new(&view)?;
        let terminal = history.certified(self.source.through as u64)?;
        if terminal.committed().block() != &self.source.tip
            || view.network_id() != &self.floor.network
        {
            return Err(FloorRehearsalError::Invalid(
                "replayed terminal certificate changed",
            ));
        }
        // The snapshot binds H and its time; H+1 is the complete-State authority. Its
        // parent hash is also available when H's native body is correctly pruned.
        let successor = history.certified(self.floor.height + 1)?;
        let native = successor.committed().block().header();
        if native.prev_block_hash().map(|hash| *hash.as_ref()) != Some(self.floor.block_hash) {
            return Err(FloorRehearsalError::Invalid(
                "checkpoint is not the certified parent",
            ));
        }
        Ok(successor
            .committed()
            .commitment()
            .execution
            .parent_world_state_root)
    }

    pub(crate) fn sign(
        self,
        key: &KeyPair,
    ) -> Result<(StartupFloorV1, SignedStartupFloorAttestationV1), FloorRehearsalError> {
        self.revalidate()?;
        let view = self.replay.state().try_view_once()?;
        if !view
            .commit_topology()
            .iter()
            .any(|peer| peer.public_key() == key.public_key())
        {
            return Err(FloorRehearsalError::Invalid(
                "signer is not in the replayed current committee",
            ));
        }
        drop(view);
        // Same model domains and canonical wire as StartupFloorV1/its statement. Keep
        // original codec and signing failures before the historical model String boundary.
        let floor_id = norito::core::classify_decode_attempt(|| {
            let mut encoded = Ok(());
            let hash = Hash::new_from_writer(|writer| {
                writer.write_all(STARTUP_FLOOR_DOMAIN)?;
                encoded = norito::core::write_canonical_to_writer(&self.floor, writer);
                Ok(())
            })
            .map_err(norito::Error::Io)?;
            encoded?;
            Ok(<[u8; 32]>::from(hash))
        })?;
        let attestation = StartupFloorAttestationV1 {
            floor: floor_id,
            validator: key.public_key().clone(),
        };
        let frame_len =
            norito::core::classify_decode_attempt(|| norito::canonical_frame_len(&attestation))?;
        let length = frame_len
            .checked_add(STARTUP_FLOOR_ATTESTATION_DOMAIN.len())
            .ok_or(FloorRehearsalError::Invalid("statement extent overflow"))?;
        let mut payload = ChargedBuffer::new(length, &self.source.budget)?;
        for _ in 0..length {
            payload.push_reserved(0_u8);
        }
        let (domain, frame) = payload
            .as_mut_slice()
            .split_at_mut(STARTUP_FLOOR_ATTESTATION_DOMAIN.len());
        domain.copy_from_slice(STARTUP_FLOOR_ATTESTATION_DOMAIN);
        norito::core::classify_decode_attempt(|| {
            let mut writer = frame;
            norito::core::write_canonical_to_writer(&attestation, &mut writer)?;
            if !writer.is_empty() {
                return Err(norito::Error::LengthMismatch);
            }
            Ok(())
        })?;
        self.revalidate()?;
        let signature = Signature::try_new(key.private_key(), payload.as_slice())?;
        self.revalidate()?;
        Ok((
            self.floor,
            SignedStartupFloorAttestationV1 {
                attestation,
                signature,
            },
        ))
    }
}

#[cfg(test)]
mod tests;
