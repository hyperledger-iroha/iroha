#[test]
fn join_hf_shared_lease_marks_source_ready_when_generated_service_is_already_deployed()
-> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("domain", "universal").expect_value(),
        "xor".parse().expect_value(),
    );
    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let bundle = crate::soracloud_runtime::build_soracloud_hf_generated_service_bundle(
        service_name.clone(),
        &source_id.to_string(),
        repo_id,
        resolved_revision,
        model_name,
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    advertise_sample_model_host(&mut stx)?;

    deploy_service_bundle(&mut stx, &bundle)?;

    standard_hf_shared_lease_join(
        repo_id,
        resolved_revision,
        model_name,
        &service_name,
        storage_class,
        lease_term_ms,
        &lease_asset_definition_id,
        &base_fee,
    )
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let source = view
        .world()
        .soracloud_hf_sources()
        .get(&source_id)
        .expect_value();
    assert_eq!(source.status, SoraHfSourceStatusV1::Ready);
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let member = view
        .world()
        .soracloud_hf_shared_lease_members()
        .get(&(pool_id.to_string(), ALICE_ID.to_string()))
        .expect_value();
    let placement = view
        .world()
        .soracloud_hf_placements()
        .get(&pool_id)
        .expect_value();
    let audit_event = view
        .world()
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .max_by_key(|(sequence, _)| *sequence)
        .map(|(_, event)| event)
        .expect_value();
    let expected_total = base_fee
        .checked_add(&member.last_compute_charge)
        .expect_value();
    assert_eq!(member.last_compute_charge, placement.total_reservation_fee);
    assert!(member.last_compute_charge <= sample_hf_compute_reservation_cap(lease_term_ms));
    assert_eq!(audit_event.charged, expected_total);
    Ok(())
}

#[test]
fn renew_hf_shared_lease_queues_next_window_and_rejects_early_leave() -> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let renewed_model_name = "gpt-oss-renewed";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let renewed_service_name: iroha_data_model::name::Name =
        "vision_portal_v2".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let renewed_fee: Quantity = "0.000012".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("domain", "universal").expect_value(),
        "xor".parse().expect_value(),
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    advertise_sample_model_host(&mut stx)?;

    standard_hf_shared_lease_join(
        repo_id,
        resolved_revision,
        model_name,
        &service_name,
        storage_class,
        lease_term_ms,
        &lease_asset_definition_id,
        &base_fee,
    )
    .execute(&ALICE_ID, &mut stx)?;

    let current_pool_expiry = stx
        .world
        .soracloud_hf_shared_lease_pools
        .iter()
        .next()
        .map(|(_pool_id, pool)| pool.window_expires_at_ms)
        .expect_value();

    standard_hf_shared_lease_renewal(
        repo_id,
        resolved_revision,
        renewed_model_name,
        &renewed_service_name,
        storage_class,
        lease_term_ms,
        &lease_asset_definition_id,
        &renewed_fee,
    )
    .execute(&ALICE_ID, &mut stx)?;

    let leave_error = isi::LeaveSoracloudHfSharedLease {
        repo_id: repo_id.to_owned(),
        resolved_revision: resolved_revision.to_owned(),
        storage_class,
        lease_term_ms,
        service_name: Some(service_name.clone()),
        apartment_name: None,
        provenance: hf_shared_lease_leave_provenance(
            repo_id,
            resolved_revision,
            storage_class,
            lease_term_ms,
            Some(&service_name),
            None,
        ),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert!(
        leave_error
            .to_string()
            .contains("cannot leave before it activates"),
        "unexpected error: {leave_error}"
    );

    stx.apply();
    state_block.commit()?;

    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let member_key = (pool_id.to_string(), ALICE_ID.to_string());
    let view = state.view();
    let world = view.world();
    let pool = world
        .soracloud_hf_shared_lease_pools()
        .get(&pool_id)
        .expect_value();
    let member = world
        .soracloud_hf_shared_lease_members()
        .get(&member_key)
        .expect_value();
    let audit_event = world
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .max_by_key(|(sequence, _event)| *sequence)
        .map(|(_sequence, event)| event)
        .expect_value();
    let queued_next_window = pool.queued_next_window.as_ref().expect_value();
    let active_placement = world.soracloud_hf_placements().get(&pool_id).expect_value();

    assert_eq!(pool.status, SoraHfSharedLeaseStatusV1::Active);
    assert_eq!(pool.active_member_count, 1);
    assert_eq!(pool.base_fee, base_fee);
    assert_eq!(pool.window_expires_at_ms, current_pool_expiry);
    assert_eq!(queued_next_window.window_started_at_ms, current_pool_expiry);
    assert_eq!(
        queued_next_window.window_expires_at_ms,
        current_pool_expiry + lease_term_ms
    );
    assert_eq!(queued_next_window.base_fee, renewed_fee);
    assert_eq!(queued_next_window.model_name, renewed_model_name);
    assert_eq!(queued_next_window.service_name, renewed_service_name);
    assert_eq!(
        queued_next_window.compute_reservation_fee,
        queued_next_window.planned_placement.total_reservation_fee
    );
    assert!(!queued_next_window.compute_reservation_fee.is_zero());
    assert_eq!(member.status, SoraHfSharedLeaseMemberStatusV1::Active);
    assert_eq!(
        member.total_paid,
        base_fee.checked_add(&renewed_fee).expect_value()
    );
    assert_eq!(member.last_charge, renewed_fee);
    assert_eq!(
        member.total_compute_paid,
        active_placement
            .total_reservation_fee
            .checked_add(&queued_next_window.compute_reservation_fee)
            .expect_value()
    );
    assert_eq!(
        member.last_compute_charge,
        queued_next_window.compute_reservation_fee
    );
    assert_eq!(audit_event.action, SoraHfSharedLeaseActionV1::Renew);
    assert_eq!(
        audit_event.lease_expires_at_ms,
        queued_next_window.window_expires_at_ms
    );
    Ok(())
}

#[test]
fn join_hf_shared_lease_after_queued_sponsorship_promotes_next_window() -> Result<(), eyre::Report>
{
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let renewed_model_name = "gpt-oss-renewed";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let renewed_service_name: iroha_data_model::name::Name =
        "vision_portal_v2".parse().expect_value();
    let rebound_service_name: iroha_data_model::name::Name =
        "vision_portal_v3".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let renewed_fee: Quantity = "0.000012".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("domain", "universal").expect_value(),
        "xor".parse().expect_value(),
    );

    {
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        seed_test_call_hash(&mut stx, 0xE1);
        advertise_sample_model_host(&mut stx)?;

        standard_hf_shared_lease_join(
            repo_id,
            resolved_revision,
            model_name,
            &service_name,
            storage_class,
            lease_term_ms,
            &lease_asset_definition_id,
            &base_fee,
        )
        .execute(&ALICE_ID, &mut stx)?;

        standard_hf_shared_lease_renewal(
            repo_id,
            resolved_revision,
            renewed_model_name,
            &renewed_service_name,
            storage_class,
            lease_term_ms,
            &lease_asset_definition_id,
            &renewed_fee,
        )
        .execute(&ALICE_ID, &mut stx)?;

        stx.apply();
        state_block.commit()?;
    }

    let first_pool_expires_at_ms = {
        let view = state.view();
        let world = view.world();
        world
            .soracloud_hf_shared_lease_pools()
            .iter()
            .next()
            .map(|(_pool_id, pool)| pool.window_expires_at_ms)
            .expect_value()
    };
    let queued_placement_id = {
        let view = state.view();
        let world = view.world();
        let source_id = hf_source_id(repo_id, resolved_revision)?;
        let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
        world
            .soracloud_hf_shared_lease_pools()
            .get(&pool_id)
            .and_then(|pool| pool.queued_next_window.as_ref())
            .map(|next_window| next_window.planned_placement.placement_id)
            .expect_value()
    };

    let second_block_header = sample_block_header_at(first_pool_expires_at_ms.saturating_add(1));
    let mut second_state_block = state.block(second_block_header);
    let mut second_stx = second_state_block.transaction();

    standard_hf_shared_lease_join(
        repo_id,
        resolved_revision,
        renewed_model_name,
        &rebound_service_name,
        storage_class,
        lease_term_ms,
        &lease_asset_definition_id,
        &renewed_fee,
    )
    .execute(&ALICE_ID, &mut second_stx)?;

    second_stx.apply();
    second_state_block.commit()?;

    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let member_key = (pool_id.to_string(), ALICE_ID.to_string());
    let view = state.view();
    let world = view.world();
    let pool = world
        .soracloud_hf_shared_lease_pools()
        .get(&pool_id)
        .expect_value();
    let member = world
        .soracloud_hf_shared_lease_members()
        .get(&member_key)
        .expect_value();
    let source = world.soracloud_hf_sources().get(&source_id).expect_value();
    let placement = world.soracloud_hf_placements().get(&pool_id).expect_value();
    let audit_event = world
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .max_by_key(|(sequence, _event)| *sequence)
        .map(|(_sequence, event)| event)
        .expect_value();

    assert_eq!(pool.status, SoraHfSharedLeaseStatusV1::Active);
    assert_eq!(pool.active_member_count, 1);
    assert!(pool.queued_next_window.is_none());
    assert_eq!(pool.window_started_at_ms, first_pool_expires_at_ms);
    assert_eq!(
        pool.window_expires_at_ms,
        first_pool_expires_at_ms.saturating_add(lease_term_ms)
    );
    assert_eq!(pool.base_fee, renewed_fee);
    assert_eq!(source.model_name, renewed_model_name);
    assert_eq!(placement.placement_id, queued_placement_id);
    assert_eq!(member.status, SoraHfSharedLeaseMemberStatusV1::Active);
    assert_eq!(member.joined_at_ms, first_pool_expires_at_ms);
    assert!(member.last_charge.is_zero());
    assert!(member.last_compute_charge.is_zero());
    assert!(member.service_bindings.contains(service_name.as_ref()));
    assert!(
        member
            .service_bindings
            .contains(renewed_service_name.as_ref())
    );
    assert!(
        member
            .service_bindings
            .contains(rebound_service_name.as_ref())
    );
    assert_eq!(audit_event.action, SoraHfSharedLeaseActionV1::Join);
    assert!(audit_event.charged.is_zero());
    assert_eq!(audit_event.lease_expires_at_ms, pool.window_expires_at_ms);
    Ok(())
}

#[test]
fn join_hf_shared_lease_rejects_when_no_model_host_can_run_profile() -> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "xor".parse().expect_value(),
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let error = standard_hf_shared_lease_join(
        repo_id,
        resolved_revision,
        model_name,
        &service_name,
        storage_class,
        lease_term_ms,
        &lease_asset_definition_id,
        &base_fee,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();

    assert!(
        error
            .to_string()
            .contains("no eligible validator host advert"),
        "unexpected error: {error}"
    );
    Ok(())
}

#[test]
fn join_hf_shared_lease_rejects_noncanonical_compute_cap_before_world_mutation()
-> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect_value(),
        "xor".parse().expect_value(),
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let source_count_before = stx.world.soracloud_hf_sources.len();
    let pool_count_before = stx.world.soracloud_hf_shared_lease_pools.len();
    let member_count_before = stx.world.soracloud_hf_shared_lease_members.len();
    let audit_count_before = stx.world.soracloud_hf_shared_lease_audit_events.len();

    let error = isi::JoinSoracloudHfSharedLease {
        repo_id: repo_id.to_string(),
        resolved_revision: resolved_revision.to_string(),
        model_name: model_name.to_string(),
        service_name: service_name.clone(),
        apartment_name: None,
        storage_class,
        lease_term_ms,
        lease_asset_definition_id: lease_asset_definition_id.clone(),
        base_fee: base_fee.clone(),
        resource_profile: Some(sample_hf_resource_profile()),
        max_compute_reservation_fee: "0.000001".parse().expect_value(),
        provenance: hf_shared_lease_join_provenance(
            repo_id,
            resolved_revision,
            model_name,
            &service_name,
            None,
            storage_class,
            lease_term_ms,
            &lease_asset_definition_id,
            &base_fee,
        ),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_error();

    assert_invalid_parameter_contains(error, "canonical V1 cap");
    assert_eq!(stx.world.soracloud_hf_sources.len(), source_count_before);
    assert_eq!(
        stx.world.soracloud_hf_shared_lease_pools.len(),
        pool_count_before
    );
    assert_eq!(
        stx.world.soracloud_hf_shared_lease_members.len(),
        member_count_before
    );
    assert_eq!(
        stx.world.soracloud_hf_shared_lease_audit_events.len(),
        audit_count_before
    );
    Ok(())
}

#[test]
fn join_hf_shared_lease_late_join_prorates_compute_and_refunds_existing_members()
-> Result<(), eyre::Report> {
    let mut state = sample_soracloud_state()?;
    state.nexus.get_mut().fees.fee_sink_account_id = ALICE_ID.to_string();

    let repo_id = "openai/gpt-oss";
    let resolved_revision = "main";
    let model_name = "gpt-oss";
    let service_name: iroha_data_model::name::Name = "vision_portal".parse().expect_value();
    let bob_service_name: iroha_data_model::name::Name = "vision_portal_bob".parse().expect_value();
    let storage_class = StorageClass::Warm;
    let lease_term_ms = 60_000_u64;
    let base_fee: Quantity = "0.00001".parse().expect_value();
    let lease_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("domain", "universal").expect_value(),
        "xor".parse().expect_value(),
    );

    {
        let mut state_block = state.block(sample_block_header());
        let mut stx = state_block.transaction();
        Register::account(Account::new(BOB_ID.clone()))
            .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        Grant::account_permission(
            Permission::new(CAN_MANAGE_SORACLOUD_PERMISSION.into(), Json::new(())),
            BOB_ID.clone(),
        )
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        Register::asset_definition(
            AssetDefinition::numeric(lease_asset_definition_id.clone())
                .with_name(lease_asset_definition_id.name().to_string()),
        )
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        Mint::asset_quantity(
            100_000_u32,
            AssetId::new(lease_asset_definition_id.clone(), ALICE_ID.clone()),
        )
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        Mint::asset_quantity(
            100_000_u32,
            AssetId::new(lease_asset_definition_id.clone(), BOB_ID.clone()),
        )
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
        advertise_sample_model_host(&mut stx)?;

        standard_hf_shared_lease_join(
            repo_id,
            resolved_revision,
            model_name,
            &service_name,
            storage_class,
            lease_term_ms,
            &lease_asset_definition_id,
            &base_fee,
        )
        .execute(&ALICE_ID, &mut stx)?;

        stx.apply();
        state_block.commit()?;
    }

    let source_id = hf_source_id(repo_id, resolved_revision)?;
    let pool_id = hf_shared_lease_pool_id(source_id, storage_class, lease_term_ms)?;
    let (first_window_started_at_ms, first_window_expires_at_ms, placement_fee) = {
        let view = state.view();
        let world = view.world();
        let pool = world
            .soracloud_hf_shared_lease_pools()
            .get(&pool_id)
            .expect_value();
        let placement = world.soracloud_hf_placements().get(&pool_id).expect_value();
        (
            pool.window_started_at_ms,
            pool.window_expires_at_ms,
            placement.total_reservation_fee.clone(),
        )
    };
    let second_join_time_ms =
        first_window_started_at_ms.saturating_add(lease_term_ms.saturating_div(2));

    let second_block_header =
        ValidBlock::new_dummy_and_modify_header(&BOB_KEYPAIR.clone().into_parts().1, |header| {
            header.creation_time_ms = second_join_time_ms;
        })
        .as_ref()
        .header();
    let mut second_state_block = state.block(second_block_header);
    let mut second_stx = second_state_block.transaction();
    seed_test_call_hash(&mut second_stx, 0xE2);

    isi::JoinSoracloudHfSharedLease {
        repo_id: repo_id.to_string(),
        resolved_revision: resolved_revision.to_string(),
        model_name: model_name.to_string(),
        service_name: bob_service_name.clone(),
        apartment_name: None,
        storage_class,
        lease_term_ms,
        lease_asset_definition_id: lease_asset_definition_id.clone(),
        base_fee: base_fee.clone(),
        resource_profile: Some(sample_hf_resource_profile()),
        max_compute_reservation_fee: sample_hf_compute_reservation_cap(lease_term_ms),
        provenance: hf_shared_lease_join_provenance_for(
            &BOB_KEYPAIR,
            repo_id,
            resolved_revision,
            model_name,
            &bob_service_name,
            None,
            storage_class,
            lease_term_ms,
            &lease_asset_definition_id,
            &base_fee,
        ),
    }
    .execute(&BOB_ID, &mut second_stx)?;

    second_stx.apply();
    second_state_block.commit()?;

    let remaining_ms = first_window_expires_at_ms.saturating_sub(second_join_time_ms);
    let expected_storage_remaining = prorated_window_fee(&base_fee, remaining_ms, lease_term_ms)?;
    let expected_storage_join_fee =
        divide_quantity_by_member_count(&expected_storage_remaining, 2, "test storage join fee")?;
    let expected_compute_remaining =
        prorated_window_fee(&placement_fee, remaining_ms, lease_term_ms)?;
    let expected_compute_join_fee =
        divide_quantity_by_member_count(&expected_compute_remaining, 2, "test compute join fee")?;
    let alice_member_key = (pool_id.to_string(), ALICE_ID.to_string());
    let bob_member_key = (pool_id.to_string(), BOB_ID.to_string());
    let view = state.view();
    let world = view.world();
    let pool = world
        .soracloud_hf_shared_lease_pools()
        .get(&pool_id)
        .expect_value();
    let alice_member = world
        .soracloud_hf_shared_lease_members()
        .get(&alice_member_key)
        .expect_value();
    let bob_member = world
        .soracloud_hf_shared_lease_members()
        .get(&bob_member_key)
        .expect_value();
    let initial_balance = Quantity::from(100_000_u32);
    let total_join_fee = expected_storage_join_fee
        .checked_add(&expected_compute_join_fee)
        .expect_value();
    let alice_balance = world
        .assets()
        .get(&AssetId::new(
            lease_asset_definition_id.clone(),
            ALICE_ID.clone(),
        ))
        .expect_value()
        .0
        .clone();
    let bob_balance = world
        .assets()
        .get(&AssetId::new(
            lease_asset_definition_id.clone(),
            BOB_ID.clone(),
        ))
        .expect_value()
        .0
        .clone();
    let audit_event = world
        .soracloud_hf_shared_lease_audit_events()
        .iter()
        .max_by_key(|(sequence, _event)| *sequence)
        .map(|(_sequence, event)| event)
        .expect_value();

    assert_eq!(pool.active_member_count, 2);
    assert_eq!(alice_member.total_refunded, expected_storage_join_fee);
    assert_eq!(
        alice_member.total_compute_refunded,
        expected_compute_join_fee
    );
    assert_eq!(bob_member.total_paid, expected_storage_join_fee);
    assert_eq!(bob_member.total_compute_paid, expected_compute_join_fee);
    assert_eq!(bob_member.last_charge, expected_storage_join_fee);
    assert_eq!(bob_member.last_compute_charge, expected_compute_join_fee);
    assert!(bob_member.last_compute_charge <= sample_hf_compute_reservation_cap(lease_term_ms));
    assert_eq!(
        alice_balance,
        initial_balance.checked_add(&total_join_fee).expect_value()
    );
    assert_eq!(
        bob_balance,
        initial_balance.checked_sub(&total_join_fee).expect_value()
    );
    assert_eq!(audit_event.charged, total_join_fee);
    Ok(())
}

#[test]
fn inrou_replica_runtime_updates_ignore_missing_placement() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name: iroha_data_model::name::Name = "hayahi_live".parse().expect_value();
    let service_version = "2026.04.28.075015";
    let runtime_state = sample_inrou_replica_runtime_state_for(
        service_name.clone(),
        service_version,
        1,
        ALICE_ID.clone(),
    );
    let key = inrou_replica_runtime_key(
        &runtime_state.service_name,
        service_version,
        runtime_state.replica_slot,
    );
    stx.world
        .soracloud_inrou_replica_runtime
        .insert(key.clone(), runtime_state.clone());

    isi::SetSoracloudInrouReplicaRuntimeState {
        state: runtime_state.clone(),
    }
    .execute(&ALICE_ID, &mut stx)?;

    assert!(
        stx.world
            .soracloud_inrou_replica_runtime
            .get(&key)
            .is_none(),
        "stale runtime update without an active placement should be cleared instead of failing"
    );
    stx.world
        .soracloud_inrou_replica_runtime
        .insert(key.clone(), runtime_state);

    isi::ClearSoracloudInrouReplicaRuntimeState {
        service_name,
        service_version: service_version.to_string(),
        replica_slot: 1,
    }
    .execute(&ALICE_ID, &mut stx)?;

    assert!(
        stx.world
            .soracloud_inrou_replica_runtime
            .get(&key)
            .is_none(),
        "stale clear without an active placement should remove local runtime state"
    );
    Ok(())
}

#[test]
fn set_inrou_replica_runtime_state_records_matching_placement() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name: iroha_data_model::name::Name = "hayahi_live".parse().expect_value();
    let service_version = "2026.04.28.075015";
    let runtime_state = sample_inrou_replica_runtime_state_for(
        service_name.clone(),
        service_version,
        1,
        ALICE_ID.clone(),
    );
    let placement =
        sample_inrou_service_placement_record_for(service_name, service_version, &runtime_state);
    insert_inrou_service_placement_record(&mut stx, placement);

    isi::SetSoracloudInrouReplicaRuntimeState {
        state: runtime_state.clone(),
    }
    .execute(&ALICE_ID, &mut stx)?;

    let key = inrou_replica_runtime_key(
        &runtime_state.service_name,
        service_version,
        runtime_state.replica_slot,
    );
    assert_eq!(
        stx.world.soracloud_inrou_replica_runtime.get(&key),
        Some(&runtime_state)
    );
    Ok(())
}

#[test]
fn inrou_replica_runtime_updates_ignore_non_assigned_validator() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_soracloud_permission_on_chain(
        &kura,
        iroha_data_model::ChainId::from(TAIRA_TESTNET_CHAIN_ID),
    )?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    Register::account(Account::new(BOB_ID.clone()))
        .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
    insert_active_public_lane_validator(&mut stx, BOB_ID.clone(), 500);
    let service_name: iroha_data_model::name::Name = "hayahi_live".parse().expect_value();
    let service_version = "2026.04.28.075015";
    let assigned_runtime_state = sample_inrou_replica_runtime_state_for(
        service_name.clone(),
        service_version,
        1,
        ALICE_ID.clone(),
    );
    let placement = sample_inrou_service_placement_record_for(
        service_name.clone(),
        service_version,
        &assigned_runtime_state,
    );
    insert_inrou_service_placement_record(&mut stx, placement);
    let key = inrou_replica_runtime_key(&service_name, service_version, 1);
    stx.world
        .soracloud_inrou_replica_runtime
        .insert(key.clone(), assigned_runtime_state.clone());
    let stale_runtime_state = sample_inrou_replica_runtime_state_for(
        service_name.clone(),
        service_version,
        1,
        BOB_ID.clone(),
    );

    isi::SetSoracloudInrouReplicaRuntimeState {
        state: stale_runtime_state,
    }
    .execute(&BOB_ID, &mut stx)?;

    assert_eq!(
        stx.world.soracloud_inrou_replica_runtime.get(&key),
        Some(&assigned_runtime_state),
        "runtime telemetry from a non-assigned validator should not invalidate or overwrite state"
    );
    isi::ClearSoracloudInrouReplicaRuntimeState {
        service_name,
        service_version: service_version.to_owned(),
        replica_slot: 1,
    }
    .execute(&BOB_ID, &mut stx)?;
    assert_eq!(
        stx.world.soracloud_inrou_replica_runtime.get(&key),
        Some(&assigned_runtime_state),
        "a non-assigned validator should not clear another replica's runtime state"
    );
    Ok(())
}

#[test]
fn set_inrou_replica_runtime_state_ignores_mismatched_placement_fields() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let service_name: iroha_data_model::name::Name = "hayahi_live".parse().expect_value();
    let service_version = "2026.04.28.075015";
    let assigned_runtime_state = sample_inrou_replica_runtime_state_for(
        service_name.clone(),
        service_version,
        1,
        ALICE_ID.clone(),
    );
    let placement = sample_inrou_service_placement_record_for(
        service_name.clone(),
        service_version,
        &assigned_runtime_state,
    );
    insert_inrou_service_placement_record(&mut stx, placement);
    let key = inrou_replica_runtime_key(&service_name, service_version, 1);
    stx.world
        .soracloud_inrou_replica_runtime
        .insert(key.clone(), assigned_runtime_state.clone());
    let mut mismatched_runtime_state = assigned_runtime_state.clone();
    mismatched_runtime_state.peer_id = "12D3KooWMismatchedRuntimePeer".to_string();

    isi::SetSoracloudInrouReplicaRuntimeState {
        state: mismatched_runtime_state,
    }
    .execute(&ALICE_ID, &mut stx)?;

    assert_eq!(
        stx.world.soracloud_inrou_replica_runtime.get(&key),
        Some(&assigned_runtime_state),
        "runtime telemetry that no longer matches placement should not overwrite valid state"
    );
    Ok(())
}

fn upgrade_service_bundle(
    state_transaction: &mut StateTransaction<'_, '_>,
    bundle: &SoraDeploymentBundleV1,
) -> Result<(), InstructionExecutionError> {
    isi::UpgradeSoracloudService {
        bundle: bundle.clone(),
        initial_service_configs: BTreeMap::new(),
        initial_service_secrets: BTreeMap::new(),
        provenance: bundle_provenance(bundle),
    }
    .execute(&ALICE_ID, state_transaction)
}

fn deploy_service_bundle_with_materials(
    state_transaction: &mut StateTransaction<'_, '_>,
    bundle: &SoraDeploymentBundleV1,
    initial_service_configs: BTreeMap<String, Json>,
    initial_service_secrets: BTreeMap<String, SecretEnvelopeV1>,
) -> Result<(), InstructionExecutionError> {
    let provenance_payload =
        iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
            bundle,
            &initial_service_configs,
            &initial_service_secrets,
        )
        .expect_value();
    isi::DeploySoracloudService {
        bundle: bundle.clone(),
        initial_service_configs,
        initial_service_secrets,
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &provenance_payload),
        },
    }
    .execute(&ALICE_ID, state_transaction)
}

#[test]
fn deploy_soracloud_service_records_bundle_and_audit_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_bundle("portal", "1.0.0", 0);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    assert!(
        world
            .soracloud_service_revisions()
            .get(&(service_name.as_ref().to_owned(), "1.0.0".to_string()))
            .is_some()
    );
    let deployment = world
        .soracloud_service_deployments()
        .get(&service_name)
        .expect_value();
    assert_eq!(deployment.current_service_version, "1.0.0");
    assert_eq!(deployment.revision_count, 1);
    assert_eq!(deployment.process_generation, 1);
    assert!(deployment.active_rollout.is_none());
    assert_eq!(world.soracloud_service_audit_events().iter().count(), 1);
    Ok(())
}

#[test]
fn deploy_soracloud_service_rejects_missing_shared_http_service_volume() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut bundle = sample_bundle("portal", "1.0.0", 0);
    bundle.container.runtime = SoraContainerRuntimeV1::Inrou;
    bundle.container.inrou = Some(sample_inrou_manifest());
    bundle.service.execution_plane =
        iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService;
    bundle.service.state_bindings.clear();
    bundle.service.handlers.clear();
    bundle.service.lease_volumes = vec![SoraLeaseVolumeBindingV1 {
        volume_name: "root_disk".parse().expect_value(),
        kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
        storage_class: StorageClass::Warm,
        mount_path: "/".to_string(),
        max_total_bytes: NonZeroU64::new(8 * 1024 * 1024 * 1024).expect_value(),
    }];
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle).expect_error();
    Ok(())
}

#[test]
fn report_soracloud_service_lease_usage_updates_authoritative_lease_state()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut bundle = sample_bundle("portal", "1.0.0", 0);
    bundle.container.runtime = SoraContainerRuntimeV1::Inrou;
    bundle.container.inrou = Some(sample_inrou_manifest());
    bundle.container.capabilities.network = SoraNetworkPolicyV1::Open;
    bundle.service.execution_plane =
        iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService;
    bundle.service.economics = SoraHttpServiceEconomicsV1 {
        schema_version: iroha_data_model::soracloud::SORA_HTTP_SERVICE_ECONOMICS_VERSION_V1,
        quota_class: "taira-open".to_string(),
        deployment_deposit: "1".parse().expect_value(),
        prepaid_runtime_balance: "0.000005".parse().expect_value(),
        runtime_price_per_sequence: "0.000000001".parse().expect_value(),
        storage_price_per_gib_sequence: "0.000000001".parse().expect_value(),
        egress_price_per_mib: "0.000005".parse().expect_value(),
        lease_duration_sequences: NonZeroU64::new(100).expect_value(),
    };
    bundle.service.lease_volumes = sample_inrou_lease_volumes();
    bundle.service.state_bindings.clear();
    bundle.service.handlers.clear();
    bundle.service.artifacts[0].handler_name = None;
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    isi::ReportSoracloudServiceLeaseUsage {
        service_name: bundle.service.service_name.clone(),
        active_service_version: bundle.service.service_version.clone(),
        accounted_egress_bytes: 1024 * 1024,
    }
    .execute(&ALICE_ID, &mut stx)?;

    let deployment = stx
        .world
        .soracloud_service_deployments
        .get(&bundle.service.service_name)
        .expect_value();
    let lease = deployment.service_lease.as_ref().expect_value();
    assert_eq!(lease.accounted_egress_bytes, 1024 * 1024);
    assert_eq!(lease.status, SoraServiceLeaseStatusV1::Exhausted);
    assert!(
        lease
            .last_status_reason
            .as_deref()
            .is_some_and(|reason| { reason.contains("prepaid runtime balance exhausted") })
    );
    Ok(())
}

#[test]
fn deploy_soracloud_service_accepts_required_inline_materials() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut bundle = sample_bundle("portal", "1.0.0", 0);
    bundle.container.required_config_names = vec!["runtime/feature_flag".to_string()];
    bundle.container.required_secret_names = vec!["db/password".to_string()];
    bundle.service.container.manifest_hash = Hash::new(Encode::encode(&bundle.container));
    let initial_service_configs = BTreeMap::from([(
        "runtime/feature_flag".to_string(),
        Json::from(norito::json!(true)),
    )]);
    let initial_service_secrets =
        BTreeMap::from([("db/password".to_string(), sample_service_secret_envelope())]);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle_with_materials(
        &mut stx,
        &bundle,
        initial_service_configs,
        initial_service_secrets,
    )?;

    stx.apply();
    state_block.commit()?;

    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    let view = state.view();
    let deployment = view
        .world()
        .soracloud_service_deployments()
        .get(&service_name)
        .expect_value();
    assert_eq!(deployment.config_generation, 1);
    assert_eq!(deployment.secret_generation, 1);
    assert!(
        deployment
            .service_configs
            .contains_key("runtime/feature_flag")
    );
    assert!(deployment.service_secrets.contains_key("db/password"));
    Ok(())
}

#[test]
fn delete_soracloud_service_config_rejects_required_active_material() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut bundle = sample_bundle("portal", "1.0.0", 0);
    bundle.container.required_config_names = vec!["runtime/feature_flag".to_string()];
    bundle.service.container.manifest_hash = Hash::new(Encode::encode(&bundle.container));
    let initial_service_configs = BTreeMap::from([(
        "runtime/feature_flag".to_string(),
        Json::from(norito::json!(true)),
    )]);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle_with_materials(
        &mut stx,
        &bundle,
        initial_service_configs,
        BTreeMap::new(),
    )?;

    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    let error = isi::DeleteSoracloudServiceConfig {
        service_name: service_name.clone(),
        config_name: "runtime/feature_flag".to_string(),
        provenance: service_config_delete_manifest_provenance(
            &service_name,
            "runtime/feature_flag",
        ),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert!(
        error
            .to_string()
            .contains("required service config `runtime/feature_flag` is missing"),
        "unexpected error: {error}"
    );
    Ok(())
}

#[test]
fn upgrade_soracloud_service_starts_canary_rollout() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let deploy_bundle = sample_bundle("portal", "1.0.0", 0);
    let upgrade_bundle = sample_bundle("portal", "1.1.0", 25);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &deploy_bundle)?;
    upgrade_service_bundle(&mut stx, &upgrade_bundle)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    let deployment = world
        .soracloud_service_deployments()
        .get(&service_name)
        .expect_value();
    let active_rollout = deployment.active_rollout.as_ref().expect_value();
    assert_eq!(deployment.current_service_version, "1.1.0");
    assert_eq!(deployment.revision_count, 2);
    assert_eq!(active_rollout.canary_percent, 25);
    assert_eq!(active_rollout.stage, SoraRolloutStageV1::Canary);
    assert_eq!(world.soracloud_service_audit_events().iter().count(), 2);
    Ok(())
}

#[test]
fn unhealthy_rollout_auto_rolls_back_to_baseline() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let deploy_bundle = sample_bundle("portal", "1.0.0", 0);
    let upgrade_bundle = sample_bundle("portal", "1.1.0", 25);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &deploy_bundle)?;
    upgrade_service_bundle(&mut stx, &upgrade_bundle)?;

    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    let rollout_handle = latest_service_audit_event(&stx, &service_name)
        .and_then(|event| event.rollout_handle)
        .expect_value();
    let governance_tx_hash = Hash::new(b"gov-hash");
    isi::AdvanceSoracloudRollout {
        service_name: service_name.clone(),
        rollout_handle: rollout_handle.clone(),
        healthy: false,
        promote_to_percent: None,
        governance_tx_hash,
        provenance: rollout_provenance(
            &service_name,
            &rollout_handle,
            false,
            None,
            governance_tx_hash,
        ),
    }
    .execute(&ALICE_ID, &mut stx)?;
    isi::AdvanceSoracloudRollout {
        service_name: service_name.clone(),
        rollout_handle: rollout_handle.clone(),
        healthy: false,
        promote_to_percent: None,
        governance_tx_hash,
        provenance: rollout_provenance(
            &service_name,
            &rollout_handle,
            false,
            None,
            governance_tx_hash,
        ),
    }
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let deployment = world
        .soracloud_service_deployments()
        .get(&service_name)
        .expect_value();
    let last_rollout = deployment.last_rollout.as_ref().expect_value();
    assert_eq!(deployment.current_service_version, "1.0.0");
    assert!(deployment.active_rollout.is_none());
    assert_eq!(last_rollout.stage, SoraRolloutStageV1::RolledBack);
    assert_eq!(last_rollout.traffic_percent, 0);
    assert_eq!(deployment.process_generation, 3);
    assert_eq!(world.soracloud_service_audit_events().iter().count(), 4);
    Ok(())
}

#[test]
fn rollback_soracloud_service_reuses_admitted_revision() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let deploy_bundle = sample_bundle("portal", "1.0.0", 0);
    let upgrade_bundle = sample_bundle("portal", "1.1.0", 100);
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &deploy_bundle)?;
    upgrade_service_bundle(&mut stx, &upgrade_bundle)?;

    let service_name: iroha_data_model::name::Name = "portal".parse().expect_value();
    isi::RollbackSoracloudService {
        service_name: service_name.clone(),
        target_version: Some("1.0.0".to_string()),
        provenance: rollback_provenance(&service_name, Some("1.0.0")),
    }
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let deployment = world
        .soracloud_service_deployments()
        .get(&service_name)
        .expect_value();
    assert_eq!(deployment.current_service_version, "1.0.0");
    assert_eq!(deployment.revision_count, 2);
    assert_eq!(deployment.process_generation, 3);
    assert_eq!(world.soracloud_service_audit_events().iter().count(), 3);
    Ok(())
}

#[test]
fn mutate_soracloud_state_records_authoritative_service_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_bundle_with_state_binding(
        "portal",
        "1.0.0",
        0,
        "vault",
        "/state/private",
        SoraStateEncryptionV1::Plaintext,
        SoraStateMutabilityV1::ReadWrite,
        512,
        2_048,
    );
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let (service_name, binding_name) = portal_vault_names();
    let governance_tx_hash = Hash::new(b"gov-state");
    let value_payload = vec![0xAB; 256];
    state_upsert_instruction(
        &service_name,
        &binding_name,
        "/state/private/patient-1",
        value_payload,
        SoraStateEncryptionV1::Plaintext,
        governance_tx_hash,
        None,
    )
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let view = state.view();
    let world = view.world();
    let entry = world
        .soracloud_service_state_entries()
        .get(&(
            service_name.as_ref().to_owned(),
            binding_name.as_ref().to_owned(),
            "/state/private/patient-1".to_string(),
        ))
        .expect_value();
    assert_eq!(entry.encryption, SoraStateEncryptionV1::Plaintext);
    assert_eq!(entry.payload_bytes.get(), 256);
    assert_eq!(
        entry.source_action,
        SoraServiceLifecycleActionV1::StateMutation
    );
    let recorded_audit = world
        .soracloud_service_audit_events()
        .get(&2)
        .expect_value();
    assert_eq!(
        recorded_audit.action,
        SoraServiceLifecycleActionV1::StateMutation
    );
    assert_eq!(recorded_audit.binding_name.as_ref(), Some(&binding_name));
    assert_eq!(
        recorded_audit.state_key.as_deref(),
        Some("/state/private/patient-1")
    );
    Ok(())
}

fn deploy_sample_fhe_service(
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(Name, Name), InstructionExecutionError> {
    deploy_service_bundle(state_transaction, &sample_fhe_state_bundle())?;
    Ok(portal_vault_names())
}

fn record_fhe_input_entries(
    state_transaction: &mut StateTransaction<'_, '_>,
    service_name: &Name,
    binding_name: &Name,
    inputs: &[(&str, &[u8])],
    residual_multiple_bound: u128,
    bounded_noise_public_key_digest: Option<Hash>,
    governance_tx_hash: Hash,
) -> Result<(), InstructionExecutionError> {
    for (state_key, payload) in inputs {
        let mut entry = sample_fhe_state_entry(
            service_name,
            binding_name,
            state_key,
            payload.to_vec(),
            residual_multiple_bound,
            governance_tx_hash,
        );
        if let Some(public_key_digest) = bounded_noise_public_key_digest {
            entry.fhe_public_key_digest = Some(public_key_digest);
            entry.fhe_bound_mode = Some(BfvCiphertextBoundModeV1::BoundedNoise);
        }
        record_service_state_entry(state_transaction, entry)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_soracloud_fhe_job_instruction(
    service_name: &Name,
    binding_name: &Name,
    job: FheJobSpecV1,
    policy: FheExecutionPolicyV1,
    param_set: FheParamSetV1,
    evaluation_keys: BfvEvaluationKeyBundle,
    evaluation_key_refresh_transcript: BfvEvaluationKeyRefreshTranscriptV1,
    public_key_proof: Option<SoracloudFhePublicKeyProofV1>,
    bootstrap_key_zero_refresh_proof: Option<SoracloudFheBootstrapKeyProofV1>,
    governance_tx_hash: Hash,
) -> iroha_data_model::isi::InstructionBox {
    let provenance = fhe_job_provenance(
        service_name,
        binding_name,
        job.clone(),
        policy.clone(),
        param_set.clone(),
        evaluation_keys.clone(),
        evaluation_key_refresh_transcript.clone(),
        public_key_proof.clone(),
        bootstrap_key_zero_refresh_proof.clone(),
        None,
        governance_tx_hash,
    );
    iroha_data_model::isi::InstructionBox::from(isi::RunSoracloudFheJob {
        service_name: service_name.clone(),
        binding_name: binding_name.clone(),
        job,
        policy,
        param_set,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof,
        bootstrap_key_zero_refresh_proof,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash,
        provenance,
    })
}

fn default_soracloud_fhe_job_instruction(
    service_name: &Name,
    binding_name: &Name,
    job: FheJobSpecV1,
    governance_tx_hash: Hash,
) -> iroha_data_model::isi::InstructionBox {
    run_soracloud_fhe_job_instruction(
        service_name,
        binding_name,
        job,
        sample_fhe_policy(),
        sample_fhe_param_set(),
        sample_bfv_evaluation_key_bundle(),
        sample_bfv_refresh_transcript(),
        None,
        None,
        governance_tx_hash,
    )
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
fn assert_persisted_fhe_job_output(
    state: &State,
    service_name: &Name,
    binding_name: &Name,
    output_state_key: &str,
    public_key_digest: Hash,
    residual_multiple_bound: u128,
    bound_mode: BfvCiphertextBoundModeV1,
) -> Vec<u8> {
    let view = state.view();
    let entry = view
        .world()
        .soracloud_service_state_entries()
        .get(&(
            service_name.as_ref().to_owned(),
            binding_name.as_ref().to_owned(),
            output_state_key.to_owned(),
        ))
        .expect_value();
    assert_eq!(entry.encryption, SoraStateEncryptionV1::FheCiphertext);
    assert_eq!(
        entry.payload_bytes.get(),
        u64::try_from(entry.payload.len()).expect_value()
    );
    assert_eq!(entry.payload_commitment, Hash::new(&entry.payload));
    assert_eq!(entry.fhe_public_key_digest, Some(public_key_digest));
    assert_eq!(
        entry.fhe_residual_multiple_bound,
        Some(residual_multiple_bound)
    );
    assert_eq!(entry.fhe_bound_mode, Some(bound_mode));
    assert_eq!(entry.source_action, SoraServiceLifecycleActionV1::FheJobRun);
    entry.payload.clone()
}

#[test]
fn run_soracloud_fhe_job_rejects_missing_policy_bound_public_key_proof() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = deploy_sample_fhe_service(&mut stx)?;
    let input_1_payload = sample_fhe_payload(b"alice", b"seed-missing-public-key-proof-1");
    let input_2_payload = sample_fhe_payload(b"bob", b"seed-missing-public-key-proof-2");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    record_fhe_input_entries(
        &mut stx,
        &service_name,
        &binding_name,
        &[
            ("/state/private/input-1", &input_1_payload),
            ("/state/private/input-2", &input_2_payload),
        ],
        input_residual_bound,
        None,
        Hash::new(b"input-state"),
    )?;

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/input-1", &input_1_payload),
        sample_fhe_input_ref("/state/private/input-2", &input_2_payload),
    ]);
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        Hash::new(b"gov-fhe-missing-public-key-proof"),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "requires public-key proof");
    Ok(())
}

#[test]
fn run_soracloud_fhe_job_rejects_input_public_key_digest_mismatch() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = deploy_sample_fhe_service(&mut stx)?;
    let input_1_payload = sample_fhe_payload(b"alice", b"seed-public-key-digest-mismatch-1");
    let input_2_payload = sample_fhe_payload(b"bob", b"seed-public-key-digest-mismatch-2");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    for (state_key, payload, public_key_digest) in [
        (
            "/state/private/input-1",
            input_1_payload.clone(),
            Hash::new(b"wrong-fhe-input-public-key-digest"),
        ),
        (
            "/state/private/input-2",
            input_2_payload.clone(),
            sample_bfv_public_key_digest(),
        ),
    ] {
        let mut entry = sample_fhe_state_entry(
            &service_name,
            &binding_name,
            state_key,
            payload,
            input_residual_bound,
            Hash::new(b"input-public-key-digest-mismatch-state"),
        );
        entry.fhe_public_key_digest = Some(public_key_digest);
        record_service_state_entry(&mut stx, entry)?;
    }

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/input-1", &input_1_payload),
        sample_fhe_input_ref("/state/private/input-2", &input_2_payload),
    ]);
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        Hash::new(b"gov-fhe-input-public-key-digest-mismatch"),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "public-key digest mismatch");
    Ok(())
}

#[test]
fn load_soracloud_fhe_inputs_rejects_bounded_noise_public_key_digest_mismatch()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();
    let params = ram_lfe_bfv_parameters_v1();
    let (_secret_key, public_key, _evaluation_keys, _transcript, _refresh_digest) =
        sample_registered_bounded_noise_bfv_material();
    let public_key_digest = bfv_public_key_digest(&params, &public_key).expect_value();
    let (service_name, binding_name) = portal_vault_names();
    let input_key = "/state/private/bounded-public-key-digest-drift";
    let input_payload =
        sample_bounded_noise_fhe_payload(&public_key, &[17, 19], "bounded-pk-digest-drift");
    let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let mut entry = sample_fhe_state_entry(
        &service_name,
        &binding_name,
        input_key,
        input_payload.clone(),
        input_bound,
        Hash::new(b"bounded-public-key-digest-drift-state"),
    );
    entry.fhe_public_key_digest = Some(Hash::new(b"wrong-bounded-noise-input-public-key-digest"));
    entry.fhe_bound_mode = Some(BfvCiphertextBoundModeV1::BoundedNoise);
    record_service_state_entry(&mut stx, entry)?;

    let job = sample_fhe_job(vec![sample_fhe_input_ref(input_key, &input_payload)]);
    let err = match load_soracloud_fhe_inputs(
        &params,
        &stx,
        &service_name,
        &binding_name,
        &job,
        &public_key,
        public_key_digest,
        BfvCiphertextBoundModeV1::BoundedNoise,
    ) {
        Ok(_) => panic!("bounded-noise inputs must bind the governed public-key digest"),
        Err(err) => err,
    };
    assert_invalid_parameter_contains(err, "public-key digest mismatch");
    Ok(())
}

#[test]
fn run_soracloud_fhe_job_rejects_all_zero_persisted_fhe_input() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = deploy_sample_fhe_service(&mut stx)?;
    let params = ram_lfe_bfv_parameters_v1();
    let degree = usize::from(params.polynomial_degree);
    let all_zero_input_payload = norito::to_bytes(&BfvIdentifierCiphertext {
        slots: vec![BfvCiphertext {
            c0: vec![0; degree],
            c1: vec![0; degree],
        }],
    })
    .expect_value();
    let valid_input_payload = sample_fhe_payload(b"bob", b"seed-all-zero-persisted-fhe-valid-peer");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&params).expect_value();

    record_fhe_input_entries(
        &mut stx,
        &service_name,
        &binding_name,
        &[
            ("/state/private/all-zero-input", &all_zero_input_payload),
            ("/state/private/valid-input", &valid_input_payload),
        ],
        input_residual_bound,
        None,
        Hash::new(b"input-all-zero-fhe-state"),
    )?;

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/all-zero-input", &all_zero_input_payload),
        sample_fhe_input_ref("/state/private/valid-input", &valid_input_payload),
    ]);
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        Hash::new(b"gov-fhe-all-zero-persisted-input"),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "all-zero ciphertext");
    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn run_soracloud_fhe_job_records_ciphertext_output_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = deploy_sample_fhe_service(&mut stx)?;
    let input_1_payload = sample_fhe_payload(b"alice", b"seed-1");
    let input_2_payload = sample_fhe_payload(b"bob", b"seed-2");
    let input_residual_bound =
        bfv_encrypted_zero_refresh_residual_multiple_bound(&ram_lfe_bfv_parameters_v1())
            .expect_value();
    record_fhe_input_entries(
        &mut stx,
        &service_name,
        &binding_name,
        &[
            ("/state/private/input-1", &input_1_payload),
            ("/state/private/input-2", &input_2_payload),
        ],
        input_residual_bound,
        None,
        Hash::new(b"input-state"),
    )?;
    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/input-1", &input_1_payload),
        sample_fhe_input_ref("/state/private/input-2", &input_2_payload),
    ]);
    let policy = sample_fhe_policy();
    let param_set = sample_fhe_param_set();
    let evaluation_keys = sample_bfv_evaluation_key_bundle();
    let evaluation_key_refresh_transcript = sample_bfv_refresh_transcript();
    let public_key_vk_box = sample_fhe_public_key_stark_vk_box();
    let (_public_key_vk_id, _public_key_vk_commitment) =
        install_fhe_public_key_verifier_record(&mut stx, public_key_vk_box.clone());
    let public_key_statement_hash = policy.public_key_proof_statement_digest.expect_value();
    let public_key_proof =
        sample_verified_fhe_public_key_proof(public_key_statement_hash, &public_key_vk_box);
    stx.apply();
    let mut stx = state_block.transaction();
    let governance_tx_hash = Hash::new(b"gov-fhe");
    let statement_hash = policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect_value();
    let mut out_of_scope_proof =
        sample_fhe_bootstrap_key_proof(statement_hash, [0x42; Hash::LENGTH]);
    out_of_scope_proof.proof.proof.bytes = vec![0xA5];
    out_of_scope_proof.proof.envelope_hash = Some(<[u8; Hash::LENGTH]>::from(Hash::new(
        &out_of_scope_proof.proof.proof.bytes,
    )));
    let err = run_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job.clone(),
        policy.clone(),
        param_set.clone(),
        evaluation_keys.clone(),
        evaluation_key_refresh_transcript.clone(),
        None,
        Some(out_of_scope_proof),
        governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "only accepted for bootstrap operations");

    run_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job.clone(),
        policy,
        param_set,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        Some(public_key_proof),
        None,
        governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let payload = assert_persisted_fhe_job_output(
        &state,
        &service_name,
        &binding_name,
        &job.output_state_key,
        sample_bfv_public_key_digest(),
        bfv_add_output_residual_multiple_bound(
            &ram_lfe_bfv_parameters_v1(),
            &[input_residual_bound, input_residual_bound],
        )
        .expect_value(),
        BfvCiphertextBoundModeV1::ExactResidualMultiple,
    );
    assert!(!payload.is_empty());
    let view = state.view();
    let world = view.world();
    assert_eq!(
        world
            .soracloud_service_audit_events()
            .get(&2)
            .expect_value()
            .action,
        SoraServiceLifecycleActionV1::FheJobRun
    );
    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn run_soracloud_fhe_job_records_bounded_noise_add_output_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_fhe_state_bundle();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let params = ram_lfe_bfv_parameters_v1();
    let (
        secret_key,
        public_key,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        refresh_digest,
    ) = sample_registered_bounded_noise_bfv_material();
    let (service_name, binding_name) = portal_vault_names();
    let input_1_payload =
        sample_bounded_noise_fhe_payload(&public_key, &[5, 7], "bounded-add-input-1");
    let input_2_payload =
        sample_bounded_noise_fhe_payload(&public_key, &[11, 13], "bounded-add-input-2");
    let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();
    let public_key_digest = bfv_public_key_digest(&params, &public_key).expect_value();
    record_fhe_input_entries(
        &mut stx,
        &service_name,
        &binding_name,
        &[
            ("/state/private/bounded-input-1", &input_1_payload),
            ("/state/private/bounded-input-2", &input_2_payload),
        ],
        fresh_bound,
        Some(public_key_digest),
        Hash::new(b"bounded-input-state"),
    )?;

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/bounded-input-1", &input_1_payload),
        sample_fhe_input_ref("/state/private/bounded-input-2", &input_2_payload),
    ]);
    let mut policy = sample_fhe_policy();
    policy.evaluation_key_digest = evaluation_keys.digest(&params).expect_value();
    policy.evaluation_key_refresh_transcript_digest = refresh_digest;
    policy.refresh_transcript_mode = BfvRefreshTranscriptModeV1::BoundedNoise;
    policy.public_key_proof_statement_digest = Some(public_key_proof_statement_digest_for(
        &params,
        &policy,
        &evaluation_key_refresh_transcript,
    ));
    policy.bootstrap_key_zero_refresh_proof_statement_digest = Some(
        evaluation_key_refresh_transcript
            .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
                &params,
                &evaluation_keys,
                BfvRefreshTranscriptModeV1::BoundedNoise,
            )
            .expect_value()
            .expect_value(),
    );
    let param_set = sample_fhe_param_set();
    let public_key_vk_box = sample_fhe_public_key_stark_vk_box();
    let (_public_key_vk_id, _public_key_vk_commitment) =
        install_fhe_public_key_verifier_record(&mut stx, public_key_vk_box.clone());
    let public_key_statement_hash = policy.public_key_proof_statement_digest.expect_value();
    let public_key_proof =
        sample_verified_fhe_public_key_proof(public_key_statement_hash, &public_key_vk_box);
    stx.apply();
    let mut stx = state_block.transaction();
    let governance_tx_hash = Hash::new(b"gov-fhe-bounded-add");
    run_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job.clone(),
        policy,
        param_set,
        evaluation_keys,
        evaluation_key_refresh_transcript,
        Some(public_key_proof),
        None,
        governance_tx_hash,
    )
    .execute(&ALICE_ID, &mut stx)?;

    stx.apply();
    state_block.commit()?;

    let output_payload = assert_persisted_fhe_job_output(
        &state,
        &service_name,
        &binding_name,
        &job.output_state_key,
        public_key_digest,
        bfv_add_bounded_noise_output_bound(&params, &[fresh_bound, fresh_bound]).expect_value(),
        BfvCiphertextBoundModeV1::BoundedNoise,
    );
    let output = decode_soracloud_fhe_envelope(&output_payload)?;
    let plaintext = output
        .slots
        .iter()
        .map(|slot| decrypt_bounded_noise(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();
    assert_eq!(plaintext, vec![16, 20]);
    Ok(())
}

#[cfg(all(feature = "zk-stark", feature = "zk-preverify"))]
#[test]
fn run_soracloud_fhe_job_records_bounded_noise_non_add_output_state() -> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let bundle = sample_fhe_state_bundle();
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    deploy_service_bundle(&mut stx, &bundle)?;

    let params = ram_lfe_bfv_parameters_v1();
    let (secret_key, public_key, relinearization_key) =
        keygen_bounded_noise_with_relinearization_from_seed(
            &params,
            b"soracloud-ledger-bounded-non-add-keygen",
        )
        .expect_value();
    let bootstrap_seed = b"soracloud-ledger-bounded-non-add-bootstrap";
    let bootstrap_key = bootstrap_key_bounded_noise_with_max_refresh_rounds_from_seed(
        &params,
        &public_key,
        "soracloud-ledger-bounded-non-add-bootstrap",
        2,
        bootstrap_seed,
    )
    .expect_value();
    let packed_rotation_steps = u32::from(params.polynomial_degree) / 2;
    let packed_automorphism_power =
        packed_left_rotation_galois_automorphism_power(&params, packed_rotation_steps)
            .expect_value();
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: vec![
            galois_key_bounded_noise_from_seed(
                &params,
                &secret_key,
                packed_automorphism_power,
                b"soracloud-ledger-bounded-non-add-packed-galois",
            )
            .expect_value(),
        ],
        bootstrap_key: Some(bootstrap_key),
    };
    let evaluation_key_refresh_transcript = BfvEvaluationKeyRefreshTranscriptV1 {
        public_key: public_key.clone(),
        rotation_transcripts: Vec::new(),
        bootstrap_transcript: Some(BfvBootstrapRefreshTranscriptV1 {
            key_id: "soracloud-ledger-bounded-non-add-bootstrap".to_string(),
            max_refresh_rounds: 2,
            seed: bootstrap_seed.to_vec(),
        }),
    };
    let refresh_digest = evaluation_key_refresh_transcript
        .digest_for_evaluation_keys_with_mode(
            &params,
            &evaluation_keys,
            BfvRefreshTranscriptModeV1::BoundedNoise,
        )
        .expect_value();
    let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).expect_value();

    let (service_name, binding_name) = portal_vault_names();
    let multiply_lhs_payload =
        sample_bounded_noise_fhe_payload(&public_key, &[5, 7], "bounded-mul-input-1");
    let multiply_rhs_payload =
        sample_bounded_noise_fhe_payload(&public_key, &[3, 4], "bounded-mul-input-2");
    let packed_input_slots = (0..usize::from(params.polynomial_degree))
        .map(|index| u64::try_from(index + 1).expect_value())
        .collect::<Vec<_>>();
    let packed_plaintext =
        encode_packed_plaintext_slots(&params, &packed_input_slots).expect_value();
    let packed_input = BfvIdentifierCiphertext {
        slots: vec![
            encrypt_bounded_noise_from_seed(
                &params,
                &public_key,
                &packed_plaintext,
                b"soracloud-ledger-bounded-packed-input",
            )
            .expect_value(),
        ],
    };
    let packed_payload = norito::to_bytes(&packed_input).expect_value();
    let bootstrap_payload =
        sample_bounded_noise_fhe_payload(&public_key, &[9, 11], "bounded-bootstrap-input");
    let public_key_digest = bfv_public_key_digest(&params, &public_key).expect_value();

    record_fhe_input_entries(
        &mut stx,
        &service_name,
        &binding_name,
        &[
            ("/state/private/bounded-mul-left", &multiply_lhs_payload),
            ("/state/private/bounded-mul-right", &multiply_rhs_payload),
            ("/state/private/bounded-packed", &packed_payload),
            ("/state/private/bounded-bootstrap", &bootstrap_payload),
        ],
        fresh_bound,
        Some(public_key_digest),
        Hash::new(b"bounded-non-add-input-state"),
    )?;

    let mut policy = sample_fhe_policy();
    policy.evaluation_key_digest = evaluation_keys.digest(&params).expect_value();
    policy.evaluation_key_refresh_transcript_digest = refresh_digest;
    policy.refresh_transcript_mode = BfvRefreshTranscriptModeV1::BoundedNoise;
    policy.public_key_proof_statement_digest = Some(public_key_proof_statement_digest_for(
        &params,
        &policy,
        &evaluation_key_refresh_transcript,
    ));
    policy.bootstrap_key_zero_refresh_proof_statement_digest = Some(
        evaluation_key_refresh_transcript
            .bootstrap_key_zero_refresh_proof_statement_digest_for_evaluation_keys_with_mode(
                &params,
                &evaluation_keys,
                BfvRefreshTranscriptModeV1::BoundedNoise,
            )
            .expect_value()
            .expect_value(),
    );
    policy.max_rotation_count = NonZeroU32::new(u32::from(params.polynomial_degree)).expect_value();
    policy.max_bootstrap_count = 2;
    let param_set = sample_fhe_param_set();
    let public_key_vk_box = sample_fhe_public_key_stark_vk_box();
    let (_public_key_vk_id, _public_key_vk_commitment) =
        install_fhe_public_key_verifier_record(&mut stx, public_key_vk_box.clone());
    let public_key_statement_hash = policy.public_key_proof_statement_digest.expect_value();
    let public_key_proof =
        sample_verified_fhe_public_key_proof(public_key_statement_hash, &public_key_vk_box);
    #[cfg(feature = "zk-preverify")]
    let bootstrap_key_proof = {
        let bootstrap_statement_hash = policy
            .bootstrap_key_zero_refresh_proof_statement_digest
            .expect_value();
        #[cfg(feature = "zk-stark")]
        let bootstrap_vk_box = sample_fhe_bootstrap_key_stark_vk_box();
        #[cfg(feature = "zk-stark")]
        let (_bootstrap_vk_id, _bootstrap_vk_commitment) =
            install_fhe_bootstrap_key_verifier_record(&mut stx, bootstrap_vk_box.clone());
        #[cfg(not(feature = "zk-stark"))]
        let (_bootstrap_vk_id, bootstrap_vk_commitment) =
            install_fhe_bootstrap_key_verifier_record(&mut stx, sample_fhe_bootstrap_key_vk_box());
        #[cfg(feature = "zk-stark")]
        let proof =
            sample_verified_fhe_bootstrap_key_proof(bootstrap_statement_hash, &bootstrap_vk_box);
        #[cfg(not(feature = "zk-stark"))]
        let proof =
            sample_fhe_bootstrap_key_proof(bootstrap_statement_hash, bootstrap_vk_commitment);
        stx.apply();
        proof
    };
    #[cfg(feature = "zk-preverify")]
    let mut stx = state_block.transaction();
    enable_stark_sample_proof_quotas(
        &mut stx,
        &[
            public_key_proof.proof.proof.bytes.len(),
            public_key_proof.proof.proof.bytes.len(),
            public_key_proof.proof.proof.bytes.len(),
            bootstrap_key_proof.proof.proof.bytes.len(),
        ],
    );

    let mut multiply_job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/bounded-mul-left", &multiply_lhs_payload),
        sample_fhe_input_ref("/state/private/bounded-mul-right", &multiply_rhs_payload),
    ]);
    multiply_job.job_id = "bounded-multiply-job".to_string();
    multiply_job.output_state_key = "/state/private/bounded-multiply-output".to_string();
    multiply_job.operation = FheJobOperationV1::Multiply;
    multiply_job.requested_multiplication_depth = 1;

    let mut packed_job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-packed",
        &packed_payload,
    )]);
    packed_job.job_id = "bounded-packed-rotate-job".to_string();
    packed_job.output_state_key = "/state/private/bounded-packed-output".to_string();
    packed_job.operation = FheJobOperationV1::RotateLeft;
    packed_job.rotation_steps = packed_rotation_steps;

    #[cfg(feature = "zk-preverify")]
    let mut bootstrap_job = sample_fhe_job(vec![sample_fhe_input_ref(
        "/state/private/bounded-bootstrap",
        &bootstrap_payload,
    )]);
    #[cfg(feature = "zk-preverify")]
    {
        bootstrap_job.job_id = "bounded-bootstrap-job".to_string();
        bootstrap_job.output_state_key = "/state/private/bounded-bootstrap-output".to_string();
        bootstrap_job.operation = FheJobOperationV1::Bootstrap;
        bootstrap_job.bootstrap_count = 2;
    }

    let jobs = vec![
        (multiply_job.clone(), b"gov-fhe-bounded-multiply".as_slice()),
        (
            packed_job.clone(),
            b"gov-fhe-bounded-packed-rotate".as_slice(),
        ),
    ];
    #[cfg(feature = "zk-preverify")]
    let jobs = {
        let mut jobs = jobs;
        jobs.push((
            bootstrap_job.clone(),
            b"gov-fhe-bounded-bootstrap".as_slice(),
        ));
        jobs
    };

    for (job, governance_seed) in jobs {
        let governance_tx_hash = Hash::new(governance_seed);
        #[cfg(feature = "zk-preverify")]
        let bootstrap_key_zero_refresh_proof =
            (job.bootstrap_count > 0).then(|| bootstrap_key_proof.clone());
        #[cfg(not(feature = "zk-preverify"))]
        let bootstrap_key_zero_refresh_proof = None;
        run_soracloud_fhe_job_instruction(
            &service_name,
            &binding_name,
            job,
            policy.clone(),
            param_set.clone(),
            evaluation_keys.clone(),
            evaluation_key_refresh_transcript.clone(),
            Some(public_key_proof.clone()),
            bootstrap_key_zero_refresh_proof,
            governance_tx_hash,
        )
        .execute(&ALICE_ID, &mut stx)?;
    }

    stx.apply();
    state_block.commit()?;

    let multiply_payload = assert_persisted_fhe_job_output(
        &state,
        &service_name,
        &binding_name,
        &multiply_job.output_state_key,
        public_key_digest,
        bfv_multiply_bounded_noise_output_bound(
            &params,
            &evaluation_keys.relinearization_key,
            fresh_bound,
            fresh_bound,
        )
        .expect_value(),
        BfvCiphertextBoundModeV1::BoundedNoise,
    );
    let multiply_output = decode_soracloud_fhe_envelope(&multiply_payload)?;
    let multiply_plaintext = multiply_output
        .slots
        .iter()
        .map(|slot| decrypt_bounded_noise(&params, &secret_key, slot).expect_value()[0])
        .collect::<Vec<_>>();
    assert_eq!(multiply_plaintext, vec![15, 28]);

    let packed_payload = assert_persisted_fhe_job_output(
        &state,
        &service_name,
        &binding_name,
        &packed_job.output_state_key,
        public_key_digest,
        bfv_packed_rotate_left_bounded_noise_output_bound(
            &params,
            &evaluation_keys.galois_keys,
            fresh_bound,
            packed_job.rotation_steps,
        )
        .expect_value(),
        BfvCiphertextBoundModeV1::BoundedNoise,
    );
    let packed_output = decode_soracloud_fhe_envelope(&packed_payload)?;
    assert_eq!(packed_output.slots.len(), 1);
    let packed_plaintext =
        decrypt_bounded_noise(&params, &secret_key, &packed_output.slots[0]).expect_value();
    let mut expected_packed_slots = packed_input_slots;
    expected_packed_slots.rotate_left(usize::try_from(packed_rotation_steps).expect_value());
    assert_eq!(
        decode_packed_plaintext_slots(&params, &packed_plaintext).expect_value(),
        expected_packed_slots
    );

    #[cfg(feature = "zk-preverify")]
    {
        let bootstrap_payload = assert_persisted_fhe_job_output(
            &state,
            &service_name,
            &binding_name,
            &bootstrap_job.output_state_key,
            public_key_digest,
            bfv_bootstrap_key_refresh_bounded_noise_output_bound(
                &params,
                evaluation_keys.bootstrap_key.as_ref().expect_value(),
                fresh_bound,
                bootstrap_job.bootstrap_count,
            )
            .expect_value(),
            BfvCiphertextBoundModeV1::BoundedNoise,
        );
        let bootstrap_output = decode_soracloud_fhe_envelope(&bootstrap_payload)?;
        let bootstrap_plaintext = bootstrap_output
            .slots
            .iter()
            .map(|slot| decrypt_bounded_noise(&params, &secret_key, slot).expect_value()[0])
            .collect::<Vec<_>>();
        assert_eq!(bootstrap_plaintext, vec![9, 11]);
    }
    Ok(())
}

#[test]
fn mutate_soracloud_state_rejects_malformed_fhe_payload_without_optional_proof()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = deploy_sample_fhe_service(&mut stx)?;
    let state_key = "/state/private/malformed-without-proof";
    let payload = structurally_truncated_fhe_payload();
    let governance_tx_hash = Hash::new(b"gov-malformed-fhe-without-proof");
    let audit_count = stx.world.soracloud_service_audit_events.len();
    let event_count = stx.world.internal_event_buf.len();

    let error = state_upsert_instruction(
        &service_name,
        &binding_name,
        state_key,
        payload,
        SoraStateEncryptionV1::FheCiphertext,
        governance_tx_hash,
        None,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();

    assert_invalid_parameter_contains(error, "invalid FHE ciphertext envelope");
    assert!(
        stx.world
            .soracloud_service_state_entries
            .get(&(
                service_name.as_ref().to_owned(),
                binding_name.as_ref().to_owned(),
                state_key.to_owned(),
            ))
            .is_none(),
        "malformed FHE input must not persist state"
    );
    assert_eq!(
        stx.world.soracloud_service_audit_events.len(),
        audit_count,
        "malformed FHE input must not append an audit record"
    );
    assert_eq!(
        stx.world.internal_event_buf.len(),
        event_count,
        "malformed FHE input must not stage events"
    );
    Ok(())
}

#[test]
fn run_soracloud_fhe_job_rejects_client_mutated_fhe_input_without_residual_metadata()
-> Result<(), eyre::Report> {
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let (service_name, binding_name) = deploy_sample_fhe_service(&mut stx)?;
    let input_1_payload = sample_fhe_payload(b"alice", b"seed-missing-bound-1");
    let input_2_payload = sample_fhe_payload(b"bob", b"seed-missing-bound-2");
    for (state_key, payload, governance_seed) in [
        (
            "/state/private/input-1",
            input_1_payload.clone(),
            b"gov-fhe-input-1".as_slice(),
        ),
        (
            "/state/private/input-2",
            input_2_payload.clone(),
            b"gov-fhe-input-2".as_slice(),
        ),
    ] {
        let governance_tx_hash = Hash::new(governance_seed);
        state_upsert_instruction(
            &service_name,
            &binding_name,
            state_key,
            payload,
            SoraStateEncryptionV1::FheCiphertext,
            governance_tx_hash,
            None,
        )
        .execute(&ALICE_ID, &mut stx)?;
    }

    let job = sample_fhe_job(vec![
        sample_fhe_input_ref("/state/private/input-1", &input_1_payload),
        sample_fhe_input_ref("/state/private/input-2", &input_2_payload),
    ]);
    let err = default_soracloud_fhe_job_instruction(
        &service_name,
        &binding_name,
        job,
        Hash::new(b"gov-fhe-missing-bound"),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_error();
    assert_invalid_parameter_contains(err, "missing exact BFV residual metadata");
    Ok(())
}
