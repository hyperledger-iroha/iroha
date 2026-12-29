#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Router-level test for GET /v1/sumeragi/params

#[cfg(feature = "telemetry")]
use crate::fixtures;

#[cfg(feature = "telemetry")]
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
#[cfg(feature = "telemetry")]
use http_body_util::BodyExt as _;
#[cfg(feature = "telemetry")]
use iroha_config::{
    client_api::ConfigGetDTO,
    parameters::actual::{ConfidentialGas, Root},
};
#[cfg(feature = "telemetry")]
use tower::ServiceExt as _;

#[cfg(feature = "telemetry")]
struct ToriiTestHarness {
    cfg: Root,
    app: axum::Router,
    _kiso_child: iroha_futures::supervisor::Child,
}

#[cfg(feature = "telemetry")]
fn torii_test_harness(cfg: Root) -> ToriiTestHarness {
    let (app, _state, kiso_child) = fixtures::app_with_world(
        &cfg,
        iroha_core::state::World::default(),
        fixtures::TestTelemetry::Full,
    );

    ToriiTestHarness {
        cfg,
        app,
        _kiso_child: kiso_child,
    }
}

#[cfg(feature = "telemetry")]
fn default_harness() -> ToriiTestHarness {
    torii_test_harness(iroha_torii::test_utils::mk_minimal_root_cfg())
}

#[cfg(feature = "telemetry")]
async fn collect_body(response: axum::response::Response) -> axum::body::Bytes {
    response.into_body().collect().await.unwrap().to_bytes()
}

#[cfg(feature = "telemetry")]
async fn signed_get_configuration(harness: &ToriiTestHarness) -> axum::response::Response {
    let req = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::empty())
            .unwrap(),
        &[],
    );
    harness.app.clone().oneshot(req).await.unwrap()
}

#[cfg(feature = "telemetry")]
async fn get_sumeragi_params(
    harness: &ToriiTestHarness,
    accept: Option<&'static str>,
) -> axum::response::Response {
    let mut builder = Request::builder().uri("/v1/sumeragi/params");
    if let Some(accept) = accept {
        builder = builder.header(header::ACCEPT, accept);
    }
    harness
        .app
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[cfg(feature = "telemetry")]
async fn assert_rejected_accept(
    harness: &ToriiTestHarness,
    accept: &'static str,
    expected_detail: &str,
) {
    let response = get_sumeragi_params(harness, Some(accept)).await;
    assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
    let body = collect_body(response).await;
    assert!(String::from_utf8_lossy(&body).contains(expected_detail));
}

#[cfg(feature = "telemetry")]
fn assert_content_type_starts_with(response: &axum::response::Response, expected: &str) {
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .expect("response content type");
    assert!(
        content_type.starts_with(expected),
        "expected content type prefix `{expected}`, got `{content_type}`"
    );
}

#[cfg(feature = "telemetry")]
fn assert_confidential_gas_matches(
    actual: iroha_config::client_api::ConfidentialGas,
    expected: ConfidentialGas,
) {
    assert_eq!(actual.proof_base, expected.proof_base);
    assert_eq!(actual.per_public_input, expected.per_public_input);
    assert_eq!(actual.per_proof_byte, expected.per_proof_byte);
    assert_eq!(actual.per_nullifier, expected.per_nullifier);
    assert_eq!(actual.per_commitment, expected.per_commitment);
}

#[cfg(feature = "telemetry")]
fn checked_configuration_outsider_fixture() -> iroha_crypto::KeyPair {
    iroha_crypto::KeyPair::try_random()
        .expect("generate checked Sumeragi params outsider fixture keypair")
}

#[cfg(feature = "telemetry")]
#[test]
fn configuration_outsider_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_configuration_outsider_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("fixture outsider public key has a valid algorithm");

    assert_eq!(algorithm, iroha_crypto::Algorithm::Ed25519);
}

#[cfg(feature = "telemetry")]
fn configuration_update_body(gas: ConfidentialGas) -> Vec<u8> {
    format!(
        r#"{{"logger":{{"level":"INFO","filter":null}},"confidential_gas":{{"proof_base":{},"per_public_input":{},"per_proof_byte":{},"per_nullifier":{},"per_commitment":{}}}}}"#,
        gas.proof_base,
        gas.per_public_input,
        gas.per_proof_byte,
        gas.per_nullifier,
        gas.per_commitment
    )
    .into_bytes()
}

#[cfg(feature = "telemetry")]
fn configuration_update_without_logger_body() -> Vec<u8> {
    b"{}".to_vec()
}

#[cfg(feature = "telemetry")]
fn configuration_update_with_logger_level_body(level: &str) -> Vec<u8> {
    format!(r#"{{"logger":{{"level":"{level}","filter":null}}}}"#).into_bytes()
}

#[cfg(feature = "telemetry")]
fn configuration_update_missing_per_commitment_body(gas: ConfidentialGas) -> Vec<u8> {
    format!(
        r#"{{"logger":{{"level":"INFO","filter":null}},"confidential_gas":{{"proof_base":{},"per_public_input":{},"per_proof_byte":{},"per_nullifier":{}}}}}"#,
        gas.proof_base, gas.per_public_input, gas.per_proof_byte, gas.per_nullifier
    )
    .into_bytes()
}

#[cfg(feature = "telemetry")]
fn signed_post_configuration(
    harness: &ToriiTestHarness,
    body_bytes: Vec<u8>,
    signature_body_bytes: &[u8],
    content_type: &'static str,
) -> Request<Body> {
    fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .method("POST")
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body_bytes))
            .unwrap(),
        signature_body_bytes,
    )
}

#[cfg(feature = "telemetry")]
async fn post_configuration(
    harness: &ToriiTestHarness,
    body_bytes: Vec<u8>,
    signature_body_bytes: &[u8],
    content_type: &'static str,
) -> axum::response::Response {
    let req = signed_post_configuration(harness, body_bytes, signature_body_bytes, content_type);
    harness.app.clone().oneshot(req).await.unwrap()
}

#[cfg(feature = "telemetry")]
async fn post_configuration_signed_over_body(
    harness: &ToriiTestHarness,
    body_bytes: Vec<u8>,
    content_type: &'static str,
) -> axum::response::Response {
    let signed_body = body_bytes.clone();
    post_configuration(harness, body_bytes, &signed_body, content_type).await
}

#[cfg(feature = "telemetry")]
async fn configuration_dto(harness: &ToriiTestHarness) -> ConfigGetDTO {
    let response = signed_get_configuration(harness).await;
    assert_eq!(response.status(), StatusCode::OK);
    norito::json::from_slice(&collect_body(response).await).unwrap()
}

#[cfg(feature = "telemetry")]
async fn assert_json_error(
    response: axum::response::Response,
    expected_status: StatusCode,
    expected_code: &str,
) {
    assert_eq!(response.status(), expected_status);
    let body = collect_body(response).await;
    let value: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert_eq!(
        value.get("code").and_then(norito::json::Value::as_str),
        Some(expected_code)
    );
}

#[cfg(feature = "telemetry")]
async fn assert_rejected_update_preserves_gas(harness: &ToriiTestHarness, body_bytes: Vec<u8>) {
    let initial_gas = harness.cfg.confidential.gas;
    let response =
        post_configuration_signed_over_body(harness, body_bytes, "application/json").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_confidential_gas_matches(
        configuration_dto(harness).await.confidential_gas,
        initial_gas,
    );
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_shape() {
    let harness = default_harness();

    let resp = get_sumeragi_params(&harness, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = collect_body(resp).await;
    let v: norito::json::Value = norito::json::from_slice(&body).unwrap();
    // Presence checks only (defaults come from configuration and may change)
    for k in [
        "block_time_ms",
        "commit_time_ms",
        "max_clock_drift_ms",
        "collectors_k",
        "redundant_send_r",
        "da_enabled",
        "chain_height",
    ] {
        assert!(v.get(k).is_some(), "missing key {k}");
    }
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_honors_norito_accept_header() {
    let harness = default_harness();

    let resp = get_sumeragi_params(&harness, Some("application/x-norito")).await;

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE),
        Some(&header::HeaderValue::from_static("application/x-norito"))
    );
    let body = collect_body(resp).await;
    assert!(!body.is_empty(), "Norito response body should not be empty");
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_prefers_json_when_quality_is_higher() {
    let harness = default_harness();

    let resp = get_sumeragi_params(
        &harness,
        Some("application/x-norito;q=0.2, application/json;q=0.8"),
    )
    .await;

    assert_eq!(resp.status(), StatusCode::OK);
    assert_content_type_starts_with(&resp, "application/json");
    let body = collect_body(resp).await;
    let v: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert!(v.get("block_time_ms").is_some());
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_prefers_norito_on_equal_quality() {
    let harness = default_harness();

    let resp = get_sumeragi_params(
        &harness,
        Some("application/json;q=0.5, application/x-norito;q=0.5"),
    )
    .await;

    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE),
        Some(&header::HeaderValue::from_static("application/x-norito"))
    );
    let body = collect_body(resp).await;
    assert!(!body.is_empty(), "Norito response body should not be empty");
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_treats_wildcard_accept_as_json() {
    let harness = default_harness();

    let resp = get_sumeragi_params(&harness, Some("*/*")).await;

    assert_eq!(resp.status(), StatusCode::OK);
    assert_content_type_starts_with(&resp, "application/json");
    let body = collect_body(resp).await;
    let v: norito::json::Value = norito::json::from_slice(&body).unwrap();
    assert!(v.get("commit_time_ms").is_some());
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_rejects_zero_quality_supported_formats() {
    let harness = default_harness();

    assert_rejected_accept(
        &harness,
        "application/json;q=0, application/x-norito;q=0",
        "unsupported Accept header",
    )
    .await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_rejects_invalid_accept_quality() {
    let harness = default_harness();

    assert_rejected_accept(&harness, "application/json;q=bogus", "invalid q-value").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn sumeragi_params_endpoint_rejects_unsupported_accept_header() {
    let harness = default_harness();

    assert_rejected_accept(&harness, "text/plain", "unsupported Accept header").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_includes_confidential_gas() {
    let harness = default_harness();

    let resp = signed_get_configuration(&harness).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = collect_body(resp).await;
    let v: norito::json::Value = norito::json::from_slice(&body).unwrap();
    let gas = v
        .get("confidential_gas")
        .and_then(|value| value.as_object())
        .expect("confidential_gas JSON object present");
    for key in [
        "proof_base",
        "per_public_input",
        "per_proof_byte",
        "per_nullifier",
        "per_commitment",
    ] {
        assert!(gas.get(key).is_some(), "confidential_gas missing key {key}");
    }
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_unsigned_requests() {
    let harness = default_harness();

    let resp = harness
        .app
        .oneshot(
            Request::builder()
                .uri(iroha_torii_shared::uri::CONFIGURATION)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_json_error(resp, StatusCode::UNAUTHORIZED, "operator_signature_missing").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_replayed_operator_signature() {
    let harness = default_harness();
    let signed = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::empty())
            .unwrap(),
        &[],
    );
    let replay_headers = signed.headers().clone();

    let first = harness.app.clone().oneshot(signed).await.unwrap();
    assert_eq!(first.status(), StatusCode::OK);

    let mut replay = Request::builder()
        .uri(iroha_torii_shared::uri::CONFIGURATION)
        .body(Body::empty())
        .unwrap();
    *replay.headers_mut() = replay_headers;
    let resp = harness.app.clone().oneshot(replay).await.unwrap();

    assert_json_error(resp, StatusCode::UNAUTHORIZED, "operator_signature_replay").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_non_node_operator_key() {
    let harness = default_harness();
    let outsider = checked_configuration_outsider_fixture();
    let req = fixtures::operator_signed_request(
        &outsider,
        Request::builder()
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::empty())
            .unwrap(),
        &[],
    );

    let resp = harness.app.clone().oneshot(req).await.unwrap();

    assert_json_error(resp, StatusCode::FORBIDDEN, "operator_key_not_allowed").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_invalid_operator_timestamp_header() {
    let harness = default_harness();
    let mut req = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::empty())
            .unwrap(),
        &[],
    );
    req.headers_mut().insert(
        "x-iroha-operator-timestamp-ms",
        "not-a-number".parse().unwrap(),
    );

    let resp = harness.app.clone().oneshot(req).await.unwrap();

    assert_json_error(resp, StatusCode::BAD_REQUEST, "operator_signature_invalid").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_accepts_query_when_signature_covers_query() {
    let harness = default_harness();
    let req = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri("/v1/configuration?view=full")
            .body(Body::empty())
            .unwrap(),
        &[],
    );

    let resp = harness.app.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = collect_body(resp).await;
    let dto: ConfigGetDTO = norito::json::from_slice(&body).unwrap();
    assert_confidential_gas_matches(dto.confidential_gas, harness.cfg.confidential.gas);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_signature_bound_to_different_query() {
    let harness = default_harness();
    let signed = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::empty())
            .unwrap(),
        &[],
    );
    let mut mismatched = Request::builder()
        .uri("/v1/configuration?view=full")
        .body(Body::empty())
        .unwrap();
    *mismatched.headers_mut() = signed.headers().clone();

    let resp = harness.app.clone().oneshot(mismatched).await.unwrap();

    assert_json_error(resp, StatusCode::UNAUTHORIZED, "operator_signature_bad").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_signature_bound_to_different_method() {
    let harness = default_harness();
    let signed = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::empty())
            .unwrap(),
        &[],
    );
    let mut mismatched = Request::builder()
        .method("POST")
        .uri(iroha_torii_shared::uri::CONFIGURATION)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .unwrap();
    *mismatched.headers_mut() = signed.headers().clone();

    let resp = harness.app.clone().oneshot(mismatched).await.unwrap();

    assert_json_error(resp, StatusCode::UNAUTHORIZED, "operator_signature_bad").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_unversioned_path_is_not_registered() {
    let harness = default_harness();
    let req = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .uri("/configuration")
            .body(Body::empty())
            .unwrap(),
        &[],
    );

    let resp = harness.app.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_uses_configured_confidential_gas_values() {
    let mut cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    cfg.confidential.gas = ConfidentialGas {
        proof_base: 11,
        per_public_input: 22,
        per_proof_byte: 33,
        per_nullifier: 44,
        per_commitment: 55,
    };
    let expected = cfg.confidential.gas;
    let harness = torii_test_harness(cfg);

    let resp = signed_get_configuration(&harness).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_content_type_starts_with(&resp, "application/json");
    let body = collect_body(resp).await;
    let dto: ConfigGetDTO = norito::json::from_slice(&body).unwrap();

    assert_confidential_gas_matches(dto.confidential_gas, expected);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_confidential_gas_update_via_post() {
    let harness = default_harness();
    assert_rejected_update_preserves_gas(
        &harness,
        configuration_update_body(ConfidentialGas {
            proof_base: 101,
            per_public_input: 202,
            per_proof_byte: 303,
            per_nullifier: 404,
            per_commitment: 505,
        }),
    )
    .await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_accepts_vendor_json_content_type() {
    let harness = default_harness();
    let resp = post_configuration_signed_over_body(
        &harness,
        configuration_update_with_logger_level_body("DEBUG"),
        "application/merge-patch+json",
    )
    .await;
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    assert_eq!(
        configuration_dto(&harness).await.logger.level,
        iroha_data_model::Level::DEBUG
    );
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_accepts_json_update_without_content_type() {
    let harness = default_harness();
    let body_bytes = configuration_update_with_logger_level_body("DEBUG");
    let req = fixtures::operator_signed_request(
        &harness.cfg.common.key_pair,
        Request::builder()
            .method("POST")
            .uri(iroha_torii_shared::uri::CONFIGURATION)
            .body(Body::from(body_bytes.clone()))
            .unwrap(),
        &body_bytes,
    );

    let resp = harness.app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);

    assert_eq!(
        configuration_dto(&harness).await.logger.level,
        iroha_data_model::Level::DEBUG
    );
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_post_body_tampering() {
    let harness = default_harness();
    let signed = configuration_update_with_logger_level_body("INFO");
    let tampered = configuration_update_with_logger_level_body("DEBUG");
    let resp = post_configuration(&harness, tampered, &signed, "application/json").await;

    assert_json_error(resp, StatusCode::UNAUTHORIZED, "operator_signature_bad").await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_signed_non_json_content_type() {
    let harness = default_harness();
    let resp = post_configuration_signed_over_body(
        &harness,
        configuration_update_with_logger_level_body("INFO"),
        "text/plain",
    )
    .await;

    assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_update_without_required_logger() {
    let harness = default_harness();
    assert_rejected_update_preserves_gas(&harness, configuration_update_without_logger_body())
        .await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_invalid_logger_level_and_preserves_gas() {
    let harness = default_harness();
    assert_rejected_update_preserves_gas(
        &harness,
        configuration_update_with_logger_level_body("VERBOSE"),
    )
    .await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_incomplete_confidential_gas_and_preserves_state() {
    let harness = default_harness();
    assert_rejected_update_preserves_gas(
        &harness,
        configuration_update_missing_per_commitment_body(ConfidentialGas {
            proof_base: 31,
            per_public_input: 32,
            per_proof_byte: 33,
            per_nullifier: 34,
            per_commitment: 35,
        }),
    )
    .await;
}

#[cfg(feature = "telemetry")]
#[tokio::test]
async fn configuration_endpoint_rejects_malformed_json_update() {
    let harness = default_harness();
    assert_rejected_update_preserves_gas(&harness, b"{".to_vec()).await;
}
