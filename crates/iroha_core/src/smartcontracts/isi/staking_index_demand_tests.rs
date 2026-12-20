fn stake_index_demand_account(seed: u8) -> AccountId {
    let pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("deterministic stake-index demand account");
    iroha_test_samples::sample_account_of(pair.public_key())
}

fn stake_index_demand_row(
    lane_id: LaneId,
    validator: &AccountId,
    staker: &AccountId,
) -> (PublicLaneStakeShareKey, PublicLaneStakeShare) {
    (
        (lane_id, validator.clone(), staker.clone()),
        PublicLaneStakeShare {
            lane_id,
            validator: validator.clone(),
            staker: staker.clone(),
            lots: [(1, Quantity::from(1_u64))].into(),
            bonded: Quantity::from(1_u64),
            pending_unbonds: BTreeMap::new(),
            metadata: Metadata::default(),
        },
    )
}

#[test]
fn stake_index_demand_compares_validator_totals_without_quantity_clones() {
    let validator = stake_index_demand_account(0x19);
    let mut indexed = IndexedValidatorStake::new(LaneId::SINGLE, validator, 0);
    indexed.0.3 = Quantity::from(19_u64);
    indexed.0.4 = Quantity::from(7_u64);

    assert!(indexed_validator_totals_match(
        Some(&indexed),
        &Quantity::from(19_u64),
        &Quantity::from(7_u64),
    ));
    assert!(!indexed_validator_totals_match(
        Some(&indexed),
        &Quantity::from(20_u64),
        &Quantity::from(7_u64),
    ));
    assert!(!indexed_validator_totals_match(
        Some(&indexed),
        &Quantity::from(19_u64),
        &Quantity::from(8_u64),
    ));
    assert!(indexed_validator_totals_match(
        None,
        &Quantity::zero(),
        &Quantity::zero(),
    ));
    assert!(!indexed_validator_totals_match(
        None,
        &Quantity::from(1_u64),
        &Quantity::zero(),
    ));
    assert!(!indexed_validator_totals_match(
        None,
        &Quantity::zero(),
        &Quantity::from(1_u64),
    ));
}

#[test]
fn stake_index_demand_counts_canonical_groups_and_fixed_layouts() {
    // The three account commitments are inline in the two retained tuples.
    assert_eq!(
        std::mem::size_of::<PublicLaneStakeShareKey>()
            + std::mem::size_of::<IndexedValidatorStake>()
            + 4 * std::mem::size_of::<AllocationCharge>()
            + 3 * std::mem::size_of::<usize>(),
        iroha_config::parameters::defaults::nexus::storage::CONSENSUS_STAKE_INDEX_MIN_BYTES,
        "the minimum must fund all four descriptors and three nonzero magnitudes"
    );
    let first = stake_index_demand_account(0x11);
    let pq = KeyPair::try_from_seed(vec![0x22; 32], Algorithm::MlDsa).unwrap();
    let second = iroha_test_samples::sample_account_of(pq.public_key());
    let delegator = stake_index_demand_account(0x33);
    let mut rows = [
        stake_index_demand_row(LaneId::new(2), &first, &first),
        stake_index_demand_row(LaneId::new(1), &second, &second),
        stake_index_demand_row(LaneId::new(2), &first, &delegator),
    ];
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let demand =
        PublicLaneStakeIndexDemand::from_rows(rows.iter().map(|(key, share)| (key, share)), 2, 0)
            .expect("canonical rows fit both groups");
    assert_eq!(demand.share_rows, 3);
    assert_eq!(demand.validator_groups, 2);
    // Both account types occupy the same inline ID, already paid for by the
    // key and group slots. Cloning one for admission allocates nothing.
    let allocations = crate::test_allocations::allocations_during(|| {
        for account in [&first, &second, &delegator] {
            let cloned = account.try_clone_for_admission().unwrap();
            assert_eq!(std::hint::black_box(&cloned), account);
        }
    });
    assert_eq!(allocations, 0);
    assert_eq!(demand.account_clone_charges, 0);
    assert_eq!(demand.account_clone_bytes, 0);
    let (_, _, charges, retained_bytes) = demand.checked_retained_layouts().unwrap();
    assert_eq!(demand.quantity_charges, 8);
    assert_eq!(demand.quantity_bytes, 6 * std::mem::size_of::<usize>());
    assert_eq!(charges, Layout::array::<AllocationCharge>(8).unwrap());
    assert_eq!(
        retained_bytes,
        3 * std::mem::size_of::<PublicLaneStakeShareKey>()
            + 2 * std::mem::size_of::<IndexedValidatorStake>()
            + 8 * std::mem::size_of::<AllocationCharge>()
            + 6 * std::mem::size_of::<usize>()
    );
    assert_eq!(
        demand.checked_fixed_layouts().expect("fixed layouts"),
        (
            Layout::array::<PublicLaneStakeShareKey>(3).expect("three keys"),
            Layout::array::<IndexedValidatorStake>(2).expect("two groups")
        )
    );
    let error =
        PublicLaneStakeIndexDemand::from_rows(rows.iter().map(|(key, share)| (key, share)), 1, 0)
            .expect_err("one group has two shares");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("stake-share capacity"))
    );
}

#[test]
fn stake_index_demand_refuses_noncanonical_and_over_capacity_rows() {
    let validator = stake_index_demand_account(0x44);
    let staker = stake_index_demand_account(0x55);
    let mut rows = [
        stake_index_demand_row(LaneId::new(1), &validator, &validator),
        stake_index_demand_row(LaneId::new(1), &validator, &staker),
    ];
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let error = PublicLaneStakeIndexDemand::from_rows(
        rows.iter().rev().map(|(key, share)| (key, share)),
        2,
        0,
    )
    .expect_err("source must be in canonical order");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("canonical key order"))
    );

    rows[0].1.staker = stake_index_demand_account(0x66);
    let error =
        PublicLaneStakeIndexDemand::from_rows(rows.iter().map(|(key, share)| (key, share)), 2, 0)
            .expect_err("retained share must match its key");
    assert!(matches!(error, Error::InvariantViolation(message) if message.contains("storage key")));

    let mut row = stake_index_demand_row(LaneId::new(1), &validator, &staker);
    let request_id = Hash::new(b"stake-index demand pending request");
    row.1.pending_unbonds.insert(
        request_id,
        PublicLaneUnbonding {
            request_id,
            lots: [(1, Quantity::from(1_u64))].into(),
            amount: Quantity::from(1_u64),
            release_at_ms: 1,
            slashable_through_height: 1,
            liability_release_height: 2,
        },
    );
    let error = PublicLaneStakeIndexDemand::from_rows(std::iter::once((&row.0, &row.1)), 1, 0)
        .expect_err("one pending request exceeds zero configured capacity");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("pending-unbond capacity"))
    );
}

#[test]
fn stake_index_demand_zero_and_overflow_layouts() {
    let demand = PublicLaneStakeIndexDemand::from_rows(
        std::iter::empty::<(&PublicLaneStakeShareKey, &PublicLaneStakeShare)>(),
        0,
        0,
    )
    .expect("empty stake state has zero demand");
    assert_eq!(demand.share_rows, 0);
    assert_eq!(demand.validator_groups, 0);
    let (shares, groups) = demand.checked_fixed_layouts().expect("zero layouts");
    assert_eq!(shares.size(), 0);
    assert_eq!(groups.size(), 0);
    let (_, _, charges, retained_bytes) = demand.checked_retained_layouts().unwrap();
    assert_eq!(charges.size(), 0);
    assert_eq!(retained_bytes, 0);

    assert!(
        PublicLaneStakeIndexDemand {
            share_rows: usize::MAX,
            validator_groups: 0,
            account_clone_bytes: 0,
            account_clone_charges: 0,
            quantity_bytes: 0,
            quantity_charges: 0,
        }
        .checked_fixed_layouts()
        .is_err()
    );
    assert!(
        PublicLaneStakeIndexDemand {
            share_rows: 0,
            validator_groups: usize::MAX,
            account_clone_bytes: 0,
            account_clone_charges: 0,
            quantity_bytes: 0,
            quantity_charges: 0,
        }
        .checked_fixed_layouts()
        .is_err()
    );
}

#[test]
fn stake_index_empty_source_uses_zero_nested_and_flat_backing_and_refunds() {
    let state = setup_state();
    let view = state.view();
    assert_eq!(view.world().public_lane_stake_shares().iter().count(), 0);
    let budget = AllocationBudget::new(0);
    let index = PublicLaneStakeIndex::from_world(view.world(), 1, 0, &budget).unwrap();
    assert!(
        index
            .share_keys(LaneId::SINGLE, &stake_index_demand_account(0x94))
            .is_empty()
    );
    assert_eq!(budget.reserved_bytes(), 0);
    drop(index);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn stake_index_demand_rejects_materialization_count_drift() {
    let validator = stake_index_demand_account(0x77);
    let mut materialized = vec![IndexedValidatorStake::new(
        LaneId::new(1),
        validator.clone(),
        0,
    )];
    let error = PublicLaneStakeIndexDemand {
        share_rows: 0,
        validator_groups: 0,
        account_clone_bytes: 0,
        account_clone_charges: 0,
        quantity_bytes: 0,
        quantity_charges: 0,
    }
    .validate_materialized(&materialized, &[])
    .expect_err("materialized extra group must refuse");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("group count changed"))
    );

    let one_row = PublicLaneStakeIndexDemand {
        share_rows: 1,
        validator_groups: 1,
        account_clone_bytes: 0,
        account_clone_charges: 0,
        quantity_bytes: 0,
        quantity_charges: 0,
    };
    let error = one_row
        .validate_materialized(&materialized, &[])
        .expect_err("missing materialized share must refuse");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("row count changed"))
    );

    materialized[0].0.2 = 0..1;
    let key = stake_index_demand_row(LaneId::new(1), &validator, &validator).0;
    one_row
        .validate_materialized(&materialized, &[key])
        .expect("exact materialized row/group count");
}

#[test]
fn stake_index_demand_rejects_nonpartitioning_or_wrong_group_ranges() {
    let validator = stake_index_demand_account(0x78);
    let other = stake_index_demand_account(0x79);
    let key = stake_index_demand_row(LaneId::new(1), &validator, &validator).0;
    let wrong = stake_index_demand_row(LaneId::new(1), &other, &other).0;
    let mut materialized = vec![IndexedValidatorStake::new(LaneId::new(1), validator, 1)];
    materialized[0].0.2 = 1..2;
    let demand = PublicLaneStakeIndexDemand {
        share_rows: 2,
        validator_groups: 1,
        account_clone_bytes: 0,
        account_clone_charges: 0,
        quantity_bytes: 0,
        quantity_charges: 0,
    };
    let error = demand
        .validate_materialized(&materialized, &[key.clone(), key.clone()])
        .expect_err("range cannot skip the first charged key");
    assert!(matches!(error, Error::InvariantViolation(message) if message.contains("partition")));

    materialized[0].0.2 = 0..1;
    let error = PublicLaneStakeIndexDemand {
        share_rows: 1,
        validator_groups: 1,
        account_clone_bytes: 0,
        account_clone_charges: 0,
        quantity_bytes: 0,
        quantity_charges: 0,
    }
    .validate_materialized(&materialized, &[wrong])
    .expect_err("range must match its indexed validator identity");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("validator group"))
    );
}

#[test]
fn stake_index_demand_rejects_reordered_or_duplicate_flat_groups() {
    let first = stake_index_demand_account(0x81);
    let second = stake_index_demand_account(0x82);
    let mut keys = vec![
        stake_index_demand_row(LaneId::new(1), &first, &first).0,
        stake_index_demand_row(LaneId::new(1), &second, &second).0,
    ];
    keys.sort();
    let mut groups = keys
        .iter()
        .enumerate()
        .map(|(index, key)| {
            let mut group = IndexedValidatorStake::new(key.0, key.1.clone(), index);
            group.0.2 = index..index + 1;
            group
        })
        .collect::<Vec<_>>();
    let demand = PublicLaneStakeIndexDemand {
        share_rows: 2,
        validator_groups: 2,
        account_clone_bytes: 0,
        account_clone_charges: 0,
        quantity_bytes: 0,
        quantity_charges: 0,
    };
    demand
        .validate_materialized(&groups, &keys)
        .expect("canonical flat groups partition the source");
    assert!(PublicLaneStakeIndex::find_group(&groups, keys[0].0, &keys[0].1).is_some());
    assert!(PublicLaneStakeIndex::find_group(&groups, keys[1].0, &keys[1].1).is_some());
    assert!(PublicLaneStakeIndex::find_group(&groups, LaneId::new(2), &keys[0].1).is_none());

    groups.swap(0, 1);
    let error = demand
        .validate_materialized(&groups, &keys)
        .expect_err("reordered groups must fail even if each range is valid");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("canonical order"))
    );
    groups.swap(0, 1);
    let duplicate_validator = groups[0].validator().clone();
    groups[1].0.1 = duplicate_validator;
    let error = demand
        .validate_materialized(&groups, &keys)
        .expect_err("duplicate group must fail before borrowed binary search");
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains("canonical order"))
    );
}

#[test]
fn stake_index_partial_second_backing_refusal_refunds_original_pool() {
    use iroha_allocation::ChargedBufferFromChargeError;

    let share_layout = Layout::array::<PublicLaneStakeShareKey>(1).expect("one share layout");
    let group_layout = Layout::array::<IndexedValidatorStake>(1).expect("one group layout");
    let combined = share_layout.size() + group_layout.size();
    let budget = AllocationBudget::new(combined);
    let mut reservation = budget
        .try_reserve_layouts([share_layout, group_layout])
        .expect("admit exact original pool demand atomically");
    let share_charge = reservation
        .try_split(share_layout)
        .expect("share demand prepaid");
    let group_charge = reservation
        .try_split(group_layout)
        .expect("group demand prepaid");
    let share_backing =
        match ChargedBuffer::<PublicLaneStakeShareKey>::try_from_charge(1, share_charge) {
            Ok(backing) => backing,
            Err((_, error)) => panic!("first prepaid backing must allocate: {error:?}"),
        };
    let refused_group =
        match ChargedBuffer::<IndexedValidatorStake>::try_from_charge(2, group_charge) {
            Ok(_) => panic!("second backing must reject a wrong exact-layout charge"),
            Err((original_charge, error)) => {
                assert!(matches!(
                    error,
                    ChargedBufferFromChargeError::LayoutMismatch { .. }
                ));
                original_charge
            }
        };
    assert_eq!(budget.reserved_bytes(), combined);
    drop(refused_group);
    drop(share_backing);
    drop(reservation);
    assert_eq!(budget.reserved_bytes(), 0);
}

/// Build canonical original stake custody independently of its ephemeral index.
fn stake_index_quantity_state(
    validator: &AccountId,
    bonded: Quantity,
    pending: Option<Quantity>,
) -> (State, PublicLaneStakeShareKey, PublicLaneStakeShare) {
    use iroha_data_model::IntoKeyValue as _;
    let state = setup_state();
    let (key, mut share) = stake_index_demand_row(LaneId::SINGLE, validator, validator);
    share.bonded = bonded.clone();
    share.lots = [(1, share.bonded.clone())].into();
    if let Some(pending) = pending {
        let request = Hash::new(b"original index pending custody");
        share.pending_unbonds.insert(
            request,
            PublicLaneUnbonding {
                request_id: request,
                lots: [(1, pending.clone())].into(),
                amount: pending,
                release_at_ms: 1,
                slashable_through_height: 1,
                liability_release_height: 2,
            },
        );
    }
    {
        let mut accounts = state.world.accounts.block();
        let account = Account::new(validator.clone()).build(validator);
        let (id, account) = account.into_key_value();
        accounts.insert(id, account);
        accounts.commit();
        let mut validators = state.world.public_lane_validators.block();
        validators.insert(
            (LaneId::SINGLE, validator.clone()),
            PublicLaneValidatorRecord {
                lane_id: LaneId::SINGLE,
                validator: validator.clone(),
                peer_id: validator_peer_id(validator),
                stake_account: validator.clone(),
                total_stake: bonded.clone(),
                self_stake: bonded,
                metadata: Metadata::default(),
                status: PublicLaneValidatorStatus::Active,
                activation_height: 1,
                election_exit_height: None,
                deactivation_height: None,
            },
        );
        validators.commit();
        let mut shares = state.world.public_lane_stake_shares.block();
        shares.insert(key.clone(), share.clone());
        shares.commit();
    }
    (state, key, share)
}

#[test]
fn stake_index_demand_minimum_holds_one_self_bond_and_refunds_exactly() {
    let validator = stake_index_demand_account(0x9f);
    let (state, key, _) = stake_index_quantity_state(&validator, Quantity::one(), None);
    let view = state.view();
    let minimum =
        iroha_config::parameters::defaults::nexus::storage::CONSENSUS_STAKE_INDEX_MIN_BYTES;
    let short = AllocationBudget::new(minimum - 1);
    let error = match PublicLaneStakeIndex::from_world(view.world(), 1, 0, &short) {
        Ok(_) => panic!("one byte below the minimum cannot retain a unit self-bond"),
        Err(error) => error,
    };
    assert!(matches!(
        error.downcast_ref::<EvidencePreparationError>(),
        Some(EvidencePreparationError::Admission(
            iroha_allocation::AllocationRefusal::ExceedsLimit { requested_bytes, limit_bytes }
        )) if *requested_bytes == minimum && *limit_bytes == minimum - 1
    ));
    assert_eq!(short.reserved_bytes(), 0);

    let pool = AllocationBudget::new(minimum);
    let index = PublicLaneStakeIndex::from_world(view.world(), 1, 0, &pool).unwrap();
    assert_eq!(pool.reserved_bytes(), minimum);
    assert_eq!(
        index.share_keys(LaneId::SINGLE, &validator),
        std::slice::from_ref(&key)
    );
    assert_eq!(
        index.total_exposure(LaneId::SINGLE, &validator).unwrap(),
        &Quantity::one()
    );
    drop(index);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn slash_row_array_uses_only_live_rows_and_preserves_original_refusals() {
    let validator = stake_index_demand_account(0x35);
    let (state, key, share) = stake_index_quantity_state(
        &validator,
        Quantity::from(1_000_u64),
        Some(Quantity::from(9_u64)),
    );
    let view = state.view();
    let removed = (key.0, validator.clone(), stake_index_demand_account(0x36));
    let mut indexed = [key.clone(), removed];
    indexed.sort_unstable();
    let layout = Layout::new::<(PublicLaneStakeShareKey, PublicLaneStakeShare)>();
    let pool = AllocationBudget::new(layout.size());
    let read = |keys: Option<&[PublicLaneStakeShareKey]>| {
        validator_share_updates(view.world(), key.0, &validator, keys, &pool)
    };
    let held = pool.try_reserve_bytes(1).unwrap();
    let expected = pool.try_reserve(layout).unwrap_err();
    assert!(matches!(
        read(Some(&[key.clone(), key.clone()])),
        Err(Attempt::Rejected(Error::InvariantViolation(_)))
    ));
    for keys in [Some(indexed.as_slice()), None] {
        assert!(
            matches!(read(keys), Err(Attempt::Deferred(original))
                if original.allocation_refusal() == Some(&expected)),
            "HC924 slash rows must defer on the original execution pool"
        );
        assert_eq!(pool.reserved_bytes(), 1);
    }
    drop(held);
    for keys in [Some(indexed.as_slice()), None] {
        let (result, refused) =
            crate::test_allocations::refuse_one_layout_during(layout, || read(keys));
        assert!(refused);
        let Err(Attempt::Deferred(original)) = result else {
            panic!("physical refusal must leave the slash unfinished");
        };
        assert!(original.allocation_refusal().is_none());
        assert!(matches!(
            original.allocator_refusal().and_then(|cause| cause.buffer_error()),
            Some(iroha_allocation::ChargedBufferError::Allocator { requested_bytes })
                if *requested_bytes == layout.size()
        ));
        assert_eq!(pool.reserved_bytes(), 0);
        let rows = read(keys).unwrap();
        assert!(rows.belongs_to(&pool));
        assert_eq!(rows.capacity(), 1);
        assert_eq!(pool.reserved_bytes(), layout.size());
        assert_eq!(rows.as_slice(), &[(key.clone(), share.clone())]);
        drop(rows);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn stake_index_quantities_prepaid_and_borrowed_from_original_pool() {
    let validator = stake_index_demand_account(0x9a);
    let (state, key, share) = stake_index_quantity_state(
        &validator,
        Quantity::from(7_u64),
        Some(Quantity::from(5_u64)),
    );
    let view = state.view();
    let demand =
        PublicLaneStakeIndexDemand::from_rows(view.world().public_lane_stake_shares().iter(), 1, 1)
            .unwrap();
    assert_eq!(demand.quantity_charges, 4);
    assert_eq!(demand.quantity_bytes, 4 * std::mem::size_of::<usize>());
    let (_, _, _, expected_bytes) = demand.checked_retained_layouts().unwrap();
    // The pending amount adds one native word, with its descriptor already included.
    assert_eq!(
        expected_bytes,
        iroha_config::parameters::defaults::nexus::storage::CONSENSUS_STAKE_INDEX_MIN_BYTES
            + std::mem::size_of::<usize>()
    );
    let original_pool = AllocationBudget::new(expected_bytes);
    let held = original_pool.try_reserve_bytes(1).unwrap();
    let error = match PublicLaneStakeIndex::from_world(view.world(), 1, 1, &original_pool) {
        Ok(_) => panic!("one byte short cannot admit any retained index"),
        Err(error) => error,
    };
    assert!(
        matches!(error.downcast_ref::<EvidencePreparationError>(), Some(EvidencePreparationError::Admission(iroha_allocation::AllocationRefusal::Capacity { requested_bytes, .. })) if *requested_bytes == expected_bytes)
    );
    assert_eq!(original_pool.reserved_bytes(), 1);
    assert_eq!(
        view.world().public_lane_stake_shares().get(&key),
        Some(&share)
    );
    drop(held);
    let index = PublicLaneStakeIndex::from_world(view.world(), 1, 1, &original_pool).unwrap();
    assert_eq!(original_pool.reserved_bytes(), expected_bytes);
    assert_eq!(
        index.total_exposure(LaneId::SINGLE, &validator).unwrap(),
        &Quantity::from(12_u64)
    );
    let original = std::ptr::from_ref(index.total_exposure(LaneId::SINGLE, &validator).unwrap());
    for _ in 0..16 {
        assert_eq!(
            std::ptr::from_ref(index.total_exposure(LaneId::SINGLE, &validator).unwrap()),
            original
        );
        assert_eq!(original_pool.reserved_bytes(), expected_bytes);
    }
    let moved = index;
    assert_eq!(
        std::ptr::from_ref(moved.total_exposure(LaneId::SINGLE, &validator).unwrap()),
        original
    );
    assert_eq!(original_pool.reserved_bytes(), expected_bytes);
    drop(moved);
    assert_eq!(original_pool.reserved_bytes(), 0);
    assert_eq!(
        view.world().public_lane_stake_shares().get(&key),
        Some(&share)
    );
}

#[test]
fn stake_index_exposure_preserves_bonded_and_complete_pending_grouping() {
    use iroha_primitives::bigint::BigInt;
    let validator = stake_index_demand_account(0x9b);
    let delegator = stake_index_demand_account(0x9c);
    let max = Quantity::try_from_numeric(Numeric::new(
        BigInt::from_twos_bytes(&[vec![0xff; 63], vec![0x7f]].concat()).unwrap(),
        0,
    ))
    .unwrap();
    let bonded = max.checked_sub(&Quantity::one()).unwrap();
    let mut first = stake_index_demand_row(LaneId::SINGLE, &validator, &validator);
    first.1.lots = [(1, bonded.clone())].into();
    first.1.bonded = bonded;
    let mut second = stake_index_demand_row(LaneId::SINGLE, &validator, &delegator);
    second.1.bonded = Quantity::zero();
    second.1.lots.clear();
    for (ordinal, row) in [&mut first, &mut second].into_iter().enumerate() {
        let request = Hash::new(ordinal.to_le_bytes());
        row.1.pending_unbonds.insert(
            request,
            PublicLaneUnbonding {
                request_id: request,
                lots: [(1, "0.5".parse().unwrap())].into(),
                amount: "0.5".parse().unwrap(),
                release_at_ms: 1,
                slashable_through_height: 1,
                liability_release_height: 2,
            },
        );
    }
    let mut rows = [first, second];
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let demand =
        PublicLaneStakeIndexDemand::from_rows(rows.iter().map(|(key, share)| (key, share)), 2, 1)
            .unwrap();
    assert_eq!(demand.quantity_charges, 4);
    let mut sums = [QuantityAccumulator::zero(); 3];
    for (key, share) in &rows {
        aggregate_index_share(&mut sums, key, share).unwrap();
    }
    assert_eq!(
        aggregate_index_exposure(&sums)
            .unwrap()
            .try_into_quantity()
            .unwrap(),
        max
    );
    let record = PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: validator.clone(),
        peer_id: validator_peer_id(&validator),
        stake_account: validator,
        total_stake: max.checked_sub(&Quantity::one()).unwrap(),
        self_stake: max.checked_sub(&Quantity::one()).unwrap(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Active,
        activation_height: 1,
        election_exit_height: None,
        deactivation_height: None,
    };
    // Sub-nano precision is not needed to exercise a full-width intermediate.
    // No magnitude should be materialized for any of the four aggregates.
    let expected = QuantityAccumulator::from_quantity(&max);
    let allocations = crate::test_allocations::allocations_during(|| {
        let actual = slashable_exposure_from_shares(
            &record,
            rows.iter().map(|(key, share)| Ok((key, share))),
            Some(1),
        )
        .unwrap();
        assert_eq!(actual, expected);
    });
    assert_eq!(
        allocations, 0,
        "offence exposure must remain inline through the original cut"
    );
    assert!(
        max.checked_sub(&Quantity::one())
            .unwrap()
            .checked_add(&"0.5".parse().unwrap())
            .is_err(),
        "interleaving the final exposure would introduce a false rejection"
    );
}

#[test]
fn stake_index_quantity_demand_rejects_layout_count_and_bytes_overflow() {
    for demand in [
        PublicLaneStakeIndexDemand {
            share_rows: 0,
            validator_groups: 0,
            account_clone_bytes: 0,
            account_clone_charges: usize::MAX,
            quantity_bytes: 0,
            quantity_charges: 1,
        },
        PublicLaneStakeIndexDemand {
            share_rows: 1,
            validator_groups: 1,
            account_clone_bytes: 0,
            account_clone_charges: 0,
            quantity_bytes: usize::MAX,
            quantity_charges: 4,
        },
    ] {
        assert!(demand.checked_retained_layouts().is_err());
    }
}

#[test]
fn stake_index_exposure_overflow_preserves_canonical_index_and_read_refusal() {
    use iroha_primitives::bigint::BigInt;
    let validator = stake_index_demand_account(0x9d);
    let max = Quantity::try_from_numeric(Numeric::new(
        BigInt::from_twos_bytes(&[vec![0xff; 63], vec![0x7f]].concat()).unwrap(),
        0,
    ))
    .unwrap();
    assert!(max.checked_add(&Quantity::one()).is_err());
    let (state, key, share) = stake_index_quantity_state(&validator, max, Some(Quantity::one()));
    let view = state.view();
    let demand =
        PublicLaneStakeIndexDemand::from_rows(view.world().public_lane_stake_shares().iter(), 1, 1)
            .expect("individually canonical aggregates still form a valid index");
    assert_eq!(demand.quantity_charges, 4);
    assert_eq!(demand.quantity_bytes, 2 * 64 + std::mem::size_of::<usize>());
    let (_, _, _, bytes) = demand.checked_retained_layouts().unwrap();
    let budget = AllocationBudget::new(bytes);
    let index = PublicLaneStakeIndex::from_world(view.world(), 1, 1, &budget).unwrap();
    assert_eq!(budget.reserved_bytes(), bytes);
    assert_eq!(
        index.share_keys(LaneId::SINGLE, &validator),
        std::slice::from_ref(&key)
    );
    assert!(matches!(
        index.total_exposure(LaneId::SINGLE, &validator),
        Err(Error::Math(MathError::Overflow))
    ));
    let absent = stake_index_demand_account(0x9e);
    assert_eq!(
        index.total_exposure(LaneId::SINGLE, &absent).unwrap(),
        &Quantity::zero()
    );
    assert_eq!(
        view.world().public_lane_stake_shares().get(&key),
        Some(&share)
    );
    drop(index);
    assert_eq!(budget.reserved_bytes(), 0);
}
