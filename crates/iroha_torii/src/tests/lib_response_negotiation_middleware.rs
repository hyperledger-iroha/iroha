use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::*;

fn native_response(content_type: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from("native"))
        .expect("native response")
}

fn typed_norito_response() -> Response {
    utils::respond_with_format(
        ErrorEnvelope::new("example", "typed"),
        ResponseFormat::Norito,
    )
}

fn native_request(
    path: &str,
    accept: &str,
    route: iroha_torii_shared::route_catalog::RouteDescriptor,
) -> Request<Body> {
    let mut request = Request::builder()
        .uri(path)
        .header(header::ACCEPT, accept)
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(MatchedRouteMetadata::from_descriptor(route));
    request
}

async fn respond(router: Router, request: Request<Body>) -> Response {
    router.oneshot(request).await.expect("response")
}

#[tokio::test]
async fn safe_protocol_native_media_bypasses_typed_negotiation() {
    let router = Router::new()
        .route(
            "/events",
            get(|| async { native_response("text/event-stream") }),
        )
        .route(
            "/metrics",
            get(|| async { native_response("text/plain; version=0.0.4") }),
        )
        .route(
            "/blob",
            get(|| async { native_response("application/octet-stream") }),
        )
        .layer(axum::middleware::from_fn(capture_response_format));

    for (path, accept, expected_content_type, route) in [
        (
            "/events",
            "text/event-stream",
            "text/event-stream",
            route_catalog::streaming::EVENTS_SSE,
        ),
        (
            "/events",
            "text/*",
            "text/event-stream",
            route_catalog::streaming::EVENTS_SSE,
        ),
        (
            "/events",
            "application/json;q=0.2, text/event-stream;q=0.8",
            "text/event-stream",
            route_catalog::streaming::EVENTS_SSE,
        ),
        (
            "/metrics",
            "text/plain",
            "text/plain; version=0.0.4",
            route_catalog::diagnostic::METRICS,
        ),
        (
            "/metrics",
            "*/*",
            "text/plain; version=0.0.4",
            route_catalog::diagnostic::METRICS,
        ),
        (
            "/blob",
            "application/octet-stream",
            "application/octet-stream",
            route_catalog::content_directory::CONTENT,
        ),
    ] {
        let response = respond(router.clone(), native_request(path, accept, route)).await;
        assert_eq!(response.status(), StatusCode::OK, "path={path}");
        assert_eq!(
            header_text(response.headers(), header::CONTENT_TYPE),
            Some(expected_content_type),
            "path={path}"
        );
        assert!(
            response.headers().get(header::VARY).is_some(),
            "native Accept validation must advertise Vary: path={path}"
        );
    }
}

#[tokio::test]
async fn safe_protocol_native_media_rejects_an_explicit_mismatch() {
    let router = Router::new()
        .route(
            "/events",
            get(|| async { native_response("text/event-stream") }),
        )
        .layer(axum::middleware::from_fn(capture_response_format));
    for accept in [
        "application/json",
        "text/event-stream;q=0, */*;q=1",
        "image/*",
        "text/event-stream;q=bogus",
        "text/event-stream;q=0.000",
        "text/event-stream;q=1;q=1",
    ] {
        let response = respond(
            router.clone(),
            native_request("/events", accept, route_catalog::streaming::EVENTS_SSE),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_ACCEPTABLE,
            "accept={accept}"
        );
        assert!(response.headers().get(header::VARY).is_some());
    }
}

#[tokio::test]
async fn safe_typed_response_still_rejects_unacceptable_media() {
    let router = Router::new()
        .route("/typed", get(|| async { typed_norito_response() }))
        .layer(axum::middleware::from_fn(capture_response_format));
    let response = respond(
        router,
        Request::builder()
            .uri("/typed")
            .header(header::ACCEPT, "text/event-stream")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert!(response.headers().get(header::VARY).is_some());
}

#[tokio::test]
async fn public_conditional_get_rejects_unacceptable_media_before_a_304_handler() {
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    let router = Router::new()
        .route(
            "/readiness",
            get(move || {
                let calls = Arc::clone(&handler_calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NOT_MODIFIED
                }
            }),
        )
        .layer(axum::middleware::from_fn(capture_response_format));
    let mut request = Request::builder()
        .uri("/readiness")
        .header(header::ACCEPT, "image/png")
        .header(header::IF_NONE_MATCH, "\"stale-validator\"")
        .body(Body::empty())
        .expect("request");
    request
        .extensions_mut()
        .insert(MatchedRouteMetadata::from_descriptor(
            route_catalog::offline::READINESS,
        ));

    let response = respond(router, request).await;
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(response.headers().get(header::VARY).is_some());
}

#[tokio::test]
async fn protocol_stream_establishment_errors_remain_typed_json() {
    let router = Router::new()
        .route(
            "/events",
            get(|| async {
                utils::respond_with_status_and_format(
                    StatusCode::UNAUTHORIZED,
                    ErrorEnvelope::new("unauthorized", "authentication failed"),
                    utils::current_response_format(),
                )
            }),
        )
        .layer(axum::middleware::from_fn(capture_response_format));
    for accept in [
        "text/event-stream",
        "text/plain",
        "application/octet-stream",
    ] {
        let response = respond(
            router.clone(),
            native_request("/events", accept, route_catalog::streaming::EVENTS_SSE),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{accept}");
        let content_type = header_text(response.headers(), header::CONTENT_TYPE)
            .expect("typed establishment error declares Content-Type");
        assert_eq!(
            utils::typed_response_format_for_content_type(content_type),
            Some(ResponseFormat::Json),
            "{accept}"
        );
        assert_eq!(
            header_text(response.headers(), header::VARY),
            Some("Accept"),
            "{accept}"
        );
        let body = response
            .into_body()
            .collect()
            .await
            .expect("collect establishment error")
            .to_bytes();
        let envelope: ErrorEnvelope =
            norito::json::from_slice(&body).expect("typed JSON error envelope");
        assert_eq!(envelope.code(), "unauthorized", "{accept}");
    }
}

#[tokio::test]
async fn unsafe_command_is_rejected_before_handler_side_effects() {
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    let router = Router::new()
        .route(
            "/command",
            post(move || {
                let calls = Arc::clone(&handler_calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    typed_norito_response()
                }
            }),
        )
        .layer(axum::middleware::from_fn(capture_response_format));
    let response = respond(
        router,
        Request::builder()
            .method(axum::http::Method::POST)
            .uri("/command")
            .header(header::ACCEPT, "image/png")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn repeated_accept_fields_are_combined_before_negotiation() {
    let router = Router::new()
        .route(
            "/command",
            post(|| async {
                utils::respond_with_format(
                    ErrorEnvelope::new("example", "typed"),
                    utils::current_response_format(),
                )
            }),
        )
        .layer(axum::middleware::from_fn(capture_response_format))
        .layer(axum::middleware::from_fn(coalesce_accept_headers));
    let mut request = Request::builder()
        .method(axum::http::Method::POST)
        .uri("/command")
        .body(Body::empty())
        .expect("request");
    request.headers_mut().append(
        header::ACCEPT,
        HeaderValue::from_static("application/json;q=0.4"),
    );
    request.headers_mut().append(
        header::ACCEPT,
        HeaderValue::from_static("application/x-norito;q=0.9"),
    );

    let response = respond(router, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_text(response.headers(), header::CONTENT_TYPE),
        Some("application/x-norito")
    );
}

#[tokio::test]
async fn non_ascii_repeated_accept_field_fails_closed() {
    let router = Router::new()
        .route("/command", post(|| async { StatusCode::NO_CONTENT }))
        .layer(axum::middleware::from_fn(coalesce_accept_headers));
    let mut request = Request::builder()
        .method(axum::http::Method::POST)
        .uri("/command")
        .body(Body::empty())
        .expect("request");
    request
        .headers_mut()
        .append(header::ACCEPT, HeaderValue::from_static("application/json"));
    request.headers_mut().append(
        header::ACCEPT,
        HeaderValue::from_bytes(&[0xff]).expect("opaque header value"),
    );

    let response = respond(router, request).await;
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    assert_eq!(
        header_text(response.headers(), header::CONTENT_TYPE),
        Some("application/json")
    );
    assert!(response.headers().get(header::VARY).is_some());
}

#[tokio::test]
async fn duplicate_content_type_is_rejected_before_command_handler() {
    let calls = Arc::new(AtomicUsize::new(0));
    let handler_calls = Arc::clone(&calls);
    let router = Router::new()
        .route(
            "/command",
            post(move || {
                let calls = Arc::clone(&handler_calls);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .layer(axum::middleware::from_fn(coalesce_accept_headers));
    let mut request = Request::builder()
        .method(axum::http::Method::POST)
        .uri("/command")
        .header(header::ACCEPT, "application/x-norito")
        .body(Body::from("{}"))
        .expect("request");
    request.headers_mut().append(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    request.headers_mut().append(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-norito"),
    );

    let response = respond(router, request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        header_text(response.headers(), header::CONTENT_TYPE),
        Some("application/x-norito")
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("collect duplicate Content-Type response")
        .to_bytes();
    let envelope: ErrorEnvelope = norito::decode_from_bytes(&body).expect("decode typed error");
    assert_eq!(envelope.code(), "request_content_type_invalid");
}

#[tokio::test]
async fn handler_panic_becomes_typed_internal_error() {
    let router = Router::new()
        .route(
            "/panic",
            get(|| async {
                assert!(
                    iroha_core::panic_hook::is_suppressed(),
                    "caught request panics must not trigger process shutdown"
                );
                panic!("adversarial test panic");
                #[allow(unreachable_code)]
                StatusCode::OK
            }),
        )
        .layer(axum::middleware::from_fn(catch_handler_panics))
        .layer(axum::middleware::from_fn(capture_response_format));

    for (accept, expected_content_type) in [
        ("application/json", "application/json"),
        ("application/x-norito", "application/x-norito"),
    ] {
        let response = respond(
            router.clone(),
            Request::builder()
                .uri("/panic")
                .header(header::ACCEPT, accept)
                .body(Body::empty())
                .expect("request"),
        )
        .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            header_text(response.headers(), header::CONTENT_TYPE),
            Some(expected_content_type)
        );
        let body = response
            .into_body()
            .collect()
            .await
            .expect("collect panic response")
            .to_bytes();
        let envelope: ErrorEnvelope = if accept == "application/json" {
            norito::json::from_slice(&body).expect("decode JSON panic envelope")
        } else {
            norito::decode_from_bytes(&body).expect("decode Norito panic envelope")
        };
        assert_eq!(envelope.code(), "internal_server_error");
        assert!(!envelope.message().contains("adversarial test panic"));
        assert!(
            !iroha_core::panic_hook::is_suppressed(),
            "request-local suppression must not leak after recovery"
        );
    }
}
