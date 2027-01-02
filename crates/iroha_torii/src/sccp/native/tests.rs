//! Selector, refusal, representation and original response-custody controls.

use super::*;
use std::{sync::atomic::AtomicBool, time::Duration};

#[test]
fn selectors_are_canonical_non_genesis_and_keep_record_latest_distinct() {
    assert_eq!(proof_at(None).unwrap(), SccpNativeProofAt::Record);
    assert_eq!(proof_at(Some("record")).unwrap(), SccpNativeProofAt::Record);
    assert_eq!(proof_at(Some("latest")).unwrap(), SccpNativeProofAt::Latest);
    assert_eq!(finality_at("latest").unwrap(), None);
    for value in ["2", "18446744073709551615"] {
        let height = NonZeroU64::new(value.parse().unwrap()).unwrap();
        assert_eq!(
            proof_at(Some(value)).unwrap(),
            SccpNativeProofAt::Height(height)
        );
        assert_eq!(finality_at(value).unwrap(), Some(height));
    }
    for invalid in [
        "",
        "0",
        "1",
        "02",
        "+2",
        " 2",
        "2 ",
        "LATEST",
        "18446744073709551616",
    ] {
        assert!(proof_at(Some(invalid)).is_err(), "{invalid}");
        assert!(finality_at(invalid).is_err(), "{invalid}");
    }
    assert!(finality_at("record").is_err());
    assert_eq!(decimal("0").unwrap(), 0, "record nonces may be zero");
}

#[test]
fn rotation_cursor_is_required_and_count_has_no_unbounded_default() {
    assert!(rotations(&RotationsQuery::default()).is_err());
    let mut query = RotationsQuery {
        after_generation: Some("4".into()),
        limit: None,
    };
    assert!(matches!(
        rotations(&query).unwrap(),
        Selection::Rotations {
            after: 4,
            limit: 16
        }
    ));
    for limit in ["0", "17", "+1", "01", "18446744073709551616"] {
        query.limit = Some(limit.into());
        assert!(rotations(&query).is_err());
    }
    query.limit = Some("1".into());
    for after in ["0", "01", "+1", "-1"] {
        query.after_generation = Some(after.into());
        assert!(rotations(&query).is_err());
    }
    query.after_generation = Some(u64::MAX.to_string());
    assert!(matches!(
        rotations(&query).unwrap(),
        Selection::Rotations {
            after: u64::MAX,
            limit: 1
        }
    ));
}

#[test]
fn explicit_proof_height_is_the_only_cacheable_proof_selector() {
    let height = NonZeroU64::new(2).unwrap();
    for at in [
        SccpNativeProofAt::Record,
        SccpNativeProofAt::Latest,
        SccpNativeProofAt::Height(height),
    ] {
        let message = Selection::Message { id: [1; 32], at };
        let control = Selection::Control {
            network: SccpNetworkV1::TonMainnet,
            revision: 1,
            nonce: 0,
            at,
        };
        assert_eq!(message.route(), sccp::MESSAGE_PROOF);
        assert_eq!(control.route(), sccp::CONTROL_PROOF);
        assert_eq!(
            message.immutable(),
            matches!(at, SccpNativeProofAt::Height(_))
        );
        assert_eq!(control.immutable(), message.immutable());
    }
    assert!(Selection::Finality(Some(height)).immutable());
    assert!(!Selection::Finality(None).immutable());
    assert_eq!(Selection::Finality(None).route(), sccp::FINALITY);
    assert!(
        !Selection::Rotations {
            after: 1,
            limit: 16
        }
        .immutable()
    );
    assert_eq!(
        Selection::Rotations {
            after: 1,
            limit: 16
        }
        .route(),
        sccp::COMMITTEE_ROTATIONS
    );
}

#[tokio::test]
async fn missing_unavailable_bad_request_and_stop_are_different_responses() {
    let cases = [
        (
            SccpNativeReadError::Request("selector"),
            StatusCode::BAD_REQUEST,
            "sccp_invalid_query",
        ),
        (
            SccpNativeReadError::NotFound("record"),
            StatusCode::NOT_FOUND,
            "sccp_not_found",
        ),
        (
            SccpNativeReadError::Pruned("committee generation"),
            StatusCode::GONE,
            "sccp_pruned",
        ),
        (
            SccpNativeReadError::Unavailable("source"),
            StatusCode::SERVICE_UNAVAILABLE,
            "sccp_unavailable",
        ),
        (
            SccpNativeReadError::Invalid("original binding"),
            StatusCode::SERVICE_UNAVAILABLE,
            "sccp_unavailable",
        ),
        (
            SccpNativeReadError::Inactive,
            StatusCode::SERVICE_UNAVAILABLE,
            "sccp_unavailable",
        ),
        (
            SccpNativeReadError::UnsupportedScope,
            StatusCode::SERVICE_UNAVAILABLE,
            "route_unavailable",
        ),
        (
            SccpNativeReadError::PhysicalAllocation,
            StatusCode::SERVICE_UNAVAILABLE,
            "sccp_capacity",
        ),
        (
            SccpNativeReadError::History(iroha_core::state::CommittedOutcomeReadError::Execution(
                iroha_core::execution_attempt::ExecutionAttemptError::Deferred(
                    iroha_allocation::AllocationBudget::new(0)
                        .try_reserve_bytes(1)
                        .unwrap_err()
                        .into(),
                ),
            )),
            StatusCode::SERVICE_UNAVAILABLE,
            "sccp_capacity",
        ),
        (
            SccpNativeReadError::History(iroha_core::state::CommittedOutcomeReadError::Execution(
                iroha_core::execution_attempt::ExecutionAttemptError::Rejected(
                    iroha_data_model::query::error::QueryExecutionFail::Conversion(
                        "original successor source differs".into(),
                    ),
                ),
            )),
            StatusCode::SERVICE_UNAVAILABLE,
            "sccp_unavailable",
        ),
        (
            SccpNativeReadError::Deadline,
            StatusCode::REQUEST_TIMEOUT,
            "request_timeout",
        ),
        (
            SccpNativeReadError::Cancelled,
            StatusCode::REQUEST_TIMEOUT,
            "request_timeout",
        ),
    ];
    for (error, status, code) in cases {
        let response = source_error(&(error));
        assert_eq!(response.status(), status);
        if code != "sccp_pruned" {
            assert_ne!(
                response.status(),
                StatusCode::GONE,
                "absence is not pruning evidence"
            );
        }
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let json: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(
            json.get("code").and_then(norito::json::Value::as_str),
            Some(code)
        );
    }
}

#[test]
fn original_cancellation_and_deadline_refuse_without_starting_work() {
    let stop = AtomicBool::new(false);
    let future = SccpNativeReadControl {
        deadline: Instant::now() + Duration::from_secs(30),
        stop: &stop,
    };
    assert!(stopped(future, ResponseFormat::Json).is_none());
    stop.store(true, Ordering::Release);
    assert_eq!(
        stopped(future, ResponseFormat::Json)
            .unwrap()
            .response
            .status(),
        StatusCode::REQUEST_TIMEOUT
    );
    stop.store(false, Ordering::Release);
    let expired = SccpNativeReadControl {
        deadline: Instant::now(),
        stop: &stop,
    };
    assert_eq!(
        stopped(expired, ResponseFormat::Norito)
            .unwrap()
            .response
            .status(),
        StatusCode::REQUEST_TIMEOUT
    );
}

#[tokio::test]
async fn negotiated_exact_bytes_etag_and_last_byte_charge_stay_together() {
    let owner = HistoryProducerOwner::for_test();
    let baseline = owner.cold_frames().reserved_bytes();
    let mut etags = Vec::new();
    for format in [ResponseFormat::Json, ResponseFormat::Norito] {
        let prepared =
            encode_value(&42_u64, &owner, format, 4096, true, &HeaderMap::new()).unwrap();
        assert_eq!(prepared.response.status(), StatusCode::OK);
        let tag = prepared.response.headers()[header::ETAG].clone();
        let bytes = axum::body::to_bytes(prepared.response.into_body(), 4096)
            .await
            .unwrap();
        assert_eq!(bytes.len(), prepared.bytes);
        assert_eq!(owner.cold_frames().reserved_bytes(), baseline + bytes.len());
        match format {
            ResponseFormat::Json => assert_eq!(bytes.as_ref(), b"42"),
            ResponseFormat::Norito => {
                assert_eq!(norito::decode_from_bytes::<u64>(&bytes).unwrap(), 42)
            }
        }
        let retained = bytes.slice(..1);
        drop(bytes);
        assert!(
            owner.cold_frames().reserved_bytes() > baseline,
            "extracted slice still owns the exact backing"
        );
        drop(retained);
        assert_eq!(owner.cold_frames().reserved_bytes(), baseline);
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, tag.clone());
        let unchanged = encode_value(&42_u64, &owner, format, 4096, true, &headers).unwrap();
        assert_eq!(unchanged.response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(unchanged.bytes, 0);
        assert_eq!(unchanged.response.headers()[header::ETAG], tag);
        assert_eq!(owner.cold_frames().reserved_bytes(), baseline);
        etags.push(tag);
    }
    assert_ne!(
        etags[0], etags[1],
        "validator hashes the selected representation"
    );
    assert!(
        encode_value(
            &42_u64,
            &owner,
            ResponseFormat::Json,
            1,
            false,
            &HeaderMap::new()
        )
        .is_err()
    );
    assert_eq!(owner.cold_frames().reserved_bytes(), baseline);
    let mutable = encode_value(
        &42_u64,
        &owner,
        ResponseFormat::Json,
        2,
        false,
        &HeaderMap::new(),
    )
    .unwrap();
    assert_eq!(
        mutable.response.headers()[header::CACHE_CONTROL],
        "no-store"
    );
    assert!(!mutable.response.headers().contains_key(header::ETAG));
}

#[tokio::test]
async fn native_handlers_reject_bad_selectors_before_source_or_worker_admission() {
    let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
        iroha_core::state::World::new(),
        false,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let remote = "127.0.0.1:1234".parse().unwrap();
    let token = handler_token(
        State(app.clone()),
        Path("not-an-asset-id".into()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    let finality = handler_finality(
        State(app.clone()),
        Path("1".into()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    let message = handler_message_proof(
        State(app.clone()),
        Path("not-an-id".into()),
        NoritoStringQuery(ProofQuery::default()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    let control = handler_control_proof(
        State(app.clone()),
        Path(("ton-mainnet".into(), "4294967296".into(), "0".into())),
        NoritoStringQuery(ProofQuery::default()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    let rotations = handler_rotations(
        State(app),
        NoritoStringQuery(RotationsQuery::default()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    for response in [token, finality, message, control, rotations] {
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn native_serving_preserves_original_deadline_and_refuses_absent_authority() {
    let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
        iroha_core::state::World::new(),
        false,
    );
    let remote = "127.0.0.1:1234".parse().unwrap();
    let expired = serve(
        app.clone(),
        Selection::Finality(None),
        Instant::now(),
        HeaderMap::new(),
        remote,
    )
    .await
    .unwrap();
    assert_eq!(expired.status(), StatusCode::REQUEST_TIMEOUT);
    let response = serve(
        app,
        Selection::Finality(None),
        Instant::now() + Duration::from_secs(30),
        HeaderMap::new(),
        remote,
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let json: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(
        json.get("code").and_then(norito::json::Value::as_str),
        Some("sccp_unavailable")
    );
}

#[test]
fn committee_selectors_include_genesis_but_never_cache_mutable_liability() {
    for value in ["1", "2", "18446744073709551615"] {
        assert_eq!(generation_number(value).unwrap().get().to_string(), value);
    }
    for value in [
        "",
        "0",
        "01",
        "+1",
        "-1",
        " 1",
        "1 ",
        "current",
        "18446744073709551616",
    ] {
        assert!(generation_number(value).is_err(), "{value}");
    }
    assert_eq!(Selection::Committee(None).route(), sccp::CURRENT_COMMITTEE);
    assert_eq!(
        Selection::Committee(NonZeroU64::new(1)).route(),
        sccp::COMMITTEE
    );
    assert!(!Selection::Committee(None).immutable());
    assert!(!Selection::Committee(NonZeroU64::new(1)).immutable());
}

#[test]
fn hold_selectors_are_bounded_exact_pairs_and_mutable() {
    assert_eq!(hold_query(&ForgeryHoldQuery::default()).unwrap().limit, 64);
    for query in [
        ForgeryHoldQuery {
            limit: Some("65".into()),
            ..Default::default()
        },
        ForgeryHoldQuery {
            limit: Some("00".into()),
            ..Default::default()
        },
        ForgeryHoldQuery {
            revision: Some("1".into()),
            ..Default::default()
        },
        ForgeryHoldQuery {
            after_network: Some("ethereum-mainnet".into()),
            ..Default::default()
        },
        ForgeryHoldQuery {
            after_revision: Some("1".into()),
            ..Default::default()
        },
    ] {
        assert!(hold_query(&query).is_err());
    }
    let query = hold_query(&ForgeryHoldQuery {
        network: Some("ethereum-mainnet".into()),
        revision: Some("2".into()),
        after_network: Some("ethereum-mainnet".into()),
        after_revision: Some("1".into()),
        limit: Some("1".into()),
    })
    .unwrap();
    assert_eq!(query.revision, Some(2));
    assert_eq!(query.after.unwrap().revision, 1);
    assert_eq!(Selection::ForgeryHold(query).route(), sccp::FORGERY_HOLD);
    assert!(!Selection::ForgeryHold(query).immutable());
}

async fn assert_missing_root_http_refusal(path: &str) {
    use tower::ServiceExt as _;
    let app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let permits = app.query_heavy_inflight.available_permits();
    let router = axum::Router::new()
        .route(
            sccp::FORGERY_HOLD.path(),
            axum::routing::get(handler_forgery_hold),
        )
        .route(
            sccp::FAST_PAUSE.path(),
            axum::routing::get(handler_fast_pause),
        )
        .route(
            sccp::EVIDENCE_ANCHOR.path(),
            axum::routing::get(handler_evidence_anchor),
        )
        // The production listener owns the no-store contract for pre-genesis
        // authentication refusal, before any handler or native worker runs.
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            crate::enforce_api_token,
        ))
        .with_state(app.clone());
    let response = router
        .oneshot(
            axum::http::Request::builder()
                .uri(path)
                .header(header::ACCEPT, "application/json")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert_eq!(app.query_heavy_inflight.available_permits(), permits);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let json: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert_eq!(
        json.get("code").and_then(norito::json::Value::as_str),
        Some("native_root_scope_unavailable")
    );
}

#[tokio::test]
async fn hold_handler_preserves_original_source_and_request_deadline() {
    let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
        iroha_core::state::World::new(),
        false,
    );
    let remote = "127.0.0.1:1234".parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let invalid = handler_forgery_hold(
        State(app.clone()),
        NoritoStringQuery(ForgeryHoldQuery {
            limit: Some("65".into()),
            ..Default::default()
        }),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let expired = handler_forgery_hold(
        State(app.clone()),
        NoritoStringQuery(ForgeryHoldQuery::default()),
        Extension(RouteExecutionDeadline(Instant::now())),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    assert_eq!(expired.status(), StatusCode::REQUEST_TIMEOUT);
    let available = handler_forgery_hold(
        State(app),
        NoritoStringQuery(ForgeryHoldQuery::default()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    assert_eq!(
        available.status(),
        StatusCode::OK,
        "signed native genesis supplies the original empty hold set"
    );
    assert_missing_root_http_refusal(sccp::FORGERY_HOLD.path()).await;
}

#[tokio::test]
async fn pause_and_anchor_handlers_reject_unknown_queries_and_preserve_source_refusal() {
    let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
        iroha_core::state::World::new(),
        false,
    );
    let remote = "127.0.0.1:1234".parse().unwrap();
    for (query, expired, expected) in [
        (Some("unknown=1"), false, StatusCode::BAD_REQUEST),
        (None, true, StatusCode::REQUEST_TIMEOUT),
        (None, false, StatusCode::OK),
    ] {
        let deadline = if expired {
            Instant::now()
        } else {
            Instant::now() + Duration::from_secs(30)
        };
        // Each response retains its original pool lease until its body drops.
        // Exercise these independent handler contracts sequentially so the pause
        // response cannot occupy the separately required anchor scan admission.
        for anchor in [false, true] {
            let response = if anchor {
                handler_evidence_anchor(
                    State(app.clone()),
                    Path("1".into()),
                    RawQuery(query.map(str::to_owned)),
                    Extension(RouteExecutionDeadline(deadline)),
                    HeaderMap::new(),
                    ConnectInfo(remote),
                )
                .await
                .unwrap()
            } else {
                handler_fast_pause(
                    State(app.clone()),
                    RawQuery(query.map(str::to_owned)),
                    Extension(RouteExecutionDeadline(deadline)),
                    HeaderMap::new(),
                    ConnectInfo(remote),
                )
                .await
                .unwrap()
            };
            assert_eq!(response.status(), expected);
        }
    }
    // A real native root can serve empty original state; a pristine fixture cannot.
    assert_missing_root_http_refusal(sccp::FAST_PAUSE.path()).await;
    assert_missing_root_http_refusal(&sccp::EVIDENCE_ANCHOR.path().replace("{height}", "1")).await;
    for invalid in ["0", "01", "+1", "latest", "18446744073709551616"] {
        let response = handler_evidence_anchor(
            State(app.clone()),
            Path(invalid.into()),
            RawQuery(None),
            Extension(RouteExecutionDeadline(
                Instant::now() + Duration::from_secs(30),
            )),
            HeaderMap::new(),
            ConnectInfo(remote),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{invalid}");
    }
    for (selection, route) in [
        (Selection::FastPause, sccp::FAST_PAUSE),
        (
            Selection::Anchor(NonZeroU64::new(1).unwrap()),
            sccp::EVIDENCE_ANCHOR,
        ),
    ] {
        assert_eq!(selection.route(), route);
        assert!(!selection.immutable());
    }
}

#[tokio::test]
async fn committee_handlers_preserve_query_source_deadline_and_no_store_contract() {
    let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
        iroha_core::state::World::new(),
        false,
    );
    let remote = "127.0.0.1:1234".parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let invalid = handler_committee(
        State(app.clone()),
        Path("0".into()),
        Extension(RouteExecutionDeadline(deadline)),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let expired = handler_current_committee(
        State(app.clone()),
        Extension(RouteExecutionDeadline(Instant::now())),
        HeaderMap::new(),
        ConnectInfo(remote),
    )
    .await
    .unwrap();
    assert_eq!(expired.status(), StatusCode::REQUEST_TIMEOUT);
    for response in [
        handler_current_committee(
            State(app.clone()),
            Extension(RouteExecutionDeadline(deadline)),
            HeaderMap::new(),
            ConnectInfo(remote),
        )
        .await
        .unwrap(),
        handler_committee(
            State(app),
            Path("1".into()),
            Extension(RouteExecutionDeadline(deadline)),
            HeaderMap::new(),
            ConnectInfo(remote),
        )
        .await
        .unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let json: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(
            json.get("code").and_then(norito::json::Value::as_str),
            Some("sccp_unavailable")
        );
    }
    let owner = HistoryProducerOwner::for_test();
    for selection in [
        Selection::Committee(None),
        Selection::Committee(NonZeroU64::new(1)),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        let response = encode_value(
            &42_u64,
            &owner,
            ResponseFormat::Json,
            4096,
            selection.immutable(),
            &headers,
        )
        .unwrap();
        assert_eq!(
            response.response.status(),
            StatusCode::OK,
            "liability is reevaluated, not a cached 304"
        );
        assert_eq!(
            response.response.headers()[header::CACHE_CONTROL],
            "no-store"
        );
        assert!(!response.response.headers().contains_key(header::ETAG));
    }
}

/// Exercise the same textual query extractor used by the mounted native handlers.
async fn extract_native_query<T>(uri: &str) -> Result<T, StatusCode>
where
    T: norito::json::JsonDeserializeOwned + Send,
{
    use axum::extract::FromRequestParts as _;
    let request = axum::http::Request::builder().uri(uri).body(()).unwrap();
    let (mut parts, ()) = request.into_parts();
    NoritoStringQuery::<T>::from_request_parts(&mut parts, &())
        .await
        .map(|NoritoStringQuery(query)| query)
        .map_err(|response| response.status())
}

#[tokio::test]
async fn proof_queries_reject_retired_unknown_and_duplicate_selectors() {
    let valid: ProofQuery = extract_native_query("/v1/sccp/messages/00/proof?at=42")
        .await
        .expect("current selector decodes as text");
    assert_eq!(valid.at.as_deref(), Some("42"));
    for query in [
        "attestation=own",
        "attestation=42",
        "at=record&attestation=latest",
        "at=record&unknown=1",
        "at=record&at=latest",
    ] {
        assert_eq!(
            extract_native_query::<ProofQuery>(&format!("/v1/sccp/messages/00/proof?{query}"))
                .await
                .expect_err("proof query must reject every retired or unknown selector"),
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
}

#[tokio::test]
async fn rotation_queries_reject_retired_unknown_and_duplicate_selectors() {
    let valid: RotationsQuery =
        extract_native_query("/v1/sccp/committees/rotations?after_generation=1&limit=2")
            .await
            .expect("current bounded rotation selectors decode as text");
    assert_eq!(valid.after_generation.as_deref(), Some("1"));
    assert_eq!(valid.limit.as_deref(), Some("2"));
    for query in [
        "after_generation=1&attestation=latest",
        "after_generation=1&unknown=1",
        "after_generation=1&after_generation=2",
        "after_generation=1&limit=1&limit=2",
    ] {
        assert_eq!(
            extract_native_query::<RotationsQuery>(&format!(
                "/v1/sccp/committees/rotations?{query}"
            ))
            .await
            .expect_err("rotation query must reject every retired or unknown selector"),
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
}

#[tokio::test]
async fn proof_routes_reject_malformed_queries_before_unavailable_record_lookup() {
    let app = crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(
        iroha_core::state::World::new(),
        false,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    let remote = "127.0.0.1:1234".parse().unwrap();
    for at in ["own", "0", "+1", "-1", " 1", "1 ", "18446744073709551616"] {
        let query = ProofQuery {
            at: Some(at.into()),
        };
        let message = handler_message_proof(
            State(app.clone()),
            Path("01".repeat(32)),
            NoritoStringQuery(query.clone()),
            Extension(RouteExecutionDeadline(deadline)),
            HeaderMap::new(),
            ConnectInfo(remote),
        )
        .await
        .unwrap();
        let control = handler_control_proof(
            State(app.clone()),
            Path(("ethereum-mainnet".into(), "1".into(), "1".into())),
            NoritoStringQuery(query),
            Extension(RouteExecutionDeadline(deadline)),
            HeaderMap::new(),
            ConnectInfo(remote),
        )
        .await
        .unwrap();
        for response in [message, control] {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{at}");
            assert!(!response.headers().contains_key(header::ETAG));
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let json: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
            assert_eq!(
                json.get("code").and_then(norito::json::Value::as_str),
                Some("sccp_invalid_query")
            );
        }
    }
}

// Finish the genuine signed genesis outside the async assertion frame on the default stack.
#[inline(never)]
fn genesis_finality_app() -> (
    SharedAppState,
    Box<iroha_core::sumeragi::test_chain::CertifiedTestChain>,
) {
    use iroha_core::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    let chain = Box::new(
        CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000))
            .expect("genuine signed genesis"),
    );
    assert_eq!(chain.height(), 1);
    let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
    let fixture = std::sync::Arc::get_mut(&mut app).unwrap();
    fixture.state = std::sync::Arc::clone(chain.state());
    fixture.kura = std::sync::Arc::clone(chain.kura());
    (app, chain)
}

#[tokio::test]
async fn anchor_admission_funds_a_complete_scan_without_replacing_inherited_limits() {
    use iroha_core::sumeragi::finality::read_commit_certificate;
    use std::sync::Arc;

    fn admission() -> crate::QueryAdmissionPermit {
        crate::QueryAdmissionPermit {
            _query: Arc::new(tokio::sync::Semaphore::new(1))
                .try_acquire_owned()
                .unwrap(),
            heavy: None,
            body: None,
            fanout_memory: None,
        }
    }
    // Every admission below finds its credit free, so it never has to wait.
    fn admit(
        app: &SharedAppState,
        selection: Selection,
        admission: crate::QueryAdmissionPermit,
    ) -> Result<Result<crate::QueryAdmissionPermit, Response>, Error> {
        let deadline = Instant::now() + Duration::from_secs(30);
        futures::FutureExt::now_or_never(admit_memory(app, selection, admission, deadline))
            .expect("free credit is granted at once")
    }

    // Reuse one genuine successor frame to exercise the original Kura reader and
    // header decoder 4096 times. This isolates the cumulative admission defect;
    // it does not assert that repeated DATA forms an authenticated anchor chunk.
    let (mut app, mut chain) = genesis_finality_app();
    chain.commit(Vec::new());
    let view = app.state.view();
    // Use the same single deadline as the HTTP route for the entire scan.
    let path = sccp::EVIDENCE_ANCHOR.path().replace("{height}", "1");
    let scan = |owner: &HistoryProducerOwner| {
        let mut completed = 0;
        let deadline = Instant::now() + crate::route_timeout_for_path(&path);
        let result = owner.scope(|| -> Result<(), Box<dyn std::error::Error>> {
            for _ in 0..iroha_data_model::sccp::generation::SCCP_ANCHOR_CHUNK_SIZE_V1 {
                let original = read_commit_certificate(
                    &view,
                    NonZeroU64::new(2).unwrap(),
                    owner.cold_frames(),
                    deadline,
                )?;
                let bytes = &original.certificate().consensus_header;
                let limits = norito::canonical_decode_limits(bytes.len());
                let _scratch = owner
                    .cold_frames()
                    .try_reserve_bytes(limits.max_total_allocated_bytes())?;
                let _: iroha_sumeragi::message::BlockHeader =
                    norito::decode_canonical_with_limits(bytes, limits)?;
                completed += 1;
            }
            Ok(())
        });
        assert_eq!(owner.cold_frames().reserved_bytes(), 0);
        eprintln!(
            "anchor admission: completed={completed}, cumulative={}, peak_live={}",
            owner.allocation_context().consumed_allocated_bytes(),
            owner.cold_frames().peak_reserved_bytes(),
        );
        (completed, result)
    };
    let anchor = Selection::Anchor(NonZeroU64::new(1).unwrap());
    {
        let ordinary = admit(&app, Selection::FastPause, admission())
            .unwrap()
            .unwrap();
        let inherited = HistoryProducerOwner::from_admission(&ordinary).unwrap();
        let limit = inherited.allocation_limit_for_test();
        inherited.physical_scope(|| {
            let ordinary = admit(&app, anchor, ordinary).unwrap().unwrap();
            let preserved = HistoryProducerOwner::from_admission(&ordinary).unwrap();
            assert!(preserved.cold_frames().same_pool(inherited.cold_frames()));
            assert_eq!(preserved.allocation_limit_for_test(), limit);
            assert!(admit(&app, anchor, admission()).is_err());
        });
        let (completed, result) = scan(&inherited);
        assert!(completed > 0 && completed < 4096);
        assert!(
            result.is_err(),
            "ordinary cumulative admission must remain finite"
        );
    }
    {
        let original = admit(&app, anchor, admission()).unwrap().unwrap();
        let owner = HistoryProducerOwner::from_admission(&original).unwrap();
        let (completed, result) = scan(&owner);
        result.expect("configured original native-finality admission funds the chunk scan");
        assert_eq!(completed, 4096);
        assert!(
            owner.allocation_context().consumed_allocated_bytes()
                > owner.cold_frames().peak_reserved_bytes() as u64
        );
    }
    drop(view);
    // An operator's smaller configured ceiling must refuse rather than silently
    // adopting the default, retrying under a new owner or clearing decoder scopes.
    Arc::get_mut(&mut app).unwrap().finality_working_set_bytes = 48_000_000;
    let refusal = admit(&app, anchor, admission())
        .unwrap()
        .err()
        .expect("native profile floor exceeds the explicitly reduced ceiling");
    assert_eq!(refusal.status(), StatusCode::TOO_MANY_REQUESTS);
}

/// One reader of the page at the credit of a single working set.
async fn capabilities_status(app: &SharedAppState, deadline: Instant) -> StatusCode {
    let remote = "127.0.0.1:1234".parse().unwrap();
    serve(
        app.clone(),
        Selection::Capabilities,
        deadline,
        HeaderMap::new(),
        remote,
    )
    .await
    .unwrap()
    .status()
}

/// An app whose query memory serves exactly one ordinary reader at a time.
fn one_reader_app() -> (
    SharedAppState,
    Box<iroha_core::sumeragi::test_chain::CertifiedTestChain>,
) {
    let (mut app, chain) = genesis_finality_app();
    let fixture = std::sync::Arc::get_mut(&mut app).unwrap();
    let bytes = fixture.query_fanout_working_set_bytes;
    fixture.query_fanout_inflight = crate::ByteWeightedMemoryPool::new(bytes).unwrap();
    (app, chain)
}

/// More people open the bridge page together than the query memory serves at one moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readers_beyond_the_query_memory_wait_for_one_another() {
    let (app, _chain) = one_reader_app();
    let deadline = Instant::now() + Duration::from_secs(30);
    let alone = capabilities_status(&app, deadline).await;
    assert_ne!(alone, StatusCode::TOO_MANY_REQUESTS);
    let waiters = app.app_routed_read_waiters.available_permits();
    let together =
        futures::future::join_all((0..20).map(|_| capabilities_status(&app, deadline))).await;
    assert_eq!(together, [alone; 20]);
    assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
    let pool = &app.query_fanout_inflight;
    assert_eq!(pool.available_bytes(), pool.capacity_bytes());
}

#[tokio::test]
async fn a_memory_wait_holds_no_worker_and_ends_at_the_first_deadline() {
    let (mut app, _chain) = one_reader_app();
    // A clock that stood still while the chain was built would put the deadlines in the past.
    tokio::time::pause();
    for (queue_ms, route_ms, status) in [
        (0, 60_000, StatusCode::TOO_MANY_REQUESTS),
        (30_000, 60_000, StatusCode::TOO_MANY_REQUESTS),
        (60_000, 30_000, StatusCode::REQUEST_TIMEOUT),
    ] {
        std::sync::Arc::get_mut(&mut app)
            .unwrap()
            .query_queue_timeout = Duration::from_millis(queue_ms);
        let occupied = crate::try_acquire_new_query_fanout_memory(&app).unwrap();
        let query = app.query_inflight.available_permits();
        let heavy = app.query_heavy_inflight.available_permits();
        let waiters = app.app_routed_read_waiters.available_permits();
        let started = tokio::time::Instant::now();
        let end = started + Duration::from_millis(route_ms);
        if queue_ms > 0 {
            let mut read = Box::pin(capabilities_status(&app, end.into_std()));
            assert!(futures::poll!(read.as_mut()).is_pending());
            assert_eq!(app.query_inflight.available_permits(), query);
            assert_eq!(app.query_heavy_inflight.available_permits(), heavy);
            assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
        }
        assert_eq!(capabilities_status(&app, end.into_std()).await, status);
        let budget = Duration::from_millis(queue_ms.min(route_ms));
        assert!(started.elapsed() >= budget);
        assert!(started.elapsed() <= budget + Duration::from_millis(1));
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
        drop(occupied);
    }
}

/// The smallest owner cannot hold the parser allowance of one certificate. Without the mark that
/// its own limit refused the read, every proof request ended there with `sccp_capacity`.
#[tokio::test]
async fn a_proof_read_moves_on_to_an_owner_that_can_hold_its_certificate() {
    use axum::{Router, body::Body, http::Request, response::IntoResponse as _};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tower::ServiceExt as _;

    let (app, mut chain) = genesis_finality_app();
    chain.commit(Vec::new());
    let attempts = Arc::new(AtomicUsize::new(0));
    let handler = {
        let (app, attempts) = (app.clone(), Arc::clone(&attempts));
        move || {
            let app = app.clone();
            attempts.fetch_add(1, Ordering::SeqCst);
            async move {
                serve(
                    app,
                    Selection::Finality(NonZeroU64::new(2)),
                    Instant::now() + Duration::from_secs(30),
                    HeaderMap::new(),
                    "127.0.0.1:1234".parse().unwrap(),
                )
                .await
                .unwrap_or_else(axum::response::IntoResponse::into_response)
            }
        }
    };
    let response = Router::new()
        .route(sccp::MESSAGE_PROOF.path(), axum::routing::get(handler))
        .layer(axum::middleware::from_fn_with_state(
            app,
            crate::enforce_app_routed_read_http_admission,
        ))
        .layer(axum::middleware::from_fn(
            |mut request: Request<Body>, next: axum::middleware::Next| async move {
                request
                    .extensions_mut()
                    .insert(crate::MatchedRouteMetadata::from_descriptor(
                        sccp::MESSAGE_PROOF,
                    ));
                next.run(request).await.into_response()
            },
        ))
        .oneshot(
            Request::builder()
                .uri(sccp::MESSAGE_PROOF.path().replace("{message_id}", "00"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let json: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    // The certificate was read: this chain has no SCCP, which only its result tells.
    assert_eq!(
        json.get("message").and_then(norito::json::Value::as_str),
        Some(SccpNativeReadError::Inactive.to_string().as_str())
    );
    assert!(
        attempts.load(Ordering::SeqCst) > 1,
        "a larger owner is tried"
    );
}

#[test]
fn only_limits_of_the_request_owner_ask_for_a_larger_one() {
    use iroha_core::sumeragi::finality::NativeCommitCertificateReadErrorV1 as Read;
    let refusal = || {
        iroha_allocation::AllocationBudget::new(0)
            .try_reserve_bytes(1)
            .unwrap_err()
    };
    for (error, owner) in [
        (SccpNativeReadError::Allocation(refusal()), true),
        (SccpNativeReadError::Source(Read::Allocation), true),
        (SccpNativeReadError::Source(Read::Height), false),
        (SccpNativeReadError::PhysicalAllocation, false),
        (SccpNativeReadError::NotFound("record"), false),
        (SccpNativeReadError::Deadline, false),
    ] {
        assert_eq!(refused_by_owner_limit(&error), owner, "{error}");
    }
}

#[tokio::test]
async fn latest_genesis_finality_is_unavailable_and_never_cacheable() {
    let (app, _chain) = genesis_finality_app();
    let remote = "127.0.0.1:1234".parse().unwrap();
    for accept in ["application/json", crate::utils::NORITO_MIME_TYPE] {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, HeaderValue::from_static(accept));
        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        for (selector, status, code) in [
            ("1", StatusCode::BAD_REQUEST, "sccp_invalid_query"),
            (
                "latest",
                StatusCode::SERVICE_UNAVAILABLE,
                "sccp_unavailable",
            ),
        ] {
            let response = handler_finality(
                State(app.clone()),
                Path(selector.into()),
                Extension(RouteExecutionDeadline(
                    Instant::now() + Duration::from_secs(30),
                )),
                headers.clone(),
                ConnectInfo(remote),
            )
            .await
            .unwrap();
            assert_eq!(response.status(), status, "{selector} with {accept}");
            assert!(!response.headers().contains_key(header::ETAG));
            if selector == "latest" {
                assert_eq!(
                    response.headers()[header::CACHE_CONTROL],
                    "private, no-store"
                );
            }
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let error: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
            assert_eq!(
                error.get("code").and_then(norito::json::Value::as_str),
                Some(code)
            );
        }
    }
}

#[tokio::test]
async fn authenticated_rotation_expiry_has_its_dedicated_gone_response() {
    let response = source_error(&(SccpNativeReadError::RotationPruned));
    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let json: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(
        json.get("code").and_then(norito::json::Value::as_str),
        Some("sccp_rotation_pruned")
    );
}

#[tokio::test]
async fn original_state_busy_survives_the_canonical_http_error_contract() {
    use axum::{Router, body::Body, http::Request, routing::get};
    use iroha_allocation::release::ReleaseNotification;
    use iroha_core::state::StateViewError;
    use iroha_torii_shared::ErrorEnvelope;
    use tower::ServiceExt as _;

    fn permanent_error(kind: &str) -> (SccpNativeReadError, &'static str) {
        match kind {
            "changed" => (
                SccpNativeReadError::View(StateViewError::Changed),
                "sccp_unavailable",
            ),
            "poisoned" => (
                SccpNativeReadError::View(StateViewError::Poisoned),
                "sccp_unavailable",
            ),
            "source" => (
                SccpNativeReadError::Unavailable("private original source marker"),
                "sccp_unavailable",
            ),
            "capacity" => (SccpNativeReadError::PhysicalAllocation, "sccp_capacity"),
            _ => panic!("unexpected static refusal case"),
        }
    }
    let router = Router::new()
        .route(
            "/busy",
            get(|| async {
                let original = ReleaseNotification::new_charged(());
                source_error(&SccpNativeReadError::View(StateViewError::Busy(
                    original.observe(),
                )))
            }),
        )
        .route(
            "/actual/{kind}",
            get(
                |axum::extract::Path(kind): axum::extract::Path<String>| async move {
                    source_error(&permanent_error(&kind).0)
                },
            ),
        )
        .route(
            "/original/{kind}",
            get(
                |axum::extract::Path(kind): axum::extract::Path<String>| async move {
                    let (error, code) = permanent_error(&kind);
                    let mut response = super::super::error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        code,
                        error.to_string(),
                    );
                    response.headers_mut().insert(
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("private, no-store"),
                    );
                    response
                },
            ),
        )
        .layer(axum::middleware::from_fn(crate::capture_response_format))
        .layer(axum::middleware::from_fn(
            crate::enforce_typed_error_contract,
        ));
    for accept in ["application/json", crate::utils::NORITO_MIME_TYPE] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/busy")
                    .header(header::ACCEPT, accept)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let content_type = if accept == "application/json" {
            "application/json; charset=utf-8"
        } else {
            accept
        };
        assert_eq!(response.headers()[header::CONTENT_TYPE], content_type);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert_eq!(response.headers()[header::RETRY_AFTER], "1");
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let envelope: ErrorEnvelope = if accept == "application/json" {
            norito::json::from_slice(&bytes).unwrap()
        } else {
            norito::decode_from_bytes(&bytes).unwrap()
        };
        assert_eq!(envelope.code(), "sccp_state_busy");
        assert_eq!(
            envelope.message(),
            "The SCCP committed state is temporarily busy."
        );
        assert_eq!(envelope.details.unwrap().retry_after_seconds, Some(1));

        for kind in ["changed", "poisoned", "source", "capacity"] {
            let mut responses = Vec::new();
            for prefix in ["actual", "original"] {
                responses.push(
                    router
                        .clone()
                        .oneshot(
                            Request::builder()
                                .uri(format!("/{prefix}/{kind}"))
                                .header(header::ACCEPT, accept)
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap(),
                );
            }
            let expected = responses.pop().unwrap();
            let actual = responses.pop().unwrap();
            assert_eq!(actual.status(), expected.status());
            assert_eq!(actual.headers(), expected.headers());
            assert_eq!(
                axum::body::to_bytes(actual.into_body(), 4096)
                    .await
                    .unwrap(),
                axum::body::to_bytes(expected.into_body(), 4096)
                    .await
                    .unwrap(),
                "existing HTTP refusal changed for {kind} with {accept}"
            );
        }
    }
}

#[tokio::test]
async fn permanent_state_and_source_refusals_retain_their_original_mapping() {
    use iroha_core::{
        state::StateViewError, sumeragi::finality::NativeCommitCertificateReadErrorV1,
    };

    for (error, code) in [
        (
            SccpNativeReadError::View(StateViewError::Changed),
            "sccp_unavailable",
        ),
        (
            SccpNativeReadError::View(StateViewError::Poisoned),
            "sccp_unavailable",
        ),
        (
            SccpNativeReadError::Unavailable("source"),
            "sccp_unavailable",
        ),
        (SccpNativeReadError::PhysicalAllocation, "sccp_capacity"),
        (
            SccpNativeReadError::Source(NativeCommitCertificateReadErrorV1::Allocation),
            "sccp_capacity",
        ),
    ] {
        let actual = source_error(&error);
        let expected =
            super::super::error(StatusCode::SERVICE_UNAVAILABLE, code, error.to_string());
        assert_eq!(actual.status(), expected.status());
        assert_eq!(
            actual.headers()[header::CONTENT_TYPE],
            expected.headers()[header::CONTENT_TYPE]
        );
        assert_eq!(actual.headers()[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(
            axum::body::to_bytes(actual.into_body(), 4096)
                .await
                .unwrap(),
            axum::body::to_bytes(expected.into_body(), 4096)
                .await
                .unwrap()
        );
    }
}
