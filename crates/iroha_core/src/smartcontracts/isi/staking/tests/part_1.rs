use core::num::{NonZeroU32, NonZeroU64};
use std::time::Duration;

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    account::{Account, MultisigMember, MultisigPolicy},
    asset::{AssetDefinition, AssetDefinitionId},
    block::consensus::{
        CertPhase, ConsensusBlockHeader, Evidence, EvidenceKind, EvidencePayload, EvidenceRecord,
        Proposal, QcRef,
    },
    consensus::{ConsensusKeyRecord, ConsensusKeyStatus},
    domain::Domain,
    isi::error::InvalidParameterError,
    nexus::{
        AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_MANAGED, DataSpaceId, LaneCatalog,
        LaneConfig, LaneVisibility, PublicLaneRewardShare,
    },
    parameter::{Parameter, system::SumeragiNposParameters},
    peer::Peer,
    prelude::*,
};
use iroha_primitives::numeric::{Numeric, Quantity};
use iroha_test_samples::{ALICE_ID, gen_account_in};
use nonzero_ext::nonzero;

use super::*;
use crate::{
    block::ValidBlock,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, StateBlock, StateTransaction, World},
};

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("staking fixture key generation should succeed")
}

fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("staking algorithm-specific fixture key generation should succeed")
}

fn checked_peer_id() -> crate::PeerId {
    crate::PeerId::from(checked_keypair().public_key().clone())
}

#[test]
fn checked_keypair_helpers_preserve_requested_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
    assert_eq!(
        checked_keypair_with_algorithm(Algorithm::Ed25519).algorithm(),
        Algorithm::Ed25519
    );
    assert_eq!(
        checked_keypair_with_algorithm(Algorithm::BlsNormal).algorithm(),
        Algorithm::BlsNormal
    );
}

#[test]
fn staking_amount_boundary_rejects_negative_and_zero_values() {
    assert!(
        Quantity::try_from_numeric(Numeric::new(-1_i32, 0)).is_err(),
        "negative signed values must not enter the nominal stake domain"
    );

    let error = ensure_positive_amount(&Quantity::zero(), "stake amount")
        .expect_err("zero stake amount must be rejected");
    assert!(matches!(error, Error::InvariantViolation(_)));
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
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new(World::default(), kura, query_handle);
    let mut nexus = state.nexus_snapshot();
    nexus.enabled = true;
    nexus.lane_catalog = staking_test_lane_catalog();
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    state
        .set_nexus(nexus)
        .expect("staking test lane catalog should be valid");
    state
}

fn setup_state_and_block() -> (State, crate::block::CommittedBlock) {
    (setup_state(), new_block())
}

fn staking_test_lane_catalog() -> LaneCatalog {
    let lane_count = NonZeroU32::new(256).expect("non-zero lane count");
    let lanes = (0..lane_count.get())
        .map(|id| {
            let lane_id = LaneId::new(id);
            LaneConfig {
                id: lane_id,
                dataspace_id: DataSpaceId::UNIVERSAL,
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

fn set_public_stake_lane(
    stx: &mut StateTransaction<'_, '_>,
    lane_count: u32,
    lane_id: LaneId,
    alias: &str,
) {
    stx.nexus.enabled = true;
    stx.nexus.lane_catalog = LaneCatalog::new(
        NonZeroU32::new(lane_count).expect("non-zero lane count"),
        vec![LaneConfig {
            id: lane_id,
            alias: alias.to_owned(),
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
    assert!(
        epoch_length_blocks >= 2,
        "signed NPoS fixtures need one block for each VRF window"
    );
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

    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    Register::asset_definition({
        let __asset_definition_id = asset_def_id.clone();
        AssetDefinition::numeric(__asset_definition_id.clone())
            .with_name(__asset_definition_id.name().to_string())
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

    stx.nexus.fees.fee_sink_account_id = sink.to_string();
    stx.nexus.fees.fee_asset_id = asset_def_id.to_string();
    set_public_stake_lane(stx, 64, lane_id, "lane-9");
    stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    stx.nexus.staking.stake_escrow_account_id = sink.to_string();
    stx.nexus.staking.slash_sink_account_id = sink.to_string();
    let peer = register_peer_for_account(stx, &validator);
    stx.commit_topology.get_mut().push(peer);
    validator_registration_with_stake(lane_id, &validator, initial_stake.clone())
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

    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("nexus", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    Register::asset_definition({
        let __asset_definition_id = asset_def_id.clone();
        AssetDefinition::numeric(__asset_definition_id.clone())
            .with_name(__asset_definition_id.name().to_string())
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

fn validator_registration_with_stake(
    lane_id: LaneId,
    validator: &AccountId,
    initial_stake: Quantity,
) -> RegisterPublicLaneValidator {
    RegisterPublicLaneValidator {
        lane_id,
        peer_id: validator_peer_id(validator),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake,
        metadata: Metadata::default(),
    }
}

fn validator_registration(lane_id: LaneId, validator: &AccountId) -> RegisterPublicLaneValidator {
    validator_registration_with_stake(lane_id, validator, Quantity::from(1_000_u64))
}

fn register_and_activate_validator(
    stx: &mut StateTransaction<'_, '_>,
    lane_id: LaneId,
    validator: &AccountId,
) {
    validator_registration(lane_id, validator)
        .execute(validator, stx)
        .unwrap();
    ActivatePublicLaneValidator::new(lane_id, validator.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();
}

fn validator_exit(
    lane_id: LaneId,
    validator: &AccountId,
    release_at_ms: u64,
) -> ExitPublicLaneValidator {
    ExitPublicLaneValidator {
        lane_id,
        validator: validator.clone(),
        release_at_ms,
    }
}

fn stake_bond(
    lane_id: LaneId,
    validator: &AccountId,
    staker: &AccountId,
    amount: Quantity,
) -> BondPublicLaneStake {
    BondPublicLaneStake {
        lane_id,
        validator: validator.clone(),
        staker: staker.clone(),
        amount,
        metadata: Metadata::default(),
    }
}

fn stake_unbond(
    lane_id: LaneId,
    validator: &AccountId,
    staker: &AccountId,
    request_id: Hash,
    amount: Quantity,
    release_at_ms: u64,
) -> SchedulePublicLaneUnbond {
    SchedulePublicLaneUnbond {
        lane_id,
        validator: validator.clone(),
        staker: staker.clone(),
        request_id,
        amount,
        release_at_ms,
    }
}

fn finalize_unbond(
    lane_id: LaneId,
    validator: &AccountId,
    staker: &AccountId,
    request_id: Hash,
) -> FinalizePublicLaneUnbond {
    FinalizePublicLaneUnbond {
        lane_id,
        validator: validator.clone(),
        staker: staker.clone(),
        request_id,
    }
}

fn validator_slash(
    lane_id: LaneId,
    validator: &AccountId,
    slash_id: Hash,
    amount: Quantity,
    reason_code: &str,
) -> SlashPublicLaneValidator {
    SlashPublicLaneValidator {
        lane_id,
        validator: validator.clone(),
        slash_id,
        amount,
        reason_code: reason_code.to_owned(),
        metadata: Metadata::default(),
    }
}

fn reward_record(
    lane_id: LaneId,
    epoch: u64,
    reward_asset: AssetId,
    total_reward: Quantity,
    shares: Vec<PublicLaneRewardShare>,
) -> RecordPublicLaneRewards {
    RecordPublicLaneRewards {
        lane_id,
        epoch,
        reward_asset,
        total_reward,
        shares,
        metadata: Metadata::default(),
    }
}

fn assert_invariant_contains(error: &Error, expected: &str) {
    assert!(
        matches!(error, Error::InvariantViolation(message) if message.contains(expected)),
        "expected invariant violation containing `{expected}`, got {error:?}"
    );
}

#[test]
fn stake_context_accepts_i105_account_literals() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    stx.nexus.staking.slash_sink_account_id = escrow.to_string();

    let stake_ctx = stake_context(
        &stx.world,
        &stx.nexus.dataspace_catalog,
        &stx.nexus.staking,
        &validator,
        None,
        stx.block_unix_timestamp_ms(),
    )
    .expect("stake context should accept i105 literals");

    assert_eq!(
        stake_ctx.escrow_asset.account(),
        &escrow,
        "escrow account should resolve from literal"
    );
    assert_eq!(
        stake_ctx.slash_sink_asset.account(),
        &escrow,
        "slash sink account should resolve from literal"
    );
}

#[test]
fn register_stores_validator_and_share() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(1), &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");

    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(1), validator.clone()))
            .is_some(),
        "validator not stored before apply"
    );

    stx.apply();
    assert_eq!(
        block.as_ref().header().height().get(),
        1,
        "first block height must start at 1 for snapshot"
    );
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let view = state.view();
    let record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(1), validator.clone()))
        .expect("validator record");
    assert_eq!(record.total_stake, Quantity::from(1_000_u64));
    assert_eq!(record.self_stake, Quantity::from(1_000_u64));

    let share = view
        .world
        .public_lane_stake_shares()
        .get(&(LaneId::new(1), validator.clone(), validator.clone()))
        .expect("share record");
    assert_eq!(share.bonded, Quantity::from(1_000_u64));

    let stake_asset = AssetId::new(asset_def_id.clone(), validator.clone());
    let escrow_asset = AssetId::new(asset_def_id, escrow.clone());
    let stake_balance = view
        .world
        .assets()
        .get(&stake_asset)
        .expect("validator stake balance");
    let escrow_balance = view
        .world
        .assets()
        .get(&escrow_asset)
        .expect("escrow balance");
    assert_eq!(stake_balance.as_ref(), &Quantity::from(9_000_u64));
    assert_eq!(escrow_balance.as_ref(), &Quantity::from(1_000_u64));
}

#[test]
fn register_allows_genesis_bootstrap_authority() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(81), &validator)
        .execute(&ALICE_ID, &mut stx)
        .expect("genesis authority may bootstrap validator registration");

    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(81), validator))
            .is_some(),
        "genesis bootstrap registration must create a validator record"
    );
}

#[test]
fn register_rejects_non_validator_authority() {
    let state = setup_state();
    let block = new_block_with_height(2);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let err = validator_registration(LaneId::new(81), &validator)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("non-validator authority must not register validator stake");

    assert_invariant_contains(
        &err,
        "register_public_lane_validator rejected: authority must match validator account",
    );
    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(81), validator))
            .is_none(),
        "rejected registration must not create a validator record"
    );
    assert!(
        stx.world
            .assets
            .get(&AssetId::new(asset_def_id, escrow))
            .is_none(),
        "rejected registration must not touch escrow"
    );
}

#[test]
fn register_rejects_non_validator_stake_account() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let err = RegisterPublicLaneValidator {
        lane_id: LaneId::new(82),
        peer_id: validator_peer_id(&validator),
        validator: validator.clone(),
        stake_account: delegator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect_err("registration must not pull initial self-stake from another account");

    assert_invariant_contains(
        &err,
        "register_public_lane_validator rejected: stake account must match validator account",
    );
    assert!(
        stx.world
            .public_lane_validators
            .get(&(LaneId::new(82), validator))
            .is_none(),
        "rejected registration must not create a validator record"
    );
    assert!(
        stx.world
            .assets
            .get(&AssetId::new(asset_def_id.clone(), escrow))
            .is_none(),
        "rejected registration must not touch escrow"
    );
    let delegator_stake = stx
        .world
        .assets
        .get(&AssetId::new(asset_def_id, delegator))
        .expect("delegator stake balance remains present");
    assert_eq!(delegator_stake.as_ref(), &Quantity::from(10_000_u64));
}

#[test]
fn register_rejects_without_live_consensus_key() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    seed_validator_consensus_key(&mut stx, &validator_peer, ConsensusKeyStatus::Disabled);

    let result = validator_registration(LaneId::new(14), &validator).execute(&validator, &mut stx);

    assert!(
        result.is_err(),
        "validator registration should be rejected without an active consensus key"
    );

    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        stx.world.assets.get(&escrow_asset).is_none(),
        "rejected registration must not touch escrow"
    );
}

#[test]
fn register_rejects_when_consensus_key_pending_activation() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    let activation_height = stx.block_height().saturating_add(5);
    seed_validator_consensus_key_with_heights(
        &mut stx,
        &validator_peer,
        ConsensusKeyStatus::Pending,
        activation_height,
        None,
    );

    let result = validator_registration(LaneId::new(22), &validator).execute(&validator, &mut stx);

    assert!(
        matches!(&result, Err(Error::InvariantViolation(msg)) if msg.contains("not yet active")),
        "unexpected result: {result:?}"
    );

    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        stx.world.assets.get(&escrow_asset).is_none(),
        "rejected registration must not touch escrow"
    );
}

#[test]
fn register_rejects_when_consensus_key_expired() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    let expiry_height = stx.block_height();
    seed_validator_consensus_key_with_heights(
        &mut stx,
        &validator_peer,
        ConsensusKeyStatus::Active,
        0,
        Some(expiry_height),
    );

    let result = validator_registration(LaneId::new(23), &validator).execute(&validator, &mut stx);

    assert!(
        matches!(&result, Err(Error::InvariantViolation(msg)) if msg.contains("expired")),
        "unexpected result: {result:?}"
    );

    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        stx.world.assets.get(&escrow_asset).is_none(),
        "rejected registration must not touch escrow"
    );
}

#[test]
fn register_rejects_on_admin_managed_lane() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(7);
    stx.nexus.enabled = true;
    set_transaction_lane_catalog(
        &mut stx,
        LaneCatalog::new(
            nonzero!(8_u32),
            vec![LaneConfig {
                id: lane_id,
                alias: "restricted".to_string(),
                dataspace_id: DataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            }],
        )
        .expect("lane catalog"),
    );
    stx.nexus.staking.public_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected;
    stx.nexus.staking.restricted_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::AdminManaged;

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let result = validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect_err("admin-managed lanes must reject staking");

    assert!(matches!(
        result,
        Error::InvalidParameter(InvalidParameterError::SmartContract(msg))
            if msg.contains("admin-managed")
    ));
    assert!(
        stx.world
            .public_lane_validators
            .iter()
            .all(|((lane, _), _)| lane != &lane_id)
    );
}

#[test]
fn staking_rejects_future_created_autoscale_lane_before_creation_height() {
    let state = setup_state();
    let block = new_block_with_height(6);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let future_lane = LaneId::new(1);
    let mut autoscale_lane = LaneConfig {
        id: future_lane,
        alias: "elastic-lane-1".to_string(),
        dataspace_id: DataSpaceId::UNIVERSAL,
        visibility: LaneVisibility::Public,
        ..LaneConfig::default()
    };
    autoscale_lane
        .metadata
        .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
    autoscale_lane
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_owned(), "7".to_owned());
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut autoscale_lane);

    stx.nexus.enabled = true;
    stx.nexus.autoscale.enabled = true;
    stx.nexus.autoscale.min_lanes = nonzero!(1_u32);
    stx.nexus.autoscale.max_lanes = nonzero!(2_u32);
    set_transaction_lane_catalog(
        &mut stx,
        LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), autoscale_lane])
            .expect("future-created autoscale catalog"),
    );
    stx.nexus.staking.public_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected;

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let err = validator_registration(future_lane, &validator)
        .execute(&validator, &mut stx)
        .expect_err("future-created autoscale lane must reject staking before creation height");

    assert!(matches!(
        err,
        Error::InvalidParameter(InvalidParameterError::SmartContract(msg))
            if msg.contains("not active at block height 6")
    ));
    assert!(
        stx.world
            .public_lane_validators
            .iter()
            .all(|((lane, _), _)| lane != &future_lane),
        "rejected future-created autoscale lane must not create validator records"
    );
    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        stx.world.assets.get(&escrow_asset).is_none(),
        "rejected future-created autoscale lane must not touch escrow"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn mixed_mode_respects_lane_validator_modes() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 2);
    let block = new_block_with_height(1);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    stx.nexus.enabled = true;
    let stake_lane = LaneId::new(0);
    let admin_lane = LaneId::new(1);
    stx.nexus.enabled = true;
    set_transaction_lane_catalog(
        &mut stx,
        LaneCatalog::new(
            nonzero!(2_u32),
            vec![
                LaneConfig {
                    id: stake_lane,
                    alias: "public-stake".to_string(),
                    dataspace_id: DataSpaceId::UNIVERSAL,
                    visibility: LaneVisibility::Public,
                    ..LaneConfig::default()
                },
                LaneConfig {
                    id: admin_lane,
                    alias: "restricted-admin".to_string(),
                    dataspace_id: DataSpaceId::UNIVERSAL,
                    visibility: LaneVisibility::Restricted,
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog"),
    );
    stx.nexus.staking.public_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::StakeElected;
    stx.nexus.staking.restricted_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::AdminManaged;

    let (validator, delegator, _, _) = prepare_accounts(&mut stx);
    let stake_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    validator_registration(stake_lane, &validator)
        .execute(&validator, &mut stx)
        .expect("stake-elected lane should accept staking");

    let err = validator_registration(admin_lane, &delegator)
        .execute(&delegator, &mut stx)
        .expect_err("admin-managed lane must reject staking");
    assert!(matches!(
        err,
        Error::InvalidParameter(InvalidParameterError::SmartContract(msg))
            if msg.contains("admin-managed")
    ));

    stx.apply();
    assert_eq!(
        block.as_ref().header().height().get(),
        1,
        "first block height must start at 1 for snapshot"
    );
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let block = new_block_with_height(2);
    let mut activation_block = state.block(block.as_ref().header());
    let mut activation_tx = activation_block.transaction();
    ActivatePublicLaneValidator::new(stake_lane, validator.clone())
        .execute(&ALICE_ID, &mut activation_tx)
        .unwrap();
    activation_tx.apply();
    record_block_commit(&mut activation_block, &block);
    activation_block.commit().unwrap();

    let view = state.view();
    let roster =
        <crate::state::StateView as crate::state::StakeSnapshot>::epoch_validator_peer_ids(
            &view, 0,
        )
        .expect("stake-elected roster should be present");
    assert_eq!(
        roster,
        vec![stake_peer],
        "admin-managed lanes must not alter stake-elected roster"
    );
    assert!(
        view.world
            .public_lane_validators()
            .get(&(stake_lane, validator.clone()))
            .is_some(),
        "stake-elected lane should retain the registered validator"
    );
    assert!(
        view.world
            .public_lane_validators()
            .get(&(admin_lane, delegator.clone()))
            .is_none(),
        "admin-managed lane must remain free of staking records"
    );
}

#[test]
fn admin_multisig_register_peer_allowed_in_permissioned_mode() {
    let mut state = setup_state();
    let mut pipeline = state.view().pipeline().clone();
    pipeline.signature_batch_max_bls = 4;
    state.set_pipeline(pipeline);

    let block = new_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    stx.nexus.enabled = true;
    set_transaction_lane_catalog(
        &mut stx,
        LaneCatalog::new(
            nonzero!(2_u32),
            vec![LaneConfig {
                id: LaneId::new(1),
                alias: "restricted".to_string(),
                dataspace_id: DataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            }],
        )
        .expect("lane catalog"),
    );
    stx.nexus.staking.restricted_validator_mode =
        iroha_config::parameters::actual::LaneValidatorMode::AdminManaged;

    let domain_id: DomainId = DomainId::try_new("council", "universal").expect("domain id");
    let selector = crate::sns::selector_for_domain(&domain_id).expect("selector");
    let address =
        iroha_data_model::account::AccountAddress::from_account_id(&ALICE_ID).expect("address");
    let record = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        ALICE_ID.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    stx.world.smart_contract_state.insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    );
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&ALICE_ID, &mut stx)
        .expect("register domain");

    let member_a = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let member_b = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let policy = MultisigPolicy::new(
        2,
        vec![
            MultisigMember::new(member_a.public_key().clone(), 1).expect("member_a"),
            MultisigMember::new(member_b.public_key().clone(), 1).expect("member_b"),
        ],
    )
    .expect("policy");
    let admin_id = AccountId::new_multisig(policy);
    Register::account(Account::new(admin_id.clone()))
        .execute(&ALICE_ID, &mut stx)
        .expect("register multisig admin");

    let bls = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer_id = crate::PeerId::new(bls.public_key().clone());
    let pop = iroha_crypto::bls_normal_pop_prove(bls.private_key()).expect("pop");

    iroha_data_model::isi::register::RegisterPeerWithPop::new(peer_id.clone(), pop)
        .execute(&admin_id, &mut stx)
        .expect("admin multisig should register peer");
    assert!(stx.world.peers().iter().any(|peer| peer == &peer_id));

    Unregister::<Peer>::peer(peer_id.clone())
        .execute(&admin_id, &mut stx)
        .expect("admin multisig should unregister peer");
    assert!(stx.world.peers().iter().all(|peer| peer != &peer_id));
}

#[test]
fn register_rejects_when_peer_missing_from_topology() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );

    let foreign_peer = checked_peer_id();
    stx.commit_topology.get_mut().clear();
    stx.commit_topology.get_mut().push(foreign_peer);

    let result = validator_registration(LaneId::new(42), &validator).execute(&validator, &mut stx);

    assert!(
        result.is_err(),
        "validator registration should fail when commit topology lacks the peer"
    );

    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        stx.world.assets.get(&escrow_asset).is_none(),
        "rejected registration must not move stake into escrow"
    );
    assert!(
        !stx.commit_topology
            .iter()
            .any(|peer| peer == &validator_peer),
        "validator peer should remain absent from topology in rejection path"
    );
}

#[test]
fn register_accepts_distinct_validator_peer_binding() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let foreign_peer = checked_peer_id();
    let _ = stx.world.peers.push(foreign_peer.clone());
    seed_validator_consensus_key(&mut stx, &foreign_peer, ConsensusKeyStatus::Active);
    stx.commit_topology.get_mut().clear();
    stx.commit_topology.get_mut().push(foreign_peer.clone());

    RegisterPublicLaneValidator {
        lane_id: LaneId::new(43),
        peer_id: foreign_peer.clone(),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect("registration should accept a distinct peer binding");

    let record = stx
        .world
        .public_lane_validators()
        .get(&(LaneId::new(43), validator.clone()))
        .expect("validator record should be stored");
    assert_eq!(record.peer_id, foreign_peer);
    assert_ne!(record.peer_id, validator_peer_id(&validator));
}

#[test]
fn register_rejects_duplicate_peer_binding_on_same_lane() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, replacement, _, _) = prepare_accounts(&mut stx);
    let shared_peer = validator_peer_id(&validator);
    stx.commit_topology.get_mut().clear();
    stx.commit_topology.get_mut().push(shared_peer.clone());

    RegisterPublicLaneValidator {
        lane_id: LaneId::new(44),
        peer_id: shared_peer.clone(),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect("first validator should bind the shared peer");

    let err = RegisterPublicLaneValidator {
        lane_id: LaneId::new(44),
        peer_id: shared_peer,
        validator: replacement.clone(),
        stake_account: replacement.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&replacement, &mut stx)
    .expect_err("second validator must not reuse the same peer binding");

    assert_invariant_contains(&err, "validator peer is already registered for lane");
}

#[test]
fn register_ignores_mismatched_public_lane_validator_rows_for_capacity_and_peer_binding() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, stale_validator, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(144);
    let shared_peer = validator_peer_id(&validator);
    stx.nexus.staking.max_validators = nonzero!(1u32);
    stx.world.public_lane_validators.insert(
        (lane_id, stale_validator.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::new(145),
            validator: stale_validator.clone(),
            peer_id: shared_peer.clone(),
            stake_account: stale_validator,
            total_stake: Quantity::from(10_000_u64),
            self_stake: Quantity::from(10_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );

    RegisterPublicLaneValidator {
        lane_id,
        peer_id: shared_peer,
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect("mismatched stale row must not consume capacity or peer binding");

    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("valid validator should be registered");
    assert_eq!(record.lane_id, lane_id);
    assert!(matches!(
        record.status,
        PublicLaneValidatorStatus::PendingActivation(_)
    ));
}

#[test]
fn rebind_updates_active_validator_peer_and_preserves_record_fields() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let replacement_peer = checked_peer_id();
    let _ = stx.world.peers.push(replacement_peer.clone());
    seed_validator_consensus_key(&mut stx, &replacement_peer, ConsensusKeyStatus::Active);
    stx.commit_topology.get_mut().push(replacement_peer.clone());

    let lane_id = LaneId::new(45);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");

    let original = {
        let record = stx
            .world
            .public_lane_validators
            .get_mut(&(lane_id, validator.clone()))
            .expect("validator record");
        record.status = PublicLaneValidatorStatus::Active;
        record.activation_epoch = Some(7);
        record.activation_height = Some(11);
        record.clone()
    };

    RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), replacement_peer.clone())
        .execute(&validator, &mut stx)
        .expect("rebind should succeed for active validator");

    let updated = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator.clone()))
        .expect("updated validator record");
    assert_eq!(updated.peer_id, replacement_peer);
    assert_eq!(updated.validator, original.validator);
    assert_eq!(updated.stake_account, original.stake_account);
    assert_eq!(updated.total_stake, original.total_stake);
    assert_eq!(updated.self_stake, original.self_stake);
    assert_eq!(updated.status, original.status);
    assert_eq!(updated.activation_epoch, original.activation_epoch);
    assert_eq!(updated.activation_height, original.activation_height);
    assert_eq!(updated.last_reward_epoch, original.last_reward_epoch);
}

#[test]
fn rebind_same_peer_is_idempotent_without_revalidation() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(46);
    let peer_id = validator_peer_id(&validator);
    RegisterPublicLaneValidator {
        lane_id,
        peer_id: peer_id.clone(),
        validator: validator.clone(),
        stake_account: validator.clone(),
        initial_stake: Quantity::from(1_000_u64),
        metadata: Metadata::default(),
    }
    .execute(&validator, &mut stx)
    .expect("register validator");

    stx.commit_topology.get_mut().clear();
    if let Some(index) = stx.world.peers.iter().position(|peer| peer == &peer_id) {
        let _ = stx.world.peers.remove(index);
    }

    RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), peer_id.clone())
        .execute(&validator, &mut stx)
        .expect("same-peer rebind should be idempotent");

    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("validator record remains present");
    assert_eq!(record.peer_id, peer_id);
}

#[test]
fn rebind_rejects_duplicate_peer_binding_on_same_lane() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, replacement, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(47);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register primary validator");
    validator_registration(lane_id, &replacement)
        .execute(&replacement, &mut stx)
        .expect("register replacement validator");

    let err = RebindPublicLaneValidatorPeer::new(
        lane_id,
        validator.clone(),
        validator_peer_id(&replacement),
    )
    .execute(&validator, &mut stx)
    .expect_err("duplicate binding should be rejected");
    assert_invariant_contains(&err, "validator peer is already registered for lane");
}

#[test]
fn rebind_ignores_mismatched_public_lane_validator_rows_for_peer_binding() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, stale_validator, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(147);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register primary validator");
    {
        let record = stx
            .world
            .public_lane_validators
            .get_mut(&(lane_id, validator.clone()))
            .expect("validator record");
        record.status = PublicLaneValidatorStatus::Active;
    }

    let replacement_peer = checked_peer_id();
    let _ = stx.world.peers.push(replacement_peer.clone());
    seed_validator_consensus_key(&mut stx, &replacement_peer, ConsensusKeyStatus::Active);
    stx.commit_topology.get_mut().push(replacement_peer.clone());
    stx.world.public_lane_validators.insert(
        (lane_id, stale_validator.clone()),
        PublicLaneValidatorRecord {
            lane_id: LaneId::new(148),
            validator: stale_validator.clone(),
            peer_id: replacement_peer.clone(),
            stake_account: stale_validator,
            total_stake: Quantity::from(10_000_u64),
            self_stake: Quantity::from(10_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::Active,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );

    RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), replacement_peer.clone())
        .execute(&validator, &mut stx)
        .expect("mismatched stale row must not reserve the replacement peer");

    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("validator record remains present");
    assert_eq!(record.peer_id, replacement_peer);
}

#[test]
fn rebind_rejects_mismatched_public_lane_validator_row() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(152);
    let replacement_peer = checked_peer_id();
    let _ = stx.world.peers.push(replacement_peer.clone());
    seed_validator_consensus_key(&mut stx, &replacement_peer, ConsensusKeyStatus::Active);
    stx.commit_topology.get_mut().push(replacement_peer.clone());
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(153),
        &validator,
        PublicLaneValidatorStatus::Active,
        Quantity::from(1_000_u64),
    );

    let err = RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), replacement_peer)
        .execute(&validator, &mut stx)
        .expect_err("mismatched validator row must reject peer rebinding");

    assert_invariant_contains(&err, "does not match its storage key");
    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched record remains present");
    assert_eq!(record.lane_id, LaneId::new(153));
    assert_eq!(record.peer_id, validator_peer_id(&record.validator));
}

#[test]
fn rebind_requires_validator_authority() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let replacement_peer = checked_peer_id();
    let _ = stx.world.peers.push(replacement_peer.clone());
    seed_validator_consensus_key(&mut stx, &replacement_peer, ConsensusKeyStatus::Active);
    stx.commit_topology.get_mut().push(replacement_peer.clone());

    let lane_id = LaneId::new(48);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");

    let err = RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), replacement_peer)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("non-validator authority should be rejected");
    assert_invariant_contains(&err, "authority must match validator account");
}

#[test]
fn rebind_rejects_disallowed_validator_statuses() {
    let statuses = [
        PublicLaneValidatorStatus::Exiting(5),
        PublicLaneValidatorStatus::Exited,
        PublicLaneValidatorStatus::Slashed(Hash::new("slash-rebind")),
    ];

    for (index, status) in statuses.into_iter().enumerate() {
        let (state, block) = setup_state_and_block();
        let mut state_block = state.block(block.as_ref().header());
        let mut stx = state_block.transaction();

        let (validator, _, _, _) = prepare_accounts(&mut stx);
        let replacement_peer = checked_peer_id();
        let _ = stx.world.peers.push(replacement_peer.clone());
        seed_validator_consensus_key(&mut stx, &replacement_peer, ConsensusKeyStatus::Active);
        stx.commit_topology.get_mut().push(replacement_peer.clone());

        let lane_id = LaneId::new(49 + u32::try_from(index).expect("index fits in u32"));
        validator_registration(lane_id, &validator)
            .execute(&validator, &mut stx)
            .expect("register validator");
        stx.world
            .public_lane_validators
            .get_mut(&(lane_id, validator.clone()))
            .expect("validator record")
            .status = status;

        let err = RebindPublicLaneValidatorPeer::new(lane_id, validator.clone(), replacement_peer)
            .execute(&validator, &mut stx)
            .expect_err("disallowed status should reject peer rebinding");
        assert_invariant_contains(&err, "status does not allow peer rebinding");
    }
}

#[test]
fn register_rejects_when_peer_unregistered() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let validator_peer = crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    );
    // Drop the validator peer from the WSV to emulate an unregistered topology entry.
    if let Some(pos) = stx
        .world
        .peers
        .iter()
        .position(|peer| peer == &validator_peer)
    {
        stx.world.peers.remove(pos);
    }
    stx.commit_topology
        .get_mut()
        .retain(|peer| peer != &validator_peer);

    let result = validator_registration(LaneId::new(99), &validator).execute(&validator, &mut stx);

    assert!(
        matches!(&result, Err(Error::InvariantViolation(msg)) if msg.contains("peer must be registered")),
        "unregistered peer should be rejected: {result:?}"
    );

    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        stx.world.assets.get(&escrow_asset).is_none(),
        "rejected registration must not move stake into escrow"
    );
}

#[test]
fn finalize_pending_activations_ignores_mismatched_public_lane_validator_rows() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 2);

    let mut state_block = state.block(block_header_with_height(5));
    let mut stx = state_block.transaction();
    let (validator, mismatched_validator, _, _) = prepare_accounts(&mut stx);
    let valid_lane = LaneId::new(149);
    let mismatched_key_lane = LaneId::new(150);
    let mismatched_record_lane = LaneId::new(151);

    stx.world.public_lane_validators.insert(
        (valid_lane, validator.clone()),
        PublicLaneValidatorRecord {
            lane_id: valid_lane,
            validator: validator.clone(),
            peer_id: validator_peer_id(&validator),
            stake_account: validator.clone(),
            total_stake: Quantity::from(1_000_u64),
            self_stake: Quantity::from(1_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::PendingActivation(2),
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );
    stx.world.public_lane_validators.insert(
        (mismatched_key_lane, mismatched_validator.clone()),
        PublicLaneValidatorRecord {
            lane_id: mismatched_record_lane,
            validator: mismatched_validator.clone(),
            peer_id: validator_peer_id(&mismatched_validator),
            stake_account: mismatched_validator.clone(),
            total_stake: Quantity::from(9_000_u64),
            self_stake: Quantity::from(9_000_u64),
            metadata: Metadata::default(),
            status: PublicLaneValidatorStatus::PendingActivation(2),
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        },
    );

    finalize_pending_activations(&mut stx).expect("activation pass should complete");

    let valid = stx
        .world
        .public_lane_validators()
        .get(&(valid_lane, validator))
        .expect("valid pending validator remains present");
    assert!(matches!(valid.status, PublicLaneValidatorStatus::Active));
    assert_eq!(valid.activation_epoch, Some(2));
    assert_eq!(valid.activation_height, Some(5));

    let mismatched = stx
        .world
        .public_lane_validators()
        .get(&(mismatched_key_lane, mismatched_validator))
        .expect("mismatched pending validator remains present");
    assert!(
        matches!(
            mismatched.status,
            PublicLaneValidatorStatus::PendingActivation(2)
        ),
        "mismatched key/record rows must not auto-promote to Active"
    );
    assert_eq!(mismatched.activation_epoch, None);
    assert_eq!(mismatched.activation_height, None);
}

#[test]
fn activate_public_lane_validator_rejects_mismatched_public_lane_validator_row() {
    let state = setup_state();
    let mut state_block = state.block(block_header_with_height(1));
    let mut stx = state_block.transaction();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(154);
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(155),
        &validator,
        PublicLaneValidatorStatus::PendingActivation(0),
        Quantity::from(1_000_u64),
    );

    let err = ActivatePublicLaneValidator::new(lane_id, validator.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect_err("mismatched validator row must reject explicit activation");

    assert_invariant_contains(&err, "does not match its storage key");
    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched record remains present");
    assert!(matches!(
        record.status,
        PublicLaneValidatorStatus::PendingActivation(0)
    ));
    assert_eq!(record.activation_epoch, None);
    assert_eq!(record.activation_height, None);
}

#[test]
fn finalize_released_exits_ignores_mismatched_public_lane_validator_rows() {
    let state = setup_state();
    let block = new_block_with_height_and_time(2, 1_000);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let (validator, mismatched_validator, _, _) = prepare_accounts(&mut stx);
    let valid_lane = LaneId::new(156);
    let mismatched_key_lane = LaneId::new(157);
    insert_validator_record_for_key(
        &mut stx,
        valid_lane,
        valid_lane,
        &validator,
        PublicLaneValidatorStatus::Exiting(999),
        Quantity::from(1_000_u64),
    );
    insert_validator_record_for_key(
        &mut stx,
        mismatched_key_lane,
        LaneId::new(158),
        &mismatched_validator,
        PublicLaneValidatorStatus::Exiting(999),
        Quantity::from(1_000_u64),
    );

    finalize_released_exits(&mut stx);

    let valid = stx
        .world
        .public_lane_validators()
        .get(&(valid_lane, validator))
        .expect("valid exiting validator remains present");
    assert!(matches!(valid.status, PublicLaneValidatorStatus::Exited));
    let mismatched = stx
        .world
        .public_lane_validators()
        .get(&(mismatched_key_lane, mismatched_validator))
        .expect("mismatched exiting validator remains present");
    assert!(matches!(
        mismatched.status,
        PublicLaneValidatorStatus::Exiting(999)
    ));
}

#[test]
fn pending_activation_advances_on_epoch_boundary() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 2);

    // Start at height 3 to avoid genesis, which allows immediate activation.
    let mut state_block = state.block(block_header_with_height(3));
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(1), &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");
    let pending = stx
        .world
        .public_lane_validators
        .get(&(LaneId::new(1), validator.clone()))
        .expect("pending record");
    assert!(matches!(
        pending.status,
        PublicLaneValidatorStatus::PendingActivation(2)
    ));
    stx.apply();
    state_block.commit().unwrap();

    let mut activate_block = state.block(block_header_with_height(4));
    let mut activate_stx = activate_block.transaction();
    let err = ActivatePublicLaneValidator::new(LaneId::new(1), validator.clone())
        .execute(&ALICE_ID, &mut activate_stx)
        .expect_err("activation should wait for the next epoch");
    assert_invariant_contains(&err, "activation epoch not reached");
    activate_stx.apply();
    activate_block.commit().unwrap();

    let mut activate_block = state.block(block_header_with_height(5));
    let mut activate_stx = activate_block.transaction();
    ActivatePublicLaneValidator::new(LaneId::new(1), validator.clone())
        .execute(&ALICE_ID, &mut activate_stx)
        .expect("activate once pending epoch reached");
    let record = activate_stx
        .world
        .public_lane_validators
        .get(&(LaneId::new(1), validator.clone()))
        .cloned()
        .expect("record present");
    assert!(matches!(record.status, PublicLaneValidatorStatus::Active));
    assert_eq!(record.activation_epoch, Some(2));
    assert_eq!(record.activation_height, Some(5));
    activate_stx.apply();
    activate_block.commit().unwrap();

    let view = state.view();
    let stored = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(1), validator.clone()))
        .expect("stored record");
    assert_eq!(stored.activation_epoch, Some(2));
    assert_eq!(stored.activation_height, Some(5));

    let escrow_asset = AssetId::new(asset_def_id, escrow.clone());
    assert!(
        view.world.assets().get(&escrow_asset).is_some(),
        "staking assets must remain bonded"
    );
}

#[test]
fn genesis_activation_allows_same_block() {
    let state = setup_state();

    let mut state_block = state.block(block_header_with_height(1));
    let mut stx = state_block.transaction();

    let (validator, _delegator, _escrow, _asset_def_id) = prepare_accounts(&mut stx);
    validator_registration(LaneId::SINGLE, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator in genesis");
    let pending = stx
        .world
        .public_lane_validators
        .get(&(LaneId::SINGLE, validator.clone()))
        .expect("pending record");
    assert!(matches!(
        pending.status,
        PublicLaneValidatorStatus::PendingActivation(0)
    ));

    ActivatePublicLaneValidator::new(LaneId::SINGLE, validator.clone())
        .execute(&ALICE_ID, &mut stx)
        .expect("activate validator in genesis");
    let record = stx
        .world
        .public_lane_validators
        .get(&(LaneId::SINGLE, validator))
        .cloned()
        .expect("record present");
    assert!(matches!(record.status, PublicLaneValidatorStatus::Active));
    assert_eq!(record.activation_epoch, Some(0));
    assert_eq!(record.activation_height, Some(1));

    stx.apply();
    state_block.commit().unwrap();
}

#[test]
fn rewards_reject_non_active_validator() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    set_public_stake_lane(&mut stx, 2, LaneId::new(1), "rewards-lane");

    let (validator, _delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    stx.nexus.fees.fee_sink_account_id = escrow.to_string();
    stx.nexus.fees.fee_asset_id = asset_def_id.to_string();
    let reward_asset = AssetId::new(asset_def_id.clone(), escrow.clone());
    Mint::asset_quantity(1_000u32, reward_asset.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    validator_registration(LaneId::new(1), &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");
    if let Some(record) = stx
        .world
        .public_lane_validators
        .get_mut(&(LaneId::new(1), validator.clone()))
    {
        record.status = PublicLaneValidatorStatus::PendingActivation(1);
        record.activation_epoch = None;
        record.activation_height = None;
    }

    let err = reward_record(
        LaneId::new(1),
        0,
        reward_asset,
        Quantity::from(10_u64),
        vec![PublicLaneRewardShare {
            account: validator,
            role: PublicLaneRewardRole::Validator,
            amount: Quantity::from(10_u64),
        }],
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("inactive validator should not receive rewards");

    assert!(
        matches!(&err, Error::InvariantViolation(msg) if msg.contains("not active")),
        "unexpected error: {err:?}"
    );
}

#[test]
fn record_rewards_rejects_mismatched_public_lane_validator_row() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(59);
    let (_sink, validator, reward_asset, _) = configure_reward_fixture(&mut stx, lane_id, 500);
    let record = stx
        .world
        .public_lane_validators
        .get_mut(&(lane_id, validator.clone()))
        .expect("validator record");
    record.lane_id = LaneId::new(60);
    record.status = PublicLaneValidatorStatus::Active;

    let err = reward_record(
        lane_id,
        1,
        reward_asset,
        Quantity::from(25_u64),
        vec![PublicLaneRewardShare {
            account: validator.clone(),
            role: PublicLaneRewardRole::Validator,
            amount: Quantity::from(25_u64),
        }],
    )
    .execute(&ALICE_ID, &mut stx)
    .expect_err("mismatched validator row must not receive rewards");

    assert!(
        matches!(err, Error::InvariantViolation(ref msg) if msg.contains("not active")),
        "unexpected error: {err:?}"
    );
    assert!(
        stx.world.public_lane_rewards.get(&(lane_id, 1)).is_none(),
        "rejected reward record must not be persisted"
    );
}

#[test]
fn update_validator_rewards_ignores_mismatched_public_lane_validator_rows() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let (validator, _, _, _) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(161);
    insert_validator_record_for_key(
        &mut stx,
        lane_id,
        LaneId::new(162),
        &validator,
        PublicLaneValidatorStatus::Active,
        Quantity::from(1_000_u64),
    );

    update_validator_rewards(
        &mut stx,
        lane_id,
        7,
        &[PublicLaneRewardShare {
            account: validator.clone(),
            role: PublicLaneRewardRole::Validator,
            amount: Quantity::from(10_u64),
        }],
    );

    let record = stx
        .world
        .public_lane_validators()
        .get(&(lane_id, validator))
        .expect("mismatched validator row remains present");
    assert_eq!(record.last_reward_epoch, None);
}

#[test]
fn pending_activation_auto_promotes_at_epoch_boundary() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 2);

    // Start at height 3 to avoid genesis, which allows immediate activation.
    let block1 = new_block_with_height(3);
    let mut state_block = state.block(block1.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, escrow, asset_def_id) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(1), &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");
    stx.apply();
    state_block.commit().unwrap();

    let block2 = new_block_with_height(4);
    let mut state_block2 = state.block(block2.as_ref().header());
    let stx2 = state_block2.transaction();
    stx2.apply();
    state_block2.commit().unwrap();

    let block3 = new_block_with_height(5);
    let view = state.view();
    let pending_record = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(1), validator.clone()))
        .cloned()
        .expect("record present after scheduling");
    assert!(
        matches!(
            pending_record.status,
            PublicLaneValidatorStatus::PendingActivation(2)
        ),
        "validator should remain pending until the next epoch"
    );
    drop(view);

    let state_block3 = state.block(block3.as_ref().header());
    let record = state_block3
        .world
        .public_lane_validators
        .get(&(LaneId::new(1), validator.clone()))
        .cloned()
        .expect("record present after scheduling");
    assert!(
        matches!(record.status, PublicLaneValidatorStatus::Active),
        "validator should auto-activate at the next epoch boundary"
    );
    assert_eq!(record.activation_epoch, Some(2));
    assert_eq!(record.activation_height, Some(5));
    state_block3.commit().unwrap();

    let view = state.view();
    let stored = view
        .world
        .public_lane_validators()
        .get(&(LaneId::new(1), validator.clone()))
        .expect("stored record");
    assert!(
        matches!(stored.status, PublicLaneValidatorStatus::Active),
        "persistent record should remain active"
    );
    assert_eq!(stored.activation_epoch, Some(2));
    assert_eq!(stored.activation_height, Some(5));

    let escrow_asset = AssetId::new(asset_def_id, escrow);
    assert!(
        view.world.assets().get(&escrow_asset).is_some(),
        "staking assets must remain bonded"
    );
}

#[test]
fn pending_activation_rejects_regressing_activation_height() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 2);

    let block1 = new_block_with_height(1);
    let mut state_block = state.block(block1.as_ref().header());
    let mut stx = state_block.transaction();

    let (validator, _, _, _) = prepare_accounts(&mut stx);
    validator_registration(LaneId::new(11), &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");
    let key = (LaneId::new(11), validator.clone());
    stx.world
        .public_lane_validators
        .get_mut(&key)
        .expect("pending record")
        .activation_height = Some(99);
    stx.apply();
    state_block.commit().unwrap();

    // Insert an intermediate block to keep heights monotonic before the activation block.
    let block2 = new_block_with_height(2);
    let mut mid_block = state.block(block2.as_ref().header());
    let mid_tx = mid_block.transaction();
    mid_tx.apply();
    mid_block.commit().unwrap();

    let block3 = new_block_with_height(3);
    let mut activation_block = state.block(block3.as_ref().header());
    let mut stx3 = activation_block.transaction();
    let err = finalize_pending_activations(&mut stx3)
        .expect_err("regressing activation height must be rejected");
    assert_invariant_contains(&err, "activation height cannot regress");
}

#[test]
fn unregister_peer_frees_validator_capacity() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);

    let (validator, _, _escrow, asset_def_id) = prepare_accounts(&mut stx);
    let (replacement, _kp) = gen_account_in("nexus");
    Register::account(Account::new(replacement.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    register_peer_for_account(&mut stx, &replacement);
    stx.commit_topology.get_mut().push(crate::PeerId::from(
        replacement
            .try_signatory()
            .expect("replacement is single-signatory")
            .clone(),
    ));
    Mint::asset_quantity(
        10_000u32,
        AssetId::new(asset_def_id.clone(), replacement.clone()),
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    validator_registration(LaneId::new(7), &validator)
        .execute(&validator, &mut stx)
        .expect("first validator should register");

    let second_attempt =
        validator_registration(LaneId::new(7), &replacement).execute(&replacement, &mut stx);
    assert!(
        matches!(&second_attempt, Err(Error::InvariantViolation(msg)) if msg.contains("maximum validator capacity")),
        "capacity guard should reject second validator: {second_attempt:?}"
    );

    Unregister::<Peer>::peer(crate::PeerId::from(
        validator
            .try_signatory()
            .expect("validator is single-signatory")
            .clone(),
    ))
    .execute(&ALICE_ID, &mut stx)
    .expect("unregister peer");

    validator_registration(LaneId::new(7), &replacement)
        .execute(&replacement, &mut stx)
        .expect("second validator should register after removal");

    let former = stx
        .world
        .public_lane_validators
        .get(&(LaneId::new(7), validator.clone()))
        .expect("former validator record");
    assert!(
        matches!(former.status, PublicLaneValidatorStatus::Exited),
        "unregistered peer should mark validator as exited"
    );
    let remaining_shares: Vec<_> = stx
        .world
        .public_lane_stake_shares
        .iter()
        .filter(|((lane, val, _), _)| *lane == LaneId::new(7) && val == &validator)
        .collect();
    assert!(
        remaining_shares.is_empty(),
        "stake shares for the removed peer must be cleared"
    );
}

#[test]
fn exiting_validators_finalize_before_capacity_check() {
    let state = setup_state();
    let block = new_block_with_height_and_time(1, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);

    let (validator, _delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(0);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");

    validator_exit(
        lane_id,
        &validator,
        stx.block_unix_timestamp_ms().saturating_add(5),
    )
    .execute(&validator, &mut stx)
    .expect("mark exiting validator");

    stx.apply();
    state_block.commit().unwrap();

    let block2 = new_block_with_height_and_time(2, 10);
    let mut state_block = state.block(block2.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);

    let (replacement, _kp) = gen_account_in("nexus");
    Register::account(Account::new(replacement.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let replacement_peer = register_peer_for_account(&mut stx, &replacement);
    stx.commit_topology.get_mut().push(replacement_peer);
    stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
    stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    stx.nexus.staking.slash_sink_account_id = escrow.to_string();
    finalize_validator_lifecycle(&mut stx).expect("finalize lifecycle before replacement");
    Mint::asset_quantity(
        10_000u32,
        AssetId::new(asset_def_id.clone(), replacement.clone()),
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    validator_registration(lane_id, &replacement)
        .execute(&replacement, &mut stx)
        .expect("replacement should register after exit release");

    let stale_record = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()));
    assert!(
        stale_record.is_none()
            || matches!(stale_record, Some(record) if matches!(record.status, PublicLaneValidatorStatus::Exited)),
        "exited validator should be pruned before replacement insert"
    );
    let remaining_shares: Vec<_> = stx
        .world
        .public_lane_stake_shares
        .iter()
        .filter(|((lane, val, _), _)| *lane == lane_id && val == &validator)
        .collect();
    assert!(
        remaining_shares.is_empty(),
        "exited validator stake shares must be cleared"
    );
}

#[test]
fn slashed_validator_can_exit_and_reregister() {
    let mut state = setup_state();
    set_epoch_length(&mut state, 2);

    let block = new_block_with_height_and_time(1, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);

    let (validator, _delegator, escrow, _asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(12);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");
    stx.apply();
    state_block.commit().unwrap();

    let block2 = new_block_with_height_and_time(2, 5);
    let mut state_block = state.block(block2.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);
    stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    stx.nexus.staking.slash_sink_account_id = escrow.to_string();

    validator_slash(
        lane_id,
        &validator,
        Hash::new("slash-reenter"),
        Quantity::from(100_u64),
        "violation",
    )
    .execute(&ALICE_ID, &mut stx)
    .expect("slash validator");

    validator_exit(lane_id, &validator, stx.block_unix_timestamp_ms())
        .execute(&validator, &mut stx)
        .expect("exit slashed validator");
    finalize_validator_lifecycle(&mut stx).expect("finalize exit lifecycle");
    stx.apply();
    state_block.commit().unwrap();

    let exited = state
        .view()
        .world
        .public_lane_validators()
        .get(&(lane_id, validator.clone()))
        .cloned()
        .expect("exited record retained");
    assert!(
        matches!(exited.status, PublicLaneValidatorStatus::Exited),
        "validator should be marked exited after exit finalizer"
    );

    let block3 = new_block_with_height_and_time(3, 10);
    let mut state_block = state.block(block3.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);
    stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
    stx.nexus.staking.slash_sink_account_id = escrow.to_string();

    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("re-register exited validator after slash");

    let record = stx
        .world
        .public_lane_validators
        .get(&(lane_id, validator.clone()))
        .expect("re-registered record");
    assert!(
        matches!(
            record.status,
            PublicLaneValidatorStatus::PendingActivation(_)
        ),
        "re-registration should restart at pending activation"
    );
    let shares: Vec<_> = stx
        .world
        .public_lane_stake_shares
        .iter()
        .filter(|((lane, val, _), _)| *lane == lane_id && val == &validator)
        .collect();
    assert_eq!(
        shares.len(),
        1,
        "stake shares must be rebuilt for the re-registered validator"
    );

    stx.apply();
    state_block.commit().unwrap();
}

#[test]
#[allow(clippy::too_many_lines)]
fn exiting_validator_blocks_capacity_until_release() {
    let state = setup_state();
    let block = new_block_with_height_and_time(1, 0);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.nexus.staking.max_validators = nonzero!(1u32);

    let (validator, _delegator, escrow, asset_def_id) = prepare_accounts(&mut stx);
    let lane_id = LaneId::new(10);
    validator_registration(lane_id, &validator)
        .execute(&validator, &mut stx)
        .expect("register validator");

    let release_at_ms = stx.block_unix_timestamp_ms().saturating_add(50);
    validator_exit(lane_id, &validator, release_at_ms)
        .execute(&validator, &mut stx)
        .expect("mark validator exiting");

    stx.apply();
    state_block.commit().unwrap();

    // Prepare a replacement validator with bonded stake and a registered peer.
    let block2 = new_block_with_height_and_time(2, 10);
    let mut state_block = state.block(block2.as_ref().header());
    let replacement = {
        let mut stx = state_block.transaction();
        let (replacement, _kp) = gen_account_in("nexus");
        Register::account(Account::new(replacement.clone()))
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
        let replacement_peer = register_peer_for_account(&mut stx, &replacement);
        stx.commit_topology.get_mut().push(replacement_peer.clone());
        stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
        stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
        stx.nexus.staking.slash_sink_account_id = escrow.to_string();
        Mint::asset_quantity(
            10_000u32,
            AssetId::new(asset_def_id.clone(), replacement.clone()),
        )
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
        stx.apply();
        replacement
    };
    state_block.commit().unwrap();

    // Capacity is still consumed while the original validator is exiting.
    let block3 = new_block_with_height_and_time(3, 10);
    let mut state_block = state.block(block3.as_ref().header());
    {
        let mut stx = state_block.transaction();
        stx.nexus.staking.max_validators = nonzero!(1u32);
        stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
        stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
        stx.nexus.staking.slash_sink_account_id = escrow.to_string();
        let err = validator_registration(lane_id, &replacement)
            .execute(&replacement, &mut stx)
            .expect_err("capacity should remain consumed until exit finalizes");
        assert_invariant_contains(&err, "maximum validator capacity");
        drop(stx);
    }
    state_block.commit().unwrap();

    // After the release timestamp elapses, exit finalization frees capacity.
    let block4 = new_block_with_height_and_time(4, 60);
    let mut state_block = state.block(block4.as_ref().header());
    {
        let mut stx = state_block.transaction();
        stx.nexus.staking.max_validators = nonzero!(1u32);
        stx.nexus.staking.stake_asset_id = asset_def_id.to_string();
        stx.nexus.staking.stake_escrow_account_id = escrow.to_string();
        stx.nexus.staking.slash_sink_account_id = escrow.to_string();
        validator_registration(lane_id, &replacement)
            .execute(&replacement, &mut stx)
            .expect("capacity should free after exit release");
        stx.apply();
    }
    state_block.commit().unwrap();

    let view = state.view();
    let roster = view
        .world
        .public_lane_validators()
        .iter()
        .filter(|((lane, _), _)| *lane == lane_id)
        .map(|((_, id), record)| (id.clone(), record.status.clone()))
        .collect::<Vec<_>>();
    assert!(
        roster.iter().any(|(id, status)| id == &replacement
            && matches!(status, PublicLaneValidatorStatus::PendingActivation(_))),
        "replacement should be admitted after exit finalizes"
    );
    assert!(
        roster
            .iter()
            .any(|(id, status)| id == &validator
                && matches!(status, PublicLaneValidatorStatus::Exited)),
        "exiting validator should finalize to Exited"
    );
}

#[test]
fn stake_snapshot_ignores_disabled_peer() {
    let (state, block) = setup_state_and_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    let lane_id = LaneId::new(15);
    set_public_stake_lane(&mut stx, 16, lane_id, "stake-snapshot-15");

    let (validator, _, _escrow, _asset_def_id) = prepare_accounts(&mut stx);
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
            .expect("active validator should appear before key disable");
        assert!(
            roster.contains(&validator_peer),
            "active validator should be present before disable"
        );
    }

    let block = new_block_with_height(2);
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    seed_validator_consensus_key(&mut stx, &validator_peer, ConsensusKeyStatus::Disabled);
    stx.apply();
    record_block_commit(&mut state_block, &block);
    state_block.commit().unwrap();

    let view = state.view();
    let roster =
        crate::state::StakeSnapshot::epoch_validator_peer_ids(&view, 0).unwrap_or_default();
    assert!(
        !roster.contains(&validator_peer),
        "disabled consensus key should remove validator from snapshot"
    );
}
