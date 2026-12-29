//! The hub over real TLS WebSockets, driven by a relay and members reduced to the wire contract.
use super::{
    Issuer, NOW, PrivateTestDir, hub_identity, private_directory, public, random_key, soon,
};
use crate::{
    clock::Clock,
    hub::{Hub, HubError, HubIdentity, HubLimits, QueueLimit, SendRate, config::server_tls},
    record::{self, MAX_MESSAGE_BYTES},
};
use bytes::Bytes;
use futures::{SinkExt as _, StreamExt as _};
use iroha_crypto::PrivateKey;
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1, KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1, KaigiHubCloseV1,
        KaigiHubFrameV1 as Frame, KaigiHubOpenV1, KaigiRouteClassV1 as Class,
        KaigiRouteCloseV1 as Close, KaigiRouteGrantV1, KaigiRouteRecordKindV1 as Kind,
        KaigiRouteRevocationV1, KaigiRouteTicketBodyV1, KaigiRouteTicketV1,
    },
};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{PrivateKeyDer, ServerName},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::AsyncReadExt as _,
    net::TcpStream,
    sync::{oneshot, watch},
    task::JoinHandle,
    time::Instant,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

/// A running hub with its own state directory, certificate and clock.
pub(crate) struct TestHub {
    pub(crate) hub: Hub,
    pub(crate) identity: HubIdentity,
    pub(crate) time: watch::Sender<u64>,
    address: SocketAddr,
    server: Arc<ServerConfig>,
    client: Arc<ClientConfig>,
    directory: PrivateTestDir,
    limits: HubLimits,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

struct Running {
    hub: Hub,
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

async fn run(
    identity: &HubIdentity,
    limits: HubLimits,
    directory: &PrivateTestDir,
    server: &Arc<ServerConfig>,
    clock: watch::Receiver<u64>,
) -> Running {
    let hub = Hub::open_at(
        identity.clone(),
        limits,
        &directory.path().join("state"),
        Clock::Manual(clock),
    )
    .expect("open hub");
    let listener = Hub::listen(SocketAddr::from(([127, 0, 0, 1], 0))).expect("listen");
    let address = listener.local_addr().expect("address");
    let (stop, stopped) = oneshot::channel::<()>();
    let serving = tokio::spawn({
        let (hub, server) = (hub.clone(), Arc::clone(server));
        async move {
            hub.serve(listener, server, async {
                // A dropped handle stops the hub as well.
                let _ = stopped.await;
            })
            .await;
        }
    });
    Running {
        hub,
        address,
        stop,
        serving,
    }
}

impl TestHub {
    pub(crate) async fn start(limits: HubLimits) -> Self {
        let certified =
            rcgen::generate_simple_self_signed(vec!["hub.test".to_owned()]).expect("certificate");
        let certificate = certified.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into());
        let server = server_tls(vec![certificate.clone()], key).expect("server TLS");
        let mut roots = RootCertStore::empty();
        roots.add(certificate).expect("root");
        let client = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
        let identity = hub_identity();
        let directory = private_directory();
        let (time, clock) = watch::channel(NOW);
        let Running {
            hub,
            address,
            stop,
            serving,
        } = run(&identity, limits, &directory, &server, clock).await;
        Self {
            hub,
            identity,
            time,
            address,
            server,
            client: Arc::new(client),
            directory,
            limits,
            stop,
            serving,
        }
    }

    /// Stop the hub and wait until it has ended every session.
    pub(crate) async fn stop(self) -> (HubIdentity, PrivateTestDir) {
        self.stop.send(()).expect("running hub");
        soon(self.serving).await.expect("hub task");
        (self.identity, self.directory)
    }

    /// Stop the hub and open its state again in a new hub at the same time.
    pub(crate) async fn restart(self) -> Self {
        let Self {
            hub,
            identity,
            time,
            server,
            client,
            directory,
            limits,
            stop,
            serving,
            ..
        } = self;
        stop.send(()).expect("running hub");
        soon(serving).await.expect("hub task");
        drop(hub);
        let Running {
            hub,
            address,
            stop,
            serving,
        } = run(&identity, limits, &directory, &server, time.subscribe()).await;
        Self {
            hub,
            identity,
            time,
            address,
            server,
            client,
            directory,
            limits,
            stop,
            serving,
        }
    }

    /// Dial the hub as a relay and take its nonce.
    pub(crate) async fn dial(&self) -> Link {
        let mut link = Link {
            socket: self.connect().await,
            nonce: [0; 32],
            joined: None,
        };
        let (kind, body) = link.record().await;
        assert_eq!(kind, Kind::HubNonce);
        link.nonce = body.as_slice().try_into().expect("nonce");
        link
    }

    /// Connect and complete the TLS handshake, unless the hub closes the connection.
    async fn connect_tls(&self) -> std::io::Result<TlsStream<TcpStream>> {
        let tcp = TcpStream::connect(self.address).await?;
        let name = ServerName::try_from("hub.test").expect("server name");
        soon(TlsConnector::from(Arc::clone(&self.client)).connect(name, tcp)).await
    }

    async fn connect(&self) -> Socket {
        let tls = self.connect_tls().await.expect("TLS");
        soon(client_async("wss://hub.test/", tls))
            .await
            .expect("WebSocket")
            .0
    }

    /// Wait until the hub holds this many sessions.
    async fn sessions(&self, sessions: usize) {
        soon(async {
            while self.hub.status().sessions != sessions {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    async fn refuse(
        &self,
        grant: &KaigiRouteGrantV1,
        ticket: &KaigiRouteTicketV1,
        relay: &PrivateKey,
    ) -> Close {
        let mut link = self.dial().await;
        link.request(grant, ticket, relay).await;
        link.closed().await
    }

    /// Complete the opening for a member with a ticket of its own.
    pub(crate) async fn join(
        &self,
        issuer: &Issuer,
        edit: impl FnOnce(&mut KaigiRouteTicketBodyV1),
    ) -> Member {
        let (relay, holder) = (random_key(), random_key());
        let ticket = issuer.ticket(&public(&relay), &holder, edit);
        let mut link = self.dial().await;
        link.request(&issuer.grant, &ticket, &relay).await;
        let hello = link.accepted(&ticket).await;
        let answer = hello
            .answer(&ticket, self.identity.public_key(), &holder)
            .expect("genuine hub");
        link.frame(&answer).await;
        let Frame::Joined { label, peers } = link.next_frame().await else {
            panic!("expected the joined frame");
        };
        let Frame::Hello { nonce, .. } = hello else {
            panic!("expected the hub challenge");
        };
        link.joined = Some((
            *self.identity.public_key(),
            ticket.digest().expect("ticket"),
            nonce,
        ));
        Member {
            link,
            relay,
            holder,
            ticket,
            label,
            peers,
        }
    }
}

type Socket = WebSocketStream<TlsStream<TcpStream>>;

/// The relay's end of one hub socket.
pub(crate) struct Link {
    socket: Socket,
    pub(crate) nonce: Digest32,
    joined: Option<(Digest32, Digest32, Digest32)>,
}

impl Link {
    async fn message(&mut self, message: Message) {
        soon(self.socket.send(message)).await.expect("send");
    }

    pub(crate) async fn send(&mut self, kind: Kind, body: &[u8]) {
        self.message(Message::Binary(record::message(kind, body)))
            .await;
    }

    async fn frame(&mut self, frame: &Frame) {
        self.send(Kind::Frame, &frame.encode_wire().expect("frame"))
            .await;
    }

    pub(crate) async fn request(
        &mut self,
        grant: &KaigiRouteGrantV1,
        ticket: &KaigiRouteTicketV1,
        relay: &PrivateKey,
    ) {
        let open = KaigiHubOpenV1::sign(grant.clone(), ticket.clone(), &self.nonce, relay)
            .expect("relay proof");
        self.send(Kind::HubOpen, &open.encode_wire().expect("open"))
            .await;
    }

    /// The next record, or nothing once the hub has closed the socket. Cancel-safe.
    pub(crate) async fn next(&mut self) -> Option<(Kind, Vec<u8>)> {
        let message = loop {
            match self.socket.next().await? {
                Ok(Message::Binary(message)) => break message,
                // The socket answers by itself.
                Ok(Message::Ping(_)) => {}
                Ok(Message::Close(_)) | Err(_) => return None,
                Ok(message) => panic!("the hub sends no {message:?}"),
            }
        };
        let (kind, body) = record::parse(&message).expect("record");
        Some((kind, body.to_vec()))
    }

    async fn record(&mut self) -> (Kind, Vec<u8>) {
        soon(self.next()).await.expect("open socket")
    }

    pub(crate) async fn next_frame(&mut self) -> Frame {
        let (kind, body) = self.record().await;
        assert_eq!(kind, Kind::Frame, "{body:?}");
        Frame::decode_wire(&body).expect("frame")
    }

    async fn accepted(&mut self, ticket: &KaigiRouteTicketV1) -> Frame {
        let (kind, body) = self.record().await;
        assert_eq!(
            (kind, body.as_slice()),
            (Kind::Accepted, &ticket.body.session_id[..])
        );
        self.next_frame().await
    }

    pub(crate) fn close_code(&self, kind: Kind, body: &[u8]) -> Close {
        if let Some((hub, opening, challenge)) = &self.joined {
            assert_eq!(kind, Kind::HubClose);
            return KaigiHubCloseV1::decode_wire(body)
                .and_then(|proof| proof.verify(hub, opening, challenge))
                .expect("authenticated close");
        }
        assert_eq!((kind, body.len()), (Kind::Close, 1));
        Close::from_u8(body[0]).expect("close code")
    }

    /// Take the close code, and see that nothing follows it.
    pub(crate) async fn closed(&mut self) -> Close {
        let (kind, body) = self.record().await;
        let code = self.close_code(kind, &body);
        while let Some(message) = soon(self.socket.next()).await {
            assert!(
                matches!(message, Ok(Message::Close(_)) | Err(_)),
                "a record after the close code"
            );
        }
        code
    }

    async fn revoked(&mut self, revocation: &KaigiRouteRevocationV1) {
        self.forwarded(revocation).await;
        assert_eq!(self.closed().await, Close::Revoked);
    }

    async fn forwarded(&mut self, revocation: &KaigiRouteRevocationV1) {
        let (kind, body) = self.record().await;
        assert_eq!(kind, Kind::Revocation);
        assert_eq!(
            KaigiRouteRevocationV1::decode_wire(&body).as_ref(),
            Ok(revocation)
        );
    }
}

/// A joined session with both of its keys, seen from its relay.
pub(crate) struct Member {
    pub(crate) link: Link,
    relay: PrivateKey,
    holder: PrivateKey,
    pub(crate) ticket: KaigiRouteTicketV1,
    pub(crate) label: u32,
    pub(crate) peers: Vec<u32>,
}

impl Member {
    pub(crate) async fn payload(&mut self, class: Class, to: Option<u32>, payload: &[u8]) {
        self.link
            .frame(&Frame::Send {
                class,
                to,
                payload: payload.to_vec(),
            })
            .await;
    }

    pub(crate) async fn deliver(&mut self, class: Class, from: u32, payload: &[u8]) {
        assert_eq!(
            self.link.next_frame().await,
            Frame::Deliver {
                class,
                from,
                payload: payload.to_vec()
            }
        );
    }

    /// Ask for a renewal under `ticket`.
    async fn renew(&mut self, issuer: &Issuer, ticket: &KaigiRouteTicketV1) {
        let relay = self.relay.clone();
        self.link.request(&issuer.grant, ticket, &relay).await;
    }

    pub(crate) async fn revoke(&mut self, revocation: &KaigiRouteRevocationV1) {
        self.link
            .send(Kind::Revocation, &revocation.encode_wire().expect("wire"))
            .await;
    }
}

const fn joined(label: u32) -> Frame {
    Frame::PeerJoined { label }
}

const fn left(label: u32) -> Frame {
    Frame::PeerLeft { label }
}

#[tokio::test]
async fn members_meet_exchange_payloads_and_leave() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |_| {}).await;
    let mut c = hub
        .join(&issuer, |ticket| ticket.may_broadcast = false)
        .await;
    assert_eq!((&a.peers[..], &b.peers[..]), (&[][..], &[a.label][..]));
    assert_eq!(c.peers, [a.label, b.label]);
    assert_eq!(a.link.next_frame().await, joined(b.label));
    assert_eq!(a.link.next_frame().await, joined(c.label));
    assert_eq!(b.link.next_frame().await, joined(c.label));
    let status = hub.hub.status();
    assert_eq!((status.channels, status.sessions), (1, 3));

    a.payload(Class::Media, None, b"to all").await;
    b.deliver(Class::Media, a.label, b"to all").await;
    c.deliver(Class::Media, a.label, b"to all").await;
    c.payload(Class::Control, Some(a.label), b"to one").await;
    a.deliver(Class::Control, c.label, b"to one").await;
    // The sender and an unknown label receive nothing, which the next payload shows.
    a.payload(Class::Control, Some(a.label), b"to self").await;
    a.payload(Class::Control, Some(c.label + 1), b"to nobody")
        .await;
    let largest = vec![7; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1];
    a.payload(Class::Media, Some(b.label), &largest).await;
    b.deliver(Class::Media, a.label, &largest).await;
    b.payload(Class::Media, None, b"back").await;
    a.deliver(Class::Media, b.label, b"back").await;
    c.deliver(Class::Media, b.label, b"back").await;

    b.link.send(Kind::Close, &[Close::Left as u8]).await;
    assert_eq!(a.link.next_frame().await, left(b.label));
    assert_eq!(c.link.next_frame().await, left(b.label));
    // A socket that ends without a close code leaves as well.
    let label = c.label;
    drop(c);
    assert_eq!(a.link.next_frame().await, left(label));
    hub.stop().await;
}

#[tokio::test]
async fn channels_are_separate() {
    let hub = TestHub::start(HubLimits::default()).await;
    let (one, two) = (Issuer::new(&hub.identity, 2), Issuer::new(&hub.identity, 2));
    let mut a = hub.join(&one, |_| {}).await;
    let mut b = hub.join(&two, |_| {}).await;
    assert_eq!(b.peers, []);
    a.payload(Class::Media, None, b"one").await;
    a.payload(Class::Media, Some(b.label), b"one").await;
    let mut c = hub.join(&two, |_| {}).await;
    c.payload(Class::Media, None, b"two").await;
    assert_eq!(b.link.next_frame().await, joined(c.label));
    b.deliver(Class::Media, c.label, b"two").await;
}

#[tokio::test]
async fn credentials_of_another_hub_grant_or_relay_are_refused() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let (relay, holder) = (random_key(), random_key());
    let ticket = issuer.ticket(&public(&relay), &holder, |_| {});

    // A grant that this hub never signed.
    let foreign = Issuer::new(&hub_identity(), 8);
    let foreign_ticket = foreign.ticket(&public(&relay), &holder, |_| {});
    assert_eq!(
        hub.refuse(&foreign.grant, &foreign_ticket, &relay).await,
        Close::Refused
    );
    // A grant with a changed signature.
    let mut forged = issuer.grant.clone();
    forged.signature[0] ^= 1;
    assert_eq!(hub.refuse(&forged, &ticket, &relay).await, Close::Refused);
    // A ticket from another issuer.
    assert_eq!(
        hub.refuse(&issuer.grant, &foreign_ticket, &relay).await,
        Close::Refused
    );
    // A renewal without a live session.
    let renewal = issuer.ticket(&public(&relay), &holder, |body| body.renews = Some([9; 32]));
    assert_eq!(
        hub.refuse(&issuer.grant, &renewal, &relay).await,
        Close::Refused
    );
    // A second grant for a live channel.
    let _member = hub.join(&issuer, |_| {}).await;
    let mut body = issuer.grant.body.clone();
    body.max_sessions += 1;
    let mut second = issuer.clone();
    second.grant = KaigiRouteGrantV1::sign(body, hub.identity.key()).expect("grant");
    let second_ticket = second.ticket(&public(&relay), &holder, |_| {});
    assert_eq!(
        hub.refuse(&second.grant, &second_ticket, &relay).await,
        Close::Refused
    );
    // None of these consumed the valid ticket.
    let mut link = hub.dial().await;
    link.request(&issuer.grant, &ticket, &relay).await;
    link.accepted(&ticket).await;
}

#[tokio::test]
async fn a_recorded_relay_message_fails_against_a_new_nonce() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let (relay, holder) = (random_key(), random_key());
    let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
    let stale = hub.dial().await.nonce;
    let mut link = hub.dial().await;
    assert_ne!(link.nonce, stale);
    link.nonce = stale;
    link.request(&issuer.grant, &ticket, &relay).await;
    assert_eq!(link.closed().await, Close::Refused);
    assert_eq!(hub.hub.status().sessions, 0);
}

#[tokio::test]
async fn tickets_work_once_within_their_window_also_after_a_restart() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let a = hub.join(&issuer, |_| {}).await;
    assert_eq!(
        hub.refuse(&issuer.grant, &a.ticket, &a.relay).await,
        Close::Refused
    );
    let hub = hub.restart().await;
    assert_eq!(
        hub.refuse(&issuer.grant, &a.ticket, &a.relay).await,
        Close::Refused,
        "a restart does not free a consumed ticket"
    );

    let (relay, holder) = (random_key(), random_key());
    let early = issuer.ticket(&public(&relay), &holder, |body| {
        body.valid_after_ms += 1;
    });
    assert_eq!(
        hub.refuse(&issuer.grant, &early, &relay).await,
        Close::Expired
    );
    let late = issuer.ticket(&public(&relay), &holder, |_| {});
    hub.time.send_replace(late.body.open_before_ms);
    assert_eq!(
        hub.refuse(&issuer.grant, &late, &relay).await,
        Close::Expired
    );
}

#[tokio::test]
async fn a_clock_that_was_ahead_sends_members_elsewhere_and_stops_the_next_start() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    hub.time.send_replace(NOW + 90_000);
    drop(
        hub.join(&issuer, |body| {
            body.valid_after_ms = NOW + 90_000;
            body.open_before_ms = NOW + 150_000;
        })
        .await,
    );
    hub.time.send_replace(NOW);
    let (relay, holder) = (random_key(), random_key());
    let honest = issuer.ticket(&public(&relay), &holder, |_| {});
    assert_eq!(
        hub.refuse(&issuer.grant, &honest, &relay).await,
        Close::Unavailable,
        "the ticket has not expired"
    );

    let (identity, directory) = hub.stop().await;
    let open = |now_ms| {
        Hub::open_at(
            identity.clone(),
            HubLimits::default(),
            &directory.path().join("state"),
            Clock::Manual(watch::channel(now_ms).1),
        )
        .map(drop)
    };
    assert!(matches!(open(NOW + 59_999), Err(HubError::ClockWentBack)));
    open(NOW + 60_000).expect("an ordinary correction");
}

#[tokio::test]
async fn one_of_two_simultaneous_uses_of_a_ticket_wins() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let (relay, holder) = (random_key(), random_key());
    let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
    let mut links = [hub.dial().await, hub.dial().await];
    for link in &mut links {
        link.request(&issuer.grant, &ticket, &relay).await;
    }
    let mut answers = Vec::new();
    for link in &mut links {
        answers.push(link.record().await);
    }
    answers.sort_by_key(|(kind, _)| *kind as u8);
    assert_eq!(
        answers,
        [
            (Kind::Close, vec![Close::Refused as u8]),
            (Kind::Accepted, ticket.body.session_id.to_vec()),
        ]
    );
}

#[tokio::test]
async fn a_relay_cannot_take_the_place_of_the_holder() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut watcher = hub.join(&issuer, |_| {}).await;
    let (relay, holder) = (random_key(), random_key());

    // The relay signs with its own key.
    let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
    let mut link = hub.dial().await;
    link.request(&issuer.grant, &ticket, &relay).await;
    let Frame::Hello { nonce, .. } = link.accepted(&ticket).await else {
        panic!("expected the challenge");
    };
    let impostor = issuer.ticket(&public(&relay), &relay, |_| {});
    let answer = Frame::hello(&impostor, nonce, hub.identity.key())
        .and_then(|hello| hello.answer(&impostor, hub.identity.public_key(), &relay))
        .expect("the relay's own answer");
    link.frame(&answer).await;
    assert_eq!(link.closed().await, Close::Refused);

    // The relay sends a payload instead of a proof.
    let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
    let mut link = hub.dial().await;
    link.request(&issuer.grant, &ticket, &relay).await;
    link.accepted(&ticket).await;
    link.frame(&Frame::Send {
        class: Class::Media,
        to: None,
        payload: b"early".to_vec(),
    })
    .await;
    assert_eq!(link.closed().await, Close::Refused);

    // The channel never saw either of them.
    let member = hub.join(&issuer, |_| {}).await;
    assert_eq!(watcher.link.next_frame().await, joined(member.label));
    assert_eq!(member.peers, [watcher.label]);
}

#[tokio::test]
async fn a_broadcast_needs_permission() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |body| body.may_broadcast = false).await;
    assert_eq!(a.link.next_frame().await, joined(b.label));
    b.payload(Class::Media, None, b"uninvited").await;
    assert_eq!(b.link.closed().await, Close::Refused);
    assert_eq!(a.link.next_frame().await, left(b.label));
}

#[tokio::test]
async fn malformed_and_unexpected_messages_end_the_session() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let refused = [
        Message::Text("text".into()),
        Message::Binary(Bytes::new()),
        Message::Binary(Bytes::from_static(&[99, 0])),
        Message::Binary(record::message(Kind::Frame, b"not a frame")),
        Message::Binary(record::frame(&joined(3)).expect("frame")),
        Message::Binary(record::message(Kind::Accepted, &[1; 32])),
        Message::Binary(record::message(Kind::HubNonce, &[1; 32])),
        Message::Binary(record::message(Kind::Revocation, b"not a revocation")),
        Message::Binary(record::message(Kind::HubOpen, b"not an open")),
    ];
    for message in refused {
        let mut member = hub.join(&issuer, |_| {}).await;
        member.link.message(message).await;
        assert_eq!(member.link.closed().await, Close::Refused);
    }
    // A message over the limit is not read, so the hub ends the connection.
    let mut member = hub.join(&issuer, |_| {}).await;
    let _ = member
        .link
        .socket
        .send(Message::Binary(vec![0; MAX_MESSAGE_BYTES + 1].into()))
        .await;
    while let Some(Ok(_)) = soon(member.link.socket.next()).await {}
    // The first message of a connection must be an open.
    let mut link = hub.dial().await;
    link.send(Kind::Accepted, &[1; 32]).await;
    assert_eq!(link.closed().await, Close::Refused);
}

/// A hub that keeps a few records for a receiver, and no limit on senders that a test reaches.
fn small_queues() -> HubLimits {
    let queue = QueueLimit {
        records: 4,
        bytes: 1 << 20,
    };
    HubLimits {
        control_queue: queue,
        media_queue: queue,
        send_rate: SendRate {
            bytes_per_second: u32::MAX,
            burst_bytes: u32::MAX,
            records_per_second: u32::MAX,
            burst_records: u32::MAX,
        },
        close_timeout: Duration::from_millis(200),
        // A receiver that reads nothing keeps its session while a test floods it.
        stall_timeout: super::PATIENCE,
        ..HubLimits::default()
    }
}

// More than the socket buffers between the hub and a receiver that does not read.
const FLOOD: u32 = 512;

fn numbered(number: u32) -> Vec<u8> {
    let mut payload = vec![0x5A; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1];
    payload[..4].copy_from_slice(&number.to_be_bytes());
    payload
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_receiver_loses_old_media_with_an_exact_count_and_delays_nobody() {
    let hub = TestHub::start(small_queues()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut slow = hub.join(&issuer, |_| {}).await;
    let mut fast = hub.join(&issuer, |_| {}).await;
    let mut sender = hub.join(&issuer, |_| {}).await;
    assert_eq!(fast.link.next_frame().await, joined(sender.label));

    // `fast` receives every payload although `slow` reads nothing.
    for number in 0..FLOOD {
        sender.payload(Class::Media, None, &numbered(number)).await;
        fast.deliver(Class::Media, sender.label, &numbered(number))
            .await;
    }
    sender.payload(Class::Control, None, b"done").await;
    fast.deliver(Class::Control, sender.label, b"done").await;

    // Control overtakes the waiting media, and every missing payload is counted.
    assert_eq!(slow.link.next_frame().await, joined(fast.label));
    assert_eq!(slow.link.next_frame().await, joined(sender.label));
    let (mut dropped, mut next, mut done) = (0, 0, false);
    while next < FLOOD || !done {
        match slow.link.next_frame().await {
            Frame::Dropped { count } => dropped += count,
            Frame::Deliver {
                class: Class::Control,
                payload,
                ..
            } => {
                assert_eq!(payload, b"done");
                done = true;
            }
            Frame::Deliver { payload, .. } => {
                let number = u32::from_be_bytes(payload[..4].try_into().expect("number"));
                assert!(number >= next, "media keeps its order");
                assert_eq!(payload, numbered(number));
                assert!(
                    dropped >= u64::from(number - next),
                    "a loss is reported first"
                );
                dropped -= u64::from(number - next);
                next = number + 1;
            }
            frame => panic!("unexpected {frame:?}"),
        }
    }
    assert_eq!(dropped, 0, "nothing else was dropped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_control_overflow_ends_only_the_slow_receiver() {
    let hub = TestHub::start(small_queues()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let slow = hub.join(&issuer, |_| {}).await;
    let mut fast = hub.join(&issuer, |_| {}).await;
    let mut sender = hub.join(&issuer, |_| {}).await;
    assert_eq!(fast.link.next_frame().await, joined(sender.label));
    let mut left_after = None;
    for number in 0..FLOOD {
        sender
            .payload(Class::Control, None, &numbered(number))
            .await;
        loop {
            match fast.link.next_frame().await {
                Frame::PeerLeft { label } => {
                    assert_eq!(label, slow.label);
                    left_after = Some(number);
                }
                frame => {
                    assert_eq!(
                        frame,
                        Frame::Deliver {
                            class: Class::Control,
                            from: sender.label,
                            payload: numbered(number)
                        }
                    );
                    break;
                }
            }
        }
        if left_after.is_some() {
            break;
        }
    }
    assert!(left_after.is_some(), "the slow receiver was ended");
    assert_eq!(sender.link.next_frame().await, left(slow.label));
}

#[tokio::test]
async fn a_sender_over_its_rate_waits_and_the_payloads_still_arrive() {
    let mut limits = HubLimits::default();
    limits.send_rate = SendRate {
        records_per_second: 10,
        burst_records: 2,
        ..limits.send_rate
    };
    let hub = TestHub::start(limits).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |_| {}).await;
    let start = Instant::now();
    for number in 0..5_u8 {
        a.payload(Class::Media, Some(b.label), &[number]).await;
    }
    for number in 0..5_u8 {
        b.deliver(Class::Media, a.label, &[number]).await;
    }
    // Two pass at once and three wait for a tenth of a second each.
    assert!(start.elapsed() >= Duration::from_millis(290));
}

#[tokio::test]
async fn pings_count_against_the_rate() {
    let mut limits = HubLimits::default();
    limits.send_rate = SendRate {
        records_per_second: 10,
        burst_records: 2,
        ..limits.send_rate
    };
    let hub = TestHub::start(limits).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |_| {}).await;
    let start = Instant::now();
    for _ in 0..4 {
        a.link.message(Message::Ping(Bytes::new())).await;
    }
    a.payload(Class::Media, Some(b.label), b"after").await;
    b.deliver(Class::Media, a.label, b"after").await;
    assert!(start.elapsed() >= Duration::from_millis(290));
}

#[tokio::test]
async fn a_relay_that_answers_no_ping_loses_its_session() {
    let hub = TestHub::start(HubLimits {
        stall_timeout: Duration::from_secs(1),
        ..HubLimits::default()
    })
    .await;
    let issuer = Issuer::new(&hub.identity, 8);
    // Nobody reads the first socket. The second one is read, and so it answers.
    let vanished = hub.join(&issuer, |_| {}).await;
    let mut listener = hub.join(&issuer, |_| {}).await;
    assert_eq!(listener.link.next_frame().await, left(vanished.label));
    hub.sessions(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receiver_that_takes_nothing_loses_its_session() {
    let hub = TestHub::start(HubLimits {
        stall_timeout: Duration::from_millis(300),
        ..small_queues()
    })
    .await;
    let issuer = Issuer::new(&hub.identity, 8);
    let stalled = hub.join(&issuer, |_| {}).await;
    let mut fast = hub.join(&issuer, |_| {}).await;
    let mut sender = hub.join(&issuer, |_| {}).await;
    assert_eq!(fast.link.next_frame().await, joined(sender.label));
    // Media alone never ends a session for its volume, so only the stall does.
    soon(async {
        for number in 0.. {
            sender.payload(Class::Media, None, &numbered(number)).await;
            match fast.link.next_frame().await {
                Frame::PeerLeft { label } => {
                    assert_eq!(label, stalled.label);
                    return;
                }
                Frame::Deliver { payload, .. } => assert_eq!(payload, numbered(number)),
                frame => panic!("unexpected {frame:?}"),
            }
        }
    })
    .await;
    hub.sessions(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_queues_too_much_loses_its_stalled_receivers_and_no_other_call_does() {
    let queue = QueueLimit {
        records: 4_096,
        bytes: 4 << 20,
    };
    let limits = HubLimits {
        control_queue: queue,
        media_queue: queue,
        queued_bytes: 8 << 20,
        ..small_queues()
    };
    let hub = TestHub::start(limits).await;
    let (greedy, quiet) = (Issuer::new(&hub.identity, 8), Issuer::new(&hub.identity, 8));
    let mut speaker = hub.join(&quiet, |_| {}).await;
    let mut listener = hub.join(&quiet, |_| {}).await;
    let mut stalled = Vec::new();
    for _ in 0..6 {
        stalled.push(hub.join(&greedy, |_| {}).await);
    }
    let mut sender = hub.join(&greedy, |_| {}).await;
    // The listener takes nothing until the end either.
    for number in 0..8 {
        speaker
            .payload(Class::Control, None, &numbered(number))
            .await;
    }

    // Six queues of the same length reach the hub's limit long before one reaches its own.
    let mut gone = Vec::new();
    let mut number = 0;
    while gone.len() < 3 {
        let receiver = &stalled[number as usize % stalled.len()];
        sender
            .payload(Class::Control, Some(receiver.label), &numbered(number))
            .await;
        number += 1;
        assert!(hub.hub.status().queued_bytes <= 2 * limits.queued_bytes);
        // The hub handles a sender's records in order. This one comes back once the last is queued.
        sender.link.message(Message::Ping(Bytes::new())).await;
        loop {
            match soon(sender.link.socket.next()).await.expect("open socket") {
                Ok(Message::Pong(_)) => break,
                Ok(Message::Binary(message)) => {
                    let (_, body) = record::parse(&message).expect("record");
                    let Ok(Frame::PeerLeft { label }) = Frame::decode_wire(body) else {
                        panic!("only departures reach the sender");
                    };
                    gone.push(label);
                }
                message => panic!("unexpected {message:?}"),
            }
        }
    }
    assert!(
        gone.iter()
            .all(|label| stalled.iter().any(|member| member.label == *label)),
        "only receivers that take nothing"
    );
    for number in 0..8 {
        listener
            .deliver(Class::Control, speaker.label, &numbered(number))
            .await;
    }
    listener.payload(Class::Media, None, b"still here").await;
    assert_eq!(speaker.link.next_frame().await, joined(listener.label));
    speaker
        .deliver(Class::Media, listener.label, b"still here")
        .await;
}

#[tokio::test]
async fn labels_are_never_used_again() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 2);
    let mut watcher = hub.join(&issuer, |_| {}).await;
    let mut highest = watcher.label;
    for _ in 0..5 {
        let member = hub.join(&issuer, |_| {}).await;
        assert!(member.label > highest);
        highest = member.label;
        drop(member);
        assert_eq!(watcher.link.next_frame().await, joined(highest));
        assert_eq!(watcher.link.next_frame().await, left(highest));
    }
}

#[tokio::test]
async fn a_renewal_keeps_the_label_and_moves_the_lease() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 2);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |_| {}).await;
    assert_eq!(a.link.next_frame().await, joined(b.label));

    // Two renewals: the second is signed over the nonce that came with the first.
    for round in 1..=2_u64 {
        let renewal = issuer.ticket(&public(&a.relay), &a.holder, |body| {
            body.renews = Some(a.ticket.body.session_id);
            body.valid_after_ms = NOW;
            body.expires_at_ms += round * 60_000;
        });
        a.renew(&issuer, &renewal).await;
        let (kind, nonce) = a.link.record().await;
        assert_eq!(kind, Kind::HubNonce);
        assert_ne!(nonce, a.link.nonce);
        a.link.nonce = nonce.try_into().expect("nonce");
        let (kind, session) = a.link.record().await;
        assert_eq!(
            (kind, &session[..]),
            (Kind::Accepted, &renewal.body.session_id[..])
        );
        a.ticket = renewal;
    }
    // The first lease ends. The renewed session goes on, and `b` does not.
    hub.time.send_replace(b.ticket.body.expires_at_ms);
    assert_eq!(b.link.closed().await, Close::Expired);
    assert_eq!(a.link.next_frame().await, left(b.label));
    hub.time.send_replace(a.ticket.body.expires_at_ms - 1);
    a.payload(Class::Media, None, b"to nobody").await;
    hub.sessions(1).await;
    hub.time.send_replace(a.ticket.body.expires_at_ms);
    assert_eq!(a.link.closed().await, Close::Expired);
}

#[tokio::test]
async fn a_renewal_by_another_holder_session_or_ticket_is_refused() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let other = Issuer::new(&hub.identity, 8);
    for case in 0..5 {
        let mut a = hub.join(&issuer, |_| {}).await;
        let relay = public(&a.relay);
        let renews = Some(a.ticket.body.session_id);
        let (from, renewal) = match case {
            // The relay hands the session to a key of its own.
            0 => (
                &issuer,
                issuer.ticket(&relay, &random_key(), |body| body.renews = renews),
            ),
            1 => (
                &issuer,
                issuer.ticket(&relay, &a.holder, |body| body.renews = Some([7; 32])),
            ),
            2 => (&issuer, issuer.ticket(&relay, &a.holder, |_| {})),
            3 => (&issuer, a.ticket.clone()),
            _ => (
                &other,
                other.ticket(&relay, &a.holder, |body| body.renews = renews),
            ),
        };
        a.renew(from, &renewal).await;
        assert_eq!(a.link.closed().await, Close::Refused, "case {case}");
    }
    // A renewal ticket works once as well.
    let mut a = hub.join(&issuer, |_| {}).await;
    let relay = public(&a.relay);
    let renewal = issuer.ticket(&relay, &a.holder, |body| {
        body.renews = Some(a.ticket.body.session_id);
    });
    a.renew(&issuer, &renewal).await;
    let (_, nonce) = a.link.record().await;
    a.link.nonce = nonce.try_into().expect("nonce");
    assert_eq!(a.link.record().await.0, Kind::Accepted);
    a.renew(&issuer, &renewal).await;
    assert_eq!(a.link.closed().await, Close::Refused);
}

#[tokio::test]
async fn a_revocation_ends_its_sessions_and_reaches_every_other_relay() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut host = hub.join(&issuer, |body| body.generation = 2).await;
    let mut old = hub.join(&issuer, |_| {}).await;
    let mut named = hub.join(&issuer, |body| body.generation = 2).await;
    let mut kept = hub.join(&issuer, |body| body.generation = 2).await;
    for member in [&old, &named, &kept] {
        assert_eq!(host.link.next_frame().await, joined(member.label));
    }
    for member in [&named, &kept] {
        assert_eq!(old.link.next_frame().await, joined(member.label));
    }
    assert_eq!(named.link.next_frame().await, joined(kept.label));

    let revocation = issuer.revocation(5, 2, &[named.ticket.body.session_id]);
    host.revoke(&revocation).await;
    old.link.revoked(&revocation).await;
    named.link.revoked(&revocation).await;
    for member in [&mut host, &mut kept] {
        // The two notices and the forwarded revocation come from different tasks.
        let (mut gone, mut forwarded) = (Vec::new(), false);
        while gone.len() < 2 || !forwarded {
            match member.link.record().await {
                (Kind::Frame, body) => match Frame::decode_wire(&body).expect("frame") {
                    Frame::PeerLeft { label } => gone.push(label),
                    frame => panic!("unexpected {frame:?}"),
                },
                (Kind::Revocation, body) => {
                    assert_eq!(
                        KaigiRouteRevocationV1::decode_wire(&body).as_ref(),
                        Ok(&revocation)
                    );
                    forwarded = true;
                }
                (kind, _) => panic!("unexpected {kind:?}"),
            }
        }
        gone.sort_unstable();
        assert_eq!(gone, [old.label, named.label]);
    }

    // An older or repeated revocation changes nothing. The media behind them shows it.
    host.revoke(&issuer.revocation(4, 9, &[])).await;
    host.revoke(&revocation).await;
    host.payload(Class::Media, None, b"still here").await;
    kept.deliver(Class::Media, host.label, b"still here").await;

    // New sessions meet it as well, also after a restart.
    let refuse = async |hub: &TestHub| {
        let (relay, holder) = (random_key(), random_key());
        let stale = issuer.ticket(&public(&relay), &holder, |_| {});
        let mut link = hub.dial().await;
        link.request(&issuer.grant, &stale, &relay).await;
        link.revoked(&revocation).await;
    };
    refuse(&hub).await;
    let hub = hub.restart().await;
    refuse(&hub).await;
    hub.join(&issuer, |body| body.generation = 2).await;
}

/// It can be longer than any frame.
#[tokio::test]
async fn the_longest_revocation_reaches_every_relay_and_the_disk() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut host = hub.join(&issuer, |_| {}).await;
    let mut named = hub.join(&issuer, |_| {}).await;
    let mut sessions: Vec<_> = (1..KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1 as u64)
        .map(|index| {
            let mut id = [0xFF; 32];
            id[..8].copy_from_slice(&index.to_be_bytes());
            id
        })
        .collect();
    let ended = sessions[0];
    sessions.push(named.ticket.body.session_id);
    let revocation = issuer.revocation(1, 0, &sessions);
    host.revoke(&revocation).await;
    named.link.revoked(&revocation).await;

    let hub = hub.restart().await;
    let (relay, holder) = (random_key(), random_key());
    let stale = issuer.ticket(&public(&relay), &holder, |body| body.session_id = ended);
    let mut link = hub.dial().await;
    link.request(&issuer.grant, &stale, &relay).await;
    link.revoked(&revocation).await;
}

#[tokio::test]
async fn a_renewal_does_not_escape_the_revocation_of_its_session() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut host = hub.join(&issuer, |_| {}).await;
    for sequence in 1..=8 {
        let mut a = hub.join(&issuer, |_| {}).await;
        let old = a.ticket.body.session_id;
        let renewal = issuer.ticket(&public(&a.relay), &a.holder, |body| {
            body.renews = Some(old);
        });
        // The hub can apply them in either order.
        let revocation = issuer.revocation(sequence, 0, &[old]);
        tokio::join!(a.renew(&issuer, &renewal), host.revoke(&revocation));
        loop {
            match a.link.record().await {
                (kind @ Kind::HubClose, body) => {
                    assert_eq!(a.link.close_code(kind, &body), Close::Revoked);
                    break;
                }
                (Kind::HubNonce | Kind::Accepted | Kind::Revocation, _) => {}
                (kind, _) => panic!("unexpected {kind:?}"),
            }
        }
    }
}

#[tokio::test]
async fn only_the_issuer_can_revoke_and_may_end_its_own_session() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |body| body.generation = 2).await;
    assert_eq!(a.link.next_frame().await, joined(b.label));
    let mut forged = issuer.revocation(1, 9, &[]);
    forged.signature[0] ^= 1;
    b.revoke(&forged).await;
    assert_eq!(b.link.closed().await, Close::Refused);
    assert_eq!(a.link.next_frame().await, left(b.label));

    let mut c = hub.join(&issuer, |body| body.generation = 2).await;
    assert_eq!(a.link.next_frame().await, joined(c.label));
    let revocation = issuer.revocation(1, 2, &[]);
    a.revoke(&revocation).await;
    a.link.revoked(&revocation).await;
    // The other relay still learns it, and it is still durable.
    let (mut gone, mut forwarded) = (false, false);
    while !(gone && forwarded) {
        match c.link.record().await.0 {
            Kind::Frame => gone = true,
            Kind::Revocation => forwarded = true,
            kind => panic!("unexpected {kind:?}"),
        }
    }
    let hub = hub.restart().await;
    let (relay, holder) = (random_key(), random_key());
    let stale = issuer.ticket(&public(&relay), &holder, |_| {});
    let mut link = hub.dial().await;
    link.request(&issuer.grant, &stale, &relay).await;
    link.revoked(&revocation).await;
}

#[tokio::test]
async fn a_revocation_during_the_opening_stops_the_join() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut host = hub.join(&issuer, |body| body.generation = 2).await;
    let (relay, holder) = (random_key(), random_key());
    let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
    let mut link = hub.dial().await;
    link.request(&issuer.grant, &ticket, &relay).await;
    let hello = link.accepted(&ticket).await;
    let revocation = issuer.revocation(1, 2, &[]);
    host.revoke(&revocation).await;
    host.link.forwarded(&revocation).await;
    let answer = hello
        .answer(&ticket, hub.identity.public_key(), &holder)
        .expect("answer");
    link.frame(&answer).await;
    link.revoked(&revocation).await;
}

#[tokio::test]
async fn session_limits_hold_per_channel_and_over_the_hub() {
    let hub = TestHub::start(HubLimits {
        max_sessions: 3,
        max_channels: 2,
        ..HubLimits::default()
    })
    .await;
    let (one, two, three) = (
        Issuer::new(&hub.identity, 2),
        Issuer::new(&hub.identity, 8),
        Issuer::new(&hub.identity, 8),
    );
    let (relay, holder) = (random_key(), random_key());
    let mut watcher = hub.join(&one, |_| {}).await;
    let last = hub.join(&one, |_| {}).await;
    let ticket = one.ticket(&public(&relay), &holder, |_| {});
    assert_eq!(hub.refuse(&one.grant, &ticket, &relay).await, Close::Busy);

    let other = hub.join(&two, |_| {}).await;
    let ticket_two = two.ticket(&public(&relay), &holder, |_| {});
    assert_eq!(
        hub.refuse(&two.grant, &ticket_two, &relay).await,
        Close::Busy,
        "the hub holds three sessions"
    );
    drop(last);
    assert!(matches!(
        watcher.link.next_frame().await,
        Frame::PeerJoined { .. }
    ));
    assert!(matches!(
        watcher.link.next_frame().await,
        Frame::PeerLeft { .. }
    ));
    let ticket_three = three.ticket(&public(&relay), &holder, |_| {});
    hub.sessions(2).await;
    assert_eq!(
        hub.refuse(&three.grant, &ticket_three, &relay).await,
        Close::Busy,
        "the hub holds two channels"
    );
    // A refusal for lack of room does not consume the ticket.
    let mut link = hub.dial().await;
    link.request(&one.grant, &ticket, &relay).await;
    link.accepted(&ticket).await;
    drop(other);
}

#[tokio::test]
async fn one_channel_cannot_fill_the_ticket_ledger_and_a_full_one_is_busy() {
    let hub = TestHub::start(HubLimits {
        max_tickets: 3,
        ..HubLimits::default()
    })
    .await;
    // Each channel can hold two of the three tickets.
    let (greedy, other) = (Issuer::new(&hub.identity, 8), Issuer::new(&hub.identity, 8));
    let first = hub.join(&greedy, |_| {}).await;
    for _ in 0..3 {
        assert_eq!(
            hub.refuse(&greedy.grant, &first.ticket, &first.relay).await,
            Close::Refused,
            "a repeated ticket does not count again"
        );
    }
    let _second = hub.join(&greedy, |_| {}).await;
    let (relay, holder) = (random_key(), random_key());
    let refused = async |issuer: &Issuer| {
        let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
        hub.refuse(&issuer.grant, &ticket, &relay).await
    };
    assert_eq!(refused(&greedy).await, Close::Busy);
    let _admitted = hub.join(&other, |_| {}).await;
    assert_eq!(refused(&other).await, Close::Busy, "the ledger is full");
}

#[tokio::test]
async fn an_opening_that_stalls_ends_and_frees_its_place() {
    let hub = TestHub::start(HubLimits {
        handshake_timeout: Duration::from_secs(2),
        max_handshakes: 1,
        ..HubLimits::default()
    })
    .await;
    // One connection never starts TLS, one never asks to open.
    let silent = TcpStream::connect(hub.address).await.expect("TCP");
    let mut link = hub.dial().await;
    assert_eq!(link.closed().await, Close::Unavailable);
    drop(silent);
}

#[tokio::test]
async fn one_address_cannot_take_every_place_for_a_handshake() {
    let hub = TestHub::start(HubLimits {
        // Only the end of a connection frees its place here.
        handshake_timeout: super::PATIENCE,
        max_handshakes: 8,
        ..HubLimits::default()
    })
    .await;
    // Two of eight: one never starts TLS, the other never asks to open.
    let silent = TcpStream::connect(hub.address).await.expect("TCP");
    let opening = hub.dial().await;
    let mut third = TcpStream::connect(hub.address).await.expect("TCP");
    assert!(
        matches!(soon(third.read(&mut [0; 1])).await, Ok(0) | Err(_)),
        "closed at once"
    );
    drop(silent);
    soon(async {
        while hub.connect_tls().await.is_err() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    drop(opening);
}

/// One host can admit many members through one relay. They must not take all of its places.
#[tokio::test]
async fn holders_that_never_answer_keep_nobody_out() {
    let hub = TestHub::start(HubLimits {
        // One place for each address, and nothing here waits for this deadline.
        max_handshakes: 4,
        handshake_timeout: super::PATIENCE,
        ..HubLimits::default()
    })
    .await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut silent = Vec::new();
    for _ in 0..3 {
        let (relay, holder) = (random_key(), random_key());
        let ticket = issuer.ticket(&public(&relay), &holder, |_| {});
        let mut link = hub.dial().await;
        link.request(&issuer.grant, &ticket, &relay).await;
        link.accepted(&ticket).await;
        silent.push(link);
    }
    let member = hub.join(&issuer, |_| {}).await;
    assert!(member.peers.is_empty(), "nobody else has shown a key");
}

#[tokio::test]
async fn a_shutdown_ends_every_session_as_unavailable() {
    let hub = TestHub::start(HubLimits::default()).await;
    let issuer = Issuer::new(&hub.identity, 8);
    let mut a = hub.join(&issuer, |_| {}).await;
    let mut b = hub.join(&issuer, |_| {}).await;
    let mut opening = hub.dial().await;
    assert_eq!(a.link.next_frame().await, joined(b.label));
    let handle = hub.hub.clone();
    let stopped = tokio::spawn(hub.stop());
    let last = async |link: &mut Link| {
        loop {
            match link.record().await {
                (Kind::Frame, _) => {}
                (kind, body) => break link.close_code(kind, &body),
            }
        }
    };
    let unavailable = Close::Unavailable;
    assert_eq!(last(&mut a.link).await, unavailable);
    assert_eq!(last(&mut b.link).await, unavailable);
    assert_eq!(last(&mut opening).await, unavailable);
    drop((a, b, opening));
    soon(stopped).await.expect("stopped");
    assert_eq!(handle.status().sessions, 0);
}

#[tokio::test]
async fn an_address_in_use_is_reported() {
    let listener = Hub::listen(SocketAddr::from(([127, 0, 0, 1], 0))).expect("free port");
    let address = listener.local_addr().expect("address");
    assert_eq!(
        Hub::listen(address).expect_err("port in use").kind(),
        std::io::ErrorKind::AddrInUse
    );
}
