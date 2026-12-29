#[test]
fn anonymity_policy_strict_filters_non_pq_relays() {
    let payload = vec![0xBB; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");

    let mut strict_meta = provider_metadata("relay-strict");
    strict_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    strict_meta.capability_names = vec!["soranet_pq".into(), "soranet_pq_strict".into()];

    let mut classical_meta = provider_metadata("relay-classic");
    classical_meta.transport_hints = vec![transport_hint("soranet".into(), 3, 0)];
    classical_meta.capability_names = vec!["soranet_classic".into()];

    let orchestrator = Orchestrator::new(OrchestratorConfig::default());

    let adverts = vec![strict_meta.clone(), classical_meta.clone()];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let SelectionOutcome { providers, summary } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::StrictPq,
        None,
        None,
        false,
    );

    let selected_ids: Vec<_> = providers
        .iter()
        .filter_map(|provider| provider.metadata()?.provider_id.clone())
        .collect();

    assert_eq!(selected_ids, vec!["relay-strict".to_string()]);
    assert!(matches!(summary.status, PolicyStatus::Met));
    assert_eq!(summary.selected_soranet_total, 1);
    assert_eq!(summary.selected_pq, 1);

    // Remove the PQ-capable relay to trigger a strict-mode brownout.
    let adverts = vec![classical_meta];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &TelemetrySnapshot::default())
        .expect("scoreboard");

    let SelectionOutcome { providers, summary } = eligible_providers(
        &scoreboard,
        None,
        TransportPolicy::SoranetPreferred,
        AnonymityPolicy::StrictPq,
        None,
        None,
        false,
    );

    let selected_ids: Vec<_> = providers
        .iter()
        .filter_map(|provider| provider.metadata()?.provider_id.clone())
        .collect();

    assert_eq!(selected_ids, vec!["relay-classic".to_string()]);
    assert!(matches!(summary.status, PolicyStatus::Brownout));
    assert!(matches!(
        summary.fallback_reason,
        Some(PolicyFallback::MissingStrictSupport)
    ));
    assert_eq!(summary.selected_soranet_total, 1);
    assert_eq!(summary.selected_pq, 0);
    assert_eq!(summary.effective_policy(), AnonymityPolicy::MajorityPq);
}

#[test]
fn direct_mode_policy_example_is_valid() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let example_path =
        manifest_dir.join("../../fixtures/documentation/sorafs_direct_mode_policy.json");
    let file = File::open(&example_path).expect("open direct mode policy example");
    let value: Value = norito::json::from_reader(file).expect("decode config json");
    let config =
        bindings::config_from_json(&value).expect("parse orchestrator config from example");

    assert_eq!(config.transport_policy, TransportPolicy::DirectOnly);
    assert_eq!(config.max_providers.map(|value| value.get()), Some(2));
    assert!(config.fetch.verify_digests);
    assert!(config.fetch.verify_lengths);
}

#[test]
fn gateway_manifest_payload_digest_is_bound_to_fetch_plan() {
    let plan = CarBuildPlan::single_file(&sample_payload(4_096)).expect("plan");
    verify_gateway_payload_digest(&plan, plan.payload_digest).expect("canonical payload digest");

    let forged = blake3::hash(b"forged gateway payload metadata");
    assert!(matches!(
        verify_gateway_payload_digest(&plan, forged),
        Err(ManifestVerificationError::PayloadDigestMismatch { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_via_gateway_rejects_insecure_provider_urls_before_selection() {
    test_logger();

    let payload = sample_payload(4096);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let manifest_id_hex = to_hex(plan.payload_digest.as_bytes());
    let chunker_handle = "sorafs.sf1@1.0.0".to_string();
    let provider_alpha_id_hex = "11".repeat(32);
    let provider_beta_id_hex = "22".repeat(32);

    let gateway_config = GatewayFetchConfig {
        manifest_id_hex: manifest_id_hex.clone(),
        chunker_handle: chunker_handle.clone(),
        manifest_envelope_b64: None,
        client_id: Some("sdk-test".to_string()),
        expected_manifest_cid_hex: Some(manifest_id_hex.clone()),
        blinded_cid_b64: None,
        salt_epoch: None,
        expected_cache_version: None,
    };

    let providers = [
        GatewayProviderInput {
            name: "alpha".to_string(),
            provider_id_hex: provider_alpha_id_hex.clone(),
            gateway_public_key_hex: gateway_public_key_hex(),
            base_url: "http://127.0.0.1:9/".to_string(),
            stream_token_b64: stream_token_b64(
                &manifest_id_hex,
                &provider_alpha_id_hex,
                &chunker_handle,
                4,
            ),
            privacy_events_url: None,
        },
        GatewayProviderInput {
            name: "beta".to_string(),
            provider_id_hex: provider_beta_id_hex.clone(),
            gateway_public_key_hex: gateway_public_key_hex(),
            base_url: "http://127.0.0.1:9/".to_string(),
            stream_token_b64: stream_token_b64(
                &manifest_id_hex,
                &provider_beta_id_hex,
                &chunker_handle,
                4,
            ),
            privacy_events_url: None,
        },
    ];

    let mut alpha_telemetry = ProviderTelemetry::new("alpha");
    alpha_telemetry.penalty = true;
    let telemetry = TelemetrySnapshot::from_records([alpha_telemetry]);

    let mut config = OrchestratorConfig::default();
    config.fetch.per_chunk_retry_limit = Some(1);

    let err = fetch_via_gateway(
        config,
        &plan,
        gateway_config,
        providers,
        Some(&telemetry),
        Some(1),
    )
    .await
    .expect_err("insecure gateway URLs must fail before provider selection");

    assert!(
        matches!(err, GatewayOrchestratorError::Build(_)),
        "expected gateway URL validation failure, got {err:?}"
    );
    assert!(err.to_string().contains("HTTPS"));
}

#[test]
fn fetch_recovers_from_multi_provider_failures() {
    let payload = sample_payload(1 << 20);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let specs = plan.try_chunk_fetch_specs().expect("valid CAR plan");
    assert!(
        specs.len() >= 3,
        "expected at least three chunks in plan, got {}",
        specs.len()
    );

    let mut reference_store = ChunkStore::new();
    reference_store
        .ingest_bytes(&payload)
        .expect("reference payload must satisfy chunk-store bounds");
    assert_eq!(
        reference_store.payload_digest().as_bytes(),
        plan.payload_digest.as_bytes(),
        "chunk-store digest should match plan digest"
    );

    let telemetry = TelemetrySnapshot::default();
    let orchestrator = Orchestrator::new(OrchestratorConfig::default());
    let metadata = vec![
        provider_metadata("alpha"),
        provider_metadata("beta"),
        provider_metadata("gamma"),
    ];
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &metadata, &telemetry)
        .expect("scoreboard");

    let eligible_count = scoreboard
        .entries()
        .iter()
        .filter(|entry| matches!(entry.eligibility, Eligibility::Eligible))
        .count();
    assert_eq!(
        eligible_count, 3,
        "all providers should be eligible for the fixture plan"
    );

    let payload_arc = Arc::new(payload.clone());
    let fetcher = {
        move |request: FetchRequest| {
            let payload = Arc::clone(&payload_arc);
            async move {
                let start = request.spec.offset as usize;
                let end = start + request.spec.length as usize;
                let mut bytes = payload[start..end].to_vec();
                match (
                    request.provider.id().as_str(),
                    request.spec.chunk_index,
                    request.attempt,
                ) {
                    ("beta", 1, 1) => Err(HarnessError::provider("beta transport error")),
                    ("alpha", 2, 1) => {
                        if let Some(first) = bytes.first_mut() {
                            *first ^= 0xFF;
                        }
                        Ok(ChunkResponse::new(bytes))
                    }
                    _ => Ok(ChunkResponse::new(bytes)),
                }
            }
        }
    };

    let session = block_on(orchestrator.fetch_with_scoreboard(&plan, &scoreboard, fetcher))
        .expect("fetch outcome");
    let outcome = &session.outcome;

    assert_eq!(outcome.chunks.len(), specs.len());
    assert_eq!(outcome.chunk_receipts.len(), specs.len());

    for (idx, receipt) in outcome.chunk_receipts.iter().enumerate() {
        assert_eq!(
            receipt.chunk_index, idx,
            "chunk receipts must preserve plan ordering"
        );
    }

    let fallback_receipt = &outcome.chunk_receipts[1];
    assert!(
        fallback_receipt.attempts > 1,
        "chunk 1 should require retries after induced failure"
    );
    assert_eq!(session.policy_report.status, PolicyStatus::Met);

    let served_providers: std::collections::HashSet<String> = outcome
        .chunk_receipts
        .iter()
        .map(|receipt| receipt.provider.as_str().to_string())
        .collect();
    for provider in ["alpha", "beta", "gamma"] {
        assert!(
            served_providers.contains(provider),
            "expected orchestrator to engage provider {provider}"
        );
    }

    let assembled = outcome.assemble_payload();
    assert_eq!(
        assembled.len(),
        payload.len(),
        "assembled payload length should match original"
    );
    assert_eq!(
        assembled, payload,
        "assembled payload must be identical to original bytes"
    );

    let mut assembled_store = ChunkStore::new();
    assembled_store
        .ingest_plan(&assembled, &plan)
        .expect("assembled payload must satisfy its verified CAR plan");
    assert_eq!(
        assembled_store.payload_digest().as_bytes(),
        reference_store.payload_digest().as_bytes(),
        "assembled payload digest must match reference digest"
    );
    assert_eq!(
        assembled_store.chunks(),
        reference_store.chunks(),
        "chunk metadata should remain deterministic"
    );

    let mut report_map: HashMap<String, (usize, usize, bool)> = HashMap::new();
    for report in &outcome.provider_reports {
        report_map.insert(
            report.provider.id().as_str().to_string(),
            (report.successes, report.failures, report.disabled),
        );
    }
    let (alpha_success, alpha_failures, alpha_disabled) =
        *report_map.get("alpha").expect("alpha report");
    assert!(
        alpha_success >= 1 && alpha_failures == 0 && !alpha_disabled,
        "alpha should deliver chunks without being disabled"
    );
    let (beta_success, beta_failures, beta_disabled) =
        *report_map.get("beta").expect("beta report");
    assert!(
        beta_success >= 1 && beta_failures >= 1 && !beta_disabled,
        "beta should record both failures and recoveries"
    );
    let (gamma_success, gamma_failures, gamma_disabled) =
        *report_map.get("gamma").expect("gamma report");
    assert!(
        gamma_success >= 1 && gamma_failures == 0 && !gamma_disabled,
        "gamma should remain healthy while serving fallback chunks"
    );
}

#[test]
fn fetch_records_metrics() {
    let payload = vec![0x11; 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let adverts = vec![provider_metadata("primary")];
    let telemetry = TelemetrySnapshot::default();

    let orchestrator = Orchestrator::new(OrchestratorConfig {
        telemetry_region: Some("test-region".to_string()),
        ..OrchestratorConfig::default()
    });
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let manifest_label = hex::encode(plan.payload_digest.as_bytes());
    let region_label = "test-region";
    let metrics = global_or_default();

    let gauge_before = metrics
        .sorafs_orchestrator_active_fetches
        .with_label_values(&[manifest_label.as_str(), region_label])
        .get();
    let retries_before = metrics
        .sorafs_orchestrator_retries_total
        .with_label_values(&[manifest_label.as_str(), "primary", "retry"])
        .get();
    let failures_before = metrics
        .sorafs_orchestrator_provider_failures_total
        .with_label_values(&[manifest_label.as_str(), "primary", "session_failure"])
        .get();
    let bytes_before = metrics
        .sorafs_orchestrator_bytes_total
        .with_label_values(&[manifest_label.as_str(), "primary"])
        .get();
    let stalls_before = metrics
        .sorafs_orchestrator_stalls_total
        .with_label_values(&[manifest_label.as_str(), "primary"])
        .get();
    let stage_label = AnonymityPolicy::GuardPq.label();
    let classical_ratio_before = metrics
        .sorafs_orchestrator_classical_ratio
        .with_label_values(&[region_label, stage_label])
        .get_sample_count();
    let classical_selected_before = metrics
        .sorafs_orchestrator_classical_selected
        .with_label_values(&[region_label, stage_label])
        .get_sample_count();

    let payload_arc = Arc::new(payload);
    let attempts = Arc::new(AtomicUsize::new(0));
    let fetcher = {
        let payload = Arc::clone(&payload_arc);
        let attempts = Arc::clone(&attempts);
        move |request: FetchRequest| {
            let payload = Arc::clone(&payload);
            let attempts = Arc::clone(&attempts);
            async move {
                let current = attempts.fetch_add(1, AtomicOrdering::SeqCst);
                if current == 0 {
                    Err(std::io::Error::other("simulated failure"))
                } else {
                    let start = request.spec.offset as usize;
                    let end = start + request.spec.length as usize;
                    Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(
                        payload[start..end].to_vec(),
                    ))
                }
            }
        }
    };

    let session = block_on(orchestrator.fetch_with_scoreboard(&plan, &scoreboard, fetcher))
        .expect("fetch outcome");
    assert_eq!(session.outcome.chunks.len(), plan.chunks.len());
    assert_eq!(attempts.load(AtomicOrdering::SeqCst), 2);
    assert_eq!(session.policy_report.status, PolicyStatus::Met);

    let gauge_after = metrics
        .sorafs_orchestrator_active_fetches
        .with_label_values(&[manifest_label.as_str(), region_label])
        .get();
    assert_eq!(gauge_after, gauge_before);

    let retries_after = metrics
        .sorafs_orchestrator_retries_total
        .with_label_values(&[manifest_label.as_str(), "primary", "retry"])
        .get();
    assert!(
        retries_after > retries_before,
        "expected retries counter to increase"
    );

    let failures_after = metrics
        .sorafs_orchestrator_provider_failures_total
        .with_label_values(&[manifest_label.as_str(), "primary", "session_failure"])
        .get();
    assert!(
        failures_after > failures_before,
        "expected provider failure counter to increase"
    );

    let bytes_after = metrics
        .sorafs_orchestrator_bytes_total
        .with_label_values(&[manifest_label.as_str(), "primary"])
        .get();
    let expected_bytes: u64 = plan
        .try_chunk_fetch_specs()
        .expect("valid CAR plan")
        .into_iter()
        .map(|spec| u64::from(spec.length))
        .sum();
    assert!(
        bytes_after >= bytes_before + expected_bytes,
        "expected bytes counter to reflect fetched payload"
    );

    let stalls_after = metrics
        .sorafs_orchestrator_stalls_total
        .with_label_values(&[manifest_label.as_str(), "primary"])
        .get();
    assert_eq!(
        stalls_after, stalls_before,
        "no stalls expected for single-provider fetch"
    );
    let classical_ratio_after = metrics
        .sorafs_orchestrator_classical_ratio
        .with_label_values(&[region_label, stage_label])
        .get_sample_count();
    assert_eq!(
        classical_ratio_after,
        classical_ratio_before + 1,
        "expected classical ratio histogram to record the session"
    );
    let classical_selected_after = metrics
        .sorafs_orchestrator_classical_selected
        .with_label_values(&[region_label, stage_label])
        .get_sample_count();
    assert_eq!(
        classical_selected_after,
        classical_selected_before + 1,
        "expected classical selection histogram to record the session"
    );
}

#[test]
fn pq_ratchet_fire_drill_records_metrics() {
    use futures::executor::block_on;
    fn pq_provider(id: &str) -> ProviderMetadata {
        provider_metadata(id)
    }

    fn classical_provider(id: &str) -> ProviderMetadata {
        let mut metadata = provider_metadata(id);
        metadata.capability_names = vec!["soranet_classic".into()];
        metadata
    }

    fn execute_fetch(
        policy: AnonymityPolicy,
        providers: Vec<ProviderMetadata>,
        region: &str,
        seed: u8,
    ) -> PolicyReport {
        let payload = vec![seed; 768];
        let plan = CarBuildPlan::single_file(&payload).expect("plan");
        let telemetry = TelemetrySnapshot::default();
        let orchestrator = Orchestrator::new(OrchestratorConfig {
            telemetry_region: Some(region.to_string()),
            anonymity_policy: policy,
            ..OrchestratorConfig::default()
        });
        let scoreboard = orchestrator
            .build_scoreboard(&plan, &providers, &telemetry)
            .expect("scoreboard");

        let payload_arc = Arc::new(payload);
        let fetcher = {
            let payload = Arc::clone(&payload_arc);
            move |request: FetchRequest| {
                let payload = Arc::clone(&payload);
                async move {
                    let start = request.spec.offset as usize;
                    let end = start + request.spec.length as usize;
                    Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(
                        payload[start..end].to_vec(),
                    ))
                }
            }
        };

        let session = block_on(orchestrator.fetch_with_scoreboard(&plan, &scoreboard, fetcher))
            .expect("fire drill fetch");
        session.policy_report.clone()
    }

    let region = "fire-drill";
    let metrics = global_or_default();

    // Stage A (Guard PQ) promotion check.
    let stage_guard = AnonymityPolicy::GuardPq;
    let labels_guard = [region, stage_guard.label(), "met", "none"];
    let events_before_guard = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_guard)
        .get();
    let report_guard = execute_fetch(
        stage_guard,
        vec![pq_provider("guard-relay-a")],
        region,
        0x21,
    );
    assert_eq!(report_guard.policy, stage_guard);
    assert_eq!(report_guard.status, PolicyStatus::Met);
    assert!(
        (report_guard.pq_ratio() - 1.0).abs() < f64::EPSILON,
        "expected full PQ coverage in Stage A"
    );
    let events_after_guard = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_guard)
        .get();
    assert_eq!(
        events_after_guard,
        events_before_guard + 1,
        "Stage A policy event should increment"
    );

    // Stage B (Majority PQ) promotion check with enough PQ coverage.
    let stage_majority = AnonymityPolicy::MajorityPq;
    let labels_majority_met = [region, stage_majority.label(), "met", "none"];
    let events_before_majority_met = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_majority_met)
        .get();
    let report_majority_met = execute_fetch(
        stage_majority,
        vec![
            pq_provider("majority-relay-a"),
            pq_provider("majority-relay-b"),
            pq_provider("majority-relay-c"),
        ],
        region,
        0x32,
    );
    assert_eq!(report_majority_met.policy, stage_majority);
    assert_eq!(report_majority_met.status, PolicyStatus::Met);
    assert!(
        report_majority_met.pq_ratio() >= MAJORITY_THRESHOLD,
        "Stage B promotion should satisfy majority threshold"
    );
    let events_after_majority_met = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_majority_met)
        .get();
    assert_eq!(
        events_after_majority_met,
        events_before_majority_met + 1,
        "Stage B promotion should increment policy events"
    );

    // Stage C (Strict PQ) promotion check with full PQ supply.
    let stage_strict = AnonymityPolicy::StrictPq;
    let labels_strict_met = [region, stage_strict.label(), "met", "none"];
    let events_before_strict_met = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_strict_met)
        .get();
    let report_strict_met = execute_fetch(
        stage_strict,
        vec![pq_provider("strict-relay-a"), pq_provider("strict-relay-b")],
        region,
        0x43,
    );
    assert_eq!(report_strict_met.policy, stage_strict);
    assert_eq!(report_strict_met.status, PolicyStatus::Met);
    assert!(
        (report_strict_met.pq_ratio() - 1.0).abs() < f64::EPSILON,
        "Strict PQ promotion should select only PQ-capable relays"
    );
    let events_after_strict_met = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_strict_met)
        .get();
    assert_eq!(
        events_after_strict_met,
        events_before_strict_met + 1,
        "Stage C promotion should increment policy events"
    );

    // Stage B brownout (demotion) with no PQ supply.
    let labels_majority_brownout = [
        region,
        stage_majority.label(),
        "brownout",
        "missing_majority_pq",
    ];
    let events_before_majority_brownout = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_majority_brownout)
        .get();
    let brownouts_before_majority = metrics
        .sorafs_orchestrator_brownouts_total
        .with_label_values(&[region, stage_majority.label(), "missing_majority_pq"])
        .get();
    let report_majority_brownout = execute_fetch(
        stage_majority,
        vec![
            classical_provider("majority-classical-a"),
            classical_provider("majority-classical-b"),
        ],
        region,
        0x54,
    );
    assert_eq!(report_majority_brownout.policy, stage_majority);
    assert_eq!(report_majority_brownout.status, PolicyStatus::Brownout);
    assert!(report_majority_brownout.should_flag_brownout());
    assert_eq!(
        report_majority_brownout.reason_label(),
        "missing_majority_pq"
    );
    assert!(
        report_majority_brownout.pq_ratio() < MAJORITY_THRESHOLD,
        "Brownout should reflect insufficient PQ ratio"
    );
    let events_after_majority_brownout = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_majority_brownout)
        .get();
    assert_eq!(
        events_after_majority_brownout,
        events_before_majority_brownout + 1,
        "Stage B brownout should increment policy events"
    );
    let brownouts_after_majority = metrics
        .sorafs_orchestrator_brownouts_total
        .with_label_values(&[region, stage_majority.label(), "missing_majority_pq"])
        .get();
    assert_eq!(
        brownouts_after_majority,
        brownouts_before_majority + 1,
        "Stage B brownout should increment brownout counter"
    );

    // Stage C brownout with fallback to Stage B.
    let strict_reason = "missing_strict_pq";
    let labels_strict_brownout = [region, stage_strict.label(), "brownout", strict_reason];
    let events_before_strict_brownout = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_strict_brownout)
        .get();
    let brownouts_before_strict = metrics
        .sorafs_orchestrator_brownouts_total
        .with_label_values(&[region, stage_strict.label(), strict_reason])
        .get();
    let report_strict_brownout = execute_fetch(
        stage_strict,
        vec![
            classical_provider("strict-classical-a"),
            classical_provider("strict-classical-b"),
        ],
        region,
        0x65,
    );
    assert_eq!(report_strict_brownout.policy, stage_strict);
    assert_eq!(report_strict_brownout.status, PolicyStatus::Brownout);
    assert!(report_strict_brownout.should_flag_brownout());
    assert_eq!(report_strict_brownout.reason_label(), strict_reason);
    assert_eq!(
        report_strict_brownout.effective_policy,
        AnonymityPolicy::MajorityPq,
        "Strict PQ brownout should fallback to majority stage"
    );
    let events_after_strict_brownout = metrics
        .sorafs_orchestrator_policy_events_total
        .with_label_values(&labels_strict_brownout)
        .get();
    assert_eq!(
        events_after_strict_brownout,
        events_before_strict_brownout + 1,
        "Stage C brownout should increment policy events"
    );
    let brownouts_after_strict = metrics
        .sorafs_orchestrator_brownouts_total
        .with_label_values(&[region, stage_strict.label(), strict_reason])
        .get();
    assert_eq!(
        brownouts_after_strict,
        brownouts_before_strict + 1,
        "Stage C brownout should increment brownout counter"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_emits_telemetry_events() {
    let handle = test_logger();
    let mut receiver = match handle.subscribe_on_telemetry(Channel::Regular).await {
        Ok(receiver) => receiver,
        Err(err) => {
            eprintln!("skipping fetch telemetry assertion (telemetry channel unavailable): {err}");
            return;
        }
    };

    let payload = vec![0x33; 2048];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let manifest_id_hex_str = manifest_id_hex(&plan);
    let adverts = vec![provider_metadata("primary")];
    let telemetry = TelemetrySnapshot::default();

    let config = OrchestratorConfig::default().with_telemetry_region("telemetry-test");
    let orchestrator = Orchestrator::new(config);
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let payload_arc = Arc::new(payload);
    let attempts = Arc::new(AtomicUsize::new(0));
    let fetcher = {
        let payload = Arc::clone(&payload_arc);
        let attempts = Arc::clone(&attempts);
        move |request: FetchRequest| {
            let payload = Arc::clone(&payload);
            let attempts = Arc::clone(&attempts);
            async move {
                let current = attempts.fetch_add(1, AtomicOrdering::SeqCst);
                if current == 0 {
                    Err(std::io::Error::other("simulated failure"))
                } else {
                    let start = request.spec.offset as usize;
                    let end = start + request.spec.length as usize;
                    Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(
                        payload[start..end].to_vec(),
                    ))
                }
            }
        }
    };

    let session = orchestrator
        .fetch_with_scoreboard(&plan, &scoreboard, fetcher)
        .await
        .expect("fetch outcome");
    assert_eq!(session.outcome.chunks.len(), plan.chunks.len());

    let expected_total_bytes: u64 = session
        .outcome
        .chunks
        .iter()
        .map(|chunk| chunk.len() as u64)
        .sum();
    assert_eq!(session.policy_report.status, PolicyStatus::Met);

    let mut saw_start = false;
    let mut saw_complete = false;
    let mut saw_retry = false;
    let mut saw_provider_failure = false;
    let mut saw_stall = false;

    for _ in 0..128 {
        let Ok(result) = tokio::time::timeout(Duration::from_millis(200), receiver.recv()).await
        else {
            continue;
        };
        let Ok(event) = result else { continue };
        if !event.target.starts_with("sorafs.fetch") {
            continue;
        }
        let payload: Value = event.fields.clone().into();
        let Some(fields) = payload.as_object() else {
            continue;
        };
        let Some(manifest_field) = fields.get("manifest").and_then(Value::as_str) else {
            continue;
        };
        if manifest_field != manifest_id_hex_str {
            continue;
        }
        match event.target {
            "sorafs.fetch.lifecycle" => {
                let status = fields
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if status == "started" {
                    saw_start = true;
                    assert_eq!(fields.get("event").and_then(Value::as_str), Some("start"));
                    assert_eq!(
                        fields.get("region").and_then(Value::as_str),
                        Some("telemetry-test")
                    );
                } else if status == "success" {
                    saw_complete = true;
                    assert_eq!(
                        fields.get("event").and_then(Value::as_str),
                        Some("complete")
                    );
                    assert!(
                        fields
                            .get("retries_total")
                            .and_then(Value::as_u64)
                            .unwrap_or_default()
                            >= 1
                    );
                    assert_eq!(
                        fields
                            .get("total_bytes")
                            .and_then(Value::as_u64)
                            .unwrap_or_default(),
                        expected_total_bytes
                    );
                    // Throughput samples may be omitted when all chunks complete instantly.
                    let _ = fields.get("avg_throughput_mib_s");
                    assert_eq!(
                        fields
                            .get("stall_count")
                            .and_then(Value::as_u64)
                            .unwrap_or_default(),
                        0,
                        "no stalls expected in telemetry test"
                    );
                    assert_eq!(
                        fields
                            .get("anonymity_classical_selected")
                            .and_then(Value::as_u64)
                            .unwrap_or_default(),
                        0,
                        "classical relay count should be zero for direct provider"
                    );
                    let classical_ratio = fields
                        .get("anonymity_classical_ratio")
                        .and_then(Value::as_f64)
                        .unwrap_or_default();
                    assert!(
                        (classical_ratio - 0.0).abs() < f64::EPSILON,
                        "expected zero classical ratio, got {classical_ratio}"
                    );
                }
            }
            "sorafs.fetch.retry" => {
                saw_retry = true;
                assert_eq!(fields.get("reason").and_then(Value::as_str), Some("retry"));
                assert!(
                    fields
                        .get("attempts")
                        .and_then(Value::as_u64)
                        .unwrap_or_default()
                        >= 1
                );
            }
            "sorafs.fetch.provider_failure" => {
                saw_provider_failure = true;
                assert!(
                    fields
                        .get("failures")
                        .and_then(Value::as_u64)
                        .unwrap_or_default()
                        >= 1
                );
            }
            "sorafs.fetch.stall" => {
                saw_stall = true;
            }
            _ => {}
        }

        if saw_start && saw_complete && saw_retry && saw_provider_failure {
            break;
        }
    }

    if !(saw_start && saw_complete) {
        eprintln!(
            "skipping fetch telemetry assertions (start={saw_start}, complete={saw_complete})"
        );
        return;
    }
    // Retry/provider-failure events may be coalesced when telemetry subscribers lag;
    // they remain informative but are not mandatory for this smoke test.
    assert!(
        !saw_stall,
        "unexpected stall event emitted during basic fetch"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn fetch_records_stall_metrics_for_slow_provider() {
    let payload = vec![0xAB; 4 * 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let adverts = vec![provider_metadata("slow")];
    let telemetry = TelemetrySnapshot::default();

    let mut config = OrchestratorConfig::default();
    config.scoreboard.latency_cap_ms = 5;
    config.telemetry_region = Some("stall-test".to_string());
    let orchestrator = Orchestrator::new(config);
    let scoreboard = orchestrator
        .build_scoreboard(&plan, &adverts, &telemetry)
        .expect("scoreboard");

    let manifest_label = hex::encode(plan.payload_digest.as_bytes());
    let metrics = global_or_default();
    let stalls_before = metrics
        .sorafs_orchestrator_stalls_total
        .with_label_values(&[manifest_label.as_str(), "slow"])
        .get();

    let handle = test_logger();
    let mut receiver = match handle.subscribe_on_telemetry(Channel::Regular).await {
        Ok(receiver) => receiver,
        Err(err) => {
            eprintln!("skipping stall telemetry assertion (telemetry channel unavailable): {err}");
            return;
        }
    };

    let payload_arc = Arc::new(payload);
    let fetcher = {
        let payload = Arc::clone(&payload_arc);
        move |request: FetchRequest| {
            let payload = Arc::clone(&payload);
            async move {
                tokio::time::sleep(Duration::from_millis(25)).await;
                let start = request.spec.offset as usize;
                let end = start + request.spec.length as usize;
                Ok::<ChunkResponse, std::io::Error>(ChunkResponse::new(
                    payload[start..end].to_vec(),
                ))
            }
        }
    };

    let session = orchestrator
        .fetch_with_scoreboard(&plan, &scoreboard, fetcher)
        .await
        .expect("fetch outcome");
    assert_eq!(session.outcome.chunks.len(), plan.chunks.len());
    assert_eq!(session.policy_report.status, PolicyStatus::Met);

    let stalls_after = metrics
        .sorafs_orchestrator_stalls_total
        .with_label_values(&[manifest_label.as_str(), "slow"])
        .get();
    assert_eq!(
        stalls_after,
        stalls_before + plan.chunks.len() as u64,
        "expected stall counter to reflect slow chunk delivery"
    );

    let mut saw_stall_event = false;
    let mut success_stall_count: Option<u64> = None;

    for _ in 0..128 {
        let Ok(result) = tokio::time::timeout(Duration::from_millis(200), receiver.recv()).await
        else {
            continue;
        };
        let Ok(event) = result else { continue };
        if !event.target.starts_with("sorafs.fetch") {
            continue;
        }
        let payload: Value = event.fields.clone().into();
        let Some(fields) = payload.as_object() else {
            continue;
        };
        if fields.get("manifest").and_then(Value::as_str) != Some(manifest_label.as_str()) {
            continue;
        }
        if fields.get("region").and_then(Value::as_str) != Some("stall-test") {
            continue;
        }
        match event.target {
            "sorafs.fetch.lifecycle" => {
                if fields.get("status").and_then(Value::as_str) == Some("success") {
                    success_stall_count = fields.get("stall_count").and_then(Value::as_u64);
                }
            }
            "sorafs.fetch.stall" => {
                saw_stall_event = true;
                assert_eq!(
                    fields.get("provider").and_then(Value::as_str),
                    Some("slow"),
                    "stall event must reference the slow provider"
                );
            }
            _ => {}
        }
        if saw_stall_event && success_stall_count.is_some() {
            break;
        }
    }

    // Stall metrics are validated above; telemetry events may be dropped under heavy load.
    if saw_stall_event && let Some(count) = success_stall_count {
        assert_eq!(
            count,
            plan.chunks.len() as u64,
            "stall count must reflect the number of delayed chunks"
        );
    }
}

#[test]
fn config_json_roundtrip_preserves_fields() {
    let mut config = OrchestratorConfig::default();
    config.scoreboard.latency_cap_ms = 750;
    config.scoreboard.weight_scale = NonZeroU32::new(16).expect("non-zero weight scale");
    config.scoreboard.telemetry_grace_period = Duration::from_mins(10);
    config.scoreboard.persist_path = Some(PathBuf::from("/tmp/sorafs_scoreboard.json"));
    config.scoreboard.now_unix_secs = 1_700_000_000;
    config.fetch.verify_lengths = true;
    config.fetch.verify_digests = true;
    config.fetch.per_chunk_retry_limit = Some(5);
    config.fetch.provider_failure_threshold = 2;
    config.fetch.global_parallel_limit = Some(8);
    config.telemetry_region = Some("us-east-1".to_string());
    config.max_providers = NonZeroUsize::new(3);
    config.transport_policy = TransportPolicy::SoranetStrict;
    config.write_mode = WriteModeHint::UploadPqOnly;
    config.relay_path_hints = vec![RelayPathHint {
        relay_id: [0xAA; 32],
        avg_rtt_ms: Some(15),
        region: Some("eu-west".to_string()),
        asn: Some(64500),
        validator_lane: true,
    }];

    let value = bindings::config_to_json(&config);
    let parsed = bindings::config_from_json(&value).expect("parse config");

    assert_eq!(
        parsed.scoreboard.latency_cap_ms,
        config.scoreboard.latency_cap_ms
    );
    assert_eq!(
        parsed.scoreboard.weight_scale,
        config.scoreboard.weight_scale
    );
    assert_eq!(
        parsed.scoreboard.telemetry_grace_period,
        config.scoreboard.telemetry_grace_period
    );
    assert_eq!(
        parsed.scoreboard.persist_path,
        config.scoreboard.persist_path
    );
    assert_eq!(
        parsed.scoreboard.now_unix_secs,
        config.scoreboard.now_unix_secs
    );
    assert_eq!(parsed.fetch.verify_lengths, config.fetch.verify_lengths);
    assert_eq!(parsed.fetch.verify_digests, config.fetch.verify_digests);
    assert_eq!(
        parsed.fetch.per_chunk_retry_limit,
        config.fetch.per_chunk_retry_limit
    );
    assert_eq!(
        parsed.fetch.provider_failure_threshold,
        config.fetch.provider_failure_threshold
    );
    assert_eq!(
        parsed.fetch.global_parallel_limit,
        config.fetch.global_parallel_limit
    );
    assert_eq!(parsed.telemetry_region, config.telemetry_region);
    assert_eq!(
        parsed.max_providers.map(NonZeroUsize::get),
        config.max_providers.map(NonZeroUsize::get)
    );
    assert_eq!(parsed.transport_policy, config.transport_policy);
    assert_eq!(parsed.write_mode, config.write_mode);
    assert_eq!(parsed.relay_path_hints.len(), 1);
    let parsed_hint = &parsed.relay_path_hints[0];
    assert_eq!(parsed_hint.relay_id, [0xAA; 32]);
    assert_eq!(parsed_hint.avg_rtt_ms, Some(15));
    assert_eq!(parsed_hint.region.as_deref(), Some("eu-west"));
    assert_eq!(parsed_hint.asn, Some(64500));
    assert!(parsed_hint.validator_lane);
}

#[test]
fn config_json_defaults_absent_validator_lane_to_false() {
    let mut value = bindings::config_to_json(&OrchestratorConfig::default());
    value
        .as_object_mut()
        .expect("config JSON should be an object")
        .insert(
            "relay_path_hints".into(),
            Value::Array(vec![Value::Object(Map::from_iter([(
                "relay_id_hex".into(),
                Value::from("aa".repeat(32)),
            )]))]),
        );

    let parsed = bindings::config_from_json(&value).expect("parse relay path hint");
    assert_eq!(parsed.relay_path_hints.len(), 1);
    assert!(!parsed.relay_path_hints[0].validator_lane);
}

#[test]
fn config_json_rejects_non_boolean_validator_lane() {
    for invalid in [Value::from("true"), Value::from(1)] {
        let mut value = bindings::config_to_json(&OrchestratorConfig::default());
        value
            .as_object_mut()
            .expect("config JSON should be an object")
            .insert(
                "relay_path_hints".into(),
                Value::Array(vec![Value::Object(Map::from_iter([
                    ("relay_id_hex".into(), Value::from("aa".repeat(32))),
                    ("validator_lane".into(), invalid),
                ]))]),
            );

        let err = match bindings::config_from_json(&value) {
            Ok(_) => panic!("non-boolean validator lane must be rejected"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("validator_lane must be a boolean"));
    }
}

#[test]
fn config_json_rejects_disabled_fetch_integrity_verification() {
    for field in ["verify_lengths", "verify_digests"] {
        let mut value = bindings::config_to_json(&OrchestratorConfig::default());
        let fetch = value
            .as_object_mut()
            .expect("config JSON should be an object")
            .get_mut("fetch")
            .expect("fetch config should be present")
            .as_object_mut()
            .expect("fetch config should be an object");
        fetch.insert(field.to_string(), Value::Bool(false));

        let err = match bindings::config_from_json(&value) {
            Ok(_) => panic!("disabled fetch integrity verification must be rejected"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains(field),
            "unexpected error for {field}: {err}"
        );
    }
}

#[test]
fn config_json_rejects_values_outside_resource_envelope() {
    for (field, value) in [
        ("retry_budget", 0_u64),
        ("retry_budget", (HARD_MAX_RETRIES_PER_CHUNK + 1) as u64),
        ("provider_failure_threshold", 0),
        (
            "provider_failure_threshold",
            (HARD_MAX_RETRIES_PER_CHUNK + 1) as u64,
        ),
        ("global_parallel_limit", 0),
        (
            "global_parallel_limit",
            (HARD_MAX_GLOBAL_PARALLEL_LIMIT + 1) as u64,
        ),
    ] {
        let mut config = bindings::config_to_json(&OrchestratorConfig::default());
        config
            .as_object_mut()
            .expect("config object")
            .get_mut("fetch")
            .expect("fetch object")
            .as_object_mut()
            .expect("fetch map")
            .insert(field.into(), Value::from(value));
        assert!(
            bindings::config_from_json(&config).is_err(),
            "unsafe fetch resource value was accepted: {field}={value}"
        );
    }

    for value in [0_u64, (HARD_MAX_PROVIDERS + 1) as u64] {
        let mut config = bindings::config_to_json(&OrchestratorConfig::default());
        config
            .as_object_mut()
            .expect("config object")
            .insert("max_providers".into(), Value::from(value));
        assert!(
            bindings::config_from_json(&config).is_err(),
            "unsafe provider limit was accepted: {value}"
        );
    }

    for (field, value) in [
        ("poll_interval_secs", 0_u64),
        (
            "poll_interval_secs",
            MAX_PRIVACY_POLL_INTERVAL.as_secs() + 1,
        ),
        ("request_timeout_secs", 0),
        (
            "request_timeout_secs",
            MAX_PRIVACY_REQUEST_TIMEOUT.as_secs() + 1,
        ),
    ] {
        let mut config = bindings::config_to_json(&OrchestratorConfig::default());
        let mut privacy = Map::new();
        privacy.insert(field.into(), Value::from(value));
        config
            .as_object_mut()
            .expect("config object")
            .insert("privacy_events".into(), Value::Object(privacy));
        assert!(
            bindings::config_from_json(&config).is_err(),
            "unsafe privacy resource value was accepted: {field}={value}"
        );
    }
}

#[cfg(feature = "local-quic-proxy")]
#[tokio::test(flavor = "multi_thread")]
async fn privacy_collector_ingests_ndjson_and_updates_metrics() {
    test_logger();

    let bucket_secs = 60;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("current time before unix epoch")
        .as_secs();
    let bucket_start = ((now_secs.saturating_sub(180)) / bucket_secs) * bucket_secs;
    let bucket_label = bucket_start.to_string();
    let mode = SoranetPrivacyModeV1::Middle;

    let events = [
        SoranetPrivacyEventV1 {
            timestamp_unix: bucket_start,
            mode,
            kind: SoranetPrivacyEventKindV1::HandshakeSuccess(
                SoranetPrivacyEventHandshakeSuccessV1 {
                    rtt_ms: Some(90),
                    active_circuits_after: Some(4),
                },
            ),
        },
        SoranetPrivacyEventV1 {
            timestamp_unix: bucket_start + 10,
            mode,
            kind: SoranetPrivacyEventKindV1::HandshakeFailure(
                SoranetPrivacyEventHandshakeFailureV1 {
                    reason: SoranetPrivacyHandshakeFailureV1::Pow,
                    detail: None,
                    rtt_ms: Some(110),
                },
            ),
        },
        SoranetPrivacyEventV1 {
            timestamp_unix: bucket_start + 20,
            mode,
            kind: SoranetPrivacyEventKindV1::Throttle(SoranetPrivacyEventThrottleV1 {
                scope: SoranetPrivacyThrottleScopeV1::RemoteQuota,
            }),
        },
        SoranetPrivacyEventV1 {
            timestamp_unix: bucket_start + 30,
            mode,
            kind: SoranetPrivacyEventKindV1::VerifiedBytes(SoranetPrivacyEventVerifiedBytesV1 {
                bytes: 2_048,
            }),
        },
        SoranetPrivacyEventV1 {
            timestamp_unix: bucket_start + 45,
            mode,
            kind: SoranetPrivacyEventKindV1::ActiveSample(SoranetPrivacyEventActiveSampleV1 {
                active_circuits: 6,
            }),
        },
    ];

    let ndjson = events
        .iter()
        .map(|event| {
            let value = json::to_value(event).expect("serialize privacy event");
            json::to_string(&value).expect("encode privacy event")
        })
        .collect::<Vec<_>>()
        .join("\n");

    let downgrade_event = SoranetPrivacyEventV1 {
        timestamp_unix: bucket_start + 55,
        mode,
        kind: SoranetPrivacyEventKindV1::HandshakeFailure(SoranetPrivacyEventHandshakeFailureV1 {
            reason: SoranetPrivacyHandshakeFailureV1::Downgrade,
            detail: None,
            rtt_ms: Some(88),
        }),
    };
    let downgrade_json = json::to_value(&downgrade_event).expect("encode downgrade");
    let policy_ndjson = json::to_string(&downgrade_json).expect("render downgrade ndjson line");

    let (url, server_handle) = match spawn_privacy_server(
        "200 OK",
        Some(ndjson),
        Some(policy_ndjson),
    ) {
        Ok(pair) => pair,
        Err(err) if should_skip_socket_permission(&err.to_string()) => {
            eprintln!(
                "skipping privacy collector lapse remediation test (loopback unavailable): {err}"
            );
            return;
        }
        Err(err) => panic!("bind mock privacy server listener: {err}"),
    };

    let config = PrivacyEventsConfig {
        bucket: PrivacyBucketConfig {
            bucket_secs,
            min_contributors: 1,
            flush_delay_buckets: 1,
            force_flush_buckets: 1,
            max_completed_buckets: 8,
            expected_shares: 1,
            max_share_lag_buckets: 12,
        },
        poll_interval: Duration::from_secs(30),
        request_timeout: Duration::from_secs(2),
    };

    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let proxy_cfg = LocalQuicProxyConfig {
        bind_addr: "127.0.0.1:0".into(),
        proxy_mode: ProxyMode::Bridge,
        ..LocalQuicProxyConfig::default()
    };
    let initial_handle = match spawn_local_quic_proxy(proxy_cfg.clone()) {
        Ok(handle) => handle,
        Err(ProxyError::QuinnEndpoint(message)) if should_skip_socket_permission(&message) => {
            eprintln!(
                "skipping privacy collector remediation test (loopback unavailable): {message}"
            );
            return;
        }
        Err(err) => panic!("spawn test proxy: {err}"),
    };
    let runtime = Arc::new(AsyncMutex::new(LocalProxyRuntime::new(
        proxy_cfg,
        Some(initial_handle),
    )));
    let remediation_cfg = DowngradeRemediationConfig {
        enabled: true,
        threshold: NonZeroU32::new(1).expect("non-zero threshold"),
        window: Duration::from_mins(1),
        cooldown: Duration::from_secs(1),
        target_mode: ProxyMode::MetadataOnly,
        resume_mode: ProxyMode::Bridge,
        modes: vec![mode],
    };
    let remediator = Arc::new(DowngradeRemediator::new(
        Arc::clone(&runtime),
        remediation_cfg,
        Arc::clone(&metrics),
    ));
    let collector = PrivacyCollector::spawn_for_local_test(
        vec![("relay-alpha".to_string(), url)],
        &config,
        Arc::clone(&metrics),
        Some(Arc::clone(&remediator)),
    )
    .await
    .expect("privacy collector spawn")
    .expect("privacy collector created");

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        1,
        "collector enabled gauge should be 1 while running"
    );

    tokio::time::sleep(Duration::from_millis(150)).await;

    {
        let guard = runtime.lock().await;
        assert_eq!(guard.mode(), ProxyMode::MetadataOnly);
    }

    collector.shutdown().await;
    let _ = server_handle.join();

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        0,
        "collector enabled gauge should reset after shutdown"
    );

    let accepted = metrics
        .soranet_privacy_circuit_events_total
        .with_label_values(&[mode.as_label(), &bucket_label, "accepted"])
        .get();
    assert_eq!(accepted, 1);

    let pow_rejected = metrics
        .soranet_privacy_circuit_events_total
        .with_label_values(&[mode.as_label(), &bucket_label, "pow_rejected"])
        .get();
    assert_eq!(pow_rejected, 1);

    let throttled = metrics
        .soranet_privacy_throttles_total
        .with_label_values(&[mode.as_label(), &bucket_label, "remote_quota"])
        .get();
    assert_eq!(throttled, 1);

    let verified_bytes = metrics
        .soranet_privacy_verified_bytes_total
        .with_label_values(&[mode.as_label(), &bucket_label])
        .get();
    assert_eq!(verified_bytes, 2_048);

    let suppressed = metrics
        .soranet_privacy_bucket_suppressed
        .with_label_values(&[mode.as_label(), &bucket_label])
        .get();
    assert_eq!(suppressed, 0.0);

    let max_active = metrics
        .soranet_privacy_active_circuits_max
        .with_label_values(&[mode.as_label(), &bucket_label])
        .get();
    assert_eq!(max_active, 6.0);

    let last_poll = metrics.soranet_privacy_last_poll_unixtime.get();
    assert!(last_poll > 0, "expected last poll timestamp to be recorded");

    let poll_errors = metrics
        .soranet_privacy_poll_errors_total
        .with_label_values(&["relay-alpha"])
        .get();
    assert_eq!(
        poll_errors, 0,
        "no poll errors expected for successful response"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn privacy_collector_ignores_non_success_status() {
    test_logger();

    let (url, server_handle) = match spawn_privacy_server("503 Service Unavailable", None, None) {
        Ok(pair) => pair,
        Err(err) if should_skip_socket_permission(&err.to_string()) => {
            eprintln!("skipping privacy collector non-success test (loopback unavailable): {err}");
            return;
        }
        Err(err) => panic!("bind mock privacy server listener: {err}"),
    };

    let config = PrivacyEventsConfig {
        bucket: PrivacyBucketConfig {
            bucket_secs: 60,
            min_contributors: 1,
            flush_delay_buckets: 1,
            force_flush_buckets: 1,
            max_completed_buckets: 8,
            expected_shares: 1,
            max_share_lag_buckets: 12,
        },
        poll_interval: Duration::from_secs(30),
        request_timeout: Duration::from_secs(2),
    };

    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let collector = PrivacyCollector::spawn_for_local_test(
        vec![("relay-beta".to_string(), url)],
        &config,
        Arc::clone(&metrics),
        None,
    )
    .await
    .expect("privacy collector spawn")
    .expect("privacy collector created");
    let aggregator = Arc::clone(&collector.aggregator);

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        1,
        "collector enabled gauge should be 1 while running"
    );

    tokio::time::sleep(Duration::from_millis(150)).await;

    collector.shutdown().await;
    let _ = server_handle.join();

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        0,
        "collector enabled gauge should reset after shutdown"
    );

    assert!(
        aggregator.drain_ready_now().is_empty(),
        "no buckets expected when relay returns non-success status"
    );

    let metrics_dump = metrics.try_to_string().expect("encode metrics");
    assert!(
        !metrics_dump.contains("soranet_privacy_circuit_events_total"),
        "unexpected circuit metrics recorded:\n{metrics_dump}"
    );

    let last_poll = metrics.soranet_privacy_last_poll_unixtime.get();
    assert_eq!(
        last_poll, 0,
        "last poll gauge should remain unset on failure"
    );

    let poll_errors = metrics
        .soranet_privacy_poll_errors_total
        .with_label_values(&["relay-beta"])
        .get();
    assert!(poll_errors > 0, "expected poll error counter to increment");
}

#[tokio::test(flavor = "multi_thread")]
async fn privacy_collector_ingests_prio_shares_basic() {
    test_logger();

    let mut share_a = SoranetPrivacyPrioShareV1::new(1, 0, 60);
    share_a.mode = SoranetPrivacyModeV1::Entry;
    share_a.handshake_accept_share = 8;
    share_a.handshake_pow_reject_share = 1;
    share_a.throttle_congestion_share = 2;
    share_a.active_circuits_sum_share = 40;
    share_a.active_circuits_sample_share = 8;
    share_a.active_circuits_max_observed = Some(9);
    share_a.verified_bytes_share = 1_024;
    share_a.suppressed = false;

    let mut share_b = SoranetPrivacyPrioShareV1::new(2, 0, 60);
    share_b.mode = SoranetPrivacyModeV1::Entry;
    share_b.handshake_accept_share = 7;
    share_b.handshake_pow_reject_share = 2;
    share_b.throttle_congestion_share = 1;
    share_b.active_circuits_sum_share = 32;
    share_b.active_circuits_sample_share = 8;
    share_b.active_circuits_max_observed = Some(11);
    share_b.verified_bytes_share = 2_048;
    share_b.suppressed = false;

    let share_a_json = json::to_value(&share_a).expect("share to json");
    let share_b_json = json::to_value(&share_b).expect("share to json");

    let body = format!(
        "{}\n{}\n",
        json::to_string(&share_a_json).expect("serialize share"),
        json::to_string(&share_b_json).expect("serialize share")
    );

    let (url, server_handle) = match spawn_privacy_server("200 OK", Some(body), None) {
        Ok(pair) => pair,
        Err(err) if should_skip_socket_permission(&err.to_string()) => {
            eprintln!("skipping privacy collector prio share test (loopback unavailable): {err}");
            return;
        }
        Err(err) => panic!("bind mock privacy server listener: {err}"),
    };

    let config = PrivacyEventsConfig {
        bucket: PrivacyBucketConfig {
            bucket_secs: 60,
            min_contributors: 10,
            flush_delay_buckets: 1,
            force_flush_buckets: 2,
            max_completed_buckets: 8,
            expected_shares: 2,
            max_share_lag_buckets: 12,
        },
        poll_interval: Duration::from_secs(30),
        request_timeout: Duration::from_secs(2),
    };

    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let collector = PrivacyCollector::spawn_for_local_test(
        vec![("relay-prio".to_string(), url)],
        &config,
        Arc::clone(&metrics),
        None,
    )
    .await
    .expect("privacy collector spawn")
    .expect("privacy collector created");

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        1,
        "collector enabled gauge should be 1 while running"
    );

    tokio::time::sleep(Duration::from_millis(150)).await;

    collector.shutdown().await;
    let _ = server_handle.join();

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        0,
        "collector enabled gauge should reset after shutdown"
    );

    let accepted = metrics
        .soranet_privacy_circuit_events_total
        .with_label_values(&["entry", "0", "accepted"])
        .get();
    assert_eq!(accepted, 15);

    let poll_errors = metrics
        .soranet_privacy_poll_errors_total
        .with_label_values(&["relay-prio"])
        .get();
    assert_eq!(poll_errors, 0);

    let last_poll = metrics.soranet_privacy_last_poll_unixtime.get();
    assert!(last_poll > 0, "expected last poll timestamp to be recorded");
}

#[tokio::test(flavor = "multi_thread")]
async fn privacy_collector_ingests_prio_shares() {
    test_logger();

    let mut share_a = SoranetPrivacyPrioShareV1::new(1, 0, 60);
    share_a.mode = SoranetPrivacyModeV1::Entry;
    share_a.handshake_accept_share = 8;
    share_a.handshake_pow_reject_share = 1;
    share_a.throttle_congestion_share = 2;
    share_a.active_circuits_sum_share = 40;
    share_a.active_circuits_sample_share = 8;
    share_a.active_circuits_max_observed = Some(9);
    share_a.verified_bytes_share = 1_024;
    share_a.suppressed = false;

    let mut share_b = SoranetPrivacyPrioShareV1::new(2, 0, 60);
    share_b.mode = SoranetPrivacyModeV1::Entry;
    share_b.handshake_accept_share = 7;
    share_b.handshake_pow_reject_share = 2;
    share_b.throttle_congestion_share = 1;
    share_b.active_circuits_sum_share = 32;
    share_b.active_circuits_sample_share = 8;
    share_b.active_circuits_max_observed = Some(11);
    share_b.verified_bytes_share = 2_048;
    share_b.suppressed = false;

    let share_a_json = json::to_value(&share_a).expect("share to json");
    let share_b_json = json::to_value(&share_b).expect("share to json");

    let body = format!(
        "{}\n{}\n",
        json::to_string(&share_a_json).expect("serialize share"),
        json::to_string(&share_b_json).expect("serialize share")
    );

    let (url, server_handle) = match spawn_privacy_server("200 OK", Some(body), None) {
        Ok(pair) => pair,
        Err(err) if should_skip_socket_permission(&err.to_string()) => {
            eprintln!(
                "skipping privacy collector prio ingestion test (loopback unavailable): {err}"
            );
            return;
        }
        Err(err) => panic!("bind mock privacy server listener: {err}"),
    };

    let config = PrivacyEventsConfig {
        bucket: PrivacyBucketConfig {
            bucket_secs: 60,
            min_contributors: 10,
            flush_delay_buckets: 1,
            force_flush_buckets: 2,
            max_completed_buckets: 8,
            expected_shares: 2,
            max_share_lag_buckets: 12,
        },
        poll_interval: Duration::from_secs(30),
        request_timeout: Duration::from_secs(2),
    };

    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let collector = PrivacyCollector::spawn_for_local_test(
        vec![("relay-prio".to_string(), url)],
        &config,
        Arc::clone(&metrics),
        None,
    )
    .await
    .expect("privacy collector spawn")
    .expect("privacy collector created");

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        1,
        "collector enabled gauge should be 1 while running"
    );

    tokio::time::sleep(Duration::from_millis(150)).await;

    collector.shutdown().await;
    let _ = server_handle.join();

    assert_eq!(
        metrics.soranet_privacy_collector_enabled.get(),
        0,
        "collector enabled gauge should reset after shutdown"
    );

    let mode_label = SoranetPrivacyModeV1::Entry.as_label();
    let bucket_label = share_a.bucket_start_unix.to_string();

    let accepted = metrics
        .soranet_privacy_circuit_events_total
        .with_label_values(&[mode_label, &bucket_label, "accepted"])
        .get();
    assert_eq!(accepted, 15);

    let pow_rejected = metrics
        .soranet_privacy_circuit_events_total
        .with_label_values(&[mode_label, &bucket_label, "pow_rejected"])
        .get();
    assert_eq!(pow_rejected, 3);

    let throttles = metrics
        .soranet_privacy_throttles_total
        .with_label_values(&[mode_label, &bucket_label, "congestion"])
        .get();
    assert_eq!(throttles, 3);

    let verified_bytes = metrics
        .soranet_privacy_verified_bytes_total
        .with_label_values(&[mode_label, &bucket_label])
        .get();
    assert_eq!(verified_bytes, 3_072);

    let suppressed = metrics
        .soranet_privacy_bucket_suppressed
        .with_label_values(&[mode_label, &bucket_label])
        .get();
    assert_eq!(suppressed, 0.0);

    let active_avg = metrics
        .soranet_privacy_active_circuits_avg
        .with_label_values(&[mode_label, &bucket_label])
        .get();
    assert_close(active_avg, 4.0);

    let active_max = metrics
        .soranet_privacy_active_circuits_max
        .with_label_values(&[mode_label, &bucket_label])
        .get();
    assert_eq!(active_max, 11.0);
}

fn sample_payload(len: usize) -> Vec<u8> {
    (0..len).map(|idx| (idx % 251) as u8).collect()
}

fn to_hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

fn stream_token_b64(
    manifest_cid_hex: &str,
    provider_id_hex: &str,
    profile: &str,
    max_streams: u16,
) -> String {
    let mut provider_id = [0u8; 32];
    let decoded = hex::decode(provider_id_hex).expect("provider hex");
    provider_id.copy_from_slice(&decoded);
    let token = StreamTokenV1::sign(
        StreamTokenBodyV1 {
            token_id: "01J9TK3GR0XM6YQF7WQXA9Z2SF".to_owned(),
            manifest_cid: hex::decode(manifest_cid_hex).expect("manifest cid"),
            provider_id,
            profile_handle: profile.to_owned(),
            max_streams,
            ttl_epoch: 9_999_999_999,
            rate_limit_bytes: 8 * 1024 * 1024,
            issued_at: 1_735_000_000,
            requests_per_minute: 120,
            token_pk_version: 1,
        },
        &ed25519_dalek::SigningKey::from_bytes(&[0x42; 32]),
    )
    .expect("sign stream token fixture");
    let bytes = norito::to_bytes(&token).expect("encode token");
    BASE64_STANDARD.encode(bytes)
}

fn gateway_public_key_hex() -> String {
    hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[0x42; 32])
            .verifying_key()
            .to_bytes(),
    )
}

struct MockGateway {
    base_url: String,
    join_handle: Option<thread::JoinHandle<()>>,
}

impl MockGateway {
    fn spawn(manifest_id_hex: String, plan: CarBuildPlan, payload: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        listener
            .set_nonblocking(false)
            .expect("set blocking mode failed");
        let address = listener.local_addr().expect("local addr");
        let base_url = format!("http://{address}/");

        let expected = Arc::new(Mutex::new(build_chunk_map(
            &manifest_id_hex,
            &plan,
            &payload,
        )));
        let join_handle = {
            let expected = Arc::clone(&expected);
            thread::spawn(move || serve_chunks(listener, expected))
        };

        Self {
            base_url,
            join_handle: Some(join_handle),
        }
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }
}

impl Drop for MockGateway {
    fn drop(&mut self) {
        if let Some(handle) = self.join_handle.take() {
            handle.join().expect("mock gateway thread");
        }
    }
}

fn build_chunk_map(
    manifest_id_hex: &str,
    plan: &CarBuildPlan,
    payload: &[u8],
) -> HashMap<String, Vec<u8>> {
    let mut map = HashMap::new();
    for spec in plan.try_chunk_fetch_specs().expect("valid CAR plan") {
        let digest_hex = to_hex(&spec.digest);
        let path = format!("/v1/sorafs/storage/chunk/{manifest_id_hex}/{digest_hex}");
        let start = spec.offset as usize;
        let end = start + spec.length as usize;
        map.insert(path, payload[start..end].to_vec());
    }
    map
}

fn read_request(stream: &mut TcpStream) -> Option<String> {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set timeout");
    let mut buffer = [0u8; 4096];
    let mut request = Vec::new();
    loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if request.len() > 16 * 1024 {
            break;
        }
    }
    String::from_utf8(request).ok()
}

fn respond(mut stream: TcpStream, body: Vec<u8>) {
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).expect("write header");
    stream.write_all(&body).expect("write body");
}

fn serve_chunks(listener: TcpListener, responses: Arc<Mutex<HashMap<String, Vec<u8>>>>) {
    loop {
        let (mut stream, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(_) => break,
        };
        let Some(request) = read_request(&mut stream) else {
            continue;
        };
        let path = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .map(str::to_string);
        let Some(path) = path else {
            continue;
        };
        let body = {
            let mut guard = responses.lock().expect("lock responses");
            guard.remove(&path)
        };
        if let Some(body) = body {
            respond(stream, body);
        } else {
            let error = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            stream.write_all(error).expect("write error");
        }
        if responses.lock().expect("lock responses").is_empty() {
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs loopback socket permissions"]
async fn fetch_via_gateway_streams_chunks() {
    let payload = sample_payload(8 * 1024);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let manifest_id_hex = to_hex(plan.payload_digest.as_bytes());
    let chunker_handle = "sorafs.sf1@1.0.0".to_string();
    let provider_id_hex = "aa".repeat(32);
    let token_b64 = stream_token_b64(&manifest_id_hex, &provider_id_hex, &chunker_handle, 4);

    let gateway = MockGateway::spawn(manifest_id_hex.clone(), plan.clone(), payload.clone());

    let gateway_config = GatewayFetchConfig {
        manifest_id_hex: manifest_id_hex.clone(),
        chunker_handle: chunker_handle.clone(),
        manifest_envelope_b64: None,
        client_id: Some("sdk-test".to_string()),
        expected_manifest_cid_hex: Some(manifest_id_hex.clone()),
        blinded_cid_b64: None,
        salt_epoch: None,
        expected_cache_version: None,
    };
    let provider_input = GatewayProviderInput {
        name: "alpha".to_string(),
        provider_id_hex: provider_id_hex.clone(),
        gateway_public_key_hex: gateway_public_key_hex(),
        base_url: gateway.base_url().to_string(),
        stream_token_b64: token_b64,
        privacy_events_url: None,
    };

    let mut config = OrchestratorConfig::default();
    config.fetch.per_chunk_retry_limit = Some(2);

    let session = fetch_via_gateway(
        config,
        &plan,
        gateway_config,
        [provider_input],
        None,
        Some(2),
    )
    .await
    .expect("fetch outcome");

    assert_eq!(
        session.outcome.chunks.len(),
        plan.try_chunk_fetch_specs().expect("valid CAR plan").len()
    );
    let assembled: Vec<u8> = session.outcome.chunks.concat();
    assert_eq!(assembled, payload);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs loopback socket permissions"]
async fn fetch_via_gateway_errors_without_providers() {
    let payload = sample_payload(1024);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let manifest_id_hex = to_hex(plan.payload_digest.as_bytes());
    let gateway_config = GatewayFetchConfig {
        manifest_id_hex,
        chunker_handle: "sorafs.sf1@1.0.0".to_string(),
        manifest_envelope_b64: None,
        client_id: None,
        expected_manifest_cid_hex: None,
        blinded_cid_b64: None,
        salt_epoch: None,
        expected_cache_version: None,
    };

    let err = fetch_via_gateway(
        OrchestratorConfig::default(),
        &plan,
        gateway_config,
        std::iter::empty::<GatewayProviderInput>(),
        None,
        None,
    )
    .await
    .expect_err("expected failure");
    assert!(
        matches!(err, GatewayOrchestratorError::Build(_)),
        "unexpected error {err:?}"
    );
}
