//! A member's place in a channel across renewals, relays and failures.
use super::{KaigiRoute, RelayCircuit, RelayTarget, RouteError, RouteEvent, RouteLimits};
use crate::clock::Clock;
use iroha_crypto::{Algorithm, KeyPair, PrivateKey};
use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KaigiRouteClassV1 as Class, KaigiRouteCloseV1 as Close, KaigiRouteGrantV1,
        KaigiRouteRevocationV1, KaigiRouteTicketV1, route_public_key,
    },
};
use std::{fmt, io, pin::pin, sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
    time::{Instant, sleep, sleep_until, timeout},
};

/// What a session asks the call host for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicketRequest {
    /// The relay the ticket must name.
    pub relay_id: RelayId,
    /// The member's route key. It changes with every new circuit and stays for a renewal.
    pub holder_public_key: [u8; 32],
    /// The live session to renew, or nothing for a new one.
    pub renews: Option<Digest32>,
}

/// The issuer's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedTicket {
    /// The hub's grant for the channel.
    pub grant: KaigiRouteGrantV1,
    /// A fresh ticket under it.
    pub ticket: KaigiRouteTicketV1,
}

/// Why there is no ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    /// The issuer cannot be reached now. The session asks again.
    #[error("the ticket issuer is unavailable")]
    Unavailable,
    /// This member is no longer admitted, for example because the certified roster has no seat for
    /// it. The session ends. A refusal that someone else could have invented is
    /// [`Self::Unavailable`].
    #[error("the ticket issuer refused this member")]
    Denied,
}

/// Where a session obtains its tickets, usually the call host.
pub trait TicketSource: Send + Sync + 'static {
    /// Obtain a fresh ticket. The session may drop the future.
    fn ticket(
        &self,
        request: TicketRequest,
    ) -> impl Future<Output = Result<IssuedTicket, TicketError>> + Send;
}

/// Delays between attempts, and the bound on waiting for a ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// Longest delay after the first failure. It doubles with each further failure.
    pub first_delay: Duration,
    /// Bound on the delay. A route that lasted longer than this resets it.
    pub longest_delay: Duration,
    /// Longest wait for one answer from the ticket source.
    pub ticket_timeout: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            first_delay: Duration::from_millis(500),
            longest_delay: Duration::from_secs(30),
            ticket_timeout: Duration::from_secs(20),
        }
    }
}

impl Retry {
    /// Delay after `failures` earlier failures. `spread` in `0.0..1.0` keeps the members of a
    /// failed relay from returning at the same moment.
    fn delay(&self, failures: u32, spread: f64) -> Duration {
        let full = 2_u32
            .checked_pow(failures)
            .and_then(|factor| self.first_delay.checked_mul(factor))
            .map_or(self.longest_delay, |delay| delay.min(self.longest_delay));
        full.mul_f64(0.5 + spread.clamp(0.0, 1.0) / 2.0)
    }
}

/// How a session reaches its hub.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Identity of the hub.
    pub hub_public_key: [u8; 32],
    /// Relays in order of preference.
    pub relays: Vec<RelayTarget>,
    /// Limits of each route.
    pub limits: RouteLimits,
    /// Delays between attempts.
    pub retry: Retry,
    /// Events that wait for [`KaigiSession::recv`] before the session stops reading the route.
    pub event_queue: usize,
}

/// What a session reports.
#[derive(Debug)]
#[non_exhaustive]
pub enum SessionEvent {
    /// The member is in the channel, for the first time or again.
    ///
    /// The label differs from any earlier one, and `peers` replaces what was known before. Peers
    /// see the earlier label leave. Media keys do not depend on labels.
    Joined {
        /// The relay in use.
        relay_id: RelayId,
        /// This session's label.
        label: u32,
        /// Labels of the sessions present.
        peers: Vec<u32>,
    },
    /// Something happened on the current route.
    Route(RouteEvent),
    /// The route ended, or an attempt to open one failed. The session tries again whatever the
    /// relay said, also after [`Revoked`](Close::Revoked): an issuer that starts anew revokes the
    /// sessions of members who still have their seats.
    Interrupted {
        /// The relay that was in use or tried.
        relay_id: RelayId,
        /// What happened.
        error: SessionError,
    },
    /// The ticket source denied a ticket, or gave one that is not usable. No event follows.
    Ended(SessionError),
}

/// Why a route is not available.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// The route could not be opened, or it ended.
    #[error(transparent)]
    Route(#[from] RouteError),
    /// There is no ticket for it.
    #[error(transparent)]
    Ticket(#[from] TicketError),
}

impl SessionError {
    const fn recoverable(&self) -> bool {
        match self {
            Self::Route(error) => error.recoverable(),
            Self::Ticket(error) => matches!(error, TicketError::Unavailable),
        }
    }

    /// Whether the relay had no part in the failure. After any other the next one takes its turn,
    /// so that no relay can hold a member with the reasons it gives.
    const fn keeps_relay(&self) -> bool {
        matches!(self, Self::Ticket(_))
    }
}

/// The issuer's latest revocation. It is sent on every new route, because the hub does not confirm
/// it.
#[derive(Default)]
pub(super) struct Kept {
    pub(super) revocation: Option<KaigiRouteRevocationV1>,
    /// No route has taken it yet.
    waiting: bool,
}

pub(super) struct Shared {
    pub(super) route: watch::Sender<Option<Arc<KaigiRoute>>>,
    pub(super) kept: watch::Sender<Kept>,
}

impl Shared {
    fn keep(&self, revocation: &KaigiRouteRevocationV1) {
        self.kept.send_if_modified(|kept| {
            let latest = kept
                .revocation
                .as_ref()
                .is_none_or(|kept| kept.body.sequence <= revocation.body.sequence);
            if latest {
                *kept = Kept {
                    revocation: Some(revocation.clone()),
                    waiting: true,
                };
            }
            latest
        });
    }

    /// Send a kept revocation, and forget one that the channel's issuer did not sign.
    async fn revoke(
        &self,
        route: &KaigiRoute,
        revocation: &KaigiRouteRevocationV1,
    ) -> Result<(), RouteError> {
        let sent = route.revoke(revocation).await;
        self.kept.send_if_modified(|kept| {
            // A later one may have come meanwhile.
            if kept.revocation.as_ref() != Some(revocation) {
                return false;
            }
            match sent {
                Ok(()) => kept.waiting = false,
                Err(RouteError::Credential(_)) => *kept = Kept::default(),
                Err(_) => return false,
            }
            true
        });
        sent
    }

    /// Wait until no revocation waits for its first route.
    async fn passed_on(&self) {
        // The sender lives in `self`, so this waits for the value.
        let _ = self.kept.subscribe().wait_for(|kept| !kept.waiting).await;
    }
}

/// A member's place in one channel.
///
/// Every method takes `&self`, so one task can receive while others send. Dropping the session ends
/// the current route at once. [`Self::close`] leaves in good order.
pub struct KaigiSession {
    pub(super) shared: Arc<Shared>,
    events: Mutex<mpsc::Receiver<SessionEvent>>,
    supervisor: JoinHandle<()>,
    // How long `close` waits for a route that takes the revocation.
    patience: Duration,
}

impl fmt::Debug for KaigiSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KaigiSession")
            .field("route", &*self.shared.route.borrow())
            .finish_non_exhaustive()
    }
}

impl Drop for KaigiSession {
    fn drop(&mut self) {
        self.supervisor.abort();
        self.shared.route.send_replace(None);
    }
}

impl KaigiSession {
    /// Start connecting in the background. The first event is `Joined` or a failure.
    ///
    /// # Errors
    /// Rejects a configuration without a relay or without room for an event.
    ///
    /// # Panics
    /// Panics outside a Tokio runtime.
    pub fn start(config: SessionConfig, tickets: impl TicketSource) -> io::Result<Self> {
        if config.relays.is_empty() || config.event_queue == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let shared = Arc::new(Shared {
            route: watch::Sender::new(None),
            kept: watch::Sender::new(Kept::default()),
        });
        let patience = config.limits.open;
        let (sender, events) = mpsc::channel(config.event_queue);
        let supervisor = Supervisor {
            config,
            tickets,
            shared: Arc::clone(&shared),
            events: sender,
        };
        Ok(Self {
            shared,
            events: Mutex::new(events),
            supervisor: tokio::spawn(async move {
                // The channel closes when nobody listens any more.
                let _ = supervisor.run().await;
            }),
            patience,
        })
    }

    /// Wait for the next event. Returns nothing after [`SessionEvent::Ended`].
    ///
    /// Keep calling this: a session whose events are not taken stops reading its route.
    /// Cancel-safe.
    pub async fn recv(&self) -> Option<SessionEvent> {
        self.events.lock().await.recv().await
    }

    fn route(&self) -> Result<Arc<KaigiRoute>, RouteError> {
        self.shared
            .route
            .borrow()
            .clone()
            .ok_or(RouteError::Closed(Close::Unavailable))
    }

    /// Send on the current route, as [`KaigiRoute::send`] does. Cancel-safe in the same way.
    ///
    /// # Errors
    /// Fails at once while no route is open. Media is not worth keeping until one is. The caller
    /// repeats control payloads after the next `Joined`.
    pub async fn send(
        &self,
        class: Class,
        to: Option<u32>,
        payload: Vec<u8>,
    ) -> Result<(), RouteError> {
        self.route()?.send(class, to, payload).await
    }

    /// Pass on the issuer's latest revocation, now and after every reconnect.
    ///
    /// Cancel-safe: a dropped future has sent nothing, but the session keeps the revocation for its
    /// next route. Repeat the call to send it now.
    ///
    /// # Errors
    /// Rejects one that the channel's issuer did not sign, as [`KaigiRoute::revoke`] does. While
    /// no route is open, this keeps it for the next one and succeeds. [`Self::close`] waits for
    /// that route.
    pub async fn revoke(&self, revocation: KaigiRouteRevocationV1) -> Result<(), RouteError> {
        // A route that opens from here on sends it, whatever happens to the present one.
        self.shared.keep(&revocation);
        let Ok(route) = self.route() else {
            return Ok(());
        };
        match self.shared.revoke(&route, &revocation).await {
            Err(RouteError::Closed(_) | RouteError::HubClosed(_)) => Ok(()),
            result => result,
        }
    }

    /// Leave the channel in good order, as [`KaigiRoute::close`] does.
    ///
    /// A revocation that no route has taken yet goes out first. If no route is open, this waits for
    /// one, but no longer than [`RouteLimits::open`] and only while there are tickets.
    pub async fn close(mut self) {
        let _ = timeout(self.patience, async {
            tokio::select! {
                () = self.shared.passed_on() => {}
                // The supervisor stops while events pile up. They end when it gives up.
                () = async { while self.recv().await.is_some() {} } => {}
            }
        })
        .await;
        self.supervisor.abort();
        // From here on nothing opens another route.
        let _ = (&mut self.supervisor).await;
        let route = self.shared.route.send_replace(None);
        if let Some(route) = route {
            route.close().await;
        }
    }
}

/// The application stopped listening.
struct Unheard;

struct Supervisor<S> {
    config: SessionConfig,
    tickets: S,
    shared: Arc<Shared>,
    events: mpsc::Sender<SessionEvent>,
}

/// When to renew a ticket that was requested at `start`.
///
/// This counts on the monotonic clock, so a wrong wall clock does no harm. The lease can end
/// earlier than this machine expects by as much as the issuer backdated it. The last third of the
/// lease covers that.
fn renewal(start: Instant, ticket: &KaigiRouteTicketV1, spread: f64) -> Instant {
    let body = &ticket.body;
    let lease = Duration::from_millis(body.expires_at_ms.saturating_sub(body.valid_after_ms));
    start + lease.mul_f64(2.0 / 3.0 - spread.clamp(0.0, 1.0) / 10.0)
}

impl<S: TicketSource> Supervisor<S> {
    async fn run(self) -> Result<(), Unheard> {
        let (mut relay, mut failures) = (0, 0_u32);
        // A circuit to `relay` that still waits for a ticket.
        let mut standing = None;
        loop {
            let target = &self.config.relays[relay];
            let error = match self.open(target, &mut standing).await {
                Ok((route, renew_at)) => {
                    let joined = Instant::now();
                    let error = self.serve(target, route, renew_at).await?;
                    if joined.elapsed() > self.config.retry.longest_delay {
                        failures = 0;
                    }
                    error
                }
                Err(error) => error,
            };
            tracing::debug!(%error, "a Kaigi route ended");
            if !error.recoverable() {
                return self.report(SessionEvent::Ended(error)).await;
            }
            if !error.keeps_relay() {
                relay = (relay + 1) % self.config.relays.len();
            }
            let relay_id = *target.relay_id();
            self.report(SessionEvent::Interrupted { relay_id, error })
                .await?;
            let delay = self.config.retry.delay(failures, rand::random());
            failures = failures.saturating_add(1);
            tokio::select! {
                () = sleep(delay) => {}
                () = self.events.closed() => return Err(Unheard),
            }
        }
    }

    async fn report(&self, event: SessionEvent) -> Result<(), Unheard> {
        self.events.send(event).await.map_err(|_| Unheard)
    }

    async fn ticket(&self, request: TicketRequest) -> Result<IssuedTicket, TicketError> {
        timeout(
            self.config.retry.ticket_timeout,
            self.tickets.ticket(request),
        )
        .await
        .unwrap_or(Err(TicketError::Unavailable))
    }

    /// Join the channel through `relay`. The circuit comes first, so that a relay that does not
    /// answer costs none of the few tickets that the issuer gives to one member. While the issuer
    /// is away the circuit stays in `standing` for the next attempt.
    async fn open(
        &self,
        relay: &RelayTarget,
        standing: &mut Option<RelayCircuit>,
    ) -> Result<(Arc<KaigiRoute>, Instant), SessionError> {
        // Whatever fails below, the next attempt can be at another relay.
        let waiting = standing.take().filter(RelayCircuit::is_open);
        relay.check_validity(Clock::System.now_ms())?;
        let circuit = match waiting {
            Some(circuit) => circuit,
            None => RelayCircuit::open(relay, self.config.limits).await?,
        };
        let start = Instant::now();
        let holder = holder_key()?;
        let request = TicketRequest {
            relay_id: *relay.relay_id(),
            holder_public_key: route_public_key(&holder).map_err(RouteError::from)?,
            renews: None,
        };
        let IssuedTicket { grant, ticket } = match self.ticket(request).await {
            Ok(issued) => issued,
            Err(error) => {
                *standing = Some(circuit);
                return Err(error.into());
            }
        };
        let renew_at = renewal(start, &ticket, rand::random());
        let hub = &self.config.hub_public_key;
        let route = KaigiRoute::join(circuit, hub, grant, ticket, holder).await?;
        Ok((Arc::new(route), renew_at))
    }

    /// Report a route's events and keep its lease alive until it ends.
    async fn serve(
        &self,
        relay: &RelayTarget,
        route: Arc<KaigiRoute>,
        renew_at: Instant,
    ) -> Result<SessionError, Unheard> {
        self.shared.route.send_replace(Some(Arc::clone(&route)));
        let ended = self.follow(relay, &route, renew_at).await;
        self.shared.route.send_replace(None);
        ended
    }

    async fn follow(
        &self,
        relay: &RelayTarget,
        route: &KaigiRoute,
        renew_at: Instant,
    ) -> Result<SessionError, Unheard> {
        self.report(SessionEvent::Joined {
            relay_id: *relay.relay_id(),
            label: route.label(),
            peers: route.peers().to_vec(),
        })
        .await?;
        let kept = self.shared.kept.borrow().revocation.clone();
        if let Some(revocation) = kept
            && let Err(error) = self.shared.revoke(route, &revocation).await
        {
            // A failed route reports its close code below.
            tracing::warn!(%error, "a kept Kaigi revocation was not sent");
        }
        let mut renew = pin!(self.renew(route, renew_at));
        let (mut renewing, mut next) = (true, None);
        loop {
            tokio::select! {
                event = route.recv() => match event {
                    Ok(event) => {
                        // A renewal continues the one before it, so the hub must confirm that
                        // first, however late the next one is by then.
                        if event == RouteEvent::Renewed && let Some(at) = next.take() {
                            renew.set(self.renew(route, at));
                            renewing = true;
                        }
                        self.report(SessionEvent::Route(event)).await?;
                    }
                    Err(error) => return Ok(error.into()),
                },
                due = &mut renew, if renewing => (renewing, next) = (false, due),
                () = self.events.closed() => return Err(Unheard),
            }
        }
    }

    /// Ask for one renewal at the time `at`, and return when the next one is due. Returns nothing
    /// when the issuer denies it or the ticket is unusable. The present lease then runs out, and
    /// the next attempt asks for a new session.
    async fn renew(&self, route: &KaigiRoute, mut at: Instant) -> Option<Instant> {
        let mut failures = 0_u32;
        loop {
            sleep_until(at).await;
            let start = Instant::now();
            let present = route.ticket();
            let request = TicketRequest {
                relay_id: present.relay_id,
                holder_public_key: present.holder_public_key,
                renews: Some(present.session_id),
            };
            match self.ticket(request).await {
                Ok(IssuedTicket { ticket, .. }) => {
                    let next = renewal(start, &ticket, rand::random());
                    if let Err(error) = route.renew(ticket).await {
                        tracing::warn!(%error, "a Kaigi ticket could not be renewed");
                        return None;
                    }
                    return Some(next);
                }
                Err(TicketError::Unavailable) => {
                    at = Instant::now() + self.config.retry.delay(failures, rand::random());
                    failures = failures.saturating_add(1);
                }
                Err(TicketError::Denied) => return None,
            }
        }
    }
}

fn holder_key() -> Result<PrivateKey, RouteError> {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .map(|pair| pair.into_parts().1)
        .map_err(|error| RouteError::Io(io::Error::other(error)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Issuer, NOW, hub_identity, public, random_key};
    use iroha_data_model::soranet::kaigi_route::KaigiRouteError;

    #[test]
    fn delays_double_up_to_their_bound_and_spread_over_half_of_it() {
        let retry = Retry {
            first_delay: Duration::from_millis(100),
            longest_delay: Duration::from_millis(1_000),
            ..Retry::default()
        };
        let delays = |spread| [0, 1, 3, 4, 40].map(|failures| retry.delay(failures, spread));
        assert_eq!(
            delays(1.0),
            [100, 200, 800, 1_000, 1_000].map(Duration::from_millis)
        );
        assert_eq!(
            delays(0.0),
            [50, 100, 400, 500, 500].map(Duration::from_millis)
        );
    }

    #[test]
    fn a_renewal_starts_before_the_last_third_of_its_lease() {
        let start = Instant::now();
        let issuer = Issuer::new(&hub_identity(), 1);
        let ticket = issuer.ticket(&public(&random_key()), &random_key(), |body| {
            body.expires_at_ms = NOW + 90_000;
        });
        let after = |spread| renewal(start, &ticket, spread) - start;
        assert!(after(0.0) <= Duration::from_secs(60));
        assert!(after(0.0) > Duration::from_secs(59));
        assert!(after(1.0) >= Duration::from_secs(50));
    }

    #[test]
    fn errors_choose_between_the_same_relay_the_next_one_and_the_end() {
        let closed = |code| SessionError::Route(RouteError::Closed(code));
        let error = SessionError::from(TicketError::Unavailable);
        assert!(error.recoverable() && error.keeps_relay());
        for error in [
            closed(Close::Left),
            closed(Close::Refused),
            closed(Close::Expired),
            closed(Close::Revoked),
            closed(Close::Budget),
            closed(Close::Slow),
            closed(Close::Busy),
            closed(Close::Unavailable),
            RouteError::Hub.into(),
            RouteError::Timeout("waiting").into(),
        ] {
            assert!(error.recoverable() && !error.keeps_relay());
        }
        for error in [
            TicketError::Denied.into(),
            SessionError::Route(KaigiRouteError::Binding.into()),
        ] {
            assert!(!error.recoverable());
        }
    }
}
