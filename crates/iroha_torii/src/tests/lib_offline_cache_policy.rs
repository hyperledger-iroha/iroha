use axum::{
    Router,
    body::Body,
    extract::Path,
    http::{Request, StatusCode, header},
    response::IntoResponse as _,
    routing::{get, post},
};
use tower::ServiceExt as _;

use super::enforce_offline_cache_policy;

#[tokio::test]
async fn every_operation_status_outcome_is_no_store() {
    let router = Router::new()
        .route(
            "/v1/offline/operations/{operation_id}",
            get(|Path(operation_id): Path<String>| async move {
                match operation_id.as_str() {
                    "invalid" => StatusCode::BAD_REQUEST,
                    "missing" => StatusCode::NOT_FOUND,
                    "inconsistent" => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::OK,
                }
            }),
        )
        .route(
            "/v1/offline/readiness",
            get(|headers: axum::http::HeaderMap| async move {
                if headers.contains_key("x-ready") {
                    (
                        [(header::CACHE_CONTROL, "public, max-age=86400")],
                        StatusCode::OK,
                    )
                        .into_response()
                } else {
                    (
                        [(header::CACHE_CONTROL, "public, max-age=86400")],
                        StatusCode::BAD_REQUEST,
                    )
                        .into_response()
                }
            }),
        )
        .route(
            "/v1/offline/top-up",
            post(|| async {
                (
                    [(header::CACHE_CONTROL, "public, max-age=86400")],
                    StatusCode::ACCEPTED,
                )
            }),
        )
        .route(
            "/v1/offline/redeem",
            post(|| async {
                (
                    [(header::CACHE_CONTROL, "public, max-age=86400")],
                    StatusCode::SERVICE_UNAVAILABLE,
                )
            }),
        )
        .route("/health", get(|| async { StatusCode::NOT_FOUND }))
        .layer(axum::middleware::from_fn(enforce_offline_cache_policy));

    for (operation_id, status) in [
        ("known", StatusCode::OK),
        ("invalid", StatusCode::BAD_REQUEST),
        ("missing", StatusCode::NOT_FOUND),
        ("inconsistent", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/v1/offline/operations/{operation_id}"))
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), status, "operation_id={operation_id}");
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&axum::http::HeaderValue::from_static("no-store")),
            "operation_id={operation_id}"
        );
    }

    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/offline/readiness?asset_definition_id=missing")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL),
        Some(&axum::http::HeaderValue::from_static("no-store"))
    );

    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/offline/readiness?asset_definition_id=known")
                .header("x-ready", "1")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CACHE_CONTROL),
        Some(&axum::http::HeaderValue::from_static(
            "private, max-age=0, must-revalidate"
        ))
    );

    for (path, status) in [
        ("/v1/offline/top-up", StatusCode::ACCEPTED),
        ("/v1/offline/redeem", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(axum::http::Method::POST)
                    .uri(path)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), status, "path={path}");
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL),
            Some(&axum::http::HeaderValue::from_static("no-store")),
            "path={path}"
        );
    }

    let response = router
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert!(response.headers().get(header::CACHE_CONTROL).is_none());
}
