//! Nomination admission, liability and owner-directed refunds.

use super::*;
use iroha_data_model::nexus::DelegationContract;

fn invalid(message: &'static str) -> Error {
    Error::InvariantViolation(message.into())
}

pub(super) fn ensure_accepts_bonds(validator: &PublicLaneValidatorRecord) -> Result<(), Error> {
    if matches!(
        validator.status,
        PublicLaneValidatorStatus::PendingActivation(_) | PublicLaneValidatorStatus::Active
    ) {
        Ok(())
    } else {
        Err(invalid("validator status does not accept new stake"))
    }
}

/// Only new positions consume a slot. Even after a complete self loss, the
/// operator can earn commission and must have room to restore its self bond.
pub(super) fn check_new_share_capacity(
    world: &impl WorldReadOnly,
    key: &PublicLaneStakeShareKey,
    policy: &PublicLaneStakingPolicy,
    occupied: usize,
) -> Result<(), Error> {
    let limit = usize::try_from(policy.max_stake_shares_per_validator.get())
        .expect("u32 stake-share cap fits usize on supported targets")
        .min(iroha_data_model::validation_fee_rewards::MAX_REWARD_RECIPIENTS);
    let (lane, validator, staker) = key;
    let reserve_operator = staker != validator
        && world
            .public_lane_stake_shares()
            .get(&stake_key(*lane, validator, validator))
            .is_none();
    if occupied >= limit.saturating_sub(usize::from(reserve_operator)) {
        return Err(invalid("validator reached maximum stake-share capacity"));
    }
    Ok(())
}

pub(super) fn registered_terms(
    validator: &PublicLaneValidatorRecord,
) -> Result<DelegationContract, Error> {
    DelegationContract::read(&validator.metadata)
        .map_err(invalid)?
        .ok_or_else(|| invalid("validator has not opted into delegation"))
}

/// Execution requires the nominator's own signature over the registered terms.
pub(super) fn admit(
    world: &impl WorldReadOnly,
    validator: &PublicLaneValidatorRecord,
    amount: &Quantity,
    consent: &Metadata,
) -> Result<(), Attempt<Error>> {
    let terms = registered_terms(validator)?;
    if DelegationContract::read(consent).map_err(invalid)? != Some(terms) {
        return Err(invalid("nomination must sign the validator's exact delegation terms").into());
    }
    check_capacity(world, validator, amount, terms)
}

/// Pending nominations consume capacity until the funds leave custody.
pub(super) fn check_capacity(
    world: &impl WorldReadOnly,
    validator: &PublicLaneValidatorRecord,
    amount: &Quantity,
    terms: DelegationContract,
) -> Result<(), Attempt<Error>> {
    // The retained contract, not the current registration policy, determines
    // whether a top-up needs the validator's custody and pending self stake.
    if terms.limit_xor_minor.is_none() {
        return Ok(());
    }
    let key = (validator.lane_id, validator.validator.clone());
    let (_, custody) = world
        .public_lane_stake_custody()
        .get(&key)
        .ok_or_else(|| invalid("delegation requires retained validator custody"))?;
    let mut delegated = custody
        .checked_sub(&validator.self_stake)
        .map_err(|_| invalid("self bond exceeds validator custody"))?;
    if let Some(own) = world.public_lane_stake_shares().get(&stake_key(
        validator.lane_id,
        &validator.validator,
        &validator.validator,
    )) {
        for pending in own.pending_unbonds.values() {
            delegated = delegated
                .checked_sub(&pending.amount)
                .map_err(|_| invalid("pending self stake exceeds validator custody"))?;
        }
    }
    let after = delegated
        .checked_add(amount)
        .map_err(|_| invalid("nomination overflow"))?;
    if !terms.covers(&after) {
        return Err(invalid("delegation exceeds validator's signed capacity").into());
    }
    Ok(())
}

/// Read admission floors from the parent cut. A sibling parameter change
/// takes effect next block. Genesis has only its authenticated initial state.
pub(super) fn admission_policy(
    state: &mut StateTransaction<'_, '_>,
) -> Result<iroha_data_model::parameter::system::SumeragiNposParameters, Error> {
    let result = if state._curr_block.is_genesis() && state.block_hashes.is_empty() {
        state.world.sumeragi_npos_parameters()
    } else {
        crate::state::sumeragi_npos_parameters_from_parameters(
            state.world.parameters.get_before_block(),
        )
    };
    result
        .map_err(|error| {
            retain_staking_attempt(
                state,
                error.map_rejection(|message| Error::InvariantViolation(message.into())),
            )
        })?
        .ok_or_else(|| invalid("staking admission requires committed NPoS parameters"))
}

pub(super) fn check_floor(
    state: &mut StateTransaction<'_, '_>,
    bonded: &Quantity,
) -> Result<(), Error> {
    if bonded.is_zero() {
        return Ok(());
    }
    check_minimum(bonded, &admission_policy(state)?.min_nomination_bond)
}

pub(super) fn check_minimum(bonded: &Quantity, minimum: &Quantity) -> Result<(), Error> {
    if bonded < minimum {
        return Err(invalid(
            "remaining delegation is below the minimum nomination bond",
        ));
    }
    Ok(())
}

/// Only an exited operator may close another account's abandoned position. Payment
/// is always made to the stake owner and every maturity and evidence check still applies.
pub(in crate::smartcontracts::isi) fn operator_refund(
    state: &StateTransaction<'_, '_>,
    lane: LaneId,
    validator: &AccountId,
    staker: &AccountId,
    authority: &AccountId,
) -> bool {
    validator == authority
        && validator != staker
        && state
            .world
            .public_lane_validators()
            .get(&(lane, validator.clone()))
            .is_some_and(|record| {
                matches!(
                    record.status,
                    PublicLaneValidatorStatus::Exited | PublicLaneValidatorStatus::Slashed(_)
                ) && record
                    .deactivation_height
                    .is_some_and(|end| end <= state.block_height())
            })
}

/// Preserve exact admission heights until native, lane and external obligations
/// can no longer distinguish old starts. Never evict an outstanding liability.
pub(super) fn deposit(
    state: &mut StateTransaction<'_, '_>,
    validator: &PublicLaneValidatorRecord,
    share: &mut PublicLaneStakeShare,
    amount: &Quantity,
) -> Result<(), Error> {
    let height = state.block_height();
    let first = if state._curr_block.is_genesis() && state.block_hashes.is_empty() {
        height
    } else {
        height
            .checked_add(1)
            .ok_or_else(|| invalid("stake liability start overflow"))?
    }
    .max(validator.activation_height);
    if share.lots.len() >= PublicLaneStakeShare::MAX_LOTS && !share.lots.contains_key(&first) {
        let policy = admission_policy(state)?;
        let through = height
            .saturating_sub(policy.evidence_horizon_blocks())
            .saturating_sub(policy.slashing_delay_blocks())
            .saturating_sub(1);
        compact_mature_lots(state, validator, share, through, &policy)?;
    }
    share.add_bonded_lot(first, amount).map_err(invalid)
}

/// A cut in `[a, b)` separates adjacent mature starts a and b. Merge the
/// newest run of two or more starts with no such separation. This preserves
/// the principal at every outstanding cut, even if the newest start is pinned.
fn compact_mature_lots(
    state: &mut StateTransaction<'_, '_>,
    validator: &PublicLaneValidatorRecord,
    share: &mut PublicLaneStakeShare,
    through: u64,
    parameters: &iroha_data_model::parameter::system::SumeragiNposParameters,
) -> Result<(), Error> {
    use crate::smartcontracts::isi::sccp::{eligibility::TransactionParent, liability};

    let mut starts = [0_u64; PublicLaneStakeShare::MAX_LOTS];
    let mut count = 0;
    for (&start, _) in share.lots.range(..=through) {
        *starts
            .get_mut(count)
            .ok_or_else(|| invalid("stake exceeds maximum historical lot capacity"))? = start;
        count += 1;
    }
    let starts = &starts[..count];
    let &[oldest, .., newest] = starts else {
        return Ok(());
    };
    // Each assignment protects the gap immediately before the first later
    // start. Several assignments may protect the same gap in either order.
    let mut protected = [false; PublicLaneStakeShare::MAX_LOTS];
    let mut available = count - 1;
    let mut protect = |cut| {
        let right = starts.partition_point(|&start| start <= cut);
        if !protected[right] {
            protected[right] = true;
            available -= 1;
        }
        available == 0
    };
    if crate::sumeragi::lanes::custody::retained_stake_cuts(
        &state.world,
        validator,
        state.block_height(),
        parameters,
        oldest..newest,
    )
    .any(&mut protect)
    {
        return Ok(());
    }
    let scan = liability::scan_stake_cuts(
        TransactionParent(&state.world),
        &*state.world,
        validator,
        oldest..=newest - 1,
        state.world.sccp_forgery_offences.allocation_budget(),
        protect,
    );
    if matches!(scan, Ok(Some(_))) {
        return Ok(());
    }
    retain_sccp_release_result(state, scan)?;
    let Some(last) = (1..count).rfind(|&i| !protected[i]) else {
        return Ok(());
    };
    let first = (1..last).rfind(|&i| protected[i]).unwrap_or(0);
    share
        .coalesce_bonded_lots(starts[first]..=starts[last])
        .map_err(invalid)
}
