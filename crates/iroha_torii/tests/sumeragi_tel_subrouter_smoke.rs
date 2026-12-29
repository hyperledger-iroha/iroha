#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Smoke test that Torii exposes telemetry-gated Sumeragi routes via the merged sub-router.
#![cfg(feature = "telemetry")]

use axum::{extract::ConnectInfo, http::Request};
use http::StatusCode;
use iroha_core::state::World;
use tower::ServiceExt as _;

use crate::fixtures;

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

#[tokio::test]
async fn sumeragi_tel_subrouter_exposes_endpoints() {
    // Minimal Torii setup with telemetry enabled
    let cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let (app, _state, _child) =
        fixtures::app_with_world(&cfg, World::default(), fixtures::TestTelemetry::Full);

    for uri in ["/v1/sumeragi/pacemaker", "/v1/sumeragi/phases"] {
        let resp = app
            .clone()
            .oneshot(signed_loopback_get(&cfg, uri))
            .await
            .unwrap();
        assert!(matches!(
            resp.status(),
            StatusCode::OK | StatusCode::TOO_MANY_REQUESTS
        ));
    }

    for retired in [
        "/v1/sumeragi/rbc",
        "/v1/sumeragi/rbc/delivered/0/0",
        "/v1/sumeragi/rbc/sessions",
        "/v1/sumeragi/rbc/sample",
        "/v1/sumeragi/collectors",
    ] {
        let response = app
            .clone()
            .oneshot(signed_loopback_get(&cfg, retired))
            .await
            .expect("retired route response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{retired}");
    }
}
