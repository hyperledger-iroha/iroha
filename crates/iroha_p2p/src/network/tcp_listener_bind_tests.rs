//! TCP listener binding and managed ownership transfer regressions.

use super::{accept_connection, bind_reusable_tcp_listener, prepare_tcp_listener};
use std::net::{Ipv4Addr, SocketAddr};
#[tokio::test(flavor = "current_thread")]
async fn reusable_tcp_listener_binds_loopback() {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let listener = bind_reusable_tcp_listener(&[addr]).expect("reusable listener should bind");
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
async fn reusable_tcp_listener_rejects_active_listener() {
    let active =
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("active listener should bind");
    let addr = active.local_addr().expect("active listener has local addr");
    let err = bind_reusable_tcp_listener(&[addr])
        .expect_err("active listener must not be shadowed by reusable bind");
    // Winsock also reports WSAEACCES for a reusable bind over an exclusive listener.
    let expected = if cfg!(windows) && err.raw_os_error() == Some(10013) {
        std::io::ErrorKind::PermissionDenied
    } else {
        std::io::ErrorKind::AddrInUse
    };
    assert_eq!(err.kind(), expected);
    let listener = prepare_tcp_listener(addr, Some(active)).await.unwrap();
    let client = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (_, remote) = tokio::time::timeout(std::time::Duration::from_secs(1), listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remote, client.local_addr().unwrap());
}

#[tokio::test(flavor = "current_thread")]
async fn prebound_tcp_listener_preserves_exact_bound_endpoint() {
    let original = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = original.local_addr().unwrap();
    let client = tokio::net::TcpStream::connect(address).await.unwrap();
    let listener = prepare_tcp_listener(address, Some(original)).await.unwrap();
    assert_eq!(listener.local_addr().unwrap(), address);
    assert_eq!(
        std::net::TcpListener::bind(address).unwrap_err().kind(),
        std::io::ErrorKind::AddrInUse,
    );
    let (_, remote) = tokio::time::timeout(std::time::Duration::from_secs(1), listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remote, client.local_addr().unwrap());
}

#[tokio::test(flavor = "current_thread")]
async fn prebound_tcp_listener_rejects_endpoint_substitution() {
    let original = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let other = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let error = prepare_tcp_listener(other.local_addr().unwrap(), Some(original))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

/// A node without a free file descriptor must still take peers once some are free again.
#[tokio::test(start_paused = true)]
async fn failed_accepts_do_not_end_the_listener() {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 1337));
    let too_many_files = || std::io::Error::from_raw_os_error(24);
    let mut results = std::iter::repeat_with(|| Err(too_many_files()))
        .take(100)
        .chain([Err(std::io::ErrorKind::ConnectionAborted.into()), Ok(7)]);
    let started = tokio::time::Instant::now();
    let connection = accept_connection(address, || {
        std::future::ready(results.next().expect("no call after a connection"))
    })
    .await;
    assert_eq!(connection, 7);
    let waited = started.elapsed().as_secs();
    assert!((90..=101).contains(&waited), "101 errors took {waited} s");
}
