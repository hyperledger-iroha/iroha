//! Bounded retries of explicit Torii admission refusals.

use super::*;
use crate::workflow::WorkflowErrorCode;
use std::time::Instant;

/// Torii's typed admission decision for one private-settlement request.
/// A refusal gives no authority over a carrier or wallet reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrivateSettlementAdmissionError {
    /// The replica is out of capacity for now. Either all permits for the
    /// request class are occupied, or, on an availability-share upload or a
    /// Prepare-vote request that already holds its permits, the native proof
    /// verifier ran out of a local resource before judging the proof. Neither
    /// cause judges the request, and not every such refusal means the permits
    /// were saturated.
    #[error("private_settlement_overloaded")]
    Overloaded {
        /// Unambiguous server delay, when supplied.
        retry_after: Option<Duration>,
    },
    /// The authenticated account is using its share of permits.
    #[error("private_settlement_account_busy")]
    AccountBusy {
        /// Unambiguous server delay, when supplied.
        retry_after: Option<Duration>,
    },
    /// The replica is resolving durable admission for this upload.
    #[error("private_settlement_admission_pending")]
    AdmissionPending {
        /// Unambiguous server delay, when supplied.
        retry_after: Option<Duration>,
    },
    /// Existing unbound uploads fill the sponsor's quota at this head.
    #[error("private_settlement_sponsor_quota_exceeded")]
    SponsorQuotaExceeded,
    /// The current committed state does not admit custody for the submitted leg.
    #[error("private_settlement_upload_not_admissible")]
    UploadNotAdmissible,
}

impl PrivateSettlementAdmissionError {
    /// Whether the current request ends on a policy decision without a timed retry.
    #[must_use]
    pub const fn is_policy_refusal(self) -> bool {
        matches!(self, Self::SponsorQuotaExceeded | Self::UploadNotAdmissible)
    }

    /// Redacted public workflow classification of the same refusal.
    #[must_use]
    pub const fn workflow_code(self) -> WorkflowErrorCode {
        match self {
            Self::Overloaded { .. } | Self::AccountBusy { .. } | Self::AdmissionPending { .. } => {
                WorkflowErrorCode::EvidenceUnavailable
            }
            Self::SponsorQuotaExceeded => WorkflowErrorCode::ResourceLimitExceeded,
            Self::UploadNotAdmissible => WorkflowErrorCode::AuthorizationDenied,
        }
    }

    pub(super) fn from_response(response: &Response<Vec<u8>>) -> Option<Self> {
        if !matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE | StatusCode::FORBIDDEN
        ) || response.body().len() > 4096
        {
            return None;
        }
        let media = exact_single_response_header_bytes(response, "content-type").ok()?;
        let envelope: ErrorEnvelope = if Client::is_exact_json_content_type_bytes(media) {
            norito::json::from_slice(response.body()).ok()?
        } else if media == APPLICATION_NORITO.as_bytes() {
            norito::decode_canonical(response.body()).ok()?
        } else {
            return None;
        };
        // A diagnostic header cannot turn a policy refusal into permission to replay.
        // Conflicting or duplicated headers on a shed response disable its automatic retry.
        let mut codes = response.headers().get_all("x-iroha-reject-code").iter();
        let consistent = codes
            .next()
            .is_none_or(|value| value.as_bytes() == envelope.code().as_bytes())
            && codes.next().is_none();
        let retry_after = crate::error::retry_after(response.headers()).filter(|_| consistent);
        match (response.status(), envelope.code()) {
            (StatusCode::SERVICE_UNAVAILABLE, "private_settlement_overloaded") => {
                Some(Self::Overloaded { retry_after })
            }
            (StatusCode::SERVICE_UNAVAILABLE, "private_settlement_admission_pending") => {
                Some(Self::AdmissionPending { retry_after })
            }
            (StatusCode::TOO_MANY_REQUESTS, "private_settlement_account_busy") => {
                Some(Self::AccountBusy { retry_after })
            }
            (StatusCode::TOO_MANY_REQUESTS, "private_settlement_sponsor_quota_exceeded") => {
                Some(Self::SponsorQuotaExceeded)
            }
            (StatusCode::FORBIDDEN, "private_settlement_upload_not_admissible") => {
                Some(Self::UploadNotAdmissible)
            }
            _ => None,
        }
    }
}

pub(in crate::client) struct AdmissionBudget {
    pub(in crate::client) deadline: Option<Instant>,
    retries_left: u8,
}

impl AdmissionBudget {
    pub(in crate::client) fn new(client: &Client) -> Result<Self> {
        let configured = if client.torii_request_timeout.is_zero() {
            None
        } else {
            Some(
                Instant::now()
                    .checked_add(client.torii_request_timeout)
                    .ok_or_else(|| {
                        eyre!("private-settlement timeout exceeds the monotonic clock")
                    })?,
            )
        };
        let deadline = match (client.http_transport.deadline(), configured) {
            (Some(inherited), Some(configured)) => Some(inherited.min(configured)),
            (inherited, configured) => inherited.or(configured),
        };
        Ok(Self {
            deadline,
            retries_left: 2,
        })
    }

    /// Only the read-only current-context route can repeat this exact refusal.
    /// A later tip is never a substitute for the requested cut.
    pub(in crate::client) fn context_delay(
        &mut self,
        response: &Response<Vec<u8>>,
    ) -> Option<Duration> {
        const CODE: &str = "private_settlement_context_unavailable";
        self.deadline?;
        if response.status() != StatusCode::SERVICE_UNAVAILABLE
            || response.body().len() > 4096
            || exact_single_response_header_bytes(response, "x-iroha-reject-code").ok()?
                != CODE.as_bytes()
            || exact_single_response_header_bytes(response, "content-type").ok()?
                != APPLICATION_NORITO.as_bytes()
        {
            return None;
        }
        let delay = crate::error::retry_after(response.headers())?;
        let envelope: ErrorEnvelope = norito::decode_canonical(response.body()).ok()?;
        let mut details = envelope.details?;
        if envelope.code != CODE
            || details.retry_after_seconds.take() != Some(delay.as_secs())
            || !details.is_empty()
        {
            return None;
        }
        self.take_delay(delay)
    }

    fn take_delay(&mut self, delay: Duration) -> Option<Duration> {
        if self.retries_left == 0
            || !(1..=5).contains(&delay.as_secs())
            || self
                .deadline
                .is_some_and(|end| end.saturating_duration_since(Instant::now()) <= delay)
        {
            return None;
        }
        self.retries_left -= 1;
        Some(delay)
    }

    /// Return the exact sleep or the typed refusal. Never shorten a server delay.
    pub(in crate::client) fn delay(
        &mut self,
        response: &Response<Vec<u8>>,
    ) -> Result<Option<Duration>> {
        let Some(refusal) = PrivateSettlementAdmissionError::from_response(response) else {
            return Ok(None);
        };
        let delay = match refusal {
            PrivateSettlementAdmissionError::Overloaded { retry_after }
            | PrivateSettlementAdmissionError::AccountBusy { retry_after }
            | PrivateSettlementAdmissionError::AdmissionPending { retry_after } => retry_after,
            _ => None,
        };
        delay
            .and_then(|delay| self.take_delay(delay))
            .map(Some)
            .ok_or_else(|| refusal.into())
    }
}

impl Client {
    pub(super) fn send_private_settlement_builder_v1(
        &self,
        build: impl Fn() -> Result<DefaultRequestBuilder>,
    ) -> Result<Response<Vec<u8>>> {
        let mut budget = AdmissionBudget::new(self)?;
        loop {
            if budget.deadline.is_some_and(|end| Instant::now() >= end) {
                return Err(crate::http_default::request_deadline_elapsed());
            }
            let mut request = build()?.max_response_bytes(PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1);
            if let Some(deadline) = budget.deadline {
                request = request.with_transport(self.http_transport.with_deadline(deadline));
            }
            let response = self.send_builder(request)?;
            let Some(delay) = budget.delay(&response)? else {
                return Ok(response);
            };
            std::thread::sleep(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: StatusCode, code: &str, delays: &[&str]) -> Response<Vec<u8>> {
        let mut builder = Response::builder()
            .status(status)
            .header("content-type", APPLICATION_JSON);
        for delay in delays {
            builder = builder.header("retry-after", *delay);
        }
        builder
            .body(norito::json::to_vec(&ErrorEnvelope::new(code, "redacted")).unwrap())
            .unwrap()
    }

    #[test]
    fn admission_retries_only_exact_code_status_and_single_bounded_delay() {
        let mut budget = AdmissionBudget {
            deadline: None,
            retries_left: 2,
        };
        let shed = "private_settlement_overloaded";
        let busy = "private_settlement_account_busy";
        for (status, code) in [
            (StatusCode::TOO_MANY_REQUESTS, shed),
            (StatusCode::SERVICE_UNAVAILABLE, busy),
            (
                StatusCode::TOO_MANY_REQUESTS,
                "private_settlement_admission_pending",
            ),
            (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        ] {
            assert_eq!(budget.delay(&reply(status, code, &["1"])).unwrap(), None);
        }
        for delays in [
            &[][..],
            &["invalid"],
            &["1", "1"],
            &["0"],
            &["6"],
            &["18446744073709551615"],
        ] {
            let result = budget
                .delay(&reply(StatusCode::SERVICE_UNAVAILABLE, shed, delays))
                .unwrap_err();
            assert!(matches!(
                result.downcast_ref(),
                Some(PrivateSettlementAdmissionError::Overloaded { .. })
            ));
        }
        let mut mixed = reply(
            StatusCode::TOO_MANY_REQUESTS,
            "private_settlement_sponsor_quota_exceeded",
            &["1"],
        );
        mixed.headers_mut().insert(
            "x-iroha-reject-code",
            http::HeaderValue::from_static("private_settlement_account_busy"),
        );
        assert_eq!(
            budget
                .delay(&mixed)
                .unwrap_err()
                .downcast::<PrivateSettlementAdmissionError>()
                .unwrap(),
            PrivateSettlementAdmissionError::SponsorQuotaExceeded
        );
        let mut conflicting = reply(StatusCode::TOO_MANY_REQUESTS, busy, &["1"]);
        conflicting.headers_mut().insert(
            "x-iroha-reject-code",
            http::HeaderValue::from_static("private_settlement_sponsor_quota_exceeded"),
        );
        assert_eq!(
            budget
                .delay(&conflicting)
                .unwrap_err()
                .downcast::<PrivateSettlementAdmissionError>()
                .unwrap(),
            PrivateSettlementAdmissionError::AccountBusy { retry_after: None }
        );
        let delayed = reply(StatusCode::SERVICE_UNAVAILABLE, shed, &["2"]);
        budget.deadline = Some(Instant::now() + Duration::from_secs(1));
        assert_eq!(
            budget
                .delay(&delayed)
                .unwrap_err()
                .downcast::<PrivateSettlementAdmissionError>()
                .unwrap(),
            PrivateSettlementAdmissionError::Overloaded {
                retry_after: Some(Duration::from_secs(2))
            }
        );
        budget.deadline = None;
        assert_eq!(
            budget.delay(&delayed).unwrap(),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            budget.delay(&delayed).unwrap(),
            Some(Duration::from_secs(2))
        );
        assert!(budget.delay(&delayed).is_err());
    }

    /// Torii answers a temporary verifier resource failure with the overload
    /// refusal and a proof that does not verify with 400, each as the public
    /// response layer emits it. Only the first is retried; neither the 400
    /// nor a generic 503 service error, which also carries a hint, spends a
    /// retry.
    #[test]
    fn verifier_resource_failure_is_retried_and_an_invalid_proof_is_not() {
        let wire = |status: StatusCode, code: &str| {
            let hinted = status != StatusCode::BAD_REQUEST;
            let mut envelope = ErrorEnvelope::new(code, "redacted");
            if hinted {
                envelope.details = Some(iroha_torii_shared::ErrorDetails {
                    retry_after_seconds: Some(1),
                    ..iroha_torii_shared::ErrorDetails::default()
                });
            }
            let mut builder = Response::builder()
                .status(status)
                .header("content-type", "application/json; charset=utf-8");
            if hinted {
                builder = builder.header("retry-after", "1");
            }
            builder
                .body(norito::json::to_vec(&envelope).unwrap())
                .unwrap()
        };
        let mut budget = AdmissionBudget {
            deadline: None,
            retries_left: 2,
        };
        assert_eq!(
            budget
                .delay(&wire(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "private_settlement_overloaded"
                ))
                .unwrap(),
            Some(Duration::from_secs(1))
        );
        assert_eq!(budget.retries_left, 1);
        for (status, code) in [
            (
                StatusCode::BAD_REQUEST,
                "private_settlement_invalid_request",
            ),
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "private_settlement_service_unavailable",
            ),
        ] {
            assert_eq!(budget.delay(&wire(status, code)).unwrap(), None, "{code}");
        }
        assert_eq!(budget.retries_left, 1);
    }
}
