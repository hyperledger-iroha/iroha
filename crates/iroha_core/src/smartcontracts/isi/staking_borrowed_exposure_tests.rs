// Indexed offence-height exposure reads current rows without owning share copies.

#[test]
fn indexed_exposure_borrows_ordered_rows_and_skips_consumed_share() {
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_callback_testing();
    let (validator, delegator, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(42);
    let record = PublicLaneValidatorRecord {
        lane_id,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator.clone(),
        total_stake: Quantity::from(120_u64),
        self_stake: Quantity::from(100_u64),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    let self_key = (lane_id, validator.clone(), validator.clone());
    let delegated_key = (lane_id, validator.clone(), delegator.clone());
    let request_id = Hash::new("borrowed-indexed-exposure-unbond");
    let mut pending_unbonds = BTreeMap::new();
    pending_unbonds.insert(
        request_id,
        PublicLaneUnbonding {
            request_id,
            lots: [(1, Quantity::from(30_u64))].into(),
            amount: Quantity::from(30_u64),
            release_at_ms: 0,
            slashable_through_height: 8,
            liability_release_height: 8,
        },
    );
    stx.world.public_lane_stake_shares.insert(
        self_key.clone(),
        PublicLaneStakeShare {
            lane_id,
            validator: validator.clone(),
            staker: validator.clone(),
            lots: [(1, Quantity::from(100_u64))].into(),
            bonded: Quantity::from(100_u64),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        },
    );
    stx.world.public_lane_stake_shares.insert(
        delegated_key.clone(),
        PublicLaneStakeShare {
            lane_id,
            validator: validator.clone(),
            staker: delegator.clone(),
            lots: [(1, Quantity::from(20_u64))].into(),
            bonded: Quantity::from(20_u64),
            pending_unbonds,
            metadata: Metadata::default(),
        },
    );
    let mut keys = [self_key, delegated_key.clone()];
    keys.sort();
    assert_eq!(
        indexed_slashable_validator_exposure(
            &stx.world,
            lane_id,
            &validator,
            &record,
            &ConsensusSlashLiability::Root(8),
            &keys
        )
        .unwrap(),
        Quantity::from(150_u64)
    );
    assert_eq!(
        indexed_slashable_validator_exposure(
            &stx.world,
            lane_id,
            &validator,
            &record,
            &ConsensusSlashLiability::Root(9),
            &keys
        )
        .unwrap(),
        Quantity::from(120_u64)
    );

    let mut reversed = keys.clone();
    reversed.reverse();
    assert!(matches!(
        indexed_slashable_validator_exposure(&stx.world, lane_id, &validator, &record, &ConsensusSlashLiability::Root(8), &reversed),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(Error::InvariantViolation(message))) if message.contains("not canonical")
    ));
    let foreign = [(lane_id, delegator.clone(), delegator)];
    assert!(matches!(
        indexed_slashable_validator_exposure(&stx.world, lane_id, &validator, &record, &ConsensusSlashLiability::Root(8), &foreign),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(Error::InvariantViolation(message))) if message.contains("another validator")
    ));

    let last_key = keys.last().unwrap();
    let original = stx
        .world
        .public_lane_stake_shares
        .get(last_key)
        .unwrap()
        .clone();
    let mut malformed = original.clone();
    malformed.lane_id = LaneId::new(43);
    stx.world
        .public_lane_stake_shares
        .insert((*last_key).clone(), malformed);
    assert!(matches!(
        indexed_slashable_validator_exposure(&stx.world, lane_id, &validator, &record, &ConsensusSlashLiability::Root(8), &keys),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(Error::InvariantViolation(message))) if message.contains("does not match its storage key")
    ));
    stx.world
        .public_lane_stake_shares
        .insert((*last_key).clone(), original);

    stx.world.public_lane_stake_shares.remove(delegated_key);
    assert!(matches!(
        indexed_slashable_validator_exposure(&stx.world, lane_id, &validator, &record, &ConsensusSlashLiability::Root(8), &keys),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(Error::InvariantViolation(message))) if message.contains("totals do not match")
    ));
    let record_after = PublicLaneValidatorRecord {
        total_stake: Quantity::from(100_u64),
        ..record
    };
    assert_eq!(
        indexed_slashable_validator_exposure(
            &stx.world,
            lane_id,
            &validator,
            &record_after,
            &ConsensusSlashLiability::Root(8),
            &keys,
        )
        .unwrap(),
        Quantity::from(100_u64)
    );
}

#[test]
fn slash_first_loss_and_proportional_delegation_preserve_late_and_released_lots() {
    let validator = stake_index_demand_account(1);
    let first = stake_index_demand_account(2);
    let second = stake_index_demand_account(3);
    let late = stake_index_demand_account(4);
    let request_id = Hash::new(b"mixed principal");
    let mut shares = Vec::new();
    for (staker, start, amount) in [
        (&validator, 1, 10u64),
        (&first, 5, 30),
        (&second, 5, 90),
        (&late, 6, 100),
    ] {
        let (key, mut row) = stake_index_demand_row(LaneId::SINGLE, &validator, staker);
        row.lots = [(start, amount.into())].into();
        row.bonded = amount.into();
        if staker == &second {
            row.add_bonded_lot(6, &Quantity::from(30u64)).unwrap();
            row.bonded = 120u64.into();
            let lots = row.take_bonded_lots(&100u64.into()).unwrap();
            row.bonded = 20u64.into();
            row.pending_unbonds.insert(
                request_id,
                PublicLaneUnbonding {
                    request_id,
                    amount: 100u64.into(),
                    lots,
                    release_at_ms: 123,
                    slashable_through_height: 5,
                    liability_release_height: 15,
                },
            );
        } else if staker == &validator {
            // Neither a later operator top-up nor a subsequent enrollee can
            // cover the shortfall for an earlier offence.
            row.add_bonded_lot(6, &Quantity::from(20u64)).unwrap();
            row.bonded = 30u64.into();
        }
        row.validate_lots().unwrap();
        shares.push((key, row));
    }
    shares.sort_by(|(a, _), (b, _)| a.cmp(b));
    let record = PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator.clone(),
        total_stake: 180u64.into(),
        self_stake: 30u64.into(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    for (cut, expected) in [(4, 10u64), (5, 130), (6, 180)] {
        let exposure = slashable_exposure_from_shares(
            &record,
            shares.iter().map(|(key, row)| Ok((key, row))),
            Some(cut),
        )
        .unwrap();
        assert_eq!(exposure, Quantity::from(expected));
    }
    let (bonded, own) = slash_shares(
        &mut shares,
        &validator,
        &50u64.into(),
        &130u64.into(),
        Some(5),
    )
    .unwrap();
    assert_eq!(bonded, Quantity::from(20u64));
    assert_eq!(own, Quantity::from(10u64));
    for (key, row) in shares {
        row.validate_lots().unwrap();
        if key.2 == first {
            assert_eq!(row.bonded, Quantity::from(20u64));
        } else if key.2 == second {
            assert_eq!(row.bonded, Quantity::from(20u64));
            let pending = &row.pending_unbonds[&request_id];
            assert_eq!(pending.amount, Quantity::from(70u64));
            assert_eq!(pending.lots[&5], Quantity::from(60u64));
            assert_eq!(pending.lots[&6], Quantity::from(10u64));
        } else if key.2 == late {
            assert_eq!(row.bonded, Quantity::from(100u64));
        } else {
            assert_eq!(key.2, validator);
            assert_eq!(row.bonded, Quantity::from(20u64));
            assert_eq!(row.lots[&6], row.bonded);
        }
    }
}

#[test]
fn fractional_delegated_loss_conserves_the_last_nano_xor() {
    let validator = stake_index_demand_account(1);
    let mut rows = [2, 3, 4].map(|seed| {
        stake_index_demand_row(
            LaneId::SINGLE,
            &validator,
            &stake_index_demand_account(seed),
        )
    });
    rows.sort_by(|(a, _), (b, _)| a.cmp(b));
    let (bonded, own) = slash_shares(
        &mut rows,
        &validator,
        &Quantity::one(),
        &3u64.into(),
        Some(1),
    )
    .unwrap();
    assert_eq!(bonded, Quantity::one());
    assert!(own.is_zero());
    assert_eq!(rows[0].1.bonded, "0.666666667".parse::<Quantity>().unwrap());
    assert_eq!(rows[1].1.bonded, "0.666666667".parse::<Quantity>().unwrap());
    assert_eq!(rows[2].1.bonded, "0.666666666".parse::<Quantity>().unwrap());
}
