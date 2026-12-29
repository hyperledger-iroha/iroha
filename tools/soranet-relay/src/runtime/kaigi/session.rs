//! One live route: records between a member's exit stream and its hub.
//!
//! A single task moves both directions. It reads the next record of a direction only after the
//! previous one was written, so a stalled reader stops its sender and nothing queues here.
use super::{
    End, KaigiCircuit, KaigiRoutes, Route,
    hub::HubSocket,
    record::{MemberReader, MemberWriter, Record},
    within,
};
use bytes::Bytes;
use futures_util::{
    SinkExt as _, StreamExt as _,
    stream::{SplitSink, SplitStream},
};
use iroha_crypto::soranet::constant_rate::{
    CONSTANT_RATE_CELL_BYTES, CONSTANT_RATE_MAX_PAYLOAD_BYTES,
};
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KAIGI_ROUTE_RECORD_HEADER_BYTES_V1, KaigiHubCloseV1, KaigiHubOpenV1,
        KaigiRouteCloseV1 as Close, KaigiRouteOpenV1, KaigiRoutePathV1,
        KaigiRouteRecordKindV1 as Kind, KaigiRouteRevocationV1,
    },
};
use std::{future::Future, io, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, sleep_until, timeout_at},
};
use tokio_tungstenite::tungstenite::{Error as SocketError, Message};

/// Time to finish the last records and tell both sides why the route ends.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Longest time without any message from the hub. It pings every 15 s, so a longer silence means
/// that its machine or the network is gone. Nothing else would tell a member that only listens.
const HUB_SILENCE: Duration = Duration::from_secs(45);

/// The issuer pays for the admitted record. Core reserves whole cell payloads including the
/// route header. Transport cover, repairs and any extra fragmentation use the circuit's own fixed
/// schedule and never expand the ticket or create another slot.
fn ticket_debit(path: KaigiRoutePathV1, bytes: usize) -> Option<u64> {
    let debit = match path {
        KaigiRoutePathV1::Stream(_) => bytes,
        KaigiRoutePathV1::StrictExit(_) => bytes
            .checked_add(KAIGI_ROUTE_RECORD_HEADER_BYTES_V1)?
            .div_ceil(CONSTANT_RATE_MAX_PAYLOAD_BYTES)
            .checked_mul(CONSTANT_RATE_CELL_BYTES)?,
    };
    u64::try_from(debit).ok()
}

#[test]
fn strict_kaigi_reserves_whole_cells_per_record_and_fails_closed_on_overflow() {
    let stream = KaigiRoutePathV1::Stream(4);
    let strict = KaigiRoutePathV1::StrictExit(4);
    let one = CONSTANT_RATE_MAX_PAYLOAD_BYTES - KAIGI_ROUTE_RECORD_HEADER_BYTES_V1;
    assert_eq!(ticket_debit(stream, 1024), Some(1024));
    assert_eq!(ticket_debit(strict, one), Some(1024));
    assert_eq!(ticket_debit(strict, one + 1), Some(2048));
    assert_eq!(ticket_debit(strict, 1024), Some(2048));
    assert_eq!(ticket_debit(strict, usize::MAX), None);
    assert_eq!(ticket_debit(strict, usize::MAX / 100 * 99), None);
}

type Consumption = Pin<Box<dyn Future<Output = Result<KaigiRouteOpenV1, End>> + Send>>;

/// A credential whose ticket is consumed and that the hub has not accepted yet.
struct Pending {
    open: KaigiRouteOpenV1,
    presented: bool,
}

pub(super) struct Session<'a, W, R> {
    circuit: &'a KaigiCircuit,
    route: Route,
    reader: MemberReader<'a, R>,
    writer: MemberWriter<'a, W>,
    to_hub: SplitSink<HubSocket, Message>,
    /// A message to the hub is not written yet.
    hub_busy: bool,
    from_hub: SplitStream<HubSocket>,
    /// The hub's latest challenge.
    nonce: Option<Digest32>,
    /// A renewal whose ticket is being consumed.
    renewal: Option<Consumption>,
    pending: Option<Pending>,
    live: Option<KaigiRouteOpenV1>,
    /// End of the lease, or of the hub's time to accept the opening.
    ends: Instant,
    progressed: Instant,
    /// The hub's last message, or the last time this relay came back to reading from it.
    heard: Instant,
    remaining: u64,
    /// A hub-signed terminal record, forwarded unchanged to the holder for independent verification.
    hub_close: Option<Bytes>,
}
impl<'a, W, R> Session<'a, W, R>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    pub(super) fn new(
        circuit: &'a KaigiCircuit,
        route: Route,
        reader: MemberReader<'a, R>,
        writer: MemberWriter<'a, W>,
        hub: HubSocket,
    ) -> Self {
        let (to_hub, from_hub) = hub.split();
        let now = Instant::now();
        Self {
            circuit,
            reader,
            writer,
            to_hub,
            hub_busy: false,
            from_hub,
            nonce: None,
            renewal: None,
            pending: Some(Pending {
                open: route.open.clone(),
                presented: false,
            }),
            live: None,
            ends: now + circuit.routes.handshake_timeout,
            progressed: now,
            heard: now,
            remaining: 0,
            hub_close: None,
            route,
        }
    }

    /// Forward until the route ends, then close both sides. The result tells whether the member
    /// has the reason. `ended` has it before the closing starts, so a relay that stops meanwhile
    /// still accounts for the route correctly.
    pub(super) async fn run(mut self, ended: &mut Option<End>) -> bool {
        let end = match self.check_revoked() {
            Ok(()) => loop {
                if let Err(end) = self.step().await {
                    break end;
                }
            },
            Err(end) => end,
        };
        *ended = Some(end);
        self.close(end.code).await
    }

    fn routes(&self) -> &Arc<KaigiRoutes> {
        &self.circuit.routes
    }

    async fn step(&mut self) -> Result<(), End> {
        // These two come first in every step, however busy the other branches are.
        if self.route.revocations.has_changed().unwrap_or(false) {
            self.check_revoked()?;
        }
        let deadline = self.ends.min(self.progressed + self.routes().idle_timeout);
        if Instant::now() >= deadline {
            return Err(self.overdue());
        }
        self.present()?;
        let listening = !self.writer.busy();
        tokio::select! {
            _ = self.route.revocations.changed() => self.check_revoked(),
            () = sleep_until(deadline) => Err(self.overdue()),
            flushed = self.to_hub.flush(), if self.hub_busy => {
                flushed.map_err(|_| End::HUB_LOST)?;
                self.hub_busy = false;
                self.progressed = Instant::now();
                Ok(())
            }
            written = self.writer.drain(), if self.writer.busy() => {
                written.map_err(|_| End::MEMBER_LOST)?;
                self.progressed = Instant::now();
                self.heard = self.progressed;
                Ok(())
            }
            consumed = consumption(&mut self.renewal), if self.renewal.is_some() => {
                self.renewal = None;
                self.pending = Some(Pending { open: consumed?, presented: false });
                self.check_revoked()
            }
            record = self.reader.next(), if !self.hub_busy => self.on_member(record).await,
            // A message that is there already counts, however late this task comes to it.
            message = timeout_at(self.heard + HUB_SILENCE, self.from_hub.next()), if listening => {
                match message {
                    Ok(message) => self.on_hub(message).await,
                    Err(_) => Err(End::new(Close::Unavailable, "hub_silent")),
                }
            }
        }
    }

    /// Why nothing more can be waited for.
    fn overdue(&self) -> End {
        if self.live.is_none() {
            End::new(Close::Unavailable, "hub_admission_timeout")
        } else if Instant::now() >= self.ends {
            End::new(Close::Expired, "lease_expired")
        } else if self.hub_busy {
            End::new(Close::Unavailable, "hub_stalled")
        } else if self.writer.busy() {
            End::new(Close::Slow, "member_stalled")
        } else {
            End::new(Close::Expired, "idle")
        }
    }

    fn check_revoked(&mut self) -> Result<(), End> {
        let revocations = self.route.revocations.borrow_and_update();
        for open in self
            .live
            .iter()
            .chain(self.pending.iter().map(|pending| &pending.open))
        {
            revocations.check(&open.grant.body, &open.ticket.body)?;
        }
        Ok(())
    }

    /// Answer the hub's challenge for a consumed ticket.
    fn present(&mut self) -> Result<(), End> {
        let (Some(pending), Some(nonce), false) = (&mut self.pending, &self.nonce, self.hub_busy)
        else {
            return Ok(());
        };
        if pending.presented {
            return Ok(());
        }
        pending.presented = true;
        let request = KaigiHubOpenV1::sign(
            pending.open.grant.clone(),
            pending.open.ticket.clone(),
            nonce,
            self.circuit.routes.identity.private_key(),
        )
        .and_then(|request| request.encode_wire())
        .map_err(|_| End::new(Close::Unavailable, "relay_identity"))?;
        self.send_hub(Record::new(Kind::HubOpen, &request))
    }

    fn send_hub(&mut self, record: Record) -> Result<(), End> {
        self.hub_busy = true;
        self.to_hub
            .start_send_unpin(Message::Binary(Bytes::from(record.message)))
            .map_err(|_| End::HUB_LOST)
    }

    fn send_member(&mut self, kind: Kind, body: &[u8]) -> Result<(), End> {
        self.writer.queue(kind, body).map_err(|_| End::HUB_PROTOCOL)
    }

    /// Charge one record that passes through, in either direction.
    fn charge(&mut self, body: &[u8]) -> Result<u64, End> {
        self.remaining = ticket_debit(self.route.binding.path, body.len())
            .and_then(|debit| self.remaining.checked_sub(debit))
            .ok_or(End::new(Close::Budget, "byte_budget"))?;
        // Traffic counters describe the padded body, not the ticket's cell reservation.
        Ok(body.len() as u64)
    }

    async fn on_member(&mut self, record: io::Result<Option<Record>>) -> Result<(), End> {
        let Some(record) = record.map_err(End::member)? else {
            return Err(End::MEMBER_LEFT);
        };
        self.progressed = Instant::now();
        if record.kind == Kind::Close {
            return Err(
                Close::from_u8(record.body()[0]).map_or(End::PROTOCOL, |_| End::MEMBER_LEFT)
            );
        }
        let Some(live) = &self.live else {
            return Err(End::PROTOCOL);
        };
        match record.kind {
            Kind::Frame => {
                let bytes = self.charge(record.body())?;
                self.circuit.routes.metrics.kaigi().record_to_hub(bytes);
                self.send_hub(record)
            }
            Kind::Open => {
                if self.renewal.is_some() || self.pending.is_some() {
                    return Err(End::PROTOCOL);
                }
                let open = self
                    .circuit
                    .verify(record.body(), &self.route.binding, Some(live))?;
                self.renewal = Some(Box::pin(Arc::clone(self.routes()).consume(open)));
                Ok(())
            }
            Kind::Revocation => {
                let revocation = KaigiRouteRevocationV1::decode_wire(record.body())?;
                revocation.verify(&live.grant.body)?;
                // It takes effect even when it spends the last of the budget, and the hub gets it
                // whatever becomes of this relay's own copy.
                let charged = self.charge(record.body());
                self.send_hub(record)?;
                self.retain(&revocation).await?;
                self.circuit.routes.metrics.kaigi().record_to_hub(charged?);
                Ok(())
            }
            Kind::Close | Kind::Accepted | Kind::HubNonce | Kind::HubOpen | Kind::HubClose => {
                Err(End::PROTOCOL)
            }
        }
    }

    async fn on_hub(&mut self, message: Option<Result<Message, SocketError>>) -> Result<(), End> {
        let message = match message {
            Some(Ok(Message::Binary(message))) => message,
            // The socket answers a ping by itself.
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                self.heard = Instant::now();
                return Ok(());
            }
            Some(Ok(Message::Text(_) | Message::Frame(_))) => return Err(End::HUB_PROTOCOL),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(End::HUB_LOST),
        };
        let (&kind, body) = message.split_first().ok_or(End::HUB_PROTOCOL)?;
        let kind = Kind::from_u8(kind).ok_or(End::HUB_PROTOCOL)?;
        if body.is_empty() || body.len() > kind.max_body_bytes() {
            return Err(End::HUB_PROTOCOL);
        }
        self.progressed = Instant::now();
        self.heard = self.progressed;
        match kind {
            Kind::Frame if self.live.is_some() => {
                let bytes = self.charge(body)?;
                self.circuit.routes.metrics.kaigi().record_to_member(bytes);
                self.send_member(kind, body)
            }
            Kind::HubNonce => {
                self.nonce = Some(body.try_into().map_err(|_| End::HUB_PROTOCOL)?);
                Ok(())
            }
            Kind::Accepted => self.accept(body),
            Kind::Revocation => {
                let revocation =
                    KaigiRouteRevocationV1::decode_wire(body).map_err(|_| End::HUB_PROTOCOL)?;
                revocation
                    .verify(&self.route.open.grant.body)
                    .map_err(|_| End::HUB_PROTOCOL)?;
                self.retain(&revocation).await
            }
            Kind::Close => Err(End::new(
                Close::from_u8(body[0]).ok_or(End::HUB_PROTOCOL)?,
                "unsigned_close",
            )),
            Kind::HubClose if self.live.is_some() => {
                let proof = KaigiHubCloseV1::decode_wire(body).map_err(|_| End::HUB_PROTOCOL)?;
                let opening = self
                    .route
                    .open
                    .ticket
                    .digest()
                    .map_err(|_| End::HUB_PROTOCOL)?;
                // Check the signature and one-use ticket here. Only the holder additionally
                // binds the challenge to the hello it answered. A relay never parses that frame.
                let code = proof
                    .verify(
                        &self.route.open.grant.body.hub_public_key,
                        &opening,
                        &proof.challenge,
                    )
                    .map_err(|_| End::HUB_PROTOCOL)?;
                self.hub_close = Some(message.slice(1..));
                Err(End::new(code, "hub_closed"))
            }
            Kind::Frame | Kind::Open | Kind::HubOpen | Kind::HubClose => Err(End::HUB_PROTOCOL),
        }
    }

    /// The hub admitted the opening or the renewal it was asked for.
    fn accept(&mut self, session_id: &[u8]) -> Result<(), End> {
        let Some(Pending {
            open,
            presented: true,
        }) = self.pending.take()
        else {
            return Err(End::HUB_PROTOCOL);
        };
        let ticket = &open.ticket.body;
        if ticket.session_id != session_id {
            return Err(End::HUB_PROTOCOL);
        }
        let lease = ticket.expires_at_ms.saturating_sub(super::now_ms());
        self.ends = Instant::now() + Duration::from_millis(lease);
        self.remaining = ticket.max_bytes;
        if self.live.replace(open).is_some() {
            self.circuit.routes.metrics.kaigi().record_renewed();
        }
        self.send_member(Kind::Accepted, session_id)
    }

    /// Keep a verified revocation and end every session it names. When this relay cannot keep
    /// it, the session that carried it ends, so that its sender does not rely on this relay.
    async fn retain(&mut self, revocation: &KaigiRouteRevocationV1) -> Result<(), End> {
        let routes = &self.circuit.routes;
        let grant = &self.route.open.grant.body;
        if !routes.revocations.apply(grant, revocation, super::now_ms()) {
            if let Some(live) = &self.live {
                revocation.admit(&live.ticket.body)?;
            }
            return Err(End::new(Close::Busy, "revocation_capacity"));
        }
        let saved = within(routes.handshake_timeout, End::STORE, async {
            let saved = routes.revocations.ensure_durable().await;
            saved.map_err(End::store)
        })
        .await;
        self.check_revoked()?;
        saved
    }

    /// Tell both sides why the route ends, after the record each is still owed.
    async fn close(self, code: Close) -> bool {
        let Self {
            writer,
            mut to_hub,
            mut from_hub,
            hub_close,
            ..
        } = self;
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        let hub = async {
            let record = Record::new(Kind::Close, &[code as u8]);
            let message = Message::Binary(Bytes::from(record.message));
            if to_hub.send(message).await.is_ok() && to_hub.close().await.is_ok() {
                // Dropping a socket with unread input can destroy output on its way out.
                while let Some(Ok(_)) = from_hub.next().await {}
            }
        };
        let member = async {
            match hub_close {
                Some(proof) => writer.finish(Kind::HubClose, &proof).await,
                None => writer.close(code).await,
            }
        };
        let (told, _) = tokio::join!(timeout_at(deadline, member), timeout_at(deadline, hub));
        matches!(told, Ok(Ok(())))
    }
}
async fn consumption(renewal: &mut Option<Consumption>) -> Result<KaigiRouteOpenV1, End> {
    match renewal {
        Some(consumption) => consumption.await,
        None => std::future::pending().await,
    }
}
