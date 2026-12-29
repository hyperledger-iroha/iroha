//! Fee terms for Stock races on a Global root.
//!
//! Two governed records make a small race affordable. A tariff keeps every step
//! cheap for an account that pays its own fee. A sponsor program can pay for the
//! ordinary steps instead. The sponsor is an addition. Nothing here lets a race
//! depend on it: any funded account can still settle and claim for itself.
//!
//! Gas weights come from the compiled Stock profile and stay outside this file.
//! `iroha_core` tests pin the upper bounds below to that schedule.

use std::num::{NonZeroU32, NonZeroU64};

use iroha_model_base::name::Name;
use iroha_primitives::numeric::{Numeric, NumericOperationError, Quantity};

use super::{
    FeeSponsorAssetBudget, FeeSponsorEligibility, FeeSponsorNativeInstructionSelector,
    FeeSponsorProgramId, FeeSponsorProgramRevision, FeeSponsorProgramRevisionError, FeeSponsorRule,
    FeeSponsorRuleEffect, FeeSponsorRuleSelector,
};
use crate::{
    block::consensus::RootFeePolicy,
    isi::{
        Instruction,
        game::{
            ClaimGamePayoutV1, CommitStockCheckpointV1, ExpireGameSessionV1, JoinGameSessionV1,
            OpenGameSessionV1, SettleStockSessionV1, StartGameSessionV1,
        },
        wire_id_of,
    },
};

/// Gas bound for one Open, Join, Start, Claim or Expire with eight seats. It
/// includes the controller record that a new ML-DSA-65 account writes once.
pub const STOCK_RACE_STEP_MAX_GAS: u64 = 80_000;
/// Gas bound for one checkpoint or settlement of a full race with eight seats,
/// including the same controller record.
pub const STOCK_RACE_REPLAY_MAX_GAS: u64 = 1_500_000;
/// Largest transaction that a Stock wallet reviews, in bytes.
pub const STOCK_RACE_MAX_BYTES: u64 = 524_288;
/// Forced controls cover six ticks at a time. A race has at most 8,100 ticks, and
/// each batch takes one commit and one reveal from a driver.
pub const STOCK_RACE_MAX_FORCED_STEPS: u64 = 2 * 1_350;
/// Highest fee that the game and wallet accept for one transaction of a race with
/// a stake of 1 XOR.
pub const STOCK_RACE_FEE_CAP: &str = "0.0125";

/// Number of ordinary steps in one race that a single payer covers alone: Open,
/// two Joins, Start and one Claim. A race that never starts uses fewer.
const RACE_STEPS: u64 = 5;
/// One checkpoint and one settlement.
const RACE_REPLAYS: u64 = 2;

/// Why a tariff or a set of sponsor terms cannot serve Stock races.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StockRaceFeeError {
    /// A rate leaves the canonical decimal domain at the bounds above.
    #[error("Stock race fee arithmetic failed: {0}")]
    Arithmetic(#[from] NumericOperationError),
    /// The most expensive ordinary step exceeds what a wallet accepts.
    #[error("one Stock transaction can cost {fee} XOR, above the wallet limit of {limit}")]
    AboveWalletLimit {
        /// Largest fee at the profile's gas bound.
        fee: Quantity,
        /// The wallet limit for a stake of 1 XOR.
        limit: Quantity,
    },
    /// A driver who answers every forced batch would spend the 1 XOR they can win.
    #[error("a fully disputed race can cost a driver {fee} XOR, which is not below the 1 XOR gain")]
    DisputeAboveGain {
        /// Fees for every forced step of one driver.
        fee: Quantity,
    },
    /// One driver may not use more than the whole program.
    #[error("the driver limit exceeds the program limit")]
    InconsistentLimits,
    /// This build does not register an instruction that a race needs.
    #[error("this build does not register every Stock race instruction")]
    MissingInstruction,
    /// The generated revision breaks a general sponsor program rule.
    #[error(transparent)]
    Revision(#[from] FeeSponsorProgramRevisionError),
}

/// Spending limits in whole races, so that they stay meaningful when rates change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockRaceSponsorLimits {
    /// Races that one enrolled account can have paid in one epoch.
    pub races_per_account_epoch: NonZeroU32,
    /// Races that the program pays in one epoch.
    pub races_per_epoch: NonZeroU32,
    /// Races that the program pays in one block.
    pub races_per_block: NonZeroU32,
    /// Length of one epoch in blocks.
    pub epoch_length_blocks: NonZeroU64,
    /// Amount that always stays in the vault.
    pub reserve_floor: Quantity,
}

/// Lower the two metered rates of `current` for Stock races and keep every other
/// field. The currency, sink, vault custody and exemptions stay as they are.
///
/// # Errors
/// Refuses a policy whose fixed or per-byte rate still makes a race unaffordable.
pub fn stock_race_tariff(mut current: RootFeePolicy) -> Result<RootFeePolicy, StockRaceFeeError> {
    current.per_instruction_fee = decimal("0.0001");
    current.per_gas_unit_fee = decimal("0.000000005");
    check_stock_race_tariff(&current)?;
    Ok(current)
}

/// Check that an account without a sponsor can afford every step of a race with a
/// stake of 1 XOR. This includes settlement and a fully disputed race.
///
/// # Errors
/// Names the first limit that the tariff breaks.
pub fn check_stock_race_tariff(policy: &RootFeePolicy) -> Result<(), StockRaceFeeError> {
    let limit = decimal(STOCK_RACE_FEE_CAP);
    let fee = max_replay_fee(policy)?;
    if fee > limit {
        return Err(StockRaceFeeError::AboveWalletLimit { fee, limit });
    }
    // A commit or reveal is a small transaction, so price it at its own bound.
    // Otherwise a driver could refuse live play until the honest driver gives up.
    let forced = times(
        &fee_at(policy, FORCED_STEP_MAX_BYTES, FORCED_STEP_GAS)?,
        STOCK_RACE_MAX_FORCED_STEPS,
    )?;
    if forced >= Quantity::from(1_u32) {
        return Err(StockRaceFeeError::DisputeAboveGain { fee: forced });
    }
    Ok(())
}

/// Gas of one forced commit or reveal.
const FORCED_STEP_GAS: u64 = 32_000;
/// Two ML-DSA-65 signatures, one public key and the message fit in this many bytes.
const FORCED_STEP_MAX_BYTES: u64 = 16_384;

/// Highest fee for one checkpoint or settlement under `policy`.
///
/// # Errors
/// Fails when the amount leaves the canonical decimal domain.
pub fn max_replay_fee(policy: &RootFeePolicy) -> Result<Quantity, StockRaceFeeError> {
    fee_at(policy, STOCK_RACE_MAX_BYTES, STOCK_RACE_REPLAY_MAX_GAS)
}

/// Highest total fee for one race with two drivers under `policy`, from Open to
/// the winner's claim.
///
/// # Errors
/// Fails when the amount leaves the canonical decimal domain.
pub fn max_race_fee(policy: &RootFeePolicy) -> Result<Quantity, StockRaceFeeError> {
    let steps = times(
        &fee_at(policy, STOCK_RACE_MAX_BYTES, STOCK_RACE_STEP_MAX_GAS)?,
        RACE_STEPS,
    )?;
    Ok(steps.checked_add(&times(&max_replay_fee(policy)?, RACE_REPLAYS)?)?)
}

/// Build a revision that pays only for the ordinary steps of a Stock race.
///
/// Dispute steps stay out. A driver who stalls could otherwise spend the program's
/// money on every forced batch. They remain affordable under the tariff that
/// [`check_stock_race_tariff`] accepts. Only enrolled accounts are eligible, so new
/// accounts cannot multiply the driver limit.
///
/// # Errors
/// Refuses inconsistent limits and an unrepresentable budget.
pub fn stock_race_sponsor_revision(
    program_id: FeeSponsorProgramId,
    revision: u64,
    policy: &RootFeePolicy,
    limits: &StockRaceSponsorLimits,
) -> Result<FeeSponsorProgramRevision, StockRaceFeeError> {
    if limits.races_per_account_epoch > limits.races_per_epoch
        || limits.races_per_block > limits.races_per_epoch
    {
        return Err(StockRaceFeeError::InconsistentLimits);
    }
    let race = max_race_fee(policy)?;
    let races = |count: NonZeroU32| times(&race, u64::from(count.get()));
    let revision = FeeSponsorProgramRevision {
        program_id,
        revision,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "stock_race".parse::<Name>().expect("static rule name"),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: stock_race_wire_ids()?
                .into_iter()
                .map(|wire_id| {
                    FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
                        wire_id: wire_id.to_owned(),
                        asset_definition_id: None,
                    })
                })
                .collect(),
        }],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id: policy.fee_asset_id.clone(),
            per_transaction: max_replay_fee(policy)?,
            per_block: races(limits.races_per_block)?,
            per_program_epoch: races(limits.races_per_epoch)?,
            per_beneficiary_epoch: races(limits.races_per_account_epoch)?,
            reserve_floor: limits.reserve_floor.clone(),
            epoch_length_blocks: limits.epoch_length_blocks,
        }],
    };
    revision.validate()?;
    Ok(revision)
}

/// Exact instructions that a sponsored race may contain.
///
/// # Errors
/// Fails when this build does not register one of them.
pub fn stock_race_wire_ids() -> Result<[&'static str; 7], StockRaceFeeError> {
    fn id<T: Instruction>() -> Result<&'static str, StockRaceFeeError> {
        wire_id_of::<T>().ok_or(StockRaceFeeError::MissingInstruction)
    }
    Ok([
        id::<OpenGameSessionV1>()?,
        id::<JoinGameSessionV1>()?,
        id::<StartGameSessionV1>()?,
        id::<CommitStockCheckpointV1>()?,
        id::<SettleStockSessionV1>()?,
        id::<ClaimGamePayoutV1>()?,
        // Returns every stake when a race never starts.
        id::<ExpireGameSessionV1>()?,
    ])
}

fn fee_at(policy: &RootFeePolicy, bytes: u64, gas: u64) -> Result<Quantity, StockRaceFeeError> {
    let mut fee = policy.base_fee.checked_add(&policy.per_instruction_fee)?;
    fee = fee.checked_add(&times(&policy.per_byte_fee, bytes)?)?;
    Ok(fee.checked_add(&times(&policy.per_gas_unit_fee, gas)?)?)
}

fn times(amount: &Quantity, count: u64) -> Result<Quantity, StockRaceFeeError> {
    Ok(amount.try_mul_decimal(&Numeric::from(count))?)
}

fn decimal(value: &'static str) -> Quantity {
    value.parse().expect("static decimal amount")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::AccountId, asset::AssetDefinitionId, block::consensus::RootFeeExemptions,
    };

    fn policy(base: &str, byte: &str, instruction: &str, gas: &str) -> RootFeePolicy {
        let account = AccountId::new(
            "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
                .parse()
                .unwrap(),
        );
        RootFeePolicy {
            fee_asset_id: AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::parse_fully_qualified("app.acme").unwrap(),
                "xor".parse().unwrap(),
            ),
            fee_sink_account_id: account.clone(),
            sponsor_vault_custody_account_id: account,
            successful_claim_fee_exempt_authorities: RootFeeExemptions::new(),
            base_fee: base.parse().unwrap(),
            per_byte_fee: byte.parse().unwrap(),
            per_instruction_fee: instruction.parse().unwrap(),
            per_gas_unit_fee: gas.parse().unwrap(),
        }
    }

    // The rates that both public Taira networks returned on 23 December 2026.
    fn shipped() -> RootFeePolicy {
        policy("0", "0", "0.001", "0.00005")
    }

    fn limits(account: u32, epoch: u32, block: u32) -> StockRaceSponsorLimits {
        StockRaceSponsorLimits {
            races_per_account_epoch: NonZeroU32::new(account).unwrap(),
            races_per_epoch: NonZeroU32::new(epoch).unwrap(),
            races_per_block: NonZeroU32::new(block).unwrap(),
            epoch_length_blocks: NonZeroU64::new(3_600).unwrap(),
            reserve_floor: Quantity::from(1_u32),
        }
    }

    fn program() -> FeeSponsorProgramId {
        FeeSponsorProgramId::new(shipped().fee_sink_account_id, "sora_cars".parse().unwrap())
    }

    #[test]
    fn tariff_changes_only_the_two_metered_rates() {
        assert!(matches!(
            check_stock_race_tariff(&shipped()),
            Err(StockRaceFeeError::AboveWalletLimit { .. })
        ));
        let lower = stock_race_tariff(shipped()).unwrap();
        assert_eq!(max_replay_fee(&lower).unwrap(), decimal("0.0076"));
        assert_eq!(max_race_fee(&lower).unwrap(), decimal("0.0177"));
        let mut restored = lower;
        restored.per_instruction_fee = shipped().per_instruction_fee;
        restored.per_gas_unit_fee = shipped().per_gas_unit_fee;
        assert_eq!(restored, shipped());
    }

    #[test]
    fn a_flat_fee_that_prices_out_disputes_is_refused() {
        // Each step stays below the wallet limit, but 2,700 forced steps do not
        // leave the honest driver a gain.
        let flat = policy("0.002", "0", "0.0001", "0.000000005");
        assert!(max_replay_fee(&flat).unwrap() < decimal(STOCK_RACE_FEE_CAP));
        assert_eq!(
            check_stock_race_tariff(&flat),
            Err(StockRaceFeeError::DisputeAboveGain {
                fee: decimal("6.102")
            })
        );
        assert!(stock_race_tariff(flat).is_err());
    }

    #[test]
    fn revision_names_exact_steps_and_scales_with_the_tariff() {
        let lower = stock_race_tariff(shipped()).unwrap();
        let revision =
            stock_race_sponsor_revision(program(), 1, &lower, &limits(5, 200, 4)).unwrap();
        assert_eq!(revision.eligibility, FeeSponsorEligibility::EnrolledOnly);
        let [rule] = revision.rules.as_slice() else {
            panic!("one allow rule");
        };
        assert_eq!(rule.effect, FeeSponsorRuleEffect::Allow);
        assert_eq!(rule.selectors.len(), 7);
        let [budget] = revision.asset_budgets.as_slice() else {
            panic!("one XOR budget");
        };
        assert_eq!(budget.asset_definition_id, lower.fee_asset_id);
        assert_eq!(budget.per_transaction, decimal("0.0076"));
        assert_eq!(budget.per_block, decimal("0.0708"));
        assert_eq!(budget.per_beneficiary_epoch, decimal("0.0885"));
        assert_eq!(budget.per_program_epoch, decimal("3.54"));

        // A sponsor can also bridge the time before governance lowers the tariff.
        let before =
            stock_race_sponsor_revision(program(), 1, &shipped(), &limits(1, 2, 1)).unwrap();
        assert_eq!(before.asset_budgets[0].per_transaction, decimal("75.001"));
        assert!(before.asset_budgets[0].per_block > Quantity::from(150_u32));
    }

    #[test]
    fn inconsistent_limits_and_revision_zero_are_refused() {
        let lower = stock_race_tariff(shipped()).unwrap();
        for bad in [limits(3, 2, 1), limits(1, 2, 3)] {
            assert_eq!(
                stock_race_sponsor_revision(program(), 1, &lower, &bad),
                Err(StockRaceFeeError::InconsistentLimits)
            );
        }
        assert_eq!(
            stock_race_sponsor_revision(program(), 0, &lower, &limits(1, 1, 1)),
            Err(FeeSponsorProgramRevisionError::ZeroRevision.into())
        );
    }
}
