use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::extract::FromRequestParts;
use axum::http::{HeaderMap, HeaderValue, header, request::Parts};
use axum::{Router, body::Body, routing::get};
use tower::ServiceExt as _;

use super::*;

fn error_code(error: Error) -> &'static str {
    match error {
        Error::AppQueryValidation { code, .. } => code,
        other => panic!("unexpected stream handshake error: {other:?}"),
    }
}

#[derive(Clone)]
struct SyntaxProbe(Arc<AtomicUsize>);

struct RejectingStreamSyntax;

impl<S> FromRequestParts<S> for RejectingStreamSyntax
where
    S: Send + Sync,
{
    type Rejection = StatusCode;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl core::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        if let Some(probe) = parts.extensions.get::<SyntaxProbe>() {
            probe.0.fetch_add(1, Ordering::SeqCst);
        }
        core::future::ready(Err(StatusCode::BAD_REQUEST))
    }
}

async fn rejecting_stream_syntax(_: RejectingStreamSyntax) -> StatusCode {
    StatusCode::NO_CONTENT
}

fn gated_syntax_router(
    app: SharedAppState,
    route: iroha_torii_shared::route_catalog::RouteDescriptor,
) -> Router {
    Router::new().route(
        route.path(),
        get(rejecting_stream_syntax).layer(axum::middleware::from_fn_with_state(
            CanonicalStreamAdmission { app, route },
            enforce_canonical_stream_admission,
        )),
    )
}

fn stream_syntax_request(
    route: iroha_torii_shared::route_catalog::RouteDescriptor,
    probe: &Arc<AtomicUsize>,
    token: Option<&str>,
    remote: Option<std::net::SocketAddr>,
) -> Request<Body> {
    let mut builder = Request::builder().uri(route.path());
    if let Some(token) = token {
        builder = builder.header(HEADER_API_TOKEN, token);
    }
    let mut request = builder.body(Body::empty()).expect("stream syntax request");
    request
        .extensions_mut()
        .insert(SyntaxProbe(Arc::clone(probe)));
    if let Some(remote) = remote {
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(remote));
    }
    request
}

fn gated_event_websocket_router(app: SharedAppState) -> Router {
    let route = route_catalog::streaming::SUBSCRIPTION_WS;
    Router::new()
        .route(
            route.path(),
            get(handler_subscription_ws).layer(axum::middleware::from_fn_with_state(
                CanonicalStreamAdmission {
                    app: Arc::clone(&app),
                    route,
                },
                enforce_canonical_stream_admission,
            )),
        )
        .with_state(app)
}

#[test]
fn websocket_handshake_enforces_protocol_and_resume_contract() {
    for (label, protocols, last_event_id, query, expected_error) in [
        (
            "missing",
            &[][..],
            None,
            None,
            Some("websocket_subprotocol_required"),
        ),
        (
            "canonical",
            &[NORITO_V1_WEBSOCKET_SUBPROTOCOL][..],
            None,
            None,
            None,
        ),
        (
            "case-sensitive",
            &["IROHA-NORITO-V1"][..],
            None,
            None,
            Some("websocket_subprotocol_unsupported"),
        ),
        (
            "list-after",
            &["iroha-norito-v1, other"][..],
            None,
            None,
            Some("websocket_subprotocol_unsupported"),
        ),
        (
            "list-before",
            &["other, iroha-norito-v1"][..],
            None,
            None,
            Some("websocket_subprotocol_unsupported"),
        ),
        (
            "list-duplicate",
            &["iroha-norito-v1, iroha-norito-v1"][..],
            None,
            None,
            Some("websocket_subprotocol_unsupported"),
        ),
        (
            "empty-token",
            &["iroha-norito-v1,"][..],
            None,
            None,
            Some("websocket_subprotocol_invalid"),
        ),
        (
            "repeated-field",
            &[
                NORITO_V1_WEBSOCKET_SUBPROTOCOL,
                NORITO_V1_WEBSOCKET_SUBPROTOCOL,
            ][..],
            None,
            None,
            Some("websocket_subprotocol_unsupported"),
        ),
        (
            "resume-header",
            &[NORITO_V1_WEBSOCKET_SUBPROTOCOL][..],
            Some("cursor"),
            None,
            Some("stream_resume_unsupported"),
        ),
        (
            "query",
            &[NORITO_V1_WEBSOCKET_SUBPROTOCOL][..],
            None,
            Some("cursor=1"),
            Some("stream_query_unsupported"),
        ),
        (
            "empty-query",
            &[NORITO_V1_WEBSOCKET_SUBPROTOCOL][..],
            None,
            Some(""),
            None,
        ),
    ] {
        let mut headers = HeaderMap::new();
        for protocol in protocols {
            headers.append(
                header::SEC_WEBSOCKET_PROTOCOL,
                HeaderValue::from_str(protocol).expect("header value"),
            );
        }
        if let Some(last_event_id) = last_event_id {
            headers.insert(
                "last-event-id",
                HeaderValue::from_str(last_event_id).expect("last-event-id"),
            );
        }
        let result = validate_norito_websocket_handshake(&headers, query);
        if let Some(expected_error) = expected_error {
            assert_eq!(error_code(result.unwrap_err()), expected_error, "{label}");
        } else {
            result.unwrap_or_else(|error| panic!("{label}: {error:?}"));
        }
    }
}

#[test]
fn sse_rejects_any_last_event_id_field() {
    let mut headers = HeaderMap::new();
    assert!(sse_resume_rejection(&headers).is_none());
    headers.insert("last-event-id", HeaderValue::from_static(""));
    let response = sse_resume_rejection(&headers).expect("resume rejection");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response
            .headers()
            .get("x-iroha-stream-error")
            .and_then(|value| value.to_str().ok()),
        Some("stream_resume_unsupported")
    );
}

#[tokio::test]
async fn api_token_authentication_precedes_stream_establishment() {
    let mut app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut app).expect("unique app state");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::from(["stream-secret".to_owned()]));

    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    let router = Router::new()
        .route(
            "/v1/events/ws",
            get(move || {
                let calls = Arc::clone(&handler_calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    StatusCode::SWITCHING_PROTOCOLS
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            enforce_api_token,
        ));

    let unauthorized = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/events/ws")
                .header(header::ACCEPT, "application/json")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("unauthorized response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(
        unauthorized
            .headers()
            .contains_key(header::WWW_AUTHENTICATE)
    );

    let authorized = router
        .oneshot(
            Request::builder()
                .uri("/v1/events/ws")
                .header(HEADER_API_TOKEN, "stream-secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("authorized response");
    assert_eq!(authorized.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn stream_admission_precedes_syntax_and_uses_the_stable_route_id() {
    let mut unauthorized_app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut unauthorized_app).expect("unique app state");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::from(["stream-secret".to_owned()]));
    let receivers_before = unauthorized_app.events.receiver_count();
    let syntax_calls = Arc::new(AtomicUsize::new(0));
    let router = gated_syntax_router(
        Arc::clone(&unauthorized_app),
        route_catalog::streaming::EVENTS_SSE,
    );
    let mut request = Request::builder()
        .uri("/v1/events/sse?filter=%FF")
        .body(Body::empty())
        .expect("unauthorized malformed SSE request");
    request
        .extensions_mut()
        .insert(SyntaxProbe(Arc::clone(&syntax_calls)));
    let response = router
        .oneshot(request)
        .await
        .expect("unauthorized response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(syntax_calls.load(Ordering::SeqCst), 0);
    assert_eq!(unauthorized_app.events.receiver_count(), receivers_before);

    let mut limited_app = crate::mk_app_state_for_tests();
    Arc::get_mut(&mut limited_app)
        .expect("unique app state")
        .rate_limiter = limits::RateLimiter::new(Some(1), Some(1));
    let receivers_before = limited_app.events.receiver_count();
    let syntax_calls = Arc::new(AtomicUsize::new(0));
    let router = gated_syntax_router(
        Arc::clone(&limited_app),
        route_catalog::streaming::EVENTS_SSE,
    );
    for (query, expected_status, expected_calls) in [
        ("filter=%FF", StatusCode::BAD_REQUEST, 1),
        (
            "different_attacker_key=%FE",
            StatusCode::TOO_MANY_REQUESTS,
            1,
        ),
    ] {
        let mut request = Request::builder()
            .uri(format!("/v1/events/sse?{query}"))
            .body(Body::empty())
            .expect("malformed SSE request");
        request
            .extensions_mut()
            .insert(SyntaxProbe(Arc::clone(&syntax_calls)));
        let response = router
            .clone()
            .oneshot(request)
            .await
            .expect("SSE admission response");
        assert_eq!(response.status(), expected_status, "query={query}");
        assert_eq!(
            syntax_calls.load(Ordering::SeqCst),
            expected_calls,
            "query={query}"
        );
    }
    assert_eq!(limited_app.events.receiver_count(), receivers_before);
}

#[tokio::test]
async fn stream_high_load_thresholds_shed_before_syntax_or_subscription_creation() {
    let mut stream_app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut stream_app).expect("unique app state");
    state.high_load_stream_tx_threshold = 0;
    state.high_load_subscription_tx_threshold = usize::MAX;
    let syntax_calls = Arc::new(AtomicUsize::new(0));
    let response = gated_syntax_router(
        Arc::clone(&stream_app),
        route_catalog::streaming::EVENTS_SSE,
    )
    .oneshot(stream_syntax_request(
        route_catalog::streaming::EVENTS_SSE,
        &syntax_calls,
        None,
        None,
    ))
    .await
    .expect("high-load stream response");
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(syntax_calls.load(Ordering::SeqCst), 0);

    let mut subscription_app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut subscription_app).expect("unique app state");
    state.high_load_stream_tx_threshold = usize::MAX;
    state.high_load_subscription_tx_threshold = 0;
    let receivers_before = subscription_app.events.receiver_count();
    let syntax_calls = Arc::new(AtomicUsize::new(0));
    let response = gated_syntax_router(
        Arc::clone(&subscription_app),
        route_catalog::streaming::SUBSCRIPTION_WS,
    )
    .oneshot(stream_syntax_request(
        route_catalog::streaming::SUBSCRIPTION_WS,
        &syntax_calls,
        None,
        None,
    ))
    .await
    .expect("high-load subscription response");
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(syntax_calls.load(Ordering::SeqCst), 0);
    assert_eq!(subscription_app.events.receiver_count(), receivers_before);
}

#[tokio::test]
async fn stream_rate_limit_buckets_are_isolated_by_route_and_identity() {
    for token_scoped in [true, false] {
        let mut app = crate::mk_app_state_for_tests();
        let state = Arc::get_mut(&mut app).expect("unique app state");
        state.rate_limiter = limits::RateLimiter::new_per_minute(Some(1), Some(1));
        if token_scoped {
            state.require_api_token = true;
            state.api_tokens_set = Arc::new(HashSet::from(["stream-secret".to_owned()]));
        }

        let events_route = route_catalog::streaming::EVENTS_SSE;
        let contracts_route = route_catalog::streaming::CONTRACT_EVENTS_SSE;
        let events = gated_syntax_router(Arc::clone(&app), events_route);
        let contracts = gated_syntax_router(Arc::clone(&app), contracts_route);
        let syntax_calls = Arc::new(AtomicUsize::new(0));
        let tokens = if token_scoped {
            ["stream-secret"; 4]
        } else {
            ["attacker-a", "attacker-b", "attacker-c", "attacker-d"]
        };
        let addresses = if token_scoped {
            [
                ([203, 0, 113, 10], 1010),
                ([203, 0, 113, 11], 1011),
                ([203, 0, 113, 12], 1012),
                ([203, 0, 113, 13], 1013),
            ]
        } else {
            [
                ([203, 0, 113, 42], 2010),
                ([203, 0, 113, 42], 2011),
                ([203, 0, 113, 42], 2012),
                ([203, 0, 113, 42], 2013),
            ]
        };

        for index in 0..4 {
            let (router, route) = if index % 2 == 0 {
                (&events, events_route)
            } else {
                (&contracts, contracts_route)
            };
            let response = router
                .clone()
                .oneshot(stream_syntax_request(
                    route,
                    &syntax_calls,
                    Some(tokens[index]),
                    Some(std::net::SocketAddr::from(addresses[index])),
                ))
                .await
                .expect("stream admission response");
            let expected_status = if index < 2 {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::TOO_MANY_REQUESTS
            };
            assert_eq!(
                response.status(),
                expected_status,
                "token_scoped={token_scoped}; route={}",
                route.path()
            );
            assert_eq!(
                syntax_calls.load(Ordering::SeqCst),
                (index + 1).min(2),
                "token_scoped={token_scoped}; route={}",
                route.path()
            );
        }
    }
}

#[tokio::test]
async fn stream_admission_precedes_websocket_upgrade_and_subscriber_creation() {
    let mut unauthorized_app = crate::mk_app_state_for_tests();
    let state = Arc::get_mut(&mut unauthorized_app).expect("unique app state");
    state.require_api_token = true;
    state.api_tokens_set = Arc::new(HashSet::from(["stream-secret".to_owned()]));
    let receivers_before = unauthorized_app.events.receiver_count();
    let response = gated_event_websocket_router(Arc::clone(&unauthorized_app))
        .oneshot(
            Request::builder()
                .uri("/v1/events/ws?unsupported=1")
                .body(Body::empty())
                .expect("unauthorized malformed WebSocket request"),
        )
        .await
        .expect("unauthorized WebSocket response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(unauthorized_app.events.receiver_count(), receivers_before);

    let mut limited_app = crate::mk_app_state_for_tests();
    Arc::get_mut(&mut limited_app)
        .expect("unique app state")
        .rate_limiter = limits::RateLimiter::new(Some(1), Some(1));
    let receivers_before = limited_app.events.receiver_count();
    let router = gated_event_websocket_router(Arc::clone(&limited_app));
    let first = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/events/ws?unsupported=first")
                .body(Body::empty())
                .expect("first malformed WebSocket request"),
        )
        .await
        .expect("first WebSocket response");
    assert_eq!(first.status(), StatusCode::BAD_REQUEST);
    let second = router
        .oneshot(
            Request::builder()
                .uri("/v1/events/ws?unsupported=second")
                .body(Body::empty())
                .expect("rate-limited malformed WebSocket request"),
        )
        .await
        .expect("rate-limited WebSocket response");
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited_app.events.receiver_count(), receivers_before);
}
