// L3 component controls use admitted DATA generation fixtures, not forged cryptographic
// authority. The existing native monetary-plan and lifecycle helpers remain unchanged.
// Meet the global self-bond floor so admission reaches the SCCP custody checks.
const SCCP_FIXTURE_BOND: u64 = 1_000;

fn fixture_sccp_liability_generation(
    stx: &mut StateTransaction<'_, '_>,
    record: &PublicLaneValidatorRecord,
) {
    let number = if record.activation_height == 1 { 1 } else { 7 };
    fixture_sccp_liability_generation_at(stx, record, number, record.activation_height);
}

fn fixture_sccp_liability_generation_at(
    stx: &mut StateTransaction<'_, '_>,
    record: &PublicLaneValidatorRecord,
    number: u64,
    start: u64,
) {
    use crate::smartcontracts::isi::sccp::{
        committee_storage::CommitteeFixtureStorage as _, test_support::sample_generation_at,
    };
    use iroha_data_model::sccp::generation::SccpGenerationMemberV1;
    let mut generation = sample_generation_at(number, start);
    generation.members[0] = Some(SccpGenerationMemberV1 {
        lane_id: record.lane_id,
        validator: record.validator.clone(),
        activation_height: record.activation_height,
    });
    assert!(generation.is_well_formed());
    stx.world
        .sccp_committee_generations
        .insert(number, generation);
    *stx.world.sccp_committee_current.get_mut() = number;
}

fn fixture_lane_liability(
    binding: iroha_data_model::sumeragi_lanes::SumeragiLaneStakeBinding,
    created_at: u64,
) -> iroha_data_model::sumeragi_lanes::SumeragiLaneCustody {
    use iroha_data_model::sumeragi_lanes::{SumeragiLaneCustody, SumeragiLaneSignerCustody};
    SumeragiLaneCustody {
        lane: LaneId::new(7),
        incarnation: [1; 32],
        instance: [2; 32],
        created_at,
        merged: Default::default(),
        signer_count: 4,
        signers: vec![SumeragiLaneSignerCustody { signer: 1, binding }]
            .try_into()
            .unwrap(),
        evidence_horizon: 7,
        slashing_delay: 3,
        retired_at: None,
    }
}

#[test]
fn deposit_at_capacity_preserves_original_generation_and_native_exposure() {
    use iroha_data_model::sumeragi_lanes::SumeragiLaneStakeBinding;

    let validator = stake_index_demand_account(64);
    let cap = u64::try_from(PublicLaneStakeShare::MAX_LOTS).unwrap();
    let through = cap - 1;
    let record = PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator.clone(),
        total_stake: cap.into(),
        self_stake: cap.into(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    for (mature, cuts, lane_cut, merge) in [
        (through, &[17][..], None, Some(18..=through)),
        (through, &[through - 1], None, Some(1..=through - 1)),
        (through, &[through], None, Some(1..=through)),
        // The newest start stands alone. Earlier lane and SCCP assignments
        // constrain how far the preceding run may extend.
        (
            through,
            &[5, 30, through - 1],
            Some(40),
            Some(41..=through - 1),
        ),
        // A duplicate cut protects one gap. A distinct cut closes the last gap.
        (4, &[1, 3], Some(3), Some(2..=3)),
        (4, &[1, 3], Some(2), None),
        (1, &[], None, None),
    ] {
        let mut policy = staking_fixture_npos_policy(cap);
        policy.evidence_horizon_blocks = cap - mature;
        let height = mature + 1 + policy.evidence_horizon_blocks() + policy.slashing_delay_blocks();
        let escrow = AssetId::new(policy.xor_asset_definition_id.clone(), validator.clone());
        let state = original_npos_staking_state(policy);
        let mut block = state.block(block_header_with_height(cap));
        let mut tx = block.transaction_for_callback_testing();
        for &cut in cuts {
            fixture_sccp_liability_generation_at(&mut tx, &record, cut, cut);
        }
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();

        let mut block = state.block(block_header_with_height(height));
        let mut tx = block.transaction_for_callback_testing();
        if let Some(cut) = lane_cut {
            let binding = SumeragiLaneStakeBinding::from_record(&record, &escrow).unwrap();
            tx.world
                .sumeragi_lanes
                .get_mut()
                .custody
                .push(fixture_lane_liability(binding, cut));
        }
        let (_, mut share) = stake_index_demand_row(LaneId::SINGLE, &validator, &validator);
        share.bonded = cap.into();
        share.lots = (1..=cap).map(|n| (n, Quantity::one())).collect();
        let before = share.clone();
        let result = delegation::deposit(&mut tx, &record, &mut share, &Quantity::one());
        let Some(merge) = merge else {
            assert!(
                matches!(result, Err(Error::InvariantViolation(message)) if message.contains("lot capacity"))
            );
            assert_eq!(share, before);
            continue;
        };
        result.unwrap();
        share.bonded = (cap + 1).into();
        share.validate_lots().unwrap();
        for cut in cuts
            .iter()
            .copied()
            .chain(lane_cut)
            .chain(mature + 1..=height)
        {
            assert_eq!(
                share_exposure(&share, Some(cut)).unwrap(),
                share_exposure(&before, Some(cut)).unwrap(),
                "liability changed at cut {cut}"
            );
        }
        assert_eq!(
            share.lots[merge.end()],
            Quantity::from(merge.end() - merge.start() + 1)
        );
        assert_eq!(
            share.lots.range(mature + 1..=cap).count(),
            usize::try_from(cap - mature).unwrap()
        );
        assert_eq!(share.lots[&(height + 1)], Quantity::one());
    }
}

#[test]
fn sccp_liable_unbond_keeps_exact_pending_request_and_both_balances() {
    let state = original_npos_staking_state(staking_fixture_npos_policy(4));
    let block = new_block_with_height_and_time(2, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    let (validator, _, escrow, asset_definition) = prepare_accounts(&mut stx);
    set_test_npos_penalty_windows(&mut stx, 1, 1);
    let lane_id = LaneId::SINGLE;
    // A signed candidate may fund a future tenure without joining the current
    // topology. The default one-block key lead fits before the H4 boundary.
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let candidate = signed_candidate(&stx, &validator, &peer_key, SCCP_FIXTURE_BOND, lane_id);
    assert_eq!(candidate.activation_height, 9);
    candidate.execute(&validator, &mut stx).unwrap();
    stx.apply();
    state_block.commit_world_overlay_for_testing().unwrap();

    // The boundary schedules withdrawal after the admitted future tenure starts,
    // so the retained SCCP generation lies inside this request's liability range.
    let block = new_block_with_height_and_time(4, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();

    set_fixture_xor_identity(&mut stx, &asset_definition);

    let request_id = Hash::new("sccp-held-unbond");
    SchedulePublicLaneUnbond {
        lane_id,
        validator: validator.clone(),
        staker: validator.clone(),
        request_id,
        amount: Quantity::from(SCCP_FIXTURE_BOND),
        release_at_ms: stx.block_unix_timestamp_ms(),
    }
    .execute(&validator, &mut stx)
    .unwrap();
    ExitPublicLaneValidator {
        lane_id,
        validator: validator.clone(),
        release_at_ms: stx.block_unix_timestamp_ms(),
    }
    .execute(&validator, &mut stx)
    .unwrap();
    let record = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()))
        .unwrap()
        .clone();
    fixture_sccp_liability_generation(&mut stx, &record);
    let request = &stx
        .world
        .public_lane_stake_shares
        .get(&stake_key(lane_id, &validator, &validator))
        .unwrap()
        .pending_unbonds[&request_id];
    assert!(request.slashable_through_height >= record.activation_height);
    let release_height = request.liability_release_height;
    stx.apply();
    state_block.commit_world_overlay_for_testing().unwrap();

    let block = new_block_with_height_and_time(release_height, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();

    set_fixture_xor_identity(&mut stx, &asset_definition);

    finalize_validator_lifecycle(&mut stx).unwrap();
    let key = stake_key(lane_id, &validator, &validator);
    let share_before = stx
        .world
        .public_lane_stake_shares
        .get(&key)
        .unwrap()
        .clone();
    let validator_before = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()))
        .unwrap()
        .clone();
    assert!(!has_global_committee_obligation(&stx, &validator_before));
    assert!(
        stx.block_height() >= share_before.pending_unbonds[&request_id].liability_release_height
    );
    let source = AssetId::new(asset_definition.clone(), escrow);
    let destination = AssetId::new(asset_definition, validator.clone());
    let source_before = stx.world.assets.get(&source).unwrap().clone();
    let destination_before = stx.world.assets.get(&destination).unwrap().clone();
    let instruction = FinalizePublicLaneUnbond {
        monetary_plan: fixture_unbond_plan(&stx, lane_id, &validator, &validator, request_id),
        lane_id,
        validator: validator.clone(),
        staker: validator.clone(),
        request_id,
    };
    // The caller builds the keys and may already hold the decoded policy; the preflight
    // itself must not copy any graph before the original L3 refusal.
    let retention_policy = std::cell::OnceCell::from(stx.world.sumeragi_npos_parameters().unwrap());
    let validator_key = (lane_id, validator.clone());
    let allocations = crate::test_allocations::allocations_during(|| {
        let preflight =
            original_unbond_liability(&stx, &instruction, &validator_key, &key, &retention_policy)
                .unwrap();
        assert_eq!(
            preflight.activation_height,
            validator_before.activation_height
        );
        let pending = &share_before.pending_unbonds[&request_id];
        assert_eq!(
            preflight.slashable_through_height,
            pending.slashable_through_height
        );
        assert_eq!(
            preflight.liability_release_height,
            pending.liability_release_height
        );
        assert_eq!(preflight.release_at_ms, pending.release_at_ms);
        assert_eq!(
            preflight.release.unwrap(),
            Some(super::super::sccp::liability::ReleaseBlocker::LiabilityActive),
            "SC15 must retain an unbond while its original SCCP generation is liable"
        );
    });
    assert_eq!(
        allocations, 0,
        "HC903 L3 caller must inspect original unbond graphs without copying before refusal"
    );
    let result = instruction.execute(&validator, &mut stx);
    assert!(
        matches!(&result, Err(Error::InvariantViolation(message)) if message.starts_with("SccpLiabilityActive:")),
        "SC15 must retain an unbond while its original SCCP generation is liable"
    );
    assert_eq!(
        stx.world.public_lane_stake_shares.get(&key),
        Some(&share_before)
    );
    assert_eq!(
        stx.world.public_lane_validators.get(&(lane_id, validator)),
        Some(&validator_before)
    );
    assert_eq!(stx.world.assets.get(&source), Some(&source_before));
    assert_eq!(
        stx.world.assets.get(&destination),
        Some(&destination_before)
    );
    assert!(
        stx.require_storage_admission().is_ok(),
        "a protocol hold is not a local resource refusal"
    );
}

/// The rejection order is part of the certified result: a withdrawal naming a validator
/// that never had custody fails on retained custody before any validator, committee, stake
/// or L3 check, exactly as before the borrowed L3 preflight existed.
#[test]
fn unbond_of_never_registered_validator_keeps_the_retained_custody_rejection_first() {
    let state = original_npos_staking_state(staking_fixture_npos_policy(4));
    let block = new_block_with_height_and_time(2, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    let (validator, _, _, asset_definition) = prepare_accounts(&mut stx);
    set_test_npos_penalty_windows(&mut stx, 1, 1);
    let lane_id = LaneId::SINGLE;
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    signed_candidate(&stx, &validator, &peer_key, SCCP_FIXTURE_BOND, lane_id)
        .execute(&validator, &mut stx)
        .unwrap();
    stx.apply();
    state_block.commit_world_overlay_for_testing().unwrap();

    let block = new_block_with_height_and_time(4, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();

    set_fixture_xor_identity(&mut stx, &asset_definition);

    let request_id = Hash::new("never-registered-validator-unbond");
    SchedulePublicLaneUnbond {
        lane_id,
        validator: validator.clone(),
        staker: validator.clone(),
        request_id,
        amount: Quantity::from(SCCP_FIXTURE_BOND),
        release_at_ms: stx.block_unix_timestamp_ms(),
    }
    .execute(&validator, &mut stx)
    .unwrap();
    // A structurally valid plan of the signer's own withdrawal; it is never reached.
    let monetary_plan = fixture_unbond_plan(&stx, lane_id, &validator, &validator, request_id);
    let stranger = AccountId::new(iroha_crypto::KeyPair::random().public_key().clone());
    assert!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, stranger.clone()))
            .is_none()
    );
    assert!(
        stx.world
            .public_lane_stake_custody
            .get(&(lane_id, stranger.clone()))
            .is_none()
    );
    let result = FinalizePublicLaneUnbond {
        monetary_plan,
        lane_id,
        validator: stranger,
        staker: validator.clone(),
        request_id,
    }
    .execute(&validator, &mut stx);
    assert!(
        matches!(
            &result,
            Err(Error::InvariantViolation(message))
                if &message[..] == "validator has no retained positive stake custody"
        ),
        "retained custody is rejected before the validator record: {result:?}"
    );
}

#[test]
fn sccp_liable_zero_custody_registration_survives_pruning_and_replacement() {
    let state = original_npos_staking_state(staking_fixture_npos_policy(3));
    let block = new_block_with_height_and_time(2, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    let (validator, _, _, asset_definition) = prepare_accounts(&mut stx);
    let lane_id = LaneId::SINGLE;
    let record = PublicLaneValidatorRecord {
        lane_id,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator.clone(),
        total_stake: Quantity::zero(),
        self_stake: Quantity::zero(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Exited,
        activation_height: 1,
        election_exit_height: Some(2),
        deactivation_height: Some(2),
    };
    fixture_sccp_liability_generation(&mut stx, &record);
    stx.world
        .public_lane_validators
        .insert((lane_id, validator.clone()), record.clone());
    stx.apply();
    state_block.commit_world_overlay_for_testing().unwrap();

    let block = new_block_with_height_and_time(3, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();

    set_fixture_xor_identity(&mut stx, &asset_definition);

    prune_zero_custody_exited_validators(&mut stx).unwrap();
    assert_eq!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, validator.clone())),
        Some(&record)
    );
    let asset = AssetId::new(asset_definition, validator.clone());
    let balance = stx.world.assets.get(&asset).unwrap().clone();
    let peer_key = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let candidate = signed_candidate(&stx, &validator, &peer_key, SCCP_FIXTURE_BOND, lane_id);
    assert_eq!(candidate.activation_height, 10);
    let error = candidate.execute(&validator, &mut stx).unwrap_err();
    assert!(
        matches!(&error, Error::InvariantViolation(message) if message.starts_with("SccpLiabilityActive:")),
        "unexpected withdrawal or replacement refusal: {error}"
    );
    assert_eq!(
        stx.world.public_lane_validators.get(&(lane_id, validator)),
        Some(&record)
    );
    assert_eq!(stx.world.assets.get(&asset), Some(&balance));
    assert!(stx.require_storage_admission().is_ok());
}

#[test]
fn sccp_liability_does_not_refuse_exit_or_change_the_captured_registration() {
    let state = original_npos_staking_state(staking_fixture_npos_policy(3));
    let block = new_block_with_height_and_time(2, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::SINGLE;
    let record = PublicLaneValidatorRecord {
        lane_id,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator.clone(),
        total_stake: Quantity::zero(),
        self_stake: Quantity::zero(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    fixture_sccp_liability_generation(&mut stx, &record);
    stx.world
        .public_lane_validators
        .insert((lane_id, validator.clone()), record.clone());
    stx.apply();
    state_block.commit_world_overlay_for_testing().unwrap();

    let block = new_block_with_height_and_time(3, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    assert_eq!(
        sccp_liability_release(&stx, &record, None).unwrap(),
        Some(crate::smartcontracts::isi::sccp::liability::ReleaseBlocker::LiabilityActive)
    );
    let replacement = iroha_data_model::account::AccountController::Single(
        checked_keypair().public_key().clone(),
    );
    let next_account = replacement
        .account_id()
        .expect("valid replacement controller");
    assert_ne!(next_account, validator);
    let refusal = crate::smartcontracts::isi::multisig::replace_account_controller(
        &validator,
        &mut stx,
        &validator,
        replacement,
        false,
    )
    .expect_err("SCCP still identifies the original validator");
    assert!(
        matches!(refusal, Error::InvariantViolation(message) if message.starts_with("SccpLiabilityActive:"))
    );
    assert!(stx.world.accounts.get(&next_account).is_none());
    assert!(stx.world.accounts.get(&validator).is_some());
    assert_eq!(
        stx.world
            .public_lane_validators
            .get(&(lane_id, validator.clone())),
        Some(&record)
    );
    ExitPublicLaneValidator {
        lane_id,
        validator: validator.clone(),
        release_at_ms: 0,
    }
    .execute(&validator, &mut stx)
    .unwrap();
    let exited = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator))
        .unwrap();
    assert!(matches!(
        exited.status,
        PublicLaneValidatorStatus::Exiting(_)
    ));
    assert_eq!(exited.activation_height, record.activation_height);
    assert_eq!(exited.peer_id, record.peer_id);
    assert_eq!(exited.total_stake, Quantity::zero());
    assert!(stx.require_storage_admission().is_ok());
}

#[test]
fn controller_replacement_preserves_live_lane_validator_and_pinned_escrow() {
    use iroha_data_model::sumeragi_lanes::SumeragiLaneStakeBinding;
    let state = setup_state();
    let mut block = state.block(block_header_with_height(3));
    let mut stx = block.transaction_for_callback_testing();
    let (operator, nominator, escrow, asset) = prepare_accounts(&mut stx);
    let key = (LaneId::new(42), operator.clone());
    insert_validator_record_for_key(
        &mut stx,
        key.0,
        key.0,
        &operator,
        PublicLaneValidatorStatus::Active,
        Quantity::one(),
    );
    let custody = (AssetId::new(asset, escrow.clone()), Quantity::one());
    let binding = SumeragiLaneStakeBinding::from_record(
        stx.world.public_lane_validators.get(&key).unwrap(),
        &custody.0,
    )
    .unwrap();
    stx.world
        .public_lane_stake_custody
        .insert(key.clone(), custody.clone());
    stx.world
        .sumeragi_lanes
        .get_mut()
        .custody
        .push(fixture_lane_liability(binding, 1));
    for account in [&operator, &escrow] {
        let refusal = ensure_rekey_preserves_liability(&mut stx, account).unwrap_err();
        assert!(
            matches!(refusal, Error::InvariantViolation(message) if message.contains("retained lane staking custody"))
        );
    }
    ensure_rekey_preserves_liability(&mut stx, &nominator).unwrap();
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&key),
        Some(&custody)
    );
    stx.world.sumeragi_lanes.get_mut().custody.clear();
    ensure_rekey_preserves_liability(&mut stx, &operator).unwrap();
    ensure_rekey_preserves_liability(&mut stx, &escrow).unwrap();
}

#[test]
fn sccp_release_resource_refusal_is_original_and_sticky_after_inner_error() {
    use crate::state::{StateStorageAdmissionError, sccp_forgery_custody::ForgeryStorageError};
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    let pool = iroha_allocation::AllocationBudget::new(1);
    let occupied = pool.try_reserve_bytes(1).unwrap();
    let refusal = pool.try_reserve_bytes(1).unwrap_err();
    let source =
        ForgeryStorageError::Storage(mv::storage::AdmittedStorageError::Allocation(refusal));
    let expected = StateStorageAdmissionError::SccpForgery(source.clone());
    retain_sccp_release_result(&mut stx, Err(source)).unwrap_err();
    assert_eq!(stx.require_storage_admission(), Err(expected.clone()));
    retain_sccp_release_result(&mut stx, Ok(None)).unwrap();
    assert_eq!(stx.require_storage_admission(), Err(expected.clone()));
    stx.apply();
    drop(occupied);
    assert_eq!(state_block.require_storage_admission(), Err(expected));
    assert!(state_block.commit_world_overlay_for_testing().is_err());
}
