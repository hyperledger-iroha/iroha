//! Remote ingestion must recheck authority and elapsed time after EOF, before local publication.

use super::*;
use sorafs_car::{CarWriter, compute_por_root};
use sorafs_manifest::{BLAKE3_256_MULTIHASH_CODE, DagCodecId, ManifestBuilder, PinPolicy};
use sorafs_node::config::StorageConfig;
use std::sync::mpsc;

type Material = (
    Vec<u8>,
    CarBuildPlan,
    ManifestV1,
    FinalizedProviderIngestAuthorizationV1,
);

fn remote_material() -> Material {
    material(PinPolicy::default())
}

fn material(policy: PinPolicy) -> Material {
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
        .pin_policy(policy)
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
    (payload, plan, manifest, authorization)
}

#[test]
fn remote_ingest_final_authority_refusal_leaves_no_index_and_releases_capacity() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap().join("storage");
    let (payload, plan, manifest, authorization) = remote_material();
    let config = StorageConfig::builder()
        .enabled(true)
        .provider_id(Some(ProviderId::new([2; 32])))
        .data_dir(root.clone())
        .max_pins(1)
        .max_capacity_bytes(Bytes(plan.content_length))
        .build();
    let node = NodeHandle::try_new(config.clone()).unwrap();
    let index_files = || std::fs::read_dir(root.join("index")).unwrap().count();
    assert_eq!(index_files(), 0);
    let (reader, eof_count, _) =
        TestTerminalReaderV1::new(payload.clone(), TestTerminalBehaviorV1::Eof);
    let mut called = false;
    let result = store_verified_provider_payload_v1(
        &node,
        &authorization,
        None,
        VerifiedProviderIngestPayloadV1::new(manifest.clone(), plan.clone(), Box::new(reader)),
        Instant::now() + Duration::from_secs(30),
        &ShutdownSignal::new(),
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
    assert_eq!(index_files(), 0);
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
    // A contributor loses admission during the final target check. Local
    // publication must fail even though both target and EOF checks succeeded.
    let (reader, eof_count, _) =
        TestTerminalReaderV1::new(payload.clone(), TestTerminalBehaviorV1::Eof);
    let live = Arc::new(AtomicBool::new(true));
    let contributor = Arc::clone(&live);
    let remote = VerifiedProviderIngestPayloadV1::with_publication_check(
        manifest.clone(),
        plan.clone(),
        reader,
        move |reader| {
            assert_eq!(reader.offset, reader.payload.len());
            assert_eq!(reader.terminal_probe_count.load(Ordering::SeqCst), 1);
            if contributor.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            }
        },
    );
    let result = store_verified_provider_payload_v1(
        &node,
        &authorization,
        None,
        remote,
        Instant::now() + Duration::from_secs(30),
        &ShutdownSignal::new(),
        &mut || {
            live.store(false, Ordering::Release);
            Ok(())
        },
    );
    assert_eq!(result, Err(ProviderIngestLocalStorageErrorV1::Retryable));
    assert!(!live.load(Ordering::Acquire));
    assert_eq!(eof_count.load(Ordering::SeqCst), 1);
    assert!(node.stored_manifests().unwrap().is_empty());
    assert_eq!(node.storage().unwrap().total_bytes(), 0);
    assert_eq!(index_files(), 0);
    // The same running backend has exactly one pin and one payload worth of quota: success
    // proves the refusal released both reservations, rather than relying on restart cleanup.
    let stored = store_verified_provider_payload_v1(
        &node,
        &authorization,
        None,
        VerifiedProviderIngestPayloadV1::new(
            manifest,
            plan,
            Box::new(io::Cursor::new(payload.clone())),
        ),
        Instant::now() + Duration::from_secs(30),
        &ShutdownSignal::new(),
        &mut || Ok(()),
    )
    .unwrap();
    assert_eq!(node.stored_manifests().unwrap().len(), 1);
    drop(node);
    let reopened = NodeHandle::try_new(config).unwrap();
    assert_eq!(reopened.stored_manifests().unwrap().len(), 1);
    assert_eq!(
        reopened
            .storage()
            .unwrap()
            .read_chunk_run(stored.manifest_id(), 0, 1, usize::MAX)
            .unwrap()
            .unwrap()
            .concat(),
        payload
    );
    assert_eq!(
        verify_existing_manifest(&reopened, &authorization, None).unwrap(),
        Some(stored)
    );
}

fn single_manifest_node(
    directory: &tempfile::TempDir,
    authorization: &FinalizedProviderIngestAuthorizationV1,
) -> NodeHandle {
    node_with_capacity(directory, authorization, authorization.content_length())
}

fn node_with_capacity(
    directory: &tempfile::TempDir,
    authorization: &FinalizedProviderIngestAuthorizationV1,
    capacity: u64,
) -> NodeHandle {
    NodeHandle::try_new(
        StorageConfig::builder()
            .enabled(true)
            .provider_id(Some(ProviderId::new(authorization.provider_id())))
            .data_dir(directory.path().canonicalize().unwrap().join("storage"))
            .max_pins(1)
            .max_capacity_bytes(Bytes(capacity))
            .build(),
    )
    .unwrap()
}

/// A payload that waits before its first byte, while the store already holds its reservation.
/// It fails when the writer is not released.
struct ReservedReader<'a> {
    payload: &'a [u8],
    reserved: Option<mpsc::Sender<()>>,
    resume: mpsc::Receiver<()>,
}
impl<'a> ReservedReader<'a> {
    /// The reader, the signal that its manifest is reserved, and the release.
    fn new(payload: &'a [u8]) -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (reserved, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let reader = Self {
            payload,
            reserved: Some(reserved),
            resume,
        };
        (reader, ready, release)
    }
}
impl Read for ReservedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(reserved) = self.reserved.take() {
            reserved.send(()).unwrap();
            self.resume
                .recv_timeout(Duration::from_secs(30))
                .map_err(io::Error::other)?;
        }
        self.payload.read(buf)
    }
}

#[test]
fn remote_ingest_retries_an_inflight_manifest_then_reuses_the_verified_publication() {
    let (payload, plan, manifest, authorization) = remote_material();
    let directory = tempfile::tempdir().unwrap();
    let node = single_manifest_node(&directory, &authorization);
    let ingest = || {
        store_verified_provider_payload_v1(
            &node,
            &authorization,
            None,
            VerifiedProviderIngestPayloadV1::new(
                manifest.clone(),
                plan.clone(),
                Box::new(io::Cursor::new(payload.clone())),
            ),
            Instant::now() + Duration::from_secs(30),
            &ShutdownSignal::new(),
            &mut || Ok(()),
        )
    };
    let storage = node.storage().unwrap();
    let published_id = std::thread::scope(|scope| {
        // The backend reserves the manifest before its first read. Bypass the
        // scheduler for the owner so the competing call reaches that reservation.
        let (mut reader, ready, release) = ReservedReader::new(&payload);
        let (manifest, plan) = (&manifest, &plan);
        let owner = scope.spawn(move || storage.ingest_manifest(manifest, plan, &mut reader));
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(node.stored_manifests().unwrap().is_empty());
        let competing = ingest();
        release.send(()).unwrap();
        let id = owner.join().unwrap().unwrap();
        // Waiting for the other writer says nothing about this payload.
        assert_eq!(
            competing,
            Err(ProviderIngestLocalStorageErrorV1::SourceInterrupted)
        );
        id
    });
    assert_eq!(ingest().unwrap().manifest_id(), published_id);
    assert_eq!(node.stored_manifests().unwrap().len(), 1);
    assert_eq!(node.storage().unwrap().total_bytes(), plan.content_length);
}

#[test]
fn remote_payload_digest_mismatch_before_admission_allows_a_bounded_retry() {
    let (payload, plan, manifest, authorization) = remote_material();
    let directory = tempfile::tempdir().unwrap();
    let node = single_manifest_node(&directory, &authorization);
    let mut header = sorafs_car::publisher::PublisherSourceHeaderV1::new(
        authorization.provider_id(),
        authorization.order_id(),
        1,
        &manifest,
        &plan,
    )
    .unwrap();
    // The signed manifest commits to the chunks. The source's aggregate
    // digest can only be checked once storage has consumed the actual bytes.
    header.payload_digest[0] ^= 1;
    let (same_manifest, bad_plan) = header.verify().unwrap();
    let ingest = |manifest, plan| {
        store_verified_provider_payload_v1(
            &node,
            &authorization,
            None,
            VerifiedProviderIngestPayloadV1::new(
                manifest,
                plan,
                Box::new(io::Cursor::new(payload.clone())),
            ),
            Instant::now() + Duration::from_secs(30),
            &ShutdownSignal::new(),
            &mut || Ok(()),
        )
    };
    assert_eq!(
        ingest(same_manifest, bad_plan),
        Err(ProviderIngestLocalStorageErrorV1::Retryable)
    );
    assert!(node.stored_manifests().unwrap().is_empty());
    assert_eq!(node.storage().unwrap().total_bytes(), 0);
    ingest(manifest, plan).unwrap();
    assert_eq!(node.stored_manifests().unwrap().len(), 1);
}

#[test]
fn an_interrupted_transfer_is_not_a_storage_failure_and_releases_its_space() {
    struct FailingSource {
        first: Option<Vec<u8>>,
        kind: io::ErrorKind,
        shutdown: Option<ShutdownSignal>,
    }
    impl Read for FailingSource {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let Some(byte) = self.first.take() else {
                return Err(io::Error::from(self.kind));
            };
            if let Some(shutdown) = &self.shutdown {
                shutdown.send();
            }
            output[..1].copy_from_slice(&byte);
            Ok(1)
        }
    }
    let (payload, plan, manifest, authorization) = remote_material();
    assert!(payload.len() > 1, "the transfer must stop part-way");
    let directory = tempfile::tempdir().unwrap();
    let node = single_manifest_node(&directory, &authorization);
    let store = |reader: Box<dyn Read + Send>, shutdown: &ShutdownSignal| {
        store_verified_provider_payload_v1(
            &node,
            &authorization,
            None,
            VerifiedProviderIngestPayloadV1::new(manifest.clone(), plan.clone(), reader),
            Instant::now() + Duration::from_secs(30),
            shutdown,
            &mut || panic!("an incomplete transfer reached publication"),
        )
    };
    let stopping = ShutdownSignal::new();
    for (kind, shutdown, expected) in [
        (
            SOURCE_INTERRUPTED_V1,
            None,
            ProviderIngestLocalStorageErrorV1::SourceInterrupted,
        ),
        (
            io::ErrorKind::PermissionDenied,
            None,
            ProviderIngestLocalStorageErrorV1::Retryable,
        ),
        // The source would go on, but the node is shutting down.
        (
            io::ErrorKind::PermissionDenied,
            Some(stopping.clone()),
            ProviderIngestLocalStorageErrorV1::SourceInterrupted,
        ),
    ] {
        let source = FailingSource {
            first: Some(payload[..1].to_vec()),
            kind,
            shutdown: shutdown.clone(),
        };
        let signal = shutdown.unwrap_or_default();
        assert_eq!(store(Box::new(source), &signal), Err(expected));
        assert!(node.stored_manifests().unwrap().is_empty());
        assert_eq!(node.storage().unwrap().total_bytes(), 0);
    }
    assert!(stopping.is_sent());
    // The node has room for exactly this payload, so every refusal released its space.
    store_verified_provider_payload_v1(
        &node,
        &authorization,
        None,
        VerifiedProviderIngestPayloadV1::new(
            manifest.clone(),
            plan.clone(),
            Box::new(io::Cursor::new(payload.clone())),
        ),
        Instant::now() + Duration::from_secs(30),
        &ShutdownSignal::new(),
        &mut || Ok(()),
    )
    .unwrap();
}

/// Authority answers after which the attempt is repeated, and whether that is charged.
fn authority_failures() -> [(io::ErrorKind, ProviderIngestLocalStorageErrorV1); 2] {
    [
        // This node could not finish reading its own certified State.
        (
            io::ErrorKind::WouldBlock,
            ProviderIngestLocalStorageErrorV1::SourceInterrupted,
        ),
        (
            io::ErrorKind::PermissionDenied,
            ProviderIngestLocalStorageErrorV1::Retryable,
        ),
    ]
}

#[test]
fn an_unreadable_authority_at_publication_is_not_charged() {
    let (payload, plan, manifest, authorization) = remote_material();
    let directory = tempfile::tempdir().unwrap();
    let node = single_manifest_node(&directory, &authorization);
    for (kind, expected) in authority_failures() {
        let result = store_verified_provider_payload_v1(
            &node,
            &authorization,
            None,
            VerifiedProviderIngestPayloadV1::new(
                manifest.clone(),
                plan.clone(),
                Box::new(io::Cursor::new(payload.clone())),
            ),
            Instant::now() + Duration::from_secs(30),
            &ShutdownSignal::new(),
            &mut || Err(StorageError::Io(io::Error::from(kind))),
        );
        assert_eq!(result, Err(expected));
        assert!(node.stored_manifests().unwrap().is_empty());
        assert_eq!(node.storage().unwrap().total_bytes(), 0);
    }
}

#[test]
fn a_staged_copy_stops_for_shutdown_and_keeps_the_upload() {
    use sorafs_car::publisher::{
        PublisherSourceChunkRequestV1, PublisherSourceHeaderV1, PublisherSourceUploadV1,
    };
    let (payload, plan, manifest, authorization) = material(PinPolicy {
        retention_epoch: u64::MAX,
        ..PinPolicy::default()
    });
    let directory = tempfile::tempdir().unwrap();
    // The staged copy counts too, with its header.
    let node = node_with_capacity(&directory, &authorization, 1 << 20);
    let storage = node.storage().unwrap();
    let header = PublisherSourceHeaderV1::new(
        authorization.provider_id(),
        authorization.order_id(),
        1,
        &manifest,
        &plan,
    )
    .unwrap();
    let now = provider_ingest_unix_now_v1().unwrap();
    let header_digest = storage
        .stage_publisher_source(&header, now + 3_600, now)
        .unwrap();
    for (index, chunk) in plan.chunks.iter().enumerate() {
        let start = usize::try_from(chunk.offset).unwrap();
        let end = start + usize::try_from(chunk.length).unwrap();
        let request = PublisherSourceChunkRequestV1 {
            provider_id: authorization.provider_id(),
            order_id: authorization.order_id(),
            assignment_revision: 1,
            manifest_digest: authorization.manifest_digest(),
            header_digest,
            upload: PublisherSourceUploadV1 {
                index: u32::try_from(index).unwrap(),
                bytes: payload[start..end].to_vec(),
            },
        };
        storage.stage_publisher_source_chunk(&request, now).unwrap();
    }
    let nothing_stored = || {
        assert!(node.stored_manifests().unwrap().is_empty());
        assert_eq!(node.storage().unwrap().total_bytes(), 0);
    };

    // The node stops while the first staged chunk is read.
    let stopping = ShutdownSignal::new();
    let mut calls = 0;
    let stopped = ingest_staged_upload(&node, &authorization, 1, &stopping, &mut || {
        calls += 1;
        if calls == 2 {
            stopping.send();
        }
        Ok(())
    });
    assert_eq!(
        stopped,
        Err(ProviderIngestLocalStorageErrorV1::SourceInterrupted)
    );
    assert_eq!(calls, 2);
    nothing_stored();

    for (kind, expected) in authority_failures() {
        let mut calls = 0;
        let refused = ingest_staged_upload(
            &node,
            &authorization,
            1,
            &ShutdownSignal::new(),
            &mut || {
                calls += 1;
                if calls == 2 {
                    return Err(StorageError::Io(io::Error::from(kind)));
                }
                Ok(())
            },
        );
        assert_eq!(refused, Err(expected));
        nothing_stored();
    }

    // Another writer holds the manifest. The upload waits for it without a charge.
    let competing = std::thread::scope(|scope| {
        let (mut reader, ready, release) = ReservedReader::new(&payload);
        let (manifest, plan) = (&manifest, &plan);
        let owner = scope.spawn(move || storage.ingest_manifest(manifest, plan, &mut reader));
        ready.recv_timeout(Duration::from_secs(30)).unwrap();
        let competing = ingest_staged_upload(
            &node,
            &authorization,
            1,
            &ShutdownSignal::new(),
            &mut || Ok(()),
        );
        drop(release);
        owner.join().unwrap().unwrap_err();
        competing
    });
    assert_eq!(
        competing,
        Err(ProviderIngestLocalStorageErrorV1::SourceInterrupted)
    );
    nothing_stored();

    // The upload is still complete, so the next attempt needs no peer.
    let stored = ingest_staged_upload(
        &node,
        &authorization,
        1,
        &ShutdownSignal::new(),
        &mut || Ok(()),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        verify_existing_manifest(&node, &authorization, None)
            .unwrap()
            .unwrap()
            .manifest_id(),
        stored
    );
}

#[tokio::test]
async fn staged_and_remote_storage_operations_join_and_preserve_their_results() {
    let stored = ProviderIngestLocalStoredV1::generic("exact-manifest".to_owned());
    let staged = stored.clone();
    assert_eq!(
        run_storage_operation(move || Ok(Some(staged))).await,
        Ok(Some(stored.clone()))
    );
    let remote = stored.clone();
    assert_eq!(run_storage_operation(move || Ok(remote)).await, Ok(stored));
    assert_eq!(
        run_storage_operation::<()>(|| Err(ProviderIngestLocalStorageErrorV1::Quarantined)).await,
        Err(ProviderIngestLocalStorageErrorV1::Quarantined)
    );
}

#[test]
fn dropping_a_pending_storage_operation_joins_the_writer() {
    use std::{
        sync::mpsc,
        task::{Context, Waker},
    };
    let (release, gate) = mpsc::channel();
    let (completed, observed) = mpsc::channel();
    let mut operation = Box::pin(run_storage_operation(move || {
        gate.recv_timeout(Duration::from_secs(10)).unwrap();
        completed.send(()).unwrap();
        Ok(())
    }));
    let mut context = Context::from_waker(Waker::noop());
    assert!(operation.as_mut().poll(&mut context).is_pending());
    assert!(observed.try_recv().is_err());
    release.send(()).unwrap();
    drop(operation);
    observed
        .try_recv()
        .expect("writer completed before the operation was dropped");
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
