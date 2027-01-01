// The byte limit on decoded bodies, the thread that frees them, and the certificates
// that stay behind for metadata reads.

std::thread_local! {
    /// While a test observes: how many bodies each append of this thread evicted, and
    /// whether every lock of that append was free when it handed them over.
    static RETIRED_BODIES: std::cell::RefCell<Option<Vec<(usize, bool)>>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn observe_retired_bodies(
    kura: &Kura,
    bodies: &[iroha_data_model::block::SharedSignedBlock],
) {
    RETIRED_BODIES.with_borrow_mut(|observed| {
        if let Some(observed) = observed {
            let free = kura.prune_lock.try_lock().is_some()
                && kura.canonical_chain_lock.try_lock().is_some()
                && kura.lane_geometry_lock.try_lock().is_some()
                && kura.sidecar_lock.try_lock().is_some()
                && kura.block_store_write_lock.try_lock().is_some()
                && kura.block_store.try_lock().is_some()
                && kura.block_data.try_lock().is_some();
            observed.push((bodies.len(), free));
        }
    });
}

fn body_charges(limit_bytes: u64, bodies: &[u64]) -> ResidentBodyCharges {
    let mut charges = ResidentBodyCharges::new(limit_bytes);
    for (index, bytes) in bodies.iter().enumerate() {
        charges.record(index, *bytes);
    }
    charges
}

/// The indexes whose decoded body is in memory.
fn resident_indexes(entries: &BlockData) -> Vec<usize> {
    entries
        .as_slice()
        .iter()
        .enumerate()
        .filter_map(|(index, (_, body))| body.is_some().then_some(index))
        .collect()
}

/// An empty configured store. A body of any size exceeds one byte.
fn limited_store(
    blocks_in_memory: NonZeroUsize,
    resident_block_bytes: u64,
) -> (TempDir, Arc<Kura>) {
    let (temp, mut config) = kura_storage_fixture("resident body limit", blocks_in_memory);
    config.resident_block_bytes = iroha_config_base::util::Bytes(resident_block_bytes);
    let (kura, _) = test_kura_with_default_lane_markers(&config, &RuntimeLaneConfig::default());
    establish_dummy_store_primary_anchor(&kura);
    (temp, kura)
}

fn read_height(kura: &Kura, height: usize) -> iroha_data_model::block::SharedSignedBlock {
    kura.get_block(
        NonZeroUsize::new(height).unwrap(),
        &iroha_allocation::AllocationBudget::new(64 * 1024 * 1024),
    )
    .expect("completed storage read")
    .expect("every committed block stays readable")
}

#[test]
fn resident_charges_apply_the_count_and_the_bytes_separately() {
    // The count alone.
    let mut charges = body_charges(u64::MAX, &[10; 8]);
    assert_eq!(charges.advance(8, 3), 5);
    assert_eq!(charges.total_bytes, 40);
    // The bytes alone.
    let mut charges = body_charges(45, &[10; 8]);
    assert_eq!(charges.advance(8, 1024), 5);
    assert_eq!(charges.total_bytes, 40);
    // Both: the later edge decides, whichever limit gives it.
    assert_eq!(body_charges(45, &[10; 8]).advance(8, 7), 5);
    let mut charges = body_charges(45, &[10; 8]);
    assert_eq!(charges.advance(8, 2), 6);
    assert_eq!(charges.total_bytes, 30);
    // A limit that holds everything moves nothing.
    assert_eq!(body_charges(80, &[10; 8]).advance(8, 1024), 0);
}

#[test]
fn resident_charges_never_push_out_genesis_or_the_newest_two() {
    let mut charges = body_charges(1, &[10; 8]);
    assert_eq!(charges.advance(8, 1024), 6);
    assert_eq!(charges.total_bytes, 30, "genesis, 6 and 7 exceed the limit");
    for persisted in 0..=3 {
        let mut charges = body_charges(1, &vec![10; persisted]);
        assert_eq!(charges.advance(persisted, 1024), 0);
        assert_eq!(charges.total_bytes, 10 * persisted as u64);
    }
}

#[test]
fn oversized_body_stays_until_two_successors_arrive() {
    let mut charges = body_charges(50, &[10, 100]);
    assert_eq!(charges.advance(2, 1024), 0);
    charges.record(2, 10);
    assert_eq!(charges.advance(3, 1024), 0);
    charges.record(3, 10);
    assert_eq!(charges.advance(4, 1024), 2);
    assert_eq!(charges.total_bytes, 30);
}

#[test]
fn repeated_append_replaces_its_own_charge() {
    let mut charges = body_charges(u64::MAX, &[10, 20, 30]);
    charges.record(2, 35);
    assert_eq!(charges.total_bytes, 65);
    charges.record(1, 5);
    assert_eq!(
        charges.total_bytes, 15,
        "a later charge leaves with its height"
    );
    charges.record(0, 7);
    assert_eq!(charges.total_bytes, 7);
    charges.record(0, 9);
    assert_eq!(charges.total_bytes, 9);
}

#[test]
fn body_charge_covers_the_frame_and_each_fixed_row() {
    let mut blocks = NativeBlocks::new();
    let block = blocks.next();
    let wire = block.encode_wire().unwrap().len() as u64;
    let rows = block.network_entrypoint_count() * size_of::<TransactionEntrypoint>()
        + size_of_val(block.execution_outputs());
    assert!(rows > 0, "signed genesis executes transactions");
    assert_eq!(resident_body_charge(&block, wire), wire + rows as u64);
    assert_eq!(resident_body_charge(&block, u64::MAX), u64::MAX);
}

#[test]
fn byte_limit_hands_the_evicted_bodies_to_the_caller() {
    let mut generator = NativeBlocks::new();
    let mut block_data: BlockData = (0..6)
        .map(|_| {
            let block = generator.next();
            (block.hash(), Some(block))
        })
        .collect();
    let mut evicted = Vec::new();
    Kura::drop_persisted_blocks(
        &mut block_data,
        6,
        1024,
        &mut body_charges(1, &[10; 6]),
        &mut evicted,
    );
    assert_eq!(resident_indexes(&block_data), [0, 4, 5]);
    let mut heights: Vec<_> = evicted
        .iter()
        .map(|body| body.header().height().get())
        .collect();
    heights.sort_unstable();
    assert_eq!(heights, [2, 3, 4]);
    for body in &evicted {
        let index = usize::try_from(body.header().height().get()).unwrap() - 1;
        assert_eq!(block_data[index].0, body.hash(), "the hash stays");
    }
}

#[test]
fn resident_block_bytes_rejects_zero_before_storage_creation() {
    let temp = TempDir::new().expect("temporary parent");
    let store_root = temp.path().join("kura");
    let mut config = kura_config_for_path(&store_root, BLOCKS_IN_MEMORY);
    config.resident_block_bytes = iroha_config_base::util::Bytes(0);
    let error = Kura::new_with_configured_lane_catalog(
        &config,
        &RuntimeLaneConfig::default(),
        &LaneCatalog::default(),
    )
    .expect_err("no store runs without room for a body");
    assert!(matches!(error, Error::IO(ref source, ref path)
        if source.kind() == ErrorKind::InvalidInput
            && source.to_string().contains("kura.resident_block_bytes")
            && path == &store_root));
    assert!(
        !store_root.exists(),
        "refusal must precede storage creation"
    );
}

#[test]
fn store_applies_both_configured_limits_and_keeps_every_block_readable() {
    let mut generator = NativeBlocks::new();
    let blocks: Vec<_> = (0..5).map(|_| generator.next()).collect();
    for (count, bytes, expected) in [
        (nonzero!(1024_usize), u64::MAX >> 1, vec![0, 1, 2, 3, 4]),
        (nonzero!(3_usize), u64::MAX >> 1, vec![0, 2, 3, 4]),
        (nonzero!(1024_usize), 1, vec![0, 3, 4]),
        (nonzero!(3_usize), 1, vec![0, 3, 4]),
        (nonzero!(1_usize), 1, vec![0, 4]),
    ] {
        let (_temp, kura) = limited_store(count, bytes);
        for block in &blocks {
            kura.store_block(block.clone()).unwrap();
        }
        assert_eq!(resident_indexes(&kura.block_data.lock()), expected);
        for (index, block) in blocks.iter().enumerate() {
            assert_eq!(
                read_height(&kura, index + 1).encode_wire().unwrap(),
                block.encode_wire().unwrap()
            );
        }
        assert_eq!(
            resident_indexes(&kura.block_data.lock()),
            expected,
            "a read does not bring a body back"
        );
    }
}

#[test]
fn reader_keeps_the_body_it_holds_after_eviction() {
    let mut generator = NativeBlocks::new();
    let kura = Kura::blank_kura_for_testing();
    establish_dummy_store_primary_anchor(&kura);
    kura.store_block(generator.next()).unwrap();
    kura.store_block(generator.next()).unwrap();
    let held = read_height(&kura, 2);
    let wire = held.encode_wire().unwrap();
    // The new limit applies with the next append.
    kura.set_resident_block_bytes_for_testing(1);
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 1]);
    kura.store_block(generator.next()).unwrap();
    kura.store_block(generator.next()).unwrap();
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 2, 3]);
    assert_eq!(held.encode_wire().unwrap(), wire);
    let stored = read_height(&kura, 2);
    assert!(!iroha_data_model::block::SharedSignedBlock::ptr_eq(
        &stored, &held
    ));
    assert_eq!(stored.encode_wire().unwrap(), wire);
}

#[test]
fn evicted_bodies_stay_readable_while_appends_run() {
    let mut generator = NativeBlocks::new();
    let blocks: Vec<_> = (0..8).map(|_| generator.next()).collect();
    let (_temp, kura) = limited_store(BLOCKS_IN_MEMORY, 1);
    for block in &blocks[..4] {
        kura.store_block(block.clone()).unwrap();
    }
    let wire = blocks[1].encode_wire().unwrap();
    thread::scope(|scope| {
        let appends = scope.spawn(|| {
            for block in &blocks[4..] {
                kura.store_block(block.clone()).unwrap();
            }
        });
        loop {
            let last = appends.is_finished();
            assert_eq!(read_height(&kura, 2).encode_wire().unwrap(), wire);
            if last {
                break;
            }
        }
        appends.join().unwrap();
    });
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 6, 7]);
}

#[test]
fn append_frees_its_evicted_bodies_after_every_lock() {
    let mut generator = NativeBlocks::new();
    let (_temp, kura) = limited_store(BLOCKS_IN_MEMORY, 1);
    RETIRED_BODIES.set(Some(Vec::new()));
    for _ in 0..5 {
        kura.store_block(generator.next()).unwrap();
    }
    let observed = RETIRED_BODIES.take().expect("this test observes");
    assert_eq!(observed, [(1, true), (1, true)]);
    assert!(
        kura.retired_bodies.lock().bodies.is_empty(),
        "without a storage thread nothing waits for one"
    );
}

#[test]
fn failed_append_evicts_and_charges_nothing() {
    let mut generator = NativeBlocks::new();
    let (_temp, kura) = limited_store(BLOCKS_IN_MEMORY, 1);
    for _ in 0..4 {
        kura.store_block(generator.next()).unwrap();
    }
    let block = generator.next();
    let charged = kura.resident_charges.lock().total_bytes;
    RETIRED_BODIES.set(Some(Vec::new()));
    kura.fail_next_store_for_tests();
    kura.store_block(block.clone())
        .expect_err("injected append failure");
    assert_eq!(RETIRED_BODIES.take(), Some(Vec::new()));
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 2, 3]);
    assert_eq!(kura.resident_charges.lock().total_bytes, charged);
    kura.store_block(block.clone()).unwrap();
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 3, 4]);
    // Storing the same block again is no append.
    let charged = kura.resident_charges.lock().total_bytes;
    kura.store_block(block).unwrap();
    assert_eq!(kura.resident_charges.lock().total_bytes, charged);
}

#[test]
fn a_charge_left_by_an_unfinished_append_is_replaced() {
    let mut generator = NativeBlocks::new();
    let (_temp, kura) = limited_store(BLOCKS_IN_MEMORY, u64::MAX >> 1);
    for _ in 0..3 {
        kura.store_block(generator.next()).unwrap();
    }
    let total = || kura.resident_charges.lock().total_bytes;
    let before = total();
    let block = generator.next();
    // An append that stops after its durable write has charged a body that is not in memory.
    kura.persist_block_at_height(&block, 4).unwrap();
    let charged = total();
    assert!(charged > before);
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 1, 2]);
    kura.store_block(block).unwrap();
    assert_eq!(total(), charged, "the retry replaces the charge");
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 1, 2, 3]);
    // The charges still name the bodies in memory, oldest first.
    kura.set_resident_block_bytes_for_testing(1);
    kura.store_block(generator.next()).unwrap();
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 3, 4]);
    let indexes: Vec<_> = kura
        .resident_charges
        .lock()
        .charged
        .iter()
        .map(|(index, _)| *index)
        .collect();
    assert_eq!(indexes, [3, 4]);
}

#[test]
fn storage_thread_owns_one_append_of_evicted_bodies_and_frees_the_rest_on_exit() {
    let mut generator = NativeBlocks::new();
    let kura = Kura::blank_kura_for_testing();
    let waiting = || {
        kura.retired_bodies
            .lock()
            .bodies
            .iter()
            .map(|body| body.header().height().get())
            .collect::<Vec<_>>()
    };
    kura.retire_bodies(vec![generator.next()]);
    assert!(waiting().is_empty(), "the appending thread freed it");

    let service = FreesRetiredBodies::start(&kura);
    kura.retire_bodies(vec![generator.next()]);
    assert_eq!(waiting(), [2]);
    kura.retire_bodies(vec![generator.next()]);
    assert_eq!(waiting(), [3], "at most one append waits");
    kura.free_retired_bodies();
    assert!(waiting().is_empty());
    kura.retire_bodies(vec![generator.next()]);
    assert_eq!(waiting(), [4]);
    drop(service);
    assert!(waiting().is_empty());
    assert!(!kura.retired_bodies.lock().storage_thread);
}

#[test]
fn running_storage_thread_collects_what_appends_evict() {
    let mut generator = NativeBlocks::new();
    let blocks: Vec<_> = (0..6).map(|_| generator.next()).collect();
    let (_temp, kura) = limited_store(BLOCKS_IN_MEMORY, 1);
    let shutdown = ShutdownSignal::new();
    let wait_until = |done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done() {
            assert!(Instant::now() < deadline, "the storage thread stopped");
            thread::sleep(Duration::from_millis(1));
        }
    };
    let writer = {
        let kura = Arc::clone(&kura);
        let shutdown = shutdown.clone();
        thread::spawn(move || kura.receive_blocks_loop(&shutdown))
    };
    wait_until(&|| kura.retired_bodies.lock().storage_thread);
    for block in &blocks {
        kura.store_block(block.clone()).unwrap();
    }
    assert_eq!(resident_indexes(&kura.block_data.lock()), [0, 4, 5]);
    wait_until(&|| kura.retired_bodies.lock().bodies.is_empty());
    shutdown.send();
    kura.notify_block_writer(BlockNotify::Shutdown, "resident body test");
    writer.join().unwrap();
    assert!(!kura.retired_bodies.lock().storage_thread);
}

fn certified_height(
    height: usize,
    bytes: u64,
    block: &iroha_data_model::block::SharedSignedBlock,
) -> CertifiedHeight {
    CertifiedHeight {
        height,
        hash: block.hash(),
        bytes,
        certificate: block
            .commit_certificate()
            .expect("native block has a certificate")
            .clone(),
    }
}

#[test]
fn kept_certificates_have_a_count_and_a_byte_limit() {
    let block = {
        let mut blocks = NativeBlocks::new();
        blocks.next();
        blocks.next()
    };
    let kept = |heights: &CertifiedHeights| {
        heights
            .entries
            .iter()
            .map(|entry| entry.height)
            .collect::<Vec<_>>()
    };
    let mut heights = CertifiedHeights::default();
    let mut left = Vec::new();
    for height in 2..=6 {
        heights.remember(certified_height(height, 10, &block), 3, 1_000, &mut left);
    }
    assert_eq!(kept(&heights), [4, 5, 6]);
    assert_eq!(heights.total_bytes, 30);
    assert_eq!(left.len(), 2);
    heights.remember(certified_height(7, 10, &block), 3, 20, &mut left);
    assert_eq!(kept(&heights), [6, 7]);
    // A repeated height replaces itself and whatever followed it.
    heights.remember(certified_height(6, 15, &block), 3, 20, &mut left);
    assert_eq!(kept(&heights), [6]);
    assert_eq!(heights.total_bytes, 15);
    let (hash, certificate) = heights.get(6).unwrap();
    assert_eq!(hash, block.hash());
    assert_eq!(Some(&certificate), block.commit_certificate());
    assert!(heights.get(5).is_none() && heights.get(7).is_none());
    // One certificate above the limit is not kept.
    heights.remember(certified_height(7, 21, &block), 3, 20, &mut left);
    assert!(kept(&heights).is_empty());
    assert_eq!(heights.total_bytes, 0);
}

#[test]
fn certificate_answers_only_for_a_committed_body_that_left_memory() {
    let mut generator = NativeBlocks::new();
    let blocks: Vec<_> = (0..3).map(|_| generator.next()).collect();
    let kura = Kura::blank_kura_for_testing();
    establish_dummy_store_primary_anchor(&kura);
    for block in &blocks {
        kura.store_block(block.clone()).unwrap();
    }
    assert!(
        kura.certified_heights.lock().entries.is_empty(),
        "an append without the consensus validator proves no certificate"
    );
    let second = nonzero!(2_usize);
    let keep = |block| {
        kura.certified_heights.lock().remember(
            certified_height(2, 10, block),
            16,
            1_000,
            &mut Vec::new(),
        );
    };
    let answers = || kura.evicted_certificate(second).is_some();
    keep(&blocks[1]);
    assert!(!answers(), "the body is in memory");
    kura.forget_cached_block_for_testing(second).unwrap();
    assert!(answers());
    keep(&blocks[2]);
    assert!(!answers(), "the certificate names another block");
    keep(&blocks[1]);
    assert!(answers());
    assert!(kura.evicted_certificate(nonzero!(3_usize)).is_none());

    // The ordinary reader owns these states and their errors.
    let slot = kura.block_store.lock().read_block_index(1).unwrap();
    for (start, length) in [
        (EVICTED_BLOCK_START, slot.length),
        (slot.start, 0),
        (slot.start, STRICT_INIT_MAX_BLOCK_BYTES + 1),
    ] {
        kura.block_store
            .lock()
            .write_block_index(1, start, length)
            .unwrap();
        assert!(!answers(), "start {start} length {length}");
    }
    kura.block_store
        .lock()
        .write_block_index(1, slot.start, slot.length)
        .unwrap();
    assert!(answers());
}

#[test]
fn prune_or_poison_during_a_read_stops_certificate_answers() {
    let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
    let mut generator = NativeBlocks::new();
    let blocks: Vec<_> = (0..2).map(|_| generator.next()).collect();
    let stop = |kura: &Kura, prune: bool| {
        if prune {
            kura.prune_recovery_required.store(true, Ordering::Release);
        } else {
            kura.canonical_storage_poisoned
                .store(true, Ordering::Release);
        }
    };
    for prune in [true, false] {
        let kura = Kura::blank_kura_for_testing();
        establish_dummy_store_primary_anchor(&kura);
        for block in &blocks {
            kura.store_block(block.clone()).unwrap();
        }
        let second = nonzero!(2_usize);
        kura.certified_heights.lock().remember(
            certified_height(2, 10, &blocks[1]),
            16,
            1_000,
            &mut Vec::new(),
        );
        kura.forget_cached_block_for_testing(second).unwrap();
        assert!(kura.evicted_certificate(second).is_some());
        // The chain becomes unreadable after the first check of this read, which must
        // see that before it answers.
        let stopped = Arc::clone(&kura);
        BEFORE_STORED_SLOT.set(Some(Box::new(move || stop(&stopped, prune))));
        assert!(kura.evicted_certificate(second).is_none());
        assert!(
            BEFORE_STORED_SLOT.take().is_none(),
            "the read passed its first check"
        );
        assert!(kura.evicted_certificate(second).is_none());
        assert!(kura.get_block(second, &budget).is_err());
    }
}
