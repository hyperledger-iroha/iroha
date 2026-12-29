#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Smoke test that Webhooks endpoints are exposed via the merged sub-router.
#![cfg(feature = "app_api")]

use axum::http::Request;
use http::StatusCode;
use iroha_core::state::World;
use tower::ServiceExt as _;

use crate::fixtures;

#[tokio::test]
async fn webhooks_endpoints_exposed() {
    // Minimal Torii setup
    let _data_dir = iroha_torii::test_utils::TestDataDirGuard::new();
    let mut cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    cfg.torii.webhooks_enabled = true;
    let (app, _state, _child) =
        fixtures::app_with_world(&cfg, World::default(), fixtures::TestTelemetry::Enabled);

    // POST /v1/webhooks — create a webhook
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/webhooks")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(
                    "{\"url\":\"https://example.com/webhook\",\"active\":true}",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        resp.status(),
        StatusCode::CREATED | StatusCode::TOO_MANY_REQUESTS
    ));

    // GET /v1/webhooks — list webhooks
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/webhooks")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        resp.status(),
        StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
    ));
}

#[tokio::test]
async fn webhooks_endpoints_disabled_by_default() {
    let _data_dir = iroha_torii::test_utils::TestDataDirGuard::new();
    let cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let (app, _state, _child) =
        fixtures::app_with_world(&cfg, World::default(), fixtures::TestTelemetry::Enabled);
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/v1/webhooks")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
