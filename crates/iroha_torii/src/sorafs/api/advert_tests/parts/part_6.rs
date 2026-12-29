async fn spawn_remote_storage_server(
    plan: &CarBuildPlan,
    payload: &[u8],
    manifest: &ManifestV1,
    manifest_id_hex: &str,
) -> RemoteStorageServerFixture {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind remote storage listener");
    let remote_addr = listener.local_addr().expect("listener addr");
    let remote_origin = format!("http://{remote_addr}");
    let manifest_requests = Arc::new(AtomicUsize::new(0));
    let fetch_requests = Arc::new(AtomicUsize::new(0));
    let mut remote_offset = 0_u64;
    let remote_files = plan
        .files
        .iter()
        .map(|file| {
            let record = StorageStoredFileDto {
                path: file.path.clone(),
                offset: remote_offset,
                size: file.size,
                first_chunk: file.first_chunk as u64,
                chunk_count: file.chunk_count as u64,
            };
            remote_offset = remote_offset.saturating_add(file.size);
            record
        })
        .collect::<Vec<_>>();
    let remote_file_count = remote_files.len() as u64;
    let manifest_response_value = norito::json::to_value(&StorageManifestResponseDto {
        manifest_id_hex: manifest_id_hex.to_owned(),
        manifest_b64: BASE64_STANDARD.encode(norito::to_bytes(manifest).expect("encode manifest")),
        manifest_digest_hex: manifest_id_hex.to_owned(),
        payload_digest_hex: hex::encode(plan.payload_digest.as_bytes()),
        content_length: plan.content_length,
        chunk_count: plan.chunks.len() as u64,
        chunk_profile_handle: format!(
            "{}.{}@{}",
            manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
        ),
        stored_at_unix_secs: 1_700_000_000,
        files: remote_files,
        file_count: remote_file_count,
        returned_file_count: remote_file_count,
        limit: remote_file_count,
        offset: 0,
        truncated_files: false,
    })
    .expect("serialize remote manifest response");
    let fetch_response_value = norito::json::to_value(&StorageFetchResponseDto {
        manifest_id_hex: manifest_id_hex.to_owned(),
        offset: 0,
        length: payload.len() as u64,
        data_b64: BASE64_STANDARD.encode(payload),
    })
    .expect("serialize remote fetch response");
    let remote_router = Router::new()
        .route(
            "/v1/sorafs/storage/manifest/{manifest_id_hex}",
            get({
                let manifest_requests = Arc::clone(&manifest_requests);
                let manifest_id_hex = manifest_id_hex.to_owned();
                move |AxumPath(requested_manifest_id_hex): AxumPath<String>| {
                    let manifest_requests = Arc::clone(&manifest_requests);
                    let manifest_id_hex = manifest_id_hex.clone();
                    let manifest_response_value = manifest_response_value.clone();
                    async move {
                        manifest_requests.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(requested_manifest_id_hex, manifest_id_hex);
                        crate::JsonBody(manifest_response_value).into_response()
                    }
                }
            }),
        )
        .route(
            "/v1/sorafs/storage/fetch",
            post({
                let fetch_requests = Arc::clone(&fetch_requests);
                let manifest_id_hex = manifest_id_hex.to_owned();
                move |body: Bytes| {
                    let fetch_requests = Arc::clone(&fetch_requests);
                    let manifest_id_hex = manifest_id_hex.clone();
                    let fetch_response_value = fetch_response_value.clone();
                    async move {
                        fetch_requests.fetch_add(1, Ordering::SeqCst);
                        let request = norito::json::from_slice::<StorageFetchRequestDto>(&body)
                            .expect("decode remote fetch request");
                        assert_eq!(request.manifest_id_hex, manifest_id_hex);
                        crate::JsonBody(fetch_response_value).into_response()
                    }
                }
            }),
        );
    let server = tokio::spawn(async move {
        axum::serve(listener, remote_router)
            .await
            .expect("serve remote storage routes");
    });
    RemoteStorageServerFixture {
        server,
        remote_addr,
        remote_origin,
        manifest_requests,
        fetch_requests,
    }
}

fn assert_manifest_not_cached(
    node: &sorafs_node::NodeHandle,
    manifest_digest: &[u8; 32],
    context: &str,
) {
    assert!(
        node.manifest_metadata_by_digest(manifest_digest).is_err(),
        "{context}"
    );
}

fn assert_no_remote_storage_requests(
    manifest_requests: &AtomicUsize,
    fetch_requests: &AtomicUsize,
) {
    assert_eq!(manifest_requests.load(Ordering::SeqCst), 0);
    assert_eq!(fetch_requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cid_gateway_transport_hook_hydrates_verified_bundle_without_weakening_https_policy() {
    let index_bytes = b"<!doctype html><title>Gateway</title>";
    let asset_bytes = b"console.log('gateway-cache');";
    let (plan, payload) = two_file_site_plan(index_bytes, asset_bytes);
    let manifest = manifest_for_payload(0xE4, &payload);
    let manifest_digest: [u8; 32] = manifest.digest().expect("compute manifest digest").into();
    let manifest_id_hex = hex::encode(manifest_digest);
    let content_cid = encode_content_cid(&manifest.root_cid);

    let RemoteStorageServerFixture {
        server: remote_server,
        remote_addr,
        remote_origin,
        manifest_requests,
        fetch_requests,
    } = spawn_remote_storage_server(&plan, &payload, &manifest, &manifest_id_hex).await;
    let remote_provider_id_hex = hex::encode([0x11; 32]);

    let fixture = make_signed_advert_with_host(&remote_origin);
    let app = app_state_with_seeded_cache(&fixture);
    let mut inner = unique_app_state(app);
    seed_registry_manifest_for_gateway(&inner.state, &manifest, fixture.provider_id());
    assert_manifest_not_cached(
        &inner.sorafs_node,
        &manifest_digest,
        "test node should start without the requested CID cached locally",
    );
    enable_taira_cid_hosting(&mut inner);
    let state = Arc::new(inner);

    let cid_root = handle_get_sorafs_cid_root(
        State(state.clone()),
        HeaderMap::new(),
        format!("/sorafs/cid/{content_cid}")
            .parse::<Uri>()
            .expect("remote cid root uri"),
        Path(content_cid.clone()),
    )
    .await;
    assert_eq!(cid_root.status(), StatusCode::BAD_GATEWAY);
    assert_no_remote_storage_requests(&manifest_requests, &fetch_requests);
    assert_manifest_not_cached(
        &state.sorafs_node,
        &manifest_digest,
        "an insecure provider must not populate the local cache",
    );

    let invalid_tls_client = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("provider.invalid", remote_addr)
        .timeout(Duration::from_secs(2))
        .build()
        .expect("strict TLS test client");
    let tls_error = invalid_tls_client
        .get(format!("https://provider.invalid:{}/", remote_addr.port()))
        .send()
        .await
        .expect_err("plaintext endpoint must fail the TLS handshake");
    assert!(tls_error.is_connect() || tls_error.is_request() || tls_error.is_timeout());
    assert_no_remote_storage_requests(&manifest_requests, &fetch_requests);

    // Deterministic transport injection exercises the complete remote protocol and
    // verification path without permitting HTTP in production discovery. The production
    // wrapper above already proved that the same advertised URL is refused before connect.
    let test_source = RemoteCidSource {
        manifest_digest_hex: manifest_id_hex,
        provider_id_hex: remote_provider_id_hex,
        torii_base_url: reqwest::Url::parse(&format!("{remote_origin}/")).expect("test source URL"),
        pinned_addrs: vec![remote_addr],
    };
    let test_client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .expect("deterministic transport client");
    let cid_bytes = decode_canonical_content_cid(&content_cid).expect("canonical content CID");
    let bundle = fetch_remote_site_bundle_from_source_with_client(
        &state,
        &test_client,
        &test_source,
        &cid_bytes,
    )
    .await
    .unwrap_or_else(|err| match err {
        RemoteFetchError::Source(err) => panic!("verified transport fetch failed: {err}"),
        RemoteFetchError::Compliance(response) => {
            panic!(
                "fixture unexpectedly denied by governed compliance: {}",
                response.status()
            )
        }
    });
    let rejected =
        cache_remote_site_bundle(&state, bundle).expect_err("HTTP hydration must not store");
    assert_eq!(rejected.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(manifest_requests.load(Ordering::SeqCst), 1);
    assert_eq!(fetch_requests.load(Ordering::SeqCst), 1);
    assert_manifest_not_cached(
        &state.sorafs_node,
        &manifest_digest,
        "verified remote bytes still require finalized provider-outbox admission",
    );

    remote_server.abort();
}

#[tokio::test]
async fn app_api_cid_manifest_rejects_insecure_remote_provider_without_caching() {
    let app_api_manifest_bytes = br#"{
  "schema_version": 1,
  "app_id": "soraswap.trader",
  "routes": [
    {
      "method": "GET",
      "path": "/v1/contracts/rollups/swaps/fills",
      "adapter": "contract.rollups.swaps_fills.v1",
      "cache_ttl_ms": 2500
    }
  ]
}"#
    .to_vec();
    let (plan, payload) = CarBuildPlan::from_files_with_profile(
        vec![FileEntry {
            path: vec!["app-api.json".to_owned()],
            data: app_api_manifest_bytes,
        }],
        sorafs_chunker::ChunkProfile::DEFAULT,
    )
    .expect("app api manifest plan");
    let manifest = manifest_for_payload(0xE5, &payload);
    let manifest_digest: [u8; 32] = manifest.digest().expect("compute manifest digest").into();
    let manifest_id_hex = hex::encode(manifest_digest);
    let content_cid = encode_content_cid(&manifest.root_cid);

    let RemoteStorageServerFixture {
        server: remote_server,
        remote_origin,
        manifest_requests,
        fetch_requests,
        ..
    } = spawn_remote_storage_server(&plan, &payload, &manifest, &manifest_id_hex).await;

    let fixture = make_signed_advert_with_host(&remote_origin);
    let app = app_state_with_seeded_cache(&fixture);
    let inner = unique_app_state(app);
    seed_registry_manifest_for_gateway(&inner.state, &manifest, fixture.provider_id());
    assert_manifest_not_cached(
        &inner.sorafs_node,
        &manifest_digest,
        "test node should start without the requested app api CID cached locally",
    );
    let state = Arc::new(inner);

    let manifest_response = crate::app_api::handle_get_app_api_cid_manifest(
        State(state.clone()),
        Path(content_cid.clone()),
    )
    .await;
    assert_eq!(manifest_response.status(), StatusCode::BAD_GATEWAY);
    assert_no_remote_storage_requests(&manifest_requests, &fetch_requests);
    assert_manifest_not_cached(
        &state.sorafs_node,
        &manifest_digest,
        "an insecure provider must not populate the app API cache",
    );

    remote_server.abort();
}

#[tokio::test]
async fn storage_plan_endpoint_returns_chunk_plan() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();

    let first_file = vec![0xA5; sorafs_chunker::ChunkProfile::DEFAULT.max_size * 2 + 17];
    let second_file = b"sorafs chunk plan export tail".to_vec();
    let (plan, payload) = CarBuildPlan::from_files_with_profile(
        vec![
            FileEntry {
                path: vec!["assets".to_owned(), "large.bin".to_owned()],
                data: first_file,
            },
            FileEntry {
                path: vec!["index.html".to_owned()],
                data: second_file,
            },
        ],
        sorafs_chunker::ChunkProfile::DEFAULT,
    )
    .expect("plan");
    let manifest = manifest_builder_for_plan(&plan, &payload)
        .build()
        .expect("manifest");
    assert!(
        plan.chunks.len() > 2,
        "fixture should cover nonzero-offset chunk truncation"
    );

    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    seed_capacity_declaration(&node, [0xAC; 32], &chunker_handle);

    let mut reader = payload.as_slice();
    let manifest_id = node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");

    inner.sorafs_node = node;
    let state = Arc::new(inner);

    let response = handle_get_sorafs_storage_plan(
        State(state.clone()),
        Path(manifest_id.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let value = response_json(response, "collect body").await;
    assert_eq!(
        value.get("manifest_id_hex").json_str().map(str::to_owned),
        Some(manifest_id.clone())
    );

    let plan_value = value.get("plan").json_object().expect("plan object");
    assert_json_u64_fields(
        plan_value,
        &[
            ("chunk_count", plan.chunks.len() as u64),
            ("returned_chunk_count", plan.chunks.len() as u64),
            ("returned_chunk_digest_count", plan.chunks.len() as u64),
            ("file_count", 2),
            ("returned_file_count", 2),
            ("limit", DEFAULT_LIST_LIMIT as u64),
            ("offset", 0),
            ("content_length", plan.content_length),
        ],
    );
    assert_json_bool_fields(
        plan_value,
        &[
            ("truncated_chunks", false),
            ("truncated_chunk_digests", false),
            ("truncated_files", false),
        ],
    );
    let chunks = plan_value.get("chunks").json_array().expect("chunks array");
    assert_eq!(chunks.len(), plan.chunks.len());
    assert_json_array_lengths(
        plan_value,
        &[("chunk_digests_blake3", plan.chunks.len()), ("files", 2)],
    );

    let capped_response = handle_get_sorafs_storage_plan(
        State(state.clone()),
        Path(manifest_id.clone()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let capped_value = ok_json(capped_response, "collect capped body").await;
    let capped_plan = capped_value
        .get("plan")
        .json_object()
        .expect("capped plan object");
    assert_json_u64_fields(
        capped_plan,
        &[
            ("chunk_count", plan.chunks.len() as u64),
            ("offset", 0),
            ("limit", 1),
            ("returned_chunk_count", 1),
            ("file_count", 2),
            ("returned_file_count", 1),
        ],
    );
    assert_json_bool_fields(
        capped_plan,
        &[
            ("truncated_chunks", true),
            ("truncated_chunk_digests", true),
            ("truncated_files", true),
        ],
    );
    assert_json_array_lengths(
        capped_plan,
        &[("chunks", 1), ("chunk_digests_blake3", 1), ("files", 1)],
    );

    let paged_response = handle_get_sorafs_storage_plan(
        State(state),
        Path(manifest_id),
        axum::extract::RawQuery(Some("offset=1&limit=1".to_owned())),
    )
    .await;
    let paged_value = ok_json(paged_response, "collect paged plan body").await;
    let paged_plan = paged_value
        .get("plan")
        .json_object()
        .expect("paged plan object");
    assert_json_u64_fields(
        paged_plan,
        &[
            ("offset", 1),
            ("limit", 1),
            ("returned_chunk_count", 1),
            ("returned_chunk_digest_count", 1),
            ("returned_file_count", 1),
        ],
    );
    assert_json_bool_fields(
        paged_plan,
        &[
            ("truncated_chunks", true),
            ("truncated_chunk_digests", true),
            ("truncated_files", false),
        ],
    );
    let paged_chunks = paged_plan.get("chunks").json_array().expect("paged chunks");
    assert_eq!(paged_chunks.len(), 1);
    assert_eq!(paged_chunks[0].get("chunk_index").json_u64(), Some(1));
    let paged_digests = paged_plan
        .get("chunk_digests_blake3")
        .json_array()
        .expect("paged chunk digests");
    assert_eq!(paged_digests.len(), 1);
    let expected_paged_digest = hex::encode(plan.chunks[1].digest);
    assert_eq!(
        paged_digests[0].as_str(),
        Some(expected_paged_digest.as_str())
    );
    let paged_files = paged_plan.get("files").json_array().expect("paged files");
    assert_eq!(paged_files.len(), 1);
    assert_eq!(
        paged_files[0]
            .get("path")
            .json_array()
            .and_then(|path| path.last())
            .json_str(),
        Some("index.html")
    );
}

#[test]
fn storage_por_provider_binding_fails_closed_and_matches_exactly() {
    let provider = [0xA5; 32];
    assert_eq!(
        validate_storage_por_provider_binding(None, provider),
        Err(StoragePorProviderBindingError::Unconfigured)
    );
    assert_eq!(
        validate_storage_por_provider_binding(Some([0x5A; 32]), provider),
        Err(StoragePorProviderBindingError::Mismatch)
    );
    assert_eq!(
        validate_storage_por_provider_binding(Some(provider), provider),
        Ok(())
    );
}

#[tokio::test]
async fn por_ingestion_readback_limit_bounds_provider_statuses() {
    let (challenge, _, _) = sample_por_artifacts();
    let mut second_challenge = challenge.clone();
    second_challenge.provider_id = [0xDD; 32];
    second_challenge.challenge_id = derive_challenge_id(
        &second_challenge.seed,
        &second_challenge.manifest_digest,
        &second_challenge.provider_id,
        second_challenge.epoch_id,
        second_challenge.drand_round,
    );

    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();
    node.record_por_challenge(&challenge)
        .expect("record first challenge");
    node.record_por_challenge(&second_challenge)
        .expect("record second challenge");
    inner.sorafs_node = node;
    let state = Arc::new(inner);

    let response = handle_get_sorafs_por_ingestion(
        State(state),
        Path(hex::encode(challenge.manifest_digest)),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;

    let value = ok_json(response, "collect body").await;
    assert_eq!(
        value.get("manifest_digest_hex").json_str(),
        Some(hex::encode(challenge.manifest_digest).as_str())
    );
    assert_eq!(value.get("provider_count").json_u64(), Some(2));
    assert_eq!(value.get("returned_provider_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated_providers").json_bool(), Some(true));
    let providers = value
        .get("providers")
        .json_array()
        .expect("providers array");
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0].get("pending_challenges").json_u64(), Some(1));
}

#[tokio::test]
async fn storage_manifest_refuses_unsupported_chunker() {
    use sorafs_manifest::{
        capacity::{CAPACITY_DECLARATION_VERSION_V1, CapacityDeclarationV1, ChunkerCommitmentV1},
        provider_advert::StakePointer,
    };

    let mut context = token_test_context();
    {
        let mut app_inner = unique_app_state(context.app);
        app_inner.sorafs_gateway_config.enforce_capabilities = true;
        rebuild_test_gateway_security(&mut app_inner);
        context.app = Arc::new(app_inner);
    }
    let declaration = CapacityDeclarationV1 {
        version: CAPACITY_DECLARATION_VERSION_V1,
        provider_id: [0x41; 32],
        stake: StakePointer {
            pool_id: [0x52; 32],
            stake_amount: "1".parse().expect("canonical XOR stake"),
        },
        committed_capacity_gib: 512,
        chunker_commitments: vec![ChunkerCommitmentV1 {
            profile_id: "sorafs.sf2@1.0.0".into(),
            profile_aliases: None,
            committed_gib: 512,
            capability_refs: Vec::new(),
        }],
        lane_commitments: Vec::new(),
        pricing: None,
        valid_from: 1,
        valid_until: 2,
        metadata: Vec::new(),
    };
    let payload = norito::to_bytes(&declaration).expect("encode declaration");
    let record = CapacityDeclarationRecord::new(
        ProviderId::new(declaration.provider_id),
        payload,
        declaration.committed_capacity_gib,
        1,
        declaration.valid_from,
        declaration.valid_until,
        Metadata::default(),
    );
    context
        .app
        .sorafs_node
        .reconcile_finalized_capacity(
            sorafs_node::capacity::CapacityFinalizedCursorV1 {
                height: 2,
                block_hash: [0xC2; 32],
            },
            sorafs_node::capacity::CapacityReconcileModeV1::FullRebuild,
            record.provider_id,
            Some(&record),
            &[],
        )
        .expect("reconcile declaration");

    let response = handle_get_sorafs_storage_manifest(
        State(context.app.clone()),
        Path(context.manifest_id_hex.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_json_error(
        response,
        StatusCode::NOT_ACCEPTABLE,
        "collect body",
        "unsupported_chunker",
    )
    .await;
}

#[tokio::test]
async fn storage_restart_recovers_manifest_metadata() {
    use sorafs_node::config::StorageConfig;

    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let storage_root = temp_dir.path().join("storage");
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(storage_root.clone())
        .build();
    let cfg_restart = cfg.clone();

    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    inner.sorafs_node = sorafs_node::NodeHandle::new(cfg);
    inner.sorafs_gateway_config.require_manifest_envelope = false;
    inner.sorafs_gateway_config.enforce_admission = false;
    rebuild_test_gateway_security(&mut inner);
    let state = Arc::new(inner);

    let payload = b"sorafs restart persistence check payload".to_vec();
    let manifest = manifest_for_payload(0xAB, &payload);
    let plan = plan_for_pin_payload(&manifest, &payload);
    let mut reader = payload.as_slice();
    let manifest_id_hex = state
        .sorafs_node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("provider-internal restart fixture ingest");

    drop(state);

    let app_after = mk_app_state_for_tests();
    let mut inner_after = unique_app_state(app_after);
    inner_after.sorafs_node = sorafs_node::NodeHandle::new(cfg_restart);
    inner_after.sorafs_gateway_config.require_manifest_envelope = false;
    inner_after.sorafs_gateway_config.enforce_admission = false;
    let components_after = build_sorafs_gateway_security(
        &inner_after.sorafs_gateway_config,
        inner_after.sorafs_admission.clone(),
        None,
        None,
    );
    inner_after.sorafs_gateway_policy = Some(Arc::clone(&components_after.policy));
    inner_after.sorafs_gateway_tls_state = Some(Arc::clone(&components_after.tls_state));
    let state_after = Arc::new(inner_after);

    let mut fetch_headers = storage_request_headers("restart-client", "restart-fetch");
    fetch_headers.insert(
        header::HeaderName::from_static(HEADER_SORA_NAME),
        HeaderValue::from_static("alice@banka.dataspace"),
    );
    fetch_headers.insert(
        header::HeaderName::from_static(HEADER_SORA_PROOF),
        alias_proof_header("alice@banka.dataspace"),
    );

    let fetch_request = full_storage_fetch_request(manifest_id_hex.clone(), &payload);
    let fetch_response = handle_post_sorafs_storage_fetch(
        State(state_after.clone()),
        fetch_headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8089))),
        JsonOnly(fetch_request),
    )
    .await;
    let fetch_value = ok_json(fetch_response, "collect fetch body").await;
    let data_b64 = fetch_value
        .get("data_b64")
        .json_str()
        .expect("payload data");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(data_b64.as_bytes())
        .expect("decode persisted payload");
    assert_eq!(decoded, payload);
}

#[tokio::test]
async fn storage_token_issues_signed_response() {
    let context = token_test_context();
    let response = context
        .issue_default(context.headers(&context.client_id, "nonce-token-1"))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert_header_str(&headers, HEADER_SORA_NONCE, "nonce-token-1");
    assert_header_str(&headers, HEADER_SORA_CLIENT, context.client_id.as_str());
    assert_header_str(
        &headers,
        HEADER_SORA_VERIFYING_KEY,
        context.verifying_key_hex.as_str(),
    );
    let token_id = header_text(&headers, HEADER_SORA_TOKEN_ID).expect("token id header");
    assert!(!token_id.is_empty());
    assert_header_str(&headers, HEADER_SORA_ISSUANCE_QUOTA_REMAINING, "2");
    assert_eq!(header_text(&headers, CACHE_CONTROL), Some("no-store"));

    let value = response_json(response, "collect token body").await;
    let token_obj = value.get("token").json_object().expect("token object");
    let signature_hex = token_obj
        .get("signature_hex")
        .json_str()
        .expect("signature hex");
    assert_eq!(signature_hex.len(), 64 * 2);
    assert!(signature_hex.chars().all(|c| c.is_ascii_hexdigit()));
    let body_obj = token_obj.get("body").json_object().expect("token body");
    assert!(
        body_obj.get("token_id").json_str().is_some(),
        "token body must include token_id"
    );
    let token_base64 = value
        .get("token_base64")
        .json_str()
        .expect("token base64 present");
    assert!(!token_base64.is_empty());
    let decoded = decode_token_base64(token_base64).expect("decode token base64");
    assert_eq!(
        decoded.body.token_id,
        body_obj.get("token_id").json_str().expect("token id"),
    );
    decoded
        .verify(
            context
                .app
                .stream_token_issuer
                .as_ref()
                .expect("issuer configured")
                .verifying_key(),
        )
        .expect("runtime-signed token must verify");
}

#[tokio::test]
async fn storage_token_runtime_signer_failures_are_payload_free_and_fail_closed() {
    async fn issue_with_mode(mode: ApiTestStreamTokenSignerMode) -> axum::response::Response {
        let context = token_test_context_with_payload_and_signer_mode(
            b"runtime signer failure fixture".to_vec(),
            mode,
        );
        context
            .issue_default(context.headers("gateway-runtime-signer-test", "runtime-signer-failure"))
            .await
    }

    let unavailable = issue_with_mode(ApiTestStreamTokenSignerMode::Unavailable).await;
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(header_text(unavailable.headers(), RETRY_AFTER), Some("1"));
    let unavailable_value = response_json(unavailable, "collect unavailable response").await;
    assert_value_str(
        &unavailable_value,
        "error",
        "stream token issuance is temporarily unavailable",
    );

    let drifted = issue_with_mode(ApiTestStreamTokenSignerMode::QualificationDrift).await;
    assert_eq!(drifted.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(header_text(drifted.headers(), RETRY_AFTER), Some("1"));
    let drifted_body = collect_body_bytes(drifted.into_body(), "collect drifted response").await;
    let drifted_value: Value =
        norito::json::from_slice(&drifted_body).expect("decode drifted response");
    assert_value_str(
        &drifted_value,
        "error",
        "stream token issuance is temporarily unavailable",
    );
    assert!(!String::from_utf8_lossy(&drifted_body).contains("qualification"));

    for mode in [
        ApiTestStreamTokenSignerMode::Refused,
        ApiTestStreamTokenSignerMode::WrongSignature,
    ] {
        let response = issue_with_mode(mode).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(response.headers().get(RETRY_AFTER).is_none());
        let response_body =
            collect_body_bytes(response.into_body(), "collect signer failure response").await;
        let response_value: Value =
            norito::json::from_slice(&response_body).expect("decode signer failure response");
        assert_value_str(&response_value, "error", "failed to issue stream token");
        let rendered = String::from_utf8_lossy(&response_body);
        assert!(!rendered.contains("pkcs11:"));
        assert!(!rendered.contains("runtime signer"));
        assert!(!rendered.contains("signature"));
    }
}

#[tokio::test]
async fn storage_token_requires_canonical_client_and_nonce_headers() {
    let context = token_test_context();
    for (missing, message) in [
        (HEADER_SORA_NONCE, "missing X-SoraFS-Nonce"),
        (HEADER_SORA_CLIENT, "missing X-SoraFS-Client"),
    ] {
        let mut headers = context.headers(&context.client_id, "required-header-nonce");
        headers.remove(missing);
        let response = context.issue_default(headers).await;
        let value =
            assert_json_response(response, StatusCode::BAD_REQUEST, "collect error body").await;
        let error = value.get("error").json_str().expect("error string");
        assert!(error.contains(message), "unexpected error: {error}");
    }
}

#[tokio::test]
async fn storage_token_rejects_noncanonical_or_oversized_request_fields() {
    let context = token_test_context();

    for (name, value) in [
        (HEADER_SORA_CLIENT, "x".repeat(MAX_CLIENT_ID_BYTES + 1)),
        (HEADER_SORA_CLIENT, "client with spaces".to_string()),
        (HEADER_SORA_NONCE, "x".repeat(MAX_NONCE_BYTES + 1)),
        (HEADER_SORA_NONCE, "nonce with spaces".to_string()),
    ] {
        let mut headers = context.headers("client-a", "nonce-a");
        headers.insert(
            header::HeaderName::from_static(name),
            HeaderValue::from_str(&value).expect("test header"),
        );
        let response = context.issue_default(headers).await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "value={value:?}"
        );
    }

    for manifest in [true, false] {
        let mut request = context.request(TokenOverrides::default());
        if manifest {
            request.manifest_id_hex.push('A');
        } else {
            request.provider_id_hex.make_ascii_uppercase();
        }
        let response = context
            .issue(context.headers("client-a", "nonce-a"), request)
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn storage_token_rejects_provider_mismatch_and_unsafe_overrides() {
    let context = token_test_context();
    for provider in [[0_u8; 32], [0xAC; 32]] {
        let response = context
            .issue(
                context.headers("client-a", "nonce-a"),
                context.request_for_provider(hex::encode(provider), TokenOverrides::default()),
            )
            .await;
        assert!(
            matches!(
                response.status(),
                StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN
            ),
            "unexpected provider-binding status: {}",
            response.status()
        );
    }

    for overrides in [
        TokenOverrides {
            ttl_secs: Some(0),
            ..TokenOverrides::default()
        },
        TokenOverrides {
            max_streams: Some(0),
            ..TokenOverrides::default()
        },
        TokenOverrides {
            rate_limit_bytes: Some(0),
            ..TokenOverrides::default()
        },
        TokenOverrides {
            requests_per_minute: Some(0),
            ..TokenOverrides::default()
        },
        TokenOverrides {
            requests_per_minute: Some(4),
            ..TokenOverrides::default()
        },
    ] {
        let response = context
            .issue(
                context.headers("client-a", "nonce-a"),
                context.request(overrides),
            )
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn stream_token_enforcement_rejects_temporal_policy_and_binding_attacks() {
    let context = token_test_context();
    let manifest = context.manifest();
    let valid_encoded = issue_token_base64(&context, TokenOverrides::default()).await;
    let valid = decode_token_base64(&valid_encoded).expect("decode issued token");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time")
        .as_secs();

    let mut cases = Vec::new();
    let mut body = valid.body.clone();
    body.issued_at = now + MAX_TOKEN_FUTURE_SKEW_SECS + 10;
    body.ttl_epoch = body.issued_at + 60;
    cases.push((body, StatusCode::UNAUTHORIZED));
    let mut body = valid.body.clone();
    body.issued_at = now.saturating_sub(60);
    body.ttl_epoch = now;
    cases.push((body, StatusCode::UNAUTHORIZED));
    let mut body = valid.body.clone();
    body.ttl_epoch = body.issued_at;
    cases.push((body, StatusCode::BAD_REQUEST));
    let mut body = valid.body.clone();
    body.max_streams = 0;
    cases.push((body, StatusCode::BAD_REQUEST));
    let mut body = valid.body.clone();
    body.token_pk_version += 1;
    cases.push((body, StatusCode::UNAUTHORIZED));
    let mut body = valid.body.clone();
    body.provider_id = [0xAC; 32];
    cases.push((body, StatusCode::FORBIDDEN));

    for (body, expected_status) in cases {
        let encoded = signed_test_token(body);
        let response = enforce_stream_token_for_request(
            &context.app,
            &enforcement_headers(&encoded),
            &manifest,
            "test-enforcement-nonce",
            enforcement_route(1),
        )
        .expect_err("adversarial token must be rejected");
        assert_eq!(response.status(), expected_status);
    }

    let mut tampered = valid;
    tampered.signature[0] ^= 0x80;
    let tampered = encode_token_base64(&tampered).expect("encode tampered token");
    let response = enforce_stream_token_for_request(
        &context.app,
        &enforcement_headers(&tampered),
        &manifest,
        "test-enforcement-nonce",
        enforcement_route(1),
    )
    .expect_err("tampered signature rejected");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let oversized = "A".repeat(MAX_STREAM_TOKEN_BASE64_BYTES + 1);
    let response = enforce_stream_token_for_request(
        &context.app,
        &enforcement_headers(&oversized),
        &manifest,
        "test-enforcement-nonce",
        enforcement_route(1),
    )
    .expect_err("oversized token header rejected");
    assert_eq!(
        response.status(),
        StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE
    );

    let response = enforce_stream_token_for_request(
        &context.app,
        &enforcement_headers("not-base64"),
        &manifest,
        "test-enforcement-nonce",
        enforcement_route(1),
    )
    .expect_err("malformed token header rejected");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut duplicate_headers = enforcement_headers(&valid_encoded);
    duplicate_headers.append(
        header::HeaderName::from_static(HEADER_SORA_STREAM_TOKEN),
        header_value(&valid_encoded, "X-SoraFS-Stream-Token"),
    );
    let response = enforce_stream_token_for_request(
        &context.app,
        &duplicate_headers,
        &manifest,
        "test-duplicate-token-header",
        enforcement_route(1),
    )
    .expect_err("duplicate token headers must be rejected before admission");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn storage_token_requires_a_configured_valid_api_credential() {
    let context = token_test_context();
    let base_headers =
        || context.unauthenticated_headers("credential-auth-test", "credential-auth-nonce");
    let missing = context.issue_default(base_headers()).await;
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
    assert!(missing.headers().contains_key(header::WWW_AUTHENTICATE));

    let mut invalid_headers = base_headers();
    invalid_headers.insert(
        crate::HEADER_API_TOKEN,
        HeaderValue::from_static("invalid-credential"),
    );
    let invalid = context.issue_default(invalid_headers).await;
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);

    let mut duplicate_headers = base_headers();
    duplicate_headers.append(
        crate::HEADER_API_TOKEN,
        HeaderValue::from_static(TEST_STREAM_TOKEN_API_TOKEN),
    );
    duplicate_headers.append(
        crate::HEADER_API_TOKEN,
        HeaderValue::from_static(TEST_STREAM_TOKEN_API_TOKEN),
    );
    let duplicate = context.issue_default(duplicate_headers).await;
    assert_eq!(duplicate.status(), StatusCode::UNAUTHORIZED);

    let mut valid_headers = base_headers();
    insert_stream_token_api_credential(&mut valid_headers);
    let valid = context.issue_default(valid_headers.clone()).await;
    assert_eq!(valid.status(), StatusCode::OK);
    assert_eq!(
        header_text(valid.headers(), HEADER_SORA_ISSUANCE_QUOTA_REMAINING),
        Some("2"),
        "rejected credentials must not consume the authenticated quota"
    );

    let app_without_credentials = mk_app_state_for_tests();
    let unavailable =
        authenticated_stream_token_quota_subject(&app_without_credentials, &valid_headers)
            .expect_err("missing server-side credential configuration must fail closed");
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(header_text(unavailable.headers(), RETRY_AFTER), Some("1"));
}

#[tokio::test]
async fn storage_token_client_label_rotation_cannot_escape_credential_quota() {
    let context = token_test_context();

    let expected = ["2", "1", "0"];
    for (idx, quota_remaining) in expected.into_iter().enumerate() {
        let response = context
            .issue_default(context.headers(
                &format!("rotating-label-{idx}"),
                &format!("nonce-quota-{idx}"),
            ))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let remaining = header_text(response.headers(), HEADER_SORA_ISSUANCE_QUOTA_REMAINING)
            .expect("quota header");
        assert_eq!(remaining, quota_remaining);
    }

    let response = context
        .issue_default(context.headers("fresh-label-after-quota", "nonce-quota-3"))
        .await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after = header_text(response.headers(), RETRY_AFTER).expect("retry-after header");
    assert!(retry_after.parse::<u64>().unwrap_or(0) > 0);
    let quota_header = header_text(response.headers(), HEADER_SORA_ISSUANCE_QUOTA_REMAINING)
        .expect("quota header on 429");
    assert_eq!(quota_header, "0");
}

#[tokio::test]
async fn storage_token_returns_not_found_when_disabled() {
    let mut app = unique_app_state(mk_app_state_for_tests());
    let (node, _dir) = sorafs_node_with_temp_storage();
    let payload = b"disabled issuer payload";
    let manifest = manifest_for_payload(0x17, payload);
    let plan = CarBuildPlan::single_file(payload).expect("plan");
    let mut reader = &payload[..];
    let manifest_id_hex = node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");
    app.sorafs_node = node;
    // Leave stream_token_issuer unset to emulate disabled tokens.
    let state = Arc::new(app);

    let headers = storage_request_headers("gateway-disabled", "nonce-disabled");
    let request = StreamTokenRequestDto {
        manifest_id_hex,
        provider_id_hex: hex::encode([0xEF; 32]),
        ttl_secs: None,
        max_streams: None,
        rate_limit_bytes: None,
        requests_per_minute: None,
    };

    let response = handle_post_sorafs_storage_token(State(state), headers, JsonOnly(request)).await;
    let value = assert_json_response(response, StatusCode::NOT_FOUND, "collect error body").await;
    let error_message = value.get("error").json_str().expect("error string");
    assert!(
        error_message.contains("stream token issuance is not enabled"),
        "unexpected error: {error_message}"
    );
}

#[tokio::test]
async fn storage_token_emits_expected_headers() {
    let context = token_test_context();
    let overrides = TokenOverrides {
        ttl_secs: Some(900),
        max_streams: Some(3),
        rate_limit_bytes: Some(1_048_576),
        requests_per_minute: Some(2),
    };
    let response = context
        .issue(
            context.headers("gateway-alpha", "nonce-123"),
            context.request(overrides),
        )
        .await;

    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers().clone();
    assert_eq!(header_text(&headers, HEADER_SORA_NONCE), Some("nonce-123"));
    assert_header_str(&headers, HEADER_SORA_CLIENT, "gateway-alpha");
    assert!(
        header_text(&headers, HEADER_SORA_TOKEN_ID).is_some(),
        "token id header must be present"
    );
    assert_header_str(
        &headers,
        HEADER_SORA_VERIFYING_KEY,
        context.verifying_key_hex.as_str(),
    );
    assert_header_str(&headers, HEADER_SORA_ISSUANCE_QUOTA_REMAINING, "2");
    assert_eq!(header_text(&headers, CACHE_CONTROL), Some("no-store"));

    let value = response_json(response, "collect body").await;
    assert!(
        value.get("token").is_some(),
        "response should contain token payload"
    );
}

#[tokio::test]
async fn car_range_requires_stream_token() {
    let context = token_test_context();
    let manifest = context.manifest();
    let end = manifest.content_length().saturating_sub(1);
    let mut headers =
        base_car_range_headers(manifest.chunk_profile_handle(), 0, end, "nonce-download");
    insert_alias_proof_headers(&mut headers, "alias/test");

    let response = context.car_range(headers, 8080).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn car_range_missing_dag_scope_returns_structured_refusal() {
    let context = token_test_context();
    let manifest = context.manifest();
    let end = manifest.content_length().saturating_sub(1);

    let headers = car_range_headers_without_dag_scope(
        manifest.chunk_profile_handle(),
        0,
        end,
        "nonce-download",
    );

    let response = context.car_range(headers, 8082).await;
    assert_eq!(response.status(), StatusCode::PRECONDITION_REQUIRED);

    let request_id_header = response
        .headers()
        .get(HeaderName::from_static(HEADER_SORA_REQUEST_ID))
        .expect("request id header present");
    let request_id = request_id_header
        .to_str()
        .expect("request id header must be ASCII");
    assert!(
        !request_id.is_empty(),
        "request id header should not be empty"
    );

    let value = response_json(response, "collect refusal body").await;
    assert_eq!(
        value.get("error"),
        Some(&Value::String("missing_header".into()))
    );
    let reason = value
        .get("reason")
        .json_str()
        .expect("reason field present");
    assert!(
        reason.contains("dag-scope"),
        "reason should mention dag-scope"
    );
    let header_value = json_path(&value, &["details", "header"])
        .json_str()
        .expect("details.header present");
    assert_eq!(header_value, "Sora-Dag-Scope");
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn car_range_missing_dag_scope_increments_refusal_metric() {
    let context = token_test_context();
    let manifest = context.manifest();
    let end = manifest.content_length().saturating_sub(1);
    let label_values = [
        "missing_header",
        manifest.chunk_profile_handle(),
        "",
        TELEMETRY_ENDPOINT_CAR_RANGE,
    ];

    let metrics_before = context.app.telemetry.metrics().await;
    let counter_before = metrics_before
        .torii_sorafs_gateway_refusals_total
        .with_label_values(&label_values)
        .get();

    let headers = car_range_headers_without_dag_scope(
        manifest.chunk_profile_handle(),
        0,
        end,
        "nonce-download",
    );

    let response = context.car_range(headers, 8090).await;
    assert_eq!(response.status(), StatusCode::PRECONDITION_REQUIRED);

    let metrics_after = context.app.telemetry.metrics().await;
    let counter_after = metrics_after
        .torii_sorafs_gateway_refusals_total
        .with_label_values(&label_values)
        .get();
    assert_eq!(
        counter_after,
        counter_before + 1,
        "gateway refusal counter should increment for missing dag-scope header"
    );
}

#[tokio::test]
async fn car_range_accepts_valid_stream_token() {
    let context = token_test_context();
    let (manifest, headers) = context
        .full_car_alias_headers("nonce-download", TokenOverrides::default())
        .await;
    let end = manifest.content_length().saturating_sub(1);
    let expected_length = manifest.content_length();

    let response = context.car_range(headers, 8081).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    let (parts, body) = response.into_parts();
    let headers = parts.headers;
    let body_bytes = collect_body_bytes(body, "collect CAR body").await;
    let car_bytes = body_bytes.to_vec();

    assert_eq!(header_text(&headers, header::CONTENT_TYPE), Some(MIME_CAR));
    let expected_length_header = car_bytes.len().to_string();
    assert_header_name(
        &headers,
        header::CONTENT_LENGTH,
        expected_length_header.as_str(),
    );
    assert_ech_tls_state(&headers);
    let chunk_range_header = header_text(
        &headers,
        header::HeaderName::from_static(HEADER_SORA_CHUNK_RANGE),
    )
    .expect("chunk range header present");

    let manifest_v1 = manifest.load_manifest().expect("load manifest");
    let chunk_profile = chunk_profile_for_manifest(&manifest_v1).expect("resolve chunk profile");
    let taikai_hint =
        sorafs_car::taikai_segment_hint_from_sorafs_manifest(&manifest_v1).expect("taikai hint");
    let full_plan = manifest.to_car_plan_with_hint(chunk_profile, taikai_hint);
    let expected_range = 0..=end;
    let report =
        CarVerifier::verify_block_car(&manifest_v1, &full_plan, &car_bytes, expected_range.clone())
            .expect("CAR verification");

    assert_eq!(
        report.payload_bytes, expected_length,
        "verified payload length must match manifest length"
    );
    assert_eq!(
        report.payload_range, expected_range,
        "verified payload range should equal requested range"
    );
    assert_eq!(
        report.chunk_indices.len(),
        manifest.chunk_count(),
        "full range should contain every manifest chunk"
    );
    assert!(
        chunk_range_header.contains(&format!("chunks={}", report.chunk_indices.len())),
        "chunk range header must report the verified chunk count"
    );
}

#[tokio::test]
async fn car_range_streams_verified_middle_chunk_window() {
    let payload_len = sorafs_chunker::ChunkProfile::DEFAULT.max_size * 3 + 17;
    let payload = (0..payload_len)
        .map(|idx| (idx as u8).wrapping_mul(37).wrapping_add(11))
        .collect::<Vec<_>>();
    let context = token_test_context_with_payload(payload);
    let manifest = context.manifest();
    assert!(
        manifest.chunk_count() >= 3,
        "fixture must produce at least three chunks"
    );
    let first_chunk = manifest.chunk(1).expect("second chunk metadata");
    let second_chunk = manifest.chunk(2).expect("third chunk metadata");
    let range_start = first_chunk.offset;
    let range_end = second_chunk
        .offset
        .checked_add(u64::from(second_chunk.length))
        .and_then(|value| value.checked_sub(1))
        .expect("non-empty second chunk");
    let requested_range = range_start..=range_end;
    let expected_chunk_count = 2usize;
    let token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;

    let mut headers = base_car_range_headers(
        manifest.chunk_profile_handle(),
        range_start,
        range_end,
        "middle-window",
    );
    insert_stream_token_header(&mut headers, &token_base64);
    insert_alias_proof_headers(&mut headers, "alias/test");

    let response = context.car_range(headers, 8086).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    let (parts, body) = response.into_parts();
    let headers = parts.headers;
    let body_bytes = collect_body_bytes(body, "collect middle CAR body").await;
    let car_bytes = body_bytes.to_vec();

    let manifest_v1 = manifest.load_manifest().expect("load manifest");
    let chunk_profile = chunk_profile_for_manifest(&manifest_v1).expect("resolve chunk profile");
    let taikai_hint =
        sorafs_car::taikai_segment_hint_from_sorafs_manifest(&manifest_v1).expect("taikai hint");
    let full_plan = manifest.to_car_plan_with_hint(chunk_profile, taikai_hint);
    let report = CarVerifier::verify_block_car(
        &manifest_v1,
        &full_plan,
        &car_bytes,
        requested_range.clone(),
    )
    .expect("middle CAR verification");

    assert_eq!(report.payload_range, requested_range);
    assert_eq!(report.chunk_indices, vec![1, 2]);
    assert_eq!(
        report.payload_bytes,
        u64::from(first_chunk.length) + u64::from(second_chunk.length)
    );
    let expected_content_range = format!(
        "bytes {range_start}-{range_end}/{}",
        manifest.content_length()
    );
    assert_header_name(
        &headers,
        header::CONTENT_RANGE,
        expected_content_range.as_str(),
    );
    let chunk_range_header = header_text(
        &headers,
        header::HeaderName::from_static(HEADER_SORA_CHUNK_RANGE),
    )
    .expect("chunk range header present");
    assert!(
        chunk_range_header.contains(&format!("chunks={expected_chunk_count}")),
        "chunk range header must report only the served middle chunks"
    );
}

#[tokio::test]
async fn car_range_emits_gateway_headers() {
    let context = token_test_context();
    let (manifest, headers) = context
        .full_car_alias_headers("nonce-download", TokenOverrides::default())
        .await;

    let response = context.car_range(headers, 8082).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);

    let (parts, _) = response.into_parts();
    let headers = parts.headers;

    assert_ech_tls_state(&headers);

    let expected_content_cid_hex = hex::encode(manifest.manifest_cid());
    assert_eq!(
        header_text(&headers, HeaderName::from_static(HEADER_SORA_CONTENT_CID)),
        Some(expected_content_cid_hex.as_str()),
        "Sora-Content-CID must match manifest root CID"
    );
}

#[tokio::test]
async fn car_range_enforces_request_quota() {
    let context = token_test_context();
    let manifest = context.manifest();
    let end = manifest.content_length().saturating_sub(1);
    let token_base64 = issue_token_base64(
        &context,
        TokenOverrides {
            requests_per_minute: Some(1),
            ..TokenOverrides::default()
        },
    )
    .await;

    let mut first_headers =
        base_car_range_headers(manifest.chunk_profile_handle(), 0, end, "quota-nonce");
    insert_stream_token_header(&mut first_headers, &token_base64);
    insert_alias_proof_headers(&mut first_headers, "alias/test");
    let second_headers = first_headers.clone();

    let first_response = context.car_range(first_headers, 8083).await;
    assert_eq!(first_response.status(), StatusCode::PARTIAL_CONTENT);

    let second_response = context.car_range(second_headers, 8084).await;
    assert_eq!(second_response.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after = second_response
        .headers()
        .get(RETRY_AFTER)
        .expect("retry-after header present")
        .to_str()
        .expect("retry-after header must be ASCII")
        .parse::<u32>()
        .expect("retry-after header numeric");
    assert!(
        (1..=60).contains(&retry_after),
        "retry-after must be between 1 and 60 seconds (got {retry_after})"
    );
    assert_json_error(
        second_response,
        StatusCode::TOO_MANY_REQUESTS,
        "collect quota response body",
        "stream token request quota exceeded",
    )
    .await;
}

#[tokio::test]
async fn car_range_requires_manifest_envelope_when_policy_enabled() {
    let mut context = token_test_context();
    let mut app_inner = unique_app_state(context.app);
    app_inner.sorafs_gateway_config.require_manifest_envelope = true;
    rebuild_test_gateway_security(&mut app_inner);
    context.app = Arc::new(app_inner);

    let (_, headers) = context
        .full_car_headers("nonce-download", TokenOverrides::default())
        .await;

    let response = context.car_range(headers, 8085).await;
    assert_manifest_envelope_required(response, "collect body bytes").await;
}

fn storage_fetch_envelope_fixture(
    payload: &[u8],
    require_manifest_envelope: bool,
    ingest_context: &'static str,
) -> (SharedAppState, TempDir, String) {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, storage_dir) = sorafs_node_with_temp_storage();
    inner.sorafs_node = node;
    inner.sorafs_gateway_config.enforce_admission = false;
    inner.sorafs_gateway_config.require_manifest_envelope = require_manifest_envelope;
    rebuild_test_gateway_security(&mut inner);
    let state = Arc::new(inner);

    let plan = CarBuildPlan::single_file(payload).expect("canonical chunk plan");
    let manifest = manifest_builder_for_plan(&plan, payload)
        .build()
        .expect("manifest");
    let mut reader = payload;
    let manifest_id_hex = state
        .sorafs_node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect(ingest_context);
    (state, storage_dir, manifest_id_hex)
}

#[tokio::test]
async fn storage_fetch_requires_manifest_envelope_when_policy_enabled() {
    let payload = b"sorafs fetch manifest envelope enforcement payload";
    let (state, _dir, manifest_id_hex) =
        storage_fetch_envelope_fixture(payload, true, "provider-internal envelope fixture ingest");

    let headers = storage_request_headers("fetch-client", "fetch-nonce");

    let fetch_request = full_storage_fetch_request(manifest_id_hex, payload);

    let response = handle_post_sorafs_storage_fetch(
        State(state.clone()),
        headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8093))),
        JsonOnly(fetch_request),
    )
    .await;

    assert_manifest_envelope_required(response, "collect fetch body").await;
}

#[tokio::test]
async fn storage_fetch_fails_closed_without_authoritative_provider_identity() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();
    inner.sorafs_node = node;
    inner.sorafs_gateway_test_provider_id = None;
    inner.sorafs_gateway_config.require_manifest_envelope = false;
    inner.sorafs_gateway_config.enforce_admission = true;
    inner.sorafs_gateway_config.enforce_capabilities = true;
    inner.sorafs_admission = Some(Arc::new(AdmissionRegistry::empty()));
    rebuild_test_gateway_security(&mut inner);
    let state = Arc::new(inner);

    let payload = b"sorafs fetch provider enforcement payload";
    let manifest = manifest_for_payload(0x23, payload);
    let plan = plan_for_pin_payload(&manifest, payload);
    let mut reader = payload.as_slice();
    let manifest_id_hex = state
        .sorafs_node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("provider-internal provider-identity fixture ingest");

    assert!(
        state.sorafs_node.capacity_usage().provider_id.is_none(),
        "fixture should not advertise a provider id"
    );

    let headers = storage_request_headers("provider-check", "missing-provider");

    let fetch_request = full_storage_fetch_request(manifest_id_hex, payload);

    let response = handle_post_sorafs_storage_fetch(
        State(state.clone()),
        headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8100))),
        JsonOnly(fetch_request),
    )
    .await;

    assert_json_error(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        "collect response body",
        "gateway_compliance_unavailable",
    )
    .await;
}

#[tokio::test]
async fn storage_chunk_requires_manifest_envelope_when_policy_enabled() {
    let mut context = token_test_context();
    let manifest = context.manifest();
    let chunk_digest_hex = hex::encode(manifest.chunk(0).expect("chunk metadata present").digest);
    let token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;

    let mut headers = base_chunk_headers(manifest.chunk_profile_handle(), "chunk-nonce");
    insert_stream_token_header(&mut headers, &token_base64);

    // Enable manifest envelope enforcement for this test and rebuild policy handles.
    let mut app_inner = unique_app_state(context.app);
    app_inner.sorafs_gateway_config.require_manifest_envelope = true;
    rebuild_test_gateway_security(&mut app_inner);
    context.app = Arc::new(app_inner);

    let response = context.chunk_range(chunk_digest_hex, headers, 8096).await;
    assert_manifest_envelope_required(response, "collect chunk body").await;
}

#[tokio::test]
async fn storage_fetch_allows_missing_manifest_envelope_when_policy_disabled() {
    let payload = b"sorafs fetch manifest envelope optional payload";
    let (state, _dir, manifest_id_hex) = storage_fetch_envelope_fixture(
        payload,
        false,
        "provider-internal optional-envelope fixture ingest",
    );

    let headers = storage_request_headers("fetch-client-optional", "fetch-nonce-optional");

    let fetch_request = full_storage_fetch_request(manifest_id_hex, payload);
    let expected_manifest_id = fetch_request.manifest_id_hex.clone();

    let response = handle_post_sorafs_storage_fetch(
        State(state.clone()),
        headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8097))),
        JsonOnly(fetch_request),
    )
    .await;

    let value = ok_json(response, "collect fetch body").await;
    assert_eq!(
        value.get("manifest_id_hex"),
        Some(&Value::String(expected_manifest_id))
    );
}

#[tokio::test]
async fn car_range_allows_missing_manifest_envelope_when_policy_disabled() {
    let mut context = token_test_context();
    let mut inner = unique_app_state(context.app);
    let mut gateway_config = inner.sorafs_gateway_config.clone();
    gateway_config.require_manifest_envelope = false;
    inner.sorafs_gateway_config = gateway_config;
    rebuild_test_gateway_security(&mut inner);
    context.app = Arc::new(inner);
    let (_, headers) = context
        .full_car_headers("nonce-optional-envelope", TokenOverrides::default())
        .await;

    let response = context.car_range(headers, 8094).await;

    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
}

#[tokio::test]
async fn storage_fetch_requires_capability_when_enforced() {
    let fixture = make_signed_advert();
    let mut inner = unique_app_state(app_state_with_seeded_cache(&fixture));
    inner.sorafs_gateway_config.enforce_admission = false;
    inner.sorafs_gateway_config.enforce_capabilities = true;
    rebuild_test_gateway_security(&mut inner);
    let state = Arc::new(inner);

    let payload = b"sorafs capability enforcement payload";
    let plan = CarBuildPlan::single_file(payload).expect("canonical chunk plan");
    let manifest = manifest_builder_for_plan(&plan, payload)
        .build()
        .expect("manifest");

    seed_paid_pin_record_for_payload(&state, &manifest, payload);
    let mut reader = payload.as_slice();
    let manifest_id_hex = state
        .sorafs_node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("provider-internal capability fixture ingest");

    let provider_bytes = fixture.provider_id();
    let provider_id_hex = hex::encode(provider_bytes);
    let manifest_envelope_b64 =
        signed_manifest_envelope_b64(&paid_pin_record_for_manifest(&state, &manifest), 0x4C);

    let make_headers = |nonce: &str| {
        let mut headers = storage_request_headers("capability-client", nonce);
        headers.insert(
            header::HeaderName::from_static(HEADER_SORA_NAME),
            HeaderValue::from_static("alias@capability.dataspace"),
        );
        headers.insert(
            header::HeaderName::from_static(HEADER_SORA_PROOF),
            alias_proof_header("alias@capability.dataspace"),
        );
        headers.insert(
            header::HeaderName::from_static(HEADER_SORA_MANIFEST_ENVELOPE),
            header_value(&manifest_envelope_b64, HEADER_SORA_MANIFEST_ENVELOPE),
        );
        headers
    };

    let make_request = || full_storage_fetch_request(manifest_id_hex.clone(), payload);

    // Capability advertised via discovery should allow fetch.
    let response_success = handle_post_sorafs_storage_fetch(
        State(state.clone()),
        make_headers("capability-allowed"),
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8094))),
        JsonOnly(make_request()),
    )
    .await;
    assert_eq!(response_success.status(), StatusCode::OK);

    // Capability override denies chunk-range fetch (missing capability branch).
    state
        .sorafs_chunk_range_overrides
        .insert(provider_bytes, false);
    let response_missing = handle_post_sorafs_storage_fetch(
        State(state.clone()),
        make_headers("capability-missing"),
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8095))),
        JsonOnly(make_request()),
    )
    .await;
    assert_capability_refusal(response_missing, "capability_missing", &provider_id_hex).await;

    // Drop override so capability state becomes unknown.
    state.sorafs_chunk_range_overrides.remove(&provider_bytes);
    if let Some(cache) = &state.sorafs_cache {
        let mut guard = cache
            .try_write()
            .expect("expire cached provider advert entry");
        guard.prune_stale(fixture.expires_at().saturating_add(TTL_SECS));
    }

    let response_unknown = handle_post_sorafs_storage_fetch(
        State(state.clone()),
        make_headers("capability-unknown"),
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8096))),
        JsonOnly(make_request()),
    )
    .await;
    assert_capability_refusal(
        response_unknown,
        "capability_state_unknown",
        &provider_id_hex,
    )
    .await;

    // Advertise capability (override) and ensure the fetch succeeds.
    state
        .sorafs_chunk_range_overrides
        .insert(provider_bytes, true);
    let response_restored = handle_post_sorafs_storage_fetch(
        State(state),
        make_headers("capability-restored"),
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8097))),
        JsonOnly(make_request()),
    )
    .await;
    let restored_value = ok_json(response_restored, "collect restored fetch body").await;
    let data_b64 = restored_value
        .get("data_b64")
        .json_str()
        .expect("payload base64");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(data_b64.as_bytes())
        .expect("decode permitted payload");
    assert_eq!(decoded, payload);
}

#[tokio::test]
async fn car_and_chunk_ranges_enforce_capability_when_enabled() {
    // CAR range case.
    let fixture = make_signed_advert();
    let context =
        capability_token_context(&fixture, b"capability enforcement car payload".to_vec());
    let manifest = context.manifest();
    let chunker_handle = manifest.chunk_profile_handle().to_string();
    let content_length = manifest.content_length();
    let token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;
    assert_range_capability_enforcement(
        &context,
        &fixture,
        8088,
        StatusCode::PARTIAL_CONTENT,
        |nonce, port| {
            context.car_range(
                car_range_headers(&chunker_handle, content_length, &token_base64, nonce),
                port,
            )
        },
    )
    .await;

    // Chunk range case.
    let fixture = make_signed_advert();
    let context =
        capability_token_context(&fixture, b"capability enforcement chunk payload".to_vec());
    let manifest = context.manifest();
    let chunk_digest_hex = hex::encode(manifest.chunk(0).expect("chunk metadata present").digest);
    let chunker_handle = manifest.chunk_profile_handle().to_string();
    let token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;
    assert_range_capability_enforcement(&context, &fixture, 8091, StatusCode::OK, |nonce, port| {
        context.chunk_range(
            chunk_digest_hex.clone(),
            chunk_range_headers(&chunker_handle, &chunk_digest_hex, &token_base64, nonce),
            port,
        )
    })
    .await;
}

#[tokio::test]
async fn car_range_rejects_provider_without_admission() {
    let mut context = token_test_context();
    let mut app_inner = unique_app_state(context.app);
    app_inner.sorafs_admission = Some(Arc::new(AdmissionRegistry::empty()));
    let mut gateway_config = app_inner.sorafs_gateway_config.clone();
    gateway_config.enforce_admission = true;
    app_inner.sorafs_gateway_config = gateway_config;
    rebuild_test_gateway_security(&mut app_inner);
    context.app = Arc::new(app_inner);

    let (_, mut headers) = context
        .full_car_headers("nonce-admission", TokenOverrides::default())
        .await;
    insert_manifest_envelope_header(&mut headers, "dummy");

    let response = context.car_range(headers, 8087).await;
    let value = assert_json_error(
        response,
        StatusCode::PRECONDITION_FAILED,
        "collect body bytes",
        "provider_not_admitted",
    )
    .await;
    assert_eq!(
        value.get("provider_id_hex"),
        Some(&Value::String(context.provider_id_hex.clone()))
    );
}

#[tokio::test]
async fn car_range_rate_limits_repeated_clients() {
    let mut context = token_test_context();
    let mut app_inner = unique_app_state(context.app);
    let mut gateway_config = app_inner.sorafs_gateway_config.clone();
    gateway_config.enforce_admission = false;
    gateway_config.rate_limit.max_requests = Some(NonZeroU32::new(1).expect("non-zero"));
    gateway_config.rate_limit.window = Duration::from_mins(1);
    gateway_config.rate_limit.ban = None;
    app_inner.sorafs_gateway_config = gateway_config;
    rebuild_test_gateway_security(&mut app_inner);
    context.app = Arc::new(app_inner);

    let (_, mut headers) = context
        .full_car_headers("nonce-rate-0", TokenOverrides::default())
        .await;
    insert_manifest_envelope_header(&mut headers, "dummy");
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_CLIENT),
        HeaderValue::from_static("gateway-alpha"),
    );

    let success_response = context.car_range(headers.clone(), 8092).await;
    assert_eq!(success_response.status(), StatusCode::PARTIAL_CONTENT);
    let tls_header = header_text(
        success_response.headers(),
        HeaderName::from_static(SORA_TLS_STATE_HEADER),
    )
    .expect("tls state header present");
    assert!(
        tls_header.starts_with("ech-"),
        "header value should advertise ECH state"
    );

    let mut throttled_headers = headers;
    throttled_headers.insert(
        header::HeaderName::from_static(HEADER_SORA_NONCE),
        HeaderValue::from_static("nonce-rate-1"),
    );

    let throttled = context.car_range(throttled_headers, 8092).await;
    assert_json_error(
        throttled,
        StatusCode::TOO_MANY_REQUESTS,
        "collect body bytes",
        "rate_limited",
    )
    .await;
}

#[tokio::test]
async fn car_range_rate_limit_uses_forwarded_client_ip_from_trusted_proxy() {
    let mut context = token_test_context();
    let mut app_inner = unique_app_state(context.app);
    let mut gateway_config = app_inner.sorafs_gateway_config.clone();
    gateway_config.enforce_admission = false;
    gateway_config.rate_limit.max_requests = Some(NonZeroU32::new(1).expect("non-zero"));
    gateway_config.rate_limit.window = Duration::from_mins(1);
    gateway_config.rate_limit.ban = None;
    app_inner.sorafs_gateway_config = gateway_config;
    rebuild_test_gateway_security(&mut app_inner);
    app_inner.trusted_proxy_nets = Arc::new(crate::limits::parse_cidrs(&["127.0.0.0/8".into()]));
    context.app = Arc::new(app_inner);

    let manifest = context.manifest();
    let end = manifest.content_length().saturating_sub(1);
    let trusted_token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;
    let untrusted_token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;
    let trusted_proxy = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8093)));
    let untrusted_remote = ConnectInfo(SocketAddr::from(([198, 51, 100, 10], 8093)));

    let build_headers = |nonce: &'static str,
                         forwarded_ip: Option<&'static str>,
                         token_base64: &str| {
        let mut headers = base_car_range_headers(manifest.chunk_profile_handle(), 0, end, nonce);
        insert_stream_token_header(&mut headers, token_base64);
        insert_manifest_envelope_header(&mut headers, "dummy");
        headers.insert(
            header::HeaderName::from_static(HEADER_SORA_CLIENT),
            HeaderValue::from_static("gateway-alpha"),
        );
        if let Some(ip) = forwarded_ip {
            headers.insert(
                header::HeaderName::from_static(crate::limits::FORWARDED_FOR_HEADER),
                HeaderValue::from_static(ip),
            );
        }
        headers
    };

    let response = context
        .car_range_from(
            build_headers("nonce-fwd-a-0", Some("203.0.113.10"), &trusted_token_base64),
            trusted_proxy.clone(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);

    let response = context
        .car_range_from(
            build_headers("nonce-fwd-b-0", Some("203.0.113.11"), &trusted_token_base64),
            trusted_proxy.clone(),
        )
        .await;
    assert_eq!(
        response.status(),
        StatusCode::PARTIAL_CONTENT,
        "distinct forwarded client IPs should not share one gateway bucket"
    );

    let response = context
        .car_range_from(
            build_headers("nonce-fwd-a-1", Some("203.0.113.10"), &trusted_token_base64),
            trusted_proxy,
        )
        .await;
    assert_eq!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "reusing the same trusted forwarded client IP should hit the same gateway bucket"
    );

    let response = context
        .car_range_from(
            build_headers(
                "nonce-untrusted-0",
                Some("203.0.113.10"),
                &untrusted_token_base64,
            ),
            untrusted_remote,
        )
        .await;
    assert_eq!(
        response.status(),
        StatusCode::PARTIAL_CONTENT,
        "untrusted peers must not inherit the trusted client's forwarded-IP bucket"
    );
}

#[tokio::test]
async fn car_range_rejects_corrupted_payload() {
    let context = token_test_context();
    let manifest = context.manifest();
    let chunk_path = manifest.chunk(0).expect("chunk metadata").path.clone();

    let mut chunk_bytes = std::fs::read(&chunk_path).expect("read chunk bytes");
    if let Some(first) = chunk_bytes.first_mut() {
        *first ^= 0xAA;
    }
    std::fs::write(&chunk_path, &chunk_bytes).expect("write corrupted chunk");
    let (_, headers) = context
        .full_car_alias_headers("nonce-download", TokenOverrides::default())
        .await;

    let response = context.car_range(headers, 8084).await;
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let (parts, body) = response.into_parts();
    assert_eq!(parts.status, StatusCode::UNPROCESSABLE_ENTITY);
    let body_bytes = collect_body_bytes(body, "collect error body bytes").await;
    let value: Value = norito::json::from_slice(&body_bytes).expect("decode error response JSON");
    let error_str = value.get("error").json_str().unwrap_or_default();
    assert!(
        error_str.contains("car verification failed"),
        "unexpected error message: {error_str}"
    );
}

#[tokio::test]
async fn car_range_enforces_rate_limit_bytes() {
    let context = token_test_context();
    let manifest = context.manifest();
    let limited_bytes = manifest.content_length().saturating_sub(1);
    let overrides = TokenOverrides {
        rate_limit_bytes: Some(limited_bytes),
        ..TokenOverrides::default()
    };
    let (_, headers) = context
        .full_car_alias_headers("nonce-download", overrides)
        .await;

    let response = context.car_range(headers, 8085).await;
    let (parts, body) = response.into_parts();
    let status = parts.status;
    let body_bytes = collect_body_bytes(body, "collect rate-limit response body").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let value: Value = norito::json::from_slice(&body_bytes).expect("decode rate-limit response");
    assert_value_str(&value, "error", "stream token rate limit exceeded");
}

#[tokio::test]
async fn car_range_accepts_multi_chunk_requests_with_small_stream_budget() {
    let payload = vec![0xDD; 2 * 1024 * 1024];
    let context = token_test_context_with_payload(payload);
    let manifest = context.manifest();
    assert!(
        manifest.chunk_count() > 4,
        "expected multi-chunk manifest for test"
    );
    let full_slice = manifest
        .chunk_slice(0, manifest.content_length() as usize)
        .expect("derive full chunk slice");
    assert_eq!(
        full_slice.start_index, 0,
        "chunk slice should start at the first chunk"
    );
    assert_eq!(
        full_slice.chunk_count(),
        manifest.chunk_count(),
        "slice should cover all chunks for full-range request"
    );
    let overrides = TokenOverrides {
        max_streams: Some(4),
        ..TokenOverrides::default()
    };
    let (_, headers) = context.full_car_headers("nonce-download", overrides).await;

    let response = context.car_range(headers, 0).await;
    let status = response.status();
    if status != StatusCode::PARTIAL_CONTENT {
        let (_, resp_body) = response.into_parts();
        let body = collect_body_bytes(resp_body, "collect failure body").await;
        panic!(
            "expected 206 PARTIAL_CONTENT, got {} with body {}",
            status,
            String::from_utf8_lossy(&body)
        );
    }
}

#[tokio::test]
async fn chunk_range_accepts_valid_stream_token() {
    let context = token_test_context();
    let manifest = context.manifest();
    let chunk_record = manifest.chunk(0).expect("chunk record");
    let chunk_digest_hex = hex::encode(chunk_record.digest);
    let token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;

    let mut headers = base_chunk_headers(manifest.chunk_profile_handle(), "nonce-chunk");
    insert_stream_token_header(&mut headers, &token_base64);
    insert_alias_proof_headers(&mut headers, "alias/test");

    let response = context.chunk_range(chunk_digest_hex, headers, 8082).await;
    let (parts, _) = response.into_parts();
    assert_eq!(parts.status, StatusCode::OK);
    assert_ech_tls_state(&parts.headers);
}
