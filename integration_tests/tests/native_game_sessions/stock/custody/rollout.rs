//! In-place Global tariff change on a private, disposable Stock network.
//! Prove the previous schedule was charged on both writes. Only the next
//! block may charge the new rates. No deployment files or signing keys enter.
use super::*;
use iroha_data_model::{
    block::consensus::RootFeePolicy,
    parameter::{Parameter, Parameters},
    query::executor::prelude::FindParameters,
};
use iroha_executor_data_model::permission::parameter::CanSetParameters;

const GATE: &str = "ml_dsa_stock_post_genesis_tariff_and_rollback";

#[test]
#[ignore = "requires four disposable stock_pq_validator processes"]
fn ml_dsa_stock_post_genesis_tariff_and_rollback() -> Result<()> {
    run_game_gate(run_rollout)
}

async fn run_rollout() -> Result<()> {
    init_instruction_registry();
    let [host, guest, relay, observer, administrator, bystander] = [
        test_key(81)?,
        test_key(82)?,
        test_key(83)?,
        test_key(84)?,
        test_key(85)?,
        test_key(87)?,
    ];
    let accounts = [account(&host), account(&guest), account(&relay)];
    let mut funded = accounts.to_vec();
    funded.extend([
        account(&administrator),
        account(&bystander),
        account(&observer),
    ]);
    // No fee override at genesis. Keep the parameter grant separate from all game participants.
    let builder = game_network_builder(&funded)?
        .with_ml_dsa_validators()
        .with_genesis_keypair(stock_genesis::authority())
        .with_genesis_instruction(Grant::account_permission(
            CanSetParameters,
            account(&administrator),
        ))
        .with_genesis_instruction(Grant::account_permission(
            CanReadCertifiedOriginals,
            account(&observer),
        ));
    let network = sandbox::start_network_async_or_skip(builder, GATE)
        .await?
        .ok_or_else(|| eyre!("a skipped network cannot qualify a tariff change"))?;
    let exercise = async {
        ensure!(network.peers().len() == 4);
        let mut finality = TestFinality::new(
            &network,
            accounts,
            Some(account(&administrator)),
            Some(account(&bystander)),
            Pricing::Standard,
        )
        .await?;
        let peer = &network.peers()[0];
        let admin = client(peer, &administrator)?;
        let independent = client(peer, &bystander)?;
        let payer = client(peer, &relay)?;
        let original = parameters(peer).await?;
        let old = root_fees(&original)?;
        let lower = pricing::reduced_tariff(old.clone())?;
        let mut reduced = original.clone();
        reduced.set_parameter(Parameter::Custom(lower.clone().into_custom_parameter()?));
        let mut preserved = lower.clone();
        preserved.per_instruction_fee = old.per_instruction_fee.clone();
        preserved.per_gas_unit_fee = old.per_gas_unit_fee.clone();
        ensure!(
            preserved == old
                && lower.per_instruction_fee < old.per_instruction_fee
                && lower.per_gas_unit_fee < old.per_gas_unit_fee,
            "unexpected fee policy change"
        );
        let mut rollout = Rollout {
            network: &network,
            finality: &mut finality,
        };
        // First use of a funded account can record the controller. Prime
        // the unrelated account once so all three probes meter the same
        // work. The race host and guest still pay their own first-use gas.
        let first_use = rollout.log(&independent, 2, &old).await?;
        let normal = rollout.log(&independent, 3, &old).await?;
        rollout.check_world(&original, None).await?;
        let high = open_quote(&independent, &old).await?;
        ensure!(
            Pricing::OneXor.check(&high).is_err(),
            "standard Stock Open unexpectedly affordable"
        );
        rollout.replace(&admin, 4, &old, &reduced).await?;
        rollout.check_world(&reduced, None).await?;
        let low = open_quote(&independent, &lower).await?;
        Pricing::OneXor.check(&low)?;
        ensure!(low < high);
        rollout.finality.balances.pricing = Pricing::OneXor;
        let discounted = rollout.log(&independent, 5, &lower).await?;
        ensure!(
            discounted < normal,
            "unrelated Global transaction did not share the reduced rate"
        );
        let (source, checkpoint) =
            publish_terminal_priced(&network, [host, guest], Pricing::OneXor).await?;
        rollout.certify(&checkpoint, 10, &lower).await?;
        rollout.check_world(&reduced, Some(&source)).await?;
        let (proof, outcome) = derive_stock_settlement_v1(&source)?;
        verify_stock_settlement_v1(&source, &proof, &outcome)?;
        ensure!(outcome.winner_slots == [0]);
        let approved = Pricing::OneXor
            .prepare(
                &payer,
                SettleStockSessionV1::new(source.session_id, proof, outcome),
            )
            .await?;
        rollout.submit(&payer, &approved, 11, &lower).await?;
        let settled = record(&payer, source.session_id).await?;
        ensure!(settled.phase == GamePhaseV1::Settled && settled.liability.is_zero());
        let [award] = settled.payout_claims.as_slice() else {
            return Err(eyre!("expected one Stock award"));
        };
        ensure!(
            award.slot == 0 && award.amount == Quantity::from(2_u32) && award.remaining.is_zero()
        );
        rollout.check_world(&reduced, Some(&settled)).await?;
        // Install the exact original parameter. No recreation from local defaults.
        rollout.replace(&admin, 12, &lower, &original).await?;
        rollout.check_world(&original, Some(&settled)).await?;
        rollout.finality.balances.pricing = Pricing::Standard;
        let restored = rollout.log(&independent, 13, &old).await?;
        let restored_open = open_quote(&independent, &old).await?;
        ensure!(
            restored == normal && restored_open == high,
            "rollback changed pricing: Log {normal} -> {restored}, Open {high} -> {restored_open}"
        );
        rollout.check_world(&original, Some(&settled)).await?;
        ensure!(rollout.finality.balances.charges == [4, 1, 1, 2, 4]);
        let winner = rollout.finality.balances.after_fees[0].checked_add(&Quantity::from(1_u32))?;
        ensure!(winner >= "1000000.95".parse()?);
        eprintln!(
            "Stock tariff verified network={} original={} reduced={} restored={} open_before={high} open_reduced={low} open_restored={restored_open} log_first_use={first_use} log_before={normal} log_reduced={discounted} log_restored={restored} settlement={} winner_balance={winner} liability=0",
            network.network_id(),
            Hash::new(original.encode()),
            Hash::new(reduced.encode()),
            Hash::new(parameters(peer).await?.encode()),
            approved.hash_as_entrypoint()
        );
        Ok::<_, eyre::Report>(())
    };
    let result = timeout(Duration::from_mins(20), Box::pin(exercise)).await;
    network.shutdown().await;
    result.map_err(|_| eyre!("isolated tariff exercise timed out"))?
}

fn root_fees(parameters: &Parameters) -> Result<RootFeePolicy> {
    RootFeePolicy::from_parameters(parameters)?.ok_or_else(|| eyre!("missing committed tariff"))
}

async fn parameters(peer: &NetworkPeer) -> Result<Parameters> {
    let client = peer.client();
    read_on_dedicated_thread(move || Ok(client.client().query_single(FindParameters)?)).await
}

// Quote an identical draft instruction at all three cuts without ever signing
// or posting the unaffordable Stock transaction.
async fn open_quote(driver: &Client, policy: &RootFeePolicy) -> Result<Quantity> {
    let mut rules = manifest(stock_application_id_v1(), stock_replay_profile_id_v1());
    rules.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    let proposal = OpenGameSessionV1::new(
        Hash::new(b"stock-unsigned-price-probe"),
        rules,
        policy.fee_asset_id.clone(),
        Quantity::from(1_u32),
        100,
    );
    let account = driver.account_client();
    let payload = account.prepare_transaction(AccountTransactionDraft::new(
        [InstructionBox::from(proposal)],
        fees(),
        Metadata::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent)
    );
    let [limit] = quote.intent.charge_limits() else {
        return Err(eyre!("unexpected fee count"));
    };
    ensure!(
        limit.kind == FeeChargeKind::Nexus
            && limit.asset_definition_id == policy.fee_asset_id
            && !limit.max_amount.is_zero()
    );
    Ok(limit.max_amount.clone())
}

struct Rollout<'a> {
    network: &'a Network,
    finality: &'a mut TestFinality,
}

impl Rollout<'_> {
    async fn replace(
        &mut self,
        admin: &Client,
        at: u64,
        old: &RootFeePolicy,
        target: &Parameters,
    ) -> Result<()> {
        let parameter = target
            .custom()
            .get(&RootFeePolicy::parameter_id())
            .ok_or_else(|| eyre!("missing replacement policy"))?
            .clone();
        let instruction = SetParameter::new(Parameter::Custom(parameter));
        let tx = self
            .finality
            .balances
            .pricing
            .prepare(admin, instruction)
            .await?;
        self.submit(admin, &tx, at, old).await?;
        Ok(())
    }

    async fn log(&mut self, client: &Client, at: u64, old: &RootFeePolicy) -> Result<Quantity> {
        let tx = self
            .finality
            .balances
            .pricing
            .prepare(
                client,
                Log::new(Level::INFO, "unrelated fee probe".to_owned()),
            )
            .await?;
        self.submit(client, &tx, at, old).await
    }

    async fn submit(
        &mut self,
        client: &Client,
        tx: &SignedTransaction,
        at: u64,
        old: &RootFeePolicy,
    ) -> Result<Quantity> {
        ensure!(
            client
                .account_client()
                .submit_transaction_and_wait(tx)
                .await?
                == tx.hash()
        );
        self.certify(tx, at, old).await
    }

    async fn certify(
        &mut self,
        tx: &SignedTransaction,
        at: u64,
        old: &RootFeePolicy,
    ) -> Result<Quantity> {
        self.network.ensure_blocks(at).await?;
        let (height, committed) = self.finality.prove_through(self.network, at, tx).await?;
        ensure!(height == at);
        let fee = committed
            .output
            .network()
            .and_then(|row| row.result.nexus_fee_receipt())
            .ok_or_else(|| eyre!("missing fee receipt at H{at}"))?;
        let schedule = &fee.schedule;
        ensure!(
            fee.fee_asset_id == old.fee_asset_id
                && schedule.base_fee == old.base_fee
                && schedule.per_byte_fee == old.per_byte_fee
                && schedule.per_instruction_fee == old.per_instruction_fee
                && schedule.per_gas_unit_fee == old.per_gas_unit_fee,
            "incorrect predecessor tariff at H{at}"
        );
        eprintln!(
            "Stock tariff H{at} tx={} charged={} instruction={} gas={} units={}",
            tx.hash_as_entrypoint(),
            fee.fee_amount,
            old.per_instruction_fee,
            old.per_gas_unit_fee,
            schedule.gas_used,
        );
        Ok(fee.fee_amount.clone())
    }

    async fn check_world(
        &self,
        expected: &Parameters,
        session: Option<&ReplayGameSessionV1>,
    ) -> Result<()> {
        let proof = &self
            .finality
            .successors
            .last()
            .ok_or_else(|| eyre!("missing certified tip"))?
            .proof;
        let tip = self.finality.verifier.verify_retained_tip(proof)?;
        for peer in self.network.peers() {
            let actual = parameters(peer).await?;
            ensure!(
                actual == *expected && actual.encode() == expected.encode(),
                "parameter drift at H{}",
                proof.height()
            );
        }
        let cut = world_cut(self.network, &self.network.peers()[0]).await?;
        let world = cut.world_snapshot.authenticate(&tip)?;
        world.verify_cell_value("world.parameters", expected)?;
        let policy = root_fees(expected)?;
        let asset = |owner: &AccountId| AssetId::new(policy.fee_asset_id.clone(), owner.clone());
        // Sentinel for unrelated state. The observer never submits a transaction.
        world.verify_table_value(
            "world.assets",
            &asset(&account(&test_key(84)?)),
            &AssetValue::new(Quantity::from(1_000_000_u32)),
        )?;
        let paid = session.is_some_and(|row| row.phase == GamePhaseV1::Settled);
        if let Some(row) = session {
            ensure!(
                row.stake == Quantity::from(1_u32) && row.asset_definition == policy.fee_asset_id
            );
            world.verify_table_value("world.replay_game_sessions", &row.session_id, row)?;
            if paid {
                world.verify_asset_absent(&asset(&row.custody))?;
            } else {
                ensure!(row.liability == Quantity::from(2_u32));
                world.verify_table_value(
                    "world.assets",
                    &asset(&row.custody),
                    &AssetValue::new(row.liability.clone()),
                )?;
            }
        }
        for (slot, owner) in self.finality.balances.payers() {
            let mut amount = self.finality.balances.after_fees[slot].clone();
            if session.is_some() && slot < 2 {
                amount = amount.checked_sub(&Quantity::from(1_u32))?;
            }
            if paid && slot == 0 {
                amount = amount.checked_add(&Quantity::from(2_u32))?;
            }
            world.verify_table_value("world.assets", &asset(owner), &AssetValue::new(amount))?;
        }
        Ok(())
    }
}
