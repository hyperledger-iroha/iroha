//! Read-only exact staking plan construction from one coherent committed view.

use super::*;
use crate::state::StateReadOnly;
use iroha_data_model::nexus::{
    PublicLaneMonetaryBondV1, PublicLaneMonetaryRegistrationV1, PublicLaneMonetaryScopeV1,
    PublicLaneMonetaryUnbondV1, PublicLanePreparationBalanceV1, PublicLanePreparationOperationV1,
    PublicLanePreparationRequestV1, PublicLanePreparationV1, PublicLanePreparedPlanV1,
    PublicLaneRewardClaimPlanV1,
};
use std::collections::BTreeSet;

fn invalid(message: &str) -> Error {
    Error::InvariantViolation(message.to_owned().into())
}

fn balance(world: &impl WorldReadOnly, asset: &AssetId) -> Quantity {
    world
        .assets()
        .get(asset)
        .map_or_else(Quantity::zero, |value| value.as_ref().clone())
}

fn validator_record<'a>(
    world: &'a impl WorldReadOnly,
    lane: LaneId,
    validator: &AccountId,
) -> Result<&'a PublicLaneValidatorRecord, Error> {
    let key = validator_storage_key(lane, validator);
    let record = world
        .public_lane_validators()
        .get(&key)
        .ok_or_else(|| invalid("validator not registered"))?;
    ensure_public_lane_validator_record_matches_key(&key, record)?;
    Ok(record)
}

/// Only new deposits require the current staking owner. Pending withdrawals
/// and earned rewards remain bound to their original custody.
fn check_deposit_lane(
    state: &impl StateReadOnly,
    lane: LaneId,
    execution_height: u64,
) -> Result<(), Error> {
    let nexus = state.nexus();
    // The visibility lookup defaults unknown lanes to public. Match execution's
    // activity check first so a missing lane cannot inherit a policy diagnosis.
    if crate::state::consensus_lane_dataspace_at_height(lane, nexus, execution_height).is_none() {
        return Err(invalid(&format!(
            "lane {lane} is not active at block height {execution_height}"
        )));
    }
    if !matches!(
        nexus.staking.validator_mode(lane, &nexus.lane_catalog),
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected
    ) {
        return Err(invalid(
            "staking deposits are unavailable on an admin-managed lane",
        ));
    }
    match crate::state::nexus_staking_authority_lane_at_height(lane, nexus, execution_height) {
        Some(owner) if owner == lane => Ok(()),
        Some(owner) => Err(invalid(&format!(
            "staking deposits for lane {lane} must use staking owner lane {owner}"
        ))),
        None => Err(invalid(&format!(
            "lane {lane} has no active staking owner at block height {execution_height}"
        ))),
    }
}

/// Refuse a registration that the validator tenures of this lane already exclude.
///
/// Execution first retires released exits and settled custody. Records that this can free
/// do not count here, so execution can still refuse what this check admits.
fn check_registration_slot(
    state: &impl StateReadOnly,
    lane: LaneId,
    validator: &AccountId,
    peer_id: &PeerId,
) -> Result<(), Error> {
    let mut occupied = 0_u32;
    for (key, record) in state.world().public_lane_validators().iter() {
        if key.0 != lane
            || !public_lane_validator_record_matches_key(key, record)
            || !matches!(
                record.status,
                PublicLaneValidatorStatus::PendingActivation(_)
                    | PublicLaneValidatorStatus::Active
                    | PublicLaneValidatorStatus::AwaitingReadiness(_)
            )
        {
            continue;
        }
        if key.1 == *validator {
            return Err(invalid("validator already registered for lane"));
        }
        if record.peer_id == *peer_id {
            return Err(invalid("validator peer is already retained for lane"));
        }
        occupied = occupied.saturating_add(1);
    }
    if occupied >= state.nexus().staking.max_validators.get() {
        return Err(invalid("lane reached maximum validator capacity"));
    }
    Ok(())
}

fn check_deposit(
    world: &impl WorldReadOnly,
    lane: LaneId,
    validator: &AccountId,
    context: &StakeEscrowContext,
    amount: &Quantity,
) -> Result<(), Attempt<Error>> {
    ensure_positive_amount(amount, "stake amount")?;
    if amount.scale() > iroha_primitives::numeric::XOR_QUANTITY_SCALE {
        return Err(invalid("stake amount exceeds XOR precision").into());
    }
    let source_balance = balance(world, &context.staker_asset);
    let destination_after = if context.staker_asset == context.escrow_asset {
        source_balance
    } else {
        let remaining = quantity_sub(&(source_balance), &(amount.clone()))?;
        ensure_public_lane_reserves_after_debit(world, &context.staker_asset, &remaining)?;
        quantity_add(&(balance(world, &context.escrow_asset)), &(amount.clone()))?
    };
    prepare_stake_custody_credit(
        world,
        lane,
        validator,
        &context.escrow_asset,
        amount,
        &destination_after,
    )?;
    Ok(())
}

/// Prepare exact monetary signing input without mutating state or authorizing execution.
///
/// The observed block identity is an observation, not a state proof. Election
/// calculations assume inclusion in the next block. Execution independently
/// checks scope, expiry, exact monetary legs, permissions, maturity and lifecycle.
///
/// # Errors
/// Defers when the original local read cannot complete. Rejects absent committed
/// state, malformed bounds, deposits outside the active staking owner lane,
/// noncanonical custody, unavailable records, insufficient unreserved deposit
/// funds, a registered validator or bound peer, a full lane, closed or
/// over-capacity nominations and stale inputs.
pub fn prepare_public_lane_plan(
    state: &impl StateReadOnly,
    request: PublicLanePreparationRequestV1,
) -> Result<PublicLanePreparationV1, Attempt<Error>> {
    let world = state.world();
    let parameters = world
        .sumeragi_npos_parameters()
        .map_err(|error| error.map_rejection(|message| invalid(&message)))?
        .ok_or_else(|| invalid("staking preparation requires committed NPoS parameters"))?;
    parameters
        .validate()
        .map_err(|_| invalid("invalid committed NPoS parameters"))?;
    let epoch_length = parameters.epoch_length_blocks.get();
    if request.valid_for_blocks == 0 || request.valid_for_blocks > epoch_length {
        return Err(invalid(
            "staking preparation validity must be one through one committed epoch of blocks",
        )
        .into());
    }
    let observed_height = u64::try_from(state.height())
        .map_err(|_| invalid("staking observation height overflow"))?;
    let observed_block_hash = state
        .latest_block_hash()
        .ok_or_else(|| invalid("staking preparation requires a committed block"))?
        .into();
    let observed_ledger_time_ms = state
        .authenticated_query_ledger_time_ms()
        .ok_or_else(|| invalid("staking preparation requires authenticated ledger time"))?;
    let assumed_execution_height = observed_height
        .checked_add(1)
        .ok_or_else(|| invalid("staking preparation height overflow"))?;
    let expiry = observed_height
        .checked_add(request.valid_for_blocks)
        .ok_or_else(|| invalid("staking preparation expiry overflow"))?;
    let scope = PublicLaneMonetaryScopeV1::Network(*state.network_id());
    let lane = request.lane_id;
    let monetary = |source_asset, destination_asset, amount, precondition| {
        PublicLanePreparedPlanV1::Monetary(PublicLaneMonetaryPlanV1 {
            network_scope: scope,
            valid_until_height: expiry,
            source_asset,
            destination_asset,
            amount,
            precondition,
        })
    };
    let plan = match &request.operation {
        PublicLanePreparationOperationV1::Registration(intent) => {
            check_deposit_lane(state, lane, assumed_execution_height)?;
            let policy = world
                .parameters()
                .require_staking_policy()
                .map_err(|error| invalid(&error.to_string()))?;
            ensure_registration_minimum(
                &intent.amount,
                &policy.min_validator_stake,
                (lane == LaneId::SINGLE).then_some(&parameters.min_self_bond),
            )?;
            check_registration_slot(state, lane, &intent.validator, &intent.peer_id)?;
            let context = stake_context(world, policy, &intent.validator)?;
            check_deposit(world, lane, &intent.validator, &context, &intent.amount)?;
            let lead =
                if intent.candidate && !world.peers().iter().any(|peer| peer == &intent.peer_id) {
                    world.parameters().sumeragi.key_activation_lead_blocks
                } else {
                    0
                };
            let activation_height = validator_eligibility_height(
                state,
                lane,
                assumed_execution_height,
                assumed_execution_height
                    .checked_add(lead)
                    .ok_or_else(|| invalid("candidate key activation overflow"))?,
                Some(&intent.peer_id),
            )?;
            monetary(
                context.staker_asset,
                context.escrow_asset,
                intent.amount.clone(),
                PublicLaneMonetaryPreconditionV1::Registration(PublicLaneMonetaryRegistrationV1 {
                    activation_height,
                }),
            )
        }
        PublicLanePreparationOperationV1::Bond(intent) => {
            check_deposit_lane(state, lane, assumed_execution_height)?;
            let record = validator_record(world, lane, &intent.validator)?;
            delegation::ensure_accepts_bonds(record)?;
            let policy = world
                .parameters()
                .require_staking_policy()
                .map_err(|error| invalid(&error.to_string()))?;
            let context = stake_context(world, policy, &intent.staker)?;
            check_deposit(world, lane, &intent.validator, &context, &intent.amount)?;
            let key = stake_key(lane, &intent.validator, &intent.staker);
            let shares = world.public_lane_stake_shares();
            let existing = shares.get(&key);
            if let Some(share) = existing {
                ensure_public_lane_stake_share_matches_key(&key, share)?;
            } else {
                use crate::validation_fee_rewards::{AsStakePrefix, StakeBounds};
                use iroha_data_model::validation_fee_rewards::MAX_REWARD_RECIPIENTS;

                // Restored and committed shares have canonical keys. Bound this
                // public read to one validator, including pending-only positions.
                let occupied = shares
                    .range::<dyn AsStakePrefix>(StakeBounds::new(&lane, &intent.validator))
                    .take(MAX_REWARD_RECIPIENTS)
                    .count();
                delegation::check_new_share_capacity(world, &key, policy, occupied)?;
            }
            if intent.staker != intent.validator {
                // The floor applies to the resulting active position. Pending
                // unbonds count against the cap, but cannot meet the floor.
                let bonded = match existing {
                    Some(share) => quantity_add(&share.bonded, &intent.amount)?,
                    None => intent.amount.clone(),
                };
                delegation::check_minimum(&bonded, &parameters.min_nomination_bond)?;
                let terms = delegation::registered_terms(record)?;
                delegation::check_capacity(world, record, &intent.amount, terms)?;
            }
            monetary(
                context.staker_asset,
                context.escrow_asset,
                intent.amount.clone(),
                PublicLaneMonetaryPreconditionV1::Bond(PublicLaneMonetaryBondV1 {
                    activation_height: record.activation_height,
                    peer_id: record.peer_id.clone(),
                }),
            )
        }
        PublicLanePreparationOperationV1::FinalizeUnbond(intent) => {
            let record = validator_record(world, lane, &intent.validator)?;
            let key = stake_key(lane, &intent.validator, &intent.staker);
            let share = world
                .public_lane_stake_shares()
                .get(&key)
                .ok_or_else(|| invalid("stake position not found"))?;
            ensure_public_lane_stake_share_matches_key(&key, share)?;
            let pending = share
                .pending_unbonds
                .get(&intent.request_id)
                .ok_or_else(|| invalid("unbond request not found"))?;
            ensure_canonical_pending_unbond(&intent.request_id, pending)?;
            let context = retained_stake_context(world, lane, &intent.validator, &intent.staker)?;
            let request_hash = public_lane_unbonding_commitment(pending).map_err(|error| {
                Error::InvariantViolation(format!("unbond commitment failed: {error}").into())
            })?;
            monetary(
                context.escrow_asset,
                context.staker_asset,
                pending.amount.clone(),
                PublicLaneMonetaryPreconditionV1::Unbond(PublicLaneMonetaryUnbondV1 {
                    activation_height: record.activation_height,
                    request_hash,
                }),
            )
        }
        PublicLanePreparationOperationV1::ClaimRewards(intent) => {
            let fee_claim = crate::validation_fee_rewards::fee_reward_claim_plan(
                world,
                assumed_execution_height,
                &intent.recipient,
                lane,
            )?
            .ok_or_else(|| invalid("no funded reward entitlement is available to claim"))?;
            let plan = PublicLaneRewardClaimPlanV1 {
                network_scope: scope,
                valid_until_height: expiry,
                fee_claim,
            };
            PublicLanePreparedPlanV1::Claim(plan)
        }
    };
    let mut assets = BTreeSet::new();
    match &plan {
        PublicLanePreparedPlanV1::Monetary(plan) => {
            if !plan.has_canonical_shape() {
                return Err(
                    invalid("staking preparation produced a non-canonical monetary plan").into(),
                );
            }
            assets.insert(plan.source_asset.clone());
            assets.insert(plan.destination_asset.clone());
        }
        PublicLanePreparedPlanV1::Claim(plan) => {
            assets.insert(plan.fee_claim.source_asset.clone());
            assets.insert(plan.fee_claim.destination_asset.clone());
        }
    }
    for asset in &assets {
        ensure_committed_xor_asset(world, asset.definition())?;
        crate::state::validate_xor_custody_shape(world, asset)?;
    }
    let balances = assets
        .into_iter()
        .map(|asset| -> Result<_, Attempt<Error>> {
            Ok(PublicLanePreparationBalanceV1 {
                balance: balance(world, &asset),
                stake_reserved: world
                    .public_lane_stake_reserves()
                    .get(&asset)
                    .cloned()
                    .unwrap_or_else(Quantity::zero),
                rewards_reserved: crate::validation_fee_rewards::reserved_fee_custody(
                    world, &asset,
                )?,
                asset,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PublicLanePreparationV1 {
        request,
        network_id: *state.network_id(),
        observed_height,
        observed_block_hash,
        observed_ledger_time_ms,
        assumed_execution_height,
        xor_asset_definition_id: parameters.xor_asset_definition_id.clone(),
        plan,
        balances,
    })
}
