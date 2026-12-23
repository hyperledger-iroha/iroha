//! Admission of a call's members to a Kaigi hub behind a `SoraNet` relay.
//!
//! The hub's operator signs a [`KaigiRouteGrantV1`] for one channel and for one issuer key, which
//! the call host makes for this call. [`KaigiRouteIssuer`] holds that key. It gives a one-use
//! ticket to whoever proves a present seat, and it ends the sessions of members who left.
//!
//! 1. A member signs a [`KaigiTicketRequest`] with its media key and sends it to the host over any
//!    channel. The request names the relay and a fresh route key, and no account.
//! 2. The host passes it to [`KaigiRouteIssuer::answer`] and returns the bytes.
//! 3. [`KaigiTicketRequest::finish`] checks that the answer comes from the call's host. The grant
//!    and ticket then open a route, or renew one that is open.
//! 4. After each certified read the host calls [`KaigiRouteIssuer::update`] and passes a new
//!    revocation to the hub over its own route.
//!
//! The module `kaigi::soranet` (feature `kaigi-soranet`) does all this for a
//! [`KaigiLive`](super::live::KaigiLive) call.
//!
//! Tickets only admit bytes to the transport. They are no substitute for membership: media stays
//! closed to a session that cannot prove a seat to the speakers. The host learns which relay a
//! member uses and when it connects. The hub learns neither the call nor the accounts.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1, KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1,
        KAIGI_ROUTE_SESSION_MAX_MS_V1, KaigiRouteError, KaigiRouteGrantV1,
        KaigiRouteRevocationBodyV1, KaigiRouteRevocationV1, KaigiRouteTicketBodyV1,
        KaigiRouteTicketV1, route_public_key,
    },
};
use rand::rand_core::TryRng as _;

use super::*;

/// Tickets start this long before they are issued, for relays whose clock is behind.
const BACKDATE_MS: u64 = 20_000;
/// A ticket must open its route within this time.
const OPEN_MS: u64 = 60_000;
/// Largest difference between a member's clock and the host's.
const CLOCK_TOLERANCE_MS: u64 = 5 * 60 * 1_000;
/// Unexpired tickets one member can get, ended ones included. A session and its renewal take two.
/// Counting by owner matters: a member can change its media key, and with it its seat, at will.
const MAX_TICKETS: usize = 16;
/// Two post-quantum signatures and keys fit next to the credentials.
const MAX_MESSAGE_BYTES: usize = 2 * KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1 + 8 * 1_024;

#[derive(Clone, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::RouteRequestBodyV1")]
struct RequestBody {
    /// Names one seat of one call without naming its owner.
    seat: Digest,
    relay_id: RelayId,
    holder_public_key: [u8; 32],
    renews: Option<Digest32>,
    issued_at_ms: u64,
}

impl RequestBody {
    fn digest(&self) -> Result<Digest> {
        commit(b"route-request", &[&encode(self)?])
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::RouteRequestV1")]
struct Request {
    body: RequestBody,
    seal: Seal,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::RouteAnswerV1")]
struct Answer {
    grant: KaigiRouteGrantV1,
    ticket: KaigiRouteTicketV1,
    seal: Seal,
}

impl Answer {
    fn message(
        request: &Digest,
        grant: &KaigiRouteGrantV1,
        ticket: &KaigiRouteTicketV1,
    ) -> Result<Digest> {
        commit(
            b"route-answer",
            &[request, &encode(grant)?, &encode(ticket)?],
        )
    }
}

fn decode<T>(wire: &[u8]) -> Result<T>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    if wire.len() > MAX_MESSAGE_BYTES {
        return Err(KaigiMediaError::Frame);
    }
    norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
        .map_err(|_| KaigiMediaError::Frame)
}

/// One member's signed request for a ticket.
pub struct KaigiTicketRequest {
    body: RequestBody,
    digest: Digest,
    wire: Vec<u8>,
}

impl KaigiTicketRequest {
    /// Ask for a ticket that opens a route through `relay_id`, or that continues the live session
    /// `renews` on the same relay with the same key.
    ///
    /// `holder_public_key` is a fresh Ed25519 key for this circuit alone. `now_ms` is this
    /// machine's clock, which may be some minutes off.
    ///
    /// # Errors
    /// Rejects an inactive call, and an identity that differs from this member's seat.
    pub fn new(
        view: KaigiMediaView<'_>,
        identity: &KaigiMediaIdentity,
        relay_id: RelayId,
        holder_public_key: [u8; 32],
        renews: Option<Digest32>,
        now_ms: u64,
    ) -> Result<Self> {
        view.local(identity)?;
        let body = RequestBody {
            seat: view.seat_tag(identity.owner())?,
            relay_id,
            holder_public_key,
            renews,
            issued_at_ms: now_ms,
        };
        let digest = body.digest()?;
        let wire = encode(&Request {
            seal: identity.seal(&digest)?,
            body: body.clone(),
        })?;
        Ok(Self { body, digest, wire })
    }

    /// Bytes for the call host.
    #[must_use]
    pub fn wire(&self) -> &[u8] {
        &self.wire
    }

    /// Check the host's answer. The relay and the hub judge the ticket's times.
    ///
    /// # Errors
    /// Rejects an answer that the call's host did not sign for this request, a grant of another
    /// hub, and a ticket for another route or key.
    pub fn finish(
        &self,
        view: KaigiMediaView<'_>,
        hub_public_key: &[u8; 32],
        wire: &[u8],
    ) -> Result<(KaigiRouteGrantV1, KaigiRouteTicketV1)> {
        view.validate()?;
        let answer: Answer = decode(wire)?;
        let (grant, ticket) = (answer.grant, answer.ticket);
        answer.seal.verify(
            &view.place(view.host())?.key,
            &Answer::message(&self.digest, &grant, &ticket)?,
        )?;
        // This machine's clock may be wrong, so the ticket's own start stands in for it.
        let start = ticket.body.valid_after_ms;
        grant.verify(hub_public_key, start)?;
        ticket.verify(&grant, &self.body.relay_id, start)?;
        if ticket.body.holder_public_key != self.body.holder_public_key
            || ticket.body.renews != self.body.renews
        {
            return Err(KaigiRouteError::Binding.into());
        }
        Ok((grant, ticket))
    }
}

/// What the host allows each session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KaigiRouteLimits {
    /// How long a ticket lasts. Members renew in time. A shorter time limits what a lost
    /// revocation can do. At most 14 minutes.
    pub session_ms: u64,
    /// Bytes in both directions together for each ticket.
    pub max_bytes: u64,
}

impl Default for KaigiRouteLimits {
    fn default() -> Self {
        Self {
            session_ms: 5 * 60 * 1_000,
            max_bytes: 1024 * 1024 * 1024,
        }
    }
}

struct Issued {
    owner: AccountId,
    seat: Digest,
    request: Digest,
    ticket: KaigiRouteTicketV1,
}

/// The call host's side of one channel.
///
/// Keep the issuer key for as long as the grant lasts. After a restart, build the issuer again
/// from the key and the grant. Its first revocation ends every session of the former run, and the
/// members ask for new tickets.
pub struct KaigiRouteIssuer {
    grant: KaigiRouteGrantV1,
    key: KeyPair,
    limits: KaigiRouteLimits,
    generation: u64,
    issued: BTreeMap<Digest32, Issued>,
    /// Ended sessions, each until its ticket would have expired, and whose they were.
    ended: BTreeMap<Digest32, (u64, AccountId)>,
    revocation: KaigiRouteRevocationV1,
}

impl KaigiRouteIssuer {
    /// Take up a channel at the time `now_ms`, which must be later than any former run's.
    ///
    /// # Errors
    /// Rejects a key other than the grant's issuer, an invalid or expired grant, and limits
    /// outside the grant or the protocol.
    pub fn new(
        grant: KaigiRouteGrantV1,
        key: KeyPair,
        limits: KaigiRouteLimits,
        now_ms: u64,
    ) -> Result<Self> {
        grant.verify(&grant.body.hub_public_key, now_ms)?;
        if route_public_key(key.private_key())? != grant.body.issuer_public_key {
            return Err(KaigiRouteError::Key.into());
        }
        if !(OPEN_MS..=KAIGI_ROUTE_SESSION_MAX_MS_V1 - 3 * BACKDATE_MS).contains(&limits.session_ms)
        {
            return Err(KaigiRouteError::Window.into());
        }
        if limits.max_bytes == 0 || limits.max_bytes > grant.body.max_session_bytes {
            return Err(KaigiRouteError::Field("max_bytes").into());
        }
        // Generations and sequence numbers follow the clock, so nothing has to be stored.
        let generation = now_ms.max(1);
        let revocation = KaigiRouteRevocationV1::sign(
            KaigiRouteRevocationBodyV1 {
                channel_id: grant.body.channel_id,
                sequence: generation,
                min_generation: generation,
                revoked_sessions: Vec::new(),
                issued_at_ms: now_ms,
            },
            key.private_key(),
        )?;
        Ok(Self {
            grant,
            key,
            limits,
            generation,
            issued: BTreeMap::new(),
            ended: BTreeMap::new(),
            revocation,
        })
    }

    /// The hub's admission of the channel.
    #[must_use]
    pub const fn grant(&self) -> &KaigiRouteGrantV1 {
        &self.grant
    }

    /// The latest revocation. Send it whenever the host's own route opens.
    #[must_use]
    pub const fn revocation(&self) -> &KaigiRouteRevocationV1 {
        &self.revocation
    }

    /// Answer a member's request with a ticket. The same request gets the same ticket again.
    ///
    /// # Errors
    /// [`KaigiMediaError::Membership`] when no present seat made the request. The member may be
    /// ahead of this view, so it can ask again. [`KaigiMediaError::Budget`] when the member holds
    /// too many unexpired tickets. Also rejects forged and old requests, renewals of a session
    /// that is not the member's own, and an identity other than the call host's.
    pub fn answer(
        &mut self,
        view: KaigiMediaView<'_>,
        host: &KaigiMediaIdentity,
        wire: &[u8],
        now_ms: u64,
    ) -> Result<Vec<u8>> {
        view.local(host)?;
        if view.host() != host.owner() {
            return Err(KaigiMediaError::Membership);
        }
        let Request { body, seal } = decode(wire)?;
        let id = KaigiMediaKeyIdV1::new(&seal.key()?);
        let seat = body.seat;
        let owner = view
            .parties()
            .find(|owner| {
                view.place(owner).is_ok_and(|place| place.key == id)
                    && view.seat_tag(owner).is_ok_and(|tag| tag == seat)
            })
            .ok_or(KaigiMediaError::Membership)?;
        let request = body.digest()?;
        seal.verify(&id, &request)?;
        if now_ms.abs_diff(body.issued_at_ms) > CLOCK_TOLERANCE_MS {
            return Err(KaigiRouteError::Expired.into());
        }
        self.forget_expired(now_ms);
        let repeated = self
            .issued
            .values()
            .find(|issued| issued.request == request)
            .map(|issued| issued.ticket.clone());
        let ticket = match repeated {
            Some(ticket) => ticket,
            None => self.issue(owner, request, body, view.roster.expires_at_ms, now_ms)?,
        };
        encode(&Answer {
            seal: host.seal(&Answer::message(&request, &self.grant, &ticket)?)?,
            grant: self.grant.clone(),
            ticket,
        })
    }

    fn issue(
        &mut self,
        owner: &AccountId,
        request: Digest,
        body: RequestBody,
        call_ends_ms: u64,
        now_ms: u64,
    ) -> Result<KaigiRouteTicketV1> {
        let seat = body.seat;
        let issued = self.issued.values().map(|issued| &issued.owner);
        let ended = self.ended.values().map(|(_, owner)| owner);
        if issued.chain(ended).filter(|other| *other == owner).count() >= MAX_TICKETS {
            return Err(KaigiMediaError::Budget);
        }
        if let Some(session) = &body.renews {
            let live = self.issued.get(session).filter(|issued| {
                issued.seat == seat
                    && issued.ticket.body.relay_id == body.relay_id
                    && issued.ticket.body.holder_public_key == body.holder_public_key
            });
            if live.is_none() {
                return Err(KaigiRouteError::Binding.into());
            }
        }
        let grant = &self.grant.body;
        let mut session_id = [0; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut session_id)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let end = now_ms
            .saturating_add(self.limits.session_ms)
            .min(grant.expires_at_ms)
            .min(call_ends_ms);
        let ticket = KaigiRouteTicketV1::sign(
            KaigiRouteTicketBodyV1 {
                channel_id: grant.channel_id,
                relay_id: body.relay_id,
                route_id: self.grant.route_id(&body.relay_id)?,
                session_id,
                renews: body.renews,
                holder_public_key: body.holder_public_key,
                generation: self.generation,
                may_broadcast: true,
                max_bytes: self.limits.max_bytes,
                valid_after_ms: now_ms.saturating_sub(BACKDATE_MS).max(grant.valid_after_ms),
                open_before_ms: now_ms.saturating_add(OPEN_MS).min(end),
                expires_at_ms: end,
            },
            &self.grant,
            self.key.private_key(),
        )?;
        self.issued.insert(
            session_id,
            Issued {
                owner: owner.clone(),
                seat,
                request,
                ticket: ticket.clone(),
            },
        );
        Ok(ticket)
    }

    fn forget_expired(&mut self, now_ms: u64) {
        // Relays judge the end by their own clocks.
        let over = |end: u64| end.saturating_add(BACKDATE_MS) <= now_ms;
        self.issued
            .retain(|_, issued| !over(issued.ticket.body.expires_at_ms));
        self.ended.retain(|_, (end, _)| !over(*end));
    }

    /// End the sessions of members who left or changed their media key. Returns a revocation if
    /// there is one to pass on. A view of a call that is over ends all of them.
    ///
    /// # Errors
    /// Fails only if signing does. Call it again then.
    pub fn update(
        &mut self,
        view: KaigiMediaView<'_>,
        now_ms: u64,
    ) -> Result<Option<&KaigiRouteRevocationV1>> {
        self.forget_expired(now_ms);
        let seats: BTreeSet<_> = if view.validate().is_ok() {
            view.parties()
                .map(|owner| view.seat_tag(owner))
                .collect::<Result<_>>()?
        } else {
            BTreeSet::new()
        };
        let gone: BTreeMap<_, _> = self
            .issued
            .iter()
            .filter(|(_, issued)| !seats.contains(&issued.seat))
            .map(|(session, issued)| {
                let end = issued.ticket.body.expires_at_ms;
                (*session, (end, issued.owner.clone()))
            })
            .collect();
        if gone.is_empty() {
            return Ok(None);
        }
        let mut ended = self.ended.clone();
        ended.extend(gone);
        // Too many to name: end the whole generation. Members who still have a seat get a new
        // ticket when they reconnect.
        if ended.len() > KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1 {
            return self.end_all(now_ms).map(Some);
        }
        self.revoke(self.generation, ended, now_ms).map(Some)
    }

    /// End every session of the channel, the host's own included. Whoever still has a seat can get a
    /// new ticket.
    ///
    /// # Errors
    /// Fails only if signing does.
    pub fn end_all(&mut self, now_ms: u64) -> Result<&KaigiRouteRevocationV1> {
        let next = self.generation.saturating_add(1).max(now_ms);
        self.revoke(next, BTreeMap::new(), now_ms)
    }

    fn revoke(
        &mut self,
        generation: u64,
        ended: BTreeMap<Digest32, (u64, AccountId)>,
        now_ms: u64,
    ) -> Result<&KaigiRouteRevocationV1> {
        let revocation = KaigiRouteRevocationV1::sign(
            KaigiRouteRevocationBodyV1 {
                channel_id: self.grant.body.channel_id,
                sequence: self.revocation.body.sequence.saturating_add(1).max(now_ms),
                min_generation: generation,
                revoked_sessions: ended.keys().copied().collect(),
                issued_at_ms: now_ms,
            },
            self.key.private_key(),
        )?;
        let same = generation == self.generation;
        self.issued
            .retain(|session, _| same && !ended.contains_key(session));
        self.ended = ended;
        self.generation = generation;
        self.revocation = revocation;
        Ok(&self.revocation)
    }
}

#[cfg(test)]
mod tests;
