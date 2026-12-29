use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::account::{
    NewAccount,
    rekey::{AccountAlias, AccountAliasDomain, AccountRekeyRecord},
};
use iroha_data_model::asset::{
    ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, ASSET_TRANSFER_CONTROL_METADATA_KEY,
    AssetDefinitionAlias, AssetIssuerUsagePolicyV1, AssetSubjectBindingV1,
    AssetTransferControlStoreV1, AssetTransferControlWindow, AssetTransferLimit,
    DOMAIN_ASSET_USAGE_POLICY_METADATA_KEY, DomainAssetUsagePolicyV1,
};
use iroha_data_model::isi::{
    error::InstructionEvaluationError,
    transfer::{TransferAssetBatch, TransferAssetBatchEntry},
};
use iroha_data_model::nexus::{
    Allowance, AllowanceWindow, AssetPermissionManifest, CapabilityScope, DataSpaceId,
    ManifestEffect, ManifestEntry,
};
use iroha_data_model::query::json::{EqualsCondition, PredicateJson};
use iroha_primitives::{json::Json, numeric::Numeric};
use iroha_test_samples::{ALICE_ID, BOB_ID};
use nonzero_ext::nonzero;
use norito::json::Value;

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::{
        ValidQuery,
        asset::isi::{NumericAssetTransferSourcePolicy, ensure_numeric_asset_transfer_policies},
    },
    state::{State, StateBlock, StateTransaction, World},
};

fn build_account_in_domain(account_id: &AccountId, _domain_id: &DomainId) -> Account {
    Account::new(account_id.clone()).build(account_id)
}

fn build_numeric_asset_definition(
    asset_definition_id: &AssetDefinitionId,
    owner: &AccountId,
) -> AssetDefinition {
    AssetDefinition::numeric(asset_definition_id.clone())
        .with_name(asset_definition_id.name().to_string())
        .build(owner)
}

fn test_state(world: World) -> State {
    State::new(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn wonderland_domain_id() -> DomainId {
    DomainId::try_new("wonderland", "universal").expect("domain id")
}

fn test_asset_definition_id(domain_id: &DomainId, name: &str) -> AssetDefinitionId {
    AssetDefinitionId::new(domain_id.clone(), name.parse().expect("asset name"))
}

fn build_scoped_numeric_asset_definition(
    asset_definition_id: &AssetDefinitionId,
    balance_policy: iroha_data_model::asset::AssetBalancePolicy,
) -> AssetDefinition {
    AssetDefinition::numeric(asset_definition_id.clone())
        .with_name(asset_definition_id.name().to_string())
        .with_balance_scope_policy(balance_policy)
        .build(&ALICE_ID)
}

fn first_asset_test_block(state: &State) -> StateBlock<'_> {
    state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0))
}

fn test_uaid(seed: &[u8]) -> iroha_data_model::nexus::UniversalAccountId {
    iroha_data_model::nexus::UniversalAccountId::from_hash(Hash::new(seed))
}

fn account_with_uaid(
    account_id: &AccountId,
    uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
) -> Account {
    match uaid {
        Some(uaid) => NewAccount::new(account_id.clone())
            .with_uaid(Some(uaid))
            .build(account_id),
        None => Account::new(account_id.clone()).build(account_id),
    }
}

fn asset_id_in_dataspace(
    definition_id: &AssetDefinitionId,
    account_id: &AccountId,
    dataspace: Option<DataSpaceId>,
) -> AssetId {
    dataspace.map_or_else(
        || AssetId::new(definition_id.clone(), account_id.clone()),
        |dataspace| {
            AssetId::with_scope(
                definition_id.clone(),
                account_id.clone(),
                iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace),
            )
        },
    )
}

fn set_asset_issuer_policy(
    asset_definition: &mut AssetDefinition,
    policy: AssetIssuerUsagePolicyV1,
) {
    asset_definition.metadata_mut().insert(
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY
            .parse()
            .expect("metadata key"),
        Json::new(policy),
    );
}

fn dataspace_subject_binding(dataspaces: &[DataSpaceId]) -> AssetSubjectBindingV1 {
    AssetSubjectBindingV1 {
        allowed_domains: BTreeSet::new(),
        allowed_dataspaces: dataspaces.iter().copied().collect(),
    }
}

fn domain_subject_binding(domains: &[DomainId]) -> AssetSubjectBindingV1 {
    AssetSubjectBindingV1 {
        allowed_domains: domains.iter().cloned().collect(),
        allowed_dataspaces: BTreeSet::new(),
    }
}

fn required_subject_bindings(
    alice: AssetSubjectBindingV1,
    bob: Option<AssetSubjectBindingV1>,
) -> AssetIssuerUsagePolicyV1 {
    let mut subject_bindings = BTreeMap::from([(ALICE_ID.clone(), alice)]);
    if let Some(bob) = bob {
        subject_bindings.insert(BOB_ID.clone(), bob);
    }
    AssetIssuerUsagePolicyV1 {
        require_subject_binding: true,
        subject_bindings,
    }
}

struct FundedAssetRouteFixture {
    state: State,
    definition_id: AssetDefinitionId,
    source_id: AssetId,
}

fn funded_asset_route_fixture(
    asset_name: &str,
    balance_policy: iroha_data_model::asset::AssetBalancePolicy,
    source_dataspace: Option<DataSpaceId>,
    alice_uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
    bob_uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
    include_bob: bool,
    issuer_policy: Option<AssetIssuerUsagePolicyV1>,
) -> FundedAssetRouteFixture {
    let domain_id = wonderland_domain_id();
    let definition_id = test_asset_definition_id(&domain_id, asset_name);
    let mut definition = build_scoped_numeric_asset_definition(&definition_id, balance_policy);
    if let Some(policy) = issuer_policy {
        set_asset_issuer_policy(&mut definition, policy);
    }
    let source_id = asset_id_in_dataspace(&definition_id, &ALICE_ID, source_dataspace);
    let mut accounts = vec![account_with_uaid(&ALICE_ID, alice_uaid)];
    if include_bob {
        accounts.push(account_with_uaid(&BOB_ID, bob_uaid));
    }
    let mut world = World::with_assets(
        [Domain::new(domain_id).build(&ALICE_ID)],
        accounts,
        [definition],
        [Asset::new(source_id.clone(), Quantity::from(10_u32))],
        [],
    );
    if let Some(uaid) = alice_uaid {
        world.uaid_accounts.insert(uaid, ALICE_ID.clone());
    }
    if let Some(uaid) = bob_uaid {
        world.uaid_accounts.insert(uaid, BOB_ID.clone());
    }
    FundedAssetRouteFixture {
        state: test_state(world),
        definition_id,
        source_id,
    }
}

fn global_asset_route_fixture(include_bob: bool) -> FundedAssetRouteFixture {
    funded_asset_route_fixture(
        "xor",
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
        None,
        None,
        include_bob,
        None,
    )
}

fn restricted_asset_route_fixture(
    source_dataspace: DataSpaceId,
    alice_uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
    bob_uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
) -> FundedAssetRouteFixture {
    restricted_asset_route_fixture_with_policy(source_dataspace, alice_uaid, bob_uaid, None)
}

fn restricted_asset_route_fixture_with_policy(
    source_dataspace: DataSpaceId,
    alice_uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
    bob_uaid: Option<iroha_data_model::nexus::UniversalAccountId>,
    issuer_policy: Option<AssetIssuerUsagePolicyV1>,
) -> FundedAssetRouteFixture {
    funded_asset_route_fixture(
        "rose",
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        Some(source_dataspace),
        alice_uaid,
        bob_uaid,
        true,
        issuer_policy,
    )
}

fn bind_account_to_test_dataspaces(
    world: &mut World,
    uaid: iroha_data_model::nexus::UniversalAccountId,
    account_id: &AccountId,
    dataspaces: &[DataSpaceId],
) {
    let mut bindings = crate::nexus::space_directory::UaidDataspaceBindings::default();
    for dataspace in dataspaces {
        bindings.bind_account(*dataspace, account_id.clone());
    }
    world.uaid_dataspaces.insert(uaid, bindings);
}

fn bind_asset_definition_alias(world: &mut World, definition_id: &AssetDefinitionId, alias: &str) {
    let alias: AssetDefinitionAlias = alias.parse().expect("asset alias");
    world
        .asset_definition_aliases
        .insert(alias.clone(), definition_id.clone());
    world.asset_definition_alias_bindings.insert(
        definition_id.clone(),
        crate::state::AssetDefinitionAliasBindingRecord {
            alias,
            lease_expiry_ms: None,
            grace_until_ms: None,
            bound_at_ms: 0,
        },
    );
}

fn test_dataspace_catalog(
    dataspace_id: DataSpaceId,
    alias: &str,
) -> iroha_data_model::nexus::DataSpaceCatalog {
    iroha_data_model::nexus::DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata::default(),
        iroha_data_model::nexus::DataSpaceMetadata {
            id: dataspace_id,
            alias: alias.to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog")
}

fn active_asset_manifest_set(
    uaid: iroha_data_model::nexus::UniversalAccountId,
    dataspace: DataSpaceId,
    allowed_asset: Option<&AssetDefinitionId>,
) -> crate::nexus::space_directory::SpaceDirectoryManifestSet {
    let entries = allowed_asset
        .map(|asset| ManifestEntry {
            scope: CapabilityScope {
                dataspace: Some(dataspace),
                program: None,
                method: None,
                asset: Some(asset.clone()),
                role: None,
            },
            effect: ManifestEffect::Allow(Allowance {
                max_amount: None,
                window: AllowanceWindow::PerDay,
            }),
            notes: None,
        })
        .into_iter()
        .collect();
    let mut record =
        crate::nexus::space_directory::SpaceDirectoryManifestRecord::new(AssetPermissionManifest {
            version: iroha_data_model::nexus::ManifestVersion::default(),
            uaid,
            dataspace,
            issued_ms: 1,
            activation_epoch: 0,
            expiry_epoch: None,
            entries,
        });
    record.lifecycle.mark_activated(0);
    let mut set = crate::nexus::space_directory::SpaceDirectoryManifestSet::default();
    set.upsert(record);
    set
}

#[track_caller]
fn assert_invariant_violation_contains(error: InstructionExecutionError, expected: &str) {
    match error {
        InstructionExecutionError::InvariantViolation(message) => assert!(
            message.contains(expected),
            "unexpected invariant message: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[track_caller]
fn assert_holding_limit_exceeded(error: InstructionExecutionError) {
    assert!(matches!(
        error,
        InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::HoldingLimitExceeded(_)
        )
    ));
}

#[track_caller]
fn assert_asset_balance(
    state_transaction: &StateTransaction<'_, '_>,
    asset_id: &AssetId,
    expected: u32,
) {
    assert_eq!(
        asset_balance_or_zero(state_transaction, asset_id),
        Quantity::from(expected)
    );
}

#[track_caller]
fn assert_asset_absent(
    state_transaction: &StateTransaction<'_, '_>,
    asset_id: &AssetId,
    message: &str,
) {
    assert!(
        state_transaction.world.asset(asset_id).is_err(),
        "{message}"
    );
}

fn asset_transfer_control_metadata_key() -> Name {
    ASSET_TRANSFER_CONTROL_METADATA_KEY
        .parse()
        .expect("metadata key")
}

struct AssetQueryFixture {
    state: State,
    domain_id: DomainId,
    alice_asset_id: AssetId,
}

fn two_account_asset_query_fixture() -> AssetQueryFixture {
    let domain_id = wonderland_domain_id();
    let definition_id = test_asset_definition_id(&domain_id, "rose");
    let alice_asset_id = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    let (bob_id, _) = iroha_test_samples::gen_account_in("wonderland");
    let world = World::with_assets(
        [Domain::new(domain_id.clone()).build(&ALICE_ID)],
        [
            build_account_in_domain(&ALICE_ID, &domain_id),
            build_account_in_domain(&bob_id, &domain_id),
        ],
        [build_numeric_asset_definition(&definition_id, &ALICE_ID)],
        [
            Asset::new(alice_asset_id.clone(), Quantity::from(13_u32)),
            Asset::new(AssetId::new(definition_id, bob_id), Quantity::from(7_u32)),
        ],
        [],
    );
    AssetQueryFixture {
        state: test_state(world),
        domain_id,
        alice_asset_id,
    }
}

struct DefinitionAssetQueryFixture {
    state: State,
    rose_definition_id: AssetDefinitionId,
    bob_id: AccountId,
}

fn two_definition_asset_query_fixture() -> DefinitionAssetQueryFixture {
    let domain_id = wonderland_domain_id();
    let rose_definition_id = test_asset_definition_id(&domain_id, "rose");
    let tulip_definition_id = test_asset_definition_id(&domain_id, "tulip");
    let (bob_id, _) = iroha_test_samples::gen_account_in("wonderland");
    let world = World::with_assets(
        [Domain::new(domain_id.clone()).build(&ALICE_ID)],
        [
            build_account_in_domain(&ALICE_ID, &domain_id),
            build_account_in_domain(&bob_id, &domain_id),
        ],
        [
            build_numeric_asset_definition(&rose_definition_id, &ALICE_ID),
            build_numeric_asset_definition(&tulip_definition_id, &ALICE_ID),
        ],
        [
            Asset::new(
                AssetId::new(rose_definition_id.clone(), ALICE_ID.clone()),
                Quantity::from(13_u32),
            ),
            Asset::new(
                AssetId::new(rose_definition_id.clone(), bob_id.clone()),
                Quantity::from(7_u32),
            ),
            Asset::new(
                AssetId::new(tulip_definition_id, ALICE_ID.clone()),
                Quantity::from(3_u32),
            ),
        ],
        [],
    );
    DefinitionAssetQueryFixture {
        state: test_state(world),
        rose_definition_id,
        bob_id,
    }
}

struct DomainAssetQueryFixture {
    state: State,
    wonderland_id: DomainId,
    rose_definition_id: AssetDefinitionId,
    bob_id: AccountId,
}

fn two_domain_asset_query_fixture() -> DomainAssetQueryFixture {
    let wonderland_id = wonderland_domain_id();
    let oasis_id = DomainId::try_new("oasis", "universal").expect("domain id");
    let rose_definition_id = test_asset_definition_id(&wonderland_id, "rose");
    let spice_definition_id = test_asset_definition_id(&oasis_id, "spice");
    let (bob_id, _) = iroha_test_samples::gen_account_in("wonderland");
    let (dune_id, _) = iroha_test_samples::gen_account_in("oasis");
    let world = World::with_assets(
        [
            Domain::new(wonderland_id.clone()).build(&ALICE_ID),
            Domain::new(oasis_id.clone()).build(&ALICE_ID),
        ],
        [
            build_account_in_domain(&ALICE_ID, &wonderland_id),
            build_account_in_domain(&bob_id, &wonderland_id),
            build_account_in_domain(&dune_id, &oasis_id),
        ],
        [
            build_numeric_asset_definition(&rose_definition_id, &ALICE_ID),
            build_numeric_asset_definition(&spice_definition_id, &ALICE_ID),
        ],
        [
            Asset::new(
                AssetId::new(rose_definition_id.clone(), ALICE_ID.clone()),
                Quantity::from(5_u32),
            ),
            Asset::new(
                AssetId::new(rose_definition_id.clone(), bob_id.clone()),
                Quantity::from(11_u32),
            ),
            Asset::new(
                AssetId::new(spice_definition_id, dune_id),
                Quantity::from(42_u32),
            ),
        ],
        [],
    );
    DomainAssetQueryFixture {
        state: test_state(world),
        wonderland_id,
        rose_definition_id,
        bob_id,
    }
}

fn asset_scope_test_state(
    asset_name: &str,
    balance_policy: iroha_data_model::asset::AssetBalancePolicy,
    include_bob: bool,
) -> (State, AssetDefinitionId) {
    let domain_id = wonderland_domain_id();
    let definition_id = test_asset_definition_id(&domain_id, asset_name);
    let definition = AssetDefinition::numeric(definition_id.clone())
        .with_name(definition_id.name().to_string())
        .with_balance_scope_policy(balance_policy)
        .build(&ALICE_ID);
    let mut accounts = vec![build_account_in_domain(&ALICE_ID, &domain_id)];
    if include_bob {
        accounts.push(build_account_in_domain(&BOB_ID, &domain_id));
    }
    let world = World::with(
        [Domain::new(domain_id).build(&ALICE_ID)],
        accounts,
        [definition],
    );
    (test_state(world), definition_id)
}

fn set_test_dataspace(state_transaction: &mut StateTransaction<'_, '_>, dataspace_id: DataSpaceId) {
    state_transaction.current_dataspace_id = Some(dataspace_id);
    state_transaction.world.current_dataspace_id = Some(dataspace_id);
}

fn seed_test_call_hash(state_transaction: &mut StateTransaction<'_, '_>, byte: u8) {
    state_transaction.tx_call_hash = Some(Hash::prehashed([byte; Hash::LENGTH]));
}

fn seed_test_account_alias_lease(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    let selector = crate::sns::active_account_alias_selector(
        state_transaction.world(),
        &state_transaction.nexus.dataspace_catalog,
        alias,
        state_transaction.block_unix_timestamp_ms(),
    )
    .expect("account alias selector");
    let address =
        iroha_data_model::account::AccountAddress::from_account_id(owner).expect("account address");
    let record = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    state_transaction.world.smart_contract_state.insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    );
}

fn seed_test_account_alias_binding(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    state_transaction
        .world
        .account_mut(owner)
        .expect("canonical account exists")
        .set_label(Some(alias.clone()));
    state_transaction
        .world
        .insert_account_alias_binding(alias.clone(), owner.clone());
    state_transaction.world.account_rekey_records.insert(
        alias.clone(),
        AccountRekeyRecord::new(alias.clone(), owner.clone()),
    );
}

fn account_alias_in_domain(label: &str, domain_id: &DomainId) -> AccountAlias {
    AccountAlias::new(
        label.parse().expect("account alias label"),
        Some(AccountAliasDomain::new(domain_id.name().clone())),
        DataSpaceId::UNIVERSAL,
    )
}

fn seed_test_account_alias_membership(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    seed_test_account_alias_binding(state_transaction, owner, alias);
    seed_test_account_alias_lease(state_transaction, owner, alias);
}

fn asset_denying_domain(domain_id: &DomainId, asset_id: &AssetDefinitionId) -> Domain {
    let mut metadata = Metadata::default();
    metadata.insert(
        DOMAIN_ASSET_USAGE_POLICY_METADATA_KEY
            .parse()
            .expect("metadata key"),
        Json::new(DomainAssetUsagePolicyV1 {
            allowed_assets: BTreeSet::new(),
            denied_assets: BTreeSet::from([asset_id.clone()]),
        }),
    );
    Domain::new(domain_id.clone())
        .with_metadata(metadata)
        .build(&ALICE_ID)
}

fn fee_sponsor_custody_state() -> (State, AccountId, AssetDefinitionId, AssetId) {
    let custody_key =
        KeyPair::try_from_seed(vec![0xC5; 32], Algorithm::Ed25519).expect("custody fixture key");
    let custody = AccountId::new(custody_key.public_key().clone());
    drop(custody_key);
    let domain_id = DomainId::try_new("fees", "universal").expect("fee domain");
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let definition_id = AssetDefinitionId::new(domain_id, "xor".parse().expect("asset name"));
    let definition = build_numeric_asset_definition(&definition_id, &ALICE_ID);
    let source_id = AssetId::new(definition_id.clone(), custody.clone());
    let world = World::with_assets(
        [domain],
        [
            Account::new(ALICE_ID.clone()).build(&ALICE_ID),
            Account::new(BOB_ID.clone()).build(&ALICE_ID),
            Account::new(custody.clone()).build(&ALICE_ID),
        ],
        [definition],
        [Asset::new(source_id.clone(), Quantity::from(10_u32))],
        [],
    );
    let mut state = test_state(world);
    state.nexus.get_mut().fees.sponsor_vault_custody_account_id = custody.clone();
    (state, custody, definition_id, source_id)
}

#[test]
fn fee_sponsor_custody_transfer_needs_no_custody_signature_and_conserves_balance() {
    let (state, custody, definition_id, source_id) = fee_sponsor_custody_state();
    assert_ne!(custody, *ALICE_ID, "submitting authority is not custody");
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xC5);

    super::isi::execute_fee_sponsor_custody_transfer(
        &mut stx,
        &ALICE_ID,
        source_id.clone(),
        BOB_ID.clone(),
        Quantity::from(4_u32),
    )
    .expect("protocol custody transfer does not require custody authorization");

    let destination_id = AssetId::new(definition_id, BOB_ID.clone());
    assert_asset_balance(&stx, &source_id, 6_u32);
    assert_asset_balance(&stx, &destination_id, 4_u32);
    assert!(stx.world.internal_event_buf.iter().any(|event| matches!(
        event.as_ref(),
        DataEvent::Domain(DomainEvent::Account(AccountEvent::Asset(
            AssetEvent::Transferred(transfer)
        ))) if transfer.source() == &source_id
            && transfer.destination() == &destination_id
            && transfer.amount() == &Quantity::from(4_u32)
    )));
}

#[test]
fn fee_sponsor_custody_burn_reduces_balance_and_total_supply_together() {
    let (state, _custody, definition_id, source_id) = fee_sponsor_custody_state();
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    stx.world
        .increase_asset_total_amount(&definition_id, &Quantity::from(10_u32))
        .expect("seed aggregate supply");
    stx.world.internal_event_buf.clear();

    super::isi::execute_fee_sponsor_custody_burn(
        &mut stx,
        source_id.clone(),
        Quantity::from(2_u32),
    )
    .expect("protocol custody burn does not require custody authorization");

    assert_asset_balance(&stx, &source_id, 8_u32);
    assert_eq!(
        stx.world
            .asset_definition(&definition_id)
            .expect("asset definition")
            .total_quantity(),
        &Quantity::from(8_u32)
    );
    assert!(
        stx.world.internal_event_buf.iter().all(|event| !matches!(
            event.as_ref(),
            DataEvent::Domain(DomainEvent::Account(AccountEvent::Asset(
                AssetEvent::Transferred(_)
            )))
        )),
        "burn must never be represented as an account-to-account transfer"
    );
}

fn build_asset_transfer_control_test_state(
    source_balance: u32,
) -> (State, AssetDefinitionId, AssetId) {
    let domain_id = wonderland_domain_id();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let bob_account = build_account_in_domain(&BOB_ID, &domain_id);
    let asset_definition_id = test_asset_definition_id(&domain_id, "rose");
    let asset_definition = build_numeric_asset_definition(&asset_definition_id, &ALICE_ID);
    let source_asset_id = AssetId::new(asset_definition_id.clone(), ALICE_ID.clone());
    let source_asset = Asset::new(source_asset_id.clone(), Quantity::from(source_balance));

    let world = World::with_assets(
        [domain],
        [alice_account, bob_account],
        [asset_definition],
        [source_asset],
        [],
    );
    let state = test_state(world);

    (state, asset_definition_id, source_asset_id)
}

#[test]
fn user_transfer_rejects_third_party_source_before_mutation() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);
    let destination_asset_id = AssetId::new(asset_definition_id, BOB_ID.clone());
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA1);
    let event_count = stx.world.internal_event_buf.len();

    let error = execute_user_numeric_asset_transfer(
        &mut stx,
        &BOB_ID,
        source_asset_id.clone(),
        BOB_ID.clone(),
        Quantity::one(),
    )
    .expect_err("an authority without an exact grant must not debit another account");

    assert!(
        error
            .to_string()
            .contains("lacks authority to transfer source asset"),
        "unexpected authorization error: {error}"
    );
    assert_asset_balance(&stx, &source_asset_id, 10_u32);
    assert_eq!(
        asset_balance_or_zero(&stx, &destination_asset_id),
        Quantity::zero()
    );
    assert_eq!(
        stx.world.internal_event_buf.len(),
        event_count,
        "authorization denial must precede event staging"
    );
}

#[test]
fn user_transfer_accepts_exact_direct_asset_permission() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);
    let destination_asset_id = AssetId::new(asset_definition_id, BOB_ID.clone());
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA2);
    stx.world.add_account_permission(
        &BOB_ID,
        Permission::from(
            iroha_executor_data_model::permission::asset::CanTransferAsset {
                asset: source_asset_id.clone(),
            },
        ),
    );

    execute_user_numeric_asset_transfer(
        &mut stx,
        &BOB_ID,
        source_asset_id.clone(),
        BOB_ID.clone(),
        Quantity::from(3_u32),
    )
    .expect("the exact direct asset permission must authorize the debit");

    assert_asset_balance(&stx, &source_asset_id, 7_u32);
    assert_asset_balance(&stx, &destination_asset_id, 3_u32);
}

#[test]
fn user_transfer_accepts_exact_definition_permission_from_assigned_role() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);
    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA3);
    let role_id: RoleId = "asset_transfer_delegate".parse().expect("valid role id");
    let role = Role::new(role_id.clone(), BOB_ID.clone())
        .add_permission(Permission::from(
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
                asset_definition: asset_definition_id,
            },
        ))
        .build(&BOB_ID);
    stx.world.roles.insert(role_id.clone(), role);
    stx.world.account_roles.insert(
        crate::role::RoleIdWithOwner::new(BOB_ID.clone(), role_id),
        (),
    );

    execute_user_numeric_asset_transfer(
        &mut stx,
        &BOB_ID,
        source_asset_id.clone(),
        BOB_ID.clone(),
        Quantity::from(4_u32),
    )
    .expect("the exact definition permission inherited from a role must authorize");

    assert_asset_balance(&stx, &source_asset_id, 6_u32);
    assert_asset_balance(&stx, &destination_asset_id, 4_u32);
}

#[test]
fn user_transfer_rejects_same_name_permissions_with_wrong_payloads() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);
    let destination_asset_id = AssetId::new(asset_definition_id, BOB_ID.clone());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xA4);
    stx.world.add_account_permission(
        &BOB_ID,
        Permission::new("CanTransferAsset".into(), Json::new(())),
    );
    let role_id: RoleId = "malformed_asset_transfer_delegate"
        .parse()
        .expect("valid role id");
    let role = Role::new(role_id.clone(), BOB_ID.clone())
        .add_permission(Permission::new(
            "CanTransferAssetWithDefinition".into(),
            Json::new("all"),
        ))
        .build(&BOB_ID);
    stx.world.roles.insert(role_id.clone(), role);
    stx.world.account_roles.insert(
        crate::role::RoleIdWithOwner::new(BOB_ID.clone(), role_id),
        (),
    );

    execute_user_numeric_asset_transfer(
        &mut stx,
        &BOB_ID,
        source_asset_id.clone(),
        BOB_ID.clone(),
        Quantity::one(),
    )
    .expect_err("permission names without exact typed payloads must not authorize");

    assert_asset_balance(&stx, &source_asset_id, 10_u32);
    assert_eq!(
        asset_balance_or_zero(&stx, &destination_asset_id),
        Quantity::zero()
    );
}

#[test]
fn zero_mint_rejects_before_account_admission_and_preserves_once_budget() {
    let domain_id = DomainId::try_new("mint_budget", "universal").expect("domain id");
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let definition_id = AssetDefinitionId::new(domain_id, "voucher".parse().expect("asset name"));
    let definition = AssetDefinition::numeric(definition_id.clone())
        .with_name("voucher".to_owned())
        .mintable_once()
        .build(&ALICE_ID);
    let world = World::with(
        [domain],
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        [definition],
    );
    let state = test_state(world);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    let destination_id = AssetId::new(definition_id.clone(), BOB_ID.clone());
    let event_count = stx.world.internal_event_buf.len();

    let error = Mint::asset_quantity(Quantity::zero(), destination_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("a zero mint must be rejected before consuming issuance budget");

    assert!(
        error.to_string().contains("mint amount must be non-zero"),
        "unexpected zero-mint error: {error}"
    );
    assert!(
        stx.world.account(&BOB_ID).is_err(),
        "zero mint must not create the destination account"
    );
    assert!(stx.world.assets.get(&destination_id).is_none());
    let definition = stx
        .world
        .asset_definition(&definition_id)
        .expect("definition remains registered");
    assert_eq!(definition.mintable(), Mintable::Once);
    assert_eq!(definition.total_quantity(), &Quantity::zero());
    assert_eq!(
        stx.world.internal_event_buf.len(),
        event_count,
        "zero mint must not stage events"
    );

    let valid_destination = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    Mint::asset_quantity(Quantity::one(), valid_destination.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("the preserved once budget must permit one non-zero mint");
    let definition = stx
        .world
        .asset_definition(&definition_id)
        .expect("definition remains registered");
    assert_eq!(definition.mintable(), Mintable::Not);
    assert_eq!(definition.total_quantity(), &Quantity::one());
    assert_eq!(
        asset_balance_or_zero(&stx, &valid_destination),
        Quantity::one()
    );
}

#[test]
fn find_asset_definitions_filters_owner_with_owner_index() {
    let domain_id = wonderland_domain_id();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = build_account_in_domain(&ALICE_ID, &domain_id);
    let bob_account = build_account_in_domain(&BOB_ID, &domain_id);
    let alice_definition_id = test_asset_definition_id(&domain_id, "rose");
    let bob_definition_id = test_asset_definition_id(&domain_id, "tea");
    let alice_definition = build_numeric_asset_definition(&alice_definition_id, &ALICE_ID);
    let bob_definition = build_numeric_asset_definition(&bob_definition_id, &BOB_ID);
    let world = World::with_assets(
        [domain],
        [alice_account, bob_account],
        [alice_definition, bob_definition],
        [],
        [],
    );
    assert!(
        world
            .view()
            .asset_definitions_by_owner
            .get(&ALICE_ID)
            .is_some_and(|ids| ids.contains(&alice_definition_id)),
        "world constructor should build the asset-definition owner index",
    );

    let state = test_state(world);
    let view = state.view();
    let predicate =
        CompoundPredicate::<AssetDefinition>::build(|p| p.equals("owned_by", ALICE_ID.to_string()));
    let results: Vec<_> = FindAssetsDefinitions
        .execute(predicate, &view)
        .unwrap()
        .map(|definition| definition.id().clone())
        .collect();

    assert_eq!(results, vec![alice_definition_id]);
}

fn asset_balance_or_zero(
    state_transaction: &crate::state::StateTransaction<'_, '_>,
    asset_id: &AssetId,
) -> Quantity {
    state_transaction
        .world
        .assets
        .get(asset_id)
        .map(|asset| asset.as_ref().clone())
        .unwrap_or_else(Quantity::zero)
}

fn load_asset_transfer_control_store(
    state_transaction: &crate::state::StateTransaction<'_, '_>,
    account_id: &AccountId,
) -> AssetTransferControlStoreV1 {
    let metadata_key = asset_transfer_control_metadata_key();
    let account = state_transaction
        .world
        .account(account_id)
        .expect("controlled account exists");
    let raw = account
        .metadata()
        .get(&metadata_key)
        .cloned()
        .expect("asset transfer control metadata stored");
    raw.try_into_any_norito::<AssetTransferControlStoreV1>()
        .expect("stored control metadata decodes")
}

#[test]
fn find_assets_returns_registered_balances() {
    let domain_id = wonderland_domain_id();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let account = build_account_in_domain(&ALICE_ID, &domain_id);
    let asset_def_id = test_asset_definition_id(&domain_id, "rose");
    let asset_def = build_numeric_asset_definition(&asset_def_id, &ALICE_ID);
    let asset_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::from(13_u32));

    let world = World::with_assets([domain], [account], [asset_def], [asset], []);
    let state = test_state(world);
    let view = state.view();

    let iter = ValidQuery::execute(FindAssets, CompoundPredicate::PASS, &view)
        .expect("query execution succeeds");
    let assets: Vec<_> = iter.collect();

    assert_eq!(assets.len(), 1, "expected the pre-registered asset");
    let fetched = &assets[0];
    assert_eq!(fetched.id(), &asset_id);
    assert_eq!(*fetched.value(), Quantity::from(13_u32));
}

#[test]
fn find_assets_by_account_id_limits_results_to_requested_owner() {
    let fixture = two_account_asset_query_fixture();
    let view = fixture.state.view();

    let assets: Vec<_> = FindAssetsByAccountId::new(ALICE_ID.clone())
        .execute(CompoundPredicate::PASS, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].id().account(), &*ALICE_ID);
    assert_eq!(assets[0].id(), &fixture.alice_asset_id);
}

#[test]
fn find_assets_filters_by_account_predicate() {
    let fixture = two_account_asset_query_fixture();
    let view = fixture.state.view();

    let mut predicate = PredicateJson::default();
    predicate.equals.push(EqualsCondition::new(
        "account",
        Value::String(ALICE_ID.to_string()),
    ));
    let filter = predicate
        .into_compound::<Asset>()
        .expect("predicate is valid JSON");

    let assets: Vec<_> = ValidQuery::execute(FindAssets, filter, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].id(), &fixture.alice_asset_id);
    assert_eq!(*assets[0].value(), Quantity::from(13_u32));
}

#[test]
fn asset_predicate_view_extracts_alias_fields_for_planner() {
    let account_filter =
        CompoundPredicate::<Asset>::build(|p| p.equals("id.account", ALICE_ID.to_string()));
    let account_view = AssetPredicateView::from_predicate(&account_filter);
    assert!(
        matches!(account_view.plan(), AssetQueryPlan::Subjects { .. }),
        "id.account should seed subject plan"
    );

    let definition_id = test_asset_definition_id(&wonderland_domain_id(), "rose");
    let definition_filter =
        CompoundPredicate::<Asset>::build(|p| p.equals("id.definition", definition_id.clone()));
    let definition_view = AssetPredicateView::from_predicate(&definition_filter);
    assert!(
        matches!(definition_view.plan(), AssetQueryPlan::Definitions(_)),
        "id.definition should seed definition plan"
    );

    let domain_filter =
        CompoundPredicate::<Asset>::build(|p| p.equals("definition.domain", "wonderland"));
    let domain_view = AssetPredicateView::from_predicate(&domain_filter);
    assert!(
        matches!(domain_view.plan(), AssetQueryPlan::Domains { .. }),
        "definition.domain should seed domain plan"
    );

    let id_domain_filter =
        CompoundPredicate::<Asset>::build(|p| p.equals("id.definition.domain", "wonderland"));
    let id_domain_view = AssetPredicateView::from_predicate(&id_domain_filter);
    assert!(
        matches!(id_domain_view.plan(), AssetQueryPlan::Domains { .. }),
        "id.definition.domain should seed domain plan"
    );

    let asset_id = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    let id_filter = CompoundPredicate::<Asset>::build(|p| {
        p.equals("id", asset_id.to_string())
            .equals("id.definition.domain", "wonderland")
    });
    let id_view = AssetPredicateView::from_predicate(&id_filter);
    let AssetQueryPlan::Ids(ids) = id_view.plan() else {
        panic!("exact asset id should seed direct id plan");
    };
    assert_eq!(ids, vec![asset_id]);
}

#[test]
fn find_assets_filters_by_id_account_alias_predicate() {
    let fixture = two_account_asset_query_fixture();
    let view = fixture.state.view();

    let predicate =
        CompoundPredicate::<Asset>::build(|p| p.equals("id.account", ALICE_ID.to_string()));
    let assets: Vec<_> = ValidQuery::execute(FindAssets, predicate, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].id(), &fixture.alice_asset_id);
    assert_eq!(*assets[0].value(), Quantity::from(13_u32));
}

#[test]
fn find_assets_filters_by_exact_id_with_extra_predicate() {
    let fixture = two_account_asset_query_fixture();
    let view = fixture.state.view();

    let predicate = CompoundPredicate::<Asset>::build(|p| {
        p.equals("id", fixture.alice_asset_id.to_string())
            .equals("id.definition.domain", fixture.domain_id.to_string())
    });
    let assets: Vec<_> = ValidQuery::execute(FindAssets, predicate, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].id(), &fixture.alice_asset_id);
    assert_eq!(*assets[0].value(), Quantity::from(13_u32));
}

#[test]
fn find_assets_filters_by_account_and_domain_predicate() {
    let primary_domain_id = wonderland_domain_id();
    let secondary_domain_id: DomainId =
        DomainId::try_new("redland", "universal").expect("domain id");
    let primary_domain = Domain::new(primary_domain_id.clone()).build(&ALICE_ID);
    let secondary_domain = Domain::new(secondary_domain_id.clone()).build(&ALICE_ID);

    let alice_account = build_account_in_domain(&ALICE_ID, &primary_domain_id);
    let (bob_id, _) = iroha_test_samples::gen_account_in("wonderland");
    let bob_account = build_account_in_domain(&bob_id, &primary_domain_id);

    let primary_asset_def_id = test_asset_definition_id(&primary_domain_id, "rose");
    let secondary_asset_def_id = test_asset_definition_id(&secondary_domain_id, "lily");
    let primary_asset_def = build_numeric_asset_definition(&primary_asset_def_id, &ALICE_ID);
    let secondary_asset_def = build_numeric_asset_definition(&secondary_asset_def_id, &ALICE_ID);

    let alice_primary_asset_id = AssetId::new(primary_asset_def_id.clone(), ALICE_ID.clone());
    let alice_secondary_asset_id = AssetId::new(secondary_asset_def_id.clone(), ALICE_ID.clone());
    let bob_primary_asset_id = AssetId::new(primary_asset_def_id, bob_id.clone());
    let alice_primary_asset = Asset::new(alice_primary_asset_id.clone(), Quantity::from(13_u32));
    let alice_secondary_asset = Asset::new(alice_secondary_asset_id, Quantity::from(7_u32));
    let bob_primary_asset = Asset::new(bob_primary_asset_id, Quantity::from(5_u32));

    let world = World::with_assets(
        [primary_domain, secondary_domain],
        [alice_account, bob_account],
        [primary_asset_def, secondary_asset_def],
        [
            alice_primary_asset,
            alice_secondary_asset,
            bob_primary_asset,
        ],
        [],
    );
    let state = test_state(world);
    let view = state.view();

    let mut predicate = PredicateJson::default();
    predicate.equals.push(EqualsCondition::new(
        "account",
        Value::String(ALICE_ID.to_string()),
    ));
    predicate.equals.push(EqualsCondition::new(
        "domain",
        Value::String(primary_domain_id.to_string()),
    ));
    let filter = predicate
        .into_compound::<Asset>()
        .expect("predicate is valid JSON");

    let assets: Vec<_> = ValidQuery::execute(FindAssets, filter, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].id(), &alice_primary_asset_id);
    assert_eq!(*assets[0].value(), Quantity::from(13_u32));
}

#[test]
fn transfer_removes_metadata_when_balance_zero() {
    let domain_id = wonderland_domain_id();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = build_account_in_domain(&ALICE_ID, &domain_id);
    let bob_account = build_account_in_domain(&BOB_ID, &domain_id);
    let asset_def_id = test_asset_definition_id(&domain_id, "rose");
    let asset_def = build_numeric_asset_definition(&asset_def_id, &ALICE_ID);
    let alice_asset_id = AssetId::new(asset_def_id, ALICE_ID.clone());
    let alice_asset = Asset::new(alice_asset_id.clone(), Quantity::from(1_u32));

    let world = World::with_assets(
        [domain],
        [alice_account, bob_account],
        [asset_def],
        [alice_asset],
        [],
    );
    let state = test_state(world);

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xB1);

    let key: Name = "tag".parse().expect("metadata key");
    let value = Json::from(norito::json!("seed"));
    SetAssetKeyValue::new(alice_asset_id.clone(), key, value)
        .execute(&ALICE_ID, &mut stx)
        .expect("set metadata");

    Transfer::asset_quantity(alice_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("transfer succeeds");

    assert!(stx.world.assets.get(&alice_asset_id).is_none());
    assert!(stx.world.asset_metadata.get(&alice_asset_id).is_none());
}

#[test]
fn full_balance_self_transfer_preserves_asset_metadata_and_indexes() {
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id parses");
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = build_account_in_domain(&ALICE_ID, &domain_id);
    let definition_id = AssetDefinitionId::new(
        domain_id,
        "rose".parse().expect("asset definition name parses"),
    );
    let definition = build_numeric_asset_definition(&definition_id, &ALICE_ID);
    let asset_id = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::one());
    let world = World::with_assets([domain], [alice_account], [definition], [asset], []);
    let state = test_state(world);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xB2);

    let key: Name = "tag".parse().expect("metadata key parses");
    SetAssetKeyValue::new(
        asset_id.clone(),
        key,
        Json::from(norito::json!("preserve-me")),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("set asset metadata");
    let metadata_before = stx
        .world
        .asset_metadata
        .get(&asset_id)
        .cloned()
        .expect("metadata exists before self-transfer");
    stx.world.internal_event_buf.clear();

    Transfer::asset_quantity(asset_id.clone(), Quantity::one(), ALICE_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("a full-balance self-transfer is an identity movement");

    assert_eq!(asset_balance_or_zero(&stx, &asset_id), Quantity::one());
    assert_eq!(
        stx.world.asset_metadata.get(&asset_id),
        Some(&metadata_before),
        "the identity transfer must not remove and recreate the asset"
    );
    assert!(
        stx.world
            .asset_definition_assets
            .get(&definition_id)
            .is_some_and(|assets| assets.contains(&asset_id))
    );
    assert!(
        stx.world
            .asset_definition_holders
            .get(&definition_id)
            .is_some_and(|holders| holders.contains(&ALICE_ID))
    );
    assert!(
        stx.world
            .asset_definition_nonzero_holders
            .get(&definition_id)
            .is_some_and(|holders| holders.contains(&ALICE_ID))
    );
    assert_eq!(
        stx.world.internal_event_buf.len(),
        3,
        "identity movement emits the canonical deltas and one paired transfer event"
    );
    assert!(stx.world.internal_event_buf.iter().any(|event| matches!(
        event.as_ref(),
        DataEvent::Domain(DomainEvent::Account(AccountEvent::Asset(
            AssetEvent::Transferred(transfer)
        ))) if transfer.source() == &asset_id
            && transfer.destination() == &asset_id
            && transfer.amount() == &Quantity::one()
    )));
}

#[test]
fn asset_transfer_controls_require_asset_owner_authority() {
    let (state, asset_definition_id, _) = build_asset_transfer_control_test_state(10);

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    let alice_alias = AccountAlias::new(
        "alice".parse().expect("account alias label"),
        Some(AccountAliasDomain::new(
            "wonderland".parse().expect("account alias domain"),
        )),
        DataSpaceId::UNIVERSAL,
    );
    seed_test_account_alias_binding(&mut stx, &ALICE_ID, &alice_alias);
    seed_test_account_alias_lease(&mut stx, &ALICE_ID, &alice_alias);

    let err = SetAssetTransferAvailability::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        0,
        AssetTransferAvailability::Enabled,
        AssetTransferAvailability::Disabled,
        Some("operator hold".to_owned()),
    )
    .execute(&BOB_ID, &mut stx)
    .expect_err("non-owner must be rejected");
    assert!(
        err.to_string().contains("owner is"),
        "unexpected error: {err}"
    );

    let metadata_key = asset_transfer_control_metadata_key();
    let account = stx
        .world
        .account(&ALICE_ID)
        .expect("controlled account exists");
    assert!(
        account.metadata().get(&metadata_key).is_none(),
        "rejected control instruction must not persist metadata"
    );
}

#[test]
fn genesis_has_inherent_transfer_control_authority() {
    let (state, asset_definition_id, _) = build_asset_transfer_control_test_state(10);

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();

    SetAssetTransferAvailability::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        0,
        AssetTransferAvailability::Enabled,
        AssetTransferAvailability::Disabled,
        Some("genesis policy".to_owned()),
    )
    .execute(&BOB_ID, &mut stx)
    .expect("genesis may establish initial availability independent of ownership");
    SetAssetHoldingLimit::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        Some(Quantity::from(5_000_u32)),
    )
    .execute(&BOB_ID, &mut stx)
    .expect("genesis may establish an initial holding limit independent of ownership");
    let record = load_asset_transfer_control_store(&stx, &ALICE_ID)
        .find(&asset_definition_id)
        .cloned()
        .expect("genesis availability persisted");
    assert_eq!(record.availability_revision, 1);
    assert_eq!(
        record.outgoing_availability,
        AssetTransferAvailability::Disabled
    );
    assert_eq!(record.holding_limit, Some(Quantity::from(5_000_u32)));
}

#[test]
fn delegated_controls_use_exact_availability_scoped_daily_and_exact_holding() {
    let domain_id = DomainId::try_new("currency", "sbp").expect("asset definition domain");
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let owner = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let delegate = Account::new(BOB_ID.clone()).build(&ALICE_ID);
    let hbl_sbp_id = iroha_test_samples::gen_account_in("hbl").0;
    let hbl_other_id = iroha_test_samples::gen_account_in("hbl_other").0;
    let ubl_sbp_id = iroha_test_samples::gen_account_in("ubl").0;
    let unlabeled_id = iroha_test_samples::gen_account_in("unlabeled").0;
    let hbl_sbp_alias = AccountAlias::new(
        "retail_hbl_sbp".parse().expect("alias label"),
        Some(AccountAliasDomain::new(
            "hbl".parse().expect("alias domain"),
        )),
        DataSpaceId::new(10),
    );
    let hbl_other_alias = AccountAlias::new(
        "retail_hbl_other".parse().expect("alias label"),
        Some(AccountAliasDomain::new(
            "hbl".parse().expect("alias domain"),
        )),
        DataSpaceId::new(11),
    );
    let ubl_sbp_alias = AccountAlias::new(
        "retail_ubl_sbp".parse().expect("alias label"),
        Some(AccountAliasDomain::new(
            "ubl".parse().expect("alias domain"),
        )),
        DataSpaceId::new(10),
    );
    let hbl_sbp = Account::new(hbl_sbp_id.clone()).build(&ALICE_ID);
    let hbl_other = Account::new(hbl_other_id.clone()).build(&ALICE_ID);
    let ubl_sbp = Account::new(ubl_sbp_id.clone()).build(&ALICE_ID);
    let unlabeled = Account::new(unlabeled_id.clone()).build(&ALICE_ID);
    let asset_definition_id =
        AssetDefinitionId::new(domain_id, "pkr".parse().expect("asset definition name"));
    let asset_definition = build_numeric_asset_definition(&asset_definition_id, &ALICE_ID);
    let account_domain = AccountAliasDomain::new("hbl".parse().expect("HBL domain"));
    let account_dataspace = DataSpaceId::new(10);
    let mut world = World::with_assets(
        [domain],
        [owner, delegate, hbl_sbp, hbl_other, ubl_sbp, unlabeled],
        [asset_definition],
        [],
        [],
    );
    world.account_permissions.insert(
        BOB_ID.clone(),
        BTreeSet::from([
            Permission::from(
                iroha_executor_data_model::permission::asset::CanSetAssetTransferAvailability {
                    account: hbl_sbp_id.clone(),
                    asset_definition: asset_definition_id.clone(),
                },
            ),
            Permission::from(
                iroha_executor_data_model::permission::asset::CanSetAssetTransferDailyLimit {
                    asset_definition: asset_definition_id.clone(),
                    account_domain,
                    account_dataspace,
                },
            ),
            Permission::from(
                iroha_executor_data_model::permission::asset::CanSetAssetHoldingLimit {
                    account: hbl_sbp_id.clone(),
                    asset_definition: asset_definition_id.clone(),
                },
            ),
        ]),
    );
    let state = test_state(world);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata::default(),
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::new(10),
            alias: "banking".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::new(11),
            alias: "alternate".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("transfer-control dataspace catalog");
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 86_400_000, 0);
    let mut block = state.block(header);
    block.nexus.dataspace_catalog = dataspace_catalog.clone();
    let mut stx = block.transaction();
    stx.nexus.dataspace_catalog = dataspace_catalog.clone();
    stx.world.dataspace_catalog = dataspace_catalog;
    seed_test_account_alias_binding(&mut stx, &hbl_sbp_id, &hbl_sbp_alias);
    seed_test_account_alias_binding(&mut stx, &hbl_other_id, &hbl_other_alias);
    seed_test_account_alias_binding(&mut stx, &ubl_sbp_id, &ubl_sbp_alias);
    seed_test_account_alias_lease(&mut stx, &hbl_sbp_id, &hbl_sbp_alias);
    seed_test_account_alias_lease(&mut stx, &hbl_other_id, &hbl_other_alias);
    seed_test_account_alias_lease(&mut stx, &ubl_sbp_id, &ubl_sbp_alias);

    SetAssetTransferAvailability::new(
        hbl_sbp_id.clone(),
        asset_definition_id.clone(),
        0,
        AssetTransferAvailability::Disabled,
        AssetTransferAvailability::Disabled,
        Some("exact FI scope".to_owned()),
    )
    .execute(&BOB_ID, &mut stx)
    .expect("exact HBL/SBP availability permission must execute");
    SetAssetTransferControl::new(
        hbl_sbp_id.clone(),
        asset_definition_id.clone(),
        vec![AssetTransferLimit {
            window: AssetTransferControlWindow::Day,
            cap_amount: Some(Quantity::from(100_u32)),
        }],
    )
    .execute(&BOB_ID, &mut stx)
    .expect("exact HBL/SBP daily-limit permission must execute");
    SetAssetHoldingLimit::new(
        hbl_sbp_id.clone(),
        asset_definition_id.clone(),
        Some(Quantity::from(1_000_u32)),
    )
    .execute(&BOB_ID, &mut stx)
    .expect("exact holding-limit permission must execute");
    let blacklist_error =
        SetAssetTransferBlacklist::new(hbl_sbp_id.clone(), asset_definition_id.clone(), true)
            .execute(&BOB_ID, &mut stx)
            .expect_err("holding-limit permission must not authorize blacklist changes");
    assert!(
        blacklist_error
            .to_string()
            .contains("required asset-owner transfer-control permission"),
        "unexpected blacklist authorization error: {blacklist_error}",
    );

    for (target, expected_error) in [
        (
            &hbl_other_id,
            "lacks the required account-domain-and-dataspace transfer-control permission",
        ),
        (
            &ubl_sbp_id,
            "lacks the required account-domain-and-dataspace transfer-control permission",
        ),
        (&unlabeled_id, "no canonical on-chain alias label"),
    ] {
        let availability_error = SetAssetTransferAvailability::new(
            target.clone(),
            asset_definition_id.clone(),
            0,
            AssetTransferAvailability::Disabled,
            AssetTransferAvailability::Disabled,
            Some("out of scope".to_owned()),
        )
        .execute(&BOB_ID, &mut stx)
        .expect_err("cross-scope availability update must be rejected");
        assert!(
            availability_error
                .to_string()
                .contains("lacks the required exact account-and-asset"),
            "unexpected availability error for {target}: {availability_error}",
        );
        let limit_error = SetAssetTransferControl::new(
            target.clone(),
            asset_definition_id.clone(),
            vec![AssetTransferLimit {
                window: AssetTransferControlWindow::Day,
                cap_amount: Some(Quantity::from(100_u32)),
            }],
        )
        .execute(&BOB_ID, &mut stx)
        .expect_err("cross-scope limit must be rejected");
        assert!(
            limit_error.to_string().contains(expected_error),
            "unexpected limit error for {target}: {limit_error}",
        );
        let holding_error = SetAssetHoldingLimit::new(
            target.clone(),
            asset_definition_id.clone(),
            Some(Quantity::from(1_000_u32)),
        )
        .execute(&BOB_ID, &mut stx)
        .expect_err("cross-account holding limit must be rejected");
        assert!(
            holding_error
                .to_string()
                .contains("lacks the required exact account-and-asset"),
            "unexpected holding-limit error for {target}: {holding_error}",
        );
    }

    let exact = load_asset_transfer_control_store(&stx, &hbl_sbp_id);
    let exact = exact
        .find(&asset_definition_id)
        .expect("exact-scope controls persisted");
    assert_eq!(
        exact.outgoing_availability,
        AssetTransferAvailability::Disabled
    );
    assert_eq!(exact.limits.len(), 1);
    assert_eq!(exact.holding_limit, Some(Quantity::from(1_000_u32)));
    let metadata_key = asset_transfer_control_metadata_key();
    for target in [&hbl_other_id, &ubl_sbp_id, &unlabeled_id] {
        assert!(
            stx.world
                .account(target)
                .expect("target account")
                .metadata()
                .get(&metadata_key)
                .is_none(),
            "rejected cross-scope operation must not mutate {target}",
        );
    }
}

#[test]
fn availability_is_revisioned_and_only_blocks_account_transfers_until_reopened() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xCB);

    SetAssetTransferAvailability::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        0,
        AssetTransferAvailability::Disabled,
        AssetTransferAvailability::Disabled,
        Some("compliance hold".to_owned()),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("availability close succeeds");

    let err = Transfer::asset_quantity(source_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("disabled outgoing transfer must be rejected");
    assert!(matches!(
        err,
        InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::OutgoingDisabled(_)
        )
    ));

    Mint::asset_quantity(2_u32, source_asset_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("mint is a supply operation, not an incoming transfer");
    Burn::asset_quantity(1_u32, source_asset_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("burn is a supply operation, not an outgoing transfer");
    assert_asset_balance(&stx, &source_asset_id, 11_u32);
    assert!(
        !stx.world.internal_event_buf.iter().any(|event| matches!(
            event.as_ref(),
            DataEvent::Domain(DomainEvent::Account(AccountEvent::Asset(
                AssetEvent::Transferred(_)
            )))
        )),
        "mint and burn must not emit the transfer-specific event"
    );

    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());
    Mint::asset_quantity(Quantity::one(), destination_asset_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("asset owner funds the incoming-transfer source");
    let incoming_err =
        Transfer::asset_quantity(destination_asset_id.clone(), 1_u32, ALICE_ID.clone())
            .execute(&BOB_ID, &mut stx)
            .expect_err("disabled incoming transfer must be rejected");
    assert!(matches!(
        incoming_err,
        InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::IncomingDisabled(_)
        )
    ));
    let stale = SetAssetTransferAvailability::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        0,
        AssetTransferAvailability::Enabled,
        AssetTransferAvailability::Enabled,
        Some("stale reopen".to_owned()),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("stale revision must fail");
    assert!(matches!(
        stale,
        InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::AvailabilityRevisionMismatch(_)
        )
    ));
    SetAssetTransferAvailability::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        1,
        AssetTransferAvailability::Enabled,
        AssetTransferAvailability::Enabled,
        Some("hold released".to_owned()),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("matching revision reopens both directions");
    Transfer::asset_quantity(source_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("outgoing transfer succeeds after reopen");
    assert_asset_balance(&stx, &source_asset_id, 10_u32);
    assert_asset_balance(&stx, &destination_asset_id, 2_u32);

    let store = load_asset_transfer_control_store(&stx, &ALICE_ID);
    let record = store
        .find(&asset_definition_id)
        .expect("reopened revisioned record remains stored");
    assert_eq!(record.availability_revision, 2);
    assert!(record.incoming_availability.is_enabled());
    assert!(record.outgoing_availability.is_enabled());
    assert!(!record.blacklisted);
    assert!(record.usages.is_empty());
}

#[test]
fn availability_reason_over_limit_is_rejected_without_persistence() {
    let (state, asset_definition_id, _) = build_asset_transfer_control_test_state(10);

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    let reason =
        "x".repeat(iroha_data_model::asset::ASSET_TRANSFER_AVAILABILITY_MAX_REASON_BYTES_V1 + 1);

    let error = SetAssetTransferAvailability::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        0,
        AssetTransferAvailability::Enabled,
        AssetTransferAvailability::Disabled,
        Some(reason),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("oversized persisted reason must be rejected");

    assert!(
        error.to_string().contains("maximum byte length"),
        "unexpected error: {error}"
    );
    let metadata_key = asset_transfer_control_metadata_key();
    let account = stx
        .world
        .account(&ALICE_ID)
        .expect("controlled account exists");
    assert!(
        account.metadata().get(&metadata_key).is_none(),
        "invalid reason must not persist transfer-control metadata"
    );
}

#[test]
fn transfer_rejects_when_account_is_blacklisted_for_asset() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();

    SetAssetTransferBlacklist::new(ALICE_ID.clone(), asset_definition_id.clone(), true)
        .execute(&ALICE_ID, &mut stx)
        .expect("blacklist succeeds");

    let err = Transfer::asset_quantity(source_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("blacklisted outbound transfer must be rejected");
    assert!(
        err.to_string().contains("blacklisted"),
        "unexpected error: {err}"
    );

    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());
    assert_asset_balance(&stx, &source_asset_id, 10_u32);
    assert_eq!(
        asset_balance_or_zero(&stx, &destination_asset_id),
        Quantity::zero()
    );

    let store = load_asset_transfer_control_store(&stx, &ALICE_ID);
    let record = store
        .find(&asset_definition_id)
        .expect("blacklist record stored");
    assert!(record.blacklisted);
    assert!(record.outgoing_availability.is_enabled());
    assert!(record.usages.is_empty());
}

#[test]
fn holding_limit_applies_to_transfer_and_mint_credit_paths() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);
    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xCA);

    SetAssetHoldingLimit::new(
        BOB_ID.clone(),
        asset_definition_id.clone(),
        Some(Quantity::from(5_u32)),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("asset owner sets destination holding limit");

    Transfer::asset_quantity(source_asset_id.clone(), 5_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("credit exactly at holding limit");
    let transfer_error = Transfer::asset_quantity(source_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("transfer above holding limit must fail");
    assert_holding_limit_exceeded(transfer_error);

    let mint_error = Mint::asset_quantity(1_u32, destination_asset_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("mint above holding limit must fail");
    assert_holding_limit_exceeded(mint_error);
    assert_asset_balance(&stx, &source_asset_id, 5_u32);
    assert_asset_balance(&stx, &destination_asset_id, 5_u32);
    let store = load_asset_transfer_control_store(&stx, &BOB_ID);
    assert_eq!(
        store
            .find(&asset_definition_id)
            .and_then(|record| record.holding_limit.as_ref()),
        Some(&Quantity::from(5_u32))
    );

    SetAssetHoldingLimit::new(
        BOB_ID.clone(),
        asset_definition_id.clone(),
        Some(Quantity::zero()),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("asset owner can close inbound credit while a balance remains");
    let closed_error = Transfer::asset_quantity(source_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("zero holding limit must reject further inbound credit");
    assert_holding_limit_exceeded(closed_error);
    assert_asset_balance(&stx, &destination_asset_id, 5_u32);
}

#[test]
fn exact_numeric_credit_precheck_enforces_holding_limit_without_mutation() {
    let (state, asset_definition_id, _) = build_asset_transfer_control_test_state(10);
    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();

    SetAssetHoldingLimit::new(
        BOB_ID.clone(),
        asset_definition_id.clone(),
        Some(Quantity::from(5_u32)),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("asset owner sets destination holding limit");

    let (resolved_id, candidate) = stx
        .world
        .precheck_numeric_asset_credit(&destination_asset_id, &Quantity::from(5_u32))
        .expect("credit exactly at the holding limit must precheck");
    assert_eq!(resolved_id, destination_asset_id);
    assert_eq!(candidate, Quantity::from(5_u32));
    assert!(
        stx.world.assets.get(&destination_asset_id).is_none(),
        "read-only credit precheck must not create a balance"
    );

    stx.world
        .deposit_numeric_asset_exact(&resolved_id, &Quantity::from(5_u32))
        .expect("checked exact credit at the holding limit must apply");
    let error = stx
        .world
        .precheck_numeric_asset_credit_exact(&resolved_id, &Quantity::one())
        .expect_err("exact credit above the holding limit must fail");
    assert_holding_limit_exceeded(error);
    assert_eq!(
        asset_balance_or_zero(&stx, &destination_asset_id),
        Quantity::from(5_u32),
        "rejected exact credit must leave the balance unchanged"
    );

    SetAssetHoldingLimit::new(
        BOB_ID.clone(),
        asset_definition_id,
        Some(Quantity::from(4_u32)),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("asset owner may lower the limit below the current balance");
    let error = stx
        .world
        .deposit_numeric_asset(&destination_asset_id, &Quantity::one())
        .expect_err("a balance already above its limit must reject further credit");
    assert_holding_limit_exceeded(error);
    assert_asset_balance(&stx, &destination_asset_id, 5_u32);
}

#[test]
fn duplicate_transfer_limit_windows_are_rejected() {
    let (state, asset_definition_id, _) = build_asset_transfer_control_test_state(10);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();

    let error = SetAssetTransferControl::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        vec![
            AssetTransferLimit {
                window: AssetTransferControlWindow::Day,
                cap_amount: Some(Quantity::from(5_u32)),
            },
            AssetTransferLimit {
                window: AssetTransferControlWindow::Day,
                cap_amount: Some(Quantity::from(10_u32)),
            },
        ],
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("duplicate windows must not be order-dependent");
    assert!(
        error
            .to_string()
            .contains("duplicate asset transfer limit window DAY"),
        "unexpected error: {error}"
    );
    let metadata_key = asset_transfer_control_metadata_key();
    assert!(
        stx.world
            .account(&ALICE_ID)
            .expect("controlled account exists")
            .metadata()
            .get(&metadata_key)
            .is_none(),
        "rejected duplicate windows must not create control metadata",
    );
}

#[test]
fn transfer_allows_exact_cap_and_preserves_usage_on_rejected_overage() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 86_400_000, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xB2);

    SetAssetTransferControl::new(
        ALICE_ID.clone(),
        asset_definition_id.clone(),
        vec![AssetTransferLimit {
            window: AssetTransferControlWindow::Day,
            cap_amount: Some(Quantity::from(5_u32)),
        }],
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("limit update succeeds");

    Transfer::asset_quantity(source_asset_id.clone(), 5_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("exact-cap transfer must succeed");

    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());
    assert_asset_balance(&stx, &source_asset_id, 5_u32);
    assert_asset_balance(&stx, &destination_asset_id, 5_u32);

    let store_after_success = load_asset_transfer_control_store(&stx, &ALICE_ID);
    let record_after_success = store_after_success
        .find(&asset_definition_id)
        .expect("limit record stored after successful transfer");
    assert_eq!(record_after_success.limits.len(), 1);
    assert_eq!(record_after_success.usages.len(), 1);
    let usage = &record_after_success.usages[0];
    assert_eq!(usage.window, AssetTransferControlWindow::Day);
    assert_eq!(usage.bucket_start_ms, 86_400_000);
    assert_eq!(usage.spent_amount, Quantity::from(5_u32));

    let err = Transfer::asset_quantity(source_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("over-cap transfer must be rejected");
    assert!(
        err.to_string().contains("cap exceeded"),
        "unexpected error: {err}"
    );

    assert_asset_balance(&stx, &source_asset_id, 5_u32);
    assert_asset_balance(&stx, &destination_asset_id, 5_u32);

    let store_after_rejection = load_asset_transfer_control_store(&stx, &ALICE_ID);
    let record_after_rejection = store_after_rejection
        .find(&asset_definition_id)
        .expect("limit record retained after rejected transfer");
    assert_eq!(record_after_rejection.usages.len(), 1);
    assert_eq!(
        record_after_rejection.usages[0].spent_amount,
        Quantity::from(5_u32)
    );
    assert_eq!(record_after_rejection.usages[0].bucket_start_ms, 86_400_000);
}

#[test]
fn transfer_rejects_configured_offline_escrow_source() {
    let domain_id = wonderland_domain_id();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = build_account_in_domain(&ALICE_ID, &domain_id);
    let bob_account = build_account_in_domain(&BOB_ID, &domain_id);
    let asset_def_id = test_asset_definition_id(&domain_id, "rose");
    let asset_def = build_numeric_asset_definition(&asset_def_id, &ALICE_ID);
    let alice_asset_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    let alice_asset = Asset::new(alice_asset_id.clone(), Quantity::from(10_u32));

    let world = World::with_assets(
        [domain],
        [alice_account, bob_account],
        [asset_def],
        [alice_asset],
        [],
    );
    let mut state = test_state(world);
    state
        .settlement
        .offline
        .escrow_accounts
        .insert(asset_def_id.clone(), ALICE_ID.clone());

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();

    let err = Transfer::asset_quantity(alice_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("generic transfer from escrow source must be rejected");
    assert!(
        err.to_string().contains("offline escrow account"),
        "unexpected error: {err}"
    );

    assert_asset_balance(&stx, &alice_asset_id, 10_u32);

    let destination_asset = AssetId::new(asset_def_id, BOB_ID.clone());
    assert!(
        stx.world.assets.get(&destination_asset).is_none(),
        "destination account must not be credited"
    );
}

#[test]
fn transfer_rejects_metadata_derived_offline_escrow_source() {
    let chain_id: iroha_data_model::ChainId = "testnet".parse().expect("chain id");
    let domain_id = wonderland_domain_id();
    let asset_def_id = test_asset_definition_id(&domain_id, "rose");
    let escrow_account = crate::smartcontracts::isi::domain::isi::offline_escrow_account_id(
        &chain_id,
        &asset_def_id,
    );
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let escrow_account_model = build_account_in_domain(&escrow_account, &domain_id);
    let bob_account = build_account_in_domain(&BOB_ID, &domain_id);
    let mut asset_def = build_numeric_asset_definition(&asset_def_id, &ALICE_ID);
    asset_def.metadata_mut().insert(
        iroha_data_model::offline::OFFLINE_ASSET_ENABLED_METADATA_KEY
            .parse()
            .expect("metadata key"),
        Json::from(norito::json!(true)),
    );
    let escrow_asset_id = AssetId::new(asset_def_id.clone(), escrow_account.clone());
    let escrow_asset = Asset::new(escrow_asset_id.clone(), Quantity::from(10_u32));
    let world = World::with_assets(
        [domain],
        [escrow_account_model, bob_account],
        [asset_def],
        [escrow_asset],
        [],
    );
    let kura = Kura::blank_kura_for_testing();
    let query_store = LiveQueryStore::start_test();
    let mut state = State::new_with_chain(world, kura, query_store, chain_id);
    state
        .settlement
        .offline
        .escrow_accounts
        .insert(asset_def_id.clone(), BOB_ID.clone());

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();

    let err = Transfer::asset_quantity(escrow_asset_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&escrow_account, &mut stx)
        .expect_err("metadata-derived escrow source must be rejected");
    assert!(
        err.to_string().contains("offline escrow account"),
        "unexpected error: {err}"
    );

    assert_asset_balance(&stx, &escrow_asset_id, 10_u32);

    let destination_asset = AssetId::new(asset_def_id, BOB_ID.clone());
    assert!(
        stx.world.assets.get(&destination_asset).is_none(),
        "destination account must not be credited"
    );
}

#[test]
fn find_assets_filters_by_definition_predicate() {
    let fixture = two_definition_asset_query_fixture();
    let view = fixture.state.view();

    let mut predicate = PredicateJson::default();
    predicate.equals.push(EqualsCondition::new(
        "definition",
        Value::String(fixture.rose_definition_id.to_string()),
    ));
    let filter = predicate
        .into_compound::<Asset>()
        .expect("predicate is valid JSON");

    let assets: Vec<_> = ValidQuery::execute(FindAssets, filter, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 2);
    assert!(
        assets
            .iter()
            .all(|asset| asset.id().definition() == &fixture.rose_definition_id)
    );
    let mut ids: Vec<_> = assets.into_iter().map(|asset| asset.id().clone()).collect();
    ids.sort();
    let mut expected = vec![
        AssetId::new(fixture.rose_definition_id.clone(), ALICE_ID.clone()),
        AssetId::new(fixture.rose_definition_id, fixture.bob_id),
    ];
    expected.sort();
    assert_eq!(ids, expected);
}

#[test]
fn find_assets_filters_by_id_definition_alias_predicate() {
    let fixture = two_definition_asset_query_fixture();
    let view = fixture.state.view();

    let predicate = CompoundPredicate::<Asset>::build(|p| {
        p.equals("id.definition", fixture.rose_definition_id.clone())
    });
    let assets: Vec<_> = ValidQuery::execute(FindAssets, predicate, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 2);
    assert!(
        assets
            .iter()
            .all(|asset| asset.id().definition() == &fixture.rose_definition_id)
    );
}

#[test]
fn find_assets_filters_by_domain_predicate() {
    let fixture = two_domain_asset_query_fixture();
    let view = fixture.state.view();

    let mut predicate = PredicateJson::default();
    predicate.equals.push(EqualsCondition::new(
        "domain",
        Value::String(fixture.wonderland_id.to_string()),
    ));
    let filter = predicate
        .into_compound::<Asset>()
        .expect("predicate is valid JSON");

    let assets: Vec<_> = ValidQuery::execute(FindAssets, filter, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 2);
    for asset in &assets {
        assert_eq!(asset.id().definition().domain(), &fixture.wonderland_id);
    }
    let mut ids: Vec<_> = assets.into_iter().map(|asset| asset.id().clone()).collect();
    ids.sort();
    let mut expected = vec![
        AssetId::new(fixture.rose_definition_id.clone(), ALICE_ID.clone()),
        AssetId::new(fixture.rose_definition_id.clone(), fixture.bob_id.clone()),
    ];
    expected.sort();
    assert_eq!(ids, expected);
}

#[test]
fn find_assets_filters_by_definition_domain_alias_predicate() {
    let fixture = two_domain_asset_query_fixture();
    let view = fixture.state.view();

    let predicate =
        CompoundPredicate::<Asset>::build(|p| p.equals("definition.domain", "wonderland"));
    let assets: Vec<_> = ValidQuery::execute(FindAssets, predicate, &view)
        .expect("query execution succeeds")
        .collect();

    assert_eq!(assets.len(), 2);
    assert!(
        assets
            .iter()
            .all(|asset| asset.id().definition().domain() == &fixture.wonderland_id)
    );
}

#[test]
fn nominal_asset_mutation_boundaries_reject_negative_values_and_underflow() {
    let (state, asset_definition_id, source_asset_id) = build_asset_transfer_control_test_state(10);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0x91);
    let negative = Numeric::new(-1_i32, 0);
    let destination_asset_id = AssetId::new(asset_definition_id.clone(), BOB_ID.clone());

    assert!(
        Quantity::try_from_numeric(negative).is_err(),
        "negative signed values must not cross the nominal asset boundary"
    );
    assert!(stx.world.assets.get(&destination_asset_id).is_none());

    let err = stx
        .world
        .decrease_asset_total_amount(&asset_definition_id, &Quantity::one())
        .expect_err("quantity subtraction must not create a negative total");
    assert!(matches!(
        err,
        InstructionExecutionError::Math(MathError::NotEnoughQuantity)
    ));

    assert_asset_balance(&stx, &source_asset_id, 10_u32);
    assert!(stx.world.assets.get(&destination_asset_id).is_none());
    assert_eq!(
        stx.world
            .asset_definition(&asset_definition_id)
            .expect("asset definition")
            .total_quantity(),
        &Quantity::zero()
    );
}

#[test]
fn asset_insert_and_totals_reject_values_outside_numeric_spec() {
    let domain_id = DomainId::try_new("integer_assets", "universal").expect("domain id");
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = build_account_in_domain(&ALICE_ID, &domain_id);
    let definition_id = AssetDefinitionId::new(domain_id, "coin".parse().expect("asset name"));
    let definition = AssetDefinition::new(
        definition_id.clone(),
        iroha_primitives::numeric::NumericSpec::integer(),
    )
    .with_name("coin".to_owned())
    .build(&ALICE_ID);
    let world = World::with([domain], [alice_account], [definition]);
    let state = test_state(world);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    let asset_id = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    let fractional_quantity: Quantity = "0.1".parse().expect("non-negative fractional quantity");

    let err = stx
        .world
        .asset_or_insert_exact(&asset_id, fractional_quantity.clone())
        .expect_err("fractional default must violate integer asset spec");
    assert!(matches!(
        err,
        InstructionExecutionError::Evaluate(InstructionEvaluationError::Type(
            TypeError::AssetNumericSpec(_)
        ))
    ));
    let err = stx
        .world
        .increase_asset_total_amount(&definition_id, &fractional_quantity)
        .expect_err("fractional total delta must violate integer asset spec");
    assert!(matches!(
        err,
        InstructionExecutionError::Evaluate(InstructionEvaluationError::Type(
            TypeError::AssetNumericSpec(_)
        ))
    ));
    assert!(stx.world.assets.get(&asset_id).is_none());
    assert_eq!(
        stx.world
            .asset_definition(&definition_id)
            .expect("asset definition must remain present")
            .total_quantity(),
        &Quantity::zero(),
        "rejected out-of-spec values must not mutate aggregate supply"
    );
}

#[test]
fn mint_restricted_asset_uses_current_dataspace_bucket() {
    let (state, asset_def_id) = asset_scope_test_state(
        "rose",
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        false,
    );

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    let dsid = DataSpaceId::new(7);
    set_test_dataspace(&mut stx, dsid);

    let mint_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    Mint::asset_quantity(5_u32, mint_id)
        .execute(&ALICE_ID, &mut stx)
        .expect("mint must succeed in dataspace context");

    let scoped_id = AssetId::with_scope(
        asset_def_id.clone(),
        ALICE_ID.clone(),
        iroha_data_model::asset::AssetBalanceScope::Dataspace(dsid),
    );
    assert!(
        stx.world.assets.get(&scoped_id).is_some(),
        "restricted asset must be stored under dataspace scope"
    );
    assert!(
        stx.world
            .assets
            .get(&AssetId::new(asset_def_id, ALICE_ID.clone()))
            .is_none(),
        "global bucket must stay empty for restricted assets"
    );
}

#[test]
fn mint_restricted_asset_honors_explicit_dataspace_bucket_from_universal_route() {
    let (state, asset_def_id) = asset_scope_test_state(
        "rose",
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        false,
    );

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);

    let dsid = DataSpaceId::new(7);
    let scoped_id = AssetId::with_scope(
        asset_def_id.clone(),
        ALICE_ID.clone(),
        iroha_data_model::asset::AssetBalanceScope::Dataspace(dsid),
    );
    Mint::asset_quantity(5_u32, scoped_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("explicit dataspace scope must be honored from the universal route");

    assert!(
        stx.world.assets.get(&scoped_id).is_some(),
        "restricted asset must be stored under the requested dataspace scope"
    );
    assert!(
        stx.world
            .assets
            .get(&AssetId::with_scope(
                asset_def_id.clone(),
                ALICE_ID.clone(),
                iroha_data_model::asset::AssetBalanceScope::Dataspace(DataSpaceId::UNIVERSAL),
            ))
            .is_none(),
        "universal dataspace bucket must not be used for explicit private scope"
    );
}

#[test]
fn mint_restricted_asset_rejects_explicit_dataspace_bucket_mismatch() {
    let (state, asset_def_id) = asset_scope_test_state(
        "rose",
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        false,
    );

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::new(8));

    let scoped_id = AssetId::with_scope(
        asset_def_id,
        ALICE_ID.clone(),
        iroha_data_model::asset::AssetBalanceScope::Dataspace(DataSpaceId::new(7)),
    );
    let err = Mint::asset_quantity(5_u32, scoped_id)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("private routes must reject explicit foreign dataspace scopes");

    assert_invariant_violation_contains(err, "cannot move across dataspaces");
}

#[test]
fn mint_global_asset_rejects_non_authoritative_dataspace_route() {
    let (state, asset_def_id) = asset_scope_test_state(
        "xor",
        iroha_data_model::asset::AssetBalancePolicy::Global,
        false,
    );

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    let private_dataspace = DataSpaceId::new(7);
    set_test_dataspace(&mut stx, private_dataspace);

    let mint_id = AssetId::new(asset_def_id, ALICE_ID.clone());
    let err = Mint::asset_quantity(5_u32, mint_id)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("global asset writes must use the authoritative route");

    assert_invariant_violation_contains(err, "authoritative dataspace");
}

#[derive(Clone, Copy)]
enum GlobalScopedAssetOperation {
    Mint,
    Burn,
    Transfer,
}

#[track_caller]
fn assert_global_explicit_dataspace_scope_rejected(operation: GlobalScopedAssetOperation) {
    let include_bob = matches!(operation, GlobalScopedAssetOperation::Transfer);
    let (state, definition_id) = asset_scope_test_state(
        "xor",
        iroha_data_model::asset::AssetBalancePolicy::Global,
        include_bob,
    );
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);
    let scoped_id = asset_id_in_dataspace(&definition_id, &ALICE_ID, Some(DataSpaceId::new(7)));

    let err = match operation {
        GlobalScopedAssetOperation::Mint => {
            Mint::asset_quantity(5_u32, scoped_id).execute(&ALICE_ID, &mut stx)
        }
        GlobalScopedAssetOperation::Burn => {
            Burn::asset_quantity(5_u32, scoped_id).execute(&ALICE_ID, &mut stx)
        }
        GlobalScopedAssetOperation::Transfer => {
            Transfer::asset_quantity(scoped_id, 1_u32, BOB_ID.clone()).execute(&ALICE_ID, &mut stx)
        }
    }
    .expect_err("global assets must reject explicit dataspace-scoped ids");
    assert_invariant_violation_contains(
        err,
        "global assets cannot be addressed with dataspace scope",
    );
}

#[test]
fn mint_global_asset_rejects_explicit_dataspace_scope_on_universal_route() {
    assert_global_explicit_dataspace_scope_rejected(GlobalScopedAssetOperation::Mint);
}

#[test]
fn burn_global_asset_rejects_explicit_dataspace_scope_on_universal_route() {
    assert_global_explicit_dataspace_scope_rejected(GlobalScopedAssetOperation::Burn);
}

#[test]
fn transfer_global_asset_rejects_explicit_dataspace_scope_on_universal_route() {
    assert_global_explicit_dataspace_scope_rejected(GlobalScopedAssetOperation::Transfer);
}
