// Same-scope Musubi replication-order regressions extracted to keep the parent source bounded.
#[test]
fn issue_replication_order_atomically_installs_musubi_archive_binding() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let pin = registry_grade_musubi_pin();
    let archive = musubi_archive_for_pin(&pin, 0x61);
    let archive_id = archive.archive_id;
    insert_pin_record_with_accounting(&mut stx, pin);
    stx.world
        .musubi_archives
        .insert(archive_id, archive.clone());
    let order_id = ReplicationOrderId::new([0x62; 32]);
    let providers = vec![
        ProviderId::new([0x63; 32]),
        ProviderId::new([0x64; 32]),
        ProviderId::new([0x65; 32]),
    ];
    seed_provider_owners(&mut stx, &providers, &alice());
    let order = replication_order_struct(order_id, default_digest(), &providers, 3);
    IssueReplicationOrder::new(
        order_id,
        encode_replication_order_for_epoch_window(order, 12, 32),
        12,
        32,
    )
    .for_musubi_archive(archive_id)
    .execute(&alice(), &mut stx)
    .expect("issue archive-bound replication order");
    assert!(stx.world.replication_orders.get(&order_id).is_some());
    let reference = stx
        .world
        .musubi_locations_by_replication_order
        .get(&order_id)
        .expect("pre-location archive binding stored");
    reference.validate().expect("stored binding validates");
    assert_eq!(reference.binding.archive_id, archive_id);
    assert_eq!(reference.binding.commitment, archive.commitment);
    assert_eq!(
        reference.lifecycle,
        MusubiReplicationOrderLocationLifecycleV1::PreLocation
    );
    let stored_order = stx
        .world
        .replication_orders
        .get(&order_id)
        .expect("archive-bound order stored");
    assert!(stored_order.provider_completions.is_empty());
    assert_eq!(stored_order.status, ReplicationOrderStatus::Pending);
}

#[test]
fn native_purpose_issuance_uses_the_paid_pin_schedule_and_requires_its_own_binding() {
    use crate::query::native_musubi_storage::{
        bound_purpose_order, native_musubi_replication_order_id_v1, plan_missing_purpose,
    };

    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let pin = registry_grade_musubi_pin();
    let archive = musubi_archive_for_pin(&pin, 0x61);
    insert_pin_record_with_accounting(&mut stx, pin.clone());
    stx.world
        .musubi_archives
        .insert(archive.archive_id, archive.clone());
    let providers = [
        ProviderId::new([0x63; 32]),
        ProviderId::new([0x64; 32]),
        ProviderId::new([0x65; 32]),
    ];
    seed_provider_owners(&mut stx, &providers, &alice());
    let automatic = build_auto_replication_order(&pin, &alice(), 1, &providers).unwrap();
    let auto_id = automatic.order_id;
    assert!(auto_id.is_auto());
    stx.world
        .replication_orders
        .insert(auto_id, automatic.clone());
    let before = active_automatic_allocations(&stx).unwrap();

    assert!(
        bound_purpose_order(&stx.world, &archive, &pin)
            .unwrap()
            .is_none()
    );
    remove_permission(&mut stx, "CanIssueSorafsReplicationOrder");
    assert!(plan_missing_purpose(&stx.world, &archive, &pin, providers[0], 2, 2).is_err());
    grant_permission(&mut stx, "CanIssueSorafsReplicationOrder");
    let plan = plan_missing_purpose(&stx.world, &archive, &pin, providers[0], 2, 2).unwrap();
    let purpose = native_musubi_replication_order_id_v1(archive.archive_id, pin.digest);
    assert_eq!(plan.order_id, purpose);
    assert!(!purpose.is_auto());
    assert_ne!(
        purpose,
        native_musubi_replication_order_id_v1(
            musubi_archive_for_pin(&pin, 0x71).archive_id,
            pin.digest
        )
    );
    assert_ne!(
        purpose,
        native_musubi_replication_order_id_v1(archive.archive_id, second_digest())
    );
    assert_eq!(plan.musubi_archive, Some(archive.archive_id));
    assert_eq!(plan.issued_epoch, automatic.issued_epoch);
    assert_eq!(plan.deadline_epoch, automatic.deadline_epoch);
    assert!(
        plan_missing_purpose(
            &stx.world,
            &archive,
            &pin,
            ProviderId::new([0x66; 32]),
            2,
            2
        )
        .is_err()
    );
    assert!(
        plan_missing_purpose(
            &stx.world,
            &archive,
            &pin,
            providers[0],
            automatic.deadline_epoch + 1,
            2
        )
        .is_err()
    );

    plan.execute(&alice(), &mut stx).unwrap();
    remove_permission(&mut stx, "CanIssueSorafsReplicationOrder");
    let (issued, lifecycle) = bound_purpose_order(&stx.world, &archive, &pin)
        .unwrap()
        .unwrap();
    assert_eq!(issued.order_id, purpose);
    assert_eq!(
        *lifecycle,
        MusubiReplicationOrderLocationLifecycleV1::PreLocation
    );
    let decoded: ReplicationOrderV1 = norito::decode_canonical(&issued.canonical_order).unwrap();
    let mut expected: ReplicationOrderV1 =
        norito::decode_canonical(&automatic.canonical_order).unwrap();
    expected.order_id = *purpose.as_bytes();
    assert_eq!(decoded, expected);
    assert_eq!(active_automatic_allocations(&stx).unwrap(), before);

    let original = issued.clone();
    let mut substituted = original.clone();
    substituted.issued_by = AccountId::new(
        KeyPair::from_seed(vec![0x68; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    stx.world.replication_orders.insert(purpose, substituted);
    assert!(bound_purpose_order(&stx.world, &archive, &pin).is_err());
    stx.world.replication_orders.remove(purpose);
    assert!(bound_purpose_order(&stx.world, &archive, &pin).is_err());
    stx.world.replication_orders.insert(purpose, original);
    stx.world
        .musubi_locations_by_replication_order
        .remove(purpose);
    assert!(bound_purpose_order(&stx.world, &archive, &pin).is_err());
}

#[test]
fn paid_retention_ends_for_the_only_location_of_a_release_without_the_reliability_rules() {
    use iroha_data_model::musubi::*;

    let due = default_policy().retention_epoch * 1_000;
    for (now, expired) in [(due - 1, 0), (due, 1)] {
        let state = make_state();
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            nonzero!(1_u64),
            None,
            None,
            now,
            0,
        ));
        let mut stx = block.transaction();
        assert!(
            !reliability::enabled(stx.world()).expect("read the selected rules"),
            "the fixture has not selected the reliability rules"
        );
        let pin = registry_grade_musubi_pin();
        let digest = pin.digest;
        let mut archive = musubi_archive_for_pin(&pin, 0x61);
        let archive_id = archive.archive_id;
        let location = MusubiArchiveLocationV1 {
            location_id: MusubiArchiveLocationIdV1::new([0x62; 32]),
            archive_id,
            pin_manifest: digest,
            replication_order: ReplicationOrderId::new([0x63; 32]),
            providers: vec![ProviderId::new([0x64; 32])],
            provider_attestation_set_digest: MusubiProviderBundleAttestationSetDigestV1::new(
                [0x65; 32],
            ),
            renew_after_epoch: 1,
            expires_at_epoch: pin.policy.retention_epoch,
            finalized_height: 1,
            revision: 1,
            state: MusubiArchiveLocationStateV1::Healthy,
        };
        let key = location.key();
        archive.location_ids = vec![location.location_id];
        let release_id = MusubiReleaseIdV1::new(
            MusubiPackageIdV1::new(
                iroha_model_base::topology::DataSpaceId::new(7),
                MusubiPackageScopeV1::DataspaceRoot,
                "paid-retention".parse().expect("package name"),
            ),
            "1.0.0".parse().expect("release version"),
        );
        let manifest = MusubiReleaseManifestV1 {
            release: release_id.clone(),
            edition: MusubiKotodamaEditionV1::V1,
            abi: MusubiAbiBindingV1::new([0x66; 32]).expect("release ABI"),
            dependencies: Vec::new(),
            exports: Vec::new(),
            interface_digest: MusubiContentDigestV1::new([0x67; 32]),
            metadata: MusubiReleaseMetadataV1::default(),
            archive_id,
            verification_lock_digest: MusubiVerificationLockDigestV1::new([0x68; 32]),
        };
        let release = MusubiReleaseRecordV1 {
            release_digest: manifest.release_digest(),
            manifest,
            published_by: alice(),
            published_at_height: 1,
            yank: MusubiReleaseYankV1 {
                release: release_id.clone(),
                yanked: false,
                reason: "fixture".parse().expect("yank reason"),
                changed_by: alice(),
                changed_at_height: 1,
                revision: 1,
            },
            artifact_governance: MusubiArtifactGovernanceStateV1::Available,
            revisions: MusubiReleaseRevisionsV1 {
                yank: 1,
                artifact_governance: 1,
            },
        };
        let availability = MusubiArchiveAvailabilityV1 {
            archive_id,
            availability: MusubiStorageAvailabilityV1::BelowQuorum,
            healthy_replicas: 1,
            active_locations: 1,
            finalized_height: 1,
            finalized_block_hash: [0x69; 32],
            index_revision: 1,
        };
        let row = MusubiResolverReleaseRowV1 {
            release: release_id.clone(),
            release_digest: release.release_digest,
            archive_id,
            source_digest: archive.commitment.source_tree_digest,
            interface_digest: release.manifest.interface_digest,
            abi: release.manifest.abi,
            dependencies: Vec::new(),
            selection: MusubiReleaseSelectionStateV1 {
                yank: release.yank.clone(),
                storage: availability,
                governance: release.artifact_governance.clone(),
            },
            index_revision: 1,
        };
        let package = MusubiPackageRecordV1 {
            package: release_id.package.clone(),
            claimed_namespace: "sora".parse().expect("namespace"),
            claimed_namespace_binding: MusubiNamespaceBindingDigestV1::new([0x6A; 32]),
            owners: vec![alice()],
            member_accounts: vec![alice()],
            claimed_at_height: 1,
            revisions: MusubiPackageRevisionsV1 {
                governance: 1,
                metadata: 1,
                archive_locations: 1,
            },
        };
        insert_pin_record_with_accounting(&mut stx, pin);
        let world = &mut stx.world;
        world
            .musubi_packages
            .insert(release_id.package.clone(), package);
        world.musubi_releases.insert(release_id.clone(), release);
        world.musubi_resolver_index.insert(release_id.clone(), row);
        world.musubi_archives.insert(archive_id, archive);
        world
            .musubi_archive_availability
            .insert(archive_id, availability);
        world.musubi_archive_reverse_references.insert(
            archive_id,
            MusubiArchiveReverseReferencesV1 {
                archive_id,
                releases: vec![release_id.clone()],
            },
        );
        *world.musubi_replication_shortfall_releases.get_mut() = 1;
        world.musubi_archive_locations.insert(key, location);
        world.musubi_locations_by_pin.insert(
            digest,
            MusubiPinLocationReferenceV1 {
                pin_manifest: digest,
                location: key,
                active: true,
            },
        );
        stx.apply();

        assert_eq!(
            expire_pin_manifests_at_consensus_time(&mut block)
                .expect("the end of the paid time never refuses a block"),
            expired
        );
        let world = &block.world;
        let retired = expired == 1;
        assert_eq!(
            matches!(
                world.pin_manifests.get(&digest).expect("pin").status,
                PinStatus::Retired(_)
            ),
            retired
        );
        assert_eq!(
            world
                .musubi_archive_locations
                .get(&key)
                .expect("location")
                .state
                == MusubiArchiveLocationStateV1::Degraded,
            retired
        );
        let current = world
            .musubi_archive_availability
            .get(&archive_id)
            .expect("availability");
        assert_eq!(
            (current.active_locations, current.healthy_replicas),
            if retired { (0, 0) } else { (1, 1) }
        );
        assert_eq!(
            current.availability == MusubiStorageAvailabilityV1::Unavailable,
            retired
        );
        assert_eq!(
            &world
                .musubi_resolver_index
                .get(&release_id)
                .expect("resolver row")
                .selection
                .storage,
            current
        );
    }
}
