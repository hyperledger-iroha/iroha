#[derive(Clone, Copy)]
enum AssetQuantityOperation {
    Mint,
    Burn,
    Transfer,
}

impl AssetQuantityOperation {
    fn instruction(
        self,
        asset_id: AssetId,
        receiver: iroha_data_model::account::AccountId,
    ) -> InstructionBox {
        match self {
            Self::Mint => InstructionBox::from(Mint::asset_quantity(1_u32, asset_id)),
            Self::Burn => InstructionBox::from(Burn::asset_quantity(1_u32, asset_id)),
            Self::Transfer => {
                InstructionBox::from(Transfer::asset_quantity(asset_id, 1_u32, receiver))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum QuantityRouteScenario {
    ProjectedPrivateHome,
    RestrictedExplicitScope,
    GlobalExplicitScope,
    GlobalStoredAlias,
    GlobalStoredAliasAndPrivateScope,
}

fn assert_quantity_asset_route(
    operation: AssetQuantityOperation,
    scenario: QuantityRouteScenario,
    without_state_message: Option<&str>,
    route_message: &str,
) {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let receiver = match operation {
        AssetQuantityOperation::Transfer => gen_account_in("wonderland").0,
        AssetQuantityOperation::Mint | AssetQuantityOperation::Burn => alice_id.clone(),
    };
    let dataspace_id = DataSpaceId::new(10);
    let lane_id = LaneId::new(2);
    let (
        catalog_label,
        definition_domain,
        balance_policy,
        explicit_scope,
        private_home,
        stored_alias,
    ) = match scenario {
        QuantityRouteScenario::ProjectedPrivateHome => (
            "paynet",
            "paynet",
            AssetBalancePolicy::Global,
            false,
            true,
            false,
        ),
        QuantityRouteScenario::RestrictedExplicitScope => (
            "sbp",
            "universal",
            AssetBalancePolicy::DataspaceRestricted,
            true,
            false,
            false,
        ),
        QuantityRouteScenario::GlobalExplicitScope => (
            "sbp",
            "universal",
            AssetBalancePolicy::Global,
            true,
            false,
            false,
        ),
        QuantityRouteScenario::GlobalStoredAlias => (
            "paynet",
            "universal",
            AssetBalancePolicy::Global,
            false,
            false,
            true,
        ),
        QuantityRouteScenario::GlobalStoredAliasAndPrivateScope => (
            "paynet",
            "universal",
            AssetBalancePolicy::Global,
            false,
            true,
            true,
        ),
    };
    let dataspace_catalog = dataspace_catalog(&[(dataspace_id, catalog_label)]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane_id, dataspace_id),
    ]);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog.clone(),
        lane_catalog.clone(),
    );
    let asset_definition = test_asset_definition_id("cash", definition_domain, "pkr");
    let asset_id = if explicit_scope {
        AssetId::with_scope(
            asset_definition.clone(),
            alice_id.clone(),
            AssetBalanceScope::Dataspace(dataspace_id),
        )
    } else {
        AssetId::of(asset_definition.clone(), alice_id.clone())
    };
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![operation.instruction(asset_id, receiver)],
    );
    let mut state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(asset_definition.clone())
                .with_name("pkr".to_owned())
                .with_balance_scope_policy(balance_policy)
                .build(&alice_id),
        ],
        dataspace_catalog,
        lane_catalog,
    );
    if private_home {
        scope_account_to_dataspace(&mut state, &alice_id, dataspace_id);
    }
    if stored_alias {
        bind_asset_definition_alias(&mut state, &asset_definition, "pkr#paynet");
    }

    if let Some(message) = without_state_message {
        assert_eq!(router.try_route_without_state(&tx).expect(message), None);
    }
    let expected = if matches!(scenario, QuantityRouteScenario::RestrictedExplicitScope) {
        RoutingDecision::new(lane_id, dataspace_id)
    } else {
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    };
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect(route_message),
        expected
    );
}

#[test]
fn global_asset_mint_with_projected_private_home_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Mint,
        QuantityRouteScenario::ProjectedPrivateHome,
        None,
        "projected private home must not override a global asset mint route",
    );
}

#[test]
fn global_asset_burn_with_projected_private_home_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Burn,
        QuantityRouteScenario::ProjectedPrivateHome,
        None,
        "projected private home must not override a global asset burn route",
    );
}

#[test]
fn global_asset_transfer_with_projected_private_home_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Transfer,
        QuantityRouteScenario::ProjectedPrivateHome,
        None,
        "projected private home must not override a global asset transfer route",
    );
}

#[test]
fn explicit_dataspace_scoped_mint_routes_to_private_bucket() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Mint,
        QuantityRouteScenario::RestrictedExplicitScope,
        Some("explicit scoped mint without state should defer for definition policy"),
        "explicit scoped mint must route to the asset balance bucket",
    );
}

#[test]
fn explicit_dataspace_scoped_transfer_routes_to_private_bucket() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Transfer,
        QuantityRouteScenario::RestrictedExplicitScope,
        Some("explicit scoped transfer without state should defer for definition policy"),
        "explicit transfer source scope must route to the asset balance bucket",
    );
}

#[test]
fn global_asset_explicit_dataspace_scoped_mint_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Mint,
        QuantityRouteScenario::GlobalExplicitScope,
        Some("explicit global asset mint without state should defer for definition policy"),
        "explicit scope must not override a global definition's authoritative route",
    );
}

#[test]
fn global_asset_explicit_dataspace_scoped_burn_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Burn,
        QuantityRouteScenario::GlobalExplicitScope,
        None,
        "explicit burn scope must not override global asset route",
    );
}

#[test]
fn global_asset_explicit_dataspace_scoped_transfer_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Transfer,
        QuantityRouteScenario::GlobalExplicitScope,
        None,
        "explicit transfer source scope must not override global asset route",
    );
}

#[test]
fn global_asset_shield_from_private_scoped_authority_routes_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, _, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "paynet", "pkr");
    let shield = Shield::new(
        asset_definition.clone(),
        alice_id.clone(),
        1_u128,
        [0x11; 32],
        iroha_data_model::confidential::ConfidentialEncryptedPayload::default(),
    );
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(shield)],
    );
    let mut state = state_with_global_asset_definition(
        &alice_id,
        &asset_definition,
        "pkr",
        None,
        dataspace_catalog,
        lane_catalog,
    );
    scope_account_to_dataspace(&mut state, &alice_id, dataspace_id);

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("global shield route should defer to state"),
        None
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("global shield must route to the universal coordinator"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
    assert_eq!(
        router
            .try_route_plan_with_view(&tx, &state.view())
            .expect("global shield plan must keep the universal coordinator")
            .coordinator_route(),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn global_asset_zk_operations_from_private_authority_route_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let (dataspace_id, _, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "paynet", "pkr");
    let mut state = state_with_global_asset_definition(
        &alice_id,
        &asset_definition,
        "pkr",
        None,
        dataspace_catalog,
        lane_catalog,
    );
    scope_account_to_dataspace(&mut state, &alice_id, dataspace_id);

    let cases: Vec<(&str, InstructionBox)> = vec![
        (
            "register_zk_asset",
            InstructionBox::from(RegisterZkAsset::new(
                asset_definition.clone(),
                iroha_data_model::isi::zk::ZkAssetMode::Hybrid,
                true,
                true,
                None,
                None,
                None,
            )),
        ),
        (
            "zk_transfer",
            InstructionBox::from(ZkTransfer::new(
                asset_definition.clone(),
                vec![[0x21; 32]],
                vec![[0x22; 32]],
                dummy_zk_proof_attachment(),
                Some([0x23; 32]),
            )),
        ),
        (
            "unshield",
            InstructionBox::from(Unshield::new(
                asset_definition.clone(),
                bob_id.clone(),
                1_u128,
                vec![[0x31; 32]],
                dummy_zk_proof_attachment(),
                Some([0x32; 32]),
            )),
        ),
    ];

    for (label, instruction) in cases {
        let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);
        assert_eq!(
            router
                .try_route_without_state(&tx)
                .expect("ZK asset route should defer to state"),
            None,
            "{label} should not route without the asset policy"
        );
        assert_eq!(
            router
                .try_route_with_view(&tx, &state.view())
                .expect("global ZK asset route must resolve"),
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            "{label} should route to universal"
        );
    }
}

fn assert_native_amx_asset_scope(
    balance_policy: AssetBalancePolicy,
    expected_participants: Vec<DataSpaceId>,
) {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let dataspace_id = DataSpaceId::new(10);
    let dataspace_catalog = dataspace_catalog(&[(dataspace_id, "paynet")]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (LaneId::new(2), dataspace_id),
    ]);
    let asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(Mint::asset_quantity(
            1_u32,
            AssetId::with_scope(
                asset_definition.clone(),
                alice_id.clone(),
                AssetBalanceScope::Dataspace(dataspace_id),
            ),
        ))],
    );
    let mut state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(asset_definition.clone())
                .with_name("pkr".to_owned())
                .with_balance_scope_policy(balance_policy)
                .build(&alice_id),
        ],
        dataspace_catalog,
        lane_catalog,
    );
    bind_asset_definition_alias(&mut state, &asset_definition, "pkr#paynet");
    scope_account_to_dataspace(&mut state, &alice_id, dataspace_id);

    let view = state.view();
    assert_eq!(
        native_amx_participant_dataspaces_with_world(
            &tx,
            &view.nexus().dataspace_catalog,
            view.world()
        ),
        expected_participants
    );
}

#[test]
fn native_amx_participants_ignore_private_scopes_for_global_asset_write() {
    assert_native_amx_asset_scope(AssetBalancePolicy::Global, vec![]);
}

#[test]
fn native_amx_participants_preserve_restricted_asset_private_scope() {
    let dataspace_id = DataSpaceId::new(10);
    assert_native_amx_asset_scope(AssetBalancePolicy::DataspaceRestricted, vec![dataspace_id]);
}

fn fx_corridor_fixture(
    source_dataspace: DataSpaceId,
    destination_dataspace: DataSpaceId,
    source_sink: AccountId,
    destination_reserve: AccountId,
    recipient: AccountId,
    settlement_id: &str,
) -> (FxCorridorPolicy, InstructionBox) {
    let source_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("cbuae", "universal").expect("source asset domain"),
        "aed".parse().expect("source asset name"),
    );
    let destination_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("sbp", "universal").expect("destination asset domain"),
        "pkr".parse().expect("destination asset name"),
    );
    let corridor = FxCorridorPolicy {
        policy_id: "mobile_aed_pkr".parse().expect("FX corridor policy id"),
        revision: 1,
        source_dataspace,
        source: FxCorridorSource::TransactionAuthority,
        source_asset_definition_id: source_asset_definition_id.clone(),
        source_sink,
        destination_dataspace,
        destination_reserve,
        destination_asset_definition_id: destination_asset_definition_id.clone(),
        allowed_destination_alias_domains: BTreeSet::from([
            DomainId::try_new("hbl", "sbp").expect("HBL alias domain"),
            DomainId::try_new("ubl", "sbp").expect("UBL alias domain"),
        ]),
        rate_numerator: 76,
        rate_denominator: 1,
        enabled: true,
    };
    let settlement = SettleFxCorridor {
        policy_id: corridor.policy_id.clone(),
        expected_policy_revision: corridor.revision,
        source_asset_definition_id,
        destination_asset_definition_id,
        settlement_id: settlement_id.parse().expect("FX settlement id"),
        recipient,
        source_amount: iroha_primitives::numeric::Quantity::from(10_u32),
    };
    (
        corridor,
        InstructionBox::from(SettlementInstructionBox::SettleFxCorridor(settlement)),
    )
}

fn install_fx_corridor_policy(state: &crate::state::State, corridor: FxCorridorPolicy) {
    let mut registry = FxCorridorPolicyRegistry::default();
    registry.upsert(corridor);
    let mut world = state.world.block();
    world
        .parameters
        .get_mut()
        .set_parameter(iroha_data_model::parameter::Parameter::Custom(
            registry.into_custom_parameter(),
        ));
    world.commit();
}

fn fx_route_plan_results(
    router: &ConfigLaneRouter,
    tx: &AcceptedTransaction<'_>,
    corridor: FxCorridorPolicy,
    world: crate::state::World,
) -> (
    Result<RoutingPlan, RoutingResolveError>,
    Result<RoutingPlan, RoutingResolveError>,
) {
    let state = state_from_world(world);
    install_router_nexus(&state, router);
    install_fx_corridor_policy(&state, corridor);
    let view = state.view();
    let queued_plan = router.try_route_plan_with_view(tx, &view);
    let block_plan = evaluate_policy_plan_with_nexus_and_world_at(
        view.nexus(),
        tx,
        view.world(),
        state_view_ledger_time_ms(&view),
    );
    (queued_plan, block_plan)
}

fn expected_fx_plan(
    source_lane: LaneId,
    source_dataspace: DataSpaceId,
    destination_lane: LaneId,
    destination_dataspace: DataSpaceId,
) -> RoutingPlan {
    RoutingPlan::native_amx(
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        vec![
            RouteLeg::new(
                RoutingDecision::new(source_lane, source_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(destination_lane, destination_dataspace),
                RouteLegRole::Participant,
            ),
        ],
    )
}

struct FxRoutingFixture {
    authority: AccountId,
    authority_keypair: iroha_crypto::KeyPair,
    source_sink: AccountId,
    destination_reserve: AccountId,
    recipient: AccountId,
    source_dataspace: DataSpaceId,
    destination_dataspace: DataSpaceId,
    source_lane: LaneId,
    destination_lane: LaneId,
}

impl FxRoutingFixture {
    fn new() -> Self {
        let (authority, authority_keypair) = gen_account_in("wonderland");
        let (source_sink, _) = gen_account_in("wonderland");
        let (destination_reserve, _) = gen_account_in("wonderland");
        let (recipient, _) = gen_account_in("wonderland");
        Self {
            authority,
            authority_keypair,
            source_sink,
            destination_reserve,
            recipient,
            source_dataspace: DataSpaceId::new(10),
            destination_dataspace: DataSpaceId::new(12),
            source_lane: LaneId::new(3),
            destination_lane: LaneId::new(4),
        }
    }

    fn base_router(&self) -> ConfigLaneRouter {
        ConfigLaneRouter::new(
            universal_lane_policy(LaneId::SINGLE, Vec::new()),
            dataspace_catalog(&[
                (self.source_dataspace, "cbuae"),
                (self.destination_dataspace, "sbp"),
            ]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (self.source_lane, self.source_dataspace),
                (self.destination_lane, self.destination_dataspace),
            ]),
        )
    }

    fn corridor(&self, settlement_id: &str) -> (FxCorridorPolicy, InstructionBox) {
        fx_corridor_fixture(
            self.source_dataspace,
            self.destination_dataspace,
            self.source_sink.clone(),
            self.destination_reserve.clone(),
            self.recipient.clone(),
            settlement_id,
        )
    }

    fn transaction(&self, instructions: Vec<InstructionBox>) -> AcceptedTransaction<'static> {
        sample_transaction(
            &self.authority,
            self.authority_keypair.private_key(),
            instructions,
        )
    }

    fn expected_plan(&self) -> RoutingPlan {
        expected_fx_plan(
            self.source_lane,
            self.source_dataspace,
            self.destination_lane,
            self.destination_dataspace,
        )
    }
}

#[test]
fn fx_corridor_non_deploy_first_match_does_not_add_rule_dataspaces() {
    let fixture = FxRoutingFixture::new();
    let non_deploy_dataspace = DataSpaceId::new(14);
    let deploy_dataspace = DataSpaceId::new(16);
    let _source_lane = LaneId::new(3);
    let _destination_lane = LaneId::new(4);
    let non_deploy_lane = LaneId::new(5);
    let deploy_lane = LaneId::new(6);
    let dataspace_catalog = dataspace_catalog(&[
        (fixture.source_dataspace, "cbuae"),
        (fixture.destination_dataspace, "sbp"),
        (non_deploy_dataspace, "domain_policy"),
        (deploy_dataspace, "deploy_policy"),
    ]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (fixture.source_lane, fixture.source_dataspace),
        (fixture.destination_lane, fixture.destination_dataspace),
        (non_deploy_lane, non_deploy_dataspace),
        (deploy_lane, deploy_dataspace),
    ]);
    let routing_policy = universal_lane_policy(
        LaneId::SINGLE,
        vec![
            LaneRoutingRule {
                lane: non_deploy_lane,
                dataspace: Some(non_deploy_dataspace),
                matcher: LaneRoutingMatcher {
                    account: None,
                    instruction: Some("register::domain".to_owned()),
                    description: None,
                },
            },
            LaneRoutingRule {
                lane: deploy_lane,
                dataspace: Some(deploy_dataspace),
                matcher: LaneRoutingMatcher {
                    account: None,
                    instruction: Some("smartcontract::deploy".to_owned()),
                    description: None,
                },
            },
        ],
    );
    let router = ConfigLaneRouter::new(routing_policy, dataspace_catalog, lane_catalog);
    let (corridor, settlement_instruction) = fixture.corridor("fx_non_deploy_first_match");
    let code_registration = sample_smart_contract_code_registration();
    let tx = fixture.transaction(vec![
        domain_reg("merchant", "universal", "universal domain"),
        code_registration,
        settlement_instruction,
    ]);
    let world = crate::state::World::default();
    {
        let view = world.view();
        assert!(rule_matches_with_world(
            &router.policy.rules[0],
            &tx,
            &router.dataspace_catalog,
            &view,
            Some(0),
        ));
        assert!(rule_matches_with_world(
            &router.policy.rules[1],
            &tx,
            &router.dataspace_catalog,
            &view,
            Some(0),
        ));
    }
    let expected = fixture.expected_plan();
    let (queued_plan, block_plan) = fx_route_plan_results(&router, &tx, corridor, world);

    assert_eq!(queued_plan, Ok(expected.clone()));
    assert_eq!(block_plan, Ok(expected));
}

#[derive(Clone, Copy)]
enum FxDeployRuleTarget {
    Universal,
    Source,
}

fn assert_fx_deploy_rule_is_deduplicated(target: FxDeployRuleTarget) {
    let fixture = FxRoutingFixture::new();
    let (rule_lane, rule_dataspace, settlement_id) = match target {
        FxDeployRuleTarget::Universal => (
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
            "fx_universal_deploy_policy",
        ),
        FxDeployRuleTarget::Source => (
            fixture.source_lane,
            fixture.source_dataspace,
            "fx_duplicate_deploy_policy",
        ),
    };
    let router = ConfigLaneRouter::new(
        universal_single_rule_policy(
            LaneId::SINGLE,
            rule_lane,
            Some(rule_dataspace),
            None,
            Some("smartcontract::deploy".to_owned()),
        ),
        dataspace_catalog(&[
            (fixture.source_dataspace, "cbuae"),
            (fixture.destination_dataspace, "sbp"),
        ]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (fixture.source_lane, fixture.source_dataspace),
            (fixture.destination_lane, fixture.destination_dataspace),
        ]),
    );
    let (corridor, settlement_instruction) = fixture.corridor(settlement_id);
    let code_registration = sample_smart_contract_code_registration();
    let tx = fixture.transaction(vec![code_registration, settlement_instruction]);
    let expected = fixture.expected_plan();
    let (queued_plan, block_plan) =
        fx_route_plan_results(&router, &tx, corridor, crate::state::World::default());

    assert_eq!(queued_plan, Ok(expected.clone()));
    assert_eq!(block_plan, Ok(expected));
}

#[test]
fn fx_corridor_universal_deploy_rule_does_not_add_policy_participant() {
    assert_fx_deploy_rule_is_deduplicated(FxDeployRuleTarget::Universal);
}

#[test]
fn fx_corridor_deploy_policy_participant_is_deduplicated_from_intrinsic_participants() {
    assert_fx_deploy_rule_is_deduplicated(FxDeployRuleTarget::Source);
}

#[test]
fn fx_corridor_expired_sns_only_alias_is_excluded_with_queue_block_parity() {
    let fixture = FxRoutingFixture::new();
    let expired_dataspace =
        crate::sns::dataspace_id_for_sns_alias("alpha").expect("dynamic dataspace id");
    let router = fixture.base_router();
    let (corridor, settlement_instruction) = fixture.corridor("fx_expired_sns");
    let tx = fixture.transaction(vec![
        domain_reg("merchant", "alpha", "SNS-only domain"),
        settlement_instruction,
    ]);
    let expected = fixture.expected_plan();
    let (queued_plan, block_plan) = fx_route_plan_results(
        &router,
        &tx,
        corridor,
        world_with_dynamic_dataspace_until("alpha", &fixture.authority, 0),
    );

    assert_eq!(queued_plan, Ok(expected.clone()));
    assert_eq!(block_plan, Ok(expected));
    assert!(
        !queued_plan
            .expect("queued plan should resolve")
            .legs()
            .iter()
            .any(|leg| leg.route.dataspace_id == expired_dataspace)
    );
}

#[test]
fn fx_corridor_deploy_policy_without_canonical_lane_fails_closed_with_parity() {
    let fixture = FxRoutingFixture::new();
    let deploy_dataspace = DataSpaceId::new(14);
    let deploy_lane = LaneId::new(5);
    let lane_catalog = lane_catalog_from_configs(vec![
        LaneConfig {
            id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "universal".to_owned(),
            ..LaneConfig::default()
        },
        LaneConfig {
            id: fixture.source_lane,
            dataspace_id: fixture.source_dataspace,
            alias: "source".to_owned(),
            ..LaneConfig::default()
        },
        LaneConfig {
            id: fixture.destination_lane,
            dataspace_id: fixture.destination_dataspace,
            alias: "destination".to_owned(),
            ..LaneConfig::default()
        },
        autoscale_elastic_lane_config(deploy_lane, deploy_dataspace, 0),
    ]);
    let router = ConfigLaneRouter::new(
        universal_single_rule_policy(
            LaneId::SINGLE,
            deploy_lane,
            Some(deploy_dataspace),
            None,
            Some("smartcontract::deploy".to_owned()),
        ),
        dataspace_catalog(&[
            (fixture.source_dataspace, "cbuae"),
            (fixture.destination_dataspace, "sbp"),
            (deploy_dataspace, "deploy_policy"),
        ]),
        lane_catalog,
    );
    let (corridor, settlement_instruction) = fixture.corridor("fx_missing_deploy_lane");
    let code_registration = sample_smart_contract_code_registration();
    let tx = fixture.transaction(vec![code_registration, settlement_instruction]);
    let (queued_plan, block_plan) =
        fx_route_plan_results(&router, &tx, corridor, crate::state::World::default());
    let expected_error = RoutingResolveError::NoLaneForDataspace {
        dataspace_id: deploy_dataspace,
    };

    assert_eq!(queued_plan, Err(expected_error.clone()));
    assert_eq!(block_plan, Err(expected_error));
}

#[test]
fn fx_corridor_plan_includes_smart_contract_deploy_policy_participant() {
    let fixture = FxRoutingFixture::new();
    let contract_dataspace = DataSpaceId::new(14);
    let deploy_policy_dataspace = DataSpaceId::new(16);
    let contract_lane = LaneId::new(5);
    let deploy_policy_lane = LaneId::new(6);
    let dataspace_catalog = dataspace_catalog(&[
        (fixture.source_dataspace, "cbuae"),
        (fixture.destination_dataspace, "sbp"),
        (contract_dataspace, "contracts"),
        (deploy_policy_dataspace, "private_deploy"),
    ]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (fixture.source_lane, fixture.source_dataspace),
        (fixture.destination_lane, fixture.destination_dataspace),
        (contract_lane, contract_dataspace),
        (deploy_policy_lane, deploy_policy_dataspace),
    ]);
    let routing_policy = universal_single_rule_policy(
        LaneId::SINGLE,
        deploy_policy_lane,
        Some(deploy_policy_dataspace),
        None,
        Some("smartcontract::deploy".to_owned()),
    );
    let router = ConfigLaneRouter::new(routing_policy, dataspace_catalog, lane_catalog);
    let (corridor, settlement_instruction) = fixture.corridor("fx_deploy_policy");
    let code_registration = sample_smart_contract_code_registration();
    let contract_activation = sample_contract_activation(&fixture.authority, contract_dataspace);
    let tx = fixture.transaction(vec![
        code_registration,
        contract_activation,
        settlement_instruction,
    ]);
    let state = blank_state();
    install_router_nexus(&state, &router);
    install_fx_corridor_policy(&state, corridor);
    let view = state.view();
    let expected = RoutingPlan::native_amx(
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        vec![
            RouteLeg::new(
                RoutingDecision::new(fixture.source_lane, fixture.source_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(fixture.destination_lane, fixture.destination_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(contract_lane, contract_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(deploy_policy_lane, deploy_policy_dataspace),
                RouteLegRole::Participant,
            ),
        ],
    );

    assert_eq!(
        router
            .try_route_plan_with_view(&tx, &view)
            .expect("state-view FX deployment plan should resolve"),
        expected
    );
    assert_eq!(
        evaluate_policy_plan_with_nexus_and_world_at(
            view.nexus(),
            &tx,
            view.world(),
            state_view_ledger_time_ms(&view),
        )
        .expect("block-time FX deployment plan should resolve"),
        expected
    );
}

#[test]
fn fx_corridor_state_view_plan_includes_active_sns_only_dataspace() {
    let fixture = FxRoutingFixture::new();
    let dynamic_dataspace =
        crate::sns::dataspace_id_for_sns_alias("alpha").expect("dynamic dataspace id");
    let router = fixture.base_router();
    let (corridor, settlement_instruction) = fixture.corridor("fx_dynamic_sns");
    let tx = fixture.transaction(vec![
        domain_reg("merchant", "alpha", "SNS-only domain"),
        settlement_instruction,
    ]);
    let state = state_from_world(world_with_dynamic_dataspace("alpha", &fixture.authority));
    install_router_nexus(&state, &router);
    install_fx_corridor_policy(&state, corridor);
    let view = state.view();
    let queued_plan = router
        .try_route_plan_with_view(&tx, &view)
        .expect("state-view FX plan should resolve the active SNS alias");
    let block_plan = evaluate_policy_plan_with_nexus_and_world_at(
        view.nexus(),
        &tx,
        view.world(),
        state_view_ledger_time_ms(&view),
    )
    .expect("block-time FX plan should resolve the active SNS alias");
    let expected = RoutingPlan::native_amx(
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        vec![
            RouteLeg::new(
                RoutingDecision::new(fixture.source_lane, fixture.source_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(fixture.destination_lane, fixture.destination_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace),
                RouteLegRole::Participant,
            ),
        ],
    );

    assert_eq!(queued_plan, expected);
    assert_eq!(block_plan, expected);
    assert_eq!(queued_plan.digest(), block_plan.digest());
}

#[test]
fn fx_corridor_full_plan_routes_native_amx_from_governed_policy() {
    let fixture = FxRoutingFixture::new();
    let auxiliary_dataspace = DataSpaceId::new(11);
    let auxiliary_lane = LaneId::new(5);
    let dataspace_catalog = dataspace_catalog(&[
        (fixture.source_dataspace, "cbuae"),
        (auxiliary_dataspace, "sepa"),
        (fixture.destination_dataspace, "sbp"),
    ]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (fixture.source_lane, fixture.source_dataspace),
        (auxiliary_lane, auxiliary_dataspace),
        (fixture.destination_lane, fixture.destination_dataspace),
    ]);
    let routing_policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let router = ConfigLaneRouter::new(
        routing_policy.clone(),
        dataspace_catalog.clone(),
        lane_catalog.clone(),
    );
    let (corridor, settlement_instruction) = fixture.corridor("mobile_fx_1");
    let bilateral_settlement = InstructionBox::from(DvpIsi::new(
        "mobile_dvp_1".parse().expect("DVP settlement id"),
        SettlementLeg::new(
            AssetDefinitionId::new(
                DomainId::try_new("cash", "cbuae").expect("source DVP asset domain"),
                "aed".parse().expect("source DVP asset name"),
            ),
            1_u32,
            fixture.authority.clone(),
            fixture.source_sink.clone(),
        ),
        SettlementLeg::new(
            AssetDefinitionId::new(
                DomainId::try_new("securities", "sepa").expect("auxiliary DVP asset domain"),
                "bond".parse().expect("auxiliary DVP asset name"),
            ),
            1_u32,
            fixture.source_sink.clone(),
            fixture.authority.clone(),
        ),
        SettlementPlan::default(),
    ));
    let scoped_permission: Permission = CanPublishSpaceDirectoryManifest {
        dataspace: fixture.source_dataspace,
    }
    .into();
    let tx = fixture.transaction(vec![
        InstructionBox::from(Grant::account_permission(
            scoped_permission,
            fixture.authority.clone(),
        )),
        bilateral_settlement,
        settlement_instruction.clone(),
    ]);

    let state = blank_state();
    install_router_nexus(&state, &router);
    install_fx_corridor_policy(&state, corridor);

    let expected = RoutingPlan::native_amx(
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        vec![
            RouteLeg::new(
                RoutingDecision::new(fixture.source_lane, fixture.source_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(auxiliary_lane, auxiliary_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(fixture.destination_lane, fixture.destination_dataspace),
                RouteLegRole::Participant,
            ),
        ],
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("FX route state requirement should be deterministic"),
        None
    );
    assert_eq!(
        router
            .try_route_with_state(&tx, &state)
            .expect("legacy FX coordinator route should resolve with state"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
    assert_eq!(
        router
            .try_route_plan_without_state(&tx)
            .expect("FX route state requirement should be deterministic"),
        None
    );
    assert_eq!(
        router
            .try_route_plan_with_state(&tx, &state)
            .expect("state-backed FX plan should resolve"),
        expected
    );
    let view = state.view();
    assert_eq!(
        router
            .try_route_plan_with_view(&tx, &view)
            .expect("state-view FX plan should resolve"),
        expected
    );
    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world(
            &routing_policy,
            &lane_catalog,
            &dataspace_catalog,
            &tx,
            view.world(),
        )
        .expect("world-backed FX plan should resolve"),
        expected
    );

    let strict_metadata = part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE);
    let strict_tx = sample_transaction_with_metadata(
        &fixture.authority,
        fixture.authority_keypair.private_key(),
        vec![settlement_instruction],
        strict_metadata,
    );
    assert_eq!(
        router.try_route_plan_with_state(&strict_tx, &state),
        Err(conflicting_target_error(
            fixture.source_dataspace,
            fixture.destination_dataspace,
        ))
    );
}

#[test]
fn asset_home_coverage_burn_global_binding_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Burn,
        QuantityRouteScenario::GlobalStoredAlias,
        Some("burn alias lookup should defer to state"),
        "stored alias burn route must resolve with state",
    );
}

#[test]
fn asset_home_coverage_modify_asset_metadata_permission_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset::CanModifyAssetMetadataWithDefinition {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn asset_home_coverage_unregister_asset_definition_permission_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset_definition::CanUnregisterAssetDefinition {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn asset_home_extra_coverage_mint_permission_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset::CanMintAssetWithDefinition {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn asset_home_extra_coverage_burn_permission_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset::CanBurnAssetWithDefinition {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn asset_home_more_coverage_modify_definition_metadata_permission_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset_definition::CanModifyAssetDefinitionMetadata {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn asset_home_more_coverage_revoke_modify_definition_metadata_permission_uses_stored_alias() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Revoke::account_permission(
            iroha_executor_data_model::permission::asset_definition::CanModifyAssetDefinitionMetadata {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[derive(Clone, Copy)]
enum OpaqueGlobalRouteScenario {
    TransferWithoutAlias,
    MintWithoutAlias,
    MintWithStoredAlias,
    AuthorityRule(AssetQuantityOperation),
}

impl OpaqueGlobalRouteScenario {
    fn operation(self) -> AssetQuantityOperation {
        match self {
            Self::TransferWithoutAlias => AssetQuantityOperation::Transfer,
            Self::MintWithoutAlias | Self::MintWithStoredAlias => AssetQuantityOperation::Mint,
            Self::AuthorityRule(operation) => operation,
        }
    }
}

fn assert_opaque_global_asset_route(scenario: OpaqueGlobalRouteScenario) {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let operation = scenario.operation();
    let receiver = match operation {
        AssetQuantityOperation::Transfer => gen_account_in("wonderland").0,
        AssetQuantityOperation::Mint | AssetQuantityOperation::Burn => sender_id.clone(),
    };
    let dataspace_id = DataSpaceId::new(10);
    let lane_id = LaneId::new(2);
    let dataspace_catalog = dataspace_catalog(&[(dataspace_id, "paynet")]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane_id, dataspace_id),
    ]);
    let rules = if matches!(scenario, OpaqueGlobalRouteScenario::AuthorityRule(_)) {
        vec![LaneRoutingRule {
            lane: lane_id,
            dataspace: Some(dataspace_id),
            matcher: LaneRoutingMatcher {
                account: Some(sender_id.to_string()),
                instruction: None,
                description: None,
            },
        }]
    } else {
        vec![]
    };
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, rules),
        dataspace_catalog.clone(),
        lane_catalog.clone(),
    );
    let transparent_asset_definition = test_asset_definition_id("cash", "paynet", "xor");
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&transparent_asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![operation.instruction(
            AssetId::of(opaque_asset_definition.clone(), sender_id.clone()),
            receiver,
        )],
    );
    let stored_alias =
        matches!(scenario, OpaqueGlobalRouteScenario::MintWithStoredAlias).then_some("xor#paynet");
    let mut state = state_with_global_asset_definition(
        &sender_id,
        &opaque_asset_definition,
        "xor",
        stored_alias,
        dataspace_catalog,
        lane_catalog,
    );
    if stored_alias.is_none() {
        let scope_entry = account_scope_entry(dataspace_id);
        state
            .world
            .account_scope_directory
            .insert(sender_id, scope_entry);
    }

    let expected = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    match scenario {
        OpaqueGlobalRouteScenario::TransferWithoutAlias => assert_eq!(
            router
                .try_route_with_view(&tx, &state.view())
                .expect("known global asset route must resolve"),
            expected
        ),
        OpaqueGlobalRouteScenario::MintWithoutAlias => assert_eq!(
            router
                .try_route_with_state(&tx, &state)
                .expect("known opaque global mint must use state-aware routing"),
            expected
        ),
        OpaqueGlobalRouteScenario::MintWithStoredAlias => {
            assert_eq!(
                router
                    .try_route_without_state(&tx)
                    .expect("known opaque global mint should defer to state"),
                None
            );
            assert_eq!(
                router
                    .try_route_with_state(&tx, &state)
                    .expect("global mint must ignore the stored private home alias"),
                expected
            );
        }
        OpaqueGlobalRouteScenario::AuthorityRule(operation) => {
            let (without_state_message, route_message, plan_message) = match operation {
                AssetQuantityOperation::Mint => (
                    "known opaque global mint should defer to state",
                    "global mint must not route to the authority account dataspace",
                    "global mint plan must keep the universal coordinator",
                ),
                AssetQuantityOperation::Burn => (
                    "known opaque global burn should defer to state",
                    "global burn must not route to the authority account dataspace",
                    "global burn plan must keep the universal coordinator",
                ),
                AssetQuantityOperation::Transfer => (
                    "known opaque global transfer should defer to state",
                    "global transfer must not route to the authority account dataspace",
                    "global transfer plan must keep the universal coordinator",
                ),
            };
            assert_eq!(
                router
                    .try_route_without_state(&tx)
                    .expect(without_state_message),
                None
            );
            assert_eq!(
                router
                    .try_route_with_state(&tx, &state)
                    .expect(route_message),
                expected
            );
            assert_eq!(
                router
                    .try_route_plan_with_view(&tx, &state.view())
                    .expect(plan_message)
                    .coordinator_route(),
                expected
            );
        }
    }
}

#[test]
fn known_opaque_global_asset_without_home_alias_routes_to_universal() {
    assert_opaque_global_asset_route(OpaqueGlobalRouteScenario::TransferWithoutAlias);
}

#[test]
fn known_opaque_global_asset_mint_without_home_alias_routes_to_universal() {
    assert_opaque_global_asset_route(OpaqueGlobalRouteScenario::MintWithoutAlias);
}

#[test]
fn known_opaque_global_asset_mint_with_stored_private_home_alias_routes_to_universal() {
    assert_opaque_global_asset_route(OpaqueGlobalRouteScenario::MintWithStoredAlias);
}

#[test]
fn known_opaque_global_asset_mint_ignores_authority_account_rule_override() {
    assert_opaque_global_asset_route(OpaqueGlobalRouteScenario::AuthorityRule(
        AssetQuantityOperation::Mint,
    ));
}

#[test]
fn known_opaque_global_asset_transfer_ignores_authority_account_rule_override() {
    assert_opaque_global_asset_route(OpaqueGlobalRouteScenario::AuthorityRule(
        AssetQuantityOperation::Transfer,
    ));
}

#[test]
fn known_opaque_global_asset_burn_ignores_authority_account_rule_override() {
    assert_opaque_global_asset_route(OpaqueGlobalRouteScenario::AuthorityRule(
        AssetQuantityOperation::Burn,
    ));
}

#[test]
fn opaque_asset_transfer_uses_single_lane_legacy_dataspace_fallback() {
    assert_opaque_restricted_alias_route(OpaqueRestrictedAliasRoute::LegacySingleLane);
}

#[derive(Clone, Copy)]
enum UnresolvedAssetScopeScenario {
    SinglePrivate,
    UniversalAndPrivate,
    MultiplePrivate,
}

fn assert_unresolved_asset_scope_route(scenario: UnresolvedAssetScopeScenario) {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (receiver_id, _) = gen_account_in("wonderland");
    let first_dataspace = DataSpaceId::new(10);
    let second_dataspace = DataSpaceId::new(11);
    let (dataspace_catalog, lane_catalog) = match scenario {
        UnresolvedAssetScopeScenario::SinglePrivate
        | UnresolvedAssetScopeScenario::UniversalAndPrivate => (
            dataspace_catalog(&[(first_dataspace, "paynet")]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (LaneId::new(2), first_dataspace),
            ]),
        ),
        UnresolvedAssetScopeScenario::MultiplePrivate => (
            dataspace_catalog(&[(first_dataspace, "paynet"), (second_dataspace, "bankb")]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (LaneId::new(2), first_dataspace),
                (LaneId::new(3), second_dataspace),
            ]),
        ),
    };
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog.clone(),
        lane_catalog.clone(),
    );
    let transparent_asset_definition = test_asset_definition_id("cash", "paynet", "pkr");
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&transparent_asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let transfer = Transfer::asset_quantity(
        AssetId::of(opaque_asset_definition, sender_id.clone()),
        1_u32,
        receiver_id,
    );
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(transfer)],
    );

    let (state, account_id) = match scenario {
        UnresolvedAssetScopeScenario::SinglePrivate => {
            let scope_entry = account_scope_entry(first_dataspace);
            let state = state_with_account_scope_entries(
                &[(sender_id.clone(), scope_entry)],
                dataspace_catalog,
            );
            state.nexus.write().lane_catalog = lane_catalog;
            (state, None)
        }
        UnresolvedAssetScopeScenario::UniversalAndPrivate
        | UnresolvedAssetScopeScenario::MultiplePrivate => {
            let uaid = UniversalAccountId::from_hash(Hash::new(match scenario {
                UnresolvedAssetScopeScenario::UniversalAndPrivate => {
                    b"router::uaid-bound-sender".as_slice()
                }
                UnresolvedAssetScopeScenario::MultiplePrivate => {
                    b"router::multi-private-uaid".as_slice()
                }
                UnresolvedAssetScopeScenario::SinglePrivate => unreachable!(),
            }));
            let mut state = blank_state();
            state.nexus.write().dataspace_catalog = dataspace_catalog;
            state.nexus.write().lane_catalog = lane_catalog;
            let sender = Account::new(sender_id.clone())
                .with_uaid(Some(uaid))
                .build(&sender_id);
            let (account_id, account_value) = sender.into_key_value();
            state
                .world
                .accounts
                .insert(account_id.clone(), account_value);
            let mut scope_entry =
                crate::nexus::space_directory::AccountScopeDirectoryEntry::default();
            if matches!(scenario, UnresolvedAssetScopeScenario::UniversalAndPrivate) {
                scope_entry.ensure_dataspace(DataSpaceId::UNIVERSAL);
            }
            scope_entry.ensure_dataspace(first_dataspace);
            if matches!(scenario, UnresolvedAssetScopeScenario::MultiplePrivate) {
                scope_entry.ensure_dataspace(second_dataspace);
            }
            state
                .world
                .account_scope_directory
                .insert(account_id.clone(), scope_entry);
            let mut bindings = crate::nexus::space_directory::UaidDataspaceBindings::default();
            bindings.bind_account(first_dataspace, account_id.clone());
            if matches!(scenario, UnresolvedAssetScopeScenario::MultiplePrivate) {
                bindings.bind_account(second_dataspace, account_id.clone());
            }
            state.world.uaid_dataspaces.insert(uaid, bindings);
            (state, Some(account_id))
        }
    };

    match scenario {
        UnresolvedAssetScopeScenario::SinglePrivate => {
            assert_eq!(
                router
                    .try_route_without_state(&tx)
                    .expect("opaque asset transfer should defer to state"),
                None
            );
            assert_eq!(
                router
                    .try_route_with_view(&tx, &state.view())
                    .expect("opaque asset transfer should fall back to sender account scope"),
                RoutingDecision::new(LaneId::new(2), first_dataspace)
            );
        }
        UnresolvedAssetScopeScenario::UniversalAndPrivate => {
            assert_eq!(
                router
                    .try_route_without_state(&tx)
                    .expect("opaque asset transfer should defer to state"),
                None
            );
            assert_eq!(
                router
                    .try_route_with_view(&tx, &state.view())
                    .expect("ambiguous account scope should use the default route"),
                RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
            );
        }
        UnresolvedAssetScopeScenario::MultiplePrivate => {
            let account_id = account_id.expect("multi-private scenario must register the account");
            assert_eq!(
                state.view().world().dataspace_for_account(&account_id),
                Some(first_dataspace)
            );
            assert_eq!(
                router
                    .try_route_with_view(&tx, &state.view())
                    .expect("multi-dataspace account should use the default route"),
                RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
            );
        }
    }
}

#[test]
fn opaque_asset_transfer_routes_to_sender_single_scope_when_asset_definition_unresolved() {
    assert_unresolved_asset_scope_route(UnresolvedAssetScopeScenario::SinglePrivate);
}

#[test]
fn opaque_asset_transfer_with_universal_and_private_account_scope_uses_default_route() {
    assert_unresolved_asset_scope_route(UnresolvedAssetScopeScenario::UniversalAndPrivate);
}

#[test]
fn opaque_asset_transfer_with_multiple_private_account_bindings_uses_default_route() {
    assert_unresolved_asset_scope_route(UnresolvedAssetScopeScenario::MultiplePrivate);
}

#[test]
fn explicit_lane_rule_infers_target_dataspace_for_domain_write() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let dataspace_id = DataSpaceId::new(7);
    let router = ConfigLaneRouter::new(
        universal_single_rule_policy(
            LaneId::SINGLE,
            LaneId::new(3),
            None,
            Some(authority_id.to_string()),
            Some("register::domain".to_string()),
        ),
        dataspace_catalog(&[(dataspace_id, "acme")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(3), dataspace_id),
        ]),
    );
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("merchant", "acme", "domain id")],
    );

    assert_eq!(
        router.try_route(&tx).expect("domain route must resolve"),
        RoutingDecision::new(LaneId::new(3), dataspace_id)
    );
}

#[test]
fn mixed_domain_write_targets_across_dataspaces_build_native_amx_plan() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        part4_mixed_domain_registrations(),
    );

    let plan = router
        .try_route_plan(&tx)
        .expect("mixed domain writes should build a native AMX plan");
    let RoutingPlan::NativeAmx(plan) = plan else {
        panic!("mixed domain writes should not collapse to a single route");
    };
    assert_eq!(
        plan.coordinator.route,
        RoutingDecision::new(LaneId::new(2), first_dataspace)
    );
    assert_eq!(
        plan.participants,
        vec![
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(2), first_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(3), second_dataspace),
                RouteLegRole::Participant,
            ),
        ]
    );
}

#[test]
fn mixed_native_and_contract_batch_preserves_all_dataspace_targets() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let native_dataspace = DataSpaceId::new(7);
    let contract_dataspace = DataSpaceId::new(9);
    let (policy, catalog, lane_catalog, router) = three_dataspace_contract_router();
    let executable = Executable::Batch(
        vec![
            ExecutableBatchItem::Instruction(domain_reg("merchant", "signer", "native domain id")),
            ExecutableBatchItem::ContractCall(sample_contract_invocation(
                &authority_id,
                contract_dataspace,
                77,
            )),
        ]
        .into(),
    );
    let tx = sample_executable_transaction(
        &authority_id,
        authority_keypair.private_key(),
        executable.clone(),
    );
    let expected = RoutingPlan::native_amx(
        RoutingDecision::new(LaneId::new(2), native_dataspace),
        vec![
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(2), native_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(4), contract_dataspace),
                RouteLegRole::Participant,
            ),
        ],
    );

    assert_eq!(
        router
            .try_route_plan(&tx)
            .expect("mixed batch must retain native and contract targets"),
        expected
    );

    let state = blank_state();
    install_router_nexus(&state, &router);
    let state_view = state.view();
    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world(
            &policy,
            &lane_catalog,
            &catalog,
            &tx,
            state_view.world(),
        )
        .expect("world-backed mixed-batch routing must retain every target"),
        expected
    );

    let metadata = part4_strict_amx_metadata(AMX_POLICY_REJECT_CROSS_DATASPACE);
    let strict_tx = sample_executable_transaction_with_metadata(
        &authority_id,
        authority_keypair.private_key(),
        executable,
        metadata,
    );
    assert_eq!(
        router.try_route_plan(&strict_tx),
        Err(conflicting_target_error(
            native_dataspace,
            contract_dataspace,
        ))
    );
}

#[test]
fn primary_alias_compare_and_set_across_dataspaces_builds_native_amx_plan() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = part4_dual_dataspace_router(Vec::new());
    let expected = resolved_account_alias("merchant@acme", first_dataspace);
    let replacement = resolved_account_alias("merchant@bank", second_dataspace);
    let instruction = CompareAndSetPrimaryAccountAlias::new(
        authority_id.clone(),
        Some(expected.clone()),
        Some(replacement.clone()),
    );
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![InstructionBox::from(instruction.clone())],
    );

    let expected_plan = RoutingPlan::native_amx(
        RoutingDecision::new(LaneId::new(2), first_dataspace),
        vec![
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(2), first_dataspace),
                RouteLegRole::Participant,
            ),
            RouteLeg::new(
                RoutingDecision::new(LaneId::new(3), second_dataspace),
                RouteLegRole::Participant,
            ),
        ],
    );
    assert_eq!(
        router
            .try_route_plan(&tx)
            .expect("cross-dataspace primary alias change must route through native AMX"),
        expected_plan
    );

    let reversed = CompareAndSetPrimaryAccountAlias::new(
        authority_id.clone(),
        Some(replacement),
        Some(expected),
    );
    let reversed_tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![InstructionBox::from(reversed)],
    );
    assert_eq!(
        router
            .try_route_plan(&reversed_tx)
            .expect("alias ordering must not change the native AMX route"),
        expected_plan
    );

    let state = blank_state();
    install_router_nexus(&state, &router);
    assert_eq!(
        router
            .try_route_plan_with_view(&tx, &state.view())
            .expect("world-aware routing must preserve both alias dataspaces"),
        expected_plan
    );

    let proved_tx = sample_executable_transaction(
        &authority_id,
        authority_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(instruction)]),
    );
    assert_eq!(
        router
            .try_route_plan(&proved_tx)
            .expect("proved overlays must preserve both alias dataspaces"),
        expected_plan
    );
}

#[test]
fn primary_alias_compare_and_set_same_dataspace_stays_single_route() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let dataspace = DataSpaceId::new(7);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog(&[(dataspace, "acme")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(2), dataspace),
        ]),
    );
    let instruction = CompareAndSetPrimaryAccountAlias::new(
        authority_id.clone(),
        Some(resolved_account_alias("old@acme", dataspace)),
        Some(resolved_account_alias("new@acme", dataspace)),
    );
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![InstructionBox::from(instruction)],
    );

    assert_eq!(
        router
            .try_route_plan(&tx)
            .expect("same-dataspace alias change must remain local"),
        RoutingPlan::single(RoutingDecision::new(LaneId::new(2), dataspace))
    );

    let empty = CompareAndSetPrimaryAccountAlias::new(authority_id.clone(), None, None);
    let empty_tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![InstructionBox::from(empty)],
    );
    assert_eq!(
        router
            .try_route_plan(&empty_tx)
            .expect("empty compare-and-set must keep account fallback routing"),
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL,))
    );
}
