//! Wallet-signed admission, cooperative checkpoint, and unrelated relay settlement.
//! All requests and replies use a separate exchange per instruction. Only the
//! browser gameplay public key and the desktop spending public key enter Rust.
//! With `STOCK_TEST_BROWSER_POST=1`, the browser alone posts the four wallet
//! transactions. The harness observes those exact transactions on the same peer.
use super::*;

pub(super) async fn run(wallet: RelayWallet, gate: &'static str, pricing: Pricing) -> Result<()> {
    init_instruction_registry();
    let RelayWallet::Desktop { key, exchange } = wallet else {
        return Err(eyre!("desktop wallet required"));
    };
    let gameplay = PublicKey::from_bytes(Algorithm::MlDsa, &exchange.read("gameplay.bin", 1952)?)?;
    ensure!(gameplay != key, "gameplay and controller keys must differ");
    let other = test_key(82)?;
    let relayer = test_key(83)?;
    let accounts = [
        AccountId::new(key.clone()),
        account(&other),
        account(&relayer),
    ];
    let observer = account(&test_key(84)?);
    let browser_post =
        std::env::var_os("STOCK_TEST_BROWSER_POST").as_deref() == Some(std::ffi::OsStr::new("1"));
    let (builder, _profile) = wallet_profile(true, || {
        pricing.configure(custody::builder(&accounts, None, None)?)
    })?;
    let builder = builder
        .with_ml_dsa_validators()
        .with_genesis_keypair(stock_genesis::authority())
        .with_genesis_instruction(Register::account(Account::new(observer.clone())))
        .with_genesis_instruction(Grant::account_permission(
            CanReadCertifiedOriginals,
            observer,
        ));
    let builder = if browser_post {
        browser_transport(builder)?
    } else {
        builder
    };
    let network = sandbox::start_network_async_or_skip(builder, gate)
        .await?
        .ok_or_else(|| eyre!("paid entry requires four running validators"))?;
    let result = Box::pin(timeout(Duration::from_mins(20), async {
        let mut finality =
            Box::pin(TestFinality::new(&network, accounts, None, None, pricing)).await?;
        let trust = StockTrustV1::from_pinned_roster(
            finality.policy.network,
            finality.policy.chain.clone(),
            finality.policy.schema,
            finality.policy.first..=finality.policy.last,
            finality.policy.witnesses.clone(),
        )?;
        let (terminal, _) = Box::pin(play(
            &network,
            &key,
            gameplay,
            &exchange,
            &other,
            Evidence::Baseline(&mut finality, &trust),
            browser_post,
        ))
        .await?;
        let relay = client(&network.peers()[0], &relayer)?;
        let (paid, _) = Box::pin(settle(
            &network,
            &relay,
            &RelayWallet::Native(relayer),
            &terminal,
            &mut finality,
            &trust,
            false,
        ))
        .await?;
        ensure!(paid.liability.is_zero(), "unpaid Stock entry result");
        Ok(())
    }))
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("desktop entry time limit"))?
}

pub(super) fn browser_transport(builder: NetworkBuilder) -> Result<NetworkBuilder> {
    use iroha_config::parameters::defaults::{connect, network};
    // Exercise the shipping frame and relay budgets with the bounded
    // session counts from the execution-proof transport profile.
    let frame = i64::try_from(connect::FRAME_MAX_BYTES)?;
    let buffer = i64::try_from(connect::SESSION_BUFFER_MAX_BYTES)?;
    let relay = i64::try_from(network::MAX_FRAME_BYTES_CONNECT.get())?;
    Ok(builder.with_config_layer(|layer| {
        layer
            .write(["torii", "connect", "enabled"], true)
            .write(["torii", "connect", "frame_max_bytes"], frame)
            .write(["torii", "connect", "session_buffer_max_bytes"], buffer)
            .write(["torii", "connect", "ws_max_sessions"], 16_i64)
            .write(["torii", "connect", "ws_per_ip_max_sessions"], 8_i64)
            .write(["network", "max_frame_bytes_connect"], relay);
    }))
}

pub(super) enum Evidence<'a> {
    Baseline(&'a mut TestFinality, &'a StockTrustV1),
    Keyed(&'a operator::Deployment, Pricing),
}

pub(super) async fn play(
    network: &Network,
    key: &PublicKey,
    gameplay: PublicKey,
    exchange: &PrivateDirectory,
    other: &KeyPair,
    evidence: Evidence<'_>,
    browser_post: bool,
) -> Result<(ReplayGameSessionV1, SignedTransaction)> {
    selection::check(network).await?;
    let session_id = Hash::new(b"stock-retained-checkpoint-four-validator-gate-v1");
    let mut rules = manifest(stock_application_id_v1(), stock_replay_profile_id_v1());
    rules.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    let asset: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    let pricing = match &evidence {
        Evidence::Baseline(finality, _) => finality.balances.pricing,
        Evidence::Keyed(_, pricing) => *pricing,
    };
    let stake = Quantity::from(pricing.stake());
    let host = network.peers()[0].client();
    let mut gate = EntryGate {
        network,
        relay: &host,
        key,
        evidence,
        session_id,
        asset: &asset,
        browser_post,
        pricing,
    };
    let open = OpenGameSessionV1::new(session_id, rules, asset.clone(), stake.clone(), 200);
    let (opened, _) =
        Box::pin(gate.execute(&exchange.create_child("open")?, open.into(), None)).await?;
    let join = |input_key, car| JoinGameSessionV1 {
        session_id,
        input_key,
        application_data: vec![car],
        resources: Vec::new(),
        invitation: None,
        expected_manifest_hash: opened.manifest_hash,
        expected_asset_definition: asset.clone(),
        expected_stake: stake.clone(),
    };
    let (joined, _) = Box::pin(gate.execute(
        &exchange.create_child("join")?,
        join(gameplay.clone(), 0).into(),
        Some(&opened),
    ))
    .await?;
    ensure!(
        joined.participants.len() == 1 && joined.participants[0].input_key == gameplay,
        "wrong driver key"
    );
    let other_gameplay = test_key(92)?;
    let opponent = client(&network.peers()[0], other)?;
    let approved = pricing
        .prepare(&opponent, join(other_gameplay.public_key().clone(), 1))
        .await?;
    ensure!(
        opponent
            .account_client()
            .submit_transaction_and_wait(&approved)
            .await?
            == approved.hash(),
        "second driver entry failed"
    );
    let full = record(&host, session_id).await?;
    Box::pin(gate.prove(height(&host).await?, &approved)).await?;
    let (started, _) = Box::pin(gate.execute(
        &exchange.create_child("start")?,
        StartGameSessionV1 { session_id }.into(),
        Some(&full),
    ))
    .await?;
    let replay = [1u8, 0].repeat(usize::try_from(RACE_MAX_TICKS_V1)?);
    let checkpoint = derive_stock_checkpoint_v1(&started, &replay)?;
    let dir = exchange.create_child("checkpoint")?;
    let admission = iroha_data_model::game::GameAdmissionBodyV1::from_replay_session(&started);
    dir.write_atomic(
        "unsigned.norito",
        &checkpoint.encode(),
        PublishMode::CreateNew,
    )?;
    dir.write_atomic("replay.bin", &replay, PublishMode::CreateNew)?;
    dir.write_atomic(
        "admission.norito",
        &admission.encode(),
        PublishMode::CreateNew,
    )?;
    dir.write_atomic(
        "gameplay.json",
        &norito::json::to_vec(&norito::json!({
            "network_hex": (hex::encode(network.network_id().encode()))
        }))?,
        PublishMode::CreateNew,
    )?;
    let mut signed = SignedStockCheckpointV1 {
        checkpoint,
        replay,
        signatures: Vec::new(),
    };
    let message = stock_checkpoint_message_v1(&started, &signed);
    let driver = signature(&dir, "gameplay-signature.bin").await?;
    driver.verify(&gameplay, &message)?;
    signed.signatures = vec![
        GameSlotSignatureV1 {
            slot: 0,
            signature: driver,
        },
        GameSlotSignatureV1 {
            slot: 1,
            signature: Signature::try_new(other_gameplay.private_key(), &message)?,
        },
    ];
    let checkpoint = CommitStockCheckpointV1 {
        session_id,
        checkpoint: signed,
        frontier: None,
    };
    let finished = iroha_wallet::stock::StockRecoveryV1::Checkpoint(checkpoint.clone()).validate(
        &started,
        started.deadline_height,
        0,
    )?;
    let result = iroha_wallet::stock::stock_certificate_outcome_v1(&finished)?
        .ok_or_else(|| eyre!("the race is not finished"))?;
    ensure!(
        result.winner_slots == [0] && result.terminal_tick == RACE_MAX_TICKS_V1,
        "unexpected race outcome"
    );
    Box::pin(gate.execute(&dir, checkpoint.into(), Some(&started))).await
}

struct EntryGate<'a> {
    network: &'a Network,
    relay: &'a Client,
    key: &'a PublicKey,
    evidence: Evidence<'a>,
    session_id: Hash,
    asset: &'a AssetDefinitionId,
    browser_post: bool,
    pricing: Pricing,
}

impl EntryGate<'_> {
    fn policy(&self) -> Result<Vec<u8>> {
        match &self.evidence {
            Evidence::Baseline(finality, _) => Ok(norito::encode_canonical(&finality.policy)?),
            Evidence::Keyed(operator, _) => operator.entry_policy(),
        }
    }

    async fn prove(&mut self, through: u64, tx: &SignedTransaction) -> Result<()> {
        match &mut self.evidence {
            Evidence::Baseline(finality, _) => {
                Box::pin(finality.prove_through(self.network, through, tx)).await?;
                Ok(())
            }
            Evidence::Keyed(operator, _) => {
                operator.entry_receipt(through, self.session_id, tx).await
            }
        }
    }

    async fn read(
        &mut self,
        row: &ReplayGameSessionV1,
        exchange: &PrivateDirectory,
        prior: Option<StockPositionV1>,
        executed: bool,
    ) -> Result<(StockPositionV1, Vec<u8>)> {
        match &mut self.evidence {
            Evidence::Baseline(finality, trust) => {
                let (position, _, frame) = Box::pin(finality.wallet_read(
                    self.network,
                    trust,
                    row,
                    prior,
                    Some(exchange),
                    executed,
                ))
                .await?;
                Ok((position, frame))
            }
            Evidence::Keyed(operator, _) => {
                operator.entry_read(exchange, row, height(self.relay).await?, prior, executed)
            }
        }
    }

    async fn execute(
        &mut self,
        exchange: &PrivateDirectory,
        instruction: InstructionBox,
        before: Option<&ReplayGameSessionV1>,
    ) -> Result<(ReplayGameSessionV1, SignedTransaction)> {
        let session_id = self.session_id;
        let network = self.network.network_id();
        let approval = if let Some(row) = before {
            let pair = Box::pin(self.read(row, exchange, None, false)).await?;
            exchange.write_atomic("approval.norito", &pair.1, PublishMode::CreateNew)?;
            Some(pair)
        } else {
            None
        };
        let mut builder =
            TransactionBuilder::new(network, AccountId::new(self.key.clone()), fees())
                .with_instructions([instruction]);
        builder
            .set_creation_time(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?)
            .set_ttl(Duration::from_secs(120));
        let mut payload = builder.into_payload()?;
        let intent = quote::quote(self.relay, &payload, self.key, exchange).await?;
        let [charge] = intent.charge_limits() else {
            return Err(eyre!("expected exactly one entry fee"));
        };
        ensure!(
            payload.fee_payment.has_same_payer_and_gas_bound(&intent)
                && charge.kind == FeeChargeKind::Nexus
                && charge.asset_definition_id == *self.asset,
            "invalid entry fee"
        );
        self.pricing.check(&charge.max_amount)?;
        let max_fee = charge.max_amount.to_string();
        payload.fee_payment = intent;
        let requested = TransactionBuilder::from_payload(payload)?;
        let endpoint = self.relay.client().endpoint();
        ensure!(
            endpoint.scheme() == "http" && endpoint.host_str() == Some("127.0.0.1"),
            "loopback Torii required"
        );
        let port = endpoint.port().ok_or_else(|| eyre!("no Torii port"))?;
        let mut request = norito::json!({
            "torii_port": (port), "network_hex": (hex::encode(network.encode())),
            "session_id": (session_id), "asset_definition": (self.asset.to_string()), "max_fee": (max_fee)
        });
        if let Some((position, _)) = &approval {
            let obj = request
                .as_object_mut()
                .ok_or_else(|| eyre!("missing request object"))?;
            obj.insert(
                "height".to_string(),
                norito::json::Value::String(position.height.to_string()),
            );
            obj.insert(
                "digest_hex".to_string(),
                norito::json::Value::String(hex::encode(position.digest)),
            );
        }
        let policy = self.policy()?;
        exchange.write_atomic("policy.norito", &policy, PublishMode::CreateNew)?;
        exchange.write_atomic(
            "payload.bin",
            &requested.encode_payload(),
            PublishMode::CreateNew,
        )?;
        exchange.write_atomic(
            "request.json",
            &norito::json::to_vec(&request)?,
            PublishMode::CreateNew,
        )?;
        let approved = requested
            .try_build_with_signature(signature(exchange, "signature.bin").await?, self.key)?;
        approved.verify_signature()?;
        let envelope = approved.encode_versioned();
        ensure!(
            exchange.read("signed.bin", envelope.len())?.as_slice() == envelope.as_slice(),
            "wire transaction mismatch"
        );
        if self.browser_post {
            // Never resubmit or fall back to Rust on a missing browser POST.
            let hash = approved.hash();
            let applied = self
                .relay
                .client()
                .wait_until_transaction_applied_local(
                    hash,
                    iroha::client::TransactionWaitOptions {
                        timeout: Duration::from_secs(120),
                        ..Default::default()
                    },
                )
                .await?;
            ensure!(
                applied.hash == hash.to_string(),
                "browser entry confirmation mismatch"
            );
        } else {
            ensure!(
                self.relay
                    .account_client()
                    .submit_transaction_and_wait(&approved)
                    .await?
                    == approved.hash(),
                "entry confirmation mismatch"
            );
        }
        let row = record(self.relay, session_id).await?;
        let through = height(self.relay).await?;
        Box::pin(self.prove(through, &approved)).await?;
        let (tip, frame) =
            Box::pin(self.read(&row, exchange, approval.as_ref().map(|(pos, _)| *pos), true))
                .await?;
        let hash = approved.hash_as_entrypoint();
        let checked = if let Some((pos, source)) = approval {
            StockFinalityPolicyV1::verify_receipt(
                &policy, &source, &frame, network, session_id, pos, hash,
            )?
        } else {
            StockFinalityPolicyV1::verify_open_receipt(
                &policy, &frame, network, session_id, None, hash,
            )?
        };
        ensure!(
            checked.session == row && checked.tip == tip,
            "wallet execution row mismatch"
        );
        exchange.write_atomic("execution.norito", &frame, PublishMode::CreateNew)?;
        exchange.write_atomic(
            "receipt.json",
            &norito::json::to_vec(&norito::json!({
                "height":(tip.height.to_string()), "digest_hex":(hex::encode(tip.digest)),
                "hash_hex":(hex::encode(hash.as_ref()))
            }))?,
            PublishMode::CreateNew,
        )?;
        Ok((row, approved))
    }
}
