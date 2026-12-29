use axum::http::{HeaderMap, HeaderValue, header::CONTENT_TYPE};

use super::{normalize_json_content_type, normalize_json_response_content_type};

#[test]
fn normalizes_json_media_type_with_utf8_charset() {
    assert_eq!(
        normalize_json_content_type("application/json"),
        Some("application/json; charset=utf-8".to_string())
    );
}

#[test]
fn keeps_non_charset_parameters_when_normalizing() {
    assert_eq!(
        normalize_json_content_type(
            "application/problem+json; profile=\"urn:problem\"; charset=iso-8859-1"
        ),
        Some("application/problem+json; profile=\"urn:problem\"; charset=utf-8".to_string())
    );
}

#[test]
fn leaves_non_json_content_type_untouched() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=iso-8859-1"),
    );

    normalize_json_response_content_type(&mut headers);

    assert_eq!(
        headers.get(CONTENT_TYPE),
        Some(&HeaderValue::from_static("text/plain; charset=iso-8859-1"))
    );
}

#[test]
fn rewrites_header_in_place_for_json_responses() {
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=latin1"),
    );

    normalize_json_response_content_type(&mut headers);

    assert_eq!(
        headers.get(CONTENT_TYPE),
        Some(&HeaderValue::from_static("application/json; charset=utf-8"))
    );
}
