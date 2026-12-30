//! Prometheus textfile derived from the durable payout ledger and the last poll.
//!
//! The daemon holds no counters of its own, so a restart cannot reset them. The node exporter's
//! textfile collector serves the file; the daemon opens no listener.
use super::reward_recompute::exact_nanos;
use super::*;
use soranet_incentives::RewardSkipReason;

#[derive(Default)]
struct RelayTotals {
    skips: [u64; RewardSkipReason::ALL.len()],
    rewarded: u64,
    paid_nanos: u128,
    credit_nanos: u128,
    recovery_nanos: u128,
}

fn add(total: &mut u128, amount: &Quantity) -> Result<()> {
    *total = total
        .checked_add(exact_nanos(amount)?)
        .ok_or_else(|| eyre!("reward metric left the u128 range"))?;
    Ok(())
}

/// Render every metric. Approved relays and known skip reasons start at zero so that an alert
/// on the first increase has a previous sample. `poll` is absent while payouts are halted, because
/// the daemon reads no input then.
fn render(
    state: &IncentivesState,
    poll: Option<&DaemonIterationSummary>,
    now_unix: u64,
) -> Result<String> {
    let mut relays: BTreeMap<RelayId, RelayTotals> = state
        .budgets
        .iter()
        .flat_map(|budget| &budget.payout_routes)
        .map(|route| (route.bond.relay_id, RelayTotals::default()))
        .collect();
    for payout in &state.payouts {
        let totals = relays.entry(payout.relay_id).or_default();
        if payout.is_zero_amount() {
            let label = metadata_get_string(&payout.metadata, "skip_reason");
            let index = RewardSkipReason::ALL
                .iter()
                .position(|reason| label.as_deref() == Some(reason.label()))
                .ok_or_else(|| eyre!("a recorded zero payout names no known skip reason"))?;
            totals.skips[index] += 1;
        } else {
            totals.rewarded += 1;
            add(&mut totals.paid_nanos, &payout.payout_amount)?;
        }
    }
    let mut actions = BTreeMap::from([
        ("filed", state.disputes.len()),
        ("rejected", 0),
        ("resolved_no_change", 0),
        ("resolved_credit", 0),
        ("resolved_debit", 0),
    ]);
    for dispute in &state.disputes {
        let action = match &dispute.status {
            StoredDisputeStatus::Open => continue,
            StoredDisputeStatus::Rejected { .. } => "rejected",
            StoredDisputeStatus::Resolved { kind, amount, .. } => {
                let totals = relays
                    .entry(relay_id_from_hex(&dispute.relay_id_hex)?)
                    .or_default();
                match (kind, amount) {
                    (StoredResolutionKind::Credit, Some(amount)) => {
                        add(&mut totals.credit_nanos, amount)?;
                    }
                    (StoredResolutionKind::Debit, Some(amount)) => {
                        add(&mut totals.recovery_nanos, amount)?;
                    }
                    _ => {}
                }
                match kind {
                    StoredResolutionKind::NoChange => "resolved_no_change",
                    StoredResolutionKind::Credit => "resolved_credit",
                    StoredResolutionKind::Debit => "resolved_debit",
                }
            }
        };
        *actions.entry(action).or_default() += 1;
    }

    let relays: Vec<_> = relays
        .iter()
        .map(|(relay, totals)| (relay_id_to_hex(*relay), totals))
        .collect();
    let base = Quantity::from_str(&state.active_budget()?.base_reward)
        .map_err(|err| eyre!("invalid base_reward: {err}"))?;
    let mut out = String::new();
    writeln!(out, "# TYPE soranet_reward_base_payout_nanos gauge")?;
    writeln!(
        out,
        "soranet_reward_base_payout_nanos {}",
        exact_nanos(&base)?
    )?;
    writeln!(out, "# TYPE soranet_reward_events_total counter")?;
    for (relay, totals) in &relays {
        let skipped: u64 = totals.skips.iter().sum();
        for (result, count) in [("rewarded", totals.rewarded), ("skipped", skipped)] {
            writeln!(
                out,
                "soranet_reward_events_total{{relay=\"{relay}\",result=\"{result}\"}} {count}"
            )?;
        }
    }
    writeln!(out, "# TYPE soranet_reward_payout_nanos_total counter")?;
    for (relay, totals) in &relays {
        writeln!(
            out,
            "soranet_reward_payout_nanos_total{{relay=\"{relay}\",result=\"rewarded\"}} {}",
            totals.paid_nanos
        )?;
    }
    writeln!(out, "# TYPE soranet_reward_skips_total counter")?;
    for (relay, totals) in &relays {
        for (reason, count) in RewardSkipReason::ALL.iter().zip(totals.skips) {
            writeln!(
                out,
                "soranet_reward_skips_total{{relay=\"{relay}\",reason=\"{}\"}} {count}",
                reason.label()
            )?;
        }
    }
    writeln!(out, "# TYPE soranet_reward_adjustment_nanos_total counter")?;
    for (relay, totals) in &relays {
        for (kind, nanos) in [
            ("credit", totals.credit_nanos),
            ("recovery", totals.recovery_nanos),
        ] {
            writeln!(
                out,
                "soranet_reward_adjustment_nanos_total{{relay=\"{relay}\",kind=\"{kind}\"}} {nanos}"
            )?;
        }
    }
    writeln!(out, "# TYPE soranet_reward_disputes_total counter")?;
    for (action, count) in actions {
        writeln!(
            out,
            "soranet_reward_disputes_total{{action=\"{action}\"}} {count}"
        )?;
    }
    if let Some(poll) = poll {
        // A refused input stays in the inbox and is refused again by every poll, so a counter
        // would count polls. The gauge shows how many inputs wait for the operator.
        writeln!(out, "# TYPE soranet_reward_refused_inputs gauge")?;
        for (reason, count) in [
            ("unconfigured_relay", poll.skipped_missing_config),
            ("unusable_bond", poll.skipped_missing_bond),
            ("rejected_report", poll.rejected_reports),
        ] {
            writeln!(
                out,
                "soranet_reward_refused_inputs{{reason=\"{reason}\"}} {count}"
            )?;
        }
    }
    writeln!(out, "# TYPE soranet_reward_halted gauge")?;
    writeln!(
        out,
        "soranet_reward_halted {}",
        u8::from(state.halted.is_some())
    )?;
    writeln!(
        out,
        "# TYPE soranet_reward_textfile_timestamp_seconds gauge"
    )?;
    writeln!(out, "soranet_reward_textfile_timestamp_seconds {now_unix}")?;
    Ok(out)
}

/// Replace the textfile. It is world-readable because the collector runs as another user and the
/// content is public.
pub(super) fn write(
    path: &Path,
    state: &IncentivesState,
    poll: Option<&DaemonIterationSummary>,
    now_unix: u64,
) -> Result<()> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let publish = || -> Result<()> {
        let mut staged = tempfile::NamedTempFile::new_in(directory)?;
        staged.write_all(render(state, poll, now_unix)?.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            staged
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o644))?;
        }
        staged.persist(path)?;
        Ok(())
    };
    publish().wrap_err_with(|| format!("failed to write metrics textfile `{}`", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::tests::{incentives_submission_fixture, sample_reward_config};

    fn lines(text: &str) -> BTreeMap<&str, &str> {
        text.lines()
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.rsplit_once(' ').unwrap())
            .collect()
    }

    #[test]
    fn incentives_textfile_derives_every_counter_from_the_ledger() {
        let mut state = incentives_submission_fixture();
        let relay = hex::encode(state.payouts[0].relay_id);
        state.payouts[1].payout_amount = Quantity::zero();
        state.payouts[1].metadata.insert(
            "skip_reason".parse().unwrap(),
            iroha_primitives::json::Json::new(RewardSkipReason::InsufficientBond.label()),
        );
        let poll = DaemonIterationSummary {
            skipped_missing_config: 2,
            rejected_reports: 1,
            ..DaemonIterationSummary::default()
        };
        let text = render(&state, Some(&poll), 77).unwrap();
        let values = lines(&text);
        let events = |result| {
            format!("soranet_reward_events_total{{relay=\"{relay}\",result=\"{result}\"}}")
        };
        assert_eq!(values[events("rewarded").as_str()], "1");
        assert_eq!(values[events("skipped").as_str()], "1");
        let paid =
            format!("soranet_reward_payout_nanos_total{{relay=\"{relay}\",result=\"rewarded\"}}");
        assert_eq!(values[paid.as_str()], "100000000000");
        let skips: Vec<_> = values
            .iter()
            .filter(|(name, _)| name.starts_with("soranet_reward_skips_total"))
            .collect();
        // Every approved relay and reason has a sample, also at zero.
        assert_eq!(
            skips.len(),
            sample_reward_config().payout_routes.len() * RewardSkipReason::ALL.len()
        );
        assert_eq!(skips.iter().filter(|(_, count)| **count == "1").count(), 1);
        assert_eq!(values["soranet_reward_halted"], "0");
        assert_eq!(values["soranet_reward_textfile_timestamp_seconds"], "77");
        assert_eq!(
            values["soranet_reward_disputes_total{action=\"filed\"}"],
            "0"
        );

        for (reason, count) in [
            ("unconfigured_relay", "2"),
            ("unusable_bond", "0"),
            ("rejected_report", "1"),
        ] {
            let refused = format!("soranet_reward_refused_inputs{{reason=\"{reason}\"}}");
            assert_eq!(values[refused.as_str()], count);
        }
        let halted = render(&state, None, 77).unwrap();
        assert!(!halted.contains("soranet_reward_refused_inputs"));

        // A restart reads the same ledger and reports the same counters.
        let bytes = norito::json::to_vec(&state).unwrap();
        let restarted: IncentivesState = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(render(&restarted, Some(&poll), 77).unwrap(), text);

        state.payouts[1].metadata = Metadata::default();
        assert!(render(&state, None, 77).is_err());
    }

    #[test]
    fn incentives_textfile_is_replaced_atomically_and_readable_by_the_collector() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("soranet_rewards.prom");
        let mut state = IncentivesState::new(&sample_reward_config());
        write(&path, &state, None, 1).unwrap();
        state.halted = Some(reward_state::HaltRecord {
            reason: "test".into(),
            halted_at_unix: 1,
        });
        write(&path, &state, None, 2).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(lines(&text)["soranet_reward_halted"], "1");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
        assert!(write(&dir.path().join("absent/x.prom"), &state, None, 1).is_err());
    }
}
