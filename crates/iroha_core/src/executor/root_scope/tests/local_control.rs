//! A committed private root owns its names, roles, root-scoped grants and fee policy.
//!
//! Scope admission comes from the reviewed private-root projection; authority still comes from
//! the root's own permissions and from the active owner of the root's data space name.

use super::*;
use crate::state::WorldReadOnly as _;
use iroha_data_model::{
    account::{AccountAddress, AccountId},
    alias_setup::{
        AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasDataSpaceIntentV1,
        AliasDomainIntentV1, AliasIntentV1, AliasLeaseAcquisitionV1, AliasQuoteGuardV1,
        AliasTargetV1, ResolvedAccountAliasV1, ResolvedDataSpaceV1, ResolvedDomainV1,
    },
    asset::{
        Asset, AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId,
    },
    block::consensus::RootFeePolicy,
    domain::Domain,
    isi::{
        Grant, Register, Revoke, Unregister,
        alias_setup::{EnsureAlias, RenewAliasLease},
    },
    parameter::Parameter,
    permission::Permission,
    role::{Role, RoleId},
    sns::{NameControllerV1, NameRecordV1},
};
use iroha_executor_data_model::permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    domain::CanRegisterDomain,
    peer::CanManagePeers,
    query::{
        CanReadAccountData, CanReadAllLedgerData, CanReadCertifiedOriginals,
        CanReadRestrictedDataspace, CanReadStateRow,
    },
    role::CanManageRoles,
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::BOB_ID;
use mv::storage::StorageReadOnly as _;
use norito::codec::Encode as _;

const ALIAS: &str = "privapp";

fn account(seed: u8) -> AccountId {
    AccountId::new(
        iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

/// An account with no alias anywhere, as a CBSI retail or service key starts out.
fn carol() -> AccountId {
    account(0xC4)
}

/// Lease steward: owner of the genesis domain, so it collects namespace fees.
fn treasury() -> AccountId {
    account(0x7E)
}

fn app() -> DomainId {
    DomainId::try_new("app", ALIAS).unwrap()
}

fn gas() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(app(), "gas".parse().unwrap())
}

fn fee_policy(base_fee: u32) -> RootFeePolicy {
    RootFeePolicy {
        fee_asset_id: gas(),
        fee_sink_account_id: treasury(),
        sponsor_vault_custody_account_id: treasury(),
        base_fee: base_fee.into(),
        per_byte_fee: Quantity::zero(),
        per_instruction_fee: 1_u32.into(),
        per_gas_unit_fee: 1_u32.into(),
        ..iroha_config::parameters::defaults::nexus::fees::genesis_policy()
    }
}

fn set_fee_policy(policy: RootFeePolicy) -> InstructionBox {
    SetParameter::new(Parameter::Custom(policy.into_custom_parameter().unwrap())).into()
}

fn root_scope_of(ds: DataSpaceId, private: bool) -> SumeragiRootScope {
    if private {
        SumeragiRootScope::Dataspace {
            parent_network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                Hash::new(b"private root apps parent"),
            )),
            dataspace_id: ds,
        }
    } else {
        SumeragiRootScope::Global
    }
}

/// The committed shape a private root's signed genesis leaves behind: its own data space name
/// owned by ALICE without expiry, namespace policies paid in the root's restricted fee asset,
/// the root's fee policy and funded restricted balances.
fn root_state(private: bool) -> (State, DataSpaceId) {
    let ds = crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap();
    let mut definition = AssetDefinition::numeric(
        gas(),
        "gas",
        AssetBalancePolicy::DataspaceRestricted,
        Some(app()),
    )
    .build(&ALICE_ID);
    definition.total_quantity = Quantity::from(4_000_u32);
    let accounts = [ALICE_ID.clone(), BOB_ID.clone(), carol(), treasury()];
    let mut world = World::with_assets(
        [
            Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&treasury()),
            Domain::new(app()).build(&ALICE_ID),
        ],
        accounts
            .iter()
            .map(|id| Account::new(id.clone()).build(&ALICE_ID))
            .collect::<Vec<_>>(),
        [definition],
        accounts
            .iter()
            .map(|id| {
                Asset::new(
                    AssetId::with_scope(gas(), id.clone(), AssetBalanceScope::Dataspace(ds)),
                    Quantity::from(1_000_u32),
                )
            })
            .collect::<Vec<_>>(),
        [],
    );
    let target = AliasTargetV1::Dataspace(ResolvedDataSpaceV1::new(ALIAS.parse().unwrap(), ds));
    let selector = crate::alias_setup::selector_for_resolved_alias_target(&target).unwrap();
    let record = NameRecordV1::new(
        selector.clone(),
        ALICE_ID.clone(),
        vec![NameControllerV1::account(
            &AccountAddress::from_account_id(&ALICE_ID).unwrap(),
        )],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        crate::alias_setup::alias_registration_metadata(&target).unwrap(),
    );
    world
        .smart_contract_state_mut_for_testing()
        .insert(crate::sns::record_storage_key(&selector), record.encode());
    crate::sns::seed_default_namespace_policies_for_payment_asset(&mut world, &gas().to_string());
    let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
    for parameter in [
        test_support::metadata(root_scope_of(ds, private)),
        Parameter::Custom(fee_policy(1).into_custom_parameter().unwrap()),
    ] {
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            parameter,
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
    }
    parameters.commit();
    let mut nexus = iroha_config::parameters::actual::Nexus {
        dataspace_catalog: DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: ds,
                alias: ALIAS.into(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .unwrap(),
        ..Default::default()
    };
    nexus.configured_dataspace_catalog = nexus.dataspace_catalog.clone();
    if private {
        // A private root's sole lane-zero geometry routes its own data space by default.
        nexus.lane_catalog = iroha_data_model::nexus::LaneCatalog::new(
            1_u32.try_into().unwrap(),
            vec![iroha_data_model::nexus::LaneConfig {
                dataspace_id: ds,
                alias: ALIAS.into(),
                visibility: iroha_data_model::nexus::LaneVisibility::Restricted,
                ..iroha_data_model::nexus::LaneConfig::default()
            }],
        )
        .unwrap();
        nexus.configured_lane_catalog = nexus.lane_catalog.clone();
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.routing_policy.default_dataspace = ds;
        nexus.fees.fee_asset_id = gas();
    }
    (
        State::new_with_nexus_for_testing(world, nexus, LiveQueryStore::start_test()),
        ds,
    )
}

fn guard() -> AliasQuoteGuardV1 {
    AliasQuoteGuardV1 {
        expected_policy_version: 1,
        expected_payment_asset: gas(),
        max_amount: 1_u32.into(),
        valid_until_ms: u64::MAX,
    }
}

fn domain_intent(name: &str, owner: AccountId, ds: DataSpaceId) -> AliasIntentV1 {
    AliasIntentV1::Domain(AliasDomainIntentV1 {
        domain: ResolvedDomainV1::new(DomainId::try_new(name, ALIAS).unwrap(), ds),
        owner,
    })
}

fn account_alias_intent(literal: &str, target: AccountId, ds: DataSpaceId) -> AliasIntentV1 {
    additional_alias_intent(literal, target, ds, AccountAliasRoleV1::Primary)
}

fn additional_alias_intent(
    literal: &str,
    target: AccountId,
    ds: DataSpaceId,
    role: AccountAliasRoleV1,
) -> AliasIntentV1 {
    AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
        alias: ResolvedAccountAliasV1::new(literal.parse().unwrap(), ds),
        target_account: target,
        provision: AccountProvisionV1::Existing,
        role,
    })
}

fn creation(
    world: &impl crate::state::WorldReadOnly,
    account: &AccountId,
    intent: &AliasIntentV1,
) -> Option<bool> {
    private_root_alias_creation_authority(world, account, intent, 0).unwrap()
}

fn ensure(intent: AliasIntentV1) -> InstructionBox {
    EnsureAlias::new(intent, AliasLeaseAcquisitionV1::new(1, None), guard()).into()
}

fn balance(tx: &StateTransaction<'_, '_>, owner: &AccountId, ds: DataSpaceId) -> Quantity {
    tx.world
        .assets()
        .get(&AssetId::with_scope(
            gas(),
            owner.clone(),
            AssetBalanceScope::Dataspace(ds),
        ))
        .map(|value| value.as_ref().clone())
        .unwrap_or_else(Quantity::zero)
}

fn run(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
) -> Result<(), ValidationFail> {
    Executor::Initial.execute_instruction(tx, authority, instruction)
}

#[test]
fn private_namespace_is_created_bound_renewed_and_paid_inside_the_root() {
    let (state, ds) = root_state(true);
    let mut block = state.block(header(2));
    // Lease payments are asset movements: the direct fixture retains one producer invocation
    // and its call hash, as a signed transaction does.
    let mut tx =
        block.transaction_for_fastpq_testing(Hash::new(b"private root namespace lease payments"));
    bind_scope(&mut tx, ds);
    let before = balance(&tx, &treasury(), ds);
    // The root owner provisions an FI domain owned by the FI administrator (BOB).
    run(
        &mut tx,
        &ALICE_ID,
        &ensure(domain_intent("pob", BOB_ID.clone(), ds)),
    )
    .unwrap();
    let pob = DomainId::try_new("pob", ALIAS).unwrap();
    assert_eq!(tx.world.domain(&pob).unwrap().owned_by(), &*BOB_ID);
    assert!(
        crate::executor::authority_has_permission(
            &tx.world,
            &BOB_ID,
            &CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(pob.clone()),
            }
            .into(),
        )
        .unwrap()
    );
    // The FI binds a retail alias to an alias-less account and pays in the root's own currency.
    let bob_before = balance(&tx, &BOB_ID, ds);
    let retail = account_alias_intent("api@pob.privapp", carol(), ds);
    run(&mut tx, &BOB_ID, &ensure(retail.clone())).unwrap();
    let AliasIntentV1::AccountAlias(retail_intent) = &retail else {
        unreachable!()
    };
    assert_eq!(
        tx.world
            .account_aliases()
            .get(&retail_intent.alias.account_alias()),
        Some(&carol())
    );
    assert!(balance(&tx, &BOB_ID, ds) < bob_before);
    assert!(balance(&tx, &treasury(), ds) > before);
    // The domain owner renews the lease before it lapses.
    let target = domain_intent("pob", BOB_ID.clone(), ds).target();
    let selector = crate::alias_setup::selector_for_resolved_alias_target(&target).unwrap();
    let now = tx.block_unix_timestamp_ms();
    let current = crate::sns::get_name_record_by_selector(&tx.world, &selector, now)
        .unwrap()
        .expires_at_ms;
    let renewed = current + iroha_data_model::alias_setup::ALIAS_LEASE_YEAR_MS;
    run(
        &mut tx,
        &BOB_ID,
        &RenewAliasLease::new(target.clone(), current, renewed, guard()).into(),
    )
    .unwrap();
    assert_eq!(
        crate::sns::get_name_record_by_selector(&tx.world, &selector, now)
            .unwrap()
            .expires_at_ms,
        renewed
    );
    // Paying for a name is not namespace authority inside a private root.
    let carol_before = balance(&tx, &carol(), ds);
    let error = run(
        &mut tx,
        &carol(),
        &ensure(domain_intent("squat", carol(), ds)),
    )
    .unwrap_err();
    // Instruction failures keep their cause in the structured error, not its display.
    assert!(
        format!("{error:?}").contains("alias.setup.authority_forbidden"),
        "{error:?}"
    );
    let error = run(
        &mut tx,
        &carol(),
        &ensure(additional_alias_intent(
            "me@pob.privapp",
            carol(),
            ds,
            AccountAliasRoleV1::Additional,
        )),
    )
    .unwrap_err();
    // Instruction failures keep their cause in the structured error, not its display.
    assert!(
        format!("{error:?}").contains("alias.setup.authority_forbidden"),
        "{error:?}"
    );
    assert_eq!(balance(&tx, &carol(), ds), carol_before);
    // The root owner delegates domain creation; the delegate cannot pass it on.
    run(
        &mut tx,
        &ALICE_ID,
        &Grant::account_permission(CanRegisterDomain, carol()).into(),
    )
    .unwrap();
    run(
        &mut tx,
        &carol(),
        &ensure(domain_intent("carol", carol(), ds)),
    )
    .unwrap();
    assert!(
        run(
            &mut tx,
            &carol(),
            &Grant::account_permission(CanRegisterDomain, BOB_ID.clone()).into(),
        )
        .is_err()
    );
    // Data space names and foreign namespaces stay outside the root.
    let own_name = AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
        dataspace: ResolvedDataSpaceV1::new(ALIAS.parse().unwrap(), ds),
        owner: ALICE_ID.clone(),
    });
    for foreign in [
        ensure(own_name.clone()),
        RenewAliasLease::new(own_name.target(), u64::MAX, u64::MAX, guard()).into(),
        ensure(domain_intent("pob", ALICE_ID.clone(), DataSpaceId::new(17))),
    ] {
        let error = run(&mut tx, &ALICE_ID, &foreign).unwrap_err();
        assert!(error.to_string().contains("global-control"), "{error}");
    }
}

#[test]
fn root_owner_governs_roles_and_root_scoped_capabilities_without_holder_redelegation() {
    let (state, ds) = root_state(true);
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    let read: Permission = CanReadRestrictedDataspace { dataspace: ds }.into();
    let fi_admin: RoleId = "fi_admin".parse().unwrap();
    // No genesis CanManageRoles grant is needed: the root owner manages roles.
    run(
        &mut tx,
        &ALICE_ID,
        &Register::role(
            Role::new(fi_admin.clone(), ALICE_ID.clone())
                .add_permission(read.clone())
                .add_permission(CanManageRoles),
        )
        .into(),
    )
    .unwrap();
    run(
        &mut tx,
        &ALICE_ID,
        &Grant::account_role(fi_admin.clone(), BOB_ID.clone()).into(),
    )
    .unwrap();
    // The FI administrator manages its own roles with capabilities it can delegate.
    let teller: RoleId = "pob_teller".parse().unwrap();
    run(
        &mut tx,
        &BOB_ID,
        &Register::role(Role::new(teller.clone(), BOB_ID.clone()).add_permission(
            CanReadAccountData {
                account: BOB_ID.clone(),
            },
        ))
        .into(),
    )
    .unwrap();
    // ...but cannot re-issue root-scoped reads, directly or wrapped in a role.
    let error = run(
        &mut tx,
        &BOB_ID,
        &Grant::account_permission(read.clone(), carol()).into(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("cannot grant"), "{error}");
    let error = run(
        &mut tx,
        &BOB_ID,
        &Register::role(
            Role::new("relay".parse().unwrap(), BOB_ID.clone()).add_permission(read.clone()),
        )
        .into(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Can't seed role"), "{error}");
    // The root owner grants and revokes restricted reads for an alias-less account.
    run(
        &mut tx,
        &ALICE_ID,
        &Grant::account_permission(read.clone(), carol()).into(),
    )
    .unwrap();
    assert!(crate::executor::authority_has_permission(&tx.world, &carol(), &read).unwrap());
    run(
        &mut tx,
        &ALICE_ID,
        &Revoke::account_permission(read.clone(), carol()).into(),
    )
    .unwrap();
    assert!(!crate::executor::authority_has_permission(&tx.world, &carol(), &read).unwrap());
    // Foreign reads and wrapped peer control never reach authorization.
    for (instruction, refusal) in [
        (
            InstructionBox::from(Grant::account_permission(
                CanReadRestrictedDataspace {
                    dataspace: DataSpaceId::new(17),
                },
                carol(),
            )),
            "global-control",
        ),
        (
            Register::role(
                Role::new("peer_admin".parse().unwrap(), ALICE_ID.clone())
                    .add_permission(CanManagePeers),
            )
            .into(),
            "reviewed private-root scope owner",
        ),
    ] {
        let error = run(&mut tx, &ALICE_ID, &instruction).unwrap_err();
        assert!(error.to_string().contains(refusal), "{error}");
    }
    // A key without root authority cannot manage roles at all.
    let error = run(
        &mut tx,
        &carol(),
        &Register::role(Role::new("empty".parse().unwrap(), carol())).into(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Can't register role"), "{error}");
    run(&mut tx, &ALICE_ID, &Unregister::role(teller).into()).unwrap();
}

#[test]
fn root_owner_changes_only_the_allow_listed_fee_policy() {
    let (state, ds) = root_state(true);
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    run(&mut tx, &ALICE_ID, &set_fee_policy(fee_policy(2))).unwrap();
    assert_eq!(tx.world.parameters().root_fees(), Some(&fee_policy(2)));
    let error = run(&mut tx, &BOB_ID, &set_fee_policy(fee_policy(3))).unwrap_err();
    assert!(error.to_string().contains("CanSetParameters"), "{error}");
    // Parameter publication still enforces positive private rates and fixed custody.
    assert!(run(&mut tx, &ALICE_ID, &set_fee_policy(fee_policy(0))).is_err());
    let mut other_currency = fee_policy(2);
    other_currency.fee_asset_id =
        AssetDefinitionId::derive_from_components(app(), "other".parse().unwrap());
    assert!(run(&mut tx, &ALICE_ID, &set_fee_policy(other_currency)).is_err());
    assert_eq!(tx.world.parameters().root_fees(), Some(&fee_policy(2)));
    let error = run(
        &mut tx,
        &ALICE_ID,
        &SetParameter::new(test_support::metadata(SumeragiRootScope::Global)).into(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("global-control"), "{error}");
}

#[test]
fn global_root_keeps_genesis_only_role_read_and_parameter_authority() {
    let (state, _) = root_state(false);
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let ds = crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap();
    // The same data space name owner has no root-wide authority on the Global root.
    for instruction in [
        InstructionBox::from(Register::role(
            Role::new("fi_admin".parse().unwrap(), ALICE_ID.clone()).add_permission(CanManageRoles),
        )),
        Register::role(Role::new("empty".parse().unwrap(), ALICE_ID.clone())).into(),
        Grant::account_permission(CanReadRestrictedDataspace { dataspace: ds }, carol()).into(),
        Grant::account_permission(CanRegisterDomain, carol()).into(),
        Grant::account_permission(CanReadAllLedgerData, carol()).into(),
        Revoke::account_permission(CanReadAllLedgerData, carol()).into(),
        set_fee_policy(fee_policy(2)),
    ] {
        assert!(
            run(&mut tx, &ALICE_ID, &instruction).is_err(),
            "{instruction:?}"
        );
    }
    assert!(
        private_root_alias_creation_authority(
            &tx.world,
            &carol(),
            &domain_intent("squat", carol(), ds),
            0
        )
        .unwrap()
        .is_none(),
        "the Global root keeps public owner-or-manager registration"
    );
    assert!(!is_private_root_owner(&tx.world, &ALICE_ID, 0).unwrap());
    // Ledger-wide reads stay genesis-only on the Global root, for grants and revocations.
    let all: Permission = CanReadAllLedgerData.into();
    assert!(!crate::executor::initial_permission_delegation_allowed(&tx, &ALICE_ID, &all).unwrap());
    assert!(!crate::executor::initial_permission_revocation_allowed(&tx, &ALICE_ID, &all).unwrap());
}

#[test]
fn private_alias_creation_authority_is_the_root_owner_or_exact_namespace_authority() {
    let (state, ds) = root_state(true);
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    assert!(is_private_root_owner(&tx.world, &ALICE_ID, 0).unwrap());
    assert!(!is_private_root_owner(&tx.world, &BOB_ID, 0).unwrap());
    let domain = domain_intent("pob", BOB_ID.clone(), ds);
    let alias = account_alias_intent("api@pob.privapp", BOB_ID.clone(), ds);
    let own_name = AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
        dataspace: ResolvedDataSpaceV1::new(ALIAS.parse().unwrap(), ds),
        owner: ALICE_ID.clone(),
    });
    assert_eq!(creation(&tx.world, &ALICE_ID, &domain), Some(true));
    assert_eq!(creation(&tx.world, &ALICE_ID, &alias), Some(true));
    assert_eq!(creation(&tx.world, &ALICE_ID, &own_name), Some(false));
    // Owning the requested resource is not enough.
    assert_eq!(creation(&tx.world, &BOB_ID, &domain), Some(false));
    assert_eq!(creation(&tx.world, &BOB_ID, &alias), Some(false));
    let mut grant = |permission: Permission| {
        let mut permissions = tx
            .world
            .account_permissions
            .get(&*BOB_ID)
            .cloned()
            .unwrap_or_default();
        permissions.insert(permission);
        tx.world
            .account_permissions
            .insert(BOB_ID.clone(), permissions);
    };
    grant(CanRegisterDomain.into());
    grant(
        CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(DomainId::try_new("pob", ALIAS).unwrap()),
        }
        .into(),
    );
    assert_eq!(creation(&tx.world, &BOB_ID, &domain), Some(true));
    assert_eq!(creation(&tx.world, &BOB_ID, &alias), Some(true));
    // Domain authority does not reach another domain's aliases.
    assert_eq!(
        creation(
            &tx.world,
            &BOB_ID,
            &account_alias_intent("api@other.privapp", BOB_ID.clone(), ds)
        ),
        Some(false)
    );
}

#[test]
fn root_owner_delegates_ledger_wide_reads_that_holders_cannot_pass_on() {
    let (state, ds) = root_state(true);
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    let all: Permission = CanReadAllLedgerData.into();
    let holds = |tx: &StateTransaction<'_, '_>, account: &AccountId| {
        crate::executor::authority_has_permission(&tx.world, account, &all).unwrap()
    };
    // The root owner gives a service key ledger-wide reads of its own root directly...
    run(
        &mut tx,
        &ALICE_ID,
        &Grant::account_permission(all.clone(), carol()).into(),
    )
    .unwrap();
    assert!(holds(&tx, &carol()));
    // ...and through a role it governs.
    let reader: RoleId = "ledger_reader".parse().unwrap();
    run(
        &mut tx,
        &ALICE_ID,
        &Register::role(Role::new(reader.clone(), ALICE_ID.clone()).add_permission(all.clone()))
            .into(),
    )
    .unwrap();
    run(
        &mut tx,
        &ALICE_ID,
        &Grant::account_role(reader.clone(), BOB_ID.clone()).into(),
    )
    .unwrap();
    assert!(holds(&tx, &BOB_ID));
    // Holders cannot pass the capability on or take it away, directly or through the role.
    for (authority, instruction) in [
        (
            carol(),
            InstructionBox::from(Grant::account_permission(all.clone(), treasury())),
        ),
        (
            BOB_ID.clone(),
            Grant::account_role(reader.clone(), treasury()).into(),
        ),
        (
            BOB_ID.clone(),
            Revoke::account_permission(all.clone(), carol()).into(),
        ),
    ] {
        let error = run(&mut tx, &authority, &instruction).unwrap_err();
        assert!(error.to_string().contains("cannot grant"), "{error}");
    }
    assert!(!holds(&tx, &treasury()));
    // Capabilities rooted in ledger-wide reads gain no private-root scope owner, even for the
    // root owner or a holder.
    let rooted: [Permission; 2] = [
        CanReadCertifiedOriginals.into(),
        CanReadStateRow {
            table: "accounts".into(),
            key_hex: String::new(),
        }
        .into(),
    ];
    for (authority, permission) in [ALICE_ID.clone(), carol()]
        .into_iter()
        .flat_map(|authority| {
            rooted
                .clone()
                .map(|permission| (authority.clone(), permission))
        })
    {
        let error = run(
            &mut tx,
            &authority,
            &Grant::account_permission(permission, treasury()).into(),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("reviewed private-root scope owner"),
            "{error}"
        );
    }
    // A scoped spelling of the parameterless token is never the root's own capability.
    let error = run(
        &mut tx,
        &ALICE_ID,
        &Grant::account_permission(
            Permission::new(
                "CanReadAllLedgerData".into(),
                "{\"dataspace\":17}"
                    .parse::<iroha_primitives::json::Json>()
                    .unwrap(),
            ),
            treasury(),
        )
        .into(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("global-control"), "{error}");
    // The owner revokes what it delegated.
    run(
        &mut tx,
        &ALICE_ID,
        &Revoke::account_permission(all.clone(), carol()).into(),
    )
    .unwrap();
    assert!(!holds(&tx, &carol()));
    run(
        &mut tx,
        &ALICE_ID,
        &Revoke::account_role(reader, BOB_ID.clone()).into(),
    )
    .unwrap();
    assert!(!holds(&tx, &BOB_ID));
    assert!(crate::executor::initial_permission_delegation_allowed(&tx, &ALICE_ID, &all).unwrap());
    assert!(!crate::executor::initial_permission_delegation_allowed(&tx, &BOB_ID, &all).unwrap());
}

/// An owner-signed role or permission transaction, as a wallet submits it alone.
fn owner_control(
    instructions: impl IntoIterator<Item = InstructionBox>,
) -> iroha_data_model::transaction::SignedTransaction {
    let mut builder = iroha_data_model::transaction::TransactionBuilder::new(
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"private root apps child",
        ))),
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(core::time::Duration::from_millis(1_000));
    builder
        .with_instructions(instructions)
        .sign(iroha_test_samples::ALICE_KEYPAIR.private_key())
}

#[test]
fn aliased_role_and_permission_control_routes_and_pays_at_its_private_root() {
    let (state, ds) = root_state(true);
    let reader: RoleId = "ledger_reader".parse().unwrap();
    let mut block = state.block(header(2));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"aliased private root control"));
    bind_scope(&mut tx, ds);
    // Additional root aliases resolve the ordinary account-scope route of both the holder and
    // the owner to the universal data space, which this root does not have.
    run(
        &mut tx,
        &ALICE_ID,
        &ensure(domain_intent("pob", ALICE_ID.clone(), ds)),
    )
    .unwrap();
    for (literal, account) in [
        ("ops@pob.privapp", carol()),
        ("admin@pob.privapp", ALICE_ID.clone()),
    ] {
        run(
            &mut tx,
            &ALICE_ID,
            &ensure(additional_alias_intent(
                literal,
                account,
                ds,
                AccountAliasRoleV1::Additional,
            )),
        )
        .unwrap();
    }
    run(
        &mut tx,
        &ALICE_ID,
        &Register::role(
            Role::new(reader.clone(), ALICE_ID.clone()).add_permission(CanReadAllLedgerData),
        )
        .into(),
    )
    .unwrap();
    // Torii's quote and queue admission route through the configured router: a catalog without
    // a universal lane defers role and permission control to the committed root scope, whose
    // evaluation is below. The fee quote then uses that route's data space.
    let router = crate::queue::ConfigLaneRouter::new(
        tx.nexus.routing_policy.clone(),
        tx.nexus.dataspace_catalog.clone(),
        tx.nexus.lane_catalog.clone(),
    );
    let now = 1_000;
    let root_route =
        crate::queue::RoutingDecision::new(iroha_model_base::topology::LaneId::new(0), ds);
    let read: Permission = CanReadRestrictedDataspace { dataspace: ds }.into();
    for instruction in [
        InstructionBox::from(Grant::account_permission(CanReadAllLedgerData, carol())),
        Revoke::account_permission(CanReadAllLedgerData, carol()).into(),
        Grant::account_permission(read.clone(), carol()).into(),
        Grant::account_role(reader.clone(), carol()).into(),
        Revoke::account_role(reader.clone(), carol()).into(),
        Register::role(
            Role::new("auditor".parse().unwrap(), ALICE_ID.clone()).add_permission(read.clone()),
        )
        .into(),
    ] {
        let signed = owner_control([instruction.clone()]);
        let payload = signed.payload();
        assert_eq!(
            crate::queue::LaneRouter::try_route_plan_without_state(&router, payload).unwrap(),
            None,
            "{instruction:?}"
        );
        let plan = crate::queue::evaluate_policy_plan_with_nexus_and_world_at(
            &tx.nexus, payload, &tx.world, now,
        )
        .unwrap_or_else(|error| panic!("{instruction:?} routes at its root: {error:?}"));
        assert_eq!(plan.coordinator_route(), root_route, "{instruction:?}");
        // The quote charges the root's own fee policy in its restricted fee asset.
        let quote = crate::executor::quote_nexus_fee_admission_draft(
            &tx.world,
            &tx.nexus,
            &tx.pipeline,
            &tx.zk.gas,
            payload,
            now,
            None,
            3,
            Some(plan.coordinator_route().dataspace_id),
        )
        .unwrap_or_else(|error| panic!("{instruction:?} is quoted at its root: {error:?}"));
        assert!(
            quote
                .quote
                .charges
                .iter()
                .any(|charge| charge.asset_definition_id == gas() && !charge.max_bound.is_zero()),
            "{instruction:?}"
        );
    }
    // Control without a reviewed root scope owner still has no route of its own here.
    let unreviewed = owner_control([Grant::account_permission(CanManagePeers, carol()).into()]);
    assert!(
        crate::queue::evaluate_policy_plan_with_nexus_and_world_at(
            &tx.nexus,
            unreviewed.payload(),
            &tx.world,
            now
        )
        .is_err()
    );
}
