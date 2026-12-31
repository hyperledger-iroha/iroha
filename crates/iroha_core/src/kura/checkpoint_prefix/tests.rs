//! Genuine portable bootstrap, restart, missing-body and staged-publication controls.

use super::*;
use crate::sumeragi::checkpoint_prefix::tests::{Fixture, fixture};

fn run(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

fn config(path: &Path) -> Config {
    use iroha_config::parameters::defaults::kura as defaults;
    Config {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(path.to_path_buf()),
        max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::BLOCKS_IN_MEMORY,
        debug_output_new_blocks: false,
        fsync_mode: FsyncMode::Always,
        fsync_interval: defaults::FSYNC_INTERVAL,
        native_context_archive_max_bytes: defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: defaults::RESIDENT_BLOCK_BYTES,
        membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
    }
}

/// Original full chain plus freshly imported sparse store, retained for consumer controls.
pub(crate) fn imported() -> (tempfile::TempDir, Config, Arc<Kura>, Fixture) {
    let fixture = fixture();
    let directory = tempfile::tempdir().unwrap();
    let config = config(directory.path());
    let proof = Kura::prepare_portable_checkpoint_store(
        &config,
        fixture
            .chain
            .kura()
            .configured_lane_catalog_baseline()
            .unwrap()
            .unwrap(),
        fixture.chain.state().chain_id_ref(),
        fixture.chain.network_id(),
        &fixture.genesis,
        &fixture.hashes,
        fixture.chain.committed(3).block(),
        &mut |height| Ok(fixture.frames[(height - 2) as usize].clone()),
    )
    .unwrap();
    assert_eq!(proof.checkpoint().header().height().get(), 2);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default()).unwrap();
    (directory, config, kura, fixture)
}

#[test]
fn portable_bootstrap_reopens_exact_holes_and_never_creates_native_frames() {
    run(|| {
        let (_directory, mut config, kura, mut fixture) = imported();
        assert_eq!(
            kura.configured_lane_catalog_baseline().unwrap(),
            fixture
                .chain
                .kura()
                .configured_lane_catalog_baseline()
                .unwrap(),
            "portable bootstrap preserves the original configured catalog"
        );
        assert_eq!(kura.checkpoint_prefix_height(), Some(2));
        assert!(
            kura.native_frame_read(2, fixture.hashes[1])
                .unwrap()
                .is_none()
        );
        assert!(
            kura.canonical_block_wire_bytes_for_testing(NonZeroUsize::new(2).unwrap())
                .is_err()
        );
        assert!(!kura.transaction_entrypoint_index.lock().complete);
        assert!(
            kura.transaction_entrypoint_index
                .lock()
                .incomplete_heights
                .contains(&NonZeroUsize::new(2).unwrap())
        );
        for height in [1, 3] {
            assert_eq!(
                kura.canonical_block_wire_bytes_for_testing(NonZeroUsize::new(height).unwrap())
                    .unwrap(),
                fixture
                    .chain
                    .committed(height as u64)
                    .block()
                    .encode_wire()
                    .unwrap()
            );
        }
        let mut observed = Vec::new();
        let verified = kura
            .walk_checkpoint_prefix(
                fixture.chain.state().chain_id_ref(),
                fixture.chain.network_id(),
                &fixture.hashes,
                &mut |block| {
                    observed.push(block.header().height().get());
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(observed, [1, 2]);
        assert_eq!(verified.checkpoint().header().hash(), fixture.hashes[1]);
        assert_eq!(
            kura.checkpoint_prefix_frame(2).unwrap(),
            Some(fixture.frames[0].clone())
        );
        assert!(kura.checkpoint_prefix_frame(4).unwrap().is_none());
        fixture.chain.commit(Vec::new());
        kura.persist_block_immediate_for_bench(fixture.chain.committed(4).block())
            .unwrap();
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(NonZeroUsize::new(4).unwrap())
                .unwrap(),
            fixture.chain.committed(4).block().encode_wire().unwrap()
        );
        drop(kura);
        config.init_mode = InitMode::Fast;
        let (reopened, _) =
            Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default())
                .unwrap();
        assert_eq!(reopened.checkpoint_prefix_height(), Some(2));
        reopened
            .walk_checkpoint_prefix(
                fixture.chain.state().chain_id_ref(),
                fixture.chain.network_id(),
                &fixture.hashes,
                &mut |_| Ok(()),
            )
            .unwrap()
            .unwrap();
        assert!(
            reopened
                .emergency_fast_snapshot_hash_mapping(4)
                .unwrap()
                .is_some()
        );
        assert!(
            reopened
                .native_frame_read(2, fixture.hashes[1])
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn portable_bootstrap_manifest_is_the_only_owner_of_unbound_canonical_history() {
    run(|| {
        let (directory, config, kura, _) = imported();
        drop(kura);
        assert!(is_published(directory.path()).unwrap());
        let open =
            || Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default());
        let aside = tempfile::tempdir().unwrap();
        // Without its manifest the same store is an unbound catalog over foreign bodies.
        let manifest = directory.path().join(DIRECTORY).join(MANIFEST);
        std::fs::rename(&manifest, aside.path().join(MANIFEST)).unwrap();
        assert!(!is_published(directory.path()).unwrap());
        let Err(Error::IO(error, path)) = open() else {
            panic!("unbound canonical bodies opened without their portable manifest")
        };
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        // Directory enumeration may encounter the occupied commit marker before a journal.
        let expected = match path.file_name().and_then(|name| name.to_str()) {
            Some(COUNT_FILE_NAME) => "unbound configured primary block-store marker is not empty",
            Some(DATA_FILE_NAME | INDEX_FILE_NAME | HASHES_FILE_NAME) => {
                "unbound configured primary block store is not empty"
            }
            _ => panic!("unexpected unbound storage refusal at {path:?}: {error}"),
        };
        assert_eq!(error.to_string(), expected);
        std::fs::rename(aside.path().join(MANIFEST), &manifest).unwrap();
        // A pending fresh-store intent is not a published prefix.
        let intent = directory.path().join(DIRECTORY).join(INTENT);
        std::fs::write(&intent, [0_u8; Hash::LENGTH]).unwrap();
        assert!(!is_published(directory.path()).unwrap());
        std::fs::remove_file(intent).unwrap();
        let (reopened, _) = open().unwrap();
        assert_eq!(reopened.checkpoint_prefix_height(), Some(2));
        drop(reopened);
        // The published manifest cannot silently recreate a missing canonical chain.
        let canonical = Kura::canonical_storage_path(directory.path());
        std::fs::rename(&canonical, aside.path().join("canonical")).unwrap();
        let Err(Error::IO(error, _)) = open() else {
            panic!("a published portable prefix recreated its missing canonical chain")
        };
        assert_eq!(error.kind(), ErrorKind::NotFound);
        assert!(
            error
                .to_string()
                .contains("portable checkpoint canonical storage is missing"),
            "{error}"
        );
        assert!(!canonical.exists());
    });
}

#[test]
fn portable_bootstrap_rejects_a_different_configured_catalog_without_rewriting_the_store() {
    run(|| {
        let (directory, config, kura, _) = imported();
        drop(kura);
        let journal_path = directory.path().join("lane_geometry_journal.norito");
        let original = std::fs::read(&journal_path).unwrap();
        let mut lanes = LaneCatalog::default().lanes().to_vec();
        lanes[0].description = Some("different configured catalog".into());
        let catalog = LaneCatalog::new(std::num::NonZeroU32::new(1).unwrap(), lanes).unwrap();
        let lane_config = LaneConfig::from_catalog(&catalog);
        assert!(Kura::new_with_configured_lane_catalog(&config, &lane_config, &catalog).is_err());
        assert_eq!(std::fs::read(journal_path).unwrap(), original);
    });
}

#[test]
fn portable_bootstrap_corrupt_proof_rejects_strict_and_fast_without_journal_mutation() {
    run(|| {
        let (directory, mut config, kura, _) = imported();
        drop(kura);
        let canonical = Kura::canonical_storage_path(directory.path());
        let before: Vec<_> = [
            DATA_FILE_NAME,
            INDEX_FILE_NAME,
            HASHES_FILE_NAME,
            COUNT_FILE_NAME,
        ]
        .iter()
        .map(|name| std::fs::read(canonical.join(name)).unwrap())
        .collect();
        let path = directory.path().join(DIRECTORY).join(frame_name(2));
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(path, bytes).unwrap();
        for mode in [InitMode::Strict, InitMode::Fast] {
            config.init_mode = mode;
            assert!(
                Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default())
                    .is_err()
            );
            for (name, original) in [
                DATA_FILE_NAME,
                INDEX_FILE_NAME,
                HASHES_FILE_NAME,
                COUNT_FILE_NAME,
            ]
            .iter()
            .zip(&before)
            {
                assert_eq!(&std::fs::read(canonical.join(name)).unwrap(), original);
            }
        }
    });
}

#[test]
fn portable_bootstrap_requires_exact_missing_marker_and_original_journal() {
    run(|| {
        let (directory, config, kura, fixture) = imported();
        drop(kura);
        let canonical = Kura::canonical_storage_path(directory.path());
        let original = std::fs::read(canonical.join(INDEX_FILE_NAME)).unwrap();
        for marker in [
            BlockIndex {
                start: EVICTED_BLOCK_START,
                length: 0,
            },
            BlockIndex {
                start: CHECKPOINT_OMITTED_BLOCK_START,
                length: 1,
            },
            BlockIndex {
                start: 0,
                length: 0,
            },
        ] {
            let mut changed = original.clone();
            changed[BlockIndex::SIZE_USIZE..2 * BlockIndex::SIZE_USIZE]
                .copy_from_slice(&marker.encode());
            std::fs::write(canonical.join(INDEX_FILE_NAME), changed).unwrap();
            assert!(
                Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default())
                    .is_err()
            );
        }
        std::fs::write(canonical.join(INDEX_FILE_NAME), original).unwrap();
        let mut hashes = std::fs::read(canonical.join(HASHES_FILE_NAME)).unwrap();
        hashes[Hash::LENGTH..2 * Hash::LENGTH].copy_from_slice(fixture.hashes[0].as_ref());
        std::fs::write(canonical.join(HASHES_FILE_NAME), hashes).unwrap();
        assert!(
            Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default())
                .is_err()
        );
    });
}

#[test]
fn portable_bootstrap_recovers_exact_partial_promotion_with_marker_last() {
    run(|| {
        let (directory, config, kura, fixture) = imported();
        drop(kura);
        let canonical = Kura::canonical_storage_path(directory.path());
        let proof_directory =
            iroha_fs::OwnerDirectory::open(directory.path().join(DIRECTORY)).unwrap();
        let manifest = proof_directory
            .read_regular(MANIFEST, MAX_MANIFEST)
            .unwrap();
        proof_directory
            .write_private_atomic(
                INTENT,
                Hash::new(manifest.as_slice()).as_ref(),
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
        std::fs::write(canonical.join(INDEX_FILE_NAME), []).unwrap();
        std::fs::write(canonical.join(HASHES_FILE_NAME), []).unwrap();
        std::fs::write(
            canonical.join(COUNT_FILE_NAME),
            norito::encode_canonical(&BlockStoreCommitMarker::new(0, None)).unwrap(),
        )
        .unwrap();
        let (reopened, _) =
            Kura::open_test_kura_with_configured_lane_config(&config, &LaneConfig::default())
                .unwrap();
        assert_eq!(reopened.checkpoint_prefix_height(), Some(2));
        assert_eq!(
            reopened.get_durable_block_hash(NonZeroUsize::new(3).unwrap()),
            Some(fixture.chain.committed(3).block_hash())
        );
        assert!(!directory.path().join(DIRECTORY).join(INTENT).exists());
        assert!(
            reopened
                .native_frame_read(2, fixture.hashes[1])
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn portable_bootstrap_reclaims_only_matching_journals_after_interrupted_cleanup() {
    run(|| {
        let (directory, mut config, kura, mut fixture) = imported();
        let proof_dir = iroha_fs::OwnerDirectory::open(directory.path().join(DIRECTORY)).unwrap();
        // A Strict open at the original H+1 still serves the complete immutable inventory.
        assert!(
            STAGED
                .iter()
                .all(|name| proof_dir.path().join(name).is_file())
        );
        let marker = std::fs::read(proof_dir.path().join(STAGED[3])).unwrap();
        // The cleanup uses the original published prefix even after the live journal grows.
        fixture.chain.commit(Vec::new());
        kura.persist_block_immediate_for_bench(fixture.chain.committed(4).block())
            .unwrap();
        drop(kura);
        let open = |config: &Config| {
            Kura::open_test_kura_with_configured_lane_config(config, &LaneConfig::default())
                .unwrap()
        };
        config.init_mode = InitMode::Fast;
        drop(open(&config));
        assert!(
            STAGED[1..]
                .iter()
                .all(|name| proof_dir.path().join(name).is_file())
        );

        // A substituted file with the original byte count must survive Strict opening.
        let mut wrong = marker.clone();
        wrong[0] ^= 1;
        proof_dir
            .write_private_atomic(STAGED[3], &wrong, iroha_fs::PublishMode::Replace)
            .unwrap();
        config.init_mode = InitMode::Strict;
        drop(open(&config));
        assert!(!proof_dir.path().join(STAGED[1]).exists());
        assert!(!proof_dir.path().join(STAGED[2]).exists());
        assert_eq!(
            std::fs::read(proof_dir.path().join(STAGED[3])).unwrap(),
            wrong
        );
        assert!(proof_dir.path().join(STAGED[0]).is_file());

        // Independently completed removals are idempotent on the next Strict open.
        proof_dir
            .write_private_atomic(STAGED[3], &marker, iroha_fs::PublishMode::Replace)
            .unwrap();
        drop(open(&config));
        assert!(!proof_dir.path().join(STAGED[3]).exists());
        let (clean, _) = open(&config);
        assert_eq!(clean.checkpoint_prefix_height(), Some(2));
    });
}

#[test]
fn bootstrap_journal_comparison_checks_every_record_and_exact_extent() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("records");
    let records: Vec<_> = (0..1025_u64).map(u64::to_le_bytes).collect();
    std::fs::write(&path, records.concat()).unwrap();
    let check = |records: &[[u8; 8]]| {
        compare_staged_records(
            &std::fs::File::open(&path).unwrap(),
            records.iter().copied(),
        )
    };
    check(&records).unwrap();
    assert_eq!(
        check(&records[1..]).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    let mut changed = records;
    changed.last_mut().unwrap()[0] ^= 1;
    assert_eq!(check(&changed).unwrap_err().kind(), ErrorKind::InvalidData);
}

#[test]
fn checkpoint_reader_rejects_equal_byte_journal_replacement_during_handoff() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = BlockStore::new(directory.path());
    store.create_files_if_they_do_not_exist().unwrap();
    store.ensure_index_file().unwrap();
    let mut scratch = None;
    let reader = store.checkpoint_reader(&mut scratch).unwrap();
    let path = directory.path().join(INDEX_FILE_NAME);
    let original = directory.path().join("original.index");
    std::fs::rename(&path, &original).unwrap();
    std::fs::copy(&original, &path).unwrap();
    assert!(matches!(
        reader.checkpoint_source(INDEX_FILE_NAME),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData
    ));
}

#[test]
fn checkpoint_hash_reread_checks_multiple_windows_and_the_exact_requested_prefix() {
    const WINDOW: usize = journal_scan::BATCH_BYTES / Hash::LENGTH;
    let directory = tempfile::tempdir().unwrap();
    let mut store = BlockStore::new(directory.path());
    store.create_files_if_they_do_not_exist().unwrap();
    let hashes: Vec<_> = (0..=2 * WINDOW)
        .map(|height| HashOf::from_untyped_unchecked(Hash::new(height.to_le_bytes())))
        .collect();
    store.overwrite_block_hashes(&hashes).unwrap();
    let path = store.path_to_blockchain.join(HASHES_FILE_NAME);
    let mut scratch = None;
    let reader = store.checkpoint_reader(&mut scratch).unwrap();
    let source = reader.checkpoint_source(HASHES_FILE_NAME).unwrap();
    assert!(reader.checkpoint_hashes_match(&source, &hashes).unwrap());
    assert!(
        reader
            .checkpoint_hashes_match(&source, &hashes[..=WINDOW])
            .unwrap()
    );

    // Equal bytes under a different file identity cannot stand in for the captured journal.
    let copy = directory.path().join("copy.hashes");
    std::fs::copy(&path, &copy).unwrap();
    assert!(
        matches!(reader.checkpoint_hashes_match(&Source::capture(&copy).unwrap(), &hashes),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData)
    );

    let mut different = hashes.clone();
    *different.last_mut().unwrap() = hashes[0];
    assert!(!reader.checkpoint_hashes_match(&source, &different).unwrap());
    drop(source);
    drop(scratch);
    let check = |store: &mut BlockStore, expected: &[HashOf<BlockHeader>]| {
        let mut scratch = None;
        let reader = store.checkpoint_reader(&mut scratch).unwrap();
        let source = reader.checkpoint_source(HASHES_FILE_NAME).unwrap();
        reader.checkpoint_hashes_match(&source, expected)
    };

    // A mismatched identity in the first window cannot mask malformed bytes in the last.
    different[0] = hashes[1];
    let last = 2 * WINDOW;
    let marker_offset = u64::try_from((last + 1) * Hash::LENGTH - 1).unwrap();
    store
        .ensure_hashes_file()
        .unwrap()
        .try_io(|file| {
            file.seek(SeekFrom::Start(marker_offset))?;
            file.write_all(&[0])
        })
        .unwrap();
    assert!(matches!(check(&mut store, &different),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData));
    store.overwrite_block_hashes(&hashes[..last]).unwrap();
    assert!(matches!(check(&mut store, &hashes),
        Err(Error::OutOfBoundsBlockRead { start_block_height, block_count: 1 })
            if start_block_height == last as u64));
    // A malformed earlier window still takes precedence over a later short extent.
    store
        .ensure_hashes_file()
        .unwrap()
        .try_io(|file| {
            file.seek(SeekFrom::Start((Hash::LENGTH - 1) as u64))?;
            file.write_all(&[0])
        })
        .unwrap();
    assert!(matches!(check(&mut store, &hashes),
        Err(Error::IO(error, _)) if error.kind() == ErrorKind::InvalidData));
}

#[test]
fn portable_bootstrap_original_refusal_and_quota_do_not_publish_an_intent() {
    run(|| {
        let fixture = fixture();
        let directory = tempfile::tempdir().unwrap();
        let mut config = config(directory.path());
        config.max_disk_usage_bytes = iroha_config::base::util::Bytes(1);
        assert!(
            Kura::prepare_portable_checkpoint_store(
                &config,
                fixture
                    .chain
                    .kura()
                    .configured_lane_catalog_baseline()
                    .unwrap()
                    .unwrap(),
                fixture.chain.state().chain_id_ref(),
                fixture.chain.network_id(),
                &fixture.genesis,
                &fixture.hashes,
                fixture.chain.committed(3).block(),
                &mut |height| Ok(fixture.frames[(height - 2) as usize].clone())
            )
            .is_err()
        );
        assert!(!directory.path().join(DIRECTORY).join(INTENT).exists());
        assert!(
            !Kura::canonical_storage_path(directory.path())
                .join(COUNT_FILE_NAME)
                .exists()
        );
        config.max_disk_usage_bytes =
            iroha_config::parameters::defaults::kura::MAX_DISK_USAGE_BYTES;
        // The fixture's own journal and body reads are not the refusal under test: take the
        // configured catalog and the successor before the zero-allocation scope so only the
        // bootstrap runs inside it.
        let configured_catalog = fixture
            .chain
            .kura()
            .configured_lane_catalog_baseline()
            .unwrap()
            .unwrap();
        let successor = fixture.chain.committed(3);
        let refusal = norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            || {
                Kura::prepare_portable_checkpoint_store(
                    &config,
                    configured_catalog,
                    fixture.chain.state().chain_id_ref(),
                    fixture.chain.network_id(),
                    &fixture.genesis,
                    &fixture.hashes,
                    successor.block(),
                    &mut |height| Ok(fixture.frames[(height - 2) as usize].clone()),
                )
            },
        )
        .unwrap_err();
        assert!(matches!(refusal, ExecutionAttemptError::Deferred(_)));
        assert!(!directory.path().join(DIRECTORY).join(INTENT).exists());
    });
}

#[test]
fn portable_bootstrap_recheck_exact_window_retry_and_source_changes() {
    run(|| {
        use iroha_allocation::{AllocationBudget, AllocationRefusal};

        let (directory, _, kura, fixture) = imported();
        let chain = fixture.chain.state().chain_id_ref();
        let network = fixture.chain.network_id();
        let recheck = |window: &mut ProofWindow| {
            window.recheck(&kura, chain, network, fixture.hashes.len(), &|index| {
                fixture.hashes.get(index).copied()
            })
        };
        let pool = AllocationBudget::new(journal_scan::BATCH_BYTES);
        let loan = pool.try_reserve_bytes(1).unwrap();
        let mut window = ProofWindow::new(&pool);
        assert!(matches!(
            recheck(&mut window),
            Err(ExecutionAttemptError::Deferred(ref refusal))
                if matches!(refusal.allocation_refusal(), Some(AllocationRefusal::Capacity { .. }))
        ));
        assert!(window.backing().is_none());
        assert_eq!(pool.reserved_bytes(), 1);
        drop(loan);
        let denied = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 128);
        assert!(matches!(
            norito::core::with_decode_limits_scope(denied, || recheck(&mut window)),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        let tiny_field = norito::DecodeLimits::new(usize::MAX, 1, usize::MAX, usize::MAX, 128);
        assert!(matches!(
            norito::core::with_decode_limits_scope(tiny_field, || recheck(&mut window)),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        let original = window.backing().unwrap().as_ptr();
        assert_eq!(pool.reserved_bytes(), journal_scan::BATCH_BYTES);
        let sealed = recheck(&mut window).unwrap();
        assert_eq!(sealed.checkpoint().header().hash(), fixture.hashes[1]);
        assert_eq!(sealed.successor_header().height, 3);
        let other_chain = ChainId::from("other-checkpoint-chain");
        let other_network = NetworkId::from_genesis_hash(fixture.hashes[1]);
        for (label, id, count) in [
            (&other_chain, network, fixture.hashes.len()),
            (chain, other_network, fixture.hashes.len()),
            (chain, network, 1),
        ] {
            assert!(matches!(
                window.recheck(&kura, label, id, count, &|index| {
                    fixture.hashes.get(index).copied()
                }),
                Err(ExecutionAttemptError::Rejected(_))
            ));
        }
        assert!(matches!(
            window.recheck(&kura, chain, network, 2, &|_| Some(fixture.hashes[0])),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        let directory = directory.path().join(DIRECTORY);
        for name in [MANIFEST.to_owned(), frame_name(2), frame_name(3)] {
            let path = directory.join(name);
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[0] ^= 1;
            std::fs::write(&path, &bytes).unwrap();
            assert!(matches!(
                recheck(&mut window),
                Err(ExecutionAttemptError::Rejected(_))
            ));
            bytes[0] ^= 1;
            std::fs::write(&path, &bytes).unwrap();
            recheck(&mut window).unwrap();
            assert_eq!(window.backing().unwrap().as_ptr(), original);
        }

        // Recovery-only verification does not authorize lending, even if
        // its model proof and every durable source match the previous cut.
        kura.block_store.lock().checkpoint_prefix = Some(InstalledPrefix::recovering(sealed));
        assert!(matches!(
            recheck(&mut window),
            Err(ExecutionAttemptError::Rejected(_))
        ));
        drop(window);
        assert_eq!(pool.reserved_bytes(), 0);
    });
}
