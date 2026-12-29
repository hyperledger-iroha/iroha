//! Public lane staking instruction handlers (NX-9).

use std::{collections::BTreeMap, time::Duration};

use iroha_data_model::{
    asset::{Asset, AssetDefinitionId, AssetId},
    isi::{
        error::{InstructionExecutionError as Error, InvalidParameterError, MathError},
        staking::{
            BondPublicLaneStake, CancelConsensusEvidencePenalty, ClaimPublicLaneRewards,
            FinalizePublicLaneUnbond, RebindPublicLaneValidatorPeer, RecordPublicLaneRewards,
            RegisterPublicLaneValidator, SchedulePublicLaneUnbond, SlashPublicLaneValidator,
        },
    },
    metadata::Metadata,
    nexus::{
        LaneId, PublicLaneRewardRecord, PublicLaneRewardRole, PublicLaneRewardShare,
        PublicLaneStakeShare, PublicLaneUnbonding, PublicLaneValidatorRecord,
        PublicLaneValidatorStatus,
    },
    peer::PeerId,
    prelude::AccountId,
};
use iroha_primitives::numeric::{Numeric, Quantity, RoundingMode};

use super::prelude::*;
use crate::{
    smartcontracts::isi::asset::isi::assert_numeric_spec_with,
    state::{
        ConsensusKeyGate, WorldReadOnly, WorldTransaction, peer_consensus_key_gate,
        public_lane_reward_record_matches_key, public_lane_stake_share_matches_key,
        public_lane_validator_record_matches_key,
    },
    sumeragi::status as sumeragi_status,
    telemetry::StateTelemetry,
};

use crate::sumeragi::evidence::evidence_key;

fn current_epoch(block_height: u64, epoch_length_blocks: u64) -> Result<u64, Error> {
    if epoch_length_blocks == 0 {
        return Err(Error::InvariantViolation(
            "epoch_length_blocks must be greater than zero".into(),
        ));
    }
    Ok(block_height.saturating_sub(1) / epoch_length_blocks)
}

fn ensure_lane_allows_staking(
    state_transaction: &StateTransaction<'_, '_>,
    lane_id: LaneId,
    context: &str,
) -> Result<(), Error> {
    if !state_transaction.is_lane_active_for_authority(lane_id) {
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_reject("lane_inactive");
        return Err(Error::InvalidParameter(
            InvalidParameterError::SmartContract(format!(
                "{context} rejected: lane {lane_id} is not active at block height {}",
                state_transaction.block_height()
            )),
        ));
    }

    if !matches!(
        state_transaction.lane_validator_mode(lane_id),
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected
    ) {
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_reject("lane_mode_admin");
        return Err(Error::InvalidParameter(
            InvalidParameterError::SmartContract(format!(
                "{context} rejected: lane {lane_id} is admin-managed (validator_mode={})",
                state_transaction.lane_validator_mode(lane_id).as_str()
            )),
        ));
    }

    Ok(())
}

fn ensure_validator_authority(
    authority: &AccountId,
    validator: &AccountId,
    context: &str,
) -> Result<(), Error> {
    if authority != validator {
        return Err(Error::InvariantViolation(
            format!("{context} rejected: authority must match validator account").into(),
        ));
    }
    Ok(())
}

fn ensure_staker_authority(
    authority: &AccountId,
    staker: &AccountId,
    context: &str,
) -> Result<(), Error> {
    if authority != staker {
        return Err(Error::InvariantViolation(
            format!("{context} rejected: authority must match staker account").into(),
        ));
    }
    Ok(())
}

fn ensure_registration_uses_validator_stake(
    validator: &AccountId,
    stake_account: &AccountId,
    context: &str,
) -> Result<(), Error> {
    if validator != stake_account {
        return Err(Error::InvariantViolation(
            format!("{context} rejected: stake account must match validator account").into(),
        ));
    }
    Ok(())
}

fn ensure_public_lane_validator_record_matches_key(
    key: &(LaneId, AccountId),
    record: &PublicLaneValidatorRecord,
) -> Result<(), Error> {
    if public_lane_validator_record_matches_key(key, record) {
        Ok(())
    } else {
        Err(Error::InvariantViolation(
            "public-lane validator record does not match its storage key".into(),
        ))
    }
}

impl Execute for RegisterPublicLaneValidator {
    #[iroha_logger::log(
        name = "register_public_lane_validator",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator)
    )]
    #[allow(clippy::too_many_lines)]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "register_public_lane_validator",
        )?;
        let is_genesis_bootstrap =
            state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty();
        if !is_genesis_bootstrap {
            ensure_validator_authority(
                authority,
                &self.validator,
                "register_public_lane_validator",
            )?;
        }
        ensure_registration_uses_validator_stake(
            &self.validator,
            &self.stake_account,
            "register_public_lane_validator",
        )?;
        finalize_validator_lifecycle(state_transaction)?;
        ensure_validator_peer_registered(
            state_transaction,
            self.lane_id,
            &self.validator,
            &self.peer_id,
        )?;

        ensure_positive_amount(&self.initial_stake, "initial stake")?;
        let meets_min = meets_min_stake(
            &self.initial_stake,
            &state_transaction.nexus.staking.min_validator_stake,
        )?;
        if !meets_min {
            return Err(Error::InvariantViolation(
                "initial stake below minimum configured amount".into(),
            ));
        }
        let stake_ctx = stake_context(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.nexus.staking,
            &self.stake_account,
            None,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        assert_stake_amount_matches_spec(
            state_transaction,
            &stake_ctx.asset_definition,
            &self.initial_stake,
        )?;
        let existing = state_transaction
            .world
            .public_lane_validators
            .iter()
            .filter(|(key, record)| {
                public_lane_validator_record_matches_key(key, record)
                    && key.0 == self.lane_id
                    && !matches!(record.status, PublicLaneValidatorStatus::Exited)
            })
            .count();
        let max_validators = usize::try_from(state_transaction.nexus.staking.max_validators.get())
            .unwrap_or(usize::MAX);
        if existing >= max_validators {
            return Err(Error::InvariantViolation(
                "lane reached maximum validator capacity".into(),
            ));
        }

        if state_transaction
            .world
            .public_lane_validators
            .iter()
            .any(|(key, record)| {
                public_lane_validator_record_matches_key(key, record)
                    && key.0 == self.lane_id
                    && key.1 != self.validator
                    && record.peer_id == self.peer_id
                    && !matches!(record.status, PublicLaneValidatorStatus::Exited)
            })
        {
            return Err(Error::InvariantViolation(
                "validator peer is already registered for lane".into(),
            ));
        }

        let validator_key = validator_storage_key(self.lane_id, &self.validator);
        if let Some(existing) = state_transaction
            .world
            .public_lane_validators
            .get(&validator_key)
        {
            if !matches!(existing.status, PublicLaneValidatorStatus::Exited) {
                return Err(Error::InvariantViolation(
                    "validator already registered for lane".into(),
                ));
            }
            remove_all_shares_for_validator(state_transaction, self.lane_id, &self.validator);
            let removal_key = validator_key.clone();
            state_transaction
                .world
                .public_lane_validators
                .remove(removal_key);
        }

        let initial_stake = self.initial_stake.clone();
        state_transaction
            .world
            .withdraw_numeric_asset(&stake_ctx.staker_asset, &initial_stake)?;
        state_transaction
            .world
            .deposit_numeric_asset(&stake_ctx.escrow_asset, &initial_stake)?;

        let block_height = state_transaction.block_height();
        let epoch_length = state_transaction
            .world
            .sumeragi_npos_parameters()
            .map_or(
                iroha_config::parameters::defaults::sumeragi::npos::EPOCH_LENGTH_BLOCKS,
                |params| params.epoch_length_blocks.get(),
            )
            .max(1);
        let current_epoch = current_epoch(block_height, epoch_length)?;
        // Genesis must allow immediate activation so bootstrap validators can produce block 1.
        let pending_activation_epoch = if state_transaction._curr_block.is_genesis() {
            current_epoch
        } else {
            current_epoch.saturating_add(1)
        };
        let pending_status = PublicLaneValidatorStatus::PendingActivation(pending_activation_epoch);
        let record = PublicLaneValidatorRecord {
            lane_id: self.lane_id,
            validator: self.validator.clone(),
            peer_id: self.peer_id.clone(),
            stake_account: self.stake_account.clone(),
            total_stake: initial_stake.clone(),
            self_stake: initial_stake.clone(),
            metadata: self.metadata.clone(),
            status: pending_status.clone(),
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        };
        state_transaction
            .world
            .public_lane_validators
            .insert(validator_key, record);

        let share = PublicLaneStakeShare {
            lane_id: self.lane_id,
            validator: self.validator.clone(),
            staker: self.stake_account.clone(),
            bonded: initial_stake.clone(),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        };
        state_transaction.world.public_lane_stake_shares.insert(
            stake_key(self.lane_id, &self.validator, &self.stake_account),
            share,
        );

        sumeragi_status::record_public_lane_bonded_delta(self.lane_id, &initial_stake, true);

        #[cfg(feature = "telemetry")]
        {
            state_transaction
                .telemetry
                .record_public_lane_validator_status(self.lane_id, None, &pending_status);
            state_transaction
                .telemetry
                .increase_public_lane_bonded(self.lane_id, &initial_stake);
        }

        Ok(())
    }
}

impl Execute for ActivatePublicLaneValidator {
    #[iroha_logger::log(
        name = "activate_public_lane_validator",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator)
    )]
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "activate_public_lane_validator",
        )?;
        finalize_validator_lifecycle(state_transaction)?;
        let validator_key = validator_storage_key(self.lane_id, &self.validator);
        let validator_record = state_transaction
            .world
            .public_lane_validators
            .get(&validator_key)
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        ensure_public_lane_validator_record_matches_key(&validator_key, validator_record)?;
        let validator_peer = validator_record.peer_id.clone();
        ensure_validator_peer_registered(
            state_transaction,
            self.lane_id,
            &self.validator,
            &validator_peer,
        )?;
        let block_height = state_transaction.block_height();
        let epoch_length = state_transaction
            .world
            .sumeragi_npos_parameters()
            .map_or(
                iroha_config::parameters::defaults::sumeragi::npos::EPOCH_LENGTH_BLOCKS,
                |params| params.epoch_length_blocks.get(),
            )
            .max(1);
        let current_epoch = current_epoch(block_height, epoch_length)?;
        let validator = state_transaction
            .world
            .public_lane_validators
            .get_mut(&validator_key)
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        let previous_status = validator.status.clone();
        match previous_status {
            PublicLaneValidatorStatus::PendingActivation(pending_epoch) => {
                if current_epoch < pending_epoch {
                    return Err(Error::InvariantViolation(
                        "validator activation epoch not reached".into(),
                    ));
                }
                if let Some(prev_epoch) = validator.activation_epoch {
                    if current_epoch < prev_epoch {
                        return Err(Error::InvariantViolation(
                            "activation epoch would regress".into(),
                        ));
                    }
                }
                let activation_epoch = current_epoch.max(pending_epoch);
                validator.status = PublicLaneValidatorStatus::Active;
                validator.activation_epoch = Some(activation_epoch);
                validator.activation_height = Some(block_height);
            }
            PublicLaneValidatorStatus::Active => return Ok(()),
            _ => {
                return Err(Error::InvariantViolation(
                    "validator not pending activation".into(),
                ));
            }
        }

        #[cfg(feature = "telemetry")]
        {
            state_transaction
                .telemetry
                .record_public_lane_validator_status(
                    self.lane_id,
                    Some(&previous_status),
                    &validator.status,
                );
            state_transaction
                .telemetry
                .record_public_lane_validator_activation(self.lane_id, current_epoch);
        }

        Ok(())
    }
}

impl Execute for RebindPublicLaneValidatorPeer {
    #[iroha_logger::log(
        name = "rebind_public_lane_validator_peer",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator, peer_id = %self.peer_id)
    )]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "rebind_public_lane_validator_peer",
        )?;
        ensure_validator_authority(
            authority,
            &self.validator,
            "rebind_public_lane_validator_peer",
        )?;
        finalize_validator_lifecycle(state_transaction)?;

        let validator_key = validator_storage_key(self.lane_id, &self.validator);
        let record = state_transaction
            .world
            .public_lane_validators
            .get(&validator_key)
            .cloned()
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        ensure_public_lane_validator_record_matches_key(&validator_key, &record)?;
        if record.peer_id == self.peer_id {
            return Ok(());
        }

        match record.status {
            PublicLaneValidatorStatus::PendingActivation(_)
            | PublicLaneValidatorStatus::Active
            | PublicLaneValidatorStatus::Jailed(_) => {}
            PublicLaneValidatorStatus::Exiting(_)
            | PublicLaneValidatorStatus::Exited
            | PublicLaneValidatorStatus::Slashed(_) => {
                return Err(Error::InvariantViolation(
                    "validator status does not allow peer rebinding".into(),
                ));
            }
        }

        ensure_validator_peer_registered(
            state_transaction,
            self.lane_id,
            &self.validator,
            &self.peer_id,
        )?;

        if state_transaction
            .world
            .public_lane_validators
            .iter()
            .any(|(key, record)| {
                public_lane_validator_record_matches_key(key, record)
                    && key.0 == self.lane_id
                    && key.1 != self.validator
                    && record.peer_id == self.peer_id
                    && !matches!(
                        record.status,
                        PublicLaneValidatorStatus::Exited | PublicLaneValidatorStatus::Slashed(_)
                    )
            })
        {
            return Err(Error::InvariantViolation(
                "validator peer is already registered for lane".into(),
            ));
        }

        let record = state_transaction
            .world
            .public_lane_validators
            .get_mut(&validator_key)
            .expect("validated above");
        record.peer_id = self.peer_id;
        Ok(())
    }
}

impl Execute for ExitPublicLaneValidator {
    #[iroha_logger::log(
        name = "exit_public_lane_validator",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator, release_at_ms = self.release_at_ms)
    )]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "exit_public_lane_validator",
        )?;
        ensure_validator_authority(authority, &self.validator, "exit_public_lane_validator")?;
        let now_ms = state_transaction.block_unix_timestamp_ms();
        if self.release_at_ms < now_ms {
            return Err(Error::InvariantViolation(
                "release_at_ms must not precede current block".into(),
            ));
        }
        let validator_key = validator_storage_key(self.lane_id, &self.validator);
        let mut record = state_transaction
            .world
            .public_lane_validators
            .get(&validator_key)
            .cloned()
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        ensure_public_lane_validator_record_matches_key(&validator_key, &record)?;
        #[cfg(feature = "telemetry")]
        let previous_status = record.status.clone();
        match record.status {
            PublicLaneValidatorStatus::PendingActivation(_)
            | PublicLaneValidatorStatus::Active
            | PublicLaneValidatorStatus::Jailed(_)
            | PublicLaneValidatorStatus::Slashed(_) => {
                if self.release_at_ms == now_ms {
                    record.status = PublicLaneValidatorStatus::Exited;
                } else {
                    record.status = PublicLaneValidatorStatus::Exiting(self.release_at_ms);
                }
            }
            PublicLaneValidatorStatus::Exiting(at) => {
                if now_ms >= at {
                    record.status = PublicLaneValidatorStatus::Exited;
                } else {
                    return Err(Error::InvariantViolation(
                        "validator already exiting with a future release time".into(),
                    ));
                }
            }
            PublicLaneValidatorStatus::Exited => return Ok(()),
        }

        state_transaction
            .world
            .public_lane_validators
            .insert(validator_key, record.clone());

        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_status(
                self.lane_id,
                Some(&previous_status),
                &record.status,
            );

        Ok(())
    }
}

impl Execute for BondPublicLaneStake {
    #[iroha_logger::log(
        name = "bond_public_lane_stake",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator, staker = %self.staker)
    )]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(state_transaction, self.lane_id, "bond_public_lane_stake")?;
        ensure_staker_authority(authority, &self.staker, "bond_public_lane_stake")?;
        finalize_validator_lifecycle(state_transaction)?;
        ensure_positive_amount(&self.amount, "stake amount")?;

        let stake_ctx = stake_context(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.nexus.staking,
            &self.staker,
            None,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        assert_stake_amount_matches_spec(
            state_transaction,
            &stake_ctx.asset_definition,
            &self.amount,
        )?;

        let validator_key = validator_storage_key(self.lane_id, &self.validator);
        let validator_record = state_transaction
            .world
            .public_lane_validators
            .get(&validator_key)
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        ensure_public_lane_validator_record_matches_key(&validator_key, validator_record)?;

        let amount = self.amount.clone();
        let available = state_transaction
            .world
            .assets
            .get(&stake_ctx.staker_asset)
            .map_or_else(Quantity::zero, |balance| balance.as_ref().clone());
        if available < amount {
            return Err(Error::Math(MathError::NotEnoughQuantity));
        }
        state_transaction
            .world
            .withdraw_numeric_asset(&stake_ctx.staker_asset, &amount)?;
        state_transaction
            .world
            .deposit_numeric_asset(&stake_ctx.escrow_asset, &amount)?;

        {
            let validator = state_transaction
                .world
                .public_lane_validators
                .get_mut(&validator_key)
                .expect("validated above");
            validator.total_stake = quantity_add(validator.total_stake.clone(), amount.clone())?;
            if self.staker == self.validator {
                validator.self_stake = quantity_add(validator.self_stake.clone(), amount.clone())?;
            }
        }

        let share_key = stake_key(self.lane_id, &self.validator, &self.staker);
        let mut share = state_transaction
            .world
            .public_lane_stake_shares
            .get(&share_key)
            .cloned()
            .unwrap_or_else(|| PublicLaneStakeShare {
                lane_id: self.lane_id,
                validator: self.validator.clone(),
                staker: self.staker.clone(),
                bonded: Quantity::zero(),
                pending_unbonds: BTreeMap::new(),
                metadata: Metadata::default(),
            });
        share.metadata = self.metadata.clone();
        share.bonded = quantity_add(share.bonded, amount.clone())?;
        persist_share(state_transaction, share_key, share);

        sumeragi_status::record_public_lane_bonded_delta(self.lane_id, &amount, true);

        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .increase_public_lane_bonded(self.lane_id, &amount);

        Ok(())
    }
}

impl Execute for SchedulePublicLaneUnbond {
    #[iroha_logger::log(
        name = "schedule_public_lane_unbond",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator, staker = %self.staker)
    )]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "schedule_public_lane_unbond",
        )?;
        ensure_staker_authority(authority, &self.staker, "schedule_public_lane_unbond")?;
        finalize_validator_lifecycle(state_transaction)?;
        ensure_positive_amount(&self.amount, "unbond amount")?;
        let block_timestamp_ms = state_transaction.block_unix_timestamp_ms();
        let unbonding_delay_ms = duration_millis(state_transaction.nexus.staking.unbonding_delay);
        if self.release_at_ms.saturating_sub(block_timestamp_ms) < unbonding_delay_ms {
            return Err(Error::InvariantViolation(
                "release_at_ms must respect the configured unbonding delay".into(),
            ));
        }
        if self.release_at_ms < block_timestamp_ms {
            return Err(Error::InvariantViolation(
                "release_at_ms must be in the future or equal to the current block".into(),
            ));
        }
        let stake_ctx = stake_context(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.nexus.staking,
            &self.staker,
            None,
            block_timestamp_ms,
        )?;
        assert_stake_amount_matches_spec(
            state_transaction,
            &stake_ctx.asset_definition,
            &self.amount,
        )?;

        let validator_key = validator_storage_key(self.lane_id, &self.validator);
        let validator = state_transaction
            .world
            .public_lane_validators
            .get_mut(&validator_key)
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        ensure_public_lane_validator_record_matches_key(&validator_key, validator)?;

        let amount = self.amount.clone();
        if validator.total_stake < amount {
            return Err(Error::InvariantViolation(
                "unbond exceeds validator total stake".into(),
            ));
        }

        validator.total_stake = quantity_sub(validator.total_stake.clone(), amount.clone())?;
        if self.staker == self.validator {
            validator.self_stake = quantity_sub(validator.self_stake.clone(), amount.clone())?;
        }

        let share_key = stake_key(self.lane_id, &self.validator, &self.staker);
        let mut share = state_transaction
            .world
            .public_lane_stake_shares
            .get(&share_key)
            .cloned()
            .ok_or_else(|| Error::InvariantViolation("stake position not found".into()))?;
        if share.pending_unbonds.contains_key(&self.request_id) {
            return Err(Error::InvariantViolation(
                "unbond request already scheduled".into(),
            ));
        }
        if share.bonded < amount {
            return Err(Error::InvariantViolation(
                "unbond exceeds bonded amount".into(),
            ));
        }

        share.bonded = quantity_sub(share.bonded, amount.clone())?;
        share.pending_unbonds.insert(
            self.request_id,
            PublicLaneUnbonding {
                request_id: self.request_id,
                amount: amount.clone(),
                release_at_ms: self.release_at_ms,
            },
        );
        persist_share(state_transaction, share_key, share);

        sumeragi_status::record_public_lane_bonded_delta(self.lane_id, &amount, false);
        sumeragi_status::record_public_lane_pending_unbond_delta(self.lane_id, &amount, true);

        #[cfg(feature = "telemetry")]
        {
            state_transaction
                .telemetry
                .decrease_public_lane_bonded(self.lane_id, &self.amount);
            state_transaction
                .telemetry
                .increase_public_lane_pending_unbond(self.lane_id, &self.amount);
        }

        Ok(())
    }
}

impl Execute for FinalizePublicLaneUnbond {
    #[iroha_logger::log(
        name = "finalize_public_lane_unbond",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator, staker = %self.staker)
    )]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "finalize_public_lane_unbond",
        )?;
        ensure_staker_authority(authority, &self.staker, "finalize_public_lane_unbond")?;
        finalize_validator_lifecycle(state_transaction)?;
        let block_timestamp_ms = state_transaction.block_unix_timestamp_ms();
        let stake_ctx = stake_context(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.nexus.staking,
            &self.staker,
            None,
            block_timestamp_ms,
        )?;
        let share_key = stake_key(self.lane_id, &self.validator, &self.staker);
        let mut share = state_transaction
            .world
            .public_lane_stake_shares
            .get(&share_key)
            .cloned()
            .ok_or_else(|| Error::InvariantViolation("stake position not found".into()))?;
        let pending = share
            .pending_unbonds
            .remove(&self.request_id)
            .ok_or_else(|| Error::InvariantViolation("unbond request not found".into()))?;
        if pending.release_at_ms > block_timestamp_ms {
            return Err(Error::InvariantViolation(
                "unbond request not yet releasable".into(),
            ));
        }
        let grace_ms = duration_millis(state_transaction.nexus.staking.withdraw_grace);
        let withdraw_deadline = pending.release_at_ms.saturating_add(grace_ms);
        if block_timestamp_ms > withdraw_deadline {
            return Err(Error::InvariantViolation(
                "unbond request exceeded withdraw grace window".into(),
            ));
        }
        assert_stake_amount_matches_spec(
            state_transaction,
            &stake_ctx.asset_definition,
            &pending.amount,
        )?;
        state_transaction
            .world
            .withdraw_numeric_asset(&stake_ctx.escrow_asset, &pending.amount)?;
        state_transaction
            .world
            .deposit_numeric_asset(&stake_ctx.staker_asset, &pending.amount)?;
        persist_share(state_transaction, share_key, share);

        sumeragi_status::record_public_lane_pending_unbond_delta(
            self.lane_id,
            &pending.amount,
            false,
        );

        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .decrease_public_lane_pending_unbond(self.lane_id, &pending.amount);

        Ok(())
    }
}

impl Execute for SlashPublicLaneValidator {
    #[iroha_logger::log(
        name = "slash_public_lane_validator",
        skip_all,
        fields(lane_id = %self.lane_id, validator = %self.validator, slash_id = %self.slash_id)
    )]
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "slash_public_lane_validator",
        )?;
        finalize_validator_lifecycle(state_transaction)?;
        ensure_positive_amount(&self.amount, "slash amount")?;
        let recorded_at_ms = state_transaction.block_unix_timestamp_ms();
        apply_slash_to_validator(
            &mut state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.nexus.staking,
            self.lane_id,
            &self.validator,
            self.slash_id,
            &self.amount,
            recorded_at_ms,
            #[cfg(feature = "telemetry")]
            Some(state_transaction.telemetry),
            #[cfg(not(feature = "telemetry"))]
            None,
        )
    }
}

impl Execute for CancelConsensusEvidencePenalty {
    #[iroha_logger::log(name = "cancel_consensus_evidence_penalty", skip_all)]
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let key = evidence_key(&self.evidence);
        let mut record = state_transaction
            .world
            .consensus_evidence
            .get(&key)
            .cloned()
            .ok_or_else(|| Error::InvariantViolation("consensus evidence not found".into()))?;
        if record.penalty_applied {
            return Err(Error::InvariantViolation(
                "consensus evidence penalty already applied".into(),
            ));
        }
        if record.penalty_cancelled {
            return Ok(());
        }
        record.penalty_cancelled = true;
        record.penalty_cancelled_at_height = Some(state_transaction.block_height());
        state_transaction
            .world
            .consensus_evidence
            .insert(key, record);
        Ok(())
    }
}

impl Execute for RecordPublicLaneRewards {
    #[iroha_logger::log(
        name = "record_public_lane_rewards",
        skip_all,
        fields(lane_id = %self.lane_id, epoch = self.epoch)
    )]
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if !state_transaction.nexus.enabled {
            return Err(Error::InvariantViolation(
                "Nexus rewards are disabled on this build".into(),
            ));
        }
        ensure_lane_allows_staking(
            state_transaction,
            self.lane_id,
            "record_public_lane_rewards",
        )?;
        ensure_positive_amount(&self.total_reward, "total_reward")?;
        finalize_validator_lifecycle(state_transaction)?;
        ensure_reward_targets_active(state_transaction, self.lane_id, &self.shares)?;

        let record_key = (self.lane_id, self.epoch);
        ensure_reward_epoch_fresh(state_transaction, self.lane_id, self.epoch, record_key)?;
        validate_reward_amounts(
            &self.total_reward,
            &self.shares,
            self.reward_asset.definition(),
            state_transaction,
        )?;
        if state_transaction.nexus.enabled {
            validate_reward_sink(&self.reward_asset, &self.total_reward, state_transaction)?;
        }

        let record = PublicLaneRewardRecord {
            lane_id: self.lane_id,
            epoch: self.epoch,
            asset: self.reward_asset.clone(),
            total_reward: self.total_reward.clone(),
            shares: self.shares.clone(),
            metadata: self.metadata.clone(),
        };
        state_transaction
            .world
            .public_lane_rewards
            .insert(record_key, record);
        update_validator_rewards(state_transaction, self.lane_id, self.epoch, &self.shares);

        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_reward(self.lane_id, &self.total_reward);

        Ok(())
    }
}

impl Execute for ClaimPublicLaneRewards {
    #[iroha_logger::log(
        name = "claim_public_lane_rewards",
        skip_all,
        fields(lane_id = %self.lane_id, account = %self.account)
    )]
    #[allow(clippy::too_many_lines)]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if !state_transaction.nexus.enabled {
            return Err(Error::InvariantViolation(
                "Nexus rewards are disabled on this build".into(),
            ));
        }
        ensure_lane_allows_staking(state_transaction, self.lane_id, "claim_public_lane_rewards")?;
        finalize_validator_lifecycle(state_transaction)?;
        if &self.account != authority {
            return Err(Error::InvariantViolation(
                "reward claims must be submitted by the recipient account".into(),
            ));
        }

        let upto_epoch = self.upto_epoch.unwrap_or(u64::MAX);
        let mut claim_totals: BTreeMap<AssetId, (Quantity, u64)> = BTreeMap::new();

        // Preload last-claimed epochs so we can skip already settled rewards.
        let mut last_claimed: BTreeMap<AssetId, u64> = BTreeMap::new();
        for ((lane, account, asset_id), epoch) in
            state_transaction.world.public_lane_reward_claims.iter()
        {
            if *lane != self.lane_id || account != &self.account {
                continue;
            }
            last_claimed.insert(asset_id.clone(), *epoch);
        }

        for (key, record) in state_transaction.world.public_lane_rewards.iter() {
            let (lane, epoch) = key;
            if *lane != self.lane_id {
                continue;
            }
            if *epoch > upto_epoch {
                break;
            }
            if !public_lane_reward_record_matches_key(key, record) {
                continue;
            }
            let last_seen = *last_claimed.get(&record.asset).unwrap_or(&0);
            if *epoch <= last_seen {
                continue;
            }
            for share in record.shares.iter().filter(|s| s.account == self.account) {
                let entry = claim_totals
                    .entry(record.asset.clone())
                    .or_insert_with(|| (Quantity::zero(), last_seen));
                entry.0 = quantity_add(entry.0.clone(), share.amount.clone())?;
                entry.1 = entry.1.max(*epoch);
            }
        }

        if claim_totals.is_empty() {
            return Ok(());
        }

        let sink_account = crate::block::parse_account_literal_with_world(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.nexus.fees.fee_sink_account_id,
            state_transaction.block_unix_timestamp_ms(),
        )
        .ok_or_else(|| {
            Error::InvariantViolation(
                "invalid nexus.fees.fee_sink_account_id; expected canonical I105 account id or on-chain alias"
                    .into(),
            )
        })?;
        let fee_asset = resolve_nexus_fee_asset_definition(state_transaction)?;
        let dust_threshold = state_transaction
            .nexus
            .staking
            .reward_dust_threshold
            .clone();

        for (asset_id, (amount, max_epoch)) in claim_totals {
            if amount.is_zero() {
                continue;
            }
            if asset_id.account() != &sink_account {
                return Err(Error::InvariantViolation(
                    "reward asset owner must match the configured fee sink account".into(),
                ));
            }
            if asset_id.definition() != &fee_asset {
                return Err(Error::InvariantViolation(
                    "reward asset definition must match the configured fee asset".into(),
                ));
            }
            if !dust_threshold.is_zero() && amount < dust_threshold {
                state_transaction
                    .world
                    .public_lane_reward_claims
                    .insert((self.lane_id, self.account.clone(), asset_id), max_epoch);
                continue;
            }

            let transfer =
                iroha_data_model::isi::Transfer::<
                    Asset,
                    Quantity,
                    iroha_data_model::account::Account,
                >::asset_quantity(asset_id.clone(), amount, self.account.clone());
            transfer.execute(&sink_account, state_transaction)?;
            state_transaction
                .world
                .public_lane_reward_claims
                .insert((self.lane_id, self.account.clone(), asset_id), max_epoch);
        }

        Ok(())
    }
}

fn validator_storage_key(lane_id: LaneId, validator: &AccountId) -> (LaneId, AccountId) {
    (lane_id, validator.clone())
}

fn finalize_validator_lifecycle(
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    finalize_pending_activations(state_transaction)?;
    finalize_released_exits(state_transaction);
    Ok(())
}

#[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
pub(crate) fn promote_pending_validator(
    record: &mut PublicLaneValidatorRecord,
    lane_id: LaneId,
    block_height: u64,
    current_epoch: u64,
    previous_status: &PublicLaneValidatorStatus,
    telemetry: Option<&StateTelemetry>,
) -> Result<(), Error> {
    let pending_epoch = match record.status {
        PublicLaneValidatorStatus::PendingActivation(epoch) => epoch,
        _ => current_epoch,
    };

    if let Some(existing_epoch) = record.activation_epoch {
        if current_epoch < existing_epoch {
            return Err(Error::InvariantViolation(
                "activation epoch cannot regress".into(),
            ));
        }
    }
    if let Some(existing_height) = record.activation_height {
        if block_height < existing_height {
            return Err(Error::InvariantViolation(
                "activation height cannot regress".into(),
            ));
        }
    }

    let activation_epoch = record
        .activation_epoch
        .unwrap_or_else(|| current_epoch.max(pending_epoch))
        .max(current_epoch.max(pending_epoch));
    record.activation_epoch = Some(activation_epoch);
    record.activation_height = Some(record.activation_height.unwrap_or(block_height));
    record.status = PublicLaneValidatorStatus::Active;

    #[cfg(not(feature = "telemetry"))]
    let _ = telemetry;

    #[cfg(feature = "telemetry")]
    if let Some(tel) = telemetry {
        tel.record_public_lane_validator_status(lane_id, Some(previous_status), &record.status);
        tel.record_public_lane_validator_activation(lane_id, activation_epoch);
    }

    Ok(())
}

fn finalize_pending_activations(
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let block_height = state_transaction.block_height();
    let epoch_length = state_transaction
        .world
        .sumeragi_npos_parameters()
        .map_or(
            iroha_config::parameters::defaults::sumeragi::npos::EPOCH_LENGTH_BLOCKS,
            |params| params.epoch_length_blocks.get(),
        )
        .max(1);
    let current_epoch = current_epoch(block_height, epoch_length)?;

    let to_activate: Vec<_> = state_transaction
        .world
        .public_lane_validators
        .iter()
        .filter(|(key, record)| {
            public_lane_validator_record_matches_key(key, record)
                && matches!(
                record.status,
                PublicLaneValidatorStatus::PendingActivation(pending) if pending <= current_epoch
            )
        })
        .map(|(key, record)| (key.clone(), record.status.clone()))
        .collect();

    for (key, previous_status) in to_activate {
        let Some(record) = state_transaction.world.public_lane_validators.get_mut(&key) else {
            continue;
        };
        let telemetry = {
            #[cfg(feature = "telemetry")]
            {
                Some(state_transaction.telemetry)
            }
            #[cfg(not(feature = "telemetry"))]
            {
                None
            }
        };
        promote_pending_validator(
            record,
            key.0,
            block_height,
            current_epoch,
            &previous_status,
            telemetry,
        )?;
    }

    Ok(())
}

fn finalize_released_exits(state_transaction: &mut StateTransaction<'_, '_>) {
    let now_ms = state_transaction.block_unix_timestamp_ms();
    let exiting: Vec<_> = state_transaction
        .world
        .public_lane_validators
        .iter()
        .filter(|(key, record)| {
            public_lane_validator_record_matches_key(key, record)
                && matches!(
                    record.status,
                    PublicLaneValidatorStatus::Exiting(releases_at) if releases_at <= now_ms
                )
        })
        .map(|(key, record)| (key.clone(), record.status.clone()))
        .collect();

    for (key, previous_status) in exiting {
        if let Some(record) = state_transaction.world.public_lane_validators.get_mut(&key) {
            record.status = PublicLaneValidatorStatus::Exited;
        }
        remove_all_shares_for_validator(state_transaction, key.0, &key.1);
        #[cfg(not(feature = "telemetry"))]
        let _ = previous_status;
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_status(
                key.0,
                Some(&previous_status),
                &PublicLaneValidatorStatus::Exited,
            );
    }
}

fn ensure_reward_targets_active(
    state_transaction: &StateTransaction<'_, '_>,
    lane_id: LaneId,
    shares: &[PublicLaneRewardShare],
) -> Result<(), Error> {
    for share in shares {
        if !matches!(share.role, PublicLaneRewardRole::Validator) {
            continue;
        }
        let key = validator_storage_key(lane_id, &share.account);
        let Some(record) = state_transaction.world.public_lane_validators.get(&key) else {
            return Err(Error::InvariantViolation(
                "reward share references unknown validator".into(),
            ));
        };
        if !public_lane_validator_record_matches_key(&key, record)
            || !matches!(record.status, PublicLaneValidatorStatus::Active)
        {
            return Err(Error::InvariantViolation(
                "reward share validator is not active".into(),
            ));
        }
    }
    Ok(())
}

fn stake_key(
    lane_id: LaneId,
    validator: &AccountId,
    staker: &AccountId,
) -> (LaneId, AccountId, AccountId) {
    (lane_id, validator.clone(), staker.clone())
}

fn ensure_positive_amount(amount: &Quantity, label: &str) -> Result<(), Error> {
    if amount.is_zero() {
        return Err(Error::InvariantViolation(
            format!("{label} must be greater than zero").into(),
        ));
    }
    Ok(())
}

fn quantity_add(lhs: Quantity, rhs: Quantity) -> Result<Quantity, Error> {
    lhs.checked_add(&rhs)
        .map_err(|_| Error::Math(MathError::Overflow))
}

fn ensure_reward_epoch_fresh(
    state_transaction: &StateTransaction<'_, '_>,
    lane_id: LaneId,
    epoch: u64,
    record_key: (LaneId, u64),
) -> Result<(), Error> {
    if state_transaction
        .world
        .public_lane_rewards
        .get(&record_key)
        .is_some()
    {
        return Err(Error::InvariantViolation(
            "reward entry already recorded for epoch".into(),
        ));
    }
    if let Some(latest_epoch) = state_transaction
        .world
        .public_lane_rewards
        .iter()
        .filter(|((lane, _), _)| *lane == lane_id)
        .map(|((_, existing_epoch), _)| *existing_epoch)
        .max()
    {
        if epoch <= latest_epoch {
            return Err(Error::InvariantViolation(
                "reward epoch must be greater than the last recorded epoch for the lane".into(),
            ));
        }
    }
    Ok(())
}

fn validate_reward_amounts(
    total_reward: &Quantity,
    shares: &[PublicLaneRewardShare],
    reward_definition: &AssetDefinitionId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let computed_total = shares.iter().try_fold(Quantity::zero(), |acc, share| {
        quantity_add(acc, share.amount.clone())
    })?;
    if computed_total != *total_reward {
        return Err(Error::InvariantViolation(
            "reward shares must sum to total_reward".into(),
        ));
    }
    let reward_spec = state_transaction
        .numeric_spec_for(reward_definition)
        .map_err(Error::from)?;
    assert_numeric_spec_with(total_reward.as_numeric(), reward_spec)?;
    for share in shares {
        ensure_positive_amount(&share.amount, "reward share amount")?;
        assert_numeric_spec_with(share.amount.as_numeric(), reward_spec)?;
    }
    Ok(())
}

fn validate_reward_sink(
    reward_asset: &AssetId,
    total_reward: &Quantity,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let sink_account = crate::block::parse_account_literal_with_world(
        &state_transaction.world,
        &state_transaction.nexus.dataspace_catalog,
        &state_transaction.nexus.fees.fee_sink_account_id,
        state_transaction.block_unix_timestamp_ms(),
    )
    .ok_or_else(|| {
        Error::InvariantViolation(
            "invalid nexus.fees.fee_sink_account_id; expected canonical I105 account id or on-chain alias"
                .into(),
        )
    })?;
    let fee_asset = resolve_nexus_fee_asset_definition(state_transaction)?;
    if reward_asset.account() != &sink_account {
        return Err(Error::InvariantViolation(
            "reward asset owner must match the configured fee sink account".into(),
        ));
    }
    if reward_asset.definition() != &fee_asset {
        return Err(Error::InvariantViolation(
            "reward asset definition must match the configured fee asset".into(),
        ));
    }
    let sink_balance = state_transaction
        .world
        .assets
        .get(reward_asset)
        .cloned()
        .ok_or_else(|| {
            Error::InvariantViolation(
                "reward asset must exist in the configured fee sink account".into(),
            )
        })?;
    if sink_balance.as_ref() < total_reward {
        return Err(Error::InvariantViolation(
            "insufficient balance in reward fee sink for recorded payout".into(),
        ));
    }
    Ok(())
}

fn update_validator_rewards(
    state_transaction: &mut StateTransaction<'_, '_>,
    lane_id: LaneId,
    epoch: u64,
    shares: &[PublicLaneRewardShare],
) {
    for share in shares {
        if !matches!(share.role, PublicLaneRewardRole::Validator) {
            continue;
        }
        let key = validator_storage_key(lane_id, &share.account);
        if let Some(validator) = state_transaction.world.public_lane_validators.get_mut(&key)
            && public_lane_validator_record_matches_key(&key, validator)
        {
            validator.last_reward_epoch = Some(epoch);
        }
    }
}

fn quantity_sub(lhs: Quantity, rhs: Quantity) -> Result<Quantity, Error> {
    lhs.checked_sub(&rhs)
        .map_err(|_| Error::Math(MathError::Overflow))
}

fn min_quantity(lhs: Quantity, rhs: Quantity) -> Quantity {
    if lhs <= rhs { lhs } else { rhs }
}

fn persist_share(
    state_transaction: &mut StateTransaction<'_, '_>,
    key: (LaneId, AccountId, AccountId),
    share: PublicLaneStakeShare,
) {
    if share.bonded.is_zero() && share.pending_unbonds.is_empty() {
        state_transaction.world.public_lane_stake_shares.remove(key);
        return;
    }
    state_transaction
        .world
        .public_lane_stake_shares
        .insert(key, share);
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

pub(crate) fn meets_min_stake(amount: &Quantity, minimum: &Quantity) -> Result<bool, Error> {
    Ok(amount >= minimum)
}

fn slash_within_limit(amount: &Quantity, total: &Quantity, max_bps: u16) -> Result<bool, Error> {
    Ok(!amount
        .cmp_mul_u64(10_000, total, u64::from(max_bps))
        .is_gt())
}

fn is_self_stake_share_staker(
    staker: &AccountId,
    validator: &AccountId,
    stake_account: &AccountId,
) -> bool {
    staker == validator || staker == stake_account
}

/// Compute the maximum slashable amount given a total bonded stake and max ratio.
pub(crate) fn max_slash_amount(total: &Quantity, max_bps: u16) -> Result<Quantity, Error> {
    if total.is_zero() || max_bps == 0 {
        return Ok(Quantity::zero());
    }
    if max_bps >= 10_000 {
        return Ok(total.clone());
    }
    let mut amount = total
        .try_mul_div_decimal_round(
            &Numeric::from(u64::from(max_bps)),
            &Numeric::from(10_000_u64),
            total.scale(),
            RoundingMode::TowardZero,
        )
        .map_err(|_| Error::Math(MathError::Overflow))?;
    if amount.is_zero() {
        amount = Quantity::try_from_numeric(Numeric::new(1_u64, total.scale()))
            .map_err(|_| Error::Math(MathError::Overflow))?;
    }
    Ok(amount)
}

fn ensure_validator_peer_registered(
    state_transaction: &StateTransaction<'_, '_>,
    lane_id: LaneId,
    validator: &AccountId,
    validator_peer: &PeerId,
) -> Result<(), Error> {
    if !state_transaction
        .world
        .peers
        .iter()
        .any(|peer| peer == validator_peer)
    {
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_reject("missing_peer");
        iroha_logger::warn!(
            lane_id = %lane_id,
            validator = %validator,
            peer = %validator_peer,
            "public-lane validator action rejected: peer not registered in topology"
        );
        return Err(Error::InvariantViolation(
            "validator peer must be registered before staking".into(),
        ));
    }

    let block_height = state_transaction.block_height();
    let gate = peer_consensus_key_gate(&state_transaction.world, validator_peer, block_height);
    if gate != ConsensusKeyGate::Live {
        let (telemetry_reason, message) = match gate {
            ConsensusKeyGate::Live => ("consensus_key_live", "unexpected live consensus key"),
            ConsensusKeyGate::Missing => (
                "consensus_key_missing",
                "validator peer must register a consensus key before staking",
            ),
            ConsensusKeyGate::NotYetActive => (
                "consensus_key_pending",
                "validator peer consensus key is not yet active for this block",
            ),
            ConsensusKeyGate::Expired => (
                "consensus_key_expired",
                "validator peer consensus key expired before this block",
            ),
            ConsensusKeyGate::Disabled => (
                "consensus_key_disabled",
                "validator peer consensus key is disabled",
            ),
        };
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_reject(telemetry_reason);
        iroha_logger::warn!(
            lane_id = %lane_id,
            validator = %validator,
            peer = %validator_peer,
            height = block_height,
            reason = telemetry_reason,
            "public-lane validator action rejected: {message}"
        );
        return Err(Error::InvariantViolation(message.into()));
    }

    let commit_topology: Vec<_> = state_transaction.commit_topology.iter().cloned().collect();
    if !commit_topology.is_empty()
        && commit_topology
            .iter()
            .all(|peer_in_topology| peer_in_topology != validator_peer)
    {
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_public_lane_validator_reject("missing_peer_topology");
        iroha_logger::warn!(
            lane_id = %lane_id,
            validator = %validator,
            peer = %validator_peer,
            topology = ?commit_topology,
            "public-lane validator action rejected: peer not present in commit topology"
        );
        return Err(Error::InvariantViolation(
            "validator peer must be present in the commit topology (with a reachable address) before staking"
                .into(),
        ));
    }

    Ok(())
}

fn remove_all_shares_for_validator(
    state_transaction: &mut StateTransaction<'_, '_>,
    lane_id: LaneId,
    validator: &AccountId,
) {
    let share_keys: Vec<_> = state_transaction
        .world
        .public_lane_stake_shares
        .iter()
        .filter(|((lane, val, _), _)| *lane == lane_id && val == validator)
        .map(|(key, _)| key.clone())
        .collect();
    for key in share_keys {
        state_transaction.world.public_lane_stake_shares.remove(key);
    }
}

/// Apply a slash to a validator using a prebuilt world transaction.
pub(crate) fn apply_slash_to_validator(
    world: &mut WorldTransaction<'_, '_>,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    staking_cfg: &iroha_config::parameters::actual::NexusStaking,
    lane_id: LaneId,
    validator: &AccountId,
    slash_id: Hash,
    amount: &Quantity,
    now_ms: u64,
    #[cfg(feature = "telemetry")] telemetry: Option<&crate::telemetry::StateTelemetry>,
    #[cfg(not(feature = "telemetry"))] _telemetry: Option<&crate::telemetry::StateTelemetry>,
) -> Result<(), Error> {
    let validator_key = validator_storage_key(lane_id, validator);
    let validator_snapshot = world
        .public_lane_validators
        .get(&validator_key)
        .map(|record| {
            ensure_public_lane_validator_record_matches_key(&validator_key, record)?;
            Ok::<PublicLaneValidatorRecord, Error>(record.clone())
        })
        .transpose()?
        .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
    let stake_account = validator_snapshot.stake_account.clone();
    let stake_ctx = stake_context(
        world,
        dataspace_catalog,
        staking_cfg,
        &stake_account,
        None,
        now_ms,
    )?;
    let spec = world
        .asset_definitions
        .get(&stake_ctx.asset_definition)
        .ok_or_else(|| Error::InvariantViolation("stake asset definition missing".into()))?
        .spec();
    assert_numeric_spec_with(amount.as_numeric(), spec)?;
    let slashed_status = PublicLaneValidatorStatus::Slashed(slash_id);
    #[cfg(feature = "telemetry")]
    let previous_status = Some(validator_snapshot.status.clone());

    let allowed = slash_within_limit(
        amount,
        &validator_snapshot.total_stake,
        staking_cfg.max_slash_bps,
    )?;
    if !allowed {
        return Err(Error::InvariantViolation(
            "slash exceeds configured maximum ratio".into(),
        ));
    }
    if validator_snapshot.total_stake < amount.clone() {
        return Err(Error::InvariantViolation(
            "slash exceeds total stake".into(),
        ));
    }

    let new_total_stake = quantity_sub(validator_snapshot.total_stake.clone(), amount.clone())?;
    let mut new_self_stake = validator_snapshot.self_stake.clone();
    let mut remaining = amount.clone();
    let self_slash = min_quantity(validator_snapshot.self_stake.clone(), remaining.clone());
    if !self_slash.is_zero() {
        new_self_stake = quantity_sub(validator_snapshot.self_stake.clone(), self_slash.clone())?;
        remaining = quantity_sub(remaining, self_slash.clone())?;
    }

    let mut share_updates: Vec<((LaneId, AccountId, AccountId), Option<PublicLaneStakeShare>)> =
        Vec::new();
    if !self_slash.is_zero() {
        let mut self_remaining = self_slash.clone();
        let self_share_snapshots: Vec<_> = world
            .public_lane_stake_shares
            .iter()
            .filter(|((lane, validator_id, staker), share)| {
                *lane == lane_id
                    && validator_id == validator
                    && is_self_stake_share_staker(
                        staker,
                        validator,
                        &validator_snapshot.stake_account,
                    )
                    && public_lane_stake_share_matches_key(
                        &(*lane, validator_id.clone(), staker.clone()),
                        share,
                    )
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();

        for (key, mut share) in self_share_snapshots {
            if self_remaining.is_zero() {
                break;
            }
            if share.bonded.is_zero() {
                continue;
            }
            let slash_part = min_quantity(share.bonded.clone(), self_remaining.clone());
            if slash_part.is_zero() {
                continue;
            }
            share.bonded = quantity_sub(share.bonded, slash_part.clone())?;
            if share.bonded.is_zero() && share.pending_unbonds.is_empty() {
                share_updates.push((key, None));
            } else {
                share_updates.push((key, Some(share)));
            }
            self_remaining = quantity_sub(self_remaining, slash_part)?;
        }

        if !self_remaining.is_zero() {
            return Err(Error::InvariantViolation(
                "slash could not be satisfied by stake shares".into(),
            ));
        }
    }
    if !remaining.is_zero() {
        let share_snapshots: Vec<_> = world
            .public_lane_stake_shares
            .iter()
            .filter(|((lane, validator_id, staker), share)| {
                *lane == lane_id
                    && validator_id == validator
                    && !is_self_stake_share_staker(
                        staker,
                        validator,
                        &validator_snapshot.stake_account,
                    )
                    && public_lane_stake_share_matches_key(
                        &(*lane, validator_id.clone(), staker.clone()),
                        share,
                    )
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();

        for (key, mut share) in share_snapshots {
            if remaining.is_zero() {
                break;
            }
            if share.bonded.is_zero() {
                continue;
            }
            let slash_part = min_quantity(share.bonded.clone(), remaining.clone());
            if slash_part.is_zero() {
                continue;
            }
            share.bonded = quantity_sub(share.bonded, slash_part.clone())?;
            if share.bonded.is_zero() && share.pending_unbonds.is_empty() {
                share_updates.push((key, None));
            } else {
                share_updates.push((key, Some(share)));
            }
            remaining = quantity_sub(remaining, slash_part)?;
        }
    }

    if !remaining.is_zero() {
        return Err(Error::InvariantViolation(
            "slash could not be satisfied by stake shares".into(),
        ));
    }

    {
        let validator = world
            .public_lane_validators
            .get_mut(&validator_key)
            .ok_or_else(|| Error::InvariantViolation("validator not registered".into()))?;
        ensure_public_lane_validator_record_matches_key(&validator_key, validator)?;
        validator.total_stake = new_total_stake;
        validator.self_stake = new_self_stake;
        validator.status = slashed_status.clone();
    }
    for (key, share) in share_updates {
        if let Some(share) = share {
            world.public_lane_stake_shares.insert(key, share);
        } else {
            world.public_lane_stake_shares.remove(key);
        }
    }

    world.withdraw_numeric_asset(&stake_ctx.escrow_asset, amount)?;
    world.deposit_numeric_asset(&stake_ctx.slash_sink_asset, amount)?;

    sumeragi_status::record_public_lane_bonded_delta(lane_id, amount, false);
    sumeragi_status::record_public_lane_slash(lane_id);

    #[cfg(feature = "telemetry")]
    if let Some(t) = telemetry {
        t.record_public_lane_validator_status(lane_id, previous_status.as_ref(), &slashed_status);
        t.decrease_public_lane_bonded(lane_id, amount);
        t.record_public_lane_slash(lane_id);
    }

    Ok(())
}

#[derive(Debug)]
struct StakeEscrowContext {
    asset_definition: AssetDefinitionId,
    staker_asset: AssetId,
    escrow_asset: AssetId,
    slash_sink_asset: AssetId,
}

fn stake_context(
    world: &impl WorldReadOnly,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    staking_cfg: &iroha_config::parameters::actual::NexusStaking,
    staker: &AccountId,
    slash_sink_override: Option<&AccountId>,
    now_ms: u64,
) -> Result<StakeEscrowContext, Error> {
    let asset_definition = resolve_configured_asset_definition(
        world,
        &staking_cfg.stake_asset_id,
        "nexus.staking.stake_asset_id",
        now_ms,
    )?;
    let escrow_account = parse_staking_account_literal(
        world,
        dataspace_catalog,
        &staking_cfg.stake_escrow_account_id,
        "stake_escrow_account_id",
        now_ms,
    )?;
    let slash_sink_account: AccountId = if let Some(account) = slash_sink_override {
        account.clone()
    } else {
        parse_staking_account_literal(
            world,
            dataspace_catalog,
            &staking_cfg.slash_sink_account_id,
            "slash_sink_account_id",
            now_ms,
        )?
    };

    Ok(StakeEscrowContext {
        asset_definition: asset_definition.clone(),
        staker_asset: AssetId::new(asset_definition.clone(), staker.clone()),
        escrow_asset: AssetId::new(asset_definition.clone(), escrow_account),
        slash_sink_asset: AssetId::new(asset_definition, slash_sink_account),
    })
}

fn parse_staking_account_literal(
    world: &impl WorldReadOnly,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    literal: &str,
    field: &'static str,
    now_ms: u64,
) -> Result<AccountId, Error> {
    if let Some(account) =
        crate::block::parse_account_literal_with_world(world, dataspace_catalog, literal, now_ms)
    {
        return Ok(account);
    }

    let reason = match AccountId::parse_encoded(literal) {
        Ok(_) => "literal resolved to no matching account in world state".to_owned(),
        Err(err) => format!("decode failed: {err}"),
    };

    Err(Error::InvariantViolation(
        format!(
            "invalid nexus.staking.{field}; expected canonical I105 account id or on-chain alias ({reason})"
        )
        .into(),
    ))
}

fn resolve_configured_asset_definition(
    world: &impl WorldReadOnly,
    literal: &str,
    field: &'static str,
    now_ms: u64,
) -> Result<AssetDefinitionId, Error> {
    crate::block::parse_asset_definition_literal_with_world(world, literal, now_ms).ok_or_else(
        || {
            Error::InvariantViolation(
                format!(
                    "invalid {field}; expected canonical Base58 asset definition id or active asset alias"
                )
                .into(),
            )
        },
    )
}

fn resolve_nexus_fee_asset_definition(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<AssetDefinitionId, Error> {
    resolve_configured_asset_definition(
        &state_transaction.world,
        &state_transaction.nexus.fees.fee_asset_id,
        "nexus.fees.fee_asset_id",
        state_transaction.block_unix_timestamp_ms(),
    )
}

fn assert_stake_amount_matches_spec(
    state_transaction: &mut StateTransaction<'_, '_>,
    asset_definition: &AssetDefinitionId,
    amount: &Quantity,
) -> Result<(), Error> {
    let spec = state_transaction
        .numeric_spec_for(asset_definition)
        .map_err(Error::from)?;
    assert_numeric_spec_with(amount.as_numeric(), spec)?;
    Ok(())
}

#[cfg(test)]
mod tests;
