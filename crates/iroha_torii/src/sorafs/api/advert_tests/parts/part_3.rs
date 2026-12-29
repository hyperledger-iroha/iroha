#[tokio::test]
async fn appeal_finance_deposit_submit_settlement_fails_closed_without_runtime_provider() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (mut app, _temp_dir) =
        sorafs_app_state_with_appeal_finance_asset_lock_world(&auth, &expected.asset_definition_id);
    configure_appeal_finance_settlement_submitter(&mut app, &auth.provider);
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .sorafs_appeal_settlement_submitter
        .as_mut()
        .expect("configured submitter")
        .runtime_signers = None;
    seed_appeal_finance_asset_lock(&app, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "frivolous");

    let response = post_appeal_finance_deposit_submit_settlement(app, &auth.provider, body).await;

    let value = assert_json_response(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        "collect missing runtime provider body",
    )
    .await;
    assert_value_str(&value, "status", "missing_required_signer");
    assert_eq!(value.get("operation_id_hex").json_str(), None);
}

#[tokio::test]
async fn appeal_finance_deposit_reconcile_endpoint_reports_pending_forwarder_submission() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    let body = appeal_finance_deposit_settlement_body(&request, &expected, "frivolous");

    let response = post_appeal_finance_deposit_reconcile(app, &auth.provider, body).await;

    let value = ok_json(response, "collect pending reconciliation body").await;
    assert_json_str_fields(
        &value,
        &[
            (
                "schema",
                "sorafs.appeal_finance.deposit_settlement_reconciliation.v1",
            ),
            ("status", "pending_forwarder_submission"),
        ],
    );
    assert_eq!(value.get("reconciled").json_bool(), Some(false));
    assert_json_str_fields(
        &value,
        &[
            ("expected_final_lifecycle_status", "cancelled"),
            ("observed_lifecycle_status", "locked"),
        ],
    );
    assert_eq!(value.get("mismatches").json_array().map(Vec::len), Some(0));
    assert_appeal_finance_reconciliation_digest_hex(&value);
}

#[tokio::test]
async fn appeal_finance_deposit_reconcile_endpoint_reports_in_progress_and_settled() {
    let (auth, request, expected) = appeal_finance_deposit_fixture();
    let (app, _temp_dir) = seeded_appeal_finance_asset_lock_world(&auth, &expected);
    drawdown_appeal_finance_asset_lock(
        &app,
        &expected,
        &auth.provider.account,
        iroha_primitives::numeric::Quantity::from_str("210.0").expect("drawdown amount quantity"),
        2,
    );
    let confirmation =
        appeal_finance_deposit_confirm_request(&request, expected.escrow_id.as_hash().to_string());

    let response = post_appeal_finance_deposit_reconcile(
        app.clone(),
        &auth.provider,
        appeal_finance_deposit_settle_body(confirmation.clone(), "frivolous"),
    )
    .await;

    let value = ok_json(response, "collect in-progress reconciliation body").await;
    assert_value_str(&value, "status", "awaiting_refund_cancel");
    assert_eq!(value.get("reconciled").json_bool(), Some(false));
    assert_value_str(&value, "observed_remaining_amount", "210");
    let in_progress_digest = assert_appeal_finance_reconciliation_digest_hex(&value).to_owned();

    cancel_appeal_finance_asset_lock(&app, &expected, &auth.provider.account, 3);

    let response = post_appeal_finance_deposit_reconcile(
        app,
        &auth.provider,
        appeal_finance_deposit_settle_body(confirmation, "frivolous"),
    )
    .await;

    let value = ok_json(response, "collect settled reconciliation body").await;
    assert_eq!(value.get("status").json_str(), Some("settled"));
    assert_eq!(value.get("reconciled").json_bool(), Some(true));
    assert_value_str(&value, "observed_lifecycle_status", "cancelled");
    assert_eq!(value.get("observed_remaining_amount").json_str(), Some("0"));
    let settled_digest = assert_appeal_finance_reconciliation_digest_hex(&value);
    assert_ne!(settled_digest, in_progress_digest);
}

fn assert_single_governance_publication(
    temp_dir: &TempDir,
    relative_artifact_dir: &str,
    payload_kind: &str,
) {
    let governance_dir = temp_dir.path().join("governance");
    let encoded_files = fs::read_dir(governance_dir.join(relative_artifact_dir))
        .expect("read governance publication dir")
        .map(|entry| entry.expect("governance publication dir entry").path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("to"))
        .count();
    assert_eq!(encoded_files, 1);

    let (_, index) = read_governance_publish_index(temp_dir);
    assert_eq!(
        index
            .get("by_payload_kind")
            .and_then(|value| value.get(payload_kind))
            .json_array()
            .map(Vec::len),
        Some(1)
    );
}

#[tokio::test]
async fn appeal_finance_report_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, _auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let body = appeal_finance_report_body(appeal_finance_report_fixture());

    let response = handle_post_sorafs_appeal_finance_report(
        State(app),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(APPEAL_FINANCE_ROUTE_REPORTS),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn appeal_finance_report_endpoint_publishes_to_governance_dag() {
    let (app, temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let report = appeal_finance_report_fixture();
    let body = appeal_finance_report_body(report.clone());

    let response = post_appeal_finance_report(app, &auth.provider, body).await;

    let value = accepted_json(response, "collect report publish body").await;
    assert_schema(&value, "sorafs.appeal_finance.report.publish.v1");
    assert_eq!(value.get("status").json_str(), Some("accepted"));
    let report_id_hex = hex::encode(report.report_id);
    assert_value_str(&value, "report_id_hex", report_id_hex.as_str());

    assert_single_governance_publication(
        &temp_dir,
        "appeals/finance/case-42",
        APPEAL_FINANCE_REPORT_KIND,
    );
}

#[tokio::test]
async fn transparency_source_entry_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, _auth) = sorafs_app_state_with_orderbook_auth();
    let body = appeal_finance_report_body(appeal_finance_report_fixture());

    let response = handle_post_sorafs_transparency_source_entry(
        State(app),
        HeaderMap::new(),
        Method::POST,
        format!(
            "{TRANSPARENCY_SOURCE_ENTRIES_ROUTE}/{TRANSPARENCY_SOURCE_KIND_APPEAL_FINANCE_REPORT}"
        )
        .parse()
        .expect("transparency source-entry URI"),
        Path(TRANSPARENCY_SOURCE_KIND_APPEAL_FINANCE_REPORT.to_owned()),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn transparency_source_entry_endpoint_records_appeal_finance_report() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_orderbook_auth();
    let report = appeal_finance_report_fixture();
    let body = appeal_finance_report_body(report.clone());

    let response = post_transparency_source_entry(
        app.clone(),
        &auth.provider,
        TRANSPARENCY_SOURCE_KIND_APPEAL_FINANCE_REPORT,
        body,
    )
    .await;

    let value = accepted_json(response, "collect transparency source-entry ingest body").await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.transparency.source_entry.ingest.v1"),
            ("status", "recorded"),
            (
                "source_kind",
                TRANSPARENCY_SOURCE_KIND_APPEAL_FINANCE_REPORT,
            ),
            (
                "event_id",
                format!("appeal-finance-report:{}", hex::encode(report.report_id)).as_str(),
            ),
            ("ledger_kind", "appeal_outcome"),
            ("subject", report.case_id.as_str()),
        ],
    );
    assert_eq!(app.sorafs_node.transparency_ledger_source_entry_count(), 1);

    let publication = app
        .sorafs_node
        .publish_transparency_ledger_cycle_from_source_entries(
            *b"cycle-src-api001",
            1_800_000_000,
            1_800_086_400,
            1_800_086_401,
            None,
        )
        .expect("publish transparency cycle from API source entry");
    assert_eq!(publication.block.entry_count, 1);
    assert_eq!(publication.proofs.len(), 1);
    assert_eq!(publication.proofs[0].entry.subject, report.case_id);
}

#[tokio::test]
async fn transparency_source_entry_endpoint_rejects_duplicate_source_event() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_orderbook_auth();
    let body = appeal_finance_report_body(appeal_finance_report_fixture());

    let first = post_transparency_source_entry(
        app.clone(),
        &auth.provider,
        TRANSPARENCY_SOURCE_KIND_APPEAL_FINANCE_REPORT,
        body.clone(),
    )
    .await;
    assert_eq!(first.status(), StatusCode::ACCEPTED);

    let duplicate = post_transparency_source_entry(
        app.clone(),
        &auth.provider,
        TRANSPARENCY_SOURCE_KIND_APPEAL_FINANCE_REPORT,
        body,
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert_eq!(app.sorafs_node.transparency_ledger_source_entry_count(), 1);
}

#[tokio::test]
async fn transparency_source_entry_endpoint_records_public_notice_sources() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_orderbook_auth();
    for (source_kind, event_id, subject, seed) in [
        (
            TRANSPARENCY_SOURCE_KIND_LEGAL_HOLD_NOTICE,
            "hold-notice-1",
            "hold-case-1",
            0x60,
        ),
        (
            TRANSPARENCY_SOURCE_KIND_REDACTION_NOTICE,
            "redaction-notice-1",
            "redaction-case-1",
            0x70,
        ),
        (
            TRANSPARENCY_SOURCE_KIND_EVIDENCE_ACCESS_SUMMARY,
            "evidence-access-1",
            "evidence-view-1",
            0x80,
        ),
    ] {
        let response = post_transparency_source_entry(
            app.clone(),
            &auth.provider,
            source_kind,
            public_source_entry_body(public_source_entry_request(event_id, subject, seed)),
        )
        .await;
        let value = accepted_json(response, "collect public source-entry ingest body").await;
        assert_eq!(value.get("source_kind").json_str(), Some(source_kind));
        assert_eq!(value.get("event_id").json_str(), Some(event_id));
        assert_eq!(value.get("subject").json_str(), Some(subject));
    }
    assert_eq!(app.sorafs_node.transparency_ledger_source_entry_count(), 3);

    let publication = app
        .sorafs_node
        .publish_transparency_ledger_cycle_from_source_entries(
            *b"cycle-pub-api001",
            1_800_000_000,
            1_800_604_800,
            1_800_604_801,
            None,
        )
        .expect("publish transparency cycle from public source entries");
    assert_eq!(publication.block.entry_count, 3);
    let kinds = publication
        .proofs
        .iter()
        .map(|proof| &proof.entry.kind)
        .collect::<Vec<_>>();
    assert!(kinds.contains(&&ModerationLedgerEntryKindV1::LegalHold));
    assert!(kinds.contains(&&ModerationLedgerEntryKindV1::Redaction));
    assert!(kinds.contains(&&ModerationLedgerEntryKindV1::EvidenceAccess));
}

#[tokio::test]
async fn transparency_source_entry_endpoint_rejects_invalid_public_notice() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_orderbook_auth();
    let mut request = public_source_entry_request("hold-notice-1", "hold-case-1", 0x60);
    request.metadata = Some(vec![
        TransparencyLedgerMetadataDto {
            key: "z-last".to_string(),
            value: "bad-order".to_string(),
        },
        TransparencyLedgerMetadataDto {
            key: "a-first".to_string(),
            value: "bad-order".to_string(),
        },
    ]);

    let response = post_transparency_source_entry(
        app,
        &auth.provider,
        TRANSPARENCY_SOURCE_KIND_LEGAL_HOLD_NOTICE,
        public_source_entry_body(request),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn privacy_aggregate_source_event_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, _auth) = sorafs_app_state_with_orderbook_auth();
    let body = privacy_aggregate_source_event_body(privacy_aggregate_source_event_request(
        "privacy-event-a",
    ));

    let response = handle_post_sorafs_transparency_privacy_aggregate_source_event(
        State(app),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(TRANSPARENCY_PRIVACY_AGGREGATE_SOURCE_EVENTS_ROUTE),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn privacy_aggregate_source_event_endpoint_records_event_for_cycle_publication() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_orderbook_auth();
    let body = privacy_aggregate_source_event_body(privacy_aggregate_source_event_request(
        "privacy-event-a",
    ));

    let response = post_privacy_aggregate_source_event(app.clone(), &auth.provider, body).await;

    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let body = collect_body_bytes(
        response.into_body(),
        "collect privacy aggregate source-event ingest body",
    )
    .await;
    let value: Value =
        norito::json::from_slice(&body).expect("decode privacy aggregate source-event ingest body");
    assert_schema(
        &value,
        "sorafs.transparency.privacy_aggregate_source_event.ingest.v1",
    );
    assert_eq!(value.get("status").json_str(), Some("accepted"));
    assert_eq!(value.get("event_id").json_str(), Some("privacy-event-a"));
    assert!(value.get("retained_source_event_count").is_none());
    assert_eq!(app.sorafs_node.privacy_aggregate_source_event_count(), 1);
}

#[tokio::test]
async fn privacy_aggregate_source_event_endpoint_replays_exact_duplicate_event() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_orderbook_auth();
    let request = privacy_aggregate_source_event_request("privacy-event-a");
    let body = privacy_aggregate_source_event_body(request);

    let first =
        post_privacy_aggregate_source_event(app.clone(), &auth.provider, body.clone()).await;
    assert_eq!(first.status(), StatusCode::ACCEPTED);

    let duplicate = post_privacy_aggregate_source_event(app.clone(), &auth.provider, body).await;
    let value = ok_json(duplicate, "collect repeated source-event body").await;
    assert_eq!(value.get("status").json_str(), Some("already_recorded"));
    assert_eq!(app.sorafs_node.privacy_aggregate_source_event_count(), 1);
}

#[test]
fn privacy_aggregate_source_event_requires_subject_digest() {
    let body = norito::json::to_vec(&norito::json!({
        "event_id": "privacy-event-a",
        "occurred_at_unix": 1_800_000_010_u64,
        "population_label": "jurisdiction-a",
        "metrics": [
            {"key": "appeals_upheld", "value": 1_u64, "unit": "count"}
        ],
    }))
    .expect("encode source event without subject digest");

    let response = privacy_aggregate_source_event_from_body(&body)
        .expect_err("missing subject digest must be rejected");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn privacy_aggregate_publish_due_rejects_caller_supplied_policy() {
    let body = norito::json::to_vec(&norito::json!({
        "now_unix": 211_u64,
        "aggregate_id_prefix": "legacy-caller-policy",
        "privacy_mode": "suppression",
        "suppression_threshold": 1_u64,
    }))
    .expect("encode retired publish-due policy fields");

    let response = privacy_aggregate_publish_due_request_from_body(&body)
        .expect_err("caller-supplied privacy policy must be rejected");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn privacy_aggregate_publish_due_rejects_caller_supplied_prf_output() {
    let body = norito::json::to_vec(&norito::json!({
        "now_unix": 211_u64,
        "cycle_prf_output_hex": ("5a".repeat(32)),
    }))
    .expect("encode retired caller PRF field");

    let response = privacy_aggregate_publish_due_request_from_body(&body)
        .expect_err("caller-supplied PRF output must be rejected as an unknown field");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn privacy_aggregate_publish_due_endpoint_requires_canonical_request_auth() {
    let (app, _temp_dir, _auth) = sorafs_app_state_with_privacy_aggregate_schedule();
    let body = privacy_aggregate_publish_due_body(privacy_aggregate_publish_due_request(211));

    let response = handle_post_sorafs_transparency_privacy_aggregate_publish_due(
        State(app),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(TRANSPARENCY_PRIVACY_AGGREGATE_PUBLISH_DUE_ROUTE),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn privacy_aggregate_publish_due_endpoint_publishes_configured_cycle() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_privacy_aggregate_schedule();
    let source_body = privacy_aggregate_source_event_body(
        privacy_aggregate_source_event_request_at("privacy-event-a", 110),
    );
    let source_response =
        post_privacy_aggregate_source_event(app.clone(), &auth.provider, source_body).await;
    assert_eq!(source_response.status(), StatusCode::ACCEPTED);

    let response = post_privacy_aggregate_publish_due(
        app.clone(),
        &auth.provider,
        privacy_aggregate_publish_due_body(privacy_aggregate_publish_due_request(211)),
    )
    .await;

    let value = ok_json(response, "collect privacy aggregate publish-due body").await;
    assert_schema(
        &value,
        "sorafs.transparency.privacy_aggregate.publish_due.v1",
    );
    assert_eq!(value.get("status").json_str(), Some("published"));
    assert_eq!(value.get("published").json_bool(), Some(true));
    assert!(value.get("retained_source_event_count").is_none());
    let window = value.get("window").json_object().expect("window object");
    assert_eq!(window.get("cycle_start_unix").json_u64(), Some(100));
    assert_eq!(window.get("cycle_end_unix").json_u64(), Some(200));
    let publication = value
        .get("publication")
        .json_object()
        .expect("publication summary");
    assert_eq!(publication.get("entry_count").json_u64(), Some(1));
    assert_eq!(publication.get("proof_count").json_u64(), Some(1));
    assert!(
        publication
            .get("block_hash_hex")
            .json_str()
            .is_some_and(|hash| hash.len() == 64)
    );

    let repeat = post_privacy_aggregate_publish_due(
        app,
        &auth.provider,
        privacy_aggregate_publish_due_body(privacy_aggregate_publish_due_request(211)),
    )
    .await;
    let value = ok_json(repeat, "collect repeated publish-due body").await;
    assert_eq!(value.get("status").json_str(), Some("published"));
    assert_eq!(value.get("published").json_bool(), Some(true));
}

#[tokio::test]
async fn privacy_aggregate_publish_due_endpoint_commits_empty_suppression_window() {
    let (app, _temp_dir, auth) = sorafs_app_state_with_privacy_aggregate_schedule();

    let response = post_privacy_aggregate_publish_due(
        app,
        &auth.provider,
        privacy_aggregate_publish_due_body(privacy_aggregate_publish_due_request(211)),
    )
    .await;

    let value = ok_json(response, "collect no-source publish-due body").await;
    assert_value_str(&value, "status", "all_buckets_suppressed");
    assert_eq!(value.get("published").json_bool(), Some(false));
}

#[tokio::test]
async fn appeal_finance_weekly_rollup_endpoint_publishes_to_governance_dag() {
    let (app, temp_dir, auth) = sorafs_app_state_with_appeal_finance_governance_publisher();
    let rollup = appeal_finance_weekly_rollup_fixture();
    let body = appeal_finance_weekly_rollup_body(rollup.clone());

    let response = post_appeal_finance_weekly_rollup(app, &auth.provider, body).await;

    let value = accepted_json(response, "collect weekly rollup publish body").await;
    assert_schema(&value, "sorafs.appeal_finance.weekly_rollup.publish.v1");
    assert_eq!(value.get("cycle").json_str(), Some("2026-W26"));
    assert_eq!(
        value
            .get("source_report_ids_hex")
            .json_array()
            .map(Vec::len),
        Some(1)
    );

    assert_single_governance_publication(
        &temp_dir,
        "appeals/finance/weekly/2026-W26",
        APPEAL_FINANCE_WEEKLY_ROLLUP_KIND,
    );
}

async fn post_appeal_finance_report(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_REPORTS);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_report(State(app), headers, method, uri, body).await
}

async fn post_transparency_source_entry(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    source_kind: &str,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri: Uri = format!("{TRANSPARENCY_SOURCE_ENTRIES_ROUTE}/{source_kind}")
        .parse()
        .expect("transparency source-entry URI");
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_transparency_source_entry(
        State(app),
        headers,
        method,
        uri,
        Path(source_kind.to_owned()),
        body,
    )
    .await
}

async fn post_privacy_aggregate_source_event(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(TRANSPARENCY_PRIVACY_AGGREGATE_SOURCE_EVENTS_ROUTE);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_transparency_privacy_aggregate_source_event(
        State(app),
        headers,
        method,
        uri,
        body,
    )
    .await
}

async fn post_privacy_aggregate_publish_due(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(TRANSPARENCY_PRIVACY_AGGREGATE_PUBLISH_DUE_ROUTE);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_transparency_privacy_aggregate_publish_due(
        State(app),
        headers,
        method,
        uri,
        body,
    )
    .await
}

async fn post_transparency_proof_token_issuance(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(TRANSPARENCY_PROOF_TOKEN_ISSUANCES_ROUTE);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_transparency_token_issuance(State(app), headers, method, uri, body).await
}

async fn post_appeal_finance_deposit(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSITS);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_deposit(State(app), headers, method, uri, body).await
}

async fn post_appeal_finance_deposit_confirm(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSIT_CONFIRM);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_deposit_confirm(State(app), headers, method, uri, body).await
}

async fn post_appeal_finance_deposit_settle(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSIT_SETTLE);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_deposit_settle(State(app), headers, method, uri, body).await
}

async fn post_appeal_finance_deposit_submit_settlement(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSIT_SUBMIT_SETTLEMENT);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_deposit_submit_settlement(
        State(app),
        headers,
        method,
        uri,
        body,
    )
    .await
}

async fn post_appeal_finance_deposit_reconcile(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_DEPOSIT_RECONCILE);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_deposit_reconcile(State(app), headers, method, uri, body)
        .await
}

async fn get_appeal_finance_deposit(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    escrow_id_hex: &str,
) -> Response {
    let method = Method::GET;
    let uri = format!("{APPEAL_FINANCE_ROUTE_DEPOSITS}/{escrow_id_hex}")
        .parse()
        .expect("deposit status uri");
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &[]);
    handle_get_sorafs_appeal_finance_deposit(
        State(app),
        headers,
        method,
        uri,
        Path(escrow_id_hex.to_owned()),
    )
    .await
}

async fn post_appeal_finance_weekly_rollup(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(APPEAL_FINANCE_ROUTE_WEEKLY_ROLLUPS);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_appeal_finance_weekly_rollup(State(app), headers, method, uri, body).await
}

fn moderation_repro_body(
    manifest_id: [u8; 16],
    runner_hash: [u8; 32],
    runtime_version: String,
    issued_at_unix: u64,
    domain_tag: &str,
    run_nonce: [u8; 32],
    notes: &str,
) -> ModerationReproBodyV1 {
    ModerationReproBodyV1 {
            schema_version: MODERATION_REPRO_MANIFEST_VERSION_V1,
            manifest_id,
            manifest_digest: [0; 32],
            runner_hash,
            runtime_version,
            issued_at_unix,
            seed_material: ModerationSeedMaterialV1 {
                domain_tag: domain_tag.to_owned(),
                seed_version: 1,
                run_nonce,
            },
            thresholds: ModerationThresholdsV1 {
                quarantine: 6_000,
                escalate: 8_500,
            },
            models: vec![ModerationModelFingerprintV1 {
                model_id: [0x55; 16],
                artifact_path: "models/model-55.norito".to_string(),
                artifact_bytes: 1,
                artifact_digest: [0x66; 32],
                weights_digest: [0x77; 32],
                engine: iroha_data_model::sorafs::moderation::ModerationModelEngineV1::DeterministicLinearV1,
                feature_profile: iroha_data_model::sorafs::moderation::ModerationFeatureProfileV1::ByteHistogramAndBigramV1,
                calibration_knot_count: 2,
                max_input_bytes: 1024,
                max_operations: 3073,
                working_memory_bytes: 4096,
                weight: Some(10_000),
            }],
            notes: Some(notes.to_owned()),
        }
}

fn moderation_repro_manifest_fixture(
    manifest_id_byte: u8,
    manifest_digest_byte: u8,
    runner_hash_byte: u8,
) -> ModerationReproManifestV1 {
    let mut body = moderation_repro_body(
        [manifest_id_byte; 16],
        [runner_hash_byte; 32],
        format!("sorafs-ai-runner {runner_hash_byte}.0.0"),
        1_800_000_000 + u64::from(runner_hash_byte),
        "sfm4a:calibration",
        [manifest_digest_byte; 32],
        "registry API fixture",
    );
    body.refresh_manifest_digest()
        .expect("refresh registry API fixture manifest digest");
    let keypair = KeyPair::try_from_seed(vec![0x9C; 32], Algorithm::Ed25519)
        .expect("moderation registry fixture keypair");
    let signature = SignatureOf::try_new(keypair.private_key(), &body)
        .expect("moderation registry fixture signature");
    ModerationReproManifestV1 {
        body,
        signatures: vec![ModerationReproSignatureV1 {
            role: "council".to_string(),
            public_key: keypair.public_key().clone(),
            signature,
        }],
    }
}

fn moderation_screening_test_material() -> (
    ModerationReproManifestV1,
    ModerationTrustPolicyV1,
    KeyPair,
    BTreeSet<PublicKey>,
) {
    let manifest_key =
        KeyPair::try_from_seed(vec![0xA8; 32], Algorithm::Ed25519).expect("manifest key");
    let governance_key =
        KeyPair::try_from_seed(vec![0xA6; 32], Algorithm::Ed25519).expect("governance key");
    let runner_key =
        KeyPair::try_from_seed(vec![0xA7; 32], Algorithm::Ed25519).expect("runner key");
    let mut body = moderation_repro_body(
        [0x57; 16],
        [0x67; 32],
        "sorafs-ai-runner test-auth-v1".to_owned(),
        1_700_000_000,
        "sfm4a:test-auth",
        [0x44; 32],
        "authenticated screening API fixture",
    );
    body.refresh_manifest_digest().expect("manifest digest");
    let manifest = ModerationReproManifestV1 {
        signatures: vec![ModerationReproSignatureV1 {
            role: "council".to_owned(),
            public_key: manifest_key.public_key().clone(),
            signature: SignatureOf::try_new(manifest_key.private_key(), &body)
                .expect("sign manifest"),
        }],
        body,
    };
    let mut policy_body = ModerationTrustPolicyBodyV1 {
        schema_version: MODERATION_TRUST_POLICY_VERSION_V1,
        policy_id: [0xB1; 16],
        policy_digest: [0; 32],
        manifest_id: manifest.body.manifest_id,
        manifest_digest: manifest.body.manifest_digest,
        runner_hash: manifest.body.runner_hash,
        issued_at_unix: 1_700_000_100,
        valid_from_unix: 1_700_000_100,
        valid_until_unix: 2_000_000_000,
        result_quorum: 1,
        governance_quorum: 1,
        max_result_age_secs: 3_600,
        max_result_ttl_secs: 600,
        max_clock_skew_secs: 30,
        trusted_signers: vec![ModerationTrustedSignerV1 {
            role: "runner".to_owned(),
            public_key: runner_key.public_key().clone(),
            valid_from_unix: 1_700_000_100,
            valid_until_unix: 2_000_000_000,
            revoked_at_unix: None,
        }],
        notes: None,
    };
    policy_body.refresh_policy_digest().expect("policy digest");
    let policy = ModerationTrustPolicyV1 {
        signatures: vec![ModerationTrustPolicySignatureV1 {
            role: "governance".to_owned(),
            public_key: governance_key.public_key().clone(),
            signature: SignatureOf::try_new(governance_key.private_key(), &policy_body)
                .expect("sign trust policy"),
        }],
        body: policy_body,
    };
    let anchors = BTreeSet::from([governance_key.public_key().clone()]);
    (manifest, policy, runner_key, anchors)
}

fn adversarial_corpus_manifest_fixture() -> AdversarialCorpusManifestV1 {
    AdversarialCorpusManifestV1 {
        schema_version: ADVERSARIAL_CORPUS_VERSION_V1,
        issued_at_unix: 1_800_000_010,
        cohort_label: Some("sfm4a-api-2026-q1".to_string()),
        families: vec![AdversarialPerceptualFamilyV1 {
            family_id: [0x21; 16],
            description: "jpeg jitter corpus".to_string(),
            variants: vec![AdversarialPerceptualVariantV1 {
                variant_id: [0x31; 16],
                attack_vector: "jpeg_jitter".to_string(),
                reference_cid_b64: None,
                perceptual_hash: Some([0x41; 32]),
                hamming_radius: 8,
                embedding_digest: None,
                notes: Some("hash match".to_string()),
            }],
        }],
    }
}

fn moderation_model_registry_body<T>(manifest: &T) -> Bytes
where
    T: norito::NoritoSerialize,
{
    let manifest_b64 =
        BASE64_STANDARD.encode(norito::to_bytes(manifest).expect("encode registry manifest"));
    Bytes::from(
        norito::json::to_vec(&ModerationModelRegistryManifestRequestDto { manifest_b64 })
            .expect("encode registry request"),
    )
}

fn moderation_screening_result_body(
    subject: &str,
    subject_digest_byte: u8,
    _manifest_id_byte: u8,
    _runner_hash_byte: u8,
    combined_score_bps: u16,
    verdict: &str,
    screened_at_unix: u64,
) -> Bytes {
    moderation_screening_result_body_with_subject_digest(
        subject,
        hex::encode([subject_digest_byte; 32]),
        0,
        0,
        combined_score_bps,
        verdict,
        screened_at_unix,
    )
}

fn moderation_quarantine_review_body(reviewed_by: &str, reviewed_at_unix: u64) -> Bytes {
    Bytes::from(
        norito::json::to_vec(&ModerationQuarantineReviewRequestDto {
            reviewed_by: reviewed_by.to_owned(),
            reviewed_at_unix: Some(reviewed_at_unix),
            notes: Some("review endpoint fixture".to_owned()),
        })
        .expect("encode quarantine review request"),
    )
}

fn moderation_quarantine_release_body(release_authority: &str, released_at_unix: u64) -> Bytes {
    Bytes::from(
        norito::json::to_vec(&ModerationQuarantineReleaseRequestDto {
            release_authority: release_authority.to_owned(),
            released_at_unix: Some(released_at_unix),
            notes: Some("release endpoint fixture".to_owned()),
        })
        .expect("encode quarantine release request"),
    )
}

fn moderation_quarantine_appeal_handoff_body(
    payer_account: &AccountId,
    destination_account: &AccountId,
) -> Bytes {
    let asset_definition_id =
        iroha_config::parameters::defaults::torii::sorafs_appeal_finance::asset_definition_id();
    Bytes::from(
        norito::json::to_vec(&ModerationQuarantineAppealHandoffRequestDto {
            case_id: "quarantine-native-case".to_owned(),
            round_id: "round-reviewed-1".to_owned(),
            evidence_bundle_digest_hex: hex::encode([0xD3; Hash::LENGTH]),
            class: "content".to_owned(),
            backlog: 3,
            evidence_size_mb: 8,
            urgency: "high".to_owned(),
            panel_size: 5,
            payer_account: payer_account.to_string(),
            destination_account: destination_account.to_string(),
            release_authority_account: Some(destination_account.to_string()),
            asset_definition_id: asset_definition_id.to_string(),
            expires_at_ms: Some(1_800_086_400_000),
            idempotency_key: "quarantine-native-appeal".to_owned(),
        })
        .expect("encode quarantine appeal handoff request"),
    )
}

fn moderation_screening_result_body_with_subject_digest(
    subject: &str,
    subject_digest_hex: String,
    _manifest_id_byte: u8,
    _runner_hash_byte: u8,
    combined_score_bps: u16,
    verdict: &str,
    screened_at_unix: u64,
) -> Bytes {
    let (manifest, policy, runner_key, _) = moderation_screening_test_material();
    let screened_at_unix_now = iroha_network_time_now_ms() / 1_000;
    let expected_verdict = if combined_score_bps >= manifest.body.thresholds.escalate {
        "escalate"
    } else if combined_score_bps >= manifest.body.thresholds.quarantine {
        "quarantine"
    } else {
        "pass"
    };
    assert_eq!(verdict, expected_verdict);
    let mut signed_body = ModerationSignedScreeningBodyV1 {
        schema_version: MODERATION_SIGNED_RESULT_VERSION_V1,
        manifest_id: manifest.body.manifest_id,
        manifest_digest: manifest.body.manifest_digest,
        runner_hash: manifest.body.runner_hash,
        trust_policy_id: policy.body.policy_id,
        trust_policy_digest: policy.body.policy_digest,
        subject: subject.to_owned(),
        subject_digest: parse_hex_fixed::<32>(&subject_digest_hex, "subject_digest_hex")
            .expect("fixture subject digest"),
        model_scores: vec![ModerationModelScoreV1 {
            model_id: manifest.body.models[0].model_id,
            artifact_digest: manifest.body.models[0].artifact_digest,
            score_bps: combined_score_bps,
        }],
        combined_score_bps,
        verdict: verdict.to_owned(),
        screened_at_unix: screened_at_unix_now,
        expires_at_unix: screened_at_unix_now + 300,
        policy_digest: manifest
            .body
            .computed_screening_policy_digest()
            .expect("screening policy digest"),
        evidence_digest: [0; 32],
        notes: Some("authenticated screening API fixture".to_owned()),
    };
    signed_body
        .refresh_evidence_digest()
        .expect("evidence digest");
    let signed_result = ModerationSignedScreeningResultV1 {
        signer_public_key: runner_key.public_key().clone(),
        signature: SignatureOf::try_new(runner_key.private_key(), &signed_body)
            .expect("sign screening result"),
        body: signed_body,
    };
    let mut idempotency_hasher = blake3::Hasher::new();
    idempotency_hasher.update(b"sorafs.torii.test.screening.idempotency.v1");
    idempotency_hasher.update(subject.as_bytes());
    idempotency_hasher.update(&screened_at_unix.to_le_bytes());
    idempotency_hasher.update(&combined_score_bps.to_le_bytes());
    let authority_b64 = BASE64_STANDARD
        .encode(norito::to_bytes(&signed_result).expect("encode signed screening result"));
    Bytes::from(
        norito::json::to_vec(&ModerationScreeningResultRequestDto {
            idempotency_key_hex: hex::encode(idempotency_hasher.finalize().as_bytes()),
            evidence_kind: "signed_result".to_owned(),
            authority_b64,
            committee_member_results_b64: Vec::new(),
        })
        .expect("encode screening result request"),
    )
}

fn moderation_quarantine_object_body(payload: &[u8], captured_at_unix: u64) -> Bytes {
    Bytes::from(
        norito::json::to_vec(&ModerationQuarantineObjectStoreRequestDto {
            payload_b64: BASE64_STANDARD.encode(payload),
            captured_at_unix: Some(captured_at_unix),
            content_type: Some("application/octet-stream".to_owned()),
            notes: None,
        })
        .expect("encode quarantine object request"),
    )
}

fn moderation_uri(path: &'static str) -> Uri {
    Uri::from_static(path)
}

fn moderation_ballot_no_show_plan_uri(case_id: &str, round_id: &str) -> Uri {
    format!(
        "{MODERATION_ROUTE_BALLOTS}/{case_id}/{round_id}/{MODERATION_ROUTE_NO_SHOW_PLAN_SUFFIX}"
    )
    .parse()
    .expect("moderation no-show plan URI")
}

fn moderation_quarantine_action_uri(quarantine_id_hex: &str, suffix: &str) -> Uri {
    format!("{MODERATION_ROUTE_QUARANTINE}/{quarantine_id_hex}/{suffix}")
        .parse()
        .expect("moderation quarantine action URI")
}

async fn post_moderation_registry_repro_manifest(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_uri(MODERATION_ROUTE_MODEL_REGISTRY_REPRO);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_model_registry_repro_manifest(
        State(app),
        headers,
        method,
        uri,
        body,
    )
    .await
}

async fn post_moderation_registry_corpus_manifest(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_uri(MODERATION_ROUTE_MODEL_REGISTRY_CORPORA);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_model_registry_corpus_manifest(
        State(app),
        headers,
        method,
        uri,
        body,
    )
    .await
}

async fn post_moderation_screening_result(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_uri(MODERATION_ROUTE_SCREENING_RESULTS);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_screening_result(State(app), headers, method, uri, body).await
}

async fn post_moderation_quarantine_review(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    quarantine_id_hex: &str,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_quarantine_action_uri(
        quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_REVIEW_SUFFIX,
    );
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_quarantine_review(
        State(app),
        headers,
        method,
        uri,
        Path(quarantine_id_hex.to_owned()),
        body,
    )
    .await
}

async fn post_moderation_quarantine_release(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    quarantine_id_hex: &str,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_quarantine_action_uri(
        quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_RELEASE_SUFFIX,
    );
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_quarantine_release(
        State(app),
        headers,
        method,
        uri,
        Path(quarantine_id_hex.to_owned()),
        body,
    )
    .await
}

async fn post_moderation_quarantine_appeal_handoff(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    quarantine_id_hex: &str,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_quarantine_action_uri(
        quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_APPEAL_HANDOFF_SUFFIX,
    );
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_quarantine_appeal_handoff(
        State(app),
        headers,
        method,
        uri,
        Path(quarantine_id_hex.to_owned()),
        body,
    )
    .await
}

async fn post_moderation_quarantine_object(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    quarantine_id_hex: &str,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = moderation_quarantine_action_uri(
        quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_OBJECT_SUFFIX,
    );
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_quarantine_object(
        State(app),
        headers,
        method,
        uri,
        Path(quarantine_id_hex.to_owned()),
        body,
    )
    .await
}

async fn post_moderation_viewer_audit_report(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(MODERATION_ROUTE_VIEWER_AUDIT_REPORTS);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_viewer_audit_report(State(app), headers, method, uri, body).await
}

async fn post_moderation_viewer_audit_report_publish_due(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    body: Bytes,
) -> Response {
    let method = Method::POST;
    let uri = Uri::from_static(MODERATION_ROUTE_VIEWER_AUDIT_REPORTS_PUBLISH_DUE);
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &body);
    handle_post_sorafs_moderation_viewer_audit_report_publish_due(
        State(app),
        headers,
        method,
        uri,
        body,
    )
    .await
}

async fn get_moderation_quarantine_object(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    quarantine_id_hex: &str,
) -> Response {
    let method = Method::GET;
    let uri = moderation_quarantine_action_uri(
        quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_OBJECT_SUFFIX,
    );
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &[]);
    handle_get_sorafs_moderation_quarantine_object(
        State(app),
        headers,
        method,
        uri,
        Path(quarantine_id_hex.to_owned()),
    )
    .await
}

async fn get_moderation_quarantine_operator_panel(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    quarantine_id_hex: &str,
    raw_query: Option<&str>,
) -> Response {
    let method = Method::GET;
    let path = format!(
        "{MODERATION_ROUTE_QUARANTINE}/{quarantine_id_hex}/{MODERATION_ROUTE_QUARANTINE_OPERATOR_PANEL_SUFFIX}"
    );
    let uri = match raw_query {
        Some(query) => format!("{path}?{query}"),
        None => path,
    }
    .parse()
    .expect("moderation quarantine operator panel URI");
    let headers = signed_app_headers(&signer.account, &signer.keypair, &method, &uri, &[]);
    handle_get_sorafs_moderation_quarantine_operator_panel(
        State(app),
        headers,
        method,
        uri,
        Path(quarantine_id_hex.to_owned()),
        axum::extract::RawQuery(raw_query.map(str::to_owned)),
    )
    .await
}

async fn seed_moderation_quarantine_for_payload(
    app: SharedAppState,
    signer: &OrderbookAccountFixture,
    subject: &str,
    payload: &[u8],
    screened_at_unix: u64,
) -> String {
    let subject_digest_hex = hex::encode(blake3::hash(payload).as_bytes());
    let response = post_moderation_screening_result(
        app,
        signer,
        moderation_screening_result_body_with_subject_digest(
            subject,
            subject_digest_hex,
            0x57,
            0x67,
            7_500,
            "quarantine",
            screened_at_unix,
        ),
    )
    .await;
    if response.status() != StatusCode::ACCEPTED {
        let status = response.status();
        let error_body = collect_body_bytes(
            response.into_body(),
            "collect moderation screening seed error body",
        )
        .await;
        panic!(
            "moderation screening seed returned {status}: {}",
            String::from_utf8_lossy(&error_body)
        );
    }
    let value = response_json(response, "collect screening body").await;
    json_path(&value, &["quarantine", "quarantine_id_hex"])
        .json_str()
        .expect("quarantine id")
        .to_owned()
}

#[test]
fn finalized_orderbook_queries_require_bounded_exact_cursors() {
    let oversized_limit = format!("limit={}", ORDERBOOK_QUERY_MAX_ITEMS_V1 + 1);
    for (case, raw) in [
        ("zero limit", "limit=0"),
        ("oversized limit", oversized_limit.as_str()),
        ("incomplete finalized cursor", "expected_finalized_height=7"),
        ("duplicate limit", "limit=1&limit=2"),
        ("retired since alias", "since=1"),
    ] {
        assert!(
            FinalizedOrderbookReadQuery::parse(Some(raw)).is_err(),
            "{case}: {raw}"
        );
    }

    let block_hash = hex::encode([0x11; 32]);
    let after_id = hex::encode([0x22; 32]);
    let raw = format!(
        "limit=17&expected_finalized_height=7&expected_finalized_block_hash_hex={block_hash}&after_id_hex={after_id}"
    );
    let query = FinalizedOrderbookReadQuery::parse(Some(&raw)).expect("valid exact cursor");
    assert_eq!(query.limit(), 17);
    assert_eq!(
        query
            .expected_finalized_cursor()
            .expect("decode finalized cursor"),
        Some(OrderbookFinalizedCursorV1 {
            height: 7,
            block_hash: [0x11; 32],
        })
    );
    assert_eq!(
        query.after_id().expect("decode page cursor"),
        Some([0x22; 32])
    );

    assert!(
        FinalizedEventQuery::parse(
            Some("after_sequence=2&after_block_height=7"),
            FinalizedEventFamily::Orderbook,
        )
        .is_err()
    );
    let raw = format!(
        "limit=9&after_sequence=2&after_block_height=7&after_block_hash_hex={block_hash}&after_event_index=3"
    );
    let query = FinalizedEventQuery::parse(Some(&raw), FinalizedEventFamily::Orderbook)
        .expect("valid exact event cursor");
    assert_eq!(
        query.orderbook_after().expect("decode event cursor"),
        Some(OrderbookFinalizedEventCursorV1 {
            sequence: 2,
            block_height: 7,
            block_hash: [0x11; 32],
            event_index: 3,
        })
    );
}

#[test]
fn finalized_repair_queries_require_bounded_exact_cursors() {
    let zero_height = format!(
        "expected_finalized_height=0&expected_finalized_block_hash_hex={}",
        "11".repeat(32)
    );
    for (case, raw) in [
        ("incomplete finalized cursor", "expected_finalized_height=7"),
        ("zero finalized height", zero_height.as_str()),
        ("unsupported status filter", "status=queued"),
    ] {
        assert!(
            FinalizedRepairAnchorQuery::parse(Some(raw)).is_err(),
            "{case}: {raw}"
        );
    }

    let block_hash = hex::encode([0x11; 32]);
    let after_task_id = hex::encode([0x22; 32]);
    let raw = format!(
        "limit=17&expected_finalized_height=7&expected_finalized_block_hash_hex={block_hash}&after_task_id_hex={after_task_id}"
    );
    let query = FinalizedRepairTaskQuery::parse(Some(&raw)).expect("valid repair task cursor");
    assert_eq!(query.limit(), 17);
    assert_eq!(
        query
            .expected_finalized_cursor()
            .expect("decode repair finalized cursor"),
        Some(RepairFinalizedCursorV1 {
            height: 7,
            block_hash: [0x11; 32],
        })
    );
    assert_eq!(
        query.after_task_id().expect("decode repair task cursor"),
        Some([0x22; 32])
    );
    let oversized_limit = format!("limit={}", REPAIR_QUERY_MAX_ITEMS_V1 + 1);
    let zero_task_id = format!("after_task_id_hex={}", "00".repeat(32));
    for (case, raw) in [
        ("zero limit", "limit=0"),
        ("oversized limit", oversized_limit.as_str()),
        ("duplicate limit", "limit=1&limit=2"),
        ("zero task id", zero_task_id.as_str()),
    ] {
        assert!(
            FinalizedRepairTaskQuery::parse(Some(raw)).is_err(),
            "{case}: {raw}"
        );
    }

    assert!(
        FinalizedEventQuery::parse(
            Some("after_sequence=2&after_block_height=7"),
            FinalizedEventFamily::Repair,
        )
        .is_err()
    );
    let raw = format!(
        "limit=9&after_sequence=2&after_block_height=7&after_block_hash_hex={block_hash}&after_event_index=3"
    );
    let query = FinalizedEventQuery::parse(Some(&raw), FinalizedEventFamily::Repair)
        .expect("valid repair event cursor");
    assert_eq!(
        query.repair_after().expect("decode repair event cursor"),
        Some(RepairFinalizedEventCursorV1 {
            sequence: 2,
            block_height: 7,
            block_hash: [0x11; 32],
            event_index: 3,
        })
    );
}

#[tokio::test]
async fn repair_api_capability_is_independent_of_local_storage() {
    let (disabled_app, _disabled_dir, _disabled_auth) = sorafs_app_state_with_orderbook_auth();
    assert!(disabled_app.sorafs_node.is_enabled());
    assert!(!repair_api_enabled(&disabled_app));
    let response =
        handle_get_sorafs_repair_status(State(disabled_app), axum::extract::RawQuery(None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let (mut enabled_app, _enabled_storage_dir, _enabled_auth) =
        sorafs_app_state_with_orderbook_auth();
    let (repair_node, _repair_dir) = sorafs_node_without_storage_with_repair();
    let app_inner = Arc::get_mut(&mut enabled_app).expect("unique app state");
    app_inner.sorafs_node = repair_node;
    assert!(!enabled_app.sorafs_node.is_enabled());
    assert!(repair_api_enabled(&enabled_app));
    let response =
        handle_get_sorafs_repair_status(State(enabled_app), axum::extract::RawQuery(None)).await;
    assert_ne!(
        response.status(),
        StatusCode::NOT_FOUND,
        "repair-enabled authoritative state must remain visible without local storage"
    );
}

fn signed_moderation_transaction(
    app: &SharedAppState,
    signer: &OrderbookAccountFixture,
    instruction: InstructionBox,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        app.chain_id.as_ref().clone(),
        signer.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_ttl(Duration::from_millis(
        sorafs_node::moderation_orchestrator::MODERATION_TRANSACTION_TTL_MS_V1,
    ));
    builder
        .with_instructions([instruction])
        .sign(signer.keypair.private_key())
}

fn signed_native_transaction(
    app: &SharedAppState,
    signer: &OrderbookAccountFixture,
    instructions: Vec<InstructionBox>,
) -> SignedTransaction {
    TransactionBuilder::new(
        app.chain_id.as_ref().clone(),
        signer.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(signer.keypair.private_key())
}

#[test]
fn moderation_command_contract_requires_exact_chain_signature_route_and_one_instruction() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let assignment: InstructionBox = AcceptSorafsModerationJurorAssignment::new(
        "case-route-1".to_owned(),
        "round-1".to_owned(),
        [0x51; 32],
    )
    .into();
    let transaction = signed_moderation_transaction(&app, &auth.provider, assignment.clone());
    validate_moderation_signed_transaction(
        &app,
        &transaction,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect("matching caller-signed assignment route must pass");

    let response = validate_moderation_signed_transaction(
        &app,
        &transaction,
        ModerationCommandRouteV1::ActivateCase,
    )
    .expect_err("wrong-route moderation ISI must fail before ingress");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut multiple_builder = TransactionBuilder::new(
        app.chain_id.as_ref().clone(),
        auth.provider.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    multiple_builder.set_ttl(Duration::from_millis(
        sorafs_node::moderation_orchestrator::MODERATION_TRANSACTION_TTL_MS_V1,
    ));
    let multiple = multiple_builder
        .with_instructions([assignment.clone(), assignment])
        .sign(auth.provider.keypair.private_key());
    let response = validate_moderation_signed_transaction(
        &app,
        &multiple,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect_err("multiple moderation instructions must fail before ingress");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut wrong_chain_builder = TransactionBuilder::new(
        ChainId::from("wrong-moderation-chain"),
        auth.provider.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    wrong_chain_builder.set_ttl(Duration::from_millis(
        sorafs_node::moderation_orchestrator::MODERATION_TRANSACTION_TTL_MS_V1,
    ));
    let wrong_chain = wrong_chain_builder
        .with_instructions([AcceptSorafsModerationJurorAssignment::new(
            "case-route-1".to_owned(),
            "round-1".to_owned(),
            [0x51; 32],
        )])
        .sign(auth.provider.keypair.private_key());
    let response = validate_moderation_signed_transaction(
        &app,
        &wrong_chain,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect_err("cross-chain moderation transaction must fail before ingress");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let substituted = transaction
        .clone()
        .with_authority(auth.buyer.account.clone());
    let response = validate_moderation_signed_transaction(
        &app,
        &substituted,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect_err("authority substitution must invalidate the signed envelope");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let exact_instruction = || {
        AcceptSorafsModerationJurorAssignment::new(
            "case-route-1".to_owned(),
            "round-1".to_owned(),
            [0x51; 32],
        )
    };
    let mut wrong_ttl_builder = TransactionBuilder::new(
        app.chain_id.as_ref().clone(),
        auth.provider.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    wrong_ttl_builder.set_ttl(Duration::from_millis(
        sorafs_node::moderation_orchestrator::MODERATION_TRANSACTION_TTL_MS_V1 + 1,
    ));
    let wrong_ttl = wrong_ttl_builder
        .with_instructions([exact_instruction()])
        .sign(auth.provider.keypair.private_key());
    let response = validate_moderation_signed_transaction(
        &app,
        &wrong_ttl,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect_err("TTL variation must fail the exact signed-envelope policy");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut nonce_builder = TransactionBuilder::new(
        app.chain_id.as_ref().clone(),
        auth.provider.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    nonce_builder.set_ttl(Duration::from_millis(
        sorafs_node::moderation_orchestrator::MODERATION_TRANSACTION_TTL_MS_V1,
    ));
    nonce_builder.set_nonce(NonZeroU32::new(7).expect("non-zero nonce"));
    let nonce_transaction = nonce_builder
        .with_instructions([exact_instruction()])
        .sign(auth.provider.keypair.private_key());
    let response = validate_moderation_signed_transaction(
        &app,
        &nonce_transaction,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect_err("nonce variation must fail the exact signed-envelope policy");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let mut metadata = Metadata::default();
    metadata.insert(
        "moderation_route_hint".parse().expect("valid metadata key"),
        Json::new("assignment".to_owned()),
    );
    let mut metadata_builder = TransactionBuilder::new(
        app.chain_id.as_ref().clone(),
        auth.provider.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_metadata(metadata);
    metadata_builder.set_ttl(Duration::from_millis(
        sorafs_node::moderation_orchestrator::MODERATION_TRANSACTION_TTL_MS_V1,
    ));
    let metadata_transaction = metadata_builder
        .with_instructions([exact_instruction()])
        .sign(auth.provider.keypair.private_key());
    let response = validate_moderation_signed_transaction(
        &app,
        &metadata_transaction,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect_err("metadata variation must fail the exact signed-envelope policy");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn moderation_command_contract_rejects_appellant_juror_and_noncanonical_payload_substitution() {
    use iroha_data_model::sorafs::{
        moderation::{
            SORAFS_MODERATION_BALLOT_COMMIT_VERSION_V1,
            SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1, SoraFsModerationBallotCommitV1,
            SoraFsModerationBallotContextV1,
        },
        moderation_ledger::{MODERATION_APPEAL_INTAKE_VERSION_V1, ModerationAppealIntakeV1},
    };

    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let intake = ModerationAppealIntakeV1 {
        version: MODERATION_APPEAL_INTAKE_VERSION_V1,
        case_id: "case-authority-1".to_owned(),
        round_id: "round-1".to_owned(),
        appellant: auth.buyer.account.clone(),
        appealed_decision_digest: [0x11; 32],
        proof_token_digest: [0x12; 32],
        evidence_bundle_digest: [0x13; 32],
        appeal_deposit_lock_digest: [0x14; 32],
        appeal_finance_config_version: "finance-v1".to_owned(),
        policy_reference: "policy-v1".to_owned(),
        evidence_uri: Some("ipfs://case-authority-1".to_owned()),
        panel_size: 2,
        waitlist_size: 1,
        quorum: 1,
        exclusions: vec![auth.buyer.account.clone()],
        registration_deadline_unix_ms: 10,
        acceptance_deadline_unix_ms: 20,
        commit_deadline_unix_ms: 30,
        challenge_deadline_unix_ms: 40,
        reveal_deadline_unix_ms: 50,
        policy_digest: [0x15; 32],
    };
    let transaction = signed_moderation_transaction(
        &app,
        &auth.provider,
        SubmitSorafsModerationAppeal::new(intake).into(),
    );
    let response = validate_moderation_signed_transaction(
        &app,
        &transaction,
        ModerationCommandRouteV1::SubmitAppeal,
    )
    .expect_err("appellant and transaction authority must match exactly");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let context = SoraFsModerationBallotContextV1 {
        version: SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1,
        case_id: "case-authority-1".to_owned(),
        evidence_bundle_digest: [0x21; 32],
        appeal_finance_config_version: "finance-v1".to_owned(),
        panel_roster_hash: [0x22; 32],
        policy_reference: "policy-v1".to_owned(),
        evidence_uri: None,
    };
    let commit = SoraFsModerationBallotCommitV1 {
        version: SORAFS_MODERATION_BALLOT_COMMIT_VERSION_V1,
        context,
        round_id: "round-1".to_owned(),
        juror_id: auth.buyer.account.to_string(),
        commitment_blake2b_256: [0x23; 32],
        committed_at_unix_ms: 0,
    };
    let canonical_commit = norito::to_bytes(&commit).expect("encode canonical commit");
    let transaction = signed_moderation_transaction(
        &app,
        &auth.provider,
        SubmitSorafsModerationCommit::new(canonical_commit).into(),
    );
    let response = validate_moderation_signed_transaction(
        &app,
        &transaction,
        ModerationCommandRouteV1::SubmitCommit,
    )
    .expect_err("juror and transaction authority must match exactly");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let malformed = signed_moderation_transaction(
        &app,
        &auth.provider,
        SubmitSorafsModerationCommit::new(vec![0x01, 0x02, 0x03]).into(),
    );
    let response = validate_moderation_signed_transaction(
        &app,
        &malformed,
        ModerationCommandRouteV1::SubmitCommit,
    )
    .expect_err("noncanonical embedded moderation payload must fail before ingress");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn moderation_exact_duplicate_is_byte_identical_across_peer_validators() {
    let (app_a, _dir_a, auth) = sorafs_app_state_with_orderbook_auth();
    let (app_b, _dir_b, _auth_b) = sorafs_app_state_with_orderbook_auth();
    let transaction = signed_moderation_transaction(
        &app_a,
        &auth.provider,
        AcceptSorafsModerationJurorAssignment::new(
            "case-replay-1".to_owned(),
            "round-1".to_owned(),
            [0x61; 32],
        )
        .into(),
    );
    let replay = transaction.clone();
    assert_eq!(transaction.hash(), replay.hash());
    assert_eq!(
        norito::to_bytes(&transaction).expect("encode first exact transaction"),
        norito::to_bytes(&replay).expect("encode exact replay"),
    );
    validate_moderation_signed_transaction(
        &app_a,
        &transaction,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect("first peer accepts the exact envelope contract");
    validate_moderation_signed_transaction(
        &app_b,
        &replay,
        ModerationCommandRouteV1::AcceptAssignment,
    )
    .expect("second peer accepts the byte-identical replay contract");
}

#[test]
fn repair_command_contract_requires_one_route_exact_native_instruction() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let report: InstructionBox = SubmitSorafsRepairTask::new([0x71; 32], vec![0x01]).into();
    let multiple = signed_native_transaction(&app, &auth.provider, vec![report.clone(), report]);
    let response = validate_repair_signed_transaction(&multiple, RepairCommandRouteV1::Report)
        .expect_err("multiple repair instructions must be rejected before ingress");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let claim: InstructionBox = ApplySorafsRepairTaskAction::new(
        "REP-ROUTE-1".to_owned(),
        1,
        SorafsRepairTaskActionV1::Claim(iroha_data_model::isi::sorafs::SorafsRepairClaimV1 {
            lease_duration_ms: 60_000,
            idempotency_key: "claim-route-1".to_owned(),
        }),
    )
    .into();
    let transaction = signed_native_transaction(&app, &auth.provider, vec![claim]);
    validate_repair_signed_transaction(&transaction, RepairCommandRouteV1::Claim)
        .expect("matching claim route must pass pre-ingress contract validation");
    let response = validate_repair_signed_transaction(&transaction, RepairCommandRouteV1::Fail)
        .expect_err("claim action must not enter the fail route");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn orderbook_command_contract_rejects_more_than_one_native_instruction() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let instruction: InstructionBox = SubmitSorafsOrderbookOrder::new(Vec::new(), [0; 32]).into();
    let transaction =
        signed_native_transaction(&app, &auth.provider, vec![instruction.clone(), instruction]);

    let response = validate_orderbook_signed_transaction(
        &app,
        &transaction,
        OrderbookCommandRouteV1::SubmitOrder,
    )
    .expect_err("multiple instructions must fail before ledger admission");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn orderbook_signed_transaction_transports_full_inner_payload_ceiling_in_json() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let payload = vec![0xA5; sorafs_manifest::orderbook::ORDERBOOK_PAYLOAD_MAX_CANONICAL_BYTES_V1];
    let transaction = signed_native_transaction(
        &app,
        &auth.provider,
        vec![SubmitSorafsOrderbookOrder::new(payload, [0x33; 32]).into()],
    );

    let canonical = norito::to_bytes(&transaction).expect("encode canonical transaction");
    let json = norito::json::to_vec(&transaction).expect("encode transaction JSON");
    let wire_limit =
        sorafs_node::orderbook_transaction_forwarder::ORDERBOOK_TRANSACTION_MAX_CANONICAL_BYTES_V1;
    assert!(
        canonical.len() <= wire_limit,
        "canonical signed envelope must carry the full inner-payload ceiling"
    );
    assert!(
        json.len() <= wire_limit,
        "advertised JSON transport must carry the full inner-payload ceiling"
    );
}

#[test]
fn orderbook_command_contract_rejects_route_mismatch_before_ledger_query() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let instruction: InstructionBox = SubmitSorafsOrderbookOrder::new(Vec::new(), [0; 32]).into();
    let transaction = signed_native_transaction(&app, &auth.provider, vec![instruction]);

    let response = validate_orderbook_signed_transaction(
        &app,
        &transaction,
        OrderbookCommandRouteV1::CancelOrder,
    )
    .expect_err("route mismatch must fail before authoritative policy lookup");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn moderation_model_registry_endpoint_requires_canonical_request_auth() {
    let (app, _dir, _auth) = sorafs_app_state_with_orderbook_auth();
    let body = moderation_model_registry_body(&moderation_repro_manifest_fixture(0x12, 0x22, 0x32));

    let response = handle_post_sorafs_moderation_model_registry_repro_manifest(
        State(app),
        HeaderMap::new(),
        Method::POST,
        moderation_uri(MODERATION_ROUTE_MODEL_REGISTRY_REPRO),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn moderation_screening_endpoint_requires_canonical_request_auth() {
    let (app, _dir, _auth) = sorafs_app_state_with_orderbook_auth();
    let body = moderation_screening_result_body(
        "bafy-auth-missing",
        0x40,
        0x50,
        0x60,
        7_250,
        "quarantine",
        1_800_000_100,
    );

    let response = handle_post_sorafs_moderation_screening_result(
        State(app),
        HeaderMap::new(),
        Method::POST,
        moderation_uri(MODERATION_ROUTE_SCREENING_RESULTS),
        body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn moderation_model_registry_endpoints_admit_and_list_records() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();

    let response = post_moderation_registry_repro_manifest(
        app.clone(),
        &auth.provider,
        moderation_model_registry_body(&moderation_repro_manifest_fixture(0x12, 0x22, 0x32)),
    )
    .await;
    let value = accepted_json(response, "collect registry repro admission body").await;
    let expected_repro_manifest_id_hex = "12".repeat(16);
    assert_schema(
        &value,
        "sorafs.moderation.model_registry.repro_manifest_admission.v1",
    );
    assert_json_path_str(
        &value,
        &["record", "manifest_id_hex"],
        expected_repro_manifest_id_hex.as_str(),
    );

    let response = post_moderation_registry_repro_manifest(
        app.clone(),
        &auth.provider,
        moderation_model_registry_body(&moderation_repro_manifest_fixture(0x13, 0x23, 0x33)),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let response = post_moderation_registry_corpus_manifest(
        app.clone(),
        &auth.provider,
        moderation_model_registry_body(&adversarial_corpus_manifest_fixture()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let response = handle_get_sorafs_moderation_model_registry(
        State(app),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    if response.status() != StatusCode::OK {
        let status = response.status();
        let error_body = collect_body_bytes(
            response.into_body(),
            "collect moderation model registry snapshot error body",
        )
        .await;
        panic!(
            "moderation model registry snapshot returned {status}: {}",
            String::from_utf8_lossy(&error_body)
        );
    }
    let value = response_json(response, "collect registry snapshot body").await;
    assert_schema(&value, "sorafs.moderation.model_registry.snapshot.v1");
    assert_eq!(value.get("repro_manifest_count").json_u64(), Some(2));
    assert_value_u64(&value, "returned_repro_manifest_count", 1);
    assert_value_bool(&value, "truncated_repro_manifests", true);
    assert_eq!(value.get("corpus_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_corpus_count").json_u64(), Some(1));
    assert_eq!(value.get("truncated_corpora").json_bool(), Some(false));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    let repro = value
        .get("repro_manifests")
        .json_array()
        .expect("repro manifests array");
    assert_eq!(repro.len(), 1);
    assert_eq!(
        repro[0].get("manifest_id_hex").json_str(),
        Some(expected_repro_manifest_id_hex.as_str())
    );
    let corpora = value
        .get("adversarial_corpora")
        .json_array()
        .expect("corpora array");
    assert_eq!(corpora.len(), 1);
}

#[tokio::test]
async fn moderation_screening_endpoints_record_and_list_quarantine() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();

    let response = post_moderation_screening_result(
        app.clone(),
        &auth.provider,
        moderation_screening_result_body(
            "bafy-quarantine",
            0x41,
            0x51,
            0x61,
            7_250,
            "quarantine",
            1_800_000_100,
        ),
    )
    .await;
    let value = accepted_json(response, "collect screening quarantine body").await;
    assert_schema(
        &value,
        "sorafs.moderation.screening_result.authenticated_ingest.v1",
    );
    assert_json_path_str(&value, &["record", "verdict"], "quarantine");
    assert_json_path_str(&value, &["quarantine", "state"], "pending_review");

    let response = post_moderation_screening_result(
        app.clone(),
        &auth.provider,
        moderation_screening_result_body(
            "bafy-pass",
            0x42,
            0x52,
            0x62,
            1_250,
            "pass",
            1_800_000_101,
        ),
    )
    .await;
    let value = accepted_json(response, "collect screening pass body").await;
    assert_eq!(value.get("quarantine"), Some(&Value::Null));

    let response = handle_get_sorafs_moderation_screening_results(
        State(app.clone()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect screening snapshot body").await;
    assert_schema(&value, "sorafs.moderation.screening_results.v1");
    assert_eq!(value.get("screening_count").json_u64(), Some(2));
    assert_value_u64(&value, "authenticated_admission_count", 2);
    assert_eq!(value.get("returned_screening_count").json_u64(), Some(1));
    assert_eq!(value.get("truncated_screening").json_bool(), Some(true));
    assert_eq!(value.get("quarantine_count").json_u64(), Some(1));
    assert_eq!(value.get("returned_quarantine_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    let records = value
        .get("records")
        .json_array()
        .expect("bounded screening records");
    assert_eq!(records.len(), 1);
    let quarantines = value
        .get("quarantine_records")
        .json_array()
        .expect("bounded quarantine records");
    assert_eq!(quarantines.len(), 1);

    let response =
        handle_get_sorafs_moderation_quarantine(State(app), axum::extract::RawQuery(None)).await;
    let value = ok_json(response, "collect quarantine body").await;
    assert_schema(&value, "sorafs.moderation.quarantine.v1");
    assert_eq!(value.get("quarantine_count").json_u64(), Some(1));
    let quarantines = value
        .get("quarantine_records")
        .json_array()
        .expect("quarantine records");
    assert_eq!(quarantines.len(), 1);
    assert_eq!(
        quarantines[0].get("subject").json_str(),
        Some("bafy-quarantine")
    );
    assert_eq!(quarantines[0].get("verdict").json_str(), Some("quarantine"));
    assert_eq!(
        quarantines[0].get("state").json_str(),
        Some("pending_review")
    );
}

#[tokio::test]
async fn moderation_screening_authenticated_ingest_is_idempotent_and_replay_safe() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let request_body = moderation_screening_result_body(
        "bafy-authenticated-replay",
        0x47,
        0x57,
        0x67,
        7_250,
        "quarantine",
        1_800_000_120,
    );

    let response =
        post_moderation_screening_result(app.clone(), &auth.provider, request_body.clone()).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let first_value =
        response_json(response, "collect first authenticated screening response").await;
    let first_receipt_digest = json_path(&first_value, &["admission", "receipt_digest_hex"])
        .json_str()
        .expect("first receipt digest")
        .to_owned();

    let response =
        post_moderation_screening_result(app.clone(), &auth.provider, request_body.clone()).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let retry_value = response_json(
        response,
        "collect idempotent authenticated screening response",
    )
    .await;
    assert_json_path_str(
        &retry_value,
        &["admission", "receipt_digest_hex"],
        first_receipt_digest.as_str(),
    );

    let mut replay_request: ModerationScreeningResultRequestDto =
        norito::json::from_slice(request_body.as_ref()).expect("decode screening request");
    replay_request.idempotency_key_hex = "48".repeat(32);
    let replay_body = Bytes::from(
        norito::json::to_vec(&replay_request).expect("encode replay screening request"),
    );
    let response = post_moderation_screening_result(app, &auth.provider, replay_body).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn moderation_screening_authenticated_ingest_rejects_tampering_and_missing_authority() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let request_body = moderation_screening_result_body(
        "bafy-authenticated-tamper",
        0x49,
        0x59,
        0x69,
        7_250,
        "quarantine",
        1_800_000_121,
    );
    let mut tampered_request: ModerationScreeningResultRequestDto =
        norito::json::from_slice(request_body.as_ref()).expect("decode screening request");
    let mut authority = BASE64_STANDARD
        .decode(tampered_request.authority_b64.as_bytes())
        .expect("decode signed authority");
    let final_byte = authority
        .last_mut()
        .expect("signed screening authority is non-empty");
    *final_byte ^= 1;
    tampered_request.authority_b64 = BASE64_STANDARD.encode(authority);
    let tampered_body = Bytes::from(
        norito::json::to_vec(&tampered_request).expect("encode tampered screening request"),
    );
    let response = post_moderation_screening_result(app, &auth.provider, tampered_body).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth_without_screening_authority();
    let response = post_moderation_screening_result(
        app,
        &auth.provider,
        moderation_screening_result_body(
            "bafy-authenticated-no-authority",
            0x4A,
            0x5A,
            0x6A,
            1_250,
            "pass",
            1_800_000_122,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn moderation_quarantine_review_release_endpoints_advance_state() {
    let (app, _dir, auth) = sorafs_app_state_with_moderation_operator_auth();

    let response = post_moderation_screening_result(
        app.clone(),
        &auth.provider,
        moderation_screening_result_body(
            "bafy-review-release",
            0x43,
            0x53,
            0x63,
            7_750,
            "quarantine",
            1_800_000_200,
        ),
    )
    .await;
    let value = accepted_json(response, "collect screening body").await;
    let quarantine_id_hex = json_path(&value, &["quarantine", "quarantine_id_hex"])
        .json_str()
        .expect("quarantine id")
        .to_owned();

    let response = post_moderation_quarantine_release(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_release_body("release-authority@moderation", 1_800_000_220),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let review_body = moderation_quarantine_review_body("operator@moderation", 1_800_000_210);
    let review_uri = moderation_quarantine_action_uri(
        &quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_REVIEW_SUFFIX,
    );
    let response = handle_post_sorafs_moderation_quarantine_review(
        State(app.clone()),
        HeaderMap::new(),
        Method::POST,
        review_uri,
        Path(quarantine_id_hex.clone()),
        review_body.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let response = post_moderation_quarantine_review(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        review_body,
    )
    .await;
    let value = accepted_json(response, "collect review body").await;
    assert_schema(&value, "sorafs.moderation.quarantine.review.v1");
    assert_eq!(value.get("status").json_str(), Some("reviewed"));
    assert_json_path_str(&value, &["record", "state"], "reviewed");
    assert_json_path_str(&value, &["record", "reviewed_by"], "operator@moderation");

    let response = post_moderation_quarantine_release(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_release_body("release-authority@moderation", 1_800_000_220),
    )
    .await;
    let value = accepted_json(response, "collect release body").await;
    assert_schema(&value, "sorafs.moderation.quarantine.release.v1");
    assert_eq!(value.get("status").json_str(), Some("released"));
    assert_json_path_str(&value, &["record", "state"], "released");
    assert_json_path_str(
        &value,
        &["record", "release_authority"],
        "release-authority@moderation",
    );

    let response =
        handle_get_sorafs_moderation_quarantine(State(app), axum::extract::RawQuery(None)).await;
    let value = ok_json(response, "collect quarantine readback body").await;
    let quarantines = value
        .get("quarantine_records")
        .json_array()
        .expect("quarantine records");
    assert_eq!(quarantines.len(), 1);
    assert_eq!(quarantines[0].get("state").json_str(), Some("released"));
}

#[tokio::test]
async fn moderation_quarantine_review_release_endpoints_require_operator_role() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let payload = b"moderation quarantine role fixture";
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-review-release-role",
        payload,
        1_800_000_240,
    )
    .await;

    let response = post_moderation_quarantine_review(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_review_body("operator@moderation", 1_800_000_250),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = post_moderation_quarantine_release(
        app,
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_release_body("release-authority@moderation", 1_800_000_260),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn moderation_quarantine_appeal_handoff_requires_reviewed_record_and_builds_deposit() {
    let (app, _dir, auth) = sorafs_app_state_with_moderation_operator_auth();
    let payload = b"moderation appeal handoff fixture";
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-appeal-handoff",
        payload,
        1_800_000_270,
    )
    .await;

    let response = post_moderation_quarantine_appeal_handoff(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_appeal_handoff_body(&auth.provider.account, &auth.buyer.account),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);

    let response = post_moderation_quarantine_review(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_review_body("operator@moderation", 1_800_000_280),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let response = post_moderation_quarantine_appeal_handoff(
        app,
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_appeal_handoff_body(&auth.provider.account, &auth.buyer.account),
    )
    .await;
    if response.status() != StatusCode::OK {
        let status = response.status();
        let error_body =
            collect_body_bytes(response.into_body(), "collect appeal handoff error body").await;
        panic!(
            "moderation appeal handoff returned {status}: {}",
            String::from_utf8_lossy(&error_body)
        );
    }
    let value = response_json(response, "collect appeal handoff body").await;
    assert_json_str_fields(
        &value,
        &[
            ("schema", "sorafs.moderation.quarantine.appeal_handoff.v1"),
            ("status", "ready_for_native_intake_deposit"),
        ],
    );
    assert!(
        value
            .get("appealed_decision_digest_hex")
            .json_str()
            .is_some_and(|digest| digest.len() == 64)
    );
    assert_json_path_str(&value, &["record", "state"], "reviewed");
    let pricing_quote = value
        .get("pricing_quote")
        .json_object()
        .expect("pricing quote");
    assert_eq!(pricing_quote.get("class").json_str(), Some("content"));
    let deposit_request = value
        .get("deposit_request")
        .json_object()
        .expect("deposit request");
    assert_map_str(&deposit_request, "case_id", "quarantine-native-case");
    let payer_account = auth.provider.account.to_string();
    assert_map_str(&deposit_request, "payer_account", payer_account.as_str());
    let evidence_hashes = deposit_request
        .get("evidence_hashes_hex")
        .json_array()
        .expect("evidence hashes");
    assert_eq!(evidence_hashes.len(), 1);
    assert_eq!(
        evidence_hashes.first().json_str().map(str::to_owned),
        Some(Hash::prehashed([0xD3; Hash::LENGTH]).to_string())
    );
    let deposit_instruction = value
        .get("deposit_instruction")
        .json_object()
        .expect("deposit instruction");
    assert_map_str(
        &deposit_instruction,
        "status",
        "ready_for_durable_submission",
    );
    assert_eq!(
        deposit_instruction.get("deposit_xor").json_str(),
        pricing_quote.get("deposit_xor").json_str()
    );
    assert!(deposit_instruction.get("tx_instructions").is_none());
}

#[tokio::test]
async fn moderation_quarantine_operator_panel_requires_role_and_finalized_projection() {
    let (app_without_role, _dir, auth_without_role) = sorafs_app_state_with_orderbook_auth();
    let no_role_payload = b"moderation operator panel role fixture";
    let no_role_quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app_without_role.clone(),
        &auth_without_role.provider,
        "bafy-operator-panel-role",
        no_role_payload,
        1_800_000_305,
    )
    .await;
    let response = get_moderation_quarantine_operator_panel(
        app_without_role,
        &auth_without_role.provider,
        &no_role_quarantine_id_hex,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let (app, _dir, auth) = sorafs_app_state_with_moderation_operator_auth();
    let payload = b"moderation operator panel fixture";
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-operator-panel",
        payload,
        1_800_000_306,
    )
    .await;
    let response = post_moderation_quarantine_review(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_review_body("operator@moderation", 1_800_000_307),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let response = post_moderation_quarantine_object(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_object_body(payload, 1_800_000_308),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let response = get_moderation_quarantine_operator_panel(
        app,
        &auth.provider,
        &quarantine_id_hex,
        Some("limit=2"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}
