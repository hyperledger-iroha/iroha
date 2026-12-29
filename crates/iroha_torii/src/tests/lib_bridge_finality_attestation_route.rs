use super::*;

#[test]
fn challenge_header_is_exact_nonzero_lowercase_hex() {
    let raw = [0xAB; 32];
    let canonical = hex::encode(raw);
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        BRIDGE_FINALITY_CHALLENGE_HEADER,
        axum::http::HeaderValue::from_str(&canonical).expect("canonical header"),
    );
    assert_eq!(bridge_finality_challenge(&headers).expect("challenge"), raw);

    for hostile in [
        canonical.to_ascii_uppercase(),
        "00".repeat(32),
        "ab".repeat(31),
        format!("{}g", "ab".repeat(31)),
    ] {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            BRIDGE_FINALITY_CHALLENGE_HEADER,
            axum::http::HeaderValue::from_str(&hostile).expect("ASCII hostile header"),
        );
        assert!(bridge_finality_challenge(&headers).is_err(), "{hostile}");
    }
    assert!(bridge_finality_challenge(&axum::http::HeaderMap::new()).is_err());

    let mut duplicated = axum::http::HeaderMap::new();
    let value = axum::http::HeaderValue::from_str(&canonical).expect("canonical header");
    duplicated.append(BRIDGE_FINALITY_CHALLENGE_HEADER, value.clone());
    duplicated.append(BRIDGE_FINALITY_CHALLENGE_HEADER, value);
    assert!(bridge_finality_challenge(&duplicated).is_err());
}

#[test]
fn attestation_responses_are_never_cacheable_and_vary_by_challenge() {
    let mut response = axum::response::Response::new(axum::body::Body::empty());
    protect_bridge_finality_attestation_response(&mut response);
    assert_eq!(
        header_text(response.headers(), axum::http::header::CACHE_CONTROL),
        Some("no-store")
    );
    assert_eq!(
        header_text(response.headers(), axum::http::header::VARY),
        Some("X-Iroha-Finality-Challenge, Accept")
    );

    let propagated_error = query_conversion_error("invalid challenge");
    let response = finalize_bridge_finality_attestation_response(Err(propagated_error));
    assert_eq!(
        header_text(response.headers(), axum::http::header::CACHE_CONTROL),
        Some("no-store")
    );
    assert_eq!(
        header_text(response.headers(), axum::http::header::VARY),
        Some("X-Iroha-Finality-Challenge, Accept")
    );
}
