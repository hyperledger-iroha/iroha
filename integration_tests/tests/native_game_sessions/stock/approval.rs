//! Both funded operations require a fresh quote, independent replay,
//! one exact consent and the signature of an unrelated ML-DSA fee payer.
use super::*;

pub(super) struct Request<'a> {
    pub source: &'a ReplayGameSessionV1,
    pub outcome: &'a GameOutcomeV1,
    pub position: StockPositionV1,
    pub approval_frame: &'a [u8],
    pub instruction: InstructionBox,
    pub action: StockActionV1,
}

pub(super) enum Evidence<'a> {
    Live(&'a mut TestFinality, &'a StockTrustV1),
    Commissioned(&'a StockFinalityPolicyV1),
}

pub(super) async fn sign(
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    finality: &mut TestFinality,
    trust: &StockTrustV1,
    request: Request<'_>,
) -> Result<SignedTransaction> {
    sign_from_policy(
        network,
        relay,
        wallet,
        Evidence::Live(finality, trust),
        request,
    )
    .await
}

// The commissioned desktop case supplies public operator pages and a keyed
// observation. A native wallet still requires its own fresh validator reads.
pub(super) async fn sign_from_policy(
    network: &Network,
    relay: &Client,
    wallet: &RelayWallet,
    evidence: Evidence<'_>,
    request: Request<'_>,
) -> Result<SignedTransaction> {
    let Request {
        source,
        outcome,
        position,
        approval_frame,
        instruction,
        action,
    } = request;
    let session_id = source.session_id;
    let relayer = &wallet.account();
    let before = height(relay).await?;
    ensure!(
        before == position.height,
        "Stock source advanced before the fee quote"
    );
    let creation_time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let ttl = Duration::from_secs(120);
    let mut builder = TransactionBuilder::new(source.network_id, relayer.clone(), fees())
        .with_instructions([instruction]);
    builder.set_creation_time(creation_time).set_ttl(ttl);
    let mut payload = builder.into_payload()?;
    let intent = match wallet {
        RelayWallet::Native(_) => {
            relay
                .account_client()
                .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
                .await?
                .intent
        }
        RelayWallet::Desktop { key, exchange } => {
            quote::quote(relay, &payload, key, exchange).await?
        }
    };
    let [charge] = intent.charge_limits() else {
        return Err(eyre!("expected exactly one Stock fee limit"));
    };
    ensure!(
        payload.fee_payment.has_same_payer_and_gas_bound(&intent)
            && charge.kind == FeeChargeKind::Nexus
            && charge.asset_definition_id == source.asset_definition,
        "unexpected Stock fee payer, asset or limit"
    );
    let pricing = match &evidence {
        Evidence::Live(finality, _) => finality.balances.pricing,
        Evidence::Commissioned(_) => Pricing::Standard,
    };
    pricing.check(&charge.max_amount)?;
    let max_fee = charge.max_amount.clone();
    payload.fee_payment = intent;
    let requested = TransactionBuilder::from_payload(payload)?;
    let approved = match wallet {
        RelayWallet::Native(_) => {
            let Evidence::Live(finality, trust) = evidence else {
                return Err(eyre!("missing native wallet reads"));
            };
            // The wallet owns the approval and signature. Its test-only confirmation
            // checks the exact reviewed digest and outcome, with no ambient signing API.
            let temp = tempfile::tempdir()?;
            let store = WalletStore::open(&temp.path().join("wallets"), None)?;
            let context = WalletNetwork::new(
                network.network_id(),
                network.chain_id(),
                relay.client().endpoint().clone(),
                relay.client().account_chain_discriminant(),
            )?;
            let wallet =
                store.import_key_pair("stock-relayer", &context, relay.client().key_pair())?;
            let order = StockOrderV1 {
                wallet,
                trust_profile: iroha_wallet::stock::StockTrustProfileV1::Strict,
                session_id,
                revision: source.revision,
                xor_asset: source.asset_definition.clone(),
                max_fee,
                sponsor: None,
                creation_time_ms: u64::try_from(creation_time.as_millis())?,
                ttl_ms: u64::try_from(ttl.as_millis())?,
                action,
            };
            tokio::task::block_in_place(|| {
                store.approve_stock(
                    &order,
                    &requested.encode_payload(),
                    || {
                        // Refresh under a new signed challenge on all three wallet reads.
                        let cut = tokio::runtime::Handle::current()
                            .block_on(Box::pin(finality.witnessed_cut(network, trust, source)))?;
                        Ok(cut.checked)
                    },
                    |review| {
                        ensure!(
                            // The review borrows the wallet's exact selection.
                            std::ptr::eq(review.order, &order)
                                && review.height == position.height
                                && review.session == source
                                && review.outcome == outcome
                                && review.awards
                                    == [Quantity::from(pricing.prize()), Quantity::zero()]
                                && review.payload_hash == requested.payload_hash(),
                            "Stock wallet review differs from the requested funded action"
                        );
                        Ok(Some(review.payload_hash))
                    },
                )
            })?
        }
        RelayWallet::Desktop { key, exchange } => {
            // One-time private files. Publish metadata last so the desktop
            // never observes a partial request or a mixed evidence snapshot.
            let endpoint = relay.client().endpoint();
            ensure!(
                endpoint.scheme() == "http" && endpoint.host_str() == Some("127.0.0.1"),
                "account inspection requires the test network on IPv4 loopback"
            );
            let port = endpoint
                .port()
                .ok_or_else(|| eyre!("expected local Torii port"))?;
            let request = norito::json!({
                "torii_port": (port),
                "network_hex": (hex::encode(source.network_id.encode())),
                "session_id": (session_id),
                "asset_definition": (source.asset_definition.to_string()),
                "max_fee": (max_fee.to_string()),
                "height": (position.height.to_string()),
                "digest_hex": (hex::encode(position.digest))
            });
            let policy = match evidence {
                Evidence::Live(finality, _) => &finality.policy,
                Evidence::Commissioned(policy) => policy,
            };
            exchange.write_atomic(
                "policy.norito",
                &norito::encode_canonical(policy)?,
                PublishMode::CreateNew,
            )?;
            exchange.write_atomic("approval.norito", approval_frame, PublishMode::CreateNew)?;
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
            let signed = signature(exchange, "signature.bin").await?;
            let transaction = requested.try_build_with_signature(signed, key)?;
            // The app and Rust independently build the versioned signed
            // envelope. An intent hash alone would not compare the signature
            // or the authority witness actually supplied to the ledger.
            let envelope = transaction.encode_versioned();
            ensure!(
                exchange.read("signed.bin", envelope.len())?.as_slice() == envelope.as_slice(),
                "browser and Rust assembled different signed transactions"
            );
            transaction
        }
    };
    ensure!(
        approved.network_id() == Some(&source.network_id)
            && approved.authority() == relayer
            && relayer.single_key_algorithm() == Ok(Algorithm::MlDsa),
        "Stock requires the independent ML-DSA-65 relayer on the original network"
    );
    approved.verify_signature()?;
    Ok(approved)
}
