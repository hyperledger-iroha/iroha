//! Bounded retries of explicit Torii admission refusals.

use super::*;
use crate::workflow::WorkflowErrorCode;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

// Only a small, unambiguous error envelope may authorize another request.
// Never decode proof bytes on the async caller's stack.
fn refusal_envelope(response: &Response<Vec<u8>>) -> Option<ErrorEnvelope> {
    if response.body().len() > 4096 {
        return None;
    }
    let media = exact_single_response_header_bytes(response, "content-type").ok()?;
    if Client::is_exact_json_content_type_bytes(media) {
        norito::json::from_slice(response.body()).ok()
    } else if media == APPLICATION_NORITO.as_bytes() {
        norito::decode_canonical(response.body()).ok()
    } else {
        None
    }
}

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
        ) {
            return None;
        }
        let envelope = refusal_envelope(response)?;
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
    // Signed requests retain their existing admission policy. Only a
    // refused, idempotent proof read can use the longer backoff below.
    const MAX_RETRIES: u8 = 2;
    const FINALITY_RETRIES: u8 = 5;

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
            retries_left: Self::MAX_RETRIES,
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
        self.reserve_delay(delay)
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
        if let Some(delay) = delay.and_then(|d| self.reserve_delay(d)) {
            return Ok(Some(delay));
        }
        Err(refusal.into())
    }

    fn reserve_delay(&mut self, delay: Duration) -> Option<Duration> {
        if self.retries_left > 0
            && (1..=5).contains(&delay.as_secs())
            && self
                .deadline
                .is_none_or(|end| end.saturating_duration_since(Instant::now()) > delay)
        {
            self.retries_left -= 1;
            return Some(delay);
        }
        None
    }

    // The routed read owner reports transient fanout exhaustion as HTTP 429.
    // Require both its code and the normalized Torii retry metadata. Neither
    // a diagnostic string nor an unrelated 429 authorizes a second dispatch.
    fn query_capacity_hint(response: &Response<Vec<u8>>) -> Option<Duration> {
        const CODE: &str = "query_capacity_exceeded";
        if response.status() != StatusCode::TOO_MANY_REQUESTS
            || exact_single_response_header_bytes(response, "x-iroha-reject-code").ok()?
                != CODE.as_bytes()
        {
            return None;
        }
        let delay = crate::error::retry_after(response.headers())?;
        let envelope = refusal_envelope(response)?;
        if !(1..=5).contains(&delay.as_secs())
            || envelope.code() != CODE
            || envelope.details.as_ref()?.retry_after_seconds != Some(delay.as_secs())
        {
            return None;
        }
        Some(delay)
    }

    // The context POST is a read of one exact height and pool set. Its repeats
    // share the existing signed-request allowance with any admission refusals.
    pub(in crate::client) fn context_capacity_delay(
        &mut self,
        response: &Response<Vec<u8>>,
    ) -> Option<Duration> {
        self.reserve_delay(Self::query_capacity_hint(response)?)
    }

    fn finality_delay(&mut self, response: &Response<Vec<u8>>) -> Option<Duration> {
        let delay = Self::query_capacity_hint(response)?;
        // A burst can last longer than two server hints. Give queued
        // readers time to drain, without shortening the advertised delay.
        let used = Self::FINALITY_RETRIES - self.retries_left;
        let backoff = Duration::from_secs(1 << used.min(2));
        self.reserve_delay(delay.max(backoff))
    }
}

impl AccountClient {
    /// Acquire one global proof for private-settlement preparation or observation.
    /// Every attempt, including a repeated GET, spends one of `remaining` reads.
    /// A typed Torii query-capacity refusal permits up to five repeats under the
    /// same deadline. Exhaustion before dispatch returns `None`. A final refusal
    /// remains in the opaque response for the caller's original native decoder.
    ///
    /// # Errors
    /// Returns the original compatibility, transport or deadline failure.
    pub async fn read_private_settlement_finality_proof_response_async(
        &self,
        height: NonZeroU64,
        remaining: &AtomicUsize,
    ) -> Result<Option<SumeragiFinalityProofResponse>> {
        let mut budget = AdmissionBudget {
            retries_left: AdmissionBudget::FINALITY_RETRIES,
            ..AdmissionBudget::new(self.client())?
        };
        let client = match budget.deadline {
            Some(end) => self.client().with_request_deadline(end),
            None => self.client().clone(),
        };
        let path = iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY
            .path()
            .replace("{height}", &height.get().to_string());
        loop {
            if remaining
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                .is_err()
            {
                return Ok(None);
            }
            client.ensure_activation_evidence_deadline()?;
            client.ensure_query_compatibility().await?;
            // Use one dispatch here. The generic deadline-based 429 loop
            // cannot charge each dispatch to the caller's finality allowance.
            let request = client.canonical_norito_get_request(
                &path,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
                ActivationEvidenceReadAuth::Public,
            )?;
            let response = client.dispatch_request(request.build()?).await?;
            if remaining.load(Ordering::Relaxed) > 0
                && let Some(delay) = budget.finality_delay(&response)
            {
                drop(response);
                tokio::time::sleep(delay).await;
                continue;
            }
            if response.status() == StatusCode::OK
                && budget.retries_left < AdmissionBudget::FINALITY_RETRIES
            {
                // Transport recovery alone never authenticates a proof. Avoid
                // logging the requested height, client identity or response.
                tracing::warn!(
                    refusals = AdmissionBudget::FINALITY_RETRIES - budget.retries_left,
                    "Private settlement finality GET returned HTTP 200 after HTTP 429 query_capacity_exceeded"
                );
            }
            return Ok(Some(SumeragiFinalityProofResponse {
                client,
                response,
                height,
                scope: iroha_data_model::block::consensus::SumeragiRootScope::Global,
            }));
        }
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
    fn proof_capacity_wait_requires_consistent_metadata_room_and_repeat_allowance() {
        let wire = |status, code: &str, seconds: u64| {
            let envelope =
                ErrorEnvelope::new(code, "busy").with_details(iroha_torii_shared::ErrorDetails {
                    retry_after_seconds: Some(seconds),
                    ..Default::default()
                });
            Response::builder()
                .status(status)
                .header("x-iroha-reject-code", "query_capacity_exceeded")
                .header("retry-after", "1")
                .header("content-type", APPLICATION_NORITO)
                .body(norito::encode_canonical(&envelope).unwrap())
                .unwrap()
        };
        let capacity = "query_capacity_exceeded";
        let mut context = AdmissionBudget {
            deadline: None,
            retries_left: AdmissionBudget::MAX_RETRIES,
        };
        let refused = wire(StatusCode::TOO_MANY_REQUESTS, capacity, 1);
        let unrelated = wire(StatusCode::TOO_MANY_REQUESTS, "query_validation_failed", 1);
        assert_eq!(AdmissionBudget::query_capacity_hint(&unrelated), None);
        assert_eq!(context.context_capacity_delay(&unrelated), None);
        let wait = Some(Duration::from_secs(1));
        assert_eq!(AdmissionBudget::query_capacity_hint(&refused), wait);
        assert_eq!(context.context_capacity_delay(&refused), wait);
        assert_eq!(context.context_capacity_delay(&refused), wait);
        assert_eq!(context.context_capacity_delay(&refused), None);

        let too_many = StatusCode::TOO_MANY_REQUESTS;
        let mut budget = AdmissionBudget {
            deadline: None,
            retries_left: AdmissionBudget::FINALITY_RETRIES,
        };
        for response in [
            wire(StatusCode::SERVICE_UNAVAILABLE, capacity, 1),
            wire(too_many, "rate_limited", 1),
            wire(too_many, capacity, 2),
        ] {
            assert_eq!(budget.finality_delay(&response), None);
        }
        for (field, value) in [
            ("retry-after", "1"),
            ("x-iroha-reject-code", capacity),
            ("content-type", APPLICATION_JSON),
        ] {
            let mut response = wire(too_many, capacity, 1);
            response.headers_mut().append(field, value.parse().unwrap());
            assert_eq!(budget.finality_delay(&response), None);
            response.headers_mut().remove(field);
            assert_eq!(budget.finality_delay(&response), None);
        }
        for delay in ["0", "6", "bad", "18446744073709551615"] {
            let mut response = wire(too_many, capacity, delay.parse().unwrap_or(1));
            response
                .headers_mut()
                .insert("retry-after", delay.parse().unwrap());
            assert_eq!(budget.finality_delay(&response), None);
        }
        let mut invalid = wire(too_many, capacity, 1);
        invalid.body_mut().push(0);
        assert_eq!(budget.finality_delay(&invalid), None);
        invalid.body_mut().resize(4097, 0);
        assert_eq!(budget.finality_delay(&invalid), None);
        let response = wire(too_many, capacity, 1);
        budget.deadline = Some(Instant::now() + Duration::from_millis(500));
        assert_eq!(budget.finality_delay(&response), None);
        budget.deadline = None;
        for seconds in [1, 2, 4, 4, 4] {
            assert_eq!(
                budget.finality_delay(&response),
                Some(Duration::from_secs(seconds))
            );
        }
        assert_eq!(budget.finality_delay(&response), None);
        budget.retries_left = AdmissionBudget::FINALITY_RETRIES;
        let mut longer = wire(too_many, capacity, 5);
        longer
            .headers_mut()
            .insert("retry-after", "5".parse().unwrap());
        assert_eq!(budget.finality_delay(&longer), Some(Duration::from_secs(5)));
        // There is room for the header but not for the second wait's backoff.
        budget.deadline = Some(Instant::now() + Duration::from_millis(1500));
        assert_eq!(budget.finality_delay(&response), None);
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
