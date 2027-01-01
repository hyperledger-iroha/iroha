//! Source-bound real-XOR withdrawal across certified replacement and liability expiry.

use super::*;
use iroha::{
    client::AccountTransactionDraft,
    crypto::HashOf,
    data_model::{
        isi::staking::{
            ClaimPublicLaneRewards, FinalizePublicLaneUnbond, SchedulePublicLaneUnbond,
        },
        nexus::{
            PublicLaneFeeRewardClaimV1, PublicLanePendingReward, PublicLanePreparationBalanceV1,
            PublicLanePreparationOperationV1, PublicLanePreparationRequestV1,
            PublicLanePreparationV1, PublicLanePrepareBondV1, PublicLanePrepareClaimV1,
            PublicLanePrepareUnbondV1, PublicLanePreparedPlanV1, PublicLaneRewardClaimPlanV1,
            PublicLaneUnbonding, public_lane_unbonding_commitment,
        },
    },
};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
const CAPACITY_REFUSAL: &str = "delegation exceeds validator's signed capacity";

const COMMITTEE_HOLD: &str =
    "unbond withdrawal requires authenticated release of current and frozen committee obligations";

/// Both the validator and the distinct nominator sign these exact terms.
pub(super) fn nomination_terms() -> Result<Metadata> {
    use iroha::data_model::nexus::DelegationContract;
    let mut terms = Metadata::default();
    terms.insert(DelegationContract::LIMIT.parse()?, 1_000_000_000_u64);
    terms.insert(DelegationContract::COMMISSION.parse()?, 100_u32);
    Ok(terms)
}

fn assert_nomination_deposit(
    before: &Observation,
    after: &Observation,
    escrow: &AssetId,
    staker: &AssetId,
    amount: &Quantity,
    fee: &Quantity,
) -> Result<()> {
    let held = before.asset(escrow)?;
    let deposited = after.asset(escrow)?;
    let owner = before.asset(staker)?;
    let debited = after.asset(staker)?;
    ensure!(
        held.balance.checked_add(amount)? == deposited.balance
            && held.stake_reserved.checked_add(amount)? == deposited.stake_reserved
            && held.rewards_reserved == deposited.rewards_reserved
            && owner.balance.checked_sub(amount)?.checked_sub(fee)? == debited.balance
            && owner.stake_reserved == debited.stake_reserved
            && owner.rewards_reserved == debited.rewards_reserved
            && before.supply.checked_sub(fee)? == after.supply,
        "nomination must reserve exactly the new principal and burn only the signed fee"
    );
    for row in before
        .assets()
        .filter(|row| &row.asset != escrow && &row.asset != staker)
    {
        ensure!(
            after.asset(&row.asset)? == row,
            "nomination changed unrelated treasury custody"
        );
    }
    ensure!(
        after.assets().all(|row| before.asset(&row.asset).is_ok()),
        "nomination changed the custody asset set"
    );
    Ok(())
}

/// Length of one nominal epoch under the signed cadence. No release may be later
/// than this span past the unbonding delay, which these networks sign as zero.
pub fn nominal_epoch_ms(admin: &Client) -> Result<u64> {
    EPOCH
        .checked_mul(
            admin
                .client()
                .query_single(FindParameters)?
                .sumeragi()
                .block_cadence_ms()
                .get(),
        )
        .ok_or_else(|| eyre!("nominal epoch duration overflow"))
}

/// Select a wall-clock unlock in the middle of the admitted epoch; eligibility still
/// requires certified replacement and the complete authenticated evidence/slashing horizon.
pub fn finite_release_deadline(nominal_epoch_ms: u64) -> Result<u64> {
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    now.checked_add(nominal_epoch_ms / 2)
        .ok_or_else(|| eyre!("disposable release timestamp overflow"))
}

/// Give each epoch of the signed liability horizon its own bounded progress wait.
#[cfg(unix)]
async fn advance_liability_horizon(
    mut observed: u64,
    release: u64,
    mut advance: impl AsyncFnMut(u64, u64) -> Result<u64>,
) -> Result<()> {
    ensure!(
        observed <= release && release <= MAX_QUALIFICATION_HEIGHT,
        "withdrawal progress exceeds the bounded fixture history"
    );
    let mut tick = 0;
    while observed < release {
        let checkpoint = observed.saturating_add(EPOCH).min(release);
        tick = advance(checkpoint, tick).await?;
        observed = checkpoint;
    }
    Ok(())
}

struct Observation {
    prepared: PublicLanePreparationV1,
    chain: Vec<CertifiedBlock>,
    supply: Quantity,
    // A second unchanged read exposes the treasury and stake reserves without
    // changing the signed monetary/claim plan returned by the primary read.
    auxiliary: Option<PublicLanePreparationV1>,
}

impl Observation {
    fn asset(&self, asset: &AssetId) -> Result<&PublicLanePreparationBalanceV1> {
        self.prepared
            .balances
            .iter()
            .find(|row| &row.asset == asset)
            .or_else(|| {
                self.auxiliary
                    .as_ref()?
                    .balances
                    .iter()
                    .find(|row| &row.asset == asset)
            })
            .ok_or_else(|| eyre!("prepared plan omitted exact custody asset {asset}"))
    }

    fn assets(&self) -> impl Iterator<Item = &PublicLanePreparationBalanceV1> {
        self.prepared.balances.iter().chain(
            self.auxiliary
                .iter()
                .flat_map(|view| &view.balances)
                .filter(move |row| {
                    !self
                        .prepared
                        .balances
                        .iter()
                        .any(|primary| primary.asset == row.asset)
                }),
        )
    }
}

fn same_observed_tip(left: &PublicLanePreparationV1, right: &PublicLanePreparationV1) -> bool {
    left.observed_height == right.observed_height
        && left.observed_block_hash == right.observed_block_hash
}

fn validate_joined_custody(
    primary: &PublicLanePreparationV1,
    auxiliary: &PublicLanePreparationV1,
) -> Result<()> {
    ensure!(
        same_observed_tip(primary, auxiliary)
            && primary.network_id == auxiliary.network_id
            && primary.observed_ledger_time_ms == auxiliary.observed_ledger_time_ms
            && primary.assumed_execution_height == auxiliary.assumed_execution_height
            && primary.xor_asset_definition_id == auxiliary.xor_asset_definition_id,
        "supplemental custody must identify the same complete committed observation"
    );
    for row in &auxiliary.balances {
        if let Some(existing) = primary
            .balances
            .iter()
            .find(|existing| existing.asset == row.asset)
        {
            ensure!(
                existing == row,
                "one finalized tip returned inconsistent exact custody reserves"
            );
        }
    }
    Ok(())
}

fn validate_treasury_custody(
    escrow: &AssetId,
    treasury: &AssetId,
    fee_sink: &AccountId,
    xor: &AssetDefinitionId,
) -> Result<()> {
    ensure!(
        escrow == &AssetId::new(xor.clone(), escrow.account().clone())
            && treasury == &AssetId::new(xor.clone(), fee_sink.clone())
            && treasury != escrow,
        "signed staking escrow and funded reward fee sink must retain distinct exact global XOR custody"
    );
    Ok(())
}

/// Read the positive treasury mint from the actual retained signed genesis.
fn reward_treasury_from_signed_genesis(
    genesis: &iroha_genesis::GenesisBlock,
    xor: &AssetDefinitionId,
    fee_sink: &AccountId,
    escrow: &AssetId,
) -> Result<AssetId> {
    let mut treasury = None;
    for transaction in genesis.0.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        for instruction in instructions {
            let Some(iroha::data_model::isi::MintBox::Asset(mint)) =
                instruction
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::MintBox>()
            else {
                continue;
            };
            if mint.destination.definition() != xor || mint.destination.account() != fee_sink {
                continue;
            }
            ensure!(
                !mint.object.is_zero(),
                "signed reward treasury funding must be positive"
            );
            validate_treasury_custody(escrow, &mint.destination, fee_sink, xor)?;
            if let Some(existing) = &treasury {
                ensure!(
                    existing == &mint.destination,
                    "signed reward funding must retain one exact custody asset"
                );
            } else {
                treasury = Some(mint.destination.clone());
            }
        }
    }
    treasury.ok_or_else(|| {
        eyre!("signed genesis omitted positive XOR funding for the configured reward fee sink")
    })
}

fn validate_treasury_bond_observation(
    prepared: &PublicLanePreparationV1,
    request: &PublicLanePreparationRequestV1,
    network_id: NetworkId,
    treasury: &AssetId,
    escrow: &AssetId,
) -> Result<()> {
    let PublicLanePreparedPlanV1::Monetary(plan) = &prepared.plan else {
        return Err(eyre!("treasury custody observation returned a claim"));
    };
    ensure!(
        prepared.request == *request
            && prepared.network_id == network_id
            && plan.network_scope == PublicLaneMonetaryScopeV1::Network(network_id)
            && plan.source_asset == *treasury
            && plan.destination_asset == *escrow
            && plan.amount == Quantity::from(1_u64)
            && plan.has_canonical_shape()
            && matches!(
                &plan.precondition,
                PublicLaneMonetaryPreconditionV1::Bond(_)
            ),
        "supplemental ordinary bond preparation lost its exact treasury and signed stake custody"
    );
    Ok(())
}

/// Retained real stake and the exact obligation committed by its pending request.
pub struct WithdrawalLifecycle {
    owner: Operator,
    // The retained return-committee seat whose ingress the owner uses. Its node-local
    // operator reads (committed evidence) go through its own client and key.
    ingress: PeerId,
    escrow: AssetId,
    destination: AssetId,
    reward_treasury: AssetId,
    // This returning operator opted into delegation and retains independent
    // capacity while the actual nominee's one-XOR limit is full.
    reserve_validator: AccountId,
    pending: PublicLaneUnbonding,
    // Whole principal the owner bonded; the signed slash fraction applies to this exposure.
    bonded: u64,
    nominal_epoch_ms: u64,
    network_id: NetworkId,
    retained_stake: Quantity,
    history: Arc<committee_staking_history::RetainedHistory>,
}

/// Keep the original bond preview and the release time authenticated by the
/// pending request hash. The self exit can mature before this second request.
#[cfg(unix)]
pub(super) struct NominationExit {
    bond: PublicLanePreparationRequestV1,
    bond_plan: PublicLaneMonetaryPlanV1,
    withdrawal: FinalizePublicLaneUnbond,
    release_at_ms: u64,
}

#[cfg(unix)]
impl NominationExit {
    fn request(&self) -> PublicLanePreparationRequestV1 {
        PublicLanePreparationRequestV1 {
            lane_id: self.withdrawal.lane_id,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::FinalizeUnbond(
                PublicLanePrepareUnbondV1 {
                    validator: self.withdrawal.validator.clone(),
                    staker: self.withdrawal.staker.clone(),
                    request_id: self.withdrawal.request_id,
                },
            ),
        }
    }

    /// Only expiry may change. Preserve the operator and activation on a bond,
    /// and the retained lot commitment on a withdrawal.
    fn refreshed_plan(
        prepared: &PublicLanePreparationV1,
        request: &PublicLanePreparationRequestV1,
        original: &PublicLaneMonetaryPlanV1,
    ) -> Result<PublicLaneMonetaryPlanV1> {
        let mut fresh = original.clone();
        fresh.valid_until_height = prepared
            .observed_height
            .checked_add(request.valid_for_blocks)
            .ok_or_else(|| eyre!("nomination expiry overflow"))?;
        ensure!(
            prepared.request == *request
                && matches!(&prepared.plan, PublicLanePreparedPlanV1::Monetary(plan)
                    if plan == &fresh),
            "nomination request or monetary plan changed beyond the new expiry"
        );
        Ok(fresh)
    }

    fn refresh(&self, prepared: &PublicLanePreparationV1) -> Result<FinalizePublicLaneUnbond> {
        let mut fresh = self.withdrawal.clone();
        fresh.monetary_plan =
            Self::refreshed_plan(prepared, &self.request(), &self.withdrawal.monetary_plan)?;
        Ok(fresh)
    }
}

/// Retain the exact paid body and both pre-restart transaction identities.
/// A duplicate transaction or an expired plan cannot prove consumption.
#[cfg(unix)]
struct ConsumedWithdrawal {
    body: FinalizePublicLaneUnbond,
    paid: Hash,
    rejected: Hash,
}

#[cfg(unix)]
impl ConsumedWithdrawal {
    fn check_retry(&self, retry: Hash, height: u64) -> Result<()> {
        ensure!(
            self.paid != self.rejected && retry != self.paid && retry != self.rejected,
            "withdrawal and both retries must have three distinct transaction hashes"
        );
        ensure!(
            height <= self.body.monetary_plan.valid_until_height,
            "post-restart withdrawal retry outlived the original paid plan"
        );
        Ok(())
    }
}

/// Retain the original signed inputs, terminal marker and observed transfer
/// together across both the seven-seat and four-seat restarts.
#[cfg(unix)]
pub(super) struct UnbondingOffence {
    sign: committee_equivocation::DoubleSign,
    penalty: committee_equivocation::AppliedPenalty,
    applied: committee_slashing::Custody,
    pre_slash_commitment: Hash,
}

impl WithdrawalLifecycle {
    fn unbond_intent(&self) -> PublicLanePreparationOperationV1 {
        PublicLanePreparationOperationV1::FinalizeUnbond(PublicLanePrepareUnbondV1 {
            validator: self.owner.account.clone(),
            staker: self.owner.account.clone(),
            request_id: self.pending.request_id,
        })
    }

    async fn prepare_until(
        &self,
        request: &PublicLanePreparationRequestV1,
        deadline: Instant,
    ) -> Result<PublicLanePreparationV1> {
        let bounded = self.owner.client.client().with_request_deadline(deadline);
        Ok(committee_read_until(deadline, async || {
            bounded.nexus().prepare_public_lane_plan(request).await
        })
        .await??)
    }

    async fn observe(&self, operation: PublicLanePreparationOperationV1) -> Result<Observation> {
        self.observe_until(operation, Instant::now() + WAIT).await
    }

    async fn observe_until(
        &self,
        operation: PublicLanePreparationOperationV1,
        deadline: Instant,
    ) -> Result<Observation> {
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation,
        };
        let treasury_request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: self.reserve_validator.clone(),
                staker: self.reward_treasury.account().clone(),
                amount: 1_u64.into(),
            }),
        };
        let (prepared, auxiliary, supply) = loop {
            ensure!(
                Instant::now() < deadline,
                "staking observation deadline elapsed"
            );
            let prepared = self.prepare_until(&request, deadline).await?;
            let auxiliary = self.prepare_until(&treasury_request, deadline).await?;
            validate_treasury_bond_observation(
                &auxiliary,
                &treasury_request,
                self.network_id,
                &self.reward_treasury,
                &self.escrow,
            )?;
            if !same_observed_tip(&prepared, &auxiliary) {
                continue;
            }
            validate_joined_custody(&prepared, &auxiliary)?;
            let supply = committee_observation_until(
                deadline,
                read_on_dedicated_thread({
                    let client = self.owner.client.clone();
                    let xor = self.escrow.definition().clone();
                    move || -> Result<Quantity> {
                        Ok(client
                            .client()
                            .with_request_deadline(deadline)
                            .query_single(FindAssetDefinitionById::new(xor))?
                            .total_quantity()
                            .clone())
                    }
                }),
            )
            .await
            .wrap_err("real XOR supply observation exceeded its original deadline")?
            .wrap_err("real XOR supply observation worker failed")?;
            // The supply and supplemental reserve reads share the same tip as
            // both unchanged primary reads. No plan or reserve row is synthesized.
            let confirmed_auxiliary = self.prepare_until(&treasury_request, deadline).await?;
            let confirmed = self.prepare_until(&request, deadline).await?;
            if !same_observed_tip(&prepared, &confirmed)
                || !same_observed_tip(&prepared, &confirmed_auxiliary)
            {
                continue;
            }
            ensure!(
                prepared == confirmed && auxiliary == confirmed_auxiliary,
                "one finalized staking tip returned inconsistent custody observations"
            );
            validate_joined_custody(&confirmed, &confirmed_auxiliary)?;
            break (prepared, auxiliary, supply);
        };
        let chain = committee_observation_until(
            deadline,
            read_on_dedicated_thread({
                let client = self.owner.client.clone();
                let history = Arc::clone(&self.history);
                let height = prepared.observed_height;
                move || history.read_until(&client, height, deadline)
            }),
        )
        .await
        .wrap_err("staking observation finality exceeded its original read deadline")?
        .wrap_err("staking observation finality worker failed")?;
        let tip = chain
            .last()
            .ok_or_else(|| eyre!("staking observation has no finality"))?;
        ensure!(
            prepared.network_id == self.network_id
                && prepared.request == request
                && prepared.xor_asset_definition_id == *self.escrow.definition()
                && prepared.observed_height == tip.height()
                && prepared.observed_block_hash == Hash::from(tip.block_hash())
                && prepared.observed_ledger_time_ms == tip.block_time_ms(),
            "staking observation does not identify the independently authenticated native tip"
        );
        for row in prepared.balances.iter().chain(&auxiliary.balances) {
            ensure!(
                row.balance >= row.stake_reserved.checked_add(&row.rewards_reserved)?,
                "real XOR balance does not cover additive stake and reward reserves"
            );
        }
        Ok(Observation {
            prepared,
            chain,
            supply,
            auxiliary: Some(auxiliary),
        })
    }

    fn withdrawal(&self, observation: &Observation) -> Result<FinalizePublicLaneUnbond> {
        self.withdrawal_for(observation, &self.owner.account, &self.pending)
    }

    fn withdrawal_for(
        &self,
        observation: &Observation,
        validator: &AccountId,
        pending: &PublicLaneUnbonding,
    ) -> Result<FinalizePublicLaneUnbond> {
        let PublicLanePreparedPlanV1::Monetary(plan) = &observation.prepared.plan else {
            return Err(eyre!("withdrawal preparation returned a reward claim"));
        };
        ensure!(
            plan.network_scope == PublicLaneMonetaryScopeV1::Network(self.network_id)
                && plan.source_asset == self.escrow
                && plan.destination_asset == self.destination
                && plan.amount == pending.amount
                && matches!(&plan.precondition, PublicLaneMonetaryPreconditionV1::Unbond(binding)
                if binding.request_hash == public_lane_unbonding_commitment(pending)?
                && binding.activation_height == if validator == &self.owner.account {
                    *pending.lots.keys().next().ok_or_else(|| eyre!("missing original self-bond lot"))?
                } else {
                    TARGET_FIRST
                }),
            "withdrawal lost its exact asset, quantity or retained slashing-liability commitment"
        );
        Ok(FinalizePublicLaneUnbond {
            lane_id: LaneId::SINGLE,
            validator: validator.clone(),
            staker: self.owner.account.clone(),
            request_id: pending.request_id,
            monetary_plan: plan.clone(),
        })
    }

    /// An unavailable bond must have a specific, timely refusal from the node.
    async fn assert_bond_refused_until(
        &self,
        operation: &PublicLanePreparationOperationV1,
        reason: &str,
        deadline: Instant,
    ) -> Result<()> {
        let bounded = self.owner.client.client().with_request_deadline(deadline);
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: operation.clone(),
        };
        let result = committee_read_until(deadline, async || {
            bounded.nexus().prepare_public_lane_plan(&request).await
        })
        .await?;
        verify_staking_refusal(result, reason)
    }

    /// Nominate a separate operator and retain the request across the slash.
    #[cfg(unix)]
    pub(super) async fn schedule_nomination_exit(
        &mut self,
        nominee: &Operator,
    ) -> Result<NominationExit> {
        use iroha::data_model::isi::staking::BondPublicLaneStake;
        let amount = Quantity::from(1_u64);
        let validator = nominee.account.clone();
        let staker = self.owner.account.clone();
        ensure!(
            validator != staker && validator != self.reserve_validator,
            "nomination requires a distinct staker and independent treasury capacity"
        );
        let bond = PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
            validator: validator.clone(),
            staker: staker.clone(),
            amount: amount.clone(),
        });
        let before = self.observe(bond.clone()).await?;
        let PublicLanePreparedPlanV1::Monetary(plan) = &before.prepared.plan else {
            return Err(eyre!("nomination returned a reward plan"));
        };
        ensure!(
            plan.network_scope == PublicLaneMonetaryScopeV1::Network(self.network_id)
                && plan.source_asset == self.destination
                && plan.destination_asset == self.escrow
                && plan.amount == amount
                && matches!(&plan.precondition, PublicLaneMonetaryPreconditionV1::Bond(binding)
                if binding.activation_height == TARGET_FIRST && binding.peer_id == nominee.peer),
            "nomination must bind the exact returning operator and XOR custody"
        );
        let deposit = submit_signed(
            &self.owner.client,
            BondPublicLaneStake {
                lane_id: LaneId::SINGLE,
                validator: validator.clone(),
                staker: staker.clone(),
                amount: amount.clone(),
                metadata: nomination_terms()?,
                monetary_plan: plan.clone(),
            }
            .into(),
            true,
        )
        .await?;
        // The deposit filled the nominee's entire signed limit. The owner's
        // pending self withdrawal still exposes both exact custody balances.
        let bonded = self.observe(self.unbond_intent()).await?;
        self.withdrawal(&bonded)?;
        self.assert_bond_refused_until(&bond, CAPACITY_REFUSAL, Instant::now() + WAIT)
            .await?;
        let fee = actual_fee(
            &before,
            &bonded,
            &deposit,
            true,
            None,
            self.escrow.definition(),
        )?;
        assert_nomination_deposit(
            &before,
            &bonded,
            &self.escrow,
            &self.destination,
            &amount,
            &fee,
        )?;
        self.retained_stake = self.retained_stake.checked_add(&amount)?;
        let first = bonded
            .prepared
            .observed_height
            .checked_add(1)
            .ok_or_else(|| eyre!("nomination lot height overflow"))?;
        let pending = PublicLaneUnbonding {
            request_id: Hash::new_from_chunks(&[
                b"iroha:nomination-exit:v1",
                Hash::from(deposit.hash_as_entrypoint()).as_ref(),
            ]),
            lots: [(first, amount.clone())].into(),
            amount: amount.clone(),
            release_at_ms: finite_release_deadline(self.nominal_epoch_ms)?,
            slashable_through_height: self.pending.slashable_through_height,
            liability_release_height: self.pending.liability_release_height,
        };
        let scheduled = submit_signed(
            &self.owner.client,
            SchedulePublicLaneUnbond {
                lane_id: LaneId::SINGLE,
                validator: validator.clone(),
                staker: staker.clone(),
                request_id: pending.request_id,
                amount,
                release_at_ms: pending.release_at_ms,
            }
            .into(),
            true,
        )
        .await?;
        let observed = self
            .observe(PublicLanePreparationOperationV1::FinalizeUnbond(
                PublicLanePrepareUnbondV1 {
                    validator: validator.clone(),
                    staker,
                    request_id: pending.request_id,
                },
            ))
            .await?;
        let fee = actual_fee(
            &bonded,
            &observed,
            &scheduled,
            true,
            None,
            self.escrow.definition(),
        )?;
        assert_effects(
            &bonded,
            &observed,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        ensure!(
            observed.prepared.observed_height < TARGET_LAST
                && observed.asset(&self.escrow)?.stake_reserved == self.retained_stake,
            "delegated exit missed the original tenure or released principal early"
        );
        self.assert_bond_refused_until(&bond, CAPACITY_REFUSAL, Instant::now() + WAIT)
            .await?;
        Ok(NominationExit {
            bond: before.prepared.request.clone(),
            bond_plan: plan.clone(),
            withdrawal: self.withdrawal_for(&observed, &validator, &pending)?,
            release_at_ms: pending.release_at_ms,
        })
    }

    /// Reopened capacity must belong to the exact operator originally nominated.
    #[cfg(unix)]
    async fn observe_nomination(&self, nomination: &NominationExit) -> Result<Observation> {
        let observation = self.observe(nomination.bond.operation.clone()).await?;
        NominationExit::refreshed_plan(
            &observation.prepared,
            &nomination.bond,
            &nomination.bond_plan,
        )?;
        Ok(observation)
    }

    /// Expiry must reject the old plan without consuming the underlying request.
    #[cfg(unix)]
    async fn withdraw_nomination(
        &self,
        nomination: &NominationExit,
        before: Observation,
    ) -> Result<(Observation, ConsumedWithdrawal)> {
        let stale = &nomination.withdrawal;
        ensure!(
            before.prepared.observed_height > stale.monetary_plan.valid_until_height
                && before.asset(&self.escrow)?.stake_reserved == self.retained_stake,
            "original nomination should still be held after plan expiry"
        );
        let rejected = submit_signed(&self.owner.client, stale.clone().into(), false).await?;
        let held = self.observe(nomination.request().operation).await?;
        let fee = actual_fee(
            &before,
            &held,
            &rejected,
            false,
            Some(
                "staking monetary plan must expire within the current committed epoch-length window",
            ),
            self.escrow.definition(),
        )?;
        assert_effects(
            &before,
            &held,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        let fresh = nomination.refresh(&held.prepared)?;
        let paid = submit_signed(&self.owner.client, fresh.clone().into(), true).await?;
        // The full one-XOR capacity must be available at the payment tip.
        let after = self.observe_nomination(nomination).await?;
        let fee = actual_fee(&held, &after, &paid, true, None, self.escrow.definition())?;
        assert_effects(
            &held,
            &after,
            &self.escrow,
            &self.destination,
            &fresh.monetary_plan.amount,
            &fresh.monetary_plan.amount,
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        // The surviving validator still holds its own principal, but the
        // withdrawn nomination must no longer have a retained stake position.
        let replay = submit_signed(&self.owner.client, fresh.clone().into(), false).await?;
        ensure!(
            paid.hash() != replay.hash(),
            "nomination replay reused the paid transaction"
        );
        let consumed = self.observe(self.unbond_intent()).await?;
        let fee = actual_fee(
            &after,
            &consumed,
            &replay,
            false,
            Some("stake position not found"),
            self.escrow.definition(),
        )?;
        assert_effects(
            &after,
            &consumed,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        Ok((
            consumed,
            ConsumedWithdrawal {
                body: fresh,
                paid: paid.hash().into(),
                rejected: replay.hash().into(),
            },
        ))
    }

    /// The owner's operator double-signs while the owner still votes and its whole bond is
    /// pending release.
    ///
    /// The honest daemons admit the proof and, after the signed delay, slash the signed
    /// fraction of the pending principal to the distinct signed sink. The retained request
    /// keeps its identity and liability horizon; only its amount shrinks, so the node
    /// prepares the withdrawal of exactly the remainder and still refuses it while the
    /// owner's seat and the frozen successor committee retain their obligations.
    #[cfg(unix)]
    pub(super) async fn double_sign_while_unbonding(
        &mut self,
        network: &sandbox::SerializedNetwork,
        admin: &Client,
        voters: &[PeerId],
        carrier: &PeerId,
        slashing_delay_blocks: u64,
    ) -> Result<Box<UnbondingOffence>> {
        let policy = committee_slashing::signed_policy(self.escrow.definition());
        // Read through the owner's ingress: a retained return-committee seat that is a
        // current voter and can never be the stopped transport process.
        let admin = &rebind_blocking_client(admin, |builder| {
            builder.torii_url = self.owner.client.client().endpoint().clone();
        });
        let authenticated = |height: u64| {
            let client = self.owner.client.clone();
            let history = Arc::clone(&self.history);
            async move {
                read_on_dedicated_thread(move || {
                    history.read_until(&client, height, Instant::now() + WAIT)
                })
                .await
                .wrap_err("slash finality worker failed")
            }
        };
        let before = committee_slashing::custody(
            admin,
            &policy,
            &self.escrow,
            &self.reserve_validator,
            Instant::now() + WAIT,
        )
        .await?;
        let chain = authenticated(before.height).await?;
        before.authenticate(&chain)?;
        let tip = chain
            .last()
            .ok_or_else(|| eyre!("no authenticated tip before the offence"))?;
        ensure!(
            tip.height() == before.height
                && tip.height() < TARGET_LAST
                && tip
                    .commitment()
                    .schedule
                    .current
                    .committee
                    .iter()
                    .any(|seat| seat.validator == self.owner.peer),
            "the double-sign must occur inside the owner's retained seven-seat tenure"
        );
        let sign =
            committee_equivocation::double_sign(network, carrier, &self.owner.peer, tip).await?;
        // `admin` only re-points account-signed reads; the ingress node itself signs its
        // operator evidence read.
        let reader = exact_process_roster(network, std::slice::from_ref(&self.ingress))?[0];
        let penalty = committee_equivocation::await_applied_penalty(
            network,
            voters,
            reader,
            &sign,
            slashing_delay_blocks,
        )
        .await?;
        let after = committee_slashing::custody(
            admin,
            &policy,
            &self.escrow,
            &self.reserve_validator,
            Instant::now() + WAIT,
        )
        .await?;
        ensure!(
            after.height == penalty.applied_height && after.height < TARGET_LAST,
            "custody must be observed at the exact seven-seat height that applied the penalty"
        );
        let chain = authenticated(after.height).await?;
        let slashed =
            penalty.verify_history(&chain, &sign, &self.owner.account, &policy, self.bonded)?;
        committee_slashing::assert_slashed(
            &before,
            &after,
            &chain,
            self.escrow.definition(),
            &slashed,
        )?;
        let pre_slash_commitment = public_lane_unbonding_commitment(&self.pending)?;
        self.pending.amount = self.pending.amount.checked_sub(&slashed)?;
        *self
            .pending
            .lots
            .values_mut()
            .next()
            .expect("single registration lot") = self.pending.amount.clone();
        self.retained_stake = self.retained_stake.checked_sub(&slashed)?;
        committee_slashing::assert_no_reward_entitlement(admin, &self.owner.account).await?;
        // The node itself now prepares the withdrawal of exactly the slashed remainder
        // under the unchanged request identity and liability horizon.
        let remainder = self.observe(self.unbond_intent()).await?;
        self.withdrawal(&remainder)?;
        ensure!(
            remainder.asset(&self.escrow)?.stake_reserved == self.retained_stake,
            "pending principal differs from the bond less its one consensus slash"
        );
        self.reject_early(remainder, COMMITTEE_HOLD).await?;
        Ok(Box::new(UnbondingOffence {
            sign,
            penalty,
            applied: after,
            pre_slash_commitment,
        }))
    }

    /// All processes were restarted while the owner was still a seven-seat voter.
    #[cfg(unix)]
    pub(super) async fn verify_retained_after_restart(
        &self,
        network: &Network,
        offence: &UnbondingOffence,
        nomination: &NominationExit,
    ) -> Result<()> {
        let deadline = Instant::now() + WAIT;
        let observation = self.observe_until(self.unbond_intent(), deadline).await?;
        self.withdrawal(&observation)?;
        ensure!(
            observation.prepared.observed_height < TARGET_LAST
                && observation.asset(&self.escrow)?.stake_reserved == self.retained_stake
                && observation.chain.last().is_some_and(|tip| tip
                    .commitment()
                    .schedule
                    .current
                    .committee
                    .iter()
                    .any(|seat| seat.validator == self.owner.peer)),
            "restart lost the pending principal or released a still-voting validator"
        );
        // Bracket the capacity refusal with both withdrawal views at one certified tip.
        self.assert_bond_refused_until(&nomination.bond.operation, CAPACITY_REFUSAL, deadline)
            .await?;
        let restored = self.prepare_until(&nomination.request(), deadline).await?;
        validate_joined_custody(&observation.prepared, &restored)?;
        nomination.refresh(&restored)?;
        // The record is still required at this cut. After the liability horizon
        // it can be pruned, so the later restart uses certified history instead.
        offence.applied.authenticate(&observation.chain)?;
        let reader = exact_process_roster(network, std::slice::from_ref(&self.ingress))?[0];
        let record =
            committee_equivocation::committed_record(reader, &offence.sign, deadline).await?;
        offence.penalty.verify_restored_record(record.as_ref())
    }

    async fn reject_early(&self, before: Observation, reason: &str) -> Result<Observation> {
        let request = self.withdrawal(&before)?;
        self.reject_withdrawal(before, request, reason).await
    }

    async fn reject_withdrawal(
        &self,
        before: Observation,
        request: FinalizePublicLaneUnbond,
        reason: &str,
    ) -> Result<Observation> {
        let transaction = submit_signed(&self.owner.client, request.into(), false).await?;
        let after = self.observe(self.unbond_intent()).await?;
        self.withdrawal(&after)?;
        let fee = actual_fee(
            &before,
            &after,
            &transaction,
            false,
            Some(reason),
            self.escrow.definition(),
        )?;
        assert_effects(
            &before,
            &after,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        Ok(after)
    }

    /// Check the original eight processes at the idle restart cut. Keep the
    /// administrator and probe fixed while changing only the queried endpoint.
    #[cfg(unix)]
    async fn verify_restored_custody(
        &self,
        network: &Network,
        admin: &Client,
        restored: &Observation,
        offence: &UnbondingOffence,
        nomination: &NominationExit,
    ) -> Result<()> {
        let request = nomination.request();
        let deadline = Instant::now() + WAIT;
        let policy = committee_slashing::signed_policy(self.escrow.definition());
        let escrow = restored.asset(&self.escrow)?;
        let mut peers = BTreeSet::new();
        let mut endpoints = BTreeSet::new();
        for peer in network.all_peers() {
            let client = rebind_blocking_client(admin, |builder| {
                builder.torii_url = peer.client().client().endpoint().clone();
            });
            ensure!(
                peer.is_running()
                    && peers.insert(peer.id())
                    && endpoints.insert(client.client().endpoint().clone()),
                "restored custody requires one live process and endpoint per participant"
            );
            let custody = Box::pin(committee_slashing::custody(
                &client,
                &policy,
                &self.escrow,
                &self.reserve_validator,
                deadline,
            ))
            .await
            .wrap_err_with(|| format!("restored custody read at {}", peer.id()))?;
            custody
                .verify_restored(&restored.chain, &offence.applied, escrow, &restored.supply)
                .wrap_err_with(|| format!("restored custody at {}", peer.id()))?;
            // Aggregate reserves alone cannot establish that the original
            // nominator's position was removed on every restored process.
            let bounded = client.client().with_request_deadline(deadline);
            let result = committee_read_until(deadline, async || {
                bounded.nexus().prepare_public_lane_plan(&request).await
            })
            .await?;
            verify_staking_refusal(result, "stake position not found")
                .wrap_err_with(|| format!("consumed nomination at {}", peer.id()))?;
        }
        ensure!(
            peers.len() == QualificationScenario::ActivateSevenThenReturnFour.pool_size()
                && Instant::now() < deadline,
            "incomplete or late all-process custody observation"
        );
        Ok(())
    }

    /// Re-sign the paid body after restoring every process. The rejection
    /// must burn exactly the inclusion fee and preserve both custody pools.
    #[cfg(unix)]
    async fn replay_after_restart(
        &self,
        before: &Observation,
        nomination: &NominationExit,
        consumed: &ConsumedWithdrawal,
        reason: &str,
    ) -> Result<Observation> {
        let retry = submit_signed(&self.owner.client, consumed.body.clone().into(), false).await?;
        let after = self.observe_nomination(nomination).await?;
        consumed.check_retry(retry.hash().into(), after.prepared.observed_height)?;
        let fee = actual_fee(
            before,
            &after,
            &retry,
            false,
            Some(reason),
            self.escrow.definition(),
        )?;
        assert_effects(
            before,
            &after,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        Ok(after)
    }

    /// Prove replacement, retain slashable custody, then withdraw the exact remainder.
    // The restart joins the Unix external-signer broker's original shutdown evidence.
    #[cfg(unix)]
    pub(super) async fn complete_withdrawal(
        self,
        network: &sandbox::SerializedNetwork,
        admin: &Client,
        voters: &[PeerId],
        mut progress: ProgressWindow,
        nomination: NominationExit,
        offence: &UnbondingOffence,
    ) -> Result<()> {
        // The caller verified this exact ordered roster against the return
        // preparation and checked its first certified block against the draw.
        let expected = voters.iter().cloned().collect::<BTreeSet<_>>();
        let after_replacement = self.observe(self.unbond_intent()).await?;
        ensure!(
            after_replacement.prepared.observed_height > TARGET_LAST
                && after_replacement.prepared.observed_height
                    < self.pending.liability_release_height,
            "replacement must precede the independently retained evidence horizon"
        );
        verify_equal_vote_context(
            after_replacement.chain.last().expect("authenticated tip"),
            &expected,
        )?;
        let release = self.pending.liability_release_height;
        let reason = format!(
            "unbond request remains slashable through the pre-transaction effects at block height {release}"
        );
        let observed = self
            .reject_early(after_replacement, &reason)
            .await?
            .prepared
            .observed_height;
        advance_liability_horizon(observed, release, async |checkpoint, tick| {
            let window = advance_progress_window(
                network,
                voters,
                checkpoint,
                release,
                tick,
                None,
                Instant::now() + WAIT,
            )
            .await?;
            progress.finish_liability_window(window)
        })
        .await?;
        let release_at_ms = self.pending.release_at_ms.max(nomination.release_at_ms);
        let deadline = Instant::now() + WAIT;
        let before = loop {
            let observation = committee_observation_until(
                deadline,
                self.observe_until(self.unbond_intent(), deadline),
            )
            .await??;
            if observation.prepared.observed_ledger_time_ms >= release_at_ms {
                break observation;
            }
            ensure!(
                Instant::now() < deadline,
                "finite real-time unbond release deadline elapsed"
            );
            // Wait on the actual clock, then let a paid transaction establish ledger time.
            // Neither a fabricated timestamp nor empty-block production advances release.
            committee_observation_until(deadline, sleep(Duration::from_secs(1))).await?;
            let target = observation
                .prepared
                .observed_height
                .checked_add(1)
                .ok_or_else(|| eyre!("unbond release height overflow"))?;
            advance_progress_window(network, voters, target, target, 0, None, deadline).await?;
        };
        // Retain the original returning operator through the restart. Recheck
        // the same bond before payment, at payment and after the self exit.
        ensure!(
            network
                .committee_validators()
                .iter()
                .any(|peer| peer.is_running()
                    && peer.account_id() == nomination.withdrawal.validator
                    && voters.contains(&peer.id())),
            "nominee is not a returning voter with a running process"
        );
        self.assert_bond_refused_until(
            &nomination.bond.operation,
            CAPACITY_REFUSAL,
            Instant::now() + WAIT,
        )
        .await?;
        let (before, paid_nomination) = self.withdraw_nomination(&nomination, before).await?;
        // Every hold is now over. Keep the new amount, expiry and accounts
        // correct so that only the superseded lot commitment can reject.
        let mut obsolete = self.withdrawal(&before)?;
        let PublicLaneMonetaryPreconditionV1::Unbond(binding) =
            &mut obsolete.monetary_plan.precondition
        else {
            return Err(eyre!("withdrawal lacks the pending lot commitment"));
        };
        ensure!(
            binding.request_hash != offence.pre_slash_commitment,
            "the slash did not change the retained lot commitment"
        );
        binding.request_hash = offence.pre_slash_commitment;
        let before = Box::pin(self.reject_withdrawal(
            before,
            obsolete,
            "staking monetary plan does not match its exact current transfer and custody state",
        ))
        .await?;
        let body = self.withdrawal(&before)?;
        let transaction = submit_signed(&self.owner.client, body.clone().into(), true).await?;
        let after = self.observe_nomination(&nomination).await?;
        let fee = actual_fee(
            &before,
            &after,
            &transaction,
            true,
            None,
            self.escrow.definition(),
        )?;
        assert_effects(
            &before,
            &after,
            &self.escrow,
            &self.destination,
            &self.pending.amount,
            &self.pending.amount,
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        let replay = submit_signed(&self.owner.client, body.clone().into(), false).await?;
        ensure!(
            replay.hash() != transaction.hash(),
            "withdrawal replay must be a new signed transaction carrying the exact consumed plan"
        );
        let after_replay = self.observe_nomination(&nomination).await?;
        let replay_fee = actual_fee(
            &after,
            &after_replay,
            &replay,
            false,
            Some("validator has no retained positive stake custody"),
            self.escrow.definition(),
        )?;
        assert_effects(
            &after,
            &after_replay,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &replay_fee,
        )?;
        // Restore actual daemon State/Kura on every original process after the
        // withdrawal and its first rejected replay, then prove the consumed plan
        // cannot move the same bond again. No successor traffic hides replay drift.
        shutdown_all_cleanly(network).await?;
        network.start_all().await?;
        network
            .ensure_blocks(after_replay.prepared.observed_height)
            .await?;
        let restored = self.observe_nomination(&nomination).await?;
        ensure!(
            same_observed_tip(&after_replay.prepared, &restored.prepared),
            "all-seat restart changed the original withdrawal tip without paid traffic"
        );
        assert_effects(
            &after_replay,
            &restored,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &Quantity::zero(),
        )?;
        Box::pin(self.verify_restored_custody(network, admin, &restored, offence, &nomination))
            .await?;
        let paid_self = ConsumedWithdrawal {
            body,
            paid: transaction.hash().into(),
            rejected: replay.hash().into(),
        };
        let after_self = Box::pin(self.replay_after_restart(
            &restored,
            &nomination,
            &paid_self,
            "validator has no retained positive stake custody",
        ))
        .await?;
        let after_restarted_replay = Box::pin(self.replay_after_restart(
            &after_self,
            &nomination,
            &paid_nomination,
            "stake position not found",
        ))
        .await?;
        let successor = submit_signed(
            &self.owner.client,
            Log::new(
                Level::INFO,
                "paid progress after full bond withdrawal and all-seat restart".to_owned(),
            )
            .into(),
            true,
        )
        .await?;
        let after_successor = self.observe_nomination(&nomination).await?;
        let fee = actual_fee(
            &after_restarted_replay,
            &after_successor,
            &successor,
            true,
            None,
            self.escrow.definition(),
        )?;
        assert_effects(
            &after_restarted_replay,
            &after_successor,
            &self.escrow,
            &self.destination,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &self.owner.account,
            &fee,
        )?;
        // Audit the whole retained prefix again after pruning, replay and
        // restart. A second admission, slash or applied marker is a failure.
        let slashed = offence.penalty.verify_history(
            &after_successor.chain,
            &offence.sign,
            &self.owner.account,
            &committee_slashing::signed_policy(self.escrow.definition()),
            self.bonded,
        )?;
        ensure!(
            self.pending.amount.checked_add(&slashed)? == Quantity::from(self.bonded),
            "withdrawal and original slash do not reconcile to the entire self-bond"
        );
        committee_slashing::assert_no_reward_entitlement(&self.owner.client, &self.owner.account)
            .await?;
        // The return and subsequent retention decisions all need their own
        // paid first successor in the same final certified prefix.
        for height in (TARGET_LAST..release).step_by(usize::try_from(EPOCH)?) {
            let cutoff = after_successor
                .chain
                .iter()
                .find(|block| block.height() == height)
                .ok_or_else(|| eyre!("missing liability boundary at height {height}"))?;
            verify_paid_successor(
                &after_successor.chain,
                cutoff,
                self.escrow.definition(),
                progress.paid_input(height + 1)?,
            )?;
        }
        for block in after_successor
            .chain
            .iter()
            .filter(|block| block.height() > TARGET_LAST)
        {
            verify_equal_vote_context(block, &expected)?;
            ensure!(
                block
                    .commitment()
                    .schedule
                    .current
                    .authorization
                    .authority_generation
                    == 2,
                "custody-release progress must retain the authenticated four-seat generation"
            );
        }
        Ok(())
    }
}

/// Quote and sign a fresh transaction; callers authenticate its exact execution output.
pub async fn submit_signed(
    client: &Client,
    instruction: InstructionBox,
    applied: bool,
) -> Result<SignedTransaction> {
    let deadline = Instant::now() + WAIT;
    committee_status::submit_async_until(client.client().clone(), deadline, |bounded| async move {
        let account = bounded.account_client()?;
        let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
            vec![instruction],
            FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        ))?;
        let quote = committee_status::quote_fees_until(&account, &payload, deadline).await?;
        ensure!(
            payload
                .fee_payment
                .has_same_payer_and_gas_bound(&quote.intent),
            "fee quote changed the selected monetary-plan signer"
        );
        payload.fee_payment = quote.intent;
        let transaction = account.sign_transaction(payload)?;
        let result = account.submit_transaction_and_wait(&transaction).await;
        if applied {
            result.wrap_err("signed monetary transaction failed")?;
            bounded
                .wait_until_transaction_applied_local(
                    transaction.hash(),
                    iroha::client::TransactionWaitOptions {
                        timeout: deadline.saturating_duration_since(Instant::now()),
                        poll_interval: POLL,
                    },
                )
                .await?;
        } else {
            let error = result
                .err()
                .ok_or_else(|| eyre!("rejected monetary operation unexpectedly applied"))?;
            let Some(failure) = error.chain().find_map(|cause| {
                cause.downcast_ref::<iroha::client::TransactionFinalityFailure>()
            }) else {
                return Err(error)
                    .wrap_err("signed monetary rejection lacks exact global State completion");
            };
            if failure.response().status.kind != "Rejected" {
                return Err(error)
                    .wrap_err("signed monetary operation did not reach State Rejected");
            }
            committee_status::observe_rejected_until(
                bounded,
                transaction.hash(),
                failure,
                deadline,
            )
            .await?;
        }
        // Local status is only a readback fence. Exact rejected Network output, fee and
        // monetary effects still come from the independently authenticated native chain.
        Ok(transaction)
    })
    .await
}

fn require_only_accounted_input(
    expected: Hash,
    mut inputs: impl Iterator<Item = Hash>,
) -> Result<()> {
    ensure!(
        inputs.next() == Some(expected) && inputs.next().is_none(),
        "accounting interval must contain exactly the signed monetary input and no unrelated transactions"
    );
    Ok(())
}

fn actual_fee(
    before: &Observation,
    after: &Observation,
    transaction: &SignedTransaction,
    applied: bool,
    rejection: Option<&str>,
    xor: &AssetDefinitionId,
) -> Result<Quantity> {
    ensure!(
        applied == rejection.is_none(),
        "only rejected monetary work must identify its exact executed business failure"
    );
    let start = before.prepared.observed_height;
    let end = after.prepared.observed_height;
    ensure!(
        start < end
            && after.chain.iter().any(|block| block.height() == start
                && Hash::from(block.block_hash()) == before.prepared.observed_block_hash)
            && after.chain.last().is_some_and(|block| block.height() == end
                && Hash::from(block.block_hash()) == after.prepared.observed_block_hash),
        "accounting observations must bound one independently authenticated finality interval"
    );
    require_only_accounted_input(
        Hash::from(transaction.hash_as_entrypoint()),
        after
            .chain
            .iter()
            .filter(|block| block.height() > start)
            .flat_map(|block| block.block().network_entrypoints())
            .map(|input| Hash::from(input.hash())),
    )?;
    for block in after.chain.iter().filter(|block| block.height() > start) {
        for index in 0..block.block().network_entrypoint_count() {
            let Some(entry @ TransactionEntrypoint::External(input)) =
                block.block().network_entrypoint_at(index)
            else {
                continue;
            };
            if input.hash() != transaction.hash() {
                continue;
            }
            ensure!(
                input == transaction,
                "finalized monetary input differs from the signed transaction"
            );
            let (_, output) = block
                .block()
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| eyre!("monetary input lost its explicit Network output"))?;
            ensure!(
                matches_paid_outcome(&output.result, rejection),
                "authenticated monetary outcome differs from expectation"
            );
            // Every interval here contains authored, separately funded work. The
            // exact business-error check above excludes admission and fee-charge
            // failures: successful work and these business rejections both settle
            // their original Nexus fee basis through the canonical fee overlay.
            let fee = committee_slashing::paid_burn(
                entry,
                output.result.nexus_fee_receipt(),
                block.height(),
                xor,
            )?;
            return Ok(fee.clone());
        }
    }
    Err(eyre!(
        "signed monetary transaction has no authenticated execution output"
    ))
}

/// Bind one signed payment to the original preparation and pending entitlement.
/// A replay must match that same entitlement, including the original beneficiary
/// after recovery. Finality, outcome and fee are checked separately by `actual_fee`.
fn signed_reward_claim<'a>(
    original: &PublicLanePreparationV1,
    pending: &PublicLanePendingReward,
    transaction: &'a SignedTransaction,
) -> Result<&'a PublicLaneFeeRewardClaimV1> {
    transaction.verify_signature()?;
    let Executable::Instructions(instructions) = transaction.instructions() else {
        return Err(eyre!("expected a direct signed reward claim"));
    };
    let [instruction] = instructions.as_ref() else {
        return Err(eyre!(
            "claim transaction must contain exactly one instruction"
        ));
    };
    let claim = instruction
        .as_any()
        .downcast_ref::<ClaimPublicLaneRewards>()
        .ok_or_else(|| eyre!("expected a signed reward claim instruction"))?;
    let PublicLanePreparedPlanV1::Claim(plan) = &original.plan else {
        return Err(eyre!("expected a prepared reward claim"));
    };
    ensure!(
        transaction.network_id() == Some(&original.network_id)
            && transaction.authority() == &pending.account
            && claim.account == pending.account
            && claim.lane_id == pending.lane_id
            && claim.claim_plan == *plan
            && original.request.lane_id == pending.lane_id
            && matches!(&original.request.operation,
                PublicLanePreparationOperationV1::ClaimRewards(intent) if intent.recipient == pending.account)
            && plan.network_scope == PublicLaneMonetaryScopeV1::Network(original.network_id)
            && original.observed_height.checked_add(1) == Some(original.assumed_execution_height)
            && original.request.valid_for_blocks > 0
            && original
                .observed_height
                .checked_add(original.request.valid_for_blocks)
                == Some(plan.valid_until_height)
            && plan.has_canonical_shape(&pending.account),
        "signed reward claim differs from the prepared network, expiry or recipient"
    );
    let payment = &claim.claim_plan.fee_claim;
    ensure!(
        pending.claimable
            && payment.source_asset == pending.asset
            && payment.source_asset.definition() == &original.xor_asset_definition_id
            && payment.amount == pending.amount
            && payment.lifecycle_seal == pending.lifecycle_seal
            && payment.beneficiary_id == pending.beneficiary_id
            && payment.beneficiary_revision == pending.beneficiary_revision
            && payment.expected_claim_sequence == pending.expected_claim_sequence,
        "signed reward payment differs from the funded pending entitlement"
    );
    let source = original
        .balances
        .iter()
        .find(|row| row.asset == payment.source_asset)
        .ok_or_else(|| eyre!("prepared reward omitted its exact funding asset"))?;
    ensure!(
        source.rewards_reserved >= payment.amount
            && source.balance
                >= source
                    .stake_reserved
                    .checked_add(&source.rewards_reserved)?,
        "prepared reward is not covered by additive stake and reward reserves"
    );
    Ok(payment)
}

#[allow(clippy::too_many_arguments)]
fn assert_effects(
    before: &Observation,
    after: &Observation,
    escrow: &AssetId,
    recipient: &AssetId,
    paid: &Quantity,
    released_stake: &Quantity,
    released_reward: &Quantity,
    fee_payer: &AccountId,
    fee: &Quantity,
) -> Result<()> {
    let source_before = before.asset(escrow)?;
    let source_after = after.asset(escrow)?;
    let recipient_before = before.asset(recipient)?;
    let recipient_after = after.asset(recipient)?;
    let source_fee = if escrow.account() == fee_payer {
        fee.clone()
    } else {
        Quantity::zero()
    };
    let recipient_fee = if recipient.account() == fee_payer {
        fee.clone()
    } else {
        Quantity::zero()
    };
    ensure!(
        source_before
            .balance
            .checked_sub(paid)?
            .checked_sub(&source_fee)?
            == source_after.balance
            && recipient_before
                .balance
                .checked_add(paid)?
                .checked_sub(&recipient_fee)?
                == recipient_after.balance
            && source_before.stake_reserved.checked_sub(released_stake)?
                == source_after.stake_reserved
            && source_before
                .rewards_reserved
                .checked_sub(released_reward)?
                == source_after.rewards_reserved
            && recipient_before.stake_reserved == recipient_after.stake_reserved
            && recipient_before.rewards_reserved == recipient_after.rewards_reserved
            && before.supply.checked_sub(fee)? == after.supply,
        "actual XOR movement, additive reserves or supply differ from principal/reward plus separate settled fees"
    );
    for row in before
        .assets()
        .filter(|row| &row.asset != escrow && &row.asset != recipient)
    {
        let current = after.asset(&row.asset)?;
        let settled_fee = if row.asset.account() == fee_payer {
            fee.clone()
        } else {
            Quantity::zero()
        };
        ensure!(
            row.balance.checked_sub(&settled_fee)? == current.balance
                && row.stake_reserved == current.stake_reserved
                && row.rewards_reserved == current.rewards_reserved,
            "paid monetary work changed unrelated treasury or stake custody"
        );
    }
    ensure!(
        after.assets().all(|row| before.asset(&row.asset).is_ok()),
        "paid monetary observation changed its exact custody asset set"
    );
    Ok(())
}

/// Schedule a full-bond withdrawal and preserve its authenticated committee liability.
pub async fn schedule_retained_withdrawal(
    network: &sandbox::SerializedNetwork,
    admin: &Client,
    owner: &Operator,
    genesis_validator: bool,
    reserve_validator: &Operator,
    return_preparation: &ValidatorCommitteePreparationV1,
    signed_genesis_hash: HashOf<iroha::data_model::block::BlockHeader>,
) -> Result<WithdrawalLifecycle> {
    let ingress = exact_process_roster(
        network,
        &[return_preparation.committee[0].validator.clone()],
    )?[0];
    let mut owner = owner.clone();
    owner.client = rebind_blocking_client(&owner.client, |builder| {
        builder.torii_url = ingress.client().client().endpoint().clone();
        builder.transaction_status_timeout = WAIT;
    });
    let admin = rebind_blocking_client(admin, |builder| {
        builder.torii_url = ingress.client().client().endpoint().clone();
    });
    let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
    let escrow = validator_xor_escrow(&network.genesis(), &xor)?;
    ensure!(
        network.genesis().0.hash() == signed_genesis_hash,
        "reward custody must come from the original retained signed genesis"
    );
    let fee_sink =
        iroha_genesis::signed_genesis_root_fee_policy(&network.genesis().0)?.fee_sink_account_id;
    ensure!(
        fee_sink == *ALICE_ID,
        "the paid reward administrator must own the original signed fee sink"
    );
    let reward_treasury =
        reward_treasury_from_signed_genesis(&network.genesis(), &xor, &fee_sink, &escrow)?;
    ensure!(
        reserve_validator.account != owner.account
            && return_preparation
                .committee
                .iter()
                .any(|seat| seat.validator == reserve_validator.peer),
        "the treasury probe requires a distinct retained validator"
    );
    let parameters = read_on_dedicated_thread({
        let admin = admin.clone();
        move || Ok(admin.client().query_single(FindParameters)?)
    })
    .await
    .wrap_err("signed staking policy worker failed")?;
    let npos = SumeragiNposParameters::from_custom_parameter(
        parameters
            .custom()
            .get(&SumeragiNposParameters::parameter_id())
            .ok_or_else(|| eyre!("signed NPoS policy missing"))?,
    )?
    .ok_or_else(|| eyre!("signed NPoS policy invalid"))?;
    ensure!(
        npos.evidence_horizon_blocks == EPOCH * 2 && npos.slashing_delay_blocks == SLASHING_DELAY,
        "withdrawal must use the signed evidence and slashing horizons"
    );
    let nominal_epoch_ms = EPOCH
        .checked_mul(parameters.sumeragi().block_cadence_ms().get())
        .ok_or_else(|| eyre!("nominal epoch duration overflow"))?;
    let bonded: u64 = if genesis_validator { 1_000 } else { 2_000 };
    let pending = PublicLaneUnbonding {
        request_id: Hash::new_from_chunks(&[
            b"iroha:real-xor-withdrawal:v1",
            &norito::encode_canonical(&owner.account)?,
        ]),
        lots: [(
            if genesis_validator { 1 } else { TARGET_FIRST },
            bonded.into(),
        )]
        .into(),
        amount: bonded.into(),
        release_at_ms: finite_release_deadline(nominal_epoch_ms)?,
        slashable_through_height: return_preparation.last_height,
        liability_release_height: return_preparation
            .last_height
            .checked_add(npos.evidence_horizon_blocks)
            .and_then(|height| height.checked_add(npos.slashing_delay_blocks))
            .ok_or_else(|| eyre!("unbond liability horizon overflow"))?,
    };
    let history = Arc::new(committee_staking_history::RetainedHistory::new(
        network.chain_id(),
        network.network_id(),
        signed_genesis_hash,
        iroha_genesis::signed_genesis_consensus_metadata(&network.genesis().0)?
            .sumeragi_context
            .root_scope,
    )?);
    let mut lifecycle = WithdrawalLifecycle {
        destination: AssetId::with_scope(xor, owner.account.clone(), *escrow.scope()),
        owner,
        ingress: ingress.id(),
        escrow,
        reward_treasury,
        reserve_validator: reserve_validator.account.clone(),
        pending,
        bonded,
        nominal_epoch_ms,
        network_id: network.network_id(),
        retained_stake: Quantity::zero(),
        history,
    };
    lifecycle
        .assert_bond_refused_until(
            &PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: lifecycle.owner.account.clone(),
                staker: lifecycle.owner.account.clone(),
                amount: 1_u64.into(),
            }),
            "validator status does not accept new stake",
            Instant::now() + WAIT,
        )
        .await?;
    let before_schedule = lifecycle
        .observe(PublicLanePreparationOperationV1::Bond(
            PublicLanePrepareBondV1 {
                validator: lifecycle.reserve_validator.clone(),
                staker: lifecycle.owner.account.clone(),
                amount: 1_u64.into(),
            },
        ))
        .await?;
    lifecycle.pending.release_at_ms = finite_release_deadline(nominal_epoch_ms)?;
    let scheduled = submit_signed(
        &lifecycle.owner.client,
        SchedulePublicLaneUnbond {
            lane_id: LaneId::SINGLE,
            validator: lifecycle.owner.account.clone(),
            staker: lifecycle.owner.account.clone(),
            request_id: lifecycle.pending.request_id,
            amount: lifecycle.pending.amount.clone(),
            release_at_ms: lifecycle.pending.release_at_ms,
        }
        .into(),
        true,
    )
    .await?;
    let before_reward = lifecycle.observe(lifecycle.unbond_intent()).await?;
    let schedule_fee = actual_fee(
        &before_schedule,
        &before_reward,
        &scheduled,
        true,
        None,
        lifecycle.escrow.definition(),
    )?;
    assert_effects(
        &before_schedule,
        &before_reward,
        &lifecycle.escrow,
        &lifecycle.destination,
        &Quantity::zero(),
        &Quantity::zero(),
        &Quantity::zero(),
        &lifecycle.owner.account,
        &schedule_fee,
    )?;
    lifecycle.withdrawal(&before_reward)?;
    lifecycle.retained_stake = before_reward
        .asset(&lifecycle.escrow)?
        .stake_reserved
        .clone();
    ensure!(
        before_reward.prepared.observed_height < TARGET_LAST,
        "unbond scheduling missed the seven-seat tenure"
    );
    // Principal custody only: a reward exists solely as funded conversion of collected
    // retail fees, which a fresh network cannot have (thirty days of enactment notice, a
    // Honiara month boundary and a closed earning month). The slash phase asserts that no
    // claim can be prepared; positive rewards are qualified on an aged network.
    lifecycle
        .reject_early(before_reward, COMMITTEE_HOLD)
        .await?;
    Ok(lifecycle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn liability_horizon_preserves_bounded_paid_progress_across_epoch_windows() -> Result<()>
    {
        // Case 4 rejected the early withdrawal at H194. A four-second cadence
        // exhausts one WAIT before H385, while each complete epoch fits.
        let mut applied = 194;
        let release = 385;
        let mut windows = Vec::new();
        let mut signed = Vec::new();
        let mut progress = ProgressWindow::default();
        let mut originals = BTreeMap::new();
        let returned = signed_progress_fixture(193)?;
        originals.insert(193, returned.clone());
        progress.record_submission(193, returned)?;
        advance_liability_horizon(applied, release, async |checkpoint, tick| {
            let steps = checkpoint - applied;
            ensure!(
                Duration::from_secs(4 * steps) < WAIT,
                "one window exhausted WAIT"
            );
            windows.push((checkpoint, tick));
            let mut window = ProgressWindow {
                next_tick: tick,
                ..ProgressWindow::default()
            };
            for i in 0..steps {
                let height = applied + i + 1;
                signed.push((height, window.next_tick));
                if [257, 321, 385].contains(&height) || height == checkpoint {
                    let tx = signed_progress_fixture(height.try_into()?)?;
                    originals.insert(height, tx.clone());
                    window.record_submission(height, tx)?;
                }
                window.next_tick += 1;
            }
            applied = checkpoint;
            progress.finish_liability_window(window)
        })
        .await?;
        assert_eq!(windows, [(258, 0), (322, 64), (385, 128)]);
        assert_eq!(signed, (195..=release).zip(0..).collect::<Vec<_>>());
        for height in [193, 257, 321, 385] {
            assert!(progress.paid_input(height)? == originals[&height].as_ref());
        }
        assert!(progress.paid_input(258).is_err());
        assert!(progress.paid_input(322).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn liability_horizon_stops_on_failure_and_refuses_invalid_ranges() -> Result<()> {
        let mut attempted = Vec::new();
        let error = advance_liability_horizon(194, 385, async |checkpoint, tick| {
            attempted.push((checkpoint, tick));
            ensure!(checkpoint < 322, "unresolved transaction");
            Ok(tick + EPOCH)
        })
        .await
        .expect_err("a stalled window must not start another deadline");
        assert_eq!(error.to_string(), "unresolved transaction");
        assert_eq!(attempted, [(258, 0), (322, 64)]);
        for (from, release) in [(194, 193), (194, MAX_QUALIFICATION_HEIGHT + 1)] {
            assert!(
                advance_liability_horizon(from, release, async |_, _| unreachable!())
                    .await
                    .is_err()
            );
        }
        advance_liability_horizon(385, 385, async |_, _| unreachable!()).await?;
        Ok(())
    }
    use iroha_test_samples::BOB_ID;

    fn observation(
        source: u64,
        recipient: u64,
        stake: u64,
        reward: u64,
        supply: u64,
    ) -> Observation {
        let xor: AssetDefinitionId = TAIRA_XOR.parse().expect("canonical real XOR");
        let escrow = AssetId::new(xor.clone(), ALICE_ID.clone());
        let destination = AssetId::new(xor.clone(), BOB_ID.clone());
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::FinalizeUnbond(
                PublicLanePrepareUnbondV1 {
                    validator: ALICE_ID.clone(),
                    staker: BOB_ID.clone(),
                    request_id: Hash::new(b"retained nomination"),
                },
            ),
        };
        let hash = Hash::new(b"accounting helper observation; not network qualification");
        let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(hash));
        Observation {
            prepared: PublicLanePreparationV1 {
                request,
                network_id,
                observed_height: 1,
                observed_block_hash: hash,
                observed_ledger_time_ms: 1,
                assumed_execution_height: 2,
                xor_asset_definition_id: xor,
                plan: PublicLanePreparedPlanV1::Monetary(PublicLaneMonetaryPlanV1 {
                    network_scope: PublicLaneMonetaryScopeV1::Network(network_id),
                    valid_until_height: EPOCH,
                    source_asset: escrow.clone(),
                    destination_asset: destination.clone(),
                    amount: 1_u64.into(),
                    precondition: PublicLaneMonetaryPreconditionV1::Unbond(
                        iroha::data_model::nexus::PublicLaneMonetaryUnbondV1 {
                            activation_height: 1,
                            request_hash: hash,
                        },
                    ),
                }),
                balances: vec![
                    PublicLanePreparationBalanceV1 {
                        asset: escrow,
                        balance: source.into(),
                        stake_reserved: stake.into(),
                        rewards_reserved: reward.into(),
                    },
                    PublicLanePreparationBalanceV1 {
                        asset: destination,
                        balance: recipient.into(),
                        stake_reserved: Quantity::zero(),
                        rewards_reserved: Quantity::zero(),
                    },
                ],
            },
            chain: Vec::new(),
            supply: supply.into(),
            auxiliary: None,
        }
    }

    #[test]
    fn supply_observation_retries_a_changed_height_or_finalized_hash() {
        let observed = observation(1_000, 100, 800, 25, 1_100).prepared;
        assert!(same_observed_tip(&observed, &observed));
        let mut advanced = observed.clone();
        advanced.observed_height += 1;
        assert!(!same_observed_tip(&observed, &advanced));
        let mut replaced = observed.clone();
        replaced.observed_block_hash = Hash::new(b"different finalized tip");
        assert!(!same_observed_tip(&observed, &replaced));
    }

    #[cfg(unix)]
    fn nomination_peer(seed: u8) -> PeerId {
        PeerId::new(
            KeyPair::from_seed(vec![seed; 32], iroha::crypto::Algorithm::BlsNormal)
                .public_key()
                .clone(),
        )
    }

    #[cfg(unix)]
    fn nomination_exit(original: &PublicLaneMonetaryPlanV1) -> NominationExit {
        NominationExit {
            bond: PublicLanePreparationRequestV1 {
                lane_id: LaneId::SINGLE,
                valid_for_blocks: EPOCH,
                operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                    validator: ALICE_ID.clone(),
                    staker: BOB_ID.clone(),
                    amount: original.amount.clone(),
                }),
            },
            bond_plan: PublicLaneMonetaryPlanV1 {
                source_asset: original.destination_asset.clone(),
                destination_asset: original.source_asset.clone(),
                precondition: PublicLaneMonetaryPreconditionV1::Bond(
                    iroha::data_model::nexus::PublicLaneMonetaryBondV1 {
                        activation_height: TARGET_FIRST,
                        peer_id: nomination_peer(1),
                    },
                ),
                ..original.clone()
            },
            withdrawal: FinalizePublicLaneUnbond {
                lane_id: LaneId::SINGLE,
                validator: ALICE_ID.clone(),
                staker: BOB_ID.clone(),
                request_id: Hash::new(b"retained nomination"),
                monetary_plan: original.clone(),
            },
            release_at_ms: 1,
        }
    }

    #[cfg(unix)]
    #[test]
    fn repeat_nomination_preserves_original_peer_activation_and_custody() -> Result<()> {
        let mut repeated = observation(1_000, 100, 800, 25, 1_100).prepared;
        let PublicLanePreparedPlanV1::Monetary(original) = &repeated.plan else {
            unreachable!()
        };
        let exit = nomination_exit(original);
        repeated.request = exit.bond.clone();
        repeated.observed_height = TARGET_LAST + EPOCH;
        repeated.assumed_execution_height = repeated.observed_height + 1;
        let check = |prepared: &PublicLanePreparationV1| {
            NominationExit::refreshed_plan(prepared, &exit.bond, &exit.bond_plan)
        };
        let mut fresh = exit.bond_plan.clone();
        repeated.plan = PublicLanePreparedPlanV1::Monetary(fresh.clone());
        assert!(check(&repeated).is_err(), "stale bond expiry");
        fresh.valid_until_height = repeated.observed_height + EPOCH;
        repeated.plan = PublicLanePreparedPlanV1::Monetary(fresh.clone());
        assert_eq!(check(&repeated)?, fresh);
        for change in 0..4 {
            let mut changed = fresh.clone();
            let PublicLaneMonetaryPreconditionV1::Bond(binding) = &mut changed.precondition else {
                unreachable!()
            };
            match change {
                0 => binding.peer_id = nomination_peer(2),
                1 => binding.activation_height += 1,
                2 => changed.amount = 2_u64.into(),
                _ => changed.destination_asset = changed.source_asset.clone(),
            }
            repeated.plan = PublicLanePreparedPlanV1::Monetary(changed);
            assert!(check(&repeated).is_err(), "changed bond field {change}");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn restarted_withdrawal_requires_a_fresh_transaction_before_plan_expiry() -> Result<()> {
        let PublicLanePreparedPlanV1::Monetary(plan) =
            observation(1_000, 100, 800, 25, 1_100).prepared.plan
        else {
            unreachable!()
        };
        let mut consumed = ConsumedWithdrawal {
            body: nomination_exit(&plan).withdrawal,
            paid: Hash::new(b"paid"),
            rejected: Hash::new(b"first retry"),
        };
        let fresh = Hash::new(b"second retry");
        let expiry = consumed.body.monetary_plan.valid_until_height;
        consumed.check_retry(fresh, expiry)?;
        assert!(consumed.check_retry(fresh, expiry + 1).is_err());
        assert!(consumed.check_retry(consumed.paid, expiry).is_err());
        assert!(consumed.check_retry(consumed.rejected, expiry).is_err());
        consumed.rejected = consumed.paid;
        assert!(consumed.check_retry(fresh, expiry).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn restart_preserves_the_nomination_request_and_refreshes_only_expiry() -> Result<()> {
        let mut restored = observation(1_000, 100, 800, 25, 1_100).prepared;
        let PublicLanePreparedPlanV1::Monetary(original) = restored.plan.clone() else {
            unreachable!()
        };
        let exit = nomination_exit(&original);
        restored.request = exit.request();
        assert!(exit.refresh(&restored).is_err(), "stale expiry");
        let mut updated = original;
        updated.valid_until_height = restored.observed_height + EPOCH;
        restored.plan = PublicLanePreparedPlanV1::Monetary(updated.clone());
        assert_eq!(exit.refresh(&restored)?.monetary_plan, updated);

        let mut changed = restored.clone();
        let PublicLanePreparationOperationV1::FinalizeUnbond(request) =
            &mut changed.request.operation
        else {
            unreachable!()
        };
        request.request_id = Hash::new(b"another request");
        assert!(exit.refresh(&changed).is_err());
        let PublicLaneMonetaryPreconditionV1::Unbond(binding) = &mut updated.precondition else {
            unreachable!()
        };
        binding.request_hash = Hash::new(b"different lot commitment");
        restored.plan = PublicLanePreparedPlanV1::Monetary(updated);
        assert!(exit.refresh(&restored).is_err());
        Ok(())
    }

    #[test]
    fn accounting_interval_rejects_missing_repeated_and_unrelated_paid_inputs() -> Result<()> {
        let expected = Hash::new(b"exact signed withdrawal");
        let progress = Hash::new(b"unrelated paid progress input");
        require_only_accounted_input(expected, [expected].into_iter())?;
        for inputs in [
            vec![],
            vec![progress],
            vec![expected, expected],
            vec![progress, expected],
            vec![expected, progress],
        ] {
            assert!(require_only_accounted_input(expected, inputs.into_iter()).is_err());
        }
        Ok(())
    }

    #[test]
    fn nomination_requires_signed_capacity_and_exact_separate_burn() -> Result<()> {
        use iroha::data_model::nexus::DelegationContract;
        let terms = DelegationContract::read(&nomination_terms()?)
            .map_err(|error| eyre!(error))?
            .unwrap();
        assert_eq!(terms.commission_bps, 100);
        assert_eq!(terms.limit_xor_minor, Some(1_000_000_000));
        assert!(terms.covers(&1_u64.into()));
        assert!(!terms.covers(&"1.000000001".parse()?));
        let before = observation(1_000, 100, 800, 25, 1_100);
        let check = |after: Observation| {
            assert_nomination_deposit(
                &before,
                &after,
                &before.prepared.balances[0].asset,
                &before.prepared.balances[1].asset,
                &1_u64.into(),
                &2_u64.into(),
            )
        };
        check(observation(1_001, 97, 801, 25, 1_098))?;
        for changed in [
            observation(1_001, 97, 800, 25, 1_098),
            observation(1_001, 97, 801, 24, 1_098),
            observation(1_001, 99, 801, 25, 1_098),
            observation(1_001, 97, 801, 25, 1_100),
        ] {
            assert!(check(changed).is_err());
        }
        Ok(())
    }

    #[test]
    fn real_xor_accounting_separates_fees_principal_and_reward_reserves() -> Result<()> {
        let before = observation(1_000, 100, 800, 25, 1_100);
        let after_reward = observation(975, 123, 800, 0, 1_098);
        let escrow = &before.prepared.balances[0].asset;
        let recipient = &before.prepared.balances[1].asset;
        let after_schedule = observation(1_000, 98, 800, 25, 1_098);
        assert_effects(
            &before,
            &after_schedule,
            escrow,
            recipient,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &BOB_ID,
            &2_u64.into(),
        )?;
        assert_effects(
            &before,
            &after_reward,
            escrow,
            recipient,
            &25_u64.into(),
            &Quantity::zero(),
            &25_u64.into(),
            &BOB_ID,
            &2_u64.into(),
        )?;
        let after_withdrawal = observation(800, 298, 600, 25, 1_098);
        assert_effects(
            &before,
            &after_withdrawal,
            escrow,
            recipient,
            &200_u64.into(),
            &200_u64.into(),
            &Quantity::zero(),
            &BOB_ID,
            &2_u64.into(),
        )?;
        for incorrect in [
            observation(975, 125, 800, 0, 1_098), // fee disguised as free principal
            observation(975, 123, 775, 0, 1_098), // reward consumes bonded custody
            observation(975, 123, 800, 0, 1_100), // fee receipt without real supply burn
        ] {
            assert!(
                assert_effects(
                    &before,
                    &incorrect,
                    escrow,
                    recipient,
                    &25_u64.into(),
                    &Quantity::zero(),
                    &25_u64.into(),
                    &BOB_ID,
                    &2_u64.into()
                )
                .is_err()
            );
        }
        for reserve in [true, false] {
            let mut changed_recipient = observation(975, 123, 800, 0, 1_098);
            if reserve {
                changed_recipient.prepared.balances[1].stake_reserved = 1_u64.into();
            } else {
                changed_recipient.prepared.balances[1].rewards_reserved = 1_u64.into();
            }
            assert!(
                assert_effects(
                    &before,
                    &changed_recipient,
                    escrow,
                    recipient,
                    &25_u64.into(),
                    &Quantity::zero(),
                    &25_u64.into(),
                    &BOB_ID,
                    &2_u64.into(),
                )
                .is_err(),
                "reward payment cannot create unrelated recipient reservations"
            );
        }
        Ok(())
    }

    #[test]
    fn rejected_withdrawal_accounting_preserves_all_custody() -> Result<()> {
        let before = observation(1_000, 100, 800, 25, 1_100);
        let unchanged = observation(1_000, 100, 800, 25, 1_100);
        let escrow = &before.prepared.balances[0].asset;
        let recipient = &before.prepared.balances[1].asset;
        assert_effects(
            &before,
            &unchanged,
            escrow,
            recipient,
            &Quantity::zero(),
            &Quantity::zero(),
            &Quantity::zero(),
            &BOB_ID,
            &Quantity::zero(),
        )?;
        let lost_pending_principal = observation(1_000, 100, 600, 25, 1_100);
        assert!(
            assert_effects(
                &before,
                &lost_pending_principal,
                escrow,
                recipient,
                &Quantity::zero(),
                &Quantity::zero(),
                &Quantity::zero(),
                &BOB_ID,
                &Quantity::zero()
            )
            .is_err()
        );
        Ok(())
    }

    fn distinct_custody_observation(
        treasury: u64,
        escrow: u64,
        recipient: u64,
        stake: u64,
        reward: u64,
        supply: u64,
    ) -> Observation {
        let mut observed = observation(treasury, recipient, 0, reward, supply);
        let xor = observed.prepared.xor_asset_definition_id.clone();
        let escrow_account = AccountId::new(
            KeyPair::from_seed(
                b"committee-staking-distinct-escrow-control".to_vec(),
                iroha::crypto::Algorithm::Ed25519,
            )
            .public_key()
            .clone(),
        );
        observed
            .prepared
            .balances
            .push(PublicLanePreparationBalanceV1 {
                asset: AssetId::new(xor, escrow_account),
                balance: escrow.into(),
                stake_reserved: stake.into(),
                rewards_reserved: Quantity::zero(),
            });
        observed
    }

    #[test]
    fn reward_treasury_requires_exact_separate_xor_custody() -> Result<()> {
        let observed = distinct_custody_observation(1_000, 900, 100, 800, 0, 2_000);
        let treasury = &observed.prepared.balances[0].asset;
        let escrow = &observed.prepared.balances[2].asset;
        let xor = &observed.prepared.xor_asset_definition_id;
        validate_treasury_custody(escrow, treasury, &ALICE_ID, xor)?;
        assert!(validate_treasury_custody(escrow, escrow, &ALICE_ID, xor).is_err());
        assert!(validate_treasury_custody(treasury, treasury, &ALICE_ID, xor).is_err());
        assert!(validate_treasury_custody(escrow, treasury, &BOB_ID, xor).is_err());
        let routed = AssetId::with_scope(
            xor.clone(),
            ALICE_ID.clone(),
            iroha::data_model::asset::AssetBalanceScope::Dataspace(
                iroha_model_base::topology::DataSpaceId::new(7),
            ),
        );
        assert!(validate_treasury_custody(escrow, &routed, &ALICE_ID, xor).is_err());
        Ok(())
    }

    #[test]
    fn joined_custody_observations_require_exact_source_and_equal_overlap() -> Result<()> {
        let observed = observation(1_000, 100, 0, 25, 1_100).prepared;
        validate_joined_custody(&observed, &observed)?;
        let mut changed = observed.clone();
        changed.observed_height += 1;
        assert!(validate_joined_custody(&observed, &changed).is_err());
        changed = observed.clone();
        changed.observed_block_hash = Hash::new(b"different complete committed source");
        assert!(validate_joined_custody(&observed, &changed).is_err());
        changed = observed.clone();
        changed.network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"foreign signed genesis"),
        ));
        assert!(validate_joined_custody(&observed, &changed).is_err());
        changed = observed.clone();
        changed.observed_ledger_time_ms += 1;
        assert!(validate_joined_custody(&observed, &changed).is_err());
        changed = observed.clone();
        changed.balances[0].balance = 999_u64.into();
        assert!(validate_joined_custody(&observed, &changed).is_err());
        changed = observed.clone();
        changed.balances[0].stake_reserved = 1_u64.into();
        assert!(validate_joined_custody(&observed, &changed).is_err());
        changed = observed.clone();
        changed.balances[0].rewards_reserved = 26_u64.into();
        assert!(validate_joined_custody(&observed, &changed).is_err());
        Ok(())
    }

    #[test]
    fn supplemental_bond_observation_requires_exact_treasury_and_signed_escrow() -> Result<()> {
        let mut observed = distinct_custody_observation(1_000, 900, 100, 800, 0, 2_000).prepared;
        let treasury = observed.balances[0].asset.clone();
        let escrow = observed.balances[2].asset.clone();
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: BOB_ID.clone(),
                staker: ALICE_ID.clone(),
                amount: 1_u64.into(),
            }),
        };
        observed.request = request.clone();
        let PublicLanePreparedPlanV1::Monetary(plan) = &mut observed.plan else {
            panic!("helper monetary plan");
        };
        plan.source_asset = treasury.clone();
        plan.destination_asset = escrow.clone();
        plan.amount = 1_u64.into();
        plan.precondition = PublicLaneMonetaryPreconditionV1::Bond(
            iroha::data_model::nexus::PublicLaneMonetaryBondV1 {
                activation_height: 1,
                peer_id: PeerId::new(
                    KeyPair::from_seed(
                        b"retained-survivor-custody-control".to_vec(),
                        iroha::crypto::Algorithm::BlsNormal,
                    )
                    .public_key()
                    .clone(),
                ),
            },
        );
        validate_treasury_bond_observation(
            &observed,
            &request,
            observed.network_id,
            &treasury,
            &escrow,
        )?;
        let mut confused = observed.clone();
        let PublicLanePreparedPlanV1::Monetary(plan) = &mut confused.plan else {
            unreachable!()
        };
        plan.source_asset = escrow.clone();
        assert!(
            validate_treasury_bond_observation(
                &confused,
                &request,
                observed.network_id,
                &treasury,
                &escrow
            )
            .is_err()
        );
        Ok(())
    }

    // Component observations only. Neither signatures nor balance arithmetic
    // establish that an earning month closed or a network executed a payment.
    fn prepared_reward() -> (Observation, PublicLanePendingReward, ClaimPublicLaneRewards) {
        let mut before = distinct_custody_observation(998, 900, 100, 800, 28, 1_998);
        let prepared = &mut before.prepared;
        let mut auxiliary = prepared.clone();
        auxiliary.balances.remove(1);
        before.auxiliary = Some(auxiliary);
        prepared.balances.truncate(2);
        let pending = PublicLanePendingReward {
            lane_id: LaneId::SINGLE,
            account: BOB_ID.clone(),
            asset: prepared.balances[0].asset.clone(),
            amount: 25_u64.into(),
            beneficiary_id: iroha_test_samples::CARPENTER_ID.clone(),
            beneficiary_revision: 2,
            expected_claim_sequence: 7,
            lifecycle_seal: [0xA5; 32],
            claimable: true,
        };
        prepared.request.operation =
            PublicLanePreparationOperationV1::ClaimRewards(PublicLanePrepareClaimV1 {
                recipient: BOB_ID.clone(),
            });
        let claim = ClaimPublicLaneRewards {
            lane_id: LaneId::SINGLE,
            account: BOB_ID.clone(),
            claim_plan: PublicLaneRewardClaimPlanV1 {
                network_scope: PublicLaneMonetaryScopeV1::Network(prepared.network_id),
                valid_until_height: prepared.observed_height + EPOCH,
                fee_claim: PublicLaneFeeRewardClaimV1 {
                    lifecycle_seal: pending.lifecycle_seal,
                    beneficiary_id: pending.beneficiary_id.clone(),
                    beneficiary_revision: pending.beneficiary_revision,
                    source_asset: pending.asset.clone(),
                    destination_asset: prepared.balances[1].asset.clone(),
                    amount: pending.amount.clone(),
                    expected_claim_sequence: pending.expected_claim_sequence,
                },
            },
        };
        prepared.plan = PublicLanePreparedPlanV1::Claim(claim.claim_plan.clone());
        prepared.balances.sort_by(|a, b| a.asset.cmp(&b.asset));
        (before, pending, claim)
    }

    fn sign_claim(
        network: NetworkId,
        claim: ClaimPublicLaneRewards,
        nonce: u32,
    ) -> Result<SignedTransaction> {
        use iroha::data_model::transaction::{FeeChargeKind, FeeChargeLimit, TransactionBuilder};
        init_instruction_registry();
        let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, TAIRA_XOR.parse()?, 2_u64.into());
        let mut builder = TransactionBuilder::new(
            network,
            BOB_ID.clone(),
            FeePaymentIntent::authority(vec![limit], None),
        );
        builder.set_nonce(nonce.try_into()?);
        Ok(builder
            .with_instructions([claim])
            .try_sign(iroha_test_samples::BOB_KEYPAIR.private_key())?)
    }

    #[test]
    fn signed_reward_must_match_the_prepared_plan_and_claimable_entitlement() -> Result<()> {
        let (before, pending, mut claim) = prepared_reward();
        let original = &before.prepared;
        let signed = sign_claim(original.network_id, claim.clone(), 1)?;
        assert_eq!(
            signed_reward_claim(original, &pending, &signed)?,
            &claim.claim_plan.fee_claim
        );
        for change in 0..9 {
            let mut changed = pending.clone();
            match change {
                0 => changed.claimable = false,
                1 => changed.amount = 26_u64.into(),
                2 => changed.asset = claim.claim_plan.fee_claim.destination_asset.clone(),
                3 => changed.beneficiary_id = BOB_ID.clone(),
                4 => changed.beneficiary_revision += 1,
                5 => changed.expected_claim_sequence += 1,
                6 => changed.lifecycle_seal[0] ^= 1,
                7 => changed.lane_id = LaneId::new(1),
                _ => changed.account = ALICE_ID.clone(),
            }
            assert!(
                signed_reward_claim(original, &changed, &signed).is_err(),
                "changed pending field {change}"
            );
        }
        let mut wrong = original.clone();
        wrong.request.valid_for_blocks -= 1;
        assert!(signed_reward_claim(&wrong, &pending, &signed).is_err());
        let mut wrong = original.clone();
        wrong
            .balances
            .iter_mut()
            .find(|row| row.asset == pending.asset)
            .unwrap()
            .rewards_reserved = 24_u64.into();
        assert!(signed_reward_claim(&wrong, &pending, &signed).is_err());
        claim.claim_plan.fee_claim.expected_claim_sequence += 1;
        let changed = sign_claim(original.network_id, claim, 2)?;
        assert!(signed_reward_claim(original, &pending, &changed).is_err());
        Ok(())
    }

    #[test]
    fn reward_claim_pays_from_treasury_and_burns_recipient_fee_without_using_stake() -> Result<()> {
        let (before, pending, claim) = prepared_reward();
        let signed = sign_claim(before.prepared.network_id, claim, 1)?;
        let payment = signed_reward_claim(&before.prepared, &pending, &signed)?;
        let check = |after: Observation| {
            assert_effects(
                &before,
                &after,
                &payment.source_asset,
                &payment.destination_asset,
                &payment.amount,
                &Quantity::zero(),
                &payment.amount,
                signed.authority(),
                &2_u64.into(),
            )
        };
        check(distinct_custody_observation(973, 900, 123, 800, 3, 1_996))?;
        for invalid in [
            distinct_custody_observation(998, 875, 123, 800, 3, 1_996), // reward paid from stake
            distinct_custody_observation(973, 898, 125, 800, 3, 1_996), // fee charged to stake
            distinct_custody_observation(973, 900, 123, 775, 3, 1_996), // stake reserve released
            distinct_custody_observation(973, 900, 123, 800, 0, 1_996), // other credit released
        ] {
            assert!(check(invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejected_reward_replay_preserves_both_custodies_and_burns_only_recipient_fee() -> Result<()>
    {
        let (original, pending, claim) = prepared_reward();
        let signed = sign_claim(original.prepared.network_id, claim.clone(), 1)?;
        let replay = sign_claim(original.prepared.network_id, claim, 2)?;
        assert_ne!(signed.hash(), replay.hash());
        let payment = signed_reward_claim(&original.prepared, &pending, &signed)?;
        assert_eq!(
            signed_reward_claim(&original.prepared, &pending, &replay)?,
            payment
        );
        let before = distinct_custody_observation(973, 900, 123, 800, 3, 1_996);
        let check = |after: Observation| {
            assert_effects(
                &before,
                &after,
                &payment.source_asset,
                &payment.destination_asset,
                &Quantity::zero(),
                &Quantity::zero(),
                &Quantity::zero(),
                replay.authority(),
                &2_u64.into(),
            )
        };
        check(distinct_custody_observation(973, 900, 121, 800, 3, 1_994))?;
        assert!(check(distinct_custody_observation(973, 898, 123, 800, 3, 1_994)).is_err());
        assert!(check(distinct_custody_observation(948, 900, 146, 800, 3, 1_994)).is_err());
        Ok(())
    }

    #[test]
    fn supplemental_custody_rows_are_observed_without_rewriting_primary_plan() -> Result<()> {
        let mut observed = observation(1_000, 100, 0, 25, 1_100);
        let original = observed.prepared.clone();
        let mut auxiliary = distinct_custody_observation(1_000, 900, 100, 800, 25, 2_000).prepared;
        let escrow = auxiliary.balances[2].asset.clone();
        // Supply is an independently sandwiched definition read, not a field of
        // either preparation response. Only matching custody rows are joined.
        validate_joined_custody(&observed.prepared, &auxiliary)?;
        observed.auxiliary = Some(auxiliary.clone());
        assert_eq!(observed.asset(&escrow)?.balance, Quantity::from(900_u64));
        assert_eq!(observed.assets().count(), 3);
        assert_eq!(observed.prepared, original);
        auxiliary.balances[0].balance = 999_u64.into();
        assert!(validate_joined_custody(&observed.prepared, &auxiliary).is_err());
        Ok(())
    }

    #[test]
    fn reward_treasury_selects_actual_signed_four_validator_genesis_funding() -> Result<()> {
        init_instruction_registry();
        // Materialize the existing signed fixture only; never start a peer or
        // submit an additional mint to a running ledger.
        let network = NetworkBuilder::new()
            .with_peers(4)
            .with_auto_populated_trusted_peers()
            .with_npos_consensus()
            .with_npos_genesis_bootstrap(1_000_u64.into())
            .with_base_seed("committee-treasury-signed-genesis-selection")
            .build();
        let genesis = network.genesis();
        let original_hash = genesis.0.hash();
        let original_wire = genesis.0.encode_wire()?;
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        // This original helper independently checks the four signed bond
        // destinations, their principal and the sole canonical XOR definition.
        let escrow = validator_xor_escrow(&genesis, &xor)?;
        let expected = AssetId::new(xor.clone(), ALICE_ID.clone());
        assert_ne!(escrow, expected);
        for transaction in genesis.0.external_transactions() {
            transaction.verify_signature()?;
        }
        for signature in genesis.0.signatures() {
            signature.signature().verify_hash(
                iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key(),
                original_hash,
            )?;
        }
        assert!(genesis.0.external_transactions().any(|transaction| {
            let Executable::Instructions(instructions) = transaction.instructions() else {
                return false;
            };
            instructions.iter().any(|instruction| {
                matches!(
                    instruction.as_any().downcast_ref::<iroha::data_model::isi::MintBox>(),
                    Some(iroha::data_model::isi::MintBox::Asset(mint))
                        if mint.destination == expected && !mint.object.is_zero()
                )
            })
        }));
        assert_eq!(
            reward_treasury_from_signed_genesis(&genesis, &xor, &ALICE_ID, &escrow)?,
            expected,
        );
        assert_eq!(genesis.0.hash(), original_hash);
        assert_eq!(genesis.0.encode_wire()?, original_wire);
        Ok(())
    }

    fn signed_treasury_selection_carrier(
        instructions: Vec<InstructionBox>,
    ) -> Result<iroha_genesis::GenesisBlock> {
        init_instruction_registry();
        let key = KeyPair::from_seed(
            b"committee-treasury-proposal-only-selection-control".to_vec(),
            iroha::crypto::Algorithm::Ed25519,
        );
        let mut builder = TransactionBuilder::new_genesis(
            AccountId::new(key.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(1_000));
        let transaction = builder
            .with_instructions(instructions)
            .try_sign(key.private_key())?;
        transaction.verify_signature()?;
        // Counterexamples are genuinely signed source carriers, deliberately
        // unexecuted. They do not claim that malformed funding is valid genesis.
        let block = SignedBlock::try_genesis(vec![transaction], key.private_key(), None, None)?;
        for signature in block.signatures() {
            signature
                .signature()
                .verify_hash(key.public_key(), block.hash())?;
        }
        Ok(iroha_genesis::GenesisBlock(block))
    }

    #[test]
    fn reward_treasury_signed_sources_reject_absent_zero_foreign_scoped_and_conflicting_funding()
    -> Result<()> {
        let observed = distinct_custody_observation(1_000, 900, 100, 800, 0, 2_000);
        let xor = observed.prepared.xor_asset_definition_id.clone();
        let treasury = AssetId::new(xor.clone(), ALICE_ID.clone());
        let escrow = observed.prepared.balances[2].asset.clone();
        let scoped = AssetId::with_scope(
            xor.clone(),
            ALICE_ID.clone(),
            iroha::data_model::asset::AssetBalanceScope::Dataspace(
                iroha_model_base::topology::DataSpaceId::new(7),
            ),
        );
        let mut foreign_uuid = [0xA7; 16];
        foreign_uuid[6] = 0x47;
        foreign_uuid[8] = 0x87;
        let foreign_definition = AssetDefinitionId::from_uuid_bytes(foreign_uuid)?;
        assert_ne!(foreign_definition, xor);
        let foreign_asset = AssetId::new(foreign_definition, ALICE_ID.clone());
        let foreign_account = AssetId::new(xor.clone(), BOB_ID.clone());
        let mint = |asset: &AssetId, amount: u64| -> InstructionBox {
            Mint::asset_quantity(amount, asset.clone()).into()
        };
        let cases = [
            (
                "absent",
                vec![Register::account(Account::new(BOB_ID.clone())).into()],
            ),
            ("zero", vec![mint(&treasury, 0)]),
            ("foreign definition", vec![mint(&foreign_asset, 1)]),
            ("foreign account", vec![mint(&foreign_account, 1)]),
            ("scoped", vec![mint(&scoped, 1)]),
            (
                "conflicting after exact",
                vec![mint(&treasury, 1), mint(&scoped, 1)],
            ),
            (
                "conflicting before exact",
                vec![mint(&scoped, 1), mint(&treasury, 1)],
            ),
            (
                "zero after exact",
                vec![mint(&treasury, 1), mint(&treasury, 0)],
            ),
        ];
        for (label, instructions) in cases {
            let genesis = signed_treasury_selection_carrier(instructions)?;
            let original_hash = genesis.0.hash();
            let original_wire = genesis.0.encode_wire()?;
            assert!(
                reward_treasury_from_signed_genesis(&genesis, &xor, &ALICE_ID, &escrow).is_err(),
                "signed {label} source must not select a funded treasury",
            );
            assert_eq!(genesis.0.hash(), original_hash);
            assert_eq!(genesis.0.encode_wire()?, original_wire);
        }
        let genesis = signed_treasury_selection_carrier(vec![
            mint(&foreign_asset, 3),
            mint(&foreign_account, 4),
            mint(&treasury, 1),
            mint(&treasury, 2),
        ])?;
        let original_wire = genesis.0.encode_wire()?;
        assert_eq!(
            reward_treasury_from_signed_genesis(&genesis, &xor, &ALICE_ID, &escrow)?,
            treasury,
            "unrelated funding is ignored; repeated exact positive custody remains one source",
        );
        assert_eq!(genesis.0.encode_wire()?, original_wire);
        Ok(())
    }
}
