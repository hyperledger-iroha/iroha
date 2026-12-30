//! Finite canonical replay into one isolated destination, from original startup inputs.
//!
//! There is no imported State checkpoint, signer, transaction builder or work journal here.
//! The FASTPQ worker retains this continuation and its original source while unavailable.
//! [`check`] replays a copied store the same way for `iroha3d --check-replay`.

pub mod check;

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    kura::Kura,
    state::{IsolatedReplayStateError, LaneLifecycleError, World, WorldConstructionError},
    sumeragi::pq_beacon::ReplaySources,
};
use iroha_config::parameters::actual as config;
use iroha_data_model::Registrable as _;
use iroha_sumeragi::{availability::AvailableBody, message::Qc};
use std::io;

/// Refusal to capture original empty-State replay inputs at actual startup.
#[derive(Debug, thiserror::Error)]
pub enum NativeReplaySeedError {
    /// The original State could not be observed once.
    #[error(transparent)]
    View(#[from] crate::state::StateViewError),
    /// A seed can be captured only before genesis, never from current World state.
    #[error("replay seed requires original pre-genesis State")]
    NotEmpty,
    /// A restored-State seed requires a State restored at a positive height.
    #[error("restored replay seed requires a State restored from a snapshot")]
    NotRestored,
    /// Original public evidence directory ownership changed during startup.
    #[error("cannot retain public PQ beacon sources: {0}")]
    BeaconSource(#[from] io::Error),
}

/// Original pre-genesis input identity and public policy snapshots.
/// Fields are private; no codec, clone or checkpoint importer exists. The node
/// captures this before its first native prepare. No World rows or signing keys
/// are retained. Live source Kura is used only by canonical readers.
pub struct NativeReplaySeed {
    source: Arc<Kura>,
    beacon: Option<ReplaySources>,
    budget: iroha_allocation::AllocationBudget,
    chain: iroha_model_base::chain::ChainId,
    network: iroha_data_model::NetworkId,
    genesis_account: AccountId,
    consensus_mode: ConsensusMode,
    kura_config: config::Kura,
    pipeline: config::Pipeline,
    zk: config::Zk,
    crypto: Arc<config::Crypto>,
    nexus: config::Nexus,
    oracle: config::Oracle,
    fraud: config::FraudMonitoring,
    governance: config::Governance,
    content: config::Content,
    manifests: crate::governance::manifest::LaneManifestRegistryHandle,
    compliance: Option<Arc<crate::compliance::LaneComplianceEngine>>,
}
impl NativeReplaySeed {
    /// Capture only the actual original startup policy and immutable input owner.
    /// Signed genesis is subsequently read from this same Kura and checked against
    /// this exact configured security identity. No current World is copied.
    ///
    /// # Errors
    /// A nonempty/restored State, original State-view refusal or stale public beacon source.
    pub fn capture(
        state: &State,
        kura_config: config::Kura,
        genesis_account: AccountId,
        consensus_mode: ConsensusMode,
    ) -> Result<Self, NativeReplaySeedError> {
        let view = state.try_view_once()?;
        if view.height() != 0
            || view.native_execution_tip().is_some()
            || state.nexus_runtime_restored_from_snapshot()
        {
            return Err(NativeReplaySeedError::NotEmpty);
        }
        drop(view);
        Self::from_state(
            state,
            kura_config,
            genesis_account,
            consensus_mode,
            state.nexus_snapshot(),
            state.lane_manifests.read().clone(),
            state.lane_compliance_engine(),
        )
    }

    /// Capture the original pre-genesis inputs for a State restored from a snapshot (E56).
    ///
    /// Process policies are installed from the same configuration as on a fresh State. The
    /// restored lane catalogs are those of its height, so the caller supplies the configured
    /// pre-genesis Nexus and manifests (`crate::state::pregenesis_lane_policy`) that a fresh
    /// State installs before genesis, which the isolated replay starts from again.
    ///
    /// # Errors
    /// A State not restored at a positive height, original State-view refusal or stale
    /// public beacon source.
    pub fn capture_restored(
        state: &State,
        kura_config: config::Kura,
        genesis_account: AccountId,
        consensus_mode: ConsensusMode,
        nexus: config::Nexus,
        manifests: crate::governance::manifest::LaneManifestRegistryHandle,
        compliance: Option<Arc<crate::compliance::LaneComplianceEngine>>,
    ) -> Result<Self, NativeReplaySeedError> {
        let view = state.try_view_once()?;
        if view.height() == 0 || view.native_execution_tip().is_none() {
            return Err(NativeReplaySeedError::NotRestored);
        }
        drop(view);
        Self::from_state(
            state,
            kura_config,
            genesis_account,
            consensus_mode,
            nexus,
            manifests,
            compliance,
        )
    }

    fn from_state(
        state: &State,
        kura_config: config::Kura,
        genesis_account: AccountId,
        consensus_mode: ConsensusMode,
        nexus: config::Nexus,
        manifests: crate::governance::manifest::LaneManifestRegistryHandle,
        compliance: Option<Arc<crate::compliance::LaneComplianceEngine>>,
    ) -> Result<Self, NativeReplaySeedError> {
        Ok(Self {
            source: state.kura_handle(),
            beacon: ReplaySources::capture(state)?,
            budget: state.ivm_execution_budget(),
            chain: state.chain_id_ref().clone(),
            network: *state.network_id_ref(),
            genesis_account,
            consensus_mode,
            kura_config,
            pipeline: state.installed_pipeline().clone(),
            zk: state.installed_zk().clone(),
            crypto: state.crypto(),
            nexus,
            oracle: state.oracle.clone(),
            fraud: state.fraud_monitoring.clone(),
            governance: state.gov.clone(),
            content: state.content.clone(),
            manifests,
            compliance,
        })
    }

    pub(crate) fn belongs_to(&self, state: &State) -> bool {
        Arc::ptr_eq(&self.source, &state.kura_handle())
            && self.budget.same_pool(&state.ivm_execution_budget())
            && self.chain == *state.chain_id_ref()
            && self.network == *state.network_id_ref()
    }

    // A failed initial bootstrap publishes only into its own disposable Kura.
    // Rebuilding that unfinished local seed cannot change the original source.
    // The budget admits a start and the caller checks it again before the next step.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(crate) fn begin(
        &self,
        target: &super::super::certified_chain::AuthenticatedExecutionBlock,
        deadline: Instant,
    ) -> Result<IsolatedNativeReplay, IsolatedReplayError> {
        check_replay_deadline(deadline)?;
        self.begin_isolated(target, Some(target.committed().height()))
    }

    /// Provider catch-up uses the same execution checks and no FASTPQ transport. Its caller's
    /// budget bounds the steps after this one, so a slow start is still kept for the next call.
    #[expect(
        clippy::result_large_err,
        reason = "Retain the original typed replay refusal."
    )]
    pub(crate) fn begin_provider_archive(
        &self,
        target: &super::super::certified_chain::AuthenticatedExecutionBlock,
    ) -> Result<IsolatedNativeReplay, IsolatedReplayError> {
        self.begin_isolated(target, None)
    }

    /// Reconstruct through signed genesis as one step. No local budget interrupts it: only the
    /// finished replay can be retained, and abandoning it here would repeat the same work forever.
    #[expect(
        clippy::result_large_err,
        reason = "Retain the original typed replay refusal."
    )]
    fn begin_isolated(
        &self,
        target: &super::super::certified_chain::AuthenticatedExecutionBlock,
        fastpq_target: Option<u64>,
    ) -> Result<IsolatedNativeReplay, IsolatedReplayError> {
        // This engine reconstructs from genesis. A store's learned boundary
        // applies to isolated replay too; copying into a fresh Kura cannot erase it.
        // TODO(live_runtime_upgrades.md §7.3): seed isolated replay from an
        // authenticated checkpoint at or above the source's boundary.
        if let Some(boundary) = self.source.history_boundary() {
            return Err(IsolatedReplayError::BelowHistoryBoundary {
                next: GENESIS_HEIGHT,
                boundary: boundary.height,
            });
        }
        let exact_target = ReplayTarget::from_native(target);
        let target = target.committed();
        if target.height() == 0 || target.commitment().schedule.current.network_id != self.network {
            return Err(IsolatedReplayError::Identity(
                "replay target differs from startup network",
            ));
        }
        let _observations = crate::status::isolate_replay_observations();
        let genesis = self
            .source
            .get_block(std::num::NonZeroUsize::MIN, &self.budget)?
            .ok_or(IsolatedReplayError::Identity(
                "original signed genesis is missing",
            ))?;
        if genesis.hash() != self.network.into_genesis_hash() {
            return Err(IsolatedReplayError::Identity(
                "original genesis differs from startup pin",
            ));
        }
        let state = self.initialize_destination(&genesis)?;
        let (events, _) = tokio::sync::broadcast::channel(1);
        let prepared = prepare_genesis(
            PrepareInputs {
                state: Arc::clone(&state),
                events,
                genesis: None,
                genesis_account: self.genesis_account.clone(),
                consensus_mode: self.consensus_mode,
            },
            Some(IsolatedSource {
                lanes: self.source.store_root().join("lanes"),
                fastpq_target,
            }),
        )?;
        let scope = state
            .try_view_once()?
            .native_execution_tip()
            .ok_or(IsolatedReplayError::Identity(
                "replayed genesis omitted native execution",
            ))?
            .root_scope();
        let availability = Arc::new(
            super::super::runtime_availability::NativeGlobalAvailability::new(
                Arc::clone(&state),
                prepared.instance,
                Arc::clone(&prepared.crypto),
            )?,
        );
        let source = KuraBlockStore::new(
            Arc::clone(&self.source),
            prepared.crypto.clone(),
            GENESIS_HEIGHT,
            scope,
            Staging::new(),
            self.budget.clone(),
            availability,
        );
        Ok(IsolatedNativeReplay {
            prepared,
            source,
            source_history: Arc::clone(&self.source),
            pending: None,
            next: GENESIS_HEIGHT + 1,
            scope,
            target: exact_target,
            provider_archive: fastpq_target.is_none(),
        })
    }

    // Release World and State construction temporaries before canonical genesis
    // execution acquires another World block. Keeping both phases in begin stacks
    // their large inline layouts on the ordinary FASTPQ blocking worker.
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the original by-value refusal without uncharged error backing; separate phase frames bound stack use."
    )]
    #[inline(never)]
    fn initialize_destination(
        &self,
        genesis: &iroha_data_model::block::SharedSignedBlock,
    ) -> Result<Arc<State>, IsolatedReplayError> {
        let kura = Kura::new_temporary_with_configured_lane_catalog(
            &self.kura_config,
            &self.nexus.lane_config,
            &self.nexus.configured_lane_catalog,
        )?;
        let account = iroha_data_model::account::Account::new(self.genesis_account.clone())
            .build(&self.genesis_account);
        let domain =
            iroha_data_model::domain::Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone())
                .build(&self.genesis_account);
        let mut world = World::try_with_execution_budget([domain], [account], [], &self.budget)?;
        crate::sns::seed_genesis_alias_bootstrap(
            &mut world,
            genesis,
            &self.nexus.dataspace_catalog,
        )?;
        let query = crate::query::store::LiveQueryStore::from_config(
            config::LiveQueryStore::default(),
            iroha_futures::supervisor::ShutdownSignal::new(),
        )
        .into_inert_handle();
        let mut state = State::try_new_for_isolated_replay(
            self.budget.clone(),
            world,
            kura,
            query,
            self.chain.clone(),
            self.network,
            self.pipeline.clone(),
        )?;
        state.install_node_zk(self.zk.clone())?;
        state.install_crypto_snapshot_for_isolated_replay((*self.crypto).clone());
        state.set_oracle(self.oracle.clone());
        state.install_node_fraud_monitoring(self.fraud.clone());
        state.set_gov(self.governance.clone());
        // The seed copied the installed slot: every limit of it is the protocol value.
        let _ = state.install_node_content(self.content.clone());
        state.install_materialized_lane_manifests_for_catalog(
            &self.manifests,
            &self.nexus.lane_catalog,
            &self.nexus.governance,
        )?;
        state.install_lane_compliance_engine(self.compliance.clone());
        state.prepare_configured_primary_geometry_anchor(&self.nexus.configured_lane_catalog)?;
        state.restore_kura_lane_segments_before_startup_replay()?;
        state.set_nexus_from_config(self.nexus.clone())?;
        if let Some(beacon) = &self.beacon {
            beacon.attach(&state).map_err(Attempt::Rejected)?;
        }
        // Canonical H0 geometry must be authenticated and provisioned while this
        // temporary destination still has no durable blocks. A stored H1 makes
        // missing physical geometry a corruption error, just as on ordinary startup.
        // Only now does the canonical store retain the exact pinned signed genesis;
        // no original source destination is ever opened for writing.
        state.kura().store_block(genesis.clone())?;
        // The public beacon sources are read-only. No live tiered directory,
        // signer, runtime or query route is attached.
        Ok(Arc::new(state))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IsolatedReplayError {
    #[error("isolated replay step deadline expired")]
    Deadline,
    #[error("isolated replay source: {0}")]
    Identity(&'static str),
    /// This reconstruction would execute retired history instead of a certified checkpoint.
    #[error(
        "isolated replay at height {next} would execute at or below runtime history boundary {boundary}"
    )]
    BelowHistoryBoundary {
        /// Next block this isolated reconstruction would execute.
        next: u64,
        /// Highest boundary the original source store already learned.
        boundary: u64,
    },
    #[error(transparent)]
    View(#[from] crate::state::StateViewError),
    #[error(transparent)]
    Read(#[from] Attempt<io::Error>),
    #[error(transparent)]
    Kura(#[from] crate::kura::Error),
    #[error(transparent)]
    KuraRead(#[from] Attempt<crate::kura::Error>),
    #[error(transparent)]
    World(#[from] WorldConstructionError),
    #[error(transparent)]
    State(#[from] IsolatedReplayStateError),
    #[error(transparent)]
    Sns(#[from] crate::sns::SnsError),
    #[error(transparent)]
    Pipeline(#[from] crate::pipeline_validity_policy::PipelineValidityPolicyError),
    #[error(transparent)]
    Zk(#[from] crate::state::ZkConfigInstallError),
    #[error(transparent)]
    Lifecycle(#[from] LaneLifecycleError),
    #[error(transparent)]
    Startup(#[from] NodeError),
    #[error(transparent)]
    Execution(#[from] super::super::driver::traits::PublicationError),
    #[error(transparent)]
    WorldRoot(#[from] crate::state::WorldStateVerificationError),
}

/// Exact completed isolated replay transport, still untrusted by FASTPQ until
/// the original source reader joins the complete tape to its independent target.
pub struct ReplayedNativeTransport {
    kura: Arc<Kura>,
    target: ReplayTarget,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct ReplayTarget {
    height: u64,
    carrier: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
    core: Hash32,
    result: Hash32,
    scope: iroha_data_model::block::consensus::SumeragiRootScope,
}
impl ReplayTarget {
    fn from_native(native: &super::super::certified_chain::AuthenticatedExecutionBlock) -> Self {
        let target = native.committed();
        Self {
            height: target.height(),
            carrier: target.block_hash(),
            core: target.core_hash(),
            result: target.result(),
            scope: target.root_scope(),
        }
    }
}
impl ReplayedNativeTransport {
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(crate) fn into_for(
        self,
        native: &super::super::certified_chain::AuthenticatedExecutionBlock,
    ) -> Result<Arc<Kura>, IsolatedReplayError> {
        if self.target != ReplayTarget::from_native(native) || !self.kura.is_temporary_staging() {
            return Err(IsolatedReplayError::Identity(
                "completed replay transport differs from original target",
            ));
        }
        Ok(self.kura)
    }
}

/// The existing startup executor, retained at one exact next height. Its source
/// `KuraBlockStore` only reads; its prepared owner only publishes into temporary Kura.
pub struct IsolatedNativeReplay {
    prepared: Prepared,
    source: KuraBlockStore,
    source_history: Arc<Kura>,
    pending: Option<(AvailableBody, Qc)>,
    next: u64,
    target: ReplayTarget,
    provider_archive: bool,
    scope: iroha_data_model::block::consensus::SumeragiRootScope,
}
impl IsolatedNativeReplay {
    /// Read the current replay cut. Its archive key must separately authenticate
    /// against the original live State and Kura before any provider publication.
    pub(crate) fn provider_archive_view(&self) -> crate::state::StateQueryView<'_> {
        self.prepared.state.query_view()
    }

    /// A live provider can receive additional certified blocks during catch-up.
    /// FASTPQ transport remains bound to its single original target throughout.
    #[expect(
        clippy::result_large_err,
        reason = "Retain the original typed replay refusal."
    )]
    pub(crate) fn extend_provider_archive(
        &mut self,
        target: &super::super::certified_chain::AuthenticatedExecutionBlock,
    ) -> Result<(), IsolatedReplayError> {
        let updated = ReplayTarget::from_native(target);
        if !self.provider_archive
            || updated.height <= self.target.height
            || updated.scope != self.scope
            || target.committed().commitment().schedule.current.network_id
                != *self.prepared.state.network_id_ref()
        {
            return Err(IsolatedReplayError::Identity(
                "invalid provider archive replay extension",
            ));
        }
        self.target = updated;
        Ok(())
    }

    /// Cooperative finite continuation. The caller retains the original target,
    /// deadline and refusal. No intermediate height is a FASTPQ cursor completion.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(crate) fn advance(
        &mut self,
        target: &super::super::certified_chain::AuthenticatedExecutionBlock,
        deadline: Instant,
        maximum_steps: usize,
    ) -> Result<Option<ReplayedNativeTransport>, IsolatedReplayError> {
        if let Some(boundary) = self.source_history.history_boundary()
            && self.next <= boundary.height
        {
            return Err(IsolatedReplayError::BelowHistoryBoundary {
                next: self.next,
                boundary: boundary.height,
            });
        }
        if ReplayTarget::from_native(target) != self.target {
            return Err(IsolatedReplayError::Identity(
                "replay target changed during continuation",
            ));
        }
        let target = target.committed();
        if maximum_steps == 0
            || maximum_steps > 64
            || target.height() == 0
            || target.root_scope() != self.scope
            || target.commitment().schedule.current.network_id
                != *self.prepared.state.network_id_ref()
            || target.height() < self.next - 1
        {
            return Err(IsolatedReplayError::Identity(
                "target differs from original replay source",
            ));
        }
        for _ in 0..maximum_steps {
            if let Some(boundary) = self.source_history.history_boundary()
                && self.next <= boundary.height
            {
                return Err(IsolatedReplayError::BelowHistoryBoundary {
                    next: self.next,
                    boundary: boundary.height,
                });
            }
            if Instant::now() >= deadline {
                return Err(IsolatedReplayError::Deadline);
            }
            if self.next > target.height() {
                break;
            }
            if self.pending.is_none() {
                self.pending = Some(self.source.committed_body(self.next)?.ok_or(
                    IsolatedReplayError::Identity("committed original replay frame missing"),
                )?);
            }
            let (body, qc) = self.pending.as_ref().expect("original next replay body");
            if self.prepared.executor.prepare_replay(body, qc)? != Some(qc.result) {
                return Err(IsolatedReplayError::Identity(
                    "canonical replay differs from certified result",
                ));
            }
            if Instant::now() >= deadline {
                return Err(IsolatedReplayError::Deadline);
            }
            // Same canonical append and serialized publication as live/native
            // startup. The exact staged executed block, not a copied source, is durable.
            self.prepared.blocks.append(body, qc)?;
            self.prepared.executor.replay(body, qc)?;
            self.next = self
                .next
                .checked_add(1)
                .ok_or(IsolatedReplayError::Identity("replay height exhausted"))?;
            self.pending = None;
        }
        if Instant::now() >= deadline {
            return Err(IsolatedReplayError::Deadline);
        }
        if self.next <= target.height() {
            return Ok(None);
        }
        {
            let view = self.prepared.state.try_view_once()?;
            let tip = view
                .native_execution_tip()
                .ok_or(IsolatedReplayError::Identity(
                    "replay has no applied native result",
                ))?;
            let target_iroha_hash = target.block_hash();
            if tip.height() != target.height()
                || tip.iroha_hash() != target_iroha_hash
                || tip.core_hash() != target.core_hash()
                || tip.result() != target.result()
                || tip.root_scope() != target.root_scope()
                || view.latest_block_hash() != Some(target.block_hash())
            {
                return Err(IsolatedReplayError::Identity(
                    "replayed cut differs from independently authenticated target",
                ));
            }
        }
        self.prepared.state.verify_replayed_state_commitment()?;
        if Instant::now() >= deadline {
            return Err(IsolatedReplayError::Deadline);
        }
        Ok(Some(ReplayedNativeTransport {
            kura: self.prepared.state.kura_handle(),
            target: self.target,
        }))
    }
}

#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
fn check_replay_deadline(deadline: Instant) -> Result<(), IsolatedReplayError> {
    if Instant::now() >= deadline {
        Err(IsolatedReplayError::Deadline)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub fn original_source_fixture_for_test(
    seed_count: usize,
) -> (
    crate::sumeragi::test_chain::CertifiedTestChain,
    Vec<NativeReplaySeed>,
    iroha_data_model::asset::AssetId,
) {
    tests::fixture_with_seeds(seed_count)
}
