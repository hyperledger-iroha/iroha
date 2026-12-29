#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Telemetry JSON endpoint smoke tests for Sumeragi v2 diagnostics.

#![cfg(feature = "telemetry")]

use axum::{extract::ConnectInfo, http::Request};
use iroha_core::state::World;
use tower::util::ServiceExt as _;

use crate::fixtures;

fn mk_minimal_root_cfg() -> iroha_config::parameters::actual::Root {
    iroha_torii::test_utils::mk_minimal_root_cfg()
}

fn signed_loopback_get(
    cfg: &iroha_config::parameters::actual::Root,
    uri: &'static str,
) -> Request<axum::body::Body> {
    let request = Request::builder()
        .uri(uri)
        .body(axum::body::Body::empty())
        .unwrap();
    let mut request = fixtures::operator_signed_request(&cfg.common.key_pair, request, &[]);
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 0))));
    request
}

fn build_app(cfg: &iroha_config::parameters::actual::Root) -> axum::Router {
    fixtures::app_with_world(cfg, World::default(), fixtures::TestTelemetry::Full).0
}

#[tokio::test]
async fn pacemaker_status_json_shape() {
    let cfg = mk_minimal_root_cfg();
    let app = build_app(&cfg);
    let resp = app
        .oneshot(signed_loopback_get(&cfg, "/v1/sumeragi/pacemaker"))
        .await
        .unwrap();
    assert!(resp.status().is_success());
    let body = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    let v: norito::json::Value = norito::json::from_slice(&body).unwrap();
    // Expect at least one of the pacemaker keys
    assert!(v.get("backoff_ms").is_some() || v.get("pacemaker_backoff_ms").is_some());
}
