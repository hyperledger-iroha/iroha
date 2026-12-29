use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    fs,
    io::Cursor,
    rc::Rc,
};

use sorafs_chunker::fixtures::FixtureProfile;
use tempfile::tempdir;

use super::*;

#[derive(Debug)]
struct StoreSnapshot {
    profile: ChunkProfile,
    chunks: Vec<StoredChunk>,
    por_root: [u8; 32],
    payload_digest: [u8; 32],
    payload_len: u64,
    #[cfg(feature = "manifest")]
    pdp_hot_root: Option<[u8; 32]>,
    #[cfg(feature = "manifest")]
    pdp_segment_root: Option<[u8; 32]>,
}

impl StoreSnapshot {
    fn capture(store: &ChunkStore) -> Self {
        Self {
            profile: store.profile(),
            chunks: store.chunks().to_vec(),
            por_root: *store.por_tree().root(),
            payload_digest: *store.payload_digest().as_bytes(),
            payload_len: store.payload_len(),
            #[cfg(feature = "manifest")]
            pdp_hot_root: store.pdp_hot_root(),
            #[cfg(feature = "manifest")]
            pdp_segment_root: store.pdp_segment_root(),
        }
    }

    fn assert_unchanged(&self, store: &ChunkStore) {
        assert_eq!(store.profile(), self.profile);
        assert_eq!(store.chunks(), self.chunks);
        assert_eq!(store.por_tree().root(), &self.por_root);
        assert_eq!(store.payload_digest().as_bytes(), &self.payload_digest);
        assert_eq!(store.payload_len(), self.payload_len);
        #[cfg(feature = "manifest")]
        {
            assert_eq!(store.pdp_hot_root(), self.pdp_hot_root);
            assert_eq!(store.pdp_segment_root(), self.pdp_segment_root);
        }
    }
}

#[derive(Clone)]
struct ProbeSource {
    reads: Rc<Cell<usize>>,
}

impl PayloadSource for ProbeSource {
    fn read_exact(&mut self, _offset: u64, _buf: &mut [u8]) -> Result<(), ChunkStoreError> {
        self.reads.set(self.reads.get() + 1);
        Err(ChunkStoreError::Io(io::Error::other(
            "probe source must not be read",
        )))
    }
}

#[derive(Debug, Clone, Copy)]
enum ProbeSinkFailure {
    Never,
    Write(usize),
    Finish,
}

#[derive(Clone)]
struct ProbeSink {
    prepares: Rc<Cell<usize>>,
    writes: Rc<Cell<usize>>,
    finishes: Rc<Cell<usize>>,
    failure: ProbeSinkFailure,
}

impl ChunkSink for ProbeSink {
    type Output = ();

    fn prepare(&mut self, _plan: &CarBuildPlan) -> Result<(), ChunkStoreError> {
        self.prepares.set(self.prepares.get() + 1);
        Ok(())
    }

    fn write_chunk(
        &mut self,
        index: usize,
        _chunk: &CarChunk,
        _data: &[u8],
    ) -> Result<(), ChunkStoreError> {
        self.writes.set(self.writes.get() + 1);
        if matches!(self.failure, ProbeSinkFailure::Write(failed) if failed == index) {
            return Err(ChunkStoreError::Io(io::Error::other(
                "injected sink write failure",
            )));
        }
        Ok(())
    }

    fn finish(self) -> Result<Self::Output, ChunkStoreError> {
        self.finishes.set(self.finishes.get() + 1);
        if matches!(self.failure, ProbeSinkFailure::Finish) {
            return Err(ChunkStoreError::Io(io::Error::other(
                "injected sink finish failure",
            )));
        }
        Ok(())
    }
}

fn probe_sink(failure: ProbeSinkFailure) -> (ProbeSink, [Rc<Cell<usize>>; 3]) {
    let prepares = Rc::new(Cell::new(0));
    let writes = Rc::new(Cell::new(0));
    let finishes = Rc::new(Cell::new(0));
    (
        ProbeSink {
            prepares: Rc::clone(&prepares),
            writes: Rc::clone(&writes),
            finishes: Rc::clone(&finishes),
            failure,
        },
        [prepares, writes, finishes],
    )
}

fn reject_before_io(plan: &CarBuildPlan) -> ChunkStoreError {
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);
    let reads = Rc::new(Cell::new(0));
    let mut source = ProbeSource {
        reads: Rc::clone(&reads),
    };
    let (sink, counters) = probe_sink(ProbeSinkFailure::Never);
    let error = store
        .ingest_plan_source_with_sink(plan, &mut source, sink)
        .expect_err("malicious plan must fail preflight");
    assert_eq!(reads.get(), 0, "preflight failure read from source");
    assert_eq!(counters[0].get(), 0, "preflight failure prepared sink");
    assert_eq!(counters[1].get(), 0, "preflight failure wrote sink");
    assert_eq!(counters[2].get(), 0, "preflight failure finished sink");
    before.assert_unchanged(&store);
    error
}

#[test]
fn chunk_plan_digest_depends_on_ordered_chunk_metadata() {
    let first = CarChunk {
        offset: 0,
        length: 4,
        digest: [1; 32],
        taikai_segment_hint: None,
    };
    let second = CarChunk {
        offset: 4,
        length: 4,
        digest: [2; 32],
        taikai_segment_hint: None,
    };

    let digest = compute_chunk_plan_digest_sha3(&[first.clone(), second.clone()]);
    let repeated = compute_chunk_plan_digest_sha3(&[first.clone(), second.clone()]);
    let reordered = compute_chunk_plan_digest_sha3(&[second, first.clone()]);

    let mut content_changed = first;
    content_changed.digest[0] ^= 1;
    let content_changed = compute_chunk_plan_digest_sha3(&[
        content_changed,
        CarChunk {
            offset: 4,
            length: 4,
            digest: [2; 32],
            taikai_segment_hint: None,
        },
    ]);

    assert_eq!(digest, repeated);
    assert_ne!(digest, reordered);
    assert_ne!(digest, content_changed);
}

#[cfg(feature = "manifest")]
fn sample_manifest() -> DaManifestV1 {
    use iroha_data_model::{
        da::{
            manifest::{ChunkCommitment, ChunkRole},
            types::{
                BlobClass, BlobCodec, BlobDigest, ChunkDigest, DaRentQuote, ErasureProfile,
                ExtraMetadata, MetadataEntry, MetadataVisibility, RetentionPolicy, StorageTicketId,
            },
        },
        nexus::LaneId,
    };

    let chunk_digest = ChunkDigest::new([0xAA; 32]);
    let chunk = ChunkCommitment::new_with_role(0, 0, 8, chunk_digest, ChunkRole::Data, 0);
    let metadata = ExtraMetadata {
        items: vec![
            MetadataEntry::new(
                "taikai.event_id",
                b"demo-event".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                "taikai.stream_id",
                b"primary-stream".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                "taikai.rendition_id",
                b"main-1080p".to_vec(),
                MetadataVisibility::Public,
            ),
            MetadataEntry::new(
                "taikai.segment.sequence",
                b"42".to_vec(),
                MetadataVisibility::Public,
            ),
        ],
    };
    DaManifestV1 {
        version: DaManifestV1::VERSION,
        client_blob_id: BlobDigest::new([0x11; 32]),
        lane_id: LaneId::new(7),
        epoch: 1,
        blob_class: BlobClass::TaikaiSegment,
        codec: BlobCodec::new(String::from("custom.binary")),
        blob_hash: BlobDigest::new([0x22; 32]),
        chunk_root: BlobDigest::new([0x33; 32]),
        storage_ticket: StorageTicketId::new([0x44; 32]),
        total_size: 8,
        chunk_size: 8,
        total_stripes: 1,
        shards_per_stripe: 3,
        erasure_profile: ErasureProfile {
            data_shards: 2,
            parity_shards: 1,
            row_parity_stripes: 0,
            chunk_alignment: 1,
            fec_scheme: iroha_data_model::da::types::FecScheme::Rs12_10,
        },
        retention_policy: RetentionPolicy {
            hot_retention_secs: 10,
            cold_retention_secs: 20,
            required_replicas: 3,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
            governance_tag: iroha_data_model::da::types::GovernanceTag::new(String::from(
                "da.test",
            )),
        },
        rent_quote: DaRentQuote::default(),
        chunks: vec![chunk],
        ipa_commitment: BlobDigest::new([0x33; 32]),
        metadata,
        issued_at_unix: 123,
    }
}

#[cfg(feature = "manifest")]
#[test]
fn build_plan_from_da_manifest_matches_manifest() {
    use blake3::Hash as BlakeHash;

    let manifest = sample_manifest();
    let plan = build_plan_from_da_manifest(&manifest).expect("plan from manifest");
    assert_eq!(plan.content_length, manifest.total_size);
    assert_eq!(
        plan.payload_digest.as_bytes(),
        BlakeHash::from(*manifest.blob_hash.as_ref()).as_bytes()
    );
    assert_eq!(plan.chunks.len(), manifest.chunks.len());
    assert_eq!(plan.chunks[0].offset, manifest.chunks[0].offset);
    assert_eq!(plan.chunks[0].length, manifest.chunks[0].length);
    assert_eq!(
        plan.chunks[0].digest,
        *manifest.chunks[0].commitment.as_ref()
    );
    let hint = plan.chunks[0]
        .taikai_segment_hint
        .as_ref()
        .expect("taikai hint present");
    assert_eq!(hint.event, "demo-event");
    assert_eq!(hint.stream, "primary-stream");
    assert_eq!(hint.rendition, "main-1080p");
    assert_eq!(hint.sequence, 42);
    assert_eq!(plan.files.len(), 1);
    assert_eq!(plan.files[0].chunk_count, manifest.chunks.len());
    assert_eq!(plan.files[0].size, manifest.total_size);
}

#[cfg(feature = "manifest")]
#[test]
fn build_plan_from_da_manifest_uses_cache_hint_metadata() {
    use iroha_data_model::da::types::MetadataVisibility;

    let mut manifest = sample_manifest();
    let payload_digest = [0xAB; 32];
    let cache_hint = format!(
        "{{\"event\":\"demo-event\",\"stream\":\"primary-stream\",\"rendition\":\"main-1080p\",\"sequence\":42,\"payload_len\":4096,\"payload_blake3_hex\":\"{}\"}}",
        "ab".repeat(32)
    );
    manifest
        .metadata
        .items
        .push(iroha_data_model::da::types::MetadataEntry::new(
            META_TAIKAI_CACHE_HINT,
            cache_hint.into_bytes(),
            MetadataVisibility::Public,
        ));

    let plan = build_plan_from_da_manifest(&manifest).expect("plan from manifest");
    let hint = plan.chunks[0]
        .taikai_segment_hint
        .as_ref()
        .expect("hint present");
    assert_eq!(hint.payload_len, Some(4096));
    assert_eq!(hint.payload_digest, Some(payload_digest));
}

#[cfg(feature = "manifest")]
#[test]
fn build_plan_from_da_manifest_errors_on_missing_taikai_metadata() {
    let mut manifest = sample_manifest();
    manifest
        .metadata
        .items
        .retain(|entry| entry.key != "taikai.segment.sequence");

    let err = build_plan_from_da_manifest(&manifest).expect_err("missing metadata rejected");
    assert_eq!(
        err,
        PlanFromManifestError::MissingTaikaiMetadata("taikai.segment.sequence")
    );
}

#[cfg(feature = "manifest")]
#[test]
fn build_plan_from_da_manifest_errors_on_encrypted_taikai_metadata() {
    use iroha_data_model::da::types::MetadataEncryption;

    let mut manifest = sample_manifest();
    if let Some(entry) = manifest
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == META_TAIKAI_EVENT_ID)
    {
        entry.encryption = MetadataEncryption::ChaCha20Poly1305(Default::default());
    } else {
        panic!("taikai event id metadata entry missing");
    }

    let err = build_plan_from_da_manifest(&manifest).expect_err("encrypted metadata rejected");
    assert!(matches!(
        err,
        PlanFromManifestError::InvalidTaikaiMetadata { field, .. }
        if field == META_TAIKAI_EVENT_ID
    ));
}

#[cfg(feature = "manifest")]
#[test]
fn taikai_sequence_requires_exact_canonical_unsigned_decimal() {
    for invalid in [
        "",
        " 42",
        "42 ",
        "+42",
        "-1",
        "00",
        "042",
        "4_2",
        "18446744073709551616",
    ] {
        assert!(matches!(
            parse_canonical_taikai_sequence(invalid),
            Err(PlanFromManifestError::InvalidTaikaiMetadata {
                field: META_TAIKAI_SEGMENT_SEQUENCE,
                ..
            })
        ));
    }
    assert_eq!(parse_canonical_taikai_sequence("0").expect("zero"), 0);
    assert_eq!(
        parse_canonical_taikai_sequence("18446744073709551615").expect("u64 max"),
        u64::MAX
    );

    let mut manifest = sample_manifest();
    let sequence = manifest
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == META_TAIKAI_SEGMENT_SEQUENCE)
        .expect("sequence metadata");
    sequence.value = b" 42".to_vec();
    assert!(matches!(
        build_plan_from_da_manifest(&manifest),
        Err(PlanFromManifestError::InvalidTaikaiMetadata {
            field: META_TAIKAI_SEGMENT_SEQUENCE,
            ..
        })
    ));
}

#[cfg(feature = "manifest")]
#[test]
fn taikai_metadata_rejects_duplicate_and_oversized_fields() {
    let mut duplicate = sample_manifest();
    let event = duplicate
        .metadata
        .items
        .iter()
        .find(|entry| entry.key == META_TAIKAI_EVENT_ID)
        .expect("event metadata")
        .clone();
    duplicate.metadata.items.push(event);
    assert!(matches!(
        build_plan_from_da_manifest(&duplicate),
        Err(PlanFromManifestError::InvalidTaikaiMetadata {
            field: META_TAIKAI_EVENT_ID,
            ..
        })
    ));

    let mut oversized = sample_manifest();
    let event = oversized
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == META_TAIKAI_EVENT_ID)
        .expect("event metadata");
    event.value = vec![b'a'; TAIKAI_NAME_MAX_BYTES + 1];
    assert!(matches!(
        build_plan_from_da_manifest(&oversized),
        Err(PlanFromManifestError::InvalidTaikaiMetadata {
            field: META_TAIKAI_EVENT_ID,
            ..
        })
    ));
}

#[cfg(feature = "manifest")]
#[test]
fn manifest_plan_preflight_rejects_geometry_before_construction() {
    let mut manifest = sample_manifest();
    manifest.chunks[0].offset = 1;
    assert!(matches!(
        build_plan_from_da_manifest(&manifest),
        Err(PlanFromManifestError::InvalidPlan(
            CarPlanValidationError::NonContiguousChunk { chunk_index: 0, .. }
        ))
    ));

    let mut manifest = sample_manifest();
    manifest.total_size += 1;
    assert!(matches!(
        build_plan_from_da_manifest(&manifest),
        Err(PlanFromManifestError::InvalidPlan(
            CarPlanValidationError::ContentLengthMismatch { .. }
        ))
    ));

    let mut manifest = sample_manifest();
    manifest.chunk_size = CHUNK_STORE_MAX_CHUNK_BYTES + 1;
    assert!(matches!(
        build_plan_from_da_manifest(&manifest),
        Err(PlanFromManifestError::InvalidPlan(
            CarPlanValidationError::ChunkProfileTooLarge { .. }
        ))
    ));
}

#[cfg(feature = "manifest")]
#[test]
fn manifest_plan_heap_estimate_rejects_multiplicative_hint_bombs() {
    let hint = TaikaiSegmentHint {
        event: "e".repeat(1024),
        stream: "s".repeat(1024),
        rendition: "r".repeat(1024),
        ..TaikaiSegmentHint::default()
    };
    assert!(matches!(
        preflight_manifest_plan_heap(CAR_PLAN_MAX_CHUNKS, Some(&hint)),
        Err(PlanFromManifestError::EstimatedPlanHeapLimitExceeded { .. })
    ));
    assert!(matches!(
        preflight_manifest_plan_heap(usize::MAX, None),
        Err(PlanFromManifestError::EstimatedPlanHeapLimitExceeded { .. })
    ));
}

#[cfg(feature = "manifest")]
#[test]
fn build_plan_from_da_manifest_errors_on_invalid_chunks() {
    use iroha_data_model::da::types::{BlobDigest, RetentionPolicy};

    let mut manifest = sample_manifest();
    manifest.chunks.clear();
    assert_eq!(
        build_plan_from_da_manifest(&manifest),
        Err(PlanFromManifestError::EmptyChunks)
    );

    manifest.chunks = sample_manifest().chunks;
    manifest.chunk_size = 0;
    assert_eq!(
        build_plan_from_da_manifest(&manifest),
        Err(PlanFromManifestError::ZeroChunkSize)
    );

    // ensure other fields don't affect validation by restoring chunk size
    manifest.chunk_size = 8;
    manifest.total_size = 8;
    manifest.retention_policy = RetentionPolicy {
        hot_retention_secs: 1,
        cold_retention_secs: 2,
        required_replicas: 1,
        storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Hot,
        governance_tag: iroha_data_model::da::types::GovernanceTag::new(String::from("da.alt")),
    };
    manifest.client_blob_id = BlobDigest::new([0x55; 32]);
    let plan = build_plan_from_da_manifest(&manifest).expect("plan");
    assert_eq!(plan.chunks.len(), manifest.chunks.len());
}

#[test]
fn chunk_store_ingest_matches_fixture() {
    let vectors = FixtureProfile::SF1_V1.generate_vectors();
    let mut store = ChunkStore::new();
    store.ingest_bytes(&vectors.input).expect("ingest fixture");
    assert_eq!(
        store.payload_digest().as_bytes(),
        blake3::hash(&vectors.input).as_bytes()
    );
    let chunks = store.chunks();
    assert_eq!(chunks.len(), vectors.chunk_lengths.len());
    for (idx, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.offset as usize, vectors.chunk_offsets[idx]);
        assert_eq!(chunk.length as usize, vectors.chunk_lengths[idx]);
        assert_eq!(chunk.blake3, vectors.chunk_digests_blake3[idx]);
    }

    let por_tree = store.por_tree();
    assert!(!por_tree.is_empty(), "expected PoR tree for fixture data");
    assert_eq!(por_tree.chunks().len(), chunks.len());
    assert_eq!(por_tree.payload_len(), store.payload_len());

    let mut expected_chunk_roots = Vec::new();
    for (idx, chunk) in por_tree.chunks().iter().enumerate() {
        assert_eq!(chunk.chunk_index, idx);
        assert_eq!(chunk.offset, chunks[idx].offset);
        assert_eq!(chunk.length, chunks[idx].length);
        assert_eq!(chunk.chunk_digest, chunks[idx].blake3);

        let mut chunk_total = 0u64;
        let mut segment_roots = Vec::new();
        for segment in &chunk.segments {
            assert!(
                segment.length as usize <= POR_SEGMENT_SIZE,
                "segment exceeds 64 KiB window"
            );
            let mut segment_total = 0u64;
            let mut leaf_roots = Vec::new();
            for leaf in &segment.leaves {
                assert!(
                    leaf.length as usize <= POR_LEAF_SIZE,
                    "leaf exceeds 4 KiB window"
                );
                let start = leaf.offset as usize;
                let end = start + leaf.length as usize;
                let expected_leaf =
                    hash_leaf(leaf.flat_index, leaf.offset, &vectors.input[start..end]);
                assert_eq!(leaf.digest, expected_leaf);
                segment_total += leaf.length as u64;
                leaf_roots.push(leaf.digest);
            }
            assert_eq!(segment_total as u32, segment.length);
            let expected_segment = hash_segment(segment.offset, segment.length, &leaf_roots);
            assert_eq!(segment.digest, expected_segment);
            chunk_total += segment.length as u64;
            segment_roots.push(segment.digest);
        }
        assert_eq!(chunk_total as u32, chunk.length);
        let expected_chunk = hash_chunk(
            chunk.chunk_index as u64,
            chunk.offset,
            chunk.length,
            &chunk.chunk_digest,
            &segment_roots,
        );
        assert_eq!(chunk.root, expected_chunk);
        expected_chunk_roots.push(chunk.root);
    }

    let expected_levels =
        build_chunk_merkle_levels(&expected_chunk_roots).expect("build expected chunk tree");
    let expected_chunk_tree_root = expected_levels
        .last()
        .and_then(|level| level.first())
        .copied()
        .unwrap_or(expected_chunk_roots[0]);
    let expected_root = hash_root(
        store.payload_len(),
        expected_chunk_roots.len(),
        por_tree.leaf_count_u64(),
        &expected_chunk_tree_root,
    )
    .expect("hash expected PoR root");
    assert_eq!(por_tree.root(), &expected_root);
}

#[test]
fn chunk_store_persists_chunks_to_directory() {
    let payload = b"deterministic chunk sink payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut store = ChunkStore::with_profile(plan.chunk_profile);
    let base = tempdir().expect("temp dir");
    let dir = fs::canonicalize(base.path())
        .expect("canonical base")
        .join("chunks");

    let mut source = InMemoryPayload::new(payload);
    let output = store
        .ingest_plan_to_directory(&plan, &mut source, &dir)
        .expect("ingest directory");

    assert_eq!(output.total_bytes, plan.content_length);
    assert_eq!(output.records.len(), plan.chunks.len());
    assert_eq!(output.publication, DirectoryPublicationStatus::Durable);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        assert_eq!(
            fs::metadata(&dir)
                .expect("sink directory metadata")
                .permissions()
                .mode()
                & 0o077,
            0,
            "published sink directory must remain private"
        );
    }

    for record in &output.records {
        let chunk_path = dir.join(&record.file_name);
        let bytes = fs::read(&chunk_path).expect("chunk file");
        assert_eq!(bytes.len(), record.length as usize);
        assert_eq!(blake3::hash(&bytes).as_bytes(), &record.digest);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            assert_eq!(
                fs::metadata(&chunk_path)
                    .expect("chunk metadata")
                    .permissions()
                    .mode()
                    & 0o077,
                0,
                "persisted chunk must remain private"
            );
        }
    }

    assert_eq!(
        store.payload_digest().as_bytes(),
        blake3::hash(payload).as_bytes()
    );
}

#[test]
fn chunk_store_stream_persist_consumes_reader() {
    let payload = b"streamable payload for chunk sink".repeat(4);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let mut store = ChunkStore::with_profile(plan.chunk_profile);
    let base = tempdir().expect("dir");
    let dir = fs::canonicalize(base.path())
        .expect("canonical base")
        .join("chunks");
    let mut reader = Cursor::new(payload.clone());

    let output = store
        .ingest_plan_stream_to_directory(&plan, &mut reader, &dir)
        .expect("stream ingest");

    assert_eq!(output.total_bytes, plan.content_length);
    assert_eq!(output.records.len(), plan.chunks.len());
    assert_eq!(output.publication, DirectoryPublicationStatus::Durable);
    assert_eq!(reader.position(), payload.len() as u64);
}

#[test]
fn ingest_preflight_rejects_u32_max_chunk_before_allocation_or_io() {
    let payload = b"x";
    let mut plan = CarBuildPlan::single_file(payload).expect("plan");
    plan.chunks[0].length = u32::MAX;
    plan.content_length = u64::from(u32::MAX);

    let error = reject_before_io(&plan);
    assert!(matches!(
        error,
        ChunkStoreError::InvalidPlan(CarPlanValidationError::ChunkTooLarge {
            chunk_index: 0,
            length: u32::MAX,
            limit,
        }) if limit == ChunkProfile::DEFAULT.max_size as u32
    ));
}

#[test]
fn ingest_preflight_rejects_chunk_longer_than_declared_profile() {
    let payload = b"x";
    let mut plan = CarBuildPlan::single_file(payload).expect("plan");
    plan.chunk_profile = ChunkProfile {
        min_size: 1,
        target_size: 1,
        max_size: 1,
        break_mask: 1,
    };
    plan.chunks[0].length = 2;
    plan.content_length = 2;

    let error = reject_before_io(&plan);
    assert!(matches!(
        error,
        ChunkStoreError::InvalidPlan(CarPlanValidationError::ChunkTooLarge {
            chunk_index: 0,
            length: 2,
            limit: 1,
        })
    ));
}

#[test]
fn ingest_preflight_rejects_noncontiguous_offsets_before_io() {
    let payload = b"ab";
    let mut plan = CarBuildPlan::single_file(payload).expect("plan");
    plan.chunks[0].offset = 1;
    plan.content_length = 3;

    let error = reject_before_io(&plan);
    assert!(matches!(
        error,
        ChunkStoreError::InvalidPlan(CarPlanValidationError::NonContiguousChunk {
            chunk_index: 0,
            expected: 0,
            actual: 1
        })
    ));
}

#[test]
fn ingest_preflight_rejects_overflowing_chunk_range_before_io() {
    let payload = b"ab";
    let mut plan = CarBuildPlan::single_file(payload).expect("plan");
    plan.chunks.push(CarChunk {
        offset: u64::MAX - 1,
        length: 4,
        digest: [0; 32],
        taikai_segment_hint: None,
    });
    plan.content_length = u64::MAX;

    let error = reject_before_io(&plan);
    assert!(matches!(
        error,
        ChunkStoreError::InvalidPlan(CarPlanValidationError::ChunkRangeOverflow { chunk_index: 1 })
    ));
}

#[test]
fn ingest_preflight_rejects_zero_length_and_empty_plans_before_io() {
    let payload = b"x";
    let mut zero = CarBuildPlan::single_file(payload).expect("plan");
    zero.chunks[0].length = 0;
    assert!(matches!(
        reject_before_io(&zero),
        ChunkStoreError::InvalidPlan(CarPlanValidationError::ZeroLengthChunk { chunk_index: 0 })
    ));

    let mut empty = CarBuildPlan::single_file(payload).expect("plan");
    empty.chunks.clear();
    assert!(matches!(
        reject_before_io(&empty),
        ChunkStoreError::InvalidPlan(CarPlanValidationError::MissingChunks)
    ));
}

#[test]
fn ingest_preflight_rejects_content_length_mismatch_before_io() {
    let payload = b"payload";
    let mut plan = CarBuildPlan::single_file(payload).expect("plan");
    plan.content_length += 1;
    let error = reject_before_io(&plan);
    assert!(matches!(
        error,
        ChunkStoreError::InvalidPlan(CarPlanValidationError::ContentLengthMismatch { .. })
    ));
}

#[test]
fn short_read_preserves_preexisting_chunk_store_state() {
    let payload = b"replacement payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);
    let mut reader = Cursor::new(&payload[..payload.len() - 1]);

    let error = store
        .ingest_plan_stream(&plan, &mut reader)
        .expect_err("short read must fail");
    assert!(matches!(
        error,
        ChunkStoreError::UnexpectedEof { chunk_index: 0, .. }
    ));
    before.assert_unchanged(&store);
}

#[test]
fn trailing_stream_data_preserves_preexisting_chunk_store_state() {
    let payload = b"replacement payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);
    let mut with_trailer = payload.to_vec();
    with_trailer.extend_from_slice(b"attacker trailer");
    let mut reader = Cursor::new(with_trailer);

    let error = store
        .ingest_plan_stream(&plan, &mut reader)
        .expect_err("trailing data must fail");
    assert!(matches!(
        error,
        ChunkStoreError::LengthMismatch {
            expected,
            actual,
        } if expected == plan.content_length && actual == plan.content_length + 1
    ));
    before.assert_unchanged(&store);
}

#[test]
fn chunk_and_payload_digest_failures_preserve_preexisting_store_state() {
    let payload = b"replacement payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);

    let mut corrupted = payload.to_vec();
    corrupted[0] ^= 0xff;
    let mut source = InMemoryPayload::new(&corrupted);
    assert!(matches!(
        store.ingest_plan_source(&plan, &mut source),
        Err(ChunkStoreError::DigestMismatch { chunk_index: 0 })
    ));
    before.assert_unchanged(&store);

    let mut wrong_payload_digest = plan.clone();
    wrong_payload_digest.payload_digest = blake3::hash(b"wrong payload digest");
    let mut source = InMemoryPayload::new(payload);
    assert!(matches!(
        store.ingest_plan_source(&wrong_payload_digest, &mut source),
        Err(ChunkStoreError::PayloadDigestMismatch)
    ));
    before.assert_unchanged(&store);
}

#[test]
fn sink_write_and_finish_failures_preserve_preexisting_store_state() {
    let payload = b"replacement payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);

    let (sink, counters) = probe_sink(ProbeSinkFailure::Write(0));
    let mut source = InMemoryPayload::new(payload);
    assert!(matches!(
        store.ingest_plan_source_with_sink(&plan, &mut source, sink),
        Err(ChunkStoreError::Io(_))
    ));
    assert_eq!(counters[0].get(), 1);
    assert_eq!(counters[1].get(), 1);
    assert_eq!(counters[2].get(), 0);
    before.assert_unchanged(&store);

    let (sink, counters) = probe_sink(ProbeSinkFailure::Finish);
    let mut source = InMemoryPayload::new(payload);
    assert!(matches!(
        store.ingest_plan_source_with_sink(&plan, &mut source, sink),
        Err(ChunkStoreError::Io(_))
    ));
    assert_eq!(counters[0].get(), 1);
    assert_eq!(counters[1].get(), plan.chunks.len());
    assert_eq!(counters[2].get(), 1);
    before.assert_unchanged(&store);
}

#[test]
fn directory_sink_rejects_existing_directory_without_touching_it() {
    let base = tempdir().expect("base");
    let root = fs::canonicalize(base.path())
        .expect("canonical base")
        .join("chunks");
    fs::create_dir(&root).expect("old root");
    fs::write(root.join("sentinel"), b"old state").expect("old sentinel");

    let payload = b"abc";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut source = InMemoryPayload::new(payload);
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);

    assert!(matches!(
        store.ingest_plan_to_directory(&plan, &mut source, &root),
        Err(ChunkStoreError::Io(_))
    ));
    before.assert_unchanged(&store);
    assert_eq!(
        fs::read(root.join("sentinel")).expect("sentinel"),
        b"old state"
    );
    let staged = fs::read_dir(base.path())
        .expect("base listing")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(".sorafs-chunks."))
        .collect::<Vec<_>>();
    assert!(staged.is_empty(), "orphan staging paths: {staged:?}");
}

#[test]
fn directory_sink_detects_destination_collision_before_commit() {
    let base = tempdir().expect("base");
    let root = fs::canonicalize(base.path())
        .expect("canonical base")
        .join("chunks");
    let payload = b"payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut sink = DirectoryChunkSink::new(&root);
    sink.prepare(&plan).expect("prepare");
    sink.write_chunk(0, &plan.chunks[0], payload)
        .expect("staged chunk");

    fs::create_dir(&root).expect("attacker collision root");
    fs::write(root.join("sentinel"), b"attacker state").expect("sentinel");
    assert!(matches!(sink.finish(), Err(ChunkStoreError::Io(_))));
    assert_eq!(
        fs::read(root.join("sentinel")).expect("sentinel"),
        b"attacker state"
    );
}

#[test]
fn directory_sink_rejects_incomplete_and_malformed_direct_writes() {
    let base = tempdir().expect("base");
    let payload = b"validated payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");

    let canonical_base = fs::canonicalize(base.path()).expect("canonical base");
    let incomplete_root = canonical_base.join("incomplete");
    let mut incomplete = DirectoryChunkSink::new(&incomplete_root);
    incomplete.prepare(&plan).expect("prepare incomplete sink");
    assert!(matches!(
        incomplete.finish(),
        Err(ChunkStoreError::SinkIncomplete { .. })
    ));
    assert!(!incomplete_root.exists());

    let root = canonical_base.join("malformed");
    let mut sink = DirectoryChunkSink::new(&root);
    sink.prepare(&plan).expect("prepare sink");
    assert!(matches!(
        sink.write_chunk(1, &plan.chunks[0], payload),
        Err(ChunkStoreError::SinkChunkOrder {
            expected: 0,
            actual: 1
        })
    ));

    let mut wrong_metadata = plan.chunks[0].clone();
    wrong_metadata.offset = 1;
    assert!(matches!(
        sink.write_chunk(0, &wrong_metadata, payload),
        Err(ChunkStoreError::SinkChunkMetadataMismatch { chunk_index: 0 })
    ));
    assert!(matches!(
        sink.write_chunk(0, &plan.chunks[0], &payload[..payload.len() - 1]),
        Err(ChunkStoreError::SinkChunkLengthMismatch { chunk_index: 0, .. })
    ));
    let mut wrong_bytes = payload.to_vec();
    wrong_bytes[0] ^= 0xff;
    assert!(matches!(
        sink.write_chunk(0, &plan.chunks[0], &wrong_bytes),
        Err(ChunkStoreError::SinkChunkDigestMismatch { chunk_index: 0 })
    ));
    sink.write_chunk(0, &plan.chunks[0], payload)
        .expect("valid chunk after rejected attempts");
    sink.finish().expect("complete sink");
    assert_eq!(
        fs::read(root.join("chunk_00000.bin")).expect("published chunk"),
        payload
    );
}

#[test]
fn directory_sink_rechecks_staged_chunk_before_publication() {
    let base = tempdir().expect("base");
    let root = fs::canonicalize(base.path())
        .expect("canonical base")
        .join("chunks");
    let payload = b"payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut sink = DirectoryChunkSink::new(&root);
    sink.prepare(&plan).expect("prepare");
    sink.write_chunk(0, &plan.chunks[0], payload)
        .expect("write chunk");
    let staging = sink.staging_root.clone().expect("staging");
    fs::write(staging.join("chunk_00000.bin"), b"tamper!").expect("tamper staged chunk");
    assert!(matches!(
        sink.finish(),
        Err(ChunkStoreError::SinkChunkDigestMismatch { chunk_index: 0 })
    ));
    assert!(!root.exists());
}

#[test]
fn post_rename_failures_return_non_retryable_published_outcome() {
    for (name, fault) in [
        ("identity", DirectoryCommitFault::PostRenameIdentity),
        ("parent-sync", DirectoryCommitFault::ParentSync),
    ] {
        let base = tempdir().expect("base");
        let root = fs::canonicalize(base.path())
            .expect("canonical base")
            .join(name);
        let payload = b"published payload";
        let plan = CarBuildPlan::single_file(payload).expect("plan");
        let mut sink = DirectoryChunkSink::new(&root);
        sink.commit_fault = Some(fault);
        let mut source = InMemoryPayload::new(payload);
        let mut store = ChunkStore::new();
        store.ingest_bytes(b"old").expect("seed store");

        let output = store
            .ingest_plan_source_with_sink(&plan, &mut source, sink)
            .expect("published outcome is successful");
        assert_eq!(
            output.publication,
            DirectoryPublicationStatus::PublishedButDurabilityUncertain
        );
        assert_eq!(store.payload_digest(), &blake3::hash(payload));
        assert_eq!(
            fs::read(root.join("chunk_00000.bin")).expect("published chunk"),
            payload
        );

        let after = StoreSnapshot::capture(&store);
        let mut source = InMemoryPayload::new(payload);
        assert!(matches!(
            store.ingest_plan_to_directory(&plan, &mut source, &root),
            Err(ChunkStoreError::Io(_))
        ));
        after.assert_unchanged(&store);
    }
}

#[test]
fn atomic_chunk_write_ignores_predictable_partial_collision() {
    let dir = tempdir().expect("dir");
    let output = dir.path().join("chunk.bin");
    let stale_partial = dir.path().join("chunk.bin.partial");
    let victim = dir.path().join("victim");
    fs::write(&victim, b"victim").expect("victim");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&victim, &stale_partial).expect("partial symlink");
    #[cfg(not(unix))]
    fs::write(&stale_partial, b"collision").expect("partial collision");

    DirectoryChunkSink::write_atomic(&output, b"new chunk").expect("atomic write");
    assert_eq!(fs::read(&output).expect("output"), b"new chunk");
    assert_eq!(fs::read(&victim).expect("victim"), b"victim");
    assert!(fs::symlink_metadata(&stale_partial).is_ok());
    let random_partials = fs::read_dir(dir.path())
        .expect("listing")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(".chunk.bin.") && name.ends_with(".partial"))
        .collect::<Vec<_>>();
    assert!(
        random_partials.is_empty(),
        "orphan random partials: {random_partials:?}"
    );
}

#[test]
fn atomic_chunk_write_rejects_existing_file_collision() {
    let dir = tempdir().expect("dir");
    let output = dir.path().join("chunk.bin");
    fs::write(&output, b"old chunk").expect("old chunk");
    assert!(matches!(
        DirectoryChunkSink::write_atomic(&output, b"new chunk"),
        Err(ChunkStoreError::Io(_))
    ));
    assert_eq!(fs::read(&output).expect("output"), b"old chunk");
}

#[cfg(unix)]
#[test]
fn atomic_chunk_write_rejects_symlink_and_hardlink_destinations() {
    use std::os::unix::fs::symlink;

    let dir = tempdir().expect("dir");
    let victim = dir.path().join("victim");
    fs::write(&victim, b"victim").expect("victim");

    let symlink_path = dir.path().join("symlink-chunk");
    symlink(&victim, &symlink_path).expect("symlink");
    assert!(matches!(
        DirectoryChunkSink::write_atomic(&symlink_path, b"attack"),
        Err(ChunkStoreError::Io(_))
    ));
    assert_eq!(fs::read(&victim).expect("victim"), b"victim");

    let hardlink_path = dir.path().join("hardlink-chunk");
    fs::hard_link(&victim, &hardlink_path).expect("hard link");
    assert!(matches!(
        DirectoryChunkSink::write_atomic(&hardlink_path, b"attack"),
        Err(ChunkStoreError::Io(_))
    ));
    assert_eq!(fs::read(&victim).expect("victim"), b"victim");
}

#[cfg(unix)]
#[test]
fn directory_sink_rejects_symlink_root_without_touching_target() {
    use std::os::unix::fs::symlink;

    let base = tempdir().expect("base");
    let canonical_base = fs::canonicalize(base.path()).expect("canonical base");
    let victim = canonical_base.join("victim");
    fs::create_dir(&victim).expect("victim directory");
    fs::write(victim.join("sentinel"), b"victim").expect("sentinel");
    let root = canonical_base.join("chunks");
    symlink(&victim, &root).expect("root symlink");

    let payload = b"payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut source = InMemoryPayload::new(payload);
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing store state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);
    assert!(matches!(
        store.ingest_plan_to_directory(&plan, &mut source, &root),
        Err(ChunkStoreError::Io(_))
    ));
    before.assert_unchanged(&store);
    assert_eq!(
        fs::read(victim.join("sentinel")).expect("sentinel"),
        b"victim"
    );
}

#[cfg(unix)]
#[test]
fn directory_sink_detects_staging_symlink_replacement_without_following_it() {
    use std::os::unix::fs::symlink;

    let base = tempdir().expect("base");
    let canonical_base = fs::canonicalize(base.path()).expect("canonical base");
    let root = canonical_base.join("chunks");
    let victim = canonical_base.join("victim");
    fs::create_dir(&victim).expect("victim directory");
    fs::write(victim.join("sentinel"), b"victim").expect("sentinel");
    let payload = b"payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut sink = DirectoryChunkSink::new(&root);
    sink.prepare(&plan).expect("prepare");
    let staging = sink.staging_root.clone().expect("staging path");
    let displaced = canonical_base.join("displaced-staging");
    fs::rename(&staging, &displaced).expect("displace staging");
    symlink(&victim, &staging).expect("replace staging with symlink");

    assert!(matches!(
        sink.write_chunk(0, &plan.chunks[0], payload),
        Err(ChunkStoreError::Io(_))
    ));
    drop(sink);
    assert_eq!(
        fs::read(victim.join("sentinel")).expect("sentinel"),
        b"victim"
    );
    assert!(
        fs::symlink_metadata(&staging)
            .expect("replacement remains")
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn directory_sink_rejects_symlinked_intermediate_parent() {
    use std::os::unix::fs::symlink;

    let base = tempdir().expect("base");
    let canonical_base = fs::canonicalize(base.path()).expect("canonical base");
    let outside = tempdir().expect("outside");
    let outside_path = fs::canonicalize(outside.path()).expect("canonical outside");
    symlink(&outside_path, canonical_base.join("linked-parent")).expect("parent symlink");
    let root = canonical_base.join("linked-parent").join("chunks");
    let plan = CarBuildPlan::single_file(b"payload").expect("plan");
    let mut sink = DirectoryChunkSink::new(&root);
    assert!(matches!(sink.prepare(&plan), Err(ChunkStoreError::Io(_))));
    assert!(!outside_path.join("chunks").exists());
}

#[cfg(unix)]
#[test]
fn directory_sink_detects_concurrent_parent_swap_before_write() {
    let base = tempdir().expect("base");
    let canonical_base = fs::canonicalize(base.path()).expect("canonical base");
    let parent = canonical_base.join("parent");
    fs::create_dir(&parent).expect("parent");
    let root = parent.join("chunks");
    let payload = b"payload";
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut sink = DirectoryChunkSink::new(&root);
    sink.prepare(&plan).expect("prepare");

    let displaced = canonical_base.join("displaced-parent");
    fs::rename(&parent, &displaced).expect("displace parent");
    fs::create_dir(&parent).expect("replacement parent");
    fs::write(parent.join("sentinel"), b"replacement").expect("sentinel");
    assert!(matches!(
        sink.write_chunk(0, &plan.chunks[0], payload),
        Err(ChunkStoreError::Io(_))
    ));
    assert_eq!(
        fs::read(parent.join("sentinel")).expect("sentinel"),
        b"replacement"
    );

    fs::remove_dir_all(&parent).expect("remove replacement");
    fs::rename(&displaced, &parent).expect("restore parent");
    drop(sink);
    assert!(!root.exists());
}

#[test]
fn por_proof_verification_succeeds() {
    let vectors = FixtureProfile::SF1_V1.generate_vectors();
    let mut store = ChunkStore::new();
    store.ingest_bytes(&vectors.input).expect("ingest fixture");
    let tree = store.por_tree();
    let proof = tree
        .try_prove_leaf(0, 0, 0, &vectors.input)
        .expect("proof construction")
        .expect("proof for first leaf");
    assert!(proof.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.leaf_bytes[0] ^= 0xFF;
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.leaf_length = tampered.leaf_length.saturating_add(1);
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.leaf_offset = tampered.leaf_offset.saturating_add(1);
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.segment_length = tampered.segment_length.saturating_add(1);
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.segment_leaves.push([0x55; 32]);
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.leaf_count = tampered.leaf_count.saturating_add(1);
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof.clone();
    tampered.leaf_index_flat = if tampered.leaf_count > 1 {
        (tampered.leaf_index_flat + 1) % tampered.leaf_count
    } else {
        tampered.leaf_count
    };
    assert!(!tampered.verify(tree.root()));

    let mut tampered = proof;
    tampered.chunk_count = tampered.chunk_count.saturating_add(1);
    assert!(!tampered.verify(tree.root()));
}

#[test]
fn por_proof_above_legacy_chunk_cap_is_logarithmic_and_roundtrips() {
    const CHUNK_COUNT: usize = 2_049;
    let payload = (0..CHUNK_COUNT)
        .map(|index| u8::try_from(index % 251).expect("fixture byte"))
        .collect::<Vec<_>>();
    let chunks = payload
        .iter()
        .enumerate()
        .map(|(index, byte)| StoredChunk {
            offset: u64::try_from(index).expect("fixture offset"),
            length: 1,
            blake3: blake3::hash(core::slice::from_ref(byte)).into(),
        })
        .collect::<Vec<_>>();
    let tree = PorMerkleTree::try_from_payload(&payload, &chunks)
        .expect("build PoR tree above the retired 2,048-chunk cap");
    let proof = tree
        .try_prove_leaf(CHUNK_COUNT - 1, 0, 0, &payload)
        .expect("construct proof")
        .expect("last chunk proof");
    assert_eq!(proof.chunk_count, CHUNK_COUNT as u64);
    assert_eq!(proof.chunk_merkle_path.len(), 12);
    assert!(proof.verify(tree.root()));

    let encoded = por_json::proof_to_value(&proof);
    let decoded = por_json::proof_from_value(&encoded).expect("roundtrip canonical proof JSON");
    assert_eq!(decoded, proof);
    assert!(decoded.verify(tree.root()));
}

#[test]
fn por_direct_construction_enforces_canonical_chunk_bounds_before_work() {
    assert!(matches!(
        ensure_por_chunk_count(CAR_PLAN_MAX_CHUNKS + 1),
        Err(ChunkStoreError::InvalidPlan(
            CarPlanValidationError::TooManyChunks {
                count,
                maximum: CAR_PLAN_MAX_CHUNKS,
            }
        )) if count == CAR_PLAN_MAX_CHUNKS + 1
    ));

    let mut payload = vec![0x5a; CHUNK_STORE_MAX_CHUNK_BYTES as usize];
    let canonical_chunk = StoredChunk {
        offset: 0,
        length: CHUNK_STORE_MAX_CHUNK_BYTES,
        blake3: blake3::hash(&payload).into(),
    };
    let tree = PorMerkleTree::try_from_payload(&payload, core::slice::from_ref(&canonical_chunk))
        .expect("the exact canonical chunk ceiling is accepted");
    let proof = tree
        .try_prove_leaf(0, 0, 0, &payload)
        .expect("construct proof at chunk ceiling")
        .expect("one proof");
    assert!(proof.verify(tree.root()));

    payload.push(0x5b);
    let oversized_chunk = StoredChunk {
        offset: 0,
        length: CHUNK_STORE_MAX_CHUNK_BYTES + 1,
        blake3: [0; 32],
    };
    assert!(matches!(
        PorMerkleTree::try_from_payload(&payload, &[oversized_chunk]),
        Err(ChunkStoreError::ChunkLengthTooLarge {
            length,
            limit: CHUNK_STORE_MAX_CHUNK_BYTES,
        }) if length == CHUNK_STORE_MAX_CHUNK_BYTES as usize + 1
    ));

    let mut oversized_proof = proof;
    oversized_proof.chunk_length = CHUNK_STORE_MAX_CHUNK_BYTES + 1;
    assert!(!oversized_proof.verify(tree.root()));
}

#[test]
fn por_sampling_is_deterministic_and_unique() {
    let vectors = FixtureProfile::SF1_V1.generate_vectors();
    let mut store = ChunkStore::new();
    store.ingest_bytes(&vectors.input).expect("ingest fixture");
    let samples_a = store
        .sample_leaves(8, 12345, &vectors.input)
        .expect("sample leaves");
    let samples_b = store
        .sample_leaves(8, 12345, &vectors.input)
        .expect("sample leaves");
    assert_eq!(samples_a, samples_b, "sampling should be deterministic");
    let total_leaves = store.por_leaf_count();
    assert_eq!(samples_a.len(), 8.min(total_leaves));
    let mut seen = HashSet::new();
    for (flat, proof) in samples_a {
        assert!(seen.insert(flat), "duplicate flat leaf index {flat}");
        assert!(proof.verify(store.por_tree().root()));
        let (chunk_idx, segment_idx, leaf_idx) = store
            .por_tree()
            .leaf_path(flat)
            .expect("flat index resolves");
        assert_eq!(proof.chunk_index, chunk_idx);
        assert_eq!(proof.segment_index, segment_idx);
        assert_eq!(proof.leaf_index, leaf_idx);
    }
}

#[test]
fn por_sampling_collision_resolution_is_deterministic_and_bounded() {
    let leaf_count = 5u64;
    let collision_seed = (0u64..)
        .find(|seed| {
            let first = splitmix64(*seed);
            let second = splitmix64(first);
            first % leaf_count == second % leaf_count
        })
        .expect("small population has a reduced SplitMix collision");
    let first_candidate = splitmix64(collision_seed) % leaf_count;
    let expected_second = (first_candidate + 1) % leaf_count;
    let samples = PorSampleIndices::new(leaf_count, 5, collision_seed)
        .expect("build bounded sample schedule")
        .collect::<Vec<_>>();
    assert_eq!(samples[0], first_candidate);
    assert_eq!(samples[1], expected_second);
    assert_eq!(samples.len(), 5);
    assert_eq!(samples.iter().copied().collect::<HashSet<_>>().len(), 5);
    assert_eq!(
        PorSampleIndices::new(leaf_count, 500, collision_seed)
            .expect("request truncates to population")
            .count(),
        5
    );
}

#[test]
fn sampling_truncates_to_leaf_count() {
    let vectors = FixtureProfile::SF1_V1.generate_vectors();
    let mut store = ChunkStore::new();
    store.ingest_bytes(&vectors.input).expect("ingest fixture");
    let total = store.por_leaf_count();
    let samples = store
        .sample_leaves(total + 10, 7, &vectors.input)
        .expect("sample leaves");
    assert_eq!(samples.len(), total);
}

#[test]
fn por_tree_empty_payload() {
    let mut store = ChunkStore::new();
    store.ingest_bytes(&[]).expect("ingest empty payload");
    let tree = store.por_tree();
    assert!(tree.is_empty());
    assert_eq!(tree.root(), &[0u8; 32]);
}

#[test]
fn por_try_from_payload_rejects_gap_overlap_and_digest_mismatch() {
    let payload = b"abcdefgh";
    let first_digest: [u8; 32] = blake3::hash(&payload[..4]).into();
    let second_digest: [u8; 32] = blake3::hash(&payload[4..]).into();
    let first = StoredChunk {
        offset: 0,
        length: 4,
        blake3: first_digest,
    };
    let second = StoredChunk {
        offset: 4,
        length: 4,
        blake3: second_digest,
    };
    PorMerkleTree::try_from_payload(payload, &[first.clone(), second.clone()])
        .expect("canonical two-chunk tree");

    let mut gap = second.clone();
    gap.offset = 5;
    assert!(matches!(
        PorMerkleTree::try_from_payload(payload, &[first.clone(), gap]),
        Err(ChunkStoreError::PorInvariant { .. })
    ));

    let mut overlap = second.clone();
    overlap.offset = 3;
    assert!(matches!(
        PorMerkleTree::try_from_payload(payload, &[first.clone(), overlap]),
        Err(ChunkStoreError::PorInvariant { .. })
    ));

    let mut wrong_digest = second;
    wrong_digest.blake3[0] ^= 0xff;
    assert!(matches!(
        PorMerkleTree::try_from_payload(payload, &[first, wrong_digest]),
        Err(ChunkStoreError::DigestMismatch { chunk_index: 1 })
    ));
}

#[test]
fn por_try_from_payload_rejects_empty_inventory_mismatches() {
    assert_eq!(
        PorMerkleTree::try_from_payload(&[], &[]).expect("canonical empty tree"),
        PorMerkleTree::empty()
    );
    assert!(matches!(
        PorMerkleTree::try_from_payload(b"x", &[]),
        Err(ChunkStoreError::PorInvariant { .. })
    ));
    let chunk = StoredChunk {
        offset: 0,
        length: 1,
        blake3: blake3::hash(b"x").into(),
    };
    assert!(matches!(
        PorMerkleTree::try_from_payload(&[], &[chunk]),
        Err(ChunkStoreError::PorInvariant { .. })
    ));
}

#[test]
fn por_try_from_chunks_rejects_malformed_geometry_and_root_vectors() {
    let payload = vec![0x5a; POR_SEGMENT_SIZE + POR_LEAF_SIZE + 1];
    let chunk = StoredChunk {
        offset: 0,
        length: u32::try_from(payload.len()).expect("test payload fits u32"),
        blake3: blake3::hash(&payload).into(),
    };
    let tree = PorMerkleTree::try_from_payload(&payload, &[chunk]).expect("canonical tree");
    let chunks = tree.chunks.clone();
    let roots = chunks.iter().map(|entry| entry.root).collect::<Vec<_>>();

    let mut mismatched_roots = roots.clone();
    mismatched_roots[0][0] ^= 0xff;
    assert!(matches!(
        PorMerkleTree::try_from_chunks(chunks.clone(), mismatched_roots, tree.payload_len),
        Err(ChunkStoreError::PorInvariant { .. })
    ));
    assert!(matches!(
        PorMerkleTree::try_from_chunks(chunks.clone(), Vec::new(), tree.payload_len),
        Err(ChunkStoreError::PorInvariant { .. })
    ));

    let mut segment_gap = chunks.clone();
    segment_gap[0].segments[1].offset += 1;
    assert!(matches!(
        PorMerkleTree::try_from_chunks(segment_gap, roots.clone(), tree.payload_len),
        Err(ChunkStoreError::PorInvariant { .. })
    ));

    let mut leaf_overlap = chunks.clone();
    leaf_overlap[0].segments[0].leaves[1].offset -= 1;
    assert!(matches!(
        PorMerkleTree::try_from_chunks(leaf_overlap, roots.clone(), tree.payload_len),
        Err(ChunkStoreError::PorInvariant { .. })
    ));

    let mut reordered_flat_index = chunks.clone();
    reordered_flat_index[0].segments[0].leaves[0].flat_index += 1;
    assert!(matches!(
        PorMerkleTree::try_from_chunks(reordered_flat_index, roots.clone(), tree.payload_len),
        Err(ChunkStoreError::PorInvariant { .. })
    ));

    let mut forged_segment = chunks;
    forged_segment[0].segments[0].digest[0] ^= 0xff;
    assert!(matches!(
        PorMerkleTree::try_from_chunks(forged_segment, roots, tree.payload_len),
        Err(ChunkStoreError::PorInvariant { .. })
    ));
}

#[test]
fn por_chunk_builder_rejects_absolute_offset_overflow() {
    let payload = vec![0x11; POR_LEAF_SIZE + 1];
    let length = u32::try_from(payload.len()).expect("test payload fits u32");
    assert!(matches!(
        PorMerkleTree::build_chunk_tree_from_bytes(
            0,
            u64::MAX,
            length,
            blake3::hash(&payload).into(),
            0,
            &payload,
        ),
        Err(ChunkStoreError::PorInvariant { .. })
    ));
}

#[test]
fn por_sampling_propagates_payload_read_failures() {
    let payload = b"non-empty PoR sampling payload";
    let mut store = ChunkStore::new();
    store.ingest_bytes(payload).expect("ingest payload");
    assert!(matches!(
        store.sample_leaves(1, 7, &[]),
        Err(ChunkStoreError::OffsetOutOfRange { .. })
    ));

    let mut tampered = payload.to_vec();
    tampered[0] ^= 0xff;
    assert!(matches!(
        store.sample_leaves(1, 7, &tampered),
        Err(ChunkStoreError::PorProofLeafDigestMismatch { .. })
    ));
}

#[test]
fn por_sampling_rejects_aggregate_proof_heap_before_payload_io() {
    let payload = b"bounded PoR sampling payload";
    let mut store = ChunkStore::new();
    store.ingest_bytes(payload).expect("ingest payload");
    store
        .set_max_estimated_heap_bytes(1)
        .expect("set non-zero sampling limit");
    let reads = Rc::new(Cell::new(0));
    let mut source = ProbeSource {
        reads: Rc::clone(&reads),
    };
    assert!(matches!(
        store.sample_leaves_with(1, 7, &mut source),
        Err(ChunkStoreError::EstimatedHeapLimitExceeded { limit: 1, .. })
    ));
    assert_eq!(reads.get(), 0, "heap rejection must precede payload I/O");
}

#[test]
fn por_tree_can_be_moved_out_without_cloning_or_discarding_chunks() {
    let payload = b"PoR ownership transfer";
    let mut store = ChunkStore::new();
    store.ingest_bytes(payload).expect("ingest payload");
    let expected_root = *store.por_tree().root();
    let chunk_count = store.chunks().len();

    let tree = store.take_por_tree();
    assert_eq!(tree.root(), &expected_root);
    assert!(store.por_tree().is_empty());
    assert_eq!(store.chunks().len(), chunk_count);
    assert!(store.take_por_tree().is_empty());
}

#[cfg(feature = "manifest")]
#[test]
fn canonical_pdp_roots_match_manifest_tree_across_boundaries() {
    let sizes = [
        1usize,
        4 * 1024 - 1,
        4 * 1024,
        4 * 1024 + 1,
        256 * 1024 - 1,
        256 * 1024,
        256 * 1024 + 1,
        512 * 1024 + 73,
    ];
    for size in sizes {
        let payload = (0..size)
            .map(|index| (index.wrapping_mul(37) & 0xff) as u8)
            .collect::<Vec<_>>();
        let reference = PdpMerkleTreeV1::from_bytes(&payload).expect("reference PDP tree");
        let mut store = ChunkStore::new();
        store
            .try_ingest_bytes(&payload)
            .expect("chunk-store ingest");
        assert_eq!(
            store.pdp_hot_root(),
            Some(reference.hot_root()),
            "size {size}"
        );
        assert_eq!(
            store.pdp_segment_root(),
            Some(reference.segment_root()),
            "size {size}"
        );
        assert_eq!(store.pdp_hot_leaf_count(), reference.hot_leaf_count());
        assert_eq!(store.pdp_segment_count(), reference.segment_count());
    }
}

#[cfg(feature = "manifest")]
#[test]
fn canonical_pdp_tree_can_be_moved_out_without_disturbing_por_state() {
    let payload = b"canonical PDP ownership transfer";
    let mut store = ChunkStore::new();
    store.ingest_bytes(payload).expect("ingest payload");
    let por_root = *store.por_tree().root();
    let expected_hot_root = store.pdp_hot_root().expect("PDP hot root");

    let tree = store.take_pdp_tree().expect("move PDP tree");
    assert_eq!(tree.hot_root(), expected_hot_root);
    assert!(store.pdp_tree().is_none());
    assert_eq!(store.pdp_hot_root(), None);
    assert_eq!(store.pdp_hot_leaf_count(), 0);
    assert_eq!(store.por_tree().root(), &por_root);
    assert!(store.take_pdp_tree().is_none());
}

#[cfg(feature = "manifest")]
#[test]
fn streamed_pdp_tree_is_transactional_and_supports_random_access_proofs() {
    let profile = ChunkProfile {
        min_size: 4 * 1024,
        target_size: 4 * 1024,
        max_size: 8 * 1024,
        break_mask: 0xff,
    };
    let payload = (0usize..(300 * 1024 + 17))
        .map(|index| (index.wrapping_mul(19) & 0xff) as u8)
        .collect::<Vec<_>>();
    let plan = CarBuildPlan::single_file_with_profile(&payload, profile).expect("streaming plan");
    assert!(plan.chunks.len() > 1);
    let reference = PdpMerkleTreeV1::from_bytes(&payload).expect("reference tree");
    let mut store = ChunkStore::new();
    store.ingest_bytes(b"old state").expect("seed store");
    let before = StoreSnapshot::capture(&store);

    let mut corrupted = payload.clone();
    let second_offset = plan.chunks[1].offset as usize;
    corrupted[second_offset] ^= 0xff;
    let mut source = InMemoryPayload::new(&corrupted);
    assert!(matches!(
        store.ingest_plan_source(&plan, &mut source),
        Err(ChunkStoreError::DigestMismatch { chunk_index: 1 })
    ));
    before.assert_unchanged(&store);

    let mut source = InMemoryPayload::new(&payload);
    store
        .ingest_plan_source(&plan, &mut source)
        .expect("streamed PDP ingest");
    assert_eq!(store.pdp_hot_root(), Some(reference.hot_root()));
    assert_eq!(store.pdp_segment_root(), Some(reference.segment_root()));

    let samples = [PdpSampleV1 {
        segment_index: 1,
        hot_leaf_indices: vec![0, 1],
    }];
    let mut source = InMemoryPayload::new(&payload);
    let proofs = store
        .prove_pdp_samples_with(&samples, &mut source)
        .expect("random-access PDP witnesses");
    let reference_proofs = reference
        .prove_samples(&samples, &payload)
        .expect("reference witnesses");
    assert_eq!(proofs, reference_proofs);

    let mut tampered = payload.clone();
    tampered[256 * 1024] ^= 0xff;
    let mut source = InMemoryPayload::new(&tampered);
    assert!(matches!(
        store.prove_pdp_samples_with(&samples, &mut source),
        Err(PdpMerkleReadError::Tree(
            PdpMerkleTreeError::PayloadDigestMismatch {
                segment_index: 1,
                leaf_index: 0
            }
        ))
    ));
}

#[test]
fn ingest_single_file_produces_matching_plan() {
    let vectors = FixtureProfile::SF1_V1.generate_vectors();
    let summary = ingest_single_file(&vectors.input).expect("ingest summary");
    assert_eq!(
        summary.chunk_store.payload_digest().as_bytes(),
        blake3::hash(&vectors.input).as_bytes()
    );
    assert_eq!(summary.plan.chunks.len(), vectors.chunk_lengths.len());
    assert_eq!(
        summary.plan.payload_digest.as_bytes(),
        blake3::hash(&vectors.input).as_bytes()
    );
}

fn sample_input() -> Vec<u8> {
    let mut buf = Vec::with_capacity(1 << 20);
    let mut state: u64 = 0xDEC0DED;
    for _ in 0..buf.capacity() {
        state = state
            .wrapping_mul(2862933555777941757)
            .wrapping_add(3037000493);
        buf.push((state >> 32) as u8);
    }
    buf
}

#[test]
fn plan_matches_chunker_fixture() {
    let input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");
    assert_eq!(plan.content_length, input.len() as u64);
    assert_eq!(plan.chunks.len(), 5);
    assert_eq!(plan.files.len(), 1);
    assert!(plan.files[0].path.is_empty());
    assert_eq!(plan.files[0].chunk_count, plan.chunks.len());
    let lengths: Vec<u32> = plan.chunks.iter().map(|c| c.length).collect();
    assert_eq!(
        lengths,
        vec![177_082, 210_377, 403_145, 187_169, 70_803],
        "chunk lengths drifted"
    );
}

#[test]
fn plan_from_files_orders_and_offsets() {
    let files = vec![
        FileEntry {
            path: vec!["docs".to_owned(), "a.txt".to_owned()],
            data: vec![1u8; 10],
        },
        FileEntry {
            path: vec!["docs".to_owned(), "b.txt".to_owned()],
            data: vec![2u8; 20],
        },
    ];
    let (plan, payload) = CarBuildPlan::from_files(files).expect("plan");
    assert_eq!(plan.files.len(), 2);
    assert_eq!(
        plan.files[0].path,
        vec!["docs".to_owned(), "a.txt".to_owned()]
    );
    assert_eq!(
        plan.files[1].path,
        vec!["docs".to_owned(), "b.txt".to_owned()]
    );
    assert_eq!(plan.files[0].first_chunk, 0);
    assert!(plan.files[1].first_chunk >= plan.files[0].chunk_count);
    assert_eq!(plan.content_length as usize, payload.len());
    assert!(plan.payload_digest.as_bytes().len() == 32);
}

#[test]
fn empty_files_emit_no_chunks_and_zero_content_plan_ingests() {
    let files = vec![
        FileEntry {
            path: vec!["a.empty".to_owned()],
            data: Vec::new(),
        },
        FileEntry {
            path: vec!["b.bin".to_owned()],
            data: b"payload".to_vec(),
        },
        FileEntry {
            path: vec!["c.empty".to_owned()],
            data: Vec::new(),
        },
    ];
    let (plan, payload) = CarBuildPlan::from_files(files).expect("mixed empty plan");
    assert_eq!(plan.chunks.len(), 1);
    assert_eq!(plan.files[0].chunk_count, 0);
    assert_eq!(plan.files[0].first_chunk, 0);
    assert_eq!(plan.files[1].chunk_count, 1);
    assert_eq!(plan.files[1].first_chunk, 0);
    assert_eq!(plan.files[2].chunk_count, 0);
    assert_eq!(plan.files[2].first_chunk, 1);
    let mut store = ChunkStore::new();
    let mut source = InMemoryPayload::new(&payload);
    store
        .ingest_plan_source(&plan, &mut source)
        .expect("mixed empty ingest");

    let all_empty = vec![
        FileEntry {
            path: vec!["a.empty".to_owned()],
            data: Vec::new(),
        },
        FileEntry {
            path: vec!["b.empty".to_owned()],
            data: Vec::new(),
        },
    ];
    let (empty_plan, empty_payload) = CarBuildPlan::from_files(all_empty).expect("all-empty plan");
    assert_eq!(empty_plan.content_length, 0);
    assert!(empty_plan.chunks.is_empty());
    empty_plan.validate().expect("valid zero-content plan");
    let mut source = InMemoryPayload::new(&empty_payload);
    store
        .ingest_plan_source(&empty_plan, &mut source)
        .expect("zero-content ingest");
    assert!(store.chunks().is_empty());
    assert!(store.por_tree().is_empty());
    #[cfg(feature = "manifest")]
    assert!(store.pdp_tree().is_none());

    let writer = CarWriter::new(&empty_plan, &empty_payload).expect("empty CAR writer");
    let mut output = Cursor::new(Vec::new());
    writer.write_to(&mut output).expect("empty CAR");
}

#[test]
fn plan_rejects_nonportable_paths_and_malformed_file_coverage() {
    for component in [
        ".",
        "..",
        "a/b",
        "a\\b",
        "C:",
        "name.",
        "name ",
        "CON",
        "con.txt",
        "PrN.log",
        "AUX",
        "nul.bin",
        "COM1",
        "com9.dat",
        "COM¹",
        "LPT1",
        "lpt9.txt",
        "LPT².log",
        "CONIN$",
        "clock$.txt",
        "angle<name",
        "angle>name",
        "quote\"name",
        "pipe|name",
        "question?name",
        "star*name",
        "control\n",
    ] {
        let error = CarBuildPlan::from_files(vec![FileEntry {
            path: vec![component.to_owned()],
            data: b"x".to_vec(),
        }])
        .expect_err("nonportable component must fail");
        assert!(matches!(error, CarPlanError::InvalidPath(_)));
    }
    for component in ["console", "COM0", "COM10", "LPT0", "report.txt", "文件"] {
        assert!(is_portable_normal_component(component), "{component}");
    }

    let (mut plan, _) = CarBuildPlan::from_files(vec![FileEntry {
        path: vec!["payload".to_owned()],
        data: b"payload".to_vec(),
    }])
    .expect("plan");
    plan.files[0].first_chunk = 1;
    assert!(matches!(
        plan.validate(),
        Err(CarPlanValidationError::NonCanonicalFileChunkStart {
            file_index: 0,
            expected: 0,
            actual: 1
        })
    ));

    let (mut plan, _) = CarBuildPlan::from_files(vec![FileEntry {
        path: vec!["payload".to_owned()],
        data: b"payload".to_vec(),
    }])
    .expect("plan");
    plan.files[0].size += 1;
    assert!(matches!(
        plan.validate(),
        Err(CarPlanValidationError::FileChunkByteRangeMismatch { file_index: 0 })
    ));
    assert!(matches!(
        CarWriter::new(&plan, b"payload"),
        Err(CarWriteError::InvalidPlan(_))
    ));
}

#[test]
fn plan_rejects_below_minimum_chunk_bomb_and_heap_limit() {
    let profile = ChunkProfile {
        min_size: 4,
        target_size: 4,
        max_size: 8,
        break_mask: 1,
    };
    let mut plan = CarBuildPlan::single_file_with_profile(b"abcdefgh", profile).expect("plan");
    if plan.chunks.len() == 1 {
        let digest = plan.chunks[0].digest;
        plan.chunks = vec![
            CarChunk {
                offset: 0,
                length: 1,
                digest,
                taikai_segment_hint: None,
            },
            CarChunk {
                offset: 1,
                length: 7,
                digest,
                taikai_segment_hint: None,
            },
        ];
        plan.files[0].chunk_count = 2;
    } else {
        plan.chunks[0].length = 1;
        plan.chunks[1].offset = 1;
        plan.chunks[1].length = 7;
    }
    assert!(matches!(
        plan.validate(),
        Err(CarPlanValidationError::TooManyFileChunks { .. })
            | Err(CarPlanValidationError::ChunkBelowProfileMinimum { .. })
    ));

    let valid = CarBuildPlan::single_file(b"payload").expect("valid plan");
    let estimate = valid
        .validate()
        .expect("validation")
        .estimated_ingest_heap_bytes();
    assert!(estimate > 0);
    assert!(matches!(
        valid.validate_for_ingest_with_limit(estimate - 1),
        Err(ChunkStoreError::EstimatedHeapLimitExceeded {
            estimated,
            limit
        }) if estimated == estimate && limit == estimate - 1
    ));

    let mut total = 0usize;
    assert!(matches!(
        checked_estimate_add_product(&mut total, usize::MAX, 2, "adversarial test"),
        Err(CarPlanValidationError::EstimateOverflow {
            context: "adversarial test"
        })
    ));
    assert!(matches!(
        ensure_plan_file_count(CAR_PLAN_MAX_FILES + 1),
        Err(CarPlanError::TooManyFiles {
            count,
            maximum: CAR_PLAN_MAX_FILES
        }) if count == CAR_PLAN_MAX_FILES + 1
    ));
    assert!(matches!(
        checked_plan_payload_add(usize::MAX, 1),
        Err(CarPlanError::ContentLengthTooLarge)
    ));
    let mut allocation = Vec::<u8>::new();
    assert!(matches!(
        try_reserve_plan(&mut allocation, usize::MAX, "adversarial plan allocation"),
        Err(CarPlanError::AllocationFailed {
            context: "adversarial plan allocation",
            requested: usize::MAX
        })
    ));
}

#[test]
fn plan_from_files_rejects_conflicting_paths() {
    let files = vec![
        FileEntry {
            path: vec!["docs".to_owned()],
            data: vec![1u8],
        },
        FileEntry {
            path: vec!["docs".to_owned(), "nested.txt".to_owned()],
            data: vec![2u8],
        },
    ];
    let err = CarBuildPlan::from_files(files).unwrap_err();
    assert!(matches!(err, CarPlanError::PathConflict { .. }));
}

#[test]
fn plan_from_directory_matches_from_files() {
    use std::fs;

    use tempfile::tempdir;

    let tempdir = tempdir().expect("tempdir");
    let root = tempdir.path();
    fs::create_dir(root.join("docs")).expect("create docs dir");
    fs::write(root.join("docs").join("a.txt"), b"AAA").expect("write a");
    fs::write(root.join("docs").join("b.txt"), b"BBBB").expect("write b");

    let (plan_dir, payload_dir) = CarBuildPlan::from_directory(root).expect("plan from directory");

    let files = vec![
        FileEntry {
            path: vec!["docs".to_owned(), "a.txt".to_owned()],
            data: b"AAA".to_vec(),
        },
        FileEntry {
            path: vec!["docs".to_owned(), "b.txt".to_owned()],
            data: b"BBBB".to_vec(),
        },
    ];
    let (plan_files, payload_files) = CarBuildPlan::from_files(files).expect("plan from files");

    assert_eq!(plan_dir.files, plan_files.files);
    assert_eq!(plan_dir.content_length, plan_files.content_length);
    assert_eq!(plan_dir.chunks.len(), plan_files.chunks.len());
    assert_eq!(payload_dir, payload_files);
}

#[cfg(unix)]
#[test]
fn from_directory_rejects_symlink_files_directories_roots_and_hardlinks() {
    use std::os::unix::fs::symlink;

    let base = tempdir().expect("base");
    let root = base.path().join("root");
    let outside = base.path().join("outside");
    fs::create_dir(&root).expect("root");
    fs::create_dir(&outside).expect("outside");
    fs::write(root.join("payload"), b"payload").expect("payload");
    fs::write(outside.join("outside"), b"outside").expect("outside payload");

    symlink(outside.join("outside"), root.join("file-link")).expect("file symlink");
    assert!(CarBuildPlan::from_directory(&root).is_err());
    fs::remove_file(root.join("file-link")).expect("remove file symlink");

    symlink(&outside, root.join("directory-link")).expect("directory symlink");
    assert!(CarBuildPlan::from_directory(&root).is_err());
    fs::remove_file(root.join("directory-link")).expect("remove directory symlink");

    fs::hard_link(root.join("payload"), root.join("hardlink")).expect("hardlink");
    assert!(CarBuildPlan::from_directory(&root).is_err());
    fs::remove_file(root.join("hardlink")).expect("remove hardlink");

    let linked_root = base.path().join("linked-root");
    symlink(&root, &linked_root).expect("root symlink");
    assert!(CarBuildPlan::from_directory(&linked_root).is_err());
}

#[cfg(unix)]
#[test]
fn secure_directory_scan_rejects_mid_scan_file_and_root_mutations() {
    #[derive(Clone, Copy)]
    enum Mutation {
        Replace,
        Grow,
        Truncate,
        RenameRoot,
    }

    for (label, mutation) in [
        ("replace", Mutation::Replace),
        ("grow", Mutation::Grow),
        ("truncate", Mutation::Truncate),
        ("rename-root", Mutation::RenameRoot),
    ] {
        let base = tempdir().expect("base");
        let canonical_base = fs::canonicalize(base.path()).expect("canonical base");
        let root = canonical_base.join("root");
        fs::create_dir(&root).expect("root");
        fs::write(root.join("payload"), b"payload").expect("payload");
        let displaced = canonical_base.join("displaced");
        let mut mutated = false;
        let mut hook = |path: &Path| -> io::Result<()> {
            if mutated {
                return Ok(());
            }
            mutated = true;
            match mutation {
                Mutation::Replace => {
                    fs::remove_file(path)?;
                    fs::write(path, b"changed")?;
                }
                Mutation::Grow => {
                    let mut file = OpenOptions::new().append(true).open(path)?;
                    file.write_all(b"!")?;
                    file.sync_all()?;
                }
                Mutation::Truncate => {
                    OpenOptions::new().write(true).open(path)?.set_len(1)?;
                }
                Mutation::RenameRoot => {
                    fs::rename(&root, &displaced)?;
                    fs::create_dir(&root)?;
                }
            }
            Ok(())
        };
        let error =
            gather_files_secure(&root, &mut hook).expect_err("mid-scan mutation must be rejected");
        assert!(mutated, "mutation hook did not run for {label}: {error}");
    }
}

#[cfg(unix)]
#[test]
fn from_directory_rejects_deep_trees_and_oversized_sparse_inventory() {
    let deep = tempdir().expect("deep root");
    let mut current = deep.path().to_path_buf();
    for _ in 0..=CAR_LOGICAL_PATH_MAX_COMPONENTS {
        current.push("d");
        fs::create_dir(&current).expect("deep directory");
    }
    fs::write(current.join("payload"), b"payload").expect("deep payload");
    assert!(matches!(
        CarBuildPlan::from_directory(deep.path()),
        Err(CarPlanError::InvalidPath(_))
    ));

    let oversized = tempdir().expect("oversized root");
    let sparse = File::create(oversized.path().join("sparse")).expect("sparse file");
    sparse
        .set_len(CAR_EAGER_DIRECTORY_MAX_BYTES + 1)
        .expect("sparse length");
    assert!(matches!(
        CarBuildPlan::from_directory(oversized.path()),
        Err(CarPlanError::DirectoryPayloadTooLarge {
            bytes,
            maximum: CAR_EAGER_DIRECTORY_MAX_BYTES
        }) if bytes == CAR_EAGER_DIRECTORY_MAX_BYTES + 1
    ));
}

#[cfg(not(unix))]
#[test]
fn from_directory_fails_closed_without_secure_unix_file_identity() {
    assert!(matches!(
        CarBuildPlan::from_directory(Path::new("payload")),
        Err(CarPlanError::SecureDirectoryUnsupported)
    ));
}

#[test]
fn empty_input_rejected() {
    let err = CarBuildPlan::single_file(&[]).unwrap_err();
    assert!(matches!(err, CarPlanError::EmptyInput));
}

#[test]
fn plan_building_rejects_invalid_chunk_profile_without_panicking() {
    let invalid_profile = ChunkProfile {
        min_size: 4096,
        target_size: 2048,
        max_size: 8192,
        break_mask: ChunkProfile::DEFAULT.break_mask,
    };
    let err = CarBuildPlan::single_file_with_profile(b"payload", invalid_profile).unwrap_err();
    assert!(matches!(
        err,
        CarPlanError::Chunking(sorafs_chunker::ChunkerError::TargetBeforeMin { .. })
    ));

    let files = vec![FileEntry {
        path: vec!["payload.bin".to_owned()],
        data: b"payload".to_vec(),
    }];
    let err = CarBuildPlan::from_files_with_profile(files, invalid_profile).unwrap_err();
    assert!(matches!(
        err,
        CarPlanError::Chunking(sorafs_chunker::ChunkerError::TargetBeforeMin { .. })
    ));
}

#[test]
fn chunk_store_try_ingest_rejects_invalid_profile_without_mutation() {
    let invalid_profile = ChunkProfile {
        min_size: 1,
        target_size: 1,
        max_size: 1,
        break_mask: 0,
    };
    let mut store = ChunkStore::with_profile(invalid_profile);
    let err = store.try_ingest_bytes(b"payload").unwrap_err();
    assert!(matches!(
        err,
        ChunkStoreError::Chunking(sorafs_chunker::ChunkerError::BreakMaskZero)
    ));
    assert!(store.chunks().is_empty());
    assert_eq!(store.payload_len(), 0);
    assert_eq!(
        store.payload_digest().as_bytes(),
        blake3::hash(&[]).as_bytes()
    );
}

#[test]
fn chunk_store_heap_limit_is_checked_before_every_ingest() {
    assert!(matches!(
        ChunkStore::with_profile_and_heap_limit(ChunkProfile::DEFAULT, 0),
        Err(ChunkStoreError::InvalidEstimatedHeapLimit)
    ));
    assert!(matches!(
        DirectoryChunkSink::new("chunks").with_max_estimated_heap_bytes(0),
        Err(ChunkStoreError::InvalidEstimatedHeapLimit)
    ));
    let sink = DirectoryChunkSink::new("chunks")
        .with_max_estimated_heap_bytes(123)
        .expect("non-zero sink limit");
    assert_eq!(sink.max_estimated_heap_bytes, 123);
    assert_eq!(sink.clone().max_estimated_heap_bytes, 123);

    let mut store = ChunkStore::new();
    store
        .ingest_bytes(b"pre-existing state")
        .expect("seed store");
    let before = StoreSnapshot::capture(&store);
    store
        .set_max_estimated_heap_bytes(1)
        .expect("non-zero limit");
    assert_eq!(store.max_estimated_heap_bytes(), 1);
    assert!(matches!(
        store.try_ingest_bytes(b"replacement"),
        Err(ChunkStoreError::EstimatedHeapLimitExceeded { limit: 1, .. })
    ));
    before.assert_unchanged(&store);

    let plan = CarBuildPlan::single_file(b"replacement").expect("plan");
    let reads = Rc::new(Cell::new(0));
    let mut source = ProbeSource {
        reads: Rc::clone(&reads),
    };
    assert!(matches!(
        store.ingest_plan_source(&plan, &mut source),
        Err(ChunkStoreError::EstimatedHeapLimitExceeded { limit: 1, .. })
    ));
    assert_eq!(reads.get(), 0, "heap rejection must precede source I/O");
    before.assert_unchanged(&store);

    assert!(matches!(
        store.set_max_estimated_heap_bytes(0),
        Err(ChunkStoreError::InvalidEstimatedHeapLimit)
    ));
    assert_eq!(store.max_estimated_heap_bytes(), 1);
}

#[test]
fn plan_heap_estimate_accounts_for_directory_sink_state() {
    let plan = CarBuildPlan::single_file(b"payload").expect("plan");
    let validation = plan.validate().expect("validation");
    let sink_floor = plan.chunks.len()
        * (std::mem::size_of::<ExpectedSinkChunk>()
            + std::mem::size_of::<PersistedChunkRecord>()
            + 32);
    assert!(validation.estimated_ingest_heap_bytes() >= sink_floor);
    assert!(matches!(
        plan.validate_for_ingest_with_limit(sink_floor.saturating_sub(1)),
        Err(ChunkStoreError::EstimatedHeapLimitExceeded { .. })
    ));
}

#[test]
fn production_chunk_ceiling_covers_100_gib_high_density_geometry() {
    let t2_max_bytes = 100_u64 * 1024 * 1024 * 1024;
    let minimum_chunk_bytes = sorafs_chunker::HIGH_DENSITY_PROFILE.min_size as u64;
    let worst_case_chunks = t2_max_bytes.div_ceil(minimum_chunk_bytes);

    assert_eq!(worst_case_chunks, 3_276_800);
    assert!(
        worst_case_chunks <= CAR_PLAN_MAX_CHUNKS as u64,
        "the production plan ceiling must admit the documented 100 GiB T2 boundary"
    );
    #[cfg(target_pointer_width = "64")]
    {
        let estimate = estimate_direct_chunk_store_heap(
            t2_max_bytes as usize,
            sorafs_chunker::HIGH_DENSITY_PROFILE,
        )
        .expect("100 GiB high-density geometry must be estimable without allocation");
        assert!(estimate > DEFAULT_CHUNK_STORE_MAX_ESTIMATED_HEAP_BYTES);
    }
}

#[test]
fn car_plan_and_store_reject_profiles_wider_than_production_limit() {
    let max_size = CHUNK_STORE_MAX_CHUNK_BYTES as usize + 1;
    let profile = ChunkProfile {
        min_size: 1,
        target_size: 1,
        max_size,
        break_mask: 1,
    };

    let err = CarBuildPlan::single_file_with_profile(b"payload", profile).unwrap_err();
    assert!(matches!(
        err,
        CarPlanError::ChunkProfileMaxSizeTooLarge {
            max_size: observed,
            limit: CHUNK_STORE_MAX_CHUNK_BYTES
        } if observed == max_size
    ));

    let files = vec![FileEntry {
        path: vec!["payload.bin".to_owned()],
        data: b"payload".to_vec(),
    }];
    let err = CarBuildPlan::from_files_with_profile(files, profile).unwrap_err();
    assert!(matches!(
        err,
        CarPlanError::ChunkProfileMaxSizeTooLarge {
            max_size: observed,
            limit: CHUNK_STORE_MAX_CHUNK_BYTES
        } if observed == max_size
    ));

    let mut store = ChunkStore::with_profile(profile);
    let err = store.try_ingest_bytes(b"payload").unwrap_err();
    assert!(matches!(
        err,
        ChunkStoreError::ChunkProfileMaxSizeTooLarge {
            max_size: observed,
            limit: CHUNK_STORE_MAX_CHUNK_BYTES
        } if observed == max_size
    ));
    assert!(store.chunks().is_empty());
    assert_eq!(store.payload_len(), 0);
}

#[test]
fn writer_emits_spec_compliant_carv2() {
    use std::io::Cursor;

    let input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");
    let writer = CarWriter::new(&plan, &input).expect("writer");

    let mut buffer = Cursor::new(Vec::new());
    let stats = writer.write_to(&mut buffer).expect("write carv2");
    let bytes = buffer.into_inner();

    assert_eq!(stats.payload_bytes, input.len() as u64);
    assert_eq!(stats.chunk_count, plan.chunks.len());
    assert_eq!(stats.car_size as usize, bytes.len());

    assert_eq!(&bytes[..PRAGMA.len()], &PRAGMA);

    let characteristics = &bytes[PRAGMA.len()..PRAGMA.len() + 16];
    assert_eq!(characteristics[0] & 0x80, 0x80);

    let header_offset = PRAGMA.len() + HEADER_LEN;
    let data_offset = u64::from_le_bytes(
        bytes[PRAGMA.len() + 16..PRAGMA.len() + 24]
            .try_into()
            .unwrap(),
    );
    assert_eq!(data_offset as usize, header_offset);

    let data_size = u64::from_le_bytes(
        bytes[PRAGMA.len() + 24..PRAGMA.len() + 32]
            .try_into()
            .unwrap(),
    );
    let index_offset = u64::from_le_bytes(
        bytes[PRAGMA.len() + 32..PRAGMA.len() + 40]
            .try_into()
            .unwrap(),
    );
    assert_eq!(index_offset, data_offset + data_size);
    assert!(index_offset as usize <= bytes.len());

    let payload_slice = &bytes[data_offset as usize..(data_offset + data_size) as usize];
    assert_eq!(
        stats.car_payload_digest.as_bytes(),
        blake3::hash(payload_slice).as_bytes()
    );
    assert_eq!(
        stats.car_archive_digest.as_bytes(),
        blake3::hash(&bytes).as_bytes()
    );
    let mut digest_arr = [0u8; 32];
    digest_arr.copy_from_slice(stats.car_archive_digest.as_bytes());
    assert_eq!(stats.car_cid, encode_cid(RAW_CODEC, &digest_arr));
    assert_eq!(stats.root_cids.len(), 1, "expected single root cid");
    assert_eq!(stats.dag_codec, DAG_CBOR_CODEC);

    let mut cursor = header_offset;
    let (header_len, header_len_bytes) = decode_uleb128(&bytes[cursor..]);
    cursor += header_len_bytes;
    let header_bytes = &bytes[cursor..cursor + header_len as usize];
    let mut header_idx = 0usize;
    let (map_len, consumed) = decode_cbor_map_len(&header_bytes[header_idx..]);
    assert_eq!(map_len, 2);
    header_idx += consumed;
    let (key_roots, consumed) = decode_cbor_text(&header_bytes[header_idx..]);
    assert_eq!(key_roots, "roots");
    header_idx += consumed;
    let (root_count, consumed) = decode_cbor_array_len(&header_bytes[header_idx..]);
    assert_eq!(root_count, 1);
    header_idx += consumed;
    let (root_bytes, consumed) = decode_cbor_bytes(&header_bytes[header_idx..]);
    assert_eq!(root_bytes.as_slice(), stats.root_cids[0].as_slice());
    header_idx += consumed;
    let (key_version, consumed) = decode_cbor_text(&header_bytes[header_idx..]);
    assert_eq!(key_version, "version");
    header_idx += consumed;
    let (version_value, consumed) = decode_cbor_uint(&header_bytes[header_idx..]);
    assert_eq!(version_value, 1);
    header_idx += consumed;
    assert_eq!(header_idx, header_bytes.len());
    cursor += header_len as usize;

    let mut observed_entries: Vec<([u8; 32], u64)> = Vec::new();
    let data_end = data_offset + data_size;
    let chunk_count = plan.chunks.len();
    while (cursor as u64) < data_end {
        let section_start = cursor;
        let (section_len, len_bytes) = decode_uleb128(&bytes[cursor..]);
        cursor += len_bytes;
        let (cid_len, codec) = decode_cid(&bytes[cursor..]);
        let cid_bytes = &bytes[cursor..cursor + cid_len];
        cursor += cid_len;
        let data_len = section_len as usize - cid_len;
        let data_slice = &bytes[cursor..cursor + data_len];
        cursor += data_len;

        let offset = (section_start - header_offset) as u64;

        let digest: [u8; 32] = if observed_entries.len() < chunk_count {
            let chunk = &plan.chunks[observed_entries.len()];
            assert_eq!(codec, RAW_CODEC);
            assert_eq!(cid_bytes, encode_cid(RAW_CODEC, &chunk.digest).as_slice());
            let chunk_start = chunk.offset as usize;
            let chunk_end = chunk_start + chunk.length as usize;
            assert_eq!(data_slice, &input[chunk_start..chunk_end]);
            chunk.digest
        } else {
            assert_eq!(codec, DAG_CBOR_CODEC);
            assert!(matches!(data_slice.first().map(|b| b & 0xe0), Some(0xa0)));
            blake3::hash(data_slice).into()
        };

        observed_entries.push((digest, offset));
    }

    assert_eq!(cursor as u64, data_end);

    let (index_codec, index_codec_len) = decode_uleb128(&bytes[index_offset as usize..]);
    assert_eq!(index_codec, 0x0401);
    let mut idx_cursor = index_offset as usize + index_codec_len;

    let mut indexed_entries: Vec<([u8; 32], u64)> = Vec::new();
    while idx_cursor < bytes.len() {
        let mh_code = u64::from_le_bytes(bytes[idx_cursor..idx_cursor + 8].try_into().unwrap());
        assert_eq!(mh_code, BLAKE3_256_MULTIHASH_CODE);
        idx_cursor += 8;

        let digest_size = u32::from_le_bytes(bytes[idx_cursor..idx_cursor + 4].try_into().unwrap());
        assert_eq!(digest_size, 32);
        idx_cursor += 4;

        let count = u64::from_le_bytes(bytes[idx_cursor..idx_cursor + 8].try_into().unwrap());
        idx_cursor += 8;

        for _ in 0..count {
            let mut digest = [0u8; 32];
            digest.copy_from_slice(&bytes[idx_cursor..idx_cursor + digest_size as usize]);
            idx_cursor += digest_size as usize;

            let offset = u64::from_le_bytes(bytes[idx_cursor..idx_cursor + 8].try_into().unwrap());
            idx_cursor += 8;

            indexed_entries.push((digest, offset));
        }
    }

    assert_eq!(idx_cursor, bytes.len());

    assert_eq!(indexed_entries.len(), observed_entries.len());

    let mut expected_entries = observed_entries.clone();
    expected_entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(indexed_entries, expected_entries);
}

#[test]
fn car_layout_helpers_fail_closed_on_invariants_overflow_and_capacity() {
    assert!(matches!(
        build_file_dag(&[], 1),
        Err(CarWriteError::DagInvariant {
            context: "file DAG payload size"
        })
    ));

    let first_path = vec!["docs".to_owned()];
    let descendant_path = vec!["docs".to_owned(), "payload.bin".to_owned()];
    let files = [
        FileRootInfo {
            path: &first_path,
            cid: vec![1],
            size: 1,
        },
        FileRootInfo {
            path: &descendant_path,
            cid: vec![2],
            size: 1,
        },
    ];
    assert!(matches!(
        build_directory_dag(&files),
        Err(CarWriteError::DirectoryPathConflict)
    ));

    let empty_path: Vec<String> = Vec::new();
    let empty_path_file = [FileRootInfo {
        path: &empty_path,
        cid: vec![1],
        size: 0,
    }];
    assert!(matches!(
        build_directory_dag(&empty_path_file),
        Err(CarWriteError::DagInvariant {
            context: "directory DAG file path"
        })
    ));

    let first = TreeNode {
        cid_bytes: vec![1],
        data: Vec::new(),
        digest: [0; 32],
        size: u64::MAX,
    };
    let second = TreeNode {
        cid_bytes: vec![2],
        data: Vec::new(),
        digest: [0; 32],
        size: 1,
    };
    assert!(matches!(
        build_branch_node(&[&first, &second]),
        Err(CarWriteError::ArithmeticOverflow {
            context: "file branch payload size"
        })
    ));
    assert!(matches!(
        checked_car_usize_add(usize::MAX, 1, "test arithmetic"),
        Err(CarWriteError::ArithmeticOverflow {
            context: "test arithmetic"
        })
    ));

    let mut allocation = Vec::<u8>::new();
    assert!(matches!(
        try_reserve_car(&mut allocation, usize::MAX, "test allocation"),
        Err(CarWriteError::AllocationFailed {
            context: "test allocation",
            requested: usize::MAX
        })
    ));
    let section = CarSection {
        length_varint: Vec::new(),
        cid_bytes: Vec::new(),
        data: SectionData::Chunk { chunk_index: 1 },
        digest: [0; 32],
        offset: 0,
    };
    let plan = CarBuildPlan::single_file(b"x").expect("plan");
    assert!(matches!(
        section.data_len(&plan),
        Err(CarWriteError::DagInvariant {
            context: "chunk section index"
        })
    ));
}

#[test]
fn streaming_writer_matches_buffered_output() {
    use std::io::Cursor;

    let mut payload = Vec::new();
    for i in 0..(512 * 3 + 123) {
        payload.push((i % 251) as u8);
    }
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let writer = CarWriter::new(&plan, &payload).expect("writer");
    let mut buffered_bytes = Vec::new();
    let stats_buffered = writer
        .write_to(&mut buffered_bytes)
        .expect("buffered write");

    let streaming_writer = CarStreamingWriter::new(&plan);
    let mut reader = Cursor::new(payload.clone());
    let mut streaming_bytes = Vec::new();
    let stats_streaming = streaming_writer
        .write_from_reader(&mut reader, &mut streaming_bytes)
        .expect("streaming write");

    assert_eq!(buffered_bytes, streaming_bytes);
    assert_eq!(stats_buffered, stats_streaming);
}

#[test]
fn streaming_writer_detects_digest_mismatch() {
    use std::io::Cursor;

    let payload = vec![0u8; 600_000];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut corrupted = payload.clone();
    corrupted[123] ^= 0xff;

    let streaming_writer = CarStreamingWriter::new(&plan);
    let mut reader = Cursor::new(corrupted);
    let result = streaming_writer.write_from_reader(&mut reader, &mut Vec::new());
    assert!(matches!(
        result,
        Err(CarWriteError::DigestMismatch { chunk_index: 0 })
    ));
}

#[test]
fn writer_rejects_payload_mismatch() {
    let input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");
    match CarWriter::new(&plan, &input[..input.len() - 1]) {
        Err(CarWriteError::PayloadMismatch) => {}
        Err(other) => panic!("expected PayloadMismatch, got {other:?}"),
        Ok(_) => panic!("expected PayloadMismatch, got Ok"),
    }
}

#[test]
fn writer_rejects_digest_mismatch() {
    let mut input = sample_input();
    let plan = CarBuildPlan::single_file(&input).expect("plan");
    input[1000] ^= 0xFF;
    assert!(matches!(
        CarWriter::new(&plan, &input),
        Err(CarWriteError::PayloadDigestMismatch)
    ));
}
