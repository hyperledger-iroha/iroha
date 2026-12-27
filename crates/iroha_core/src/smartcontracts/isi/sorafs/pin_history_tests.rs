// Governed recycling tests use the same instruction and maintenance paths as block execution.
fn seed_recycling_providers(tx: &mut StateTransaction<'_, '_>) {
    let other = AccountId::new(checked_ed25519_keypair().public_key().clone());
    for owner in [alice(), bob(), other] {
        seed_eligible_auto_replication_providers_for_test(
            tx,
            &owner,
            1,
            StorageClass::Hot,
            &default_chunker(),
            (5, 300_000),
            8,
        )
        .unwrap();
    }
}

#[test]
fn sorafs_reliability_recycles_expired_pin_and_terminal_order_one_block_later() {
    let mut state = reliability_state();
    state.gov.sorafs_pin_policy.max_global_manifests = 1;
    state.gov.sorafs_pin_policy.max_manifests_per_authority = 1;
    let digest = default_digest();
    let order_id = derive_sorafs_auto_replication_order_id_v1(&digest);
    let registration = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        alias: None,
        successor_of: None,
    };
    {
        let mut block = state.block(block_header());
        let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
        seed_recycling_providers(&mut tx);
        registration.clone().execute(&alice(), &mut tx).unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    let expiry = default_policy().retention_epoch;
    let header = |height: u64, epoch: u64| {
        iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(height).unwrap(),
            None,
            None,
            epoch * 1_000,
            0,
        )
    };
    {
        let mut block = state.block(header(2, expiry));
        assert_eq!(
            expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
            1
        );
        assert!(matches!(
            block.world.pin_manifests.get(&digest).unwrap().status,
            PinStatus::Retired(_)
        ));
        assert!(matches!(
            block
                .world
                .replication_orders
                .get(&order_id)
                .unwrap()
                .status,
            ReplicationOrderStatus::Expired(_)
        ));
        assert_eq!(
            read_pin_usage(&block.world, pin_global_usage_key(), "global usage")
                .unwrap()
                .unwrap()
                .manifest_count,
            1
        );
        block.commit_world_overlay_for_testing().unwrap();
    }
    let mut block = state.block(header(3, expiry + 1));
    assert_eq!(
        expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
        0
    );
    assert!(block.world.pin_manifests.get(&digest).is_none());
    assert!(block.world.replication_orders.get(&order_id).is_none());
    assert!(read_pin_lineage(&block.world, &digest).unwrap().is_none());
    assert_eq!(
        read_pin_usage(&block.world, pin_global_usage_key(), "global usage").unwrap(),
        Some(PinResourceUsage::default())
    );
    assert!(
        read_pin_usage(
            &block.world,
            &pin_authority_usage_key(&alice()).unwrap(),
            "authority usage"
        )
        .unwrap()
        .is_none()
    );
    reliability::validate_index(&block.world).unwrap();
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x52; Hash::LENGTH]));
    let replay = registration.execute(&alice(), &mut tx).unwrap_err();
    assert!(smart_contract_error_message(&replay).contains("retention epoch"));
    let mut successor = manifest_fixture(0xBB);
    successor.pin_policy.retention_epoch = 200_000;
    RegisterPinManifest {
        manifest_payload: successor.encode().unwrap(),
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), &mut tx)
    .expect("both retained-count quotas were restored");
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_recycling_preserves_live_lineage_and_rejects_forged_counts() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    seed_recycling_providers(&mut tx);
    for (seed, parent) in [(0xAA, None), (0xBB, Some(default_digest()))] {
        RegisterPinManifest {
            manifest_payload: manifest_payload_for_seed(seed),
            alias: None,
            successor_of: parent,
        }
        .execute(&alice(), &mut tx)
        .unwrap();
    }
    RetirePinManifest {
        digest: default_digest(),
        reason: None,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    let now = default_policy().retention_epoch;
    assert!(
        !pin_history::recycle(&mut tx, now).unwrap(),
        "a live child pins its predecessor"
    );
    let parent = pin_lineage_key(&default_digest());
    let actual = tx.world.smart_contract_state.get(&parent).unwrap().clone();
    tx.world.smart_contract_state.insert(
        parent.clone(),
        encode_pin_accounting_state(&PinLineageSummaryV1::root(), "lineage").unwrap(),
    );
    assert!(pin_history::validate_history(tx.world()).is_err());
    tx.world.smart_contract_state.insert(parent, actual);
    RetirePinManifest {
        digest: second_digest(),
        reason: None,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    assert!(
        !pin_history::recycle(&mut tx, now - 1).unwrap(),
        "early retirement cannot clear the replay guard"
    );
    assert!(pin_history::recycle(&mut tx, now).unwrap());
    if tx.world.pin_manifests.get(&default_digest()).is_some() {
        assert_eq!(
            read_pin_lineage(tx.world(), &default_digest())
                .unwrap()
                .unwrap()
                .direct_successor_count,
            0
        );
        assert!(pin_history::recycle(&mut tx, now).unwrap());
    }
    assert!(tx.world.pin_manifests.iter().next().is_none());
    assert!(tx.world.replication_orders.iter().next().is_none());
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_restore_rejects_orphan_retired_markers_and_missing_expiry() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction();
    insert_pending_manifest(&mut tx, default_digest(), default_chunk_digest());
    reliability::validate_index(tx.world()).unwrap();
    let orphan = pin_status_index_key(&PinStatus::Retired(6), &second_digest());
    tx.world
        .smart_contract_state
        .insert(orphan.clone(), Vec::new());
    assert!(reliability::validate_index(tx.world()).is_err());
    tx.world.smart_contract_state.remove(orphan);
    let expiry = pin_expiry_key(default_policy().retention_epoch, &default_digest());
    tx.world.smart_contract_state.remove(expiry);
    assert!(reliability::validate_index(tx.world()).is_err());
}

#[test]
fn sorafs_reliability_recycling_rotates_past_blocked_markers_and_validates_cursor() {
    let state = reliability_state();
    let mut block = state.block(block_header_at_epoch(default_policy().retention_epoch));
    let mut tx = block.transaction();
    for i in 1..=pin_history::VISITS_PER_BLOCK + 1 {
        let digest = ManifestDigest::new([u8::try_from(i).unwrap(); 32]);
        let mut policy = default_policy();
        if i <= pin_history::VISITS_PER_BLOCK {
            policy.retention_epoch += 1;
        }
        let mut pin = PinManifestRecord::new(
            digest,
            default_root_cid(),
            default_chunker(),
            default_chunk_digest(),
            [0xA5; 32],
            default_content_length(),
            policy,
            alice(),
            5,
            None,
            None,
            Metadata::default(),
        );
        pin.retire(6, None);
        insert_pin_record_with_accounting(&mut tx, pin);
    }
    let now = default_policy().retention_epoch;
    assert!(pin_history::recycle(&mut tx, now).unwrap());
    assert_eq!(
        tx.world.pin_manifests.iter().count(),
        pin_history::VISITS_PER_BLOCK + 1
    );
    pin_history::validate_cursor(tx.world()).unwrap();
    let cursor: StatePath = "sorafs_pin_accounting_v1/recycle_cursor".parse().unwrap();
    let original = tx.world.smart_contract_state.get(&cursor).unwrap().clone();
    tx.world
        .smart_contract_state
        .insert(cursor.clone(), vec![0xDD]);
    assert!(pin_history::validate_cursor(tx.world()).is_err());
    assert!(pin_history::recycle(&mut tx, now).is_err());
    tx.world
        .smart_contract_state
        .insert(cursor.clone(), original);
    assert!(pin_history::recycle(&mut tx, now).unwrap());
    assert_eq!(
        tx.world.pin_manifests.iter().count(),
        pin_history::VISITS_PER_BLOCK
    );
    assert!(tx.world.smart_contract_state.get(&cursor).is_none());
    assert!(pin_history::recycle(&mut tx, now + 1).unwrap());
    assert!(tx.world.pin_manifests.iter().next().is_none());
    reliability::validate_index(tx.world()).unwrap();
}
