//! Integration tests for basic asset lifecycle operations.
use eyre::{Report, Result, WrapErr, eyre};
use integration_tests::{
    sandbox,
    sync::{get_status_with_retry_or_storage, sync_after_submission},
};
use iroha::query::QueryError;
use iroha::{blocking::Client, crypto::KeyPair, data_model::prelude::*};
use iroha_data_model::{
    ValidationFail,
    isi::error::{InstructionExecutionError, Mismatch, TypeError},
    query::error::{FindError, QueryExecutionFail},
    transaction::error::TransactionRejectionReason,
};
use iroha_executor_data_model::permission::asset::CanTransferAsset;
use iroha_model_base::domain::DomainId;
use iroha_model_base::name::Name;
use iroha_test_network::*;
use iroha_test_samples::{ALICE_ID, gen_account_in};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    thread::sleep,
    time::{Duration, Instant},
};
const QUERY_RETRIES: usize = 1_200;
const QUERY_RETRY_DELAY: Duration = Duration::from_millis(100);
const NON_EMPTY_BLOCK_TIMEOUT: Duration = Duration::from_secs(240);
// Allow DA-enabled consensus time while remaining below the signed payload-retry interval.
const FAST_PIPELINE_TIME: Duration = Duration::from_secs(4);
static ASSET_NAME_COUNTER: AtomicU64 = AtomicU64::new(0);
struct ClientPool {
    clients: Vec<Client>,
    index: usize,
}
impl ClientPool {
    fn new(network: &Network) -> Self {
        let clients = network
            .peers()
            .iter()
            .map(NetworkPeer::client)
            .collect::<Vec<_>>();
        let clients = if clients.is_empty() {
            vec![network.client()]
        } else {
            clients
        };
        Self { clients, index: 0 }
    }
    fn current(&self) -> &Client {
        &self.clients[self.index]
    }
    fn next(&mut self) -> &Client {
        let idx = self.index;
        self.index = (self.index + 1) % self.clients.len();
        &self.clients[idx]
    }
}
fn unique_asset_definition_id(
    domain_id_literal: &str,
    prefix: &str,
) -> (AssetDefinitionId, String) {
    let seq = ASSET_NAME_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name: Name = format!("{prefix}{seq}")
        .parse()
        .expect("generated asset definition name should parse");
    let display_name = name.to_string();
    (
        AssetDefinitionId::derive_from_components(
            DomainId::parse_fully_qualified(domain_id_literal)
                .expect("domain literal should be fully qualified"),
            name,
        ),
        display_name,
    )
}
fn named_numeric_asset_definition(
    id: AssetDefinitionId,
    name: String,
    owning_domain: DomainId,
) -> iroha::data_model::asset::NewAssetDefinition {
    AssetDefinition::numeric(
        id,
        name,
        iroha_data_model::asset::AssetBalancePolicy::Global,
        Some(owning_domain),
    )
}
fn named_asset_definition(
    id: AssetDefinitionId,
    name: String,
    spec: NumericSpec,
    owning_domain: DomainId,
) -> iroha::data_model::asset::NewAssetDefinition {
    AssetDefinition::new(
        id,
        name,
        spec,
        iroha_data_model::asset::AssetBalancePolicy::Global,
        Some(owning_domain),
    )
}
fn retry_query<T, F>(mut f: F) -> Result<T>
where
    F: FnMut() -> Result<T>,
{
    for attempt in 0..QUERY_RETRIES {
        match f() {
            Ok(value) => return Ok(value),
            Err(_err) if attempt + 1 < QUERY_RETRIES => sleep(QUERY_RETRY_DELAY),
            Err(err) => return Err(err),
        }
    }
    unreachable!()
}
fn asset_value(clients: &mut ClientPool, asset_id: &AssetId) -> Result<Quantity> {
    retry_query(|| {
        let client = clients.next();
        client
            .client()
            .query_single(FindAssetById {
                id: asset_id.clone(),
            })
            .map(|asset| asset.value().clone())
            .map_err(Report::new)
    })
}
fn asset_exists(clients: &mut ClientPool, asset_id: &AssetId) -> Result<bool> {
    retry_query(|| {
        let client = clients.next();
        match client
            .client()
            .query_single(FindAssetById::new(asset_id.clone()))
        {
            Ok(asset) if asset.id() == asset_id => Ok(true),
            Ok(_) => Err(eyre!("exact asset query returned a different asset")),
            Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
                FindError::Asset(missing),
            )))) if missing.as_ref() == asset_id => Ok(false),
            Err(error) => Err(eyre!(error)),
        }
    })
}
fn wait_for_asset_definition_owner(
    clients: &mut ClientPool,
    asset_definition_id: &AssetDefinitionId,
    expected_owner: &AccountId,
    not_found_msg: &'static str,
    unexpected_owner_msg: &'static str,
    timeout_msg: &'static str,
) -> Result<()> {
    let deadline = Instant::now() + NON_EMPTY_BLOCK_TIMEOUT;
    loop {
        let client = clients.next();
        let last_err = match client
            .client()
            .query_single(FindAssetDefinitionById::new(asset_definition_id.clone()))
        {
            Ok(asset_definition) if asset_definition.id() != asset_definition_id => {
                Some(eyre!("{not_found_msg}"))
            }
            Ok(asset_definition) if asset_definition.owned_by() != expected_owner => Some(eyre!(
                "{unexpected_owner_msg}: expected={expected_owner}, actual={}",
                asset_definition.owned_by()
            )),
            Ok(_) => None,
            Err(err) => Some(Report::new(err)),
        };
        if last_err.is_none() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(last_err.unwrap_or_else(|| {
                eyre!("timed out waiting for {timeout_msg} after {NON_EMPTY_BLOCK_TIMEOUT:?}")
            }));
        }
        sleep(QUERY_RETRY_DELAY);
    }
}
fn wait_for_asset_value(
    clients: &mut ClientPool,
    asset_id: &AssetId,
    expected: &Quantity,
    context: &'static str,
) -> Result<()> {
    let deadline = Instant::now() + NON_EMPTY_BLOCK_TIMEOUT;
    loop {
        let client = clients.next();
        if let Ok(asset) = client
            .client()
            .query_single(FindAssetById::new(asset_id.clone()))
            && asset.value() == expected
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "timed out waiting for {context} after {NON_EMPTY_BLOCK_TIMEOUT:?}"
            ));
        }
        sleep(QUERY_RETRY_DELAY);
    }
}
fn wait_for_asset_absent(
    clients: &mut ClientPool,
    asset_id: &AssetId,
    context: &'static str,
) -> Result<()> {
    let deadline = Instant::now() + NON_EMPTY_BLOCK_TIMEOUT;
    loop {
        let client = clients.next();
        match client
            .client()
            .query_single(FindAssetById::new(asset_id.clone()))
        {
            Ok(asset) if asset.id() == asset_id => {}
            Ok(_) => return Err(eyre!("exact asset query returned a different asset")),
            Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
                FindError::Asset(missing),
            )))) if missing.as_ref() == asset_id => return Ok(()),
            Err(error) => return Err(eyre!(error)),
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "timed out waiting for {context} after {NON_EMPTY_BLOCK_TIMEOUT:?}"
            ));
        }
        sleep(QUERY_RETRY_DELAY);
    }
}
fn quiet_network_builder() -> NetworkBuilder {
    init_instruction_registry();
    NetworkBuilder::new()
        .with_peers(4)
        .with_block_cadence(FAST_PIPELINE_TIME)
        .with_ivm_fuel(IvmFuelConfig::Unset)
}
// The committed registration uses the integer spec and the rejected amount
// in this fixture is exactly 0.01. A transport failure cannot prove either.
fn require_fractional_rejection(result: Result<()>) -> Result<()> {
    let error = result
        .err()
        .ok_or_else(|| eyre!("fractional instruction was applied to an integer asset"))?;
    let expected = TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
        InstructionExecutionError::from(TypeError::AssetNumericSpec(Mismatch {
            expected: NumericSpec::integer(),
            actual: NumericSpec::fractional(2),
        })),
    ));
    if error.downcast_ref::<TransactionRejectionReason>() != Some(&expected) {
        return Err(error.wrap_err("expected the exact integer asset numeric spec rejection"));
    }
    Ok(())
}

// Each asset scenario has its own genesis. A failure in one scenario cannot
// supply the startup result of another, even in a shared test executable.
fn require_asset_step<T>(result: Result<Option<T>>, context: &str) -> Result<T> {
    result
        .wrap_err_with(|| format!("asset scenario failed during {context}"))?
        .ok_or_else(|| eyre!("asset scenario requires {context}"))
}

fn start_test_network_with_builder(
    builder: NetworkBuilder,
    context: &str,
) -> Result<(sandbox::SerializedNetwork, tokio::runtime::Runtime)> {
    let profile = iroha_test_samples::ivm_build_profile_path();
    eyre::ensure!(
        profile.is_file(),
        "missing IVM build profile at {}",
        profile.display()
    );
    require_asset_step(
        sandbox::start_network_blocking_or_skip(builder, context),
        context,
    )
}
#[test]
// This test is also covered at the UI level in the iroha_cli tests
// in test_mint_assets.py
#[allow(clippy::too_many_lines)]
fn client_add_asset_quantities_should_increase_asset_amounts() -> Result<()> {
    // Given
    let account_id = ALICE_ID.clone();
    let owning_domain =
        DomainId::parse_fully_qualified("wonderland.universal").expect("fixture owning domain");
    let (asset_definition_id, asset_definition_name) =
        unique_asset_definition_id("wonderland.universal", "xor");
    let (big_asset_definition_id, big_asset_definition_name) =
        unique_asset_definition_id("wonderland.universal", "xorbig");
    let (decimal_definition_id, decimal_definition_name) =
        unique_asset_definition_id("wonderland.universal", "xorfrac");
    let asset_definition = named_numeric_asset_definition(
        asset_definition_id.clone(),
        asset_definition_name,
        owning_domain.clone(),
    );
    let big_asset_definition = named_numeric_asset_definition(
        big_asset_definition_id.clone(),
        big_asset_definition_name,
        owning_domain.clone(),
    );
    let decimal_definition = named_asset_definition(
        decimal_definition_id.clone(),
        decimal_definition_name,
        NumericSpec::fractional(3),
        owning_domain,
    );
    let builder = quiet_network_builder();
    let (network, _rt) = start_test_network_with_builder(
        builder,
        stringify!(client_add_asset_quantities_should_increase_asset_amounts),
    )?;
    let env_dir = network.env_dir().to_path_buf();
    let mut clients = ClientPool::new(&network);
    let torii = clients.current().client().endpoint().clone();
    get_status_with_retry_or_storage(&network, clients.next(), "initial status")?;
    for definition in [
        asset_definition.clone(),
        big_asset_definition.clone(),
        decimal_definition.clone(),
    ] {
        let register_instruction: InstructionBox = Register::asset_definition(definition).into();
        clients.next().submit::<InstructionBox>(
            register_instruction,
            iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )?;
    }
    for asset_definition_id in [
        &asset_definition_id,
        &big_asset_definition_id,
        &decimal_definition_id,
    ] {
        wait_for_asset_definition_owner(
            &mut clients,
            asset_definition_id,
            &account_id,
            "asset definition not found after registration",
            "unexpected asset definition owner after registration",
            "asset definition registration",
        )
        .map_err(|err| {
            err.wrap_err(format!(
                "asset definition registration wait; torii={torii}, env_dir={}",
                env_dir.display()
            ))
        })?;
    }
    // When: mint integer asset quantity
    let quantity = Quantity::from(200_u32);
    let asset_id = AssetId::new(asset_definition_id.clone(), account_id.clone());
    let mint_instruction: InstructionBox =
        Mint::asset_quantity(quantity.clone(), asset_id.clone()).into();
    clients.next().submit::<InstructionBox>(
        mint_instruction,
        iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    wait_for_asset_value(&mut clients, &asset_id, &quantity, "mint asset")?;
    // And: mint large integer asset quantity
    let big_quantity = Quantity::from(2_u128.pow(65));
    let big_asset_id = AssetId::new(big_asset_definition_id.clone(), account_id.clone());
    let mint_instruction: InstructionBox =
        Mint::asset_quantity(big_quantity.clone(), big_asset_id.clone()).into();
    clients.next().submit::<InstructionBox>(
        mint_instruction,
        iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    wait_for_asset_value(
        &mut clients,
        &big_asset_id,
        &big_quantity,
        "mint large asset",
    )?;
    // And: mint decimal asset quantity
    let decimal_quantity = "123.456"
        .parse::<Quantity>()
        .expect("decimal mint quantity must be valid");
    let decimal_asset_id = AssetId::new(decimal_definition_id.clone(), account_id.clone());
    let mint_instruction: InstructionBox =
        Mint::asset_quantity(decimal_quantity.clone(), decimal_asset_id.clone()).into();
    clients.next().submit::<InstructionBox>(
        mint_instruction,
        iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    wait_for_asset_value(
        &mut clients,
        &decimal_asset_id,
        &decimal_quantity,
        "mint decimal asset",
    )?;
    // Add some fractional part
    let quantity2 = "0.55"
        .parse::<Quantity>()
        .expect("fractional mint quantity must be valid");
    let mint: InstructionBox =
        Mint::asset_quantity(quantity2.clone(), decimal_asset_id.clone()).into();
    // and check that it is added without errors
    let sum = decimal_quantity
        .checked_add(&quantity2)
        .map_err(|_| eyre::eyre!("overflow"))?;
    clients.next().submit::<InstructionBox>(
        mint,
        iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    wait_for_asset_value(
        &mut clients,
        &decimal_asset_id,
        &sum,
        "mint fractional asset",
    )?;
    Ok(())
}
#[allow(clippy::too_many_lines)]
#[allow(clippy::expect_fun_call)]
#[test]
#[allow(clippy::unnecessary_wraps)]
fn find_rate_and_make_exchange_isi_should_succeed() -> Result<()> {
    let result: Result<()> = (|| {
        let (dex_id, _dex_keypair) = gen_account_in("exchange");
        let (seller_id, seller_keypair) = gen_account_in("company");
        let (buyer_id, buyer_keypair) = gen_account_in("company");
        let exchange_domain: DomainId =
            DomainId::try_new("exchange", "universal").expect("domain should be valid");
        let company_domain: DomainId =
            DomainId::try_new("company", "universal").expect("domain should be valid");
        let crypto_domain =
            DomainId::try_new("crypto", "universal").expect("domain should be valid");
        let (rate_def, rate_name) = unique_asset_definition_id("exchange.universal", "btceth");
        let (btc_def, btc_name) = unique_asset_definition_id("crypto.universal", "btc");
        let (eth_def, eth_name) = unique_asset_definition_id("crypto.universal", "eth");
        let rate = AssetId::new(rate_def.clone(), dex_id.clone());
        let seller_btc = AssetId::new(btc_def.clone(), seller_id.clone());
        let buyer_eth = AssetId::new(eth_def.clone(), buyer_id.clone());
        let genesis_id = AccountId::new(
            iroha_test_samples::SAMPLE_GENESIS_ACCOUNT_KEYPAIR
                .public_key()
                .clone(),
        );
        let fee_asset_id: AssetDefinitionId =
            iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
                .parse()
                .expect("fixture fee asset definition");
        let mut builder = quiet_network_builder();
        builder = builder
            .with_genesis_instruction(register::domain("exchange.universal"))
            .with_genesis_instruction(register::domain("company.universal"))
            .with_genesis_instruction(register::domain("crypto.universal"))
            // Runtime registration is authorized by each domain's committed owner.
            .with_genesis_instruction(Transfer::domain(
                genesis_id.clone(),
                exchange_domain.clone(),
                ALICE_ID.clone(),
            ))
            .with_genesis_instruction(Transfer::domain(
                genesis_id,
                crypto_domain.clone(),
                ALICE_ID.clone(),
            ))
            .with_genesis_instruction(register::account(dex_id.clone(), exchange_domain.clone()))
            .with_genesis_instruction(register::account(seller_id.clone(), company_domain.clone()))
            .with_genesis_instruction(register::account(buyer_id.clone(), company_domain.clone()))
            // Each owner pays for its permission grant, using the same fee funding as
            // the network's standard signers after the fee asset is bootstrapped.
            .with_genesis_post_bootstrap_isi(
                [seller_id.clone(), buyer_id.clone()]
                    .into_iter()
                    .map(|owner| {
                        Mint::asset_quantity(
                            1_000_000_u32,
                            AssetId::new(fee_asset_id.clone(), owner),
                        )
                        .into()
                    })
                    .collect(),
            );
        let (network, rt) = start_test_network_with_builder(
            builder,
            stringify!(find_rate_and_make_exchange_isi_should_succeed),
        )?;
        let mut clients = ClientPool::new(&network);
        let mut status =
            get_status_with_retry_or_storage(&network, clients.next(), "initial status")?;
        let mut last_non_empty_height = status.blocks_non_empty;
        for (definition, name, owning_domain) in [
            (rate_def.clone(), rate_name, exchange_domain),
            (btc_def.clone(), btc_name, crypto_domain.clone()),
            (eth_def.clone(), eth_name, crypto_domain),
        ] {
            let register_instruction: InstructionBox =
                Register::asset_definition(AssetDefinition::numeric(
                    definition.clone(),
                    name,
                    iroha_data_model::asset::AssetBalancePolicy::Global,
                    Some(owning_domain),
                ))
                .into();
            clients.next().submit::<InstructionBox>(
                register_instruction,
                iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )?;
        }
        let seed_instructions: [InstructionBox; 3] = [
            Mint::asset_quantity(20_u32, rate.clone()).into(),
            Mint::asset_quantity(10_u32, seller_btc.clone()).into(),
            Mint::asset_quantity(200_u32, buyer_eth.clone()).into(),
        ];
        // The blocking SDK quotes the chosen payer, submits once and reconciles
        // the signed transaction to Applied finality before peer convergence.
        clients
            .next()
            .submit_all(
                seed_instructions,
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err("seed exchange balances")?;
        status = sync_after_submission(
            &network,
            &rt,
            clients.next(),
            last_non_empty_height,
            "seed exchange balances",
        )?;
        last_non_empty_height = status.blocks_non_empty;
        wait_for_asset_value(
            &mut clients,
            &rate,
            &Quantity::from(20_u32),
            "seed rate asset",
        )?;
        wait_for_asset_value(
            &mut clients,
            &seller_btc,
            &Quantity::from(10_u32),
            "seed seller btc",
        )?;
        wait_for_asset_value(
            &mut clients,
            &buyer_eth,
            &Quantity::from(200_u32),
            "seed buyer eth",
        )?;
        let alice_id = ALICE_ID.clone();
        {
            let mut alice_can_transfer_asset =
                |asset_id: AssetId, owner_key_pair: KeyPair| -> Result<()> {
                    let permission = CanTransferAsset {
                        asset: asset_id.clone(),
                    };
                    let instruction = Grant::account_permission(permission, alice_id.clone());
                    let owner_client = network.peers()[0]
                        .client_for(asset_id.account(), owner_key_pair.private_key().clone());
                    owner_client
                        .submit(instruction, FeePaymentIntent::authority(Vec::new(), None))
                        .wrap_err("grant transfer permission")?;
                    status = sync_after_submission(
                        &network,
                        &rt,
                        clients.next(),
                        last_non_empty_height,
                        "grant transfer permission",
                    )?;
                    last_non_empty_height = status.blocks_non_empty;
                    Ok::<(), eyre::Report>(())
                };
            alice_can_transfer_asset(seller_btc.clone(), seller_keypair)?;
            alice_can_transfer_asset(buyer_eth.clone(), buyer_keypair)?;
        }
        let rate: u32 = asset_value(&mut clients, &rate)?
            .into_numeric()
            .try_into()
            .expect("quantity should be u32 originally");
        let transfer_instructions: [InstructionBox; 2] = [
            Transfer::asset_quantity(seller_btc.clone(), 10_u32, buyer_id.clone()).into(),
            Transfer::asset_quantity(buyer_eth.clone(), 10_u32 * rate, seller_id.clone()).into(),
        ];
        clients
            .next()
            .submit_all(
                transfer_instructions,
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err("exchange transfers")?;
        sync_after_submission(
            &network,
            &rt,
            clients.next(),
            last_non_empty_height,
            "exchange transfers",
        )?;
        let seller_eth = AssetId::new(eth_def, seller_id.clone());
        let buyer_btc = AssetId::new(btc_def, buyer_id.clone());
        // after: seller has $ETH200 and buyer has $BTC10
        wait_for_asset_absent(&mut clients, &seller_btc, "seller BTC purge")?;
        wait_for_asset_absent(&mut clients, &buyer_eth, "buyer ETH purge")?;
        wait_for_asset_value(
            &mut clients,
            &seller_eth,
            &Quantity::from(200_u32),
            "seller ETH balance",
        )?;
        wait_for_asset_value(
            &mut clients,
            &buyer_btc,
            &Quantity::from(10_u32),
            "buyer BTC balance",
        )?;
        Ok(())
    })();
    let _ = sandbox::handle_result(
        result,
        stringify!(find_rate_and_make_exchange_isi_should_succeed),
    )?;
    Ok(())
}
#[test]
#[allow(clippy::unnecessary_wraps)]
fn transfer_asset_definition() -> Result<()> {
    let alice_id = ALICE_ID.clone();
    // Create a destination account we can register (in a domain Alice can manage)
    let (new_owner_id, _kp) = gen_account_in("domain");
    let (asset_definition_id, asset_definition_name) =
        unique_asset_definition_id("wonderland.universal", "asset");
    let mut builder = quiet_network_builder();
    let domain_id: DomainId =
        DomainId::try_new("domain", "universal").expect("domain should be valid");
    builder = builder
        .with_genesis_instruction(register::account(new_owner_id.clone(), domain_id.clone()));
    let (network, _rt) =
        start_test_network_with_builder(builder, stringify!(transfer_asset_definition))?;
    let mut clients = ClientPool::new(&network);
    get_status_with_retry_or_storage(&network, clients.next(), "initial status")?;
    let register_instruction: InstructionBox =
        Register::asset_definition(AssetDefinition::numeric(
            asset_definition_id.clone(),
            asset_definition_name,
            iroha_data_model::asset::AssetBalancePolicy::Global,
            Some(
                DomainId::parse_fully_qualified("wonderland.universal")
                    .expect("fixture owning domain"),
            ),
        ))
        .into();
    clients.next().submit::<InstructionBox>(
        register_instruction,
        iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    wait_for_asset_definition_owner(
        &mut clients,
        &asset_definition_id,
        &alice_id,
        "asset definition not found after registration",
        "unexpected asset definition owner",
        "asset definition registration",
    )?;
    clients
        .next()
        .submit(
            Transfer::asset_definition(alice_id, asset_definition_id.clone(), new_owner_id.clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("transfer asset definition")?;
    wait_for_asset_definition_owner(
        &mut clients,
        &asset_definition_id,
        &new_owner_id,
        "asset definition not found after transfer",
        "unexpected asset definition owner after transfer",
        "asset definition transfer",
    )?;
    Ok(())
}
#[test]
#[allow(clippy::unnecessary_wraps)]
#[allow(clippy::too_many_lines)]
fn fail_if_dont_satisfy_spec() -> Result<()> {
    let result: Result<()> = (|| {
        let alice_id = ALICE_ID.clone();
        // Prepare a transferable destination account under a manageable domain
        let (dest_id, _kp) = gen_account_in("domain");
        let (asset_definition_id, asset_definition_name) =
            unique_asset_definition_id("wonderland.universal", "asset");
        let asset_id: AssetId = AssetId::new(asset_definition_id.clone(), alice_id.clone());
        // Create asset definition which accepts only integers
        let asset_definition = named_asset_definition(
            asset_definition_id.clone(),
            asset_definition_name,
            NumericSpec::integer(),
            DomainId::parse_fully_qualified("wonderland.universal").expect("fixture owning domain"),
        );
        let mut builder = quiet_network_builder();
        let domain_id: DomainId =
            DomainId::try_new("domain", "universal").expect("domain should be valid");
        builder =
            builder.with_genesis_instruction(register::account(dest_id.clone(), domain_id.clone()));
        let (network, _rt) =
            start_test_network_with_builder(builder, stringify!(fail_if_dont_satisfy_spec))?;
        let env_dir = network.env_dir().to_path_buf();
        let mut clients = ClientPool::new(&network);
        let torii = clients.current().client().endpoint().clone();
        get_status_with_retry_or_storage(&network, clients.next(), "initial status")
            .wrap_err_with(|| {
                format!(
                    "initial status; torii={torii}, env_dir={}",
                    env_dir.display()
                )
            })?;
        let register_instruction: InstructionBox =
            Register::asset_definition(asset_definition.clone()).into();
        clients.next().submit::<InstructionBox>(
            register_instruction,
            iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )?;
        // Seed the registered asset definition under Alice's authority.
        clients
            .next()
            .submit(
                Mint::asset_quantity(1_u32, asset_id.clone()),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!(
                    "seed mint integer asset; torii={torii}, env_dir={}",
                    env_dir.display()
                )
            })?;
        let isi = |quantity: Quantity| {
            [
                Mint::asset_quantity(quantity.clone(), asset_id.clone()).into(),
                Burn::asset_quantity(quantity.clone(), asset_id.clone()).into(),
                Transfer::asset_quantity(asset_id.clone(), quantity, dest_id.clone()).into(),
            ]
        };
        // Fail if submitting fractional value
        let fractional_value = "0.01"
            .parse::<Quantity>()
            .expect("fractional test quantity must be valid");
        // No fractional operations should change the state
        let before = asset_value(&mut clients, &asset_id)?;
        eyre::ensure!(
            before == Quantity::one(),
            "expected the exact seeded balance"
        );
        let dest_asset_id = AssetId::new(asset_definition_id.clone(), dest_id.clone());
        for op in isi(fractional_value) {
            let client = clients.next();
            require_fractional_rejection(
                client
                    .submit::<InstructionBox>(op, FeePaymentIntent::authority(Vec::new(), None))
                    .map(|_| ()),
            )?;
            // State unchanged for source and no asset created for destination
            let now = asset_value(&mut clients, &asset_id)?;
            assert_eq!(now, before, "fractional op must not change balance");
            let dest_exists = asset_exists(&mut clients, &dest_asset_id)?;
            assert!(
                !dest_exists,
                "fractional transfer must not create destination asset"
            );
        }
        // Everything works fine when submitting proper integer value
        let integer_quantity = Quantity::one();
        let expected_after_mint = before
            .checked_add(&integer_quantity)
            .map_err(|_| eyre!("integer mint overflow"))?;
        let expected_after_transfer = before
            .checked_sub(&integer_quantity)
            .map_err(|_| eyre!("integer transfer underflow"))?;
        let mint_instruction: InstructionBox =
            Mint::asset_quantity(integer_quantity.clone(), asset_id.clone()).into();
        clients.next().submit::<InstructionBox>(
            mint_instruction,
            iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )?;
        wait_for_asset_value(
            &mut clients,
            &asset_id,
            &expected_after_mint,
            "integer mint",
        )?;
        let burn_instruction: InstructionBox =
            Burn::asset_quantity(integer_quantity.clone(), asset_id.clone()).into();
        clients.next().submit::<InstructionBox>(
            burn_instruction,
            iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )?;
        wait_for_asset_value(&mut clients, &asset_id, &before, "integer burn")?;
        let transfer_instruction: InstructionBox =
            Transfer::asset_quantity(asset_id.clone(), integer_quantity, dest_id.clone()).into();
        clients.next().submit::<InstructionBox>(
            transfer_instruction,
            iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )?;
        // After integer ops: asset moved to destination, zero at source (purged)
        wait_for_asset_value(
            &mut clients,
            &dest_asset_id,
            &Quantity::one(),
            "integer transfer destination",
        )
        .wrap_err(format!(
            "final balance check; torii={torii}, env_dir={}",
            env_dir.display()
        ))?;
        if expected_after_transfer.is_zero() {
            wait_for_asset_absent(&mut clients, &asset_id, "integer transfer source purge")
                .wrap_err(format!(
                    "final balance check; torii={torii}, env_dir={}",
                    env_dir.display()
                ))?;
        } else {
            wait_for_asset_value(
                &mut clients,
                &asset_id,
                &expected_after_transfer,
                "integer transfer source",
            )
            .wrap_err(format!(
                "final balance check; torii={torii}, env_dir={}",
                env_dir.display()
            ))?;
        }
        Ok(())
    })();
    if let Err(err) = result {
        let _ = sandbox::handle_result::<()>(Err(err), stringify!(fail_if_dont_satisfy_spec))?;
    }
    Ok(())
}
mod register {
    use super::*;
    pub fn domain(id_literal: &str) -> Register<Domain> {
        Register::domain(Domain::new(
            DomainId::parse_fully_qualified(id_literal)
                .expect("domain literal should be fully qualified"),
        ))
    }
    pub fn account(id: AccountId, _domain: DomainId) -> Register<Account> {
        Register::account(Account::new(id))
    }
}
#[cfg(test)]
mod helper_tests {
    use super::*;
    use iroha_data_model::parameter::SumeragiParameters;
    #[test]
    fn asset_steps_require_real_results_and_preserve_independent_failures() -> Result<()> {
        for reason in ["daemon unavailable", "invalid genesis"] {
            let error = require_asset_step::<()>(Err(eyre!(reason)), "network startup")
                .expect_err("every startup failure must reach the test");
            assert_eq!(error.root_cause().to_string(), reason);
        }
        assert!(require_asset_step::<()>(Ok(None), "network startup").is_err());
        assert_eq!(require_asset_step(Ok(Some(4)), "network startup")?, 4);
        Ok(())
    }
    #[test]
    fn fractional_rejection_requires_exact_spec_and_scale() -> Result<()> {
        let mismatch = |expected, actual| {
            Report::new(TransactionRejectionReason::Validation(
                ValidationFail::InstructionFailed(InstructionExecutionError::Evaluate(
                    iroha_data_model::isi::error::InstructionEvaluationError::Type(
                        TypeError::AssetNumericSpec(Mismatch { expected, actual }),
                    ),
                )),
            ))
        };
        let integer = NumericSpec::integer();
        let cents = NumericSpec::fractional(2);
        require_fractional_rejection(Err(mismatch(integer, cents)))?;
        assert!(require_fractional_rejection(Ok(())).is_err());
        assert!(require_fractional_rejection(Err(mismatch(cents, integer))).is_err());
        assert!(
            require_fractional_rejection(Err(mismatch(integer, NumericSpec::fractional(1))))
                .is_err()
        );
        let unauthorized = TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
            "integer asset".into(),
        ));
        assert!(require_fractional_rejection(Err(Report::new(unauthorized))).is_err());
        Ok(())
    }
    #[test]
    fn fractional_rejection_refuses_fallback_timeouts() {
        let err = eyre!("transaction confirmation timed out; fallback status check failed");
        assert!(require_fractional_rejection(Err(err)).is_err());
    }
    #[test]
    fn fractional_rejection_refuses_queue_stalls() {
        let err = eyre!("transaction queued for too long");
        assert!(require_fractional_rejection(Err(err)).is_err());
    }
    #[test]
    fn fractional_rejection_refuses_duplicate_and_malformed_transactions() {
        let committed = eyre!(
            "Unexpected transaction response; status: 409 Conflict; reject code: PRTRY:ALREADY_COMMITTED; response body: transaction already committed to the blockchain"
        );
        assert!(require_fractional_rejection(Err(committed)).is_err());
        let enqueued = eyre!(
            "Unexpected transaction response; status: 409 Conflict; reject code: PRTRY:ALREADY_ENQUEUED; response body: transaction already present in the queue"
        );
        assert!(require_fractional_rejection(Err(enqueued)).is_err());
        let other = eyre!(
            "Unexpected transaction response; status: 400 Bad Request; response body: invalid transaction"
        );
        assert!(require_fractional_rejection(Err(other)).is_err());
    }
    #[test]
    fn fractional_rejection_refuses_transport_and_untyped_failures() {
        let err = eyre!("Failed to send http POST request to http://127.0.0.1:1/query");
        assert!(require_fractional_rejection(Err(err)).is_err());
        let non_transient = eyre!("Transaction rejected");
        assert!(require_fractional_rejection(Err(non_transient)).is_err());
    }
    #[test]
    fn quiet_network_builder_uses_fast_pipeline_time() {
        let builder = quiet_network_builder();
        assert_eq!(builder.configured_block_cadence(), Some(FAST_PIPELINE_TIME));
        let parameters = SumeragiParameters {
            block_cadence_ms: u64::try_from(FAST_PIPELINE_TIME.as_millis())
                .expect("fixture cadence fits the signed millisecond field")
                .try_into()
                .expect("fixture cadence is nonzero"),
            ..SumeragiParameters::default()
        };
        iroha_data_model::sumeragi_finality::ChainParamsRecord::from_parameters(&parameters)
            .validate()
            .expect("fixture cadence satisfies the signed consensus transport bounds");
    }
    #[test]
    fn asset_definition_uses_explicit_name() {
        let owning_domain =
            DomainId::parse_fully_qualified("wonderland.universal").expect("fixture owning domain");
        let (numeric_id, numeric_name) =
            unique_asset_definition_id("wonderland.universal", "named");
        let numeric =
            named_numeric_asset_definition(numeric_id, numeric_name.clone(), owning_domain.clone())
                .build(&ALICE_ID);
        assert_eq!(numeric.name(), &numeric_name);
        assert_eq!(numeric.owning_domain(), &Some(owning_domain.clone()));
        let (fractional_id, fractional_name) =
            unique_asset_definition_id("wonderland.universal", "fractional");
        let fractional = named_asset_definition(
            fractional_id,
            fractional_name.clone(),
            NumericSpec::fractional(3),
            owning_domain.clone(),
        )
        .build(&ALICE_ID);
        assert_eq!(fractional.name(), &fractional_name);
        assert_eq!(fractional.owning_domain(), &Some(owning_domain));
    }
}
