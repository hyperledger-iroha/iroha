//! Durable incentive ledger: adopted budgets, recorded payouts, disputes and the payout halt.
use super::*;
use eyre::ensure;
use sorafs_orchestrator::incentives::RewardBudgetCheckpoint;

/// Reward configuration in its JSON form.
#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct RewardConfigState {
    pub(super) treasury_account: AccountId,
    pub(super) payout_routes: Vec<RelayPayoutRouteV1>,
    pub(super) epoch_policy: RelayEpochPolicyV1,
    pub(super) policy: RewardPolicyState,
    pub(super) base_reward: String,
    pub(super) uptime_weight_per_mille: u16,
    pub(super) bandwidth_weight_per_mille: u16,
    pub(super) compliance_penalty_basis_points: u16,
    pub(super) bandwidth_target_bytes: u128,
    pub(super) budget_approval_id: Option<String>,
    pub(super) metrics_log_path: Option<String>,
}

#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct RewardPolicyState {
    pub(super) minimum_exit_bond: String,
    pub(super) bond_asset_id: String,
    pub(super) uptime_floor_per_mille: u16,
}

impl From<&RewardConfig> for RewardConfigState {
    fn from(config: &RewardConfig) -> Self {
        Self {
            treasury_account: config.treasury_account.clone(),
            payout_routes: config.payout_routes.clone(),
            epoch_policy: config.epoch_policy.clone(),
            policy: RewardPolicyState {
                minimum_exit_bond: config.policy.minimum_exit_bond.to_string(),
                bond_asset_id: config.policy.bond_asset_id.to_string(),
                uptime_floor_per_mille: config.policy.uptime_floor_per_mille,
            },
            base_reward: config.base_reward.to_string(),
            uptime_weight_per_mille: config.uptime_weight_per_mille,
            bandwidth_weight_per_mille: config.bandwidth_weight_per_mille,
            compliance_penalty_basis_points: config.compliance_penalty_basis_points,
            bandwidth_target_bytes: config.bandwidth_target_bytes,
            budget_approval_id: config.budget_approval_id.map(hex::encode),
            metrics_log_path: config
                .metrics_log_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
        }
    }
}

impl TryFrom<RewardConfigState> for RewardConfig {
    type Error = eyre::Report;
    fn try_from(value: RewardConfigState) -> Result<Self> {
        Ok(Self {
            treasury_account: value.treasury_account,
            payout_routes: value.payout_routes,
            epoch_policy: value.epoch_policy,
            policy: RelayBondPolicyV1 {
                minimum_exit_bond: Quantity::from_str(&value.policy.minimum_exit_bond)
                    .map_err(|err| eyre!("invalid minimum_exit_bond: {err}"))?,
                bond_asset_id: AssetDefinitionId::parse_address_literal(
                    &value.policy.bond_asset_id,
                )
                .map_err(|err| eyre!("invalid bond_asset_id: {err}"))?,
                uptime_floor_per_mille: value.policy.uptime_floor_per_mille,
            },
            base_reward: Quantity::from_str(&value.base_reward)
                .map_err(|err| eyre!("invalid base_reward: {err}"))?,
            uptime_weight_per_mille: value.uptime_weight_per_mille,
            bandwidth_weight_per_mille: value.bandwidth_weight_per_mille,
            compliance_penalty_basis_points: value.compliance_penalty_basis_points,
            bandwidth_target_bytes: value.bandwidth_target_bytes,
            budget_approval_id: value
                .budget_approval_id
                .as_deref()
                .map(parse_approved_budget)
                .transpose()?,
            metrics_log_path: value.metrics_log_path.map(PathBuf::from),
        })
    }
}

pub(super) fn require_budget_approval_id(budget_hex: Option<&String>) -> Result<[u8; 32]> {
    let budget_hex =
        budget_hex.ok_or_else(|| eyre!("budget_approval_id is required for incentives"))?;
    parse_approved_budget(budget_hex)
}

pub(super) fn parse_approved_budget(budget_hex: &str) -> Result<[u8; 32]> {
    let normalised = validate_hex_digest(budget_hex, "budget_approval_id")?;
    let mut digest = [0_u8; 32];
    decode_to_slice(normalised, &mut digest)
        .map_err(|err| eyre!("invalid budget_approval_id hex: {err}"))?;
    ensure!(digest != [0; 32], "budget_approval_id must be nonzero");
    Ok(digest)
}

/// Operator decision to stop issuing payouts. It survives restarts.
#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct HaltRecord {
    pub(super) reason: String,
    pub(super) halted_at_unix: u64,
}

#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct IncentivesState {
    pub(super) version: u16,
    /// Every adopted budget in adoption order. The last one is active.
    pub(super) budgets: Vec<RewardConfigState>,
    pub(super) halted: Option<HaltRecord>,
    pub(super) submission_checkpoint: Option<RewardBudgetCheckpoint>,
    pub(super) submissions: Vec<SubmissionRecord>,
    pub(super) payouts: Vec<RelayRewardInstructionV1>,
    pub(super) pending_exports: Option<PendingEpochExports>,
    /// Files owed by the last saved command. A restart writes them before anything else.
    pub(super) pending_files: Vec<PendingFile>,
    pub(super) disputes: Vec<StoredDisputeRecord>,
}

impl IncentivesState {
    pub(super) const VERSION: u16 = 2;

    pub(super) fn new(budget: &RewardConfig) -> Self {
        Self {
            version: Self::VERSION,
            budgets: vec![RewardConfigState::from(budget)],
            halted: None,
            submission_checkpoint: None,
            submissions: Vec::new(),
            payouts: Vec::new(),
            pending_exports: None,
            pending_files: Vec::new(),
            disputes: Vec::new(),
        }
    }

    pub(super) fn ensure_current(&self) -> Result<()> {
        ensure!(
            self.version == Self::VERSION,
            "unsupported incentives state version {} (expected {})",
            self.version,
            Self::VERSION
        );
        reward_submission::validate_records(self)
    }

    /// Terms that new epochs are expected to use.
    pub(super) fn active_budget(&self) -> Result<&RewardConfigState> {
        self.budgets
            .last()
            .ok_or_else(|| eyre!("incentives state holds no reward budget"))
    }

    pub(super) fn budget_configs(&self) -> Result<Vec<RewardConfig>> {
        self.budgets
            .iter()
            .cloned()
            .map(|budget| {
                RewardConfig::try_from(budget)
                    .map_err(|err| eyre!("invalid reward configuration in state: {err}"))
            })
            .collect()
    }

    /// Budget that approved a recorded payout.
    fn payout_budget(&self, payout: &RelayRewardInstructionV1) -> Result<&RewardConfigState> {
        let budget = payout.budget_approval_id.map(hex::encode);
        self.budgets
            .iter()
            .find(|config| budget.is_some() && config.budget_approval_id == budget)
            .ok_or_else(|| eyre!("recorded payout names an unknown reward budget"))
    }

    /// Transfer for one recorded payout, debiting the treasury of the budget that approved it.
    pub(super) fn payout_transfer(
        &self,
        payout: &RelayRewardInstructionV1,
    ) -> Result<InstructionBox> {
        let treasury = &self.payout_budget(payout)?.treasury_account;
        Ok(payout.to_transfer_instruction(treasury))
    }

    /// Unix time in milliseconds at which the oldest recorded epoch ended. The auditor signs a
    /// report only after its epoch, so no payment of this ledger is older.
    pub(super) fn first_epoch_end_ms(&self) -> Result<u64> {
        let mut first = None;
        for payout in &self.payouts {
            let end = (u64::from(payout.epoch) + 1)
                .checked_mul(self.payout_budget(payout)?.epoch_policy.epoch_secs)
                .and_then(|seconds| seconds.checked_mul(1_000))
                .ok_or_else(|| eyre!("a recorded epoch ends outside the supported time range"))?;
            first = Some(first.map_or(end, |first: u64| first.min(end)));
        }
        first.ok_or_else(|| eyre!("the ledger holds no payout"))
    }

    /// Every command that can issue or export a payout calls this first.
    pub(super) fn require_running(&self) -> Result<()> {
        if let Some(halt) = &self.halted {
            return Err(eyre!(
                "relay payouts are halted since {}: {}",
                halt.halted_at_unix,
                halt.reason
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct StoredDisputeRecord {
    pub(super) id: DisputeId,
    pub(super) relay_id_hex: String,
    pub(super) epoch: u32,
    pub(super) submitted_by: AccountId,
    pub(super) requested_amount: Quantity,
    pub(super) filed_at_unix: u64,
    pub(super) reason: String,
    pub(super) requested_adjustment: Option<StoredAdjustmentRequest>,
    pub(super) status: StoredDisputeStatus,
}

#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
pub(super) struct StoredAdjustmentRequest {
    kind: StoredAdjustmentKind,
    pub(super) amount: Quantity,
}

impl From<&AdjustmentRequest> for StoredAdjustmentRequest {
    fn from(request: &AdjustmentRequest) -> Self {
        Self {
            kind: match request.kind {
                AdjustmentKind::Credit => StoredAdjustmentKind::Credit,
                AdjustmentKind::Debit => StoredAdjustmentKind::Debit,
            },
            amount: request.amount.clone(),
        }
    }
}

impl From<&StoredAdjustmentRequest> for AdjustmentRequest {
    fn from(request: &StoredAdjustmentRequest) -> Self {
        Self {
            kind: match request.kind {
                StoredAdjustmentKind::Credit => AdjustmentKind::Credit,
                StoredAdjustmentKind::Debit => AdjustmentKind::Debit,
            },
            amount: request.amount.clone(),
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::json::JsonSerialize, norito::json::JsonDeserialize,
)]
#[norito(tag = "kind", content = "details")]
enum StoredAdjustmentKind {
    Credit,
    Debit,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::json::JsonSerialize, norito::json::JsonDeserialize,
)]
#[norito(tag = "kind", content = "details")]
pub(super) enum StoredResolutionKind {
    NoChange,
    Credit,
    Debit,
}

/// `sequence` numbers closed disputes from zero. Credits and recoveries limit each other, so a
/// restart must close disputes in their original order.
#[derive(Debug, Clone, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(tag = "status", content = "details")]
pub(super) enum StoredDisputeStatus {
    Open,
    Rejected {
        sequence: u64,
        rejected_at_unix: u64,
        notes: String,
    },
    Resolved {
        sequence: u64,
        resolved_at_unix: u64,
        kind: StoredResolutionKind,
        amount: Option<Quantity>,
        notes: String,
    },
}

impl TryFrom<&RewardDispute> for StoredDisputeRecord {
    type Error = eyre::Report;
    fn try_from(dispute: &RewardDispute) -> Result<Self> {
        let sequence = || {
            dispute
                .closed_sequence
                .ok_or_else(|| eyre!("closed dispute {} has no sequence", dispute.id))
        };
        let status = match &dispute.status {
            DisputeStatus::Open => StoredDisputeStatus::Open,
            DisputeStatus::Rejected {
                rejected_at_unix,
                notes,
            } => StoredDisputeStatus::Rejected {
                sequence: sequence()?,
                rejected_at_unix: *rejected_at_unix,
                notes: notes.clone(),
            },
            DisputeStatus::Resolved {
                resolved_at_unix,
                outcome,
            } => StoredDisputeStatus::Resolved {
                sequence: sequence()?,
                resolved_at_unix: *resolved_at_unix,
                kind: match outcome.kind {
                    ResolutionKind::NoChange => StoredResolutionKind::NoChange,
                    ResolutionKind::Credit => StoredResolutionKind::Credit,
                    ResolutionKind::Debit => StoredResolutionKind::Debit,
                },
                amount: outcome.amount.clone(),
                notes: outcome.notes.clone(),
            },
        };
        let filed = dispute.norito_record();
        Ok(Self {
            id: dispute.id,
            relay_id_hex: relay_id_to_hex(dispute.relay_id),
            epoch: dispute.epoch,
            submitted_by: filed.submitted_by.clone(),
            requested_amount: filed.requested_amount.clone(),
            filed_at_unix: dispute.filed_at_unix,
            reason: dispute.reason.clone(),
            requested_adjustment: dispute.requested_adjustment.as_ref().map(Into::into),
            status,
        })
    }
}

impl StoredDisputeRecord {
    fn file(&self, service: &mut RelayPayoutService) -> Result<()> {
        let dispute = service.file_dispute(
            relay_id_from_hex(&self.relay_id_hex)?,
            self.epoch,
            self.submitted_by.clone(),
            self.requested_amount.clone(),
            self.reason.clone(),
            self.filed_at_unix,
            self.requested_adjustment.as_ref().map(Into::into),
        )?;
        ensure!(dispute.id == self.id, "dispute numbering has a gap");
        Ok(())
    }

    fn sequence(&self) -> Option<u64> {
        match &self.status {
            StoredDisputeStatus::Open => None,
            StoredDisputeStatus::Rejected { sequence, .. }
            | StoredDisputeStatus::Resolved { sequence, .. } => Some(*sequence),
        }
    }

    fn close(&self, service: &mut RelayPayoutService) -> Result<()> {
        let closed = match &self.status {
            StoredDisputeStatus::Open => return Ok(()),
            StoredDisputeStatus::Rejected {
                rejected_at_unix,
                notes,
                ..
            } => service.reject_dispute(self.id, *rejected_at_unix, notes.clone())?,
            StoredDisputeStatus::Resolved {
                resolved_at_unix,
                kind,
                amount,
                notes,
                ..
            } => {
                let notes = notes.clone();
                let amount = || {
                    amount
                        .clone()
                        .ok_or_else(|| eyre!("the resolution needs an amount"))
                };
                let resolution = match kind {
                    StoredResolutionKind::NoChange => DisputeResolution::NoChange { notes },
                    StoredResolutionKind::Credit => DisputeResolution::Credit {
                        amount: amount()?,
                        notes,
                    },
                    StoredResolutionKind::Debit => DisputeResolution::Debit {
                        amount: amount()?,
                        notes,
                    },
                };
                service
                    .resolve_dispute(self.id, resolution, *resolved_at_unix)?
                    .dispute
            }
        };
        ensure!(
            closed.closed_sequence == self.sequence(),
            "closed disputes have a gap or a repeated sequence"
        );
        Ok(())
    }
}

pub(super) fn parse_incentives_state_snapshot(bytes: &[u8]) -> Result<IncentivesState> {
    let state: IncentivesState =
        norito::json::from_slice(bytes).wrap_err("failed to parse incentives state JSON")?;
    state.ensure_current()?;
    Ok(state)
}

pub(super) fn read_state_bytes(path: &Path) -> Result<Vec<u8>> {
    iroha_fs::read_regular(path, usize::MAX)
        .map(|bytes| bytes.to_vec())
        .wrap_err_with(|| format!("failed to read incentives state from `{}`", path.display()))
}

pub(super) fn load_incentives_state(path: &Path) -> Result<IncentivesState> {
    parse_incentives_state_snapshot(&read_state_bytes(path)?)
}

pub(super) fn save_incentives_state(path: &Path, state: &IncentivesState) -> Result<()> {
    let bytes =
        norito::json::to_vec_pretty(state).wrap_err("failed to render incentives state JSON")?;
    reward_exports::save_state(path, &bytes)
        .wrap_err_with(|| format!("failed to write incentives state to `{}`", path.display()))
}

/// Replay the complete ledger. The pin selects the budget that may process new epochs.
pub(super) fn build_payout_service(
    state: &IncentivesState,
    approved_budget: [u8; 32],
) -> Result<RelayPayoutService> {
    state.ensure_current()?;
    let mut service = RelayPayoutService::with_budgets(state.budget_configs()?, approved_budget)
        .map_err(|err| eyre!("invalid reward configuration in state: {err}"))?;
    for instruction in &state.payouts {
        service
            .restore_recorded_reward(instruction.clone())
            .wrap_err_with(|| {
                format!(
                    "failed to replay reward instruction for relay {} epoch {}",
                    hex::encode(instruction.relay_id),
                    instruction.epoch
                )
            })?;
    }
    let mut disputes: Vec<_> = state.disputes.iter().collect();
    disputes.sort_by_key(|dispute| dispute.id);
    for dispute in &disputes {
        dispute
            .file(&mut service)
            .wrap_err_with(|| format!("failed to replay dispute {}", dispute.id))?;
    }
    disputes.sort_by_key(|dispute| dispute.sequence());
    for dispute in disputes {
        dispute.close(&mut service).wrap_err_with(|| {
            format!("failed to replay the resolution of dispute {}", dispute.id)
        })?;
    }
    Ok(service)
}

pub(super) fn store_payout_instruction(
    state: &mut IncentivesState,
    instruction: &RelayRewardInstructionV1,
) {
    state.payouts.push(instruction.clone());
}

pub(super) fn upsert_dispute_record(
    state: &mut IncentivesState,
    dispute: &RewardDispute,
) -> Result<StoredDisputeRecord> {
    let record = StoredDisputeRecord::try_from(dispute)?;
    match state
        .disputes
        .iter_mut()
        .find(|entry| entry.id == record.id)
    {
        Some(existing) => *existing = record.clone(),
        None => state.disputes.push(record.clone()),
    }
    Ok(record)
}

/// Load the ledger for a command that can issue a payout. Files owed by an interrupted command
/// are written first.
pub(super) fn load_state_service(
    path: &Path,
    approved_budget: &str,
) -> Result<(IncentivesState, RelayPayoutService)> {
    let mut state = load_incentives_state(path)?;
    state.require_running()?;
    let service = build_payout_service(&state, parse_approved_budget(approved_budget)?)?;
    reward_exports::finish_files(path, &mut state, &service)?;
    Ok((state, service))
}

/// Load the ledger for history, dispute filing and rejection. None of them issues a transfer.
pub(super) fn load_accounting_state(path: &Path) -> Result<(IncentivesState, RelayPayoutService)> {
    let state = load_incentives_state(path)?;
    let service = accounting_service(&state)?;
    Ok((state, service))
}

pub(super) fn accounting_service(state: &IncentivesState) -> Result<RelayPayoutService> {
    let recorded = require_budget_approval_id(state.active_budget()?.budget_approval_id.as_ref())?;
    build_payout_service(state, recorded)
}

/// Stop every command that can issue a payout.
#[derive(clap::Args, Debug)]
pub struct IncentivesServiceHaltArgs {
    /// Path to the persisted incentives state JSON.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
    /// Why payouts stop. Every refused command repeats it.
    #[arg(long, value_name = "TEXT")]
    pub reason: String,
}

impl Run for IncentivesServiceHaltArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let reason = required_trimmed_text(&self.reason, "--reason")?;
        // Wait for a running command so an operator never has to retry a halt.
        let _state_lock = reward_exports::lock_state_blocking(&self.state)?;
        let mut state = load_incentives_state(&self.state)?;
        state.require_running()?;
        state.halted = Some(HaltRecord {
            reason,
            halted_at_unix: unix_now(),
        });
        save_incentives_state(&self.state, &state)?;
        context.println("relay payouts are halted")
    }
}

/// Allow payouts again after a halt.
#[derive(clap::Args, Debug)]
pub struct IncentivesServiceResumeArgs {
    /// Independently obtained Parliament approval for the budget that payouts resume under.
    #[arg(long, value_name = "HEX")]
    pub approved_budget: String,
    /// Path to the persisted incentives state JSON.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
}

impl Run for IncentivesServiceResumeArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let _state_lock = lock_state(&self.state)?;
        let mut state = load_incentives_state(&self.state)?;
        ensure!(state.halted.is_some(), "relay payouts are not halted");
        // The whole ledger must still replay under the approved budget.
        build_payout_service(&state, parse_approved_budget(&self.approved_budget)?)?;
        state.halted = None;
        save_incentives_state(&self.state, &state)?;
        context.println("relay payouts are enabled")
    }
}

/// Add the next approved budget to an existing ledger.
#[derive(clap::Args, Debug)]
pub struct IncentivesServiceAdoptBudgetArgs {
    /// Independently obtained Parliament approval for the new budget and routes.
    #[arg(long, value_name = "HEX")]
    pub approved_budget: String,
    /// Path to the persisted incentives state JSON.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
    /// Reward configuration JSON of the new budget.
    #[arg(long, value_name = "PATH")]
    pub config: PathBuf,
}

impl Run for IncentivesServiceAdoptBudgetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let _state_lock = lock_state(&self.state)?;
        let (mut state, mut service) = load_accounting_state(&self.state)?;
        // The daemon rechecks these payouts under the budget that approved them.
        ensure!(
            state.pending_exports.is_none(),
            "finish the daemon's pending exports under the current budget first"
        );
        let config = read_reward_config(&self.config)?;
        ensure!(
            config.budget_approval_id == Some(parse_approved_budget(&self.approved_budget)?),
            "reward budget differs from the independent approval"
        );
        state.budgets.push(RewardConfigState::from(&config));
        service.adopt_budget(config)?;
        save_incentives_state(&self.state, &state)?;
        context.println(format_args!(
            "adopted reward budget {}; the ledger now holds {} budget(s)",
            self.approved_budget,
            state.budgets.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Localizer;
    use crate::commands::sorafs::tests::{
        TestContext, incentives_submission_fixture, initialize_incentives_state, sample_account_id,
        sample_account_literal, sample_bond_entry, sample_budget_id, sample_budget_id_hex,
        sample_metrics, sample_reward_config, write_bond_file, write_metrics_file,
        write_sample_reward_config_file,
    };
    use iroha::config::Config;
    use iroha_data_model::isi::TransferBox;
    use norito::json::JsonSerialize;
    use std::fmt::Display;

    /// Releases the ledger when the daemon first reports something, and fails at the next report.
    struct SlowOperator {
        context: TestContext,
        lock: Option<fs::File>,
    }

    impl RunContext for SlowOperator {
        fn config(&self) -> &Config {
            self.context.config()
        }
        fn transaction_metadata(&self) -> Option<&Metadata> {
            None
        }
        fn input_instructions(&self) -> bool {
            false
        }
        fn output_instructions(&self) -> bool {
            false
        }
        fn i18n(&self) -> &Localizer {
            self.context.i18n()
        }
        fn print_data<T>(&mut self, data: &T) -> Result<()>
        where
            T: JsonSerialize + ?Sized,
        {
            self.context.print_data(data)
        }
        fn println(&mut self, data: impl Display) -> Result<()> {
            self.context.println(data)?;
            ensure!(self.lock.take().is_some(), "stopped by the test");
            Ok(())
        }
    }

    /// The transfer lands next to the ledger, under a name of its own.
    fn process(state: &Path, budget: &str, epoch: u32, bytes: u128) -> Result<()> {
        let metrics = write_metrics_file(&RelayEpochMetricsV1 {
            epoch,
            verified_bandwidth_bytes: bytes,
            ..sample_metrics()
        });
        let bond = write_bond_file(&sample_bond_entry(2_000));
        IncentivesServiceProcessArgs {
            finality: RewardFinalityArgs::default(),
            approved_budget: budget.to_owned(),
            state: state.to_owned(),
            metrics: vec![metrics.path().to_owned()],
            bond: vec![bond.path().to_owned()],
            beneficiary: vec![sample_account_literal("beneficiary")],
            instruction_out: None,
            transfer_out: Some(state.with_extension(format!("{budget}-{epoch}.to"))),
            submit_transfer: false,
            pretty: false,
        }
        .run(&mut TestContext::new())
    }

    fn file_dispute(state: &Path, epoch: u32) -> Result<()> {
        IncentivesServiceDisputeFileArgs {
            state: state.to_owned(),
            relay_id: hex::encode(sample_metrics().relay_id),
            epoch,
            submitted_by: sample_account_literal("operator"),
            requested_amount: "25".into(),
            reason: "missing bandwidth".into(),
            filed_at: Some(1),
            adjust_credit: None,
            adjust_debit: None,
            norito_out: None,
            pretty: false,
        }
        .run(&mut TestContext::new())
    }

    fn resolve(
        state: &Path,
        dispute_id: DisputeId,
        resolution: IncentivesDisputeResolutionKind,
        amount: &str,
        transfer_out: Option<PathBuf>,
    ) -> Result<()> {
        IncentivesServiceDisputeResolveArgs {
            approved_budget: sample_budget_id_hex(),
            state: state.to_owned(),
            dispute_id,
            resolution,
            amount: Some(amount.into()),
            notes: "reviewed".into(),
            resolved_at: Some(2),
            transfer_out,
            pretty: false,
        }
        .run(&mut TestContext::new())
    }

    fn ledger() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        initialize_incentives_state(write_sample_reward_config_file().path(), &path);
        (dir, path)
    }

    /// Terms that take over from the sample budget after epoch 7.
    fn successor(first_epoch: u32) -> RewardConfig {
        let mut config = sample_reward_config();
        for route in &mut config.payout_routes {
            route.first_epoch = first_epoch;
            route.last_epoch = 20;
        }
        config.base_reward = 40_u32.into();
        config.budget_approval_id = Some(config.budget_digest().unwrap());
        config
    }

    fn adopt(state: &Path, config: &RewardConfig, pin: &str) -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("budget.json");
        fs::write(
            &file,
            norito::json::to_vec(&RewardConfigState::from(config)).unwrap(),
        )
        .unwrap();
        IncentivesServiceAdoptBudgetArgs {
            approved_budget: pin.to_owned(),
            state: state.to_owned(),
            config: file,
        }
        .run(&mut TestContext::new())
    }

    #[test]
    fn incentives_halt_blocks_every_payout_command_until_resumed() {
        let (dir, path) = ledger();
        process(&path, &sample_budget_id_hex(), 7, 500).unwrap();
        file_dispute(&path, 7).unwrap();
        let halt = |reason: &str| {
            IncentivesServiceHaltArgs {
                state: path.clone(),
                reason: reason.into(),
            }
            .run(&mut TestContext::new())
        };
        let resume = |pin: String| {
            IncentivesServiceResumeArgs {
                approved_budget: pin,
                state: path.clone(),
            }
            .run(&mut TestContext::new())
        };
        assert!(resume(sample_budget_id_hex()).is_err());
        assert!(halt("  ").is_err());
        halt("wrong bond").unwrap();
        assert!(halt("again").is_err());

        let halted = fs::read(&path).unwrap();
        let reports = dir.path().join("closed");
        fs::create_dir(&reports).unwrap();
        let config = dir.path().join("daemon.json");
        fs::write(&config, r#"{"relays": []}"#).unwrap();
        let record = IncentivesServiceRecordArgs {
            finality: RewardFinalityArgs::default(),
            approved_budget: sample_budget_id_hex(),
            state: path.clone(),
            metrics: path.clone(),
            bond: path.clone(),
            beneficiary: sample_account_literal("beneficiary"),
            instruction: {
                let out = dir.path().join("instruction.to");
                let payout = &load_incentives_state(&path).unwrap().payouts[0];
                fs::write(&out, norito::to_bytes(payout).unwrap()).unwrap();
                out
            },
            transfer_out: Some(dir.path().join("record.to")),
            submit_transfer: false,
            pretty: false,
        };
        let daemon = IncentivesServiceDaemonArgs {
            approved_budget: sample_budget_id_hex(),
            state: path.clone(),
            config,
            metrics_dir: reports,
            instruction_out_dir: None,
            transfer_out_dir: dir.path().join("transfers"),
            archive_dir: None,
            poll_interval: 1,
            once: true,
            pretty: false,
        };
        let budget = write_sample_reward_config_file();
        let init = IncentivesServiceInitArgs {
            approved_budget: sample_budget_id_hex(),
            state: path.clone(),
            config: budget.path().to_owned(),
            treasury_account: sample_account_literal("treasury"),
            force: true,
        };
        for refused in [
            process(&path, &sample_budget_id_hex(), 8, 500),
            record.run(&mut TestContext::new()),
            resolve(
                &path,
                0,
                IncentivesDisputeResolutionKind::Credit,
                "1",
                Some(dir.path().join("credit.to")),
            ),
            daemon.run(&mut TestContext::new()),
            init.run(&mut TestContext::new()),
        ] {
            let error = refused.unwrap_err();
            assert!(format!("{error:#}").contains("wrong bond"), "{error:#}");
        }
        assert_eq!(fs::read(&path).unwrap(), halted);
        // Filing a dispute pays nothing, so relays can still object.
        let error = process(&path, &sample_budget_id_hex(), 9, 500).unwrap_err();
        assert!(format!("{error:#}").contains("wrong bond"), "{error:#}");
        file_dispute(&path, 7).unwrap();

        assert!(resume("11".repeat(32)).is_err());
        resume(sample_budget_id_hex()).unwrap();
        process(&path, &sample_budget_id_hex(), 8, 500).unwrap();
    }

    #[test]
    fn incentives_daemon_waits_for_a_locked_and_for_a_halted_ledger() {
        let (dir, path) = ledger();
        IncentivesServiceHaltArgs {
            state: path.clone(),
            reason: "wrong bond".into(),
        }
        .run(&mut TestContext::new())
        .unwrap();
        let halted = fs::read(&path).unwrap();
        let config = dir.path().join("daemon.json");
        fs::write(&config, r#"{"relays": []}"#).unwrap();
        let reports = dir.path().join("closed");
        fs::create_dir(&reports).unwrap();
        let daemon = |once| IncentivesServiceDaemonArgs {
            approved_budget: sample_budget_id_hex(),
            state: path.clone(),
            config: config.clone(),
            metrics_dir: reports.clone(),
            instruction_out_dir: None,
            transfer_out_dir: dir.path().join("transfers"),
            archive_dir: None,
            poll_interval: 1,
            once,
            pretty: false,
        };
        let mut operator = SlowOperator {
            context: TestContext::new(),
            lock: Some(reward_exports::lock_state(&path).unwrap()),
        };
        // A single pass must not end as if it had paid something.
        let error = daemon(true).run(&mut operator).unwrap_err();
        assert!(error.to_string().contains("holds"), "{error}");
        assert!(operator.context.outputs().is_empty());

        let error = daemon(false).run(&mut operator).unwrap_err();
        assert_eq!(error.to_string(), "stopped by the test");
        let [locked, stopped] = operator.context.outputs() else {
            panic!("{:?}", operator.context.outputs())
        };
        assert!(locked.contains("is locked"), "{locked}");
        assert!(stopped.contains("wrong bond"), "{stopped}");
        assert_eq!(fs::read(&path).unwrap(), halted);
    }

    #[test]
    fn incentives_adopted_budget_continues_the_same_ledger() {
        let (_dir, path) = ledger();
        let first = sample_budget_id_hex();
        process(&path, &first, 7, 1_000).unwrap();
        let config = successor(8);
        let second = hex::encode(config.budget_approval_id.unwrap());
        let before = fs::read(&path).unwrap();
        // The pin must match, and a route may not start before the last paid epoch.
        assert!(adopt(&path, &config, &first).is_err());
        let overlapping = successor(7);
        let pin = hex::encode(overlapping.budget_approval_id.unwrap());
        assert!(adopt(&path, &overlapping, &pin).is_err());
        // The daemon still owes a file for epoch 7 under the first budget.
        let mut owing: Value = norito::json::from_slice(&before).unwrap();
        let exports =
            r#"{"first": 0, "end": 1, "instruction_dir": null, "transfer_dir": "/exports"}"#;
        owing.as_object_mut().unwrap().insert(
            "pending_exports".to_owned(),
            norito::json::from_str(exports).unwrap(),
        );
        fs::write(&path, norito::json::to_vec(&owing).unwrap()).unwrap();
        let error = adopt(&path, &config, &second).unwrap_err();
        assert!(error.to_string().contains("pending exports"), "{error}");
        fs::write(&path, &before).unwrap();

        adopt(&path, &config, &second).unwrap();
        let (state, service) = load_accounting_state(&path).unwrap();
        assert_eq!(state.budgets.len(), 2);
        assert_eq!(service.reward_engine().config().base_reward, 40_u32.into());
        // Epoch 7 stays paid under either pin, and epoch 8 belongs to the new budget.
        assert!(process(&path, &first, 7, 1_000).is_err());
        assert!(process(&path, &second, 7, 1_000).is_err());
        assert!(process(&path, &first, 8, 1_000).is_err());
        assert!(adopt(&path, &config, &second).is_err());
    }

    #[test]
    fn incentives_interleaved_resolutions_replay_in_their_original_order() {
        use IncentivesDisputeResolutionKind::{Credit, Debit};
        let (dir, path) = ledger();
        let out = || Some(dir.path().join("credit.to"));
        // 75 of 100 is paid, which leaves 25 for credits.
        process(&path, &sample_budget_id_hex(), 7, 500).unwrap();
        for _ in 0..3 {
            file_dispute(&path, 7).unwrap();
        }
        assert!(resolve(&path, 1, Credit, "26", out()).is_err());
        resolve(&path, 1, Credit, "25", out()).unwrap();
        // Only possible after the credit, although this dispute has the lower number.
        resolve(&path, 0, Debit, "90", None).unwrap();
        assert!(resolve(&path, 2, Debit, "11", None).is_err());
        resolve(&path, 2, Debit, "10", None).unwrap();

        let (state, service) = load_accounting_state(&path).unwrap();
        let sequences: Vec<_> = state
            .disputes
            .iter()
            .map(StoredDisputeRecord::sequence)
            .collect();
        assert_eq!(sequences, [Some(1), Some(0), Some(2)]);
        let snapshot = service.ledger_snapshot(sample_metrics().relay_id).unwrap();
        assert_eq!(snapshot.outstanding_recovery, 100_u32.into());

        for edit in [1, 2, 7] {
            let mut state = state.clone();
            let StoredDisputeStatus::Resolved { sequence, .. } = &mut state.disputes[1].status
            else {
                panic!("resolved dispute")
            };
            *sequence = edit;
            assert!(accounting_service(&state).is_err());
        }
        let mut state = state;
        state.disputes.remove(0);
        assert!(accounting_service(&state).is_err());
    }

    #[test]
    fn incentives_only_a_credit_has_a_transfer_file() {
        let (dir, path) = ledger();
        process(&path, &sample_budget_id_hex(), 7, 500).unwrap();
        file_dispute(&path, 7).unwrap();
        let out = dir.path().join("transfer.to");
        let before = fs::read(&path).unwrap();
        // A credit without a payment would close the dispute, and nobody would pay the relay.
        let error = resolve(&path, 0, IncentivesDisputeResolutionKind::Credit, "5", None);
        assert!(error.unwrap_err().to_string().contains("--transfer-out"));
        assert_eq!(fs::read(&path).unwrap(), before);
        let error = resolve(
            &path,
            0,
            IncentivesDisputeResolutionKind::Debit,
            "5",
            Some(out.clone()),
        )
        .unwrap_err();
        assert!(error.to_string().contains("outstanding recovery"));
        // An occupied output path leaves the dispute open.
        fs::write(&out, b"occupied").unwrap();
        let credit = || {
            resolve(
                &path,
                0,
                IncentivesDisputeResolutionKind::Credit,
                "5",
                Some(out.clone()),
            )
        };
        assert!(credit().is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::remove_file(&out).unwrap();
        credit().unwrap();
        let credit: InstructionBox = norito::decode_from_bytes(&fs::read(&out).unwrap()).unwrap();
        let (_, service) = load_accounting_state(&path).unwrap();
        assert_eq!(service.expected_transfers().unwrap()[1].transfer, credit);
    }

    #[test]
    fn incentives_state_names_the_treasury_of_each_payout() {
        let mut state = incentives_submission_fixture();
        let transfer = state.payout_transfer(&state.payouts[0]).unwrap();
        let Some(TransferBox::Asset(transfer)) = transfer.as_any().downcast_ref::<TransferBox>()
        else {
            panic!("asset transfer")
        };
        assert_eq!(transfer.source().account(), &sample_account_id("treasury"));
        // Epochs 7 and 8 last an hour each.
        state.payouts.reverse();
        assert_eq!(state.first_epoch_end_ms().unwrap(), 28_800_000);
        assert!(
            IncentivesState::new(&sample_reward_config())
                .first_epoch_end_ms()
                .is_err()
        );
        state.payouts[0].budget_approval_id = None;
        assert!(state.first_epoch_end_ms().is_err());
        assert!(state.payout_transfer(&state.payouts[0]).is_err());
        state.payouts[0].budget_approval_id = Some([9; 32]);
        assert!(state.payout_transfer(&state.payouts[0]).is_err());
    }

    #[test]
    fn incentives_state_rejects_unknown_and_retired_fields() {
        let state = IncentivesState::new(&sample_reward_config());
        let value = norito::json::to_value(&state).unwrap();
        for (section, field) in [
            (None, "treasury_account"),
            (Some("policy"), "slash_penalty_basis_points"),
            (Some("policy"), "activation_grace_epochs"),
        ] {
            let mut edited = value.clone();
            let target = match section {
                None => &mut edited,
                Some(section) => edited
                    .get_mut("budgets")
                    .and_then(|budgets| budgets.get_mut(0))
                    .and_then(|budget| budget.get_mut(section))
                    .unwrap(),
            };
            target
                .as_object_mut()
                .unwrap()
                .insert(field.into(), Value::from(1_u64));
            assert!(
                parse_incentives_state_snapshot(&norito::json::to_vec(&edited).unwrap()).is_err()
            );
        }
        let budget = RewardConfig::try_from(state.active_budget().unwrap().clone()).unwrap();
        assert_eq!(budget.budget_digest().unwrap(), sample_budget_id());
    }
}
