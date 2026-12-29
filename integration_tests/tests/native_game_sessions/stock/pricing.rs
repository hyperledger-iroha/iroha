//! Fee schedules for disposable Stock networks. The reduced rates are
//! set at test genesis or during an isolated rollback exercise.
use super::*;
use iroha_data_model::block::consensus::RootFeePolicy;

/// Change only the two metered rates in the disposable network's tariff.
pub(super) fn reduced_tariff(mut policy: RootFeePolicy) -> Result<RootFeePolicy> {
    ensure!(
        policy.base_fee.is_zero() && policy.per_byte_fee.is_zero(),
        "unexpected fixed or per-byte rate in the isolated fee fixture"
    );
    policy.per_gas_unit_fee = "0.000000005".parse()?;
    policy.per_instruction_fee = "0.0001".parse()?;
    Ok(policy)
}

fn browser_tariff(mut policy: RootFeePolicy) -> Result<RootFeePolicy> {
    policy.base_fee = Quantity::zero();
    policy.per_byte_fee = Quantity::zero();
    policy.per_instruction_fee = Quantity::zero();
    policy.per_gas_unit_fee = "0.000111111".parse()?;
    Ok(policy)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pricing {
    Standard,
    OneXor,
    // Keep the original 3 XOR stake. The wallet independently caps any
    // claim up to 8 XOR, including this fixture's 6 XOR deferred payout.
    DeferredDesktop,
}

impl Pricing {
    pub(super) fn stake(self) -> u32 {
        match self {
            Self::Standard | Self::DeferredDesktop => custody::STAKE,
            Self::OneXor => 1,
        }
    }

    pub(super) fn prize(self) -> u32 {
        2 * self.stake()
    }

    pub(super) fn configure(self, builder: NetworkBuilder) -> Result<NetworkBuilder> {
        if self == Self::Standard {
            return Ok(builder);
        }
        let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        policy.fee_sink_account_id = ALICE_ID.clone();
        // These two private browser gates exercise the owner's gas-only test tariff.
        let policy = browser_tariff(policy)?;
        Ok(
            builder.with_genesis_instruction(SetParameter::new(Parameter::Custom(
                policy.into_custom_parameter()?,
            ))),
        )
    }

    pub(super) fn check(self, amount: &Quantity) -> Result<()> {
        let limit = match self {
            Self::Standard => Quantity::from(1_000_000_u32),
            Self::OneXor | Self::DeferredDesktop => "0.690999309".parse()?,
        };
        ensure!(
            !amount.is_zero() && *amount <= limit,
            "Stock charge {amount} outside (0, {limit}]"
        );
        Ok(())
    }

    pub(super) async fn prepare(
        self,
        client: &Client,
        instruction: impl Into<InstructionBox>,
    ) -> Result<SignedTransaction> {
        prepare_checked_instruction(client, instruction, fees(), |intent| {
            let [charge] = intent.charge_limits() else {
                return Err(eyre!("expected one Stock charge"));
            };
            ensure!(
                charge.kind == FeeChargeKind::Nexus
                    && charge.asset_definition_id
                        == iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
                            .parse::<AssetDefinitionId>()?,
                "wrong Stock charge currency"
            );
            self.check(&charge.max_amount)
        })
        .await
    }

    pub(super) async fn submit(
        self,
        client: &Client,
        instruction: impl Into<InstructionBox>,
    ) -> Result<()> {
        let approved = self.prepare(client, instruction).await?;
        let hash = client
            .account_client()
            .submit_transaction_and_wait(&approved)
            .await?;
        ensure!(hash == approved.hash(), "unexpected Stock transaction");
        Ok(())
    }
}

#[test]
fn one_xor_bounds_each_approved_transaction() -> Result<()> {
    let policy = browser_tariff(iroha_config::parameters::defaults::nexus::fees::genesis_policy())?;
    ensure!(
        policy.base_fee.is_zero()
            && policy.per_byte_fee.is_zero()
            && policy.per_instruction_fee.is_zero()
            && policy.per_gas_unit_fee == "0.000111111".parse::<Quantity>()?
    );
    let key = test_key(82)?;
    let controller = iroha_data_model::account::AccountController::single(key.public_key().clone());
    let encoded = controller.encode().len();
    ensure!(
        encoded <= 4096,
        "first controller exceeds private allowance"
    );
    eprintln!(
        "Stock controller {encoded} bytes, {} gas on first use",
        encoded + 64
    );
    let pricing = Pricing::OneXor;
    ensure!(pricing.stake() == 1 && pricing.prize() == 2);
    pricing.check(&"0.690999309".parse()?)?;
    for value in ["0", "0.69099931", "1.8002", "61.1002"] {
        ensure!(pricing.check(&value.parse()?).is_err());
    }
    for three in [Pricing::Standard, Pricing::DeferredDesktop] {
        ensure!(three.stake() == 3 && three.prize() == 6);
    }
    Pricing::DeferredDesktop.check(&"0.690999309".parse()?)?;
    ensure!(
        Pricing::DeferredDesktop
            .check(&"0.69099931".parse()?)
            .is_err()
    );
    Pricing::Standard.check(&"61.1002".parse()?)
}
