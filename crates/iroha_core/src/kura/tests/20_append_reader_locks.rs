// Readers against a block append that is durable on disk but not yet published in memory.

/// How a parked append ended, without carrying the Kura error across threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParkedAppend {
    /// The block was stored and published.
    Stored,
    /// The append failed closed and left committed-block recovery to a restart.
    CommittedRecoveryRequired,
}

/// Run `store_block` on its own thread and stop it once the commit marker is durable,
/// while it still owns the block store and has not locked the resident chain again.
fn park_append_after_durable_marker(
    kura: &Arc<Kura>,
    block: iroha_data_model::block::SharedSignedBlock,
) -> (thread::JoinHandle<ParkedAppend>, mpsc::Sender<()>) {
    let (parked_tx, parked_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let writer_kura = Arc::clone(kura);
    let writer = thread::spawn(move || {
        let hook: Box<dyn FnOnce()> = Box::new(move || {
            parked_tx.send(()).expect("report the durable append");
            resume_rx
                .recv()
                .expect("wait until the test resumes the append");
        });
        AFTER_DURABLE_APPEND.set(Some(hook));
        match writer_kura.store_block(block) {
            Ok(()) => ParkedAppend::Stored,
            Err(Error::CanonicalBlockCommittedRecoveryRequired { .. }) => {
                ParkedAppend::CommittedRecoveryRequired
            }
            Err(error) => panic!("the parked append failed: {error:?}"),
        }
    });
    parked_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("the append must reach its durable marker");
    (writer, resume_tx)
}

fn kura_with_one_stored_block() -> (
    TempDir,
    Arc<Kura>,
    HashOf<BlockHeader>,
    iroha_data_model::block::SharedSignedBlock,
) {
    let (directory, _config, kura) = unwrapped_kura_fixture();
    establish_dummy_store_primary_anchor(&kura);
    let mut blocks = NativeBlocks::new();
    let first = blocks.next();
    let first_hash = first.hash();
    let second = blocks.next();
    kura.store_block(first).expect("store the first block");
    (directory, kura, first_hash, second)
}

#[test]
fn resident_chain_reads_do_not_wait_for_a_durable_append() {
    let (_directory, kura, first_hash, second) = kura_with_one_stored_block();
    let second_hash = second.hash();
    let (writer, resume) = park_append_after_durable_marker(&kura, second);
    assert!(
        kura.block_store.try_lock().is_none(),
        "the appender still owns the durable store, so no reader can find the block there"
    );
    let reader_kura = Arc::clone(&kura);
    let (reader_tx, reader_rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        reader_tx
            .send((
                reader_kura.blocks_count(),
                reader_kura.get_block_hash(nonzero!(1_usize)),
                reader_kura.get_block_hash(nonzero!(2_usize)),
            ))
            .expect("report resident-chain reads");
    });
    let observed = reader_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("resident-chain reads must not wait for the journal writes and syncs");
    reader.join().expect("join the resident-chain reader");
    assert_eq!(
        observed,
        (1, Some(first_hash), None),
        "the unpublished block must stay invisible in the resident chain"
    );
    resume.send(()).expect("resume the append");
    assert_eq!(
        writer.join().expect("join the appender"),
        ParkedAppend::Stored
    );
    assert_eq!(kura.blocks_count(), 2);
    assert_eq!(kura.get_block_hash(nonzero!(2_usize)), Some(second_hash));
    assert_eq!(
        kura.get_durable_block_hash(nonzero!(2_usize)),
        Some(second_hash)
    );
    assert_eq!(
        kura.get_block_height_by_hash(second_hash),
        Some(nonzero!(2_usize))
    );
}

#[test]
fn reading_the_previous_tip_survives_an_append_after_the_resident_lookup() {
    let (_directory, kura, first_hash, second) = kura_with_one_stored_block();
    let second_hash = second.hash();
    let appender = Arc::clone(&kura);
    let append: Box<dyn FnOnce()> = Box::new(move || {
        appender
            .store_block(second)
            .expect("append the second block");
    });
    AFTER_BLOCK_READ_SNAPSHOT.set(Some(append));
    let budget = crate::state::AllocationBudget::new(64 * 1024 * 1024);
    let first = kura
        .get_block(nonzero!(1_usize), &budget)
        .expect("read across the append")
        .expect("appending a block cannot remove its predecessor");
    assert_eq!(first.hash(), first_hash);
    assert_eq!(kura.get_block_hash(nonzero!(2_usize)), Some(second_hash));
}

#[test]
fn strict_reads_accept_the_maximum_retention_window() {
    let (_directory, _config, kura) = kura_root_fixture(NonZeroUsize::MAX);
    establish_dummy_store_primary_anchor(&kura);
    let mut blocks = NativeBlocks::new();
    kura.store_block(blocks.next())
        .expect("store the first block");
    let second = blocks.next();
    kura.store_block(second.clone())
        .expect("store the second block");
    let budget = crate::state::AllocationBudget::new(64 * 1024 * 1024);
    let tip = kura.get_block(nonzero!(2_usize), &budget).unwrap().unwrap();
    assert_eq!(tip.hash(), second.hash());
    assert_eq!(
        kura.get_block_height_by_hash(tip.hash()),
        Some(nonzero!(2_usize))
    );
}

#[test]
fn durable_store_reader_never_runs_ahead_of_the_resident_chain() {
    let (_directory, kura, _first_hash, second) = kura_with_one_stored_block();
    let second_hash = second.hash();
    let (writer, resume) = park_append_after_durable_marker(&kura, second);
    let reader_kura = Arc::clone(&kura);
    let (reader_tx, reader_rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let durable = reader_kura.get_durable_block_hash(nonzero!(2_usize));
        // A failed assertion on the test thread closes the channel. That assertion is
        // the report, so this thread ends without a panic of its own.
        if reader_tx.send(durable).is_ok() {
            let resident = reader_kura.get_block_hash(nonzero!(2_usize));
            let _ = reader_tx.send(resident);
        }
    });
    assert!(
        matches!(
            reader_rx.recv_timeout(Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        ),
        "the durable store must stay closed while the append is parked"
    );
    // The resumed appender now has to wait for the resident chain. The chain held here
    // does not contain the block, so the durable store must stay closed during that wait.
    let resident_chain = kura.block_data.lock();
    resume.send(()).expect("resume the append");
    assert!(
        matches!(
            reader_rx.recv_timeout(Duration::from_secs(1)),
            Err(RecvTimeoutError::Timeout)
        ),
        "the durable store must stay closed until the appender owns the resident chain"
    );
    assert_eq!(resident_chain.len(), 1);
    drop(resident_chain);
    let durable = reader_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("the durable reader resumes after publication");
    let resident = reader_rx
        .recv_timeout(crate::unit_test_support::HANG_LIMIT)
        .expect("the resident read follows the durable read");
    reader.join().expect("join the durable reader");
    assert_eq!(
        writer.join().expect("join the appender"),
        ParkedAppend::Stored
    );
    assert_eq!(
        (durable, resident),
        (Some(second_hash), Some(second_hash)),
        "a reader that found the block in the durable store must find it in the resident chain"
    );
}

#[test]
fn durable_append_refuses_to_publish_over_a_changed_resident_chain() {
    let (_directory, kura, _first_hash, second) = kura_with_one_stored_block();
    let second_hash = second.hash();
    let (writer, resume) = park_append_after_durable_marker(&kura, second);
    // Only a test control can change the resident chain without the append fences.
    kura.block_data.lock().push((second_hash, None));
    resume.send(()).expect("resume the append");
    assert_eq!(
        writer.join().expect("join the appender"),
        ParkedAppend::CommittedRecoveryRequired,
        "a changed resident chain must not be published over"
    );
    assert!(kura.canonical_storage_poisoned.load(Ordering::Acquire));
    assert_eq!(
        kura.block_data.lock().len(),
        2,
        "the appender must not add its block after the foreign entry"
    );
}
