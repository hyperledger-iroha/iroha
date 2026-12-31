//! Fetcher cancellation and concurrent polling regressions against actual sockets.

use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinHandle,
};

// Long-running HTTP servers need cancellation. A panic always fails the test,
// even if the server stopped before we could request cancellation.
pub(crate) async fn finish_server(server: JoinHandle<()>, cancel: bool) {
    if cancel {
        server.abort();
    }
    if let Err(error) = server.await {
        if error.is_panic() {
            std::panic::resume_unwind(error.into_panic());
        }
        assert!(
            cancel && error.is_cancelled(),
            "unexpected server exit: {error}"
        );
    }
}

#[tokio::test]
async fn server_join_preserves_the_original_panic_payload() {
    let server = tokio::spawn(async {
        std::panic::resume_unwind(Box::new(42_u32));
    });
    let error = tokio::spawn(finish_server(server, false))
        .await
        .unwrap_err();
    assert_eq!(error.into_panic().downcast_ref::<u32>(), Some(&42));
}

#[tokio::test]
async fn poller_panic_reaches_the_monitor_with_or_without_another_sender() {
    for keep_open in [true, false] {
        let (tx, rx) = mpsc::channel(1);
        let _other_peer = keep_open.then_some(tx);
        let mut workers = JoinSet::new();
        workers.spawn(async {
            // Let recv observe a closed channel before the last join is ready.
            tokio::task::yield_now().await;
            std::panic::resume_unwind(Box::new(42_u32));
        });
        let mut fetcher = PeerFetcher { rx, workers };
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            tokio::spawn(async move { fetcher.recv().await }),
        )
        .await
        .expect("worker failure must wake the monitor")
        .expect_err("a panic must not become a normal end of updates");
        assert_eq!(error.into_panic().downcast_ref::<u32>(), Some(&42));
    }
}

#[tokio::test]
async fn final_poll_is_delivered_before_clean_channel_closure() {
    let (tx, rx) = mpsc::channel(1);
    let mut workers = JoinSet::new();
    workers.spawn(async move {
        tx.send(PeerUpdate {
            index: 3,
            snapshot: PeerSnapshot::default(),
        })
        .await
        .unwrap();
    });
    let mut fetcher = PeerFetcher { rx, workers };
    assert_eq!(fetcher.recv().await.unwrap().index, 3);
    assert!(fetcher.recv().await.is_none());
}

async fn request_headers(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        bytes.push(stream.read_u8().await.unwrap());
        assert!(bytes.len() < 8192);
    }
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn polls_status_and_metrics_concurrently() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut connections = Vec::new();
        // Neither endpoint responds until both requests have arrived.
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = request_headers(&mut stream).await;
            connections.push((stream, request));
        }
        for (mut stream, request) in connections {
            let body = if request.starts_with("GET /status ") {
                support::status_body()
            } else {
                "block_gas_used 42\n"
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let client = PollingClient::new().unwrap();
    let update = tokio::time::timeout(Duration::from_secs(1), fetch_once(&client, 3, &endpoint))
        .await
        .unwrap();
    assert_eq!(update.index, 3);
    let status = update.snapshot.status.unwrap();
    assert_eq!(status.blocks, 4);
    assert_eq!(status.uptime.0, Duration::from_millis(123_456));
    assert_eq!(status.sumeragi.unwrap().tx_queue_capacity, 19);
    assert_eq!(status.dataspace_catalog[0].dataspace_id, 3);
    assert_eq!(update.snapshot.metrics.gas_used, Some(42));
    assert_eq!(update.snapshot.notices.len(), 1);
    assert_eq!(
        update.snapshot.notices[0].kind,
        NoticeKind::SmHelpersAdvertised
    );
    finish_server(server, false).await;
}

#[tokio::test]
async fn dropping_fetcher_cancels_status_metrics_and_consensus_requests() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (started_tx, started_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut connections = Vec::new();
        let mut paths = std::collections::BTreeSet::new();
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = request_headers(&mut stream).await;
            paths.insert(request.split_whitespace().nth(1).unwrap().to_owned());
            connections.push(stream);
        }
        assert_eq!(
            paths.into_iter().collect::<Vec<_>>(),
            [
                "/metrics",
                "/status",
                "/v1/sumeragi/lanes",
                "/v1/sumeragi/status"
            ]
        );
        started_tx.send(()).unwrap();
        for mut stream in connections {
            let mut byte = [0];
            let read = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut byte))
                .await
                .unwrap();
            assert!(
                matches!(read, Ok(0) | Err(_)),
                "fetcher drop releases requests"
            );
        }
    });
    let fetcher = PeerFetcher::new(vec![endpoint], Duration::from_secs(60), None).unwrap();
    tokio::time::timeout(Duration::from_secs(1), started_rx)
        .await
        .unwrap()
        .unwrap();
    drop(fetcher);
    finish_server(server, false).await;
}

#[tokio::test]
async fn http_failures_keep_endpoint_specific_notice_kinds() {
    for (status, metrics, expected_status, expected_metrics) in [
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 131073\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 524289\r\n\r\n",
            NoticeKind::StatusPayloadTooLarge,
            NoticeKind::MetricsPayloadTooLarge,
        ),
        (
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n",
            NoticeKind::StatusUnavailable,
            NoticeKind::MetricsFetchFailed,
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nbad",
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nbad",
            NoticeKind::StatusParseFailed,
            NoticeKind::MetricsParseFailed,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = request_headers(&mut stream).await;
                let response = if request.starts_with("GET /status ") {
                    status
                } else {
                    metrics
                };
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let result = fetch_once(&PollingClient::new().unwrap(), 0, &endpoint).await;
        assert_eq!(
            result
                .snapshot
                .notices
                .iter()
                .map(|notice| notice.kind)
                .collect::<Vec<_>>(),
            [expected_status, expected_metrics]
        );
        assert_eq!(
            result.snapshot.primary_notice().unwrap().kind,
            expected_status
        );
        assert_eq!(
            result.snapshot.primary_notice().unwrap().level,
            NoticeLevel::Warning
        );
        assert!(result.snapshot.status.is_none());
        assert_eq!(result.snapshot.metrics, MetricsSnapshot::default());
        finish_server(server, false).await;
    }
}

#[tokio::test]
async fn optional_metrics_restrictions_are_distinct_from_service_failures() {
    use iroha_torii_shared::ErrorEnvelope;
    let restricted = json::to_json(&ErrorEnvelope::new(
        "telemetry_profile_restricted",
        "telemetry endpoint `metrics` disabled by profile `Operator`",
    ))
    .unwrap();
    let unavailable =
        json::to_json(&ErrorEnvelope::new("service_unavailable", "try later")).unwrap();
    for (code, body, kind, level) in [
        (
            StatusCode::FORBIDDEN,
            String::new(),
            NoticeKind::MetricsUnavailable,
            NoticeLevel::Info,
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            restricted,
            NoticeKind::MetricsUnavailable,
            NoticeLevel::Info,
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            unavailable,
            NoticeKind::MetricsFetchFailed,
            NoticeLevel::Warning,
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            " ".repeat(4097),
            NoticeKind::MetricsFetchFailed,
            NoticeLevel::Warning,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let app = axum::Router::new()
                .route(
                    "/status",
                    axum::routing::get(|| async { support::status_body() }),
                )
                .route(
                    "/metrics",
                    axum::routing::get(move || {
                        let body = body.clone();
                        async move {
                            (
                                code,
                                [(axum::http::header::CONTENT_TYPE, "application/json")],
                                body,
                            )
                        }
                    }),
                );
            axum::serve(listener, app).await.unwrap();
        });
        let update = fetch_once(&PollingClient::new().unwrap(), 0, &endpoint).await;
        let snapshot = update.snapshot;
        assert!(snapshot.status.is_some());
        assert_eq!(snapshot.metrics, MetricsSnapshot::default());
        let notice = snapshot.primary_notice().unwrap();
        assert_eq!(notice.kind, kind);
        assert_eq!(notice.level, level);
        finish_server(server, true).await;
    }
}

#[tokio::test]
async fn status_retries_only_one_explicitly_busy_snapshot() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const BUSY: &str = "status_state_busy";
    let client = PollingClient::new().unwrap();
    for (codes, backoff, succeeds, expected) in [
        (vec![BUSY], vec![], true, 2),
        (vec![BUSY], vec![], false, 2),
        (vec![BUSY], vec!["1"], true, 2),
        (vec![BUSY], vec!["10"], false, 1),
        (vec![BUSY], vec!["invalid"], false, 1),
        (vec![BUSY], vec!["0", "1"], false, 1),
        (vec![BUSY, BUSY], vec![], false, 1),
        (vec!["status_journal_mismatch"], vec![], false, 1),
        (vec![], vec![], false, 1),
    ] {
        let classified = codes == [BUSY];
        let torii_backoff = backoff == ["1"];
        let calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&calls);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/status", listener.local_addr().unwrap());
        let route = axum::routing::get(move || {
            let attempt = count.fetch_add(1, Ordering::SeqCst);
            let codes = codes.clone();
            let backoff = backoff.clone();
            async move {
                use axum::response::IntoResponse as _;
                if succeeds && attempt == 1 {
                    return support::status_body().into_response();
                }
                let mut response = StatusCode::SERVICE_UNAVAILABLE.into_response();
                for code in codes {
                    response
                        .headers_mut()
                        .append("x-iroha-reject-code", code.parse().unwrap());
                }
                for delay in backoff {
                    response
                        .headers_mut()
                        .append("retry-after", delay.parse().unwrap());
                }
                response
            }
        });
        let server = tokio::spawn(async move {
            axum::serve(listener, axum::Router::new().route("/status", route))
                .await
                .unwrap();
        });
        let start = tokio::time::Instant::now();
        let result = fetch_status(&client, &url).await;
        if torii_backoff {
            assert!(start.elapsed() >= Duration::from_secs(1));
        }
        assert_eq!(calls.load(Ordering::SeqCst), expected);
        if succeeds {
            assert!(result.is_ok(), "{result:?}");
        } else {
            let notice = result.unwrap_err();
            assert_eq!(notice.kind, NoticeKind::StatusUnavailable);
            assert_eq!(notice.message.contains(BUSY), classified);
        }
        finish_server(server, true).await;
    }
}

#[tokio::test]
async fn empty_partial_or_scalar_uptime_status_is_invalid_not_offline() {
    let mut scalar: json::Value = json::from_json(support::status_body()).unwrap();
    scalar
        .as_object_mut()
        .unwrap()
        .insert("uptime".into(), json::Value::from(123_u64));
    let scalar = json::to_json(&scalar).unwrap();
    let client = PollingClient::new().unwrap();
    for body in ["", "{}", r#"{"blocks":7}"#, scalar.as_str()] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/status", listener.local_addr().unwrap());
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            request_headers(&mut stream).await;
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let notice = fetch_status(&client, &url).await.unwrap_err();
        assert_eq!(notice.kind, NoticeKind::StatusParseFailed);
        assert_eq!(notice.level, NoticeLevel::Warning);
        finish_server(server, false).await;
    }
}

#[tokio::test]
async fn closed_listener_reports_a_connection_failure_without_repeating_the_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/status", listener.local_addr().unwrap());
    drop(listener);
    let notice = fetch_status(&PollingClient::new().unwrap(), &url)
        .await
        .unwrap_err();
    assert_eq!(notice.kind, NoticeKind::StatusFetchFailed);
    assert_eq!(
        notice.message,
        format!("GET {url} failed: connection failed")
    );
}

#[tokio::test]
async fn transport_failure_is_distinct_from_an_http_error_response() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/status", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        request_headers(&mut stream).await;
        // End the stream without sending an HTTP response.
    });
    let notice = fetch_status(&PollingClient::new().unwrap(), &url)
        .await
        .unwrap_err();
    assert_eq!(notice.kind, NoticeKind::StatusFetchFailed);
    assert_eq!(notice.level, NoticeLevel::Critical);
    finish_server(server, false).await;
}

#[tokio::test]
async fn an_interrupted_body_on_any_route_still_establishes_reachability() {
    for route in [
        "/status",
        "/metrics",
        "/v1/sumeragi/status",
        "/v1/sumeragi/lanes",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = request_headers(&mut stream).await;
                if request.split_whitespace().nth(1) == Some(route) {
                    // The last working endpoint returns headers and starts
                    // its body. The other requests end before headers arrive.
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{}",
                        )
                        .await
                        .unwrap();
                }
            }
        });
        let op = crate::operator::tests::fixture();
        let mut fetcher =
            PeerFetcher::new(vec![endpoint], Duration::from_secs(60), Some(op)).unwrap();
        let update = tokio::time::timeout(Duration::from_secs(5), fetcher.recv())
            .await
            .unwrap()
            .unwrap();
        finish_server(server, false).await;
        let sample = update.snapshot;
        assert!(sample.received_response(), "{route}: {sample:?}");
        assert!(sample.status.is_none());
        assert!(sample.details.global.is_none() && sample.details.lanes.is_none());
        assert_eq!(sample.details.responded, route.starts_with("/v1/"));
        assert_eq!(
            sample.notices[0].kind,
            if route == "/status" {
                NoticeKind::StatusUnavailable
            } else {
                NoticeKind::StatusFetchFailed
            }
        );
        assert_eq!(
            sample.notices[1].kind,
            if route == "/metrics" {
                NoticeKind::MetricsFetchFailed
            } else {
                NoticeKind::MetricsTransportFailed
            }
        );
        for reason in [sample.details.global_error, sample.details.lanes_error] {
            assert!(!reason.unwrap().contains("200 OK"));
        }
    }
}

#[tokio::test]
async fn operator_headers_are_limited_to_direct_consensus_reads() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut signed = 0;
        let mut nonces = std::collections::BTreeSet::new();
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = request_headers(&mut stream).await;
            let route = request.split_whitespace().nth(1).unwrap();
            let operator = route.starts_with("/v1/sumeragi/");
            if route != "/metrics" {
                assert!(request.contains("accept: application/json"));
            }
            let response = if operator {
                signed += 1;
                assert!(request.contains("x-iroha-operator-signature: "));
                let nonce = request
                    .lines()
                    .find_map(|line| line.strip_prefix("x-iroha-operator-nonce: "))
                    .unwrap();
                assert!(nonces.insert(nonce.to_owned()));
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: /unexpected\r\nContent-Length: 0\r\n\r\n"
            } else {
                assert!(matches!(route, "/metrics" | "/status"));
                assert!(!request.contains("x-iroha-operator-"));
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
            };
            stream.write_all(response.as_bytes()).await.unwrap();
        }
        assert_eq!(signed, 2);
    });
    let op = crate::operator::tests::fixture();
    let mut fetcher = PeerFetcher::new(vec![endpoint], Duration::from_secs(60), Some(op)).unwrap();
    let update = tokio::time::timeout(Duration::from_secs(5), fetcher.recv())
        .await
        .unwrap()
        .unwrap();
    finish_server(server, false).await;
    assert!(update.snapshot.details.signed_read_failed());
    assert!(update.snapshot.details.lanes.is_none());
    for error in [
        update.snapshot.details.global_error,
        update.snapshot.details.lanes_error,
    ] {
        assert!(error.unwrap().starts_with("307"));
    }
}
