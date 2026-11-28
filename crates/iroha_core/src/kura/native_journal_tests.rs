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
    let expected =
        Kura::block_required_bytes(&first).unwrap() + Kura::block_required_bytes(&second).unwrap();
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
    for _ in 0..3 {
        chain.commit(Vec::new());
        assert_eq!(
            chain
                .state()
                .canonical_history_summary_source_token(height)
                .unwrap(),
            Some(first),
            "the store's own tail appends keep earlier heights' sources"
        );
    }
    let newest = std::num::NonZeroUsize::new(chain.state().committed_height()).unwrap();
    let newest_token = chain
        .state()
        .canonical_history_summary_source_token(newest)
        .unwrap()
        .unwrap();
    assert_ne!(newest_token, first, "every height has its own source");
    chain.commit(Vec::new());
    assert_eq!(
        chain
            .state()
            .canonical_history_summary_source_token(newest)
            .unwrap(),
        Some(newest_token)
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

/// Rewrite one byte of a canonical journal in place with its current value, outside the
/// block store, so only the file's metadata records the write.
fn rewrite_journal_byte_outside_the_store(kura: &Kura, name: &str, offset: u64) {
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
    let path = kura.block_store.lock().path_to_blockchain.join(name);
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut byte = [0_u8; 1];
    file.seek(SeekFrom::Start(offset)).unwrap();
    file.read_exact(&mut byte).unwrap();
    let stamp = |file: &std::fs::File| {
        let metadata = file.metadata().unwrap();
        (metadata.modified().unwrap(), metadata.len())
    };
    let before = stamp(&file);
    // Rewrite until the filesystem records the write: same-length writes inside one
    // timestamp tick are indistinguishable by metadata, which this store relies on.
    for _ in 0..500 {
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(&byte).unwrap();
        file.sync_all().unwrap();
        if stamp(&file) != before {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the filesystem never recorded a new modification time");
}

#[test]
fn canonical_summary_source_token_refuses_writes_the_store_did_not_make() {
    for name in [DATA_FILE_NAME, INDEX_FILE_NAME, HASHES_FILE_NAME] {
        let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        let height = std::num::NonZeroUsize::MIN;
        let first = chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap()
            .unwrap();
        rewrite_journal_byte_outside_the_store(chain.kura(), name, 0);
        let after = chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap()
            .unwrap();
        assert_ne!(
            after, first,
            "a foreign write to {name} changes every source"
        );
        assert_eq!(
            chain
                .state()
                .canonical_history_summary_source_token(height)
                .unwrap(),
            Some(after),
            "the changed journals become the new baseline"
        );
    }
}

#[test]
fn canonical_summary_source_token_does_not_launder_a_foreign_write_through_an_append() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let height = std::num::NonZeroUsize::MIN;
    let first = chain
        .state()
        .canonical_history_summary_source_token(height)
        .unwrap()
        .unwrap();
    chain.commit(Vec::new());
    assert_eq!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        Some(first)
    );
    // A write the store did not make, then an ordinary append before any observation:
    // the append must not record the foreign image as its own.
    rewrite_journal_byte_outside_the_store(chain.kura(), DATA_FILE_NAME, 0);
    chain.commit(Vec::new());
    assert_ne!(
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap(),
        Some(first)
    );
}

#[test]
fn canonical_summary_source_token_changes_for_the_stores_own_non_append_writes() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let height = std::num::NonZeroUsize::MIN;
    let token = |chain: &CertifiedTestChain| {
        chain
            .state()
            .canonical_history_summary_source_token(height)
            .unwrap()
            .unwrap()
    };
    let first = token(&chain);
    // Rewriting an existing hash entry with its own value changes no byte, but it is
    // still not a tail append, so the store forgets its image before writing.
    let hash = chain.committed(2).block_hash();
    chain
        .kura()
        .block_store
        .lock()
        .write_block_hash(1, hash)
        .unwrap();
    let rewritten = token(&chain);
    assert_ne!(rewritten, first);
    assert_eq!(token(&chain), rewritten, "observing again changes nothing");
    // Forgetting the image, as every non-append writer does first, starts a new epoch
    // at the next observation even when no file metadata changed.
    let epoch = {
        let mut store = chain.kura().block_store.lock();
        store.invalidate_summary_source();
        store.summary_source_for_tests().epoch
    };
    assert_ne!(token(&chain), rewritten);
    assert_eq!(
        chain
            .kura()
            .block_store
            .lock()
            .summary_source_for_tests()
            .epoch,
        epoch + 1
    );
}

#[test]
fn summary_source_rearms_only_for_exactly_one_appended_block() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let kura = Arc::clone(chain.kura());
    let capture = |kura: &Kura| {
        let mut store = kura.block_store.lock();
        kura.native_frame_journal_binding_inner(&mut store).unwrap()
    };
    let before = capture(&kura);
    assert!(kura.block_store.lock().is_pure_tail_append(1, &before));
    assert!(!kura.block_store.lock().is_pure_tail_append(0, &before));
    chain.commit(Vec::new());
    let after = capture(&kura);
    let slot = kura.block_store.lock().read_block_index(1).unwrap();
    assert!(Kura::summary_source_extends_exactly(
        &before, &after, &slot, 1
    ));
    assert!(!Kura::summary_source_extends_exactly(
        &before, &after, &slot, 0
    ));
    assert!(
        !Kura::summary_source_extends_exactly(&after, &after, &slot, 1),
        "no growth"
    );
    // Bytes this append did not write make the growth inexact.
    let path = kura
        .block_store
        .lock()
        .path_to_blockchain
        .join(DATA_FILE_NAME);
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(&[0]).unwrap();
        file.sync_all().unwrap();
    }
    let grown = capture(&kura);
    assert!(!Kura::summary_source_extends_exactly(
        &before, &grown, &slot, 1
    ));
}

#[test]
fn canonical_summary_source_token_belongs_to_one_open_store() {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let height = std::num::NonZeroUsize::MIN;
    let first = chain
        .state()
        .canonical_history_summary_source_token(height)
        .unwrap()
        .unwrap();
    let kura = chain.kura();
    let (path, nonce) = {
        let store = kura.block_store.lock();
        (
            store.path_to_blockchain.clone(),
            store.summary_source_for_tests().nonce,
        )
    };
    // Reopen the same files as a new store, as a restarted node does.
    let mut reopened = BlockStore::new(&path);
    reopened.create_files_if_they_do_not_exist().unwrap();
    assert_ne!(reopened.summary_source_for_tests().nonce, nonce);
    *kura.block_store.lock() = reopened;
    let after = chain
        .state()
        .canonical_history_summary_source_token(height)
        .unwrap()
        .unwrap();
    assert_ne!(
        after, first,
        "nothing derived from an earlier store survives a reopen"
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
            receiver.recv_timeout(std::time::Duration::from_secs(2))
        })
    });
    let block = completed
        .expect("a block read does not wait for unrelated World publication")
        .unwrap();
    assert_eq!(block.hash(), expected);
}
