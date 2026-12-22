//! One bounded retry for Torii back-pressure: HTTP 503 and its `Retry-After`.
//!
//! While a node commits blocks it answers some reads with 503 `status_state_busy`, and it
//! refuses transaction ingress with 503 `transaction_ingress_compute_saturated` before it
//! decodes or admits anything. Both ask the caller to retry after `Retry-After` (one second
//! by default). Every submission through [`crate::RunContext`], `sccp governance drive` and
//! `app gov anonymous-ballot participate` and `vote` repeat such answers here, a bounded
//! number of times, instead of failing the step.
//!
//! The client library only reports the typed failure ([`iroha::Error`]); the policy of which
//! answers are safe to repeat for which call lives here.

use std::{
    hash::{BuildHasher as _, Hasher as _},
    time::Duration,
};

use eyre::Report;

/// The kind of call; it decides which answers are safe to repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    /// A read or a fee quote: every 503 is repeated, since nothing changes.
    Read,
    /// A signed transaction: only 503 answers that prove the node admitted nothing are
    /// repeated, with the same signed bytes.
    Transaction,
    /// An anonymous ballot envelope: the node dedupes it by nullifier, so every 503 and 429
    /// is repeated.
    Ballot,
}

/// 503 codes of transaction ingress that the node returns before it admits anything.
pub(crate) const NOT_ADMITTED_CODES: &[&str] = &["transaction_ingress_compute_saturated"];
/// The pause when the node sent no `Retry-After`.
const DEFAULT_DELAY: Duration = Duration::from_secs(1);
/// The shortest and longest single pause.
const MIN_DELAY: Duration = Duration::from_millis(250);
const MAX_DELAY: Duration = Duration::from_secs(10);
/// The most time one call spends waiting, and the most attempts it makes.
pub(crate) const WAIT_BUDGET: Duration = Duration::from_secs(90);
pub(crate) const MAX_ATTEMPTS: u32 = 60;

/// The pause before `report`'s call is repeated, or `None` when it must not be: the node's
/// `Retry-After` (one second without one), clamped to a quarter second and ten seconds.
pub(crate) fn busy_delay(call: Call, report: &Report) -> Option<Duration> {
    let failure = report
        .chain()
        .find_map(|cause| cause.downcast_ref::<iroha::Error>())?;
    let repeat = match (call, failure.http_status()?) {
        (Call::Read, 503) | (Call::Ballot, 503 | 429) => true,
        (Call::Transaction, 503) => failure
            .code()
            .is_some_and(|code| NOT_ADMITTED_CODES.contains(&code)),
        _ => false,
    };
    repeat.then(|| {
        failure
            .retry_after()
            .unwrap_or(DEFAULT_DELAY)
            .clamp(MIN_DELAY, MAX_DELAY)
    })
}

/// Whether `report` is back-pressure that [`retry`] would have repeated for `call`.
pub(crate) fn is_busy(call: Call, report: &Report) -> bool {
    busy_delay(call, report).is_some()
}

/// Run `operation`, repeating it while it fails with back-pressure that `call` may repeat,
/// at most [`MAX_ATTEMPTS`] times and [`WAIT_BUDGET`] of waiting. Each pause is the node's
/// hint plus up to half of it again, so participants that were refused together spread out.
/// Notes about repeats go to stderr; any other failure, and the last busy one, is returned.
///
/// # Errors
/// The first failure that must not be repeated, or the last one when the bound is reached.
pub(crate) fn retry<T, E>(
    call: Call,
    what: &str,
    operation: impl FnMut() -> Result<T, E>,
) -> eyre::Result<T>
where
    E: Into<Report>,
{
    retry_with(
        call,
        what,
        WAIT_BUDGET,
        &mut |pause| std::thread::sleep(pause),
        operation,
    )
}

fn retry_with<T, E>(
    call: Call,
    what: &str,
    budget: Duration,
    sleep: &mut dyn FnMut(Duration),
    mut operation: impl FnMut() -> Result<T, E>,
) -> eyre::Result<T>
where
    E: Into<Report>,
{
    let mut waited = Duration::ZERO;
    let mut attempts = 0_u32;
    loop {
        attempts = attempts.saturating_add(1);
        let report: Report = match operation() {
            Ok(value) => return Ok(value),
            Err(error) => error.into(),
        };
        let Some(hint) = busy_delay(call, &report) else {
            return Err(report);
        };
        let pause = hint.saturating_add(jitter(hint / 2));
        if attempts >= MAX_ATTEMPTS || waited.saturating_add(pause) > budget {
            return Err(report.wrap_err(format!(
                "{what}: the node stayed busy through {attempts} attempts"
            )));
        }
        eprintln!(
            "{what}: node busy ({}), attempt {attempts}; retrying in {} ms",
            busy_cause(&report),
            pause.as_millis()
        );
        sleep(pause);
        waited = waited.saturating_add(pause);
    }
}

/// The node's stable code of a busy answer, or its status.
fn busy_cause(report: &Report) -> String {
    report
        .chain()
        .find_map(|cause| cause.downcast_ref::<iroha::Error>())
        .map_or_else(String::new, |failure| match failure.code() {
            Some(code) => code.to_owned(),
            None => match failure {
                iroha::Error::StatusUnavailable { reason, .. } => reason
                    .map_or("status unavailable", iroha::StatusFailureReason::code)
                    .to_owned(),
                _ => failure
                    .http_status()
                    .map_or_else(String::new, |status| format!("HTTP {status}")),
            },
        })
}

/// A pause below `range`, different per process and call.
fn jitter(range: Duration) -> Duration {
    let Ok(range_ms) = u64::try_from(range.as_millis()) else {
        return Duration::ZERO;
    };
    if range_ms == 0 {
        return Duration::ZERO;
    }
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos()),
    );
    Duration::from_millis(hasher.finish() % range_ms)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn api(status: u16, code: &str, retry_after: Option<u64>) -> Report {
        let mut error = iroha::ApiError::new(status, code, "retry later");
        if let Some(seconds) = retry_after {
            error = error.with_retry_after(Duration::from_secs(seconds));
        }
        Report::new(iroha::Error::Api {
            operation: "torii.response",
            error: Box::new(error),
        })
        .wrap_err("Unexpected transaction response; status: 503")
    }

    fn status_busy(retry_after: Option<u64>) -> Report {
        Report::new(iroha::Error::StatusUnavailable {
            reason: Some(iroha::StatusFailureReason::StateBusy),
            retry_after: retry_after.map(Duration::from_secs),
        })
    }

    #[test]
    fn reads_repeat_every_503_and_honour_retry_after() {
        assert_eq!(
            busy_delay(Call::Read, &status_busy(Some(2))),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            busy_delay(Call::Read, &status_busy(None)),
            Some(DEFAULT_DELAY)
        );
        assert_eq!(
            busy_delay(Call::Read, &api(503, "anything", Some(60))),
            Some(MAX_DELAY),
            "a hint is clamped"
        );
        assert_eq!(
            busy_delay(Call::Read, &api(503, "anything", Some(0))),
            Some(MIN_DELAY)
        );
        let http = Report::new(iroha::Error::Http {
            operation: "sccp.capabilities.read",
            status: 503,
            retry_after: None,
            body: Vec::new(),
        });
        assert_eq!(busy_delay(Call::Read, &http), Some(DEFAULT_DELAY));
        assert_eq!(
            busy_delay(Call::Read, &api(400, "invalid_query", None)),
            None
        );
        assert_eq!(busy_delay(Call::Read, &api(429, "throttled", None)), None);
        assert_eq!(
            busy_delay(Call::Read, &eyre::eyre!("transport failed")),
            None
        );
    }

    #[test]
    fn transactions_repeat_only_answers_that_admitted_nothing() {
        assert_eq!(
            busy_delay(
                Call::Transaction,
                &api(503, "transaction_ingress_compute_saturated", Some(1))
            ),
            Some(Duration::from_secs(1))
        );
        // Any other 503 leaves admission unknown: repeating it is the caller's decision.
        assert_eq!(
            busy_delay(Call::Transaction, &api(503, "queue_unavailable", Some(1))),
            None
        );
        assert_eq!(busy_delay(Call::Transaction, &status_busy(Some(1))), None);
        assert_eq!(
            busy_delay(Call::Transaction, &api(409, "already_enqueued", None)),
            None
        );
        // Ballots are deduplicated by nullifier.
        assert_eq!(
            busy_delay(Call::Ballot, &api(429, "throttled", None)),
            Some(DEFAULT_DELAY)
        );
        assert_eq!(
            busy_delay(
                Call::Ballot,
                &api(503, "anonymous_ballot_ingress_unavailable", None)
            ),
            Some(DEFAULT_DELAY)
        );
        assert_eq!(
            busy_delay(Call::Ballot, &api(400, "ballot_rejected", None)),
            None
        );
    }

    #[test]
    fn retry_repeats_busy_answers_with_the_hint_and_stops_at_other_failures() {
        let pauses = RefCell::new(Vec::new());
        let mut answers = vec![
            Err(api(503, "transaction_ingress_compute_saturated", Some(1))),
            Err(api(503, "transaction_ingress_compute_saturated", Some(2))),
            Ok(7),
        ]
        .into_iter();
        let value = retry_with(
            Call::Transaction,
            "submit",
            WAIT_BUDGET,
            &mut |pause| pauses.borrow_mut().push(pause),
            || answers.next().expect("one answer per attempt"),
        )
        .expect("third attempt succeeds");
        assert_eq!(value, 7);
        let pauses = pauses.into_inner();
        assert_eq!(pauses.len(), 2);
        assert!((Duration::from_secs(1)..Duration::from_millis(1500)).contains(&pauses[0]));
        assert!((Duration::from_secs(2)..Duration::from_secs(3)).contains(&pauses[1]));

        let mut calls = 0;
        let error = retry_with(
            Call::Transaction,
            "submit",
            WAIT_BUDGET,
            &mut |_| panic!("a refusal is not repeated"),
            || {
                calls += 1;
                Err::<(), _>(api(400, "transaction_rejected", None))
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1);
        assert!(
            error
                .to_string()
                .starts_with("Unexpected transaction response")
        );
    }

    #[test]
    fn retry_is_bounded_by_its_wait_budget_and_attempts() {
        let mut calls = 0_u32;
        let mut waited = Duration::ZERO;
        let error = retry_with(
            Call::Read,
            "read the tip",
            Duration::from_secs(5),
            &mut |pause| waited += pause,
            || {
                calls += 1;
                Err::<(), _>(status_busy(Some(1)))
            },
        )
        .unwrap_err();
        assert!(waited <= Duration::from_secs(5), "{waited:?}");
        assert!((3..=6).contains(&calls), "{calls}");
        assert!(
            error.to_string().contains("stayed busy"),
            "the last busy answer is returned with the bound: {error:#}"
        );
        assert!(is_busy(Call::Read, &error), "the typed cause survives");

        let mut calls = 0_u32;
        let _ = retry_with(
            Call::Read,
            "read the tip",
            Duration::MAX,
            &mut |_| {},
            || {
                calls += 1;
                Err::<(), _>(status_busy(Some(0)))
            },
        )
        .unwrap_err();
        assert_eq!(calls, MAX_ATTEMPTS);
    }
}
