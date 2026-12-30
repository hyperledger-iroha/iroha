// Exact observed monetary plans for the staking execution fixtures.
// These helpers only construct signed inputs; execution must independently verify them.

#[test]
fn genesis_monetary_scope_requires_exact_height_without_npos_parameters() {
    // Author the original component fixture without optional NPoS parameters;
    // an already retained policy cannot be made mutable just for this control.
    let (mut world, nexus) = staking_fixture_world_and_nexus();
    world
        .set_parameter_for_testing(
            crate::sumeragi::test_chain::crypto_fixture_policy()
                .into_parameter()
                .expect("canonical fixture crypto policy"),
        )
        .expect("original fixture crypto policy");
    world
        .set_parameter_for_testing(Parameter::Custom(
            committed_staking_fixture_policy()
                .into_custom_parameter()
                .expect("canonical fixture monetary policy"),
        ))
        .expect("original fixture monetary policy");
    let state = State::new_with_nexus_for_testing(world, nexus, LiveQueryStore::start_test());
    let mut genesis = state.block(block_header_with_height(1));
    let stx = genesis.transaction_for_callback_testing();
    assert!(
        stx.world
            .sumeragi_npos_parameters()
            .expect("original policy decoder completes")
            .is_none()
    );
    assert!(effects::validate_plan_context(&stx, &PublicLaneMonetaryScopeV1::Genesis, 1).is_ok());
    for invalid_height in [0, 2] {
        let error = effects::validate_plan_context(
            &stx,
            &PublicLaneMonetaryScopeV1::Genesis,
            invalid_height,
        )
        .expect_err("genesis consent must expire at its exact height");
        assert!(error.to_string().contains("genesis height"));
    }
    let error = effects::validate_plan_context(
        &stx,
        &PublicLaneMonetaryScopeV1::Network(*stx.network_id()),
        1,
    )
    .expect_err("network consent still requires a committed epoch schedule");
    assert!(
        error
            .to_string()
            .contains("committed NPoS epoch parameters")
    );

    drop(stx);
    drop(genesis);
    let mut next_block = state.block(block_header_with_height(2));
    let next_stx = next_block.transaction_for_callback_testing();
    let error = effects::validate_plan_context(&next_stx, &PublicLaneMonetaryScopeV1::Genesis, 2)
        .expect_err("genesis scope must not authorize a later block");
    assert!(
        error
            .to_string()
            .contains("authenticated genesis or network scope")
    );
}

fn fixture_transfer_plan(
    stx: &StateTransaction<'_, '_>,
    source_asset: AssetId,
    destination_asset: AssetId,
    amount: Quantity,
    precondition: PublicLaneMonetaryPreconditionV1,
) -> PublicLaneMonetaryPlanV1 {
    PublicLaneMonetaryPlanV1 {
        network_scope: PublicLaneMonetaryScopeV1::Network(*stx.network_id()),
        valid_until_height: stx.block_height(),
        source_asset,
        destination_asset,
        amount,
        precondition,
    }
}

pub fn fixture_registration_plan(
    stx: &StateTransaction<'_, '_>,
    lane: LaneId,
    staker: &AccountId,
    amount: impl std::borrow::Borrow<Quantity>,
) -> PublicLaneMonetaryPlanV1 {
    let context = stake_context(
        &stx.world,
        stx.staking_monetary_policy()
            .expect("original fixture monetary policy"),
        staker,
    )
    .expect("fixture configured registration custody");
    fixture_transfer_plan(
        stx,
        context.staker_asset,
        context.escrow_asset,
        amount.borrow().clone(),
        PublicLaneMonetaryPreconditionV1::Registration(PublicLaneMonetaryRegistrationV1 {
            activation_height: scheduled_validator_eligibility_height(
                stx,
                lane,
                stx.block_height(),
                None,
            )
            .expect("fixture election height"),
        }),
    )
}

pub fn fixture_bond_plan(
    stx: &StateTransaction<'_, '_>,
    lane: LaneId,
    validator: &AccountId,
    staker: &AccountId,
    amount: impl std::borrow::Borrow<Quantity>,
) -> PublicLaneMonetaryPlanV1 {
    let context = stake_context(
        &stx.world,
        stx.staking_monetary_policy()
            .expect("original fixture monetary policy"),
        staker,
    )
    .expect("fixture configured bond custody");
    let record = stx
        .world
        .public_lane_validators
        .get(&(lane, validator.clone()))
        .expect("fixture validator tenure");
    fixture_transfer_plan(
        stx,
        context.staker_asset,
        context.escrow_asset,
        amount.borrow().clone(),
        PublicLaneMonetaryPreconditionV1::Bond(PublicLaneMonetaryBondV1 {
            activation_height: record.activation_height,
            peer_id: record.peer_id.clone(),
        }),
    )
}

pub fn fixture_unbond_plan(
    stx: &StateTransaction<'_, '_>,
    lane: LaneId,
    validator: &AccountId,
    staker: &AccountId,
    request_id: impl std::borrow::Borrow<Hash>,
) -> PublicLaneMonetaryPlanV1 {
    let source = stx
        .world
        .public_lane_stake_custody
        .get(&(lane, validator.clone()))
        .expect("fixture retained withdrawal custody")
        .0
        .clone();
    let destination =
        AssetId::with_scope(source.definition().clone(), staker.clone(), *source.scope());
    let record = stx
        .world
        .public_lane_validators
        .get(&(lane, validator.clone()))
        .expect("fixture validator tenure");
    let request = stx
        .world
        .public_lane_stake_shares
        .get(&stake_key(lane, validator, staker))
        .expect("fixture withdrawal share")
        .pending_unbonds
        .get(request_id.borrow())
        .expect("fixture pending withdrawal");
    fixture_transfer_plan(
        stx,
        source,
        destination,
        request.amount.clone(),
        PublicLaneMonetaryPreconditionV1::Unbond(PublicLaneMonetaryUnbondV1 {
            activation_height: record.activation_height,
            request_hash: public_lane_unbonding_commitment(request)
                .expect("fixture withdrawal commitment"),
        }),
    )
}

pub fn fixture_slash_plan(
    stx: &StateTransaction<'_, '_>,
    lane: LaneId,
    validator: &AccountId,
    offence_height: u64,
    amount: impl std::borrow::Borrow<Quantity>,
) -> PublicLaneMonetaryPlanV1 {
    let source = stx
        .world
        .public_lane_stake_custody
        .get(&(lane, validator.clone()))
        .expect("fixture retained slash custody")
        .0
        .clone();
    let receiver = stx
        .staking_monetary_policy()
        .expect("original fixture slash receiver")
        .slash_sink_account_id
        .clone();
    let destination = AssetId::with_scope(source.definition().clone(), receiver, *source.scope());
    let record = stx
        .world
        .public_lane_validators
        .get(&(lane, validator.clone()))
        .expect("fixture validator tenure");
    let mut exposure = Quantity::zero();
    for (_, share) in stx
        .world
        .public_lane_stake_shares
        .iter()
        .filter(|(key, share)| {
            key.0 == lane && &key.1 == validator && public_lane_stake_share_matches_key(key, share)
        })
    {
        for (_, lot) in share.lots.range(..=offence_height) {
            exposure = exposure.checked_add(lot).expect("fixture bonded exposure");
        }
        for pending in share
            .pending_unbonds
            .values()
            .filter(|pending| offence_height <= pending.slashable_through_height)
        {
            for (_, lot) in pending.lots.range(..=offence_height) {
                exposure = exposure.checked_add(lot).expect("fixture pending exposure");
            }
        }
    }
    fixture_transfer_plan(
        stx,
        source,
        destination,
        amount.borrow().clone(),
        PublicLaneMonetaryPreconditionV1::Slash(PublicLaneMonetarySlashV1 {
            activation_height: record.activation_height,
            slashable_exposure: exposure,
        }),
    )
}

#[test]
fn registration_rejects_changed_signed_monetary_fields_without_custody_writes() {
    let state = setup_state();
    let mut block = state.block(block_header_with_height(1));
    let mut stx = block.transaction_for_callback_testing();
    let (validator, recipient, escrow, definition) = prepare_accounts(&mut stx);
    let lane = LaneId::new(42);
    let instruction = RegisterPublicLaneValidator::new(
        lane,
        validator.clone(),
        validator_peer_id(&validator),
        validator.clone(),
        Quantity::from(1_000_u64),
        Metadata::default(),
        fixture_registration_plan(&stx, lane, &validator, Quantity::from(1_000_u64)),
    );
    let source = AssetId::new(definition.clone(), validator.clone());
    let destination = AssetId::new(definition.clone(), escrow);
    let balance = stx.world.assets.get(&source).cloned();
    for mutation in 0..7 {
        let mut altered = instruction.clone();
        match mutation {
            0 => {
                altered.monetary_plan.network_scope = PublicLaneMonetaryScopeV1::Network(
                    iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                        Hash::new("different fixture genesis"),
                    )),
                )
            }
            1 => altered.monetary_plan.valid_until_height = 0,
            2 => {
                altered.monetary_plan.valid_until_height = stx.block_height()
                    + stx
                        .world
                        .sumeragi_npos_parameters()
                        .expect("original policy decoder completes")
                        .unwrap()
                        .epoch_length_blocks
                        .get()
                    + 1
            }
            3 => {
                altered.monetary_plan.source_asset =
                    AssetId::new(definition.clone(), recipient.clone())
            }
            4 => {
                altered.monetary_plan.destination_asset =
                    AssetId::new(definition.clone(), recipient.clone())
            }
            5 => altered.monetary_plan.amount = Quantity::from(999_u64),
            6 => {
                altered.monetary_plan.precondition = PublicLaneMonetaryPreconditionV1::Registration(
                    PublicLaneMonetaryRegistrationV1 {
                        activation_height: 2,
                    },
                )
            }
            _ => unreachable!(),
        }
        let error = altered
            .execute(&validator, &mut stx)
            .expect_err("changed plan must reject");
        assert!(
            error.to_string().contains("monetary plan"),
            "mutation {mutation}: {error}"
        );
        assert_eq!(stx.world.assets.get(&source), balance.as_ref());
        assert!(stx.world.assets.get(&destination).is_none());
        assert!(
            stx.world
                .public_lane_validators
                .get(&(lane, validator.clone()))
                .is_none()
        );
        assert!(
            stx.world
                .public_lane_stake_custody
                .get(&(lane, validator.clone()))
                .is_none()
        );
        assert!(
            stx.world
                .public_lane_stake_reserves
                .get(&destination)
                .is_none()
        );
    }
    instruction
        .execute(&validator, &mut stx)
        .expect("unchanged exact plan must register");
}

// Retain the independently reviewed removal owner separately from the
// originally absent optional-policy scenario above. No mutable projection is exposed.
#[test]
fn prepared_optional_npos_removal_preserves_monetary_owners_and_exact_genesis_scope() {
    let state = setup_state();
    let mut genesis = state.block(block_header_with_height(1));
    let mut stx = genesis.transaction_for_callback_testing();
    // This explicit component fixture removes only the optional epoch schedule.
    // The source-bound production preparation retains every initialized monetary policy.
    let budget = stx
        .world
        .sccp_committee_generations
        .allocation_budget()
        .clone();
    let original_parameters = stx.world.parameters.get().clone();
    assert!(
        stx.world
            .sumeragi_npos_parameters()
            .expect("the original fixture explicitly authors its optional schedule")
            .is_some()
    );
    let prepared = stx
        .world
        .parameters
        .get()
        .prepare_custom_removal(&SumeragiNposParameters::parameter_id(), &budget)
        .expect("original fixture pool admits optional schedule removal");
    let successor = prepared
        .into_successor(stx.world.parameters.get(), &budget)
        .map_err(|(_prepared, original)| original)
        .expect("the optional schedule successor matches the exact fixture source");
    *stx.world.parameters.get_mut() = successor;
    assert!(stx.world.parameters.get().belongs_to(&budget));
    assert_eq!(
        stx.world.parameters.get().root_fees(),
        original_parameters.root_fees()
    );
    assert_eq!(
        stx.world.parameters.get().staking_policy(),
        original_parameters.staking_policy()
    );
    assert!(
        stx.world
            .sumeragi_npos_parameters()
            .expect("original policy decoder completes")
            .is_none()
    );
    assert!(effects::validate_plan_context(&stx, &PublicLaneMonetaryScopeV1::Genesis, 1).is_ok());
    for invalid_height in [0, 2] {
        let error = effects::validate_plan_context(
            &stx,
            &PublicLaneMonetaryScopeV1::Genesis,
            invalid_height,
        )
        .expect_err("genesis consent must expire at its exact height");
        assert!(error.to_string().contains("genesis height"));
    }
    let error = effects::validate_plan_context(
        &stx,
        &PublicLaneMonetaryScopeV1::Network(*stx.network_id()),
        1,
    )
    .expect_err("network consent still requires a committed epoch schedule");
    assert!(
        error
            .to_string()
            .contains("committed NPoS epoch parameters")
    );

    drop(stx);
    drop(genesis);
    let mut next_block = state.block(block_header_with_height(2));
    let next_stx = next_block.transaction_for_callback_testing();
    let error = effects::validate_plan_context(&next_stx, &PublicLaneMonetaryScopeV1::Genesis, 2)
        .expect_err("genesis scope must not authorize a later block");
    assert!(
        error
            .to_string()
            .contains("authenticated genesis or network scope")
    );
}
