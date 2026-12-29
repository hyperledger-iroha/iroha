use super::*;
use axum::http::header::CONTENT_TYPE;
use http_body_util::BodyExt as _;
#[tokio::test]
async fn kaigi_json_document_response_renders_json() {
    let payload = KaigiRelaySummaryListDto {
        total: 1,
        items: Vec::new(),
    };
    let response =
        respond_kaigi_json_document_with_format(&payload, crate::utils::ResponseFormat::Json);
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/json")
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let decoded: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(decoded["total"].as_u64(), Some(1));
}
#[tokio::test]
async fn kaigi_json_document_response_wraps_json_string_as_norito() {
    let payload = KaigiRelaySummaryListDto {
        total: 1,
        items: Vec::new(),
    };
    let response =
        respond_kaigi_json_document_with_format(&payload, crate::utils::ResponseFormat::Norito);
    assert_eq!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some(crate::utils::NORITO_MIME_TYPE)
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json: String = norito::decode_from_bytes(&bytes).unwrap();
    let decoded: norito::json::Value = norito::json::from_str(&json).unwrap();
    assert_eq!(decoded["total"].as_u64(), Some(1));
}
