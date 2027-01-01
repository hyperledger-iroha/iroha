struct PublicationFixture {
    _root: TempDir,
    source_dir: PathBuf,
    state_dir: PathBuf,
    source: SourceSnapshot,
    view: SorafsGovernanceDagServiceView,
    store: Arc<TestSealedStore>,
    head: SignedHeadState,
    head_task: JoinHandle<()>,
}
impl PublicationFixture {
    /// Materialize one signed source chain with its sealed producer state and an empty head server.
    async fn new(blocks: usize, seed: u8) -> Self {
        let root = secure_temp_dir();
        let source_dir = root.path().join("source");
        let state_dir = root.path().join("state");
        let mut source = signed_source(
            blocks,
            seed,
            current_unix_timestamp_seconds().saturating_sub(5),
        );
        materialize_source_snapshot(&source_dir, &mut source);
        let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        seed_producer_checkpoint(&store, &source_dir, &source);
        let (endpoint, head, head_task) = spawn_signed_head(SignedHeadInner::default()).await;
        let view = standalone_service_view(&source, &source_dir, &state_dir, endpoint.url.as_str());
        Self {
            _root: root,
            source_dir,
            state_dir,
            source,
            view,
            store,
            head,
            head_task,
        }
    }
    fn providers(&self) -> GovernanceDagServiceRuntimeProviders {
        test_runtime_providers(&self.view, self.store.clone())
    }
    async fn service(&self) -> Result<Service, GovernanceDagServiceError> {
        Service::from_view(self.view.clone(), self.providers()).await
    }
    /// Open the service with a mirror that retains only the newest `max_entries` blocks.
    async fn service_retaining(&self, max_entries: usize) -> Service {
        let mut service = self.service().await.expect("initialize G-DAG service");
        service.config.mirror_retention = MirrorRetention {
            max_entries,
            ..MirrorRetention::V1
        };
        service
    }
    /// Extend the source to `blocks` signed blocks and seal the producer state that commits them.
    fn grow(&mut self, blocks: usize, seed: u8) {
        let first_timestamp = self.source.blocks[0].block.timestamp;
        let mut source = signed_source(blocks, seed, first_timestamp);
        for (published, extended) in self.source.blocks.iter().zip(&source.blocks) {
            assert_eq!(published.bytes, extended.bytes, "growth keeps every block");
        }
        materialize_source_snapshot(&self.source_dir, &mut source);
        self.store
            .inner
            .lock()
            .expect("lock sealed store")
            .producer_checkpoint = None;
        seed_producer_checkpoint(&self.store, &self.source_dir, &source);
        self.source = source;
    }
    async fn prepare(&self) -> Result<GovernanceDagServiceRunner, GovernanceDagServiceError> {
        prepare_governance_dag_service_from_view(self.view.clone(), self.providers()).await
    }
    fn block_path(&self, position: usize) -> PathBuf {
        let block = &self.source.blocks[position].block;
        runtime_dag_block_path(
            &self.source_dir,
            block.sequence,
            &hex::encode(&block.block_cid),
        )
    }
    fn archive_path(&self, digest: [u8; 32]) -> PathBuf {
        self.state_dir
            .join(BLOCK_PREFIX_ARCHIVE_DIR_V1)
            .join(block_prefix_archive_file_name(digest))
    }
}
impl Drop for PublicationFixture {
    fn drop(&mut self) {
        self.head_task.abort();
    }
}
fn service_app(service: &Service) -> Router {
    service_router(ServiceApiState {
        telemetry: service.api.clone(),
        mirror_reader: service.mirror_reader.clone(),
    })
}
async fn fetch_route(
    app: &Router,
    uri: &str,
    if_none_match: Option<&HeaderValue>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder().uri(uri);
    if let Some(etag) = if_none_match {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).expect("build route request"))
        .await
        .expect("route response");
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 1024 * 1024)
        .await
        .expect("read route body");
    (parts.status, parts.headers, bytes.to_vec())
}
fn block_bytes_uri(block: &SourceBlock) -> String {
    format!(
        "/v1/sorafs/governance/dag/blocks/{}/bytes",
        hex::encode(&block.block.block_cid)
    )
}
fn archive_uri(digest: [u8; 32]) -> String {
    format!("/v1/sorafs/governance/dag/archives/{}", hex::encode(digest))
}
fn mirrored_sequences(checkpoint: &CheckpointBodyV1) -> Vec<u64> {
    let blocks = checkpoint.mirror_blocks.iter();
    blocks.map(|block| block.sequence).collect()
}
async fn assert_readiness_withdrawn(service: &Service) {
    let api = service.api.0.read().await;
    assert!(!api.ready);
    assert_eq!(
        api.metrics.mirror_drift, 1,
        "a failed reconciliation must latch observable mirror drift"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publication_signed_head_restart_and_tamper_lane() {
    let fixture = PublicationFixture::new(3, 0x72).await;
    let source = &fixture.source;
    let mut service = fixture.service().await.expect("initialize G-DAG service");
    service
        .reconcile_once()
        .await
        .expect("publish verified source through the mirror and signed-head CAS");
    let checkpoint = service
        .checkpoint
        .clone()
        .expect("first reconciliation persists checkpoint");
    assert_eq!(checkpoint.block_count, source.blocks.len() as u64);
    assert_eq!(checkpoint.mirror_blocks.len(), source.blocks.len());
    assert!(fixture.state_dir.join(MIRROR_INDEX_STORE_NAME).is_dir());
    assert!(
        !fixture.state_dir.join("mirror-index.json").exists(),
        "the first-release service must not dual-write the retired mirror file"
    );
    assert!(
        !fixture.state_dir.join(BLOCK_PREFIX_ARCHIVE_DIR_V1).exists(),
        "a complete retained history needs no archive"
    );
    assert!(
        fixture
            .store
            .load(GovernanceDagSealedStateSlot::PublishIntent)
            .expect("read sealed intent")
            .is_none()
    );
    let checkpoint_record = fixture
        .store
        .load(GovernanceDagSealedStateSlot::Checkpoint)
        .expect("read sealed checkpoint")
        .expect("sealed checkpoint exists");
    let app = service_app(&service);
    for block in &source.blocks {
        let (status, _, bytes) = fetch_route(&app, &block_bytes_uri(block), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            bytes, block.bytes,
            "the mirror serves the exact signed block"
        );
    }
    let public = service
        .fetch_public_head()
        .await
        .expect("fetch published signed HTTP head");
    assert!(matches!(
        &public,
        PublicHead::Present { bytes, token }
            if bytes == &source.head_bytes && strong_http_entity_tag(
                &HeaderValue::from_str(token).expect("signed-head ETag remains a header value")
            ).as_deref() == Some(token.as_str())
    ));
    let (mirror_snapshot, mirror_payload) =
        load_mirror_index_store(&service.config, &service.mirror_store)
            .expect("load published mirror payload");
    assert_eq!(mirror_payload.checkpoint_generation, checkpoint.generation);
    compare_and_swap_mirror_index_store(
        &service.config,
        &service.mirror_store,
        &mirror_snapshot,
        &MirrorIndexStorePayloadV1::empty(),
    )
    .expect("represent a hard-cut deployment without a local mirror payload");
    service
        .reconcile_once()
        .await
        .expect("steady-state reconciliation rebuilds an empty mirror store");
    let (_, recovered_payload) = load_mirror_index_store(&service.config, &service.mirror_store)
        .expect("load recovered mirror payload");
    assert_eq!(
        recovered_payload.checkpoint_generation,
        checkpoint.generation
    );
    assert_eq!(recovered_payload.mirror_blake3, checkpoint.mirror_blake3);
    let damaged_path = fixture.block_path(1);
    let damaged_uri = block_bytes_uri(&source.blocks[1]);
    let mut damaged = source.blocks[1].bytes.clone();
    let position = damaged.len() / 2;
    damaged[position] ^= 0x80;
    write_test_sidecar_file(&damaged_path, &damaged);
    let (status, _, body) = fetch_route(&app, &damaged_uri, None).await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "a block that no longer matches the checkpoint is never served"
    );
    assert_ne!(body, damaged);
    service
        .reconcile_once()
        .await
        .expect_err("the steady-state audit must reject a changed served block");
    assert_readiness_withdrawn(&service).await;
    let (status, _, _) = fetch_route(&app, &damaged_uri, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    write_test_sidecar_file(&damaged_path, &source.blocks[1].bytes);
    service
        .reconcile_once()
        .await
        .expect("restored source block returns service to steady state");
    assert_eq!(service.checkpoint.as_ref(), Some(&checkpoint));
    assert_eq!(
        fixture
            .store
            .load(GovernanceDagSealedStateSlot::Checkpoint)
            .expect("read checkpoint after recovery"),
        Some(checkpoint_record.clone()),
        "derived-state recovery must not rewrite the authoritative checkpoint"
    );
    assert_eq!(
        fixture.head.0.lock().await.put_count,
        1,
        "recovery and audits must not republish the public head"
    );
    {
        let mut inner = fixture.store.inner.lock().expect("lock sealed store");
        let record = inner.checkpoint.as_mut().expect("checkpoint record");
        let tamper_position = record.payload.len() / 2;
        record.payload[tamper_position] ^= 0x80;
    }
    let checkpoint_error = service
        .reconcile_once()
        .await
        .expect_err("authenticated checkpoint tamper must fail closed");
    assert!(matches!(
        checkpoint_error,
        GovernanceDagServiceError::State(_)
    ));
    fixture
        .store
        .inner
        .lock()
        .expect("lock sealed store")
        .checkpoint = Some(checkpoint_record);
    service
        .reconcile_once()
        .await
        .expect("restored authenticated checkpoint reconciles");
    drop(app);
    drop(service);
    let mut restarted = fixture
        .service()
        .await
        .expect("restart G-DAG service from durable state");
    restarted
        .reconcile_once()
        .await
        .expect("restart verifies checkpoint, signed head, mirror and source");
    assert_eq!(
        restarted
            .checkpoint
            .as_ref()
            .expect("restart loaded checkpoint")
            .generation,
        checkpoint.generation
    );
    assert!(restarted.api.0.read().await.ready);
    {
        let mut state = fixture.head.0.lock().await;
        state.bytes = Some(b"concurrent-authorized-but-unexpected-signed-head".to_vec());
        state.etag = "\"attacker\"".to_owned();
    }
    let moved = restarted
        .reconcile_once()
        .await
        .expect_err("checkpoint reconciliation must reject unexpected signed-head movement");
    assert!(matches!(moved, GovernanceDagServiceError::Conflict(_)));
    {
        let mut state = fixture.head.0.lock().await;
        state.bytes = Some(source.head_bytes.clone());
        state.etag = "\"restored\"".to_owned();
    }
    restarted
        .reconcile_once()
        .await
        .expect("restored signed head returns service to steady state");
}
#[test]
fn durable_restart_state_preserves_every_publish_phase() {
    let source = signed_source(4, 0x3b, 1_800_000_000);
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let store = test_checkpoint_store(provider);
    let mut intent = intent_from_source(&source);
    let mut intent_revision =
        save_publish_intent(&store, None, &intent).expect("persist prepared intent");
    let (_archive, _bytes, archive_head) =
        signed_block_prefix_archive_fixture(&source, 0, 2, BlockPrefixArchiveHeadV1::empty());
    for progress in [None, Some(archive_head)] {
        if let Some(archive_head) = progress {
            intent.archive_head = archive_head;
            intent_revision = save_publish_intent(&store, Some(intent_revision), &intent)
                .expect("persist archive progress");
        }
        assert_eq!(
            load_publish_intent(&store).expect("reload durable intent"),
            (Some(intent.clone()), Some(intent_revision)),
            "restart resumes the exact sealed publication step"
        );
    }
    let target = PublicHead::Present {
        bytes: intent.target_head_bytes.clone(),
        token: "\"target\"".to_owned(),
    };
    assert_eq!(
        public_head_digest(&target),
        Some(intent.target_head_blake3),
        "restart recognizes a public head already at the durable target"
    );
    let mut checkpoint = checkpoint_from_source(&source);
    checkpoint.archive_head = intent.archive_head.clone();
    checkpoint.mirror_blocks.drain(..2);
    save_checkpoint(&store, None, &checkpoint).expect("persist checkpoint before cleanup");
    assert!(
        load_checkpoint(&store)
            .expect("reload checkpoint")
            .0
            .is_some()
    );
    assert!(
        load_publish_intent(&store)
            .expect("reload stale completed intent")
            .0
            .is_some()
    );
    delete_publish_intent(&store, Some(intent_revision)).expect("restart removes completed intent");
    assert!(
        load_publish_intent(&store)
            .expect("intent remains absent")
            .0
            .is_none()
    );
}
#[test]
fn publish_intent_progress_is_monotonic_within_one_generation() {
    let source = signed_source(4, 0x3b, 1_800_000_000);
    let (_, _, first) =
        signed_block_prefix_archive_fixture(&source, 0, 1, BlockPrefixArchiveHeadV1::empty());
    let (_, _, second) = signed_block_prefix_archive_fixture(&source, 1, 2, first.clone());
    let prepared = intent_from_source(&source);
    let mut archived = prepared.clone();
    archived.archive_head = first;
    let mut extended = prepared.clone();
    extended.archive_head = second;
    for (previous, next, allowed) in [
        (&prepared, &prepared, true),
        (&prepared, &archived, true),
        (&archived, &extended, true),
        (&archived, &prepared, false),
        (&extended, &archived, false),
    ] {
        assert_eq!(
            publish_intent_is_monotonic_refinement(previous, next),
            allowed
        );
    }
    let mut substituted = archived.clone();
    substituted.archive_head.digest[0] ^= 0x80;
    assert!(
        !publish_intent_is_monotonic_refinement(&archived, &substituted),
        "one archive generation cannot name two archives"
    );
    let mut equivocated = archived.clone();
    equivocated.target_head_blake3[0] ^= 0x80;
    assert!(!publish_intent_is_monotonic_refinement(
        &prepared,
        &equivocated
    ));
}
#[test]
fn checkpoint_and_intent_sequence_validation_rejects_u64_exhaustion() {
    let source = signed_source(2, 0x3c, 1_800_000_000);
    let mut checkpoint = checkpoint_from_source(&source);
    checkpoint.mirror_blocks[0].sequence = u64::MAX;
    checkpoint.mirror_blocks[1].sequence = 0;
    let checkpoint_error = validate_checkpoint_body(&checkpoint)
        .expect_err("checkpoint sequence exhaustion must fail closed");
    assert!(matches!(
        checkpoint_error,
        GovernanceDagServiceError::State(_)
    ));
    let mut intent = intent_from_source(&source);
    intent.blocks[0].sequence = u64::MAX;
    intent.blocks[1].sequence = 0;
    let intent_error = validate_publish_intent(&intent)
        .expect_err("publish-intent sequence exhaustion must fail closed");
    assert!(matches!(intent_error, GovernanceDagServiceError::State(_)));
}
#[tokio::test]
async fn metrics_expose_exact_values_and_payload_kind_counts() {
    let mut block = JsonMap::new();
    block.insert("payload_kind".into(), JsonValue::from("deal_settlement"));
    let mut mirror = JsonMap::new();
    mirror.insert(
        "blocks".into(),
        JsonValue::Array(vec![
            JsonValue::Object(block.clone()),
            JsonValue::Object(block),
        ]),
    );
    let state = ApiState(Arc::new(RwLock::new(ApiSnapshot {
        mirror: Some(JsonValue::Object(mirror)),
        metrics: ServiceMetrics {
            publish_success_total: 2,
            publish_failure_total: 3,
            published_bytes_total: 5,
            last_publish_timestamp_seconds: 7,
            backlog: 11,
            head_age_seconds: 13,
            validation_failure_total: 31,
            mirror_drift: 37,
        },
        ..ApiSnapshot::default()
    })));
    let response = metrics_response(&state).await;
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("read metrics body");
    let body = std::str::from_utf8(&body).expect("metrics are UTF-8");
    for expected in [
        "publish_total{sink=\"mirror\",result=\"success\"} 2",
        "publish_total{sink=\"mirror\",result=\"failure\"} 3",
        "published_bytes_total{sink=\"mirror\"} 5",
        "last_publish_timestamp_seconds{sink=\"public\"} 7",
        "backlog{sink=\"mirror\"} 11",
        "head_age_seconds{sink=\"public\"} 13",
        "validation_failure_total 31",
        "mirror_drift 37",
        "blocks{payload_kind=\"deal_settlement\"} 2",
    ] {
        assert!(body.contains(expected), "missing metric row: {expected}");
    }
}
#[tokio::test]
async fn failed_publication_latches_mirror_drift_until_coherent_retry() {
    let fixture = PublicationFixture::new(2, 0x74).await;
    save_publish_intent(
        &test_checkpoint_store(fixture.store.clone()),
        None,
        &intent_from_source(&fixture.source),
    )
    .expect("seal a crash-resumed publish intent");
    let mut service = fixture
        .service()
        .await
        .expect("construct crash-recovery service");
    let block_path = fixture.block_path(0);
    write_test_sidecar_file(&block_path, b"damaged-source-block");
    service
        .reconcile_once()
        .await
        .expect_err("a damaged source block must stop the publication");
    assert_readiness_withdrawn(&service).await;
    assert_eq!(
        fixture.head.0.lock().await.put_count,
        0,
        "no public head may name a block that the mirror cannot serve"
    );
    write_test_sidecar_file(&block_path, &fixture.source.blocks[0].bytes);
    fixture.head.0.lock().await.put_status = Some(StatusCode::SERVICE_UNAVAILABLE);
    service
        .reconcile_once()
        .await
        .expect_err("a refused public head must withdraw mirror readiness");
    assert_readiness_withdrawn(&service).await;
    let (_, mirror) = load_mirror_index_store(&service.config, &service.mirror_store)
        .expect("load the mirror candidate");
    assert_eq!(
        mirror.checkpoint_generation, 1,
        "the mirror candidate is durable before the public-head CAS"
    );
    assert!(service.checkpoint.is_none());
    {
        let mut head = fixture.head.0.lock().await;
        assert_eq!(head.put_count, 1);
        assert!(head.bytes.is_none());
        head.put_status = None;
    }
    service
        .reconcile_once()
        .await
        .expect("the retry finishes the same durable intent");
    {
        let api = service.api.0.read().await;
        assert!(api.ready);
        assert_eq!(
            api.metrics.mirror_drift, 0,
            "only a checkpoint-coherent successful reconciliation clears mirror drift"
        );
    }
    assert_eq!(
        fixture.head.0.lock().await.bytes.as_deref(),
        Some(fixture.source.head_bytes.as_slice())
    );
    let (_, committed) = load_mirror_index_store(&service.config, &service.mirror_store)
        .expect("reload the committed mirror");
    assert_eq!(
        committed, mirror,
        "a retry derives the byte-identical mirror from the sealed intent"
    );
    assert!(service.checkpoint.is_some());
    assert!(service.intent.is_none());
}
#[test]
fn block_prefix_archive_store_is_create_only_and_ignores_stale_temporaries() {
    let dir = secure_temp_dir();
    let source = signed_source(3, 0x7c, 1_800_000_000);
    let guard = test_runtime_config(&source, dir.path()).state_root_guard;
    let (_, bytes, head) =
        signed_block_prefix_archive_fixture(&source, 0, 2, BlockPrefixArchiveHeadV1::empty());
    let name = block_prefix_archive_file_name(head.digest);
    let directory_path = guard.root().join(BLOCK_PREFIX_ARCHIVE_DIR_V1);
    assert!(
        load_block_prefix_archive(&guard, head.digest)
            .expect("an absent archive directory is an absent archive")
            .is_none()
    );
    let directory = guard
        .rooted_directory()
        .open_or_create_directory(OsStr::new(BLOCK_PREFIX_ARCHIVE_DIR_V1))
        .expect("create the archive directory");
    let stale = directory_path.join(format!(".{}.tmp-1-0", name.to_string_lossy()));
    fs::write(&stale, &bytes[..bytes.len() / 2]).expect("leave an interrupted temporary");
    assert_eq!(
        store_block_prefix_archive(&guard, &bytes).expect("store the archive after a crash"),
        head.digest
    );
    let identity = directory
        .file_identity(&name)
        .expect("inspect the stored archive");
    assert!(identity.is_some());
    assert_eq!(
        load_block_prefix_archive(&guard, head.digest).expect("read the stored archive"),
        Some(bytes.clone())
    );
    assert_eq!(
        store_block_prefix_archive(&guard, &bytes).expect("repeat a completed store"),
        head.digest
    );
    assert_eq!(
        directory
            .file_identity(&name)
            .expect("inspect the archive after a repeated store"),
        identity,
        "a complete archive is never replaced"
    );
    assert_eq!(
        fs::read(&stale).expect("read the interrupted temporary"),
        &bytes[..bytes.len() / 2],
        "an interrupted temporary is neither promoted nor removed"
    );
    assert_eq!(
        directory
            .child_names_bounded(8)
            .expect("inventory the archive directory")
            .len(),
        2,
        "no further temporary survives a completed store"
    );
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(directory_path.join(&name))
            .expect("inspect archive permissions")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}
#[test]
fn block_prefix_archive_store_refuses_damaged_and_oversized_files() {
    let dir = secure_temp_dir();
    let source = signed_source(3, 0x7d, 1_800_000_000);
    let guard = test_runtime_config(&source, dir.path()).state_root_guard;
    let (_, bytes, head) =
        signed_block_prefix_archive_fixture(&source, 0, 2, BlockPrefixArchiveHeadV1::empty());
    store_block_prefix_archive(&guard, &bytes).expect("store the archive");
    let path = guard
        .root()
        .join(BLOCK_PREFIX_ARCHIVE_DIR_V1)
        .join(block_prefix_archive_file_name(head.digest));
    let mut damaged = bytes.clone();
    let position = damaged.len() / 2;
    damaged[position] ^= 0x80;
    fs::write(&path, &damaged).expect("damage the stored archive");
    for error in [
        load_block_prefix_archive(&guard, head.digest).expect_err("damaged archives fail closed"),
        store_block_prefix_archive(&guard, &bytes)
            .expect_err("a damaged archive is evidence and is never overwritten"),
    ] {
        assert!(error.to_string().contains("does not match its digest"));
    }
    assert_eq!(
        fs::read(&path).expect("read the damaged archive"),
        damaged,
        "a refused store must preserve the damaged file"
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_len(BLOCK_PREFIX_ARCHIVE_MAX_CANONICAL_BYTES_V1 as u64 + 1))
        .expect("extend the archive beyond its bound");
    assert!(matches!(
        load_block_prefix_archive(&guard, head.digest)
            .expect_err("an oversized archive is refused before it is read whole"),
        GovernanceDagServiceError::Filesystem(_)
    ));
    let oversized = vec![0_u8; BLOCK_PREFIX_ARCHIVE_MAX_CANONICAL_BYTES_V1 + 1];
    for refused in [b"".as_slice(), oversized.as_slice()] {
        assert!(
            decode_signed_block_prefix_archive(refused)
                .expect_err("empty and oversized archives are refused before decoding")
                .to_string()
                .contains("canonical byte bound")
        );
    }
}
#[tokio::test]
async fn pruned_prefix_archives_resume_and_fail_closed_across_restarts() {
    let fixture = PublicationFixture::new(4, 0x7b).await;
    let source = &fixture.source;
    save_publish_intent(
        &test_checkpoint_store(fixture.store.clone()),
        None,
        &intent_from_source(source),
    )
    .expect("seal the active publish intent");
    let (_, first_bytes, first) =
        signed_block_prefix_archive_fixture(source, 0, 2, BlockPrefixArchiveHeadV1::empty());
    let (_, _, second) = signed_block_prefix_archive_fixture(source, 2, 3, first.clone());
    let mut service = fixture
        .service()
        .await
        .expect("construct archiving service");
    // The previous process stopped after it stored this file and before it sealed the progress.
    store_block_prefix_archive(&service.config.state_root_guard, &first_bytes)
        .expect("leave an unsealed archive");
    let mut intent = service.intent.take().expect("load the active intent");
    for (retained_start, expected) in [(2, &first), (3, &second)] {
        service
            .archive_would_be_pruned_prefix(&mut intent, source, retained_start)
            .expect("archive the pruned prefix");
        assert_eq!(&intent.archive_head, expected);
        assert_eq!(
            load_publish_intent(&service.checkpoint_store)
                .expect("reload archive progress")
                .0,
            Some(intent.clone()),
            "each stored archive is sealed before the next step"
        );
    }
    assert!(
        service
            .archive_would_be_pruned_prefix(&mut intent, source, 2)
            .is_err(),
        "an archived prefix never returns to the mirror"
    );
    assert_eq!(
        fs::read_dir(fixture.state_dir.join(BLOCK_PREFIX_ARCHIVE_DIR_V1))
            .expect("list stored archives")
            .count(),
        2,
        "a repeated step reuses the stored file"
    );
    assert!(
        service
            .verify_block_prefix_archive_head(&second, 0, None, source)
            .expect_err("an archive cannot precede its target checkpoint")
            .to_string()
            .contains("ahead of durable state")
    );
    let aside = fixture.state_dir.join("operator-copy");
    fs::rename(fixture.archive_path(first.digest), &aside).expect("remove the older archive");
    service
        .verify_block_prefix_archive_head(&second, 1, Some(1), source)
        .expect("the sealed tail is still intact");
    service
        .verify_block_prefix_archive_chain(&second, 1, Some(1), source)
        .expect_err("the chain needs every archive back to the first block");
    fs::rename(&aside, fixture.archive_path(first.digest)).expect("restore the older archive");
    drop(service);
    drop(
        fixture
            .prepare()
            .await
            .expect("restart verifies the complete archive chain"),
    );
    for digest in [first.digest, second.digest] {
        let path = fixture.archive_path(digest);
        fs::rename(&path, &aside).expect("remove one sealed archive");
        let error = fixture
            .prepare()
            .await
            .err()
            .expect("a missing sealed archive must stop startup");
        assert!(
            error
                .to_string()
                .contains("is missing; restore the file that has this BLAKE3 digest"),
            "unexpected missing-archive error: {error}"
        );
        fs::rename(&aside, &path).expect("restore the archive from an exact copy");
        let exact = fs::read(&path).expect("read the stored archive");
        let mut damaged = exact.clone();
        let position = damaged.len() / 2;
        damaged[position] ^= 0x80;
        fs::write(&path, &damaged).expect("damage one sealed archive");
        let error = fixture
            .prepare()
            .await
            .err()
            .expect("a damaged sealed archive must stop startup");
        assert!(
            error.to_string().contains("does not match its digest"),
            "unexpected damaged-archive error: {error}"
        );
        fs::write(&path, &exact).expect("repair the archive");
    }
    drop(
        fixture
            .prepare()
            .await
            .expect("exact copies let the service start again"),
    );
    assert_eq!(
        fixture.head.0.lock().await.put_count,
        0,
        "archive recovery must not publish a head"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pruned_history_publishes_restarts_and_extends_its_archive_chain() {
    let mut fixture = PublicationFixture::new(4, 0x7f).await;
    let mut service = fixture.service_retaining(2).await;
    service
        .reconcile_once()
        .await
        .expect("publish a history longer than the mirror");
    let first = service.checkpoint.clone().expect("first checkpoint");
    assert_eq!(first.archive_head.generation, 1);
    assert_eq!(first.archive_head.archived_block_count, 2);
    assert_eq!(mirrored_sequences(&first), [2, 3]);
    let app = service_app(&service);
    for (position, block) in fixture.source.blocks.iter().enumerate() {
        let (status, _, bytes) = fetch_route(&app, &block_bytes_uri(block), None).await;
        if position < 2 {
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "a pruned block left the mirror"
            );
        } else {
            assert_eq!(status, StatusCode::OK);
            assert_eq!(bytes, block.bytes);
        }
    }
    drop(app);
    drop(service);
    fixture.grow(6, 0x7f);
    let mut service = fixture.service_retaining(2).await;
    service
        .validate_initial_state()
        .await
        .expect("restart accepts a pruned mirror and verifies its archive");
    service
        .reconcile_once()
        .await
        .expect("publish the longer history");
    let second = service.checkpoint.clone().expect("second checkpoint");
    assert_eq!(second.archive_head.generation, 2);
    assert_eq!(second.archive_head.archived_block_count, 4);
    assert_eq!(mirrored_sequences(&second), [4, 5]);
    // A reader starts from the sealed digest and needs nothing but the served files.
    let app = service_app(&service);
    let mut head = second.archive_head.clone();
    let mut pruned = VecDeque::new();
    while head.generation != 0 {
        let (status, _, bytes) = fetch_route(&app, &archive_uri(head.digest), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(blake3_array(&bytes), head.digest);
        let archive = decode_signed_block_prefix_archive(&bytes).expect("decode a served archive");
        for entry in archive.blocks.iter().rev() {
            pruned.push_front(entry.signed_block_bytes.clone());
        }
        head = archive.predecessor;
    }
    assert_eq!(pruned.len(), 4);
    for (bytes, block) in pruned.iter().zip(&fixture.source.blocks) {
        assert_eq!(bytes, &block.bytes, "archives hold the exact signed blocks");
    }
    service
        .reconcile_once()
        .await
        .expect("an unchanged history stays published");
    assert_eq!(service.checkpoint.as_ref(), Some(&second));
    assert_eq!(fixture.head.0.lock().await.put_count, 2);
    let newest = fixture.archive_path(second.archive_head.digest);
    let aside = fixture.state_dir.join("operator-copy");
    fs::rename(&newest, &aside).expect("remove the newest archive");
    service
        .reconcile_once()
        .await
        .expect_err("a poll must notice that the sealed archive is gone");
    assert_readiness_withdrawn(&service).await;
    fs::rename(&aside, &newest).expect("restore the newest archive");
    service
        .reconcile_once()
        .await
        .expect("the restored archive returns the service to steady state");
    assert!(service.api.0.read().await.ready);
    assert_eq!(service.checkpoint.as_ref(), Some(&second));
}
#[tokio::test]
async fn archive_and_block_routes_serve_only_exact_ready_objects() {
    let fixture = PublicationFixture::new(3, 0x7e).await;
    let source = &fixture.source;
    let mut service = fixture.service().await.expect("initialize G-DAG service");
    let app = service_app(&service);
    let (_, archive_bytes, archive) =
        signed_block_prefix_archive_fixture(source, 0, 2, BlockPrefixArchiveHeadV1::empty());
    store_block_prefix_archive(&service.config.state_root_guard, &archive_bytes)
        .expect("store one archive");
    let objects = [
        (
            block_bytes_uri(&source.blocks[0]),
            &source.blocks[0].bytes,
            blake3_array(&source.blocks[0].bytes),
        ),
        (archive_uri(archive.digest), &archive_bytes, archive.digest),
    ];
    for (uri, _, _) in &objects {
        let (status, _, _) = fetch_route(&app, uri, None).await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{uri} is not ready"
        );
    }
    service.reconcile_once().await.expect("publish the source");
    for (uri, expected, digest) in &objects {
        let (status, headers, bytes) = fetch_route(&app, uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(&bytes, *expected);
        assert_eq!(
            headers.get(header::CONTENT_TYPE),
            Some(&HeaderValue::from_static("application/vnd.iroha.norito"))
        );
        let etag = headers.get(header::ETAG).expect("object ETag");
        assert_eq!(etag, &format!("\"{}\"", hex::encode(digest)));
        let (status, headers, bytes) = fetch_route(&app, uri, Some(etag)).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
        assert_eq!(headers.get(header::ETAG), Some(etag));
        assert!(bytes.is_empty());
    }
    let unknown = "5a".repeat(32);
    for prefix in ["archives", "blocks"] {
        let suffix = if prefix == "blocks" { "/bytes" } else { "" };
        for (id, expected) in [
            (unknown.clone(), StatusCode::NOT_FOUND),
            (unknown.to_uppercase(), StatusCode::BAD_REQUEST),
            (unknown[..62].to_owned(), StatusCode::BAD_REQUEST),
            ("..%2Fservice".to_owned(), StatusCode::BAD_REQUEST),
        ] {
            let uri = format!("/v1/sorafs/governance/dag/{prefix}/{id}{suffix}");
            let (status, _, _) = fetch_route(&app, &uri, None).await;
            assert_eq!(status, expected, "unexpected status for {uri}");
        }
    }
    let mut damaged = archive_bytes.clone();
    let position = damaged.len() / 2;
    damaged[position] ^= 0x80;
    fs::write(fixture.archive_path(archive.digest), &damaged).expect("damage the stored archive");
    let (status, _, body) = fetch_route(&app, &objects[1].0, None).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_ne!(body, damaged);
    service.mirror_reader.mark_unready();
    for (uri, _, _) in &objects {
        let (status, _, _) = fetch_route(&app, uri, None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    }
}
#[test]
fn remote_head_validates_complete_prefix_and_rejects_checkpoint_tamper() {
    let source = signed_source(2, 0x39, current_unix_timestamp_seconds().saturating_sub(1));
    let dir = secure_temp_dir();
    let config = test_runtime_config(&source, dir.path());
    validate_remote_head(&source.head_bytes, &source, &config)
        .expect("canonical public head binds the complete source prefix");
    let signer = TestSigner::new(0x39);
    let mut tampered = source.head.clone();
    tampered.checkpoint_cid = Some(source.blocks[0].block.block_cid.clone());
    tampered.head_signature = signer.sign(
        &tampered
            .signature_payload_bytes()
            .expect("encode checkpoint-tampered head"),
    );
    let tampered_bytes = norito::to_bytes(&tampered).expect("encode checkpoint-tampered head");
    assert!(
        validate_remote_head(&tampered_bytes, &source, &config).is_err(),
        "a validly signed head with a noncanonical checkpoint must fail"
    );
}
#[test]
fn remote_head_rejects_future_timestamp() {
    let now = current_unix_timestamp_seconds();
    let signer = TestSigner::new(0x3c);
    let mut source = signed_source(1, 0x3c, now);
    source.head.generated_at = now + 120;
    source.head.head_signature = signer.sign(
        &source
            .head
            .signature_payload_bytes()
            .expect("encode future head"),
    );
    source.head_bytes = norito::to_bytes(&source.head).expect("encode future head");
    let dir = secure_temp_dir();
    let config = test_runtime_config(&source, dir.path());
    assert!(validate_remote_head(&source.head_bytes, &source, &config).is_err());
}
