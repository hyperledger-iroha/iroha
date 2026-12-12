#[cfg(feature = "app_api")]
mod account_asset_visibility {
    //! Exact account reads retain definition grants and authorized balance routes.

    use super::*;
    use iroha_data_model::asset::AssetBalanceScope;
    use iroha_executor_data_model::permission::query::CanReadAccountData;

    struct Fixture {
        app: SharedAppState,
        target: AccountId,
        sibling: AccountId,
        reader: AccountId,
        global: AssetDefinitionId,
        public: AssetDefinitionId,
        private: AssetDefinitionId,
        scoped: AssetDefinitionId,
    }

    impl Fixture {
        fn new() -> Self {
            let target = checked_torii_test_account_id(0xe1, "asset visibility target");
            let reader = checked_torii_test_account_id(0xe2, "asset visibility reader");
            let sibling = checked_torii_test_account_id(0xe3, "asset visibility sibling");
            let public_domain = DomainId::try_new("treasury", "governance").expect("public domain");
            let private_domain = DomainId::try_new("vault", "restricted").expect("private domain");
            let definition = |domain: &DomainId, name: &str| {
                AssetDefinitionId::derive_from_components(domain.clone(), name.parse().unwrap())
            };
            let global = definition(&public_domain, "global_home");
            let public = definition(&public_domain, "public_home");
            let private = definition(&private_domain, "private_home");
            let scoped = definition(&private_domain, "private_buckets");
            let world = World::with_assets(
                [
                    Domain::new(public_domain.clone()).build(&target),
                    Domain::new(private_domain.clone()).build(&target),
                ],
                [
                    Account::new(target.clone()).build(&target),
                    Account::new(sibling.clone()).build(&sibling),
                    Account::new(reader.clone()).build(&reader),
                ],
                [
                    AssetDefinition::numeric(
                        global.clone(),
                        "Global home",
                        AssetBalancePolicy::Global,
                        None,
                    )
                    .build(&target),
                    AssetDefinition::numeric(
                        public.clone(),
                        "Public home",
                        AssetBalancePolicy::Global,
                        Some(public_domain),
                    )
                    .build(&target),
                    AssetDefinition::numeric(
                        private.clone(),
                        "Private home",
                        AssetBalancePolicy::Global,
                        Some(private_domain.clone()),
                    )
                    .build(&target),
                    AssetDefinition::numeric(
                        scoped.clone(),
                        "Private buckets",
                        AssetBalancePolicy::DataspaceRestricted,
                        Some(private_domain),
                    )
                    .build(&target),
                ],
                [
                    Asset::new(
                        AssetId::new(global.clone(), target.clone()),
                        Quantity::from(10_u32),
                    ),
                    Asset::new(
                        AssetId::new(public.clone(), target.clone()),
                        Quantity::from(30_u32),
                    ),
                    Asset::new(
                        AssetId::new(private.clone(), target.clone()),
                        Quantity::from(20_u32),
                    ),
                    Asset::new(
                        AssetId::new(private.clone(), sibling.clone()),
                        Quantity::from(99_u32),
                    ),
                    Asset::new(
                        AssetId::with_scope(
                            scoped.clone(),
                            target.clone(),
                            AssetBalanceScope::Dataspace(DataSpaceId::new(1)),
                        ),
                        Quantity::from(50_u32),
                    ),
                    Asset::new(
                        AssetId::with_scope(
                            scoped.clone(),
                            target.clone(),
                            AssetBalanceScope::Dataspace(DataSpaceId::new(10)),
                        ),
                        Quantity::from(40_u32),
                    ),
                ],
                [],
            );
            let app = mk_app_state_for_tests_with_world_and_nexus(
                world,
                private_ingress_nexus_for_test(),
            );
            Self {
                app,
                target,
                sibling,
                reader,
                global,
                public,
                private,
                scoped,
            }
        }

        fn visibility(
            &self,
            caller: &AccountId,
            route: RoutingDecision,
        ) -> routing::DataspaceReadVisibility {
            torii_account_assets_route_visibility(
                self.app.as_ref(),
                &ToriiFanoutRouteScopeV1::TargetAccount {
                    account_id: self.target.to_string(),
                    caller_account_id: Some(caller.to_string()),
                },
                &self.target.to_string(),
                route,
            )
            .expect("authorized exact-account collection")
        }

        async fn assert_rows(
            &self,
            visibility: &routing::DataspaceReadVisibility,
            private_visible: bool,
        ) {
            // GET and POST/query execute this same collection owner with the
            // freshly reauthorized account visibility from the routed handler.
            let page = routing::collection_sources::execute_collection_local(
                None,
                &self.app.state,
                &routing::collection_sources::CollectionTarget::AccountAssets(
                    self.target.to_string(),
                ),
                iroha_torii_shared::list_query::ListQuery::new(),
                &self.app.telemetry_handle(),
                visibility,
            )
            .await
            .expect("account assets collection");
            let mut expected = BTreeMap::from([
                ((self.global.to_string(), "global".to_owned()), "10"),
                ((self.public.to_string(), "global".to_owned()), "30"),
            ]);
            if private_visible {
                expected.insert((self.private.to_string(), "global".to_owned()), "20");
                expected.insert((self.scoped.to_string(), "dataspace:1".to_owned()), "50");
            }
            assert_eq!(page.items.len(), expected.len());
            for row in page.items {
                assert_eq!(
                    row["account_id"].as_str(),
                    Some(self.target.to_string().as_str())
                );
                let key = (
                    row["asset"].as_str().expect("asset ID").to_owned(),
                    row["scope"].as_str().expect("balance scope").to_owned(),
                );
                assert_eq!(
                    row["quantity"].as_str(),
                    Some(
                        expected
                            .remove(&key)
                            .expect("authorized bucket exactly once")
                    )
                );
            }
            assert!(expected.is_empty());
        }

        fn revoke(&self, permission: &Permission) {
            let height = self
                .app
                .state
                .latest_block_header_fast()
                .map_or(1, |header| header.height().get().saturating_add(1));
            let mut block = self.app.state.block(BlockHeader::new(
                NonZeroU64::new(height).expect("height"),
                None,
                None,
                0,
                0,
            ));
            let mut tx = block.transaction();
            assert!(
                tx.world_mut_for_testing()
                    .remove_account_permission(&self.reader, permission)
            );
            tx.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("commit read revocation");
        }
    }

    #[tokio::test]
    async fn account_assets_retain_current_definition_grants_without_expanding_balances() {
        let fixture = Fixture::new();
        let route = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
        for caller in [&fixture.target, &fixture.reader] {
            fixture
                .assert_rows(&fixture.visibility(caller, route), false)
                .await;
        }
        grant_account_permission_for_test(
            &fixture.app,
            &fixture.reader,
            CanReadAccountData {
                account: fixture.target.clone(),
            }
            .into(),
        );
        fixture
            .assert_rows(&fixture.visibility(&fixture.reader, route), false)
            .await;

        let global: Permission = CanReadAllLedgerData.into();
        grant_account_permission_for_test(&fixture.app, &fixture.reader, global.clone());
        let visibility = fixture.visibility(&fixture.reader, route);
        assert!(visibility.can_read_all());
        assert_eq!(visibility.exact_account_id(), Some(&fixture.target));
        fixture.assert_rows(&visibility, true).await;
        let world = fixture.app.state.world_view();
        assert!(!visibility.allows_account(&world, &fixture.sibling));
        assert!(!visibility.allows_asset(
            &world,
            &AssetId::new(fixture.private.clone(), fixture.sibling.clone())
        ));
        assert!(!visibility.allows_asset(
            &world,
            &AssetId::with_scope(
                fixture.scoped.clone(),
                fixture.target.clone(),
                AssetBalanceScope::Dataspace(DataSpaceId::new(10)),
            )
        ));
        drop(world);
        fixture.revoke(&global);
        let visibility = fixture.visibility(&fixture.reader, route);
        assert!(!visibility.can_read_all());
        fixture.assert_rows(&visibility, false).await;

        // A separate definition-home grant also opens the definition without
        // adding the unrelated private balance route to the target account.
        let restricted: Permission = CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(10),
        }
        .into();
        grant_account_permission_for_test(&fixture.app, &fixture.reader, restricted.clone());
        fixture
            .assert_rows(&fixture.visibility(&fixture.reader, route), true)
            .await;
        fixture.revoke(&restricted);
        fixture
            .assert_rows(&fixture.visibility(&fixture.reader, route), false)
            .await;
    }

    #[tokio::test]
    async fn account_assets_execute_complete_authorized_set_on_either_public_route() {
        let fixture = Fixture::new();
        grant_account_permission_for_test(
            &fixture.app,
            &fixture.reader,
            CanReadAllLedgerData.into(),
        );
        let routes = torii_account_assets_read_routes(
            fixture.app.as_ref(),
            &fixture.target,
            Some(&fixture.reader),
        )
        .expect("authorized target routes");
        assert_eq!(routes.len(), 2);
        assert!(
            routes
                .iter()
                .all(|route| route.dataspace_id != DataSpaceId::new(10))
        );
        for route in routes {
            fixture
                .assert_rows(&fixture.visibility(&fixture.reader, route), true)
                .await;
        }
    }

    #[tokio::test]
    async fn routed_portfolio_keeps_global_balances_of_every_definition_home() {
        let holder = checked_torii_test_account_id(0xe4, "routed portfolio holder");
        let uaid = UniversalAccountId::from_hash(Hash::new(b"torii::routed-portfolio-homes"));
        let domain = DomainId::try_new("treasury", "secondary").expect("public domain");
        let definition = |name: &str| {
            AssetDefinitionId::derive_from_components(domain.clone(), name.parse().unwrap())
        };
        let universal_home = definition("universal_home");
        let secondary_home = definition("secondary_home");
        let world = World::with_assets(
            [Domain::new(domain.clone()).build(&holder)],
            [Account::new(holder.clone())
                .with_uaid(Some(uaid))
                .build(&holder)],
            [
                AssetDefinition::numeric(
                    universal_home.clone(),
                    "Universal home",
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&holder),
                AssetDefinition::numeric(
                    secondary_home.clone(),
                    "Secondary home",
                    AssetBalancePolicy::Global,
                    Some(domain),
                )
                .build(&holder),
            ],
            [
                Asset::new(
                    AssetId::new(universal_home.clone(), holder.clone()),
                    Quantity::from(10_u32),
                ),
                Asset::new(
                    AssetId::new(secondary_home.clone(), holder.clone()),
                    Quantity::from(30_u32),
                ),
            ],
            [],
        );
        let app = native_ingress_app_with_world_and_nexus_for_test(
            world,
            multiple_dataspace_nexus_for_test(),
        );
        let routes = torii_visible_account_read_routes(app.as_ref(), None);
        assert_eq!(
            routes.len(),
            2,
            "the portfolio fans out to both public routes"
        );
        assert!(
            routes
                .iter()
                .all(|route| should_execute_route_locally(app.as_ref(), *route))
        );

        // Every route returns the same authorized portfolio, so neither the route nor the
        // definition's home may remove a balance from the merged response.
        let response =
            execute_torii_visible_fanout_portfolio_read(&app, None, uaid.to_string(), None).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body =
            decode_torii_json(response, "routed portfolio body", "routed portfolio json").await;
        assert_eq!(body["totals"]["accounts"].as_u64(), Some(1));
        assert_eq!(body["totals"]["positions"].as_u64(), Some(2));
        let mut quantities = BTreeMap::new();
        for dataspace in body["dataspaces"].as_array().expect("dataspace rows") {
            for account in dataspace["accounts"].as_array().expect("account rows") {
                for asset in account["assets"].as_array().expect("asset rows") {
                    quantities.insert(
                        asset["asset_definition_id"]
                            .as_str()
                            .expect("asset definition")
                            .to_owned(),
                        asset["quantity"].as_str().expect("quantity").to_owned(),
                    );
                }
            }
        }
        assert_eq!(
            quantities,
            BTreeMap::from([
                (universal_home.to_string(), "10".to_owned()),
                (secondary_home.to_string(), "30".to_owned()),
            ])
        );
    }

    /// The routed portfolio's account and position totals with every position, keyed by its
    /// data space row and asset. A position listed twice fails the read.
    async fn routed_portfolio(
        app: &SharedAppState,
        caller: Option<&AccountId>,
        uaid: UniversalAccountId,
    ) -> (u64, u64, BTreeMap<(u64, String), String>) {
        let response =
            execute_torii_visible_fanout_portfolio_read(app, caller, uaid.to_string(), None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            torii_response_header(&response, "x-iroha-routed-by"),
            Some("local")
        );
        let body =
            decode_torii_json(response, "routed portfolio body", "routed portfolio json").await;
        let mut positions = BTreeMap::new();
        for dataspace in body["dataspaces"].as_array().expect("dataspace rows") {
            let dataspace_id = dataspace["dataspace_id"].as_u64().expect("dataspace id");
            for account in dataspace["accounts"].as_array().expect("account rows") {
                for asset in account["assets"].as_array().expect("asset rows") {
                    let asset_id = asset["asset_id"].as_str().expect("asset id").to_owned();
                    let quantity = asset["quantity"].as_str().expect("quantity").to_owned();
                    assert!(
                        positions
                            .insert((dataspace_id, asset_id), quantity)
                            .is_none(),
                        "a position appears once"
                    );
                }
            }
        }
        (
            body["totals"]["accounts"].as_u64().expect("account total"),
            body["totals"]["positions"]
                .as_u64()
                .expect("position total"),
            positions,
        )
    }

    /// A portfolio holder with one Global balance and one scoped bucket per home, and the
    /// positions the routed portfolio lists for them.
    fn portfolio_world(
        uaid: UniversalAccountId,
        holder: &AccountId,
        reader: &AccountId,
        homes: &[(&DomainId, DataSpaceId)],
    ) -> (World, BTreeMap<(u64, String), String>) {
        let definition = |domain: &DomainId, name: &str| {
            AssetDefinitionId::derive_from_components(domain.clone(), name.parse().unwrap())
        };
        let mut definitions = Vec::new();
        let mut assets = Vec::new();
        let mut positions = BTreeMap::new();
        for (index, (domain, dataspace)) in homes.iter().enumerate() {
            let quantity = u32::try_from(index).expect("small fixture") + 1;
            let global = definition(domain, "global_balance");
            let scoped = definition(domain, "scoped_balance");
            for (id, name, policy) in [
                (&global, "Global balance", AssetBalancePolicy::Global),
                (
                    &scoped,
                    "Scoped balance",
                    AssetBalancePolicy::DataspaceRestricted,
                ),
            ] {
                definitions.push(
                    AssetDefinition::numeric(id.clone(), name, policy, Some((*domain).clone()))
                        .build(holder),
                );
            }
            for (row, asset_id) in [
                (DataSpaceId::UNIVERSAL, AssetId::new(global, holder.clone())),
                (
                    *dataspace,
                    AssetId::with_scope(
                        scoped,
                        holder.clone(),
                        AssetBalanceScope::Dataspace(*dataspace),
                    ),
                ),
            ] {
                positions.insert((row.as_u64(), asset_id.to_string()), quantity.to_string());
                assets.push(Asset::new(asset_id, Quantity::from(quantity)));
            }
        }
        let world = World::with_assets(
            homes
                .iter()
                .map(|(domain, _)| Domain::new((*domain).clone()).build(holder)),
            [
                Account::new(holder.clone())
                    .with_uaid(Some(uaid))
                    .build(holder),
                Account::new(reader.clone()).build(reader),
            ],
            definitions,
            assets,
            [],
        );
        (world, positions)
    }

    #[tokio::test]
    async fn routed_portfolio_answers_once_and_ignores_unsigned_public_upstreams() {
        let holder = checked_torii_test_account_id(0xe5, "routed portfolio upstream holder");
        let reader = checked_torii_test_account_id(0xe6, "routed portfolio upstream reader");
        let uaid = UniversalAccountId::from_hash(Hash::new(b"torii::routed-portfolio-upstream"));
        let domain = DomainId::try_new("treasury", "secondary").expect("public domain");
        let (world, positions) =
            portfolio_world(uaid, &holder, &reader, &[(&domain, DataSpaceId::new(1))]);
        let mut app = native_ingress_app_with_world_and_nexus_for_test(
            world,
            multiple_dataspace_nexus_for_test(),
        );
        assert_eq!(
            torii_visible_account_read_routes(app.as_ref(), Some(&reader)).len(),
            2
        );
        // The portfolio's account is one account however many data spaces hold its balances.
        let expected = (1, 2, positions);
        assert_eq!(
            routed_portfolio(&app, Some(&reader), uaid).await,
            expected.clone()
        );
        // An upstream answers without the caller's credentials, so it cannot replace a route
        // this node serves itself.
        Arc::get_mut(&mut app)
            .expect("unique app state")
            .public_dataspace_upstreams = Arc::new(BTreeMap::from([(
            DataSpaceId::UNIVERSAL,
            "http://127.0.0.1:9".to_owned(),
        )]));
        assert_eq!(routed_portfolio(&app, Some(&reader), uaid).await, expected);
    }

    #[tokio::test]
    async fn routed_portfolio_shows_private_homes_only_under_a_current_grant() {
        let holder = checked_torii_test_account_id(0xe7, "routed portfolio private holder");
        let reader = checked_torii_test_account_id(0xe8, "routed portfolio private reader");
        let uaid = UniversalAccountId::from_hash(Hash::new(b"torii::routed-portfolio-private"));
        let public = DomainId::try_new("treasury", "governance").expect("public domain");
        let private = DomainId::try_new("vault", "restricted").expect("private domain");
        let (world, positions) = portfolio_world(
            uaid,
            &holder,
            &reader,
            &[
                (&public, DataSpaceId::new(1)),
                (&private, DataSpaceId::new(10)),
            ],
        );
        let app = native_ingress_app_with_world_and_nexus_for_test(
            world,
            private_ingress_nexus_for_test(),
        );
        let public_positions = positions
            .iter()
            .filter(|(_, quantity)| quantity.as_str() == "1")
            .map(|(key, quantity)| (key.clone(), quantity.clone()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(public_positions.len(), 2);
        let hidden = (1, 2, public_positions);
        for caller in [None, Some(&reader)] {
            assert_eq!(routed_portfolio(&app, caller, uaid).await, hidden.clone());
        }
        let grant: Permission = CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(10),
        }
        .into();
        grant_account_permission_for_test(&app, &reader, grant.clone());
        assert_eq!(
            routed_portfolio(&app, Some(&reader), uaid).await,
            (1, 4, positions)
        );
        assert_eq!(routed_portfolio(&app, None, uaid).await, hidden.clone());
        revoke_account_permission_for_test(&app, &reader, &grant);
        assert_eq!(routed_portfolio(&app, Some(&reader), uaid).await, hidden);
    }

    #[test]
    fn exact_account_visibility_keeps_balance_routes_separate_from_definition_grants() {
        let fixture = Fixture::new();
        let world = fixture.app.state.world_view();
        for can_read_all in [false, true] {
            let visibility = routing::DataspaceReadVisibility::new(
                BTreeSet::from([
                    DataSpaceId::UNIVERSAL,
                    DataSpaceId::new(1),
                    DataSpaceId::new(10),
                ]),
                can_read_all,
            )
            .with_exact_account(
                BTreeSet::from([DataSpaceId::new(1), DataSpaceId::new(10)]),
                fixture.target.clone(),
            );
            assert!(visibility.allows_asset_definition(&world, &fixture.private));
            assert!(
                !visibility.allows_asset(
                    &world,
                    &AssetId::new(fixture.private.clone(), fixture.target.clone())
                ),
                "a visible global definition does not authorize its universal balance bucket"
            );
            for dataspace in [DataSpaceId::new(1), DataSpaceId::new(10)] {
                assert!(visibility.allows_asset(
                    &world,
                    &AssetId::with_scope(
                        fixture.scoped.clone(),
                        fixture.target.clone(),
                        AssetBalanceScope::Dataspace(dataspace),
                    )
                ));
            }
            assert!(!visibility.allows_account(&world, &fixture.sibling));
        }
    }

    #[test]
    fn exact_account_visibility_digest_binds_account_and_balance_authority() {
        let fixture = Fixture::new();
        let visibility = || {
            routing::DataspaceReadVisibility::new(
                BTreeSet::from([
                    DataSpaceId::UNIVERSAL,
                    DataSpaceId::new(1),
                    DataSpaceId::new(10),
                ]),
                true,
            )
        };
        let exact = |account, routes| {
            visibility()
                .with_exact_account(routes, account)
                .visible_route_set_digest()
        };
        let baseline = exact(
            fixture.target.clone(),
            BTreeSet::from([DataSpaceId::UNIVERSAL]),
        );
        assert_ne!(baseline, visibility().visible_route_set_digest());
        assert_ne!(
            baseline,
            exact(
                fixture.sibling.clone(),
                BTreeSet::from([DataSpaceId::UNIVERSAL])
            )
        );
        assert_ne!(
            baseline,
            exact(
                fixture.target,
                BTreeSet::from([DataSpaceId::UNIVERSAL, DataSpaceId::new(1)])
            )
        );
    }
}
