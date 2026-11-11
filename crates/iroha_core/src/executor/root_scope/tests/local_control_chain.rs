//! A signed private root admits, routes, charges and executes its own application control.
//!
//! The chain is the real `CertifiedTestChain`: signed genesis with a private root scope, the
//! production payload assembler (native lane routing), physical policy routing, private fee
//! admission and native execution. Every H2+ transaction pays the root's signed fee policy from
//! its own restricted balance.

use super::*;
use crate::{
    state::WorldReadOnly as _,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId,
    alias_setup::{
        AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasDataSpaceIntentV1,
        AliasDomainIntentV1, AliasIntentV1, AliasLeaseAcquisitionV1, AliasQuoteGuardV1,
        ResolvedAccountAliasV1, ResolvedDataSpaceV1, ResolvedDomainV1,
    },
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId},
    block::consensus::RootFeePolicy,
    isi::{
        Grant, Mint, Register, Revoke,
        alias_setup::{EnsureAlias, RenewAliasLease},
    },
    nexus::{LaneCatalog, LaneConfig},
    parameter::Parameter,
    permission::Permission,
    role::Role,
};
use iroha_executor_data_model::permission::{
    domain::CanRegisterDomain,
    query::{CanReadAllLedgerData, CanReadRestrictedDataspace},
    role::CanManageRoles,
};
use iroha_model_base::{chain::ChainId, domain::DomainId};
use iroha_primitives::numeric::{Numeric, Quantity};
use mv::storage::StorageReadOnly as _;

const ALIAS: &str = "privchain";

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

fn fi_admin() -> KeyPair {
    key(0x61)
}

fn retail() -> KeyPair {
    key(0x62)
}

fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

fn root() -> DataSpaceId {
    crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap()
}

fn app() -> DomainId {
    DomainId::try_new("app", ALIAS).unwrap()
}

/// The root's restricted fee currency, as the private native fixtures register it.
fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}

fn fee_policy(owner: &AccountId, base_fee: u32) -> RootFeePolicy {
    RootFeePolicy {
        fee_asset_id: fee_asset(),
        fee_sink_account_id: owner.clone(),
        sponsor_vault_custody_account_id: owner.clone(),
        base_fee: base_fee.into(),
        per_byte_fee: Quantity::zero(),
        per_instruction_fee: 1_u32.into(),
        per_gas_unit_fee: 1_u32.into(),
        ..iroha_config::parameters::defaults::nexus::fees::genesis_policy()
    }
}

fn config() -> TestChainConfig {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    let owner = account(&config.genesis_key);
    config.chain_id = ChainId::from("private-root-app-readiness");
    config.root_scope = SumeragiRootScope::Dataspace {
        parent_network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"private root app readiness parent",
        ))),
        dataspace_id: root(),
    };
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.lane_catalog = LaneCatalog::new(
        1_u32.try_into().unwrap(),
        vec![LaneConfig {
            dataspace_id: root(),
            alias: ALIAS.into(),
            ..LaneConfig::default()
        }],
    )
    .unwrap();
    nexus.configured_lane_catalog = nexus.lane_catalog.clone();
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: root(),
        alias: ALIAS.into(),
        description: None,
        fault_tolerance: 1,
    }])
    .unwrap();
    nexus.configured_dataspace_catalog = nexus.dataspace_catalog.clone();
    nexus.routing_policy.default_dataspace = root();
    nexus.fees.fee_asset_id = fee_asset();
    nexus.fees.fee_sink_account_id = owner.clone();
    nexus.fees.base_fee = Quantity::zero();
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
    config.nexus = Some(nexus);
    config.genesis_parameters.push(Parameter::Custom(
        fee_policy(&owner, 1).into_custom_parameter().unwrap(),
    ));
    config
        .genesis_parameters
        .extend(crate::pipeline_gas_policy::parameters_for_testing(
            iroha_config::parameters::actual::Gas {
                tech_account_id: owner.to_string(),
                accepted_assets: vec![fee_asset().canonical_address()],
                units_per_gas: vec![iroha_config::parameters::actual::GasRate {
                    asset: fee_asset().canonical_address(),
                    units_per_gas: 1,
                    twap_local_per_xor: Numeric::one(),
                    liquidity: iroha_config::parameters::actual::GasLiquidity::Tier2,
                    volatility: iroha_config::parameters::actual::GasVolatility::Stable,
                }],
            },
        ));
    config.genesis_instructions = vec![
        Register::account(Account::new(account(&fi_admin()))).into(),
        Register::account(Account::new(account(&retail()))).into(),
        Register::domain(iroha_data_model::domain::Domain::new(app())).into(),
        // The root's own name, seeded without expiry from this signed genesis.
        EnsureAlias::new(
            AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
                dataspace: ResolvedDataSpaceV1::new(ALIAS.parse().unwrap(), root()),
                owner: owner.clone(),
            }),
            AliasLeaseAcquisitionV1::new(1, None),
            guard(),
        )
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            fee_asset(),
            "private root gas",
            AssetBalancePolicy::DataspaceRestricted,
            Some(app()),
        ))
        .into(),
    ];
    for funded in [
        owner,
        account(&fi_admin()),
        account(&retail()),
        account(&key(0xCC)),
    ] {
        config.genesis_instructions.push(
            Mint::asset_quantity(
                1_000_000_u32,
                AssetId::with_scope(fee_asset(), funded, AssetBalanceScope::Dataspace(root())),
            )
            .into(),
        );
    }
    config
}

fn guard() -> AliasQuoteGuardV1 {
    AliasQuoteGuardV1 {
        expected_policy_version: 1,
        expected_payment_asset: fee_asset(),
        max_amount: 1_u32.into(),
        valid_until_ms: u64::MAX,
    }
}

fn pob() -> DomainId {
    DomainId::try_new("pob", ALIAS).unwrap()
}

fn balance(chain: &CertifiedTestChain, owner: &AccountId) -> Quantity {
    chain
        .state()
        .view()
        .world()
        .assets()
        .get(&AssetId::with_scope(
            fee_asset(),
            owner.clone(),
            AssetBalanceScope::Dataspace(root()),
        ))
        .map(|value| value.as_ref().clone())
        .unwrap_or_else(Quantity::zero)
}

#[test]
fn signed_private_root_runs_namespace_role_grant_and_fee_policy_work_after_genesis() {
    let config = config();
    let owner_key = config.genesis_key.clone();
    let owner = account(&owner_key);
    let mut chain = CertifiedTestChain::start(config).expect("signed private root genesis");
    let read = CanReadRestrictedDataspace { dataspace: root() };
    // H2: the root owner manages roles and root-scoped reads without genesis-only grants.
    let h2 = chain.sign(
        &owner_key,
        [
            Grant::account_permission(CanRegisterDomain, account(&fi_admin())).into(),
            Register::role(
                Role::new("fi_admin".parse().unwrap(), owner.clone())
                    .add_permission(read)
                    .add_permission(CanManageRoles),
            )
            .into(),
            Grant::account_role("fi_admin".parse().unwrap(), account(&fi_admin())).into(),
            Grant::account_permission(read, account(&retail())).into(),
        ],
        1_999,
    );
    assert_eq!(chain.commit_at(2_000, vec![h2]), vec![true]);
    // H3: the FI administrator creates its domain inside the root namespace and pays locally.
    let before = balance(&chain, &account(&fi_admin()));
    let h3 = chain.sign(
        &fi_admin(),
        [EnsureAlias::new(
            AliasIntentV1::Domain(AliasDomainIntentV1 {
                domain: ResolvedDomainV1::new(pob(), root()),
                owner: account(&fi_admin()),
            }),
            AliasLeaseAcquisitionV1::new(1, None),
            guard(),
        )
        .into()],
        2_999,
    );
    assert_eq!(chain.commit_at(3_000, vec![h3]), vec![true]);
    assert!(balance(&chain, &account(&fi_admin())) < before);
    // H4: one batch binds a retail alias and registers an unlabeled service account.
    let service = account(&key(0x63));
    let alias = ResolvedAccountAliasV1::new("api@pob.privchain".parse().unwrap(), root());
    let h4 = chain.sign(
        &fi_admin(),
        [
            EnsureAlias::new(
                AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
                    alias: alias.clone(),
                    target_account: account(&retail()),
                    provision: AccountProvisionV1::Existing,
                    role: AccountAliasRoleV1::Primary,
                }),
                AliasLeaseAcquisitionV1::new(1, None),
                guard(),
            )
            .into(),
            Register::account(Account::new(service.clone())).into(),
        ],
        3_999,
    );
    assert_eq!(chain.commit_at(4_000, vec![h4]), vec![true]);
    {
        let view = chain.state().view();
        let world = view.world();
        assert_eq!(
            world.domain(&pob()).unwrap().owned_by(),
            &account(&fi_admin())
        );
        assert_eq!(
            world.account_aliases().get(&alias.account_alias()),
            Some(&account(&retail()))
        );
        assert!(world.accounts().get(&service).is_some());
        assert!(
            world
                .account_permissions_iter(&account(&retail()))
                .unwrap()
                .any(|permission| permission == &Permission::from(read))
        );
    }
    // H5: the root owner raises its own base fee; H6 pays the new schedule and renews a lease.
    let h5 = chain.sign(
        &owner_key,
        [SetParameter::new(Parameter::Custom(
            fee_policy(&owner, 2).into_custom_parameter().unwrap(),
        ))
        .into()],
        4_999,
    );
    assert_eq!(chain.commit_at(5_000, vec![h5]), vec![true]);
    let target = AliasIntentV1::Domain(AliasDomainIntentV1 {
        domain: ResolvedDomainV1::new(pob(), root()),
        owner: account(&fi_admin()),
    })
    .target();
    let selector = crate::alias_setup::selector_for_resolved_alias_target(&target).unwrap();
    let current =
        crate::sns::get_name_record_by_selector(chain.state().view().world(), &selector, 5_000)
            .unwrap()
            .expires_at_ms;
    let renewed = current + iroha_data_model::alias_setup::ALIAS_LEASE_YEAR_MS;
    let h6 = chain.sign(
        &fi_admin(),
        [RenewAliasLease::new(target, current, renewed, guard()).into()],
        5_999,
    );
    assert_eq!(chain.commit_at(6_000, vec![h6]), vec![true]);
    let committed = chain.committed(6);
    let (_, output) = committed.block().network_output_at(0).unwrap();
    let receipt = output
        .result
        .nexus_fee_receipt()
        .expect("paid private H6 receipt");
    assert_eq!(receipt.dataspace_id, root());
    assert_eq!(receipt.schedule.base_fee, Quantity::from(2_u32));
    assert_eq!(
        crate::sns::get_name_record_by_selector(chain.state().view().world(), &selector, 6_000)
            .unwrap()
            .expires_at_ms,
        renewed
    );
    // H7: a funded key without namespace authority is admitted and charged, but refused.
    let h7 = chain.sign(
        &retail(),
        [EnsureAlias::new(
            AliasIntentV1::Domain(AliasDomainIntentV1 {
                domain: ResolvedDomainV1::new(DomainId::try_new("squat", ALIAS).unwrap(), root()),
                owner: account(&retail()),
            }),
            AliasLeaseAcquisitionV1::new(1, None),
            guard(),
        )
        .into()],
        6_999,
    );
    assert_eq!(chain.commit_at(7_000, vec![h7]), vec![false]);
    assert!(
        chain
            .state()
            .view()
            .world()
            .domain(&DomainId::try_new("squat", ALIAS).unwrap())
            .is_err()
    );
}

#[test]
fn signed_private_root_owner_grants_and_revokes_ledger_wide_reads_on_their_own() {
    let config = config();
    let owner_key = config.genesis_key.clone();
    let owner = account(&owner_key);
    let mut chain = CertifiedTestChain::start(config).expect("signed private root genesis");
    let service = account(&fi_admin());
    let all = Permission::from(CanReadAllLedgerData);
    let holds = |chain: &CertifiedTestChain, account: &AccountId| {
        crate::executor::authority_has_permission(chain.state().view().world(), account, &all)
            .unwrap()
    };
    // H2: one standalone grant, paid in the root's own restricted fee asset.
    let before = balance(&chain, &owner);
    let h2 = chain.sign(
        &owner_key,
        [Grant::account_permission(CanReadAllLedgerData, service.clone()).into()],
        1_999,
    );
    assert_eq!(chain.commit_at(2_000, vec![h2]), vec![true]);
    assert!(holds(&chain, &service));
    assert!(balance(&chain, &owner) < before);
    let committed = chain.committed(2);
    let (_, output) = committed.block().network_output_at(0).unwrap();
    let receipt = output
        .result
        .nexus_fee_receipt()
        .expect("paid private H2 receipt");
    assert_eq!(receipt.dataspace_id, root());
    // H3: the holder cannot pass it on; the transaction is admitted, charged and refused.
    let h3 = chain.sign(
        &fi_admin(),
        [Grant::account_permission(CanReadAllLedgerData, account(&retail())).into()],
        2_999,
    );
    assert_eq!(chain.commit_at(3_000, vec![h3]), vec![false]);
    assert!(!holds(&chain, &account(&retail())));
    // H4: one standalone revocation by the owner.
    let h4 = chain.sign(
        &owner_key,
        [Revoke::account_permission(CanReadAllLedgerData, service.clone()).into()],
        3_999,
    );
    assert_eq!(chain.commit_at(4_000, vec![h4]), vec![true]);
    assert!(!holds(&chain, &service));
}
