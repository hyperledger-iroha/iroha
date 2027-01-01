//! Account reads bind physical routing to authenticated root scope, never account labels.

use super::*;
use http_body_util::BodyExt;
use iroha_core::state::World;
use iroha_data_model::{
    Account, Registrable,
    block::consensus::SumeragiRootScope,
    nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneVisibility},
    parameter::{Parameter, custom::CustomParameter, system::consensus_metadata},
};

use crate::test_utils::bind_fixture_root;

fn private_app() -> (SharedAppState, AccountId, AccountId, DataSpaceId) {
    let owner = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let stranger = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let dataspace = DataSpaceId::new(u64::MAX);
    let mut world = World::with(
        [],
        [
            Account::new(owner.clone()).build(&owner),
            Account::new(stranger.clone()).build(&owner),
        ],
        [],
    );
    bind_fixture_root(
        &mut world,
        SumeragiRootScope::Dataspace {
            parent_network_id: NetworkId::from_genesis_hash(
                HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xB4; 32])),
            ),
            dataspace_id: dataspace,
        },
    );
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(1).unwrap(),
        vec![LaneConfig {
            id: LaneId::SINGLE,
            dataspace_id: dataspace,
            alias: "private".into(),
            visibility: LaneVisibility::Restricted,
            ..LaneConfig::default()
        }],
    )
    .unwrap();
    let dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: dataspace,
        alias: "private".into(),
        description: None,
        fault_tolerance: 1,
    }])
    .unwrap();
    let mut nexus = iroha_config::parameters::actual::Nexus {
        lane_config: iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog),
        configured_lane_catalog: lane_catalog.clone(),
        configured_dataspace_catalog: dataspace_catalog.clone(),
        lane_catalog,
        dataspace_catalog,
        ..Default::default()
    };
    nexus.routing_policy.default_dataspace = dataspace;
    let app =
        crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(world, nexus);
    (app, owner, stranger, dataspace)
}

#[tokio::test]
async fn private_unlabeled_account_routes_to_exact_signed_root_without_universal_lane() {
    let (app, owner, _, dataspace) = private_app();
    assert!(
        app.state
            .view()
            .world()
            .account_scope_entry(&owner)
            .unwrap()
            .iter()
            .any(|(id, _)| *id == DataSpaceId::UNIVERSAL),
        "fixture must retain the domainless account's logical scope that exposed the bug"
    );
    let expected = vec![RoutingDecision::new(LaneId::SINGLE, dataspace)];
    assert_eq!(
        resolve_torii_target_account_routes(&app, &owner).unwrap(),
        expected
    );
    assert_eq!(
        torii_account_read_routes(&app, &owner, Some(&owner), true).unwrap(),
        expected
    );
    assert_eq!(
        torii_account_permissions_read_routes(&app, &owner, Some(&owner), true).unwrap(),
        expected
    );
    assert_eq!(
        torii_account_assets_read_routes(&app, &owner, Some(&owner)).unwrap(),
        expected
    );
    assert!(resolve_torii_route_for_dataspace_id(&app, DataSpaceId::UNIVERSAL).is_err());
}

#[tokio::test]
async fn global_account_routes_include_only_scoped_or_public_data_spaces_until_scope_is_unknown() {
    let owner = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let missing = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
        World::with([], [Account::new(owner.clone()).build(&owner)], []),
        crate::tests_runtime_handlers::private_ingress_nexus_for_test(),
    );
    let public = [
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        RoutingDecision::new(LaneId::new(1), DataSpaceId::new(1)),
    ];
    let restricted = RoutingDecision::new(LaneId::new(2), DataSpaceId::new(10));
    assert_eq!(
        resolve_torii_target_account_routes(&app, &owner).unwrap(),
        public
    );
    assert_eq!(
        resolve_torii_target_account_routes(&app, &missing).unwrap(),
        [public[0], public[1], restricted]
    );
    let view = app.state.view();
    assert!(matches!(
        resolve_torii_route_for_dataspace_id_in(&view, restricted.dataspace_id, |_| false),
        Err(queue::RoutingResolveError::NoLaneForDataspace { dataspace_id })
            if dataspace_id == restricted.dataspace_id
    ));
}

#[tokio::test]
async fn private_physical_account_route_does_not_grant_a_stranger_or_anonymous_read() {
    let (app, owner, stranger, _) = private_app();
    for caller in [None, Some(&stranger)] {
        assert!(!torii_should_use_target_account_routes(
            &app, &owner, caller
        ));
        assert!(
            torii_account_read_routes(&app, &owner, caller, false)
                .unwrap()
                .is_empty()
        );
        assert!(
            torii_account_permissions_read_routes(&app, &owner, caller, false)
                .unwrap()
                .is_empty()
        );
    }
    assert!(torii_account_assets_read_routes(&app, &owner, Some(&stranger)).is_err());
}

#[tokio::test]
async fn account_routes_require_valid_root_metadata_and_preserve_explicit_global_scope() {
    let owner = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world(World::with(
        [],
        [Account::new(owner.clone()).build(&owner)],
        [],
    ));
    assert_eq!(
        resolve_torii_target_account_routes(&app, &owner).unwrap(),
        vec![RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]
    );
    let mut world = World::with([], [Account::new(owner.clone()).build(&owner)], []);
    crate::test_utils::author_ready_fixture_crypto_policy(&mut world);
    // The app helper authors Global metadata; construct genuine root absence explicitly.
    let state = iroha_core::state::State::new_with_chain_and_network_id_for_testing(
        world,
        app.kura.clone(),
        app.query_service.clone(),
        app.state.chain_id_ref().clone(),
        *app.state.network_id_ref(),
    );
    Arc::get_mut(&mut app).expect("unique app fixture").state = Arc::new(state);
    for malformed in [false, true] {
        if malformed {
            let mut block = app.state.world.block();
            block
                .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                    consensus_metadata::handshake_meta_id(),
                    iroha_primitives::json::Json::new(false),
                )))
                .expect("unparsed root metadata fixture");
            block.commit();
        }
        assert_eq!(
            app.state
                .world
                .view()
                .parameters()
                .custom()
                .contains_key(&consensus_metadata::handshake_meta_id()),
            malformed,
            "only the malformed fixture authors a root-metadata slot"
        );
        assert!(matches!(
            resolve_torii_target_account_routes(&app, &owner),
            Err(queue::RoutingResolveError::UnauthenticatedRootScope)
        ));
    }
}

fn set_read_permission(
    app: &SharedAppState,
    account: &AccountId,
    dataspace: DataSpaceId,
    grant: bool,
) {
    let permission: Permission = CanReadRestrictedDataspace { dataspace }.into();
    let mut block = app.state.block(BlockHeader::new(
        NonZeroU64::new(1).unwrap(),
        None,
        None,
        0,
        0,
    ));
    let mut tx = block.transaction();
    if grant {
        tx.world_mut_for_testing()
            .add_account_permission(account, permission);
    } else {
        assert!(
            tx.world_mut_for_testing()
                .remove_account_permission(account, &permission)
        );
    }
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

async fn account_response(
    app: &SharedAppState,
    target: &AccountId,
    caller: Option<&AccountId>,
    dataspace: DataSpaceId,
    endpoint: ToriiReadEndpointV1,
) -> Response {
    let route = RoutingDecision::new(LaneId::SINGLE, dataspace);
    let scope = torii_account_read_route_scope(
        target,
        caller,
        torii_should_use_target_account_routes(app, target, caller),
    );
    execute_torii_read_request_locally(
        app,
        torii_read_request(
            endpoint,
            scope,
            route,
            vec![target.to_string()],
            None,
            if matches!(endpoint, ToriiReadEndpointV1::AccountPermissionsQuery) {
                b"{}".to_vec()
            } else {
                Vec::new()
            },
        ),
        route,
        "local",
    )
    .await
}

#[tokio::test]
async fn private_account_and_permissions_read_require_current_physical_root_grant() {
    let (app, owner, stranger, dataspace) = private_app();
    set_read_permission(&app, &owner, dataspace, true);
    let response = account_response(
        &app,
        &owner,
        Some(&owner),
        dataspace,
        ToriiReadEndpointV1::AccountGet,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let account: AccountReadResponse = norito::json::from_slice(&body).unwrap();
    assert_eq!(account.account_id, owner);
    let response = account_response(
        &app,
        &owner,
        Some(&owner),
        dataspace,
        ToriiReadEndpointV1::AccountPermissionsGet,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let permissions: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert_eq!(permissions["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        permissions["items"][0]["name"].as_str(),
        Some("CanReadRestrictedDataspace")
    );
    assert_eq!(
        permissions.get("next_cursor"),
        Some(&norito::json::Value::Null),
        "the canonical collection page has no continuation"
    );

    for caller in [None, Some(&stranger)] {
        let response = account_response(
            &app,
            &owner,
            caller,
            dataspace,
            ToriiReadEndpointV1::AccountGet,
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = account_response(
            &app,
            &owner,
            caller,
            dataspace,
            ToriiReadEndpointV1::AccountPermissionsGet,
        )
        .await;
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let permissions: norito::json::Value = norito::json::from_slice(&body).unwrap();
        assert!(permissions["items"].as_array().unwrap().is_empty());
    }
    // A grant for a different dataspace and the caller's own account identity
    // cannot replace current access to this independently signed private root.
    set_read_permission(&app, &owner, dataspace, false);
    set_read_permission(&app, &owner, DataSpaceId::UNIVERSAL, true);
    assert!(torii_visible_account_read_routes(&app, Some(&owner)).is_empty());
    let response = account_response(
        &app,
        &owner,
        Some(&owner),
        dataspace,
        ToriiReadEndpointV1::AccountGet,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        !torii_dataspace_read_visibility(&app, Some(&owner))
            .allows_account(&app.state.world_view(), &owner)
    );
    assert_eq!(
        torii_repo_agreement_read_visibility(&app, Some(&owner)),
        torii_dataspace_read_visibility(&app, Some(&owner)),
        "being a party to an agreement does not replace the grant either"
    );
}

#[tokio::test]
async fn private_account_route_never_falls_back_to_global_physical_materialization() {
    let owner = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let mut world = World::with([], [Account::new(owner.clone()).build(&owner)], []);
    let dataspace = DataSpaceId::new(u64::MAX);
    bind_fixture_root(
        &mut world,
        SumeragiRootScope::Dataspace {
            parent_network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                Hash::new(b"private-parent"),
            )),
            dataspace_id: dataspace,
        },
    );
    // A Global physical catalog is not authority to host this signed private root.
    let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world(world);
    set_read_permission(&app, &owner, dataspace, true);
    assert!(matches!(
        resolve_torii_target_account_routes(&app, &owner),
        Err(queue::RoutingResolveError::NoLaneForDataspace {
            dataspace_id
        }) if dataspace_id == dataspace
    ));
    assert!(torii_visible_account_read_routes(&app, Some(&owner)).is_empty());
}

fn global_alias_app() -> (SharedAppState, AccountId, AccountId) {
    use iroha_executor_data_model::permission::parameter::CanSetParameters;
    let owner = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let stranger = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    let mut world = World::with(
        [],
        [
            Account::new(owner.clone()).build(&owner),
            Account::new(stranger.clone()).build(&owner),
        ],
        [],
    );
    world.account_permissions_mut_for_testing().insert(
        owner.clone(),
        [Permission::from(CanSetParameters)].into_iter().collect(),
    );
    let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
        world,
        crate::tests_runtime_handlers::private_ingress_nexus_for_test(),
    );
    let visibility = torii_dataspace_read_visibility(&app, Some(&owner));
    assert!(visibility.allows_account(&app.state.world_view(), &owner));
    crate::tests_runtime_handlers::commit_dynamic_account_alias_for_routing_test(
        &app,
        &owner,
        "admin@restricted",
        DataSpaceId::new(10),
    );
    let visibility = torii_dataspace_read_visibility(&app, Some(&owner));
    assert!(!visibility.allows_dataspace(DataSpaceId::new(10)));
    assert!(!visibility.allows_account(&app.state.world_view(), &owner));
    (app, owner, stranger)
}

#[tokio::test]
async fn global_restricted_alias_preserves_exact_owner_account_read() {
    let (app, owner, stranger) = global_alias_app();
    for caller in [None, Some(&stranger), Some(&owner)] {
        let response = account_response(
            &app,
            &owner,
            caller,
            DataSpaceId::UNIVERSAL,
            ToriiReadEndpointV1::AccountGet,
        )
        .await;
        if caller == Some(&owner) {
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let account: AccountReadResponse = norito::json::from_slice(&body).unwrap();
            assert_eq!(account.account_id, owner);
            assert!(account.label.is_none());
        } else {
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }
    }
}

#[tokio::test]
async fn global_restricted_alias_preserves_exact_owner_permission_pages() {
    use iroha_data_model::alias_setup::ResolvedAccountAliasV1;
    use iroha_executor_data_model::permission::{
        account::{
            AccountAliasPermissionScope, CanDelegateAccountAliasResolution, CanManageAccountAlias,
            CanResolveAccountAlias,
        },
        parameter::CanSetParameters,
    };

    // Native alias repair adds three exact grants alongside the deployment capability.
    let scope = AccountAliasPermissionScope::Alias(ResolvedAccountAliasV1::new(
        "admin@restricted".parse().unwrap(),
        DataSpaceId::new(10),
    ));
    let expected = [
        Permission::from(CanDelegateAccountAliasResolution {
            scope: scope.clone(),
        }),
        Permission::from(CanManageAccountAlias {
            scope: scope.clone(),
        }),
        Permission::from(CanResolveAccountAlias { scope }),
        Permission::from(CanSetParameters),
    ];
    let (app, owner, stranger) = global_alias_app();
    for caller in [None, Some(&stranger), Some(&owner)] {
        for endpoint in [
            ToriiReadEndpointV1::AccountPermissionsQuery,
            ToriiReadEndpointV1::AccountPermissionsGet,
        ] {
            let response =
                account_response(&app, &owner, caller, DataSpaceId::UNIVERSAL, endpoint).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let permissions: norito::json::Value = norito::json::from_slice(&body).unwrap();
            let items = permissions["items"].as_array().unwrap();
            assert_eq!(
                permissions.get("next_cursor"),
                Some(&norito::json::Value::Null)
            );
            if caller == Some(&owner) {
                assert_eq!(items.len(), expected.len());
                for (row, grant) in items.iter().zip(&expected) {
                    assert_eq!(row["name"].as_str(), Some(grant.name()));
                    let payload: norito::json::Value =
                        norito::json::from_str(grant.payload().get()).unwrap();
                    assert_eq!(row.get("payload"), Some(&payload));
                }
            } else {
                assert!(items.is_empty());
            }
        }
    }
}

/// An alias in a restricted data space opens the balances that its owner holds there, without a
/// read grant. The repo agreements of that account follow the same rule, and nobody else gains one.
#[tokio::test]
async fn global_restricted_alias_preserves_exact_party_repo_agreement_read() {
    use iroha_data_model::{
        asset::AssetDefinition,
        domain::Domain,
        repo::{RepoAgreement, RepoAgreementId, RepoCashLeg, RepoCollateralLeg, RepoGovernance},
    };

    async fn agreements(app: &SharedAppState, caller: Option<&AccountId>) -> usize {
        routing::collection_sources::execute_collection_local(
            None,
            &app.state,
            &routing::collection_sources::CollectionTarget::RepoAgreements,
            iroha_torii_shared::list_query::ListQuery::new(),
            &app.telemetry_handle(),
            &torii_repo_agreement_read_visibility(app, caller),
        )
        .await
        .expect("repo agreements")
        .items
        .len()
    }

    let [party, counterparty, stranger]: [AccountId; 3] = std::array::from_fn(|_| {
        AccountId::new(iroha_crypto::KeyPair::random().public_key().clone())
    });
    let restricted = DataSpaceId::new(10);
    let home = DomainId::try_new("vault", "restricted").unwrap();
    let bond = AssetDefinitionId::derive_from_components(home.clone(), "bond".parse().unwrap());
    let balance = |account: &AccountId| {
        AssetId::with_scope(
            bond.clone(),
            account.clone(),
            AssetBalanceScope::Dataspace(restricted),
        )
    };
    let mut world = World::with_assets(
        [Domain::new(home.clone()).build(&stranger)],
        [&party, &counterparty, &stranger]
            .map(|account| Account::new(account.clone()).build(account)),
        [AssetDefinition::numeric(
            bond.clone(),
            "Bond",
            AssetBalancePolicy::DataspaceRestricted,
            Some(home),
        )
        .build(&stranger)],
        [Asset::new(balance(&party), Quantity::from(1_u32))],
        [],
    );
    world.insert_repo_agreement_for_testing(&RepoAgreement::new(
        RepoAgreementId::new("own".parse().unwrap()),
        party.clone(),
        counterparty.clone(),
        RepoCashLeg::new(bond.clone(), 100_u32),
        balance(&counterparty),
        RepoCollateralLeg::new(bond.clone(), 110_u32),
        balance(&counterparty),
        100,
        90_000,
        1_000,
        RepoGovernance::new(1_000, 0, false),
        None,
    ));
    let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
        world,
        crate::tests_runtime_handlers::private_ingress_nexus_for_test(),
    );
    for caller in [None, Some(&party), Some(&counterparty), Some(&stranger)] {
        assert_eq!(agreements(&app, caller).await, 0, "{caller:?}");
    }

    crate::tests_runtime_handlers::commit_dynamic_account_alias_for_routing_test(
        &app,
        &party,
        "party@restricted",
        restricted,
    );
    assert!(!torii_dataspace_read_visibility(&app, Some(&party)).allows_dataspace(restricted));
    let route = torii_account_assets_read_routes(&app, &party, Some(&party))
        .expect("routes of the party")
        .into_iter()
        .find(|route| route.dataspace_id == restricted)
        .expect("route of the alias");
    let own_balances = torii_account_assets_route_visibility(
        &app,
        &ToriiFanoutRouteScopeV1::TargetAccount {
            account_id: party.to_string(),
            caller_account_id: Some(party.to_string()),
        },
        &party.to_string(),
        route,
    )
    .expect("own balances");
    assert!(own_balances.allows_asset(&app.state.world_view(), &balance(&party)));
    assert_eq!(agreements(&app, Some(&party)).await, 1);
    for caller in [None, Some(&counterparty), Some(&stranger)] {
        assert_eq!(agreements(&app, caller).await, 0, "{caller:?}");
    }
}

#[tokio::test]
async fn global_exact_owner_read_is_bound_to_endpoint_subject_and_route() {
    let (app, owner, stranger) = global_alias_app();
    let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    let mut request = torii_read_request(
        ToriiReadEndpointV1::AccountGet,
        torii_account_read_route_scope(&owner, Some(&owner), true),
        route,
        vec![owner.to_string()],
        None,
        Vec::new(),
    );
    let visibility = torii_routed_read_visibility(&app, &request, route).unwrap();
    assert_eq!(visibility.exact_account_id(), Some(&owner));
    assert!(!visibility.allows_account(&app.state.world_view(), &stranger));
    assert!(!visibility.allows_dataspace(DataSpaceId::new(10)));

    request.endpoint = ToriiReadEndpointV1::AccountsList;
    assert!(
        torii_routed_read_visibility(&app, &request, route)
            .unwrap()
            .exact_account_id()
            .is_none()
    );
    request.endpoint = ToriiReadEndpointV1::AccountPermissionsQuery;
    request.route_scope = torii_account_read_route_scope(&owner, Some(&stranger), true);
    assert!(
        torii_routed_read_visibility(&app, &request, route)
            .unwrap()
            .exact_account_id()
            .is_none()
    );
    request.route_scope = torii_account_read_route_scope(&owner, Some(&owner), true);
    request.path_args = vec![stranger.to_string()];
    assert!(
        matches!(torii_routed_read_visibility(&app, &request, route), Err(response) if response.status() == StatusCode::BAD_REQUEST)
    );
    request.path_args = vec![owner.to_string()];
    let wrong_route = RoutingDecision::new(LaneId::new(9), DataSpaceId::UNIVERSAL);
    request.expected_route = ToriiRouteHintV1::from(wrong_route);
    assert!(
        matches!(torii_routed_read_visibility(&app, &request, wrong_route), Err(response) if response.status() == StatusCode::FORBIDDEN)
    );
}
