//! Support for the actual native election. Assessment holds no installable result.

use super::*;
use crate::state::WorldStateSnapshot;
use iroha_data_model::sumeragi::epoch::ValidatorEpochBoundaryV1;

/// Signed support for one peer in the native E+2 preparation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeSeatSupport {
    /// An admitted statement already covers the entire frozen interval.
    Retained,
    /// This key still needs its own statement.
    Missing {
        /// First possible carrier by membership, conditional on installation.
        /// This may lie beyond the deadline. Membership can change again.
        first_carrier: u64,
    },
}

/// Keyed diagnostic for an open universal change and the ordinary NPoS election.
#[derive(Debug, PartialEq, Eq)]
pub enum UpgradeRotation {
    /// The local inspection cap was insufficient. Retry with the same snapshot.
    SupportLimit {
        /// Number of retained statements in this change's row.
        required: usize,
    },
    /// The ordinary election found too few eligible validators for a preparation.
    NoPreparation,
    /// Conditional on finality, complete preparation and actual handoff.
    Target {
        /// Exact scheduled change inspected.
        change: ChangeSetId,
        /// Exact unfiltered native preparation commitment.
        transition_id: [u8; 32],
        /// First E+2 height.
        first_height: u64,
        /// Inclusive last E+2 height.
        last_height: u64,
        /// All elected peers in native order, including any missing incumbents.
        target: Vec<(PeerId, UpgradeSeatSupport)>,
        /// Unsupported current peers absent from the target.
        departing_without_support: Vec<PeerId>,
        /// Earliest E+2 block start assuming timely inclusion from every missing
        /// key at its first opportunity. None if the window cannot accommodate it.
        earliest_possible_start: Option<u64>,
        /// Last E+2 carrier leaving another E+2 block start before expiry.
        last_handoff_carrier: Option<u64>,
    },
}

/// Inspect one change against the original funded election at the next boundary.
///
/// Use one committed B−1 snapshot. The lookup reads one change, checks at most
/// two committees' signatures and never changes the election. The result describes
/// membership and timing only. It cannot establish activation order, elapsed notice,
/// live obligations, release support, readiness of a preparation or finality.
///
/// # Errors
/// Rejects an absent, closed or inconsistent change or an invalid boundary.
/// Propagates native source and allocation refusals without assuming a roster.
pub fn assess_upgrade_rotation(
    snapshot: &impl WorldStateSnapshot,
    id: ChangeSetId,
    statement_limit: usize,
    budget: &AllocationBudget,
) -> Result<UpgradeRotation, Attempt<ScheduleError>> {
    let world = snapshot.world();
    let schedule = world.consensus_schedule();
    if !schedule.is_well_formed() {
        return Err(Attempt::Rejected(ScheduleError::Malformed));
    }
    let tip = schedule
        .tip()
        .ok_or(Attempt::Rejected(ScheduleError::Malformed))?;
    let height = tip
        .checked_add(1)
        .ok_or(Attempt::Rejected(ScheduleError::Malformed))?;
    let current = &schedule.ready(height).map_err(Attempt::Rejected)?.epoch;
    let record = world
        .runtime_change_sets()
        .get(&id)
        .ok_or_else(|| invalid("unknown upgrade".into()))?;
    if record.status != ChangeSetStatusV1::Scheduled
        || record.change_set.root != RootScopeV1::Universal
        || !record.in_support_window(tip)
    {
        return Err(invalid("expected an open universal upgrade".into()));
    }
    let required = record.attestations.len();
    if required > statement_limit {
        return Ok(UpgradeRotation::SupportLimit { required });
    }
    validate_prestate(world, current.network_id, id, record)?;
    let parameters = world
        .sumeragi_npos_parameters()
        .map_err(|error| error.map_rejection(ScheduleError::Epoch))?
        .ok_or_else(|| invalid("missing signed NPoS parameters".into()))?;
    let policy = ValidatorElectionPolicyV1::from_npos_parameters(&parameters).map_err(invalid)?;
    let frozen = freeze_boundary(
        world,
        snapshot.block_hashes(),
        current,
        &policy,
        height,
        budget,
    )
    .map_err(|error| error.map_rejection(ScheduleError::from))?
    .ok_or_else(|| invalid("upgrade rotation requires an epoch boundary".into()))?;
    assess_preparation(record, id, frozen.current(), frozen.boundary())
}

fn assess_preparation(
    record: &ChangeSetRecordV1,
    id: ChangeSetId,
    current: &ValidatorEpochContextV1,
    boundary: &ValidatorEpochBoundaryV1,
) -> Result<UpgradeRotation, Attempt<ScheduleError>> {
    let Some(preparation) = &boundary.preparation else {
        return Ok(UpgradeRotation::NoPreparation);
    };
    let seats = &preparation.committee;
    let current_keys = seat_keys(&current.committee);
    let target_keys = seat_keys(seats);
    let missing = missing_support(record, id, &current_keys, boundary.height)?;
    let departing_without_support = missing
        .iter()
        .filter(|key| !target_keys.contains(key))
        .cloned()
        .map(PeerId::new)
        .collect();
    let mut target = Vec::with_capacity(seats.len());
    let mut needs_carrier = false;
    for seat in seats {
        let key = seat.validator.public_key();
        let incumbent = current_keys.contains(key);
        let supported = if incumbent {
            !missing.contains(key)
        } else {
            // A returning key may have attested during an earlier tenure.
            retained_support(record, id, key, &target_keys, boundary.height)?
        };
        let status = if supported {
            UpgradeSeatSupport::Retained
        } else {
            let first_carrier = if incumbent {
                boundary.height
            } else if boundary
                .next
                .committee
                .iter()
                .any(|s| s.validator == seat.validator)
            {
                boundary.next.authorization.first_height
            } else {
                needs_carrier = true;
                preparation.first_height
            };
            UpgradeSeatSupport::Missing { first_carrier }
        };
        target.push((seat.validator.clone(), status));
    }
    let first_height = preparation.first_height;
    let last_height = preparation.last_height;
    let end = record.support_window_end();
    Ok(UpgradeRotation::Target {
        change: id,
        transition_id: preparation.transition_id().map_err(invalid)?,
        first_height,
        last_height,
        target,
        departing_without_support,
        earliest_possible_start: carrier_window::earliest_start(
            first_height,
            last_height,
            end,
            needs_carrier,
        ),
        last_handoff_carrier: carrier_window::last_carrier(first_height, last_height, end),
    })
}
