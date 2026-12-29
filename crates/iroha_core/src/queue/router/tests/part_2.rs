#[test]
fn route_resolution_rejects_missing_default_lane() {
    assert_route_resolution_failure(RouteResolutionFailure::MissingDefaultLane);
}

#[test]
fn route_resolution_rejects_missing_default_dataspace() {
    assert_route_resolution_failure(RouteResolutionFailure::MissingDefaultDataspace);
}

#[test]
fn route_resolution_accepts_dynamic_dataspace_on_default_public_lane() {
    let dynamic_dataspace = DataSpaceId::new(4_242);
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let catalog = dataspace_catalog(&[]);
    let decision = RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace);

    assert_eq!(
        resolve_routing_decision(decision, &lane_catalog, &catalog),
        Ok(decision)
    );
}

#[test]
fn route_resolution_rejects_unknown_dataspace_on_non_default_universal_lane() {
    let dynamic_dataspace = DataSpaceId::new(4_242);
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::new(2), DataSpaceId::UNIVERSAL)]);
    let catalog = dataspace_catalog(&[]);
    let err = resolve_routing_decision(
        RoutingDecision::new(LaneId::new(2), dynamic_dataspace),
        &lane_catalog,
        &catalog,
    )
    .expect_err("non-default universal lanes must not accept unknown dataspaces");

    assert!(matches!(
        err,
        RoutingResolveError::UnknownDataspace { dataspace_id }
            if dataspace_id == dynamic_dataspace
    ));
}

#[test]
fn route_resolution_rejects_dynamic_dataspace_on_dataspace_scoped_lane() {
    let configured_dataspace = DataSpaceId::new(7);
    let dynamic_dataspace = DataSpaceId::new(4_242);
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::SINGLE, configured_dataspace)]);
    let catalog = dataspace_catalog(&[(configured_dataspace, "configured")]);
    let err = resolve_routing_decision(
        RoutingDecision::new(LaneId::SINGLE, dynamic_dataspace),
        &lane_catalog,
        &catalog,
    )
    .expect_err("dataspace-scoped lanes must not accept unknown dataspaces");

    assert!(matches!(
        err,
        RoutingResolveError::UnknownDataspace { dataspace_id }
            if dataspace_id == dynamic_dataspace
    ));
}

#[test]
fn route_resolution_rejects_universal_when_catalog_omits_universal() {
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let catalog = DataSpaceCatalog::new(vec![iroha_data_model::nexus::DataSpaceMetadata {
        id: DataSpaceId::new(7),
        alias: "configured".to_owned(),
        description: None,
        fault_tolerance: 1,
    }])
    .expect("catalog without universal");
    let err = resolve_routing_decision(
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        &lane_catalog,
        &catalog,
    )
    .expect_err("reserved universal dataspace still needs a catalog entry");

    assert!(matches!(
        err,
        RoutingResolveError::UnknownDataspace { dataspace_id }
            if dataspace_id == DataSpaceId::UNIVERSAL
    ));
}

#[test]
fn dataspace_alias_target_with_world_resolves_active_sns_dataspace() {
    let (authority_id, _) = gen_account_in("wonderland");
    let catalog = dataspace_catalog(&[]);
    let world = world_with_dynamic_dataspace("alpha", &authority_id);
    let view = world.view();
    let expected = crate::sns::dataspace_id_for_sns_alias("alpha").expect("dynamic id");

    assert_eq!(
        dataspace_alias_target_with_world("alpha", Some(&catalog), &view, Some(0)),
        Some(expected)
    );
    assert_eq!(
        dataspace_alias_target_with_world("missing", Some(&catalog), &view, Some(0)),
        None
    );
    assert_eq!(
        dataspace_alias_target_with_world("alpha", Some(&catalog), &view, None),
        None
    );
}

#[test]
fn dataspace_alias_target_with_world_rejects_inactive_sns_dataspace_at_ledger_time() {
    let (authority_id, _) = gen_account_in("wonderland");
    let catalog = dataspace_catalog(&[]);
    let world = world_with_dynamic_dataspace_until("alpha", &authority_id, 10);
    let view = world.view();
    let expected = crate::sns::dataspace_id_for_sns_alias("alpha").expect("dynamic id");

    assert_eq!(
        dataspace_alias_target_with_world("alpha", Some(&catalog), &view, Some(9)),
        Some(expected)
    );
    assert_eq!(
        dataspace_alias_target_with_world("alpha", Some(&catalog), &view, Some(10)),
        None
    );
}

#[test]
fn evaluate_policy_with_catalog_and_world_resolves_static_alias_without_ledger_time() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let static_dataspace = DataSpaceId::new(7);
    let catalog = dataspace_catalog(&[(static_dataspace, "alpha")]);
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("static", "alpha", "domain")],
    );
    let world = crate::state::World::default();
    let view = world.view();

    assert_eq!(
        evaluate_policy_with_catalog_and_world(&policy, &lane_catalog, &catalog, &tx, &view)
            .expect("static alias should resolve without a ledger time"),
        RoutingDecision::new(LaneId::SINGLE, static_dataspace)
    );
}

#[test]
fn evaluate_policy_with_catalog_and_world_at_respects_dynamic_sns_ledger_time() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let catalog = dataspace_catalog(&[]);
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("dynamic", "alpha", "domain")],
    );
    let world = world_with_dynamic_dataspace_until("alpha", &authority_id, 10);
    let view = world.view();
    let expected = crate::sns::dataspace_id_for_sns_alias("alpha").expect("dynamic id");

    assert_eq!(
        evaluate_policy_with_catalog_and_world_at(&policy, &lane_catalog, &catalog, &tx, &view, 9,)
            .expect("active dynamic route should resolve"),
        RoutingDecision::new(LaneId::SINGLE, expected)
    );
    assert_eq!(
        evaluate_policy_with_catalog_and_world_at(
            &policy,
            &lane_catalog,
            &catalog,
            &tx,
            &view,
            10,
        )
        .expect("inactive dynamic route should fall back to default"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
    assert_eq!(
        evaluate_policy_with_catalog_and_world(&policy, &lane_catalog, &catalog, &tx, &view)
            .expect("no-time world route should fall back to static catalog only"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn evaluate_policy_plan_with_catalog_and_world_at_respects_dynamic_sns_ledger_time() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let catalog = dataspace_catalog(&[]);
    let lane_catalog = catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("dynamic", "alpha", "domain")],
    );
    let world = world_with_dynamic_dataspace_until("alpha", &authority_id, 10);
    let view = world.view();
    let expected = crate::sns::dataspace_id_for_sns_alias("alpha").expect("dynamic id");

    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world_at(
            &policy,
            &lane_catalog,
            &catalog,
            &tx,
            &view,
            9,
        )
        .expect("active dynamic plan should resolve"),
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, expected))
    );
    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world_at(
            &policy,
            &lane_catalog,
            &catalog,
            &tx,
            &view,
            10,
        )
        .expect("inactive dynamic plan should fall back to default"),
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL))
    );
    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world(&policy, &lane_catalog, &catalog, &tx, &view)
            .expect("no-time world plan should fall back to static catalog only"),
        RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL))
    );
}

fn instruction_rule_router(matcher: &str) -> ConfigLaneRouter {
    ConfigLaneRouter::new(
        universal_single_rule_policy(
            LaneId::SINGLE,
            LaneId::new(1),
            None,
            None,
            Some(matcher.to_string()),
        ),
        DataSpaceCatalog::default(),
        catalog_with_lanes(&[LaneId::SINGLE, LaneId::new(1)]),
    )
}

#[test]
fn matches_register_domain_rule() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let router = instruction_rule_router("register::domain");
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![domain_reg("castle", "universal", "domain id")],
    );

    let state = blank_state();
    install_router_nexus(&state, &router);
    let decision = router.route_with_view(&tx, &state.view());
    assert_eq!(decision.lane_id, LaneId::new(1));
}

#[test]
fn matches_smartcontract_deploy_rule() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let router = instruction_rule_router("smartcontract::deploy");
    let code = vec![0xCA, 0xFE, 0xBA, 0xBE];
    let state = blank_state();
    install_router_nexus(&state, &router);
    let code_hash = Hash::new(&code);
    let cases = [
        InstructionBox::from(RegisterSmartContractBytes {
            code_hash,
            code: code.clone(),
        }),
        InstructionBox::from(UploadSmartContractCodeChunk {
            code_hash,
            total_size: u64::try_from(code.len()).unwrap(),
            chunk_index: 0,
            chunk_count: 1,
            chunk: code,
        }),
        InstructionBox::from(FinalizeSmartContractCodeUpload {
            code_hash,
            total_size: 4,
            chunk_count: 1,
        }),
    ];
    for instruction in cases {
        let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);
        let decision = router.route_with_view(&tx, &state.view());
        assert_eq!(decision.lane_id, LaneId::new(1));
    }
}

fn native_zk_route_cases(
    asset_definition: &AssetDefinitionId,
    account: &AccountId,
    transfer_label: &'static str,
) -> Vec<(&'static str, InstructionBox)> {
    let proof = || {
        ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), vec![0xCA, 0xFE]),
            VerifyingKeyId::new("halo2/ipa", "zk-route-test"),
        )
    };
    vec![
        (
            "shield",
            Shield::new(
                asset_definition.clone(),
                account.clone(),
                10_u128,
                [0x44; 32],
                ConfidentialEncryptedPayload::new([0x11; 32], [0x22; 24], vec![0x33; 16]),
            )
            .into(),
        ),
        (
            transfer_label,
            ZkTransfer::new(
                asset_definition.clone(),
                vec![[0x55; 32]],
                vec![[0x66; 32]],
                proof(),
                Some([0x77; 32]),
            )
            .into(),
        ),
        (
            "unshield",
            Unshield::new(
                asset_definition.clone(),
                account.clone(),
                5_u128,
                vec![[0x88; 32]],
                proof(),
                Some([0x99; 32]),
            )
            .into(),
        ),
    ]
}

#[test]
fn matches_native_zk_instruction_rules() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let lane_id = LaneId::new(2);
    let dataspace_id = DataSpaceId::new(10);
    let asset_definition = test_asset_definition_id("cash", "is", "unit");

    for (matcher, instruction) in
        native_zk_route_cases(&asset_definition, &alice_id, "zk::zk_transfer")
    {
        let policy = universal_single_rule_policy(
            LaneId::SINGLE,
            lane_id,
            Some(dataspace_id),
            None,
            Some(matcher.to_string()),
        );
        let router = ConfigLaneRouter::new(
            policy,
            dataspace_catalog(&[(dataspace_id, "is")]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (lane_id, dataspace_id),
            ]),
        );
        let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);

        assert_eq!(
            router
                .try_route(&tx)
                .unwrap_or_else(|err| panic!("{matcher} should route: {err:?}")),
            RoutingDecision::new(lane_id, dataspace_id),
            "{matcher} should match the native ZK instruction"
        );
    }
}

fn default_single_dataspace_router_fixture(
    alias: &str,
) -> (
    DataSpaceId,
    LaneId,
    DataSpaceCatalog,
    LaneCatalog,
    ConfigLaneRouter,
) {
    let dataspace_id = DataSpaceId::new(10);
    let lane_id = LaneId::new(2);
    let dataspace_catalog = dataspace_catalog(&[(dataspace_id, alias)]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (lane_id, dataspace_id),
    ]);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog.clone(),
        lane_catalog.clone(),
    );
    (
        dataspace_id,
        lane_id,
        dataspace_catalog,
        lane_catalog,
        router,
    )
}

fn paynet_cbuae_router() -> (DataSpaceId, DataSpaceId, ConfigLaneRouter) {
    let paynet = DataSpaceId::new(10);
    let cbuae = DataSpaceId::new(11);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog(&[(paynet, "paynet"), (cbuae, "cbuae")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(2), paynet),
            (LaneId::new(3), cbuae),
        ]),
    );
    (paynet, cbuae, router)
}

#[test]
fn native_zk_asset_instruction_routes_to_asset_definition_dataspace_without_explicit_rule() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("is");
    let asset_definition = test_asset_definition_id("cash", "is", "unit");

    for (label, instruction) in native_zk_route_cases(&asset_definition, &alice_id, "zk_transfer") {
        let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);

        assert_eq!(
            router
                .try_route(&tx)
                .unwrap_or_else(|err| panic!("{label} should route: {err:?}")),
            RoutingDecision::new(lane_id, dataspace_id),
            "{label} should route from its asset definition dataspace"
        );
    }
}

#[test]
fn contract_call_routes_to_contract_address_dataspace_without_explicit_rule() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let contract_address = sample_contract_address(&alice_id, 0, dataspace_id);
    let invocation = iroha_data_model::transaction::executable::ContractInvocation {
        contract_address,
        expected_code_hash: iroha_crypto::Hash::new(b"router-contract-code"),
        entrypoint: "transfer".to_owned(),
        arguments: None,
    };
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        iroha_data_model::transaction::Executable::ContractCall(invocation),
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("contract call route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn asset_home_proved_coverage_overlay_domain_routes_to_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![domain_reg("merchant", "paynet", "domain id")]),
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("proved overlay domain route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn asset_home_proved_coverage_overlay_conflicting_domains_route_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_first_dataspace, _second_dataspace, router) = paynet_cbuae_router();
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![
            domain_reg("merchant", "paynet", "domain id"),
            domain_reg("issuer", "cbuae", "domain id"),
        ]),
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("mixed proved overlay domain targets should route to AMX coordinator"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn asset_home_proved_coverage_overlay_permission_routes_to_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let permission: Permission = CanPublishSpaceDirectoryManifest {
        dataspace: dataspace_id,
    }
    .into();
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(Grant::account_permission(
            permission, bob_id,
        ))]),
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("proved overlay dataspace permission route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn asset_home_proved_coverage_overlay_conflicting_permissions_route_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (first_dataspace, second_dataspace, router) = paynet_cbuae_router();
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(part4_mixed_dataspace_permissions(
            &alice_id,
            first_dataspace,
            second_dataspace,
        )),
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("mixed proved overlay permissions should route to AMX coordinator"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn asset_home_proved_state_coverage_overlay_mint_global_binding_routes_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_dataspace_id, _, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(Mint::asset_quantity(
            1_u32,
            AssetId::of(asset_definition.clone(), alice_id.clone()),
        ))]),
    );
    let state = state_with_global_asset_definition(
        &alice_id,
        &asset_definition,
        "pkr",
        Some("pkr#paynet"),
        dataspace_catalog,
        lane_catalog,
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("proved overlay mint needs state for stored alias"),
        None
    );
    assert_state_and_world_route(
        &router,
        &tx,
        &state,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "proved overlay mint route must resolve with state",
        "proved overlay mint route must resolve with world",
    );
}

#[test]
fn asset_home_proved_state_coverage_overlay_permission_uses_stored_alias_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
                asset_definition: asset_definition.clone(),
            },
            bob_id,
        ))]),
    );
    let state = state_with_global_asset_definition(
        &alice_id,
        &asset_definition,
        "pkr",
        Some("pkr#paynet"),
        dataspace_catalog,
        lane_catalog,
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("proved overlay permission needs state for stored alias"),
        None
    );
    assert_state_and_world_route(
        &router,
        &tx,
        &state,
        RoutingDecision::new(lane_id, dataspace_id),
        "proved overlay permission route must resolve with state",
        "proved overlay permission route must resolve with world",
    );
}

#[test]
fn asset_home_proved_state_coverage_overlay_state_resolved_conflict_routes_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_paynet, _, router) = paynet_cbuae_router();
    let dataspace_catalog = router.dataspace_catalog.as_ref().clone();
    let lane_catalog = router.lane_catalog.as_ref().clone();
    let asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![
            InstructionBox::from(Mint::asset_quantity(
                1_u32,
                AssetId::of(asset_definition.clone(), alice_id.clone()),
            )),
            domain_reg("issuer", "cbuae", "domain id"),
        ]),
    );
    let state = state_with_global_asset_definition(
        &alice_id,
        &asset_definition,
        "pkr",
        Some("pkr#paynet"),
        dataspace_catalog,
        lane_catalog,
    );

    assert_state_and_world_route(
        &router,
        &tx,
        &state,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "state-resolved proved overlay targets should route to AMX coordinator",
        "state-resolved world overlay targets should route to AMX coordinator",
    );
}

#[test]
fn asset_home_proved_settlement_coverage_overlay_dvp_routes_to_common_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let delivery_definition = settlement_asset_definition("paynet", "bond");
    let payment_definition = settlement_asset_definition("paynet", "cash");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(DvpIsi::new(
            "proved-dvp-common".parse().expect("settlement id"),
            SettlementLeg::new(delivery_definition, 1_u32, alice_id.clone(), bob_id.clone()),
            SettlementLeg::new(payment_definition, 1_u32, bob_id, alice_id.clone()),
            SettlementPlan::new(
                SettlementExecutionOrder::DeliveryThenPayment,
                SettlementAtomicity::AllOrNothing,
            ),
        ))]),
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("proved DVP route should be state-free"),
        Some(RoutingDecision::new(lane_id, dataspace_id))
    );
    assert_eq!(
        router
            .try_route(&tx)
            .expect("proved DVP route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn asset_home_proved_settlement_coverage_overlay_pvp_cross_dataspace_routes_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let paynet = DataSpaceId::new(10);
    let cbuae = DataSpaceId::new(11);
    let router = ConfigLaneRouter::new(
        LaneRoutingPolicy {
            default_lane: LaneId::new(2),
            default_dataspace: paynet,
            rules: vec![],
        },
        dataspace_catalog(&[(paynet, "paynet"), (cbuae, "cbuae")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(2), paynet),
            (LaneId::new(3), cbuae),
        ]),
    );
    let primary_definition = settlement_asset_definition("paynet", "usd");
    let counter_definition = settlement_asset_definition("cbuae", "aed");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(PvpIsi::new(
            "proved-pvp-cross".parse().expect("settlement id"),
            SettlementLeg::new(primary_definition, 1_u32, alice_id.clone(), bob_id.clone()),
            SettlementLeg::new(counter_definition, 1_u32, bob_id, alice_id.clone()),
            SettlementPlan::new(
                SettlementExecutionOrder::DeliveryThenPayment,
                SettlementAtomicity::AllOrNothing,
            ),
        ))]),
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("proved cross-dataspace PVP route should be state-free"),
        Some(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL))
    );
    assert_eq!(
        router
            .try_route(&tx)
            .expect("proved cross-dataspace PVP route must resolve"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn asset_home_proved_settlement_overlay_dvp_global_bindings_route_to_universal() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let (_, _, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let delivery_definition = settlement_asset_definition("universal", "bond");
    let payment_definition = settlement_asset_definition("universal", "cash");
    let opaque_delivery =
        AssetDefinitionId::parse_address_literal(&delivery_definition.canonical_address())
            .expect("opaque delivery definition id");
    let opaque_payment =
        AssetDefinitionId::parse_address_literal(&payment_definition.canonical_address())
            .expect("opaque payment definition id");
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(DvpIsi::new(
            "proved-dvp-alias".parse().expect("settlement id"),
            SettlementLeg::new(opaque_delivery, 1_u32, alice_id.clone(), bob_id.clone()),
            SettlementLeg::new(opaque_payment, 1_u32, bob_id, alice_id.clone()),
            SettlementPlan::new(
                SettlementExecutionOrder::DeliveryThenPayment,
                SettlementAtomicity::AllOrNothing,
            ),
        ))]),
    );
    let mut state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(delivery_definition.clone())
                .with_name("bond".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::Global)
                .build(&alice_id),
            AssetDefinition::numeric(payment_definition.clone())
                .with_name("cash".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::Global)
                .build(&alice_id),
        ],
        dataspace_catalog,
        lane_catalog,
    );
    bind_asset_definition_alias(&mut state, &delivery_definition, "bond#paynet");
    bind_asset_definition_alias(&mut state, &payment_definition, "cash#paynet");

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("proved opaque DVP needs state for stored aliases"),
        None
    );
    assert_state_and_world_route(
        &router,
        &tx,
        &state,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "proved opaque DVP route must resolve with state",
        "proved opaque DVP route must resolve with world",
    );
}

#[test]
fn asset_home_proved_account_coverage_overlay_permission_routes_by_destination_account() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let policy = universal_lane_policy(
        LaneId::SINGLE,
        vec![
            LaneRoutingRule {
                lane: LaneId::new(1),
                dataspace: Some(DataSpaceId::new(1)),
                matcher: LaneRoutingMatcher {
                    account: Some(alice_id.to_string()),
                    instruction: None,
                    description: None,
                },
            },
            LaneRoutingRule {
                lane: LaneId::new(2),
                dataspace: Some(DataSpaceId::new(2)),
                matcher: LaneRoutingMatcher {
                    account: Some(bob_id.to_string()),
                    instruction: None,
                    description: None,
                },
            },
        ],
    );
    let router = ConfigLaneRouter::new(
        policy,
        dataspace_catalog(&[(DataSpaceId::new(1), "alice"), (DataSpaceId::new(2), "bob")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(1), DataSpaceId::new(1)),
            (LaneId::new(2), DataSpaceId::new(2)),
        ]),
    );
    let tx = sample_executable_transaction(
        &alice_id,
        alice_keypair.private_key(),
        sample_proved_executable(vec![InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::account::CanModifyAccountMetadata {
                account: alice_id.clone(),
            },
            bob_id,
        ))]),
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("proved account permission route should be state-free"),
        Some(RoutingDecision::new(LaneId::new(2), DataSpaceId::new(2)))
    );
    assert_eq!(
        router
            .try_route(&tx)
            .expect("proved account permission route must resolve"),
        RoutingDecision::new(LaneId::new(2), DataSpaceId::new(2))
    );
}

#[test]
fn contract_instance_activation_routes_to_contract_address_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let instruction = sample_contract_activation(&alice_id, dataspace_id);
    let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);

    assert_eq!(
        router
            .try_route(&tx)
            .expect("contract activation route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn atomic_contract_deployment_routes_to_new_address_dataspace() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let contract_address = sample_contract_address(&alice_id, 0, dataspace_id);
    let instruction = CommitContractDeployment {
        expected_deploy_nonce: 0,
        contract_address,
        code_hash: Hash::new(b"contract-code"),
        contract_alias: "payments::paynet".parse().expect("contract alias"),
        lease_expiry_ms: None,
        expected_previous_contract_address: None,
    };
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(instruction)],
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("atomic contract deployment route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[derive(Clone, Copy)]
enum ContractDeployAmxTarget {
    Private,
    Universal,
}

fn assert_contract_deploy_amx_plan(scenario: ContractDeployAmxTarget) {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (rule_dataspace, rule_lane, contract_dataspace, catalog, lane_catalog) = match scenario {
        ContractDeployAmxTarget::Private => {
            let rule_dataspace = DataSpaceId::new(2);
            let contract_dataspace = DataSpaceId::new(10);
            (
                rule_dataspace,
                LaneId::new(2),
                contract_dataspace,
                dataspace_catalog(&[(rule_dataspace, "zk"), (contract_dataspace, "sbp")]),
                catalog_with_lane_dataspaces(&[
                    (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                    (LaneId::new(2), rule_dataspace),
                    (LaneId::new(3), contract_dataspace),
                ]),
            )
        }
        ContractDeployAmxTarget::Universal => {
            let rule_dataspace = DataSpaceId::new(6647857470246403404);
            (
                rule_dataspace,
                LaneId::new(3),
                DataSpaceId::UNIVERSAL,
                dataspace_catalog(&[(rule_dataspace, "is")]),
                catalog_with_lane_dataspaces(&[
                    (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                    (LaneId::new(3), rule_dataspace),
                ]),
            )
        }
    };
    let router = ConfigLaneRouter::new(
        universal_single_rule_policy(
            LaneId::SINGLE,
            rule_lane,
            Some(rule_dataspace),
            None,
            Some("smartcontract::deploy".to_owned()),
        ),
        catalog,
        lane_catalog,
    );
    let code_registration = sample_smart_contract_code_registration();
    let contract_activation = sample_contract_activation(&alice_id, contract_dataspace);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![code_registration, contract_activation],
    );

    let (resolve_message, plan_message, coordinator, participants) = match scenario {
        ContractDeployAmxTarget::Private => (
            "contract deploy rule and target dataspace should build a native AMX plan",
            "contract deploy should not collapse to a single mismatched route",
            RoutingDecision::new(rule_lane, rule_dataspace),
            vec![
                RouteLeg::new(
                    RoutingDecision::new(rule_lane, rule_dataspace),
                    RouteLegRole::Participant,
                ),
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(3), contract_dataspace),
                    RouteLegRole::Participant,
                ),
            ],
        ),
        ContractDeployAmxTarget::Universal => (
            "universal contract deploy rule should build a native AMX plan",
            "universal contract deploy should not collapse to a mismatched single route",
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            vec![RouteLeg::new(
                RoutingDecision::new(rule_lane, rule_dataspace),
                RouteLegRole::Participant,
            )],
        ),
    };
    let plan = router.try_route_plan(&tx).expect(resolve_message);
    let RoutingPlan::NativeAmx(plan) = plan else {
        panic!("{plan_message}");
    };
    assert_eq!(plan.coordinator.route, coordinator);
    assert_eq!(plan.participants, participants);
}

#[test]
fn smart_contract_deploy_rule_with_target_dataspace_builds_native_amx_plan() {
    assert_contract_deploy_amx_plan(ContractDeployAmxTarget::Private);
}

#[test]
fn smart_contract_deploy_rule_with_universal_target_builds_native_amx_plan() {
    assert_contract_deploy_amx_plan(ContractDeployAmxTarget::Universal);
}

#[test]
fn musubi_package_alias_routes_to_package_namespace_dataspace_without_explicit_rule() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let target = iroha_data_model::musubi::MusubiPackageId::from_parts("mibank.paynet", "fx")
        .expect("package id");
    let alias =
        iroha_data_model::musubi::MusubiShortAlias::new("fx".parse().expect("alias"), target);
    let instruction = iroha_data_model::isi::musubi::SetMusubiShortAlias::new(alias);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(instruction)],
    );

    assert_eq!(
        router.try_route(&tx).expect("musubi route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn untargeted_authority_transaction_routes_to_single_scope_dataspace_with_state() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, catalog, _, router) =
        default_single_dataspace_router_fixture("paynet");
    let code_registration = sample_smart_contract_code_registration();
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![code_registration],
    );

    let scope_entry = account_scope_entry(dataspace_id);
    let state = state_with_account_scope_entries(&[(alice_id, scope_entry)], catalog);
    state.nexus.write().lane_catalog = router.lane_catalog.as_ref().clone();

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("untargeted authority transaction should defer to state"),
        None
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("authority single-scope route must resolve"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn untargeted_universal_authority_transaction_uses_default_lane_with_state() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let default_lane = LaneId::new(1);
    let lane_catalog = catalog_with_lanes(&[LaneId::SINGLE, default_lane]);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(default_lane, Vec::new()),
        DataSpaceCatalog::default(),
        lane_catalog,
    );
    let code_registration = sample_smart_contract_code_registration();
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![code_registration],
    );

    let mut state = blank_state();
    let account = Account::new(alice_id.clone()).build(&alice_id);
    let (account_id, account) = account.into_key_value();
    state.world.accounts.insert(account_id, account);
    install_router_nexus(&state, &router);

    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("universal-only account should use configured default lane"),
        RoutingDecision::new(default_lane, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn matches_set_key_value_rule_without_underscores() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let router = instruction_rule_router("setkeyvalue::account");
    let instruction = SetKeyValue::account(
        alice_id.clone(),
        "flag".parse().expect("metadata key"),
        Json::new("on"),
    );
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(instruction)],
    );

    let state = blank_state();
    install_router_nexus(&state, &router);
    let decision = router.route_with_view(&tx, &state.view());
    assert_eq!(decision.lane_id, LaneId::new(1));
}

#[test]
fn matches_account_alias_scope_rule() {
    let (uae_id, uae_keypair) = gen_account_in("uae");
    let (bank_id, bank_keypair) = gen_account_in("banka");
    let catalog = DataSpaceCatalog::default();

    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        None,
        Some("*@uae.universal".to_string()),
        None,
    );

    let lane_catalog = catalog_with_lanes(&[LaneId::SINGLE, LaneId::new(1)]);
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);

    let uae_tx = sample_transaction(
        &uae_id,
        uae_keypair.private_key(),
        vec![domain_reg("uae-match", "universal", "domain id")],
    );
    let bank_tx = sample_transaction(
        &bank_id,
        bank_keypair.private_key(),
        vec![domain_reg("bank-no-match", "universal", "domain id")],
    );

    let state = state_with_account_aliases(
        &[
            (
                uae_id.clone(),
                account_alias("central@uae.universal", &catalog),
            ),
            (
                bank_id.clone(),
                account_alias("settler@banka.universal", &catalog),
            ),
        ],
        catalog,
    );
    install_router_nexus(&state, &router);
    let uae_decision = router.route_with_view(&uae_tx, &state.view());
    let bank_decision = router.route_with_view(&bank_tx, &state.view());

    assert_eq!(uae_decision.lane_id, LaneId::new(1));
    assert_eq!(bank_decision.lane_id, LaneId::SINGLE);
}

#[test]
fn matches_transfer_destination_alias_scope_rule() {
    let (sender_id, sender_keypair) = gen_account_in("banka");
    let (receiver_id, _) = gen_account_in("acme");
    let catalog = DataSpaceCatalog::default();

    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        None,
        None,
        Some("transfer::asset@acme.universal".to_string()),
    );

    let lane_catalog = catalog_with_lanes(&[LaneId::SINGLE, LaneId::new(1)]);
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);

    let asset_definition: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("uae", "universal").unwrap(),
        "aed".parse().unwrap(),
    );
    let asset_id = AssetId::of(asset_definition, sender_id.clone());
    let transfer = Transfer::asset_quantity(asset_id, 1_u32, receiver_id.clone());
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(transfer)],
    );

    let state = state_with_account_aliases(
        &[
            (
                sender_id.clone(),
                account_alias("settler@banka.universal", &catalog),
            ),
            (
                receiver_id.clone(),
                account_alias("merchant@acme.universal", &catalog),
            ),
        ],
        catalog,
    );
    install_router_nexus(&state, &router);
    let decision = router.route_with_view(&tx, &state.view());
    assert_eq!(decision.lane_id, LaneId::new(1));
}

#[test]
fn matches_transferred_domain_scope_rule() {
    let (sender_id, sender_keypair) = gen_account_in("banka");
    let (receiver_id, _) = gen_account_in("acme");
    let router = instruction_rule_router("transfer::domain@merchant.acme");
    let transfer = Transfer::domain(
        sender_id.clone(),
        DomainId::try_new("merchant", "acme").expect("domain id"),
        receiver_id,
    );
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(transfer)],
    );

    let state = blank_state();
    install_router_nexus(&state, &router);
    let decision = router.route_with_view(&tx, &state.view());
    assert_eq!(decision.lane_id, LaneId::new(1));
}

#[test]
fn routes_domain_write_to_target_dataspace_without_explicit_rule() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let dataspace_id = DataSpaceId::new(7);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog(&[(dataspace_id, "acme")]),
        catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(2), dataspace_id),
        ]),
    );
    let tx = sample_transaction(
        &authority_id,
        authority_keypair.private_key(),
        vec![domain_reg("merchant", "acme", "domain id")],
    );

    assert_eq!(
        router.try_route(&tx).expect("domain route must resolve"),
        RoutingDecision::new(LaneId::new(2), dataspace_id)
    );
}

#[test]
fn routes_asset_transfer_to_asset_definition_dataspace_without_explicit_rule() {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (receiver_id, _) = gen_account_in("wonderland");
    let (dataspace_id, _, _, _, router) = default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "paynet", "pkr");
    let transfer = Transfer::asset_quantity(
        AssetId::of(asset_definition, sender_id.clone()),
        1_u32,
        receiver_id,
    );
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(transfer)],
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("asset transfer route must resolve"),
        RoutingDecision::new(LaneId::new(2), dataspace_id)
    );
}

#[test]
fn opaque_asset_transfer_defers_to_state_for_asset_definition_dataspace() {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (receiver_id, _) = gen_account_in("wonderland");
    let (dataspace_id, _, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "paynet", "pkr");
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&asset_definition.canonical_address())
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
    let state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(asset_definition)
                .with_name("pkr".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::DataspaceRestricted)
                .build(&sender_id),
        ],
        dataspace_catalog,
        lane_catalog,
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("opaque asset transfer should defer to state"),
        None
    );

    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("opaque asset transfer route must resolve with state"),
        RoutingDecision::new(LaneId::new(2), dataspace_id)
    );
}

#[derive(Clone, Copy)]
enum OpaqueRestrictedAliasRoute {
    CatalogLane,
    LegacySingleLane,
}

fn assert_opaque_restricted_alias_route(scenario: OpaqueRestrictedAliasRoute) {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (receiver_id, _) = gen_account_in("wonderland");
    let dataspace_id = DataSpaceId::new(10);
    let dataspace_catalog = dataspace_catalog(&[(dataspace_id, "paynet")]);
    let (lane_catalog, expected, message) = match scenario {
        OpaqueRestrictedAliasRoute::CatalogLane => (
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (LaneId::new(2), dataspace_id),
            ]),
            RoutingDecision::new(LaneId::new(2), dataspace_id),
            "opaque asset transfer route must resolve with alias",
        ),
        OpaqueRestrictedAliasRoute::LegacySingleLane => (
            catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]),
            RoutingDecision::new(LaneId::SINGLE, dataspace_id),
            "legacy single-lane route must preserve dataspace target",
        ),
    };
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::SINGLE, Vec::new()),
        dataspace_catalog.clone(),
        lane_catalog.clone(),
    );
    let transparent_asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&transparent_asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(Transfer::asset_quantity(
            AssetId::of(opaque_asset_definition.clone(), sender_id.clone()),
            1_u32,
            receiver_id,
        ))],
    );
    let mut state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(opaque_asset_definition.clone())
                .with_name("pkr".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::DataspaceRestricted)
                .build(&sender_id),
        ],
        dataspace_catalog,
        lane_catalog,
    );
    bind_asset_definition_alias(&mut state, &opaque_asset_definition, "pkr#paynet");

    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect(message),
        expected
    );
}

#[test]
fn opaque_asset_transfer_uses_stored_asset_alias_dataspace() {
    assert_opaque_restricted_alias_route(OpaqueRestrictedAliasRoute::CatalogLane);
}

#[test]
fn dataspace_restricted_asset_transfer_ignores_universal_account_fallback_scope() {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (receiver_id, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("sbp");
    let transparent_asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&transparent_asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let transfer = Transfer::asset_quantity(
        AssetId::of(opaque_asset_definition.clone(), sender_id.clone()),
        1_u32,
        receiver_id.clone(),
    );
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(transfer)],
    );
    let mut state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(opaque_asset_definition.clone())
                .with_name("pkr".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::DataspaceRestricted)
                .build(&sender_id),
        ],
        dataspace_catalog.clone(),
        lane_catalog,
    );
    bind_asset_definition_alias(&mut state, &opaque_asset_definition, "pkr#sbp");
    add_unlabeled_account_with_alias(
        &mut state,
        &sender_id,
        account_alias("sender@ubl.sbp", &dataspace_catalog),
    );
    add_unlabeled_account_with_alias(
        &mut state,
        &receiver_id,
        account_alias("receiver@hbl.sbp", &dataspace_catalog),
    );

    let state_view = state.view();
    for account_id in [&sender_id, &receiver_id] {
        assert_eq!(
            state_view
                .world()
                .account_scope_hierarchy(account_id)
                .expect("account hierarchy")
                .into_keys()
                .collect::<Vec<_>>(),
            vec![DataSpaceId::UNIVERSAL, dataspace_id]
        );
    }

    assert_eq!(
        router
            .try_route_with_view(&tx, &state_view)
            .expect("dataspace-restricted transfer must route to the asset dataspace"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[derive(Clone, Copy)]
enum AssetDefinitionRegistrationRoute {
    DeclaredAlias,
    OpaqueGlobal,
    UniversalAlias,
    OpaqueRestricted,
}

fn assert_asset_definition_registration_route(scenario: AssetDefinitionRegistrationRoute) {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let (domain, alias, balance_policy, without_state_message, expected, with_state_message) =
        match scenario {
            AssetDefinitionRegistrationRoute::DeclaredAlias => (
                "universal",
                Some("pkr#paynet"),
                AssetBalancePolicy::Global,
                "declared alias route should not need state",
                Some(RoutingDecision::new(lane_id, dataspace_id)),
                None,
            ),
            AssetDefinitionRegistrationRoute::OpaqueGlobal => (
                "universal",
                None,
                AssetBalancePolicy::Global,
                "opaque global definition without alias should route from policy",
                Some(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)),
                None,
            ),
            AssetDefinitionRegistrationRoute::UniversalAlias => (
                "paynet",
                Some("pkr#universal"),
                AssetBalancePolicy::Global,
                "universal alias route should not need state",
                Some(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)),
                None,
            ),
            AssetDefinitionRegistrationRoute::OpaqueRestricted => (
                "universal",
                None,
                AssetBalancePolicy::DataspaceRestricted,
                "opaque restricted definition should defer before fallback",
                None,
                Some("opaque restricted definition without home should fall back to default"),
            ),
        };
    let transparent_asset_definition = test_asset_definition_id("cash", domain, "pkr");
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&transparent_asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let definition =
        numeric_asset_definition(opaque_asset_definition, "pkr", alias, balance_policy);
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(Register::asset_definition(definition))],
    );
    let state = if with_state_message.is_some() {
        Some(state_with_asset_definitions(
            Vec::new(),
            dataspace_catalog,
            lane_catalog,
        ))
    } else {
        None
    };

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect(without_state_message),
        expected
    );
    if let (Some(state), Some(message)) = (state, with_state_message) {
        assert_eq!(
            router
                .try_route_with_view(&tx, &state.view())
                .expect(message),
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
        );
    }
}

#[test]
fn asset_definition_registration_routes_by_declared_alias_dataspace() {
    assert_asset_definition_registration_route(AssetDefinitionRegistrationRoute::DeclaredAlias);
}

#[test]
fn asset_definition_registration_opaque_global_without_alias_routes_to_universal() {
    assert_asset_definition_registration_route(AssetDefinitionRegistrationRoute::OpaqueGlobal);
}

#[test]
fn asset_home_extra_coverage_registration_universal_alias_routes_to_universal() {
    assert_asset_definition_registration_route(AssetDefinitionRegistrationRoute::UniversalAlias);
}

#[test]
fn asset_home_extra_coverage_opaque_restricted_without_alias_uses_default_route() {
    assert_asset_definition_registration_route(AssetDefinitionRegistrationRoute::OpaqueRestricted);
}

#[test]
fn asset_home_more_coverage_alias_home_without_lane_returns_no_lane_error() {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let dataspace_id = DataSpaceId::new(10);
    let router = ConfigLaneRouter::new(
        universal_lane_policy(LaneId::new(4), Vec::new()),
        dataspace_catalog(&[(dataspace_id, "paynet")]),
        catalog_with_lane_dataspaces(&[(LaneId::new(4), DataSpaceId::UNIVERSAL)]),
    );
    let definition = numeric_asset_definition(
        test_asset_definition_id("cash", "universal", "pkr"),
        "pkr",
        Some("pkr#paynet"),
        AssetBalancePolicy::Global,
    );
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![InstructionBox::from(Register::asset_definition(definition))],
    );

    let err = router
        .try_route_without_state(&tx)
        .expect_err("alias home without lane should fail");

    assert_eq!(
        err,
        RoutingResolveError::NoLaneForDataspace { dataspace_id }
    );
}

#[test]
fn asset_definition_registration_routes_mixed_declared_alias_dataspaces_to_universal() {
    let (sender_id, sender_keypair) = gen_account_in("wonderland");
    let (_paynet, _cbuae, router) = paynet_cbuae_router();
    let pkr_id = AssetDefinitionId::parse_address_literal(
        &test_asset_definition_id("cash", "universal", "pkr").canonical_address(),
    )
    .expect("opaque pkr definition id");
    let aed_id = AssetDefinitionId::parse_address_literal(
        &test_asset_definition_id("cash", "universal", "aed").canonical_address(),
    )
    .expect("opaque aed definition id");
    let pkr = numeric_asset_definition(
        pkr_id,
        "pkr",
        Some("pkr#paynet"),
        AssetBalancePolicy::Global,
    );
    let aed =
        numeric_asset_definition(aed_id, "aed", Some("aed#cbuae"), AssetBalancePolicy::Global);
    let tx = sample_transaction(
        &sender_id,
        sender_keypair.private_key(),
        vec![
            InstructionBox::from(Register::asset_definition(pkr)),
            InstructionBox::from(Register::asset_definition(aed)),
        ],
    );

    let route = router
        .try_route(&tx)
        .expect("mixed declared aliases should route to AMX coordinator");

    assert_eq!(
        route,
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

#[test]
fn global_asset_transfer_alias_binding_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Transfer,
        QuantityRouteScenario::GlobalStoredAliasAndPrivateScope,
        Some("stored alias lookup should defer to state"),
        "stored alias route must resolve with state",
    );
}

#[test]
fn asset_definition_permission_grant_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Grant::account_permission(
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn asset_definition_permission_revoke_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, bob_id| {
        InstructionBox::from(Revoke::account_permission(
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition {
                asset_definition,
            },
            bob_id,
        ))
    });
}

#[test]
fn set_asset_definition_balance_policy_uses_stored_alias_dataspace() {
    assert_stored_global_asset_alias_route(|asset_definition, _| {
        InstructionBox::from(SetAssetDefinitionBalancePolicy::new(
            asset_definition,
            AssetBalancePolicy::DataspaceRestricted,
            Some(DataSpaceId::new(10)),
        ))
    });
}

#[test]
fn asset_home_coverage_mint_global_binding_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Mint,
        QuantityRouteScenario::GlobalStoredAlias,
        Some("mint alias lookup should defer to state"),
        "stored alias mint route must resolve with state",
    );
}

#[test]
fn global_asset_mint_to_private_scoped_account_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Mint,
        QuantityRouteScenario::GlobalStoredAliasAndPrivateScope,
        Some("mint alias lookup should defer to state"),
        "global asset mint route must ignore destination account scope",
    );
}

#[test]
fn global_asset_burn_from_private_scoped_account_routes_to_universal() {
    assert_quantity_asset_route(
        AssetQuantityOperation::Burn,
        QuantityRouteScenario::GlobalStoredAliasAndPrivateScope,
        Some("burn alias lookup should defer to state"),
        "global asset burn route must ignore holder account scope",
    );
}
