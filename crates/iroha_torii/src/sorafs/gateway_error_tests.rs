//! Exercise gateway denial producers through the production typed HTTP error boundary.

use super::*;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, header},
    routing::get,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt as _;

async fn through_boundary(
    response: Response,
    accept: &str,
) -> (StatusCode, HeaderMap, ErrorEnvelope) {
    let response = Arc::new(Mutex::new(Some(response)));
    let app = Router::new()
        .route(
            "/sorafs/cid/content/payload.bin",
            get(move || {
                let response = response
                    .lock()
                    .expect("response lock")
                    .take()
                    .expect("one request");
                async move { response }
            }),
        )
        .layer(axum::middleware::from_fn(
            crate::enforce_typed_error_contract,
        ));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/sorafs/cid/content/payload.bin")
                .header(header::ACCEPT, accept)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("HTTP response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 65_536)
        .await
        .expect("bounded body");
    let envelope = if accept == "application/json" {
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        norito::json::from_slice(&bytes).expect("canonical JSON error envelope")
    } else {
        assert_eq!(
            headers[header::CONTENT_TYPE],
            crate::utils::NORITO_MIME_TYPE
        );
        norito::decode_from_bytes(&bytes).expect("canonical Norito error envelope")
    };
    (status, headers, envelope)
}

#[tokio::test]
async fn quarantine_error_survives_http_boundary_in_both_formats() {
    for accept in ["application/json", crate::utils::NORITO_MIME_TYPE] {
        let (status, headers, error) = through_boundary(payload_quarantined(), accept).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error.code(), "sorafs_payload_quarantined");
        assert_eq!(
            error.message(),
            "manifest payload is quarantined pending verified repair"
        );
        let details = error.details.expect("bounded retry metadata");
        assert_eq!(details.retry_after_seconds, Some(1));
        assert!(details.actual.is_none());
        assert!(details.field.is_none());
        assert_eq!(headers[RETRY_AFTER], "1");
    }
    // A generic or legacy 503 must never be mistaken for authenticated quarantine.
    let response = (
        StatusCode::SERVICE_UNAVAILABLE,
        JsonBody(crate::json_object(vec![crate::json_entry(
            "error",
            "manifest payload is quarantined pending verified repair",
        )])),
    )
        .into_response();
    let (_, _, legacy) = through_boundary(response, "application/json").await;
    assert_eq!(legacy.code(), "service_unavailable");
    assert_ne!(
        legacy.message(),
        "manifest payload is quarantined pending verified repair"
    );
}

#[tokio::test]
async fn provider_admission_errors_keep_exact_identity_through_http_boundary() {
    let provider = [0xAB; 32];
    for accept in ["application/json", crate::utils::NORITO_MIME_TYPE] {
        for (response, status, code, message) in [
            (
                policy_violation(PolicyViolation::ProviderNotAdmitted {
                    provider_id: provider,
                }),
                StatusCode::PRECONDITION_FAILED,
                "provider_not_admitted",
                "provider is not admitted according to governance records".to_owned(),
            ),
            (
                provider_admission_missing(provider),
                StatusCode::BAD_REQUEST,
                "provider_admission_missing",
                format!(
                    "no admission envelope registered for provider {}",
                    hex::encode(provider)
                ),
            ),
        ] {
            let (actual_status, _, error) = through_boundary(response, accept).await;
            assert_eq!(actual_status, status);
            assert_eq!(error.code(), code);
            assert_eq!(error.message(), message);
            let details = error.details.expect("exact provider identity");
            assert_eq!(details.field.as_deref(), Some("provider_id_hex"));
            assert_eq!(details.actual, Some(hex::encode(provider)));
        }
    }
}

#[tokio::test]
async fn policy_and_throttle_errors_keep_status_and_retry_contract_through_http_boundary() {
    for accept in ["application/json", crate::utils::NORITO_MIME_TYPE] {
        for (violation, status, code, retry) in [
            (
                PolicyViolation::ManifestEnvelopeMissing,
                StatusCode::PRECONDITION_REQUIRED,
                "manifest_envelope_required",
                None,
            ),
            (
                PolicyViolation::MissingProviderId,
                StatusCode::PRECONDITION_REQUIRED,
                "provider_id_missing",
                None,
            ),
            (
                PolicyViolation::AdmissionUnavailable,
                StatusCode::SERVICE_UNAVAILABLE,
                "admission_unavailable",
                // The HTTP boundary supplies the default when the producer has no retry hint.
                Some(1),
            ),
            (
                PolicyViolation::RateLimited(RateLimitError::Limited {
                    retry_after: Duration::from_secs(7),
                }),
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                Some(7),
            ),
            (
                PolicyViolation::RateLimited(RateLimitError::Limited {
                    retry_after: Duration::from_millis(1_500),
                }),
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                Some(2),
            ),
            (
                PolicyViolation::RateLimited(RateLimitError::Limited {
                    retry_after: Duration::new(1, 1),
                }),
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                Some(2),
            ),
            (
                PolicyViolation::RateLimited(RateLimitError::Limited {
                    retry_after: Duration::ZERO,
                }),
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                Some(1),
            ),
            (
                PolicyViolation::RateLimited(RateLimitError::Banned {
                    retry_after: Some(Duration::from_secs(9)),
                }),
                StatusCode::TOO_MANY_REQUESTS,
                "temporarily_banned",
                Some(9),
            ),
            (
                PolicyViolation::RateLimited(RateLimitError::Banned { retry_after: None }),
                StatusCode::TOO_MANY_REQUESTS,
                "temporarily_banned",
                Some(1),
            ),
        ] {
            let (actual_status, headers, error) =
                through_boundary(policy_violation(violation), accept).await;
            assert_eq!(actual_status, status);
            assert_eq!(error.code(), code);
            assert_eq!(
                error
                    .details
                    .as_ref()
                    .and_then(|details| details.retry_after_seconds),
                retry,
                "typed retry hint for {code} ({accept})"
            );
            assert_eq!(
                headers
                    .get(RETRY_AFTER)
                    .map(|value| value.to_str().unwrap().to_owned()),
                retry.map(|value| value.to_string()),
                "Retry-After for {code} ({accept})"
            );
        }
    }
}

#[tokio::test]
async fn compliance_errors_keep_exact_source_and_catalog_through_http_boundary() {
    for accept in ["application/json", crate::utils::NORITO_MIME_TYPE] {
        for source in ["baseline", "legal_safety_hold"] {
            let (status, headers, error) =
                through_boundary(compliance_denied(source, [0xAC; 32]), accept).await;
            assert_eq!(status, StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS);
            assert_eq!(error.code(), "gateway_compliance_denied");
            let details = error.details.expect("governed denial evidence");
            assert_eq!(details.layer.as_deref(), Some("gateway_compliance"));
            assert_eq!(details.reject_code.as_deref(), Some(source));
            assert_eq!(details.field.as_deref(), Some("catalog_digest_hex"));
            assert_eq!(details.actual, Some(hex::encode([0xAC; 32])));
            assert_eq!(details.retry_after_seconds, None);
            assert!(!headers.contains_key(RETRY_AFTER));
            assert_eq!(headers[CACHE_CONTROL], "private, no-store, max-age=0");
        }
        let (status, headers, error) = through_boundary(compliance_unavailable(), accept).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error.code(), "gateway_compliance_unavailable");
        assert_eq!(
            error.message(),
            "the governed gateway compliance serving policy is unavailable"
        );
        assert_eq!(error.details.unwrap().retry_after_seconds, Some(1));
        assert_eq!(headers[RETRY_AFTER], "1");
        assert_eq!(headers[CACHE_CONTROL], "private, no-store, max-age=0");
    }
}
