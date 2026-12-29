use axum::http::{HeaderMap, HeaderName, StatusCode, header};

use super::{connect_remote_ip_from_headers, parse_connect_ws_query, resolve_connect_ws_token};

#[test]
fn connect_query_rejects_token_param() {
    let err = parse_connect_ws_query(Some("sid=abc&role=app&token=deadbeef"))
        .expect_err("token param should be rejected");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn connect_query_rejects_invalid_role() {
    let err = parse_connect_ws_query(Some("sid=abc&role=operator"))
        .expect_err("invalid role should be rejected");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn connect_query_accepts_case_insensitive_role() {
    let ok = parse_connect_ws_query(Some("sid=abc&role=Wallet"))
        .expect("case-insensitive role should be accepted");
    assert_eq!(ok.role, "wallet");
}

#[test]
fn resolve_connect_ws_token_requires_headers() {
    let headers = HeaderMap::new();
    let err = resolve_connect_ws_token(&headers).expect_err("missing token should fail");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn resolve_connect_ws_token_accepts_bearer() {
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, "Bearer test-token".parse().unwrap());
    let token = resolve_connect_ws_token(&headers).expect("bearer token ok");
    assert_eq!(token.token, "test-token");
    assert!(token.protocol.is_none());
}

#[test]
fn connect_remote_ip_requires_injected_header() {
    let headers = HeaderMap::new();
    let err = connect_remote_ip_from_headers(&headers).expect_err("missing remote addr");
    assert_eq!(err, "connect: remote addr unavailable");
}

#[test]
fn connect_remote_ip_accepts_valid_injected_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static(crate::limits::REMOTE_ADDR_HEADER),
        "203.0.113.7".parse().unwrap(),
    );
    let ip = connect_remote_ip_from_headers(&headers).expect("remote addr");
    assert_eq!(ip.to_string(), "203.0.113.7");
}

#[test]
fn connect_remote_ip_rejects_invalid_injected_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static(crate::limits::REMOTE_ADDR_HEADER),
        "not-an-ip".parse().unwrap(),
    );
    let err = connect_remote_ip_from_headers(&headers).expect_err("invalid remote addr");
    assert_eq!(err, "connect: remote addr unavailable");
}
