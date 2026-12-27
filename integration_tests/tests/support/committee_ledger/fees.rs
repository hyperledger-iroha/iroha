//! Retail fees charged in the payment currency, from the first enacted month on.
//!
//! Every payment is an ordinary signed transaction, and every expected balance is computed
//! here from the certified outcome. Nothing shortens the notice: before that month the same
//! payments cost only the network's XOR inclusion fee, which a fresh ledger can prove today.
//! A charge needs the ledger's own clock to reach the published month.

use super::*;
use iroha::data_model::{
    account::rekey::{AccountAlias, AccountAliasDomain},
    fee_evidence::FeeEvidencePayloadV1,
    isi::{TransferBox, staking::BondPublicLaneStake},
    nexus::{
        FeeRejectionCode, PublicLaneMonetaryPlanV1, PublicLanePreparationBalanceV1,
        PublicLanePreparationOperationV1, PublicLanePreparationRequestV1, PublicLanePreparationV1,
        PublicLanePrepareBondV1, PublicLanePreparedPlanV1,
    },
    validation_fee::{
        RETAIL_FEE_ASSESSMENT_METADATA_KEY, RETAIL_FEE_ENROLLMENT_METADATA_KEY,
        RetailFeeAssessmentV1, RetailFeePaymentLegV1, RetailFeeQuoteRequestV1,
        RetailFeeReceiptKindV1, RetailFeeReceiptV1, retail_fee_receipt_chain_hash_v1,
    },
};

/// Sender that no issuer enrolls, so it pays the posted rate for every payment.
pub const INSTITUTION: &str = "institution";
/// Sender its issuer enrolls for the monthly retail allowance.
pub const WALLET: &str = "wallet";
const MERCHANT: &str = "merchant";
/// Posted rate of the initial policy, in hundredths of the payment currency.
const RATE_MINOR: u64 = 10;
/// Payments the initial retail tariff includes in one month.
const INCLUDED: u64 = 50;
/// Most payments one transaction carries here. The signed source policy admits sixteen
/// balance moves for a whole transaction, and its deposit and fees are among them.
const LARGEST: u64 = 10;
/// Transfers the founder signs at once, as for the citizens' funding.
const FUNDING_BATCH: usize = 4;
/// Whole XOR each customer receives for its nomination, deposits and inclusion fees.
const CUSTOMER_XOR: u64 = 1_000;
/// Whole units of the payment currency each customer receives.
const CUSTOMER_FUNDS: u64 = 1_000;
/// Hundredths of the payment currency each payment moves.
const LEG_MINOR: u64 = 100;
/// Deposits no fee or reward rule created. Nothing may ever pay them out as earnings.
const UNRELATED_PAYMENT: u64 = 7;
/// Whole XOR deposited straight into the reward pool.
pub const UNRELATED_XOR: u64 = 5;

const STALE: &str =
    "fee assessment is stale or differs from executed payments; review a fresh quote";
const UNASSESSED: &str = "requires a signed current validation_fee_assessment";
const UNFUNDED_FEE: &str = "insufficient available funds for principal and assessed fee";
const OVERDRAWN: &str = "NotEnoughQuantity";
const NOT_ISSUER: &str = "retail enrollment requires an authorized account issuer";
const NO_PRICE: &str = "retail enrollment requires active Parliament fee policy";

/// AccountClient exposes a failed retail read as the HTTP status and JSON body.
/// Only the inactive-policy conflict qualifies. A failed request proves nothing.
fn require_inactive_policy<T>(read: Result<T>, message: &str) -> Result<()> {
    let Err(error) = read else {
        return Err(eyre!(
            "a scheduled policy answered an active retail fee read"
        ));
    };
    let text = error.to_string();
    let Some(body) = text.strip_prefix("Native retail fee read failed: 409 Conflict ") else {
        return Err(error).wrap_err("expected an inactive retail fee policy");
    };
    let refusal: iroha_torii_shared::ErrorEnvelope = norito::json::from_str(body)?;
    ensure!(
        refusal.code == "retail_fee_quote_unavailable"
            && refusal.message == message
            && refusal.details.is_none(),
        "unexpected retail fee refusal: {error}"
    );
    Ok(())
}

/// Torii only projects a wallet's allowance once pricing is active.
enum PricingPhase {
    Scheduled,
    Active,
}

impl PricingPhase {
    fn check_after_refusal(
        self,
        status: Result<Option<iroha::data_model::validation_fee::RetailFeeAccountStateV1>>,
    ) -> Result<()> {
        match self {
            Self::Scheduled => require_inactive_policy(status, "fee policy is not active"),
            Self::Active => {
                ensure!(status?.is_none(), "a refused enrollment left an allowance");
                Ok(())
            }
        }
    }
}

/// Account of one named participant of this private ledger.
pub fn account(role: &str) -> Result<AccountId> {
    Ok(AccountId::new(
        payout::named_key(role)?.public_key().clone(),
    ))
}

/// Client that signs as one named participant and reads through the first validator.
pub fn client(network: &Network, role: &str) -> Result<Client> {
    let key = payout::named_key(role)?;
    Ok(rebind_blocking_client(
        &network.validators()[0].client_for(&account(role)?, key.private_key().clone()),
        |builder| builder.transaction_status_timeout = WAIT,
    ))
}

/// Register the customers under one issuer's domain, which is what allows their enrollment.
pub fn genesis(mut builder: NetworkBuilder) -> Result<NetworkBuilder> {
    for role in [INSTITUTION, WALLET, MERCHANT] {
        let alias = AccountAlias::new(
            format!("ledger-{role}").parse()?,
            Some(AccountAliasDomain::new("wonderland".parse()?)),
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
        );
        builder = builder.with_genesis_instruction(Register::account(
            Account::new(account(role)?).with_label(Some(alias)),
        ));
    }
    Ok(builder)
}

fn minor(amount: u64) -> Result<Quantity> {
    format!("{}.{:02}", amount / 100, amount % 100)
        .parse()
        .map_err(Into::into)
}

/// Every balance one payment or deposit can touch, read at one unchanged certified block.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Books {
    payer: Quantity,
    merchant: Quantity,
    treasury: Quantity,
    reward_pool: Quantity,
    /// XOR of the payer and the stake escrow, with every reserve held against it.
    stake: Vec<PublicLanePreparationBalanceV1>,
    xor_supply: Quantity,
    payment_supply: Quantity,
}

/// What one decided transaction must change. A rejected one changes only `burned`.
#[derive(Clone, Debug)]
struct Effect {
    paid: Quantity,
    fee: Quantity,
    bonded: Quantity,
    burned: Quantity,
}

impl Effect {
    fn rejected(burned: Quantity) -> Self {
        Self {
            paid: Quantity::zero(),
            fee: Quantity::zero(),
            bonded: Quantity::zero(),
            burned,
        }
    }
}

impl Books {
    /// Compute the complete next state; any other difference is an accounting error.
    fn after(&self, effect: &Effect, purse: &AssetId, escrow: &AssetId) -> Result<Self> {
        let mut next = self.clone();
        next.payer = self.payer.try_sub(&effect.paid)?.try_sub(&effect.fee)?;
        next.merchant = self.merchant.checked_add(&effect.paid)?;
        next.treasury = self.treasury.checked_add(&effect.fee)?;
        next.xor_supply = self.xor_supply.try_sub(&effect.burned)?;
        ensure!(purse != escrow, "the escrow cannot pay for its own deposit");
        for id in [purse, escrow] {
            let row = next
                .stake
                .iter_mut()
                .find(|row| &row.asset == id)
                .ok_or_else(|| eyre!("the staking observation omitted {id}"))?;
            if id == purse {
                row.balance = row
                    .balance
                    .try_sub(&effect.bonded)?
                    .try_sub(&effect.burned)?;
            } else {
                row.balance = row.balance.checked_add(&effect.bonded)?;
                row.stake_reserved = row.stake_reserved.checked_add(&effect.bonded)?;
            }
        }
        Ok(next)
    }
}

/// One payment a customer signs, optionally beside a deposit into its nomination.
struct Payment<'a> {
    role: &'a str,
    legs: Vec<u64>,
    deposit: bool,
}

impl<'a> Payment<'a> {
    fn new(role: &'a str, count: u64) -> Self {
        Self {
            role,
            legs: (0..count).map(|_| LEG_MINOR).collect(),
            deposit: false,
        }
    }

    fn beside_deposit(mut self) -> Self {
        self.deposit = true;
        self
    }

    fn total(&self) -> u64 {
        self.legs.iter().sum()
    }
}

/// Fee assessment a payment signs.
#[derive(Clone, Copy)]
enum Price<'a> {
    /// None at all.
    Unassessed,
    /// One quoted for this exact payment right before it is signed.
    Quoted,
    /// One obtained earlier or altered by the signer.
    Signed(&'a RetailFeeAssessmentV1),
}

/// How a payment must end.
#[derive(Clone, Copy)]
enum Outcome {
    /// Applied, with this fee in hundredths of the payment currency.
    Charged(u64),
    /// Certified as rejected with this reason; only the XOR inclusion fee is paid.
    Rejected(&'static str),
}

/// Customers of one ledger and the currency its enacted or proposed policy charges.
pub struct Desk<'a> {
    ledger: &'a Ledger<'a>,
    binding: &'a ValidationFeeTreasuryPayoutBindingV1,
    /// Enacted price the node must quote, once Parliament decided one.
    policy: Option<&'a ValidationFeePolicyV1>,
    validator: AccountId,
}

impl<'a> Desk<'a> {
    /// Both customers nominate the first genesis validator.
    pub fn new(
        ledger: &'a Ledger<'a>,
        binding: &'a ValidationFeeTreasuryPayoutBindingV1,
        policy: Option<&'a ValidationFeePolicyV1>,
    ) -> Result<Self> {
        Ok(Self {
            ledger,
            binding,
            policy,
            validator: nominee(ledger.network)?.account_id(),
        })
    }

    fn payment(&self, owner: AccountId) -> AssetId {
        AssetId::new(self.binding.ds_asset_id.clone(), owner)
    }

    fn xor(&self, owner: AccountId) -> AssetId {
        AssetId::new(self.binding.xor_asset_id.clone(), owner)
    }

    async fn supply(&self, id: &AssetDefinitionId) -> Result<Quantity> {
        read_on_dedicated_thread({
            let reader = self.ledger.admin.client().clone();
            let id = id.clone();
            move || -> Result<_> {
                Ok(reader
                    .query_single(FindAssetDefinitionById::new(id))?
                    .total_quantity()
                    .clone())
            }
        })
        .await
    }

    async fn prepare(&self, staker: &AccountId) -> Result<PublicLanePreparationV1> {
        let deadline = Instant::now() + WAIT;
        let client = self.ledger.admin.client().with_request_deadline(deadline);
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: self.validator.clone(),
                staker: staker.clone(),
                amount: Quantity::one(),
            }),
        };
        committee_read_until(deadline, async || {
            client.nexus().prepare_public_lane_plan(&request).await
        })
        .await?
        .map_err(Into::into)
    }

    /// Read every affected balance between two identical observations of one certified block.
    async fn observe(&self, payer: &AccountId) -> Result<(Books, PublicLaneMonetaryPlanV1)> {
        let deadline = Instant::now() + WAIT;
        loop {
            let before = self.prepare(payer).await?;
            let books = Books {
                payer: self.ledger.balance(self.payment(payer.clone())).await?,
                merchant: self
                    .ledger
                    .balance(self.payment(account(MERCHANT)?))
                    .await?,
                treasury: self
                    .ledger
                    .balance(self.payment(self.binding.treasury_account_id.clone()))
                    .await?,
                reward_pool: self
                    .ledger
                    .balance(self.xor(self.binding.reward_pool_account_id.clone()))
                    .await?,
                stake: before.balances.clone(),
                xor_supply: self.supply(&self.binding.xor_asset_id).await?,
                payment_supply: self.supply(&self.binding.ds_asset_id).await?,
            };
            if self.prepare(payer).await? == before {
                let PublicLanePreparedPlanV1::Monetary(plan) = before.plan else {
                    return Err(eyre!("a deposit was prepared as a reward claim"));
                };
                return Ok((books, plan));
            }
            ensure!(
                Instant::now() < deadline,
                "the ledger kept moving during one balance observation"
            );
        }
    }

    fn quote_request(&self, payment: &Payment<'_>) -> Result<RetailFeeQuoteRequestV1> {
        let merchant = account(MERCHANT)?;
        Ok(RetailFeeQuoteRequestV1 {
            account_id: account(payment.role)?,
            asset_definition_id: self.binding.ds_asset_id.clone(),
            transfers: payment
                .legs
                .iter()
                .map(|amount| RetailFeePaymentLegV1 {
                    destination_account_id: merchant.clone(),
                    amount_minor_units: *amount,
                })
                .collect(),
        })
    }

    /// Ask the node to price one exact payment under the policy this ledger enacted.
    async fn quote(&self, payment: &Payment<'_>) -> Result<RetailFeeAssessmentV1> {
        let deadline = Instant::now() + WAIT;
        let signer = client(self.ledger.network, payment.role)?;
        let response = signer
            .client()
            .with_request_deadline(deadline)
            .account_client()?
            .retail_fee_quote(&self.quote_request(payment)?)
            .await?;
        let policy = self
            .policy
            .ok_or_else(|| eyre!("a fee was quoted without an enacted price"))?;
        ensure!(
            response.policy_hash_hex == hex::encode(policy.policy_hash()?)
                && response.assessment.policy_revision == policy.policy_version,
            "the quote uses another policy than the one Parliament enacted"
        );
        Ok(response.assessment)
    }

    fn deposit(&self, staker: AccountId, plan: PublicLaneMonetaryPlanV1) -> Result<InstructionBox> {
        Ok(BondPublicLaneStake {
            lane_id: LaneId::SINGLE,
            validator: self.validator.clone(),
            staker,
            amount: plan.amount.clone(),
            metadata: validator_terms()?,
            monetary_plan: plan,
        }
        .into())
    }

    /// Sign a payment, with its deposit first so that any later refusal must undo it.
    async fn sign(
        &self,
        payment: &Payment<'_>,
        plan: PublicLaneMonetaryPlanV1,
        assessment: Option<&RetailFeeAssessmentV1>,
    ) -> Result<SignedTransaction> {
        let payer = account(payment.role)?;
        let merchant = account(MERCHANT)?;
        let mut instructions = Vec::with_capacity(payment.legs.len() + 1);
        if payment.deposit {
            instructions.push(self.deposit(payer.clone(), plan)?);
        }
        for amount in &payment.legs {
            instructions.push(
                Transfer::asset_quantity(
                    self.payment(payer.clone()),
                    minor(*amount)?,
                    merchant.clone(),
                )
                .into(),
            );
        }
        let mut metadata = Metadata::default();
        if let Some(assessment) = assessment {
            metadata.insert(
                RETAIL_FEE_ASSESSMENT_METADATA_KEY.parse()?,
                Json::new(assessment.clone()),
            );
        }
        self.ledger
            .sign(
                &client(self.ledger.network, payment.role)?,
                instructions,
                metadata,
            )
            .await
    }

    /// Submit one payment and require exactly its own effect on every observed balance.
    /// Return the assessment it signed.
    async fn pay(
        &self,
        payment: &Payment<'_>,
        price: Price<'_>,
        outcome: Outcome,
    ) -> Result<Option<RetailFeeAssessmentV1>> {
        let payer = account(payment.role)?;
        let (before, plan) = self.observe(&payer).await?;
        let (bonded, escrow) = (plan.amount.clone(), plan.destination_asset.clone());
        // A quote lives for less than a minute, so it is requested only after the slow reads.
        let assessment = match price {
            Price::Unassessed => None,
            Price::Quoted => Some(self.quote(payment).await?),
            Price::Signed(earlier) => Some(earlier.clone()),
        };
        if let (Price::Quoted, Some(quoted), Outcome::Charged(fee)) = (price, &assessment, outcome)
        {
            ensure!(
                quoted.fee_minor == fee,
                "this payment must cost {fee} hundredths: {quoted:?}"
            );
        }
        let transaction = self.sign(payment, plan, assessment.as_ref()).await?;
        let decided = self
            .ledger
            .decide(
                &client(self.ledger.network, payment.role)?,
                transaction,
                match outcome {
                    Outcome::Charged(_) => None,
                    Outcome::Rejected(reason) => Some(reason),
                },
            )
            .await?;
        let effect = match outcome {
            Outcome::Charged(fee) => Effect {
                paid: minor(payment.total())?,
                fee: minor(fee)?,
                bonded: if payment.deposit {
                    bonded
                } else {
                    Quantity::zero()
                },
                burned: decided.burned.clone(),
            },
            Outcome::Rejected(_) => Effect::rejected(decided.burned.clone()),
        };
        ensure!(
            !decided.burned.is_zero(),
            "an included transaction must pay its XOR inclusion fee"
        );
        let expected = before.after(&effect, &self.xor(payer.clone()), &escrow)?;
        let (after, _) = self.observe(&payer).await?;
        ensure!(
            after == expected,
            "the payment changed other balances: expected {expected:?}, found {after:?}"
        );
        Ok(assessment)
    }

    /// Require Torii to refuse a payment whose signed XOR limits cannot cover its inclusion.
    async fn refuse_signed_limits(
        &self,
        payment: &Payment<'_>,
        assessment: Option<&RetailFeeAssessmentV1>,
    ) -> Result<()> {
        let payer = account(payment.role)?;
        let (before, plan) = self.observe(&payer).await?;
        let height = self.ledger.height().await?;
        let signed = self.sign(payment, plan, assessment).await?;
        let mut uncovered = signed.fee_payment_intent().charge_limits().to_vec();
        let nexus = uncovered
            .iter()
            .position(|limit| {
                limit.kind == iroha::data_model::transaction::FeeChargeKind::Nexus
                    && limit.asset_definition_id == self.binding.xor_asset_id
            })
            .ok_or_else(|| eyre!("the quoted payment signs no Nexus XOR limit"))?;
        // Zero is not signable. One micro-XOR is a valid cap below this
        // payment's inclusion fee, so Torii must decide the refusal.
        let cap: Quantity = "0.000001".parse()?;
        ensure!(
            uncovered[nexus].max_amount > cap,
            "the quoted fee must exceed the smallest positive XOR limit"
        );
        let signer = client(self.ledger.network, payment.role)?;
        let mut unfunded = uncovered.clone();
        unfunded[nexus].max_amount = cap;
        uncovered[nexus].asset_definition_id = self.binding.ds_asset_id.clone();
        for (code, altered) in [
            (FeeRejectionCode::SignedLimitExceeded, unfunded),
            (FeeRejectionCode::FeeAssetNotCovered, uncovered),
        ] {
            let mut payload = signed.payload().clone();
            payload.fee_payment =
                FeePaymentIntent::authority(altered, signed.fee_payment_intent().gas_limit());
            let refused = signer.account_client().sign_transaction(payload)?;
            committee_staking_gas::refuse_fee(
                &self.ledger.network.validators()[0],
                &refused,
                &[code],
            )
            .await?;
        }
        ensure!(
            self.ledger.height().await? == height && self.observe(&payer).await?.0 == before,
            "a refused fee limit reached the ledger"
        );
        Ok(())
    }

    /// Fund both customers, nominate, and place deposits that no rule may treat as earnings.
    pub async fn fund(&self) -> Result<()> {
        let founder = &self.ledger.admin;
        let mut grants = Vec::<InstructionBox>::new();
        for role in [INSTITUTION, WALLET] {
            for (asset, amount) in [
                (&self.binding.xor_asset_id, CUSTOMER_XOR),
                (&self.binding.ds_asset_id, CUSTOMER_FUNDS),
            ] {
                grants.push(
                    Transfer::asset_quantity(
                        AssetId::new(asset.clone(), ALICE_ID.clone()),
                        amount,
                        account(role)?,
                    )
                    .into(),
                );
            }
        }
        grants.extend(payout::fund_providers()?);
        grants.push(
            Transfer::asset_quantity(
                self.payment(ALICE_ID.clone()),
                UNRELATED_PAYMENT,
                self.binding.treasury_account_id.clone(),
            )
            .into(),
        );
        grants.push(
            Transfer::asset_quantity(
                self.xor(ALICE_ID.clone()),
                UNRELATED_XOR,
                self.binding.reward_pool_account_id.clone(),
            )
            .into(),
        );
        for batch in grants.chunks(FUNDING_BATCH) {
            self.ledger.submit(founder, batch.to_vec()).await?;
        }
        // Two distinct original nominators, with different principal.
        for (role, deposits) in [(INSTITUTION, 3), (WALLET, 1)] {
            for _ in 0..deposits {
                let payer = account(role)?;
                let (before, plan) = self.observe(&payer).await?;
                let (bonded, escrow) = (plan.amount.clone(), plan.destination_asset.clone());
                let signer = client(self.ledger.network, role)?;
                let transaction = self
                    .ledger
                    .sign(
                        &signer,
                        vec![self.deposit(payer.clone(), plan)?],
                        Metadata::default(),
                    )
                    .await?;
                let decided = self.ledger.decide(&signer, transaction, None).await?;
                let expected = before.after(
                    &Effect {
                        paid: Quantity::zero(),
                        fee: Quantity::zero(),
                        bonded,
                        burned: decided.burned,
                    },
                    &self.xor(payer.clone()),
                    &escrow,
                )?;
                ensure!(
                    self.observe(&payer).await?.0 == expected,
                    "a nomination changed more than its own principal and inclusion fee"
                );
            }
        }
        self.unrelated_deposits_only().await
    }

    /// Nothing but the founder's own deposits may have reached the treasury or reward pool.
    pub async fn unrelated_deposits_only(&self) -> Result<()> {
        let (books, _) = self.observe(&account(INSTITUTION)?).await?;
        ensure!(
            books.treasury == Quantity::from(UNRELATED_PAYMENT)
                && books.reward_pool == Quantity::from(UNRELATED_XOR),
            "a payment before activation funded the treasury or the reward pool: {books:?}"
        );
        Ok(())
    }

    /// Before the published month every payment costs only its XOR inclusion fee.
    pub async fn before_activation(&self) -> Result<()> {
        let pair = Payment::new(INSTITUTION, 2).beside_deposit();
        let unpriced = client(self.ledger.network, INSTITUTION)?
            .client()
            .with_request_deadline(Instant::now() + WAIT)
            .account_client()?
            .retail_fee_quote(&self.quote_request(&pair)?)
            .await;
        require_inactive_policy(unpriced, "no active Parliament fee policy")?;
        self.refuse_signed_limits(&pair, None).await?;
        self.pay(&pair, Price::Unassessed, Outcome::Charged(0))
            .await?;
        // An unaffordable last leg must undo the deposit and the leg before it.
        let mut overdrawn = Payment::new(INSTITUTION, 1).beside_deposit();
        overdrawn.legs.push(CUSTOMER_FUNDS * 100);
        self.pay(&overdrawn, Price::Unassessed, Outcome::Rejected(OVERDRAWN))
            .await?;
        self.refuse_enrollment(NO_PRICE).await?;
        // The largest payment the later allowance needs must fit one transaction. It comes
        // last, so that a wallet that has paid proves the whole step.
        self.pay(
            &Payment::new(WALLET, LARGEST),
            Price::Unassessed,
            Outcome::Charged(0),
        )
        .await?;
        self.unrelated_deposits_only().await
    }

    /// Whether the wallet has already spent any of the funds it was founded with.
    pub async fn paid_before_activation(&self) -> Result<bool> {
        Ok(self.ledger.balance(self.payment(account(WALLET)?)).await?
            != Quantity::from(CUSTOMER_FUNDS))
    }

    async fn wallet_state(
        &self,
    ) -> Result<Option<iroha::data_model::validation_fee::RetailFeeAccountStateV1>> {
        Ok(client(self.ledger.network, WALLET)?
            .client()
            .with_request_deadline(Instant::now() + WAIT)
            .account_client()?
            .retail_fee_status(&account(WALLET)?)
            .await?
            .account_state)
    }

    /// Require the certified refusal of one enrollment, signed by the wallet or its issuer.
    async fn refuse_enrollment_by(
        &self,
        signer: &Client,
        reason: &str,
        phase: PricingPhase,
    ) -> Result<()> {
        let transaction = self
            .ledger
            .sign(signer, vec![enrollment()?], Metadata::default())
            .await?;
        self.ledger
            .decide(signer, transaction, Some(reason))
            .await
            .wrap_err_with(|| format!("an enrollment must be refused with `{reason}`"))?;
        phase.check_after_refusal(self.wallet_state().await)
    }

    /// A wallet cannot grant itself the allowance, and its issuer needs an active price.
    async fn refuse_enrollment(&self, issuer_reason: &str) -> Result<()> {
        self.refuse_enrollment_by(
            &client(self.ledger.network, WALLET)?,
            NOT_ISSUER,
            PricingPhase::Scheduled,
        )
        .await?;
        // Core accepts an already enrolled wallet before checking the price.
        // The certified issuer refusal therefore also rules out a prior enrollment.
        self.refuse_enrollment_by(&self.ledger.admin, issuer_reason, PricingPhase::Scheduled)
            .await
    }

    /// Let the wallet's issuer enroll it once.
    async fn enroll(&self) -> Result<()> {
        if self.wallet_state().await?.is_some() {
            return Ok(());
        }
        self.refuse_enrollment_by(
            &client(self.ledger.network, WALLET)?,
            NOT_ISSUER,
            PricingPhase::Active,
        )
        .await?;
        self.ledger
            .submit(&self.ledger.admin, [enrollment()?])
            .await?;
        let state = self
            .wallet_state()
            .await?
            .ok_or_else(|| eyre!("the issuer's enrollment was not recorded"))?;
        ensure!(
            state.payments_used == 0,
            "a new enrollment must start with its complete allowance"
        );
        Ok(())
    }

    /// Charge both customers under the active price. Each step resumes from ledger state.
    pub async fn charge(&self) -> Result<()> {
        // Every institutional payment pays the posted rate, however many it sends.
        let single = Payment::new(INSTITUTION, 1).beside_deposit();
        let quoted = self.quote(&single).await?;
        ensure!(
            !quoted.retail_enrolled
                && quoted.payments_used_before == 0
                && quoted.fee_minor == RATE_MINOR,
            "an institution must pay the posted rate: {quoted:?}"
        );
        self.refuse_signed_limits(&single, Some(&quoted)).await?;
        self.pay(&single, Price::Unassessed, Outcome::Rejected(UNASSESSED))
            .await?;
        let mut understated = self.quote(&single).await?;
        understated.fee_minor -= 1;
        self.pay(
            &single,
            Price::Signed(&understated),
            Outcome::Rejected(STALE),
        )
        .await?;
        let other_intent = self.quote(&Payment::new(INSTITUTION, 1)).await?;
        let mut redirected = Payment::new(INSTITUTION, 1).beside_deposit();
        redirected.legs[0] += 1;
        self.pay(
            &redirected,
            Price::Signed(&other_intent),
            Outcome::Rejected(STALE),
        )
        .await?;
        self.pay(&single, Price::Quoted, Outcome::Charged(RATE_MINOR))
            .await?;
        self.pay(
            &Payment::new(INSTITUTION, 2),
            Price::Quoted,
            Outcome::Charged(2 * RATE_MINOR),
        )
        .await?;
        self.refuse_unfunded_fee().await?;

        self.enroll().await?;
        // Fill the allowance but for one payment, cross it once, then pay the overage.
        loop {
            let used = self
                .wallet_state()
                .await?
                .ok_or_else(|| eyre!("the wallet lost its enrollment"))?
                .payments_used;
            let (payment, fee) = allowance_step(used);
            let quoted = self
                .pay(&payment, Price::Quoted, Outcome::Charged(fee))
                .await?
                .ok_or_else(|| eyre!("a quoted payment signed no assessment"))?;
            ensure!(
                quoted.retail_enrolled && quoted.payments_used_before == used,
                "the wallet was priced from another allowance than {used}: {quoted:?}"
            );
            if used > INCLUDED {
                // This quote priced a counter that its own payment already moved.
                self.pay(
                    &Payment::new(WALLET, 1).beside_deposit(),
                    Price::Signed(&quoted),
                    Outcome::Rejected(STALE),
                )
                .await?;
                return Ok(());
            }
        }
    }

    /// Principal the payer can cover, with a fee it cannot, must move neither.
    async fn refuse_unfunded_fee(&self) -> Result<()> {
        let (books, _) = self.observe(&account(INSTITUTION)?).await?;
        let available = minor_units(&books.payer)?;
        let mut payment = Payment::new(INSTITUTION, 1).beside_deposit();
        payment.legs[0] = available
            .checked_sub(RATE_MINOR - 1)
            .ok_or_else(|| eyre!("the institution spent its funds"))?;
        self.pay(&payment, Price::Quoted, Outcome::Rejected(UNFUNDED_FEE))
            .await?;
        Ok(())
    }

    /// Read one customer's receipts from one validator and prove each against finality.
    ///
    /// The receipts must form one unbroken chain, and must be exactly the customer's applied
    /// payments that signed an assessment. Returns the hundredths they collected.
    async fn receipts(
        &self,
        peer: &NetworkPeer,
        role: &str,
        history: &History,
    ) -> Result<Vec<RetailFeeReceiptV1>> {
        let owner = account(role)?;
        let reader = peer
            .client_for(&owner, payout::named_key(role)?.private_key().clone())
            .client()
            .with_request_deadline(Instant::now() + WAIT)
            .account_client()?;
        let mut receipts = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = reader
                .retail_fee_receipts(&owner, cursor.as_deref(), 100)
                .await?;
            ensure!(
                page.receipts.len() == page.receipt_proofs.len(),
                "{} returned receipts without their proofs",
                peer.mnemonic()
            );
            for (receipt, proof) in page.receipts.iter().zip(&page.receipt_proofs) {
                let root = history
                    .roots
                    .get(&receipt.recorded_at_height)
                    .ok_or_else(|| eyre!("a receipt names an uncertified height"))?;
                ensure!(
                    proof.verify(*root)
                        && matches!(&proof.record.payload,
                            FeeEvidencePayloadV1::RetailReceipt(proved) if proved == receipt),
                    "{} returned a receipt its certified block does not contain",
                    peer.mnemonic()
                );
            }
            receipts.extend(page.receipts);
            match page.next_receipt_id {
                Some(next) if cursor.as_ref() != Some(&next) => cursor = Some(next),
                Some(_) => return Err(eyre!("the receipt cursor did not advance")),
                None => break,
            }
        }
        receipts.sort_by_key(|receipt| receipt.sequence);
        audit_receipts(&owner, &receipts, history)?;
        Ok(receipts)
    }

    /// Prove the complete charge history on every validator against the signed genesis.
    ///
    /// Return every customer's receipts, each wallet in its own order.
    pub async fn audit(&self) -> Result<Vec<RetailFeeReceiptV1>> {
        let height = self.ledger.height().await?;
        self.ledger.network.ensure_blocks(height).await?;
        let history = self.ledger.history(height).await?;
        let mut agreed = None;
        for peer in self.ledger.network.validators() {
            let mut receipts = self.receipts(peer, INSTITUTION, &history).await?;
            receipts.extend(self.receipts(peer, WALLET, &history).await?);
            ensure!(
                agreed.get_or_insert_with(|| receipts.clone()) == &receipts,
                "{} retained other receipts",
                peer.mnemonic()
            );
        }
        let receipts = agreed.ok_or_else(|| eyre!("the ledger has no validators"))?;
        let collected = receipts
            .iter()
            .try_fold(0_u64, |sum, receipt| {
                sum.checked_add(receipt.collected_minor)
            })
            .ok_or_else(|| eyre!("collected fees overflow"))?;
        let retained = collected
            .checked_sub(
                rewards::Settlement::new(self.ledger, self.binding)
                    .converted_minor()
                    .await?,
            )
            .ok_or_else(|| eyre!("the ledger converted more than its customers paid"))?;
        let treasury = self
            .ledger
            .balance(self.payment(self.binding.treasury_account_id.clone()))
            .await?;
        ensure!(
            treasury == Quantity::from(UNRELATED_PAYMENT).checked_add(&minor(retained)?)?,
            "the treasury must hold the unrelated deposit and every unconverted fee"
        );
        Ok(receipts)
    }
}

/// Recognize the wallet's one-leg overage replay from certified history.
/// A changed destination or amount produces the same refusal as a consumed quote.
pub(super) fn record_replay(
    history: &mut History,
    height: u64,
    transaction: &SignedTransaction,
    signed: &str,
    reason: &TransactionRejectionReason,
) -> Result<()> {
    if !matches!(reason, TransactionRejectionReason::Validation(
        ValidationFail::NotPermitted(message)) if message == STALE)
    {
        return Ok(());
    }
    let quote: RetailFeeAssessmentV1 = norito::json::from_str(signed)?;
    if !quote.retail_enrolled
        || quote.payments_used_before <= INCLUDED
        || quote.qualifying_payments != 1
        || quote.fee_minor != RATE_MINOR
        || &quote.account_id != transaction.authority()
        || quote.account_id != account(WALLET)?
    {
        return Ok(());
    }
    let Executable::Instructions(instructions) = transaction.instructions() else {
        return Ok(());
    };
    // The new deposit has its own plan and is outside the quoted payment intent.
    let leg = match instructions.as_ref() {
        [leg] => leg,
        [bond, leg] if bond.as_any().is::<BondPublicLaneStake>() => leg,
        _ => return Ok(()),
    };
    let transfer = match leg.as_any().downcast_ref::<TransferBox>() {
        Some(TransferBox::Asset(payment)) => payment,
        _ => {
            let Some(payment) = leg
                .as_any()
                .downcast_ref::<Transfer<Asset, Quantity, Account>>()
            else {
                return Ok(());
            };
            payment
        }
    };
    if transfer.source.account() != transaction.authority() {
        return Ok(());
    }
    let request = RetailFeeQuoteRequestV1 {
        account_id: quote.account_id.clone(),
        asset_definition_id: transfer.source.definition().clone(),
        transfers: vec![RetailFeePaymentLegV1 {
            destination_account_id: transfer.destination.clone(),
            amount_minor_units: minor_units(&transfer.object)?,
        }],
    };
    let replay_hash = *transaction.hash().as_ref();
    if request.intent_hash().map_err(|error| eyre!(error))? == quote.intent_hash
        && let Some((_, paid)) = history.assessed.iter_mut().find(|(hash, paid)| {
            **hash != replay_hash
                && paid.height < height
                && &paid.payer == transaction.authority()
                && paid.assessment == quote
        })
    {
        paid.replay_refused = true;
    }
    Ok(())
}

/// Month of the newest payment, once that month holds every kind of charge.
///
/// That is a single and a double institutional payment, a wallet's included, crossing and
/// overage payments, and a refused wallet payment that signed a consumed quote.
pub fn charged_month(history: &History) -> Result<Option<u64>> {
    let wallet = account(WALLET)?;
    let institution = account(INSTITUTION)?;
    let Some((month, revision)) = history
        .assessed
        .values()
        .map(|payment| {
            (
                payment.assessment.billing_month_start_ms,
                payment.assessment.policy_revision,
            )
        })
        .max()
    else {
        return Ok(None);
    };
    let paid = |owner: &AccountId, matches: &dyn Fn(&RetailFeeAssessmentV1) -> bool| {
        history.assessed.values().any(|payment| {
            &payment.payer == owner
                && &payment.assessment.account_id == owner
                && payment.assessment.billing_month_start_ms == month
                && payment.assessment.policy_revision == revision
                && matches(&payment.assessment)
        })
    };
    let institutional = |count| {
        paid(&institution, &|quote| {
            !quote.retail_enrolled
                && quote.qualifying_payments == count
                && quote.fee_minor == count * RATE_MINOR
        })
    };
    let enrolled = |crosses: bool| {
        paid(&wallet, &|quote| {
            quote.retail_enrolled
                && quote.qualifying_payments > 0
                && quote.payments_used_before < INCLUDED
                && quote
                    .payments_used_before
                    .checked_add(quote.qualifying_payments)
                    .is_some_and(|after| (after > INCLUDED) == crosses)
        })
    };
    let complete = institutional(1)
        && institutional(2)
        && enrolled(false)
        && enrolled(true)
        && history.assessed.values().any(|payment| {
            payment.replay_refused
                && payment.payer == wallet
                && payment.assessment.billing_month_start_ms == month
                && payment.assessment.policy_revision == revision
        });
    Ok(complete.then_some(month))
}

/// The issuer-only instruction that gives the wallet its monthly allowance.
fn enrollment() -> Result<InstructionBox> {
    Ok(SetKeyValue::account(
        account(WALLET)?,
        RETAIL_FEE_ENROLLMENT_METADATA_KEY.parse()?,
        Json::new(true),
    )
    .into())
}

/// The next payment of an enrolled wallet that used `used` payments, and its exact fee.
fn allowance_step(used: u64) -> (Payment<'static>, u64) {
    match (INCLUDED - 1).checked_sub(used) {
        Some(0) => (Payment::new(WALLET, 2).beside_deposit(), RATE_MINOR),
        Some(open) => (Payment::new(WALLET, open.min(LARGEST)), 0),
        None => (Payment::new(WALLET, 1), RATE_MINOR),
    }
}

/// Exact hundredths of one payment-currency balance.
pub fn minor_units(amount: &Quantity) -> Result<u64> {
    let text = amount.to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    ensure!(
        fraction.len() <= 2,
        "{text} is finer than the payment currency"
    );
    format!("{whole}{fraction:0<2}").parse().map_err(Into::into)
}

/// Require an unbroken receipt chain that covers exactly the customer's assessed payments.
fn audit_receipts(
    owner: &AccountId,
    receipts: &[RetailFeeReceiptV1],
    history: &History,
) -> Result<()> {
    let mut previous = None;
    let mut receipted = BTreeSet::new();
    for (index, receipt) in receipts.iter().enumerate() {
        ensure!(
            &receipt.account_id == owner
                && &receipt.wallet_id == owner
                && receipt.sequence == u64::try_from(index)? + 1
                && receipt.previous_receipt_hash == previous
                && receipt.collected_minor.checked_add(receipt.waived_minor)
                    == Some(receipt.scheduled_minor),
            "receipt {} breaks the wallet's chain",
            receipt.sequence
        );
        previous = Some(retail_fee_receipt_chain_hash_v1(receipt).map_err(|error| eyre!(error))?);
        if receipt.kind == RetailFeeReceiptKindV1::Maintenance {
            ensure!(
                receipt.source_transaction_hash.is_none() && receipt.assessment.is_none(),
                "monthly maintenance cannot name a payment"
            );
            continue;
        }
        let hash = receipt
            .source_transaction_hash
            .ok_or_else(|| eyre!("a payment receipt names no transaction"))?;
        let assessed = history
            .assessed
            .get(&hash)
            .ok_or_else(|| eyre!("a receipt names no certified assessed payment"))?;
        ensure!(
            assessed.height == receipt.recorded_at_height
                && &assessed.payer == owner
                && receipt.assessment.as_ref() == Some(&assessed.assessment)
                && receipt.billing_month_start_ms == assessed.assessment.billing_month_start_ms
                && receipt.policy_revision == assessed.assessment.policy_revision
                && receipt.collected_minor == assessed.assessment.fee_minor
                && receipt.waived_minor == 0
                && receipt.payment_count == assessed.assessment.qualifying_payments
                && receipted.insert(hash),
            "receipt {} differs from its signed payment",
            receipt.sequence
        );
    }
    let signed = history
        .assessed
        .iter()
        .filter(|(_, payment)| &payment.payer == owner)
        .map(|(hash, _)| *hash)
        .collect::<BTreeSet<_>>();
    ensure!(
        receipted == signed,
        "an applied payment has no receipt, or a receipt has no payment"
    );
    Ok(())
}

/// Genesis validator both customers nominate.
pub fn nominee(network: &Network) -> Result<&NetworkPeer> {
    network
        .validators()
        .iter()
        .min_by_key(|peer| peer.mnemonic().to_owned())
        .ok_or_else(|| eyre!("the ledger has no validators"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_policy_requires_the_exact_quote_refusal() -> Result<()> {
        let message = "no active Parliament fee policy";
        let envelope =
            iroha_torii_shared::ErrorEnvelope::new("retail_fee_quote_unavailable", message);
        let body = norito::json::to_string(&envelope)?;
        let conflict = format!("Native retail fee read failed: 409 Conflict {body}");
        require_inactive_policy::<()>(Err(eyre!(conflict.clone())), message)?;
        ensure!(require_inactive_policy(Ok(()), message).is_err());
        for wrong in [
            "transport timeout".to_owned(),
            "Native retail fee read failed: 409 Conflict malformed".to_owned(),
            conflict.replace("409 Conflict", "503 Service Unavailable"),
            conflict.replace("retail_fee_quote_unavailable", "another_error"),
            conflict.replace(message, "fee policy is not active"),
        ] {
            ensure!(require_inactive_policy::<()>(Err(eyre!(wrong)), message).is_err());
        }
        Ok(())
    }

    #[test]
    fn refused_enrollment_checks_the_status_for_its_pricing_phase() -> Result<()> {
        let envelope = iroha_torii_shared::ErrorEnvelope::new(
            "retail_fee_quote_unavailable",
            "fee policy is not active",
        );
        let body = norito::json::to_string(&envelope)?;
        let inactive = || Err(eyre!("Native retail fee read failed: 409 Conflict {body}"));
        PricingPhase::Scheduled.check_after_refusal(inactive())?;
        ensure!(
            PricingPhase::Scheduled
                .check_after_refusal(Ok(None))
                .is_err()
        );
        ensure!(
            PricingPhase::Scheduled
                .check_after_refusal(Err(eyre!("timeout")))
                .is_err()
        );
        ensure!(
            PricingPhase::Active
                .check_after_refusal(inactive())
                .is_err()
        );
        PricingPhase::Active.check_after_refusal(Ok(None))?;
        let state = iroha::data_model::validation_fee::RetailFeeAccountStateV1::enroll(
            account(WALLET)?,
            1_802_000_000_000,
            0,
        )
        .map_err(|error| eyre!(error))?;
        ensure!(
            PricingPhase::Active
                .check_after_refusal(Ok(Some(state)))
                .is_err()
        );
        Ok(())
    }

    fn quantity(text: &str) -> Quantity {
        text.parse().expect("test quantity")
    }

    fn books() -> Result<(Books, AssetId, AssetId)> {
        let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
        let purse = AssetId::new(xor.clone(), account(INSTITUTION)?);
        let escrow = AssetId::new(xor, account(MERCHANT)?);
        let row = |asset: &AssetId, balance: &str, reserved: &str| PublicLanePreparationBalanceV1 {
            asset: asset.clone(),
            balance: quantity(balance),
            stake_reserved: quantity(reserved),
            rewards_reserved: Quantity::zero(),
        };
        Ok((
            Books {
                payer: quantity("10"),
                merchant: quantity("1"),
                treasury: quantity("7"),
                reward_pool: quantity("5"),
                stake: vec![row(&purse, "20", "0"), row(&escrow, "1000", "1000")],
                xor_supply: quantity("2000"),
                payment_supply: quantity("100"),
            },
            purse,
            escrow,
        ))
    }

    #[test]
    fn a_paid_deposit_moves_principal_fee_stake_and_burn_exactly_once() -> Result<()> {
        let (before, purse, escrow) = books()?;
        let after = before.after(
            &Effect {
                paid: quantity("2"),
                fee: quantity("0.1"),
                bonded: quantity("1"),
                burned: quantity("0.25"),
            },
            &purse,
            &escrow,
        )?;
        ensure!(
            after.payer == quantity("7.9")
                && after.merchant == quantity("3")
                && after.treasury == quantity("7.1")
                && after.reward_pool == before.reward_pool
                && after.payment_supply == before.payment_supply
                && after.xor_supply == quantity("1999.75")
        );
        ensure!(
            after.stake[0].balance == quantity("18.75")
                && after.stake[1].balance == quantity("1001")
                && after.stake[1].stake_reserved == quantity("1001")
        );
        ensure!(
            after
                .payer
                .checked_add(&after.merchant)?
                .checked_add(&after.treasury)?
                == before
                    .payer
                    .checked_add(&before.merchant)?
                    .checked_add(&before.treasury)?,
            "a payment only moves the payment currency"
        );
        Ok(())
    }

    #[test]
    fn a_rejected_payment_changes_only_the_burned_xor() -> Result<()> {
        let (before, purse, escrow) = books()?;
        let after = before.after(&Effect::rejected(quantity("0.25")), &purse, &escrow)?;
        let mut expected = before.clone();
        expected.stake[0].balance = quantity("19.75");
        expected.xor_supply = quantity("1999.75");
        ensure!(after == expected);
        ensure!(
            before
                .after(&Effect::rejected(quantity("21")), &purse, &escrow)
                .is_err(),
            "a burn cannot exceed the payer's balance"
        );
        ensure!(
            before
                .after(&Effect::rejected(quantity("1")), &purse, &purse)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn the_allowance_is_filled_crossed_and_exceeded_from_any_resumed_count() -> Result<()> {
        let tariff = RetailFeeScheduleV1::default();
        ensure!(u64::from(tariff.included_payments) == INCLUDED);
        for start in 0..=60_u64 {
            let mut used = start;
            let mut crossed = false;
            for _ in 0..8 {
                let (payment, fee) = allowance_step(used);
                let count = u64::try_from(payment.legs.len())?;
                ensure!((1..=LARGEST).contains(&count));
                ensure!(Ok(fee) == tariff.payment_fee(used, count));
                crossed |= used < INCLUDED && used + count > INCLUDED;
                if used > INCLUDED {
                    break;
                }
                used += count;
            }
            ensure!(used > INCLUDED && (crossed || start >= INCLUDED));
        }
        Ok(())
    }

    /// The charge runs a month after its harness was built, so its refusals are pinned here.
    #[test]
    fn expected_refusals_are_the_texts_the_node_gives() -> Result<()> {
        let node = include_str!("../../../../crates/iroha_core/src/retail_fee.rs");
        for reason in [STALE, UNASSESSED, UNFUNDED_FEE, NOT_ISSUER, NO_PRICE] {
            ensure!(node.contains(reason), "the node no longer says `{reason}`");
        }
        Ok(())
    }

    #[test]
    fn the_largest_payment_fits_the_signed_source_policy() -> Result<()> {
        let intrinsic = iroha_data_model::parameter::FastpqSourcePolicyV1::bootstrap().intrinsic;
        // Its deposit, its validation fee and its XOR inclusion fee move balances too.
        ensure!(
            LARGEST + 3 <= u64::from(intrinsic.max_deltas.min(intrinsic.max_transcripts)),
            "one signed payment exceeds the network's own source ceiling"
        );
        Ok(())
    }

    #[test]
    fn payment_amounts_convert_without_rounding() -> Result<()> {
        for amount in [0, 1, 10, 99, 100, 101, 100_000] {
            ensure!(minor_units(&minor(amount)?)? == amount);
        }
        ensure!(minor_units(&quantity("0.001")).is_err());
        Ok(())
    }

    fn receipt(
        owner: &AccountId,
        sequence: u64,
        previous: Option<[u8; 32]>,
        hash: [u8; 32],
        assessment: &RetailFeeAssessmentV1,
    ) -> RetailFeeReceiptV1 {
        RetailFeeReceiptV1 {
            wallet_id: owner.clone(),
            sequence,
            previous_receipt_hash: previous,
            receipt_id: hash,
            account_id: owner.clone(),
            kind: RetailFeeReceiptKindV1::Payment,
            billing_month_start_ms: assessment.billing_month_start_ms,
            policy_revision: assessment.policy_revision,
            policy_hash: [3; 32],
            scheduled_minor: assessment.fee_minor,
            collected_minor: assessment.fee_minor,
            waived_minor: 0,
            payment_count: assessment.qualifying_payments,
            source_transaction_hash: Some(hash),
            effective_at_ms: None,
            recorded_at_height: 40 + sequence,
            assessment: Some(assessment.clone()),
        }
    }

    #[test]
    fn resumed_charging_requires_the_same_paid_quote_and_transfer_in_one_month() -> Result<()> {
        use iroha::data_model::transaction::{FeeChargeKind, FeeChargeLimit, TransactionBuilder};
        init_instruction_registry();
        let (month, next_month) =
            honiara_month_bounds(1_802_000_000_000).map_err(|error| eyre!(error))?;
        let wallet = account(WALLET)?;
        let merchant = account(MERCHANT)?;
        let asset = payout::payment_asset()?;
        let request = RetailFeeQuoteRequestV1 {
            account_id: wallet.clone(),
            asset_definition_id: asset.clone(),
            transfers: vec![RetailFeePaymentLegV1 {
                destination_account_id: merchant.clone(),
                amount_minor_units: LEG_MINOR,
            }],
        };
        let quote = RetailFeeAssessmentV1 {
            account_id: wallet.clone(),
            retail_enrolled: true,
            billing_month_start_ms: month,
            policy_revision: 1,
            payments_used_before: INCLUDED + 1,
            qualifying_payments: 1,
            fee_minor: RATE_MINOR,
            state_commitment: [1; 32],
            intent_hash: request.intent_hash().map_err(|error| eyre!(error))?,
            expires_at_ms: month + 50_000,
        };
        let mut history = History::default();
        ensure!(charged_month(&history)?.is_none());
        for (id, role, used, count, fee) in [
            (1, INSTITUTION, 0, 1, RATE_MINOR),
            (2, INSTITUTION, 0, 2, 2 * RATE_MINOR),
            (3, WALLET, 0, 1, 0),
            (4, WALLET, INCLUDED - 1, 2, RATE_MINOR),
        ] {
            let payer = account(role)?;
            history.assessed.insert(
                [id; 32],
                AssessedPayment {
                    height: u64::from(id),
                    assessment: RetailFeeAssessmentV1 {
                        account_id: payer.clone(),
                        retail_enrolled: role == WALLET,
                        payments_used_before: used,
                        qualifying_payments: count,
                        fee_minor: fee,
                        ..quote.clone()
                    },
                    payer,
                    replay_refused: false,
                },
            );
        }
        let key = payout::named_key(WALLET)?;
        let sign = |nonce: u32,
                    signed: &RetailFeeAssessmentV1,
                    amount: u64,
                    deposit: bool|
         -> Result<SignedTransaction> {
            let mut metadata = Metadata::default();
            metadata.insert(
                RETAIL_FEE_ASSESSMENT_METADATA_KEY.parse()?,
                Json::new(signed.clone()),
            );
            let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, TAIRA_XOR.parse()?, 2_u64.into());
            let mut builder = TransactionBuilder::new(
                payout::test_network_id(),
                wallet.clone(),
                FeePaymentIntent::authority(vec![limit], None),
            );
            builder.set_nonce(nonce.try_into()?);
            let mut instructions = Vec::<InstructionBox>::new();
            if deposit {
                let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
                let validator = account("validator")?;
                instructions.push(
                    BondPublicLaneStake {
                        lane_id: LaneId::SINGLE,
                        validator,
                        staker: wallet.clone(),
                        amount: Quantity::one(),
                        metadata: validator_terms()?,
                        monetary_plan: PublicLaneMonetaryPlanV1 {
                            network_scope: PublicLaneMonetaryScopeV1::Network(
                                payout::test_network_id(),
                            ),
                            valid_until_height: 100,
                            source_asset: AssetId::new(xor.clone(), wallet.clone()),
                            destination_asset: AssetId::new(xor, account("escrow")?),
                            amount: Quantity::one(),
                            precondition: PublicLaneMonetaryPreconditionV1::Bond(
                                PublicLaneMonetaryBondV1 {
                                    peer_id: PeerId::new(
                                        payout::named_key("peer")?.public_key().clone(),
                                    ),
                                    activation_height: 80,
                                },
                            ),
                        },
                    }
                    .into(),
                );
            }
            instructions.push(
                Transfer::asset_quantity(
                    AssetId::new(asset.clone(), wallet.clone()),
                    minor(amount)?,
                    merchant.clone(),
                )
                .into(),
            );
            Ok(builder
                .with_metadata(metadata)
                .with_instructions(instructions)
                .try_sign(key.private_key())?)
        };
        let denied = |message: &str| {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message.to_owned()))
        };
        let stale = denied(STALE);
        let original = sign(1, &quote, LEG_MINOR, false)?;
        let replay = sign(2, &quote, LEG_MINOR, true)?;
        history.record_transaction(9, &replay, Some(&stale))?;
        history.record_transaction(10, &original, None)?;
        history.record_transaction(10, &replay, Some(&stale))?;
        history.record_transaction(11, &original, Some(&stale))?;
        history.record_transaction(
            12,
            &replay,
            Some(&denied(
                "retail fee assessment expired or has invalid lifetime",
            )),
        )?;
        history.record_transaction(13, &sign(3, &quote, LEG_MINOR + 1, true)?, Some(&stale))?;
        let mut changed = quote.clone();
        changed.state_commitment[0] ^= 1;
        history.record_transaction(14, &sign(4, &changed, LEG_MINOR, true)?, Some(&stale))?;
        ensure!(charged_month(&history)?.is_none());
        history.record_transaction(15, &sign(5, &quote, LEG_MINOR, true)?, Some(&stale))?;
        ensure!(charged_month(&history)? == Some(month));
        // A transfer to oneself consumes no allowance and proves no included payment.
        let mut included = history.assessed.remove(&[3; 32]).expect("included payment");
        included.assessment.qualifying_payments = 0;
        history.assessed.insert([3; 32], included);
        ensure!(charged_month(&history)?.is_none());
        history
            .assessed
            .get_mut(&[3; 32])
            .expect("included payment")
            .assessment
            .qualifying_payments = 1;
        ensure!(charged_month(&history)? == Some(month));
        let single = history
            .assessed
            .get_mut(&[1; 32])
            .expect("institution payment");
        single.payer = wallet;
        ensure!(charged_month(&history)?.is_none());
        let single = history
            .assessed
            .get_mut(&[1; 32])
            .expect("institution payment");
        single.payer = account(INSTITUTION)?;
        single.assessment.policy_revision += 1;
        ensure!(charged_month(&history)?.is_none());
        let single = history
            .assessed
            .get_mut(&[1; 32])
            .expect("institution payment");
        single.assessment.policy_revision = quote.policy_revision;
        single.assessment.billing_month_start_ms = next_month;
        ensure!(charged_month(&history)?.is_none());
        Ok(())
    }

    #[test]
    fn receipts_must_cover_exactly_the_assessed_payments() -> Result<()> {
        let owner = account(INSTITUTION)?;
        let (month, next_month) =
            honiara_month_bounds(1_802_000_000_000).map_err(|error| eyre!(error))?;
        let assessment = RetailFeeAssessmentV1 {
            account_id: owner.clone(),
            retail_enrolled: false,
            billing_month_start_ms: month,
            policy_revision: 1,
            payments_used_before: 0,
            qualifying_payments: 1,
            fee_minor: RATE_MINOR,
            state_commitment: [1; 32],
            intent_hash: [2; 32],
            expires_at_ms: month + 1,
        };
        let first = receipt(&owner, 1, None, [0x11; 32], &assessment);
        let link = retail_fee_receipt_chain_hash_v1(&first).map_err(|error| eyre!(error))?;
        let second = receipt(&owner, 2, Some(link), [0x12; 32], &assessment);
        let mut history = History::default();
        for receipt in [&first, &second] {
            history.assessed.insert(
                receipt.source_transaction_hash.expect("payment"),
                AssessedPayment {
                    height: receipt.recorded_at_height,
                    replay_refused: false,
                    payer: owner.clone(),
                    assessment: assessment.clone(),
                },
            );
        }
        let complete = [first.clone(), second.clone()];
        audit_receipts(&owner, &complete, &history)?;
        ensure!(
            audit_receipts(&owner, &complete[..1], &history).is_err(),
            "a hidden receipt must be noticed"
        );
        ensure!(audit_receipts(&owner, &complete[1..], &history).is_err());
        // Only change the last receipt. No later chain link can mask the month mismatch.
        let mut shifted = complete.clone();
        shifted[1].billing_month_start_ms = next_month;
        ensure!(
            audit_receipts(&owner, &shifted, &history).is_err(),
            "a payment receipt must use the month its payer signed"
        );
        let mut revised = complete.clone();
        revised[1].policy_revision += 1;
        ensure!(
            audit_receipts(&owner, &revised, &history).is_err(),
            "a payment receipt must use the policy revision its payer signed"
        );
        let mut overcharged = complete.clone();
        overcharged[1].collected_minor += 1;
        overcharged[1].scheduled_minor += 1;
        ensure!(audit_receipts(&owner, &overcharged, &history).is_err());
        history.assessed.remove(&[0x12; 32]);
        ensure!(
            audit_receipts(&owner, &complete, &history).is_err(),
            "a receipt without a certified payment must be noticed"
        );
        Ok(())
    }
}
