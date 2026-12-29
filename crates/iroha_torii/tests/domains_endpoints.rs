#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Smoke tests for Torii domains endpoints.
#![cfg(feature = "app_api")]

use axum::http::Request;
use http::StatusCode;
use iroha_core::state::World;
use tower::ServiceExt as _;

use crate::fixtures;

#[tokio::test]
async fn domains_endpoints_exist() {
    // Minimal Torii setup
    let cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let (app, _state, _child) =
        fixtures::app_with_world(&cfg, World::default(), fixtures::TestTelemetry::Disabled);

    // GET /v1/domains
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/domains?offset=0")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        resp.status(),
        StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
    ));

    // POST /v1/domains/query
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/domains/query")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        resp.status(),
        StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
    ));
}
