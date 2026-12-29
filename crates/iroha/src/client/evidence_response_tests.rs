//! Tests for the `client` module's evidence response tests surface.

use http::Response as HttpResponse;
use norito::json::Value;

use super::*;

#[test]
fn build_evidence_request_body_serializes_hex_field() {
    let body = Client::build_evidence_request_body("deadbeef").expect("body");
    let value: Value = norito::json::from_slice(&body).expect("valid json");
    let map = value.as_object().expect("payload encoded as JSON object");
    let field = map.get("evidence_hex").expect("field present");
    match field {
        Value::String(s) => assert_eq!(s, "deadbeef"),
        _ => panic!("expected string field for evidence_hex, got {field:?}"),
    }
}

#[test]
fn parse_evidence_post_response_returns_status_map_for_empty_body() {
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .body(Vec::new())
        .unwrap();
    let json = Client::parse_evidence_post_response(&response).expect("success");
    let map = json.as_object().expect("status payload is object");
    match map.get("status") {
        Some(Value::Number(num)) if num.as_u64() == Some(200) => {}
        other => panic!("unexpected status payload: {other:?}"),
    }
}

#[test]
fn parse_evidence_post_response_decodes_json_body() {
    let mut payload = norito::json::Map::new();
    payload.insert("ok".to_owned(), Value::Bool(true));
    let body = norito::json::to_vec(&Value::from(payload.clone())).unwrap();
    let response = HttpResponse::builder()
        .status(StatusCode::ACCEPTED)
        .body(body)
        .unwrap();
    let json = Client::parse_evidence_post_response(&response).expect("success");
    assert_eq!(json.as_object(), Some(&payload));
}

#[test]
fn parse_evidence_post_response_errors_on_unexpected_status() {
    let response = HttpResponse::builder()
        .status(StatusCode::BAD_REQUEST)
        .body(b"nope".to_vec())
        .unwrap();
    assert!(Client::parse_evidence_post_response(&response).is_err());
}

#[test]
fn parse_json_ok_response_returns_decoded_value() {
    let mut payload = norito::json::Map::new();
    payload.insert("count".to_owned(), Value::from(42u64));
    let body = norito::json::to_vec(&Value::from(payload.clone())).unwrap();
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .body(body)
        .unwrap();
    let json =
        Client::parse_json_ok_response(&response, "context").expect("expected successful parse");
    assert_eq!(json.as_object(), Some(&payload));
}

#[test]
fn parse_json_ok_response_errors_on_non_ok_status() {
    let response = HttpResponse::builder()
        .status(StatusCode::FORBIDDEN)
        .body(b"denied".to_vec())
        .unwrap();
    assert!(Client::parse_json_ok_response(&response, "context").is_err());
}

#[test]
fn parse_json_ok_response_non_ok_error_includes_status_context_and_body() {
    let response = HttpResponse::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .body(b"slow down".to_vec())
        .unwrap();
    let err = Client::parse_json_ok_response(&response, "context")
        .expect_err("non-OK response must fail");
    let message = err.to_string();
    assert!(message.contains("context"), "missing context: {message}");
    assert!(message.contains("429"), "missing status: {message}");
    assert!(message.contains("slow down"), "missing body: {message}");
}

#[test]
fn parse_json_ok_response_rejects_malformed_ok_payload() {
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .body(br#"{"count":"#.to_vec())
        .unwrap();
    let err = Client::parse_json_ok_response(&response, "context")
        .expect_err("malformed JSON body must fail even with HTTP 200");
    let message = err.to_string();
    assert!(message.contains("context"), "missing context: {message}");
    assert!(
        message.contains("failed to decode JSON payload"),
        "unexpected error: {message}"
    );
}

#[test]
fn parse_json_ok_response_rejects_duplicate_object_keys() {
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .body(br#"{"count":1,"count":2}"#.to_vec())
        .unwrap();
    let err = Client::parse_json_ok_response(&response, "context")
        .expect_err("duplicate JSON object keys must fail closed");
    let message = err.to_string();
    assert!(message.contains("context"), "missing context: {message}");
    assert!(
        message.contains("failed to decode JSON payload"),
        "unexpected error: {message}"
    );
}

#[test]
fn parse_json_ok_response_rejects_trailing_payload_after_valid_json() {
    let response = HttpResponse::builder()
        .status(StatusCode::OK)
        .body(br#"{"count":1}{"injected":true}"#.to_vec())
        .unwrap();
    let err = Client::parse_json_ok_response(&response, "context")
        .expect_err("trailing JSON payload must fail closed");
    let message = err.to_string();
    assert!(message.contains("context"), "missing context: {message}");
    assert!(
        message.contains("failed to decode JSON payload"),
        "unexpected error: {message}"
    );
}
