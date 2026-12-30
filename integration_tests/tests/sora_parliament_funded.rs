//! Article 18 existing-money exercise on four validators. All parties are
//! synthetic, all principal exists at genesis, and fees use a separate asset.
//! The native lock opener can cancel. This rehearses disbursement and
//! repayment, without conferring enforceable loss priority or monetary power.
use super::*;
use iroha::data_model::{
    isi::{
        Mint, Transfer,
        error::InstructionExecutionError,
        escrow::{CancelAssetLock, DrawdownAssetLock, OpenAssetLock},
    },
    prelude::{
        AssetDefinition, AssetDefinitionId, AssetEscrowKind, AssetEscrowStatus, EscrowId,
        FindAssetDefinitionById, FindAssetEscrowById, Quantity,
    },
    transaction::{TransactionEntrypoint, error::TransactionRejectionReason},
};
use iroha_model_base::domain::DomainId;
use iroha_test_network::Network;

#[test]
fn four_validator_i18_funded_samples_and_replayed_draw() -> Result<()> {
    let handle = std::thread::Builder::new()
        .name("parliament-funded-samples".into())
        .stack_size(PARLIAMENT_NETWORK_STACK_BYTES)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .thread_stack_size(PARLIAMENT_NETWORK_STACK_BYTES)
                .enable_all()
                .build()?
                .block_on(samples())
        })?;
    match handle.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn submit_sample(
    network: &Network,
    tip: &mut u64,
    signer: &Client,
    instruction: impl Into<InstructionBox>,
) -> Result<()> {
    let next = tip
        .checked_add(EXECUTION_CARRIER_BLOCKS)
        .ok_or_else(|| eyre!("sample transaction height overflow"))?;
    submit_parliament_instructions(signer, [instruction]).await?;
    enactment::observe_economic_height(network, next).await?;
    *tip = next;
    Ok(())
}

async fn reject_sample_draw(
    network: &Network,
    tip: &mut u64,
    signer: &Client,
    draw: DrawdownAssetLock,
    message: &str,
) -> Result<()> {
    let height = tip
        .checked_add(EXECUTION_CARRIER_BLOCKS)
        .ok_or_else(|| eyre!("refused draw height overflow"))?;
    let transaction = parliament_submission::prepare_parliament_transaction(signer, [draw]).await?;
    transaction.verify_signature()?;
    assert_eq!(transaction.authority(), signer.client().account());
    let err = tokio::time::timeout(
        OPERATION_TIMEOUT,
        signer
            .account_client()
            .submit_transaction_and_wait(&transaction),
    )
    .await?
    .expect_err("forbidden lock draw applied");
    let failure = err
        .chain()
        .find_map(|c| c.downcast_ref::<iroha::client::TransactionFinalityFailure>())
        .ok_or_else(|| eyre!("expected committed draw refusal {message:?}, received {err:#}"))?;
    failure.validate_for_hash(transaction.hash())?;
    assert_eq!(failure.response().status.kind, "Rejected");
    assert_eq!(failure.response().status.block_height, Some(height));
    enactment::observe_economic_height(network, height).await?;
    // A status observation alone cannot distinguish this from another
    // rejection. Authenticate the sole input and its joined execution result.
    let reason = InstructionExecutionError::InvariantViolation(message.to_owned().into());
    let expected =
        TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(reason));
    let mut context = None;
    for peer in network.peers() {
        let (_, certified) = finality::certified_block(network, &peer.client(), height).await?;
        assert_eq!(
            *context.get_or_insert_with(|| certified.context_id()),
            certified.context_id()
        );
        let block = certified.block();
        let [TransactionEntrypoint::External(input)] = block.external_entrypoints_slice() else {
            return Err(eyre!("expected the refused draw as the sole signed input"));
        };
        assert_eq!(input.encode_wire_v1()?, transaction.encode_wire_v1()?);
        let (_, output) = block
            .network_output_at(0)
            .ok_or_else(|| eyre!("missing certified draw execution"))?;
        assert_eq!(output.result.as_ref().err(), Some(&expected));
    }
    *tip = height;
    Ok(())
}

async fn restart_sample(network: &Network, tip: u64) -> Result<()> {
    let hash = exact_block(&network.client(), tip, network).await?.hash();
    let layers = network.config_layers().collect::<Vec<_>>();
    for peer in network.peers() {
        assert!(peer.shutdown_if_started().await);
        tokio::time::timeout(
            network.peer_startup_timeout(),
            peer.start_checked(layers.iter(), None),
        )
        .await??;
        tokio::time::timeout(network.sync_timeout(), peer.once_block(tip)).await?;
        observe_exact_height(&peer.client(), tip, "funded sample restart").await?;
        assert_eq!(
            exact_block(&peer.client(), tip, network).await?.hash(),
            hash
        );
    }
    Ok(())
}

async fn balances(
    network: &Network,
    asset: &AssetDefinitionId,
    expected: &[(&AccountId, u64)],
) -> Result<()> {
    let height = current_height(&network.client()).await?;
    let block = exact_block(&network.client(), height, network)
        .await?
        .hash();
    for peer in network.peers() {
        let client = peer.client();
        assert_eq!(exact_block(&client, height, network).await?.hash(), block);
        // Lock custody remains in circulation. Only the separate fee asset
        // may burn, including on rejected transactions.
        let definition = asset.clone();
        let observer = client.client().clone();
        let supply = read_on_dedicated_thread(move || {
            Ok(observer.query_single(FindAssetDefinitionById::new(definition))?)
        })
        .await?;
        assert_eq!(supply.total_quantity(), &Quantity::from(3600_u64));
        for (party, n) in expected {
            let id = AssetId::of(asset.clone(), (*party).clone());
            let observer = client.client().clone();
            let actual =
                read_on_dedicated_thread(
                    move || Ok(observer.query_single(FindAssetById::new(id))?),
                )
                .await?;
            assert_eq!(actual.value(), &Quantity::from(*n));
        }
    }
    Ok(())
}

async fn lock_balance(
    network: &Network,
    source: &AccountId,
    opened: &OpenAssetLock,
    expected: AssetEscrowStatus,
    remaining: u64,
) -> Result<()> {
    let id = opened.escrow_id;
    for peer in network.peers() {
        let client = peer.client();
        let observer = client.client().clone();
        let row = read_on_dedicated_thread(move || {
            Ok(observer.query_single(FindAssetEscrowById::new(id))?)
        })
        .await?;
        assert_eq!(row.id, id);
        assert_eq!(row.kind, AssetEscrowKind::Lock);
        assert_eq!(&row.seller, source);
        assert_eq!(row.buyer.as_ref(), Some(&opened.destination));
        assert_eq!(row.asset_definition, opened.asset_definition);
        assert_eq!(row.amount, opened.amount);
        assert_eq!(row.release_authority, opened.release_authority);
        assert_eq!(row.expires_at_ms, opened.expires_at_ms);
        assert_eq!(row.evidence_hashes, opened.evidence_hashes);
        assert_eq!(row.status, expected);
        assert_eq!(row.remaining_amount, Quantity::from(remaining));
        assert_eq!(row.closed_at_ms.is_some(), remaining == 0);
        let vault = AssetId::of(opened.asset_definition.clone(), row.custody);
        if remaining == 0 {
            assert_asset_not_found(&client, &vault, "discharged lock").await?;
        } else {
            let observer = client.client().clone();
            let balance = read_on_dedicated_thread(move || {
                Ok(observer.query_single(FindAssetById::new(vault))?)
            })
            .await?;
            assert_eq!(balance.value(), &row.remaining_amount);
        }
    }
    Ok(())
}

async fn samples() -> Result<()> {
    let keys = citizen_keys();
    let ids = citizen_accounts(&keys);
    let [
        producer,
        supplier,
        lender,
        underwriter,
        inspector,
        customer,
        costs,
        boats @ ..,
    ] = &ids[..11]
    else {
        return Err(eyre!("missing funded sample parties"));
    };
    assert_eq!(boats.len(), 4);
    // The global test asset has no owning domain. The derivation namespace
    // supplies only its deterministic ID, as in the network genesis fixture.
    let namespace = DomainId::try_new("wonderland", "universal")?;
    let asset = AssetDefinitionId::derive_from_components(namespace, "sample_shell".parse()?);
    let mut builder = enactment::builder_with_signer_modes(
        NetworkBuilder::new()
            .with_peers(VALIDATOR_COUNT)
            .with_auto_populated_trusted_peers(),
        FAIL_CLOSED_BEACON_SIGNER_MODES,
    )
    .with_genesis_instruction(Register::asset_definition(AssetDefinition::numeric(
        asset.clone(),
        "sample_shell".to_owned(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )));
    let account = |a: &AccountId| AssetId::of(asset.clone(), a.clone());
    for (party, n) in [
        (producer, 200_u64),
        (lender, 800),
        (underwriter, 200),
        (customer, 2200),
    ]
    .into_iter()
    .chain(boats.iter().map(|a| (a, 50)))
    {
        builder = builder.with_genesis_instruction(Mint::asset_quantity(n, account(party)));
    }
    let context = stringify!(four_validator_i18_funded_samples_and_replayed_draw);
    let network = sandbox::start_network_async_or_skip(builder, context)
        .await?
        .ok_or_else(|| eyre!("four funded-sample validators are required"))?;
    assert_eq!(network.peers().len(), 4);
    enactment::observe_economic_height(&network, 1).await?;
    let base = network.client();
    let signer = |party: &AccountId| client_for(&base, party, &keys);
    let batches = enactment::fund_citizen_fees(&network, &base, &ids[..11]).await?;
    let mut tip = 1_u64
        .checked_add(batches)
        .ok_or_else(|| eyre!("sample fee batch height overflow"))?;
    enactment::observe_economic_height(&network, tip).await?;
    let opening = [
        (producer, 200),
        (lender, 800),
        (underwriter, 200),
        (customer, 2200),
    ]
    .into_iter()
    .chain(boats.iter().map(|a| (a, 50)))
    .collect::<Vec<_>>();
    balances(&network, &asset, &opening).await?;
    let lock = |label: &str, to: &AccountId, n: u64| {
        OpenAssetLock::with_options(
            EscrowId::new(Hash::new(label)),
            asset.clone(),
            to.clone(),
            Quantity::from(n),
            Some(inspector.clone()),
            None,
            vec![Hash::new("synthetic frozen sample terms")],
        )
    };
    let principal = lock("article 18 samples and report", supplier, 800);
    let protection = lock("article 18 first loss", lender, 200);
    for (source, request, n) in [(underwriter, &protection, 200), (lender, &principal, 800)] {
        submit_sample(&network, &mut tip, &signer(source), request.clone()).await?;
        lock_balance(&network, source, request, AssetEscrowStatus::Locked, n).await?;
    }
    for (party, n) in [(producer, 200_u64)]
        .into_iter()
        .chain(boats.iter().map(|a| (a, 50)))
    {
        submit_sample(
            &network,
            &mut tip,
            &signer(party),
            Transfer::asset_quantity(account(party), n, supplier.clone()),
        )
        .await?;
    }
    balances(&network, &asset, &[(supplier, 400)]).await?;
    let draw = |n: u64, prior: u64| {
        DrawdownAssetLock::new(
            principal.escrow_id,
            Quantity::from(n),
            Quantity::from(prior),
        )
    };
    let reviewer = signer(inspector);
    // A signed request from the beneficiary cannot replace the inspector's
    // release, even when both request exactly the same valid draw.
    assert_ne!(supplier, inspector);
    reject_sample_draw(
        &network,
        &mut tip,
        &signer(supplier),
        draw(500, 800),
        "only release authority may draw down lock",
    )
    .await?;
    lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 800).await?;
    balances(&network, &asset, &[(supplier, 400)]).await?;
    submit_sample(&network, &mut tip, &reviewer, draw(500, 800)).await?;
    lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 300).await?;
    balances(&network, &asset, &[(supplier, 900)]).await?;
    restart_sample(&network, tip).await?;
    lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 300).await?;
    balances(&network, &asset, &[(supplier, 900)]).await?;
    // A fresh transaction with the old precondition must fail after recovery.
    // Use an otherwise affordable amount so only the stale balance forbids it.
    submit_sample(
        &network,
        &mut tip,
        &reviewer,
        Log::new(
            Level::INFO,
            "restored inspector admission control".to_owned(),
        ),
    )
    .await?;
    reject_sample_draw(
        &network,
        &mut tip,
        &reviewer,
        draw(100, 800),
        "asset lock remaining amount changed since the drawdown was prepared",
    )
    .await?;
    lock_balance(&network, lender, &principal, AssetEscrowStatus::Locked, 300).await?;
    balances(&network, &asset, &[(supplier, 900)]).await?;
    submit_sample(&network, &mut tip, &reviewer, draw(300, 300)).await?;
    lock_balance(
        &network,
        lender,
        &principal,
        AssetEscrowStatus::DrawnDown,
        0,
    )
    .await?;
    lock_balance(
        &network,
        underwriter,
        &protection,
        AssetEscrowStatus::Locked,
        200,
    )
    .await?;
    balances(&network, &asset, &[(supplier, 1200)]).await?;
    submit_sample(
        &network,
        &mut tip,
        &signer(customer),
        Transfer::asset_quantity(account(customer), 2200_u64, producer.clone()),
    )
    .await?;
    for (to, n) in [(costs, 1200_u64), (lender, 800), (underwriter, 40)] {
        submit_sample(
            &network,
            &mut tip,
            &signer(producer),
            Transfer::asset_quantity(account(producer), n, to.clone()),
        )
        .await?;
    }
    submit_sample(
        &network,
        &mut tip,
        &signer(underwriter),
        CancelAssetLock::new(protection.escrow_id, Quantity::from(200_u64)),
    )
    .await?;
    let closing = [
        (producer, 160),
        (supplier, 1200),
        (costs, 1200),
        (lender, 800),
        (underwriter, 240),
    ];
    assert_eq!(opening.iter().map(|(_, n)| *n).sum::<u64>(), 3600);
    assert_eq!(closing.iter().map(|(_, n)| *n).sum::<u64>(), 3600);
    let verify_closed = async || -> Result<()> {
        lock_balance(
            &network,
            lender,
            &principal,
            AssetEscrowStatus::DrawnDown,
            0,
        )
        .await?;
        lock_balance(
            &network,
            underwriter,
            &protection,
            AssetEscrowStatus::Cancelled,
            0,
        )
        .await?;
        balances(&network, &asset, &closing).await?;
        for peer in network.peers() {
            for party in std::iter::once(customer).chain(boats) {
                assert_asset_not_found(&peer.client(), &account(party), "spent sample balance")
                    .await?;
            }
        }
        Ok(())
    };
    verify_closed().await?;
    restart_sample(&network, tip).await?;
    verify_closed().await?;
    // Sign a new transaction after restart to test the terminal lock itself,
    // independently of transaction hash deduplication at admission.
    reject_sample_draw(
        &network,
        &mut tip,
        &reviewer,
        draw(300, 300),
        "only locked asset locks can be drawn down",
    )
    .await?;
    verify_closed().await?;
    // Obtain a successor certificate for the published World at closure.
    tick(&base, "funded sample publication witness").await?;
    let successor = tip
        .checked_add(EXECUTION_CARRIER_BLOCKS)
        .ok_or_else(|| eyre!("sample witness height overflow"))?;
    enactment::observe_economic_height(&network, successor).await?;
    balances(&network, &asset, &closing).await?;
    enactment::retain_economic_history(&network, successor, enactment::Sample::Funded).await?;
    network.shutdown().await;
    Ok(())
}
