#[test]
fn multisig_approve_ignores_unrelated_persisted_proposal_hash() {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let (multisig_id, _) = gen_account_in("wonderland");
    let (approved_target_id, _) = gen_account_in("wonderland");
    let (stale_target_id, _) = gen_account_in("wonderland");
    let account_dataspace = DataSpaceId::new(10);
    let stale_dataspace = DataSpaceId::new(11);
    let account_lane = LaneId::new(2);
    let stale_lane = LaneId::new(3);
    let catalog = dataspace_catalog(&[
        (account_dataspace, "restricted"),
        (stale_dataspace, "stale-restricted"),
    ]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (account_lane, account_dataspace),
        (stale_lane, stale_dataspace),
    ]);
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let router = ConfigLaneRouter::new(policy.clone(), catalog.clone(), lane_catalog.clone());
    let approved = vec![InstructionBox::from(Register::account(
        Account::new(approved_target_id)
            .with_label(Some(account_alias("approved@restricted", &catalog))),
    ))];
    let approved_hash = HashOf::new(&approved);
    let stale_proposed = vec![InstructionBox::from(Register::account(
        Account::new(stale_target_id)
            .with_label(Some(account_alias("stale@stale-restricted", &catalog))),
    ))];
    let stale_hash = HashOf::new(&stale_proposed);
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![InstructionBox::from(MultisigApprove::new(
            multisig_id.clone(),
            approved_hash,
        ))],
    );
    let scope_entry = account_scope_entry(account_dataspace);
    let mut state =
        state_with_account_scope_entries(&[(multisig_id.clone(), scope_entry)], catalog);
    state.nexus.write().lane_catalog = lane_catalog;
    let stale_state = MultisigProposalState::new(
        multisig_id.clone(),
        stale_hash,
        stale_proposed,
        1,
        10_000,
        BTreeSet::new(),
        None,
    );
    state.world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_key(&multisig_id, &stale_hash),
        norito::to_bytes(&stale_state).expect("stale proposal state should encode"),
    );
    let expected_route = RoutingDecision::new(account_lane, account_dataspace);
    let expected_plan = RoutingPlan::single(expected_route);

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("multisig approval should defer to state-aware routing"),
        None
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("unrelated proposal state should not route this approval"),
        expected_route
    );
    assert_eq!(
        router
            .try_route_plan_with_view(&tx, &state.view())
            .expect("unrelated proposal state plan should fall back to account scope"),
        expected_plan
    );
    assert_eq!(
        evaluate_policy_plan_with_catalog_and_world(
            &policy,
            router.lane_catalog.as_ref(),
            &state.view().nexus().dataspace_catalog,
            &tx,
            state.view().world(),
        )
        .expect("validation routing should ignore unrelated proposal state")
        .coordinator_route(),
        expected_route
    );
}

#[test]
fn multisig_approve_plan_prefers_visible_proposal_over_multiscope_account() {
    let fixture = Part4MultisigFixture::new();
    let instructions_hash = fixture.proposal_hash();
    let tx = fixture.transaction(vec![InstructionBox::from(MultisigApprove::new(
        fixture.multisig.clone(),
        instructions_hash,
    ))]);
    let mut scope_entry = account_scope_entry(DataSpaceId::UNIVERSAL);
    scope_entry.ensure_dataspace(fixture.dataspace);
    let mut state = fixture.state(&[(fixture.multisig.clone(), scope_entry)]);
    fixture.install_proposal_state(&mut state, instructions_hash);
    fixture.assert_deferred(&tx, "multisig approval should defer to state-aware routing");
    fixture.assert_plan_with_world(
        &tx,
        &state,
        "visible proposal should override multiscope account route",
        "validation plan should prefer visible proposal target",
    );
}

#[test]
fn account_metadata_write_with_multiple_scopes_falls_back_to_default_route() {
    assert_account_metadata_scope_route(AccountMetadataScopeRoute::Multiple);
}

#[derive(Clone, Copy)]
enum OpaqueAssetDefinitionRoute {
    RestrictedUnregister,
    RestrictedMetadataSet,
    RestrictedMetadataRemove,
    GlobalMetadataSet,
    GlobalUnregister,
}

impl OpaqueAssetDefinitionRoute {
    fn is_global(self) -> bool {
        matches!(self, Self::GlobalMetadataSet | Self::GlobalUnregister)
    }

    fn instruction(self, asset_definition: AssetDefinitionId) -> InstructionBox {
        match self {
            Self::RestrictedUnregister | Self::GlobalUnregister => {
                InstructionBox::from(Unregister::asset_definition(asset_definition))
            }
            Self::RestrictedMetadataSet => InstructionBox::from(SetKeyValue::asset_definition(
                asset_definition,
                "routing".parse().expect("metadata key"),
                Json::from("ok"),
            )),
            Self::GlobalMetadataSet => InstructionBox::from(SetKeyValue::asset_definition(
                asset_definition,
                "routing".parse().expect("metadata key"),
                Json::from("paynet"),
            )),
            Self::RestrictedMetadataRemove => {
                InstructionBox::from(RemoveKeyValue::asset_definition(
                    asset_definition,
                    "routing".parse().expect("metadata key"),
                ))
            }
        }
    }

    fn messages(self) -> (&'static str, &'static str) {
        match self {
            Self::RestrictedUnregister => (
                "opaque asset-definition unregisters should defer to state",
                "opaque asset-definition unregister should route to the resolved dataspace",
            ),
            Self::RestrictedMetadataSet => (
                "opaque asset-definition metadata sets should defer to state",
                "opaque asset-definition metadata set should route to the resolved dataspace",
            ),
            Self::RestrictedMetadataRemove => (
                "opaque asset-definition metadata removes should defer to state",
                "opaque asset-definition metadata remove should route to the resolved dataspace",
            ),
            Self::GlobalMetadataSet => (
                "opaque global metadata set should defer to state",
                "opaque global metadata set should route through the stored alias home",
            ),
            Self::GlobalUnregister => (
                "opaque global unregister should defer to state",
                "opaque global unregister should route through the stored alias home",
            ),
        }
    }
}

fn assert_opaque_asset_definition_route(scenario: OpaqueAssetDefinitionRoute) {
    let (submitter_id, submitter_keypair) = gen_account_in("wonderland");
    let dataspace_name = if scenario.is_global() {
        "paynet"
    } else {
        "restricted"
    };
    let (dataspace_id, lane_id, catalog, _, router) =
        default_single_dataspace_router_fixture(dataspace_name);
    let (domain, name) = if scenario.is_global() {
        (("cash", "universal"), "pkr")
    } else {
        (("vault", "restricted"), "voucher")
    };
    let transparent_asset_definition = AssetDefinitionId::new(
        DomainId::try_new(domain.0, domain.1).expect("domain id"),
        name.parse().expect("asset definition name"),
    );
    let opaque_asset_definition =
        AssetDefinitionId::parse_address_literal(&transparent_asset_definition.canonical_address())
            .expect("opaque canonical asset definition id");
    let tx = sample_transaction(
        &submitter_id,
        submitter_keypair.private_key(),
        vec![scenario.instruction(opaque_asset_definition.clone())],
    );
    let stored_definition = if scenario.is_global() {
        AssetDefinition::numeric(opaque_asset_definition.clone())
            .with_name(name.to_owned())
            .with_balance_scope_policy(AssetBalancePolicy::Global)
            .build(&submitter_id)
    } else {
        AssetDefinition::numeric(transparent_asset_definition)
            .with_name(name.to_owned())
            .build(&submitter_id)
    };
    let mut state = state_with_asset_definitions(
        vec![stored_definition],
        catalog,
        router.lane_catalog.as_ref().clone(),
    );
    if scenario.is_global() {
        bind_asset_definition_alias(&mut state, &opaque_asset_definition, "pkr#paynet");
    }
    let (without_state_message, with_state_message) = scenario.messages();

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect(without_state_message),
        None
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect(with_state_message),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

#[test]
fn opaque_asset_definition_unregister_routes_to_resolved_target_dataspace() {
    assert_opaque_asset_definition_route(OpaqueAssetDefinitionRoute::RestrictedUnregister);
}

#[test]
fn opaque_asset_definition_metadata_set_routes_to_resolved_target_dataspace() {
    assert_opaque_asset_definition_route(OpaqueAssetDefinitionRoute::RestrictedMetadataSet);
}

#[test]
fn opaque_global_asset_definition_metadata_set_uses_stored_alias_dataspace() {
    assert_opaque_asset_definition_route(OpaqueAssetDefinitionRoute::GlobalMetadataSet);
}

#[test]
fn opaque_asset_definition_metadata_remove_routes_to_resolved_target_dataspace() {
    assert_opaque_asset_definition_route(OpaqueAssetDefinitionRoute::RestrictedMetadataRemove);
}

#[test]
fn opaque_global_asset_definition_unregister_uses_stored_alias_dataspace() {
    assert_opaque_asset_definition_route(OpaqueAssetDefinitionRoute::GlobalUnregister);
}
