// Exact custody protection through deposits, pending withdrawals and configuration drift.

fn register_custody_fixture(
    stx: &mut StateTransaction<'_, '_>,
    lane: LaneId,
    amount: u64,
) -> (AccountId, AccountId, AssetId) {
    let (delegator, _) = gen_account_in("nexus");
    register_custody_fixture_with_delegator(stx, lane, amount, delegator)
}

fn register_custody_fixture_with_delegator(
    stx: &mut StateTransaction<'_, '_>,
    lane: LaneId,
    amount: u64,
    delegator: AccountId,
) -> (AccountId, AccountId, AssetId) {
    let (validator, delegator, escrow, definition) =
        prepare_accounts_with_delegator(stx, delegator);
    RegisterPublicLaneValidator {
        monetary_plan: fixture_registration_plan(stx, lane, &validator, Quantity::from(amount)),
        lane_id: lane,
        peer_id: validator_peer_id(&validator),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(amount),
        metadata: Metadata::default(),
    }
    .execute(&validator, stx)
    .expect("register backed staking custody");
    let asset = AssetId::new(definition, escrow);
    assert_eq!(
        stx.world
            .public_lane_stake_custody
            .get(&(lane, validator.clone())),
        Some(&(asset.clone(), Quantity::from(amount)))
    );
    assert_eq!(
        stx.world.public_lane_stake_reserves.get(&asset),
        Some(&Quantity::from(amount))
    );
    (validator, delegator, asset)
}

#[test]
fn staking_custody_blocks_generic_debits_of_bonded_and_pending_funds() {
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_fastpq_testing(Hash::prehashed([0xC4; Hash::LENGTH]));
    let lane = LaneId::new(17);
    let (validator, recipient, asset) = register_custody_fixture(&mut stx, lane, 1_000);
    let custody = stx
        .world
        .public_lane_stake_custody
        .get(&(lane, validator.clone()))
        .cloned();
    for pending in [false, true] {
        if pending {
            SchedulePublicLaneUnbond {
                lane_id: lane,
                validator: validator.clone(),
                staker: validator.clone(),
                request_id: Hash::new("custody-protected-pending"),
                amount: Quantity::from(400_u64),
                release_at_ms: stx.block_unix_timestamp_ms(),
            }
            .execute(&validator, &mut stx)
            .unwrap();
        }
        let transfer = iroha_data_model::isi::Transfer::asset_quantity(
            asset.clone(),
            Quantity::one(),
            recipient.clone(),
        );
        for error in [
            transfer.execute(asset.account(), &mut stx).unwrap_err(),
            Burn::asset_quantity(1_u64, asset.clone())
                .execute(asset.account(), &mut stx)
                .unwrap_err(),
        ] {
            assert!(
                error.to_string().contains("reserved public-lane"),
                "{error}"
            );
        }
        assert_eq!(
            stx.world.assets.get(&asset).unwrap().as_ref(),
            &Quantity::from(1_000_u64)
        );
        assert_eq!(
            stx.world
                .public_lane_stake_custody
                .get(&(lane, validator.clone()))
                .cloned(),
            custody
        );
        assert_eq!(
            stx.world.public_lane_stake_reserves.get(&asset),
            Some(&Quantity::from(1_000_u64))
        );
    }
    let share = stx
        .world
        .public_lane_stake_shares
        .get(&stake_key(lane, &validator, &validator))
        .unwrap();
    assert_eq!(share.bonded, Quantity::from(600_u64));
    assert_eq!(
        share.pending_unbonds[&Hash::new("custody-protected-pending")].amount,
        Quantity::from(400_u64)
    );
    Mint::asset_quantity(25_u64, asset.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    iroha_data_model::isi::Transfer::asset_quantity(
        asset.clone(),
        Quantity::from(25_u64),
        recipient,
    )
    .execute(asset.account(), &mut stx)
    .expect("unreserved funds above the custody floor remain transferable");
    assert_eq!(
        stx.world.assets.get(&asset).unwrap().as_ref(),
        &Quantity::from(1_000_u64)
    );
}

#[test]
fn staking_reserve_checks_aggregate_batch_debits() {
    use iroha_data_model::isi::{TransferAssetBatch, TransferAssetBatchEntry};
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_fastpq_testing(Hash::prehashed([0xB6; Hash::LENGTH]));
    let lane = LaneId::new(17);
    let (validator, recipient, asset) = register_custody_fixture(&mut stx, lane, 150);
    Mint::asset_quantity(50_u64, asset.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let batch = TransferAssetBatch::new(vec![
        TransferAssetBatchEntry::with_leg_id(
            "one",
            asset.account().clone(),
            recipient.clone(),
            asset.definition().clone(),
            30_u32,
        ),
        TransferAssetBatchEntry::with_leg_id(
            "two",
            asset.account().clone(),
            recipient,
            asset.definition().clone(),
            30_u32,
        ),
    ]);
    let error = batch.execute(asset.account(), &mut stx).unwrap_err();
    assert!(
        error.to_string().contains("reserved public-lane"),
        "{error}"
    );
    assert_eq!(
        stx.world.assets.get(&asset).unwrap().as_ref(),
        &Quantity::from(200_u64)
    );
    assert_eq!(
        stx.world.public_lane_stake_reserves.get(&asset),
        Some(&Quantity::from(150_u64))
    );
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&(lane, validator)),
        Some(&(asset, Quantity::from(150_u64)))
    );
}

/// One real incumbent holds its own escrow. The signed registration determines
/// whether other accounts can contribute to that same reserve.
fn signed_incumbent_custody(
    metadata: Metadata,
) -> (
    crate::sumeragi::test_chain::CertifiedTestChain,
    KeyPair,
    AssetId,
) {
    signed_incumbent_with_limits(metadata, 0, nonzero!(256_u32))
}

fn signed_incumbent_with_limits(
    metadata: Metadata,
    free_xor: u32,
    max_shares: std::num::NonZeroU32,
) -> (
    crate::sumeragi::test_chain::CertifiedTestChain,
    KeyPair,
    AssetId,
) {
    let (config, key, asset) =
        incumbent_custody_config(metadata, free_xor, max_shares, Quantity::one());
    let chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
        .expect("original signed custody registration");
    (chain, key, asset)
}

fn incumbent_custody_config(
    metadata: Metadata,
    free_xor: u32,
    max_shares: std::num::NonZeroU32,
    base_fee: Quantity,
) -> (
    crate::sumeragi::test_chain::TestChainConfig,
    KeyPair,
    AssetId,
) {
    use crate::sumeragi::test_chain::TestChainConfig;
    use iroha_data_model::{
        nexus::PublicLaneMonetaryPlanV1, parameter::system::SumeragiConsensusMode,
    };
    let validator_key = KeyPair::from_seed(vec![0xD9; 32], Algorithm::Ed25519);
    let validator = AccountId::new(validator_key.public_key().clone());
    let lane = LaneId::SINGLE;
    let nexus = iroha_config::parameters::actual::Nexus::default();
    let mut staking = committed_staking_fixture_policy();
    staking.stake_escrow_account_id = validator.clone();
    staking.max_stake_shares_per_validator = max_shares;
    let definition = staking.stake_asset_id.clone();
    let asset = AssetId::new(definition.clone(), validator.clone());
    let world = World::with_assets(
        [Domain::new(DomainId::try_new("nexus", "universal").unwrap()).build(&ALICE_ID)],
        [
            Account::new(ALICE_ID.clone()).build(&ALICE_ID),
            Account::new(validator.clone()).build(&validator),
            // A policy change after genesis must name a registered slash sink.
            Account::new(staking.slash_sink_account_id.clone())
                .build(&staking.slash_sink_account_id),
        ],
        [AssetDefinition::new(
            definition,
            "Staked XOR",
            iroha_primitives::numeric::NumericSpec::fractional(9),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(&ALICE_ID)],
        [Asset::new(
            asset.clone(),
            Quantity::from(10_000_u64 + u64::from(free_xor)),
        )],
        [],
    );
    let mut validators = (0x61..=0x64)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    validators.sort_by_key(|key| PeerId::new(key.public_key().clone()));
    let peer = PeerId::new(validators[0].public_key().clone());
    let mut config = TestChainConfig::new(world, 0);
    let staking_id = PublicLaneStakingPolicy::parameter_id();
    let authored = config.genesis_parameters.iter_mut().find(|parameter| {
        matches!(parameter, Parameter::Custom(custom) if custom.id() == &staking_id)
    }).expect("fixture constructor authors exactly one original staking policy");
    *authored = Parameter::Custom(staking.into_custom_parameter().unwrap());
    config.validator_keys = Some(validators);
    config.consensus_mode = SumeragiConsensusMode::Npos;
    config.nexus = Some(nexus.clone());
    let mut fees = nexus.fees.clone();
    fees.fee_asset_id = asset.definition().clone();
    fees.base_fee = base_fee;
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    config
        .genesis_parameters
        .push(Parameter::Custom(fees.into_custom_parameter().unwrap()));
    config.genesis_parameters.push(Parameter::Custom(
        SumeragiNposParameters::default().into_custom_parameter(),
    ));
    config.genesis_instructions.push(
        RegisterPublicLaneValidator::new(
            lane,
            validator.clone(),
            peer,
            validator.clone(),
            Quantity::from(10_000_u64),
            metadata,
            PublicLaneMonetaryPlanV1::genesis_registration(
                asset.clone(),
                asset.clone(),
                Quantity::from(10_000_u64),
            ),
        )
        .into(),
    );
    (config, validator_key, asset)
}

#[test]
fn staking_queue_holds_only_the_free_xor_above_a_signed_incumbent_bond() {
    use crate::{queue::Queue, tx::AcceptedTransaction};
    use iroha_data_model::{
        isi::Log,
        level::Level,
        nexus::FeeRejectionCode,
        transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
    };
    use iroha_primitives::time::TimeSource;

    let (chain, key, asset) =
        signed_incumbent_with_limits(Metadata::default(), 1, nonzero!(256_u32));
    let clock = TimeSource::new_system();
    let queue = Queue::test(iroha_config::parameters::actual::Queue::default(), &clock);
    let state = chain.state();
    let signed = |message: &str| {
        let tx = TransactionBuilder::new_with_time_source(
            chain.network_id(),
            asset.account().clone(),
            &clock,
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    asset.definition().clone(),
                    Quantity::one(),
                )],
                None,
            ),
        )
        .with_instructions([Log::new(Level::INFO, message.to_owned())])
        .sign(key.private_key());
        let parameters = state.transaction_admission_parameters();
        AcceptedTransaction::accept_with_time_source(
            tx,
            &chain.network_id(),
            parameters.sumeragi().max_clock_drift(),
            parameters.transaction(),
            parameters.require_crypto_policy().unwrap(),
            &clock,
        )
        .unwrap()
    };
    queue.push(signed("first"), state.view()).unwrap();
    let refused = queue.push(signed("second"), state.view()).unwrap_err();
    assert!(matches!(
        refused.err,
        crate::queue::Error::NexusFeeAdmissionRejected {
            code: FeeRejectionCode::AuthorityPayerInsufficient,
            ref reason,
        } if reason.contains("live queue reservations")
    ));
    assert_eq!(queue.active_len(), 1);
    // Removing the first local hold frees precisely one fee for the same
    // refused input. Neither admission nor eviction may mutate the ledger.
    queue.clear_all();
    queue.push(*refused.tx, state.view()).unwrap();
    let view = state.view();
    assert_eq!(
        view.world().public_lane_stake_reserves().get(&asset),
        Some(&Quantity::from(10_000_u64))
    );
    assert_eq!(
        view.world().assets().get(&asset).unwrap().as_ref(),
        &Quantity::from(10_001_u64)
    );
}

#[test]
fn staking_same_account_bond_cannot_reuse_held_custody() {
    use iroha_data_model::transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder,
    };

    let (chain, validator_key, asset) = signed_incumbent_custody(Metadata::default());
    let validator = asset.account().clone();
    let lane = LaneId::SINGLE;
    let nexus = iroha_config::parameters::actual::Nexus::default();
    let state = chain.state();
    let (before, share_before) = {
        let view = state.view();
        (
            view.world()
                .public_lane_validators()
                .get(&(lane, validator.clone()))
                .unwrap()
                .clone(),
            view.world()
                .public_lane_stake_shares()
                .get(&stake_key(lane, &validator, &validator))
                .unwrap()
                .clone(),
        )
    };
    assert!(matches!(
        before.status,
        PublicLaneValidatorStatus::PendingActivation(_)
    ));
    // Enter the original block's pristine stage before its activation sweep.
    // This preserves the regression's promotion-in-rejected-transaction rollback
    // check while the registration itself comes from authenticated signed genesis.
    let proposal = chain.proposal(Some(2), Vec::new());
    let _block = state
        .block_with_pristine_stage(proposal.header(), |state_block| {
            let key = (lane, validator.clone());
            let share_key = stake_key(lane, &validator, &validator);
            let instruction = {
                let mut stx = state_block.transaction_for_callback_testing();
                *stx.nexus = nexus.clone();
                let monetary_plan =
                    fixture_bond_plan(&stx, lane, &validator, &validator, Quantity::one());
                BondPublicLaneStake {
                    monetary_plan,
                    lane_id: lane,
                    validator: validator.clone(),
                    staker: validator.clone(),
                    amount: Quantity::one(),
                    metadata: Metadata::default(),
                }
            };
            {
                let mut stx = state_block
                    .transaction_for_fastpq_testing(Hash::prehashed([0xC5; Hash::LENGTH]));
                *stx.nexus = nexus.clone();
                let error = crate::executor::Executor::Initial
                    .execute_instruction(&mut stx, &validator, &instruction.clone().into())
                    .unwrap_err();
                assert!(
                    matches!(
                        &error,
                        iroha_data_model::executor::ValidationFail::InstructionFailed(
                            Error::InvariantViolation(message)
                        ) if message.contains("unreserved custody")
                    ),
                    "{error:?}"
                );
                assert_eq!(
                    stx.world.public_lane_validators.get(&key).unwrap().status,
                    PublicLaneValidatorStatus::Active,
                    "the rejected overlay includes the eligible lifecycle promotion"
                );
                // The executor rejects this transaction after its lifecycle write;
                // dropping the StateTransaction rolls that write back.
            }
            assert!(state_block.drain_transfer_transcripts().is_empty());
            let mut stx =
                state_block.transaction_for_fastpq_testing(Hash::prehashed([0xC6; Hash::LENGTH]));
            *stx.nexus = nexus;
            assert_eq!(stx.world.public_lane_validators.get(&key), Some(&before));
            assert_eq!(
                stx.world.public_lane_stake_shares.get(&share_key),
                Some(&share_before)
            );
            assert_eq!(
                stx.world.public_lane_stake_custody.get(&key),
                Some(&(asset.clone(), Quantity::from(10_000_u64)))
            );
            assert_eq!(
                stx.world.public_lane_stake_reserves.get(&asset),
                Some(&Quantity::from(10_000_u64))
            );
            assert_eq!(
                stx.world.assets.get(&asset).unwrap().as_ref(),
                &Quantity::from(10_000_u64)
            );
            assert_eq!(stx.pending_transfer_transcript_count_for_testing(), 0);

            // A signature covering one XOR does not make held principal available
            // for the fee. The same signature is admissible with one free XOR.
            let signed = TransactionBuilder::new(
                *stx.network_id(),
                validator.clone(),
                FeePaymentIntent::authority(
                    vec![FeeChargeLimit::new(
                        FeeChargeKind::Nexus,
                        asset.definition().clone(),
                        Quantity::one(),
                    )],
                    None,
                ),
            )
            .with_instructions([instruction.clone()])
            .sign(validator_key.private_key());
            let require_free_fee = |stx: &mut StateTransaction<'_, '_>| {
                assert!(matches!(
                    crate::executor::validate_transaction_fee_admission(
                        stx,
                        &crate::executor::ExecutionFeeInput::new(&signed),
                    ),
                    Err(iroha_data_model::executor::ValidationFail::NotPermitted(reason))
                        if reason.contains("is insufficient")
                ));
            };
            require_free_fee(&mut stx);
            Mint::asset_quantity(1_u64, asset.clone())
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            crate::executor::validate_transaction_fee_admission(
                &mut stx,
                &crate::executor::ExecutionFeeInput::new(&signed),
            )
            .expect("independent fee funding meets the exact signed limit");
            instruction
                .execute(&validator, &mut stx)
                .expect("same-account bonding may reserve newly supplied free funds");
            require_free_fee(&mut stx);
            let after = stx.world.public_lane_validators.get(&key).unwrap();
            assert_eq!(after.total_stake, Quantity::from(10_001_u64));
            assert_eq!(after.self_stake, Quantity::from(10_001_u64));
            assert_eq!(
                stx.world
                    .public_lane_stake_shares
                    .get(&share_key)
                    .unwrap()
                    .bonded,
                Quantity::from(10_001_u64)
            );
            assert_eq!(
                stx.world.public_lane_stake_custody.get(&key),
                Some(&(asset.clone(), Quantity::from(10_001_u64)))
            );
            assert_eq!(
                stx.world.public_lane_stake_reserves.get(&asset),
                Some(&Quantity::from(10_001_u64))
            );
            assert_eq!(
                stx.world.assets.get(&asset).unwrap().as_ref(),
                &Quantity::from(10_001_u64)
            );
            Ok::<(), core::convert::Infallible>(())
        })
        .unwrap();
}

#[test]
fn staking_failed_slash_restores_exact_custody_preimages() {
    let (receiver, _) = gen_account_in("nexus");
    let mut policy = committed_staking_fixture_policy();
    policy.slash_sink_account_id = receiver.clone();
    let state = setup_state_with_staking_policy(policy);
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_fastpq_testing(Hash::prehashed([0xC1; Hash::LENGTH]));
    let lane = LaneId::new(17);
    let (validator, sink, asset) =
        register_custody_fixture_with_delegator(&mut stx, lane, 1_000, receiver);
    RegisterPublicLaneValidator {
        monetary_plan: fixture_registration_plan(&stx, lane, &sink, Quantity::from(500_u64)),
        lane_id: lane,
        peer_id: validator_peer_id(&sink),
        validator: sink.clone(),
        stake_account: sink.clone(),
        initial_stake: Quantity::from(500_u64),
        metadata: Metadata::default(),
    }
    .execute(&sink, &mut stx)
    .expect("second validator shares the same exact escrow asset");

    let key = (lane, validator.clone());
    let share_key = stake_key(lane, &validator, &validator);
    let validator_before = stx.world.public_lane_validators.get(&key).unwrap().clone();
    let share_before = stx
        .world
        .public_lane_stake_shares
        .get(&share_key)
        .unwrap()
        .clone();
    let custody_before = stx.world.public_lane_stake_custody.get(&key).cloned();
    let reserve_before = stx.world.public_lane_stake_reserves.get(&asset).cloned();
    let funding = stx.world.assets.get(&asset).unwrap().clone();
    let nexus = stx.nexus.clone();
    stx.apply();
    state_block.drain_transfer_transcripts();
    let mut stx = state_block.transaction_for_fastpq_testing(Hash::new(b"rejected-custody-slash"));
    *stx.nexus = nexus.clone();
    stx.world.assets.remove(asset.clone());
    let instruction = SlashPublicLaneValidator {
        monetary_plan: fixture_slash_plan(&stx, lane, &(validator), 1, Quantity::from(100_u64)),
        lane_id: lane,
        validator,
        offence_height: 1,
        slash_id: Hash::new("failed-custody-slash"),
        amount: Quantity::from(100_u64),
        reason_code: "custody-regression".to_owned(),
        metadata: Metadata::default(),
    };
    let error = instruction
        .clone()
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(matches!(error, Error::Find(FindError::Asset(_))), "{error}");
    drop(stx);
    assert!(state_block.drain_transfer_transcripts().is_empty());
    let mut stx = state_block.transaction_for_fastpq_testing(Hash::new(b"retried-custody-slash"));
    *stx.nexus = nexus;
    assert_eq!(stx.world.assets.get(&asset), Some(&funding));
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&key).cloned(),
        custody_before
    );
    assert_eq!(
        stx.world.public_lane_stake_reserves.get(&asset).cloned(),
        reserve_before
    );
    assert_eq!(
        stx.world.public_lane_validators.get(&key),
        Some(&validator_before)
    );
    assert_eq!(
        stx.world.public_lane_stake_shares.get(&share_key),
        Some(&share_before)
    );
    instruction.execute(&ALICE_ID, &mut stx).unwrap();
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&key),
        Some(&(asset.clone(), Quantity::from(900_u64)))
    );
    assert_eq!(
        stx.world.public_lane_stake_reserves.get(&asset),
        Some(&Quantity::from(1_400_u64))
    );
    assert_eq!(
        stx.world.assets.get(&asset).unwrap().as_ref(),
        &Quantity::from(1_400_u64)
    );
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&(lane, sink)),
        Some(&(asset, Quantity::from(500_u64)))
    );
}

#[test]
fn staking_failed_mature_unbond_restores_exact_custody_preimages() {
    for withdrawal in [400_u64, 1_000_u64] {
        let mut state = setup_state();
        set_epoch_length(&mut state, 3);
        let lane = LaneId::new(17);
        let request_id = Hash::new("failed-custody-unbond");
        let (validator, asset, release_at_ms, release_height, nexus) = {
            let block = new_block();
            let mut state_block = state.block(block.as_ref().header());
            let mut stx = state_block.transaction_for_callback_testing();
            let (validator, _, asset) = register_custody_fixture(&mut stx, lane, 1_000);
            let release_at_ms = stx.block_unix_timestamp_ms();
            SchedulePublicLaneUnbond {
                lane_id: lane,
                validator: validator.clone(),
                staker: validator.clone(),
                request_id,
                amount: Quantity::from(withdrawal),
                release_at_ms,
            }
            .execute(&validator, &mut stx)
            .unwrap();
            let release_height = stx
                .world
                .public_lane_stake_shares
                .get(&stake_key(lane, &validator, &validator))
                .unwrap()
                .pending_unbonds[&request_id]
                .liability_release_height;
            let nexus = stx.nexus.clone();
            stx.apply();
            state_block.commit_world_overlay_for_testing().unwrap();
            (validator, asset, release_at_ms, release_height, nexus)
        };
        let block = new_block_with_height_and_time(release_height, release_at_ms);
        let mut state_block = state.block(block.as_ref().header());
        let mut stx =
            state_block.transaction_for_fastpq_testing(Hash::prehashed([0xC2; Hash::LENGTH]));
        *stx.nexus = nexus.clone();
        let key = (lane, validator.clone());
        let share_key = stake_key(lane, &validator, &validator);
        let share_before = stx
            .world
            .public_lane_stake_shares
            .get(&share_key)
            .unwrap()
            .clone();
        let custody_before = stx.world.public_lane_stake_custody.get(&key).cloned();
        let reserve_before = stx.world.public_lane_stake_reserves.get(&asset).cloned();
        let funding = stx.world.assets.remove(asset.clone()).unwrap();
        let instruction = FinalizePublicLaneUnbond {
            monetary_plan: fixture_unbond_plan(&stx, lane, &validator, &validator, request_id),
            lane_id: lane,
            validator: validator.clone(),
            staker: validator.clone(),
            request_id,
        };
        let error = instruction
            .clone()
            .execute(&validator, &mut stx)
            .unwrap_err();
        assert!(matches!(error, Error::Find(FindError::Asset(_))), "{error}");
        // Check before rollback. A discarded child would hide an early debit.
        assert_eq!(
            stx.world.public_lane_stake_custody.get(&key),
            custody_before.as_ref()
        );
        assert_eq!(
            stx.world.public_lane_stake_reserves.get(&asset),
            reserve_before.as_ref()
        );
        assert_eq!(
            stx.world.public_lane_stake_shares.get(&share_key),
            Some(&share_before)
        );
        assert_eq!(
            stx.world.public_lane_stake_shares.touched_entries().len(),
            0
        );
        drop(stx);
        assert!(state_block.drain_transfer_transcripts().is_empty());
        let mut stx =
            state_block.transaction_for_fastpq_testing(Hash::new(b"retried-custody-unbond"));
        *stx.nexus = nexus;
        assert_eq!(stx.world.assets.get(&asset), Some(&funding));
        assert_eq!(
            stx.world.public_lane_stake_custody.get(&key).cloned(),
            custody_before
        );
        assert_eq!(
            stx.world.public_lane_stake_reserves.get(&asset).cloned(),
            reserve_before
        );
        assert_eq!(
            stx.world.public_lane_stake_shares.get(&share_key),
            Some(&share_before)
        );
        instruction.execute(&validator, &mut stx).unwrap();
        let remaining = Quantity::from(1_000_u64 - withdrawal);
        let mut expected = share_before;
        assert!(expected.pending_unbonds.remove(&request_id).is_some());
        assert_eq!(
            stx.world.public_lane_stake_shares.get(&share_key),
            (!remaining.is_zero()).then_some(&expected)
        );
        if remaining.is_zero() {
            assert!(stx.world.public_lane_stake_custody.get(&key).is_none());
            assert!(stx.world.public_lane_stake_reserves.get(&asset).is_none());
            assert!(stx.world.assets.get(&asset).is_none());
        } else {
            assert_eq!(
                stx.world.public_lane_stake_custody.get(&key),
                Some(&(asset.clone(), remaining.clone()))
            );
            assert_eq!(
                stx.world.public_lane_stake_reserves.get(&asset),
                Some(&remaining)
            );
            assert_eq!(stx.world.assets.get(&asset).unwrap().as_ref(), &remaining);
        }
    }
}

#[test]
fn staking_unbond_uses_original_custody_after_committed_and_pending_policy_changes() {
    for pending_policy_change in [false, true] {
        let mut state = setup_state();
        set_epoch_length(&mut state, 3);
        let lane = LaneId::new(17);
        let request_id = Hash::new("custody-drift-unbond");
        let (validator, replacement, asset, release_at_ms, release_height, nexus) = {
            let block = new_block();
            let mut state_block = state.block(block.as_ref().header());
            let mut stx = state_block.transaction_for_callback_testing();
            let (validator, replacement, asset) = register_custody_fixture(&mut stx, lane, 1_000);
            let release_at_ms = stx.block_unix_timestamp_ms();
            SchedulePublicLaneUnbond {
                lane_id: lane,
                validator: validator.clone(),
                staker: validator.clone(),
                request_id,
                amount: Quantity::from(400_u64),
                release_at_ms,
            }
            .execute(&validator, &mut stx)
            .unwrap();
            let release_height = stx
                .world
                .public_lane_stake_shares
                .get(&stake_key(lane, &validator, &validator))
                .unwrap()
                .pending_unbonds[&request_id]
                .liability_release_height;
            let nexus = stx.nexus.clone();
            stx.apply();
            state_block.commit_world_overlay_for_testing().unwrap();
            (
                validator,
                replacement,
                asset,
                release_at_ms,
                release_height,
                nexus,
            )
        };
        // A published successor redirects only future deposits. Existing custody
        // remains bound to its original exact asset and account.
        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
            .expect("funded parameter fixture block");
        let mut successor = parameters.require_staking_policy().unwrap().clone();
        successor.stake_escrow_account_id = replacement.clone();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(successor.into_custom_parameter().unwrap()),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        parameters.commit();
        let block = new_block_with_height_and_time(release_height, release_at_ms);
        let mut state_block = state.block(block.as_ref().header());
        let mut stx =
            state_block.transaction_for_fastpq_testing(Hash::prehashed([0xC3; Hash::LENGTH]));
        *stx.nexus = nexus;
        let key = (lane, validator.clone());
        let custody_before = stx.world.public_lane_stake_custody.get(&key).cloned();
        let error = BondPublicLaneStake {
            monetary_plan: fixture_bond_plan(&stx, lane, &validator, &validator, Quantity::one()),
            lane_id: lane,
            validator: validator.clone(),
            staker: validator.clone(),
            amount: Quantity::one(),
            metadata: Metadata::default(),
        }
        .execute(&validator, &mut stx)
        .unwrap_err();
        assert!(error.to_string().contains("retained custody"), "{error}");
        assert_eq!(
            stx.world.public_lane_stake_custody.get(&key).cloned(),
            custody_before
        );
        if pending_policy_change {
            let mut pending = stx.staking_monetary_policy().unwrap().clone();
            pending.stake_escrow_account_id = ALICE_ID.clone();
            pending.stake_asset_id = AssetDefinitionId::derive_from_components(
                DomainId::try_new("nexus", "universal").unwrap(),
                "future-stake".parse().unwrap(),
            );
            stx.world
                .set_parameter_for_testing(Parameter::Custom(
                    pending.into_custom_parameter().unwrap(),
                ))
                .unwrap();
        }
        FinalizePublicLaneUnbond {
            monetary_plan: fixture_unbond_plan(&stx, lane, &validator, &validator, request_id),
            lane_id: lane,
            validator: validator.clone(),
            staker: validator.clone(),
            request_id,
        }
        .execute(&validator, &mut stx)
        .unwrap();
        assert_eq!(
            stx.world.assets.get(&asset).unwrap().as_ref(),
            &Quantity::from(600_u64)
        );
        assert_eq!(
            stx.world
                .assets
                .get(&AssetId::new(asset.definition().clone(), validator))
                .unwrap()
                .as_ref(),
            &Quantity::from(9_400_u64)
        );
        assert_eq!(
            stx.world
                .assets
                .get(&AssetId::new(asset.definition().clone(), replacement))
                .unwrap()
                .as_ref(),
            &Quantity::from(10_000_u64)
        );
        assert_eq!(
            stx.world.public_lane_stake_custody.get(&key),
            Some(&(asset.clone(), Quantity::from(600_u64)))
        );
        assert_eq!(
            stx.world.public_lane_stake_reserves.get(&asset),
            Some(&Quantity::from(600_u64))
        );
    }
}

#[test]
fn staking_mode_owner_change_rejects_pending_custody_without_blocking_withdrawal() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 3);
    let lane = LaneId::new(17);
    let request_id = Hash::new("custody-mode-change-unbond");
    let (validator, asset, before, share_before, release_at_ms, release_height, nexus) = {
        let block = new_block();
        let mut state_block = state.block(block.as_ref().header());
        let mut stx = state_block.transaction_for_callback_testing();
        let (validator, _, asset) = register_custody_fixture(&mut stx, lane, 1_000);
        let release_at_ms = stx.block_unix_timestamp_ms();
        SchedulePublicLaneUnbond {
            lane_id: lane,
            validator: validator.clone(),
            staker: validator.clone(),
            request_id,
            amount: Quantity::from(400_u64),
            release_at_ms,
        }
        .execute(&validator, &mut stx)
        .unwrap();
        let before = stx
            .world
            .public_lane_validators
            .get(&(lane, validator.clone()))
            .unwrap()
            .clone();
        let share_before = stx
            .world
            .public_lane_stake_shares
            .get(&stake_key(lane, &validator, &validator))
            .unwrap()
            .clone();
        let release_height = share_before.pending_unbonds[&request_id].liability_release_height;
        let nexus = stx.nexus.clone();
        stx.apply();
        state_block.commit_world_overlay_for_testing().unwrap();
        (
            validator,
            asset,
            before,
            share_before,
            release_at_ms,
            release_height,
            nexus,
        )
    };
    let mut attempted = state.nexus_snapshot();
    attempted.staking.public_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::AdminManaged;
    let error = state
        .set_nexus(attempted)
        .expect_err("normal reconfiguration must preserve a live staking owner");
    assert!(
        matches!(
            &error,
            crate::state::LaneLifecycleError::UnsafeRetirement { lane: rejected, reason }
                if *rejected == lane && reason.contains("canonical owner reset or change")
        ),
        "{error}"
    );
    assert_eq!(
        state.nexus_snapshot().staking.public_validator_mode,
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected
    );

    let block = new_block_with_height_and_time(release_height, release_at_ms);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction_for_fastpq_testing(Hash::prehashed([0xC7; Hash::LENGTH]));
    *stx.nexus = nexus;
    let key = (lane, validator.clone());
    let share_key = stake_key(lane, &validator, &validator);
    let destination = AssetId::new(asset.definition().clone(), validator.clone());
    assert_eq!(stx.world.public_lane_validators.get(&key), Some(&before));
    assert_eq!(
        stx.world.public_lane_stake_shares.get(&share_key),
        Some(&share_before)
    );
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&key),
        Some(&(asset.clone(), Quantity::from(1_000_u64)))
    );
    assert_eq!(
        stx.world.public_lane_stake_reserves.get(&asset),
        Some(&Quantity::from(1_000_u64))
    );
    assert_eq!(
        stx.world.assets.get(&asset).unwrap().as_ref(),
        &Quantity::from(1_000_u64)
    );
    assert_eq!(
        stx.world.assets.get(&destination).unwrap().as_ref(),
        &Quantity::from(9_000_u64)
    );
    FinalizePublicLaneUnbond {
        monetary_plan: fixture_unbond_plan(&stx, lane, &validator, &validator, request_id),
        lane_id: lane,
        validator: validator.clone(),
        staker: validator.clone(),
        request_id,
    }
    .execute(&validator, &mut stx)
    .expect("the retained staking mode must still allow matured withdrawals");
    assert_eq!(
        stx.world.public_lane_stake_custody.get(&key),
        Some(&(asset.clone(), Quantity::from(600_u64)))
    );
    assert_eq!(
        stx.world.public_lane_stake_reserves.get(&asset),
        Some(&Quantity::from(600_u64))
    );
    assert_eq!(
        stx.world.assets.get(&asset).unwrap().as_ref(),
        &Quantity::from(600_u64)
    );
    assert_eq!(
        stx.world.assets.get(&destination).unwrap().as_ref(),
        &Quantity::from(9_400_u64)
    );
    let share = stx.world.public_lane_stake_shares.get(&share_key).unwrap();
    assert_eq!(share.bonded, Quantity::from(600_u64));
    assert!(share.pending_unbonds.is_empty());
}
