//! SoraNet relay payout accounting, dispute resolution, and dashboard tooling (SNNet-7a).
//!
//! This module builds on the reward engine exposed in `crate::incentives` and provides the
//! treasury-facing workflow required by SNNet-7a: it converts verified closed epochs into XOR transfers,
//! records ledger state per relay/epoch, manages dispute lifecycles, and emits dashboard-friendly
//! aggregates for relay operators and oversight tooling.
use crate::incentives::{EpochError, FinalizedRelayEpochV1, RelayRewardEngine};
use hex::encode as hex_encode;
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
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
use iroha_primitives::{
    json::Json,
    numeric::{Numeric, Quantity},
};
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
            reward_engine,
            payout_ledger,
            ledger: RewardLedger::default(),
            disputes: RewardDisputeRegistry::default(),
        }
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
    /// Reconcile an exported XOR ledger snapshot against the recorded payout ledger.
    #[must_use]
    pub fn reconcile_ledger(&self, exports: &[LedgerTransferRecord]) -> LedgerReconciliationReport {
        let mut expected: BTreeMap<TransferKey, LedgerTransferRecord> = BTreeMap::new();
        let mut expected_amount = Quantity::zero();
        let mut total_expected_transfers = 0usize;
        let mut amount_arithmetic_errors = Vec::new();
        for (relay_id, entry) in self.ledger.iter() {
            for (&epoch, record) in &entry.payouts {
                if let Some(summary) = record.transfer_summary(epoch)
                    && !summary.amount.is_zero()
                {
                    let record = LedgerTransferRecord::from_summary(
                        *relay_id,
                        epoch,
                        TransferKind::Payout,
                        None,
                        &summary,
                    );
                    let key = record.key();
                    accumulate_reconciliation_amount(
                        &mut expected_amount,
                        &mut amount_arithmetic_errors,
                        LedgerAmountSource::Expected,
                        &record,
                    );
                    total_expected_transfers += 1;
                    expected.insert(key, record);
                }
                for adjustment in &record.adjustments {
                    if adjustment.amount.is_zero() {
                        continue;
                    }
                    let base_instruction = &record.instruction;
                    let treasury = self.payout_ledger.treasury_account();
                    let (kind, source_asset, destination) = match adjustment.kind {
                        AdjustmentKind::Credit => (
                            TransferKind::Credit,
                            AssetId::new(
                                base_instruction.payout_asset_id.clone(),
                                treasury.clone(),
                            ),
                            base_instruction.beneficiary.clone(),
                        ),
                        AdjustmentKind::Debit => (
                            TransferKind::Debit,
                            AssetId::new(
                                base_instruction.payout_asset_id.clone(),
                                base_instruction.beneficiary.clone(),
                            ),
                            treasury.clone(),
                        ),
                    };
                    let summary = TransferSummary {
                        epoch,
                        source_asset,
                        destination,
                        amount: adjustment.amount.clone(),
                    };
                    let dispute_id = Some(adjustment.dispute_id);
                    let record = LedgerTransferRecord::from_summary(
                        *relay_id, epoch, kind, dispute_id, &summary,
                    );
                    let key = record.key();
                    accumulate_reconciliation_amount(
                        &mut expected_amount,
                        &mut amount_arithmetic_errors,
                        LedgerAmountSource::Expected,
                        &record,
                    );
                    total_expected_transfers += 1;
                    expected.insert(key, record);
                }
            }
        }
        let mut exported_amount = Quantity::zero();
        let mut matched_transfers = 0usize;
        let mut mismatched_transfers = Vec::new();
        let mut unexpected_transfers = Vec::new();
        for export in exports {
            accumulate_reconciliation_amount(
                &mut exported_amount,
                &mut amount_arithmetic_errors,
                LedgerAmountSource::Exported,
                export,
            );
            let key = TransferKey::from_record(export);
            match expected.remove(&key) {
                Some(expected_record) => {
                    let reasons = mismatch_reasons(&expected_record, export);
                    if reasons.is_empty() {
                        matched_transfers += 1;
                    } else {
                        mismatched_transfers.push(LedgerTransferMismatch {
                            expected: expected_record,
                            actual: export.clone(),
                            reasons,
                        });
                    }
                }
                None => unexpected_transfers.push(export.clone()),
            }
        }
        let missing_transfers = expected
            .into_values()
            .map(|record| ExpectedLedgerTransfer { record })
            .collect();
        LedgerReconciliationReport {
            total_expected_transfers,
            matched_transfers,
            expected_amount,
            exported_amount,
            missing_transfers,
            unexpected_transfers,
            mismatched_transfers,
            amount_arithmetic_errors,
        }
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
            let config = self.reward_engine.config();
            let (_, digest) = report.verify(
                &config.epoch_policy,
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
        let transfer = instruction.to_transfer_instruction(self.treasury_account());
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
        let config = self.reward_engine.config();
        if instruction.budget_approval_id != config.budget_approval_id
            || instruction.payout_asset_id != config.policy.bond_asset_id
            || instruction.beneficiary
                != config
                    .payout_route(instruction.relay_id, instruction.epoch)?
                    .beneficiary
        {
            return Err(EpochError::Trust.into());
        }
        recorded_digest(&instruction)?;
        let transfer = instruction.to_transfer_instruction(self.treasury_account());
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
    /// Resolve a dispute, optionally applying credits or claw-backs.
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
        let treasury_account = self.treasury_account().clone();
        let dispute = next_disputes
            .resolve(dispute_id, resolution, resolved_at_unix)
            .map_err(PayoutServiceError::Registry)?;
        let (snapshot, transfer, resolution_label, adjustment) = match &dispute.status {
            DisputeStatus::Open => unreachable!("resolve() never returns an open dispute"),
            DisputeStatus::Rejected { .. } => (
                next_ledger
                    .snapshot(dispute.relay_id)
                    .map_err(PayoutServiceError::Ledger)?,
                None,
                None,
                None,
            ),
            DisputeStatus::Resolved { outcome, .. } => match outcome.kind {
                ResolutionKind::NoChange => (
                    next_ledger
                        .snapshot(dispute.relay_id)
                        .map_err(PayoutServiceError::Ledger)?,
                    None,
                    Some("resolved_no_change"),
                    None,
                ),
                ResolutionKind::Credit => {
                    let amount = outcome
                        .amount
                        .clone()
                        .expect("credit resolution always carries an amount");
                    let (beneficiary, asset_def) = self
                        .ledger
                        .payout_owner(dispute.relay_id, dispute.epoch)
                        .ok_or(PayoutServiceError::MissingPayoutRecord {
                            relay: dispute.relay_id,
                            epoch: dispute.epoch,
                        })?;
                    let snapshot = next_ledger
                        .apply_credit(
                            dispute.relay_id,
                            dispute.epoch,
                            dispute.id,
                            amount.clone(),
                            outcome.notes.clone(),
                            resolved_at_unix,
                        )
                        .map_err(PayoutServiceError::Ledger)?;
                    let asset = AssetId::new(asset_def.clone(), treasury_account.clone());
                    let transfer: InstructionBox =
                        Transfer::asset_quantity(asset, amount.clone(), beneficiary.clone()).into();
                    (
                        snapshot,
                        Some(transfer),
                        Some("resolved_credit"),
                        Some(("credit", amount)),
                    )
                }
                ResolutionKind::Debit => {
                    let amount = outcome
                        .amount
                        .clone()
                        .expect("debit resolution always carries an amount");
                    let (beneficiary, asset_def) = self
                        .ledger
                        .payout_owner(dispute.relay_id, dispute.epoch)
                        .ok_or(PayoutServiceError::MissingPayoutRecord {
                            relay: dispute.relay_id,
                            epoch: dispute.epoch,
                        })?;
                    let snapshot = next_ledger
                        .apply_debit(
                            dispute.relay_id,
                            dispute.epoch,
                            dispute.id,
                            amount.clone(),
                            outcome.notes.clone(),
                            resolved_at_unix,
                        )
                        .map_err(PayoutServiceError::Ledger)?;
                    let asset = AssetId::new(asset_def, beneficiary.clone());
                    let transfer: InstructionBox =
                        Transfer::asset_quantity(asset, amount.clone(), treasury_account.clone())
                            .into();
                    (
                        snapshot,
                        Some(transfer),
                        Some("resolved_debit"),
                        Some(("debit", amount)),
                    )
                }
            },
        };
        self.disputes = next_disputes;
        self.ledger = next_ledger;
        if let Some(label) = resolution_label {
            record_dispute_metric(label);
        }
        if let Some((kind, amount)) = adjustment {
            record_adjustment_metric(dispute.relay_id, &amount, kind);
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
    /// Optional transfer describing credits or claw-backs.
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
/// Direction of a treasury transfer recorded in the incentive ledger.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::json::JsonSerialize,
    norito::json::JsonDeserialize,
)]
#[norito(tag = "kind", content = "detail")]
#[norito(decode_from_slice)]
pub enum TransferKind {
    /// Standard epoch payout from treasury to relay.
    Payout,
    /// Credit adjustment issued after a dispute (treasury → relay).
    Credit,
    /// Debit adjustment clawing back funds (relay → treasury).
    Debit,
}
/// Record produced from a Sora XOR ledger export.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::json::JsonSerialize,
    norito::json::JsonDeserialize,
)]
#[norito(decode_from_slice)]
pub struct LedgerTransferRecord {
    /// Relay fingerprint associated with the payout or adjustment.
    #[norito(with = "crate::treasury::relay_id_json")]
    pub relay_id: RelayId,
    /// Epoch for which the transfer applies.
    pub epoch: u32,
    /// Direction of the transfer.
    pub kind: TransferKind,
    /// Optional dispute identifier (present when adjustments are reconciled).
    #[norito(default)]
    pub dispute_id: Option<DisputeId>,
    /// Amount of XOR transferred.
    pub amount: Quantity,
    /// Source account/asset debited by the transfer.
    pub source_asset: AssetId,
    /// Destination account that received the transfer.
    pub destination: AccountId,
}
impl LedgerTransferRecord {
    fn from_summary(
        relay_id: RelayId,
        epoch: u32,
        kind: TransferKind,
        dispute_id: Option<DisputeId>,
        summary: &TransferSummary,
    ) -> Self {
        Self {
            relay_id,
            epoch,
            kind,
            dispute_id,
            amount: summary.amount.clone(),
            source_asset: summary.source_asset.clone(),
            destination: summary.destination.clone(),
        }
    }
    fn key(&self) -> TransferKey {
        TransferKey {
            relay_id: self.relay_id,
            epoch: self.epoch,
            kind: self.kind,
            dispute_id: self.dispute_id,
        }
    }
}
/// Result of reconciling treasury exports with the payout ledger.
#[derive(Debug, Clone)]
pub struct LedgerReconciliationReport {
    /// Total transfers expected by the payout ledger (payouts + adjustments).
    pub total_expected_transfers: usize,
    /// Number of transfers that matched between export and ledger.
    pub matched_transfers: usize,
    /// Exact sum of expected XOR-denominated transfers.
    pub expected_amount: Quantity,
    /// Exact sum of exported XOR-denominated transfers.
    pub exported_amount: Quantity,
    /// Transfers expected by the ledger but missing from the export.
    pub missing_transfers: Vec<ExpectedLedgerTransfer>,
    /// Transfers present in the export but unknown to the ledger.
    pub unexpected_transfers: Vec<LedgerTransferRecord>,
    /// Transfers whose metadata differed between ledger and export.
    pub mismatched_transfers: Vec<LedgerTransferMismatch>,
    /// Transfers whose accumulation exceeded the bounded exact quantity domain.
    pub amount_arithmetic_errors: Vec<LedgerAmountArithmeticError>,
}
impl LedgerReconciliationReport {
    /// Returns `true` when the export matches the ledger without discrepancies.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.missing_transfers.is_empty()
            && self.unexpected_transfers.is_empty()
            && self.mismatched_transfers.is_empty()
            && self.amount_arithmetic_errors.is_empty()
    }
}
/// Expected transfer that was absent from the external ledger export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedLedgerTransfer {
    /// Transfer metadata recorded in the payout ledger.
    pub record: LedgerTransferRecord,
}
/// Transfer present in the export but mismatching the payout ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerTransferMismatch {
    /// Expected transfer metadata.
    pub expected: LedgerTransferRecord,
    /// Exported transfer metadata.
    pub actual: LedgerTransferRecord,
    /// Reasons describing which fields diverged.
    pub reasons: Vec<MismatchReason>,
}
/// Side of reconciliation where an amount conversion failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerAmountSource {
    /// Expected payout-ledger transfer.
    Expected,
    /// Exported ledger transfer supplied for reconciliation.
    Exported,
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
    /// Adding this amount to the reconciliation total overflowed `u128`.
    TotalOverflow,
}
/// Exact amount arithmetic error captured during ledger reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerAmountArithmeticError {
    /// Whether the failed accumulation came from expected or exported transfers.
    pub source: LedgerAmountSource,
    /// Transfer whose addition exceeded the bounded exact quantity domain.
    pub record: LedgerTransferRecord,
}
/// Dimension along which a mismatch occurred.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::json::JsonSerialize,
    norito::json::JsonDeserialize,
)]
#[norito(tag = "reason", content = "detail")]
#[norito(decode_from_slice)]
pub enum MismatchReason {
    /// Amount differed between expected and exported transfers.
    Amount,
    /// Source asset or account differed.
    SourceAsset,
    /// Destination account differed.
    Destination,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TransferKey {
    relay_id: RelayId,
    epoch: u32,
    kind: TransferKind,
    dispute_id: Option<DisputeId>,
}
impl TransferKey {
    fn new(
        relay_id: RelayId,
        epoch: u32,
        kind: TransferKind,
        dispute_id: Option<DisputeId>,
    ) -> Self {
        Self {
            relay_id,
            epoch,
            kind,
            dispute_id,
        }
    }
    fn from_record(record: &LedgerTransferRecord) -> Self {
        Self::new(
            record.relay_id,
            record.epoch,
            record.kind,
            record.dispute_id,
        )
    }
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
    /// XOR withheld due to claw-backs.
    pub total_withheld: Quantity,
    /// Net XOR earned by the relay (`paid + rebated - withheld`).
    ///
    /// This remains a signed decimal because it is an accounting difference;
    /// snapshot construction currently rejects a negative result.
    pub net_paid: Numeric,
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
            total_withheld: snapshot.total_withheld,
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
    fn apply_credit(
        &mut self,
        relay: RelayId,
        epoch: u32,
        dispute_id: DisputeId,
        amount: Quantity,
        notes: String,
        applied_at_unix: u64,
    ) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        let entry = self
            .entries
            .get_mut(&relay)
            .ok_or(RewardLedgerError::UnknownRelay { relay })?;
        entry.apply_credit(epoch, dispute_id, amount, notes, applied_at_unix)?;
        entry.snapshot()
    }
    fn apply_debit(
        &mut self,
        relay: RelayId,
        epoch: u32,
        dispute_id: DisputeId,
        amount: Quantity,
        notes: String,
        applied_at_unix: u64,
    ) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        let entry = self
            .entries
            .get_mut(&relay)
            .ok_or(RewardLedgerError::UnknownRelay { relay })?;
        entry.apply_debit(epoch, dispute_id, amount, notes, applied_at_unix)?;
        entry.snapshot()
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
    fn payout_owner(&self, relay: RelayId, epoch: u32) -> Option<(AccountId, AssetDefinitionId)> {
        self.payout_record(relay, epoch).map(|record| {
            let beneficiary = record.instruction.beneficiary.clone();
            let asset_def = record.instruction.payout_asset_id.clone();
            (beneficiary, asset_def)
        })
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
    pub total_withheld: Quantity,
    /// Signed accounting difference (`paid + rebated - withheld`).
    pub net_paid: Numeric,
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
    /// Debit amount exceeds available net funds.
    #[error(
        "debit of {requested:?} exceeds net balance {available:?} for relay {relay:?} epoch {epoch}"
    )]
    InsufficientNet {
        relay: RelayId,
        epoch: u32,
        requested: Quantity,
        /// Signed net accounting result available before applying the debit.
        available: Numeric,
    },
    /// Net amount became negative after adjustments.
    #[error("negative net payout detected for relay {relay:?}")]
    NegativeNet { relay: RelayId },
}
#[derive(Debug, Clone)]
struct RewardLedgerEntry {
    relay_id: RelayId,
    payouts: BTreeMap<u32, PayoutRecord>,
    total_paid: Quantity,
    total_rebated: Quantity,
    total_withheld: Quantity,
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
            total_withheld: Quantity::zero(),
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
    fn apply_credit(
        &mut self,
        epoch: u32,
        dispute_id: DisputeId,
        amount: Quantity,
        notes: String,
        applied_at_unix: u64,
    ) -> Result<(), RewardLedgerError> {
        let amount_for_totals = amount.clone();
        let record = self
            .payouts
            .get_mut(&epoch)
            .ok_or(RewardLedgerError::UnknownEpoch {
                relay: self.relay_id,
                epoch,
            })?;
        record.add_adjustment(
            dispute_id,
            AdjustmentKind::Credit,
            amount,
            notes,
            applied_at_unix,
        );
        self.total_rebated = self
            .total_rebated
            .checked_add(&amount_for_totals)
            .map_err(|_| RewardLedgerError::NumericOverflow)?;
        self.ensure_non_negative_net()
    }
    fn apply_debit(
        &mut self,
        epoch: u32,
        dispute_id: DisputeId,
        amount: Quantity,
        notes: String,
        applied_at_unix: u64,
    ) -> Result<(), RewardLedgerError> {
        let amount_for_totals = amount.clone();
        let record = self
            .payouts
            .get_mut(&epoch)
            .ok_or(RewardLedgerError::UnknownEpoch {
                relay: self.relay_id,
                epoch,
            })?;
        let available = record.net_amount()?;
        if amount.as_numeric() > &available {
            return Err(RewardLedgerError::InsufficientNet {
                relay: self.relay_id,
                epoch,
                requested: amount,
                available,
            });
        }
        record.add_adjustment(
            dispute_id,
            AdjustmentKind::Debit,
            amount,
            notes,
            applied_at_unix,
        );
        self.total_withheld = self
            .total_withheld
            .checked_add(&amount_for_totals)
            .map_err(|_| RewardLedgerError::NumericOverflow)?;
        self.ensure_non_negative_net()
    }
    fn snapshot(&self) -> Result<RewardLedgerSnapshot, RewardLedgerError> {
        let net = self
            .total_paid
            .checked_add(&self.total_rebated)
            .map_err(|_| RewardLedgerError::NumericOverflow)?
            .checked_sub(&self.total_withheld)
            .map_err(|_| RewardLedgerError::NegativeNet {
                relay: self.relay_id,
            })?
            .into_numeric();
        Ok(RewardLedgerSnapshot {
            relay_id: self.relay_id,
            total_paid: self.total_paid.clone(),
            total_rebated: self.total_rebated.clone(),
            total_withheld: self.total_withheld.clone(),
            net_paid: net,
            epochs_recorded: self.epochs_recorded,
            last_epoch: self.last_epoch,
            last_reward_score: self.last_reward_score,
        })
    }
    fn latest_transfer_summary(&self) -> Option<TransferSummary> {
        let (&epoch, record) = self.payouts.iter().next_back()?;
        record.transfer_summary(epoch)
    }
    fn ensure_non_negative_net(&self) -> Result<(), RewardLedgerError> {
        let _ = self.snapshot()?;
        Ok(())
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
    fn add_adjustment(
        &mut self,
        dispute_id: DisputeId,
        kind: AdjustmentKind,
        amount: Quantity,
        notes: String,
        applied_at_unix: u64,
    ) {
        self.adjustments.push(AdjustmentRecord::new(
            dispute_id,
            kind,
            amount,
            notes,
            applied_at_unix,
        ));
    }
    fn net_amount(&self) -> Result<Numeric, RewardLedgerError> {
        let mut net = self.instruction.payout_amount.as_numeric().clone();
        for adjustment in &self.adjustments {
            net = match adjustment.kind {
                AdjustmentKind::Credit => net
                    .checked_add(adjustment.amount.as_numeric().clone())
                    .ok_or(RewardLedgerError::NumericOverflow)?,
                AdjustmentKind::Debit => net
                    .checked_sub(adjustment.amount.as_numeric().clone())
                    .ok_or(RewardLedgerError::NumericOverflow)?,
            };
        }
        Ok(net)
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
impl AdjustmentRecord {
    fn new(
        dispute_id: DisputeId,
        kind: AdjustmentKind,
        amount: Quantity,
        notes: String,
        applied_at_unix: u64,
    ) -> Self {
        Self {
            dispute_id,
            kind,
            amount,
            notes,
            applied_at_unix,
        }
    }
}
/// Direction of an adjustment applied to a payout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustmentKind {
    /// Treasury credited additional XOR.
    Credit,
    /// Treasury clawed back XOR.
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
    /// XOR clawed back from the relay.
    Debit,
}
/// Operator-supplied resolution payload.
#[derive(Debug, Clone)]
pub enum DisputeResolution {
    /// Close without modifications.
    NoChange { notes: String },
    /// Credit the relay with additional XOR.
    Credit { amount: Quantity, notes: String },
    /// Debit XOR from the relay.
    Debit { amount: Quantity, notes: String },
}
/// Registry tracking disputes keyed by identifier and relay.
#[derive(Debug, Default, Clone)]
pub struct RewardDisputeRegistry {
    disputes: BTreeMap<DisputeId, RewardDispute>,
    disputes_by_relay: BTreeMap<RelayId, BTreeSet<DisputeId>>,
    next_id: DisputeId,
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
fn mismatch_reasons(
    expected: &LedgerTransferRecord,
    actual: &LedgerTransferRecord,
) -> Vec<MismatchReason> {
    let mut reasons = Vec::new();
    if expected.amount != actual.amount {
        reasons.push(MismatchReason::Amount);
    }
    if expected.source_asset != actual.source_asset {
        reasons.push(MismatchReason::SourceAsset);
    }
    if expected.destination != actual.destination {
        reasons.push(MismatchReason::Destination);
    }
    reasons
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
fn accumulate_reconciliation_amount(
    total: &mut Quantity,
    errors: &mut Vec<LedgerAmountArithmeticError>,
    source: LedgerAmountSource,
    record: &LedgerTransferRecord,
) {
    match total.checked_add(&record.amount) {
        Ok(next_total) => *total = next_total,
        Err(_) => errors.push(LedgerAmountArithmeticError {
            source,
            record: record.clone(),
        }),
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
mod relay_id_json {
    use super::*;
    use hex::{decode, encode};
    use norito::json::{JsonDeserialize, JsonSerialize, Parser};
    pub fn serialize(relay_id: &RelayId, out: &mut String) {
        JsonSerialize::json_serialize(&encode(relay_id), out);
    }
    pub fn deserialize(parser: &mut Parser<'_>) -> Result<RelayId, norito::json::Error> {
        let value = String::json_deserialize(parser)?;
        let bytes = decode(&value).map_err(|err| norito::json::Error::Message(err.to_string()))?;
        if bytes.len() != 32 {
            return Err(norito::json::Error::Message(format!(
                "expected 64 hex characters for relay id, found {}",
                value.len()
            )));
        }
        let mut relay_id = [0u8; 32];
        relay_id.copy_from_slice(&bytes);
        Ok(relay_id)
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
            slash_penalty_basis_points: 100,
            activation_grace_epochs: 0,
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
    fn expected_exports(service: &RelayPayoutService) -> Vec<LedgerTransferRecord> {
        service
            .reconcile_ledger(&[])
            .missing_transfers
            .into_iter()
            .map(|entry| entry.record)
            .collect()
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
        assert_eq!(
            outcome.ledger_snapshot.net_paid,
            quantity(100).into_numeric()
        );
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
        assert!(snapshot.net_paid > Numeric::zero());
    }
    #[test]
    fn credit_resolution_emits_transfer() {
        let (mut service, treasury) = payout_service();
        let metrics = metrics(2, 1_000);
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
    fn debit_resolution_claws_back() {
        let (mut service, treasury) = payout_service();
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
        let transfer = outcome.transfer.unwrap();
        let transfer_box = transfer
            .as_any()
            .downcast_ref::<TransferBox>()
            .expect("transfer instruction");
        let TransferBox::Asset(transfer) = transfer_box else {
            panic!("expected asset transfer, found {transfer_box:?}");
        };
        assert_eq!(transfer.source(), &AssetId::new(asset_id(), beneficiary));
        assert_eq!(transfer.destination(), &treasury);
        assert_eq!(transfer.object(), &quantity(40));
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
            PayoutServiceError::Ledger(RewardLedgerError::InsufficientNet { .. })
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
                .total_withheld,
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
        assert_eq!(outcome.ledger_snapshot.total_withheld, quantity(40));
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
        let metrics = metrics(18, 1_100);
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
        assert!(dashboard.rows[0].net_paid > Numeric::zero());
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
    fn reconcile_matches_expected_transfers() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(10, 900), &bond, account(10), 200_000)
            .expect("epoch recorded");
        service
            .process_epoch(&metrics(11, 1_200), &bond, account(11), 200_000)
            .expect("epoch recorded");
        let exports = expected_exports(&service);
        let report = service.reconcile_ledger(&exports);
        assert!(report.is_clean());
        assert_eq!(report.matched_transfers, exports.len());
        assert_eq!(report.expected_amount, report.exported_amount);
        assert!(report.missing_transfers.is_empty());
        assert!(report.unexpected_transfers.is_empty());
        assert!(report.mismatched_transfers.is_empty());
    }
    #[test]
    fn reconcile_detects_missing_transfer() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(12, 1_000), &bond, account(12), 200_000)
            .expect("epoch recorded");
        service
            .process_epoch(&metrics(13, 1_050), &bond, account(13), 200_000)
            .expect("epoch recorded");
        let mut exports = expected_exports(&service);
        let missing = exports.pop().expect("at least one export");
        let report = service.reconcile_ledger(&exports);
        assert!(!report.is_clean());
        assert_eq!(report.missing_transfers.len(), 1);
        assert_eq!(
            report.missing_transfers[0].record.relay_id,
            missing.relay_id
        );
        assert_eq!(report.matched_transfers, exports.len());
    }
    #[test]
    fn reconcile_reports_unexpected_transfer() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(14, 1_000), &bond, account(14), 200_000)
            .expect("epoch recorded");
        let mut exports = expected_exports(&service);
        let mut unexpected = exports[0].clone();
        unexpected.epoch += 100;
        exports.push(unexpected.clone());
        let report = service.reconcile_ledger(&exports);
        assert!(!report.is_clean());
        assert_eq!(report.unexpected_transfers.len(), 1);
        assert_eq!(report.unexpected_transfers[0], unexpected);
    }
    #[test]
    fn reconcile_detects_mismatch_amount() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(15, 1_000), &bond, account(15), 200_000)
            .expect("epoch recorded");
        let mut exports = expected_exports(&service);
        exports[0].amount = quantity(999);
        let report = service.reconcile_ledger(&exports);
        assert!(!report.is_clean());
        assert_eq!(report.mismatched_transfers.len(), 1);
        let mismatch = &report.mismatched_transfers[0];
        assert!(
            mismatch
                .reasons
                .iter()
                .any(|reason| matches!(reason, MismatchReason::Amount))
        );
    }
    #[test]
    fn reconcile_accumulates_amounts_wider_than_u128_exactly() {
        let (mut service, _) = payout_service();
        let bond = bond_entry(1_000);
        service
            .process_epoch(&metrics(16, 1_000), &bond, account(16), 200_000)
            .expect("epoch recorded");
        let mut exports = expected_exports(&service);
        let too_wide = "340282366920938463463374607431768211456"
            .parse::<Quantity>()
            .expect("2^128 is a valid 512-bit quantity");
        exports[0].amount = too_wide.clone();
        let report = service.reconcile_ledger(&exports);
        assert!(!report.is_clean());
        assert!(report.amount_arithmetic_errors.is_empty());
        assert_eq!(report.exported_amount, too_wide);
        assert!(!report.expected_amount.is_zero());
        assert!(
            report
                .mismatched_transfers
                .iter()
                .flat_map(|mismatch| &mismatch.reasons)
                .any(|reason| matches!(reason, MismatchReason::Amount))
        );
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
    #[test]
    fn reconcile_includes_adjustments() {
        let (mut service, treasury) = payout_service();
        let bond = bond_entry(1_000);
        let relay_account = account(16);
        let relay_id = [0xCD; 32];
        let mut bond = bond;
        bond.relay_id = relay_id;
        let metric =
            crate::incentives::finalized::fixtures::report(relay_id, 20, 1_200, budget_id());
        service
            .process_epoch(&metric, &bond, relay_account.clone(), 200_000)
            .expect("epoch recorded");
        let credit_dispute = service
            .file_dispute(
                relay_id,
                20,
                account(90),
                quantity(125),
                "credit adjustment",
                1_000,
                Some(AdjustmentRequest {
                    kind: AdjustmentKind::Credit,
                    amount: quantity(25),
                }),
            )
            .expect("credit dispute filed");
        let credit_outcome = service
            .resolve_dispute(
                credit_dispute.id,
                DisputeResolution::Credit {
                    amount: quantity(25),
                    notes: "approved".into(),
                },
                1_010,
            )
            .expect("credit dispute resolved");
        assert!(credit_outcome.transfer.is_some());
        let debit_dispute = service
            .file_dispute(
                relay_id,
                20,
                account(91),
                quantity(10),
                "debit adjustment",
                1_020,
                Some(AdjustmentRequest {
                    kind: AdjustmentKind::Debit,
                    amount: quantity(10),
                }),
            )
            .expect("debit dispute filed");
        let debit_outcome = service
            .resolve_dispute(
                debit_dispute.id,
                DisputeResolution::Debit {
                    amount: quantity(10),
                    notes: "claw back".into(),
                },
                1_030,
            )
            .expect("debit dispute resolved");
        assert!(debit_outcome.transfer.is_some());
        let exports = expected_exports(&service);
        assert_eq!(exports.len(), 3);
        let report = service.reconcile_ledger(&exports);
        assert!(report.is_clean());
        let payout_count = exports
            .iter()
            .filter(|record| record.kind == TransferKind::Payout)
            .count();
        let credit_count = exports
            .iter()
            .filter(|record| record.kind == TransferKind::Credit)
            .count();
        let debit_count = exports
            .iter()
            .filter(|record| record.kind == TransferKind::Debit)
            .count();
        assert_eq!(payout_count, 1);
        assert_eq!(credit_count, 1);
        assert_eq!(debit_count, 1);
        // Ensure credit transfer points from treasury to relay and debit reverses.
        let credit = exports
            .iter()
            .find(|record| record.kind == TransferKind::Credit)
            .expect("credit record present");
        assert_eq!(credit.source_asset.account(), &treasury);
        assert_eq!(credit.destination, relay_account);
        let debit = exports
            .iter()
            .find(|record| record.kind == TransferKind::Debit)
            .expect("debit record present");
        assert_eq!(debit.source_asset.account(), &relay_account);
        assert_eq!(debit.destination, treasury);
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
