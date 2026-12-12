//! Nomination admission, liability and owner-directed refunds.

use super::*;
use iroha_data_model::nexus::DelegationTerms;

fn invalid(message: &'static str) -> Error {
    Error::InvariantViolation(message.into())
}

/// Capture the validator's signed capacity, including any principal still at risk.
pub(super) fn admit(
    world: &impl WorldReadOnly,
    validator: &PublicLaneValidatorRecord,
    amount: &Quantity,
    consent: &Metadata,
) -> Result<(), Attempt<Error>> {
    let terms = DelegationTerms::read(&validator.metadata)
        .map_err(invalid)?
        .ok_or_else(|| invalid("validator has not opted into delegation"))?;
    if DelegationTerms::read(consent).map_err(invalid)? != Some(terms) {
        return Err(invalid("nomination must sign the validator's exact delegation terms").into());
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
    if !bonded.is_zero() {
        let policy = admission_policy(state)?;
        if bonded < &policy.min_nomination_bond {
            return Err(invalid(
                "remaining delegation is below the minimum nomination bond",
            ));
        }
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

/// Only an assignment in `[oldest, newest)` can distinguish the mature lots.
/// Leave every such assignment's eligible prefix untouched and merge only
/// the suffix above the final cut. Never merge a still-native-liable deposit.
fn compact_mature_lots(
    state: &mut StateTransaction<'_, '_>,
    validator: &PublicLaneValidatorRecord,
    share: &mut PublicLaneStakeShare,
    through: u64,
    parameters: &iroha_data_model::parameter::system::SumeragiNposParameters,
) -> Result<(), Error> {
    use crate::smartcontracts::isi::sccp::{eligibility::TransactionParent, liability};

    let mut mature = share.lots.range(..=through).rev();
    let (Some((&newest, _)), Some((&penultimate, _))) = (mature.next(), mature.next()) else {
        return Ok(());
    };
    let (&oldest, _) = share
        .lots
        .first_key_value()
        .ok_or_else(|| invalid("missing stake lots"))?;
    let mut first = crate::sumeragi::lanes::custody::last_retained_stake_cut(
        &state.world,
        validator,
        state.block_height(),
        parameters,
        oldest..newest,
    )
    .map_or(oldest, |cut| cut + 1);
    if first > penultimate {
        return Ok(());
    }
    // All cuts are strictly below newest, so advancing one height is exact.
    let scan = liability::scan_stake_cuts(
        TransactionParent(&state.world),
        &*state.world,
        validator,
        first..=newest - 1,
        state.world.sccp_forgery_offences.allocation_budget(),
        |cut| {
            first = first.max(cut + 1);
            first > penultimate
        },
    );
    if matches!(scan, Ok(Some(_))) {
        return Ok(());
    }
    retain_sccp_release_result(state, scan)?;
    share.coalesce_bonded_lots(first..=newest).map_err(invalid)
}
