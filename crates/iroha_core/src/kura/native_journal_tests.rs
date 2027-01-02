//! Native journal corruption cannot be treated as permission to rewrite committed history.
use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};

fn journal_image(store: &BlockStore) -> Vec<Vec<u8>> {
    [
        DATA_FILE_NAME,
        INDEX_FILE_NAME,
        HASHES_FILE_NAME,
        COUNT_FILE_NAME,
    ]
    .map(|name| std::fs::read(store.path_to_blockchain.join(name)).unwrap())
    .to_vec()
}

const JOURNAL_NAMES: [&str; 4] = [
    DATA_FILE_NAME,
    INDEX_FILE_NAME,
    HASHES_FILE_NAME,
    COUNT_FILE_NAME,
];

fn journal_directory_fixture() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("canonical");
    std::fs::create_dir(&directory).unwrap();
    for name in JOURNAL_NAMES {
        std::fs::write(directory.join(name), name.as_bytes()).unwrap();
    }
    (root, directory)
}

#[test]
fn canonical_sidecar_directory_binds_the_direct_store_root() {
    let (_root, directory) = journal_directory_fixture();
    let (path, metadata) = Kura::canonical_sidecar_directory_for(&directory, &directory)
        .unwrap()
        .unwrap();
    assert_eq!(path, directory.canonicalize().unwrap());
    assert!(Kura::sidecar_directory_binding_unchanged(
        &metadata,
        &secure_file_metadata::from_path(&directory).unwrap(),
    ));
    #[cfg(unix)]
    {
        let alias = directory.with_file_name("alias");
        std::os::unix::fs::symlink(&directory, &alias).unwrap();
        assert!(
            matches!(Kura::canonical_sidecar_directory_for(&alias, &alias),
            Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData)
        );
    }
}

#[test]
fn sidecar_paths_are_canonical_without_resolving_each_of_them() {
    let (root, directory) = journal_directory_fixture();
    let nested = directory.join("lane").join("segment");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join(DATA_FILE_NAME), b"nested").unwrap();
    for directory in [&directory, &nested] {
        let (path, _) = Kura::canonical_sidecar_directory_for(root.path(), directory)
            .unwrap()
            .unwrap();
        assert_eq!(path, directory.canonicalize().unwrap());
        let leaf = directory.join(DATA_FILE_NAME);
        let metadata = Kura::regular_sidecar_metadata_for(root.path(), &leaf, directory)
            .unwrap()
            .unwrap();
        assert_eq!(metadata.canonical_path, leaf.canonicalize().unwrap());
    }
    let parent = directory.join("lane").join("..");
    assert!(matches!(
        Kura::canonical_sidecar_directory_for(root.path(), &parent),
        Err(Error::IO(error, path)) if error.kind() == ErrorKind::InvalidData && path == parent
    ));
}

#[cfg(unix)]
#[test]
fn sidecar_checks_refuse_a_symlinked_ancestor_and_a_directory_replaced_under_its_leaf() {
    let (root, directory) = journal_directory_fixture();
    let leaf = directory.join(DATA_FILE_NAME);
    let (canonical, original) = Kura::canonical_sidecar_directory_for(root.path(), &directory)
        .unwrap()
        .unwrap();
    let in_original =
        || Kura::regular_sidecar_metadata_in_directory(&leaf, Some((&canonical, &original)));
    assert!(in_original().unwrap().is_some());

    let moved = root.path().join("moved");
    std::fs::rename(&directory, &moved).unwrap();
    // The same directory through a link, then another directory with the same leaf.
    std::os::unix::fs::symlink(&moved, &directory).unwrap();
    assert!(matches!(
        in_original(),
        Err(Error::IO(error, path)) if error.kind() == ErrorKind::InvalidData && path == leaf
    ));
    std::fs::create_dir(moved.join("lane")).unwrap();
    let nested = directory.join("lane");
    assert!(matches!(
        Kura::canonical_sidecar_directory_for(root.path(), &nested),
        Err(Error::IO(error, path)) if error.kind() == ErrorKind::InvalidData && path == nested
    ));
    std::fs::remove_file(&directory).unwrap();
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(&leaf, DATA_FILE_NAME.as_bytes()).unwrap();
    assert!(matches!(
        in_original(),
        Err(Error::IO(error, path)) if error.kind() == ErrorKind::InvalidData && path == leaf
    ));
}

#[test]
fn inline_da_cleanup_does_not_create_cache_and_removes_only_the_requested_height() {
    let (_root, directory) = journal_directory_fixture();
    let store = BlockStore::new(&directory);
    let original = journal_image(&store);
    store.remove_da_block_file(2).unwrap();
    assert!(!store.da_blocks_dir.try_exists().unwrap());

    store.write_da_block_bytes(1, b"retained").unwrap();
    store.remove_da_block_file(2).unwrap();
    store.write_da_block_bytes(2, b"stale").unwrap();
    store.remove_da_block_file(2).unwrap();
    assert!(!store.da_block_path(2).try_exists().unwrap());
    store.remove_da_block_file(2).unwrap();
    assert_eq!(std::fs::read(store.da_block_path(1)).unwrap(), b"retained");
    assert_eq!(journal_image(&store), original);
}

#[test]
fn inline_da_cleanup_refuses_missing_root_and_invalid_cache_entries() {
    let (_root, directory) = journal_directory_fixture();
    let missing = directory.join("missing");
    assert!(matches!(
        BlockStore::new(&missing).remove_da_block_file(2),
        Err(Error::IO(error, path)) if error.kind() == ErrorKind::NotFound && path == missing
    ));
    let store = BlockStore::new(&directory);
    std::fs::write(&store.da_blocks_dir, b"not a directory").unwrap();
    assert!(matches!(
        store.remove_da_block_file(2),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
    std::fs::remove_file(&store.da_blocks_dir).unwrap();
    let target = store.da_block_path(2);
    std::fs::create_dir_all(&target).unwrap();
    assert!(matches!(
        store.remove_da_block_file(2),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
    assert!(target.is_dir());
}

#[cfg(unix)]
#[test]
fn inline_da_cleanup_refuses_root_and_cache_symlinks_even_for_absent_entries() {
    let (root, directory) = journal_directory_fixture();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&directory, &alias).unwrap();
    assert!(matches!(
        BlockStore::new(alias).remove_da_block_file(2),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
    let store = BlockStore::new(&directory);
    let other = root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(&other, &store.da_blocks_dir).unwrap();
    assert!(matches!(
        store.remove_da_block_file(2),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
}

#[test]
fn canonical_journal_snapshot_shares_directory_resolution_and_matches_individual_leaves() {
    let (root, directory) = journal_directory_fixture();
    SIDECAR_DIRECTORY_CANONICALIZATIONS.with(|probe| probe.set(Some(0)));
    let result = Kura::canonical_block_store_metadata_with_observer(root.path(), &directory, || {});
    assert_eq!(
        SIDECAR_DIRECTORY_CANONICALIZATIONS.with(|probe| probe.take()),
        Some(2)
    );
    let journals = result.unwrap();
    for (name, actual) in JOURNAL_NAMES.into_iter().zip([
        &journals.data,
        &journals.index,
        &journals.hashes,
        &journals.commit_marker,
    ]) {
        let individual =
            Kura::regular_sidecar_metadata_for(root.path(), &directory.join(name), &directory)
                .unwrap()
                .unwrap();
        assert!(Kura::stable_sidecar_metadata_unchanged(actual, &individual));
    }
}

#[test]
fn canonical_journal_snapshot_accepts_sibling_publication_and_rejects_a_replaced_directory() {
    let (root, directory) = journal_directory_fixture();
    Kura::canonical_block_store_metadata_with_observer(root.path(), &directory, || {
        std::fs::write(directory.join("other-publication"), b"sibling").unwrap();
    })
    .unwrap();
    let replaced =
        Kura::canonical_block_store_metadata_with_observer(root.path(), &directory, || {
            std::fs::rename(&directory, root.path().join("original")).unwrap();
            std::fs::create_dir(&directory).unwrap();
            for name in JOURNAL_NAMES {
                std::fs::write(directory.join(name), name.as_bytes()).unwrap();
            }
        });
    assert!(
        matches!(replaced, Err(Error::IO(error, path)) if error.kind() == ErrorKind::InvalidData && path == directory)
    );
}

#[test]
fn canonical_journal_snapshot_rejects_missing_and_multiply_linked_markers() {
    let (root, directory) = journal_directory_fixture();
    let marker = directory.join(COUNT_FILE_NAME);
    let original = directory.join("original-marker");
    std::fs::rename(&marker, &original).unwrap();
    let snapshot =
        || Kura::canonical_block_store_metadata_with_observer(root.path(), &directory, || {});
    assert!(
        matches!(snapshot(), Err(Error::IO(error, path)) if error.kind() == ErrorKind::NotFound && path == marker)
    );
    std::fs::hard_link(&original, &marker).unwrap();
    assert!(
        matches!(snapshot(), Err(Error::IO(error, path)) if error.kind() == ErrorKind::InvalidData && path == marker)
    );
}

#[test]
fn strict_native_journal_audit_preserves_valid_original_bytes() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    // Resolve certified receipts before holding the storage mutex; the receipt
    // reader acquires that same original journal owner.
    let expected = vec![
        chain.committed(1).block_hash(),
        chain.committed(2).block_hash(),
    ];
    let mut store = chain.kura().block_store.lock();
    let original = journal_image(&store);
    let validated = Kura::init_canonical_chain(&mut store, 2).unwrap();
    assert_eq!(validated.hashes, expected);
    assert!(validated.transaction_entrypoint_index.complete);
    assert_eq!(
        validated.transaction_entrypoint_index.indexed_heights.len(),
        2
    );
    assert!(
        validated
            .transaction_entrypoint_index
            .incomplete_heights
            .is_empty()
    );
    Kura::validate_committed_block_prefix(&mut store, &expected, None).unwrap();
    assert_eq!(journal_image(&store), original);
}

#[test]
fn strict_native_journal_audit_keeps_missing_original_index_incomplete() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let missing = NonZeroUsize::MIN;
    let mut store = chain.kura().block_store.lock();
    // A valid evicted slot retains its original nonzero length. A zero-length
    // corruption is rejected before the missing-availability branch is reached.
    let slot = store.read_block_index(0).unwrap();
    assert!(slot.length > 0);
    assert!(store.read_optional_da_cache(1).unwrap().is_none());
    store
        .write_block_index(0, EVICTED_BLOCK_START, slot.length)
        .unwrap();
    let original = journal_image(&store);
    let validated = Kura::init_canonical_chain(&mut store, 2).unwrap();
    let index = validated.transaction_entrypoint_index;
    assert!(
        !index.complete,
        "absence cannot authorize an empty signal page"
    );
    assert!(index.incomplete_heights.contains(&missing));
    assert!(!index.indexed_heights.contains(&missing));
    assert!(
        index
            .indexed_heights
            .contains(&NonZeroUsize::new(2).unwrap())
    );
    assert_eq!(journal_image(&store), original);
}

#[test]
fn strict_native_journal_audit_rejects_corrupt_occupied_frame_without_mutation() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let mut store = chain.kura().block_store.lock();
    let slot = store.read_block_index(1).unwrap();
    let mut bytes = vec![0; usize::try_from(slot.length).unwrap()];
    store.read_block_data(slot.start, &mut bytes).unwrap();
    bytes[0] ^= 1;
    store.write_block_data(slot.start, &bytes).unwrap();
    let corrupted = journal_image(&store);
    assert!(Kura::init_canonical_chain(&mut store, 2).is_err());
    assert_eq!(
        journal_image(&store),
        corrupted,
        "audit neither truncates nor repairs occupied evidence"
    );
    assert_eq!(store.read_exact_durable_index_count().unwrap(), 2);
}

#[test]
fn recovery_scan_finds_the_maximum_retained_end_across_index_windows() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = Kura::canonical_storage_path(directory.path());
    let mut store = BlockStore::new(&canonical);
    store.create_files_if_they_do_not_exist().unwrap();
    let window = journal_scan::BATCH_BYTES / BlockIndex::SIZE_USIZE;
    let mut slots = vec![
        BlockIndex {
            start: 100,
            length: 5
        };
        window + 2
    ];
    slots[window - 1] = BlockIndex {
        start: 200,
        length: 10,
    };
    slots[window] = BlockIndex {
        start: EVICTED_BLOCK_START,
        length: 70,
    };
    slots[window + 1] = BlockIndex {
        start: u64::MAX - 8,
        length: 16,
    };
    let wire: Vec<_> = slots.into_iter().flat_map(BlockIndex::encode).collect();
    std::fs::write(canonical.join(INDEX_FILE_NAME), wire).unwrap();

    assert_eq!(store.data_end_for_index_prefix(0).unwrap(), 0);
    assert_eq!(
        store.data_end_for_index_prefix(window as u64 - 1).unwrap(),
        105
    );
    assert_eq!(
        store.data_end_for_index_prefix(window as u64 + 1).unwrap(),
        210
    );
    assert!(matches!(
        store.data_end_for_index_prefix(window as u64 + 2),
        Err(Error::CorruptedBlockRange {
            length: 16,
            data_len: 0,
            ..
        })
    ));
}

#[test]
fn strict_open_rejects_an_interior_corruption_before_trimming_any_suffix() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let mut store = chain.kura().block_store.lock();
    let slot = store.read_block_index(0).unwrap();
    let mut first = [0];
    store.read_block_data(slot.start, &mut first).unwrap();
    first[0] ^= 1;
    store.write_block_data(slot.start, &first).unwrap();

    // Both the clean-length path and the recovery path must inspect genesis,
    // even though the tip frame and its published hash remain intact.
    for trailing_bytes in [false, true] {
        if trailing_bytes {
            let end = store.data_file_len().unwrap();
            store.write_block_data(end, b"unpublished").unwrap();
        }
        let original = journal_image(&store);
        let mut reopened = BlockStore::new(&store.path_to_blockchain);
        let result = reopened
            .prepare_strict_journals(true)
            .and_then(|()| Kura::init(&mut reopened, InitMode::Strict));
        assert!(result.is_err());
        assert_eq!(journal_image(&store), original);
    }
}

#[test]
fn strict_native_journal_audit_rejects_hash_mismatch_without_rewriting_hashes() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let mut store = chain.kura().block_store.lock();
    let mut expected = store.read_block_hashes(0, 2).unwrap();
    expected[1] = expected[0];
    let original = journal_image(&store);
    assert!(matches!(
        Kura::validate_committed_block_prefix(&mut store, &expected, None),
        Err(Error::CanonicalBlockWireMismatch { height: 2 })
    ));
    assert_eq!(journal_image(&store), original);
}

#[test]
fn native_capacity_refusal_preserves_original_journals_and_da_custody() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let block = chain.committed(1).block().clone();
    let mut kura = Kura::blank_kura_for_testing();
    Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = 1;
    let before = journal_image(&kura.block_store.lock());
    let da = kura.block_store.lock().da_blocks_dir.clone();
    std::fs::create_dir_all(&da).unwrap();
    let custody = da.join("capacity-custody.bin");
    let bytes = block.encode_wire().unwrap();
    std::fs::write(&custody, &bytes).unwrap();
    assert!(matches!(
        kura.store_block(block),
        Err(Error::StorageBudgetExceeded { .. })
    ));
    assert_eq!(journal_image(&kura.block_store.lock()), before);
    assert_eq!(std::fs::read(custody).unwrap(), bytes);
    assert_eq!(kura.block_data.lock().len(), 0);
}

#[test]
fn native_pending_capacity_counts_each_original_wire_with_its_index_and_hash() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = Kura::blank_kura_for_testing();
    let first = chain.committed(1).block().clone();
    let second = chain.committed(2).block().clone();
    let expected = Kura::block_required_bytes(&first, None).unwrap()
        + Kura::block_required_bytes(&second, None).unwrap();
    {
        let mut pending = kura.block_data.lock();
        pending.push((first.hash(), Some(first)));
        pending.push((second.hash(), Some(second)));
    }
    assert_eq!(kura.pending_block_bytes_raw(0).unwrap(), expected);
    assert_eq!(kura.pending_block_bytes_raw(2).unwrap(), 0);
}

#[test]
fn native_canonical_recovery_preserves_committed_bodies_without_an_eviction_owner() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let before = journal_image(&kura.block_store.lock());
    let _prune = kura.prune_lock.lock();
    let _canonical = kura.canonical_chain_lock.lock();
    kura.resolve_canonical_storage_before_mutation().unwrap();
    assert_eq!(journal_image(&kura.block_store.lock()), before);
    assert_eq!(kura.exact_durable_blocks_count().unwrap(), 2);
}

#[test]
fn native_canonical_recovery_cannot_reopen_poisoned_storage() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let kura = chain.kura();
    let before = journal_image(&kura.block_store.lock());
    kura.poison_canonical_storage("native recovery test", &Error::CanonicalStoragePoisoned);
    let _prune = kura.prune_lock.lock();
    let _canonical = kura.canonical_chain_lock.lock();
    assert!(matches!(
        kura.resolve_canonical_storage_before_mutation(),
        Err(Error::CanonicalStoragePoisoned)
    ));
    assert_eq!(journal_image(&kura.block_store.lock()), before);
}

#[test]
fn native_rewrite_image_requires_the_complete_original_frame() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let block = chain.committed(1);
    let body = block.block().encode_wire().unwrap();
    let store = BlockStore::new(Path::new(""));
    let mut image = DaBlockRewriteImageV1 {
        height: 1,
        block_hash: block.block_hash(),
        index_start: EVICTED_BLOCK_START,
        index_length: body.len() as u64,
        body,
    };
    store.validate_da_block_rewrite_image(&image).unwrap();
    image.body.clear();
    assert!(store.validate_da_block_rewrite_image(&image).is_err());
    image.index_length = 0;
    assert!(
        store.validate_da_block_rewrite_image(&image).is_err(),
        "an empty evicted frame cannot recreate retired snapshot authority"
    );
}

#[cfg(windows)]
#[test]
fn native_commit_marker_sync_preserves_create_and_replace_readback() {
    let temporary = tempfile::tempdir().expect("create commit-marker fixture");
    let root = std::fs::canonicalize(temporary.path()).expect("canonicalize marker fixture");
    let mut store = BlockStore::new(&root);
    store
        .create_files_if_they_do_not_exist()
        .expect("initialize and sync the published empty marker");
    let marker = BlockStoreCommitMarker::new(0, None);
    let expected = norito::encode_canonical(&marker).unwrap();
    let marker_path = store.commit_marker_path();
    let temporary_path = marker_path.with_extension("norito.tmp");
    assert_eq!(std::fs::read(&marker_path).unwrap(), expected);
    assert_eq!(store.read_commit_marker().unwrap(), Some(marker.clone()));
    assert!(!temporary_path.exists());

    // The same ordinary read-only access used by the old reopen cannot flush on Windows.
    let read_only = std::fs::File::open(&marker_path).unwrap();
    let error = read_only
        .sync_all()
        .expect_err("a read-only marker handle cannot call FlushFileBuffers");
    assert_eq!(error.raw_os_error(), Some(5));
    drop(read_only);

    store
        .write_commit_marker_value(&marker)
        .expect("replace and sync an existing published marker");
    assert_eq!(std::fs::read(&marker_path).unwrap(), expected);
    assert_eq!(store.read_commit_marker().unwrap(), Some(marker));
    assert!(!temporary_path.exists());
    assert_eq!(store.read_exact_durable_index_count().unwrap(), 0);
}

#[test]
fn canonical_summary_source_token_tracks_exact_journals_and_refuses_poison() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let height = std::num::NonZeroUsize::MIN;
    let first = chain
        .state()
        .canonical_history_summary_source_token(height)
        .unwrap()
        .unwrap();
    assert_eq!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        Some(first)
    );
    chain.commit(Vec::new());
    let appended = chain
        .state()
        .canonical_history_summary_source_token(height)
        .unwrap()
        .unwrap();
    assert_ne!(
        first, appended,
        "an append invalidates the exact journal image"
    );
    let kura = chain.kura();
    kura.poison_canonical_storage("summary test", &Error::CanonicalStoragePoisoned);
    assert!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .is_err()
    );
}

#[test]
fn canonical_summary_source_token_rejects_missing_and_replaced_journals() {
    for (name, replace) in [DATA_FILE_NAME, INDEX_FILE_NAME, HASHES_FILE_NAME]
        .into_iter()
        .flat_map(|name| [false, true].map(|replace| (name, replace)))
    {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let height = std::num::NonZeroUsize::MIN;
        assert!(
            chain
                .state()
                .canonical_history_summary_source_token(height)
                .unwrap()
                .is_some()
        );
        let path = chain
            .kura()
            .block_store
            .lock()
            .path_to_blockchain
            .join(name);
        let bytes = std::fs::read(&path).unwrap();
        let original = path.with_extension("original-summary-test");
        std::fs::rename(&path, &original).unwrap();
        if replace {
            std::fs::write(&path, &bytes).unwrap();
        }
        assert_eq!(
            chain
                .state()
                .canonical_history_summary_source_token(height)
                .unwrap(),
            None,
            "same bytes in another journal object do not retain summary authority"
        );
    }
}

#[test]
fn canonical_summary_source_token_invalidates_mutated_and_unavailable_bodies() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let height = std::num::NonZeroUsize::MIN;
    let first = chain
        .state()
        .canonical_history_summary_source_token(height)
        .unwrap()
        .unwrap();
    let kura = chain.kura();
    let wire = kura.canonical_block_wire_bytes_for_testing(height).unwrap();
    kura.overwrite_native_frame_bytes_for_test(height, 0, &[wire[0] ^ 1]);
    assert_ne!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        Some(first)
    );
    // The unavailable-slot helper publishes a commit marker and validates its
    // journal. Exercise absence on a separate intact source, not the malformed
    // frame above, whose rejection must remain authoritative.
    let unavailable = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    unavailable
        .kura()
        .corrupt_canonical_body_for_testing(height)
        .unwrap();
    assert_eq!(
        unavailable
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        None
    );
}

#[test]
fn canonical_summary_source_token_refuses_recovery_and_evicted_sidecar_reuse() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let height = std::num::NonZeroUsize::MIN;
    let kura = chain.kura();
    assert!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap()
            .is_some()
    );
    kura.prune_recovery_required.store(true, Ordering::Release);
    assert!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .is_err()
    );
    kura.prune_recovery_required.store(false, Ordering::Release);
    kura.evict_native_frame_for_test(height);
    assert_eq!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        None
    );
    let path = kura.block_store.lock().da_block_path(1);
    std::fs::remove_file(path).unwrap();
    assert_eq!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        None
    );
}

#[test]
fn canonical_summary_read_retains_required_target_budget_provenance() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let owner = crate::state::CanonicalHistoryReadBudget::new(
        iroha_allocation::AllocationBudget::new(1),
        norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
            1_000_000, 1_000_000, 1_000_000, 1_000_000, 64,
        )),
    );
    let error = chain
        .state()
        .read_canonical_history_block(std::num::NonZeroUsize::MIN, &owner)
        .unwrap_err();
    let crate::execution_attempt::ExecutionAttemptError::Deferred(deferred) = error else {
        panic!("required target must retain the original physical refusal")
    };
    assert_eq!(
        deferred.phase(),
        Some(crate::execution_attempt::ExecutionPhase::HistoryTarget)
    );
    assert!(matches!(
        deferred.allocation_refusal(),
        Some(iroha_allocation::AllocationRefusal::ExceedsLimit { .. })
    ));
}

#[test]
fn canonical_summary_read_preserves_exhausted_decoder_without_runtime_projection_panic() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let height = std::num::NonZeroUsize::new(2).unwrap();
    let expected = chain.committed(2).block_hash();
    let frames = iroha_allocation::AllocationBudget::new(8 * 1024 * 1024);
    let exhausted = crate::state::CanonicalHistoryReadBudget::new(
        frames.clone(),
        norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
            1_000_000, 1_000_000, 1_000_000, 0, 64,
        )),
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        chain
            .state()
            .read_canonical_history_block(height, &exhausted)
    }))
    .expect("request exhaustion must not invalidate or panic in the runtime projection");
    let crate::execution_attempt::ExecutionAttemptError::Deferred(deferred) = result.unwrap_err()
    else {
        panic!("the original decoder refusal must remain retryable")
    };
    assert_eq!(
        deferred.phase(),
        Some(crate::execution_attempt::ExecutionPhase::HistoryTarget)
    );
    assert!(deferred.decode_refusal().is_some());

    let admitted = crate::state::CanonicalHistoryReadBudget::new(
        frames,
        norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
            1_000_000, 1_000_000, 8_000_000, 8_000_000, 64,
        )),
    );
    assert_eq!(
        chain
            .state()
            .read_canonical_history_block(height, &admitted)
            .unwrap()
            .hash(),
        expected
    );
}

#[test]
fn canonical_summary_read_does_not_acquire_unrelated_world_publication() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let height = std::num::NonZeroUsize::new(2).unwrap();
    let expected = chain.committed(2).block_hash();
    let owner = crate::state::CanonicalHistoryReadBudget::new(
        iroha_allocation::AllocationBudget::new(8 * 1024 * 1024),
        norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
            1_000_000, 1_000_000, 8_000_000, 8_000_000, 64,
        )),
    );
    // No history is changed under this genuine publication fence. Release the
    // fence even on regression, so an accidental World view fails instead of
    // leaving the test's reader spinning forever.
    let state = chain.state();
    let completed = std::thread::scope(|scope| {
        state.with_held_view_publication_for_reader_test(|_| {
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            scope.spawn(move || {
                let _ = sender.send(state.read_canonical_history_block(height, &owner));
            });
            receiver.recv_timeout(crate::unit_test_support::HANG_LIMIT)
        })
    });
    let block = completed
        .expect("a block read does not wait for unrelated World publication")
        .unwrap();
    assert_eq!(block.hash(), expected);
}
