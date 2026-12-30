// Included inside the sidecar owner's tests; native custody, not protocol qualification.

fn max_record_bytes() -> usize {
    usize::try_from(PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1)
        .expect("the sidecar record limit fits the address space")
}

fn open_inventory_test_store(root: &Path) -> PrivateSettlementFileSidecarStoreV1 {
    PrivateSettlementFileSidecarStoreV1::open(root, Default::default()).unwrap()
}

fn slot_zero(store: &PrivateSettlementFileSidecarStoreV1) -> SidecarInventorySlotV1 {
    let bytes = store
        .inventory_directory
        .read("0", max_record_bytes())
        .unwrap();
    norito::decode_canonical(&bytes).unwrap()
}

fn publish_test_slot(
    store: &PrivateSettlementFileSidecarStoreV1,
    slot: &str,
    value: SidecarInventorySlotV1,
    mode: PublishMode,
) {
    let bytes = norito::encode_canonical(&value).unwrap();
    store
        .inventory_directory
        .write_atomic_from_staging(&store.staging, slot, &bytes, mode)
        .unwrap();
}

fn publish_test_inventory_size(store: &PrivateSettlementFileSidecarStoreV1, size: u32) {
    let bytes = norito::encode_canonical(&size).unwrap();
    store
        .persist_named_record_v1(".inventory-size", &bytes, true)
        .unwrap();
}

#[test]
fn sidecar_inventory_recovers_each_initialization_prefix() {
    let temporary = tempfile::tempdir().unwrap();
    for has_size in [false, true] {
        let root = temporary.path().join(format!("prefix-{has_size}"));
        let owner = PrivateDirectory::open_or_create(&root).unwrap();
        let staging = owner.create_child(SIDECAR_STAGING_DIRECTORY_V1).unwrap();
        let lock = acquire_sidecar_store_writer_lock_v1(&staging).unwrap();
        if has_size {
            owner
                .write_atomic_from_staging(
                    &staging,
                    ".inventory-size",
                    &norito::encode_canonical(&0_u32).unwrap(),
                    PublishMode::CreateNew,
                )
                .unwrap();
        }
        drop(lock);
        let store = open_inventory_test_store(&root);
        assert!(store.inventory_directory.entries(0).unwrap().is_empty());
        let bytes = store
            .root
            .read(".inventory-size", max_record_bytes())
            .unwrap();
        assert_eq!(norito::decode_canonical::<u32>(&bytes).unwrap(), 0);
        drop(store);
        assert!(owner.remove_private(".inventory-size").unwrap());
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
            PrivateSettlementSidecarStoreErrorV1::Corrupt
        );
    }
}

#[test]
fn sidecar_inventory_recovers_each_slot_growth_and_record_create_prefix() {
    use SidecarInventorySlotV1::{Creating, Held, Vacant};

    let temporary = tempfile::tempdir().unwrap();
    let fixture = sidecar_fixture();
    let record = DurablePrivateSettlementSidecarV1::new(fixture.sidecar.clone());
    let digest = record.payload_digest();
    let record_bytes = norito::encode_canonical(&record).unwrap();
    for (prefix, size, slot, record_published) in [
        ("vacant-tail", 0_u32, Vacant, false),
        ("size-published", 1, Vacant, false),
        ("create-intent", 1, Creating(digest), false),
        ("record-published", 1, Creating(digest), true),
        ("create-complete", 1, Held(digest), true),
    ] {
        let root = temporary.path().join(prefix);
        let store = open_inventory_test_store(&root);
        publish_test_slot(&store, "0", Vacant, PublishMode::CreateNew);
        if size != 0 {
            publish_test_inventory_size(&store, size);
        }
        if slot != Vacant {
            publish_test_slot(&store, "0", Creating(digest), PublishMode::Replace);
        }
        if record_published {
            store
                .persist_record_v1(digest, &record_bytes, false)
                .unwrap();
        }
        if slot == Held(digest) {
            publish_test_slot(&store, "0", Held(digest), PublishMode::Replace);
        }
        drop(store);
        let reopened = open_inventory_test_store(&root);
        if record_published {
            assert!(
                reopened.read_record_v1(digest).unwrap() == record,
                "{prefix}"
            );
            assert_eq!(slot_zero(&reopened), Held(digest), "{prefix}");
        } else {
            assert_eq!(
                reopened
                    .public_status(digest, fixture.sidecar.stored_at_height)
                    .unwrap_err(),
                PrivateSettlementSidecarStoreErrorV1::Unavailable,
                "{prefix}"
            );
        }
        let outcome = reopened.store(fixture.sidecar.clone()).unwrap();
        assert_eq!(
            outcome,
            if record_published {
                PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored
            } else {
                PrivateSettlementSidecarStoreOutcomeV1::Stored
            },
            "{prefix}"
        );
        assert_eq!(
            reopened.inventory_directory.entries(1).unwrap(),
            ["0"],
            "{prefix}"
        );
        assert_eq!(slot_zero(&reopened), Held(digest), "{prefix}");
    }
}

#[test]
fn sidecar_inventory_retains_the_same_slot_across_phase_publication() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("audit");
    let store = open_inventory_test_store(&root);
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let name = sidecar_file_name_v1(digest);
    store.store(fixture.sidecar.clone()).unwrap();
    let collecting = store.root.read(&name, max_record_bytes()).unwrap();
    let approval = audit_approval(&store, &fixture, digest, 12);
    store
        .record_audited(digest, vec![approval.clone()], 12)
        .unwrap();
    let audited = store.root.read(&name, max_record_bytes()).unwrap();
    // Restore the exact pre-rename image, including the unpublished new bytes in staging.
    store.persist_record_v1(digest, &collecting, true).unwrap();
    store
        .staging
        .write_atomic(".iroha-fs-1-0.tmp", &audited, PublishMode::CreateNew)
        .unwrap();
    drop(store);

    let reopened = open_inventory_test_store(&root);
    assert_eq!(
        reopened.read_record_v1(digest).unwrap().lifecycle,
        PrivateSettlementSidecarLifecycleV1::Collecting
    );
    assert_eq!(slot_zero(&reopened), SidecarInventorySlotV1::Held(digest));
    reopened.record_audited(digest, vec![approval], 12).unwrap();
    drop(reopened);
    let reopened = open_inventory_test_store(&root);
    assert_eq!(
        reopened.root.read(&name, max_record_bytes()).unwrap(),
        audited
    );
    assert_eq!(slot_zero(&reopened), SidecarInventorySlotV1::Held(digest));
}

#[test]
fn sidecar_inventory_releases_a_terminal_record_across_restart_and_loss() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("terminal");
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let store = open_inventory_test_store(&root);
    stage_fixture(&store, &fixture, digest);
    assert_eq!(store.staged_lock_evidence_v1().unwrap().counts.total, 5);
    let held = slot_zero(&store);
    assert_eq!(held, SidecarInventorySlotV1::Held(digest));
    let height = fixture.sidecar.manifest.expiry_height + 1;
    assert_eq!(
        store
            .reconcile_terminal_state(digest, None, None, height)
            .unwrap(),
        PrivateSettlementReconciliationOutcomeV1::Expired
    );
    assert_eq!(slot_zero(&store), SidecarInventorySlotV1::Vacant);
    // Cut after the terminal record was published and before the old Held slot was vacated.
    publish_test_slot(&store, "0", held, PublishMode::Replace);
    drop(store);
    let reopened = open_inventory_test_store(&root);
    assert_eq!(
        reopened.read_record_v1(digest).unwrap().lifecycle,
        PrivateSettlementSidecarLifecycleV1::Expired
    );
    assert_eq!(reopened.staged_lock_evidence_v1().unwrap().counts.total, 0);
    assert_eq!(slot_zero(&reopened), SidecarInventorySlotV1::Vacant);
    drop(reopened);
    fs::remove_file(root.join(sidecar_file_name_v1(digest))).unwrap();
    let reopened = open_inventory_test_store(&root);
    assert!(reopened.state.lock().unwrap().index.is_empty());
    assert_eq!(reopened.staged_lock_evidence_v1().unwrap().counts.total, 0);
}

#[test]
fn sidecar_inventory_reuses_the_terminal_slot_after_retention_prune() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("prune");
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let store = open_inventory_test_store(&root);
    stage_fixture(&store, &fixture, digest);
    let expiry = fixture.sidecar.manifest.expiry_height;
    let retention = fixture
        .sidecar
        .payload
        .availability
        .body
        .retention_until_height;
    store
        .reconcile_terminal_state(digest, None, None, expiry + 1)
        .unwrap();
    assert_eq!(store.prune(retention).unwrap(), 0);
    drop(store);
    let reopened = open_inventory_test_store(&root);
    assert_eq!(reopened.prune(retention + 1).unwrap(), 1);
    drop(reopened);
    let reopened = open_inventory_test_store(&root);
    assert!(!root.join(sidecar_file_name_v1(digest)).exists());
    assert_eq!(slot_zero(&reopened), SidecarInventorySlotV1::Vacant);
    let successor = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let next_digest = successor.sidecar.payload_digest();
    reopened.store(successor.sidecar).unwrap();
    assert_eq!(
        slot_zero(&reopened),
        SidecarInventorySlotV1::Held(next_digest)
    );
    assert_eq!(reopened.inventory_directory.entries(1).unwrap(), ["0"]);
}

#[test]
fn sidecar_inventory_rejects_missing_or_truncated_evidence_with_a_live_record() {
    let temporary = tempfile::tempdir().unwrap();
    let fixture = sidecar_fixture();
    for damage in [
        "directory",
        "missing-size",
        "short-size",
        "missing-slot",
        "missing-slot-and-record",
        "short-slot",
        "vacant-slot",
        "linked-slot",
        "oversized-slot",
    ] {
        let root = temporary.path().join(damage);
        let store = open_inventory_test_store(&root);
        store.store(fixture.sidecar.clone()).unwrap();
        store
            .staging
            .write_atomic(".iroha-fs-1-0.tmp", b"partial", PublishMode::CreateNew)
            .unwrap();
        drop(store);
        let slot = root.join(".inventory/0");
        let size = root.join(".inventory-size");
        match damage {
            "directory" => {
                fs::rename(root.join(".inventory"), temporary.path().join("displaced")).unwrap()
            }
            "missing-size" => fs::remove_file(size).unwrap(),
            "missing-slot" => fs::remove_file(slot).unwrap(),
            "missing-slot-and-record" => {
                fs::remove_file(slot).unwrap();
                fs::remove_file(root.join(sidecar_file_name_v1(fixture.sidecar.payload_digest())))
                    .unwrap();
            }
            "short-size" | "short-slot" => {
                let target = if damage == "short-size" { size } else { slot };
                let file = fs::OpenOptions::new().write(true).open(target).unwrap();
                file.set_len(file.metadata().unwrap().len() - 1).unwrap();
                file.sync_all().unwrap();
            }
            "linked-slot" => fs::hard_link(slot, temporary.path().join("slot-link")).unwrap(),
            "oversized-slot" => fs::OpenOptions::new()
                .write(true)
                .open(slot)
                .unwrap()
                .set_len(257)
                .unwrap(),
            "vacant-slot" => fs::write(
                slot,
                norito::encode_canonical(&SidecarInventorySlotV1::Vacant).unwrap(),
            )
            .unwrap(),
            _ => unreachable!(),
        }
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
            PrivateSettlementSidecarStoreErrorV1::Corrupt,
            "{damage}"
        );
        assert_eq!(
            fs::read(
                root.join(SIDECAR_STAGING_DIRECTORY_V1)
                    .join(".iroha-fs-1-0.tmp")
            )
            .unwrap(),
            b"partial",
            "{damage}"
        );
    }
}

#[test]
fn sidecar_inventory_write_failure_refuses_availability_until_reopen() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("failed-inventory-write");
    let store = open_inventory_test_store(&root);
    let fixture = sidecar_fixture();
    let material = provisional_material_fixture(&fixture);
    // The next CreateNew collides before the size or record can be published.
    publish_test_slot(
        &store,
        "0",
        SidecarInventorySlotV1::Vacant,
        PublishMode::CreateNew,
    );
    assert_eq!(
        store.store(fixture.sidecar.clone()),
        Err(PrivateSettlementSidecarStoreErrorV1::Backend)
    );
    assert_eq!(
        store.store_provisional_unverified_for_tests(
            material.clone(),
            fixture.sidecar.stored_at_height
        ),
        Err(PrivateSettlementSidecarStoreErrorV1::Backend)
    );
    drop(store);
    let recovered = open_inventory_test_store(&root);
    assert_eq!(
        recovered
            .store_provisional_unverified_for_tests(material, fixture.sidecar.stored_at_height)
            .unwrap(),
        PrivateSettlementSidecarStoreOutcomeV1::Stored
    );
}

#[test]
fn sidecar_inventory_rejects_held_record_loss_during_another_create() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("overlapping-loss");
    let store = open_inventory_test_store(&root);
    let first = sidecar_fixture();
    let lost = first.sidecar.payload_digest();
    stage_fixture(&store, &first, lost);
    let second = sidecar_fixture_with_threshold_and_ordinal(1, 1);
    let record = DurablePrivateSettlementSidecarV1::new(second.sidecar);
    let digest = record.payload_digest();
    publish_test_slot(
        &store,
        "1",
        SidecarInventorySlotV1::Vacant,
        PublishMode::CreateNew,
    );
    publish_test_inventory_size(&store, 2);
    publish_test_slot(
        &store,
        "1",
        SidecarInventorySlotV1::Creating(digest),
        PublishMode::Replace,
    );
    store
        .persist_record_v1(digest, &norito::encode_canonical(&record).unwrap(), false)
        .unwrap();
    drop(store);
    fs::remove_file(root.join(sidecar_file_name_v1(lost))).unwrap();
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::Corrupt
    );
}

#[test]
fn duplicate_held_slots_refuse_restart_and_preserve_both_obligations() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("duplicate");
    let store = open_inventory_test_store(&root);
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    stage_fixture(&store, &fixture, digest);
    let held = slot_zero(&store);
    assert_eq!(held, SidecarInventorySlotV1::Held(digest));
    publish_test_slot(&store, "1", held, PublishMode::CreateNew);
    publish_test_inventory_size(&store, 2);
    drop(store);
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::Corrupt
    );
    let expected = norito::encode_canonical(&held).unwrap();
    for slot in ["0", "1"] {
        assert_eq!(
            fs::read(root.join(INVENTORY_DIRECTORY).join(slot)).unwrap(),
            expected
        );
    }
    assert!(root.join(sidecar_file_name_v1(digest)).exists());
}

#[test]
fn multiple_recovery_prefixes_refuse_restart_before_repairing_either_slot() {
    use SidecarInventorySlotV1::{Creating, Vacant};
    let temporary = tempfile::tempdir().unwrap();
    let first = Creating(Hash::new(b"first interrupted create"));
    let second = Creating(Hash::new(b"second interrupted create"));
    for (name, size, tail) in [("two-repairs", 2, second), ("repair-and-orphan", 1, Vacant)] {
        let root = temporary.path().join(name);
        let store = open_inventory_test_store(&root);
        publish_test_slot(&store, "0", first, PublishMode::CreateNew);
        publish_test_slot(&store, "1", tail, PublishMode::CreateNew);
        publish_test_inventory_size(&store, size);
        drop(store);
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap_err(),
            PrivateSettlementSidecarStoreErrorV1::Corrupt,
            "{name}"
        );
        for (number, value) in [("0", first), ("1", tail)] {
            assert_eq!(
                fs::read(root.join(INVENTORY_DIRECTORY).join(number)).unwrap(),
                norito::encode_canonical(&value).unwrap(),
                "{name}"
            );
        }
    }
}

#[test]
fn promotion_recovery_with_provisional_bytes_requires_the_certified_held_record() {
    use SidecarInventorySlotV1::{Creating, Held, Vacant};
    let temporary = tempfile::tempdir().unwrap();
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let record = DurablePrivateSettlementSidecarV1::new(fixture.sidecar.clone());
    let material = provisional_material_fixture(&fixture);
    for (name, slot, certified) in [
        ("intent", Creating(digest), false),
        ("published", Creating(digest), true),
        ("acknowledged", Held(digest), true),
        ("lost-after-ack", Held(digest), false),
    ] {
        let root = temporary.path().join(name);
        let store = open_inventory_test_store(&root);
        store
            .store_provisional_unverified_for_tests(
                material.clone(),
                fixture.sidecar.stored_at_height,
            )
            .unwrap();
        let provisional = root.join(provisional_file_name_v1(digest));
        let original = fs::read(&provisional).unwrap();
        publish_test_slot(&store, "0", slot, PublishMode::CreateNew);
        publish_test_inventory_size(&store, 1);
        if certified {
            store
                .persist_record_v1(digest, &norito::encode_canonical(&record).unwrap(), false)
                .unwrap();
        }
        let temp_name = ".iroha-fs-1-0.tmp";
        store
            .staging
            .write_atomic(temp_name, b"unpublished", PublishMode::CreateNew)
            .unwrap();
        drop(store);
        let staged = root.join(SIDECAR_STAGING_DIRECTORY_V1).join(temp_name);
        let result = PrivateSettlementFileSidecarStoreV1::open(&root, Default::default());
        if slot == Held(digest) && !certified {
            assert_eq!(
                result.unwrap_err(),
                PrivateSettlementSidecarStoreErrorV1::Corrupt
            );
            assert_eq!(fs::read(provisional).unwrap(), original);
            assert_eq!(fs::read(staged).unwrap(), b"unpublished");
        } else {
            let reopened = result.unwrap();
            assert!(!staged.exists(), "{name}");
            if certified {
                assert_eq!(slot_zero(&reopened), Held(digest));
                assert!(reopened.read_record_v1(digest).unwrap() == record);
                assert!(!provisional.exists(), "{name}");
            } else {
                assert_eq!(slot_zero(&reopened), Vacant);
                assert_eq!(fs::read(provisional).unwrap(), original);
                assert_eq!(
                    reopened.promote(fixture.sidecar.clone()).unwrap(),
                    PrivateSettlementSidecarStoreOutcomeV1::Stored
                );
            }
        }
    }
}

#[test]
fn sidecar_custody_uses_the_original_native_exclusive_writer_lock() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("native-writer");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    let original = FileIdentity::of(&store.writer_lock).unwrap();
    validate_sidecar_writer_v1(&store.staging, &store.writer_lock).unwrap();
    // Bypass the process-local lease to exercise the actual kernel ownership boundary.
    let contender = PrivateDirectory::open(&root)
        .unwrap()
        .open_child(SIDECAR_STAGING_DIRECTORY_V1)
        .unwrap();
    assert_eq!(
        acquire_sidecar_store_writer_lock_v1(&contender).unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen
    );
    drop(contender);
    drop(store);
    let reopened = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    assert_eq!(FileIdentity::of(&reopened.writer_lock).unwrap(), original);
}

#[test]
fn sidecar_custody_rejects_unknown_names_before_discarding_a_staged_file() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("staging");
    drop(
        PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .unwrap(),
    );
    let owner = PrivateDirectory::open(&root)
        .unwrap()
        .open_child(SIDECAR_STAGING_DIRECTORY_V1)
        .unwrap();
    owner
        .write_atomic(".iroha-fs-1-0.tmp", b"partial", PublishMode::CreateNew)
        .unwrap();
    owner
        .write_atomic(".iroha-fs-01-0.tmp", b"unknown", PublishMode::CreateNew)
        .unwrap();
    let before = owner.entries(3).unwrap();
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default()
        )
        .unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::Corrupt
    );
    assert_eq!(owner.entries(3).unwrap(), before);
    assert_eq!(
        owner.read(".iroha-fs-1-0.tmp", 7).unwrap().as_slice(),
        b"partial"
    );
    owner.remove_private(".iroha-fs-01-0.tmp").unwrap();
    drop(owner);
    let recovered = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    assert_eq!(
        recovered.staging.entries(1).unwrap(),
        [SIDECAR_WRITER_LOCK_FILE_V1]
    );
}

#[test]
fn sidecar_custody_refuses_record_hardlinks_and_missing_replace_targets() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("records");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    store.store(fixture.sidecar).unwrap();
    let name = sidecar_file_name_v1(digest);
    let before = store.root.read(&name, max_record_bytes()).unwrap();
    assert!(
        store
            .persist_named_record_v1(&name, b"substitution", false)
            .is_err()
    );
    assert_eq!(store.root.read(&name, before.len()).unwrap(), before);
    let absent = sidecar_file_name_v1(Hash::prehashed([0x91; 32]));
    assert!(
        store
            .persist_named_record_v1(&absent, b"new", true)
            .is_err()
    );
    assert!(store.root.read_optional(&absent, 3).unwrap().is_none());
    fs::hard_link(root.join(&name), root.join(&absent)).unwrap();
    assert!(matches!(
        store.read_record_v1(digest),
        Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
    ));
    drop(store);
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default()
        )
        .unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::Corrupt
    );
}

#[test]
fn sidecar_custody_recovers_a_real_promotion_prefix_at_the_configured_count_limit() {
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let material = provisional_material_fixture(&fixture);
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("promotion");
    let config = PrivateSettlementSidecarStoreConfigV1::new(
        1,
        PRIVATE_SETTLEMENT_SIDECAR_MAX_RECORD_BYTES_V1,
    )
    .unwrap();
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, config).unwrap();
    store
        .store_provisional_unverified_for_tests(material, fixture.sidecar.stored_at_height)
        .unwrap();
    // Exact crash point: final bytes have committed, provisional deletion has not.
    let final_record = DurablePrivateSettlementSidecarV1::new(fixture.sidecar);
    final_record.validate().unwrap();
    assert!(final_matches_provisional_v1(
        &final_record.sidecar,
        &store.read_provisional_record_v1(digest).unwrap()
    ));
    let encoded = norito::encode_canonical(&final_record).unwrap();
    store
        .create_inventoried_record_v1(&mut store.state.lock().unwrap(), digest, &encoded)
        .unwrap();
    assert_eq!(store.root.entries(5).unwrap().len(), 5);
    drop(store);
    let recovered = PrivateSettlementFileSidecarStoreV1::open(&root, config).unwrap();
    assert!(recovered.read_record_v1(digest).unwrap() == final_record);
    assert!(
        recovered
            .root
            .read_optional(provisional_file_name_v1(digest), max_record_bytes())
            .unwrap()
            .is_none()
    );
    let state = recovered.state.lock().unwrap();
    assert_eq!(state.index.len(), 1);
    assert!(state.provisional_index.is_empty());
    assert_eq!(state.canonical_bytes, encoded.len() as u64);
    assert!(!state.poisoned);
}

#[cfg(unix)]
#[test]
fn sidecar_custody_rejects_replaced_lock_and_ancestor_without_publication() {
    use std::os::unix::fs::PermissionsExt as _;
    for substitute in ["lock", "ancestor"] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("original");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .unwrap();
        match substitute {
            "lock" => {
                fs::rename(
                    store.staging.path().join(SIDECAR_WRITER_LOCK_FILE_V1),
                    store.staging.path().join("displaced-lock"),
                )
                .unwrap();
                let replacement = store
                    .staging
                    .create_lock(SIDECAR_WRITER_LOCK_FILE_V1)
                    .unwrap();
                assert_ne!(
                    FileIdentity::of(&replacement).unwrap(),
                    FileIdentity::of(&store.writer_lock).unwrap()
                );
            }
            "ancestor" => {
                fs::rename(&root, temporary.path().join("displaced-root")).unwrap();
                fs::create_dir(&root).unwrap();
                fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            }
            _ => unreachable!(),
        }
        assert_eq!(
            validate_sidecar_writer_v1(&store.staging, &store.writer_lock),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
        let target = sidecar_file_name_v1(Hash::prehashed([0x73; 32]));
        let failure = store
            .persist_named_record_v1(&target, b"must not publish", false)
            .unwrap_err();
        assert!(!failure.may_have_committed);
        assert!(!root.join(target).exists());
    }
}

#[cfg(windows)]
#[test]
fn sidecar_custody_windows_retains_no_delete_sharing_for_root_and_lock() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("original");
    let store = PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap();
    assert!(fs::rename(&root, temporary.path().join("substitution")).is_err());
    assert!(
        fs::rename(
            store.staging.path().join(SIDECAR_WRITER_LOCK_FILE_V1),
            root.join("substitution-lock")
        )
        .is_err()
    );
    validate_sidecar_writer_v1(&store.staging, &store.writer_lock).unwrap();
}

#[test]
fn sidecar_custody_rejects_retired_flat_names_and_missing_original_staging() {
    let temporary = tempfile::tempdir().unwrap();
    for flat_name in [SIDECAR_WRITER_LOCK_FILE_V1, ".iroha-fs-1-0.tmp", ".tmp"] {
        let root = temporary
            .path()
            .join(format!("retired-{}", flat_name.len()));
        let owner = PrivateDirectory::open_or_create(&root).unwrap();
        owner
            .write_atomic(flat_name, b"retired", PublishMode::CreateNew)
            .unwrap();
        let before = owner.entries(1).unwrap();
        assert_eq!(
            PrivateSettlementFileSidecarStoreV1::open(
                &root,
                PrivateSettlementSidecarStoreConfigV1::default()
            )
            .unwrap_err(),
            PrivateSettlementSidecarStoreErrorV1::Corrupt
        );
        assert_eq!(owner.entries(1).unwrap(), before);
        assert_eq!(owner.read(flat_name, 7).unwrap().as_slice(), b"retired");
    }
    let root = temporary.path().join("missing-staging");
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    store.store(fixture.sidecar).unwrap();
    let original = store.read_record_v1(digest).unwrap();
    drop(store);
    fs::rename(
        root.join(SIDECAR_STAGING_DIRECTORY_V1),
        temporary.path().join("original-staging"),
    )
    .unwrap();
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default()
        )
        .unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::Corrupt
    );
    assert!(!root.join(SIDECAR_STAGING_DIRECTORY_V1).exists());
    let owner = PrivateDirectory::open(&root).unwrap();
    let bytes = owner
        .read(sidecar_file_name_v1(digest), max_record_bytes())
        .unwrap();
    assert!(
        norito::decode_canonical::<DurablePrivateSettlementSidecarV1>(&bytes).unwrap() == original
    );
}

#[test]
fn sidecar_custody_preserves_staging_on_unknown_or_unsafe_committed_entry() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("preserve-staging");
    let fixture = sidecar_fixture();
    let digest = fixture.sidecar.payload_digest();
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    store.store(fixture.sidecar).unwrap();
    store
        .staging
        .write_atomic(".iroha-fs-1-0.tmp", b"partial", PublishMode::CreateNew)
        .unwrap();
    drop(store);
    let owner = PrivateDirectory::open(&root).unwrap();
    owner
        .write_atomic("unknown", b"unknown", PublishMode::CreateNew)
        .unwrap();
    assert!(
        PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default()
        )
        .is_err()
    );
    let staging = owner.open_child(SIDECAR_STAGING_DIRECTORY_V1).unwrap();
    assert_eq!(
        staging.read(".iroha-fs-1-0.tmp", 7).unwrap().as_slice(),
        b"partial"
    );
    owner.remove_private("unknown").unwrap();
    let linked = sidecar_file_name_v1(Hash::prehashed([0x98; 32]));
    fs::hard_link(root.join(sidecar_file_name_v1(digest)), root.join(&linked)).unwrap();
    assert_eq!(
        PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::default()
        )
        .unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::Corrupt
    );
    assert_eq!(
        staging.read(".iroha-fs-1-0.tmp", 7).unwrap().as_slice(),
        b"partial"
    );
    assert_eq!(owner.entries(5).unwrap().len(), 5);
}

#[cfg(unix)]
#[test]
fn sidecar_custody_restart_preserves_authenticated_records_under_64_descriptor_limit() {
    const CHILD_MARKER: &str = "IROHA_SIDECAR_STAGING_LIMIT_TEST";
    if std::env::var_os(CHILD_MARKER).is_none() {
        let result = crate::unit_test_support::test_child_output(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "private_settlement::sidecar_store::tests::sidecar_custody_restart_preserves_authenticated_records_under_64_descriptor_limit",
                    "--nocapture",
                ])
                .env(CHILD_MARKER, "1"),
        )
        .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success()
                && stdout.contains("running 1 test")
                && stdout.contains("test result: ok. 1 passed; 0 failed"),
            "{}{}",
            stdout,
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    // The child lowers its own descriptor limit once the loader has finished:
    // a limit applied before exec also starves the dynamic loader, which may
    // have to open every shared-cache file at once.
    lower_descriptor_limit_to(64);
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("restart");
    let store = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    let mut originals = Vec::new();
    for ordinal in [0, 1] {
        let fixture = sidecar_fixture_with_threshold_and_ordinal(1, ordinal);
        let digest = fixture.sidecar.payload_digest();
        store.store(fixture.sidecar).unwrap();
        originals.push((digest, store.read_record_v1(digest).unwrap()));
    }
    let before = store.staged_lock_evidence_v1().unwrap();
    store
        .staging
        .write_atomic(".iroha-fs-1-0.tmp", b"interrupted", PublishMode::CreateNew)
        .unwrap();
    drop(store);
    let reopened = PrivateSettlementFileSidecarStoreV1::open(
        &root,
        PrivateSettlementSidecarStoreConfigV1::default(),
    )
    .unwrap();
    for (digest, original) in originals {
        assert!(reopened.read_record_v1(digest).unwrap() == original);
    }
    assert_eq!(reopened.staged_lock_evidence_v1().unwrap(), before);
    assert_eq!(
        reopened.staging.entries(1).unwrap(),
        [SIDECAR_WRITER_LOCK_FILE_V1]
    );
    assert_eq!(reopened.root.entries(5).unwrap().len(), 5);
    assert_eq!(
        acquire_sidecar_store_writer_lock_v1(&reopened.staging).unwrap_err(),
        PrivateSettlementSidecarStoreErrorV1::StoreAlreadyOpen
    );
}

/// Lower this process's soft and hard descriptor limits to at most `limit`, as
/// `ulimit -n` does, and check that the soft limit now admits no more.
#[cfg(unix)]
fn lower_descriptor_limit_to(limit: u64) {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let lowered = |value: Option<u64>| Some(value.map_or(limit, |value| value.min(limit)));
    let inherited = getrlimit(Resource::Nofile);
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: lowered(inherited.current),
            maximum: lowered(inherited.maximum),
        },
    )
    .unwrap();
    let applied = getrlimit(Resource::Nofile);
    assert_eq!(applied.current, lowered(inherited.current));
    assert!(applied.current.is_some_and(|value| value <= limit));
}
