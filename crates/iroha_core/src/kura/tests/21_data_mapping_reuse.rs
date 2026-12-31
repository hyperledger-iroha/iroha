// The block-data mapping across appends, rewrites, prunes and a refused mapping.

/// The live mapping of the data file. A second handle keeps it alive, so a later
/// mapping can never be mistaken for it.
fn current_data_mapping(store: &BlockStore) -> Arc<ReadOnlyMmap> {
    let MemoryMirror::Mapped(mapping) = store
        .data_mmap
        .as_ref()
        .expect("a block read leaves the data file mapped");
    Arc::clone(mapping)
}

/// Refuses every block-data mapping on this test thread until dropped.
struct DataMappingRefused;
impl DataMappingRefused {
    fn start() -> Self {
        FAIL_DATA_MMAP.set(true);
        Self
    }
}
impl Drop for DataMappingRefused {
    fn drop(&mut self) {
        FAIL_DATA_MMAP.set(false);
    }
}

#[test]
fn data_mapping_survives_an_append_that_extends_the_file() {
    let temp = TempDir::new().expect("temporary store");
    let mut store = BlockStore::new(temp.path());
    store
        .create_files_if_they_do_not_exist()
        .expect("initialize journals");
    let mut blocks = NativeBlocks::new();
    let first = blocks.next();
    let second = blocks.next();
    let first_wire = first.encode_wire().expect("encode first block");
    let second_wire = second.encode_wire().expect("encode second block");
    store
        .append_block_to_chain(&first)
        .expect("append first block");
    let first_index = store.read_block_index(0).expect("first index");
    assert_eq!(
        store
            .block_bytes(first_index.start, first_index.length)
            .expect("read first block"),
        first_wire.as_slice(),
    );
    let mapping = current_data_mapping(&store);
    let mapped_len = store.data_mmap_len;
    assert_eq!(mapped_len, first_index.start + first_index.length);

    store
        .append_block_to_chain(&second)
        .expect("append second block");
    assert!(
        Arc::ptr_eq(&mapping, &current_data_mapping(&store)),
        "an append that only extends the data file must keep the mapping"
    );
    assert_eq!(
        store
            .block_bytes(first_index.start, first_index.length)
            .expect("read first block again"),
        first_wire.as_slice(),
    );
    assert!(
        Arc::ptr_eq(&mapping, &current_data_mapping(&store)),
        "a read inside the mapped range must not map the file again"
    );
    assert_eq!(store.data_mmap_len, mapped_len);

    let second_index = store.read_block_index(1).expect("second index");
    assert_eq!(
        store
            .block_bytes(second_index.start, second_index.length)
            .expect("read second block"),
        second_wire.as_slice(),
    );
    assert!(
        !Arc::ptr_eq(&mapping, &current_data_mapping(&store)),
        "a read past the mapped range must map the longer file"
    );
    let data_len = store.data_file_len().expect("data file length");
    assert_eq!(store.data_mmap_len, data_len);
}

#[test]
fn data_mapping_survives_a_durable_kura_append() {
    let directory = TempDir::new().expect("temporary Kura root");
    let config = kura_config_for_dir(&directory, nonzero!(1_usize));
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("open Kura");
    establish_dummy_store_primary_anchor(&kura);
    let mut blocks = NativeBlocks::new();
    for _ in 0..3 {
        kura.store_block(blocks.next()).expect("store block");
    }
    // With one resident tail body, height two is read from the data file.
    let cold = kura
        .get_block(
            nonzero!(2_usize),
            &blocks.chain.state().view().execution_budget(),
        )
        .expect("completed storage read")
        .expect("second block is stored");
    let mapping = current_data_mapping(&kura.block_store.lock());

    kura.store_block(blocks.next())
        .expect("store the next block");
    assert!(
        Arc::ptr_eq(&mapping, &current_data_mapping(&kura.block_store.lock())),
        "a durable append must keep the mapping its readers already faulted in"
    );
    let again = kura
        .get_block(
            nonzero!(2_usize),
            &blocks.chain.state().view().execution_budget(),
        )
        .expect("completed storage read")
        .expect("second block is still stored");
    assert_eq!(again.hash(), cold.hash());
    assert!(
        Arc::ptr_eq(&mapping, &current_data_mapping(&kura.block_store.lock())),
        "a read of an old block after an append must reuse the mapping"
    );
}

#[test]
fn data_mapping_is_dropped_by_a_rewrite_of_a_stored_height() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = BlockStore::new(dir.path());
    store.create_files_if_they_do_not_exist().unwrap();
    let leader = checked_keypair();
    let block1: iroha_data_model::block::SharedSignedBlock =
        share_storage_fixture(ValidBlock::new_dummy(leader.private_key()).into());
    let block2: iroha_data_model::block::SharedSignedBlock = share_storage_fixture(
        ValidBlock::new_dummy_and_modify_header(leader.private_key(), |header| {
            header.set_prev_block_hash(Some(block1.hash()));
        })
        .into(),
    );
    store
        .append_block_batch(&[block1.clone(), block2.clone()])
        .unwrap();
    let first_index = store.read_block_index(0).unwrap();
    assert!(
        !store
            .block_bytes(first_index.start, first_index.length)
            .expect("map the data file")
            .is_empty()
    );
    assert!(store.data_mmap.is_some());

    let replacement: iroha_data_model::block::SharedSignedBlock = share_storage_fixture(
        ValidBlock::new_dummy_and_modify_header(leader.private_key(), |header| {
            header.set_prev_block_hash(Some(block1.hash()));
            header.set_view_change_index(header.view_change_index().saturating_add(1));
        })
        .into(),
    );
    assert_ne!(replacement.hash(), block2.hash(), "replacement must differ");
    store
        .append_block_batch_at(1, std::slice::from_ref(&replacement), 0, None)
        .unwrap();
    assert!(
        store.data_mmap.is_none(),
        "a rewrite of a stored height must drop the mapping before it writes"
    );
    let rewritten = store.read_block_index(1).unwrap();
    let bytes = store
        .block_bytes(rewritten.start, rewritten.length)
        .expect("read the replacement");
    assert_eq!(
        decode_framed_signed_block(bytes)
            .expect("decode the replacement")
            .hash(),
        replacement.hash()
    );
}

#[test]
fn data_mapping_is_dropped_by_a_prune() {
    let temp = TempDir::new().expect("temporary store");
    let mut store = BlockStore::new(temp.path());
    store
        .create_files_if_they_do_not_exist()
        .expect("initialize journals");
    let mut blocks = NativeBlocks::new();
    let first = blocks.next();
    store
        .append_block_to_chain(&first)
        .expect("append first block");
    store
        .append_block_to_chain(&blocks.next())
        .expect("append second block");
    let second_index = store.read_block_index(1).expect("second index");
    assert!(
        !store
            .block_bytes(second_index.start, second_index.length)
            .expect("map the data file")
            .is_empty()
    );
    assert!(store.data_mmap.is_some());

    store.prune(1).expect("prune the second block");
    assert!(
        store.data_mmap.is_none(),
        "a prune must drop the mapping before it cuts the data file"
    );
    let first_index = store.read_block_index(0).expect("first index");
    let first_wire = first.encode_wire().expect("encode first block");
    assert_eq!(
        store
            .block_bytes(first_index.start, first_index.length)
            .expect("read the retained block"),
        first_wire.as_slice(),
    );
    let data_len = store.data_file_len().expect("data file length");
    assert_eq!(store.data_mmap_len, data_len);
}

#[test]
fn data_mapping_is_dropped_when_an_append_overwrites_mapped_bytes() {
    let temp = TempDir::new().expect("temporary store");
    let mut store = BlockStore::new(temp.path());
    store
        .create_files_if_they_do_not_exist()
        .expect("initialize journals");
    let mut blocks = NativeBlocks::new();
    let first = blocks.next();
    let second = blocks.next();
    store
        .append_block_to_chain(&first)
        .expect("append first block");
    let first_index = store.read_block_index(0).expect("first index");
    let committed_end = first_index.start + first_index.length;
    // An abandoned append leaves bytes after the last committed block.
    store
        .write_block_data(committed_end, &[0xA5; 64])
        .expect("leave an unpublished tail");
    assert!(
        !store
            .block_bytes(first_index.start, first_index.length)
            .expect("map the file together with its tail")
            .is_empty()
    );
    assert_eq!(store.data_mmap_len, committed_end + 64);

    store
        .append_block_to_chain(&second)
        .expect("append over the tail");
    assert!(
        store.data_mmap.is_none(),
        "an append that overwrites mapped bytes must drop the mapping first"
    );
    let second_index = store.read_block_index(1).expect("second index");
    assert_eq!(second_index.start, committed_end);
    let second_wire = second.encode_wire().expect("encode second block");
    assert_eq!(
        store
            .block_bytes(second_index.start, second_index.length)
            .expect("read second block"),
        second_wire.as_slice(),
    );
}

#[test]
fn data_mapping_is_dropped_when_the_file_does_not_end_at_the_append_offset() {
    let temp = TempDir::new().expect("temporary store");
    let mut store = BlockStore::new(temp.path());
    store
        .create_files_if_they_do_not_exist()
        .expect("initialize journals");
    let mut blocks = NativeBlocks::new();
    let first = blocks.next();
    let second = blocks.next();
    store
        .append_block_to_chain(&first)
        .expect("append first block");
    let first_index = store.read_block_index(0).expect("first index");
    let committed_end = first_index.start + first_index.length;
    assert!(
        !store
            .block_bytes(first_index.start, first_index.length)
            .expect("map the committed file")
            .is_empty()
    );
    assert_eq!(store.data_mmap_len, committed_end);
    // The tail is written after the mapping was made, so the mapping ends before it.
    fs::OpenOptions::new()
        .append(true)
        .open(temp.path().join(DATA_FILE_NAME))
        .expect("open the data file")
        .write_all(&[0xA5; 64])
        .expect("leave an unpublished tail");

    store
        .append_block_to_chain(&second)
        .expect("append over the tail");
    assert!(
        store.data_mmap.is_none(),
        "only an append at the exact end of the file may keep the mapping"
    );
    let second_index = store.read_block_index(1).expect("second index");
    let second_wire = second.encode_wire().expect("encode second block");
    assert_eq!(
        store
            .block_bytes(second_index.start, second_index.length)
            .expect("read second block"),
        second_wire.as_slice(),
    );
}

#[test]
fn block_bytes_reads_only_the_requested_range_when_mapping_is_refused() {
    let temp = TempDir::new().expect("temporary store");
    let mut store = BlockStore::new(temp.path());
    store
        .create_files_if_they_do_not_exist()
        .expect("initialize journals");
    let mut blocks = NativeBlocks::new();
    let first = blocks.next();
    let second = blocks.next();
    let third = blocks.next();
    for block in [&first, &second, &third] {
        store.append_block_to_chain(block).expect("append block");
    }
    let second_index = store.read_block_index(1).expect("second index");
    let second_wire = second.encode_wire().expect("encode second block");
    let data_len = store.data_file_len().expect("data file length");
    assert!(data_len > second_index.length);

    let refused = DataMappingRefused::start();
    assert_eq!(
        store
            .block_bytes(second_index.start, second_index.length)
            .expect("read without a mapping"),
        second_wire.as_slice(),
    );
    assert!(
        store.data_mmap.is_none(),
        "a refused mapping must not be replaced by a copy of the data file"
    );
    assert_eq!(
        u64::try_from(store.read_scratch.len()).expect("scratch length"),
        second_index.length,
        "only the requested range is read into memory"
    );
    assert!(matches!(
        store.block_bytes(data_len, 1),
        Err(Error::CorruptedBlockRange {
            start,
            length: 1,
            data_len: reported,
        }) if start == data_len && reported == data_len
    ));
    drop(refused);

    assert_eq!(
        store
            .block_bytes(second_index.start, second_index.length)
            .expect("read through a mapping"),
        second_wire.as_slice(),
    );
    assert_eq!(
        store.data_mmap.as_ref().map(MemoryMirror::kind),
        Some(MemoryMirrorKind::MemoryMapped)
    );
}
