//! A call's media over a `SoraNet` relay and a Kaigi hub.
//!
//! [`KaigiRelayChannel`] is the [`KaigiChannel`] for it. It keeps one session at the hub, renews
//! the ticket, changes relays when one fails, and asks the call host for every ticket.
//!
//! The host runs a [`KaigiRouteDesk`]. It answers the requests of members, which arrive over any
//! channel the application has, and it ends the sessions of members who left. Members reach it
//! through their own [`KaigiHostLine`]. Requests and answers are signed, so the line need not be
//! trusted. It can delay and drop them, and it learns nothing about media.
//!
//! What the relay, the hub and the host learn is in `specs/soranet/kaigi_over_soranet.md`.

use std::{
    io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

pub use iroha_kaigi_route::client::{
    AdmissionRequest, IssueAdmission, RelayAdmission, RelayTarget, Retry, RouteError, RouteLimits,
    SessionConfig, SessionError, TicketError,
};
use iroha_kaigi_route::client::{
    IssuedTicket, KaigiSession, RouteEvent, SessionEvent, TicketRequest, TicketSource,
};

use super::{
    certified::{CertifiedRosterError, KaigiMembership},
    live::{KaigiChannel, KaigiChannelEvent},
    room::KaigiOutgoing,
    route::{KaigiRouteIssuer, KaigiTicketRequest},
    *,
};
use iroha_data_model::soranet::kaigi_route::{KaigiRouteClassV1 as Class, KaigiRouteRevocationV1};

/// How a member's ticket requests reach the call host.
pub trait KaigiHostLine: Send + Sync + 'static {
    /// Take `request` to the host's [`KaigiRouteDesk::answer`] and bring the answer back.
    ///
    /// Return nothing if the host cannot be reached or refuses. The channel asks again later,
    /// because a refusal can come too early: the host's roster may be some blocks behind.
    fn ask(&self, request: &[u8]) -> impl Future<Output = Option<Vec<u8>>> + Send;
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| elapsed.as_millis().try_into().ok())
        .unwrap_or(0)
}

/// The host's side of the media channel: it issues tickets to members and revokes them.
pub struct KaigiRouteDesk {
    membership: KaigiMembership,
    identity: KaigiMediaIdentity,
    issuer: Mutex<KaigiRouteIssuer>,
}

impl KaigiRouteDesk {
    /// Serve the members that the host's own certified reader shows.
    #[must_use]
    pub const fn new(
        membership: KaigiMembership,
        identity: KaigiMediaIdentity,
        issuer: KaigiRouteIssuer,
    ) -> Self {
        Self {
            membership,
            identity,
            issuer: Mutex::new(issuer),
        }
    }

    fn issuer(&self) -> MutexGuard<'_, KaigiRouteIssuer> {
        // The issuer changes its records only after everything that can fail.
        self.issuer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer one member's request.
    ///
    /// # Errors
    /// Fails while the host has no certified view, and as [`KaigiRouteIssuer::answer`].
    pub fn answer(&self, request: &[u8]) -> std::result::Result<Vec<u8>, CertifiedRosterError> {
        let answer = self.membership.with(|view| {
            self.issuer()
                .answer(view, &self.identity, request, now_ms())
        })?;
        Ok(answer?)
    }

    /// End every session of the channel, also without a certified view. Pass the revocation on with
    /// [`KaigiRelayChannel::end_call`], which calls this.
    fn end_sessions(&self) -> Result<KaigiRouteRevocationV1> {
        self.issuer().end_all(now_ms()).cloned()
    }

    /// End the sessions of members who left, and return the latest revocation.
    fn revocation(&self) -> KaigiRouteRevocationV1 {
        // Without a view nobody is known to have left. A failed signature is repeated.
        let _ = self
            .membership
            .with(|view| self.issuer().update(view, now_ms()).map(drop));
        self.issuer().revocation().clone()
    }
}

impl KaigiHostLine for Arc<KaigiRouteDesk> {
    async fn ask(&self, request: &[u8]) -> Option<Vec<u8>> {
        self.answer(request).ok()
    }
}

/// Asks the call host for this member's tickets.
struct Tickets<L> {
    membership: KaigiMembership,
    identity: KaigiMediaIdentity,
    hub_public_key: [u8; 32],
    line: L,
}

impl<L: KaigiHostLine> TicketSource for Tickets<L> {
    async fn ticket(
        &self,
        request: TicketRequest,
    ) -> std::result::Result<IssuedTicket, TicketError> {
        let asked = self
            .membership
            .with(|view| {
                KaigiTicketRequest::new(
                    view,
                    &self.identity,
                    request.relay_id,
                    request.holder_public_key,
                    request.renews,
                    now_ms(),
                )
            })
            .map_err(|_| TicketError::Unavailable)?
            // Only this member's own certified view can say that it is out.
            .map_err(|error| match error {
                KaigiMediaError::Inactive
                | KaigiMediaError::Membership
                | KaigiMediaError::MediaKey => TicketError::Denied,
                _ => TicketError::Unavailable,
            })?;
        let answer = self
            .line
            .ask(asked.wire())
            .await
            .ok_or(TicketError::Unavailable)?;
        let (grant, ticket) = self
            .membership
            .with(|view| asked.finish(view, &self.hub_public_key, &answer))
            .ok()
            .and_then(Result::ok)
            .ok_or(TicketError::Unavailable)?;
        Ok(IssuedTicket { grant, ticket })
    }
}

/// One member's place at a Kaigi hub, reached through `SoraNet` relays.
pub struct KaigiRelayChannel {
    session: KaigiSession,
    /// The host's desk, and the sequence of the last revocation it passed on.
    desk: Option<(Arc<KaigiRouteDesk>, Mutex<Option<u64>>)>,
}

impl KaigiRelayChannel {
    /// Connect a member. `membership` is that of the reader which the same member's
    /// [`KaigiLive`](super::live::KaigiLive) uses.
    ///
    /// Wait until the join is certified. A view without this member's seat denies the ticket and
    /// ends the channel for good. While there is no view at all, for example because the node
    /// refuses an evicted member's reads, the channel keeps asking until the application stops it.
    ///
    /// # Errors
    /// Rejects a configuration without a relay or without room for an event.
    ///
    /// # Panics
    /// Panics outside a Tokio runtime.
    pub fn member(
        config: SessionConfig,
        membership: KaigiMembership,
        identity: KaigiMediaIdentity,
        line: impl KaigiHostLine,
    ) -> io::Result<Self> {
        let tickets = Tickets {
            membership,
            identity,
            hub_public_key: config.hub_public_key,
            line,
        };
        Ok(Self {
            session: KaigiSession::start(config, tickets)?,
            desk: None,
        })
    }

    /// Connect the call host, who issues its own tickets. This channel also passes the desk's
    /// revocations to the hub.
    ///
    /// # Errors
    /// As [`Self::member`].
    ///
    /// # Panics
    /// Panics outside a Tokio runtime.
    pub fn host(config: SessionConfig, desk: Arc<KaigiRouteDesk>) -> io::Result<Self> {
        let mut channel = Self::member(
            config,
            desk.membership.clone(),
            desk.identity.clone(),
            Arc::clone(&desk),
        )?;
        channel.desk = Some((desk, Mutex::new(None)));
        Ok(channel)
    }

    /// Close the channel for everybody. The call's host does this once the call is over, with
    /// [`KaigiLive::into_channel`](super::live::KaigiLive::into_channel). Otherwise the members'
    /// sessions last until their tickets run out, although nobody can use them for media.
    ///
    /// This takes effect at once if the host's own session is open or comes back soon. If not, the
    /// sessions end with their tickets, and this returns after the time that opening a route may
    /// take. For any other member this is the same as [`Self::close`].
    pub async fn end_call(self) {
        if let Some((desk, _)) = &self.desk {
            // If this fails, the sessions end with their tickets.
            if let Ok(revocation) = desk.end_sessions() {
                let _ = self.session.revoke(revocation).await;
            }
        }
        self.close().await;
    }

    /// Leave in good order: send what is queued, and tell the hub.
    pub async fn close(self) {
        self.session.close().await;
    }
}

impl KaigiChannel for KaigiRelayChannel {
    type Error = SessionError;

    async fn recv(&self) -> Option<KaigiChannelEvent<SessionError>> {
        loop {
            return Some(match self.session.recv().await? {
                SessionEvent::Joined { label, peers, .. } => {
                    KaigiChannelEvent::Joined { label, peers }
                }
                SessionEvent::Route(RouteEvent::PeerJoined(label)) => {
                    KaigiChannelEvent::PeerJoined(label)
                }
                SessionEvent::Route(RouteEvent::PeerLeft(label)) => {
                    KaigiChannelEvent::PeerLeft(label)
                }
                SessionEvent::Route(RouteEvent::Payload { from, payload, .. }) => {
                    KaigiChannelEvent::Payload { from, payload }
                }
                SessionEvent::Interrupted { error, .. } => KaigiChannelEvent::Interrupted(error),
                SessionEvent::Ended(error) => KaigiChannelEvent::Ended(error),
                // Renewals and counts of dropped media change nothing here.
                _ => continue,
            });
        }
    }

    async fn send(&self, outgoing: &KaigiOutgoing) {
        let class = if outgoing.media {
            Class::Media
        } else {
            Class::Control
        };
        // A closed route loses the payload, and the room starts over on the next one.
        let _ = self
            .session
            .send(class, outgoing.to, outgoing.payload.clone())
            .await;
    }

    async fn roster_read(&self) {
        let Some((desk, passed)) = &self.desk else {
            return;
        };
        let revocation = desk.revocation();
        let sequence = Some(revocation.body.sequence);
        let known = || passed.lock().unwrap_or_else(PoisonError::into_inner);
        if *known() == sequence {
            return;
        }
        // The session repeats it on every new route, so this holds also while none is open.
        if self.session.revoke(revocation).await.is_ok() {
            *known() = sequence;
        }
    }
}

#[cfg(test)]
mod tests;
