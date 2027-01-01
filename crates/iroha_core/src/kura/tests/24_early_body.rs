// Bodies written before their certificate, against the same append without one.

/// One paid block at height two: its certified form, its original result, and its frame as of
/// the seal. Every store in a test gets its own early body from this single execution.
struct EarlyPaid {
    genesis: iroha_data_model::block::SharedSignedBlock,
    paid: iroha_data_model::block::SharedSignedBlock,
    result: retained_result::AppendResult,
    /// The signed proposal for the ordinary comparison.
    original: Vec<u8>,
    /// The certificate-free frame and what an append needs to finish it.
    frame: Vec<u8>,
    opening: retained_result::Opening,
    /// The certified frame from the ordinary encoder.
    expected: Vec<u8>,
}

impl EarlyPaid {
    fn new() -> Self {
        use crate::sumeragi::test_chain::Signers;
        let (mut chain, batch) = paid_append_source(257);
        let genesis = chain.committed(1).block().clone();
        let staging = chain.replay_block_store().staging().clone();
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        let (identity, image, signatures) = pending
            .inspect(|view| {
                let (identity, image) = view.block.sealed_result().unwrap();
                let block: &SignedBlock = view.block.as_ref();
                let signatures = retained_result::bare(&block.storage_signatures()).unwrap();
                (identity, image, signatures)
            })
            .unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        let body = pending.prepared_commit_for_test().block;
        let source = body.payload().as_slice();
        let (frame, opening) = retained_result::uncertified(&image, &signatures, source, identity)
            .expect("the execution worker pins its proposal");
        assert_eq!(opening.identity(), identity);
        let copy = source.to_vec();
        assert!(
            retained_result::uncertified(&image, &signatures, &copy, identity).is_none(),
            "an equal copy of the proposal is not the compared one"
        );
        assert!(
            retained_result::uncertified(&image, &signatures, source, (identity.0 + 1, identity.1))
                .is_none()
        );
        let (paid, result, _, _pin) = staging.assert_paid_append_binding(&pending, source);
        assert!(
            retained_result::uncertified(&image, &signatures, source, identity).is_none(),
            "a withdrawn result lends nothing"
        );
        let original = paid
            .canonical_resultless_proposal()
            .unwrap()
            .encode_wire()
            .unwrap();
        let expected = paid.encode_wire().unwrap();
        Self {
            genesis,
            paid,
            result,
            original,
            frame,
            opening,
            expected,
        }
    }

    /// A new store that holds only genesis and publishes nothing on its own.
    fn store(&self) -> Arc<Kura> {
        let kura = Kura::blank_kura_for_testing();
        kura.store_block(self.genesis.clone()).unwrap();
        kura.block_store.lock().fsync =
            FsyncState::new(FsyncMode::Batched, Duration::from_secs(3600));
        // Start the running total here, so that later checks compare its own updates.
        kura.disk_usage_bytes().unwrap();
        kura
    }

    fn write_early(&self, kura: &Kura) -> Result<()> {
        kura.write_early_body(2, &self.frame, self.opening)
    }

    /// Lend one independent result and whatever early body this store holds.
    fn proposal<'a>(
        &'a self,
        kura: &Kura,
        compared: &'a ComparedProposal<'a>,
    ) -> AppendProposal<'a> {
        AppendProposal {
            compared: retained_result::Comparison::fresh(compared),
            result: Some(self.result.for_journal()),
            opening: kura.block_store.lock().early_opening(2),
            budgeted: None,
        }
    }

    fn compared(&self) -> ComparedProposal<'_> {
        ComparedProposal::compare(&self.paid, &self.original)
            .unwrap()
            .unwrap()
    }

    /// Append like the durable writer and report how many appends finished an early body.
    fn append(&self, kura: &Kura) -> Result<usize> {
        let compared = self.compared();
        let proposal = self.proposal(kura, &compared);
        let writer = kura.lock_block_store_for_write();
        kura.persist_block_at_height_while_locked(&self.paid, 2, &writer, Some(proposal))?;
        Ok(kura.early_bodies_finished_for_testing())
    }

    /// The certified block is durable, alone at the end of the data file, and fully counted.
    fn assert_appended(&self, kura: &Kura) {
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 2);
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            self.expected
        );
        let start = self.start(kura);
        let mut store = kura.block_store.lock();
        assert!(store.early_body.is_none());
        assert_eq!(
            store.data_file_len().unwrap(),
            start + self.expected.len() as u64
        );
        drop(store);
        assert_disk_usage_is_exact(kura);
    }

    /// Offset of the second block's frame.
    fn start(&self, kura: &Kura) -> u64 {
        kura.block_store.lock().append_start(1).unwrap()
    }
}

/// The running total equals a new scan of the files.
fn assert_disk_usage_is_exact(kura: &Kura) {
    let tracked = kura.disk_usage_bytes().unwrap();
    assert_eq!(tracked, kura.refresh_disk_usage_bytes().unwrap());
}

/// The canonical journals and their marker, without unrelated files of the store.
fn canonical_journal_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let marker = BlockStore::new(root).commit_marker_path();
    let names = [
        PathBuf::from(DATA_FILE_NAME),
        PathBuf::from(HASHES_FILE_NAME),
        PathBuf::from(INDEX_FILE_NAME),
        PathBuf::from(marker.file_name().unwrap()),
        PathBuf::from(marker.with_extension("norito.tmp").file_name().unwrap()),
    ];
    names
        .into_iter()
        .filter_map(|name| Some((name.clone(), fs::read(root.join(name)).ok()?)))
        .collect()
}

/// Open a copy of these journals as a new process would.
fn reopen_journals(files: &BTreeMap<PathBuf, Vec<u8>>) -> (u64, BTreeMap<PathBuf, Vec<u8>>) {
    let temp = TempDir::new().unwrap();
    for (name, bytes) in files {
        fs::write(temp.path().join(name), bytes).unwrap();
    }
    let mut store = BlockStore::new(temp.path());
    store.create_files_if_they_do_not_exist().unwrap();
    let height = store.read_exact_durable_index_count().unwrap();
    drop(store);
    (height, canonical_journal_files(temp.path()))
}

/// The execution worker writes the body at the seal, and only the certificate and the header
/// remain for the append. A small block keeps its single write.
#[test]
fn early_body_is_written_at_the_seal_and_finished_by_its_certificate() {
    use crate::sumeragi::test_chain::Signers;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::early_body_is_written_at_the_seal_and_finished_by_its_certificate",
    ) {
        return;
    }
    for early in [false, true] {
        let (mut chain, batch) = paid_append_source(257);
        let kura = Arc::clone(chain.kura());
        if early {
            kura.set_smallest_early_body_for_testing(Some(0));
        }
        let start = kura.block_store.lock().data_file_len().unwrap();
        let proposal = chain.proposal(None, batch);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        kura.settle_early_body();
        let tail = {
            let mut store = kura.block_store.lock();
            let tail = store.early_opening(2).map_or(0, |opening| opening.end());
            assert_eq!(tail != 0, early);
            assert_eq!(store.data_file_len().unwrap(), start + tail);
            assert_eq!(store.published_data_len().unwrap(), start);
            assert!(store.block_bytes(start, 1).is_err());
            assert_eq!(store.read_exact_durable_index_count().unwrap(), 1);
            tail
        };
        assert_eq!(kura.early_tail_bytes().unwrap(), tail);
        pending.prepare(Signers::Quorum).unwrap();
        let expected = pending
            .inspect_staged(|block, _| block.encode_wire().unwrap())
            .unwrap();
        APPEND_RESULT_REUSES.set(0);
        pending.append_prepared().unwrap();
        assert_eq!(kura.early_bodies_finished_for_testing(), usize::from(early));
        assert_eq!(APPEND_RESULT_REUSES.get(), usize::from(!early));
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            expected
        );
        assert_eq!(
            kura.block_store.lock().data_file_len().unwrap(),
            start + expected.len() as u64
        );
        assert_eq!(kura.early_tail_bytes().unwrap(), 0);
        pending.publish(Signers::Quorum).unwrap();
    }
}

/// Another execution can win the height. Its certificate never closes the body of the first.
#[test]
fn early_body_of_another_execution_is_never_finished() {
    use crate::sumeragi::test_chain::Signers;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::early_body_of_another_execution_is_never_finished",
    ) {
        return;
    }
    for rewrite in [false, true] {
        // Both executions are long enough to retain their encoded result.
        let (mut chain, batch) = paid_append_source(257 + 128);
        let kura = Arc::clone(chain.kura());
        kura.set_smallest_early_body_for_testing(Some(0));
        let start = kura.block_store.lock().data_file_len().unwrap();
        let shorter = batch[..257].to_vec();
        let first = chain.proposal(None, batch);
        let pending = chain.begin_proposal(first, Default::default()).unwrap();
        kura.settle_early_body();
        let abandoned = kura.block_store.lock().early_opening(2).unwrap();
        drop(pending);

        if !rewrite {
            kura.set_smallest_early_body_for_testing(None);
        }
        let second = chain.proposal(None, shorter);
        let mut pending = chain.begin_proposal(second, Default::default()).unwrap();
        kura.settle_early_body();
        let held = kura.block_store.lock().early_opening(2).unwrap();
        assert_eq!(held != abandoned, rewrite);
        pending.prepare(Signers::Quorum).unwrap();
        let expected = pending
            .inspect_staged(|block, _| block.encode_wire().unwrap())
            .unwrap();
        assert!((expected.len() as u64) < abandoned.end());
        pending.append_prepared().unwrap();
        assert!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap()
                == expected,
            "a certificate must finish only the body of its own execution"
        );
        assert_eq!(
            kura.early_bodies_finished_for_testing(),
            usize::from(rewrite)
        );
        assert_eq!(
            kura.block_store.lock().data_file_len().unwrap(),
            start + expected.len() as u64
        );
        pending.publish(Signers::Quorum).unwrap();
    }
}

/// Stop both kinds of append at every publication boundary. The files, the reported failure and
/// the state after a restart are the same with and without an early body.
#[test]
fn early_body_append_matches_whole_journals_at_every_publication_boundary() {
    use PaidAppendStop::*;
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::early_body_append_matches_whole_journals_at_every_publication_boundary",
    ) {
        return;
    }
    let case = EarlyPaid::new();
    let compared = case.compared();
    let run = |stop: PaidAppendStop, early: bool| {
        let kura = case.store();
        if early {
            case.write_early(&kura).unwrap();
        }
        let proposal = case.proposal(&kura, &compared);
        assert_eq!(proposal.opening.is_some(), early);
        let old = case.start(&kura);
        let mut store = kura.block_store.lock();
        let root = store.path_to_blockchain.clone();
        store
            .append_block_batch_at(1, std::slice::from_ref(&case.paid), 0, Some(proposal))
            .unwrap();
        assert_eq!(store.early_bodies_finished, usize::from(early));
        assert_eq!(store.commit_marker_count, 1);
        let error = stop_paid_append(&mut store, stop, old)
            .err()
            .map(|error| format!("{error:?}").replace(root.to_str().unwrap(), "<store>"));
        let visible = store.commit_marker_count;
        drop(store);
        let files = canonical_journal_files(&root);
        let reopened = reopen_journals(&files);
        (visible, error, files, reopened)
    };
    for stop in [
        Journal(0),
        Journal(1),
        Journal(2),
        Barrier(0),
        Barrier(1),
        Barrier(2),
        Barrier(3),
        OldMarker,
        TornTemporary,
        Temporary,
        MarkerWrite,
        WriteAndRead,
        Directory(1),
        Directory(2),
        Ack,
        AckAndRead,
        Complete,
    ] {
        let whole = run(stop, false);
        assert_eq!(run(stop, true), whole, "{stop:?}");
        let published = matches!(stop, Directory(_) | Ack | AckAndRead | Complete);
        assert_eq!(whole.3.0, if published { 2 } else { 1 }, "{stop:?}");
    }
}

/// Every way to lose an early body returns its space and leaves the ordinary append.
#[test]
fn a_lost_early_body_leaves_the_ordinary_append() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::a_lost_early_body_leaves_the_ordinary_append",
    ) {
        return;
    }
    let case = EarlyPaid::new();

    // A refused write, for example on a full disk.
    let kura = case.store();
    let start = case.start(&kura);
    kura.block_store.lock().fail_next_early_write = true;
    assert!(case.write_early(&kura).is_err());
    assert_eq!(kura.block_store.lock().data_file_len().unwrap(), start);
    assert_eq!(kura.early_tail_bytes().unwrap(), 0);
    assert_disk_usage_is_exact(&kura);
    assert_eq!(case.append(&kura).unwrap(), 0);
    case.assert_appended(&kura);

    // A crash before the certificate. The marker does not count the bytes, so a start cuts them.
    let kura = case.store();
    case.write_early(&kura).unwrap();
    assert_disk_usage_is_exact(&kura);
    let root = kura.block_store.lock().path_to_blockchain.clone();
    let files = canonical_journal_files(&root);
    let data = files[Path::new(DATA_FILE_NAME)].len() as u64;
    assert_eq!(data, start + case.opening.end());
    let (height, files) = reopen_journals(&files);
    assert_eq!(height, 1);
    assert_eq!(files[Path::new(DATA_FILE_NAME)].len() as u64, start);

    // A prune of the unindexed suffix.
    kura.block_store.lock().prune(1).unwrap();
    assert_eq!(kura.block_store.lock().data_file_len().unwrap(), start);
    assert!(kura.block_store.lock().early_opening(2).is_none());
    // This direct prune bypasses the store's accounting.
    kura.refresh_disk_usage_bytes().unwrap();
    assert_eq!(case.append(&kura).unwrap(), 0);
    case.assert_appended(&kura);

    // Another height, or journals that do not end with the parent.
    let kura = case.store();
    for height in [1, 3] {
        kura.write_early_body(height, &case.frame, case.opening)
            .unwrap();
        assert!(kura.block_store.lock().early_body.is_none());
        assert_eq!(kura.block_store.lock().data_file_len().unwrap(), start);
    }
    // The first execution is replaced by an equal one, and the last write wins.
    case.write_early(&kura).unwrap();
    case.write_early(&kura).unwrap();
    assert_eq!(case.append(&kura).unwrap(), 1);
    case.assert_appended(&kura);
    case.write_early(&kura).unwrap();
    assert!(kura.block_store.lock().early_body.is_none());
    case.assert_appended(&kura);

    // The append carries no opening, or its image belongs to nobody.
    let kura = case.store();
    case.write_early(&kura).unwrap();
    kura.block_store
        .lock()
        .append_block_batch_at(1, std::slice::from_ref(&case.paid), 0, None)
        .unwrap();
    kura.block_store.lock().flush_pending_fsync(true).unwrap();
    assert_eq!(
        kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
            .unwrap(),
        case.expected
    );
    assert_eq!(
        kura.block_store.lock().data_file_len().unwrap(),
        start + case.expected.len() as u64
    );
}

/// A failed sync can lose pages that a later sync reports as written.
#[test]
fn a_failed_early_body_sync_refuses_every_later_append() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::a_failed_early_body_sync_refuses_every_later_append",
    ) {
        return;
    }
    let case = EarlyPaid::new();
    let kura = case.store();
    kura.block_store.lock().fail_next_journal_sync = Some(FsyncTarget::Data);
    assert!(case.write_early(&kura).is_err());
    assert!(kura.block_store.lock().fail_next_journal_sync.is_none());
    assert!(
        case.append(&kura).is_err(),
        "an unconfirmed early body must refuse every later append"
    );
    // Only a new start may say what these journals hold. The marker never named the block.
    assert!(matches!(
        kura.exact_durable_blocks_count(),
        Err(Error::CanonicalStoragePoisoned)
    ));
    assert_eq!(kura.block_store.lock().commit_marker_count, 1);
}

/// The disk limit counts the block once, and exactly like an append without an early body.
#[test]
fn an_early_body_keeps_the_exact_disk_limit() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::an_early_body_keeps_the_exact_disk_limit",
    ) {
        return;
    }
    let case = EarlyPaid::new();
    let compared = case.compared();
    let mut kura = case.store();
    let start = case.start(&kura);
    let exact = canonical_storage_budget_base_for_test(&kura)
        + case.expected.len() as u64
        + BlockIndex::SIZE
        + SIZE_OF_BLOCK_HASH;

    // Close to the limit nothing is written early.
    Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact;
    case.write_early(&kura).unwrap();
    assert_eq!(kura.block_store.lock().data_file_len().unwrap(), start);

    Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = 0;
    case.write_early(&kura).unwrap();
    Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact - 1;
    let mut short = case.proposal(&kura, &compared);
    assert!(matches!(
        kura.check_storage_budget(&case.paid, Some(&mut short)),
        Err(Error::StorageBudgetExceeded { required, limit, .. })
            if required == exact && limit == exact - 1
    ));
    assert!(short.budgeted.is_none());
    Arc::get_mut(&mut kura).unwrap().max_disk_usage_bytes = exact;
    let mut funded = case.proposal(&kura, &compared);
    kura.check_storage_budget(&case.paid, Some(&mut funded))
        .unwrap();
    assert_eq!(
        funded.budgeted.as_ref().unwrap().frame_len(),
        case.expected.len() as u64
    );
    // The image stays behind the early body until the append has used it.
    assert!(funded.result.is_some());
    {
        let writer = kura.lock_block_store_for_write();
        kura.persist_block_at_height_while_locked(&case.paid, 2, &writer, Some(funded))
            .unwrap();
    }
    assert_eq!(kura.early_bodies_finished_for_testing(), 1);
    case.assert_appended(&kura);

    // The inline limit still decides between the data file and a sidecar.
    let inline = start + case.expected.len() as u64 + 2 * (BlockIndex::SIZE + SIZE_OF_BLOCK_HASH);
    for (limit, early) in [(inline, 1), (inline - 1, 0)] {
        let kura = case.store();
        case.write_early(&kura).unwrap();
        let proposal = case.proposal(&kura, &compared);
        let mut store = kura.block_store.lock();
        store
            .append_block_batch_at(1, std::slice::from_ref(&case.paid), limit, Some(proposal))
            .unwrap();
        store.flush_pending_fsync(true).unwrap();
        assert_eq!(store.early_bodies_finished, early);
        assert_eq!(store.read_block_index(1).unwrap().is_evicted(), early == 0);
        assert_eq!(
            store.data_file_len().unwrap(),
            start + early as u64 * case.expected.len() as u64
        );
        drop(store);
        assert_eq!(
            kura.canonical_block_wire_bytes_for_testing(nonzero!(2_usize))
                .unwrap(),
            case.expected
        );
    }
}

/// Readers keep their mapping while a body is written behind it and finished.
#[test]
fn an_early_body_leaves_the_data_mapping_alone() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::an_early_body_leaves_the_data_mapping_alone",
    ) {
        return;
    }
    let case = EarlyPaid::new();
    let kura = case.store();
    let start = case.start(&kura);
    let genesis = case.genesis.encode_wire().unwrap();
    let read = |start: u64, length: u64| {
        let mut store = kura.block_store.lock();
        let bytes = store.block_bytes(start, length).unwrap().to_vec();
        (bytes, current_data_mapping(&store))
    };
    let (bytes, mapping) = read(0, start);
    assert_eq!(bytes, genesis);
    case.write_early(&kura).unwrap();
    let (bytes, kept) = read(0, start);
    assert_eq!(bytes, genesis);
    assert!(Arc::ptr_eq(&mapping, &kept));
    assert!(kura.block_store.lock().block_bytes(start, 1).is_err());
    let (_, kept) = read(0, start);
    assert_eq!(case.append(&kura).unwrap(), 1);
    let (bytes, after) = read(0, start);
    assert_eq!(bytes, genesis);
    assert!(Arc::ptr_eq(&kept, &after));
    let (bytes, _) = read(start, case.expected.len() as u64);
    assert_eq!(bytes, case.expected);
}

/// A finality proof compares the published journals before and after it reads many blocks.
#[test]
fn an_early_body_does_not_interrupt_a_walk_over_published_blocks() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::an_early_body_does_not_interrupt_a_walk_over_published_blocks",
    ) {
        return;
    }
    let case = EarlyPaid::new();
    let kura = case.store();
    let image = || {
        kura.native_frame_read(1, case.genesis.hash())
            .unwrap()
            .unwrap()
    };
    let first = image();
    case.write_early(&kura).unwrap();
    assert!(
        first.same_journal_image(&image()),
        "unpublished bytes must not end a walk over published blocks"
    );
    kura.block_store.lock().withdraw_early_body().unwrap();
    assert!(first.same_journal_image(&image()));
    case.write_early(&kura).unwrap();
    assert_eq!(case.append(&kura).unwrap(), 1);
    assert!(
        !first.same_journal_image(&image()),
        "a published block ends the walk"
    );
}

/// The next start finds the data file as if no body had been written.
#[test]
fn a_clean_stop_cuts_off_an_unused_early_body() {
    if crate::unit_test_support::run_in_isolated_harness(
        "kura::tests::a_clean_stop_cuts_off_an_unused_early_body",
    ) {
        return;
    }
    let case = EarlyPaid::new();
    let kura = case.store();
    let start = case.start(&kura);
    case.write_early(&kura).unwrap();
    assert!(kura.block_store.lock().data_file_len().unwrap() > start);
    let shutdown = ShutdownSignal::new();
    shutdown.send();
    kura.receive_blocks_loop(&shutdown);
    {
        let mut store = kura.block_store.lock();
        assert!(store.early_body.is_none());
        assert_eq!(store.data_file_len().unwrap(), start);
    }
    assert_disk_usage_is_exact(&kura);
}
