#[test]
fn manifest_chain_rejects_sequence_gap_and_timestamp_regression() {
    let signer = TestSigner::new(0x35);
    let source = signed_source(2, 0x35, 1_800_000_000);
    let mut sequence_blocks = source
        .blocks
        .iter()
        .map(|block| block.block.clone())
        .collect::<Vec<_>>();
    sequence_blocks[1].sequence = 7;
    sequence_blocks[1].block_cid = sequence_blocks[1]
        .recompute_block_cid()
        .expect("recompute sequence-gap CID");
    sequence_blocks[1].block_signature = signer.sign(
        &sequence_blocks[1]
            .signature_payload_bytes()
            .expect("encode sequence-gap block"),
    );
    let mut sequence_head = source.head.clone();
    sequence_head.head_block_cid = sequence_blocks[1].block_cid.clone();
    sequence_head.head_signature = signer.sign(
        &sequence_head
            .signature_payload_bytes()
            .expect("encode sequence-gap head"),
    );
    assert!(
        validate_governance_dag_head_against_chain_v1(&sequence_head, &sequence_blocks).is_err()
    );

    let mut time_blocks = source
        .blocks
        .iter()
        .map(|block| block.block.clone())
        .collect::<Vec<_>>();
    time_blocks[1].timestamp = time_blocks[0].timestamp.saturating_sub(1);
    time_blocks[1].block_cid = time_blocks[1]
        .recompute_block_cid()
        .expect("recompute regressed CID");
    time_blocks[1].block_signature = signer.sign(
        &time_blocks[1]
            .signature_payload_bytes()
            .expect("encode regressed block"),
    );
    let mut time_head = source.head.clone();
    time_head.head_block_cid = time_blocks[1].block_cid.clone();
    time_head.head_signature = signer.sign(
        &time_head
            .signature_payload_bytes()
            .expect("encode regressed head"),
    );
    assert!(validate_governance_dag_head_against_chain_v1(&time_head, &time_blocks).is_err());
}

#[test]
fn bounded_file_read_rejects_oversize() {
    let dir = secure_temp_dir();
    let path = dir.path().join("oversize.bin");
    fs::write(&path, [0_u8; 9]).expect("write oversized file");
    assert!(read_unrooted_regular_file(&path, 8, false).is_err());
}

#[test]
fn rooted_source_binding_rejects_equal_byte_substitution() {
    let dir = secure_temp_dir();
    let path = dir.path().join("source.to");
    fs::write(&path, b"same-bytes").expect("seed rooted source");
    let guard =
        GovernanceFilesystemRootGuard::capture_source(dir.path()).expect("retain source root");
    let snapshot =
        read_rooted_file(&guard, Path::new("source.to"), 32, false).expect("read rooted source");

    fs::remove_file(&path).expect("remove original source");
    fs::write(&path, b"same-bytes").expect("replace source with equal bytes");
    let error = verify_rooted_file_binding(&guard, &snapshot.binding())
        .expect_err("equal-byte identity substitution must fail closed");
    assert!(error.to_string().contains("substituted"));
}

#[cfg(unix)]
#[test]
fn rooted_source_read_rejects_descendant_symlink() {
    use std::os::unix::fs::symlink;
    let dir = secure_temp_dir();
    fs::write(dir.path().join("target.to"), b"target").expect("seed target");
    symlink(dir.path().join("target.to"), dir.path().join("linked.to"))
        .expect("create descendant symlink");
    let guard =
        GovernanceFilesystemRootGuard::capture_source(dir.path()).expect("retain source root");
    read_rooted_file(&guard, Path::new("linked.to"), 32, false)
        .expect_err("rooted source read must reject symlink");
}

#[test]
fn rooted_state_recovery_is_deterministic_after_restart() {
    let dir = secure_temp_dir();
    let guard =
        GovernanceFilesystemRootGuard::capture_writer(dir.path()).expect("retain state root");
    write_rooted_atomic_secret(&guard, Path::new(MIRROR_INDEX_FILE), b"first-generation")
        .expect("write first state generation");
    drop(guard);

    let stale = dir.path().join(format!(".{MIRROR_INDEX_FILE}.tmp-42000-9"));
    fs::write(&stale, b"crash-temporary").expect("seed restart temporary");
    let restarted = GovernanceFilesystemRootGuard::capture_writer(dir.path())
        .expect("retain restarted state root");
    write_rooted_atomic_secret(
        &restarted,
        Path::new(MIRROR_INDEX_FILE),
        b"second-generation",
    )
    .expect("recover and write second state generation");

    assert!(!stale.exists());
    assert_eq!(
        read_rooted_file(
            &restarted,
            Path::new(MIRROR_INDEX_FILE),
            MUTABLE_STATE_MAX_BYTES,
            true,
        )
        .expect("read restarted state")
        .bytes(),
        b"second-generation"
    );
}

#[cfg(unix)]
#[test]
fn bounded_file_read_rejects_symlink_hardlink_and_permissive_secret() {
    use std::os::unix::fs::symlink;
    let dir = secure_temp_dir();
    let target = dir.path().join("target.bin");
    fs::write(&target, [0x11; 32]).expect("write target");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).expect("secure target");

    let symlink_path = dir.path().join("symlink.bin");
    symlink(&target, &symlink_path).expect("create symlink");
    assert!(read_unrooted_regular_file(&symlink_path, 32, true).is_err());

    let hardlink_path = dir.path().join("hardlink.bin");
    fs::hard_link(&target, &hardlink_path).expect("create hard link");
    assert!(read_unrooted_regular_file(&target, 32, true).is_err());
    fs::remove_file(&hardlink_path).expect("remove hard link");

    fs::set_permissions(&target, fs::Permissions::from_mode(0o644))
        .expect("make secret permissive");
    assert!(read_unrooted_regular_file(&target, 32, true).is_err());
}

#[cfg(unix)]
#[test]
fn legacy_secret_paths_are_rejected_without_following_symlinks_or_reading_files() {
    use std::os::unix::fs::symlink;
    let dir = secure_temp_dir();
    let source_dir = dir.path().join("source");
    fs::create_dir(&source_dir).expect("create source directory");
    let target = dir.path().join("permissive-secret");
    let sentinel = b"must-never-be-read-or-overwritten";
    fs::write(&target, sentinel).expect("write legacy secret sentinel");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644))
        .expect("make legacy secret permissive");
    let link = dir.path().join("legacy-secret-link");
    symlink(&target, &link).expect("create legacy secret symlink");

    for (field, path) in [
        ("ipfs_bearer_token_path", &link),
        ("head_bearer_token_path", &target),
        ("checkpoint_key_path", &link),
    ] {
        let config_path = dir.path().join(format!("{field}.toml"));
        fs::write(
            &config_path,
            format!(
                r#"[sorafs.storage]
governance_dag_dir = "{}"

[sorafs.storage.governance_dag_service]
enabled = false
{field} = "{}"
"#,
                source_dir.display(),
                path.display(),
            ),
        )
        .expect("write legacy config");
        let error = load_service_config(&config_path).expect_err("legacy secret path must fail");
        assert!(matches!(&error, GovernanceDagServiceError::Config(_)));
        assert!(
            !error.to_string().contains(&path.display().to_string()),
            "legacy secret path leaked into the parser error: {error}"
        );
        assert_eq!(
            fs::read(&target).expect("read sentinel after config rejection"),
            sentinel
        );
    }

    let config_path = dir.path().join("governance_dag_signing_key_path.toml");
    fs::write(
        &config_path,
        format!(
            r#"[sorafs.storage]
governance_dag_dir = "{}"
governance_dag_signing_key_path = "{}"

[sorafs.storage.governance_dag_service]
enabled = false
"#,
            source_dir.display(),
            link.display(),
        ),
    )
    .expect("write legacy signer config");
    let error = load_service_config(&config_path).expect_err("legacy signing-key path must fail");
    assert!(matches!(&error, GovernanceDagServiceError::Config(_)));
    assert!(
        !error.to_string().contains(&link.display().to_string()),
        "legacy signing-key path leaked into the parser error: {error}"
    );
    assert_eq!(
        fs::read(&target).expect("read sentinel after signer config rejection"),
        sentinel
    );
}

#[test]
fn sealed_checkpoint_rejects_tamper_and_mismatched_store_handle() {
    let source = signed_source(1, 0x36, 1_800_000_000);
    let checkpoint = checkpoint_from_source(&source);
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let store = test_checkpoint_store(provider.clone());
    let revision = save_checkpoint(&store, None, &checkpoint).expect("save sealed checkpoint");
    assert_eq!(
        load_checkpoint(&store).expect("load sealed checkpoint"),
        (Some(checkpoint.clone()), Some(revision))
    );

    let mismatch = OpaqueCheckpointStore::try_new(
        "kms:governance/checkpoint:other",
        TEST_STORE_QUALIFICATION,
        provider.clone(),
    )
    .expect_err("mismatched checkpoint provider handle must fail");
    assert!(mismatch.to_string().contains("does not match"));

    provider
        .qualification_revision
        .store(2, AtomicOrdering::SeqCst);
    let error = load_checkpoint(&store).expect_err("checkpoint provider policy drift must fail");
    assert!(error.to_string().contains("policy changed"));
    provider
        .qualification_revision
        .store(1, AtomicOrdering::SeqCst);

    let drifting_provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let drifting_store = test_checkpoint_store(drifting_provider.clone());
    drifting_provider
        .drift_during_operation
        .store(true, AtomicOrdering::SeqCst);
    let error = load_checkpoint(&drifting_store)
        .expect_err("policy drift during a sealed read must discard its result");
    assert!(error.to_string().contains("policy changed"));

    let drifting_provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let drifting_store = test_checkpoint_store(drifting_provider.clone());
    drifting_provider
        .drift_during_operation
        .store(true, AtomicOrdering::SeqCst);
    let error = save_checkpoint(&drifting_store, None, &checkpoint)
        .expect_err("policy drift during sealed CAS must fail closed");
    assert!(error.to_string().contains("policy changed"));

    let mut inner = provider.inner.lock().expect("lock test store");
    let record = inner.checkpoint.as_mut().expect("checkpoint record");
    let last = record.payload.last_mut().expect("checkpoint is non-empty");
    *last ^= 0x80;
    drop(inner);
    assert!(load_checkpoint(&store).is_err());
}

#[test]
fn sealed_intent_rejects_tamper_rollback_replay_and_store_outage() {
    let source = signed_source(1, 0x37, 1_800_000_000);
    let intent = intent_from_source(&source);
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let store = test_checkpoint_store(provider.clone());
    let revision = save_publish_intent(&store, None, &intent).expect("save sealed intent");
    assert_eq!(
        load_publish_intent(&store).expect("load sealed intent"),
        (Some(intent.clone()), Some(revision))
    );

    delete_publish_intent(&store, Some(revision)).expect("delete exact intent revision");
    let error = save_publish_intent(&store, None, &intent)
        .expect_err("deleted intent generation replay must fail");
    assert!(error.to_string().contains("compare-and-swap failed"));

    let mut next_intent = intent.clone();
    next_intent.generation = next_intent.generation.saturating_add(1);
    let revision =
        save_publish_intent(&store, None, &next_intent).expect("next generation may resume");
    let error = save_publish_intent(&store, Some([0xA5; 32]), &next_intent)
        .expect_err("stale CAS revision must fail");
    assert!(error.to_string().contains("compare-and-swap failed"));

    let mut inner = provider.inner.lock().expect("lock test store");
    let record = inner.publish_intent.as_mut().expect("intent record");
    record
        .payload
        .truncate(record.payload.len().saturating_sub(1));
    drop(inner);
    assert!(load_publish_intent(&store).is_err());

    provider.refuse.store(true, AtomicOrdering::SeqCst);
    let error = load_publish_intent(&store).expect_err("store outage must fail closed");
    assert!(error.to_string().contains("read failed"));
    assert!(!error.to_string().contains("must-never-escape"));
    assert_ne!(revision, [0; 32]);
}

#[test]
fn producer_and_public_service_sealed_slots_coexist_without_cross_mutation() {
    let root = secure_temp_dir();
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let service_checkpoint = GovernanceDagSealedStateRecord::new(
        GovernanceDagSealedStateSlot::Checkpoint,
        7,
        vec![0x71],
    );
    let service_intent = GovernanceDagSealedStateRecord::new(
        GovernanceDagSealedStateSlot::PublishIntent,
        8,
        vec![0x72],
    );
    provider
        .compare_and_swap(
            GovernanceDagSealedStateSlot::Checkpoint,
            None,
            service_checkpoint.clone(),
        )
        .expect("seed service checkpoint slot");
    provider
        .compare_and_swap(
            GovernanceDagSealedStateSlot::PublishIntent,
            None,
            service_intent.clone(),
        )
        .expect("seed service intent slot");

    let publisher_peer_id = b"12D3KooWGovernanceSharedStore".to_vec();
    let signer = Arc::new(PublisherTestSigner {
        handle: "pkcs11:governance-dag:shared-store-primary".to_owned(),
        peer_id: publisher_peer_id.clone(),
        signer: TestSigner::new(0x77),
    });
    let signer = qualify_governance_dag_runtime_signer_provider(
        signer.handle().to_owned(),
        publisher_peer_id,
        signer.public_key(),
        GovernanceDagRuntimeProviderQualificationV1::new(1, [0x83; 32]),
        signer,
    )
    .expect("qualify shared-store producer signer");
    let producer_store = qualify_governance_dag_runtime_checkpoint_store(
        TEST_CHECKPOINT_STORE_HANDLE.to_owned(),
        TEST_STORE_QUALIFICATION,
        provider.clone(),
    )
    .expect("qualify shared sealed store for producer slots");
    let publisher = FilesystemGovernancePublisher::try_new(root.path().join("producer"))
        .expect("create shared-store publisher")
        .with_qualified_runtime_dag_providers(signer, producer_store)
        .expect("bind producer providers to shared sealed store");
    let settlement = settlement(0, current_unix_timestamp_seconds());
    let encoded = norito::to_bytes(&settlement).expect("encode shared-store settlement");
    publisher
        .publish_deal_settlement(&settlement, &encoded)
        .expect("commit producer transaction through producer-only slots");

    assert_eq!(
        provider
            .load(GovernanceDagSealedStateSlot::Checkpoint)
            .expect("read service checkpoint"),
        Some(service_checkpoint.clone())
    );
    assert_eq!(
        provider
            .load(GovernanceDagSealedStateSlot::PublishIntent)
            .expect("read service intent"),
        Some(service_intent)
    );
    let producer_checkpoint = provider
        .load(GovernanceDagSealedStateSlot::ProducerCheckpoint)
        .expect("read producer checkpoint")
        .expect("producer checkpoint exists");
    let producer_intent = provider
        .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
        .expect("read producer intent");
    assert!(producer_intent.is_none());

    let next_service_checkpoint = GovernanceDagSealedStateRecord::new(
        GovernanceDagSealedStateSlot::Checkpoint,
        9,
        vec![0x73],
    );
    provider
        .compare_and_swap(
            GovernanceDagSealedStateSlot::Checkpoint,
            Some(service_checkpoint.revision),
            next_service_checkpoint,
        )
        .expect("advance service-only checkpoint slot");
    assert_eq!(
        provider
            .load(GovernanceDagSealedStateSlot::ProducerCheckpoint)
            .expect("re-read producer checkpoint"),
        Some(producer_checkpoint)
    );
    assert!(
        provider
            .load(GovernanceDagSealedStateSlot::ProducerPublishIntent)
            .expect("re-read producer intent")
            .is_none()
    );
}

#[test]
fn mirror_retention_honours_entry_and_byte_caps() {
    let source = signed_source(3, 0x38, 1_800_000_000);
    let intent = intent_from_source(&source);
    let latest = source.blocks[2].bytes.len() as u64;
    let previous = source.blocks[1].bytes.len() as u64;
    let exact_two = latest + previous;
    let retained = merge_published_blocks(None, &intent, &source, 2, exact_two)
        .expect("retain exact two-block suffix");
    assert_eq!(retained.len(), 2);
    assert_eq!(retained[0].sequence, 1);
    assert_eq!(retained[1].sequence, 2);

    let one = merge_published_blocks(None, &intent, &source, 1, exact_two)
        .expect("entry cap retains one block");
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].sequence, 2);

    let byte_limited = merge_published_blocks(None, &intent, &source, 3, exact_two - 1)
        .expect("byte cap retains the newest fitting suffix");
    assert_eq!(byte_limited.len(), 1);
    assert!(merge_published_blocks(None, &intent, &source, 3, latest - 1).is_err());
}

#[test]
fn canonical_lookup_ids_reject_uppercase_short_and_non_hex() {
    assert!(is_canonical_digest_hex(&"ab".repeat(32)));
    assert!(!is_canonical_digest_hex(&"AB".repeat(32)));
    assert!(!is_canonical_digest_hex("ab"));
    assert!(!is_canonical_digest_hex(&"gg".repeat(32)));
}

#[test]
fn json_response_etag_supports_exact_not_modified() {
    let value = JsonValue::from("stable");
    let first = json_response(StatusCode::OK, value.clone(), &HeaderMap::new());
    assert_eq!(first.status(), StatusCode::OK);
    let etag = first
        .headers()
        .get(header::ETAG)
        .expect("response has ETag")
        .clone();
    let mut request_headers = HeaderMap::new();
    request_headers.insert(header::IF_NONE_MATCH, etag.clone());
    let second = json_response(StatusCode::OK, value, &request_headers);
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(second.headers().get(header::ETAG), Some(&etag));
}

#[tokio::test]
async fn routes_reject_noncanonical_identifiers_before_lookup() {
    let state = ApiState(Arc::new(RwLock::new(ApiSnapshot {
        live: true,
        ready: true,
        ..ApiSnapshot::default()
    })));
    let app = service_router(state);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/sorafs/governance/dag/blocks/ABCD")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("route response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/sorafs/governance/dag/digests/gggg")
                .body(Body::empty())
                .expect("build request"),
        )
        .await
        .expect("route response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn private_ipfs_permission_does_not_authorize_private_head_endpoint() {
    let config = SorafsGovernanceDagService {
        allow_insecure_http: true,
        allow_private_ipfs_endpoint: true,
        allow_private_head_endpoint: false,
        ..SorafsGovernanceDagService::default()
    };
    let ipfs = build_pinned_endpoint(
        "http://127.0.0.1:5001",
        test_authenticator(
            TEST_IPFS_AUTH_HANDLE,
            GovernanceDagAuthenticationScope::Ipfs,
        ),
        GovernanceDagAuthenticationScope::Ipfs,
        &config,
        true,
    )
    .await;
    assert!(ipfs.is_ok());
    let head = build_pinned_endpoint(
        "http://127.0.0.1:9099/head",
        test_authenticator(
            TEST_HEAD_AUTH_HANDLE,
            GovernanceDagAuthenticationScope::SignedHead,
        ),
        GovernanceDagAuthenticationScope::SignedHead,
        &config,
        false,
    )
    .await;
    assert!(head.is_err());
}

#[tokio::test]
async fn dns_policy_rejects_mixed_mapped_overcap_and_timeout_answers() {
    let public = "8.8.8.8:443".parse().expect("public address");
    let private = "127.0.0.1:443".parse().expect("private address");
    assert!(
        resolve_endpoint_addresses(
            std::future::ready(Ok(vec![public, private])),
            Duration::from_secs(1),
            false,
        )
        .await
        .is_err()
    );

    let mapped = SocketAddr::new(
        IpAddr::V6("::ffff:127.0.0.1".parse().expect("mapped IPv6")),
        443,
    );
    assert!(
        resolve_endpoint_addresses(
            std::future::ready(Ok(vec![mapped])),
            Duration::from_secs(1),
            false,
        )
        .await
        .is_err()
    );

    let over_cap = (1..=(MAX_DNS_ADDRESSES + 1))
        .map(|last| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 4, last as u8)), 443))
        .collect::<Vec<_>>();
    assert!(
        resolve_endpoint_addresses(
            std::future::ready(Ok(over_cap)),
            Duration::from_secs(1),
            false,
        )
        .await
        .is_err()
    );

    let delayed = async {
        time::sleep(Duration::from_millis(50)).await;
        Ok(vec![public])
    };
    assert!(
        resolve_endpoint_addresses(delayed, Duration::from_millis(1), false)
            .await
            .is_err()
    );

    let calls = Arc::new(AtomicU64::new(0));
    let calls_for_resolution = calls.clone();
    let resolved = resolve_endpoint_addresses(
        async move {
            calls_for_resolution.fetch_add(1, Ordering::SeqCst);
            Ok(vec![public, public])
        },
        Duration::from_secs(1),
        false,
    )
    .await
    .expect("one pinned public DNS snapshot");
    assert_eq!(resolved, vec![public]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn ipfs_urls_cids_and_secret_debug_output_are_canonical() {
    let provider = Arc::new(TestAuthenticator::new(
        TEST_IPFS_AUTH_HANDLE,
        "never-log-this-token",
    ));
    let authenticator = OpaqueAuthenticator::try_new(
        TEST_IPFS_AUTH_HANDLE,
        TEST_AUTH_QUALIFICATION,
        test_request_auth_policy(provider.public_key()),
        provider,
        GovernanceDagAuthenticationScope::Ipfs,
        test_replay_store(),
        "IPFS authenticator",
    )
    .expect("bind test authenticator");
    let endpoint = PinnedEndpoint {
        url: Url::parse("http://127.0.0.1:5001/").expect("test URL"),
        client: Client::builder().no_proxy().build().expect("test client"),
        authentication_scope: GovernanceDagAuthenticationScope::Ipfs,
        authenticator: authenticator.clone(),
        max_request_bytes: GOVERNANCE_DAG_BLOCK_MAX_CANONICAL_BYTES_V1 as u64,
    };
    let url = endpoint
        .ipfs_url(
            "api/v0/cat",
            &[("arg", TEST_CID_PAYLOAD), ("progress", "false")],
        )
        .expect("canonical IPFS URL");
    let pairs = url.query_pairs().collect::<Vec<_>>();
    assert_eq!(pairs.len(), 2, "query fields must not be duplicated");
    assert_eq!(pairs[0], ("arg".into(), TEST_CID_PAYLOAD.into()));
    assert_eq!(pairs[1], ("progress".into(), "false".into()));

    for cid in [
        TEST_CID_PAYLOAD,
        TEST_CID_BLOCK,
        TEST_CID_HEAD,
        TEST_CID_OLD,
        TEST_CID_NEW,
        TEST_CID_ATTACKER,
    ] {
        assert!(is_canonical_cid_v1(cid), "valid CID rejected: {cid}");
        assert_eq!(
            validate_ipfs_cid(cid).expect("canonical CID must validate"),
            cid
        );
    }
    let uppercase = TEST_CID_PAYLOAD.to_ascii_uppercase();
    let padded = format!("{TEST_CID_PAYLOAD}=");
    let truncated = &TEST_CID_PAYLOAD[..TEST_CID_PAYLOAD.len() - 1];
    for cid in [
        "",
        "QmYwAPJzv5CZsnAzt8auVZRnGi2j4XQJKiTyrZq4XgNLwN",
        "bafytestcid",
        uppercase.as_str(),
        padded.as_str(),
        truncated,
    ] {
        assert!(!is_canonical_cid_v1(cid), "invalid CID accepted: {cid}");
        assert!(validate_ipfs_cid(cid).is_err());
    }

    let rendered = format!("{authenticator:?}");
    assert!(rendered.contains("[REDACTED]"));
    assert!(!rendered.contains("never-log-this-token"));
    assert!(rendered.contains(TEST_IPFS_AUTH_HANDLE));
}

#[test]
fn authenticator_rotates_per_request_and_redacts_provider_failures() {
    let provider = Arc::new(TestAuthenticator::new(
        TEST_IPFS_AUTH_HANDLE,
        "first-secret-token",
    ));
    let authenticator = OpaqueAuthenticator::try_new(
        TEST_IPFS_AUTH_HANDLE,
        TEST_AUTH_QUALIFICATION,
        test_request_auth_policy(provider.public_key()),
        provider.clone(),
        GovernanceDagAuthenticationScope::Ipfs,
        test_replay_store(),
        "IPFS authenticator",
    )
    .expect("bind runtime authenticator");
    let client = Client::builder().no_proxy().build().expect("test client");
    let url = Url::parse("https://example.invalid/").expect("test URL");
    let request = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .build()
        .expect("build test request");
    let descriptor = canonical_outbound_request_descriptor(
        &request,
        GovernanceDagAuthenticationScope::Ipfs,
        1024,
    )
    .expect("canonical test request");

    let first = authenticator
        .authenticate(&descriptor)
        .expect("authenticate first request");
    assert_eq!(first.request_digest(), descriptor.request_digest());
    assert_eq!(first.public_key(), provider.public_key());

    provider.rotate("rotated-secret-token");
    let rotated = authenticator
        .authenticate(&descriptor)
        .expect("authenticate rotated request");
    assert_ne!(first.nonce(), rotated.nonce());

    provider
        .qualification_revision
        .store(2, AtomicOrdering::SeqCst);
    let error = authenticator
        .authenticate(&descriptor)
        .expect_err("authenticator policy drift must fail closed");
    assert!(error.to_string().contains("policy changed"));
    provider
        .qualification_revision
        .store(1, AtomicOrdering::SeqCst);

    let drifting_provider = Arc::new(TestAuthenticator::new(
        TEST_IPFS_AUTH_HANDLE,
        "must-not-be-returned",
    ));
    let drifting_authenticator = OpaqueAuthenticator::try_new(
        TEST_IPFS_AUTH_HANDLE,
        TEST_AUTH_QUALIFICATION,
        test_request_auth_policy(drifting_provider.public_key()),
        drifting_provider.clone(),
        GovernanceDagAuthenticationScope::Ipfs,
        test_replay_store(),
        "IPFS authenticator",
    )
    .expect("bind stable runtime authenticator");
    drifting_provider
        .drift_during_authentication
        .store(true, AtomicOrdering::SeqCst);
    let error = drifting_authenticator
        .authenticate(&descriptor)
        .expect_err("policy drift during authentication must discard the request");
    assert!(error.to_string().contains("policy changed"));
    assert!(!error.to_string().contains("must-not-be-returned"));

    provider.refuse.store(true, AtomicOrdering::SeqCst);
    let error = authenticator
        .authenticate(&descriptor)
        .expect_err("authenticator outage must fail closed");
    assert!(error.to_string().contains("refused"));
    assert!(!error.to_string().contains("rotated-secret-token"));

    let mismatch = OpaqueAuthenticator::try_new(
        "vault:governance/ipfs:other",
        TEST_AUTH_QUALIFICATION,
        test_request_auth_policy(provider.public_key()),
        provider,
        GovernanceDagAuthenticationScope::Ipfs,
        test_replay_store(),
        "IPFS authenticator",
    )
    .expect_err("mismatched authenticator handle must fail");
    assert!(mismatch.to_string().contains("does not match"));
}

#[test]
fn request_auth_envelope_rejects_tamper_replay_key_and_time_failures() {
    let provider = Arc::new(TestAuthenticator::new(
        TEST_IPFS_AUTH_HANDLE,
        "never-expose-hsm-diagnostic",
    ));
    let authenticator = OpaqueAuthenticator::try_new(
        TEST_IPFS_AUTH_HANDLE,
        TEST_AUTH_QUALIFICATION,
        test_request_auth_policy(provider.public_key()),
        provider,
        GovernanceDagAuthenticationScope::Ipfs,
        test_replay_store(),
        "IPFS authenticator",
    )
    .expect("bind request-auth verifier");
    let request = canonical_test_request(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/pin/add?arg=cid&recursive=true",
        &[("accept-encoding", "identity")],
        b"",
    );
    let tampered = canonical_test_request(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/pin/add?arg=other&recursive=true",
        &[("accept-encoding", "identity")],
        b"",
    );
    let now = current_unix_timestamp_seconds();
    let envelope = signed_test_request_auth_envelope(
        TEST_IPFS_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x11; 32],
    );
    authenticator
        .validate_envelope(&request, &envelope)
        .expect("accept first exact envelope");
    let replay = authenticator
        .validate_envelope(&request, &envelope)
        .expect_err("reject exact nonce replay");
    assert!(replay.to_string().contains("replay"));
    let tamper = authenticator
        .validate_envelope(&tampered, &envelope)
        .expect_err("reject URL/request-digest tamper");
    assert!(tamper.to_string().contains("does not match"));

    let wrong_key = signed_test_request_auth_envelope(
        TEST_HEAD_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x12; 32],
    );
    assert!(
        authenticator
            .validate_envelope(&request, &wrong_key)
            .expect_err("reject wrong public key")
            .to_string()
            .contains("does not match")
    );

    let invalid_signature = GovernanceDagRequestAuthenticationEnvelopeV1::try_new(
        &request,
        now,
        now + 15,
        [0x13; 32],
        test_request_auth_public_key(TEST_IPFS_AUTH_HANDLE),
        [0x55; 64],
    )
    .expect("structurally non-zero envelope");
    assert!(
        authenticator
            .validate_envelope(&request, &invalid_signature)
            .expect_err("reject invalid signature")
            .to_string()
            .contains("signature")
    );

    for (issued_at, expires_at, nonce, label) in [
        (now - 20, now - 1, [0x21; 32], "stale"),
        (now + 6, now + 16, [0x22; 32], "future"),
        (now, now + 31, [0x23; 32], "overlong"),
    ] {
        let envelope = signed_test_request_auth_envelope(
            TEST_IPFS_AUTH_HANDLE,
            &request,
            issued_at,
            expires_at,
            nonce,
        );
        let error = authenticator
            .validate_envelope(&request, &envelope)
            .unwrap_err();
        assert!(
            error.to_string().contains(label)
                || error.to_string().contains("future")
                || error.to_string().contains("overlong"),
            "{label} envelope returned unexpected error: {error}"
        );
    }
}

#[test]
fn sealed_request_auth_replay_fences_two_replica_cas_race() {
    let barrier = Arc::new(Barrier::new(2));
    let shared_store = Arc::new(
        TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE).with_replay_load_barrier(barrier),
    );
    let first = test_authenticator_with_store(
        Arc::new(TestAuthenticator::new(
            TEST_IPFS_AUTH_HANDLE,
            "first-replica-hsm",
        )),
        GovernanceDagAuthenticationScope::Ipfs,
        shared_store.clone(),
    );
    let second = test_authenticator_with_store(
        Arc::new(TestAuthenticator::new(
            TEST_IPFS_AUTH_HANDLE,
            "second-replica-hsm",
        )),
        GovernanceDagAuthenticationScope::Ipfs,
        shared_store,
    );
    let retry = second.clone();
    let request = canonical_test_request(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/pin/add?arg=shared",
        &[("accept-encoding", "identity")],
        b"",
    );
    let now = current_unix_timestamp_seconds();
    let envelope = signed_test_request_auth_envelope(
        TEST_IPFS_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0xA7; 32],
    );
    let first_request = request.clone();
    let first_envelope = envelope.clone();
    let first_result =
        std::thread::spawn(move || first.validate_envelope(&first_request, &first_envelope));
    let second_request = request.clone();
    let second_envelope = envelope.clone();
    let second_result =
        std::thread::spawn(move || second.validate_envelope(&second_request, &second_envelope));
    let results = [
        first_result.join().expect("join first replay consumer"),
        second_result.join().expect("join second replay consumer"),
    ];
    assert_eq!(
        results.iter().filter(|result| result.is_ok()).count(),
        1,
        "linearizable CAS must accept the shared nonce exactly once"
    );
    let conflict = results
        .iter()
        .find_map(|result| result.as_ref().err())
        .expect("one replica must lose the replay-state CAS");
    assert!(conflict.to_string().contains("compare-and-swap failed"));

    let replay = retry
        .validate_envelope(&request, &envelope)
        .expect_err("a later replica must observe the committed duplicate nonce");
    assert!(replay.to_string().contains("replay was rejected"));
}

#[test]
fn sealed_request_auth_replay_prunes_expiry_but_never_evicts_live_capacity() {
    let now = 1_700_000_000_u64;
    let entries = (0..GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1)
        .map(|index| {
            let mut nonce = [0_u8; 32];
            nonce[0] = 1;
            nonce[24..].copy_from_slice(
                &u64::try_from(index)
                    .expect("replay cache index fits u64")
                    .to_be_bytes(),
            );
            RequestAuthReplayEntryV1 {
                nonce,
                expires_at_unix_secs: now + 10,
            }
        })
        .collect();
    let state = RequestAuthReplayStateV1 {
        version: REQUEST_AUTH_REPLAY_STATE_VERSION_V1,
        entries,
    };
    let payload = norito::to_bytes(&state).expect("encode full replay state");
    assert!(
        payload.len()
            <= governance_dag_sealed_state_payload_max_bytes_v1(
                GovernanceDagSealedStateSlot::IpfsRequestReplay,
            )
    );
    let decoded: RequestAuthReplayStateV1 = norito::decode_from_bytes_with_limits(
        &payload,
        request_auth_replay_decode_limits(governance_dag_sealed_state_payload_max_bytes_v1(
            GovernanceDagSealedStateSlot::IpfsRequestReplay,
        )),
    )
    .expect("full replay state must decode within its resource budget");
    assert_eq!(decoded, state);
    let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    {
        let mut inner = provider.inner.lock().expect("lock test sealed state");
        inner.ipfs_request_replay = Some(GovernanceDagSealedStateRecord::new(
            GovernanceDagSealedStateSlot::IpfsRequestReplay,
            1,
            payload,
        ));
        inner.ipfs_request_replay_generation_floor = 1;
    }
    let store = test_checkpoint_store(provider.clone());
    let full = consume_sealed_request_auth_nonce(
        &store,
        GovernanceDagSealedStateSlot::IpfsRequestReplay,
        [2; 32],
        now + 20,
        now,
    )
    .expect_err("live replay entries must never be evicted at capacity");
    assert!(
        full.to_string().contains("bounded capacity"),
        "unexpected full replay-state error: {full}"
    );

    consume_sealed_request_auth_nonce(
        &store,
        GovernanceDagSealedStateSlot::IpfsRequestReplay,
        [2; 32],
        now + 20,
        now + 11,
    )
    .expect("expired replay entries should be pruned before admission");
    let observed = load_sealed_record(&store, GovernanceDagSealedStateSlot::IpfsRequestReplay)
        .expect("load pruned replay state")
        .expect("pruned replay state must exist");
    let observed_state = decode_request_auth_replay_state(
        &observed,
        GovernanceDagSealedStateSlot::IpfsRequestReplay,
        now + 11,
    )
    .expect("decode pruned replay state");
    assert_eq!(
        observed_state.entries,
        vec![RequestAuthReplayEntryV1 {
            nonce: [2; 32],
            expires_at_unix_secs: now + 20,
        }]
    );
    assert_eq!(observed.generation, 2);
}

#[test]
fn sealed_request_auth_replay_rejects_corrupted_state() {
    let unsorted = norito::to_bytes(&RequestAuthReplayStateV1 {
        version: REQUEST_AUTH_REPLAY_STATE_VERSION_V1,
        entries: vec![
            RequestAuthReplayEntryV1 {
                nonce: [0x22; 32],
                expires_at_unix_secs: 1_700_000_010,
            },
            RequestAuthReplayEntryV1 {
                nonce: [0x11; 32],
                expires_at_unix_secs: 1_700_000_010,
            },
        ],
    })
    .expect("encode structurally valid but unsorted replay state");
    for (payload, expected_error) in [
        (vec![0xFF], "not valid canonical Norito"),
        (unsorted, "contains invalid entries"),
    ] {
        let provider = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        {
            let mut inner = provider.inner.lock().expect("lock test sealed state");
            inner.ipfs_request_replay = Some(GovernanceDagSealedStateRecord::new(
                GovernanceDagSealedStateSlot::IpfsRequestReplay,
                1,
                payload,
            ));
            inner.ipfs_request_replay_generation_floor = 1;
        }
        let error = consume_sealed_request_auth_nonce(
            &test_checkpoint_store(provider),
            GovernanceDagSealedStateSlot::IpfsRequestReplay,
            [0x31; 32],
            1_700_000_010,
            1_700_000_000,
        )
        .expect_err("corrupted replay state must fail closed");
        assert!(error.to_string().contains(expected_error));
    }
}

#[test]
fn sealed_http_receiver_accepts_canonical_ipfs_and_signed_head_requests() {
    let now = 1_700_000_000;
    let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let cases = [
        (
            GovernanceDagAuthenticationScope::Ipfs,
            "POST",
            "https://example.invalid/api/v0/add?pin=false",
            vec![
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.ipld.raw"),
            ],
            b"canonical-block".as_slice(),
            [0x41; 32],
        ),
        (
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head",
            vec![
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
                ("if-match", "\"generation-7\""),
            ],
            b"canonical-head".as_slice(),
            [0x42; 32],
        ),
    ];

    for (scope, method, url, selected, body, nonce) in cases {
        let receiver = test_sealed_http_receiver(scope, store.clone());
        assert_eq!(receiver.scope(), scope);
        assert_eq!(receiver.max_body_bytes(), 1024 * 1024);
        assert_eq!(
            receiver.checkpoint_store_handle(),
            TEST_CHECKPOINT_STORE_HANDLE
        );
        assert_eq!(
            receiver.checkpoint_store_qualification(),
            TEST_STORE_QUALIFICATION
        );
        let (expected, headers) =
            sealed_receiver_request_parts(scope, method, url, &selected, body, now, nonce);
        let observed = verify_sealed_request(&receiver, &expected, &headers, body, now)
            .expect("canonical sealed ingress request");
        assert_eq!(observed, expected);
    }

    let inner = store.inner.lock().expect("lock sealed replay state");
    assert!(inner.ipfs_request_replay.is_some());
    assert!(inner.signed_head_request_replay.is_some());
}

#[test]
fn sealed_http_receiver_constructor_rejects_missing_or_unqualified_store() {
    let policy = test_request_auth_policy(test_request_auth_public_key(TEST_IPFS_AUTH_HANDLE));
    let construct =
        |max_body_bytes,
         handle: &str,
         qualification,
         store: Option<Arc<dyn GovernanceDagSealedCheckpointStore>>| {
            GovernanceDagSealedHttpRequestReceiverV1::try_new(
                GovernanceDagAuthenticationScope::Ipfs,
                max_body_bytes,
                policy,
                handle,
                qualification,
                store,
            )
        };

    assert!(
        construct(
            1024,
            TEST_CHECKPOINT_STORE_HANDLE,
            TEST_STORE_QUALIFICATION,
            None,
        )
        .expect_err("missing sealed store")
        .to_string()
        .contains("was not injected")
    );
    assert!(
        construct(
            0,
            TEST_CHECKPOINT_STORE_HANDLE,
            TEST_STORE_QUALIFICATION,
            Some(Arc::new(
                TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE,)
            )),
        )
        .expect_err("zero request bound")
        .to_string()
        .contains("must be non-zero")
    );
    assert!(
        construct(
            1024,
            TEST_CHECKPOINT_STORE_HANDLE,
            TEST_STORE_QUALIFICATION,
            Some(Arc::new(TestSealedStore::new(
                "kms:governance/checkpoint:substituted",
            ))),
        )
        .expect_err("substituted sealed store")
        .to_string()
        .contains("does not match configured handle")
    );
    assert!(
        construct(
            1024,
            "test://governance/checkpoint",
            TEST_STORE_QUALIFICATION,
            Some(Arc::new(TestSealedStore::new(
                "test://governance/checkpoint",
            ))),
        )
        .expect_err("test-marked sealed store")
        .to_string()
        .contains("test-marked")
    );

    let stale = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    stale
        .qualification_refuse
        .store(true, AtomicOrdering::SeqCst);
    let error = construct(
        1024,
        TEST_CHECKPOINT_STORE_HANDLE,
        TEST_STORE_QUALIFICATION,
        Some(stale),
    )
    .expect_err("stale sealed store");
    assert!(
        error
            .to_string()
            .contains("unavailable, stale, or unqualified")
    );
    assert!(!error.to_string().contains("kms_access_token"));
}

#[test]
fn sealed_http_receiver_rejects_duplicate_across_receiver_instances() {
    let now = 1_700_000_000;
    let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let first = test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
    let second = test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
    let (request, headers) = sealed_receiver_request_parts(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/pin/add?arg=cid&recursive=true",
        &[("accept-encoding", "identity")],
        b"",
        now,
        [0x43; 32],
    );
    let verify = |receiver: &GovernanceDagSealedHttpRequestReceiverV1| {
        verify_sealed_request(receiver, &request, &headers, b"", now)
    };

    assert_eq!(verify(&first).expect("first receiver accepts"), request);
    let replay = verify(&second).expect_err("second receiver rejects durable replay");
    assert!(replay.to_string().contains("replay was rejected"));
    assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 1);
}

#[test]
fn sealed_http_receiver_cas_race_accepts_exactly_one_replica() {
    let now = 1_700_000_000;
    let barrier = Arc::new(Barrier::new(2));
    let store = Arc::new(
        TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE).with_replay_load_barrier(barrier),
    );
    let request_parts = sealed_receiver_request_parts(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/pin/add?arg=cid&recursive=true",
        &[("accept-encoding", "identity")],
        b"",
        now,
        [0x44; 32],
    );
    let mut threads = Vec::new();
    for _ in 0..2 {
        let receiver =
            test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
        let (request, headers) = request_parts.clone();
        threads.push(std::thread::spawn(move || {
            verify_sealed_request(&receiver, &request, &headers, b"", now)
        }));
    }
    let results = threads
        .into_iter()
        .map(|thread| thread.join().expect("join sealed receiver replica"))
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
    assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 2);
}

#[test]
fn sealed_http_receiver_rejects_request_failures_before_state_mutation() {
    let now = 1_700_000_000;
    let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    let receiver = test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
    let (request, valid_headers) = sealed_receiver_request_parts(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/add?pin=false",
        &[("accept-encoding", "identity")],
        b"body",
        now,
        [0x45; 32],
    );
    let verify = |method: &str,
                  url: &str,
                  headers: &[(String, Vec<u8>)],
                  body: &[u8],
                  verification_time: u64| {
        receiver.verify_http_request(
            method,
            url,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_slice())),
            body,
            verification_time,
        )
    };

    let mut missing = valid_headers.clone();
    missing.remove(0);
    assert!(
        verify(
            request.method(),
            request.canonical_url(),
            &missing,
            b"body",
            now
        )
        .is_err()
    );
    assert!(verify("PUT", request.canonical_url(), &valid_headers, b"body", now,).is_err());
    assert!(
        verify(
            request.method(),
            "https://example.invalid/api/v0/add?pin=true",
            &valid_headers,
            b"body",
            now,
        )
        .is_err()
    );
    assert!(
        verify(
            request.method(),
            request.canonical_url(),
            &valid_headers,
            b"tampered-body",
            now,
        )
        .is_err()
    );
    assert!(
        verify(
            request.method(),
            request.canonical_url(),
            &valid_headers,
            b"body",
            now + 16,
        )
        .is_err()
    );

    let wrong_key_envelope = signed_test_request_auth_envelope(
        TEST_HEAD_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x46; 32],
    );
    let mut wrong_key_headers = request_auth_header_fields(&wrong_key_envelope);
    wrong_key_headers.extend([
        ("accept-encoding".to_owned(), b"identity".to_vec()),
        ("content-length".to_owned(), b"4".to_vec()),
    ]);
    assert!(
        verify(
            request.method(),
            request.canonical_url(),
            &wrong_key_headers,
            b"body",
            now,
        )
        .is_err()
    );

    let mut tampered_signature = valid_headers.clone();
    let signature = tampered_signature
        .iter_mut()
        .find(|(name, _value)| name == "x-sorafs-governance-auth-signature")
        .expect("signature header is present");
    signature.1[0] = if signature.1[0] == b'0' { b'1' } else { b'0' };
    assert!(
        verify(
            request.method(),
            request.canonical_url(),
            &tampered_signature,
            b"body",
            now,
        )
        .is_err()
    );

    let mut unknown_header = valid_headers.clone();
    unknown_header.push((
        "x-sorafs-governance-auth-extension".to_owned(),
        b"1".to_vec(),
    ));
    assert!(
        verify(
            request.method(),
            request.canonical_url(),
            &unknown_header,
            b"body",
            now,
        )
        .is_err()
    );

    let head_receiver =
        test_sealed_http_receiver(GovernanceDagAuthenticationScope::SignedHead, store.clone());
    assert!(verify_sealed_request(&head_receiver, &request, &valid_headers, b"body", now).is_err());

    assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 0);
    let inner = store.inner.lock().expect("lock unchanged sealed state");
    assert!(inner.ipfs_request_replay.is_none());
    assert!(inner.signed_head_request_replay.is_none());
}

#[test]
fn sealed_http_receiver_fails_closed_on_store_drift_and_readback_divergence() {
    let now = 1_700_000_000;
    for failure in ["cas-drift", "readback-divergence"] {
        let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        match failure {
            "cas-drift" => store
                .drift_during_replay_cas
                .store(true, AtomicOrdering::SeqCst),
            "readback-divergence" => store
                .diverge_replay_readback
                .store(true, AtomicOrdering::SeqCst),
            _ => unreachable!(),
        }
        let receiver =
            test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
        let (request, headers) = sealed_receiver_request_parts(
            GovernanceDagAuthenticationScope::Ipfs,
            "POST",
            "https://example.invalid/api/v0/pin/add?arg=cid&recursive=true",
            &[("accept-encoding", "identity")],
            b"",
            now,
            if failure == "cas-drift" {
                [0x47; 32]
            } else {
                [0x48; 32]
            },
        );
        let error = verify_sealed_request(&receiver, &request, &headers, b"", now)
            .expect_err("store ambiguity cannot authorize ingress");
        let message = error.to_string();
        if failure == "cas-drift" {
            assert!(message.contains("identity or policy changed"));
        } else {
            assert!(message.contains("readback diverged"));
        }
        assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 1);
    }
}

#[test]
fn sealed_http_receiver_rejects_corrupt_and_noncanonical_replay_payloads() {
    let now = 1_700_000_000;
    let mut noncanonical = norito::to_bytes(&RequestAuthReplayStateV1 {
        version: REQUEST_AUTH_REPLAY_STATE_VERSION_V1,
        entries: Vec::new(),
    })
    .expect("encode canonical empty replay state");
    noncanonical.push(0);
    for payload in [vec![0xff], noncanonical] {
        let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
        {
            let mut inner = store.inner.lock().expect("lock replay state");
            inner.ipfs_request_replay = Some(GovernanceDagSealedStateRecord::new(
                GovernanceDagSealedStateSlot::IpfsRequestReplay,
                1,
                payload,
            ));
            inner.ipfs_request_replay_generation_floor = 1;
        }
        let receiver =
            test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
        let (request, headers) = sealed_receiver_request_parts(
            GovernanceDagAuthenticationScope::Ipfs,
            "GET",
            "https://example.invalid/api/v0/cat?arg=cid",
            &[("accept-encoding", "identity")],
            b"",
            now,
            [0x49; 32],
        );
        let error = verify_sealed_request(&receiver, &request, &headers, b"", now)
            .expect_err("invalid sealed payload cannot authorize ingress");
        assert!(error.to_string().contains("canonical"));
        assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 0);
    }
}

#[test]
fn sealed_http_receiver_prunes_expiry_without_evicting_live_capacity() {
    let now = 1_700_000_000;
    let entries = (0..GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1)
        .map(|index| RequestAuthReplayEntryV1 {
            nonce: {
                let mut nonce = [0; 32];
                nonce[24..].copy_from_slice(&(index as u64 + 1).to_be_bytes());
                nonce
            },
            expires_at_unix_secs: now + 20,
        })
        .collect::<Vec<_>>();
    let store = Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE));
    {
        let payload = norito::to_bytes(&RequestAuthReplayStateV1 {
            version: REQUEST_AUTH_REPLAY_STATE_VERSION_V1,
            entries: entries.clone(),
        })
        .expect("encode full live replay state");
        let mut inner = store.inner.lock().expect("lock replay state");
        inner.ipfs_request_replay = Some(GovernanceDagSealedStateRecord::new(
            GovernanceDagSealedStateSlot::IpfsRequestReplay,
            1,
            payload,
        ));
        inner.ipfs_request_replay_generation_floor = 1;
    }
    let receiver = test_sealed_http_receiver(GovernanceDagAuthenticationScope::Ipfs, store.clone());
    let (request, headers) = sealed_receiver_request_parts(
        GovernanceDagAuthenticationScope::Ipfs,
        "GET",
        "https://example.invalid/api/v0/cat?arg=cid",
        &[("accept-encoding", "identity")],
        b"",
        now,
        [0xff; 32],
    );
    let full = verify_sealed_request(&receiver, &request, &headers, b"", now)
        .expect_err("live replay capacity must not evict");
    assert!(full.to_string().contains("bounded capacity"));
    assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 0);

    {
        let mut expired = entries;
        expired[0].expires_at_unix_secs = now;
        let payload = norito::to_bytes(&RequestAuthReplayStateV1 {
            version: REQUEST_AUTH_REPLAY_STATE_VERSION_V1,
            entries: expired,
        })
        .expect("encode replay state with one expired entry");
        let mut inner = store.inner.lock().expect("lock replay state");
        inner.ipfs_request_replay = Some(GovernanceDagSealedStateRecord::new(
            GovernanceDagSealedStateSlot::IpfsRequestReplay,
            2,
            payload,
        ));
        inner.ipfs_request_replay_generation_floor = 2;
    }
    verify_sealed_request(&receiver, &request, &headers, b"", now)
        .expect("one expired entry makes bounded room");
    assert_eq!(store.replay_cas_calls.load(AtomicOrdering::SeqCst), 1);
    let observed = store
        .inner
        .lock()
        .expect("lock committed replay state")
        .ipfs_request_replay
        .clone()
        .expect("committed replay state");
    let state = decode_request_auth_replay_state(
        &observed,
        GovernanceDagSealedStateSlot::IpfsRequestReplay,
        now,
    )
    .expect("decode committed replay state");
    assert_eq!(
        state.entries.len(),
        GOVERNANCE_DAG_REQUEST_AUTH_REPLAY_CACHE_CAPACITY_V1
    );
    assert!(
        state
            .entries
            .iter()
            .all(|entry| entry.expires_at_unix_secs > now)
    );
    assert!(state.entries.iter().any(|entry| entry.nonce == [0xff; 32]));
}

#[test]
fn inbound_request_auth_accepts_canonical_ipfs_and_head_operations() {
    let now = 1_700_000_000;
    let ipfs_policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_IPFS_AUTH_HANDLE),
        30,
        5,
    )
    .expect("valid IPFS receiver policy");
    let head_policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_HEAD_AUTH_HANDLE),
        30,
        5,
    )
    .expect("valid signed-head receiver policy");
    let cases = vec![
        (
            GovernanceDagAuthenticationScope::Ipfs,
            "GET",
            "https://example.invalid/api/v0/cat?arg=cid",
            vec![("accept-encoding", b"identity".as_slice())],
            b"".as_slice(),
            TEST_IPFS_AUTH_HANDLE,
            [0x31; 32],
        ),
        (
            GovernanceDagAuthenticationScope::Ipfs,
            "POST",
            "https://example.invalid/api/v0/add?pin=false",
            vec![
                (
                    "content-type",
                    b"multipart/form-data;boundary=gdag".as_slice(),
                ),
                ("accept-encoding", b"identity".as_slice()),
            ],
            b"canonical-block".as_slice(),
            TEST_IPFS_AUTH_HANDLE,
            [0x32; 32],
        ),
        (
            GovernanceDagAuthenticationScope::SignedHead,
            "GET",
            "https://example.invalid/governance/head",
            vec![
                ("if-none-match", b"\"v7\"".as_slice()),
                ("accept-encoding", b"identity".as_slice()),
            ],
            b"".as_slice(),
            TEST_HEAD_AUTH_HANDLE,
            [0x33; 32],
        ),
        (
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head",
            vec![
                ("if-match", b"\"v7\"".as_slice()),
                ("content-type", b"application/vnd.iroha.norito".as_slice()),
                ("accept-encoding", b"identity".as_slice()),
            ],
            b"canonical-head".as_slice(),
            TEST_HEAD_AUTH_HANDLE,
            [0x34; 32],
        ),
    ];
    let backend_calls = AtomicU64::new(0);
    let mut ipfs_replay_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
    let mut head_replay_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
    for (scope, method, url, headers, body, handle, nonce) in cases {
        let request = GovernanceDagCanonicalRequestV1::try_from_http_parts(
            scope,
            method,
            url,
            headers,
            body,
            1024 * 1024,
        )
        .expect("canonical inbound request");
        let envelope = signed_test_request_auth_envelope(handle, &request, now, now + 15, nonce);
        let mut headers = request_auth_header_fields(&envelope);
        headers.push((
            "content-length".to_owned(),
            body.len().to_string().into_bytes(),
        ));
        headers.push(("cache-control".to_owned(), b"no-store".to_vec()));
        headers.push(("x-request-id".to_owned(), b"public-request-id".to_vec()));
        let (policy, replay_cache) = match scope {
            GovernanceDagAuthenticationScope::Ipfs => (&ipfs_policy, &mut ipfs_replay_cache),
            GovernanceDagAuthenticationScope::SignedHead => (&head_policy, &mut head_replay_cache),
        };
        verify_request_before_test_backend(
            &request,
            &headers,
            body,
            scope,
            policy,
            now,
            replay_cache,
            &backend_calls,
        )
        .expect("verified request reaches the test backend");
    }
    assert_eq!(backend_calls.load(AtomicOrdering::SeqCst), 4);
}

#[test]
fn inbound_request_auth_header_mapping_is_an_exact_hard_cut() {
    let now = 1_700_000_000;
    let request = canonical_test_request(
        GovernanceDagAuthenticationScope::Ipfs,
        "POST",
        "https://example.invalid/api/v0/pin/add?arg=cid&recursive=true",
        &[("accept-encoding", "identity")],
        b"",
    );
    let envelope = signed_test_request_auth_envelope(
        TEST_IPFS_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0xab; 32],
    );
    let canonical = request_auth_header_fields(&envelope);
    let parsed = parse_governance_dag_request_authentication_headers_v1(
        canonical
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_slice()))
            .chain(std::iter::once(("accept-encoding", b"identity".as_slice()))),
    )
    .expect("ignore ordinary headers and parse the exact auth header set");
    assert_eq!(parsed, envelope);
    let policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_IPFS_AUTH_HANDLE),
        30,
        5,
    )
    .expect("valid IPFS receiver policy");
    let mut zero_bound_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
    let zero_bound_error = GovernanceDagHttpRequestReceiverV1::try_new(
        GovernanceDagAuthenticationScope::Ipfs,
        0,
        &policy,
        &mut zero_bound_cache,
    )
    .expect_err("receiver must reject a zero body ceiling");
    assert_eq!(
        zero_bound_error,
        GovernanceDagRequestAuthenticationErrorV1::NoncanonicalRequest
    );
    let backend_calls = AtomicU64::new(0);

    let mut missing = canonical.clone();
    missing.remove(0);
    let cases = [
        (
            missing,
            GovernanceDagRequestAuthenticationErrorV1::MissingHeader,
        ),
        (
            {
                let mut fields = canonical.clone();
                fields.push(canonical[0].clone());
                fields
            },
            GovernanceDagRequestAuthenticationErrorV1::DuplicateHeader,
        ),
        (
            {
                let mut fields = canonical.clone();
                fields.push(("x-sorafs-governance-auth-key".to_owned(), vec![b'a'; 64]));
                fields
            },
            GovernanceDagRequestAuthenticationErrorV1::UnknownHeader,
        ),
        (
            {
                let mut fields = canonical.clone();
                fields.push((
                    "x-sorafs-governance-auth-extension".to_owned(),
                    b"1".to_vec(),
                ));
                fields
            },
            GovernanceDagRequestAuthenticationErrorV1::UnknownHeader,
        ),
        (
            {
                let mut fields = canonical.clone();
                fields.push(("X-Sorafs-Governance-Auth-Version".to_owned(), b"1".to_vec()));
                fields
            },
            GovernanceDagRequestAuthenticationErrorV1::NoncanonicalHeader,
        ),
    ];
    for (fields, expected) in cases {
        let error = verify_request_before_test_backend(
            &request,
            &fields,
            b"",
            GovernanceDagAuthenticationScope::Ipfs,
            &policy,
            now,
            &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
            &backend_calls,
        )
        .expect_err("noncanonical header map must stop before backend dispatch");
        assert_eq!(error, expected);
    }

    for (index, value) in [
        (0, b"01".to_vec()),
        (1, b"IPFS".to_vec()),
        (2, b"01".to_vec()),
        (4, "AA".repeat(32).into_bytes()),
        (5, b"00".to_vec()),
    ] {
        let mut fields = canonical.clone();
        fields[index].1 = value;
        let error = verify_request_before_test_backend(
            &request,
            &fields,
            b"",
            GovernanceDagAuthenticationScope::Ipfs,
            &policy,
            now,
            &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
            &backend_calls,
        )
        .expect_err("noncanonical header value must stop before backend dispatch");
        assert_eq!(
            error,
            GovernanceDagRequestAuthenticationErrorV1::NoncanonicalHeader
        );
    }
    assert_eq!(
        backend_calls.load(AtomicOrdering::SeqCst),
        0,
        "no header-mapping failure may reach the backend"
    );
}

#[test]
fn inbound_request_auth_binds_every_request_part_before_backend_dispatch() {
    let now = 1_700_000_000;
    let request = canonical_test_request(
        GovernanceDagAuthenticationScope::SignedHead,
        "PUT",
        "https://example.invalid/governance/head?revision=7",
        &[
            ("accept-encoding", "identity"),
            ("content-type", "application/vnd.iroha.norito"),
            ("if-match", "\"v7\""),
        ],
        b"head-v7",
    );
    let envelope = signed_test_request_auth_envelope(
        TEST_HEAD_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x61; 32],
    );
    let headers = request_auth_header_fields(&envelope);
    let policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_HEAD_AUTH_HANDLE),
        30,
        5,
    )
    .expect("valid signed-head receiver policy");
    let tampered = [
        canonical_test_request(
            GovernanceDagAuthenticationScope::Ipfs,
            "PUT",
            "https://example.invalid/governance/head?revision=7",
            &[
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
                ("if-match", "\"v7\""),
            ],
            b"head-v7",
        ),
        canonical_test_request(
            GovernanceDagAuthenticationScope::SignedHead,
            "POST",
            "https://example.invalid/governance/head?revision=7",
            &[
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
                ("if-match", "\"v7\""),
            ],
            b"head-v7",
        ),
        canonical_test_request(
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head?revision=8",
            &[
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
                ("if-match", "\"v7\""),
            ],
            b"head-v7",
        ),
        canonical_test_request(
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head?revision=7",
            &[
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
                ("if-match", "\"v6\""),
            ],
            b"head-v7",
        ),
        canonical_test_request(
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head?revision=7",
            &[
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
            ],
            b"head-v7",
        ),
        canonical_test_request(
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head?revision=7",
            &[
                ("accept-encoding", "identity"),
                ("content-type", "application/vnd.iroha.norito"),
                ("if-match", "\"v7\""),
            ],
            b"HEAD-v7",
        ),
        GovernanceDagCanonicalRequestV1::try_new(
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head?revision=7",
            request.selected_headers().to_vec(),
            request.body_length().saturating_add(1),
            request.body_blake3(),
            1024 * 1024,
        )
        .expect("canonical body-length tamper descriptor"),
    ];
    let backend_calls = AtomicU64::new(0);
    for (index, tampered_request) in tampered.iter().enumerate() {
        let body = if index == 5 {
            b"HEAD-v7".as_slice()
        } else {
            b"head-v7".as_slice()
        };
        let error = verify_request_before_test_backend(
            tampered_request,
            &headers,
            body,
            GovernanceDagAuthenticationScope::SignedHead,
            &policy,
            now,
            &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
            &backend_calls,
        )
        .expect_err("tampered request must stop before backend dispatch");
        assert_eq!(
            error,
            GovernanceDagRequestAuthenticationErrorV1::RequestMismatch
        );
    }
    let error = verify_request_before_test_backend(
        &request,
        &headers,
        b"head-v7",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
        &backend_calls,
    )
    .expect_err("wrong receiver scope must stop before backend dispatch");
    assert_eq!(
        error,
        GovernanceDagRequestAuthenticationErrorV1::RequestMismatch
    );
    let wrong_key_policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_IPFS_AUTH_HANDLE),
        30,
        5,
    )
    .expect("alternate valid receiver key");
    let error = verify_request_before_test_backend(
        &request,
        &headers,
        b"head-v7",
        GovernanceDagAuthenticationScope::SignedHead,
        &wrong_key_policy,
        now,
        &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
        &backend_calls,
    )
    .expect_err("wrong pinned key must stop before backend dispatch");
    assert_eq!(
        error,
        GovernanceDagRequestAuthenticationErrorV1::RequestMismatch
    );
    assert_eq!(
        backend_calls.load(AtomicOrdering::SeqCst),
        0,
        "no binding failure may reach the backend"
    );
}

#[test]
fn inbound_request_auth_rejects_time_nonce_signature_and_replay_failures() {
    let now = 1_700_000_000;
    let request = canonical_test_request(
        GovernanceDagAuthenticationScope::Ipfs,
        "GET",
        "https://example.invalid/api/v0/cat?arg=cid",
        &[("accept-encoding", "identity")],
        b"",
    );
    let policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_IPFS_AUTH_HANDLE),
        30,
        5,
    )
    .expect("valid IPFS receiver policy");
    let backend_calls = AtomicU64::new(0);
    for (issued_at, expires_at, nonce) in [
        (now - 20, now - 1, [0x71; 32]),
        (now + 6, now + 16, [0x72; 32]),
        (now, now + 31, [0x73; 32]),
    ] {
        let envelope = signed_test_request_auth_envelope(
            TEST_IPFS_AUTH_HANDLE,
            &request,
            issued_at,
            expires_at,
            nonce,
        );
        let error = verify_request_before_test_backend(
            &request,
            &request_auth_header_fields(&envelope),
            b"",
            GovernanceDagAuthenticationScope::Ipfs,
            &policy,
            now,
            &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
            &backend_calls,
        )
        .expect_err("invalid timing must stop before backend dispatch");
        assert_eq!(
            error,
            GovernanceDagRequestAuthenticationErrorV1::InvalidTiming
        );
    }

    let valid = signed_test_request_auth_envelope(
        TEST_IPFS_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x74; 32],
    );
    let mut zero_nonce_headers = request_auth_header_fields(&valid);
    zero_nonce_headers[4].1 = "00".repeat(32).into_bytes();
    let error = verify_request_before_test_backend(
        &request,
        &zero_nonce_headers,
        b"",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
        &backend_calls,
    )
    .expect_err("zero nonce must stop before backend dispatch");
    assert_eq!(
        error,
        GovernanceDagRequestAuthenticationErrorV1::MalformedEnvelope
    );

    let mut bad_signature_headers = request_auth_header_fields(&valid);
    let mut invalid_signature = valid.signature();
    invalid_signature[32..].fill(0);
    bad_signature_headers[7].1 = hex::encode(invalid_signature).into_bytes();
    let error = verify_request_before_test_backend(
        &request,
        &bad_signature_headers,
        b"",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut GovernanceDagRequestAuthenticationReplayCacheV1::new(),
        &backend_calls,
    )
    .expect_err("invalid signature must stop before backend dispatch");
    assert_eq!(
        error,
        GovernanceDagRequestAuthenticationErrorV1::SignatureVerification
    );
    assert_eq!(backend_calls.load(AtomicOrdering::SeqCst), 0);

    let headers = request_auth_header_fields(&valid);
    let mut replay_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
    verify_request_before_test_backend(
        &request,
        &headers,
        b"",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut replay_cache,
        &backend_calls,
    )
    .expect("first nonce use reaches backend");
    let error = verify_request_before_test_backend(
        &request,
        &headers,
        b"",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut replay_cache,
        &backend_calls,
    )
    .expect_err("replayed nonce must stop before backend dispatch");
    assert_eq!(error, GovernanceDagRequestAuthenticationErrorV1::Replay);
    assert_eq!(
        backend_calls.load(AtomicOrdering::SeqCst),
        1,
        "replay rejection must not invoke the backend again"
    );

    let second = signed_test_request_auth_envelope(
        TEST_IPFS_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x75; 32],
    );
    let mut bounded_cache = GovernanceDagRequestAuthenticationReplayCacheV1::try_with_capacity(1)
        .expect("one-entry replay cache");
    let capacity_backend_calls = AtomicU64::new(0);
    verify_request_before_test_backend(
        &request,
        &headers,
        b"",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut bounded_cache,
        &capacity_backend_calls,
    )
    .expect("first live nonce fits bounded cache");
    let error = verify_request_before_test_backend(
        &request,
        &request_auth_header_fields(&second),
        b"",
        GovernanceDagAuthenticationScope::Ipfs,
        &policy,
        now,
        &mut bounded_cache,
        &capacity_backend_calls,
    )
    .expect_err("full live replay cache must fail closed");
    assert_eq!(
        error,
        GovernanceDagRequestAuthenticationErrorV1::ReplayCacheFull
    );
    assert_eq!(capacity_backend_calls.load(AtomicOrdering::SeqCst), 1);
}

#[test]
fn inbound_receiver_rejects_framing_before_replay_consumption_or_dispatch() {
    let now = 1_700_000_000;
    let body = b"canonical-head";
    let request = canonical_test_request(
        GovernanceDagAuthenticationScope::SignedHead,
        "PUT",
        "https://example.invalid/governance/head",
        &[
            ("accept-encoding", "identity"),
            ("content-type", "application/vnd.iroha.norito"),
            ("if-match", "\"v7\""),
        ],
        body,
    );
    let envelope = signed_test_request_auth_envelope(
        TEST_HEAD_AUTH_HANDLE,
        &request,
        now,
        now + 15,
        [0x76; 32],
    );
    let mut ambiguous_headers = request_auth_header_fields(&envelope);
    ambiguous_headers.push(("transfer-encoding".to_owned(), b"chunked".to_vec()));
    let policy = GovernanceDagRequestAuthenticationPolicyV1::try_new(
        test_request_auth_public_key(TEST_HEAD_AUTH_HANDLE),
        30,
        5,
    )
    .expect("valid signed-head receiver policy");
    let mut replay_cache = GovernanceDagRequestAuthenticationReplayCacheV1::new();
    let backend_calls = AtomicU64::new(0);
    let error = verify_request_before_test_backend(
        &request,
        &ambiguous_headers,
        body,
        GovernanceDagAuthenticationScope::SignedHead,
        &policy,
        now,
        &mut replay_cache,
        &backend_calls,
    )
    .expect_err("ambiguous framing must stop before verification and dispatch");
    assert_eq!(
        error,
        GovernanceDagRequestAuthenticationErrorV1::InvalidFraming
    );
    assert_eq!(backend_calls.load(AtomicOrdering::SeqCst), 0);

    verify_request_before_test_backend(
        &request,
        &request_auth_header_fields(&envelope),
        body,
        GovernanceDagAuthenticationScope::SignedHead,
        &policy,
        now,
        &mut replay_cache,
        &backend_calls,
    )
    .expect("same nonce remains usable after pre-verification framing rejection");
    assert_eq!(backend_calls.load(AtomicOrdering::SeqCst), 1);
}

#[test]
fn canonical_request_hard_cut_rejects_credentials_aliases_and_bounds() {
    assert!(
        GovernanceDagCanonicalRequestHeaderV1::try_new("authorization", "Bearer must-not-escape")
            .is_err()
    );
    assert!(GovernanceDagCanonicalRequestHeaderV1::try_new("cookie", "session=secret").is_err());
    assert!(GovernanceDagCanonicalRequestHeaderV1::try_new("content-type", " value").is_err());
    let duplicate = vec![
        GovernanceDagCanonicalRequestHeaderV1::try_new("accept-encoding", "identity")
            .expect("first header"),
        GovernanceDagCanonicalRequestHeaderV1::try_new("accept-encoding", "identity")
            .expect("duplicate header"),
    ];
    assert!(
        GovernanceDagCanonicalRequestV1::try_new(
            GovernanceDagAuthenticationScope::Ipfs,
            "POST",
            "https://example.invalid/api/v0/cat?arg=cid",
            duplicate,
            0,
            blake3_array(b""),
            1024,
        )
        .is_err()
    );
    assert!(
        GovernanceDagCanonicalRequestV1::try_new(
            GovernanceDagAuthenticationScope::Ipfs,
            "GET",
            "https://example.invalid/",
            Vec::new(),
            0,
            [0x55; 32],
            1024,
        )
        .is_err()
    );
    assert!(
        GovernanceDagCanonicalRequestV1::try_new(
            GovernanceDagAuthenticationScope::Ipfs,
            "PATCH",
            "https://example.invalid/",
            Vec::new(),
            0,
            blake3_array(b""),
            1024,
        )
        .is_err()
    );
    assert!(
        GovernanceDagCanonicalRequestV1::try_new(
            GovernanceDagAuthenticationScope::Ipfs,
            "POST",
            "https://example.invalid/",
            Vec::new(),
            1025,
            blake3_array(&[0; 1025]),
            1024,
        )
        .is_err()
    );
    for noncanonical_url in [
        "/api/v0/cat?arg=cid",
        "https://user@example.invalid/api/v0/cat?arg=cid",
        "https://example.invalid/api/v0/cat?z=1&a=2",
        "https://example.invalid/api/v0/cat?arg=%2f",
        "https://example.invalid/api/%41",
        "https://example.invalid/api/v0/cat?arg=cid#fragment",
    ] {
        assert!(
            GovernanceDagCanonicalRequestV1::try_new(
                GovernanceDagAuthenticationScope::Ipfs,
                "GET",
                noncanonical_url,
                Vec::new(),
                0,
                blake3_array(b""),
                1024,
            )
            .is_err(),
            "{noncanonical_url} must fail the canonical URL hard cut"
        );
    }
    assert!(
        GovernanceDagRequestAuthenticationEnvelopeV1::try_new(
            &canonical_test_request(
                GovernanceDagAuthenticationScope::Ipfs,
                "GET",
                "https://example.invalid/",
                &[],
                b"",
            ),
            0,
            1,
            [0; 32],
            [0; 32],
            [0; 64],
        )
        .is_err()
    );

    let client = Client::builder().no_proxy().build().expect("test client");
    let credential_request = client
        .get("https://example.invalid/")
        .header(header::AUTHORIZATION, "Bearer must-not-escape")
        .build()
        .expect("build credential-bearing request");
    assert!(
        canonical_outbound_request_descriptor(
            &credential_request,
            GovernanceDagAuthenticationScope::Ipfs,
            1024,
        )
        .is_err()
    );
    let unsorted_query = client
        .get("https://example.invalid/?z=1&a=2")
        .build()
        .expect("build noncanonical query request");
    assert!(
        canonical_outbound_request_descriptor(
            &unsorted_query,
            GovernanceDagAuthenticationScope::Ipfs,
            1024,
        )
        .is_err()
    );
}

#[test]
fn outbound_descriptor_binds_only_selected_public_headers() {
    let body = b"canonical-body";
    let baseline_headers = [
        ("accept-encoding", b"identity".as_slice()),
        ("content-type", b"application/vnd.iroha.norito".as_slice()),
    ];
    let baseline = canonicalize_governance_dag_outbound_http_request_v1(
        GovernanceDagAuthenticationScope::SignedHead,
        "PUT",
        "https://example.invalid/governance/head",
        baseline_headers,
        body,
        1024,
    )
    .expect("canonical baseline descriptor");
    let with_ordinary_headers = [
        ("accept-encoding", b"identity".as_slice()),
        ("content-type", b"application/vnd.iroha.norito".as_slice()),
        ("content-length", b"14".as_slice()),
        ("cache-control", b"no-cache".as_slice()),
        ("x-request-id", b"request-7".as_slice()),
    ];
    let with_ordinary = canonicalize_governance_dag_outbound_http_request_v1(
        GovernanceDagAuthenticationScope::SignedHead,
        "PUT",
        "https://example.invalid/governance/head",
        with_ordinary_headers,
        body,
        1024,
    )
    .expect("ordinary public headers are safely excluded");
    assert_eq!(with_ordinary, baseline);

    let changed_selected = canonicalize_governance_dag_outbound_http_request_v1(
        GovernanceDagAuthenticationScope::SignedHead,
        "PUT",
        "https://example.invalid/governance/head",
        [
            ("accept-encoding", b"gzip".as_slice()),
            ("content-type", b"application/vnd.iroha.norito".as_slice()),
            ("content-length", b"14".as_slice()),
            ("cache-control", b"no-cache".as_slice()),
            ("x-request-id", b"request-7".as_slice()),
        ],
        body,
        1024,
    )
    .expect("alternate selected public header remains canonical");
    assert_ne!(
        changed_selected.request_digest(),
        baseline.request_digest(),
        "a selected public header must change the signed request digest"
    );
}

#[test]
fn outbound_descriptor_rejects_credentials_auth_prefixes_and_ambiguous_framing() {
    for forbidden_name in [
        "authorization",
        "Proxy-Authorization",
        "cookie",
        "x-api-key",
        "x-auth-token",
        "x-sorafs-governance-auth-version",
        "X-Sorafs-Governance-Auth-Extension",
    ] {
        let error = canonicalize_governance_dag_outbound_http_request_v1(
            GovernanceDagAuthenticationScope::Ipfs,
            "GET",
            "https://example.invalid/api/v0/cat?arg=cid",
            [(forbidden_name, b"must-not-pass".as_slice())],
            b"",
            1024,
        )
        .expect_err("credential and authentication-prefix headers must fail closed");
        assert_eq!(
            error,
            GovernanceDagRequestAuthenticationErrorV1::ForbiddenHeader,
            "unexpected rejection for {forbidden_name}"
        );
    }

    let framing_cases = [
        vec![("content-length", b"13".as_slice())],
        vec![("content-length", b"014".as_slice())],
        vec![
            ("content-length", b"14".as_slice()),
            ("content-length", b"14".as_slice()),
        ],
        vec![("content-length", b"14, 14".as_slice())],
        vec![("Content-Length", b"14".as_slice())],
        vec![("transfer-encoding", b"chunked".as_slice())],
        vec![("Transfer-Encoding", b"identity".as_slice())],
    ];
    for headers in framing_cases {
        let error = canonicalize_governance_dag_outbound_http_request_v1(
            GovernanceDagAuthenticationScope::SignedHead,
            "PUT",
            "https://example.invalid/governance/head",
            headers,
            b"canonical-body",
            1024,
        )
        .expect_err("ambiguous HTTP framing must fail closed");
        assert_eq!(
            error,
            GovernanceDagRequestAuthenticationErrorV1::InvalidFraming
        );
    }
}

#[test]
fn public_auth_headers_preserve_final_body_and_conditional_headers() {
    let client = Client::builder().no_proxy().build().expect("test client");
    let mut request = client
        .put("https://example.invalid/governance/head")
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONTENT_TYPE, "application/vnd.iroha.norito")
        .header(header::IF_MATCH, "\"v7\"")
        .body(b"canonical-head".to_vec())
        .build()
        .expect("build final signed-head PUT");
    let descriptor = canonical_outbound_request_descriptor(
        &request,
        GovernanceDagAuthenticationScope::SignedHead,
        1024,
    )
    .expect("canonical final signed-head descriptor");
    let now = current_unix_timestamp_seconds();
    let envelope = signed_test_request_auth_envelope(
        TEST_HEAD_AUTH_HANDLE,
        &descriptor,
        now,
        now + 15,
        [0x44; 32],
    );
    attach_request_authentication_headers(&mut request, &envelope)
        .expect("attach fixed public authentication headers");
    assert_eq!(
        request
            .body()
            .and_then(reqwest::Body::as_bytes)
            .expect("byte body"),
        b"canonical-head"
    );
    assert_eq!(
        request.headers().get(header::IF_MATCH),
        Some(&HeaderValue::from_static("\"v7\""))
    );
    assert!(request.headers().get(header::AUTHORIZATION).is_none());
    assert!(request.headers().get(header::COOKIE).is_none());
    for name in GOVERNANCE_DAG_REQUEST_AUTH_HEADER_NAMES_V1 {
        assert!(
            request.headers().contains_key(name),
            "missing fixed public request-auth header {name}"
        );
    }
}

#[tokio::test]
async fn authenticated_execute_discards_response_after_qualification_drift() {
    let provider = Arc::new(TestAuthenticator::new(
        TEST_IPFS_AUTH_HANDLE,
        "in-flight-secret-token",
    ));
    let authenticator = OpaqueAuthenticator::try_new(
        TEST_IPFS_AUTH_HANDLE,
        TEST_AUTH_QUALIFICATION,
        test_request_auth_policy(provider.public_key()),
        provider.clone(),
        GovernanceDagAuthenticationScope::Ipfs,
        test_replay_store(),
        "IPFS authenticator",
    )
    .expect("bind stable runtime authenticator");
    let router = Router::new()
        .route("/drift", get(mock_authenticator_drift))
        .with_state(provider);
    let (endpoint, task) = spawn_router_with_authenticator(
        router,
        "/drift",
        GovernanceDagAuthenticationScope::Ipfs,
        authenticator,
    )
    .await;
    let request = endpoint
        .request(Method::GET, endpoint.url.clone())
        .expect("construct drift request");
    let error = endpoint
        .execute(request, "drift request failed")
        .await
        .expect_err("post-execute policy drift must discard the response");
    assert!(error.to_string().contains("policy changed"));
    assert!(!error.to_string().contains("in-flight-secret-token"));
    task.abort();
}

fn runtime_boundary_view_with_state_dir(root: &Path) -> (SorafsGovernanceDagServiceView, PathBuf) {
    let view = runtime_boundary_view(root);
    let state_dir = view
        .service
        .state_dir
        .clone()
        .expect("test state directory");
    (view, state_dir)
}

#[tokio::test]
async fn runtime_registry_injection_reaches_startup_with_exact_bindings() {
    let root = secure_temp_dir();
    let (view, state_dir) = runtime_boundary_view_with_state_dir(root.path());
    let request_auth_max_body_bytes = view.service.max_request_bytes.0;
    let registry = Arc::new(TestRuntimeProviderRegistry::returning(
        test_runtime_providers(Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE))),
    ));
    let providers = resolve_runtime_registry_providers(&view, Some(registry.clone()))
        .expect("registry resolves the configured providers");
    let _service = Service::from_view(view, providers)
        .await
        .expect("registry providers reach qualified service startup");

    let observed = registry
        .observed_bindings
        .lock()
        .expect("lock observed registry bindings")
        .clone()
        .expect("registry was called");
    assert_eq!(observed.ipfs_authenticator_handle(), TEST_IPFS_AUTH_HANDLE);
    assert_eq!(
        observed.ipfs_authenticator_qualification(),
        TEST_AUTH_QUALIFICATION
    );
    assert_eq!(
        observed.head_authenticator_handle(),
        Some(TEST_HEAD_AUTH_HANDLE)
    );
    assert_eq!(
        observed.head_authenticator_qualification(),
        Some(TEST_AUTH_QUALIFICATION)
    );
    assert_eq!(
        observed.request_auth_max_body_bytes(),
        request_auth_max_body_bytes
    );
    assert_eq!(
        observed.checkpoint_store_handle(),
        TEST_CHECKPOINT_STORE_HANDLE
    );
    assert_eq!(
        observed.checkpoint_store_qualification(),
        TEST_STORE_QUALIFICATION
    );
    assert!(state_dir.exists());
}

#[test]
fn embedding_launcher_preflight_qualifies_adapters_without_opening_state() {
    let root = secure_temp_dir();
    let (view, state_dir) = runtime_boundary_view_with_state_dir(root.path());
    validate_governance_dag_service_runtime_providers(
        &view,
        &test_runtime_providers(Arc::new(TestSealedStore::new(TEST_CHECKPOINT_STORE_HANDLE))),
    )
    .expect("qualify the exact deployment adapter set");
    assert!(
        !state_dir.exists(),
        "provider-only launcher preflight must not open mutable state"
    );

    let error = validate_governance_dag_service_runtime_providers(
        &view,
        &GovernanceDagServiceRuntimeProviders::default(),
    )
    .expect_err("missing providers must fail launcher preflight");
    assert!(error.to_string().contains("no runtime provider"));
    assert!(!state_dir.exists());

    let error = validate_governance_dag_service_runtime_providers(
        &view,
        &test_runtime_providers(Arc::new(TestSealedStore::new(
            "kms:governance/checkpoint:test",
        ))),
    )
    .expect_err("test-marked provider must fail launcher preflight");
    assert!(error.to_string().contains("test-marked"));
    assert!(!state_dir.exists());
}

#[tokio::test]
async fn prepare_reconciles_initial_state_without_publication() {
    let root = secure_temp_dir();
    let mut view = runtime_boundary_view(root.path());
    let mut source = signed_source(1, 0x6d, current_unix_timestamp_seconds().saturating_sub(1));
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

    let runner = prepare_governance_dag_service_from_view(
        view.clone(),
        test_runtime_providers(checkpoint_provider.clone()),
    )
    .await
    .expect("empty authenticated state may prepare for an allowed bootstrap");
    assert!(runner.service.checkpoint.is_none());
    assert!(runner.service.intent.is_none());
    assert_eq!(head_state.0.lock().await.put_count, 0);
    drop(runner);

    let checkpoint = checkpoint_from_source(&source);
    save_checkpoint(
        &test_checkpoint_store(checkpoint_provider.clone()),
        None,
        &checkpoint,
    )
    .expect("seed authenticated checkpoint");
    let error =
        prepare_governance_dag_service_from_view(view, test_runtime_providers(checkpoint_provider))
            .await
            .err()
            .expect("a missing public head cannot satisfy an existing checkpoint");
    assert!(error.to_string().contains("public head disappeared"));
    assert_eq!(
        head_state.0.lock().await.put_count,
        0,
        "prepare must not repair or publish the public head"
    );
    task.abort();
}
