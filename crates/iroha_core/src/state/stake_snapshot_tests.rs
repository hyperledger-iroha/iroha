use core::num::NonZeroU32;

use iroha_config::parameters::actual::{LaneConfig as DerivedLaneConfig, LaneValidatorMode};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::AccountId as DMAccountId,
    consensus::{ConsensusKeyRecord, ConsensusKeyStatus},
    metadata::Metadata,
    nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneVisibility},
};
use iroha_primitives::{numeric::Quantity, unique_vec::UniqueVec};

use super::{PublicLaneValidatorStatus as ValidatorStatus, *};

fn seed_consensus_key(
    world_block: &mut WorldBlock<'_>,
    peer: &PeerId,
    status: ConsensusKeyStatus,
    activation_height: u64,
) {
    let ident = derive_validator_key_id(peer.public_key());
    let mut record = ConsensusKeyRecord {
        id: ident,
        public_key: peer.public_key().clone(),
        pop: None,
        activation_height,
        expiry_height: None,
        hsm: None,
        replaces: None,
        status,
    };
    if matches!(record.status, ConsensusKeyStatus::Disabled) {
        record.expiry_height = Some(activation_height);
    }
    world_block
        .consensus_keys
        .insert(record.id.clone(), record.clone());
    let pk = record.public_key.to_string();
    let mut by_pk = world_block
        .consensus_keys_by_pk
        .get(&pk)
        .cloned()
        .unwrap_or_default();
    if !by_pk.contains(&record.id) {
        by_pk.push(record.id.clone());
        world_block.consensus_keys_by_pk.insert(pk, by_pk);
    }
}

fn blank_stake_state() -> State {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    State::new(World::default(), std::sync::Arc::clone(&kura), query)
}

fn public_lane_validator_record(
    identity: (LaneId, DMAccountId),
    peer_and_stake_account: (PeerId, DMAccountId),
    stakes: (Quantity, Quantity),
    metadata_and_status: (Metadata, ValidatorStatus),
) -> PublicLaneValidatorRecord {
    let (lane_id, validator) = identity;
    let (peer_id, stake_account) = peer_and_stake_account;
    let (total_stake, self_stake) = stakes;
    let (metadata, status) = metadata_and_status;
    PublicLaneValidatorRecord {
        lane_id,
        validator,
        peer_id,
        stake_account,
        total_stake,
        self_stake,
        metadata,
        status,
        activation_epoch: None,
        activation_height: None,
        last_reward_epoch: None,
    }
}

fn jailed_validator_status(reason: &str) -> ValidatorStatus {
    ValidatorStatus::Jailed(reason.to_string())
}

#[test]
fn consensus_key_pop_lookup_uses_index_and_fallback() {
    let keypair = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer_id = PeerId::new(keypair.public_key().clone());
    let pop = iroha_crypto::bls_normal_pop_prove(keypair.private_key()).expect("pop for test key");
    let id = derive_validator_key_id(peer_id.public_key());
    let record = ConsensusKeyRecord {
        id: id.clone(),
        public_key: peer_id.public_key().clone(),
        pop: Some(pop.clone()),
        activation_height: 0,
        expiry_height: None,
        hsm: None,
        replaces: None,
        status: ConsensusKeyStatus::Active,
    };

    let indexed_world = World::default();
    {
        let mut block = indexed_world.block();
        block.consensus_keys.insert(id.clone(), record.clone());
        block
            .consensus_keys_by_pk
            .insert(peer_id.public_key().to_string(), vec![id.clone()]);
        block.commit();
    }
    let indexed_view = indexed_world.view();
    let indexed_pop = consensus_key_pop_for_public_key(&indexed_view, peer_id.public_key());
    assert_eq!(indexed_pop.as_deref(), Some(pop.as_slice()));

    let fallback_world = World::default();
    {
        let mut block = fallback_world.block();
        block.consensus_keys.insert(id, record);
        block.commit();
    }
    let fallback_view = fallback_world.view();
    let fallback_pop = consensus_key_pop_for_public_key(&fallback_view, peer_id.public_key());
    assert_eq!(fallback_pop.as_deref(), Some(pop.as_slice()));
}

#[test]
fn world_register_validator_pop_for_testing_seeds_consensus_lookup() {
    let keypair = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let pop = iroha_crypto::bls_normal_pop_prove(keypair.private_key()).expect("pop for test key");
    let mut world = World::default();

    world.register_validator_pop_for_testing(keypair.public_key().clone(), pop.clone());

    let view = world.view();
    let resolved = consensus_key_pop_for_public_key(&view, keypair.public_key());
    assert_eq!(resolved.as_deref(), Some(pop.as_slice()));
}

#[test]
fn public_lane_economic_records_match_storage_keys() {
    let validator = DMAccountId::of(crate::state::checked_keypair().public_key().clone());
    let staker = DMAccountId::of(crate::state::checked_keypair().public_key().clone());
    let key = (LaneId::new(41), validator.clone(), staker.clone());
    let mut share = PublicLaneStakeShare {
        lane_id: key.0,
        validator: validator.clone(),
        staker: staker.clone(),
        bonded: iroha_primitives::numeric::Quantity::from(100_u32),
        pending_unbonds: BTreeMap::new(),
        metadata: Metadata::default(),
    };

    assert!(public_lane_stake_share_matches_key(&key, &share));
    share.lane_id = LaneId::new(42);
    assert!(!public_lane_stake_share_matches_key(&key, &share));
    share.lane_id = key.0;
    share.validator = DMAccountId::of(crate::state::checked_keypair().public_key().clone());
    assert!(!public_lane_stake_share_matches_key(&key, &share));
    share.validator = validator.clone();
    share.staker = DMAccountId::of(crate::state::checked_keypair().public_key().clone());
    assert!(!public_lane_stake_share_matches_key(&key, &share));

    let reward_asset_definition = AssetDefinitionId::new(
        DomainId::try_new("publiclane", "universal").expect("reward asset domain"),
        "recordmatch".parse().expect("reward asset name"),
    );
    let reward_key = (LaneId::new(43), 7);
    let mut reward = PublicLaneRewardRecord {
        lane_id: reward_key.0,
        epoch: reward_key.1,
        asset: AssetId::new(reward_asset_definition, validator),
        total_reward: iroha_primitives::numeric::Quantity::from(10_u32),
        shares: Vec::new(),
        metadata: Metadata::default(),
    };

    assert!(public_lane_reward_record_matches_key(&reward_key, &reward));
    reward.lane_id = LaneId::new(44);
    assert!(!public_lane_reward_record_matches_key(&reward_key, &reward));
    reward.lane_id = reward_key.0;
    reward.epoch = reward_key.1 + 1;
    assert!(!public_lane_reward_record_matches_key(&reward_key, &reward));
}

#[test]
fn nexus_active_lanes_require_catalog_geometry_and_dataspace_agreement() {
    let stale_lane = LaneId::new(1);
    let mut disabled_nexus = iroha_config::parameters::actual::Nexus::default();
    disabled_nexus.enabled = false;
    assert_eq!(nexus_active_lane_ids(&disabled_nexus), BTreeSet::new());
    assert_eq!(
        nexus_active_lane_dataspace(LaneId::SINGLE, &disabled_nexus),
        None,
        "disabled Nexus must not expose the default lane as active"
    );

    let stale_geometry_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: stale_lane,
                alias: "stale-geometry".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("stale geometry catalog");
    let mut missing_catalog_lane = iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_catalog: LaneCatalog::new(
            NonZeroU32::new(1).expect("nonzero lane count"),
            vec![LaneConfig::default()],
        )
        .expect("active lane catalog"),
        ..Default::default()
    };
    missing_catalog_lane.lane_config = DerivedLaneConfig::from_catalog(&stale_geometry_catalog);

    assert_eq!(
        nexus_active_lane_ids(&missing_catalog_lane),
        BTreeSet::from([LaneId::SINGLE]),
        "stale derived geometry must not make a removed catalog lane active"
    );
    assert_eq!(
        nexus_active_lane_dataspace(stale_lane, &missing_catalog_lane),
        None
    );

    let other_dataspace = DataSpaceId::new(9);
    let authoritative_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: stale_lane,
                alias: "catalog-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("authoritative lane catalog");
    let drifted_geometry_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: stale_lane,
                dataspace_id: other_dataspace,
                alias: "catalog-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("drifted geometry catalog");
    let mut mismatched_geometry = iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_catalog: authoritative_catalog,
        dataspace_catalog: DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: other_dataspace,
                alias: "other".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("dataspace catalog"),
        ..Default::default()
    };
    mismatched_geometry.lane_config = DerivedLaneConfig::from_catalog(&drifted_geometry_catalog);

    assert_eq!(
        nexus_active_lane_ids(&mismatched_geometry),
        BTreeSet::from([LaneId::SINGLE]),
        "catalog/geometry dataspace drift must fail closed"
    );
    assert_eq!(
        nexus_active_lane_dataspace(stale_lane, &mismatched_geometry),
        None
    );
}

#[test]
fn nexus_active_lane_ids_exclude_autoscale_reserved_lanes() {
    let manual_elastic_lane = LaneId::new(1);
    let autoscale_lane = LaneId::new(2);
    let manual_sidecar = LaneId::new(9);
    let mut autoscale_config = LaneConfig {
        id: autoscale_lane,
        alias: "elastic-lane-2".to_owned(),
        ..LaneConfig::default()
    };
    autoscale_config
        .metadata
        .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
    autoscale_config
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_owned(), "1".to_owned());
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(10).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: manual_elastic_lane,
                alias: "manual-elastic-slot".to_owned(),
                ..LaneConfig::default()
            },
            autoscale_config,
            LaneConfig {
                id: manual_sidecar,
                alias: "manual-sidecar".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("mixed autoscale lane catalog");
    let mut nexus = iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_catalog,
        ..Default::default()
    };
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(3_u32);
    nexus.lane_config = DerivedLaneConfig::from_catalog(&nexus.lane_catalog);

    assert_eq!(
        nexus_active_lane_ids(&nexus),
        BTreeSet::from([LaneId::SINGLE, manual_sidecar]),
        "stake-active lane filters must exclude autoscale-owned lanes and manual occupants of the elastic range"
    );
}

#[test]
fn nexus_active_lane_dataspace_at_height_respects_autoscale_created_height() {
    let autoscale_lane = LaneId::new(1);
    let manual_elastic_lane = LaneId::new(2);
    let mut autoscale_config = LaneConfig {
        id: autoscale_lane,
        alias: "elastic-lane-1".to_owned(),
        ..LaneConfig::default()
    };
    autoscale_config
        .metadata
        .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
    autoscale_config
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_owned(), "7".to_owned());
    attach_synthetic_autoscale_committee_for_test(&mut autoscale_config);
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(3).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            autoscale_config,
            LaneConfig {
                id: manual_elastic_lane,
                alias: "manual-elastic-slot".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("autoscale lane catalog");
    let mut nexus = iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_catalog,
        ..Default::default()
    };
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(3_u32);
    nexus.lane_config = DerivedLaneConfig::from_catalog(&nexus.lane_catalog);

    assert_eq!(
        nexus_active_lane_dataspace_at_height(autoscale_lane, &nexus, 6),
        None,
        "future-created autoscale lane must be inactive before creation height"
    );
    assert_eq!(
        nexus_active_lane_dataspace_at_height(autoscale_lane, &nexus, 7),
        Some(DataSpaceId::UNIVERSAL),
        "valid autoscale lane must become active at creation height"
    );
    assert_eq!(
        nexus_active_lane_dataspace_at_height(manual_elastic_lane, &nexus, 7),
        None,
        "manual occupants of the autoscale elastic range must stay inactive"
    );
    assert_eq!(
        nexus_active_lane_ids_at_height(&nexus, 6),
        BTreeSet::from([LaneId::SINGLE]),
        "future-created autoscale lanes must not appear in active height-aware lane sets"
    );
    assert_eq!(
        nexus_active_lane_ids_at_height(&nexus, 7),
        BTreeSet::from([LaneId::SINGLE, autoscale_lane]),
        "valid autoscale lanes must appear once their creation height is reached"
    );
}

#[test]
fn nexus_lane_active_for_authority_requires_dataspace_match() {
    let private_dataspace = DataSpaceId::new(9);
    let private_lane = LaneId::new(4);
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(5).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: private_lane,
                dataspace_id: private_dataspace,
                alias: "private-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("private lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: private_dataspace,
            alias: "private".to_owned(),
            ..DataSpaceMetadata::default()
        },
    ])
    .expect("private dataspace catalog");
    let mut nexus = iroha_config::parameters::actual::Nexus {
        enabled: true,
        lane_catalog,
        dataspace_catalog,
        ..Default::default()
    };
    nexus.lane_config = DerivedLaneConfig::from_catalog(&nexus.lane_catalog);

    assert!(
        nexus_lane_active_for_authority(private_lane, private_dataspace, &nexus, 7),
        "matching non-default lane/dataspace binding should remain active"
    );
    assert!(
        !nexus_lane_active_for_authority(private_lane, DataSpaceId::UNIVERSAL, &nexus, 7),
        "forged dataspace context must not make an active lane authoritative"
    );
    assert_eq!(
        nexus_active_lane_dataspace_at_height(private_lane, &nexus, 7),
        Some(private_dataspace),
        "public active-lane lookup should still return the catalog-owned dataspace"
    );

    let mut missing_dataspace = nexus.clone();
    missing_dataspace.dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata::default()])
        .expect("universal-only dataspace catalog");

    assert!(
        !nexus_lane_active_for_authority(private_lane, private_dataspace, &missing_dataspace, 7),
        "lanes bound to removed dataspaces must not remain authoritative"
    );
    assert_eq!(
        nexus_active_lane_dataspace_at_height(private_lane, &missing_dataspace, 7),
        None,
        "public active-lane lookup must also require the dataspace catalog entry"
    );
}

#[test]
fn validator_lane_ids_for_peers_ignore_inactive_public_lane_records() {
    let world = World::default();
    let active_kp = crate::state::checked_keypair();
    let jailed_kp = crate::state::checked_keypair();
    let exiting_kp = crate::state::checked_keypair();
    let mismatched_kp = crate::state::checked_keypair();

    let active_peer = PeerId::from(active_kp.public_key().clone());
    let jailed_peer = PeerId::from(jailed_kp.public_key().clone());
    let exiting_peer = PeerId::from(exiting_kp.public_key().clone());
    let mismatched_peer = PeerId::from(mismatched_kp.public_key().clone());
    let active_validator = DMAccountId::of(active_kp.public_key().clone());
    let jailed_validator = DMAccountId::of(jailed_kp.public_key().clone());
    let exiting_validator = DMAccountId::of(exiting_kp.public_key().clone());
    let mismatched_validator = DMAccountId::of(mismatched_kp.public_key().clone());

    {
        let mut block = world.public_lane_validators.block();
        block.insert(
            (LaneId::new(1), active_validator.clone()),
            public_lane_validator_record(
                (LaneId::new(1), active_validator.clone()),
                (active_peer.clone(), active_validator),
                (Quantity::from(10_u32), Quantity::from(10_u32)),
                (Metadata::default(), ValidatorStatus::Active),
            ),
        );
        block.insert(
            (LaneId::new(2), jailed_validator.clone()),
            public_lane_validator_record(
                (LaneId::new(2), jailed_validator.clone()),
                (jailed_peer.clone(), jailed_validator),
                (Quantity::from(20_u32), Quantity::from(20_u32)),
                (Metadata::default(), jailed_validator_status("downtime")),
            ),
        );
        block.insert(
            (LaneId::new(3), exiting_validator.clone()),
            public_lane_validator_record(
                (LaneId::new(3), exiting_validator.clone()),
                (exiting_peer.clone(), exiting_validator),
                (Quantity::from(30_u32), Quantity::from(30_u32)),
                (Metadata::default(), ValidatorStatus::Exiting(7)),
            ),
        );
        block.insert(
            (LaneId::new(4), mismatched_validator.clone()),
            public_lane_validator_record(
                (LaneId::new(5), mismatched_validator.clone()),
                (mismatched_peer.clone(), mismatched_validator),
                (Quantity::from(40_u32), Quantity::from(40_u32)),
                (Metadata::default(), ValidatorStatus::Active),
            ),
        );
        block.commit();
    }

    let view = world.view();
    assert_eq!(
        validator_lane_ids_for_peers(
            &view,
            [&active_peer, &jailed_peer, &exiting_peer, &mismatched_peer]
        ),
        BTreeSet::from([LaneId::new(1)]),
        "only active validator records with matching storage-key and embedded lanes should influence live lane scope"
    );
    assert!(
        validator_lane_ids_for_peer(&view, &jailed_peer).is_empty(),
        "inactive single-peer records must not retain stale lane scope"
    );
    assert!(
        validator_lane_ids_for_peer(&view, &mismatched_peer).is_empty(),
        "mismatched key/record lane ids must not retain stale lane scope"
    );
}

#[test]
fn state_block_due_activation_ignores_mismatched_public_lane_validator_rows() {
    let world = World::default();
    let valid_kp = crate::state::checked_keypair();
    let mismatched_kp = crate::state::checked_keypair();
    let valid_validator = DMAccountId::of(valid_kp.public_key().clone());
    let mismatched_validator = DMAccountId::of(mismatched_kp.public_key().clone());
    let valid_lane = LaneId::new(11);
    let mismatched_key_lane = LaneId::new(12);
    let mismatched_record_lane = LaneId::new(13);

    {
        let mut block = world.public_lane_validators.block();
        block.insert(
            (valid_lane, valid_validator.clone()),
            public_lane_validator_record(
                (valid_lane, valid_validator.clone()),
                (
                    PeerId::from(valid_kp.public_key().clone()),
                    valid_validator.clone(),
                ),
                (Quantity::from(10_u32), Quantity::from(10_u32)),
                (Metadata::default(), ValidatorStatus::PendingActivation(3)),
            ),
        );
        block.insert(
            (mismatched_key_lane, mismatched_validator.clone()),
            public_lane_validator_record(
                (mismatched_record_lane, mismatched_validator.clone()),
                (
                    PeerId::from(mismatched_kp.public_key().clone()),
                    mismatched_validator.clone(),
                ),
                (Quantity::from(20_u32), Quantity::from(20_u32)),
                (Metadata::default(), ValidatorStatus::PendingActivation(3)),
            ),
        );
        block.commit();
    }

    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = State::new_for_testing(world, std::sync::Arc::clone(&kura), query);
    let header = BlockHeader::new(
        core::num::NonZeroU64::new(9).expect("non-zero height"),
        None,
        None,
        None,
        0,
        0,
    );
    let mut state_block = state.block(header);

    state_block.activate_due_public_lane_validators(3);

    let valid = state_block
        .world
        .public_lane_validators
        .get(&(valid_lane, valid_validator))
        .expect("valid pending validator remains present");
    assert!(matches!(valid.status, PublicLaneValidatorStatus::Active));
    assert_eq!(valid.activation_epoch, Some(3));
    assert_eq!(valid.activation_height, Some(9));

    let mismatched = state_block
        .world
        .public_lane_validators
        .get(&(mismatched_key_lane, mismatched_validator))
        .expect("mismatched pending validator remains present");
    assert!(
        matches!(
            mismatched.status,
            PublicLaneValidatorStatus::PendingActivation(3)
        ),
        "mismatched key/record rows must not auto-promote to Active"
    );
    assert_eq!(mismatched.activation_epoch, None);
    assert_eq!(mismatched.activation_height, None);
}

#[test]
fn state_block_clears_only_expired_vrf_public_lane_jails() {
    let world = World::default();
    let expired_kp = crate::state::checked_keypair();
    let current_kp = crate::state::checked_keypair();
    let generic_kp = crate::state::checked_keypair();
    let mismatched_kp = crate::state::checked_keypair();
    let expired_validator = DMAccountId::of(expired_kp.public_key().clone());
    let current_validator = DMAccountId::of(current_kp.public_key().clone());
    let generic_validator = DMAccountId::of(generic_kp.public_key().clone());
    let mismatched_validator = DMAccountId::of(mismatched_kp.public_key().clone());

    let record = |lane_id, validator: DMAccountId, peer_key, status| PublicLaneValidatorRecord {
        lane_id,
        validator: validator.clone(),
        peer_id: PeerId::from(peer_key),
        stake_account: validator,
        total_stake: iroha_primitives::numeric::Quantity::from(10_u32),
        self_stake: iroha_primitives::numeric::Quantity::from(10_u32),
        metadata: Metadata::default(),
        status,
        activation_epoch: Some(1),
        activation_height: Some(1),
        last_reward_epoch: None,
    };

    {
        let mut block = world.public_lane_validators.block();
        block.insert(
            (LaneId::new(21), expired_validator.clone()),
            record(
                LaneId::new(21),
                expired_validator.clone(),
                expired_kp.public_key().clone(),
                PublicLaneValidatorStatus::Jailed("vrf_penalty_epoch_2".to_string()),
            ),
        );
        block.insert(
            (LaneId::new(22), current_validator.clone()),
            record(
                LaneId::new(22),
                current_validator.clone(),
                current_kp.public_key().clone(),
                PublicLaneValidatorStatus::Jailed("vrf_penalty_epoch_3".to_string()),
            ),
        );
        block.insert(
            (LaneId::new(23), generic_validator.clone()),
            record(
                LaneId::new(23),
                generic_validator.clone(),
                generic_kp.public_key().clone(),
                PublicLaneValidatorStatus::Jailed("downtime".to_string()),
            ),
        );
        block.insert(
            (LaneId::new(24), mismatched_validator.clone()),
            record(
                LaneId::new(25),
                mismatched_validator.clone(),
                mismatched_kp.public_key().clone(),
                PublicLaneValidatorStatus::Jailed("vrf_penalty_epoch_2".to_string()),
            ),
        );
        block.commit();
    }

    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = State::new_for_testing(world, std::sync::Arc::clone(&kura), query);
    let header = BlockHeader::new(
        core::num::NonZeroU64::new(13).expect("non-zero height"),
        None,
        None,
        None,
        0,
        0,
    );
    let mut state_block = state.block(header);

    state_block.clear_expired_vrf_public_lane_jails(3);

    let expired = state_block
        .world
        .public_lane_validators
        .get(&(LaneId::new(21), expired_validator))
        .expect("expired VRF-jailed validator remains present");
    assert!(matches!(expired.status, PublicLaneValidatorStatus::Active));

    let current = state_block
        .world
        .public_lane_validators
        .get(&(LaneId::new(22), current_validator))
        .expect("current VRF-jailed validator remains present");
    assert!(matches!(
        current.status,
        PublicLaneValidatorStatus::Jailed(ref reason) if reason == "vrf_penalty_epoch_3"
    ));

    let generic = state_block
        .world
        .public_lane_validators
        .get(&(LaneId::new(23), generic_validator))
        .expect("generic-jailed validator remains present");
    assert!(matches!(
        generic.status,
        PublicLaneValidatorStatus::Jailed(ref reason) if reason == "downtime"
    ));

    let mismatched = state_block
        .world
        .public_lane_validators
        .get(&(LaneId::new(24), mismatched_validator))
        .expect("mismatched VRF-jailed validator remains present");
    assert!(matches!(
        mismatched.status,
        PublicLaneValidatorStatus::Jailed(ref reason) if reason == "vrf_penalty_epoch_2"
    ));
}

#[test]
fn public_lane_snapshot_ignores_stale_geometry_for_removed_catalog_lane() {
    let mut state = blank_stake_state();
    let stale_lane = LaneId::new(1);
    let stale_geometry_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: stale_lane,
                alias: "stale-geometry".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("stale geometry catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.staking.min_validator_stake = 1_u64.into();
        nexus.staking.public_validator_mode = LaneValidatorMode::StakeElected;
        nexus.lane_catalog = LaneCatalog::new(
            NonZeroU32::new(1).expect("nonzero lane count"),
            vec![LaneConfig::default()],
        )
        .expect("authoritative active catalog");
        nexus.lane_config = DerivedLaneConfig::from_catalog(&stale_geometry_catalog);
    }

    let live_kp = crate::state::checked_keypair();
    let stale_kp = crate::state::checked_keypair();
    let live_peer = PeerId::from(live_kp.public_key().clone());
    let stale_peer = PeerId::from(stale_kp.public_key().clone());
    let live_validator = DMAccountId::of(live_kp.public_key().clone());
    let stale_validator = DMAccountId::of(stale_kp.public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(live_peer.clone());
        let _ = peers.push(stale_peer.clone());
    }
    seed_consensus_key(&mut wb, &live_peer, ConsensusKeyStatus::Active, 0);
    seed_consensus_key(&mut wb, &stale_peer, ConsensusKeyStatus::Active, 0);
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, live_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, live_validator.clone()),
            (live_peer.clone(), live_validator),
            (Quantity::from(10_u32), Quantity::from(10_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (stale_lane, stale_validator.clone()),
        public_lane_validator_record(
            (stale_lane, stale_validator.clone()),
            (stale_peer.clone(), stale_validator),
            (Quantity::from(10_000_u32), Quantity::from(10_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(
        roster,
        vec![live_peer],
        "stale derived geometry must not let a removed catalog lane influence NPoS roster selection"
    );
    assert!(
        !roster.contains(&stale_peer),
        "high-stake validator on stale geometry-only lane must be ignored"
    );
}

#[test]
fn public_lane_validator_reset_updates_treat_key_or_record_lane_as_reset_owner() {
    let world = World::default();
    let reset_lane = LaneId::new(41);
    let retained_lane = LaneId::new(42);
    let revivable_key_owned_kp = crate::state::checked_keypair();
    let revivable_record_owned_kp = crate::state::checked_keypair();
    let terminal_key_owned_kp = crate::state::checked_keypair();
    let unrelated_kp = crate::state::checked_keypair();
    let mismatched_key_owned_kp = crate::state::checked_keypair();
    let mismatched_key_record_kp = crate::state::checked_keypair();
    let mismatched_record_key_kp = crate::state::checked_keypair();
    let mismatched_record_owned_kp = crate::state::checked_keypair();
    let revivable_key_owned = DMAccountId::of(revivable_key_owned_kp.public_key().clone());
    let revivable_record_owned = DMAccountId::of(revivable_record_owned_kp.public_key().clone());
    let terminal_key_owned = DMAccountId::of(terminal_key_owned_kp.public_key().clone());
    let unrelated = DMAccountId::of(unrelated_kp.public_key().clone());
    let mismatched_key_owned = DMAccountId::of(mismatched_key_owned_kp.public_key().clone());
    let mismatched_key_record = DMAccountId::of(mismatched_key_record_kp.public_key().clone());
    let mismatched_record_key = DMAccountId::of(mismatched_record_key_kp.public_key().clone());
    let mismatched_record_owned = DMAccountId::of(mismatched_record_owned_kp.public_key().clone());
    let record_for = |lane_id: LaneId,
                      validator: AccountId,
                      peer_id: PeerId,
                      status: PublicLaneValidatorStatus| {
        PublicLaneValidatorRecord {
            lane_id,
            validator: validator.clone(),
            peer_id,
            stake_account: validator,
            total_stake: iroha_primitives::numeric::Quantity::from(10_u32),
            self_stake: iroha_primitives::numeric::Quantity::from(10_u32),
            metadata: Metadata::default(),
            status,
            activation_epoch: None,
            activation_height: None,
            last_reward_epoch: None,
        }
    };

    {
        let mut block = world.public_lane_validators.block();
        block.insert(
            (reset_lane, revivable_key_owned.clone()),
            record_for(
                retained_lane,
                revivable_key_owned.clone(),
                PeerId::from(revivable_key_owned_kp.public_key().clone()),
                PublicLaneValidatorStatus::Active,
            ),
        );
        block.insert(
            (retained_lane, revivable_record_owned.clone()),
            record_for(
                reset_lane,
                revivable_record_owned.clone(),
                PeerId::from(revivable_record_owned_kp.public_key().clone()),
                PublicLaneValidatorStatus::Jailed("stale embedded lane".to_string()),
            ),
        );
        block.insert(
            (reset_lane, mismatched_key_owned.clone()),
            record_for(
                retained_lane,
                mismatched_key_record.clone(),
                PeerId::from(mismatched_key_record_kp.public_key().clone()),
                PublicLaneValidatorStatus::Active,
            ),
        );
        block.insert(
            (retained_lane, mismatched_record_key.clone()),
            record_for(
                reset_lane,
                mismatched_record_owned.clone(),
                PeerId::from(mismatched_record_owned_kp.public_key().clone()),
                PublicLaneValidatorStatus::Active,
            ),
        );
        block.insert(
            (reset_lane, terminal_key_owned.clone()),
            record_for(
                reset_lane,
                terminal_key_owned.clone(),
                PeerId::from(terminal_key_owned_kp.public_key().clone()),
                PublicLaneValidatorStatus::Exiting(9),
            ),
        );
        block.insert(
            (retained_lane, unrelated.clone()),
            record_for(
                retained_lane,
                unrelated.clone(),
                PeerId::from(unrelated_kp.public_key().clone()),
                PublicLaneValidatorStatus::Active,
            ),
        );
        block.commit();
    }

    let view = world.public_lane_validators.view();
    let updates = super::public_lane_validator_reset_updates(&view, &BTreeSet::from([reset_lane]));

    assert_eq!(
        updates.len(),
        4,
        "only revivable records owned by the reset lane key or embedded lane should update, even when the embedded validator account is stale"
    );
    for (key, record) in &updates {
        assert!(
            matches!(record.status, PublicLaneValidatorStatus::Exited),
            "reset-owned revivable validator {key:?} must be terminalized"
        );
    }
    assert!(
        updates
            .iter()
            .any(|(key, _)| key == &(reset_lane, revivable_key_owned.clone())),
        "storage-key ownership must be treated as reset ownership"
    );
    assert!(
        updates
            .iter()
            .any(|(key, _)| key == &(retained_lane, revivable_record_owned.clone())),
        "embedded record-lane ownership must be treated as reset ownership"
    );
    assert!(
        updates
            .iter()
            .any(|(key, _)| key == &(reset_lane, mismatched_key_owned.clone())),
        "storage-key reset ownership must terminalize stale rows even when the embedded validator account differs"
    );
    assert!(
        updates
            .iter()
            .any(|(key, _)| key == &(retained_lane, mismatched_record_key.clone())),
        "embedded record-lane reset ownership must terminalize stale rows even when the storage-key validator differs"
    );
    assert!(
        updates
            .iter()
            .all(|(key, _)| key != &(reset_lane, terminal_key_owned.clone())),
        "terminal reset-lane validators must remain terminal audit records"
    );
    assert!(
        updates
            .iter()
            .all(|(key, _)| key != &(retained_lane, unrelated.clone())),
        "unrelated active validators must be preserved"
    );
}

#[test]
fn council_members_map_to_peer_ids_in_epoch_roster() {
    // Build a minimal state with blank Kura/query
    let state = blank_stake_state();

    // Generate three peer keypairs and set them as world peers
    let kp: Vec<KeyPair> = (0..3).map(|_| crate::state::checked_keypair()).collect();
    let mut wb = state.world.block();
    let peers_vec: UniqueVec<PeerId> = {
        let mut uv = UniqueVec::new();
        for k in &kp {
            let _ = uv.push(PeerId::from(k.public_key().clone()));
        }
        uv
    };
    *wb.peers.get_mut() = peers_vec;
    let peers: Vec<_> = wb.peers.clone().into_iter().collect();
    for peer in peers {
        seed_consensus_key(&mut wb, &peer, ConsensusKeyStatus::Active, 0);
    }
    // Build a council state with member accounts whose signatories match peers [1,0]
    let members = vec![
        DMAccountId::of(kp[1].public_key().clone()),
        DMAccountId::of(kp[0].public_key().clone()),
    ];
    let council = CouncilState {
        epoch: 0,
        members,
        candidate_count: 3,
        ..CouncilState::default()
    };
    wb.council.insert(0, council);
    wb.commit();

    // Query the epoch roster via StakeSnapshot
    let sv = state.view();
    let out = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).unwrap();
    let fast = state
        .epoch_validator_peer_ids_fast(0)
        .expect("fast epoch roster should exist");
    assert_eq!(out.len(), 2);
    assert_eq!(out[0], PeerId::from(kp[1].public_key().clone()));
    assert_eq!(out[1], PeerId::from(kp[0].public_key().clone()));
    assert_eq!(fast, out);
}

#[test]
fn council_multisig_member_without_peer_binding_is_ignored_without_unwinding() {
    let state = blank_stake_state();
    let keypair = crate::state::checked_keypair();
    let peer = PeerId::from(keypair.public_key().clone());
    let single_key_account = DMAccountId::of(keypair.public_key().clone());
    let member = iroha_data_model::account::MultisigMember::new(keypair.public_key().clone(), 1)
        .expect("valid multisig member");
    let policy = iroha_data_model::account::MultisigPolicy::new(1, vec![member])
        .expect("valid multisig policy");
    let multisig_account = DMAccountId::new_multisig(policy);

    let mut world = state.world.block();
    let _ = world.peers.get_mut().push(peer.clone());
    seed_consensus_key(&mut world, &peer, ConsensusKeyStatus::Active, 0);
    world.council.insert(
        0,
        CouncilState {
            epoch: 0,
            members: vec![multisig_account, single_key_account],
            candidate_count: 2,
            ..CouncilState::default()
        },
    );
    world.commit();

    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&state.view(), 0)
        .expect("single-key council member remains eligible");
    assert_eq!(roster, vec![peer]);
}

#[test]
fn council_explicit_peer_bindings_survive_topology_widening() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.staking.min_validator_stake = 1_u64.into();
    }

    let old_account_key = crate::state::checked_keypair();
    let new_account_key = crate::state::checked_keypair();
    let old_peer_key = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let new_peer_key = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let old_account = DMAccountId::of(old_account_key.public_key().clone());
    let new_account = DMAccountId::of(new_account_key.public_key().clone());
    let old_peer = PeerId::from(old_peer_key.public_key().clone());
    let new_peer = PeerId::from(new_peer_key.public_key().clone());
    assert_ne!(old_peer.public_key(), old_account.expect_single_signatory());
    assert_ne!(new_peer.public_key(), new_account.expect_single_signatory());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(old_peer.clone());
        let _ = peers.push(new_peer.clone());
    }
    seed_consensus_key(&mut wb, &old_peer, ConsensusKeyStatus::Active, 0);
    seed_consensus_key(&mut wb, &new_peer, ConsensusKeyStatus::Active, 0);
    for (account, peer) in [
        (old_account.clone(), old_peer.clone()),
        (new_account.clone(), new_peer.clone()),
    ] {
        wb.public_lane_validators.insert(
            (LaneId::SINGLE, account.clone()),
            public_lane_validator_record(
                (LaneId::SINGLE, account.clone()),
                (peer, account),
                (Quantity::from(10_u32), Quantity::from(10_u32)),
                (Metadata::default(), ValidatorStatus::Active),
            ),
        );
    }
    wb.council.insert(
        0,
        CouncilState {
            epoch: 0,
            members: vec![old_account, new_account],
            candidate_count: 2,
            ..CouncilState::default()
        },
    );
    wb.commit();

    {
        let mut topo_block = state.commit_topology.block();
        topo_block.mutate_vec(|peers| *peers = vec![old_peer.clone()]);
        topo_block.commit();
    }

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(
        roster,
        vec![old_peer, new_peer],
        "the newly widened explicit peer binding must not be dropped from the council roster"
    );
}

#[test]
fn public_lane_snapshot_filters_ineligible_validators() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 500_u64.into();
    }

    let active_kp = crate::state::checked_keypair();
    let jailed_kp = crate::state::checked_keypair();
    let active_validator = DMAccountId::of(active_kp.public_key().clone());
    let jailed_validator = DMAccountId::of(jailed_kp.public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(PeerId::from(active_kp.public_key().clone()));
        let _ = peers.push(PeerId::from(jailed_kp.public_key().clone()));
    }
    let peers: Vec<_> = wb.peers.clone().into_iter().collect();
    for peer in peers {
        seed_consensus_key(&mut wb, &peer, ConsensusKeyStatus::Active, 0);
    }
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, active_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, active_validator.clone()),
            (
                PeerId::from(active_validator.expect_single_signatory().clone()),
                active_validator.clone(),
            ),
            (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, jailed_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, jailed_validator.clone()),
            (
                PeerId::from(jailed_validator.expect_single_signatory().clone()),
                jailed_validator.clone(),
            ),
            (Quantity::from(10_000_u32), Quantity::from(10_000_u32)),
            (Metadata::default(), jailed_validator_status("downtime")),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).unwrap();
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0], PeerId::from(active_kp.public_key().clone()));
}

#[test]
fn epoch_validator_peer_ids_ignore_active_public_validators_for_unknown_lanes() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 100_u64.into();
    }

    let active_kp = crate::state::checked_keypair();
    let stale_kp = crate::state::checked_keypair();
    let active_validator = DMAccountId::of(active_kp.public_key().clone());
    let stale_validator = DMAccountId::of(stale_kp.public_key().clone());
    let active_peer = PeerId::from(active_kp.public_key().clone());
    let stale_peer = PeerId::from(stale_kp.public_key().clone());
    let unknown_lane = LaneId::new(42);

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(active_peer.clone());
        let _ = peers.push(stale_peer.clone());
    }
    seed_consensus_key(&mut wb, &active_peer, ConsensusKeyStatus::Active, 0);
    seed_consensus_key(&mut wb, &stale_peer, ConsensusKeyStatus::Active, 0);
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, active_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, active_validator.clone()),
            (active_peer.clone(), active_validator),
            (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (unknown_lane, stale_validator.clone()),
        public_lane_validator_record(
            (unknown_lane, stale_validator.clone()),
            (stale_peer.clone(), stale_validator),
            (Quantity::from(10_000_u32), Quantity::from(10_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(roster, vec![active_peer]);
    assert!(
        !roster.contains(&stale_peer),
        "active validator records for lanes absent from active Nexus config must be ignored"
    );
}

#[test]
fn public_lane_snapshot_requires_registered_peer() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 100_u64.into();
    }

    let present_kp = crate::state::checked_keypair();
    let missing_kp = crate::state::checked_keypair();
    let present_validator = DMAccountId::of(present_kp.public_key().clone());
    let missing_validator = DMAccountId::of(missing_kp.public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(PeerId::from(present_kp.public_key().clone()));
    }
    let peers: Vec<_> = wb.peers.clone().into_iter().collect();
    for peer in peers {
        seed_consensus_key(&mut wb, &peer, ConsensusKeyStatus::Active, 0);
    }
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, present_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, present_validator.clone()),
            (
                PeerId::from(present_validator.expect_single_signatory().clone()),
                present_validator.clone(),
            ),
            (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, missing_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, missing_validator.clone()),
            (
                PeerId::from(missing_validator.expect_single_signatory().clone()),
                missing_validator,
            ),
            (Quantity::from(2_000_u32), Quantity::from(2_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0], PeerId::from(present_kp.public_key().clone()));
}

#[test]
fn public_lane_snapshot_widens_missing_commit_topology_membership() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 100_u64.into();
    }

    let keypairs: Vec<KeyPair> = (0..3).map(|_| crate::state::checked_keypair()).collect();

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        for kp in &keypairs {
            let _ = peers.push(PeerId::from(kp.public_key().clone()));
        }
    }
    let peers: Vec<_> = wb.peers.clone().into_iter().collect();
    for peer in &peers {
        seed_consensus_key(&mut wb, peer, ConsensusKeyStatus::Active, 0);
    }
    for kp in &keypairs {
        let validator = DMAccountId::of(kp.public_key().clone());
        wb.public_lane_validators.insert(
            (LaneId::SINGLE, validator.clone()),
            public_lane_validator_record(
                (LaneId::SINGLE, validator.clone()),
                (PeerId::from(kp.public_key().clone()), validator.clone()),
                (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
                (Metadata::default(), ValidatorStatus::Active),
            ),
        );
    }
    wb.commit();

    {
        let mut topo_block = state.commit_topology.block();
        topo_block.mutate_vec(|vec| *vec = vec![peers[0].clone(), peers[1].clone()]);
        topo_block.commit();
    }

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(roster.len(), peers.len());
    for peer in peers {
        assert!(roster.contains(&peer));
    }
}

#[test]
fn public_lane_snapshot_keeps_widening_scoped_to_commit_topology_lanes() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 100_u64.into();
    }

    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                alias: "restricted".to_string(),
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = DerivedLaneConfig::from_catalog(&lane_catalog);
        nexus.staking.public_validator_mode = LaneValidatorMode::StakeElected;
        nexus.staking.restricted_validator_mode = LaneValidatorMode::StakeElected;
    }

    let public_keypairs: Vec<KeyPair> = (0..2).map(|_| crate::state::checked_keypair()).collect();
    let restricted_keypairs: Vec<KeyPair> =
        (0..2).map(|_| crate::state::checked_keypair()).collect();

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        for kp in public_keypairs.iter().chain(restricted_keypairs.iter()) {
            let _ = peers.push(PeerId::from(kp.public_key().clone()));
        }
    }
    let peers: Vec<_> = wb.peers.clone().into_iter().collect();
    for peer in &peers {
        seed_consensus_key(&mut wb, peer, ConsensusKeyStatus::Active, 0);
    }
    for kp in &public_keypairs {
        let validator = DMAccountId::of(kp.public_key().clone());
        wb.public_lane_validators.insert(
            (LaneId::SINGLE, validator.clone()),
            public_lane_validator_record(
                (LaneId::SINGLE, validator.clone()),
                (PeerId::from(kp.public_key().clone()), validator),
                (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
                (Metadata::default(), ValidatorStatus::Active),
            ),
        );
    }
    for kp in &restricted_keypairs {
        let validator = DMAccountId::of(kp.public_key().clone());
        wb.public_lane_validators.insert(
            (LaneId::new(1), validator.clone()),
            public_lane_validator_record(
                (LaneId::new(1), validator.clone()),
                (PeerId::from(kp.public_key().clone()), validator),
                (Quantity::from(2_000_u32), Quantity::from(2_000_u32)),
                (Metadata::default(), ValidatorStatus::Active),
            ),
        );
    }
    wb.commit();

    {
        let mut topo_block = state.commit_topology.block();
        topo_block.mutate_vec(|vec| {
            *vec = public_keypairs
                .iter()
                .take(1)
                .map(|kp| PeerId::from(kp.public_key().clone()))
                .collect();
        });
        topo_block.commit();
    }

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    let expected: Vec<_> = public_keypairs
        .iter()
        .map(|kp| PeerId::from(kp.public_key().clone()))
        .collect();
    let mut expected = expected;
    expected.sort();
    assert_eq!(
        roster, expected,
        "epoch roster widening must stay inside the commit topology lane"
    );
}

#[test]
fn multi_lane_duplicate_peer_uses_maximum_stake_once() {
    let mut state = blank_stake_state();
    let secondary_lane = LaneId::new(1);
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: secondary_lane,
                alias: "secondary".to_string(),
                visibility: LaneVisibility::Public,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = DerivedLaneConfig::from_catalog(&lane_catalog);
        nexus.staking.public_validator_mode = LaneValidatorMode::StakeElected;
        nexus.staking.min_validator_stake = 1_u64.into();
        nexus.staking.max_validators = NonZeroU32::new(3).expect("nonzero validator limit");
    }

    let peer_a_key = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer_b_key = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer_a = PeerId::from(peer_a_key.public_key().clone());
    let peer_b = PeerId::from(peer_b_key.public_key().clone());
    let account_a_high = DMAccountId::of(crate::state::checked_keypair().public_key().clone());
    let account_a_low = DMAccountId::of(crate::state::checked_keypair().public_key().clone());
    let account_b = DMAccountId::of(crate::state::checked_keypair().public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(peer_a.clone());
        let _ = peers.push(peer_b.clone());
    }
    seed_consensus_key(&mut wb, &peer_a, ConsensusKeyStatus::Active, 0);
    seed_consensus_key(&mut wb, &peer_b, ConsensusKeyStatus::Active, 0);
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, account_a_high.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, account_a_high.clone()),
            (peer_a.clone(), account_a_high),
            (Quantity::from(10_u32), Quantity::from(10_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (secondary_lane, account_a_low.clone()),
        public_lane_validator_record(
            (secondary_lane, account_a_low.clone()),
            (peer_a.clone(), account_a_low),
            (Quantity::from(1_u32), Quantity::from(1_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, account_b.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, account_b.clone()),
            (peer_b.clone(), account_b),
            (Quantity::from(5_u32), Quantity::from(5_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(
        roster,
        vec![peer_a.clone(), peer_b.clone()],
        "peer A must rank by its maximum stake and occupy exactly one roster slot"
    );

    let active_lane_ids = BTreeSet::from([LaneId::SINGLE, secondary_lane]);
    let powers = crate::sumeragi::stake_snapshot::strict_v2_voting_roster(
        sv.world(),
        &roster,
        Some(&active_lane_ids),
    )
    .expect("strict voting powers");
    assert_eq!(powers.len(), 2);
    assert_eq!(
        powers
            .iter()
            .find(|entry| entry.validator == peer_a)
            .map(|entry| entry.power),
        Some(10)
    );
    assert_eq!(
        powers
            .iter()
            .find(|entry| entry.validator == peer_b)
            .map(|entry| entry.power),
        Some(5)
    );
}

#[test]
fn public_lane_snapshot_skips_expired_consensus_keys() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 100_u64.into();
    }

    let live_kp = crate::state::checked_keypair();
    let expired_kp = crate::state::checked_keypair();
    let live_validator = DMAccountId::of(live_kp.public_key().clone());
    let expired_validator = DMAccountId::of(expired_kp.public_key().clone());

    let mut wb = state.world.block();
    let live_peer = PeerId::from(live_kp.public_key().clone());
    let expired_peer = PeerId::from(expired_kp.public_key().clone());
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(live_peer.clone());
        let _ = peers.push(expired_peer.clone());
    }
    seed_consensus_key(&mut wb, &live_peer, ConsensusKeyStatus::Active, 0);
    // Expiry at height 0 ensures the key is considered stale at the current snapshot height.
    let expired_key_id = expired_peer.public_key().to_string();
    let ident = derive_validator_key_id(expired_peer.public_key());
    let expired_record = ConsensusKeyRecord {
        id: ident,
        public_key: expired_peer.public_key().clone(),
        pop: None,
        activation_height: 0,
        expiry_height: Some(0),
        hsm: None,
        replaces: None,
        status: ConsensusKeyStatus::Active,
    };
    wb.consensus_keys
        .insert(expired_record.id.clone(), expired_record.clone());
    wb.consensus_keys_by_pk
        .insert(expired_key_id, vec![expired_record.id.clone()]);

    wb.public_lane_validators.insert(
        (LaneId::SINGLE, live_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, live_validator.clone()),
            (live_peer.clone(), live_validator.clone()),
            (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, expired_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, expired_validator.clone()),
            (expired_peer.clone(), expired_validator),
            (Quantity::from(2_000_u32), Quantity::from(2_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(roster.len(), 1);
    assert_eq!(roster[0], live_peer);
}

#[test]
fn public_lane_snapshot_omits_disabled_consensus_keys() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 1_u64.into();
    }

    let kp = crate::state::checked_keypair();
    let validator = DMAccountId::of(kp.public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(PeerId::from(kp.public_key().clone()));
    }
    let peer = wb.peers.iter().next().cloned().expect("peer seeded");
    seed_consensus_key(&mut wb, &peer, ConsensusKeyStatus::Disabled, 0);
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, validator),
            (peer.clone(), DMAccountId::of(kp.public_key().clone())),
            (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    assert!(
        <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).is_none(),
        "disabled consensus key should be excluded from the roster"
    );
}

#[test]
fn mixed_mode_roster_skips_admin_managed_lanes() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.min_validator_stake = 1_u64.into();
    }

    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).expect("nonzero lane count"),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                alias: "restricted".to_string(),
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = DerivedLaneConfig::from_catalog(&lane_catalog);
        nexus.staking.public_validator_mode = LaneValidatorMode::StakeElected;
        nexus.staking.restricted_validator_mode = LaneValidatorMode::AdminManaged;
    }

    let stake_kp = crate::state::checked_keypair();
    let admin_kp = crate::state::checked_keypair();
    let stake_validator = DMAccountId::of(stake_kp.public_key().clone());
    let admin_validator = DMAccountId::of(admin_kp.public_key().clone());

    let stake_peer = PeerId::from(stake_kp.public_key().clone());
    let admin_peer = PeerId::from(admin_kp.public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(stake_peer.clone());
        let _ = peers.push(admin_peer.clone());
    }
    seed_consensus_key(&mut wb, &stake_peer, ConsensusKeyStatus::Active, 0);
    seed_consensus_key(&mut wb, &admin_peer, ConsensusKeyStatus::Active, 0);
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, stake_validator.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, stake_validator),
            (
                stake_peer.clone(),
                DMAccountId::of(stake_kp.public_key().clone()),
            ),
            (Quantity::from(1_000_u32), Quantity::from(1_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.public_lane_validators.insert(
        (LaneId::new(1), admin_validator.clone()),
        public_lane_validator_record(
            (LaneId::new(1), admin_validator),
            (
                admin_peer.clone(),
                DMAccountId::of(admin_kp.public_key().clone()),
            ),
            (Quantity::from(2_000_u32), Quantity::from(2_000_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(roster, vec![stake_peer]);
}

#[test]
fn admin_managed_roster_falls_back_to_peers() {
    let mut state = blank_stake_state();
    {
        let nexus = state.nexus.get_mut();
        nexus.staking.public_validator_mode = LaneValidatorMode::AdminManaged;
        nexus.staking.restricted_validator_mode = LaneValidatorMode::AdminManaged;
    }

    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(1).expect("nonzero lane count"),
        vec![LaneConfig::default()],
    )
    .expect("lane catalog");
    {
        let nexus = state.nexus.get_mut();
        nexus.lane_catalog = lane_catalog.clone();
        nexus.lane_config = DerivedLaneConfig::from_catalog(&lane_catalog);
    }

    let kp_a = crate::state::checked_keypair();
    let kp_b = crate::state::checked_keypair();
    let peer_a = PeerId::from(kp_a.public_key().clone());
    let peer_b = PeerId::from(kp_b.public_key().clone());

    let mut wb = state.world.block();
    {
        let peers = wb.peers.get_mut();
        let _ = peers.push(peer_a.clone());
        let _ = peers.push(peer_b.clone());
    }
    seed_consensus_key(&mut wb, &peer_a, ConsensusKeyStatus::Active, 0);
    seed_consensus_key(&mut wb, &peer_b, ConsensusKeyStatus::Active, 0);
    // Stray validator entry should not affect admin-managed rosters.
    let validator_id = DMAccountId::of(kp_a.public_key().clone());
    wb.public_lane_validators.insert(
        (LaneId::SINGLE, validator_id.clone()),
        public_lane_validator_record(
            (LaneId::SINGLE, validator_id.clone()),
            (peer_a.clone(), validator_id),
            (Quantity::from(500_u32), Quantity::from(500_u32)),
            (Metadata::default(), ValidatorStatus::Active),
        ),
    );
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(roster, vec![peer_a, peer_b]);
}

#[test]
fn stake_snapshot_uses_genesis_peers_when_no_public_lane_stake_exists() {
    let state = blank_stake_state();

    let mut wb = state.world.block();
    let keypairs: Vec<_> = (0..3).map(|_| crate::state::checked_keypair()).collect();
    let mut peers_vec = UniqueVec::new();
    for kp in &keypairs {
        let _ = peers_vec.push(PeerId::from(kp.public_key().clone()));
    }
    *wb.peers.get_mut() = peers_vec;
    let peers: Vec<_> = wb.peers.clone().into_iter().collect();
    for peer in &peers {
        seed_consensus_key(&mut wb, peer, ConsensusKeyStatus::Active, 0);
    }
    wb.commit();

    let sv = state.view();
    let roster = <StateView as StakeSnapshot>::epoch_validator_peer_ids(&sv, 0).expect("roster");
    assert_eq!(
        roster, peers,
        "genesis peers should populate the roster when no public-lane stake exists"
    );
}
