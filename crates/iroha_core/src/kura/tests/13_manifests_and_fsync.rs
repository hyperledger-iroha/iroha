#[test]
fn prune_sidecars_remove_temps_and_fail_closed_on_non_file_suffix() {
    let temp_dir = TempDir::new().unwrap();
    let mut store = new_block_store(&temp_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    store
        .write_da_block_bytes(1, b"retained")
        .expect("write retained sidecar");
    store
        .write_da_block_bytes(3, b"pruned")
        .expect("write pruned sidecar");
    let da_dir = primary_blocks_dir(&temp_dir).join("da_blocks");
    let retained = store.da_block_path(1);
    let pruned = store.da_block_path(3);
    let invalid_height = da_dir.join("not-a-height.norito");
    let temp_artifact = da_dir.join("00000000000000000004.norito.tmp");
    let directory_artifact = da_dir.join("00000000000000000005.norito");
    std::fs::write(&invalid_height, b"operator note").expect("write invalid sidecar name");
    std::fs::write(&temp_artifact, b"partial temp").expect("write temp artifact");
    std::fs::create_dir(&directory_artifact).expect("create directory artifact");
    assert!(matches!(
        store.prune(2),
        Err(Error::IO(error, _))
            if error.kind() == ErrorKind::InvalidData && error.to_string().contains("not removable as a file")
    ));
    std::fs::remove_dir(&directory_artifact).expect("remove blocking directory artifact");
    store.prune(2).expect("retry sidecar prune");
    assert!(
        !retained.exists(),
        "sidecars without a retained canonical index entry must be removed"
    );
    assert!(!pruned.exists(), "above-tip sidecar should be removed");
    assert!(
        invalid_height.exists(),
        "non-height .norito artifacts should be ignored"
    );
    assert!(
        !temp_artifact.exists(),
        "above-tip temporary sidecars must be removed"
    );
}
#[test]
fn fast_init_does_not_create_a_missing_store_root() {
    let parent = TempDir::new().unwrap();
    let missing = parent.path().join("not-initialized");
    let mut config = kura_config_for_path(&missing, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;

    Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
        .expect_err("Fast requires storage previously initialized by Strict mode");

    assert!(
        !missing.exists(),
        "Fast startup must not create a missing Kura store root"
    );
}

#[test]
fn fast_init_caps_recent_block_cache_without_changing_durable_history() {
    let temp_dir = TempDir::new().unwrap();
    let strict_config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    let lane_config = RuntimeLaneConfig::default();
    let catalog = LaneCatalog::default();
    let (strict_kura, _) =
        Kura::new_with_configured_lane_catalog(&strict_config, &lane_config, &catalog)
            .expect("Strict initializes the store");
    establish_configured_lane_markers_for_test(&strict_kura, &lane_config);
    drop(strict_kura);

    let mut fast_config = strict_config;
    fast_config.init_mode = InitMode::Fast;
    fast_config.blocks_in_memory = NonZeroUsize::new(usize::MAX).unwrap();
    let (fast_kura, BlockCount(count)) =
        Kura::new_with_configured_lane_catalog(&fast_config, &lane_config, &catalog)
            .expect("Fast opens the exact original canonical store");
    assert_eq!(count, 0);
    assert_eq!(fast_kura.blocks_in_memory, NonZeroUsize::new(256).unwrap());
}

#[test]
fn fast_init_rejects_an_unmarked_tip_hash_without_mutation() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 1);
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let hash_path = blocks_dir.join(HASHES_FILE_NAME);
    let mut hash_bytes = std::fs::read(&hash_path).expect("read committed hash journal");
    hash_bytes[Hash::LENGTH - 1] &= !1;
    std::fs::write(&hash_path, &hash_bytes).expect("clear the canonical hash marker bit");
    let paths = [
        blocks_dir.join(DATA_FILE_NAME),
        blocks_dir.join(INDEX_FILE_NAME),
        hash_path,
        blocks_dir.join(COUNT_FILE_NAME),
    ];
    let before = paths
        .iter()
        .map(std::fs::read)
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();

    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    assert!(
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .is_err(),
        "Fast must compare the exact marker-bound tip bytes without normalizing corruption"
    );

    let after = paths
        .iter()
        .map(std::fs::read)
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(after, before, "Fast rejection must not repair the journal");
}

#[test]
fn hash_journal_reader_rejects_an_unmarked_entry() {
    let temp_dir = TempDir::new().unwrap();
    populate_raw_block_store(&temp_dir, 2);
    let hash_path = primary_blocks_dir(&temp_dir).join(HASHES_FILE_NAME);
    let mut hash_bytes = std::fs::read(&hash_path).expect("read committed hash journal");
    hash_bytes[Hash::LENGTH - 1] &= !1;
    std::fs::write(&hash_path, hash_bytes).expect("clear an interior canonical marker bit");

    let mut store = new_block_store(&temp_dir);
    assert!(matches!(
        store.read_block_hashes(0, 1),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
}

#[test]
fn fast_init_rejects_truncated_committed_body_without_mutation() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let data_path = blocks_dir.join(DATA_FILE_NAME);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&data_path)
        .unwrap();
    let len = file.metadata().unwrap().len();
    file.set_len(len.saturating_sub(4)).unwrap();
    drop(file);
    let paths = [
        blocks_dir.join(DATA_FILE_NAME),
        blocks_dir.join(INDEX_FILE_NAME),
        blocks_dir.join(HASHES_FILE_NAME),
        blocks_dir.join(COUNT_FILE_NAME),
    ];
    let before = paths
        .iter()
        .map(std::fs::read)
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    assert!(
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default(),)
            .is_err()
    );
    let after = paths
        .iter()
        .map(std::fs::read)
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        after, before,
        "Fast preflight must not lower the marker or prune committed bytes"
    );
}
#[test]
fn fast_init_leaves_unpublished_journal_suffix_for_strict_recovery() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let index_path = blocks_dir.join(INDEX_FILE_NAME);
    let hashes_path = blocks_dir.join(HASHES_FILE_NAME);
    {
        let mut index = std::fs::OpenOptions::new()
            .append(true)
            .open(&index_path)
            .unwrap();
        index
            .write_all(
                &BlockIndex {
                    start: 0,
                    length: 1,
                }
                .encode(),
            )
            .unwrap();
        let mut hashes = std::fs::OpenOptions::new()
            .append(true)
            .open(&hashes_path)
            .unwrap();
        hashes.write_all(&[0xCC; Hash::LENGTH]).unwrap();
    }
    let before_index = std::fs::read(&index_path).unwrap();
    let before_hashes = std::fs::read(&hashes_path).unwrap();

    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    let (kura, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("Fast must trust only the published marker boundary");
    assert_eq!(count, 3);
    assert_eq!(std::fs::read(&index_path).unwrap(), before_index);
    assert_eq!(std::fs::read(&hashes_path).unwrap(), before_hashes);
    drop(kura);

    config.init_mode = InitMode::Strict;
    let (_, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("Strict restart must reconcile the unpublished suffix");
    assert_eq!(count, 3);
    assert_eq!(
        std::fs::metadata(&index_path).unwrap().len(),
        3 * BlockIndex::SIZE
    );
    assert_eq!(
        std::fs::metadata(&hashes_path).unwrap().len(),
        3 * SIZE_OF_BLOCK_HASH
    );
}
#[test]
fn fast_init_ignores_auxiliary_storage_recovery_without_mutation() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let staged_bytes = b"Strict recovery required";
    let stage_paths = [
        blocks_dir
            .join(COUNT_FILE_NAME)
            .with_extension("norito.tmp"),
        blocks_dir.join(DA_BLOCK_REWRITE_STAGE_FILE_NAME),
        blocks_dir.join(EVICTION_COMPACTION_STAGE_FILE_NAME),
        blocks_dir.join("canonical_association_stage.norito"),
    ];
    for path in &stage_paths {
        std::fs::write(path, staged_bytes).expect("forge pending storage stage");
    }
    let retained_stage = blocks_dir.join("retained_block_rewrite_staging");
    std::fs::create_dir(&retained_stage).expect("create retained rewrite stage");
    std::fs::write(retained_stage.join("opaque"), staged_bytes)
        .expect("forge retained rewrite stage payload");
    let before = snapshot_regular_test_tree(&blocks_dir);

    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    let (kura, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("Fast must ignore a canonical association stage");
    assert_eq!(count, 3);
    drop(kura);

    assert_eq!(
        snapshot_regular_test_tree(&blocks_dir),
        before,
        "Fast startup must leave every auxiliary recovery artifact untouched"
    );
}
#[test]
fn fast_init_ignores_prune_recovery_without_root_inventory() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let intent_bytes = b"Strict recovery required";
    let intent_paths = [
        temp_dir.path().join("prune_intent.norito"),
        temp_dir.path().join("prune_intent.norito.tmp"),
    ];
    for path in &intent_paths {
        std::fs::write(path, intent_bytes).expect("forge pending prune intent");
    }
    let before = snapshot_regular_test_tree(temp_dir.path());

    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    let (kura, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("Fast must ignore prune artifacts");
    assert_eq!(count, 3);
    drop(kura);

    assert_eq!(snapshot_regular_test_tree(temp_dir.path()), before);
}
#[test]
fn fast_init_poisoned_oversized_interior_index_before_body_read() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let index_path = primary_blocks_dir(&temp_dir).join(INDEX_FILE_NAME);
    let oversized = BlockIndex {
        start: 0,
        length: STRICT_INIT_MAX_BLOCK_BYTES.saturating_add(1),
    };
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&index_path)
            .unwrap();
        file.seek(SeekFrom::Start(BlockIndex::SIZE)).unwrap();
        file.write_all(&oversized.encode()).unwrap();
        file.flush().unwrap();
    }

    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    let (kura, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("Fast init defers interior index validation");
    assert_eq!(count, 3);
    assert_eq!(kura.canonical_body_bytes_read_for_test(), 0);

    assert!(matches!(
        kura.get_block(
            nonzero!(2_usize),
            &crate::state::AllocationBudget::new(64 * 1024 * 1024)
        ),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(_))
    ));
    assert!(kura.canonical_storage_poisoned.load(Ordering::Acquire));
    assert_eq!(kura.canonical_body_bytes_read_for_test(), 0);
    assert!(kura.block_store.lock().data_mmap.is_none());
}
#[test]
fn block_height_hash_index_keeps_the_earliest_height() {
    let first =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x11; Hash::LENGTH]));
    let second =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x22; Hash::LENGTH]));
    let block_data: BlockData = vec![(first, None), (second, None), (first, None)]
        .into_iter()
        .collect();

    let index = Kura::build_block_height_index(&block_data);

    assert_eq!(index.get(&first), Some(&nonzero!(1_usize)));
    assert_eq!(index.get(&second), Some(&nonzero!(2_usize)));
}
#[test]
fn commit_marker_prunes_excess_entries_on_init() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    for _ in 0..3 {
        store.append_block_to_chain(&blocks.next()).unwrap();
    }
    store.write_commit_marker(1).unwrap();
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    reopened.create_files_if_they_do_not_exist().unwrap();
    assert_eq!(reopened.read_index_count().unwrap(), 1);
    assert_eq!(reopened.read_hashes_count().unwrap(), 1);
    assert_eq!(reopened.read_durable_index_count().unwrap(), 1);
    let marker = reopened.read_commit_marker().unwrap().expect("marker");
    assert_eq!(marker.count, 1);
    let last = reopened.read_block_index(0).unwrap();
    let data_len = reopened.data_file_len().unwrap();
    assert_eq!(data_len, last.start + last.length);
}
#[test]
fn commit_marker_truncates_hashes_tail_on_init() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    for _ in 0..2 {
        store.append_block_to_chain(&blocks.next()).unwrap();
    }
    let hashes_path = blocks_dir.join(HASHES_FILE_NAME);
    let hashes_file = std::fs::OpenOptions::new()
        .write(true)
        .open(&hashes_path)
        .unwrap();
    hashes_file.set_len(3 * SIZE_OF_BLOCK_HASH).unwrap();
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    reopened.create_files_if_they_do_not_exist().unwrap();
    assert_eq!(reopened.read_index_count().unwrap(), 2);
    assert_eq!(reopened.read_hashes_count().unwrap(), 2);
}
#[test]
fn commit_marker_overwrites_existing_file() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    store.append_block_to_chain(&blocks.next()).unwrap();
    store.append_block_to_chain(&blocks.next()).unwrap();
    store.write_commit_marker(1).unwrap();
    store.write_commit_marker(2).unwrap();
    let marker = store.read_commit_marker().unwrap().expect("marker");
    assert_eq!(marker.count, 2);
    assert!(blocks_dir.join(COUNT_FILE_NAME).exists());
}
#[test]
fn commit_marker_boundary_is_canonical_and_ambient_independent() {
    let temp_dir = TempDir::new().expect("create commit-marker root");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    let marker = BlockStoreCommitMarker::new(0, None);
    let canonical = norito::encode_canonical(&marker).expect("encode canonical commit marker");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    {
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        store
            .write_commit_marker_value(&marker)
            .expect("write marker under alternate ambient layout");
        assert_ne!(
            norito::to_bytes(&marker).expect("encode ambient marker fixture"),
            canonical,
            "canonical marker encoding must restore the caller's ambient layout"
        );
    }
    let marker_path = store.commit_marker_path();
    assert_eq!(
        std::fs::read(&marker_path).expect("read published commit marker"),
        canonical,
        "durable marker publication must ignore ambient layout"
    );
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&marker).expect("encode alternate-layout commit marker")
    };
    assert_ne!(alternate, canonical);
    std::fs::write(&marker_path, &alternate).expect("replace marker with alternate layout");
    assert!(
        store.read_commit_marker().is_err(),
        "alternate layouts are rejected"
    );
    assert_eq!(
        fs::read(&marker_path).unwrap(),
        alternate,
        "rejected main marker bytes remain intact"
    );
}
#[test]
fn init_rejects_commit_marker_tip_hash_mismatch() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    store.append_block_to_chain(&blocks.next()).unwrap();
    let mut marker = store.read_commit_marker().unwrap().expect("marker");
    marker.tip_hash = Some(HashOf::from_untyped_unchecked(Hash::prehashed([0xA6; 32])));
    let marker_bytes = norito::to_bytes(&marker).expect("encode tampered marker");
    std::fs::write(store.commit_marker_path(), marker_bytes).expect("write tampered marker");
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    assert!(matches!(
        reopened.create_files_if_they_do_not_exist(),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
}
#[test]
fn init_rejects_nonempty_tip_on_empty_commit_marker() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let marker = BlockStoreCommitMarker {
        version: BlockStoreCommitMarker::VERSION,
        count: 0,
        tip_hash: Some(HashOf::from_untyped_unchecked(Hash::prehashed([0xA7; 32]))),
    };
    std::fs::write(
        store.commit_marker_path(),
        norito::to_bytes(&marker).expect("encode invalid empty marker"),
    )
    .expect("write invalid empty marker");
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    assert!(matches!(
        reopened.create_files_if_they_do_not_exist(),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
}
#[test]
fn corrupt_or_missing_commit_marker_never_reconstructs_occupied_history() {
    for damage in [
        "corrupt",
        "missing",
        "missing-and-missing-data",
        "corrupt-and-short-data",
    ] {
        let temp_dir = TempDir::new().unwrap();
        let blocks_dir = primary_blocks_dir(&temp_dir);
        let mut store = BlockStore::new(&blocks_dir);
        store.create_files_if_they_do_not_exist().unwrap();
        let mut blocks = NativeBlocks::new();
        store.append_block_to_chain(&blocks.next()).unwrap();
        store.append_block_to_chain(&blocks.next()).unwrap();
        let first = store.read_block_index(0).unwrap();
        drop(store);
        if damage.starts_with("missing") {
            fs::remove_file(blocks_dir.join(COUNT_FILE_NAME)).unwrap();
        } else {
            fs::write(blocks_dir.join(COUNT_FILE_NAME), b"corrupt").unwrap();
        }
        if damage == "missing-and-missing-data" {
            fs::remove_file(blocks_dir.join(DATA_FILE_NAME)).unwrap();
        }
        if damage == "corrupt-and-short-data" {
            fs::OpenOptions::new()
                .write(true)
                .open(blocks_dir.join(DATA_FILE_NAME))
                .unwrap()
                .set_len(first.start + first.length)
                .unwrap();
        }
        let files = [
            INDEX_FILE_NAME,
            HASHES_FILE_NAME,
            DATA_FILE_NAME,
            COUNT_FILE_NAME,
        ];
        let before = files.map(|file| fs::read(blocks_dir.join(file)).ok());
        let mut reopened = BlockStore::new(&blocks_dir);
        assert!(
            reopened.create_files_if_they_do_not_exist().is_err(),
            "{damage}"
        );
        for (file, expected) in files.into_iter().zip(before) {
            assert_eq!(
                fs::read(blocks_dir.join(file)).ok(),
                expected,
                "startup changed {file} after {damage}"
            );
        }
    }
}
#[test]
fn unpublished_temp_never_rewinds_stable_commit_authority() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    store.append_block_to_chain(&blocks.next()).unwrap();
    store.append_block_to_chain(&blocks.next()).unwrap();
    let stable = store.read_commit_marker().unwrap().unwrap();
    let temporary = store.commit_marker_path().with_extension("norito.tmp");
    let unpublished = norito::encode_canonical(&BlockStoreCommitMarker::new(0, None)).unwrap();
    fs::write(&temporary, &unpublished).unwrap();
    let files = [
        INDEX_FILE_NAME,
        HASHES_FILE_NAME,
        DATA_FILE_NAME,
        COUNT_FILE_NAME,
    ];
    let before = files.map(|file| fs::read(blocks_dir.join(file)).unwrap());
    assert_eq!(store.read_commit_marker().unwrap(), Some(stable));
    assert_eq!(
        fs::read(&temporary).unwrap(),
        unpublished,
        "reading does not publish or abort a temp"
    );
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    reopened.create_files_if_they_do_not_exist().unwrap();
    assert_eq!(reopened.read_durable_index_count().unwrap(), 2);
    assert!(
        !temporary.exists(),
        "startup aborts the unpublished temp after validating stable custody"
    );
    for (file, expected) in files.into_iter().zip(before) {
        assert_eq!(
            fs::read(blocks_dir.join(file)).unwrap(),
            expected,
            "stable {file} changed"
        );
    }
}
#[test]
fn index_misalignment_truncates_on_init() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    for _ in 0..2 {
        store.append_block_to_chain(&blocks.next()).unwrap();
    }
    let index_path = blocks_dir.join(INDEX_FILE_NAME);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&index_path)
        .unwrap();
    file.write_all(&[0u8; 3]).unwrap();
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    reopened.create_files_if_they_do_not_exist().unwrap();
    let len = reopened.index_file_len().unwrap();
    assert_eq!(len % BlockIndex::SIZE, 0);
    assert_eq!(reopened.read_index_count().unwrap(), 2);
}
#[test]
fn hashes_misalignment_truncates_on_init() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    for _ in 0..2 {
        store.append_block_to_chain(&blocks.next()).unwrap();
    }
    let hashes_path = blocks_dir.join(HASHES_FILE_NAME);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&hashes_path)
        .unwrap();
    file.write_all(&[0u8; 3]).unwrap();
    drop(store);
    let mut reopened = BlockStore::new(&blocks_dir);
    reopened.create_files_if_they_do_not_exist().unwrap();
    let len = reopened.hashes_file_len().unwrap();
    assert_eq!(len % SIZE_OF_BLOCK_HASH, 0);
    assert_eq!(reopened.read_hashes_count().unwrap(), 2);
}
#[test]
fn prune_does_not_advance_commit_marker() {
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let block = NativeBlocks::new().next();
    store.append_block_to_chain(block.as_ref()).unwrap();
    let marker = store.read_commit_marker().unwrap().expect("marker");
    assert_eq!(marker.count, 1);
    store.prune(5).unwrap();
    let marker_after = store.read_commit_marker().unwrap().expect("marker");
    assert_eq!(marker_after.count, 1);
    assert_eq!(store.read_index_count().unwrap(), 1);
}
#[test]
fn batched_fsync_waits_until_interval_elapses() {
    let temp_dir = TempDir::new().expect("temp dir");
    let mut store = BlockStore::with_fsync(
        temp_dir.path(),
        FsyncMode::Batched,
        Duration::from_millis(5),
    );
    store.create_files_if_they_do_not_exist().unwrap();
    let block = NativeBlocks::new().next();
    store
        .append_block_to_chain(block.as_ref())
        .expect("append block");
    assert!(
        store.fsync_pending_for_tests(),
        "batched fsync should leave pending work"
    );
    let wait = store.next_fsync_wait().expect("pending fsync deadline");
    assert!(
        wait <= Duration::from_millis(5),
        "expected wait under batching window"
    );
    thread::sleep(Duration::from_millis(6));
    store
        .flush_pending_fsync(false)
        .expect("flush pending fsync succeeds");
    assert!(
        !store.fsync_pending_for_tests(),
        "batched fsync should clear after flush"
    );
}
#[test]
fn fsync_on_flushes_immediately() {
    let temp_dir = TempDir::new().expect("temp dir");
    let mut store = BlockStore::with_fsync(temp_dir.path(), FsyncMode::Always, FSYNC_INTERVAL);
    store.create_files_if_they_do_not_exist().unwrap();
    let block = NativeBlocks::new().next();
    store
        .append_block_to_chain(block.as_ref())
        .expect("append block");
    assert!(
        !store.fsync_pending_for_tests(),
        "immediate fsync should clear pending flag"
    );
    assert!(
        store.next_fsync_wait().is_none(),
        "immediate fsync should not schedule a wait"
    );
}
#[test]
fn commit_marker_write_failure_rolls_back_unpublished_append() {
    let temp_dir = TempDir::new().expect("temp dir");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store =
        BlockStore::with_fsync(&blocks_dir, FsyncMode::Batched, Duration::from_millis(10));
    store.create_files_if_they_do_not_exist().unwrap();
    let block = NativeBlocks::new().next();
    store
        .append_block_to_chain(block.as_ref())
        .expect("append block");
    assert!(
        store.commit_marker_pending.is_some(),
        "expected pending commit marker before flush"
    );
    assert!(
        store.fsync_pending_for_tests(),
        "fsync should be pending before flush"
    );
    store
        .fail_next_commit_marker_write
        .store(true, Ordering::Release);
    store
        .flush_pending_fsync(true)
        .expect_err("flush should fail when commit marker temp is a directory");
    assert!(
        store.commit_marker_pending.is_none(),
        "failed marker publication must clear the pending replacement"
    );
    assert!(
        !store.fsync_pending_for_tests(),
        "rolled-back journal work must not be published by a later fsync"
    );
    assert_eq!(store.read_index_count().unwrap(), 0);
    assert_eq!(store.read_hashes_count().unwrap(), 0);
}
/// Only the marker's own barrier orders the journals before its name, so a power failure before
/// that may keep nothing, a part, an unwritten extent or all of each journal's tail, in any
/// combination, with or without the staged marker. The marked prefix survives unchanged and the
/// same block can be appended again.
#[test]
fn any_unordered_journal_tail_recovers_to_the_durable_marker() {
    let temp_dir = TempDir::new().expect("temp dir");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let open = || BlockStore::with_fsync(&blocks_dir, FsyncMode::Batched, Duration::from_secs(60));
    let mut store = open();
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    store.append_block_to_chain(&blocks.next()).unwrap();
    store.flush_pending_fsync(true).unwrap();
    let journals =
        [DATA_FILE_NAME, HASHES_FILE_NAME, INDEX_FILE_NAME].map(|name| blocks_dir.join(name));
    let read = || journals.each_ref().map(|path| fs::read(path).unwrap());
    let marker_path = store.commit_marker_path();
    let durable = read();
    let durable_marker = fs::read(&marker_path).unwrap();
    let next = blocks.next();
    store.append_block_to_chain(&next).unwrap();
    let appended = read();
    let staged_marker =
        norito::encode_canonical(&store.commit_marker_for_count(2).unwrap()).unwrap();
    drop(store);
    let kept = |journal: usize, choice: usize| {
        let (before, after) = (&durable[journal], &appended[journal]);
        assert!(after.starts_with(before) && after.len() > before.len());
        let mut bytes = after.clone();
        match choice {
            0 => bytes.truncate(before.len()),
            1 => bytes.truncate(before.len() + (after.len() - before.len()) / 2),
            2 => bytes[before.len()..].fill(0),
            _ => {}
        }
        bytes
    };
    for state in 0..64_usize {
        for (journal, path) in journals.iter().enumerate() {
            fs::write(path, kept(journal, state >> (2 * journal) & 3)).unwrap();
        }
        fs::write(&marker_path, &durable_marker).unwrap();
        if state.count_ones() % 2 == 1 {
            fs::write(marker_path.with_extension("norito.tmp"), &staged_marker).unwrap();
        }
        let mut recovered = open();
        recovered.prepare_strict_journals(true).unwrap();
        assert_eq!(read(), durable, "state {state}");
        assert_eq!(fs::read(&marker_path).unwrap(), durable_marker);
        recovered.append_block_to_chain(&next).unwrap();
        recovered.flush_pending_fsync(true).unwrap();
        assert_eq!(read(), appended, "state {state}");
        assert_eq!(fs::read(&marker_path).unwrap(), staged_marker);
    }
}
#[test]
fn commit_marker_ack_failure_with_new_readback_commits_append() {
    let temp_dir = TempDir::new().expect("temp dir");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store =
        BlockStore::with_fsync(&blocks_dir, FsyncMode::Batched, Duration::from_secs(60));
    store.create_files_if_they_do_not_exist().unwrap();
    let block = NativeBlocks::new().next();
    store
        .append_block_to_chain(block.as_ref())
        .expect("append pending block");
    store
        .fail_next_commit_marker_ack_after_persist
        .store(true, Ordering::Release);
    store
        .flush_pending_fsync(true)
        .expect("readable new marker turns acknowledgement failure into committed success");
    assert!(store.commit_marker_pending.is_none());
    assert!(!store.fsync_pending_for_tests());
    assert_eq!(store.read_durable_index_count().unwrap(), 1);
    assert_eq!(
        store
            .read_commit_marker()
            .unwrap()
            .expect("committed marker")
            .tip_hash,
        Some(block.hash())
    );
}
/// Every journal whose sync precedes the marker.
const JOURNALS: [FsyncTarget; 3] = [FsyncTarget::Data, FsyncTarget::Hashes, FsyncTarget::Index];

/// Require the refusal that poisons a node or stops an opening.
#[track_caller]
fn assert_unknown_state(result: Result<()>, context: &str) {
    assert!(
        matches!(&result, Err(Error::DaBlockRewriteCommitStateUnknown { .. })),
        "{context}: {result:?}"
    );
}

#[test]
fn failed_journal_sync_never_publishes_from_the_same_store() {
    let mut blocks = NativeBlocks::new();
    let (first, second, third) = (blocks.next(), blocks.next(), blocks.next());
    // The sync of an append, a forced flush, the flush before a rewrite of the same height, and
    // the flush that republishes the marker before pruning.
    for (target, caller) in JOURNALS
        .into_iter()
        .flat_map(|target| (0..4).map(move |caller| (target, caller)))
    {
        let context = format!("{target:?} caller {caller}");
        let temp_dir = TempDir::new().unwrap();
        let root = primary_blocks_dir(&temp_dir);
        let mode = if caller == 0 {
            FsyncMode::Always
        } else {
            FsyncMode::Batched
        };
        let mut store = BlockStore::with_fsync(&root, mode, Duration::from_secs(3600));
        store.create_files_if_they_do_not_exist().unwrap();
        store.append_block_to_chain(&first).unwrap();
        store.flush_pending_fsync(true).unwrap();
        let marker = fs::read(store.commit_marker_path()).unwrap();

        store.fail_next_journal_sync = Some(target);
        let appended = store.append_block_to_chain(&second);
        let failed = if caller == 0 {
            appended
        } else {
            appended.unwrap();
            match caller {
                1 => store.flush_pending_fsync(true),
                2 => store.append_block_batch_at(1, std::slice::from_ref(&second), 0, None),
                _ => store.prune(1),
            }
        };
        assert_unknown_state(failed, &context);
        assert!(store.fail_next_journal_sync.is_none(), "{context}");
        assert!(store.commit_marker_pending.is_none(), "{context}");
        assert!(!store.fsync_pending_for_tests(), "{context}");

        // Every later sync would report success, also for pages that the failed one lost.
        store.flush_pending_fsync(false).unwrap();
        store.flush_pending_fsync(true).unwrap();
        store
            .append_block_batch_at(1, std::slice::from_ref(&second), 0, None)
            .expect_err("a retried append is refused");
        let next = store.append_block_to_chain(&third);
        assert_unknown_state(
            next.and_then(|()| store.flush_pending_fsync(true)),
            &context,
        );
        assert_unknown_state(store.prune(1), &context);
        assert_unknown_state(store.write_commit_marker(2), &context);
        assert_unknown_state(store.prepare_strict_journals(true), &context);
        assert_eq!(
            fs::read(store.commit_marker_path()).unwrap(),
            marker,
            "{context}"
        );
        drop(store);

        // An opening that prunes the unpublished block needs the same syncs, and refuses too.
        let mut opening = BlockStore::new(&root);
        opening.fail_next_journal_sync = Some(target);
        assert_unknown_state(opening.prepare_strict_journals(true), &context);
        drop(opening);

        let mut reopened = BlockStore::with_fsync(&root, FsyncMode::Always, FSYNC_INTERVAL);
        reopened.prepare_strict_journals(true).unwrap();
        assert_eq!(reopened.commit_marker_count, 1, "{context}");
        assert_eq!(reopened.read_index_count().unwrap(), 1, "{context}");
        assert_eq!(reopened.read_block_hash(0).unwrap(), first.hash());
        reopened.append_block_to_chain(&second).unwrap();
        drop(reopened);
        let mut last = BlockStore::new(&root);
        last.prepare_strict_journals(true).unwrap();
        assert_eq!(last.commit_marker_count, 2, "{context}");
        assert_eq!(last.read_block_hash(1).unwrap(), second.hash());
    }
}

#[test]
fn failed_journal_sync_poisons_the_node_from_every_flush() {
    let block = native_storage_frames(1).pop().unwrap();
    // A block that the node stores, the periodic flush and the flush at shutdown.
    for (target, caller) in JOURNALS
        .into_iter()
        .flat_map(|target| (0..3).map(move |caller| (target, caller)))
    {
        let context = format!("{target:?} caller {caller}");
        let temp_dir = TempDir::new().unwrap();
        let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
        config.fsync_mode = FsyncMode::Batched;
        config.fsync_interval = if caller == 1 {
            Duration::from_millis(1)
        } else {
            Duration::from_secs(3600)
        };
        {
            let (kura, _) =
                test_kura_with_default_lane_markers(&config, &RuntimeLaneConfig::default());
            let marker_path = kura.block_store.lock().commit_marker_path();
            let marker = fs::read(&marker_path).unwrap();
            let shutdown = ShutdownSignal::new();
            if caller == 0 {
                kura.block_store.lock().fail_next_journal_sync = Some(target);
                assert_unknown_state(kura.store_block(block.clone()), &context);
            } else {
                let mut store = kura.block_store.lock();
                store.append_block_to_chain(block.as_ref()).unwrap();
                store.fail_next_journal_sync = Some(target);
                drop(store);
                if caller == 2 {
                    shutdown.send();
                }
                // The writer stops at its first failed flush.
                kura.receive_blocks_loop(&shutdown);
            }
            assert!(
                kura.canonical_storage_poisoned.load(Ordering::Acquire),
                "{context}"
            );
            assert!(kura.block_store.lock().fail_next_journal_sync.is_none());
            assert!(matches!(
                kura.store_block(block.clone()),
                Err(Error::CanonicalStoragePoisoned)
            ));
            // The flushes of a node that is still running, or that shuts down now.
            for force in [false, true] {
                let mut store = kura.block_store.lock();
                kura.flush_pending_fsync_with_resources(&mut store, force)
                    .unwrap();
            }
            if caller == 0 {
                shutdown.send();
                kura.receive_blocks_loop(&shutdown);
            }
            assert_eq!(fs::read(&marker_path).unwrap(), marker, "{context}");
        }
        let (reopened, count) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("a new start discards the unpublished block");
        assert_eq!(count.0, 0, "{context}");
        reopened.store_block(block.clone()).unwrap();
        assert_eq!(
            reopened.get_durable_block_hash(nonzero!(1_usize)),
            Some(block.hash()),
            "{context}"
        );
    }
}
#[test]
fn visible_marker_requires_successful_directory_sync_before_acknowledgement() {
    for failures in [1, 2] {
        let temp_dir = TempDir::new().expect("temp dir");
        let blocks_dir = primary_blocks_dir(&temp_dir);
        let mut store =
            BlockStore::with_fsync(&blocks_dir, FsyncMode::Batched, Duration::from_secs(60));
        store.create_files_if_they_do_not_exist().unwrap();
        let block = NativeBlocks::new().next();
        store.append_block_to_chain(block.as_ref()).unwrap();
        FAIL_COMMIT_MARKER_DIR_SYNCS.with(|remaining| remaining.set(failures));
        let result = store.flush_pending_fsync(true);
        assert_eq!(
            FAIL_COMMIT_MARKER_DIR_SYNCS.with(|n| n.get()),
            0,
            "a visible marker requires a second directory sync"
        );
        assert_eq!(
            store.read_commit_marker().unwrap().unwrap().tip_hash,
            Some(block.hash())
        );
        assert!(store.commit_marker_pending.is_none());
        if failures == 1 {
            result.expect("second sync confirms the visible marker");
            assert_eq!(store.commit_marker_count, 1);
        } else {
            assert!(matches!(
                result,
                Err(Error::DaBlockRewriteCommitStateUnknown { .. })
            ));
            assert_eq!(store.commit_marker_count, 0);
            drop(store);
            let mut reopened = BlockStore::new(&blocks_dir);
            FAIL_COMMIT_MARKER_DIR_SYNCS.with(|remaining| remaining.set(1));
            reopened
                .prepare_strict_journals(true)
                .expect_err("restart must confirm the visible rename before adopting the tip");
            assert_eq!(reopened.commit_marker_count, 0);
            reopened.prepare_strict_journals(true).unwrap();
            assert_eq!(reopened.commit_marker_count, 1);
        }
    }
}
#[test]
fn deterministic_commit_marker_temp_recovers_or_rolls_back_exactly() {
    let temp_dir = TempDir::new().expect("temp dir");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let block = NativeBlocks::new().next();
    store
        .append_block_to_chain(block.as_ref())
        .expect("append marker recovery block");
    store
        .flush_pending_fsync(true)
        .expect("publish stable marker");
    let marker = store
        .read_commit_marker()
        .expect("read stable marker")
        .expect("stable marker exists");
    let marker_path = store.commit_marker_path();
    let temporary_path = marker_path.with_extension("norito.tmp");
    store
        .fail_next_commit_marker_after_temp_sync
        .store(true, Ordering::Release);
    store
        .write_commit_marker_value(&marker)
        .expect_err("inject marker stop after deterministic temp sync");
    assert!(temporary_path.is_file());
    drop(store);
    let mut recovered = BlockStore::new(&blocks_dir);
    assert_eq!(
        recovered.read_commit_marker().expect("recover marker temp"),
        Some(marker.clone()),
    );
    assert!(
        temporary_path.exists(),
        "marker reads preserve unpublished bytes"
    );
    recovered.create_files_if_they_do_not_exist().unwrap();
    assert!(!temporary_path.exists());
    fs::write(&temporary_path, b"partial").expect("write partial marker temp");
    assert_eq!(
        recovered
            .read_commit_marker()
            .expect("read stable marker beside a partial temp"),
        Some(marker),
    );
    assert!(temporary_path.exists());
    recovered.create_files_if_they_do_not_exist().unwrap();
    assert!(!temporary_path.exists());
}
#[test]
fn commit_marker_rejects_oversized_deterministic_temp() {
    let temp_dir = TempDir::new().expect("temp dir");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let temporary_path = store.commit_marker_path().with_extension("norito.tmp");
    fs::write(
        &temporary_path,
        vec![0_u8; MAX_BLOCK_COMMIT_MARKER_BYTES + 1],
    )
    .expect("write oversized marker temp");
    assert!(
        matches!(store.read_commit_marker(), Err(Error::IO(_, path)) if path == temporary_path)
    );
    assert!(temporary_path.is_file());
}
#[cfg(unix)]
#[test]
fn commit_marker_rejects_symlinked_deterministic_temp() {
    use std::os::unix::fs::symlink;
    let temp_dir = TempDir::new().expect("temp dir");
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let temporary_path = store.commit_marker_path().with_extension("norito.tmp");
    let target = temp_dir.path().join("marker-temp-target");
    fs::write(&target, b"partial").expect("write marker symlink target");
    symlink(&target, &temporary_path).expect("install marker temp symlink");
    assert!(
        matches!(store.read_commit_marker(), Err(Error::IO(_, path)) if path == temporary_path)
    );
}
#[test]
fn writer_loop_records_periodic_fsync_failure_without_panic() {
    let temp_dir = TempDir::new().expect("temp dir");
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.fsync_interval = Duration::from_millis(1);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("kura init");
    let block = NativeBlocks::new().next();
    {
        let mut store = kura.block_store.lock();
        store
            .append_block_to_chain(block.as_ref())
            .expect("append block");
        assert!(
            store.fsync_pending_for_tests(),
            "batched append should leave pending fsync work"
        );
    }
    kura.block_store
        .lock()
        .fail_next_commit_marker_write
        .store(true, Ordering::Release);
    let shutdown_signal = ShutdownSignal::new();
    let writer_kura = Arc::clone(&kura);
    let writer = thread::spawn(move || {
        writer_kura.receive_blocks_loop(&shutdown_signal);
    });
    writer.join().expect("writer loop should not panic");
    let fault = kura.writer_fault.lock().clone();
    assert!(
        fault
            .as_deref()
            .is_some_and(|fault| fault.contains("periodic fsync")),
        "writer should record periodic fsync failure, got {fault:?}"
    );
    assert!(
        !kura.block_store.lock().fsync_pending_for_tests(),
        "failed writer fsync must roll back instead of publishing after the caller unwinds"
    );
}

#[test]
fn fast_init_defers_body_validation_without_rewriting_hashes() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let geometry_path = temp_dir.path().join("lane_geometry_journal.norito");
    let invalid_geometry = [0xA5; 1024];
    std::fs::write(&geometry_path, invalid_geometry).expect("forge opaque geometry journal");
    let deferred_geometry_artifacts = [
        temp_dir.path().join("lane_geometry_journal.norito.tmp"),
        temp_dir
            .path()
            .join("lane_geometry_journal.norito.restore.tmp"),
        primary_blocks_dir(&temp_dir).join(".lane-incarnation.norito.tmp"),
    ];
    for path in &deferred_geometry_artifacts {
        std::fs::write(path, b"Strict recovery required")
            .expect("forge deferred geometry artifact");
    }
    let hash_path = primary_blocks_dir(&temp_dir).join(HASHES_FILE_NAME);
    let forged =
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xAA; Hash::LENGTH]));
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&hash_path)
            .unwrap();
        // Keep the marker-bound tip intact while corrupting an interior journal identity.
        file.seek(SeekFrom::Start(SIZE_OF_BLOCK_HASH)).unwrap();
        file.write_all(forged.as_ref()).unwrap();
        file.flush().unwrap();
    }
    let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY);
    config.init_mode = InitMode::Fast;
    let (kura, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("fast init trusts the stable committed journal");
    assert_eq!(count, 3);
    assert_eq!(kura.canonical_body_bytes_read_for_test(), 0);
    assert!(matches!(
        kura.disk_usage_bytes(),
        Err(Error::EmergencyFastAuxiliaryUnavailable {
            subsystem: "disk-usage inventory"
        })
    ));
    assert_eq!(
        std::fs::read(&geometry_path).expect("reread deferred geometry journal"),
        invalid_geometry,
        "Fast startup must not decode or repair lane geometry"
    );
    for path in deferred_geometry_artifacts {
        assert_eq!(
            std::fs::read(path).expect("reread deferred geometry artifact"),
            b"Strict recovery required",
            "Fast startup must ignore auxiliary geometry recovery artifacts",
        );
    }
    {
        let data = kura.block_data.lock();
        assert!(matches!(
            &*data,
            BlockData::Deferred { len: 3, entries } if entries.is_empty()
        ));
    }
    assert_eq!(kura.get_block_hash(nonzero!(2_usize)), Some(forged));
    assert_eq!(kura.get_block_height_by_hash(forged), None);
    assert!(matches!(
        kura.get_block(
            nonzero!(2_usize),
            &crate::state::AllocationBudget::new(64 * 1024 * 1024)
        ),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(_))
    ));
    assert!(kura.canonical_storage_poisoned.load(Ordering::Acquire));
    let mut store = new_block_store(&temp_dir);
    assert_eq!(store.read_block_hashes(1, 1).unwrap(), vec![forged]);
}

#[test]
fn fast_init_keeps_history_sparse_and_rejects_canonical_mutation() {
    let temp_dir = TempDir::new().unwrap();
    populate_strict_kura_store(&temp_dir, 3);
    let mut config = kura_config_for_dir(&temp_dir, nonzero!(1_usize));
    config.init_mode = InitMode::Fast;
    let (kura, BlockCount(count)) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("open count-only Fast Kura");
    assert_eq!(count, 3);
    assert_eq!(kura.blocks_count(), 3);

    let oldest_hash = kura.get_block_hash(nonzero!(1_usize)).unwrap();
    let oldest = kura
        .get_block(
            nonzero!(1_usize),
            &crate::state::AllocationBudget::new(64 * 1024 * 1024),
        )
        .expect("completed structural storage read")
        .expect("load an old body on demand");
    assert_eq!(oldest.hash(), oldest_hash);
    assert_eq!(
        kura.get_block_height_by_hash(oldest_hash),
        None,
        "an old read must not grow the bounded Fast reverse index"
    );
    assert!(matches!(
        &*kura.block_data.lock(),
        BlockData::Deferred { len: 3, entries } if entries.is_empty()
    ));

    let tip = kura
        .get_block(
            nonzero!(3_usize),
            &crate::state::AllocationBudget::new(64 * 1024 * 1024),
        )
        .expect("completed structural storage read")
        .expect("load the retained-window tip on demand");
    assert_eq!(
        kura.get_block_height_by_hash(tip.hash()),
        Some(nonzero!(3_usize))
    );
    assert!(matches!(
        &*kura.block_data.lock(),
        BlockData::Deferred { len: 3, entries } if entries.len() <= 2
    ));
    assert!(matches!(
        kura.store_block((tip).clone()),
        Err(Error::EmergencyFastAuxiliaryUnavailable {
            subsystem: "canonical mutation"
        })
    ));
    let benchmark_block = NativeBlocks::new().next();
    assert!(matches!(
        kura.persist_block_immediate_for_bench(&benchmark_block),
        Err(Error::EmergencyFastAuxiliaryUnavailable {
            subsystem: "canonical mutation"
        })
    ));
    kura.append_pending_block_for_bench(benchmark_block);
    assert_eq!(kura.blocks_count(), 3);
    assert!(matches!(
        Kura::start(Arc::clone(&kura), ShutdownSignal::new()),
        Err(Error::EmergencyFastAuxiliaryUnavailable {
            subsystem: "canonical mutation"
        })
    ));
    assert!(
        kura.block_notify_rx.lock().is_some(),
        "Fast rejection must not consume or start the writer"
    );

    let pipeline_sidecar = PipelineRecoverySidecar::new(
        3,
        tip.hash(),
        PipelineDagSnapshot {
            fingerprint: [0; 32],
            key_count: 0,
        },
        Vec::new(),
    );
    kura.write_pipeline_metadata(&pipeline_sidecar);
    let pipeline_dir = primary_blocks_dir(&temp_dir).join(PIPELINE_DIR_NAME);
    assert!(!pipeline_dir.join(PIPELINE_SIDECARS_DATA_FILE).exists());
    assert!(!pipeline_dir.join(PIPELINE_SIDECARS_INDEX_FILE).exists());
    assert_eq!(
        kura.enqueue_pipeline_metadata(pipeline_sidecar),
        PipelineSidecarEnqueueResult::RejectedEmergencyFast
    );
    assert_eq!(
        kura.enqueue_fastpq_proof_snapshot(sample_fastpq_snapshot(3, tip.hash(), 8)),
        FastpqProofEnqueueResult::RejectedEmergencyFast
    );
    assert!(kura.pipeline_sidecar_queue.lock().is_empty());
    assert!(kura.fastpq_proof_queue.lock().is_empty());
    assert_eq!(
        kura.flush_pipeline_sidecars(&mut kura.sidecar_lock.defer_notifications()),
        0
    );
}
#[test]
fn fresh_commit_marker_reuses_its_synced_temporary_and_a_retry_resyncs() {
    let file_syncs = || COMMIT_MARKER_FILE_SYNCS.with(std::cell::Cell::get);
    let stage_syncs = || COMMIT_MARKER_STAGE_SYNCS.with(std::cell::Cell::get);
    let temp_dir = TempDir::new().unwrap();
    let blocks_dir = primary_blocks_dir(&temp_dir);
    let mut store = BlockStore::new(&blocks_dir);
    store.create_files_if_they_do_not_exist().unwrap();
    let mut blocks = NativeBlocks::new();
    store.append_block_to_chain(&blocks.next()).unwrap();
    store.append_block_to_chain(&blocks.next()).unwrap();
    // The temporary this writer created and synced is the published object: on Unix the
    // second file barrier is redundant; the directory barrier and readback still run.
    let (before, staged) = (file_syncs(), stage_syncs());
    store.write_commit_marker(1).unwrap();
    assert_eq!(file_syncs() - before, usize::from(!cfg!(unix)));
    assert_eq!(stage_syncs(), staged);
    assert_eq!(
        store.read_commit_marker().unwrap().expect("marker").count,
        1
    );
    // A temporary left by an earlier attempt has unknown durability, and only its sync puts
    // the block files on the device before its name: it is synced durably before the rename,
    // and the published file again after it.
    let marker = store.commit_marker_for_count(2).unwrap();
    let temporary = store.commit_marker_path().with_extension("norito.tmp");
    fs::write(&temporary, norito::encode_canonical(&marker).unwrap()).unwrap();
    let (before, staged) = (file_syncs(), stage_syncs());
    store.write_commit_marker_value(&marker).unwrap();
    assert_eq!(file_syncs() - before, 1);
    assert_eq!(stage_syncs() - staged, 1);
    assert_eq!(store.read_commit_marker().unwrap(), Some(marker.clone()));
    assert!(!temporary.exists());
    // Confirming a visible marker (the restart path) always repeats the file barrier.
    let before = file_syncs();
    store.confirm_commit_marker(&marker).unwrap();
    assert_eq!(file_syncs() - before, 1);
    // A failed directory barrier on the fresh path still refuses, as before.
    FAIL_COMMIT_MARKER_DIR_SYNCS.with(|remaining| remaining.set(1));
    assert!(store.write_commit_marker(1).is_err());
    FAIL_COMMIT_MARKER_DIR_SYNCS.with(|remaining| remaining.set(0));
}

impl Kura {
    /// Exercise the same proposal through each journal and marker refusal.
    /// Read-only handles allow the real writer to finish the preceding writes.
    pub(crate) fn check_funded_append_refusals(
        &self,
        mut attempt: impl FnMut() -> crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
    ) {
        use crate::execution_attempt::ExecutionAttemptError;
        for name in [DATA_FILE_NAME, HASHES_FILE_NAME, INDEX_FILE_NAME] {
            let path = {
                let mut store = self.block_store.lock();
                let path = store.path_to_blockchain.join(name);
                let reader = FileWrap::open_read_only(path.clone()).unwrap();
                match name {
                    DATA_FILE_NAME => store.data_file = Some(reader),
                    HASHES_FILE_NAME => store.hashes_file = Some(reader),
                    INDEX_FILE_NAME => store.index_file = Some(reader),
                    _ => unreachable!(),
                }
                path
            };
            let ExecutionAttemptError::Rejected(error) = attempt() else {
                panic!("expected the original {name} write refusal")
            };
            assert!(
                matches!(error.get_ref().and_then(|cause| cause.downcast_ref::<Error>()),
                    Some(Error::IO(_, failed)) if *failed == path),
                "unexpected failure at {name}: {error:?}"
            );
            let mut store = self.block_store.lock();
            store.drop_cached_handles();
            assert_eq!(store.read_commit_marker().unwrap().unwrap().count, 1);
        }
        for after_sync in [false, true] {
            {
                let store = self.block_store.lock();
                let refusal = if after_sync {
                    &store.fail_next_commit_marker_after_temp_sync
                } else {
                    &store.fail_next_commit_marker_write
                };
                refusal.store(true, Ordering::Release);
            }
            assert!(matches!(attempt(), ExecutionAttemptError::Rejected(_)));
            let mut store = self.block_store.lock();
            assert!(!store.fail_next_commit_marker_write.load(Ordering::Acquire));
            assert!(
                !store
                    .fail_next_commit_marker_after_temp_sync
                    .load(Ordering::Acquire)
            );
            assert_eq!(store.read_commit_marker().unwrap().unwrap().count, 1);
            assert_eq!(store.read_index_count().unwrap(), 1);
            assert_eq!(store.read_hashes_count().unwrap(), 1);
        }
    }
}

impl BlockStore {
    /// Reopen the possible disk images of a signed H2 append, including torn journal
    /// writes. Both images come from the real writer. The stable marker alone chooses
    /// the execution to recover, even if all other bytes reached disk before a crash.
    pub(crate) fn check_canonical_append_crash_cuts(
        genesis: &iroha_data_model::block::SignedBlock,
        successor: &iroha_data_model::block::SignedBlock,
    ) {
        assert_eq!(genesis.header().height().get(), 1);
        assert_eq!(successor.header().height().get(), 2);
        assert_eq!(successor.header().prev_block_hash(), Some(genesis.hash()));
        let source = TempDir::new().unwrap();
        let root = primary_blocks_dir(&source);
        let mut writer = Self::with_fsync(&root, FsyncMode::Always, FSYNC_INTERVAL);
        writer.create_files_if_they_do_not_exist().unwrap();
        let files = [
            DATA_FILE_NAME,
            HASHES_FILE_NAME,
            INDEX_FILE_NAME,
            COUNT_FILE_NAME,
        ];
        let image = || files.map(|name| fs::read(root.join(name)).unwrap());
        writer.append_block_to_chain(genesis).unwrap();
        let before = image();
        writer.append_block_to_chain(successor).unwrap();
        let after = image();
        drop(writer);

        // A crash may leave any journal unflushed. Cover each independently, with a
        // partial write between the two complete lengths, then the marker temp/rename.
        for (data, hashes, index, temporary, renamed) in [
            (0, 0, 0, 0, false),
            (1, 0, 0, 0, false),
            (2, 0, 0, 0, false),
            (2, 1, 0, 0, false),
            (2, 2, 0, 0, false),
            (2, 2, 1, 0, false),
            (0, 2, 2, 0, false),
            (1, 2, 2, 0, false),
            (2, 0, 2, 0, false),
            (2, 1, 2, 0, false),
            (2, 2, 2, 0, false),
            (2, 2, 2, 1, false),
            (2, 2, 2, 2, false),
            (2, 2, 2, 0, true),
        ] {
            let disk = TempDir::new().unwrap();
            let directory = primary_blocks_dir(&disk);
            fs::create_dir_all(&directory).unwrap();
            for (slot, stage) in [data, hashes, index].into_iter().enumerate() {
                assert!(after[slot].starts_with(&before[slot]));
                let end = before[slot].len() + (after[slot].len() - before[slot].len()) * stage / 2;
                fs::write(directory.join(files[slot]), &after[slot][..end]).unwrap();
            }
            let marker = directory.join(COUNT_FILE_NAME);
            fs::write(&marker, if renamed { &after[3] } else { &before[3] }).unwrap();
            let temp = marker.with_extension("norito.tmp");
            if temporary > 0 {
                fs::write(&temp, &after[3][..after[3].len() * temporary / 2]).unwrap();
            }

            let mut recovered = Self::with_fsync(&directory, FsyncMode::Always, FSYNC_INTERVAL);
            recovered.prepare_strict_journals(true).unwrap();
            assert_eq!(recovered.commit_marker_count, if renamed { 2 } else { 1 });
            assert!(!temp.exists());
            let selected = if renamed { &after } else { &before };
            for (name, expected) in files.iter().zip(selected) {
                assert_eq!(&fs::read(directory.join(name)).unwrap(), expected, "{name}");
            }
            if !renamed {
                recovered.append_block_to_chain(successor).unwrap();
            }
            drop(recovered);
            let mut reopened = Self::new(&directory);
            reopened.prepare_strict_journals(true).unwrap();
            assert_eq!(reopened.read_durable_index_count().unwrap(), 2);
            assert_eq!(reopened.read_block_hash(1).unwrap(), successor.hash());
            for (name, expected) in files.iter().zip(&after) {
                assert_eq!(&fs::read(directory.join(name)).unwrap(), expected, "{name}");
            }
        }
    }
}
