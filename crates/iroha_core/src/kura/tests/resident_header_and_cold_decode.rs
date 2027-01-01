// A committed header that is resident answers without a storage read. A body read back from
// storage is decoded after the reader has released the block store, one reader at a time.

#[test]
fn resident_block_header_answers_only_under_the_named_hash_and_height() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let budget = chain.state().view().execution_budget();
    let genesis = nonzero!(1_usize);
    let tip = nonzero!(2_usize);
    let genesis_hash = chain.committed(1).block().hash();
    let tip_block = chain.committed(2).block().clone();
    let tip_hash = tip_block.hash();
    let tip_header = tip_block.header();

    // A cached body answers for its own height under its own journal hash.
    kura.block_data.lock()[1].1 = Some(tip_block.clone());
    assert_eq!(kura.resident_block_header(tip, tip_hash), Some(tip_header));
    assert_eq!(kura.resident_block_header(tip, genesis_hash), None);
    assert_eq!(kura.resident_block_header(genesis, tip_hash), None);
    assert_eq!(
        kura.resident_block_header(nonzero!(3_usize), tip_hash),
        None
    );

    // Without cached bodies, as after a restart, one storage read of the tip is enough.
    kura.block_data.lock()[0].1 = None;
    kura.block_data.lock()[1].1 = None;
    assert_eq!(
        kura.get_block(tip, &budget).unwrap().unwrap().hash(),
        tip_hash
    );
    // A read below the tip does not replace the remembered tip header.
    assert_eq!(
        kura.get_block(genesis, &budget).unwrap().unwrap().hash(),
        genesis_hash
    );
    let reads = kura.canonical_query_reads_for_test();
    assert!(reads.0 > 0, "both bodies came from storage");
    assert!(kura.block_data.lock().cached_body(1).is_none());
    assert_eq!(kura.resident_block_header(tip, tip_hash), Some(tip_header));
    assert_eq!(kura.resident_block_header(tip, genesis_hash), None);
    assert_eq!(kura.resident_block_header(genesis, genesis_hash), None);
    assert_eq!(
        kura.canonical_query_reads_for_test(),
        reads,
        "a resident header is served without reading storage"
    );

    // A fail-stopped store answers nothing, so the body read reports the fault.
    kura.canonical_storage_poisoned
        .store(true, Ordering::Release);
    assert_eq!(kura.resident_block_header(tip, tip_hash), None);
}

#[test]
fn latest_block_header_reads_an_uncached_tip_from_storage_once() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let expected = chain.committed(2).block().header();
    kura.block_data.lock()[1].1 = None;
    let view = chain.state().view();
    assert_eq!(
        crate::executor::latest_block_header(&view).unwrap(),
        Some(expected)
    );
    let reads = kura.canonical_query_reads_for_test();
    for _ in 0..3 {
        assert_eq!(
            crate::executor::latest_block_header(&view).unwrap(),
            Some(expected)
        );
    }
    assert_eq!(
        kura.canonical_query_reads_for_test(),
        reads,
        "the tip header is not read from storage again"
    );
    assert!(kura.block_data.lock().cached_body(1).is_none());
}

#[test]
fn latest_block_header_of_a_cached_tip_does_not_consult_the_block_store() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let tip_block = chain.committed(2).block().clone();
    // The durable slot of the tip loses its body, so a caller that loads the tip from the
    // block store is refused. The cached body still carries the authenticated header.
    kura.corrupt_canonical_body_for_testing(nonzero!(2_usize))
        .unwrap();
    kura.block_data.lock()[1].1 = Some(tip_block.clone());
    let view = chain.state().view();
    assert!(matches!(
        view.latest_block(),
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
            iroha_data_model::query::error::CanonicalHistoryError::BodyUnavailable {
                height: 2,
                ..
            }
        ))
    ));
    kura.reset_canonical_query_reads_for_test();
    assert_eq!(
        crate::executor::latest_block_header(&view).unwrap(),
        Some(tip_block.header())
    );
    assert_eq!(kura.canonical_query_reads_for_test(), (0, 0));
}

#[test]
fn latest_block_header_is_absent_before_genesis() {
    let kura = Kura::blank_kura_for_testing();
    let state = State::new_for_testing(
        World::default(),
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
    );
    assert_eq!(
        crate::executor::latest_block_header(&state.view()).unwrap(),
        None
    );
}

#[test]
fn a_body_read_back_from_storage_is_decoded_without_the_block_store_lock() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let budget = chain.state().view().execution_budget();
    let genesis = nonzero!(1_usize);
    let original_wire = chain.committed(1).block().encode_wire().unwrap();
    // A receipt is read from the durable frame, so both are taken before the reads are counted.
    let tip_hash = chain.committed(2).block().hash();
    kura.block_data.lock()[0].1 = None;

    let decodes = FRAME_DECODES_OUTSIDE_STORE_LOCK.get();
    let reads = kura.canonical_query_reads_for_test().0;
    let cold = kura.get_block(genesis, &budget).unwrap().unwrap();
    assert_eq!(cold.encode_wire().unwrap(), original_wire);
    assert_eq!(kura.canonical_query_reads_for_test().0, reads + 1);
    assert_eq!(
        FRAME_DECODES_OUTSIDE_STORE_LOCK.get(),
        decodes + 1,
        "the reader decoded the frame with the cold-decode lock held and the block store given back"
    );
    assert!(
        kura.cold_decode_lock.try_lock().is_some(),
        "the cold-decode lock is free once the frame is decoded"
    );

    // A body served from the cache is neither read from storage nor decoded.
    let cached = kura.get_block(nonzero!(2_usize), &budget).unwrap().unwrap();
    assert_eq!(cached.hash(), tip_hash);
    assert_eq!(kura.canonical_query_reads_for_test().0, reads + 1);
    assert_eq!(FRAME_DECODES_OUTSIDE_STORE_LOCK.get(), decodes + 1);
}

#[test]
fn a_cold_reader_waits_for_the_cold_decode_lock_with_the_block_store_free() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let budget = chain.state().view().execution_budget();
    let genesis_wire = chain.committed(1).block().encode_wire().unwrap();
    let tip_hash = chain.committed(2).block().hash();
    kura.block_data.lock()[0].1 = None;

    // This thread stands for a reader whose frame is being decoded.
    let decoding = kura.cold_decode_lock.lock();
    let (started_tx, started_rx) = mpsc::channel();
    let (cold_tx, cold_rx) = mpsc::channel();
    let cold_reader = {
        let (kura, budget) = (Arc::clone(kura), budget.clone());
        thread::spawn(move || {
            started_tx.send(()).expect("report the reader's start");
            let body = kura.get_block(nonzero!(1_usize), &budget).unwrap().unwrap();
            cold_tx
                .send(body.encode_wire().unwrap())
                .expect("report the cold read");
        })
    };
    // The reader runs before the wait below is taken as evidence. Every other wait in this
    // test ends as soon as its message arrives, so its limit only bounds a failure.
    started_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("the cold reader starts");
    assert!(
        matches!(
            cold_rx.recv_timeout(Duration::from_millis(200)),
            Err(RecvTimeoutError::Timeout)
        ),
        "a second frame is not taken out of the store while a decode is in flight"
    );
    assert!(
        kura.block_store.try_lock().is_some(),
        "a reader that waits for the cold-decode lock does not hold the block store"
    );

    // A cached body is served meanwhile. It is read on its own thread, so that a reader
    // which waited for the decode would fail this test and not hang it.
    let (cached_tx, cached_rx) = mpsc::channel();
    let cached_reader = {
        let (kura, budget) = (Arc::clone(kura), budget.clone());
        thread::spawn(move || {
            let body = kura.get_block(nonzero!(2_usize), &budget).unwrap().unwrap();
            cached_tx.send(body.hash()).expect("report the cached read");
        })
    };
    let cached = cached_rx.recv_timeout(crate::unit_test_support::HANG_LIMIT);
    drop(decoding);
    assert_eq!(
        cached,
        Ok(tip_hash),
        "a cached body does not wait for a decode"
    );
    assert_eq!(
        cold_rx
            .recv_timeout(crate::unit_test_support::HANG_LIMIT)
            .expect("the cold read ends once the cold-decode lock is free"),
        genesis_wire
    );
    cold_reader.join().expect("join the cold reader");
    cached_reader.join().expect("join the cached reader");
}

#[test]
fn only_the_handle_in_the_body_cache_is_a_cached_body() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let kura = chain.kura();
    let budget = chain.state().view().execution_budget();
    let tip = nonzero!(2_usize);

    let cached = kura.get_block(tip, &budget).unwrap().unwrap();
    assert!(kura.is_cached_body(&cached));

    // The same block read back from storage is another allocation, charged to its reader.
    kura.block_data.lock()[1].1 = None;
    let read_back = kura.get_block(tip, &budget).unwrap().unwrap();
    assert_eq!(read_back.hash(), cached.hash());
    assert!(!kura.is_cached_body(&read_back));
    assert!(
        !kura.is_cached_body(&cached),
        "a body that left the cache is not a cached body"
    );

    // Back in the cache, only that handle answers.
    kura.block_data.lock()[1].1 = Some(cached.clone());
    assert!(kura.is_cached_body(&cached));
    assert!(!kura.is_cached_body(&read_back));
}
