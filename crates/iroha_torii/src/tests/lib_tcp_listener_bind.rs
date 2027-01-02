//! HTTP listener custody, admission, and shutdown regressions.

use super::{
    Error, PipelineStatusCache, RefusedSockets, ShutdownOnDrop, SocketAdmission,
    ToriiCriticalWorker, ToriiCriticalWorkerExit, ToriiCriticalWorkerFailure,
    ValidatedToriiHttpTransport, WriteTimeoutIo, adopt_torii_tcp_listener, bind_torii_tcp_listener,
    observe_torii_connection_completion, rollback_torii_startup_workers, serve_torii_public,
    start_pipeline_status_projection_worker, supervise_torii_critical_workers,
};
use axum::{Router, body::Body, routing::get};
use iroha_config::parameters::actual::ToriiHttpTransport;
use iroha_futures::supervisor::ShutdownSignal;
use iroha_primitives::addr::SocketAddr;
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr as StdSocketAddr, SocketAddrV4},
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
};

#[test]
fn shutdown_guard_signals_when_start_future_is_dropped() {
    let shutdown = ShutdownSignal::new();
    {
        let _guard = ShutdownOnDrop::new(shutdown.clone());
        assert!(!shutdown.is_sent());
    }
    assert!(shutdown.is_sent());
}

#[test]
fn invalid_http_transport_is_rejected_before_serving() {
    let config = ToriiHttpTransport {
        max_connections: NonZeroUsize::new(1).expect("nonzero"),
        max_connections_per_ip: NonZeroUsize::new(2).expect("nonzero"),
        ..Default::default()
    };
    assert!(ValidatedToriiHttpTransport::new(config).is_err());

    let config = ToriiHttpTransport {
        header_read_timeout: Duration::ZERO,
        ..Default::default()
    };
    assert!(ValidatedToriiHttpTransport::new(config).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn panicked_http_connection_is_contained_to_its_socket() {
    let mut connections = JoinSet::new();
    connections.spawn(crate::panic_recovery::catch_async_recoverable(async move {
        assert!(
            iroha_panic_hook::is_suppressed(),
            "the physical connection future must run inside its recovery boundary"
        );
        panic!("injected attacker-controlled HTTP connection panic");
        #[allow(unreachable_code)]
        (
            StdSocketAddr::from((Ipv4Addr::LOCALHOST, 41_337)),
            Ok::<(), std::io::Error>(()),
        )
    }));

    let completion = connections
        .join_next()
        .await
        .expect("connection wrapper must produce a result");
    observe_torii_connection_completion(completion)
        .expect("a panicked connection must not terminate the listener");
    assert!(
        !iroha_panic_hook::is_suppressed(),
        "connection panic suppression must not leak into the listener"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn critical_worker_exit_fails_closed_and_stops_server() {
    let shutdown = ShutdownSignal::new();
    let server_shutdown = shutdown.clone();
    let result = supervise_torii_critical_workers(
        shutdown.clone(),
        vec![ToriiCriticalWorker {
            name: "probe",
            task: tokio::spawn(async { ToriiCriticalWorkerExit::UnexpectedExit }),
        }],
        async move {
            server_shutdown.receive().await;
            Ok(())
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(ToriiCriticalWorkerFailure::ExitedUnexpectedly("probe"))
    ));
    assert!(shutdown.is_sent());
}

#[tokio::test(flavor = "current_thread")]
async fn critical_workers_are_joined_on_graceful_shutdown() {
    let shutdown = ShutdownSignal::new();
    let worker_shutdown = shutdown.clone();
    let server_shutdown = shutdown.clone();
    let supervision = supervise_torii_critical_workers(
        shutdown.clone(),
        vec![ToriiCriticalWorker {
            name: "probe",
            task: tokio::spawn(async move {
                worker_shutdown.receive().await;
                ToriiCriticalWorkerExit::StoppedByShutdown
            }),
        }],
        async move {
            server_shutdown.receive().await;
            Ok(())
        },
    );
    tokio::pin!(supervision);
    tokio::task::yield_now().await;
    shutdown.send();
    assert!(matches!(supervision.await, Ok(Ok(()))));
}

#[tokio::test(flavor = "current_thread")]
async fn startup_rollback_signals_and_joins_every_started_worker() {
    let shutdown = ShutdownSignal::new();
    let worker_shutdown = shutdown.clone();
    let (stopping_tx, stopping_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let joined = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let joined_by_worker = std::sync::Arc::clone(&joined);
    let worker = ToriiCriticalWorker {
        name: "startup_probe",
        task: tokio::spawn(async move {
            worker_shutdown.receive().await;
            let _ = stopping_tx.send(());
            let _ = release_rx.await;
            joined_by_worker.store(true, std::sync::atomic::Ordering::Release);
            ToriiCriticalWorkerExit::StoppedByShutdown
        }),
    };
    let rollback_shutdown = shutdown.clone();
    let mut rollback = tokio::spawn(async move {
        rollback_torii_startup_workers(
            &rollback_shutdown,
            vec![worker],
            error_stack::Report::new(Error::StartServer),
        )
        .await
    });
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, stopping_rx)
        .await
        .expect("worker must promptly observe startup rollback")
        .expect("worker must report startup rollback");
    assert!(
        !rollback.is_finished(),
        "startup rollback must remain pending until the worker physically exits"
    );
    assert!(
        !joined.load(std::sync::atomic::Ordering::Acquire),
        "worker must still be running before its release signal"
    );
    release_tx.send(()).expect("release startup worker");
    let _failure = tokio::time::timeout(crate::test_utils::HANG_LIMIT, &mut rollback)
        .await
        .expect("startup rollback must finish after the worker exits")
        .expect("startup rollback task must join");
    assert!(shutdown.is_sent());
    assert!(joined.load(std::sync::atomic::Ordering::Acquire));
}

#[tokio::test(flavor = "current_thread")]
async fn panicked_critical_worker_stops_server_and_joins_siblings() {
    let shutdown = ShutdownSignal::new();
    let sibling_shutdown = shutdown.clone();
    let server_shutdown = shutdown.clone();
    let sibling_joined = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sibling_joined_by_task = std::sync::Arc::clone(&sibling_joined);
    let result = tokio::time::timeout(
        crate::test_utils::HANG_LIMIT,
        supervise_torii_critical_workers(
            shutdown.clone(),
            vec![
                ToriiCriticalWorker {
                    name: "panic_probe",
                    task: tokio::spawn(async { panic!("critical worker probe") }),
                },
                ToriiCriticalWorker {
                    name: "sibling_probe",
                    task: tokio::spawn(async move {
                        sibling_shutdown.receive().await;
                        sibling_joined_by_task.store(true, std::sync::atomic::Ordering::Release);
                        ToriiCriticalWorkerExit::StoppedByShutdown
                    }),
                },
            ],
            async move {
                server_shutdown.receive().await;
                Ok(())
            },
        ),
    )
    .await
    .expect("critical-worker supervision must drain within its shutdown bound");
    assert!(matches!(
        result,
        Err(ToriiCriticalWorkerFailure::Panicked("panic_probe"))
    ));
    assert!(shutdown.is_sent());
    assert!(sibling_joined.load(std::sync::atomic::Ordering::Acquire));
}

#[tokio::test(flavor = "current_thread")]
async fn closed_pipeline_projection_channel_is_a_critical_exit() {
    let (events, _) = tokio::sync::broadcast::channel(1);
    let shutdown = ShutdownSignal::new();
    let worker = start_pipeline_status_projection_worker(
        std::sync::Arc::new(PipelineStatusCache::new()),
        std::sync::Arc::new(iroha_core::state::State::new_for_testing(
            iroha_core::state::World::new(),
            iroha_core::kura::Kura::blank_kura_for_testing(),
            iroha_core::query::store::LiveQueryStore::start_test(),
        )),
        &events,
        shutdown,
    );
    drop(events);
    let exit = tokio::time::timeout(crate::test_utils::HANG_LIMIT, worker)
        .await
        .expect("pipeline projection worker should stop")
        .expect("pipeline projection worker should join");
    assert_eq!(exit, ToriiCriticalWorkerExit::UnexpectedExit);
}

#[tokio::test(flavor = "current_thread")]
async fn torii_reusable_tcp_listener_binds_loopback() {
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let listener = bind_torii_tcp_listener(SocketAddr::Ipv4(addr.into()))
        .expect("Torii reusable listener should bind");
    assert_ne!(
        listener
            .local_addr()
            .expect("listener has local addr")
            .port(),
        0,
        "OS should assign an ephemeral port"
    );
}
#[tokio::test(flavor = "current_thread")]
async fn torii_reusable_tcp_listener_rejects_active_listener() {
    let active =
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("active listener should bind");
    let addr = match active.local_addr().expect("active listener has local addr") {
        StdSocketAddr::V4(addr) => addr,
        StdSocketAddr::V6(_) => unreachable!("test binds IPv4 loopback"),
    };
    let err = bind_torii_tcp_listener(SocketAddr::Ipv4(addr.into()))
        .expect_err("active listener must not be shadowed by reusable bind");
    // A listener that holds exclusive address use also yields WSAEACCES
    // when a second Windows socket attempts a reusable bind.
    #[cfg(windows)]
    if err.raw_os_error() == Some(10013) {
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        return;
    }
    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
}

#[tokio::test(flavor = "current_thread")]
async fn torii_prebound_listener_preserves_bound_endpoint_and_pending_connection() {
    let original = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = original.local_addr().unwrap();
    let client = TcpStream::connect(address).await.unwrap();
    let listener = adopt_torii_tcp_listener(&address.into(), original).unwrap();
    assert_eq!(listener.local_addr().unwrap(), address);
    assert_eq!(
        std::net::TcpListener::bind(address).unwrap_err().kind(),
        std::io::ErrorKind::AddrInUse,
    );
    let (_, remote) = tokio::time::timeout(crate::test_utils::HANG_LIMIT, listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remote, client.local_addr().unwrap());
}

#[tokio::test(flavor = "current_thread")]
async fn torii_prebound_listener_rejects_different_endpoint_and_hostname() {
    for address in [
        SocketAddr::from(([127, 0, 0, 1], 0)),
        "localhost:1".parse().unwrap(),
    ] {
        let original = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let error = adopt_torii_tcp_listener(&address, original).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
#[test]
fn socket_admission_enforces_global_and_canonical_source_limits() {
    let admission = SocketAdmission::new(
        NonZeroUsize::new(2).expect("non-zero global limit"),
        NonZeroUsize::new(1).expect("non-zero per-IP limit"),
    );
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mapped_loopback = IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped());
    let other = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    let loopback_permit = admission
        .try_acquire(loopback)
        .expect("first source socket is admitted");
    assert!(
        admission.try_acquire(mapped_loopback).is_none(),
        "IPv4-mapped IPv6 must share the IPv4 source limit"
    );
    let other_permit = admission
        .try_acquire(other)
        .expect("second source socket is admitted");
    assert!(
        admission
            .try_acquire(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2)))
            .is_none(),
        "global socket limit must apply across source IPs"
    );
    drop(loopback_permit);
    let replacement = admission
        .try_acquire(mapped_loopback)
        .expect("dropping a permit immediately releases both counters");
    drop(replacement);
    drop(other_permit);
    let state = admission.state.lock();
    assert_eq!(state.active, 0);
    assert!(state.active_by_ip.is_empty());
}
#[test]
fn a_trusted_proxy_has_its_own_limit_and_leaves_direct_connections_a_reserve() {
    let limit = |count| NonZeroUsize::new(count).expect("non-zero limit");
    let admission = SocketAdmission::with_trusted_proxies(
        limit(4),
        limit(1),
        limit(3),
        Arc::new(crate::limits::parse_cidrs(&["127.0.0.1/32".to_owned()])),
    );
    let proxy = IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped());
    let direct = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    let mut proxied: Vec<_> = (0..3)
        .map(|_| admission.try_acquire(proxy).expect("a proxy socket"))
        .collect();
    assert!(admission.try_acquire(proxy).is_none(), "the proxy's limit");
    let held = admission.try_acquire(direct).expect("the direct reserve");
    drop(proxied.pop());
    assert!(
        admission.try_acquire(direct).is_none(),
        "another address keeps the per-address limit"
    );
    drop(held);
    assert!(admission.try_acquire(proxy).is_some());
}
#[test]
fn socket_admission_counts_one_ipv6_prefix_as_one_source_except_a_listed_proxy() {
    let limit = |count| NonZeroUsize::new(count).expect("non-zero limit");
    let address = |text: &str| text.parse::<IpAddr>().expect("address");
    let admission = SocketAdmission::with_trusted_proxies(
        limit(8),
        limit(1),
        limit(2),
        Arc::new(crate::limits::parse_cidrs(&[
            "2001:db8:1:2::5/128".to_owned()
        ])),
    );
    let held = admission
        .try_acquire(address("2001:db8:1:2::1"))
        .expect("the first address of a prefix is admitted");
    assert!(
        admission
            .try_acquire(address("2001:db8:1:2:ffff::9"))
            .is_none(),
        "every address of one /64 is the same source"
    );
    let other = admission
        .try_acquire(address("2001:db8:1:3::1"))
        .expect("another prefix is another source");
    // A proxy inside that prefix is the one address its list names, with its own limit.
    let proxy = address("2001:db8:1:2::5");
    let proxied: Vec<_> = (0..2)
        .map(|_| admission.try_acquire(proxy).expect("a proxy socket"))
        .collect();
    assert!(admission.try_acquire(proxy).is_none(), "the proxy's limit");
    drop(held);
    assert!(
        admission
            .try_acquire(address("2001:db8:1:2:ffff::9"))
            .is_some(),
        "a released socket serves another address of the prefix"
    );
    drop((other, proxied));
    let state = admission.state.lock();
    assert_eq!(state.active, 0);
    assert!(state.active_by_ip.is_empty());
}
#[test]
fn refused_sockets_are_reported_at_once_and_then_as_a_count() {
    let mut refused = RefusedSockets::default();
    let start = Instant::now();
    assert_eq!(refused.note(start), Some(1));
    for second in 1..10 {
        assert_eq!(refused.note(start + Duration::from_secs(second)), None);
    }
    assert_eq!(refused.note(start + Duration::from_secs(10)), Some(10));
}
#[cfg(feature = "telemetry")]
#[tokio::test(flavor = "current_thread")]
async fn a_socket_refused_at_accept_is_counted() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let one = NonZeroUsize::new(1).unwrap();
    let config = ToriiHttpTransport {
        max_connections: one,
        max_connections_per_ip: one,
        ..Default::default()
    };
    let telemetry = crate::routing::MaybeTelemetry::for_tests();
    let shutdown = ShutdownSignal::new();
    let server = tokio::spawn(serve_torii_public(
        listener,
        None,
        Router::new().route("/", get(|| async { "ok" })),
        ValidatedToriiHttpTransport::new(config).unwrap(),
        Arc::default(),
        telemetry.clone(),
        shutdown.clone(),
    ));
    let mut held = TcpStream::connect(address).await.unwrap();
    held.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut first = [0_u8; 1];
    held.read_exact(&mut first)
        .await
        .expect("the held socket is served");
    let mut second = TcpStream::connect(address).await.unwrap();
    let mut received = Vec::new();
    // The refused socket ends without a byte, as an end of stream or as a reset.
    let _ = tokio::time::timeout(
        crate::test_utils::HANG_LIMIT,
        second.read_to_end(&mut received),
    )
    .await
    .expect("a refused socket is closed at once");
    assert!(received.is_empty());
    assert_eq!(
        telemetry
            .metrics()
            .torii_pre_auth_reject_total
            .with_label_values(&["socket_cap"])
            .get(),
        1
    );
    drop(held);
    shutdown.send();
    server.await.unwrap().unwrap();
}
#[test]
fn only_interrupted_or_peer_specific_accept_errors_skip_backoff() {
    use std::io::ErrorKind;
    for kind in [
        ErrorKind::Interrupted,
        ErrorKind::ConnectionAborted,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionRefused,
    ] {
        assert_eq!(super::accept_error_backoff(kind), None, "{kind:?}");
    }
    for kind in [
        ErrorKind::OutOfMemory,
        ErrorKind::PermissionDenied,
        ErrorKind::Other,
    ] {
        assert_eq!(
            super::accept_error_backoff(kind),
            Some(Duration::from_secs(1)),
            "{kind:?}"
        );
    }
}

#[test]
fn http_read_adapter_limits_scratch_and_copies_only_filled_bytes() {
    use hyper::rt::{Read as _, ReadBuf};
    use std::{
        pin::Pin,
        task::{Context, Poll, Waker},
    };

    struct Probe {
        chunk: usize,
        polls: usize,
    }

    impl tokio::io::AsyncRead for Probe {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            assert!(buf.initialized().is_empty());
            self.polls += 1;
            match self.polls {
                1 => {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                2 => {
                    assert_eq!(buf.remaining(), self.chunk);
                    buf.put_slice(b"ok");
                }
                3 => assert_eq!(buf.remaining(), self.chunk - 1),
                _ => unreachable!(),
            }
            Poll::Ready(Ok(()))
        }
    }

    let chunk =
        usize::try_from(iroha_config::parameters::defaults::torii::HTTP_READ_CHUNK_BYTES_V1)
            .unwrap();
    let mut io = super::HyperTokioIo(Probe { chunk, polls: 0 });
    let mut cx = Context::from_waker(Waker::noop());
    let mut output = vec![0xA5; chunk + 1];
    let mut buf = ReadBuf::new(&mut output);
    let mut read = |buf: &mut ReadBuf<'_>| Pin::new(&mut io).poll_read(&mut cx, buf.unfilled());

    assert!(read(&mut buf).is_pending());
    assert!(buf.filled().is_empty());
    assert!(matches!(read(&mut buf), Poll::Ready(Ok(()))));
    assert_eq!(buf.filled(), b"ok");
    assert!(matches!(read(&mut buf), Poll::Ready(Ok(()))));
    assert_eq!(buf.filled(), b"ok", "EOF must append no bytes");
    assert!(output[2..].iter().all(|byte| *byte == 0xA5));
}

#[tokio::test(flavor = "current_thread")]
async fn stalled_socket_write_hits_progress_deadline() {
    let (writer, _unread_peer) = tokio::io::duplex(1);
    let mut writer = WriteTimeoutIo::new(writer, Duration::from_millis(20));
    let error = writer
        .write_all(&[0xA5, 0x5A])
        .await
        .expect_err("an unread full socket must hit the write-progress deadline");
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}

#[tokio::test(start_paused = true)]
async fn keepalive_timer_reuses_registration_and_honours_new_deadlines() {
    use hyper::rt::Timer as _;

    let timer = super::ToriiTokioTimer::default();
    let start = timer.now();
    let mut first = timer.sleep_until(start + Duration::from_secs(2));
    assert!(futures::poll!(&mut first).is_pending());
    drop(first);
    let original = Arc::downgrade(&timer.idle.lock().as_ref().unwrap().wake);

    let mut next = timer.sleep_until(start + Duration::from_secs(4));
    assert!(futures::poll!(&mut next).is_pending());
    assert!(timer.idle.lock().is_none());
    tokio::time::advance(Duration::from_secs(3)).await;
    assert!(futures::poll!(&mut next).is_pending());
    next.await;
    assert!(timer.now() >= start + Duration::from_secs(4));
    assert!(Arc::ptr_eq(
        &original.upgrade().unwrap(),
        &timer.idle.lock().as_ref().unwrap().wake,
    ));

    // Even an elapsed registration can be reused. Resetting a pending sleep
    // to an earlier deadline must leave another outstanding sleep untouched.
    let mut later = timer.sleep(Duration::from_secs(10));
    assert!(futures::poll!(&mut later).is_pending());
    let mut other = timer.sleep(Duration::from_secs(5));
    assert!(futures::poll!(&mut other).is_pending());
    timer.reset(&mut later, timer.now() + Duration::from_secs(1));
    later.await;
    assert!(futures::poll!(&mut other).is_pending());
    other.await;
}

#[tokio::test(start_paused = true)]
async fn keepalive_timer_releases_waiter_on_cancel_and_registration_on_close() {
    use hyper::rt::Timer as _;
    use std::task::{Context, Wake, Waker};

    struct Waiter;
    impl Wake for Waiter {
        fn wake(self: Arc<Self>) {
            panic!("cancelled header timeout woke the old waiter");
        }
    }

    let timer = super::ToriiTokioTimer::default();
    drop(timer.sleep(Duration::from_secs(1)));
    assert!(timer.idle.lock().is_none(), "buffered head armed a timer");
    let waiter = Arc::new(Waiter);
    let waker = Waker::from(Arc::clone(&waiter));
    let mut pending = timer.sleep(Duration::from_secs(1));
    assert!(
        pending
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    drop(waker);
    assert!(Arc::strong_count(&waiter) > 1);
    drop(pending);
    assert_eq!(Arc::strong_count(&waiter), 1);
    let registration = Arc::downgrade(&timer.idle.lock().as_ref().unwrap().wake);
    tokio::time::sleep(Duration::from_secs(2)).await;
    drop(timer);
    assert!(registration.upgrade().is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn partial_http_head_is_closed_at_listener_deadline() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("test listener should bind");
    let address = listener.local_addr().expect("test listener address");
    let config = ToriiHttpTransport {
        header_read_timeout: Duration::from_millis(25),
        write_timeout: Duration::from_millis(100),
        ..Default::default()
    };
    let shutdown = ShutdownSignal::new();
    let server_shutdown = shutdown.clone();
    let server = tokio::spawn(async move {
        serve_torii_public(
            listener,
            None,
            Router::new().route("/", get(|| async { "ok" })),
            ValidatedToriiHttpTransport::new(config).expect("valid test HTTP transport"),
            Arc::default(),
            crate::routing::MaybeTelemetry::disabled(),
            server_shutdown,
        )
        .await
    });
    let mut client = TcpStream::connect(address)
        .await
        .expect("test client should connect");
    client
        .write_all(b"GET / HTTP/1.1\r\nHost:")
        .await
        .expect("partial request head should reach Torii");
    let mut response = Vec::new();
    let read_result = tokio::time::timeout(
        crate::test_utils::HANG_LIMIT,
        client.read_to_end(&mut response),
    )
    .await
    .expect("partial request head must not retain a socket past its deadline");
    if let Err(error) = read_result {
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
            ),
            "unexpected read failure after header timeout: {error}"
        );
    }
    shutdown.send();
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, server)
        .await
        .expect("Torii test server should stop")
        .expect("Torii test task should not panic")
        .expect("Torii test server should exit cleanly");
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_aborts_a_response_that_never_finishes() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("test listener should bind");
    let address = listener.local_addr().expect("test listener address");
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let entered_tx = std::sync::Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let router = Router::new().route(
        "/",
        get({
            let entered_tx = std::sync::Arc::clone(&entered_tx);
            move || {
                if let Some(tx) = entered_tx.lock().expect("entry signal lock").take() {
                    let _ = tx.send(());
                }
                async {
                    Body::from_stream(futures::stream::pending::<
                        Result<axum::body::Bytes, Infallible>,
                    >())
                }
            }
        }),
    );
    let config = ToriiHttpTransport {
        write_timeout: Duration::from_millis(25),
        ..Default::default()
    };
    let shutdown = ShutdownSignal::new();
    let server_shutdown = shutdown.clone();
    let server = tokio::spawn(async move {
        serve_torii_public(
            listener,
            None,
            router,
            ValidatedToriiHttpTransport::new(config).expect("valid test HTTP transport"),
            Arc::default(),
            crate::routing::MaybeTelemetry::disabled(),
            server_shutdown,
        )
        .await
    });
    let mut client = TcpStream::connect(address)
        .await
        .expect("test client should connect");
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .expect("request should reach Torii");
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, entered_rx)
        .await
        .expect("handler should be entered")
        .expect("handler entry signal should be delivered");

    shutdown.send();
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, server)
        .await
        .expect("bounded connection drain must stop Torii")
        .expect("Torii test task should not panic")
        .expect("Torii test server should exit cleanly");
}

#[cfg(feature = "app_api")]
#[tokio::test(start_paused = true)]
async fn stalled_poll_page_releases_its_socket_and_permit_without_blocking_other_reads() {
    use super::{PollResponse, PollSocket, serve_torii_http_connection};
    use axum::{body::Bytes, response::Response};
    use tokio::{sync::Semaphore, time::timeout_at};

    const PAGE: usize = 934_000;
    const STATE: usize = 2_048;
    let pages = Arc::new(Semaphore::new(4));
    let states = Arc::new(Semaphore::new(16));
    let (armed, mut deadlines) = tokio::sync::mpsc::unbounded_channel();
    let handler = |pool: Arc<Semaphore>, size: usize, lifetime: Duration| {
        let armed = armed.clone();
        move |axum::Extension(socket): axum::Extension<PollSocket>| {
            let permit = pool.clone().try_acquire_owned().expect("free read slot");
            let expires = tokio::time::Instant::now() + lifetime;
            let response = Response::new(Body::from(Bytes::from_owner(PollResponse {
                data: vec![b'x'; size],
                _permit: permit,
                _deadline: socket.arm(expires),
            })));
            armed.send(expires).unwrap();
            async move { response }
        }
    };
    let router = Router::new()
        .route(
            "/page",
            get(handler(pages.clone(), PAGE, Duration::from_millis(300))),
        )
        .route(
            "/state",
            get(handler(states.clone(), STATE, Duration::from_millis(100))),
        );
    // The socket's ordinary write-progress timeout cannot satisfy the much
    // earlier response deadline. No physical listener or real clock is needed.
    let transport = ValidatedToriiHttpTransport::new(ToriiHttpTransport {
        write_timeout: Duration::from_secs(30),
        ..Default::default()
    })
    .unwrap();
    let limit = NonZeroUsize::new(3).unwrap();
    let admission = SocketAdmission::new(limit, limit);
    let request = |path: &'static str| {
        let (mut client, stream) = tokio::io::duplex(1024);
        let remote = StdSocketAddr::from((Ipv4Addr::LOCALHOST, 41_337));
        let server = tokio::spawn(serve_torii_http_connection(
            stream,
            remote,
            admission.try_acquire(remote.ip()).unwrap(),
            router.clone(),
            transport.config,
            ShutdownSignal::new(),
            transport.max_header_bytes,
        ));
        async move {
            client
                .write_all(
                    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
            (client, server)
        }
    };
    let (mut stalled, mut server) = request("/page").await;
    let deadline = tokio::time::timeout(Duration::from_secs(1), deadlines.recv())
        .await
        .expect("the first request reached the handler")
        .unwrap();
    assert_eq!(pages.available_permits(), 3);
    assert_eq!(states.available_permits(), 16);
    for (path, size) in [("/state", STATE), ("/page", PAGE)] {
        let (mut reader, completed) = request(path).await;
        timeout_at(deadline, deadlines.recv())
            .await
            .expect("an independent request entered before the first page expired")
            .unwrap();
        assert_eq!(
            states.available_permits(),
            if path == "/state" { 15 } else { 16 }
        );
        assert_eq!(
            pages.available_permits(),
            if path == "/page" { 2 } else { 3 }
        );
        let mut reply = Vec::new();
        timeout_at(deadline, reader.read_to_end(&mut reply))
            .await
            .expect("another client can finish while the first page is stalled")
            .unwrap();
        completed.await.unwrap().unwrap();
        assert!(reply.starts_with(b"HTTP/1.1 200 "));
        let body = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert_eq!(reply.len() - body, size);
        assert_eq!(states.available_permits(), 16);
        assert_eq!(pages.available_permits(), 3);
    }
    assert!(
        timeout_at(deadline - Duration::from_millis(5), &mut server)
            .await
            .is_err()
    );
    assert_eq!(pages.available_permits(), 3);
    let _closed = timeout_at(deadline + Duration::from_millis(10), server)
        .await
        .expect("the total page deadline closed the socket")
        .expect("no server panic");
    assert_eq!(pages.available_permits(), 4);
    assert_eq!(admission.state.lock().active, 0);
    // No read from this client until after the server has gone away.
    let mut truncated = Vec::new();
    stalled.read_to_end(&mut truncated).await.unwrap();
    assert!(truncated.starts_with(b"HTTP/1.1 200 "));
    assert!(truncated.len() < PAGE);
}
