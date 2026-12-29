#[tokio::test]
async fn prepare_rejects_source_conflicting_publish_intent_before_publication() {
    let root = secure_temp_dir();
    let mut view = runtime_boundary_view(root.path());
    let now = current_unix_timestamp_seconds().saturating_sub(1);
    let mut source = signed_source(1, 0x6e, now);
    materialize_source_snapshot(
        view.source_dir.as_deref().expect("test source directory"),
        &mut source,
    );
    let publisher_key_hex = hex::encode(&source.head.head_signature.public_key);
    view.producer_publisher_public_key_hex = Some(publisher_key_hex.clone());
    view.service.publisher_public_key_hex = Some(publisher_key_hex);
    view.service.allow_head_bootstrap = true;

    let (head_endpoint, head_state, task) = spawn_signed_head(SignedHeadInner::default()).await;
    view.service.signed_head_url = Some(head_endpoint.url.to_string());
    let checkpoint_provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    seed_producer_checkpoint(
        &checkpoint_provider,
        view.source_dir.as_deref().expect("test source directory"),
        &source,
    );
    let conflicting_source = signed_source(1, 0x6f, now);
    save_publish_intent(
        &test_checkpoint_store(checkpoint_provider.clone()),
        None,
        &intent_from_source(&conflicting_source),
    )
    .expect("seed independently valid but source-conflicting intent");

    let error =
        prepare_governance_dag_service_from_view(view, test_runtime_providers(checkpoint_provider))
            .await
            .err()
            .expect("prepare must reconcile the durable intent against the source");
    assert!(
        error.to_string().contains("source forked")
            || error.to_string().contains("incompatible with the source")
    );
    assert_eq!(head_state.0.lock().await.put_count, 0);
    task.abort();
}

#[tokio::test]
async fn sealed_producer_intent_blocks_all_publication_io_before_checkpoint_commit() {
    let root = secure_temp_dir();
    let mut view = runtime_boundary_view(root.path());
    let now = current_unix_timestamp_seconds().saturating_sub(2);
    let previous_source = signed_source(1, 0x70, now);
    let mut visible_uncommitted_source = signed_source(2, 0x70, now);
    let source_dir = view.source_dir.as_deref().expect("test source directory");
    materialize_source_snapshot(source_dir, &mut visible_uncommitted_source);
    let publisher_key_hex = hex::encode(&visible_uncommitted_source.head.head_signature.public_key);
    view.producer_publisher_public_key_hex = Some(publisher_key_hex.clone());
    view.service.publisher_public_key_hex = Some(publisher_key_hex);

    let request_count = Arc::new(AtomicU64::new(0));
    let router = Router::new()
        .fallback(any(count_unexpected_publication_io))
        .with_state(request_count.clone());
    let (endpoint, task) = spawn_router(router, "/").await;
    view.service.ipfs_api_url = Some(endpoint.url.to_string());
    view.service.signed_head_url = Some(endpoint.url.to_string());

    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let producer_checkpoint = seed_producer_checkpoint(&provider, source_dir, &previous_source);
    let intent = GovernanceDagSealedStateRecord::new(
        GovernanceDagSealedStateSlot::ProducerPublishIntent,
        producer_checkpoint.generation.saturating_add(1),
        vec![0xA5],
    );
    provider
        .compare_and_swap(
            GovernanceDagSealedStateSlot::ProducerPublishIntent,
            None,
            intent,
        )
        .expect("pause producer after sealing its intent");

    let mut service = Service::from_view(view, test_runtime_providers(provider))
        .await
        .expect("construct service without performing public I/O");
    let error = service
        .reconcile_once()
        .await
        .expect_err("uncommitted producer transaction must block reconciliation");
    assert!(error.to_string().contains("active sealed publish intent"));
    assert_eq!(
        request_count.load(AtomicOrdering::SeqCst),
        0,
        "service must perform no Kubo or public-head I/O before producer checkpoint commit"
    );
    task.abort();
}

#[tokio::test]
async fn substituted_producer_binding_fails_before_all_publication_io() {
    let request_count = Arc::new(AtomicU64::new(0));
    let router = Router::new()
        .fallback(any(count_unexpected_publication_io))
        .with_state(request_count.clone());
    let (endpoint, task) = spawn_router(router, "/").await;

    for substitution in ["handle", "revision", "policy", "peer", "key"] {
        let root = secure_temp_dir();
        let mut view = runtime_boundary_view(root.path());
        let mut source = signed_source(1, 0x78, current_unix_timestamp_seconds().saturating_sub(1));
        let source_dir = view.source_dir.as_deref().expect("test source directory");
        materialize_source_snapshot(source_dir, &mut source);
        let publisher_key_hex = hex::encode(&source.head.head_signature.public_key);
        view.producer_publisher_public_key_hex = Some(publisher_key_hex.clone());
        view.service.publisher_public_key_hex = Some(publisher_key_hex);
        view.service.ipfs_api_url = Some(endpoint.url.to_string());
        view.service.signed_head_url = Some(endpoint.url.to_string());

        let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        let mut checkpoint = producer_checkpoint_from_source(source_dir, &source);
        match substitution {
            "handle" => {
                checkpoint.signer_handle = "hsm:governance/source-signer:alternate".to_owned();
            }
            "revision" => checkpoint.signer_revision = 2,
            "policy" => checkpoint.signer_policy_digest = [0x84; 32],
            "peer" => checkpoint.publisher_peer_id = b"12D3KooWGovernanceAlternate".to_vec(),
            "key" => checkpoint.publisher_public_key = [0x55; 32],
            _ => unreachable!("enumerated producer substitution"),
        }
        let record = GovernanceDagSealedStateRecord::new(
            GovernanceDagSealedStateSlot::ProducerCheckpoint,
            checkpoint.block_count.saturating_add(1),
            norito::to_bytes(&checkpoint).expect("encode substituted producer checkpoint"),
        );
        provider
            .compare_and_swap(
                GovernanceDagSealedStateSlot::ProducerCheckpoint,
                None,
                record,
            )
            .expect("seed substituted producer checkpoint");

        let mut service = Service::from_view(view, test_runtime_providers(provider))
            .await
            .expect("construct service without performing public I/O");
        let error = service
            .reconcile_once()
            .await
            .expect_err("producer binding substitution must fail closed");
        assert!(
            error.to_string().contains("identity or generation"),
            "unexpected {substitution} substitution error: {error}"
        );
        assert_eq!(
            request_count.load(AtomicOrdering::SeqCst),
            0,
            "{substitution} substitution reached Kubo or public-head I/O"
        );
    }
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn replaced_source_or_state_root_fails_before_all_publication_io() {
    let request_count = Arc::new(AtomicU64::new(0));
    let router = Router::new()
        .fallback(any(count_unexpected_publication_io))
        .with_state(request_count.clone());
    let (endpoint, task) = spawn_router(router, "/").await;

    for replaced_role in ["source", "state"] {
        let root = secure_temp_dir();
        let mut view = runtime_boundary_view(root.path());
        let mut source = signed_source(1, 0x79, current_unix_timestamp_seconds().saturating_sub(1));
        let source_dir = view
            .source_dir
            .clone()
            .expect("test source directory is configured");
        let state_dir = view
            .service
            .state_dir
            .clone()
            .expect("test state directory is configured");
        materialize_source_snapshot(&source_dir, &mut source);
        let publisher_key_hex = hex::encode(&source.head.head_signature.public_key);
        view.producer_publisher_public_key_hex = Some(publisher_key_hex.clone());
        view.service.publisher_public_key_hex = Some(publisher_key_hex);
        view.service.ipfs_api_url = Some(endpoint.url.to_string());
        view.service.signed_head_url = Some(endpoint.url.to_string());

        let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        seed_producer_checkpoint(&provider, &source_dir, &source);
        let mut service = Service::from_view(view, test_runtime_providers(provider))
            .await
            .expect("construct service with pinned source and state roots");
        let replaced = if replaced_role == "source" {
            source_dir
        } else {
            state_dir
        };
        let detached = root.path().join(format!("{replaced_role}.detached"));
        fs::rename(&replaced, &detached).expect("detach pinned service root");
        fs::create_dir(&replaced).expect("create replacement service root");
        fs::set_permissions(&replaced, fs::Permissions::from_mode(0o700))
            .expect("secure replacement service root");
        let marker = replaced.join("must-remain");
        fs::write(&marker, replaced_role.as_bytes()).expect("seed replacement marker");

        let error = service
            .reconcile_once()
            .await
            .expect_err("root replacement must fail before publication I/O");
        assert!(
            error.to_string().contains("root identity changed")
                || error.to_string().contains("changed identity")
                || error.to_string().contains("changed"),
            "unexpected {replaced_role} replacement error: {error}"
        );
        assert_eq!(
            fs::read(&marker).expect("replacement marker remains"),
            replaced_role.as_bytes()
        );
        assert_eq!(
            request_count.load(AtomicOrdering::SeqCst),
            0,
            "{replaced_role} replacement reached Kubo or public-head I/O"
        );
    }
    task.abort();
}

#[tokio::test]
async fn service_rejects_configured_provider_qualification_substitution_before_state_access() {
    let root = secure_temp_dir();
    let (mut view, state_dir) = runtime_boundary_view_with_state_dir(root.path());
    view.service.ipfs_authenticator_policy_digest = Some([0x99; 32]);

    let error = Service::from_view(
        view,
        test_runtime_providers(Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE))),
    )
    .await
    .err()
    .expect("substituted configured provider qualification must fail");
    assert!(
        error
            .to_string()
            .contains("qualification does not match configuration")
    );
    assert!(
        !state_dir.exists(),
        "qualification substitution must fail before mutable state is opened"
    );
}

#[tokio::test]
async fn runtime_registry_failures_precede_service_state() {
    let root = secure_temp_dir();
    let (view, state_dir) = runtime_boundary_view_with_state_dir(root.path());

    let missing = resolve_runtime_registry_providers(&view, None)
        .expect_err("missing registry must fail closed");
    assert!(matches!(
        missing,
        GovernanceDagServiceLauncherError::MissingRuntimeProviderRegistry
    ));
    assert!(!state_dir.exists());

    let stale_registry: Arc<dyn GovernanceDagServiceRuntimeProviderRegistryV1> =
        Arc::new(TestRuntimeProviderRegistry::failing(
            GovernanceDagServiceRuntimeProviderRegistryErrorV1::StaleOrRevoked,
        ));
    let stale = resolve_runtime_registry_providers(&view, Some(stale_registry))
        .expect_err("stale registry must fail closed");
    assert!(matches!(
        stale,
        GovernanceDagServiceLauncherError::RuntimeProviderRegistry(
            GovernanceDagServiceRuntimeProviderRegistryErrorV1::StaleOrRevoked
        )
    ));
    assert!(!state_dir.exists());

    let default_registry: Arc<dyn GovernanceDagServiceRuntimeProviderRegistryV1> = Arc::new(
        TestRuntimeProviderRegistry::returning(GovernanceDagServiceRuntimeProviders::default()),
    );
    let providers = resolve_runtime_registry_providers(&view, Some(default_registry))
        .expect("registry may return an incomplete set for service qualification to reject");
    let error = Service::from_view(view.clone(), providers)
        .await
        .err()
        .expect("empty provider set must fail startup");
    assert!(error.to_string().contains("no runtime provider"));
    assert!(!state_dir.exists());

    for provider_handle in [
        "kms:governance/checkpoint:other",
        "kms:governance/checkpoint:test",
    ] {
        let registry: Arc<dyn GovernanceDagServiceRuntimeProviderRegistryV1> =
            Arc::new(TestRuntimeProviderRegistry::returning(
                test_runtime_providers(Arc::new(TestSealedStore::new(provider_handle))),
            ));
        let providers = resolve_runtime_registry_providers(&view, Some(registry))
            .expect("registry returns provider for startup qualification");
        let error = Service::from_view(view.clone(), providers)
            .await
            .err()
            .expect("substituted or test provider must fail startup");
        if provider_handle.ends_with(":test") {
            assert!(error.to_string().contains("test-marked"));
        } else {
            assert!(error.to_string().contains("does not match"));
        }
        assert!(!state_dir.exists());
    }
}

#[tokio::test]
async fn service_fails_closed_when_runtime_providers_are_missing_or_mismatched() {
    let root = secure_temp_dir();
    let (view, state_dir) = runtime_boundary_view_with_state_dir(root.path());

    let error = Service::from_view(
        view.clone(),
        GovernanceDagServiceRuntimeProviders::default(),
    )
    .await
    .err()
    .expect("missing sealed store must fail");
    assert!(error.to_string().contains("no runtime provider"));
    assert!(
        !state_dir.exists(),
        "missing provider must fail before mutable state is opened"
    );

    let mismatched_store = Arc::new(TestSealedStore::new("kms:governance/checkpoint:other"));
    let error = Service::from_view(
        view.clone(),
        GovernanceDagServiceRuntimeProviders {
            checkpoint_store: Some(mismatched_store),
            ..GovernanceDagServiceRuntimeProviders::default()
        },
    )
    .await
    .err()
    .expect("mismatched sealed store handle must fail");
    assert!(error.to_string().contains("does not match"));
    assert!(
        !state_dir.exists(),
        "substituted provider must fail before mutable state is opened"
    );

    let checkpoint_store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let error = Service::from_view(
        view.clone(),
        GovernanceDagServiceRuntimeProviders {
            checkpoint_store: Some(checkpoint_store.clone()),
            ..GovernanceDagServiceRuntimeProviders::default()
        },
    )
    .await
    .err()
    .expect("missing IPFS authenticator must fail");
    assert!(error.to_string().contains("IPFS authentication"));

    let error = Service::from_view(
        view,
        GovernanceDagServiceRuntimeProviders {
            checkpoint_store: Some(checkpoint_store),
            ipfs_authenticator: Some(Arc::new(TestAuthenticator::new(
                TEST_IPFS_AUTH_HANDLE,
                "test-only-ipfs",
            ))),
            head_authenticator: None,
        },
    )
    .await
    .err()
    .expect("missing signed-head authenticator must fail");
    assert!(error.to_string().contains("signed-head authentication"));
    assert!(!state_dir.exists());
}

#[tokio::test]
async fn service_rejects_stale_providers_before_state_access() {
    let root = secure_temp_dir();
    let (view, state_dir) = runtime_boundary_view_with_state_dir(root.path());
    let stale_store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    stale_store
        .qualification_refuse
        .store(true, AtomicOrdering::SeqCst);
    let error = Service::from_view(view.clone(), test_runtime_providers(stale_store))
        .await
        .err()
        .expect("stale sealed store must fail startup");
    let rendered = error.to_string();
    assert!(rendered.contains("stale"));
    assert!(!rendered.contains("must-never-escape"));
    assert!(
        !state_dir.exists(),
        "stale provider must fail before mutable state is opened"
    );

    let stale_ipfs = Arc::new(TestAuthenticator::new(
        TEST_IPFS_AUTH_HANDLE,
        "test-only-ipfs",
    ));
    stale_ipfs
        .qualification_refuse
        .store(true, AtomicOrdering::SeqCst);
    let error = Service::from_view(
        view.clone(),
        GovernanceDagServiceRuntimeProviders {
            checkpoint_store: Some(Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE))),
            ipfs_authenticator: Some(stale_ipfs),
            head_authenticator: Some(Arc::new(TestAuthenticator::new(
                TEST_HEAD_AUTH_HANDLE,
                "test-only-head",
            ))),
        },
    )
    .await
    .err()
    .expect("stale IPFS authenticator must fail startup");
    assert!(error.to_string().contains("stale"));
    assert!(!state_dir.exists());

    let stale_head = Arc::new(TestAuthenticator::new(
        TEST_HEAD_AUTH_HANDLE,
        "test-only-head",
    ));
    stale_head
        .qualification_refuse
        .store(true, AtomicOrdering::SeqCst);
    let error = Service::from_view(
        view.clone(),
        GovernanceDagServiceRuntimeProviders {
            checkpoint_store: Some(Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE))),
            ipfs_authenticator: Some(Arc::new(TestAuthenticator::new(
                TEST_IPFS_AUTH_HANDLE,
                "test-only-ipfs",
            ))),
            head_authenticator: Some(stale_head),
        },
    )
    .await
    .err()
    .expect("stale signed-head authenticator must fail startup");
    assert!(error.to_string().contains("stale"));
    assert!(!state_dir.exists());
}

#[tokio::test]
async fn service_rejects_test_marked_provider_before_state_access() {
    let root = secure_temp_dir();
    let (view, state_dir) = runtime_boundary_view_with_state_dir(root.path());
    let mut test_marked_view = view;
    test_marked_view.service.checkpoint_store_handle =
        Some("kms:governance/checkpoint:test".to_owned());
    let error = Service::from_view(
        test_marked_view,
        GovernanceDagServiceRuntimeProviders {
            checkpoint_store: Some(Arc::new(TestSealedStore::new(
                "kms:governance/checkpoint:test",
            ))),
            ipfs_authenticator: Some(Arc::new(TestAuthenticator::new(
                TEST_IPFS_AUTH_HANDLE,
                "test-only-ipfs",
            ))),
            head_authenticator: Some(Arc::new(TestAuthenticator::new(
                TEST_HEAD_AUTH_HANDLE,
                "test-only-head",
            ))),
        },
    )
    .await
    .err()
    .expect("test-marked provider handle must fail startup");
    assert!(error.to_string().contains("test-marked"));
    assert!(!state_dir.exists());
}

#[tokio::test]
async fn service_rejects_in_process_sealed_checkpoint_rollback() {
    let root = secure_temp_dir();
    let view = runtime_boundary_view(root.path());
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let store = test_checkpoint_store(provider.clone());
    let source = signed_source(1, 0x6A, 1_800_000_000);
    let mut checkpoint = checkpoint_from_source(&source);
    checkpoint.generation = 2;
    save_checkpoint(&store, None, &checkpoint).expect("seed generation-two checkpoint");

    let mut service = Service::from_view(view, test_runtime_providers(provider.clone()))
        .await
        .expect("initialize service at generation two");

    let mut rolled_back = checkpoint;
    rolled_back.generation = 1;
    let payload = norito::to_bytes(&rolled_back).expect("encode rollback checkpoint");
    let record =
        GovernanceDagSealedStateRecord::new(GovernanceDagSealedStateSlot::Checkpoint, 1, payload);
    provider
        .inner
        .lock()
        .expect("lock test checkpoint store")
        .checkpoint = Some(record);

    let error = service
        .reconcile_once()
        .await
        .expect_err("checkpoint rollback must fail before source/network work");
    assert!(error.to_string().contains("rolled back"));

    provider
        .inner
        .lock()
        .expect("lock test checkpoint store")
        .checkpoint = None;
    let error = service
        .reconcile_once()
        .await
        .expect_err("checkpoint deletion must fail before source/network work");
    assert!(error.to_string().contains("removed the active checkpoint"));
}

#[tokio::test]
async fn hardened_http_refuses_redirect_header_body_and_encoding_attacks() {
    let redirect_router = Router::new()
        .route(
            "/redirect",
            get(|| async { Redirect::temporary("/target") }),
        )
        .route("/target", get(|| async { "followed" }));
    let (redirect, redirect_task) = spawn_router(redirect_router, "/redirect").await;
    let request = redirect
        .request(Method::GET, redirect.url.clone())
        .expect("build redirect request");
    let response = redirect
        .execute(request, "redirect test request failed")
        .await
        .expect("receive redirect response");
    assert!(response.status().is_redirection());
    redirect_task.abort();

    let router = Router::new()
        .route("/headers", get(response_header_bomb))
        .route("/body", get(response_body_bomb))
        .route("/gzip", get(response_gzip));
    let (endpoint, task) = spawn_router(router, "/headers").await;
    let request = endpoint
        .request(Method::GET, endpoint.url.clone())
        .expect("build header request");
    let response = endpoint
        .execute(request, "header-bound test request failed")
        .await
        .expect("receive header response");
    assert!(read_bounded_response(response, 1024).await.is_err());

    let mut body_url = endpoint.url.clone();
    body_url.set_path("/body");
    let request = endpoint
        .request(Method::GET, body_url)
        .expect("build body request");
    let response = endpoint
        .execute(request, "body-bound test request failed")
        .await
        .expect("receive body response");
    assert!(read_bounded_response(response, 16).await.is_err());

    let mut gzip_url = endpoint.url.clone();
    gzip_url.set_path("/gzip");
    let request = endpoint
        .request(Method::GET, gzip_url)
        .expect("build gzip request");
    let response = endpoint
        .execute(request, "encoding test request failed")
        .await
        .expect("receive gzip response");
    assert!(read_bounded_response(response, 16).await.is_err());
    task.abort();
}

#[tokio::test]
async fn ipfs_publication_rejects_malformed_cid_missing_pin_and_wrong_readback() {
    let cases = [
        MockIpfsState {
            add_body: Arc::new(b"not-json".to_vec()),
            cat_body: Arc::new(b"payload".to_vec()),
            pin_present: true,
        },
        MockIpfsState {
            add_body: Arc::new(br#"{"Hash":"bad/cid"}"#.to_vec()),
            cat_body: Arc::new(b"payload".to_vec()),
            pin_present: true,
        },
        MockIpfsState {
            add_body: Arc::new(format!(r#"{{"Hash":"{TEST_CID_PAYLOAD}"}}"#).into_bytes()),
            cat_body: Arc::new(b"payload".to_vec()),
            pin_present: false,
        },
        MockIpfsState {
            add_body: Arc::new(format!(r#"{{"Hash":"{TEST_CID_BLOCK}"}}"#).into_bytes()),
            cat_body: Arc::new(b"payload".to_vec()),
            pin_present: true,
        },
        MockIpfsState {
            add_body: Arc::new(format!(r#"{{"Hash":"{TEST_CID_PAYLOAD}"}}"#).into_bytes()),
            cat_body: Arc::new(b"different".to_vec()),
            pin_present: true,
        },
    ];
    for state in cases {
        let (endpoint, task) = spawn_router(mock_ipfs_router(state), "/").await;
        let result = ipfs_add_verified(&endpoint, "block.to", b"payload", 1024, 1024).await;
        assert!(result.is_err());
        task.abort();
    }

    let valid = MockIpfsState {
        add_body: Arc::new(format!(r#"{{"Hash":"{TEST_CID_PAYLOAD}"}}"#).into_bytes()),
        cat_body: Arc::new(b"payload".to_vec()),
        pin_present: true,
    };
    let (endpoint, task) = spawn_router(mock_ipfs_router(valid), "/").await;
    assert_eq!(
        ipfs_add_verified(&endpoint, "block.to", b"payload", 1024, 1024)
            .await
            .expect("valid mock IPFS publication"),
        TEST_CID_PAYLOAD
    );
    task.abort();
}

#[test]
fn canonical_ipfs_cid_is_derived_from_exact_payload_bytes() {
    assert_eq!(canonical_raw_sha256_cid(b"payload"), TEST_CID_PAYLOAD);
    assert_eq!(
        validate_ipfs_cid_for_bytes(TEST_CID_PAYLOAD, b"payload")
            .expect("canonical CID commits to the exact bytes"),
        TEST_CID_PAYLOAD
    );
    assert!(
        validate_ipfs_cid_for_bytes(TEST_CID_PAYLOAD, b"payload-tampered").is_err(),
        "a canonical but substituted CID must not authenticate different bytes"
    );
}

#[test]
fn ipfs_multipart_body_is_deterministic_bounded_and_cloneable() {
    let (boundary, body) = canonical_ipfs_multipart_body("governance-head.to", b"\0payload\r\n")
        .expect("construct canonical multipart body");
    let (replayed_boundary, replayed_body) =
        canonical_ipfs_multipart_body("governance-head.to", b"\0payload\r\n")
            .expect("replay canonical multipart body");
    assert_eq!(boundary, replayed_boundary);
    assert_eq!(body, replayed_body);
    assert!(boundary.len() <= 70);
    assert!(body.starts_with(format!("--{boundary}\r\n").as_bytes()));
    assert!(body.ends_with(format!("\r\n--{boundary}--\r\n").as_bytes()));
    assert!(
        body.windows(b"\0payload\r\n".len())
            .any(|window| window == b"\0payload\r\n")
    );
    assert!(canonical_ipfs_multipart_body("../escape", b"payload").is_err());

    let request = Client::new()
        .post("https://example.invalid/api/v0/add")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    assert!(
        request.try_clone().is_some(),
        "the final multipart request must remain inspectable by the authenticator"
    );
}

#[tokio::test]
async fn signed_head_authenticator_receives_final_body_and_cas_headers() {
    let cases = [
        (
            SignedHeadInner {
                bytes: Some(b"old".to_vec()),
                etag: "\"v1\"".to_owned(),
                ..SignedHeadInner::default()
            },
            PublicHead::Present {
                bytes: b"old".to_vec(),
                token: "\"v1\"".to_owned(),
            },
            header::IF_MATCH,
            HeaderValue::from_static("\"v1\""),
            false,
        ),
        (
            SignedHeadInner::default(),
            PublicHead::Missing,
            header::IF_NONE_MATCH,
            HeaderValue::from_static("*"),
            true,
        ),
    ];
    for (inner, current, condition, condition_value, allow_bootstrap) in cases {
        let provider = Arc::new(FinalRequestAuthenticator::new(
            b"new",
            condition,
            condition_value,
        ));
        let authenticator = OpaqueAuthenticator::try_new(
            TEST_HEAD_AUTH_HANDLE,
            TEST_AUTH_QUALIFICATION,
            test_request_auth_policy(provider.public_key()),
            provider.clone(),
            GovernanceDagAuthenticationScope::SignedHead,
            test_replay_store(),
            "signed-head authenticator",
        )
        .expect("bind final-request authenticator");
        let (endpoint, _state, task) =
            spawn_signed_head_with_authenticator(inner, authenticator).await;
        let installed = put_signed_http_head(&endpoint, b"new", &current, allow_bootstrap, 1024)
            .await
            .expect("authenticate and install the final conditional request");
        assert!(matches!(
            installed,
            PublicHead::Present { bytes, .. } if bytes == b"new"
        ));
        assert!(
            provider.observed_put.load(AtomicOrdering::SeqCst),
            "authenticator must observe the body and conditional headers before execution"
        );
        task.abort();
    }
}

#[tokio::test]
async fn signed_head_cas_rejects_conflict_bootstrap_and_readback_drift() {
    for status in [StatusCode::CONFLICT, StatusCode::PRECONDITION_FAILED] {
        let (endpoint, _state, task) = spawn_signed_head(SignedHeadInner {
            bytes: Some(b"old".to_vec()),
            etag: "\"v1\"".to_owned(),
            put_status: Some(status),
            ..SignedHeadInner::default()
        })
        .await;
        let current = PublicHead::Present {
            bytes: b"old".to_vec(),
            token: "\"v1\"".to_owned(),
        };
        assert!(
            put_signed_http_head(&endpoint, b"new", &current, false, 1024)
                .await
                .is_err()
        );
        task.abort();
    }

    let (endpoint, state, task) = spawn_signed_head(SignedHeadInner::default()).await;
    assert!(
        put_signed_http_head(&endpoint, b"new", &PublicHead::Missing, false, 1024)
            .await
            .is_err()
    );
    assert_eq!(state.0.lock().await.put_count, 0);
    task.abort();

    let (endpoint, _state, task) = spawn_signed_head(SignedHeadInner {
        bytes: Some(b"old".to_vec()),
        etag: "\"v1\"".to_owned(),
        readback_override: Some(b"attacker".to_vec()),
        ..SignedHeadInner::default()
    })
    .await;
    let current = PublicHead::Present {
        bytes: b"old".to_vec(),
        token: "\"v1\"".to_owned(),
    };
    assert!(
        put_signed_http_head(&endpoint, b"new", &current, false, 1024)
            .await
            .is_err()
    );
    task.abort();
}

#[tokio::test]
async fn ipns_publication_rejects_pre_post_movement_and_readback_drift() {
    let initial = PublicHead::Present {
        bytes: b"old".to_vec(),
        token: TEST_CID_OLD.to_owned(),
    };
    let cases = [
        (
            VecDeque::from([TEST_CID_ATTACKER.to_owned()]),
            HashMap::from([(TEST_CID_ATTACKER.to_owned(), b"attacker".to_vec())]),
        ),
        (
            VecDeque::from([TEST_CID_OLD.to_owned(), TEST_CID_ATTACKER.to_owned()]),
            HashMap::from([
                (TEST_CID_OLD.to_owned(), b"old".to_vec()),
                (TEST_CID_ATTACKER.to_owned(), b"attacker".to_vec()),
            ]),
        ),
        (
            VecDeque::from([TEST_CID_OLD.to_owned(), TEST_CID_NEW.to_owned()]),
            HashMap::from([
                (TEST_CID_OLD.to_owned(), b"old".to_vec()),
                (TEST_CID_NEW.to_owned(), b"wrong".to_vec()),
            ]),
        ),
    ];
    for (resolutions, bodies) in cases {
        let state = IpnsMockState {
            resolutions: Arc::new(Mutex::new(resolutions)),
            bodies: Arc::new(bodies),
            publish_count: Arc::new(AtomicU64::new(0)),
        };
        let (endpoint, task) = spawn_router(mock_ipns_router(state), "/").await;
        assert!(
            publish_ipns_head(
                &endpoint,
                IpnsHeadPublishRequest {
                    name: "test-name",
                    key_name: "test-key",
                    head_cid: TEST_CID_NEW,
                    bytes: b"new",
                    initial: &initial,
                    allow_bootstrap: false,
                    max_response_bytes: 1024,
                },
            )
            .await
            .is_err()
        );
        task.abort();
    }
}

#[test]
fn ipns_absence_profile_is_narrow_and_exact() {
    assert!(is_authenticated_ipns_absence(StatusCode::NOT_FOUND, b"{}"));
    assert!(is_authenticated_ipns_absence(
        StatusCode::INTERNAL_SERVER_ERROR,
        br#"{"Message":"could not resolve name","Code":0,"Type":"error"}"#
    ));
    assert!(!is_authenticated_ipns_absence(
        StatusCode::INTERNAL_SERVER_ERROR,
        br#"{"Message":"routing unavailable","Code":0,"Type":"error"}"#
    ));
    assert!(!is_authenticated_ipns_absence(
        StatusCode::INTERNAL_SERVER_ERROR,
        br#"{"Message":"could not resolve name","Code":0,"Type":"error","Retry":true}"#
    ));
    assert!(!is_authenticated_ipns_absence(
        StatusCode::TOO_MANY_REQUESTS,
        br#"{"Message":"could not resolve name","Code":0,"Type":"error"}"#
    ));
}

#[tokio::test]
async fn ipns_resolution_errors_never_authorize_bootstrap_publication() {
    for status in [
        StatusCode::UNAUTHORIZED,
        StatusCode::FORBIDDEN,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        let publish_count = Arc::new(AtomicU64::new(0));
        let state = IpnsResolveFailureState {
            status,
            publish_count: publish_count.clone(),
        };
        let (endpoint, task) = spawn_router(mock_ipns_resolve_failure_router(state), "/").await;
        let error = publish_ipns_head(
            &endpoint,
            IpnsHeadPublishRequest {
                name: "test-name",
                key_name: "test-key",
                head_cid: TEST_CID_NEW,
                bytes: b"new",
                initial: &PublicHead::Missing,
                allow_bootstrap: true,
                max_response_bytes: 1024,
            },
        )
        .await
        .expect_err("authenticated resolver failure must fail closed");
        assert!(error.to_string().contains(status.as_str()));
        assert_eq!(
            publish_count.load(AtomicOrdering::SeqCst),
            0,
            "resolver failure must not be reclassified as authenticated absence"
        );
        task.abort();
    }
}

#[test]
fn mirror_file_rejects_truncation_metadata_drift_and_recovers_when_missing() {
    let dir = secure_temp_dir();
    let source = signed_source(2, 0x3a, 1_800_000_000);
    let config = test_runtime_config(&source, dir.path());
    let mut checkpoint = checkpoint_from_source(&source);
    let mirror = mirror_index_value(
        &source,
        &checkpoint.mirror_blocks,
        checkpoint.generation,
        &checkpoint.head_ipfs_cid,
        &checkpoint.public_head_token,
        checkpoint.published_at_unix,
    )
    .expect("build test mirror");
    let canonical = json::to_json_pretty(&mirror)
        .expect("encode test mirror")
        .into_bytes();
    checkpoint.mirror_blake3 = blake3_array(&canonical);
    let path = config.state_root_guard.root().join(MIRROR_INDEX_FILE);
    write_rooted_atomic_secret(
        &config.state_root_guard,
        Path::new(MIRROR_INDEX_FILE),
        &canonical,
    )
    .expect("write test mirror");
    verify_mirror_file(&config, &checkpoint).expect("valid mirror accepted");

    fs::remove_file(&path).expect("remove mirror for recovery");
    verify_or_recover_mirror_file(&config, &checkpoint, &source)
        .expect("missing mirror rebuilt deterministically");
    assert_eq!(fs::read(&path).expect("read rebuilt mirror"), canonical);

    fs::write(&path, &canonical[..canonical.len() / 2]).expect("truncate mirror");
    assert!(verify_mirror_file(&config, &checkpoint).is_err());

    for field in ["schema", "generation", "head"] {
        let mut value = mirror.clone();
        match field {
            "schema" => {
                value
                    .as_object_mut()
                    .expect("mirror object")
                    .insert("schema".into(), JsonValue::from("wrong.schema"));
            }
            "generation" => {
                value
                    .as_object_mut()
                    .expect("mirror object")
                    .insert("generation".into(), JsonValue::from(99_u64));
            }
            "head" => {
                value
                    .get_mut("head")
                    .and_then(JsonValue::as_object_mut)
                    .expect("head object")
                    .insert(
                        "head_block_cid_hex".into(),
                        JsonValue::from("00".repeat(32)),
                    );
            }
            _ => unreachable!("closed test field set"),
        }
        let bytes = json::to_json_pretty(&value)
            .expect("encode drifted mirror")
            .into_bytes();
        let mut matching_digest_checkpoint = checkpoint.clone();
        matching_digest_checkpoint.mirror_blake3 = blake3_array(&bytes);
        fs::write(&path, bytes).expect("write drifted mirror");
        assert!(verify_mirror_file(&config, &matching_digest_checkpoint).is_err());
    }
}

#[test]
fn durable_restart_state_preserves_every_publish_phase() {
    let source = signed_source(2, 0x3b, 1_800_000_000);
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let store = test_checkpoint_store(provider);
    let mut intent = intent_from_source(&source);
    for block in &mut intent.blocks {
        block.ipfs_cid = None;
    }
    intent.head_ipfs_cid = None;
    let mut intent_revision =
        save_publish_intent(&store, None, &intent).expect("persist prepared intent");
    assert_eq!(
        load_publish_intent(&store)
            .expect("reload prepared intent")
            .0
            .expect("prepared intent exists")
            .blocks
            .iter()
            .filter(|block| block.ipfs_cid.is_some())
            .count(),
        0
    );

    intent.blocks[0].ipfs_cid = Some(TEST_CID_BLOCK.to_owned());
    intent_revision =
        save_publish_intent(&store, Some(intent_revision), &intent).expect("persist partial pins");
    assert_eq!(
        load_publish_intent(&store)
            .expect("reload partial pins")
            .0
            .expect("partial intent exists")
            .blocks[0]
            .ipfs_cid
            .as_deref(),
        Some(TEST_CID_BLOCK)
    );

    intent.blocks[1].ipfs_cid = Some(TEST_CID_PAYLOAD.to_owned());
    intent.head_ipfs_cid = Some(TEST_CID_HEAD.to_owned());
    intent_revision =
        save_publish_intent(&store, Some(intent_revision), &intent).expect("persist head pin");
    let loaded = load_publish_intent(&store)
        .expect("reload head pin")
        .0
        .expect("head intent exists");
    assert_eq!(loaded.head_ipfs_cid.as_deref(), Some(TEST_CID_HEAD));

    let target = PublicHead::Present {
        bytes: intent.target_head_bytes.clone(),
        token: "\"target\"".to_owned(),
    };
    assert_eq!(
        public_head_digest(&target),
        Some(intent.target_head_blake3),
        "restart recognizes a public head already at the durable target"
    );

    let checkpoint = checkpoint_from_source(&source);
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
            ipfs_pin_lag_seconds: 17,
            ipns_update_success_total: 19,
            ipns_update_failure_total: 23,
            last_ipns_update_timestamp_seconds: 29,
            validation_failure_total: 31,
            mirror_drift: 37,
        },
        ..ApiSnapshot::default()
    })));
    let response = metrics_handler(State(state)).await;
    let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("read metrics body");
    let body = std::str::from_utf8(&body).expect("metrics are UTF-8");
    for expected in [
        "result=\"success\"} 2",
        "result=\"failure\"} 3",
        "published_bytes_total{sink=\"ipfs\"} 5",
        "last_ipns_update_timestamp_seconds 29",
        "validation_failure_total 31",
        "mirror_drift 37",
        "blocks{payload_kind=\"deal_settlement\"} 2",
    ] {
        assert!(body.contains(expected), "missing metric row: {expected}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires SORAFS_RUN_KUBO_INTEGRATION=1 and a local Kubo binary"]
async fn real_kubo_publication_ipns_restart_and_tamper_lane() {
    let kubo = KuboHarness::start().await;
    let endpoint = kubo.endpoint();
    assert_kubo_has_no_swarm_peers(&endpoint).await;
    let ipns_name = kubo_key_generate(&endpoint, KUBO_IPNS_KEY_ALIAS).await;

    let direct_payload = b"sorafs-governance-dag-real-kubo-integration-v1";
    let direct_cid = ipfs_add_verified(
        &endpoint,
        "direct-integration-object.to",
        direct_payload,
        1024 * 1024,
        1024 * 1024,
    )
    .await
    .expect("real Kubo add/pin/ls/cat roundtrip");
    assert!(is_canonical_cid_v1(&direct_cid));
    assert_eq!(
        ipfs_cat(
            &endpoint,
            &direct_cid,
            direct_payload.len() as u64,
            1024 * 1024
        )
        .await
        .expect("cat direct Kubo object"),
        direct_payload
    );
    assert!(
        ipfs_cat(
            &endpoint,
            &direct_cid,
            direct_payload.len() as u64 - 1,
            1024 * 1024,
        )
        .await
        .is_err(),
        "bounded cat must reject a real response larger than expected"
    );
    kubo_unpin(&endpoint, &direct_cid).await;
    assert!(
        ipfs_verify_pin(&endpoint, &direct_cid, 1024 * 1024)
            .await
            .is_err(),
        "real Kubo pin/ls must expose a removed recursive pin"
    );
    ipfs_pin(&endpoint, &direct_cid, 1024 * 1024)
        .await
        .expect("restore direct object pin");
    assert!(
        ipfs_cat(&endpoint, TEST_CID_ATTACKER, 1024, 1024)
            .await
            .is_err(),
        "unknown content-addressed bytes must fail closed"
    );

    let work = secure_temp_dir();
    let source_dir = work.path().join("source");
    let state_dir = work.path().join("state");
    let checkpoint_store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));

    let first_timestamp = current_unix_timestamp_seconds().saturating_sub(5);
    let mut source = signed_source(3, 0x72, first_timestamp);
    materialize_source_snapshot(&source_dir, &mut source);
    seed_producer_checkpoint(&checkpoint_store, &source_dir, &source);
    let view = real_kubo_service_view(&source, &source_dir, &state_dir, &kubo.api_url, &ipns_name);

    let mut service = Service::from_view(
        view.clone(),
        test_runtime_providers(checkpoint_store.clone()),
    )
    .await
    .expect("initialize G-DAG service against real Kubo");
    service
        .reconcile_once()
        .await
        .expect("publish verified source through real Kubo and IPNS");
    let checkpoint = service
        .checkpoint
        .clone()
        .expect("first reconciliation persists checkpoint");
    assert_eq!(checkpoint.block_count, source.blocks.len() as u64);
    assert_eq!(checkpoint.mirror_blocks.len(), source.blocks.len());
    assert!(state_dir.join(MIRROR_INDEX_FILE).is_file());
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::PublishIntent)
            .expect("read integration sealed intent")
            .is_none()
    );
    assert!(
        checkpoint_store
            .load(GovernanceDagSealedStateSlot::Checkpoint)
            .expect("read integration sealed checkpoint")
            .is_some()
    );
    for (published, block) in checkpoint.mirror_blocks.iter().zip(&source.blocks) {
        ipfs_verify_pin(&service.ipfs, &published.ipfs_cid, 1024 * 1024)
            .await
            .expect("real Kubo retains recursive block pin");
        assert_eq!(
            ipfs_cat(
                &service.ipfs,
                &published.ipfs_cid,
                block.bytes.len() as u64,
                1024 * 1024,
            )
            .await
            .expect("read real Kubo block"),
            block.bytes
        );
    }
    let public = resolve_ipns_head(&service.ipfs, &ipns_name, 1024 * 1024)
        .await
        .expect("resolve published IPNS head");
    assert!(matches!(
        &public,
        PublicHead::Present { bytes, token }
            if bytes == &source.head_bytes && token == &checkpoint.head_ipfs_cid
    ));

    fs::remove_file(state_dir.join(MIRROR_INDEX_FILE))
        .expect("remove mirror to exercise deterministic recovery");
    service
        .reconcile_once()
        .await
        .expect("steady-state reconciliation rebuilds missing mirror");
    assert!(state_dir.join(MIRROR_INDEX_FILE).is_file());

    kubo_unpin(&service.ipfs, &checkpoint.head_ipfs_cid).await;
    let missing_pin = service
        .reconcile_once()
        .await
        .expect_err("steady state must reject a missing real Kubo head pin");
    assert!(matches!(missing_pin, GovernanceDagServiceError::Network(_)));
    ipfs_pin(&service.ipfs, &checkpoint.head_ipfs_cid, 1024 * 1024)
        .await
        .expect("restore real Kubo head pin");
    service
        .reconcile_once()
        .await
        .expect("steady state recovers after head repin");

    let checkpoint_record = checkpoint_store
        .load(GovernanceDagSealedStateSlot::Checkpoint)
        .expect("read sealed checkpoint")
        .expect("sealed checkpoint exists");
    {
        let mut inner = checkpoint_store
            .inner
            .lock()
            .expect("lock integration store");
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
    {
        let mut inner = checkpoint_store
            .inner
            .lock()
            .expect("lock integration store");
        inner.checkpoint = Some(checkpoint_record);
    }
    service
        .reconcile_once()
        .await
        .expect("restored authenticated checkpoint reconciles");

    drop(service);
    let mut restarted = Service::from_view(view, test_runtime_providers(checkpoint_store))
        .await
        .expect("restart G-DAG service from durable state");
    restarted
        .reconcile_once()
        .await
        .expect("restart verifies checkpoint, IPNS head, pins, and readback");
    assert_eq!(
        restarted
            .checkpoint
            .as_ref()
            .expect("restart loaded checkpoint")
            .generation,
        checkpoint.generation
    );
    assert!(restarted.api.0.read().await.ready);

    let attacker_bytes = b"concurrent-authorized-but-unexpected-ipns-head";
    let attacker_cid = ipfs_add_verified(
        &restarted.ipfs,
        "attacker-head.to",
        attacker_bytes,
        1024 * 1024,
        1024 * 1024,
    )
    .await
    .expect("publish adversarial head bytes to real Kubo");
    let current = resolve_ipns_head(&restarted.ipfs, &ipns_name, 1024 * 1024)
        .await
        .expect("read current IPNS head before adversarial movement");
    publish_ipns_head(
        &restarted.ipfs,
        IpnsHeadPublishRequest {
            name: &ipns_name,
            key_name: KUBO_IPNS_KEY_ALIAS,
            head_cid: &attacker_cid,
            bytes: attacker_bytes,
            initial: &current,
            allow_bootstrap: false,
            max_response_bytes: 1024 * 1024,
        },
    )
    .await
    .expect("move test IPNS name with its isolated key");
    let moved = restarted
        .reconcile_once()
        .await
        .expect_err("checkpoint reconciliation must reject unexpected IPNS movement");
    assert!(matches!(moved, GovernanceDagServiceError::Conflict(_)));

    let attacker = resolve_ipns_head(&restarted.ipfs, &ipns_name, 1024 * 1024)
        .await
        .expect("resolve adversarial IPNS value");
    publish_ipns_head(
        &restarted.ipfs,
        IpnsHeadPublishRequest {
            name: &ipns_name,
            key_name: KUBO_IPNS_KEY_ALIAS,
            head_cid: &checkpoint.head_ipfs_cid,
            bytes: &source.head_bytes,
            initial: &attacker,
            allow_bootstrap: false,
            max_response_bytes: 1024 * 1024,
        },
    )
    .await
    .expect("restore checkpointed IPNS value");
    restarted
        .reconcile_once()
        .await
        .expect("restored IPNS head returns service to steady state");

    eprintln!(
        "real Kubo G-DAG lane passed: direct_cid={direct_cid} head_cid={} ipns_name={ipns_name}",
        checkpoint.head_ipfs_cid
    );
    drop(restarted);
    kubo.shutdown();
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
