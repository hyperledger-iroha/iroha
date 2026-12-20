//! Loopback-only UDP adapter and TLS fixtures for private read tests.
use super::{MAX_LIFETIME, ReadConnector, ReadDeadline, ReadStream, RelayTarget};
use futures::FutureExt as _;
use iroha_crypto::soranet::certificate::RelayEndpointV2;
use iroha_crypto::{sha256, soranet::handshake::SORANET_QUIC_ALPN};
use quinn::{
    AsyncUdpSocket, Endpoint, Runtime, TransportConfig, UdpPoller,
    crypto::rustls::QuicServerConfig,
    udp::{RecvMeta, Transmit},
};
use rcgen::PublicKeyData;
use std::{
    io::{self, ErrorKind, IoSliceMut},
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroUsize,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    time::Instant,
};
use tokio_rustls::rustls::{
    self,
    pki_types::{CertificateDer, PrivateKeyDer},
};

// Only the UDP backend translates the synthetic DNS answer. No packet is
// sent off loopback. The real connector still checks the signed host, port,
// address policy, certificate chain and pin on every hop.
const ANSWER: Ipv4Addr = Ipv4Addr::new(8, 8, 8, 8);

#[derive(Debug)]
struct Loopback(Arc<dyn AsyncUdpSocket>);

impl AsyncUdpSocket for Loopback {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.0.clone().create_io_poller()
    }
    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        let mut local = transmit.clone();
        assert_eq!(local.destination.ip(), ANSWER);
        local.destination.set_ip(Ipv4Addr::LOCALHOST.into());
        self.0.try_send(&local)
    }
    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let count = std::task::ready!(self.0.poll_recv(cx, bufs, meta))?;
        for packet in &mut meta[..count] {
            assert!(packet.addr.ip().is_loopback());
            packet.addr.set_ip(ANSWER.into());
        }
        Poll::Ready(Ok(count))
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

pub(in crate::soranet) fn outbound() -> Endpoint {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let runtime = Arc::new(quinn::TokioRuntime);
    let socket = Loopback(runtime.wrap_udp_socket(socket).unwrap());
    Endpoint::new_with_abstract_socket(Default::default(), None, Arc::new(socket), runtime).unwrap()
}

fn ordered_transport() -> Arc<TransportConfig> {
    let mut config = TransportConfig::default();
    config
        .allow_spin(false)
        .max_concurrent_bidi_streams(1_u32.into())
        .max_concurrent_uni_streams(0_u32.into())
        .datagram_receive_buffer_size(None)
        .datagram_send_buffer_size(0);
    Arc::new(config)
}

pub(in crate::soranet) struct Leaf {
    pub(in crate::soranet) server: quinn::ServerConfig,
    certificate: CertificateDer<'static>,
    pub(in crate::soranet) pin: [u8; 32],
}

impl Leaf {
    pub(in crate::soranet) fn new(name: &str) -> Self {
        Self::with_alpn(name, SORANET_QUIC_ALPN)
    }

    fn with_alpn(name: &str, alpn: &[u8]) -> Self {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec![name.to_owned()]).unwrap();
        let pin = sha256(signing_key.subject_public_key_info());
        let certificate = cert.der().clone();
        let key = PrivateKeyDer::try_from(signing_key.serialize_der()).unwrap();
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
        tls.alpn_protocols = vec![alpn.to_vec()];
        tls.max_early_data_size = 0;
        tls.send_tls13_tickets = 0;
        let mut server =
            quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
        server
            .migration(false)
            .transport_config(ordered_transport());
        Self {
            server,
            certificate,
            pin,
        }
    }

    pub(in crate::soranet) fn connector(&self, from: &Endpoint) -> ReadConnector {
        self.with_capacity(from, NonZeroUsize::new(16).unwrap())
    }

    fn with_capacity(&self, from: &Endpoint, open: NonZeroUsize) -> ReadConnector {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.certificate.clone()).unwrap();
        ReadConnector::new(from.clone(), roots, NonZeroUsize::MIN, open).unwrap()
    }
}

pub(in crate::soranet) struct Listener {
    pub(in crate::soranet) name: String,
    pub(in crate::soranet) leaf: Leaf,
    pub(in crate::soranet) socket: Endpoint,
}

impl Listener {
    pub(in crate::soranet) fn new(index: u8) -> Self {
        let name = format!("relay{index}.example");
        let leaf = Leaf::new(&name);
        let socket =
            Endpoint::server(leaf.server.clone(), (Ipv4Addr::LOCALHOST, 0).into()).unwrap();
        Self { name, leaf, socket }
    }

    // Only this fixture maps the exact signed DNS name and UDP port to loopback.
    pub(in crate::soranet) fn address(&self) -> String {
        format!(
            "/dns/{}/udp/{}/quic",
            self.name,
            self.socket.local_addr().unwrap().port()
        )
    }

    pub(in crate::soranet) async fn dial(
        &self,
        connector: &ReadConnector,
        target: RelayTarget,
    ) -> io::Result<ReadStream> {
        assert_eq!(target.endpoint().quic_multiaddr, self.address());
        assert_eq!(target.endpoint().tls_server_name, self.name);
        assert!(
            target
                .verify_tls_peer(b"h3", self.leaf.certificate.as_ref())
                .is_err()
        );
        assert!(
            target
                .verify_tls_peer(SORANET_QUIC_ALPN, b"invalid")
                .is_err()
        );
        connector
            .connect(target, |name| {
                assert_eq!(name, self.name);
                std::future::ready(Ok(vec![ANSWER.into()]))
            })
            .await
    }
}

fn target(entry: &Listener) -> RelayTarget {
    RelayTarget {
        relay_id: [1; 32],
        admission: None,
        endpoint: RelayEndpointV2 {
            quic_multiaddr: entry.address(),
            tls_server_name: entry.name.clone(),
            tls_spki_sha256: entry.leaf.pin,
            priority: 0,
            tags: vec!["norito-stream".to_owned()],
        },
        deadline: ReadDeadline::new(u64::MAX, Instant::now() + MAX_LIFETIME).unwrap(),
    }
}

#[tokio::test]
async fn matching_pin_cannot_replace_tls_name_trust_or_alpn() {
    tokio::time::timeout(Duration::from_secs(30), async {
        for (server, trust_other) in [
            (Leaf::new("wrong.example"), false),
            (Leaf::new("relay1.example"), true),
            (Leaf::with_alpn("relay1.example", b"h3"), false),
        ] {
            let mut entry = Listener::new(1);
            let client = outbound();
            let connector = if trust_other {
                entry.leaf.connector(&client)
            } else {
                server.connector(&client)
            };
            entry.socket.set_server_config(Some(server.server.clone()));
            entry.leaf = server;
            let target = target(&entry);
            target
                .verify_tls_peer(SORANET_QUIC_ALPN, &entry.leaf.certificate)
                .unwrap();
            let peer = async {
                if let Ok(conn) = entry.socket.accept().await.unwrap().await {
                    assert!(conn.accept_bi().await.is_err());
                }
            };
            let (dial, ()) = tokio::join!(entry.dial(&connector, target), peer);
            assert_eq!(dial.err().unwrap().kind(), ErrorKind::PermissionDenied);
        }
    })
    .await
    .expect("TLS failure did not close promptly");
}

#[tokio::test]
async fn a_writer_poll_cannot_steal_the_pending_readers_deadline() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let entry = Listener::new(1);
        let connector = entry.leaf.connector(&outbound());
        let (stream, _peer) = tokio::join!(entry.dial(&connector, target(&entry)), async {
            entry.socket.accept().await.unwrap().await.unwrap()
        });
        let mut stream = stream.unwrap();
        // Only shorten the deadline after the handshake. The peer keeps its
        // connection open without ever sending stream data.
        let at = Instant::now() + Duration::from_millis(500);
        stream.deadline.at = at;
        stream.read_timer.as_mut().reset(at);
        stream.write_timer.as_mut().reset(at);
        let (mut reader, mut writer) = tokio::io::split(stream);
        let (started, waiting) = tokio::sync::oneshot::channel();
        let blocked = tokio::spawn(async move {
            let mut byte = [0];
            let mut read = std::pin::pin!(reader.read(&mut byte));
            assert!(futures::poll!(&mut read).is_pending());
            started.send(()).unwrap();
            read.await
        });
        waiting.await.unwrap();
        writer.flush().await.unwrap();
        assert_eq!(
            blocked.await.unwrap().unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        assert_eq!(
            writer.shutdown().await.unwrap_err().kind(),
            ErrorKind::TimedOut
        );
    })
    .await
    .expect("reader missed its deadline wakeup");
}

#[tokio::test]
async fn repeated_reads_after_a_reset_never_signal_successful_completion() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let entry = Listener::new(1);
        let connector = entry.leaf.connector(&outbound());
        let (stream, peer) = tokio::join!(entry.dial(&connector, target(&entry)), async {
            entry.socket.accept().await.unwrap().await.unwrap()
        });
        let mut stream = stream.unwrap();
        stream.write_all(b"a").await.unwrap();
        stream.shutdown().await.unwrap();
        let (mut send, mut recv) = peer.accept_bi().await.unwrap();
        assert_eq!(recv.read_to_end(1).await.unwrap(), b"a");
        let code = quinn::VarInt::from_u32(42);
        send.reset(code).unwrap();

        // Quinn can report EOF after delivering the reset once. The adapter
        // must retain the failure even though the request FIN was acknowledged.
        let mut byte = [0];
        for _ in 0..2 {
            let error = stream.read(&mut byte).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ConnectionReset);
            assert!(matches!(
                error.get_ref().and_then(|e| e.downcast_ref::<quinn::ReadError>()),
                Some(quinn::ReadError::Reset(actual)) if *actual == code
            ));
        }
        drop(stream);
        assert!(
            matches!(peer.closed().await, quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == 1_u32.into() && close.reason.is_empty())
        );
    })
    .await
    .expect("reset did not close the connection");
}

#[tokio::test]
async fn cancellation_waiting_for_stream_credit_closes_as_incomplete() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let entry = Listener::new(1);
        let mut transport = ordered_transport();
        Arc::get_mut(&mut transport)
            .unwrap()
            .max_concurrent_bidi_streams(0_u32.into());
        let mut server = entry.leaf.server.clone();
        server.transport_config(transport);
        entry.socket.set_server_config(Some(server));
        let connector = entry.leaf.connector(&outbound());
        let mut dial = Box::pin(entry.dial(&connector, target(&entry)));
        let peer = tokio::select! {
            _ = &mut dial => panic!("dial completed without stream credit"),
            peer = async { entry.socket.accept().await.unwrap().await.unwrap() } => peer,
        };

        // The peer has completed TLS. Poll again to reach the blocked open_bi
        // before cancelling the dial, without relying on a timer or a sleep.
        assert!(futures::poll!(&mut dial).is_pending());
        drop(dial);
        assert!(
            matches!(peer.closed().await, quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == 1_u32.into() && close.reason.is_empty())
        );
        assert_eq!(peer.stats().frame_rx.stream, 0);
    })
    .await
    .expect("cancelled stream opening did not close the connection");
}

#[tokio::test]
async fn cancellation_closes_the_connection_and_draining_consumes_capacity() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let entry = Listener::new(1);
        let [first, busy, draining, next] = std::array::from_fn(|_| target(&entry));
        let client = outbound();
        let connector = entry.leaf.with_capacity(&client, NonZeroUsize::MIN);
        let clone = connector.clone();
        let accept = || async { entry.socket.accept().await.unwrap().await.unwrap() };
        let (stream, peer) = tokio::join!(entry.dial(&connector, first), accept());
        let mut stream = stream.unwrap();
        let refused = clone
            .connect(busy, |_| -> std::future::Pending<_> {
                panic!("busy connector started DNS")
            })
            .now_or_never()
            .unwrap();
        assert_eq!(refused.err().unwrap().kind(), ErrorKind::WouldBlock);
        stream.write_all(b"a").await.unwrap();
        stream.flush().await.unwrap();
        let (_send, mut recv) = peer.accept_bi().await.unwrap();
        let mut byte = [0];
        recv.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"a");
        assert!(stream.read(&mut byte).now_or_never().is_none());
        drop(stream);

        // No yield since close. A live permit is free but the endpoint
        // still counts the previous connection until the drain completes.
        let refused = clone
            .connect(draining, |_| -> std::future::Pending<_> {
                panic!("draining connector started DNS")
            })
            .now_or_never()
            .unwrap();
        assert_eq!(refused.err().unwrap().kind(), ErrorKind::WouldBlock);
        assert!(
            matches!(peer.closed().await, quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == 1_u32.into() && close.reason.is_empty())
        );
        client.wait_idle().await;

        let (stream, peer) = tokio::join!(entry.dial(&clone, next), accept());
        let mut stream = stream.unwrap();
        stream.write_all(b"b").await.unwrap();
        stream.shutdown().await.unwrap();
        stream.shutdown().await.unwrap();
        assert_eq!(
            stream.write(b"c").await.unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        let (mut send, mut recv) = peer.accept_bi().await.unwrap();
        assert_eq!(recv.read_to_end(1).await.unwrap(), b"b");
        send.finish().unwrap();
        assert_eq!(stream.read(&mut byte).await.unwrap(), 0);
        assert_eq!(stream.read(&mut byte).await.unwrap(), 0);
        drop(stream);
        assert!(
            matches!(peer.closed().await, quinn::ConnectionError::ApplicationClosed(close)
            if close.error_code == 0_u32.into() && close.reason.is_empty())
        );
    })
    .await
    .expect("stream cancellation or recovery timed out");
}
