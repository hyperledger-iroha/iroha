//! A relay on a real QUIC socket, a hub on a real TLS WebSocket, and members between them.
use super::super::now_ms;
use crate::{
    config::{KaigiHubConfig, KaigiStreamRoutingConfig, RelayConfig},
    error::RelayError,
    metrics::{KaigiMetricsSnapshot, Metrics},
    runtime::{
        RecordReader, RecordWriter,
        loopback::LoopbackRelay,
        tests::{
            circuit::{Identity, Member, Puzzle, relay_id},
            secure_test_tempdir,
        },
    },
    tests::PrivateTestDir,
};
use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use iroha_crypto::{
    Algorithm, KeyPair, PrivateKey,
    soranet::certificate::{CapabilityToggle, RelayCapabilityFlagsV1},
};
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KaigiCircuitBindingV1, KaigiHubOpenV1, KaigiRouteCloseV1 as Close, KaigiRouteGrantBodyV1,
        KaigiRouteGrantV1, KaigiRouteOpenV1, KaigiRoutePathV1, KaigiRouteRecordKindV1 as Kind,
        KaigiRouteRevocationBodyV1, KaigiRouteRevocationV1, KaigiRouteTicketBodyV1,
        KaigiRouteTicketV1, route_public_key,
    },
};
use quinn::{RecvStream, SendStream, TransportConfig, VarInt};
use rustls::pki_types::PrivateKeyDer;
use std::{
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
    },
};

pub(super) const HUB: u8 = 1;
const ISSUER: u8 = 2;
const HOLDER: u8 = 4;
pub(super) const STRANGER: u8 = 9;
pub(super) const CHANNEL: Digest32 = [0x11; 32];
const HUB_PATH: &str = "/kaigi/v1";
/// The smallest puzzle that a relay configuration admits.
const PUZZLE: Puzzle = Puzzle {
    memory_kib: NonZeroU32::new(4 * 1_024).expect("nonzero"),
    time_cost: NonZeroU32::MIN,
};
/// What an idle member or hub leaves waiting in its own socket.
const SOCKET_BUFFER_BYTES: u32 = 64 * 1_024;

pub(super) fn key(seed: u8) -> PrivateKey {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture key")
        .private_key()
        .clone()
}
pub(super) fn public(seed: u8) -> [u8; 32] {
    route_public_key(&key(seed)).expect("Ed25519 fixture")
}

/// Wait for something that must happen. The bound only keeps a broken build from hanging.
pub(super) async fn soon<T>(future: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(120), future)
        .await
        .expect("the route made no progress for two minutes")
}

pub(super) struct World {
    directory: PrivateTestDir,
    identity: Identity,
    route: KaigiStreamRoutingConfig,
    relay: Option<LoopbackRelay>,
    metrics: Arc<Metrics>,
    pub(super) hub: TestHub,
    pub(super) grant: KaigiRouteGrantV1,
}
impl World {
    /// Start one hub and one relay that serves it.
    pub(super) async fn start(edit: impl FnOnce(&mut KaigiStreamRoutingConfig)) -> Self {
        Self::with_hub(Answer::Serve, edit).await
    }

    pub(super) async fn with_hub(
        answer: Answer,
        edit: impl FnOnce(&mut KaigiStreamRoutingConfig),
    ) -> Self {
        let directory = secure_test_tempdir();
        let hub = TestHub::start(directory.path(), "hub", answer).await;
        let mut route = KaigiStreamRoutingConfig {
            hubs: vec![hub.config()],
            replay_store_path: directory.path().join("replays.norito"),
            revocation_store_path: directory.path().join("revocations.norito"),
            connect_timeout_millis: 60_000,
            handshake_timeout_millis: 60_000,
            ..KaigiStreamRoutingConfig::default()
        };
        edit(&mut route);
        let identity = identity(directory.path(), CapabilityToggle::Enabled);
        let (relay, metrics) = serve(&identity, &route, |_| ()).expect("relay");
        let now = now_ms();
        let grant = KaigiRouteGrantV1::sign(
            KaigiRouteGrantBodyV1 {
                hub_public_key: public(HUB),
                channel_id: CHANNEL,
                issuer_public_key: public(ISSUER),
                max_sessions: 16,
                max_session_bytes: 1 << 40,
                valid_after_ms: now - 3_600_000,
                expires_at_ms: now + 3_600_000,
            },
            &key(HUB),
        )
        .expect("grant");
        Self {
            directory,
            identity,
            route,
            relay: Some(relay),
            metrics,
            hub,
            grant,
        }
    }

    pub(super) fn path(&self) -> &Path {
        self.directory.path()
    }

    /// Stop the relay in order. Its counters and its log are complete then.
    pub(super) async fn stop(&mut self) -> KaigiMetricsSnapshot {
        if let Some(relay) = self.relay.take() {
            soon(relay.stop()).await;
        }
        self.metrics.kaigi().snapshot()
    }

    /// Kill the relay and start another one from the files that it left.
    pub(super) async fn restart(&mut self) {
        self.restart_with(|_| ()).await;
    }

    /// Do the same, with a change to the configuration.
    pub(super) async fn restart_with(&mut self, edit: impl FnOnce(&mut RelayConfig)) {
        if let Some(relay) = self.relay.take() {
            soon(relay.kill()).await;
        }
        let (relay, metrics) = serve(&self.identity, &self.route, edit).expect("relay restart");
        self.relay = Some(relay);
        self.metrics = metrics;
    }

    pub(super) fn counters(&self) -> KaigiMetricsSnapshot {
        self.metrics.kaigi().snapshot()
    }

    pub(super) fn compliance_log(&self) -> String {
        std::fs::read_to_string(self.path().join("compliance.jsonl")).expect("compliance log")
    }

    /// Dial the relay and complete a circuit.
    pub(super) async fn member(&self) -> Member {
        let address = self.relay.as_ref().expect("a serving relay").address();
        let mut transport = TransportConfig::default();
        transport
            .stream_receive_window(VarInt::from_u32(SOCKET_BUFFER_BYTES))
            .keep_alive_interval(Some(Duration::from_secs(5)));
        soon(Member::connect(&self.identity, address, PUZZLE, transport))
            .await
            .expect("a circuit")
    }

    /// Ticket of a fresh session, with the test's changes signed in.
    pub(super) fn ticket(
        &self,
        edit: impl FnOnce(&mut KaigiRouteTicketBodyV1),
    ) -> KaigiRouteTicketV1 {
        ticket(&self.grant, ISSUER, edit)
    }

    pub(super) fn revocation(
        &self,
        sequence: u64,
        min_generation: u64,
        mut revoked_sessions: Vec<Digest32>,
    ) -> KaigiRouteRevocationV1 {
        revoked_sessions.sort_unstable();
        KaigiRouteRevocationV1::sign(
            KaigiRouteRevocationBodyV1 {
                channel_id: CHANNEL,
                sequence,
                min_generation,
                revoked_sessions,
                issued_at_ms: now_ms(),
            },
            &key(ISSUER),
        )
        .expect("revocation")
    }

    /// Present `ticket` on a new stream.
    pub(super) async fn open(&self, member: &Member, ticket: &KaigiRouteTicketV1) -> Stream {
        let mut stream = member.stream().await;
        let open = prove(&self.grant, ticket, &stream.binding);
        stream.open(&self.grant.body.channel_id, &open).await;
        stream
    }

    /// Bring a route to life through a hub that admits it.
    pub(super) async fn join(
        &mut self,
        member: &Member,
        ticket: &KaigiRouteTicketV1,
    ) -> (Stream, HubPeer) {
        let mut stream = self.open(member, ticket).await;
        let mut peer = self.hub.accept().await;
        let request = peer.admit().await;
        assert_eq!(&request.ticket, ticket);
        stream.accepted(&ticket.body.session_id).await;
        (stream, peer)
    }
}

/// Certify an exit relay that offers Kaigi routes or does not.
fn identity(directory: &Path, kaigi_bridge: CapabilityToggle) -> Identity {
    let disabled = CapabilityToggle::Disabled;
    let capabilities = RelayCapabilityFlagsV1::new(disabled, disabled, disabled, kaigi_bridge);
    Identity::create(directory, capabilities, PUZZLE)
}
fn serve(
    identity: &Identity,
    route: &KaigiStreamRoutingConfig,
    edit: impl FnOnce(&mut RelayConfig),
) -> Result<(LoopbackRelay, Arc<Metrics>), RelayError> {
    identity.serve(|config| {
        config.exit_routing.kaigi_stream = Some(route.clone());
        // A test that stops the relay does not wait for the routes that it left open.
        config.shutdown.drain_timeout_millis = 0;
        edit(config);
    })
}

/// Why a relay with this route configuration does not start.
pub(super) fn startup_error(
    directory: &Path,
    kaigi_bridge: CapabilityToggle,
    route: &KaigiStreamRoutingConfig,
) -> String {
    match serve(&identity(directory, kaigi_bridge), route, |_| ()) {
        Ok(_) => panic!("the relay started"),
        Err(error) => error.to_string(),
    }
}

/// A ticket under `grant` signed by the issuer with `issuer` as its seed.
pub(super) fn ticket(
    grant: &KaigiRouteGrantV1,
    issuer: u8,
    edit: impl FnOnce(&mut KaigiRouteTicketBodyV1),
) -> KaigiRouteTicketV1 {
    let now = now_ms();
    let mut body = KaigiRouteTicketBodyV1 {
        channel_id: grant.body.channel_id,
        relay_id: relay_id(),
        route_id: grant.route_id(&relay_id()).expect("route"),
        session_id: rand::random(),
        renews: None,
        holder_public_key: public(HOLDER),
        generation: 5,
        may_broadcast: true,
        max_bytes: 1 << 40,
        valid_after_ms: now - 10_000,
        open_before_ms: now + 100_000,
        expires_at_ms: now + 800_000,
    };
    edit(&mut body);
    KaigiRouteTicketV1::sign(body, grant, &key(issuer)).expect("ticket")
}

/// Prove the holder key for one stream.
pub(super) fn prove(
    grant: &KaigiRouteGrantV1,
    ticket: &KaigiRouteTicketV1,
    binding: &KaigiCircuitBindingV1,
) -> KaigiRouteOpenV1 {
    KaigiRouteOpenV1::sign(grant.clone(), ticket.clone(), binding, &key(HOLDER)).expect("proof")
}

impl Member {
    /// Open the next exit stream.
    pub(super) async fn stream(&self) -> Stream {
        let stream = soon(self.open()).await.expect("exit stream");
        Stream {
            binding: KaigiCircuitBindingV1 {
                transcript_hash: self.transcript_hash,
                path: KaigiRoutePathV1::Stream(u64::from(VarInt::from(stream.id))),
            },
            send: stream.send,
            receive: stream.receive,
        }
    }
}

/// The member's end of one exit stream.
pub(super) struct Stream {
    pub(super) binding: KaigiCircuitBindingV1,
    pub(super) send: RecordWriter<SendStream>,
    receive: RecordReader<RecvStream>,
}
impl Stream {
    /// Send the `RouteOpen` frame and the credential.
    pub(super) async fn open(&mut self, channel_id: &Digest32, open: &KaigiRouteOpenV1) {
        self.route(channel_id).await;
        let credential = open.encode_wire().expect("credential");
        // A relay without room answers before it has read the credential.
        let _ = soon(write_record(&mut self.send, Kind::Open, &credential)).await;
    }

    /// Send the `RouteOpen` frame alone. The record layer keeps it until the flush.
    pub(super) async fn route(&mut self, channel_id: &Digest32) {
        let mut frame = vec![crate::exit::ExitStreamTag::KaigiStream.as_u8(), 0];
        frame.extend_from_slice(channel_id);
        soon(self.send.write_all(&frame)).await.expect("route open");
        // Nothing may follow, so the sealed record must leave now.
        soon(self.send.flush()).await.expect("route open");
    }

    pub(super) async fn write(&mut self, kind: Kind, body: &[u8]) {
        soon(write_record(&mut self.send, kind, body))
            .await
            .expect("send record");
    }

    /// Next record, nothing when the relay finished the stream, an error when it reset it.
    pub(super) async fn read(&mut self) -> io::Result<Option<(Kind, Vec<u8>)>> {
        soon(async {
            let mut header = [0; 5];
            if self.receive.read(&mut header[..1]).await? == 0 {
                return Ok(None);
            }
            self.receive.read_exact(&mut header[1..]).await?;
            let (kind, length) = Kind::parse_header(header).expect("record header");
            let mut body = vec![0; length];
            self.receive.read_exact(&mut body).await?;
            Ok(Some((kind, body)))
        })
        .await
    }

    pub(super) async fn record(&mut self) -> (Kind, Vec<u8>) {
        self.read().await.expect("open stream").expect("a record")
    }

    pub(super) async fn accepted(&mut self, session_id: &Digest32) {
        assert_eq!(self.record().await, (Kind::Accepted, session_id.to_vec()));
    }

    /// The relay says why the route ended, then finishes the stream.
    pub(super) async fn closed(&mut self) -> Close {
        let (kind, body) = self.record().await;
        assert_eq!((kind, body.len()), (Kind::Close, 1));
        assert!(self.read().await.expect("finished stream").is_none());
        Close::from_u8(body[0]).expect("close code")
    }
}
pub(super) async fn write_record(
    send: &mut RecordWriter<SendStream>,
    kind: Kind,
    body: &[u8],
) -> io::Result<()> {
    let mut record = kind.header(body.len()).expect("record header").to_vec();
    record.extend_from_slice(body);
    send.write_all(&record).await?;
    send.flush().await
}

/// What the test hub does with a TLS connection.
#[derive(Debug, Clone)]
pub(super) enum Answer {
    /// Complete the WebSocket handshake.
    Serve,
    /// Read the request and never answer.
    Silent,
    /// Answer with this HTTP response.
    Reject(String),
}

/// A hub that the test drives message by message.
pub(super) struct TestHub {
    url: String,
    trust_anchor: PathBuf,
    dials: Arc<AtomicUsize>,
    peers: mpsc::Receiver<HubPeer>,
    task: JoinHandle<()>,
}
impl TestHub {
    pub(super) async fn start(directory: &Path, name: &str, answer: Answer) -> Self {
        let certificate = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])
            .expect("hub certificate");
        let trust_anchor = directory.join(format!("{name}.pem"));
        std::fs::write(&trust_anchor, certificate.cert.pem()).expect("write trust anchor");
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.cert.der().clone()],
            PrivateKeyDer::try_from(certificate.signing_key.serialize_der()).expect("hub key"),
        )
        .expect("hub TLS");
        let socket = TcpSocket::new_v4().expect("hub socket");
        // Accepted sockets inherit it, so a hub that stops reading holds little.
        socket
            .set_recv_buffer_size(SOCKET_BUFFER_BYTES)
            .expect("receive buffer");
        socket
            .bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .expect("bind hub");
        let listener = socket.listen(16).expect("listen");
        let address = listener.local_addr().expect("hub address");
        let dials = Arc::new(AtomicUsize::new(0));
        let (admitted, peers) = mpsc::channel(16);
        let task = tokio::spawn(serve_hub(
            listener,
            TlsAcceptor::from(Arc::new(tls)),
            answer,
            Arc::clone(&dials),
            admitted,
        ));
        Self {
            url: format!("wss://{address}{HUB_PATH}"),
            trust_anchor,
            dials,
            peers,
            task,
        }
    }

    pub(super) fn url(&self) -> &str {
        &self.url
    }

    pub(super) fn config(&self) -> KaigiHubConfig {
        KaigiHubConfig {
            public_key_hex: hex::encode(public(HUB)),
            ws_url: self.url.clone(),
            trust_anchor_path: Some(self.trust_anchor.clone()),
        }
    }

    /// TCP connections so far.
    pub(super) fn dials(&self) -> usize {
        self.dials.load(Ordering::SeqCst)
    }

    pub(super) async fn accept(&mut self) -> HubPeer {
        soon(self.peers.recv()).await.expect("a relay connection")
    }
}
impl Drop for TestHub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve_hub(
    listener: TcpListener,
    tls: TlsAcceptor,
    answer: Answer,
    dials: Arc<AtomicUsize>,
    admitted: mpsc::Sender<HubPeer>,
) {
    // Connections that a silent hub leaves open.
    let mut silent = Vec::new();
    while let Ok((stream, _)) = listener.accept().await {
        dials.fetch_add(1, Ordering::SeqCst);
        // A relay that does not trust the certificate ends the connection here.
        let Ok(mut stream) = tls.accept(stream).await else {
            continue;
        };
        match &answer {
            Answer::Serve => {
                let socket = accept_hdr_async(stream, check_request)
                    .await
                    .expect("WebSocket handshake");
                if admitted.send(HubPeer { socket }).await.is_err() {
                    return;
                }
            }
            Answer::Silent => silent.push(stream),
            Answer::Reject(response) => {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.expect("HTTP request"));
                }
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("HTTP response");
                // The relay may have left as soon as it had the response.
                let _ = stream.shutdown().await;
            }
        }
    }
}
#[allow(clippy::result_large_err)]
fn check_request(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    assert_eq!(request.uri().path(), HUB_PATH);
    Ok(response)
}

/// The hub's end of one relay connection.
pub(super) struct HubPeer {
    pub(super) socket: WebSocketStream<TlsStream<TcpStream>>,
}
impl HubPeer {
    pub(super) async fn write(&mut self, kind: Kind, body: &[u8]) {
        let mut message = vec![kind as u8];
        message.extend_from_slice(body);
        soon(self.socket.send(Message::Binary(Bytes::from(message))))
            .await
            .expect("send to relay");
    }

    /// Next message, or nothing once the relay has left.
    pub(super) async fn read(&mut self) -> Option<(Kind, Vec<u8>)> {
        loop {
            match soon(self.socket.next()).await {
                Some(Ok(Message::Binary(message))) => {
                    let kind = Kind::from_u8(message[0]).expect("message kind");
                    return Some((kind, message[1..].to_vec()));
                }
                // The answer to a ping of this test.
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
                Some(Ok(other)) => panic!("unexpected WebSocket message {other:?}"),
            }
        }
    }

    pub(super) async fn challenge(&mut self) -> Digest32 {
        let nonce: Digest32 = rand::random();
        self.write(Kind::HubNonce, &nonce).await;
        nonce
    }

    /// The relay's answer to `nonce`, checked as a hub checks it.
    pub(super) async fn request(&mut self, nonce: &Digest32) -> KaigiHubOpenV1 {
        let (kind, body) = self.read().await.expect("the relay's request");
        assert_eq!(kind, Kind::HubOpen);
        let request = KaigiHubOpenV1::decode_wire(&body).expect("canonical request");
        request
            .verify(&public(HUB), nonce, now_ms())
            .expect("request of the ticket's relay");
        request
    }

    pub(super) async fn admit(&mut self) -> KaigiHubOpenV1 {
        let nonce = self.challenge().await;
        let request = self.request(&nonce).await;
        self.write(Kind::Accepted, &request.ticket.body.session_id)
            .await;
        request
    }

    /// The relay says why the route ended, then leaves.
    pub(super) async fn closed(&mut self) -> Close {
        let (kind, body) = self.read().await.expect("close record");
        assert_eq!((kind, body.len()), (Kind::Close, 1));
        assert!(self.read().await.is_none());
        Close::from_u8(body[0]).expect("close code")
    }
}

/// Exercise the byte-stream boundary of an authenticated strict lane. QUIC scheduling and the
/// codec have their own fixtures. Here one ticket pays exactly two full padded records.
#[tokio::test]
async fn strict_kaigi_exit_charges_both_directions_and_rejects_reuse_on_a_stream() {
    use crate::runtime::{ExitStreamResources, RelayRuntime};
    use iroha_data_model::soranet::kaigi_route::{KaigiHubFrameV1, KaigiRouteClassV1};

    let mut world = World::start(|_| ()).await;
    world.stop().await;
    let ticket = world.ticket(|body| body.max_bytes = 4 * 1024);
    let mut config = RelayConfig::load(world.path().join("relay.json")).unwrap();
    config.exit_routing.kaigi_stream = Some(world.route.clone());
    let runtime = RelayRuntime::new(config).unwrap();
    let transcript_hash = [0xb7; 32];
    let resources = runtime.circuit_context().monitor_resources(transcript_hash);
    let exit = ExitStreamResources {
        kaigi: resources.kaigi,
        privacy: resources.privacy,
        privacy_events: resources.privacy_events,
        privacy_mode: resources.mode.into(),
        mode: resources.mode,
        compliance: resources.compliance,
    };
    let bytes =
        |kind: Kind, body: &[u8]| [kind.header(body.len()).unwrap().as_slice(), body].concat();
    for path in [KaigiRoutePathV1::StrictExit(4), KaigiRoutePathV1::Stream(4)] {
        let binding = KaigiCircuitBindingV1 {
            transcript_hash,
            path,
        };
        let open = prove(&world.grant, &ticket, &binding)
            .encode_wire()
            .unwrap();
        let (mut member, relay) = tokio::io::duplex(8192);
        let (mut recv, mut send) = tokio::io::split(relay);
        let remote = SocketAddr::from((Ipv4Addr::LOCALHOST, 1234));
        let service =
            RelayRuntime::process_exit_stream(&exit, &mut send, &mut recv, remote, Some(path));
        let drive = async {
            let mut first = vec![crate::exit::ExitStreamTag::KaigiStream.as_u8(), 0];
            first.extend_from_slice(&CHANNEL);
            first.extend(bytes(Kind::Open, &open));
            member.write_all(&first).await.unwrap();
            if matches!(path, KaigiRoutePathV1::StrictExit(_)) {
                let mut peer = world.hub.accept().await;
                assert_eq!(peer.admit().await.ticket, ticket);
                let mut accepted = [0; 37];
                member.read_exact(&mut accepted).await.unwrap();
                assert_eq!(
                    accepted.as_slice(),
                    bytes(Kind::Accepted, &ticket.body.session_id)
                );
                let frame = KaigiHubFrameV1::Send {
                    class: KaigiRouteClassV1::Media,
                    to: Some(2),
                    payload: vec![0x12; 36],
                }
                .encode_wire()
                .unwrap();
                assert_eq!(frame.len(), 1024);
                let record = bytes(Kind::Frame, &frame);
                member.write_all(&record).await.unwrap();
                assert_eq!(peer.read().await, Some((Kind::Frame, frame.clone())));
                let reply = KaigiHubFrameV1::Deliver {
                    class: KaigiRouteClassV1::Media,
                    from: 2,
                    payload: vec![0x34; 36],
                }
                .encode_wire()
                .unwrap();
                peer.write(Kind::Frame, &reply).await;
                let mut received = vec![0; record.len()];
                member.read_exact(&mut received).await.unwrap();
                assert_eq!(received, bytes(Kind::Frame, &reply));
                member.write_all(&record).await.unwrap();
                assert_eq!(peer.closed().await, Close::Budget);
            }
            let code = match path {
                KaigiRoutePathV1::StrictExit(_) => Close::Budget,
                KaigiRoutePathV1::Stream(_) => Close::Refused,
            };
            let mut end = [0; 6];
            member.read_exact(&mut end).await.unwrap();
            assert_eq!(end.as_slice(), bytes(Kind::Close, &[code as u8]));
        };
        let (served, ()) = soon(async { tokio::join!(service, drive) }).await;
        served.expect("orderly refusal or close");
    }
    assert_eq!(world.hub.dials(), 1);
    let counts = runtime.metrics().kaigi().snapshot();
    assert_eq!((counts.to_hub_bytes, counts.to_member_bytes), (1024, 1024));
    assert_eq!(counts.closed[Close::Budget as usize], 1);
    assert_eq!(counts.refused[Close::Refused as usize], 1);
}
