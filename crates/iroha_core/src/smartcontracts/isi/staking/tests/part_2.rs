#[test]
fn stake_snapshot_widens_missing_validator_from_topology() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(16);
    set_public_stake_lane(&mut stx, 17, lane_id, "stake-snapshot-16");

    let (validator, _, _, _asset_def_id) = prepare_accounts(&mut stx);
    register_and_activate_validator(&mut stx, lane_id, &validator);

    stx.apply();
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    {
        let view = state.view();
        let roster = crate::state::StakeSnapshot::epoch_validator_peer_ids(&view, 0)
            .expect("validator should appear before topology change");
        assert!(
            roster.contains(&validator_peer),
            "validator should be present before topology change"
        );
    }

    let block = new_block_with_height(2);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let foreign_peer = checked_peer_id();
    let _ = stx.world.peers.push(foreign_peer.clone());
    stx.commit_topology.get_mut().clear();
    stx.commit_topology.get_mut().push(foreign_peer);
    stx.apply();
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let view = state.view();
    let roster =
        crate::state::StakeSnapshot::epoch_validator_peer_ids(&view, 0).unwrap_or_default();
    assert!(
        roster.contains(&validator_peer),
        "active validator should remain in the snapshot even if commit topology omits it"
    );
}

#[test]
fn stake_snapshot_drops_validator_when_peer_removed() {
    let state = setup_state();
    let block = new_block_with_height(1);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(17);
    set_public_stake_lane(&mut stx, 18, lane_id, "stake-snapshot-17");

    let (validator, _, _, _asset_def_id) = prepare_accounts(&mut stx);
    register_and_activate_validator(&mut stx, lane_id, &validator);

    stx.apply();
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    {
        let view = state.view();
        let roster = crate::state::StakeSnapshot::epoch_validator_peer_ids(&view, 0)
            .expect("validator should appear before peer removal");
        assert!(
            roster.contains(&validator_peer),
            "validator should be present before peer removal"
        );
    }

    let block = new_block_with_height(2);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    if let Some(pos) = stx
        .world
        .peers
        .iter()
        .position(|peer| peer == &validator_peer)
    {
        stx.world.peers.remove(pos);
    }
    stx.apply();
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let view = state.view();
    let roster =
        crate::state::StakeSnapshot::epoch_validator_peer_ids(&view, 0).unwrap_or_default();
    assert!(
        !roster.contains(&validator_peer),
        "validator should be dropped when its peer is removed from WSV"
    );
    let record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(17), validator.clone()))
        .expect("validator record persists");
    assert!(
        matches!(
            record.status,
            PublicLaneValidatorStatus::Active | PublicLaneValidatorStatus::PendingActivation(_)
        ),
        "peer removal gating should not mutate validator status"
    );
}

#[test]
fn bond_and_unbond_updates_totals() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    validator_registration_with_stake(LaneId::new(7), &validator, Quantity::from(500_u64))
        .execute(&validator, &mut stx)
        .unwrap();

    stake_bond(
        LaneId::new(7),
        &validator,
        &delegator,
        Quantity::from(250_u64),
    )
    .execute(&delegator, &mut stx)
    .unwrap();

    let release_at_ms = stx.block_unix_timestamp_ms();
    stake_unbond(
        LaneId::new(7),
        &validator,
        &delegator,
        Hash::new("req"),
        Quantity::from(100_u64),
        release_at_ms,
    )
    .execute(&delegator, &mut stx)
    .unwrap();

    finalize_unbond(LaneId::new(7), &validator, &delegator, Hash::new("req"))
        .execute(&delegator, &mut stx)
        .unwrap();

    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(7), validator.clone()))
            .is_some(),
        "validator not stored before apply"
    );

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(7), validator.clone()))
        .unwrap();
    assert_eq!(record.total_stake, Quantity::from(650_u64));

    let share = view
        .world
        .public_lane_stake_shares()
        .get(&(LaneId::new(7), validator.clone(), delegator.clone()))
        .unwrap();
    assert_eq!(share.bonded, Quantity::from(150_u64));
    assert!(share.pending_unbonds.is_empty());

    let escrow_asset = AssetId::new(asset_def_id.clone(), escrow.clone());
    let validator_stake = AssetId::new(asset_def_id.clone(), validator.clone());
    let delegator_stake = AssetId::new(asset_def_id, delegator.clone());
    let escrow_balance = view
        .world
        .assets()
        .get(&escrow_asset)
        .expect("escrow balance after unbond");
    assert_eq!(escrow_balance.as_ref(), &Quantity::from(650_u64));
    let validator_balance = view
        .world
        .assets()
        .get(&validator_stake)
        .expect("validator free stake");
    let delegator_balance = view
        .world
        .assets()
        .get(&delegator_stake)
        .expect("delegator free stake");
    assert_eq!(validator_balance.as_ref(), &Quantity::from(9_500_u64));
    assert_eq!(delegator_balance.as_ref(), &Quantity::from(9_850_u64));
}

#[test]
#[allow(clippy::too_many_lines)]
fn bond_schedule_and_finalize_require_staker_authority() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(83);
    validator_registration_with_stake(lane_id, &validator, Quantity::from(500_u64))
        .execute(&validator, &mut stx)
        .expect("register validator");

    let err = stake_bond(lane_id, &validator, &delegator, Quantity::from(250_u64))
        .execute(&ALICE_ID, &mut stx)
        .expect_err("non-staker authority must not bond delegator funds");
    assert_invariant_contains(
        &err,
        "bond_public_lane_stake rejected: authority must match staker account",
    );
    assert!(
        stx.world
            .public_lane_stake_shares
            .get(&(lane_id, validator.clone(), delegator.clone()))
            .is_none(),
        "rejected bond must not create delegator stake"
    );

    stake_bond(lane_id, &validator, &delegator, Quantity::from(250_u64))
        .execute(&delegator, &mut stx)
        .expect("delegator can bond own funds");

    let release_at_ms = stx.block_unix_timestamp_ms();
    let err = stake_unbond(
        lane_id,
        &validator,
        &delegator,
        Hash::new("authority-unbond"),
        Quantity::from(100_u64),
        release_at_ms,
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("non-staker authority must not schedule delegator unbond");
    assert_invariant_contains(
        &err,
        "schedule_public_lane_unbond rejected: authority must match staker account",
    );
    let share = stx
        .world
        .public_lane_stake_shares
        .get(&(lane_id, validator.clone(), delegator.clone()))
        .expect("delegator share remains present");
    assert_eq!(share.bonded, Quantity::from(250_u64));
    assert!(share.pending_unbonds.is_empty());

    stake_unbond(
        lane_id,
        &validator,
        &delegator,
        Hash::new("authority-unbond"),
        Quantity::from(100_u64),
        release_at_ms,
    )
    .execute(&delegator, &mut stx)
    .expect("delegator can schedule own unbond");

    let err = finalize_unbond(
        lane_id,
        &validator,
        &delegator,
        Hash::new("authority-unbond"),
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("non-staker authority must not finalize delegator unbond");
    assert_invariant_contains(
        &err,
        "finalize_public_lane_unbond rejected: authority must match staker account",
    );
    let share = stx
        .world
        .public_lane_stake_shares
        .get(&(lane_id, validator.clone(), delegator.clone()))
        .expect("delegator share remains present after rejected finalize");
    assert!(
        share
            .pending_unbonds
            .contains_key(&Hash::new("authority-unbond")),
        "rejected finalize must leave pending unbond intact"
    );

    finalize_unbond(
        lane_id,
        &validator,
        &delegator,
        Hash::new("authority-unbond"),
    )
    .execute(&delegator, &mut stx)
    .expect("delegator can finalize own unbond");

    let share = stx
        .world
        .public_lane_stake_shares
        .get(&(lane_id, validator.clone(), delegator.clone()))
        .expect("delegator share remains after finalize");
    assert_eq!(share.bonded, Quantity::from(150_u64));
    assert!(share.pending_unbonds.is_empty());

    let escrow_balance = stx
        .world
        .assets
        .get(&AssetId::new(asset_def_id.clone(), escrow))
        .expect("escrow balance after authorized finalize");
    assert_eq!(escrow_balance.as_ref(), &Quantity::from(650_u64));
    let delegator_balance = stx
        .world
        .assets
        .get(&AssetId::new(asset_def_id, delegator))
        .expect("delegator balance after authorized finalize");
    assert_eq!(delegator_balance.as_ref(), &Quantity::from(9_850_u64));
}

#[test]
fn register_requires_peer() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    stx.world.peers.clear();
    let res = validator_registration(LaneId::new(42), &validator).execute(&validator, &mut stx);

    assert!(res.is_err(), "expected register to fail when peer missing");
}

#[test]
fn activate_transitions_pending_to_active() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    // Register matching peer so validator admission passes.
    let peer_id = crate::PeerId::from(validator.expect_single_signatory().clone());
    let _ = stx.world.peers.push(peer_id);

    register_and_activate_validator(&mut stx, LaneId::new(2), &validator);

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(2), validator.clone()))
        .unwrap();
    assert!(matches!(record.status, PublicLaneValidatorStatus::Active));
}

#[test]
fn exit_sets_exited_and_allows_reregister() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let peer_id = crate::PeerId::from(validator.expect_single_signatory().clone());
    let _ = stx.world.peers.push(peer_id);

    validator_registration(LaneId::new(3), &validator)
        .execute(&validator, &mut stx)
        .unwrap();

    let now_ms = stx.block_unix_timestamp_ms();
    validator_exit(LaneId::new(3), &validator, now_ms)
        .execute(&validator, &mut stx)
        .unwrap();

    // Re-register should succeed once exited.
    validator_registration_with_stake(LaneId::new(3), &validator, Quantity::from(500_u64))
        .execute(&validator, &mut stx)
        .expect("re-register after exit");
}

#[test]
fn exit_rejects_non_validator_authority() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(84);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");

    let err = validator_exit(lane_id, &validator, stx.block_unix_timestamp_ms())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("non-validator authority must not exit another validator");
    assert_invariant_contains(
        &err,
        "exit_public_lane_validator rejected: authority must match validator account",
    );

    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("validator record remains present");
    assert!(
        matches!(
            record.status,
            PublicLaneValidatorStatus::PendingActivation(_)
        ),
        "rejected exit must not mutate validator lifecycle state"
    );
}

#[test]
fn exit_public_lane_validator_rejects_mismatched_public_lane_validator_row() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(163);
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(164),
        &validator,
        PublicLaneValidatorStatus::Active,
        Quantity::from(1_000_u64),
    );

    let err = validator_exit(lane_id, &validator, stx.block_unix_timestamp_ms())
        .execute(&validator, &mut stx)
        .expect_err("mismatched validator row must reject exit");

    assert_invariant_contains(&err, "does not match its storage key");
    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched record remains present");
    assert!(matches!(record.status, PublicLaneValidatorStatus::Active));
}

#[test]
fn slashed_validator_must_exit_before_reregistering() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(34);
    let (validator, _, _, asset_def_id) = prepare_accounts(&mut stx);
    let peer_id = crate::PeerId::from(validator.expect_single_signatory().clone());
    let _ = stx.world.peers.push(peer_id);

    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .unwrap();

    validator_slash(
        lane_id,
        &validator,
        Hash::new("slash-reason"),
        Quantity::from(100_u64),
        "evidence",
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("slash succeeds");

    let err = validator_registration_with_stake(lane_id, &validator, Quantity::from(250_u64))
        .execute(&validator, &mut stx)
        .expect_err("slashed validator should remain registered until exited");
    assert_invariant_contains(&err, "already registered");

    let now_ms = stx.block_unix_timestamp_ms();
    validator_exit(lane_id, &validator, now_ms)
        .execute(&validator, &mut stx)
        .expect("exit slashed validator");

    validator_registration_with_stake(lane_id, &validator, Quantity::from(250_u64))
        .execute(&validator, &mut stx)
        .expect("re-register after exit");

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let record = view
        .world
        .public_lane_validators()
        .get(&(lane_id, validator.clone()))
        .expect("validator record");
    assert!(
        matches!(
            record.status,
            PublicLaneValidatorStatus::PendingActivation(_)
        ),
        "re-registration should reset lifecycle after exit"
    );
    let stake_balance = view
        .world
        .assets()
        .get(&AssetId::new(asset_def_id, validator.clone()))
        .expect("stake balance tracked");
    assert!(
        stake_balance.as_ref() < &Quantity::from(10_000_u64),
        "stake should have been withdrawn for re-registration"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn slashed_exit_with_release_timer_frees_capacity() {
    let state = setup_state();
    let block = new_block_with_height_and_time(1, 1_000);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);

    let lane_id = LaneId::new(35);
    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);

    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .unwrap();

    validator_slash(
        lane_id,
        &validator,
        Hash::new("slash-release-gate"),
        Quantity::from(200_u64),
        "evidence",
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    let release_at_ms = stx.block_unix_timestamp_ms().saturating_add(5_000);
    validator_exit(lane_id, &validator, release_at_ms)
        .execute(&validator, &mut stx)
        .unwrap();
    stx.apply();
    state_block.commit().unwrap();

    // Prepare replacement validator in a dedicated setup block.
    let setup_block = new_block_with_height_and_time(2, release_at_ms.saturating_sub(2_000));
    let mut setup_state_block = state.block(setup_block.as_ref().header());
    let mut setup_tx = setup_state_block.transaction();
    setup_tx.nexus.staking.max_validators = nonzero!(1u32);
    setup_tx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    setup_tx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    setup_tx.nexus.staking.slash_sink_account_id = escrow.to_string();
    let (replacement, _replacement_kp) = gen_account_in("nexus");
    Register::account(Account::new(replacement.clone()))
        .execute(&ALICE_ID, &mut setup_tx)
        .unwrap();
    let replacement_peer = register_peer_for_account(&mut setup_tx, &replacement);
    setup_tx
        .commit_topology
        .get_mut()
        .push(replacement_peer.clone());
    Mint::asset_quantity(
        10_000u32,
        AssetId::new(asset_def_id.clone(), replacement.clone()),
    )
    .execute(&ALICE_ID, &mut setup_tx)
    .unwrap();
    setup_tx.apply();
    setup_state_block.commit().unwrap();

    let prerelease_block = new_block_with_height_and_time(3, release_at_ms.saturating_sub(1));
    let mut prerelease_state_block = state.block(prerelease_block.as_ref().header());
    {
        let mut prerelease_tx = prerelease_state_block.transaction();
        prerelease_tx.nexus.staking.max_validators = nonzero!(1u32);
        prerelease_tx.nexus.staking.stake_asset_id = asset_def_id.to_string();
        prerelease_tx.nexus.staking.stake_escrow_account_id = escrow.to_string();
        prerelease_tx.nexus.staking.slash_sink_account_id = escrow.to_string();
        let err = validator_registration(lane_id, &replacement)
            .execute(&replacement, &mut prerelease_tx)
            .expect_err("capacity should remain full until release time");
        assert!(
            matches!(
                err,
                Error::InvariantViolation(ref msg) if msg.contains("maximum validator capacity")
            ),
            "unexpected prerelease error: {err:?}"
        );
        prerelease_tx.apply();
    }
    prerelease_state_block.commit().unwrap();

    let post_block = new_block_with_height_and_time(4, release_at_ms.saturating_add(1));
    let mut post_state_block = state.block(post_block.as_ref().header());
    let mut post_tx = post_state_block.transaction();
    post_tx.nexus.staking.max_validators = nonzero!(1u32);
    post_tx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    post_tx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    post_tx.nexus.staking.slash_sink_account_id = escrow.to_string();
    if !post_tx.commit_topology.get().contains(&replacement_peer) {
        post_tx
            .commit_topology
            .get_mut()
            .push(replacement_peer.clone());
    }
    validator_registration(lane_id, &replacement)
        .execute(&replacement, &mut post_tx)
        .expect("capacity should free after exit release");

    let previous = post_tx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()))
        .expect("slashed validator record still present");
    assert!(
        matches!(previous.status, PublicLaneValidatorStatus::Exited),
        "release should finalize exit before replacement registers"
    );

    post_tx.apply();
    post_state_block.commit().unwrap();

    let view = state.view();
    assert!(
        view.world
            .public_lane_validators()
            .get(&(lane_id, replacement))
            .is_some(),
        "replacement should register once exit release matures"
    );
}

#[test]
fn unregister_peer_exits_validator_and_drops_roster() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let peer_id = crate::PeerId::from(validator.expect_single_signatory().clone());

    register_and_activate_validator(&mut stx, LaneId::new(31), &validator);

    {
        use iroha_data_model::isi::register::Unregister;
        Unregister::<Peer>::peer(peer_id.clone())
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
    }

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(31), validator.clone()))
        .expect("validator record after peer removal");
    assert!(matches!(record.status, PublicLaneValidatorStatus::Exited));

    let roster = <crate::state::StateView as crate::state::StakeSnapshot>::epoch_validator_peer_ids(
        &view, 0,
    );
    assert!(
        roster
            .as_ref()
            .is_none_or(|peers| !peers.contains(&peer_id)),
        "peer should not appear in roster after unregistration"
    );
}

#[test]
fn unregister_peer_removes_stake_shares() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(32);
    let (validator, delegator, _, _) = prepare_accounts(&mut stx);
    let peer_id = crate::PeerId::from(validator.expect_single_signatory().clone());

    register_and_activate_validator(&mut stx, lane_id, &validator);

    stake_bond(lane_id, &validator, &delegator, Quantity::from(250_u64))
        .execute(&delegator, &mut stx)
        .unwrap();

    // Ensure stake shares exist before unregistration.
    let pre_exit_shares = stx
        .world
        .public_lane_stake_shares
        .iter()
        .filter(|((lane, val, _), _)| *lane == lane_id && val == &validator)
        .count();
    assert!(
        pre_exit_shares > 0,
        "expected bonded stake shares prior to unregister"
    );

    {
        use iroha_data_model::isi::register::Unregister;
        Unregister::<Peer>::peer(peer_id.clone())
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
    }

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let remaining_shares = view
        .world
        .public_lane_stake_shares()
        .iter()
        .filter(|((lane, val, _), _)| *lane == lane_id && val == &validator)
        .count();
    assert_eq!(
        remaining_shares, 0,
        "stake shares for exited validator must be pruned"
    );

    let record = view
        .world
        .public_lane_validators()
        .get(&(lane_id, validator.clone()))
        .expect("validator record after removal");
    assert!(matches!(record.status, PublicLaneValidatorStatus::Exited));
}

#[test]
fn bond_rejects_without_funds() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, _, asset_def_id) = prepare_accounts(&mut stx);
    let delegator_asset = AssetId::new(asset_def_id.clone(), delegator.clone());
    let delegator_balance = Quantity::from(10_000_u64);
    stx.world
        .withdraw_numeric_asset(&delegator_asset, &delegator_balance)
        .expect("drain delegator funds");

    validator_registration_with_stake(LaneId::new(12), &validator, Quantity::from(500_u64))
        .execute(&validator, &mut stx)
        .unwrap();

    let res = stake_bond(
        LaneId::new(12),
        &validator,
        &delegator,
        Quantity::from(500_u64),
    )
    .execute(&delegator, &mut stx);

    assert!(
        matches!(res, Err(Error::Math(MathError::NotEnoughQuantity))),
        "expected bond to fail when staker lacks funds"
    );
}

#[test]
fn bond_public_lane_stake_rejects_mismatched_public_lane_validator_row() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(165);
    let delegator_asset = AssetId::new(asset_def_id.clone(), delegator.clone());
    let escrow_asset = AssetId::new(asset_def_id, escrow);
    let delegator_before = stx
        .world
        .assets
        .get(&delegator_asset)
        .expect("delegator stake asset")
        .as_ref()
        .clone();
    let escrow_before = stx
        .world
        .assets
        .get(&escrow_asset)
        .map_or_else(Quantity::zero, |asset| asset.as_ref().clone());
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(166),
        &validator,
        PublicLaneValidatorStatus::Active,
        Quantity::from(1_000_u64),
    );

    let err = stake_bond(lane_id, &validator, &delegator, Quantity::from(100_u64))
        .execute(&delegator, &mut stx)
        .expect_err("mismatched validator row must reject bonding");

    assert_invariant_contains(&err, "does not match its storage key");
    assert_eq!(
        stx.world
            .assets
            .get(&delegator_asset)
            .expect("delegator stake asset after rejection")
            .as_ref(),
        &delegator_before
    );
    assert_eq!(
        stx.world
            .assets
            .get(&escrow_asset)
            .map_or_else(Quantity::zero, |asset| asset.as_ref().clone()),
        escrow_before
    );
    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched record remains present");
    assert_eq!(record.total_stake, Quantity::from(1_000_u64));
}

#[test]
fn register_rejects_below_min_stake() {
    let mut state = setup_state();
    state.nexus.get_mut().staking.min_validator_stake = 2_000_u64.into();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let res = validator_registration(LaneId::new(3), &validator).execute(&validator, &mut stx);

    assert!(res.is_err(), "expected min stake rejection");
}

#[test]
fn register_rejects_when_peer_missing() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let missing_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator has signatory")
            .clone(),
    );
    if let Some(index) = stx
        .world
        .peers
        .iter()
        .position(|peer| peer == &missing_peer)
    {
        stx.world.peers.remove(index);
    }

    let res = validator_registration(LaneId::new(42), &validator).execute(&validator, &mut stx);

    assert!(
        matches!(res, Err(Error::InvariantViolation(ref msg)) if msg.contains("peer")),
        "expected missing peer rejection, got {res:?}"
    );
}

#[test]
fn unbond_respects_delay() {
    let mut state = setup_state();
    state.nexus.get_mut().staking.unbonding_delay = Duration::from_secs(10);
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, _, _) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(4), &validator)
        .execute(&validator, &mut stx)
        .unwrap();

    let release_at_ms = stx.block_unix_timestamp_ms();
    let res = stake_unbond(
        LaneId::new(4),
        &validator,
        &delegator,
        Hash::new("req-delay"),
        Quantity::from(100_u64),
        release_at_ms,
    )
    .execute(&delegator, &mut stx);

    assert!(res.is_err(), "expected unbond delay enforcement");
}

#[test]
fn schedule_public_lane_unbond_rejects_mismatched_public_lane_validator_row() {
    let mut state = setup_state();
    state.nexus.get_mut().staking.unbonding_delay = Duration::from_millis(0);
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(167);
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(168),
        &validator,
        PublicLaneValidatorStatus::Active,
        Quantity::from(1_000_u64),
    );

    let err = stake_unbond(
        lane_id,
        &validator,
        &delegator,
        Hash::new("req-mismatched"),
        Quantity::from(100_u64),
        stx.block_unix_timestamp_ms(),
    )
    .execute(&delegator, &mut stx)
    .expect_err("mismatched validator row must reject unbond scheduling");

    assert_invariant_contains(&err, "does not match its storage key");
    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched record remains present");
    assert_eq!(record.total_stake, Quantity::from(1_000_u64));
}

#[test]
fn slash_transfers_funds_to_sink() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    // Route slashes to the delegator account to ensure the transfer is observable.
    stx.nexus.staking.slash_sink_account_id = delegator.to_string();

    validator_registration(LaneId::new(13), &validator)
        .execute(&validator, &mut stx)
        .unwrap();
    stake_bond(
        LaneId::new(13),
        &validator,
        &delegator,
        Quantity::from(500_u64),
    )
    .execute(&delegator, &mut stx)
    .unwrap();

    validator_slash(
        LaneId::new(13),
        &validator,
        Hash::new("slash-escrow"),
        Quantity::from(400_u64),
        "evidence",
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let escrow_asset = AssetId::new(asset_def_id.clone(), escrow.clone());
    let sink_asset = AssetId::new(asset_def_id.clone(), delegator.clone());
    let escrow_balance = view
        .world
        .assets()
        .get(&escrow_asset)
        .expect("escrow asset after slash");
    let sink_balance = view
        .world
        .assets()
        .get(&sink_asset)
        .expect("slash sink asset");
    assert_eq!(escrow_balance.as_ref(), &Quantity::from(1_100_u64));
    assert_eq!(sink_balance.as_ref(), &Quantity::from(9_900_u64));

    let validator_record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(13), validator.clone()))
        .expect("validator after slash");
    assert_eq!(validator_record.total_stake, Quantity::from(1_100_u64));
    assert_eq!(validator_record.self_stake, Quantity::from(600_u64));

    let self_share = view
        .world
        .public_lane_stake_shares()
        .get(&(LaneId::new(13), validator.clone(), validator.clone()))
        .expect("self stake share after slash");
    assert_eq!(self_share.bonded, Quantity::from(600_u64));

    let delegator_share = view
        .world
        .public_lane_stake_shares()
        .get(&(LaneId::new(13), validator, delegator))
        .expect("delegator stake share after slash");
    assert_eq!(delegator_share.bonded, Quantity::from(500_u64));
}

#[test]
fn slash_public_lane_validator_rejects_mismatched_public_lane_validator_row() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(169);
    let escrow_asset = AssetId::new(asset_def_id, escrow);
    let escrow_before = stx
        .world
        .assets
        .get(&escrow_asset)
        .map_or_else(Quantity::zero, |asset| asset.as_ref().clone());
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(170),
        &validator,
        PublicLaneValidatorStatus::Active,
        Quantity::from(1_000_u64),
    );

    let err = validator_slash(
        lane_id,
        &validator,
        Hash::new("slash-mismatched-row"),
        Quantity::from(100_u64),
        "evidence",
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("mismatched validator row must reject slashing");

    assert_invariant_contains(&err, "does not match its storage key");
    assert_eq!(
        stx.world
            .assets
            .get(&escrow_asset)
            .map_or_else(Quantity::zero, |asset| asset.as_ref().clone()),
        escrow_before
    );
    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched record remains present");
    assert!(matches!(record.status, PublicLaneValidatorStatus::Active));
    assert_eq!(record.total_stake, Quantity::from(1_000_u64));
}

#[test]
fn slash_ignores_mismatched_public_lane_stake_share_rows() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, _escrow, _asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(171);
    stx.nexus.staking.max_slash_bps = 10_000;
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");
    stake_bond(lane_id, &validator, &delegator, Quantity::from(100_u64))
        .execute(&delegator, &mut stx)
        .expect("bond delegator stake");

    let validator_key = (lane_id, validator.clone());
    let share_key = (lane_id, validator.clone(), delegator.clone());
    let validator_before = stx
        .world
        .public_lane_validators
        .get(&validator_key)
        .expect("validator before slash")
        .clone();
    assert_eq!(validator_before.total_stake, Quantity::from(1_100_u64));
    let mut malformed_share = stx
        .world
        .public_lane_stake_shares
        .get(&share_key)
        .expect("delegator share before corruption")
        .clone();
    malformed_share.lane_id = LaneId::new(172);
    stx.world
        .public_lane_stake_shares
        .insert(share_key.clone(), malformed_share);

    let err = validator_slash(
        lane_id,
        &validator,
        Hash::new("slash-mismatched-share-row"),
        Quantity::from(1_100_u64),
        "evidence",
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("mismatched stake-share row must not satisfy slash");

    assert_invariant_contains(&err, "could not be satisfied by stake shares");
    let validator_after = stx
        .world
        .public_lane_validators
        .get(&validator_key)
        .expect("validator after rejected slash");
    assert_eq!(
        validator_after.total_stake, validator_before.total_stake,
        "rejected slash must not reduce validator total stake"
    );
    assert_eq!(
        validator_after.self_stake, validator_before.self_stake,
        "rejected slash must not reduce validator self stake"
    );
    assert!(
        !matches!(
            validator_after.status,
            PublicLaneValidatorStatus::Slashed(_)
        ),
        "rejected slash must not mark validator as slashed"
    );
    let share_after = stx
        .world
        .public_lane_stake_shares
        .get(&share_key)
        .expect("malformed share remains as stored");
    assert_eq!(share_after.lane_id, LaneId::new(172));
    assert_eq!(share_after.bonded, Quantity::from(100_u64));
}

#[test]
fn claim_rewards_transfers_and_marks_epoch() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    seed_test_call_hash(&mut stx, 0xD1);

    let (_sink, validator, reward_asset, asset_def_id) =
        configure_reward_fixture(&mut stx, LaneId::new(0), 1_000);
    stx.nexus.staking.reward_dust_threshold = Quantity::zero();

    let share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::from(150_u64),
    };
    reward_record(
        LaneId::new(0),
        1,
        reward_asset.clone(),
        Quantity::from(150_u64),
        vec![share],
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    ClaimPublicLaneRewards {
        lane_id: LaneId::new(0),
        account: validator.clone(),
        upto_epoch: Some(1),
    }
    .execute(&validator, &mut stx)
    .unwrap();

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let claimed = view
        .world
        .public_lane_reward_claims()
        .get(&(LaneId::new(0), validator.clone(), reward_asset.clone()))
        .copied()
        .expect("claim marker");
    assert_eq!(claimed, 1);

    let validator_asset = AssetId::new(asset_def_id.clone(), validator.clone());
    let balance = view
        .world
        .assets()
        .get(&validator_asset)
        .expect("validator reward asset");
    assert_eq!(balance.as_ref(), &Quantity::from(150_u64));
}

#[test]
fn claim_rewards_skips_dust() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.tx_call_hash = Some(Hash::prehashed([0xD2; Hash::LENGTH]));

    let (_sink, validator, reward_asset, asset_def_id) =
        configure_reward_fixture(&mut stx, LaneId::new(11), 500);
    stx.nexus.staking.reward_dust_threshold = 100_u64.into();

    let share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::from(50_u64),
    };
    reward_record(
        LaneId::new(11),
        1,
        reward_asset.clone(),
        Quantity::from(50_u64),
        vec![share],
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    ClaimPublicLaneRewards {
        lane_id: LaneId::new(11),
        account: validator.clone(),
        upto_epoch: Some(1),
    }
    .execute(&validator, &mut stx)
    .unwrap();

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let claimed = view
        .world
        .public_lane_reward_claims()
        .get(&(LaneId::new(11), validator.clone(), reward_asset.clone()))
        .copied()
        .expect("claim marker");
    assert_eq!(claimed, 1);

    let validator_asset = AssetId::new(asset_def_id.clone(), validator.clone());
    assert!(
        view.world.assets().get(&validator_asset).is_none(),
        "dust claim should not transfer funds"
    );
}

#[test]
fn claim_rewards_ignores_mismatched_reward_record_rows() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    seed_test_call_hash(&mut stx, 0xD9);

    let lane_id = LaneId::new(13);
    let (_sink, validator, reward_asset, asset_def_id) =
        configure_reward_fixture(&mut stx, lane_id, 50);
    stx.nexus.staking.reward_dust_threshold = Quantity::zero();
    stx.world.public_lane_rewards.insert(
        (lane_id, 1),
        PublicLaneRewardRecord {
            lane_id: LaneId::new(14),
            epoch: 1,
            asset: reward_asset.clone(),
            total_reward: Quantity::from(25_u64),
            shares: vec![PublicLaneRewardShare {
                account: validator.clone(),
                role: PublicLaneRewardRole::Validator,
                amount: Quantity::from(25_u64),
            }],
            metadata: Metadata::default(),
        },
    );

    ClaimPublicLaneRewards {
        lane_id,
        account: validator.clone(),
        upto_epoch: Some(1),
    }
    .execute(&validator, &mut stx)
    .unwrap();

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    assert!(
        view.world
            .public_lane_reward_claims()
            .get(&(lane_id, validator.clone(), reward_asset))
            .is_none(),
        "mismatched reward row must not advance claim cursor"
    );
    let validator_asset = AssetId::new(asset_def_id, validator);
    assert!(
        view.world.assets().get(&validator_asset).is_none(),
        "mismatched reward row must not transfer rewards"
    );
}

#[test]
fn claim_rewards_accepts_i105_fee_sink() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    seed_test_call_hash(&mut stx, 0xD3);

    let (_sink, validator, reward_asset, _asset_def_id) =
        configure_reward_fixture(&mut stx, LaneId::new(12), 200);
    stx.nexus.staking.reward_dust_threshold = Quantity::zero();

    let share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::from(10_u64),
    };
    reward_record(
        LaneId::new(12),
        1,
        reward_asset.clone(),
        Quantity::from(10_u64),
        vec![share],
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    ClaimPublicLaneRewards {
        lane_id: LaneId::new(12),
        account: validator.clone(),
        upto_epoch: Some(1),
    }
    .execute(&validator, &mut stx)
    .unwrap();

    stx.apply();
    state_block.commit().unwrap();

    let view = state.view();
    let claimed = view
        .world
        .public_lane_reward_claims()
        .get(&(LaneId::new(12), validator.clone(), reward_asset.clone()))
        .copied()
        .expect("claim marker");
    assert_eq!(claimed, 1);
}

#[test]
fn slash_rejects_above_max_ratio() {
    let mut state = setup_state();
    state.nexus.get_mut().staking.max_slash_bps = 1_000; // 10%
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(5), &validator)
        .execute(&validator, &mut stx)
        .unwrap();

    let res = validator_slash(
        LaneId::new(5),
        &validator,
        Hash::new("slash"),
        Quantity::from(200_u64),
        "double_sign",
    )
    .execute(&ALICE_ID, &mut stx);

    assert!(res.is_err(), "expected slash ratio guard to reject");
}

#[test]
fn slash_ratio_arithmetic_accepts_representable_results_at_512_bit_boundary() {
    let maximum: Quantity = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047"
            .parse()
            .expect("signed maximum quantity");

    assert!(slash_within_limit(&maximum, &maximum, 10_000).expect("exact comparison"));
    assert!(!slash_within_limit(&maximum, &maximum, 9_999).expect("exact comparison"));

    let capped = max_slash_amount(&maximum, 9_999)
        .expect("wide product is divided before the final domain check");
    assert!(capped < maximum);
    assert!(slash_within_limit(&capped, &maximum, 9_999).expect("capped amount is legal"));
}

#[test]
fn record_rewards_rejects_underfunded_sink() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (_sink, validator, reward_asset, _) =
        configure_reward_fixture(&mut stx, LaneId::new(11), 50);

    let share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::from(100_u64),
    };
    let res = reward_record(
        LaneId::new(7),
        1,
        reward_asset,
        Quantity::from(100_u64),
        vec![share],
    )
    .execute(&ALICE_ID, &mut stx);

    assert!(
        res.is_err(),
        "expected underfunded reward record to be rejected"
    );
}

#[test]
fn record_rewards_rejects_stale_epoch() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (_sink, validator, reward_asset, _) =
        configure_reward_fixture(&mut stx, LaneId::new(8), 500);

    let share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::from(100_u64),
    };
    reward_record(
        LaneId::new(8),
        2,
        reward_asset.clone(),
        Quantity::from(100_u64),
        vec![share.clone()],
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("initial record");

    let stale_record = reward_record(
        LaneId::new(8),
        1,
        reward_asset,
        Quantity::from(100_u64),
        vec![share],
    )
    .execute(&ALICE_ID, &mut stx);

    assert!(stale_record.is_err(), "expected stale epoch rejection");
}

#[test]
fn record_rewards_rejects_zero_share_amounts() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (_sink, validator, reward_asset, _) =
        configure_reward_fixture(&mut stx, LaneId::new(0), 100);

    let share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::zero(),
    };
    let res = reward_record(
        LaneId::new(10),
        1,
        reward_asset,
        Quantity::from(50_u64),
        vec![share],
    )
    .execute(&ALICE_ID, &mut stx);

    assert!(res.is_err(), "expected zero-share reward to be rejected");
}

#[test]
fn cancel_consensus_evidence_penalty_marks_record() {
    let state = setup_state();
    let evidence = Evidence {
        kind: EvidenceKind::InvalidProposal,
        payload: EvidencePayload::InvalidProposal {
            proposal: Proposal {
                header: ConsensusBlockHeader {
                    parent_hash: HashOf::from_untyped_unchecked(Hash::prehashed([0xAA; 32])),
                    tx_root: Hash::prehashed([0xBB; 32]),
                    state_root: Hash::prehashed([0xCC; 32]),
                    proposer: 0,
                    height: 1,
                    view: 0,
                    epoch: 0,
                    highest_qc: QcRef {
                        height: 0,
                        view: 0,
                        epoch: 0,
                        subject_block_hash: HashOf::from_untyped_unchecked(Hash::prehashed(
                            [0xDD; 32],
                        )),
                        phase: CertPhase::Prepare,
                    },
                },
                payload_hash: Hash::prehashed([0xEE; 32]),
            },
            reason: "governance-cancel".to_string(),
        },
    };
    let record = EvidenceRecord {
        evidence: evidence.clone(),
        recorded_at_height: 1,
        recorded_at_view: 0,
        recorded_at_ms: 0,
        penalty_applied: false,
        penalty_cancelled: false,
        penalty_cancelled_at_height: None,
        penalty_applied_at_height: None,
        consensus_admitted_at_height: None,
    };
    let key = evidence_key(&record.evidence);
    {
        let mut block = state.world.consensus_evidence.block();
        block.insert(key.clone(), record);
        block.commit();
    }

    let block = new_block_with_height(2);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    CancelConsensusEvidencePenalty { evidence }
        .execute(&ALICE_ID, &mut stx)
        .expect("cancel evidence penalty");
    stx.apply();
    state_block.commit().unwrap();

    let view = state.world.consensus_evidence.view();
    let updated = view.get(&key).expect("evidence record");
    assert!(updated.penalty_cancelled);
    assert!(!updated.penalty_applied);
    assert_eq!(updated.penalty_cancelled_at_height, Some(2));
}
