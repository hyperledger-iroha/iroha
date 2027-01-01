// Original parameter-cut controls for the actual registration minimum consumer.

fn committed_staking_fixture_policy() -> iroha_data_model::block::consensus::PublicLaneStakingPolicy
{
    iroha_data_model::block::consensus::PublicLaneStakingPolicy {
        min_validator_stake: 1_u64.into(),
        max_stake_shares_per_validator: nonzero!(256_u32),
        max_pending_unbonds_per_share: nonzero!(8_u32),
        unbonding_delay_ms: 0,
        max_slash_bps: 10_000,
        stake_asset_id: SumeragiNposParameters::default().xor_asset_definition_id,
        stake_escrow_account_id: iroha_test_samples::BOB_ID.clone(),
        slash_sink_account_id: iroha_test_samples::BOB_ID.clone(),
    }
}

#[test]
fn global_registration_requires_the_signed_self_bond_before_taking_capacity() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(1));
    let mut transaction = block.transaction_for_callback_testing();
    let (validator, _, escrow, asset) = prepare_accounts(&mut transaction);
    let lane = LaneId::SINGLE;
    let source = AssetId::new(asset.clone(), validator.clone());
    let destination = AssetId::new(asset, escrow);
    let before = transaction.world.assets.get(&source).cloned();
    let held = transaction.world.assets.get(&destination).cloned();
    let amount = Quantity::from(999_u64);
    let err = RegisterPublicLaneValidator::new(
        lane,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        amount.clone(),
        Metadata::default(),
        fixture_registration_plan(&transaction, lane, &validator, amount),
    )
    .execute(&validator, &mut transaction)
    .unwrap_err();
    assert!(err.to_string().contains("below committed minimum"));
    assert_eq!(transaction.world.assets.get(&source), before.as_ref());
    assert_eq!(transaction.world.assets.get(&destination), held.as_ref());
    assert!(
        transaction
            .world
            .public_lane_validators
            .get(&(lane, validator))
            .is_none()
    );
    let minimum = Quantity::from(1_000_u64);
    assert!(ensure_registration_minimum(&minimum, &Quantity::one(), Some(&minimum)).is_ok());
    assert!(
        ensure_registration_minimum(&Quantity::one(), &minimum, Some(&Quantity::one())).is_err()
    );
}

#[test]
fn registration_uses_explicit_original_committed_minimum() {
    let state = setup_state();
    let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
        .expect("funded parameter fixture block");
    let mut policy = committed_staking_fixture_policy();
    policy.min_validator_stake = 1_000_u64.into();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        Parameter::Custom(policy.into_custom_parameter().unwrap()),
        state.world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    let mut block = state.block(block_header_with_height(1));
    let mut transaction = block.transaction_for_callback_testing();
    let (validator, _, _, _) = prepare_accounts(&mut transaction);
    RegisterPublicLaneValidator {
        monetary_plan: fixture_registration_plan(
            &transaction,
            LaneId::new(3),
            &validator,
            Quantity::from(1_000_u64),
        ),
        lane_id: LaneId::new(3),
        peer_id: validator_peer_id(&validator),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut transaction)
    .expect("the explicit committed minimum controls registration");
    assert!(
        transaction
            .world
            .public_lane_validators
            .get(&(LaneId::new(3), validator))
            .is_some()
    );
}

#[test]
fn staking_monetary_reader_keeps_original_cut_across_applied_and_aborted_updates() {
    let state = setup_state();
    let original = committed_staking_fixture_policy();
    let mut successor = original.clone();
    successor.min_validator_stake = 2_000_u64.into();
    let successor_parameter = Parameter::Custom(successor.clone().into_custom_parameter().unwrap());
    let mut block = state.block(block_header_with_height(2));
    {
        let mut transaction = block.transaction_for_callback_testing();
        transaction
            .world
            .set_parameter_for_testing(successor_parameter.clone())
            .unwrap();
        assert_eq!(transaction.staking_monetary_policy().unwrap(), &original);
        assert_eq!(
            transaction
                .world
                .parameters
                .get()
                .require_staking_policy()
                .unwrap(),
            &successor
        );
        // Aborting preserves the original, including its canonical source value.
    }
    {
        let mut transaction = block.transaction_for_callback_testing();
        assert_eq!(
            transaction
                .world
                .parameters
                .get()
                .require_staking_policy()
                .unwrap(),
            &original
        );
        transaction
            .world
            .set_parameter_for_testing(successor_parameter)
            .unwrap();
        transaction.apply();
    }
    {
        let transaction = block.transaction_for_callback_testing();
        let pointer: *const iroha_data_model::block::consensus::PublicLaneStakingPolicy =
            transaction.staking_monetary_policy().unwrap();
        norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), || {
            assert_eq!(transaction.staking_monetary_policy().unwrap(), &original);
            assert!(core::ptr::eq(
                transaction.staking_monetary_policy().unwrap(),
                pointer
            ));
        });
        assert_eq!(
            transaction
                .world
                .parameters
                .get()
                .require_staking_policy()
                .unwrap(),
            &successor
        );
    }
    // Commit only the component World overlay. This is not block publication
    // or evidence for full signed execution/replay.
    block.commit_world_overlay_for_testing().unwrap();
    let mut next = state.block(block_header_with_height(3));
    let transaction = next.transaction_for_callback_testing();
    assert_eq!(transaction.staking_monetary_policy().unwrap(), &successor);
}

#[test]
fn staking_monetary_reader_cannot_initialize_from_transaction_or_local_defaults() {
    let state = State::new_with_nexus_for_testing(
        World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []),
        iroha_config::parameters::actual::Nexus::default(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(block_header_with_height(2));
    {
        let mut transaction = block.transaction_for_callback_testing();
        assert!(matches!(
            transaction.staking_monetary_policy(),
            Err(iroha_data_model::block::consensus::PublicLaneStakingPolicyError::MissingParameter)
        ));
        transaction
            .world
            .set_parameter_for_testing(Parameter::Custom(
                committed_staking_fixture_policy()
                    .into_custom_parameter()
                    .unwrap(),
            ))
            .unwrap();
        assert!(matches!(
            transaction.staking_monetary_policy(),
            Err(iroha_data_model::block::consensus::PublicLaneStakingPolicyError::MissingParameter)
        ));
        transaction.apply();
    }
    let transaction = block.transaction_for_callback_testing();
    assert!(matches!(
        transaction.staking_monetary_policy(),
        Err(iroha_data_model::block::consensus::PublicLaneStakingPolicyError::MissingParameter)
    ));
}

#[test]
fn pending_monetary_policy_cannot_change_registration_bond_unbond_or_slash() {
    let mut original = committed_staking_fixture_policy();
    original.slash_sink_account_id = ALICE_ID.clone();
    let state = setup_state_with_staking_policy(original.clone());
    let mut block = state.block(block_header_with_height(2));
    let mut transaction = block.transaction_for_callback_testing();
    let (validator, delegator, escrow, definition) = prepare_accounts(&mut transaction);
    let lane = LaneId::new(42);
    let mut pending = original.clone();
    pending.min_validator_stake = 100_000_u64.into();
    pending.max_stake_shares_per_validator = nonzero!(1_u32);
    pending.max_pending_unbonds_per_share = nonzero!(1_u32);
    pending.unbonding_delay_ms = u64::MAX;
    pending.max_slash_bps = 0;
    pending.stake_escrow_account_id = delegator.clone();
    pending.slash_sink_account_id = delegator.clone();
    transaction
        .world
        .set_parameter_for_testing(Parameter::Custom(
            pending.clone().into_custom_parameter().unwrap(),
        ))
        .unwrap();
    assert_eq!(
        transaction
            .world
            .parameters
            .get()
            .require_staking_policy()
            .unwrap(),
        &pending
    );
    assert_eq!(transaction.staking_monetary_policy().unwrap(), &original);

    RegisterPublicLaneValidator::new(
        lane,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        Quantity::from(1_000_u64),
        delegation_fixture_terms(),
        fixture_registration_plan(&transaction, lane, &validator, Quantity::from(1_000_u64)),
    )
    .execute(&validator, &mut transaction)
    .expect("original minimum and custody admit registration");
    BondPublicLaneStake {
        monetary_plan: fixture_bond_plan(
            &transaction,
            lane,
            &validator,
            &delegator,
            Quantity::from(50_u64),
        ),
        lane_id: lane,
        validator: validator.clone(),
        staker: delegator.clone(),
        amount: Quantity::from(50_u64),
        metadata: delegation_fixture_terms(),
    }
    .execute(&delegator, &mut transaction)
    .expect("original share cap admits the second share");
    for label in ["original-policy-unbond-1", "original-policy-unbond-2"] {
        SchedulePublicLaneUnbond {
            lane_id: lane,
            validator: validator.clone(),
            staker: validator.clone(),
            request_id: Hash::new(label),
            amount: Quantity::from(100_u64),
            release_at_ms: transaction.block_unix_timestamp_ms(),
        }
        .execute(&validator, &mut transaction)
        .expect("original delay and pending cap admit both requests");
    }
    let source = AssetId::new(definition.clone(), escrow);
    let destination = AssetId::new(definition.clone(), ALICE_ID.clone());
    assert!(
        is_retained_staking_slash_movement(&transaction, lane, &validator, &source, &destination)
            .unwrap()
    );
    assert!(
        !is_retained_staking_slash_movement(
            &transaction,
            lane,
            &validator,
            &source,
            &AssetId::new(definition.clone(), delegator.clone())
        )
        .unwrap()
    );
    apply_slash_to_validator_without_observability(
        &mut transaction,
        lane,
        &validator,
        Hash::new("original-policy-slash"),
        &Quantity::from(100_u64),
    )
    .expect("original slash ratio and receiver govern the transfer");
    assert_eq!(
        transaction.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(950_u64)
    );
    assert_eq!(
        transaction.world.assets.get(&destination).unwrap().as_ref(),
        &Quantity::from(100_u64)
    );
    assert_eq!(
        transaction
            .world
            .assets
            .get(&AssetId::new(definition, delegator))
            .unwrap()
            .as_ref(),
        &Quantity::from(9_950_u64)
    );
    assert_eq!(
        transaction
            .world
            .public_lane_stake_shares
            .get(&stake_key(lane, &validator, &validator))
            .unwrap()
            .pending_unbonds
            .len(),
        2
    );
}

fn set_staking_limits(tx: &mut StateTransaction<'_, '_>, shares: u32, pending: u32) {
    let mut policy = tx.staking_monetary_policy().unwrap().clone();
    policy.max_stake_shares_per_validator = shares.try_into().unwrap();
    policy.max_pending_unbonds_per_share = pending.try_into().unwrap();
    iroha_data_model::isi::SetParameter::new(Parameter::Custom(
        policy.into_custom_parameter().unwrap(),
    ))
    .execute(&ALICE_ID, tx)
    .unwrap();
}

fn staking_successor_result(
    tx: &StateTransaction<'_, '_>,
) -> Result<(), crate::resource_coherence::PolicyCoherenceError> {
    crate::resource_coherence::validate_invocation_policy(&tx.world, tx.block_height()).map_err(
        |error| match error {
            Attempt::Rejected(reason) => reason,
            Attempt::Deferred(cause) => panic!("unexpected local refusal: {cause}"),
        },
    )
}

#[test]
fn staking_successor_share_cap_rejects_overbooked_positions() {
    use crate::resource_coherence::PolicyCoherenceError::StakeShareCapacity;

    let (chain, _, escrow) =
        signed_incumbent_with_limits(delegation_fixture_terms(), 0, nonzero!(3_u32));
    let state = chain.state();
    let mut block = state.block(original_staking_header(state));
    let owner = escrow.account();
    let source = AssetId::new(escrow.definition().clone(), ALICE_ID.clone());
    let mut tx = block.transaction_for_callback_testing();
    Mint::asset_quantity(4_u64, source.clone())
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    let bond = BondPublicLaneStake {
        lane_id: LaneId::SINGLE,
        validator: owner.clone(),
        staker: ALICE_ID.clone(),
        amount: Quantity::one(),
        monetary_plan: prepare_bond_at_cut(&tx, owner, &ALICE_ID, Quantity::one()).unwrap(),
        metadata: delegation_fixture_terms(),
    };
    tx.apply();

    // Either instruction order uses the signed parent for admission. The final
    // overlay must still fit the policy used by the next penalty snapshot.
    for policy_first in [true, false] {
        let mut tx = block.transaction_for_callback_testing();
        if policy_first {
            set_staking_limits(&mut tx, 1, 8);
        }
        bond.clone().execute(&ALICE_ID, &mut tx).unwrap();
        if !policy_first {
            set_staking_limits(&mut tx, 1, 8);
        }
        assert_eq!(
            staking_successor_result(&tx),
            Err(StakeShareCapacity),
            "lowering the share limit must reject the overbooked final overlay"
        );
    }
    let mut tx = block.transaction_for_callback_testing();
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(4_u64)
    );
    assert_eq!(
        tx.world.parameters.get().staking_policy(),
        Some(tx.staking_monetary_policy().unwrap())
    );
    set_staking_limits(&mut tx, 1, 8);
    staking_successor_result(&tx).unwrap();
    tx.apply();

    // A policy-only sibling can fill the limit before the bond arrives.
    let mut tx = block.transaction_for_callback_testing();
    bond.clone().execute(&ALICE_ID, &mut tx).unwrap();
    assert_eq!(staking_successor_result(&tx), Err(StakeShareCapacity));
    drop(tx);
    let mut tx = block.transaction_for_callback_testing();
    set_staking_limits(&mut tx, 2, 8);
    bond.execute(&ALICE_ID, &mut tx).unwrap();
    staking_successor_result(&tx).unwrap();
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(3_u64)
    );
    tx.apply();
    crate::resource_coherence::validate_block_policy(&block.world, 2).unwrap();

    // Losing the operator's principal cannot turn its reserved slot into
    // another nomination slot when the successor policy takes effect.
    let mut tx = block.transaction_for_callback_testing();
    tx.world
        .public_lane_stake_shares
        .remove(stake_key(LaneId::SINGLE, owner, owner))
        .unwrap();
    set_staking_limits(&mut tx, 1, 8);
    assert_eq!(staking_successor_result(&tx), Err(StakeShareCapacity));
}

#[test]
fn staking_successor_pending_cap_rejects_excess_withdrawals() {
    use crate::resource_coherence::PolicyCoherenceError::PendingUnbondCapacity;

    let (chain, _, escrow) = signed_incumbent_custody(Metadata::default());
    let state = chain.state();
    let owner = escrow.account();
    let mut block = state.block(original_staking_header(state));
    let schedule = |tx: &mut StateTransaction<'_, '_>, id: &str| {
        SchedulePublicLaneUnbond {
            lane_id: LaneId::SINGLE,
            validator: owner.clone(),
            staker: owner.clone(),
            request_id: Hash::new(id),
            amount: Quantity::one(),
            release_at_ms: tx.block_unix_timestamp_ms(),
        }
        .execute(owner, tx)
        .unwrap();
    };
    let mut tx = block.transaction_for_callback_testing();
    schedule(&mut tx, "first");
    set_staking_limits(&mut tx, 256, 1);
    staking_successor_result(&tx).unwrap();
    tx.apply();

    let mut tx = block.transaction_for_callback_testing();
    schedule(&mut tx, "second");
    assert_eq!(
        staking_successor_result(&tx),
        Err(PendingUnbondCapacity),
        "later withdrawals must fit the earlier sibling's pending limit"
    );
    drop(tx);
    let mut tx = block.transaction_for_callback_testing();
    let key = stake_key(LaneId::SINGLE, owner, owner);
    let share = tx.world.public_lane_stake_shares.get(&key).unwrap();
    assert_eq!(share.pending_unbonds.len(), 1);
    assert_eq!(share.bonded, Quantity::from(9_999_u64));
    schedule(&mut tx, "second");
    set_staking_limits(&mut tx, 256, 2);
    staking_successor_result(&tx).unwrap();
    tx.apply();

    // A policy-only edit must account for both untouched pending requests.
    let mut tx = block.transaction_for_callback_testing();
    set_staking_limits(&mut tx, 256, 1);
    assert_eq!(staking_successor_result(&tx), Err(PendingUnbondCapacity));
    // Present the same invalid overlay to the independent block and restore
    // guards. The unadvanced schedule still authenticates heights two and three.
    tx.apply();
    for result in [
        crate::resource_coherence::validate_block_policy(&block.world, 2),
        crate::resource_coherence::validate_restored_policy(&block.world, 1),
        crate::resource_coherence::validate_final_policy(&block.world, 1),
    ] {
        assert!(
            matches!(result, Err(Attempt::Rejected(PendingUnbondCapacity))),
            "{result:?}"
        );
    }
}

#[test]
fn staking_successor_rejects_signed_and_callback_reductions_without_stalling() {
    use crate::sumeragi::test_chain::CertifiedTestChain;
    use iroha_data_model::{
        Level,
        block::execution_output::ExecutionOutputV1,
        events::pipeline::{BlockEventFilter, BlockStatus},
        isi::{InstructionBox, Log, Register, SetParameter},
        trigger::{
            Trigger, TriggerId,
            action::{Action, Repeats},
        },
    };
    use iroha_executor_data_model::permission::parameter::CanSetParameters;
    use iroha_test_samples::ALICE_KEYPAIR;

    let (mut config, key, asset) =
        incumbent_custody_config(Metadata::default(), 0, nonzero!(256_u32), Quantity::zero());
    config.genesis_key = ALICE_KEYPAIR.clone();
    config.world.account_permissions.insert(
        ALICE_ID.clone(),
        [CanSetParameters.into()].into_iter().collect(),
    );
    let owner = asset.account();
    let set_limit = |limit: u32| {
        let mut policy = committed_staking_fixture_policy();
        policy.stake_escrow_account_id = owner.clone();
        policy.max_pending_unbonds_per_share = limit.try_into().unwrap();
        SetParameter::new(Parameter::Custom(policy.into_custom_parameter().unwrap()))
    };
    let trigger_id: TriggerId = "pending_limit_reduction".parse().unwrap();
    config.genesis_instructions.push(
        Register::trigger(Trigger::new(
            trigger_id.clone(),
            Action::new(
                vec![InstructionBox::from(set_limit(1))],
                Repeats::Exactly(1),
                ALICE_ID.clone(),
                BlockEventFilter::new()
                    .for_status(BlockStatus::Approved)
                    .for_height(nonzero!(3_u64)),
            )
            .unwrap(),
        ))
        .into(),
    );
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let pending = chain.sign(
        &key,
        ["first", "second"].map(|id| {
            SchedulePublicLaneUnbond {
                lane_id: LaneId::SINGLE,
                validator: owner.clone(),
                staker: owner.clone(),
                request_id: Hash::new(id),
                amount: Quantity::one(),
                // One fixture epoch is 3,600 blocks of one millisecond.
                release_at_ms: 3_000,
            }
            .into()
        }),
        1,
    );
    assert_eq!(chain.commit(vec![pending]), vec![true]);

    // Exercise both publication routes without manually calling the policy checker.
    let invalid = chain.sign(&ALICE_KEYPAIR, [set_limit(1).into()], 1_001);
    let work = chain.sign(
        &ALICE_KEYPAIR,
        [Log::new(Level::INFO, "sibling after refused reduction".into()).into()],
        1_002,
    );
    assert_eq!(chain.commit(vec![invalid, work]), vec![false, true]);
    let committed = chain.committed(3);
    let expected = crate::resource_coherence::PolicyCoherenceError::PendingUnbondCapacity
        .into_transaction_rejection();
    let (_, external) = committed
        .block()
        .network_execution_output_at(0)
        .expect("first signed input");
    assert_eq!(
        external.result().as_ref().unwrap_err().baseline(),
        Some(&expected)
    );
    let callback = committed
        .block()
        .execution_outputs()
        .iter()
        .find_map(|output| match output {
            ExecutionOutputV1::Pipeline(output)
                if output.invocation.trigger.trigger_id == trigger_id =>
            {
                output.result.as_ref().err()
            }
            _ => None,
        })
        .expect("rejected callback");
    assert_eq!(callback, &expected);
    let check = |chain: &CertifiedTestChain, expected: u32| {
        let view = chain.state().view();
        let world = view.world();
        let policy = world.parameters().require_staking_policy().unwrap();
        assert_eq!(policy.max_pending_unbonds_per_share.get(), expected);
        let share = world
            .public_lane_stake_shares()
            .get(&stake_key(LaneId::SINGLE, owner, owner))
            .unwrap();
        assert_eq!(share.bonded, Quantity::from(9_998_u64));
        assert_eq!(share.pending_unbonds.len(), 2);
        assert_eq!(
            world.public_lane_stake_reserves().get(&asset),
            Some(&Quantity::from(10_000_u64))
        );
    };
    check(&chain, 8);
    let exact = chain.sign(&ALICE_KEYPAIR, [set_limit(2).into()], 2_001);
    assert_eq!(chain.commit(vec![exact]), vec![true]);
    check(&chain, 2);
}
