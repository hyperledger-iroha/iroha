//! One relay connection, from the TLS handshake to the last close code.
use super::{
    Shared,
    channel::{Channel, Ending, Seat},
    handshakes::Place,
    outbox::{Next, Outbox},
    rate::Bucket,
};
use crate::{
    random,
    record::{self, MAX_MESSAGE_BYTES},
};
use bytes::Bytes;
use futures::{
    SinkExt as _, Stream, StreamExt as _,
    stream::{SplitSink, SplitStream},
};
use iroha_crypto::soranet::replay::ReplayInsertStatus;
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KaigiHubCloseV1, KaigiHubFrameV1 as Frame, KaigiHubOpenV1, KaigiRouteCloseV1 as Close,
        KaigiRouteError, KaigiRouteRecordKindV1 as Kind, KaigiRouteTicketV1,
    },
};
use std::{io, ops::ControlFlow, pin::pin, sync::Arc};
use tokio::{
    net::TcpStream,
    time::{Instant, sleep_until, timeout, timeout_at},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use tokio_tungstenite::{
    WebSocketStream, accept_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<TlsStream<TcpStream>>;

// The relay writes one record at a time, so a larger buffer would mostly hold idle memory.
const READ_BUFFER_BYTES: usize = 16 * 1_024;

fn config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(READ_BUFFER_BYTES)
        .write_buffer_size(0)
        // One record and the control frames the protocol library adds.
        .max_write_buffer_size(2 * MAX_MESSAGE_BYTES)
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES))
}

/// How a connection attempt stopped.
enum Stop {
    /// The relay left, broke the transport or was too slow. There is nobody to answer.
    Gone,
    /// The hub answers with a close code.
    End(Ending),
}

impl From<Close> for Stop {
    fn from(code: Close) -> Self {
        Self::End(code.into())
    }
}

impl From<Ending> for Stop {
    fn from(ending: Ending) -> Self {
        Self::End(ending)
    }
}

/// The close code for a credential the hub does not admit.
fn refusal(error: KaigiRouteError) -> Close {
    match error {
        // A fresh ticket, or the same one a moment later, can still succeed.
        KaigiRouteError::Expired | KaigiRouteError::NotYetValid => Close::Expired,
        KaigiRouteError::Revoked => Close::Revoked,
        _ => Close::Refused,
    }
}

type Received = Result<Message, tokio_tungstenite::tungstenite::Error>;

/// The record in one message, or nothing at the end of the socket. A WebSocket control frame is
/// not a record, so the reader continues.
fn record_in(message: Message) -> ControlFlow<Option<Bytes>> {
    match message {
        Message::Binary(record) => ControlFlow::Break(Some(record)),
        // Pongs are written by the library.
        Message::Ping(_) | Message::Pong(_) => ControlFlow::Continue(()),
        Message::Close(_) => ControlFlow::Break(None),
        // An empty record is malformed, like any text.
        Message::Text(_) | Message::Frame(_) => ControlFlow::Break(Some(Bytes::new())),
    }
}

/// The next record from the relay.
async fn receive(socket: &mut (impl Stream<Item = Received> + Unpin)) -> Option<Bytes> {
    loop {
        if let ControlFlow::Break(record) = record_in(socket.next().await?.ok()?) {
            return record;
        }
    }
}

/// Serve one accepted TCP connection until its session has ended.
pub(super) async fn serve(hub: Arc<Shared>, tls: TlsAcceptor, tcp: TcpStream, place: Place) {
    let mut place = Some(place);
    let deadline = Instant::now() + hub.limits.handshake_timeout;
    let connected = tokio::select! {
        () = hub.stopping() => return,
        connected = timeout_at(deadline, connect(tls, tcp)) => connected,
    };
    let Ok(Ok(mut socket)) = connected else {
        tracing::debug!("a connection to the Kaigi hub did not complete its handshake");
        return;
    };
    let opened = tokio::select! {
        () = hub.stopping() => Err(Close::Unavailable.into()),
        opened = timeout_at(deadline, open(&hub, &mut socket, &mut place)) => {
            opened.unwrap_or_else(|_| Err(Close::Unavailable.into()))
        }
    };
    match opened {
        Ok(session) => session.run(&hub, socket).await,
        Err(Stop::Gone) => {}
        Err(Stop::End(ending)) => {
            tracing::debug!(code = ?ending.code, "the Kaigi hub refused a session");
            let (mut sink, mut stream) = socket.split();
            let last = async {
                for message in ending
                    .revocation
                    .into_iter()
                    .chain([record::close(ending.code)])
                {
                    if sink.send(Message::Binary(message)).await.is_err() {
                        return;
                    }
                }
                let _ = sink.close().await;
            };
            finish(&hub, last, &mut stream).await;
        }
    }
}

async fn connect(tls: TlsAcceptor, tcp: TcpStream) -> io::Result<Socket> {
    tcp.set_nodelay(true)?;
    let stream = tls.accept(tcp).await?;
    accept_async_with_config(stream, Some(config()))
        .await
        .map_err(io::Error::other)
}

/// Write the close code and wait, within a bound, for the relay to close its side.
///
/// Closing a TCP socket that still has unread input resets it, and the relay would lose the code.
async fn finish(hub: &Shared, write: impl Future<Output = ()>, stream: &mut SplitStream<Socket>) {
    let drain = async { while receive(stream).await.is_some() {} };
    let _ = timeout(hub.limits.close_timeout, async {
        tokio::join!(write, drain);
    })
    .await;
}

async fn send(socket: &mut Socket, message: Bytes) -> Result<(), Stop> {
    socket
        .send(Message::Binary(message))
        .await
        .map_err(|_| Stop::Gone)
}

/// Admit the session the relay asks for and challenge its holder.
///
/// The connection gives back its `place` once its ticket is spent.
async fn open(
    hub: &Shared,
    socket: &mut Socket,
    place: &mut Option<Place>,
) -> Result<Session, Stop> {
    let nonce = random::digest().map_err(|_| Close::Unavailable)?;
    send(socket, record::message(Kind::HubNonce, &nonce)).await?;
    let request = receive(socket).await.ok_or(Stop::Gone)?;
    let now_ms = hub.clock.now_ms();
    let KaigiHubOpenV1 { grant, ticket, .. } = verify(hub, &request, &nonce, now_ms)?;
    if ticket.body.renews.is_some() {
        return Err(Close::Refused.into());
    }
    let mut seat = hub.channels.reserve(&grant, &ticket.body, now_ms)?;
    consume(hub, seat.channel(), &ticket, now_ms).await?;
    // From here on the seat and the spent ticket count against the member's own channel. A holder
    // that never answers must not keep the other members of its relay out.
    drop(place.take());
    send(
        socket,
        record::message(Kind::Accepted, &ticket.body.session_id),
    )
    .await?;

    let challenge = random::digest().map_err(|_| Close::Unavailable)?;
    let hello = Frame::hello(&ticket, challenge, hub.identity.key())
        .and_then(|hello| record::frame(&hello))
        .map_err(|_| Close::Unavailable)?;
    send(socket, hello).await?;
    let answer = receive(socket).await.ok_or(Stop::Gone)?;
    match record::parse(&answer) {
        Ok((Kind::Frame, body)) => Frame::decode_wire(body)
            .and_then(|frame| frame.verify_answer(&ticket, hub.identity.public_key(), &challenge))
            .map_err(refusal)?,
        // The member left before it answered.
        Ok((Kind::Close, _)) => return Err(Stop::Gone),
        _ => return Err(Close::Refused.into()),
    }
    let outbox = Arc::new(Outbox::new(
        hub.limits.control_queue,
        hub.limits.media_queue,
        Arc::clone(seat.channel().memory()),
    ));
    let opening = ticket.digest().map_err(refusal)?;
    seat.join(&ticket.body, &outbox)?;
    hub.channels.relieve(seat.channel());
    Ok(Session {
        seat,
        outbox,
        ticket,
        nonce,
        opening,
        challenge,
    })
}

/// Check everything a `HubOpen` proves by itself.
fn verify(
    hub: &Shared,
    message: &[u8],
    nonce: &Digest32,
    now_ms: u64,
) -> Result<KaigiHubOpenV1, Stop> {
    match record::parse(message) {
        Ok((Kind::HubOpen, body)) => {
            let request = KaigiHubOpenV1::decode_wire(body).map_err(refusal)?;
            request
                .verify(hub.identity.public_key(), nonce, now_ms)
                .map_err(refusal)?;
            Ok(request)
        }
        Ok((Kind::Close, _)) => Err(Stop::Gone),
        _ => Err(Close::Refused.into()),
    }
}

/// Record the one use of a ticket. Returns once that is durable.
async fn consume(
    hub: &Shared,
    channel: &Channel,
    ticket: &KaigiRouteTicketV1,
    now_ms: u64,
) -> Result<(), Close> {
    let grant = &channel.grant().body;
    let replay_id = ticket.replay_id(&grant.issuer_public_key);
    let (tickets, expires_at_ms) = (Arc::clone(&hub.tickets), ticket.body.open_before_ms);
    let share = hub.limits.ticket_share(grant.max_sessions);
    channel.claim_ticket(expires_at_ms, share, now_ms)?;
    let consumed = tokio::task::spawn_blocking(move || {
        tickets.lock().insert(replay_id, expires_at_ms, now_ms)
    })
    .await;
    // The ledger keeps a ticket in memory even when it cannot write, so that one still counts.
    let Ok(Ok(status)) = consumed else {
        tracing::error!("the Kaigi hub could not record a consumed ticket");
        return Err(Close::Unavailable);
    };
    let refused = match status {
        ReplayInsertStatus::Accepted => return Ok(()),
        // The ticket still holds, so the clock was ahead since the start. The member is told that
        // the hub is at fault, and the operator why.
        ReplayInsertStatus::Expired if expires_at_ms > now_ms => {
            tracing::warn!("the clock went back, so the Kaigi hub refuses honest tickets");
            Close::Unavailable
        }
        ReplayInsertStatus::Expired => Close::Expired,
        ReplayInsertStatus::Capacity => Close::Busy,
        ReplayInsertStatus::Duplicate | ReplayInsertStatus::TtlExceeded => Close::Refused,
    };
    channel.return_ticket(expires_at_ms);
    Err(refused)
}

/// A session its channel can see.
struct Session {
    seat: Seat,
    outbox: Arc<Outbox>,
    ticket: KaigiRouteTicketV1,
    // The latest nonce the relay received.
    nonce: Digest32,
    // Keep the first ticket and holder challenge bound to the socket across renewals.
    opening: Digest32,
    challenge: Digest32,
}

impl Session {
    async fn run(mut self, hub: &Arc<Shared>, socket: Socket) {
        let (sink, mut stream) = socket.split();
        let outbox = Arc::clone(&self.outbox);
        let mut write = pin!(write(&outbox, hub, self.opening, self.challenge, sink));
        let mut writing = true;
        tokio::select! {
            // The transport failed or stalled, or the last record is out already.
            () = &mut write => {
                writing = false;
                // Nobody takes what still waits, so it goes now.
                outbox.close(Close::Unavailable, None);
            }
            stop = self.read(hub, &mut stream) => match stop {
                Stop::Gone => outbox.close(Close::Left, None),
                Stop::End(ending) => outbox.close(ending.code, ending.revocation),
            },
            () = outbox.closed() => {}
            () = hub.stopping() => outbox.close(Close::Unavailable, None),
        }
        self.seat.leave();
        hub.channels.relieve(self.seat.channel());
        let rest = async {
            if writing {
                write.await;
            }
        };
        finish(hub, rest, &mut stream).await;
    }

    /// Handle what the relay sends until the session must end.
    async fn read(&mut self, hub: &Shared, stream: &mut SplitStream<Socket>) -> Stop {
        let mut bucket = Bucket::new(hub.limits.send_rate, Instant::now());
        // A message waits here until the bucket allows it. Pings pay as well.
        let mut waiting: Option<(Instant, Message)> = None;
        loop {
            let message = tokio::select! {
                biased;
                () = hub.clock.wait_until(self.ticket.body.expires_at_ms) => {
                    return Close::Expired.into();
                }
                message = async {
                    if waiting.is_none() {
                        // A relay that is still there answers the pings.
                        let silence = hub.limits.relay_silence();
                        let message = timeout(silence, stream.next()).await.ok()??.ok()?;
                        let bytes = u32::try_from(message.len()).unwrap_or(u32::MAX);
                        waiting = Some((bucket.take(bytes, Instant::now()), message));
                    }
                    if let Some((ready_at, _)) = &waiting {
                        sleep_until(*ready_at).await;
                    }
                    waiting.take().map(|(_, message)| message)
                } => message,
            };
            let record = match message.map_or(ControlFlow::Break(None), record_in) {
                ControlFlow::Continue(()) => continue,
                ControlFlow::Break(Some(record)) => record,
                ControlFlow::Break(None) => return Stop::Gone,
            };
            let handled = self.handle(hub, &record).await;
            hub.channels.relieve(self.seat.channel());
            if let Err(stop) = handled {
                return stop;
            }
        }
    }

    async fn handle(&mut self, hub: &Shared, message: &[u8]) -> Result<(), Stop> {
        match record::parse(message).map_err(refusal)? {
            (Kind::Frame, body) => match Frame::decode_wire(body).map_err(refusal)? {
                Frame::Send { class, to, payload } => {
                    if to.is_none() && !self.ticket.body.may_broadcast {
                        return Err(Close::Refused.into());
                    }
                    self.seat.deliver(class, to, payload);
                    Ok(())
                }
                _ => Err(Close::Refused.into()),
            },
            (Kind::HubOpen, _) => self.renew(hub, message).await,
            (Kind::Revocation, body) => {
                // A task of its own finishes even if the revocation ends this very session.
                let revoked = tokio::spawn(
                    Arc::clone(self.seat.channel())
                        .revoke(body.to_vec(), Arc::clone(hub.channels.revocations())),
                );
                Ok(revoked
                    .await
                    .unwrap_or_else(|_| Err(Close::Unavailable.into()))?)
            }
            (Kind::Close, _) => Err(Stop::Gone),
            _ => Err(Close::Refused.into()),
        }
    }

    /// Replace the session ID and lease in place. The label stays.
    async fn renew(&mut self, hub: &Shared, message: &[u8]) -> Result<(), Stop> {
        let now_ms = hub.clock.now_ms();
        let KaigiHubOpenV1 { grant, ticket, .. } = verify(hub, message, &self.nonce, now_ms)?;
        let (new, live) = (&ticket.body, &self.ticket.body);
        // The hub challenged this holder once. A relay could hand the session to another key.
        if new.renews != Some(live.session_id)
            || new.holder_public_key != live.holder_public_key
            || new.relay_id != live.relay_id
            || grant.body != self.seat.channel().grant().body
        {
            return Err(Close::Refused.into());
        }
        consume(hub, self.seat.channel(), &ticket, now_ms).await?;
        let nonce = random::digest().map_err(|_| Close::Unavailable)?;
        self.seat.renew(&ticket.body)?;
        let accepted = record::message(Kind::Accepted, &ticket.body.session_id);
        for message in [record::message(Kind::HubNonce, &nonce), accepted] {
            self.outbox
                .control(self.seat.channel().memory().hold(message));
        }
        self.nonce = nonce;
        self.ticket = ticket;
        Ok(())
    }
}

/// Write what the outbox holds, up to and including the close code. Ends early when the socket
/// fails, or when it takes longer than the stall limit for one record.
///
/// A ping goes out at a steady rate, also between records. It tells the relay that the hub is
/// there, and its answer tells the hub the same of the relay.
async fn write(
    outbox: &Outbox,
    hub: &Shared,
    opening: Digest32,
    challenge: Digest32,
    mut sink: SplitSink<Socket, Message>,
) {
    let limits = &hub.limits;
    let interval = limits.ping_interval();
    let mut ping_at = Instant::now() + interval;
    loop {
        let next = if Instant::now() < ping_at {
            timeout_at(ping_at, outbox.next()).await.ok()
        } else {
            None
        };
        let (message, last) = match next {
            None => {
                ping_at = Instant::now() + interval;
                (Message::Ping(Bytes::new()), false)
            }
            Some(Next::Record(message)) => (Message::Binary(message), false),
            Some(Next::Dropped(count)) => match record::frame(&Frame::Dropped { count }) {
                Ok(message) => (Message::Binary(message), false),
                Err(_) => return,
            },
            Some(Next::Close(code)) => {
                let Ok(proof) =
                    KaigiHubCloseV1::sign(&opening, challenge, code, hub.identity.key())
                        .and_then(|proof| proof.encode_wire())
                else {
                    // A failed signer cannot issue an authenticated reason.
                    return;
                };
                (
                    Message::Binary(record::message(Kind::HubClose, &proof)),
                    true,
                )
            }
        };
        let sent = timeout(limits.stall_timeout, sink.send(message)).await;
        if !matches!(sent, Ok(Ok(()))) {
            return;
        }
        if last {
            let _ = sink.close().await;
            return;
        }
    }
}
