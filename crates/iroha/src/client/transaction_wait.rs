//! Shared finality polling; only backpressure and transient transport failures repeat a read.
//! One absolute deadline bounds status dispatch, sleeps and terminal-outcome admission.
//! Unresolved deadlines retain the exact transaction hash, observation count and last read error.

use std::time::{Duration, Instant};

use eyre::{Result, eyre};

use super::{
    HashOf, PipelineTransactionStatusResponse, Response, SignedTransaction, TransactionWaitOptions,
    TransactionWaitOutcome, TxConfirmationStatus, transaction_wait_outcome,
    tx_confirmation_final_report, tx_confirmation_unresolved_final_report,
    validate_global_pipeline_status_response, validate_pipeline_status_response,
};

impl TransactionWaitOutcome {
    /// Check a submitter's returned summary and evidence against the requested global wait.
    pub(crate) fn validate_global_applied(&self, hash: HashOf<SignedTransaction>) -> Result<()> {
        let response = &self.r#final;
        let status = validate_global_pipeline_status_response(response, hash)?;
        if status != TxConfirmationStatus::Applied || response.resolved_from != "state" {
            return Err(eyre!("expected a global, state-resolved Applied status"));
        }
        if self.hash != response.hash
            || self.terminal_kind != response.status.kind
            || self.block_height != response.status.block_height
            || self.scope != response.scope
            || self.resolved_from != response.resolved_from
        {
            return Err(eyre!(
                "wait summary differs from the final pipeline response"
            ));
        }
        Ok(())
    }
}

/// Exact authoritative proof that a signed transaction can no longer become `Applied`.
///
/// Only global, state-resolved `Rejected` or `Expired` responses qualify. This retains the full
/// typed rejection payload so durable consumers never classify errors by display text.
#[derive(
    Debug, Clone, PartialEq, Eq, norito::derive::JsonSerialize, norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct TransactionFinalityFailure {
    response: PipelineTransactionStatusResponse,
}
impl TransactionFinalityFailure {
    /// Classify one exact global status response using the SDK's canonical finality rules.
    ///
    /// # Errors
    /// Rejects malformed, hash-mismatched, wrong-scope, or unsupported status responses.
    pub fn from_response(
        hash: HashOf<SignedTransaction>,
        response: PipelineTransactionStatusResponse,
    ) -> Result<Option<Self>> {
        let status = validate_global_pipeline_status_response(&response, hash)?;
        Ok((response.resolved_from == "state"
            && matches!(
                status,
                TxConfirmationStatus::Rejected(_) | TxConfirmationStatus::Expired
            ))
        .then_some(Self { response }))
    }
    /// Return the exact hash, status/reason, scope, resolution source, and optional ledger height.
    #[must_use]
    pub const fn response(&self) -> &PipelineTransactionStatusResponse {
        &self.response
    }
    /// Validate retained failure evidence against its exact signed transaction hash.
    ///
    /// # Errors
    /// Rejects retained evidence that is not a canonical state-resolved global fixed failure.
    pub fn validate_for_hash(&self, hash: HashOf<SignedTransaction>) -> Result<()> {
        if Self::from_response(hash, self.response.clone())?.is_none() {
            return Err(eyre!(
                "retained status is not a global state-resolved fixed terminal failure"
            ));
        }
        Ok(())
    }
}
impl std::fmt::Display for TransactionFinalityFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "transaction {} reached state-resolved fixed terminal failure status `{}`; status={:?}",
            self.response.hash, self.response.status.kind, self.response.status
        )
    }
}
impl std::error::Error for TransactionFinalityFailure {}

#[derive(Debug, thiserror::Error)]
#[error("Failed to get pipeline transaction status: 429 Too Many Requests {body}")]
struct Backpressure {
    retry_after: Option<Duration>,
    body: String,
}

/// Preserve backpressure as an error for one-shot reads; only finality waits retry it.
pub(super) fn backpressure_response(response: &Response<Vec<u8>>) -> eyre::Report {
    let retry_after = match retry_after_delay(response) {
        Ok(delay) => delay,
        Err(error) => return error,
    };
    Backpressure {
        retry_after,
        body: String::from_utf8_lossy(response.body()).into_owned(),
    }
    .into()
}

/// Parse Torii's unambiguous delta-seconds retry instruction without guessing a shorter delay.
pub(super) fn retry_after_delay(response: &Response<Vec<u8>>) -> Result<Option<Duration>> {
    let mut headers = response.headers().get_all(http::header::RETRY_AFTER).iter();
    let retry_after = match headers.next() {
        None => None,
        Some(value) => {
            // Torii emits delta seconds. Ambiguous or malformed retry instructions
            // fail explicitly instead of guessing a shorter delay.
            let seconds = value.to_str().ok().filter(|value| {
                !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
            });
            let Some(seconds) = seconds.and_then(|value| value.parse::<u64>().ok()) else {
                return Err(eyre!("HTTP 429 has invalid Retry-After delta seconds"));
            };
            if headers.next().is_some() {
                return Err(eyre!("HTTP 429 has multiple Retry-After values"));
            }
            Some(Duration::from_secs(seconds))
        }
    };
    Ok(retry_after)
}

/// Explicit internal status authority; local observations never become global failure proofs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Global,
    Local,
}

impl Scope {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Local => "local",
        }
    }
}

/// One finality decision rule shared by blocking and asynchronous transports.
pub(super) struct PollState {
    hash: HashOf<SignedTransaction>,
    scope: Scope,
    options: TransactionWaitOptions,
    started: Instant,
    deadline: Instant,
    attempts: u64,
    last_status: Option<String>,
    last_read_error: Option<eyre::Report>,
    delay: Duration,
}

impl TransactionWaitOptions {
    /// Check timing before a combined submission and again when polling actually begins.
    pub(crate) fn checked_deadline(self, started: Instant) -> Result<Instant> {
        if self.poll_interval.is_zero() {
            return Err(eyre!(
                "transaction wait poll_interval must be greater than zero"
            ));
        }
        started.checked_add(self.timeout).ok_or_else(|| {
            eyre!("transaction wait timeout cannot be represented as a monotonic deadline")
        })
    }
}

impl PollState {
    pub(super) fn new(
        hash: HashOf<SignedTransaction>,
        options: TransactionWaitOptions,
        inherited_deadline: Option<Instant>,
        scope: Scope,
    ) -> Result<Self> {
        let started = Instant::now();
        let deadline = options.checked_deadline(started)?;
        let deadline = inherited_deadline.map_or(deadline, |inherited| inherited.min(deadline));
        Ok(Self {
            hash,
            scope,
            options,
            started,
            deadline,
            attempts: 0,
            last_status: None,
            last_read_error: None,
            delay: options.poll_interval,
        })
    }

    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(super) fn begin_poll(&mut self) -> Result<()> {
        // An explicit zero timeout has no initial-read exemption.
        self.ensure_before_deadline()?;
        self.attempts = self.attempts.saturating_add(1);
        Ok(())
    }

    pub(super) fn observe(
        &mut self,
        result: Result<Option<PipelineTransactionStatusResponse>>,
    ) -> Result<Option<TransactionWaitOutcome>> {
        self.delay = self.options.poll_interval;
        let response = match result {
            Ok(response) => {
                self.last_read_error = None;
                response
            }
            Err(error) => return self.observe_read_error(error),
        };
        let Some(response) = response else {
            self.ensure_before_deadline()?;
            return Ok(None);
        };
        let kind = response.status.kind.as_str();
        self.last_status = Some(kind.to_owned());
        let status = validate_pipeline_status_response(&response, self.hash, self.scope.as_str())?;
        // HTTP completion alone is insufficient: decoding and exact authority
        // validation also belong to this wait. Never accept a late Applied result.
        let observed = self.ensure_before_deadline()?;
        match status {
            TxConfirmationStatus::Applied if response.resolved_from == "state" => {
                Ok(Some(transaction_wait_outcome(
                    response,
                    self.attempts,
                    observed.saturating_duration_since(self.started),
                )))
            }
            TxConfirmationStatus::Rejected(_) | TxConfirmationStatus::Expired
                if response.resolved_from == "state" =>
            {
                if self.scope == Scope::Local {
                    return Err(eyre!(
                        "peer-local transaction {} has state-resolved status `{}`; this observation is not a global finality failure",
                        self.hash,
                        response.status.kind
                    ));
                }
                let failure = TransactionFinalityFailure::from_response(self.hash, response)?
                    .ok_or_else(|| {
                        eyre!("fixed terminal status failed canonical classification")
                    })?;
                Err(tx_confirmation_final_report(failure.into()))
            }
            _ => Ok(None),
        }
    }

    /// Repeat the idempotent status read after backpressure or a transient transport failure.
    ///
    /// The repeat waits for the poll interval, or Torii's longer `Retry-After`, and never
    /// outlives the original deadline, whose report keeps this error. Every other failure,
    /// including a response that fails decoding or binding, ends the wait at once.
    fn observe_read_error(
        &mut self,
        error: eyre::Report,
    ) -> Result<Option<TransactionWaitOutcome>> {
        if Instant::now() >= self.deadline {
            self.last_read_error = Some(error);
            return Err(self.timeout_error());
        }
        if let Some(backpressure) = error.downcast_ref::<Backpressure>() {
            self.delay = self.delay.max(backpressure.retry_after.unwrap_or_default());
        } else if crate::http_default::transport_failure_is_transient(&error) {
            tracing::debug!(
                hash = %self.hash,
                attempts = self.attempts,
                error = %format!("{error:#}"),
                "repeating a transaction status read after a transient transport failure"
            );
        } else {
            return Err(error);
        }
        self.last_read_error = Some(error);
        Ok(None)
    }

    pub(super) fn next_delay(&mut self) -> Result<Duration> {
        self.ensure_before_deadline()?;
        Ok(self
            .delay
            .min(self.deadline.saturating_duration_since(Instant::now())))
    }

    fn ensure_before_deadline(&mut self) -> Result<Instant> {
        let observed = Instant::now();
        if observed >= self.deadline {
            return Err(self.timeout_error());
        }
        Ok(observed)
    }

    fn timeout_error(&mut self) -> eyre::Report {
        let status = self.last_status.as_deref().unwrap_or("not_observed");
        let message = format!(
            "transaction {} did not reach state-resolved Applied within {} ms; last_status={status}; attempts={}",
            self.hash,
            self.deadline
                .saturating_duration_since(self.started)
                .as_millis(),
            self.attempts
        );
        let report = if let Some(error) = self.last_read_error.take() {
            error.wrap_err(message)
        } else {
            eyre!(message)
        };
        match self.scope {
            Scope::Global => tx_confirmation_unresolved_final_report(report),
            Scope::Local => report.wrap_err("peer-local Applied observation remains unresolved"),
        }
    }
}
