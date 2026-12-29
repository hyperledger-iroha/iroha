//! Duties that fall due in the two blocks of the run and that the run cannot carry out safely.
//!
//! The run has block keys and no beacon signer, and it stops after A+2. A+1 becomes final before
//! A+2 is proposed. So a duty of A+2 that this run cannot fulfil leaves a final A+1 without a
//! successor, and no step before it would notice. [`require_none`] refuses such an A while
//! nothing is signed.
//!
//! [`require_no_trigger`] refuses triggers that run in a block without a transaction for them.
//! They could change what the validators signed. [`require_no_fee_registry`] refuses payouts of
//! validation fees, which nobody tried on a converted State. Every other duty of a block needs
//! no signature and refuses only damaged rows.
//!
//! TODO: delete this file with the feature after the adoption.

use crate::{
    runtime::deferred_consent::trigger_ready,
    smartcontracts::isi::triggers::{
        set::{SetReadOnly as _, effective_time_filter},
        trigger_is_enabled,
    },
    state::{StateView, WorldReadOnly},
    sumeragi::epoch_beacon,
    validation_fee::POLICY_REGISTRY_ID,
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    events::time::{ExecutionTime, TimeEventFilter},
    ivm_c10::EventFilterBoxC10V1,
    sumeragi::epoch::ValidatorEpochContextV1,
    trigger::TriggerId,
};
use mv::storage::StorageReadOnly as _;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// What `epoch` demands of its block at `height`, if the run cannot make such a block.
fn epoch_duty(
    world: &impl WorldReadOnly,
    epoch: &ValidatorEpochContextV1,
    height: u64,
) -> Result<Option<&'static str>, String> {
    let range = &epoch.authorization;
    Ok(
        if epoch_beacon::required(SumeragiRootScope::Global, world, epoch, height)? {
            Some("must carry a beacon pulse, and this run has no beacon signer")
        } else if height == range.last_height {
            Some("ends its epoch and elects the next committee")
        } else if height == range.first_height {
            Some("begins a new epoch")
        } else {
            None
        },
    )
}

/// The first of the two blocks after `archived` that the run cannot make, with the reason.
///
/// `epoch` is the one of A+1. If A+1 has no duty, A+2 is in the same epoch.
fn first_duty(
    world: &impl WorldReadOnly,
    epoch: &ValidatorEpochContextV1,
    archived: u64,
) -> Result<Option<(u64, &'static str)>, String> {
    for step in [1, 2] {
        let height = archived
            .checked_add(step)
            .ok_or("no block follows the last archived height")?;
        if let Some(duty) = epoch_duty(world, epoch, height)? {
            return Ok(Some((height, duty)));
        }
    }
    Ok(None)
}

/// The first height after the refused `archived` at which the run can start.
///
/// After a refused height the same epoch has no allowed one, so this is always the first height
/// of an epoch. The end of the next epoch comes from its frozen committee, or else from the epoch
/// length, as in the election. The program checks the later A again, so this only advises.
fn next_allowed(
    world: &impl WorldReadOnly,
    epoch: &ValidatorEpochContextV1,
    archived: u64,
) -> Option<u64> {
    let mut later = epoch.clone();
    let range = &mut later.authorization;
    range.epoch = range.epoch.checked_add(1)?;
    range.first_height = range.last_height.checked_add(1)?;
    range.last_height = match world.validator_committee_transitions().get(&range.epoch) {
        Some(transition) => transition.preparation.last_height,
        None => {
            let parameters = world.sumeragi_npos_parameters().ok()??;
            range
                .last_height
                .checked_add(parameters.epoch_length_blocks.get())?
        }
    };
    [epoch, &later].into_iter().find_map(|epoch| {
        let first = epoch.authorization.first_height;
        (first > archived && matches!(first_duty(world, epoch, first), Ok(None))).then_some(first)
    })
}

/// Refuse an A after which A+1 or A+2 needs the beacon, ends an epoch or begins one.
///
/// With `L` the last height of an epoch, these are the heights `L - 3` to `L`: the block at
/// `L - 1` carries the pulse and the one at `L` elects. That holds for the installed threshold
/// beacon of the original network, which its signed genesis fixes. A post-quantum beacon would
/// also need the block at `L - 2`, and then `L - 4` is refused too. Everything is read from the
/// State at A, so the rule holds for every epoch and every epoch length.
///
/// # Errors
/// Names the block, its duty and the next allowed A. Also refuses a State without a committee
/// for A+1.
pub(super) fn require_none(world: &impl WorldReadOnly, archived: u64) -> Result<(), String> {
    let first = archived
        .checked_add(1)
        .ok_or("no block follows the last archived height")?;
    let epoch = &world
        .consensus_schedule()
        .ready(first)
        .map_err(|error| {
            format!("the State at A = {archived} has no committee for block {first}: {error}")
        })?
        .epoch;
    let Some((height, duty)) = first_duty(world, epoch, archived)? else {
        return Ok(());
    };
    let next = next_allowed(world, epoch, archived).map_or_else(
        || "This State names no allowed A in this epoch or in the next one".to_owned(),
        |next| format!("The next allowed A is {next}"),
    );
    let range = &epoch.authorization;
    Err(format!(
        "the Taira cut cannot start at A = {archived}: block {height} {duty}. Epoch {} has the \
         blocks {} to {}. {next}",
        range.epoch, range.first_height, range.last_height
    ))
}

/// Refuse a State with a registry of validation fee policies. The original network has none.
///
/// Without the registry, a block does no work for these fees. With it, each block moves the
/// payouts on, and A+2 can read records of archived blocks that no trial of A+1 touches. Nobody
/// showed that this works on a converted State. Only a Parliament decision adds the registry.
///
/// # Errors
/// Names the parameter.
pub(super) fn require_no_fee_registry(
    world: &impl WorldReadOnly,
    archived: u64,
) -> Result<(), String> {
    let id = &*POLICY_REGISTRY_ID;
    if world.parameters().custom().get(id).is_none() {
        return Ok(());
    }
    Err(format!(
        "the Taira cut cannot start at A = {archived}: the State holds the parameter {}. The new \
         blocks would pay out validation fees, and no trial shows what block {} does then",
        id.name(),
        archived.saturating_add(2)
    ))
}

/// Whether a time trigger with this filter can still run. `time` is the time of A.
///
/// This finds only the names for a refusal. The State decides whether there is one.
/// `triggers/report.rs` of the adoption import has the same rule for the old text. Change both
/// together.
fn still_due(filter: &TimeEventFilter, retries: bool, time: Duration) -> bool {
    retries
        || match filter.0 {
            ExecutionTime::PreCommit => true,
            ExecutionTime::Schedule(schedule) => schedule.period_ms.map_or_else(
                || u128::from(schedule.start_ms) >= time.as_millis(),
                |period| period != 0,
            ),
        }
}

/// Refuse a State in which a trigger can run in A+1 or A+2 without a transaction for it.
///
/// A+1 runs every time trigger that falls due between `time`, the time of A, and its own time.
/// After a long pause these can be many. A pipeline trigger can run in every block, also in
/// A+2, which no trial executes.
///
/// When A+1 is final, the validators compare the State at A+1 with what they signed: contracts,
/// runtime selection and definitions, multisig accounts with their signers, and the reserved
/// names of old proposals. A trigger that changes one of them makes them refuse the last
/// statement, and nobody can go back then. Any account can register a multisig account, so the
/// trigger of any stranger is enough.
///
/// A trigger that is disabled, used up or past does not count, and neither does one whose
/// consent is missing at A+1. Only a transaction or another trigger could change that before
/// A+2. The rule does not look how far away the next run is: nobody knows how long the pause
/// lasts. A trigger on data events is allowed here: only a transaction that signed choices name
/// could fire it, and the trial refuses a transaction that does.
///
/// # Errors
/// Names the triggers that can run, and no other.
pub(super) fn require_no_trigger(
    view: &StateView<'_>,
    archived: u64,
    time: Duration,
) -> Result<(), String> {
    let world = view.world();
    let triggers = world.triggers();
    let ready = |id: &TriggerId| trigger_ready(world, id, archived.saturating_add(1));
    let c10 = || {
        world.c10_triggers().iter().filter(|(_, row)| {
            let action = &row.trigger().action;
            trigger_is_enabled(action.metadata()) && !action.repeats().is_depleted()
        })
    };
    let mut names = triggers
        .active_pipeline_trigger_ids()
        .iter()
        .map(|(id, _)| id)
        .chain(c10().filter_map(|(id, row)| {
            let filter = row.trigger().action.filter();
            matches!(filter, EventFilterBoxC10V1::Pipeline(_)).then_some(id)
        }))
        .filter(|id| ready(id))
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if view.time_trigger_clock_progress_required(time) {
        let before = names.len();
        names.extend(
            triggers
                .active_time_trigger_ids()
                .iter()
                .filter_map(|(id, _)| {
                    let action = triggers.time_triggers().get(id)?;
                    let filter = effective_time_filter(action);
                    still_due(&filter, action.retry_state.is_some(), time).then_some(id)
                })
                .chain(c10().filter_map(|(id, row)| {
                    let EventFilterBoxC10V1::Time(filter) = row.trigger().action.filter() else {
                        return None;
                    };
                    still_due(filter, row.retry_state().is_some(), time).then_some(id)
                }))
                .filter(|id| ready(id))
                .map(ToString::to_string),
        );
        if names.len() == before {
            names.push("a time trigger that this program cannot name".to_owned());
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the Taira cut cannot start at A = {archived}: triggers of this State can run in the new \
         blocks without a transaction and change what the validators signed: {}. Their owners \
         remove them, and then the network is frozen again",
        names.join(", ")
    ))
}
