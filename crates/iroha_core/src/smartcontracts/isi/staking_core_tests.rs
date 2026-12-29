// Same-scope regression coverage extracted to keep the parent source budget bounded.

#[test]
fn checked_keypair_helpers_preserve_requested_algorithm() {
    staking_exact_check!(eq => checked_keypair().algorithm(),Algorithm::default());
    staking_exact_check!(eq => checked_keypair_with_algorithm(Algorithm::Ed25519).algorithm(),Algorithm::Ed25519);
    staking_exact_check!(eq => checked_keypair_with_algorithm(Algorithm::BlsNormal).algorithm(),Algorithm::BlsNormal);
}

#[test]
fn staking_amount_boundary_rejects_negative_and_zero_values() {
    staking_exact_check!(bool => Quantity::try_from_numeric(Numeric::new(-1_i32,0)).is_err(),"negative signed values must not enter the nominal stake domain");

    let error = ensure_positive_amount(&Quantity::zero(), "stake amount")
        .expect_err("zero stake amount must be rejected");
    staking_exact_check!(bool => matches!(error,Error::InvariantViolation(_)));
}

#[test]
fn finalize_pending_activations_skips_non_owner_shared_universal_dataspace_rows() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 3);
    let mut state_block = state.block(block_header_with_height(7));
    let mut stx = state_block.transaction();
    let (owner_validator, sibling_validator, _, _) = prepare_accounts(&mut stx);
    let owner_lane = LaneId::SINGLE;
    let sibling_lane = LaneId::new(1);
    set_transaction_lane_catalog(
        &mut stx,
        shared_universal_staking_lane_catalog(sibling_lane, "pending-shared-staking-sibling"),
    );
    insert_validator_record_for_key(
        &mut stx,
        owner_lane,
        owner_lane,
        &owner_validator,
        PublicLaneValidatorStatus::PendingActivation(2),
        Quantity::from(1_000_u64),
    );
    insert_validator_record_for_key(
        &mut stx,
        sibling_lane,
        sibling_lane,
        &sibling_validator,
        PublicLaneValidatorStatus::PendingActivation(2),
        Quantity::from(1_000_u64),
    );

    finalize_pending_activations(&mut stx).expect("activation pass should complete");
    let owner = stx
        .world
        .public_lane_validators()
        .get(&(owner_lane, owner_validator))
        .expect("canonical owner validator remains present");
    staking_exact_check!(bool => matches!(owner.status,PublicLaneValidatorStatus::Active));
    let sibling = stx
        .world
        .public_lane_validators()
        .get(&(sibling_lane, sibling_validator))
        .expect("non-owner sibling validator remains present");
    staking_exact_check!(bool => matches!(sibling.status,PublicLaneValidatorStatus::PendingActivation(2)));
    staking_exact_check!(eq => sibling.activation_epoch,None);
    staking_exact_check!(eq => sibling.activation_height,None);
}

#[test]
fn out_of_order_sibling_lane_rewards_preserve_canonical_owner_reward_epoch() {
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let owner_lane = LaneId::SINGLE;
    let serviced_lane = LaneId::new(1);
    let (_sink, validator, reward_asset, _) = configure_reward_fixture(&mut stx, owner_lane, 500);
    stx.world
        .public_lane_validators
        .get_mut(&(owner_lane, validator.clone()))
        .expect("canonical owner validator")
        .status = PublicLaneValidatorStatus::Active;
    set_transaction_lane_catalog(
        &mut stx,
        shared_universal_staking_lane_catalog(serviced_lane, "reward-serviced-sibling"),
    );

    let validator_share = PublicLaneRewardShare {
        account: validator.clone(),
        role: PublicLaneRewardRole::Validator,
        amount: Quantity::from(25_u64),
    };
    RecordPublicLaneRewards {
        lane_id: owner_lane,
        epoch: 10,
        reward_asset: reward_asset.clone(),
        total_reward: Quantity::from(25_u64),
        shares: vec![validator_share.clone()],
        metadata: Metadata::default(),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect("the canonical lane may first record its later epoch");
    RecordPublicLaneRewards {
        lane_id: serviced_lane,
        epoch: 5,
        reward_asset,
        total_reward: Quantity::from(25_u64),
        shares: vec![validator_share],
        metadata: Metadata::default(),
    }
    .execute(&ALICE_ID, &mut stx)
    .expect("a serviced sibling may record rewards for the shared validator cohort");

    staking_exact_check!(bool => stx.world.public_lane_rewards.get(&(serviced_lane,5)).is_some(),"the reward ledger remains keyed to the serviced lane");
    staking_exact_check!(eq => stx.world.public_lane_validators.get(&(owner_lane,validator.clone())).expect("canonical owner validator after reward").last_reward_epoch,Some(10),"an older sibling-lane epoch must not regress the shared validator marker");
    staking_exact_check!(bool => stx.world.public_lane_validators.get(&(serviced_lane,validator)).is_none(),"reward recording must not create a sibling stake projection");
}

#[test]
fn register_rejects_non_owner_shared_universal_dataspace_before_stake_moves() {
    let state = setup_state();
    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let (validator, _, escrow, asset_definition) = prepare_accounts(&mut stx);
    let owner_lane = LaneId::SINGLE;
    let sibling_lane = LaneId::new(1);
    set_transaction_lane_catalog(
        &mut stx,
        shared_universal_staking_lane_catalog(sibling_lane, "shared-staking-sibling"),
    );
    staking_exact_check!(eq => stx.staking_authority_lane(sibling_lane),Some(owner_lane));

    let validator_asset = AssetId::new(asset_definition.clone(), validator.clone());
    let escrow_asset = AssetId::new(asset_definition, escrow);
    let validator_balance_before = stx
        .world
        .assets
        .get(&validator_asset)
        .expect("validator stake balance")
        .as_ref()
        .clone();
    let escrow_balance_before = stx
        .world
        .assets
        .get(&escrow_asset)
        .map(|asset| asset.as_ref().clone());
    let err = RegisterPublicLaneValidator {
        lane_id: sibling_lane,
        peer_id: validator_peer_id(&validator),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect_err("a non-owner sibling must not create a second stake projection");

    staking_exact_check!(bool => matches!(err,Error::InvalidParameter(InvalidParameterError::SmartContract(message))if message.contains("staking owner is lane")));
    staking_exact_check!(eq => stx.world.assets.get(&validator_asset).expect("validator stake balance after rejection").as_ref(),&validator_balance_before);
    staking_exact_check!(eq => stx.world.assets.get(&escrow_asset).map(|asset|asset.as_ref().clone()),escrow_balance_before);
    staking_exact_check!(bool => stx.world.public_lane_validators.get(&(sibling_lane,validator.clone())).is_none());
    staking_exact_check!(bool => stx.world.public_lane_stake_shares.get(&(sibling_lane,validator.clone(),validator)).is_none());
}

fn new_block() -> crate::block::CommittedBlock {
    let (_leader_public_key, leader_private_key) = checked_keypair().into_parts();
    ValidBlock::new_dummy_and_modify_header(&leader_private_key, |h| {
        h.set_height(NonZeroU64::new(1).unwrap());
    })
    .commit_unchecked()
    .unpack(|_| {})
}

fn seed_test_call_hash(state_transaction: &mut StateTransaction<'_, '_>, byte: u8) {
    state_transaction.tx_call_hash = Some(Hash::prehashed([byte; Hash::LENGTH]));
}

fn block_header_with_height(height: u64) -> iroha_data_model::block::BlockHeader {
    let mut header = new_block().as_ref().header();
    header.set_height(NonZeroU64::new(height).expect("non-zero height"));
    header
}

fn new_block_with_height(height: u64) -> crate::block::CommittedBlock {
    let (_leader_public_key, leader_private_key) = checked_keypair().into_parts();
    ValidBlock::new_dummy_and_modify_header(&leader_private_key, |h| {
        h.set_height(NonZeroU64::new(height).expect("non-zero height"));
    })
    .commit_unchecked()
    .unpack(|_| {})
}

fn new_block_with_height_and_time(
    height: u64,
    creation_time_ms: u64,
) -> crate::block::CommittedBlock {
    let (_leader_public_key, leader_private_key) = checked_keypair().into_parts();
    ValidBlock::new_dummy_and_modify_header(&leader_private_key, |h| {
        h.set_height(NonZeroU64::new(height).expect("non-zero height"));
        h.creation_time_ms = creation_time_ms;
    })
    .commit_unchecked()
    .unpack(|_| {})
}

fn record_block_commit(state_block: &mut StateBlock<'_>, block: &crate::block::CommittedBlock) {
    let topology = state_block.commit_topology.get().clone();
    let _ = state_block.apply_without_execution(block, topology);
}

fn setup_state() -> State {
    let mut nexus = iroha_config::parameters::actual::Nexus {
        enabled: true,
        ..Default::default()
    };
    nexus.lane_catalog = staking_test_lane_catalog();
    nexus.dataspace_catalog = iroha_data_model::nexus::DataSpaceCatalog::new(
        nexus
            .lane_catalog
            .lanes()
            .iter()
            .map(|lane| iroha_data_model::nexus::DataSpaceMetadata {
                id: lane.dataspace_id,
                alias: if lane.dataspace_id == DataSpaceId::UNIVERSAL {
                    "universal".to_owned()
                } else {
                    format!("staking-test-dataspace-{}", lane.dataspace_id.as_u64())
                },
                description: None,
                fault_tolerance: 1,
            })
            .collect(),
    )
    .expect("staking test dataspace catalog should match its lanes");
    State::new_with_nexus_for_testing(World::default(), nexus, LiveQueryStore::start_test())
}

fn staking_test_lane_catalog() -> LaneCatalog {
    let lane_count = NonZeroU32::new(256).expect("non-zero lane count");
    let lanes = (0..lane_count.get())
        .map(|id| {
            let lane_id = LaneId::new(id);
            LaneConfig {
                id: lane_id,
                dataspace_id: if lane_id == LaneId::SINGLE {
                    DataSpaceId::UNIVERSAL
                } else {
                    DataSpaceId::new(u64::from(id))
                },
                alias: if lane_id == LaneId::SINGLE {
                    "default".to_string()
                } else {
                    format!("staking-test-lane-{id}")
                },
                ..LaneConfig::default()
            }
        })
        .collect();
    LaneCatalog::new(lane_count, lanes).expect("valid staking test lane catalog")
}

fn set_transaction_lane_catalog(stx: &mut StateTransaction<'_, '_>, lane_catalog: LaneCatalog) {
    stx.nexus.lane_catalog = lane_catalog;
    stx.nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&stx.nexus.lane_catalog);
}

fn shared_universal_staking_lane_catalog(sibling_lane: LaneId, alias: &str) -> LaneCatalog {
    LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: sibling_lane,
                alias: alias.to_owned(),
                dataspace_id: DataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("two public lanes may share the universal dataspace")
}

fn register_peer_for_account(
    stx: &mut StateTransaction<'_, '_>,
    account: &AccountId,
) -> crate::PeerId {
    let peer = validator_peer_id(account);
    let _ = stx.world.peers.push(peer.clone());
    seed_validator_consensus_key(stx, &peer, ConsensusKeyStatus::Active);
    peer
}

fn validator_peer_id(account: &AccountId) -> crate::PeerId {
    crate::PeerId::from(
        account
            .try_signatory()
            .expect("test accounts are single-signatory")
            .clone(),
    )
}

fn seed_validator_consensus_key(
    stx: &mut StateTransaction<'_, '_>,
    peer: &crate::PeerId,
    status: ConsensusKeyStatus,
) {
    let ident = crate::state::derive_validator_key_id(peer.public_key());
    let mut record = ConsensusKeyRecord {
        id: ident,
        public_key: peer.public_key().clone(),
        pop: None,
        activation_height: stx.block_height(),
        expiry_height: None,
        hsm: None,
        replaces: None,
        status,
    };
    if matches!(record.status, ConsensusKeyStatus::Disabled) {
        record.expiry_height = Some(stx.block_height());
    }
    stx.world
        .consensus_keys
        .insert(record.id.clone(), record.clone());
    let pk = record.public_key.to_string();
    let mut by_pk = stx
        .world
        .consensus_keys_by_pk
        .get(&pk)
        .cloned()
        .unwrap_or_default();
    if !by_pk.contains(&record.id) {
        by_pk.push(record.id.clone());
        stx.world.consensus_keys_by_pk.insert(pk, by_pk);
    }
}

fn seed_validator_consensus_key_with_heights(
    stx: &mut StateTransaction<'_, '_>,
    peer: &crate::PeerId,
    status: ConsensusKeyStatus,
    activation_height: u64,
    expiry_height: Option<u64>,
) {
    let ident = crate::state::derive_validator_key_id(peer.public_key());
    let mut record = ConsensusKeyRecord {
        id: ident,
        public_key: peer.public_key().clone(),
        pop: None,
        activation_height,
        expiry_height,
        hsm: None,
        replaces: None,
        status,
    };
    if matches!(record.status, ConsensusKeyStatus::Disabled) {
        record.expiry_height = Some(record.expiry_height.unwrap_or(activation_height));
    }
    stx.world
        .consensus_keys
        .insert(record.id.clone(), record.clone());
    let key_label = record.public_key.to_string();
    let mut by_pk = stx
        .world
        .consensus_keys_by_pk
        .get(&key_label)
        .cloned()
        .unwrap_or_default();
    if !by_pk.contains(&record.id) {
        by_pk.push(record.id.clone());
        stx.world.consensus_keys_by_pk.insert(key_label, by_pk);
    }
}

fn set_epoch_length(state: &mut State, epoch_length_blocks: u64) {
    staking_exact_check!(bool => epoch_length_blocks>=3,"signed NPoS fixtures need disjoint commit/reveal windows before the epoch cutoff");
    let mut wb = state.world.block();
    {
        let params = wb.parameters.get_mut();
        params.set_parameter(Parameter::Custom(
            SumeragiNposParameters {
                vrf_commit_window_blocks: 1,
                vrf_reveal_window_blocks: 1,
                epoch_length_blocks: NonZeroU64::new(epoch_length_blocks)
                    .expect("staking test epoch length must be non-zero"),
                ..SumeragiNposParameters::default()
            }
            .into_custom_parameter(),
        ));
    }
    wb.commit();
}

fn configure_reward_fixture(
    stx: &mut StateTransaction<'_, '_>,
    lane_id: LaneId,
    mint_amount: u32,
) -> (AccountId, AccountId, AssetId, AssetDefinitionId) {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    let (sink, _) = gen_account_in("wonderland");
    let (validator, _) = gen_account_in("wonderland");
    Register::account(Account::new(sink.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    Register::account(Account::new(validator.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();

    let asset_def_id: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "xor".parse().unwrap(),
        );
    Register::asset_definition({
        let __asset_definition_id = asset_def_id.clone();
        AssetDefinition::numeric(
            __asset_definition_id.clone(),
            "xor".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
    })
    .execute(&ALICE_ID, stx)
    .unwrap();
    let reward_asset = AssetId::new(asset_def_id.clone(), sink.clone());
    let initial_stake = Quantity::from(u64::from(mint_amount.max(1)));
    Mint::asset_quantity(mint_amount, reward_asset.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();
    let validator_asset = AssetId::new(asset_def_id.clone(), validator.clone());
    Mint::asset_quantity(mint_amount, validator_asset.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();

    stx.nexus.enabled = true;
    stx.nexus.fees.fee_sink_account_id = sink.to_string();
    stx.nexus.fees.fee_asset_id = asset_def_id.to_string();
    stx.nexus.lane_catalog = LaneCatalog::new(
        nonzero!(64_u32),
        vec![LaneConfig {
            id: lane_id,
            alias: "lane-9".to_string(),
            dataspace_id: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            ..LaneConfig::default()
        }],
    )
    .expect("lane catalog");
    stx.nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&stx.nexus.lane_catalog);
    stx.nexus.staking.public_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected;
    stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    stx.nexus.staking.stake_escrow_account_id = sink.to_string();
    stx.nexus.staking.slash_sink_account_id = sink.to_string();
    let peer = register_peer_for_account(stx, &validator);
    stx.commit_topology.get_mut().push(peer);
    RegisterPublicLaneValidator {
        lane_id,
        peer_id: validator_peer_id(&validator),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: initial_stake.clone(),
        metadata: Metadata::default(),
    }
    .execute(&validator, stx)
    .expect("register validator for rewards");

    (sink, validator, reward_asset, asset_def_id)
}

fn prepare_accounts(
    stx: &mut StateTransaction<'_, '_>,
) -> (AccountId, AccountId, AccountId, AssetDefinitionId) {
    let domain_id: DomainId = DomainId::try_new("nexus", "universal").expect("domain id");
    stx.world.domains.insert(
        domain_id.clone(),
        Domain::new(domain_id.clone()).build(&ALICE_ID),
    );
    // Ensure the authority account exists in the test ledger so subsequent instructions
    // can execute under Alice's identity.
    let alice_domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("domain id");
    stx.world.domains.insert(
        alice_domain_id.clone(),
        Domain::new(alice_domain_id.clone()).build(&ALICE_ID),
    );
    Register::account(Account::new(ALICE_ID.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    let (validator, _kp) = gen_account_in("nexus");
    let (delegator, _kp) = gen_account_in("nexus");
    let (escrow, _kp) = gen_account_in("nexus");
    Register::account(Account::new(validator.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    Register::account(Account::new(delegator.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    Register::account(Account::new(escrow.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    register_peer_for_account(stx, &validator);
    register_peer_for_account(stx, &delegator);
    register_peer_for_account(stx, &escrow);

    let asset_def_id: AssetDefinitionId =
        iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            DomainId::try_new("nexus", "universal").unwrap(),
            "xor".parse().unwrap(),
        );
    Register::asset_definition({
        let __asset_definition_id = asset_def_id.clone();
        AssetDefinition::numeric(
            __asset_definition_id.clone(),
            "xor".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
    })
    .execute(&ALICE_ID, stx)
    .unwrap();
    let validator_asset = AssetId::new(asset_def_id.clone(), validator.clone());
    let delegator_asset = AssetId::new(asset_def_id.clone(), delegator.clone());
    Mint::asset_quantity(10_000u32, validator_asset)
        .execute(&ALICE_ID, stx)
        .unwrap();
    Mint::asset_quantity(10_000u32, delegator_asset)
        .execute(&ALICE_ID, stx)
        .unwrap();

    stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    stx.nexus.staking.slash_sink_account_id = escrow.to_string();
    stx.commit_topology.get_mut().clear();
    stx.commit_topology
        .get_mut()
        .extend(stx.world.peers.iter().cloned());

    (validator, delegator, escrow, asset_def_id)
}

fn insert_validator_record_for_key(
    stx: &mut StateTransaction<'_, '_>,
    key_lane: LaneId,
    record_lane: LaneId,
    validator: &AccountId,
    status: PublicLaneValidatorStatus,
    stake: Quantity,
) {
    stx.world.public_lane_validators.insert(
        (key_lane, validator.clone()),
        PublicLaneValidatorRecord {
            lane_id: record_lane,
            validator: validator.clone(),
            peer_id: validator_peer_id(validator),
            stake_account: validator.clone(),
            total_stake: stake.clone(),
            self_stake: stake,
            metadata: Metadata::default(),
            status,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
}
