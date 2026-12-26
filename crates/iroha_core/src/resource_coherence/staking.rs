//! Keep the next block's penalty index representable by the signed staking limits.

use iroha_data_model::{block::consensus::PublicLaneStakingPolicy, nexus::PublicLaneStakeShare};
use mv::storage::StorageReadOnly;

use super::PolicyCoherenceError;
use crate::{
    smartcontracts::isi::staking::PublicLaneStakeShareKey,
    state::{WorldReadOnly, WorldTransaction},
    validation_fee_rewards::{AsStakePrefix, StakeBounds},
};

/// The storage order is (lane, validator, staker). Count one group at a time
/// without copying accounts, stake lots or withdrawal records. The operator
/// keeps one slot even when a slash has consumed its entire position.
fn check_rows<'a>(
    policy: &PublicLaneStakingPolicy,
    rows: impl Iterator<Item = (&'a PublicLaneStakeShareKey, &'a PublicLaneStakeShare)>,
) -> Result<(), PolicyCoherenceError> {
    let mut previous = None;
    let mut nominators = 0_u32;
    for ((lane, validator, staker), share) in rows {
        let group = (lane, validator);
        if previous != Some(group) {
            previous = Some(group);
            nominators = 0;
        }
        if staker != validator {
            nominators += 1;
            if nominators >= policy.max_stake_shares_per_validator.get() {
                return Err(PolicyCoherenceError::StakeShareCapacity);
            }
        }
        if share.pending_unbonds.len() > policy.max_pending_unbonds_per_share.get() as usize {
            return Err(PolicyCoherenceError::PendingUnbondCapacity);
        }
    }
    Ok(())
}

fn tightens(previous: Option<&PublicLaneStakingPolicy>, next: &PublicLaneStakingPolicy) -> bool {
    previous.is_none_or(|previous| {
        next.max_stake_shares_per_validator < previous.max_stake_shares_per_validator
            || next.max_pending_unbonds_per_share < previous.max_pending_unbonds_per_share
    })
}

/// Genesis and each positive-height restored cut must carry their own policy.
/// Even an empty stake index needs it to build the next penalty snapshot.
pub(super) fn validate_retained(world: &impl WorldReadOnly) -> Result<(), PolicyCoherenceError> {
    let parameters = world.parameters();
    // A node's configured policy cannot authenticate an absent signed parameter.
    if !parameters
        .custom()
        .contains_key(&PublicLaneStakingPolicy::parameter_id())
    {
        if cfg!(all(test, sumeragi_core_mutation = "HC863")) {
            return Ok(());
        }
        return Err(PolicyCoherenceError::MissingStakingPolicy);
    }
    let policy = parameters
        .staking_policy()
        .ok_or(PolicyCoherenceError::MissingStakingPolicy)?;
    check_rows(policy, world.public_lane_stake_shares().iter())
}

/// A new lower limit also constrains validators untouched by this update.
pub(super) fn validate_reduction(
    world: &impl WorldReadOnly,
    previous: Option<&PublicLaneStakingPolicy>,
) -> Result<(), PolicyCoherenceError> {
    if let Some(policy) = world.parameters().staking_policy()
        && tightens(previous, policy)
    {
        check_rows(policy, world.public_lane_stake_shares().iter())?;
    }
    Ok(())
}

/// Admission uses parent limits throughout the block. If an earlier sibling
/// reduced a limit, its unchanged groups were checked at that point. Check
/// only groups touched by this invocation against the final successor.
pub(super) fn validate_invocation(
    world: &WorldTransaction<'_, '_>,
) -> Result<(), PolicyCoherenceError> {
    let Some(policy) = world.parameters().staking_policy() else {
        return Ok(());
    };
    if tightens(
        world.parameters.get_before_transaction().staking_policy(),
        policy,
    ) {
        if cfg!(all(test, sumeragi_core_mutation = "HC864")) {
            return Ok(());
        }
        return check_rows(policy, world.public_lane_stake_shares().iter());
    }
    if cfg!(all(test, sumeragi_core_mutation = "HC865"))
        || !tightens(world.parameters.get_before_block().staking_policy(), policy)
    {
        return Ok(());
    }
    let mut previous = None;
    for entry in world.public_lane_stake_shares.touched_entries() {
        let (lane, validator, _) = entry.key;
        if entry.after.is_none() || previous == Some((lane, validator)) {
            continue;
        }
        previous = Some((lane, validator));
        let rows = world
            .public_lane_stake_shares()
            .range::<dyn AsStakePrefix>(StakeBounds::new(lane, validator));
        check_rows(policy, rows)?;
    }
    Ok(())
}
