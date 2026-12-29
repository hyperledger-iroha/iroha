//! A sponsor pays for a complete race between drivers who own only their stakes.
//! Then the program is paused, and an unrelated account settles the next race at
//! its own expense. Every step is one real transaction, read back from all four
//! validators with its fee receipt.
//!
//! This network is permissioned and starts with an ML-DSA-65 genesis. It measures
//! fees and custody. It does not qualify a network with a BLS genesis.
use std::{
    collections::BTreeMap,
    num::{NonZeroU32, NonZeroU64},
};

use iroha::query::QueryError;
use iroha_data_model::{
    ValidationFail,
    block::consensus::RootFeePolicy,
    isi::nexus::{
        ActivateFeeSponsorProgramRevision, CreateFeeSponsorProgram, EnrollFeeSponsorBeneficiary,
        FundFeeSponsorProgram, PauseFeeSponsorProgram, StageFeeSponsorProgramRevision,
    },
    nexus::{
        FeeSponsorProgram, FeeSponsorProgramId, STOCK_RACE_FEE_CAP, StockRaceSponsorLimits,
        check_stock_race_tariff, max_race_fee, stock_race_sponsor_revision,
    },
    query::{
        error::{FindError, QueryExecutionFail},
        executor::prelude::FindParameters,
    },
};

use super::*;

const GATE: &str = "ml_dsa_stock_sponsor_pays_a_race_and_self_pay_still_settles";
const VAULT: u32 = 5;

#[test]
#[ignore = "requires four disposable stock_pq_validator processes"]
fn ml_dsa_stock_sponsor_pays_a_race_and_self_pay_still_settles() -> Result<()> {
    run_game_gate(run)
}

async fn run() -> Result<()> {
    init_instruction_registry();
    let [host, guest, relay, sponsor, outsider] = [
        test_key(81)?,
        test_key(82)?,
        test_key(83)?,
        test_key(85)?,
        test_key(87)?,
    ];
    // The drivers and the relayer start with no XOR at all.
    let mut builder = Pricing::OneXor.configure(game_network_builder(&[
        account(&sponsor),
        account(&outsider),
    ])?)?;
    for key in [&host, &guest, &relay] {
        builder = builder.with_genesis_instruction(Register::account(Account::new(account(key))));
    }
    let network = sandbox::start_network_async_or_skip(
        builder
            .with_ml_dsa_validators()
            .with_genesis_keypair(stock_genesis::authority()),
        GATE,
    )
    .await?
    .ok_or_else(|| eyre!("a skipped network cannot qualify sponsorship"))?;
    let exercise = exercise(&network, [host, guest], relay, sponsor, outsider);
    let result = timeout(Duration::from_mins(20), Box::pin(exercise)).await;
    network.shutdown().await;
    result.map_err(|_| eyre!("isolated sponsorship exercise timed out"))?
}

async fn exercise(
    network: &Network,
    drivers: [KeyPair; 2],
    relay: KeyPair,
    sponsor: KeyPair,
    outsider: KeyPair,
) -> Result<()> {
    ensure!(network.peers().len() == 4, "expected four validators");
    selection::check(network).await?;
    let policy = policy(network).await?;
    check_stock_race_tariff(&policy)?;
    let one = Quantity::from(1_u32);
    let id = FeeSponsorProgramId::new(account(&sponsor), "sora_cars".parse()?);
    let sponsored = || FeePaymentIntent::sponsor(id.clone(), 1, Vec::new(), None);
    let mut ledger = Ledger {
        network,
        asset: policy.fee_asset_id.clone(),
        steps: Vec::new(),
    };
    let revision = stock_race_sponsor_revision(
        id.clone(),
        1,
        &policy,
        &StockRaceSponsorLimits {
            races_per_account_epoch: NonZeroU32::new(5).unwrap(),
            races_per_epoch: NonZeroU32::new(200).unwrap(),
            races_per_block: NonZeroU32::new(4).unwrap(),
            epoch_length_blocks: NonZeroU64::new(3_600).unwrap(),
            reserve_floor: one.clone(),
        },
    )?;
    let give = |to: &KeyPair| -> InstructionBox {
        Transfer::asset_quantity(
            AssetId::new(policy.fee_asset_id.clone(), account(&sponsor)),
            1_u32,
            account(to),
        )
        .into()
    };
    let mut setup: Vec<InstructionBox> = vec![
        CreateFeeSponsorProgram {
            program: FeeSponsorProgram::new(id.clone(), account(&sponsor)),
        }
        .into(),
        StageFeeSponsorProgramRevision { revision }.into(),
    ];
    for key in drivers.iter().chain([&relay]) {
        setup.push(
            EnrollFeeSponsorBeneficiary {
                program_id: id.clone(),
                beneficiary: account(key),
            }
            .into(),
        );
    }
    let at = height(&network.peers()[0].client()).await?;
    setup.extend([
        FundFeeSponsorProgram {
            program_id: id.clone(),
            asset_definition_id: policy.fee_asset_id.clone(),
            amount: Quantity::from(VAULT),
        }
        .into(),
        ActivateFeeSponsorProgramRevision {
            program_id: id.clone(),
            revision: 1,
            activate_at_height: at + 1,
        }
        .into(),
        give(&drivers[0]),
        give(&drivers[1]),
    ]);
    ledger.apply("setup", &sponsor, setup, fees()).await?;
    let vault = policy.sponsor_vault_custody_account_id.clone();
    let accounts = [account(&drivers[0]), account(&drivers[1]), account(&relay)];
    ledger
        .expect(&[
            (&accounts[0], one.clone()),
            (&accounts[1], one.clone()),
            (&accounts[2], Quantity::zero()),
            (&vault, Quantity::from(VAULT)),
        ])
        .await?;

    // Race one. Each driver stakes everything they own and pays no fee.
    let first = race(&mut ledger, "first", &drivers, &sponsored).await?;
    ledger
        .expect(&[
            (&accounts[0], Quantity::zero()),
            (&accounts[1], Quantity::zero()),
            (&first.custody, Quantity::from(2_u32)),
        ])
        .await?;
    let settlement = |session: &ReplayGameSessionV1| -> Result<InstructionBox> {
        let (proof, outcome) = derive_stock_settlement_v1(session)?;
        verify_stock_settlement_v1(session, &proof, &outcome)?;
        ensure!(outcome.winner_slots == [0], "unexpected winner");
        Ok(SettleStockSessionV1::new(session.session_id, proof, outcome).into())
    };
    let settle_first = settlement(&first)?;
    ledger
        .apply(
            "first settle",
            &relay,
            vec![settle_first.clone()],
            sponsored(),
        )
        .await?;
    let paid = ledger.sponsored_total(&id)?;
    ensure!(
        paid <= max_race_fee(&policy)?,
        "one race cost the sponsor {paid} XOR"
    );
    let after = Quantity::from(VAULT).checked_sub(&paid)?;
    ledger
        .expect(&[
            (&accounts[0], Quantity::from(2_u32)),
            (&accounts[1], Quantity::zero()),
            (&accounts[2], Quantity::zero()),
            (&first.custody, Quantity::zero()),
            (&vault, after),
        ])
        .await?;
    settled(network, &first).await?;
    eprintln!("Stock sponsor race: driver_fees=0 relayer_fees=0 sponsor_fees={paid} winner_gain=1");

    // A second settlement of the same race fails and moves no prize. The rejected
    // attempt still costs a fee, which is the sponsor's exposure to misuse.
    let wasted = ledger
        .reject("duplicate settle", &relay, settle_first, sponsored())
        .await?;
    let paid = paid.checked_add(&wasted)?;
    ledger
        .expect(&[
            (&accounts[0], Quantity::from(2_u32)),
            (&first.custody, Quantity::zero()),
            (&vault, Quantity::from(VAULT).checked_sub(&paid)?),
        ])
        .await?;

    // The program pays for nothing except race steps of enrolled accounts.
    let theft: InstructionBox = Transfer::asset_quantity(
        AssetId::new(policy.fee_asset_id.clone(), accounts[0].clone()),
        1_u32,
        accounts[2].clone(),
    )
    .into();
    ledger
        .refuse(&drivers[0], theft, sponsored(), "operation_not_allowed")
        .await?;
    ledger
        .refuse(
            &outsider,
            StartGameSessionV1 {
                session_id: first.session_id,
            }
            .into(),
            sponsored(),
            "beneficiary_not_eligible",
        )
        .await?;

    // Race two reaches its checkpoint, and then the sponsor stops paying.
    ledger
        .apply("refill guest", &sponsor, vec![give(&drivers[1])], fees())
        .await?;
    let second = race(&mut ledger, "second", &drivers, &sponsored).await?;
    ledger
        .apply(
            "pause",
            &sponsor,
            vec![
                PauseFeeSponsorProgram {
                    program_id: id.clone(),
                }
                .into(),
            ],
            fees(),
        )
        .await?;
    ledger
        .refuse(
            &relay,
            settlement(&second)?,
            sponsored(),
            "program_not_active",
        )
        .await?;
    let before = ledger.balance(&account(&outsider)).await?;
    let fee = ledger
        .apply(
            "second settle",
            &outsider,
            vec![settlement(&second)?],
            fees(),
        )
        .await?;
    ensure!(
        fee <= STOCK_RACE_FEE_CAP.parse()?,
        "self-paid settlement cost {fee} XOR"
    );
    ledger
        .expect(&[
            (&account(&outsider), before.checked_sub(&fee)?),
            (&accounts[0], Quantity::from(3_u32)),
            (&accounts[1], Quantity::zero()),
            (&second.custody, Quantity::zero()),
            (
                &vault,
                Quantity::from(VAULT).checked_sub(&ledger.sponsored_total(&id)?)?,
            ),
        ])
        .await?;
    settled(network, &second).await?;
    eprintln!("Stock settlement without the sponsor: payer_fee={fee} winner_paid=2");
    Ok(())
}

/// Play one complete race and return the session that waits for settlement.
async fn race(
    ledger: &mut Ledger<'_>,
    name: &str,
    drivers: &[KeyPair; 2],
    payment: &(impl Fn() -> FeePaymentIntent + Sync),
) -> Result<ReplayGameSessionV1> {
    let host = client(&ledger.network.peers()[0], &drivers[0])?;
    let session_id = Hash::new(format!("stock-sponsor-{name}").as_bytes());
    let mut rules = manifest(stock_application_id_v1(), stock_replay_profile_id_v1());
    rules.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    let stake = Quantity::from(1_u32);
    let open = OpenGameSessionV1 {
        session_id,
        manifest: rules,
        asset_definition: ledger.asset.clone(),
        stake: stake.clone(),
        join_deadline_height: height(&host).await? + 100,
    };
    ledger
        .apply(
            &format!("{name} open"),
            &drivers[0],
            vec![open.into()],
            payment(),
        )
        .await?;
    let opened = record(&host, session_id).await?;
    let gameplay = [test_key(91)?, test_key(92)?];
    for (slot, driver) in drivers.iter().enumerate() {
        let join = JoinGameSessionV1 {
            session_id,
            input_key: gameplay[slot].public_key().clone(),
            application_data: vec![u8::try_from(slot)?],
            resources: Vec::new(),
            invitation: None,
            expected_manifest_hash: opened.manifest_hash,
            expected_asset_definition: ledger.asset.clone(),
            expected_stake: stake.clone(),
        };
        ledger
            .apply(
                &format!("{name} join {slot}"),
                driver,
                vec![join.into()],
                payment(),
            )
            .await?;
    }
    ledger
        .apply(
            &format!("{name} start"),
            &drivers[0],
            vec![StartGameSessionV1 { session_id }.into()],
            payment(),
        )
        .await?;
    let started = record(&host, session_id).await?;
    ensure!(
        started.phase == GamePhaseV1::Playing && started.liability == Quantity::from(2_u32),
        "unexpected Stock admission state"
    );
    let replay = [1_u8, 0].repeat(usize::try_from(RACE_MAX_TICKS_V1)?);
    let mut checkpoint = SignedStockCheckpointV1 {
        checkpoint: derive_stock_checkpoint_v1(&started, &replay)?,
        replay,
        signatures: Vec::new(),
    };
    let message = stock_checkpoint_message_v1(&started, &checkpoint);
    for (slot, key) in gameplay.iter().enumerate() {
        checkpoint.signatures.push(GameSlotSignatureV1 {
            slot: u8::try_from(slot)?,
            signature: Signature::new(key.private_key(), &message),
        });
    }
    let commit = CommitStockCheckpointV1 {
        session_id,
        checkpoint,
        frontier: None,
    };
    ledger
        .apply(
            &format!("{name} checkpoint"),
            &drivers[0],
            vec![commit.into()],
            payment(),
        )
        .await?;
    let session = record(&host, session_id).await?;
    ensure!(
        session.phase == GamePhaseV1::AwaitingProof && session.liability == Quantity::from(2_u32),
        "the race does not wait for settlement"
    );
    Ok(session)
}

async fn settled(network: &Network, before: &ReplayGameSessionV1) -> Result<()> {
    for peer in network.peers() {
        let after = record(&peer.client(), before.session_id).await?;
        let [award] = after.payout_claims.as_slice() else {
            return Err(eyre!("expected one Stock award"));
        };
        ensure!(
            after.phase == GamePhaseV1::Settled
                && after.liability.is_zero()
                && award.slot == 0
                && award.amount == Quantity::from(2_u32)
                && award.remaining.is_zero(),
            "the award was not paid in full"
        );
    }
    Ok(())
}

async fn policy(network: &Network) -> Result<RootFeePolicy> {
    let client = network.peers()[0].client();
    let parameters =
        read_on_dedicated_thread(move || Ok(client.client().query_single(FindParameters)?)).await?;
    RootFeePolicy::from_parameters(&parameters)?.ok_or_else(|| eyre!("missing committed tariff"))
}

/// Exact transactions and balances, read from every validator.
struct Ledger<'a> {
    network: &'a Network,
    asset: AssetDefinitionId,
    steps: Vec<(FeeDebitSource, Quantity)>,
}

impl Ledger<'_> {
    async fn sign(
        &self,
        key: &KeyPair,
        instructions: Vec<InstructionBox>,
        payment: FeePaymentIntent,
    ) -> Result<(Client, SignedTransaction)> {
        let client = client(&self.network.peers()[0], key)?;
        let account = client.account_client();
        let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
            instructions,
            payment,
            Metadata::default(),
        ))?;
        let quote = account
            .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
            .await?;
        ensure!(
            payload
                .fee_payment
                .has_same_payer_and_gas_bound(&quote.intent),
            "the quote changed the selected payer"
        );
        payload.fee_payment = quote.intent;
        let signed = account.sign_transaction(payload)?;
        Ok((client, signed))
    }

    async fn apply(
        &mut self,
        label: &str,
        key: &KeyPair,
        instructions: Vec<InstructionBox>,
        payment: FeePaymentIntent,
    ) -> Result<Quantity> {
        let (client, signed) = self.sign(key, instructions, payment).await?;
        client
            .account_client()
            .submit_transaction_and_wait(&signed)
            .await?;
        self.receipt(label, key, &signed, true).await
    }

    /// Submit a transaction that consensus must include and reject.
    async fn reject(
        &mut self,
        label: &str,
        key: &KeyPair,
        instruction: InstructionBox,
        payment: FeePaymentIntent,
    ) -> Result<Quantity> {
        let (client, signed) = self.sign(key, vec![instruction], payment).await?;
        ensure!(
            client
                .account_client()
                .submit_transaction_and_wait(&signed)
                .await
                .is_err(),
            "{label} was accepted"
        );
        self.receipt(label, key, &signed, false).await
    }

    /// The quote must fail with this code, so nothing can be signed.
    async fn refuse(
        &self,
        key: &KeyPair,
        instruction: InstructionBox,
        payment: FeePaymentIntent,
        code: &str,
    ) -> Result<()> {
        let Err(error) = self.sign(key, vec![instruction], payment).await else {
            return Err(eyre!("the sponsor accepted a refused transaction"));
        };
        let text = format!("{error:?}");
        ensure!(text.contains(code), "expected {code}, got {text}");
        eprintln!("Stock sponsor refused: {code}");
        Ok(())
    }

    async fn receipt(
        &mut self,
        label: &str,
        key: &KeyPair,
        signed: &SignedTransaction,
        accepted: bool,
    ) -> Result<Quantity> {
        let mut first: Option<CommittedTransaction> = None;
        for peer in self.network.peers() {
            let committed = committed(client(peer, key)?, signed.clone()).await?;
            match &first {
                None => first = Some(committed),
                Some(one) => ensure!(
                    one.block_hash == committed.block_hash
                        && one.output_hash == committed.output_hash,
                    "validators disagree on {label}"
                ),
            }
        }
        let committed = first.ok_or_else(|| eyre!("no validator record"))?;
        let result = committed
            .output
            .network()
            .map(|row| &row.result)
            .ok_or_else(|| eyre!("missing execution output"))?;
        ensure!(result.0.is_ok() == accepted, "unexpected result of {label}");
        let fee = result
            .nexus_fee_receipt()
            .ok_or_else(|| eyre!("missing fee receipt of {label}"))?;
        let payer = match (fee.program_revision, &fee.debit_source) {
            (None, FeeDebitSource::Account(id)) if *id == account(key) => "signer",
            (Some(1), FeeDebitSource::SponsorProgram(_)) => "sponsor",
            _ => return Err(eyre!("unexpected payer of {label}")),
        };
        ensure!(fee.fee_asset_id == self.asset, "unexpected fee asset");
        eprintln!(
            "Stock step {label}: height={} tx={} accepted={accepted} payer={payer} gas={} fee={}",
            fee.block_height,
            signed.hash_as_entrypoint(),
            fee.schedule.gas_used,
            fee.fee_amount
        );
        self.steps
            .push((fee.debit_source.clone(), fee.fee_amount.clone()));
        Ok(fee.fee_amount.clone())
    }

    fn sponsored_total(&self, id: &FeeSponsorProgramId) -> Result<Quantity> {
        let source = FeeDebitSource::SponsorProgram(id.clone());
        let mut total = Quantity::zero();
        for (_, fee) in self.steps.iter().filter(|(payer, _)| *payer == source) {
            total = total.checked_add(fee)?;
        }
        Ok(total)
    }

    async fn balance(&self, owner: &AccountId) -> Result<Quantity> {
        balance(
            self.network.peers()[0].client(),
            AssetId::new(self.asset.clone(), owner.clone()),
        )
        .await
    }

    async fn expect(&self, expected: &[(&AccountId, Quantity)]) -> Result<()> {
        let expected: BTreeMap<_, _> = expected
            .iter()
            .map(|(owner, amount)| {
                (
                    AssetId::new(self.asset.clone(), (*owner).clone()),
                    amount.clone(),
                )
            })
            .collect();
        for peer in self.network.peers() {
            for (asset, amount) in &expected {
                let actual = balance(peer.client(), asset.clone()).await?;
                ensure!(
                    actual == *amount,
                    "balance of {} is {actual}, expected {amount}",
                    asset.account()
                );
            }
        }
        Ok(())
    }
}

async fn balance(client: Client, asset: AssetId) -> Result<Quantity> {
    read_on_dedicated_thread(move || {
        match client.client().query_single(FindAssetById::new(asset)) {
            Ok(found) => Ok(found.value().clone()),
            Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
                FindError::Asset(_),
            )))) => Ok(Quantity::zero()),
            Err(error) => Err(eyre!(error)),
        }
    })
    .await
}

async fn committed(client: Client, signed: SignedTransaction) -> Result<CommittedTransaction> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (client, signed) = (client.clone(), signed.clone());
        let found = read_on_dedicated_thread(move || {
            let expected = signed.hash_as_entrypoint();
            match client.client().get_transaction_details(expected) {
                Ok(details) => {
                    ensure!(
                        matches!(details.transaction.entrypoint(),
                            TransactionEntrypoint::External(input) if *input == signed),
                        "the validator returned a different transaction"
                    );
                    Ok(Some(details.transaction))
                }
                Err(QueryError::Validation(ValidationFail::QueryFailed(
                    QueryExecutionFail::NotFound,
                ))) => Ok(None),
                Err(error) => Err(eyre!(error)),
            }
        })
        .await?;
        if let Some(found) = found {
            return Ok(found);
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "a validator did not commit the transaction"
        );
        sleep(Duration::from_millis(200)).await;
    }
}
