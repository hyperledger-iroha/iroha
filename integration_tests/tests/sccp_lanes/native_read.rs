//! SCCP State and anchor admission retries under the original configured HTTP deadline.

use std::{
    num::NonZeroU64,
    time::{Duration, Instant},
};

use eyre::{Result, ensure, eyre};
use iroha::{blocking::Client, client::sccp::SccpFinalityAt};
use iroha_sccp::api::SccpCertificateV1;
use iroha_torii_shared::{ErrorEnvelope, route_catalog::sccp};

const BUSY_CODE: &str = "sccp_state_busy";
const BUSY_MESSAGE: &str = "The SCCP committed state is temporarily busy.";
const ANCHOR_POOL_CODE: &str = "query_capacity_exceeded";
const ANCHOR_POOL_MESSAGE: &str = "cross-dataspace query fanout memory capacity is exhausted";

/// A busy State read can outlast the applied-height fence. Keep the exact
/// original peer and height across attempts, including the SDK's height check.
pub(super) fn finality(client: &Client, height: NonZeroU64) -> Result<SccpCertificateV1> {
    read(client, sccp::FINALITY, |bounded| {
        bounded.sccp().finality(SccpFinalityAt::Height(height))
    })
}

/// Retry only recognized temporary refusals, retaining one original HTTP bound.
pub(super) fn read<T>(
    client: &Client,
    route: iroha_torii_shared::route_catalog::RouteDescriptor,
    mut request: impl FnMut(&Client) -> iroha::Result<T>,
) -> Result<T> {
    let timeout = client.client().torii_request_timeout();
    ensure!(
        !timeout.is_zero(),
        "SCCP fixture requires its finite HTTP timeout"
    );
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| eyre!("SCCP fixture HTTP deadline overflow"))?;
    let bounded = client.with_request_deadline(deadline)?;
    read_before(
        route.stable_route_id(),
        deadline,
        || request(&bounded),
        Instant::now,
        std::thread::sleep,
    )
}

fn read_retry_delay(error: &iroha::Error, expected_operation: &str) -> Option<Duration> {
    let iroha::Error::Http {
        operation,
        status,
        retry_after,
        body,
    } = error
    else {
        return None;
    };
    if *operation != expected_operation || body.len() > 4096 {
        return None;
    }
    let (code, message) = match *status {
        503 => (BUSY_CODE, BUSY_MESSAGE),
        // Even an unsealed anchor reserves the entire default finality pool.
        // A previous response can still be releasing its bytes. Other capacity
        // refusals can be permanent, so retry only this pool on this route.
        429 if *operation == sccp::EVIDENCE_ANCHOR.stable_route_id() => {
            (ANCHOR_POOL_CODE, ANCHOR_POOL_MESSAGE)
        }
        _ => return None,
    };
    // Sccp::get explicitly requests JSON. No alternate decoder or text matching.
    let envelope: ErrorEnvelope = norito::json::from_slice(body).ok()?;
    if envelope.code() != code || envelope.message() != message {
        return None;
    }
    let mut details = envelope.details?;
    let seconds = details.retry_after_seconds.take()?;
    let delay = Duration::from_secs(seconds);
    if seconds == 0
        || (*status == 429 && seconds != 1)
        || !details.is_empty()
        || *retry_after != Some(delay)
    {
        return None;
    }
    Some(delay)
}

fn contextualize(error: iroha::Error, exhausted: bool) -> eyre::Report {
    let bound = if exhausted {
        "; original HTTP deadline exhausted"
    } else {
        ""
    };
    let context = match &error {
        iroha::Error::Http {
            operation,
            status,
            body,
            ..
        } => format!(
            "{operation} HTTP {status}{bound}; response body prefix: {:?}",
            String::from_utf8_lossy(&body[..body.len().min(512)]),
        ),
        _ => format!("native SCCP read failed{bound}"),
    };
    eyre::Report::from(error).wrap_err(context)
}

fn read_before<T>(
    operation: &str,
    deadline: Instant,
    mut request: impl FnMut() -> iroha::Result<T>,
    mut now: impl FnMut() -> Instant,
    mut pause: impl FnMut(Duration),
) -> Result<T> {
    let mut last_refusal = None;
    loop {
        if now() >= deadline {
            return Err(last_refusal.map_or_else(
                || eyre!("{operation}: original HTTP deadline exhausted"),
                |error| contextualize(error, true),
            ));
        }
        let result = request();
        let completed = now();
        match result {
            Ok(value) => {
                ensure!(
                    completed < deadline,
                    "{operation}: response arrived after its original HTTP deadline"
                );
                return Ok(value);
            }
            Err(error) => {
                let Some(delay) = read_retry_delay(&error, operation) else {
                    return Err(contextualize(error, completed >= deadline));
                };
                if completed >= deadline {
                    return Err(contextualize(error, true));
                }
                let before_pause = now();
                if before_pause >= deadline {
                    return Err(contextualize(error, true));
                }
                last_refusal = Some(error);
                pause(delay.min(deadline.saturating_duration_since(before_pause)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_torii_shared::ErrorDetails;
    use std::cell::Cell;

    const OPERATION: &str = "sccp.evidence.anchor";

    fn refusal(status: u16, code: &str, message: &str, seconds: u64) -> iroha::Error {
        let envelope = ErrorEnvelope::new(code, message).with_details(ErrorDetails {
            retry_after_seconds: Some(seconds),
            ..ErrorDetails::default()
        });
        iroha::Error::Http {
            operation: OPERATION,
            status,
            retry_after: Some(Duration::from_secs(seconds)),
            body: norito::json::to_vec(&envelope).unwrap(),
        }
    }

    fn busy() -> iroha::Error {
        refusal(503, BUSY_CODE, BUSY_MESSAGE, 1)
    }

    #[test]
    fn busy_requires_exact_route_status_envelope_and_retry_delay() {
        assert_eq!(
            read_retry_delay(&busy(), OPERATION),
            Some(Duration::from_secs(1))
        );
        assert!(read_retry_delay(&busy(), "sccp.forgery_hold.read").is_none());
        let mut hold_busy = busy();
        if let iroha::Error::Http { operation, .. } = &mut hold_busy {
            *operation = "sccp.forgery_hold.read";
        }
        assert_eq!(
            read_retry_delay(&hold_busy, "sccp.forgery_hold.read"),
            Some(Duration::from_secs(1))
        );
        for error in [
            refusal(429, BUSY_CODE, BUSY_MESSAGE, 1),
            refusal(503, "sccp_unavailable", BUSY_MESSAGE, 1),
            refusal(503, "sccp_capacity", BUSY_MESSAGE, 1),
            refusal(503, BUSY_CODE, "original State reader is poisoned", 1),
            refusal(408, "request_timeout", "deadline", 1),
            refusal(503, BUSY_CODE, BUSY_MESSAGE, 0),
        ] {
            assert!(read_retry_delay(&error, OPERATION).is_none(), "{error:?}");
        }
        let mut mismatched = busy();
        if let iroha::Error::Http { retry_after, .. } = &mut mismatched {
            *retry_after = Some(Duration::from_secs(2));
        }
        assert!(read_retry_delay(&mismatched, OPERATION).is_none());
        let mut malformed = busy();
        if let iroha::Error::Http { body, .. } = &mut malformed {
            *body = b"not JSON".to_vec();
        }
        assert!(read_retry_delay(&malformed, OPERATION).is_none());
        let mut extra_detail = busy();
        if let iroha::Error::Http { body, .. } = &mut extra_detail {
            let mut envelope: ErrorEnvelope = norito::json::from_slice(body).unwrap();
            envelope.details.as_mut().unwrap().reject_code = Some("other_reason".into());
            *body = norito::json::to_vec(&envelope).unwrap();
        }
        assert!(read_retry_delay(&extra_detail, OPERATION).is_none());
    }

    #[test]
    fn anchor_pool_retry_obeys_the_original_deadline() {
        let start = Instant::now();
        let clock = Cell::new(start);
        let calls = Cell::new(0);
        let pool_busy = || refusal(429, ANCHOR_POOL_CODE, ANCHOR_POOL_MESSAGE, 1);
        let value = read_before(
            OPERATION,
            start + Duration::from_secs(2),
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    Err(pool_busy())
                } else {
                    Ok(7)
                }
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        )
        .unwrap();
        assert_eq!((value, calls.get()), (7, 2));
        assert_eq!(clock.get(), start + Duration::from_secs(1));

        clock.set(start);
        calls.set(0);
        let deadline = start + Duration::from_millis(1500);
        let error = read_before::<()>(
            OPERATION,
            deadline,
            || {
                calls.set(calls.get() + 1);
                Err(pool_busy())
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        )
        .unwrap_err();
        assert_eq!(calls.get(), 2);
        assert_eq!(clock.get(), deadline);
        assert!(
            error
                .to_string()
                .contains("original HTTP deadline exhausted")
        );
        assert!(matches!(
            error.downcast_ref::<iroha::Error>(),
            Some(iroha::Error::Http { status: 429, .. })
        ));
    }

    #[test]
    fn anchor_pool_retry_requires_exact_route_status_envelope_and_one_second_delay() {
        let start = Instant::now();
        let pool_busy = || refusal(429, ANCHOR_POOL_CODE, ANCHOR_POOL_MESSAGE, 1);
        let finality = sccp::FINALITY.stable_route_id();
        let mut other_route = pool_busy();
        if let iroha::Error::Http { operation, .. } = &mut other_route {
            *operation = finality;
        }
        let mut missing_header = pool_busy();
        if let iroha::Error::Http { retry_after, .. } = &mut missing_header {
            *retry_after = None;
        }
        let mut mismatched_header = pool_busy();
        if let iroha::Error::Http { retry_after, .. } = &mut mismatched_header {
            *retry_after = Some(Duration::from_secs(2));
        }
        let mut extra_detail = pool_busy();
        if let iroha::Error::Http { body, .. } = &mut extra_detail {
            let mut envelope: ErrorEnvelope = norito::json::from_slice(body).unwrap();
            envelope.details.as_mut().unwrap().reject_code = Some("other_reason".into());
            *body = norito::json::to_vec(&envelope).unwrap();
        }
        for (route, error) in [
            (finality, other_route),
            (finality, pool_busy()),
            (
                OPERATION,
                refusal(503, ANCHOR_POOL_CODE, ANCHOR_POOL_MESSAGE, 1),
            ),
            (
                OPERATION,
                refusal(429, "rate_limited", ANCHOR_POOL_MESSAGE, 1),
            ),
            (
                OPERATION,
                refusal(429, ANCHOR_POOL_CODE, "owner limit exceeded", 1),
            ),
            (
                OPERATION,
                refusal(429, ANCHOR_POOL_CODE, ANCHOR_POOL_MESSAGE, 2),
            ),
            (OPERATION, missing_header),
            (OPERATION, mismatched_header),
            (OPERATION, extra_detail),
        ] {
            let mut error = Some(error);
            let result = read_before::<()>(
                route,
                start + Duration::from_secs(2),
                || Err(error.take().expect("unexpected retry")),
                || start,
                |_| panic!("other refusals must fail immediately"),
            )
            .unwrap_err();
            assert!(result.downcast_ref::<iroha::Error>().is_some());
        }
    }

    #[test]
    fn exact_busy_retry_preserves_success_and_the_original_deadline() {
        let start = Instant::now();
        let clock = Cell::new(start);
        let calls = Cell::new(0);
        let value = read_before(
            OPERATION,
            start + Duration::from_secs(2),
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 1 { Err(busy()) } else { Ok(7) }
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        )
        .unwrap();
        assert_eq!((value, calls.get()), (7, 2));
        assert_eq!(clock.get(), start + Duration::from_secs(1));
    }

    #[test]
    fn fast_pause_retries_only_its_exact_busy_envelope_within_the_original_deadline() {
        assert_busy_read_bound(sccp::FAST_PAUSE.stable_route_id());
    }

    #[test]
    fn committed_observations_retry_only_the_matching_route_busy_response() {
        for route in [
            sccp::CAPABILITIES,
            sccp::COMMITTEE,
            sccp::GOVERNANCE_READINESS,
            sccp::GOVERNANCE_PROPOSALS,
            sccp::EVIDENCE,
            sccp::FORGERY_HOLD,
        ] {
            assert_busy_read_bound(route.stable_route_id());
        }
    }

    #[test]
    fn finality_retries_only_its_exact_busy_envelope_and_rejects_height_mismatch() {
        const ROUTE: &str = sccp::FINALITY.stable_route_id();
        assert_busy_read_bound(ROUTE);
        let start = Instant::now();
        let error = read_before::<()>(
            ROUTE,
            start + Duration::from_secs(2),
            || {
                Err(iroha::Error::ResponseBinding {
                    operation: ROUTE,
                    field: "height",
                })
            },
            || start,
            |_| panic!("a mismatched certificate height must fail immediately"),
        )
        .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<iroha::Error>(),
            Some(iroha::Error::ResponseBinding {
                operation: ROUTE,
                field: "height"
            })
        ));
    }

    fn assert_busy_read_bound(route: &'static str) {
        let route_refusal = |code, message| {
            let mut error = refusal(503, code, message, 1);
            if let iroha::Error::Http { operation, .. } = &mut error {
                *operation = route;
            }
            error
        };
        let start = Instant::now();
        let clock = Cell::new(start);
        let calls = Cell::new(0);
        let deadline = start + Duration::from_secs(2);
        let value = read_before(
            route,
            deadline,
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    Err(route_refusal(BUSY_CODE, BUSY_MESSAGE))
                } else {
                    Ok(7)
                }
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        )
        .unwrap();
        assert_eq!((value, calls.get()), (7, 2));
        assert_eq!(clock.get(), start + Duration::from_secs(1));
        for refusal in [
            route_refusal("sccp_capacity", BUSY_MESSAGE),
            route_refusal("sccp_unavailable", BUSY_MESSAGE),
            route_refusal(BUSY_CODE, "original State reader is poisoned"),
            busy(), // Another operation's busy response cannot authorize this retry.
        ] {
            clock.set(start);
            calls.set(0);
            let mut refusal = Some(refusal);
            let error = read_before::<()>(
                route,
                deadline,
                || {
                    calls.set(calls.get() + 1);
                    Err(refusal.take().expect("permanent refusal must not retry"))
                },
                || clock.get(),
                |_| panic!("non-busy {route} refusal cannot wait"),
            )
            .unwrap_err();
            assert_eq!(calls.get(), 1);
            assert_eq!(clock.get(), start);
            assert!(matches!(
                error.downcast_ref::<iroha::Error>(),
                Some(iroha::Error::Http { status: 503, .. })
            ));
        }
    }

    #[test]
    fn exhausted_and_late_reads_cannot_gain_another_attempt_or_success() {
        let start = Instant::now();
        let clock = Cell::new(start);
        let calls = Cell::new(0);
        let deadline = start + Duration::from_millis(500);
        let error = read_before::<()>(
            OPERATION,
            deadline,
            || {
                calls.set(calls.get() + 1);
                Err(busy())
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        )
        .unwrap_err();
        assert_eq!(calls.get(), 1);
        assert_eq!(clock.get(), deadline);
        assert!(error.downcast_ref::<iroha::Error>().is_some());
        assert!(
            error
                .to_string()
                .contains("original HTTP deadline exhausted")
        );
        assert!(
            read_before::<()>(
                OPERATION,
                deadline,
                || panic!("expired read"),
                || deadline,
                |_| panic!("expired sleep")
            )
            .is_err()
        );
        clock.set(start);
        assert!(
            read_before(
                OPERATION,
                deadline,
                || {
                    clock.set(deadline);
                    Ok(7)
                },
                || clock.get(),
                |_| panic!("late success cannot retry")
            )
            .is_err()
        );
        clock.set(start);
        assert!(
            read_before::<()>(
                OPERATION,
                deadline,
                || {
                    clock.set(deadline);
                    Err(busy())
                },
                || clock.get(),
                |_| panic!("late refusal cannot retry")
            )
            .is_err()
        );
    }

    #[test]
    fn anchor_route_timeout_after_busy_stops_inside_the_original_http_budget() {
        let start = Instant::now();
        let clock = Cell::new(start);
        let calls = Cell::new(0);
        let deadline = start + Duration::from_secs(70);
        let error = read_before::<()>(
            OPERATION,
            deadline,
            || {
                calls.set(calls.get() + 1);
                match calls.get() {
                    1 => Err(busy()),
                    2 => {
                        clock.set(clock.get() + Duration::from_secs(65));
                        Err(iroha::Error::Http {
                            operation: OPERATION,
                            status: 408,
                            retry_after: None,
                            body: norito::json::to_vec(&ErrorEnvelope::new(
                                "request_timeout",
                                "The request exceeded the route execution deadline.",
                            ))
                            .unwrap(),
                        })
                    }
                    _ => panic!("a route execution deadline must not be retried"),
                }
            },
            || clock.get(),
            |delay| clock.set(clock.get() + delay),
        )
        .unwrap_err();
        assert_eq!(calls.get(), 2);
        assert_eq!(clock.get(), start + Duration::from_secs(66));
        assert!(matches!(
            error.downcast_ref::<iroha::Error>(),
            Some(iroha::Error::Http {
                operation: OPERATION,
                status: 408,
                ..
            })
        ));
        assert!(error.to_string().contains("request_timeout"));
        assert!(
            !error
                .to_string()
                .contains("original HTTP deadline exhausted")
        );
    }

    #[test]
    fn permanent_refusal_preserves_original_error_without_retry_and_bounds_diagnostics() {
        let start = Instant::now();
        let body = [vec![b'x'; 512], b"UNPRINTED_SUFFIX".to_vec()].concat();
        let error = read_before::<()>(
            OPERATION,
            start + Duration::from_secs(1),
            || {
                Err(iroha::Error::Http {
                    operation: OPERATION,
                    status: 503,
                    retry_after: None,
                    body: body.clone(),
                })
            },
            || start,
            |_| panic!("permanent refusal must not retry"),
        )
        .unwrap_err();
        assert!(
            matches!(error.downcast_ref::<iroha::Error>(), Some(iroha::Error::Http { status: 503, body: original, .. }) if *original == body)
        );
        assert!(!error.to_string().contains("UNPRINTED_SUFFIX"));
        let escaped = contextualize(
            iroha::Error::Http {
                operation: OPERATION,
                status: 503,
                retry_after: None,
                body: b"\x1b[31m\n\xff".to_vec(),
            },
            false,
        )
        .to_string();
        assert!(!escaped.contains('\x1b') && !escaped.contains('\n'));
    }
}
