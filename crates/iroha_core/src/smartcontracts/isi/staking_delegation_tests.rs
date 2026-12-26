use iroha_data_model::nexus::DelegationContract;

fn commission_only_fixture_terms() -> Metadata {
    let mut terms = Metadata::default();
    terms.insert(DelegationContract::COMMISSION.parse().unwrap(), 0_u32);
    terms
}

// Baseline validators sign an inclusive ceiling of 1,000 XOR.
pub(crate) fn delegation_fixture_terms() -> Metadata {
    let mut terms = commission_only_fixture_terms();
    terms.insert(
        DelegationContract::LIMIT.parse().unwrap(),
        1_000_000_000_000_u64,
    );
    terms
}

fn activate_commission_only_registrations(state: &State) {
    crate::runtime::activate_additions_for_testing(
        &state.world,
        crate::runtime::catalog::additions::STAKING_COMMISSION.module,
    )
    .expect("select commission-only registrations");
}

#[test]
fn registration_requires_the_selected_delegation_contract() {
    for (commission_only, rejected, reason) in [
        (
            false,
            commission_only_fixture_terms(),
            "requires both capacity and operator commission",
        ),
        (
            true,
            delegation_fixture_terms(),
            "delegation limits are unsupported",
        ),
    ] {
        let state = setup_state();
        if commission_only {
            activate_commission_only_registrations(&state);
        }
        let mut block = state.block(block_header_with_height(1));
        let mut tx = block.transaction_for_callback_testing();
        let lane = LaneId::new(7);
        let (owner, _, _, definition) = prepare_accounts(&mut tx);
        let error = RegisterPublicLaneValidator::new(
            lane,
            owner.clone(),
            validator_peer_id(&owner),
            owner.clone(),
            1_000_u64.into(),
            rejected,
            fixture_registration_plan(&tx, lane, &owner, Quantity::from(1_000_u64)),
        )
        .execute(&owner, &mut tx)
        .unwrap_err();
        assert!(error.to_string().contains(reason), "{error}");
        assert!(
            tx.world
                .public_lane_validators
                .get(&(lane, owner.clone()))
                .is_none()
        );
        assert_eq!(
            tx.world
                .assets
                .get(&AssetId::new(definition, owner))
                .unwrap()
                .as_ref(),
            &Quantity::from(10_000_u64),
        );
    }
}

#[test]
fn nomination_requires_bilateral_consent_and_minimum_and_allows_top_ups_during_withdrawal() {
    for (commission_only, contract) in [
        (false, Metadata::default()),
        (false, delegation_fixture_terms()),
        (true, commission_only_fixture_terms()),
    ] {
        let state = setup_state();
        if commission_only {
            activate_commission_only_registrations(&state);
        }
        let mut policy = staking_fixture_npos_policy(3);
        policy.min_nomination_bond = 100_u64.into();
        let mut world = state.world.block();
        world
            .set_parameter_for_testing(Parameter::Custom(policy.into_custom_parameter()))
            .unwrap();
        world.commit();
        let mut block = state.block(block_header_with_height(1));
        let mut tx = block.transaction_for_callback_testing();
        let lane = LaneId::new(7);
        let (owner, staker, _, definition) = prepare_accounts(&mut tx);
        RegisterPublicLaneValidator::new(
            lane,
            owner.clone(),
            validator_peer_id(&owner),
            owner.clone(),
            1000_u64.into(),
            contract.clone(),
            fixture_registration_plan(&tx, lane, &owner, Quantity::from(1000_u64)),
        )
        .execute(&owner, &mut tx)
        .unwrap();
        let bond = |tx: &mut StateTransaction<'_, '_>, amount: u64, metadata| {
            BondPublicLaneStake {
                lane_id: lane,
                validator: owner.clone(),
                staker: staker.clone(),
                amount: amount.into(),
                monetary_plan: fixture_bond_plan(tx, lane, &owner, &staker, Quantity::from(amount)),
                metadata,
            }
            .execute(&staker, tx)
        };
        let source = AssetId::new(definition, staker.clone());
        if contract.is_empty() {
            let error = bond(&mut tx, 100, delegation_fixture_terms()).unwrap_err();
            assert!(error.to_string().contains("not opted"), "{error}");
            assert_eq!(
                tx.world.assets.get(&source).unwrap().as_ref(),
                &Quantity::from(10_000_u64)
            );
            continue;
        }
        let mut wrong_rate = contract.clone();
        wrong_rate.insert(DelegationContract::COMMISSION.parse().unwrap(), 10_u32);
        let mut wrong_limit = contract.clone();
        wrong_limit.insert(
            DelegationContract::LIMIT.parse().unwrap(),
            1_000_000_000_001_u64,
        );
        let other_contract = if commission_only {
            delegation_fixture_terms()
        } else {
            commission_only_fixture_terms()
        };
        for terms in [wrong_rate, wrong_limit, other_contract, Metadata::default()] {
            assert!(
                bond(&mut tx, 100, terms)
                    .unwrap_err()
                    .to_string()
                    .contains("exact delegation terms")
            );
        }
        assert!(
            bond(&mut tx, 99, contract.clone())
                .unwrap_err()
                .to_string()
                .contains("minimum nomination")
        );
        bond(&mut tx, 1000, contract.clone()).unwrap();
        let release = tx.block_unix_timestamp_ms();
        let withdraw = |amount: u64, at| SchedulePublicLaneUnbond {
            lane_id: lane,
            validator: owner.clone(),
            staker: staker.clone(),
            amount: amount.into(),
            request_id: Hash::new("partial withdrawal"),
            release_at_ms: at,
        };
        assert!(
            withdraw(901, release)
                .execute(&staker, &mut tx)
                .unwrap_err()
                .to_string()
                .contains("minimum nomination")
        );
        assert!(withdraw(900, u64::MAX).execute(&staker, &mut tx).is_err());
        assert!(withdraw(900, release).execute(&owner, &mut tx).is_err());
        withdraw(900, release).execute(&staker, &mut tx).unwrap();
        let top_up = if commission_only {
            // This single top-up exceeds u64::MAX in XOR minor units.
            let amount = 20_000_000_000_u64;
            Mint::asset_quantity(amount, source.clone())
                .execute(&ALICE_ID, &mut tx)
                .unwrap();
            bond(&mut tx, amount, contract).unwrap();
            amount
        } else {
            // Pending delegated principal remains in custody and consumes the cap.
            let error = bond(&mut tx, 1, contract).unwrap_err();
            assert!(error.to_string().contains("signed capacity"), "{error}");
            0
        };
        assert_eq!(
            tx.world.assets.get(&source).unwrap().as_ref(),
            &Quantity::from(9_000_u64)
        );
        let share = tx
            .world
            .public_lane_stake_shares
            .get(&stake_key(lane, &owner, &staker))
            .unwrap();
        assert_eq!(share.bonded, Quantity::from(top_up + 100));
        assert_eq!(
            share.pending_unbonds[&Hash::new("partial withdrawal")].amount,
            Quantity::from(900_u64)
        );
    }
}

#[test]
fn zero_self_bond_retires_and_operator_can_only_return_matured_principal_to_its_owner() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 3);
    let lane = LaneId::new(7);
    let mut block = state.block(new_block_with_height_and_time(1, 0).as_ref().header());
    let mut tx = block.transaction_for_callback_testing();
    let (owner, staker, _, definition) = prepare_accounts(&mut tx);
    RegisterPublicLaneValidator::new(
        lane,
        owner.clone(),
        validator_peer_id(&owner),
        owner.clone(),
        1000_u64.into(),
        delegation_fixture_terms(),
        fixture_registration_plan(&tx, lane, &owner, Quantity::from(1000_u64)),
    )
    .execute(&owner, &mut tx)
    .unwrap();
    BondPublicLaneStake {
        lane_id: lane,
        validator: owner.clone(),
        staker: staker.clone(),
        amount: 100_u64.into(),
        monetary_plan: fixture_bond_plan(&tx, lane, &owner, &staker, Quantity::from(100_u64)),
        metadata: delegation_fixture_terms(),
    }
    .execute(&staker, &mut tx)
    .unwrap();
    let withdraw = |who: &AccountId, amount: u64| SchedulePublicLaneUnbond {
        lane_id: lane,
        validator: owner.clone(),
        staker: who.clone(),
        amount: amount.into(),
        request_id: Hash::new("whole stake exit"),
        release_at_ms: 0,
    };
    withdraw(&owner, 1000).execute(&owner, &mut tx).unwrap();
    let key = (lane, owner.clone());
    assert!(matches!(
        tx.world.public_lane_validators.get(&key).unwrap().status,
        PublicLaneValidatorStatus::Exiting(_)
    ));
    assert!(withdraw(&staker, 100).execute(&owner, &mut tx).is_err());
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(new_block_with_height_and_time(8, 0).as_ref().header());
    let mut tx = block.transaction_for_callback_testing();
    set_fixture_xor_identity(&mut tx, &definition);
    let refund = |tx: &StateTransaction<'_, '_>, who: &AccountId| {
        let request_id = Hash::new("whole stake exit");
        FinalizePublicLaneUnbond {
            lane_id: lane,
            validator: owner.clone(),
            staker: who.clone(),
            request_id,
            monetary_plan: fixture_unbond_plan(tx, lane, &owner, who, request_id),
        }
    };
    refund(&tx, &owner).execute(&owner, &mut tx).unwrap();
    assert!(withdraw(&staker, 1).execute(&owner, &mut tx).is_err());
    withdraw(&staker, 100).execute(&owner, &mut tx).unwrap();
    assert!(refund(&tx, &staker).execute(&owner, &mut tx).is_err());
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(new_block_with_height_and_time(14, 0).as_ref().header());
    let mut tx = block.transaction_for_callback_testing();
    set_fixture_xor_identity(&mut tx, &definition);
    let mut redirected = refund(&tx, &staker);
    redirected.monetary_plan.destination_asset = AssetId::new(definition.clone(), owner.clone());
    assert!(redirected.execute(&owner, &mut tx).is_err());
    refund(&tx, &staker).execute(&owner, &mut tx).unwrap();
    for who in [&staker, &owner] {
        assert_eq!(
            tx.world
                .assets
                .get(&AssetId::new(definition.clone(), who.clone()))
                .unwrap()
                .as_ref(),
            &Quantity::from(10_000_u64)
        );
    }
    assert!(tx.world.public_lane_validators.get(&key).is_none());
    assert!(tx.world.public_lane_stake_custody.get(&key).is_none());
}

#[test]
fn matured_nomination_returns_while_signed_incumbent_self_stake_remains_held() {
    let lane = LaneId::SINGLE;
    let (chain, _, escrow) = signed_incumbent_custody(delegation_fixture_terms());
    let state = chain.state();
    let owner = escrow.account().clone();
    let staker = ALICE_ID.clone();
    let source = AssetId::new(escrow.definition().clone(), staker.clone());
    let key = (lane, owner.clone());
    let request_id = Hash::new("each owner schedules the same amount");
    let amount = Quantity::from(100_u64);
    let pending = |tx: &StateTransaction<'_, '_>, who: &AccountId| {
        tx.world
            .public_lane_stake_shares
            .get(&stake_key(lane, &owner, who))
            .unwrap()
            .pending_unbonds[&request_id]
            .clone()
    };
    let original = {
        let mut block = state.block(original_staking_header(state));
        let mut tx = block.transaction_for_callback_testing();
        Mint::asset_quantity(100_u64, source.clone())
            .execute(&staker, &mut tx)
            .unwrap();
        BondPublicLaneStake {
            lane_id: lane,
            validator: owner.clone(),
            staker: staker.clone(),
            amount: amount.clone(),
            monetary_plan: fixture_bond_plan(&tx, lane, &owner, &staker, &amount),
            metadata: delegation_fixture_terms(),
        }
        .execute(&staker, &mut tx)
        .unwrap();
        for who in [&owner, &staker] {
            SchedulePublicLaneUnbond {
                lane_id: lane,
                validator: owner.clone(),
                staker: who.clone(),
                amount: amount.clone(),
                request_id,
                release_at_ms: tx.block_unix_timestamp_ms(),
            }
            .execute(who, &mut tx)
            .unwrap();
        }
        let original = pending(&tx, &staker);
        assert_eq!(original.lots, [(3, amount.clone())].into());
        assert_eq!(
            pending(&tx, &owner).liability_release_height,
            original.liability_release_height
        );
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        original
    };
    // Exercise the application guard on both sides of the actual computed
    // release. Committee-certificate application has its own renewal test.
    let release = original.liability_release_height;
    for height in [release - 1, release] {
        let mut block = state.block(
            new_block_with_height_and_time(height, original.release_at_ms)
                .as_ref()
                .header(),
        );
        let mut tx = block.transaction_for_callback_testing();
        let record = tx.world.public_lane_validators.get(&key).unwrap();
        assert!(has_global_committee_obligation(&tx, record));
        let withdrawal =
            |tx: &StateTransaction<'_, '_>, who: &AccountId| FinalizePublicLaneUnbond {
                lane_id: lane,
                validator: owner.clone(),
                staker: who.clone(),
                request_id,
                monetary_plan: fixture_unbond_plan(tx, lane, &owner, who, request_id),
            };
        let request = withdrawal(&tx, &staker);
        if height < release {
            let err = request.execute(&staker, &mut tx).unwrap_err();
            assert_eq!(
                err,
                Error::InvariantViolation(
                    format!("unbond request remains slashable through the pre-transaction effects at block height {release}").into()
                )
            );
            assert_eq!(pending(&tx, &staker), original);
            assert_eq!(
                tx.world.public_lane_stake_reserves.get(&escrow),
                Some(&Quantity::from(10_100_u64))
            );
            continue;
        }
        let err = withdrawal(&tx, &owner)
            .execute(&owner, &mut tx)
            .unwrap_err();
        assert!(err.to_string().contains("committee obligations"), "{err}");
        request.clone().execute(&staker, &mut tx).unwrap();
        assert!(request.execute(&staker, &mut tx).is_err());
        assert_eq!(tx.world.assets.get(&source).unwrap().as_ref(), &amount);
        assert_eq!(
            tx.world.assets.get(&escrow).unwrap().as_ref(),
            &Quantity::from(10_000_u64)
        );
        assert_eq!(
            tx.world.public_lane_stake_custody.get(&key),
            Some(&(escrow.clone(), Quantity::from(10_000_u64)))
        );
        assert_eq!(
            tx.world.public_lane_stake_reserves.get(&escrow),
            Some(&Quantity::from(10_000_u64))
        );
        assert_eq!(pending(&tx, &owner).amount, amount);
        assert!(
            tx.world
                .public_lane_stake_shares
                .get(&stake_key(lane, &owner, &staker))
                .is_none()
        );
    }
}

#[test]
fn pending_parameter_reduction_cannot_admit_a_subminimum_nomination() {
    let state = setup_state();
    let mut policy = staking_fixture_npos_policy(3);
    policy.min_nomination_bond = Quantity::from(25_u64);
    let mut world = state.world.block();
    world
        .set_parameter_for_testing(Parameter::Custom(policy.clone().into_custom_parameter()))
        .unwrap();
    world.commit();
    let mut block = state.block(block_header_with_height(2));
    let mut tx = block.transaction_for_callback_testing();
    policy.min_nomination_bond = Quantity::one();
    tx.world
        .set_parameter_for_testing(Parameter::Custom(policy.into_custom_parameter()))
        .unwrap();
    assert_eq!(
        delegation::admission_policy(&mut tx)
            .unwrap()
            .min_nomination_bond,
        Quantity::from(25_u64)
    );
    assert!(delegation::check_floor(&mut tx, &Quantity::one()).is_err());
    delegation::check_floor(&mut tx, &Quantity::zero())
        .expect("the complete exit remains available");
}
