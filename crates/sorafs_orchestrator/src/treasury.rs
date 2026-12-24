//! SoraNet relay payout accounting, dispute resolution, and dashboard tooling (SNNet-7a).
//!
//! This module builds on the reward engine exposed in `crate::incentives` and provides the
//! treasury-facing workflow required by SNNet-7a: it converts verified closed epochs into XOR transfers,
//! records ledger state per relay/epoch, manages dispute lifecycles, and emits dashboard-friendly
//! aggregates for relay operators and oversight tooling.
use crate::incentives::{
    EpochError, FinalizedRelayEpochV1, RelayRewardEngine, RewardConfig, RewardConfigError,
};
use hex::encode as hex_encode;
use iroha_data_model::{
    account::AccountId,
    asset::AssetId,
    isi::{
        InstructionBox,
        transfer::{Transfer, TransferBox},
    },
    soranet::{
        RelayId,
        incentives::{
            RelayBondLedgerEntryV1, RelayEpochMetricsV1, RelayRewardDisputeStatusV1,
            RelayRewardDisputeV1, RelayRewardInstructionV1,
        },
    },
};
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_primitives::{json::Json, numeric::Quantity};
use soranet_incentives::RelayPayoutLedger;
use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
};
use thiserror::Error;
/// Identifier assigned to a dispute entry.
pub type DisputeId = u64;
/// End-to-end payout workflow used by the treasury daemon.
#[derive(Debug, Clone)]
pub struct RelayPayoutService {
    // Adoption order. A payout keeps the terms of the budget that approved it.
    budgets: Vec<RewardConfig>,
    reward_engine: RelayRewardEngine,
    payout_ledger: RelayPayoutLedger,
    ledger: RewardLedger,
    disputes: RewardDisputeRegistry,
}
/// Batch input describing a relay payout to be processed.
#[derive(Debug, Clone)]
pub struct PayoutInput<'a> {
    /// Auditor-signed statement with all underlying measurement proofs.
    pub report: &'a FinalizedRelayEpochV1,
    /// Bond ledger entry for the relay.
    pub bond_entry: &'a RelayBondLedgerEntryV1,
    /// Beneficiary account that receives the payout.
    pub beneficiary: AccountId,
    /// Current Unix second at which the report is accepted.
    pub now_unix: u64,
}
impl RelayPayoutService {
    /// Construct a new payout service from a reward engine and treasury ledger helper.
    #[must_use]
    pub fn new(reward_engine: RelayRewardEngine) -> Self {
        let payout_ledger = RelayPayoutLedger::new(reward_engine.config().treasury_account.clone());
        Self {
            budgets: vec![reward_engine.config().clone()],
            reward_engine,
            payout_ledger,
            ledger: RewardLedger::default(),
            disputes: RewardDisputeRegistry::default(),
        }
    }
    /// Rebuild a service from every budget adopted so far, in adoption order.
    /// `approved_budget` independently pins the budget that may process new epochs.
    ///
    /// # Errors
    /// Rejects an unknown pin, an invalid configuration or budgets that cannot share a ledger.
    pub fn with_budgets(
        budgets: Vec<RewardConfig>,
        approved_budget: [u8; 32],
    ) -> Result<Self, PayoutServiceError> {
        let selected = budgets
            .iter()
            .find(|config| config.budget_approval_id == Some(approved_budget))
            .cloned()
            .ok_or(RewardConfigError::BudgetMismatch)?;
        let mut service = Self::new(RelayRewardEngine::new(selected, approved_budget)?);
        let mut remaining = budgets.into_iter();
        service.budgets = remaining.by_ref().take(1).collect();
        for config in &service.budgets {
            config.validate()?;
        }
        for config in remaining {
            service.adopt_budget(config)?;
        }
        Ok(service)
    }
    /// Add the successor of the current budget. Recorded payouts keep their original terms.
    ///
    /// # Errors
    /// Rejects a repeated budget, a different network, chain, epoch width or asset, and a route
    /// that starts at or before an epoch already recorded for its relay.
    pub fn adopt_budget(&mut self, config: RewardConfig) -> Result<(), PayoutServiceError> {
        config.validate()?;
        for known in &self.budgets {
            let (old, new) = (&known.epoch_policy, &config.epoch_policy);
            if known.budget_approval_id == config.budget_approval_id
                || old.chain_id != new.chain_id
                || old.network_id != new.network_id
                || old.epoch_secs != new.epoch_secs
                || known.policy.bond_asset_id != config.policy.bond_asset_id
            {
                return Err(PayoutServiceError::BudgetSuccession);
            }
        }
        for route in &config.payout_routes {
            let relay = route.bond.relay_id;
            if let Some(recorded) = self
                .ledger
                .entries
                .get(&relay)
                .and_then(|entry| entry.last_epoch)
                && route.first_epoch <= recorded
            {
                return Err(PayoutServiceError::RouteAlreadyPaid {
                    relay,
                    first_epoch: route.first_epoch,
                    recorded,
                });
            }
        }
        self.budgets.push(config);
        Ok(())
    }
    /// Budget that approved a recorded payout.
    fn budget_for(
        &self,
        instruction: &RelayRewardInstructionV1,
    ) -> Result<&RewardConfig, PayoutServiceError> {
        let config = self
            .budgets
            .iter()
            .find(|config| config.budget_approval_id == instruction.budget_approval_id)
            .ok_or(EpochError::Trust)?;
        // A later budget that covers the epoch replaces the earlier terms for it.
        let governing = self
            .budgets
            .iter()
            .rfind(|config| {
                config
                    .payout_route(instruction.relay_id, instruction.epoch)
                    .is_ok()
            })
            .ok_or(EpochError::Trust)?;
        if governing.budget_approval_id != config.budget_approval_id {
            return Err(PayoutServiceError::SupersededBudget {
                relay: instruction.relay_id,
                epoch: instruction.epoch,
            });
        }
        Ok(config)
    }
    /// Access the underlying reward engine.
    #[must_use]
    pub fn reward_engine(&self) -> &RelayRewardEngine {
        &self.reward_engine
    }
    /// Access the ledger helper responsible for converting rewards into transfers.
    #[must_use]
    pub fn payout_ledger(&self) -> &RelayPayoutLedger {
        &self.payout_ledger
    }
    /// Returns the treasury account debited when materialising payouts.
    #[must_use]
    pub fn treasury_account(&self) -> &AccountId {
        self.payout_ledger.treasury_account()
    }
    /// Fetch a snapshot of the reward ledger for the specified relay.
    pub fn ledger_snapshot(
        &self,
        relay_id: RelayId,
    ) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        self.ledger.snapshot(relay_id)
    }
    /// Every transfer the treasury owes: nonzero payouts and dispute credits.
    ///
    /// Outstanding recoveries are absent. Only the relay can sign those.
    pub fn expected_transfers(&self) -> Result<Vec<ExpectedTransfer>, PayoutServiceError> {
        let mut expected = Vec::new();
        for (relay_id, entry) in self.ledger.iter() {
            for (&epoch, record) in &entry.payouts {
                let instruction = &record.instruction;
                let treasury = &self.budget_for(instruction)?.treasury_account;
                let credits = record
                    .adjustments
                    .iter()
                    .filter(|adjustment| adjustment.kind == AdjustmentKind::Credit)
                    .map(|credit| (Some(credit.dispute_id), &credit.amount));
                expected.extend(
                    std::iter::once((None, &instruction.payout_amount))
                        .chain(credits)
                        .filter(|(_, amount)| !amount.is_zero())
                        .map(|(dispute_id, amount)| ExpectedTransfer {
                            relay_id: *relay_id,
                            epoch,
                            dispute_id,
                            amount: amount.clone(),
                            transfer: treasury_transfer(treasury, instruction, amount.clone()),
                        }),
                );
            }
        }
        Ok(expected)
    }
    /// Verify and settle a single closed epoch.
    pub fn process_epoch(
        &mut self,
        report: &FinalizedRelayEpochV1,
        bond_entry: &RelayBondLedgerEntryV1,
        beneficiary: AccountId,
        now_unix: u64,
    ) -> Result<PayoutOutcome, PayoutServiceError> {
        let (relay, epoch) = report.key();
        if let Some(previous) = self.ledger.payout_record(relay, epoch) {
            // Revalidate retries without recording another scoring event or metrics log entry.
            let config = self.budget_for(&previous.instruction)?;
            let (_, digest) = report.verify(
                &config.epoch_policy,
                config.bandwidth_target_bytes,
                config.budget_approval_id.ok_or(EpochError::Trust)?,
                now_unix,
            )?;
            if bond_entry != &config.payout_route(relay, epoch)?.bond
                || beneficiary != previous.instruction.beneficiary
                || recorded_digest(&previous.instruction)? != digest
            {
                return Err(PayoutServiceError::ConflictingEpoch);
            }
            return Err(RewardLedgerError::DuplicateEpoch { relay, epoch }.into());
        }
        let (instruction, metrics) =
            self.reward_engine
                .compute_reward(report, bond_entry, beneficiary, now_unix)?;
        self.record_epoch(instruction, metrics)
    }
    /// Validate the complete batch and reject repeated relay epochs before updating the ledger.
    pub fn process_batch<'a, I>(
        &mut self,
        inputs: I,
    ) -> Result<Vec<PayoutOutcome>, PayoutServiceError>
    where
        I: IntoIterator<Item = PayoutInput<'a>>,
    {
        let mut pending = BTreeMap::new();
        for input in inputs {
            let (relay, epoch) = input.report.key();
            if pending.contains_key(&(epoch, relay))
                || self.ledger.payout_record(relay, epoch).is_some()
            {
                return Err(RewardLedgerError::DuplicateEpoch { relay, epoch }.into());
            }
            pending.insert((epoch, relay), input);
        }
        // Stage the whole batch so a late invalid report or ledger error cannot leave
        // a valid prefix recorded and therefore ineligible on a corrected retry.
        let mut staged = self.clone();
        let outcomes = pending
            .into_values()
            .map(|input| {
                staged.process_epoch(
                    input.report,
                    input.bond_entry,
                    input.beneficiary,
                    input.now_unix,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.ledger = staged.ledger;
        Ok(outcomes)
    }
    fn record_epoch(
        &mut self,
        instruction: RelayRewardInstructionV1,
        metrics: RelayEpochMetricsV1,
    ) -> Result<PayoutOutcome, PayoutServiceError> {
        let treasury = &self.budget_for(&instruction)?.treasury_account;
        let transfer = instruction.to_transfer_instruction(treasury);
        let snapshot = self
            .ledger
            .record_reward(instruction.clone(), transfer.clone())?;
        Ok(PayoutOutcome {
            instruction,
            metrics,
            transfer,
            ledger_snapshot: snapshot,
        })
    }
    /// Restore a previously accepted payout from trusted local ledger state.
    /// This method never emits a transfer for submission.
    pub fn restore_recorded_reward(
        &mut self,
        instruction: RelayRewardInstructionV1,
    ) -> Result<(), PayoutServiceError> {
        let config = self.budget_for(&instruction)?;
        if instruction.payout_asset_id != config.policy.bond_asset_id
            || instruction.payout_amount > config.base_reward
            || instruction.beneficiary
                != config
                    .payout_route(instruction.relay_id, instruction.epoch)?
                    .beneficiary
        {
            return Err(EpochError::Trust.into());
        }
        recorded_digest(&instruction)?;
        let transfer = instruction.to_transfer_instruction(&config.treasury_account);
        self.ledger
            .record_reward(instruction, transfer)
            .map(|_| ())
            .map_err(PayoutServiceError::Ledger)
    }
    /// File a dispute against an epoch payout.
    #[allow(clippy::too_many_arguments)]
    pub fn file_dispute(
        &mut self,
        relay_id: RelayId,
        epoch: u32,
        submitted_by: AccountId,
        requested_amount: Quantity,
        reason: impl Into<String>,
        filed_at_unix: u64,
        requested_adjustment: Option<AdjustmentRequest>,
    ) -> Result<RewardDispute, PayoutServiceError> {
        let reason = reason.into();
        let payout_record = self.ledger.payout_record(relay_id, epoch).ok_or(
            PayoutServiceError::MissingPayoutRecord {
                relay: relay_id,
                epoch,
            },
        )?;
        let norito_record = RelayPayoutLedger::open_dispute(
            payout_record.instruction.clone(),
            requested_amount,
            submitted_by,
            filed_at_unix,
            reason.clone(),
        );
        let filed = self.disputes.file(
            relay_id,
            epoch,
            reason,
            filed_at_unix,
            requested_adjustment,
            norito_record,
        );
        record_dispute_metric("filed");
        Ok(filed)
    }
    /// Reject a dispute without adjusting the ledger.
    pub fn reject_dispute(
        &mut self,
        dispute_id: DisputeId,
        rejected_at_unix: u64,
        notes: impl Into<String>,
    ) -> Result<RewardDispute, PayoutServiceError> {
        let rejected = self
            .disputes
            .reject(dispute_id, rejected_at_unix, notes)
            .map_err(PayoutServiceError::Registry)?;
        record_dispute_metric("rejected");
        Ok(rejected)
    }
    /// Resolve a dispute.
    ///
    /// A credit is limited to what is left of the approved base reward for the epoch. A debit is
    /// recorded as an outstanding recovery and moves nothing.
    pub fn resolve_dispute(
        &mut self,
        dispute_id: DisputeId,
        resolution: DisputeResolution,
        resolved_at_unix: u64,
    ) -> Result<DisputeOutcome, PayoutServiceError> {
        // Stage both state changes so a rejected ledger adjustment does not close
        // the dispute or leave a partially updated ledger behind.
        let mut next_disputes = self.disputes.clone();
        let mut next_ledger = self.ledger.clone();
        let dispute = next_disputes
            .resolve(dispute_id, resolution, resolved_at_unix)
            .map_err(PayoutServiceError::Registry)?;
        let DisputeStatus::Resolved { outcome, .. } = &dispute.status else {
            unreachable!("resolve() always returns a resolved dispute")
        };
        let recorded = self
            .ledger
            .payout_record(dispute.relay_id, dispute.epoch)
            .ok_or(PayoutServiceError::MissingPayoutRecord {
                relay: dispute.relay_id,
                epoch: dispute.epoch,
            })?;
        let budget = self.budget_for(&recorded.instruction)?;
        let adjustment = match (outcome.kind, outcome.amount.clone()) {
            (ResolutionKind::Credit, Some(amount)) => Some((AdjustmentKind::Credit, amount)),
            (ResolutionKind::Debit, Some(amount)) => Some((AdjustmentKind::Debit, amount)),
            _ => None,
        };
        let mut transfer = None;
        if let Some((kind, amount)) = &adjustment {
            next_ledger.apply_adjustment(
                dispute.relay_id,
                dispute.epoch,
                AdjustmentRecord {
                    dispute_id: dispute.id,
                    kind: *kind,
                    amount: amount.clone(),
                    notes: outcome.notes.clone(),
                    applied_at_unix: resolved_at_unix,
                },
                &budget.base_reward,
            )?;
            // The treasury cannot sign for the relay, so a debit has no transfer to issue.
            if *kind == AdjustmentKind::Credit {
                transfer = Some(treasury_transfer(
                    &budget.treasury_account,
                    &recorded.instruction,
                    amount.clone(),
                ));
            }
        }
        let snapshot = next_ledger.snapshot(dispute.relay_id)?;
        let resolution_label = match outcome.kind {
            ResolutionKind::NoChange => "resolved_no_change",
            ResolutionKind::Credit => "resolved_credit",
            ResolutionKind::Debit => "resolved_debit",
        };
        self.disputes = next_disputes;
        self.ledger = next_ledger;
        record_dispute_metric(resolution_label);
        if let Some((kind, amount)) = adjustment {
            let label = match kind {
                AdjustmentKind::Credit => "credit",
                AdjustmentKind::Debit => "recovery",
            };
            record_adjustment_metric(dispute.relay_id, &amount, label);
        }
        Ok(DisputeOutcome {
            dispute,
            ledger_snapshot: snapshot,
            transfer,
        })
    }
    /// Access the internal reward ledger.
    #[must_use]
    pub fn ledger(&self) -> &RewardLedger {
        &self.ledger
    }
    /// Access the dispute registry.
    #[must_use]
    pub fn disputes(&self) -> &RewardDisputeRegistry {
        &self.disputes
    }
    /// Build an earnings dashboard across all tracked relays.
    pub fn earnings_dashboard(&self) -> Result<EarningsDashboard, RewardLedgerError> {
        let mut rows = Vec::new();
        let mut open = 0usize;
        for (relay_id, entry) in self.ledger.iter() {
            let snapshot = entry.snapshot()?;
            let open_disputes = self.disputes.open_count_for_relay(relay_id);
            open += open_disputes;
            let last_transfer = entry.latest_transfer_summary();
            rows.push(EarningsRow::from_snapshot(
                snapshot,
                open_disputes,
                last_transfer,
            ));
        }
        Ok(EarningsDashboard {
            total_relays: rows.len(),
            total_open_disputes: open,
            rows,
        })
    }
}
/// Outcome of a standard payout evaluation.
#[derive(Debug, Clone)]
pub struct PayoutOutcome {
    /// Metrics reconstructed from the signed epoch.
    pub metrics: RelayEpochMetricsV1,
    /// Reward instruction emitted by the incentive calculator.
    pub instruction: RelayRewardInstructionV1,
    /// Transfer instruction debiting the treasury account.
    pub transfer: InstructionBox,
    /// Ledger snapshot after recording the payout.
    pub ledger_snapshot: RewardLedgerSnapshot,
}
/// Result of resolving a dispute.
#[derive(Debug, Clone)]
pub struct DisputeOutcome {
    /// Updated dispute entry.
    pub dispute: RewardDispute,
    /// Ledger snapshot after applying adjustments.
    pub ledger_snapshot: RewardLedgerSnapshot,
    /// Transfer for a credit. A debit has none.
    pub transfer: Option<InstructionBox>,
}
/// Summary of a treasury transfer associated with a payout or dispute resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferSummary {
    /// Epoch associated with the payout record.
    pub epoch: u32,
    /// Asset identifier debited for the transfer (includes source account).
    pub source_asset: AssetId,
    /// Account receiving the transfer.
    pub destination: AccountId,
    /// Amount of XOR moved as part of the transfer.
    pub amount: Quantity,
}
/// Transfer that the payout ledger expects the treasury to have made.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpectedTransfer {
    /// Relay that earned the payout.
    pub relay_id: RelayId,
    /// Epoch of the payout or of the disputed payout.
    pub epoch: u32,
    /// Dispute that granted a credit. `None` for the payout itself.
    pub dispute_id: Option<DisputeId>,
    /// Exact amount.
    pub amount: Quantity,
    /// Exact ledger instruction.
    pub transfer: InstructionBox,
}
/// Quantity-to-nanos conversion failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantityToNanosError {
    /// The amount was too wide to view as an unsigned mantissa.
    TooWideMantissa,
    /// Scaling the amount to nanos required an unrepresentable power of ten.
    ScaleOverflow,
    /// The quantity has nonzero precision below one nano-unit.
    InexactNanos,
    /// Scaling the amount to nanos overflowed `u128`.
    NanosOverflow,
}
/// Aggregated dashboard surfaced to operators and oversight tooling.
#[derive(Debug, Clone)]
pub struct EarningsDashboard {
    /// Number of relays tracked in the ledger.
    pub total_relays: usize,
    /// Total count of open disputes.
    pub total_open_disputes: usize,
    /// Per-relay rows.
    pub rows: Vec<EarningsRow>,
}
/// Per-relay dashboard entry summarising payouts and adjustments.
#[derive(Debug, Clone)]
pub struct EarningsRow {
    /// Relay identifier.
    pub relay_id: RelayId,
    /// Total XOR released via standard payouts.
    pub total_paid: Quantity,
    /// Additional XOR awarded through dispute credits.
    pub total_rebated: Quantity,
    /// XOR the relay still owes after debit resolutions. Nothing has been collected.
    pub outstanding_recovery: Quantity,
    /// XOR issued to the relay (`paid + rebated`).
    pub net_paid: Quantity,
    /// Number of epochs recorded for the relay.
    pub epochs_recorded: usize,
    /// Most recent epoch in the ledger.
    pub last_epoch: Option<u32>,
    /// Reward score observed for the most recent payout.
    pub last_reward_score: Option<u64>,
    /// Number of open disputes for the relay.
    pub open_disputes: usize,
    /// Latest treasury transfer recorded for the relay (if available).
    pub last_transfer: Option<TransferSummary>,
}
impl EarningsRow {
    fn from_snapshot(
        snapshot: RewardLedgerSnapshot,
        open_disputes: usize,
        last_transfer: Option<TransferSummary>,
    ) -> Self {
        Self {
            relay_id: snapshot.relay_id,
            total_paid: snapshot.total_paid,
            total_rebated: snapshot.total_rebated,
            outstanding_recovery: snapshot.outstanding_recovery,
            net_paid: snapshot.net_paid,
            epochs_recorded: snapshot.epochs_recorded,
            last_epoch: snapshot.last_epoch,
            last_reward_score: snapshot.last_reward_score,
            open_disputes,
            last_transfer,
        }
    }
}
/// Errors surfaced by the payout service.
#[derive(Debug, Error)]
pub enum PayoutServiceError {
    /// The submitted relay epoch failed authentication or measurement verification.
    #[error(transparent)]
    Epoch(#[from] EpochError),
    /// A budget configuration is invalid or does not match the pin.
    #[error(transparent)]
    Config(#[from] RewardConfigError),
    /// A successor budget repeats a digest or changes the network, epoch width or asset.
    #[error("budget cannot follow the recorded budgets on this ledger")]
    BudgetSuccession,
    /// A successor budget would pay an epoch again.
    #[error(
        "route for relay {relay:?} starts at epoch {first_epoch}, but epoch {recorded} is already recorded"
    )]
    RouteAlreadyPaid {
        /// Relay identifier.
        relay: RelayId,
        /// First epoch of the proposed route.
        first_epoch: u32,
        /// Latest epoch recorded for the relay.
        recorded: u32,
    },
    /// The epoch belongs to a budget adopted later than the selected one.
    #[error("a later budget covers relay {relay:?} epoch {epoch}")]
    SupersededBudget {
        /// Relay identifier.
        relay: RelayId,
        /// Epoch number.
        epoch: u32,
    },
    /// The ledger already contains a different reward for this relay epoch.
    #[error("conflicting finalized reward for a recorded relay epoch")]
    ConflictingEpoch,
    /// Dispute registry rejected the operation.
    #[error("dispute registry error: {0}")]
    Registry(#[from] DisputeRegistryError),
    /// Ledger operation failed (overflow, missing epoch, insufficient funds).
    #[error("reward ledger error: {0}")]
    Ledger(#[from] RewardLedgerError),
    /// Dispute references an epoch without a recorded payout.
    #[error("payout record missing for relay {relay:?} epoch {epoch}")]
    MissingPayoutRecord {
        /// Relay identifier.
        relay: RelayId,
        /// Epoch number.
        epoch: u32,
    },
}
/// Ledger aggregating payouts and adjustments per relay.
#[derive(Debug, Clone, Default)]
pub struct RewardLedger {
    entries: BTreeMap<RelayId, RewardLedgerEntry>,
}
impl RewardLedger {
    fn record_reward(
        &mut self,
        instruction: RelayRewardInstructionV1,
        transfer: InstructionBox,
    ) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        let relay = instruction.relay_id;
        let entry = self
            .entries
            .entry(relay)
            .or_insert_with(|| RewardLedgerEntry::new(relay));
        entry.record(PayoutRecord::new(instruction, transfer))?;
        entry.snapshot()
    }
    fn apply_adjustment(
        &mut self,
        relay: RelayId,
        epoch: u32,
        adjustment: AdjustmentRecord,
        base_reward: &Quantity,
    ) -> Result<(), RewardLedgerError> {
        self.entries
            .get_mut(&relay)
            .ok_or(RewardLedgerError::UnknownRelay { relay })?
            .apply_adjustment(epoch, adjustment, base_reward)
    }
    fn snapshot(&self, relay: RelayId) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        self.entries
            .get(&relay)
            .ok_or(RewardLedgerError::UnknownRelay { relay })?
            .snapshot()
    }
    fn payout_record(&self, relay: RelayId, epoch: u32) -> Option<&PayoutRecord> {
        self.entries.get(&relay)?.payouts.get(&epoch)
    }
    fn iter(&self) -> impl Iterator<Item = (&RelayId, &RewardLedgerEntry)> {
        self.entries.iter()
    }
}
/// Snapshot of a relay's ledger entry.
#[derive(Debug, Clone)]
pub struct RewardLedgerSnapshot {
    pub relay_id: RelayId,
    pub total_paid: Quantity,
    pub total_rebated: Quantity,
    /// XOR the relay still owes after debit resolutions. Nothing has been collected.
    pub outstanding_recovery: Quantity,
    /// XOR issued to the relay (`paid + rebated`).
    pub net_paid: Quantity,
    pub epochs_recorded: usize,
    pub last_epoch: Option<u32>,
    pub last_reward_score: Option<u64>,
}
/// Ledger-level failures.
#[derive(Debug, Error)]
pub enum RewardLedgerError {
    /// Duplicate payout recorded for the same epoch.
    #[error("duplicate payout entry for relay {relay:?} epoch {epoch}")]
    DuplicateEpoch { relay: RelayId, epoch: u32 },
    /// Numeric overflow while updating totals.
    #[error("numeric overflow while updating reward ledger")]
    NumericOverflow,
    /// Relay identifier unknown to the ledger.
    #[error("relay {relay:?} not present in reward ledger")]
    UnknownRelay { relay: RelayId },
    /// Epoch missing when applying an adjustment.
    #[error("relay {relay:?} has no payout for epoch {epoch}")]
    UnknownEpoch { relay: RelayId, epoch: u32 },
    /// A credit or debit must move a positive amount.
    #[error("zero adjustment for relay {relay:?} epoch {epoch}")]
    ZeroAdjustment { relay: RelayId, epoch: u32 },
    /// The payout plus credits may not exceed the approved base reward.
    #[error(
        "credit of {requested} exceeds the {remaining} left in the approved base reward for relay {relay:?} epoch {epoch}"
    )]
    CreditExceedsBudget {
        relay: RelayId,
        epoch: u32,
        requested: Quantity,
        /// Approved base reward not yet issued for the epoch.
        remaining: Quantity,
    },
    /// A recovery may not exceed what the relay received and does not already owe.
    #[error(
        "recovery of {requested} exceeds the {available} paid for relay {relay:?} epoch {epoch}"
    )]
    RecoveryExceedsPaid {
        relay: RelayId,
        epoch: u32,
        requested: Quantity,
        /// Issued amount not yet marked for recovery.
        available: Quantity,
    },
}
#[derive(Debug, Clone)]
struct RewardLedgerEntry {
    relay_id: RelayId,
    payouts: BTreeMap<u32, PayoutRecord>,
    total_paid: Quantity,
    total_rebated: Quantity,
    outstanding_recovery: Quantity,
    epochs_recorded: usize,
    last_epoch: Option<u32>,
    last_reward_score: Option<u64>,
}
impl RewardLedgerEntry {
    fn new(relay_id: RelayId) -> Self {
        Self {
            relay_id,
            payouts: BTreeMap::new(),
            total_paid: Quantity::zero(),
            total_rebated: Quantity::zero(),
            outstanding_recovery: Quantity::zero(),
            epochs_recorded: 0,
            last_epoch: None,
            last_reward_score: None,
        }
    }
    fn record(&mut self, record: PayoutRecord) -> Result<(), RewardLedgerError> {
        let epoch = record.instruction.epoch;
        if self.payouts.contains_key(&epoch) {
            return Err(RewardLedgerError::DuplicateEpoch {
                relay: self.relay_id,
                epoch,
            });
        }
        let reward_score = record.instruction.reward_score;
        let payout_amount = record.instruction.payout_amount.clone();
        self.total_paid = self
            .total_paid
            .checked_add(&payout_amount)
            .map_err(|_| RewardLedgerError::NumericOverflow)?;
        self.payouts.insert(epoch, record);
        self.epochs_recorded = self.epochs_recorded.saturating_add(1);
        if self.last_epoch.is_none_or(|last| epoch > last) {
            self.last_epoch = Some(epoch);
            self.last_reward_score = Some(reward_score);
        }
        Ok(())
    }
    fn apply_adjustment(
        &mut self,
        epoch: u32,
        adjustment: AdjustmentRecord,
        base_reward: &Quantity,
    ) -> Result<(), RewardLedgerError> {
        let relay = self.relay_id;
        let record = self
            .payouts
            .get_mut(&epoch)
            .ok_or(RewardLedgerError::UnknownEpoch { relay, epoch })?;
        let amount = adjustment.amount.clone();
        if amount.is_zero() {
            return Err(RewardLedgerError::ZeroAdjustment { relay, epoch });
        }
        let paid = record
            .adjusted(AdjustmentKind::Credit)?
            .checked_add(&record.instruction.payout_amount)
            .map_err(|_| RewardLedgerError::NumericOverflow)?;
        match adjustment.kind {
            AdjustmentKind::Credit => {
                let remaining = base_reward.checked_sub(&paid).unwrap_or_default();
                if amount > remaining {
                    return Err(RewardLedgerError::CreditExceedsBudget {
                        relay,
                        epoch,
                        requested: amount,
                        remaining,
                    });
                }
                self.total_rebated = self
                    .total_rebated
                    .checked_add(&amount)
                    .map_err(|_| RewardLedgerError::NumericOverflow)?;
            }
            AdjustmentKind::Debit => {
                let available = paid
                    .checked_sub(&record.adjusted(AdjustmentKind::Debit)?)
                    .unwrap_or_default();
                if amount > available {
                    return Err(RewardLedgerError::RecoveryExceedsPaid {
                        relay,
                        epoch,
                        requested: amount,
                        available,
                    });
                }
                self.outstanding_recovery = self
                    .outstanding_recovery
                    .checked_add(&amount)
                    .map_err(|_| RewardLedgerError::NumericOverflow)?;
            }
        }
        record.adjustments.push(adjustment);
        Ok(())
    }
    fn snapshot(&self) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        Ok(RewardLedgerSnapshot {
            relay_id: self.relay_id,
            total_paid: self.total_paid.clone(),
            total_rebated: self.total_rebated.clone(),
            outstanding_recovery: self.outstanding_recovery.clone(),
            net_paid: self
                .total_paid
                .checked_add(&self.total_rebated)
                .map_err(|_| RewardLedgerError::NumericOverflow)?,
            epochs_recorded: self.epochs_recorded,
            last_epoch: self.last_epoch,
            last_reward_score: self.last_reward_score,
        })
    }
    fn latest_transfer_summary(&self) -> Option<TransferSummary> {
        let (&epoch, record) = self.payouts.iter().next_back()?;
        record.transfer_summary(epoch)
    }
}
#[derive(Debug, Clone)]
struct PayoutRecord {
    instruction: RelayRewardInstructionV1,
    transfer: InstructionBox,
    adjustments: Vec<AdjustmentRecord>,
}
impl PayoutRecord {
    fn new(instruction: RelayRewardInstructionV1, transfer: InstructionBox) -> Self {
        Self {
            instruction,
            transfer,
            adjustments: Vec::new(),
        }
    }
    /// Sum of the adjustments of one kind.
    fn adjusted(&self, kind: AdjustmentKind) -> Result<Quantity, RewardLedgerError> {
        self.adjustments
            .iter()
            .filter(|adjustment| adjustment.kind == kind)
            .try_fold(Quantity::zero(), |total, adjustment| {
                total.checked_add(&adjustment.amount)
            })
            .map_err(|_| RewardLedgerError::NumericOverflow)
    }
    fn transfer_summary(&self, epoch: u32) -> Option<TransferSummary> {
        let transfer_box = self.transfer.as_any().downcast_ref::<TransferBox>()?;
        let TransferBox::Asset(transfer) = transfer_box else {
            return None;
        };
        Some(TransferSummary {
            epoch,
            source_asset: transfer.source().clone(),
            destination: transfer.destination().clone(),
            amount: transfer.object().clone(),
        })
    }
}
/// Adjustment recorded against a payout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjustmentRecord {
    pub dispute_id: DisputeId,
    pub kind: AdjustmentKind,
    pub amount: Quantity,
    pub notes: String,
    pub applied_at_unix: u64,
}
/// Direction of an adjustment applied to a payout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustmentKind {
    /// Treasury credited additional XOR.
    Credit,
    /// The relay owes XOR back. The treasury cannot collect it by itself.
    Debit,
}
/// Adjustment requested by the dispute filer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjustmentRequest {
    pub kind: AdjustmentKind,
    pub amount: Quantity,
}
/// Record describing a lifecycle-managed dispute.
#[derive(Debug, Clone)]
pub struct RewardDispute {
    pub id: DisputeId,
    pub relay_id: RelayId,
    pub epoch: u32,
    pub filed_at_unix: u64,
    pub reason: String,
    pub requested_adjustment: Option<AdjustmentRequest>,
    pub status: DisputeStatus,
    /// Position among closed disputes. Replay must follow it, because each adjustment depends
    /// on the earlier ones.
    pub closed_sequence: Option<u64>,
    pub norito_record: RelayRewardDisputeV1,
}
impl RewardDispute {
    /// Access the Norito dispute record for persistence.
    #[must_use]
    pub fn norito_record(&self) -> &RelayRewardDisputeV1 {
        &self.norito_record
    }
}
/// Status of a dispute in the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisputeStatus {
    /// Dispute awaits review.
    Open,
    /// Dispute resolved with a given outcome.
    Resolved {
        resolved_at_unix: u64,
        outcome: ResolvedDispute,
    },
    /// Dispute rejected with an explanation.
    Rejected {
        rejected_at_unix: u64,
        notes: String,
    },
}
/// Outcome registered when closing a dispute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDispute {
    pub kind: ResolutionKind,
    pub amount: Option<Quantity>,
    pub notes: String,
}
/// Resolution direction used when closing a dispute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionKind {
    /// No ledger changes required.
    NoChange,
    /// Additional XOR credited to the relay.
    Credit,
    /// XOR recorded as owed by the relay.
    Debit,
}
/// Operator-supplied resolution payload.
#[derive(Debug, Clone)]
pub enum DisputeResolution {
    /// Close without modifications.
    NoChange { notes: String },
    /// Credit the relay with additional XOR.
    Credit { amount: Quantity, notes: String },
    /// Record XOR that the relay owes back.
    Debit { amount: Quantity, notes: String },
}
/// Registry tracking disputes keyed by identifier and relay.
#[derive(Debug, Default, Clone)]
pub struct RewardDisputeRegistry {
    disputes: BTreeMap<DisputeId, RewardDispute>,
    disputes_by_relay: BTreeMap<RelayId, BTreeSet<DisputeId>>,
    next_id: DisputeId,
    closed: u64,
}
impl RewardDisputeRegistry {
    fn file(
        &mut self,
        relay_id: RelayId,
        epoch: u32,
        reason: String,
        filed_at_unix: u64,
        requested_adjustment: Option<AdjustmentRequest>,
        norito_record: RelayRewardDisputeV1,
    ) -> RewardDispute {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let dispute = RewardDispute {
            id,
            relay_id,
            epoch,
            filed_at_unix,
            reason,
            requested_adjustment,
            status: DisputeStatus::Open,
            closed_sequence: None,
            norito_record,
        };
        self.disputes.insert(id, dispute.clone());
        self.disputes_by_relay
            .entry(relay_id)
            .or_default()
            .insert(id);
        dispute
    }
    fn resolve(
        &mut self,
        dispute_id: DisputeId,
        resolution: DisputeResolution,
        resolved_at_unix: u64,
    ) -> Result<RewardDispute, DisputeRegistryError> {
        let dispute = self
            .disputes
            .get_mut(&dispute_id)
            .ok_or(DisputeRegistryError::UnknownDispute { dispute_id })?;
        if !matches!(dispute.status, DisputeStatus::Open) {
            return Err(DisputeRegistryError::DisputeClosed { dispute_id });
        }
        let outcome = match resolution {
            DisputeResolution::NoChange { notes } => ResolvedDispute {
                kind: ResolutionKind::NoChange,
                amount: None,
                notes,
            },
            DisputeResolution::Credit { amount, notes } => ResolvedDispute {
                kind: ResolutionKind::Credit,
                amount: Some(amount),
                notes,
            },
            DisputeResolution::Debit { amount, notes } => ResolvedDispute {
                kind: ResolutionKind::Debit,
                amount: Some(amount),
                notes,
            },
        };
        dispute.status = DisputeStatus::Resolved {
            resolved_at_unix,
            outcome: outcome.clone(),
        };
        dispute.closed_sequence = Some(self.closed);
        self.closed += 1;
        dispute.norito_record.status = RelayRewardDisputeStatusV1::Accepted;
        dispute.norito_record.resolution_metadata = resolution_metadata(&outcome, resolved_at_unix);
        if let Some(active) = self.disputes_by_relay.get_mut(&dispute.relay_id) {
            active.remove(&dispute_id);
        }
        Ok(dispute.clone())
    }
    fn reject(
        &mut self,
        dispute_id: DisputeId,
        rejected_at_unix: u64,
        notes: impl Into<String>,
    ) -> Result<RewardDispute, DisputeRegistryError> {
        let dispute = self
            .disputes
            .get_mut(&dispute_id)
            .ok_or(DisputeRegistryError::UnknownDispute { dispute_id })?;
        if !matches!(dispute.status, DisputeStatus::Open) {
            return Err(DisputeRegistryError::DisputeClosed { dispute_id });
        }
        let notes = notes.into();
        dispute.status = DisputeStatus::Rejected {
            rejected_at_unix,
            notes: notes.clone(),
        };
        dispute.closed_sequence = Some(self.closed);
        self.closed += 1;
        dispute.norito_record.status = RelayRewardDisputeStatusV1::Rejected;
        dispute.norito_record.resolution_metadata = rejection_metadata(&notes, rejected_at_unix);
        if let Some(active) = self.disputes_by_relay.get_mut(&dispute.relay_id) {
            active.remove(&dispute_id);
        }
        Ok(dispute.clone())
    }
    fn open_count_for_relay(&self, relay_id: &RelayId) -> usize {
        self.disputes_by_relay
            .get(relay_id)
            .map(|set| set.len())
            .unwrap_or_default()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&DisputeId, &RewardDispute)> {
        self.disputes.iter()
    }
}
/// Errors surfaced by the dispute registry.
#[derive(Debug, Error)]
pub enum DisputeRegistryError {
    /// Dispute identifier unknown to the registry.
    #[error("unknown dispute id {dispute_id}")]
    UnknownDispute { dispute_id: DisputeId },
    /// Attempted to mutate an already closed dispute.
    #[error("dispute {dispute_id} is already closed")]
    DisputeClosed { dispute_id: DisputeId },
}
fn recorded_digest(instruction: &RelayRewardInstructionV1) -> Result<[u8; 32], EpochError> {
    let name = Name::from_str("finalized_epoch_digest").map_err(|_| EpochError::Trust)?;
    let digest = instruction
        .metadata
        .get(&name)
        .and_then(|value| value.try_into_any::<String>().ok())
        .ok_or(EpochError::Trust)?;
    let mut result = [0; 32];
    hex::decode_to_slice(&digest, &mut result).map_err(|_| EpochError::Trust)?;
    if result == [0; 32] || hex_encode(result) != digest {
        return Err(EpochError::Trust);
    }
    Ok(result)
}
fn metadata_insert(metadata: &mut Metadata, key: &str, value: impl Into<Json>) {
    if let Ok(name) = Name::from_str(key) {
        metadata.insert(name, value);
    }
}
fn resolution_metadata(outcome: &ResolvedDispute, timestamp: u64) -> Metadata {
    let mut metadata = Metadata::default();
    metadata_insert(
        &mut metadata,
        "resolution_kind",
        Json::new(match outcome.kind {
            ResolutionKind::NoChange => "no_change",
            ResolutionKind::Credit => "credit",
            ResolutionKind::Debit => "debit",
        }),
    );
    if let Some(amount) = &outcome.amount {
        metadata_insert(
            &mut metadata,
            "resolution_amount",
            Json::new(amount.to_string()),
        );
    }
    metadata_insert(
        &mut metadata,
        "resolution_notes",
        Json::new(outcome.notes.clone()),
    );
    metadata_insert(&mut metadata, "resolved_at_unix", Json::new(timestamp));
    metadata
}
fn rejection_metadata(notes: &str, timestamp: u64) -> Metadata {
    let mut metadata = Metadata::default();
    metadata_insert(&mut metadata, "resolution_kind", Json::new("rejected"));
    metadata_insert(
        &mut metadata,
        "resolution_notes",
        Json::new(notes.to_owned()),
    );
    metadata_insert(&mut metadata, "resolved_at_unix", Json::new(timestamp));
    metadata
}
fn treasury_transfer(
    treasury: &AccountId,
    instruction: &RelayRewardInstructionV1,
    amount: Quantity,
) -> InstructionBox {
    let source = AssetId::new(instruction.payout_asset_id.clone(), treasury.clone());
    Transfer::asset_quantity(source, amount, instruction.beneficiary.clone()).into()
}
fn record_dispute_metric(action: &str) {
    if let Some(metrics) = iroha_telemetry::metrics::global() {
        metrics.inc_soranet_dispute(action);
    }
}
fn record_adjustment_metric(relay_id: RelayId, amount: &Quantity, kind: &str) {
    if let Some(metrics) = iroha_telemetry::metrics::global()
        && let Ok(nanos) = quantity_to_nanos(amount)
    {
        metrics.record_soranet_adjustment(&hex_encode(relay_id), nanos, kind);
    }
}
fn quantity_to_nanos(amount: &Quantity) -> Result<u128, QuantityToNanosError> {
    let scale = amount.scale();
    let mantissa = amount
        .as_numeric()
        .try_mantissa_u128()
        .ok_or(QuantityToNanosError::TooWideMantissa)?;
    if scale >= 9 {
        let divisor = 10u128
            .checked_pow(scale.saturating_sub(9))
            .ok_or(QuantityToNanosError::ScaleOverflow)?;
        if mantissa % divisor != 0 {
            return Err(QuantityToNanosError::InexactNanos);
        }
        Ok(mantissa / divisor)
    } else {
        let multiplier = 10u128
            .checked_pow(9 - scale)
            .ok_or(QuantityToNanosError::ScaleOverflow)?;
        mantissa
            .checked_mul(multiplier)
            .ok_or(QuantityToNanosError::NanosOverflow)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::incentives::{RelayPayoutRouteV1, RewardConfig};
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        account::AccountId,
        asset::{AssetDefinitionId, AssetId},
        soranet::incentives::RelayBondPolicyV1,
    };
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::name::Name;
    use std::sync::Arc;
    fn quantity(value: u32) -> Quantity {
        Quantity::from(value)
    }
    fn asset_id() -> AssetDefinitionId {
        let domain = DomainId::try_new("sora", "universal").expect("domain id");
        let name = Name::from_str("xor").expect("asset name");
        AssetDefinitionId::derive_from_components(domain, name)
    }
    fn budget_id() -> [u8; 32] {
        reward_config().budget_digest().unwrap()
    }
    fn account_keypair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive treasury account fixture key")
    }
    fn account(seed: u8) -> AccountId {
        let (public_key, _) = account_keypair(seed).into_parts();
        AccountId::new(public_key)
    }
    fn telemetry_handle() -> Arc<iroha_telemetry::metrics::Metrics> {
        if let Some(existing) = iroha_telemetry::metrics::global() {
            existing.clone()
        } else {
            let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
            let _ = iroha_telemetry::metrics::install_global(metrics.clone());
            metrics
        }
    }
    fn bond_entry(amount: u32) -> RelayBondLedgerEntryV1 {
        RelayBondLedgerEntryV1 {
            relay_id: [0xAB; 32],
            bonded_amount: quantity(amount),
            bond_asset_id: asset_id(),
            bonded_since_unix: 1,
            exit_capable: true,
        }
    }
    fn metrics(epoch: u32, bandwidth: u128) -> FinalizedRelayEpochV1 {
        crate::incentives::finalized::fixtures::report([0xAB; 32], epoch, bandwidth, budget_id())
    }
    fn reward_config() -> RewardConfig {
        let policy = RelayBondPolicyV1 {
            minimum_exit_bond: quantity(500),
            bond_asset_id: asset_id(),
            uptime_floor_per_mille: 900,
        };
        let mut payout_routes: Vec<_> = (1_u8..=30)
            .map(|epoch| RelayPayoutRouteV1 {
                first_epoch: epoch.into(),
                last_epoch: epoch.into(),
                bond: bond_entry(1_000),
                beneficiary: account(if epoch == 6 { 5 } else { epoch }),
            })
            .collect();
        let mut alternate_bond = bond_entry(1_000);
        alternate_bond.relay_id = [0xCD; 32];
        payout_routes.push(RelayPayoutRouteV1 {
            first_epoch: 20,
            last_epoch: 20,
            bond: alternate_bond,
            beneficiary: account(16),
        });
        RewardConfig {
            treasury_account: account(42),
            payout_routes,
            epoch_policy: crate::incentives::finalized::fixtures::policy(),
            policy,
            base_reward: quantity(100),
            uptime_weight_per_mille: 500,
            bandwidth_weight_per_mille: 500,
            compliance_penalty_basis_points: 0,
            bandwidth_target_bytes: 1_000,
            budget_approval_id: None,
            metrics_log_path: None,
        }
    }
    fn reward_engine() -> RelayRewardEngine {
        let mut config = reward_config();
        let digest = config.budget_digest().unwrap();
        config.budget_approval_id = Some(digest);
        RelayRewardEngine::new(config, digest).expect("valid reward config")
    }
    fn payout_service() -> (RelayPayoutService, AccountId) {
        let treasury = account(42);
        let service = RelayPayoutService::new(reward_engine());
        (service, treasury)
    }
    #[test]
    fn account_helper_uses_checked_seed_derivation() {
        let account = account(42);
        let expected = AccountId::new(account_keypair(42).public_key().clone());
        assert_eq!(account, expected);
    }
    #[test]
    fn independent_budget_pin_binds_authorities_scoring_and_payment_routes() {
        let mut config = reward_config();
        let approved = config.budget_digest().unwrap();
        config.budget_approval_id = Some(approved);
        assert!(RelayRewardEngine::new(config.clone(), approved).is_ok());
        let substitutions: [fn(&mut RewardConfig); 5] = [
            |cfg| cfg.epoch_policy.auditor = account_keypair(88).public_key().clone(),
            |cfg| cfg.base_reward = quantity(200),
            |cfg| cfg.treasury_account = account(88),
            |cfg| cfg.payout_routes[0].beneficiary = account(88),
            |cfg| cfg.payout_routes[0].bond = bond_entry(1_001),
        ];
        for substitute in substitutions {
            let mut replaced = config.clone();
            substitute(&mut replaced);
            assert!(replaced.validate().is_err());
            replaced.budget_approval_id = Some(replaced.budget_digest().unwrap());
            assert!(replaced.validate().is_ok());
            assert!(RelayRewardEngine::new(replaced, approved).is_err());
        }
        let mut overlap = config.clone();
        overlap.payout_routes[0].last_epoch = 2;
        assert!(overlap.budget_digest().is_err());
        config.payout_routes[0].beneficiary = AccountId::new(config.epoch_policy.auditor.clone());
        assert!(config.budget_digest().is_err());
    }
    #[test]
    fn approved_report_cannot_be_redirected_or_replayed_to_another_beneficiary() {
        let (mut service, _) = payout_service();
        let epoch = metrics(1, 1_000);
        let bond = bond_entry(1_000);
        assert!(
            service
                .process_epoch(&epoch, &bond, account(2), 200_000)
                .is_err()
        );
        assert!(
            service
                .process_epoch(&epoch, &bond_entry(1_001), account(1), 200_000)
                .is_err()
        );
        assert!(
            service
                .process_epoch(&metrics(31, 1_000), &bond, account(1), 200_000)
                .is_err()
        );
        assert!(service.ledger_snapshot(epoch.key().0).is_err());
        let mut paid = service
            .process_epoch(&epoch, &bond, account(1), 200_000)
            .unwrap()
            .instruction;
        assert!(matches!(
            service.process_epoch(&epoch, &bond_entry(1_001), account(1), 200_000),
            Err(PayoutServiceError::ConflictingEpoch)
        ));
        paid.beneficiary = account(2);
        let (mut restarted, _) = payout_service();
        assert!(restarted.restore_recorded_reward(paid).is_err());
        assert!(restarted.ledger_snapshot(epoch.key().0).is_err());
    }
    #[test]
    fn process_epoch_records_payout() {
        let (mut service, _) = payout_service();
        let metrics = metrics(1, 1_000);
        let bond = bond_entry(1_000);
        let outcome = service
            .process_epoch(&metrics, &bond, account(1), 200_000)
            .expect("payout recorded");
        assert_eq!(outcome.instruction.payout_amount, quantity(100));
        assert_eq!(outcome.ledger_snapshot.total_paid, quantity(100));
        assert_eq!(outcome.ledger_snapshot.net_paid, quantity(100));
    }
    #[test]
    fn process_batch_is_order_independent_and_rejects_conflicting_epochs_before_payment() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        let first = metrics(2, 900);
        let conflict = metrics(2, 1_100);
        let next = metrics(3, 1_200);
        let input = |report| PayoutInput {
            report,
            bond_entry: &bond,
            beneficiary: account(report.key().1 as u8),
            now_unix: 200_000,
        };
        for batch in [[&first, &conflict], [&conflict, &first]] {
            assert!(service.process_batch(batch.map(input)).is_err());
            assert!(service.ledger_snapshot(first.key().0).is_err());
        }
        let mut wrong_bond = bond.clone();
        wrong_bond.relay_id = [7; 32];
        let mut late_error = input(&next);
        late_error.bond_entry = &wrong_bond;
        assert!(service.process_batch([input(&first), late_error]).is_err());
        assert!(service.ledger_snapshot(first.key().0).is_err());
        assert!(matches!(
            service.process_epoch(&first, &wrong_bond, account(2), 200_000),
            Err(PayoutServiceError::Epoch(EpochError::Relay))
        ));
        let outcomes = service
            .process_batch([input(&next), input(&first)])
            .unwrap();
        assert_eq!(outcomes[0].instruction.epoch, 2);
        assert_eq!(outcomes[1].instruction.epoch, 3);
    }
    #[test]
    fn late_epochs_and_restart_keep_the_latest_score_and_exact_commitment() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        let last = metrics(3, 1_000);
        let latest = service
            .process_epoch(&last, &bond, account(3), 20_000)
            .unwrap();
        let earlier = service
            .process_epoch(&metrics(1, 100), &bond, account(1), 20_000)
            .unwrap();
        assert_eq!(earlier.ledger_snapshot.last_epoch, Some(3));
        assert_eq!(
            earlier.ledger_snapshot.last_reward_score,
            Some(latest.instruction.reward_score)
        );

        let (mut restarted, _) = payout_service();
        let mut invalid = latest.instruction.clone();
        invalid.metadata = Metadata::default();
        assert!(restarted.restore_recorded_reward(invalid).is_err());
        let mut other_budget = latest.instruction.clone();
        other_budget.budget_approval_id = Some([0; 32]);
        assert!(restarted.restore_recorded_reward(other_budget).is_err());
        // An edited ledger cannot restore more than the budget allows for one epoch.
        let mut inflated = latest.instruction.clone();
        inflated.payout_amount = restarted
            .reward_engine()
            .config()
            .base_reward
            .checked_add(&"0.000000001".parse().unwrap())
            .unwrap();
        assert!(restarted.restore_recorded_reward(inflated).is_err());
        restarted
            .restore_recorded_reward(earlier.instruction)
            .unwrap();
        restarted
            .restore_recorded_reward(latest.instruction)
            .unwrap();
        assert!(matches!(
            restarted.process_epoch(&last, &bond, account(3), 20_000),
            Err(PayoutServiceError::Ledger(
                RewardLedgerError::DuplicateEpoch { .. }
            ))
        ));
        assert!(matches!(
            restarted.process_epoch(&metrics(3, 1_001), &bond, account(3), 20_000),
            Err(PayoutServiceError::ConflictingEpoch)
        ));
    }
    #[test]
    fn process_batch_records_multiple_epochs() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        let first = metrics(2, 900);
        let second = metrics(3, 1_200);
        let outcomes = service
            .process_batch([
                PayoutInput {
                    report: &first,
                    bond_entry: &bond,
                    beneficiary: account(2),
                    now_unix: 200_000,
                },
                PayoutInput {
                    report: &second,
                    bond_entry: &bond,
                    beneficiary: account(3),
                    now_unix: 200_000,
                },
            ])
            .expect("batch processed");
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0].instruction.epoch, first.key().1);
        assert_eq!(outcomes[1].instruction.epoch, second.key().1);
        let snapshot = service
            .ledger_snapshot(first.key().0)
            .expect("ledger snapshot");
        assert_eq!(snapshot.epochs_recorded, 2);
        assert!(!snapshot.net_paid.is_zero());
    }
    #[test]
    fn credit_resolution_emits_transfer() {
        let (mut service, treasury) = payout_service();
        let metrics = metrics(2, 500);
        let bond = bond_entry(1_000);
        let beneficiary = account(2);
        service
            .process_epoch(&metrics, &bond, beneficiary.clone(), 200_000)
            .expect("payout recorded");
        let dispute = service
            .file_dispute(
                [0xAB; 32],
                2,
                account(9),
                quantity(125),
                "missing bytes",
                50,
                Some(AdjustmentRequest {
                    kind: AdjustmentKind::Credit,
                    amount: quantity(25),
                }),
            )
            .expect("dispute filed");
        assert_eq!(
            dispute.norito_record().status,
            RelayRewardDisputeStatusV1::Pending
        );
        let outcome = service
            .resolve_dispute(
                dispute.id,
                DisputeResolution::Credit {
                    amount: quantity(25),
                    notes: "approved".into(),
                },
                60,
            )
            .expect("resolution succeeds");
        assert!(outcome.transfer.is_some());
        assert_eq!(
            outcome.dispute.norito_record.status,
            RelayRewardDisputeStatusV1::Accepted
        );
        let transfer = outcome.transfer.unwrap();
        let transfer_box = transfer
            .as_any()
            .downcast_ref::<TransferBox>()
            .expect("transfer instruction");
        let TransferBox::Asset(transfer) = transfer_box else {
            panic!("expected asset transfer, found {transfer_box:?}");
        };
        assert_eq!(transfer.source(), &AssetId::new(asset_id(), treasury));
        assert_eq!(transfer.destination(), &beneficiary);
        assert_eq!(transfer.object(), &quantity(25));
    }
    #[test]
    fn debit_resolution_records_what_the_relay_owes_without_a_transfer() {
        // The treasury cannot sign a debit of the relay's account. It used to be reported as
        // already withheld.
        let (mut service, _) = payout_service();
        let metrics = metrics(3, 1_000);
        let bond = bond_entry(1_000);
        let beneficiary = account(3);
        service
            .process_epoch(&metrics, &bond, beneficiary.clone(), 200_000)
            .expect("payout recorded");
        let dispute = service
            .file_dispute(
                [0xAB; 32],
                3,
                account(10),
                quantity(60),
                "incorrect measurement",
                55,
                Some(AdjustmentRequest {
                    kind: AdjustmentKind::Debit,
                    amount: quantity(40),
                }),
            )
            .expect("dispute filed");
        let outcome = service
            .resolve_dispute(
                dispute.id,
                DisputeResolution::Debit {
                    amount: quantity(40),
                    notes: "clawed back".into(),
                },
                70,
            )
            .expect("resolution succeeds");
        assert!(outcome.transfer.is_none());
        assert_eq!(outcome.ledger_snapshot.outstanding_recovery, quantity(40));
        assert_eq!(outcome.ledger_snapshot.net_paid, quantity(100));
    }
    #[test]
    fn failed_debit_resolution_keeps_dispute_open_for_retry() {
        let (mut service, _) = payout_service();
        let metrics = metrics(4, 1_000);
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics, &bond, account(4), 200_000)
            .expect("payout recorded");
        let dispute = service
            .file_dispute(
                metrics.key().0,
                metrics.key().1,
                account(40),
                quantity(101),
                "incorrect measurement",
                80,
                None,
            )
            .expect("dispute filed");

        let error = service
            .resolve_dispute(
                dispute.id,
                DisputeResolution::Debit {
                    amount: quantity(101),
                    notes: "exceeds payout".into(),
                },
                90,
            )
            .expect_err("overlarge debit must fail");
        assert!(matches!(
            error,
            PayoutServiceError::Ledger(RewardLedgerError::RecoveryExceedsPaid { .. })
        ));
        let stored = service
            .disputes()
            .iter()
            .find_map(|(&id, stored)| (id == dispute.id).then_some(stored))
            .expect("dispute remains registered");
        assert_eq!(stored.status, DisputeStatus::Open);
        assert_eq!(
            stored.norito_record.status,
            RelayRewardDisputeStatusV1::Pending
        );
        assert_eq!(
            service
                .ledger_snapshot(metrics.key().0)
                .expect("ledger remains readable")
                .outstanding_recovery,
            Quantity::zero()
        );

        let outcome = service
            .resolve_dispute(
                dispute.id,
                DisputeResolution::Debit {
                    amount: quantity(40),
                    notes: "valid retry".into(),
                },
                100,
            )
            .expect("valid retry succeeds");
        assert!(matches!(
            outcome.dispute.status,
            DisputeStatus::Resolved { .. }
        ));
        assert_eq!(outcome.ledger_snapshot.outstanding_recovery, quantity(40));
    }
    #[test]
    fn reject_dispute_updates_status() {
        let (mut service, _) = payout_service();
        let metrics = metrics(4, 1_000);
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics, &bond, account(4), 200_000)
            .expect("payout recorded");
        let dispute = service
            .file_dispute(
                [0xAB; 32],
                4,
                account(11),
                quantity(100),
                "late measurement",
                80,
                None,
            )
            .expect("dispute filed");
        let rejected = service
            .reject_dispute(dispute.id, 90, "insufficient evidence")
            .expect("rejection succeeds");
        assert!(matches!(rejected.status, DisputeStatus::Rejected { .. }));
        assert_eq!(
            rejected.norito_record.status,
            RelayRewardDisputeStatusV1::Rejected
        );
    }
    #[test]
    fn dispute_metrics_increment_for_resolution() {
        let metrics_handle = telemetry_handle();
        let relay_hex = hex_encode([0xAB; 32]);
        let filed_before = metrics_handle
            .soranet_reward_disputes_total
            .with_label_values(&["filed"])
            .get();
        let resolved_before = metrics_handle
            .soranet_reward_disputes_total
            .with_label_values(&["resolved_credit"])
            .get();
        let credit_before = metrics_handle
            .soranet_reward_adjustment_nanos_total
            .with_label_values(&[relay_hex.as_str(), "credit"])
            .get() as u64;
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        let metrics = metrics(18, 500);
        service
            .process_epoch(&metrics, &bond, account(18), 200_000)
            .expect("payout recorded");
        let dispute = service
            .file_dispute(
                metrics.key().0,
                metrics.key().1,
                account(19),
                quantity(80),
                "measurement dispute",
                1_000,
                Some(AdjustmentRequest {
                    kind: AdjustmentKind::Credit,
                    amount: quantity(25),
                }),
            )
            .expect("dispute filed");
        service
            .resolve_dispute(
                dispute.id,
                DisputeResolution::Credit {
                    amount: quantity(25),
                    notes: "approved".into(),
                },
                1_020,
            )
            .expect("dispute resolved");
        let filed_after = metrics_handle
            .soranet_reward_disputes_total
            .with_label_values(&["filed"])
            .get();
        let resolved_after = metrics_handle
            .soranet_reward_disputes_total
            .with_label_values(&["resolved_credit"])
            .get();
        let credit_after = metrics_handle
            .soranet_reward_adjustment_nanos_total
            .with_label_values(&[relay_hex.as_str(), "credit"])
            .get() as u64;
        let expected_credit =
            u64::try_from(quantity_to_nanos(&quantity(25)).expect("convert quantity"))
                .expect("u64");
        assert!(
            filed_after >= filed_before.saturating_add(1),
            "expected filed counter to increase (before={filed_before}, after={filed_after})"
        );
        assert!(
            resolved_after >= resolved_before.saturating_add(1),
            "expected resolved counter to increase (before={resolved_before}, after={resolved_after})"
        );
        assert!(
            credit_after >= credit_before.saturating_add(expected_credit),
            "expected credit counter to increase by at least {expected_credit} (before={credit_before}, after={credit_after})"
        );
    }
    #[test]
    fn reject_dispute_records_metric() {
        let metrics_handle = telemetry_handle();
        let rejected_before = metrics_handle
            .soranet_reward_disputes_total
            .with_label_values(&["rejected"])
            .get();
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        let metrics = metrics(19, 1_000);
        service
            .process_epoch(&metrics, &bond, account(19), 200_000)
            .expect("payout recorded");
        let dispute = service
            .file_dispute(
                metrics.key().0,
                metrics.key().1,
                account(20),
                quantity(40),
                "rejection test",
                1_000,
                None,
            )
            .expect("dispute filed");
        service
            .reject_dispute(dispute.id, 1_010, "no evidence")
            .expect("dispute rejected");
        let rejected_after = metrics_handle
            .soranet_reward_disputes_total
            .with_label_values(&["rejected"])
            .get();
        assert!(
            rejected_after >= rejected_before.saturating_add(1),
            "expected rejected counter to increase (before={rejected_before}, after={rejected_after})"
        );
    }
    #[test]
    fn dashboard_summarises_rows() {
        let (mut service, treasury) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(5, 800), &bond, account(5), 200_000)
            .expect("payout recorded");
        service
            .process_epoch(&metrics(6, 600), &bond, account(5), 200_000)
            .expect("second payout recorded");
        let dispute = service
            .file_dispute(
                [0xAB; 32],
                6,
                account(12),
                quantity(100),
                "late measurement",
                100,
                None,
            )
            .expect("dispute filed");
        service
            .resolve_dispute(
                dispute.id,
                DisputeResolution::NoChange {
                    notes: "no action".into(),
                },
                120,
            )
            .expect("resolved");
        let dashboard = service.earnings_dashboard().expect("dashboard renders");
        assert_eq!(dashboard.total_relays, 1);
        assert_eq!(dashboard.rows[0].epochs_recorded, 2);
        assert!(!dashboard.rows[0].net_paid.is_zero());
        let last_transfer = dashboard.rows[0]
            .last_transfer
            .as_ref()
            .expect("last transfer summary present");
        assert_eq!(last_transfer.epoch, 6);
        assert_eq!(last_transfer.source_asset.account(), &treasury);
        assert_eq!(last_transfer.destination, account(5));
        assert_eq!(last_transfer.amount, quantity(80));
    }
    #[test]
    fn quantity_to_nanos_rejects_sub_nano_precision_instead_of_truncating() {
        let exact = "1.000000001"
            .parse::<Quantity>()
            .expect("canonical nano quantity");
        assert_eq!(quantity_to_nanos(&exact), Ok(1_000_000_001));
        let inexact = "0.0000000001"
            .parse::<Quantity>()
            .expect("canonical sub-nano quantity");
        assert_eq!(
            quantity_to_nanos(&inexact),
            Err(QuantityToNanosError::InexactNanos)
        );
    }
    fn dispute(
        service: &mut RelayPayoutService,
        epoch: u32,
        resolution: DisputeResolution,
    ) -> Result<DisputeOutcome, PayoutServiceError> {
        let filed = service
            .file_dispute(
                [0xAB; 32],
                epoch,
                account(90),
                quantity(1),
                "review",
                1,
                None,
            )
            .expect("dispute filed");
        service.resolve_dispute(filed.id, resolution, 2)
    }
    fn credit(amount: u32) -> DisputeResolution {
        DisputeResolution::Credit {
            amount: quantity(amount),
            notes: "credit".into(),
        }
    }
    fn debit(amount: u32) -> DisputeResolution {
        DisputeResolution::Debit {
            amount: quantity(amount),
            notes: "debit".into(),
        }
    }
    #[test]
    fn expected_transfers_are_payouts_and_credits_only() {
        let (mut service, treasury) = payout_service();
        let bond = bond_entry(1_000);
        // 500 of 1,000 target bytes scores 750, so 25 of the base reward is left for credits.
        service
            .process_epoch(&metrics(7, 500), &bond, account(7), 200_000)
            .expect("epoch recorded");
        let credited = dispute(&mut service, 7, credit(25)).expect("credit fits");
        let recovery = dispute(&mut service, 7, debit(40)).expect("recovery recorded");
        assert!(recovery.transfer.is_none());
        let expected = service.expected_transfers().unwrap();
        let rows: Vec<_> = expected
            .iter()
            .map(|entry| (entry.epoch, entry.dispute_id, entry.amount.clone()))
            .collect();
        assert_eq!(rows, [(7, None, quantity(75)), (7, Some(0), quantity(25))]);
        assert_eq!(Some(&expected[1].transfer), credited.transfer.as_ref());
        for entry in &expected {
            let Some(TransferBox::Asset(transfer)) = entry.transfer.as_any().downcast_ref() else {
                panic!("expected an asset transfer");
            };
            assert_eq!(transfer.source().account(), &treasury);
            assert_eq!(transfer.destination(), &account(7));
        }
    }
    #[test]
    fn credits_cannot_exceed_the_approved_base_reward() {
        // Each credit used to be unlimited, so a dispute could pay any amount from the treasury.
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(7, 500), &bond, account(7), 200_000)
            .unwrap();
        dispute(&mut service, 7, credit(20)).unwrap();
        // Money the relay owes back has not returned, so it frees no headroom.
        dispute(&mut service, 7, debit(50)).unwrap();
        match dispute(&mut service, 7, credit(6)) {
            Err(PayoutServiceError::Ledger(RewardLedgerError::CreditExceedsBudget {
                remaining,
                ..
            })) => assert_eq!(remaining, quantity(5)),
            other => panic!("expected the budget limit, got {other:?}"),
        }
        assert!(matches!(
            dispute(&mut service, 7, credit(0)),
            Err(PayoutServiceError::Ledger(
                RewardLedgerError::ZeroAdjustment { .. }
            ))
        ));
        dispute(&mut service, 7, credit(5)).unwrap();
        let snapshot = service.ledger_snapshot([0xAB; 32]).unwrap();
        assert_eq!(snapshot.net_paid, quantity(100));
        assert_eq!(snapshot.outstanding_recovery, quantity(50));
    }
    #[test]
    fn closed_disputes_keep_their_order() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(7, 0), &bond, account(7), 200_000)
            .unwrap();
        let file = |service: &mut RelayPayoutService| {
            service
                .file_dispute([0xAB; 32], 7, account(90), quantity(1), "review", 1, None)
                .unwrap()
        };
        let (first, second, third) = (file(&mut service), file(&mut service), file(&mut service));
        assert_eq!(first.closed_sequence, None);
        // The recovery is possible only because the later dispute was credited before it.
        service.resolve_dispute(second.id, credit(50), 2).unwrap();
        service.reject_dispute(third.id, 3, "no evidence").unwrap();
        service.resolve_dispute(first.id, debit(90), 4).unwrap();
        let order: Vec<_> = service
            .disputes()
            .iter()
            .map(|(_, dispute)| dispute.closed_sequence)
            .collect();
        assert_eq!(order, [Some(2), Some(0), Some(1)]);
    }
    /// The next budget: twice the base reward, one route for the relay from `first_epoch`.
    fn successor(first_epoch: u32) -> RewardConfig {
        let mut config = reward_config();
        config.base_reward = quantity(200);
        config.payout_routes = vec![RelayPayoutRouteV1 {
            first_epoch,
            last_epoch: 40,
            bond: bond_entry(1_000),
            beneficiary: account(77),
        }];
        config.budget_approval_id = Some(config.budget_digest().unwrap());
        config
    }
    fn approved() -> RewardConfig {
        reward_engine().config().clone()
    }
    fn report(epoch: u32, budget: &RewardConfig) -> FinalizedRelayEpochV1 {
        crate::incentives::finalized::fixtures::report(
            [0xAB; 32],
            epoch,
            1_000,
            budget.budget_approval_id.unwrap(),
        )
    }
    #[test]
    fn successor_budget_cannot_pay_a_recorded_epoch_again() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        for epoch in [5, 7] {
            service
                .process_epoch(&metrics(epoch, 1_000), &bond, account(epoch as u8), 200_000)
                .unwrap();
        }
        for first_epoch in [1, 6, 7] {
            assert!(matches!(
                service.adopt_budget(successor(first_epoch)),
                Err(PayoutServiceError::RouteAlreadyPaid { recorded: 7, .. })
            ));
        }
        assert!(matches!(
            service.adopt_budget(approved()),
            Err(PayoutServiceError::BudgetSuccession)
        ));
        let mut foreign = successor(8);
        foreign.epoch_policy.epoch_secs = 1_800;
        foreign.budget_approval_id = Some(foreign.budget_digest().unwrap());
        assert!(matches!(
            service.adopt_budget(foreign),
            Err(PayoutServiceError::BudgetSuccession)
        ));
        service.adopt_budget(successor(8)).unwrap();
    }
    #[test]
    fn rotated_budgets_share_one_ledger_and_keep_their_own_terms() {
        let (old, new) = (approved(), successor(10));
        let bond = bond_entry(1_000);
        let rows = |service: &RelayPayoutService| {
            service
                .expected_transfers()
                .unwrap()
                .iter()
                .map(|entry| (entry.epoch, entry.amount.clone()))
                .collect::<Vec<_>>()
        };
        let mut under_old = RelayPayoutService::with_budgets(
            vec![old.clone(), new.clone()],
            old.budget_approval_id.unwrap(),
        )
        .unwrap();
        // The earlier approval can finish its own epochs, but not those its successor covers.
        let nine = under_old
            .process_epoch(&report(9, &old), &bond, account(9), 200_000)
            .unwrap();
        assert!(matches!(
            under_old.process_epoch(&report(10, &old), &bond, account(10), 200_000),
            Err(PayoutServiceError::SupersededBudget { epoch: 10, .. })
        ));
        let mut restarted = RelayPayoutService::with_budgets(
            vec![old.clone(), new.clone()],
            new.budget_approval_id.unwrap(),
        )
        .unwrap();
        restarted.restore_recorded_reward(nine.instruction).unwrap();
        // A retry of the old report is still recognised as the recorded epoch.
        assert!(matches!(
            restarted.process_epoch(&report(9, &old), &bond, account(9), 200_000),
            Err(PayoutServiceError::Ledger(
                RewardLedgerError::DuplicateEpoch { .. }
            ))
        ));
        restarted
            .process_epoch(&report(10, &new), &bond, account(77), 200_000)
            .unwrap();
        assert_eq!(rows(&restarted), [(9, quantity(100)), (10, quantity(200))]);
        let unknown = RelayPayoutService::with_budgets(vec![old], [1; 32]);
        assert!(matches!(
            unknown,
            Err(PayoutServiceError::Config(
                RewardConfigError::BudgetMismatch
            ))
        ));
    }
    #[test]
    fn replay_instruction_preserves_ledgers() {
        let (mut service, treasury) = payout_service();
        let bond = bond_entry(1_000);
        let metrics = metrics(30, 1_500);
        let outcome = service
            .process_epoch(&metrics, &bond, account(30), 200_000)
            .expect("epoch recorded");
        let instruction = outcome.instruction.clone();
        let mut replay_service = RelayPayoutService::new(reward_engine());
        assert_eq!(replay_service.treasury_account(), &treasury);
        replay_service
            .restore_recorded_reward(instruction.clone())
            .expect("replay succeeds");
        let original_snapshot = service
            .ledger_snapshot(instruction.relay_id)
            .expect("original snapshot");
        let replay_snapshot = replay_service
            .ledger_snapshot(instruction.relay_id)
            .expect("replay snapshot");
        assert_eq!(original_snapshot.total_paid, replay_snapshot.total_paid);
        assert_eq!(original_snapshot.net_paid, replay_snapshot.net_paid);
        assert_eq!(
            original_snapshot.epochs_recorded,
            replay_snapshot.epochs_recorded
        );
    }
}
