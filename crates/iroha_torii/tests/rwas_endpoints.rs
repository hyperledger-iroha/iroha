#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Smoke tests for Torii RWA endpoints.
#![cfg(feature = "app_api")]

use std::net::SocketAddr;

use axum::{body::Body, http::Request};
use http::StatusCode;
use iroha_core::state::World;
use tower::ServiceExt as _;

use crate::fixtures;

async fn call_app(app: &axum::Router, request: Request<Body>) -> axum::response::Response {
    let service = app
        .clone()
        .into_make_service_with_connect_info::<SocketAddr>()
        .oneshot(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("rwa make service");
    service.oneshot(request).await.expect("rwa response")
}

#[tokio::test]
async fn rwas_endpoints_exist() {
    let cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let (app, _state, _child) =
        fixtures::app_with_world(&cfg, World::default(), fixtures::TestTelemetry::Disabled);

    let resp = call_app(
        &app,
        Request::builder()
            .uri("/v1/rwas?offset=0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(matches!(
        resp.status(),
        StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
    ));

    let resp = call_app(
        &app,
        Request::builder()
            .method("POST")
            .uri("/v1/rwas/query")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await;
    assert!(matches!(
        resp.status(),
        StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
    ));
}
