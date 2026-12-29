use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
    routing::get,
};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::*;

fn with_error_contract(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(enforce_typed_error_contract))
}

async fn body_bytes(response: AxResponse) -> Bytes {
    response
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes()
}

fn decode_error(body: &[u8], accept: &str) -> ErrorEnvelope {
    if accept == "application/json" {
        norito::json::from_slice(body).expect("decode JSON error")
    } else {
        norito::decode_from_bytes(body).expect("decode Norito error")
    }
}

async fn error_envelope(response: AxResponse, accept: &str) -> ErrorEnvelope {
    decode_error(&body_bytes(response).await, accept)
}

async fn call(router: Router, path: &str, accept: &str) -> AxResponse {
    router
        .oneshot(
            Request::builder()
                .uri(path)
                .header(header::ACCEPT, accept)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response")
}

#[tokio::test]
async fn bare_error_defaults_to_canonical_norito_envelope() {
    let router =
        with_error_contract(Router::new().route("/bare", get(|| async { StatusCode::NOT_FOUND })));
    let response = router
        .oneshot(
            Request::builder()
                .uri("/bare")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE),
        Some(&HeaderValue::from_static(utils::NORITO_MIME_TYPE))
    );
    assert_eq!(
        response
            .extensions()
            .get::<utils::HttpErrorCode>()
            .map(utils::HttpErrorCode::as_str),
        Some("not_found")
    );
    assert!(
        !response.headers().contains_key("x-iroha-reject-code"),
        "a bare router-style 404 must not masquerade as an application resource miss"
    );
    let envelope = error_envelope(response, utils::NORITO_MIME_TYPE).await;
    assert_eq!(envelope.code(), "not_found");
}

#[tokio::test]
async fn app_error_reject_codes_survive_json_and_norito_negotiation() {
    let router = Router::new()
            .route(
                "/invalid-operation",
                get(|| async {
                    Error::AppQueryValidation {
                        code: "operation_id_invalid",
                        message: "Offline operation id must be non-zero.".to_owned(),
                    }
                    .into_response()
                }),
            )
            .route(
                "/forbidden-offline-auth",
                get(|| async {
                    Error::AppForbidden {
                        code: "offline_auth_header_unsupported",
                        message: "Offline commands authenticate through their signed request body; X-Iroha canonical auth headers are not accepted.".to_owned(),
                    }
                    .into_response()
                }),
            )
            .route(
                "/conflicting-operation",
                get(|| async {
                    Error::AppConflict {
                        code: "operation_id_conflict",
                        message: "Offline operation id is already bound to a different request."
                            .to_owned(),
                    }
                    .into_response()
                }),
            )
            .route(
                "/missing-operation",
                get(|| async {
                    Error::AppNotFound {
                        code: "offline_operation_not_found",
                        message: "Offline operation is unknown on this Torii node.".to_owned(),
                    }
                    .into_response()
                }),
            )
            .route(
                "/missing-asset",
                get(|| async {
                    Error::AppNotFound {
                        code: "asset_definition_not_found",
                        message: "Asset definition does not exist.".to_owned(),
                    }
                    .into_response()
                }),
            )
            .route(
                "/proxy-missing",
                get(|| async {
                    torii_proxy_error_response(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "No authoritative dataspace returned the resource.",
                    )
                }),
            )
            .fallback(handler_route_not_found)
            .layer(axum::middleware::from_fn(capture_response_format))
            .layer(axum::middleware::from_fn(enforce_typed_error_contract));

    for (accept, expected_content_type) in [
        ("application/json", "application/json; charset=utf-8"),
        (utils::NORITO_MIME_TYPE, utils::NORITO_MIME_TYPE),
    ] {
        for (path, expected_status, expected_code, expected_message) in [
            (
                "/invalid-operation",
                StatusCode::BAD_REQUEST,
                "operation_id_invalid",
                "Offline operation id must be non-zero.",
            ),
            (
                "/forbidden-offline-auth",
                StatusCode::FORBIDDEN,
                "offline_auth_header_unsupported",
                "Offline commands authenticate through their signed request body; X-Iroha canonical auth headers are not accepted.",
            ),
            (
                "/conflicting-operation",
                StatusCode::CONFLICT,
                "operation_id_conflict",
                "Offline operation id is already bound to a different request.",
            ),
            (
                "/missing-operation",
                StatusCode::NOT_FOUND,
                "offline_operation_not_found",
                "Offline operation is unknown on this Torii node.",
            ),
            (
                "/missing-asset",
                StatusCode::NOT_FOUND,
                "asset_definition_not_found",
                "Asset definition does not exist.",
            ),
            (
                "/proxy-missing",
                StatusCode::NOT_FOUND,
                "not_found",
                "No authoritative dataspace returned the resource.",
            ),
        ] {
            let response = call(router.clone(), path, accept).await;

            assert_eq!(response.status(), expected_status, "path={path}");
            assert_eq!(
                header_text(response.headers(), header::CONTENT_TYPE),
                Some(expected_content_type),
                "path={path}; accept={accept}"
            );
            assert_eq!(
                header_text(response.headers(), "x-iroha-reject-code"),
                Some(expected_code),
                "the header must carry the app error's exact code; path={path}; accept={accept}"
            );

            let envelope = error_envelope(response, accept).await;
            assert_eq!(envelope.code(), expected_code, "path={path}");
            assert_eq!(envelope.message(), expected_message, "path={path}");
        }

        let response = call(
            router.clone(),
            "/retired/v1/offline/operations/deadbeef",
            accept,
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(
            !response.headers().contains_key("x-iroha-reject-code"),
            "an unmatched route must not claim offline_operation_not_found; accept={accept}"
        );
        let envelope = error_envelope(response, accept).await;
        assert_eq!(envelope.code(), "route_not_found");
    }
}

#[tokio::test]
async fn declared_error_format_is_decoded_then_reencoded_to_negotiated_accept() {
    let router = Router::new()
        .route(
            "/declared-json",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::CONFLICT,
                    ErrorEnvelope::new("declared_json_error", "JSON source envelope"),
                    ResponseFormat::Json,
                )
            }),
        )
        .route(
            "/declared-norito",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::BAD_REQUEST,
                    ErrorEnvelope::new("declared_norito_error", "Norito source envelope"),
                    ResponseFormat::Norito,
                )
            }),
        )
        .layer(axum::middleware::from_fn(capture_response_format))
        .layer(axum::middleware::from_fn(enforce_typed_error_contract));

    for (path, accept, expected_status, expected_content_type, expected_code) in [
        (
            "/declared-json",
            "application/x-norito",
            StatusCode::CONFLICT,
            utils::NORITO_MIME_TYPE,
            "declared_json_error",
        ),
        (
            "/declared-norito",
            "application/json",
            StatusCode::BAD_REQUEST,
            "application/json; charset=utf-8",
            "declared_norito_error",
        ),
    ] {
        let response = call(router.clone(), path, accept).await;
        assert_eq!(response.status(), expected_status, "path={path}");
        assert_eq!(
            header_text(response.headers(), header::CONTENT_TYPE),
            Some(expected_content_type),
            "path={path}"
        );
        assert_eq!(
            header_text(response.headers(), header::VARY),
            Some("Accept"),
            "path={path}"
        );
        let envelope = error_envelope(response, accept).await;
        assert_eq!(envelope.code(), expected_code, "path={path}");
    }
}

#[tokio::test]
async fn failed_negotiation_uses_deterministic_json_after_declared_norito_decode() {
    let router = Router::new()
        .route(
            "/error",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::BAD_REQUEST,
                    ErrorEnvelope::new(
                        "declared_norito_error",
                        "preserved across negotiation failure",
                    ),
                    ResponseFormat::Norito,
                )
            }),
        )
        .layer(axum::middleware::from_fn(capture_response_format))
        .layer(axum::middleware::from_fn(enforce_typed_error_contract));
    let response = call(router, "/error", "image/png").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        header_text(response.headers(), header::CONTENT_TYPE),
        Some("application/json; charset=utf-8")
    );
    let envelope = error_envelope(response, "application/json").await;
    assert_eq!(envelope.code(), "declared_norito_error");
    assert_eq!(envelope.message(), "preserved across negotiation failure");
}

#[tokio::test]
async fn ad_hoc_json_error_is_replaced_without_leaking_original_body() {
    let router = with_error_contract(Router::new().route(
        "/dynamic",
        get(|| async {
            Response::builder()
                .status(StatusCode::CONFLICT)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"error":"internal secret"}"#))
                .expect("dynamic response")
        }),
    ));
    let response = call(router, "/dynamic", "application/json").await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_bytes(response).await;
    assert!(!String::from_utf8_lossy(&body).contains("internal secret"));
    let envelope = decode_error(&body, "application/json");
    assert_eq!(envelope.code(), "conflict");
}

#[tokio::test]
async fn syntactically_valid_internal_errors_are_redacted_for_every_representation() {
    const MARKER: &str = "private_internal_marker_7f40";
    let router = Router::new()
        .route(
            "/json-internal",
            get(|| async {
                let mut response = utils::respond_with_status_and_format(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ErrorEnvelope::new("private_internal_marker", MARKER).with_details(
                        ErrorDetails {
                            hint: Some(MARKER.to_owned()),
                            ..Default::default()
                        },
                    ),
                    ResponseFormat::Json,
                );
                response.headers_mut().insert(
                    HeaderName::from_static("x-iroha-reject-code"),
                    HeaderValue::from_static("PRIVATE:MARKER"),
                );
                response
            }),
        )
        .route(
            "/norito-internal",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ErrorEnvelope::new("private_internal_marker", MARKER),
                    ResponseFormat::Norito,
                )
            }),
        )
        .layer(axum::middleware::from_fn(enforce_typed_error_contract));

    for (path, accept) in [
        ("/json-internal", "application/json"),
        ("/norito-internal", utils::NORITO_MIME_TYPE),
    ] {
        let response = call(router.clone(), path, accept).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!response.headers().contains_key("x-iroha-reject-code"));
        let body = body_bytes(response).await;
        assert!(!String::from_utf8_lossy(&body).contains(MARKER));
        let envelope = decode_error(&body, accept);
        assert_eq!(envelope.code(), "internal_server_error");
        assert_eq!(envelope.message(), "Torii could not complete the request.");
        assert!(envelope.details.is_none());
    }
}

#[tokio::test]
async fn unknown_error_members_are_discarded_at_the_response_boundary() {
    let router = with_error_contract(Router::new().route(
            "/unknown-members",
            get(|| async {
                Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"code":"bad_request","message":"invalid","secret":"top-level","details":{"secret":"nested"}}"#,
                    ))
                    .expect("dynamic response")
            }),
        ));
    let response = call(router, "/unknown-members", "application/json").await;

    let body = body_bytes(response).await;
    assert!(!String::from_utf8_lossy(&body).contains("secret"));
    let envelope = decode_error(&body, "application/json");
    assert_eq!(envelope.code(), "bad_request");
    assert!(envelope.details.is_none());
}

#[tokio::test]
async fn invalid_public_error_code_moves_to_typed_reject_details() {
    let router = with_error_contract(Router::new().route(
        "/invalid-code",
        get(|| async {
            utils::respond_with_status_and_format(
                StatusCode::BAD_REQUEST,
                ErrorEnvelope::new("PRTRY:BAD", "rejected"),
                ResponseFormat::Json,
            )
        }),
    ));
    let response = call(router, "/invalid-code", "application/json").await;
    let envelope = error_envelope(response, "application/json").await;
    assert_eq!(envelope.code(), "bad_request");
    assert_eq!(
        envelope.details.and_then(|details| details.reject_code),
        Some("PRTRY:BAD".to_owned())
    );
}

#[test]
fn fee_error_detail_sanitizer_enforces_public_codes_and_canonical_values() {
    let mut details = FeeErrorDetails {
        code: FeeRejectionCode::VaultInsufficient.as_str().to_owned(),
        retryable: true,
        program_id: Some("not-a-program".to_owned()),
        program_revision: Some(0),
        asset_definition_id: Some("not-an-asset".to_owned()),
        required: Some("01".to_owned()),
        available: Some("4".to_owned()),
        rule_id: Some("not a name".to_owned()),
        observation_height: Some(42),
        remediation: Some("fund the program vault".to_owned()),
    };

    assert!(sanitize_fee_error_details(&mut details));
    assert!(details.program_id.is_none());
    assert!(details.program_revision.is_none());
    assert!(details.asset_definition_id.is_none());
    assert!(details.required.is_none());
    assert_eq!(details.available.as_deref(), Some("4"));
    assert!(details.rule_id.is_none());
    assert_eq!(details.observation_height, Some(42));

    details.code = "private/reason".to_owned();
    assert!(!sanitize_fee_error_details(&mut details));
}

#[tokio::test]
async fn error_boundary_discards_unbounded_or_unsafe_detail_text() {
    let oversized = "x".repeat(utils::MAX_ERROR_DETAIL_CHARACTERS + 1);
    let unsafe_code = format!("private\n{oversized}");
    let router = with_error_contract(Router::new().route(
        "/unsafe-details",
        get(move || {
            let unsafe_code = unsafe_code.clone();
            let oversized = oversized.clone();
            async move {
                utils::respond_with_status_and_format(
                    StatusCode::BAD_REQUEST,
                    ErrorEnvelope::new(
                        unsafe_code,
                        "m".repeat(utils::MAX_ERROR_MESSAGE_CHARACTERS + 1),
                    )
                    .with_details(ErrorDetails {
                        layer: Some("private\nlayer".to_owned()),
                        reject_code: Some("secret/code".to_owned()),
                        queue: Some(QueueErrorSnapshot {
                            state: "secret-state".to_owned(),
                            queued: 1,
                            capacity: 1,
                            saturated: true,
                        }),
                        endpoint: Some("/v1/private?token=secret".to_owned()),
                        field: Some(oversized),
                        expected: Some("secret\0expected".to_owned()),
                        actual: Some(" secret".to_owned()),
                        profile: Some("secret\nprofile".to_owned()),
                        tx_hash: Some("secret\u{85}hash".to_owned()),
                        last_status: Some("secret\rstatus".to_owned()),
                        hint: Some("secret\thint".to_owned()),
                        axt: Some(AxtErrorDetails {
                            code: Some("secret/code".to_owned()),
                            reason: Some("secret\nreason".to_owned()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ResponseFormat::Json,
                )
            }
        }),
    ));
    let response = call(router, "/unsafe-details", "application/json").await;
    let body = body_bytes(response).await;
    assert!(!String::from_utf8_lossy(&body).contains("secret"));
    let envelope = decode_error(&body, "application/json");
    assert_eq!(envelope.code(), "bad_request");
    assert_eq!(envelope.message(), "The request is invalid.");
    assert!(envelope.details.is_none());
}

#[tokio::test]
async fn invalid_public_error_messages_are_replaced_for_json_and_norito() {
    let router = Router::new()
        .route(
            "/empty-json-message",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::BAD_REQUEST,
                    ErrorEnvelope::new("invalid_request", ""),
                    ResponseFormat::Json,
                )
            }),
        )
        .route(
            "/control-norito-message",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::BAD_REQUEST,
                    ErrorEnvelope::new("invalid_request", "line\nbreak"),
                    ResponseFormat::Norito,
                )
            }),
        )
        .layer(axum::middleware::from_fn(enforce_typed_error_contract));

    for (path, accept) in [
        ("/empty-json-message", "application/json"),
        ("/control-norito-message", utils::NORITO_MIME_TYPE),
    ] {
        let response = call(router.clone(), path, accept).await;
        let body = body_bytes(response).await;
        let envelope = decode_error(&body, accept);
        assert_eq!(envelope.code(), "invalid_request");
        assert_eq!(envelope.message(), "The request is invalid.");
        assert!(utils::is_valid_error_message(envelope.message()));
    }
}

#[tokio::test]
async fn retryable_errors_receive_matching_header_and_details() {
    for status in [
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        let router = with_error_contract(Router::new().route(
            "/retry",
            get(move || async move {
                utils::respond_with_status_and_format(
                    status,
                    ErrorEnvelope::new("capacity_exhausted", "retry later"),
                    ResponseFormat::Json,
                )
            }),
        ));
        let response = call(router, "/retry", "application/json").await;
        assert_eq!(
            response.headers().get(header::RETRY_AFTER),
            Some(&HeaderValue::from_static("1"))
        );
        let envelope = error_envelope(response, "application/json").await;
        assert_eq!(
            envelope
                .details
                .and_then(|details| details.retry_after_seconds),
            Some(1)
        );
    }
}

#[tokio::test]
async fn unauthorized_error_receives_challenge_header() {
    let router = with_error_contract(
        Router::new().route("/auth", get(|| async { StatusCode::UNAUTHORIZED })),
    );
    let response = call(router, "/auth", "application/json").await;
    assert!(response.headers().contains_key(header::WWW_AUTHENTICATE));
    let envelope = error_envelope(response, "application/json").await;
    assert_eq!(envelope.code(), "unauthorized");
}

#[tokio::test]
async fn head_error_advertises_typed_length_without_emitting_a_body() {
    let router =
        with_error_contract(Router::new().route("/head", get(|| async { StatusCode::NOT_FOUND })));
    let response = router
        .oneshot(
            Request::builder()
                .method(axum::http::Method::HEAD)
                .uri("/head")
                .header(header::ACCEPT, "application/json")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        header_text(response.headers(), header::CONTENT_LENGTH)
            .and_then(|value| value.parse::<usize>().ok())
            .is_some_and(|length| length > 0)
    );
    assert!(body_bytes(response).await.is_empty());
}

#[tokio::test]
async fn oversized_and_malformed_typed_errors_fail_closed() {
    let oversized = vec![b'x'; MAX_TYPED_ERROR_BODY_BYTES + 1];
    let router = with_error_contract(
        Router::new()
            .route(
                "/oversized",
                get(move || {
                    let oversized = oversized.clone();
                    async move {
                        Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(oversized))
                            .expect("oversized response")
                    }
                }),
            )
            .route(
                "/malformed",
                get(|| async {
                    Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .header(header::CONTENT_TYPE, utils::NORITO_MIME_TYPE)
                        .body(Body::from(vec![0xff, 0x00, 0x7f]))
                        .expect("malformed response")
                }),
            ),
    );

    for (path, status, code) in [
        (
            "/oversized",
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_server_error",
        ),
        ("/malformed", StatusCode::BAD_REQUEST, "bad_request"),
    ] {
        let response = call(router.clone(), path, "application/json").await;
        assert_eq!(response.status(), status);
        let envelope = error_envelope(response, "application/json").await;
        assert_eq!(envelope.code(), code);
    }
}

fn reviewed_sse_error_response() -> Response {
    let mut response = Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header("x-iroha-stream-error", "stream_resume_unsupported")
        .body(Body::from("reviewed resume rejection"))
        .expect("native response");
    response
        .extensions_mut()
        .insert(ReviewedProtocolNativeError::StreamResumeUnsupported);
    response
}

#[tokio::test]
async fn unmarked_protocol_error_cannot_bypass_typed_boundary() {
    let router = with_error_contract(Router::new().route(
        "/native",
        get(|| async {
            Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from("upstream protocol secret"))
                .expect("native response")
        }),
    ));
    let mut request = Request::builder()
        .uri("/native")
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(MatchedRouteMetadata::from_descriptor(
            route_catalog::sorafs::CID_ROOT,
        ));
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = body_bytes(response).await;
    assert!(!String::from_utf8_lossy(&body).contains("secret"));
    let envelope = decode_error(&body, "application/json");
    assert_eq!(envelope.code(), "bad_gateway");
}

#[tokio::test]
async fn exact_reviewed_sse_error_is_preserved_and_accept_checked() {
    let router = with_error_contract(
        Router::new().route("/native", get(|| async { reviewed_sse_error_response() })),
    );
    let request = |accept: &'static str| {
        let mut request = Request::builder()
            .uri("/native")
            .header(header::ACCEPT, accept)
            .body(Body::empty())
            .expect("request");
        request
            .extensions_mut()
            .insert(MatchedRouteMetadata::from_descriptor(
                route_catalog::streaming::EVENTS_SSE,
            ));
        request
    };

    let response = router
        .clone()
        .oneshot(request("text/event-stream"))
        .await
        .expect("reviewed response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response
            .extensions()
            .get::<utils::HttpErrorCode>()
            .map(utils::HttpErrorCode::as_str),
        Some("stream_resume_unsupported")
    );
    assert!(
        response
            .extensions()
            .get::<ReviewedProtocolNativeError>()
            .is_none()
    );
    assert_eq!(
        body_bytes(response).await.as_ref(),
        b"reviewed resume rejection"
    );

    let response = router
        .oneshot(request("image/png"))
        .await
        .expect("native negotiation rejection");
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert!(response.headers().get("x-iroha-stream-error").is_none());
    let body = body_bytes(response).await;
    assert!(!String::from_utf8_lossy(&body).contains("reviewed resume rejection"));
    let envelope = decode_error(&body, "application/json");
    assert_eq!(envelope.code(), "response_not_acceptable");
}

#[tokio::test]
async fn reviewed_marker_is_route_bound() {
    let router = with_error_contract(
        Router::new().route("/native", get(|| async { reviewed_sse_error_response() })),
    );
    let mut request = Request::builder()
        .uri("/native")
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(MatchedRouteMetadata::from_descriptor(
            route_catalog::sorafs::CID_ROOT,
        ));
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(response.headers().get("x-iroha-stream-error").is_none());
    let body = body_bytes(response).await;
    assert!(!String::from_utf8_lossy(&body).contains("reviewed resume rejection"));
    let envelope = decode_error(&body, "application/json");
    assert_eq!(envelope.code(), "bad_request");
}
