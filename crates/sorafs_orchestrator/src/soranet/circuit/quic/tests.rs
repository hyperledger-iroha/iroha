//! Destination policy and admission tests with no external DNS or QUIC traffic.

use super::super::ReadDeadline;
use super::{MAX_ANSWERS, MAX_LIFETIME, ReadConnector, RelayTarget, destination};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::FutureExt;
use iroha_crypto::soranet::certificate::RelayEndpointV2;
use quinn::{Endpoint, rustls::RootCertStore};
use std::{
    cell::Cell,
    future::{Ready, pending, ready},
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    num::NonZeroUsize,
    time::Duration,
};
use tokio::{
    sync::{Semaphore, oneshot},
    time::{Instant, sleep_until},
};

const NAME: &str = "relay.example";
const ADDRESS: &str = "/dns/relay.example/udp/8443/quic";
const V4: IpAddr = IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34));
const V6: IpAddr = IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111));

fn no_dns(_: String) -> Ready<io::Result<Vec<IpAddr>>> {
    panic!("unexpected lookup")
}

#[tokio::test]
async fn literals_skip_dns_and_malformed_destinations_never_reach_it() {
    for (address, ip) in [
        ("/ip4/93.184.216.34/udp/8443/quic", V4),
        ("/ip6/2606:4700:4700::1111/udp/8443/quic", V6),
    ] {
        assert_eq!(
            destination(address, no_dns).await.unwrap(),
            SocketAddr::new(ip, 8443)
        );
    }
    for address in [
        "/ip4/127.0.0.1/udp/8443/quic",
        "/ip6/::ffff:93.184.216.34/udp/8443/quic",
        "/ip6/::ffff:127.0.0.1/udp/8443/quic",
        "/ip4/093.184.216.34/udp/8443/quic",
        "/dns/93.184.216.34/udp/8443/quic",
        "/dns/relay.example./udp/8443/quic",
        "/dns/relay..example/udp/8443/quic",
        "/dns/Relay.example/udp/8443/quic",
        "/dns/relay.example/tcp/8443/quic",
        "/dns/relay.example/udp/0/quic",
        "/dns/relay.example/udp/08443/quic",
        "/dns/relay.example/udp/65536/quic",
        "/dns/relay.example/udp/8443/quic/udp/443/quic",
    ] {
        assert_eq!(
            destination(address, no_dns).await.unwrap_err().kind(),
            ErrorKind::PermissionDenied,
            "{address}"
        );
    }
}

#[tokio::test]
async fn dns_preserves_preference_and_rejects_the_entire_unsafe_answer_set() {
    let dns4 = "/dns4/relay.example/udp/8443/quic";
    let dns6 = "/dns6/relay.example/udp/8443/quic";
    for (address, answers) in [
        (ADDRESS, vec![V6, V4]),
        (dns4, vec![V4; MAX_ANSWERS]),
        (dns6, vec![V6]),
    ] {
        let expected = SocketAddr::new(answers[0], 8443);
        let selected = destination(address, |host| {
            assert_eq!(host, NAME);
            ready(Ok(answers))
        })
        .await
        .unwrap();
        assert_eq!(selected, expected);
    }
    for (address, answers) in [
        (ADDRESS, vec![]),
        (ADDRESS, vec![V4; MAX_ANSWERS + 1]),
        (ADDRESS, vec![V4, IpAddr::V6(Ipv6Addr::LOCALHOST)]),
        (ADDRESS, vec![V6, IpAddr::from([169, 254, 1, 1])]),
        (ADDRESS, vec![V4, "::ffff:93.184.216.34".parse().unwrap()]),
        (dns4, vec![V4, V6]),
        (dns6, vec![V6, V4]),
    ] {
        assert_eq!(
            destination(address, |_| ready(Ok(answers)))
                .await
                .unwrap_err()
                .kind(),
            ErrorKind::PermissionDenied
        );
    }
    let error = destination(ADDRESS, |_| {
        ready(Err(io::Error::other("resolver details")))
    })
    .await
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::HostUnreachable);
    assert!(!format!("{error:?}").contains("resolver details"));
}

fn endpoint() -> Endpoint {
    // Even a regression that reaches connect_with must never send a packet.
    let endpoint = Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    endpoint.close(0_u32.into(), b"");
    endpoint
}

fn roots() -> RootCertStore {
    let leaf = rcgen::generate_simple_self_signed(vec![NAME.to_owned()]).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(leaf.cert.der().clone()).unwrap();
    roots
}

fn target() -> RelayTarget {
    RelayTarget {
        relay_id: [1; 32],
        admission: None,
        endpoint: RelayEndpointV2 {
            quic_multiaddr: ADDRESS.to_owned(),
            tls_server_name: NAME.to_owned(),
            tls_spki_sha256: [2; 32],
            priority: 0,
            tags: vec!["norito-stream".to_owned()],
        },
        deadline: ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap(),
    }
}

fn failure<T>(result: io::Result<T>) -> ErrorKind {
    match result {
        Ok(_) => panic!("unexpected admission"),
        Err(error) => error.kind(),
    }
}

#[test]
fn an_unqualified_transport_binds_no_reader_socket() {
    let refused = super::client_endpoint().unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Unsupported);
    assert!(refused.to_string().contains("requalification"));
}

#[test]
fn tls_roots_come_from_a_bounded_pem_file() {
    let pem = |name: &str| {
        let leaf = rcgen::generate_simple_self_signed(vec![name.to_owned()]).unwrap();
        let der = STANDARD.encode(leaf.cert.der());
        format!("-----BEGIN CERTIFICATE-----\n{der}\n-----END CERTIFICATE-----\n")
    };
    let two = pem("a.example") + &pem("b.example");
    assert_eq!(super::tls_roots(two.as_bytes()).unwrap().len(), 2);
    let damaged = two.replacen("MII", "!!!", 1);
    let oversized = " ".repeat(super::MAX_ROOTS_BYTES + 1);
    for refused in ["", "no certificate", damaged.as_str(), oversized.as_str()] {
        assert_eq!(
            failure(super::tls_roots(refused.as_bytes())),
            ErrorKind::InvalidData
        );
    }
}

#[tokio::test]
async fn the_system_resolver_returns_addresses_of_a_name() {
    // A literal needs no name server.
    let answer = super::resolve("127.0.0.1".into()).await.unwrap();
    assert_eq!(answer, [IpAddr::from(Ipv4Addr::LOCALHOST)]);
}

#[tokio::test]
async fn connector_requires_roots_and_bounds_admission_capacity() {
    let endpoint = endpoint();
    let limit = NonZeroUsize::new(Semaphore::MAX_PERMITS).unwrap();
    let excess = NonZeroUsize::new(Semaphore::MAX_PERMITS + 1).unwrap();
    let roots = roots();
    assert_eq!(
        failure(ReadConnector::new(
            endpoint.clone(),
            RootCertStore::empty(),
            limit,
            limit
        )),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        failure(ReadConnector::new(
            endpoint.clone(),
            roots.clone(),
            excess,
            excess
        )),
        ErrorKind::InvalidInput
    );
    assert!(ReadConnector::new(endpoint.clone(), roots.clone(), limit, NonZeroUsize::MIN).is_err());
    assert!(ReadConnector::new(endpoint, roots, limit, limit).is_ok());
}

#[tokio::test]
async fn expired_targets_never_resolve_and_late_answers_never_dial() {
    let connector =
        ReadConnector::new(endpoint(), roots(), NonZeroUsize::MIN, NonZeroUsize::MIN).unwrap();
    let mut expired = target();
    expired.deadline.at = Instant::now();
    assert_eq!(
        failure(connector.connect(expired, no_dns).await),
        ErrorKind::TimedOut
    );
    let mut expired = target();
    expired.deadline.expires = 0;
    assert_eq!(
        failure(connector.connect(expired, no_dns).await),
        ErrorKind::InvalidData
    );

    let mut delayed = target();
    let cutoff = Instant::now() + Duration::from_millis(100);
    delayed.admission = Some(ReadDeadline::new(u64::MAX, cutoff).unwrap());
    assert!(delayed.deadline.at > cutoff);
    let (release, queued) = oneshot::channel();
    let completed = Cell::new(false);
    let mut dial = Box::pin(connector.connect(delayed, |host| {
        assert_eq!(host, NAME);
        async {
            let answers = queued.await.unwrap();
            completed.set(true);
            Ok(answers)
        }
    }));
    assert!(futures::poll!(&mut dial).is_pending());
    // Make both futures ready before polling again. Tokio can poll the
    // resolver first, so the post-resolution clock check must still run.
    sleep_until(cutoff).await;
    release.send(vec![V4]).unwrap();
    assert_eq!(failure(dial.await), ErrorKind::TimedOut);
    assert!(completed.get());
    assert_eq!(
        failure(connector.connect(target(), |_| ready(Ok(vec![]))).await),
        ErrorKind::PermissionDenied
    );
}

#[tokio::test]
async fn clones_share_slots_and_recover_after_cancellation_and_dns_failure() {
    let connector =
        ReadConnector::new(endpoint(), roots(), NonZeroUsize::MIN, NonZeroUsize::MIN).unwrap();
    let other = connector.clone();
    let mut waiting = Box::pin(connector.connect(target(), |host| {
        assert_eq!(host, NAME);
        pending()
    }));
    assert!(futures::poll!(&mut waiting).is_pending());
    let refused = other
        .connect(target(), no_dns)
        .now_or_never()
        .expect("must not queue");
    assert_eq!(failure(refused), ErrorKind::WouldBlock);
    drop(waiting);

    let lookups = Cell::new(0);
    for client in [&other, &connector] {
        let failed = client
            .connect(target(), |host| {
                assert_eq!(host, NAME);
                lookups.set(lookups.get() + 1);
                ready(Err(io::Error::other("lookup failed")))
            })
            .await;
        assert_eq!(failure(failed), ErrorKind::PermissionDenied);
    }
    assert_eq!(lookups.get(), 2);
}
