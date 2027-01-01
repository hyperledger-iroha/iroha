//! `iroha3d --check-replay`: replay a copy of a stopped node's store with this build before it is
//! installed, and report the first block whose certified execution result this build does not
//! reproduce (`specs/live_runtime_upgrades.md` §9.2).
//!
//! The store is opened as `--check-storage` opens it (emergency-Fast Kura: the store-root lock,
//! the durable commit marker and read-only journals) and is never written. Signed genesis is
//! authenticated against the configured trust anchor first. Taira uses its separately staged
//! original genesis and archived prefix and permits only a current snapshot with a certified
//! successor. The whole store is copied into a temporary directory. Its Strict durable height
//! and tip hash must match the locked source before replay. On the copy the State is restored
//! as at Strict startup from the newest authenticated snapshot
//! (the snapshot directory is only read), or empty to re-execute signed genesis, and never below
//! the configured upgrade checkpoint. Every later block is re-executed and its execution result
//! compared with the stored certificate ([`iroha_core::sumeragi::node::replay_check`]). The
//! tiered-state backend stays detached and runtime-provider credentials are never opened.
//! For signed NPoS PqV1 epochs the PQ launcher also reads bounded public ceremony
//! frames from its stopped validator's home. It never opens beacon custody or publishes.
//! Ordinary configuration parsing still reads its configured node key files; replay uses only
//! their public identities. Progress goes to standard error; standard output ends with the
//! one-line JSON report. A matched nonempty replay also observes the unchanged native SoraFS
//! activation inventory on its final State; this optional diagnostic never changes the replay
//! verdict and grants no qualification, governance approval or activation authority.
//! The ordinary CLI emits a typed incompatibility when an authenticated boundary rules
//! out required genesis replay or a matched Taira selection requires an absent definition.
//! Both cases still exit unsuccessfully.

use super::*;
use iroha_allocation::AllocationBudget;
use iroha_core::{
    state::upgrade_checkpoint::UpgradeCheckpointV1,
    sumeragi::node::replay_check::{
        self, ReplayCheckInputs, ReplayCheckOutcome, ReplayCheckReport, ReplayCheckStart,
    },
};
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::num::NonZeroUsize;

pub(crate) mod fee_evidence_export;
pub(crate) mod stock_row;
mod taira_compatibility;
mod taira_readback;
pub use taira_compatibility::TairaReplayCompatibilityV1;
mod suffix_inventory;
mod taira_checkpoint_export;
pub use suffix_inventory::KagemushaSuffixRowInventoryV1;
mod sorafs_authority_inspect;
pub use sorafs_authority_inspect::run_sorafs_authority_inspection;
mod ironwood_replay_export;
pub use ironwood_replay_export::run_ironwood_replay_export;
mod world_payout_export;
pub use world_payout_export::run_world_payout_export;
mod runtime_checkpoint_receive;
pub(crate) use runtime_checkpoint_receive::run_runtime_checkpoint_receive;
mod runtime_floor_attestation;
pub(crate) use runtime_floor_attestation::run_runtime_floor_attestation;

/// `start.source` of a replay that re-executed signed genesis first.
pub const START_GENESIS: &str = "genesis";
/// `start.source` of a replay that started from an authenticated snapshot.
pub const START_SNAPSHOT: &str = "snapshot";
/// `start.source` when nothing could be replayed: an empty store, or no signed genesis.
pub const START_NONE: &str = "none";
/// `outcome` when every replayed block reproduced its certified result.
pub const OUTCOME_MATCHED: &str = "matched";
/// `outcome` when a block's replayed result differs from its certificate.
pub const OUTCOME_DIVERGED: &str = "diverged";
/// `outcome` when the store no longer holds a block body the replay needs.
pub const OUTCOME_MISSING_HISTORY: &str = "missing_history";
/// `outcome` when the store holds no blocks: nothing was replayed, so nothing is qualified.
pub const OUTCOME_EMPTY: &str = "empty";

/// Blocks between progress lines on standard error.
const PROGRESS_INTERVAL: u64 = 128;
/// Copied bytes between progress lines on standard error.
const COPY_PROGRESS_BYTES: u64 = 1 << 30;

/// Where the replay started.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ReplayStartV1 {
    /// Height of the State the replay started from (0 before signed genesis).
    pub height: u64,
    /// [`START_GENESIS`], [`START_SNAPSHOT`] or [`START_NONE`].
    pub source: String,
}

/// The first block whose replayed execution result differs from its certificate.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ReplayDivergenceV1 {
    /// Height of the block.
    pub height: u64,
    /// The first differing commitment component, such as `world_state_root`.
    pub component: String,
    /// The value the stored certificate commits to (hashes in lowercase hex).
    pub expected: String,
    /// The value this build produced.
    pub actual: String,
    /// Every differing component, in report order.
    pub differing_components: Vec<String>,
}

/// Observation of the exact native SoraFS activation inventory at a matched replay cut.
///
/// This diagnostic grants no governance approval, qualification or activation authority.
/// A clear inventory is only one existing activation precondition, observed on this copy.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ReplaySorafsAuthorityInventoryV1 {
    /// Height of the same final State view used for the inventory scan.
    pub height: u64,
    /// Exact current selection identity as lowercase hexadecimal.
    pub selection_id: String,
    /// Whether the unchanged native activation-inventory validator returned success.
    pub inventory_clear: bool,
    /// Original native validator failure, or `None` when the inventory is clear.
    pub failure_reason: Option<String>,
}

/// Observe only a complete match, using one stable view of the original replay State.
/// Local inability to obtain that view or identity leaves the diagnostic unavailable;
/// it must never change the already-completed replay outcome or its exit semantics.
fn inventory_after_matched_replay(
    tip_height: u64,
    report: &ReplayCheckReport,
    state: &State,
) -> Result<Option<ReplaySorafsAuthorityInventoryV1>, String> {
    if !matches!(report.outcome, ReplayCheckOutcome::Matched) || tip_height == 0 {
        return Ok(None);
    }
    let view = state.try_view_once().map_err(|error| error.to_string())?;
    let height = u64::try_from(view.height()).map_err(|error| error.to_string())?;
    if height != report.replayed_to || height != tip_height {
        return Err("matched replay and final State do not name the same durable tip".into());
    }
    let selection_id = view
        .world()
        .runtime_selection()
        .id()
        .map_err(|error| error.to_string())?;
    let failure_reason =
        iroha_core::runtime::validate_sorafs_authority_activation_inventory(view.world()).err();
    Ok(Some(ReplaySorafsAuthorityInventoryV1 {
        height,
        selection_id: hex::encode(selection_id.0),
        inventory_clear: failure_reason.is_none(),
        failure_reason,
    }))
}

/// Result printed by `iroha3d --check-replay`.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ReplayCheckReportV1 {
    /// Durable committed height of the store.
    pub tip_height: u64,
    /// Where the replay started.
    pub start: ReplayStartV1,
    /// Height of the State after the last block this build reproduced; the start height when it
    /// reproduced none.
    pub replayed_to: u64,
    /// [`OUTCOME_MATCHED`], [`OUTCOME_DIVERGED`], [`OUTCOME_MISSING_HISTORY`] or
    /// [`OUTCOME_EMPTY`].
    pub outcome: String,
    /// The first divergence, when `outcome` is [`OUTCOME_DIVERGED`].
    pub divergence: Option<ReplayDivergenceV1>,
    /// The first height without a stored body, when `outcome` is [`OUTCOME_MISSING_HISTORY`].
    pub missing_height: Option<u64>,
    /// Count/hash-only held-suffix inventory of the fully authenticated final State.
    /// Absent unless every retained block was reproduced through the durable tip.
    pub kagemusha_suffix_rows: Option<KagemushaSuffixRowInventoryV1>,
    /// Optional native inventory observation from the same final State, only after a matched
    /// nonempty replay. This grants no qualification, governance approval or activation authority.
    pub sorafs_authority_inventory: Option<ReplaySorafsAuthorityInventoryV1>,
    /// Offline prepared identity and restored policy, only on a successful
    /// Taira CLI replay. Absence is never an affirmative compatibility result.
    #[norito(default, skip_serializing_if = "Option::is_none")]
    pub taira_replay_compatibility: Option<TairaReplayCompatibilityV1>,
}

impl ReplayCheckReportV1 {
    /// Whether every replayed block reproduced its certified result.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.outcome == OUTCOME_MATCHED
    }

    /// The report of a check that replayed nothing: the store lacks the history the replay needs
    /// to start (`missing_height`), or holds no blocks at all. Neither qualifies the build.
    fn unstarted(tip_height: u64, missing_height: Option<u64>) -> Self {
        Self {
            tip_height,
            start: ReplayStartV1 {
                height: 0,
                source: START_NONE.to_owned(),
            },
            replayed_to: 0,
            outcome: if missing_height.is_some() {
                OUTCOME_MISSING_HISTORY
            } else {
                OUTCOME_EMPTY
            }
            .to_owned(),
            divergence: None,
            missing_height,
            kagemusha_suffix_rows: None,
            sorafs_authority_inventory: None,
            taira_replay_compatibility: None,
        }
    }

    /// Project the core verdict onto the report format.
    fn from_core(tip_height: u64, report: &ReplayCheckReport) -> Self {
        let (outcome, divergence, missing_height) = match &report.outcome {
            ReplayCheckOutcome::Matched => (OUTCOME_MATCHED, None, None),
            ReplayCheckOutcome::Diverged(divergence) => (
                OUTCOME_DIVERGED,
                Some(ReplayDivergenceV1 {
                    height: divergence.height,
                    component: divergence.first.component.name().to_owned(),
                    expected: divergence.first.expected.clone(),
                    actual: divergence.first.actual.clone(),
                    differing_components: divergence
                        .components
                        .iter()
                        .map(|component| component.name().to_owned())
                        .collect(),
                }),
                None,
            ),
            ReplayCheckOutcome::MissingHistory { height } => {
                (OUTCOME_MISSING_HISTORY, None, Some(*height))
            }
        };
        Self {
            tip_height,
            start: ReplayStartV1 {
                height: report.start.height(),
                source: match report.start {
                    ReplayCheckStart::Genesis => START_GENESIS,
                    ReplayCheckStart::Snapshot(_) => START_SNAPSHOT,
                }
                .to_owned(),
            },
            replayed_to: report.replayed_to,
            outcome: outcome.to_owned(),
            divergence,
            missing_height,
            kagemusha_suffix_rows: None,
            sorafs_authority_inventory: None,
            taira_replay_compatibility: None,
        }
    }

    /// One sentence explaining a failed check.
    fn failure_summary(&self) -> String {
        match (&self.divergence, self.missing_height) {
            (Some(divergence), _) => format!(
                "block {} does not reproduce its certified result: {} is {} with this build, the certificate commits to {}",
                divergence.height, divergence.component, divergence.actual, divergence.expected
            ),
            (None, Some(height)) => format!(
                "the store holds no body at height {height}; blocks up to height {} reproduce their certified results",
                self.replayed_to
            ),
            (None, None) if self.outcome == OUTCOME_EMPTY => {
                "the store holds no blocks, so nothing was replayed; check the configured Kura store directory".to_owned()
            }
            (None, None) => format!("replay check outcome `{}`", self.outcome),
        }
    }
}

fn failure(message: impl Into<String>) -> Report<MainError> {
    Report::new(MainError::CheckReplay).attach(message.into())
}

/// A specific conflict with authenticated history. Missing inputs, local failures and
/// snapshot corruption never produce this diagnostic.
#[derive(Debug, JsonSerialize)]
struct ReplayHistoryConflict {
    outcome: String,
    reason: String,
    network_id: NetworkId,
    tip_height: u64,
    tip_hash: String,
    boundary_height: u64,
    boundary_hash: String,
    #[norito(skip_serializing_if = "Option::is_none")]
    selection_id: Option<String>,
    #[norito(skip_serializing_if = "Option::is_none")]
    missing_definition: Option<String>,
}

fn replay_history_conflict(
    error: &TryReadSnapshotError,
    copy: &Kura,
    network_id: NetworkId,
    checkpoint: UpgradeCheckpointV1,
    tip_height: u64,
) -> Option<ReplayHistoryConflict> {
    // A genesis-only snapshot also requires replay. Its absence of a later signed
    // generation says nothing about this release. The native selector excludes
    // all snapshots below the configured or durable history boundary.
    if !matches!(error, TryReadSnapshotError::NativeExecutionReplayRequired)
        || checkpoint.height <= 1
        || checkpoint.height >= tip_height
        || copy.get_durable_block_hash(NonZeroUsize::MIN)? != network_id.into_genesis_hash()
        || copy
            .get_durable_block_hash(NonZeroUsize::new(usize::try_from(checkpoint.height).ok()?)?)?
            != checkpoint.block_hash
    {
        return None;
    }
    let tip_hash =
        copy.get_durable_block_hash(NonZeroUsize::new(usize::try_from(tip_height).ok()?)?)?;
    Some(ReplayHistoryConflict {
        outcome: "incompatible".into(),
        reason: "history_boundary_requires_genesis_replay".into(),
        network_id,
        tip_height,
        tip_hash: crate::compatibility_probe::hex_hash(tip_hash),
        boundary_height: checkpoint.height,
        boundary_hash: crate::compatibility_probe::hex_hash(checkpoint.block_hash),
        selection_id: None,
        missing_definition: None,
    })
}

/// Replay a copy of the stopped node's store with this build (see the module documentation).
///
/// # Errors
///
/// [`MainError::CheckReplay`] when the store cannot be opened or read, signed genesis fails its
/// trust anchor, the replay State cannot be built, or a block fails to replay for a reason other
/// than a different result. A different result or missing history is reported, not an error.
pub fn check_replay(config: &Config) -> ReportResult<ReplayCheckReportV1, MainError> {
    check_replay_then(config, |_| Ok(()))
}

// TODO: portable prefixes omit the approved predecessor and its first successor bodies.
// Keep transfer closed until those decisions can be authenticated from the prefix and the
// receiver can independently provision its certificate before replay and future restarts.
fn require_portable_history(config: &Config) -> ReportResult<(), MainError> {
    let network = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    if config
        .snapshot
        .upgrade_checkpoint
        .checkpoint_for(&network)
        .map_err(failure)?
        .is_some_and(|checkpoint| checkpoint.adoption_record.is_some())
    {
        return Err(failure(
            "portable checkpoints cannot authenticate a pinned adoption from the transferred prefix",
        ));
    }
    Ok(())
}

/// Export a retained checkpoint from the exact matched offline replay into a fresh store pair.
///
/// # Errors
/// Replay, retained checkpoint validation, original prefix acquisition or private output fails.
/// No validator key signs the package; joining nodes must authenticate its complete State.
pub fn run_runtime_checkpoint_export(
    config: &Config,
    height: u64,
    output: &Path,
    config_path: Option<&Path>,
) -> ReportResult<(), MainError> {
    require_portable_history(config)?;
    let output = sorafs_authority_inspect::output_destination(config, output, config_path)
        .map_err(failure)?;
    let mut exported = None;
    let report = check_replay_with_owner(config, |_matched, state| {
        let output = sorafs_authority_inspect::output_destination(config, &output, config_path)
            .map_err(failure)?;
        let verification_key = config
            .snapshot
            .verification_public_key
            .as_ref()
            .unwrap_or_else(|| config.common.key_pair.public_key());
        exported = Some(
            iroha_core::snapshot::transfer::export_checkpoint(
                Arc::clone(state),
                &config.snapshot,
                &config.kura,
                verification_key,
                height,
                &output,
            )
            .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?,
        );
        Ok(())
    })?;
    if !report.is_ok() {
        return Err(failure(report.failure_summary()));
    }
    let manifest =
        exported.ok_or_else(|| failure("checkpoint export requires nonempty matched replay"))?;
    println!(
        "{}",
        norito::json::to_json(&manifest).map_err(|error| failure(error.to_string()))?
    );
    Ok(())
}

/// Keep the authenticated temporary State alive for a finite nonpublishing continuation.
/// The ordinary replay report and restore/replay corridor are unchanged.
fn check_replay_then(
    config: &Config,
    on_matched: impl FnOnce(&State) -> ReportResult<(), MainError>,
) -> ReportResult<ReplayCheckReportV1, MainError> {
    check_replay_with_matched(config, |matched| on_matched(matched.state))
}

/// A borrowed continuation of the actual replay, never reconstructed from a report DTO.
/// Its State and copied Kura remain owned by `check_replay_with_matched` until it returns.
struct MatchedReplay<'a> {
    state: &'a State,
    report: &'a ReplayCheckReport,
    tip_height: u64,
    genesis_hash: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
}

fn check_replay_with_matched(
    config: &Config,
    on_matched: impl FnOnce(MatchedReplay<'_>) -> ReportResult<(), MainError>,
) -> ReportResult<ReplayCheckReportV1, MainError> {
    check_replay_with_owner(config, |matched, _state| on_matched(matched))
}

fn check_replay_with_owner(
    config: &Config,
    on_matched: impl FnOnce(MatchedReplay<'_>, &Arc<State>) -> ReportResult<(), MainError>,
) -> ReportResult<ReplayCheckReportV1, MainError> {
    check_replay_observed(config, false, |_, _| {}, on_matched)
}

/// Strict recovery on a temporary copy may discover missing history. Never
/// report a replay of a shorter or substituted chain as the stopped store's.
fn require_copied_tip(
    copy: &Kura,
    height: NonZeroUsize,
    hash: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
) -> ReportResult<(), MainError> {
    let copied = copy
        .exact_durable_blocks_count()
        .map_err(|error| failure(format!("cannot read the copy's durable height: {error}")))?;
    if copied != height.get() || copy.get_durable_block_hash(height) != Some(hash) {
        return Err(failure(format!(
            "strict replay copy at height {copied} differs from the original durable tip at height {height}"
        )));
    }
    Ok(())
}

// Do not initialize the live publisher. Its commissioning path creates
// directories and opens local custody, neither of which belongs in a check.
fn attach_public_beacon_frames(state: &State) -> std::io::Result<()> {
    let root = iroha_fs::OwnerDirectory::open(std::env::current_dir()?)?
        .open_private_child("pq-finality")?;
    state.attach_pq_beacon_replay(
        root.open_child("beacon-inbox")?,
        root.open_child("beacon-committed")?,
    )
}

/// Resolve the same predecessor archive for storage inspection and isolated replay.
/// No certificate or commissioned archive failure can select current genesis.
pub(super) fn commissioned_history(
    config: &Config,
) -> ReportResult<Option<iroha_core::kura::PredecessorHistory>, MainError> {
    let network = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    if network.as_bytes() != &iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1 {
        let configured = config
            .snapshot
            .upgrade_checkpoint
            .checkpoint_for(&network)
            .map_err(failure)?;
        return configured
            .as_ref()
            .map(|checkpoint| {
                startup_preparation::authenticate_adoption(
                    config,
                    checkpoint,
                    config.genesis.file.is_some(),
                )
                .map(|a| iroha_core::kura::PredecessorHistory::Approved(Box::new(a)))
                .map_err(failure)
            })
            .transpose();
    }
    if config.genesis.file.is_some()
        || config.kura.init_mode != InitMode::Strict
        || !snapshot_mode_allows_restore(config.snapshot.mode)
    {
        return Err(failure(
            "Taira requires strict snapshot restore without a replacement genesis",
        ));
    }
    let checkpoint = config
        .snapshot
        .upgrade_checkpoint
        .checkpoint_for(&network)
        .map_err(failure)?
        .ok_or_else(|| failure("Taira requires its original foundation checkpoint"))?;
    let trust = ResolvedGenesisTrustAnchor::resolve(
        &config.genesis.public_key,
        config.genesis.expected_hash,
        None,
    )
    .change_context(MainError::CheckReplay)?;
    startup_preparation::authenticate_taira_startup(
        config,
        &trust,
        UpgradeCheckpointV1::from_config(&checkpoint),
    )
    .map(|a| Some(iroha_core::kura::PredecessorHistory::Taira(Box::new(a))))
    .change_context(MainError::CheckReplay)
}

// A point-in-time observer may detach bounded evidence on the temporary
// State. No evidence is released until the entire ordinary replay succeeds.
fn check_replay_observed(
    config: &Config,
    pq_launcher: bool,
    observe: impl FnMut(&State, u64),
    on_matched: impl FnOnce(MatchedReplay<'_>, &Arc<State>) -> ReportResult<(), MainError>,
) -> ReportResult<ReplayCheckReportV1, MainError> {
    check_replay_diagnostic(config, pq_launcher, None, observe, on_matched)
}

fn check_replay_diagnostic(
    config: &Config,
    pq_launcher: bool,
    diagnostic: Option<iroha_core::release_identity::CompiledBuildMetadata>,
    mut observe: impl FnMut(&State, u64),
    on_matched: impl FnOnce(MatchedReplay<'_>, &Arc<State>) -> ReportResult<(), MainError>,
) -> ReportResult<ReplayCheckReportV1, MainError> {
    let store_root = config.kura.store_dir.resolve_relative_path();
    match std::fs::symlink_metadata(&store_root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReplayCheckReportV1::unstarted(0, None));
        }
        Err(error) => {
            return Err(failure(format!(
                "cannot inspect Kura store {}: {error}",
                store_root.display()
            )));
        }
        Ok(_) => {}
    }
    let source = open_store_read_only(config)?;
    let tip = source
        .exact_durable_blocks_count()
        .map_err(|error| failure(format!("cannot read the durable Kura height: {error}")))?;
    let tip_height = u64::try_from(tip).map_err(|error| failure(error.to_string()))?;
    let Some(tip_index) = NonZeroUsize::new(tip) else {
        return Ok(ReplayCheckReportV1::unstarted(0, None));
    };
    let tip_hash = source
        .get_durable_block_hash(tip_index)
        .ok_or_else(|| failure("cannot read the original durable tip hash"))?;
    // One pool for the copy, the snapshot restore and the replay State, as at startup.
    let budget = AllocationBudget::new(config.pipeline.ivm_execution_max_bytes);
    let history = commissioned_history(config)?;
    let network_id = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    let configured = config
        .snapshot
        .upgrade_checkpoint
        .checkpoint_for(&network_id)
        .map_err(failure)?;
    use iroha_core::kura::PredecessorHistory;
    let (stored_genesis, consensus_mode, context) =
        if let Some(PredecessorHistory::Approved(approved)) = &history {
            let metadata = approved.facts().genesis.handshake;
            (None, metadata.mode.into(), metadata.sumeragi_context)
        } else if let Some(PredecessorHistory::Taira(archive)) = &history {
            let metadata = archive
                .origin()
                .handshake()
                .map_err(|error| failure(error.to_string()))?;
            (
                None,
                iroha_data_model::block::consensus::ConsensusMode::Npos,
                metadata.sumeragi_context,
            )
        } else {
            let Some(genesis) = source
                .get_block(NonZeroUsize::MIN, &budget)
                .map_err(|error| failure(format!("cannot read signed genesis: {error}")))?
            else {
                return Ok(ReplayCheckReportV1::unstarted(tip_height, Some(1)));
            };
            ResolvedGenesisTrustAnchor::resolve(
                &config.genesis.public_key,
                config.genesis.expected_hash,
                None,
            )
            .and_then(|anchor| anchor.verify(&genesis))
            .change_context(MainError::CheckReplay)?;
            require_authenticated_genesis_crypto_implementations(
                &genesis,
                &config.genesis.public_key,
            )
            .change_context(MainError::CheckReplay)?;
            let (mode, context) = signed_genesis_context_metadata(&genesis).map_err(failure)?;
            (Some(genesis), mode, context)
        };
    startup_root_topology::validate(&config.nexus, consensus_mode, context.root_scope)
        .map_err(failure)?;
    let lane_manifests = freeze_lane_manifests_for_startup_replay(&config.nexus)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))
        .attach("lane manifest registry is not ready")?;
    eprintln!(
        "check-replay: copying the store {} ({tip_height} blocks) into the system temporary directory",
        store_root.display()
    );
    let started = Instant::now();
    let mut reported = 0;
    let copy = replay_check::copy_store_with_history(
        &source,
        &config.kura,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
        history,
        &mut |bytes| {
            if bytes >= reported + COPY_PROGRESS_BYTES {
                reported = bytes;
                eprintln!(
                    "check-replay: copied {} MiB ({} s)",
                    bytes >> 20,
                    started.elapsed().as_secs()
                );
            }
        },
    )
    .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    require_copied_tip(&copy, tip_index, tip_hash)?;
    // Further Kura reads use the copy. Release the original store's lock.
    drop(source);
    eprintln!(
        "check-replay: copied the store into {} ({} s)",
        copy.store_root().display(),
        started.elapsed().as_secs()
    );
    if stored_genesis.is_none()
        && copy.taira_origin().is_none()
        && copy.verified_adoption().is_none()
    {
        return Err(failure("copy lost its original archive authority"));
    }
    let (mut state, from_snapshot) = match restore_snapshot(
        config,
        &copy,
        &budget,
        &lane_manifests,
        network_id,
        tip,
    ) {
        Ok(state) => (state, true),
        Err(error) => {
            if let Some(checkpoint) = copy.history_boundary() {
                let conflict =
                    replay_history_conflict(&error, &copy, network_id, checkpoint, tip_height);
                let report = Report::new(error).change_context(MainError::CheckReplay).attach(format!(
                        "blocks up to the runtime history boundary at height {} are never re-executed; replay needs an authenticated snapshot at or above the boundary",
                        checkpoint.height
                    ));
                return Err(match conflict {
                    Some(conflict) => report.attach_opaque(conflict),
                    None => report,
                });
            }
            if !snapshot_failure_allows_empty_state_fallback(&error, false) {
                return Err(Report::new(error)
                    .change_context(MainError::CheckReplay)
                    .attach("the newest snapshot cannot be restored"));
            }
            if !matches!(error, TryReadSnapshotError::NotFound) {
                eprintln!(
                    "check-replay: no usable snapshot ({error}); replaying from signed genesis"
                );
            }
            (
                empty_state(
                    config,
                    &copy,
                    &budget,
                    stored_genesis
                        .as_deref()
                        .ok_or_else(|| failure("Taira replay requires a current snapshot"))?,
                    network_id,
                )?,
                false,
            )
        }
    };
    iroha_core::state::upgrade_checkpoint::require_restored_adoption(
        &state,
        &network_id,
        configured.as_ref(),
        from_snapshot
            .then_some(state.committed_height())
            .and_then(|height| u64::try_from(height).ok()),
    )
    .map_err(failure)?;
    configure_state(&mut state, config, from_snapshot, &lane_manifests)?;
    let state: Arc<State> = Arc::from(state);
    if pq_launcher
        && consensus_mode == iroha_data_model::block::consensus::ConsensusMode::Npos
        && context.root_scope == iroha_data_model::block::consensus::SumeragiRootScope::Global
        && network_id.as_bytes() != &iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1
    {
        let beacon = if let Some(approval) = copy.verified_adoption() {
            approval
                .certified_result()
                .commitment()
                .schedule
                .current
                .authorization
                .beacon
        } else {
            let genesis = stored_genesis
                .as_deref()
                .ok_or_else(|| failure("missing signed genesis"))?;
            iroha_data_model::sumeragi_finality::authenticated_genesis(genesis)
                .map_err(|error| failure(error.to_string()))?
                .into_parts()
                .0
                .authorization
                .beacon
        };
        if beacon == iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1::PqV1 {
            attach_public_beacon_frames(&state).change_context(MainError::CheckReplay)?;
        }
    }
    match state.committed_height() {
        0 => eprintln!("check-replay: re-executing signed genesis"),
        height => eprintln!("check-replay: starting from the snapshot at height {height}"),
    }
    let started = Instant::now();
    let (core_report, prepared) = replay_check::check_replay_with_identity(
        ReplayCheckInputs {
            state: Arc::clone(&state),
            source_lanes: copy.store_root().join("lanes"),
            genesis_account: AccountId::new(config.genesis.public_key.clone()),
            consensus_mode,
        },
        &mut |height, stored| {
            observe(&state, height);
            if height.is_multiple_of(PROGRESS_INTERVAL) || height == stored {
                eprintln!(
                    "check-replay: replayed {height}/{stored} blocks ({} s)",
                    started.elapsed().as_secs()
                );
            }
        },
    )
    .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    let authority_inventory = inventory_after_matched_replay(tip_height, &core_report, &state);
    let mut report = ReplayCheckReportV1::from_core(tip_height, &core_report);
    match authority_inventory {
        Ok(observation) => report.sorafs_authority_inventory = observation,
        Err(reason) => {
            eprintln!("check-replay: SoraFS inventory observation unavailable: {reason}")
        }
    }
    if report.is_ok() && report.replayed_to == tip_height {
        iroha_core::state::upgrade_checkpoint::require_replayed_anchor(
            &state,
            &network_id,
            configured.as_ref(),
        )
        .map_err(failure)?;
        report.kagemusha_suffix_rows = Some(suffix_inventory::capture(&state, tip_height)?);
        if let Some(build) = diagnostic {
            report.taira_replay_compatibility = Some(taira_compatibility::capture(
                config,
                build,
                &state,
                &core_report,
                tip_height,
                prepared,
            )?);
        }
        on_matched(
            MatchedReplay {
                state: &state,
                report: &core_report,
                tip_height,
                genesis_hash: config.genesis.expected_hash,
            },
            &state,
        )?;
    }
    Ok(report)
}

/// Replay evidence plus one discarded signed repair transaction execution.
#[derive(Debug, JsonSerialize)]
struct RepairRehearsalReportV1 {
    replay: ReplayCheckReportV1,
    rehearsal: Option<iroha_core::state::SorafsRepairRehearsalReport>,
}

/// Run finite authenticated replay followed by actual repair transaction rehearsal.
///
/// # Errors
/// Refuses incomplete historical replay, invalid/oversized signed input, resource refusal,
/// or a rejected repair. No runtime signer, consensus engine or publication path is opened.
pub fn run_check_repair_rehearsal(
    config: &Config,
    signed_path: &std::path::Path,
    execution_time_ms: u64,
) -> ReportResult<(), MainError> {
    use std::io::Read;
    let mut rehearsal = None;
    let replay = check_replay_then(config, |state| {
        let max_bytes = state
            .view()
            .world()
            .parameters()
            .transaction()
            .max_tx_bytes()
            .get();
        let mut file = std::fs::File::open(signed_path)
            .map_err(|error| failure(format!("cannot open signed repair input: {error}")))?;
        let metadata = file
            .metadata()
            .map_err(|error| failure(error.to_string()))?;
        if !metadata.is_file() || metadata.len() > max_bytes {
            return Err(failure(
                "signed repair input exceeds the committed transaction byte limit",
            ));
        }
        let capacity = usize::try_from(metadata.len())
            .ok()
            .and_then(|len| len.checked_add(1))
            .ok_or_else(|| failure("signed repair input size overflows this host"))?;
        let budget = state.ivm_execution_budget();
        let _charge = budget
            .try_reserve_bytes(capacity)
            .map_err(|error| failure(format!("signed repair input allocation refused: {error}")))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(capacity)
            .map_err(|error| failure(error.to_string()))?;
        file.by_ref()
            .take(capacity as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| failure(error.to_string()))?;
        if bytes.len() as u64 != metadata.len() {
            return Err(failure("signed repair input changed while being read"));
        }
        let signed = norito::decode_canonical(&bytes)
            .map_err(|error| failure(format!("invalid canonical signed repair input: {error}")))?;
        rehearsal = Some(
            state
                .rehearse_sorafs_repair(signed, execution_time_ms)
                .map_err(failure)?,
        );
        Ok(())
    })?;
    let report = RepairRehearsalReportV1 { replay, rehearsal };
    println!(
        "{}",
        norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?
    );
    if report.replay.is_ok()
        && report
            .rehearsal
            .as_ref()
            .is_some_and(|r| r.applied_in_discarded_overlay && !r.state_published)
    {
        Ok(())
    } else {
        Err(failure(
            "repair transaction rehearsal did not qualify; inspect the actual replay/output result",
        ))
    }
}

/// Replay evidence plus one discarded, keyless Time and Ironwood activation.
#[derive(Debug, JsonSerialize)]
struct ActivationRehearsalReportV1 {
    replay: ReplayCheckReportV1,
    rehearsal: Option<iroha_core::state::TairaActivationRehearsalReport>,
}

/// Run finite authenticated replay followed by a discarded activation on the temporary State.
///
/// # Errors
/// Refuses incomplete historical replay, an invalid pool file, or a selection other than the exact
/// repaired one, and fails when the change set does not activate. An optional sponsor input must
/// be bounded and must produce its exact native before/after results after nonempty matched replay.
pub fn run_check_activation_rehearsal(
    config: &Config,
    pool_path: &std::path::Path,
    sponsor_path: Option<&std::path::Path>,
) -> ReportResult<(), MainError> {
    let sponsor = sponsor_path.map(read_sponsor_stage_input).transpose()?;
    const MAX_POOL_BYTES: u64 = 64 * 1024;
    let metadata = std::fs::metadata(pool_path)
        .map_err(|error| failure(format!("cannot read the pool file: {error}")))?;
    if !metadata.is_file() || metadata.len() > MAX_POOL_BYTES {
        return Err(failure("the pool file is not a small regular file"));
    }
    let bytes = std::fs::read(pool_path)
        .map_err(|error| failure(format!("cannot read the pool file: {error}")))?;
    let pool: iroha_data_model::privacy::PrivacyIronwoodPoolBootstrapV1 =
        norito::json::from_slice(&bytes)
            .map_err(|error| failure(format!("invalid pool file: {error}")))?;
    let mut rehearsal = None;
    let replay = check_replay_with_matched(config, |matched| {
        if sponsor.is_some() {
            require_sponsor_stage_replay(&ReplayCheckReportV1::from_core(
                matched.tip_height,
                matched.report,
            ))?;
        }
        rehearsal = Some(
            matched
                .state
                .rehearse_taira_activation_with_sponsor_stage(pool, sponsor.as_deref())
                .map_err(failure)?,
        );
        Ok(())
    })?;
    if sponsor.is_some() {
        require_sponsor_stage_replay(&replay)?;
    }
    let report = ActivationRehearsalReportV1 { replay, rehearsal };
    println!(
        "{}",
        norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?
    );
    if report.replay.is_ok()
        && report
            .rehearsal
            .as_ref()
            .is_some_and(|r| r.activated && !r.state_published)
    {
        Ok(())
    } else {
        Err(failure(
            "the activation rehearsal did not activate; inspect the report",
        ))
    }
}

/// Replay evidence plus one discarded, keyless rehearsal of the two keyed State steps.
#[derive(Debug, JsonSerialize)]
struct KeyedStateRehearsalReportV1 {
    replay: ReplayCheckReportV1,
    rehearsal: Option<iroha_core::state::TairaKeyedStateRehearsalReport>,
}

/// Run finite authenticated replay followed by the discarded keyed State steps on the temporary
/// State.
///
/// # Errors
/// Refuses incomplete historical replay or a selection that is neither Taira's Time and Ironwood
/// selection nor its kernel adoption, and fails when the overlay does not reach the keyed profile
/// or cannot capture it twice with the same root.
pub fn run_check_keyed_state_rehearsal(config: &Config) -> ReportResult<(), MainError> {
    let mut rehearsal = None;
    let replay = check_replay_with_matched(config, |matched| {
        rehearsal = Some(
            matched
                .state
                .rehearse_taira_keyed_state()
                .map_err(failure)?,
        );
        Ok(())
    })?;
    let report = KeyedStateRehearsalReportV1 { replay, rehearsal };
    println!(
        "{}",
        norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?
    );
    if report.replay.is_ok()
        && report.rehearsal.as_ref().is_some_and(|rehearsal| {
            rehearsal.keyed_selected
                && !rehearsal.state_published
                && rehearsal
                    .capture
                    .as_ref()
                    .is_some_and(|capture| capture.second_capture_matches)
        })
    {
        Ok(())
    } else {
        Err(failure(
            "the keyed State rehearsal did not reach and capture the keyed profile; inspect the \
             report",
        ))
    }
}

fn read_sponsor_stage_input(path: &Path) -> ReportResult<Vec<u8>, MainError> {
    use std::io::Read as _;
    const MAX_BYTES: u64 = 65_536;
    let file = std::fs::File::open(path)
        .map_err(|error| failure(format!("cannot open sponsor input: {error}")))?;
    if !file
        .metadata()
        .map_err(|error| failure(error.to_string()))?
        .is_file()
    {
        return Err(failure("sponsor input must name a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| failure(error.to_string()))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err(failure("sponsor input exceeds the finite input bound"));
    }
    Ok(bytes)
}

fn require_sponsor_stage_replay(replay: &ReplayCheckReportV1) -> ReportResult<(), MainError> {
    if !replay.is_ok()
        || replay.start.height >= replay.tip_height
        || replay.replayed_to != replay.tip_height
    {
        return Err(failure(
            "sponsor stage diagnostic needs a nonempty matched replay through the original tip",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod sponsor_stage_tests {
    use super::*;

    #[test]
    fn sponsor_input_retains_exact_bounded_file_and_refuses_other_sources() {
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("stage.json");
        assert!(read_sponsor_stage_input(&input).is_err());
        assert!(read_sponsor_stage_input(root.path()).is_err());
        for size in [0, 1, 65_536, 65_537] {
            let original = vec![b'x'; size];
            std::fs::write(&input, &original).unwrap();
            let result = read_sponsor_stage_input(&input);
            if size == 0 || size > 65_536 {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap(), original);
            }
            assert_eq!(std::fs::read(&input).unwrap(), original);
        }
    }

    #[test]
    fn sponsor_comparison_requires_nonempty_matched_replay_through_the_tip() {
        let valid = ReplayCheckReportV1::from_core(
            9,
            &ReplayCheckReport {
                start: ReplayCheckStart::Snapshot(8),
                replayed_to: 9,
                outcome: ReplayCheckOutcome::Matched,
            },
        );
        require_sponsor_stage_replay(&valid).unwrap();
        let mut changed = valid.clone();
        changed.start.height = 9;
        assert!(require_sponsor_stage_replay(&changed).is_err());
        changed = valid.clone();
        changed.replayed_to = 8;
        assert!(require_sponsor_stage_replay(&changed).is_err());
        changed = valid;
        changed.outcome = OUTCOME_DIVERGED.into();
        assert!(require_sponsor_stage_replay(&changed).is_err());
        assert!(require_sponsor_stage_replay(&ReplayCheckReportV1::unstarted(0, None)).is_err());
    }

    #[test]
    fn activation_entrypoint_never_runs_sponsor_stage_without_authenticated_replay() {
        use iroha_data_model::{
            asset::{AssetBalanceScope, AssetDefinitionId},
            privacy::{PrivacyIronwoodPoolBootstrapV1, PrivacyPoolIdV1},
        };
        let root = tempfile::tempdir().unwrap();
        let config = tests::store_config(root.path());
        let pool = PrivacyIronwoodPoolBootstrapV1::new(
            PrivacyPoolIdV1::new([0x41; 32]),
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa"
                .parse::<AssetDefinitionId>()
                .unwrap(),
            AssetBalanceScope::Global,
            iroha_test_samples::ALICE_ID.clone(),
        )
        .unwrap();
        let pool_path = root.path().join("pool.json");
        std::fs::write(&pool_path, norito::json::to_vec(&pool).unwrap()).unwrap();
        let stage = root.path().join("stage.json");
        std::fs::write(&stage, b"{}").unwrap();
        let before = tests::tree(root.path());
        let error = run_check_activation_rehearsal(&config, &pool_path, Some(&stage)).unwrap_err();
        assert!(format!("{error:?}").contains("nonempty matched replay"));
        assert_eq!(tests::tree(root.path()), before);
        assert!(!root.path().join("kura").exists());
    }
}

/// Run `--check-replay`: print the report as Norito JSON and fail unless every block matched.
///
/// # Errors
///
/// [`MainError::CheckReplay`] when the check could not run, or after printing a report whose
/// replay diverged or lacks history.
pub fn run_check_replay(
    config: &Config,
    pq_launcher: bool,
    build: iroha_core::release_identity::CompiledBuildMetadata,
    export: Option<&Path>,
    config_path: Option<&Path>,
) -> ReportResult<(), MainError> {
    let taira = NetworkId::from_genesis_hash(config.genesis.expected_hash).as_bytes()
        == &iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1;
    if export.is_some() && !taira {
        return Err(failure(
            "history export requires the original Taira network",
        ));
    }
    let mut published = false;
    let report = if taira {
        let destination = export
            .map(|path| taira_readback::Destination::open(config, path, config_path))
            .transpose()
            .map_err(failure)?;
        check_replay_diagnostic(
            config,
            pq_launcher,
            Some(build),
            |_, _| {},
            |matched, _| {
                if let Some(destination) = destination {
                    destination.export(matched).map_err(failure)?;
                    published = true;
                }
                Ok(())
            },
        )
    } else if pq_launcher {
        check_replay_observed(config, true, |_, _| {}, |_, _| Ok(()))
    } else {
        check_replay(config)
    }
    .inspect_err(|error| {
        if let Some(conflict) = error.downcast_ref::<ReplayHistoryConflict>()
            && let Ok(json) = norito::json::to_json(conflict)
        {
            println!("{json}");
        }
    })?;
    if export.is_some() && report.is_ok() && !published {
        return Err(failure("Taira export requires nonempty matched replay"));
    }
    let json = norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?;
    println!("{json}");
    if report.is_ok() {
        Ok(())
    } else {
        Err(failure(report.failure_summary()))
    }
}

/// Open the existing store in emergency-Fast mode: lock, marker check, read-only journals.
fn open_store_read_only(config: &Config) -> ReportResult<Arc<Kura>, MainError> {
    let mut kura_config = config.kura.clone();
    kura_config.init_mode = InitMode::Fast;
    Kura::new_with_configured_lane_catalog(
        &kura_config,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .map(|(kura, _)| kura)
    .map_err(|error| {
        failure(format!(
            "cannot open Kura store {} read-only: {error}",
            config.kura.store_dir.resolve_relative_path().display()
        ))
    })
}

/// The empty State a Strict startup builds when no snapshot is restored.
fn empty_state(
    config: &Config,
    kura: &Arc<Kura>,
    budget: &AllocationBudget,
    genesis: &SignedBlock,
    network_id: NetworkId,
) -> ReportResult<Box<State>, MainError> {
    preflight_empty_state_snapshot_fallback(
        kura,
        &network_id,
        &config.nexus.configured_lane_catalog,
    )
    .change_context(MainError::CheckReplay)?;
    state_configuration_template(config, kura, budget, Some(genesis), network_id)
}

/// Allocate only the configuration source used by exact checkpoint restoration.
/// This template never executes genesis or becomes a replay destination. An ordinary empty
/// startup must first pass `empty_state`'s durable-boundary preflight above.
fn state_configuration_template(
    config: &Config,
    kura: &Arc<Kura>,
    budget: &AllocationBudget,
    genesis: Option<&SignedBlock>,
    network_id: NetworkId,
) -> ReportResult<Box<State>, MainError> {
    let key = config.genesis.public_key.clone();
    let mut world = World::try_with_execution_budget(
        [genesis_domain(key.clone())],
        [genesis_account(key)],
        [],
        budget,
    )
    .map_err(|error: iroha_core::state::WorldConstructionError| {
        Report::new(error).change_context(MainError::CheckReplay)
    })?;
    if let Some(genesis) = genesis {
        iroha_core::sns::seed_genesis_alias_bootstrap(
            &mut world,
            genesis,
            &config.nexus.dataspace_catalog,
        )
        .map_err(|error| failure(format!("genesis alias bootstrap: {error}")))?;
    } else if kura.verified_adoption().is_none() {
        return Err(failure("missing original genesis authority"));
    }
    State::try_new_with_chain_and_network_id(
        budget.clone(),
        world,
        Arc::clone(kura),
        LiveQueryStore::from_config(config.live_query_store, ShutdownSignal::new())
            .into_inert_handle(),
        config.common.chain.clone(),
        network_id,
        #[cfg(feature = "telemetry")]
        StateTelemetry::default(),
    )
    .map(Box::new)
    .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))
}

/// Restore the newest authenticated snapshot whose certified successor the copy holds, exactly as
/// a Strict startup restores it. The snapshot directory is only read.
fn restore_snapshot(
    config: &Config,
    kura: &Arc<Kura>,
    budget: &AllocationBudget,
    lane_manifests: &LaneManifestRegistryHandle,
    network_id: NetworkId,
    block_count: usize,
) -> Result<Box<State>, TryReadSnapshotError> {
    if !snapshot_mode_allows_restore(config.snapshot.mode) {
        return Err(TryReadSnapshotError::NotFound);
    }
    let live_query_store =
        LiveQueryStore::from_config(config.live_query_store, ShutdownSignal::new())
            .into_inert_handle();
    let verification_key = config
        .snapshot
        .verification_public_key
        .as_ref()
        .unwrap_or_else(|| config.common.key_pair.public_key());
    let read_buffer_budget = AllocationBudget::new(config.snapshot.max_read_buffer_bytes.get());
    try_read_snapshot_with_limits(
        budget,
        config.snapshot.store_dir.resolve_relative_path(),
        kura,
        lane_manifests,
        &config.nexus,
        || live_query_store.clone(),
        iroha_core::kura::BlockCount(block_count),
        config.snapshot.merkle_chunk_size_bytes,
        config.snapshot.max_payload_bytes,
        config.snapshot.resources,
        verification_key,
        &config.common.chain,
        &network_id,
        &config.zk,
        #[cfg(feature = "telemetry")]
        StateTelemetry::default(),
        &read_buffer_budget,
    )
}

/// Install the node configuration a Strict startup installs before replay, on the copy. The
/// tiered-state backend stays detached: it is a derived local projection whose directory belongs
/// to the node.
fn configure_state(
    state: &mut State,
    config: &Config,
    from_snapshot: bool,
    lane_manifests: &LaneManifestRegistryHandle,
) -> ReportResult<(), MainError> {
    if state.network_id != NetworkId::from_genesis_hash(config.genesis.expected_hash) {
        return Err(failure(format!(
            "restored state network id {} differs from the genesis.expected_hash-derived id",
            state.network_id
        )));
    }
    if state.chain_id != config.common.chain {
        return Err(failure(
            "restored native chain identity differs from the configured chain",
        ));
    }
    if !from_snapshot {
        // A restored snapshot installed it before reconciliation.
        install_zk_config_before_kura_replay(state, config)
            .change_context(MainError::CheckReplay)?;
    }
    apply_state_runtime_config_before_snapshot_auth(state, config)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    if from_snapshot {
        let compliance = load_lane_compliance_for_startup_replay(&config.nexus)
            .change_context(MainError::CheckReplay)?;
        state
            .prepare_restored_replay_configuration(config.nexus.clone(), lane_manifests, compliance)
            .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
        return Ok(());
    }
    let policies =
        install_lane_policies_for_startup_replay(state, config.nexus.clone(), lane_manifests)
            .change_context(MainError::CheckReplay)?;
    apply_state_geometry_config_before_kura_replay(state, &policies)
        .change_context(MainError::CheckReplay)?;
    install_node_pipeline_config(state, config)
        .map_err(|error| Report::new(error).change_context(MainError::CheckReplay))?;
    state.set_oracle(config.oracle.clone());
    state.install_node_fraud_monitoring(config.fraud_monitoring.clone());
    state.set_gov(config.gov.clone());
    Ok(())
}

#[cfg(test)]
mod tests;
