//! Governance readiness audit for relay bonds and reward budgets.
//!
//! World state holds no relay bond. A route's bond is what the budget approval attested, so this
//! audit compares the operator's bond files with the approval. It cannot prove that funds are
//! still locked.
use super::*;

#[derive(clap::ValueEnum, Clone, Debug, PartialEq, Eq, Hash)]
pub enum IncentiveAuditScope {
    Bond,
    Budget,
    All,
}

#[derive(clap::Args, Debug)]
pub struct IncentivesServiceAuditArgs {
    /// Independently obtained budget approval (required for budget and all scopes).
    #[arg(long = "approved-budget", value_name = "HEX")]
    pub approved_budget: Option<String>,
    /// Path to the persisted incentives state JSON.
    #[arg(long = "state", value_name = "PATH")]
    pub state: PathBuf,
    /// Daemon configuration describing relay beneficiaries and bond sources.
    #[arg(long = "config", value_name = "PATH")]
    pub config: PathBuf,
    /// Audit scopes to evaluate (repeat to combine); defaults to bond checks.
    #[arg(
        long = "scope",
        value_enum,
        default_values_t = vec![IncentiveAuditScope::Bond],
        action = clap::ArgAction::Append
    )]
    pub scopes: Vec<IncentiveAuditScope>,
    /// Emit pretty JSON instead of a compact payload.
    ///
    /// Ignored when `--output-format json` is used.
    #[arg(long = "pretty", default_value_t = false)]
    pub pretty: bool,
}

impl Run for IncentivesServiceAuditArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let state = load_incentives_state(&self.state)?;
        let config = load_daemon_config(&self.config, &|literal| {
            crate::resolve_account_id(context, literal)
        })?;
        let wants =
            |scope| self.scopes.contains(&scope) || self.scopes.contains(&IncentiveAuditScope::All);
        let mut summary = IncentivesAuditSummary::default();
        if wants(IncentiveAuditScope::Bond) || self.scopes.is_empty() {
            let budget = RewardConfig::try_from(state.active_budget()?.clone())?;
            summary.bond = Some(audit_bonds(&config, &budget));
        }
        if wants(IncentiveAuditScope::Budget) {
            summary.budget = Some(audit_budget(
                &state,
                require_budget_approval_id(self.approved_budget.as_ref())?,
            )?);
        }
        let failures = summary.failure_count();
        output_summary(context, &summary, self.pretty)?;
        if failures > 0 {
            return Err(eyre!("incentives audit found {failures} issue(s)"));
        }
        Ok(())
    }
}

#[derive(Debug, Default, norito::json::JsonSerialize)]
struct IncentivesAuditSummary {
    bond: Option<BondAuditSummary>,
    budget: Option<BudgetAuditSummary>,
}

impl IncentivesAuditSummary {
    fn failure_count(&self) -> usize {
        self.bond.as_ref().map_or(0, |bond| bond.errors.len())
            + self
                .budget
                .as_ref()
                .map_or(0, BudgetAuditSummary::failure_count)
    }
}

/// Every problem adds one entry to `errors`. The counters group them.
#[derive(Debug, Default, norito::json::JsonSerialize)]
pub(super) struct BondAuditSummary {
    pub(super) approved_relays: usize,
    exit_relays: usize,
    pub(super) satisfied: usize,
    /// Approved relays without an entry in the daemon configuration.
    pub(super) missing_config: usize,
    pub(super) missing_bond: usize,
    pub(super) asset_mismatch: usize,
    pub(super) insufficient_bond: usize,
    /// Bond files that differ from every bond approved for the relay.
    pub(super) unapproved_bond: usize,
    /// Configured relays without an approved route.
    pub(super) unrouted_relays: usize,
    policy_minimum_exit_bond: String,
    policy_bond_asset_id: String,
    pub(super) errors: Vec<String>,
}

pub(super) fn audit_bonds(config: &DaemonConfig, budget: &RewardConfig) -> BondAuditSummary {
    let policy = &budget.policy;
    let mut routes: BTreeMap<RelayId, Vec<&RelayBondLedgerEntryV1>> = BTreeMap::new();
    for route in &budget.payout_routes {
        routes
            .entry(route.bond.relay_id)
            .or_default()
            .push(&route.bond);
    }
    let mut summary = BondAuditSummary {
        approved_relays: routes.len(),
        policy_minimum_exit_bond: policy.minimum_exit_bond.to_string(),
        policy_bond_asset_id: policy.bond_asset_id.to_string(),
        ..BondAuditSummary::default()
    };
    for (relay, approved) in &routes {
        let name = relay_id_to_hex(*relay);
        let Some(entry) = config.entry(relay) else {
            summary.missing_config += 1;
            summary
                .errors
                .push(format!("approved relay {name} has no daemon config entry"));
            continue;
        };
        let bond = match read_bond_entry(&entry.bond_path) {
            Ok(bond) => bond,
            Err(err) => {
                summary.missing_bond += 1;
                summary.errors.push(format!(
                    "relay {name} bond missing or unreadable at `{}`: {err}",
                    entry.bond_path.display()
                ));
                continue;
            }
        };
        summary.exit_relays += usize::from(bond.exit_capable);
        // The asset comes first: `meets_exit_minimum` accepts any asset for a relay without exit
        // capability and reports a wrong asset as an insufficient amount for the others.
        if bond.bond_asset_id != policy.bond_asset_id {
            summary.asset_mismatch += 1;
            summary.errors.push(format!(
                "relay {name} bond uses asset {} (expected {})",
                bond.bond_asset_id, policy.bond_asset_id
            ));
        } else if !bond.meets_exit_minimum(policy) {
            summary.insufficient_bond += 1;
            summary.errors.push(format!(
                "relay {name} bonded {} below minimum {}",
                bond.bonded_amount, policy.minimum_exit_bond
            ));
        } else if !approved.contains(&&bond) {
            summary.unapproved_bond += 1;
            summary.errors.push(format!(
                "relay {name} bond differs from the bond in the approved route"
            ));
        } else {
            summary.satisfied += 1;
        }
    }
    let mut unrouted: Vec<_> = config
        .relays
        .keys()
        .filter(|relay| !routes.contains_key(*relay))
        .map(|relay| relay_id_to_hex(*relay))
        .collect();
    unrouted.sort();
    summary.unrouted_relays = unrouted.len();
    summary.errors.extend(
        unrouted
            .into_iter()
            .map(|relay| format!("configured relay {relay} has no approved route")),
    );
    summary
}

#[derive(Debug, Default, norito::json::JsonSerialize)]
pub(super) struct BudgetAuditSummary {
    /// The independent pin names the active budget and every stored budget is valid.
    pub(super) policy_approved: bool,
    configured_budget_approval_id: Option<String>,
    budgets: usize,
    total_payouts: usize,
    pub(super) unauthorized_payouts: usize,
    pub(super) payouts_without_budget: usize,
    pub(super) mismatched_budget_approval: usize,
    /// Epochs whose payout plus credits exceed the approved base reward.
    pub(super) over_budget_epochs: usize,
    /// Payouts plus credits.
    pub(super) total_issued: Quantity,
    /// Amounts that relays still owe after debit resolutions.
    pub(super) outstanding_recovery: Quantity,
    /// Why the ledger does not replay, if it does not.
    pub(super) ledger_error: Option<String>,
}

impl BudgetAuditSummary {
    pub(super) fn failure_count(&self) -> usize {
        usize::from(!self.policy_approved)
            + self.unauthorized_payouts
            + self.payouts_without_budget
            + self.mismatched_budget_approval
            + self.over_budget_epochs
            + usize::from(self.ledger_error.is_some())
    }
}

pub(super) fn audit_budget(
    state: &IncentivesState,
    expected_budget: [u8; 32],
) -> Result<BudgetAuditSummary> {
    let budgets = state.budget_configs()?;
    let mut summary = BudgetAuditSummary {
        policy_approved: budgets.iter().all(|budget| budget.validate().is_ok())
            && budgets
                .last()
                .is_some_and(|budget| budget.budget_approval_id == Some(expected_budget)),
        configured_budget_approval_id: state.active_budget()?.budget_approval_id.clone(),
        budgets: budgets.len(),
        total_payouts: state.payouts.len(),
        ledger_error: build_payout_service(state, expected_budget)
            .err()
            .map(|err| format!("{err:#}")),
        ..BudgetAuditSummary::default()
    };
    let mut credits: BTreeMap<(String, u32), Quantity> = BTreeMap::new();
    for dispute in &state.disputes {
        let StoredDisputeStatus::Resolved {
            kind,
            amount: Some(amount),
            ..
        } = &dispute.status
        else {
            continue;
        };
        let total = match kind {
            StoredResolutionKind::Credit => credits
                .entry((dispute.relay_id_hex.clone(), dispute.epoch))
                .or_default(),
            StoredResolutionKind::Debit => &mut summary.outstanding_recovery,
            StoredResolutionKind::NoChange => continue,
        };
        *total = total.checked_add(amount)?;
    }
    for payout in &state.payouts {
        let mut issued = payout.payout_amount.clone();
        if let Some(credit) = credits.get(&(relay_id_to_hex(payout.relay_id), payout.epoch)) {
            issued = issued.checked_add(credit)?;
        }
        summary.total_issued = summary.total_issued.checked_add(&issued)?;
        let Some(approval) = payout.budget_approval_id else {
            summary.payouts_without_budget += 1;
            continue;
        };
        let Some(budget) = budgets
            .iter()
            .find(|budget| budget.budget_approval_id == Some(approval))
        else {
            summary.mismatched_budget_approval += 1;
            continue;
        };
        summary.over_budget_epochs += usize::from(issued > budget.base_reward);
        let authorized = budget
            .payout_route(payout.relay_id, payout.epoch)
            .is_ok_and(|route| {
                route.beneficiary == payout.beneficiary
                    && route.bond.bond_asset_id == payout.payout_asset_id
            });
        summary.unauthorized_payouts += usize::from(!authorized);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::{
        reward_state::StoredDisputeRecord,
        tests::{
            incentives_submission_fixture, sample_account_id, sample_budget_id,
            sample_reward_config, write_bond_file,
        },
    };

    /// Daemon configuration with the approved bond file for every route.
    fn complete() -> (DaemonConfig, Vec<tempfile::NamedTempFile>, RewardConfig) {
        let budget = sample_reward_config();
        let mut files = Vec::new();
        let mut relays = HashMap::new();
        for route in &budget.payout_routes {
            let file = write_bond_file(&route.bond);
            relays.insert(
                route.bond.relay_id,
                DaemonRelayEntry {
                    relay_hex: relay_id_to_hex(route.bond.relay_id),
                    beneficiary: route.beneficiary.clone(),
                    bond_path: file.path().to_owned(),
                },
            );
            files.push(file);
        }
        let config = DaemonConfig {
            relays,
            metrics_textfile: None,
        };
        (config, files, budget)
    }

    #[test]
    fn incentives_bond_audit_covers_every_approved_route() {
        let (mut config, _files, budget) = complete();
        let summary = audit_bonds(&config, &budget);
        assert_eq!((summary.satisfied, summary.errors.len()), (3, 0));

        // An empty relay list audits nothing and must not pass.
        let empty = DaemonConfig {
            relays: HashMap::new(),
            metrics_textfile: None,
        };
        let summary = audit_bonds(&empty, &budget);
        assert_eq!((summary.missing_config, summary.errors.len()), (3, 3));

        let stranger = DaemonRelayEntry {
            relay_hex: relay_id_to_hex([9; 32]),
            beneficiary: sample_account_id("other"),
            bond_path: PathBuf::from("/nonexistent"),
        };
        config.relays.insert([9; 32], stranger);
        let summary = audit_bonds(&config, &budget);
        assert_eq!((summary.unrouted_relays, summary.errors.len()), (1, 1));
    }

    #[test]
    fn incentives_bond_audit_names_the_first_difference() {
        let (config, files, budget) = complete();
        let audit = |bond: &RelayBondLedgerEntryV1| {
            fs::write(files[2].path(), norito::to_bytes(bond).unwrap()).unwrap();
            audit_bonds(&config, &budget)
        };
        let approved = budget.payout_routes[2].bond.clone();
        let foreign = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("other", "universal").unwrap(),
            "coin".parse().unwrap(),
        );
        // A wrong asset is found for relays with and without exit capability.
        for exit_capable in [true, false] {
            let summary = audit(&RelayBondLedgerEntryV1 {
                bond_asset_id: foreign.clone(),
                exit_capable,
                ..approved.clone()
            });
            assert_eq!((summary.asset_mismatch, summary.errors.len()), (1, 1));
        }
        let summary = audit(&RelayBondLedgerEntryV1 {
            bonded_amount: 999_u32.into(),
            ..approved.clone()
        });
        assert_eq!((summary.insufficient_bond, summary.errors.len()), (1, 1));
        let summary = audit(&RelayBondLedgerEntryV1 {
            bonded_amount: 1_999_u32.into(),
            ..approved.clone()
        });
        assert_eq!((summary.unapproved_bond, summary.errors.len()), (1, 1));
        assert_eq!(audit(&approved).errors.len(), 0);
        fs::write(files[2].path(), b"broken").unwrap();
        let summary = audit_bonds(&config, &budget);
        assert_eq!((summary.missing_bond, summary.errors.len()), (1, 1));
    }

    #[test]
    fn incentives_budget_audit_counts_disputes() {
        let mut state = incentives_submission_fixture();
        let summary = audit_budget(&state, sample_budget_id()).unwrap();
        assert_eq!(summary.failure_count(), 0);
        assert_eq!(summary.total_issued, 200_u32.into());

        // Both payouts used the full base reward, so any stored credit exceeds the budget.
        let stored = |id, kind, sequence| StoredDisputeRecord {
            id,
            relay_id_hex: relay_id_to_hex(state.payouts[0].relay_id),
            epoch: 7,
            submitted_by: sample_account_id("operator"),
            requested_amount: 1_u32.into(),
            filed_at_unix: 1,
            reason: "edited".into(),
            requested_adjustment: None,
            status: StoredDisputeStatus::Resolved {
                sequence,
                resolved_at_unix: 2,
                kind,
                amount: Some(3_u32.into()),
                notes: String::new(),
            },
        };
        let debit = stored(0, StoredResolutionKind::Debit, 0);
        let credit = stored(1, StoredResolutionKind::Credit, 1);
        state.disputes = vec![debit, credit];
        let summary = audit_budget(&state, sample_budget_id()).unwrap();
        assert_eq!(summary.over_budget_epochs, 1);
        assert_eq!(summary.total_issued, 203_u32.into());
        assert_eq!(summary.outstanding_recovery, 3_u32.into());
        assert!(summary.ledger_error.is_some());
        assert_eq!(summary.failure_count(), 2);
    }
}
