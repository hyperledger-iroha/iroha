#[cfg(feature = "telemetry")]
#[tokio::test]
async fn chunk_range_records_metrics() {
    let context = token_test_context();
    let manifest = context.manifest();
    let chunk_record = manifest.chunk(0).expect("chunk record");
    let chunk_digest_hex = hex::encode(chunk_record.digest);
    let token_base64 = issue_token_base64(&context, TokenOverrides::default()).await;

    let (car_requests_before, car_bytes_before, chunk_requests_before, chunk_bytes_before) = {
        let metrics = context.app.telemetry.metrics().await;
        let car_requests = metrics
            .torii_sorafs_chunk_range_requests_total
            .with_label_values(&[TELEMETRY_ENDPOINT_CAR_RANGE, "206"])
            .get();
        let car_bytes = metrics
            .torii_sorafs_chunk_range_bytes_total
            .with_label_values(&[TELEMETRY_ENDPOINT_CAR_RANGE])
            .get();
        let chunk_requests = metrics
            .torii_sorafs_chunk_range_requests_total
            .with_label_values(&[TELEMETRY_ENDPOINT_CHUNK, "200"])
            .get();
        let chunk_bytes = metrics
            .torii_sorafs_chunk_range_bytes_total
            .with_label_values(&[TELEMETRY_ENDPOINT_CHUNK])
            .get();
        (car_requests, car_bytes, chunk_requests, chunk_bytes)
    };

    let end = manifest.content_length().saturating_sub(1);
    let mut range_headers =
        base_car_range_headers(manifest.chunk_profile_handle(), 0, end, "nonce-download");
    insert_stream_token_header(&mut range_headers, &token_base64);
    insert_alias_proof_headers(&mut range_headers, "alias/test");

    let car_response = handle_get_sorafs_storage_car_range(
        State(context.app.clone()),
        Path(context.manifest_id_hex.clone()),
        range_headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8080))),
    )
    .await;
    assert_eq!(car_response.status(), StatusCode::PARTIAL_CONTENT);
    let car_body_bytes = collect_body_bytes(car_response.into_body(), "car range body").await;
    let car_payload_len = car_body_bytes.len() as u64;

    let mut chunk_headers = base_chunk_headers(manifest.chunk_profile_handle(), "nonce-chunk");
    insert_stream_token_header(&mut chunk_headers, &token_base64);
    insert_alias_proof_headers(&mut chunk_headers, "alias/test");

    let chunk_response = handle_get_sorafs_storage_chunk(
        State(context.app.clone()),
        Path((context.manifest_id_hex.clone(), chunk_digest_hex)),
        chunk_headers,
        ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 8083))),
    )
    .await;
    assert_eq!(chunk_response.status(), StatusCode::OK);
    let chunk_body_bytes = collect_body_bytes(chunk_response.into_body(), "chunk body").await;
    let chunk_payload_len = chunk_body_bytes.len() as u64;

    let metrics_after = context.app.telemetry.metrics().await;
    let car_requests_after = metrics_after
        .torii_sorafs_chunk_range_requests_total
        .with_label_values(&[TELEMETRY_ENDPOINT_CAR_RANGE, "206"])
        .get();
    let car_bytes_after = metrics_after
        .torii_sorafs_chunk_range_bytes_total
        .with_label_values(&[TELEMETRY_ENDPOINT_CAR_RANGE])
        .get();
    let chunk_requests_after = metrics_after
        .torii_sorafs_chunk_range_requests_total
        .with_label_values(&[TELEMETRY_ENDPOINT_CHUNK, "200"])
        .get();
    let chunk_bytes_after = metrics_after
        .torii_sorafs_chunk_range_bytes_total
        .with_label_values(&[TELEMETRY_ENDPOINT_CHUNK])
        .get();

    assert_eq!(car_requests_after, car_requests_before + 1);
    assert_eq!(car_bytes_after, car_bytes_before + car_payload_len);
    assert_eq!(chunk_requests_after, chunk_requests_before + 1);
    assert_eq!(chunk_bytes_after, chunk_bytes_before + chunk_payload_len);
}

#[tokio::test]
async fn stream_token_enforces_concurrency_budget() {
    let payload = vec![0xEE; 128 * 1024];
    let context = token_test_context_with_payload(payload);
    let manifest = context.manifest();
    let overrides = TokenOverrides {
        max_streams: Some(1),
        ..TokenOverrides::default()
    };
    let token_base64 = issue_token_base64(&context, overrides).await;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_STREAM_TOKEN),
        header_value(&token_base64, "X-SoraFS-Stream-Token"),
    );

    let requested_bytes = manifest.content_length();
    let route = enforcement_route(requested_bytes);
    let (first_guard, _) = enforce_stream_token_for_request(
        &context.app,
        &headers,
        &manifest,
        "test-concurrency-nonce-1",
        route,
    )
    .expect("first request permitted");
    assert!(
        first_guard.has_permit(),
        "finite limit should produce a concurrency permit"
    );

    let second = enforce_stream_token_for_request(
        &context.app,
        &headers,
        &manifest,
        "test-concurrency-nonce-2",
        route,
    )
    .expect_err("second request must be rejected while guard held");
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);

    drop(first_guard);

    let (retry_guard, _) = enforce_stream_token_for_request(
        &context.app,
        &headers,
        &manifest,
        "test-concurrency-nonce-3",
        route,
    )
    .expect("request should succeed after guard dropped");
    assert!(
        retry_guard.has_permit(),
        "finite limit should produce a concurrency permit"
    );
    drop(retry_guard);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn provider_advert_updates_range_capability_gauge() {
    let fixture = make_signed_advert();
    let app = app_state_with_cache(&fixture);
    let advert_bytes =
        Bytes::from(norito::to_bytes(fixture.advert()).expect("serialize provider advert"));
    let response = handle_post_sorafs_provider_advert(State(app.clone()), advert_bytes).await;
    assert_eq!(response.status(), StatusCode::OK);

    let metrics = app.telemetry.metrics().await;
    assert_eq!(
        metrics
            .torii_sorafs_provider_range_capability_total
            .with_label_values(&[RANGE_CAPABILITY_FEATURE_PROVIDERS])
            .get(),
        1,
        "provider capability gauge reflects stored advert count"
    );
    assert_eq!(
        metrics
            .torii_sorafs_provider_range_capability_total
            .with_label_values(&[RANGE_CAPABILITY_FEATURE_SPARSE])
            .get(),
        1,
        "sparse offsets support is recorded"
    );
    assert_eq!(
        metrics
            .torii_sorafs_provider_range_capability_total
            .with_label_values(&[RANGE_CAPABILITY_FEATURE_ALIGNMENT])
            .get(),
        0,
        "alignment requirement gauge remains zero when not requested"
    );
    assert_eq!(
        metrics
            .torii_sorafs_provider_range_capability_total
            .with_label_values(&[RANGE_CAPABILITY_FEATURE_MERKLE])
            .get(),
        1,
        "merkle proof support is recorded"
    );
    assert_eq!(
        metrics
            .torii_sorafs_provider_range_capability_total
            .with_label_values(&[RANGE_CAPABILITY_FEATURE_STREAM_BUDGET])
            .get(),
        1,
        "stream budget availability is recorded"
    );
    assert_eq!(
        metrics
            .torii_sorafs_provider_range_capability_total
            .with_label_values(&[RANGE_CAPABILITY_FEATURE_TRANSPORT_HINTS])
            .get(),
        1,
        "transport hints presence is recorded"
    );
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn stream_token_records_range_fetch_throttle_metrics() {
    let payload = vec![0xDD; 64 * 1024];
    let context = token_test_context_with_payload(payload);
    let manifest = context.manifest();
    let requested_bytes = manifest.content_length();

    let baseline_metrics = context.app.telemetry.metrics().await;
    let baseline_concurrency = baseline_metrics
        .torii_sorafs_range_fetch_concurrency_current
        .get();
    let baseline_quota = baseline_metrics
        .torii_sorafs_range_fetch_throttle_events_total
        .with_label_values(&[RANGE_THROTTLE_REASON_QUOTA])
        .get();
    let baseline_byte_rate = baseline_metrics
        .torii_sorafs_range_fetch_throttle_events_total
        .with_label_values(&[RANGE_THROTTLE_REASON_BYTE_RATE])
        .get();

    assert_eq!(baseline_concurrency, 0, "no active streams on baseline");

    // Quota throttle
    let overrides_quota = TokenOverrides {
        requests_per_minute: Some(1),
        max_streams: Some(4),
        ..TokenOverrides::default()
    };
    let token_quota = issue_token_base64(&context, overrides_quota).await;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_STREAM_TOKEN),
        header_value(&token_quota, "X-SoraFS-Stream-Token"),
    );

    let route = enforcement_route(requested_bytes);
    let (quota_guard, _) = enforce_stream_token_for_request(
        &context.app,
        &headers,
        &manifest,
        "test-quota-nonce-1",
        route,
    )
    .expect("first quota request permitted");
    drop(quota_guard);

    let quota_retry = enforce_stream_token_for_request(
        &context.app,
        &headers,
        &manifest,
        "test-quota-nonce-2",
        route,
    )
    .expect_err("quota enforcement should reject second request");
    assert_eq!(quota_retry.status(), StatusCode::TOO_MANY_REQUESTS);

    let quota_metrics = context.app.telemetry.metrics().await;
    assert_eq!(
        quota_metrics
            .torii_sorafs_range_fetch_throttle_events_total
            .with_label_values(&[RANGE_THROTTLE_REASON_QUOTA])
            .get(),
        baseline_quota + 1,
        "quota throttle counter increments"
    );

    // Byte-rate throttle
    let overrides_rate = TokenOverrides {
        rate_limit_bytes: Some(requested_bytes.saturating_sub(1)),
        max_streams: Some(4),
        ..TokenOverrides::default()
    };
    let token_rate = issue_token_base64(&context, overrides_rate).await;
    let mut rate_headers = HeaderMap::new();
    rate_headers.insert(
        header::HeaderName::from_static(HEADER_SORA_STREAM_TOKEN),
        header_value(&token_rate, "X-SoraFS-Stream-Token"),
    );

    let rate_error = enforce_stream_token_for_request(
        &context.app,
        &rate_headers,
        &manifest,
        "test-rate-nonce",
        route,
    )
    .expect_err("rate limit should reject oversized fetch");
    assert_eq!(rate_error.status(), StatusCode::TOO_MANY_REQUESTS);

    let final_metrics = context.app.telemetry.metrics().await;
    assert_eq!(
        final_metrics
            .torii_sorafs_range_fetch_throttle_events_total
            .with_label_values(&[RANGE_THROTTLE_REASON_BYTE_RATE])
            .get(),
        baseline_byte_rate + 1,
        "byte-rate throttle counter increments"
    );
    assert_eq!(
        final_metrics
            .torii_sorafs_range_fetch_concurrency_current
            .get(),
        0,
        "concurrency gauge returns to zero after throttled requests"
    );
}
const TTL_SECS: u64 = 3_600;

#[derive(Clone)]
struct ProviderFixture {
    advert: ProviderAdvertV1,
    envelope: ProviderAdmissionEnvelopeV1,
}

impl ProviderFixture {
    fn advert(&self) -> &ProviderAdvertV1 {
        &self.advert
    }

    fn provider_id(&self) -> [u8; 32] {
        self.advert.body.provider_id
    }

    fn issued_at(&self) -> u64 {
        self.advert.issued_at
    }

    fn expires_at(&self) -> u64 {
        self.advert.expires_at
    }
}

fn fixture_admission_registry<'a, I>(envelopes: I) -> AdmissionRegistry
where
    I: IntoIterator<Item = &'a ProviderAdmissionEnvelopeV1>,
{
    let envelopes = envelopes.into_iter().cloned().collect::<Vec<_>>();
    let trusted_signers = envelopes
        .iter()
        .flat_map(|envelope| {
            envelope
                .council_signatures
                .iter()
                .map(|signature| signature.signer)
        })
        .collect::<HashSet<_>>();
    let policy = ProviderAdmissionCouncilPolicy::new(trusted_signers, 1)
        .expect("fixture admission council policy");
    AdmissionRegistry::from_envelopes(policy, envelopes).expect("fixture envelopes validate")
}

fn app_state_with_cache(fixture: &ProviderFixture) -> SharedAppState {
    app_state_with_cache_inner(fixture, false)
}

fn app_state_with_seeded_cache(fixture: &ProviderFixture) -> SharedAppState {
    app_state_with_cache_inner(fixture, true)
}

fn app_state_with_seeded_cache_for_fixtures(fixtures: &[ProviderFixture]) -> SharedAppState {
    assert!(
        !fixtures.is_empty(),
        "at least one provider fixture required"
    );
    let admission = fixture_admission_registry(fixtures.iter().map(|fixture| &fixture.envelope));
    let mut cache = provider_advert_cache(admission);
    for fixture in fixtures {
        cache
            .ingest(fixture.advert.clone(), fixture.issued_at())
            .expect("ingest fixture advert into cache");
    }

    let mut app = unique_app_state(mk_app_state_for_tests());
    app.sorafs_cache = Some(Arc::new(RwLock::new(cache)));
    let (node, _dir) = sorafs_node_with_temp_storage();
    for fixture in fixtures {
        seed_capacity_declaration(
            &node,
            fixture.provider_id(),
            &fixture.advert.body.profile_id,
        );
    }
    app.sorafs_node = node;
    Arc::new(app)
}

fn app_state_with_cache_inner(fixture: &ProviderFixture, seed_fixture: bool) -> SharedAppState {
    let admission = fixture_admission_registry([&fixture.envelope]);
    let mut cache = provider_advert_cache(admission);
    if seed_fixture {
        cache
            .ingest(fixture.advert.clone(), fixture.issued_at())
            .expect("ingest fixture advert into cache");
    }

    let mut app = unique_app_state(mk_app_state_for_tests());
    let cache_arc = Arc::new(RwLock::new(cache));
    app.sorafs_cache = Some(cache_arc);
    let (node, _dir) = sorafs_node_with_temp_storage();
    seed_capacity_declaration(
        &node,
        fixture.provider_id(),
        &fixture.advert.body.profile_id,
    );
    app.sorafs_node = node;
    Arc::new(app)
}

fn make_signed_advert() -> ProviderFixture {
    make_signed_advert_with_host("storage.example.test")
}

fn make_signed_advert_with_host(host_pattern: &str) -> ProviderFixture {
    make_signed_advert_with_host_and_provider(host_pattern, [0x11; 32])
}

fn make_signed_advert_for_provider(provider_id: [u8; 32]) -> ProviderFixture {
    make_signed_advert_with_host_and_provider("storage.example.test", provider_id)
}

fn make_signed_advert_with_host_and_provider(
    host_pattern: &str,
    provider_id: [u8; 32],
) -> ProviderFixture {
    let signing_key = SigningKey::from_bytes(&[0xA5; 32]);
    let potr_provider_key = KeyPair::try_from_seed(vec![0xAB; 32], Algorithm::MlDsa)
        .expect("derive fixture PoTR provider key");
    let (potr_algorithm, potr_provider_public_key) = potr_provider_key
        .public_key()
        .try_to_bytes()
        .expect("encode fixture PoTR provider key");
    assert_eq!(potr_algorithm, Algorithm::MlDsa);
    let stake_pool_id = [0x21; 32];
    let capabilities = vec![
        CapabilityTlv {
            cap_type: CapabilityType::ToriiGateway,
            payload: Vec::new(),
        },
        CapabilityTlv {
            cap_type: CapabilityType::ChunkRangeFetch,
            payload: ProviderCapabilityRangeV1 {
                max_chunk_span: 32,
                min_granularity: 8,
                supports_sparse_offsets: true,
                requires_alignment: false,
                supports_merkle_proof: true,
            }
            .to_bytes()
            .expect("encode range capability"),
        },
        CapabilityTlv {
            cap_type: CapabilityType::PotrMlDsa,
            payload: potr_provider_public_key.to_vec(),
        },
    ];

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0))
        .as_secs();
    let issued_at = now.saturating_sub(300);
    let expires_at = issued_at + TTL_SECS;

    let body = ProviderAdvertBodyV1 {
        provider_id,
        profile_id: "sorafs.sf1@1.0.0".to_owned(),
        profile_aliases: Some(vec!["sorafs.sf1@1.0.0".to_owned(), "sorafs-sf1".to_owned()]),
        stake: StakePointer {
            pool_id: stake_pool_id,
            stake_amount: "1000".parse().expect("canonical XOR stake"),
        },
        qos: QosHints {
            availability: AvailabilityTier::Hot,
            max_retrieval_latency_ms: 1_000,
            max_concurrent_streams: 8,
        },
        capabilities: capabilities.clone(),
        endpoints: vec![AdvertEndpoint {
            kind: EndpointKind::Torii,
            host_pattern: host_pattern.to_owned(),
            metadata: vec![EndpointMetadata {
                key: EndpointMetadataKey::Region,
                value: b"global".to_vec(),
            }],
        }],
        rendezvous_topics: vec![RendezvousTopic {
            topic: "sorafs.sf1.primary".to_owned(),
            region: "global".to_owned(),
        }],
        path_policy: PathDiversityPolicy {
            min_guard_weight: 5,
            max_same_asn_per_path: 1,
            max_same_pool_per_path: 1,
        },
        notes: None,
        stream_budget: Some(StreamBudgetV1 {
            max_in_flight: 8,
            max_bytes_per_sec: 8_388_608,
            burst_bytes: Some(1_048_576),
        }),
        transport_hints: Some(vec![TransportHintV1 {
            protocol: TransportProtocol::ToriiHttpRange,
            priority: 0,
        }]),
    };
    body.validate().expect("fixture body must validate");
    let body_clone = body.clone();

    let mut advert = ProviderAdvertV1 {
        version: PROVIDER_ADVERT_VERSION_V1,
        issued_at,
        expires_at,
        body,
        signature: sorafs_manifest::AdvertSignature {
            algorithm: SignatureAlgorithm::Ed25519,
            public_key: signing_key.verifying_key().to_bytes().to_vec(),
            signature: vec![0; 64],
        },
        signature_strict: true,
        allow_unknown_capabilities: false,
    };
    let signature_payload = advert
        .signature_payload_bytes()
        .expect("serialize advert signature envelope");
    advert.signature.signature = signing_key.sign(&signature_payload).to_bytes().to_vec();

    let attestation = EndpointAttestationV1 {
        version: ENDPOINT_ATTESTATION_VERSION_V1,
        kind: EndpointAttestationKind::Mtls,
        attested_at: issued_at.saturating_sub(60),
        expires_at: expires_at + 60,
        leaf_certificate: vec![0xAA],
        intermediate_certificates: Vec::new(),
        alpn_ids: vec!["h2".to_owned()],
        report: Vec::new(),
    };
    let (vrf_public, vrf_private) =
        iroha_crypto::BlsNormal::keypair(iroha_crypto::KeyGenOption::UseSeed(provider_id.to_vec()))
            .expect("derive provider VRF fixture key");
    let vrf_pair: iroha_crypto::KeyPair = (vrf_public, vrf_private).into();

    let proposal = ProviderAdmissionProposalV1 {
        version: sorafs_manifest::PROVIDER_ADMISSION_PROPOSAL_VERSION_V1,
        provider_id,
        profile_id: body_clone.profile_id.clone(),
        profile_aliases: body_clone.profile_aliases.clone(),
        stake: body_clone.stake.clone(),
        capabilities: body_clone.capabilities.clone(),
        endpoints: vec![EndpointAdmissionV1 {
            endpoint: body_clone.endpoints.first().expect("endpoint").clone(),
            attestation,
        }],
        advert_key: signing_key.verifying_key().to_bytes(),
        por_vrf_key: sorafs_manifest::ProviderVrfPublicKeyV1::BlsNormal(
            vrf_pair
                .public_key()
                .to_bytes()
                .1
                .try_into()
                .expect("Normal BLS public key is 48 bytes"),
        ),
        jurisdiction_code: "US".to_owned(),
        contact_uri: Some("mailto:ops@example.test".to_owned()),
        stream_budget: body_clone.stream_budget.clone(),
        transport_hints: body_clone.transport_hints.clone(),
    };

    let proposal_digest = compute_proposal_digest(&proposal).expect("proposal digest");
    let advert_body_digest = compute_advert_body_digest(&body_clone).expect("advert body digest");

    let council_key = SigningKey::from_bytes(&[0x42; 32]);
    let mut envelope = ProviderAdmissionEnvelopeV1 {
        version: sorafs_manifest::PROVIDER_ADMISSION_ENVELOPE_VERSION_V1,
        proposal,
        proposal_digest,
        advert_body: body_clone,
        advert_body_digest,
        issued_at,
        retention_epoch: expires_at + 600,
        council_signatures: Vec::new(),
        notes: None,
    };
    let authorization_digest =
        compute_envelope_authorization_digest(&envelope).expect("envelope authorization digest");
    let council_signature = council_key.sign(&authorization_digest);
    envelope.council_signatures.push(CouncilSignature {
        signer: council_key.verifying_key().to_bytes(),
        signature: council_signature.to_bytes().to_vec(),
    });

    ProviderFixture { advert, envelope }
}
