//! Private-root ownership of local names, roles, grants and the parameter allowlist.

use super::*;
use crate::{
    query::store::LiveQueryStore,
    state::{State, World},
    sumeragi::lanes::routing::{GLOBAL_LANE, RoutingInputs, test_support},
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    Registrable,
    account::Account,
    alias_setup::{
        AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasDataSpaceIntentV1,
        AliasDomainIntentV1, AliasIntentV1, AliasLeaseAcquisitionV1, AliasQuoteGuardV1,
        ResolvedAccountAliasV1, ResolvedDataSpaceV1, ResolvedDomainV1,
    },
    block::BlockHeader,
    isi::{Grant, Log, Register, Revoke, private_dataspace::RegisterPrivateDataspace},
    nexus::{DataSpaceMetadata, LaneConfig},
    role::Role,
    sumeragi_lanes::SumeragiLaneState,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_executor_data_model::permission::{
    peer::CanManagePeers, query::CanReadAllLedgerData, role::CanManageRoles,
};
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use std::borrow::Cow;

const ALIAS: &str = "privapp";

fn root() -> DataSpaceId {
    crate::sns::dataspace_id_for_sns_alias(ALIAS).unwrap()
}

fn foreign() -> DataSpaceId {
    DataSpaceId::new(17)
}

fn scope() -> SumeragiRootScope {
    SumeragiRootScope::Dataspace {
        parent_network_id: iroha_data_model::NetworkId::from_genesis_hash(
            HashOf::from_untyped_unchecked(Hash::new(b"private root apps parent")),
        ),
        dataspace_id: root(),
    }
}

fn catalog() -> DataSpaceCatalog {
    DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: root(),
        alias: ALIAS.into(),
        description: None,
        fault_tolerance: 1,
    }])
    .unwrap()
}

fn lanes() -> LaneCatalog {
    LaneCatalog::new(
        1_u32.try_into().unwrap(),
        vec![LaneConfig {
            dataspace_id: root(),
            alias: ALIAS.into(),
            ..LaneConfig::default()
        }],
    )
    .unwrap()
}

fn nexus() -> Nexus {
    let mut nexus = Nexus {
        lane_catalog: lanes(),
        dataspace_catalog: catalog(),
        ..Nexus::default()
    };
    nexus.routing_policy.default_dataspace = root();
    nexus
}

fn state_with(scope: SumeragiRootScope) -> State {
    let world = World::with(
        [],
        [
            Account::new(ALICE_ID.clone()).build(&ALICE_ID),
            Account::new(BOB_ID.clone()).build(&ALICE_ID),
        ],
        [],
    );
    let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        test_support::metadata(scope),
        world.sccp_committee_generations.allocation_budget(),
    )
    .expect("valid fixture parameters");
    parameters.commit();
    State::new_with_nexus_for_testing(world, nexus(), LiveQueryStore::start_test())
}

fn header() -> BlockHeader {
    BlockHeader::new(2_u64.try_into().unwrap(), None, None, 1_000, 0)
}

fn domain(name: &str, dataspace: &str) -> DomainId {
    DomainId::try_new(name, dataspace).unwrap()
}

fn guard() -> AliasQuoteGuardV1 {
    AliasQuoteGuardV1 {
        expected_policy_version: 1,
        expected_payment_asset: AssetDefinitionId::derive_from_components(
            domain("app", ALIAS),
            "gas".parse().unwrap(),
        ),
        max_amount: 1_u32.into(),
        valid_until_ms: u64::MAX,
    }
}

fn ensure(intent: AliasIntentV1) -> InstructionBox {
    EnsureAlias::new(intent, AliasLeaseAcquisitionV1::new(1, None), guard()).into()
}

fn domain_intent(name: &str, dataspace: &str, id: DataSpaceId) -> AliasIntentV1 {
    AliasIntentV1::Domain(AliasDomainIntentV1 {
        domain: ResolvedDomainV1::new(domain(name, dataspace), id),
        owner: ALICE_ID.clone(),
    })
}

fn account_alias_intent(literal: &str, id: DataSpaceId) -> AliasIntentV1 {
    AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
        alias: ResolvedAccountAliasV1::new(literal.parse().unwrap(), id),
        target_account: BOB_ID.clone(),
        provision: AccountProvisionV1::Existing,
        role: AccountAliasRoleV1::Primary,
    })
}

fn renew(target: AliasTargetV1) -> InstructionBox {
    RenewAliasLease::new(target, 1, 2, guard()).into()
}

fn fee_parameter() -> InstructionBox {
    let policy = RootFeePolicy {
        fee_asset_id: guard().expected_payment_asset,
        base_fee: 1_u32.into(),
        per_byte_fee: iroha_primitives::numeric::Quantity::zero(),
        per_instruction_fee: 1_u32.into(),
        per_gas_unit_fee: 1_u32.into(),
        ..iroha_config::parameters::defaults::nexus::fees::genesis_policy()
    };
    SetParameter::new(Parameter::Custom(policy.into_custom_parameter().unwrap())).into()
}

fn restricted_read(dataspace: DataSpaceId) -> Permission {
    CanReadRestrictedDataspace { dataspace }.into()
}

fn register_account_in(dataspace: &str) -> Permission {
    CanRegisterAccount {
        domain: domain("pob", dataspace),
    }
    .into()
}

fn ownership<W: WorldReadOnly>(world: &W, instruction: &InstructionBox) -> Option<bool> {
    private_root_instruction_ownership(&**instruction, root(), &catalog(), world, 1_000).unwrap()
}

fn accepted(instructions: Vec<InstructionBox>) -> AcceptedTransaction<'static> {
    let mut builder = TransactionBuilder::new(
        crate::queue::queue_test_network_id(),
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions);
    builder.set_creation_time(core::time::Duration::from_millis(1));
    AcceptedTransaction::new_unchecked(Cow::Owned(builder.sign(ALICE_KEYPAIR.private_key())))
}

#[test]
fn own_alias_leases_and_fee_policy_are_local_while_parent_names_stay_foreign() {
    let state = state_with(scope());
    let view = state.view();
    let world = view.world();
    let local: [InstructionBox; 6] = [
        ensure(domain_intent("pob", ALIAS, root())),
        ensure(account_alias_intent("api@pob.privapp", root())),
        ensure(account_alias_intent("treasury@privapp", root())),
        renew(domain_intent("pob", ALIAS, root()).target()),
        renew(account_alias_intent("api@pob.privapp", root()).target()),
        fee_parameter(),
    ];
    for instruction in &local {
        assert_eq!(ownership(world, instruction), Some(true), "{instruction:?}");
        let target = private_root_instruction_execution_target(
            &**instruction,
            root(),
            &catalog(),
            world,
            1_000,
        )
        .unwrap();
        assert_eq!(target.dataspace, Some(root()));
        assert!(!target.global);
    }
    let own_name = AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
        dataspace: ResolvedDataSpaceV1::new(ALIAS.parse().unwrap(), root()),
        owner: ALICE_ID.clone(),
    });
    let foreign_control: [InstructionBox; 6] = [
        // The data space name itself belongs to the parent registry.
        ensure(own_name.clone()),
        renew(own_name.target()),
        // A foreign or parent namespace, even when spelled with this root's text.
        ensure(domain_intent("pob", "universal", DataSpaceId::UNIVERSAL)),
        ensure(domain_intent("pob", ALIAS, foreign())),
        ensure(account_alias_intent("api@pob.other", foreign())),
        // Consensus metadata is never a local parameter.
        SetParameter::new(test_support::metadata(scope())).into(),
    ];
    for instruction in &foreign_control {
        assert_eq!(
            ownership(world, instruction),
            Some(false),
            "{instruction:?}"
        );
        let target = private_root_instruction_execution_target(
            &**instruction,
            root(),
            &catalog(),
            world,
            1_000,
        )
        .unwrap();
        assert!(target.global, "{instruction:?}");
    }
    let unrelated: InstructionBox = Log::new(iroha_data_model::Level::INFO, "x".into()).into();
    assert_eq!(ownership(world, &unrelated), None);
}

#[test]
fn accounts_roles_and_grants_are_local_only_with_reviewed_root_scoped_permissions() {
    let state = state_with(scope());
    let mut block = state.block(header());
    let mut tx = block.transaction();
    let local_role: RoleId = "fi_operator".parse().unwrap();
    let wide_role: RoleId = "peer_admin".parse().unwrap();
    for (id, permission) in [
        (local_role.clone(), register_account_in(ALIAS)),
        (wide_role.clone(), CanManagePeers.into()),
    ] {
        tx.world.roles.insert(
            id.clone(),
            Role {
                id,
                permissions: std::collections::BTreeSet::from([permission]),
                permission_epochs: BTreeMap::new(),
            },
        );
    }
    let local_permissions = [
        restricted_read(root()),
        register_account_in(ALIAS),
        Permission::from(CanManageRoles),
        // A private root's whole ledger is its own World.
        Permission::from(CanReadAllLedgerData),
        CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(domain("pob", ALIAS)),
        }
        .into(),
        CanResolveAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(root()),
        }
        .into(),
        CanDelegateAccountAliasResolution {
            scope: AccountAliasPermissionScope::Domain(domain("pob", ALIAS)),
        }
        .into(),
        CanReadAccountData {
            account: BOB_ID.clone(),
        }
        .into(),
    ];
    let mut role = Role::new("fi_admin".parse().unwrap(), ALICE_ID.clone());
    for permission in &local_permissions {
        role = role.add_permission(permission.clone());
        for instruction in [
            InstructionBox::from(Grant::account_permission(
                permission.clone(),
                BOB_ID.clone(),
            )),
            Revoke::account_permission(permission.clone(), BOB_ID.clone()).into(),
            Grant::role_permission(permission.clone(), local_role.clone()).into(),
            Revoke::role_permission(permission.clone(), local_role.clone()).into(),
        ] {
            assert_eq!(
                ownership(&tx.world, &instruction),
                Some(true),
                "{instruction:?}"
            );
        }
    }
    let local: [InstructionBox; 4] = [
        Register::account(Account::new(BOB_ID.clone())).into(),
        Register::role(role).into(),
        Grant::account_role(local_role.clone(), BOB_ID.clone()).into(),
        Revoke::account_role(local_role, BOB_ID.clone()).into(),
    ];
    for instruction in &local {
        assert_eq!(
            ownership(&tx.world, instruction),
            Some(true),
            "{instruction:?}"
        );
    }
    let mut extra: norito::json::Value = restricted_read(root()).payload().try_into_any().unwrap();
    extra
        .as_object_mut()
        .unwrap()
        .insert("extra".into(), norito::json::Value::Bool(true));
    let foreign_permissions = [
        restricted_read(foreign()),
        restricted_read(DataSpaceId::UNIVERSAL),
        register_account_in("universal"),
        CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(foreign()),
        }
        .into(),
        // An unknown field can never hide inside a reviewed scope.
        Permission::new(
            "CanReadRestrictedDataspace".into(),
            Json::try_new(extra).unwrap(),
        ),
        Permission::new("CanManageRoles".into(), "{}".parse::<Json>().unwrap()),
        Permission::new(
            "CanReadAllLedgerData".into(),
            "{\"dataspace\":17}".parse::<Json>().unwrap(),
        ),
        // An account outside this root's World.
        CanReadAccountData {
            account: AccountId::new(
                iroha_crypto::KeyPair::from_seed(vec![9; 32], iroha_crypto::Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            ),
        }
        .into(),
    ];
    for permission in &foreign_permissions {
        for instruction in [
            InstructionBox::from(Grant::account_permission(
                permission.clone(),
                BOB_ID.clone(),
            )),
            Revoke::account_permission(permission.clone(), BOB_ID.clone()).into(),
            Grant::role_permission(permission.clone(), "fi_operator".parse().unwrap()).into(),
            Register::role(
                Role::new("escalation".parse().unwrap(), ALICE_ID.clone())
                    .add_permission(register_account_in(ALIAS))
                    .add_permission(permission.clone()),
            )
            .into(),
        ] {
            assert_eq!(
                ownership(&tx.world, &instruction),
                Some(false),
                "{instruction:?}"
            );
        }
    }
    // Roles never wrap an unreviewed capability, and missing roles are not local: both keep
    // the ordinary route, which gives a role no reviewed private-root scope owner.
    let escalation: [InstructionBox; 4] = [
        Register::role(
            Role::new("escalation".parse().unwrap(), ALICE_ID.clone())
                .add_permission(register_account_in(ALIAS))
                .add_permission(CanManagePeers),
        )
        .into(),
        Grant::account_role(wide_role.clone(), BOB_ID.clone()).into(),
        Revoke::account_role(wide_role, BOB_ID.clone()).into(),
        Grant::account_role("missing".parse().unwrap(), BOB_ID.clone()).into(),
    ];
    for instruction in &escalation {
        assert_eq!(ownership(&tx.world, instruction), None, "{instruction:?}");
        let target = private_root_instruction_execution_target(
            &**instruction,
            root(),
            &catalog(),
            &tx.world,
            0,
        )
        .unwrap();
        assert_eq!(target.dataspace, None, "{instruction:?}");
        assert!(!target.global, "{instruction:?}");
    }
    // Unreviewed direct grants keep their ordinary native route (here: no scope owner).
    let unreviewed: InstructionBox =
        Grant::account_permission(CanManagePeers, BOB_ID.clone()).into();
    assert_eq!(ownership(&tx.world, &unreviewed), None);
    let target =
        private_root_instruction_execution_target(&*unreviewed, root(), &catalog(), &tx.world, 0)
            .unwrap();
    assert_eq!(target.dataspace, None);
    // A labeled account keeps its alias-owned route.
    let mut labeled = Account::new(BOB_ID.clone());
    labeled.label = Some(AccountAlias::from_literal("api@pob.privapp", &catalog()).unwrap());
    let labeled: InstructionBox = Register::account(labeled).into();
    assert_eq!(ownership(&tx.world, &labeled), None);
}

#[test]
fn reviewed_permission_decode_refusal_remains_a_deferral() {
    let state = state_with(scope());
    let view = state.view();
    let instruction: InstructionBox =
        Grant::account_permission(restricted_read(root()), BOB_ID.clone()).into();
    let result = norito::core::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
        || private_root_instruction_ownership(&*instruction, root(), &catalog(), view.world(), 0),
    );
    assert!(matches!(result, Err(RoutingResolveError::Deferred(_))));
    assert_eq!(ownership(view.world(), &instruction), Some(true));
}

#[test]
fn local_control_transactions_route_to_the_root_and_mixed_foreign_work_does_not() {
    let state = state_with(scope());
    let view = state.view();
    let world = view.world();
    let local = |instructions: Vec<InstructionBox>| {
        private_root_local_control_transaction(
            &accepted(instructions),
            root(),
            &catalog(),
            world,
            1_000,
        )
        .unwrap()
    };
    assert!(local(vec![ensure(domain_intent("pob", ALIAS, root()))]));
    assert!(local(vec![
        ensure(domain_intent("pob", ALIAS, root())),
        ensure(account_alias_intent("api@pob.privapp", root())),
        Register::account(Account::new(BOB_ID.clone())).into(),
        Grant::account_permission(restricted_read(root()), BOB_ID.clone()).into(),
    ]));
    assert!(local(vec![fee_parameter()]));
    // Role and permission control owned by the root is local control on its own, without a
    // batched alias lease or parameter.
    for control in [
        InstructionBox::from(Grant::account_permission(
            CanReadAllLedgerData,
            BOB_ID.clone(),
        )),
        Revoke::account_permission(CanReadAllLedgerData, BOB_ID.clone()).into(),
        Grant::account_permission(restricted_read(root()), BOB_ID.clone()).into(),
        Revoke::account_permission(restricted_read(root()), BOB_ID.clone()).into(),
        Register::role(
            Role::new("ledger_reader".parse().unwrap(), ALICE_ID.clone())
                .add_permission(CanReadAllLedgerData)
                .add_permission(restricted_read(root())),
        )
        .into(),
    ] {
        assert!(local(vec![control.clone()]), "{control:?}");
        assert!(
            local(vec![
                control,
                Register::account(Account::new(BOB_ID.clone())).into(),
            ]),
            "ordinary root work may accompany local control"
        );
    }
    // Ordinary work has its ordinary route; it is not local control.
    assert!(!local(vec![
        Register::account(Account::new(BOB_ID.clone())).into()
    ]));
    // Unreviewed control is never local control by itself; foreign control never is.
    assert!(!local(vec![
        Grant::account_permission(CanManagePeers, BOB_ID.clone()).into()
    ]));
    assert!(!local(vec![
        Grant::account_permission(restricted_read(foreign()), BOB_ID.clone()).into()
    ]));
    assert!(!local(vec![
        Grant::account_permission(CanReadAllLedgerData, BOB_ID.clone()).into(),
        Grant::account_permission(restricted_read(foreign()), BOB_ID.clone()).into(),
    ]));
    // What was local control before role and permission control joined it still is, including
    // an unreviewed grant riding along (execution refuses that grant on its own).
    assert!(local(vec![
        ensure(domain_intent("pob", ALIAS, root())),
        Grant::account_permission(CanManagePeers, BOB_ID.clone()).into(),
    ]));
    for mixed in [
        vec![
            ensure(domain_intent("pob", ALIAS, root())),
            ensure(domain_intent("pob", "universal", DataSpaceId::UNIVERSAL)),
        ],
        vec![
            fee_parameter(),
            SetParameter::new(test_support::metadata(scope())).into(),
        ],
        vec![
            ensure(domain_intent("pob", ALIAS, root())),
            RegisterPrivateDataspace {
                alias: "child".into(),
                expected_ownership_generation: 0,
                registration: vec![],
            }
            .into(),
        ],
        vec![
            ensure(domain_intent("pob", ALIAS, root())),
            Grant::account_permission(restricted_read(foreign()), BOB_ID.clone()).into(),
        ],
    ] {
        assert!(!local(mixed));
    }
}

#[test]
fn physical_and_lane_routes_admit_local_control_only_on_its_private_root() {
    let instructions = vec![
        ensure(domain_intent("pob", ALIAS, root())),
        ensure(account_alias_intent("api@pob.privapp", root())),
    ];
    let tx = accepted(instructions.clone());
    let private = state_with(scope());
    let view = private.view();
    let plan = evaluate_policy_plan_with_nexus_and_world_at(&nexus(), &tx, view.world(), 1_000)
        .expect("private-root local control has its own physical route");
    assert_eq!(
        plan.coordinator_route(),
        RoutingDecision::new(LaneId::new(0), root())
    );
    let stateless = ConfigLaneRouter::new(nexus().routing_policy.clone(), catalog(), lanes());
    assert_eq!(
        stateless.try_route_plan_without_state(&tx).unwrap(),
        None,
        "a catalog without a universal lane needs the committed root scope"
    );
    let dataspaces = catalog();
    let lane_state = SumeragiLaneState::default();
    let inputs = RoutingInputs {
        root_scope: Some(scope()),
        policy: None,
        lanes: &lane_state,
        dataspaces: &dataspaces,
        world: view.world(),
        ledger_time_ms: 1_000,
    };
    assert_eq!(inputs.route(&tx, 2).unwrap(), Some(GLOBAL_LANE));
    assert_eq!(
        inputs.route(&accepted(vec![fee_parameter()]), 2).unwrap(),
        Some(GLOBAL_LANE)
    );
    for refused in [
        vec![ensure(domain_intent(
            "pob",
            "universal",
            DataSpaceId::UNIVERSAL,
        ))],
        vec![SetParameter::new(test_support::metadata(scope())).into()],
        vec![ensure(AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
            dataspace: ResolvedDataSpaceV1::new(ALIAS.parse().unwrap(), root()),
            owner: ALICE_ID.clone(),
        }))],
    ] {
        let refused = accepted(refused);
        assert_eq!(inputs.route(&refused, 2).unwrap(), None);
        assert!(
            evaluate_policy_plan_with_nexus_and_world_at(&nexus(), &refused, view.world(), 1_000)
                .is_err()
        );
    }
    // The same transaction on a Global root keeps its universal control route.
    let global = state_with(SumeragiRootScope::Global);
    let global_view = global.view();
    assert!(
        private_root_local_control_plan(
            &lanes(),
            &catalog(),
            &tx,
            global_view.world(),
            Some(1_000)
        )
        .unwrap()
        .is_none()
    );
    let global_inputs = RoutingInputs {
        root_scope: Some(SumeragiRootScope::Global),
        policy: None,
        lanes: &lane_state,
        dataspaces: &dataspaces,
        world: global_view.world(),
        ledger_time_ms: 1_000,
    };
    assert_eq!(global_inputs.route(&tx, 2).unwrap(), Some(GLOBAL_LANE));
    assert!(
        !control_requires_root_scope(&tx, &LaneCatalog::default()),
        "a universal lane keeps stateless universal control routing"
    );
    assert!(control_requires_root_scope(&tx, &lanes()));
}

#[test]
fn role_and_permission_control_takes_its_private_root_route_without_a_batched_alias() {
    let private = state_with(scope());
    let view = private.view();
    let stateless = ConfigLaneRouter::new(nexus().routing_policy.clone(), catalog(), lanes());
    let dataspaces = catalog();
    let lane_state = SumeragiLaneState::default();
    let inputs = RoutingInputs {
        root_scope: Some(scope()),
        policy: None,
        lanes: &lane_state,
        dataspaces: &dataspaces,
        world: view.world(),
        ledger_time_ms: 1_000,
    };
    let control: [InstructionBox; 4] = [
        Grant::account_permission(CanReadAllLedgerData, BOB_ID.clone()).into(),
        Revoke::account_permission(CanReadAllLedgerData, BOB_ID.clone()).into(),
        Grant::account_permission(restricted_read(root()), BOB_ID.clone()).into(),
        Register::role(
            Role::new("ledger_reader".parse().unwrap(), ALICE_ID.clone())
                .add_permission(CanReadAllLedgerData),
        )
        .into(),
    ];
    for instruction in control {
        let tx = accepted(vec![instruction.clone()]);
        let plan =
            private_root_local_control_plan(&lanes(), &catalog(), &tx, view.world(), Some(1_000))
                .unwrap()
                .unwrap_or_else(|| panic!("{instruction:?} is the root's own control"));
        assert_eq!(
            plan.coordinator_route(),
            RoutingDecision::new(LaneId::new(0), root())
        );
        assert_eq!(
            evaluate_policy_plan_with_nexus_and_world_at(&nexus(), &tx, view.world(), 1_000)
                .unwrap()
                .coordinator_route(),
            RoutingDecision::new(LaneId::new(0), root())
        );
        assert_eq!(
            stateless.try_route_plan_without_state(&tx).unwrap(),
            None,
            "a catalog without a universal lane needs the committed root scope"
        );
        assert_eq!(
            stateless
                .try_route_plan_with_state(&tx, &private)
                .unwrap()
                .coordinator_route(),
            RoutingDecision::new(LaneId::new(0), root())
        );
        assert_eq!(inputs.route(&tx, 2).unwrap(), Some(GLOBAL_LANE));
    }
    // Unreviewed control keeps its ordinary route: the reviewed projection does not take it.
    let unreviewed = accepted(vec![
        Grant::account_permission(CanManagePeers, BOB_ID.clone()).into(),
    ]);
    assert!(
        private_root_local_control_plan(
            &lanes(),
            &catalog(),
            &unreviewed,
            view.world(),
            Some(1_000)
        )
        .unwrap()
        .is_none()
    );
    // The Global root keeps its ordinary routes for the same transactions.
    let global = state_with(SumeragiRootScope::Global);
    let global_view = global.view();
    let grant = accepted(vec![
        Grant::account_permission(CanReadAllLedgerData, BOB_ID.clone()).into(),
    ]);
    assert!(
        private_root_local_control_plan(
            &lanes(),
            &catalog(),
            &grant,
            global_view.world(),
            Some(1_000)
        )
        .unwrap()
        .is_none()
    );
    // Nodes with a universal lane keep stateless routing of role and permission control.
    assert!(!control_requires_root_scope(
        &grant,
        &LaneCatalog::default()
    ));
    assert!(control_requires_root_scope(&grant, &lanes()));
    assert!(!control_requires_root_scope(
        &accepted(vec![Register::account(Account::new(BOB_ID.clone())).into()]),
        &lanes()
    ));
}
