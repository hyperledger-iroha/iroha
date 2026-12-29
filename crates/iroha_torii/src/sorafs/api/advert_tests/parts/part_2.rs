#[tokio::test]
async fn governance_dag_runtime_index_head_and_lookups_read_local_index() {
    let (app, _temp_dir, digest_hex, block_cid_hex, node_cid_hex) =
        sorafs_app_state_with_governance_runtime_index();

    let (value, _) =
        governance_cached_json(&app, CachedRoute::Runtime, "collect runtime body").await;
    assert_schema(&value, "sorafs.governance_dag.runtime_index.v1");
    assert_eq!(value.get("block_count").json_u64(), Some(2));
    assert_eq!(value.get("indexed_block_count").json_u64(), Some(2));
    assert_json_path_u64(&value, &["payload_kind_counts", "deal_settlement"], 1);
    assert_value_u64(&value, "last_published_at", 1_800_000_701);

    let response =
        handle_get_sorafs_governance_dag_runtime_head(State(app.clone()), HeaderMap::new()).await;
    let value = ok_json(response, "collect runtime head body").await;
    assert_schema(&value, "sorafs.governance_dag.runtime_head.v1");
    assert_json_path_str(
        &value,
        &["latest_block", "payload_kind"],
        "reputation_snapshot",
    );

    let response = handle_get_sorafs_governance_dag_runtime_block(
        State(app.clone()),
        HeaderMap::new(),
        Path(format!("hex:{block_cid_hex}")),
    )
    .await;
    let value = ok_json(response, "collect runtime block body").await;
    assert_schema(&value, "sorafs.governance_dag.runtime.block.lookup.v1");
    assert_json_path_str(&value, &["block", "block_cid_hex"], block_cid_hex.as_str());

    let response = handle_get_sorafs_governance_dag_runtime_node(
        State(app.clone()),
        HeaderMap::new(),
        Path(node_cid_hex.clone()),
    )
    .await;
    let value = ok_json(response, "collect runtime node body").await;
    assert_schema(&value, "sorafs.governance_dag.runtime.node.lookup.v1");
    assert_json_path_str(&value, &["block", "node_cid_hex"], node_cid_hex.as_str());

    let response = handle_get_sorafs_governance_dag_runtime_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path(digest_hex.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect runtime digest body").await;
    assert_schema(&value, "sorafs.governance_dag.runtime.digest.lookup.v1");
    assert_eq!(value.get("count").json_u64(), Some(1));
    assert_json_first_path_str(&value, &["blocks", "payload_kind"], "deal_settlement");

    let response = handle_get_sorafs_governance_dag_runtime_kind(
        State(app.clone()),
        HeaderMap::new(),
        Path("deal_settlement".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "collect runtime kind body").await;
    assert_schema(&value, "sorafs.governance_dag.runtime.kind.lookup.v1");
    assert_json_first_path_str(&value, &["blocks", "encoded_blake3"], digest_hex.as_str());
}

#[tokio::test]
async fn governance_dag_runtime_rejects_bad_missing_and_malformed_lookups() {
    let (app, temp_dir, _digest_hex, _block_cid_hex, _node_cid_hex) =
        sorafs_app_state_with_governance_runtime_index();

    let response = handle_get_sorafs_governance_dag_runtime_digest(
        State(app.clone()),
        HeaderMap::new(),
        Path("abcd".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_runtime_kind(
        State(app.clone()),
        HeaderMap::new(),
        Path("bad kind".to_string()),
        axum::extract::RawQuery(None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = handle_get_sorafs_governance_dag_runtime_block(
        State(app.clone()),
        HeaderMap::new(),
        Path("ff".repeat(32)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let governance_dir = temp_dir.path().join("governance");
    fs::write(
        governance_dir.join(GOVERNANCE_DAG_RUNTIME_INDEX_FILE),
        br#"{"schema":"sorafs.governance_dag.wrong","blocks":[]}"#,
    )
    .expect("write malformed runtime index");
    let response = handle_get_sorafs_governance_dag_runtime(State(app), HeaderMap::new()).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

fn sorafs_app_state_with_reputation_storage() -> (SharedAppState, TempDir) {
    let request_keypair = reputation_request_keypair();
    let request_account = AccountId::new(request_keypair.public_key().clone());
    let request_account = Account::new(request_account.clone()).build(&request_account);
    let mut app = mk_app_state_for_tests_with_world(World::with([], [request_account], []));
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_root = temp_dir
        .path()
        .canonicalize()
        .expect("canonicalize reputation temp dir");
    let policy_path = temp_root.join("reputation-trust-policy.to");
    std::fs::write(
        &policy_path,
        reputation_trust_policy_fixture()
            .canonical_bytes()
            .expect("encode reputation trust policy"),
    )
    .expect("write reputation trust policy");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        std::fs::set_permissions(&policy_path, std::fs::Permissions::from_mode(0o600))
            .expect("secure reputation trust policy permissions");
    }
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_root.join("storage"))
        .reputation_trust_policy_path(Some(policy_path))
        .build();
    let node = sorafs_node::NodeHandle::new(cfg);
    install_test_node(&mut app, node);
    (app, temp_dir)
}

fn reputation_request_keypair() -> KeyPair {
    KeyPair::try_from_seed(vec![0x52; 32], Algorithm::Ed25519)
        .expect("derive reputation request authentication key")
}

fn reputation_signed_get_headers(uri: &Uri, body: &[u8]) -> HeaderMap {
    let keypair = reputation_request_keypair();
    let account = AccountId::new(keypair.public_key().clone());
    signed_app_headers(&account, &keypair, &Method::GET, uri, body)
}

fn reputation_auth_test_guard() -> impl Drop {
    crate::tests_runtime_handlers::app_auth_test_guard(
        crate::app_auth::CanonicalRequestAuthConfig::default(),
    )
}

fn assert_reputation_terminal_response(response: &Response, expected_status: StatusCode) {
    assert_eq!(response.status(), expected_status);
    assert_header_name(
        response.headers(),
        CACHE_CONTROL,
        REPUTATION_STREAM_CACHE_CONTROL,
    );
    assert_header_name(response.headers(), VARY, REPUTATION_CACHE_VARY);
}

async fn assert_reputation_json_terminal_response(
    response: Response,
    expected_status: StatusCode,
    expected_message: &str,
) {
    assert_reputation_terminal_response(&response, expected_status);
    assert_header_name(response.headers(), header::CONTENT_TYPE, "application/json");
    let value = response_json(response, "collect reputation terminal JSON body").await;
    let object = value
        .as_object()
        .expect("reputation terminal response must be a JSON object");
    assert_eq!(object.len(), 1);
    assert_eq!(object.get("error").json_str(), Some(expected_message));
}

fn reputation_framework_test_router(state: SharedAppState, body_limit: usize) -> Router {
    Router::new()
        .route(
            REPUTATION_LATEST_PATH_V1,
            get(handle_get_sorafs_reputation_latest)
                .layer(DefaultBodyLimit::max(body_limit))
                .layer(axum::middleware::from_fn(harden_reputation_route_responses)),
        )
        .route(
            REPUTATION_EVENTS_WEBSOCKET_PATH_V1,
            get(handle_get_sorafs_reputation_events_ws)
                .layer(DefaultBodyLimit::max(body_limit))
                .layer(axum::middleware::from_fn(harden_reputation_route_responses)),
        )
        .route(
            REPUTATION_EVENTS_STREAM_PATH_V1,
            get(handle_get_sorafs_reputation_events_stream)
                .layer(DefaultBodyLimit::max(body_limit))
                .layer(axum::middleware::from_fn(harden_reputation_route_responses)),
        )
        .with_state(state)
}

#[derive(Debug)]
struct StaticReputationCommittedReaderV1 {
    projection: ReputationCommittedReadProjectionV1,
    retained_snapshots: Vec<ReputationSnapshotV1>,
}

impl ReputationCommittedReadApiV1 for StaticReputationCommittedReaderV1 {
    fn committed_read_projection(
        &self,
    ) -> Result<ReputationCommittedReadProjectionV1, ReputationRuntimeError> {
        Ok(self.projection.clone())
    }

    fn committed_snapshot_by_id(
        &self,
        snapshot_id: [u8; 16],
    ) -> Result<Option<ReputationSnapshotV1>, ReputationRuntimeError> {
        Ok(self
            .retained_snapshots
            .iter()
            .find(|snapshot| snapshot.snapshot_id == snapshot_id)
            .cloned())
    }
}

#[derive(Debug)]
struct FailingReputationCommittedReaderV1;

impl ReputationCommittedReadApiV1 for FailingReputationCommittedReaderV1 {
    fn committed_read_projection(
        &self,
    ) -> Result<ReputationCommittedReadProjectionV1, ReputationRuntimeError> {
        Err(ReputationRuntimeError::InvalidRuntimePolicy)
    }
}

fn attach_reputation_committed_projection(
    app: &mut SharedAppState,
    projection: ReputationCommittedReadProjectionV1,
) {
    let retained_snapshots = projection
        .latest
        .iter()
        .map(|committed| committed.signed_result.snapshot.clone())
        .collect();
    attach_reputation_committed_history(app, projection, retained_snapshots);
}

fn attach_reputation_committed_history(
    app: &mut SharedAppState,
    projection: ReputationCommittedReadProjectionV1,
    retained_snapshots: Vec<ReputationSnapshotV1>,
) {
    Arc::get_mut(app)
        .expect("unique app state")
        .sorafs_reputation_committed_reader = Some(Arc::new(StaticReputationCommittedReaderV1 {
        projection,
        retained_snapshots,
    }));
}

fn committed_reputation_projection_fixture(
    envelope: SignedReputationSnapshotV1,
) -> ReputationCommittedReadProjectionV1 {
    let sequence = 1;
    let material_digest = [0x61; 32];
    let signed_result_digest = [0x62; 32];
    let event = ReputationSnapshotEventV1::from_snapshot(sequence, &envelope.snapshot)
        .expect("build committed reputation event");
    ReputationCommittedReadProjectionV1 {
        version: REPUTATION_COMMITTED_READ_PROJECTION_VERSION_V1,
        publication_policy_digest: [0x63; 32],
        latest: Some(ReputationCommittedSnapshotV1 {
            sequence,
            material_digest,
            signed_result_digest,
            signed_result: envelope,
            governance_acknowledgement: ReputationGovernanceDagAcknowledgementV1 {
                version: REPUTATION_GOVERNANCE_DAG_ACKNOWLEDGEMENT_VERSION_V1,
                sequence,
                material_digest,
                signed_result_digest,
                dag_block_sequence: 1,
                dag_block_cid: [0x64; 32],
                dag_node_cid: [0x65; 32],
                published_at_unix: 1_900_000_000,
                publisher_key_digest: [0x66; 32],
            },
        }),
        events: vec![event],
    }
}

fn reputation_signing_key() -> SigningKey {
    SigningKey::from_bytes(&[0x51; 32])
}

fn reputation_trust_policy_fixture() -> ReputationSnapshotTrustPolicyV1 {
    ReputationSnapshotTrustPolicyV1 {
        version: REPUTATION_SNAPSHOT_TRUST_POLICY_VERSION_V1,
        policy_id: [0xA5; 32],
        valid_from_unix: 1_700_000_000,
        valid_until_unix: 2_000_000_000,
        max_snapshot_age_secs: 600,
        max_future_skew_secs: 30,
        min_signatures: 1,
        signers: vec![ReputationTrustedSignerV1 {
            version: REPUTATION_TRUSTED_SIGNER_VERSION_V1,
            signer_id: "council-1".to_owned(),
            public_key: reputation_signing_key().verifying_key().to_bytes(),
        }],
        revoked_signer_ids: Vec::new(),
    }
}

fn reputation_snapshot_fixture() -> SignedReputationSnapshotV1 {
    let generated_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_secs();
    reputation_snapshot_fixture_with_identity([0xAB; 16], None, generated_at_unix)
}

fn reputation_snapshot_fixture_with_identity(
    snapshot_id: [u8; 16],
    previous_snapshot_id: Option<[u8; 16]>,
    generated_at_unix: u64,
) -> SignedReputationSnapshotV1 {
    let metrics_a = ReputationProviderMetricsV1 {
        version: REPUTATION_PROVIDER_METRICS_VERSION_V1,
        por_success_bps: 9_800,
        pdp_success_bps: 9_700,
        potr_success_bps: 9_600,
        latency_health_bps: 9_000,
        dispute_rate_bps: 100,
        token_violation_rate_bps: 50,
        repair_breach_rate_bps: 0,
    };
    let metrics_b = ReputationProviderMetricsV1 {
        version: REPUTATION_PROVIDER_METRICS_VERSION_V1,
        por_success_bps: 8_200,
        pdp_success_bps: 8_500,
        potr_success_bps: 8_300,
        latency_health_bps: 7_700,
        dispute_rate_bps: 350,
        token_violation_rate_bps: 200,
        repair_breach_rate_bps: 250,
    };
    let mut inputs = vec![
        ReputationProviderInputV1 {
            version: REPUTATION_PROVIDER_INPUT_VERSION_V1,
            provider_id: "provider-b".to_owned(),
            metrics: metrics_b,
            reserve_stage: ReputationReserveStageV1::Warning,
            previous_score_bps: Some(7_800),
            active_dispute: false,
            slashing_event: false,
        },
        ReputationProviderInputV1 {
            version: REPUTATION_PROVIDER_INPUT_VERSION_V1,
            provider_id: "provider-a".to_owned(),
            metrics: metrics_a,
            reserve_stage: ReputationReserveStageV1::Active,
            previous_score_bps: None,
            active_dispute: false,
            slashing_event: false,
        },
    ];
    inputs.sort_by(|left, right| left.provider_id.cmp(&right.provider_id));
    let snapshot = build_reputation_snapshot(
        snapshot_id,
        generated_at_unix,
        ReputationWeightsV1::default(),
        &inputs,
        previous_snapshot_id,
    )
    .expect("build reputation snapshot");
    let scoring_evidence = ReputationScoringEvidenceV1 {
        version: REPUTATION_SCORING_EVIDENCE_VERSION_V1,
        provider_inputs: inputs,
        trust_edges: Vec::new(),
    };
    let mut envelope = SignedReputationSnapshotV1 {
        version: SIGNED_REPUTATION_SNAPSHOT_VERSION_V1,
        policy_digest: reputation_trust_policy_fixture()
            .canonical_digest()
            .expect("reputation policy digest"),
        snapshot,
        scoring_evidence_digest: scoring_evidence
            .canonical_digest()
            .expect("reputation evidence digest"),
        scoring_evidence,
        signatures: Vec::new(),
    };
    envelope.signatures.push(ReputationSnapshotSignatureV1 {
        signer_id: "council-1".to_owned(),
        signature: reputation_signing_key()
            .sign(
                &envelope
                    .signing_digest()
                    .expect("reputation signing digest"),
            )
            .to_bytes(),
    });
    envelope
}

struct OrderbookAccountFixture {
    account: AccountId,
    keypair: KeyPair,
}

struct OrderbookAuthFixture {
    provider: OrderbookAccountFixture,
    buyer: OrderbookAccountFixture,
}

fn orderbook_account(seed: u8) -> OrderbookAccountFixture {
    let keypair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("derive orderbook auth fixture keypair");
    let account = AccountId::of(keypair.public_key().clone());
    OrderbookAccountFixture { account, keypair }
}

fn orderbook_auth_fixture() -> OrderbookAuthFixture {
    OrderbookAuthFixture {
        provider: orderbook_account(0xA1),
        buyer: orderbook_account(0xB1),
    }
}

fn orderbook_world(auth: &OrderbookAuthFixture) -> World {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&auth.provider.account);
    let provider = Account::new(auth.provider.account.clone()).build(&auth.provider.account);
    let buyer = Account::new(auth.buyer.account.clone()).build(&auth.buyer.account);
    World::with([domain], [provider, buyer], [])
}

fn orderbook_world_with_appeal_finance_asset(auth: &OrderbookAuthFixture) -> World {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&auth.provider.account);
    let provider = Account::new(auth.provider.account.clone()).build(&auth.provider.account);
    let buyer = Account::new(auth.buyer.account.clone()).build(&auth.buyer.account);
    let asset_definition_id =
        iroha_config::parameters::defaults::torii::sorafs_appeal_finance::asset_definition_id();
    let asset_definition = AssetDefinition::new(
        asset_definition_id.clone(),
        iroha_primitives::numeric::NumericSpec::fractional(9),
    )
    .with_name("XOR".to_owned())
    .build(&auth.provider.account);
    let provider_asset = Asset::new(
        AssetId::of(asset_definition_id, auth.provider.account.clone()),
        Quantity::from(1_000_u32),
    );
    World::with_assets(
        [domain],
        [provider, buyer],
        [asset_definition],
        [provider_asset],
        [],
    )
}

fn orderbook_world_with_moderation_operator(auth: &OrderbookAuthFixture) -> World {
    let mut world = orderbook_world_with_appeal_finance_asset(auth);
    world.grant_role_for_tests(
        auth.provider.account.clone(),
        sorafs_moderation_operator_role_id().clone(),
    );
    world
}

fn sorafs_app_state_with_orderbook_auth() -> (SharedAppState, TempDir, OrderbookAuthFixture) {
    let auth = orderbook_auth_fixture();
    let mut app = mk_app_state_for_tests_with_world(orderbook_world(&auth));
    let (node, temp_dir) = sorafs_node_with_temp_storage();
    install_test_node(&mut app, node);
    (app, temp_dir, auth)
}

fn sorafs_app_state_with_orderbook_auth_without_screening_authority()
-> (SharedAppState, TempDir, OrderbookAuthFixture) {
    let auth = orderbook_auth_fixture();
    let mut app = mk_app_state_for_tests_with_world(orderbook_world(&auth));
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_root = temp_dir
        .path()
        .canonicalize()
        .expect("canonicalize orderbook auth temp dir");
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_root.join("storage"))
        .moderation_quarantine_key_provider(Some(torii_test_quarantine_key_provider_config()))
        .build();
    let node = sorafs_node::NodeHandle::try_new_with_quarantine_key_wrapper(
        cfg,
        torii_test_quarantine_key_wrapper(),
    )
    .expect("initialise test node without screening authority");
    install_test_node(&mut app, node);
    (app, temp_dir, auth)
}

fn sorafs_app_state_with_moderation_operator_auth()
-> (SharedAppState, TempDir, OrderbookAuthFixture) {
    let auth = orderbook_auth_fixture();
    let mut app =
        mk_app_state_for_tests_with_world(orderbook_world_with_moderation_operator(&auth));
    let (node, temp_dir) = sorafs_node_with_temp_storage();
    install_test_node(&mut app, node);
    (app, temp_dir, auth)
}

fn install_test_governance_publisher(app: &mut SharedAppState) -> TempDir {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_root = temp_dir
        .path()
        .canonicalize()
        .expect("canonicalize governance publisher temp dir");
    let governance_dir = temp_root.join("governance");
    fs::create_dir_all(&governance_dir).expect("create governance dir");
    let node = node_with_test_governance_publisher(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(temp_root.join("storage"))
            .governance_dir(Some(governance_dir)),
        NodeRuntimeDeps::default(),
    );
    assert!(node.has_governance_publisher());
    install_test_node(app, node);
    temp_dir
}

fn sorafs_app_state_with_appeal_finance_governance_publisher()
-> (SharedAppState, TempDir, OrderbookAuthFixture) {
    let auth = orderbook_auth_fixture();
    let mut app =
        mk_app_state_for_tests_with_world(orderbook_world_with_appeal_finance_asset(&auth));
    let temp_dir = install_test_governance_publisher(&mut app);
    (app, temp_dir, auth)
}

fn sorafs_app_state_with_privacy_aggregate_schedule()
-> (SharedAppState, TempDir, OrderbookAuthFixture) {
    struct TestPrivacyCyclePrfProvider;

    impl PrivacyCyclePrfProviderV1 for TestPrivacyCyclePrfProvider {
        fn derive_cycle_output(
            &self,
            request: &PrivacyCyclePrfRequestV1,
        ) -> Result<PrivacyCyclePrfOutputV1, PrivacyCyclePrfProviderErrorV1> {
            let mut hasher = blake3::Hasher::new();
            hasher.update(b"sorafs.torii.test-privacy-cycle-prf.v1");
            hasher.update(&request.binding_digest());
            PrivacyCyclePrfOutputV1::new(*hasher.finalize().as_bytes())
                .map_err(|_| PrivacyCyclePrfProviderErrorV1::Internal)
        }
    }

    impl ProductionTransparencyRuntimeProviderV1 for TestPrivacyCyclePrfProvider {
        fn handle(&self) -> &str {
            "threshold-prf:transparency:primary"
        }

        fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
            Ok(TransparencyRuntimeProviderQualificationV1::new(
                1, [0xC7; 32],
            ))
        }
    }

    #[derive(Default)]
    struct TestPrivacyReleaseAnchor {
        heads: Mutex<BTreeMap<[u8; 32], PrivacyReleaseAnchorHeadV1>>,
    }

    impl PrivacyReleaseAnchorV1 for TestPrivacyReleaseAnchor {
        fn finalized_head(
            &self,
            query_id: [u8; 32],
        ) -> Result<PrivacyReleaseAnchorHeadV1, PrivacyReleaseAnchorErrorV1> {
            Ok(self
                .heads
                .lock()
                .map_err(|_| PrivacyReleaseAnchorErrorV1::Internal)?
                .get(&query_id)
                .copied()
                .unwrap_or_else(|| PrivacyReleaseAnchorHeadV1::genesis(query_id)))
        }

        fn compare_and_set_finalized_head(
            &self,
            expected: PrivacyReleaseAnchorHeadV1,
            next: PrivacyReleaseAnchorHeadV1,
            _lease: &sorafs_node::TransparencyLeaderLeaseGrantV1,
        ) -> Result<(), PrivacyReleaseAnchorErrorV1> {
            if expected.query_id() != next.query_id()
                || next.sequence() != expected.sequence().saturating_add(1)
            {
                return Err(PrivacyReleaseAnchorErrorV1::InvalidState);
            }
            let mut heads = self
                .heads
                .lock()
                .map_err(|_| PrivacyReleaseAnchorErrorV1::Internal)?;
            let current = heads
                .get(&expected.query_id())
                .copied()
                .unwrap_or_else(|| PrivacyReleaseAnchorHeadV1::genesis(expected.query_id()));
            if current != expected {
                return Err(PrivacyReleaseAnchorErrorV1::Conflict);
            }
            heads.insert(next.query_id(), next);
            Ok(())
        }
    }

    impl ProductionTransparencyRuntimeProviderV1 for TestPrivacyReleaseAnchor {
        fn handle(&self) -> &str {
            "governance-dag:transparency:primary"
        }

        fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
            Ok(TransparencyRuntimeProviderQualificationV1::new(
                1, [0xD7; 32],
            ))
        }
    }

    #[derive(Default)]
    struct TestTransparencyLeaderLeaseProvider {
        active: Mutex<Option<sorafs_node::TransparencyLeaderLeaseGrantV1>>,
        fencing_token: AtomicU64,
    }

    impl ProductionTransparencyRuntimeProviderV1 for TestTransparencyLeaderLeaseProvider {
        fn handle(&self) -> &str {
            "sealed-cas:transparency:leader-primary"
        }

        fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
            Ok(TransparencyRuntimeProviderQualificationV1::new(
                1, [0xE7; 32],
            ))
        }
    }

    impl sorafs_node::TransparencyLeaderLeaseProviderV1 for TestTransparencyLeaderLeaseProvider {
        fn acquire(
            &self,
            request: &sorafs_node::TransparencyLeaderLeaseAcquireRequestV1,
        ) -> Result<
            sorafs_node::TransparencyLeaderLeaseGrantV1,
            sorafs_node::TransparencyLeaderLeaseProviderErrorV1,
        > {
            let mut active = self
                .active
                .lock()
                .map_err(|_| sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
            if active
                .as_ref()
                .is_some_and(|grant| request.acquire_at_unix() < grant.expires_at_unix())
            {
                return Err(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Conflict);
            }
            let fencing_token = self
                .fencing_token
                .load(Ordering::SeqCst)
                .max(request.fencing_floor())
                .checked_add(1)
                .ok_or(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
            self.fencing_token.store(fencing_token, Ordering::SeqCst);
            let mut lease_id = [0xA7; 32];
            lease_id[..8].copy_from_slice(&fencing_token.to_le_bytes());
            let grant = sorafs_node::TransparencyLeaderLeaseGrantV1::try_new(
                lease_id,
                request.scope(),
                fencing_token,
                request.acquire_at_unix(),
                request.expires_at_unix(),
                TransparencyRuntimeProviderBindingV1::try_new(
                    "sealed-cas:transparency:leader-primary",
                    1,
                    [0xE7; 32],
                )
                .map_err(|_| sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)?,
            )
            .map_err(|_| sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
            *active = Some(grant.clone());
            Ok(grant)
        }

        fn renew(
            &self,
            _request: &sorafs_node::TransparencyLeaderLeaseRenewRequestV1,
        ) -> Result<
            sorafs_node::TransparencyLeaderLeaseGrantV1,
            sorafs_node::TransparencyLeaderLeaseProviderErrorV1,
        > {
            Err(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)
        }

        fn release(
            &self,
            request: &sorafs_node::TransparencyLeaderLeaseReleaseRequestV1,
        ) -> Result<
            sorafs_node::TransparencyLeaderLeaseReleaseReceiptV1,
            sorafs_node::TransparencyLeaderLeaseProviderErrorV1,
        > {
            let mut active = self
                .active
                .lock()
                .map_err(|_| sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)?;
            if active.as_ref() != Some(request.current_grant()) {
                return Err(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Conflict);
            }
            let grant = active
                .take()
                .ok_or(sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Conflict)?;
            sorafs_node::TransparencyLeaderLeaseReleaseReceiptV1::try_new(
                grant.lease_id(),
                grant.scope(),
                grant.fencing_token(),
                request.release_at_unix(),
                TransparencyRuntimeProviderBindingV1::try_new(
                    "sealed-cas:transparency:leader-primary",
                    1,
                    [0xE7; 32],
                )
                .map_err(|_| sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)?,
            )
            .map_err(|_| sorafs_node::TransparencyLeaderLeaseProviderErrorV1::Internal)
        }
    }

    let auth = orderbook_auth_fixture();
    let mut app = mk_app_state_for_tests_with_world(orderbook_world(&auth));
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let governance_dir = temp_dir.path().join("governance");
    fs::create_dir_all(&governance_dir).expect("create governance dir");
    let node = node_with_test_governance_publisher(
        StorageConfig::builder()
            .enabled(true)
            .provider_id(Some(iroha_data_model::sorafs::capacity::ProviderId::new(
                [0x91; 32],
            )))
            .data_dir(temp_dir.path().join("storage"))
            .governance_dir(Some(governance_dir))
            .privacy_aggregate_schedule(Some(sorafs_node::PrivacyAggregateScheduleConfig {
                first_cycle_start_unix: 100,
                cycle_seconds: 100,
                publish_delay_seconds: 10,
            }))
            .privacy_aggregate_policy(Some(privacy_aggregate_api_policy_config()))
            .privacy_cycle_prf_provider_binding(Some(
                TransparencyRuntimeProviderBindingV1::try_new(
                    "threshold-prf:transparency:primary",
                    1,
                    [0xC7; 32],
                )
                .expect("valid test threshold-PRF provider binding"),
            ))
            .privacy_release_anchor_provider_binding(Some(
                TransparencyRuntimeProviderBindingV1::try_new(
                    "governance-dag:transparency:primary",
                    1,
                    [0xD7; 32],
                )
                .expect("valid test release-anchor provider binding"),
            ))
            .privacy_leader_lease_provider_binding(Some(
                TransparencyRuntimeProviderBindingV1::try_new(
                    "sealed-cas:transparency:leader-primary",
                    1,
                    [0xE7; 32],
                )
                .expect("valid test leader-lease provider binding"),
            ))
            .privacy_fenced_publisher_binding(Some(
                TransparencyRuntimeProviderBindingV1::try_new(
                    ApiTestFencedPrivacyProvider::HANDLE,
                    1,
                    [0x86; 32],
                )
                .expect("valid test fused privacy target binding"),
            )),
        with_test_fenced_privacy_runtime(
            NodeRuntimeDeps::default()
                .with_privacy_cycle_prf_provider(Arc::new(TestPrivacyCyclePrfProvider))
                .with_privacy_release_anchor(Arc::new(TestPrivacyReleaseAnchor::default()))
                .with_transparency_leader_lease_provider(Arc::new(
                    TestTransparencyLeaderLeaseProvider::default(),
                )),
        ),
    );
    assert!(node.has_governance_publisher());
    install_test_node(&mut app, node);
    (app, temp_dir, auth)
}

fn appeal_finance_report_fixture() -> SoraFsAppealFinanceReportV1 {
    SoraFsAppealFinanceReportV1 {
        version: SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1,
        report_id: [0x42; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_031_000,
        appeal_finance_config_version: "baseline-v1".to_string(),
        evidence_bundle_digest: Some([0xA7; 32]),
        outcome: SoraFsAppealFinanceOutcomeV1::Overturn,
        deposit_xor: "420".parse().expect("canonical XOR amount"),
        refund: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "refund-account".to_string(),
            amount_xor: "420".parse().expect("canonical XOR amount"),
        },
        treasury: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "treasury-account".to_string(),
            amount_xor: "50".parse().expect("canonical XOR amount"),
        },
        held: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "escrow-account".to_string(),
            amount_xor: "0".parse().expect("canonical XOR amount"),
        },
        panel_size: 3,
        panel_reward_total_xor: "85".parse().expect("canonical XOR amount"),
        rewards_paid_total_xor: "60".parse().expect("canonical XOR amount"),
        rewards_forfeited_treasury_xor: "25".parse().expect("canonical XOR amount"),
        juror_payouts: vec![
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-a".to_string(),
                stipend_xor: "25".parse().expect("canonical XOR amount"),
                bonus_xor: "5".parse().expect("canonical XOR amount"),
                total_xor: "30".parse().expect("canonical XOR amount"),
            },
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-b".to_string(),
                stipend_xor: "25".parse().expect("canonical XOR amount"),
                bonus_xor: "5".parse().expect("canonical XOR amount"),
                total_xor: "30".parse().expect("canonical XOR amount"),
            },
        ],
        no_show_juror_ids: vec!["juror-c".to_string()],
    }
}

fn appeal_finance_weekly_rollup_fixture() -> SoraFsAppealFinanceWeeklyRollupV1 {
    let report = appeal_finance_report_fixture();
    SoraFsAppealFinanceWeeklyRollupV1::from_reports(
        PorReportIsoWeek {
            year: 2026,
            week: 26,
        },
        1_800_000_100_000,
        &[report],
    )
    .expect("appeal finance weekly rollup fixture")
}

fn appeal_finance_report_body(report: SoraFsAppealFinanceReportV1) -> Bytes {
    Bytes::from(norito::json::to_vec(&report).expect("encode appeal finance report"))
}

fn public_source_entry_request(
    event_id: &str,
    subject: &str,
    seed: u8,
) -> TransparencyPublicSourceEntryRequestDto {
    TransparencyPublicSourceEntryRequestDto {
        event_id: event_id.to_string(),
        occurred_at_unix: 1_800_000_040 + u64::from(seed),
        subject: subject.to_string(),
        subject_digest_hex: None,
        payload_digest_hex: hex::encode([seed; 32]),
        summary_digest_hex: None,
        policy_digest_hex: Some(hex::encode([seed.wrapping_add(1); 32])),
        evidence_uris: Some(vec![format!("sora://transparency/{event_id}")]),
        metadata: Some(vec![
            TransparencyLedgerMetadataDto {
                key: "operator".to_string(),
                value: "sfm4c".to_string(),
            },
            TransparencyLedgerMetadataDto {
                key: "reason".to_string(),
                value: "public-notice".to_string(),
            },
        ]),
    }
}

fn public_source_entry_body(request: TransparencyPublicSourceEntryRequestDto) -> Bytes {
    Bytes::from(norito::json::to_vec(&request).expect("encode public source entry request"))
}

fn privacy_aggregate_source_event_request(
    event_id: &str,
) -> TransparencyPrivacyAggregateSourceEventRequestDto {
    privacy_aggregate_source_event_request_at(event_id, 1_800_000_010)
}

fn privacy_aggregate_source_event_request_at(
    event_id: &str,
    occurred_at_unix: u64,
) -> TransparencyPrivacyAggregateSourceEventRequestDto {
    TransparencyPrivacyAggregateSourceEventRequestDto {
        event_id: event_id.to_string(),
        occurred_at_unix,
        population_label: "jurisdiction-a".to_string(),
        population_digest_hex: hex::encode([0xA0; 32]),
        subject_digest_hex: hex::encode(blake3::hash(event_id.as_bytes()).as_bytes()),
        metrics: vec![
            TransparencyPrivacyAggregateSourceMetricDto {
                key: "appeals_upheld".to_string(),
                value: 1,
                unit: "count".to_string(),
            },
            TransparencyPrivacyAggregateSourceMetricDto {
                key: "moderation_actions".to_string(),
                value: 3,
                unit: "count".to_string(),
            },
        ],
        policy_digest_hex: hex::encode([0xC0; 32]),
    }
}

fn privacy_aggregate_source_event_body(
    request: TransparencyPrivacyAggregateSourceEventRequestDto,
) -> Bytes {
    Bytes::from(
        norito::json::to_vec(&request).expect("encode privacy aggregate source event request"),
    )
}

fn privacy_aggregate_publish_due_request(
    _now_unix: u64,
) -> TransparencyPrivacyAggregatePublishDueRequestDto {
    TransparencyPrivacyAggregatePublishDueRequestDto {
        expected_cycle_id_hex: hex::encode(sorafs_node::privacy_aggregate_cycle_id(
            [0xB0; 32], 100, 200,
        )),
        idempotency_key: "privacy-publish-cycle-1".to_string(),
    }
}

fn privacy_aggregate_publish_due_body(
    request: TransparencyPrivacyAggregatePublishDueRequestDto,
) -> Bytes {
    Bytes::from(
        norito::json::to_vec(&request).expect("encode privacy aggregate publish due request"),
    )
}

fn privacy_aggregate_api_cycle_config() -> sorafs_node::PrivacyAggregateCycleConfig {
    sorafs_node::PrivacyAggregateCycleConfig {
        query_id: [0xB0; 32],
        first_cycle_start_unix: 100,
        cycle_seconds: 100,
        aggregate_id_prefix: "torii-source".to_string(),
        populations: vec![sorafs_node::PrivacyAggregatePopulationV1 {
            label: "jurisdiction-a".to_string(),
            digest: [0xA0; 32],
        }],
        metrics: vec![
            sorafs_node::PrivacyAggregateMetricSchemaV1 {
                key: "appeals_upheld".to_string(),
                unit: "count".to_string(),
            },
            sorafs_node::PrivacyAggregateMetricSchemaV1 {
                key: "moderation_actions".to_string(),
                unit: "count".to_string(),
            },
        ],
        privacy: iroha_data_model::sorafs::transparency::ModerationPrivacyParametersV1 {
            version:
                iroha_data_model::sorafs::transparency::MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
            mode: iroha_data_model::sorafs::transparency::ModerationPrivacyModeV1::Suppression,
            epsilon_numerator: None,
            epsilon_denominator: None,
            delta_ppb: None,
            per_subject_metric_cap: None,
            suppression_threshold: Some(1),
        },
        policy_digest: [0xC0; 32],
        metadata: Vec::new(),
    }
}

fn privacy_aggregate_api_policy_config() -> sorafs_node::config::PrivacyAggregatePolicyConfig {
    let cycle = privacy_aggregate_api_cycle_config();
    sorafs_node::config::PrivacyAggregatePolicyConfig::new(
        cycle,
        sorafs_node::PrivacyCompositionBudgetPolicyV1 {
            budget_id: [0xB0; 32],
            epsilon_limit_numerator: 10,
            epsilon_limit_denominator: 1,
            max_publications: 10,
        },
    )
    .expect("privacy API test policy")
}

fn appeal_finance_weekly_rollup_body(rollup: SoraFsAppealFinanceWeeklyRollupV1) -> Bytes {
    Bytes::from(norito::json::to_vec(&rollup).expect("encode appeal finance weekly rollup"))
}

fn appeal_finance_deposit_request(
    payer_account: &AccountId,
    destination_account: &AccountId,
    release_authority_account: Option<&AccountId>,
) -> AppealFinanceDepositRequestDto {
    let asset_definition_id =
        iroha_config::parameters::defaults::torii::sorafs_appeal_finance::asset_definition_id();
    AppealFinanceDepositRequestDto {
        case_id: "case-42".to_owned(),
        round_id: Some("round-1".to_owned()),
        payer_account: payer_account.to_string(),
        destination_account: destination_account.to_string(),
        release_authority_account: release_authority_account.map(ToString::to_string),
        asset_definition_id: asset_definition_id.to_string(),
        deposit_xor: "420".parse().expect("canonical XOR amount"),
        expires_at_ms: Some(1_800_086_400_000),
        idempotency_key: "deposit-attempt-1".to_owned(),
        evidence_hashes_hex: Some(vec![Hash::prehashed([0xD1; Hash::LENGTH]).to_string()]),
    }
}

fn appeal_finance_deposit_body(req: AppealFinanceDepositRequestDto) -> Bytes {
    Bytes::from(norito::json::to_vec(&req).expect("encode appeal finance deposit request"))
}

fn appeal_finance_deposit_confirm_request(
    req: &AppealFinanceDepositRequestDto,
    escrow_id_hex: String,
) -> AppealFinanceDepositConfirmRequestDto {
    AppealFinanceDepositConfirmRequestDto {
        escrow_id_hex,
        case_id: req.case_id.clone(),
        round_id: req.round_id.clone(),
        payer_account: req.payer_account.clone(),
        destination_account: req.destination_account.clone(),
        release_authority_account: req.release_authority_account.clone(),
        asset_definition_id: req.asset_definition_id.clone(),
        deposit_xor: req.deposit_xor.clone(),
        expires_at_ms: req.expires_at_ms,
        idempotency_key: req.idempotency_key.clone(),
        evidence_hashes_hex: req.evidence_hashes_hex.clone(),
    }
}

fn appeal_finance_deposit_confirm_body(req: AppealFinanceDepositConfirmRequestDto) -> Bytes {
    Bytes::from(
        norito::json::to_vec(&req).expect("encode appeal finance deposit confirmation request"),
    )
}

fn appeal_finance_deposit_settle_body(
    deposit_confirmation: AppealFinanceDepositConfirmRequestDto,
    outcome: &str,
) -> Bytes {
    let req = AppealFinanceDepositSettleRequestDto {
        deposit_confirmation,
        outcome: outcome.to_owned(),
        panel_size: Some(7),
    };
    Bytes::from(
        norito::json::to_vec(&req).expect("encode appeal finance deposit settlement request"),
    )
}

fn assert_appeal_finance_reconciliation_digest_hex(value: &Value) -> &str {
    let digest = value
        .get("reconciliation_digest_hex")
        .json_str()
        .expect("reconciliation digest hex");
    assert_eq!(digest.len(), 64);
    assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    digest
}

fn assert_hex_32(value: &str) {
    assert_eq!(value.len(), 64);
    assert!(value.bytes().all(|byte| byte.is_ascii_hexdigit()));
}

struct TestAppealFinanceRuntimeSigner {
    handle: String,
    keypair: KeyPair,
}

impl crate::SoraFsAppealFinanceTransactionSigner for TestAppealFinanceRuntimeSigner {
    fn handle(&self) -> &str {
        &self.handle
    }

    fn public_key(&self) -> Result<PublicKey, crate::SoraFsAppealFinanceSigningError> {
        Ok(self.keypair.public_key().clone())
    }

        fn qualification(
            &self,
        ) -> Result<
            sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1,
            crate::SoraFsAppealFinanceSigningError,
    >{
        Ok(
                sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceRuntimeProviderQualificationV1::new(
                    1, [0xA1; 32],
                ),
            )
    }

    fn sign(
        &self,
        payload: iroha_data_model::transaction::TransactionPayload,
    ) -> Result<SignedTransaction, crate::SoraFsAppealFinanceSigningError> {
        TransactionBuilder::from_payload(payload)
            .and_then(|builder| builder.try_sign(self.keypair.private_key()))
            .map_err(|_| crate::SoraFsAppealFinanceSigningError::Refused)
    }
}

fn configure_appeal_finance_settlement_submitter(
    app: &mut SharedAppState,
    signer: &OrderbookAccountFixture,
) {
    use sorafs_node::appeal_finance_transaction_forwarder::{
        APPEAL_FINANCE_TRANSACTION_MAX_CANONICAL_BYTES_V1, AppealFinanceTransactionForwarder,
        AppealFinanceTransactionForwarderPolicyV1,
    };

    let handle = "pkcs11:appeal-finance-a".to_owned();
    let runtime_signer: Arc<dyn crate::SoraFsAppealFinanceTransactionSigner> =
        Arc::new(TestAppealFinanceRuntimeSigner {
            handle: handle.clone(),
            keypair: signer.keypair.clone(),
        });
    let runtime_signers = crate::SoraFsAppealFinanceRuntimeSignersV1::new(vec![runtime_signer])
        .expect("valid test appeal-finance runtime signer");
    let app_inner = Arc::get_mut(app).expect("unique app state");
    app_inner.sorafs_appeal_settlement_submitter = Some(crate::SoraFsAppealSettlementSubmitter {
        bindings: vec![
            iroha_config::parameters::actual::SorafsAppealFinanceSignerBinding {
                handle,
                authority: signer.account.clone(),
                public_key: signer.keypair.public_key().clone(),
                revision: 1,
                policy_digest: [0xA1; 32],
                valid_from_block_height: 1,
                revoked_at_block_height: None,
            },
        ],
        runtime_signers: Some(Arc::new(runtime_signers)),
        forwarder: AppealFinanceTransactionForwarder::in_memory(
            AppealFinanceTransactionForwarderPolicyV1 {
                max_pending: 32,
                max_completed: 64,
                max_dead_letters: 16,
                max_attempts: 3,
                max_transaction_bytes: APPEAL_FINANCE_TRANSACTION_MAX_CANONICAL_BYTES_V1,
                checkpoint_max_bytes: 8 * 1024 * 1024,
            },
        )
        .expect("in-memory appeal-finance forwarder"),
        worker_scan_interval: Duration::from_millis(30_000),
    });
}

fn appeal_finance_deposit_status_record(
    seller: AccountId,
    buyer: Option<AccountId>,
    release_authority: Option<AccountId>,
) -> AssetEscrowRecord {
    let asset_definition_id =
        iroha_config::parameters::defaults::torii::sorafs_appeal_finance::asset_definition_id();
    AssetEscrowRecord {
        id: EscrowId::new(Hash::new("appeal deposit status fixture")),
        seller: seller.clone(),
        buyer,
        asset_definition: asset_definition_id,
        amount: Quantity::from(420_u32),
        custody: seller,
        status: AssetEscrowStatus::Locked,
        kind: AssetEscrowKind::Lock,
        remaining_amount: Quantity::from(420_u32),
        release_authority,
        expires_at_ms: Some(1_800_086_400_000),
        evidence_hashes: vec![Hash::new("appeal deposit status evidence")],
        conditions: Vec::new(),
        created_at_ms: 1_800_000_001_000,
        accepted_at_ms: None,
        payment_sent_at_ms: None,
        disputed_at_ms: None,
        closed_at_ms: None,
        resolution: None,
    }
}

fn appeal_finance_asset_lock_world(
    auth: &OrderbookAuthFixture,
    asset_definition_id: &AssetDefinitionId,
) -> World {
    appeal_finance_asset_lock_world_with_scale(auth, asset_definition_id, 9)
}

fn appeal_finance_asset_lock_world_with_scale(
    auth: &OrderbookAuthFixture,
    asset_definition_id: &AssetDefinitionId,
    scale: u32,
) -> World {
    let asset_definition = AssetDefinition::new(
        asset_definition_id.clone(),
        iroha_primitives::numeric::NumericSpec::fractional(scale),
    )
    .with_name("XOR".to_owned())
    .build(&auth.provider.account);
    let seller_asset_id = AssetId::of(asset_definition_id.clone(), auth.provider.account.clone());
    let seller_asset = Asset::new(seller_asset_id, Quantity::from(1_000_u32));
    World::with_assets(
        [],
        [
            Account::new(auth.provider.account.clone()).build(&auth.provider.account),
            Account::new(auth.buyer.account.clone()).build(&auth.buyer.account),
        ],
        [asset_definition],
        [seller_asset],
        [],
    )
}

fn sorafs_app_state_with_appeal_finance_asset_lock_world(
    auth: &OrderbookAuthFixture,
    asset_definition_id: &AssetDefinitionId,
) -> (SharedAppState, TempDir) {
    let mut app = mk_app_state_for_tests_with_world(appeal_finance_asset_lock_world(
        auth,
        asset_definition_id,
    ));
    let (node, temp_dir) = sorafs_node_with_temp_storage();
    install_test_node(&mut app, node);
    (app, temp_dir)
}

fn sorafs_app_state_with_appeal_finance_asset_lock_world_and_moderation_operator(
    auth: &OrderbookAuthFixture,
    asset_definition_id: &AssetDefinitionId,
) -> (SharedAppState, TempDir) {
    let mut world = appeal_finance_asset_lock_world(auth, asset_definition_id);
    world.grant_role_for_tests(
        auth.provider.account.clone(),
        sorafs_moderation_operator_role_id().clone(),
    );
    let mut app = mk_app_state_for_tests_with_world(world);
    let (node, temp_dir) = sorafs_node_with_temp_storage();
    install_test_node(&mut app, node);
    (app, temp_dir)
}

fn sorafs_app_state_with_appeal_finance_asset_lock_world_and_governance(
    auth: &OrderbookAuthFixture,
    asset_definition_id: &AssetDefinitionId,
) -> (SharedAppState, TempDir) {
    let mut app = mk_app_state_for_tests_with_world(appeal_finance_asset_lock_world(
        auth,
        asset_definition_id,
    ));
    let temp_dir = install_test_governance_publisher(&mut app);
    (app, temp_dir)
}

fn appeal_finance_block_header(height: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).expect("non-zero block height"),
        None,
        None,
        None,
        0,
        0,
    )
}

fn record_appeal_finance_finalized_block_hash(
    app: &SharedAppState,
    block_hash: HashOf<BlockHeader>,
) {
    let mut block_hashes = app.state.block_hashes.block();
    block_hashes.push_for_tests(block_hash);
    block_hashes.commit_for_tests();
}

fn seed_appeal_finance_asset_lock(
    app: &SharedAppState,
    expected: &AppealFinanceDepositExpectation,
) {
    let header = appeal_finance_block_header(1);
    let block_hash = header.hash();
    let mut block = app.state.block(header);
    let mut tx = block.transaction();
    tx.tx_call_hash = Some(Hash::prehashed([0xAF; Hash::LENGTH]));
    OpenAssetLock::with_options(
        expected.escrow_id,
        expected.asset_definition_id.clone(),
        expected.destination_account.clone(),
        expected.deposit_xor.clone(),
        expected.release_authority_account.clone(),
        expected.expires_at_ms,
        expected.evidence_hashes.clone(),
    )
    .execute(&expected.payer_account, &mut tx)
    .expect("open appeal finance asset lock");
    tx.apply();
    block.commit().expect("commit appeal finance asset lock");
    record_appeal_finance_finalized_block_hash(app, block_hash);
}

fn seed_empty_appeal_finance_finalized_block(app: &SharedAppState) {
    let header = appeal_finance_block_header(1);
    let block_hash = header.hash();
    app.state
        .block(header)
        .commit()
        .expect("commit empty finalized block");
    record_appeal_finance_finalized_block_hash(app, block_hash);
}

enum AppealFinanceAssetLockTransition {
    Drawdown(iroha_primitives::numeric::Quantity),
    Cancel,
}

fn apply_appeal_finance_asset_lock_transition(
    app: &SharedAppState,
    expected: &AppealFinanceDepositExpectation,
    authority: &AccountId,
    transition: AppealFinanceAssetLockTransition,
    height: u64,
) {
    let expected_remaining_amount = app
        .state
        .view()
        .world()
        .asset_escrows()
        .get(&expected.escrow_id)
        .expect("appeal finance asset lock")
        .remaining_amount
        .clone();
    let header = appeal_finance_block_header(height);
    let block_hash = header.hash();
    let mut block = app.state.block(header);
    let mut tx = block.transaction();
    let commit_error = match &transition {
        AppealFinanceAssetLockTransition::Drawdown(_) => {
            "commit appeal finance asset lock drawdown"
        }
        AppealFinanceAssetLockTransition::Cancel => "commit appeal finance asset lock cancellation",
    };
    match transition {
        AppealFinanceAssetLockTransition::Drawdown(amount) => {
            tx.tx_call_hash = Some(Hash::prehashed([0xB1; Hash::LENGTH]));
            DrawdownAssetLock::new(expected.escrow_id, amount, expected_remaining_amount)
                .execute(authority, &mut tx)
                .expect("drawdown appeal finance asset lock");
        }
        AppealFinanceAssetLockTransition::Cancel => {
            tx.tx_call_hash = Some(Hash::prehashed([0xB2; Hash::LENGTH]));
            CancelAssetLock::new(expected.escrow_id, expected_remaining_amount)
                .execute(authority, &mut tx)
                .expect("cancel appeal finance asset lock");
        }
    }
    tx.apply();
    block.commit().expect(commit_error);
    record_appeal_finance_finalized_block_hash(app, block_hash);
}

fn drawdown_appeal_finance_asset_lock(
    app: &SharedAppState,
    expected: &AppealFinanceDepositExpectation,
    authority: &AccountId,
    amount: iroha_primitives::numeric::Quantity,
    height: u64,
) {
    apply_appeal_finance_asset_lock_transition(
        app,
        expected,
        authority,
        AppealFinanceAssetLockTransition::Drawdown(amount),
        height,
    );
}

fn cancel_appeal_finance_asset_lock(
    app: &SharedAppState,
    expected: &AppealFinanceDepositExpectation,
    authority: &AccountId,
    height: u64,
) {
    apply_appeal_finance_asset_lock_transition(
        app,
        expected,
        authority,
        AppealFinanceAssetLockTransition::Cancel,
        height,
    );
}

fn appeal_finance_deposit_fixture() -> (
    OrderbookAuthFixture,
    AppealFinanceDepositRequestDto,
    AppealFinanceDepositExpectation,
) {
    let auth = orderbook_auth_fixture();
    let request = appeal_finance_deposit_request(
        &auth.provider.account,
        &auth.buyer.account,
        Some(&auth.provider.account),
    );
    let expected =
        appeal_finance_deposit_expectation(request.clone()).expect("valid deposit expectation");
    (auth, request, expected)
}

fn seeded_appeal_finance_asset_lock_world(
    auth: &OrderbookAuthFixture,
    expected: &AppealFinanceDepositExpectation,
) -> (SharedAppState, TempDir) {
    let (app, temp_dir) =
        sorafs_app_state_with_appeal_finance_asset_lock_world(auth, &expected.asset_definition_id);
    seed_appeal_finance_asset_lock(&app, expected);
    (app, temp_dir)
}

fn appeal_finance_deposit_settlement_body(
    request: &AppealFinanceDepositRequestDto,
    expected: &AppealFinanceDepositExpectation,
    outcome: &str,
) -> Bytes {
    appeal_finance_deposit_settle_body(
        appeal_finance_deposit_confirm_request(request, expected.escrow_id.as_hash().to_string()),
        outcome,
    )
}

fn sorafs_app_state_with_confirmed_appeal_deposit(
    case_id: &str,
    round_id: &str,
) -> (
    SharedAppState,
    TempDir,
    OrderbookAuthFixture,
    AppealFinanceDepositConfirmRequestDto,
) {
    let auth = orderbook_auth_fixture();
    let mut deposit_request = appeal_finance_deposit_request(
        &auth.provider.account,
        &auth.buyer.account,
        Some(&auth.provider.account),
    );
    deposit_request.case_id = case_id.to_owned();
    deposit_request.round_id = Some(round_id.to_owned());
    let expected = appeal_finance_deposit_expectation(deposit_request.clone())
        .expect("valid moderation deposit expectation");
    let (app, temp_dir) =
        sorafs_app_state_with_appeal_finance_asset_lock_world(&auth, &expected.asset_definition_id);
    seed_appeal_finance_asset_lock(&app, &expected);
    let confirmation = appeal_finance_deposit_confirm_request(
        &deposit_request,
        expected.escrow_id.as_hash().to_string(),
    );
    (app, temp_dir, auth, confirmation)
}

#[test]
fn appeal_pricing_quote_uses_baseline_config() {
    let policy = baseline_appeal_finance_runtime_policy();
    let config = policy.pricing();
    let request = AppealPricingQuoteRequestDto {
        class: "content".to_owned(),
        backlog: 28,
        evidence_size_mb: 45,
        urgency: Some("normal".to_owned()),
        panel_size: Some(7),
    };
    let input = appeal_quote_input(request, config).expect("valid quote input");
    let quote = config.quote(input).expect("baseline quote");
    let value = appeal_pricing_quote_json(&policy, input, &quote);
    let deposit = quote.deposit_xor.to_string();

    assert_eq!(value.get("class").json_str(), Some("content"));
    assert_eq!(value.get("urgency").json_str(), Some("normal"));
    assert_eq!(value.get("panel_size").json_u64(), Some(7));
    assert_eq!(
        value.get("pricing_config_version").json_str(),
        Some(config.version())
    );
    assert_eq!(value.get("deposit_xor").json_str(), Some(deposit.as_str()));
    assert!(
        json_path(&value, &["breakdown", "raw_deposit_xor"])
            .json_str()
            .is_some()
    );
}

#[test]
fn appeal_pricing_quote_rejects_unknown_class() {
    let config = baseline_appeal_pricing_config();
    let request = AppealPricingQuoteRequestDto {
        class: "unknown".to_owned(),
        backlog: 0,
        evidence_size_mb: 0,
        urgency: None,
        panel_size: None,
    };
    let err = appeal_quote_input(request, &config).expect_err("unknown class rejected");

    assert!(err.contains("unknown appeal class"));
}

#[test]
fn appeal_pricing_status_marks_deposit_builder_and_publish_flows_enabled() {
    let policy = baseline_appeal_finance_runtime_policy();
    let value = appeal_pricing_status_json(
        &policy,
        AppealFinanceAssetReadiness {
            ready: true,
            status: "ready",
            observed_scale: Some(9),
        },
    );

    assert_json_str_fields(
        &value,
        &[("pricing_api", "enabled"), ("quote_api", "enabled")],
    );
    assert_appeal_settlement_status(&value);
    assert_json_str_fields(
        &value,
        &[
            (
                "settlement_receipt_publication",
                "enabled_governance_dag_after_finalized_commit",
            ),
            (
                "settlement_receipt_dashboard_api",
                "enabled_local_publish_index",
            ),
            ("disbursement_plan_api", "enabled"),
            ("report_publication", "enabled_local_governance_dag"),
            ("weekly_rollup_publication", "enabled_local_governance_dag"),
            ("weekly_rollup_dashboard_api", "enabled_local_publish_index"),
            ("report_api", "enabled_canonical_auth_local_governance_dag"),
            (
                "weekly_rollup_api",
                "enabled_canonical_auth_local_governance_dag",
            ),
            (
                "settlement_processor",
                "enabled_durable_finalized_ledger_reconciliation",
            ),
        ],
    );
}

#[tokio::test]
async fn appeal_pricing_handlers_return_baseline_quote_and_status() {
    let app = mk_app_state_for_tests();
    let config_response = handle_get_sorafs_appeal_pricing_config(State(app.clone())).await;
    let config_value = ok_json(config_response, "collect pricing config body").await;
    assert_value_str(
        &config_value,
        "appeal_finance_policy_source",
        APPEAL_FINANCE_CONFIG_SOURCE_V1,
    );
    assert!(json_path(&config_value, &["classes", "content"]).is_some());

    let quote_request = AppealPricingQuoteRequestDto {
        class: "fraud".to_owned(),
        backlog: 9,
        evidence_size_mb: 12,
        urgency: Some("high".to_owned()),
        panel_size: None,
    };
    let quote_response =
        handle_post_sorafs_appeal_pricing_quote(State(app.clone()), JsonOnly(quote_request)).await;
    let quote_value = ok_json(quote_response, "collect pricing quote body").await;
    assert_eq!(quote_value.get("class").json_str(), Some("fraud"));
    assert_eq!(quote_value.get("urgency").json_str(), Some("high"));
    assert_eq!(quote_value.get("panel_size").json_u64(), Some(7));
    assert!(quote_value.get("deposit_xor").json_str().is_some());

    let status_response = handle_get_sorafs_appeal_pricing_status(State(app)).await;
    let status_value = ok_json(status_response, "collect pricing status body").await;
    assert_appeal_settlement_status(&status_value);
    assert_eq!(
        status_value
            .get("settlement_receipt_publication")
            .json_str(),
        Some("enabled_governance_dag_after_finalized_commit")
    );
    assert_eq!(
        status_value
            .get("settlement_receipt_dashboard_api")
            .json_str(),
        Some("enabled_local_publish_index")
    );
    assert_json_str_fields(
        &status_value,
        &[
            ("weekly_rollup_publication", "enabled_local_governance_dag"),
            ("report_api", "enabled_canonical_auth_local_governance_dag"),
        ],
    );
}

#[tokio::test]
async fn appeal_pricing_quote_handler_rejects_invalid_panel_size() {
    let request = AppealPricingQuoteRequestDto {
        class: "content".to_owned(),
        backlog: 0,
        evidence_size_mb: 0,
        urgency: None,
        panel_size: Some(0),
    };
    let response =
        handle_post_sorafs_appeal_pricing_quote(State(mk_app_state_for_tests()), JsonOnly(request))
            .await;

    let value = assert_json_response(
        response,
        StatusCode::BAD_REQUEST,
        "collect pricing error body",
    )
    .await;
    assert!(
        value
            .get("error")
            .json_str()
            .is_some_and(|error| error.contains("panel"))
    );
}

#[tokio::test]
async fn appeal_finance_settle_handler_returns_baseline_plan() {
    let response = handle_post_sorafs_appeal_finance_settle(
        State(mk_app_state_for_tests()),
        JsonOnly(AppealFinanceSettleRequestDto {
            deposit_xor: "400".parse().expect("canonical XOR amount"),
            outcome: "overturn".to_owned(),
            panel_size: Some(7),
        }),
    )
    .await;

    let value = ok_json(response, "collect settlement body").await;
    assert_schema(&value, "sorafs.appeal_finance.settlement.v1");
    assert_eq!(value.get("outcome").json_str(), Some("overturn"));
    assert_eq!(value.get("refund_xor").json_str(), Some("400"));
    assert_eq!(value.get("treasury_xor").json_str(), Some("0"));
}

#[tokio::test]
async fn appeal_finance_disburse_handler_returns_juror_plan() {
    fn account(seed: u8) -> String {
        AccountId::new(checked_test_keypair(seed).public_key().clone()).to_string()
    }

    let juror_ids = (0x10..0x17).map(account).collect::<Vec<_>>();
    let no_show = juror_ids[0].clone();
    let response = handle_post_sorafs_appeal_finance_disburse(
        State(mk_app_state_for_tests()),
        JsonOnly(AppealFinanceDisburseRequestDto {
            deposit_xor: "420".parse().expect("canonical XOR amount"),
            outcome: "overturn".to_owned(),
            refund_account: account(0x40),
            treasury_account: account(0x41),
            escrow_account: account(0x42),
            juror_ids,
            no_show_account_ids: Some(vec![no_show.clone()]),
            panel_size: Some(7),
        }),
    )
    .await;

    let value = ok_json(response, "collect disbursement body").await;
    assert_schema(&value, "sorafs.appeal_finance.disbursement.v1");
    assert_json_path_u64(&value, &["rewards", "attending"], 6);
    assert_eq!(
        json_path(&value, &["rewards", "no_shows"])
            .json_array()
            .and_then(|no_shows| no_shows.first())
            .json_str(),
        Some(no_show.as_str())
    );
}

#[tokio::test]
async fn appeal_finance_deposit_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let body = appeal_finance_deposit_body(appeal_finance_deposit_request(
        &auth.provider.account,
        &auth.buyer.account,
        Some(&auth.provider.account),
    ));

    let response = handle_post_sorafs_appeal_finance_deposit(
        State(app),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSITS),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn appeal_finance_deposit_endpoint_rejects_payer_mismatch() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let body = appeal_finance_deposit_body(appeal_finance_deposit_request(
        &auth.buyer.account,
        &auth.provider.account,
        Some(&auth.provider.account),
    ));

    let response = post_appeal_finance_deposit(app, &auth.provider, body).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn appeal_finance_deposit_amount_preserves_wide_values_and_enforces_xor_scale() {
    let wide: XorQuantity = "340282366920938463463374607431768211456.000000001"
        .parse()
        .expect("wide XOR quantity");
    assert_eq!(
        appeal_finance_deposit_amount(wide.clone()).expect("positive scale-nine amount"),
        wide.into_quantity()
    );
}

#[test]
fn appeal_finance_runtime_policy_digest_is_deterministic_and_config_bound() {
    let first = baseline_appeal_finance_runtime_policy();
    let second = baseline_appeal_finance_runtime_policy();
    assert_ne!(first.policy_digest, [0; 32]);
    assert_eq!(first.policy_digest, second.policy_digest);
    assert_eq!(first.pricing_policy_digest, second.pricing_policy_digest);
    assert_eq!(
        first.settlement_policy_digest,
        second.settlement_policy_digest
    );

    let mut changed = iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    changed.pricing.version = "baseline-revision-v2".to_owned();
    let changed = AppealFinanceRuntimePolicy::from_config(&changed).expect("valid changed policy");
    assert_ne!(first.policy_digest, changed.policy_digest);
    assert_ne!(first.pricing_policy_digest, changed.pricing_policy_digest);
    assert_eq!(
        first.settlement_policy_digest,
        changed.settlement_policy_digest
    );

    let mut wrong_asset =
        iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    wrong_asset.asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("xor", "universal").expect("domain id"),
        "other".parse().expect("asset definition name"),
    );
    assert!(AppealFinanceRuntimePolicy::from_config(&wrong_asset).is_err());

    let mut wrong_scale =
        iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    wrong_scale.asset_scale = 8;
    assert!(AppealFinanceRuntimePolicy::from_config(&wrong_scale).is_err());

    let mut mismatched_panel =
        iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    mismatched_panel.settlement.default_panel_size =
        mismatched_panel.pricing.default_panel_size + 1;
    assert!(AppealFinanceRuntimePolicy::from_config(&mismatched_panel).is_err());

    for version in [
        "Baseline-v1",
        "baseline_v1",
        "baseline-v0",
        "baseline-v01",
        "baseline-v1-revision-2",
    ] {
        let mut invalid =
            iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
        invalid.pricing.version = version.to_owned();
        assert!(
            AppealFinanceRuntimePolicy::from_config(&invalid).is_err(),
            "noncanonical runtime policy version `{version}` must fail closed"
        );
    }
}

#[test]
fn appeal_finance_settlement_context_is_canonical_and_rotation_safe() {
    use sorafs_node::appeal_finance_transaction_forwarder::{
        AppealFinanceFinalizedCursorV1, AppealFinanceOperationV1,
        AppealFinanceTransactionSigningRequestV1,
    };

    let auth = orderbook_auth_fixture();
    let expected = appeal_finance_deposit_expectation(appeal_finance_deposit_request(
        &auth.provider.account,
        &auth.buyer.account,
        Some(&auth.provider.account),
    ))
    .expect("valid appeal deposit expectation");
    let policy = baseline_appeal_finance_runtime_policy();
    let verdict = AppealVerdict::Frivolous;
    let panel_size = policy.settlement().default_panel_size();
    let breakdown = policy
        .settlement()
        .settle(expected.deposit_xor.clone(), panel_size, verdict)
        .expect("valid baseline settlement");
    let context = AppealFinanceSettlementOutboxContextV1 {
        version: APPEAL_FINANCE_SETTLEMENT_OUTBOX_CONTEXT_VERSION_V1,
        policy_digest: policy.policy_digest,
        settlement: AppealFinanceSettlementSnapshotV1::from_policy_and_breakdown(
            &policy, &breakdown,
        ),
        expected: expected.clone(),
        outcome: verdict.to_string(),
        panel_size,
    };
    let encoded = norito::to_bytes(&context).expect("encode settlement context");
    assert_eq!(
        decode_appeal_finance_outbox_context(&encoded),
        Some(context.clone())
    );

    let drawdown_xor = breakdown
        .treasury_xor
        .checked_add(&breakdown.held_xor)
        .expect("bounded drawdown amount");
    let operation = AppealFinanceOperationV1::Drawdown(DrawdownAssetLock::new(
        expected.escrow_id,
        drawdown_xor,
        expected.deposit_xor.clone(),
    ));
    let mut expected_record = appeal_finance_deposit_status_record(
        expected.payer_account.clone(),
        Some(expected.destination_account.clone()),
        expected.release_authority_account.clone(),
    );
    expected_record.id = expected.escrow_id;
    expected_record.asset_definition = expected.asset_definition_id.clone();
    expected_record.amount = expected.deposit_xor.clone();
    expected_record.remaining_amount = expected.deposit_xor.clone();
    expected_record.expires_at_ms = expected.expires_at_ms;
    expected_record.evidence_hashes = expected.evidence_hashes.clone();
    let mut request = AppealFinanceTransactionSigningRequestV1 {
        operation_id: [0xA1; 32],
        chain_id: ChainId::from("appeal-finance-policy-rotation-test"),
        authority: auth.provider.account.clone(),
        operation,
        expected_record: Some(expected_record.clone()),
        reconciliation_context: encoded,
        baseline_finalized_cursor: AppealFinanceFinalizedCursorV1 {
            height: 1,
            block_hash: [0xA2; 32],
        },
    };
    assert_eq!(
        appeal_finance_outbox_policy_status(&request, &policy),
        AppealFinanceOutboxPolicyStatusV1::Active
    );
    let drawdown_post = appeal_finance_exact_applied_post_record(&request, 41)
        .expect("derive exact committed drawdown post-state");
    assert_eq!(drawdown_post.remaining_amount, breakdown.refund_xor);
    assert_eq!(drawdown_post.status, AssetEscrowStatus::Locked);
    assert_eq!(drawdown_post.closed_at_ms, None);

    let mut rotated = iroha_config::parameters::actual::SorafsAppealFinanceSettlement::default();
    rotated.pricing.version = "baseline-rotated-v2".to_owned();
    let rotated = AppealFinanceRuntimePolicy::from_config(&rotated).expect("valid rotated policy");
    assert_eq!(
        appeal_finance_outbox_policy_status(&request, &rotated),
        AppealFinanceOutboxPolicyStatusV1::Superseded
    );

    expected_record.remaining_amount = breakdown.refund_xor.clone();
    request.operation = AppealFinanceOperationV1::Cancel(CancelAssetLock::new(
        expected.escrow_id,
        expected_record.remaining_amount.clone(),
    ));
    request.authority = expected.payer_account.clone();
    request.expected_record = Some(expected_record);
    assert_eq!(
        appeal_finance_outbox_policy_status(&request, &rotated),
        AppealFinanceOutboxPolicyStatusV1::Grandfathered
    );
    let cancel_post = appeal_finance_exact_applied_post_record(&request, 42)
        .expect("derive exact committed cancellation post-state");
    assert!(cancel_post.remaining_amount.is_zero());
    assert_eq!(cancel_post.status, AssetEscrowStatus::Cancelled);
    assert_eq!(cancel_post.closed_at_ms, Some(42));

    let refund_only_verdict = AppealVerdict::Decision(AppealDecision::Overturn);
    let refund_only = policy
        .settlement()
        .settle(
            expected.deposit_xor.clone(),
            panel_size,
            refund_only_verdict,
        )
        .expect("valid refund-only settlement");
    assert_eq!(refund_only.refund_xor, expected.deposit_xor);
    assert!(refund_only.treasury_xor.is_zero());
    assert!(refund_only.held_xor.is_zero());
    let refund_only_context = AppealFinanceSettlementOutboxContextV1 {
        version: APPEAL_FINANCE_SETTLEMENT_OUTBOX_CONTEXT_VERSION_V1,
        policy_digest: policy.policy_digest,
        settlement: AppealFinanceSettlementSnapshotV1::from_policy_and_breakdown(
            &policy,
            &refund_only,
        ),
        expected: expected.clone(),
        outcome: refund_only_verdict.to_string(),
        panel_size,
    };
    request.reconciliation_context =
        norito::to_bytes(&refund_only_context).expect("encode refund-only settlement context");
    let mut refund_only_record = request
        .expected_record
        .clone()
        .expect("cancel pre-operation record");
    refund_only_record.remaining_amount = expected.deposit_xor.clone();
    request.operation = AppealFinanceOperationV1::Cancel(CancelAssetLock::new(
        expected.escrow_id,
        refund_only_record.remaining_amount.clone(),
    ));
    request.expected_record = Some(refund_only_record);
    assert_eq!(
        appeal_finance_outbox_policy_status(&request, &rotated),
        AppealFinanceOutboxPolicyStatusV1::Grandfathered,
        "a validated refund-only cancellation must not strand custody on policy rotation"
    );

    let mut tampered = context;
    tampered.settlement.refund_xor = tampered
        .settlement
        .refund_xor
        .checked_add(&Quantity::from(1_u32))
        .expect("bounded tampered refund");
    request.reconciliation_context =
        norito::to_bytes(&tampered).expect("encode tampered settlement context");
    assert_eq!(
        appeal_finance_outbox_policy_status(&request, &policy),
        AppealFinanceOutboxPolicyStatusV1::InvalidContext
    );
}

#[test]
fn appeal_finance_deposit_rejects_non_governed_asset_definition() {
    let auth = orderbook_auth_fixture();
    let mut request = appeal_finance_deposit_request(
        &auth.provider.account,
        &auth.buyer.account,
        Some(&auth.provider.account),
    );
    request.asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("xor", "universal").expect("domain id"),
        "other".parse().expect("asset definition name"),
    )
    .to_string();
    let error = appeal_finance_deposit_expectation(request)
        .expect_err("caller-selected appeal asset must be rejected");
    assert!(error.contains("must equal governed asset"));
}

#[test]
fn appeal_finance_asset_readiness_requires_exact_ledger_scale() {
    let missing = mk_app_state_for_tests();
    let missing_readiness =
        appeal_finance_asset_readiness(&missing, &missing.sorafs_appeal_finance_policy);
    assert!(!missing_readiness.ready);
    assert_eq!(missing_readiness.status, "asset_definition_missing");

    let auth = orderbook_auth_fixture();
    let policy = baseline_appeal_finance_runtime_policy();
    let scale_mismatch =
        mk_app_state_for_tests_with_world(appeal_finance_asset_lock_world_with_scale(
            &auth,
            &policy.asset_definition_id,
            policy.asset_scale.saturating_sub(1).into(),
        ));
    let mismatch_readiness = appeal_finance_asset_readiness(
        &scale_mismatch,
        &scale_mismatch.sorafs_appeal_finance_policy,
    );
    assert!(!mismatch_readiness.ready);
    assert_eq!(mismatch_readiness.status, "asset_scale_mismatch");
    assert_eq!(mismatch_readiness.observed_scale, Some(8));

    let (ready, _temp_dir) =
        sorafs_app_state_with_appeal_finance_asset_lock_world(&auth, &policy.asset_definition_id);
    let ready_readiness =
        appeal_finance_asset_readiness(&ready, &ready.sorafs_appeal_finance_policy);
    assert!(ready_readiness.ready);
    assert_eq!(ready_readiness.observed_scale, Some(9));
}

#[test]
fn appeal_finance_request_dtos_enforce_xor_scale_at_json_boundary() {
    macro_rules! assert_nominal_xor_wire {
        ($ty:ty, $valid:expr, $invalid:expr) => {{
            let decoded: $ty =
                json::from_slice($valid.as_bytes()).expect("decode canonical XOR request");
            assert_eq!(decoded.deposit_xor.to_string(), "0.000000001");
            let encoded = json::to_vec(&decoded).expect("re-encode canonical XOR request");
            let value: Value = json::from_slice(&encoded).expect("decode re-encoded XOR request");
            assert_eq!(value.get("deposit_xor").json_str(), Some("0.000000001"));
            assert!(
                json::from_slice::<$ty>($invalid.as_bytes()).is_err(),
                "scale-ten XOR request must fail during JSON decoding"
            );
        }};
    }

    assert_nominal_xor_wire!(
        AppealFinanceSettleRequestDto,
        r#"{"deposit_xor":"0.000000001","outcome":"overturn","panel_size":7}"#,
        r#"{"deposit_xor":"0.0000000001","outcome":"overturn","panel_size":7}"#
    );
    assert_nominal_xor_wire!(
        AppealFinanceDisburseRequestDto,
        r#"{"deposit_xor":"0.000000001","outcome":"overturn","refund_account":"refund","treasury_account":"treasury","escrow_account":"escrow","juror_ids":[],"no_show_account_ids":[],"panel_size":7}"#,
        r#"{"deposit_xor":"0.0000000001","outcome":"overturn","refund_account":"refund","treasury_account":"treasury","escrow_account":"escrow","juror_ids":[],"no_show_account_ids":[],"panel_size":7}"#
    );
    assert_nominal_xor_wire!(
        AppealFinanceDepositRequestDto,
        r#"{"case_id":"case","round_id":"round","payer_account":"payer","destination_account":"destination","release_authority_account":null,"asset_definition_id":"xor","deposit_xor":"0.000000001","expires_at_ms":null,"idempotency_key":"attempt","evidence_hashes_hex":[]}"#,
        r#"{"case_id":"case","round_id":"round","payer_account":"payer","destination_account":"destination","release_authority_account":null,"asset_definition_id":"xor","deposit_xor":"0.0000000001","expires_at_ms":null,"idempotency_key":"attempt","evidence_hashes_hex":[]}"#
    );
    assert_nominal_xor_wire!(
        AppealFinanceDepositConfirmRequestDto,
        r#"{"escrow_id_hex":"escrow","case_id":"case","round_id":"round","payer_account":"payer","destination_account":"destination","release_authority_account":null,"asset_definition_id":"xor","deposit_xor":"0.000000001","expires_at_ms":null,"idempotency_key":"attempt","evidence_hashes_hex":[]}"#,
        r#"{"escrow_id_hex":"escrow","case_id":"case","round_id":"round","payer_account":"payer","destination_account":"destination","release_authority_account":null,"asset_definition_id":"xor","deposit_xor":"0.0000000001","expires_at_ms":null,"idempotency_key":"attempt","evidence_hashes_hex":[]}"#
    );
}

#[tokio::test]
async fn appeal_finance_deposit_endpoint_durably_enqueues_open_asset_lock() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (mut app, _temp_dir) =
        sorafs_app_state_with_appeal_finance_asset_lock_world(&auth, &expected.asset_definition_id);
    configure_appeal_finance_settlement_submitter(&mut app, &auth.provider);
    seed_empty_appeal_finance_finalized_block(&app);
    let asset_definition_id = request.asset_definition_id.clone();
    let destination_account = request.destination_account.clone();
    let release_authority_account = request
        .release_authority_account
        .clone()
        .expect("release authority fixture");
    let expires_at_ms = request.expires_at_ms;
    let body = appeal_finance_deposit_body(request);
    let replay_body = body.clone();

    let response = post_appeal_finance_deposit(app.clone(), &auth.provider, body).await;

    let value = accepted_json(response, "collect deposit submission body").await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.appeal_finance.deposit_submission.v1"),
            ("status", "durably_enqueued"),
            ("ledger_mutation", "durable_finalized_ledger_forwarder"),
        ],
    );
    assert_hex_32(
        value
            .get("operation_id_hex")
            .json_str()
            .expect("durable operation id"),
    );
    assert!(value.get("tx_instructions").is_none());
    let payer_account = auth.provider.account.to_string();
    assert_json_str_fields(
        &value,
        &[
            ("payer_account", payer_account.as_str()),
            ("asset_definition_id", asset_definition_id.as_str()),
            ("destination_account", destination_account.as_str()),
            (
                "release_authority_account",
                release_authority_account.as_str(),
            ),
        ],
    );
    assert_eq!(value.get("expires_at_ms").json_u64(), expires_at_ms);
    assert_eq!(value.get("deposit_xor").json_str(), Some("420"));
    let submitter = app
        .sorafs_appeal_settlement_submitter
        .as_ref()
        .expect("test submitter");
    let pending = submitter
        .forwarder
        .pending_after(None, 8)
        .expect("durable pending deposit");
    assert_eq!(pending.len(), 1);
    let retained = submitter
        .forwarder
        .operation_for_reconciliation(pending[0].operation_id)
        .expect("retained open operation");
    let sorafs_node::appeal_finance_transaction_forwarder::AppealFinanceOperationV1::Open(open) =
        retained.operation
    else {
        panic!("retained operation must be OpenAssetLock");
    };
    assert_eq!(open.amount.to_string(), "420");
    assert_eq!(open.asset_definition.to_string(), asset_definition_id);
    assert_eq!(open.destination.to_string(), destination_account);
    assert_eq!(
        open.release_authority
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some(release_authority_account.as_str())
    );
    assert_eq!(open.expires_at_ms, expires_at_ms);
    assert_eq!(open.evidence_hashes.len(), 1);
    let escrow_id_hex = expected.escrow_id.as_hash().to_string();
    assert_value_str(&value, "escrow_id_hex", escrow_id_hex.as_str());

    let replay = post_appeal_finance_deposit(app.clone(), &auth.provider, replay_body).await;
    let replay_value = accepted_json(replay, "collect replay response").await;
    assert_value_str(&replay_value, "status", "already_durably_enqueued");
    assert_eq!(
        replay_value.get("operation_id_hex").json_str(),
        value.get("operation_id_hex").json_str()
    );
}

#[test]
fn appeal_finance_deposit_visibility_is_limited_to_participants() {
    let auth = orderbook_auth_fixture();
    let release_authority = AccountId::new(checked_test_keypair(0x7A).public_key().clone());
    let record = appeal_finance_deposit_status_record(
        auth.provider.account.clone(),
        Some(auth.buyer.account.clone()),
        Some(release_authority.clone()),
    );

    assert!(appeal_finance_deposit_record_visible_to(
        &record,
        &auth.provider.account
    ));
    assert!(appeal_finance_deposit_record_visible_to(
        &record,
        &auth.buyer.account
    ));
    assert!(appeal_finance_deposit_record_visible_to(
        &record,
        &release_authority
    ));
    let outsider = AccountId::new(checked_test_keypair(0x7B).public_key().clone());
    assert!(!appeal_finance_deposit_record_visible_to(
        &record, &outsider
    ));
}

#[test]
fn appeal_finance_deposit_confirmation_detects_runtime_mismatches() {
    let (auth, _request, expected) = appeal_finance_deposit_fixture();
    let mut record = appeal_finance_deposit_status_record(
        auth.provider.account.clone(),
        Some(auth.buyer.account.clone()),
        Some(auth.provider.account.clone()),
    );
    record.id = expected.escrow_id;
    record.asset_definition = expected.asset_definition_id.clone();
    record.evidence_hashes = expected.evidence_hashes.clone();
    record.status = AssetEscrowStatus::DrawnDown;
    record.remaining_amount = iroha_primitives::numeric::Quantity::zero();

    let mismatches = appeal_finance_deposit_confirmation_mismatches(&expected, &record);

    assert!(mismatches.iter().any(|item| item.contains("locked")));
    assert!(
        mismatches
            .iter()
            .any(|item| item.contains("remaining_amount"))
    );
}

#[test]
fn asset_escrow_kind_labels_cover_the_closed_enum() {
    assert_eq!(
        asset_escrow_kind_label(AssetEscrowKind::Marketplace),
        "marketplace"
    );
    assert_eq!(asset_escrow_kind_label(AssetEscrowKind::Lock), "lock");
    assert_eq!(
        asset_escrow_kind_label(AssetEscrowKind::Conditional),
        "conditional"
    );
}

#[test]
fn appeal_finance_deposit_status_json_renders_native_asset_lock_record() {
    let auth = orderbook_auth_fixture();
    let release_authority = AccountId::new(checked_test_keypair(0x7A).public_key().clone());
    let record = appeal_finance_deposit_status_record(
        auth.provider.account.clone(),
        Some(auth.buyer.account.clone()),
        Some(release_authority.clone()),
    );

    let value = appeal_finance_deposit_status_json(&record);

    assert_schema(&value, "sorafs.appeal_finance.deposit_status.v1");
    let escrow_id_hex = record.id.as_hash().to_string();
    assert_value_str(&value, "escrow_id_hex", escrow_id_hex.as_str());
    let seller_account = auth.provider.account.to_string();
    assert_value_str(&value, "seller_account", seller_account.as_str());
    let buyer_account = auth.buyer.account.to_string();
    assert_value_str(&value, "buyer_account", buyer_account.as_str());
    assert_eq!(value.get("lifecycle_status").json_str(), Some("locked"));
    assert_eq!(value.get("kind").json_str(), Some("lock"));
    let release_authority_account = release_authority.to_string();
    assert_value_str(
        &value,
        "release_authority",
        release_authority_account.as_str(),
    );
    assert_value_u64(&value, "expires_at_ms", 1_800_086_400_000);
    assert_eq!(value.get("amount").json_str(), Some("420"));
    assert_value_array_len(&value, "evidence_hashes_hex", 1);
}

#[tokio::test]
async fn appeal_finance_deposit_status_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, _auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let escrow_id_hex = Hash::new("missing deposit status").to_string();

    let response = handle_get_sorafs_appeal_finance_deposit(
        State(app),
        HeaderMap::new(),
        Method::GET,
        format!("{APPEAL_FINANCE_ROUTE_DEPOSITS}/{escrow_id_hex}")
            .parse()
            .expect("deposit status uri"),
        Path(escrow_id_hex),
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn appeal_finance_deposit_status_endpoint_returns_not_found_for_absent_escrow() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let escrow_id_hex = Hash::new("missing deposit status").to_string();

    let response = get_appeal_finance_deposit(app, &auth.provider, &escrow_id_hex).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn appeal_finance_deposit_confirm_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let request = appeal_finance_deposit_request(
        &auth.provider.account,
        &auth.buyer.account,
        Some(&auth.provider.account),
    );
    let expected =
        appeal_finance_deposit_expectation(request.clone()).expect("valid deposit expectation");
    let body = appeal_finance_deposit_confirm_body(appeal_finance_deposit_confirm_request(
        &request,
        expected.escrow_id.as_hash().to_string(),
    ));

    let response = handle_post_sorafs_appeal_finance_deposit_confirm(
        State(app),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSIT_CONFIRM),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn appeal_finance_deposit_confirm_endpoint_confirms_runtime_asset_lock() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    let body = appeal_finance_deposit_confirm_body(appeal_finance_deposit_confirm_request(
        &request,
        expected.escrow_id.as_hash().to_string(),
    ));

    let response = post_appeal_finance_deposit_confirm(app, &auth.provider, body).await;

    let value = ok_json(response, "collect deposit confirmation body").await;
    assert_schema(&value, "sorafs.appeal_finance.deposit_confirmation.v1");
    assert_eq!(value.get("confirmed").json_bool(), Some(true));
    assert_eq!(value.get("status").json_str(), Some("confirmed"));
    assert_json_path_str(&value, &["ledger_record", "lifecycle_status"], "locked");
}

#[tokio::test]
async fn appeal_finance_deposit_settle_endpoint_returns_plan_without_signing_payloads() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "frivolous");

    let response = post_appeal_finance_deposit_settle(app, &auth.provider, body).await;

    let value = ok_json(response, "collect deposit settlement execution body").await;
    assert_schema(
        &value,
        "sorafs.appeal_finance.deposit_settlement_execution.v1",
    );
    assert_eq!(value.get("status").json_str(), Some("plan_only"));
    assert_eq!(value.get("ledger_mutation").json_str(), Some("none"));
    assert_eq!(value.get("drawdown_xor").json_str(), Some("210"));
    assert_eq!(value.get("cancel_refund_xor").json_str(), Some("210"));
    assert_value_bool(&value, "requires_multiple_authorities", false);
    let steps = value
        .get("tx_steps")
        .json_array()
        .expect("settlement tx steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(
        steps[0].get("action").json_str(),
        Some("drawdown_non_refund")
    );
    assert_eq!(steps[1].get("action").json_str(), Some("cancel_refund"));
    assert!(
        steps
            .iter()
            .all(|step| { step.get("wire_id").is_none() && step.get("payload_hex").is_none() })
    );
}

#[tokio::test]
async fn appeal_finance_deposit_settle_endpoint_builds_refund_only_cancel() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "overturn");

    let response = post_appeal_finance_deposit_settle(app, &auth.provider, body).await;

    let value = ok_json(response, "collect refund-only settlement body").await;
    assert_eq!(value.get("drawdown_xor").json_str(), Some("0"));
    assert_eq!(value.get("cancel_refund_xor").json_str(), Some("420"));
    let steps = value
        .get("tx_steps")
        .json_array()
        .expect("refund-only settlement tx steps");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].get("action").json_str(), Some("cancel_refund"));
}

#[tokio::test]
async fn appeal_finance_deposit_submit_settlement_endpoint_queues_next_step() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (mut app, _temp_dir) =
        sorafs_app_state_with_appeal_finance_asset_lock_world(&auth, &expected.asset_definition_id);
    configure_appeal_finance_settlement_submitter(&mut app, &auth.provider);
    seed_appeal_finance_asset_lock(&app, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "frivolous");

    let response = post_appeal_finance_deposit_submit_settlement(app, &auth.provider, body).await;

    let value = accepted_json(response, "collect settlement submission body").await;
    assert_eq!(value.get("status").json_str(), Some("durably_enqueued"));
    assert_eq!(value.get("configured_signer_count").json_u64(), Some(1));
    let operation_id = value
        .get("operation_id_hex")
        .json_str()
        .expect("durable operation id");
    assert_hex_32(operation_id);
    assert_eq!(value.get("tx_hash_hex").json_str(), None);
    let step = value
        .get("submitted_step")
        .json_object()
        .expect("submitted step");
    assert_eq!(step.get("action").json_str(), Some("drawdown_non_refund"));
    let provider_account = auth.provider.account.to_string();
    assert_map_str(&step, "required_authority", provider_account.as_str());
    let reconciliation = value
        .get("reconciliation")
        .expect("submission reconciliation");
    assert_value_str(&reconciliation, "status", "pending_forwarder_submission");
    assert_appeal_finance_reconciliation_digest_hex(reconciliation);
    let receipt = value
        .get("settlement_receipt")
        .json_object()
        .expect("settlement receipt state");
    assert_map_str(&receipt, "publication_status", "awaiting_finalized_commit");
}

#[test]
fn appeal_finance_settlement_submission_advances_after_partial_drawdown() {
    let (auth, _request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    let record = || {
        app.state
            .world_view()
            .asset_escrows()
            .get(&expected.escrow_id)
            .cloned()
            .expect("appeal deposit record")
    };
    let next_step = || -> Result<Option<(String, String)>, String> {
        let current = record();
        let policy = baseline_appeal_finance_runtime_policy();
        let config = policy.settlement();
        let deposit_xor =
            parse_appeal_quantity_literal("deposit_xor", &expected.deposit_xor.to_string())
                .map_err(|error| error.to_string())?;
        let verdict = appeal_verdict_from_request("frivolous")?;
        let breakdown = config
            .settle(deposit_xor, 7, verdict)
            .map_err(|error| error.to_string())?;
        let reconciliation = appeal_finance_deposit_settlement_reconciliation(
            &expected, &current, &policy, verdict, 7, &breakdown,
        )?;
        let execution =
            appeal_finance_deposit_settlement_execution(&expected, &current, &breakdown)?;
        let action =
            appeal_finance_deposit_next_settlement_submission_step(&reconciliation, &execution)
                .map(|step| step.action.to_owned());
        Ok(action.map(|action| (action, reconciliation.reconciliation_digest_hex)))
    };

    let (first_action, first_reconciliation_digest) = next_step()
        .expect("initial settlement step")
        .expect("initial settlement step is pending");
    assert_eq!(first_action, "drawdown_non_refund");

    drawdown_appeal_finance_asset_lock(
        &app,
        &expected,
        &auth.provider.account,
        iroha_primitives::numeric::Quantity::from_str("210.0").expect("drawdown amount quantity"),
        2,
    );
    let (follow_up_action, follow_up_reconciliation_digest) = next_step()
        .expect("follow-up settlement step")
        .expect("refund settlement step is pending");
    assert_eq!(follow_up_action, "cancel_refund");
    assert_ne!(first_reconciliation_digest, follow_up_reconciliation_digest);

    cancel_appeal_finance_asset_lock(&app, &expected, &auth.provider.account, 3);
    assert!(next_step().expect("settled submission state").is_none());
}

#[tokio::test]
async fn appeal_finance_deposit_submit_settlement_never_publishes_before_finalization() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (mut app, temp_dir) = sorafs_app_state_with_appeal_finance_asset_lock_world_and_governance(
        &auth,
        &expected.asset_definition_id,
    );
    configure_appeal_finance_settlement_submitter(&mut app, &auth.provider);
    seed_appeal_finance_asset_lock(&app, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "frivolous");

    let response = post_appeal_finance_deposit_submit_settlement(app, &auth.provider, body).await;

    let value = accepted_json(response, "collect settlement submission body").await;
    let receipt_status = value
        .get("settlement_receipt")
        .json_object()
        .expect("settlement receipt response");
    assert_map_str(
        &receipt_status,
        "publication_status",
        "awaiting_finalized_commit",
    );
    assert_eq!(receipt_status.get("tx_hash_hex").json_str(), None);

    let governance_dir = temp_dir.path().join("governance");
    let index_path = governance_dir.join(GOVERNANCE_DAG_PUBLISH_INDEX_FILE);
    if index_path.exists() {
        let index_bytes = fs::read(index_path).expect("publish index");
        let index: Value = norito::json::from_slice(&index_bytes).expect("publish index json");
        assert!(
            json_path(
                &index,
                &["by_payload_kind", "appeal_finance_settlement_receipt"]
            )
            .json_array()
            .is_none_or(Vec::is_empty)
        );
    }
    let receipt_dir = governance_dir
        .join("appeals")
        .join("finance")
        .join("settlement-receipts")
        .join("case-42");
    assert!(!receipt_dir.exists());
}

#[tokio::test]
async fn appeal_finance_deposit_submit_settlement_endpoint_reports_missing_submitter() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "frivolous");

    let response = post_appeal_finance_deposit_submit_settlement(app, &auth.provider, body).await;

    let value = assert_json_response(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        "collect missing submitter body",
    )
    .await;
    assert_value_str(&value, "status", "submitter_not_configured");
    assert_eq!(value.get("tx_hash_hex").json_str(), None);
    let step = value
        .get("submitted_step")
        .json_object()
        .expect("pending submitter step");
    let provider_account = auth.provider.account.to_string();
    assert_map_str(&step, "required_authority", provider_account.as_str());
}
