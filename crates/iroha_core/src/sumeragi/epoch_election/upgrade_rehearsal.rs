//! Read-only assessment of ordinary rotation and a proposed single-election exclusion.
//! The result carries no preparation, authorization, voting rights or signing capability.

use super::*;
mod carrier_window;
mod rotation;
use crate::{execution_attempt::canonical_decode_attempt_error, sumeragi::schedule::ScheduleError};
use iroha_data_model::runtime::lifecycle::{
    ChangeSetId, ChangeSetRecordV1, ChangeSetStatusV1, RootScopeV1, checked_change_set_id_v1,
    checked_selection_id_v1,
};
pub use rotation::{UpgradeRotation, UpgradeSeatSupport, assess_upgrade_rotation};

/// Diagnostic for the universal root's first due change at a pristine NPoS boundary.
#[derive(Debug, PartialEq, Eq)]
pub enum UpgradeElectionRehearsal {
    /// No pending change eligible for this rehearsal, or all keys already support it.
    NoReplacement,
    /// A different E+1 committee is already taking over. Reassess after handoff.
    Handoff,
    /// E+2 cannot both admit new support and observe it at the next block start.
    WindowTooShort,
    /// More than f incumbent keys have no support. No automatic exclusion is proposed.
    InsufficientSupport,
    /// The ranked eligible pool cannot replace the missing keys without shrinking the committee.
    InsufficientSpares,
    /// Proposed E+2 membership. Even these keys must complete ordinary preparation,
    /// be seated under the incumbent selection and attest before activation.
    Candidate {
        /// Exact scheduled change under review.
        change: ChangeSetId,
        /// First height at which a newly seated key could submit support.
        first_carrier: u64,
        /// Last carrier leaving a block start in both this epoch and the frozen window.
        last_carrier: u64,
        /// Commitment to the exact proposed preparation, including its parent anchor
        /// and preparing authorization. No certificate or installer is returned.
        transition_id: [u8; 32],
        /// Canonically ordered proposed peers, bounded by the native committee cap.
        target: Vec<PeerId>,
    },
}

/// Compare a proposed one-election exclusion with the authentic B−1 boundary inputs.
/// Callers choose neither the missing keys nor the spares. No result is installable.
///
/// # Errors
/// Returns the native schedule or custody refusal on malformed or unavailable source
/// data. An inconsistent signed support record also refuses the rehearsal.
pub fn rehearse_upgrade_election(
    world: &impl WorldReadOnly,
    hashes: &(impl BlockHashRead + ?Sized),
    policy: &ValidatorElectionPolicyV1,
    height: u64,
    budget: &AllocationBudget,
) -> Result<UpgradeElectionRehearsal, Attempt<ScheduleError>> {
    use UpgradeElectionRehearsal as Outcome;
    let schedule = world.consensus_schedule();
    if !schedule.is_well_formed() {
        return Err(Attempt::Rejected(ScheduleError::Malformed));
    }
    let current = &schedule.ready(height).map_err(Attempt::Rejected)?.epoch;
    let inputs = boundary_inputs(world, hashes, current, policy, height, budget, world, None)
        .map_err(|error| error.map_rejection(ScheduleError::from))?
        .ok_or_else(|| invalid("upgrade rehearsal requires an epoch boundary".into()))?;
    if inputs.committee != current.committee.as_slice()
        || inputs.authorization.authority_id != current.authorization.authority_id
    {
        return Ok(Outcome::Handoff);
    }
    let records = world.runtime_change_sets();
    let Some((id, record)) = records
        .iter()
        .filter(|(_, row)| row.status == ChangeSetStatusV1::Scheduled)
        .min_by_key(|(id, row)| (row.change_set.effective_height, **id))
    else {
        return Ok(Outcome::NoReplacement);
    };
    let change = &record.change_set;
    if change.root != RootScopeV1::Universal || !record.in_support_window(height.saturating_sub(1))
    {
        return Ok(Outcome::NoReplacement);
    }
    validate_prestate(world, current.network_id, *id, record)?;
    let committee = seat_keys(&current.committee);
    let missing = missing_support(record, *id, &committee, height)?;
    if missing.is_empty() {
        return Ok(Outcome::NoReplacement);
    }
    if missing.len() > (committee.len() - 1) / 3 {
        return Ok(Outcome::InsufficientSupport);
    }
    let Some(last_carrier) = carrier_window::last_carrier(
        inputs.future_first,
        inputs.future_last,
        record.support_window_end(),
    ) else {
        return Ok(Outcome::WindowTooShort);
    };
    // A governed voting upgrade can change the suite for E+2. Reuse the
    // native draw's suite when ranking replacements for that same election.
    let Some((peer, _)) = inputs.future.members().next() else {
        return Ok(Outcome::InsufficientSpares);
    };
    let elected = peer
        .public_key()
        .try_algorithm()
        .map_err(|error| invalid(error.to_string()))?;
    let source = CheckedElectionView::new(world, policy, budget)
        .map_err(|error| error.map_rejection(ScheduleError::from))?;
    let target = source
        .select_excluding(
            elected,
            current.network_id,
            current.authorization.epoch,
            inputs.entropy.election_seed,
            inputs.future_first,
            inputs.future_last,
            world.validator_committee_transitions().get(&inputs.authorization.epoch)
                .filter(|_| inputs.authorization.decision == iroha_data_model::sumeragi::epoch::ValidatorEpochDecisionV1::RetainAndCancel)
                .map(|attempt| super::CancelledPreparation {
                    attempt,
                    pq: current.authorization.beacon == BeaconEpochBindingV1::PqV1,
                    incumbents: &current.committee,
                }),
            &missing,
        )
        .map_err(|error| error.map_rejection(ScheduleError::from))?;
    if target.seats().len() != inputs.future.members().len()
        || target.seats().len() < committee.len()
    {
        return Ok(Outcome::InsufficientSpares);
    }
    drop(source);
    let target = plan::FutureMembers::from_selection(&target)
        .map_err(|error| Attempt::Rejected(ScheduleError::from(error)))?;
    let transition_id = super::owned::preview_transition_id(&inputs, &target, budget)
        .map_err(|error| Attempt::Rejected(ScheduleError::from(error)))?;
    Ok(Outcome::Candidate {
        transition_id,
        last_carrier,
        change: *id,
        first_carrier: inputs.future_first,
        target: target.members().map(|(peer, _)| peer.clone()).collect(),
    })
}

fn invalid(message: String) -> Attempt<ScheduleError> {
    Attempt::Rejected(ScheduleError::Epoch(message))
}

fn seat_keys(
    seats: &[iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1],
) -> Vec<iroha_crypto::PublicKey> {
    seats
        .iter()
        .map(|seat| seat.validator.public_key().clone())
        .collect()
}

fn validate_prestate(
    world: &impl WorldReadOnly,
    network: NetworkId,
    id: ChangeSetId,
    record: &ChangeSetRecordV1,
) -> Result<(), Attempt<ScheduleError>> {
    let change = &record.change_set;
    // Preserve local encoding refusals so that a retry can use the same
    // committed parent. Only completed identities can establish a mismatch.
    let identity_error = |error| {
        canonical_decode_attempt_error(error, |cause| ScheduleError::Epoch(cause.to_string()))
    };
    if change.network != network
        || checked_change_set_id_v1(change).map_err(identity_error)? != id
        || checked_selection_id_v1(world.runtime_selection()).map_err(identity_error)?
            != change.predecessor
        || !record
            .attestations
            .windows(2)
            .all(|r| r[0].attestation.validator < r[1].attestation.validator)
    {
        return Err(invalid("inconsistent upgrade prestate".into()));
    }
    Ok(())
}

fn missing_support(
    record: &ChangeSetRecordV1,
    id: ChangeSetId,
    committee: &[iroha_crypto::PublicKey],
    height: u64,
) -> Result<Vec<iroha_crypto::PublicKey>, Attempt<ScheduleError>> {
    let mut missing = Vec::new();
    for key in committee {
        if !retained_support(record, id, key, committee, height)? {
            missing.push(key.clone());
        }
    }
    Ok(missing)
}

fn retained_support(
    record: &ChangeSetRecordV1,
    id: ChangeSetId,
    key: &iroha_crypto::PublicKey,
    committee: &[iroha_crypto::PublicKey],
    height: u64,
) -> Result<bool, Attempt<ScheduleError>> {
    let Ok(index) = record
        .attestations
        .binary_search_by(|row| row.attestation.validator.cmp(key))
    else {
        return Ok(false);
    };
    let signed = &record.attestations[index];
    if signed.attestation.tested_checkpoint >= height {
        return Err(invalid("support names an uncommitted checkpoint".into()));
    }
    crate::runtime::change_set::check_attestation(record, id, signed, committee)
        .map_err(|error| invalid(error.to_string()))?;
    Ok(true)
}
