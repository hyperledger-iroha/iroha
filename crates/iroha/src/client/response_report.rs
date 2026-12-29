//! Tests for the `client` module's response report surface.

use super::*;

#[test]
fn json_media_types_are_limited_to_application_types() {
    assert!(Client::is_json_content_type("application/json"));
    assert!(Client::is_json_content_type(
        "application/problem+json; charset=utf-8"
    ));
    assert!(!Client::is_json_content_type("text/json"));
    assert!(!Client::is_json_content_type("text/problem+json"));
}

#[test]
fn json_error_decoder_rejects_retired_text_json_alias() {
    let envelope = ErrorEnvelope::new("request_invalid", "invalid request");
    let body = norito::json::to_vec(&envelope).expect("encode JSON error envelope");
    let supported = Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header(http::header::CONTENT_TYPE, "application/problem+json")
        .body(body.clone())
        .expect("supported response");
    let retired = Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header(http::header::CONTENT_TYPE, "text/json")
        .body(body)
        .expect("retired response");

    assert!(decode_json_error_body(&supported).is_some());
    assert!(decode_json_error_body(&retired).is_none());
}

#[test]
fn with_msg_returns_err_on_non_utf8_body() {
    let response = Response::builder()
        .status(StatusCode::OK)
        .body(vec![0xff])
        .unwrap();
    assert!(ResponseReport::with_msg("test", &response).is_err());
}

#[test]
fn with_msg_decodes_norito_error_envelope() {
    let envelope = ErrorEnvelope::new("queue_error", "transaction already committed");
    let body = to_bytes(&envelope).expect("encode error envelope");
    let response = Response::builder()
        .status(StatusCode::CONFLICT)
        .header(http::header::CONTENT_TYPE, APPLICATION_NORITO)
        .body(body)
        .unwrap();
    let report = match ResponseReport::with_msg("Unexpected transaction response", &response) {
        Ok(report) => report,
        Err(err) => panic!("expected norito decode, got error: {}", err.0),
    };
    let text = report.0.to_string();
    assert!(text.contains("queue_error"));
    assert!(text.contains("transaction already committed"));
}

#[test]
fn with_msg_does_not_decode_norito_envelope_with_json_content_type() {
    let envelope = ErrorEnvelope::new("queue_error", "transaction already committed");
    let body = to_bytes(&envelope).expect("encode error envelope");
    let response = Response::builder()
        .status(StatusCode::CONFLICT)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(body)
        .unwrap();

    assert!(
        ResponseReport::with_msg("Unexpected transaction response", &response).is_err(),
        "binary Norito error envelopes must only be decoded for Norito content types"
    );
}

#[test]
fn with_msg_decodes_shared_error_envelope_queue_details() {
    let envelope = ErrorEnvelope::new("queue_full", "transaction queue is at capacity")
        .with_details(iroha_torii_shared::ErrorDetails {
            reject_code: Some("PRTRY:QUEUE_FULL".to_owned()),
            queue: Some(iroha_torii_shared::QueueErrorSnapshot {
                state: "saturated".to_owned(),
                queued: 24,
                capacity: 24,
                saturated: true,
            }),
            retry_after_seconds: Some(1),
            ..Default::default()
        });
    let body = to_bytes(&envelope).expect("encode queue error envelope");
    let response = Response::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .header(http::header::CONTENT_TYPE, APPLICATION_NORITO)
        .body(body)
        .unwrap();
    let report = match ResponseReport::with_msg("Unexpected transaction response", &response) {
        Ok(report) => report,
        Err(err) => panic!("expected queue envelope decode, got error: {}", err.0),
    };
    let text = report.0.to_string();
    assert!(text.contains("PRTRY:QUEUE_FULL"));
    assert!(text.contains("queue_full"));
    assert!(text.contains("queued=24/24"));
    assert!(text.contains("retry_after_seconds=1"));
    assert!(text.contains("transaction queue is at capacity"));
}

#[test]
fn with_msg_decodes_shared_error_envelope_axt_details_without_reject_code() {
    let envelope = ErrorEnvelope::new("axt_rejected", "AXT policy rejected the transaction")
        .with_details(iroha_torii_shared::ErrorDetails {
            reject_code: None,
            queue: None,
            retry_after_seconds: None,
            endpoint: Some("/v1/pipeline/transactions".to_owned()),
            axt: Some(iroha_torii_shared::AxtErrorDetails {
                code: Some("AXT_RULE_DENIED".to_owned()),
                reason: Some("rule denied".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        });
    let body = to_bytes(&envelope).expect("encode axt error envelope");
    let response = Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .header(http::header::CONTENT_TYPE, APPLICATION_NORITO)
        .body(body)
        .unwrap();
    let report = match ResponseReport::with_msg("Unexpected transaction response", &response) {
        Ok(report) => report,
        Err(err) => panic!("expected axt envelope decode, got error: {}", err.0),
    };
    let text = report.0.to_string();
    assert!(text.contains("axt_rejected"));
    assert!(text.contains("AXT policy rejected the transaction"));
    assert!(text.contains("endpoint=/v1/pipeline/transactions"));
    assert!(text.contains("axt_code=AXT_RULE_DENIED"));
    assert!(!text.contains("reject_code="));
}

#[test]
fn with_msg_reports_route_diagnostics_headers() {
    let response = Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .header("x-iroha-reject-code", "route_unavailable")
        .header("x-iroha-route-lane-id", "2")
        .header("x-iroha-route-dataspace-id", "10")
        .header(
            "x-iroha-route-unavailable-reason",
            "authoritative_peers_offline",
        )
        .header("x-iroha-fanout-routes-attempted", "3")
        .header("x-iroha-fanout-routes-succeeded", "1")
        .body(b"route unavailable".to_vec())
        .unwrap();

    let report = match ResponseReport::with_msg("Unexpected transaction response", &response) {
        Ok(report) => report,
        Err(err) => panic!("expected utf-8 response report, got error: {}", err.0),
    };
    let text = report.0.to_string();

    assert!(text.contains("reject code: route_unavailable"));
    assert!(text.contains("route lane: 2"));
    assert!(text.contains("route dataspace: 10"));
    assert!(text.contains("route unavailable reason: authoritative_peers_offline"));
    assert!(text.contains("fanout attempted: 3"));
    assert!(text.contains("fanout succeeded: 1"));
}
