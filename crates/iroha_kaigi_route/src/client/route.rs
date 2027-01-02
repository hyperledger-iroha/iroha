//! One session at a hub, through one relay.
use super::{
    RouteError, RouteLimits,
    circuit::{Admitted, Circuit, Exit, Reader, Writer},
    relay::RelayTarget,
};
use crate::clock::Clock;
use iroha_crypto::PrivateKey;
use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KAIGI_ROUTE_RECORD_HEADER_BYTES_V1, KaigiCircuitBindingV1, KaigiHubCloseV1,
        KaigiHubFrameV1 as Frame, KaigiRouteClassV1 as Class, KaigiRouteCloseV1 as Close,
        KaigiRouteError, KaigiRouteGrantV1, KaigiRouteOpenV1, KaigiRouteRecordKindV1 as Kind,
        KaigiRouteRevocationV1, KaigiRouteTicketBodyV1, KaigiRouteTicketV1, route_public_key,
    },
};
use std::{fmt, sync::OnceLock, time::Duration};
use tokio::{
    io::AsyncReadExt as _,
    sync::{Mutex, mpsc},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

/// `RouteOpen` tag of a Kaigi stream.
const KAIGI_STREAM: u8 = 0x02;
// One record on its way to the QUIC stack and one behind it. Sending waits beyond that.
const QUEUED_RECORDS: usize = 1;

/// What a route delivers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RouteEvent {
    /// A payload from the session `from`.
    Payload {
        /// How the sender classed it.
        class: Class,
        /// Label of the sender.
        from: u32,
        /// The opaque bytes.
        payload: Vec<u8>,
    },
    /// Another session joined the channel under this label.
    PeerJoined(u32),
    /// A session left the channel. Its label is not used again.
    PeerLeft(u32),
    /// The hub dropped this many media payloads for this session because it read too slowly.
    MediaDropped(u64),
    /// The hub accepted the latest [`KaigiRoute::renew`].
    Renewed,
}

/// The session a ticket and its renewals carry.
struct Lease {
    current: KaigiRouteTicketBodyV1,
    // The relay and hub have ended the session before this.
    over: Instant,
    pending: Option<KaigiRouteTicketBodyV1>,
}

impl Lease {
    /// A ticket that was accepted now. Its end can take `grace` to arrive.
    fn new(ticket: KaigiRouteTicketBodyV1, grace: Duration) -> Self {
        let lease = ticket.expires_at_ms.saturating_sub(ticket.valid_after_ms);
        Self {
            current: ticket,
            over: Instant::now() + Duration::from_millis(lease) + grace,
            pending: None,
        }
    }

    /// The hub applies a renewal before anything sent after it.
    fn may_broadcast(&self) -> bool {
        self.current.may_broadcast
            && self
                .pending
                .as_ref()
                .is_none_or(|pending| pending.may_broadcast)
    }
}

/// Reads whole records. Progress inside a record survives a dropped future.
pub(super) struct Records {
    stream: Reader,
    header: [u8; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1],
    body: Option<(Kind, Vec<u8>)>,
    filled: usize,
}

impl Records {
    pub(super) const fn new(stream: Reader) -> Self {
        Self {
            stream,
            header: [0; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1],
            body: None,
            filled: 0,
        }
    }

    /// The next record. A stream that ends without a close code ends as unavailable.
    pub(super) async fn next(&mut self) -> Result<(Kind, Vec<u8>), RouteError> {
        loop {
            let target = self
                .body
                .as_mut()
                .map_or(&mut self.header[..], |(_, body)| &mut body[..]);
            if self.filled < target.len() {
                let read = self.stream.read(&mut target[self.filled..]).await;
                match read {
                    Ok(read @ 1..) => self.filled += read,
                    Ok(0) | Err(_) => return Err(RouteError::Closed(Close::Unavailable)),
                }
                continue;
            }
            self.filled = 0;
            if let Some(record) = self.body.take() {
                return Ok(record);
            }
            let (kind, length) = Kind::parse_header(self.header)
                .map_err(|_| RouteError::Protocol("a record header is malformed"))?;
            self.body = Some((kind, vec![0; length]));
        }
    }

    /// The next record during the opening, where a close code ends everything.
    async fn expect(&mut self, expected: Kind) -> Result<Vec<u8>, RouteError> {
        match self.next().await? {
            (Kind::Close, body) => Err(closed(&body)),
            (kind, body) if kind == expected => Ok(body),
            _ => Err(RouteError::Protocol("a record is out of order")),
        }
    }

    async fn expect_frame(&mut self) -> Result<Frame, RouteError> {
        frame(&self.expect(Kind::Frame).await?)
    }
}

fn frame(body: &[u8]) -> Result<Frame, RouteError> {
    Frame::decode_wire(body).map_err(|_| RouteError::Protocol("a hub frame is malformed"))
}

fn closed(body: &[u8]) -> RouteError {
    match body {
        [code] => Close::from_u8(*code).map_or(
            RouteError::Protocol("a close code is unknown"),
            RouteError::Closed,
        ),
        _ => RouteError::Protocol("a close code is malformed"),
    }
}

fn record(kind: Kind, body: &[u8]) -> Result<Vec<u8>, KaigiRouteError> {
    let mut bytes = Vec::with_capacity(KAIGI_ROUTE_RECORD_HEADER_BYTES_V1 + body.len());
    bytes.extend_from_slice(&kind.header(body.len())?);
    bytes.extend_from_slice(body);
    Ok(bytes)
}

/// Write queued records in order. After the close code, end the stream and wait until the relay's
/// machine has all of it.
async fn write(mut stream: Writer, mut records: mpsc::Receiver<Vec<u8>>) {
    while let Some(record) = records.recv().await {
        if stream.write_now(&record).await.is_err() {
            return;
        }
        if record[0] == Kind::Close as u8 {
            break;
        }
    }
    let _ = stream.finish().await;
}

/// An authenticated circuit to one relay that carries no session yet.
///
/// Open it before asking the issuer for a ticket. A ticket opens for a minute or two and counts
/// against the member's few until it ends, so none should be spent on a relay that does not answer
/// or on the time that its puzzle takes. The circuit stands until it is dropped, the relay ends it
/// or the network fails.
pub struct RelayCircuit {
    circuit: Circuit,
    relay_id: RelayId,
    limits: RouteLimits,
}

impl fmt::Debug for RelayCircuit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RelayCircuit")
            .field("is_open", &self.is_open())
            .finish_non_exhaustive()
    }
}

impl RelayCircuit {
    /// Earn admission to `relay`, dial it and check its identity. `limits` also hold for the route
    /// that follows.
    ///
    /// # Errors
    /// Returns circuit, network and timeout failures, and [`RouteError::Relay`] for a directory
    /// entry that is not valid now.
    pub async fn open(relay: &RelayTarget, limits: RouteLimits) -> Result<Self, RouteError> {
        relay.check_validity(Clock::System.now_ms())?;
        let admitted = timeout(limits.admission, Admitted::earn(relay))
            .await
            .map_err(|_| RouteError::Timeout("earning admission"))??;
        let circuit = timeout(limits.open, Circuit::open(admitted))
            .await
            .map_err(|_| RouteError::Timeout("opening the circuit"))??;
        Ok(Self {
            circuit,
            relay_id: *relay.relay_id(),
            limits,
        })
    }

    /// Whether the connection still stood a moment ago.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.circuit.is_open()
    }
}

#[derive(Debug, Clone, Copy)]
enum Ending {
    Local(Close),
    Hub(Close),
}

impl From<Ending> for RouteError {
    fn from(ending: Ending) -> Self {
        match ending {
            Ending::Local(code) => Self::Closed(code),
            Ending::Hub(code) => Self::HubClosed(code),
        }
    }
}

/// One live session in a channel.
///
/// Every method takes `&self`, so one task can receive while others send. Dropping the route ends
/// it at once and can lose queued payloads. [`Self::close`] delivers them.
pub struct KaigiRoute {
    circuit: Circuit,
    binding: KaigiCircuitBindingV1,
    hub_public_key: [u8; 32],
    opening: Digest32,
    challenge: Digest32,
    grant: KaigiRouteGrantV1,
    holder: PrivateKey,
    label: u32,
    peers: Vec<u32>,
    lease: parking_lot::Mutex<Lease>,
    records: mpsc::Sender<Vec<u8>>,
    // Taken by `close`.
    writer: parking_lot::Mutex<Option<JoinHandle<()>>>,
    reader: Mutex<Records>,
    ended: OnceLock<Ending>,
    limits: RouteLimits,
}

impl fmt::Debug for KaigiRoute {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KaigiRoute")
            .field("label", &self.label)
            .field("ended", &self.ended.get())
            .finish_non_exhaustive()
    }
}

impl KaigiRoute {
    /// Open a session through `relay` at the hub with `hub_public_key`, with a ticket that is there
    /// already. Otherwise see [`RelayCircuit`].
    ///
    /// `ticket` must be fresh, name this relay and `holder`'s public key, and stand under `grant`.
    /// The route is returned once both the relay and the hub have proved their identities and the
    /// hub has shown this member to the channel. Dropping the future abandons the attempt. The
    /// ticket may be used up then.
    ///
    /// # Errors
    /// Rejects unusable credentials before it sends a packet. Returns [`RouteError::Closed`] with
    /// the relay's or hub's reason for a refusal, [`RouteError::Hub`] when something other than
    /// the granting hub answers, and circuit, network and timeout failures.
    pub async fn connect(
        relay: &RelayTarget,
        hub_public_key: &[u8; 32],
        grant: KaigiRouteGrantV1,
        ticket: KaigiRouteTicketV1,
        holder: PrivateKey,
        limits: RouteLimits,
    ) -> Result<Self, RouteError> {
        check_ticket(hub_public_key, &grant, &ticket, relay.relay_id(), &holder)?;
        let circuit = RelayCircuit::open(relay, limits).await?;
        Self::enter(circuit, hub_public_key, grant, ticket, holder).await
    }

    /// Open a session on a circuit that stands. Otherwise like [`Self::connect`].
    ///
    /// # Errors
    /// Those of [`Self::connect`].
    pub async fn join(
        circuit: RelayCircuit,
        hub_public_key: &[u8; 32],
        grant: KaigiRouteGrantV1,
        ticket: KaigiRouteTicketV1,
        holder: PrivateKey,
    ) -> Result<Self, RouteError> {
        check_ticket(hub_public_key, &grant, &ticket, &circuit.relay_id, &holder)?;
        Self::enter(circuit, hub_public_key, grant, ticket, holder).await
    }

    async fn enter(
        circuit: RelayCircuit,
        hub_public_key: &[u8; 32],
        grant: KaigiRouteGrantV1,
        ticket: KaigiRouteTicketV1,
        holder: PrivateKey,
    ) -> Result<Self, RouteError> {
        let RelayCircuit {
            mut circuit,
            limits,
            ..
        } = circuit;
        let (binding, joined) = timeout(limits.open, async {
            let Exit {
                binding,
                reader,
                writer,
            } = circuit.exit().await?;
            let opening = Opening {
                hub_public_key,
                grant: &grant,
                ticket: &ticket,
                holder: &holder,
                binding: &binding,
            };
            let joined = opening.run(reader, writer).await?;
            Ok::<_, RouteError>((binding, joined))
        })
        .await
        .map_err(|_| RouteError::Timeout("joining the channel"))??;
        let opening = ticket.digest()?;
        let (records, queue) = mpsc::channel(QUEUED_RECORDS);
        let writer = tokio::spawn(write(joined.writer, queue));
        Ok(Self {
            circuit,
            binding,
            hub_public_key: *hub_public_key,
            opening,
            challenge: joined.challenge,
            grant,
            holder,
            label: joined.label,
            peers: joined.peers,
            lease: parking_lot::Mutex::new(Lease::new(ticket.body, limits.close)),
            records,
            writer: parking_lot::Mutex::new(Some(writer)),
            reader: Mutex::new(joined.reader),
            ended: OnceLock::new(),
            limits,
        })
    }

    /// This session's label. Peers see it as the origin of its payloads.
    #[must_use]
    pub const fn label(&self) -> u32 {
        self.label
    }

    /// Labels of the sessions that were in the channel when this one joined. Changes follow as
    /// events.
    #[must_use]
    pub fn peers(&self) -> &[u32] {
        &self.peers
    }

    /// The ticket in force. A renewal ticket names its session ID in `renews`.
    #[must_use]
    pub fn ticket(&self) -> KaigiRouteTicketBodyV1 {
        self.lease.lock().current.clone()
    }

    /// Send one opaque payload to the session `to`, or to every other session.
    ///
    /// Waits while the relay takes data more slowly than the caller produces it. That is the
    /// signal to lower the media rate. The payload is then in order with other calls. It is not
    /// known to have arrived. A payload for a session that has left is lost.
    ///
    /// Cancel-safe: a future that is dropped before it completes has sent nothing, so the caller can
    /// repeat it.
    ///
    /// # Errors
    /// Rejects an empty or oversized payload, and a broadcast that the ticket does not permit.
    /// Returns the close code when the route has ended.
    pub async fn send(
        &self,
        class: Class,
        to: Option<u32>,
        payload: Vec<u8>,
    ) -> Result<(), RouteError> {
        let body = Frame::Send { class, to, payload }.encode_wire()?;
        self.queue(record(Kind::Frame, &body)?, |lease| {
            if to.is_none() && !lease.may_broadcast() {
                return Err(RouteError::NotPermitted);
            }
            Ok(())
        })
        .await
    }

    /// Ask the relay and hub to continue this session under `ticket`.
    ///
    /// The ticket needs the same grant, relay and holder key, a fresh session ID, and `renews`
    /// equal to the session ID of [`Self::ticket`]. The label stays. [`RouteEvent::Renewed`]
    /// confirms it.
    ///
    /// Cancel-safe, like [`Self::send`].
    ///
    /// # Errors
    /// Rejects any other ticket, and a second renewal before the first is confirmed. Returns the
    /// close code when the route has ended.
    pub async fn renew(&self, ticket: KaigiRouteTicketV1) -> Result<(), RouteError> {
        let relay_id = self.ticket().relay_id;
        verify_ticket(&self.hub_public_key, &self.grant, &ticket, &relay_id)?;
        let body = ticket.body.clone();
        let open = KaigiRouteOpenV1::sign(self.grant.clone(), ticket, &self.binding, &self.holder)?;
        self.queue(record(Kind::Open, &open.encode_wire()?)?, |lease| {
            if lease.pending.is_some() || body.renews != Some(lease.current.session_id) {
                return Err(KaigiRouteError::Binding.into());
            }
            lease.pending = Some(body);
            Ok(())
        })
        .await
    }

    /// Pass the issuer's revocation to the hub, which ends the sessions it names.
    ///
    /// Only the issuer's own client has one to pass on. The hub does not confirm it. If the route
    /// ends soon afterwards, send the revocation again on the next route. Repeating it is
    /// harmless.
    ///
    /// Cancel-safe, like [`Self::send`].
    ///
    /// # Errors
    /// Rejects a revocation that this channel's issuer did not sign. Returns the close code when
    /// the route has ended.
    pub async fn revoke(&self, revocation: &KaigiRouteRevocationV1) -> Result<(), RouteError> {
        revocation.verify(&self.grant.body)?;
        self.queue(
            record(Kind::Revocation, &revocation.encode_wire()?)?,
            |_| Ok(()),
        )
        .await
    }

    /// Queue a record once `admit` accepts it. Both happen in one step, so that what one call
    /// changes in the lease holds for every record behind it.
    async fn queue(
        &self,
        record: Vec<u8>,
        admit: impl FnOnce(&mut Lease) -> Result<(), RouteError> + Send,
    ) -> Result<(), RouteError> {
        if let Some(ending) = self.ended.get() {
            return Err((*ending).into());
        }
        let Ok(place) = self.records.reserve().await else {
            let ending = self
                .ended
                .get()
                .copied()
                .unwrap_or(Ending::Local(Close::Unavailable));
            return Err(ending.into());
        };
        let mut lease = self.lease.lock();
        admit(&mut lease)?;
        place.send(record);
        drop(lease);
        Ok(())
    }

    /// Wait for the next event.
    ///
    /// Keep calling this. A member that does not read makes the hub drop media, and ends its
    /// session when control payloads pile up.
    ///
    /// Cancel-safe: a dropped future loses no event.
    ///
    /// # Errors
    /// Returns [`RouteError::HubClosed`] for a verified hub ending and [`RouteError::Closed`] for
    /// all other close codes. Later calls keep the same attribution.
    /// Returns [`RouteError::Timeout`] when the lease is over and the relay did not say so. A
    /// silent relay can therefore hold a member for one lease at most.
    pub async fn recv(&self) -> Result<RouteEvent, RouteError> {
        let mut reader = self.reader.lock().await;
        if let Some(ending) = self.ended.get() {
            return Err((*ending).into());
        }
        let over = self.lease.lock().over;
        let event = match timeout_at(over, reader.next()).await {
            Ok(Ok(record)) => self.event(&record),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(RouteError::Timeout("waiting for the end of the lease")),
        };
        event.map_err(|error| match error {
            RouteError::Closed(code) => (*self.ended.get_or_init(|| Ending::Local(code))).into(),
            RouteError::HubClosed(code) => (*self.ended.get_or_init(|| Ending::Hub(code))).into(),
            error => {
                // Nothing after a protocol error or a silent end can be trusted.
                let _ = self.ended.set(Ending::Local(Close::Unavailable));
                error
            }
        })
    }

    fn event(&self, (kind, body): &(Kind, Vec<u8>)) -> Result<RouteEvent, RouteError> {
        match kind {
            Kind::Frame => match frame(body)? {
                Frame::Deliver {
                    class,
                    from,
                    payload,
                } => Ok(RouteEvent::Payload {
                    class,
                    from,
                    payload,
                }),
                Frame::PeerJoined { label } => Ok(RouteEvent::PeerJoined(label)),
                Frame::PeerLeft { label } => Ok(RouteEvent::PeerLeft(label)),
                Frame::Dropped { count } => Ok(RouteEvent::MediaDropped(count)),
                _ => Err(RouteError::Protocol("a hub frame is out of order")),
            },
            Kind::Accepted => {
                let mut lease = self.lease.lock();
                match lease.pending.take() {
                    Some(pending) if pending.session_id == body[..] => {
                        *lease = Lease::new(pending, self.limits.close);
                        drop(lease);
                        Ok(RouteEvent::Renewed)
                    }
                    _ => Err(RouteError::Protocol("an unknown renewal was accepted")),
                }
            }
            Kind::Close => Err(closed(body)),
            Kind::HubClose => {
                let code = KaigiHubCloseV1::decode_wire(body)
                    .and_then(|proof| {
                        proof.verify(&self.hub_public_key, &self.opening, &self.challenge)
                    })
                    .map_err(|_| RouteError::Protocol("an unauthenticated hub close"))?;
                Err(RouteError::HubClosed(code))
            }
            _ => Err(RouteError::Protocol("a record is out of order")),
        }
    }

    /// Leave the channel in good order.
    ///
    /// The first call waits for queued records and the close code to pass through the relay.
    /// If that call is cancelled or [`RouteLimits::close`] expires, it ends the circuit and
    /// queued records may be lost. Repeated calls return immediately without interrupting the
    /// first. New sends and receives fail once closing begins.
    pub async fn close(&self) {
        // Keep ownership across both waits. The caller may cancel while the queue is full
        // or while the relay still owes an answer, and keep the route alive afterwards.
        struct Closing<'a> {
            circuit: &'a Circuit,
            writer: JoinHandle<()>,
        }
        impl Drop for Closing<'_> {
            fn drop(&mut self) {
                self.writer.abort();
                self.circuit.close();
            }
        }
        let mut closing = {
            let mut slot = self.writer.lock();
            let Some(writer) = slot.take() else {
                return;
            };
            let _ = self.ended.set(Ending::Local(Close::Left));
            Closing {
                circuit: &self.circuit,
                writer,
            }
        };
        let write = async {
            if let Ok(left) = record(Kind::Close, &[Close::Left as u8])
                && self.records.send(left).await.is_ok()
            {
                let _ = (&mut closing.writer).await;
            }
        };
        // The relay reads in order and answers a close code with its own. If the circuit ended
        // before that, the relay could drop what it still holds.
        let answer = async {
            let mut reader = self.reader.lock().await;
            while !matches!(
                reader.next().await,
                Ok((Kind::Close | Kind::HubClose, _)) | Err(_)
            ) {}
        };
        let _ = timeout(self.limits.close, async { tokio::join!(write, answer) }).await;
    }
}

/// Check what only the issuer or the caller can have got wrong about a new session.
fn check_ticket(
    hub_public_key: &[u8; 32],
    grant: &KaigiRouteGrantV1,
    ticket: &KaigiRouteTicketV1,
    relay_id: &RelayId,
    holder: &PrivateKey,
) -> Result<(), KaigiRouteError> {
    if route_public_key(holder)? != ticket.body.holder_public_key {
        return Err(KaigiRouteError::Key);
    }
    verify_ticket(hub_public_key, grant, ticket, relay_id)?;
    if ticket.body.renews.is_some() {
        return Err(KaigiRouteError::Binding);
    }
    Ok(())
}

/// Verify the signatures and bindings at the first instant the ticket holds. The relay and hub
/// judge the present time. This machine's clock may be wrong without harm.
fn verify_ticket(
    hub_public_key: &[u8; 32],
    grant: &KaigiRouteGrantV1,
    ticket: &KaigiRouteTicketV1,
    relay_id: &[u8; 32],
) -> Result<(), KaigiRouteError> {
    let at = ticket.body.valid_after_ms;
    grant.verify(hub_public_key, at)?;
    ticket.verify(grant, relay_id, at)
}

/// The exchange from the open stream to the joined session.
struct Opening<'a> {
    hub_public_key: &'a [u8; 32],
    grant: &'a KaigiRouteGrantV1,
    ticket: &'a KaigiRouteTicketV1,
    holder: &'a PrivateKey,
    binding: &'a KaigiCircuitBindingV1,
}

struct Joined {
    challenge: Digest32,
    reader: Records,
    writer: Writer,
    label: u32,
    peers: Vec<u32>,
}

impl Opening<'_> {
    async fn run(self, reader: Reader, mut writer: Writer) -> Result<Joined, RouteError> {
        let open = KaigiRouteOpenV1::sign(
            self.grant.clone(),
            self.ticket.clone(),
            self.binding,
            self.holder,
        )?;
        let mut first = vec![KAIGI_STREAM, 0];
        first.extend_from_slice(&self.grant.body.channel_id);
        first.extend_from_slice(&record(Kind::Open, &open.encode_wire()?)?);
        let mut reader = Records::new(reader);
        // A relay that refuses the first message may stop reading. Its close code says more than
        // the failed write.
        let _ = writer.write_now(&first).await;
        if reader.expect(Kind::Accepted).await? != self.ticket.body.session_id {
            return Err(RouteError::Protocol("another session was accepted"));
        }
        let hello = reader.expect_frame().await?;
        let answer = hello
            .answer(self.ticket, self.hub_public_key, self.holder)
            .map_err(|_| RouteError::Hub)?;
        let Frame::Hello {
            nonce: challenge, ..
        } = hello
        else {
            return Err(RouteError::Hub);
        };
        let _ = writer
            .write_now(&record(Kind::Frame, &answer.encode_wire()?)?)
            .await;
        let Frame::Joined { label, peers } = reader.expect_frame().await? else {
            return Err(RouteError::Protocol("a hub frame is out of order"));
        };
        Ok(Joined {
            challenge,
            reader,
            writer,
            label,
            peers,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt as _;

    #[tokio::test(flavor = "current_thread")]
    async fn strict_partial_receive_and_cancelled_send_release_workers_and_reuse_the_last_seat() {
        use crate::{
            client::tests::relay::{Behaviour, TestRelay},
            hub::{HubLimits, HubStatus},
            tests::{Issuer, hub::TestHub, random_key, soon},
        };
        use iroha_data_model::soranet::kaigi_route::{
            KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1, KaigiRoutePathV1,
        };
        use std::sync::Arc;
        use tokio::task::yield_now;

        let limits = HubLimits {
            max_sessions: 2,
            ..HubLimits::default()
        };
        let hub = Arc::new(TestHub::start(limits).await);
        let issuer = Issuer::new(&hub.identity, 2);
        let relay = TestRelay::identity().serve(Behaviour::Strict(Arc::clone(&hub)));
        let target = relay.target().with_strict_constant_rate().unwrap();
        let mut listener = hub.join(&issuer, |_| {}).await;
        let baseline = HubStatus {
            channels: 1,
            sessions: 1,
            queued_bytes: 0,
        };
        for (marker, abandon) in [(1, true), (2, true), (3, false)] {
            let holder = random_key();
            let route = KaigiRoute::connect(
                &target,
                hub.identity.public_key(),
                issuer.grant.clone(),
                issuer.ticket(relay.relay.relay_id(), &holder, |_| {}),
                holder,
                RouteLimits::default(),
            )
            .await
            .expect("strict member in the remaining seat");
            let label = route.label();
            assert_eq!(route.binding.path, KaigiRoutePathV1::StrictExit(1));
            assert_eq!(
                listener.link.next_frame().await,
                Frame::PeerJoined { label }
            );
            assert_eq!(hub.hub.status().sessions, 2);
            let writer = route.writer.lock().as_ref().unwrap().abort_handle();
            let datagrams = route.circuit.datagram_worker();

            // A maximum frame cannot fit in the strict duplex pipe. On this runtime
            // no worker refills it during a single poll of the receiver.
            let payload = vec![marker; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1];
            listener
                .payload(Class::Control, Some(label), &payload)
                .await;
            soon(async {
                loop {
                    assert!(route.recv().now_or_never().is_none());
                    {
                        let reader = route
                            .reader
                            .try_lock()
                            .expect("receive released the reader");
                        if let Some((Kind::Frame, body)) = &reader.body
                            && reader.filled > 0
                        {
                            assert!(reader.filled < body.len());
                            break;
                        }
                    }
                    yield_now().await;
                }
            })
            .await;

            // Fill the one-record queue, then cancel the waiting send. Nothing
            // else runs between enqueue, the cancelled poll and an abandoned drop.
            route
                .send(Class::Control, None, vec![marker])
                .await
                .unwrap();
            assert_eq!(route.records.capacity(), 0);
            assert!(
                route
                    .send(Class::Control, None, vec![0xff])
                    .now_or_never()
                    .is_none()
            );
            assert!(!writer.is_finished() && !datagrams.is_finished());
            if !abandon {
                assert_eq!(
                    soon(route.recv()).await.unwrap(),
                    RouteEvent::Payload {
                        class: Class::Control,
                        from: listener.label,
                        payload
                    }
                );
                listener.deliver(Class::Control, label, &[marker]).await;
                soon(route.close()).await;
            }
            drop(route);
            // Neither an abandoned send nor a cancelled one may precede the departure.
            assert_eq!(listener.link.next_frame().await, Frame::PeerLeft { label });
            soon(async {
                while !writer.is_finished()
                    || !datagrams.is_finished()
                    || hub.hub.status() != baseline
                {
                    yield_now().await;
                }
            })
            .await;
        }
        assert_eq!(relay.circuits(), 3);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancelling_the_first_close_ends_the_retained_route_and_repeated_closes_are_harmless() {
        use crate::{
            client::tests::relay::{Behaviour, TestRelay},
            hub::HubLimits,
            tests::{Issuer, hub::TestHub, random_key, soon},
        };
        use std::{pin::pin, sync::Arc};
        use tokio::sync::Notify;

        let hub = Arc::new(TestHub::start(HubLimits::default()).await);
        let issuer = Issuer::new(&hub.identity, 16);
        // Hold the bridge after the join proof. It cannot read or acknowledge a close.
        let relay = TestRelay::identity().serve(Behaviour::BridgeLater(
            Arc::clone(&hub),
            Arc::new(Notify::new()),
        ));
        let mut listener = hub.join(&issuer, |_| {}).await;
        for full in [false, true] {
            let holder = random_key();
            let route = KaigiRoute::connect(
                &relay.target(),
                hub.identity.public_key(),
                issuer.grant.clone(),
                issuer.ticket(relay.relay.relay_id(), &holder, |_| {}),
                holder,
                RouteLimits::default(),
            )
            .await
            .expect("member");
            let label = route.label();
            assert_eq!(
                listener.link.next_frame().await,
                Frame::PeerJoined { label }
            );
            let writer = route.writer.lock().as_ref().unwrap().abort_handle();
            // The spawned writer cannot run between filling its queue and dropping the
            // first close. Exercise both waiting for a slot and waiting after enqueue.
            tokio::task::yield_now().await;
            if full {
                route.send(Class::Control, None, vec![1]).await.unwrap();
            }
            assert_eq!(route.records.capacity(), usize::from(!full));
            {
                let mut first = pin!(route.close());
                assert!(first.as_mut().now_or_never().is_none());
                assert_eq!(route.records.capacity(), 0);
                assert!(route.close().now_or_never().is_some());
                assert!(
                    route.circuit.is_open(),
                    "another close interrupted the first"
                );
            }
            assert!(
                !route.circuit.is_open(),
                "cancelled close left the circuit open"
            );
            assert!(route.close().now_or_never().is_some());
            soon(route.records.closed()).await;
            assert_eq!(listener.link.next_frame().await, Frame::PeerLeft { label });
            assert!(writer.is_finished());
            assert!(matches!(
                route.recv().await,
                Err(RouteError::Closed(Close::Left))
            ));
            assert!(matches!(
                route.send(Class::Control, None, vec![2]).await,
                Err(RouteError::Closed(Close::Left))
            ));
        }
        assert_eq!(relay.circuits(), 2);
    }

    #[tokio::test]
    async fn strict_writer_bounds_a_slow_reader_and_closes_after_accepted_frames() {
        let (app, relay) = tokio::io::duplex(7);
        let exit = Exit::strict([9; 32], app);
        let mut peer = Records::new(Box::new(relay));
        let (tx, queue) = mpsc::channel(QUEUED_RECORDS);
        let mut worker = std::pin::pin!(write(exit.writer, queue));
        let frame = |byte| {
            Frame::Send {
                class: Class::Media,
                to: Some(2),
                payload: vec![byte; 128],
            }
            .encode_wire()
            .unwrap()
        };
        let first = frame(1);
        let second = frame(2);
        tx.try_send(record(Kind::Frame, &first).unwrap()).unwrap();
        assert!(worker.as_mut().now_or_never().is_none());
        assert!(peer.next().now_or_never().is_none());

        // One record is in flight, one waits and a cancelled third send
        // cannot take the next place or delay the orderly close.
        tx.try_send(record(Kind::Frame, &second).unwrap()).unwrap();
        assert!(worker.as_mut().now_or_never().is_none());
        assert_eq!(tx.capacity(), 0);
        assert!(
            tx.send(record(Kind::Frame, &frame(3)).unwrap())
                .now_or_never()
                .is_none()
        );

        let close = [Close::Left as u8];
        let drain = async {
            assert_eq!(peer.next().await.unwrap(), (Kind::Frame, first));
            assert_eq!(peer.next().await.unwrap(), (Kind::Frame, second));
            assert_eq!(peer.next().await.unwrap(), (Kind::Close, close.to_vec()));
            assert!(matches!(
                peer.next().await,
                Err(RouteError::Closed(Close::Unavailable))
            ));
            assert!(peer.body.is_none());
            assert_eq!(peer.filled, 0, "no partial record follows the close");
        };
        let send_close = tx.send(record(Kind::Close, &close).unwrap());
        let ((), (), sent) =
            crate::tests::soon(async { tokio::join!(worker, drain, send_close) }).await;
        sent.unwrap();
        assert!(tx.is_closed());
    }
}
