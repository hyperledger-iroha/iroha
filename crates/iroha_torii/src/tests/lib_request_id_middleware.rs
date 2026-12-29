use std::collections::HashSet;

use axum::{
    Router,
    body::Body,
    http::{HeaderValue, Request, StatusCode},
    routing::get,
};
use tower::ServiceExt as _;

use super::*;

fn request_id(response: &axum::response::Response) -> &str {
    response
        .headers()
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .expect("response request id")
}

fn assert_server_generated(request_id: &str) {
    assert_eq!(request_id.len(), 64);
    assert!(
        request_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
}

#[tokio::test]
async fn preserves_valid_client_request_id_on_response() {
    let router = Router::new()
        .route("/ok", get(|| async { StatusCode::NO_CONTENT }))
        .layer(axum::middleware::from_fn(attach_request_id));
    let response = router
        .oneshot(
            Request::builder()
                .uri("/ok")
                .header(REQUEST_ID_HEADER, "client-request_42")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(request_id(&response), "client-request_42");
}

#[tokio::test]
async fn replaces_combined_control_and_overlength_request_ids() {
    let router = Router::new()
        .route("/ok", get(|| async { StatusCode::NO_CONTENT }))
        .layer(axum::middleware::from_fn(attach_request_id));
    let mut ids = Vec::new();
    let overlong = "x".repeat(MAX_REQUEST_ID_LENGTH + 1);
    for supplied in [
        HeaderValue::from_static("contains spaces"),
        HeaderValue::from_static("first,second"),
        HeaderValue::from_bytes(b"client\tid").expect("horizontal tab header"),
        HeaderValue::from_str(&overlong).expect("overlength header"),
    ] {
        let mut request = Request::builder()
            .uri("/ok")
            .body(Body::empty())
            .expect("request");
        request.headers_mut().insert(REQUEST_ID_HEADER, supplied);
        let response = router.clone().oneshot(request).await.expect("response");
        let generated = request_id(&response).to_owned();
        assert_server_generated(&generated);
        ids.push(generated);
    }
    let unique = ids.iter().collect::<HashSet<_>>();
    assert_eq!(unique.len(), ids.len());
}

#[tokio::test]
async fn repeated_valid_request_id_fields_are_replaced_not_ambiguously_echoed() {
    let router = Router::new()
        .route("/ok", get(|| async { StatusCode::NO_CONTENT }))
        .layer(axum::middleware::from_fn(attach_request_id));
    let mut request = Request::builder()
        .uri("/ok")
        .body(Body::empty())
        .expect("request");
    request.headers_mut().append(
        REQUEST_ID_HEADER,
        HeaderValue::from_static("first-valid-id"),
    );
    request.headers_mut().append(
        REQUEST_ID_HEADER,
        HeaderValue::from_static("second-valid-id"),
    );

    let response = router.oneshot(request).await.expect("response");
    let generated = request_id(&response);
    assert_server_generated(generated);
    assert_ne!(generated, "first-valid-id");
    assert_ne!(generated, "second-valid-id");
}
