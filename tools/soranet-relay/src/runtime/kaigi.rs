//! The authenticated Kaigi exit route.
//!
//! A member's exit stream starts with the fixed `RouteOpen` frame and one [`KaigiRouteOpenV1`]
//! record. The relay checks, in this order:
//!
//! 1. the hub that signed the grant is configured here;
//! 2. the grant, the ticket and the holder's proof verify for this relay, this circuit's
//!    handshake transcript and this stream or strict lane, now;
//! 3. the issuer has not revoked the session;
//! 4. there is room for one more route, and its channel has less than half of all places;
//! 5. the ticket was never used here and its channel's share of the ledger has room. The use is on
//!    disk before the next step;
//! 6. the compliance log, if there is one, has a durable record of the route.
//!
//! Only then does it dial, and only the URL configured for that hub. Everything the member
//! sends afterwards is opaque to the relay (`session`).
mod hub;
mod record;
mod replays;
mod revocations;
mod session;

use super::{ExitStreamError, ExitStreamResources, absolute_replay_state_path, unix_time_ms};
use crate::{
    compliance::ComplianceLogger,
    config::{ConfigError, KaigiStreamRoutingConfig, RelayMode},
    exit::KaigiStreamState,
    metrics::Metrics,
};
use hub::Hub;
use iroha_crypto::{KeyPair, soranet::certificate::RelayCertificateV2};
use iroha_data_model::soranet::{
    Digest32, RelayId,
    kaigi_route::{
        KaigiCircuitBindingV1, KaigiRouteCloseV1 as Close, KaigiRouteError, KaigiRouteOpenV1,
        KaigiRoutePathV1,
    },
};
use record::{MemberReader, MemberWriter};
use replays::Replays;
use revocations::{Channel, Live, Revocations};
use session::Session;
use std::{
    collections::HashMap,
    future::Future,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex as SyncMutex, PoisonError},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Mutex, OwnedSemaphorePermit, Semaphore, watch},
    time::{Instant, timeout},
};
use tracing::{debug, info, warn};

pub(super) const KAIGI_STREAM: &str = "kaigi-stream";

fn now_ms() -> u64 {
    unix_time_ms(SystemTime::now())
}

/// Why a route ended: the code the member gets and a stable label for the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct End {
    code: Close,
    reason: &'static str,
}
impl End {
    const MEMBER_LEFT: Self = Self::new(Close::Left, "member_left");
    const MEMBER_LOST: Self = Self::new(Close::Left, "member_lost");
    /// The member broke the record protocol.
    const PROTOCOL: Self = Self::new(Close::Refused, "member_protocol");
    const HUB_LOST: Self = Self::new(Close::Unavailable, "hub_lost");
    const HUB_PROTOCOL: Self = Self::new(Close::Unavailable, "hub_protocol");
    const BUSY: Self = Self::new(Close::Busy, "route_capacity");
    /// A security store this relay cannot write. Nothing opens until it can.
    const STORE: Self = Self::new(Close::Unavailable, "store_unavailable");
    /// The compliance log has no durable record of the route.
    const UNRECORDED: Self = Self::new(Close::Unavailable, "compliance_unavailable");
    /// The credential holds, but a store has seen a later time and refuses it.
    const CLOCK_WENT_BACK: Self = Self::new(Close::Unavailable, "clock_went_back");

    const fn new(code: Close, reason: &'static str) -> Self {
        Self { code, reason }
    }
    /// A failed read of the member's stream.
    fn member(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::InvalidData => Self::PROTOCOL,
            _ => Self::MEMBER_LOST,
        }
    }
    fn store(error: impl std::fmt::Display) -> Self {
        warn!(%error, "Kaigi route security state is not durable");
        Self::STORE
    }
}
impl From<KaigiRouteError> for End {
    fn from(error: KaigiRouteError) -> Self {
        let (code, reason) = match error {
            KaigiRouteError::Encoding => (Close::Refused, "credential_encoding"),
            KaigiRouteError::Key => (Close::Refused, "credential_key"),
            KaigiRouteError::Signature => (Close::Refused, "credential_signature"),
            KaigiRouteError::Field(_) => (Close::Refused, "credential_field"),
            KaigiRouteError::Window => (Close::Refused, "credential_window"),
            KaigiRouteError::Binding => (Close::Refused, "credential_binding"),
            // A fresh ticket from a clock that agrees with this one can succeed.
            KaigiRouteError::NotYetValid => (Close::Expired, "credential_not_yet_valid"),
            KaigiRouteError::Expired => (Close::Expired, "credential_expired"),
            KaigiRouteError::Revoked => (Close::Revoked, "credential_revoked"),
        };
        Self::new(code, reason)
    }
}

/// Bound a wait for the disk, which must not hold the place of a route for ever. The write itself
/// goes on, so its record can still appear after the route was refused with `late`.
async fn within<T>(
    limit: Duration,
    late: End,
    write: impl Future<Output = Result<T, End>>,
) -> Result<T, End> {
    timeout(limit, write).await.unwrap_or_else(|_| {
        warn!(reason = late.reason, "the disk did not answer in time");
        Err(late)
    })
}

/// Everything one relay needs to serve Kaigi routes.
pub(super) struct KaigiRoutes {
    relay_id: RelayId,
    identity: Arc<KeyPair>,
    hubs: HashMap<[u8; 32], Hub>,
    replays: Arc<Mutex<Replays>>,
    revocations: Revocations,
    sessions: Arc<Semaphore>,
    /// Live routes of every channel that has any.
    channels: SyncMutex<HashMap<Channel, usize>>,
    max_sessions_per_channel: usize,
    max_sessions_per_circuit: usize,
    connect_timeout: Duration,
    handshake_timeout: Duration,
    idle_timeout: Duration,
    labels: Arc<KaigiStreamState>,
    metrics: Arc<Metrics>,
}
impl KaigiRoutes {
    /// Open both security stores and load every hub's certificate authorities.
    ///
    /// Members choose their exit by its certificate, so one that does not offer the route is a
    /// mistake in the operator's setup.
    pub(super) fn open(
        config: &KaigiStreamRoutingConfig,
        labels: Arc<KaigiStreamState>,
        certificate: &RelayCertificateV2,
        identity: Arc<KeyPair>,
        metrics: Arc<Metrics>,
    ) -> Result<Arc<Self>, ConfigError> {
        if !certificate.roles.exit || !certificate.capability_flags.supports_kaigi_bridge() {
            return Err(ConfigError::Routing(
                "kaigi_stream.hubs requires a relay certificate with the exit role and the Kaigi bridge capability"
                    .to_owned(),
            ));
        }
        let relay_id = certificate.relay_id;
        let failed = |subject: &str, error: &dyn std::fmt::Display| {
            ConfigError::Routing(format!("failed to open the Kaigi {subject}: {error}"))
        };
        let mut hubs = HashMap::new();
        for hub in &config.hubs {
            hubs.insert(hub.public_key()?, Hub::new(hub)?);
        }
        let now_ms = now_ms();
        let replays = absolute_replay_state_path(&config.replay_store_path)
            .map_err(|error| failed("replay ledger", &error))
            .and_then(|path| {
                Replays::open(path, &relay_id, config.replay_store_capacity, now_ms)
                    .map_err(|error| failed("replay ledger", &error))
            })?;
        let revocations = absolute_replay_state_path(&config.revocation_store_path)
            .and_then(|path| {
                Revocations::open(&path, relay_id, config.revocation_store_capacity, now_ms)
            })
            .map_err(|error| failed("revocation store", &error))?;
        info!(hubs = hubs.len(), "serving Kaigi exit routes");
        Ok(Arc::new(Self {
            relay_id,
            identity,
            hubs,
            replays: Arc::new(Mutex::new(replays)),
            revocations,
            sessions: Arc::new(Semaphore::new(config.max_sessions)),
            channels: SyncMutex::default(),
            max_sessions_per_channel: config.max_sessions.div_ceil(2),
            max_sessions_per_circuit: config.max_sessions_per_circuit,
            connect_timeout: Duration::from_millis(config.connect_timeout_millis),
            handshake_timeout: Duration::from_millis(config.handshake_timeout_millis),
            idle_timeout: Duration::from_millis(config.idle_timeout_millis),
            labels,
            metrics,
        }))
    }

    /// Bind the routes to one authenticated circuit.
    pub(super) fn circuit(self: &Arc<Self>, transcript_hash: Digest32) -> Arc<KaigiCircuit> {
        Arc::new(KaigiCircuit {
            routes: Arc::clone(self),
            transcript_hash,
            sessions: Arc::new(Semaphore::new(self.max_sessions_per_circuit)),
        })
    }

    /// Take one of the places that `channel` can have.
    ///
    /// A grant can allow more sessions than this relay carries. Without a share, one call could
    /// keep the members of every other call out.
    fn occupy(self: &Arc<Self>, channel: Channel) -> Result<Place, End> {
        let mut channels = self.channels.lock().unwrap_or_else(PoisonError::into_inner);
        let live = channels.entry(channel).or_default();
        if *live >= self.max_sessions_per_channel {
            return Err(End::new(Close::Busy, "route_channel_capacity"));
        }
        *live += 1;
        Ok(Place {
            routes: Arc::clone(self),
            channel,
        })
    }

    /// Spend a verified ticket. The use, and every revocation applied so far, is on disk when
    /// this succeeds. A ticket may be spent also when it fails.
    async fn consume(self: Arc<Self>, open: KaigiRouteOpenV1) -> Result<KaigiRouteOpenV1, End> {
        within(self.handshake_timeout, End::STORE, self.spend(open)).await
    }
    async fn spend(&self, open: KaigiRouteOpenV1) -> Result<KaigiRouteOpenV1, End> {
        self.revocations
            .ensure_durable()
            .await
            .map_err(End::store)?;
        // The writer owns the lock, so a dropped circuit cannot interrupt a half-made record.
        let mut replays = Arc::clone(&self.replays).lock_owned().await;
        tokio::task::spawn_blocking(move || {
            replays.spend(&open.grant.body, &open.ticket, now_ms())?;
            Ok(open)
        })
        .await
        .map_err(End::store)?
    }
}

/// Kaigi routes of one circuit.
pub(super) struct KaigiCircuit {
    routes: Arc<KaigiRoutes>,
    transcript_hash: Digest32,
    sessions: Arc<Semaphore>,
}

/// The place of one route in the share of its channel.
struct Place {
    routes: Arc<KaigiRoutes>,
    channel: Channel,
}
impl Drop for Place {
    fn drop(&mut self) {
        let channels = &self.routes.channels;
        let mut channels = channels.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(live) = channels.get_mut(&self.channel) {
            *live -= 1;
            if *live == 0 {
                channels.remove(&self.channel);
            }
        }
    }
}

/// An admitted route whose ticket is spent.
struct Route {
    open: KaigiRouteOpenV1,
    binding: KaigiCircuitBindingV1,
    revocations: watch::Receiver<Live>,
    _place: Place,
    _permits: [OwnedSemaphorePermit; 2],
}

impl KaigiCircuit {
    /// GAR label of an admitted or refused route.
    pub(super) fn gar_category(&self, admitted: bool) -> &str {
        self.routes.labels.gar_category(admitted)
    }

    /// Check one credential without spending it. `live` is the session a renewal continues.
    fn verify(
        &self,
        credential: &[u8],
        binding: &KaigiCircuitBindingV1,
        live: Option<&KaigiRouteOpenV1>,
    ) -> Result<KaigiRouteOpenV1, End> {
        let open = KaigiRouteOpenV1::decode_wire(credential)?;
        let (grant, ticket) = (&open.grant.body, &open.ticket.body);
        if !self.routes.hubs.contains_key(&grant.hub_public_key) {
            return Err(End::new(Close::Refused, "hub_unknown"));
        }
        open.verify(
            &grant.hub_public_key,
            &self.routes.relay_id,
            binding,
            live.map(|live| &live.ticket.body.session_id),
            now_ms(),
        )?;
        if live.is_some_and(|live| {
            live.grant != open.grant
                || live.ticket.body.holder_public_key != ticket.holder_public_key
        }) {
            return Err(KaigiRouteError::Binding.into());
        }
        // The present clock has just accepted both windows.
        match self.routes.revocations.admit(grant, ticket) {
            Err(KaigiRouteError::Expired) => Err(End::CLOCK_WENT_BACK),
            admitted => Ok(admitted.map(|()| open)?),
        }
    }

    /// Read and check the member's credential, reserve room, and spend the ticket.
    async fn admit<R: AsyncRead + Unpin>(
        &self,
        reader: &mut MemberReader<'_, R>,
        channel_id: &Digest32,
        path: KaigiRoutePathV1,
    ) -> Result<Route, End> {
        let circuit = Arc::clone(&self.sessions)
            .try_acquire_owned()
            .map_err(|_| End::BUSY)?;
        let credential = timeout(self.routes.handshake_timeout, reader.next())
            .await
            .map_err(|_| End::new(Close::Expired, "credential_timeout"))?
            .map_err(End::member)?
            .ok_or(End::MEMBER_LEFT)?;
        let binding = KaigiCircuitBindingV1 {
            transcript_hash: self.transcript_hash,
            path,
        };
        let revocations = self.routes.revocations.subscribe();
        let open = self.verify(credential.body(), &binding, None)?;
        if &open.grant.body.channel_id != channel_id {
            return Err(KaigiRouteError::Binding.into());
        }
        // A route refused for lack of room keeps its ticket.
        let place = self.routes.occupy(Channel::of(&open.grant.body))?;
        let relay = Arc::clone(&self.routes.sessions)
            .try_acquire_owned()
            .map_err(|_| End::BUSY)?;
        Ok(Route {
            open: Arc::clone(&self.routes).consume(open).await?,
            binding,
            revocations,
            _place: place,
            _permits: [circuit, relay],
        })
    }
}

/// Record an admitted route before it opens.
///
/// The ticket is spent by now, so a refusal here costs a ticket and never allows a replay.
async fn permit(
    resources: &ExitStreamResources,
    routes: &KaigiRoutes,
    route: &Route,
    remote: SocketAddr,
) -> Result<(), End> {
    let Some(logger) = resources.compliance.as_ref() else {
        return Ok(());
    };
    let (grant, ticket) = (&route.open.grant.body, &route.open.ticket.body);
    let mut stream = [0; 32];
    let id = match route.binding.path {
        KaigiRoutePathV1::Stream(stream_id) => stream_id,
        KaigiRoutePathV1::StrictExit(lane) => {
            stream[0] = 1;
            lane
        }
    };
    stream[24..].copy_from_slice(&id.to_be_bytes());
    let record = async {
        logger
            .permit_exit_route(
                remote,
                resources.mode,
                KAIGI_STREAM,
                true,
                &ticket.channel_id,
                &ticket.route_id,
                &stream,
                "Authenticated",
                None,
                None,
                routes.hubs[&grant.hub_public_key].url(),
            )
            .await
            .map_err(|error| {
                warn!(%error, "no durable compliance record for a Kaigi exit route");
                End::UNRECORDED
            })
    };
    within(routes.handshake_timeout, End::UNRECORDED, record).await
}

/// Accounts for one admitted route, also when its circuit ends the task that serves it.
struct Account<'a> {
    metrics: &'a Metrics,
    compliance: Option<&'a ComplianceLogger>,
    remote: SocketAddr,
    mode: RelayMode,
    channel_id: Digest32,
    opened: Instant,
    end: Option<End>,
}
impl Drop for Account<'_> {
    fn drop(&mut self) {
        let reason = self.end.map_or("circuit_closed", |end| end.reason);
        self.metrics
            .kaigi()
            .record_closed(self.end.map(|end| end.code));
        if let Some(logger) = self.compliance
            && let Err(error) = logger.log_exit_route_closed(
                self.remote,
                self.mode,
                KAIGI_STREAM,
                &self.channel_id,
                reason,
                self.opened.elapsed(),
            )
        {
            warn!(%error, "failed to write compliance log entry");
        }
        debug!(reason, "Kaigi exit route closed");
    }
}

/// Serve one Kaigi exit stream after its `RouteOpen` frame.
///
/// # Errors
/// Reports a member that could not be told why its route ended. The caller resets the stream.
pub(super) async fn serve_kaigi_stream<W, R>(
    resources: &ExitStreamResources,
    circuit: &KaigiCircuit,
    send: &mut W,
    recv: &mut R,
    remote: SocketAddr,
    channel_id: &Digest32,
    path: KaigiRoutePathV1,
) -> Result<(), ExitStreamError>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let routes = &circuit.routes;
    let mut reader = MemberReader::new(recv);
    let writer = MemberWriter::new(send);
    let admitted = match circuit.admit(&mut reader, channel_id, path).await {
        Ok(route) => permit(resources, routes, &route, remote)
            .await
            .map(|()| route),
        refused => refused,
    };
    let now = SystemTime::now();
    let category = circuit.gar_category(admitted.is_ok());
    resources.privacy.record_gar_category(now, category);
    resources
        .privacy_events
        .record_gar_category(resources.privacy_mode, now, category);
    let route = match admitted {
        Ok(route) => route,
        Err(end) => {
            routes.metrics.kaigi().record_refused(end.code);
            if let Some(logger) = resources.compliance.as_ref()
                && let Err(error) = logger.log_exit_route_reject(
                    remote,
                    resources.mode,
                    Some(KAIGI_STREAM),
                    Some(channel_id),
                    end.reason,
                )
            {
                warn!(%error, "failed to write compliance log entry");
            }
            debug!(reason = end.reason, "Kaigi exit route refused");
            return told(timeout(routes.handshake_timeout, writer.close(end.code)).await);
        }
    };
    let hub = &routes.hubs[&route.open.grant.body.hub_public_key];
    routes.metrics.kaigi().record_opened();
    let mut account = Account {
        metrics: &routes.metrics,
        compliance: resources.compliance.as_deref(),
        remote,
        mode: resources.mode,
        channel_id: *channel_id,
        opened: Instant::now(),
        end: None,
    };
    let failure = match timeout(routes.connect_timeout, hub.connect()).await {
        Ok(Ok(socket)) => {
            let session = Session::new(circuit, route, reader, writer, socket);
            let told = session.run(&mut account.end).await;
            return told.then_some(()).ok_or(ExitStreamError::Undelivered);
        }
        Ok(Err(error)) => error.kind(),
        Err(_) => io::ErrorKind::TimedOut,
    };
    // The error text can name addresses, so only its kind goes to the log.
    warn!(kind = ?failure, "Kaigi hub is unreachable");
    let end = End::new(Close::Unavailable, "hub_unreachable");
    account.end = Some(end);
    told(timeout(routes.handshake_timeout, writer.close(end.code)).await)
}
fn told(
    closed: Result<io::Result<()>, tokio::time::error::Elapsed>,
) -> Result<(), ExitStreamError> {
    match closed {
        Ok(Ok(())) => Ok(()),
        _ => Err(ExitStreamError::Undelivered),
    }
}

#[cfg(test)]
mod tests;
