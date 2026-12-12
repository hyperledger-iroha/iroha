//! Canonical public gateway errors shared by application and public-only Torii routes.
//!
//! Produce the typed envelope before the global HTTP boundary; ad-hoc JSON would
//! otherwise lose its exact denial reason during error sanitization.

use axum::{
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{CACHE_CONTROL, RETRY_AFTER},
    },
    response::{IntoResponse, Response},
};
use iroha_torii_shared::{ErrorDetails, ErrorEnvelope};

use super::gateway::{PolicyViolation, RateLimitError};
use crate::JsonBody;

/// Refuse bytes from a quarantined payload without exposing manifest metadata.
pub(crate) fn payload_quarantined() -> Response {
    crate::utils::respond_with_status_and_format(
        StatusCode::SERVICE_UNAVAILABLE,
        &ErrorEnvelope::new(
            "sorafs_payload_quarantined",
            "manifest payload is quarantined pending verified repair",
        ),
        crate::utils::current_response_format(),
    )
}

/// Refuse a signed advert whose provider has no current governed admission.
#[cfg(any(feature = "app_api", test))]
pub(crate) fn provider_admission_missing(provider_id: [u8; 32]) -> Response {
    (
        StatusCode::BAD_REQUEST,
        JsonBody(
            ErrorEnvelope::new(
                "provider_admission_missing",
                format!(
                    "no admission envelope registered for provider {}",
                    hex::encode(provider_id)
                ),
            )
            .with_details(provider_id_error_details(provider_id)),
        ),
    )
        .into_response()
}
fn provider_id_error_details(provider_id: [u8; 32]) -> ErrorDetails {
    ErrorDetails {
        field: Some("provider_id_hex".to_owned()),
        actual: Some(hex::encode(provider_id)),
        ..ErrorDetails::default()
    }
}
/// Retain the exact governed compliance source and catalog digest on a denial.
pub(crate) fn compliance_denied(source: &str, catalog_digest: [u8; 32]) -> Response {
    let body = ErrorEnvelope::new(
        "gateway_compliance_denied",
        "the governed gateway compliance serving policy denied this request",
    )
    .with_details(ErrorDetails {
        layer: Some("gateway_compliance".to_owned()),
        reject_code: Some(source.to_owned()),
        field: Some("catalog_digest_hex".to_owned()),
        actual: Some(hex::encode(catalog_digest)),
        ..ErrorDetails::default()
    });
    let mut response = (StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS, JsonBody(body)).into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, no-store, max-age=0"),
    );
    response
}
/// Fail closed when the governed compliance serving policy is unavailable.
pub(crate) fn compliance_unavailable() -> Response {
    let body = ErrorEnvelope::new(
        "gateway_compliance_unavailable",
        "the governed gateway compliance serving policy is unavailable",
    );
    let mut response = (StatusCode::SERVICE_UNAVAILABLE, JsonBody(body)).into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, no-store, max-age=0"),
    );
    response
}
/// Encode admission, envelope and throttle refusals without changing policy decisions.
pub(crate) fn policy_violation(violation: PolicyViolation) -> Response {
    match violation {
        PolicyViolation::ManifestEnvelopeMissing => (
            StatusCode::PRECONDITION_REQUIRED,
            JsonBody(ErrorEnvelope::new(
                "manifest_envelope_required",
                "manifest envelope must be attached to the request",
            )),
        )
            .into_response(),
        PolicyViolation::MissingProviderId => (
            StatusCode::PRECONDITION_REQUIRED,
            JsonBody(ErrorEnvelope::new(
                "provider_id_missing",
                "stream token provider identifier is required",
            )),
        )
            .into_response(),
        PolicyViolation::AdmissionUnavailable => (
            StatusCode::PRECONDITION_FAILED,
            JsonBody(ErrorEnvelope::new(
                "admission_unavailable",
                "gateway admission registry is unavailable",
            )),
        )
            .into_response(),
        PolicyViolation::ProviderNotAdmitted { provider_id } => (
            StatusCode::PRECONDITION_FAILED,
            JsonBody(
                ErrorEnvelope::new(
                    "provider_not_admitted",
                    "provider is not admitted according to governance records",
                )
                .with_details(provider_id_error_details(provider_id)),
            ),
        )
            .into_response(),
        PolicyViolation::RateLimited(error) => {
            let mut headers = HeaderMap::new();
            let (code, retry_after) = match error {
                RateLimitError::Limited { retry_after } => ("rate_limited", Some(retry_after)),
                RateLimitError::Banned { retry_after } => ("temporarily_banned", retry_after),
            };
            let retry_after_seconds = retry_after.map(|duration| {
                duration
                    .as_secs()
                    .saturating_add(u64::from(duration.subsec_nanos() != 0))
                    .max(1)
            });
            if let Some(seconds) = retry_after_seconds {
                headers.insert(
                    RETRY_AFTER,
                    HeaderValue::from_str(&seconds.to_string())
                        .unwrap_or_else(|_| HeaderValue::from_static("1")),
                );
            }
            let body =
                ErrorEnvelope::new(code, "gateway rejected the request due to rate limiting")
                    .with_details(ErrorDetails {
                        retry_after_seconds,
                        ..ErrorDetails::default()
                    });
            (StatusCode::TOO_MANY_REQUESTS, headers, JsonBody(body)).into_response()
        }
    }
}
#[cfg(test)]
#[path = "gateway_error_tests.rs"]
mod tests;
