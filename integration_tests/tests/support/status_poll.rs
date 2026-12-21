//! Bounded diagnostic-only polling for network fixtures.
//!
//! A status height schedules proof reads and never establishes a transaction
//! outcome. Retries are limited to diagnostic requests.

use eyre::{Report, Result, eyre};
use iroha::{Error, StatusFailureReason, TransportErrorKind};
use iroha_torii_shared::status::Status;
use std::{future::Future, time::Duration};
use tokio::time::Instant;

const POLL_INTERVAL: Duration = Duration::from_millis(200);

// One-shot observations inherit the configured HTTP request bound. An explicitly
// unlimited request configuration still needs a finite fixture observation budget;
// only that case uses the SDK's fixed default request timeout.
fn request_deadline(timeout: Duration) -> Result<Instant> {
    let timeout = if timeout.is_zero() {
        iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT
    } else {
        timeout
    };
    Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| eyre!("diagnostic request deadline cannot be represented"))
}

pub async fn read_once<F, Fut>(timeout: Duration, read: F) -> Result<Status>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Status>>,
{
    read_until(request_deadline(timeout)?, read).await
}

/// Read a blocking fixture's diagnostic snapshot under one configured request deadline.
/// Run the async GET on the network runtime so the deadline can also bound a pending read.
pub(crate) fn read_client(
    rt: &tokio::runtime::Runtime,
    client: &iroha::blocking::Client,
) -> Result<Status> {
    let api = client.client();
    rt.block_on(read_once(api.torii_request_timeout(), || async {
        api.status().get().await.map_err(Into::into)
    }))
}

fn deadline_error(last: Option<Report>) -> Report {
    const MESSAGE: &str = "diagnostic status observation deadline exhausted";
    last.map_or_else(|| eyre!(MESSAGE), |error| error.wrap_err(MESSAGE))
}

/// Retry typed local admission refusals and at most one lost diagnostic GET
/// under the caller's original deadline. Only a successful read supplies a locator.
pub async fn read_until<F, Fut>(deadline: Instant, mut read: F) -> Result<Status>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Status>>,
{
    let mut last = None;
    let mut first_transport_error = None;
    loop {
        if Instant::now() >= deadline {
            return Err(deadline_error(last));
        }
        let result = match tokio::time::timeout_at(deadline, read()).await {
            Ok(result) => result,
            Err(_) => return Err(deadline_error(last)),
        };
        match result {
            Ok(status) => {
                if Instant::now() >= deadline {
                    return Err(deadline_error(last));
                }
                return Ok(status);
            }
            Err(error) => {
                let delay = match error.downcast_ref::<Error>() {
                    Some(Error::StatusUnavailable {
                        reason:
                            Some(
                                StatusFailureReason::StateBusy
                                | StatusFailureReason::MailboxUnavailable,
                            ),
                        retry_after,
                    }) => POLL_INTERVAL.max(retry_after.unwrap_or_default()),
                    // A retained client can lose its pooled connection across a
                    // peer restart. The HTTP stack can close before a response
                    // without exposing an OS error. Never match diagnostic text.
                    Some(Error::Transport {
                        operation: "diagnostic.status",
                        kind:
                            kind @ (TransportErrorKind::Other
                            | TransportErrorKind::Io(
                                std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::ConnectionRefused
                                | std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::NotConnected
                                | std::io::ErrorKind::UnexpectedEof,
                            )),
                        ..
                    }) => {
                        if let Some(first) = first_transport_error {
                            let context = format!(
                                "diagnostic status GET transport failed twice ({first:?}, {kind:?})"
                            );
                            return Err(error.wrap_err(context));
                        }
                        first_transport_error = Some(*kind);
                        POLL_INTERVAL
                    }
                    _ => return Err(error),
                };
                last = Some(error);
                if Instant::now() >= deadline {
                    return Err(deadline_error(last));
                }
                let wake = Instant::now()
                    .checked_add(delay)
                    .unwrap_or(deadline)
                    .min(deadline);
                // Only the bounded retry timer bypasses cooperative accounting.
                // At the shared deadline it must return the retained cause before
                // a surrounding phase timeout can replace it with generic Elapsed.
                // HTTP reads retain their normal budget and the same hard deadline.
                tokio::task::unconstrained(tokio::time::sleep_until(wake)).await;
            }
        }
    }
}

/// Observe unchanged diagnostic heights for a minimum interval under one phase bound.
/// Start a complete final round at or after the observation threshold so that even
/// the first validator is sampled again. Every read shares the original deadline.
pub async fn observe_idle_until<F, Fut>(
    deadline: Instant,
    minimum: Duration,
    mut read_round: F,
) -> Result<()>
where
    F: FnMut(Instant) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let observed_until = Instant::now()
        .checked_add(minimum)
        .ok_or_else(|| eyre!("AMX idle observation interval cannot be represented"))?;
    loop {
        if Instant::now() >= deadline {
            return Err(deadline_error(None));
        }
        let final_round = Instant::now() >= observed_until;
        tokio::time::timeout_at(deadline, read_round(deadline))
            .await
            .map_err(|_| deadline_error(None))??;
        if Instant::now() >= deadline {
            return Err(deadline_error(None));
        }
        if final_round {
            return Ok(());
        }
        let wake = Instant::now()
            .checked_add(POLL_INTERVAL)
            .unwrap_or(deadline)
            .min(observed_until)
            .min(deadline);
        tokio::time::sleep_until(wake).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::VecDeque, future};

    #[test]
    fn read_client_retries_only_the_status_get_and_preserves_terminal_errors() -> Result<()> {
        use iroha::http::{HttpTransport, Response, TransportFuture, TransportRequest};
        use iroha_crypto::{Hash, HashOf};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Debug, Default)]
        struct Reads(AtomicUsize);
        impl HttpTransport for Reads {
            fn send_blocking(&self, _: TransportRequest) -> Result<Response<Vec<u8>>> {
                panic!("the fixture runtime must drive each status request")
            }

            fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
                Box::pin(async move {
                    assert_eq!(request.method, iroha::http::Method::GET);
                    assert_eq!(request.url.path(), "/status");
                    assert!(request.body.is_empty());
                    let response = Response::builder().header("content-type", "application/json");
                    Ok(match self.0.fetch_add(1, Ordering::Relaxed) {
                        0 => response
                            .status(503)
                            .header("x-iroha-reject-code", StatusFailureReason::StateBusy.code())
                            .body(Vec::new())?,
                        1 => response.status(200).body(norito::json::to_vec(&Status {
                            blocks: 17,
                            blocks_non_empty: 9,
                            ..Status::default()
                        })?)?,
                        2 => response.status(401).body(b"api_token_required".to_vec())?,
                        3 => response
                            .status(503)
                            .header(
                                "x-iroha-reject-code",
                                StatusFailureReason::MailboxUnavailable.code(),
                            )
                            .header("retry-after", "30")
                            .body(Vec::new())?,
                        _ => panic!("unexpected status retry"),
                    })
                })
            }
        }

        let config = iroha::config::Config {
            chain: "status-observation-test".into(),
            network_id: iroha_data_model::NetworkId::from_genesis_hash(
                HashOf::from_untyped_unchecked(Hash::prehashed([0xA5; Hash::LENGTH])),
            ),
            key_pair: iroha_test_samples::ALICE_KEYPAIR.clone(),
            account: iroha_test_samples::ALICE_ID.clone(),
            account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
            http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
            torii_api_url: "http://status-observation.invalid/".parse().unwrap(),
            torii_request_timeout: Duration::from_secs(2),
            basic_auth: None,
            api_token: None,
            transaction_add_nonce: false,
            transaction_ttl: Duration::from_secs(5),
            transaction_status_timeout: Duration::from_secs(10),
            sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
            sorafs_anonymity_policy: iroha_service_model::soranet::AnonymityPolicy::default(),
            sorafs_rollout_phase: iroha_service_model::soranet::RolloutPhase::default(),
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()?;
        let reads = Arc::new(Reads::default());
        let client = iroha::blocking::Client::with_http_transport(config, reads.clone())?;
        let start = rt.block_on(async { Instant::now() });
        let status = read_client(&rt, &client)?;
        assert_eq!((status.blocks, status.blocks_non_empty), (17, 9));
        let error = read_client(&rt, &client).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::Http { status: 401, body, .. }) if body == b"api_token_required"
        ));
        assert_eq!(rt.block_on(async { Instant::now() }) - start, POLL_INTERVAL);
        let error = read_client(&rt, &client).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::StatusUnavailable {
                reason: Some(StatusFailureReason::MailboxUnavailable),
                retry_after: Some(delay),
            }) if *delay == Duration::from_secs(30)
        ));
        assert_eq!(
            rt.block_on(async { Instant::now() }) - start,
            POLL_INTERVAL + Duration::from_secs(2)
        );
        assert_eq!(reads.0.load(Ordering::Relaxed), 4);
        Ok(())
    }

    fn busy(reason: StatusFailureReason, retry_after: Option<Duration>) -> Report {
        Error::StatusUnavailable {
            reason: Some(reason),
            retry_after,
        }
        .into()
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_nested_deadline_retains_capacity_after_coop_budget_exhaustion() {
        for reason in [
            StatusFailureReason::StateBusy,
            StatusFailureReason::MailboxUnavailable,
        ] {
            let start = Instant::now();
            let deadline = start + Duration::from_secs(2);
            let reads = Cell::new(0);
            let error = observe_idle_until(deadline, Duration::from_secs(3), |read_deadline| {
                let reads = &reads;
                async move {
                    read_until(read_deadline, || {
                        reads.set(reads.get() + 1);
                        async move {
                            // The outer and HTTP deadlines are equal. Tokio polls the
                            // read first, so a ready response can exhaust the task's
                            // cooperative budget before the retry timer is polled.
                            tokio::time::sleep_until(read_deadline).await;
                            while tokio::task::coop::has_budget_remaining() {
                                tokio::task::consume_budget().await;
                            }
                            Err(busy(reason, Some(Duration::from_secs(30)))
                                .wrap_err("original final capacity response"))
                        }
                    })
                    .await?;
                    Ok(())
                }
            })
            .await
            .unwrap_err();
            assert_eq!(reads.get(), 1);
            assert_eq!(Instant::now() - start, Duration::from_secs(2));
            assert!(matches!(
                error.downcast_ref::<Error>(),
                Some(Error::StatusUnavailable {
                    reason: Some(actual),
                    retry_after: Some(delay),
                }) if *actual == reason && *delay == Duration::from_secs(30)
            ));
            assert!(format!("{error:?}").contains("original final capacity response"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_observation_resamples_every_peer_after_a_slow_round_crosses_the_minimum() {
        let start = Instant::now();
        let phase_deadline = start + Duration::from_secs(10);
        let rounds = Cell::new(0);
        observe_idle_until(phase_deadline, Duration::from_secs(3), |read_deadline| {
            rounds.set(rounds.get() + 1);
            async move {
                read_until(read_deadline, || async {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    Ok(Status::default())
                })
                .await?;
                Ok(())
            }
        })
        .await
        .expect("a healthy final round can finish after the minimum observation threshold");
        assert_eq!(rounds.get(), 3);
        assert_eq!(Instant::now() - start, Duration::from_millis(6_200));
        assert!(Instant::now() < phase_deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_observation_catches_late_progress_on_the_first_peer() {
        let start = Instant::now();
        let minimum = Duration::from_secs(3);
        let error = observe_idle_until(start + Duration::from_secs(5), minimum, |_| async {
            if start.elapsed() >= minimum {
                return Err(eyre!("first validator advanced"));
            }
            // A second validator responds after the threshold.
            tokio::time::sleep(Duration::from_secs(4)).await;
            Ok(())
        })
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "first validator advanced");
    }

    #[tokio::test(start_paused = true)]
    async fn idle_observation_retains_one_phase_deadline_during_capacity_wait() {
        let start = Instant::now();
        let reads = Cell::new(0);
        let error = observe_idle_until(
            start + Duration::from_secs(2),
            Duration::from_secs(3),
            |read_deadline| {
                let reads = &reads;
                async move {
                    read_until(read_deadline, || {
                        reads.set(reads.get() + 1);
                        future::ready(Err(busy(
                            StatusFailureReason::StateBusy,
                            Some(Duration::from_secs(30)),
                        )))
                    })
                    .await?;
                    Ok(())
                }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(reads.get(), 1);
        assert_eq!(Instant::now() - start, Duration::from_secs(2));
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::StatusUnavailable {
                reason: Some(StatusFailureReason::StateBusy),
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_observation_expires_before_another_round_and_never_swallows_auth() {
        let start = Instant::now();
        let rounds = Cell::new(0);
        let _ = observe_idle_until(start, Duration::from_secs(3), |_| {
            rounds.set(rounds.get() + 1);
            future::ready(Ok(()))
        })
        .await
        .unwrap_err();
        assert_eq!(rounds.get(), 0);
        let error = observe_idle_until(
            start + Duration::from_secs(120),
            Duration::from_secs(3),
            |_| {
                rounds.set(rounds.get() + 1);
                future::ready(Err(Error::Http {
                    operation: "diagnostic.status",
                    status: 401,
                    retry_after: None,
                    body: b"api_token_required".to_vec(),
                }
                .into()))
            },
        )
        .await
        .unwrap_err();
        assert_eq!(rounds.get(), 1);
        assert_eq!(Instant::now(), start);
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::Http { status: 401, .. })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_one_shot_uses_configured_timeout_and_only_zero_uses_sdk_default() {
        let start = Instant::now();
        assert_eq!(
            request_deadline(Duration::from_secs(9)).unwrap(),
            start + Duration::from_secs(9)
        );
        assert_eq!(
            request_deadline(Duration::ZERO).unwrap(),
            start + iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT
        );
        let reads = Cell::new(0);
        let error = read_once(Duration::from_secs(3), || {
            reads.set(reads.get() + 1);
            future::ready(Err(busy(
                StatusFailureReason::StateBusy,
                Some(Duration::from_secs(30)),
            )))
        })
        .await
        .unwrap_err();
        assert_eq!(reads.get(), 1);
        assert_eq!(Instant::now() - start, Duration::from_secs(3));
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::StatusUnavailable {
                reason: Some(StatusFailureReason::StateBusy),
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_retries_only_typed_capacity_then_returns_success() {
        let start = Instant::now();
        let reads = Cell::new(0);
        let mut responses = VecDeque::from([
            Err(busy(StatusFailureReason::StateBusy, None)),
            Err(busy(
                StatusFailureReason::MailboxUnavailable,
                Some(Duration::from_secs(1)),
            )),
            Ok(Status {
                blocks: 7,
                ..Status::default()
            }),
        ]);
        let status = read_until(start + Duration::from_secs(5), || {
            reads.set(reads.get() + 1);
            future::ready(responses.pop_front().expect("no extra read"))
        })
        .await
        .unwrap();
        assert_eq!(status.blocks, 7);
        assert_eq!(reads.get(), 3);
        assert_eq!(Instant::now() - start, Duration::from_millis(1_200));
    }

    #[tokio::test(start_paused = true)]
    async fn busy_then_lost_status_get_uses_only_the_fresh_height_within_one_deadline() {
        for (retry_after, expected_wait) in [
            (None, Duration::from_millis(200)),
            (Some(Duration::from_millis(75)), Duration::from_millis(200)),
            (Some(Duration::from_secs(2)), Duration::from_secs(2)),
        ] {
            let start = Instant::now();
            let mut responses = [
                Err(busy(StatusFailureReason::StateBusy, retry_after)),
                Err(Error::Transport {
                    operation: "diagnostic.status",
                    kind: TransportErrorKind::Io(std::io::ErrorKind::ConnectionReset),
                    details: "lost status connection".to_owned(),
                }
                .into()),
                Ok(Status {
                    blocks: 4,
                    ..Status::default()
                }),
            ]
            .into_iter();
            let fresh = read_until(start + Duration::from_secs(3), || {
                future::ready(responses.next().expect("no extra read"))
            })
            .await
            .unwrap();
            assert_eq!(fresh.blocks, 4);
            assert_eq!(responses.len(), 0);
            assert_eq!(Instant::now() - start, expected_wait + POLL_INTERVAL);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_retry_after_exhausts_original_deadline_without_extra_dispatch() {
        let start = Instant::now();
        let reads = Cell::new(0);
        let error = read_until(start + Duration::from_secs(2), || {
            reads.set(reads.get() + 1);
            future::ready(Err(busy(
                StatusFailureReason::StateBusy,
                Some(Duration::from_secs(30)),
            )))
        })
        .await
        .unwrap_err();
        assert_eq!(reads.get(), 1);
        assert_eq!(Instant::now() - start, Duration::from_secs(2));
        assert!(
            matches!(error.downcast_ref::<Error>(), Some(Error::StatusUnavailable { reason: Some(StatusFailureReason::StateBusy), retry_after: Some(delay) }) if *delay == Duration::from_secs(30))
        );
        assert!(error.to_string().contains("observation deadline exhausted"));
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_pending_http_shares_deadline_and_retains_last_capacity_cause() {
        let start = Instant::now();
        let reads = Cell::new(0);
        let error = read_until(start + Duration::from_secs(2), || {
            reads.set(reads.get() + 1);
            let first = reads.get() == 1;
            async move {
                if first {
                    Err(busy(StatusFailureReason::MailboxUnavailable, None))
                } else {
                    future::pending::<Result<Status>>().await
                }
            }
        })
        .await
        .unwrap_err();
        assert_eq!(reads.get(), 2);
        assert_eq!(Instant::now() - start, Duration::from_secs(2));
        assert!(matches!(
            error.downcast_ref::<Error>(),
            Some(Error::StatusUnavailable {
                reason: Some(StatusFailureReason::MailboxUnavailable),
                ..
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn lost_diagnostic_get_retries_once_without_renewing_the_phase() {
        let lost = |kind| {
            Report::new(Error::Transport {
                operation: "diagnostic.status",
                kind,
                details: "connection closed before a status response".to_owned(),
            })
        };
        for kind in [
            TransportErrorKind::Other,
            TransportErrorKind::Io(std::io::ErrorKind::BrokenPipe),
            TransportErrorKind::Io(std::io::ErrorKind::ConnectionAborted),
            TransportErrorKind::Io(std::io::ErrorKind::ConnectionRefused),
            TransportErrorKind::Io(std::io::ErrorKind::ConnectionReset),
            TransportErrorKind::Io(std::io::ErrorKind::NotConnected),
            TransportErrorKind::Io(std::io::ErrorKind::UnexpectedEof),
        ] {
            let start = Instant::now();
            let mut reads = [
                Err(lost(kind)),
                Ok(Status {
                    blocks: 7,
                    ..Status::default()
                }),
            ]
            .into_iter();
            let observed = read_until(start + Duration::from_secs(1), || {
                future::ready(reads.next().expect("extra status read"))
            })
            .await
            .unwrap();
            assert_eq!(observed.blocks, 7);
            assert_eq!(Instant::now() - start, POLL_INTERVAL);

            let mut reads = [
                Err(lost(kind)),
                Err(busy(StatusFailureReason::StateBusy, None)),
                Err(lost(kind)),
            ]
            .into_iter();
            let error = read_until(Instant::now() + Duration::from_secs(1), || {
                future::ready(
                    reads
                        .next()
                        .expect("capacity cannot renew the transport retry"),
                )
            })
            .await
            .unwrap_err();
            assert_eq!(reads.len(), 0);
            assert_eq!(
                error.to_string(),
                format!("diagnostic status GET transport failed twice ({kind:?}, {kind:?})")
            );
            assert!(
                matches!(error.downcast_ref::<Error>(), Some(Error::Transport { kind: actual, .. }) if *actual == kind)
            );

            let mut original = Some(lost(kind));
            let error = read_until(Instant::now() + POLL_INTERVAL, || {
                future::ready(Err(original.take().expect("read after deadline")))
            })
            .await
            .unwrap_err();
            assert!(
                matches!(error.downcast_ref::<Error>(), Some(Error::Transport { kind: actual, .. }) if *actual == kind)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_refuses_auth_integrity_proof_and_unclassified_errors_immediately() {
        let mut failures = [
            StatusFailureReason::Disabled,
            StatusFailureReason::ActorClosed,
            StatusFailureReason::DeadlineElapsed,
            StatusFailureReason::StateUnavailable,
            StatusFailureReason::CheckpointChanged,
            StatusFailureReason::MissingBlock,
            StatusFailureReason::JournalMismatch,
            StatusFailureReason::CounterOverflow,
            StatusFailureReason::CounterMismatch,
            StatusFailureReason::MetricsStale,
            StatusFailureReason::ProfileRestricted,
        ]
        .into_iter()
        .map(|reason| busy(reason, Some(Duration::from_secs(1))))
        .collect::<Vec<_>>();
        for (operation, kind) in [
            ("sumeragi.finality", TransportErrorKind::Other),
            (
                "diagnostic.status",
                TransportErrorKind::Io(std::io::ErrorKind::PermissionDenied),
            ),
        ] {
            failures.push(
                Error::Transport {
                    operation,
                    kind,
                    details: "connection reset".to_owned(),
                }
                .into(),
            );
        }
        failures.push(
            Error::StatusUnavailable {
                reason: None,
                retry_after: None,
            }
            .into(),
        );
        for status in [401, 403, 429, 503] {
            failures.push(
                Error::Http {
                    operation: "diagnostic.status",
                    status,
                    retry_after: Some(Duration::from_secs(1)),
                    body: b"status_state_busy".to_vec(),
                }
                .into(),
            );
        }
        failures.push(
            Error::Decode {
                operation: "sumeragi.finality",
                details: "invalid original proof".into(),
            }
            .into(),
        );
        for error in failures {
            let expected = format!("{error:?}");
            let start = Instant::now();
            let reads = Cell::new(0);
            let mut original = Some(error);
            let error = read_until(start + Duration::from_secs(2), || {
                reads.set(reads.get() + 1);
                future::ready(Err(original.take().expect("terminal errors cannot retry")))
            })
            .await
            .unwrap_err();
            assert_eq!(
                format!("{error:?}"),
                expected,
                "move the original error unchanged"
            );
            assert_eq!(reads.get(), 1);
            assert_eq!(Instant::now(), start);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_expired_deadline_never_constructs_a_read() {
        let reads = Cell::new(0);
        let _ = read_until(Instant::now(), || {
            reads.set(reads.get() + 1);
            future::ready(Ok(Status::default()))
        })
        .await
        .unwrap_err();
        assert_eq!(reads.get(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn status_poll_rejects_success_finishing_after_deadline() {
        let start = Instant::now();
        let reads = Cell::new(0);
        let _ = read_until(start + Duration::from_secs(1), || {
            reads.set(reads.get() + 1);
            async {
                tokio::time::advance(Duration::from_secs(2)).await;
                Ok(Status::default())
            }
        })
        .await
        .unwrap_err();
        assert_eq!(reads.get(), 1);
    }
}
