//! Reusable HTTP polling with bounded bodies and one deadline through body completion.

use std::{fmt, time::Duration};

use reqwest::{Client, ClientBuilder, StatusCode, redirect};
use tokio::time::Instant;

#[derive(Clone)]
pub(crate) struct PollingClient {
    client: Client,
}

#[derive(Debug)]
pub(crate) struct PollResponse {
    pub(super) status: StatusCode,
    pub(crate) body: Vec<u8>,
    pub(crate) truncated: bool,
    /// Time until response headers, matching the monitor's existing latency metric.
    pub(crate) latency: Duration,
}

#[derive(Debug)]
pub(crate) struct PollError {
    kind: PollErrorKind,
    source: Option<reqwest::Error>,
    /// Receiving headers establishes reachability even if the body never completes.
    pub(crate) responded: bool,
}

#[derive(Debug)]
enum PollErrorKind {
    Transport,
    Status(StatusCode),
    StateBusy { retry_delay: Option<Duration> },
    Deadline,
}

impl PollError {
    /// Only an HTTP status rejection has a code. A failed body read must
    /// retain its own diagnostic even if the headers said 200 OK.
    pub(crate) fn http_status(&self) -> Option<StatusCode> {
        match self.kind {
            PollErrorKind::Status(code) => Some(code),
            PollErrorKind::StateBusy { .. } => Some(StatusCode::SERVICE_UNAVAILABLE),
            PollErrorKind::Transport | PollErrorKind::Deadline => None,
        }
    }

    fn transport(source: reqwest::Error, responded: bool) -> Self {
        Self {
            kind: PollErrorKind::Transport,
            source: Some(source),
            responded,
        }
    }

    pub(super) fn busy_retry_delay(&self) -> Option<Duration> {
        match self.kind {
            PollErrorKind::StateBusy { retry_delay } => retry_delay,
            _ => None,
        }
    }

    fn status(status: StatusCode, headers: &reqwest::header::HeaderMap) -> Self {
        use iroha_torii_shared::status::StatusFailureReason;

        // Match the SDK's exact, single reject code. Torii's HTTP boundary
        // supplies Retry-After in whole seconds. Never guess other formats.
        let mut codes = headers.get_all("x-iroha-reject-code").iter();
        let kind = if status == StatusCode::SERVICE_UNAVAILABLE
            && codes
                .next()
                .is_some_and(|code| code == StatusFailureReason::StateBusy.code())
            && codes.next().is_none()
        {
            let mut delays = headers.get_all(reqwest::header::RETRY_AFTER).iter();
            let retry_delay = match (delays.next(), delays.next()) {
                (None, _) => Some(Duration::from_millis(50)),
                (Some(value), None) if value.as_bytes().iter().all(u8::is_ascii_digit) => value
                    .to_str()
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .map(Duration::from_secs),
                _ => None,
            };
            PollErrorKind::StateBusy { retry_delay }
        } else {
            PollErrorKind::Status(status)
        };
        Self {
            kind,
            source: None,
            responded: true,
        }
    }

    fn deadline(responded: bool) -> Self {
        Self {
            kind: PollErrorKind::Deadline,
            source: None,
            responded,
        }
    }
}

impl fmt::Display for PollError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(error) = &self.source {
            if error.is_connect() {
                return f.write_str("connection failed");
            }
            return error.fmt(f);
        }
        match self.kind {
            PollErrorKind::Transport => f.write_str("HTTP transport failed"),
            PollErrorKind::Status(status) => write!(f, "server returned {status}"),
            PollErrorKind::StateBusy { .. } => {
                f.write_str("503 Service Unavailable (status_state_busy)")
            }
            PollErrorKind::Deadline => f.write_str("request deadline elapsed"),
        }
    }
}

impl PollingClient {
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Self::builder().build()?,
        })
    }

    pub(crate) fn for_operator() -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Self::builder().redirect(redirect::Policy::none()).build()?,
        })
    }

    fn builder() -> ClientBuilder {
        Client::builder()
            .redirect(redirect::Policy::limited(5))
            .referer(false)
            .http1_only()
            .http1_max_headers(100)
            .pool_max_idle_per_host(4)
            // Keep the raw-body contract even when another workspace consumer
            // enables compression features on reqwest.
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
    }

    pub(crate) async fn get(
        &self,
        url: &str,
        limit: usize,
        timeout: Duration,
    ) -> Result<PollResponse, PollError> {
        self.get_json(url, limit, timeout, reqwest::header::HeaderMap::new())
            .await
    }

    pub(crate) async fn get_json(
        &self,
        url: &str,
        limit: usize,
        timeout: Duration,
        headers: reqwest::header::HeaderMap,
    ) -> Result<PollResponse, PollError> {
        let request = self
            .client
            .get(url)
            .headers(headers)
            .header(reqwest::header::ACCEPT, "application/json");
        Self::get_inner(request, limit, timeout, None).await
    }

    /// Retain one designated error response for typed inspection by the caller.
    /// Keep the same deadline and a smaller cap for that error body.
    pub(super) async fn get_inspecting(
        &self,
        url: &str,
        limit: usize,
        timeout: Duration,
        inspect: Option<StatusCode>,
    ) -> Result<PollResponse, PollError> {
        Self::get_inner(self.client.get(url), limit, timeout, inspect).await
    }

    async fn get_inner(
        request: reqwest::RequestBuilder,
        limit: usize,
        timeout: Duration,
        inspect: Option<StatusCode>,
    ) -> Result<PollResponse, PollError> {
        let start = Instant::now();
        // Use the same absolute deadline for both stages. A peer going away
        // mid-response has already answered this poll.
        let deadline = start + timeout;
        let response = tokio::time::timeout_at(deadline, request.send())
            .await
            .map_err(|_| PollError::deadline(false))?
            .map_err(|err| PollError::transport(err, false))?;
        tokio::time::timeout_at(
            deadline,
            Self::read_body(response, limit, inspect, start.elapsed()),
        )
        .await
        .map_err(|_| PollError::deadline(true))?
    }

    async fn read_body(
        mut response: reqwest::Response,
        limit: usize,
        inspect: Option<StatusCode>,
        latency: Duration,
    ) -> Result<PollResponse, PollError> {
        let status = response.status();
        let limit = if status.is_success() {
            limit
        } else if Some(status) == inspect {
            limit.min(4096)
        } else {
            return Err(PollError::status(status, response.headers()));
        };
        let declared_length = response.content_length();
        if declared_length.is_some_and(|length| length > limit as u64) {
            return Ok(PollResponse {
                status,
                body: Vec::new(),
                truncated: true,
                latency,
            });
        }
        let capacity = declared_length.map_or(0, |length| length as usize);
        let mut body = Vec::with_capacity(capacity);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| PollError::transport(err, true))?
        {
            if chunk.len() > limit - body.len() {
                return Ok(PollResponse {
                    status,
                    body,
                    truncated: true,
                    latency,
                });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(PollResponse {
            status,
            body,
            truncated: false,
            latency,
        })
    }
}

#[cfg(test)]
#[path = "http/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "http/benchmark.rs"]
mod benchmark;
