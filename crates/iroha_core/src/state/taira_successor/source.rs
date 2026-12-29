//! Open the converted State of the original Taira network at A, its last archived block.
//!
//! The four validators sign three values before the first block of the new release exists: the
//! digest of the predecessor's own snapshot (value 1), the digest of the converted State
//! (value 2) and the root of the State that a node with the approved settings builds from it
//! (value 3). A+1 names value 3 as its parent World root. This module computes value 3 and
//! opens the State on which A+1 is executed. Both run every check of an ordinary restore; only
//! the certified history differs, because no certified successor of A exists yet.
//!
//! Nothing here is part of a node. Every node start still refuses a snapshot at or below A.
//!
//! TODO: delete this file with the feature `taira-cut` after the adoption.

use super::super::{
    AllocationBudget, State, World, WorldReadOnly,
    deserialize::{KuraSeed, SnapshotHistory, StateRestoreError, reservation_refusal},
    native_execution_tip::{
        NativeExecutionTipSnapshot, RestoredCertifiedBlock, RestoredNativeTip, TipRestoreError,
    },
};
use crate::{
    compliance::LaneComplianceEngine,
    governance::manifest::{LaneManifestRegistry, LaneManifestRegistryHandle},
    kura::Kura,
    query::store::LiveQueryStore,
    runtime::lifecycle_activation::{
        self,
        taira_migration::{self, SourceCut},
    },
    smartcontracts::isi::multisig::{TairaReservationCommitment, verify_restored_reservations},
    sumeragi::runtime_availability::history::sccp::SccpHistoryRead,
};
use iroha_config::{kura::InitMode, parameters::actual};
use iroha_crypto::HashOf;
use iroha_data_model::{
    NetworkId,
    account::address::ChainDiscriminantGuard,
    block::BlockHeader,
    sumeragi_finality::{
        KeyedStateRoot, pq::TAIRA_CHAIN_ID_V1, taira_history::TairaSourceAnchorV1,
    },
};
use iroha_futures::supervisor::ShutdownSignal;
use iroha_model_base::chain::ChainId;
use mv::storage::StorageReadOnly as _;
use norito::json;
use sha2::{Digest as _, Sha256};
use std::sync::Arc;

/// Memory for one State that is built only for its root. The importer opens the same file with
/// the same limit. It is no protocol limit.
const ROOT_BYTES: usize = 4 << 30;

/// What binds a converted file to its source. The caller reads none of it from that file.
#[derive(Clone, Copy, Debug)]
pub struct SourcePins {
    /// A, its block and value 1. The receipt of the runtime change must name exactly these.
    pub cut: SourceCut,
    /// Value 2: SHA-256 of the converted file.
    pub converted_sha256: [u8; 32],
    /// The multisig proposals that stay reserved.
    pub reservations: TairaReservationCommitment,
    /// Value 3 from the signed choices. Only the conversion itself, which comes before the
    /// signatures, has none. [`open`] refuses `None`.
    pub published_source: Option<[u8; 32]>,
}

/// Why a converted State is not the source of A+1. The text names the failed check.
#[derive(Debug, thiserror::Error)]
#[error("the converted Taira State is refused: {0}")]
pub struct SourceError(String);

fn refused(error: impl core::fmt::Display) -> SourceError {
    SourceError(error.to_string())
}

/// The settings that a node of this seat installs on a restored State.
///
/// Five of them enter value 3, because the State commits them as policy cells: the oracle, the
/// governance and the Nexus settings, the lane manifests and the lane compliance policies.
#[derive(Clone)]
pub struct SourceConfig {
    /// Decides which address literals of the State and of the policy files are valid.
    chain_discriminant: u16,
    nexus: actual::Nexus,
    oracle: actual::Oracle,
    gov: actual::Governance,
    crypto: actual::Crypto,
    zk: actual::Zk,
    pipeline: actual::Pipeline,
    content: actual::Content,
    fraud_monitoring: actual::FraudMonitoring,
    live_query_store: actual::LiveQueryStore,
    kura: actual::Kura,
}

impl SourceConfig {
    /// Select the settings from the complete configuration of the node. No key is copied.
    #[must_use]
    pub fn from_node(config: &actual::Root) -> Self {
        Self {
            chain_discriminant: *config.common.chain_discriminant.value(),
            nexus: config.nexus.clone(),
            oracle: config.oracle.clone(),
            gov: config.gov.clone(),
            crypto: config.crypto.clone(),
            zk: config.zk.clone(),
            pipeline: config.pipeline.clone(),
            content: config.content.clone(),
            fraud_monitoring: config.fraud_monitoring.clone(),
            live_query_store: config.live_query_store,
            kura: config.kura.clone(),
        }
    }

    /// Scope address decoding to the seat's network. The restored State supplies
    /// its own committed crypto and staking policies.
    fn enter(&self) -> ChainDiscriminantGuard {
        ChainDiscriminantGuard::enter(self.chain_discriminant)
    }

    /// Read the lane policy files once, as a node does before it restores a State.
    fn lane_policies(&self) -> Result<LanePolicies, SourceError> {
        let nexus = &self.nexus;
        let manifests = LaneManifestRegistry::from_config(
            &nexus.configured_lane_catalog,
            &nexus.governance,
            &nexus.registry,
        );
        manifests
            .validate_active_coverage_for_catalog(&nexus.configured_lane_catalog)
            .map_err(refused)?;
        let compliance = if nexus.compliance.enabled {
            let folder = nexus
                .compliance
                .policy_dir
                .as_ref()
                .ok_or_else(|| refused("lane compliance is enabled without a policy folder"))?;
            let engine = LaneComplianceEngine::from_directory(folder, nexus.compliance.audit_only)
                .map_err(refused)?;
            Some(Arc::new(engine))
        } else {
            None
        };
        Ok(LanePolicies {
            manifests: Arc::new(manifests),
            compliance,
        })
    }

    /// Install the two policy cells that need no catalog.
    fn install_policy(&self, state: &mut State) -> Result<(), SourceError> {
        // `set_gov` panics on settings that contradict the State. Report them instead.
        state
            .validate_restored_governance(&self.gov)
            .map_err(refused)?;
        state.set_oracle(self.oracle.clone());
        state.set_gov(self.gov.clone());
        Ok(())
    }

    /// Install the settings that only this process uses. None enters the State root.
    fn install_process_settings(&self, state: &mut State) -> Result<(), SourceError> {
        // The returned names are values that a configuration file cannot hold.
        state
            .install_node_zk(self.zk.clone())
            .map(drop)
            .map_err(refused)?;
        state
            .install_node_pipeline(self.pipeline.clone())
            .map(drop)
            .map_err(refused)?;
        state.set_crypto(self.crypto.clone());
        state.install_node_fraud_monitoring(self.fraud_monitoring.clone());
        drop(state.install_node_content(self.content.clone()));
        Ok(())
    }
}

struct LanePolicies {
    manifests: LaneManifestRegistryHandle,
    compliance: Option<Arc<LaneComplianceEngine>>,
}

impl LanePolicies {
    /// Install the Nexus settings and the lane policies without a block store.
    ///
    /// [`State::prepare_restored_replay_configuration`] installs the same three cells after it
    /// checked and published the lane geometry of the store. [`open`] uses that function, and
    /// compares its root with the value that this one gave.
    fn install_without_store(
        self,
        state: &mut State,
        mut nexus: actual::Nexus,
    ) -> Result<(), SourceError> {
        let restored = state.nexus_snapshot();
        nexus.lane_config = actual::LaneConfig::from_catalog(&restored.lane_catalog);
        nexus.lane_catalog = restored.lane_catalog;
        nexus.dataspace_catalog = restored.dataspace_catalog;
        nexus.autoscale.last_transition_height = restored.autoscale.last_transition_height;
        let nexus = state.nexus_with_committed_catalog(nexus).map_err(refused)?;
        let manifests = state
            .lane_manifests_with_committed_catalog(&self.manifests, &nexus)
            .map_err(refused)?;
        if let Some(engine) = &self.compliance {
            engine
                .validate_active_catalog(&nexus.lane_catalog)
                .map_err(refused)?;
        }
        state
            .install_materialized_lane_manifests_for_catalog(
                &manifests,
                &nexus.lane_catalog,
                &nexus.governance,
            )
            .map_err(refused)?;
        state.install_lane_compliance_engine(self.compliance);
        *state.nexus.get_mut() = nexus;
        Ok(())
    }
}

/// How the receipt of operation 1 is read. Every program of a release knows only the first way.
#[derive(Clone, Copy)]
enum Receipt {
    /// All four validators of the original network signed it.
    Signed,
    /// Nobody signed it. Everything else in it is checked as before. Only a rehearsal has such
    /// a receipt, because it runs before the validators approve anything.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    Unsigned,
}

impl Receipt {
    /// Match the receipt with the pinned cut and with the selected runtime.
    fn verify_source(self, world: &impl WorldReadOnly, cut: &SourceCut) -> Result<(), String> {
        match self {
            Self::Signed => taira_migration::verify_source(world, cut),
            #[cfg(any(test, feature = "iroha-core-tests"))]
            Self::Unsigned => {
                taira_migration::verify_source_with_unsigned_receipt_for_tests(world, cut)
            }
        }
    }

    /// Match the receipt with the closed journal, and the selected runtime with its lineage.
    fn verify_lineage(
        self,
        world: &impl WorldReadOnly,
        archived: &TairaSourceAnchorV1,
    ) -> Result<(), String> {
        let (network, height) = (archived.network_id(), archived.height());
        match self {
            Self::Signed => lifecycle_activation::committed_policy(world, network, height),
            #[cfg(any(test, feature = "iroha-core-tests"))]
            Self::Unsigned => {
                lifecycle_activation::committed_policy_with_unsigned_receipt_for_tests(
                    world, network, height,
                )
            }
        }
        .map(drop)
    }
}

/// The history of the converted State: the audited archive, which ends at A.
struct SourceHistory<'a> {
    pins: &'a SourcePins,
    /// The audited decisions of A-1 and A.
    decisions: [&'a TairaSourceAnchorV1; 2],
    /// Whether the store holds the audited originals of 1 to A.
    stored: bool,
    receipt: Receipt,
}

impl SnapshotHistory for SourceHistory<'_> {
    fn last_archived(&self, _: &Kura) -> Option<u64> {
        Some(self.decisions[1].height())
    }

    fn observes(&self, _: u64) -> bool {
        self.stored
    }

    fn restore_tip(
        &self,
        claim: NativeExecutionTipSnapshot,
        budget: &AllocationBudget,
        chain_id: &ChainId,
        network: &NetworkId,
        hashes: &[HashOf<BlockHeader>],
        kura: &Kura,
        observe: &mut dyn FnMut(RestoredCertifiedBlock<'_>) -> Result<(), TipRestoreError>,
    ) -> Result<RestoredNativeTip, TipRestoreError> {
        let [previous, archived] = self.decisions;
        let holds = |height: u64, hash: HashOf<BlockHeader>| {
            usize::try_from(height)
                .ok()
                .and_then(|height| height.checked_sub(1))
                .and_then(|index| hashes.get(index))
                == Some(&hash)
        };
        if chain_id.as_ref() != TAIRA_CHAIN_ID_V1
            || *network != archived.network_id()
            || u64::try_from(hashes.len()).ok() != Some(archived.height())
            || !holds(1, archived.genesis_hash())
            || !holds(previous.height(), previous.block_hash())
            || !holds(archived.height(), archived.block_hash())
        {
            return Err("the converted State does not end at the audited Taira block".into());
        }
        if self.stored {
            let journal = kura
                .exact_replay_boundary()
                .map_err(|error| error.to_string())?;
            if journal.hashes.get(..) != Some(hashes) {
                return Err("the converted State names other blocks than the store".into());
            }
            NativeExecutionTipSnapshot::observe_source(kura, budget, hashes, archived, observe)?;
        }
        claim.restore_source(budget, self.decisions)
    }

    fn verify_world(
        &self,
        _: &Kura,
        world: &impl WorldReadOnly,
        keyed_state: bool,
        certified: Option<KeyedStateRoot>,
    ) -> Result<(), StateRestoreError> {
        // No certified block binds this State. The signatures over value 3 do.
        if !keyed_state || certified.is_some() {
            return Err(StateRestoreError::NativeExecutionReplayRequired);
        }
        // Both checks must pass. The reservations come first, so that a test can reach them: no
        // test has a signed receipt of the original validators.
        verify_restored_reservations(world, Some(&self.pins.reservations))
            .map_err(reservation_refusal)?;
        let named = self.receipt.verify_source(world, &self.pins.cut);
        named.map_err(|message| {
            json::Error::InvalidField {
                field: "world.smart_contract_state".into(),
                message,
            }
            .into()
        })
    }

    fn keyed_claim(
        &self,
        _: bool,
        _: Option<KeyedStateRoot>,
    ) -> Result<Option<KeyedStateRoot>, StateRestoreError> {
        Ok(None)
    }
}

impl SourcePins {
    /// Compare the file and the audited block A with the pins before anything is decoded.
    fn check(
        &self,
        converted: &[u8],
        [_, archived]: [&TairaSourceAnchorV1; 2],
    ) -> Result<(), SourceError> {
        if <[u8; 32]>::from(Sha256::digest(converted)) != self.converted_sha256 {
            return Err(refused("the file is not the converted State (value 2)"));
        }
        if self.cut.height != archived.height() || &self.cut.block != archived.block_hash().as_ref()
        {
            return Err(refused(
                "the pins name another block than the archive ends at",
            ));
        }
        Ok(())
    }

    /// The same approved settings on the same State give one root on every seat.
    fn check_root(&self, root: KeyedStateRoot) -> Result<KeyedStateRoot, SourceError> {
        match self.published_source {
            Some(signed) if signed != root.0 => Err(refused(format!(
                "its root {root} is not the signed value 3 ({}): a setting of this node, \
                 a lane manifest or a compliance policy differs from the approved one",
                hex::encode(signed)
            ))),
            _ => Ok(root),
        }
    }
}

/// The reader that verifies a report needs a current block after the archive, so nothing can
/// verify a row at A. This also refuses a row that only the undo image holds.
fn refuse_evidence(world: &World) -> Result<(), SourceError> {
    let rows = world.consensus_evidence.snapshot();
    if rows.current().iter().next().is_some() || rows.revert_map().iter().next().is_some() {
        return Err(refused(
            "a consensus evidence row cannot be verified at the end of the archive",
        ));
    }
    Ok(())
}

fn restore(
    converted: &[u8],
    history: &SourceHistory<'_>,
    config: &SourceConfig,
    policies: &LanePolicies,
    kura: Arc<Kura>,
    budget: &AllocationBudget,
) -> Result<Box<State>, SourceError> {
    history.pins.check(converted, history.decisions)?;
    let text = std::str::from_utf8(converted).map_err(refused)?;
    let mut state = KuraSeed {
        execution_budget: budget.clone(),
        kura,
        lane_manifests: Arc::clone(&policies.manifests),
        query_handle: LiveQueryStore::from_config(config.live_query_store, ShutdownSignal::new())
            .into_inert_handle(),
        #[cfg(feature = "telemetry")]
        telemetry: crate::telemetry::StateTelemetry::default(),
    }
    .into_state_with_history(text, &config.nexus, history.stored, history)
    .map_err(refused)?;
    *state.latest_block_header.get_mut() = Some(history.decisions[1].header());
    refuse_evidence(&state.world)?;
    // Compare the runtime change with its closed journal and with the lineage of the selected
    // runtime here, before any seat votes on the root. No block does it: only the endpoint for
    // the lifecycle settings reads this lineage later.
    let lineage = history.receipt;
    lineage
        .verify_lineage(&state.world.view(), history.decisions[1])
        .map_err(refused)?;
    config.install_policy(&mut state)?;
    Ok(state)
}

/// Open the converted file as the complete State at A, on which A+1 is executed.
///
/// `kura` is the private copy that [`Kura::adopt_temporary_at_cut`] opened. Its audited archive
/// supplies the decisions of A-1 and A and every block hash. The committee progress in the
/// World is checked against the whole certified archive, as at a node start, and its SCCP tables
/// against the original execution records. The private copy must therefore contain the folder
/// `native-contexts` of the seat's store. All settings of `config` are installed. Then the root
/// of the complete State is built, compared with the signed value 3, and published as the
/// parent of A+1.
///
/// # Errors
/// Refuses an ordinary block store, pins without value 3, another file, block, chain or
/// receipt, a changed reservation, any consensus evidence row, a runtime change whose closed
/// journal or lineage this release cannot explain at A, a missing execution record,
/// everything that an ordinary restore refuses, settings that contradict the State, and another
/// root than the signed one. A local shortage of memory is reported in the same way: `budget`
/// must hold the whole State.
pub fn open(
    converted: &[u8],
    pins: &SourcePins,
    config: &SourceConfig,
    kura: Arc<Kura>,
    budget: &AllocationBudget,
) -> Result<Box<State>, SourceError> {
    open_with(Receipt::Signed, converted, pins, config, kura, budget)
}

/// [`open`] for a converted file whose receipt nobody signed, as a rehearsal has it.
///
/// The four signatures under the receipt are the only thing that is not checked. Its canonical
/// form, the fixed committee, the named cut, the selected runtime, the closed journal, the old
/// repair and the lineage are checked by the code of [`open`], and so is everything else.
/// [`open`] refuses the same file.
///
/// # Errors
/// Refuses everything that [`open`] refuses, except for missing signatures.
///
/// TODO: delete with this file.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn open_with_unsigned_receipt_for_tests(
    converted: &[u8],
    pins: &SourcePins,
    config: &SourceConfig,
    kura: Arc<Kura>,
    budget: &AllocationBudget,
) -> Result<Box<State>, SourceError> {
    open_with(Receipt::Unsigned, converted, pins, config, kura, budget)
}

fn open_with(
    receipt: Receipt,
    converted: &[u8],
    pins: &SourcePins,
    config: &SourceConfig,
    kura: Arc<Kura>,
    budget: &AllocationBudget,
) -> Result<Box<State>, SourceError> {
    if pins.published_source.is_none() {
        return Err(refused("the signed choices give no root (value 3)"));
    }
    let _network = config.enter();
    let store = Arc::clone(&kura);
    let decisions = store
        .taira_cut_decisions()
        .ok_or_else(|| refused("the block store was not opened at the end of the archive"))?
        .map(Arc::as_ref);
    let history = SourceHistory {
        pins,
        decisions,
        stored: true,
        receipt,
    };
    let policies = config.lane_policies()?;
    let mut state = restore(converted, &history, config, &policies, kura, budget)?;
    SccpHistoryRead::replay_taira_source(&state).map_err(refused)?;
    config.install_process_settings(&mut state)?;
    state
        .prepare_restored_replay_configuration(
            config.nexus.clone(),
            &policies.manifests,
            policies.compliance,
        )
        .map_err(refused)?;
    let root = state
        .publish_taira_source(decisions[1].header())
        .map_err(refused)?;
    pins.check_root(root)?;
    Ok(state)
}

/// Value 3 of a State from [`open`].
///
/// # Errors
/// Refuses a State without a keyed version at its execution tip.
pub fn published_source(state: &State) -> Result<KeyedStateRoot, SourceError> {
    state
        .published_taira_source()
        .ok_or_else(|| refused("the State has no published root"))
}

/// Value 3 without a block store, for the conversion. The State is dropped.
///
/// `decisions` are the audited decisions of A-1 and A. The block hashes between genesis and
/// A-1, the committee progress and the SCCP tables are not compared with the archive here.
/// [`open`] does all three before a vote, and refuses if its root differs from this one.
///
/// # Errors
/// Refuses what [`open`] refuses, except for the three comparisons above and a missing value 3.
pub fn published_source_of(
    converted: &[u8],
    pins: &SourcePins,
    decisions: [&TairaSourceAnchorV1; 2],
    config: &SourceConfig,
) -> Result<KeyedStateRoot, SourceError> {
    published_source_with(Receipt::Signed, converted, pins, decisions, config)
}

/// [`published_source_of`] for a converted file whose receipt nobody signed.
///
/// The signatures are the only difference, as in [`open_with_unsigned_receipt_for_tests`]. The
/// receipt is a row of the State, so a file with another receipt has another value 3.
///
/// # Errors
/// Refuses everything that [`published_source_of`] refuses, except for missing signatures.
///
/// TODO: delete with this file.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn published_source_with_unsigned_receipt_for_tests(
    converted: &[u8],
    pins: &SourcePins,
    decisions: [&TairaSourceAnchorV1; 2],
    config: &SourceConfig,
) -> Result<KeyedStateRoot, SourceError> {
    published_source_with(Receipt::Unsigned, converted, pins, decisions, config)
}

fn published_source_with(
    receipt: Receipt,
    converted: &[u8],
    pins: &SourcePins,
    decisions: [&TairaSourceAnchorV1; 2],
    config: &SourceConfig,
) -> Result<KeyedStateRoot, SourceError> {
    let _network = config.enter();
    let mut settings = config.kura.clone();
    settings.init_mode = InitMode::Strict;
    let empty = Kura::new_temporary_with_configured_lane_catalog(
        &settings,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .map_err(refused)?;
    let budget = AllocationBudget::new(ROOT_BYTES);
    let history = SourceHistory {
        pins,
        decisions,
        stored: false,
        receipt,
    };
    let policies = config.lane_policies()?;
    let mut state = restore(converted, &history, config, &policies, empty, &budget)?;
    policies.install_without_store(&mut state, config.nexus.clone())?;
    let root = state
        .publish_taira_source(decisions[1].header())
        .map_err(refused)?;
    pins.check_root(root)
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
