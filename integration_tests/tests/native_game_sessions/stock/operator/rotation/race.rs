//! The browser posts its checkpoint at the last incumbent height. The new
//! witnesses attest the unchanged row on a prefix pinned by that checkpoint.
use super::*;
use keyed::RowSource;

const WINDOW: Window = Window {
    epoch: 20,
    ready_first: 32,
};
const ACTIVATIONS: [u64; keyed::STEPS] = [10, 15, 20, 25, 31];
const OPEN: u64 = WINDOW.ready_first + 4;
const CHECKPOINT: u64 = WINDOW.boundary();
const REVIEW: u64 = WINDOW.first();
const SETTLED: u64 = REVIEW + 1;
const _: () = assert!(OPEN + 4 == CHECKPOINT);

pub(super) async fn run(pricing: Pricing) -> Result<()> {
    init_instruction_registry();
    ensure!(
        std::env::var_os("STOCK_TEST_BROWSER_POST").as_deref() == Some(std::ffi::OsStr::new("1"))
            && std::env::var_os("STOCK_KEYED_MIRROR_DIR").is_some(),
        "expected Chromium submission and a new public mirror destination"
    );
    let wallet = desktop_wallet()?;
    let other = test_key(82)?;
    let payer = test_key(83)?;
    let accounts = [wallet.account(), account(&other), account(&payer)];
    ensure!(accounts[0] != accounts[1] && accounts[0] != accounts[2]);
    let (recipe, schema) = keyed::founding_plan(Schedule::PqNpos, ACTIVATIONS)?;
    let (builder, _profile) =
        wallet_profile(true, || pricing.configure(game_network_builder(&accounts)?))?;
    let builder = keyed::configure(entry::browser_transport(builder)?, recipe)?;
    let (network, admission) = build(builder, WINDOW)?;
    let homes = Homes::commission(&network, WINDOW, schema, OPEN, false)?;
    let result = timeout(
        Duration::from_mins(45),
        Box::pin(exercise(
            &network, &homes, &admission, wallet, other, payer, pricing,
        )),
    )
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("paid browser handoff timed out"))?
}

// Every replica should contain exactly one successful paid input. The entry
// gate separately matches each signed authorization against its original.
fn paid_input(block: &SignedBlock) -> Result<()> {
    let mut inputs = block.network_entrypoints();
    let Some(TransactionEntrypoint::External(input)) = inputs.next() else {
        return Err(eyre!("missing paid input at H{}", block.header().height()));
    };
    ensure!(
        inputs.next().is_none() && input.authority().single_key_algorithm() == Ok(Algorithm::MlDsa)
    );
    assert_paid_game_transaction(block, input)
}

async fn agree(network: &Network, at: u64, expected: &ReplayGameSessionV1) -> Result<()> {
    applied(network, at).await?;
    for (index, peer) in peers(network).enumerate() {
        ensure!(
            record(&peer.client(), expected.session_id).await? == *expected,
            "session differs on replica {index} at H{at}"
        );
    }
    Ok(())
}

async fn exercise(
    network: &Network,
    homes: &Homes,
    admission: &Admission,
    wallet: RelayWallet,
    other: KeyPair,
    payer: KeyPair,
    pricing: Pricing,
) -> Result<()> {
    let RelayWallet::Desktop { key, exchange } = wallet else {
        return Err(eyre!("desktop controller missing"));
    };
    let gameplay = PublicKey::from_bytes(Algorithm::MlDsa, &exchange.read("gameplay.bin", 1952)?)?;
    ensure!(gameplay != key, "controller cannot be the gameplay key");
    let mut audit = Audit::new(network, homes)?;
    network.start_all().await?;
    applied(network, 1).await?;
    for at in 2..=5 {
        admission.submit(network, at, None).await?;
        applied(network, at).await?;
    }
    let funding = client(&network.validators()[0], &payer)?;
    for (step, at) in ACTIVATIONS.into_iter().enumerate() {
        Box::pin(keyed::activate(network, &funding, step, at)).await?;
        applied(network, at).await?;
    }
    let before_ready = WINDOW.ready_first - 1;
    homes.deployment.replicate(2, before_ready).await?;
    audit.verify(
        network,
        homes,
        |block| {
            if block.header().height().get() <= 5 {
                admission.verify_paid(block)
            } else {
                paid_input(block)
            }
        },
        2,
        before_ready,
    )?;
    eprintln!("All eight operators authenticated the first election and keyed State");
    for at in WINDOW.ready_first..OPEN {
        admission.submit(network, at, audit.preparation()).await?;
        applied(network, at).await?;
    }
    homes
        .deployment
        .replicate(WINDOW.ready_first, OPEN - 1)
        .await?;
    audit.verify(
        network,
        homes,
        |block| admission.verify_paid(block),
        WINDOW.ready_first,
        OPEN - 1,
    )?;
    eprintln!("All four replacements admitted, awaiting browser entry at H{OPEN}");
    let (source, checkpoint_tx) = Box::pin(entry::play(
        network,
        &key,
        gameplay,
        &exchange,
        &other,
        entry::Evidence::Keyed(&homes.deployment, pricing),
        true,
    ))
    .await?;
    agree(network, CHECKPOINT, &source).await?;
    audit.verify(
        network,
        homes,
        |block| {
            if block.header().height().get() == CHECKPOINT {
                assert_paid_game_transaction(block, &checkpoint_tx)
            } else {
                paid_input(block)
            }
        },
        OPEN,
        CHECKPOINT,
    )?;
    let checkpoint = checkpoint_position(&homes.deployment, &source)?;
    let balances = Box::pin(keyed::payout::Audit::at_checkpoint(
        network, &source, pricing,
    ))
    .await?;
    let successor = homes.successor(network)?;
    eprintln!("Verified browser checkpoint and full committee change at H{CHECKPOINT}");
    restart_at_handoff(network, CHECKPOINT).await?;
    agree(network, CHECKPOINT, &source).await?;

    // The first paid log refreshes the proof after restart without touching the race.
    admission.submit(network, REVIEW, None).await?;
    agree(network, REVIEW, &source).await?;
    successor.replicate(REVIEW, REVIEW).await?;
    audit.verify(
        network,
        homes,
        |block| admission.verify_paid(block),
        REVIEW,
        REVIEW,
    )?;
    let session = source.session_id;
    let id = hex::encode(session.as_ref());
    let row = Box::pin(keyed::desktop::public_row(
        network,
        &network.committee_validators()[3],
        &id,
        REVIEW,
    ))
    .await?;
    successor.publish_observation(REVIEW, &id, RowSource::Public(&row))?;
    let mut reader = history(&successor, REVIEW, Some(checkpoint))?;
    let before = publication(
        &successor,
        &format!("observation-{id}-{REVIEW}.stock"),
        REVIEW,
    )?;
    let review = reader.review(&before, session)?;
    ensure!(
        review.tip.height == REVIEW && review.session == source,
        "wrong post-handoff award"
    );
    Box::pin(balances.verify(network, false)).await?;
    let (proof, outcome) = derive_stock_settlement_v1(&review.session)?;
    verify_stock_settlement_v1(&review.session, &proof, &outcome)?;
    ensure!(
        outcome.winner_slots == [0]
            && source
                .participants
                .iter()
                .all(|p| p.account != account(&payer))
    );
    let relay = client(&network.committee_validators()[0], &payer)?;
    let tx = pricing
        .prepare(&relay, SettleStockSessionV1::new(session, proof, outcome))
        .await?;
    ensure!(
        relay
            .account_client()
            .submit_transaction_and_wait(&tx)
            .await?
            == tx.hash()
    );
    let settled = record(&relay, session).await?;
    ensure!(
        settled.phase == GamePhaseV1::Settled
            && settled.liability.is_zero()
            && settled.payout_claims.len() == 1
            && settled.payout_claims[0].slot == 0
            && settled.payout_claims[0].amount == Quantity::from(pricing.prize())
            && settled.payout_claims[0].remaining.is_zero(),
        "unpaid or incorrect award"
    );
    agree(network, SETTLED, &settled).await?;
    Box::pin(balances.verify(network, true)).await?;
    successor.replicate(SETTLED, SETTLED).await?;
    audit.verify(
        network,
        homes,
        |block| assert_paid_game_transaction(block, &tx),
        SETTLED,
        SETTLED,
    )?;
    successor.publish_observation(SETTLED, &id, RowSource::Retained)?;
    let hash = tx.hash_as_entrypoint();
    let tx_hex = hex::encode(hash.as_ref());
    successor.issue_receipt(SETTLED, &id, &tx_hex, true)?;
    ensure!(
        publication(&successor, &format!("review-{id}-{tx_hex}.stock"), REVIEW)? == before,
        "public review differs from the authenticated terminal observation"
    );
    let page = publication(&successor, &format!("history-{SETTLED}.stock"), SETTLED)?;
    ensure!(reader.advance(&page, SETTLED)? == SETTLED);
    let receipt = publication(&successor, &format!("receipt-{id}-{tx_hex}.stock"), SETTLED)?;
    let verified = reader.receipt(&receipt, session, hash, false)?;
    ensure!(verified.tip.height == SETTLED && verified.session == settled);
    println!(
        "\nSTOCK_KEYED_RECEIPT={} {id} {SETTLED} {tx_hex}",
        hex::encode(network.network_id().as_bytes())
    );
    Ok(())
}

fn publication(deployment: &Deployment, name: &str, height: u64) -> Result<Vec<u8>> {
    let public = deployment
        .public
        .open_child(hex::encode(deployment.network.as_bytes()))?;
    let bytes = public.read(name, StockFinalityPolicyV1::MAX_EVIDENCE_BYTES + 8)?;
    ensure!(
        bytes.starts_with(&height.to_be_bytes()),
        "wrong height in {name}"
    );
    Ok(bytes[8..].to_vec())
}

fn history(
    deployment: &Deployment,
    through: u64,
    prior: Option<StockPositionV1>,
) -> Result<StockHistoryV1> {
    let mut history = StockHistoryV1::new(&deployment.entry_policy()?, deployment.network, prior)?;
    for at in 1..=through {
        let page = publication(deployment, &format!("history-{at}.stock"), at)?;
        ensure!(history.advance(&page, through)? == at);
    }
    Ok(history)
}

fn checkpoint_position(
    deployment: &Deployment,
    source: &ReplayGameSessionV1,
) -> Result<StockPositionV1> {
    let id = hex::encode(source.session_id.as_ref());
    let row = publication(
        deployment,
        &format!("observation-{id}-{CHECKPOINT}.stock"),
        CHECKPOINT,
    )?;
    let old = history(deployment, CHECKPOINT, None)?.authenticate(&row, source.session_id)?;
    ensure!(old.session == *source && old.tip.height == CHECKPOINT);
    Ok(old.tip)
}
