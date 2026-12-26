//! The conversion pool, payout wrapper and price feed that the first fee proposal pins.
//!
//! Both contracts are the reviewed production sources, compiled here and deployed through
//! ordinary signed transactions. The payment currency is minted by this private ledger's own
//! genesis: it has no value and says nothing about any public network's reserves.

use super::*;
use iroha::data_model::{
    asset::AssetBalancePolicy,
    isi::oracle::RegisterOracleFeed,
    oracle::{AggregationRule, FeedConfig, FeedConfigVersion, OutlierPolicy, RiskClass},
    permission::Permission,
    smart_contract::{ContractAddress, ContractAlias},
    transaction::executable::{ContractArgumentRecord, ContractInvocation},
    validation_fee::ValidationFeeTreasuryPayoutBindingV1,
};
use iroha_executor_data_model::permission::{
    asset::CanTransferAsset, oracle::CanRegisterOracleFeed,
    smart_contract::CanUseContractPermission,
};
use kotodama_lang::{
    compiler::Compiler,
    driver::BuildDriver,
    linker::{SourceContractArtifact, SourceLinkRequest, SourceModuleUnit},
    session::CompilerSession,
};

const POOL_SOURCE: &str =
    include_str!("../../../../crates/iroha_core/src/validation_fee/fixtures/dlmm_pool.ko");
const WRAPPER_TEMPLATE: &str = include_str!(
    "../../../../crates/iroha_core/src/validation_fee/fixtures/autonomous_payout.ko.template"
);
/// Payment currency named by the reviewed wrapper's surrounding deployment.
const PAYMENT_ASSET: &str = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv";
const POOL_ALIAS: &str = "validation_fee_pool";
const WRAPPER_ALIAS: &str = "validation_fee_payout";
const FEED: &str = "xor_per_sbd";
/// Connector every reporter names in its signed reports.
pub const CONNECTOR: &str = "committee-ledger-reference";
const PROVIDERS: usize = 5;
/// Whole units of the payment currency this private ledger's genesis issues to its founder.
const ISSUED: u64 = 10_000_000;
/// Whole units of each side placed in the pool's single price bin.
pub const LIQUIDITY: u64 = 100_000;
const CALL_GAS: u64 = 3_000_000;
/// Whole XOR each price reporter receives for the inclusion fees of its reports.
const PROVIDER_XOR: u64 = 100;

/// Return the distinct currency retail fees are charged in.
pub fn payment_asset() -> Result<AssetDefinitionId> {
    PAYMENT_ASSET.parse().map_err(Into::into)
}

/// Signing key of one named participant of this private ledger.
pub fn named_key(role: &str) -> Result<KeyPair> {
    KeyPair::try_from_seed(
        format!("committee-ledger-{role}").into_bytes(),
        iroha::crypto::Algorithm::Ed25519,
    )
    .map_err(Into::into)
}

/// Signing key of one of the five independent price reporters.
pub fn provider_key(index: usize) -> Result<KeyPair> {
    ensure!(index < PROVIDERS, "unknown price reporter {index}");
    named_key(&format!("price-reporter-{index}"))
}

fn provider_accounts() -> Result<Vec<AccountId>> {
    (0..PROVIDERS)
        .map(|index| Ok(AccountId::new(provider_key(index)?.public_key().clone())))
        .collect()
}

/// Give every price reporter the XOR its own signed reports cost.
pub fn fund_providers() -> Result<Vec<InstructionBox>> {
    let xor: AssetDefinitionId = TAIRA_XOR.parse()?;
    Ok(provider_accounts()?
        .into_iter()
        .map(|account| {
            Transfer::asset_quantity(
                AssetId::new(xor.clone(), ALICE_ID.clone()),
                PROVIDER_XOR,
                account,
            )
            .into()
        })
        .collect())
}

/// Account that receives converted XOR before it is allocated to stakers.
pub fn reward_pool() -> Result<AccountId> {
    Ok(AccountId::new(
        named_key("reward-pool")?.public_key().clone(),
    ))
}

/// Register the payment currency, its founder's supply and the accounts the binding names.
pub fn genesis(mut builder: NetworkBuilder) -> Result<NetworkBuilder> {
    let asset = payment_asset()?;
    for account in provider_accounts()?.into_iter().chain([reward_pool()?]) {
        builder = builder.with_genesis_instruction(Register::account(Account::new(account)));
    }
    for permission in [
        Permission::from(contract_deployment::contract_alias_management_permission(
            POOL_ALIAS,
        )),
        contract_deployment::contract_alias_management_permission(WRAPPER_ALIAS).into(),
        CanRegisterOracleFeed.into(),
    ] {
        builder = builder
            .with_genesis_instruction(Grant::account_permission(permission, ALICE_ID.clone()));
    }
    Ok(builder.with_genesis_post_bootstrap_isi(vec![
        Register::asset_definition(AssetDefinition::new(
            asset.clone(),
            "Payment currency",
            NumericSpec::fractional(2),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Mint::asset_quantity(ISSUED, AssetId::new(asset, ALICE_ID.clone())).into(),
    ]))
}

fn compile_pool() -> Result<Vec<u8>> {
    Compiler::new()
        .compile_source_with_manifest_and_report(POOL_SOURCE)
        .map(|(artifact, _, _)| artifact)
        .map_err(|error| eyre!("compile the production conversion pool: {error}"))
}

/// Bind the reviewed wrapper to its own subject, the pool and the reward custody account.
fn wrapper_source(
    wrapper: &ContractAddress,
    pool: &ContractAddress,
    reward_pool: &AccountId,
) -> Result<String> {
    let mut source = WRAPPER_TEMPLATE.to_owned();
    for (placeholder, value) in [
        (
            "@@PAYOUT_VAULT_ACCOUNT_ID@@",
            wrapper.subject_id().to_string(),
        ),
        ("@@REWARD_POOL_ACCOUNT_ID@@", reward_pool.to_string()),
        ("@@POOL_CONTRACT_ADDRESS@@", pool.to_string()),
    ] {
        ensure!(
            source.contains(placeholder),
            "the reviewed wrapper no longer has {placeholder}"
        );
        source = source.replace(placeholder, &value);
    }
    ensure!(
        !source.contains("@@") && source.contains(TAIRA_XOR),
        "the reviewed wrapper has an unknown placeholder or a different XOR identity"
    );
    Ok(source)
}

fn compile_wrapper(source: String, pool: &[u8]) -> Result<Vec<u8>> {
    const NAME: &str = "autonomous_payout.ko";
    BuildDriver::new(CompilerSession::default(), "committee-ledger-payout")
        .compile_project(
            SourceLinkRequest {
                root: SourceModuleUnit {
                    source_name: NAME.into(),
                    source,
                },
                artifacts: vec![SourceContractArtifact {
                    source_name: "dlmm_pool.to".into(),
                    artifact: pool.to_vec(),
                }],
                sources: Vec::new(),
                imports: Vec::new(),
                packages: Vec::new(),
            },
            NAME,
        )
        .map(|output| output.artifact)
        .map_err(|error| eyre!("compile the payout wrapper against its exact pool: {error:?}"))
}

/// Build one signed call against the exact deployed code and its declared argument schema.
fn invocation(
    artifact: &[u8],
    contract: &ContractAddress,
    entrypoint: &str,
    arguments: norito::json::Value,
) -> Result<ContractInvocation> {
    let verified = ivm::verify_contract_artifact(artifact)
        .map_err(|error| eyre!("verify the called contract: {error}"))?;
    let schema = verified
        .contract_interface
        .entrypoints
        .iter()
        .find(|descriptor| descriptor.name == entrypoint)
        .and_then(|descriptor| descriptor.argument_schema.as_ref())
        .ok_or_else(|| eyre!("`{entrypoint}` takes no declared arguments"))?;
    let encoded =
        ivm_abi::arguments::encode_argument_record_from_json(schema, &Json::from(arguments))
            .map_err(|error| eyre!("encode `{entrypoint}` arguments: {error}"))?;
    Ok(ContractInvocation::new(
        contract.clone(),
        verified.code_hash,
        entrypoint.to_owned(),
        Some(
            ContractArgumentRecord::try_new(encoded)
                .map_err(|error| eyre!("bound `{entrypoint}` arguments: {error}"))?,
        ),
    ))
}

async fn deploy_contract(
    ledger: &Ledger<'_>,
    artifact: &[u8],
    alias: &str,
    expected: &ContractAddress,
    initializer: Option<&AccountId>,
) -> Result<()> {
    let (address, code_hash, _, _) = read_on_dedicated_thread({
        let admin = ledger.admin.clone();
        let artifact = artifact.to_vec();
        let alias = ContractAlias::from_components(alias, None, "universal")
            .map_err(|error| eyre!("contract alias `{alias}`: {error}"))?;
        let initializer = initializer.cloned();
        move || {
            contract_deployment::deploy_contract_locally_signed_with_registration(
                &admin,
                &artifact,
                alias,
                false,
                initializer.as_ref(),
            )
        }
    })
    .await?;
    ensure!(
        address == *expected
            && code_hash == hex::encode(ivm::contract_code_hash(artifact).as_ref()),
        "`{alias}` was deployed at another address or with other code"
    );
    Ok(())
}

fn price_feed(providers: Vec<AccountId>) -> Result<FeedConfig> {
    let nonzero = |value| NonZeroU64::new(value).expect("nonzero feed interval");
    Ok(FeedConfig {
        feed_id: FEED.parse()?,
        feed_config_version: FeedConfigVersion(1),
        providers,
        connector_id: CONNECTOR.to_owned(),
        connector_version: 1,
        cadence_slots: nonzero(1),
        aggregation: AggregationRule::default(),
        outlier_policy: OutlierPolicy::Mad(300),
        min_signers: 3,
        committee_size: u16::try_from(PROVIDERS)?,
        risk_class: RiskClass::Medium,
        max_observers: u16::try_from(PROVIDERS)?,
        max_value_len: 256,
        max_error_rate_bps: 500,
        dispute_window_slots: nonzero(10),
        replay_window_slots: nonzero(10),
    })
}

/// The deployed conversion and the exact code its binding pins.
pub struct Deployment {
    pub binding: ValidationFeeTreasuryPayoutBindingV1,
    pub pool_code: Vec<u8>,
    pub wrapper_code: Vec<u8>,
}

/// Deploy both contracts, fund the pool from the founder's own balances and pin the result.
pub async fn deploy(ledger: &Ledger<'_>) -> Result<Deployment> {
    let network_id = ledger.network.network_id();
    let (pool, wrapper) = (
        contract_address(network_id, 0)?,
        contract_address(network_id, 1)?,
    );
    let (xor, asset, reward_pool): (AssetDefinitionId, _, _) =
        (TAIRA_XOR.parse()?, payment_asset()?, reward_pool()?);
    let pool_code = compile_pool()?;
    let wrapper_code = compile_wrapper(wrapper_source(&wrapper, &pool, &reward_pool)?, &pool_code)?;

    deploy_contract(ledger, &pool_code, POOL_ALIAS, &pool, Some(&ALICE_ID)).await?;
    let mut grants = vec![InstructionBox::from(Grant::account_permission(
        Permission::from(CanUseContractPermission {
            contract: pool.clone(),
            permission: "OperatePool".parse()?,
        }),
        ALICE_ID.clone(),
    ))];
    let funding = [&xor, &asset].map(|definition| {
        Permission::from(CanTransferAsset {
            asset: AssetId::new(definition.clone(), ALICE_ID.clone()),
        })
    });
    grants.extend(
        funding.iter().map(|permission| {
            Grant::account_permission(permission.clone(), pool.subject_id()).into()
        }),
    );
    ledger.submit(&ledger.admin, grants).await?;
    ledger
        .call(
            invocation(
                &pool_code,
                &pool,
                "hajimari",
                norito::json!({
                    "base_asset": (xor.to_string()), "quote_asset": (asset.to_string()),
                    "vault_account": (pool.subject_id().to_string()), "fee_pips": "3000",
                    "bin_step": "1", "active_bin": "1000", "impact_cap_bps": "10000",
                    "min_reserve_base": "0", "min_reserve_quote": "0", "max_bins_per_swap": "32",
                    "bin_liquidity_cap": "0",
                }),
            )?,
            CALL_GAS,
        )
        .await
        .wrap_err("initialize the conversion pool")?;
    ledger
        .call(
            invocation(
                &pool_code,
                &pool,
                "seed_bin",
                norito::json!({
                    "position_id": "committee-ledger", "bin_id": "1000",
                    "base_amount": (LIQUIDITY.to_string()), "quote_amount": (LIQUIDITY.to_string()),
                }),
            )?,
            CALL_GAS,
        )
        .await
        .wrap_err("fund the conversion pool")?;
    // The pool only needed the founder's balances once.
    ledger
        .submit(
            &ledger.admin,
            funding
                .into_iter()
                .map(|permission| Revoke::account_permission(permission, pool.subject_id())),
        )
        .await?;
    deploy_contract(ledger, &wrapper_code, WRAPPER_ALIAS, &wrapper, None).await?;

    ledger
        .submit(
            &ledger.admin,
            [RegisterOracleFeed {
                feed: price_feed(provider_accounts()?)?,
            }],
        )
        .await?;
    for definition in [xor, asset] {
        ensure!(
            ledger
                .balance(AssetId::new(definition, pool.subject_id()))
                .await?
                == Quantity::from(LIQUIDITY),
            "the pool must hold exactly the liquidity its founder transferred"
        );
    }
    Ok(Deployment {
        binding: binding(pool, &pool_code, wrapper, &wrapper_code)?,
        pool_code,
        wrapper_code,
    })
}

/// Pin both deployed contracts, the feed and the conversion limits.
fn binding(
    pool: ContractAddress,
    pool_code: &[u8],
    wrapper: ContractAddress,
    wrapper_code: &[u8],
) -> Result<ValidationFeeTreasuryPayoutBindingV1> {
    let binding = ValidationFeeTreasuryPayoutBindingV1 {
        treasury_account_id: wrapper.subject_id(),
        contract_address: wrapper,
        code_hash: ivm::contract_code_hash(wrapper_code).into(),
        entrypoint: "autonomous_validation_fee_tick".parse()?,
        ds_asset_id: payment_asset()?,
        xor_asset_id: TAIRA_XOR.parse()?,
        pool_vault_account_id: pool.subject_id(),
        pool_contract_address: pool,
        pool_code_hash: ivm::contract_code_hash(pool_code).into(),
        reward_pool_account_id: reward_pool()?,
        reference_feed_id: FEED.parse()?,
        reference_feed_config_version: 1,
        reference_provider_accounts: provider_accounts()?,
        max_sbd_per_attempt_minor: 1_000,
        max_sbd_per_day_minor: 100_000,
        min_interval_ms: 60_000,
        max_source_age_ms: 300_000,
        max_slippage_bps: 100,
        validator_lane_id: LaneId::SINGLE,
        min_reward_claim_xor_minor: 1,
    };
    match binding.invariant_error() {
        Some(reason) => Err(eyre!("the deployed payout binding is invalid: {reason}")),
        None => Ok(binding),
    }
}

fn contract_address(network_id: NetworkId, nonce: u64) -> Result<ContractAddress> {
    ContractAddress::derive(
        &network_id,
        &ALICE_ID,
        nonce,
        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
    )
    .map_err(|error| eyre!("derive a contract address: {error}"))
}

/// A binding for unit checks that never reach a ledger.
#[cfg(test)]
pub fn binding_fixture() -> Result<ValidationFeeTreasuryPayoutBindingV1> {
    let network_id = test_network_id();
    binding(
        contract_address(network_id, 0)?,
        b"pool",
        contract_address(network_id, 1)?,
        b"wrapper",
    )
}

#[cfg(test)]
pub fn test_network_id() -> NetworkId {
    NetworkId::from_genesis_hash(iroha::crypto::HashOf::from_untyped_unchecked(Hash::new(
        b"committee-ledger-unit-check",
    )))
}

#[test]
fn reviewed_contracts_compile_for_their_own_deployment_addresses() -> Result<()> {
    let network_id = test_network_id();
    let (pool, wrapper) = (
        contract_address(network_id, 0)?,
        contract_address(network_id, 1)?,
    );
    let pool_code = compile_pool()?;
    let source = wrapper_source(&wrapper, &pool, &reward_pool()?)?;
    let code = compile_wrapper(source, &pool_code)?;
    let verified = ivm::verify_contract_artifact(&code).map_err(|error| eyre!("{error}"))?;
    let triggers = verified
        .contract_interface
        .entrypoints
        .iter()
        .flat_map(|entrypoint| &entrypoint.triggers)
        .count();
    ensure!(
        triggers == 1,
        "the wrapper must declare exactly its one autonomous trigger"
    );
    // Every argument the deployment signs must match the pool's declared schema.
    invocation(
        &pool_code,
        &pool,
        "seed_bin",
        norito::json!({
            "position_id": "committee-ledger", "bin_id": "1000",
            "base_amount": "1", "quote_amount": "1",
        }),
    )?;
    Ok(())
}
