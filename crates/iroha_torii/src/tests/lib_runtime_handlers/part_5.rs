include!("part_5_pipeline_cache.rs");
async fn pipeline_status_response(
    app: SharedAppState,
    hash: String,
    scope: Option<&str>,
    diagnostic: &'static str,
) -> Response {
    super::handler_pipeline_transaction_status(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static("application/json"),
        )),
        crate::NoritoStringQuery(PipelineStatusQuery {
            hash: Some(hash),
            scope: scope.map(str::to_owned),
        }),
    )
    .await
    .expect(diagnostic)
}
#[test]
#[ignore = "load profile; run explicitly with --ignored --nocapture"]
fn pipeline_status_cache_prune_load_profile() {
    const WARMUP_SAMPLES: usize = 4;
    const SAMPLES: usize = 32;
    const CACHE_ITEMS: u64 = 2_048;
    let fixtures = (1..=CACHE_ITEMS)
        .map(|height| {
            let (block, _) = make_signed_block(height, None);
            let header = block.header();
            let tx_hash = block.external_transactions().next().expect("tx").hash();
            (header.height(), header.hash(), tx_hash)
        })
        .collect::<Vec<_>>();
    let run_iteration = |sample_index: usize| {
        let cache = PipelineStatusCache::with_limits(512, Duration::from_secs(1));
        let now = Instant::now();
        let stale = now
            .checked_sub(Duration::from_secs(5))
            .expect("time subtraction");
        for (index, (height, block_hash, tx_hash)) in fixtures.iter().enumerate() {
            let observed_at = if index % 2 == 0 {
                stale
            } else {
                now + Duration::from_nanos((index + sample_index) as u64)
            };
            cache.record_entry_inner(
                *tx_hash,
                PipelineStatusEntry::at_time(
                    PipelineStatusKind::Queued,
                    Some(*height),
                    None,
                    observed_at,
                ),
            );
            cache.record_pending_block(
                *height,
                PendingBlockStatus {
                    kind: PipelineStatusKind::Committed,
                    block_hash: *block_hash,
                    observed_at,
                },
            );
        }
        let start = Instant::now();
        cache.prune(now);
        let elapsed = start.elapsed();
        std::hint::black_box((cache.entries.len(), cache.pending_blocks.len()));
        elapsed
    };
    for sample_index in 0..WARMUP_SAMPLES {
        std::hint::black_box(run_iteration(sample_index));
    }
    let mut samples = Vec::with_capacity(SAMPLES);
    let wall_start = Instant::now();
    for sample_index in 0..SAMPLES {
        samples.push(run_iteration(sample_index + WARMUP_SAMPLES));
    }
    crate::profile_stats::print_profile(
        "hot_path",
        "pipeline_status_cache_prune_pressure",
        samples,
        WARMUP_SAMPLES,
        1,
        wall_start.elapsed(),
    );
}
#[test]
fn parse_signed_transaction_hash_rejects_invalid() {
    assert!(parse_signed_transaction_hash("not-a-hash").is_err());
    let canonical = HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::new(
        b"pipeline-status-exact-hash",
    ))
    .to_string();
    assert!(parse_signed_transaction_hash(&canonical).is_ok());
    for retired in [
        canonical.to_ascii_uppercase(),
        format!(" {canonical}"),
        format!("{canonical} "),
        format!("{}0", &canonical[..63]),
    ] {
        assert!(
            parse_signed_transaction_hash(&retired).is_err(),
            "noncanonical hash spelling must fail: {retired:?}"
        );
    }

    let unknown_query = format!(r#"{{"hash":"{canonical}","legacy_scope":"auto"}}"#);
    assert!(
        norito::json::from_str::<PipelineStatusQuery>(&unknown_query).is_err(),
        "pipeline status query must reject unknown compatibility fields"
    );
}
#[tokio::test]
async fn pipeline_status_string_query_preserves_decimal_hash_and_whitespace() {
    use axum::extract::FromRequestParts as _;
    let hash = "11".repeat(32);
    let padded_hash = format!(" {hash} ");
    let request = axum::http::Request::builder()
        .uri(format!(
            "/v1/pipeline/transactions/status?hash=+{hash}+&scope=%20local%20"
        ))
        .body(())
        .expect("pipeline status request");
    let (mut parts, _) = request.into_parts();
    let crate::NoritoStringQuery(query) =
        crate::NoritoStringQuery::<PipelineStatusQuery>::from_request_parts(&mut parts, &())
            .await
            .expect("pipeline status string query should decode");
    assert_eq!(query.hash.as_deref(), Some(padded_hash.as_str()));
    assert_eq!(query.scope.as_deref(), Some(" local "));
}
#[tokio::test]
async fn pipeline_status_handler_returns_queued() {
    let keypair =
        checked_torii_test_ed25519_keypair(0x28, "derive Torii queued-status fixture key");
    let authority = AccountId::new(keypair.public_key().clone());
    let app = mk_app_state_for_tests_with_world(world_with_account(&authority));
    let tx = checked_torii_test_transaction(
        TransactionBuilder::new(
            *app.state.network_id_ref(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log {
            level: Level::INFO,
            msg: "queued".to_string(),
        }]),
        &keypair,
        "sign Torii queued-status fixture transaction",
    );
    let params = app.state.world.view().parameters().clone();
    let max_clock_drift = params.sumeragi().max_clock_drift();
    let tx_limits = params.transaction();
    let crypto_cfg = app.state.crypto();
    let accepted = AcceptedTransaction::accept(
        tx.clone(),
        app.state.network_id_ref(),
        max_clock_drift,
        tx_limits,
        crypto_cfg.as_ref(),
    )
    .expect("accepted");
    app.queue
        .push(accepted, app.state.view())
        .expect("queue push");
    let resp =
        pipeline_status_response(app.clone(), tx.hash().to_string(), Some("local"), "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    let status_kind = payload
        .get("status")
        .and_then(|status| status.get("kind"))
        .and_then(norito::json::Value::as_str);
    assert_eq!(status_kind, Some("Queued"));
    let resp_entry = pipeline_status_response(
        app.clone(),
        tx.hash_as_entrypoint().to_string(),
        Some("local"),
        "ok",
    )
    .await;
    assert_eq!(resp_entry.status(), StatusCode::OK);
    let payload_entry = torii_json_body(resp_entry).await;
    let status_kind_entry = payload_entry
        .get("status")
        .and_then(|status| status.get("kind"))
        .and_then(norito::json::Value::as_str);
    assert_eq!(status_kind_entry, Some("Queued"));
}
#[tokio::test]
async fn pipeline_status_handler_returns_typed_norito_when_requested() {
    use iroha_torii_shared::PipelineTransactionStatusResponse;
    let keypair = checked_torii_test_ed25519_keypair(0x29, "derive Torii typed-status fixture key");
    let authority = AccountId::new(keypair.public_key().clone());
    let app = mk_app_state_for_tests_with_world(world_with_account(&authority));
    let tx = checked_torii_test_transaction(
        TransactionBuilder::new(
            *app.state.network_id_ref(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log {
            level: Level::INFO,
            msg: "queued".to_string(),
        }]),
        &keypair,
        "sign Torii typed-status fixture transaction",
    );
    let params = app.state.world.view().parameters().clone();
    let max_clock_drift = params.sumeragi().max_clock_drift();
    let tx_limits = params.transaction();
    let crypto_cfg = app.state.crypto();
    let accepted = AcceptedTransaction::accept(
        tx.clone(),
        app.state.network_id_ref(),
        max_clock_drift,
        tx_limits,
        crypto_cfg.as_ref(),
    )
    .expect("accepted");
    app.queue
        .push(accepted, app.state.view())
        .expect("queue push");
    let resp = super::handler_pipeline_transaction_status(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
        )),
        crate::NoritoStringQuery(PipelineStatusQuery {
            hash: Some(tx.hash().to_string()),
            scope: Some("local".to_owned()),
        }),
    )
    .await
    .expect("ok");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some(crate::utils::NORITO_MIME_TYPE)
    );
    let bytes = torii_body_bytes(resp, "body").await;
    let payload: PipelineTransactionStatusResponse =
        norito::decode_from_bytes(&bytes).expect("typed norito response");
    assert_eq!(payload.status.kind, "Queued");
    assert_eq!(payload.resolved_from, "queue");
}
#[tokio::test]
async fn pipeline_preflight_handler_returns_json_snapshot() {
    let app = mk_app_state_for_tests();
    let expected_block_cadence_ms = app
        .state
        .world_view()
        .parameters()
        .sumeragi()
        .block_cadence_ms()
        .get();
    let resp = super::handler_pipeline_preflight(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
    )
    .await
    .expect("ok");
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload.get("schema_version"),
        Some(&norito::json::Value::from(1_u64))
    );
    assert_eq!(
        payload
            .get("sumeragi")
            .and_then(|value| value.get("block_cadence_ms")),
        Some(&norito::json::Value::from(expected_block_cadence_ms))
    );
    assert_eq!(
        payload.get("queue").and_then(|value| value.get("size")),
        Some(&norito::json::Value::from(0_u64))
    );
    let pipeline = payload
        .get("pipeline")
        .and_then(norito::json::Value::as_object)
        .expect("preflight payload should expose pipeline settings");
    assert!(
        pipeline.get("signature_batch_max").is_none(),
        "preflight payload must not expose the retired aggregate signature-batch field"
    );
    for field in [
        "signature_batch_max_ed25519",
        "signature_batch_max_secp256k1",
        "signature_batch_max_pqc",
        "signature_batch_max_bls",
    ] {
        assert!(
            pipeline.get(field).is_some(),
            "preflight payload must expose {field}"
        );
    }
    assert!(
        payload
            .get("fees")
            .and_then(norito::json::Value::as_object)
            .is_some(),
        "preflight payload should expose Nexus fee settings"
    );
}
#[tokio::test]
async fn pipeline_preflight_handler_returns_typed_norito_when_requested() {
    let app = mk_app_state_for_tests();
    let expected_block_cadence_ms = app
        .state
        .world_view()
        .parameters()
        .sumeragi()
        .block_cadence_ms()
        .get();
    let resp = super::handler_pipeline_preflight(
        State(app.clone()),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
        )),
    )
    .await
    .expect("ok");
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some(crate::utils::NORITO_MIME_TYPE)
    );
    let bytes = torii_body_bytes(resp, "body").await;
    let payload: routing::PipelinePreflightResponse =
        norito::decode_from_bytes(&bytes).expect("typed norito response");
    assert_eq!(payload.schema_version, 1);
    assert_eq!(payload.queue.size, 0);
    assert_eq!(payload.sumeragi.block_cadence_ms, expected_block_cadence_ms);
    assert!(
        payload
            .fees
            .successful_claim_fee_exempt_authorities
            .is_empty()
    );
    assert_eq!(
        payload.pipeline.ivm_max_cycles_upper_bound,
        app.state
            .pipeline_snapshot()
            .ivm_max_cycles_upper_bound
            .get()
    );
    assert_eq!(
        payload.pipeline.ivm_admission_cycle_limit,
        app.state.ivm_admission_cycle_limit().get()
    );
}
#[tokio::test]
async fn pipeline_status_global_read_skips_non_terminal_local_cache() {
    let app = mk_app_state_for_tests();
    let tx_hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([0x74; Hash::LENGTH]));
    app.pipeline_status_cache.record_entry(
        tx_hash,
        PipelineStatusEntry::fresh(PipelineStatusKind::Queued, None, None),
    );
    let response = execute_pipeline_status_local_read(
        &app,
        &PipelineStatusQuery {
            hash: Some(tx_hash.to_string()),
            scope: Some("global".to_owned()),
        },
        ResponseFormat::Json,
        None,
    )
    .expect("global local observation");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    for scope in [
        PipelineStatusReadScope::Global,
        PipelineStatusReadScope::Local,
    ] {
        for format in [ResponseFormat::Json, ResponseFormat::Norito] {
            use axum::{Router, routing::get};
            use tower::ServiceExt as _;
            let response = execute_pipeline_status_local_read(
                &app,
                &PipelineStatusQuery {
                    hash: Some(tx_hash.to_string()),
                    scope: Some(scope.as_str().to_owned()),
                },
                format,
                None,
            )
            .expect("exact absence");
            let response = Arc::new(parking_lot::Mutex::new(Some(response)));
            let router = Router::new()
                .route(
                    "/status",
                    get(move || {
                        let response = response.lock().take().expect("one request");
                        async move { response }
                    }),
                )
                .layer(axum::middleware::from_fn(
                    crate::enforce_typed_error_contract,
                ));
            let accept = if matches!(format, ResponseFormat::Json) {
                "application/json"
            } else {
                crate::utils::NORITO_MIME_TYPE
            };
            let response = router
                .oneshot(
                    axum::http::Request::builder()
                        .uri("/status")
                        .header("Accept", accept)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("middleware");
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            let body = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .expect("body");
            let envelope: ErrorEnvelope = if matches!(format, ResponseFormat::Json) {
                norito::json::from_slice(&body).expect("JSON")
            } else {
                norito::decode_from_bytes(&body).expect("native")
            };
            assert_eq!(
                envelope.code(),
                iroha_torii_shared::PIPELINE_TRANSACTION_STATUS_NOT_FOUND_CODE
            );
            assert!(
                envelope
                    .details
                    .unwrap()
                    .pipeline_transaction_status_not_found
                    .unwrap()
                    .matches(&tx_hash, scope.as_str())
            );
        }
    }
}
#[test]
fn pipeline_status_local_read_evicts_stale_queued_cache() {
    let app = mk_app_state_for_tests();
    let tx_hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([0x75; Hash::LENGTH]));
    app.pipeline_status_cache.record_entry(
        tx_hash,
        PipelineStatusEntry::fresh(PipelineStatusKind::Queued, None, None),
    );
    let response = execute_pipeline_status_local_read(
        &app,
        &PipelineStatusQuery {
            hash: Some(tx_hash.to_string()),
            scope: Some("local".to_owned()),
        },
        ResponseFormat::Json,
        None,
    )
    .expect("local absence observation");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(app.pipeline_status_cache.lookup(&tx_hash).is_none());
}
#[cfg(feature = "connect")]
struct FreshQueuePlanIngressFixture {
    peer: SharedAppState,
    journal_dir: Arc<tempfile::TempDir>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<tokio::task::JoinHandle<()>>,
}
#[cfg(feature = "connect")]
impl FreshQueuePlanIngressFixture {
    fn assert_durable(&self, app: &SharedAppState, transaction: &SignedTransaction) {
        let mut bindings = Vec::new();
        for (name, receiver) in [("local", app), ("peer", &self.peer)] {
            assert!(
                receiver
                    .queue
                    .contains_pending_hash(transaction.hash_as_entrypoint(), &receiver.state,)
            );
            assert!(
                !receiver
                    .state
                    .queue_plan_admission_registry_entrypoint_present(
                        transaction.hash_as_entrypoint(),
                    )
                    .expect("coherent canonical registry"),
                "this fixture must exercise fresh receipt admission, not canonical retry"
            );
            let accepted = routing::accept_transaction_for_ingress(
                receiver.state.clone(),
                TransactionEntrypoint::External(transaction.clone()),
                &receiver.telemetry,
            )
            .expect("inspect the actually admitted signed input");
            let claim = receiver
                .queue
                .durable_plan_admission_claim_with_state(&accepted, &receiver.state)
                .expect("original durable claim is coherent")
                .expect("real receipt receiver retains its original journal owner");
            assert!(claim.global_admission_identity.is_some());
            bindings.push(
                iroha_core::torii_proxy::queue_plan_binding_from_durable_admission(&claim)
                    .expect("original receipt binding"),
            );
            assert!(
                std::fs::metadata(self.journal_dir.path().join(format!("{name}.norito")))
                    .expect("actual receiver journal")
                    .len()
                    > 0
            );
        }
        assert_eq!(
            bindings[0], bindings[1],
            "both real authorities admitted the exact same binding"
        );
    }

    async fn finish(mut self) {
        let _ = self
            .shutdown
            .take()
            .expect("one peer shutdown owner")
            .send(());
        tokio::time::timeout(
            Duration::from_secs(5),
            self.server.take().expect("one peer task"),
        )
        .await
        .expect("signed peer should shut down")
        .expect("signed peer should finish");
    }
}
#[cfg(feature = "connect")]
impl Drop for FreshQueuePlanIngressFixture {
    fn drop(&mut self) {
        // A failed assertion still closes the server without aborting an in-flight receipt.
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}
#[cfg(feature = "connect")]
#[inline(never)]
fn seed_fresh_queue_plan_submitter_for_test(state: &IrohaState, authority: &AccountId) {
    let missing = state.view().world().account(authority).is_err();
    if !missing {
        return;
    }
    // End this large StateBlock frame before entering the validator setup frames.
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(1).unwrap(),
        None,
        None,
        0,
        0,
    ));
    let mut tx = block.transaction();
    Register::account(Account::new(authority.clone()))
        .execute(&ALICE_ID, &mut tx)
        .expect("seed original universal submitter account");
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("publish fixture account");
}
#[cfg(feature = "connect")]
fn install_fresh_queue_plan_authorities_for_test(
    app: &mut SharedAppState,
    signers: &[KeyPair],
    local_index: usize,
    transactions: &[&SignedTransaction],
) {
    let app = Arc::get_mut(app).expect("unique fresh ingress app");
    app.local_peer_id = Some(PeerId::new(signers[local_index].public_key().clone()));
    app.torii_proxy_bridge_signer = signers[local_index].clone();
    let state = Arc::get_mut(&mut app.state).expect("unique fresh ingress State");
    for transaction in transactions {
        assert_eq!(
            transaction.admission_intent(),
            TransactionAdmissionIntent::QueuePlanSynced
        );
        assert!(
            !state
                .queue_plan_admission_registry_entrypoint_present(transaction.hash_as_entrypoint(),)
                .expect("empty canonical admission registry")
        );
        seed_fresh_queue_plan_submitter_for_test(state, transaction.authority());
    }
    let bindings = signers
        .iter()
        .enumerate()
        .map(|(index, signer)| {
            let validator = AccountId::new(signer.public_key().clone());
            ensure_runtime_peer_binding_for_test(
                state,
                &validator,
                signer,
                &format!("fresh-ingress-{index}"),
            );
            (validator, PeerId::new(signer.public_key().clone()))
        })
        .collect::<Vec<_>>();
    let mut topology = state.commit_topology.block();
    topology.clear();
    for (_, peer) in &bindings {
        topology.push(peer.clone());
    }
    topology.commit();
    install_lane_manifest_registry_for_test(state, &[(LaneId::SINGLE, bindings)]);
    app.sumeragi = Some(queue_plan_capacity_handle_for_test(
        *state.network_id_ref(),
        iroha_data_model::block::consensus_v2::recommended_data_availability_layout(),
        signers,
    ));
}
#[cfg(feature = "connect")]
async fn fresh_queue_plan_ingress_for_test(
    app: &mut SharedAppState,
    transactions: &[&SignedTransaction],
) -> FreshQueuePlanIngressFixture {
    fresh_queue_plan_ingress_with_peer_for_test(app, mk_app_state_for_tests(), transactions).await
}
#[cfg(feature = "connect")]
async fn fresh_queue_plan_ingress_with_peer_for_test(
    app: &mut SharedAppState,
    mut peer: SharedAppState,
    transactions: &[&SignedTransaction],
) -> FreshQueuePlanIngressFixture {
    // Same real four-authority path as the live-pending regression below. The
    // origin and signed HTTP receiver each persist a claim before their receipt.
    let signers = (0_u8..4)
        .map(|index| {
            checked_torii_test_keypair_from_seed_byte(
                0xe0 + index,
                Algorithm::BlsNormal,
                "fresh QueuePlan receipt authority",
            )
        })
        .collect::<Vec<_>>();
    install_fresh_queue_plan_authorities_for_test(app, &signers, 0, transactions);
    install_fresh_queue_plan_authorities_for_test(&mut peer, &signers, 1, transactions);
    let journal_dir = Arc::new(tempfile::tempdir().expect("fresh QueuePlan receiver journals"));
    for (name, receiver) in [("local", &*app), ("peer", &peer)] {
        receiver
            .queue
            .install_plan_journal(
                &journal_dir.path().join(format!("{name}.norito")),
                1024 * 1024,
                true,
            )
            .expect("install original receiver journal");
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind real receipt receiver");
    let peer_url = format!("http://{}/", listener.local_addr().unwrap());
    let validators = signers
        .iter()
        .enumerate()
        .map(|(index, signer)| {
            (
                AccountId::new(signer.public_key().clone()),
                PeerId::new(signer.public_key().clone()),
                (index == 1).then_some(peer_url.as_str()),
            )
        })
        .collect::<Vec<_>>();
    for receiver in [&*app, &peer] {
        install_lane_manifest_registry_with_torii_urls_for_test(
            &receiver.state,
            &[(LaneId::SINGLE, validators.clone())],
        );
    }
    let plan = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    let context = app
        .queue
        .plan_admission_context_with_state(&app.state, &plan)
        .expect("original route authority");
    assert_eq!(single_route_queue_plan_authorities(&context).len(), 4);
    assert_eq!(
        context,
        peer.queue
            .plan_admission_context_with_state(&peer.state, &plan)
            .expect("peer route authority")
    );
    let layer = axum::middleware::from_fn_with_state::<
        _,
        _,
        (axum::extract::State<SharedAppState>, axum::extract::Request),
    >(
        peer.clone(),
        operator_signatures::enforce_torii_proxy_peer_signature,
    );
    let router = axum::Router::new()
        .route(
            TORII_INTERNAL_PROXY_HTTP_PATH,
            axum::routing::post(handler_internal_torii_proxy_request).layer(layer),
        )
        .with_state(peer.clone());
    let (shutdown, requested) = tokio::sync::oneshot::channel();
    let journal_owner = journal_dir.clone();
    let server = tokio::spawn(async move {
        // Keep both paths alive through graceful shutdown even if the test unwinds.
        let _journal_owner = journal_owner;
        axum::serve(listener, router.into_make_service())
            .with_graceful_shutdown(async move {
                let _ = requested.await;
            })
            .await
            .expect("serve authenticated fresh receipts");
    });
    FreshQueuePlanIngressFixture {
        peer,
        journal_dir,
        shutdown: Some(shutdown),
        server: Some(server),
    }
}
#[cfg(feature = "connect")]
fn signed_queue_plan_log_for_test(
    network_id: NetworkId,
    authority: AccountId,
    message: &str,
    keypair: &KeyPair,
) -> SignedTransaction {
    TransactionBuilder::new(
        network_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, message.to_owned())])
    .with_admission_intent(TransactionAdmissionIntent::QueuePlanSynced)
    .sign(keypair.private_key())
}
#[cfg(feature = "connect")]
fn lifecycle_transaction_with_nonce_for_test(
    app: &SharedAppState,
    key: &KeyPair,
    certificate: &ThresholdKeyLifecycleCertificateV1,
    nonce: u32,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        *app.state.network_id_ref(),
        AccountId::new(key.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([ApplyThresholdKeyLifecycleCertificateV1 {
        certificate: certificate.clone(),
    }])
    .with_admission_intent(TransactionAdmissionIntent::Ordinary);
    builder.set_nonce(NonZeroU32::new(nonce).expect("distinct nonzero fixture nonce"));
    builder.sign(key.private_key())
}
#[cfg(feature = "connect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pipeline_status_local_read_keeps_live_pending_queued_cache() {
    // Public Log admission requires an exact QueuePlan certificate. Keep four real
    // authorities and obtain f+1 receipts from the local queue and a signed HTTP
    // peer request; neither a lifecycle intent nor an injected queue entry tests
    // the public handler's live-pending path.
    let signers = (0_u8..4)
        .map(|offset| {
            checked_torii_test_keypair_from_seed_byte(
                0xd8_u8.wrapping_add(offset),
                Algorithm::BlsNormal,
                "derive live pending QueuePlan authority",
            )
        })
        .collect::<Vec<_>>();
    let (mut app, request) = incoming_proxy_submit_fixture_with_validator_signers(
        0xd8,
        ToriiProxyTransactionAdmissionV1::QueuePlanSynced,
        &signers,
    );
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .high_load_tx_threshold = usize::MAX;
    let (mut peer_app, _) = incoming_proxy_submit_fixture_with_validator_signers(
        0xd8,
        ToriiProxyTransactionAdmissionV1::QueuePlanSynced,
        &signers,
    );
    {
        let peer = Arc::get_mut(&mut peer_app).expect("unique peer app state");
        peer.local_peer_id = Some(PeerId::from(signers[1].public_key().clone()));
        peer.torii_proxy_bridge_signer = signers[1].clone();
        peer.high_load_tx_threshold = usize::MAX;
    }
    let journal_dir = tempfile::tempdir().expect("live pending QueuePlan journals");
    for (name, receiver) in [("local", &app), ("peer", &peer_app)] {
        receiver
            .queue
            .install_plan_journal(
                &journal_dir.path().join(format!("{name}.norito")),
                1024 * 1024,
                true,
            )
            .expect("install actual receiver QueuePlan journal");
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind live pending authority");
    let peer_url = format!(
        "http://{}/",
        listener
            .local_addr()
            .expect("live pending authority address")
    );
    let validators = signers
        .iter()
        .enumerate()
        .map(|(index, signer)| {
            (
                AccountId::new(signer.public_key().clone()),
                PeerId::from(signer.public_key().clone()),
                (index == 1).then_some(peer_url.as_str()),
            )
        })
        .collect::<Vec<_>>();
    let lanes = [(LaneId::SINGLE, validators)];
    for receiver in [&app, &peer_app] {
        install_lane_manifest_registry_with_torii_urls_for_test(&receiver.state, &lanes);
    }
    let plan = RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    let context = app
        .queue
        .plan_admission_context_with_state(&app.state, &plan)
        .expect("local live pending authority context");
    assert_eq!(single_route_queue_plan_authorities(&context).len(), 4);
    assert_eq!(
        context,
        peer_app
            .queue
            .plan_admission_context_with_state(&peer_app.state, &plan)
            .expect("peer live pending authority context"),
        "both durable receivers must authenticate the same canonical route and roster"
    );
    let peer_layer = axum::middleware::from_fn_with_state::<
        _,
        _,
        (axum::extract::State<SharedAppState>, axum::extract::Request),
    >(
        peer_app.clone(),
        operator_signatures::enforce_torii_proxy_peer_signature,
    );
    let router = axum::Router::new()
        .route(
            TORII_INTERNAL_PROXY_HTTP_PATH,
            axum::routing::post(handler_internal_torii_proxy_request).layer(peer_layer),
        )
        .with_state(peer_app.clone());
    let (shutdown, shutdown_requested) = tokio::sync::oneshot::channel();
    let peer_task = tokio::spawn(async move {
        axum::serve(listener, router.into_make_service())
            .with_graceful_shutdown(async move {
                let _ = shutdown_requested.await;
            })
            .await
            .expect("serve actual signed QueuePlan receiver");
    });
    let TransactionEntrypoint::External(transaction) =
        queue_plan_synced_test_entrypoint(&request).clone()
    else {
        panic!("live pending fixture must retain its signed external transaction")
    };
    let tx_hash = transaction.hash();
    let response = super::handler_post_transaction(
        State(app.clone()),
        HeaderMap::new(),
        None,
        versioned_signed_for_test(&transaction),
    )
    .await
    .expect("accepted")
    .into_response();
    let status = response.status();
    let body = torii_body_bytes(response, "live pending admission response").await;
    let _ = shutdown.send(());
    tokio::time::timeout(Duration::from_secs(5), peer_task)
        .await
        .expect("signed QueuePlan receiver should shut down")
        .expect("signed QueuePlan receiver should finish");
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "actual certified handler admission: {}",
        String::from_utf8_lossy(&body)
    );
    assert!(
        peer_app
            .queue
            .contains_pending_hash(transaction.hash_as_entrypoint(), &peer_app.state),
        "the second authenticated authority must have durably admitted the same input"
    );
    assert!(
        app.queue
            .contains_pending_hash(transaction.hash_as_entrypoint(), &app.state),
        "fixture transaction should remain pending in the live queue"
    );
    app.pipeline_status_cache.record_entry(
        tx_hash.clone(),
        PipelineStatusEntry::fresh(PipelineStatusKind::Queued, None, None),
    );
    let response = execute_pipeline_status_local_read(
        &app,
        &PipelineStatusQuery {
            hash: Some(tx_hash.to_string()),
            scope: Some("local".to_owned()),
        },
        ResponseFormat::Json,
        None,
    )
    .expect("local reads should keep genuinely pending queued cache entries");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(app.pipeline_status_cache.lookup(&tx_hash).is_some());
}
#[test]
fn pipeline_status_local_read_keeps_approved_cache() {
    let app = mk_app_state_for_tests();
    let tx_hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([0x75; Hash::LENGTH]));
    app.pipeline_status_cache.record_entry(
        tx_hash,
        PipelineStatusEntry::fresh(PipelineStatusKind::Approved, None, None),
    );
    let response = execute_pipeline_status_local_read(
        &app,
        &PipelineStatusQuery {
            hash: Some(tx_hash.to_string()),
            scope: Some("local".to_owned()),
        },
        ResponseFormat::Json,
        None,
    )
    .expect("local reads should keep block-pipeline cache entries");
    assert_eq!(response.status(), StatusCode::OK);
}
#[tokio::test]
async fn pipeline_status_handler_uses_dedicated_rate_limiter() {
    let mut app = mk_app_state_for_tests();
    let (block, entrypoint_hash) = make_signed_block(1, None);
    let tx_hash = store_and_index_transaction_details_block(&app, block, entrypoint_hash);
    {
        let app_mut = Arc::get_mut(&mut app).expect("unique app state");
        app_mut.rate_limiter = limits::RateLimiter::new(Some(1), Some(1));
        app_mut.pipeline_status_rate_limiter = limits::RateLimiter::new(Some(2), Some(2));
    }
    let headers = HeaderMap::new();
    let remote_ip = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let rate_key = rate_limit_key(
        &headers,
        Some(remote_ip),
        "v1/pipeline/transactions/status",
        app.authenticated_api_token_principal(&headers),
    );
    assert!(limits::allow_conditionally(&app.rate_limiter, &rate_key, true).await);
    assert!(!limits::allow_conditionally(&app.rate_limiter, &rate_key, true).await);
    let resp = super::handler_pipeline_transaction_status(
        State(app),
        headers,
        crate::loopback_connect_info(),
        None,
        crate::NoritoStringQuery(PipelineStatusQuery {
            hash: Some(tx_hash.to_string()),
            scope: Some("local".to_owned()),
        }),
    )
    .await
    .expect("pipeline status should bypass the general query limiter");
    assert_eq!(resp.status(), StatusCode::OK);
}
#[tokio::test]
async fn pipeline_status_handler_cache_hit_ignores_tx_rate_limiter_pressure() {
    let mut app = mk_app_state_for_tests();
    let tx_hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([0x72; Hash::LENGTH]));
    {
        let app_mut = Arc::get_mut(&mut app).expect("unique app state");
        app_mut.tx_rate_limiter = limits::RateLimiter::new(Some(1), Some(1));
        app_mut.pipeline_status_cache.record_entry(
            tx_hash,
            PipelineStatusEntry::fresh(PipelineStatusKind::Applied, None, None),
        );
    }
    assert!(app.tx_rate_limiter.allow("pipeline-status-test").await);
    assert!(!app.tx_rate_limiter.allow("pipeline-status-test").await);
    let resp = pipeline_status_response(
        app,
        tx_hash.to_string(),
        Some("local"),
        "cached pipeline status should stay available under tx-ingress pressure",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
}
#[tokio::test]
async fn pipeline_status_handler_charges_cache_hits_before_local_reads() {
    let mut app = mk_app_state_for_tests();
    let tx_hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([0x73; Hash::LENGTH]));
    {
        let app_mut = Arc::get_mut(&mut app).expect("unique app state");
        app_mut.pipeline_status_rate_limiter = limits::RateLimiter::new(Some(1), Some(1));
        app_mut.pipeline_status_cache.record_entry(
            tx_hash,
            PipelineStatusEntry::fresh(PipelineStatusKind::Applied, None, None),
        );
    }
    let headers = HeaderMap::new();
    let remote_ip = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let rate_key = rate_limit_key(
        &headers,
        Some(remote_ip),
        "v1/pipeline/transactions/status",
        app.authenticated_api_token_principal(&headers),
    );
    assert!(limits::allow_conditionally(&app.pipeline_status_rate_limiter, &rate_key, true).await);
    assert!(!limits::allow_conditionally(&app.pipeline_status_rate_limiter, &rate_key, true).await);
    let error = super::handler_pipeline_transaction_status(
        State(app),
        headers,
        crate::loopback_connect_info(),
        None,
        crate::NoritoStringQuery(PipelineStatusQuery {
            hash: Some(tx_hash.to_string()),
            scope: Some("local".to_owned()),
        }),
    )
    .await
    .expect_err("cached pipeline status must not bypass the pipeline-status limiter");
    assert_eq!(
        error.into_response().status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}
#[test]
fn pipeline_fastpq_recovery_batch_is_canonical_and_budgeted_under_ambient_flags() {
    use base64::Engine as _;

    let mut batch = fastpq_prover::TransitionBatch::new(
        fastpq_prover::AXT_DEFAULT_PARAMETER,
        fastpq_prover::PublicInputs::default(),
    );
    batch.push(fastpq_prover::StateTransition::new(
        b"metadata/key".to_vec(),
        b"before".to_vec(),
        b"after".to_vec(),
        fastpq_prover::OperationKind::MetaSet,
    ));
    let model = fastpq_prover::transition_batch_to_model(&batch);
    let canonical = norito::encode_canonical(&model).unwrap();
    let expected_base64 = base64::engine::general_purpose::STANDARD.encode(&canonical);
    for flags in
        (u8::MIN..=u8::MAX).filter(|&flags| norito::core::validate_header_flags(flags).is_ok())
    {
        let _ambient = norito::core::DecodeFlagsGuard::enter(flags);
        for reconstructed in [false, true] {
            let mut used = PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES - canonical.len();
            let (encoded, actual_reconstructed) =
                encode_fastpq_recovery_batch(&batch, reconstructed, &mut used).unwrap();
            assert_eq!(encoded, expected_base64);
            assert_eq!(actual_reconstructed, reconstructed);
            assert_eq!(used, PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES);
            assert_eq!(norito::core::effective_decode_flags(), Some(flags));
        }
        let initial = PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES - canonical.len() + 1;
        let mut used = initial;
        let error = encode_fastpq_recovery_batch(&batch, false, &mut used).unwrap_err();
        assert!(matches!(
            error,
            Error::AppServiceUnavailable {
                code: "pipeline_recovery_fastpq_artifact_too_large",
                ..
            }
        ));
        assert_eq!(used, initial);
        assert_eq!(norito::core::effective_decode_flags(), Some(flags));
    }
}
#[test]
fn pipeline_fastpq_recovery_page_enforces_explicit_bounds() {
    assert_eq!(
        PipelineFastpqRecoveryPage::parse(&PipelineFastpqRecoveryQuery::default())
            .expect("default FASTPQ page"),
        PipelineFastpqRecoveryPage {
            offset: 0,
            limit: PIPELINE_FASTPQ_RECOVERY_DEFAULT_LIMIT,
        }
    );
    for limit in [0, PIPELINE_FASTPQ_RECOVERY_MAX_LIMIT as u64 + 1] {
        let error = PipelineFastpqRecoveryPage::parse(&PipelineFastpqRecoveryQuery {
            offset: None,
            limit: Some(limit),
        })
        .expect_err("out-of-range FASTPQ page limit must fail closed");
        assert!(query_conversion_message(&error).is_some());
    }
}
#[test]
fn pipeline_fastpq_recovery_artifact_budget_is_cumulative() {
    let mut used = 0;
    charge_fastpq_recovery_artifact_bytes(&mut used, PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES)
        .expect("exact FASTPQ artifact budget is admissible");
    let error = charge_fastpq_recovery_artifact_bytes(&mut used, 1)
        .expect_err("FASTPQ artifact budget overflow must fail closed");
    assert!(matches!(
        error,
        Error::AppServiceUnavailable {
            code: "pipeline_recovery_fastpq_artifact_too_large",
            ..
        }
    ));
}
#[test]
fn pipeline_fastpq_recovery_builder_paginates_and_bounds_encoding() {
    let app = mk_app_state_for_tests();
    let height = 1;
    let (block, _) = make_signed_block(height, None);
    let block_hash = block.hash();
    let mut sidecar = iroha_core::kura::PipelineRecoverySidecar::new(
        height,
        block_hash,
        iroha_core::kura::PipelineDagSnapshot {
            fingerprint: [0; 32],
            key_count: 0,
        },
        Vec::new(),
    );
    for batch_index in 0..2 {
        let proof = vec![batch_index as u8 + 1];
        sidecar
            .fastpq_proofs
            .push(iroha_core::kura::FastpqProofSnapshot {
                height,
                block_hash,
                entry_hash: Hash::prehashed([batch_index as u8 + 1; Hash::LENGTH]),
                batch_index,
                parameter: "fastpq-state-transition-stark-v1".to_owned(),
                transition_count: 0,
                trace_commitment: iroha_data_model::privacy::GoldilocksDigest384V1::new(
                    [u64::from(batch_index) + 1; 6],
                )
                .expect("canonical test FASTPQ trace commitment"),
                proof_digest: Hash::new(&proof),
                batch: fastpq_prover::TransitionBatch::new(
                    "fastpq-state-transition-stark-v1",
                    fastpq_prover::PublicInputs::default(),
                ),
                proof,
            });
    }
    app.kura.write_pipeline_metadata(&sidecar);
    assert!(
        app.kura.read_pipeline_metadata(height).is_none(),
        "a sidecar without its canonical block must remain unavailable"
    );
    assert!(matches!(
        build_pipeline_recovery_fastpq_response(
            &app.kura,
            height,
            PipelineFastpqRecoveryPage {
                offset: 0,
                limit: 1
            },
        ),
        Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::NotFound
        )))
    ));
    assert_eq!(store_block(&app, block), block_hash);
    assert_eq!(
        app.kura
            .read_pipeline_metadata(height)
            .map(|stored| stored.block_hash),
        Some(block_hash),
        "the exact persisted block must authenticate its recovery sidecar"
    );
    let serialized = build_pipeline_recovery_fastpq_response(
        &app.kura,
        height,
        PipelineFastpqRecoveryPage {
            offset: 0,
            limit: 1,
        },
    )
    .expect("bounded FASTPQ recovery page");
    assert!(serialized.len() <= PIPELINE_FASTPQ_RECOVERY_MAX_RESPONSE_BYTES);
    let value: norito::json::Value =
        norito::json::from_str(&serialized).expect("decode FASTPQ recovery page");
    assert_eq!(value.get("total_proofs").and_then(|v| v.as_u64()), Some(2));
    assert_eq!(value.get("next_offset").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(
        value.get("proofs").and_then(|v| v.as_array()).map(Vec::len),
        Some(1)
    );
    let batch = fastpq_prover::TransitionBatch::new(
        "fastpq-state-transition-stark-v1",
        fastpq_prover::PublicInputs::default(),
    );
    let mut artifact_bytes = 0;
    let (encoded, reconstructed) = encode_fastpq_recovery_batch(&batch, false, &mut artifact_bytes)
        .expect("bounded FASTPQ batch encoding");
    assert!(!encoded.is_empty());
    assert!(!reconstructed);
    assert!(artifact_bytes > 0);
}
#[test]
fn pipeline_fastpq_recovery_emits_only_the_canonical_model_frame() {
    use base64::Engine as _;
    let mut batch = fastpq_prover::TransitionBatch::new(
        "fastpq-state-transition-stark-v1",
        fastpq_prover::PublicInputs::default(),
    );
    batch.push(fastpq_prover::StateTransition::new(
        b"metadata/recovery".to_vec(),
        b"before".to_vec(),
        b"after".to_vec(),
        fastpq_prover::OperationKind::MetaSet,
    ));
    let model = fastpq_prover::transition_batch_to_model(&batch);
    let expected = norito::encode_canonical(&model).expect("canonical public batch");
    for flags in [0, 1, 2, 3, 4, 5, 6, 7, 0x1b, 0x3f] {
        let _layout = norito::core::DecodeFlagsGuard::enter(flags);
        let effective_flags = norito::core::get_decode_flags();
        let mut used = 0;
        let (encoded, reconstructed) = encode_fastpq_recovery_batch(&batch, true, &mut used)
            .expect("canonical recovery batch");
        let actual = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(actual, expected);
        assert!(reconstructed);
        assert_eq!(used, actual.len());
        assert_eq!(
            norito::decode_canonical::<iroha_data_model::fastpq::FastpqTransitionBatch>(&actual)
                .unwrap(),
            model
        );
        assert!(norito::decode_canonical::<fastpq_prover::TransitionBatch>(&actual).is_err());
        assert_eq!(norito::core::get_decode_flags(), effective_flags);
    }
    let mut exact = PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES - expected.len();
    encode_fastpq_recovery_batch(&batch, false, &mut exact).expect("exact aggregate budget");
    assert_eq!(exact, PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES);
    assert!(encode_fastpq_recovery_batch(&batch, false, &mut exact).is_err());
    assert_eq!(exact, PIPELINE_FASTPQ_RECOVERY_MAX_ARTIFACT_BYTES);
}
#[test]
fn pipeline_fastpq_recovery_rejects_oversized_rows_before_model_conversion() {
    let mut batch = fastpq_prover::TransitionBatch::new(
        "fastpq-state-transition-stark-v1",
        fastpq_prover::PublicInputs::default(),
    );
    batch.metadata.insert(
        "oversized".to_owned(),
        vec![0; PIPELINE_FASTPQ_RECOVERY_MAX_BATCH_BYTES],
    );
    let mut used = 7;
    let error = encode_fastpq_recovery_batch(&batch, false, &mut used)
        .expect_err("oversized source must fail before cloning its row buffers");
    assert!(matches!(
        error,
        Error::AppServiceUnavailable {
            code: "pipeline_recovery_fastpq_artifact_too_large",
            ..
        }
    ));
    assert_eq!(used, 7);
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn account_get_handler_supports_json_and_norito() {
    use iroha_torii_shared::AccountReadResponse;
    let keypair = checked_torii_test_ed25519_keypair(0x2a, "derive Torii account-get fixture key");
    let account_id = AccountId::new(keypair.public_key().clone());
    let world = world_with_account(&account_id);
    let app = mk_app_state_for_tests_with_world(world);
    let json_resp = super::handler_account_get(
        State(app.clone()),
        axum::http::Method::GET,
        format!("/v1/accounts/{account_id}")
            .parse()
            .expect("valid account get uri"),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        AxPath(account_id.to_string()),
    )
    .await
    .expect("json account get");
    assert_eq!(json_resp.status(), StatusCode::OK);
    assert_eq!(
        torii_response_header(&json_resp, "content-type"),
        Some("application/json")
    );
    let json_bytes = torii_body_bytes(json_resp, "json body").await;
    let json_value: norito::json::Value =
        norito::json::from_slice(&json_bytes).expect("json account payload value");
    let json_payload: AccountReadResponse =
        norito::json::from_slice(&json_bytes).expect("json account payload");
    assert_eq!(json_payload.account_id, account_id);
    assert!(
        json_value.get("linked_domains").is_none(),
        "account read payload should not expose linked_domains"
    );
    let norito_resp = super::handler_account_get(
        State(app),
        axum::http::Method::GET,
        format!("/v1/accounts/{account_id}")
            .parse()
            .expect("valid account get uri"),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
        )),
        AxPath(account_id.to_string()),
    )
    .await
    .expect("norito account get");
    assert_eq!(norito_resp.status(), StatusCode::OK);
    assert_eq!(
        torii_response_header(&norito_resp, "content-type"),
        Some(crate::utils::NORITO_MIME_TYPE)
    );
    let norito_bytes = torii_body_bytes(norito_resp, "norito body").await;
    let norito_payload: AccountReadResponse =
        norito::decode_from_bytes(&norito_bytes).expect("norito account payload");
    assert_eq!(norito_payload.account_id, account_id);
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn account_get_handler_returns_not_found_for_missing_account() {
    let app = mk_app_state_for_tests();
    let missing =
        checked_torii_test_account_id(0x2b, "derive Torii missing account-get fixture key");
    let resp = super::handler_account_get(
        State(app),
        axum::http::Method::GET,
        format!("/v1/accounts/{missing}")
            .parse()
            .expect("valid missing account uri"),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        AxPath(missing.to_string()),
    )
    .await
    .expect("missing account response");
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn account_read_for_routes_skips_route_unavailable_until_success() {
    let keypair =
        checked_torii_test_ed25519_keypair(0x2c, "derive Torii routed account-read fixture key");
    let account_id = AccountId::new(keypair.public_key().clone());
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
        world_with_account(&account_id),
        crate::tests_runtime_handlers::private_ingress_with_offline_foreign_nexus_for_test(),
    );
    let (local_route, foreign_route) =
        configure_private_ingress_with_offline_foreign_route_for_test(&mut app);
    let response = super::execute_torii_account_read_for_resolved_routes(
        &app,
        vec![foreign_route, local_route],
        super::ToriiFanoutRouteScopeV1::TargetAccount {
            account_id: account_id.to_string(),
            caller_account_id: Some(account_id.to_string()),
        },
        account_id.to_string(),
        ResponseFormat::Json,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        torii_response_header(&response, "x-iroha-routed-by"),
        Some("proxy"),
        "mixed local/proxy fanout should report proxy routing",
    );
    let body = torii_body_bytes(response, "account read body").await;
    let payload: AccountReadResponse =
        norito::json::from_slice(&body).expect("account read payload");
    assert_eq!(payload.account_id, account_id);
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn trusted_internal_account_handler_rejects_credentials_from_untrusted_sources() {
    let authority = checked_torii_test_account_id(
        0x2a,
        "derive trusted internal account authorization fixture key",
    );
    let asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("domain id"),
        "rose".parse().expect("asset name"),
    );
    let mut app = mk_app_state_for_tests_with_world(world_with_account(&authority));
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("x-api-token"),
        HeaderValue::from_static("valid-looking-api-token"),
    );
    headers.insert(
        axum::http::header::AUTHORIZATION,
        HeaderValue::from_static("Bearer valid-looking-jwt"),
    );
    let external = axum::extract::ConnectInfo(std::net::SocketAddr::from(([203, 0, 113, 8], 443)));
    let response = super::handler_internal_account_get(
        State(app.clone()),
        headers.clone(),
        external,
        None,
        AxPath(authority.to_string()),
    )
    .await
    .expect("untrusted request should return a typed rejection");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        torii_response_header(&response, "x-iroha-reject-code"),
        Some("trusted_network_required")
    );
    headers.insert(
        HeaderName::from_static(crate::limits::REMOTE_ADDR_HEADER),
        HeaderValue::from_static("127.0.0.1"),
    );
    assert!(
        !super::trusted_internal_read_source(app.as_ref(), &headers, external.0.ip()),
        "an untrusted peer must not forge the ingress-owned effective-address header",
    );
    let forged_asset_response = super::handler_internal_account_asset_get(
        State(app.clone()),
        format!(
            "/v1/internal/accounts/{authority}/assets/{asset_definition_id}?scope=dataspace:10"
        )
        .parse()
        .expect("valid internal asset URI"),
        headers.clone(),
        external,
        None,
        AxPath((authority.to_string(), asset_definition_id.to_string())),
    )
    .await
    .expect("forged external asset request should return a typed rejection");
    assert_eq!(forged_asset_response.status(), StatusCode::FORBIDDEN);
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .trusted_proxy_nets = Arc::new(crate::limits::parse_cidrs(&["127.0.0.0/8".to_owned()]));
    let mut nginx_headers = HeaderMap::new();
    nginx_headers.insert(
        HeaderName::from_static(crate::limits::REMOTE_ADDR_HEADER),
        HeaderValue::from_static("198.51.100.9"),
    );
    assert!(
        !super::trusted_internal_read_source(
            app.as_ref(),
            &nginx_headers,
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        ),
        "a configured loopback proxy must not make its external client a trusted loopback caller",
    );
    let proxied_response = super::handler_internal_account_get(
        State(app.clone()),
        nginx_headers,
        crate::loopback_connect_info(),
        None,
        AxPath(authority.to_string()),
    )
    .await
    .expect("external caller behind nginx should return a typed rejection");
    assert_eq!(proxied_response.status(), StatusCode::FORBIDDEN);
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .api_rate_limit_bypass_nets =
        Arc::new(crate::limits::parse_cidrs(&["203.0.113.0/24".to_owned()]));
    assert!(crate::limits::is_allowed_by_cidr(
        &HeaderMap::new(),
        Some(external.0.ip()),
        &app.api_rate_limit_bypass_nets,
    ));
    assert!(
        !super::trusted_internal_read_source(app.as_ref(), &HeaderMap::new(), external.0.ip()),
        "a broad rate-limit bypass must not confer internal-read trust",
    );
    assert!(super::trusted_internal_read_source(
        app.as_ref(),
        &HeaderMap::new(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
    ));
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .internal_api_trusted_nets =
        Arc::new(crate::limits::parse_cidrs(&["203.0.113.8/32".to_owned()]));
    assert!(super::trusted_internal_read_source(
        app.as_ref(),
        &HeaderMap::new(),
        external.0.ip(),
    ));
    assert!(!super::trusted_internal_read_source(
        app.as_ref(),
        &HeaderMap::new(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 9)),
    ));
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn trusted_internal_account_handler_emits_exact_json_and_norito_projection() {
    let authority = checked_torii_test_account_id(
        0x2b,
        "derive trusted internal account projection fixture key",
    );
    let uaid = UniversalAccountId::from_hash(Hash::new(b"trusted-internal-account"));
    let mut metadata = iroha_model_base::metadata::Metadata::default();
    metadata.insert(
        "tier".parse().expect("metadata key"),
        Json::new("regulated"),
    );
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&authority);
    let account = Account::new(authority.clone())
        .with_metadata(metadata.clone())
        .with_uaid(Some(uaid))
        .build(&authority);
    let app = mk_app_state_for_tests_with_world(World::with([domain], [account], []));
    let json_response = super::handler_internal_account_get(
        State(app.clone()),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static("application/json"),
        )),
        AxPath(authority.to_string()),
    )
    .await
    .expect("loopback JSON account read");
    assert_eq!(json_response.status(), StatusCode::OK);
    let json_body = torii_body_bytes(json_response, "JSON account body").await;
    let json: Value = norito::json::from_slice(&json_body).expect("valid account JSON");
    let object = json.as_object().expect("account JSON object");
    assert_eq!(
        object.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from(["id", "metadata", "opaque_ids", "uaid"]),
        "the trusted projection must not expose account aliases or the legacy label field",
    );
    let decoded_json: super::InternalAccountReadResponse =
        norito::json::from_slice(&json_body).expect("decode typed account JSON");
    assert_eq!(decoded_json.id, authority);
    assert_eq!(decoded_json.metadata, metadata);
    assert_eq!(decoded_json.uaid, Some(uaid));
    assert!(decoded_json.opaque_ids.is_empty());
    let norito_response = super::handler_internal_account_get(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
        )),
        AxPath(authority.to_string()),
    )
    .await
    .expect("loopback Norito account read");
    assert_eq!(norito_response.status(), StatusCode::OK);
    assert_eq!(
        norito_response
            .headers()
            .get(axum::http::header::CONTENT_TYPE),
        Some(&HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE))
    );
    let norito_body = torii_body_bytes(norito_response, "Norito account body").await;
    let decoded_norito: super::InternalAccountReadResponse =
        norito::decode_from_bytes(&norito_body).expect("decode typed account Norito");
    assert_eq!(decoded_norito, decoded_json);
}
#[cfg(feature = "app_api")]
#[test]
fn trusted_internal_path_literals_must_be_exactly_canonical() {
    let authority = checked_torii_test_account_id(
        0x2c,
        "derive trusted internal canonical literal fixture key",
    );
    let account_literal = authority.to_string();
    assert!(super::parse_exact_account_id_literal(&account_literal).is_ok());
    assert!(
        super::parse_exact_account_id_literal(&format!(" {account_literal}")).is_err(),
        "whitespace normalization is forbidden",
    );
    let entrypoint_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"trusted-internal-canonical-hash",
    ));
    let hash_literal = entrypoint_hash.to_string();
    assert!(super::parse_exact_entrypoint_hash_literal(&hash_literal).is_ok());
    assert!(
        super::parse_exact_entrypoint_hash_literal(&hash_literal.to_ascii_uppercase()).is_err(),
        "uppercase hash aliases are forbidden",
    );
    assert!(
        super::parse_exact_entrypoint_hash_literal(&format!("{hash_literal} ")).is_err(),
        "hash whitespace normalization is forbidden",
    );
    let asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("domain id"),
        "rose".parse().expect("asset name"),
    );
    let definition_literal = asset_definition_id.to_string();
    assert!(super::parse_exact_asset_definition_id_literal(&definition_literal).is_ok());
    assert!(
        super::parse_exact_asset_definition_id_literal(&format!("{definition_literal} ")).is_err(),
        "asset-definition whitespace normalization is forbidden",
    );
    for scope in ["global", "dataspace:0", "dataspace:10"] {
        assert!(super::parse_exact_asset_balance_scope_literal(scope).is_ok());
        assert!(
            super::parse_exact_internal_asset_scope_query(Some(&format!("scope={scope}"))).is_ok()
        );
    }
    for scope in ["Global", "dataspace:010", "dataspace:+10", "dataspace:10 "] {
        assert!(
            super::parse_exact_asset_balance_scope_literal(scope).is_err(),
            "noncanonical asset scope `{scope}` must fail",
        );
    }
    for query in [
        None,
        Some(""),
        Some("asset=dataspace:10"),
        Some("scope=dataspace:10&scope=dataspace:10"),
        Some("scope=dataspace:10&extra=1"),
    ] {
        assert!(
            super::parse_exact_internal_asset_scope_query(query).is_err(),
            "missing, duplicate, or alternate asset-scope query keys must fail",
        );
    }
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn trusted_internal_transaction_read_requires_exact_hash_and_account_involvement() {
    let keypair = checked_torii_test_ed25519_keypair(
        0x24,
        "derive trusted internal transaction authority fixture key",
    );
    let authority = AccountId::new(keypair.public_key().clone());
    let unrelated = checked_torii_test_account_id(
        0x2d,
        "derive trusted internal unrelated account fixture key",
    );
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&authority);
    let app = mk_app_state_for_tests_with_world(World::with(
        [domain],
        [
            Account::new(authority.clone()).build(&authority),
            Account::new(unrelated.clone()).build(&authority),
        ],
        [],
    ));
    let (block, entrypoint_hash) = make_signed_block(1, None);
    let header = block.header();
    let block_hash = store_finalized_history_fixture(&app, block);
    record_committed_block_hash_for_test(&app, header, block_hash);
    let expected = crate::routing::committed_transactions_snapshot(app.state.as_ref())
        .expect("committed transaction snapshot")
        .into_iter()
        .find(|transaction| transaction.entrypoint_hash() == &entrypoint_hash)
        .expect("stored transaction");
    let response = super::execute_trusted_internal_account_transaction_local_read(
        &app,
        &authority.to_string(),
        &entrypoint_hash.to_string(),
        ResponseFormat::Json,
    );
    assert_eq!(response.status(), StatusCode::OK);
    let body = torii_body_bytes(response, "committed transaction JSON body").await;
    let decoded: iroha_data_model::query::CommittedTransaction =
        norito::json::from_slice(&body).expect("full committed transaction JSON");
    assert_eq!(
        decoded, expected,
        "the response must preserve every proof field"
    );
    let norito_response = super::execute_trusted_internal_account_transaction_local_read(
        &app,
        &authority.to_string(),
        &entrypoint_hash.to_string(),
        ResponseFormat::Norito,
    );
    assert_eq!(norito_response.status(), StatusCode::OK);
    let norito_body = torii_body_bytes(norito_response, "committed transaction Norito body").await;
    let decoded_norito: iroha_data_model::query::CommittedTransaction =
        norito::decode_from_bytes(&norito_body)
            .expect("full committed transaction Norito response");
    assert_eq!(decoded_norito, expected);
    let non_involved = super::execute_trusted_internal_account_transaction_local_read(
        &app,
        &unrelated.to_string(),
        &entrypoint_hash.to_string(),
        ResponseFormat::Json,
    );
    assert_eq!(non_involved.status(), StatusCode::NOT_FOUND);
    let missing_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"trusted-internal-missing-hash",
    ));
    let missing = super::execute_trusted_internal_account_transaction_local_read(
        &app,
        &authority.to_string(),
        &missing_hash.to_string(),
        ResponseFormat::Json,
    );
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn trusted_internal_asset_read_is_exactly_scoped_bound_and_conflict_safe() {
    let authority =
        checked_torii_test_account_id(0x2e, "derive trusted internal asset authority fixture key");
    let unrelated = checked_torii_test_account_id(
        0x2f,
        "derive trusted internal asset unrelated-account fixture key",
    );
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let asset_definition_id =
        AssetDefinitionId::derive_from_components(domain_id, "rose".parse().expect("asset name"));
    let asset_definition = AssetDefinition::numeric(
        asset_definition_id.clone(),
        "rose".to_owned(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&authority);
    let asset_id = AssetId::with_scope(
        asset_definition_id.clone(),
        authority.clone(),
        AssetBalanceScope::Dataspace(DataSpaceId::new(10)),
    );
    let expected = Asset::new(asset_id.clone(), Quantity::from(42_u32));
    let app = mk_app_state_for_tests_with_world(World::with_assets(
        [domain],
        [
            Account::new(authority.clone()).build(&authority),
            Account::new(unrelated.clone()).build(&authority),
        ],
        [asset_definition],
        [expected.clone()],
        [],
    ));
    let json_response = super::handler_internal_account_asset_get(
        State(app.clone()),
        format!(
            "/v1/internal/accounts/{authority}/assets/{asset_definition_id}?scope=dataspace:10"
        )
        .parse()
        .expect("valid internal asset URI"),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static("application/json"),
        )),
        AxPath((authority.to_string(), asset_definition_id.to_string())),
    )
    .await
    .expect("exact JSON asset read");
    assert_eq!(json_response.status(), StatusCode::OK);
    let json_body = torii_body_bytes(json_response, "asset JSON body").await;
    let json_value: Value = norito::json::from_slice(&json_body).expect("valid asset JSON");
    assert_eq!(
        json_value
            .as_object()
            .expect("asset JSON object")
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["id", "value"]),
    );
    let decoded_json: Asset = norito::json::from_slice(&json_body).expect("typed asset JSON");
    assert_eq!(decoded_json, expected);
    let norito_response = super::handler_internal_account_asset_get(
        State(app.clone()),
        format!(
            "/v1/internal/accounts/{authority}/assets/{asset_definition_id}?scope=dataspace:10"
        )
        .parse()
        .expect("valid internal asset URI"),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
        )),
        AxPath((authority.to_string(), asset_definition_id.to_string())),
    )
    .await
    .expect("exact Norito asset read");
    assert_eq!(norito_response.status(), StatusCode::OK);
    let norito_body = torii_body_bytes(norito_response, "asset Norito body").await;
    let decoded_norito: Asset =
        norito::decode_from_bytes(&norito_body).expect("typed asset Norito");
    assert_eq!(decoded_norito, expected);
    let missing_json_response = super::handler_internal_account_asset_get(
        State(app.clone()),
        format!("/v1/internal/accounts/{authority}/assets/{asset_definition_id}?scope=global")
            .parse()
            .expect("valid missing internal asset URI"),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static("application/json"),
        )),
        AxPath((authority.to_string(), asset_definition_id.to_string())),
    )
    .await
    .expect("missing JSON asset read");
    assert_eq!(missing_json_response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        missing_json_response
            .headers()
            .get(axum::http::header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("application/json")),
    );
    assert_eq!(
        torii_response_header(&missing_json_response, "x-iroha-reject-code"),
        Some("not_found"),
    );
    let missing_json_body =
        torii_body_bytes(missing_json_response, "missing asset JSON body").await;
    let missing_envelope: ErrorEnvelope =
        norito::json::from_slice(&missing_json_body).expect("typed missing asset JSON");
    assert_eq!(missing_envelope.code, "not_found");
    for (account, scope) in [
        (authority.clone(), "global"),
        (authority.clone(), "dataspace:11"),
        (unrelated, "dataspace:10"),
    ] {
        let response = super::execute_trusted_internal_account_asset_local_read(
            &app,
            &account.to_string(),
            &asset_definition_id.to_string(),
            scope,
            ResponseFormat::Json,
        );
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "wrong scope or account binding must not resolve the asset",
        );
    }
    let conflicting = Asset::new(asset_id, Quantity::from(43_u32));
    let mut budget = super::torii_local_routed_read_budget(&app).expect("local routed-read budget");
    let expected =
        super::torii_bounded_routed_read_source_payload::<Asset, _>(&expected, &mut budget)
            .expect("bound expected asset payload");
    let conflicting =
        super::torii_bounded_routed_read_source_payload::<Asset, _>(&conflicting, &mut budget)
            .expect("bound conflicting asset payload");
    let conflict = match super::merged_trusted_internal_read_response(
        vec![expected, conflicting],
        ResponseFormat::Json,
        "local",
        budget,
    ) {
        Ok(_) => panic!("conflicting route payloads must fail closed"),
        Err(response) => response,
    };
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        torii_response_header(&conflict, "x-iroha-reject-code"),
        Some("route_conflict"),
    );
    assert_eq!(
        conflict.headers().get(axum::http::header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("application/json")),
    );
    let conflict_body = torii_body_bytes(conflict, "route-conflict JSON body").await;
    let conflict_envelope: ErrorEnvelope =
        norito::json::from_slice(&conflict_body).expect("typed route-conflict JSON");
    assert_eq!(conflict_envelope.code, "route_conflict");
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn account_read_for_routes_prefers_not_found_over_route_unavailable_when_missing() {
    let missing =
        checked_torii_test_account_id(0x2d, "derive Torii missing routed account-read fixture key");
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
        iroha_core::state::World::default(),
        crate::tests_runtime_handlers::private_ingress_with_offline_foreign_nexus_for_test(),
    );
    let (local_route, foreign_route) =
            crate::tests_runtime_handlers::configure_private_ingress_with_offline_foreign_route_for_test(&mut app);
    let response = super::execute_torii_account_read_for_resolved_routes(
        &app,
        vec![foreign_route, local_route],
        super::ToriiFanoutRouteScopeV1::TargetAccount {
            account_id: missing.to_string(),
            caller_account_id: Some(missing.to_string()),
        },
        missing.to_string(),
        ResponseFormat::Json,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_ne!(
        torii_response_header(&response, "x-iroha-reject-code"),
        Some("route_unavailable"),
        "a definitive missing-account response should outrank an unrelated unavailable route",
    );
}
#[cfg(feature = "app_api")]
#[tokio::test]
async fn account_read_for_routes_returns_route_unavailable_when_only_unavailable() {
    let missing = checked_torii_test_account_id(
        0x2e,
        "derive Torii unavailable routed account-read fixture key",
    );
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
        iroha_core::state::World::default(),
        crate::tests_runtime_handlers::private_ingress_with_offline_foreign_nexus_for_test(),
    );
    let (_local_route, foreign_route) =
            crate::tests_runtime_handlers::configure_private_ingress_with_offline_foreign_route_for_test(&mut app);
    let response = super::execute_torii_account_read_for_resolved_routes(
        &app,
        vec![foreign_route],
        super::ToriiFanoutRouteScopeV1::TargetAccount {
            account_id: missing.to_string(),
            caller_account_id: Some(missing.to_string()),
        },
        missing.to_string(),
        ResponseFormat::Json,
        None,
    )
    .await;
    assert_route_unavailable_response(&response);
}
#[test]
fn trigger_completion_query_projects_only_authenticated_persisted_calls() {
    let app = mk_app_state_for_tests();
    let sample = make_persisted_data_trigger_completion_block(1, None);
    let header = sample.block.header();
    let block_hash = store_finalized_history_fixture(&app, sample.block);
    record_committed_block_hash_for_test(&app, header, block_hash);
    let response = super::trigger_completion_query_response(
        &app,
        &TriggerCompletionQuery {
            id: None,
            entrypoint_hash: Some(sample.entrypoint_hash.to_string()),
            outcome: None,
            from_height: Some(1),
            to_height: Some(1),
            limit: Some(10),
            scan_limit_blocks: Some(1),
        },
    )
    .expect("query response");
    assert_eq!(response.completions.len(), 1);
    let record = response.completions.first().expect("completion");
    assert_eq!(record.source, "execution_output");
    assert_eq!(record.block_height, 1);
    assert_eq!(record.entrypoint_index, Some(0));
    assert_eq!(record.completion.trigger_id, sample.trigger_id.to_string());
    assert_eq!(
        record.completion.trigger_execution_hash,
        sample.entrypoint_hash.to_string()
    );
    let missing_call = super::trigger_completion_query_response(
        &app,
        &TriggerCompletionQuery {
            id: None,
            entrypoint_hash: Some(Hash::new(b"missing execution call").to_string()),
            outcome: None,
            from_height: Some(1),
            to_height: Some(1),
            limit: Some(10),
            scan_limit_blocks: Some(1),
        },
    )
    .expect("query response");
    assert!(missing_call.completions.is_empty());
    let persisted_response = super::trigger_completion_query_response(
        &app,
        &TriggerCompletionQuery {
            id: None,
            entrypoint_hash: Some(sample.trigger_execution_hash.to_string()),
            outcome: None,
            from_height: Some(1),
            to_height: Some(1),
            limit: Some(10),
            scan_limit_blocks: Some(1),
        },
    )
    .expect("query response");
    assert_eq!(persisted_response.completions.len(), 1);
    let persisted = persisted_response.completions.first().expect("completion");
    assert_eq!(persisted.source, "execution_output");
    assert_eq!(
        persisted.completion.trigger_execution_hash,
        sample.trigger_execution_hash.to_string()
    );
}
#[test]
fn trigger_completion_record_visit_stops_without_buffering_the_block() {
    let mut sample = make_persisted_data_trigger_completion_block(1, None);
    use iroha_data_model::block::execution_output::{ExecutionOutputV1, InvocationCompletionV1};
    let mut rows = sample.block.execution_outputs().to_vec();
    let ExecutionOutputV1::Network(row) = &mut rows[0] else {
        unreachable!()
    };
    let step = DataTriggerStep {
        id: sample.trigger_id.clone(),
        instructions: ExecutionStep(ConstVec::new_empty()),
    };
    row.result =
        iroha_data_model::transaction::TransactionResult::new(Ok(vec![step.clone(), step]));
    row.completions.push(InvocationCompletionV1 {
        trigger_id: sample.trigger_id.clone(),
        callback_index: 1,
        outcome: TriggerCompletedOutcome::Success,
    });
    crate::test_utils::attach_fixture_execution_outputs(&mut sample.block, rows);
    let mut visited = 0_u8;
    let completed = super::visit_trigger_completion_records_for_block(&sample.block, 1, |_| {
        visited = visited.saturating_add(1);
        false
    })
    .unwrap();
    assert!(!completed);
    assert_eq!(
        visited, 1,
        "the visitor must stop before building later records"
    );
}
#[test]
fn trigger_completion_query_caps_explicit_from_height() {
    let app = mk_app_state_for_tests();
    let sample = make_persisted_data_trigger_completion_block(1, None);
    let header = sample.block.header();
    let block_hash = store_finalized_history_fixture(&app, sample.block);
    record_committed_block_hash_for_test(&app, header, block_hash);
    let mut prev_hash = Some(block_hash);
    for height in 2..=4 {
        let block = make_empty_signed_block(height, prev_hash, 0);
        let header = block.header();
        let hash = store_finalized_history_fixture(&app, block);
        record_committed_block_hash_for_test(&app, header, hash);
        prev_hash = Some(hash);
    }
    let bounded_window = super::trigger_completion_query_response(
        &app,
        &TriggerCompletionQuery {
            id: Some(sample.trigger_id.to_string()),
            entrypoint_hash: None,
            outcome: None,
            from_height: None,
            to_height: Some(4),
            limit: Some(10),
            scan_limit_blocks: Some(2),
        },
    )
    .expect("query response");
    assert_eq!(bounded_window.from_height, 3);
    assert_eq!(bounded_window.scanned_blocks, 2);
    assert!(bounded_window.completions.is_empty());
    let explicit_history = super::trigger_completion_query_response(
        &app,
        &TriggerCompletionQuery {
            id: Some(sample.trigger_id.to_string()),
            entrypoint_hash: None,
            outcome: None,
            from_height: Some(1),
            to_height: Some(4),
            limit: Some(10),
            scan_limit_blocks: Some(2),
        },
    )
    .expect("query response");
    assert_eq!(explicit_history.from_height, 3);
    assert_eq!(explicit_history.scanned_blocks, 2);
    assert!(explicit_history.completions.is_empty());
}
fn canonical_outcome_test_fixture(
    rejection: Option<TransactionRejectionReason>,
) -> (SharedAppState, HashOf<SignedTransaction>) {
    let app = mk_app_state_for_tests();
    let (mut block, entrypoint_hash) = make_signed_block(1, None);
    if let Some(reason) = rejection {
        crate::test_utils::attach_fixture_execution_outputs(
            &mut block,
            vec![
                iroha_data_model::block::execution_output::ExecutionOutputV1::Network(
                    iroha_data_model::block::execution_output::NetworkExecutionOutputV1 {
                        input_index: 0,
                        result: iroha_data_model::transaction::TransactionResult::new(Err(reason)),
                        completions: vec![],
                    },
                ),
            ],
        );
    }
    let hash = store_and_index_transaction_details_block(&app, block, entrypoint_hash);
    (app, hash)
}
fn append_canonical_outcome_test_block(
    app: &SharedAppState,
    anchor: CanonicalTransactionAnchor,
    rebind_transaction: bool,
) {
    let keypair = checked_torii_test_ed25519_keypair(0x27, "sign Torii successor fixture");
    let transaction = if rebind_transaction {
        app.kura
            .get_block(anchor.height)
            .expect("canonical predecessor block")
            .external_transactions()
            .next()
            .expect("canonical predecessor transaction")
            .clone()
    } else {
        checked_torii_test_transaction(
            TransactionBuilder::new(
                signed_query_test_network_id(),
                AccountId::new(keypair.public_key().clone()),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            ),
            &keypair,
            "sign unrelated Torii successor transaction",
        )
    };
    let entrypoint_hash = transaction.hash_as_entrypoint();
    if rebind_transaction {
        assert_eq!(entrypoint_hash, anchor.entrypoint_hash);
    } else {
        assert_ne!(entrypoint_hash, anchor.entrypoint_hash);
    }
    let header = BlockHeader::new(
        NonZeroU64::new(2).expect("second height is nonzero"),
        Some(anchor.block_hash),
        None,
        10,
        0,
    );
    let mut builder = iroha_data_model::block::builder::BlockBuilder::new(header.clone());
    builder.push_transaction(transaction);
    let mut block = builder.build_with_signature(0, keypair.private_key());
    crate::test_utils::attach_fixture_execution_outputs(
        &mut block,
        vec![
            iroha_data_model::block::execution_output::ExecutionOutputV1::Network(
                iroha_data_model::block::execution_output::NetworkExecutionOutputV1 {
                    input_index: 0,
                    result: iroha_data_model::transaction::TransactionResult::new(Ok(vec![])),
                    completions: vec![],
                },
            ),
        ],
    );
    let header = block.header();
    let block_hash = store_finalized_history_fixture(app, block);
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    state_block.transactions.insert_block(
        [entrypoint_hash].into_iter().collect(),
        NonZeroUsize::new(2).expect("second height is nonzero"),
    );
    state_block.commit().expect("publish second fixture block");
    app.state.update_latest_block_header_cache_for_tests(header);
}
#[tokio::test]
async fn canonical_outcome_releases_state_snapshot_before_kura_authentication() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    // Give this State a unique configuration allocation, then prove a real
    // StateView retains it. No timer, reclamation schedule, or global counter
    // is involved in the release assertion at the actual auth handoff.
    let crypto = Arc::new((*app.state.crypto()).clone());
    *app.state.crypto.write() = crypto.clone();
    let baseline = Arc::strong_count(&crypto);
    assert_eq!(
        baseline, 2,
        "only State and this test own the unique snapshot"
    );
    let view = app.state.view();
    assert_eq!(Arc::strong_count(&crypto), baseline + 1);
    drop(view);
    assert_eq!(Arc::strong_count(&crypto), baseline);
    let mut calls = 0;
    let outcome = canonical_transaction_outcome_with_authenticator(&app.state, &hash, |anchor| {
        calls += 1;
        assert_eq!(
            Arc::strong_count(&crypto),
            baseline,
            "the complete StateView must be dropped before Kura/authentication"
        );
        let outcome = authenticate_canonical_transaction_outcome(&app.kura, &hash, anchor)?;
        assert_eq!(Arc::strong_count(&crypto), baseline);
        Ok(outcome)
    })
    .expect("stable canonical binding")
    .expect("indexed transaction");
    assert_eq!(calls, 1);
    assert!(matches!(
        outcome,
        CanonicalTransactionOutcome::Applied { height, settled_at }
            if height.get() == 1 && settled_at == UNIX_EPOCH
    ));
    assert_eq!(Arc::strong_count(&crypto), baseline);
}
#[tokio::test]
async fn canonical_outcome_preserves_exact_committed_rejection() {
    let reason = TransactionRejectionReason::Validation(ValidationFail::TooComplex);
    let (app, hash) = canonical_outcome_test_fixture(Some(reason.clone()));
    let outcome = canonical_transaction_outcome(&app.state, &app.kura, &hash)
        .expect("stable rejection binding")
        .expect("indexed rejected transaction");
    assert!(matches!(
        outcome,
        CanonicalTransactionOutcome::Rejected { height, reason: actual }
            if height.get() == 1 && actual == reason
    ));
}
#[tokio::test]
async fn canonical_outcome_absent_membership_never_authenticates() {
    let app = mk_app_state_for_tests();
    let hash = HashOf::from_untyped_unchecked(Hash::new(b"unindexed canonical outcome"));
    let result = canonical_transaction_outcome_with_authenticator(&app.state, &hash, |_| {
        panic!("absent State membership must not enter Kura/authentication")
    })
    .expect("absence is not an inconsistent projection");
    assert!(result.is_none());
}
#[tokio::test]
async fn canonical_outcome_accepts_unrelated_state_append_after_authentication() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    let mut calls = 0;
    let outcome = canonical_transaction_outcome_with_authenticator(&app.state, &hash, |anchor| {
        calls += 1;
        let outcome = authenticate_canonical_transaction_outcome(&app.kura, &hash, anchor)?;
        append_canonical_outcome_test_block(&app, anchor, false);
        assert_eq!(app.state.view().block_hashes().len(), 2);
        assert_eq!(
            canonical_transaction_anchor(&app.state, &hash)?,
            Some(anchor)
        );
        Ok(outcome)
    })
    .expect("an unrelated append preserves the exact committed carrier")
    .expect("indexed transaction");
    assert_eq!(calls, 1, "height progress must not restart authentication");
    assert!(
        matches!(outcome, CanonicalTransactionOutcome::Applied { height, .. } if height.get() == 1)
    );
}
#[tokio::test]
async fn canonical_outcome_rejects_removed_membership_after_authentication() {
    for rejected in [false, true] {
        let reason = TransactionRejectionReason::Validation(ValidationFail::TooComplex);
        let (app, hash) = canonical_outcome_test_fixture(rejected.then_some(reason));
        let mut calls = 0;
        let result =
            canonical_transaction_outcome_with_authenticator(&app.state, &hash, |anchor| {
                calls += 1;
                let outcome = authenticate_canonical_transaction_outcome(&app.kura, &hash, anchor)?;
                assert_eq!(
                    matches!(outcome, CanonicalTransactionOutcome::Rejected { .. }),
                    rejected
                );
                // Mutate the actual indexed store, not a detached State clone.
                let mut membership = app.state.transactions.block_and_revert();
                membership.insert_block(HashSet::new(), anchor.height);
                membership
                    .commit()
                    .expect("remove latest fixture membership");
                assert!(canonical_transaction_anchor(&app.state, &hash)?.is_none());
                Ok(outcome)
            });
        let error = result.expect_err("neither terminal disposition survives removal");
        assert!(
            query_conversion_message(&error)
                .expect("projection error")
                .contains("canonical binding changed during outcome authentication")
        );
        assert_eq!(calls, 1, "a changed binding fails closed without retry");
    }
}
#[tokio::test]
async fn canonical_outcome_rejects_rebound_membership_after_authentication() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    let result = canonical_transaction_outcome_with_authenticator(&app.state, &hash, |anchor| {
        let outcome = authenticate_canonical_transaction_outcome(&app.kura, &hash, anchor)?;
        append_canonical_outcome_test_block(&app, anchor, true);
        let rebound = canonical_transaction_anchor(&app.state, &hash)?.expect("rebound membership");
        assert_eq!(rebound.entrypoint_hash, anchor.entrypoint_hash);
        assert_eq!(rebound.height.get(), 2);
        assert_ne!(rebound.block_hash, anchor.block_hash);
        Ok(outcome)
    });
    let error = result.expect_err("the old carrier is no longer the indexed authority");
    assert!(
        query_conversion_message(&error)
            .expect("projection error")
            .contains("canonical binding changed during outcome authentication")
    );
}
#[tokio::test]
async fn canonical_outcome_rejects_replaced_journal_after_authentication() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    let result = canonical_transaction_outcome_with_authenticator(&app.state, &hash, |anchor| {
        let outcome = authenticate_canonical_transaction_outcome(&app.kura, &hash, anchor)?;
        let replacement = HashOf::from_untyped_unchecked(Hash::new(b"replaced outcome carrier"));
        assert_ne!(replacement, anchor.block_hash);
        let mut journal = app.state.block_hashes.block_and_revert();
        journal.push_for_tests(replacement);
        journal.commit_for_tests();
        let rebound =
            canonical_transaction_anchor(&app.state, &hash)?.expect("retained membership");
        assert_eq!(rebound.height, anchor.height);
        assert_eq!(rebound.block_hash, replacement);
        Ok(outcome)
    });
    let error = result.expect_err("same-height journal replacement invalidates the result");
    assert!(
        query_conversion_message(&error)
            .expect("projection error")
            .contains("canonical binding changed during outcome authentication")
    );
}
#[tokio::test]
async fn canonical_outcome_rejects_missing_journal_after_authentication() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    let result = canonical_transaction_outcome_with_authenticator(&app.state, &hash, |anchor| {
        let outcome = authenticate_canonical_transaction_outcome(&app.kura, &hash, anchor)?;
        app.state.block_hashes.block_and_revert().commit_for_tests();
        assert!(app.state.view().block_hashes().is_empty());
        Ok(outcome)
    });
    let error = result.expect_err("an incomplete State journal cannot authenticate the outcome");
    assert!(
        query_conversion_message(&error)
            .expect("projection error")
            .contains("indexed beyond the committed block-hash journal")
    );
}
#[tokio::test]
async fn canonical_outcome_rejects_result_substitution_under_the_same_header_hash() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    let anchor = canonical_transaction_anchor(&app.state, &hash)
        .expect("consistent State")
        .expect("indexed transaction");
    let canonical = app.kura.get_block(anchor.height).expect("canonical block");
    let mut replacement = canonical.as_ref().clone();
    crate::test_utils::attach_fixture_execution_outputs(
        &mut replacement,
        vec![
            iroha_data_model::block::execution_output::ExecutionOutputV1::Network(
                iroha_data_model::block::execution_output::NetworkExecutionOutputV1 {
                    input_index: 0,
                    result: iroha_data_model::transaction::TransactionResult::new(Err(
                        TransactionRejectionReason::Validation(ValidationFail::TooComplex),
                    )),
                    completions: vec![],
                },
            ),
        ],
    );
    assert_eq!(
        replacement.hash(),
        canonical.hash(),
        "header hash omits execution results"
    );
    assert_ne!(
        replacement.output_merkle_commitment(),
        canonical.output_merkle_commitment()
    );
    assert_ne!(
        replacement.encode_wire().expect("replacement wire"),
        canonical.encode_wire().expect("canonical wire")
    );
    assert!(matches!(
        app.kura.store_block(replacement.clone()),
        Err(iroha_core::kura::Error::CanonicalBlockWireMismatch { height: 1 })
    ));
    assert!(matches!(
        app.kura.replace_top_block(replacement),
        Err(iroha_core::kura::Error::CanonicalBlockWireMismatch { height: 1 })
    ));
    let outcome = canonical_transaction_outcome(&app.state, &app.kura, &hash)
        .expect("rejected mutations preserve canonical authority")
        .expect("indexed transaction");
    assert!(
        matches!(outcome, CanonicalTransactionOutcome::Applied { height, .. } if height.get() == 1)
    );
}
#[tokio::test]
async fn canonical_outcome_authentication_error_cannot_fall_back_to_terminal_cache() {
    let (app, hash) = canonical_outcome_test_fixture(None);
    app.pipeline_status_cache.record_entry(
        hash,
        PipelineStatusEntry::fresh(
            PipelineStatusKind::Applied,
            Some(NonZeroU64::new(1).expect("height")),
            None,
        ),
    );
    let mut journal = app.state.block_hashes.block_and_revert();
    journal.push_for_tests(HashOf::from_untyped_unchecked(Hash::new(
        b"mismatched State authority",
    )));
    journal.commit_for_tests();
    let error = pipeline_status_terminal_or_state_entry(&app, &hash)
        .expect_err("a cached terminal result must not mask canonical authentication failure");
    let unavailable = iroha_data_model::query::error::QueryExecutionFail::Conversion(
        "canonical Network transaction history is inconsistent: finalized carrier is unavailable"
            .to_owned(),
    );
    assert_eq!(
        query_conversion_message(&error).expect("projection error"),
        format!("committed transaction status projection is inconsistent: {unavailable}"),
        "an unavailable exact canonical hash cannot inherit a cached terminal result",
    );
    assert_eq!(
        app.pipeline_status_cache
            .lookup(&hash)
            .expect("retained test cache")
            .kind,
        PipelineStatusKind::Applied
    );
}
#[tokio::test]
async fn pipeline_status_handler_returns_applied_from_state() {
    let app = mk_app_state_for_tests();
    let (block, _) = make_signed_block(1, None);
    let header = block.header();
    let tx = block.external_transactions().next().expect("tx");
    let tx_hash = tx.hash();
    let tx_entry_hash = tx.hash_as_entrypoint();
    let block_hash = store_finalized_history_fixture(&app, block);
    let height = header.height();
    let height_usize = usize::try_from(height.get()).expect("height usize");
    let height_nz = NonZeroUsize::new(height_usize).expect("height");
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    let tx_hashes: HashSet<_> = [tx_entry_hash].into_iter().collect();
    state_block.transactions.insert_block(tx_hashes, height_nz);
    state_block.commit().expect("commit");
    app.state.update_latest_block_header_cache_for_tests(header);
    let resp = pipeline_status_response(app.clone(), tx_hash.to_string(), None, "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    let status_kind = payload
        .get("status")
        .and_then(|status| status.get("kind"))
        .and_then(norito::json::Value::as_str);
    assert_eq!(status_kind, Some("Applied"));
    let resp_entry =
        pipeline_status_response(app.clone(), tx_entry_hash.to_string(), None, "ok").await;
    assert_eq!(resp_entry.status(), StatusCode::OK);
    let payload_entry = torii_json_body(resp_entry).await;
    let status_kind_entry = payload_entry
        .get("status")
        .and_then(|status| status.get("kind"))
        .and_then(norito::json::Value::as_str);
    assert_eq!(status_kind_entry, Some("Applied"));
}
#[tokio::test]
async fn pipeline_status_handler_rejects_inconsistent_committed_membership() {
    let app = mk_app_state_for_tests();
    let (block, _) = make_signed_block(1, None);
    let header = block.header();
    let block_hash = store_finalized_history_fixture(&app, block);
    let bogus_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::prehashed(
        [0x76; Hash::LENGTH],
    ));
    let height = NonZeroUsize::new(
        usize::try_from(header.height().get()).expect("committed height fits usize"),
    )
    .expect("committed height is non-zero");
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    state_block
        .transactions
        .insert_block([bogus_hash].into_iter().collect(), height);
    state_block.commit().expect("commit inconsistent fixture");
    app.state.update_latest_block_header_cache_for_tests(header);
    let result = super::handler_pipeline_transaction_status(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        Some(crate::utils::extractors::ExtractAccept(
            HeaderValue::from_static("application/json"),
        )),
        crate::NoritoStringQuery(PipelineStatusQuery {
            hash: Some(bogus_hash.to_string()),
            scope: Some("local".to_owned()),
        }),
    )
    .await;
    let Err(super::Error::Query(ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
    ))) = result
    else {
        panic!("inconsistent committed membership must fail closed");
    };
    assert_eq!(
        message,
        format!(
            "committed transaction status projection is inconsistent: transaction {bogus_hash} is absent from its finalized carrier"
        ),
        "authenticated output absence must not be confused with missing finality",
    );
}
#[tokio::test]
async fn public_pipeline_status_never_hydrates_trigger_completion_details() {
    let app = mk_app_state_for_tests();
    let sample = make_persisted_data_trigger_completion_block(1, None);
    let header = sample.block.header();
    let height = header.height();
    let height_usize = usize::try_from(height.get()).expect("height usize");
    let height_nz = NonZeroUsize::new(height_usize).expect("height");
    let block_hash = store_finalized_history_fixture(&app, sample.block);
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    let tx_hashes: HashSet<_> = [sample.entrypoint_hash].into_iter().collect();
    state_block.transactions.insert_block(tx_hashes, height_nz);
    state_block.commit().expect("commit");
    app.state.update_latest_block_header_cache_for_tests(header);
    let resp = pipeline_status_response(app.clone(), sample.tx_hash.to_string(), None, "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload
            .get("status")
            .and_then(|status| status.get("kind"))
            .and_then(norito::json::Value::as_str),
        Some("Applied")
    );
    assert!(payload.get("trigger_completions").is_none());
    assert!(payload.get("batch_transfer_outcomes").is_none());
    let encoded = norito::json::to_json(&payload).expect("public status JSON");
    assert!(!encoded.contains(&sample.trigger_id.to_string()));
}
fn transaction_details_test_world(accounts: &[AccountId]) -> World {
    let owner = accounts.first().expect("at least one test account");
    let domain = Domain::new(
        DomainId::try_new("wonderland", "universal").expect("transaction-details test domain"),
    )
    .build(owner);
    let accounts = accounts
        .iter()
        .cloned()
        .map(|account_id| Account::new(account_id).build(owner));
    World::with([domain], accounts, [])
}
fn store_and_index_transaction_details_block(
    app: &SharedAppState,
    block: SignedBlock,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
) -> HashOf<SignedTransaction> {
    let signed_hash = block
        .external_transactions()
        .next()
        .expect("transaction-details fixture contains an external transaction")
        .hash();
    assert_eq!(
        iroha_core::tx::external_entrypoint_hash_from_signed_hash(signed_hash),
        entrypoint_hash,
    );
    let header = block.header();
    let height = NonZeroUsize::new(
        usize::try_from(header.height().get()).expect("transaction-details height fits usize"),
    )
    .expect("transaction-details height is nonzero");
    let block_hash = store_finalized_history_fixture(app, block);
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    state_block
        .transactions
        .insert_block([entrypoint_hash].into_iter().collect(), height);
    state_block
        .commit()
        .expect("commit transaction-details membership index");
    app.state.update_latest_block_header_cache_for_tests(header);
    signed_hash
}
fn signed_transaction_details_query(
    key_pair: &KeyPair,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
) -> SignedQuery {
    authorize_query_for_test(
        iroha_data_model::query::QueryRequest::Start(
            build_exact_transaction_details_query_for_test(entrypoint_hash),
        ),
        AccountId::new(key_pair.public_key().clone()),
    )
    .sign(key_pair)
}
#[tokio::test]
async fn transaction_details_http_sdk_preserves_exact_absence_and_authorization() {
    use axum::{
        Router,
        routing::{get, post},
    };
    use iroha_data_model::query::error::QueryExecutionFail;
    let sender_key = checked_torii_test_ed25519_keypair(0x24, "exact proof HTTP sender");
    let reader_key = checked_torii_test_ed25519_keypair(0x45, "exact proof HTTP registered reader");
    let unknown_key = checked_torii_test_ed25519_keypair(0x46, "exact proof HTTP unknown signer");
    let app = mk_app_state_for_tests_with_world(transaction_details_test_world(&[
        AccountId::new(sender_key.public_key().clone()),
        AccountId::new(reader_key.public_key().clone()),
    ]));
    let (block, committed_hash) = make_signed_block(1, None);
    store_and_index_transaction_details_block(&app, block, committed_hash);
    let missing_hash =
        HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(b"absent exact proof"));
    let network_id = *app.state.network_id_ref();
    let router = Router::new()
        .route(
            iroha_torii_shared::uri::TRANSACTION_DETAILS,
            post(super::handler_pipeline_transaction_details),
        )
        .route(
            "/v1/node/capabilities",
            get(super::handler_node_capabilities),
        )
        .fallback(super::handler_route_not_found)
        .layer(axum::middleware::from_fn(super::capture_response_format))
        .layer(axum::middleware::from_fn(
            super::enforce_typed_error_contract,
        ))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind exact proof fixture");
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .expect("serve exact proof fixture");
    });
    for (key_pair, hash, expected_missing, expected_success) in [
        (reader_key.clone(), missing_hash, true, false),
        (unknown_key, missing_hash, false, false),
        (reader_key, committed_hash, false, false),
        (sender_key, committed_hash, false, true),
    ] {
        let config = iroha::config::Config {
            chain: "exact-proof-fixture".into(),
            network_id,
            account: AccountId::new(key_pair.public_key().clone()),
            account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
            key_pair,
            basic_auth: None,
            torii_api_url: format!("http://{address}/").parse().unwrap(),
            torii_request_timeout: Duration::from_secs(5),
            transaction_ttl: Duration::from_secs(30),
            transaction_status_timeout: Duration::from_secs(5),
            transaction_add_nonce: false,
            sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
            sorafs_anonymity_policy: Default::default(),
            sorafs_rollout_phase: Default::default(),
        };
        // `spawn_blocking` still enters Tokio's runtime context, which the synchronous
        // SDK correctly rejects. A plain thread plus an async result channel lets the
        // actual HTTP server keep progressing without bypassing that SDK guard.
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let worker = std::thread::spawn(move || {
            assert!(tokio::runtime::Handle::try_current().is_err());
            let result = iroha::client::Client::builder(config)
                .build()
                .expect("exact SDK fixture")
                .get_transaction_details(hash);
            assert!(
                result_tx.send(result).is_ok(),
                "SDK fixture result receiver"
            );
        });
        let result = result_rx.await.expect("SDK exact proof worker response");
        worker.join().expect("SDK exact proof worker");
        let failure = result
            .as_ref()
            .err()
            .map(|error| format!("{error:?}").chars().take(2_048).collect::<String>());
        assert_eq!(
            result.is_ok(),
            expected_success,
            "actual Torii→HTTP→SDK success contract: {failure:?}"
        );
        assert_eq!(
            matches!(
                &result,
                Err(iroha::query::QueryError::Validation(
                    ValidationFail::QueryFailed(QueryExecutionFail::NotFound)
                ))
            ),
            expected_missing,
            "only a registered authority's exact missing proof may become typed absence: {failure:?}"
        );
    }
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn transaction_details_allows_sender_and_batch_recipient_but_rejects_other_accounts() {
    use iroha_data_model::events::data::prelude::{
        AssetBatchTransferLegStatus, AssetBatchTransferOutcome,
    };
    let sender_key =
        checked_torii_test_ed25519_keypair(0x24, "derive transaction-details sender key");
    let recipient_key =
        checked_torii_test_ed25519_keypair(0x35, "derive transaction-details recipient key");
    let unrelated_key =
        checked_torii_test_ed25519_keypair(0x36, "derive transaction-details unrelated key");
    let sender = AccountId::new(sender_key.public_key().clone());
    let recipient = AccountId::new(recipient_key.public_key().clone());
    let unrelated = AccountId::new(unrelated_key.public_key().clone());
    let app = mk_app_state_for_tests_with_world(transaction_details_test_world(&[
        sender.clone(),
        recipient.clone(),
        unrelated,
    ]));
    let (mut block, entrypoint_hash) = make_signed_block(1, None);
    let outcome = AssetBatchTransferOutcome {
        leg_index: 0,
        leg_id: "private-receipt".to_owned(),
        asset: AssetId::new(
            AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").expect("asset domain"),
                Name::from_str("rose").expect("asset name"),
            ),
            sender.clone(),
        ),
        destination: recipient.clone(),
        amount: Quantity::from(7_u32),
        status: AssetBatchTransferLegStatus::Applied,
    };
    let mut outputs = block.execution_outputs().to_vec();
    let iroha_data_model::block::execution_output::ExecutionOutputV1::Network(output) =
        &mut outputs[0]
    else {
        unreachable!("single Network fixture")
    };
    assert_eq!(output.input_index, 0);
    assert_eq!(
        block.network_entrypoint_at(0).unwrap().hash(),
        entrypoint_hash
    );
    output
        .result
        .set_batch_transfer_outcomes(vec![outcome.clone()]);
    crate::test_utils::attach_fixture_execution_outputs(&mut block, outputs);
    let signed_hash = store_and_index_transaction_details_block(&app, block, entrypoint_hash);
    let public = pipeline_status_response(
        app.clone(),
        signed_hash.to_string(),
        Some("local"),
        "public status projection",
    )
    .await;
    let public_json = decode_torii_json(public, "public status body", "public status JSON").await;
    assert!(public_json.get("batch_transfer_outcomes").is_none());
    assert!(public_json.get("transaction").is_none());
    let public_text = norito::json::to_json(&public_json).expect("render public status JSON");
    assert!(!public_text.contains("private-receipt"));
    assert!(!public_text.contains(&recipient.to_string()));
    for (label, key_pair) in [("sender", &sender_key), ("recipient", &recipient_key)] {
        let response = super::handler_pipeline_transaction_details(
            State(app.clone()),
            HeaderMap::new(),
            crate::loopback_connect_info(),
            None,
            versioned_query_for_test(signed_transaction_details_query(key_pair, entrypoint_hash)),
        )
        .await
        .unwrap_or_else(|error| {
            panic!("{label} should read involved transaction details: {error}")
        });
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[axum::http::header::CONTENT_TYPE],
            crate::utils::NORITO_MIME_TYPE,
        );
        let body = torii_body_bytes(response, "transaction-details response body").await;
        let details: iroha_torii_shared::PipelineTransactionDetailsResponse =
            norito::decode_canonical_with_limits(
                &body,
                norito::canonical_decode_limits(body.len()),
            )
            .expect("typed transaction-details canonical Norito");
        assert_eq!(details.transaction.entrypoint_hash(), &entrypoint_hash);
        let iroha_data_model::block::execution_output::ExecutionOutputV1::Network(output) =
            details.transaction.output()
        else {
            panic!("transaction details must carry a Network output");
        };
        assert_eq!(
            output.input_index,
            details.transaction.entrypoint_proof().leaf_index()
        );
        assert_eq!(
            output.input_index,
            details.transaction.output_proof().leaf_index()
        );
        let details_json = norito::json::to_value(&details).unwrap();
        assert_eq!(details_json.as_object().unwrap().len(), 2);
        assert!(details_json.get("trigger_completions").is_none());
        assert_eq!(
            details.transaction.result().batch_transfer_outcomes(),
            &[outcome.clone()]
        );
    }
    let error = match super::handler_pipeline_transaction_details(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        versioned_query_for_test(signed_transaction_details_query(
            &unrelated_key,
            entrypoint_hash,
        )),
    )
    .await
    {
        Ok(_) => panic!("an uninvolved account must not read transaction details"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        super::Error::Query(ValidationFail::NotPermitted(_))
    ));
}
#[tokio::test]
async fn transaction_details_native_beneficiaries_preserve_restricted_history_isolation() {
    use iroha_data_model::{
        alias_setup::{
            AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1, AliasIntentV1,
            AliasLeaseAcquisitionV1, AliasQuoteGuardV1, ResolvedAccountAliasV1,
        },
        isi::{InstructionBox, Log, Register, Transfer, alias_setup::EnsureAlias},
    };
    let sender_key = checked_torii_test_ed25519_keypair(0x24, "native details sender");
    let beneficiary_key = checked_torii_test_ed25519_keypair(0x37, "native details beneficiary");
    let unrelated_key = checked_torii_test_ed25519_keypair(0x38, "native details unrelated");
    let sender = AccountId::new(sender_key.public_key().clone());
    let beneficiary = AccountId::new(beneficiary_key.public_key().clone());
    let unrelated = AccountId::new(unrelated_key.public_key().clone());
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("asset domain"),
        Name::from_str("rose").expect("asset name"),
    );
    let instructions = [
        (
            "account creation without alias",
            InstructionBox::from(Register::account(Account::new(beneficiary.clone()))),
            true,
        ),
        (
            "account alias",
            InstructionBox::from(EnsureAlias::new(
                AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
                    alias: ResolvedAccountAliasV1::new(
                        "nativebeneficiary@universal"
                            .parse()
                            .expect("beneficiary alias"),
                        DataSpaceId::UNIVERSAL,
                    ),
                    target_account: beneficiary.clone(),
                    provision: AccountProvisionV1::Create,
                    role: AccountAliasRoleV1::Primary,
                }),
                AliasLeaseAcquisitionV1::new(1, None),
                AliasQuoteGuardV1 {
                    expected_policy_version: 1,
                    expected_payment_asset: asset_definition.clone(),
                    max_amount: Quantity::from(1_u32),
                    valid_until_ms: u64::MAX,
                },
            )),
            true,
        ),
        (
            "ordinary faucet transfer",
            InstructionBox::from(Transfer::asset_quantity(
                AssetId::new(asset_definition, sender.clone()),
                Quantity::from(7_u32),
                beneficiary.clone(),
            )),
            true,
        ),
        (
            "unrelated payload naming the account",
            InstructionBox::from(Log::new(
                iroha_data_model::Level::INFO,
                beneficiary.to_string(),
            )),
            false,
        ),
    ];
    for (label, instruction, names_native_beneficiary) in instructions {
        for applied in [true, false] {
            let mut app =
                crate::tests_runtime_handlers::mk_app_state_for_tests_with_world_and_nexus(
                    transaction_details_test_world(&[
                        sender.clone(),
                        beneficiary.clone(),
                        unrelated.clone(),
                    ]),
                    crate::tests_runtime_handlers::private_ingress_nexus_for_test(),
                );
            let (_, restricted_dataspace) = configure_private_ingress_routes_for_test(&mut app);
            assert!(
                torii_all_dataspace_routes(app.as_ref())
                    .iter()
                    .any(|route| route.dataspace_id == restricted_dataspace)
            );
            let transaction = checked_torii_test_transaction(
                TransactionBuilder::new(
                    signed_query_test_network_id(),
                    sender.clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([instruction.clone()]),
                &sender_key,
                "sign native beneficiary details fixture",
            );
            let entrypoint_hash = transaction.hash_as_entrypoint();
            let expected_wire = transaction
                .encode_wire_v1()
                .expect("native transaction wire");
            // The same equality predicate still cannot be used as a global inventory read.
            let request = request_for_test(
                &beneficiary,
                iroha_data_model::query::QueryRequest::Start(
                    build_exact_transaction_details_query_for_test(entrypoint_hash),
                ),
            );
            let scope = signed_query_scope_for_app(app.as_ref(), &request);
            assert_eq!(scope, SignedQueryScope::AuthorityRouted);
            let denied = torii_authorized_signed_query_routes(app.as_ref(), &request, &scope)
                .expect_err("exact filters must not bypass restricted global history admission");
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            app.pipeline_status_cache.record_entry(
                transaction.hash(),
                PipelineStatusEntry::fresh(PipelineStatusKind::Queued, None, None),
            );
            assert!(
                matches!(
                    pipeline_transaction_details_response(&app, &beneficiary, entrypoint_hash),
                    Err(Error::AppNotFound {
                        code: "transaction_details_not_found",
                        ..
                    })
                ),
                "{label}: a queued target must not establish committed read authority"
            );
            let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 0, 0);
            let mut builder = iroha_data_model::block::builder::BlockBuilder::new(header);
            builder.push_transaction(transaction);
            let mut block = builder.build_with_signature(0, sender_key.private_key());
            let result = if applied {
                Ok(DataTriggerSequence::default())
            } else {
                Err(TransactionRejectionReason::Validation(
                    ValidationFail::NotPermitted("native beneficiary fixture rejected".to_owned()),
                ))
            };
            crate::test_utils::attach_fixture_execution_outputs(
                &mut block,
                vec![
                    iroha_data_model::block::execution_output::ExecutionOutputV1::Network(
                        iroha_data_model::block::execution_output::NetworkExecutionOutputV1 {
                            input_index: 0,
                            result: iroha_data_model::transaction::TransactionResult::new(result),
                            completions: vec![],
                        },
                    ),
                ],
            );
            store_and_index_transaction_details_block(&app, block, entrypoint_hash);
            for (caller_label, key_pair, allowed) in [
                ("sender", &sender_key, true),
                (
                    "beneficiary",
                    &beneficiary_key,
                    applied && names_native_beneficiary,
                ),
                ("unrelated", &unrelated_key, false),
            ] {
                let response = super::handler_pipeline_transaction_details(
                    State(app.clone()),
                    HeaderMap::new(),
                    crate::loopback_connect_info(),
                    None,
                    versioned_query_for_test(signed_transaction_details_query(
                        key_pair,
                        entrypoint_hash,
                    )),
                )
                .await;
                if allowed {
                    let response = response.unwrap_or_else(|error| {
                        panic!("{label}/{caller_label}/{applied}: exact details denied: {error}")
                    });
                    assert_eq!(response.status(), StatusCode::OK);
                    assert_eq!(
                        response.headers()[axum::http::header::CONTENT_TYPE],
                        crate::utils::NORITO_MIME_TYPE,
                    );
                    let body = torii_body_bytes(response, "native beneficiary details").await;
                    let details: iroha_torii_shared::PipelineTransactionDetailsResponse =
                        norito::decode_canonical_with_limits(
                            &body,
                            norito::canonical_decode_limits(body.len()),
                        )
                        .expect("native beneficiary details canonical Norito");
                    let TransactionEntrypoint::External(committed) =
                        details.transaction.entrypoint()
                    else {
                        panic!("native details must retain the actual external transaction");
                    };
                    assert_eq!(committed.encode_wire_v1().unwrap(), expected_wire);
                    assert_eq!(details.transaction.result().is_ok(), applied);
                } else {
                    assert!(
                        matches!(response, Err(Error::Query(ValidationFail::NotPermitted(_)))),
                        "{label}/{caller_label}/{applied}: only a successful actual native beneficiary may read"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn transaction_details_allows_operator_and_rejects_wrong_network_and_replay() {
    let sender_key =
        checked_torii_test_ed25519_keypair(0x24, "derive operator fixture transaction sender");
    let operator_key =
        checked_torii_test_ed25519_keypair(0x37, "derive transaction-details operator key");
    let sender = AccountId::new(sender_key.public_key().clone());
    let operator = AccountId::new(operator_key.public_key().clone());
    let app = mk_app_state_for_tests_with_world(transaction_details_test_world(&[
        sender,
        operator.clone(),
    ]));
    let (block, entrypoint_hash) = make_signed_block(1, None);
    store_and_index_transaction_details_block(&app, block, entrypoint_hash);
    grant_account_permission_for_test(&app, &operator, CanReadAllLedgerData.into());
    let signed = signed_transaction_details_query(&operator_key, entrypoint_hash);
    let signed_bytes = norito::to_bytes(&signed).expect("encode replayable signed-query fixture");
    let first: SignedQuery =
        norito::decode_from_bytes(&signed_bytes).expect("decode first signed-query fixture");
    let replayed: SignedQuery =
        norito::decode_from_bytes(&signed_bytes).expect("decode replayed signed-query fixture");
    let response = super::handler_pipeline_transaction_details(
        State(app.clone()),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        versioned_query_for_test(first),
    )
    .await
    .expect("operator capability should authorize transaction details");
    assert_eq!(response.status(), StatusCode::OK);
    let replay = match super::handler_pipeline_transaction_details(
        State(app.clone()),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        versioned_query_for_test(replayed),
    )
    .await
    {
        Ok(_) => panic!("the same signed-query nonce must be one-shot"),
        Err(error) => error,
    };
    assert!(format!("{replay:?}").contains("nonce already used"));
    let mut wrong_network = authorize_query_for_test(
        iroha_data_model::query::QueryRequest::Start(
            build_exact_transaction_details_query_for_test(entrypoint_hash),
        ),
        operator,
    );
    wrong_network.network_id = NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x38; Hash::LENGTH])),
    );
    let wrong_network = wrong_network.sign(&operator_key);
    let error = match super::handler_pipeline_transaction_details(
        State(app),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        versioned_query_for_test(wrong_network),
    )
    .await
    {
        Ok(_) => panic!("a transaction-details query cannot cross network lineages"),
        Err(error) => error,
    };
    assert!(format!("{error:?}").contains("different network genesis"));
}

#[tokio::test]
async fn native_amx_manifest_witness_rejects_global_operator_and_absent_native_route() {
    let sender_key = checked_torii_test_ed25519_keypair(0x24, "Native witness sender");
    let operator_key = checked_torii_test_ed25519_keypair(0x37, "Native witness operator");
    let sender = AccountId::new(sender_key.public_key().clone());
    let operator = AccountId::new(operator_key.public_key().clone());
    let app = mk_app_state_for_tests_with_world(transaction_details_test_world(&[
        sender,
        operator.clone(),
    ]));
    let (block, entrypoint_hash) = make_signed_block(1, None);
    store_and_index_transaction_details_block(&app, block, entrypoint_hash);
    grant_account_permission_for_test(&app, &operator, CanReadAllLedgerData.into());
    for (path, selector) in [
        ("/v1/pipeline/transactions/amx-manifest-witness/0", "0"),
        ("/v1/pipeline/transactions/amx-manifest-witness/03", "03"),
        ("/v1/pipeline/transactions/amx-manifest-witness/%33", "3"),
    ] {
        let error = super::handler_pipeline_transaction_amx_manifest_witness(
            State(app.clone()),
            path.parse().unwrap(),
            HeaderMap::new(),
            crate::loopback_connect_info(),
            None,
            axum::extract::Path(selector.to_owned()),
            versioned_query_for_test(signed_transaction_details_query(
                &sender_key,
                entrypoint_hash,
            )),
        )
        .await
        .expect_err("noncanonical or universal dataspace selector must fail closed");
        assert!(format!("{error:?}").contains("canonical restricted dataspace selector"));
    }
    let error = super::handler_pipeline_transaction_amx_manifest_witness(
        State(app.clone()),
        "/v1/pipeline/transactions/amx-manifest-witness/3"
            .parse()
            .unwrap(),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        axum::extract::Path("3".to_owned()),
        versioned_query_for_test(signed_transaction_details_query(
            &operator_key,
            entrypoint_hash,
        )),
    )
    .await
    .expect_err("global operator may not read a witness without transaction involvement");
    assert!(format!("{error:?}").contains("transaction_amx_manifest_witness_not_found"));
    let absent_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"absent Native AMX witness target",
    ));
    let absent = super::handler_pipeline_transaction_amx_manifest_witness(
        State(app.clone()),
        "/v1/pipeline/transactions/amx-manifest-witness/3"
            .parse()
            .unwrap(),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        axum::extract::Path("3".to_owned()),
        versioned_query_for_test(signed_transaction_details_query(&operator_key, absent_hash)),
    )
    .await
    .expect_err("absent hash must not have a distinct witness response");
    assert!(format!("{absent:?}").contains("transaction_amx_manifest_witness_not_found"));
    grant_account_permission_for_test(
        &app,
        &operator,
        CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(3),
        }
        .into(),
    );
    assert!(super::account_has_exact_dataspace_read_grant(
        &app,
        &operator,
        DataSpaceId::new(3)
    ));
    let error = super::handler_pipeline_transaction_amx_manifest_witness(
        State(app.clone()),
        "/v1/pipeline/transactions/amx-manifest-witness/3"
            .parse()
            .unwrap(),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        axum::extract::Path("3".to_owned()),
        versioned_query_for_test(signed_transaction_details_query(
            &operator_key,
            entrypoint_hash,
        )),
    )
    .await
    .expect_err("exact dataspace grant passes target auth, but ordinary tx lacks Native proof");
    assert!(format!("{error:?}").contains("transaction_amx_manifest_witness_not_found"));
    let error = super::handler_pipeline_transaction_amx_manifest_witness(
        State(app),
        "/v1/pipeline/transactions/amx-manifest-witness/3"
            .parse()
            .unwrap(),
        HeaderMap::new(),
        crate::loopback_connect_info(),
        None,
        axum::extract::Path("3".to_owned()),
        versioned_query_for_test(signed_transaction_details_query(
            &sender_key,
            entrypoint_hash,
        )),
    )
    .await
    .expect_err("ordinary committed transaction has no Native AMX route witness");
    assert!(format!("{error:?}").contains("transaction_amx_manifest_witness_not_found"));
}

#[test]
fn native_amx_manifest_member_disclosure_requires_each_involvement_or_exact_dataspace_grant() {
    use iroha_data_model::block::execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1};

    let sender_key = checked_torii_test_ed25519_keypair(0x24, "Native manifest target sender");
    let other_key = checked_torii_test_ed25519_keypair(0x38, "Native manifest unrelated sender");
    let sender = AccountId::new(sender_key.public_key().clone());
    let other = AccountId::new(other_key.public_key().clone());
    let app = mk_app_state_for_tests_with_world(transaction_details_test_world(&[
        sender.clone(),
        other.clone(),
    ]));
    let transactions = [
        (&sender_key, "Native target"),
        (&other_key, "Native unrelated sibling"),
        (&sender_key, "Native involved sibling"),
    ]
    .map(|(key, label)| {
        checked_torii_test_transaction(
            TransactionBuilder::new(
                signed_query_test_network_id(),
                AccountId::new(key.public_key().clone()),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([iroha_data_model::prelude::InstructionBox::from(
                Log::new(iroha_data_model::Level::INFO, label.to_owned()),
            )]),
            key,
            "sign exact Native member-disclosure transaction",
        )
    });
    let hashes = transactions
        .iter()
        .map(|transaction| transaction.hash_as_entrypoint())
        .collect::<Vec<_>>();
    let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 0, 0);
    let mut builder = iroha_data_model::block::builder::BlockBuilder::new(header.clone());
    for transaction in transactions {
        builder.push_transaction(transaction);
    }
    let mut block = builder.build_with_signature(0, sender_key.private_key());
    crate::test_utils::attach_fixture_execution_outputs(
        &mut block,
        (0..3)
            .map(|index| {
                ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                    input_index: index,
                    result: iroha_data_model::transaction::TransactionResult::new(Ok(vec![])),
                    completions: vec![],
                })
            })
            .collect(),
    );
    let block_hash = store_finalized_history_fixture(&app, block);
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    state_block.transactions.insert_block(
        hashes.iter().copied().collect(),
        NonZeroUsize::new(1).unwrap(),
    );
    state_block
        .commit()
        .expect("commit all Native member indexes");
    app.state.update_latest_block_header_cache_for_tests(header);

    let target = pipeline_transaction_details_response(&app, &sender, hashes[0])
        .expect("sender reads own target")
        .transaction;
    let unrelated = pipeline_transaction_details_response(&app, &other, hashes[1])
        .expect("unrelated sender reads own transaction")
        .transaction;
    let involved = pipeline_transaction_details_response(&app, &sender, hashes[2])
        .expect("sender reads own sibling")
        .transaction;
    let member = |transaction: &CommittedTransaction| {
        iroha_data_model::block::consensus_v2::NativeAmxApplicationManifestMemberV1 {
            entrypoint_index: u64::from(transaction.entrypoint_proof().leaf_index()),
            source_id: [0x42; Hash::LENGTH],
            entrypoint_hash: *transaction.entrypoint_hash(),
            result_hash: transaction.result().hash(),
        }
    };
    let target_member = member(&target);
    let unrelated_member = member(&unrelated);
    let involved_member = member(&involved);
    let dataspace = DataSpaceId::new(7);
    assert!(
        super::authorize_native_amx_manifest_member_disclosure(
            &app,
            &sender,
            &target,
            dataspace,
            &[target_member.clone(), involved_member],
        )
        .is_ok(),
        "every member is independently readable by the same account"
    );
    let mixed = [target_member, unrelated_member];
    let may_read_mixed = || {
        super::authorize_native_amx_manifest_member_disclosure(
            &app, &sender, &target, dataspace, &mixed,
        )
    };
    assert!(may_read_mixed().is_err(), "unrelated member is private");
    grant_account_permission_for_test(&app, &sender, CanReadAllLedgerData.into());
    assert!(
        may_read_mixed().is_err(),
        "global ledger read cannot disclose a restricted participant leaf"
    );
    grant_account_permission_for_test(
        &app,
        &sender,
        CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(8),
        }
        .into(),
    );
    assert!(
        may_read_mixed().is_err(),
        "a different dataspace grant cannot disclose this leaf"
    );
    grant_account_permission_for_test(
        &app,
        &sender,
        CanReadRestrictedDataspace { dataspace }.into(),
    );
    assert!(
        may_read_mixed().is_ok(),
        "the exact dataspace grant permits the complete participant leaf"
    );
    grant_account_permission_for_test(
        &app,
        &other,
        CanReadRestrictedDataspace { dataspace }.into(),
    );
    assert!(super::account_has_exact_dataspace_read_grant(
        &app, &other, dataspace
    ));
    assert!(
        super::authorize_native_amx_scoped_output_disclosure(
            &app, &other, &target, dataspace, false,
        )
        .is_err(),
        "a scoped-only service signer cannot receive another dataspace's full result"
    );
    assert!(
        super::authorize_native_amx_scoped_output_disclosure(
            &app, &sender, &target, dataspace, false,
        )
        .is_ok(),
        "an involved account may receive its own full cross-dataspace result"
    );
    assert!(
        super::authorize_native_amx_scoped_output_disclosure(
            &app, &other, &target, dataspace, true,
        )
        .is_ok(),
        "an exact grant may receive an exclusive-dataspace result"
    );
}

#[test]
fn transaction_details_rejects_unsigned_and_broadened_queries() {
    let key_pair = checked_torii_test_ed25519_keypair(0x39, "derive transaction-details shape key");
    let authority = AccountId::new(key_pair.public_key().clone());
    let entrypoint_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"transaction-details-shape",
    ));
    let unsigned = authorize_query_for_test(
        iroha_data_model::query::QueryRequest::Start(
            build_exact_transaction_details_query_for_test(entrypoint_hash),
        ),
        authority.clone(),
    );
    let bytes = norito::to_bytes(&unsigned).expect("encode unsigned query request");
    assert!(
        norito::decode_from_bytes::<SignedQuery>(&bytes).is_err(),
        "the signed-query endpoint must not decode an unsigned request as an admission witness",
    );
    let broadened = authorize_query_for_test(
        iroha_data_model::query::QueryRequest::Start(build_find_transactions_query_for_test()),
        authority,
    );
    assert!(
        exact_transaction_details_query_hash(&broadened).is_err(),
        "unbounded transaction history must not qualify as an exact details query",
    );
}
#[tokio::test]
async fn pipeline_status_handler_resolves_sealed_reveal_carrier_and_signed_alias() {
    let app = mk_app_state_for_tests();
    let (block, reveal_entry_hash) = make_sealed_reveal_block(1, None);
    let signed_hash = block
        .external_transactions()
        .next()
        .expect("sealed reveal carries one signed transaction")
        .hash();
    let signed_entrypoint_alias =
        iroha_core::tx::external_entrypoint_hash_from_signed_hash(signed_hash.clone());
    let header = block.header();
    let block_hash = store_finalized_history_fixture(&app, block);
    let height = header.height();
    let height_usize = usize::try_from(height.get()).expect("height usize");
    let height_nz = NonZeroUsize::new(height_usize).expect("height");
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    let entrypoint_hashes: HashSet<_> = [reveal_entry_hash, signed_entrypoint_alias]
        .into_iter()
        .collect();
    state_block
        .transactions
        .insert_block(entrypoint_hashes, height_nz);
    state_block.commit().expect("commit");
    app.state.update_latest_block_header_cache_for_tests(header);
    assert_eq!(
        canonical_carrier_hash_for_indexed_transaction_identity(
            app.as_ref(),
            height_nz,
            &signed_entrypoint_alias,
        )
        .expect("signed execution alias resolves its sealed carrier"),
        reveal_entry_hash
    );
    let resp =
        pipeline_status_response(app.clone(), reveal_entry_hash.to_string(), None, "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload
            .get("status")
            .and_then(|status| status.get("kind"))
            .and_then(norito::json::Value::as_str),
        Some("Applied")
    );
    assert_eq!(
        payload
            .get("resolved_from")
            .and_then(norito::json::Value::as_str),
        Some("state")
    );
    let resp = pipeline_status_response(app, signed_hash.to_string(), None, "signed alias").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload
            .get("status")
            .and_then(|status| status.get("kind"))
            .and_then(norito::json::Value::as_str),
        Some("Applied")
    );
    assert_eq!(
        payload
            .get("resolved_from")
            .and_then(norito::json::Value::as_str),
        Some("state")
    );
}
#[tokio::test]
async fn pipeline_status_handler_prefers_state_over_stale_queued_cache() {
    let app = mk_app_state_for_tests();
    let (block, _) = make_signed_block(1, None);
    let header = block.header();
    let tx = block.external_transactions().next().expect("tx");
    let tx_hash = tx.hash();
    let tx_entry_hash = tx.hash_as_entrypoint();
    let block_hash = store_finalized_history_fixture(&app, block);
    app.pipeline_status_cache.record_entry(
        tx_hash,
        PipelineStatusEntry::fresh(PipelineStatusKind::Queued, None, None),
    );
    let height = header.height();
    let height_usize = usize::try_from(height.get()).expect("height usize");
    let height_nz = NonZeroUsize::new(height_usize).expect("height");
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    let tx_hashes: HashSet<_> = [tx_entry_hash].into_iter().collect();
    state_block.transactions.insert_block(tx_hashes, height_nz);
    state_block.commit().expect("commit");
    app.state.update_latest_block_header_cache_for_tests(header);
    let resp = pipeline_status_response(app.clone(), tx_hash.to_string(), None, "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload
            .get("status")
            .and_then(|status| status.get("kind"))
            .and_then(norito::json::Value::as_str),
        Some("Applied")
    );
    assert_eq!(
        payload
            .get("resolved_from")
            .and_then(norito::json::Value::as_str),
        Some("state")
    );
}
#[tokio::test]
async fn pipeline_status_handler_prefers_state_over_stale_rejected_cache() {
    let app = mk_app_state_for_tests();
    let (block, _) = make_signed_block(1, None);
    let header = block.header();
    let tx = block.external_transactions().next().expect("tx");
    let tx_hash = tx.hash();
    let tx_entry_hash = tx.hash_as_entrypoint();
    let block_hash = store_finalized_history_fixture(&app, block);
    let rejection = TransactionRejectionReason::Validation(ValidationFail::TooComplex);
    app.pipeline_status_cache.record_entry(
        tx_hash,
        PipelineStatusEntry::fresh(
            PipelineStatusKind::Rejected,
            None,
            Some(pipeline_rejection_summary(&rejection)),
        ),
    );
    let height = header.height();
    let height_usize = usize::try_from(height.get()).expect("height usize");
    let height_nz = NonZeroUsize::new(height_usize).expect("height");
    let mut state_block = app.state.block(header.clone());
    state_block.block_hashes.push_for_tests(block_hash);
    let tx_hashes: HashSet<_> = [tx_entry_hash].into_iter().collect();
    state_block.transactions.insert_block(tx_hashes, height_nz);
    state_block.commit().expect("commit");
    app.state.update_latest_block_header_cache_for_tests(header);
    let resp = pipeline_status_response(app.clone(), tx_hash.to_string(), None, "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload
            .get("status")
            .and_then(|status| status.get("kind"))
            .and_then(norito::json::Value::as_str),
        Some("Applied")
    );
    assert_eq!(
        payload
            .get("resolved_from")
            .and_then(norito::json::Value::as_str),
        Some("state")
    );
}
#[tokio::test]
async fn public_pipeline_status_does_not_expose_rejection_details() {
    let app = mk_app_state_for_tests();
    let (block, _) = make_signed_block(1, None);
    let tx_hash = block.external_transactions().next().expect("tx").hash();
    let reason = TransactionRejectionReason::Validation(ValidationFail::TooComplex);
    app.pipeline_status_cache.record_entry(
        tx_hash,
        PipelineStatusEntry::fresh(
            PipelineStatusKind::Rejected,
            None,
            Some(pipeline_rejection_summary(&reason)),
        ),
    );
    let resp = pipeline_status_response(app.clone(), tx_hash.to_string(), None, "ok").await;
    assert_eq!(resp.status(), StatusCode::OK);
    let payload = torii_json_body(resp).await;
    assert_eq!(
        payload
            .get("status")
            .and_then(|status| status.get("kind"))
            .and_then(norito::json::Value::as_str),
        Some("Rejected")
    );
    assert!(
        payload
            .get("status")
            .and_then(|status| status.get("rejection_reason"))
            .is_none()
    );
    let encoded = norito::json::to_json(&payload).expect("public status JSON");
    assert!(!encoded.contains(&reason.to_string()));
}
#[tokio::test]
async fn ledger_headers_respect_from_and_limit() {
    let app = mk_app_state_for_tests();
    let (block1, _) = make_signed_block(1, None);
    let first_header = block1.header();
    let first_hash = store_block(&app, block1);
    record_committed_block_hash_for_test(&app, first_header, first_hash);
    let (block2, _) = make_signed_block(2, Some(first_hash));
    let second_header = block2.header();
    let second_hash = store_block(&app, block2);
    record_committed_block_hash_for_test(&app, second_header, second_hash);
    let resp = super::handler_ledger_headers(
        State(app.clone()),
        crate::NoritoQuery(routing::HistoryWindowQuery {
            from: Some(2),
            limit: Some(1),
        }),
        HeaderMap::new(),
    )
    .await
    .expect("ok");
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_TYPE)
            .map(HeaderValue::as_bytes),
        Some(b"application/json".as_slice())
    );
    let bytes = torii_body_bytes(resp, "body bytes").await;
    let headers: Vec<BlockHeader> = norito::json::from_slice(&bytes).expect("json decode");
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].height().get(), 2);
    let norito_resp = super::handler_ledger_headers(
        State(app),
        crate::NoritoQuery(routing::HistoryWindowQuery {
            from: Some(2),
            limit: Some(2),
        }),
        {
            let mut headers = HeaderMap::new();
            headers.insert(
                axum::http::header::ACCEPT,
                HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
            );
            headers
        },
    )
    .await
    .expect("ok");
    let norito_bytes = torii_body_bytes(norito_resp, "norito body").await;
    let archived = norito::from_bytes::<Vec<BlockHeader>>(&norito_bytes).expect("archive");
    let decoded: Vec<BlockHeader> = norito::core::DeserializePayload::deserialize(archived);
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].height().get(), 2);
    assert_eq!(decoded[1].height().get(), 1);
}
#[tokio::test]
async fn ledger_state_endpoints_return_exact_v2_finality_in_json_and_norito() {
    let (app, _, expected_artifact) = app_with_indexed_sccp_message_for_test(true);
    let expected_root = expected_artifact
        .commit_qc
        .execution_commitment
        .post_state_root;
    let result_root = app
        .state
        .block_by_height(NonZeroUsize::new(1).expect("nonzero height"))
        .expect("committed fixture block")
        .output_merkle_commitment()
        .map(|commitment| Hash::prehashed(*commitment.root().as_ref()))
        .expect("fixture output root");
    assert_ne!(
        expected_root, result_root,
        "the result Merkle root must be an adversarially distinct fallback candidate"
    );
    let mut json_accept = HeaderMap::new();
    json_accept.insert(
        axum::http::header::ACCEPT,
        HeaderValue::from_static("application/json"),
    );
    let resp = handler_ledger_state_root(
        State(Arc::clone(&app)),
        axum::extract::Path(1),
        json_accept.clone(),
    )
    .await
    .expect("authenticated state-root response");
    assert_eq!(
        resp.headers()
            .get(axum::http::header::CONTENT_TYPE)
            .map(HeaderValue::as_bytes),
        Some(b"application/json".as_slice())
    );
    let bytes = torii_body_bytes(resp, "json body").await;
    let value: norito::json::Value = norito::json::from_slice(&bytes).expect("JSON value");
    let mut fields = value
        .as_object()
        .expect("state finality object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "block_hash",
            "block_header",
            "finality_artifact",
            "height",
            "state_root",
        ]
    );
    for retired in ["source", "commit_qc"] {
        let mut hostile = value.clone();
        hostile
            .as_object_mut()
            .expect("state finality object")
            .insert(retired.to_owned(), norito::json::Value::Null);
        assert!(
            norito::json::from_value::<StateFinalityResponse>(hostile).is_err(),
            "closed first-release response accepted retired field {retired}"
        );
    }
    let payload: StateFinalityResponse =
        norito::json::from_slice(&bytes).expect("typed state finality JSON");
    assert_eq!(payload.height, 1);
    assert_eq!(payload.block_hash, expected_artifact.block_hash);
    assert_eq!(payload.block_header.hash(), expected_artifact.block_hash);
    assert_eq!(payload.state_root, expected_root);
    assert_eq!(payload.finality_artifact, expected_artifact);
    let mut accept = HeaderMap::new();
    accept.insert(
        axum::http::header::ACCEPT,
        HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE),
    );
    let norito_resp = handler_ledger_state_root(
        State(Arc::clone(&app)),
        axum::extract::Path(1),
        accept.clone(),
    )
    .await
    .expect("authenticated state-root Norito response");
    let norito_bytes = torii_body_bytes(norito_resp, "norito body").await;
    let archived =
        norito::from_bytes::<StateFinalityResponse>(&norito_bytes).expect("state root archive");
    let decoded: StateFinalityResponse = norito::core::DeserializePayload::deserialize(archived);
    assert_eq!(decoded.state_root, expected_root);
    assert_eq!(decoded.finality_artifact, expected_artifact);
    let resp =
        handler_ledger_state_proof(State(Arc::clone(&app)), axum::extract::Path(1), json_accept)
            .await
            .expect("authenticated state-proof JSON response");
    assert_eq!(
        resp.headers().get(axum::http::header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("application/json"))
    );
    let body = torii_body_bytes(resp, "body").await;
    let proof: StateFinalityResponse = norito::json::from_slice(&body).expect("JSON proof");
    assert_eq!(proof.height, 1);
    assert_eq!(proof.block_hash, expected_artifact.block_hash);
    assert_eq!(proof.state_root, expected_root);
    assert_eq!(proof.finality_artifact, expected_artifact);
    let norito_resp = handler_ledger_state_proof(State(app), axum::extract::Path(1), accept)
        .await
        .expect("authenticated state-proof Norito response");
    let norito_bytes = torii_body_bytes(norito_resp, "bytes").await;
    let archived =
        norito::from_bytes::<StateFinalityResponse>(&norito_bytes).expect("state proof archive");
    let decoded: StateFinalityResponse = norito::core::DeserializePayload::deserialize(archived);
    assert_eq!(decoded.state_root, expected_root);
    assert_eq!(decoded.finality_artifact, expected_artifact);
}
#[tokio::test]
async fn state_proof_http_roundtrip_supports_json_and_norito() {
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        routing::get,
    };
    use tower::ServiceExt as _;
    let (app, _, expected_artifact) = app_with_indexed_sccp_message_for_test(true);
    let expected_root = expected_artifact
        .commit_qc
        .execution_commitment
        .post_state_root;
    let router = Router::new()
        .route(uri::LEDGER_STATE_PROOF, get(handler_ledger_state_proof))
        .with_state(app.clone());
    let request = Request::builder()
        .uri("/v1/ledger/state-proof/1")
        .header(axum::http::header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(axum::http::header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("application/json"))
    );
    let bytes = torii_body_bytes(response, "body").await;
    let proof: StateFinalityResponse = norito::json::from_slice(&bytes).expect("JSON proof");
    assert_eq!(proof.height, 1);
    assert_eq!(proof.block_hash, expected_artifact.block_hash);
    assert_eq!(proof.state_root, expected_root);
    assert_eq!(proof.finality_artifact, expected_artifact);
    let request = Request::builder()
        .uri("/v1/ledger/state-proof/1")
        .header(axum::http::header::ACCEPT, crate::utils::NORITO_MIME_TYPE)
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(axum::http::header::CONTENT_TYPE),
        Some(&HeaderValue::from_static(crate::utils::NORITO_MIME_TYPE))
    );
    let bytes = torii_body_bytes(response, "body").await;
    let archived =
        norito::from_bytes::<StateFinalityResponse>(&bytes).expect("archived state proof");
    let proof: StateFinalityResponse = norito::core::DeserializePayload::deserialize(archived);
    let canonical = crate::frame_test_support::assert_current_frame(
        &proof,
        "iroha_torii::ledger_state_finality::StateFinalityResponse",
    );
    assert_eq!(canonical.as_slice(), bytes.as_ref());
    assert_eq!(proof.height, 1);
    assert_eq!(proof.block_hash, expected_artifact.block_hash);
    assert_eq!(proof.state_root, expected_root);
    assert_eq!(proof.finality_artifact, expected_artifact);
}
fn assert_ledger_state_handler_status(error: Error, expected: StatusCode) {
    assert_eq!(error.into_response().status(), expected);
}
#[tokio::test]
async fn ledger_state_endpoints_require_v2_finality() {
    let (app, _, _) = app_with_indexed_sccp_message_for_test(false);
    let root_error = handler_ledger_state_root(
        State(Arc::clone(&app)),
        axum::extract::Path(1),
        HeaderMap::new(),
    )
    .await
    .expect_err("a state root without v2 finality must fail closed");
    assert_ledger_state_handler_status(root_error, StatusCode::NOT_FOUND);
    let proof_error =
        handler_ledger_state_proof(State(app), axum::extract::Path(1), HeaderMap::new())
            .await
            .expect_err("a state proof without v2 finality must fail closed");
    assert_ledger_state_handler_status(proof_error, StatusCode::NOT_FOUND);
}
#[tokio::test]
async fn ledger_state_endpoints_reject_wrong_height_finality_record() {
    let (app, _, artifact) = app_with_indexed_sccp_message_for_test(true);
    let (block, _) = make_signed_block(2, Some(artifact.block_hash));
    let block_header = block.header();
    let block_hash = store_block(&app, block);
    record_committed_block_hash_for_test(&app, block_header, block_hash);
    let height_one = app.kura.v2_finality_artifact_path_for_testing(1);
    let height_two = app.kura.v2_finality_artifact_path_for_testing(2);
    std::fs::copy(height_one, height_two).expect("install wrong-height finality record");
    let root_error = handler_ledger_state_root(
        State(Arc::clone(&app)),
        axum::extract::Path(2),
        HeaderMap::new(),
    )
    .await
    .expect_err("wrong-height finality must fail closed");
    assert_ledger_state_handler_status(root_error, StatusCode::INTERNAL_SERVER_ERROR);
    let proof_error =
        handler_ledger_state_proof(State(app), axum::extract::Path(2), HeaderMap::new())
            .await
            .expect_err("wrong-height finality proof must fail closed");
    assert_ledger_state_handler_status(proof_error, StatusCode::INTERNAL_SERVER_ERROR);
}
#[tokio::test]
async fn ledger_state_endpoints_reject_forged_v2_finality_signature() {
    let (app, _, artifact) = app_with_indexed_sccp_message_for_test(true);
    let path = app.kura.v2_finality_artifact_path_for_testing(1);
    let mut bytes = std::fs::read(&path).expect("read finality record");
    let signature = artifact.commit_qc.aggregate_signature.as_slice();
    let offsets = bytes
        .windows(signature.len())
        .enumerate()
        .filter_map(|(offset, candidate)| (candidate == signature).then_some(offset))
        .collect::<Vec<_>>();
    assert_eq!(
        offsets.len(),
        1,
        "aggregate signature must have one exact encoded location"
    );
    bytes[offsets[0]] ^= 0x01;
    std::fs::write(path, bytes).expect("forge finality aggregate signature");
    let root_error = handler_ledger_state_root(
        State(Arc::clone(&app)),
        axum::extract::Path(1),
        HeaderMap::new(),
    )
    .await
    .expect_err("forged finality must fail closed");
    assert_ledger_state_handler_status(root_error, StatusCode::INTERNAL_SERVER_ERROR);
    let proof_error =
        handler_ledger_state_proof(State(app), axum::extract::Path(1), HeaderMap::new())
            .await
            .expect_err("forged finality proof must fail closed");
    assert_ledger_state_handler_status(proof_error, StatusCode::INTERNAL_SERVER_ERROR);
}
include!("committed_network_proof_support.rs");

#[tokio::test]
async fn block_proof_handler_emits_norito() {
    use iroha_data_model::block::{
        execution_output::ExecutionOutputV1,
        proofs::{BlockProofs, TrustedBlockProofAnchor},
    };
    let (app, block, artifact) = committed_network_proof_app_for_test();
    let fixture_context = artifact.context_id();
    let expected_entry_commitment = block.network_input_merkle_commitment().unwrap();
    let expected_output_commitment = block.output_merkle_commitment().unwrap();
    assert_eq!(expected_entry_commitment.leaf_count().get(), 2);
    assert_eq!(expected_output_commitment.leaf_count().get(), 4);
    for (index, entry) in block.network_entrypoints().enumerate() {
        let entry_hash = entry.hash();
        let entry_hex = hex::encode(entry_hash.as_ref());
        let resp = super::block_proof_response(
            State(Arc::clone(&app)),
            axum::extract::Path((1, entry_hex)),
        )
        .await
        .expect("exact finalized Network proof");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::CONTENT_TYPE)
                .map(HeaderValue::as_bytes),
            Some(crate::utils::NORITO_MIME_TYPE.as_bytes())
        );
        let bytes = torii_body_bytes(resp, "norito payload").await;
        let proofs: BlockProofs = norito::decode_canonical(&bytes).expect("canonical proof frame");
        assert_eq!(proofs.block_height.get(), 1);
        assert_eq!(proofs.block_hash, block.hash());
        assert_eq!(
            proofs.executed_block_wire_hash,
            block.executed_block_wire_hash().unwrap()
        );
        assert_eq!(proofs.entry_hash, entry_hash);
        assert_eq!(proofs.entry_commitment, expected_entry_commitment);
        assert!(proofs.entry_proof.verify(&expected_entry_commitment));
        assert_eq!(proofs.output_commitment, expected_output_commitment);
        assert!(proofs.output_proof.verify(&expected_output_commitment));
        assert_eq!(
            proofs.output_proof.output(),
            &block.execution_outputs()[index]
        );
        let ExecutionOutputV1::Network(row) = proofs.output_proof.output() else {
            panic!("Network proof")
        };
        assert_eq!(usize::try_from(row.input_index).unwrap(), index);
        assert_eq!(proofs.entry_proof.proof().leaf_index(), row.input_index);
        assert_eq!(proofs.output_proof.proof().leaf_index(), row.input_index);
        assert_eq!(row.result.is_err(), index == 1);
        assert!(proofs.fastpq_transcripts.is_empty());
        let anchor = TrustedBlockProofAnchor::from_untrusted_finality_artifact(
            &block,
            &artifact,
            fixture_context,
            &entry_hash,
        )
        .unwrap();
        assert!(proofs.verify(&anchor));
    }
}
const EXECUTED_BLOCK_WIRE_TEST_OWNER_STACK_BYTES: usize = 8 * 1024 * 1024;
fn run_executed_block_wire_handler_test<F, Fut>(name: &'static str, test: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    let owner = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(EXECUTED_BLOCK_WIRE_TEST_OWNER_STACK_BYTES)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build executed-block handler test runtime")
                .block_on(test());
        })
        .expect("spawn executed-block handler test owner");
    if let Err(payload) = owner.join() {
        std::panic::resume_unwind(payload);
    }
}
#[test]
fn executed_block_wire_handler_returns_the_exact_finalized_canonical_wire() {
    run_executed_block_wire_handler_test("executed-wire-canonical", || async {
        let (app, block, artifact) = committed_network_proof_app_for_test();
        let expected_wire = block.encode_wire().expect("canonical executed wire");
        let commitment = &artifact.commit_qc.execution_commitment;
        assert_eq!(
            commitment.executed_block_wire_hash,
            Hash::new(&expected_wire)
        );
        assert_eq!(
            commitment.executed_block_wire_len,
            u64::try_from(expected_wire.len()).unwrap()
        );
        let response =
            super::ledger_executed_block_wire_response(State(app), axum::extract::Path(1))
                .await
                .expect("finalized block wire");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .map(HeaderValue::as_bytes),
            Some(crate::utils::NORITO_MIME_TYPE.as_bytes())
        );
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::X_CONTENT_TYPE_OPTIONS)
                .map(HeaderValue::as_bytes),
            Some(b"nosniff".as_slice())
        );
        let actual_wire = torii_body_bytes(response, "wire body").await;
        assert_eq!(actual_wire.as_ref(), expected_wire.as_slice());
        assert_eq!(
            Hash::new(actual_wire.as_ref()),
            commitment.executed_block_wire_hash
        );
    });
}
#[test]
fn executed_block_wire_handler_rejects_missing_and_unfinalized_heights() {
    run_executed_block_wire_handler_test("executed-wire-negative-heights", || async {
        let app = mk_app_state_for_tests();
        let (staged, _) = make_signed_block(1, None);
        store_block(&app, staged);
        for height in [1_u64, 2] {
            let error = super::ledger_executed_block_wire_response(
                State(app.clone()),
                axum::extract::Path(height),
            )
            .await
            .expect_err("unfinalized or missing block must fail");
            assert_eq!(error.into_response().status(), StatusCode::NOT_FOUND);
        }
        let error =
            super::ledger_executed_block_wire_response(State(app.clone()), axum::extract::Path(0))
                .await
                .expect_err("zero height must fail");
        assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
        const SMALL_HANDLER_STACK_BYTES: usize = 256 * 1024;
        let small_stack_app = app.clone();
        let caller = std::thread::Builder::new()
            .name("executed-wire-small-handler".to_owned())
            .stack_size(SMALL_HANDLER_STACK_BYTES)
            .spawn(move || {
                for height in [1_u64, 2] {
                    let error =
                        futures::executor::block_on(super::ledger_executed_block_wire_response(
                            State(small_stack_app.clone()),
                            axum::extract::Path(height),
                        ))
                        .expect_err("small-stack staged or missing block must fail");
                    assert_eq!(error.into_response().status(), StatusCode::NOT_FOUND);
                }
                let error =
                    futures::executor::block_on(super::ledger_executed_block_wire_response(
                        State(small_stack_app),
                        axum::extract::Path(0),
                    ))
                    .expect_err("small-stack zero height must fail");
                assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
            })
            .expect("spawn small-stack executed-block handler caller");
        if let Err(payload) = caller.join() {
            std::panic::resume_unwind(payload);
        }
    });
}
#[test]
fn executed_block_wire_handler_fails_closed_on_hash_and_execution_shape_drift() {
    run_executed_block_wire_handler_test("executed-wire-fail-closed", || async {
        let mismatched = mk_app_state_for_tests();
        let (block, _) = make_signed_block(1, None);
        let header = block.header();
        store_block(&mismatched, block);
        let other_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            b"different finalized block hash",
        ));
        record_committed_block_hash_for_test(&mismatched, header, other_hash);
        let error =
            super::ledger_executed_block_wire_response(State(mismatched), axum::extract::Path(1))
                .await
                .expect_err("state/Kura hash drift must fail");
        assert_eq!(
            error.into_response().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        let resultless = mk_app_state_for_tests();
        let (block, _) = make_signed_block(1, None);
        let block = block.canonical_resultless_proposal();
        let header = block.header();
        let block_hash = store_block(&resultless, block);
        record_committed_block_hash_for_test(&resultless, header, block_hash);
        let error =
            super::ledger_executed_block_wire_response(State(resultless), axum::extract::Path(1))
                .await
                .expect_err("resultless proposal must not be exposed as executed wire");
        assert_eq!(
            error.into_response().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    });
}
#[test]
fn block_proof_capacity_responses_distinguish_work_from_bytes() {
    for resource in [
        BlockProofResource::BlockWireBytes,
        BlockProofResource::ResponseBytes,
    ] {
        assert_eq!(
            super::block_proof_capacity_response(resource, 33, 32).status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
    assert_eq!(
        super::block_proof_capacity_response(BlockProofResource::WorkItems, 7, 6).status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        super::executed_block_wire_too_large_response(NonZeroU64::new(1).unwrap()).status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
}
#[test]
fn block_proof_limits_use_the_configured_query_work_ceiling() {
    let app = mk_app_state_for_tests();
    let limits = super::block_proof_limits(&app.state);
    assert_eq!(
        limits.max_work_items,
        app.state.pipeline_snapshot().query_max_fetch_size
    );
    assert_eq!(
        limits.max_block_wire_bytes,
        iroha_data_model::block::proofs::AUTHENTICATED_BLOCK_PROOFS_MAX_BLOCK_WIRE_BYTES_V1 as u64
    );
    assert_eq!(limits.max_response_bytes, limits.max_block_wire_bytes);
}
#[test]
fn block_proof_errors_distinguish_absence_from_persisted_corruption() {
    let height = NonZeroU64::new(7).expect("non-zero height");
    let other_height = NonZeroU64::new(8).expect("non-zero height");
    let entry_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"missing block proof entrypoint",
    ));
    for error in [
        BlockProofError::BlockNotFound(height),
        BlockProofError::EntrypointNotFound {
            entry_hash,
            block_height: height,
        },
    ] {
        assert_eq!(
            super::map_block_proof_error(error).into_response().status(),
            StatusCode::NOT_FOUND
        );
    }
    for error in [
        BlockProofError::BlockHashMismatch {
            block_height: height,
            expected: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                b"expected committed block hash",
            )),
            actual: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                b"mismatched Kura body hash",
            )),
        },
        BlockProofError::BlockHeightMismatch {
            requested: height,
            actual: other_height,
        },
        BlockProofError::Storage {
            block_height: height,
            reason: "bad finalized wire".into(),
        },
        BlockProofError::InvalidOutputs {
            block_height: height,
            reason: "bad complete source join".into(),
        },
        BlockProofError::MissingResults(height),
    ] {
        assert_eq!(
            super::map_block_proof_error(error).into_response().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
include!("part_5b_sccp_bundle.rs");

#[cfg(feature = "connect")]
include!("part_5_threshold_key_lifecycle.rs");

#[tokio::test]
async fn full_ledger_carrier_authentication_precedes_height_or_hash_lookup() {
    let app = mk_app_state_for_tests();
    let wire = super::handler_ledger_executed_block_wire(
        State(Arc::clone(&app)),
        axum::extract::Path(0),
        HeaderMap::new(),
        Method::GET,
        "/v1/ledger/block/0".parse().unwrap(),
    )
    .await
    .expect_err("unsigned request cannot inspect height validity");
    assert_eq!(wire.into_response().status(), StatusCode::UNAUTHORIZED);
    let proof = super::handler_block_proof(
        State(app),
        axum::extract::Path((0, "invalid-hash".to_owned())),
        HeaderMap::new(),
        Method::GET,
        "/v1/ledger/block/0/proof/invalid-hash".parse().unwrap(),
    )
    .await
    .expect_err("unsigned request cannot inspect proof selectors");
    assert_eq!(proof.into_response().status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn full_ledger_carrier_rejects_account_and_dataspace_grants_and_rechecks_revocation() {
    use iroha_executor_data_model::permission::query::CanReadAccountData;
    let key = checked_torii_test_ed25519_keypair(0xc4, "full carrier caller");
    let account = AccountId::new(key.public_key().clone());
    let app = mk_app_state_for_tests_with_world(world_with_account(&account));
    let uri: Uri = "/v1/ledger/block/1".parse().unwrap();
    let authenticate = || {
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &account,
            &key,
            &Method::GET,
            &uri,
            &[],
        );
        super::authenticate_full_ledger_carrier_reader(&app, &headers, &Method::GET, &uri)
    };
    assert!(authenticate().is_err());
    grant_account_permission_for_test(
        &app,
        &account,
        CanReadAccountData {
            account: account.clone(),
        }
        .into(),
    );
    assert!(
        authenticate().is_err(),
        "one account does not authorize unrelated outputs"
    );
    grant_account_permission_for_test(
        &app,
        &account,
        CanReadRestrictedDataspace {
            dataspace: DataSpaceId::new(2),
        }
        .into(),
    );
    assert!(
        authenticate().is_err(),
        "one dataspace does not authorize a mixed carrier"
    );
    let permission: Permission = CanReadAllLedgerData.into();
    grant_account_permission_for_test(&app, &account, permission.clone());
    assert_eq!(authenticate().unwrap(), account);
    let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 0, 0);
    let mut block = app.state.block(header);
    let mut tx = block.transaction();
    assert!(
        tx.world_mut_for_testing()
            .remove_account_permission(&account, &permission)
    );
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    assert!(
        authenticate().is_err(),
        "committed revocation applies to the next read"
    );
}

#[test]
fn full_ledger_carrier_rejects_foreign_network_and_changed_path() {
    let uri: Uri = "/v1/ledger/block/1".parse().unwrap();
    let (app, headers) = foreign_network_signed_app_fixture(&Method::GET, &uri, &[], 0xc5, 0xc7);
    let foreign_key = checked_torii_test_ed25519_keypair(0xc5, "foreign carrier caller");
    let foreign_account = AccountId::new(foreign_key.public_key().clone());
    grant_account_permission_for_test(&app, &foreign_account, CanReadAllLedgerData.into());
    assert!(
        super::authenticate_full_ledger_carrier_reader(&app, &headers, &Method::GET, &uri).is_err()
    );
    let key = checked_torii_test_ed25519_keypair(0xc6, "bound carrier request");
    let account = AccountId::new(key.public_key().clone());
    let app = mk_app_state_for_tests_with_world(world_with_account(&account));
    grant_account_permission_for_test(&app, &account, CanReadAllLedgerData.into());
    let headers = signed_network_app_headers(
        app.state.network_id_ref(),
        &account,
        &key,
        &Method::GET,
        &uri,
        &[],
    );
    let altered: Uri = "/v1/ledger/block/2".parse().unwrap();
    assert!(
        super::authenticate_full_ledger_carrier_reader(&app, &headers, &Method::GET, &altered)
            .is_err()
    );
}

#[test]
fn full_ledger_carrier_honors_exact_role_and_role_revocation() {
    use iroha_data_model::role::{Role, RoleId};
    let key = checked_torii_test_ed25519_keypair(0xc8, "role-bound carrier reader");
    let account = AccountId::new(key.public_key().clone());
    let role_id: RoleId = "full_carrier_reader".parse().unwrap();
    let role = Role::new(role_id.clone(), account.clone())
        .add_permission(CanReadAllLedgerData)
        .build(&account);
    let mut world = World::with_assets_and_roles(
        [],
        [Account::new(account.clone()).build(&account)],
        [],
        [],
        [],
        [role],
    );
    world.grant_role_for_tests(account.clone(), role_id);
    let app = mk_app_state_for_tests_with_world(world);
    assert!(super::require_full_ledger_carrier_permission(&app, &account).is_ok());
    let header = BlockHeader::new(NonZeroU64::new(1).unwrap(), None, None, 0, 0);
    let mut block = app.state.block(header);
    let mut tx = block.transaction();
    tx.world_mut_for_testing().remove_account_roles(&account);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    assert!(super::require_full_ledger_carrier_permission(&app, &account).is_err());
}
