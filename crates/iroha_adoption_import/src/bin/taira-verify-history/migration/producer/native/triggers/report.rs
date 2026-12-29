//! The triggers that can act in the two blocks of the cut.
//!
//! This is a warning for the operator. A dry conversion before the freeze prints it, while the
//! owners can still remove these triggers on the old network. The conversion never refuses for
//! them. `duties` and `trial` of the cut program refuse, on the opened new State.
//!
//! The rule for time and pipeline triggers is the one of `duties::require_no_trigger` in
//! `iroha_core`: enabled, not used up, and for a time trigger a retry, a run before each commit,
//! a period, or a start that is not before the time of A. It stands here a second time, because
//! `duties` reads an opened new State inside `iroha_core`, and this report must read the old text
//! before a new State exists. There is one difference: `duties` leaves out a trigger whose
//! consent is missing. The old text holds no answer to that, so this report may name a trigger
//! more, and never one less. The old State has no table of C10 triggers.
//!
//! A trigger that stays in the archive is not in the new State, so it cannot act there, and this
//! report leaves it out. Every trigger with a program of its own is one of these (884), so its
//! start time for billing is not looked at.
use super::super::reconstruct::Parts;
use super::{
    Checked, Fields, Refusal, TAIRA_DISCRIMINANT, converted, fields,
    filters::{RetiredData, exact},
    member, named, rows,
};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    asset::{AssetDefinitionId, AssetId},
    events::{
        EventFilter as _,
        data::{
            DataEvent, DataEventFilter,
            prelude::{
                AssetChanged, AssetDefinitionEvent, AssetDefinitionTotalQuantityChanged, AssetEvent,
            },
        },
        time::{ExecutionTime, TimeEventFilter},
    },
    trigger::action::Repeats,
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;
use norito::json::{self, Value};
use std::collections::{BTreeMap, BTreeSet};

type Map = BTreeMap<String, String>;

/// The value of `__enabled`: a trigger runs unless it is false, zero or something else.
///
/// Keep this equal to `trigger_is_enabled` in `iroha_core`.
fn enabled(flag: Option<&str>) -> bool {
    flag.is_none_or(|flag| {
        json::from_str::<bool>(flag)
            .unwrap_or_else(|_| json::from_str::<u64>(flag).is_ok_and(|flag| flag != 0))
    })
}

/// Whether a time trigger can still run. `time` is the creation time of the newest block.
///
/// Keep this equal to `still_due` in `duties.rs` and to `time_action_requires_clock_progress` in
/// `state.rs`.
fn still_due(filter: TimeEventFilter, retries: bool, time: u64) -> bool {
    retries
        || match filter.0 {
            ExecutionTime::PreCommit => true,
            ExecutionTime::Schedule(schedule) => schedule
                .period_ms
                .map_or_else(|| schedule.start_ms >= time, |period| period != 0),
        }
}

/// Whether one of the two transactions can fire a data trigger, and under which condition.
///
/// Each of the two writes one log entry and pays its fee. A log entry gives no event. The fee is
/// burned from the balance of the signer (`charge_nexus_fee_input`), and that gives two events.
/// The filter of this release decides about both. The signer and the domain of the fee asset are
/// not known here. So the filter gets the ones that it names, and they become the condition.
fn fires(old: RetiredData, fee: &AssetDefinitionId, addresses: &Map) -> Checked<Option<String>> {
    let signer = match &old {
        RetiredData::Asset(filter) => filter.id_matcher.as_ref().map(|asset| &asset.account),
        _ => None,
    }
    .map(|account| {
        let id = predecessor_id_bytes(account).map_err(|_| 889u32)?;
        retired_literal(&id, TAIRA_DISCRIMINANT).map_err(|_| 889u32)
    })
    .transpose()?;
    let filter = old.project(addresses)?;
    let payer = match &filter {
        DataEventFilter::Asset(filter) => filter.id_matcher().as_ref(),
        _ => None,
    };
    let payer = match (payer, addresses.values().next()) {
        (Some(asset), _) => asset.account().clone(),
        // Every account gives the same answer here.
        (None, Some(address)) => AccountId::parse_encoded(address).map_err(|_| 889u32)?,
        (None, None) => return Err(889),
    };
    let domain = match &filter {
        DataEventFilter::Domain(filter) => Some(match filter.id_matcher() {
            Some(domain) => domain.clone(),
            None => DomainId::try_new("any", "universal").map_err(|_| 889u32)?,
        }),
        _ => None,
    };
    let events = [
        DataEvent::asset(
            AssetEvent::Removed(AssetChanged {
                asset: AssetId::new(fee.clone(), payer),
                amount: Quantity::from(1_u32),
            }),
            domain.clone(),
        ),
        DataEvent::asset_definition(
            AssetDefinitionEvent::TotalQuantityChanged(AssetDefinitionTotalQuantityChanged {
                asset_definition: fee.clone(),
                total_amount: Quantity::from(1_u32),
            }),
            domain.clone(),
        ),
    ];
    if !events.iter().any(|event| filter.matches(event)) {
        return Ok(None);
    }
    Ok(Some(match (signer, domain) {
        (Some(signer), _) => format!("kind=data only_if_the_fee_is_paid_by={signer}"),
        (None, Some(domain)) => format!("kind=data only_if_the_fee_asset_is_in={domain}"),
        (None, None) => "kind=data".to_owned(),
    }))
}

/// The kind of a trigger that can act, with its condition. `None` means that it cannot act.
fn acts(
    raw: &str,
    store: &str,
    row: &Fields,
    time: u64,
    fee: &AssetDefinitionId,
    addresses: &Map,
) -> Checked<Option<String>> {
    let text = |name: &str| member(row, name).map(|span| &raw[span]);
    let meta = fields(raw, member(row, "metadata")?)?;
    let repeats: Repeats = json::from_str(text("repeats")?).map_err(|_| 889u32)?;
    if repeats.is_depleted() || !enabled(meta.get("__enabled").map(|span| &raw[span.clone()])) {
        return Ok(None);
    }
    let filter = text("filter")?;
    Ok(match store {
        "pipeline_triggers" => Some("kind=pipeline".to_owned()),
        "time_triggers" => {
            let filter: TimeEventFilter = json::from_str(filter).map_err(|_| 889u32)?;
            let kind = match filter.0 {
                ExecutionTime::PreCommit => "kind=pre-commit",
                ExecutionTime::Schedule(_) => "kind=time",
            };
            still_due(filter, text("retry_state")? != "null", time).then(|| kind.to_owned())
        }
        "data_triggers" => fires(exact(filter, 889)?, fee, addresses)?,
        // A trigger by call needs a transaction that calls it. The two transactions call none.
        _ => None,
    })
}

/// One value of a table of the source State.
fn stored(table: Option<&str>, path: &str) -> Checked<Value> {
    json::from_str::<Value>(table.ok_or(889u32)?)
        .ok()
        .and_then(|table| table.pointer(path).cloned())
        .ok_or(889)
}

/// One line for each trigger of the source State that can act in the two new blocks, or one line
/// that says that there is none.
///
/// A trigger that cannot be read is named as unreadable. The conversion refuses a table with one.
///
/// # Errors
///
/// 889: the time of the newest block or the fee asset cannot be read. Every other code: the
/// table of triggers as a whole has another form. The conversion refuses each of them too.
pub(in super::super) fn lines(
    state: &Parts<'_>,
    world: &Parts<'_>,
    addresses: &Map,
) -> Result<Vec<String>, Refusal> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let time = stored(
        state.get("native_execution_tip").map(|raw| raw.as_ref()),
        "/blocks/creation_time_ms",
    )?
    .as_u64()
    .ok_or(889u32)?;
    let fee: AssetDefinitionId = stored(
        world.get("parameters").map(|raw| raw.as_ref()),
        "/blocks/custom/root_fees_v1/payload/fee_asset_id",
    )?
    .as_str()
    .and_then(|fee| fee.parse().ok())
    .ok_or(889u32)?;
    let raw = world.get("triggers").ok_or(889u32)?;
    // A table that the conversion refuses has no such list. Then every trigger is looked at.
    let left: BTreeSet<_> = converted(raw, addresses)
        .map(|(_, left)| left)
        .unwrap_or_default()
        .into_iter()
        .filter(|row| !row.undo)
        .map(|row| row.key)
        .collect();
    let mut lines = Vec::new();
    rows(raw, |store, current, id, action| {
        if !current || left.contains(&format!("{store}/{id}")) {
            return Ok(());
        }
        let end = match fields(raw, action.clone())
            .and_then(|row| acts(raw, store, &row, time, &fee, addresses))
        {
            Ok(end) => end,
            Err(code) => Some(format!("kind=unreadable({code})")),
        };
        if let Some(end) = end {
            lines.push(format!(
                "trigger_can_act_in_the_new_blocks {} {end}",
                named(raw, store, id, action)
            ));
        }
        Ok(())
    })?;
    if lines.is_empty() {
        lines.push("trigger_can_act_in_the_new_blocks none".to_owned());
    }
    Ok(lines)
}

#[cfg(test)]
#[path = "report/tests.rs"]
mod tests;
