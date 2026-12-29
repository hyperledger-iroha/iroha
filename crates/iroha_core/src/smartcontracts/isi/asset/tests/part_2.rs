#[track_caller]
fn assert_global_transfer_private_route_rejected(receiver_registered: bool, expectation: &str) {
    let FundedAssetRouteFixture {
        state,
        definition_id,
        source_id,
    } = global_asset_route_fixture(receiver_registered);
    let destination_id = AssetId::new(definition_id, BOB_ID.clone());
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::new(7));

    let err = Transfer::asset_quantity(source_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err(expectation);
    assert_invariant_violation_contains(err, "authoritative dataspace");
    if !receiver_registered {
        assert!(
            stx.world.account(&BOB_ID).is_err(),
            "rejected transfer must not implicitly create the receiver account"
        );
    }
    assert_asset_balance(&stx, &source_id, 10);
    assert_asset_balance(&stx, &destination_id, 0);
}

#[test]
fn transfer_global_asset_rejects_non_authoritative_dataspace_route() {
    assert_global_transfer_private_route_rejected(
        true,
        "global asset transfer must use the authoritative route",
    );
}

#[test]
fn transfer_global_asset_rejects_before_implicit_receiver_creation_on_private_route() {
    assert_global_transfer_private_route_rejected(
        false,
        "route rejection must happen before implicit receiver admission",
    );
}

#[test]
fn burn_global_asset_rejects_non_authoritative_dataspace_route() {
    let FundedAssetRouteFixture {
        state, source_id, ..
    } = global_asset_route_fixture(false);
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::new(7));

    let err = Burn::asset_quantity(1_u32, source_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("global asset burn must use the authoritative route");
    assert_invariant_violation_contains(err, "authoritative dataspace");
    assert_asset_balance(&stx, &source_id, 10);
}

#[test]
fn mint_global_asset_allows_universal_amx_route_for_non_universal_home() {
    let home_dataspace = DataSpaceId::new(7);
    let (mut state, asset_def_id) = asset_scope_test_state(
        "xor",
        iroha_data_model::asset::AssetBalancePolicy::Global,
        false,
    );
    bind_asset_definition_alias(&mut state.world, &asset_def_id, "xor#paynet");
    let mut block = first_asset_test_block(&state);
    block.nexus.dataspace_catalog = test_dataspace_catalog(home_dataspace, "paynet");
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);

    let mint_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    Mint::asset_quantity(5_u32, mint_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("universal AMX coordinator can mutate non-universal global asset home");

    assert_asset_balance(&stx, &mint_id, 5);
}

#[test]
fn transfer_restricted_asset_rejects_cross_dataspace_scope() {
    let FundedAssetRouteFixture {
        state, source_id, ..
    } = restricted_asset_route_fixture(DataSpaceId::new(7), None, None);
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::new(8));

    let err = Transfer::asset_quantity(source_id, 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("cross-dataspace transfer must be rejected");
    assert!(
        matches!(err, InstructionExecutionError::InvariantViolation(_)),
        "unexpected error: {err:?}"
    );
}

#[test]
fn transfer_restricted_asset_rejects_destination_binding_outside_non_universal_route() {
    let source_dataspace = DataSpaceId::new(7);
    let destination_dataspace = DataSpaceId::new(8);
    let uaid_bob = test_uaid(b"uaid::bob-non-universal-cross-credit");
    let FundedAssetRouteFixture {
        mut state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture(source_dataspace, None, Some(uaid_bob));
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_bob,
        &BOB_ID,
        &[destination_dataspace],
    );
    let destination_id =
        asset_id_in_dataspace(&definition_id, &BOB_ID, Some(destination_dataspace));
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, source_dataspace);
    seed_test_call_hash(&mut stx, 0xB6);

    let err = Transfer::asset_quantity(source_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("non-universal route must not credit another dataspace binding");
    assert_invariant_violation_contains(err, "destination account scope must match");
    assert_asset_balance(&stx, &source_id, 10);
    assert_asset_absent(
        &stx,
        &destination_id,
        "non-universal rejection must not materialize the cross-dataspace destination",
    );
}

#[test]
fn transfer_batch_rejects_destination_binding_outside_non_universal_route() {
    let source_dataspace = DataSpaceId::new(7);
    let destination_dataspace = DataSpaceId::new(8);
    let uaid_bob = test_uaid(b"uaid::bob-batch-non-universal-cross-credit");
    let FundedAssetRouteFixture {
        mut state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture(source_dataspace, None, Some(uaid_bob));
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_bob,
        &BOB_ID,
        &[destination_dataspace],
    );
    let destination_id =
        asset_id_in_dataspace(&definition_id, &BOB_ID, Some(destination_dataspace));
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, source_dataspace);
    seed_test_call_hash(&mut stx, 0xB7);

    let batch = TransferAssetBatch::new(vec![TransferAssetBatchEntry::new(
        ALICE_ID.clone(),
        BOB_ID.clone(),
        definition_id,
        1_u32,
    )]);
    let err = batch
        .execute(&ALICE_ID, &mut stx)
        .expect_err("batch route must not credit another dataspace binding");
    assert_invariant_violation_contains(err, "destination account scope must match");
    assert_asset_balance(&stx, &source_id, 10);
    assert_asset_absent(
        &stx,
        &destination_id,
        "batch rejection must not materialize the cross-dataspace destination",
    );
}

include!("../transfer_batch_tests.rs");

#[test]
fn transfer_policy_rejects_explicit_destination_scope_outside_non_universal_route() {
    let source_dataspace = DataSpaceId::new(7);
    let destination_dataspace = DataSpaceId::new(8);
    let FundedAssetRouteFixture {
        state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture(source_dataspace, None, None);
    let destination_id =
        asset_id_in_dataspace(&definition_id, &BOB_ID, Some(destination_dataspace));
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, source_dataspace);

    let err = ensure_numeric_asset_transfer_policies(
        &mut stx,
        &source_id,
        &destination_id,
        &Quantity::one(),
        NumericAssetTransferSourcePolicy::User,
    )
    .expect_err("explicit destination scope outside non-universal route must reject");
    assert_invariant_violation_contains(err, "destination asset scope must match");
    assert_asset_balance(&stx, &source_id, 10);
    assert_asset_balance(&stx, &destination_id, 0);
}

#[test]
fn transfer_restricted_asset_uses_destination_dataspace_binding_and_policy() {
    let source_dataspace = DataSpaceId::new(7);
    let destination_dataspace = DataSpaceId::new(11);
    let uaid_alice = test_uaid(b"uaid::alice-destination-scope");
    let uaid_bob = test_uaid(b"uaid::bob-destination-scope");
    let issuer_policy = required_subject_bindings(
        dataspace_subject_binding(&[source_dataspace]),
        Some(dataspace_subject_binding(&[destination_dataspace])),
    );
    let FundedAssetRouteFixture {
        mut state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture_with_policy(
        source_dataspace,
        Some(uaid_alice),
        Some(uaid_bob),
        Some(issuer_policy),
    );
    bind_account_to_test_dataspaces(&mut state.world, uaid_alice, &ALICE_ID, &[source_dataspace]);
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_bob,
        &BOB_ID,
        &[destination_dataspace],
    );
    state.world.space_directory_manifests.insert(
        uaid_alice,
        active_asset_manifest_set(uaid_alice, source_dataspace, Some(&definition_id)),
    );
    state.world.space_directory_manifests.insert(
        uaid_bob,
        active_asset_manifest_set(uaid_bob, destination_dataspace, Some(&definition_id)),
    );

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);
    seed_test_call_hash(&mut stx, 0xB3);

    Transfer::asset_quantity(
        AssetId::new(definition_id.clone(), ALICE_ID.clone()),
        1_u32,
        BOB_ID.clone(),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("transfer should resolve the recipient into its bound dataspace");

    let destination_id =
        asset_id_in_dataspace(&definition_id, &BOB_ID, Some(destination_dataspace));
    assert_asset_balance(&stx, &destination_id, 1);
    assert_asset_absent(
        &stx,
        &asset_id_in_dataspace(&definition_id, &BOB_ID, Some(source_dataspace)),
        "destination balance must not be materialized in the source dataspace",
    );
    assert_asset_balance(&stx, &source_id, 9);
}

#[test]
fn transfer_restricted_asset_uses_definition_home_dataspace_from_universal_route() {
    let home_dataspace = DataSpaceId::new(7);
    let FundedAssetRouteFixture {
        mut state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture(home_dataspace, None, None);
    bind_asset_definition_alias(&mut state.world, &definition_id, "rose#paynet");
    let mut block = first_asset_test_block(&state);
    let catalog = test_dataspace_catalog(home_dataspace, "paynet");
    block.nexus.dataspace_catalog = catalog.clone();
    let mut stx = block.transaction();
    stx.nexus.dataspace_catalog = catalog.clone();
    stx.world.dataspace_catalog = catalog;
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);
    seed_test_call_hash(&mut stx, 0xB9);

    Transfer::asset_quantity(
        AssetId::new(definition_id.clone(), ALICE_ID.clone()),
        3_u32,
        BOB_ID.clone(),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("bare restricted transfer uses definition home dataspace");

    let destination_id = asset_id_in_dataspace(&definition_id, &BOB_ID, Some(home_dataspace));
    assert_asset_balance(&stx, &destination_id, 3);
    assert_asset_balance(&stx, &source_id, 7);
    assert_asset_absent(
        &stx,
        &asset_id_in_dataspace(&definition_id, &BOB_ID, Some(DataSpaceId::UNIVERSAL)),
        "bare restricted transfer must not fall back to universal dataspace",
    );
}

#[test]
fn transfer_restricted_asset_preserves_explicit_universal_source_scope() {
    let destination_dataspace = DataSpaceId::new(11);
    let uaid_bob = test_uaid(b"uaid::bob-explicit-universal-scope");
    let FundedAssetRouteFixture {
        mut state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture(DataSpaceId::UNIVERSAL, None, Some(uaid_bob));
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_bob,
        &BOB_ID,
        &[destination_dataspace],
    );
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);
    seed_test_call_hash(&mut stx, 0xB8);

    Transfer::asset_quantity(source_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("explicit universal source scope should credit universal destination");

    let universal_destination_id =
        asset_id_in_dataspace(&definition_id, &BOB_ID, Some(DataSpaceId::UNIVERSAL));
    assert_asset_balance(&stx, &universal_destination_id, 1);
    assert_asset_absent(
        &stx,
        &asset_id_in_dataspace(&definition_id, &BOB_ID, Some(destination_dataspace)),
        "explicit universal source scope must not re-bucket into recipient binding",
    );
    assert_asset_balance(&stx, &source_id, 9);
}

#[test]
fn transfer_restricted_asset_rejects_ambiguous_destination_dataspace_binding() {
    let source_dataspace = DataSpaceId::new(7);
    let first_destination_dataspace = DataSpaceId::new(11);
    let second_destination_dataspace = DataSpaceId::new(12);
    let uaid_alice = test_uaid(b"uaid::alice-ambiguous-destination");
    let uaid_bob = test_uaid(b"uaid::bob-ambiguous-destination");
    let FundedAssetRouteFixture {
        mut state,
        source_id,
        ..
    } = restricted_asset_route_fixture(source_dataspace, Some(uaid_alice), Some(uaid_bob));
    bind_account_to_test_dataspaces(&mut state.world, uaid_alice, &ALICE_ID, &[source_dataspace]);
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_bob,
        &BOB_ID,
        &[first_destination_dataspace, second_destination_dataspace],
    );

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);
    seed_test_call_hash(&mut stx, 0xB4);
    assert_eq!(
        stx.world
            .account(&BOB_ID)
            .expect("bob exists")
            .as_ref()
            .uaid(),
        Some(&uaid_bob),
        "fixture must preserve Bob's UAID"
    );
    assert!(
        stx.world.uaid_dataspaces.get(&uaid_bob).is_some(),
        "fixture must preserve Bob's UAID dataspace bindings"
    );

    let err = Transfer::asset_quantity(source_id.clone(), 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("ambiguous destination binding must not pick a dataspace");
    assert_invariant_violation_contains(err, "bound to multiple dataspaces");
    assert_asset_balance(&stx, &source_id, 10);
}

#[test]
fn transfer_restricted_asset_rejects_ambiguous_source_dataspace_binding() {
    let first_source_dataspace = DataSpaceId::new(7);
    let second_source_dataspace = DataSpaceId::new(8);
    let destination_dataspace = DataSpaceId::new(11);
    let uaid_alice = test_uaid(b"uaid::alice-ambiguous-source");
    let uaid_bob = test_uaid(b"uaid::bob-ambiguous-source");
    let FundedAssetRouteFixture {
        mut state,
        definition_id,
        source_id,
    } = restricted_asset_route_fixture(first_source_dataspace, Some(uaid_alice), Some(uaid_bob));
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_alice,
        &ALICE_ID,
        &[first_source_dataspace, second_source_dataspace],
    );
    bind_account_to_test_dataspaces(
        &mut state.world,
        uaid_bob,
        &BOB_ID,
        &[destination_dataspace],
    );
    let destination_id =
        asset_id_in_dataspace(&definition_id, &BOB_ID, Some(destination_dataspace));

    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, DataSpaceId::UNIVERSAL);
    seed_test_call_hash(&mut stx, 0xB5);

    let err = Transfer::asset_quantity(
        AssetId::new(definition_id, ALICE_ID.clone()),
        1_u32,
        BOB_ID.clone(),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("ambiguous source binding must not pick a dataspace");
    assert_invariant_violation_contains(err, "bound to multiple dataspaces");
    assert_asset_balance(&stx, &source_id, 10);
    assert_asset_absent(
        &stx,
        &destination_id,
        "ambiguous source transfer must not materialize a destination balance",
    );
}

#[test]
fn transfer_rejects_when_issuer_policy_requires_binding_for_destination() {
    let FundedAssetRouteFixture {
        state, source_id, ..
    } = funded_asset_route_fixture(
        "rose",
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
        None,
        None,
        true,
        Some(required_subject_bindings(
            AssetSubjectBindingV1::default(),
            None,
        )),
    );
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();

    let err = Transfer::asset_quantity(source_id, 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("unbound destination must be rejected");
    assert!(
        err.to_string()
            .contains("requires explicit subject binding"),
        "unexpected error: {err}"
    );
}

#[test]
fn transfer_accepts_any_matching_allowed_domain_membership() {
    let denied_domain_id = wonderland_domain_id();
    let allowed_domain_id = DomainId::try_new("oasis", "universal").expect("domain id");
    let asset_def_id = test_asset_definition_id(&denied_domain_id, "rose");
    let denied_domain = asset_denying_domain(&denied_domain_id, &asset_def_id);
    let allowed_domain = Domain::new(allowed_domain_id.clone()).build(&ALICE_ID);
    let alice_alias = account_alias_in_domain("alice", &allowed_domain_id);
    let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let bob_alias = account_alias_in_domain("bob", &allowed_domain_id);
    let bob_account = Account::new(BOB_ID.clone()).build(&BOB_ID);

    let mut asset_def = build_numeric_asset_definition(&asset_def_id, &ALICE_ID);
    let binding = domain_subject_binding(&[denied_domain_id, allowed_domain_id]);
    set_asset_issuer_policy(
        &mut asset_def,
        required_subject_bindings(binding.clone(), Some(binding)),
    );

    let source_asset_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    let source_asset = Asset::new(source_asset_id.clone(), Quantity::from(10_u32));
    let world = World::with_assets(
        [denied_domain, allowed_domain],
        [alice_account, bob_account],
        [asset_def],
        [source_asset],
        [],
    );
    let state = test_state(world);
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    seed_test_call_hash(&mut stx, 0xB4);
    seed_test_account_alias_membership(&mut stx, &ALICE_ID, &alice_alias);
    seed_test_account_alias_membership(&mut stx, &BOB_ID, &bob_alias);
    Transfer::asset_quantity(source_asset_id, 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("one matching allowed domain membership should authorize transfer");

    let destination_asset_id = AssetId::new(asset_def_id, BOB_ID.clone());
    assert_asset_balance(&stx, &destination_asset_id, 1);
}

#[test]
fn transfer_rejects_when_bound_domain_policy_denies_asset() {
    let domain_id = wonderland_domain_id();
    let asset_def_id = test_asset_definition_id(&domain_id, "rose");
    let domain = asset_denying_domain(&domain_id, &asset_def_id);
    let alice_alias = account_alias_in_domain("alice", &domain_id);
    let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let bob_alias = account_alias_in_domain("bob", &domain_id);
    let bob_account = Account::new(BOB_ID.clone()).build(&BOB_ID);

    let mut asset_def = build_numeric_asset_definition(&asset_def_id, &ALICE_ID);
    let binding = domain_subject_binding(&[domain_id]);
    set_asset_issuer_policy(
        &mut asset_def,
        required_subject_bindings(binding.clone(), Some(binding)),
    );

    let source_asset_id = AssetId::new(asset_def_id.clone(), ALICE_ID.clone());
    let source_asset = Asset::new(source_asset_id.clone(), Quantity::from(10_u32));
    let world = World::with_assets(
        [domain],
        [alice_account, bob_account],
        [asset_def],
        [source_asset],
        [],
    );
    let state = test_state(world);
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    seed_test_account_alias_membership(&mut stx, &ALICE_ID, &alice_alias);
    seed_test_account_alias_membership(&mut stx, &BOB_ID, &bob_alias);
    let err = Transfer::asset_quantity(source_asset_id, 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("domain deny policy must reject transfer");
    assert!(
        err.to_string().contains("domain policy"),
        "unexpected error: {err}"
    );
}

#[test]
fn transfer_rejects_when_dataspace_manifest_denies_bound_asset() {
    let dsid = DataSpaceId::new(7);
    let uaid_alice = test_uaid(b"uaid:alice");
    let uaid_bob = test_uaid(b"uaid:bob");
    let binding = dataspace_subject_binding(&[dsid]);
    let FundedAssetRouteFixture {
        state, source_id, ..
    } = restricted_asset_route_fixture_with_policy(
        dsid,
        Some(uaid_alice),
        Some(uaid_bob),
        Some(required_subject_bindings(binding.clone(), Some(binding))),
    );
    let mut block = first_asset_test_block(&state);
    let mut stx = block.transaction();
    set_test_dataspace(&mut stx, dsid);
    stx.world.space_directory_manifests.insert(
        uaid_alice,
        active_asset_manifest_set(uaid_alice, dsid, None),
    );
    stx.world
        .space_directory_manifests
        .insert(uaid_bob, active_asset_manifest_set(uaid_bob, dsid, None));

    let err = Transfer::asset_quantity(source_id, 1_u32, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("manifest without matching allow should deny");
    assert!(
        err.to_string().contains("dataspace policy denied"),
        "unexpected error: {err}"
    );
}
