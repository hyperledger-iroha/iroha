//! Remote ingestion must recheck authority and elapsed time after EOF, before local publication.

use super::*;
use sorafs_car::{CarWriter, compute_por_root};
use sorafs_manifest::{BLAKE3_256_MULTIHASH_CODE, DagCodecId, ManifestBuilder, PinPolicy};
use sorafs_node::config::StorageConfig;

#[test]
fn remote_ingest_final_authority_refusal_leaves_no_index_and_releases_capacity() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap().join("storage");
    let payload = b"remote content fully verified before authority is withdrawn".to_vec();
    let plan = CarBuildPlan::single_file(&payload).unwrap();
    let stats = CarWriter::new(&plan, &payload)
        .unwrap()
        .write_to(io::sink())
        .unwrap();
    let manifest = ManifestBuilder::new()
        .root_cid(stats.root_cids[0].clone())
        .dag_codec(DagCodecId(stats.dag_codec))
        .chunking_from_profile(plan.chunk_profile, BLAKE3_256_MULTIHASH_CODE)
        .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(compute_por_root(&payload, &plan).unwrap())
        .content_length(plan.content_length)
        .car_digest(*stats.car_archive_digest.as_bytes())
        .car_size(stats.car_size)
        .pin_policy(PinPolicy::default())
        .build()
        .unwrap();
    let authorization = FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        1,
        [1; 32],
        [2; 32],
        [3; 32],
        *manifest.digest().unwrap().as_bytes(),
        manifest.root_cid.clone(),
        format!(
            "{}.{}@{}",
            manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
        ),
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        manifest.content_length,
    )
    .unwrap();
    let config = StorageConfig::builder()
        .enabled(true)
        .provider_id(Some(ProviderId::new([2; 32])))
        .data_dir(root.clone())
        .max_pins(1)
        .max_capacity_bytes(Bytes(plan.content_length))
        .build();
    let node = NodeHandle::try_new(config.clone()).unwrap();
    let index_before = std::fs::read(root.join("index.norito")).ok();
    let (reader, eof_count, _) =
        TestTerminalReaderV1::new(payload.clone(), TestTerminalBehaviorV1::Eof);
    let mut called = false;
    let result = store_verified_provider_payload_v1(
        &node,
        &authorization,
        None,
        VerifiedProviderIngestPayloadV1::new(manifest.clone(), plan.clone(), Box::new(reader)),
        Instant::now() + Duration::from_secs(30),
        &mut || {
            assert_eq!(eof_count.load(Ordering::SeqCst), 1);
            called = true;
            Err(StorageError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "exact native assignment changed after authenticated EOF",
            )))
        },
    );
    assert!(
        called,
        "production store must invoke its final authority guard"
    );
    assert!(result.is_err());
    assert!(node.stored_manifests().unwrap().is_empty());
    assert_eq!(node.storage().unwrap().total_bytes(), 0);
    assert_eq!(std::fs::read(root.join("index.norito")).ok(), index_before);
    assert_eq!(
        std::fs::read_dir(root.join("manifests")).unwrap().count(),
        0
    );
    assert_eq!(
        std::fs::read_dir(root.join(".ingest-staging"))
            .unwrap()
            .count(),
        0
    );
    // The same running backend has exactly one pin and one payload worth of quota: success
    // proves the refusal released both reservations, rather than relying on restart cleanup.
    let stored = store_verified_provider_payload_v1(
        &node,
        &authorization,
        None,
        VerifiedProviderIngestPayloadV1::new(manifest, plan, Box::new(io::Cursor::new(payload))),
        Instant::now() + Duration::from_secs(30),
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(node.stored_manifests().unwrap().len(), 1);
    drop(node);
    let reopened = NodeHandle::try_new(config).unwrap();
    assert_eq!(reopened.stored_manifests().unwrap().len(), 1);
    assert_eq!(
        verify_existing_manifest(&reopened, &authorization, None).unwrap(),
        Some(stored)
    );
}

#[test]
fn remote_ingest_preserves_deadline_captured_before_worker_dispatch() {
    let deadline = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let (inner, eof_count, _) = TestTerminalReaderV1::new(vec![7], TestTerminalBehaviorV1::Eof);
    let mut reader = DeadlineBoundedReaderV1::new(Box::new(inner), deadline, 1);
    let mut payload = Vec::new();
    assert_eq!(
        reader.read_to_end(&mut payload).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(payload.is_empty());
    assert_eq!(eof_count.load(Ordering::SeqCst), 0);
}

#[test]
fn remote_publication_rechecks_elapsed_deadline_without_reopening_authenticated_eof() {
    let clock = Arc::new(TestClockV1::new());
    let (inner, eof_count, _) = TestTerminalReaderV1::new(vec![7], TestTerminalBehaviorV1::Eof);
    let reader_clock = Arc::clone(&clock);
    let mut reader = DeadlineBoundedReaderV1::new_with_clock(
        Box::new(inner),
        Duration::from_secs(1),
        1,
        Arc::new(move || reader_clock.now()),
    );
    assert!(
        reader.require_publishable().is_err(),
        "unread bytes cannot be published"
    );
    let mut payload = Vec::new();
    reader.read_to_end(&mut payload).unwrap();
    assert_eq!(payload, [7]);
    reader.require_publishable().unwrap();
    clock.advance(Duration::from_secs(2));
    assert_eq!(
        reader.require_publishable().unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(
        reader.require_publishable().is_err(),
        "expired authority stays refused"
    );
    assert_eq!(eof_count.load(Ordering::SeqCst), 1);
}
