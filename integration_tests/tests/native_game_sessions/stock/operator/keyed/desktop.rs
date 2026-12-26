//! Independent desktop payer on the same production validator profile.
//! Only public proofs and the quote / signature exchange cross this boundary.
use super::*;
use iroha_data_model::execution_proofs::ExecutionProofEnvelopeV1;

const SETTLED: u64 = CHECKPOINT + 2;

// Fetch one scoped proof from the restarted node as an ordinary reader.
// No operator subscription, account, observer, client key or proxy is used.
// Treat the bounded bytes as untrusted until the independent witness checks.
pub(in super::super) async fn public_row(
    network: &Network,
    peer: &NetworkPeer,
    id: &str,
    height: u64,
) -> Result<PathBuf> {
    let origin = peer.torii_url();
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()?
        .get(format!(
            "{}/v1/games/sessions/{id}/proof",
            origin.trim_end_matches('/')
        ))
        .header("Accept", "application/x-norito")
        .send()
        .await?;
    ensure!(
        response.status() == reqwest::StatusCode::OK
            && response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                == Some("application/x-norito"),
        "public Stock proof unavailable: {}",
        response.status()
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= MAX_STATE_ROWS_FRAME_BYTES_V1.saturating_sub(bytes.len()),
            "oversized public Stock row"
        );
        bytes.extend_from_slice(&chunk);
    }
    let staging = OwnerDirectory::open(network.env_dir())?
        .create_private_child(format!("public-stock-row-{height}"))?;
    staging.write_atomic("row.norito", &bytes, PublishMode::CreateNew)?;
    Ok(staging.path().join("row.norito"))
}

pub(super) async fn settle(
    deployment: &Deployment,
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    source: &ReplayGameSessionV1,
    (proof, outcome): (ExecutionProofEnvelopeV1, GameOutcomeV1),
    deferred: bool,
) -> Result<(ReplayGameSessionV1, StockPositionV1)> {
    let statement =
        game_message_hash_v1(&source.network_id, "execution-statement", &proof.statement);
    let verification = game_message_hash_v1(
        &source.network_id,
        "execution-proof-verification",
        &(proof.profile_id, statement),
    );
    let prize = Quantity::from(custody::PRIZE);
    ensure!(source.liability == prize, "unexpected Stock pool");
    let mut expected = source.clone();
    expected.revision += 1;
    expected.phase = GamePhaseV1::Settled;
    expected.result = Some(outcome.clone());
    expected.verification_id = Some(verification);
    expected.terminal_at_height = Some(SETTLED);
    if !deferred {
        expected.liability = Quantity::zero();
    }
    expected.payout_claims = vec![GamePayoutClaimV1 {
        slot: 0,
        amount: prize,
        remaining: expected.liability.clone(),
    }];
    submit_instruction(
        relay,
        Log::new(Level::INFO, "Stock review after restart".to_owned()),
        fees(),
    )
    .await?;
    let round = Round {
        source,
        expected,
        instruction: SettleStockSessionV1::new(source.session_id, proof, outcome).into(),
        action: StockActionV1::Settle,
        previous: None,
    };
    Box::pin(execute(deployment, network, relay, wallet, round)).await
}

/// Restore incoming transfers independently of the drivers and relayer.
/// This block refreshes the claim observation without changing the award.
pub(super) async fn claim(
    deployment: &Deployment,
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    controller: &Client,
    owed: &ReplayGameSessionV1,
    previous: StockPositionV1,
) -> Result<()> {
    let amount = Quantity::from(custody::PRIZE);
    ensure!(
        previous.height == SETTLED
            && owed.liability == amount
            && owed.payout_claims[0].remaining == amount,
        "missing six-XOR reserve"
    );
    let owner = owed.participants[0].account.clone();
    let mut expected = owed.clone();
    expected.revision += 1;
    expected.liability = Quantity::zero();
    expected.payout_claims[0].remaining = Quantity::zero();
    let round = Round {
        source: owed,
        expected,
        instruction: ClaimGamePayoutV1::new(owed.session_id, 0, owner.clone(), amount.clone())
            .into(),
        action: StockActionV1::Claim {
            slot: 0,
            owner,
            amount,
        },
        previous: Some(previous),
    };
    let RelayWallet::Desktop { key, exchange } = wallet else {
        return Err(eyre!("missing desktop claimant"));
    };
    let claim_wallet = RelayWallet::Desktop {
        key: key.clone(),
        exchange: exchange.create_child("claim")?,
    };
    submit_instruction(controller, custody::enable(owed), fees()).await?;
    Box::pin(execute(deployment, network, relay, &claim_wallet, round)).await?;
    Ok(())
}

struct Round<'a> {
    source: &'a ReplayGameSessionV1,
    expected: ReplayGameSessionV1,
    instruction: InstructionBox,
    action: StockActionV1,
    previous: Option<StockPositionV1>,
}

// Both transactions require a fresh witnessed source and their own fee
// approval. The claim must extend the already authenticated settlement.
async fn execute(
    deployment: &Deployment,
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    round: Round<'_>,
) -> Result<(ReplayGameSessionV1, StockPositionV1)> {
    let Round {
        source,
        expected,
        instruction,
        action,
        previous,
    } = round;
    let review = previous.map_or(CHECKPOINT, |tip| tip.height) + 1;
    let execution = review + 1;
    let session = source.session_id;
    let id = hex::encode(session.as_ref());
    let exchange = wallet.exchange().ok_or_else(|| eyre!("missing desktop"))?;
    let policy = deployment
        .policy
        .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
    let pins: StockFinalityPolicyV1 = decode(&policy)?;
    network.ensure_blocks(review).await?;
    deployment.replicate(review, review).await?;
    // A cold restart can outlast the consent window. The new block did
    // not touch this session, so automatic change retention is insufficient.
    let row = Box::pin(public_row(network, &network.peers()[3], &id, review)).await?;
    deployment.publish_observation(review, &id, RowSource::Public(&row))?;
    let before = archive(
        deployment,
        exchange,
        "approval",
        review,
        &format!("current-{id}.stock"),
    )?;
    let authenticated =
        StockFinalityPolicyV1::read(&policy, &before, deployment.network, session, previous)?;
    ensure!(
        authenticated.tip.height == review && authenticated.session == *source,
        "review changed"
    );
    let tx = Box::pin(approval::sign_from_policy(
        network,
        relay,
        wallet,
        approval::Evidence::Commissioned(&pins),
        approval::Request {
            source,
            outcome: expected
                .result
                .as_ref()
                .ok_or_else(|| eyre!("missing terminal result"))?,
            position: authenticated.tip,
            approval_frame: &before,
            instruction,
            action,
        },
    ))
    .await?;
    ensure!(
        relay
            .account_client()
            .submit_transaction_and_wait(&tx)
            .await?
            == tx.hash(),
        "desktop transaction changed"
    );
    let actual = record(relay, session).await?;
    ensure!(
        actual == expected,
        "desktop payout changed the reserve or retained history"
    );
    validate_retained_stock_history_v1(&actual)?;
    deployment.replicate(execution, execution).await?;
    deployment.publish_observation(execution, &id, RowSource::Retained)?;
    let hash = tx.hash_as_entrypoint();
    let hash_hex = hex::encode(hash.as_ref());
    deployment.issue_receipt(execution, &id, &hash_hex, false)?;
    let after = archive(
        deployment,
        exchange,
        "execution",
        execution,
        &format!("receipt-{id}-{hash_hex}.stock"),
    )?;
    let verified = StockFinalityPolicyV1::verify_receipt(
        &policy,
        &before,
        &after,
        deployment.network,
        session,
        authenticated.tip,
        hash,
    )?;
    ensure!(
        verified.tip.height == execution && verified.session == actual,
        "wrong desktop receipt"
    );
    let export = deployment.roots[0].open_child("export")?;
    let decisions = export.open_child("archive")?;
    let mut verifier = Deployment::verifier(&pins, &export)?;
    for h in 2..=execution {
        let block = PqArchivedDecisionV1::read(decisions.path(), h)?.verify(&mut verifier)?;
        if h == execution {
            assert_paid_game_transaction(block.block(), &tx)?;
        }
    }
    ensure!(
        Some(&verified.tip.digest) == verifier.tip_digest(),
        "wrong wallet lineage"
    );
    wallet.publish_receipt(verified.tip, &tx, source, &actual, &after)?;
    Box::pin(assert_replicas(network, &actual, 4)).await?;
    deployment.verify(execution, 0)?;
    Ok((actual, verified.tip))
}

fn decode<T: norito::NoritoSerialize + for<'a> norito::NoritoDeserialize<'a>>(
    frame: &[u8],
) -> Result<T> {
    Ok(norito::decode_canonical_with_limits(
        frame,
        norito::canonical_decode_limits(frame.len()),
    )?)
}

// Feed the desktop the original public pages, then reassemble the bounded
// offline archive for independent receipt verification and parity checks.
pub(super) fn archive(
    deployment: &Deployment,
    exchange: &PrivateDirectory,
    phase: &str,
    through: u64,
    name: &str,
) -> Result<Vec<u8>> {
    let public = deployment
        .public
        .open_child(hex::encode(deployment.network.as_bytes()))?;
    let frame = |file: &str, height: u64| -> Result<Vec<u8>> {
        let bytes = public.read(file, StockFinalityPolicyV1::MAX_EVIDENCE_BYTES + 8)?;
        ensure!(
            bytes.starts_with(&height.to_be_bytes()),
            "wrong published height"
        );
        Ok(bytes[8..].to_vec())
    };
    let mut genesis = None;
    let mut successors = Vec::new();
    for h in 1..=through {
        let bytes = frame(&format!("history-{h}.stock"), h)?;
        let page: StockHistoryPageV1 = decode(&bytes)?;
        ensure!(page.genesis.is_some() == (h == 1) && page.successors.len() == usize::from(h > 1));
        if h == 1 {
            genesis = page.genesis;
        }
        successors.extend(page.successors);
        let file = format!("history-{h}.norito");
        if phase == "approval" || through == *deployment.interval.start() || h == through {
            exchange.write_atomic(&file, &bytes, PublishMode::CreateNew)?;
        } else {
            ensure!(
                exchange.read(&file, bytes.len())?.as_slice() == bytes.as_slice(),
                "changed history page"
            );
        }
    }
    let bytes = frame(name, through)?;
    let row: StockObservationV1 = decode(&bytes)?;
    exchange.write_atomic(
        format!("{phase}-observation.norito"),
        &bytes,
        PublishMode::CreateNew,
    )?;
    exchange.write_atomic(
        format!("{phase}-height.txt"),
        through.to_string().as_bytes(),
        PublishMode::CreateNew,
    )?;
    let evidence = norito::encode_canonical(&StockEvidenceV1 {
        genesis: genesis.ok_or_else(|| eyre!("missing genesis"))?,
        successors,
        session: row.session,
        membership: row.membership,
        responses: row.responses,
    })?;
    ensure!(evidence.len() <= StockFinalityPolicyV1::MAX_EVIDENCE_BYTES);
    Ok(evidence)
}
