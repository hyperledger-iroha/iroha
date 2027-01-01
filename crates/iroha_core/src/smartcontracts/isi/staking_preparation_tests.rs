// Same-scope regression coverage for bounded observational plan construction.

fn prepare_bond_at_cut(
    state: &impl crate::state::StateReadOnly,
    validator: &AccountId,
    staker: &AccountId,
    amount: Quantity,
) -> Result<PublicLaneMonetaryPlanV1, Attempt<Error>> {
    use iroha_data_model::nexus::{
        PublicLanePreparationOperationV1, PublicLanePreparationRequestV1, PublicLanePrepareBondV1,
        PublicLanePreparedPlanV1,
    };
    let request = PublicLanePreparationRequestV1 {
        lane_id: LaneId::SINGLE,
        valid_for_blocks: 1,
        operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
            validator: validator.clone(),
            staker: staker.clone(),
            amount,
        }),
    };
    let prepared = preparation::prepare_public_lane_plan(state, request)?;
    let PublicLanePreparedPlanV1::Monetary(plan) = prepared.plan else {
        panic!("expected a bond plan");
    };
    Ok(plan)
}

#[test]
fn bond_preparation_respects_self_only_registration_and_closed_status() {
    let (chain, _, escrow) =
        signed_incumbent_with_limits(Metadata::default(), 1, nonzero!(256_u32));
    let owner = escrow.account();
    let state = chain.state();
    let plan = prepare_bond_at_cut(&state.view(), owner, owner, Quantity::one()).unwrap();
    assert_eq!(plan.source_asset, escrow);
    assert_eq!(plan.destination_asset, escrow);
    prepare_bond_at_cut(&state.view(), owner, owner, "0.000000001".parse().unwrap())
        .expect("one XOR minor unit is a valid self top-up");
    let err = prepare_bond_at_cut(&state.view(), owner, owner, "0.0000000001".parse().unwrap())
        .unwrap_err();
    assert!(err.to_string().contains("XOR precision"), "{err}");

    let mut block = state.block(original_staking_header(state));
    let mut tx = block.transaction_for_callback_testing();
    let source = AssetId::new(escrow.definition().clone(), ALICE_ID.clone());
    Mint::asset_quantity(1_u64, source)
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    let err = prepare_bond_at_cut(&tx, owner, &ALICE_ID, Quantity::one()).unwrap_err();
    assert!(err.to_string().contains("not opted"), "{err}");

    let key = validator_storage_key(LaneId::SINGLE, owner);
    let mut record = tx.world.public_lane_validators.get(&key).unwrap().clone();
    record.status = PublicLaneValidatorStatus::AwaitingReadiness(1);
    tx.world.public_lane_validators.insert(key, record);
    let err = prepare_bond_at_cut(&tx, owner, owner, Quantity::one()).unwrap_err();
    assert!(
        err.to_string().contains("does not accept new stake"),
        "{err}"
    );
}

#[test]
fn bond_preparation_checks_the_deposit_lane_for_registration_and_top_ups() {
    use iroha_config::parameters::actual::LaneValidatorMode;
    use iroha_data_model::nexus::{
        PublicLanePreparationOperationV1, PublicLanePreparationRequestV1,
        PublicLanePrepareRegistrationV1,
    };

    let (chain, _, escrow) =
        signed_incumbent_with_limits(Metadata::default(), 1, nonzero!(256_u32));
    let state = chain.state();
    let mut block = state.block(original_staking_header(state));
    let mut tx = block.transaction_for_callback_testing();
    let source = AssetId::new(escrow.definition().clone(), ALICE_ID.clone());
    Mint::asset_quantity(1_000_u64, source.clone())
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    let peer = KeyPair::from_seed(vec![0x79; 32], Algorithm::BlsNormal);
    let registration = |tx: &StateTransaction<'_, '_>, lane_id, candidate| {
        preparation::prepare_public_lane_plan(
            tx,
            PublicLanePreparationRequestV1 {
                lane_id,
                valid_for_blocks: 1,
                operation: PublicLanePreparationOperationV1::Registration(
                    PublicLanePrepareRegistrationV1 {
                        validator: ALICE_ID.clone(),
                        peer_id: PeerId::new(peer.public_key().clone()),
                        amount: 1_000_u64.into(),
                        candidate,
                    },
                ),
            },
        )
    };
    let owner = LaneId::SINGLE;
    let sibling = LaneId::new(1);
    set_transaction_lane_catalog(
        &mut tx,
        LaneCatalog::new(
            nonzero!(2_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: sibling,
                    alias: "shared-staking-sibling".into(),
                    dataspace_id: DataSpaceId::UNIVERSAL,
                    visibility: LaneVisibility::Public,
                    ..LaneConfig::default()
                },
            ],
        )
        .unwrap(),
    );
    registration(&tx, owner, true).expect("a funded candidate can use the owner lane");
    for candidate in [false, true] {
        let err = registration(&tx, LaneId::new(999), candidate).unwrap_err();
        assert!(
            err.to_string().contains("not active at block height 2"),
            "{err}"
        );
        let err = registration(&tx, sibling, candidate).unwrap_err();
        assert!(
            err.to_string().contains("must use staking owner lane"),
            "{err}"
        );
    }
    tx.nexus.staking.public_validator_mode = LaneValidatorMode::AdminManaged;
    let err = registration(&tx, LaneId::new(999), true).unwrap_err();
    assert!(
        err.to_string().contains("not active at block height 2"),
        "{err}"
    );
    let err = registration(&tx, owner, true).unwrap_err();
    assert!(err.to_string().contains("admin-managed"), "{err}");
    let operator = escrow.account();
    let err = prepare_bond_at_cut(&tx, operator, operator, Quantity::one()).unwrap_err();
    assert!(err.to_string().contains("admin-managed"), "{err}");
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(1_000_u64)
    );
}

#[test]
fn registration_preparation_refuses_what_current_tenures_exclude() {
    use iroha_data_model::nexus::{
        PublicLanePreparationOperationV1, PublicLanePreparationRequestV1,
        PublicLanePrepareRegistrationV1,
    };

    let (chain, _, escrow) =
        signed_incumbent_with_limits(Metadata::default(), 1_000, nonzero!(256_u32));
    let incumbent = escrow.account();
    let state = chain.state();
    let mut block = state.block(original_staking_header(state));
    let mut tx = block.transaction_for_callback_testing();
    Mint::asset_quantity(
        1_000_u64,
        AssetId::new(escrow.definition().clone(), ALICE_ID.clone()),
    )
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let key = validator_storage_key(LaneId::SINGLE, incumbent);
    let original = tx.world.public_lane_validators.get(&key).unwrap().clone();
    let fresh = PeerId::new(
        KeyPair::from_seed(vec![0x79; 32], Algorithm::BlsNormal)
            .public_key()
            .clone(),
    );
    let prepare = |tx: &StateTransaction<'_, '_>, validator: &AccountId, peer_id: &PeerId| {
        preparation::prepare_public_lane_plan(
            tx,
            PublicLanePreparationRequestV1 {
                lane_id: LaneId::SINGLE,
                valid_for_blocks: 1,
                operation: PublicLanePreparationOperationV1::Registration(
                    PublicLanePrepareRegistrationV1 {
                        validator: validator.clone(),
                        peer_id: peer_id.clone(),
                        amount: 1_000_u64.into(),
                        candidate: true,
                    },
                ),
            },
        )
        .map(drop)
        .map_err(|error| error.to_string())
    };
    for status in [
        PublicLaneValidatorStatus::Active,
        PublicLaneValidatorStatus::PendingActivation(original.activation_height),
        PublicLaneValidatorStatus::AwaitingReadiness(1),
    ] {
        let mut record = original.clone();
        record.status = status;
        tx.world.public_lane_validators.insert(key.clone(), record);
        let refused = prepare(&tx, incumbent, &fresh).unwrap_err();
        assert!(refused.contains("already registered for lane"), "{refused}");
        let refused = prepare(&tx, &ALICE_ID, &original.peer_id).unwrap_err();
        assert!(refused.contains("already retained for lane"), "{refused}");
        prepare(&tx, &ALICE_ID, &fresh).expect("a free slot admits a fresh candidate");
        let configured = tx.nexus.staking.max_validators;
        tx.nexus.staking.max_validators = nonzero!(1_u32);
        let refused = prepare(&tx, &ALICE_ID, &fresh).unwrap_err();
        assert!(refused.contains("maximum validator capacity"), "{refused}");
        tx.nexus.staking.max_validators = configured;
    }
    // Execution cannot retire a closed record while it holds stake.
    tx.nexus.staking.max_validators = nonzero!(1_u32);
    let mut record = original;
    for status in [
        PublicLaneValidatorStatus::Exiting(0),
        PublicLaneValidatorStatus::Exited,
        PublicLaneValidatorStatus::Slashed(Hash::new(b"closed")),
    ] {
        record.status = status;
        tx.world
            .public_lane_validators
            .insert(key.clone(), record.clone());
        let refused = prepare(&tx, &ALICE_ID, &fresh).unwrap_err();
        assert!(refused.contains("maximum validator capacity"), "{refused}");
    }
    // A pending withdrawal alone still holds the slot.
    record.total_stake = Quantity::zero();
    record.self_stake = Quantity::zero();
    tx.world.public_lane_validators.insert(key, record);
    let refused = prepare(&tx, &ALICE_ID, &fresh).unwrap_err();
    assert!(refused.contains("maximum validator capacity"), "{refused}");
    // Execution may retire a drained record before it counts the lane.
    tx.world
        .public_lane_stake_shares
        .remove(stake_key(LaneId::SINGLE, incumbent, incumbent))
        .expect("the incumbent's own position");
    prepare(&tx, &ALICE_ID, &fresh).expect("a drained exit can free its slot");
}

#[test]
fn bond_preparation_reserves_the_operator_slot_and_allows_top_ups_at_capacity() {
    let (chain, _, escrow) =
        signed_incumbent_with_limits(delegation_fixture_terms(), 1, nonzero!(1_u32));
    let state = chain.state();
    let owner = escrow.account();
    let mut block = state.block(original_staking_header(state));
    let mut tx = block.transaction_for_callback_testing();
    let source = AssetId::new(escrow.definition().clone(), ALICE_ID.clone());
    Mint::asset_quantity(1_u64, source.clone())
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    let err = prepare_bond_at_cut(&tx, owner, &ALICE_ID, Quantity::one()).unwrap_err();
    assert!(
        err.to_string().contains("maximum stake-share capacity"),
        "{err}"
    );
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::one()
    );
    let plan = prepare_bond_at_cut(&tx, owner, owner, Quantity::one())
        .expect("the existing operator position can receive another deposit");
    BondPublicLaneStake {
        lane_id: LaneId::SINGLE,
        validator: owner.clone(),
        staker: owner.clone(),
        amount: plan.amount.clone(),
        monetary_plan: plan,
        metadata: Metadata::default(),
    }
    .execute(owner, &mut tx)
    .unwrap();
    let own = stake_key(LaneId::SINGLE, owner, owner);
    let share = tx
        .world
        .public_lane_stake_shares
        .remove(own.clone())
        .unwrap();
    assert_eq!(share.bonded, Quantity::from(10_001_u64));
    // Exercise the slot rule alone after losing the self position. The
    // operator can restore it, but a new nominator cannot take its place.
    let policy = tx.staking_monetary_policy().unwrap();
    delegation::check_new_share_capacity(&tx.world, &own, policy).unwrap();
    let other = stake_key(LaneId::SINGLE, owner, &ALICE_ID);
    let err = delegation::check_new_share_capacity(&tx.world, &other, policy).unwrap_err();
    assert!(
        err.to_string().contains("maximum stake-share capacity"),
        "{err}"
    );
}

#[test]
fn commission_only_activation_preserves_the_incumbents_signed_capacity() {
    let (chain, _, escrow) = signed_incumbent_custody(delegation_fixture_terms());
    let state = chain.state();
    activate_commission_only_registrations(state);
    let mut block = state.block(original_staking_header(state));
    let mut tx = block.transaction_for_callback_testing();
    let owner = escrow.account();
    let lane = LaneId::SINGLE;
    let source = AssetId::new(escrow.definition().clone(), ALICE_ID.clone());
    Mint::asset_quantity(1_001_u64, source.clone())
        .execute(&ALICE_ID, &mut tx)
        .unwrap();

    // A pending operator withdrawal is still held, but consumes no nomination capacity.
    SchedulePublicLaneUnbond {
        lane_id: lane,
        validator: owner.clone(),
        staker: owner.clone(),
        amount: 100_u64.into(),
        request_id: Hash::new("operator withdrawal"),
        release_at_ms: tx.block_unix_timestamp_ms(),
    }
    .execute(owner, &mut tx)
    .unwrap();
    let plan = prepare_bond_at_cut(&tx, owner, &ALICE_ID, Quantity::from(1_000_u64)).unwrap();
    let mut nomination = BondPublicLaneStake {
        lane_id: lane,
        validator: owner.clone(),
        staker: ALICE_ID.clone(),
        amount: plan.amount.clone(),
        monetary_plan: plan,
        metadata: commission_only_fixture_terms(),
    };
    let err = nomination.clone().execute(&ALICE_ID, &mut tx).unwrap_err();
    assert!(err.to_string().contains("exact delegation terms"), "{err}");
    nomination.metadata = delegation_fixture_terms();
    nomination.execute(&ALICE_ID, &mut tx).unwrap();
    let err = prepare_bond_at_cut(&tx, owner, &ALICE_ID, Quantity::one()).unwrap_err();
    assert!(err.to_string().contains("signed capacity"), "{err}");
    let err = BondPublicLaneStake {
        lane_id: lane,
        validator: owner.clone(),
        staker: ALICE_ID.clone(),
        amount: Quantity::one(),
        monetary_plan: fixture_bond_plan(&tx, lane, owner, &ALICE_ID, Quantity::one()),
        metadata: delegation_fixture_terms(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap_err();
    assert!(err.to_string().contains("signed capacity"), "{err}");
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::one()
    );
}

#[test]
fn pending_only_nomination_keeps_its_slot_but_does_not_meet_the_floor() {
    let (chain, _, escrow) =
        signed_incumbent_with_limits(delegation_fixture_terms(), 0, nonzero!(2_u32));
    let state = chain.state();
    let owner = escrow.account();
    let mut block = state.block(original_staking_header(state));
    let mut tx = block.transaction_for_callback_testing();
    let staker = ALICE_ID.clone();
    let source = AssetId::new(escrow.definition().clone(), staker.clone());
    Mint::asset_quantity(1_010_u64, source.clone())
        .execute(&staker, &mut tx)
        .unwrap();
    let prepare = |tx: &StateTransaction<'_, '_>, amount: &str| {
        prepare_bond_at_cut(tx, owner, &staker, amount.parse().unwrap())
    };
    let err = prepare(&tx, "0.5").unwrap_err();
    assert!(err.to_string().contains("minimum nomination"), "{err}");
    let plan = prepare(&tx, "999").unwrap();
    BondPublicLaneStake {
        lane_id: LaneId::SINGLE,
        validator: owner.clone(),
        staker: staker.clone(),
        amount: plan.amount.clone(),
        monetary_plan: plan,
        metadata: delegation_fixture_terms(),
    }
    .execute(&staker, &mut tx)
    .unwrap();
    prepare(&tx, "0.5").expect("the active balance already meets the floor");
    let first = Hash::new("first pending nomination withdrawal");
    let last = Hash::new("last pending nomination withdrawal");
    for (request_id, amount) in [(first, 499_u64), (last, 500)] {
        SchedulePublicLaneUnbond {
            lane_id: LaneId::SINGLE,
            validator: owner.clone(),
            staker: staker.clone(),
            amount: amount.into(),
            request_id,
            release_at_ms: tx.block_unix_timestamp_ms(),
        }
        .execute(&staker, &mut tx)
        .unwrap();
    }
    let err = prepare(&tx, "0.5").unwrap_err();
    assert!(err.to_string().contains("minimum nomination"), "{err}");
    prepare(&tx, "1").expect("the signed ceiling is inclusive");
    // The pending-only share still owns the last slot. A different staker
    // cannot spend the same one XOR of monetary headroom on a new position.
    let newcomer = stake_index_demand_account(83);
    Register::account(Account::new(newcomer.clone()))
        .execute(&staker, &mut tx)
        .unwrap();
    Mint::asset_quantity(
        1_u64,
        AssetId::new(escrow.definition().clone(), newcomer.clone()),
    )
    .execute(&staker, &mut tx)
    .unwrap();
    let newcomer_plan =
        |tx: &StateTransaction<'_, '_>| prepare_bond_at_cut(tx, owner, &newcomer, Quantity::one());
    let assert_full = |tx: &StateTransaction<'_, '_>| {
        let err = newcomer_plan(tx).unwrap_err();
        assert!(
            err.to_string().contains("maximum stake-share capacity"),
            "{err}"
        );
    };
    assert_full(&tx);
    let err = prepare(&tx, "1.000000001").unwrap_err();
    assert!(err.to_string().contains("signed capacity"), "{err}");
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(11_u64)
    );

    // Maturity and the first payout both leave the slot occupied.
    let key = stake_key(LaneId::SINGLE, owner, &staker);
    let pending = &tx
        .world
        .public_lane_stake_shares
        .get(&key)
        .unwrap()
        .pending_unbonds[&last];
    let release =
        new_block_with_height_and_time(pending.liability_release_height, pending.release_at_ms);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(release.as_ref().header());
    let mut tx = block.transaction_for_callback_testing();
    // Establish the private MV row first. Removing the first request can move
    // the second map entry, but must leave its own lot storage in place.
    let last_lot = |share: &PublicLaneStakeShare| {
        let lots = &share.pending_unbonds[&last].lots;
        std::ptr::from_ref(lots.values().next().unwrap())
    };
    let original_lot = last_lot(tx.world.public_lane_stake_shares.get_mut(&key).unwrap());
    for request_id in [first, last] {
        assert_full(&tx);
        FinalizePublicLaneUnbond {
            lane_id: LaneId::SINGLE,
            validator: owner.clone(),
            staker: staker.clone(),
            request_id,
            monetary_plan: fixture_unbond_plan(&tx, LaneId::SINGLE, owner, &staker, request_id),
        }
        .execute(&staker, &mut tx)
        .unwrap();
        if request_id == first {
            let share = tx.world.public_lane_stake_shares.get(&key).unwrap();
            assert_eq!(share.pending_unbonds.len(), 1);
            assert_eq!(last_lot(share), original_lot);
        }
    }
    assert!(tx.world.public_lane_stake_shares.get(&key).is_none());
    assert_eq!(
        tx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(1_010_u64)
    );
    newcomer_plan(&tx).expect("paying the last pending withdrawal frees the slot");
}

#[test]
fn global_staking_eligibility_uses_unequal_authenticated_intervals() {
    // E has an irregular absolute offset; frozen E+1 is ten blocks, while
    // the next projected/frozen interval is thirty. Genesis modulus is wrong.
    for (ready, expected) in [
        (101, 141),
        (129, 141),
        (130, 171),
        (139, 171),
        (140, 201),
        (169, 201),
        (170, 231),
        (200, 261),
    ] {
        assert_eq!(
            global_eligibility_from_intervals(101, 130, 140, 170, ready, 30).unwrap(),
            expected
        );
    }
    // An existing frozen E+2 keeps its twenty-block interval even after a
    // five-block configuration update; only subsequent unfrozen epochs use five.
    assert_eq!(
        global_eligibility_from_intervals(101, 130, 140, 160, 130, 5).unwrap(),
        161
    );
    assert_eq!(
        global_eligibility_from_intervals(101, 130, 140, 160, 140, 5).unwrap(),
        166
    );
    assert!(global_eligibility_from_intervals(101, 130, 140, 160, 100, 5).is_err());
    assert!(global_eligibility_from_intervals(101, 130, 130, 160, 101, 5).is_err());
    assert!(global_eligibility_from_intervals(1, 10, 20, u64::MAX, 10, 5).is_err());
}

#[test]
fn global_staking_eligibility_follows_the_authenticated_npos_epoch() {
    use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
    use iroha_data_model::parameter::system::{SumeragiConsensusMode, SumeragiParameter};
    let mut config = TestChainConfig::new(World::new(), 10_000);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config
        .genesis_parameters
        .push(Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
            NonZeroU64::new(10).unwrap(),
        )));
    config.genesis_parameters.push(Parameter::Custom(
        SumeragiNposParameters {
            epoch_length_blocks: NonZeroU64::new(10).unwrap(),
            evidence_horizon_blocks: 1,
            slashing_delay_blocks: 1,
            ..SumeragiNposParameters::default()
        }
        .into_custom_parameter(),
    ));
    let chain = CertifiedTestChain::start(config).unwrap();
    let view = chain.state().view();
    // The authenticated genesis epoch is [1, 10]. A key ready at its boundary
    // misses that boundary's frozen election, even when its registration is earlier.
    for (ready, expected) in [(2, 21), (9, 21), (10, 31), (15, 31), (20, 41)] {
        assert_eq!(
            validator_eligibility_height(&view, LaneId::SINGLE, 2, ready, None).unwrap(),
            expected,
            "key ready {ready}"
        );
    }
    assert!(validator_eligibility_height(&view, LaneId::SINGLE, 2, 1, None).is_err());
    assert!(validator_eligibility_height(&view, LaneId::SINGLE, 0, 0, None).is_err());
    assert!(validator_eligibility_height(&view, LaneId::SINGLE, 11, 11, None).is_err());
}

#[test]
fn global_staking_eligibility_requires_committed_npos_parameters() {
    let state = State::new_with_nexus_for_testing(
        World::default(),
        iroha_config::parameters::actual::Nexus::default(),
        LiveQueryStore::start_test(),
    );
    let error =
        validator_eligibility_height(&state.view(), LaneId::SINGLE, 2, 2, None).unwrap_err();
    assert!(
        error.to_string().contains("committed NPoS parameters"),
        "{error}"
    );
}

#[test]
fn global_staking_eligibility_rejects_uncertified_preparation_intervals() {
    let network = crate::state::validator_committee::tests::fixture(4)
        .transition
        .preparation
        .network_id;
    let state_on = |network| {
        let world = crate::state::validator_committee::tests::fixture(4).world;
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("funded parameter fixture block");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(
                SumeragiNposParameters {
                    epoch_length_blocks: NonZeroU64::new(10).unwrap(),
                    evidence_horizon_blocks: 1,
                    slashing_delay_blocks: 1,
                    ..SumeragiNposParameters::default()
                }
                .into_custom_parameter(),
            ),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
        parameters.commit();
        State::new_with_chain_and_network_id_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            iroha_model_base::chain::ChainId::from("staking-frozen-preparation"),
            network,
        )
    };
    // Complete local preparation credentials cannot replace the authenticated
    // current epoch from committed history, even when their network matches.
    let state = state_on(network);
    assert!(validator_eligibility_height(&state.view(), LaneId::SINGLE, 15, 15, None).is_err());
    assert!(validator_eligibility_height(&state.view(), LaneId::SINGLE, 20, 20, None).is_err());
    // Foreign local credentials likewise grant no interval.
    let foreign = state_on(iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::from_untyped_unchecked(Hash::new(b"staking-foreign-network")),
    ));
    assert!(validator_eligibility_height(&foreign.view(), LaneId::SINGLE, 15, 15, None).is_err());
}

#[test]
fn global_staking_preparation_rejects_a_zero_validity_window() {
    use iroha_data_model::nexus::{
        PublicLanePreparationOperationV1, PublicLanePreparationRequestV1, PublicLanePrepareClaimV1,
    };
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    // Fund the global registration at its signed self-bond floor, so this
    // reaches the preparation-window checks with an eligible recipient.
    let (_, recipient, _, _) = configure_reward_fixture(&mut stx, LaneId::SINGLE, 1_000);
    let error = validator_eligibility_height(&stx, LaneId::SINGLE, 2, 2, None).unwrap_err();
    assert!(matches!(
        error,
        Attempt::Rejected(Error::InvariantViolation(message))
            if message.as_ref() == "height 0 is not committed in this view"
    ));
    let request = PublicLanePreparationRequestV1 {
        lane_id: LaneId::SINGLE,
        valid_for_blocks: 0,
        operation: PublicLanePreparationOperationV1::ClaimRewards(PublicLanePrepareClaimV1 {
            recipient,
        }),
    };
    assert!(
        preparation::prepare_public_lane_plan(&stx, request)
            .unwrap_err()
            .to_string()
            .contains("validity")
    );
}
