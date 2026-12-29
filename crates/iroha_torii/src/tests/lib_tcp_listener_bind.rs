use std::net::{Ipv4Addr, SocketAddr as StdSocketAddr, SocketAddrV4};

use iroha_primitives::addr::SocketAddr;

use super::bind_torii_tcp_listener;

#[tokio::test(flavor = "current_thread")]
async fn torii_reusable_tcp_listener_binds_loopback() {
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let listener = bind_torii_tcp_listener(SocketAddr::Ipv4(addr.into()))
        .await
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
        .await
        .expect_err("active listener must not be shadowed by reusable bind");

    assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
}
