#[tokio::test]
async fn moderation_quarantine_object_endpoint_stores_and_reads_payload() {
    let (app, _dir, auth) = sorafs_app_state_with_moderation_operator_auth();
    let payload = b"moderation object endpoint readback fixture";
    let expected_digest_hex = hex::encode(blake3::hash(payload).as_bytes());
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-object-readback",
        payload,
        1_800_000_300,
    )
    .await;

    let private_note = "SECRET-PRIVATE-OBJECT-NOTE-DO-NOT-EMIT";
    let private_note_body = Bytes::from(
        norito::json::to_vec(&ModerationQuarantineObjectStoreRequestDto {
            payload_b64: BASE64_STANDARD.encode(payload),
            captured_at_unix: Some(1_800_000_310),
            content_type: Some("application/octet-stream".to_owned()),
            notes: Some(private_note.to_owned()),
        })
        .expect("encode forbidden plaintext-note request"),
    );
    let response = post_moderation_quarantine_object(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        private_note_body,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error_body =
        collect_body_bytes(response.into_body(), "collect plaintext-note rejection").await;
    assert!(!String::from_utf8_lossy(&error_body).contains(private_note));

    let response = post_moderation_quarantine_object(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_object_body(payload, 1_800_000_310),
    )
    .await;
    let value = accepted_json(response, "collect object store body").await;
    assert_schema(&value, "sorafs.moderation.quarantine.object.store.v1");
    assert_eq!(value.get("status").json_str(), Some("stored"));
    let record = value
        .get("record")
        .json_object()
        .expect("object store record");
    assert_json_str_fields(
        &record,
        &[
            ("quarantine_id_hex", quarantine_id_hex.as_str()),
            ("payload_digest_hex", expected_digest_hex.as_str()),
        ],
    );
    assert_map_u64(&record, "payload_len", payload.len() as u64);
    assert_map_str(&record, "content_type", "application/octet-stream");
    assert!(record.get("notes").is_none());
    assert_eq!(
        record.get("object_id_hex").json_str().map(str::len),
        Some(32)
    );
    assert_eq!(
        record.get("ciphertext_digest_hex").json_str().map(str::len),
        Some(64)
    );
    assert_eq!(
        record.get("nonce_prefix_hex").json_str().map(str::len),
        Some(16)
    );
    assert_map_u64(&record, "chunk_plaintext_bytes", 64 * 1024);
    assert_eq!(record.get("chunk_count").json_u64(), Some(1));
    assert!(
        record
            .get("envelope_path")
            .json_str()
            .is_some_and(|path| path.contains(&quarantine_id_hex))
    );

    let response =
        get_moderation_quarantine_object(app.clone(), &auth.provider, &quarantine_id_hex).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_header_name(response.headers(), CACHE_CONTROL, "private, no-store");
    let vary = header_text(response.headers(), VARY).expect("object read response should set Vary");
    assert!(vary.contains("X-Iroha-Account"));
    assert!(vary.contains("X-Iroha-Signature"));
    assert!(vary.contains("X-Iroha-Witness"));
    let value = response_json(response, "collect object read body").await;
    assert_schema(&value, "sorafs.moderation.quarantine.object.payload.v1");
    assert_eq!(value.get("status").json_str(), Some("read"));
    let payload_b64 = value.get("payload_b64").json_str().expect("payload b64");
    let decoded = BASE64_STANDARD
        .decode(payload_b64.as_bytes())
        .expect("decode payload b64");
    assert_eq!(decoded, payload);
    assert_json_path_str(
        &value,
        &["record", "payload_digest_hex"],
        expected_digest_hex.as_str(),
    );
}

#[tokio::test]
async fn moderation_quarantine_object_endpoint_requires_canonical_auth() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let payload = b"moderation object auth fixture";
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-object-auth",
        payload,
        1_800_000_320,
    )
    .await;

    let method = Method::POST;
    let uri = moderation_quarantine_action_uri(
        &quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_OBJECT_SUFFIX,
    );
    let response = handle_post_sorafs_moderation_quarantine_object(
        State(app.clone()),
        HeaderMap::new(),
        method,
        uri,
        Path(quarantine_id_hex.clone()),
        moderation_quarantine_object_body(payload, 1_800_000_321),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let method = Method::GET;
    let uri = moderation_quarantine_action_uri(
        &quarantine_id_hex,
        MODERATION_ROUTE_QUARANTINE_OBJECT_SUFFIX,
    );
    let response = handle_get_sorafs_moderation_quarantine_object(
        State(app),
        HeaderMap::new(),
        method,
        uri,
        Path(quarantine_id_hex),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn moderation_quarantine_object_endpoint_requires_operator_role() {
    let (app, _dir, auth) = sorafs_app_state_with_orderbook_auth();
    let payload = b"moderation object role fixture";
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-object-role",
        payload,
        1_800_000_330,
    )
    .await;

    let response = post_moderation_quarantine_object(
        app.clone(),
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_object_body(payload, 1_800_000_331),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = get_moderation_quarantine_object(app, &auth.provider, &quarantine_id_hex).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn moderation_quarantine_object_endpoint_rejects_digest_mismatch() {
    let (app, _dir, auth) = sorafs_app_state_with_moderation_operator_auth();
    let expected_payload = b"moderation object expected digest fixture";
    let quarantine_id_hex = seed_moderation_quarantine_for_payload(
        app.clone(),
        &auth.provider,
        "bafy-object-digest-mismatch",
        expected_payload,
        1_800_000_340,
    )
    .await;

    let response = post_moderation_quarantine_object(
        app,
        &auth.provider,
        &quarantine_id_hex,
        moderation_quarantine_object_body(
            b"moderation object mismatched payload fixture",
            1_800_000_341,
        ),
    )
    .await;
    let value = assert_json_response(
        response,
        StatusCode::CONFLICT,
        "collect object digest mismatch body",
    )
    .await;
    let message = value
        .get("error")
        .json_str()
        .expect("digest mismatch error");
    assert!(
        message.contains("digest mismatch"),
        "unexpected error message: {message}"
    );
}

#[test]
fn moderation_operator_panel_advertises_only_signed_viewer_audit_reads() {
    let routes = moderation_quarantine_operator_panel_routes_json("001122");
    let routes = routes.as_object().expect("operator routes object");

    assert_json_str_fields(
        &routes,
        &[
            ("signed_viewer_audit_receipts", EVIDENCE_ROUTE_SIGNED_AUDIT),
            ("signed_viewer_audit_status", EVIDENCE_ROUTE_SIGNED_STATUS),
        ],
    );
    assert!(!routes.contains_key("viewer_audit_reports"));
    assert!(!routes.contains_key("viewer_audit_reports_publish_due"));
}

#[tokio::test]
async fn moderation_evidence_viewer_legacy_audit_writes_are_retired_and_fail_closed() {
    let body = Bytes::from_static(b"{\"retired\":true}");

    let (unprivileged_app, _dir, unprivileged_auth) = sorafs_app_state_with_orderbook_auth();
    let response = handle_post_sorafs_moderation_viewer_audit_report(
        State(unprivileged_app.clone()),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(MODERATION_ROUTE_VIEWER_AUDIT_REPORTS),
        body.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = post_moderation_viewer_audit_report(
        unprivileged_app.clone(),
        &unprivileged_auth.provider,
        body.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = handle_post_sorafs_moderation_viewer_audit_report_publish_due(
        State(unprivileged_app.clone()),
        HeaderMap::new(),
        Method::POST,
        Uri::from_static(MODERATION_ROUTE_VIEWER_AUDIT_REPORTS_PUBLISH_DUE),
        body.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = post_moderation_viewer_audit_report_publish_due(
        unprivileged_app,
        &unprivileged_auth.provider,
        body.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let (operator_app, _dir, operator_auth) = sorafs_app_state_with_moderation_operator_auth();
    let source_entries_before = operator_app
        .sorafs_node
        .transparency_ledger_source_entry_count();

    let response = post_moderation_viewer_audit_report(
        operator_app.clone(),
        &operator_auth.provider,
        body.clone(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::GONE);
    let response_body = collect_body_bytes(
        response.into_body(),
        "collect retired audit-ingestion response",
    )
    .await;
    assert!(String::from_utf8_lossy(&response_body).contains("/v1/evidence/audit"));

    let response = post_moderation_viewer_audit_report_publish_due(
        operator_app.clone(),
        &operator_auth.provider,
        body,
    )
    .await;
    assert_eq!(response.status(), StatusCode::GONE);
    let response_body = collect_body_bytes(
        response.into_body(),
        "collect retired audit-publication response",
    )
    .await;
    assert!(String::from_utf8_lossy(&response_body).contains("/v1/evidence/audit"));

    assert_eq!(
        operator_app
            .sorafs_node
            .transparency_ledger_source_entry_count(),
        source_entries_before
    );
}

#[test]
fn orderbook_websocket_frames_wrap_finalized_typed_events() {
    let (authority, _) = gen_account_in("wonderland");
    let event = OrderbookFinalizedEventV1 {
        sequence: 42,
        block_height: 7,
        block_hash: [0xAA; 32],
        event_index: 3,
        event: SorafsOrderbookLedgerEvent {
            kind: SorafsOrderbookLedgerEventKind::ReceiptRecorded,
            order_id: Some([0x11; 32]),
            trade_id: Some([0x22; 32]),
            channel_id: Some([0x33; 32]),
            receipt_id: Some([0x44; 32]),
            provider_id: None,
            book_revision: 9,
            authority,
            occurred_at_unix_ms: 1_800_000_555_000,
        },
    };

    let frame: Value =
        norito::json::from_str(&orderbook_finalized_websocket_frame(&event)).expect("decode frame");
    assert_eq!(frame.get("event").json_str(), Some("receipt_recorded"));
    let data = frame.get("data").json_object().expect("frame data");
    assert_eq!(data.get("sequence").json_u64(), Some(42));
    assert_eq!(data.get("block_height").json_u64(), Some(7));
    assert_json_path_u64(&data, &["event", "book_revision"], 9);
}

#[test]
fn reputation_path_identifiers_are_exact_canonical_hard_cuts() {
    let canonical_snapshot = "ab".repeat(16);
    let canonical_snapshot_uri: Uri =
        format!("/v1/sorafs/reputation/snapshots/{canonical_snapshot}")
            .parse()
            .expect("canonical snapshot URI");
    assert_eq!(
        parse_reputation_snapshot_id(&canonical_snapshot_uri, &canonical_snapshot)
            .expect("canonical snapshot id"),
        [0xAB; 16]
    );

    for invalid in [
        "00".repeat(16),
        canonical_snapshot.to_ascii_uppercase(),
        format!("0x{canonical_snapshot}"),
        format!(" {canonical_snapshot}"),
        "ab".repeat(15),
    ] {
        let encoded_path = invalid.replace(' ', "%20");
        let uri: Uri = format!("/v1/sorafs/reputation/snapshots/{encoded_path}")
            .parse()
            .expect("invalid snapshot test URI remains syntactically valid");
        let response = parse_reputation_snapshot_id(&uri, &invalid)
            .expect_err("noncanonical snapshot id must fail");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    let provider_uri = Uri::from_static("/v1/sorafs/reputation/providers/provider-a:primary_1.0");
    validate_reputation_provider_id(&provider_uri, "provider-a:primary_1.0")
        .expect("canonical provider id");
    let too_long_provider = "p".repeat(257);
    let too_long_uri: Uri = format!("/v1/sorafs/reputation/providers/{too_long_provider}")
        .parse()
        .expect("oversized provider URI remains syntactically valid");
    for (uri, provider_id) in [
        (
            Uri::from_static("/v1/sorafs/reputation/providers/"),
            String::new(),
        ),
        (
            Uri::from_static("/v1/sorafs/reputation/providers/provider%20a"),
            "provider a".to_owned(),
        ),
        (
            Uri::from_static("/v1/sorafs/reputation/providers/provider%2Fa"),
            "provider/a".to_owned(),
        ),
        (
            Uri::from_static("/v1/sorafs/reputation/providers/."),
            ".".to_owned(),
        ),
        (
            Uri::from_static("/v1/sorafs/reputation/providers/.."),
            "..".to_owned(),
        ),
        (too_long_uri, too_long_provider),
    ] {
        let response = validate_reputation_provider_id(&uri, &provider_id)
            .expect_err("noncanonical provider id must fail");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[test]
fn reputation_conditional_etags_are_exact_strong_and_private() {
    let etag = format!("\"{}\"", "ab".repeat(32));
    let mut exact = HeaderMap::new();
    exact.insert(
        IF_NONE_MATCH,
        HeaderValue::from_str(&etag).expect("canonical ETag header"),
    );
    let response = authenticated_reputation_not_modified_response(&exact, &etag)
        .expect("canonical conditional header")
        .expect("matching ETag");
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_header_name(response.headers(), CACHE_CONTROL, REPUTATION_CACHE_CONTROL);
    assert_header_name(response.headers(), VARY, REPUTATION_CACHE_VARY);

    let different = format!("\"{}\"", "cd".repeat(32));
    let mut non_matching = HeaderMap::new();
    non_matching.insert(
        IF_NONE_MATCH,
        HeaderValue::from_str(&different).expect("canonical non-matching ETag"),
    );
    assert!(
        authenticated_reputation_not_modified_response(&non_matching, &etag)
            .expect("valid non-matching ETag")
            .is_none()
    );

    for invalid in [
        "*".to_owned(),
        format!("W/{etag}"),
        etag.to_ascii_uppercase(),
        format!("{etag}, {different}"),
        format!(" {etag}"),
        etag.trim_matches('"').to_owned(),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(
            IF_NONE_MATCH,
            HeaderValue::from_str(&invalid).expect("visible invalid ETag header"),
        );
        let response = authenticated_reputation_not_modified_response(&headers, &etag)
            .expect_err("ETag alias must fail");
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "ETag alias unexpectedly accepted: {invalid}"
        );
    }

    let mut duplicated = HeaderMap::new();
    duplicated.append(
        IF_NONE_MATCH,
        HeaderValue::from_str(&etag).expect("first ETag"),
    );
    duplicated.append(
        IF_NONE_MATCH,
        HeaderValue::from_str(&etag).expect("second ETag"),
    );
    let response = authenticated_reputation_not_modified_response(&duplicated, &etag)
        .expect_err("duplicate ETag headers must fail");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn reputation_terminal_failures_are_private_no_store_and_auth_varying() {
    for status in [
        StatusCode::BAD_REQUEST,
        StatusCode::UNAUTHORIZED,
        StatusCode::NOT_FOUND,
        StatusCode::METHOD_NOT_ALLOWED,
        StatusCode::UPGRADE_REQUIRED,
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        let response = finalize_reputation_route_response(json_error(status, "terminal failure"));
        assert_reputation_terminal_response(&response, status);
    }
}

#[tokio::test]
async fn reputation_route_layer_normalizes_framework_failures_to_canonical_json() {
    let _auth_guard = reputation_auth_test_guard();
    let (app, _dir) = sorafs_app_state_with_reputation_storage();
    let router = reputation_framework_test_router(app, 4);

    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(REPUTATION_LATEST_PATH_V1)
                .body(Body::empty())
                .expect("build reputation method rejection request"),
        )
        .await
        .expect("route reputation method rejection");
    let allow = response
        .headers()
        .get(header::ALLOW)
        .cloned()
        .expect("Axum method rejection Allow header");
    assert!(
        allow
            .to_str()
            .expect("visible Allow header")
            .split(',')
            .any(|method| method.trim() == "GET")
    );
    assert_reputation_json_terminal_response(
        response,
        StatusCode::METHOD_NOT_ALLOWED,
        REPUTATION_FRAMEWORK_METHOD_NOT_ALLOWED_ERROR,
    )
    .await;

    let oversized_body = Bytes::from_static(b"12345");
    let oversized_uri = Uri::from_static(REPUTATION_LATEST_PATH_V1);
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(oversized_uri.clone())
        .body(Body::from(oversized_body.clone()))
        .expect("build oversized reputation request");
    *request.headers_mut() = reputation_signed_get_headers(&oversized_uri, oversized_body.as_ref());
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("route oversized reputation request");
    assert_reputation_json_terminal_response(
        response,
        StatusCode::PAYLOAD_TOO_LARGE,
        REPUTATION_FRAMEWORK_PAYLOAD_TOO_LARGE_ERROR,
    )
    .await;

    let websocket_uri = Uri::from_static(REPUTATION_EVENTS_WEBSOCKET_PATH_V1);
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(websocket_uri.clone())
        .body(Body::empty())
        .expect("build malformed WebSocket request");
    *request.headers_mut() = reputation_signed_get_headers(&websocket_uri, &[]);
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("route malformed WebSocket request");
    assert_reputation_json_terminal_response(
        response,
        StatusCode::BAD_REQUEST,
        REPUTATION_FRAMEWORK_BAD_REQUEST_ERROR,
    )
    .await;

    let mut request = Request::builder()
        .method(Method::GET)
        .uri(websocket_uri.clone())
        .body(Body::empty())
        .expect("build non-upgradable WebSocket request");
    let mut headers = reputation_signed_get_headers(&websocket_uri, &[]);
    headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(
        header::SEC_WEBSOCKET_VERSION,
        HeaderValue::from_static("13"),
    );
    headers.insert(
        header::SEC_WEBSOCKET_KEY,
        HeaderValue::from_static("dGhlIHNhbXBsZSBub25jZQ=="),
    );
    *request.headers_mut() = headers;
    let response = router
        .oneshot(request)
        .await
        .expect("route non-upgradable WebSocket request");
    assert_reputation_json_terminal_response(
        response,
        StatusCode::UPGRADE_REQUIRED,
        REPUTATION_FRAMEWORK_UPGRADE_REQUIRED_ERROR,
    )
    .await;
}

#[tokio::test]
async fn reputation_sse_accepts_since_only_and_rejects_last_event_id_alias() {
    let _auth_guard = reputation_auth_test_guard();
    let (mut app, _dir) = sorafs_app_state_with_reputation_storage();
    attach_reputation_committed_projection(
        &mut app,
        committed_reputation_projection_fixture(reputation_snapshot_fixture()),
    );
    let stream_uri = Uri::from_static("/v1/sorafs/reputation/events/stream?since=0&limit=1");
    let raw_query = Some("since=0&limit=1".to_owned());

    let response = handle_get_sorafs_reputation_events_stream(
        State(app.clone()),
        reputation_signed_get_headers(&stream_uri, &[]),
        Method::GET,
        stream_uri.clone(),
        axum::extract::RawQuery(raw_query.clone()),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let mut aliased_headers = reputation_signed_get_headers(&stream_uri, &[]);
    aliased_headers.insert("last-event-id", HeaderValue::from_static("1"));
    let response = handle_get_sorafs_reputation_events_stream(
        State(app.clone()),
        aliased_headers,
        Method::GET,
        stream_uri.clone(),
        axum::extract::RawQuery(raw_query.clone()),
        Bytes::new(),
    )
    .await;
    assert_reputation_json_terminal_response(
        response,
        StatusCode::BAD_REQUEST,
        REPUTATION_LAST_EVENT_ID_ERROR,
    )
    .await;

    let router = reputation_framework_test_router(app, 1024);
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(stream_uri.clone())
        .body(Body::empty())
        .expect("build canonical mounted SSE request");
    *request.headers_mut() = reputation_signed_get_headers(&stream_uri, &[]);
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("route canonical mounted SSE request");
    assert_eq!(response.status(), StatusCode::OK);

    let mut request = Request::builder()
        .method(Method::GET)
        .uri(stream_uri.clone())
        .body(Body::empty())
        .expect("build aliased mounted SSE request");
    let mut headers = reputation_signed_get_headers(&stream_uri, &[]);
    headers.insert("last-event-id", HeaderValue::from_static("1"));
    *request.headers_mut() = headers;
    let response = router
        .oneshot(request)
        .await
        .expect("route aliased mounted SSE request");
    assert_reputation_json_terminal_response(
        response,
        StatusCode::BAD_REQUEST,
        REPUTATION_LAST_EVENT_ID_ERROR,
    )
    .await;
}

#[test]
fn every_reputation_handler_verifies_the_exact_canonical_request() {
    let source = include_str!("../../../api.rs");
    for handler_name in [
        "handle_get_sorafs_reputation_latest",
        "handle_get_sorafs_reputation_snapshot",
        "handle_get_sorafs_reputation_provider",
        "handle_get_sorafs_reputation_weights",
        "handle_get_sorafs_reputation_events",
        "handle_get_sorafs_reputation_events_stream",
        "handle_get_sorafs_reputation_events_ws",
    ] {
        let marker = format!("pub(crate) async fn {handler_name}");
        let start = source
            .find(&marker)
            .unwrap_or_else(|| panic!("missing reputation handler `{handler_name}`"));
        let tail = &source[start..];
        let end = tail[marker.len()..]
            .find("\npub(crate) async fn ")
            .map_or(tail.len(), |offset| marker.len() + offset);
        let handler = &tail[..end];
        assert!(
            handler.contains("require_reputation_canonical_auth("),
            "reputation handler `{handler_name}` must verify canonical request authentication"
        );
        assert!(
            handler.contains("require_empty_reputation_get_body("),
            "reputation handler `{handler_name}` must reject a non-empty GET body"
        );
        assert!(
            handler.contains("require_reputation_request_target("),
            "reputation handler `{handler_name}` must bind its exact path and raw query"
        );
        assert!(
            handler.contains("finalize_reputation_route_response("),
            "reputation handler `{handler_name}` must harden every terminal response"
        );
    }

    let mount_source = include_str!("../../../../lib.rs");
    assert_eq!(
        mount_source.matches("capacity_authenticated_get!(").count(),
        5,
        "all five finite reputation GET mounts must use the hardened authenticated macro"
    );
    assert_eq!(
        mount_source
            .matches("sorafs::api::harden_reputation_route_responses")
            .count(),
        3,
        "the finite-route macro plus both streaming mounts must harden framework rejections"
    );
}

async fn signed_reputation_latest(
    app: &SharedAppState,
    uri: Uri,
    raw_query: Option<&str>,
) -> Response {
    handle_get_sorafs_reputation_latest(
        State(app.clone()),
        reputation_signed_get_headers(&uri, &[]),
        Method::GET,
        uri,
        axum::extract::RawQuery(raw_query.map(str::to_owned)),
        Bytes::new(),
    )
    .await
}

#[tokio::test]
async fn reputation_handlers_require_exact_canonical_authentication() {
    let _auth_guard = reputation_auth_test_guard();
    let (mut app, _dir) = sorafs_app_state_with_reputation_storage();
    attach_reputation_committed_projection(
        &mut app,
        committed_reputation_projection_fixture(reputation_snapshot_fixture()),
    );

    enum LatestAttack {
        MissingAuth,
        WrongMethod,
        DifferentPath,
        TamperedQuery,
        InconsistentRawQuery,
        UnsignedBody,
        NonEmptyBody,
    }
    let latest_uri = Uri::from_static("/v1/sorafs/reputation/latest");
    let signed_uri = Uri::from_static("/v1/sorafs/reputation/latest?limit=1");
    for attack in [
        LatestAttack::MissingAuth,
        LatestAttack::WrongMethod,
        LatestAttack::DifferentPath,
        LatestAttack::TamperedQuery,
        LatestAttack::InconsistentRawQuery,
        LatestAttack::UnsignedBody,
        LatestAttack::NonEmptyBody,
    ] {
        let (headers, method, uri, raw_query, body, status, payload_free) = match attack {
            LatestAttack::MissingAuth => (
                HeaderMap::new(),
                Method::GET,
                latest_uri.clone(),
                None,
                Bytes::new(),
                StatusCode::UNAUTHORIZED,
                true,
            ),
            LatestAttack::WrongMethod => (
                reputation_signed_get_headers(&latest_uri, &[]),
                Method::POST,
                latest_uri.clone(),
                None,
                Bytes::new(),
                StatusCode::METHOD_NOT_ALLOWED,
                false,
            ),
            LatestAttack::DifferentPath => (
                reputation_signed_get_headers(&latest_uri, &[]),
                Method::GET,
                Uri::from_static("/v1/sorafs/reputation/weights"),
                None,
                Bytes::new(),
                StatusCode::UNAUTHORIZED,
                false,
            ),
            LatestAttack::TamperedQuery => (
                reputation_signed_get_headers(&signed_uri, &[]),
                Method::GET,
                Uri::from_static("/v1/sorafs/reputation/latest?limit=2"),
                Some("limit=2".to_owned()),
                Bytes::new(),
                StatusCode::UNAUTHORIZED,
                true,
            ),
            LatestAttack::InconsistentRawQuery => (
                reputation_signed_get_headers(&signed_uri, &[]),
                Method::GET,
                signed_uri.clone(),
                Some("limit=2".to_owned()),
                Bytes::new(),
                StatusCode::BAD_REQUEST,
                false,
            ),
            LatestAttack::UnsignedBody => (
                reputation_signed_get_headers(&latest_uri, &[]),
                Method::GET,
                latest_uri.clone(),
                None,
                Bytes::from_static(b"body-tamper"),
                StatusCode::UNAUTHORIZED,
                false,
            ),
            LatestAttack::NonEmptyBody => {
                let body = Bytes::from_static(b"not-empty");
                (
                    reputation_signed_get_headers(&latest_uri, body.as_ref()),
                    Method::GET,
                    latest_uri.clone(),
                    None,
                    body,
                    StatusCode::BAD_REQUEST,
                    false,
                )
            }
        };
        let response = handle_get_sorafs_reputation_latest(
            State(app.clone()),
            headers,
            method,
            uri,
            axum::extract::RawQuery(raw_query),
            body,
        )
        .await;
        assert_reputation_terminal_response(&response, status);
        if payload_free {
            let body = collect_body_bytes(response.into_body(), "collect auth failure body").await;
            assert!(
                body.is_empty(),
                "authentication failure must be payload-free"
            );
        }
    }

    let weights_uri = Uri::from_static("/v1/sorafs/reputation/weights?legacy=true");
    let response = handle_get_sorafs_reputation_weights(
        State(app.clone()),
        reputation_signed_get_headers(&weights_uri, &[]),
        Method::GET,
        weights_uri,
        axum::extract::RawQuery(Some("legacy=true".to_owned())),
        Bytes::new(),
    )
    .await;
    assert_reputation_terminal_response(&response, StatusCode::BAD_REQUEST);

    let uppercase_id = "AB".repeat(16);
    let snapshot_uri: Uri = format!("/v1/sorafs/reputation/snapshots/{uppercase_id}")
        .parse()
        .expect("uppercase snapshot URI");
    let response = handle_get_sorafs_reputation_snapshot(
        State(app.clone()),
        reputation_signed_get_headers(&snapshot_uri, &[]),
        Method::GET,
        snapshot_uri,
        Path(uppercase_id),
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    assert_reputation_terminal_response(&response, StatusCode::BAD_REQUEST);

    let provider_uri = Uri::from_static("/v1/sorafs/reputation/providers/provider%20alias");
    let response = handle_get_sorafs_reputation_provider(
        State(app.clone()),
        reputation_signed_get_headers(&provider_uri, &[]),
        Method::GET,
        provider_uri,
        Path("provider alias".to_owned()),
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    assert_reputation_terminal_response(&response, StatusCode::BAD_REQUEST);

    let stream_uri = Uri::from_static("/v1/sorafs/reputation/events/stream");
    let response = handle_get_sorafs_reputation_events_stream(
        State(app.clone()),
        HeaderMap::new(),
        Method::GET,
        stream_uri,
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    assert_reputation_terminal_response(&response, StatusCode::UNAUTHORIZED);

    let websocket_uri = Uri::from_static("/v1/sorafs/reputation/events/ws?since=0");
    assert_eq!(
        require_reputation_canonical_auth(
            &app,
            &HeaderMap::new(),
            &Method::GET,
            &websocket_uri,
            &[],
        )
        .expect_err("WebSocket handshake must require canonical auth")
        .status(),
        StatusCode::UNAUTHORIZED
    );
    require_reputation_canonical_auth(
        &app,
        &reputation_signed_get_headers(&websocket_uri, &[]),
        &Method::GET,
        &websocket_uri,
        &[],
    )
    .expect("exact signed WebSocket handshake");

    let response = handle_get_sorafs_reputation_events_ws(
        State(app),
        reputation_signed_get_headers(&websocket_uri, &[]),
        Method::GET,
        websocket_uri,
        None,
        axum::extract::RawQuery(Some("since=0".to_owned())),
        Err(axum::extract::ws::rejection::WebSocketKeyHeaderMissing::default().into()),
        Bytes::new(),
    )
    .await;
    assert_reputation_terminal_response(&response, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn reputation_streams_reject_invalid_initial_backlogs_before_establishment() {
    let _auth_guard = reputation_auth_test_guard();
    let (mut app, _dir) = sorafs_app_state_with_reputation_storage();
    let envelope = reputation_snapshot_fixture();
    let mut projection = committed_reputation_projection_fixture(envelope);
    projection.events[0].version = 0;
    attach_reputation_committed_projection(&mut app, projection.clone());

    let stream_uri = Uri::from_static(REPUTATION_EVENTS_STREAM_PATH_V1);
    let response = handle_get_sorafs_reputation_events_stream(
        State(app),
        reputation_signed_get_headers(&stream_uri, &[]),
        Method::GET,
        stream_uri,
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    assert_reputation_json_terminal_response(
        response,
        StatusCode::INTERNAL_SERVER_ERROR,
        REPUTATION_INITIAL_SSE_BACKLOG_ERROR,
    )
    .await;

    assert!(
        prepare_reputation_websocket_backlog(&projection.events, 0).is_err(),
        "the same invalid committed backlog must fail WebSocket preflight"
    );
    let source = include_str!("../../../api.rs");
    let handler_start = source
        .find("pub(crate) async fn handle_get_sorafs_reputation_events_ws")
        .expect("reputation WebSocket handler");
    let handler_end = source[handler_start..]
        .find("\npub(crate) async fn handle_get_sorafs_reputation_provider")
        .map(|offset| handler_start + offset)
        .expect("end of reputation WebSocket handler");
    let handler = &source[handler_start..handler_end];
    let preflight = handler
        .find("prepare_reputation_websocket_backlog")
        .expect("WebSocket initial-backlog preflight");
    let upgrade = handler
        .find(".on_upgrade(")
        .expect("WebSocket upgrade establishment");
    assert!(
        preflight < upgrade,
        "the entire committed backlog must be serialized before returning 101"
    );
}

#[tokio::test]
async fn reputation_routes_fail_closed_without_a_ready_committed_projection() {
    let _auth_guard = reputation_auth_test_guard();
    let (app, _dir) = sorafs_app_state_with_reputation_storage();
    let response =
        signed_reputation_latest(&app, Uri::from_static("/v1/sorafs/reputation/latest"), None)
            .await;
    assert_reputation_terminal_response(&response, StatusCode::SERVICE_UNAVAILABLE);
    let (mut app, _dir) = sorafs_app_state_with_reputation_storage();
    attach_reputation_committed_projection(
        &mut app,
        ReputationCommittedReadProjectionV1 {
            version: REPUTATION_COMMITTED_READ_PROJECTION_VERSION_V1,
            publication_policy_digest: [0x63; 32],
            latest: None,
            events: Vec::new(),
        },
    );

    let response =
        signed_reputation_latest(&app, Uri::from_static("/v1/sorafs/reputation/latest"), None)
            .await;
    assert_reputation_terminal_response(&response, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn reputation_read_routes_return_retained_projection_and_proof() {
    let _auth_guard = reputation_auth_test_guard();
    let (mut app, _dir) = sorafs_app_state_with_reputation_storage();
    let envelope = reputation_snapshot_fixture();
    let snapshot = envelope.snapshot.clone();
    let expected_proof = snapshot
        .merkle_proof("provider-a")
        .expect("provider proof fixture");

    attach_reputation_committed_projection(
        &mut app,
        committed_reputation_projection_fixture(envelope),
    );
    // The process-local node read model is deliberately empty: every
    // response below must come from the committed runtime boundary.
    assert!(
        app.sorafs_node
            .latest_signed_reputation_snapshot()
            .is_none()
    );

    let response =
        signed_reputation_latest(&app, Uri::from_static("/v1/sorafs/reputation/latest"), None)
            .await;
    assert_eq!(response.status(), StatusCode::OK);
    let latest_etag = response.headers().get(ETAG).cloned().expect("latest etag");
    assert_header_name(response.headers(), CACHE_CONTROL, REPUTATION_CACHE_CONTROL);
    let value = response_json(response, "collect latest body").await;
    assert_eq!(
        value.get("merkle_root_hex").json_str(),
        Some(hex::encode(snapshot.merkle_root).as_str())
    );
    let providers = value
        .get("providers")
        .json_array()
        .expect("providers array");
    assert_eq!(providers.len(), 2);
    assert_eq!(value.get("provider_count").json_u64(), Some(2));
    assert_eq!(value.get("returned_provider_count").json_u64(), Some(2));
    assert_value_u64(&value, "limit", DEFAULT_LIST_LIMIT as u64);
    assert_eq!(value.get("truncated_providers").json_bool(), Some(false));

    let response = signed_reputation_latest(
        &app,
        Uri::from_static("/v1/sorafs/reputation/latest?limit=1"),
        Some("limit=1"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let capped_etag = response.headers().get(ETAG).cloned().expect("capped etag");
    assert_ne!(latest_etag, capped_etag);
    let value = response_json(response, "collect capped latest body").await;
    assert_eq!(value.get("provider_count").json_u64(), Some(2));
    assert_eq!(value.get("returned_provider_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated_providers").json_bool(), Some(true));
    let providers = value
        .get("providers")
        .json_array()
        .expect("capped providers array");
    assert_eq!(providers.len(), 1);

    let conditional_uri = Uri::from_static("/v1/sorafs/reputation/latest");
    let mut conditional_headers = reputation_signed_get_headers(&conditional_uri, &[]);
    conditional_headers.insert(IF_NONE_MATCH, latest_etag.clone());
    let response = handle_get_sorafs_reputation_latest(
        State(app.clone()),
        conditional_headers,
        Method::GET,
        conditional_uri,
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers().get(ETAG), Some(&latest_etag));

    let provider_uri = Uri::from_static("/v1/sorafs/reputation/providers/provider-a");
    let response = handle_get_sorafs_reputation_provider(
        State(app.clone()),
        reputation_signed_get_headers(&provider_uri, &[]),
        Method::GET,
        provider_uri,
        Path("provider-a".to_owned()),
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    let value = ok_json(response, "collect provider body").await;
    let provider = value
        .get("provider")
        .json_object()
        .expect("provider object");
    assert_eq!(provider.get("provider_id").json_str(), Some("provider-a"));
    let proof = value.get("proof").json_object().expect("proof object");
    assert_eq!(proof.get("provider_id").json_str(), Some("provider-a"));
    assert_map_u64(&proof, "leaf_index", u64::from(expected_proof.leaf_index));
    assert_map_u64(&proof, "leaf_count", u64::from(expected_proof.leaf_count));
    let siblings = proof
        .get("siblings_hex")
        .json_array()
        .expect("siblings array");
    assert_eq!(siblings.len(), expected_proof.siblings.len());

    let reconstructed_proof = ReputationMerkleProofV1 {
        provider_id: proof
            .get("provider_id")
            .json_str()
            .expect("proof provider id")
            .to_owned(),
        leaf_index: u32::try_from(
            proof
                .get("leaf_index")
                .json_u64()
                .expect("proof leaf index"),
        )
        .expect("proof leaf index fits u32"),
        leaf_count: u32::try_from(
            proof
                .get("leaf_count")
                .json_u64()
                .expect("proof leaf count"),
        )
        .expect("proof leaf count fits u32"),
        siblings: siblings
            .iter()
            .map(|value| {
                parse_canonical_hex_fixed::<32>(
                    value.as_str().expect("proof sibling hex"),
                    "siblings_hex",
                )
                .expect("canonical proof sibling")
            })
            .collect(),
    };
    let provider_record = snapshot
        .providers
        .iter()
        .find(|provider| provider.provider_id == "provider-a")
        .expect("provider record fixture");
    reconstructed_proof
        .verify(provider_record, snapshot.merkle_root)
        .expect("JSON proof reconstructs and verifies natively");

    let snapshot_id_hex = hex::encode(snapshot.snapshot_id);
    let snapshot_uri: Uri = format!("/v1/sorafs/reputation/snapshots/{snapshot_id_hex}")
        .parse()
        .expect("snapshot URI");
    let response = handle_get_sorafs_reputation_snapshot(
        State(app.clone()),
        reputation_signed_get_headers(&snapshot_uri, &[]),
        Method::GET,
        snapshot_uri,
        Path(snapshot_id_hex),
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    let value = ok_json(response, "collect historical body").await;
    assert_eq!(
        value.get("snapshot_id_hex").json_str(),
        Some(hex::encode(snapshot.snapshot_id).as_str())
    );

    let weights_uri = Uri::from_static("/v1/sorafs/reputation/weights");
    let response = handle_get_sorafs_reputation_weights(
        State(app.clone()),
        reputation_signed_get_headers(&weights_uri, &[]),
        Method::GET,
        weights_uri,
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    let value = ok_json(response, "collect weights body").await;
    assert_value_u64(&value, "alpha_bps", u64::from(snapshot.alpha_bps));
    assert!(value.get("weights").json_object().is_some());

    let events_uri = Uri::from_static("/v1/sorafs/reputation/events?since=0&limit=1");
    let response = handle_get_sorafs_reputation_events(
        State(app.clone()),
        reputation_signed_get_headers(&events_uri, &[]),
        Method::GET,
        events_uri,
        axum::extract::RawQuery(Some("since=0&limit=1".to_owned())),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let events_etag = response.headers().get(ETAG).cloned().expect("events etag");
    let value = response_json(response, "collect events body").await;
    assert_eq!(value.get("count").json_u64(), Some(1));
    assert_eq!(value.get("next_since").json_u64(), Some(1));
    let events = value.get("events").json_array().expect("events array");
    let event = events.first().json_object().expect("event object");
    assert_eq!(event.get("sequence").json_u64(), Some(1));
    assert_eq!(
        event.get("snapshot_id_hex").json_str(),
        Some(hex::encode(snapshot.snapshot_id).as_str())
    );

    let stream_uri = Uri::from_static("/v1/sorafs/reputation/events/stream?since=0&limit=1");
    let response = handle_get_sorafs_reputation_events_stream(
        State(app.clone()),
        reputation_signed_get_headers(&stream_uri, &[]),
        Method::GET,
        stream_uri,
        axum::extract::RawQuery(Some("since=0&limit=1".to_owned())),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        header_text(response.headers(), header::CONTENT_TYPE)
            .is_some_and(|value| value.contains("text/event-stream"))
    );
    assert_header_name(
        response.headers(),
        CACHE_CONTROL,
        REPUTATION_STREAM_CACHE_CONTROL,
    );
    let mut body = response.into_body();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(1), body.frame())
        .await
        .expect("SSE frame timeout")
        .expect("SSE body frame")
        .expect("SSE data frame");
    let data = frame.into_data().expect("SSE data frame");
    let text = String::from_utf8(data.to_vec()).expect("SSE frame UTF-8");
    assert!(text.contains("event: reputation_snapshot"));
    assert!(text.contains("id: 1"));
    assert!(text.contains(hex::encode(snapshot.snapshot_id).as_str()));

    let conditional_events_uri = Uri::from_static("/v1/sorafs/reputation/events?since=0&limit=1");
    let mut conditional_headers = reputation_signed_get_headers(&conditional_events_uri, &[]);
    conditional_headers.insert(IF_NONE_MATCH, events_etag.clone());
    let response = handle_get_sorafs_reputation_events(
        State(app),
        conditional_headers,
        Method::GET,
        conditional_events_uri,
        axum::extract::RawQuery(Some("since=0&limit=1".to_owned())),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers().get(ETAG), Some(&events_etag));
}

#[tokio::test]
async fn reputation_snapshot_route_returns_exact_retained_history_and_rejects_evicted_ids() {
    let _auth_guard = reputation_auth_test_guard();
    let generated_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_secs();
    let older = reputation_snapshot_fixture_with_identity([0xA9; 16], None, generated_at_unix);
    let newer = reputation_snapshot_fixture_with_identity(
        [0xAA; 16],
        Some(older.snapshot.snapshot_id),
        generated_at_unix + 1,
    );
    let projection = committed_reputation_projection_fixture(newer.clone());
    let (mut app, _dir) = sorafs_app_state_with_reputation_storage();
    attach_reputation_committed_history(
        &mut app,
        projection.clone(),
        vec![older.snapshot.clone(), newer.snapshot.clone()],
    );

    let older_id_hex = hex::encode(older.snapshot.snapshot_id);
    let older_uri: Uri = format!("/v1/sorafs/reputation/snapshots/{older_id_hex}")
        .parse()
        .expect("older snapshot URI");
    let response = handle_get_sorafs_reputation_snapshot(
        State(app.clone()),
        reputation_signed_get_headers(&older_uri, &[]),
        Method::GET,
        older_uri.clone(),
        Path(older_id_hex.clone()),
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    let value = ok_json(response, "collect retained historical body").await;
    assert_eq!(
        value.get("snapshot_id_hex").json_str(),
        Some(hex::encode(older.snapshot.snapshot_id).as_str())
    );
    assert_ne!(
        value.get("snapshot_id_hex").json_str(),
        Some(hex::encode(newer.snapshot.snapshot_id).as_str()),
        "the snapshot-id route must not substitute the latest snapshot"
    );

    let (mut evicted_app, _evicted_dir) = sorafs_app_state_with_reputation_storage();
    attach_reputation_committed_history(&mut evicted_app, projection, vec![newer.snapshot.clone()]);
    let response = handle_get_sorafs_reputation_snapshot(
        State(evicted_app),
        reputation_signed_get_headers(&older_uri, &[]),
        Method::GET,
        older_uri,
        Path(older_id_hex),
        axum::extract::RawQuery(None),
        Bytes::new(),
    )
    .await;
    assert_reputation_terminal_response(&response, StatusCode::NOT_FOUND);
}

#[test]
fn reputation_websocket_frames_wrap_events_and_lag_payloads() {
    let snapshot = reputation_snapshot_fixture();
    let event =
        ReputationSnapshotEventV1::from_snapshot(9, &snapshot.snapshot).expect("snapshot event");

    let frame_text =
        reputation_snapshot_websocket_frame(&event).expect("serialize websocket frame");
    let frame: Value = norito::json::from_str(&frame_text).expect("decode websocket frame");
    assert_eq!(frame.get("event").json_str(), Some("reputation_snapshot"));
    let data = frame
        .get("data")
        .json_object()
        .expect("websocket frame data");
    assert_eq!(data.get("sequence").json_u64(), Some(9));
    assert_eq!(
        data.get("snapshot_id_hex").json_str(),
        Some(hex::encode(snapshot.snapshot.snapshot_id).as_str())
    );

    let lagged_text =
        reputation_lagged_websocket_frame(3).expect("serialize lagged websocket frame");
    let lagged: Value =
        norito::json::from_str(&lagged_text).expect("decode lagged websocket frame");
    assert_eq!(lagged.get("event").json_str(), Some("lagged"));
    assert_eq!(lagged.get("skipped").json_u64(), Some(3));
}

#[tokio::test]
async fn reputation_stream_serialization_fails_closed_without_fallback_frames() {
    let envelope = reputation_snapshot_fixture();
    let mut invalid_event =
        ReputationSnapshotEventV1::from_snapshot(9, &envelope.snapshot).expect("valid event");
    invalid_event.version = 0;

    assert!(
        prepare_reputation_sse_backlog(std::slice::from_ref(&invalid_event), 0).is_err(),
        "invalid initial SSE backlog must fail before response establishment"
    );
    assert!(
        prepare_reputation_websocket_backlog(std::slice::from_ref(&invalid_event), 0,).is_err(),
        "invalid initial WebSocket backlog must fail before upgrade"
    );
    let sse_error = reputation_snapshot_sse_event(&invalid_event)
        .expect_err("invalid SSE event must not produce a fallback payload");
    assert!(sse_error.contains("invalid reputation event"));
    let websocket_error = reputation_snapshot_websocket_frame(&invalid_event)
        .expect_err("invalid WebSocket event must not produce a fallback frame");
    assert!(websocket_error.contains("invalid reputation event"));

    let (mut sender, mut receiver) = futures::channel::mpsc::unbounded::<WsMessage>();
    let live_error = send_reputation_websocket_stream_item(
        &mut sender,
        ReputationCommittedStreamItem::Event(invalid_event.clone()),
    )
    .await
    .expect_err("invalid live WebSocket event must terminate");
    assert!(live_error.contains("invalid reputation event"));
    let close = receiver
        .next()
        .await
        .expect("invalid live WebSocket event must send a close frame");
    let WsMessage::Close(Some(close)) = close else {
        panic!("live WebSocket serialization failure must emit a close frame");
    };
    assert_eq!(close.code, close_code::ERROR);
    assert_eq!(
        close.reason.as_str(),
        REPUTATION_WEBSOCKET_FAILURE_CLOSE_REASON
    );

    let mut live_projection = committed_reputation_projection_fixture(envelope);
    live_projection.events = vec![invalid_event];
    let reader: Arc<dyn ReputationCommittedReadApiV1> =
        Arc::new(StaticReputationCommittedReaderV1 {
            projection: live_projection,
            retained_snapshots: Vec::new(),
        });
    let stream = reputation_event_sse_stream(Vec::new(), reader, 8);
    tokio::pin!(stream);
    let event = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .expect("live invalid SSE event must not stall");
    assert!(
        event.is_some_and(|event| event.is_err()),
        "the invalid event must surface one terminal SSE body error"
    );
    assert!(
        stream.next().await.is_none(),
        "the SSE stream must terminate immediately after serialization failure"
    );

    let source = include_str!("../../../api.rs");
    let websocket_start = source
        .find("async fn reputation_event_websocket_stream")
        .expect("reputation WebSocket stream");
    let websocket_end = source[websocket_start..]
        .find("\nfn reputation_snapshot_sse_event")
        .map(|offset| websocket_start + offset)
        .expect("end of reputation WebSocket stream");
    let websocket_stream = &source[websocket_start..websocket_end];
    assert!(
        websocket_stream.contains("reputation_websocket_failure_close_message()"),
        "live WebSocket serialization failures must explicitly close with the stable frame"
    );
    assert!(!websocket_stream.contains("unwrap_or"));

    for serializer in [
        "fn reputation_snapshot_sse_event",
        "fn reputation_snapshot_websocket_frame",
        "fn reputation_lagged_websocket_frame",
    ] {
        let start = source.find(serializer).expect("stream serializer");
        let tail = &source[start..];
        let end = tail[serializer.len()..]
            .find("\nfn ")
            .map_or(tail.len(), |offset| serializer.len() + offset);
        let body = &tail[..end];
        assert!(!body.contains("unwrap_or"));
        assert!(!body.contains("\"{}\""));
        assert!(!body.contains("\"error\""));
    }
}

#[tokio::test]
async fn reputation_live_reader_failure_terminates_sse_and_closes_websocket_1011() {
    let reader: Arc<dyn ReputationCommittedReadApiV1> =
        Arc::new(FailingReputationCommittedReaderV1);
    let stream = reputation_event_sse_stream(Vec::new(), reader, 0);
    tokio::pin!(stream);
    let event = tokio::time::timeout(Duration::from_secs(1), stream.next())
        .await
        .expect("failed committed SSE reader must not stall")
        .expect("failed committed SSE reader must emit one terminal error");
    assert_eq!(
        event
            .expect_err("failed committed SSE reader must terminate")
            .to_string(),
        REPUTATION_LIVE_READER_ERROR
    );
    assert!(
        stream.next().await.is_none(),
        "SSE must end immediately after a committed-reader failure"
    );

    let (mut sender, mut receiver) = futures::channel::mpsc::unbounded::<WsMessage>();
    let error = send_reputation_websocket_stream_item(
        &mut sender,
        ReputationCommittedStreamItem::ReaderFailed,
    )
    .await
    .expect_err("failed committed WebSocket reader must terminate");
    assert_eq!(error, REPUTATION_LIVE_READER_ERROR);
    let close = receiver
        .next()
        .await
        .expect("failed committed WebSocket reader must send a close frame");
    let WsMessage::Close(Some(close)) = close else {
        panic!("failed committed WebSocket reader must send a close frame");
    };
    assert_eq!(close.code, close_code::ERROR);
    assert_eq!(
        close.reason.as_str(),
        REPUTATION_WEBSOCKET_FAILURE_CLOSE_REASON
    );
}

#[test]
fn reputation_stream_reports_initial_retention_gap_before_first_event() {
    let envelope = reputation_snapshot_fixture();
    let retained = ReputationSnapshotEventV1::from_snapshot(1_025, &envelope.snapshot)
        .expect("retained reputation event");
    let backlog = prepare_reputation_websocket_backlog(&[retained], 0)
        .expect("prepare retained WebSocket backlog");
    assert_eq!(backlog.cursor, 1_025);
    assert_eq!(backlog.frames.len(), 2);
    let lagged: Value =
        norito::json::from_str(&backlog.frames[0]).expect("decode retained lag frame");
    assert_eq!(lagged.get("event").json_str(), Some("lagged"));
    assert_eq!(lagged.get("skipped").json_u64(), Some(1_024));
    let event: Value =
        norito::json::from_str(&backlog.frames[1]).expect("decode retained event frame");
    assert_json_path_u64(&event, &["data", "sequence"], 1_025);
}

#[test]
fn proof_stream_envelope_rejects_pdp_without_challenge_identity() {
    let value = norito::json!({
        "manifest_digest_hex": ("aa".repeat(32)),
        "provider_id_hex": ("bb".repeat(32)),
        "proof_kind": "pdp",
        "nonce_b64": (BASE64_STANDARD.encode([0x33u8; 16])),
    });
    assert_eq!(
        ProofStreamHttpRequestV1::from_json_value(&value),
        Err(
            sorafs_manifest::ProofStreamHttpRequestError::InvalidRequest(
                sorafs_manifest::ProofStreamRequestError::MissingChallengeId
            )
        )
    );
}

#[test]
fn proof_stream_envelope_rejects_noncanonical_spellings() {
    let canonical_digest = "ab".repeat(32);
    let canonical_nonce = BASE64_STANDARD.encode([0x33u8; 16]);
    let base = norito::json!({
        "manifest_digest_hex": (canonical_digest.clone()),
        "provider_id_hex": ("cd".repeat(32)),
        "proof_kind": "por",
        "sample_count": 1,
        "nonce_b64": (canonical_nonce.clone()),
        "tier": "hot",
    });
    ProofStreamHttpRequestV1::from_json_value(&base).expect("canonical proof request");

    for (field, invalid) in [
        ("manifest_digest_hex", canonical_digest.to_ascii_uppercase()),
        ("manifest_digest_hex", format!(" {canonical_digest}")),
        ("manifest_digest_hex", format!("{canonical_digest} ")),
        (
            "nonce_b64",
            canonical_nonce.trim_end_matches('=').to_string(),
        ),
        ("nonce_b64", format!(" {canonical_nonce}")),
        ("nonce_b64", format!("{canonical_nonce} ")),
        ("proof_kind", "PDP".to_string()),
        ("proof_kind", " pdp".to_string()),
        ("proof_kind", "pdp ".to_string()),
        ("tier", "HOT".to_string()),
        ("tier", " hot".to_string()),
        ("tier", "hot ".to_string()),
    ] {
        let mut object = base.as_object().expect("request object").clone();
        object.insert(field.into(), Value::from(invalid.clone()));
        assert!(
            ProofStreamHttpRequestV1::from_json_value(&Value::Object(object)).is_err(),
            "accepted noncanonical `{field}` value `{invalid}`"
        );
    }
}

#[test]
fn proof_outcome_runtime_signer_permission_is_exact_and_fails_closed() {
    let signer_key = KeyPair::try_from_seed(vec![0xA1; 32], Algorithm::Ed25519)
        .expect("derive proof-outcome runtime signer key");
    let signer_id = AccountId::new(signer_key.public_key().clone());
    let signer_account = Account::new(signer_id.clone()).build(&signer_id);
    let mut world = World::with([], [signer_account], []);
    let provider_id = ProviderId::new([0x31; 32]);

    assert!(!proof_outcome_authority_has_provider_permission(
        &world.view(),
        &signer_id,
        provider_id,
    ));

    let mut wrong_provider_permissions = Permissions::new();
    wrong_provider_permissions.insert(Permission::from(CanRecordSorafsProofOutcome {
        provider_id: ProviderId::new([0x32; 32]),
    }));
    world
        .account_permissions_mut_for_testing()
        .insert(signer_id.clone(), wrong_provider_permissions);
    assert!(!proof_outcome_authority_has_provider_permission(
        &world.view(),
        &signer_id,
        provider_id,
    ));

    let mut exact_permissions = Permissions::new();
    exact_permissions.insert(Permission::from(CanRecordSorafsProofOutcome {
        provider_id,
    }));
    world
        .account_permissions_mut_for_testing()
        .insert(signer_id.clone(), exact_permissions);
    assert!(proof_outcome_authority_has_provider_permission(
        &world.view(),
        &signer_id,
        provider_id,
    ));
}

fn finalized_pdp_outcome_fixture() -> ProofOutcomeFinalizedRecordV1 {
    ProofOutcomeFinalizedRecordV1 {
        finalized_cursor: ProofOutcomeFinalizedCursorV1 {
            height: 7,
            block_hash: [0x66; 32],
        },
        outcome: ProofOutcomeRecordV1 {
            version: PROOF_OUTCOME_RECORD_VERSION_V1,
            identity_digest: [0x11; 32],
            outcome_digest: [0x44; 32],
            provider_id: ProviderId::new([0x33; 32]),
            manifest_digest: ManifestDigest::new([0x22; 32]),
            admission_envelope_digest: [0x55; 32],
            submitted_by: test_account(),
            committed_at_unix_ms: 11_000,
            projection: ProofOutcomeProjectionV1::Pdp(PdpOutcomeProjectionV1 {
                source_sequence: 7,
                epoch_id: 9,
                status: PdpOutcomeStatusV1::DeadlineExpired,
                proof_digest: None,
                provider_attestation: None,
                sampled_segments: 1,
                sampled_hot_leaves: 1,
                sampled_bytes: 0,
                issued_at_unix: 1,
                response_deadline_unix: 10,
                decided_at_unix: 10,
            }),
        },
    }
}

#[test]
fn pdp_proof_stream_item_is_a_closed_finalized_projection() {
    let finalized = finalized_pdp_outcome_fixture();
    let context = ProofStreamVerificationContext::new(
        sorafs_manifest::ProofStreamRequestV1 {
            manifest_digest: *finalized.outcome.manifest_digest.as_bytes(),
            provider_id: *finalized.outcome.provider_id.as_bytes(),
            proof_kind: ProofStreamKind::Pdp,
            challenge_id: Some(finalized.outcome.identity_digest),
            sample_count: None,
            deadline_ms: None,
            sample_seed: None,
            expected_finalized_height: Some(finalized.finalized_cursor.height),
            expected_finalized_block_hash: Some(finalized.finalized_cursor.block_hash),
            nonce: [0x10; 16],
            orchestrator_job_id: None,
            tier: None,
        },
        None,
    )
    .expect("canonical PDP verification context");
    let value = finalized_proof_stream_item_json(&finalized, context.request_digest())
        .expect("render finalized PDP outcome");
    let object = value.as_object().expect("PDP proof item object");
    assert_eq!(
        object.len(),
        13,
        "PDP stream must carry only its request binding, terminal result, and finalized provenance"
    );
    for field in [
        "request_digest_hex",
        "challenge_id_hex",
        "manifest_digest_hex",
        "provider_id_hex",
        "outcome_identity_hex",
        "outcome_digest_hex",
        "admission_envelope_digest_hex",
        "finalized_block_height",
        "finalized_block_hash_hex",
        "committed_at_ms",
        "proof_kind",
        "result",
        "failure_reason",
    ] {
        assert!(
            object.contains_key(field),
            "missing canonical field `{field}`"
        );
    }
    for status_only in [
        "sequence",
        "epoch_id",
        "lifecycle",
        "response_deadline_unix",
        "proof_digest_hex",
        "decision",
        "rejection_reason",
    ] {
        assert!(
            !object.contains_key(status_only),
            "status-only field `{status_only}` leaked into proof stream"
        );
    }
    let item = ProofStreamItem::from_json(&value, &context)
        .expect("canonical PDP item must pass the shared closed-schema parser");
    assert_eq!(item.proof_kind(), sorafs_car::proof_stream::ProofKind::Pdp);
    assert_eq!(
        item.status(),
        sorafs_car::proof_stream::VerificationStatus::Failure
    );
    assert_eq!(item.failure_reason(), Some("deadline_expired"));
    assert_eq!(item.outcome_identity_hex(), item.challenge_id_hex());
}

#[test]
fn proof_stream_envelope_rejects_oversized_sample_count_before_handler() {
    let value = norito::json!({
        "manifest_digest_hex": ("11".repeat(32)),
        "provider_id_hex": ("22".repeat(32)),
        "proof_kind": "por",
        "sample_count": (MAX_PROOF_STREAM_SAMPLE_COUNT + 1),
        "expected_finalized_height": 1,
        "expected_finalized_block_hash_hex": ("44".repeat(32)),
        "nonce_b64": (BASE64_STANDARD.encode([0x33u8; 16])),
    });
    assert_eq!(
        ProofStreamHttpRequestV1::from_json_value(&value),
        Err(
            sorafs_manifest::ProofStreamHttpRequestError::InvalidRequest(
                sorafs_manifest::ProofStreamRequestError::SampleCountTooLarge
            )
        )
    );
}

const PROOF_OUTCOME_TEST_BLOCK_TIME_UNIX: u64 = 1_700_000_400;
const PROOF_OUTCOME_TEST_ADMISSION_DIGEST: [u8; 32] = [0x77; 32];

fn canonical_potr_receipt_fixture() -> PotrReceiptV1 {
    let bytes = include_bytes!("../../../../../../../fixtures/sorafs_manifest/potr/receipt_v1.to");
    let receipt: PotrReceiptV1 =
        norito::decode_from_bytes(bytes).expect("decode canonical signed PoTR fixture");
    receipt
        .validate()
        .expect("canonical signed PoTR fixture validates");
    assert_eq!(
        receipt
            .signed_receipt_bytes()
            .expect("re-encode signed PoTR fixture"),
        bytes
    );
    receipt
}

fn deadline_expired_pdp_archive_fixture(challenge: &PdpChallengeV1) -> PdpGovernanceArchiveV1 {
    let canonical_challenge = norito::to_bytes(challenge).expect("encode canonical PDP challenge");
    let sampled_hot_leaves = challenge
        .samples
        .iter()
        .map(|sample| sample.hot_leaf_indices.len())
        .sum::<usize>();
    let archive = PdpGovernanceArchiveV1 {
        version: PDP_GOVERNANCE_ARCHIVE_VERSION_V1,
        sequence: 1,
        challenge_id: challenge.challenge_id,
        commitment_digest: challenge.commitment_digest,
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        epoch_id: challenge.epoch_id,
        decision: PdpTerminalDecisionV1::Rejected(PdpRejectionReasonV1::DeadlineExpired),
        proof_digest: None,
        sampled_segments: u16::try_from(challenge.samples.len())
            .expect("fixture segment count fits u16"),
        sampled_hot_leaves: u16::try_from(sampled_hot_leaves)
            .expect("fixture hot-leaf count fits u16"),
        sampled_bytes: 0,
        issued_at_unix: challenge.issued_at_unix,
        response_deadline_unix: challenge.response_deadline_unix,
        decided_at_unix: challenge.response_deadline_unix,
        admission_envelope_digest: PROOF_OUTCOME_TEST_ADMISSION_DIGEST,
        canonical_challenge,
        canonical_proof: None,
    };
    archive
        .validate()
        .expect("deadline-expired PDP archive fixture validates");
    archive
}

fn app_with_finalized_proof_outcomes() -> (
    SharedAppState,
    PdpChallengeV1,
    PotrReceiptV1,
    ProofOutcomeFinalizedCursorV1,
) {
    let receipt = canonical_potr_receipt_fixture();
    let challenge: PdpChallengeV1 = norito::decode_from_bytes(include_bytes!(
        "../../../../../../../fixtures/sorafs_manifest/pdp/challenge_v1.to"
    ))
    .expect("decode canonical PDP challenge fixture");
    challenge
        .validate()
        .expect("canonical PDP challenge fixture validates");
    assert_eq!(challenge.provider_id, receipt.provider_id);
    assert_eq!(challenge.manifest_digest, receipt.manifest_digest);

    let manager_key = KeyPair::try_from_seed(vec![0x91; 32], Algorithm::Ed25519)
        .expect("derive proof-outcome manager key");
    let manager_id = AccountId::new(manager_key.public_key().clone());
    let manager_account = Account::new(manager_id.clone()).build(&manager_id);
    let mut world = World::with([], [manager_account], []);
    let provider_id = ProviderId::new(receipt.provider_id);
    let mut manager_permissions = Permissions::new();
    manager_permissions.insert(Permission::from(CanManageSorafsProofOutcomePolicy));
    manager_permissions.insert(Permission::from(CanRecordSorafsProofOutcome {
        provider_id,
    }));
    world
        .account_permissions_mut_for_testing()
        .insert(manager_id.clone(), manager_permissions);
    world
        .provider_owners_mut_for_testing()
        .insert(provider_id, manager_id.clone());

    let gateway_public_key: [u8; 32] = receipt
        .gateway_signature
        .as_ref()
        .expect("fixture gateway signature")
        .public_key
        .as_slice()
        .try_into()
        .expect("fixture gateway Ed25519 public key");
    let provider_public_key = receipt
        .provider_signature
        .as_ref()
        .expect("fixture provider signature")
        .public_key
        .clone();
    let (pdp_algorithm, pdp_public_key) = manager_key
        .public_key()
        .try_to_bytes()
        .expect("encode fixture PDP public key");
    assert_eq!(pdp_algorithm, Algorithm::Ed25519);
    let policy = ProofOutcomeSignerPolicyV1 {
        version: PROOF_OUTCOME_SIGNER_POLICY_VERSION_V1,
        provider_id,
        revision: 1,
        predecessor_digest: None,
        admission_envelope_digest: PROOF_OUTCOME_TEST_ADMISSION_DIGEST,
        pdp_public_key: pdp_public_key
            .try_into()
            .expect("fixture PDP Ed25519 public key"),
        potr_mldsa_public_key: provider_public_key,
        gateway_public_key,
        valid_from_unix: 1_699_999_900,
        valid_until_unix: PROOF_OUTCOME_TEST_BLOCK_TIME_UNIX + 100,
    };
    let pdp_archive = deadline_expired_pdp_archive_fixture(&challenge);
    let pdp_submission = SubmitSorafsProofOutcome::new(SorafsProofOutcomeSubmissionV1::Pdp(
        SorafsPdpProofOutcomeSubmissionV1 {
            archive_payload: norito::to_bytes(&pdp_archive).expect("encode canonical PDP archive"),
        },
    ));
    let potr_submission = SubmitSorafsProofOutcome::new(SorafsProofOutcomeSubmissionV1::Potr(
        SorafsPotrProofOutcomeSubmissionV1 {
            receipt_payload: receipt
                .signed_receipt_bytes()
                .expect("encode canonical signed PoTR receipt"),
            admission_envelope_digest: PROOF_OUTCOME_TEST_ADMISSION_DIGEST,
        },
    ));

    let mut app = mk_app_state_for_tests_with_world(world);
    let header = BlockHeader::new(
        NonZeroU64::new(1).expect("non-zero fixture block height"),
        None,
        None,
        None,
        PROOF_OUTCOME_TEST_BLOCK_TIME_UNIX * 1_000,
        0,
    );
    let finalized_cursor = ProofOutcomeFinalizedCursorV1 {
        height: 1,
        block_hash: *HashOf::new(&header).as_ref(),
    };
    let app_inner = Arc::get_mut(&mut app).expect("unique proof-outcome app state");
    let core_state = Arc::get_mut(&mut app_inner.state).expect("unique proof-outcome core state");
    {
        let mut block = core_state.block(header.clone());
        let mut transaction = block.transaction();
        SetSorafsProofOutcomeSignerPolicy::new(policy)
            .execute(&manager_id, &mut transaction)
            .expect("activate fixture proof-outcome signer policy");
        pdp_submission
            .execute(&manager_id, &mut transaction)
            .expect("commit fixture PDP outcome");
        potr_submission
            .execute(&manager_id, &mut transaction)
            .expect("commit fixture PoTR outcome");
        transaction.apply();
        block.commit().expect("commit fixture proof-outcome block");
    }
    core_state.push_block_hash_for_testing(HashOf::new(&header));
    (app, challenge, receipt, finalized_cursor)
}

async fn proof_stream_body(response: Response) -> (StatusCode, String) {
    let status = response.status();
    let body = BodyExt::collect(response.into_body())
        .await
        .expect("collect proof-stream response")
        .to_bytes();
    (
        status,
        String::from_utf8(body.to_vec()).expect("proof-stream response is UTF-8"),
    )
}

fn app_with_local_por_manifest(
    status: Option<PinStatus>,
    mutate_record: impl FnOnce(&mut PinManifestRecord),
) -> (
    SharedAppState,
    ManifestV1,
    [u8; 32],
    PinManifestFinalizedCursorV1,
    TempDir,
) {
    let provider_id = [0xC4; 32];
    let payload = vec![0xA7; 192 * 1024];
    let plan = CarBuildPlan::single_file(&payload).expect("canonical PoR fixture plan");
    let manifest = manifest_for_payload(0xC1, &payload);
    let (node, storage_dir) = sorafs_node_with_temp_storage();
    let mut reader = payload.as_slice();
    node.ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest canonical PoR fixture");
    seed_capacity_declaration(
        &node,
        provider_id,
        format!(
            "{}.{}@{}",
            manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
        )
        .as_str(),
    );

    let mut world = World::new();
    if let Some(status) = status {
        let digest = ManifestDigest::new(
            *manifest
                .digest()
                .expect("digest canonical PoR fixture")
                .as_bytes(),
        );
        let mut record = PinManifestRecord::new(
            digest,
            ManifestRootCid::try_from_slice(&manifest.root_cid)
                .expect("canonical PoR fixture root CID"),
            chunker_handle_for_manifest(&manifest),
            manifest.chunk_digest_sha3_256,
            manifest.por_root,
            manifest.content_length,
            registry_policy_for_manifest(&manifest),
            test_account(),
            5,
            None,
            None,
            Metadata::default(),
        );
        match status {
            PinStatus::Pending => {}
            PinStatus::Approved(epoch) => record.approve(epoch, None),
            PinStatus::Retired(epoch) => record.retire(epoch, None),
        }
        mutate_record(&mut record);
        world.pin_manifests_mut_for_testing().insert(digest, record);
    }

    let mut app = mk_app_state_for_tests_with_world(world);
    let app_inner = Arc::get_mut(&mut app).expect("unique PoR app state");
    #[cfg(feature = "telemetry")]
    {
        app_inner.telemetry = isolated_test_telemetry();
    }
    app_inner.sorafs_node = node;
    let core_state =
        Arc::get_mut(&mut app_inner.state).expect("unique PoR core state for finalization");
    let block_hash = HashOf::new(&default_block_header());
    let finalized_cursor = PinManifestFinalizedCursorV1 {
        height: 1,
        block_hash: *block_hash.as_ref(),
    };
    core_state.push_block_hash_for_testing(block_hash);
    (app, manifest, provider_id, finalized_cursor, storage_dir)
}

fn por_proof_stream_scope(
    manifest: &ManifestV1,
    provider_id: [u8; 32],
    finalized_cursor: PinManifestFinalizedCursorV1,
) -> sorafs_manifest::ProofStreamRequestV1 {
    sorafs_manifest::ProofStreamRequestV1 {
        manifest_digest: *manifest
            .digest()
            .expect("digest canonical PoR fixture")
            .as_bytes(),
        provider_id,
        proof_kind: ProofStreamKind::Por,
        challenge_id: None,
        sample_count: Some(3),
        deadline_ms: None,
        sample_seed: Some(7),
        expected_finalized_height: Some(finalized_cursor.height),
        expected_finalized_block_hash: Some(finalized_cursor.block_hash),
        nonce: [0xC2; 16],
        orchestrator_job_id: None,
        tier: Some(ProofStreamTier::Hot),
    }
}

#[tokio::test]
async fn proof_stream_por_uses_only_the_approved_finalized_manifest_root() {
    let (state, manifest, provider_id, finalized_cursor, _storage_dir) =
        app_with_local_por_manifest(Some(PinStatus::Approved(7)), |_| {});
    let scope = por_proof_stream_scope(&manifest, provider_id, finalized_cursor);
    let request =
        ProofStreamHttpRequestV1::new(scope).expect("canonical authenticated PoR request");

    let (status, body) =
        proof_stream_body(handle_post_sorafs_proof_stream(State(state), JsonOnly(request)).await)
            .await;

    assert_eq!(status, StatusCode::OK, "unexpected PoR response: {body}");
    let lines = body.lines().collect::<Vec<_>>();
    assert!(
        !lines.is_empty(),
        "PoR must return at least one verified row"
    );
    assert!(
        lines.len() <= 3,
        "PoR response must honor the request bound"
    );
    let context = ProofStreamVerificationContext::new(scope, Some(manifest.por_root))
        .expect("approved manifest root creates a closed PoR context");
    let mut sequence_verifier = ProofStreamSequenceVerifier::new(&context);
    for line in lines {
        let item = ProofStreamItem::from_ndjson(line.as_bytes(), &context)
            .expect("Torii emitted an approved-root PoR row");
        assert_eq!(item.proof_kind(), ProofStreamKind::Por);
        assert!(item.por_proof().is_some());
        sequence_verifier
            .verify_item(&item)
            .expect("Torii emitted the canonical request-bound sample order");
    }
    sequence_verifier
        .finish()
        .expect("Torii emitted the exact request-bound sample count");
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn dropping_unpolled_por_response_records_no_success_and_releases_inflight() {
    let (state, manifest, provider_id, finalized_cursor, _storage_dir) =
        app_with_local_por_manifest(Some(PinStatus::Approved(7)), |_| {});
    let telemetry = state.telemetry.clone();
    let request = ProofStreamHttpRequestV1::new(por_proof_stream_scope(
        &manifest,
        provider_id,
        finalized_cursor,
    ))
    .expect("canonical authenticated PoR request");

    let response = handle_post_sorafs_proof_stream(State(state), JsonOnly(request)).await;
    assert_eq!(response.status(), StatusCode::OK);

    let metrics = telemetry.metrics().await;
    assert_eq!(
        metrics
            .torii_sorafs_proof_stream_events_total
            .with_label_values(&["por", "success", "ok"])
            .get(),
        0,
        "constructing an unpolled response must not record delivered proofs"
    );
    assert_eq!(
        metrics
            .sorafs_gateway_proof_verifications_total
            .with_label_values(&[SORAFS_GATEWAY_PROFILE_VERSION, "success", "none"])
            .get(),
        1,
        "proof verification is recorded independently of response-body delivery"
    );
    assert_eq!(
        metrics
            .torii_sorafs_proof_stream_inflight
            .with_label_values(&["por"])
            .get(),
        1,
        "the response body owns the in-flight guard until cancellation"
    );

    drop(response);

    assert_eq!(
        metrics
            .torii_sorafs_proof_stream_events_total
            .with_label_values(&["por", "success", "ok"])
            .get(),
        0,
        "cancelling before the first body poll must not record success"
    );
    assert_eq!(
        metrics
            .torii_sorafs_proof_stream_inflight
            .with_label_values(&["por"])
            .get(),
        0,
        "cancelling the body must release the in-flight guard"
    );
}

#[tokio::test]
async fn proof_stream_por_rejects_missing_pending_retired_and_mismatched_pin_state() {
    for (label, status) in [
        ("missing", None),
        ("pending", Some(PinStatus::Pending)),
        ("retired", Some(PinStatus::Retired(8))),
    ] {
        let (state, manifest, provider_id, finalized_cursor, _storage_dir) =
            app_with_local_por_manifest(status, |_| {});
        let request = ProofStreamHttpRequestV1::new(por_proof_stream_scope(
            &manifest,
            provider_id,
            finalized_cursor,
        ))
        .expect("canonical negative PoR request");
        let (response_status, body) = proof_stream_body(
            handle_post_sorafs_proof_stream(State(state), JsonOnly(request)).await,
        )
        .await;
        assert_eq!(
            response_status,
            StatusCode::NOT_FOUND,
            "{label} pin state must fail closed: {body}"
        );
        assert!(
            !body.contains("\"proof\""),
            "{label} pin state must emit no proof rows"
        );
    }

    let (state, manifest, provider_id, finalized_cursor, _storage_dir) =
        app_with_local_por_manifest(Some(PinStatus::Approved(7)), |record| {
            record.por_root = [0xEE; 32];
        });
    let request = ProofStreamHttpRequestV1::new(por_proof_stream_scope(
        &manifest,
        provider_id,
        finalized_cursor,
    ))
    .expect("canonical mismatch PoR request");
    let (status, body) =
        proof_stream_body(handle_post_sorafs_proof_stream(State(state), JsonOnly(request)).await)
            .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        !body.contains("\"proof\""),
        "local/finalized PoR root mismatch must emit no proof rows"
    );
}

#[tokio::test]
async fn proof_stream_pdp_and_potr_return_exact_finalized_chain_outcomes_without_storage() {
    let (state, challenge, receipt, finalized_cursor) = app_with_finalized_proof_outcomes();
    assert!(
        !state.sorafs_node.is_enabled(),
        "fixture deliberately has no process-local storage runtime"
    );

    let pdp_scope = sorafs_manifest::ProofStreamRequestV1 {
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        proof_kind: ProofStreamKind::Pdp,
        challenge_id: Some(challenge.challenge_id),
        sample_count: None,
        deadline_ms: None,
        sample_seed: None,
        expected_finalized_height: Some(finalized_cursor.height),
        expected_finalized_block_hash: Some(finalized_cursor.block_hash),
        nonce: [0x12; 16],
        orchestrator_job_id: None,
        tier: None,
    };
    let pdp_request =
        ProofStreamHttpRequestV1::new(pdp_scope).expect("canonical PDP query envelope");
    let (status, body) = proof_stream_body(
        handle_post_sorafs_proof_stream(State(state.clone()), JsonOnly(pdp_request)).await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "unexpected PDP response: {body}");
    let pdp_lines = body.lines().collect::<Vec<_>>();
    assert_eq!(pdp_lines.len(), 1, "PDP lookup returns exactly one outcome");
    let pdp_context = ProofStreamVerificationContext::new(pdp_scope, None)
        .expect("canonical PDP verification context");
    let pdp = ProofStreamItem::from_ndjson(pdp_lines[0].as_bytes(), &pdp_context)
        .expect("parse finalized PDP row");
    assert_eq!(pdp.proof_kind(), sorafs_car::proof_stream::ProofKind::Pdp);
    assert_eq!(pdp.failure_reason(), Some("deadline_expired"));
    assert_eq!(pdp.finalized_block_height(), Some(finalized_cursor.height));
    assert_eq!(
        pdp.finalized_block_hash_hex(),
        Some(hex::encode(finalized_cursor.block_hash).as_str())
    );

    let request_id = receipt.request_id.expect("fixture request id");
    let potr_scope = sorafs_manifest::ProofStreamRequestV1 {
        manifest_digest: receipt.manifest_digest,
        provider_id: receipt.provider_id,
        proof_kind: ProofStreamKind::Potr,
        challenge_id: None,
        sample_count: None,
        deadline_ms: Some(receipt.deadline_ms),
        sample_seed: None,
        expected_finalized_height: Some(finalized_cursor.height),
        expected_finalized_block_hash: Some(finalized_cursor.block_hash),
        nonce: [0x13; 16],
        orchestrator_job_id: Some(request_id),
        tier: Some(receipt.tier),
    };
    let potr_request =
        ProofStreamHttpRequestV1::new(potr_scope).expect("canonical PoTR query envelope");
    let (status, body) = proof_stream_body(
        handle_post_sorafs_proof_stream(State(state), JsonOnly(potr_request)).await,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "unexpected PoTR response: {body}");
    let potr_lines = body.lines().collect::<Vec<_>>();
    assert_eq!(
        potr_lines.len(),
        1,
        "exact PoTR scope must never fan out into receipt history"
    );
    let potr_context = ProofStreamVerificationContext::new(potr_scope, None)
        .expect("canonical PoTR verification context");
    let potr = ProofStreamItem::from_ndjson(potr_lines[0].as_bytes(), &potr_context)
        .expect("parse finalized PoTR row");
    assert_eq!(potr.proof_kind(), sorafs_car::proof_stream::ProofKind::Potr);
    assert_eq!(potr.potr_receipt(), Some(&receipt));
    assert_eq!(potr.finalized_block_height(), Some(finalized_cursor.height));
}

#[tokio::test]
async fn proof_stream_potr_rejects_wrong_job_deadline_tier_and_manifest() {
    let (state, _challenge, receipt, _) = app_with_finalized_proof_outcomes();
    let canonical_request = || sorafs_manifest::ProofStreamRequestV1 {
        manifest_digest: receipt.manifest_digest,
        provider_id: receipt.provider_id,
        proof_kind: ProofStreamKind::Potr,
        challenge_id: None,
        sample_count: None,
        deadline_ms: Some(receipt.deadline_ms),
        sample_seed: None,
        expected_finalized_height: None,
        expected_finalized_block_hash: None,
        nonce: [0x14; 16],
        orchestrator_job_id: receipt.request_id,
        tier: Some(receipt.tier),
    };

    let mut wrong_job = canonical_request();
    wrong_job.orchestrator_job_id = Some([0xA1; 16]);
    let mut wrong_deadline = canonical_request();
    wrong_deadline.deadline_ms = Some(receipt.deadline_ms + 1);
    let mut wrong_tier = canonical_request();
    wrong_tier.tier = Some(ProofStreamTier::Archive);
    let mut wrong_manifest = canonical_request();
    wrong_manifest.manifest_digest = [0xA2; 32];

    for (label, request) in [
        ("job", wrong_job),
        ("deadline", wrong_deadline),
        ("tier", wrong_tier),
        ("manifest", wrong_manifest),
    ] {
        let request = ProofStreamHttpRequestV1::new(request).expect("valid negative PoTR envelope");
        let (status, body) = proof_stream_body(
            handle_post_sorafs_proof_stream(State(state.clone()), JsonOnly(request)).await,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "wrong {label} must not resolve a committed PoTR outcome: {body}"
        );
        assert!(
            !body.contains(&hex::encode(
                receipt
                    .signed_receipt_digest()
                    .expect("digest fixture receipt")
            )),
            "not-found response must not disclose committed receipt identity"
        );
    }
}

#[tokio::test]
async fn proof_stream_pdp_rejects_wrong_challenge_manifest_and_provider() {
    let (state, challenge, _receipt, _) = app_with_finalized_proof_outcomes();
    let canonical_request = || sorafs_manifest::ProofStreamRequestV1 {
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        proof_kind: ProofStreamKind::Pdp,
        challenge_id: Some(challenge.challenge_id),
        sample_count: None,
        deadline_ms: None,
        sample_seed: None,
        expected_finalized_height: None,
        expected_finalized_block_hash: None,
        nonce: [0x15; 16],
        orchestrator_job_id: None,
        tier: None,
    };

    let mut wrong_challenge = canonical_request();
    wrong_challenge.challenge_id = Some([0xB1; 32]);
    let mut wrong_manifest = canonical_request();
    wrong_manifest.manifest_digest = [0xB2; 32];
    let mut wrong_provider = canonical_request();
    wrong_provider.provider_id = [0xB3; 32];

    for (label, request) in [
        ("challenge", wrong_challenge),
        ("manifest", wrong_manifest),
        ("provider", wrong_provider),
    ] {
        let request = ProofStreamHttpRequestV1::new(request).expect("valid negative PDP envelope");
        let (status, body) = proof_stream_body(
            handle_post_sorafs_proof_stream(State(state.clone()), JsonOnly(request)).await,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "wrong {label} must not resolve a committed PDP outcome: {body}"
        );
        assert!(
            !body.contains(&hex::encode(challenge.challenge_id)),
            "not-found response must not disclose the committed challenge identity"
        );
    }
}

#[tokio::test]
async fn proof_stream_por_requires_the_local_declared_provider_before_manifest_lookup() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();
    inner.sorafs_node = node;
    let state = Arc::new(inner);
    let request_for = |provider_id| {
        ProofStreamHttpRequestV1::new(sorafs_manifest::ProofStreamRequestV1 {
            manifest_digest: [0xC1; 32],
            provider_id,
            proof_kind: ProofStreamKind::Por,
            challenge_id: None,
            sample_count: Some(1),
            deadline_ms: None,
            sample_seed: Some(7),
            expected_finalized_height: Some(1),
            expected_finalized_block_hash: Some([0x44; 32]),
            nonce: [0xC2; 16],
            orchestrator_job_id: None,
            tier: Some(ProofStreamTier::Hot),
        })
        .expect("valid PoR request")
    };

    let response =
        handle_post_sorafs_proof_stream(State(state.clone()), JsonOnly(request_for([0xC3; 32])))
            .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

    let descriptor = chunker_registry::default_descriptor();
    let chunker_handle = format!(
        "{}.{}@{}",
        descriptor.namespace, descriptor.name, descriptor.semver
    );
    seed_capacity_declaration(&state.sorafs_node, [0xC4; 32], &chunker_handle);
    let response =
        handle_post_sorafs_proof_stream(State(state), JsonOnly(request_for([0xC5; 32]))).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

fn pin_fixture_fee(
    state: &State,
    policy: &RegistryPinPolicy,
    content_length: u64,
) -> iroha_primitives::numeric::Quantity {
    state
        .view()
        .world()
        .sorafs_pricing()
        .public_pin_fee(
            policy.storage_class,
            content_length,
            policy.min_replicas,
            5,
            policy.retention_epoch,
        )
        .expect("pin fixture fee")
}

fn record_pin_fixture_fee_payment(
    state: &State,
    manifest_record: &mut PinManifestRecord,
    paid_by: AccountId,
    amount: iroha_primitives::numeric::Quantity,
) {
    manifest_record.record_pin_fee_payment(PinFeePayment {
        paid_by,
        fee_asset_id: state.gov.sorafs_pin_fee_asset_id.clone(),
        treasury_account_id: state.gov.sorafs_pin_fee_treasury_account.clone(),
        amount,
    });
}

#[tokio::test]
async fn pin_registry_metrics_summary_tracks_counts() {
    let state = make_state();
    let mut block = state.block(default_block_header());
    let mut tx = block.transaction();

    let manifest_digest = ManifestDigest::new([0x11; 32]);
    let manifest_root_cid = canonical_fixture_manifest_root_cid();
    let chunker_handle = default_chunker_handle();
    let chunk_digest = [0xAA; 32];
    let issuer = test_account();
    let policy = RegistryPinPolicy::default();
    let content_length = 1024;
    let amount = pin_fixture_fee(&state, &policy, content_length);

    let mut manifest_record = PinManifestRecord::new(
        manifest_digest.clone(),
        manifest_root_cid.clone(),
        chunker_handle.clone(),
        chunk_digest,
        [0xAB; 32],
        content_length,
        policy,
        issuer.clone(),
        5,
        None,
        None,
        Metadata::default(),
    );
    record_pin_fixture_fee_payment(&state, &mut manifest_record, issuer.clone(), amount);
    manifest_record.approve(7, None);
    tx.world_mut_for_testing()
        .pin_manifests_mut_for_testing()
        .insert(manifest_digest.clone(), manifest_record);

    let alias_binding = ManifestAliasBinding {
        namespace: "sora".into(),
        name: "docs".into(),
        proof: vec![0x01],
    };
    let alias_record = ManifestAliasRecord::new(
        alias_binding,
        manifest_digest.clone(),
        issuer.clone(),
        9,
        40,
    );
    let alias_id = alias_record.alias_id();
    tx.world_mut_for_testing()
        .manifest_aliases_mut_for_testing()
        .insert(alias_id, alias_record);

    let completed_met_id = ReplicationOrderId::new([0x21; 32]);
    tx.world_mut_for_testing()
        .replication_orders_mut_for_testing()
        .insert(
            completed_met_id,
            ReplicationOrderRecord {
                order_id: completed_met_id,
                manifest_digest: manifest_digest.clone(),
                manifest_root_cid: manifest_root_cid.clone(),
                issued_by: issuer.clone(),
                issued_epoch: 10,
                deadline_epoch: 16,
                canonical_order: encode_replication_order_bytes(
                    &completed_met_id,
                    &manifest_digest,
                    &manifest_root_cid,
                    10,
                    16,
                ),
                assignment_revision: 1,
                provider_completions: vec![
                    provider_ingest_completion([0x21; 32], issuer.clone(), 13),
                    provider_ingest_completion([0x22; 32], issuer.clone(), 13),
                ],
                status: ReplicationOrderStatus::Completed(13),
            },
        );

    let expired_missed_id = ReplicationOrderId::new([0x22; 32]);
    tx.world_mut_for_testing()
        .replication_orders_mut_for_testing()
        .insert(
            expired_missed_id,
            ReplicationOrderRecord {
                order_id: expired_missed_id,
                manifest_digest: manifest_digest.clone(),
                manifest_root_cid: manifest_root_cid.clone(),
                issued_by: issuer.clone(),
                issued_epoch: 20,
                deadline_epoch: 25,
                canonical_order: encode_replication_order_bytes(
                    &expired_missed_id,
                    &manifest_digest,
                    &manifest_root_cid,
                    20,
                    25,
                ),
                assignment_revision: 1,
                provider_completions: Vec::new(),
                status: ReplicationOrderStatus::Expired(32),
            },
        );

    let pending_id = ReplicationOrderId::new([0x23; 32]);
    tx.world_mut_for_testing()
        .replication_orders_mut_for_testing()
        .insert(
            pending_id,
            ReplicationOrderRecord {
                order_id: pending_id,
                manifest_digest: manifest_digest.clone(),
                manifest_root_cid: manifest_root_cid.clone(),
                issued_by: issuer.clone(),
                issued_epoch: 40,
                deadline_epoch: 55,
                canonical_order: encode_replication_order_bytes(
                    &pending_id,
                    &manifest_digest,
                    &manifest_root_cid,
                    40,
                    55,
                ),
                assignment_revision: 1,
                provider_completions: Vec::new(),
                status: ReplicationOrderStatus::Pending,
            },
        );

    let expired_id = ReplicationOrderId::new([0x24; 32]);
    tx.world_mut_for_testing()
        .replication_orders_mut_for_testing()
        .insert(
            expired_id,
            ReplicationOrderRecord {
                order_id: expired_id,
                manifest_digest: manifest_digest.clone(),
                manifest_root_cid: manifest_root_cid.clone(),
                issued_by: issuer,
                issued_epoch: 50,
                deadline_epoch: 60,
                canonical_order: encode_replication_order_bytes(
                    &expired_id,
                    &manifest_digest,
                    &manifest_root_cid,
                    50,
                    60,
                ),
                assignment_revision: 1,
                provider_completions: Vec::new(),
                status: ReplicationOrderStatus::Expired(62),
            },
        );

    tx.apply();
    block.commit().expect("commit block");

    let view = state.view();
    let world = view.world();
    let snapshot = collect_pin_registry(world).expect("collect pin registry snapshot");
    let summary = PinRegistryMetricsSummary::from_snapshot(&snapshot);

    assert_eq!(summary.manifests_pending, 0);
    assert_eq!(summary.manifests_approved, 1);
    assert_eq!(summary.manifests_retired, 0);
    assert_eq!(summary.alias_total, 1);
    assert_eq!(summary.orders_pending, 1);
    assert_eq!(summary.orders_completed, 1);
    assert_eq!(summary.orders_expired, 2);
    assert_eq!(summary.sla_met, 1);
    assert_eq!(summary.sla_missed, 2);

    let mut latencies = summary.completion_latencies.clone();
    latencies.sort_by(f64::total_cmp);
    assert_eq!(latencies, vec![3.0]);
    assert_eq!(summary.deadline_slack_epochs, vec![15.0]);

    #[cfg(feature = "telemetry")]
    {
        let telemetry = isolated_test_telemetry();
        record_pin_registry_metrics(&telemetry, &snapshot);
        let metrics_text = telemetry
            .telemetry()
            .expect("telemetry handle")
            .metrics()
            .await
            .try_to_string()
            .expect("serialize metrics");
        assert!(
            metrics_text.contains("torii_sorafs_registry_aliases_total 1"),
            "alias gauge missing in metrics output: {metrics_text}"
        );
        assert!(
            metrics_text.contains("torii_sorafs_replication_sla_total{outcome=\"met\"} 1"),
            "SLA met gauge missing in metrics output: {metrics_text}"
        );
        assert!(
            metrics_text.contains("torii_sorafs_replication_sla_total{outcome=\"missed\"} 2"),
            "SLA missed gauge missing in metrics output: {metrics_text}"
        );
    }
}

fn encode_replication_order_bytes_with_providers(
    order_id: &ReplicationOrderId,
    manifest_digest: &ManifestDigest,
    manifest_cid: &[u8],
    providers: Vec<[u8; 32]>,
    issued_epoch: u64,
    deadline_epoch: u64,
) -> Vec<u8> {
    let target_replicas = u16::try_from(providers.len()).expect("fixture provider count fits u16");
    let ingest_deadline_secs = u32::try_from(deadline_epoch.saturating_sub(issued_epoch))
        .expect("fixture deadline delta fits u32");
    let order = ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: *order_id.as_bytes(),
        manifest_cid: manifest_cid.to_vec(),
        manifest_digest: *manifest_digest.as_bytes(),
        chunking_profile: "sorafs.sf1@1.0.0".to_owned(),
        target_replicas,
        assignments: providers
            .into_iter()
            .map(|provider_id| ReplicationAssignmentV1 {
                provider_id,
                slice_gib: 1,
                lane: None,
            })
            .collect(),
        issued_at: issued_epoch,
        deadline_at: deadline_epoch,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs,
            min_availability_percent_milli: 99_000,
            min_por_success_percent_milli: 98_000,
        },
        metadata: Vec::new(),
    };
    norito::to_bytes(&order).expect("encode replication order")
}

fn provider_ingest_completion(
    provider_id: [u8; 32],
    completed_by: AccountId,
    completion_epoch: u64,
) -> ReplicationOrderCompletionRecord {
    ReplicationOrderCompletionRecord {
        provider_id: ProviderId::new(provider_id),
        completed_by: completed_by.clone(),
        completion_epoch,
        assignment_revision: 1,
        completion_authority: ProviderIngestCompletionAuthorityV1::new(
            completed_by,
            ProviderIngestCompletionSignerPolicyV1 {
                policy_id: [0xA1; 32],
                revision: 1,
                predecessor_digest: None,
                policy_digest: [0xA2; 32],
            },
        ),
        finalized_anchor: ProviderIngestFinalizedAnchorV1 {
            height: completion_epoch.max(1),
            block_hash: [0xA3; 32],
        },
    }
}
