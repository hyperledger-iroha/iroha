//! Funded rewards: signed price reports, the scheduled conversion, and signed claims.
//!
//! The conversion runs from the wrapper's own enacted trigger. This driver only does what
//! the pinned reporters and the stakers themselves would sign, once the earning month of the
//! collected fees has really closed.

use super::*;
use iroha::data_model::{
    isi::oracle::SubmitOracleObservation,
    nexus::{
        PublicLaneFeeRewardClaimV1, PublicLanePreparationOperationV1,
        PublicLanePreparationRequestV1, PublicLanePrepareClaimV1, PublicLanePreparedPlanV1,
    },
    oracle::{
        FeedConfigVersion, Observation, ObservationBody, ObservationOutcome, ObservationValue,
    },
};

/// Reference XOR per unit of the payment currency, in millionths: the inverse of the price
/// of the pool's only bin, `1.000001^1000`, before its trading fee.
const REFERENCE_MILLIONTHS: i128 = 999_500;
/// Conversion attempts a settlement may wait for before it reports a fault.
const MAX_ATTEMPTS: u32 = 12;
const NOTHING_TO_CLAIM: &str = "no funded reward entitlement is available to claim";
const CONSUMED: &str = "fee reward claim";

/// A generic rejection (including expiry) cannot establish consumption of a paid plan.
pub(super) fn is_replay_refusal(reason: &TransactionRejectionReason) -> bool {
    matches!(reason,
        TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            InstructionExecutionError::InvariantViolation(message),
        )) if matches!(message.as_ref(),
            "signed fee reward claim has no eligible reserved credit"
            | "fee reward claim differs from its exact current signed monetary plan")
    )
}

/// Only a later block refusing the very same, still-valid plan proves a replay.
fn replayed(paid: &ClaimRecord, claims: &[ClaimRecord]) -> bool {
    claims.iter().any(|claim| {
        !claim.applied
            && claim.recipient == paid.recipient
            && claim.plan == paid.plan
            && claim.height > paid.height
            && claim.height <= paid.plan.valid_until_height
    })
}

/// Stakers that must each receive and claim their own funded share.
fn stakers(network: &Network) -> Result<[(AccountId, Client); 3]> {
    let nominee = fees::nominee(network)?;
    let owner = nominee.account_id();
    let operator = rebind_blocking_client(
        &nominee.client_for(&owner, nominee.streaming_key_pair().private_key().clone()),
        |builder| builder.transaction_status_timeout = WAIT,
    );
    Ok([
        (owner, operator),
        (
            fees::account(fees::INSTITUTION)?,
            fees::client(network, fees::INSTITUTION)?,
        ),
        (
            fees::account(fees::WALLET)?,
            fees::client(network, fees::WALLET)?,
        ),
    ])
}

/// Conversion and claims of one ledger's collected fees.
pub struct Settlement<'a> {
    ledger: &'a Ledger<'a>,
    binding: &'a ValidationFeeTreasuryPayoutBindingV1,
}

/// Balances one reward claim can touch.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Purse {
    recipient: Quantity,
    pool: Quantity,
    supply: Quantity,
}

impl Purse {
    /// Compute the state after one claim transaction; a refused one pays only its inclusion.
    fn after(&self, paid: &Quantity, burned: &Quantity) -> Result<Self> {
        Ok(Self {
            recipient: self.recipient.checked_add(paid)?.try_sub(burned)?,
            pool: self.pool.try_sub(paid)?,
            supply: self.supply.try_sub(burned)?,
        })
    }
}

impl<'a> Settlement<'a> {
    /// Work on the fees collected under one enacted binding.
    pub fn new(ledger: &'a Ledger<'a>, binding: &'a ValidationFeeTreasuryPayoutBindingV1) -> Self {
        Self { ledger, binding }
    }

    fn xor(&self, owner: AccountId) -> AssetId {
        AssetId::new(self.binding.xor_asset_id.clone(), owner)
    }

    /// Return the staker's exact claim plan, or nothing when no entitlement is funded yet.
    async fn claimable(
        &self,
        recipient: &AccountId,
    ) -> Result<Option<PublicLaneRewardClaimPlanV1>> {
        let deadline = Instant::now() + WAIT;
        let client = self.ledger.admin.client().with_request_deadline(deadline);
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::ClaimRewards(PublicLanePrepareClaimV1 {
                recipient: recipient.clone(),
            }),
        };
        let prepared = committee_read_until(deadline, async || {
            client.nexus().prepare_public_lane_plan(&request).await
        })
        .await?;
        match prepared {
            Ok(prepared) => match prepared.plan {
                PublicLanePreparedPlanV1::Claim(plan) => Ok(Some(plan)),
                PublicLanePreparedPlanV1::Monetary(_) => {
                    Err(eyre!("a reward claim was prepared as a deposit"))
                }
            },
            refused => {
                verify_staking_refusal(refused, NOTHING_TO_CLAIM)?;
                Ok(None)
            }
        }
    }

    /// Submit one signed reference price from each pinned reporter for the current minute.
    async fn report(&self) -> Result<()> {
        let timestamp_ms = workflow::unix_ms()?;
        let slot = timestamp_ms / 60_000;
        let request_hash = Hash::new(
            format!(
                "committee-ledger-reference/{}/{slot}",
                self.binding.reference_feed_id
            )
            .as_bytes(),
        );
        for (index, provider) in self.binding.reference_provider_accounts.iter().enumerate() {
            let key = payout::provider_key(index)?;
            ensure!(
                AccountId::new(key.public_key().clone()) == *provider,
                "the binding pins another reporter"
            );
            let body = ObservationBody {
                feed_id: self.binding.reference_feed_id.clone(),
                feed_config_version: FeedConfigVersion(self.binding.reference_feed_config_version),
                slot,
                provider_id: provider.clone(),
                connector_id: payout::CONNECTOR.to_owned(),
                connector_version: 1,
                request_hash,
                outcome: ObservationOutcome::Value(ObservationValue::new(REFERENCE_MILLIONTHS, 6)),
                timestamp_ms: Some(timestamp_ms),
            };
            let reporter = rebind_blocking_client(
                &self.ledger.network.validators()[0]
                    .client_for(provider, key.private_key().clone()),
                |builder| builder.transaction_status_timeout = WAIT,
            );
            self.ledger
                .submit(
                    &reporter,
                    [SubmitOracleObservation {
                        observation: Observation::try_sign(body, key.private_key())?,
                    }],
                )
                .await?;
        }
        Ok(())
    }

    /// Hundredths of the payment currency the enacted conversion has sent to the pool.
    pub async fn converted_minor(&self) -> Result<u64> {
        let held = self
            .ledger
            .balance(AssetId::new(
                self.binding.ds_asset_id.clone(),
                self.binding.pool_vault_account_id.clone(),
            ))
            .await?;
        fees::minor_units(&held.try_sub(&Quantity::from(payout::LIQUIDITY))?)
    }

    /// Convert the closed months. Allocation may continue after a restart.
    pub async fn settle(&self, collected_minor: u64) -> Result<()> {
        for attempt in 1..=MAX_ATTEMPTS {
            let converted = self.converted_minor().await?;
            if converted >= collected_minor {
                return Ok(());
            }
            eprintln!(
                "settlement attempt {attempt}: {converted} of {collected_minor} hundredths converted"
            );
            self.report().await?;
            // The offer needs reports from earlier blocks and runs in the next two.
            self.ledger
                .advance_to(self.ledger.height().await? + 2)
                .await?;
            if self.converted_minor().await? >= collected_minor {
                return Ok(());
            }
            if attempt < MAX_ATTEMPTS {
                tokio::time::sleep(std::time::Duration::from_millis(
                    self.binding.min_interval_ms,
                ))
                .await;
            }
        }
        Err(eyre!(
            "the scheduled conversion did not settle {collected_minor} hundredths"
        ))
    }

    async fn purse(&self, recipient: &AccountId) -> Result<Purse> {
        let supply = read_on_dedicated_thread({
            let reader = self.ledger.admin.client().clone();
            let id = self.binding.xor_asset_id.clone();
            move || -> Result<_> {
                Ok(reader
                    .query_single(FindAssetDefinitionById::new(id))?
                    .total_quantity()
                    .clone())
            }
        })
        .await?;
        Ok(Purse {
            recipient: self.ledger.balance(self.xor(recipient.clone())).await?,
            pool: self
                .ledger
                .balance(self.xor(self.binding.reward_pool_account_id.clone()))
                .await?,
            supply,
        })
    }

    async fn submit_claim(
        &self,
        signer: &Client,
        recipient: &AccountId,
        plan: &PublicLaneRewardClaimPlanV1,
        rejection: Option<&str>,
    ) -> Result<()> {
        let before = self.purse(recipient).await?;
        let claim = ClaimPublicLaneRewards {
            lane_id: LaneId::SINGLE,
            account: recipient.clone(),
            claim_plan: plan.clone(),
        };
        let transaction = self
            .ledger
            .sign(signer, vec![claim.into()], Metadata::default())
            .await?;
        let decided = self.ledger.decide(signer, transaction, rejection).await?;
        let paid = if rejection.is_some() {
            Quantity::zero()
        } else {
            plan.fee_claim.amount.clone()
        };
        let expected = before.after(&paid, &decided.burned)?;
        let after = self.purse(recipient).await?;
        ensure!(
            after == expected,
            "a reward claim changed other balances: expected {expected:?}, found {after:?}"
        );
        Ok(())
    }

    /// Let every staker claim once, then prove that its consumed plan cannot pay again.
    ///
    /// A plan an earlier session already consumed is read back from its certified claim.
    pub async fn claim(&self) -> Result<()> {
        // A restart after conversion enters Claim directly. Check all unpaid recipients
        // here before submitting any claim, including on a resumed partial payout.
        let claimants = stakers(self.ledger.network)?;
        let history = self.ledger.history(self.ledger.height().await?).await?;
        // Finish an interrupted replay before advancing blocks for other recipients.
        for (recipient, signer) in &claimants {
            if let Some(paid) = history
                .claims
                .iter()
                .find(|claim| claim.applied && &claim.recipient == recipient)
                && !replayed(paid, &history.claims)
            {
                ensure!(
                    self.ledger.height().await? < paid.plan.valid_until_height,
                    "the paid plan for {recipient} expired before its replay"
                );
                self.submit_claim(signer, recipient, &paid.plan, Some(CONSUMED))
                    .await
                    .wrap_err("a consumed claim plan was not refused")?;
            }
        }
        wait_for_allocations(
            claimants.each_ref().map(|(recipient, _)| recipient),
            &history.claims,
            self.ledger.height().await?,
            async |recipient: &AccountId| Ok(self.claimable(recipient).await?.is_some()),
            async |target| self.ledger.advance_to(target).await,
        )
        .await?;
        for (recipient, signer) in &claimants {
            if history
                .claims
                .iter()
                .any(|claim| claim.applied && &claim.recipient == recipient)
            {
                continue;
            }
            let plan = self
                .claimable(recipient)
                .await?
                .ok_or_else(|| eyre!("{recipient} has no funded reward to claim"))?;
            ensure!(
                plan.has_canonical_shape(recipient)
                    && plan.fee_claim.source_asset
                        == self.xor(self.binding.reward_pool_account_id.clone())
                    && plan.fee_claim.destination_asset == self.xor(recipient.clone())
                    && plan.fee_claim.expected_claim_sequence == 0,
                "a claim must pay its own staker from the enacted reward pool"
            );
            self.submit_claim(signer, recipient, &plan, None).await?;
            self.submit_claim(signer, recipient, &plan, Some(CONSUMED))
                .await
                .wrap_err("a consumed claim plan was not refused")?;
        }
        self.audit_claims().await
    }

    /// Whether certified blocks already hold every claim and refused replay.
    pub fn claimed(&self, history: &History) -> Result<bool> {
        let stakers = stakers(self.ledger.network)?.map(|(account, _)| account);
        Ok(verify_claims(&stakers, &history.claims).is_ok())
    }

    /// Prove claims, replays and custody from certified blocks and current balances.
    pub async fn audit_claims(&self) -> Result<()> {
        let height = self.ledger.height().await?;
        let history = self.ledger.history(height).await?;
        let stakers = stakers(self.ledger.network)?.map(|(account, _)| account);
        let claimed = verify_claims(&stakers, &history.claims)?;
        let held = |owner: &AccountId| self.ledger.balance(self.xor(owner.clone()));
        let pool = held(&self.binding.pool_vault_account_id).await?;
        let reserve = held(&self.binding.reward_pool_account_id).await?;
        ensure!(
            pool.checked_add(&reserve)?.checked_add(&claimed)?
                == Quantity::from(payout::LIQUIDITY + fees::UNRELATED_XOR),
            "converted XOR must be in the reward pool or paid to a claimant"
        );
        ensure!(
            reserve >= Quantity::from(fees::UNRELATED_XOR),
            "a claim spent XOR that no conversion earned"
        );
        Ok(())
    }
}

/// A converted balance can precede the entitlement rows by several blocks.
/// Paid claims no longer have an available plan. A refused replay alone proves no payment.
async fn wait_for_allocations(
    recipients: [&AccountId; 3],
    claims: &[ClaimRecord],
    height: u64,
    mut funded: impl AsyncFnMut(&AccountId) -> Result<bool>,
    mut advance: impl AsyncFnMut(u64) -> Result<()>,
) -> Result<()> {
    let outstanding = recipients.map(|recipient| {
        (!claims
            .iter()
            .any(|claim| claim.applied && &claim.recipient == recipient))
        .then_some(recipient)
    });
    for offset in 0..=EPOCH {
        if offset > 0 {
            advance(
                height
                    .checked_add(offset)
                    .ok_or_else(|| eyre!("claim height overflow"))?,
            )
            .await?;
        }
        let mut ready = true;
        for recipient in outstanding.iter().flatten() {
            if !funded(recipient).await? {
                ready = false;
                break;
            }
        }
        if ready {
            return Ok(());
        }
    }
    Err(eyre!("the funded conversion left a staker without a claim"))
}

/// Require one paid claim and one refused replay per staker, and a consistent split.
fn verify_claims(stakers: &[AccountId; 3], claims: &[ClaimRecord]) -> Result<Quantity> {
    let mut amounts = Vec::new();
    for staker in stakers {
        let paid = claims
            .iter()
            .filter(|claim| &claim.recipient == staker && claim.applied)
            .collect::<Vec<_>>();
        let [paid] = paid.as_slice() else {
            return Err(eyre!("{staker} must have exactly one paid claim"));
        };
        ensure!(
            !paid.amount().is_zero() && replayed(paid, claims),
            "{staker} has no refused replay of its paid claim"
        );
        amounts.push(paid.amount().clone());
    }
    let [validator, larger, smaller] = amounts.as_slice() else {
        return Err(eyre!("the ledger pays one validator and two nominators"));
    };
    let total = validator.checked_add(larger)?.checked_add(smaller)?;
    // The commission comes first; the rest follows stake, and the validator has the most.
    ensure!(
        validator.try_mul_decimal(&Numeric::from(10_000_u64))?
            > total.try_mul_decimal(&Numeric::from(COMMISSION_BPS))?
            && larger > smaller
            && validator > larger,
        "claims do not follow the signed commission and the nominated stakes"
    );
    claims
        .iter()
        .filter(|claim| claim.applied)
        .try_fold(Quantity::zero(), |sum, claim| {
            sum.checked_add(claim.amount()).map_err(Into::into)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quantity(text: &str) -> Quantity {
        text.parse().expect("test quantity")
    }

    fn plan(recipient: &AccountId, amount: &str) -> PublicLaneRewardClaimPlanV1 {
        let xor: AssetDefinitionId = TAIRA_XOR.parse().expect("XOR identity");
        PublicLaneRewardClaimPlanV1 {
            network_scope: iroha_data_model::nexus::PublicLaneMonetaryScopeV1::Network(
                payout::test_network_id(),
            ),
            valid_until_height: 100,
            fee_claim: PublicLaneFeeRewardClaimV1 {
                lifecycle_seal: [7; 32],
                beneficiary_id: recipient.clone(),
                beneficiary_revision: 0,
                source_asset: AssetId::new(xor.clone(), payout::reward_pool().expect("pool")),
                destination_asset: AssetId::new(xor, recipient.clone()),
                amount: quantity(amount),
                expected_claim_sequence: 0,
            },
        }
    }

    fn claims() -> Result<([AccountId; 3], Vec<ClaimRecord>)> {
        let stakers = [
            fees::account("validator")?,
            fees::account(fees::INSTITUTION)?,
            fees::account(fees::WALLET)?,
        ];
        let claims = stakers
            .iter()
            .zip(["0.12", "0.003", "0.001"])
            .flat_map(|(recipient, amount)| {
                [true, false].map(|applied| ClaimRecord {
                    height: if applied { 50 } else { 51 },
                    recipient: recipient.clone(),
                    plan: plan(recipient, amount),
                    applied,
                })
            })
            .collect();
        Ok((stakers, claims))
    }

    #[tokio::test]
    async fn resumed_conversion_waits_only_for_unpaid_stakers_through_the_last_block() -> Result<()>
    {
        let (stakers, records) = claims()?;
        // A converted ledger, a paid validator without a replay, and partial or complete claims.
        for completed in 0_usize..=6 {
            let height = std::cell::Cell::new(50_u64);
            let mut observed: Vec<AccountId> = Vec::new();
            wait_for_allocations(
                stakers.each_ref(),
                &records[..completed],
                height.get(),
                async |recipient: &AccountId| {
                    observed.push(recipient.clone());
                    Ok(height.get() == 50 + EPOCH)
                },
                async |next| {
                    ensure!(next == height.get() + 1);
                    height.set(next);
                    Ok(())
                },
            )
            .await?;
            let paid = completed.div_ceil(2);
            ensure!(height.get() == if paid == 3 { 50 } else { 50 + EPOCH });
            ensure!(observed.ends_with(&stakers[paid..]));
            ensure!(observed.iter().all(|id| !stakers[..paid].contains(id)));
        }
        Ok(())
    }

    #[tokio::test]
    async fn missing_allocation_is_bounded_and_a_refusal_does_not_count_as_paid() -> Result<()> {
        let (stakers, records) = claims()?;
        let mut last = 0;
        let failed = wait_for_allocations(
            stakers.each_ref(),
            &records[1..],
            0,
            async |recipient: &AccountId| Ok(recipient != &stakers[0]),
            async |next| {
                last = next;
                Ok(())
            },
        )
        .await;
        ensure!(failed.is_err() && last == EPOCH);
        Ok(())
    }

    #[test]
    fn certified_history_excludes_ineligible_rejections_and_expired_plans() -> Result<()> {
        use iroha::data_model::transaction::{FeeChargeKind, FeeChargeLimit, TransactionBuilder};
        init_instruction_registry();
        let owner = fees::account(fees::WALLET)?;
        let key = payout::named_key(fees::WALLET)?;
        let payment = plan(&owner, "0.001");
        let claim = ClaimPublicLaneRewards {
            lane_id: LaneId::SINGLE,
            account: owner.clone(),
            claim_plan: payment,
        };
        let sign = |nonce: u32| -> Result<SignedTransaction> {
            let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, TAIRA_XOR.parse()?, 2_u64.into());
            let mut builder = TransactionBuilder::new(
                payout::test_network_id(),
                owner.clone(),
                FeePaymentIntent::authority(vec![limit], None),
            );
            builder.set_nonce(nonce.try_into()?);
            Ok(builder
                .with_instructions([claim.clone()])
                .try_sign(key.private_key())?)
        };
        let mut history = History::default();
        let unrelated = TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
            "denied".to_owned(),
        ));
        let consumed = TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            InstructionExecutionError::InvariantViolation(
                "signed fee reward claim has no eligible reserved credit".into(),
            ),
        ));
        history.record_transaction(49, &sign(1)?, Some(&consumed))?;
        history.record_transaction(50, &sign(2)?, None)?;
        history.record_transaction(51, &sign(3)?, Some(&unrelated))?;
        ensure!(history.claims.len() == 2);
        ensure!(!replayed(&history.claims[1], &history.claims));
        history.record_transaction(100, &sign(4)?, Some(&consumed))?;
        history.record_transaction(101, &sign(5)?, Some(&consumed))?;
        ensure!(history.claims.len() == 3);
        ensure!(replayed(&history.claims[1], &history.claims));
        Ok(())
    }

    #[test]
    fn only_a_later_refusal_of_the_exact_unexpired_plan_proves_replay() -> Result<()> {
        let rejected = |why: &'static str| {
            TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                InstructionExecutionError::InvariantViolation(why.into()),
            ))
        };
        for reason in [
            "signed fee reward claim has no eligible reserved credit",
            "fee reward claim differs from its exact current signed monetary plan",
        ] {
            ensure!(is_replay_refusal(&rejected(reason)));
        }
        ensure!(!is_replay_refusal(&rejected("fee reward claim expired")));
        let (stakers, mut records) = claims()?;
        for height in [49, 50, 101] {
            records[1].height = height;
            ensure!(verify_claims(&stakers, &records).is_err());
        }
        records[1].height = 100;
        verify_claims(&stakers, &records)?;
        records[1].plan.fee_claim.expected_claim_sequence += 1;
        ensure!(verify_claims(&stakers, &records).is_err());
        Ok(())
    }

    #[test]
    fn each_staker_needs_one_paid_claim_and_its_refused_replay() -> Result<()> {
        let (stakers, claims) = claims()?;
        ensure!(verify_claims(&stakers, &claims)? == quantity("0.124"));
        for missing in 0..claims.len() {
            let mut partial = claims.clone();
            partial.remove(missing);
            ensure!(
                verify_claims(&stakers, &partial).is_err(),
                "claim record {missing} must be required"
            );
        }
        let mut twice = claims.clone();
        twice.push(claims[2].clone());
        ensure!(
            verify_claims(&stakers, &twice).is_err(),
            "one plan must not pay twice"
        );
        let mut inverted = claims;
        for index in [2, 3] {
            inverted[index].plan.fee_claim.amount = quantity("0.0005");
        }
        ensure!(
            verify_claims(&stakers, &inverted).is_err(),
            "a smaller nomination must not earn more"
        );
        Ok(())
    }

    #[test]
    fn a_claim_pays_from_the_pool_and_burns_only_its_inclusion() -> Result<()> {
        let before = Purse {
            recipient: quantity("10"),
            pool: quantity("5.5"),
            supply: quantity("100"),
        };
        ensure!(
            before.after(&quantity("0.5"), &quantity("0.1"))?
                == Purse {
                    recipient: quantity("10.4"),
                    pool: quantity("5"),
                    supply: quantity("99.9"),
                }
        );
        ensure!(
            before.after(&quantity("6"), &quantity("0.1")).is_err(),
            "a claim cannot exceed the reward pool"
        );
        Ok(())
    }
}
