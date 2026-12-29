//! A real pipeline-gas transfer beside a self-bond and a Global Nexus burn.
//! This network has no retail pricing registry or reward conversion.

use super::*;
use iroha::{
    client::AccountTransactionDraft,
    data_model::{
        asset::AssetBalancePolicy,
        block::consensus::{NexusFeeSettlementV1, RootFeePolicy, SumeragiRootScope},
        isi::staking::BondPublicLaneStake,
        nexus::{
            FeeDebitSource, FeeRejectionCode, PublicLanePreparationBalanceV1,
            PublicLanePreparationOperationV1, PublicLanePreparationRequestV1,
            PublicLanePreparationV1, PublicLanePrepareBondV1, PublicLanePreparedPlanV1,
        },
        parameter::CustomParameter,
        transaction::{FeeChargeKind, FeeChargeLimit},
    },
};
use iroha_primitives::json::Json;
use iroha_test_samples::BOB_ID;

const RATE: u64 = 2;
const ISSUED: u64 = 1_000_000;
const GAS_BUDGET: u64 = 10_000;

struct Charges {
    root: RootFeePolicy,
    gas: AssetDefinitionId,
    receiver: AccountId,
}

impl Charges {
    fn for_self_bond() -> Result<Self> {
        // Keep the fixed burn distinct from the one-XOR bond. Only the separate
        // pipeline gas asset varies with metered work, including controller writes.
        Ok(Self {
            root: RootFeePolicy {
                fee_sink_account_id: ALICE_ID.clone(),
                base_fee: Quantity::zero(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: "0.001".parse()?,
                per_gas_unit_fee: Quantity::zero(),
                ..defaults::nexus::fees::genesis_policy()
            },
            gas: AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::try_new("universal", "universal")?,
                "gas".parse()?,
            ),
            receiver: BOB_ID.clone(),
        })
    }

    fn genesis(&self) -> Result<NetworkBuilder> {
        let npos = SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(EPOCH).unwrap(),
            min_self_bond: 1_000_u64.into(),
            evidence_horizon_blocks: EPOCH * 2,
            slashing_delay_blocks: SLASHING_DELAY,
            ..SumeragiNposParameters::default()
        };
        npos.validate().map_err(|error| eyre!(error))?;
        let xor = &self.root.fee_asset_id;
        ensure!(xor == &npos.xor_asset_definition_id && xor != &self.gas);
        let mut builder = NetworkBuilder::new()
            .with_peers(4)
            .with_auto_populated_trusted_peers()
            .with_npos_consensus()
            .with_npos_genesis_bootstrap(npos.min_self_bond.clone())
            .with_genesis_staking_policy(committee_slashing::signed_policy(xor))
            .with_config_layer(|layer| {
                // Require original-block replay at both the restart and the offline check.
                layer.write(["snapshot", "mode"], "disabled");
            })
            .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
                SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
            )))
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(
                npos.into_custom_parameter(),
            )))
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(
                self.root.clone().into_custom_parameter()?,
            )));
        for (name, value) in [
            (
                "ivm_gas_tech_account_id",
                norito::json!(self.receiver.to_string()),
            ),
            (
                "ivm_gas_accepted_assets",
                norito::json::Value::Array(vec![self.gas.canonical_address().into()]),
            ),
            (
                "ivm_gas_units_per_gas",
                norito::json!([{
                    "asset": (self.gas.canonical_address()), "units_per_gas": RATE,
                    "twap_local_per_xor": "1", "liquidity_profile": "tier2", "volatility_class": "stable"
                }]),
            ),
        ] {
            builder = builder.with_genesis_instruction(SetParameter::new(Parameter::Custom(
                CustomParameter::new(name.parse()?, Json::new(value)),
            )));
        }
        Ok(builder.with_genesis_post_bootstrap_isi(vec![
            Register::asset_definition(AssetDefinition::numeric(
                self.gas.clone(),
                "Pipeline gas",
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
            Mint::asset_quantity(ISSUED, AssetId::new(self.gas.clone(), ALICE_ID.clone())).into(),
        ]))
    }

    fn intent(&self, gas: Quantity) -> FeePaymentIntent {
        FeePaymentIntent::authority(
            vec![
                FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    self.root.fee_asset_id.clone(),
                    self.root.per_instruction_fee.clone(),
                ),
                FeeChargeLimit::new(FeeChargeKind::PipelineGas, self.gas.clone(), gas),
            ],
            None,
        )
    }

    fn verify_payment(
        &self,
        block: &CertifiedBlock,
        tx: &SignedTransaction,
        payer: &AccountId,
    ) -> Result<Quantity> {
        verify_paid_input(block, &self.root.fee_asset_id, tx, None)?;
        let Executable::Instructions(instructions) = tx.instructions() else {
            return Err(eyre!(
                "staking fee test expected a direct signed instruction"
            ));
        };
        ensure!(instructions.len() == 1 && tx.authority() == payer);
        let receipt = block
            .block()
            .network_output_at(0)
            .and_then(|(_, output)| output.result.nexus_fee_receipt())
            .ok_or_else(|| eyre!("missing certified Nexus burn"))?;
        // A first signature can also pay for its controller record. The certified
        // meter includes that write in addition to the instruction itself.
        let minimum =
            iroha_core::gas::meter_instruction(&instructions[0], &iroha_core::gas::DEFAULT_ZK_GAS)
                .map_err(|error| eyre!("meter staking input: {error:?}"))?;
        let gas = Quantity::from(u128::from(receipt.schedule.gas_used) * u128::from(RATE));
        ensure!(
            receipt.debit_source == FeeDebitSource::Account(payer.clone())
                && receipt.settlement == NexusFeeSettlementV1::Burn
                && !receipt.fee_amount.is_zero()
                && receipt.fee_amount == self.root.per_instruction_fee
                && receipt.schedule.per_instruction_fee == self.root.per_instruction_fee
                && receipt.schedule.instruction_count == 1
                && receipt.schedule.base_fee.is_zero()
                && receipt.schedule.per_byte_fee.is_zero()
                && receipt.schedule.per_gas_unit_fee.is_zero()
                && receipt.schedule.gas_used >= minimum
                && tx.fee_payment_intent() == &self.intent(gas.clone())
                && !gas.is_zero(),
            "certified fee schedule or burn differs from the signed two-asset policy"
        );
        Ok(gas)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    stake: PublicLanePreparationV1,
    xor_supply: Quantity,
    gas_supply: Quantity,
    funder: Quantity,
    operator: Quantity,
    receiver: Quantity,
}

impl Snapshot {
    fn xor(&self, asset: &AssetId) -> Result<&PublicLanePreparationBalanceV1> {
        self.stake
            .balances
            .iter()
            .find(|row| &row.asset == asset)
            .ok_or_else(|| eyre!("missing staking balance for {asset}"))
    }

    fn verify_gas(&self) -> Result<()> {
        ensure!(
            self.gas_supply == Quantity::from(ISSUED)
                && self
                    .funder
                    .checked_add(&self.operator)?
                    .checked_add(&self.receiver)?
                    == self.gas_supply,
            "gas issuance or the holdings of the only three gas accounts changed"
        );
        Ok(())
    }
}

struct Case<'a> {
    network: &'a Network,
    charges: &'a Charges,
    owner: AccountId,
    escrow: AssetId,
    voters: BTreeSet<PeerId>,
}

impl Case<'_> {
    async fn observe(&self, client: &Client, height: u64) -> Result<(Snapshot, CertifiedBlock)> {
        let deadline = Instant::now() + WAIT;
        let request = PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: EPOCH,
            operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: self.owner.clone(),
                staker: self.owner.clone(),
                amount: Quantity::one(),
            }),
        };
        let api = client.client().with_request_deadline(deadline);
        let prepare = async || {
            committee_read_until(deadline, async || {
                api.nexus().prepare_public_lane_plan(&request).await
            })
            .await
        };
        let stake = prepare().await??;
        let network_id = self.network.network_id();
        let genesis = self.network.genesis().0.hash();
        let gas = self.charges.gas.clone();
        let xor = self.charges.root.fee_asset_id.clone();
        let owner = self.owner.clone();
        let receiver = self.charges.receiver.clone();
        let (snapshot, tip) = committee_observation_until(
            deadline,
            read_on_dedicated_thread({
                let client = client.clone();
                move || -> Result<_> {
                    let reader = client.client().with_request_deadline(deadline);
                    let balance = |account: AccountId| -> Result<Quantity> {
                        let id = AssetId::new(gas.clone(), account);
                        let asset = reader.query_single(FindAssetById::new(id.clone()))?;
                        ensure!(asset.id() == &id);
                        Ok(asset.value().clone())
                    };
                    let supply = |id: &AssetDefinitionId| -> Result<Quantity> {
                        let definition =
                            reader.query_single(FindAssetDefinitionById::new(id.clone()))?;
                        ensure!(definition.id() == id);
                        Ok(definition.total_quantity().clone())
                    };
                    let snapshot = Snapshot {
                        stake,
                        xor_supply: supply(&xor)?,
                        gas_supply: supply(&gas)?,
                        funder: balance(ALICE_ID.clone())?,
                        operator: balance(owner)?,
                        receiver: balance(receiver)?,
                    };
                    let (_, mut chain) = read_contiguous_finality_chain_until(
                        &client,
                        network_id,
                        genesis,
                        height,
                        deadline,
                        SumeragiRootScope::Global,
                    )?;
                    let tip = chain
                        .pop()
                        .ok_or_else(|| eyre!("missing certified gas payment"))?;
                    Ok((snapshot, tip))
                }
            }),
        )
        .await?
        .wrap_err("staking gas observation worker failed")?;
        let confirmed = prepare().await??;
        ensure!(
            snapshot.stake == confirmed
                && confirmed.network_id == network_id
                && confirmed.request == request
                && confirmed.observed_height == height
                && tip.height() == height
                && confirmed.observed_block_hash == Hash::from(tip.block_hash())
                && confirmed.observed_ledger_time_ms == tip.block_time_ms()
                && confirmed.xor_asset_definition_id == self.charges.root.fee_asset_id,
            "the two currencies must identify one unchanged certified tip"
        );
        verify_equal_vote_context(&tip, &self.voters)?;
        snapshot.verify_gas()?;
        Ok((snapshot, tip))
    }

    fn bond(&self, snapshot: &Snapshot) -> Result<InstructionBox> {
        let PublicLanePreparedPlanV1::Monetary(plan) = &snapshot.stake.plan else {
            return Err(eyre!("self-bond returned a reward plan"));
        };
        ensure!(
            plan.network_scope == PublicLaneMonetaryScopeV1::Network(self.network.network_id())
                && plan.source_asset
                    == AssetId::new(self.charges.root.fee_asset_id.clone(), self.owner.clone())
                && plan.destination_asset == self.escrow
                && plan.amount == Quantity::one()
                && plan.has_canonical_shape()
                && matches!(&plan.precondition, PublicLaneMonetaryPreconditionV1::Bond(binding)
                    if binding.activation_height == 1 && binding.peer_id == self.network.validators()[0].id()),
            "top-up must bind the funded genesis operator, tenure and exact XOR escrow"
        );
        Ok(BondPublicLaneStake {
            lane_id: LaneId::SINGLE,
            validator: self.owner.clone(),
            staker: self.owner.clone(),
            amount: plan.amount.clone(),
            metadata: Metadata::default(),
            monetary_plan: plan.clone(),
        }
        .into())
    }

    async fn exercise(&self) -> Result<committee_fee_replay::ObservedWindow> {
        let peer = &self.network.validators()[0];
        let admin = peer.client();
        let operator =
            peer.client_for(&self.owner, peer.streaming_key_pair().private_key().clone());
        let principal = AssetId::new(self.charges.root.fee_asset_id.clone(), self.owner.clone());
        let transfer = |amount: u64| {
            Transfer::asset_quantity(
                AssetId::new(self.charges.gas.clone(), ALICE_ID.clone()),
                amount,
                self.owner.clone(),
            )
            .into()
        };
        // Leave one real unit in the operator's account. Even a single gas unit
        // costs more, despite the operator's ample unreserved XOR.
        let seed = committee_staking::submit_signed(&admin, transfer(1), true).await?;
        let (poor, tip) = self.observe(&admin, 2).await?;
        let seed_gas = self.charges.verify_payment(&tip, &seed, &ALICE_ID)?;
        let payer = poor.xor(&principal)?;
        ensure!(
            poor.operator == Quantity::one()
                && poor.receiver == seed_gas
                && payer.balance
                    > Quantity::one().checked_add(&self.charges.root.per_instruction_fee)?
                && payer.stake_reserved.is_zero()
                && payer.rewards_reserved.is_zero(),
            "insufficient gas must be the only missing funding"
        );
        let bond = self.bond(&poor)?;
        let account = operator.account_client();
        let draft = account.prepare_transaction(AccountTransactionDraft::new(
            vec![bond.clone()],
            self.charges.intent(GAS_BUDGET.into()),
            Metadata::default(),
        ))?;
        let refused = account.sign_transaction(draft)?;
        refuse_fee(
            peer,
            &refused,
            &[FeeRejectionCode::AuthorityPayerInsufficient],
        )
        .await?;
        ensure!(
            self.observe(&admin, 2).await?.0 == poor,
            "fee admission changed a balance, reserve, supply or committed tip"
        );

        let funding = committee_staking::submit_signed(&admin, transfer(GAS_BUDGET), true).await?;
        let (before, tip) = self.observe(&admin, 3).await?;
        let funding_gas = self.charges.verify_payment(&tip, &funding, &ALICE_ID)?;
        let burn = &self.charges.root.per_instruction_fee;
        ensure!(
            before.operator == poor.operator.checked_add(&GAS_BUDGET.into())?
                && before.receiver == poor.receiver.checked_add(&funding_gas)?
                && before.xor_supply == poor.xor_supply.checked_sub(burn)?
                && before.xor(&principal)? == payer
                && before.xor(&self.escrow)? == poor.xor(&self.escrow)?,
            "funding gas changed bonded custody or failed to pay both charges"
        );
        // Requote only the fee intent. The staking plan refused at admission is
        // still live, and its exact custody and tenure must remain executable.
        let paid = committee_staking::submit_signed(&operator, bond, true).await?;
        let (after, tip) = self.observe(&admin, 4).await?;
        let gas = self.charges.verify_payment(&tip, &paid, &self.owner)?;
        let held = before.xor(&self.escrow)?;
        let reserved = after.xor(&self.escrow)?;
        let debited = after.xor(&principal)?;
        ensure!(
            paid.instructions() == refused.instructions()
                && paid.hash() != refused.hash()
                && gas <= GAS_BUDGET.into()
                && after.operator == before.operator.checked_sub(&gas)?
                && after.receiver == before.receiver.checked_add(&gas)?
                && after.funder == before.funder
                && debited.balance
                    == payer
                        .balance
                        .checked_sub(&Quantity::one())?
                        .checked_sub(burn)?
                && debited.stake_reserved == payer.stake_reserved
                && debited.rewards_reserved == payer.rewards_reserved
                && reserved.balance == held.balance.checked_add(&Quantity::one())?
                && reserved.stake_reserved == held.stake_reserved.checked_add(&Quantity::one())?
                && reserved.rewards_reserved == held.rewards_reserved
                && reserved.balance
                    >= reserved
                        .stake_reserved
                        .checked_add(&reserved.rewards_reserved)?
                && after.xor_supply == before.xor_supply.checked_sub(burn)?,
            "self-bond must reserve exactly one XOR, burn the Nexus fee and transfer separate gas"
        );
        let height = tip.height();
        self.network.ensure_blocks(height).await?;
        shutdown_all_cleanly(self.network).await?;
        self.network.start_all().await?;
        self.network.ensure_blocks(height).await?;
        for validator in self.network.validators() {
            let (restored, block) = self.observe(&validator.client(), height).await?;
            ensure!(
                restored == after,
                "restarted validator lost two-asset custody"
            );
            self.charges.verify_payment(&block, &paid, &self.owner)?;
        }
        Ok(committee_fee_replay::ObservedWindow {
            first_transfer: poor.stake.observed_block_hash,
            self_bond: after.stake.observed_block_hash,
            closing_height: height,
        })
    }
}

/// Require one of the typed fee refusals, which the SDK's submission report formats as text.
pub(super) async fn refuse_fee(
    peer: &NetworkPeer,
    signed: &SignedTransaction,
    expected: &[FeeRejectionCode],
) -> Result<()> {
    signed.verify_signature()?;
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(WAIT)
        .build()?
        .post(format!("{}/v1/pipeline/transactions", peer.torii_url()))
        .header("Content-Type", "application/x-norito")
        .header("Accept", "application/x-norito")
        .body(signed.encode_wire_v1()?)
        .send()
        .await?;
    ensure!(
        response.status() == reqwest::StatusCode::UNPROCESSABLE_ENTITY,
        "an unpayable fee must fail before execution, received {}",
        response.status()
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(chunk.len() <= 65_536 - body.len(), "oversized fee refusal");
        body.extend_from_slice(&chunk);
    }
    let envelope: iroha_torii_shared::ErrorEnvelope = norito::decode_canonical(&body)?;
    ensure!(
        envelope.code == "queue_nexus_fee_rejected"
            && envelope.details.as_ref().is_some_and(|details| {
                details
                    .fee
                    .as_ref()
                    .is_some_and(|fee| expected.iter().any(|code| fee.code == code.as_str()))
            }),
        "expected one of {expected:?}, got {envelope:?}"
    );
    Ok(())
}

#[test]
fn self_bond_intent_covers_fixed_burn_and_a_separate_gas_budget() -> Result<()> {
    let charges = Charges::for_self_bond()?;
    let parameter = charges.root.clone().into_custom_parameter()?;
    assert_eq!(
        RootFeePolicy::from_custom_parameter(&parameter)?,
        charges.root
    );
    let intent = charges.intent(GAS_BUDGET.into());
    intent.validate()?;
    assert!(charges.root.base_fee.is_zero());
    assert!(charges.root.per_byte_fee.is_zero());
    assert!(charges.root.per_gas_unit_fee.is_zero());
    assert_ne!(charges.root.fee_asset_id, charges.gas);
    assert_eq!(
        intent.charge_limits(),
        [
            FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                charges.root.fee_asset_id,
                "0.001".parse()?
            ),
            FeeChargeLimit::new(FeeChargeKind::PipelineGas, charges.gas, GAS_BUDGET.into()),
        ]
    );
    Ok(())
}

/// Require all four daemons to replay the original paid self-bond without snapshots.
pub(super) async fn run() -> Result<()> {
    init_instruction_registry();
    let charges = Charges::for_self_bond()?;
    let network = sandbox::build_network_or_skip(charges.genesis()?, "npos-staking-gas")
        .ok_or_else(|| eyre!("separate staking fees require four real peers"))?;
    let result = Box::pin(async {
        let genesis = network.genesis();
        ensure!(iroha_genesis::signed_genesis_root_fee_policy(&genesis.0)? == charges.root);
        let case = Case {
            network: &network,
            charges: &charges,
            owner: network.validators()[0].account_id(),
            escrow: validator_xor_escrow(&genesis, &charges.root.fee_asset_id)?,
            voters: network.validators().iter().map(NetworkPeer::id).collect(),
        };
        ensure!(
            case.voters.len() == 4 && case.owner != *ALICE_ID && case.owner != charges.receiver
        );
        network.start_all().await?;
        network.ensure_blocks(1).await?;
        case.exercise().await
    })
    .await;
    let shutdown = shutdown_all_cleanly(&network).await;
    let result = match (result, shutdown) {
        (Ok(observed), Ok(())) => committee_fee_replay::verify(&network, observed),
        (Ok(_), Err(error)) | (Err(error), Ok(())) => Err(error),
        (Err(error), Err(closure)) => Err(error).wrap_err(format!(
            "staking gas network shutdown also failed: {closure:#}"
        )),
    };
    Box::pin(network.shutdown_and_release()).await;
    result
}
