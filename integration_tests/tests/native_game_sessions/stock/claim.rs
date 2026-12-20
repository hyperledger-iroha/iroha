//! An issuer-side hold can defer a transfer, but it cannot alter a winner,
//! consume the reserve or make either driver sign again.
use super::*;

/// The narrow test operator can restore incoming transfers to slot zero.
/// The relayer and both drivers lack that grant.
pub(super) async fn enable_receiving(
    network: &Network,
    controller: &Client,
    owed: &GameSessionRecordV1,
    finality: &mut TestFinality,
) -> Result<()> {
    ensure!(
        owed.liability == Quantity::from(custody::PRIZE),
        "the full award must still be in custody"
    );
    let signed = prepare_instruction(controller, custody::enable(owed), fees()).await?;
    let hash = controller
        .account_client()
        .submit_transaction_and_wait(&signed)
        .await?;
    ensure!(hash == signed.hash(), "wrong control transaction");
    let at = height(controller).await?;
    let peers: Vec<_> = network.peers().iter().collect();
    Box::pin(assert_finalized_state_at(
        network,
        &peers,
        at,
        Some(&signed),
    ))
    .await?;
    let (executed, _) = Box::pin(finality.prove_through(network, at, &signed)).await?;
    ensure!(
        executed == at && record(controller, owed.session_id).await? == *owed,
        "restoring incoming transfers changed the award"
    );
    Ok(())
}

/// A new approval pays the entire outstanding amount to its original owner.
pub(super) async fn redeem(
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    owed: &GameSessionRecordV1,
    finality: &mut TestFinality,
    trust: &StockTrustV1,
    settled_at: StockPositionV1,
) -> Result<()> {
    let session_id = owed.session_id;
    let (position, authenticated, approval_frame) = Box::pin(finality.wallet_read(
        network,
        trust,
        owed,
        Some(settled_at),
        wallet.exchange(),
        false,
    ))
    .await?;
    ensure!(
        authenticated.claim_source()? == owed.encode() && position.height > settled_at.height,
        "expected the unchanged claim at a new authenticated height"
    );
    let owner = owed.participants[0].account.clone();
    let amount = Quantity::from(custody::PRIZE);
    let instruction = ClaimGamePayoutV1::new(session_id, 0, owner.clone(), amount.clone());
    let outcome = owed
        .result
        .as_ref()
        .ok_or_else(|| eyre!("missing terminal result"))?;
    let approved = Box::pin(approval::sign(
        network,
        relay,
        wallet,
        finality,
        trust,
        approval::Request {
            source: owed,
            outcome,
            position,
            approval_frame: &approval_frame,
            instruction: instruction.into(),
            action: StockActionV1::Claim {
                slot: 0,
                owner,
                amount,
            },
        },
    ))
    .await?;
    let hash = relay
        .account_client()
        .submit_transaction_and_wait(&approved)
        .await?;
    ensure!(hash == approved.hash(), "wrong claim confirmation");
    let paid = record(relay, session_id).await?;
    let mut expected = owed.clone();
    expected.revision += 1;
    expected.liability = Quantity::zero();
    expected.payout_claims[0].remaining = Quantity::zero();
    ensure!(
        paid == expected,
        "claim changed history or left an unpaid amount"
    );
    validate_retained_stock_history_v1(&paid)?;
    Box::pin(assert_replicas(network, &paid, 4)).await?;
    let at = height(relay).await?;
    let peers: Vec<_> = network.peers().iter().collect();
    Box::pin(assert_finalized_state_at(
        network,
        &peers,
        at,
        Some(&approved),
    ))
    .await?;
    let (executed, committed) = Box::pin(finality.prove_through(network, at, &approved)).await?;
    ensure!(executed == at && at > position.height, "wrong claim height");
    let (tip, after, execution_frame) = Box::pin(finality.wallet_read(
        network,
        trust,
        &paid,
        Some(position),
        wallet.exchange(),
        true,
    ))
    .await?;
    after.verify_claim(&authenticated, approved.hash_as_entrypoint(), &committed)?;
    ensure!(
        after.claim_source().is_err(),
        "a paid award is still claimable"
    );
    let confirmed = StockFinalityPolicyV1::verify_receipt(
        &norito::encode_canonical(&finality.policy)?,
        &approval_frame,
        &execution_frame,
        network.network_id(),
        session_id,
        position,
        approved.hash_as_entrypoint(),
    )?;
    ensure!(
        confirmed.tip == tip && confirmed.session == paid,
        "portable claim receipt differs from native execution"
    );
    wallet.publish_receipt(tip, &approved, owed, &paid, &execution_frame)?;
    eprintln!(
        "Stock deferred claim: height={at} transaction={hash} digest={} paid_slot=0 paid={} liability={}",
        hex::encode(tip.digest),
        paid.payout_claims[0].amount,
        paid.liability
    );
    Ok(())
}
