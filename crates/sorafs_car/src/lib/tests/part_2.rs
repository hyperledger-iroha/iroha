#[test]
fn writer_respects_expected_roots() {
    use std::io::Cursor;

    let input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");
    let mut baseline = Cursor::new(Vec::new());
    let baseline_stats = CarWriter::new(&plan, &input)
        .expect("baseline writer")
        .write_to(&mut baseline)
        .expect("baseline write");
    let expected_root = baseline_stats.root_cids[0].clone();

    let writer = CarWriter::with_expected_roots(&plan, &input, vec![expected_root.clone()])
        .expect("writer with expected roots");

    let mut buffer = Cursor::new(Vec::new());
    let stats = writer.write_to(&mut buffer).expect("write");
    assert_eq!(stats.root_cids, vec![expected_root.clone()]);
    let data = buffer.into_inner();

    let header_offset = PRAGMA.len() + HEADER_LEN;
    let (header_len, len_bytes) = decode_uleb128(&data[header_offset..]);
    let header_start = header_offset + len_bytes;
    let header = &data[header_start..header_start + header_len as usize];

    let (map_len, consumed) = decode_cbor_map_len(header);
    assert_eq!(map_len, 2);
    let (key_roots, delta) = decode_cbor_text(&header[consumed..]);
    assert_eq!(key_roots, "roots");
    let offset = consumed + delta;
    let (root_count, delta) = decode_cbor_array_len(&header[offset..]);
    assert_eq!(root_count, 1);
    let offset = offset + delta;
    let (root_bytes, delta) = decode_cbor_bytes(&header[offset..]);
    assert_eq!(root_bytes.as_slice(), expected_root.as_slice());
    let offset = offset + delta;
    let (key_version, delta) = decode_cbor_text(&header[offset..]);
    assert_eq!(key_version, "version");
    let offset = offset + delta;
    let (version_value, delta) = decode_cbor_uint(&header[offset..]);
    assert_eq!(version_value, 1);
    let offset = offset + delta;
    assert_eq!(offset, header.len());
}

#[test]
fn ingest_plan_stream_matches_in_memory() {
    let input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");

    let mut store_mem = ChunkStore::with_profile(plan.chunk_profile);
    store_mem.ingest_plan(&input, &plan).expect("memory ingest");

    let mut store_stream = ChunkStore::with_profile(plan.chunk_profile);
    let mut cursor = Cursor::new(&input);
    store_stream
        .ingest_plan_stream(&plan, &mut cursor)
        .expect("stream ingest");

    assert_eq!(store_mem.payload_len(), store_stream.payload_len());
    assert_eq!(store_mem.payload_digest(), store_stream.payload_digest());
    assert_eq!(store_mem.por_tree().root(), store_stream.por_tree().root());
}

#[test]
fn directory_payload_sampling_matches_in_memory() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();
    let file_a = root.join("a.bin");
    let file_b = root.join("b.bin");
    fs::write(&file_a, b"hello world").expect("write a");
    fs::write(&file_b, vec![7u8; 8192]).expect("write b");

    let (plan, payload) = CarBuildPlan::from_directory(root).expect("plan directory");

    let mut store_mem = ChunkStore::with_profile(plan.chunk_profile);
    store_mem
        .ingest_plan(&payload, &plan)
        .expect("memory ingest");

    let mut dir_source_ingest = DirectoryPayload::new(root, &plan.files).expect("dir payload");
    let mut store_dir = ChunkStore::with_profile(plan.chunk_profile);
    store_dir
        .ingest_plan_source(&plan, &mut dir_source_ingest)
        .expect("directory ingest");

    assert_eq!(store_mem.por_tree().root(), store_dir.por_tree().root());

    let mut mem_source = InMemoryPayload::new(&payload);
    let mem_samples = store_dir
        .sample_leaves_with(5, 0x1234_5678, &mut mem_source)
        .expect("mem samples");

    let mut dir_source = DirectoryPayload::new(root, &plan.files).expect("dir payload");
    let dir_samples = store_dir
        .sample_leaves_with(5, 0x1234_5678, &mut dir_source)
        .expect("dir samples");

    assert_eq!(mem_samples.len(), dir_samples.len());
    for (mem, dir) in mem_samples.iter().zip(dir_samples.iter()) {
        assert_eq!(mem.0, dir.0);
        assert_eq!(mem.1.leaf_bytes, dir.1.leaf_bytes);
    }
}

#[test]
fn directory_payload_rejects_file_span_length_overflow() {
    let files = vec![
        FilePlan {
            path: vec!["first".to_owned()],
            first_chunk: 0,
            chunk_count: 0,
            size: u64::MAX,
        },
        FilePlan {
            path: vec!["second".to_owned()],
            first_chunk: 0,
            chunk_count: 0,
            size: 1,
        },
    ];
    let error = match DirectoryPayload::new(Path::new("."), &files) {
        Ok(_) => panic!("overflowing file spans must fail"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn file_payload_rejects_symlink_nonregular_swap_and_resize() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("payload");
    fs::write(&path, b"payload").expect("payload");
    let link = temp.path().join("link");
    symlink(&path, &link).expect("symlink");
    assert!(FilePayload::open(&link).is_err());
    assert!(FilePayload::open(temp.path()).is_err());
    let hardlink = temp.path().join("hardlink");
    fs::hard_link(&path, &hardlink).expect("hardlink");
    assert!(FilePayload::open(&path).is_err());
    fs::remove_file(&hardlink).expect("remove hardlink");

    let mut source = FilePayload::open(&path).expect("file payload");
    let mut bytes = [0u8; 7];
    source.read_exact(0, &mut bytes).expect("initial read");
    fs::remove_file(&path).expect("remove original");
    fs::write(&path, b"changed").expect("replacement");
    assert!(matches!(
        source.read_exact(0, &mut bytes),
        Err(ChunkStoreError::Io(_))
    ));

    let resize_path = temp.path().join("resize");
    fs::write(&resize_path, b"payload").expect("resize payload");
    let mut source = FilePayload::open(&resize_path).expect("file payload");
    let mut file = OpenOptions::new()
        .append(true)
        .open(&resize_path)
        .expect("append");
    file.write_all(b"!").expect("grow");
    file.sync_all().expect("sync");
    assert!(matches!(
        source.ensure_exhausted(7),
        Err(ChunkStoreError::Io(_))
    ));

    let truncate_path = temp.path().join("truncate");
    fs::write(&truncate_path, b"payload").expect("truncate payload");
    let mut source = FilePayload::open(&truncate_path).expect("file payload");
    OpenOptions::new()
        .write(true)
        .open(&truncate_path)
        .expect("open for truncation")
        .set_len(1)
        .expect("truncate");
    assert!(matches!(
        source.ensure_exhausted(7),
        Err(ChunkStoreError::Io(_))
    ));
}

#[test]
fn directory_payload_rejects_nonportable_paths_and_actual_size_mismatch() {
    let temp = tempdir().expect("tempdir");
    fs::write(temp.path().join("payload"), b"payload").expect("payload");
    let traversal = [FilePlan {
        path: vec!["..".to_owned(), "victim".to_owned()],
        first_chunk: 0,
        chunk_count: 0,
        size: 0,
    }];
    let error = DirectoryPayload::new(temp.path(), &traversal)
        .err()
        .expect("traversal rejected");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);

    let wrong_size = [FilePlan {
        path: vec!["payload".to_owned()],
        first_chunk: 0,
        chunk_count: 1,
        size: 1,
    }];
    let error = DirectoryPayload::new(temp.path(), &wrong_size)
        .err()
        .expect("size mismatch rejected");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn directory_payload_rejects_symlink_and_hardlink_sources() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().expect("tempdir");
    let victim = temp.path().join("victim");
    fs::write(&victim, b"payload").expect("victim");
    let symlink_path = temp.path().join("symlink");
    symlink(&victim, &symlink_path).expect("symlink");
    let symlink_plan = [FilePlan {
        path: vec!["symlink".to_owned()],
        first_chunk: 0,
        chunk_count: 1,
        size: 7,
    }];
    assert!(DirectoryPayload::new(temp.path(), &symlink_plan).is_err());

    let hardlink_path = temp.path().join("hardlink");
    fs::hard_link(&victim, &hardlink_path).expect("hardlink");
    let hardlink_plan = [FilePlan {
        path: vec!["hardlink".to_owned()],
        first_chunk: 0,
        chunk_count: 1,
        size: 7,
    }];
    assert!(DirectoryPayload::new(temp.path(), &hardlink_plan).is_err());
    assert_eq!(fs::read(&victim).expect("victim unchanged"), b"payload");

    let outside = tempdir().expect("outside");
    fs::write(outside.path().join("escaped"), b"payload").expect("outside payload");
    symlink(outside.path(), temp.path().join("escape-dir")).expect("ancestor symlink");
    let escaped_plan = [FilePlan {
        path: vec!["escape-dir".to_owned(), "escaped".to_owned()],
        first_chunk: 0,
        chunk_count: 1,
        size: 7,
    }];
    let error = DirectoryPayload::new(temp.path(), &escaped_plan)
        .err()
        .expect("ancestor escape rejected");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn directory_payload_detects_mutation_before_read_and_final_recheck() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("payload");
    fs::write(&path, b"payload").expect("payload");
    let files = [FilePlan {
        path: vec!["payload".to_owned()],
        first_chunk: 0,
        chunk_count: 1,
        size: 7,
    }];

    let mut source = DirectoryPayload::new(temp.path(), &files).expect("source");
    let replacement = temp.path().join("replacement");
    fs::write(&replacement, b"changed").expect("replacement");
    fs::remove_file(&path).expect("remove original");
    fs::rename(&replacement, &path).expect("replace source");
    let mut bytes = [0u8; 7];
    assert!(matches!(
        source.read_exact(0, &mut bytes),
        Err(ChunkStoreError::Io(_))
    ));

    fs::write(&path, b"payload").expect("restore payload");
    let mut source = DirectoryPayload::new(temp.path(), &files).expect("fresh source");
    source.read_exact(0, &mut bytes).expect("initial read");
    let mut file = OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("append handle");
    file.write_all(b"!").expect("append");
    file.sync_all().expect("sync mutation");
    assert!(matches!(
        source.ensure_exhausted(7),
        Err(ChunkStoreError::Io(_))
    ));
}

#[cfg(not(unix))]
#[test]
fn secure_file_backed_apis_fail_closed_on_unsupported_platforms() {
    let file_error = FilePayload::open(Path::new("payload"))
        .err()
        .expect("file payload unsupported");
    assert_eq!(file_error.kind(), io::ErrorKind::Unsupported);
    let directory_error = DirectoryPayload::new(Path::new("."), &[])
        .err()
        .expect("directory payload unsupported");
    assert_eq!(directory_error.kind(), io::ErrorKind::Unsupported);

    let plan = CarBuildPlan::single_file(b"payload").expect("plan");
    let mut sink = DirectoryChunkSink::new("chunks");
    assert!(matches!(
        sink.prepare(&plan),
        Err(ChunkStoreError::Io(error)) if error.kind() == io::ErrorKind::Unsupported
    ));
}

#[test]
fn chunk_fetch_specs_reflect_plan() {
    let input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");
    let specs = plan.try_chunk_fetch_specs().expect("fetch specs");
    assert_eq!(specs.len(), plan.chunks.len());
    for (idx, spec) in specs.iter().enumerate() {
        let chunk = &plan.chunks[idx];
        assert_eq!(spec.chunk_index, idx);
        assert_eq!(spec.offset, chunk.offset);
        assert_eq!(spec.length, chunk.length);
        assert_eq!(spec.digest, chunk.digest);
    }
}

#[test]
fn try_chunk_fetch_specs_rejects_invalid_plan_instead_of_returning_empty() {
    let input = sample_input();
    let mut plan = CarBuildPlan::single_file(&input).expect("plan");
    plan.chunks[0].offset = 1;
    assert!(matches!(
        plan.try_chunk_fetch_specs(),
        Err(CarPlanError::InvalidPlan(
            CarPlanValidationError::NonContiguousChunk { chunk_index: 0, .. }
        ))
    ));
}

#[test]
fn directory_car_emits_directory_root() {
    use std::io::Cursor;

    let files = vec![
        FileEntry {
            path: vec!["docs".to_string(), "index.html".to_string()],
            data: b"<html></html>".to_vec(),
        },
        FileEntry {
            path: vec!["docs".to_string(), "style.css".to_string()],
            data: b"body { background: #fff; }".to_vec(),
        },
    ];

    let (plan, payload) = CarBuildPlan::from_files(files).expect("plan");
    assert_eq!(plan.files.len(), 2);
    assert_eq!(
        plan.files[0].path,
        vec!["docs".to_string(), "index.html".to_string()]
    );
    assert_eq!(
        plan.files[1].path,
        vec!["docs".to_string(), "style.css".to_string()]
    );

    let writer = CarWriter::new(&plan, &payload).expect("writer");
    let mut buffer = Cursor::new(Vec::new());
    let stats = writer.write_to(&mut buffer).expect("write directory car");
    assert_eq!(stats.root_cids.len(), 1);

    let bytes = buffer.into_inner();

    let header_offset = PRAGMA.len() + HEADER_LEN;
    let data_offset = u64::from_le_bytes(
        bytes[PRAGMA.len() + 16..PRAGMA.len() + 24]
            .try_into()
            .unwrap(),
    );
    let data_size = u64::from_le_bytes(
        bytes[PRAGMA.len() + 24..PRAGMA.len() + 32]
            .try_into()
            .unwrap(),
    );
    assert_eq!(data_offset as usize, header_offset);

    let mut section_cid_map: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut cursor = header_offset;
    let (header_len, header_len_bytes) = decode_uleb128(&bytes[cursor..]);
    cursor += header_len_bytes + header_len as usize;
    let data_end = data_offset + data_size;
    while (cursor as u64) < data_end {
        let (section_len, len_bytes) = decode_uleb128(&bytes[cursor..]);
        cursor += len_bytes;
        let (cid_len, _) = decode_cid(&bytes[cursor..]);
        let cid_bytes = bytes[cursor..cursor + cid_len].to_vec();
        cursor += cid_len;
        let data_len = section_len as usize - cid_len;
        let data_slice = bytes[cursor..cursor + data_len].to_vec();
        cursor += data_len;
        section_cid_map.insert(cid_bytes, data_slice);
    }
    assert_eq!(cursor as u64, data_end);

    let root_cid = stats.root_cids[0].clone();
    let root_data = section_cid_map
        .get(&root_cid)
        .expect("root directory node present");

    let (root_entries, root_size) = parse_directory_node(root_data);
    assert_eq!(root_entries.len(), 1);
    assert_eq!(root_size as usize, payload.len());
    let docs_entry = &root_entries[0];
    assert_eq!(docs_entry.name, "docs");
    assert!(matches!(docs_entry.kind, DirectoryEntryKind::Directory));

    let docs_data = section_cid_map
        .get(&docs_entry.cid)
        .expect("docs directory node present");
    let (docs_entries, docs_size) = parse_directory_node(docs_data);
    assert_eq!(docs_entries.len(), 2);
    assert_eq!(
        docs_size as usize,
        plan.files.iter().map(|f| f.size as usize).sum::<usize>()
    );

    let mut names: Vec<_> = docs_entries.iter().map(|e| e.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["index.html", "style.css"]);
    for entry in docs_entries {
        assert!(matches!(entry.kind, DirectoryEntryKind::File));
        let size = plan
            .files
            .iter()
            .find(|f| f.path.last().unwrap() == &entry.name)
            .map(|f| f.size)
            .expect("matching file plan");
        assert_eq!(entry.size, size);
    }
}

fn decode_cid(data: &[u8]) -> (usize, u64) {
    let (version, consumed_version) = decode_uleb128(data);
    assert_eq!(version, 1, "expected CIDv1");
    let (codec, consumed_codec) = decode_uleb128(&data[consumed_version..]);
    let (mh_code, consumed_mh) = decode_uleb128(&data[consumed_version + consumed_codec..]);
    assert_eq!(mh_code, BLAKE3_256_MULTIHASH_CODE);
    let (digest_len, consumed_len) =
        decode_uleb128(&data[consumed_version + consumed_codec + consumed_mh..]);
    let total_len =
        consumed_version + consumed_codec + consumed_mh + consumed_len + digest_len as usize;
    (total_len, codec)
}

fn decode_cbor_len(expected_major: u8, data: &[u8]) -> (u64, usize) {
    assert!(!data.is_empty(), "insufficient CBOR data");
    let first = data[0];
    assert_eq!(first >> 5, expected_major, "unexpected CBOR major type");
    let additional = first & 0x1f;
    match additional {
        v @ 0..=23 => (v as u64, 1),
        24 => (data[1] as u64, 2),
        25 => (u16::from_be_bytes([data[1], data[2]]) as u64, 3),
        26 => (
            u32::from_be_bytes([data[1], data[2], data[3], data[4]]) as u64,
            5,
        ),
        27 => (
            u64::from_be_bytes([
                data[1], data[2], data[3], data[4], data[5], data[6], data[7], data[8],
            ]),
            9,
        ),
        31 => panic!("indefinite length CBOR not supported in tests"),
        _ => unreachable!("invalid CBOR additional info"),
    }
}

fn decode_cbor_map_len(data: &[u8]) -> (u64, usize) {
    decode_cbor_len(5, data)
}

fn decode_cbor_array_len(data: &[u8]) -> (u64, usize) {
    decode_cbor_len(4, data)
}

fn decode_cbor_uint(data: &[u8]) -> (u64, usize) {
    decode_cbor_len(0, data)
}

fn decode_cbor_text(data: &[u8]) -> (String, usize) {
    let (len, consumed) = decode_cbor_len(3, data);
    let start = consumed;
    let end = start + len as usize;
    let text = String::from_utf8(data[start..end].to_vec()).expect("valid UTF-8");
    (text, consumed + len as usize)
}

fn decode_cbor_bytes(data: &[u8]) -> (Vec<u8>, usize) {
    let (len, consumed) = decode_cbor_len(2, data);
    let start = consumed;
    let end = start + len as usize;
    (data[start..end].to_vec(), consumed + len as usize)
}

#[derive(Debug, Clone)]
struct DirEntryView {
    name: String,
    kind: DirectoryEntryKind,
    cid: Vec<u8>,
    size: u64,
}

fn parse_directory_node(data: &[u8]) -> (Vec<DirEntryView>, u64) {
    let mut idx = 0usize;
    let (map_len, consumed) = decode_cbor_map_len(&data[idx..]);
    assert_eq!(map_len, 4);
    idx += consumed;

    let (key_entries, consumed) = decode_cbor_text(&data[idx..]);
    assert_eq!(key_entries, "entries");
    idx += consumed;
    let (entries_len, consumed) = decode_cbor_array_len(&data[idx..]);
    idx += consumed;

    let mut entries = Vec::with_capacity(entries_len as usize);
    for _ in 0..entries_len {
        let (entry_map_len, consumed) = decode_cbor_map_len(&data[idx..]);
        assert_eq!(entry_map_len, 4);
        idx += consumed;

        let (name_key, consumed) = decode_cbor_text(&data[idx..]);
        assert_eq!(name_key, "name");
        idx += consumed;
        let (name_value, consumed) = decode_cbor_text(&data[idx..]);
        idx += consumed;

        let (cid_key, consumed) = decode_cbor_text(&data[idx..]);
        assert_eq!(cid_key, "cid");
        idx += consumed;
        let (cid_value, consumed) = decode_cbor_bytes(&data[idx..]);
        idx += consumed;

        let (kind_key, consumed) = decode_cbor_text(&data[idx..]);
        assert_eq!(kind_key, "kind");
        idx += consumed;
        let (kind_value, consumed) = decode_cbor_text(&data[idx..]);
        idx += consumed;
        let kind = match kind_value.as_str() {
            "file" => DirectoryEntryKind::File,
            "dir" => DirectoryEntryKind::Directory,
            other => panic!("unexpected directory entry kind {other}"),
        };

        let (size_key, consumed) = decode_cbor_text(&data[idx..]);
        assert_eq!(size_key, "size");
        idx += consumed;
        let (size_value, consumed) = decode_cbor_uint(&data[idx..]);
        idx += consumed;

        entries.push(DirEntryView {
            name: name_value,
            kind,
            cid: cid_value,
            size: size_value,
        });
    }

    let (key_size, consumed) = decode_cbor_text(&data[idx..]);
    assert_eq!(key_size, "size");
    idx += consumed;
    let (dir_size, consumed) = decode_cbor_uint(&data[idx..]);
    idx += consumed;

    let (key_type, consumed) = decode_cbor_text(&data[idx..]);
    assert_eq!(key_type, "type");
    idx += consumed;
    let (type_value, consumed) = decode_cbor_text(&data[idx..]);
    assert_eq!(type_value, DIR_NODE_TYPE);
    idx += consumed;

    let (key_version, consumed) = decode_cbor_text(&data[idx..]);
    assert_eq!(key_version, "version");
    idx += consumed;
    let (version_value, consumed) = decode_cbor_uint(&data[idx..]);
    assert_eq!(version_value, DAG_NODE_VERSION);
    idx += consumed;

    assert_eq!(idx, data.len());

    (entries, dir_size)
}

fn decode_uleb128(data: &[u8]) -> (u64, usize) {
    let mut value = 0u64;
    let mut shift = 0;
    for (idx, byte) in data.iter().enumerate() {
        let slice = (byte & 0x7F) as u64;
        value |= slice << shift;
        if byte & 0x80 == 0 {
            return (value, idx + 1);
        }
        shift += 7;
    }
    (value, data.len())
}
