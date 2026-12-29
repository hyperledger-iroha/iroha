use super::*;
use http_body_util::BodyExt as _;
#[tokio::test]
async fn nts_now_returns_expected_keys() {
    let resp = handle_time_now().await.into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let (parts, body) = resp.into_parts();
    let content_type = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(content_type.contains("application/json"));
    let bytes = body.collect().await.unwrap().to_bytes();
    let val: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert!(val.get("now").is_some());
    assert!(val.get("offset_ms").is_some());
    assert!(val.get("confidence_ms").is_some());
    assert!(val.get("sample_count").is_some());
    assert!(val.get("peer_count").is_some());
    assert!(matches!(
        val.get("enforcement_mode").and_then(|value| value.as_str()),
        Some("warn" | "reject")
    ));
    assert!(val.get("fallback").is_some());
    assert!(val.get("health").is_some());
}
#[tokio::test]
async fn nts_status_returns_expected_keys() {
    let resp = handle_time_status().await.into_response();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let (parts, body) = resp.into_parts();
    let content_type = parts
        .headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(content_type.contains("application/json"));
    let bytes = body.collect().await.unwrap().to_bytes();
    let val: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert!(val.get("peers").is_some());
    assert!(val.get("samples_used").is_some());
    assert!(val.get("offset_ms").is_some());
    assert!(val.get("confidence_ms").is_some());
    assert!(matches!(
        val.get("enforcement_mode").and_then(|value| value.as_str()),
        Some("warn" | "reject")
    ));
    assert!(val.get("fallback").is_some());
    assert!(val.get("health").is_some());
    assert!(val.get("samples").is_some());
    assert!(val.get("note").is_some());
}
